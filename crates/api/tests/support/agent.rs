//! A host as the API sees it.

use axum::body::Body;
use axum::http::{HeaderMap, HeaderValue, Method, Request, header};
use p256::ecdsa::SigningKey;
use patchfleet_db::HostId;
use patchfleet_protocol::encoding::b64url_encode;
use patchfleet_protocol::enroll::{EnrollRequest, EnrollResponse, OsInfo};
use patchfleet_protocol::{
    Context, HEADER_HOST, HEADER_NONCE, HEADER_SIGNATURE, HEADER_TIMESTAMP, SignedParts,
    public_key_to_sec1, sign,
};
use time::OffsetDateTime;
use uuid::Uuid;

use super::TestApp;

pub const ENROLL: &str = "/agent/v1/enroll";
pub const CHECKIN: &str = "/agent/v1/checkin";

/// An enrolled host.
#[derive(Clone)]
pub struct TestAgent {
    pub host_id: HostId,
    pub key: SigningKey,
}

/// A signed request. Changing a field changes what is sent, not the signature.
#[derive(Clone)]
pub struct AgentRequest {
    pub method: Method,
    pub path: String,
    pub headers: HeaderMap,
    pub body: Vec<u8>,
}

impl AgentRequest {
    /// Signs `parts` and puts exactly them into the request.
    pub fn sign(key: &SigningKey, context: Context, parts: &SignedParts) -> Self {
        let mut request = AgentRequest {
            method: parts.method.parse().unwrap(),
            path: parts.path_and_query.to_owned(),
            headers: HeaderMap::new(),
            body: parts.body.to_vec(),
        };
        request.set(HEADER_TIMESTAMP, &parts.timestamp.to_string());
        request.set(HEADER_NONCE, &b64url_encode(parts.nonce));
        if let Some(host) = parts.host_id {
            request.set(HEADER_HOST, &host.to_string());
        }
        request.set(HEADER_SIGNATURE, &b64url_encode(&sign(key, context, parts)));
        request
    }

    pub fn set(&mut self, header: &'static str, value: &str) {
        let value = HeaderValue::from_str(value).unwrap();
        self.headers.insert(header, value);
    }

    pub fn header(&self, header: &str) -> &str {
        self.headers[header].to_str().unwrap()
    }

    pub fn build(&self) -> Request<Body> {
        let mut request = Request::builder()
            .method(self.method.clone())
            .uri(&self.path)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(self.body.clone()))
            .unwrap();
        request.headers_mut().extend(self.headers.clone());
        request
    }
}

impl TestAgent {
    pub async fn enroll(app: &TestApp, token: &str) -> Self {
        let key = new_key();
        let response = app
            .send(enrollment(&key, &enroll_body(&key, token)).build())
            .await
            .assert_status(201);
        let enrolled: EnrollResponse = serde_json::from_str(&response.text).unwrap();
        TestAgent {
            host_id: HostId(enrolled.host_id),
            key,
        }
    }

    /// A request as the agent sends it, now and with a new nonce.
    pub fn signed(&self, method: &str, path: &str, body: &[u8]) -> AgentRequest {
        self.signed_at(now(), method, path, body)
    }

    pub fn signed_at(&self, timestamp: i64, method: &str, path: &str, body: &[u8]) -> AgentRequest {
        let parts = SignedParts {
            method,
            path_and_query: path,
            timestamp,
            nonce: &new_nonce(),
            host_id: Some(self.host_id.0),
            body,
        };
        AgentRequest::sign(&self.key, Context::Request, &parts)
    }

    pub fn checkin(&self) -> AgentRequest {
        self.signed("POST", CHECKIN, br#"{"protocol_version":1}"#)
    }
}

pub fn new_key() -> SigningKey {
    let bytes = [Uuid::new_v4().into_bytes(), Uuid::new_v4().into_bytes()].concat();
    SigningKey::from_slice(&bytes).unwrap()
}

pub fn new_nonce() -> [u8; 16] {
    Uuid::new_v4().into_bytes()
}

pub fn now() -> i64 {
    OffsetDateTime::now_utc().unix_timestamp()
}

/// The time at the start of a second, so that the server reads the same second a
/// moment later: for tests at the edge of the window.
pub async fn start_of_a_second() -> i64 {
    loop {
        let now = OffsetDateTime::now_utc();
        if now.millisecond() < 200 {
            return now.unix_timestamp();
        }
        let rest = 1000 - u64::from(now.millisecond());
        tokio::time::sleep(std::time::Duration::from_millis(rest)).await;
    }
}

/// What the owner of `key` sends to enroll.
pub fn enroll_body(key: &SigningKey, token: &str) -> EnrollRequest {
    EnrollRequest {
        protocol_version: 1,
        token: token.to_owned(),
        public_key: b64url_encode(&public_key_to_sec1(key.verifying_key())),
        hostname: "web-01.example.com".to_owned(),
        os: OsInfo {
            id: "ubuntu".to_owned(),
            version_id: "24.04".to_owned(),
        },
        architecture: "x86_64".to_owned(),
    }
}

/// `body` in a request signed with `key`, now and with a new nonce.
pub fn enrollment(key: &SigningKey, body: &EnrollRequest) -> AgentRequest {
    enrollment_of_bytes(key, now(), &serde_json::to_vec(body).unwrap())
}

pub fn enrollment_of_bytes(key: &SigningKey, timestamp: i64, body: &[u8]) -> AgentRequest {
    let parts = SignedParts {
        method: "POST",
        path_and_query: ENROLL,
        timestamp,
        nonce: &new_nonce(),
        host_id: None,
        body,
    };
    AgentRequest::sign(key, Context::Enroll, &parts)
}
