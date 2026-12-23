//! Signed requests to the server, and what its answers mean.

use std::error::Error;
use std::fmt;

use p256::ecdsa::SigningKey;
use patchfleet_protocol::encoding::b64url_encode;
use patchfleet_protocol::enroll::{CheckinRequest, CheckinResponse};
use patchfleet_protocol::{
    Context, HEADER_HOST, HEADER_NONCE, HEADER_SIGNATURE, HEADER_TIMESTAMP, NONCE_BYTES,
    PROTOCOL_VERSION, SignedParts, sign,
};
use rand::TryRng;
use rand::rngs::SysRng;
use reqwest::header::{CONTENT_TYPE, HeaderName, HeaderValue};
use serde::Deserialize;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::state::{StateDir, StateError};
use crate::transport::{TransportError, Url, check_server_url, endpoint, http_client};

/// The route of the check-in.
const CHECKIN_ROUTE: &str = "/agent/v1/checkin";
/// Far more than any answer of the server holds.
const MAX_ANSWER_BYTES: usize = 64 * 1024;
/// The most of a connection error that is shown.
const MAX_CAUSE_CHARACTERS: usize = 200;

/// Why the server did not do what was asked. What the server wrote is not kept:
/// it must not reach a terminal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Refusal {
    /// `enrollment_token_invalid`.
    #[error("the enrollment token is invalid, expired, used up or revoked")]
    EnrollmentToken,
    /// `agent_auth_failed`. The server does not say which part was wrong.
    #[error(
        "the request was not accepted as authentic: check that this host's clock is within 5 \
         minutes of the server's; if it is, the host may be unknown to the server or revoked"
    )]
    NotAuthentic,
    /// `unsupported_protocol`.
    #[error("the server does not support this agent's protocol version: upgrade one of them")]
    UnsupportedProtocol,
    /// The server knows the public key already.
    #[error("this key is enrolled already")]
    KeyEnrolled,
    /// The body is over the server's limit.
    #[error("the request is too large for the server")]
    TooLarge,
    /// `invalid_request`.
    #[error("the server did not understand the request")]
    InvalidRequest,
    /// No such route.
    #[error("there is no PatchFleet API at this address: check the server URL")]
    WrongUrl,
    /// Redirects are not followed.
    #[error(
        "the server answered with a redirect, which the agent does not follow: check the server URL"
    )]
    Redirect,
    /// The server failed.
    #[error("server error (status {0})")]
    Server(u16),
    /// An answer the API does not give.
    #[error("unexpected answer (status {0})")]
    Unexpected(u16),
}

impl Refusal {
    /// The refusal the API gave: an answer in its error format, with a status and
    /// a code that it documents together. Only this says that the request changed
    /// nothing: anything else may come from something between the agent and the
    /// API, which can have acted on the request.
    pub(crate) fn of_the_api(status: u16, body: &[u8]) -> Option<Self> {
        #[derive(Deserialize)]
        struct Body {
            error: Coded,
        }
        #[derive(Deserialize)]
        struct Coded {
            code: String,
            #[serde(rename = "message")]
            _message: String,
        }
        let code = serde_json::from_slice::<Body>(body).ok()?.error.code;
        Some(match (status, code.as_str()) {
            (401, "enrollment_token_invalid") => Self::EnrollmentToken,
            (401, "agent_auth_failed") => Self::NotAuthentic,
            (400, "unsupported_protocol") => Self::UnsupportedProtocol,
            (400, "invalid_request") => Self::InvalidRequest,
            (409, "conflict") => Self::KeyEnrolled,
            (413, "payload_too_large") => Self::TooLarge,
            (404, "not_found") | (405, "method_not_allowed") => Self::WrongUrl,
            _ => return None,
        })
    }

    /// What an answer that is not a success means: the API's refusal, or else
    /// what the status alone tells.
    pub(crate) fn of(status: u16, body: &[u8]) -> Self {
        Self::of_the_api(status, body).unwrap_or(match status {
            404 | 405 => Self::WrongUrl,
            300..400 => Self::Redirect,
            500.. => Self::Server(status),
            _ => Self::Unexpected(status),
        })
    }
}

/// An answer of the server.
pub(crate) struct Answer {
    pub status: u16,
    pub body: Vec<u8>,
}

/// Why there is no answer.
pub(crate) enum SendError {
    /// No random bytes for the nonce.
    Random,
    /// The request did not leave this host.
    NotSent(String),
    /// The request may have arrived.
    NoAnswer(String),
}

