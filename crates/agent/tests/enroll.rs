//! Enrollment and check-in against the API, served on a loopback port. Needs
//! `just up`. The server is plain HTTP, which only a debug build speaks.

#![cfg(debug_assertions)]
// `allow-unwrap-in-tests` does not reach helper functions.
#![allow(clippy::unwrap_used)]

use std::fs;
use std::io::Write;
use std::net::SocketAddr;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::{Arc, Mutex};

use axum::body::{Body, to_bytes};
use axum::extract::{Request, State};
use axum::middleware::{self, Next};
use axum::response::Response;
use p256::ecdsa::{SigningKey, VerifyingKey};
use p256::elliptic_curve::Generate;
use p256::elliptic_curve::pkcs8::{DecodePrivateKey, DecodePublicKey};
use patchfleet_agent::client::{AgentClient, Refusal};
use patchfleet_agent::enroll::{EnrollError, HostIdentity, enroll};
use patchfleet_agent::state::{HostRecord, StateDir, StateError};
use patchfleet_agent::transport::{Url, check_server_url};
use patchfleet_api::{AppState, router};
use patchfleet_db::testing::TestDatabase;
use patchfleet_db::{Db, HostId, HostRow, Provisioner, Role, TenantId, hosts, tokens};
use patchfleet_protocol::encoding::b64url_encode;
use patchfleet_protocol::{HEADER_NONCE, public_key_to_sec1};
use sha2::{Digest, Sha256};
use time::{Duration, OffsetDateTime};
use tokio::net::TcpListener;
use uuid::Uuid;

const AGENT: &str = env!("CARGO_BIN_EXE_patchfleet-agent");

/// A request as the server saw it.
#[derive(Clone)]
struct Seen {
    path: String,
    /// The names and values of the headers.
    headers: String,
    nonce: String,
    body: Vec<u8>,
}

type Record = Arc<Mutex<Vec<Seen>>>;

/// The API on a loopback port, with a tenant of its own.
struct Server {
    url: Url,
    seen: Record,
    db: Db,
    tenant: TenantId,
    signing_key: VerifyingKey,
    admin: patchfleet_db::UserId,
}

async fn record(State(seen): State<Record>, request: Request, next: Next) -> Response {
    let (parts, body) = request.into_parts();
    let body = to_bytes(body, 1024 * 1024).await.unwrap();
    let headers = format!("{:?}", parts.headers);
    let nonce = parts.headers.get(HEADER_NONCE).unwrap().to_str().unwrap();
    seen.lock().unwrap().push(Seen {
        path: parts.uri.to_string(),
        nonce: nonce.to_owned(),
        headers,
        body: body.to_vec(),
    });
    next.run(Request::from_parts(parts, Body::from(body))).await
}

impl Server {
    async fn new() -> Self {
        let database = TestDatabase::shared();
        let db = Db::connect(database.app_url()).await.unwrap();
        let mut provisioner = Provisioner::connect(database.owner_url()).await.unwrap();
        let tenant = provisioner.create_tenant("Agent tests").await.unwrap();
        let signing_key = *SigningKey::try_generate().unwrap().verifying_key();
        provisioner
            .add_signing_key(tenant, &public_key_to_sec1(&signing_key), None)
            .await
            .unwrap();
        let email = format!("{}@test.example", Uuid::new_v4());
        let admin = provisioner
            .create_user(tenant, &email, "no password")
            .await
            .unwrap();
        provisioner
            .add_membership(tenant, admin, Role::Admin)
            .await
            .unwrap();

        let seen = Record::default();
        let app = router(AppState::new(db.clone(), [1; 32]))
            .layer(middleware::from_fn_with_state(seen.clone(), record))
            .into_make_service_with_connect_info::<SocketAddr>();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Server {
            url: check_server_url(&format!("http://{address}"), true).unwrap(),
            seen,
            db,
            tenant,
            signing_key,
            admin,
        }
    }

    /// The text of a new enrollment token for one use.
    async fn token(&self) -> String {
        let secret = [Uuid::new_v4().into_bytes(), Uuid::new_v4().into_bytes()].concat();
        let token = format!("pfe_{}", b64url_encode(&secret));
        let hash = Sha256::digest(&token).into();
        let mut tx = self.db.begin(self.tenant).await.unwrap();
        let expires_at = OffsetDateTime::now_utc() + Duration::HOUR;
        tokens::create(&mut tx, self.admin, &hash, 1, expires_at)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        token
    }

