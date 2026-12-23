//! The token that proves that a request was made by the dashboard's own page. It
//! is derived from the session, so nothing more is stored. It is bound to the user
//! and the tenant as well: whoever can write the `sessions` table could otherwise
//! turn a session of their own, token included, into another member's.

use axum::http::HeaderMap;
use hmac::{Hmac, KeyInit, Mac};
use patchfleet_db::{TenantId, UserId};
use patchfleet_protocol::encoding::{b64url_decode, b64url_encode};
use sha2::Sha256;

use crate::ApiError;

const HEADER: &str = "X-CSRF-Token";
const CONTEXT: &[u8] = b"patchfleet-csrf-v1\0";

/// The token of `user`'s session in `tenant` that is stored under `session_hash`.
pub(crate) fn token(
    session_key: &[u8; 32],
    tenant: TenantId,
    user: UserId,
    session_hash: &[u8; 32],
) -> String {
    let mac = mac(session_key, tenant, user, session_hash);
    b64url_encode(&mac.finalize().into_bytes())
}

/// Fails unless the request carries that token, once.
pub(crate) fn check(
    headers: &HeaderMap,
    session_key: &[u8; 32],
    tenant: TenantId,
    user: UserId,
    session_hash: &[u8; 32],
) -> Result<(), ApiError> {
    let mut values = headers.get_all(HEADER).iter();
    let (Some(value), None) = (values.next(), values.next()) else {
        return Err(ApiError::CsrfFailed);
    };
    let sent = value
        .to_str()
        .ok()
        .and_then(|text| b64url_decode(text).ok())
        .ok_or(ApiError::CsrfFailed)?;
    // In constant time.
    mac(session_key, tenant, user, session_hash)
        .verify_slice(&sent)
        .map_err(|_| ApiError::CsrfFailed)
}

fn mac(
    session_key: &[u8; 32],
    tenant: TenantId,
    user: UserId,
    session_hash: &[u8; 32],
) -> Hmac<Sha256> {
    // HMAC pads a short key with zeros to the block size. Done here, the key has
    // the one length that cannot be refused.
    let mut block = [0; 64];
    block[..session_key.len()].copy_from_slice(session_key);
    let mut mac = Hmac::<Sha256>::new(&block.into());
    // Every part has a fixed length, so none can run into the next.
    mac.update(CONTEXT);
    mac.update(tenant.0.as_bytes());
    mac.update(user.0.as_bytes());
    mac.update(session_hash);
    mac
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Computed with Python's `hmac` and `hashlib`, from the context, 16 bytes of 3,
    /// 16 of 4 and 32 of 2.
    #[test]
    fn the_token_is_the_hmac_of_context_tenant_user_and_session_hash() {
        let tenant = TenantId("03030303-0303-0303-0303-030303030303".parse().unwrap());
        let user = UserId("04040404-0404-0404-0404-040404040404".parse().unwrap());
        assert_eq!(
            token(&[1; 32], tenant, user, &[2; 32]),
            "9MBr1c482UqKlc_uzBjRe5EGvdcvXEfxFNM2OegxRUI"
        );
    }
}