/// Signs `body` for a `POST` to `url` and sends it, once, with the current time
/// and a new nonce.
pub(crate) async fn post_signed(
    http: &reqwest::Client,
    url: Url,
    key: &SigningKey,
    context: Context,
    host_id: Option<Uuid>,
    body: Vec<u8>,
) -> Result<Answer, SendError> {
    let mut request = http
        .post(url)
        .header(CONTENT_TYPE, "application/json")
        .body(body.clone())
        .build()
        .map_err(|error| SendError::NotSent(cause(error)))?;

    let mut nonce = [0; NONCE_BYTES];
    SysRng
        .try_fill_bytes(&mut nonce)
        .map_err(|_| SendError::Random)?;
    // The path and query of the URL that is sent, byte for byte.
    let path_and_query = match request.url().query() {
        Some(query) => format!("{}?{query}", request.url().path()),
        None => request.url().path().to_owned(),
    };
    let parts = SignedParts {
        method: request.method().as_str(),
        path_and_query: &path_and_query,
        timestamp: OffsetDateTime::now_utc().unix_timestamp(),
        nonce: &nonce,
        host_id,
        body: &body,
    };
    let mut headers = vec![
        (HEADER_TIMESTAMP, parts.timestamp.to_string()),
        (HEADER_NONCE, b64url_encode(&nonce)),
        (HEADER_SIGNATURE, b64url_encode(&sign(key, context, &parts))),
    ];
    headers.extend(host_id.map(|id| (HEADER_HOST, id.to_string())));
    for (name, value) in headers {
        // Digits, base64url and a UUID are all valid in a header.
        let value = HeaderValue::from_str(&value).map_err(|_| SendError::Random)?;
        request
            .headers_mut()
            .insert(HeaderName::from_static(name), value);
    }

    let mut response = http.execute(request).await.map_err(|error| {
        if error.is_connect() || error.is_builder() {
            SendError::NotSent(cause(error))
        } else {
            SendError::NoAnswer(cause(error))
        }
    })?;
    let status = response.status().as_u16();
    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| SendError::NoAnswer(cause(error)))?
    {
        // The status still says what happened: the rest is not read.
        if body.len() + chunk.len() > MAX_ANSWER_BYTES {
            body.clear();
            break;
        }
        body.extend_from_slice(&chunk);
    }
    Ok(Answer { status, body })
}

/// The innermost reason of `error`, on one line and without the URL.
fn cause(error: reqwest::Error) -> String {
    if error.is_timeout() {
        return "timed out".to_owned();
    }
    let error = error.without_url();
    let mut innermost: &dyn Error = &error;
    while let Some(source) = innermost.source() {
        innermost = source;
    }
    innermost
        .to_string()
        .chars()
        .filter(|character| !character.is_control())
        .take(MAX_CAUSE_CHARACTERS)
        .collect()
}

/// Why a request of an enrolled host failed.
#[derive(Debug, thiserror::Error)]
pub enum ClientError {
    /// The host is not enrolled, or its state cannot be read.
    #[error(transparent)]
    State(#[from] StateError),
    /// The server URL of the state is not one the agent talks to.
    #[error(transparent)]
    Transport(#[from] TransportError),
    /// The HTTP client could not be set up.
    #[error("cannot set up TLS: {0}")]
    Tls(String),
    /// The operating system gave no random bytes.
    #[error("cannot generate a nonce")]
    Random,
    /// The request did not leave this host.
    #[error("cannot connect to the server: {0}")]
    NotSent(String),
    /// No answer arrived.
    #[error("no answer from the server: {0}")]
    NoAnswer(String),
    /// The server refused.
    #[error("the server refused the request: {0}")]
    Refused(Refusal),
    /// A success without an answer the agent can use.
    #[error("the server's answer cannot be used")]
    Unusable,
}

/// An enrolled host talking to its server.
pub struct AgentClient {
    http: reqwest::Client,
    server: Url,
    key: SigningKey,
    host_id: Uuid,
}

/// Without the key.
impl fmt::Debug for AgentClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AgentClient")
            .field("server", &self.server.as_str())
            .field("host_id", &self.host_id)
            .finish_non_exhaustive()
    }
}

impl AgentClient {
    /// The client of the host that enrolled into `state_dir`. Its server must be
    /// an `https` one.
    pub fn from_state(state_dir: &StateDir) -> Result<Self, ClientError> {
        Self::load(
            state_dir,
            #[cfg(debug_assertions)]
            false,
        )
    }

    /// [`from_state`](Self::from_state) with the explicit setting that lets an
    /// `http` server through. A release build does not have it.
    #[cfg(debug_assertions)]
    pub fn from_state_allowing_insecure_http(state_dir: &StateDir) -> Result<Self, ClientError> {
        Self::load(state_dir, true)
    }

    fn load(
        state_dir: &StateDir,
        #[cfg(debug_assertions)] allow_insecure_http: bool,
    ) -> Result<Self, ClientError> {
        let enrolled = state_dir.load()?;
        let server = check_server_url(
            &enrolled.host.server,
            #[cfg(debug_assertions)]
            allow_insecure_http,
        )?;
        let http = http_client(&server).map_err(|error| ClientError::Tls(error.to_string()))?;
        Ok(AgentClient {
            http,
            server,
            key: enrolled.key,
            host_id: enrolled.host.host_id,
        })
    }

    /// Says that the host is alive.
    pub async fn checkin(&self) -> Result<CheckinResponse, ClientError> {
        let request = CheckinRequest {
            protocol_version: PROTOCOL_VERSION,
        };
        // One number: it cannot fail.
        let body = serde_json::to_vec(&request).map_err(|_| ClientError::Unusable)?;
        let url = endpoint(&self.server, CHECKIN_ROUTE);
        let answer = post_signed(
            &self.http,
            url,
            &self.key,
            Context::Request,
            Some(self.host_id),
            body,
        )
        .await
        .map_err(|error| match error {
            SendError::Random => ClientError::Random,
            SendError::NotSent(cause) => ClientError::NotSent(cause),
            SendError::NoAnswer(cause) => ClientError::NoAnswer(cause),
        })?;
        if answer.status != 200 {
            return Err(ClientError::Refused(Refusal::of(
                answer.status,
                &answer.body,
            )));
        }
        serde_json::from_slice(&answer.body).map_err(|_| ClientError::Unusable)
    }
}
