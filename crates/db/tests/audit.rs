//! Every change writes its audit entry in the same transaction. Needs `just up`.

// `allow-unwrap-in-tests` does not reach the helper functions of this file.
#![allow(clippy::unwrap_used)]

mod support;

use patchfleet_db::{
    Actor, AuditRow, Db, DbError, HostId, Page, RevokeOutcome, Role, TenantId, TenantStatus,
    TokenId, hosts, sessions, tokens,
};
use support::{
    ALL, Tenant, audit_page, db, in_an_hour, new_host, new_tenant, new_token, provisioner,
    random_hash, user,
};
use uuid::Uuid;

/// The tenant's entries that are not in `before`, which must be one.
async fn only_new_entry(db: &Db, tenant: TenantId, before: &[AuditRow]) -> AuditRow {
    let mut entries = audit_page(db, tenant, ALL).await.items;
    entries.retain(|entry| before.iter().all(|old| old.id != entry.id));
    assert_eq!(entries.len(), 1, "{entries:?}");
    entries.remove(0)
}

#[track_caller]
fn assert_entry(entry: &AuditRow, action: &str, actor: Actor, target: (&str, Uuid)) {
    assert_eq!(entry.action, action);
    assert_eq!(entry.actor, actor, "{action}");
    assert_eq!(entry.target_type, target.0, "{action}");
    assert_eq!(entry.target_id, Some(target.1), "{action}");
}

/// Runs a change in a transaction of its own and compares the one new entry.
macro_rules! assert_one_entry {
    ($db:expr, $tenant:expr, $action:expr, $actor:expr, $target_type:expr,
     |$tx:ident| $change:expr) => {{
        let before = audit_page(&$db, $tenant.id, ALL).await.items;
        let mut transaction = $db.begin($tenant.id).await.unwrap();
        let $tx = &mut transaction;
        let target: Uuid = $change;
        transaction.commit().await.unwrap();
        let entry = only_new_entry(&$db, $tenant.id, &before).await;
        assert_entry(&entry, $action, $actor, ($target_type, target));
    }};
}

#[tokio::test]
async fn it_writes_exactly_one_audit_entry() {
    let tenant = new_tenant().await;
    let db = db().await;
    let actor = user(tenant);

    let mut session = None;
    assert_one_entry!(db, tenant, "session.created", actor, "session", |tx| {
        let id = sessions::create(tx, tenant.admin, &random_hash(), in_an_hour()).await;
        session.insert(id.unwrap()).0
    });
    let session = session.unwrap();
    assert_one_entry!(db, tenant, "session.deleted", actor, "session", |tx| {
        sessions::delete(tx, session, actor).await.unwrap();
        session.0
    });

    let hash = random_hash();
    let mut token = None;
    assert_one_entry!(
        db,
        tenant,
        "enrollment_token.created",
        actor,
        "enrollment_token",
        |tx| {
            let row = tokens::create(tx, tenant.admin, &hash, 1, in_an_hour()).await;
            token.insert(row.unwrap().id).0
        }
    );
    let token = token.unwrap();

    let before = audit_page(&db, tenant.id, ALL).await.items;
    let host = db.enroll_host(&hash, new_host()).await.unwrap().host_id;
    let entry = only_new_entry(&db, tenant.id, &before).await;
    let by_token = Actor::EnrollmentToken(token);
    assert_entry(&entry, "host.enrolled", by_token, ("host", host.0));

    assert_one_entry!(
        db,
        tenant,
        "enrollment_token.revoked",
        actor,
        "enrollment_token",
        |tx| {
            tokens::revoke(tx, actor, token).await.unwrap();
            token.0
        }
    );
    assert_one_entry!(db, tenant, "host.revoked", actor, "host", |tx| {
        hosts::revoke(tx, actor, host).await.unwrap();
        host.0
    });
}

