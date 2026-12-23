//! What a handler answers when it cannot do what was asked.

use std::time::Duration;

use axum::Json;
use axum::extract::rejection::BytesRejection;
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use patchfleet_db::DbError;
use serde_json::json;

/// The body is `{"error":{"code":"...","message":"..."}}`. No message quotes the
/// request.
#[derive(Debug)]
pub enum ApiError {
    /// The message says what is wrong.
    InvalidRequest(&'static str),
    /// The password is right, and the user must say which tenant to enter.
    TenantRequired,
    /// One answer for every reason why a login fails.
    InvalidCredentials,
    /// One answer for every reason why an enrollment token is not valid.
    EnrollmentTokenInvalid,
    /// One answer for every reason why an agent's request is not authentic. The
    /// reason is in the log only.
    AgentAuthFailed,
    /// The agent speaks a version of the protocol that this build does not.
    UnsupportedProtocol,
    /// A host with this public key exists.
    Conflict,
    Unauthenticated,
    CsrfFailed,
    Forbidden,
    /// Also for what belongs to another tenant.
    NotFound,
    MethodNotAllowed,
    PayloadTooLarge,
    UnsupportedMediaType,
    RateLimited {
        retry_after: Duration,
    },
    /// The reason is in the log only.
    Internal,
}

impl ApiError {
    /// Status, code and message.
    fn parts(&self) -> (StatusCode, &'static str, &'static str) {
        match self {
            Self::InvalidRequest(message) => (StatusCode::BAD_REQUEST, "invalid_request", message),
            Self::TenantRequired => (
                StatusCode::BAD_REQUEST,
                "tenant_required",
                "You belong to several tenants: send the tenant_id of one of them.",
            ),
            Self::InvalidCredentials => (
                StatusCode::UNAUTHORIZED,
                "invalid_credentials",
                "The e-mail address or the password is wrong.",
            ),
            Self::EnrollmentTokenInvalid => (
                StatusCode::UNAUTHORIZED,
                "enrollment_token_invalid",
                "The enrollment token is not valid.",
            ),
            Self::AgentAuthFailed => (
                StatusCode::UNAUTHORIZED,
                "agent_auth_failed",
                "The request could not be authenticated.",
            ),
            Self::UnsupportedProtocol => (
                StatusCode::BAD_REQUEST,
                "unsupported_protocol",
                "This server does not support that protocol_version.",
            ),
            Self::Conflict => (
                StatusCode::CONFLICT,
                "conflict",
                "A host with this public key is enrolled already.",
            ),
            Self::Unauthenticated => (
                StatusCode::UNAUTHORIZED,
                "unauthenticated",
                "There is no valid session: log in first.",
            ),
            Self::CsrfFailed => (
                StatusCode::FORBIDDEN,
                "csrf_failed",
                "The X-CSRF-Token header is missing or does not belong to this session.",
            ),
            Self::Forbidden => (
                StatusCode::FORBIDDEN,
                "forbidden",
                "Your role does not allow this.",
            ),
            Self::NotFound => (
                StatusCode::NOT_FOUND,
                "not_found",
                "There is no such thing.",
            ),
            Self::MethodNotAllowed => (
                StatusCode::METHOD_NOT_ALLOWED,
                "method_not_allowed",
                "This path does not support that method.",
            ),
            Self::PayloadTooLarge => (
                StatusCode::PAYLOAD_TOO_LARGE,
                "payload_too_large",
                "The request body is too large.",
            ),
            Self::UnsupportedMediaType => (
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "unsupported_media_type",
                "The Content-Type must be application/json.",
            ),
            Self::RateLimited { .. } => (
                StatusCode::TOO_MANY_REQUESTS,
                "rate_limited",
                "Too many attempts: try again later.",
            ),
            Self::Internal => (
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal",
                "Something went wrong on the server.",
            ),
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let (status, code, message) = self.parts();
        let body = Json(json!({ "error": { "code": code, "message": message } }));
        if let Self::RateLimited { retry_after } = self {
            // Rounded up: a second too early would be refused again.
            let seconds = retry_after.as_secs() + 1;
            return (status, [(header::RETRY_AFTER, seconds)], body).into_response();
        }
        (status, body).into_response()
    }
}

/// Logs the error, which holds no secret, and hides it from the client.
impl From<DbError> for ApiError {
    fn from(error: DbError) -> Self {
        tracing::error!(%error, "a database operation failed");
        Self::Internal
    }
}

/// The body was too large, or did not arrive.
impl From<BytesRejection> for ApiError {
    fn from(rejection: BytesRejection) -> Self {
        if rejection.status() == StatusCode::PAYLOAD_TOO_LARGE {
            Self::PayloadTooLarge
        } else {
            Self::InvalidRequest("The body could not be read.")
        }
    }
}
