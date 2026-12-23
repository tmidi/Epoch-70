//! `/api/v1/enrollment-tokens`, for admins.

use axum::Json;
use axum::extract::rejection::PathRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::IntoResponse;
use patchfleet_db::{Actor, RevokeOutcome, TokenId, TokenRow, UserId, tokens};
use patchfleet_protocol::encoding::b64url_encode;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use time::{Duration, OffsetDateTime};

use super::JsonBody;
use crate::authz::Permission;
use crate::pagination::{List, Pagination};
use crate::session::random_bytes;
use crate::{ApiError, AppState, CurrentSession};

const PREFIX: &str = "pfe_";
const DEFAULT_MAX_USES: u32 = 1;
const MOST_USES: u32 = 10_000;
const DEFAULT_LIFETIME: u32 = 24 * 60 * 60;
const SHORTEST_LIFETIME: u32 = 60;
const LONGEST_LIFETIME: u32 = 7 * 24 * 60 * 60;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct NewToken {
    max_uses: Option<u32>,
    expires_in_seconds: Option<u32>,
}

/// The only answer that holds the token. Without `Debug`, for the log.
#[derive(Serialize)]
struct Created {
    id: TokenId,
    token: String,
    max_uses: u32,
    #[serde(with = "time::serde::rfc3339")]
    expires_at: OffsetDateTime,
}

#[derive(Serialize)]
struct Item {
    id: TokenId,
    max_uses: u32,
    use_count: u32,
    #[serde(with = "time::serde::rfc3339")]
    expires_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339::option")]
    revoked_at: Option<OffsetDateTime>,
    created_by: UserId,
    #[serde(with = "time::serde::rfc3339")]
    created_at: OffsetDateTime,
}

impl From<TokenRow> for Item {
    fn from(row: TokenRow) -> Self {
        Item {
            id: row.id,
            max_uses: row.max_uses,
            use_count: row.use_count,
            expires_at: row.expires_at,
            revoked_at: row.revoked_at,
            created_by: row.created_by,
            created_at: row.created_at,
        }
    }
}

pub(super) async fn create(
    State(state): State<AppState>,
    session: CurrentSession,
    body: Result<JsonBody<NewToken>, ApiError>,
) -> Result<impl IntoResponse, ApiError> {
    session.require(Permission::ManageEnrollmentTokens)?;
    let JsonBody(body) = body?;
    let max_uses = body.max_uses.unwrap_or(DEFAULT_MAX_USES);
    if !(1..=MOST_USES).contains(&max_uses) {
        return Err(ApiError::InvalidRequest(
            "max_uses must be from 1 to 10000.",
        ));
    }
    let lifetime = body.expires_in_seconds.unwrap_or(DEFAULT_LIFETIME);
    if !(SHORTEST_LIFETIME..=LONGEST_LIFETIME).contains(&lifetime) {
        return Err(ApiError::InvalidRequest(
            "expires_in_seconds must be from 60 to 604800, which is 7 days.",
        ));
    }

    let token = format!("{PREFIX}{}", b64url_encode(&random_bytes()?));
    // Of the whole text, prefix included.
    let hash = Sha256::digest(&token).into();
    let expires_at = OffsetDateTime::now_utc() + Duration::seconds(lifetime.into());
    let expires_at = expires_at.truncate_to_second();
    let mut tx = state.db.begin(session.tenant_id).await?;
    let row = tokens::create(&mut tx, session.user_id, &hash, max_uses, expires_at).await?;
    tx.commit().await?;
    let created = Created {
        id: row.id,
        token,
        max_uses: row.max_uses,
        expires_at: row.expires_at,
    };
    Ok((StatusCode::CREATED, Json(created)))
}

pub(super) async fn list(
    State(state): State<AppState>,
    session: CurrentSession,
    page: Result<Pagination, ApiError>,
) -> Result<impl IntoResponse, ApiError> {
    session.require(Permission::ManageEnrollmentTokens)?;
    let Pagination(page) = page?;
    let mut tx = state.db.begin(session.tenant_id).await?;
    let rows = tokens::list(&mut tx, page).await?;
    tx.commit().await?;
    Ok(Json(List::new(rows, Item::from)))
}

pub(super) async fn revoke(
    State(state): State<AppState>,
    session: CurrentSession,
    id: Result<Path<TokenId>, PathRejection>,
) -> Result<StatusCode, ApiError> {
    session.require(Permission::ManageEnrollmentTokens)?;
    let Path(id) = id.map_err(|_| ApiError::NotFound)?;
    let mut tx = state.db.begin(session.tenant_id).await?;
    let outcome = tokens::revoke(&mut tx, Actor::User(session.user_id), id).await?;
    tx.commit().await?;
    match outcome {
        RevokeOutcome::Revoked | RevokeOutcome::AlreadyRevoked => Ok(StatusCode::NO_CONTENT),
        RevokeOutcome::NotFound => Err(ApiError::NotFound),
    }
}
