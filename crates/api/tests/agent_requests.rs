//! The signature of every agent request but the enrollment, on
//! `POST /agent/v1/checkin`.

// `allow-unwrap-in-tests` does not reach helper functions.
#![allow(clippy::unwrap_used)]

mod support;

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::http::{HeaderValue, Method};
use patchfleet_api::{AppState, router};
use patchfleet_db::{Actor, HostId, hosts};
use patchfleet_protocol::encoding::b64url_encode;
use patchfleet_protocol::enroll::CheckinResponse;
use patchfleet_protocol::{
    Context, HEADER_HOST, HEADER_NONCE, HEADER_SIGNATURE, HEADER_TIMESTAMP, PROTOCOL_VERSION,
    SignedParts,
};
use support::agent::{
    AgentRequest, CHECKIN, ENROLL, TestAgent, new_key, new_nonce, now, start_of_a_second,
};
use support::{HOSTS, SESSION_KEY, Tenant, TestApp};
use time::OffsetDateTime;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Barrier;
use uuid::Uuid;

const BODY: &[u8] = br#"{"protocol_version":1}"#;

async fn new_agent(app: &TestApp) -> (Tenant, TestAgent) {
    let tenant = app.tenant_with_users().await;
    let agent = app.enrolled_agent(&tenant).await;
    (tenant, agent)
}

async fn last_seen(app: &TestApp, tenant: &Tenant, host: HostId) -> Option<OffsetDateTime> {
    app.host(tenant.id, host).await.unwrap().last_seen_at
}

/// Fails unless `altered` is refused, and `good` then passes: the nonce they share
/// is not used up.
async fn assert_only_good_passes(app: &TestApp, altered: &AgentRequest, good: &AgentRequest) {
    app.send(altered.build())
        .await
        .assert_error(401, "agent_auth_failed");
    app.send(good.build()).await.assert_status(200);
}

type Alteration<'a> = &'a dyn Fn(&mut AgentRequest);

