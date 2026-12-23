//! `POST /api/v1/hosts/{id}/revoke`.

// `allow-unwrap-in-tests` does not reach helper functions.
#![allow(clippy::unwrap_used)]

mod support;

use axum::http::Method;
use patchfleet_db::{Actor, HostStatus, TenantId};
use support::{HOSTS, TestApp};
use uuid::Uuid;

async fn revocations(app: &TestApp, tenant: TenantId) -> Vec<(Actor, Option<Uuid>)> {
    app.audit_entries(tenant)
        .await
        .into_iter()
        .filter(|entry| entry.action == "host.revoked")
        .map(|entry| (entry.actor, entry.target_id))
        .collect()
}

#[tokio::test]
async fn an_admin_revokes_a_host() {
    let app = TestApp::new().await;
    let tenant = app.tenant_with_users().await;
    let host = app.enrolled_agent(&tenant).await.host_id;
    let neighbour = app.enrolled_agent(&tenant).await;
    let session = app.login_as(tenant.admin()).await;

    let response = app
        .request(
            Method::POST,
            &format!("{HOSTS}/{host}/revoke"),
            Some(&session),
            None,
        )
        .await
        .assert_status(204);

    assert!(response.text.is_empty());
    let revoked = app.host(tenant.id, host).await.unwrap();
    assert_eq!(revoked.status, HostStatus::Revoked);
    assert_eq!(
        revocations(&app, tenant.id).await,
        [(Actor::User(tenant.admin().id), Some(host.0))]
    );
    // Only that one.
    app.send(neighbour.checkin().build())
        .await
        .assert_status(200);
}

#[tokio::test]
async fn revoking_another_tenants_host_is_404() {
    let app = TestApp::new().await;
    let tenant = app.tenant_with_users().await;
    let agent = app.enrolled_agent(&tenant).await;
    let other = app.tenant_with_users().await;
    let stranger = app.login_as(other.admin()).await;

    let unknown = Uuid::now_v7().to_string();
    for id in [&agent.host_id.to_string(), &unknown, "x", "%00", "%ff"] {
        app.request(
            Method::POST,
            &format!("{HOSTS}/{id}/revoke"),
            Some(&stranger),
            None,
        )
        .await
        .assert_error(404, "not_found");
    }

    let host = app.host(tenant.id, agent.host_id).await.unwrap();
    assert_eq!(host.status, HostStatus::Active);
    assert_eq!(revocations(&app, tenant.id).await, []);
    assert_eq!(revocations(&app, other.id).await, []);
    app.send(agent.checkin().build()).await.assert_status(200);
}

#[tokio::test]
async fn revoking_twice_writes_one_audit_entry() {
    let app = TestApp::new().await;
    let tenant = app.tenant_with_users().await;
    let host = app.enrolled_agent(&tenant).await.host_id;
    let session = app.login_as(tenant.admin()).await;
    let path = format!("{HOSTS}/{host}/revoke");
    for _ in 0..2 {
        app.request(Method::POST, &path, Some(&session), None)
            .await
            .assert_status(204);
    }
    assert_eq!(revocations(&app, tenant.id).await.len(), 1);
}
