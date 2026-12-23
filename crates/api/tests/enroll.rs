//! `POST /agent/v1/enroll`.

// `allow-unwrap-in-tests` does not reach helper functions.
#![allow(clippy::unwrap_used)]

mod support;

use std::sync::Arc;

use axum::http::{HeaderValue, Method, StatusCode};
use patchfleet_db::{Actor, HostId, HostStatus, TenantId, tokens};
use patchfleet_protocol::encoding::{b64url_decode, b64url_encode};
use patchfleet_protocol::enroll::{EnrollRequest, EnrollResponse};
use patchfleet_protocol::{
    HEADER_NONCE, HEADER_SIGNATURE, HEADER_TIMESTAMP, PROTOCOL_VERSION, public_key_to_sec1,
};
use serde_json::{Value, json};
use support::agent::{
    AgentRequest, ENROLL, enroll_body, enrollment, enrollment_of_bytes, new_key, now,
    start_of_a_second,
};
use support::{Response, Tenant, TestApp, provisioner};
use time::Duration;
use tokio::sync::Barrier;
use uuid::Uuid;

/// Enrolls a new host with `token`.
async fn try_enroll(app: &TestApp, token: &str) -> Response {
    let key = new_key();
    app.send(enrollment(&key, &enroll_body(&key, token)).build())
        .await
}

async fn token(app: &TestApp, tenant: &Tenant) -> String {
    app.enrollment_token(tenant, 1, Duration::HOUR).await.1
}

/// How often the tenant's only token was used, and how many hosts it enrolled.
async fn uses_and_hosts(app: &TestApp, tenant: TenantId) -> (u32, usize) {
    let tokens = app.tokens(tenant).await;
    assert_eq!(tokens.len(), 1);
    let entries = app.audit_entries(tenant).await;
    let enrolled = entries
        .iter()
        .filter(|entry| entry.action == "host.enrolled");
    (tokens[0].use_count, enrolled.count())
}

#[tokio::test]
async fn a_valid_token_and_proof_enroll_a_host() {
    let app = TestApp::new().await;
    let tenant = app.tenant_with_users().await;
    let signing_key = provisioner()
        .await
        .active_signing_key(tenant.id)
        .await
        .unwrap()
        .unwrap();
    let key = new_key();
    let body = enroll_body(&key, &token(&app, &tenant).await);

    let response = app
        .send(enrollment(&key, &body).build())
        .await
        .assert_status(201);

    let answer: EnrollResponse = serde_json::from_str(&response.text).unwrap();
    assert_eq!(answer.tenant_id, tenant.id.0);
    assert_eq!(answer.job_signing_key.id, signing_key.id.0);
    assert_eq!(
        b64url_decode(&answer.job_signing_key.public_key).unwrap(),
        signing_key.public_key
    );
    assert!((now() - answer.server_time).abs() < 60);

    let id = HostId(answer.host_id);
    let host = app.host(tenant.id, id).await.unwrap();
    assert_eq!(host.hostname, body.hostname);
    assert_eq!(host.os_id, body.os.id);
    assert_eq!(host.os_version, body.os.version_id);
    assert_eq!(host.architecture, body.architecture);
    assert_eq!(host.status, HostStatus::Active);
    assert_eq!(host.last_seen_at, None);
    let stored = app.db.host_lookup(id).await.unwrap().unwrap();
    assert_eq!(stored.tenant_id, tenant.id);
    assert_eq!(stored.public_key, public_key_to_sec1(key.verifying_key()));
    assert_eq!(uses_and_hosts(&app, tenant.id).await, (1, 1));
}

#[tokio::test]
async fn an_expired_an_exhausted_a_revoked_and_an_unknown_token_all_fail_the_same_way() {
    let app = TestApp::new().await;
    let tenant = app.tenant_with_users().await;
    let (_, expired) = app
        .enrollment_token(&tenant, 1, Duration::seconds(-1))
        .await;
    let exhausted = token(&app, &tenant).await;
    try_enroll(&app, &exhausted).await.assert_status(201);
    let (id, revoked) = app.enrollment_token(&tenant, 1, Duration::HOUR).await;
    let mut tx = app.db.begin(tenant.id).await.unwrap();
    tokens::revoke(&mut tx, Actor::System, id).await.unwrap();
    tx.commit().await.unwrap();
    let suspended_tenant = app.tenant_with_users().await;
    let suspended = token(&app, &suspended_tenant).await;
    provisioner()
        .await
        .set_tenant_status(suspended_tenant.id, patchfleet_db::TenantStatus::Suspended)
        .await
        .unwrap();
    let unknown = format!("pfe_{}", b64url_encode(&[7; 32]));

    let mut answers = Vec::new();
    for token in [
        &expired, &exhausted, &revoked, &suspended, &unknown, "", "x",
    ] {
        let response = try_enroll(&app, token).await;
        response.assert_error(401, "enrollment_token_invalid");
        answers.push((response.headers, response.text));
    }
    assert!(answers.iter().all(|answer| *answer == answers[0]));
}

