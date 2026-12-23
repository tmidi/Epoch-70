//! Nothing secret reaches the log, whatever its level. One test only: the
//! subscriber is the process's.

// `allow-unwrap-in-tests` does not reach helper functions.
#![allow(clippy::unwrap_used)]

mod support;

use std::io::{self, Write};
use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::http::{Method, Request, header};
use patchfleet_protocol::encoding::b64url_encode;
use serde_json::json;
use sha2::{Digest, Sha256};
use support::{PASSWORD, SESSION, SESSION_KEY, TOKENS, TestApp, hex};
use tracing::Level;

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<u8>>>);

impl Write for Capture {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

const WRONG_PASSWORD: &str = "WrongHorseBatteryStaple";

#[tokio::test]
async fn no_secret_is_logged_at_any_level() {
    let capture = Capture::default();
    let writer = capture.clone();
    tracing_subscriber::fmt()
        .with_max_level(Level::TRACE)
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .init();

    let app = TestApp::new().await;
    let tenant = app.tenant_with_users().await;
    let admin = tenant.admin();
    app.try_login(&admin.email, WRONG_PASSWORD)
        .await
        .assert_status(401);
    // A parser's message can quote what it refuses.
    let malformed = json!({ "email": admin.email, "password": [PASSWORD] }).to_string();
    let request = Request::post(SESSION)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(malformed))
        .unwrap();
    app.send(request).await.assert_status(400);
    let session = app.login_as(admin).await;
    let created = app
        .request(Method::POST, TOKENS, Some(&session), Some(json!({})))
        .await
        .assert_status(201)
        .json();
    let token = created["token"].as_str().unwrap();
    // A token pasted into a path or a query.
    for path in [format!("/{token}"), format!("{TOKENS}?cursor={token}")] {
        app.request(Method::GET, &path, Some(&session), None).await;
    }
    app.request(Method::DELETE, SESSION, Some(&session), None)
        .await
        .assert_status(204);

    let log = String::from_utf8(capture.0.lock().unwrap().clone()).unwrap();
    // The capture sees the API's own lines, for each of the requests above, and
    // those of the crates below it at the lowest levels.
    for (method, route, status) in [
        ("POST", SESSION, 401),
        ("POST", SESSION, 400),
        ("POST", SESSION, 200),
        ("POST", TOKENS, 201),
        ("DELETE", SESSION, 204),
    ] {
        let line = format!("request method={method} route=\"{route}\" status={status}");
        assert!(log.contains(&line), "{line} is not in:\n{log}");
    }
    assert!(log.contains("DEBUG sqlx::query"), "{log}");

    let cookie_hash =
        Sha256::digest(patchfleet_protocol::encoding::b64url_decode(&session.cookie).unwrap());
    for (what, secret) in [
        ("the password", PASSWORD.to_owned()),
        ("the wrong password", WRONG_PASSWORD.to_owned()),
        ("the password hash", "$argon2id$".to_owned()),
        ("the cookie", session.cookie.clone()),
        ("the cookie's hash", hex(&cookie_hash)),
        ("the CSRF token", session.csrf.clone()),
        ("the enrollment token", token[4..].to_owned()),
        ("the session key in hex", hex(&SESSION_KEY)),
        ("the session key in base64url", b64url_encode(&SESSION_KEY)),
        ("the session key as a list", "[90, 90, 90".to_owned()),
    ] {
        // Not the log itself: this output may be kept.
        let line = log.lines().find(|line| line.contains(&secret));
        assert!(
            line.is_none(),
            "{what} is in the log: {}",
            line.unwrap_or_default()
        );
    }
}
