//! Hosts after enrollment: lookup, revocation, nonces. Needs `just up`.

// `allow-unwrap-in-tests` does not reach the helper functions of this file.
#![allow(clippy::unwrap_used)]

mod support;

use std::time::Duration;

use patchfleet_db::{Db, HostId, HostStatus, NonceOutcome, RevokeOutcome, hosts};
use support::{
    Tenant, as_owner, count, db, in_an_hour, new_host, new_tenant, new_token, suspend, user,
};
use uuid::Uuid;

const KEEP: Duration = Duration::from_secs(600);

async fn enroll(db: &Db, tenant: Tenant) -> HostId {
    let (hash, _) = new_token(db, tenant, 1, in_an_hour()).await;
    db.enroll_host(&hash, new_host()).await.unwrap().host_id
}

async fn revoke(db: &Db, tenant: Tenant, id: HostId) -> RevokeOutcome {
    let mut tx = db.begin(tenant.id).await.unwrap();
    let outcome = hosts::revoke(&mut tx, user(tenant), id).await.unwrap();
    tx.commit().await.unwrap();
    outcome
}

async fn use_nonce(db: &Db, tenant: Tenant, host: HostId, nonce: &[u8]) -> NonceOutcome {
    let mut tx = db.begin(tenant.id).await.unwrap();
    let outcome = hosts::record_nonce(&mut tx, host, nonce, KEEP)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    outcome
}

#[tokio::test]
async fn host_lookup_returns_only_what_authentication_needs() {
    let tenant = new_tenant().await;
    let db = db().await;
    let (hash, _) = new_token(&db, tenant, 1, in_an_hour()).await;
    let host = new_host();
    let id = db.enroll_host(&hash, host.clone()).await.unwrap().host_id;

    let found = db.host_lookup(id).await.unwrap().unwrap();
    assert_eq!(found.tenant_id, tenant.id);
    assert_eq!(found.public_key, host.public_key);
    assert_eq!(found.status, HostStatus::Active);
    let unknown = db.host_lookup(HostId(Uuid::new_v4())).await.unwrap();
    assert!(unknown.is_none());

    // What the function itself gives to whoever may call it.
    let row: String = sqlx::query_scalar("SELECT to_jsonb(h)::text FROM host_lookup($1) h")
        .bind(id.0)
        .fetch_one(&mut support::app().await)
        .await
        .unwrap();
    let row: serde_json::Value = serde_json::from_str(&row).unwrap();
    let mut columns: Vec<_> = row.as_object().unwrap().keys().collect();
    columns.sort_unstable();
    assert_eq!(columns, ["public_key", "status", "tenant_id"]);
}

#[tokio::test]
async fn a_revoked_host_is_reported_revoked() {
    let tenant = new_tenant().await;
    let db = db().await;
    let (id, other) = (enroll(&db, tenant).await, enroll(&db, tenant).await);
    assert_eq!(revoke(&db, tenant, id).await, RevokeOutcome::Revoked);
    assert_eq!(revoke(&db, tenant, id).await, RevokeOutcome::AlreadyRevoked);
    for (id, status) in [(id, HostStatus::Revoked), (other, HostStatus::Active)] {
        assert_eq!(db.host_lookup(id).await.unwrap().unwrap().status, status);
    }
}

#[tokio::test]
async fn host_lookup_ignores_suspended_tenants() {
    let tenant = new_tenant().await;
    let db = db().await;
    let id = enroll(&db, tenant).await;
    suspend(tenant.id).await;
    assert!(db.host_lookup(id).await.unwrap().is_none());
}

#[tokio::test]
async fn revoking_another_tenants_host_is_not_found() {
    let (a, b) = (new_tenant().await, new_tenant().await);
    let db = db().await;
    let id = enroll(&db, b).await;
    assert_eq!(revoke(&db, a, id).await, RevokeOutcome::NotFound);
    let found = db.host_lookup(id).await.unwrap().unwrap();
    assert_eq!(found.status, HostStatus::Active);
}

#[tokio::test]
async fn touching_a_host_sets_when_it_was_last_seen() {
    let tenant = new_tenant().await;
    let db = db().await;
    let id = enroll(&db, tenant).await;
    enroll(&db, tenant).await;
    let seen = "SELECT count(*) FROM hosts WHERE tenant_id = $1 AND last_seen_at IS NOT NULL";
    assert_eq!(count(tenant.id, seen).await, 0);
    let mut tx = db.begin(tenant.id).await.unwrap();
    hosts::touch(&mut tx, id).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(count(tenant.id, seen).await, 1);
}

#[tokio::test]
async fn a_nonce_is_fresh_once_and_then_replayed() {
    let tenant = new_tenant().await;
    let db = db().await;
    let host = enroll(&db, tenant).await;
    for (nonce, expected) in [
        (b"one", NonceOutcome::Fresh),
        (b"one", NonceOutcome::Replayed),
        (b"one", NonceOutcome::Replayed),
        (b"two", NonceOutcome::Fresh),
    ] {
        assert_eq!(use_nonce(&db, tenant, host, nonce).await, expected);
    }
}

/// The second waits for the first, whose transaction is still open.
#[tokio::test]
async fn a_nonce_used_twice_at_the_same_time_is_fresh_once() {
    let tenant = new_tenant().await;
    let db = db().await;
    let host = enroll(&db, tenant).await;
    let mut first = db.begin(tenant.id).await.unwrap();
    let outcome = hosts::record_nonce(&mut first, host, b"one", KEEP).await;
    assert_eq!(outcome.unwrap(), NonceOutcome::Fresh);
    let commit = async {
        tokio::task::yield_now().await;
        first.commit().await.unwrap();
    };
    let (outcome, ()) = tokio::join!(use_nonce(&db, tenant, host, b"one"), commit);
    assert_eq!(outcome, NonceOutcome::Replayed);
}

#[tokio::test]
async fn the_same_nonce_from_two_hosts_is_fresh_for_each() {
    let (a, b) = (new_tenant().await, new_tenant().await);
    let db = db().await;
    for tenant in [a, a, b] {
        let host = enroll(&db, tenant).await;
        let outcome = use_nonce(&db, tenant, host, b"one").await;
        assert_eq!(outcome, NonceOutcome::Fresh);
    }
}

#[tokio::test]
async fn old_nonces_are_removed() {
    let tenant = new_tenant().await;
    let db = db().await;
    let (host, other) = (enroll(&db, tenant).await, enroll(&db, tenant).await);
    use_nonce(&db, tenant, host, b"old").await;
    use_nonce(&db, tenant, other, b"old").await;
    as_owner(
        tenant.id,
        "UPDATE agent_nonces SET seen_at = seen_at - interval '601 seconds' WHERE tenant_id = $1",
    )
    .await;
    use_nonce(&db, tenant, host, b"new").await;
    use_nonce(&db, tenant, host, b"newer").await;
    // Two of this host, and the old one of the other host.
    let all = "SELECT count(*) FROM agent_nonces WHERE tenant_id = $1";
    assert_eq!(count(tenant.id, all).await, 3);
    let old = "SELECT count(*) FROM agent_nonces WHERE tenant_id = $1 AND nonce = 'old'";
    assert_eq!(count(tenant.id, old).await, 1);
}
