//! `POST` and `DELETE /api/v1/session`: who gets in, how often anyone may try,
//! and when a session ends.

mod support;

use std::time::Instant;

use axum::body::Body;
use axum::http::{Method, Request, header};
use patchfleet_db::testing::TestDatabase;
use patchfleet_db::{Role, TenantStatus, sessions};
use patchfleet_protocol::encoding::{b64url_decode, b64url_encode};
use serde_json::json;
use sha2::{Digest, Sha256};
use support::{
    AUDIT_LOG, COOKIE_NAME, PASSWORD, SESSION, Session, TestApp, hex, provisioner, session_of,
};
use time::{Duration, OffsetDateTime};
use uuid::Uuid;

#[tokio::test]
async fn a_correct_password_opens_a_session() {
    let app = TestApp::new().await;
    let tenant = app.tenant_with_users().await;
    let user = tenant.user(Role::Operator);

    let login = app.try_login(&user.email, PASSWORD).await;

    let session = session_of(&login);
    let cookie = login.set_cookie();
    let mut attributes = cookie[1..].to_vec();
    attributes.sort();
    // Above all no `Domain`.
    let expected = [
        "HttpOnly",
        "Max-Age=43200",
        "Path=/",
        "SameSite=Strict",
        "Secure",
    ];
    assert_eq!(attributes, expected);
    assert_eq!(b64url_decode(&session.cookie).unwrap().len(), 32);

    let body = login.json();
    let expires_at = body["expires_at"].as_str().unwrap();
    assert!(expires_at.ends_with('Z'), "{expires_at}");
    assert_eq!(
        body,
        json!({
            "csrf_token": session.csrf,
            "expires_at": expires_at,
            "user": { "id": user.id, "email": user.email },
            "tenant": { "id": tenant.id, "name": "Test tenant" },
            "role": "operator",
        })
    );
    let hash = Sha256::digest(b64url_decode(&session.cookie).unwrap()).into();
    let stored = app.db.session_lookup(&hash).await.unwrap().unwrap();
    let lifetime = stored.expires_at - OffsetDateTime::now_utc();
    assert!(
        lifetime > Duration::minutes(12 * 60 - 1) && lifetime <= Duration::hours(12),
        "{lifetime}"
    );

    app.request(Method::GET, AUDIT_LOG, Some(&session), None)
        .await
        .assert_status(200);
}

#[tokio::test]
async fn the_database_stores_a_hash_not_the_cookie_value() {
    let app = TestApp::new().await;
    let tenant = app.tenant_with_users().await;
    let session = app.login_as(tenant.admin()).await;
    let token = b64url_decode(&session.cookie).unwrap();
    let database = TestDatabase::shared();

    // The search finds what is there.
    let hash = hex(&Sha256::digest(&token));
    assert_eq!(
        database.columns_containing(&hash).await,
        ["sessions.token_hash"]
    );
    for secret in [
        session.cookie.clone(),
        hex(&token),
        hex(session.cookie.as_bytes()),
        session.csrf,
    ] {
        let found = database.columns_containing(&secret).await;
        assert!(found.is_empty(), "{found:?}");
    }
}

#[tokio::test]
async fn passwords_are_stored_as_argon2id() {
    let app = TestApp::new().await;
    let tenant = app.tenant_with_users().await;
    let user = app.db.login_lookup(&tenant.admin().email).await.unwrap();
    let hash = user.unwrap().password_hash;
    assert!(
        hash.starts_with("$argon2id$v=19$m=19456,t=2,p=1$"),
        "{hash}"
    );
}

#[tokio::test]
async fn a_wrong_password_an_unknown_user_and_a_user_without_membership_look_the_same() {
    let app = TestApp::new().await;
    let tenant = app.tenant_with_users().await;
    let outsider = app.user_without_membership(tenant.id).await;
    let suspended = app.tenant_with_users().await;
    provisioner()
        .await
        .set_tenant_status(suspended.id, TenantStatus::Suspended)
        .await
        .unwrap();

    let wrong = app.try_login(&tenant.admin().email, "wrong").await;
    wrong.assert_error(401, "invalid_credentials");
    for (email, password) in [
        ("nobody@test.example", PASSWORD),
        (&outsider.email, PASSWORD),
        (&suspended.admin().email, PASSWORD),
    ] {
        let refused = app.try_login(email, password).await;
        assert_eq!(refused.status, wrong.status, "{email}");
        assert_eq!(refused.text, wrong.text, "{email}");
        assert_eq!(refused.headers, wrong.headers, "{email}");
    }
    // The limit does not tell that this password is right either.
    for _ in 0..4 {
        app.try_login(&outsider.email, PASSWORD)
            .await
            .assert_status(401);
    }
    app.try_login(&outsider.email, PASSWORD)
        .await
        .assert_error(429, "rate_limited");
}

