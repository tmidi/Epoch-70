//! Makes this host known to a server.

use std::fs;

use p256::ecdsa::{SigningKey, VerifyingKey};
use p256::elliptic_curve::Generate;
use p256::elliptic_curve::pkcs8::{EncodePrivateKey, EncodePublicKey, LineEnding};
use patchfleet_protocol::encoding::{b64url_decode, b64url_encode};
use patchfleet_protocol::enroll::{EnrollRequest, EnrollResponse, OsInfo, ValidationError};
use patchfleet_protocol::{Context, PROTOCOL_VERSION, public_key_from_sec1, public_key_to_sec1};
use uuid::Uuid;

use crate::client::{Refusal, SendError, post_signed};
use crate::state::{HostRecord, NewState, StateDir, StateError};
use crate::transport::{Url, endpoint, http_client};

/// The route of the enrollment.
const ENROLL_ROUTE: &str = "/agent/v1/enroll";
/// The only answer that says the host was enrolled.
const CREATED: u16 = 201;

/// Where Linux tells the host's name.
const HOSTNAME_FILE: &str = "/proc/sys/kernel/hostname";
/// Where a distribution names itself.
const OS_RELEASE_FILE: &str = "/etc/os-release";
/// The longest value of `os-release` that the server takes.
const MAX_OS_VALUE: usize = 253;

/// Why the host was not enrolled. No variant holds the token, the key or what the
/// server wrote. Whatever it is, no key is kept.
#[derive(Debug, thiserror::Error)]
pub enum EnrollError {
    /// The state directory cannot take an enrollment.
    #[error(transparent)]
    State(#[from] StateError),
    /// Something about this host or the token is not what the server takes.
    #[error("cannot enroll: {0}")]
    Invalid(#[from] ValidationError),
    /// The operating system gave no random bytes, or the key could not be encoded.
    #[error("cannot generate a key")]
    Key,
    /// The HTTP client could not be set up.
    #[error("cannot set up TLS: {0}")]
    Tls(String),
    /// The request did not leave this host.
    #[error("cannot connect to the server, nothing was sent: {0}")]
    NotSent(String),
    /// The request may have reached the server, and no `201` was read.
    #[error(
        "no confirmation from the server ({0}): enrollment may or may not have happened, and the \
         new key was discarded; run `enroll` again (with a new token if this one is single-use); \
         an administrator can revoke the host that may have been created"
    )]
    Unconfirmed(String),
    /// The server refused.
    #[error("the server refused the enrollment: {0}")]
    Refused(Refusal),
    /// A `201` without an answer the agent can use.
    #[error(
        "the server enrolled this host but its answer cannot be used, and the new key was \
         discarded; an administrator should revoke the new host before you run `enroll` again \
         with a new token"
    )]
    Unusable,
    /// Enrolled, but the state could not be written.
    #[error(
        "the server enrolled this host as {host_id}, but {source}; the new key was discarded and \
         an administrator should revoke that host"
    )]
    NotStored {
        /// The host the server created.
        host_id: Uuid,
        /// Why nothing could be kept.
        source: StateError,
    },
}

