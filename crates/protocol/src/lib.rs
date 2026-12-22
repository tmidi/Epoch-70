//! Message types, signing, verification and version numbers, shared by the API
//! and the agent so that both sides sign and verify exactly the same bytes.

pub mod encoding;
pub mod enroll;
mod request;

pub use encoding::{PublicKeyError, public_key_from_sec1, public_key_to_sec1};
pub use request::{
    Context, MAX_CLOCK_SKEW_SECONDS, NONCE_BYTES, SignedParts, VerifyError, sign, signing_input,
    timestamp_in_window, verify,
};

/// The protocol version this build speaks.
pub const PROTOCOL_VERSION: u32 = 1;
/// The protocol versions the API accepts.
pub const SUPPORTED_PROTOCOL_VERSIONS: &[u32] = &[1];

/// Header carrying the host ID.
pub const HEADER_HOST: &str = "x-patchfleet-host";
/// Header carrying the request time in Unix seconds.
pub const HEADER_TIMESTAMP: &str = "x-patchfleet-timestamp";
/// Header carrying the request's nonce as base64url.
pub const HEADER_NONCE: &str = "x-patchfleet-nonce";
/// Header carrying the signature as base64url.
pub const HEADER_SIGNATURE: &str = "x-patchfleet-signature";
