//! Authenticates what agents send, by its signature.

use std::fmt::Display;

use axum::http::{HeaderMap, Method, Uri};
use p256::ecdsa::VerifyingKey;
use patchfleet_db::HostId;
use patchfleet_protocol::encoding::b64url_decode;
use patchfleet_protocol::{
    Context, HEADER_NONCE, HEADER_SIGNATURE, HEADER_TIMESTAMP, NONCE_BYTES, SignedParts,
    VerifyError, timestamp_in_window, verify,
};
use time::OffsetDateTime;

use crate::ApiError;

/// The headers that every signed request has.
struct Proof {
    timestamp: i64,
    nonce: [u8; NONCE_BYTES],
    signature: Vec<u8>,
}

impl Proof {
    /// `None` when a header is missing, repeated or not in the one form that the
    /// agent writes.
    fn from_headers(headers: &HeaderMap) -> Option<Self> {
        let timestamp = single(headers, HEADER_TIMESTAMP)?;
        Some(Proof {
            // No sign or zeros in front: a value has one spelling.
            timestamp: timestamp
                .parse()
                .ok()
                .filter(|seconds: &i64| seconds.to_string() == timestamp)?,
            nonce: b64url_decode(single(headers, HEADER_NONCE)?)
                .ok()?
                .try_into()
                .ok()?,
            signature: b64url_decode(single(headers, HEADER_SIGNATURE)?).ok()?,
        })
    }

    /// `uri` is the one of the request line: the signature covers it as it came.
    fn verify(
        &self,
        key: &VerifyingKey,
        context: Context,
        method: &Method,
        uri: &Uri,
        host: Option<HostId>,
        body: &[u8],
    ) -> Result<(), VerifyError> {
        let parts = SignedParts {
            method: method.as_str(),
            path_and_query: uri.path_and_query().map_or("", |path| path.as_str()),
            timestamp: self.timestamp,
            nonce: &self.nonce,
            host_id: host.map(|id| id.0),
            body,
        };
        verify(key, context, &parts, &self.signature)
    }
}

/// The value of a header that is there once.
fn single<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    let mut values = headers.get_all(name).iter();
    let (Some(value), None) = (values.next(), values.next()) else {
        return None;
    };
    value.to_str().ok()
}

/// True when `timestamp` is at most 5 minutes from `now`, to the fraction of a
/// second. Whole seconds alone would let a request pass for up to a second longer
/// than its nonce is kept.
fn in_window(timestamp: i64, now: OffsetDateTime) -> bool {
    let second = now.unix_timestamp();
    let rounded_up = second + i64::from(now.nanosecond() > 0);
    timestamp_in_window(timestamp, second) && timestamp_in_window(timestamp, rounded_up)
}

/// Logs the reason and hides it from the client. The log gets nothing else of the
/// request than the host's ID.
fn refused(host: Option<HostId>, reason: impl Display) -> ApiError {
    let host = host.map(tracing::field::display);
    tracing::warn!(host, %reason, "an agent's request was refused");
    ApiError::AgentAuthFailed
}

/// Checks that who sends an enrollment has the private half of `key`.
pub(crate) fn verify_enrollment(
    key: &VerifyingKey,
    method: &Method,
    uri: &Uri,
    headers: &HeaderMap,
    body: &[u8],
) -> Result<(), ApiError> {
    let proof = Proof::from_headers(headers).ok_or_else(|| refused(None, MALFORMED))?;
    if !in_window(proof.timestamp, OffsetDateTime::now_utc()) {
        return Err(refused(None, LATE));
    }
    proof
        .verify(key, Context::Enroll, method, uri, None, body)
        .map_err(|error| refused(None, error))
}

const MALFORMED: &str = "a header is missing, repeated or malformed";
const LATE: &str = "the timestamp is more than 5 minutes off";

#[cfg(test)]
mod tests {
    use time::Duration;

    use super::*;

    #[test]
    fn a_request_passes_for_ten_minutes_and_not_a_moment_longer() {
        let signed_at = OffsetDateTime::from_unix_timestamp(1_800_000_000).unwrap();
        let edge = Duration::minutes(5);
        let moment = Duration::nanoseconds(1);
        let passes = |now| in_window(signed_at.unix_timestamp(), now);
        assert!(passes(signed_at));
        assert!(passes(signed_at - edge));
        assert!(passes(signed_at + edge));
        assert!(!passes(signed_at - edge - moment));
        assert!(!passes(signed_at + edge + moment));
    }
}
