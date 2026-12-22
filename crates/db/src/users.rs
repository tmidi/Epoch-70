//! Login: who may enter which tenant, and how often anyone may try.

use std::fmt;
use std::str::FromStr;
use std::time::Duration;

use uuid::Uuid;

use crate::{Db, DbError, TenantId, UserId, query_error};

/// What a user may do in a tenant.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Role {
    Viewer,
    Operator,
    Approver,
    Admin,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Role::Viewer => "viewer",
            Role::Operator => "operator",
            Role::Approver => "approver",
            Role::Admin => "admin",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
#[error("a role is viewer, operator, approver or admin")]
pub struct UnknownRole;

impl FromStr for Role {
    type Err = UnknownRole;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        [Role::Viewer, Role::Operator, Role::Approver, Role::Admin]
            .into_iter()
            .find(|role| role.as_str() == text)
            .ok_or(UnknownRole)
    }
}

/// Reads the column `memberships.role`.
pub(crate) fn role_column(text: &str) -> Result<Role, DbError> {
    text.parse()
        .map_err(|error: UnknownRole| DbError::Query(error.to_string()))
}

/// What a login needs to know about a user.
#[derive(Clone)]
pub struct LoginUser {
    pub user_id: UserId,
    pub password_hash: String,
    /// The active tenants of the user, with their names.
    pub memberships: Vec<(TenantId, String, Role)>,
}

/// Without the password hash, which must not reach a log.
impl fmt::Debug for LoginUser {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LoginUser")
            .field("user_id", &self.user_id)
            .field("memberships", &self.memberships)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThrottleOutcome {
    /// The attempt is counted.
    Allowed,
    /// Nothing is counted.
    Blocked { retry_after: Duration },
}

impl Db {
    /// The user with this e-mail address, in whatever case it is written.
    pub async fn login_lookup(&self, email: &str) -> Result<Option<LoginUser>, DbError> {
        // One row per membership; one with nulls for a user without any.
        type Row = (Uuid, String, Option<Uuid>, Option<String>, Option<String>);
        let rows: Vec<Row> = sqlx::query_as(
            "SELECT user_id, password_hash, tenant_id, tenant_name, role FROM login_lookup($1)",
        )
        .bind(email)
        .fetch_all(&self.pool)
        .await
        .map_err(query_error)?;
        let mut user: Option<LoginUser> = None;
        for (user_id, password_hash, tenant, name, role) in rows {
            let user = user.get_or_insert_with(|| LoginUser {
                user_id: UserId(user_id),
                password_hash,
                memberships: Vec::new(),
            });
            if let (Some(tenant), Some(name), Some(role)) = (tenant, name, role) {
                user.memberships
                    .push((TenantId(tenant), name, role_column(&role)?));
            }
        }
        Ok(user)
    }

    /// Counts one login attempt under every key, or under none when a key has
    /// reached its limit in the current window. Call it before checking the
    /// password: then attempts made at the same time cannot exceed a limit.
    ///
    /// `limits` has one entry per key. The keys are opaque: pass hashes.
    pub async fn throttle_attempt(
        &self,
        keys: &[String],
        limits: &[u32],
        window: Duration,
    ) -> Result<ThrottleOutcome, DbError> {
        if keys.is_empty() || keys.len() != limits.len() {
            return Err(DbError::InvalidArgument("one limit per key, at least one"));
        }
        if limits.contains(&0) || window.is_zero() {
            return Err(DbError::InvalidArgument("a limit or the window is zero"));
        }
        let limits: Vec<i64> = limits.iter().copied().map(i64::from).collect();
        let retry_after: Option<f64> = sqlx::query_scalar("SELECT throttle_attempt($1, $2, $3)")
            .bind(keys)
            .bind(limits)
            .bind(window.as_secs_f64())
            .fetch_one(&self.pool)
            .await
            .map_err(query_error)?;
        Ok(match retry_after {
            None => ThrottleOutcome::Allowed,
            Some(seconds) => ThrottleOutcome::Blocked {
                retry_after: Duration::try_from_secs_f64(seconds).unwrap_or(window),
            },
        })
    }

    /// After a successful login: forgets the keys in `clear` and takes one attempt
    /// back off those in `uncount`.
    pub async fn throttle_forgive(
        &self,
        clear: &[String],
        uncount: &[String],
    ) -> Result<(), DbError> {
        sqlx::query("SELECT throttle_forgive($1, $2)")
            .bind(clear)
            .bind(uncount)
            .execute(&self.pool)
            .await
            .map_err(query_error)?;
        Ok(())
    }
}
