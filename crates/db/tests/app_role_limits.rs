//! What `patchfleet_app` may not do within its own tenant (migration 0004): each
//! forbidden statement is tried with the right tenant set. Needs `just up`.

// `allow-unwrap-in-tests` does not reach the helper functions of this file.
#![allow(clippy::unwrap_used)]

mod support;

use std::time::Duration;

use patchfleet_db::{Db, HostId, HostStatus, NonceOutcome, RevokeOutcome, TokenId, hosts, tokens};
use sqlx::AssertSqlSafe;
use support::{
    REFUSED, Tenant, app, begin, count, db, in_an_hour, new_host, new_tenant, new_token, refusal,
    user,
};

/// SQLSTATE `check_violation`.
const CHECK: &str = "23514";

/// Runs `statement`, whose `$1` is the tenant's ID, as the services' role with
/// `tenant` set, and commits it.
async fn as_app(tenant: Tenant, statement: &str) -> Result<u64, sqlx::Error> {
    let mut app = app().await;
    let mut tx = begin(&mut app, &tenant.id.to_string()).await;
    let changed = sqlx::query(AssertSqlSafe(statement.to_owned()))
        .bind(tenant.id.0)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    tx.commit().await?;
    Ok(changed)
}

/// Fails unless the server refuses `statement` for want of a right on a column.
async fn assert_no_right(tenant: Tenant, statement: &str) {
    let (code, message) = refusal(as_app(tenant, statement).await, statement);
    assert_eq!(code, REFUSED, "{statement}: {message}");
    assert!(
        message.contains("permission denied"),
        "{statement}: {message}"
    );
}

/// Fails unless the server refuses `statement` because of the check `constraint`.
async fn assert_check(tenant: Tenant, statement: &str, constraint: &str) {
    let (code, message) = refusal(as_app(tenant, statement).await, statement);
    assert_eq!(code, CHECK, "{statement}: {message}");
    assert!(message.contains(constraint), "{statement}: {message}");
}

async fn token_and_host(db: &Db, tenant: Tenant) -> (TokenId, HostId) {
    let (hash, token) = new_token(db, tenant, 5, in_an_hour()).await;
    let host = db.enroll_host(&hash, new_host()).await.unwrap().host_id;
    (token.id, host)
}

async fn revoke_both(db: &Db, tenant: Tenant, token: TokenId, host: HostId) -> [RevokeOutcome; 2] {
    let mut tx = db.begin(tenant.id).await.unwrap();
    let token = tokens::revoke(&mut tx, user(tenant), token).await.unwrap();
    let host = hosts::revoke(&mut tx, user(tenant), host).await.unwrap();
    tx.commit().await.unwrap();
    [token, host]
}

#[tokio::test]
async fn a_revoked_host_stays_revoked_and_as_it_was() {
    let tenant = new_tenant().await;
    let db = db().await;
    let (token, host) = token_and_host(&db, tenant).await;
    // The statements do work, on a host that is active.
    let seen = "UPDATE hosts SET last_seen_at = '2026-01-01Z' WHERE tenant_id = $1";
    let activate = "UPDATE hosts SET status = 'active' WHERE tenant_id = $1";
    assert_eq!(as_app(tenant, seen).await.unwrap(), 1);
    assert_eq!(as_app(tenant, activate).await.unwrap(), 1);

    revoke_both(&db, tenant, token, host).await;
    for statement in [
        activate,
        "UPDATE hosts SET last_seen_at = now() WHERE tenant_id = $1",
        "UPDATE hosts SET last_seen_at = NULL, status = 'active' WHERE tenant_id = $1",
    ] {
        assert_eq!(as_app(tenant, statement).await.unwrap(), 0, "{statement}");
    }
    let found = db.host_lookup(host).await.unwrap().unwrap();
    assert_eq!(found.status, HostStatus::Revoked);
    let unchanged = "SELECT count(*) FROM hosts
                     WHERE tenant_id = $1 AND last_seen_at = '2026-01-01Z'";
    assert_eq!(count(tenant.id, unchanged).await, 1);
}

