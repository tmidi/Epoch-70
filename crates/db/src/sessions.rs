//! Sessions of users. The caller hashes the token; the table never holds it.

use serde_json::json;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::audit::{self, Entry};
use crate::users::role_column;
use crate::{Actor, Db, DbError, Role, SessionId, TenantId, TenantTx, UserId, query_error};

#[derive(Clone, Debug)]
pub struct SessionInfo {
    pub session_id: SessionId,
    pub tenant_id: TenantId,
    pub user_id: UserId,
    /// The user's role now, not at login.
    pub role: Role,
    pub expires_at: OffsetDateTime,
}

impl Db {
    /// The session with this token, unless it has expired, its user has left the
    /// tenant or the tenant is not active.
    pub async fn session_lookup(
        &self,
        token_hash: &[u8; 32],
    ) -> Result<Option<SessionInfo>, DbError> {
        let row: Option<(Uuid, Uuid, Uuid, String, OffsetDateTime)> = sqlx::query_as(
            "SELECT session_id, tenant_id, user_id, role, expires_at FROM session_lookup($1)",
        )
        .bind(token_hash.as_slice())
        .fetch_optional(&self.pool)
        .await
        .map_err(query_error)?;
        row.map(|(session, tenant, user, role, expires_at)| {
            Ok(SessionInfo {
                session_id: SessionId(session),
                tenant_id: TenantId(tenant),
                user_id: UserId(user),
                role: role_column(&role)?,
                expires_at,
            })
        })
        .transpose()
    }
}

/// Opens a session for a member of the tenant.
pub async fn create(
    tx: &mut TenantTx,
    user: UserId,
    token_hash: &[u8; 32],
    expires_at: OffsetDateTime,
) -> Result<SessionId, DbError> {
    let tenant = tx.tenant;
    let id: Uuid = sqlx::query_scalar(
        "INSERT INTO sessions (tenant_id, user_id, token_hash, expires_at)
         VALUES ($1, $2, $3, $4) RETURNING id",
    )
    .bind(tenant.0)
    .bind(user.0)
    .bind(token_hash.as_slice())
    .bind(expires_at)
    .fetch_one(tx.connection())
    .await
    .map_err(query_error)?;
    let entry = Entry {
        action: "session.created",
        target_type: "session",
        target_id: id,
        details: json!({}),
    };
    audit::record(tx.connection(), tenant, Actor::User(user), entry).await?;
    Ok(SessionId(id))
}

/// Ends a session. One that is already gone is no error and no audit entry.
pub async fn delete(tx: &mut TenantTx, id: SessionId, actor: Actor) -> Result<(), DbError> {
    let tenant = tx.tenant;
    let deleted = sqlx::query("DELETE FROM sessions WHERE id = $1")
        .bind(id.0)
        .execute(tx.connection())
        .await
        .map_err(query_error)?
        .rows_affected();
    if deleted == 0 {
        return Ok(());
    }
    let entry = Entry {
        action: "session.deleted",
        target_type: "session",
        target_id: id.0,
        details: json!({}),
    };
    audit::record(tx.connection(), tenant, actor, entry).await
}
