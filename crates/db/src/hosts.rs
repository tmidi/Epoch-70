//! Hosts: enrollment, authentication, revocation and the nonces they have used.

use std::time::Duration;

use serde_json::json;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::audit::{self, Entry};
use crate::{
    Actor, Db, DbError, HostId, RevokeOutcome, SigningKeyId, TenantId, TenantTx, query_error,
};

/// SQLSTATE `unique_violation`.
const UNIQUE_VIOLATION: &str = "23505";

/// The unique constraint on `hosts.public_key`.
const PUBLIC_KEY_CONSTRAINT: &str = "hosts_public_key_key";

/// Raised by the function `enroll_host`, see migration 0003.
const NO_SIGNING_KEY: &str = "PF001";

/// What a host says about itself when it enrolls.
#[derive(Clone, Debug)]
pub struct NewHost {
    pub public_key: Vec<u8>,
    pub hostname: String,
    pub os_id: String,
    pub os_version: String,
    pub architecture: String,
}

#[derive(Clone, Debug)]
pub struct Enrolled {
    pub host_id: HostId,
    pub tenant_id: TenantId,
    pub signing_key_id: SigningKeyId,
    pub signing_public_key: Vec<u8>,
}

/// Why a host was not enrolled. No use of the token is counted.
#[derive(Debug, thiserror::Error)]
pub enum EnrollError {
    /// Unknown, expired, used up or revoked, or its tenant is not active.
    #[error("the enrollment token is not valid")]
    TokenInvalid,
    #[error("the tenant has no active signing key")]
    NoSigningKey,
    #[error("a host with this public key exists")]
    DuplicateKey,
    #[error(transparent)]
    Database(DbError),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostStatus {
    Active,
    Revoked,
}

impl HostStatus {
    /// Reads the column `hosts.status`. Whatever is not active must not pass for it.
    fn from_column(text: &str) -> Self {
        if text == "active" {
            HostStatus::Active
        } else {
            HostStatus::Revoked
        }
    }
}

/// A host as its tenant sees it.
#[derive(Clone, Debug)]
pub struct HostRow {
    pub id: HostId,
    pub hostname: String,
    pub os_id: String,
    pub os_version: String,
    pub architecture: String,
    pub status: HostStatus,
    pub last_seen_at: Option<OffsetDateTime>,
    pub created_at: OffsetDateTime,
}

/// What authenticating a host's request needs.
#[derive(Clone, Debug)]
pub struct HostAuth {
    pub tenant_id: TenantId,
    pub public_key: Vec<u8>,
    pub status: HostStatus,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NonceOutcome {
    Fresh,
    Replayed,
}

impl Db {
    /// Uses the token once and creates the host: both, with the audit entry, or
    /// neither.
    pub async fn enroll_host(
        &self,
        token_hash: &[u8; 32],
        new: NewHost,
    ) -> Result<Enrolled, EnrollError> {
        let row: Option<(Uuid, Uuid, Uuid, Vec<u8>)> = sqlx::query_as(
            "SELECT host_id, tenant_id, signing_key_id, signing_public_key
             FROM enroll_host($1, $2, $3, $4, $5, $6)",
        )
        .bind(token_hash.as_slice())
        .bind(new.public_key)
        .bind(new.hostname)
        .bind(new.os_id)
        .bind(new.os_version)
        .bind(new.architecture)
        .fetch_optional(&self.pool)
        .await
        .map_err(enroll_error)?;
        let (host, tenant, key, signing_public_key) = row.ok_or(EnrollError::TokenInvalid)?;
        Ok(Enrolled {
            host_id: HostId(host),
            tenant_id: TenantId(tenant),
            signing_key_id: SigningKeyId(key),
            signing_public_key,
        })
    }

