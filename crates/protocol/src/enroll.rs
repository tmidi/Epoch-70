//! The bodies of enrollment and check-in.
//!
//! Public keys are uncompressed SEC1 points as base64url. Times are Unix seconds.

use std::fmt;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// The longest hostname DNS allows.
const MAX_HOSTNAME: usize = 253;
/// `os-release` sets no limit: the same as for the hostname.
const MAX_VERSION_ID: usize = MAX_HOSTNAME;
/// Longer than any token the API issues.
const MAX_TOKEN: usize = 128;
const OS_IDS: [&str; 2] = ["ubuntu", "debian"];
const ARCHITECTURES: [&str; 2] = ["x86_64", "aarch64"];

/// Sent by a host to enroll, signed with the key it names.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnrollRequest {
    /// The protocol version the agent speaks.
    pub protocol_version: u32,
    /// The enrollment token. A secret.
    pub token: String,
    /// The host's new public key.
    pub public_key: String,
    /// The host's name.
    pub hostname: String,
    /// The host's operating system.
    pub os: OsInfo,
    /// The host's CPU architecture.
    pub architecture: String,
}

/// The operating system, as `/etc/os-release` names it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OsInfo {
    /// `ID`.
    pub id: String,
    /// `VERSION_ID`.
    pub version_id: String,
}

/// The field of an [`EnrollRequest`] that is not acceptable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ValidationError {
    /// Not 1 to 253 characters of `[A-Za-z0-9.-]`.
    #[error("hostname must be 1 to 253 letters, digits, dots and hyphens")]
    Hostname,
    /// Not a supported distribution.
    #[error("os.id must be `ubuntu` or `debian`")]
    OsId,
    /// Not 1 to 253 characters of `[A-Za-z0-9._-]`.
    #[error("os.version_id must be 1 to 253 letters, digits, dots, underscores and hyphens")]
    OsVersionId,
    /// Not a supported architecture.
    #[error("architecture must be `x86_64` or `aarch64`")]
    Architecture,
    /// Too long to be a token.
    #[error("token is too long")]
    Token,
}

impl EnrollRequest {
    /// Checks the fields that have a limited form.
    pub fn validate(&self) -> Result<(), ValidationError> {
        let hostname_byte = |byte: u8| byte.is_ascii_alphanumeric() || b".-".contains(&byte);
        if !(1..=MAX_HOSTNAME).contains(&self.hostname.len())
            || !self.hostname.bytes().all(hostname_byte)
        {
            return Err(ValidationError::Hostname);
        }
        if !OS_IDS.contains(&self.os.id.as_str()) {
            return Err(ValidationError::OsId);
        }
        // What os-release(5) allows, and capital letters.
        let version_byte = |byte: u8| byte.is_ascii_alphanumeric() || b"._-".contains(&byte);
        if !(1..=MAX_VERSION_ID).contains(&self.os.version_id.len())
            || !self.os.version_id.bytes().all(version_byte)
        {
            return Err(ValidationError::OsVersionId);
        }
        if !ARCHITECTURES.contains(&self.architecture.as_str()) {
            return Err(ValidationError::Architecture);
        }
        if self.token.len() > MAX_TOKEN {
            return Err(ValidationError::Token);
        }
        Ok(())
    }
}

impl fmt::Debug for EnrollRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EnrollRequest")
            .field("protocol_version", &self.protocol_version)
            .field("token", &"[redacted]")
            .field("public_key", &self.public_key)
            .field("hostname", &self.hostname)
            .field("os", &self.os)
            .field("architecture", &self.architecture)
            .finish()
    }
}

/// The answer to a successful enrollment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnrollResponse {
    /// The ID the host signs its requests with.
    pub host_id: Uuid,
    /// The tenant the host belongs to.
    pub tenant_id: Uuid,
    /// The key that signs this tenant's jobs.
    pub job_signing_key: JobSigningKey,
    /// The server's clock.
    pub server_time: i64,
}

/// A tenant's public job-signing key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JobSigningKey {
    /// The key's ID.
    pub id: Uuid,
    /// The public key.
    pub public_key: String,
}