/// The time of an answer must not tell which addresses exist. A ratio and not an
/// absolute time: how long a password check takes depends on the machine and its
/// load, which both kinds share here because they alternate. Half is far from the
/// expected 1, and far from the tenth that is left without the check.
#[tokio::test]
async fn an_unknown_address_costs_as_much_as_a_wrong_password() {
    let app = TestApp::new().await;
    let tenant = app.tenant_with_users().await;
    let (mut known, mut unknown) = (Vec::new(), Vec::new());
    // The login limits stay out of it: 24 attempts from one client, of 30, and 3
    // for each user, of 5.
    for user in tenant.users.iter().cycle().take(12) {
        let nobody = format!("{}@test.example", Uuid::new_v4());
        for (email, times) in [(&user.email, &mut known), (&nobody, &mut unknown)] {
            let started = Instant::now();
            let refused = app.try_login(email, "wrong").await;
            times.push(started.elapsed());
            refused.assert_error(401, "invalid_credentials");
        }
    }

    let [known, unknown] = [known, unknown].map(|mut times| {
        times.sort();
        times[times.len() / 2]
    });
    assert!(
        unknown * 2 >= known,
        "unknown address: {unknown:?}, wrong password: {known:?}"
    );
}

#[tokio::test]
async fn the_sixth_wrong_password_is_rate_limited_even_if_correct() {
    let app = TestApp::new().await;
    let tenant = app.tenant_with_users().await;
    let email = &tenant.admin().email;
    for attempt in 0..5 {
        // Another spelling is the same address.
        let email = if attempt % 2 == 0 {
            email.to_uppercase()
        } else {
            email.clone()
        };
        app.try_login(&email, "wrong")
            .await
            .assert_error(401, "invalid_credentials");
    }

    let blocked = app.try_login(email, PASSWORD).await;

    blocked.assert_error(429, "rate_limited");
    let retry_after = blocked.headers[header::RETRY_AFTER].to_str().unwrap();
    let retry_after: u64 = retry_after.parse().unwrap();
    assert!((840..=900).contains(&retry_after), "{retry_after}");
    // Also from elsewhere; other users are not affected.
    app.with_another_client()
        .try_login(email, PASSWORD)
        .await
        .assert_error(429, "rate_limited");
    app.login_as(tenant.user(Role::Viewer)).await;
}

#[tokio::test]
async fn a_spelling_that_only_postgres_would_fold_finds_no_user() {
    // PostgreSQL's lower() can turn U+0130 into a plain `i`, Rust's does not. Were
    // the address looked up as it was sent, each spelling would be the same user
    // with a login limit of its own.
    let app = TestApp::new().await;
    let tenant = app.tenant_with_users().await;
    let email = format!("i{}@test.example", Uuid::new_v4());
    let mut provisioner = provisioner().await;
    let hash = app.db.login_lookup(&tenant.admin().email).await.unwrap();
    let user = provisioner
        .create_user(tenant.id, &email, &hash.unwrap().password_hash)
        .await
        .unwrap();
    provisioner
        .add_membership(tenant.id, user, Role::Viewer)
        .await
        .unwrap();

    let spelling = email.replacen('i', "\u{130}", 1);
    app.try_login(&spelling, PASSWORD)
        .await
        .assert_error(401, "invalid_credentials");
    app.login(&email, PASSWORD).await;
}

#[tokio::test]
async fn a_success_clears_the_count() {
    let app = TestApp::new().await;
    let tenant = app.tenant_with_users().await;
    let email = &tenant.admin().email;
    for _ in 0..4 {
        app.try_login(email, "wrong").await.assert_status(401);
    }
    app.login(email, PASSWORD).await;
    for _ in 0..5 {
        app.try_login(email, "wrong").await.assert_status(401);
    }
    app.try_login(email, "wrong").await.assert_status(429);
}

#[tokio::test]
async fn many_addresses_from_one_client_are_rate_limited() {
    let app = TestApp::new().await;
    let tenant = app.tenant_with_users().await;
    for _ in 0..30 {
        let email = format!("{}@test.example", Uuid::new_v4());
        app.try_login(&email, "wrong").await.assert_status(401);
    }
    app.try_login(&tenant.admin().email, PASSWORD)
        .await
        .assert_error(429, "rate_limited");
    // A header does not change who the client is.
    let forwarded = Request::post(SESSION)
        .header(header::CONTENT_TYPE, "application/json")
        .header("X-Forwarded-For", "192.0.2.1")
        .header("Forwarded", "for=192.0.2.1")
        .body(Body::from(
            json!({ "email": tenant.admin().email, "password": PASSWORD }).to_string(),
        ))
        .unwrap();
    app.send(forwarded).await.assert_status(429);

    app.with_another_client().login_as(tenant.admin()).await;
}

