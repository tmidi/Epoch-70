//! Keys that sign jobs. Only the signing service and local tools may use this
//! crate; the API must not depend on it.

use std::future::Future;

use p256::ecdsa::signature::Verifier;
use p256::ecdsa::{Signature, VerifyingKey};

mod local;

pub use local::{LocalSigner, LocalSignerError};

/// The key could not sign. It says no more, so that nothing about a key can
/// reach a log.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("signing failed")]
pub struct SignError;

/// A P-256 signing key, held locally or by a key service.
pub trait Signer {
    /// Names the key. Not a secret.
    fn key_id(&self) -> &str;

    /// The public key as an uncompressed SEC1 point.
    fn public_key_sec1(&self) -> [u8; 65];

    /// Signs `message` with ECDSA over its SHA-256. The signature is DER, which
    /// is what KMS returns.
    fn sign(&self, message: &[u8]) -> impl Future<Output = Result<Vec<u8>, SignError>> + Send;
}

/// Checks what every [`Signer`] promises, and panics where it does not hold.
/// For tests.
pub async fn contract_suite<S: Signer>(signer: &S) {
    let Ok(key) = VerifyingKey::from_sec1_bytes(&signer.public_key_sec1()) else {
        panic!("the public key is not a P-256 point");
    };
    assert_eq!(signer.public_key_sec1()[0], 4, "the point is compressed");
    let message: &[u8] = b"patchfleet signer contract";
    let other: &[u8] = b"patchfleet signer contracT";

    let (Ok(signature), Ok(other_signature)) =
        (signer.sign(message).await, signer.sign(other).await)
    else {
        panic!("signing failed");
    };
    let Ok(parsed) = Signature::from_der(&signature) else {
        panic!("the signature is not DER");
    };
    assert!(
        key.verify(message, &parsed).is_ok(),
        "the signature does not verify over the message"
    );
    assert_ne!(
        signature, other_signature,
        "two messages gave one signature"
    );
    assert!(
        key.verify(other, &parsed).is_err(),
        "the signature verifies over an altered message"
    );
}