/// Signs a check-in to each path, changes it and fails unless only the unchanged
/// one passes.
async fn assert_altered_fail(cases: &[(&str, Alteration<'_>)]) {
    let app = TestApp::new().await;
    let (_, agent) = new_agent(&app).await;
    for (path, alter) in cases {
        let good = agent.signed("POST", path, BODY);
        let mut altered = good.clone();
        alter(&mut altered);
        assert_only_good_passes(&app, &altered, &good).await;
    }
}

#[tokio::test]
async fn a_signed_checkin_succeeds_and_records_last_seen() {
    let app = TestApp::new().await;
    let (tenant, agent) = new_agent(&app).await;
    let entries = app.audit_entries(tenant.id).await.len();
    assert_eq!(last_seen(&app, &tenant, agent.host_id).await, None);

    let response = app.send(agent.checkin().build()).await.assert_status(200);

    let answer: CheckinResponse = serde_json::from_str(&response.text).unwrap();
    assert_eq!(answer.protocol_version, PROTOCOL_VERSION);
    assert!((now() - answer.server_time).abs() < 60);
    let seen = last_seen(&app, &tenant, agent.host_id).await.unwrap();
    assert!((now() - seen.unix_timestamp()).abs() < 60);
    // Check-ins are not audited.
    assert_eq!(app.audit_entries(tenant.id).await.len(), entries);
}

#[tokio::test]
async fn an_altered_method_fails() {
    let app = TestApp::new().await;
    let (_, agent) = new_agent(&app).await;
    for method in ["PUT", "GET"] {
        let mut altered = agent.signed(method, CHECKIN, BODY);
        altered.method = Method::POST;
        app.send(altered.build())
            .await
            .assert_error(401, "agent_auth_failed");
    }
}

#[tokio::test]
async fn an_altered_path_fails() {
    let app = TestApp::new().await;
    let (_, agent) = new_agent(&app).await;
    for path in ["/agent/v1/inventory", "/checkin", "/agent/v1/check%69n"] {
        let mut altered = agent.signed("POST", path, BODY);
        altered.path = CHECKIN.to_owned();
        app.send(altered.build())
            .await
            .assert_error(401, "agent_auth_failed");
    }
}

#[tokio::test]
async fn an_altered_query_fails() {
    let signed = &format!("{CHECKIN}?a=%41&b=2");
    let empty = &format!("{CHECKIN}?");
    let send = |query: &'static str| {
        move |request: &mut AgentRequest| request.path = format!("{CHECKIN}{query}")
    };
    assert_altered_fail(&[
        (signed, &send("?b=2&a=%41")),
        (signed, &send("?a=A&b=2")),
        (signed, &send("?a=%41&b=2&")),
        (signed, &send("?a=%41")),
        (signed, &send("?")),
        (signed, &send("")),
        // An empty query is not the same as none.
        (CHECKIN, &send("?")),
        (empty, &send("")),
    ])
    .await;
}

#[tokio::test]
async fn an_altered_timestamp_fails() {
    assert_altered_fail(&[(CHECKIN, &|request| {
        let timestamp: i64 = request.header(HEADER_TIMESTAMP).parse().unwrap();
        request.set(HEADER_TIMESTAMP, &(timestamp - 1).to_string());
    })])
    .await;
}

#[tokio::test]
async fn an_altered_nonce_fails() {
    assert_altered_fail(&[(CHECKIN, &|request| {
        request.set(HEADER_NONCE, &b64url_encode(&new_nonce()));
    })])
    .await;
}

#[tokio::test]
async fn an_altered_host_header_fails() {
    let app = TestApp::new().await;
    let tenant = app.tenant_with_users().await;
    let agent = app.enrolled_agent(&tenant).await;
    let neighbour = app.enrolled_agent(&tenant).await;
    let good = agent.checkin();
    let mut altered = good.clone();
    altered.set(HEADER_HOST, &neighbour.host_id.to_string());
    assert_only_good_passes(&app, &altered, &good).await;
    assert_eq!(last_seen(&app, &tenant, neighbour.host_id).await, None);
}

#[tokio::test]
async fn an_altered_body_fails() {
    assert_altered_fail(&[
        (CHECKIN, &|request| request.body.push(b' ')),
        (CHECKIN, &|request| request.body[2] = b'P'),
        (CHECKIN, &|request| request.body.clear()),
    ])
    .await;
}

#[tokio::test]
async fn an_altered_signature_fails() {
    assert_altered_fail(&[(CHECKIN, &|request| {
        request.set(HEADER_SIGNATURE, &b64url_encode(&[1; 64]));
    })])
    .await;
}

#[tokio::test]
async fn a_replayed_request_fails() {
    let app = TestApp::new().await;
    let (tenant, agent) = new_agent(&app).await;
    let request = agent.checkin();
    app.send(request.build()).await.assert_status(200);
    let seen = last_seen(&app, &tenant, agent.host_id).await;
    for _ in 0..2 {
        app.send(request.build())
            .await
            .assert_error(401, "agent_auth_failed");
    }
    assert_eq!(last_seen(&app, &tenant, agent.host_id).await, seen);
}

#[tokio::test]
async fn a_used_nonce_fails_in_a_different_request() {
    let app = TestApp::new().await;
    let (_, agent) = new_agent(&app).await;
    let nonce = new_nonce();
    for (path, status) in [(CHECKIN.to_owned(), 200), (format!("{CHECKIN}?a=1"), 401)] {
        let parts = SignedParts {
            method: "POST",
            path_and_query: &path,
            timestamp: now(),
            nonce: &nonce,
            host_id: Some(agent.host_id.0),
            body: BODY,
        };
        let request = AgentRequest::sign(&agent.key, Context::Request, &parts);
        app.send(request.build()).await.assert_status(status);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn of_simultaneous_copies_of_a_request_one_passes() {
    let app = Arc::new(TestApp::new().await);
    let (_, agent) = new_agent(&app).await;
    for round in 0..25 {
        let request = agent.checkin();
        let barrier = Arc::new(Barrier::new(4));
        let tasks = [(); 4].map(|()| {
            let (app, barrier) = (app.clone(), barrier.clone());
            let request = request.build();
            tokio::spawn(async move {
                barrier.wait().await;
                app.send(request).await.status.as_u16()
            })
        });
        let mut statuses = Vec::new();
        for task in tasks {
            statuses.push(task.await.unwrap());
        }
        statuses.sort_unstable();
        assert_eq!(statuses, [200, 401, 401, 401], "round {round}");
    }
}

/// A check-in signed at `offset` seconds from the server's clock.
async fn checkin_at(app: &TestApp, agent: &TestAgent, offset: i64) -> support::Response {
    let timestamp = start_of_a_second().await + offset;
    let request = agent.signed_at(timestamp, "POST", CHECKIN, BODY);
    app.send(request.build()).await
}

#[tokio::test]
async fn a_request_301_seconds_old_fails() {
    let app = TestApp::new().await;
    let (_, agent) = new_agent(&app).await;
    checkin_at(&app, &agent, -301)
        .await
        .assert_error(401, "agent_auth_failed");
}

#[tokio::test]
async fn a_request_301_seconds_ahead_fails() {
    let app = TestApp::new().await;
    let (_, agent) = new_agent(&app).await;
    checkin_at(&app, &agent, 301)
        .await
        .assert_error(401, "agent_auth_failed");
}

#[tokio::test]
async fn a_request_299_seconds_off_passes() {
    let app = TestApp::new().await;
    let (_, agent) = new_agent(&app).await;
    for offset in [-299, 299] {
        checkin_at(&app, &agent, offset).await.assert_status(200);
    }
}

#[tokio::test]
async fn an_unknown_host_fails() {
    let app = TestApp::new().await;
    let unknown = TestAgent {
        host_id: HostId(Uuid::now_v7()),
        key: new_key(),
    };
    app.send(unknown.checkin().build())
        .await
        .assert_error(401, "agent_auth_failed");
}

#[tokio::test]
async fn a_revoked_host_fails() {
    let app = TestApp::new().await;
    let (tenant, agent) = new_agent(&app).await;
    let admin = app.login_as(tenant.admin()).await;
    app.send(agent.checkin().build()).await.assert_status(200);
    let seen = last_seen(&app, &tenant, agent.host_id).await;
    let signed_before = agent.checkin();

    let path = format!("{HOSTS}/{}/revoke", agent.host_id);
    app.request(Method::POST, &path, Some(&admin), None)
        .await
        .assert_status(204);

    for request in [signed_before, agent.checkin()] {
        app.send(request.build())
            .await
            .assert_error(401, "agent_auth_failed");
    }
    assert_eq!(last_seen(&app, &tenant, agent.host_id).await, seen);
}

#[tokio::test]
async fn a_host_of_a_suspended_tenant_fails() {
    let app = TestApp::new().await;
    let (tenant, agent) = new_agent(&app).await;
    support::provisioner()
        .await
        .set_tenant_status(tenant.id, patchfleet_db::TenantStatus::Suspended)
        .await
        .unwrap();
    app.send(agent.checkin().build())
        .await
        .assert_error(401, "agent_auth_failed");
}

#[tokio::test]
async fn a_request_signed_by_another_hosts_key_fails() {
    let app = TestApp::new().await;
    let tenant = app.tenant_with_users().await;
    let agent = app.enrolled_agent(&tenant).await;
    let neighbour = app.enrolled_agent(&tenant).await;
    let forged = TestAgent {
        host_id: agent.host_id,
        key: neighbour.key,
    };
    app.send(forged.checkin().build())
        .await
        .assert_error(401, "agent_auth_failed");
    assert_eq!(last_seen(&app, &tenant, agent.host_id).await, None);
}

#[tokio::test]
async fn host_a_cannot_act_as_host_b_of_another_tenant() {
    let app = TestApp::new().await;
    let (tenant_a, a) = new_agent(&app).await;
    let (tenant_b, b) = new_agent(&app).await;
    let forged = TestAgent {
        host_id: b.host_id,
        key: a.key.clone(),
    };
    app.send(forged.checkin().build())
        .await
        .assert_error(401, "agent_auth_failed");
    // Nor does its own signature carry over to the other's ID.
    let mut relabelled = a.checkin();
    relabelled.set(HEADER_HOST, &b.host_id.to_string());
    app.send(relabelled.build())
        .await
        .assert_error(401, "agent_auth_failed");

    // What A does changes A only.
    app.send(a.checkin().build()).await.assert_status(200);
    assert!(last_seen(&app, &tenant_a, a.host_id).await.is_some());
    assert_eq!(last_seen(&app, &tenant_b, b.host_id).await, None);
}

#[tokio::test]
async fn a_failed_request_does_not_consume_its_nonce() {
    let app = TestApp::new().await;
    let (_, agent) = new_agent(&app).await;
    let good = agent.checkin();
    let mut forged = good.clone();
    let by_another_key = TestAgent {
        key: new_key(),
        ..agent
    }
    .checkin();
    forged.set(HEADER_SIGNATURE, by_another_key.header(HEADER_SIGNATURE));
    for _ in 0..3 {
        app.send(forged.build())
            .await
            .assert_error(401, "agent_auth_failed");
    }
    app.send(good.build()).await.assert_status(200);
}

#[tokio::test]
async fn an_enrollment_signature_is_not_a_request_signature() {
    let app = TestApp::new().await;
    let (_, agent) = new_agent(&app).await;
    for host_id in [Some(agent.host_id.0), None] {
        let parts = SignedParts {
            method: "POST",
            path_and_query: CHECKIN,
            timestamp: now(),
            nonce: &new_nonce(),
            host_id,
            body: BODY,
        };
        let mut request = AgentRequest::sign(&agent.key, Context::Enroll, &parts);
        request.set(HEADER_HOST, &agent.host_id.to_string());
        app.send(request.build())
            .await
            .assert_error(401, "agent_auth_failed");
    }
}

/// Every route under `/agent/v1` but the enrollment, with a body that it takes.
fn signed_routes() -> [(Method, &'static str, &'static [u8]); 1] {
    [(Method::POST, CHECKIN, BODY)]
}

#[tokio::test]
async fn every_agent_route_refuses_an_unsigned_request() {
    let app = TestApp::new().await;
    let (_, agent) = new_agent(&app).await;
    for (method, path, body) in signed_routes() {
        let signed = agent.signed(method.as_str(), path, body);
        let mut unsigned = signed.clone();
        unsigned.headers.clear();
        app.send(unsigned.build())
            .await
            .assert_error(401, "agent_auth_failed");
        // Nothing else is wrong with it.
        let response = app.send(signed.build()).await;
        assert!(response.status.is_success(), "{path}: {response:?}");
    }
}

/// Every way to send `good` with a header missing, repeated or in a form that the
/// agent does not write.
fn with_bad_headers(good: &AgentRequest) -> Vec<AgentRequest> {
    let mut requests = Vec::new();
    for name in [
        HEADER_HOST,
        HEADER_TIMESTAMP,
        HEADER_NONCE,
        HEADER_SIGNATURE,
    ] {
        let value = good.header(name).to_owned();
        let mut missing = good.clone();
        missing.headers.remove(name);
        requests.push(missing);
        for second in [value.as_str(), "x"] {
            let mut repeated = good.clone();
            repeated.headers.append(name, second.parse().unwrap());
            requests.push(repeated);
        }
        for malformed in [
            String::new(),
            "x".to_owned(),
            format!("{value}="),
            format!("{value},{value}"),
            format!(" {value}"),
            format!("+{value}"),
            format!("0{value}"),
            "9".repeat(4000),
        ] {
            let mut request = good.clone();
            request.set(name, &malformed);
            requests.push(request);
        }
        let mut not_text = good.clone();
        not_text
            .headers
            .insert(name, HeaderValue::from_bytes(b"\xff").unwrap());
        requests.push(not_text);
    }
    let host = good.header(HEADER_HOST).to_owned();
    for (name, value) in [
        (HEADER_HOST, host.to_uppercase()),
        (HEADER_HOST, host.replace('-', "")),
        (HEADER_HOST, format!("{{{host}}}")),
        (HEADER_HOST, format!("urn:uuid:{host}")),
        (HEADER_NONCE, b64url_encode(&[1; 15])),
        (HEADER_NONCE, b64url_encode(&[1; 17])),
        (HEADER_SIGNATURE, b64url_encode(&[1; 63])),
        (HEADER_SIGNATURE, b64url_encode(&[1; 65])),
        (HEADER_TIMESTAMP, "1.5".to_owned()),
        (HEADER_TIMESTAMP, "-1".to_owned()),
        (HEADER_TIMESTAMP, i64::MIN.to_string()),
        (HEADER_TIMESTAMP, i64::MAX.to_string()),
    ] {
        assert_ne!(good.header(name), value);
        let mut request = good.clone();
        request.set(name, &value);
        requests.push(request);
    }
    requests
}

#[tokio::test]
async fn missing_repeated_or_malformed_headers_fail() {
    let app = TestApp::new().await;
    let (_, agent) = new_agent(&app).await;
    let good = agent.checkin();
    for request in with_bad_headers(&good) {
        let response = app.send(request.build()).await;
        assert_eq!(response.status.as_u16(), 401, "{:?}", request.headers);
    }
    app.send(good.build()).await.assert_status(200);
}

#[tokio::test]
async fn every_failure_has_the_same_status_and_body() {
    let app = TestApp::new().await;
    let tenant = app.tenant_with_users().await;
    let agent = app.enrolled_agent(&tenant).await;
    let revoked = app.enrolled_agent(&tenant).await;
    let mut tx = app.db.begin(tenant.id).await.unwrap();
    hosts::revoke(&mut tx, Actor::System, revoked.host_id)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let replayed = agent.checkin();
    app.send(replayed.build()).await.assert_status(200);

    let with_key = |host_id, key| TestAgent { host_id, key }.checkin();
    let mut requests = vec![
        replayed,
        revoked.checkin(),
        with_key(revoked.host_id, new_key()),
        with_key(agent.host_id, new_key()),
        with_key(HostId(Uuid::now_v7()), new_key()),
        agent.signed_at(now() - 400, "POST", CHECKIN, BODY),
        agent.signed_at(now() + 400, "POST", CHECKIN, BODY),
        agent.signed("PUT", CHECKIN, BODY),
        // A body that would be 400 from a host that is authentic.
        TestAgent {
            key: new_key(),
            ..agent.clone()
        }
        .signed("POST", CHECKIN, b"{"),
    ];
    requests[7].method = Method::POST;
    requests.extend(with_bad_headers(&agent.checkin()));

    let mut answers = Vec::new();
    for request in requests {
        let response = app.send(request.build()).await;
        response.assert_error(401, "agent_auth_failed");
        answers.push((response.headers, response.text));
    }
    assert!(answers.iter().all(|answer| *answer == answers[0]));
}

#[tokio::test]
async fn an_authentic_request_that_is_refused_changes_nothing() {
    let app = TestApp::new().await;
    let (tenant, agent) = new_agent(&app).await;
    for (body, code) in [
        (&b""[..], "invalid_request"),
        (b"{", "invalid_request"),
        (b"{\"protocol_version\":1,\"x\":1}", "invalid_request"),
        (b"{\"protocol_version\":\"1\"}", "invalid_request"),
        (b"{\"protocol_version\":2}", "unsupported_protocol"),
        (b"{\"protocol_version\":0}", "unsupported_protocol"),
    ] {
        let request = agent.signed("POST", CHECKIN, body);
        // The nonce is not used up either: the copy gets the same answer.
        for _ in 0..2 {
            app.send(request.build()).await.assert_error(400, code);
        }
    }
    assert_eq!(last_seen(&app, &tenant, agent.host_id).await, None);
}

#[tokio::test]
async fn an_oversized_body_is_refused() {
    let app = TestApp::new().await;
    let (_, agent) = new_agent(&app).await;
    let padded = |length: usize| {
        let mut body = BODY.to_vec();
        body.resize(length, b' ');
        body
    };
    let limit = 64 * 1024;
    // The answer does not tell whether the host exists.
    let unknown = TestAgent {
        host_id: HostId(Uuid::now_v7()),
        key: new_key(),
    };
    for sender in [&agent, &unknown] {
        let request = sender.signed("POST", CHECKIN, &padded(limit + 1));
        app.send(request.build())
            .await
            .assert_error(413, "payload_too_large");
    }
    let request = agent.signed("POST", CHECKIN, &padded(limit));
    app.send(request.build()).await.assert_status(200);
}

/// The API on a socket of its own, until the test ends.
async fn serve(app: &TestApp) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let service = router(AppState::new(app.db.clone(), SESSION_KEY))
        .into_make_service_with_connect_info::<SocketAddr>();
    tokio::spawn(async move { axum::serve(listener, service).await });
    address
}

/// Sends the head of `request`, with `length` as the header that says how long the
/// body is.
async fn send_head(server: SocketAddr, request: &AgentRequest, length: &str) -> TcpStream {
    let mut stream = TcpStream::connect(server).await.unwrap();
    let mut head = format!(
        "POST {} HTTP/1.1\r\nhost: test\r\n{length}\r\n",
        request.path
    );
    for (name, value) in &request.headers {
        head.push_str(&format!("{name}: {}\r\n", value.to_str().unwrap()));
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes()).await.unwrap();
    stream
}

/// The first line of the answer.
async fn status_line(mut stream: TcpStream) -> String {
    let mut answer = [0; 256];
    let length = tokio::time::timeout(Duration::from_secs(10), stream.read(&mut answer))
        .await
        .unwrap_or_else(|_| panic!("no answer: the server waits for the rest of the body"))
        .unwrap();
    let answer = String::from_utf8_lossy(&answer[..length]).into_owned();
    answer.lines().next().unwrap().to_owned()
}

#[tokio::test]
async fn a_body_over_the_limit_is_refused_before_it_has_ended() {
    let app = TestApp::new().await;
    let (_, agent) = new_agent(&app).await;
    let server = serve(&app).await;
    let chunk = [b"400\r\n", [b' '; 1024].as_slice(), b"\r\n"].concat();
    for (path, limit) in [(ENROLL, 16 * 1024), (CHECKIN, 64 * 1024)] {
        let request = agent.signed("POST", path, b"");
        let mut stream = send_head(server, &request, "transfer-encoding: chunked").await;
        // One chunk too many, and no end.
        for _ in 0..=limit / 1024 {
            stream.write_all(&chunk).await.unwrap();
        }
        assert_eq!(status_line(stream).await, "HTTP/1.1 413 Payload Too Large");
    }
}

/// Or a copy of a request could wait with its body until the nonce is forgotten.
#[tokio::test]
async fn a_body_that_ends_after_the_window_is_too_late() {
    let app = TestApp::new().await;
    let (tenant, agent) = new_agent(&app).await;
    let server = serve(&app).await;
    let length = format!("content-length: {}", BODY.len());
    for (wait, status) in [(0, "HTTP/1.1 200 OK"), (2, "HTTP/1.1 401 Unauthorized")] {
        let timestamp = start_of_a_second().await - 299;
        let request = agent.signed_at(timestamp, "POST", CHECKIN, BODY);
        let seen = last_seen(&app, &tenant, agent.host_id).await;
        let mut stream = send_head(server, &request, &length).await;
        tokio::time::sleep(Duration::from_secs(wait)).await;
        stream.write_all(&request.body).await.unwrap();
        assert_eq!(status_line(stream).await, status);
        let seen_now = last_seen(&app, &tenant, agent.host_id).await;
        assert_eq!(seen_now == seen, wait > 0);
    }
}