#[tokio::test]
async fn successful_logins_do_not_use_up_the_clients_limit() {
    let app = TestApp::new().await;
    let tenant = app.tenant_with_users().await;
    for _ in 0..31 {
        app.login_as(tenant.admin()).await;
    }
}

#[tokio::test]
async fn logging_out_ends_the_session() {
    let app = TestApp::new().await;
    let tenant = app.tenant_with_users().await;
    let session = app.login_as(tenant.admin()).await;
    let other = app.login_as(tenant.admin()).await;

    let logout = app
        .request(Method::DELETE, SESSION, Some(&session), None)
        .await
        .assert_status(204);

    assert!(logout.text.is_empty());
    let cookie = logout.set_cookie();
    assert_eq!(cookie[0], format!("{COOKIE_NAME}="));
    let mut attributes = cookie[1..].to_vec();
    attributes.sort();
    // The browser replaces a cookie only by one with the same attributes.
    let expected = [
        "HttpOnly",
        "Max-Age=0",
        "Path=/",
        "SameSite=Strict",
        "Secure",
    ];
    assert_eq!(attributes, expected);
    for (method, path) in [(Method::GET, AUDIT_LOG), (Method::DELETE, SESSION)] {
        app.request(method, path, Some(&session), None)
            .await
            .assert_error(401, "unauthenticated");
    }
    // Only that one.
    app.request(Method::GET, AUDIT_LOG, Some(&other), None)
        .await
        .assert_status(200);
}

#[tokio::test]
async fn an_expired_session_is_refused() {
    let app = TestApp::new().await;
    let tenant = app.tenant_with_users().await;
    let now = OffsetDateTime::now_utc();
    for (expires_at, status) in [
        (now + Duration::minutes(1), 200),
        (now - Duration::seconds(1), 401),
    ] {
        let token = [Uuid::new_v4().into_bytes(), Uuid::new_v4().into_bytes()].concat();
        let hash = Sha256::digest(&token).into();
        let mut tx = app.db.begin(tenant.id).await.unwrap();
        sessions::create(&mut tx, tenant.admin().id, &hash, expires_at)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        let session = Session {
            cookie: b64url_encode(&token),
            csrf: String::new(),
        };
        app.request(Method::GET, AUDIT_LOG, Some(&session), None)
            .await
            .assert_status(status);
    }
}

#[tokio::test]
async fn a_session_ends_when_its_tenant_is_suspended() {
    let app = TestApp::new().await;
    let tenant = app.tenant_with_users().await;
    let session = app.login_as(tenant.admin()).await;
    provisioner()
        .await
        .set_tenant_status(tenant.id, TenantStatus::Suspended)
        .await
        .unwrap();
    app.request(Method::GET, AUDIT_LOG, Some(&session), None)
        .await
        .assert_error(401, "unauthenticated");
}

#[tokio::test]
async fn a_cookie_that_is_not_one_session_token_is_refused() {
    let app = TestApp::new().await;
    let tenant = app.tenant_with_users().await;
    let good = app.login_as(tenant.admin()).await.cookie;
    let get = |cookies: Vec<String>| {
        let mut request = Request::get(AUDIT_LOG);
        for cookie in cookies {
            request = request.header(header::COOKIE, cookie);
        }
        app.send(request.body(Body::empty()).unwrap())
    };
    let name = COOKIE_NAME;
    for accepted in [
        vec![format!("{name}={good}")],
        vec![format!("theme=dark; {name}={good}; x=y")],
        vec!["theme=dark".to_owned(), format!("{name}={good}")],
    ] {
        get(accepted).await.assert_status(200);
    }
    for refused in [
        vec![format!("{name}=")],
        vec![format!("{name}={good}=")],
        vec![format!("{name}={}", &good[1..])],
        vec![format!("{name}={}", b64url_encode(&[0; 32]))],
        vec![format!("patchfleet_session={good}")],
        vec![format!("{name}={good}; {name}={good}")],
        vec![format!("{name}={good}"), format!("{name}=x")],
    ] {
        get(refused).await.assert_error(401, "unauthenticated");
    }
}