#[tokio::test]
async fn a_signature_by_another_key_fails_and_uses_no_token_use() {
    let app = TestApp::new().await;
    let tenant = app.tenant_with_users().await;
    let key = new_key();
    let body = enroll_body(&key, &token(&app, &tenant).await);
    app.send(enrollment(&new_key(), &body).build())
        .await
        .assert_error(401, "agent_auth_failed");
    assert_eq!(uses_and_hosts(&app, tenant.id).await, (0, 0));

    // The token still works for whoever has the key.
    app.send(enrollment(&key, &body).build())
        .await
        .assert_status(201);
}

#[tokio::test]
async fn an_altered_enrollment_fails() {
    let app = TestApp::new().await;
    let tenant = app.tenant_with_users().await;
    let key = new_key();
    let body = enroll_body(&key, &token(&app, &tenant).await);
    let good = enrollment(&key, &body);
    let alter = |change: &dyn Fn(&mut AgentRequest)| {
        let mut altered = good.clone();
        change(&mut altered);
        altered
    };
    let other_host = EnrollRequest {
        hostname: "db-01.example.com".to_owned(),
        ..body.clone()
    };
    let altered = [
        alter(&|request| request.path.push_str("?a=1")),
        alter(&|request| request.body = serde_json::to_vec(&other_host).unwrap()),
        alter(&|request| request.body.push(b' ')),
        alter(&|request| request.set(HEADER_TIMESTAMP, &(now() + 1).to_string())),
        alter(&|request| request.set(HEADER_NONCE, &b64url_encode(&[1; 16]))),
        alter(&|request| request.set(HEADER_NONCE, &b64url_encode(&[1; 15]))),
        alter(&|request| request.set(HEADER_SIGNATURE, &b64url_encode(&[1; 64]))),
        alter(&|request| drop(request.headers.remove(HEADER_TIMESTAMP))),
        alter(&|request| drop(request.headers.remove(HEADER_NONCE))),
        alter(&|request| drop(request.headers.remove(HEADER_SIGNATURE))),
        alter(&|request| {
            request
                .headers
                .append(HEADER_NONCE, HeaderValue::from_static("x"));
        }),
    ];
    let mut answers = Vec::new();
    for request in altered {
        let response = app.send(request.build()).await;
        response.assert_error(401, "agent_auth_failed");
        answers.push((response.headers, response.text));
    }
    assert!(answers.iter().all(|answer| *answer == answers[0]));
    assert_eq!(uses_and_hosts(&app, tenant.id).await, (0, 0));
    app.send(good.build()).await.assert_status(201);
}

#[tokio::test]
async fn a_late_enrollment_request_fails() {
    let app = TestApp::new().await;
    let tenant = app.tenant_with_users().await;
    let key = new_key();
    let body = enroll_body(&key, &token(&app, &tenant).await);
    let body = serde_json::to_vec(&body).unwrap();
    for offset in [-301, 301] {
        let timestamp = start_of_a_second().await + offset;
        app.send(enrollment_of_bytes(&key, timestamp, &body).build())
            .await
            .assert_error(401, "agent_auth_failed");
    }
    assert_eq!(uses_and_hosts(&app, tenant.id).await, (0, 0));
    let timestamp = start_of_a_second().await - 299;
    app.send(enrollment_of_bytes(&key, timestamp, &body).build())
        .await
        .assert_status(201);
}

#[tokio::test]
async fn a_repeated_enrollment_makes_no_second_host() {
    let app = TestApp::new().await;
    let tenant = app.tenant_with_users().await;
    let key = new_key();
    let (_, token) = app.enrollment_token(&tenant, 5, Duration::HOUR).await;
    let request = enrollment(&key, &enroll_body(&key, &token));
    app.send(request.build()).await.assert_status(201);
    // The same bytes, and a new request with the same key.
    for again in [request, enrollment(&key, &enroll_body(&key, &token))] {
        app.send(again.build()).await.assert_error(409, "conflict");
    }
    assert_eq!(uses_and_hosts(&app, tenant.id).await, (1, 1));
}