/// Sent by an enrolled host to say it is alive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckinRequest {
    /// The protocol version the agent speaks.
    pub protocol_version: u32,
}

/// The answer to a check-in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckinResponse {
    /// The server's clock.
    pub server_time: i64,
    /// The protocol version the server speaks.
    pub protocol_version: u32,
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: &str = "pfe_do-not-print-me";

    fn request() -> EnrollRequest {
        EnrollRequest {
            protocol_version: 1,
            token: TOKEN.to_owned(),
            public_key: "key".to_owned(),
            hostname: "web-01.example.com".to_owned(),
            os: OsInfo {
                id: "ubuntu".to_owned(),
                version_id: "24.04".to_owned(),
            },
            architecture: "x86_64".to_owned(),
        }
    }

    #[test]
    fn a_valid_enroll_request_passes() {
        assert_eq!(request().validate(), Ok(()));
        let other = EnrollRequest {
            hostname: "a".repeat(253),
            token: "t".repeat(128),
            os: OsInfo {
                id: "debian".to_owned(),
                version_id: "13_a-b.c".repeat(253 / 8),
            },
            architecture: "aarch64".to_owned(),
            ..request()
        };
        assert_eq!(other.validate(), Ok(()));
    }

    #[test]
    fn hostnames_with_shell_or_path_characters_are_refused() {
        let too_long = "a".repeat(254);
        for hostname in [
            "", &too_long, "a b", "a;reboot", "$(id)", "`id`", "a|b", "a&b", "a/b", "..\\b",
            "a\nb", "a\0b", "a_b", "héllo",
        ] {
            let request = EnrollRequest {
                hostname: hostname.to_owned(),
                ..request()
            };
            assert_eq!(
                request.validate(),
                Err(ValidationError::Hostname),
                "{hostname:?}"
            );
        }
    }

    #[test]
    fn other_fields_outside_their_set_are_refused() {
        let mut os = request();
        os.os.id = "fedora".to_owned();
        assert_eq!(os.validate(), Err(ValidationError::OsId));
        let too_long = "1".repeat(254);
        for version_id in ["", &too_long, "24.04 LTS", "24.04\n", "24\0", "Ä", "$(id)"] {
            let mut os = request();
            os.os.version_id = version_id.to_owned();
            assert_eq!(
                os.validate(),
                Err(ValidationError::OsVersionId),
                "{version_id:?}"
            );
        }
        let architecture = EnrollRequest {
            architecture: "riscv64".to_owned(),
            ..request()
        };
        assert_eq!(architecture.validate(), Err(ValidationError::Architecture));
        let token = EnrollRequest {
            token: "t".repeat(129),
            ..request()
        };
        assert_eq!(token.validate(), Err(ValidationError::Token));
    }

    #[test]
    fn an_enroll_request_with_an_unknown_field_is_refused() {
        let good = serde_json::to_value(request()).unwrap();
        assert!(serde_json::from_value::<EnrollRequest>(good.clone()).is_ok());

        let mut top = good.clone();
        top["extra"] = 1.into();
        assert!(serde_json::from_value::<EnrollRequest>(top).is_err());
        let mut nested = good;
        nested["os"]["extra"] = 1.into();
        assert!(serde_json::from_value::<EnrollRequest>(nested).is_err());
    }

    #[test]
    fn a_checkin_request_with_an_unknown_field_is_refused() {
        assert!(serde_json::from_str::<CheckinRequest>(r#"{"protocol_version":1}"#).is_ok());
        assert!(serde_json::from_str::<CheckinRequest>(r#"{"protocol_version":1,"x":1}"#).is_err());
    }

    #[test]
    fn debug_output_never_shows_the_token() {
        let request = request();
        for text in [format!("{request:?}"), format!("{request:#?}")] {
            assert!(!text.contains(TOKEN), "{text}");
            assert!(!text.contains("do-not-print"), "{text}");
            assert!(text.contains("web-01.example.com"), "{text}");
        }
    }
}