#[tokio::test]
async fn a_user_with_two_tenants_must_choose() {
    let app = TestApp::new().await;
    let first = app.tenant_with_users().await;
    let second = app.tenant_with_users().await;
    let user = first.admin();
    provisioner()
        .await
        .add_membership(second.id, user.id, Role::Viewer)
        .await
        .unwrap();

    // Only who knows the password learns that there is a choice.
    app.try_login(&user.email, "wrong")
        .await
        .assert_error(401, "invalid_credentials");
    app.try_login(&user.email, PASSWORD)
        .await
        .assert_error(400, "tenant_required");
    for (tenant, role) in [(&first, "admin"), (&second, "viewer")] {
        let body = json!({ "email": user.email, "password": PASSWORD, "tenant_id": tenant.id });
        let login = app
            .request(Method::POST, SESSION, None, Some(body))
            .await
            .assert_status(200)
            .json();
        assert_eq!(login["tenant"]["id"], json!(tenant.id));
        assert_eq!(login["role"], role);
    }

    // A suspended tenant is no choice.
    provisioner()
        .await
        .set_tenant_status(second.id, TenantStatus::Suspended)
        .await
        .unwrap();
    let login = app.try_login(&user.email, PASSWORD).await;
    assert_eq!(login.json()["tenant"]["id"], json!(first.id));
}

#[tokio::test]
async fn can_only_enter_a_tenant_they_belong_to() {
    let app = TestApp::new().await;
    let own = app.tenant_with_users().await;
    let other = app.tenant_with_users().await;
    let wrong = app.try_login(&own.admin().email, "wrong").await;
    for tenant in [other.id.0, Uuid::new_v4()] {
        let body = json!({
            "email": own.admin().email, "password": PASSWORD, "tenant_id": tenant,
        });
        let refused = app.request(Method::POST, SESSION, None, Some(body)).await;
        refused.assert_error(401, "invalid_credentials");
        assert_eq!(refused.text, wrong.text);
    }
    let entries = app.audit_entries(other.id).await;
    assert!(
        entries
            .iter()
            .all(|entry| entry.action != "session.created")
    );
}

#[tokio::test]
async fn a_form_encoded_login_is_refused() {
    let app = TestApp::new().await;
    let tenant = app.tenant_with_users().await;
    let email = &tenant.admin().email;
    let json = json!({ "email": email, "password": PASSWORD }).to_string();
    let form = format!("email={email}&password={PASSWORD}");
    let post = |content_type: Option<&str>, body: &str| {
        let mut request = Request::post(SESSION);
        if let Some(content_type) = content_type {
            request = request.header(header::CONTENT_TYPE, content_type);
        }
        app.send(request.body(Body::from(body.to_owned())).unwrap())
    };
    // What a form on another site can send, also with JSON in it.
    for (content_type, body) in [
        (Some("application/x-www-form-urlencoded"), &form),
        (Some("application/x-www-form-urlencoded"), &json),
        (Some("multipart/form-data; boundary=x"), &json),
        (Some("text/plain"), &json),
        (Some("text/plain; application/json"), &json),
        (None, &json),
    ] {
        let refused = post(content_type, body).await;
        refused.assert_error(415, "unsupported_media_type");
        assert!(!refused.headers.contains_key(header::SET_COOKIE));
    }
    for accepted in ["application/json", "Application/JSON; charset=utf-8"] {
        post(Some(accepted), &json).await.assert_status(200);
    }
}

#[tokio::test]
async fn a_malformed_login_is_refused_without_quoting_it() {
    let app = TestApp::new().await;
    let post = |body: String| {
        let request = Request::post(SESSION).header(header::CONTENT_TYPE, "application/json");
        app.send(request.body(Body::from(body)).unwrap())
    };
    for body in [
        String::new(),
        "hunter2".to_owned(),
        r#"{"email":"a@test.example"}"#.to_owned(),
        r#"{"email":"a@test.example","password":["hunter2"]}"#.to_owned(),
        r#"{"email":"a@test.example","password":"hunter2","hunter2":1}"#.to_owned(),
        r#"{"email":"a@test.example","password":"x","tenant_id":"hunter2"}"#.to_owned(),
        // PostgreSQL has no such text.
        r#"{"email":"a\u0000@test.example","password":"hunter2"}"#.to_owned(),
    ] {
        let refused = post(body.clone()).await;
        refused.assert_error(400, "invalid_request");
        assert!(!refused.text.contains("hunter2"), "{refused:?}");
    }

    let login = |padding: usize| {
        let body = json!({ "email": "a@test.example", "password": "" }).to_string();
        body.replace(r#""""#, &format!(r#""{}""#, "x".repeat(padding)))
    };
    let largest = 4096 - login(0).len();
    post(login(largest))
        .await
        .assert_error(401, "invalid_credentials");
    post(login(largest + 1))
        .await
        .assert_error(413, "payload_too_large");
}
