//! Login, sessions, the login throttle and the functions behind them. Needs
//! `just up`.

// `allow-unwrap-in-tests` does not reach the helper functions of this file.
#![allow(clippy::unwrap_used)]

mod support;

use std::str::FromStr;
use std::sync::Arc;
use std::time::Duration;

use patchfleet_db::testing::TestDatabase;
use patchfleet_db::{Actor, Db, DbError, Role, SessionId, ThrottleOutcome, sessions};
use sqlx::postgres::PgConnectOptions;
use sqlx::{AssertSqlSafe, ConnectOptions};
use support::{
    REFUSED, app, as_owner, db, in_an_hour, new_tenant, new_user, owner, provisioner, random_hash,
    refusal, suspend, user,
};
use time::OffsetDateTime;
use tokio::sync::Barrier;
use uuid::Uuid;

const WINDOW: Duration = Duration::from_secs(15 * 60);

async fn new_session(
    db: &Db,
    tenant: support::Tenant,
    expires_at: OffsetDateTime,
) -> ([u8; 32], SessionId) {
    let hash = random_hash();
    let mut tx = db.begin(tenant.id).await.unwrap();
    let id = sessions::create(&mut tx, tenant.admin, &hash, expires_at)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    (hash, id)
}

#[tokio::test]
async fn connecting_as_the_owner_is_refused() {
    let result = Db::connect(TestDatabase::shared().owner_url()).await;
    assert!(matches!(result, Err(DbError::PrivilegedRole)));
}

/// Creates a login role with `attributes`, runs `setup`, calls `Db::connect` as
/// that role, and removes everything again. In the statements `{role}` stands for
/// the role: roles belong to the whole server, so its name is random.
async fn connect_as_new_role(
    attributes: &str,
    setup: &[&str],
    teardown: &[&str],
) -> Result<(), DbError> {
    let role = format!("pf_test_{}", Uuid::new_v4().simple());
    let password = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    let url = PgConnectOptions::from_str(TestDatabase::shared().app_url())
        .unwrap()
        .username(&role)
        .password(&password)
        .to_url_lossy()
        .to_string();
    let mut owner = owner().await;
    let statement = |text: &str| AssertSqlSafe(text.replace("{role}", &role));

    // Nothing may panic or return between here and the drop.
    let connected: Result<_, sqlx::Error> = async {
        let create = format!("CREATE ROLE {{role}} LOGIN {attributes} PASSWORD '{password}'");
        sqlx::query(statement(&create)).execute(&mut owner).await?;
        for text in setup {
            sqlx::query(statement(text)).execute(&mut owner).await?;
        }
        Ok(Db::connect(&url).await.map(drop))
    }
    .await;
    let mut removed = Vec::new();
    for text in teardown.iter().chain(&["DROP ROLE IF EXISTS {role}"]) {
        removed.push(sqlx::query(statement(text)).execute(&mut owner).await);
    }

    for result in removed {
        result.unwrap();
    }
    connected.unwrap()
}

#[tokio::test]
async fn connecting_as_a_role_without_privileges_works() {
    connect_as_new_role("", &[], &[]).await.unwrap();
}

#[tokio::test]
async fn connecting_as_a_role_that_bypasses_rls_is_refused() {
    let result = connect_as_new_role("BYPASSRLS", &[], &[]).await;
    assert!(matches!(result, Err(DbError::PrivilegedRole)), "{result:?}");
}

#[tokio::test]
async fn connecting_as_the_owner_of_a_table_is_refused() {
    let result = connect_as_new_role(
        "",
        &[
            "CREATE TABLE public.{role} ()",
            "ALTER TABLE public.{role} OWNER TO {role}",
        ],
        &["DROP TABLE IF EXISTS public.{role}"],
    )
    .await;
    assert!(matches!(result, Err(DbError::PrivilegedRole)), "{result:?}");
}

/// The local owner is a superuser, but its members are not.
#[tokio::test]
async fn connecting_as_a_member_of_the_owner_is_refused() {
    let table_owner: String = sqlx::query_scalar("SELECT quote_ident(current_user)")
        .fetch_one(&mut owner().await)
        .await
        .unwrap();
    let grant = format!("GRANT {table_owner} TO {{role}}");
    let result = connect_as_new_role("", &[&grant], &[]).await;
    assert!(matches!(result, Err(DbError::PrivilegedRole)), "{result:?}");
}

