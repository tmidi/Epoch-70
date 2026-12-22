//! Migrations, tenant-scoped transactions and queries. Filled from Milestone 1.

#[cfg(feature = "testing")]
pub mod testing;

use std::str::FromStr;

use sqlx::migrate::{Migrate, Migrator};
use sqlx::postgres::PgConnectOptions;
use sqlx::{AssertSqlSafe, ConnectOptions, Connection, PgConnection};

/// The files in `migrations/`, embedded at build time.
static MIGRATOR: Migrator = sqlx::migrate!();

/// The table in which `sqlx` records the applied migrations (its default name).
const MIGRATIONS_TABLE: &str = "_sqlx_migrations";

/// SQLSTATE `invalid_password`.
const INVALID_PASSWORD: &str = "28P01";

/// The advisory lock held while the role `patchfleet_app` is changed.
const APP_ROLE_LOCK: i64 = 0x7066_5f61_7070_0000;

/// Why a database operation failed.
///
/// No variant holds the database URL or the password, so an error is safe to log.
#[derive(Debug, thiserror::Error)]
pub enum DbError {
    // The parser's message is dropped: it may quote parts of the URL.
    #[error("DATABASE_URL is not a valid PostgreSQL URL")]
    InvalidUrl,
    #[error("the password in DATABASE_URL was rejected by the server")]
    PasswordRejected,
    #[error("cannot connect to the database: {0}")]
    Connect(String),
    #[error("migration failed: {0}")]
    Migration(String),
    #[error("the password of patchfleet_app must be 32 to 128 lower-case hexadecimal digits")]
    UnsuitablePassword,
    #[error("cannot set the password of patchfleet_app: {0}")]
    SetPassword(String),
}

/// Applies the migrations that the database does not have yet and returns how
/// many that were.
pub async fn migrate(database_url: &str) -> Result<usize, DbError> {
    let options = PgConnectOptions::from_str(database_url).map_err(|_| DbError::InvalidUrl)?;
    let mut connection = PgConnection::connect_with(&options)
        .await
        .map_err(connect_error)?;
    let applied = apply_pending(&mut connection)
        .await
        .map_err(|error| DbError::Migration(error.to_string()))?;
    // The migrations are committed; failing to say goodbye changes nothing.
    let _ = connection.close().await;
    Ok(applied)
}

/// Lets `patchfleet_app`, the role the services connect as, log in with
/// `password`: 32 to 128 lower-case hexadecimal digits. The owner's connection
/// must be allowed to change the role.
pub async fn set_app_role_password(owner_url: &str, password: &str) -> Result<(), DbError> {
    // `ALTER ROLE` takes no parameters, so the password becomes part of the
    // statement: nothing that could end the quoted string may pass.
    let is_hex = |byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f');
    if !(32..=128).contains(&password.len()) || !password.bytes().all(is_hex) {
        return Err(DbError::UnsuitablePassword);
    }
    let options = PgConnectOptions::from_str(owner_url)
        .map_err(|_| DbError::InvalidUrl)?
        // Or `sqlx` would log the statement, password included.
        .disable_statement_logging();
    let mut connection = PgConnection::connect_with(&options)
        .await
        .map_err(connect_error)?;
    alter_app_role(&mut connection, password)
        .await
        .map_err(|error| DbError::SetPassword(error.to_string()))?;
    // Committed; failing to say goodbye changes nothing.
    let _ = connection.close().await;
    Ok(())
}

async fn alter_app_role(connection: &mut PgConnection, password: &str) -> Result<(), sqlx::Error> {
    let mut tx = connection.begin().await?;
    // Two changes of one role at the same time fail with "tuple concurrently
    // updated".
    sqlx::query("SELECT pg_advisory_xact_lock($1)")
        .bind(APP_ROLE_LOCK)
        .execute(&mut *tx)
        .await?;
    // On its own and first: a missing role or right shows here, before the server
    // sees the password. It writes failed statements to its log.
    sqlx::query("ALTER ROLE patchfleet_app LOGIN")
        .execute(&mut *tx)
        .await?;
    sqlx::query(AssertSqlSafe(format!(
        "ALTER ROLE patchfleet_app PASSWORD '{password}'"
    )))
    .execute(&mut *tx)
    .await?;
    tx.commit().await
}

async fn apply_pending(
    connection: &mut PgConnection,
) -> Result<usize, sqlx::migrate::MigrateError> {
    // The migrator's own lock, held across both counts so that a concurrent run
    // cannot change them. It is re-entrant, and closing the connection frees it.
    connection.lock().await?;
    connection.ensure_migrations_table(MIGRATIONS_TABLE).await?;
    let before = connection
        .list_applied_migrations(MIGRATIONS_TABLE)
        .await?
        .len();
    MIGRATOR.run(&mut *connection).await?;
    let after = connection
        .list_applied_migrations(MIGRATIONS_TABLE)
        .await?
        .len();
    Ok(after - before)
}

fn connect_error(error: sqlx::Error) -> DbError {
    match &error {
        sqlx::Error::Database(server) if server.code().as_deref() == Some(INVALID_PASSWORD) => {
            DbError::PasswordRejected
        }
        _ => DbError::Connect(error.to_string()),
    }
}
