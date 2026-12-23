//! What the tests of the routes share. Needs `just up`.

// `allow-unwrap-in-tests` does not reach helper functions.
#![allow(clippy::unwrap_used)]
// Each test file uses a part of it.
#![allow(dead_code)]

pub mod agent;

use std::net::{IpAddr, Ipv6Addr, SocketAddr};

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::ConnectInfo;
use axum::http::{HeaderMap, Method, Request, StatusCode, header};
use patchfleet_api::{AppState, password, router};
use patchfleet_db::testing::TestDatabase;
use patchfleet_db::{
    AuditRow, Db, HostId, HostRow, Page, Provisioner, Role, TenantId, TokenId, TokenRow, UserId,
    audit, hosts, tokens,
};
use patchfleet_protocol::encoding::b64url_encode;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use time::{Duration, OffsetDateTime};
use tokio::sync::OnceCell;
use tower::ServiceExt;
use uuid::Uuid;

pub const SESSION_KEY: [u8; 32] = [0x5a; 32];
pub const COOKIE_NAME: &str = "__Host-patchfleet_session";
/// The password of every test user. Letters only: no log format escapes them.
pub const PASSWORD: &str = "CorrectHorseBatteryStaple";

pub const ROLES: [Role; 4] = [Role::Viewer, Role::Operator, Role::Approver, Role::Admin];

pub const SESSION: &str = "/api/v1/session";
pub const TOKENS: &str = "/api/v1/enrollment-tokens";
pub const AUDIT_LOG: &str = "/api/v1/audit-log";
pub const HOSTS: &str = "/api/v1/hosts";

/// The API on the database that the tests of a process share.
pub struct TestApp {
    pub db: Db,
    router: Router,
    /// The address its requests come from. No other `TestApp` has it, so that
    /// the login limits of one test do not reach another.
    client: SocketAddr,
}

#[derive(Clone, Debug)]
pub struct User {
    pub id: UserId,
    pub email: String,
    pub role: Role,
}

/// A tenant with a signing key and one user per role.
#[derive(Clone, Debug)]
pub struct Tenant {
    pub id: TenantId,
    pub users: Vec<User>,
}

impl Tenant {
    pub fn user(&self, role: Role) -> &User {
        self.users.iter().find(|user| user.role == role).unwrap()
    }

    pub fn admin(&self) -> &User {
        self.user(Role::Admin)
    }
}

/// What a browser keeps after a login.
#[derive(Clone, Debug)]
pub struct Session {
    /// The value of the cookie, without its name.
    pub cookie: String,
    pub csrf: String,
}

#[derive(Debug)]
pub struct Response {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub text: String,
}

impl Response {
    pub fn json(&self) -> Value {
        serde_json::from_str(&self.text).unwrap_or_else(|_| panic!("not JSON: {self:?}"))
    }

    /// Fails unless this is the error `code`, in the format of every error.
    #[track_caller]
    pub fn assert_error(&self, status: u16, code: &str) {
        assert_eq!(self.status.as_u16(), status, "{self:?}");
        let body = self.json();
        assert_eq!(body["error"]["code"], code, "{self:?}");
        let message = body["error"]["message"].as_str().unwrap();
        assert!(!message.is_empty());
        assert_eq!(
            body,
            json!({ "error": { "code": code, "message": message } })
        );
    }

    #[track_caller]
    pub fn assert_status(self, status: u16) -> Self {
        assert_eq!(self.status.as_u16(), status, "{self:?}");
        self
    }

    /// The parts of the `Set-Cookie` header: `name=value`, then the attributes.
    pub fn set_cookie(&self) -> Vec<String> {
        let mut headers = self.headers.get_all(header::SET_COOKIE).iter();
        let cookie = headers.next().unwrap().to_str().unwrap();
        assert!(headers.next().is_none(), "one Set-Cookie header");
        cookie.split("; ").map(str::to_owned).collect()
    }
}

impl TestApp {
    pub async fn new() -> Self {
        let db = Db::connect(TestDatabase::shared().app_url()).await.unwrap();
        TestApp {
            router: router(AppState::new(db.clone(), SESSION_KEY)),
            db,
            client: SocketAddr::new(IpAddr::V6(Ipv6Addr::from(Uuid::new_v4().as_u128())), 40_000),
        }
    }

    /// The same API, reached from another address.
    pub fn with_another_client(&self) -> Self {
        TestApp {
            db: self.db.clone(),
            router: self.router.clone(),
            client: SocketAddr::new(IpAddr::V6(Ipv6Addr::from(Uuid::new_v4().as_u128())), 40_000),
        }
    }

    pub async fn tenant_with_users(&self) -> Tenant {
        let mut provisioner = provisioner().await;
        let id = provisioner.create_tenant("Test tenant").await.unwrap();
        provisioner
            .add_signing_key(id, id.0.as_bytes(), None)
            .await
            .unwrap();
        let mut users = Vec::new();
        for role in ROLES {
            let user = self.user_without_membership(id).await;
            provisioner.add_membership(id, user.id, role).await.unwrap();
            users.push(User { role, ..user });
        }
        Tenant { id, users }
    }

