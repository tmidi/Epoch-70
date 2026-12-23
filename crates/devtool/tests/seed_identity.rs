//! The seed of the local tenant, its signing key and the admin user: run with
//! `just test-emulator`.
//!
//! Every test has a key directory of its own and a tenant and user of its own in
//! the test database. None touches `dev/keys` or the database of `just up`.

// `allow-unwrap-in-tests` does not reach the helper functions of this file.
#![allow(clippy::unwrap_used)]

use std::fs;
use std::net::SocketAddr;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use axum::body::{Body, to_bytes};
use axum::extract::ConnectInfo;
use axum::http::{Method, Request, header};
use patchfleet_api::{AppState, password, router};
use patchfleet_appenv::AppEnv;
use patchfleet_db::testing::TestDatabase;
use patchfleet_db::{Db, Provisioner, Role, TenantId, UserId};
use patchfleet_devtool::{IdentityError, IdentityReport, IdentitySettings, Outcome, seed_identity};
use patchfleet_signer::{LocalSigner, Signer};
use serde_json::{Value, json};
use tower::ServiceExt;
use uuid::Uuid;

/// One test's tenant, user, password and key file.
struct Local {
    tenant: String,
    email: String,
    password: String,
    directory: PathBuf,
    key_path: PathBuf,
}

impl Local {
    fn new() -> Self {
        let id = Uuid::new_v4().simple().to_string();
        // An empty directory in which `dev/` exists, as in a checkout.
        let directory = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("identity-{id}"));
        fs::create_dir_all(directory.join("dev")).unwrap();
        Local {
            tenant: format!("Tenant {id}"),
            email: format!("{id}@test.example"),
            password: random_password(),
            key_path: directory.join("dev/keys/local-job-signing.pem"),
            directory,
        }
    }

    async fn try_seed(&self) -> Result<IdentityReport, IdentityError> {
        seed_identity(IdentitySettings {
            owner_url: TestDatabase::shared().owner_url(),
            tenant_name: &self.tenant,
            email: &self.email,
            password: &self.password,
            key_path: &self.key_path,
            app_env: AppEnv::Local,
        })
        .await
    }

    async fn seed(&self) -> IdentityReport {
        self.try_seed()
            .await
            .unwrap_or_else(|error| panic!("{error}"))
    }

    fn report(&self, outcome: Outcome) -> Vec<(String, Outcome)> {
        [
            format!("tenant {}", self.tenant),
            format!("signing key {}", self.key_path.display()),
            format!("user {}", self.email),
        ]
        .into_iter()
        .map(|item| (item, outcome))
        .collect()
    }

    async fn tenant_id(&self) -> Option<TenantId> {
        provisioner()
            .await
            .find_tenant_by_name(&self.tenant)
            .await
            .unwrap()
    }

    fn file_public_key(&self) -> Vec<u8> {
        assert!(self.key_path.exists(), "no key file");
        LocalSigner::load_or_generate(&self.key_path, AppEnv::Local)
            .unwrap()
            .public_key_sec1()
            .to_vec()
    }

    async fn stored_public_key(&self) -> Option<Vec<u8>> {
        let tenant = self.tenant_id().await.unwrap();
        let key = provisioner()
            .await
            .active_signing_key(tenant)
            .await
            .unwrap();
        key.map(|key| key.public_key)
    }

    /// The user's ID and password hash; `None` when there is no user.
    async fn user(&self) -> Option<(Uuid, String)> {
        let mut provisioner = provisioner().await;
        let id = provisioner.find_user_by_email(&self.email).await.unwrap()?;
        Some((id.0, provisioner.password_hash(id).await.unwrap()))
    }

    /// Creates the user, without a membership, and returns it with its hash.
    async fn create_user(&self, tenant: TenantId) -> (UserId, String) {
        let hash = password::hash(self.password.clone()).await.unwrap();
        let user = provisioner()
            .await
            .create_user(tenant, &self.email, &hash)
            .await
            .unwrap();
        (user, hash)
    }

    fn added_note(&self) -> String {
        format!(
            "added {} to the tenant {} with the role admin",
            self.email, self.tenant
        )
    }

    /// Logs in through the API, as the services' database role.
    async fn log_in(&self, password: &str) -> (u16, Value) {
        let db = Db::connect(TestDatabase::shared().app_url()).await.unwrap();
        let body = json!({ "email": self.email, "password": password });
        let mut request = Request::builder()
            .method(Method::POST)
            .uri("/api/v1/session")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        let client: SocketAddr = "127.0.0.1:40000".parse().unwrap();
        request.extensions_mut().insert(ConnectInfo(client));
        let response = router(AppState::new(db, [0x5a; 32]))
            .oneshot(request)
            .await
            .unwrap();
        let status = response.status().as_u16();
        let bytes = to_bytes(response.into_body(), 64 * 1024).await.unwrap();
        (status, serde_json::from_slice(&bytes).unwrap())
    }
}

