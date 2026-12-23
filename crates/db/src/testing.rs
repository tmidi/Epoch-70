//! A migrated throw-away database for tests. Needs `just up`.
//!
//! Hands out URLs only: a test opens its own connections.

use std::error::Error;
use std::str::FromStr;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use sqlx::postgres::PgConnectOptions;
use sqlx::{AssertSqlSafe, ConnectOptions, Connection, PgConnection};

use crate::TenantId;
use crate::tenant::set_tenant;

/// Held while leftovers are dropped and a new database gets its first connection,
/// so that no other test process takes the new one for a leftover.
const CREATION_LOCK: i64 = 0x7066_5f74_6573_7400;

/// One database, shared by every test of a test process. Tests keep apart by
/// creating their own tenants.
pub struct TestDatabase {
    owner_url: String,
    app_url: String,
}

impl TestDatabase {
    /// The database of this process, created and migrated on the first call.
    /// A later test run drops it.
    ///
    /// # Panics
    ///
    /// When `DATABASE_URL` or `APP_DATABASE_URL` is missing or does not work.
    pub fn shared() -> &'static TestDatabase {
        static SHARED: OnceLock<TestDatabase> = OnceLock::new();
        SHARED.get_or_init(|| {
            // On a thread of its own: the caller may be inside an async runtime,
            // which cannot wait for another one.
            let created = std::thread::spawn(|| {
                tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .map_err(|error| error.to_string())?
                    .block_on(create())
                    .map_err(|error| error.to_string())
            })
            .join();
            match created {
                Ok(Ok(database)) => database,
                Ok(Err(error)) => panic!("cannot create a test database: {error}"),
                Err(_) => panic!("cannot create a test database"),
            }
        })
    }

    /// Connects as the owner of the tables: to set rows up.
    pub fn owner_url(&self) -> &str {
        &self.owner_url
    }

    /// Connects as `patchfleet_app`, as the services do.
    pub fn app_url(&self) -> &str {
        &self.app_url
    }

    /// The columns, as `table.column` in alphabetical order, of which a value holds
    /// `text`. Bytes are compared in lower-case hexadecimal. For tests that a
    /// secret is stored nowhere, or only as a hash.
    ///
    /// # Panics
    ///
    /// When the database cannot be read, or a policy hides rows from the owner.
    pub async fn columns_containing(&self, text: &str) -> Vec<String> {
        match columns_containing(&self.owner_url, text).await {
            Ok(columns) => columns,
            Err(error) => panic!("cannot search the test database: {error}"),
        }
    }

    /// Runs one statement as `patchfleet_app` with `tenant` set, and `$1` its ID: what
    /// the role can do past the functions of this crate.
    ///
    /// # Panics
    ///
    /// When the statement fails.
    pub async fn run_as_app(&self, tenant: TenantId, statement: &str) {
        if let Err(error) = run_as_app(&self.app_url, tenant, statement).await {
            panic!("cannot run the statement as patchfleet_app: {error}");
        }
    }

    /// Returns once a statement in this database waits for another transaction. For
    /// a test that must act while a request is half done: nothing else in the test
    /// process may wait for one.
    ///
    /// # Panics
    ///
    /// When that does not happen within 10 seconds.
    pub async fn wait_until_blocked(&self) {
        match blocked(&self.owner_url).await {
            Ok(true) => {}
            Ok(false) => panic!("no statement waited for another transaction"),
            Err(error) => panic!("cannot watch the test database: {error}"),
        }
    }
}

async fn run_as_app(
    app_url: &str,
    tenant: TenantId,
    statement: &str,
) -> Result<(), Box<dyn Error>> {
    let mut app = PgConnection::connect(app_url).await?;
    let mut tx = app.begin().await?;
    set_tenant(&mut tx, tenant).await?;
    sqlx::query(AssertSqlSafe(statement.to_owned()))
        .bind(tenant.0)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(app.close().await?)
}

