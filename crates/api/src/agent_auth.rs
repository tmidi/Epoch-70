//! Authenticates what agents send, by its signature.

use std::fmt::Display;
use std::time::Duration;

use axum::RequestExt;
use axum::body::Bytes;
use axum::extract::rejection::BytesRejection;
use axum::extract::{FromRequest, Request};
use axum::http::{HeaderMap, Method, Uri};
use p256::ecdsa::VerifyingKey;
use patchfleet_db::{HostId, HostStatus, NonceOutcome, TenantTx, hosts};
use patchfleet_protocol::encoding::b64url_decode;
use patchfleet_protocol::{
    Context, HEADER_HOST, HEADER_NONCE, HEADER_SIGNATURE, HEADER_TIMESTAMP, MAX_CLOCK_SKEW_SECONDS,
    NONCE_BYTES, SignedParts, VerifyError, public_key_from_sec1, timestamp_in_window, verify,
};
use time::OffsetDateTime;

use crate::{ApiError, AppState};

/// How long a used nonce is remembered. A request passes from 5 minutes before its
/// timestamp to 5 minutes after it: a nonce forgotten earlier could be used again.
const NONCE_KEEP: Duration = Duration::from_mins(15);
/// The part of it beyond those 10 minutes. The window is read from this process's
/// clock and the age of a nonce from the database's: either may be set, and two
/// processes may disagree.
const CLOCK_MARGIN: Duration = Duration::from_mins(5);
const _: () = assert!(
    NONCE_KEEP.as_secs() >= 2 * MAX_CLOCK_SKEW_SECONDS.unsigned_abs() + CLOCK_MARGIN.as_secs()
);

const MALFORMED: &str = "a header is missing, repeated or malformed";
const LATE: &str = "the timestamp is more than 5 minutes off";

/// The host that signed the request. As the last argument of a handler it refuses
/// every request that is not authentic. Every route under `/agent/v1` but the
/// enrollment takes it, and must not be nested: see `routes`.
///
/// The nonce is recorded in a transaction that is still open. The handler makes its
/// changes in it and must call [`commit`](Self::commit) before it answers with
/// success, also when it changes nothing: only then is the nonce used up. Without
/// it, nothing has happened and the same request can be sent again.
///
/// Without `Debug`: the body must not reach a log.
pub(crate) struct VerifiedAgent {
    pub host_id: HostId,
    /// Exactly the bytes that were signed.
    pub body: Bytes,
    tx: TenantTx,
}

impl VerifiedAgent {
    /// The transaction of this request, within the host's tenant.
    pub fn tx(&mut self) -> &mut TenantTx {
        &mut self.tx
    }

    /// The refusal of a host that was revoked after its request was authenticated.
    /// It keeps nothing of the request.
    pub fn revoked(self) -> ApiError {
        refused(Some(self.host_id), "the host was revoked meanwhile")
    }

    /// Keeps the changes and the nonce: both or neither.
    pub async fn commit(self) -> Result<(), ApiError> {
        Ok(self.tx.commit().await?)
    }
}

impl FromRequest<AppState> for VerifiedAgent {
    type Rejection = ApiError;

    async fn from_request(request: Request, state: &AppState) -> Result<Self, Self::Rejection> {
        let host = host_id(request.headers());
        let (Some(host_id), Some(proof)) = (host, Proof::from_headers(request.headers())) else {
            return Err(refused(host, MALFORMED));
        };
        if !in_window(proof.timestamp, OffsetDateTime::now_utc()) {
            return Err(refused(host, LATE));
        }
        let (method, uri) = (request.method().clone(), request.uri().clone());
        // Before the lookup, so that 413 does not tell which hosts exist.
        let body: Result<Bytes, BytesRejection> = request.extract().await;
        let body = body?;

        let stored = state
            .db
            .host_lookup(host_id)
            .await?
            .ok_or_else(|| refused(host, "the host is unknown or its tenant is not active"))?;
        if stored.status != HostStatus::Active {
            return Err(refused(host, "the host is revoked"));
        }
        let key = public_key_from_sec1(&stored.public_key).map_err(|error| refused(host, error))?;
        proof
            .verify(&key, Context::Request, &method, &uri, host, &body)
            .map_err(|error| refused(host, error))?;

        // Last: whoever cannot sign cannot use up a nonce.
        let mut tx = state.db.begin(stored.tenant_id).await?;
        let nonce = hosts::record_nonce(&mut tx, host_id, &proof.nonce, NONCE_KEEP).await?;
        if nonce != NonceOutcome::Fresh {
            return Err(refused(host, "the nonce was used before"));
        }
        // Again, now that the nonce is recorded: the sender decides how long the body
        // takes, and a copy that takes long enough finds its nonce forgotten. Inside
        // the window no nonce is.
        if !in_window(proof.timestamp, OffsetDateTime::now_utc()) {
            return Err(refused(host, LATE));
        }
        Ok(VerifiedAgent { host_id, body, tx })
    }
}

/// `None` when the header is missing, repeated or not a lower-case UUID with
/// hyphens.
fn host_id(headers: &HeaderMap) -> Option<HostId> {
    let text = single(headers, HEADER_HOST)?;
    text.parse()
        .ok()
        .filter(|id: &HostId| id.to_string() == text)
}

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
/// second. Whole seconds alone would let a request pass for up to a second longer.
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