async fn provisioner() -> Provisioner {
    Provisioner::connect(TestDatabase::shared().owner_url())
        .await
        .unwrap()
}

/// 32 hexadecimal digits, as `just up` makes them.
fn random_password() -> String {
    Uuid::new_v4().simple().to_string()
}

fn mode_of(path: &Path) -> u32 {
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

#[tokio::test]
async fn the_first_seed_creates_the_tenant_key_and_admin() {
    let local = Local::new();

    let report = local.seed().await;

    assert_eq!(report.items, local.report(Outcome::Created));
    assert!(!report.password_differs);
    assert_eq!(report.notes, Vec::<String>::new());
    assert_eq!(mode_of(local.key_path.parent().unwrap()), 0o700);
    assert_eq!(mode_of(&local.key_path), 0o600);
    assert!(local.stored_public_key().await.is_some());
    let (_, hash) = local.user().await.unwrap();
    assert!(password::verify(local.password.clone(), Some(hash)).await);
}

#[tokio::test]
async fn a_second_seed_changes_nothing() {
    let local = Local::new();
    local.seed().await;
    let tenant = local.tenant_id().await;
    let user = local.user().await;
    let key = local.stored_public_key().await;
    let file = fs::read(&local.key_path).unwrap();

    let report = local.seed().await;

    assert_eq!(report.items, local.report(Outcome::Exists));
    assert!(!report.password_differs);
    assert_eq!(report.notes, Vec::<String>::new());
    assert_eq!(local.tenant_id().await, tenant);
    assert!(local.user().await == user, "the user changed");
    assert_eq!(local.stored_public_key().await, key);
    assert!(
        fs::read(&local.key_path).unwrap() == file,
        "the key changed"
    );
}

#[tokio::test]
async fn the_admin_can_log_in_through_the_api_with_the_configured_password() {
    let local = Local::new();
    local.seed().await;

    let (status, body) = local.log_in(&local.password).await;

    assert_eq!(status, 200);
    assert_eq!(body["role"], "admin");
    assert_eq!(body["tenant"]["name"], local.tenant.as_str());
    assert_eq!(local.log_in(&random_password()).await.0, 401);
}

#[tokio::test]
async fn the_stored_public_key_matches_the_key_file() {
    let local = Local::new();

    local.seed().await;

    assert_eq!(
        local.stored_public_key().await,
        Some(local.file_public_key())
    );
}

#[tokio::test]
async fn an_interrupted_seed_completes_on_the_next_run() {
    let local = Local::new();
    let tenant = provisioner()
        .await
        .create_tenant(&local.tenant)
        .await
        .unwrap();

    let report = local.seed().await;

    let mut expected = local.report(Outcome::Created);
    expected[0].1 = Outcome::Exists;
    assert_eq!(report.items, expected);
    assert_eq!(local.tenant_id().await, Some(tenant));
    assert_eq!(local.log_in(&local.password).await.0, 200);
}

#[tokio::test]
async fn a_user_left_without_a_membership_gets_one() {
    let local = Local::new();
    let tenant = provisioner()
        .await
        .create_tenant(&local.tenant)
        .await
        .unwrap();
    let (_, hash) = local.create_user(tenant).await;

    let report = local.seed().await;

    assert_eq!(report.items[2].1, Outcome::Exists);
    assert_eq!(report.notes, [local.added_note()]);
    assert!(local.user().await.unwrap().1 == hash, "the hash changed");
    let (status, body) = local.log_in(&local.password).await;
    assert_eq!((status, &body["role"]), (200, &json!("admin")));
}

#[tokio::test]
async fn a_member_of_another_tenant_only_gets_the_local_membership() {
    let local = Local::new();
    let mut provisioner = provisioner().await;
    let other = provisioner.create_tenant("Another tenant").await.unwrap();
    let (user, _) = local.create_user(other).await;
    provisioner
        .add_membership(other, user, Role::Viewer)
        .await
        .unwrap();

    let report = local.seed().await;

    assert_eq!(report.items[2].1, Outcome::Exists);
    assert_eq!(report.notes, [local.added_note()]);
    let tenant = local.tenant_id().await.unwrap();
    let role = provisioner.membership_role(tenant, user).await.unwrap();
    assert_eq!(role, Some(Role::Admin));
    let role = provisioner.membership_role(other, user).await.unwrap();
    assert_eq!(role, Some(Role::Viewer));
}

#[tokio::test]
async fn an_existing_member_with_another_role_keeps_it() {
    let local = Local::new();
    let mut provisioner = provisioner().await;
    let tenant = provisioner.create_tenant(&local.tenant).await.unwrap();
    let (user, _) = local.create_user(tenant).await;
    provisioner
        .add_membership(tenant, user, Role::Viewer)
        .await
        .unwrap();

    let report = local.seed().await;

    assert_eq!(report.items[2].1, Outcome::Exists);
    let note = format!(
        "{} has the role viewer in the tenant {}, which the seed does not change",
        local.email, local.tenant
    );
    assert_eq!(report.notes, [note]);
    let role = provisioner.membership_role(tenant, user).await.unwrap();
    assert_eq!(role, Some(Role::Viewer));
}

#[tokio::test]
async fn an_existing_password_is_never_changed() {
    let mut local = Local::new();
    local.seed().await;
    let user = local.user().await;
    let first = std::mem::replace(&mut local.password, random_password());

    let report = local.seed().await;

    assert_eq!(report.items, local.report(Outcome::Exists));
    assert!(report.password_differs);
    assert!(local.user().await == user, "the user changed");
    assert_eq!(local.log_in(&first).await.0, 200);
    assert_eq!(local.log_in(&local.password).await.0, 401);
}

#[tokio::test]
async fn an_existing_key_file_is_registered() {
    let local = Local::new();
    fs::create_dir(local.key_path.parent().unwrap()).unwrap();
    LocalSigner::load_or_generate(&local.key_path, AppEnv::Local).unwrap();
    let file = fs::read(&local.key_path).unwrap();

    let report = local.seed().await;

    assert_eq!(report.items[1].1, Outcome::Created);
    assert!(
        fs::read(&local.key_path).unwrap() == file,
        "the key changed"
    );
    assert_eq!(
        local.stored_public_key().await,
        Some(local.file_public_key())
    );
}

/// Fails unless the seed refuses with one line that holds every one of `parts`.
async fn assert_refused(local: &Local, parts: &[&str]) {
    let error = local.try_seed().await.unwrap_err().to_string();
    assert_eq!(error.lines().count(), 1, "{error}");
    for part in parts {
        assert!(error.contains(part), "no `{part}` in: {error}");
    }
    assert!(!error.contains(&local.password));
}

#[tokio::test]
async fn a_key_file_that_differs_from_the_database_is_refused() {
    let local = Local::new();
    local.seed().await;
    let stored = local.stored_public_key().await;
    fs::remove_file(&local.key_path).unwrap();
    LocalSigner::load_or_generate(&local.key_path, AppEnv::Local).unwrap();
    let file = fs::read(&local.key_path).unwrap();

    let path = local.key_path.display().to_string();
    assert_refused(&local, &[&path, "database", "`just reset`"]).await;

    assert_eq!(local.stored_public_key().await, stored);
    assert!(
        fs::read(&local.key_path).unwrap() == file,
        "the key changed"
    );
}

#[tokio::test]
async fn a_deleted_key_file_is_not_replaced() {
    let local = Local::new();
    local.seed().await;
    let stored = local.stored_public_key().await;
    fs::remove_file(&local.key_path).unwrap();

    let path = local.key_path.display().to_string();
    assert_refused(&local, &[&path, "database", "missing", "`just reset`"]).await;

    assert!(!local.key_path.exists(), "a new key was generated");
    assert_eq!(local.stored_public_key().await, stored);
}

#[tokio::test]
async fn a_missing_or_malformed_password_is_refused() {
    let hex = random_password();
    for password in [
        String::new(),
        "admin".to_owned(),
        hex[1..].to_owned(),
        format!("{hex}0"),
        format!("g{}", &hex[1..]),
    ] {
        let mut local = Local::new();
        local.password = password;

        let error = local.try_seed().await.unwrap_err().to_string();

        assert_eq!(error.lines().count(), 1, "{error}");
        assert!(error.contains("DEV_ADMIN_PASSWORD"), "{error}");
        assert!(error.contains("`just up`"), "{error}");
        if !local.password.is_empty() {
            assert!(!error.contains(&local.password), "it shows the password");
        }
        assert_eq!(local.tenant_id().await, None);
        assert_eq!(local.user().await, None);
        assert!(!local.key_path.parent().unwrap().exists());
    }
}

/// `devtool seed` as `just seed` runs it, but in the test's directory and on the
/// test database. Its AWS part runs against the emulator and changes nothing
/// that `just up` did not make.
fn run_binary(local: &Local, vars: &[(&str, &str)]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_patchfleet-devtool"))
        .arg("seed")
        .current_dir(&local.directory)
        .env("DATABASE_URL", TestDatabase::shared().owner_url())
        .env("DEV_ADMIN_EMAIL", &local.email)
        .env("DEV_ADMIN_PASSWORD", &local.password)
        .envs(vars.iter().copied())
        .output()
        .unwrap()
}

/// Both streams, after checking that neither holds a password.
fn output_of(output: &Output, secrets: &[&str]) -> (String, String) {
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    for secret in secrets {
        assert!(!stdout.contains(secret), "stdout shows a password");
        assert!(!stderr.contains(secret), "stderr shows a password");
    }
    (stdout, stderr)
}

/// The only test that uses the tenant name and the key path of the binary.
#[tokio::test]
async fn seed_output_never_contains_the_password() {
    let local = Local::new();
    let other = random_password();
    let secrets = [local.password.as_str(), other.as_str()];
    let lines = |word: &str| {
        format!(
            "{word} tenant Local development\n\
             {word} signing key dev/keys/local-job-signing.pem\n\
             {word} user {}\n",
            local.email
        )
    };

    for word in ["created", "exists"] {
        let output = run_binary(&local, &[]);
        let (stdout, stderr) = output_of(&output, &secrets);
        assert!(output.status.success(), "{stderr}");
        assert!(stdout.ends_with(&lines(word)), "{stdout}");
        assert_eq!(stderr, "");
    }

    let output = run_binary(&local, &[("DEV_ADMIN_PASSWORD", &other)]);
    let (stdout, stderr) = output_of(&output, &secrets);
    assert!(output.status.success(), "{stderr}");
    let warning = format!(
        "the password in dev/local.env is not that of {}, which is kept: \
         a login with it fails; `just reset` recreates both\n",
        local.email
    );
    assert!(stdout.ends_with(&(lines("exists") + &warning)), "{stdout}");

    // What the seed has to say beyond its lines reaches the output.
    let left = Local::new();
    let tenant = provisioner()
        .await
        .find_tenant_by_name("Local development")
        .await
        .unwrap()
        .unwrap();
    left.create_user(tenant).await;
    let vars = [
        ("DEV_ADMIN_EMAIL", left.email.as_str()),
        ("DEV_ADMIN_PASSWORD", left.password.as_str()),
    ];
    let output = run_binary(&local, &vars);
    let (stdout, stderr) = output_of(&output, &[&left.password]);
    assert!(output.status.success(), "{stderr}");
    let expected = format!(
        "exists user {0}\nadded {0} to the tenant Local development with the role admin\n",
        left.email
    );
    assert!(stdout.ends_with(&expected), "{stdout}");

    let malformed = &other[1..];
    let output = run_binary(&local, &[("DEV_ADMIN_PASSWORD", malformed)]);
    let (_, stderr) = output_of(&output, &[&local.password, malformed]);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(stderr.lines().count(), 1, "{stderr}");
    assert!(stderr.contains("`just up`"), "{stderr}");

    // The server is not there: the error of a failed connection.
    let url = format!("postgres://postgres:{}@127.0.0.1:1/patchfleet", other);
    let output = run_binary(&local, &[("DATABASE_URL", &url)]);
    let (_, stderr) = output_of(&output, &secrets);
    assert_eq!(output.status.code(), Some(1), "{stderr}");
}

#[test]
fn seeding_outside_local_is_refused_before_the_key_file_is_touched() {
    let local = Local::new();
    for vars in [
        [("APP_ENV", "production"), ("AWS_REGION", "us-east-1")],
        [
            ("APP_ENV", "local"),
            ("AWS_ENDPOINT_URL", "https://sqs.us-east-1.amazonaws.com"),
        ],
    ] {
        let output = run_binary(&local, &vars);

        let (stdout, stderr) = output_of(&output, &[&local.password]);
        assert_eq!(output.status.code(), Some(2), "{stderr}");
        assert_eq!(stdout, "");
        assert!(!local.directory.join("dev/keys").exists());
    }
}