/// Enrolls this host with `server`, a URL that
/// [`check_server_url`](crate::transport::check_server_url) passed, and keeps the
/// result in `state_dir`.
///
/// The key is generated here and only its public half is sent. It is written only
/// after the server answered `201`.
pub async fn enroll(
    server: &Url,
    token: &str,
    state_dir: &StateDir,
    identity: HostIdentity,
) -> Result<EnrollResponse, EnrollError> {
    state_dir.ensure_unenrolled()?;
    state_dir.prepare()?;
    let key = SigningKey::try_generate().map_err(|_| EnrollError::Key)?;
    let request = EnrollRequest {
        protocol_version: PROTOCOL_VERSION,
        token: token.to_owned(),
        public_key: b64url_encode(&public_key_to_sec1(key.verifying_key())),
        hostname: identity.hostname,
        os: identity.os,
        architecture: identity.architecture,
    };
    request.validate()?;
    // Encoded once: these bytes are signed and these are sent. Text and numbers
    // only, so it cannot fail.
    let body = serde_json::to_vec(&request).map_err(|_| EnrollError::Key)?;

    let http = http_client(server).map_err(|error| EnrollError::Tls(error.to_string()))?;
    let url = endpoint(server, ENROLL_ROUTE);
    let answer = post_signed(&http, url, &key, Context::Enroll, None, body)
        .await
        .map_err(|error| match error {
            SendError::Random => EnrollError::Key,
            SendError::NotSent(cause) => EnrollError::NotSent(cause),
            SendError::NoAnswer(cause) => EnrollError::Unconfirmed(cause),
        })?;
    match answer.status {
        CREATED => {}
        // A refusal says that nothing happened.
        status @ 300..500 => {
            return Err(EnrollError::Refused(Refusal::of(status, &answer.body)));
        }
        status @ 500.. => {
            return Err(EnrollError::Unconfirmed(
                Refusal::Server(status).to_string(),
            ));
        }
        status => {
            return Err(EnrollError::Unconfirmed(
                Refusal::Unexpected(status).to_string(),
            ));
        }
    }
    let enrolled: EnrollResponse =
        serde_json::from_slice(&answer.body).map_err(|_| EnrollError::Unusable)?;
    store(state_dir, server, &key, &enrolled)?;
    Ok(enrolled)
}

/// Writes what an enrolled host keeps.
fn store(
    state_dir: &StateDir,
    server: &Url,
    key: &SigningKey,
    enrolled: &EnrollResponse,
) -> Result<(), EnrollError> {
    // Only a key that jobs can be checked with is kept.
    let tenant_key: VerifyingKey = b64url_decode(&enrolled.job_signing_key.public_key)
        .ok()
        .and_then(|bytes| public_key_from_sec1(&bytes).ok())
        .ok_or(EnrollError::Unusable)?;
    let tenant_key_pem = tenant_key
        .to_public_key_pem(LineEnding::LF)
        .map_err(|_| EnrollError::Unusable)?;
    let key_pem = key
        .to_pkcs8_pem(LineEnding::LF)
        .map_err(|_| EnrollError::Key)?;
    let host = HostRecord {
        host_id: enrolled.host_id,
        tenant_id: enrolled.tenant_id,
        server: server.to_string(),
    };
    state_dir
        .write(&NewState {
            key_pem: &key_pem,
            host: &host,
            tenant_key_pem: &tenant_key_pem,
        })
        .map_err(|source| EnrollError::NotStored {
            host_id: enrolled.host_id,
            source,
        })
}

/// Why this host cannot say what it is.
#[derive(Debug, thiserror::Error)]
pub enum IdentityError {
    /// A file could not be read.
    #[error("cannot read {path}: {source}")]
    Read {
        /// The file.
        path: &'static str,
        /// What the operating system reported.
        source: std::io::Error,
    },
    /// `os-release` has no such setting, or an empty one.
    #[error("/etc/os-release has no {0}")]
    Missing(&'static str),
    /// A value of `os-release` is longer than the server takes.
    #[error("{0} in /etc/os-release is too long")]
    TooLong(&'static str),
}

/// What a host says about itself when it enrolls. Nothing else is read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostIdentity {
    /// The host's name.
    pub hostname: String,
    /// The distribution and its version.
    pub os: OsInfo,
    /// The CPU architecture the agent was built for.
    pub architecture: String,
}

impl HostIdentity {
    /// Reads the name, the distribution and the architecture of this host.
    pub fn detect() -> Result<Self, IdentityError> {
        let read =
            |path| fs::read_to_string(path).map_err(|source| IdentityError::Read { path, source });
        Ok(HostIdentity {
            hostname: read(HOSTNAME_FILE)?.trim_end().to_owned(),
            os: parse_os_release(&read(OS_RELEASE_FILE)?)?,
            // Rust's names are the server's: `x86_64` and `aarch64`.
            architecture: std::env::consts::ARCH.to_owned(),
        })
    }
}

/// `ID` and `VERSION_ID` of the text of an `os-release` file.
fn parse_os_release(text: &str) -> Result<OsInfo, IdentityError> {
    let value = |name: &'static str| {
        // As in a shell, the last assignment counts.
        let value = text
            .lines()
            .rev()
            .filter_map(|line| line.trim().split_once('='))
            .find(|(key, _)| *key == name)
            .map(|(_, value)| unquote(value))
            .filter(|value| !value.is_empty())
            .ok_or(IdentityError::Missing(name))?;
        if value.len() > MAX_OS_VALUE {
            return Err(IdentityError::TooLong(name));
        }
        Ok(value)
    };
    Ok(OsInfo {
        id: value("ID")?,
        version_id: value("VERSION_ID")?,
    })
}