/// PostgreSQL answers the COMMIT of a failed transaction with a rollback, not with
/// an error.
#[tokio::test]
async fn committing_after_a_failed_statement_is_an_error() {
    let (tenant, other) = (new_tenant().await, new_tenant().await);
    let db = db().await;
    let hash = random_hash();
    let mut tx = db.begin(tenant.id).await.unwrap();
    sessions::create(&mut tx, tenant.admin, &hash, in_an_hour())
        .await
        .unwrap();
    let failed = sessions::create(&mut tx, other.admin, &random_hash(), in_an_hour()).await;
    assert!(failed.is_err());
    let committed = tx.commit().await;
    assert!(db.session_lookup(&hash).await.unwrap().is_none());
    assert!(matches!(committed, Err(DbError::Query(_))), "{committed:?}");
    // The connection goes back to the pool in order.
    new_session(&db, tenant, in_an_hour()).await;
}

#[tokio::test]
async fn login_lookup_finds_a_user_whatever_the_case_of_the_address() {
    let tenant = new_tenant().await;
    let mut provisioner = provisioner().await;
    let name = Uuid::new_v4();
    let id = provisioner
        .create_user(tenant.id, &format!("Ann.{name}@Test.Example"), "the hash")
        .await
        .unwrap();
    provisioner
        .add_membership(tenant.id, id, Role::Operator)
        .await
        .unwrap();

    let lower = format!("ann.{name}@test.example");
    for email in [lower.clone(), lower.to_uppercase()] {
        let found = db().await.login_lookup(&email).await.unwrap().unwrap();
        assert_eq!(found.user_id, id);
        assert_eq!(found.password_hash, "the hash");
        assert_eq!(
            found.memberships,
            [(tenant.id, "test tenant".to_owned(), Role::Operator)]
        );
        assert!(!format!("{found:?}").contains("the hash"), "{found:?}");
        let by_owner = provisioner.find_user_by_email(&email).await.unwrap();
        assert_eq!(by_owner, Some(id));
    }
}

#[tokio::test]
async fn login_lookup_of_an_unknown_address_is_none() {
    let found = db().await.login_lookup("nobody@test.example").await;
    assert!(found.unwrap().is_none());
}

#[tokio::test]
async fn login_lookup_skips_suspended_tenants() {
    let (active, suspended) = (new_tenant().await, new_tenant().await);
    let mut provisioner = provisioner().await;
    let email = format!("{}@test.example", Uuid::new_v4());
    let id = provisioner
        .create_user(active.id, &email, "not a hash")
        .await
        .unwrap();
    for tenant in [active, suspended] {
        provisioner
            .add_membership(tenant.id, id, Role::Viewer)
            .await
            .unwrap();
    }
    suspend(suspended.id).await;
    let tenants_of = |found: Option<patchfleet_db::LoginUser>| -> Vec<_> {
        let memberships = found.unwrap().memberships;
        memberships.into_iter().map(|(id, ..)| id).collect()
    };
    let db = db().await;
    let found = db.login_lookup(&email).await.unwrap();
    assert_eq!(tenants_of(found), [active.id]);

    // The user is still found, so that the password can be checked as usual.
    suspend(active.id).await;
    let found = db.login_lookup(&email).await.unwrap();
    assert_eq!(tenants_of(found), []);
}

#[tokio::test]
async fn the_app_role_cannot_read_users_directly() {
    for table in ["users", "login_throttle"] {
        let query = AssertSqlSafe(format!("SELECT count(*) FROM {table}"));
        let result = sqlx::query(query).execute(&mut app().await).await;
        assert_eq!(refusal(result, table).0, REFUSED);
    }
}

#[tokio::test]
async fn session_lookup_ignores_expired_sessions() {
    let tenant = new_tenant().await;
    let db = db().await;
    let expires_at = in_an_hour();
    let (open, id) = new_session(&db, tenant, expires_at).await;
    let past = OffsetDateTime::now_utc() - Duration::from_secs(1);
    let (expired, _) = new_session(&db, tenant, past).await;

    let found = db.session_lookup(&open).await.unwrap().unwrap();
    assert_eq!(found.session_id, id);
    assert_eq!(found.tenant_id, tenant.id);
    assert_eq!(found.user_id, tenant.admin);
    assert_eq!(found.role, Role::Admin);
    // PostgreSQL keeps microseconds.
    assert!((found.expires_at - expires_at).abs() < Duration::from_millis(1));
    assert!(db.session_lookup(&expired).await.unwrap().is_none());
    assert!(db.session_lookup(&random_hash()).await.unwrap().is_none());
}

