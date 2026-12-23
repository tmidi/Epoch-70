//! Tries to reach another tenant's rows, as `patchfleet_app`, in every tenant
//! table. Needs `just up`.

// `allow-unwrap-in-tests` does not reach the helper functions of this file.
#![allow(clippy::unwrap_used)]

mod support;

use patchfleet_db::testing::TestDatabase;
use sqlx::postgres::PgPoolOptions;
use sqlx::{AssertSqlSafe, PgConnection};
use support::{REFUSED, app, begin, create_tenant, owner, refusal, tenant_column, tenant_tables};
use tokio::sync::OnceCell;

/// SQLSTATE `foreign_key_violation`.
const REFERENCED: &str = "23503";

/// SQLSTATE `unique_violation`.
const DUPLICATE: &str = "23505";

/// For each tenant table, SQL that inserts one valid row for the tenant `$1`.
/// In this order: a row may refer to rows of the tables before it. `None` for
/// `tenants`, whose row is the tenant.
const FIXTURES: [(&str, Option<&str>); 8] = [
    ("tenants", None),
    (
        "memberships",
        Some(
            "WITH u AS (
               INSERT INTO users (email, password_hash)
               VALUES ('user@' || $1 || '.test', 'not a hash') RETURNING id)
             INSERT INTO memberships (tenant_id, user_id, role)
             SELECT $1::uuid, id, 'viewer' FROM u",
        ),
    ),
    (
        "sessions",
        Some(
            "INSERT INTO sessions (tenant_id, user_id, token_hash, expires_at)
             SELECT tenant_id, user_id, sha256(convert_to($1, 'UTF8')), now() + interval '1 hour'
             FROM memberships WHERE tenant_id = $1::uuid",
        ),
    ),
    (
        "enrollment_tokens",
        Some(
            "INSERT INTO enrollment_tokens (tenant_id, token_hash, max_uses, expires_at, created_by)
             SELECT tenant_id, sha256(convert_to($1, 'UTF8')), 1, now() + interval '1 hour', user_id
             FROM memberships WHERE tenant_id = $1::uuid",
        ),
    ),
    (
        "hosts",
        Some(
            "INSERT INTO hosts
               (tenant_id, hostname, os_id, os_version, architecture, public_key, enrolled_with)
             SELECT tenant_id, 'host', 'debian', '13', 'amd64', convert_to($1, 'UTF8'), id
             FROM enrollment_tokens WHERE tenant_id = $1::uuid",
        ),
    ),
    (
        "tenant_signing_keys",
        Some(
            "INSERT INTO tenant_signing_keys (tenant_id, public_key)
             VALUES ($1::uuid, convert_to($1, 'UTF8'))",
        ),
    ),
    (
        "agent_nonces",
        Some(
            // Old enough that the services may delete it: only the tenant is then
            // wrong with a DELETE from another one.
            "INSERT INTO agent_nonces (tenant_id, host_id, nonce, seen_at)
             SELECT tenant_id, id, '\\x01', now() - interval '1 hour' FROM hosts WHERE tenant_id = $1::uuid",
        ),
    ),
    (
        "audit_log",
        Some(
            "INSERT INTO audit_log (tenant_id, actor_type, action, target_type)
             VALUES ($1::uuid, 'system', 'test.written', 'test')",
        ),
    ),
];

/// Gives `patchfleet_app` every right on the tables of this process's database.
/// Then nothing but row-level security stands between the tenants: with the real
/// grants, which `catalog.rs` checks, a missing grant would hide a missing policy.
async fn grant_everything() {
    static GRANTED: OnceCell<()> = OnceCell::const_new();
    GRANTED
        .get_or_init(|| async {
            sqlx::query(
                "GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA public
                 TO patchfleet_app",
            )
            .execute(&mut owner().await)
            .await
            .unwrap();
        })
        .await;
}

