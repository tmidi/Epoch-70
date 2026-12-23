//! `GET /api/v1/audit-log`, and the entries that the other routes write.

// `allow-unwrap-in-tests` does not reach helper functions.
#![allow(clippy::unwrap_used)]

mod support;

use axum::http::Method;
use serde_json::{Value, json};
use support::{AUDIT_LOG, SESSION, Session, TOKENS, TestApp};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

async fn entries(app: &TestApp, session: &Session) -> Vec<Value> {
    let page = app
        .request(Method::GET, AUDIT_LOG, Some(session), None)
        .await
        .assert_status(200)
        .json();
    assert_eq!(page["next_cursor"], Value::Null);
    page["items"].as_array().unwrap().clone()
}

/// Runs a request that must succeed and returns the one entry it wrote.
async fn entry_of(
    app: &TestApp,
    reader: &Session,
    method: Method,
    path: &str,
    session: Option<&Session>,
    body: Option<Value>,
) -> (Value, Value) {
    let before = entries(app, reader).await;
    let response = app.request(method, path, session, body).await;
    assert!(response.status.is_success(), "{response:?}");
    let mut after = entries(app, reader).await;
    assert_eq!(after.len(), before.len() + 1);
    let newest = after.remove(0);
    assert_eq!(after, before);
    let answer = if response.text.is_empty() {
        Value::Null
    } else {
        response.json()
    };
    (newest, answer)
}

#[track_caller]
fn assert_entry(entry: &Value, actor: &Value, action: &str, target: &Value, details: Value) {
    let created_at = entry["created_at"].as_str().unwrap();
    let age = OffsetDateTime::now_utc() - OffsetDateTime::parse(created_at, &Rfc3339).unwrap();
    assert!(age.whole_seconds().abs() < 60, "{entry}");
    let target_type = action.split_once('.').unwrap().0;
    assert_eq!(
        *entry,
        json!({
            "id": entry["id"],
            "actor": { "type": "user", "id": actor },
            "action": action,
            "target": { "type": target_type, "id": target },
            "details": details,
            "created_at": created_at,
        })
    );
}

#[tokio::test]
async fn each_state_changing_route_writes_one_audit_entry_with_the_actor() {
    let app = TestApp::new().await;
    let tenant = app.tenant_with_users().await;
    let reader = app.login_as(tenant.user(patchfleet_db::Role::Viewer)).await;
    let admin = tenant.admin();
    let actor = json!(admin.id);

    let body = json!({ "email": admin.email, "password": support::PASSWORD });
    let (entry, _) = entry_of(&app, &reader, Method::POST, SESSION, None, Some(body)).await;
    assert_entry(
        &entry,
        &actor,
        "session.created",
        &entry["target"]["id"],
        json!({}),
    );

    let session = app.login_as(admin).await;
    let session_id = entries(&app, &reader).await[0]["target"]["id"].clone();
    let (entry, created) = entry_of(
        &app,
        &reader,
        Method::POST,
        TOKENS,
        Some(&session),
        Some(json!({ "max_uses": 2 })),
    )
    .await;
    let expires_at =
        OffsetDateTime::parse(created["expires_at"].as_str().unwrap(), &Rfc3339).unwrap();
    assert_entry(
        &entry,
        &actor,
        "enrollment_token.created",
        &created["id"],
        json!({ "max_uses": 2, "expires_at_unix": expires_at.unix_timestamp() }),
    );

    let path = format!("{TOKENS}/{}", created["id"].as_str().unwrap());
    let (entry, _) = entry_of(&app, &reader, Method::DELETE, &path, Some(&session), None).await;
    assert_entry(
        &entry,
        &actor,
        "enrollment_token.revoked",
        &created["id"],
        json!({}),
    );

    let (entry, _) = entry_of(&app, &reader, Method::DELETE, SESSION, Some(&session), None).await;
    assert_entry(&entry, &actor, "session.deleted", &session_id, json!({}));
}

#[tokio::test]
async fn the_actor_system_has_no_id() {
    let app = TestApp::new().await;
    let tenant = app.tenant_with_users().await;
    let session = app.login_as(tenant.admin()).await;
    let oldest = entries(&app, &session).await.pop().unwrap();
    assert_eq!(oldest["action"], "tenant.created");
    assert_eq!(oldest["actor"], json!({ "type": "system", "id": null }));
}

#[tokio::test]
async fn one_tenant_never_sees_anothers_entries() {
    let app = TestApp::new().await;
    let first = app.tenant_with_users().await;
    let second = app.tenant_with_users().await;
    let session = app.login_as(first.admin()).await;
    let stranger = app.login_as(second.admin()).await;
    app.request(Method::POST, TOKENS, Some(&session), Some(json!({})))
        .await
        .assert_status(201);

    for (session, tenant) in [(&session, &first), (&stranger, &second)] {
        let shown: Vec<Value> = entries(&app, session)
            .await
            .iter()
            .map(|entry| entry["id"].clone())
            .collect();
        let own: Vec<Value> = app
            .audit_entries(tenant.id)
            .await
            .iter()
            .map(|entry| json!(entry.id))
            .collect();
        assert_eq!(shown, own);
    }
    let seen = Value::from(entries(&app, &stranger).await).to_string();
    assert!(!seen.contains(&first.id.to_string()));
    assert!(!seen.contains(&first.admin().id.to_string()));
}

#[tokio::test]
async fn entries_are_newest_first() {
    let app = TestApp::new().await;
    let tenant = app.tenant_with_users().await;
    let session = app.login_as(tenant.admin()).await;
    let all = entries(&app, &session).await;
    assert_eq!(all[0]["action"], "session.created");
    assert_eq!(all[all.len() - 1]["action"], "tenant.created");
    let ids: Vec<&str> = all
        .iter()
        .map(|entry| entry["id"].as_str().unwrap())
        .collect();
    assert!(ids.is_sorted_by(|newer, older| newer > older), "{ids:?}");

    // Page by page, the same.
    let mut paged = Vec::new();
    let mut query = "?limit=3".to_owned();
    while paged.len() < all.len() {
        let page = app
            .request(
                Method::GET,
                &format!("{AUDIT_LOG}{query}"),
                Some(&session),
                None,
            )
            .await
            .assert_status(200)
            .json();
        paged.extend(page["items"].as_array().unwrap().clone());
        match page["next_cursor"].as_str() {
            Some(cursor) => query = format!("?limit=3&cursor={cursor}"),
            None => break,
        }
    }
    assert_eq!(paged, all);
}
