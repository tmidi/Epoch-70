//! A host that is revoked while its request is being answered. The only test of its
//! file, because it watches what else waits in the database of its process.

mod support;

use std::time::Duration;

use patchfleet_db::testing::TestDatabase;
use patchfleet_db::{Actor, RevokeOutcome, hosts};
use patchfleet_protocol::HEADER_NONCE;
use patchfleet_protocol::encoding::b64url_decode;
use support::TestApp;

#[tokio::test]
async fn a_host_revoked_after_its_signature_was_checked_is_refused() {
    let app = TestApp::new().await;
    let tenant = app.tenant_with_users().await;
    let agent = app.enrolled_agent(&tenant).await;
    let request = agent.checkin();

    // Holds the request where it records its nonce, after the check that the host
    // is active: another transaction has written the same nonce.
    let nonce = b64url_decode(request.header(HEADER_NONCE)).unwrap();
    let mut holder = app.db.begin(tenant.id).await.unwrap();
    hosts::record_nonce(&mut holder, agent.host_id, &nonce, Duration::from_mins(15))
        .await
        .unwrap();
    let revoke = async {
        TestDatabase::shared().wait_until_blocked().await;
        let mut tx = app.db.begin(tenant.id).await.unwrap();
        let actor = Actor::User(tenant.admin().id);
        let outcome = hosts::revoke(&mut tx, actor, agent.host_id).await.unwrap();
        assert_eq!(outcome, RevokeOutcome::Revoked);
        tx.commit().await.unwrap();
        // Rolled back: the request's own nonce is the first.
        drop(holder);
    };
    let (response, ()) = tokio::join!(app.send(request.build()), revoke);

    response.assert_error(401, "agent_auth_failed");
    let host = app.host(tenant.id, agent.host_id).await.unwrap();
    assert_eq!(host.last_seen_at, None);
}
