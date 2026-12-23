//! `/api/v1/hosts`.

use axum::extract::rejection::PathRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use patchfleet_db::{Actor, HostId, RevokeOutcome, hosts};

use crate::authz::RevokeHost;
use crate::session::Authorized;
use crate::{ApiError, AppState};

/// Shuts a host out for good: none of its requests passes any more.
pub(super) async fn revoke(
    State(state): State<AppState>,
    Authorized { session, .. }: Authorized<RevokeHost>,
    id: Result<Path<HostId>, PathRejection>,
) -> Result<StatusCode, ApiError> {
    let Path(id) = id.map_err(|_| ApiError::NotFound)?;
    let mut tx = state.db.begin(session.tenant_id).await?;
    let outcome = hosts::revoke(&mut tx, Actor::User(session.user_id), id).await?;
    tx.commit().await?;
    match outcome {
        RevokeOutcome::Revoked | RevokeOutcome::AlreadyRevoked => Ok(StatusCode::NO_CONTENT),
        RevokeOutcome::NotFound => Err(ApiError::NotFound),
    }
}