#[tokio::test]
async fn a_key_enrolled_in_one_tenant_cannot_enroll_in_another() {
    let app = TestApp::new().await;
    let a = app.tenant_with_users().await;
    let b = app.tenant_with_users().await;
    let agent = app.enrolled_agent(&a).await;
    let token = token(&app, &b).await;

    let body = enroll_body(&agent.key, &token);
    app.send(enrollment(&agent.key, &body).build())
        .await
        .assert_error(409, "conflict");

    // No host, and no use of the token: it still enrolls a host with its own key.
    assert_eq!(uses_and_hosts(&app, b.id).await, (0, 0));
    try_enroll(&app, &token).await.assert_status(201);
    // The host in the first tenant is untouched.
    app.send(agent.checkin().build()).await.assert_status(200);
}

#[tokio::test(flavor = "multi_thread")]
async fn two_simultaneous_requests_with_a_single_use_token_enroll_exactly_one_host() {
    let app = Arc::new(TestApp::new().await);
    let tenant = app.tenant_with_users().await;
    for round in 0..25 {
        let token = token(&app, &tenant).await;
        let barrier = Arc::new(Barrier::new(2));
        let tasks = [(); 2].map(|()| {
            let (app, barrier) = (app.clone(), barrier.clone());
            let key = new_key();
            let request = enrollment(&key, &enroll_body(&key, &token)).build();
            tokio::spawn(async move {
                barrier.wait().await;
                app.send(request).await
            })
        });
        let mut statuses = Vec::new();
        for task in tasks {
            let response = task.await.unwrap();
            if response.status != StatusCode::CREATED {
                response.assert_error(401, "enrollment_token_invalid");
            }
            statuses.push(response.status.as_u16());
        }
        statuses.sort_unstable();
        assert_eq!(statuses, [201, 401], "round {round}");
        // Newest first.
        assert_eq!(app.tokens(tenant.id).await[0].use_count, 1);
        let entries = app.audit_entries(tenant.id).await;
        let enrolled = entries
            .iter()
            .filter(|entry| entry.action == "host.enrolled");
        assert_eq!(enrolled.count(), round + 1);
    }
}

#[tokio::test]
async fn the_token_of_tenant_a_never_enrolls_into_tenant_b() {
    let app = TestApp::new().await;
    let a = app.tenant_with_users().await;
    let b = app.tenant_with_users().await;
    let token = token(&app, &a).await;
    let key = new_key();
    let body = enroll_body(&key, &token);

    // Naming the other tenant is not a field, a query or a header that counts.
    let mut naming_b = serde_json::to_value(&body).unwrap();
    naming_b["tenant_id"] = json!(b.id);
    let request = enrollment_of_bytes(&key, now(), naming_b.to_string().as_bytes());
    app.send(request.build())
        .await
        .assert_error(400, "invalid_request");
    let mut request = enrollment(&key, &body);
    request.set("x-patchfleet-tenant", &b.id.to_string());
    let response = app.send(request.build()).await.assert_status(201);

    let answer: EnrollResponse = serde_json::from_str(&response.text).unwrap();
    assert_eq!(answer.tenant_id, a.id.0);
    assert!(app.host(b.id, HostId(answer.host_id)).await.is_none());
    let entries = app.audit_entries(b.id).await;
    assert!(entries.iter().all(|entry| entry.action != "host.enrolled"));
}

#[tokio::test]
async fn an_unsupported_protocol_version_is_refused() {
    let app = TestApp::new().await;
    let tenant = app.tenant_with_users().await;
    let key = new_key();
    let body = enroll_body(&key, &token(&app, &tenant).await);
    for protocol_version in [0, PROTOCOL_VERSION + 1] {
        let body = EnrollRequest {
            protocol_version,
            ..body.clone()
        };
        app.send(enrollment(&key, &body).build())
            .await
            .assert_error(400, "unsupported_protocol");
        // Before the time and the signature are looked at.
        let bytes = serde_json::to_vec(&body).unwrap();
        app.send(enrollment_of_bytes(&new_key(), 0, &bytes).build())
            .await
            .assert_error(400, "unsupported_protocol");
    }
    assert_eq!(uses_and_hosts(&app, tenant.id).await, (0, 0));
}