    /// The host, revoked or not. `None` when it is unknown or its tenant is not
    /// active.
    pub async fn host_lookup(&self, id: HostId) -> Result<Option<HostAuth>, DbError> {
        let row: Option<(Uuid, Vec<u8>, String)> =
            sqlx::query_as("SELECT tenant_id, public_key, status FROM host_lookup($1)")
                .bind(id.0)
                .fetch_optional(&self.pool)
                .await
                .map_err(query_error)?;
        Ok(row.map(|(tenant, public_key, status)| HostAuth {
            tenant_id: TenantId(tenant),
            public_key,
            status: HostStatus::from_column(&status),
        }))
    }
}

fn enroll_error(error: sqlx::Error) -> EnrollError {
    if let sqlx::Error::Database(server) = &error {
        match server.code().as_deref() {
            Some(NO_SIGNING_KEY) => return EnrollError::NoSigningKey,
            Some(UNIQUE_VIOLATION) if server.constraint() == Some(PUBLIC_KEY_CONSTRAINT) => {
                return EnrollError::DuplicateKey;
            }
            _ => {}
        }
    }
    EnrollError::Database(query_error(error))
}

/// One host of the tenant.
pub async fn get(tx: &mut TenantTx, id: HostId) -> Result<Option<HostRow>, DbError> {
    type Row = (
        String,
        String,
        String,
        String,
        String,
        Option<OffsetDateTime>,
        OffsetDateTime,
    );
    let row: Option<Row> = sqlx::query_as(
        "SELECT hostname, os_id, os_version, architecture, status, last_seen_at, created_at
         FROM hosts WHERE id = $1",
    )
    .bind(id.0)
    .fetch_optional(tx.connection())
    .await
    .map_err(query_error)?;
    Ok(row.map(
        |(hostname, os_id, os_version, architecture, status, last_seen_at, created_at)| HostRow {
            id,
            hostname,
            os_id,
            os_version,
            architecture,
            status: HostStatus::from_column(&status),
            last_seen_at,
            created_at,
        },
    ))
}

/// Shuts a host out for good.
pub async fn revoke(tx: &mut TenantTx, actor: Actor, id: HostId) -> Result<RevokeOutcome, DbError> {
    let tenant = tx.tenant;
    let changed =
        sqlx::query("UPDATE hosts SET status = 'revoked' WHERE id = $1 AND status <> 'revoked'")
            .bind(id.0)
            .execute(tx.connection())
            .await
            .map_err(query_error)?
            .rows_affected();
    if changed == 0 {
        let exists: bool = sqlx::query_scalar("SELECT EXISTS (SELECT FROM hosts WHERE id = $1)")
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
        action: "host.revoked",
        target_type: "host",
        target_id: id.0,
        details: json!({}),
    };
    audit::record(tx.connection(), tenant, actor, entry).await?;
    Ok(RevokeOutcome::Revoked)
}

/// Notes that the host was heard from. Not audited. `false` when the tenant has no
/// such host or it is revoked, also when that happened after
/// [`host_lookup`](Db::host_lookup): the policy `revocation_is_final` of migration
/// 0004 hides revoked hosts from every update.
#[must_use = "`false` means that nothing was noted"]
pub async fn touch(tx: &mut TenantTx, id: HostId) -> Result<bool, DbError> {
    let updated = sqlx::query("UPDATE hosts SET last_seen_at = now() WHERE id = $1")
        .bind(id.0)
        .execute(tx.connection())
        .await
        .map_err(query_error)?
        .rows_affected();
    Ok(updated == 1)
}

/// Remembers a nonce, and forgets those of the same host older than `keep`. Of
/// several calls with one nonce at the same time, one gets `Fresh`.
pub async fn record_nonce(
    tx: &mut TenantTx,
    host: HostId,
    nonce: &[u8],
    keep: Duration,
) -> Result<NonceOutcome, DbError> {
    let tenant = tx.tenant;
    let inserted = sqlx::query(
        "INSERT INTO agent_nonces (tenant_id, host_id, nonce) VALUES ($1, $2, $3)
         ON CONFLICT DO NOTHING",
    )
    .bind(tenant.0)
    .bind(host.0)
    .bind(nonce)
    .execute(tx.connection())
    .await
    .map_err(query_error)?
    .rows_affected();
    sqlx::query(
        "DELETE FROM agent_nonces
         WHERE host_id = $1 AND seen_at < now() - make_interval(secs => $2)",
    )
    .bind(host.0)
    .bind(keep.as_secs_f64())
    .execute(tx.connection())
    .await
    .map_err(query_error)?;
    Ok(if inserted == 1 {
        NonceOutcome::Fresh
    } else {
        NonceOutcome::Replayed
    })
}
