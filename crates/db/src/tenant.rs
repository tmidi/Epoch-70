//! The connection of a service, transactions within one tenant, and what the
//! modules for tenant tables share.

use sqlx::postgres::PgPoolOptions;
use sqlx::{Connection, PgConnection, PgPool, Postgres, Transaction};
use uuid::Uuid;

use crate::{APP_URL, DbError, TenantId, connect_error, parse_url, query_error};

/// What a service holds. The pool stays inside this crate.
#[derive(Clone)]
pub struct Db {
    pub(crate) pool: PgPool,
}

impl Db {
    /// Connects as `patchfleet_app`. A role that row-level security would not hold
    /// back is refused.
    pub async fn connect(app_database_url: &str) -> Result<Db, DbError> {
        let options = parse_url(app_database_url, APP_URL)?;
        // A connection of its own: the pool would retry a refused one for seconds
        // and then report only that it timed out.
        let mut connection = PgConnection::connect_with(&options)
            .await
            .map_err(|error| connect_error(error, APP_URL))?;
        // Both roles: a session can always go back to the one it logged in with.
        // A member of the owner can do what the owner can.
        let privileged: bool = sqlx::query_scalar(
            "SELECT EXISTS (
               SELECT FROM pg_roles r
               WHERE r.rolname IN (session_user, current_user)
                 AND (r.rolsuper OR r.rolbypassrls OR EXISTS (
                   SELECT FROM pg_class c
                   WHERE c.relnamespace = 'public'::regnamespace AND c.relkind IN ('r', 'p')
                     AND pg_has_role(r.oid, c.relowner, 'MEMBER'))))",
        )
        .fetch_one(&mut connection)
        .await
        .map_err(query_error)?;
        // Failing to say goodbye changes nothing.
        let _ = connection.close().await;
        if privileged {
            return Err(DbError::PrivilegedRole);
        }
        Ok(Db {
            pool: PgPoolOptions::new().connect_lazy_with(options),
        })
    }

    /// Opens a transaction that sees and changes the rows of `tenant` only.
    pub async fn begin(&self, tenant: TenantId) -> Result<TenantTx, DbError> {
        let mut tx = self.pool.begin().await.map_err(query_error)?;
        set_tenant(&mut tx, tenant).await?;
        Ok(TenantTx { tx, tenant })
    }
}

/// A transaction within one tenant. Dropped without [`commit`](Self::commit), it
/// is rolled back.
pub struct TenantTx {
    tx: Transaction<'static, Postgres>,
    pub(crate) tenant: TenantId,
}

impl TenantTx {
    /// Fails, and changes nothing, when any statement of the transaction failed:
    /// also when the caller ignored that error.
    pub async fn commit(mut self) -> Result<(), DbError> {
        // The server answers the COMMIT of a failed transaction with a rollback and
        // no error. Any other statement fails there (`in_failed_sql_transaction`).
        sqlx::query("SELECT 1")
            .execute(self.connection())
            .await
            .map_err(query_error)?;
        self.tx.commit().await.map_err(query_error)
    }

    pub(crate) fn connection(&mut self) -> &mut PgConnection {
        &mut self.tx
    }
}

/// Sets the tenant until the end of the transaction that `connection` is in.
pub(crate) async fn set_tenant(
    connection: &mut PgConnection,
    tenant: TenantId,
) -> Result<(), DbError> {
    sqlx::query("SELECT set_config('app.tenant_id', $1, true)")
        .bind(tenant.to_string())
        .execute(connection)
        .await
        .map_err(query_error)?;
    Ok(())
}

/// Which part of a list to return: up to `limit` rows, older than `after`.
#[derive(Clone, Copy, Debug)]
pub struct Page {
    pub limit: u32,
    /// The `next` of the page before; `None` for the first page.
    pub after: Option<Uuid>,
}

impl Page {
    /// Rows with a smaller ID belong to the page. IDs are UUIDv7: smaller is older.
    pub(crate) fn before(&self) -> Uuid {
        self.after.unwrap_or(Uuid::max())
    }

    /// One row more than asked for shows whether another page follows.
    pub(crate) fn fetch(&self) -> i64 {
        i64::from(self.limit) + 1
    }
}

/// One page of a list, newest first.
#[derive(Clone, Debug)]
pub struct Paged<T> {
    pub items: Vec<T>,
    /// Where the next page starts; `None` on the last one.
    pub next: Option<Uuid>,
}

impl<T> Paged<T> {
    /// From up to [`Page::fetch`] rows.
    pub(crate) fn new(mut items: Vec<T>, page: Page, id: impl Fn(&T) -> Uuid) -> Self {
        let limit = usize::try_from(page.limit).unwrap_or(usize::MAX);
        let more = items.len() > limit;
        items.truncate(limit);
        let next = items.last().filter(|_| more).map(id);
        Paged { items, next }
    }
}

/// Everything of a suspended tenant is shut out: logins, sessions, enrollment and
/// hosts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TenantStatus {
    Active,
    Suspended,
}

impl TenantStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            TenantStatus::Active => "active",
            TenantStatus::Suspended => "suspended",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RevokeOutcome {
    Revoked,
    AlreadyRevoked,
    /// Also for a row of another tenant.
    NotFound,
}
