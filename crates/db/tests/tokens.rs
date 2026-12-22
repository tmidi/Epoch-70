//! Enrollment tokens: every way to use one that must fail, and races for the last
//! use. Needs `just up`.

// `allow-unwrap-in-tests` does not reach the helper functions of this file.
#![allow(clippy::unwrap_used)]

mod support;

use std::sync::Arc;

use patchfleet_db::{
    Db, EnrollError, Enrolled, HostStatus, Page, RevokeOutcome, TenantId, TokenId, hosts, tokens,
};
use support::{
    ALL, Tenant, count, db, in_an_hour, new_host, new_tenant, new_token, provisioner, random_hash,
    suspend, user,
};
use time::{Duration, OffsetDateTime};
use tokio::sync::Barrier;

/// The hosts of the tenant, and the uses of all its tokens.
async fn hosts_and_uses(tenant: TenantId) -> (i64, i64) {
    (
        count(tenant, "SELECT count(*) FROM hosts WHERE tenant_id = $1").await,
        count(
            tenant,
            "SELECT sum(use_count) FROM enrollment_tokens WHERE tenant_id = $1",
        )
        .await,
    )
}

#[track_caller]
fn assert_invalid(result: Result<Enrolled, EnrollError>) {
    assert!(
        matches!(result, Err(EnrollError::TokenInvalid)),
        "{result:?}"
    );
}

async fn revoke(db: &Db, tenant: Tenant, id: TokenId) -> RevokeOutcome {
    let mut tx = db.begin(tenant.id).await.unwrap();
    let outcome = tokens::revoke(&mut tx, user(tenant), id).await.unwrap();
    tx.commit().await.unwrap();
    outcome
}

#[tokio::test]
async fn a_valid_token_enrolls_a_host() {
    let tenant = new_tenant().await;
    let db = db().await;
    let (hash, token) = new_token(&db, tenant, 1, in_an_hour()).await;
    assert_eq!((token.max_uses, token.use_count), (1, 0));
    assert_eq!(token.created_by, tenant.admin);
    assert_eq!(token.revoked_at, None);

    let host = new_host();
    let enrolled = db.enroll_host(&hash, host.clone()).await.unwrap();
    assert_eq!(enrolled.tenant_id, tenant.id);
    let key = provisioner().await.active_signing_key(tenant.id).await;
    let key = key.unwrap().unwrap();
    assert_eq!(enrolled.signing_key_id, key.id);
    assert_eq!(enrolled.signing_public_key, key.public_key);
    assert_eq!(hosts_and_uses(tenant.id).await, (1, 1));

    let found = db.host_lookup(enrolled.host_id).await.unwrap().unwrap();
    assert_eq!(found.status, HostStatus::Active);
    let as_described = count(
        tenant.id,
        "SELECT count(*) FROM hosts h JOIN enrollment_tokens t ON t.id = h.enrolled_with
         WHERE h.tenant_id = $1 AND (hostname, os_id, os_version, architecture)
                                    = ('web-1', 'debian', '13', 'amd64')",
    )
    .await;
    assert_eq!(as_described, 1);
}

#[tokio::test]
async fn an_expired_token_fails() {
    let tenant = new_tenant().await;
    let db = db().await;
    let past = OffsetDateTime::now_utc() - Duration::SECOND;
    let (hash, _) = new_token(&db, tenant, 1, past).await;
    assert_invalid(db.enroll_host(&hash, new_host()).await);
    assert_eq!(hosts_and_uses(tenant.id).await, (0, 0));
}

#[tokio::test]
async fn an_exhausted_token_fails() {
    let tenant = new_tenant().await;
    let db = db().await;
    let (hash, _) = new_token(&db, tenant, 2, in_an_hour()).await;
    for _ in 0..2 {
        db.enroll_host(&hash, new_host()).await.unwrap();
    }
    assert_invalid(db.enroll_host(&hash, new_host()).await);
    assert_eq!(hosts_and_uses(tenant.id).await, (2, 2));
}

#[tokio::test]
async fn a_revoked_token_fails() {
    let tenant = new_tenant().await;
    let db = db().await;
    let (hash, token) = new_token(&db, tenant, 5, in_an_hour()).await;
    assert_eq!(revoke(&db, tenant, token.id).await, RevokeOutcome::Revoked);
    assert_eq!(
        revoke(&db, tenant, token.id).await,
        RevokeOutcome::AlreadyRevoked
    );
    assert_invalid(db.enroll_host(&hash, new_host()).await);
    assert_eq!(hosts_and_uses(tenant.id).await, (0, 0));
}

