//! Unsafe methods need the CSRF token of the session that the cookie belongs to.

mod support;

use axum::http::Method;
use patchfleet_db::{TenantId, TokenId};
use patchfleet_protocol::encoding::b64url_encode;
use serde_json::{Value, json};
use support::{AUDIT_LOG, SESSION, Session, TOKENS, TestApp, build};

/// Every route behind a session that changes something.
fn unsafe_routes(token: TokenId) -> [(Method, String, Option<Value>); 3] {
    [
        (Method::POST, TOKENS.to_owned(), Some(json!({}))),
        (Method::DELETE, format!("{TOKENS}/{token}"), None),
        (Method::DELETE, SESSION.to_owned(), None),
    ]
}

/// A tenant's admin with a session, and one token.
async fn admin_with_token(app: &TestApp) -> (TenantId, Session, TokenId) {
    let tenant = app.tenant_with_users().await;
    let session = app.login_as(tenant.admin()).await;
    app.request(Method::POST, TOKENS, Some(&session), Some(json!({})))
        .await
        .assert_status(201);
    let token = app.tokens(tenant.id).await[0].id;
    (tenant.id, session, token)
}

/// Sends every unsafe route with `session`'s cookie and `csrf`, and fails unless
/// each is refused and nothing has changed.
async fn assert_all_refused(
    app: &TestApp,
    (tenant, session, token): &(TenantId, Session, TokenId),
    csrf: Option<&str>,
) {
    let entries = app.audit_entries(*tenant).await.len();
    for (method, path, body) in unsafe_routes(*token) {
        app.send(build(method, &path, Some(&session.cookie), csrf, body))
            .await
            .assert_error(403, "csrf_failed");
    }
    assert_eq!(app.audit_entries(*tenant).await.len(), entries);
    let tokens = app.tokens(*tenant).await;
    assert_eq!(tokens.len(), 1);
    assert_eq!(tokens[0].revoked_at, None);
    // The session is still there.
    app.request(Method::GET, AUDIT_LOG, Some(session), None)
        .await
        .assert_status(200);
}

#[tokio::test]
async fn without_the_header_it_is_refused() {
    let app = TestApp::new().await;
    let admin = admin_with_token(&app).await;
    assert_all_refused(&app, &admin, None).await;
}

#[tokio::test]
async fn with_another_sessions_token_it_is_refused() {
    let app = TestApp::new().await;
    let admin = admin_with_token(&app).await;
    let (_, stranger, _) = admin_with_token(&app).await;
    assert_all_refused(&app, &admin, Some(&stranger.csrf)).await;
}

#[tokio::test]
async fn with_a_malformed_token_it_is_refused() {
    let app = TestApp::new().await;
    let admin = admin_with_token(&app).await;
    let good = admin.1.csrf.clone();
    for bad in [
        "",
        "x",
        &good[..good.len() - 1],
        &good[..10],
        &format!("{good}="),
        &b64url_encode(&[0; 32]),
        // Known to whoever has the cookie.
        &admin.1.cookie,
    ] {
        assert_all_refused(&app, &admin, Some(bad)).await;
    }

    // Twice, of which one is right.
    let mut request = build(
        Method::POST,
        TOKENS,
        Some(&admin.1.cookie),
        Some(&good),
        Some(json!({})),
    );
    request
        .headers_mut()
        .append("X-CSRF-Token", "x".parse().unwrap());
    app.send(request).await.assert_error(403, "csrf_failed");
}

#[tokio::test]
async fn safe_methods_need_no_token() {
    let app = TestApp::new().await;
    let (_, session, _) = admin_with_token(&app).await;
    for method in [Method::GET, Method::HEAD] {
        for path in [TOKENS, AUDIT_LOG] {
            app.send(build(
                method.clone(),
                path,
                Some(&session.cookie),
                None,
                None,
            ))
            .await
            .assert_status(200);
        }
    }
}
