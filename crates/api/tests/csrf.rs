//! Unsafe methods need the CSRF token of the session that the cookie belongs to.

// `allow-unwrap-in-tests` does not reach helper functions.
#![allow(clippy::unwrap_used)]

mod support;

use axum::http::Method;
use patchfleet_db::{Actor, HostId, HostStatus, Role, TenantId, TokenId, UserId, sessions};
use patchfleet_protocol::encoding::{b64url_decode, b64url_encode};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use support::{AUDIT_LOG, HOSTS, SESSION, Session, TOKENS, Tenant, TestApp, build};
use time::{Duration, OffsetDateTime};

/// Every route behind a session that changes something.
fn unsafe_routes(token: TokenId, host: HostId) -> [(Method, String, Option<Value>); 4] {
    [
        (Method::POST, TOKENS.to_owned(), Some(json!({}))),
        (Method::DELETE, format!("{TOKENS}/{token}"), None),
        (Method::POST, format!("{HOSTS}/{host}/revoke"), None),
        (Method::DELETE, SESSION.to_owned(), None),
    ]
}

/// A tenant's admin with a session, one token and one host.
struct Admin {
    id: UserId,
    tenant: TenantId,
    session: Session,
    token: TokenId,
    host: HostId,
}

async fn admin_with_token_and_host(app: &TestApp) -> Admin {
    admin_of(app, &app.tenant_with_users().await).await
}

/// The admin of `tenant`, which has no token or host yet.
async fn admin_of(app: &TestApp, tenant: &Tenant) -> Admin {
    let session = app.login_as(tenant.admin()).await;
    // The host's token is the one: it stays when it is used up.
    let host = app.enrolled_agent(tenant).await.host_id;
    let token = app.tokens(tenant.id).await[0].id;
    Admin {
        id: tenant.admin().id,
        tenant: tenant.id,
        session,
        token,
        host,
    }
}

/// Sends every unsafe route with `session`'s cookie and `csrf`, and fails unless
/// each is refused and nothing has changed.
async fn assert_all_refused(app: &TestApp, admin: &Admin, csrf: Option<&str>) {
    let Admin {
        tenant, session, ..
    } = admin;
    let entries = app.audit_entries(*tenant).await.len();
    for (method, path, body) in unsafe_routes(admin.token, admin.host) {
        app.send(build(method, &path, Some(&session.cookie), csrf, body))
            .await
            .assert_error(403, "csrf_failed");
    }
    assert_eq!(app.audit_entries(*tenant).await.len(), entries);
    let tokens = app.tokens(*tenant).await;
    assert_eq!(tokens.len(), 1);
    assert_eq!(tokens[0].revoked_at, None);
    let host = app.host(*tenant, admin.host).await.unwrap();
    assert_eq!(host.status, HostStatus::Active);
    // The session is still there.
    app.request(Method::GET, AUDIT_LOG, Some(session), None)
        .await
        .assert_status(200);
}

#[tokio::test]
async fn without_the_header_it_is_refused() {
    let app = TestApp::new().await;
    let admin = admin_with_token_and_host(&app).await;
    assert_all_refused(&app, &admin, None).await;
}

#[tokio::test]
async fn with_another_sessions_token_it_is_refused() {
    let app = TestApp::new().await;
    let admin = admin_with_token_and_host(&app).await;
    let stranger = admin_with_token_and_host(&app).await.session;
    assert_all_refused(&app, &admin, Some(&stranger.csrf)).await;
}

#[tokio::test]
async fn with_a_malformed_token_it_is_refused() {
    let app = TestApp::new().await;
    let admin = admin_with_token_and_host(&app).await;
    let good = admin.session.csrf.clone();
    for bad in [
        "",
        "x",
        &good[..good.len() - 1],
        &good[..10],
        &format!("{good}="),
        &b64url_encode(&[0; 32]),
        // Known to whoever has the cookie.
        &admin.session.cookie,
    ] {
        assert_all_refused(&app, &admin, Some(bad)).await;
    }

    // Twice, of which one is right.
    let mut request = build(
        Method::POST,
        TOKENS,
        Some(&admin.session.cookie),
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
    let session = admin_with_token_and_host(&app).await.session;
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

/// Whoever can run SQL as the services' role can do this with a session of their
/// own: they know its cookie and its CSRF token.
#[tokio::test]
async fn a_session_row_moved_to_another_member_cannot_change_anything() {
    let app = TestApp::new().await;
    let own = app.tenant_with_users().await;
    let same_tenant = admin_of(&app, &own).await;
    let other_tenant = admin_with_token_and_host(&app).await;
    for target in [same_tenant, other_tenant] {
        let viewer = app.login_as(own.user(Role::Viewer)).await;
        app.request(Method::GET, TOKENS, Some(&viewer), None)
            .await
            .assert_error(403, "forbidden");

        let hash = Sha256::digest(b64url_decode(&viewer.cookie).unwrap()).into();
        let row = app.db.session_lookup(&hash).await.unwrap().unwrap();
        let mut tx = app.db.begin(own.id).await.unwrap();
        sessions::delete(&mut tx, row.session_id, Actor::User(row.user_id))
            .await
            .unwrap();
        tx.commit().await.unwrap();
        let expires_at = OffsetDateTime::now_utc() + Duration::HOUR;
        let mut tx = app.db.begin(target.tenant).await.unwrap();
        sessions::create(&mut tx, target.id, &hash, expires_at)
            .await
            .unwrap();
        tx.commit().await.unwrap();

        // The cookie now reads as the admin: a viewer may not list tokens.
        let listed = app
            .request(Method::GET, TOKENS, Some(&viewer), None)
            .await
            .assert_status(200)
            .json();
        assert_eq!(listed["items"][0]["id"], target.token.to_string());

        let csrf = viewer.csrf.clone();
        let moved = Admin {
            session: viewer,
            ..target
        };
        assert_all_refused(&app, &moved, Some(&csrf)).await;
    }
}