#[tokio::test]
async fn provisioning_writes_exactly_one_audit_entry_each() {
    let db = db().await;
    let mut provisioner = provisioner().await;
    let system = Actor::System;

    let tenant = provisioner.create_tenant("audited").await.unwrap();
    let entry = only_new_entry(&db, tenant, &[]).await;
    assert_entry(&entry, "tenant.created", system, ("tenant", tenant.0));

    use TenantStatus::{Active, Suspended};
    for (from, to) in [(Active, Suspended), (Suspended, Active)] {
        let before = audit_page(&db, tenant, ALL).await.items;
        // The second time nothing changes.
        for _ in 0..2 {
            provisioner.set_tenant_status(tenant, to).await.unwrap();
        }
        let entry = only_new_entry(&db, tenant, &before).await;
        assert_entry(
            &entry,
            "tenant.status_changed",
            system,
            ("tenant", tenant.0),
        );
        let details = serde_json::json!({ "from": from.as_str(), "to": to.as_str() });
        assert_eq!(entry.details, details);
    }
    let nowhere = TenantId(Uuid::new_v4());
    let unknown = provisioner.set_tenant_status(nowhere, Suspended).await;
    assert!(matches!(unknown, Err(DbError::InvalidArgument(_))));

    let before = audit_page(&db, tenant, ALL).await.items;
    let email = format!("{}@test.example", Uuid::new_v4());
    let user = provisioner.create_user(tenant, &email, "not a hash").await;
    let user = user.unwrap();
    let entry = only_new_entry(&db, tenant, &before).await;
    assert_entry(&entry, "user.created", system, ("user", user.0));
    let found = db.login_lookup(&email).await.unwrap().unwrap();
    assert_eq!(found.memberships, [], "creating a user adds no membership");

    let before = audit_page(&db, tenant, ALL).await.items;
    let added = provisioner.add_membership(tenant, user, Role::Viewer).await;
    added.unwrap();
    let entry = only_new_entry(&db, tenant, &before).await;
    assert_entry(&entry, "membership.created", system, ("user", user.0));

    let before = audit_page(&db, tenant, ALL).await.items;
    let key = provisioner.add_signing_key(tenant, b"key", None).await;
    let key = key.unwrap();
    let entry = only_new_entry(&db, tenant, &before).await;
    assert_entry(
        &entry,
        "signing_key.created",
        system,
        ("signing_key", key.0),
    );
}

#[tokio::test]
async fn a_rolled_back_change_leaves_no_audit_entry() {
    let tenant = new_tenant().await;
    let db = db().await;
    let (hash, _) = new_token(&db, tenant, 1, in_an_hour()).await;
    let host = db.enroll_host(&hash, new_host()).await.unwrap().host_id;
    let before = audit_page(&db, tenant.id, ALL).await.items.len();

    let mut tx = db.begin(tenant.id).await.unwrap();
    let token = tokens::create(&mut tx, tenant.admin, &random_hash(), 1, in_an_hour()).await;
    let token = token.unwrap().id;
    let outcome = hosts::revoke(&mut tx, user(tenant), host).await.unwrap();
    assert_eq!(outcome, RevokeOutcome::Revoked);
    drop(tx);

    // Nor does an enrollment that fails.
    let spent = db.enroll_host(&hash, new_host()).await;
    assert!(spent.is_err());

    let after = audit_page(&db, tenant.id, ALL).await.items;
    assert_eq!(after.len(), before, "{after:?}");
    let mut tx = db.begin(tenant.id).await.unwrap();
    let outcome = tokens::revoke(&mut tx, user(tenant), token).await.unwrap();
    assert_eq!(outcome, RevokeOutcome::NotFound);
}

#[tokio::test]
async fn a_change_that_changes_nothing_writes_no_entry() {
    let tenant = new_tenant().await;
    let db = db().await;
    let mut tx = db.begin(tenant.id).await.unwrap();
    let nowhere = Uuid::new_v4();
    let actor = user(tenant);
    let token = tokens::revoke(&mut tx, actor, TokenId(nowhere)).await;
    assert_eq!(token.unwrap(), RevokeOutcome::NotFound);
    let host = hosts::revoke(&mut tx, actor, HostId(nowhere)).await;
    assert_eq!(host.unwrap(), RevokeOutcome::NotFound);
    let session = patchfleet_db::SessionId(nowhere);
    sessions::delete(&mut tx, session, actor).await.unwrap();
    tx.commit().await.unwrap();
    let entries = audit_page(&db, tenant.id, ALL).await.items;
    assert!(
        entries.iter().all(|entry| entry.actor == Actor::System),
        "{entries:?}"
    );
}

