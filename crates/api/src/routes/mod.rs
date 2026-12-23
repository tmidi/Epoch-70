//! Every route of the API, and what they share.

mod agent;
mod audit_log;
mod enrollment_tokens;
mod hosts;
mod session;

use std::time::Instant;

use axum::body::Bytes;
use axum::extract::rejection::BytesRejection;
use axum::extract::{DefaultBodyLimit, FromRequest, MatchedPath, Request};
use axum::http::{HeaderMap, header};
use axum::middleware::{self, Next};
use axum::response::Response;
use axum::routing::{delete, get, post};
use axum::{RequestExt, Router};
use serde::de::DeserializeOwned;

use crate::{ApiError, AppState};

/// The largest body of a request under `/api/v1`.
const MAX_BODY_BYTES: usize = 4 * 1024;

/// The largest body of an enrollment.
const MAX_ENROLL_BYTES: usize = 16 * 1024;

/// The largest body of any other request under `/agent/v1`.
const MAX_AGENT_BYTES: usize = 64 * 1024;

/// Every route of the API. Serve it with
/// `into_make_service_with_connect_info::<SocketAddr>()`: the login limits need
/// the client's address.
pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .nest("/api/v1", user_routes())
        .merge(agent_routes())
        .fallback(|| async { ApiError::NotFound })
        .method_not_allowed_fallback(|| async { ApiError::MethodNotAllowed })
        .layer(middleware::from_fn(log_request))
        .with_state(state)
}

/// What the dashboard uses. A new route names its permission in the type of its
/// handler's first argument after `State`, such as
/// `Authorized { session, .. }: Authorized<ReadAuditLog>`: there is no other way to
/// the session. The permissions and the types for them are in `authz`. Then add the
/// route to the tables in `tests/roles.rs` and, if it changes something,
/// `tests/csrf.rs`.
fn user_routes() -> Router<AppState> {
    Router::new()
        .route("/session", post(session::log_in).delete(session::log_out))
        .route(
            "/enrollment-tokens",
            get(enrollment_tokens::list).post(enrollment_tokens::create),
        )
        .route("/enrollment-tokens/{id}", delete(enrollment_tokens::revoke))
        .route("/hosts/{id}/revoke", post(hosts::revoke))
        .route("/audit-log", get(audit_log::list))
        .layer(DefaultBodyLimit::max(MAX_BODY_BYTES))
}

/// What the agents use. Not nested: a nested handler sees a path without the
/// prefix, and the signature covers the whole path. The handler of a new route takes
/// a `VerifiedAgent`, see `agent_auth`.
/// Add a new route to the table `signed_routes` in `tests/agent_requests.rs`.
fn agent_routes() -> Router<AppState> {
    let enrollment = Router::new()
        .route("/agent/v1/enroll", post(agent::enroll))
        .layer(DefaultBodyLimit::max(MAX_ENROLL_BYTES));
    Router::new()
        .route("/agent/v1/checkin", post(agent::check_in))
        .layer(DefaultBodyLimit::max(MAX_AGENT_BYTES))
        .merge(enrollment)
}

/// Logs the matched route, never the path: a path, a header or a body can hold a
/// secret.
async fn log_request(request: Request, next: Next) -> Response {
    let method = request.method().clone();
    let route = request.extensions().get::<MatchedPath>().cloned();
    let started = Instant::now();
    let response = next.run(request).await;
    tracing::info!(
        %method,
        route = route.as_ref().map_or("none", MatchedPath::as_str),
        status = response.status().as_u16(),
        duration_ms = started.elapsed().as_millis(),
        "request"
    );
    response
}

/// A body that must be sent as `application/json`, which a form on another site
/// cannot do.
struct JsonBody<T>(T);

impl<S: Send + Sync, T: DeserializeOwned> FromRequest<S> for JsonBody<T> {
    type Rejection = ApiError;

    async fn from_request(request: Request, _: &S) -> Result<Self, Self::Rejection> {
        if !is_json(request.headers()) {
            return Err(ApiError::UnsupportedMediaType);
        }
        let body: Result<Bytes, BytesRejection> = request.extract().await;
        // The parser's message is dropped: it can quote a password.
        serde_json::from_slice(&body?)
            .map(JsonBody)
            .map_err(|_| ApiError::InvalidRequest("The body is not the JSON this route takes."))
    }
}

fn is_json(headers: &HeaderMap) -> bool {
    headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .is_some_and(|kind| kind.trim().eq_ignore_ascii_case("application/json"))
}