#[tokio::test]
async fn an_unknown_token_fails() {
    assert_invalid(db().await.enroll_host(&random_hash(), new_host()).await);
}

#[tokio::test]
async fn a_token_of_a_suspended_tenant_fails() {
    let tenant = new_tenant().await;
    let db = db().await;
    let (hash, _) = new_token(&db, tenant, 1, in_an_hour()).await;
    suspend(tenant.id).await;
    assert_invalid(db.enroll_host(&hash, new_host()).await);
    assert_eq!(hosts_and_uses(tenant.id).await, (0, 0));
}

#[tokio::test]
async fn a_failed_enrollment_leaves_no_host_and_no_use() {
    let tenant = new_tenant().await;
    let db = db().await;
    let (hash, _) = new_token(&db, tenant, 5, in_an_hour()).await;
    let host = new_host();
    db.enroll_host(&hash, host.clone()).await.unwrap();
    let result = db.enroll_host(&hash, host).await;
    assert!(
        matches!(result, Err(EnrollError::DuplicateKey)),
        "{result:?}"
    );
    assert_eq!(hosts_and_uses(tenant.id).await, (1, 1));
}

#[tokio::test]
async fn a_tenant_without_a_signing_key_cannot_enroll() {
    let tenant = new_tenant().await;
    support::as_owner(
        tenant.id,
        "UPDATE tenant_signing_keys SET status = 'retired' WHERE tenant_id = $1",
    )
    .await;
    let db = db().await;
    let (hash, _) = new_token(&db, tenant, 1, in_an_hour()).await;
    let result = db.enroll_host(&hash, new_host()).await;
    assert!(
        matches!(result, Err(EnrollError::NoSigningKey)),
        "{result:?}"
    );
    assert_eq!(hosts_and_uses(tenant.id).await, (0, 0));
}

/// Enrolls one host over each connection pool in `dbs`, all released together,
/// and returns how many succeeded. The others must report an invalid token.
async fn race(dbs: &[Db], hash: [u8; 32]) -> i64 {
    let barrier = Arc::new(Barrier::new(dbs.len()));
    let racers: Vec<_> = dbs
        .iter()
        .map(|db| {
            let (db, barrier) = (db.clone(), barrier.clone());
            tokio::spawn(async move {
                barrier.wait().await;
                db.enroll_host(&hash, new_host()).await
            })
        })
        .collect();
    let mut enrolled = 0;
    for racer in racers {
        match racer.await.unwrap() {
            Ok(_) => enrolled += 1,
            result => assert_invalid(result),
        }
    }
    enrolled
}