#[tokio::test]
async fn session_lookup_follows_a_role_change() {
    let tenant = new_tenant().await;
    let db = db().await;
    let (hash, _) = new_session(&db, tenant, in_an_hour()).await;
    as_owner(
        tenant.id,
        "UPDATE memberships SET role = 'viewer' WHERE tenant_id = $1",
    )
    .await;
    let found = db.session_lookup(&hash).await.unwrap().unwrap();
    assert_eq!(found.role, Role::Viewer);

    as_owner(tenant.id, "DELETE FROM memberships WHERE tenant_id = $1").await;
    assert!(db.session_lookup(&hash).await.unwrap().is_none());
}

#[tokio::test]
async fn session_lookup_ignores_suspended_tenants() {
    let tenant = new_tenant().await;
    let db = db().await;
    let (hash, _) = new_session(&db, tenant, in_an_hour()).await;
    assert!(db.session_lookup(&hash).await.unwrap().is_some());
    suspend(tenant.id).await;
    assert!(db.session_lookup(&hash).await.unwrap().is_none());
}

#[tokio::test]
async fn a_deleted_session_is_gone() {
    let (tenant, other) = (new_tenant().await, new_tenant().await);
    let db = db().await;
    let (hash, id) = new_session(&db, tenant, in_an_hour()).await;

    let mut tx = db.begin(other.id).await.unwrap();
    sessions::delete(&mut tx, id, user(other)).await.unwrap();
    tx.commit().await.unwrap();
    assert!(
        db.session_lookup(&hash).await.unwrap().is_some(),
        "another tenant deleted the session"
    );

    let mut tx = db.begin(tenant.id).await.unwrap();
    sessions::delete(&mut tx, id, user(tenant)).await.unwrap();
    tx.commit().await.unwrap();
    assert!(db.session_lookup(&hash).await.unwrap().is_none());
}

#[tokio::test]
async fn only_members_get_a_session() {
    let (tenant, other) = (new_tenant().await, new_tenant().await);
    let mut tx = db().await.begin(tenant.id).await.unwrap();
    let result = sessions::create(&mut tx, other.admin, &random_hash(), in_an_hour()).await;
    assert!(matches!(result, Err(DbError::Query(_))), "{result:?}");
}

#[tokio::test]
async fn a_provisioned_tenant_and_its_key_are_found_again() {
    let mut provisioner = provisioner().await;
    let name = Uuid::new_v4().to_string();
    assert_eq!(provisioner.find_tenant_by_name(&name).await.unwrap(), None);
    let tenant = provisioner.create_tenant(&name).await.unwrap();
    assert_eq!(
        provisioner.find_tenant_by_name(&name).await.unwrap(),
        Some(tenant)
    );

    let key = provisioner.active_signing_key(tenant).await.unwrap();
    assert!(key.is_none());
    let id = provisioner
        .add_signing_key(tenant, b"a key", Some("a reference"))
        .await
        .unwrap();
    let key = provisioner.active_signing_key(tenant).await.unwrap();
    let key = key.unwrap();
    assert_eq!((key.id, key.public_key.as_slice()), (id, &b"a key"[..]));
    let second = provisioner.add_signing_key(tenant, b"more", None).await;
    assert!(matches!(second, Err(DbError::Query(_))), "{second:?}");

    assert!(new_user(&mut provisioner, tenant, Role::Viewer).await.0 != tenant.0);
}

/// The test database's owner is a superuser, which no policy holds back: only the
/// query's own condition keeps other tenants' memberships out.
#[tokio::test]
async fn a_membership_role_is_that_of_the_tenant_asked_for() {
    let (tenant, other) = (new_tenant().await, new_tenant().await);
    let mut provisioner = provisioner().await;

    let own = provisioner.membership_role(tenant.id, tenant.admin).await;
    assert_eq!(own.unwrap(), Some(Role::Admin));
    let elsewhere = provisioner.membership_role(tenant.id, other.admin).await;
    assert_eq!(elsewhere.unwrap(), None);
}

// The login throttle.

fn new_key() -> String {
    Uuid::new_v4().to_string()
}

async fn attempt(db: &Db, key: &str, limit: u32) -> ThrottleOutcome {
    db.throttle_attempt(&[key.to_owned()], &[limit], WINDOW)
        .await
        .unwrap()
}

