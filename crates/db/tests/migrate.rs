//! Runs the migrations against the local Postgres. Needs `just up`.

use std::error::Error;

use patchfleet_db::{DbError, migrate};
use sqlx::{AssertSqlSafe, Connection, PgConnection};

/// What `migrate_twice_applies_once` saw in the scratch database.
#[derive(Debug, PartialEq)]
struct Observed {
    first_run: usize,
    second_run: usize,
    public_can_create: bool,
    public_can_use: bool,
}

async fn observe(url: &str) -> Result<Observed, Box<dyn Error>> {
    let first_run = migrate(url).await?;
    let second_run = migrate(url).await?;
    let mut connection = PgConnection::connect(url).await?;
    let (public_can_create, public_can_use) = sqlx::query_as(
        "SELECT has_schema_privilege('public', 'public', 'CREATE'),
                has_schema_privilege('public', 'public', 'USAGE')",
    )
    .fetch_one(&mut connection)
    .await?;
    connection.close().await?;
    Ok(Observed {
        first_run,
        second_run,
        public_can_create,
        public_can_use,
    })
}

#[tokio::test]
async fn migrate_twice_applies_once() -> Result<(), Box<dyn Error>> {
    let Ok(server_url) = std::env::var("DATABASE_URL") else {
        panic!("run 'just up' and use 'just test'");
    };
    let name = format!(
        "pf_test_{}",
        &uuid::Uuid::new_v4().simple().to_string()[..8]
    );
    let Some((server, _database)) = server_url.rsplit_once('/') else {
        panic!("DATABASE_URL names no database");
    };
    let scratch_url = format!("{server}/{name}");

    let mut admin = PgConnection::connect(&server_url).await?;
    sqlx::query(AssertSqlSafe(format!("CREATE DATABASE {name}")))
        .execute(&mut admin)
        .await?;

    // Nothing may return early between here and the drop.
    let observed = observe(&scratch_url).await;
    sqlx::query(AssertSqlSafe(format!("DROP DATABASE {name} WITH (FORCE)")))
        .execute(&mut admin)
        .await?;
    admin.close().await?;

    assert_eq!(
        observed?,
        Observed {
            first_run: 1,
            second_run: 0,
            public_can_create: false,
            public_can_use: false,
        }
    );
    Ok(())
}

#[tokio::test]
async fn a_rejected_password_is_reported_without_revealing_it() {
    let result = migrate("postgres://postgres:wrong-secret-pw@127.0.0.1:5432/patchfleet").await;
    let Err(error) = result else {
        panic!("a wrong password was accepted");
    };
    assert!(matches!(error, DbError::PasswordRejected), "{error:?}");
    let shown = format!("{error}");
    let debugged = format!("{error:?}");
    assert!(
        shown.contains("password in DATABASE_URL was rejected"),
        "{shown}"
    );
    assert!(!shown.contains("wrong-secret-pw"), "{shown}");
    assert!(!debugged.contains("wrong-secret-pw"), "{debugged}");
}

#[tokio::test]
async fn an_unparsable_url_is_reported_without_revealing_it() {
    // An unescaped `/` in the password makes the URL invalid.
    let result = migrate("postgres://postgres:secret/pw@127.0.0.1:5432/patchfleet").await;
    let Err(error) = result else {
        panic!("an invalid URL was accepted");
    };
    let both = format!("{error} {error:?}");
    assert!(!both.contains("secret"), "{both}");
}