/// A new tenant with one row in every tenant table.
async fn populated_tenant(owner: &mut PgConnection) -> String {
    let tenant = create_tenant(owner).await;
    let mut tx = begin(owner, &tenant).await;
    for (table, insert) in FIXTURES {
        let Some(insert) = insert else { continue };
        let inserted = sqlx::query(insert)
            .bind(&tenant)
            .execute(&mut *tx)
            .await
            .unwrap_or_else(|error| panic!("{table}: {error}"))
            .rows_affected();
        assert_eq!(inserted, 1, "{table}: rows inserted by the fixture");
    }
    tx.commit().await.unwrap();
    tenant
}

/// The tenant's only row in `table`, as JSON, read as the owner.
async fn row_of(owner: &mut PgConnection, table: &str, tenant: &str) -> String {
    let column = tenant_column(table);
    let mut tx = begin(owner, tenant).await;
    sqlx::query_scalar(AssertSqlSafe(format!(
        "SELECT to_jsonb(t)::text FROM {table} t WHERE {column} = $1::uuid"
    )))
    .bind(tenant)
    .fetch_one(&mut *tx)
    .await
    .unwrap_or_else(|error| panic!("{table}: {error}"))
}

/// Inserts a row given as JSON.
fn insert_json(table: &str) -> AssertSqlSafe<String> {
    AssertSqlSafe(format!(
        "INSERT INTO {table} SELECT * FROM jsonb_populate_record(NULL::{table}, $1::jsonb)"
    ))
}

#[track_caller]
fn assert_refused_by_policy(result: Result<impl Sized, sqlx::Error>, what: &str) {
    let (code, message) = refusal(result, what);
    assert_eq!(code, REFUSED, "{what}: {message}");
    // By the tenant's policy: the message names a restrictive one.
    assert!(
        message.contains("violates row-level security policy for table"),
        "{what}: {message}"
    );
}

#[tokio::test]
async fn every_tenant_table_has_a_fixture() {
    let mut with_fixture: Vec<_> = FIXTURES.iter().map(|(table, _)| *table).collect();
    with_fixture.sort_unstable();
    assert_eq!(with_fixture, tenant_tables(&mut owner().await).await);
}

#[tokio::test]
async fn a_tenant_cannot_reach_another_tenants_rows() {
    grant_everything().await;
    let mut owner = owner().await;
    let mut app = app().await;
    let a = populated_tenant(&mut owner).await;
    let b = populated_tenant(&mut owner).await;

    for table in tenant_tables(&mut owner).await {
        let column = tenant_column(&table);
        let row_of_b = row_of(&mut owner, &table, &b).await;

        // SELECT: only A's row, with and without asking for B's.
        let mut tx = begin(&mut app, &a).await;
        let visible: Vec<String> =
            sqlx::query_scalar(AssertSqlSafe(format!("SELECT {column}::text FROM {table}")))
                .fetch_all(&mut *tx)
                .await
                .unwrap_or_else(|error| panic!("{table}: SELECT: {error}"));
        assert_eq!(visible, [a.as_str()], "{table}: SELECT with A set");
        let of_b: i64 = sqlx::query_scalar(AssertSqlSafe(format!(
            "SELECT count(*) FROM {table} WHERE {column} = $1::uuid"
        )))
        .bind(&b)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        assert_eq!(of_b, 0, "{table}: SELECT of B's row with A set");
        drop(tx);

        // INSERT: B's own row again. With B set the policy lets it through to the
        // unique index, so with A set only the tenant is wrong with it.
        let mut tx = begin(&mut app, &b).await;
        let result = sqlx::query(insert_json(&table))
            .bind(&row_of_b)
            .execute(&mut *tx)
            .await;
        let what = format!("{table}: INSERT of B's row");
        assert_eq!(refusal(result, &what).0, DUPLICATE, "{what} with B set");
        drop(tx);
        let mut tx = begin(&mut app, &a).await;
        let result = sqlx::query(insert_json(&table))
            .bind(&row_of_b)
            .execute(&mut *tx)
            .await;
        assert_refused_by_policy(result, &format!("{what} with A set"));
        drop(tx);

        // UPDATE and DELETE aimed at B's row. The update works with B set.
        let update = format!("UPDATE {table} SET {column} = {column} WHERE {column} = $1::uuid");
        let delete = format!("DELETE FROM {table} WHERE {column} = $1::uuid");
        for (tenant, statement, expected) in [(&b, &update, 1), (&a, &update, 0), (&a, &delete, 0)]
        {
            let mut tx = begin(&mut app, tenant).await;
            let changed = sqlx::query(AssertSqlSafe(statement.clone()))
                .bind(&b)
                .execute(&mut *tx)
                .await
                .unwrap_or_else(|error| panic!("{table}: {statement}: {error}"))
                .rows_affected();
            assert_eq!(changed, expected, "{table}: rows changed by {statement}");
            tx.commit().await.unwrap();
        }
        // With B set the same DELETE reaches the row: it goes, or the rows that
        // refer to it hold it back.
        let mut tx = begin(&mut app, &b).await;
        let reached = match sqlx::query(AssertSqlSafe(delete.clone()))
            .bind(&b)
            .execute(&mut *tx)
            .await
        {
            Ok(done) => done.rows_affected() == 1,
            result => refusal(result, &table).0 == REFERENCED,
        };
        assert!(reached, "{table}: {delete} with B set reached no row");
        drop(tx);

        // UPDATE that gives A's own row to B.
        let mut tx = begin(&mut app, &a).await;
        let result = sqlx::query(AssertSqlSafe(format!(
            "UPDATE {table} SET {column} = $1::uuid WHERE {column} = $2::uuid"
        )))
        .bind(&b)
        .bind(&a)
        .execute(&mut *tx)
        .await;
        assert_refused_by_policy(result, &format!("{table}: UPDATE that moves A's row to B"));
        drop(tx);

        assert_eq!(
            row_of(&mut owner, &table, &b).await,
            row_of_b,
            "{table}: B's row changed"
        );
    }
}