async fn failures(key: &str) -> Option<i32> {
    sqlx::query_scalar("SELECT failures FROM login_throttle WHERE key = $1")
        .bind(key)
        .fetch_optional(&mut owner().await)
        .await
        .unwrap()
}

/// Moves the start of a key's window into the past.
async fn age(key: &str, by: Duration) {
    sqlx::query(
        "UPDATE login_throttle SET window_start = window_start - make_interval(secs => $2)
         WHERE key = $1",
    )
    .bind(key)
    .bind(by.as_secs_f64())
    .execute(&mut owner().await)
    .await
    .unwrap();
}

fn time_left(outcome: ThrottleOutcome) -> Duration {
    match outcome {
        ThrottleOutcome::Blocked { retry_after } => retry_after,
        ThrottleOutcome::Allowed => panic!("allowed"),
    }
}

#[tokio::test]
async fn the_sixth_attempt_in_the_window_is_blocked() {
    let db = db().await;
    let key = new_key();
    for number in 1..=5 {
        let outcome = attempt(&db, &key, 5).await;
        assert_eq!(outcome, ThrottleOutcome::Allowed, "attempt {number}");
    }
    time_left(attempt(&db, &key, 5).await);
    assert_eq!(attempt(&db, &new_key(), 5).await, ThrottleOutcome::Allowed);
}

#[tokio::test]
async fn a_blocked_attempt_reports_the_time_left() {
    let db = db().await;
    let (soon, late) = (new_key(), new_key());
    for key in [&soon, &late] {
        attempt(&db, key, 1).await;
    }
    age(&soon, Duration::from_secs(800)).await;
    age(&late, Duration::from_secs(300)).await;

    let close_to = |left: Duration, expected: u64| {
        let expected = Duration::from_secs(expected);
        assert!(left <= expected, "{left:?} is more than {expected:?}");
        assert!(left + Duration::from_secs(60) > expected, "{left:?}");
    };
    close_to(time_left(attempt(&db, &soon, 1).await), 100);
    // The longest of both, in either order.
    for keys in [[soon.clone(), late.clone()], [late, soon]] {
        let outcome = db.throttle_attempt(&keys, &[1, 1], WINDOW).await.unwrap();
        close_to(time_left(outcome), 600);
    }
}

#[tokio::test]
async fn a_new_window_allows_again() {
    let db = db().await;
    let key = new_key();
    for _ in 0..2 {
        attempt(&db, &key, 2).await;
    }
    time_left(attempt(&db, &key, 2).await);
    age(&key, WINDOW).await;
    // The new window has the full limit again, and no more.
    assert_eq!(attempt(&db, &key, 2).await, ThrottleOutcome::Allowed);
    assert_eq!(failures(&key).await, Some(1));
    assert_eq!(attempt(&db, &key, 2).await, ThrottleOutcome::Allowed);
    time_left(attempt(&db, &key, 2).await);
}

#[tokio::test]
async fn forgiving_clears_one_key_and_uncounts_another() {
    let db = db().await;
    let (email, address, other) = (new_key(), new_key(), new_key());
    for key in [&email, &address, &other] {
        for _ in 0..3 {
            attempt(&db, key, 5).await;
        }
    }
    let forgive = async || {
        db.throttle_forgive(std::slice::from_ref(&email), std::slice::from_ref(&address))
            .await
            .unwrap();
    };
    forgive().await;
    assert_eq!(failures(&email).await, None);
    assert_eq!(failures(&address).await, Some(2));
    assert_eq!(failures(&other).await, Some(3));
    for _ in 0..3 {
        forgive().await;
    }
    assert_eq!(failures(&address).await, Some(0), "never below zero");
}

#[tokio::test(flavor = "multi_thread")]
async fn twenty_simultaneous_attempts_with_a_limit_of_five_allow_exactly_five() {
    let dbs = support::dbs(20).await;
    for round in 0..10 {
        let key = new_key();
        let barrier = Arc::new(Barrier::new(dbs.len()));
        let attempts: Vec<_> = dbs
            .iter()
            .map(|db| {
                let (db, key, barrier) = (db.clone(), key.clone(), barrier.clone());
                tokio::spawn(async move {
                    barrier.wait().await;
                    attempt(&db, &key, 5).await
                })
            })
            .collect();
        let mut allowed = 0;
        for attempt in attempts {
            allowed += usize::from(attempt.await.unwrap() == ThrottleOutcome::Allowed);
        }
        assert_eq!(allowed, 5, "round {round}");
        assert_eq!(failures(&key).await, Some(5), "round {round}");
    }
}

