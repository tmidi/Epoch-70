//! base64url and the encoding of public keys.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use p256::ecdsa::VerifyingKey;

/// The length of an uncompressed SEC1 P-256 point.
const SEC1_BYTES: usize = 65;
/// The first byte of an uncompressed SEC1 point.
const SEC1_UNCOMPRESSED: u8 = 0x04;

/// The text is not canonical unpadded base64url.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("not unpadded base64url")]
pub struct DecodeError;

/// The bytes are not an uncompressed P-256 public key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("not an uncompressed P-256 public key")]
pub struct PublicKeyError;

/// Encodes as base64url without padding.
pub fn b64url_encode(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

/// Decodes base64url, accepting only the one spelling [`b64url_encode`] writes:
/// no padding, no other characters and no stray trailing bits.
pub fn b64url_decode(text: &str) -> Result<Vec<u8>, DecodeError> {
    URL_SAFE_NO_PAD.decode(text).map_err(|_| DecodeError)
}

/// The key as an uncompressed SEC1 point.
pub fn public_key_to_sec1(key: &VerifyingKey) -> [u8; 65] {
    let mut bytes = [0; SEC1_BYTES];
    bytes.copy_from_slice(key.to_sec1_point(false).as_bytes());
    bytes
}

/// Reads an uncompressed SEC1 point. Compressed points are refused.
pub fn public_key_from_sec1(bytes: &[u8]) -> Result<VerifyingKey, PublicKeyError> {
    if bytes.len() != SEC1_BYTES || bytes[0] != SEC1_UNCOMPRESSED {
        return Err(PublicKeyError);
    }
    VerifyingKey::from_sec1_bytes(bytes).map_err(|_| PublicKeyError)
}

#[cfg(test)]
mod tests {
    use p256::ecdsa::SigningKey;

    use super::*;

    #[test]
    fn base64url_round_trips_without_padding() {
        assert_eq!(b64url_encode(&[0xfb, 0xff]), "-_8");
        assert_eq!(b64url_decode("-_8"), Ok(vec![0xfb, 0xff]));
        assert_eq!(b64url_decode(""), Ok(Vec::new()));
    }

    #[test]
    fn base64url_with_padding_or_stray_bits_is_refused() {
        assert_eq!(b64url_decode("AA"), Ok(vec![0]));
        for refused in [
            "AA==", // padding
            "AA=",  // partial padding
            "AB",   // non-zero trailing bits
            "-_9",  // non-zero trailing bits
            "A",    // impossible length
            "+/8",  // the standard alphabet
            "AA\n", // white space
            " AA",
        ] {
            assert_eq!(b64url_decode(refused), Err(DecodeError), "{refused:?}");
        }
    }

    #[test]
    fn a_public_key_round_trips_uncompressed() {
        let key = *SigningKey::from_slice(&[7; 32]).unwrap().verifying_key();
        let bytes = public_key_to_sec1(&key);
        assert_eq!(bytes[0], 4);
        assert_eq!(public_key_from_sec1(&bytes), Ok(key));
    }

    #[test]
    fn a_compressed_public_key_is_refused() {
        let key = *SigningKey::from_slice(&[7; 32]).unwrap().verifying_key();
        let compressed = key.to_sec1_point(true);
        assert_eq!(compressed.as_bytes().len(), 33);
        assert_eq!(
            public_key_from_sec1(compressed.as_bytes()),
            Err(PublicKeyError)
        );
    }

    #[test]
    fn bytes_that_are_not_a_point_are_refused() {
        let mut off_curve = [1; 65];
        off_curve[0] = 4;
        for refused in [&[][..], &[0], &[4; 64], &off_curve] {
            assert_eq!(public_key_from_sec1(refused), Err(PublicKeyError));
        }
    }
}
