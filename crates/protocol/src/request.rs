//! The signed form of an agent request.

use p256::ecdsa::signature::{Signer, Verifier};
use p256::ecdsa::{Signature, SigningKey, VerifyingKey};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::encoding::b64url_encode;

/// How far a request's timestamp may be from the server's clock, in seconds.
pub const MAX_CLOCK_SKEW_SECONDS: i64 = 300;
/// The length of a request's nonce.
pub const NONCE_BYTES: usize = 16;
/// The length of a request signature, `r` followed by `s`.
const SIGNATURE_BYTES: usize = 64;

/// What a signature is for. A signature made for one does not verify for another.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Context {
    /// A request from an enrolled host.
    Request,
    /// The request that enrolls a host.
    Enroll,
}

impl Context {
    fn prefix(self) -> &'static [u8] {
        match self {
            Self::Request => b"patchfleet-request-v1\0",
            Self::Enroll => b"patchfleet-enroll-v1\0",
        }
    }
}

/// The parts of a request that its signature covers.
#[derive(Debug, Clone, Copy)]
pub struct SignedParts<'a> {
    /// The HTTP method, signed in upper case.
    pub method: &'a str,
    /// The path and the query exactly as sent.
    pub path_and_query: &'a str,
    /// The time of the request in Unix seconds.
    pub timestamp: i64,
    /// A value the host never uses twice.
    pub nonce: &'a [u8],
    /// The host ID, or `None` when the host is enrolling.
    pub host_id: Option<Uuid>,
    /// The body exactly as sent.
    pub body: &'a [u8],
}

/// Why a signature was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum VerifyError {
    /// The signature is not 64 bytes.
    #[error("the signature is not 64 bytes")]
    Length,
    /// The signature has the high-S form, which is never produced.
    #[error("the signature has a high S value")]
    HighS,
    /// The signature does not match the request and the key.
    #[error("the signature does not verify")]
    Invalid,
}

/// The bytes that are signed: the context, then these lines joined by `\n`:
/// method, path and query, timestamp, nonce as base64url, host ID (empty when
/// there is none) and the SHA-256 of the body in hex.
///
/// An HTTP method and request target cannot hold a line break, and the other
/// lines have fixed alphabets, so two different requests never share these bytes.
pub fn signing_input(context: Context, parts: &SignedParts) -> Vec<u8> {
    let host_id = parts.host_id.map(|id| id.to_string()).unwrap_or_default();
    let body_hash: String = Sha256::digest(parts.body)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let lines = [
        &parts.method.to_ascii_uppercase(),
        parts.path_and_query,
        &parts.timestamp.to_string(),
        &b64url_encode(parts.nonce),
        &host_id,
        &body_hash,
    ]
    .join("\n");
    [context.prefix(), lines.as_bytes()].concat()
}

/// Signs a request. The result is `r` followed by `s`, with a low `s`.
pub fn sign(key: &SigningKey, context: Context, parts: &SignedParts) -> [u8; 64] {
    let signature: Signature = key.sign(&signing_input(context, parts));
    signature.normalize_s().to_bytes().into()
}

/// Checks a signature made by [`sign`].
///
/// A high-S signature is refused here: the P-256 verifier accepts it, which
/// would give every request a second valid signature.
pub fn verify(
    key: &VerifyingKey,
    context: Context,
    parts: &SignedParts,
    signature: &[u8],
) -> Result<(), VerifyError> {
    if signature.len() != SIGNATURE_BYTES {
        return Err(VerifyError::Length);
    }
    let signature = Signature::from_slice(signature).map_err(|_| VerifyError::Invalid)?;
    if signature.normalize_s() != signature {
        return Err(VerifyError::HighS);
    }
    key.verify(&signing_input(context, parts), &signature)
        .map_err(|_| VerifyError::Invalid)
}

/// True when `timestamp` is at most [`MAX_CLOCK_SKEW_SECONDS`] from `now`.
pub fn timestamp_in_window(timestamp: i64, now: i64) -> bool {
    timestamp.abs_diff(now) <= MAX_CLOCK_SKEW_SECONDS.unsigned_abs()
}

#[cfg(test)]
mod tests {
    use p256::ecdsa::signature::Verifier;
    use p256::ecdsa::{Signature, SigningKey};
    use uuid::Uuid;

    use super::*;

