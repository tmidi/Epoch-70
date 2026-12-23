//! Hosts after enrollment: lookup, revocation, nonces. Needs `just up`.

// `allow-unwrap-in-tests` does not reach the helper functions of this file.
#![allow(clippy::unwrap_used)]

mod support;

use std::sync::Arc;
use std::time::Duration;

use patchfleet_db::{Db, HostId, HostStatus, NonceOutcome, RevokeOutcome, hosts};
use support::{
    Tenant, as_owner, count, db, in_an_hour, new_host, new_tenant, new_token, suspend, user,
};
use time::OffsetDateTime;
use tokio::sync::Barrier;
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
async fn a_tenant_gets_its_own_hosts_only() {
    let (tenant, other) = (new_tenant().await, new_tenant().await);
    let db = db().await;
    let id = enroll(&db, tenant).await;

    let mut tx = db.begin(tenant.id).await.unwrap();
    let host = hosts::get(&mut tx, id).await.unwrap().unwrap();
    assert_eq!(host.id, id);
    assert_eq!(host.hostname, "web-1");
    assert_eq!(host.os_id, "debian");
    assert_eq!(host.os_version, "13");
    assert_eq!(host.architecture, "amd64");
    assert_eq!(host.status, HostStatus::Active);
    assert_eq!(host.last_seen_at, None);
    let age = OffsetDateTime::now_utc() - host.created_at;
    assert!(age.abs() < Duration::from_secs(60), "{age}");
    drop(tx);

    revoke(&db, tenant, id).await;
    let mut tx = db.begin(tenant.id).await.unwrap();
    let host = hosts::get(&mut tx, id).await.unwrap().unwrap();
    assert_eq!(host.status, HostStatus::Revoked);

    let mut tx = db.begin(other.id).await.unwrap();
    assert!(hosts::get(&mut tx, id).await.unwrap().is_none());
}

#[tokio::test]
async fn touching_a_host_sets_when_it_was_last_seen() {
    let (tenant, other) = (new_tenant().await, new_tenant().await);
    let db = db().await;
    let (id, untouched) = (enroll(&db, tenant).await, enroll(&db, tenant).await);

    // Another tenant's host, and one that does not exist.
    let mut tx = db.begin(other.id).await.unwrap();
    assert!(!hosts::touch(&mut tx, id).await.unwrap());
    tx.commit().await.unwrap();
    let mut tx = db.begin(tenant.id).await.unwrap();
    let unknown = HostId(Uuid::new_v4());
    assert!(!hosts::touch(&mut tx, unknown).await.unwrap());
    let host = hosts::get(&mut tx, id).await.unwrap().unwrap();
    assert_eq!(host.last_seen_at, None);

    assert!(hosts::touch(&mut tx, id).await.unwrap());
    tx.commit().await.unwrap();
    let mut tx = db.begin(tenant.id).await.unwrap();
    let host = hosts::get(&mut tx, id).await.unwrap().unwrap();
    assert!(host.last_seen_at.is_some());
    let host = hosts::get(&mut tx, untouched).await.unwrap().unwrap();
    assert_eq!(host.last_seen_at, None);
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

#[tokio::test(flavor = "multi_thread")]
async fn a_nonce_used_at_the_same_time_is_fresh_once() {
    let dbs = support::dbs(8).await;
    let tenant = new_tenant().await;
    let host = enroll(&dbs[0], tenant).await;
    for round in 0..25_u8 {
        let barrier = Arc::new(Barrier::new(dbs.len()));
        let racers: Vec<_> = dbs
            .iter()
            .map(|db| {
                let (db, barrier) = (db.clone(), barrier.clone());
                tokio::spawn(async move {
                    // Released with the transaction open: next comes the nonce.
                    let mut tx = db.begin(tenant.id).await.unwrap();
                    barrier.wait().await;
                    let outcome = hosts::record_nonce(&mut tx, host, &[round], KEEP).await;
                    tx.commit().await.unwrap();
                    outcome.unwrap()
                })
            })
            .collect();
        let mut fresh = 0;
        for racer in racers {
            fresh += usize::from(racer.await.unwrap() == NonceOutcome::Fresh);
        }
        assert_eq!(fresh, 1, "round {round}");
    }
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

/// Beyond the 10 minutes that migration 0004 protects, the caller's retention
/// decides.
#[tokio::test]
async fn nonces_within_the_callers_retention_stay() {
    let tenant = new_tenant().await;
    let db = db().await;
    let host = enroll(&db, tenant).await;
    use_nonce(&db, tenant, host, b"old").await;
    as_owner(
        tenant.id,
        "UPDATE agent_nonces SET seen_at = seen_at - interval '800 seconds' WHERE tenant_id = $1",
    )
    .await;
    let old = "SELECT count(*) FROM agent_nonces WHERE tenant_id = $1 AND nonce = 'old'";
    for (keep, left) in [(900, 1), (700, 0)] {
        let mut tx = db.begin(tenant.id).await.unwrap();
        let keep = Duration::from_secs(keep);
        hosts::record_nonce(&mut tx, host, b"new", keep)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        assert_eq!(count(tenant.id, old).await, left, "{keep:?}");
    }
}