#[tokio::test]
async fn no_tenant_set_returns_zero_rows() {
    grant_everything().await;
    let mut owner = owner().await;
    let tenant = populated_tenant(&mut owner).await;

    for table in tenant_tables(&mut owner).await {
        let row = row_of(&mut owner, &table, &tenant).await;
        // A new connection: there the setting has never existed.
        let mut app = app().await;
        for setting in ["not set", "empty"] {
            if setting == "empty" {
                sqlx::query("SELECT set_config('app.tenant_id', '', false)")
                    .execute(&mut app)
                    .await
                    .unwrap();
            }
            let count: i64 =
                sqlx::query_scalar(AssertSqlSafe(format!("SELECT count(*) FROM {table}")))
                    .fetch_one(&mut app)
                    .await
                    .unwrap_or_else(|error| panic!("{table}: tenant {setting}: {error}"));
            assert_eq!(count, 0, "{table}: rows seen with the tenant {setting}");
            let result = sqlx::query(insert_json(&table))
                .bind(&row)
                .execute(&mut app)
                .await;
            assert_refused_by_policy(result, &format!("{table}: INSERT, tenant {setting}"));
        }
    }
}

#[tokio::test]
async fn a_tenant_setting_does_not_outlive_its_transaction() {
    let tenant = populated_tenant(&mut owner().await).await;
    let pool = PgPoolOptions::new()
        .max_connections(1)
        .connect(TestDatabase::shared().app_url())
        .await
        .unwrap();
    let look = "SELECT pg_backend_pid(), (SELECT count(*) FROM hosts)";

    let mut connection = pool.acquire().await.unwrap();
    let mut tx = begin(&mut connection, &tenant).await;
    let (first_pid, inside): (i32, i64) = sqlx::query_as(look).fetch_one(&mut *tx).await.unwrap();
    tx.commit().await.unwrap();
    drop(connection);
    let (second_pid, after): (i32, i64) = sqlx::query_as(look).fetch_one(&pool).await.unwrap();

    assert_eq!(first_pid, second_pid, "not the same connection");
    assert_eq!(inside, 1, "rows seen with the tenant set");
    assert_eq!(after, 0, "rows seen after the commit");
}