#[tokio::test(flavor = "multi_thread")]
async fn two_simultaneous_uses_of_a_single_use_token_enroll_exactly_one_host() {
    let dbs = support::dbs(2).await;
    let tenant = new_tenant().await;
    for round in 1..=50 {
        let (hash, _) = new_token(&dbs[0], tenant, 1, in_an_hour()).await;
        assert_eq!(race(&dbs, hash).await, 1, "round {round}");
        let total = hosts_and_uses(tenant.id).await;
        assert_eq!(total, (round, round), "round {round}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn sixteen_racers_for_three_uses_enroll_exactly_three() {
    let dbs = support::dbs(16).await;
    let tenant = new_tenant().await;
    for round in 1..=10 {
        let (hash, _) = new_token(&dbs[0], tenant, 3, in_an_hour()).await;
        assert_eq!(race(&dbs, hash).await, 3, "round {round}");
        let total = hosts_and_uses(tenant.id).await;
        assert_eq!(total, (3 * round, 3 * round), "round {round}");
    }
}

/// Eight clients enroll one host after the other while the token is revoked.
#[tokio::test(flavor = "multi_thread")]
async fn a_revoke_racing_an_enrollment_never_enrolls_after_the_revoke() {
    let dbs = support::dbs(9).await;
    let (revoker, clients) = dbs.split_first().unwrap();
    let tenant = new_tenant().await;
    let mut all_enrolled = 0;
    for round in 1..=20 {
        // More uses than there are attempts: only the revoke can stop them.
        let (hash, token) = new_token(revoker, tenant, 1000, in_an_hour()).await;
        let barrier = Arc::new(Barrier::new(dbs.len()));
        let clients: Vec<_> = clients
            .iter()
            .map(|db| {
                let (db, barrier) = (db.clone(), barrier.clone());
                tokio::spawn(async move {
                    let mut hosts = Vec::new();
                    barrier.wait().await;
                    for _ in 0..100 {
                        match db.enroll_host(&hash, new_host()).await {
                            Ok(enrolled) => hosts.push(enrolled.host_id),
                            result => {
                                assert_invalid(result);
                                return hosts;
                            }
                        }
                    }
                    panic!("the revoke did not stop the enrollments");
                })
            })
            .collect();
        barrier.wait().await;
        let outcome = revoke(revoker, tenant, token.id).await;
        assert_eq!(outcome, RevokeOutcome::Revoked);
        assert_invalid(revoker.enroll_host(&hash, new_host()).await);

        let mut enrolled = Vec::new();
        for client in clients {
            enrolled.extend(client.await.unwrap());
        }
        let mut tx = revoker.begin(tenant.id).await.unwrap();
        for id in &enrolled {
            let host = hosts::get(&mut tx, *id).await.unwrap();
            assert!(host.is_some(), "round {round}: no row for {id}");
        }
        let newest = Page {
            limit: 1,
            after: None,
        };
        let listed = tokens::list(&mut tx, newest).await.unwrap().items;
        assert_eq!(listed[0].id, token.id);
        let uses = usize::try_from(listed[0].use_count).unwrap();
        assert_eq!(uses, enrolled.len(), "round {round}");
        all_enrolled += uses;
        // Nor is there a host that nobody was told about.
        let (rows, _) = hosts_and_uses(tenant.id).await;
        assert_eq!(
            usize::try_from(rows).unwrap(),
            all_enrolled,
            "round {round}"
        );
    }
    assert!(all_enrolled > 0, "no enrollment came before a revoke");
}

#[tokio::test]
async fn listing_tokens_never_shows_another_tenant() {
    let (a, b) = (new_tenant().await, new_tenant().await);
    let db = db().await;
    let (_, of_a) = new_token(&db, a, 1, in_an_hour()).await;
    let (_, of_b) = new_token(&db, b, 1, in_an_hour()).await;
    for (tenant, own, other) in [(a, &of_a, &of_b), (b, &of_b, &of_a)] {
        // Also when the other tenant's token is given as the place to go on from.
        for after in [None, Some(other.id.0)] {
            let mut tx = db.begin(tenant.id).await.unwrap();
            let page = Page { after, ..ALL };
            let listed = tokens::list(&mut tx, page).await.unwrap().items;
            assert!(listed.iter().all(|token| token.id == own.id), "{listed:?}");
            assert!(after.is_some() || listed.len() == 1, "{listed:?}");
        }
    }
}

#[tokio::test]
async fn revoking_another_tenants_token_is_not_found() {
    let (a, b) = (new_tenant().await, new_tenant().await);
    let db = db().await;
    let (hash, token) = new_token(&db, b, 1, in_an_hour()).await;
    assert_eq!(revoke(&db, a, token.id).await, RevokeOutcome::NotFound);
    db.enroll_host(&hash, new_host()).await.unwrap();
}

#[tokio::test]
async fn list_pages_do_not_repeat_or_skip() {
    let tenant = new_tenant().await;
    let db = db().await;
    let mut created = Vec::new();
    for _ in 0..6 {
        created.push(new_token(&db, tenant, 1, in_an_hour()).await.1.id);
    }
    created.sort_unstable();
    created.reverse();

    let mut tx = db.begin(tenant.id).await.unwrap();
    // The last page is full in one case and not in the other.
    for (limit, sizes) in [(2, vec![2, 2, 2]), (4, vec![4, 2]), (6, vec![6])] {
        let mut after = None;
        let (mut seen, mut pages) = (Vec::new(), Vec::new());
        loop {
            let page = Page { limit, after };
            let page = tokens::list(&mut tx, page).await.unwrap();
            pages.push(page.items.len());
            seen.extend(page.items.iter().map(|token| token.id));
            after = page.next;
            if after.is_none() {
                break;
            }
        }
        assert_eq!(seen, created, "pages of {limit}");
        assert_eq!(pages, sizes, "pages of {limit}");
    }
}
