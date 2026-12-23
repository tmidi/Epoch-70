//! Runs the migrations against the local Postgres. Needs `just up`.

use std::error::Error;
use std::str::FromStr;

use patchfleet_db::{DbError, migrate, set_app_role_password};
use sqlx::postgres::PgConnectOptions;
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
    // Not `pf_test_`: a parallel test run drops idle databases of that name.
    let name = format!(
        "pf_migrate_{}",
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
            first_run: 4,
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
    assert!(
        matches!(error, DbError::PasswordRejected("DATABASE_URL")),
        "{error:?}"
    );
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

/// A variable that `just test-db` takes from `dev/local.env`.
fn variable(name: &str) -> String {
    let Ok(value) = std::env::var(name) else {
        panic!("{name} is not set: run 'just up' and use 'just test'");
    };
    value
}

/// `just up` has given the role its password.
#[tokio::test]
async fn the_app_role_logs_in_with_the_configured_password() -> Result<(), Box<dyn Error>> {
    let mut connection = PgConnection::connect(&variable("APP_DATABASE_URL")).await?;
    let role: String = sqlx::query_scalar("SELECT session_user::text")
        .fetch_one(&mut connection)
        .await?;
    assert_eq!(role, "patchfleet_app");

    let wrong = PgConnectOptions::from_str(&variable("APP_DATABASE_URL"))?.password("wrong");
    let Err(sqlx::Error::Database(error)) = PgConnection::connect_with(&wrong).await else {
        panic!("a wrong password was accepted");
    };
    assert_eq!(error.code().as_deref(), Some("28P01"));
    Ok(())
}

/// Two `just up` at the same moment must not fail on each other's change.
#[tokio::test]
async fn the_app_role_password_can_be_set_at_the_same_time() -> Result<(), Box<dyn Error>> {
    let owner_url = variable("DATABASE_URL");
    // The configured one: the role is shared with everything else on the server.
    let password = variable("APP_DATABASE_PASSWORD");
    let set = || set_app_role_password(&owner_url, &password);
    let (a, b, c, d) = tokio::join!(set(), set(), set(), set());
    a.and(b).and(c).and(d)?;
    PgConnection::connect(&variable("APP_DATABASE_URL")).await?;
    Ok(())
}

/// `patchfleet_app` may not change its own `LOGIN`, so the call fails at the first
/// statement, before the server sees the password.
#[tokio::test]
async fn a_refused_password_change_is_reported_without_revealing_it() {
    let password = "0123456789abcdef".repeat(4);
    let result = set_app_role_password(&variable("APP_DATABASE_URL"), &password).await;
    let Err(error) = result else {
        panic!("patchfleet_app changed its own role");
    };
    assert!(matches!(error, DbError::SetPassword(_)), "{error:?}");
    let both = format!("{error} {error:?}");
    assert!(!both.contains(&password), "{both}");
}

/// Here the statement with the password itself fails: the server is told to hash
/// the password for far longer than a statement may run.
#[tokio::test]
async fn a_password_statement_that_fails_does_not_reveal_the_password() -> Result<(), Box<dyn Error>>
{
    let owner_url = variable("DATABASE_URL");
    let separator = if owner_url.contains('?') { '&' } else { '?' };
    let slow_url = format!(
        "{owner_url}{separator}options[scram_iterations]=2147483647&options[statement_timeout]=2s"
    );
    let password = uuid::Uuid::new_v4().simple().to_string();
    let change = tokio::spawn({
        let password = password.clone();
        async move { set_app_role_password(&slow_url, &password).await }
    });

    // Proof that it got as far as that statement.
    let mut observer = PgConnection::connect(&owner_url).await?;
    let mut seen = false;
    while !change.is_finished() {
        seen |= sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS (SELECT FROM pg_stat_activity
             WHERE state = 'active' AND query LIKE 'ALTER ROLE%PASSWORD%' || $1 || '%')",
        )
        .bind(&password)
        .fetch_one(&mut observer)
        .await?;
        tokio::task::yield_now().await;
    }
    let Err(error) = change.await? else {
        panic!("the password was changed");
    };
    assert!(
        seen,
        "the statement with the password was never seen: {error}"
    );
    assert!(matches!(error, DbError::SetPassword(_)), "{error:?}");
    let both = format!("{error} {error:?}");
    assert!(!both.contains(&password), "{both}");
    // Rolled back: the configured password still works.
    PgConnection::connect(&variable("APP_DATABASE_URL")).await?;
    Ok(())
}

#[tokio::test]
async fn an_unsuitable_app_role_password_is_refused_without_revealing_it() {
    // Refused before any connection: nothing listens on this port.
    let nowhere = "postgres://postgres@127.0.0.1:1/patchfleet";
    let long = "a".repeat(129);
    for password in [
        "",
        "abcdef0123456789abcdef012345678",
        "ABCDEF0123456789ABCDEF0123456789",
        "abcdef0123456789abcdef0123456789' SUPERUSER --",
        "abcdef0123456789abcdef0123456789\n",
        &long,
    ] {
        let Err(error) = set_app_role_password(nowhere, password).await else {
            panic!("accepted {password:?}");
        };
        assert!(matches!(error, DbError::UnsuitablePassword), "{error:?}");
        let both = format!("{error} {error:?}");
        assert!(password.is_empty() || !both.contains(password), "{both}");
    }
}