    fn seen(&self) -> Vec<Seen> {
        self.seen.lock().unwrap().clone()
    }

    async fn host(&self, id: Uuid) -> HostRow {
        let mut tx = self.db.begin(self.tenant).await.unwrap();
        hosts::get(&mut tx, HostId(id)).await.unwrap().unwrap()
    }
}

/// A directory for one test, removed at the end.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("patchfleet-agent-{}", Uuid::new_v4()));
        fs::create_dir(&path).unwrap();
        Scratch(path)
    }

    /// The state directory, which the agent creates.
    fn dir(&self) -> PathBuf {
        self.0.join("state")
    }

    fn state(&self) -> StateDir {
        StateDir::new(self.dir())
    }

    fn entries(&self) -> usize {
        fs::read_dir(self.dir()).unwrap().count()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

async fn enroll_here(
    server: &Server,
    scratch: &Scratch,
) -> patchfleet_protocol::enroll::EnrollResponse {
    let identity = HostIdentity::detect().unwrap();
    enroll(
        &server.url,
        &server.token().await,
        &scratch.state(),
        identity,
    )
    .await
    .unwrap()
}

fn key_of(state: &StateDir) -> SigningKey {
    SigningKey::from_pkcs8_pem(&fs::read_to_string(state.key_path()).unwrap()).unwrap()
}

/// Runs the program with `arguments`, writing `input` to its standard input.
async fn run(arguments: &[&str], input: &str) -> Output {
    let arguments: Vec<String> = arguments.iter().map(|&text| text.to_owned()).collect();
    let input = input.to_owned();
    // The server runs on this runtime: waiting for the program must not stop it.
    tokio::task::spawn_blocking(move || {
        let mut child = Command::new(AGENT)
            .args(arguments)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        // It may have exited without reading.
        let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
        child.wait_with_output().unwrap()
    })
    .await
    .unwrap()
}

/// The one line on standard error.
#[track_caller]
fn error_line(output: &Output, code: i32) -> String {
    let stderr = String::from_utf8(output.stderr.clone()).unwrap();
    assert_eq!(output.status.code(), Some(code), "{stderr}");
    assert_eq!(stderr.lines().count(), 1, "{stderr}");
    assert!(output.stdout.is_empty());
    stderr
}

#[tokio::test]
async fn enroll_writes_the_key_host_id_and_tenant_key() {
    let server = Server::new().await;
    let scratch = Scratch::new();

    let answer = enroll_here(&server, &scratch).await;

    let state = scratch.state();
    let record: HostRecord =
        serde_json::from_str(&fs::read_to_string(state.host_path()).unwrap()).unwrap();
    assert_eq!(
        record,
        HostRecord {
            host_id: answer.host_id,
            tenant_id: server.tenant.0,
            server: server.url.to_string(),
        }
    );
    let tenant_key = fs::read_to_string(state.tenant_key_path()).unwrap();
    assert_eq!(
        VerifyingKey::from_public_key_pem(&tenant_key).unwrap(),
        server.signing_key
    );
    // The key that was kept is the one the server knows the host by.
    let stored = server.db.host_lookup(HostId(answer.host_id)).await.unwrap();
    assert_eq!(
        stored.unwrap().public_key,
        public_key_to_sec1(key_of(&state).verifying_key())
    );
    let identity = HostIdentity::detect().unwrap();
    let host = server.host(answer.host_id).await;
    assert_eq!(host.hostname, identity.hostname);
    assert_eq!(host.os_id, identity.os.id);
    assert_eq!(host.os_version, identity.os.version_id);
    assert_eq!(host.architecture, identity.architecture);
}

#[tokio::test]
async fn the_private_key_never_appears_in_the_request() {
    let server = Server::new().await;
    let scratch = Scratch::new();
    enroll_here(&server, &scratch).await;
    AgentClient::from_state_allowing_insecure_http(&scratch.state())
        .unwrap()
        .checkin()
        .await
        .unwrap();

    let state = scratch.state();
    let pem = fs::read_to_string(state.key_path()).unwrap();
    let key = key_of(&state);
    let scalar = key.to_bytes();
    let hex: String = scalar.iter().map(|byte| format!("{byte:02x}")).collect();
    let pem_lines: Vec<&str> = pem.lines().filter(|line| !line.starts_with('-')).collect();
    let mut secrets: Vec<Vec<u8>> = vec![
        scalar.to_vec(),
        hex.to_uppercase().into_bytes(),
        hex.into_bytes(),
        b64url_encode(&scalar).into_bytes(),
        pem_lines.concat().into_bytes(),
    ];
    secrets.extend(pem_lines.iter().map(|line| line.as_bytes().to_vec()));

    let seen = server.seen();
    assert_eq!(seen.len(), 2);
    // The search does find what is there.
    let public = b64url_encode(&public_key_to_sec1(key.verifying_key()));
    assert!(contains(&seen[0].body, public.as_bytes()));
    for request in seen {
        let sent = [
            request.path.as_bytes(),
            request.headers.as_bytes(),
            &request.body,
        ]
        .concat();
        for secret in &secrets {
            assert!(!contains(&sent, secret), "the private key was sent");
        }
    }
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

#[tokio::test]
async fn the_key_file_is_private_and_the_directory_too() {
    let server = Server::new().await;
    let scratch = Scratch::new();
    enroll_here(&server, &scratch).await;
    let mode = |path: PathBuf| fs::metadata(path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(scratch.state().key_path()), 0o600);
    assert_eq!(mode(scratch.dir()), 0o700);
    assert_eq!(scratch.entries(), 3, "something else was left");
}

#[tokio::test]
async fn a_refused_token_leaves_no_key_file() {
    let server = Server::new().await;
    let scratch = Scratch::new();
    let unknown = format!("pfe_{}", b64url_encode(&[7; 32]));
    let identity = HostIdentity::detect().unwrap();

    let error = enroll(&server.url, &unknown, &scratch.state(), identity)
        .await
        .unwrap_err();

    assert!(
        matches!(error, EnrollError::Refused(Refusal::EnrollmentToken)),
        "{error:?}"
    );
    assert!(!scratch.state().key_path().exists());
    assert_eq!(scratch.entries(), 0);
}

#[tokio::test]
async fn enrolling_twice_into_one_directory_is_refused() {
    let server = Server::new().await;
    let scratch = Scratch::new();
    enroll_here(&server, &scratch).await;
    let key = fs::read(scratch.state().key_path()).unwrap();

    let identity = HostIdentity::detect().unwrap();
    let again = enroll(
        &server.url,
        &server.token().await,
        &scratch.state(),
        identity,
    )
    .await;
    assert!(
        matches!(
            again,
            Err(EnrollError::State(StateError::AlreadyEnrolled { .. }))
        ),
        "{again:?}"
    );
    // The token file is not there: the program stops before it looks for it.
    let dir = scratch.dir();
    let missing = scratch.0.join("no-token");
    let output = run(
        &[
            "enroll",
            "--allow-insecure-http",
            "--server",
            server.url.as_str(),
            "--state-dir",
            dir.to_str().unwrap(),
            "--token-file",
            missing.to_str().unwrap(),
        ],
        "",
    )
    .await;
    let line = error_line(&output, 1);
    assert!(line.contains("earlier enrollment"), "{line}");

    assert_eq!(server.seen().len(), 1, "a request was sent");
    assert_eq!(fs::read(scratch.state().key_path()).unwrap(), key);
}

#[tokio::test]
async fn the_token_is_not_accepted_as_an_argument() {
    let server = Server::new().await;
    let scratch = Scratch::new();
    let token = server.token().await;
    let dir = scratch.dir();
    let base = [
        "enroll",
        "--allow-insecure-http",
        "--server",
        server.url.as_str(),
        "--state-dir",
        dir.to_str().unwrap(),
    ];
    let joined = format!("--token={token}");
    let dashed = format!("--{token}");
    for stray in [
        &[token.as_str()][..],
        &["--token", &token],
        &[joined.as_str()],
        &[dashed.as_str()],
    ] {
        let output = run(&[&base[..], stray].concat(), "").await;
        let line = error_line(&output, 2);
        assert!(line.contains("usage:"), "{line}");
        assert!(!line.contains(&token[4..]), "{line}");
    }
    // Where a path belongs: the file is not there, and its name is not repeated.
    let output = run(&[&base[..], &["--token-file", &token]].concat(), "").await;
    let line = error_line(&output, 1);
    assert!(
        line.contains("cannot read the token file given with --token-file"),
        "{}",
        line.replace(&token[4..], "<the token>")
    );
    assert!(!line.contains(&token[4..]), "the token was printed");
    assert!(server.seen().is_empty());
    assert!(!dir.exists());
}

#[tokio::test]
async fn a_signed_checkin_after_enrollment_succeeds() {
    let server = Server::new().await;
    let scratch = Scratch::new();
    let enrolled = enroll_here(&server, &scratch).await;
    assert_eq!(server.host(enrolled.host_id).await.last_seen_at, None);

    let client = AgentClient::from_state_allowing_insecure_http(&scratch.state()).unwrap();
    let answer = client.checkin().await.unwrap();

    let now = OffsetDateTime::now_utc().unix_timestamp();
    assert!((now - answer.server_time).abs() < 60);
    assert!(server.host(enrolled.host_id).await.last_seen_at.is_some());
    // Nothing of the key is in the client's debug output.
    let debug = format!("{client:?}");
    assert!(debug.contains(&enrolled.host_id.to_string()));
    let scalar = key_of(&scratch.state()).to_bytes();
    assert!(!debug.contains(&b64url_encode(&scalar)) && !debug.contains("key"));
}

#[tokio::test]
async fn two_checkins_use_different_nonces() {
    let server = Server::new().await;
    let scratch = Scratch::new();
    enroll_here(&server, &scratch).await;
    let client = AgentClient::from_state_allowing_insecure_http(&scratch.state()).unwrap();
    client.checkin().await.unwrap();
    client.checkin().await.unwrap();

    let seen = server.seen();
    assert_eq!(seen.len(), 3);
    assert_ne!(seen[1].nonce, seen[2].nonce);
    assert_ne!(seen[0].nonce, seen[1].nonce);
}

#[tokio::test]
async fn the_binary_enrolls_end_to_end() {
    let server = Server::new().await;
    let scratch = Scratch::new();
    let dir = scratch.dir();
    let token = server.token().await;

    let output = run(
        &[
            "enroll",
            "--allow-insecure-http",
            "--server",
            server.url.as_str(),
            "--state-dir",
            dir.to_str().unwrap(),
        ],
        // One line ending is taken off.
        &format!("{token}\r\n"),
    )
    .await;

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(0), "{stderr}");
    assert!(stderr.is_empty(), "{stderr}");
    let stdout = String::from_utf8(output.stdout).unwrap();
    let record: HostRecord =
        serde_json::from_str(&fs::read_to_string(scratch.state().host_path()).unwrap()).unwrap();
    assert_eq!(
        stdout,
        format!(
            "enrolled: host {}, tenant {}\n",
            record.host_id, server.tenant.0
        )
    );
    server.host(record.host_id).await;

    // And from a token file that others can read, with a warning.
    let scratch = Scratch::new();
    let file = scratch.0.join("token");
    let token = server.token().await;
    fs::write(&file, format!("{token}\n")).unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
    let output = run(
        &[
            "enroll",
            "--allow-insecure-http",
            "--server",
            server.url.as_str(),
            "--state-dir",
            scratch.dir().to_str().unwrap(),
            "--token-file",
            file.to_str().unwrap(),
        ],
        "",
    )
    .await;
    let warning = String::from_utf8(output.stderr).unwrap();
    assert_eq!(output.status.code(), Some(0), "{warning}");
    assert_eq!(warning.lines().count(), 1, "{warning}");
    assert!(warning.contains(file.to_str().unwrap()), "{warning}");
    assert!(!warning.contains(&token[4..]), "{warning}");
}

#[tokio::test]
async fn an_http_server_url_is_refused_without_the_flag() {
    let server = Server::new().await;
    let scratch = Scratch::new();
    let dir = scratch.dir();
    let output = run(
        &[
            "enroll",
            "--server",
            server.url.as_str(),
            "--state-dir",
            dir.to_str().unwrap(),
        ],
        &server.token().await,
    )
    .await;
    let line = error_line(&output, 2);
    assert!(line.contains("must use https"), "{line}");
    assert!(server.seen().is_empty());
    assert!(!dir.exists());
}
