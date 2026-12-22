//! What the test files share.

// `allow-unwrap-in-tests` does not reach helper functions.
#![allow(clippy::unwrap_used)]
// Each test file uses a part of it.
#![allow(dead_code)]

use patchfleet_db::testing::TestDatabase;
use patchfleet_db::{
    Actor, AuditRow, Db, NewHost, Page, Paged, Provisioner, Role, TenantId, TenantStatus, TokenRow,
    UserId, audit, tokens,
};
use sqlx::{AssertSqlSafe, Connection, PgConnection, Postgres, Transaction};
use time::{Duration, OffsetDateTime};
use uuid::Uuid;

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

/// A whole list, on one page.
pub const ALL: Page = Page {
    limit: 200,
    after: None,
};

/// A connection pool of its own, as a service has.
pub async fn db() -> Db {
    Db::connect(TestDatabase::shared().app_url()).await.unwrap()
}

pub async fn provisioner() -> Provisioner {
    Provisioner::connect(TestDatabase::shared().owner_url())
        .await
        .unwrap()
}

/// A tenant with a signing key and one admin.
#[derive(Clone, Copy)]
pub struct Tenant {
    pub id: TenantId,
    pub admin: UserId,
}

pub async fn new_tenant() -> Tenant {
    let mut provisioner = provisioner().await;
    let id = provisioner.create_tenant("test tenant").await.unwrap();
    provisioner
        .add_signing_key(id, id.0.as_bytes(), None)
        .await
        .unwrap();
    let admin = new_user(&mut provisioner, id, Role::Admin).await;
    Tenant { id, admin }
}

pub async fn new_user(provisioner: &mut Provisioner, tenant: TenantId, role: Role) -> UserId {
    let email = format!("{}@test.example", Uuid::new_v4());
    let user = provisioner
        .create_user(tenant, &email, "not a hash")
        .await
        .unwrap();
    provisioner
        .add_membership(tenant, user, role)
        .await
        .unwrap();
    user
}

/// Runs one statement as the owner with `tenant` set, and `$1` its ID.
pub async fn as_owner(tenant: TenantId, statement: &str) -> u64 {
    let mut owner = owner().await;
    let mut tx = begin(&mut owner, &tenant.to_string()).await;
    let changed = sqlx::query(AssertSqlSafe(statement.to_owned()))
        .bind(tenant.0)
        .execute(&mut *tx)
        .await
        .unwrap()
        .rows_affected();
    tx.commit().await.unwrap();
    changed
}

/// Reads one number as the owner with `tenant` set, and `$1` its ID.
pub async fn count(tenant: TenantId, query: &str) -> i64 {
    let mut owner = owner().await;
    let mut tx = begin(&mut owner, &tenant.to_string()).await;
    sqlx::query_scalar(AssertSqlSafe(query.to_owned()))
        .bind(tenant.0)
        .fetch_one(&mut *tx)
        .await
        .unwrap()
}

pub async fn suspend(tenant: TenantId) {
    let mut provisioner = provisioner().await;
    provisioner
        .set_tenant_status(tenant, TenantStatus::Suspended)
        .await
        .unwrap();
}

/// A `Db` each for racers: one pool may have fewer connections than there are
/// racers.
pub async fn dbs(number: usize) -> Vec<Db> {
    let mut dbs = Vec::new();
    for _ in 0..number {
        dbs.push(db().await);
    }
    dbs
}

/// 32 bytes that no other test uses.
pub fn random_hash() -> [u8; 32] {
    let mut hash = [0; 32];
    hash[..16].copy_from_slice(Uuid::new_v4().as_bytes());
    hash[16..].copy_from_slice(Uuid::new_v4().as_bytes());
    hash
}

pub fn in_an_hour() -> OffsetDateTime {
    OffsetDateTime::now_utc() + Duration::HOUR
}

pub async fn new_token(
    db: &Db,
    tenant: Tenant,
    max_uses: u32,
    expires_at: OffsetDateTime,
) -> ([u8; 32], TokenRow) {
    let hash = random_hash();
    let mut tx = db.begin(tenant.id).await.unwrap();
    let token = tokens::create(&mut tx, tenant.admin, &hash, max_uses, expires_at)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    (hash, token)
}

/// A host with a key that no other test uses.
pub fn new_host() -> NewHost {
    NewHost {
        public_key: random_hash().to_vec(),
        hostname: "web-1".to_owned(),
        os_id: "debian".to_owned(),
        os_version: "13".to_owned(),
        architecture: "amd64".to_owned(),
    }
}

pub async fn audit_page(db: &Db, tenant: TenantId, page: Page) -> Paged<AuditRow> {
    let mut tx = db.begin(tenant).await.unwrap();
    audit::list(&mut tx, page).await.unwrap()
}

pub fn user(tenant: Tenant) -> Actor {
    Actor::User(tenant.admin)
}
