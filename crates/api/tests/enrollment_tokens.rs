//! `/api/v1/enrollment-tokens`: creation, limits, the list and revocation.

// `allow-unwrap-in-tests` does not reach helper functions.
#![allow(clippy::unwrap_used)]

mod support;

use std::collections::BTreeSet;

use axum::http::Method;
use patchfleet_db::testing::TestDatabase;
use patchfleet_protocol::encoding::{b64url_decode, b64url_encode};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use support::{AUDIT_LOG, Session, TOKENS, Tenant, TestApp, hex};
use time::format_description::well_known::Rfc3339;
use time::{Duration, OffsetDateTime};
use uuid::Uuid;

async fn admin(app: &TestApp) -> (Tenant, Session) {
    let tenant = app.tenant_with_users().await;
    let session = app.login_as(tenant.admin()).await;
    (tenant, session)
}

async fn create(app: &TestApp, session: &Session, body: Value) -> Value {
    app.request(Method::POST, TOKENS, Some(session), Some(body))
        .await
        .assert_status(201)
        .json()
}

async fn list(app: &TestApp, session: &Session, query: &str) -> Value {
    app.request(
        Method::GET,
        &format!("{TOKENS}{query}"),
        Some(session),
        None,
    )
    .await
    .assert_status(200)
    .json()
}

#[tokio::test]
async fn the_token_is_shown_once() {
    let app = TestApp::new().await;
    let (tenant, session) = admin(&app).await;

    let created = create(&app, &session, json!({ "max_uses": 3 })).await;

    let token = created["token"].as_str().unwrap();
    let secret = b64url_decode(token.strip_prefix("pfe_").unwrap()).unwrap();
    assert_eq!(secret.len(), 32);
    let stored = &app.tokens(tenant.id).await[0];
    assert_eq!(
        created,
        json!({
            "id": stored.id,
            "token": token,
            "max_uses": 3,
            "expires_at": created["expires_at"],
        })
    );

    // The hash of the whole text, as a host will send it.
    let hash = Sha256::digest(token);
    let page = list(&app, &session, "").await;
    let audit = app
        .request(Method::GET, AUDIT_LOG, Some(&session), None)
        .await
        .text;
    for text in [page.to_string(), audit] {
        for secret in [&token[4..], &hex(&hash), &b64url_encode(&hash)] {
            assert!(!text.contains(secret), "{text}");
        }
    }
    assert_eq!(
        page,
        json!({
            "items": [{
                "id": stored.id,
                "max_uses": 3,
                "use_count": 0,
                "expires_at": created["expires_at"],
                "revoked_at": null,
                "created_by": tenant.admin().id,
                "created_at": page["items"][0]["created_at"],
            }],
            "next_cursor": null,
        })
    );

    let created_at = page["items"][0]["created_at"].as_str().unwrap();
    let created_at = OffsetDateTime::parse(created_at, &Rfc3339).unwrap();
    assert_eq!(created_at, stored.created_at);

    let database = TestDatabase::shared();
    assert_eq!(
        database.columns_containing(&hex(&hash)).await,
        ["enrollment_tokens.token_hash"]
    );
    for spelling in [
        token[4..].to_owned(),
        hex(&secret),
        hex(token.as_bytes()),
        b64url_encode(&hash),
    ] {
        let found = database.columns_containing(&spelling).await;
        assert!(found.is_empty(), "{found:?}");
    }
}

#[tokio::test]
async fn defaults_are_one_use_and_24_hours() {
    let app = TestApp::new().await;
    let (tenant, session) = admin(&app).await;
    for body in [
        json!({}),
        json!({ "max_uses": null, "expires_in_seconds": null }),
    ] {
        assert_eq!(create(&app, &session, body).await["max_uses"], 1);
        let stored = &app.tokens(tenant.id).await[0];
        assert_eq!(stored.max_uses, 1);
        let lifetime = stored.expires_at - OffsetDateTime::now_utc();
        assert!(
            lifetime > Duration::minutes(24 * 60 - 1) && lifetime <= Duration::hours(24),
            "{lifetime}"
        );
    }
}

#[tokio::test]
async fn limits_are_enforced() {
    let app = TestApp::new().await;
    let (tenant, session) = admin(&app).await;
    const WEEK: i64 = 7 * 24 * 60 * 60;
    for body in [
        json!({ "max_uses": 0 }),
        json!({ "max_uses": -1 }),
        json!({ "max_uses": 10_001 }),
        json!({ "max_uses": 4_294_967_297_u64 }),
        json!({ "max_uses": 1.5 }),
        json!({ "max_uses": "1" }),
        json!({ "expires_in_seconds": 0 }),
        json!({ "expires_in_seconds": -60 }),
        json!({ "expires_in_seconds": 59 }),
        json!({ "expires_in_seconds": WEEK + 1 }),
        json!({ "expires_in_seconds": u64::MAX }),
        // A misspelt limit must not mean the default.
        json!({ "max_use": 5 }),
        json!([]),
    ] {
        app.request(Method::POST, TOKENS, Some(&session), Some(body))
            .await
            .assert_error(400, "invalid_request");
    }
    assert!(app.tokens(tenant.id).await.is_empty());

    for (max_uses, seconds) in [(1, 60), (10_000, WEEK)] {
        let body = json!({ "max_uses": max_uses, "expires_in_seconds": seconds });
        create(&app, &session, body).await;
        let stored = &app.tokens(tenant.id).await[0];
        assert_eq!(stored.max_uses, max_uses);
        let left = (stored.expires_at - OffsetDateTime::now_utc()).whole_seconds();
        assert!((seconds - 30..=seconds).contains(&left), "{left}");
    }
}

