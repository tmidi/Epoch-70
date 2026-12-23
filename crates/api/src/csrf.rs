//! The token that proves that a request was made by the dashboard's own page. It
//! is derived from the session, so nothing more is stored.

use axum::http::HeaderMap;
use hmac::{Hmac, KeyInit, Mac};
use patchfleet_protocol::encoding::{b64url_decode, b64url_encode};
use sha2::Sha256;

use crate::ApiError;

const HEADER: &str = "X-CSRF-Token";
const CONTEXT: &[u8] = b"patchfleet-csrf-v1\0";

/// The token of the session that is stored under `session_hash`.
pub(crate) fn token(session_key: &[u8; 32], session_hash: &[u8; 32]) -> String {
    b64url_encode(&mac(session_key, session_hash).finalize().into_bytes())
}

/// Fails unless the request carries that token, once.
pub(crate) fn check(
    headers: &HeaderMap,
    session_key: &[u8; 32],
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
    mac(session_key, session_hash)
        .verify_slice(&sent)
        .map_err(|_| ApiError::CsrfFailed)
}

fn mac(session_key: &[u8; 32], session_hash: &[u8; 32]) -> Hmac<Sha256> {
    // HMAC pads a short key with zeros to the block size. Done here, the key has
    // the one length that cannot be refused.
    let mut block = [0; 64];
    block[..session_key.len()].copy_from_slice(session_key);
    let mut mac = Hmac::<Sha256>::new(&block.into());
    mac.update(CONTEXT);
    mac.update(session_hash);
    mac
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Computed with Python's `hmac` and `hashlib`.
    #[test]
    fn the_token_is_the_hmac_of_the_context_and_the_session_hash() {
        assert_eq!(
            token(&[1; 32], &[2; 32]),
            "yARd5bKa0uCAYSF1CWT9uV2yATrOYeTMtwyoOvofa1c"
        );
    }
}