#[tokio::test]
async fn a_revoked_token_stays_revoked() {
    let tenant = new_tenant().await;
    let db = db().await;
    let (hash, token) = new_token(&db, tenant, 5, in_an_hour()).await;
    let host = db.enroll_host(&hash, new_host()).await.unwrap().host_id;
    let clear = "UPDATE enrollment_tokens SET revoked_at = NULL WHERE tenant_id = $1";
    assert_eq!(as_app(tenant, clear).await.unwrap(), 1);

    revoke_both(&db, tenant, token.id, host).await;
    assert_eq!(as_app(tenant, clear).await.unwrap(), 0);
    let later = "UPDATE enrollment_tokens SET revoked_at = now() + interval '1 day'
                 WHERE tenant_id = $1";
    assert_eq!(as_app(tenant, later).await.unwrap(), 0);
    assert!(db.enroll_host(&hash, new_host()).await.is_err());
}

#[tokio::test]
async fn a_repeated_revocation_is_still_reported_as_one() {
    let tenant = new_tenant().await;
    let db = db().await;
    let (token, host) = token_and_host(&db, tenant).await;
    for expected in [RevokeOutcome::Revoked, RevokeOutcome::AlreadyRevoked] {
        let outcomes = revoke_both(&db, tenant, token, host).await;
        assert_eq!(outcomes, [expected; 2]);
    }
    for action in ["enrollment_token.revoked", "host.revoked"] {
        let entries =
            format!("SELECT count(*) FROM audit_log WHERE tenant_id = $1 AND action = '{action}'");
        assert_eq!(count(tenant.id, &entries).await, 1, "{action}");
    }
}

/// The host is looked up, its nonce recorded, and only then is it revoked.
#[tokio::test]
async fn touching_a_host_revoked_since_its_lookup_reports_false() {
    let tenant = new_tenant().await;
    let db = db().await;
    let (token, host) = token_and_host(&db, tenant).await;

    let found = db.host_lookup(host).await.unwrap().unwrap();
    assert_eq!(found.status, HostStatus::Active);
    let mut request = db.begin(tenant.id).await.unwrap();
    let keep = Duration::from_secs(900);
    let nonce = hosts::record_nonce(&mut request, host, b"one", keep).await;
    assert_eq!(nonce.unwrap(), NonceOutcome::Fresh);

    revoke_both(&db, tenant, token, host).await;
    assert!(!hosts::touch(&mut request, host).await.unwrap());
    let host = hosts::get(&mut request, host).await.unwrap().unwrap();
    assert_eq!(host.last_seen_at, None);
}

#[tokio::test]
async fn a_nonce_that_can_still_be_replayed_cannot_be_deleted() {
    let tenant = new_tenant().await;
    let db = db().await;
    let (_, host) = token_and_host(&db, tenant).await;
    let mut tx = db.begin(tenant.id).await.unwrap();
    // The purge keeps nothing, and still leaves the nonce there.
    for expected in [NonceOutcome::Fresh, NonceOutcome::Replayed] {
        let outcome = hosts::record_nonce(&mut tx, host, b"one", Duration::ZERO).await;
        assert_eq!(outcome.unwrap(), expected);
    }
    tx.commit().await.unwrap();

    let delete = "DELETE FROM agent_nonces WHERE tenant_id = $1";
    let age = async |seconds: u32| {
        let age = format!(
            "UPDATE agent_nonces SET seen_at = now() - interval '{seconds} seconds'
             WHERE tenant_id = $1"
        );
        assert_eq!(support::as_owner(tenant.id, &age).await, 1);
    };
    assert_eq!(as_app(tenant, delete).await.unwrap(), 0);
    age(590).await;
    assert_eq!(as_app(tenant, delete).await.unwrap(), 0);
    age(601).await;
    assert_eq!(as_app(tenant, delete).await.unwrap(), 1);
}

