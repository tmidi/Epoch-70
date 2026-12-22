//! Migrations, tenant-scoped transactions and queries. Filled from Milestone 1.

use std::str::FromStr;

use sqlx::migrate::{Migrate, Migrator};
use sqlx::postgres::PgConnectOptions;
use sqlx::{Connection, PgConnection};

/// The files in `migrations/`, embedded at build time.
static MIGRATOR: Migrator = sqlx::migrate!();

/// The table in which `sqlx` records the applied migrations (its default name).
const MIGRATIONS_TABLE: &str = "_sqlx_migrations";

/// SQLSTATE `invalid_password`.
const INVALID_PASSWORD: &str = "28P01";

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