#[tokio::test]
async fn a_repeated_revoke_writes_no_second_entry() {
    let tenant = new_tenant().await;
    let db = db().await;
    let (hash, token) = new_token(&db, tenant, 1, in_an_hour()).await;
    let host = db.enroll_host(&hash, new_host()).await.unwrap().host_id;
    for expected in [RevokeOutcome::Revoked, RevokeOutcome::AlreadyRevoked] {
        let mut tx = db.begin(tenant.id).await.unwrap();
        let actor = user(tenant);
        let of_token = tokens::revoke(&mut tx, actor, token.id).await.unwrap();
        let of_host = hosts::revoke(&mut tx, actor, host).await.unwrap();
        tx.commit().await.unwrap();
        assert_eq!((of_token, of_host), (expected, expected));
    }
    let entries = audit_page(&db, tenant.id, ALL).await.items;
    for action in ["enrollment_token.revoked", "host.revoked"] {
        let number = entries.iter().filter(|entry| entry.action == action);
        assert_eq!(number.count(), 1, "{action}");
    }
}

/// Bytes that are easy to find in whatever way they are written.
fn marked_hash(mark: u8) -> [u8; 32] {
    let mut hash = random_hash();
    hash[..8].fill(mark);
    hash
}

#[tokio::test]
async fn audit_details_never_hold_a_token_hash_or_password_hash() {
    let tenant: Tenant = new_tenant().await;
    let db = db().await;
    let mut provisioner = provisioner().await;
    let email = format!("{}@test.example", Uuid::new_v4());
    let member = provisioner
        .create_user(tenant.id, &email, "$argon2id$marked-password-hash")
        .await
        .unwrap();
    provisioner
        .add_membership(tenant.id, member, Role::Viewer)
        .await
        .unwrap();

    let (session_hash, token_hash) = (marked_hash(0xa7), marked_hash(0xb9));
    let actor = user(tenant);
    let mut tx = db.begin(tenant.id).await.unwrap();
    let session = sessions::create(&mut tx, member, &session_hash, in_an_hour()).await;
    let session = session.unwrap();
    sessions::delete(&mut tx, session, actor).await.unwrap();
    let token = tokens::create(&mut tx, tenant.admin, &token_hash, 1, in_an_hour()).await;
    let token = token.unwrap().id;
    tx.commit().await.unwrap();
    let host = db.enroll_host(&token_hash, new_host()).await.unwrap();
    let mut tx = db.begin(tenant.id).await.unwrap();
    tokens::revoke(&mut tx, actor, token).await.unwrap();
    hosts::revoke(&mut tx, actor, host.host_id).await.unwrap();
    tx.commit().await.unwrap();

    let entries = audit_page(&db, tenant.id, ALL).await.items;
    assert!(entries.len() >= 11, "{entries:?}");
    for entry in entries {
        let details = entry.details.to_string().to_lowercase();
        for secret in [
            // Hexadecimal, base64 and a list of numbers.
            "a7a7a7a7",
            "b9b9b9b9",
            "p6enp6en",
            "ubm5ubm5",
            "167,167",
            "185,185",
            "argon2",
            "marked-password-hash",
        ] {
            assert!(!details.contains(secret), "{}: {details}", entry.action);
        }
    }
}

#[tokio::test]
async fn audit_list_is_newest_first_and_tenant_scoped() {
    let (tenant, other) = (new_tenant().await, new_tenant().await);
    let db = db().await;
    let mut created = Vec::new();
    for _ in 0..3 {
        created.push(new_token(&db, tenant, 1, in_an_hour()).await.1.id.0);
        new_token(&db, other, 1, in_an_hour()).await;
    }
    created.reverse();
    let all = audit_page(&db, tenant.id, ALL).await.items;
    let newest: Vec<_> = all.iter().take(3).filter_map(|row| row.target_id).collect();
    assert_eq!(newest, created);
    assert!(all.is_sorted_by(|a, b| a.created_at >= b.created_at));
    // The tenant, its key, its admin and the membership; then the tokens.
    assert_eq!(all.len(), 7, "{all:?}");

    let first = Page {
        limit: 5,
        after: None,
    };
    let first = audit_page(&db, tenant.id, first).await;
    let rest = Page {
        after: first.next,
        ..ALL
    };
    let rest = audit_page(&db, tenant.id, rest).await;
    let ids = first.items.iter().chain(&rest.items).map(|row| row.id);
    let ids: Vec<_> = ids.collect();
    assert_eq!(ids, all.iter().map(|row| row.id).collect::<Vec<_>>());
    assert_eq!(rest.next, None);
}