#[tokio::test]
async fn one_blocked_key_blocks_the_attempt_and_counts_nothing() {
    let db = db().await;
    let (full, counted, unseen, expired) = (new_key(), new_key(), new_key(), new_key());
    for key in [&full, &counted, &expired] {
        attempt(&db, key, 5).await;
    }
    age(&expired, WINDOW * 2).await;
    let keys = [
        counted.clone(),
        full.clone(),
        unseen.clone(),
        expired.clone(),
    ];
    let outcome = db.throttle_attempt(&keys, &[5, 1, 5, 5], WINDOW).await;
    time_left(outcome.unwrap());
    assert_eq!(failures(&full).await, Some(1));
    assert_eq!(failures(&counted).await, Some(1));
    assert_eq!(failures(&unseen).await, None);
    assert_eq!(failures(&expired).await, Some(1));
}

#[tokio::test]
async fn a_throttle_that_would_check_nothing_is_an_error() {
    let db = db().await;
    let two = [new_key(), new_key()];
    let cases: [(&[String], &[u32], Duration); 5] = [
        (&[], &[], WINDOW),
        (&two, &[5], WINDOW),
        (&two, &[5, 5, 5], WINDOW),
        (&two, &[5, 0], WINDOW),
        (&two, &[5, 5], Duration::ZERO),
    ];
    for (keys, limits, window) in cases {
        let result = db.throttle_attempt(keys, limits, window).await;
        assert!(
            matches!(result, Err(DbError::InvalidArgument(_))),
            "{limits:?} {window:?}: {result:?}"
        );
    }
}

#[tokio::test]
async fn definer_functions_are_not_executable_by_public() {
    let functions: Vec<(String, String, Vec<String>, Vec<String>)> = sqlx::query_as(
        "SELECT p.proname::text, p.proowner::regrole::text, coalesce(p.proconfig, '{}'),
                ARRAY(SELECT CASE g.grantee WHEN 0 THEN 'PUBLIC' ELSE g.grantee::regrole::text END
                      FROM aclexplode(coalesce(p.proacl, acldefault('f', p.proowner))) g
                      WHERE g.privilege_type = 'EXECUTE' AND g.grantee <> p.proowner)
         FROM pg_proc p
         WHERE p.pronamespace = 'public'::regnamespace AND p.prosecdef
         ORDER BY p.proname::text COLLATE \"C\"",
    )
    .fetch_all(&mut owner().await)
    .await
    .unwrap();
    for (name, owner, config, executors) in &functions {
        assert_eq!(owner, "patchfleet_definer", "{name}");
        assert_eq!(config, &["search_path=pg_catalog, public"], "{name}");
        assert_eq!(executors, &["patchfleet_app"], "{name}");
    }
    let names: Vec<_> = functions.iter().map(|(name, ..)| name.as_str()).collect();
    assert_eq!(
        names,
        [
            "enroll_host",
            "host_lookup",
            "login_lookup",
            "session_lookup",
            "throttle_attempt",
            "throttle_forgive",
        ]
    );
}

/// A temporary table hides one of the same name that is written without a schema.
#[tokio::test]
async fn a_temporary_table_does_not_deceive_a_definer_function() {
    let mut app = app().await;
    for statement in [
        "CREATE TEMP TABLE users (id uuid, email text, password_hash text)",
        "INSERT INTO users VALUES (uuidv7(), 'planted@test.example', 'planted')",
        "GRANT SELECT ON users TO patchfleet_definer",
    ] {
        sqlx::query(statement).execute(&mut app).await.unwrap();
    }
    let found: i64 =
        sqlx::query_scalar("SELECT count(*) FROM login_lookup('planted@test.example')")
            .fetch_one(&mut app)
            .await
            .unwrap();
    assert_eq!(found, 0);
}

#[tokio::test]
async fn an_actor_is_stored_with_its_kind() {
    // The other kinds are covered where they act.
    let tenant = new_tenant().await;
    let db = db().await;
    let (_, id) = new_session(&db, tenant, in_an_hour()).await;
    let mut tx = db.begin(tenant.id).await.unwrap();
    sessions::delete(&mut tx, id, Actor::System).await.unwrap();
    tx.commit().await.unwrap();
    let newest = support::audit_page(&db, tenant.id, support::ALL).await;
    assert_eq!(newest.items[0].actor, Actor::System);
}