    /// The role is what the caller gives it later.
    pub async fn user_without_membership(&self, tenant: TenantId) -> User {
        // Hashing is slow on purpose: once per process.
        static HASH: OnceCell<String> = OnceCell::const_new();
        let hash = HASH
            .get_or_init(|| async { password::hash(PASSWORD.to_owned()).await.unwrap() })
            .await;
        let email = format!("{}@test.example", Uuid::new_v4());
        let id = provisioner()
            .await
            .create_user(tenant, &email, hash)
            .await
            .unwrap();
        User {
            id,
            email,
            role: Role::Viewer,
        }
    }

    /// Sends `request` as it is, from this app's client address.
    pub async fn send(&self, mut request: Request<Body>) -> Response {
        request.extensions_mut().insert(ConnectInfo(self.client));
        let response = self.router.clone().oneshot(request).await.unwrap();
        let (parts, body) = response.into_parts();
        let bytes = to_bytes(body, 1024 * 1024).await.unwrap();
        Response {
            status: parts.status,
            headers: parts.headers,
            text: String::from_utf8(bytes.to_vec()).unwrap(),
        }
    }

    /// A request as the dashboard sends it: with the cookie and the CSRF token of
    /// `session`.
    pub async fn request(
        &self,
        method: Method,
        path: &str,
        session: Option<&Session>,
        body: Option<Value>,
    ) -> Response {
        let csrf = session.map(|session| session.csrf.as_str());
        let cookie = session.map(|session| session.cookie.as_str());
        self.send(build(method, path, cookie, csrf, body)).await
    }

    pub async fn try_login(&self, email: &str, password: &str) -> Response {
        let body = json!({ "email": email, "password": password });
        self.request(Method::POST, SESSION, None, Some(body)).await
    }

    pub async fn login(&self, email: &str, password: &str) -> Session {
        session_of(&self.try_login(email, password).await)
    }

    pub async fn login_as(&self, user: &User) -> Session {
        self.login(&user.email, PASSWORD).await
    }

    /// The tenant's newest entries, read past the API.
    pub async fn audit_entries(&self, tenant: TenantId) -> Vec<AuditRow> {
        let mut tx = self.db.begin(tenant).await.unwrap();
        audit::list(&mut tx, ALL).await.unwrap().items
    }

    /// The tenant's tokens, read past the API.
    pub async fn tokens(&self, tenant: TenantId) -> Vec<TokenRow> {
        let mut tx = self.db.begin(tenant).await.unwrap();
        tokens::list(&mut tx, ALL).await.unwrap().items
    }

    /// Creates an enrollment token past the API: its ID and its text. A negative
    /// lifetime makes an expired one.
    pub async fn enrollment_token(
        &self,
        tenant: &Tenant,
        max_uses: u32,
        lifetime: Duration,
    ) -> (TokenId, String) {
        let secret = [Uuid::new_v4().into_bytes(), Uuid::new_v4().into_bytes()].concat();
        let token = format!("pfe_{}", b64url_encode(&secret));
        let hash = Sha256::digest(&token).into();
        let expires_at = OffsetDateTime::now_utc() + lifetime;
        let mut tx = self.db.begin(tenant.id).await.unwrap();
        let row = tokens::create(&mut tx, tenant.admin().id, &hash, max_uses, expires_at)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        (row.id, token)
    }

    /// The host, read past the API. `None` when `tenant` has no such host.
    pub async fn host(&self, tenant: TenantId, id: HostId) -> Option<HostRow> {
        let mut tx = self.db.begin(tenant).await.unwrap();
        hosts::get(&mut tx, id).await.unwrap()
    }

    /// A new host of `tenant`.
    pub async fn enrolled_agent(&self, tenant: &Tenant) -> agent::TestAgent {
        let (_, token) = self.enrollment_token(tenant, 1, Duration::HOUR).await;
        agent::TestAgent::enroll(self, &token).await
    }
}

const ALL: Page = Page {
    limit: 200,
    after: None,
};

pub async fn provisioner() -> Provisioner {
    Provisioner::connect(TestDatabase::shared().owner_url())
        .await
        .unwrap()
}

pub fn build(
    method: Method,
    path: &str,
    cookie: Option<&str>,
    csrf: Option<&str>,
    body: Option<Value>,
) -> Request<Body> {
    let mut request = Request::builder().method(method).uri(path);
    if let Some(cookie) = cookie {
        request = request.header(header::COOKIE, format!("{COOKIE_NAME}={cookie}"));
    }
    if let Some(csrf) = csrf {
        request = request.header("X-CSRF-Token", csrf);
    }
    match body {
        Some(body) => request
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string())),
        None => request.body(Body::empty()),
    }
    .unwrap()
}

/// The session that a successful login opened.
#[track_caller]
pub fn session_of(login: &Response) -> Session {
    assert_eq!(login.status, StatusCode::OK, "{login:?}");
    let (name, cookie) = login.set_cookie()[0]
        .split_once('=')
        .map(|(name, value)| (name.to_owned(), value.to_owned()))
        .unwrap();
    assert_eq!(name, COOKIE_NAME);
    Session {
        cookie,
        csrf: login.json()["csrf_token"].as_str().unwrap().to_owned(),
    }
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}