#[tokio::test]
async fn a_malformed_body_is_refused_without_quoting_it() {
    let app = TestApp::new().await;
    let tenant = app.tenant_with_users().await;
    let token = token(&app, &tenant).await;
    let key = new_key();
    let good = serde_json::to_value(enroll_body(&key, &token)).unwrap();
    let with = |pointer: &str, value: Value| {
        let mut body = good.clone();
        *body.pointer_mut(pointer).unwrap() = value;
        body.to_string().into_bytes()
    };
    let compressed = key.verifying_key().to_sec1_point(true);
    let mut unknown_field = good.clone();
    unknown_field[token.as_str()] = json!(1);
    let public_key = good["public_key"].as_str().unwrap();
    let bodies = [
        Vec::new(),
        b"{".to_vec(),
        b"\xff".to_vec(),
        token.clone().into_bytes(),
        unknown_field.to_string().into_bytes(),
        with("/token", json!([token])),
        with("/token", json!("t".repeat(129))),
        with("/protocol_version", json!(token)),
        with("/hostname", json!("a b")),
        with("/os/id", json!("fedora")),
        with("/os/version_id", json!("")),
        with("/os/version_id", json!("24.04\0")),
        with("/os/version_id", json!("1".repeat(254))),
        with("/architecture", json!("riscv64")),
        with("/public_key", json!("")),
        with("/public_key", json!(format!("{public_key}="))),
        with("/public_key", json!(b64url_encode(&[4; 65]))),
        with("/public_key", json!(b64url_encode(compressed.as_bytes()))),
    ];
    let mut answers = Vec::new();
    for body in bodies {
        // Before the time and the signature are looked at.
        for timestamp in [now(), 0] {
            let request = enrollment_of_bytes(&key, timestamp, &body);
            let response = app.send(request.build()).await;
            response.assert_error(400, "invalid_request");
            answers.push((response.headers, response.text));
        }
    }
    assert!(answers.iter().all(|answer| *answer == answers[0]));
    assert_eq!(uses_and_hosts(&app, tenant.id).await, (0, 0));
}

#[tokio::test]
async fn enrollment_writes_one_audit_entry_and_no_token_in_it() {
    let app = TestApp::new().await;
    let tenant = app.tenant_with_users().await;
    let (id, token) = app.enrollment_token(&tenant, 1, Duration::HOUR).await;
    let before = app.audit_entries(tenant.id).await.len();
    let response = try_enroll(&app, &token).await.assert_status(201);
    let answer: EnrollResponse = serde_json::from_str(&response.text).unwrap();

    let entries = app.audit_entries(tenant.id).await;
    assert_eq!(entries.len(), before + 1);
    let entry = &entries[0];
    assert_eq!(entry.action, "host.enrolled");
    assert_eq!(entry.actor, Actor::EnrollmentToken(id));
    assert_eq!(entry.target_type, "host");
    assert_eq!(entry.target_id, Some(answer.host_id));
    assert_eq!(entry.details, json!({ "hostname": "web-01.example.com" }));
    // Neither there nor anywhere else.
    let database = patchfleet_db::testing::TestDatabase::shared();
    assert!(database.columns_containing(&token[4..]).await.is_empty());
    assert!(!response.text.contains(&token[4..]));
}

#[tokio::test]
async fn a_tenant_without_a_signing_key_is_a_fault_of_the_server() {
    let app = TestApp::new().await;
    let mut provisioner = provisioner().await;
    let id = provisioner.create_tenant("No key").await.unwrap();
    let admin = app.user_without_membership(id).await;
    let tenant = Tenant {
        id,
        users: vec![support::User {
            role: patchfleet_db::Role::Admin,
            ..admin
        }],
    };
    let token = token(&app, &tenant).await;
    try_enroll(&app, &token).await.assert_error(500, "internal");
    assert_eq!(uses_and_hosts(&app, id).await, (0, 0));
}

#[tokio::test]
async fn an_oversized_body_is_refused() {
    let app = TestApp::new().await;
    let tenant = app.tenant_with_users().await;
    let key = new_key();
    let body = serde_json::to_vec(&enroll_body(&key, &token(&app, &tenant).await)).unwrap();
    let padded = |length: usize| {
        let mut body = body.clone();
        body.resize(length, b' ');
        body
    };
    let limit = 16 * 1024;
    // Whatever else is wrong with it.
    for signer in [&key, &new_key()] {
        app.send(enrollment_of_bytes(signer, now(), &padded(limit + 1)).build())
            .await
            .assert_error(413, "payload_too_large");
    }
    assert_eq!(uses_and_hosts(&app, tenant.id).await, (0, 0));
    app.send(enrollment_of_bytes(&key, now(), &padded(limit)).build())
        .await
        .assert_status(201);
}

#[tokio::test]
async fn only_post_enrolls() {
    let app = TestApp::new().await;
    let id = Uuid::now_v7();
    app.request(Method::GET, ENROLL, None, None)
        .await
        .assert_error(405, "method_not_allowed");
    app.request(Method::GET, &format!("{ENROLL}/{id}"), None, None)
        .await
        .assert_error(404, "not_found");
}
