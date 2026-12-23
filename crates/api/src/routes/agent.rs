//! `/agent/v1`, for hosts.

use axum::Json;
use axum::body::Bytes;
use axum::extract::State;
use axum::extract::rejection::BytesRejection;
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::IntoResponse;
use patchfleet_db::{EnrollError, NewHost, hosts};
use patchfleet_protocol::encoding::{b64url_decode, b64url_encode};
use patchfleet_protocol::enroll::{
    CheckinRequest, CheckinResponse, EnrollRequest, EnrollResponse, JobSigningKey,
};
use patchfleet_protocol::{
    PROTOCOL_VERSION, SUPPORTED_PROTOCOL_VERSIONS, public_key_from_sec1, public_key_to_sec1,
};
use sha2::{Digest, Sha256};
use time::OffsetDateTime;

use crate::agent_auth::{self, VerifiedAgent};
use crate::{ApiError, AppState};

/// One answer for everything that is wrong with a body. The parser's message can
/// quote the token.
const MALFORMED: ApiError =
    ApiError::InvalidRequest("The body is not the JSON this route takes, or a field is not valid.");

/// The order of the checks is part of the interface: the size, the body, the
/// protocol version, the proof, the token.
pub(super) async fn enroll(
    State(state): State<AppState>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Result<impl IntoResponse, ApiError> {
    let body = body?;
    let new: EnrollRequest = serde_json::from_slice(&body).map_err(|_| MALFORMED)?;
    new.validate().map_err(|_| MALFORMED)?;
    supported(new.protocol_version)?;
    let key = b64url_decode(&new.public_key)
        .ok()
        .and_then(|bytes| public_key_from_sec1(&bytes).ok())
        .ok_or(MALFORMED)?;
    agent_auth::verify_enrollment(&key, &method, &uri, &headers, &body)?;

    let hash = Sha256::digest(&new.token).into();
    let host = NewHost {
        public_key: public_key_to_sec1(&key).to_vec(),
        hostname: new.hostname,
        os_id: new.os.id,
        os_version: new.os.version_id,
        architecture: new.architecture,
    };
    let enrolled = state
        .db
        .enroll_host(&hash, host)
        .await
        .map_err(|error| match error {
            EnrollError::TokenInvalid => ApiError::EnrollmentTokenInvalid,
            EnrollError::DuplicateKey => ApiError::Conflict,
            // The host did nothing wrong: whoever set the tenant up did.
            EnrollError::NoSigningKey => {
                tracing::error!("a host cannot enroll: its tenant has no active signing key");
                ApiError::Internal
            }
            EnrollError::Database(error) => error.into(),
        })?;
    let answer = EnrollResponse {
        host_id: enrolled.host_id.0,
        tenant_id: enrolled.tenant_id.0,
        job_signing_key: JobSigningKey {
            id: enrolled.signing_key_id.0,
            public_key: b64url_encode(&enrolled.signing_public_key),
        },
        server_time: OffsetDateTime::now_utc().unix_timestamp(),
    };
    Ok((StatusCode::CREATED, Json(answer)))
}

/// Notes that the host was heard from.
pub(super) async fn check_in(mut agent: VerifiedAgent) -> Result<impl IntoResponse, ApiError> {
    let checkin: CheckinRequest = serde_json::from_slice(&agent.body).map_err(|_| MALFORMED)?;
    supported(checkin.protocol_version)?;
    let host = agent.host_id;
    if !hosts::touch(agent.tx(), host).await? {
        // It was there when its signature was checked, and hosts are never deleted.
        tracing::error!(%host, tenant = %agent.tenant_id, "a check-in found no host to update");
        return Err(ApiError::Internal);
    }
    agent.commit().await?;
    Ok(Json(CheckinResponse {
        server_time: OffsetDateTime::now_utc().unix_timestamp(),
        protocol_version: PROTOCOL_VERSION,
    }))
}

fn supported(protocol_version: u32) -> Result<(), ApiError> {
    if SUPPORTED_PROTOCOL_VERSIONS.contains(&protocol_version) {
        Ok(())
    } else {
        Err(ApiError::UnsupportedProtocol)
    }
}