async fn blocked(owner_url: &str) -> Result<bool, sqlx::Error> {
    let mut owner = PgConnection::connect(owner_url).await?;
    let started = Instant::now();
    let mut found = false;
    while !found && started.elapsed() < Duration::from_secs(10) {
        found = sqlx::query_scalar(
            "SELECT EXISTS (SELECT FROM pg_stat_activity
             WHERE datname = current_database() AND wait_event_type = 'Lock')",
        )
        .fetch_one(&mut owner)
        .await?;
    }
    owner.close().await?;
    Ok(found)
}

async fn columns_containing(owner_url: &str, text: &str) -> Result<Vec<String>, sqlx::Error> {
    let mut owner = PgConnection::connect(owner_url).await?;
    // Fail where a policy would leave rows out: the search must see all of them.
    sqlx::query("SET row_security = off")
        .execute(&mut owner)
        .await?;
    let columns: Vec<(String, String)> = sqlx::query_as(
        "SELECT c.relname::text, a.attname::text
         FROM pg_class c JOIN pg_attribute a ON a.attrelid = c.oid
         WHERE c.relnamespace = 'public'::regnamespace AND c.relkind IN ('r', 'p')
           AND a.attnum > 0 AND NOT a.attisdropped
         ORDER BY c.relname::text COLLATE \"C\", a.attname::text COLLATE \"C\"",
    )
    .fetch_all(&mut owner)
    .await?;
    let mut found = Vec::new();
    for (table, column) in columns {
        let query = format!(
            "SELECT EXISTS (SELECT FROM public.\"{table}\" \
             WHERE strpos(\"{column}\"::text, $1) > 0)"
        );
        let holds: bool = sqlx::query_scalar(AssertSqlSafe(query))
            .bind(text)
            .fetch_one(&mut owner)
            .await?;
        if holds {
            found.push(format!("{table}.{column}"));
        }
    }
    owner.close().await?;
    Ok(found)
}

async fn create() -> Result<TestDatabase, Box<dyn Error>> {
    let owner = options("DATABASE_URL")?;
    let app = options("APP_DATABASE_URL")?;

    let mut admin = PgConnection::connect_with(&owner).await?;
    sqlx::query("SELECT pg_advisory_lock($1)")
        .bind(CREATION_LOCK)
        .execute(&mut admin)
        .await?;
    drop_leftovers(&mut admin).await?;
    let name: String = sqlx::query_scalar(
        "SELECT 'pf_test_' || $1 || '_' || left(replace(gen_random_uuid()::text, '-', ''), 8)",
    )
    .bind(std::process::id().to_string())
    .fetch_one(&mut admin)
    .await?;
    sqlx::query(AssertSqlSafe(format!("CREATE DATABASE {name}")))
        .execute(&mut admin)
        .await?;

    let owner = owner.database(&name);
    // Never closed: it marks the database as in use until this process ends.
    std::mem::forget(PgConnection::connect_with(&owner).await?);
    // Closing the connection frees the lock.
    admin.close().await?;

    let owner_url = owner.to_url_lossy().to_string();
    crate::migrate(&owner_url).await?;
    Ok(TestDatabase {
        owner_url,
        app_url: app.database(&name).to_url_lossy().to_string(),
    })
}

/// Drops the databases of test processes that have ended.
async fn drop_leftovers(admin: &mut PgConnection) -> Result<(), sqlx::Error> {
    let leftovers: Vec<String> = sqlx::query_scalar(
        r"SELECT datname::text FROM pg_database
          WHERE datname ~ '^pf_test_[0-9a-f_]+$'
            AND NOT EXISTS (SELECT FROM pg_stat_activity a WHERE a.datid = pg_database.oid)",
    )
    .fetch_all(&mut *admin)
    .await?;
    for name in leftovers {
        // Fails when the database got a connection or was dropped since. Then it
        // is not a leftover.
        let _ = sqlx::query(AssertSqlSafe(format!("DROP DATABASE IF EXISTS {name}")))
            .execute(&mut *admin)
            .await;
    }
    Ok(())
}

fn options(variable: &str) -> Result<PgConnectOptions, String> {
    let url = std::env::var(variable)
        .map_err(|_| format!("{variable} is not set: run `just up` and use `just test`"))?;
    // The parser's message may quote parts of the URL.
    PgConnectOptions::from_str(&url).map_err(|_| format!("{variable} is not a PostgreSQL URL"))
}
