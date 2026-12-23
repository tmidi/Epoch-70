//! The helpers for the tests of other crates. Needs `just up`.

mod support;

use patchfleet_db::testing::TestDatabase;
use support::{db, in_an_hour, new_tenant, new_token, provisioner};
use uuid::Uuid;

#[tokio::test]
async fn a_text_is_found_in_every_column_that_holds_it() {
    let database = TestDatabase::shared();
    let name = Uuid::new_v4().to_string();
    assert!(database.columns_containing(&name).await.is_empty());

    // In a text column, and within the JSON of the audit entry.
    let mut provisioner = provisioner().await;
    provisioner
        .create_tenant(&format!("tenant {name}!"))
        .await
        .unwrap();
    assert_eq!(
        database.columns_containing(&name).await,
        ["audit_log.details", "tenants.name"]
    );

    // Bytes, as hexadecimal.
    let (hash, _) = new_token(&db().await, new_tenant().await, 1, in_an_hour()).await;
    let hex: String = hash.iter().map(|byte| format!("{byte:02x}")).collect();
    assert_eq!(
        database.columns_containing(&hex).await,
        ["enrollment_tokens.token_hash"]
    );
}
