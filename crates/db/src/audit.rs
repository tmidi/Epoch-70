//! The audit log. Every function that changes something calls [`record`] in the
//! same transaction.

use serde_json::{Value, json};
use sqlx::PgConnection;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::{
    AuditId, DbError, HostId, Page, Paged, TenantId, TenantTx, TokenId, UserId, query_error,
};

/// Who made a change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Actor {
    User(UserId),
    Host(HostId),
    EnrollmentToken(TokenId),
    System,
}

impl Actor {
    /// The columns `actor_type` and `actor_id`.
    fn columns(self) -> (&'static str, Option<Uuid>) {
        match self {
            Actor::User(id) => ("user", Some(id.0)),
            Actor::Host(id) => ("host", Some(id.0)),
            Actor::EnrollmentToken(id) => ("enrollment_token", Some(id.0)),
            Actor::System => ("system", None),
        }
    }

    fn from_columns(kind: &str, id: Option<Uuid>) -> Option<Self> {
        match (kind, id) {
            ("user", Some(id)) => Some(Actor::User(UserId(id))),
            ("host", Some(id)) => Some(Actor::Host(HostId(id))),
            ("enrollment_token", Some(id)) => Some(Actor::EnrollmentToken(TokenId(id))),
            ("system", _) => Some(Actor::System),
            _ => None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct AuditRow {
    pub id: AuditId,
    pub actor: Actor,
    pub action: String,
    pub target_type: String,
    pub target_id: Option<Uuid>,
    /// `{"unreadable": true}` when what is stored cannot be read.
    pub details: Value,
    pub created_at: OffsetDateTime,
}

/// The tenant's entries, newest first.
pub async fn list(tx: &mut TenantTx, page: Page) -> Result<Paged<AuditRow>, DbError> {
    type Row = (
        Uuid,
        String,
        Option<Uuid>,
        String,
        String,
        Option<Uuid>,
        String,
        OffsetDateTime,
    );
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT id, actor_type, actor_id, action, target_type, target_id, details::text,
                created_at
         FROM audit_log WHERE id < $1 ORDER BY id DESC LIMIT $2",
    )
    .bind(page.before())
    .bind(page.fetch())
    .fetch_all(tx.connection())
    .await
    .map_err(query_error)?;
    let items = rows
        .into_iter()
        .map(
            |(id, actor_type, actor_id, action, target_type, target_id, details, created_at)| {
                let actor = Actor::from_columns(&actor_type, actor_id).ok_or_else(|| {
                    DbError::Query(format!("audit entry {id} has no {actor_type} ID"))
                })?;
                Ok(AuditRow {
                    id: AuditId(id),
                    actor,
                    action,
                    target_type,
                    target_id,
                    details: read_details(&details),
                    created_at,
                })
            },
        )
        .collect::<Result<Vec<_>, DbError>>()?;
    Ok(Paged::new(items, page, |row| row.id.0))
}

/// Not every `jsonb` value can be read here: a number can be too large and a value
/// nested too deeply. One such entry must not hide the others of its page.
fn read_details(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or_else(|_| json!({ "unreadable": true }))
}

/// What changed. `details` must never hold a secret or the hash of one.
pub(crate) struct Entry {
    pub action: &'static str,
    pub target_type: &'static str,
    pub target_id: Uuid,
    pub details: Value,
}

/// Writes one entry. `connection` is in a transaction with `tenant` set.
pub(crate) async fn record(
    connection: &mut PgConnection,
    tenant: TenantId,
    actor: Actor,
    entry: Entry,
) -> Result<(), DbError> {
    let (actor_type, actor_id) = actor.columns();
    sqlx::query(
        "INSERT INTO audit_log
           (tenant_id, actor_type, actor_id, action, target_type, target_id, details)
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
    )
    .bind(tenant.0)
    .bind(actor_type)
    .bind(actor_id)
    .bind(entry.action)
    .bind(entry.target_type)
    .bind(entry.target_id)
    .bind(entry.details)
    .execute(connection)
    .await
    .map_err(query_error)?;
    Ok(())
}
