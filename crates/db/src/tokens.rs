//! Enrollment tokens. The caller hashes the token; the table never holds it, and
//! no function returns the hash.

use serde_json::json;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::audit::{self, Entry};
use crate::{Actor, DbError, Page, Paged, RevokeOutcome, TenantTx, TokenId, UserId, query_error};

#[derive(Clone, Debug)]
pub struct TokenRow {
    pub id: TokenId,
    pub max_uses: u32,
    pub use_count: u32,
    pub expires_at: OffsetDateTime,
    pub revoked_at: Option<OffsetDateTime>,
    pub created_by: UserId,
    pub created_at: OffsetDateTime,
}

type Row = (
    Uuid,
    i32,
    i32,
    OffsetDateTime,
    Option<OffsetDateTime>,
    Uuid,
    OffsetDateTime,
);

impl From<Row> for TokenRow {
    fn from(
        (id, max_uses, use_count, expires_at, revoked_at, created_by, created_at): Row,
    ) -> Self {
        TokenRow {
            id: TokenId(id),
            // The table has checks against negative counts.
            max_uses: max_uses.cast_unsigned(),
            use_count: use_count.cast_unsigned(),
            expires_at,
            revoked_at,
            created_by: UserId(created_by),
            created_at,
        }
    }
}

/// Creates a token. Its creator is the user who acts.
pub async fn create(
    tx: &mut TenantTx,
    actor: UserId,
    token_hash: &[u8; 32],
    max_uses: u32,
    expires_at: OffsetDateTime,
) -> Result<TokenRow, DbError> {
    let tenant = tx.tenant;
    let row: Row = sqlx::query_as(
        "INSERT INTO enrollment_tokens (tenant_id, token_hash, max_uses, expires_at, created_by)
         VALUES ($1, $2, $3, $4, $5)
         RETURNING id, max_uses, use_count, expires_at, revoked_at, created_by, created_at",
    )
    .bind(tenant.0)
    .bind(token_hash.as_slice())
    .bind(i64::from(max_uses))
    .bind(expires_at)
    .bind(actor.0)
    .fetch_one(tx.connection())
    .await
    .map_err(query_error)?;
    let token = TokenRow::from(row);
    let entry = Entry {
        action: "enrollment_token.created",
        target_type: "enrollment_token",
        target_id: token.id.0,
        details: json!({
            "max_uses": max_uses,
            "expires_at_unix": expires_at.unix_timestamp(),
        }),
    };
    audit::record(tx.connection(), tenant, Actor::User(actor), entry).await?;
    Ok(token)
}

/// The tenant's tokens, newest first, whatever their state.
pub async fn list(tx: &mut TenantTx, page: Page) -> Result<Paged<TokenRow>, DbError> {
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT id, max_uses, use_count, expires_at, revoked_at, created_by, created_at
         FROM enrollment_tokens WHERE id < $1 ORDER BY id DESC LIMIT $2",
    )
    .bind(page.before())
    .bind(page.fetch())
    .fetch_all(tx.connection())
    .await
    .map_err(query_error)?;
    let items = rows.into_iter().map(TokenRow::from).collect();
    Ok(Paged::new(items, page, |token| token.id.0))
}

/// Ends a token's use. Hosts that it enrolled stay.
pub async fn revoke(
    tx: &mut TenantTx,
    actor: Actor,
    id: TokenId,
) -> Result<RevokeOutcome, DbError> {
    let tenant = tx.tenant;
    let changed = sqlx::query(
        "UPDATE enrollment_tokens SET revoked_at = now() WHERE id = $1 AND revoked_at IS NULL",
    )
    .bind(id.0)
    .execute(tx.connection())
    .await
    .map_err(query_error)?
    .rows_affected();
    if changed == 0 {
        let exists: bool =
            sqlx::query_scalar("SELECT EXISTS (SELECT FROM enrollment_tokens WHERE id = $1)")
                .bind(id.0)
                .fetch_one(tx.connection())
                .await
                .map_err(query_error)?;
        return Ok(if exists {
            RevokeOutcome::AlreadyRevoked
        } else {
            RevokeOutcome::NotFound
        });
    }
    let entry = Entry {
        action: "enrollment_token.revoked",
        target_type: "enrollment_token",
        target_id: id.0,
        details: json!({}),
    };
    audit::record(tx.connection(), tenant, actor, entry).await?;
    Ok(RevokeOutcome::Revoked)
}
