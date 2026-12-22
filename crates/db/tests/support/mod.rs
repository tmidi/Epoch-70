//! What `catalog.rs` and `isolation.rs` share.

// `allow-unwrap-in-tests` does not reach helper functions.
#![allow(clippy::unwrap_used)]

use patchfleet_db::testing::TestDatabase;
use sqlx::{Connection, PgConnection, Postgres, Transaction};

/// SQLSTATE `insufficient_privilege`: a missing grant, or a row that a policy
/// refuses. The message tells them apart.
pub const REFUSED: &str = "42501";

pub async fn owner() -> PgConnection {
    PgConnection::connect(TestDatabase::shared().owner_url())
        .await
        .unwrap()
}

pub async fn app() -> PgConnection {
    PgConnection::connect(TestDatabase::shared().app_url())
        .await
        .unwrap()
}

/// A transaction with `tenant` set, as every query of a service runs.
pub async fn begin<'a>(
    connection: &'a mut PgConnection,
    tenant: &str,
) -> Transaction<'a, Postgres> {
    let mut tx = connection.begin().await.unwrap();
    sqlx::query("SELECT set_config('app.tenant_id', $1, true)")
        .bind(tenant)
        .execute(&mut *tx)
        .await
        .unwrap();
    tx
}

/// Creates a tenant, with nothing in it, and returns its ID.
pub async fn create_tenant(owner: &mut PgConnection) -> String {
    let id: String = sqlx::query_scalar("SELECT uuidv7()::text")
        .fetch_one(&mut *owner)
        .await
        .unwrap();
    // The policy applies to an owner that is not a superuser too.
    let mut tx = begin(owner, &id).await;
    sqlx::query("INSERT INTO tenants (id, name) VALUES ($1::uuid, 'test tenant')")
        .bind(&id)
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    id
}

/// The tables in `public` that belong to a tenant, sorted by name: those with a
/// `tenant_id`, and `tenants`.
pub async fn tenant_tables(connection: &mut PgConnection) -> Vec<String> {
    let tables: Vec<String> = sqlx::query_scalar(
        "SELECT c.relname::text FROM pg_class c
         WHERE c.relnamespace = 'public'::regnamespace AND c.relkind IN ('r', 'p')
           AND (c.relname = 'tenants' OR EXISTS (
             SELECT FROM pg_attribute a
             WHERE a.attrelid = c.oid AND a.attname = 'tenant_id' AND NOT a.attisdropped))
         ORDER BY c.relname::text COLLATE \"C\"",
    )
    .fetch_all(connection)
    .await
    .unwrap();
    assert!(!tables.is_empty(), "the database has no tenant tables");
    tables
}

/// The column that holds the tenant's ID.
pub fn tenant_column(table: &str) -> &'static str {
    if table == "tenants" {
        "id"
    } else {
        "tenant_id"
    }
}

/// The SQLSTATE and the message of a statement that the server refused.
#[track_caller]
pub fn refusal<T>(result: Result<T, sqlx::Error>, what: &str) -> (String, String) {
    match result {
        Err(sqlx::Error::Database(error)) => (
            error.code().unwrap_or_default().into_owned(),
            error.message().to_owned(),
        ),
        Err(error) => panic!("{what}: {error}"),
        Ok(_) => panic!("{what}: was accepted"),
    }
}
