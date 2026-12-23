//! Who may use which route.

// `allow-unwrap-in-tests` does not reach helper functions.
#![allow(clippy::unwrap_used)]

mod support;

use axum::body::Body;
use axum::http::{Method, Request};
use patchfleet_db::{HostId, HostStatus, Role, TokenId};
use serde_json::{Value, json};
use support::{AUDIT_LOG, HOSTS, ROLES, SESSION, Session, TOKENS, TestApp};

type Route = (Method, String, Option<Value>, u16, &'static [Role]);

/// Every route behind a session: what to send, the status when it is allowed and
/// who is allowed. The logout is last, because it ends the session.
fn protected_routes(token: TokenId, host: HostId) -> [Route; 6] {
    let admin: &[Role] = &[Role::Admin];
    [
        (Method::GET, AUDIT_LOG.to_owned(), None, 200, &ROLES),
        (Method::GET, TOKENS.to_owned(), None, 200, admin),
        (Method::POST, TOKENS.to_owned(), Some(json!({})), 201, admin),
        (
            Method::DELETE,
            format!("{TOKENS}/{token}"),
            None,
            204,
            admin,
        ),
        (
            Method::POST,
            format!("{HOSTS}/{host}/revoke"),
            None,
            204,
            admin,
        ),
        (Method::DELETE, SESSION.to_owned(), None, 204, &ROLES),
    ]
}

async fn token_of(app: &TestApp, admin: &Session) -> TokenId {
    let created = app
        .request(Method::POST, TOKENS, Some(admin), Some(json!({})))
        .await
        .assert_status(201);
    created.json()["id"].as_str().unwrap().parse().unwrap()
}

#[tokio::test]
async fn each_role_can_do_what_the_table_says() {
    let app = TestApp::new().await;
    let tenant = app.tenant_with_users().await;
    let admin = app.login_as(tenant.admin()).await;
    for role in ROLES {
        let token = token_of(&app, &admin).await;
        let host = app.enrolled_agent(&tenant).await.host_id;
        let session = app.login_as(tenant.user(role)).await;
        for (method, path, body, status, allowed) in protected_routes(token, host) {
            let before = app.audit_entries(tenant.id).await.len();
            let what = format!("{role:?} {method} {path}");
            let response = app.request(method, &path, Some(&session), body).await;
            if allowed.contains(&role) {
                assert_eq!(response.status.as_u16(), status, "{what}: {response:?}");
            } else {
                assert_eq!(response.status.as_u16(), 403, "{what}: {response:?}");
                response.assert_error(403, "forbidden");
                assert_eq!(app.audit_entries(tenant.id).await.len(), before, "{what}");
            }
        }
    }
}

#[tokio::test]
async fn the_role_is_checked_before_the_request_is_read() {
    let app = TestApp::new().await;
    let tenant = app.tenant_with_users().await;
    let viewer = app.login_as(tenant.user(Role::Viewer)).await;
    for (method, path, body) in [
        (
            Method::POST,
            TOKENS.to_owned(),
            Some(json!({ "max_uses": 0 })),
        ),
        (Method::GET, format!("{TOKENS}?limit=0"), None),
        (Method::DELETE, format!("{TOKENS}/x"), None),
        (Method::POST, format!("{HOSTS}/x/revoke"), None),
    ] {
        app.request(method, &path, Some(&viewer), body)
            .await
            .assert_error(403, "forbidden");
    }
}

#[tokio::test]
async fn no_cookie_is_401_on_every_protected_route() {
    let app = TestApp::new().await;
    let tenant = app.tenant_with_users().await;
    let admin = app.login_as(tenant.admin()).await;
    let token = token_of(&app, &admin).await;
    let host = app.enrolled_agent(&tenant).await.host_id;
    let unknown = Session {
        cookie: patchfleet_protocol::encoding::b64url_encode(&[7; 32]),
        csrf: admin.csrf.clone(),
    };
    for session in [None, Some(&unknown)] {
        for (method, path, body, ..) in protected_routes(token, host) {
            app.request(method, &path, session, body)
                .await
                .assert_error(401, "unauthenticated");
        }
    }
    let tokens = app.tokens(tenant.id).await;
    assert_eq!(tokens.len(), 2);
    assert!(tokens.iter().all(|token| token.revoked_at.is_none()));
    let host = app.host(tenant.id, host).await.unwrap();
    assert_eq!(host.status, HostStatus::Active);
}

/// A request that is wrong in itself, for every route behind a session.
#[tokio::test]
async fn the_session_is_checked_before_the_request_is_read() {
    let app = TestApp::new().await;
    let malformed = [
        (Method::GET, format!("{AUDIT_LOG}?limit=0"), None),
        (Method::GET, format!("{AUDIT_LOG}?cursor=%ff"), None),
        (Method::GET, format!("{TOKENS}?limit=0"), None),
        (Method::GET, format!("{TOKENS}?cursor=%ff"), None),
        (
            Method::POST,
            format!("{TOKENS}?limit=0"),
            Some(json!({ "max_uses": 0 })),
        ),
        (Method::DELETE, format!("{TOKENS}/x"), None),
        (Method::DELETE, format!("{TOKENS}/%ff"), None),
        (Method::POST, format!("{HOSTS}/x/revoke"), None),
        (Method::POST, format!("{HOSTS}/%ff/revoke"), None),
        (Method::DELETE, format!("{SESSION}?limit=%ff"), None),
    ];
    for (method, path, body) in malformed {
        app.request(method, &path, None, body)
            .await
            .assert_error(401, "unauthenticated");
    }
}

#[tokio::test]
async fn the_role_is_the_one_in_the_sessions_tenant() {
    let app = TestApp::new().await;
    let first = app.tenant_with_users().await;
    let second = app.tenant_with_users().await;
    support::provisioner()
        .await
        .add_membership(second.id, first.admin().id, Role::Viewer)
        .await
        .unwrap();
    let body = json!({
        "email": first.admin().email, "password": support::PASSWORD, "tenant_id": second.id,
    });
    let login = app.request(Method::POST, SESSION, None, Some(body)).await;
    let session = support::session_of(&login);
    app.request(Method::GET, TOKENS, Some(&session), None)
        .await
        .assert_error(403, "forbidden");
}

#[tokio::test]
async fn unknown_paths_and_methods_have_the_error_format() {
    let app = TestApp::new().await;
    for path in ["/", "/api/v1/nothing", "/api/v1"] {
        app.request(Method::GET, path, None, None)
            .await
            .assert_error(404, "not_found");
    }
    for (method, path) in [(Method::PUT, SESSION), (Method::PATCH, AUDIT_LOG)] {
        app.request(method, path, None, None)
            .await
            .assert_error(405, "method_not_allowed");
    }
}

#[tokio::test]
async fn healthz_needs_no_session() {
    let app = TestApp::new().await;
    let request = Request::get("/healthz").body(Body::empty()).unwrap();
    let response = app.send(request).await.assert_status(200);
    assert_eq!(response.text, "ok");
}
