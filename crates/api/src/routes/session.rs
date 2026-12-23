//! `/api/v1/session`: login and logout.

use std::fmt::Write as _;
use std::net::SocketAddr;
use std::time::Duration;

use axum::Json;
use axum::extract::{ConnectInfo, State};
use axum::http::{StatusCode, header};
use axum::response::IntoResponse;
use patchfleet_db::{Actor, LoginUser, Role, TenantId, ThrottleOutcome, UserId, sessions};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use time::OffsetDateTime;

use super::JsonBody;
use crate::authz::Member;
use crate::session::Authorized;
use crate::{ApiError, AppState, csrf, password, session};

const WINDOW: Duration = Duration::from_secs(15 * 60);
/// Failed logins within the window, for one e-mail address and from one client.
const LIMITS: [u32; 2] = [5, 30];

/// Without `Debug`: the password must not reach a log.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Login {
    email: String,
    password: String,
    tenant_id: Option<TenantId>,
}

/// Without `Debug`, for the CSRF token.
#[derive(Serialize)]
struct LoggedIn {
    csrf_token: String,
    #[serde(with = "time::serde::rfc3339")]
    expires_at: OffsetDateTime,
    user: UserBody,
    tenant: TenantBody,
    role: &'static str,
}

#[derive(Serialize)]
struct UserBody {
    id: UserId,
    email: String,
}

#[derive(Serialize)]
struct TenantBody {
    id: TenantId,
    name: String,
}

pub(super) async fn log_in(
    State(state): State<AppState>,
    ConnectInfo(client): ConnectInfo<SocketAddr>,
    JsonBody(login): JsonBody<Login>,
) -> Result<impl IntoResponse, ApiError> {
    if login.email.contains('\0') {
        // PostgreSQL has no such text.
        return Err(ApiError::InvalidRequest("The e-mail address is not valid."));
    }
    // The limit and the look-up use the same spelling. PostgreSQL's lower() can
    // fold more than this one: with the address as it was sent, every such
    // spelling would find the same user and have a limit of its own.
    let email = login.email.to_lowercase();
    let email_key = email_key(&email);
    // No header is trusted to name another client.
    let client_key = format!("addr:{}", client.ip().to_canonical());

    // Counted before the password is checked: attempts made at the same time
    // cannot exceed a limit.
    let keys = [email_key.clone(), client_key.clone()];
    let outcome = state.db.throttle_attempt(&keys, &LIMITS, WINDOW).await?;
    if let ThrottleOutcome::Blocked { retry_after } = outcome {
        return Err(ApiError::RateLimited { retry_after });
    }

    let user = state.db.login_lookup(&email).await?;
    let hash = user.as_ref().map(|user| user.password_hash.clone());
    // Also for an unknown user, so that the time tells nothing.
    let matches = password::verify(login.password, hash).await;
    let user = user
        .filter(|_| matches)
        .ok_or(ApiError::InvalidCredentials)?;
    let chosen = choose_tenant(&user, login.tenant_id);
    if !matches!(chosen, Err(ApiError::InvalidCredentials)) {
        // The password was right, and the answer says so. Otherwise the attempt
        // stays counted, like any that failed.
        state
            .db
            .throttle_forgive(&[email_key], &[client_key])
            .await?;
    }
    let (tenant_id, tenant_name, role) = chosen?;

    let (token, hash) = session::new_token()?;
    let expires_at = (OffsetDateTime::now_utc() + session::LIFETIME).truncate_to_second();
    let mut tx = state.db.begin(tenant_id).await?;
    sessions::create(&mut tx, user.user_id, &hash, expires_at).await?;
    tx.commit().await?;

    let body = LoggedIn {
        csrf_token: csrf::token(&state.session_key, tenant_id, user.user_id, &hash),
        expires_at,
        user: UserBody {
            id: user.user_id,
            email,
        },
        tenant: TenantBody {
            id: tenant_id,
            name: tenant_name,
        },
        role: role.as_str(),
    };
    Ok(([(header::SET_COOKIE, session::cookie(&token))], Json(body)))
}

/// The key of the login limit of an address. A hash: the table of the limits then
/// holds no addresses of people who are not users.
fn email_key(email: &str) -> String {
    let mut key = "email:".to_owned();
    for byte in Sha256::digest(email) {
        // Writing to a `String` cannot fail.
        let _ = write!(key, "{byte:02x}");
    }
    key
}

/// The membership to log in to. `wanted` only selects among the user's own.
fn choose_tenant(
    user: &LoginUser,
    wanted: Option<TenantId>,
) -> Result<(TenantId, String, Role), ApiError> {
    let chosen = match (wanted, user.memberships.as_slice()) {
        (Some(wanted), memberships) => memberships.iter().find(|(id, ..)| *id == wanted),
        (None, []) => None,
        (None, [only]) => Some(only),
        (None, _) => return Err(ApiError::TenantRequired),
    };
    chosen.cloned().ok_or(ApiError::InvalidCredentials)
}

pub(super) async fn log_out(
    State(state): State<AppState>,
    Authorized { session, .. }: Authorized<Member>,
) -> Result<impl IntoResponse, ApiError> {
    let mut tx = state.db.begin(session.tenant_id).await?;
    sessions::delete(&mut tx, session.session_id, Actor::User(session.user_id)).await?;
    tx.commit().await?;
    let cookie = [(header::SET_COOKIE, session::cleared_cookie())];
    Ok((StatusCode::NO_CONTENT, cookie))
}