/// A value without its quotes, as os-release(5) defines them: in double quotes a
/// backslash takes `$`, `"`, `\` and `` ` `` literally.
fn unquote(value: &str) -> String {
    let within = |quote| {
        value
            .strip_prefix(quote)
            .and_then(|rest| rest.strip_suffix(quote))
    };
    if let Some(inside) = within('\'') {
        return inside.to_owned();
    }
    let Some(inside) = within('"') else {
        return value.to_owned();
    };
    let mut plain = String::with_capacity(inside.len());
    let mut characters = inside.chars().peekable();
    while let Some(character) = characters.next() {
        let escaped = (character == '\\')
            .then(|| characters.next_if(|next| "$\"\\`".contains(*next)))
            .flatten();
        plain.push(escaped.unwrap_or(character));
    }
    plain
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(text: &str) -> (String, String) {
        let os = parse_os_release(text).unwrap();
        (os.id, os.version_id)
    }

    fn pair(id: &str, version: &str) -> (String, String) {
        (id.to_owned(), version.to_owned())
    }

    #[test]
    fn unquoted_values_are_read() {
        let text = "PRETTY_NAME=\"Ubuntu 24.04\"\nID=ubuntu\nID_LIKE=debian\nVERSION_ID=24.04\n";
        assert_eq!(parsed(text), pair("ubuntu", "24.04"));
    }

    #[test]
    fn quoted_values_lose_their_quotes() {
        for text in [
            "ID=\"debian\"\nVERSION_ID=\"13\"\n",
            "ID='debian'\nVERSION_ID='13'\n",
            "  ID=debian  \r\n# VERSION_ID=1\nVERSION_ID=\"1\\3\"\nVERSION_ID=\"13\"",
        ] {
            assert_eq!(parsed(text), pair("debian", "13"), "{text:?}");
        }
        // In double quotes a backslash hides one of four characters; in single
        // quotes it is a backslash.
        let text = "ID=\"a\\\"b\\$c\\\\d\\`e\\f\"\nVERSION_ID='a\\$b'\n";
        assert_eq!(parsed(text), pair("a\"b$c\\d`e\\f", "a\\$b"));
    }

    #[test]
    fn missing_values_are_named() {
        for (text, missing) in [
            ("", "ID"),
            ("VERSION_ID=13\n", "ID"),
            ("ID=debian\n", "VERSION_ID"),
            ("ID=debian\nVERSION_ID=\n", "VERSION_ID"),
            ("ID=\"\"\nVERSION_ID=13\n", "ID"),
            ("#ID=debian\nVERSION_ID=13\n", "ID"),
        ] {
            assert!(
                matches!(parse_os_release(text), Err(IdentityError::Missing(name)) if name == missing),
                "{text:?}"
            );
        }
    }

    #[test]
    fn oversized_values_are_refused() {
        let long = "1".repeat(254);
        for (text, name) in [
            (format!("ID={long}\nVERSION_ID=13\n"), "ID"),
            (format!("ID=debian\nVERSION_ID=\"{long}\"\n"), "VERSION_ID"),
        ] {
            assert!(
                matches!(parse_os_release(&text), Err(IdentityError::TooLong(found)) if found == name),
                "{name}"
            );
        }
        let longest = "1".repeat(253);
        let text = format!("ID=debian\nVERSION_ID={longest}\n");
        assert_eq!(parsed(&text), pair("debian", &longest));
    }

    #[test]
    fn this_host_has_an_identity() {
        let identity = HostIdentity::detect().unwrap();
        assert!(!identity.hostname.is_empty() && !identity.hostname.contains('\n'));
        assert!(!identity.os.id.is_empty() && !identity.os.version_id.is_empty());
        assert_eq!(identity.architecture, std::env::consts::ARCH);
    }
}
