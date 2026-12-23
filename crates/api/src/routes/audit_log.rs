//! `/api/v1/audit-log`, for every role.

use axum::Json;
use axum::extract::State;
use axum::response::IntoResponse;
use patchfleet_db::{Actor, AuditId, AuditRow, audit};
use serde::Serialize;
use serde_json::Value;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::authz::Permission;
use crate::pagination::{List, Pagination};
use crate::{ApiError, AppState, CurrentSession};

#[derive(Serialize)]
struct Item {
    id: AuditId,
    actor: Reference,
    action: String,
    target: Reference,
    details: Value,
    #[serde(with = "time::serde::rfc3339")]
    created_at: OffsetDateTime,
}

/// Who acted, or what was acted on.
#[derive(Serialize)]
struct Reference {
    #[serde(rename = "type")]
    kind: String,
    /// `null` for the system itself.
    id: Option<Uuid>,
}

impl From<Actor> for Reference {
    fn from(actor: Actor) -> Self {
        let (kind, id) = match actor {
            Actor::User(id) => ("user", Some(id.0)),
            Actor::Host(id) => ("host", Some(id.0)),
            Actor::EnrollmentToken(id) => ("enrollment_token", Some(id.0)),
            Actor::System => ("system", None),
        };
        Reference {
            kind: kind.to_owned(),
            id,
        }
    }
}

impl From<AuditRow> for Item {
    fn from(row: AuditRow) -> Self {
        Item {
            id: row.id,
            actor: row.actor.into(),
            action: row.action,
            target: Reference {
                kind: row.target_type,
                id: row.target_id,
            },
            details: row.details,
            created_at: row.created_at,
        }
    }
}

pub(super) async fn list(
    State(state): State<AppState>,
    session: CurrentSession,
    page: Result<Pagination, ApiError>,
) -> Result<impl IntoResponse, ApiError> {
    session.require(Permission::ReadAuditLog)?;
    let Pagination(page) = page?;
    let mut tx = state.db.begin(session.tenant_id).await?;
    let rows = audit::list(&mut tx, page).await?;
    tx.commit().await?;
    Ok(Json(List::new(rows, Item::from)))
}