#[tokio::test]
async fn ids_and_times_are_not_the_services_to_choose() {
    let tenant = new_tenant().await;
    let db = db().await;
    token_and_host(&db, tenant).await;
    // For each table an insert that works, with room for one more column.
    let audit = |column: &str, value: &str| {
        format!(
            "INSERT INTO audit_log (tenant_id, actor_type, action, target_type{column})
             VALUES ($1, 'system', 'test.written', 'test'{value})"
        )
    };
    let nonce = |column: &str, value: &str| {
        format!(
            "INSERT INTO agent_nonces (tenant_id, host_id, nonce{column})
             SELECT tenant_id, id, '\\x02'{value} FROM hosts WHERE tenant_id = $1"
        )
    };
    let session = |column: &str, value: &str| {
        format!(
            "INSERT INTO sessions (tenant_id, user_id, token_hash, expires_at{column})
             SELECT tenant_id, user_id, sha256(uuid_send(uuidv7())), now(){value}
             FROM memberships WHERE tenant_id = $1"
        )
    };
    let token = |column: &str, value: &str| {
        format!(
            "INSERT INTO enrollment_tokens
               (tenant_id, created_by, token_hash, max_uses, expires_at{column})
             SELECT tenant_id, user_id, sha256(uuid_send(uuidv7())), 1, now(){value}
             FROM memberships WHERE tenant_id = $1"
        )
    };
    for statement in [audit("", ""), nonce("", ""), session("", ""), token("", "")] {
        assert_eq!(as_app(tenant, &statement).await.unwrap(), 1, "{statement}");
    }
    for (column, value) in [(", id", ", uuidv7()"), (", created_at", ", now()")] {
        for statement in [
            audit(column, value),
            session(column, value),
            token(column, value),
        ] {
            assert_no_right(tenant, &statement).await;
        }
    }
    for statement in [
        nonce(", seen_at", ", now()"),
        token(", use_count", ", 0"),
        token(", revoked_at", ", now()"),
    ] {
        assert_no_right(tenant, &statement).await;
    }
}

#[tokio::test]
async fn a_session_or_token_cannot_outlive_its_bound() {
    let tenant = new_tenant().await;
    let session = |lifetime: &str| {
        format!(
            "INSERT INTO sessions (tenant_id, user_id, token_hash, expires_at)
             SELECT tenant_id, user_id, sha256(uuid_send(uuidv7())), now() + interval '{lifetime}'
             FROM memberships WHERE tenant_id = $1"
        )
    };
    let token = |max_uses: u32, lifetime: &str| {
        format!(
            "INSERT INTO enrollment_tokens
               (tenant_id, created_by, token_hash, max_uses, expires_at)
             SELECT tenant_id, user_id, sha256(uuid_send(uuidv7())), {max_uses},
                    now() + interval '{lifetime}'
             FROM memberships WHERE tenant_id = $1"
        )
    };
    for statement in [session("13 hours"), token(10_000, "192 hours")] {
        assert_eq!(as_app(tenant, &statement).await.unwrap(), 1, "{statement}");
    }
    for lifetime in ["13 hours 1 second", "1 year", "infinity"] {
        assert_check(tenant, &session(lifetime), "sessions_lifetime_bound").await;
    }
    for lifetime in ["192 hours 1 second", "1 year", "infinity"] {
        let statement = token(1, lifetime);
        assert_check(tenant, &statement, "enrollment_tokens_lifetime_bound").await;
    }
    let statement = token(10_001, "1 hour");
    assert_check(tenant, &statement, "enrollment_tokens_max_uses_bound").await;
}

/// One entry of a user without an ID made every page that it is on unreadable.
#[tokio::test]
async fn an_audit_entry_whose_actor_cannot_be_read_is_refused() {
    let tenant = new_tenant().await;
    let entry = |kind: &str, id: &str| {
        format!(
            "INSERT INTO audit_log (tenant_id, actor_type, actor_id, action, target_type)
             VALUES ($1, '{kind}', {id}, 'test.written', 'test')"
        )
    };
    for (kind, right, wrong) in [
        ("user", "uuidv7()", "NULL"),
        ("host", "uuidv7()", "NULL"),
        ("enrollment_token", "uuidv7()", "NULL"),
        ("system", "NULL", "uuidv7()"),
    ] {
        assert_eq!(as_app(tenant, &entry(kind, right)).await.unwrap(), 1);
        let statement = entry(kind, wrong);
        assert_check(tenant, &statement, "audit_log_actor_id_matches_type").await;
    }
    let page = support::audit_page(&db().await, tenant.id, support::ALL).await;
    let written = page.items.iter().filter(|row| row.action == "test.written");
    assert_eq!(written.count(), 4);
}