#[tokio::test]
async fn one_tenant_cannot_list_or_revoke_anothers_token() {
    let app = TestApp::new().await;
    let (tenant, session) = admin(&app).await;
    let (_, stranger) = admin(&app).await;
    // The older one comes after the newer one's ID in the list.
    create(&app, &session, json!({})).await;
    let id = create(&app, &session, json!({})).await["id"].clone();
    let path = format!("{TOKENS}/{}", id.as_str().unwrap());
    let entries = app.audit_entries(tenant.id).await.len();

    assert_eq!(list(&app, &stranger, "").await["items"], json!([]));
    // Nor does a cursor open anything: one that every ID comes after, and the ID of
    // the other tenant's newer token.
    let newer: Uuid = id.as_str().unwrap().parse().unwrap();
    for (cursor, own) in [([0xff; 16], 2), (newer.into_bytes(), 1)] {
        let query = format!("?cursor={}", b64url_encode(&cursor));
        let page = list(&app, &stranger, &query).await;
        assert_eq!(page, json!({ "items": [], "next_cursor": null }));
        // The tenant itself does get tokens with it.
        let page = list(&app, &session, &query).await;
        assert_eq!(page["items"].as_array().unwrap().len(), own);
    }
    app.request(Method::DELETE, &path, Some(&stranger), None)
        .await
        .assert_error(404, "not_found");

    let tokens = app.tokens(tenant.id).await;
    assert_eq!(tokens.len(), 2);
    assert!(tokens.iter().all(|token| token.revoked_at.is_none()));
    assert_eq!(app.audit_entries(tenant.id).await.len(), entries);
}

#[tokio::test]
async fn an_unknown_or_malformed_id_is_404() {
    let app = TestApp::new().await;
    let (_, session) = admin(&app).await;
    for id in [&Uuid::now_v7().to_string(), "x", "%00", "%ff"] {
        app.request(
            Method::DELETE,
            &format!("{TOKENS}/{id}"),
            Some(&session),
            None,
        )
        .await
        .assert_error(404, "not_found");
    }
}

#[tokio::test]
async fn revoking_twice_is_204_with_one_audit_entry() {
    let app = TestApp::new().await;
    let (tenant, session) = admin(&app).await;
    let id = create(&app, &session, json!({})).await["id"].clone();
    let path = format!("{TOKENS}/{}", id.as_str().unwrap());

    for _ in 0..2 {
        let revoked = app
            .request(Method::DELETE, &path, Some(&session), None)
            .await
            .assert_status(204);
        assert!(revoked.text.is_empty());
    }

    assert!(app.tokens(tenant.id).await[0].revoked_at.is_some());
    let entries = app.audit_entries(tenant.id).await;
    let revocations = entries
        .iter()
        .filter(|entry| entry.action == "enrollment_token.revoked");
    assert_eq!(revocations.count(), 1);
    // The list keeps it.
    let page = list(&app, &session, "").await;
    assert!(page["items"][0]["revoked_at"].is_string(), "{page}");
}

#[tokio::test]
async fn pagination_walks_every_token_once() {
    let app = TestApp::new().await;
    let (_, session) = admin(&app).await;
    let mut created = BTreeSet::new();
    for _ in 0..5 {
        created.insert(create(&app, &session, json!({})).await["id"].to_string());
    }

    let mut seen = Vec::new();
    let mut sizes = Vec::new();
    let mut query = "?limit=2".to_owned();
    loop {
        let page = list(&app, &session, &query).await;
        let items = page["items"].as_array().unwrap();
        sizes.push(items.len());
        seen.extend(items.iter().map(|item| item["id"].to_string()));
        match page["next_cursor"].as_str() {
            Some(cursor) => query = format!("?limit=2&cursor={cursor}"),
            None => break,
        }
        assert!(sizes.len() < 10, "the pages do not end");
    }

    assert_eq!(sizes, [2, 2, 1]);
    // Newest first: the IDs are UUIDv7.
    assert!(seen.is_sorted_by(|newer, older| newer > older), "{seen:?}");
    assert_eq!(BTreeSet::from_iter(seen), created);

    // A full last page has no next one.
    let page = list(&app, &session, "?limit=5").await;
    assert_eq!(page["next_cursor"], Value::Null);
}

#[tokio::test]
async fn a_bad_cursor_or_limit_is_400() {
    let app = TestApp::new().await;
    let (_, session) = admin(&app).await;
    let short = b64url_encode(&[1; 15]);
    let long = b64url_encode(&[1; 17]);
    let padded = format!("{}==", b64url_encode(&[1; 16]));
    let plain = Uuid::now_v7().to_string();
    for query in [
        "limit=0",
        "limit=201",
        "limit=-1",
        "limit=",
        "limit=x",
        "limit=4294967297",
        "limit=1&limit=2",
        "cursor=",
        "cursor=x",
        "cursor=%00",
        "cursor=%ff",
        &format!("cursor={short}"),
        &format!("cursor={long}"),
        &format!("cursor={padded}"),
        &format!("cursor={plain}"),
    ] {
        for path in [TOKENS, AUDIT_LOG] {
            app.request(
                Method::GET,
                &format!("{path}?{query}"),
                Some(&session),
                None,
            )
            .await
            .assert_error(400, "invalid_request");
        }
    }
    for limit in [1, 200] {
        list(&app, &session, &format!("?limit={limit}")).await;
    }
}
