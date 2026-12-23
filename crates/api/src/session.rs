//! The session cookie, and the extractor for the routes behind a login.

use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use axum::http::{HeaderMap, header};
use patchfleet_db::{Role, SessionId, TenantId, UserId};
use patchfleet_protocol::encoding::{b64url_decode, b64url_encode};
use rand::TryRng;
use rand::rngs::SysRng;
use sha2::{Digest, Sha256};
use time::Duration;

use crate::authz::{Permission, RolePermissions};
use crate::{ApiError, AppState, csrf};

pub(crate) const LIFETIME: Duration = Duration::hours(12);

/// Browsers accept a cookie with this prefix only when it is `Secure`, has
/// `Path=/` and no `Domain`.
const COOKIE: &str = "__Host-patchfleet_session";

/// The value of a new session's cookie, and the hash to store.
pub(crate) fn new_token() -> Result<(String, [u8; 32]), ApiError> {
    let token = random_bytes()?;
    Ok((b64url_encode(&token), Sha256::digest(token).into()))
}

/// 32 random bytes from the operating system: the secret part of a token.
pub(crate) fn random_bytes() -> Result<[u8; 32], ApiError> {
    let mut bytes = [0; 32];
    SysRng.try_fill_bytes(&mut bytes).map_err(|error| {
        tracing::error!(%error, "the operating system gave no random bytes");
        ApiError::Internal
    })?;
    Ok(bytes)
}

/// The `Set-Cookie` header that starts a session.
pub(crate) fn cookie(token: &str) -> String {
    set_cookie(token, LIFETIME)
}

/// The `Set-Cookie` header that makes the browser forget the session.
pub(crate) fn cleared_cookie() -> String {
    set_cookie("", Duration::ZERO)
}

fn set_cookie(value: &str, max_age: Duration) -> String {
    let max_age = max_age.whole_seconds();
    format!("{COOKIE}={value}; Path=/; Max-Age={max_age}; Secure; HttpOnly; SameSite=Strict")
}

/// The hash of the token in the cookie. `None` also when there are two such
/// cookies: no browser sends that.
fn token_hash(headers: &HeaderMap) -> Option<[u8; 32]> {
    let mut values = headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|header| header.to_str().ok())
        .flat_map(|header| header.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .filter(|(name, _)| *name == COOKIE)
        .map(|(_, value)| value);
    let (Some(value), None) = (values.next(), values.next()) else {
        return None;
    };
    let token: [u8; 32] = b64url_decode(value).ok()?.try_into().ok()?;
    Some(Sha256::digest(token).into())
}

/// Who sends the request. As an argument of a handler it refuses requests without
/// a valid session, and unsafe methods without the session's CSRF token.
#[derive(Clone, Copy, Debug)]
pub struct CurrentSession {
    pub session_id: SessionId,
    pub tenant_id: TenantId,
    pub user_id: UserId,
    /// The role now, not at login.
    pub role: Role,
}

impl CurrentSession {
    /// Call it before anything else in the handler, and take the other extractors
    /// that can fail as a `Result`: then who may not do something learns no more.
    pub fn require(&self, permission: Permission) -> Result<(), ApiError> {
        if self.role.allows(permission) {
            Ok(())
        } else {
            Err(ApiError::Forbidden)
        }
    }
}

impl FromRequestParts<AppState> for CurrentSession {
    type Rejection = ApiError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let hash = token_hash(&parts.headers).ok_or(ApiError::Unauthenticated)?;
        let session = state
            .db
            .session_lookup(&hash)
            .await?
            .ok_or(ApiError::Unauthenticated)?;
        if !parts.method.is_safe() {
            csrf::check(&parts.headers, &state.session_key, &hash)?;
        }
        Ok(CurrentSession {
            session_id: session.session_id,
            tenant_id: session.tenant_id,
            user_id: session.user_id,
            role: session.role,
        })
    }
}
