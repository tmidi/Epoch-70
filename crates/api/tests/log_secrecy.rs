//! Nothing secret reaches the log, whatever its level. One test only: the
//! subscriber is the process's.

// `allow-unwrap-in-tests` does not reach helper functions.
#![allow(clippy::unwrap_used)]

mod support;

use std::io::{self, Write};
use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::http::{Method, Request, header};
use patchfleet_protocol::encoding::{b64url_decode, b64url_encode};
use patchfleet_protocol::enroll::EnrollRequest;
use patchfleet_protocol::{HEADER_NONCE, HEADER_SIGNATURE};
use serde_json::json;
use sha2::{Digest, Sha256};
use support::agent::{
    CHECKIN, ENROLL, TestAgent, enroll_body, enrollment, enrollment_of_bytes, new_key, now,
};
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

const HOSTNAME: &str = "a-name-no-other-line-has.example";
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

    // Enrollments: one that is malformed around the token, one that is not
    // authentic and one that succeeds.
    let key = new_key();
    let body = EnrollRequest {
        hostname: HOSTNAME.to_owned(),
        ..enroll_body(&key, token)
    };
    let mut malformed = serde_json::to_value(&body).unwrap();
    malformed["protocol_version"] = json!(token);
    let malformed = enrollment_of_bytes(&key, now(), malformed.to_string().as_bytes());
    app.send(malformed.build()).await.assert_status(400);
    let forged = enrollment(&new_key(), &body);
    app.send(forged.build()).await.assert_status(401);
    let enroll = enrollment(&key, &body);
    let enrolled = app.send(enroll.build()).await.assert_status(201).json();
    // Check-ins: one that succeeds, the same again and one that is malformed.
    let agent = TestAgent {
        host_id: enrolled["host_id"].as_str().unwrap().parse().unwrap(),
        key,
    };
    let checkin = agent.checkin();
    app.send(checkin.build()).await.assert_status(200);
    app.send(checkin.build()).await.assert_status(401);
    let wrong_body = agent.signed(
        "POST",
        CHECKIN,
        br#"{"protocol_version":"MalformedVersion"}"#,
    );
    app.send(wrong_body.build()).await.assert_status(400);
    let agent_requests = [malformed, forged, enroll, checkin, wrong_body];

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
        ("POST", ENROLL, 400),
        ("POST", ENROLL, 401),
        ("POST", ENROLL, 201),
        ("POST", CHECKIN, 200),
        ("POST", CHECKIN, 401),
        ("POST", CHECKIN, 400),
        ("DELETE", SESSION, 204),
    ] {
        let line = format!("request method={method} route=\"{route}\" status={status}");
        assert!(log.contains(&line), "{line} is not in:\n{log}");
    }
    assert!(log.contains("DEBUG sqlx::query"), "{log}");
    // The reason of a refusal, and of the request the host's ID only.
    let refusal = format!(
        "an agent's request was refused host={} reason=the nonce was used before\n",
        agent.host_id
    );
    assert!(log.contains(&refusal), "{refusal} is not in:\n{log}");

    let cookie_hash = Sha256::digest(b64url_decode(&session.cookie).unwrap());
    // Of the whole text, prefix included: what the database stores.
    let token_hash = Sha256::digest(token);
    let mut secrets = vec![
        ("the password", PASSWORD.to_owned()),
        ("the wrong password", WRONG_PASSWORD.to_owned()),
        ("the password hash", "$argon2id$".to_owned()),
        ("the cookie", session.cookie.clone()),
        ("the cookie's hash", hex(&cookie_hash)),
        ("the CSRF token", session.csrf.clone()),
        ("the enrollment token", token[4..].to_owned()),
        ("the enrollment token's hash", hex(&token_hash)),
        (
            "the enrollment token's hash as a list",
            format!("{:?}", token_hash.as_slice()),
        ),
        ("the session key in hex", hex(&SESSION_KEY)),
        ("the session key in base64url", b64url_encode(&SESSION_KEY)),
        ("the session key as a list", "[90, 90, 90".to_owned()),
        // Parts of the agents' bodies.
        ("the body of an enrollment", HOSTNAME.to_owned()),
        ("the host's public key", body.public_key.clone()),
        ("a field of an agent's body", "protocol_version".to_owned()),
        ("a malformed check-in", "MalformedVersion".to_owned()),
    ];
    for request in &agent_requests {
        for (what, header, bytes) in [
            ("a signature", HEADER_SIGNATURE, 64),
            ("a nonce", HEADER_NONCE, 16),
        ] {
            let value = b64url_decode(request.header(header)).unwrap();
            assert_eq!(value.len(), bytes);
            secrets.push((what, request.header(header).to_owned()));
            secrets.push((what, hex(&value)));
            secrets.push((what, format!("{value:?}")));
        }
        // As a list of numbers, the way a `Vec<u8>` is printed.
        secrets.push((
            "a body as a list",
            format!("{:?}", &request.body[..16])[1..50].to_owned(),
        ));
    }
    for (what, secret) in secrets {
        // Not the log itself: this output may be kept.
        let line = log.lines().find(|line| line.contains(&secret));
        assert!(
            line.is_none(),
            "{what} is in the log: {}",
            line.unwrap_or_default()
        );
    }
}