    const HOST: Uuid = Uuid::from_u128(0x0190163d_8694_739b_aea5_966c26f8ad91);
    const NONCE: [u8; NONCE_BYTES] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15];

    fn key(byte: u8) -> SigningKey {
        SigningKey::from_slice(&[byte; 32]).unwrap()
    }

    fn parts() -> SignedParts<'static> {
        SignedParts {
            method: "POST",
            path_and_query: "/agent/v1/checkin?a=1&b=2",
            timestamp: 1_800_000_000,
            nonce: &NONCE,
            host_id: Some(HOST),
            body: b"abc",
        }
    }

    /// Signs `parts()` and verifies the signature over `changed`.
    fn verify_changed(changed: SignedParts) -> Result<(), VerifyError> {
        let key = key(7);
        let signature = sign(&key, Context::Request, &parts());
        verify(key.verifying_key(), Context::Request, &changed, &signature)
    }

    fn assert_breaks(changed: SignedParts) {
        assert_eq!(verify_changed(changed), Err(VerifyError::Invalid));
    }

    #[test]
    fn a_signature_verifies_over_the_same_parts() {
        assert_eq!(verify_changed(parts()), Ok(()));
    }

    #[test]
    fn changing_the_method_breaks_the_signature() {
        assert_breaks(SignedParts {
            method: "PUT",
            ..parts()
        });
    }

    #[test]
    fn changing_the_path_breaks_the_signature() {
        assert_breaks(SignedParts {
            path_and_query: "/agent/v1/checkout?a=1&b=2",
            ..parts()
        });
    }

    #[test]
    fn changing_the_query_breaks_the_signature() {
        // The same parameters in another order.
        assert_breaks(SignedParts {
            path_and_query: "/agent/v1/checkin?b=2&a=1",
            ..parts()
        });
    }

    #[test]
    fn changing_the_timestamp_breaks_the_signature() {
        assert_breaks(SignedParts {
            timestamp: 1_800_000_001,
            ..parts()
        });
    }

    #[test]
    fn changing_the_nonce_breaks_the_signature() {
        assert_breaks(SignedParts {
            nonce: &[9; NONCE_BYTES],
            ..parts()
        });
    }

    #[test]
    fn changing_the_host_breaks_the_signature() {
        assert_breaks(SignedParts {
            host_id: Some(Uuid::from_u128(1)),
            ..parts()
        });
        assert_breaks(SignedParts {
            host_id: None,
            ..parts()
        });
    }

    #[test]
    fn changing_the_body_breaks_the_signature() {
        assert_breaks(SignedParts {
            body: b"abd",
            ..parts()
        });
    }

    #[test]
    fn a_request_signature_does_not_verify_as_an_enrollment() {
        let key = key(7);
        for (signed_as, verified_as) in [
            (Context::Request, Context::Enroll),
            (Context::Enroll, Context::Request),
        ] {
            let signature = sign(&key, signed_as, &parts());
            assert_eq!(
                verify(key.verifying_key(), verified_as, &parts(), &signature),
                Err(VerifyError::Invalid)
            );
        }
    }

    #[test]
    fn the_signing_input_matches_a_fixed_vector() {
        // These bytes are the protocol. Enrolled agents depend on them.
        let request: &[u8] = b"patchfleet-request-v1\0\
            POST\n\
            /agent/v1/checkin?a=1&b=2\n\
            1800000000\n\
            AAECAwQFBgcICQoLDA0ODw\n\
            0190163d-8694-739b-aea5-966c26f8ad91\n\
            ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        let lower_case_method = SignedParts {
            method: "post",
            ..parts()
        };
        assert_eq!(signing_input(Context::Request, &lower_case_method), request);

        let enroll: &[u8] = b"patchfleet-enroll-v1\0\
            POST\n\
            /agent/v1/enroll\n\
            -1\n\
            AAECAwQFBgcICQoLDA0ODw\n\
            \n\
            e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
        let parts = SignedParts {
            method: "POST",
            path_and_query: "/agent/v1/enroll",
            timestamp: -1,
            nonce: &NONCE,
            host_id: None,
            body: b"",
        };
        assert_eq!(signing_input(Context::Enroll, &parts), enroll);
    }

    #[test]
    fn a_signature_of_the_wrong_length_is_refused() {
        let key = key(7);
        let signature = sign(&key, Context::Request, &parts());
        let longer = [signature.as_slice(), &[0]].concat();
        for wrong in [&[][..], &signature[..63], &longer] {
            assert_eq!(
                verify(key.verifying_key(), Context::Request, &parts(), wrong),
                Err(VerifyError::Length)
            );
        }
    }

    #[test]
    fn a_signature_of_zeros_is_refused() {
        assert_eq!(
            verify(key(7).verifying_key(), Context::Request, &parts(), &[0; 64]),
            Err(VerifyError::Invalid)
        );
    }

    #[test]
    fn a_signature_by_another_key_is_refused() {
        let signature = sign(&key(8), Context::Request, &parts());
        assert_eq!(
            verify(
                key(7).verifying_key(),
                Context::Request,
                &parts(),
                &signature
            ),
            Err(VerifyError::Invalid)
        );
    }

    #[test]
    fn signatures_are_always_low_s() {
        let key = key(7);
        // About half of these would be high-S without normalisation.
        for timestamp in 0..64 {
            let parts = SignedParts {
                timestamp,
                ..parts()
            };
            let signature = Signature::from_slice(&sign(&key, Context::Request, &parts)).unwrap();
            assert_eq!(signature.normalize_s(), signature);
        }
    }

    #[test]
    fn the_high_s_twin_of_a_signature_is_refused() {
        let key = key(7);
        let low = Signature::from_slice(&sign(&key, Context::Request, &parts())).unwrap();
        let (r, s) = low.split_scalars();
        let high = Signature::from_scalars(r, -s).unwrap();
        // The twin is a valid ECDSA signature: only our own check refuses it.
        let input = signing_input(Context::Request, &parts());
        assert!(key.verifying_key().verify(&input, &high).is_ok());
        assert_eq!(
            verify(
                key.verifying_key(),
                Context::Request,
                &parts(),
                &high.to_bytes()
            ),
            Err(VerifyError::HighS)
        );
    }

    #[test]
    fn timestamps_300_seconds_off_pass_and_301_fail() {
        let now = 1_800_000_000;
        assert!(timestamp_in_window(now, now));
        assert!(timestamp_in_window(now - 300, now));
        assert!(timestamp_in_window(now + 300, now));
        assert!(!timestamp_in_window(now - 301, now));
        assert!(!timestamp_in_window(now + 301, now));
    }

    #[test]
    fn extreme_timestamps_do_not_overflow() {
        for (timestamp, now) in [
            (i64::MIN, 1_800_000_000),
            (i64::MAX, 1_800_000_000),
            (i64::MIN, i64::MAX),
            (i64::MAX, i64::MIN),
            (i64::MAX, -1),
        ] {
            assert!(!timestamp_in_window(timestamp, now), "{timestamp} {now}");
        }
        assert!(timestamp_in_window(i64::MIN, i64::MIN));
    }
}
