//! Creates tenants and users as the owner of the tables: for `devtool seed` and
//! tests, never for a service.

use serde_json::json;
use sqlx::{Connection, PgConnection, Postgres, Transaction};
use uuid::Uuid;

use crate::audit::{self, Entry};
use crate::tenant::set_tenant;
use crate::users::role_column;
use crate::{
    Actor, DbError, OWNER_URL, Role, SigningKeyId, TenantId, TenantStatus, UserId, connect_error,
    parse_url, query_error,
};

/// A connection of the owner. It obeys row-level security as well: every method
/// sets the tenant it works in.
pub struct Provisioner {
    connection: PgConnection,
}

/// The public half of a tenant's job-signing key.
#[derive(Clone, Debug)]
pub struct SigningKey {
    pub id: SigningKeyId,
    pub public_key: Vec<u8>,
}

impl Provisioner {
    pub async fn connect(owner_url: &str) -> Result<Self, DbError> {
        let connection = PgConnection::connect_with(&parse_url(owner_url, OWNER_URL)?)
            .await
            .map_err(|error| connect_error(error, OWNER_URL))?;
        Ok(Provisioner { connection })
    }

    pub async fn create_tenant(&mut self, name: &str) -> Result<TenantId, DbError> {
        // First the ID: the new row must belong to the tenant that is set.
        let id: Uuid = sqlx::query_scalar("SELECT uuidv7()")
            .fetch_one(&mut self.connection)
            .await
            .map_err(query_error)?;
        let tenant = TenantId(id);
        let mut tx = self.begin(tenant).await?;
        sqlx::query("INSERT INTO tenants (id, name) VALUES ($1, $2)")
            .bind(id)
            .bind(name)
            .execute(&mut *tx)
            .await
            .map_err(query_error)?;
        let entry = Entry {
            action: "tenant.created",
            target_type: "tenant",
            target_id: id,
            details: json!({ "name": name }),
        };
        audit::record(&mut tx, tenant, Actor::System, entry).await?;
        tx.commit().await.map_err(query_error)?;
        Ok(tenant)
    }

    /// The oldest tenant with this name: names are not unique.
    pub async fn find_tenant_by_name(&mut self, name: &str) -> Result<Option<TenantId>, DbError> {
        let mut tx = self.connection.begin().await.map_err(query_error)?;
        // No tenant is known yet, and without one the owner sees no row. This role
        // has a policy for it; the owner is a member, or the migration that gives
        // it the functions would have failed.
        sqlx::query("SET LOCAL ROLE patchfleet_definer")
            .execute(&mut *tx)
            .await
            .map_err(query_error)?;
        let id: Option<Uuid> =
            sqlx::query_scalar("SELECT id FROM public.tenants WHERE name = $1 ORDER BY id LIMIT 1")
                .bind(name)
                .fetch_optional(&mut *tx)
                .await
                .map_err(query_error)?;
        tx.commit().await.map_err(query_error)?;
        Ok(id.map(TenantId))
    }

    /// Suspends a tenant or makes it active again. A status that the tenant has
    /// already is no change and no audit entry.
    pub async fn set_tenant_status(
        &mut self,
        tenant: TenantId,
        status: TenantStatus,
    ) -> Result<(), DbError> {
        let mut tx = self.begin(tenant).await?;
        // Locked, so that the status cannot change before the update.
        let current: Option<String> =
            sqlx::query_scalar("SELECT status FROM tenants WHERE id = $1 FOR UPDATE")
                .bind(tenant.0)
                .fetch_optional(&mut *tx)
                .await
                .map_err(query_error)?;
        let current = current.ok_or(DbError::InvalidArgument("no such tenant"))?;
        if current == status.as_str() {
            return Ok(());
        }
        sqlx::query("UPDATE tenants SET status = $2 WHERE id = $1")
            .bind(tenant.0)
            .bind(status.as_str())
            .execute(&mut *tx)
            .await
            .map_err(query_error)?;
        let entry = Entry {
            action: "tenant.status_changed",
            target_type: "tenant",
            target_id: tenant.0,
            details: json!({ "from": current, "to": status.as_str() }),
        };
        audit::record(&mut tx, tenant, Actor::System, entry).await?;
        tx.commit().await.map_err(query_error)
    }

    /// Creates a user, with the audit entry in `tenant`. It is not a member yet:
    /// see [`add_membership`](Self::add_membership).
    pub async fn create_user(
        &mut self,
        tenant: TenantId,
        email: &str,
        password_hash: &str,
    ) -> Result<UserId, DbError> {
        let mut tx = self.begin(tenant).await?;
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO users (email, password_hash) VALUES (lower($1), $2) RETURNING id",
        )
        .bind(email)
        .bind(password_hash)
        .fetch_one(&mut *tx)
        .await
        .map_err(query_error)?;
        let entry = Entry {
            action: "user.created",
            target_type: "user",
            target_id: id,
            details: json!({}),
        };
        audit::record(&mut tx, tenant, Actor::System, entry).await?;
        tx.commit().await.map_err(query_error)?;
        Ok(UserId(id))
    }

    pub async fn find_user_by_email(&mut self, email: &str) -> Result<Option<UserId>, DbError> {
        let id: Option<Uuid> = sqlx::query_scalar("SELECT id FROM users WHERE email = lower($1)")
            .bind(email)
            .fetch_optional(&mut self.connection)
            .await
            .map_err(query_error)?;
        Ok(id.map(UserId))
    }

    /// The stored PHC string of a user's password.
    pub async fn password_hash(&mut self, user: UserId) -> Result<String, DbError> {
        sqlx::query_scalar("SELECT password_hash FROM users WHERE id = $1")
            .bind(user.0)
            .fetch_one(&mut self.connection)
            .await
            .map_err(query_error)
    }

    /// The user's role in the tenant; `None` when it is not a member.
    pub async fn membership_role(
        &mut self,
        tenant: TenantId,
        user: UserId,
    ) -> Result<Option<Role>, DbError> {
        let mut tx = self.begin(tenant).await?;
        // The condition on the tenant: as in `active_signing_key`.
        let role: Option<String> = sqlx::query_scalar(
            "SELECT role FROM memberships WHERE tenant_id = $1 AND user_id = $2",
        )
        .bind(tenant.0)
        .bind(user.0)
        .fetch_optional(&mut *tx)
        .await
        .map_err(query_error)?;
        tx.commit().await.map_err(query_error)?;
        role.as_deref().map(role_column).transpose()
    }

    pub async fn add_membership(
        &mut self,
        tenant: TenantId,
        user: UserId,
        role: Role,
    ) -> Result<(), DbError> {
        let mut tx = self.begin(tenant).await?;
        sqlx::query("INSERT INTO memberships (tenant_id, user_id, role) VALUES ($1, $2, $3)")
            .bind(tenant.0)
            .bind(user.0)
            .bind(role.as_str())
            .execute(&mut *tx)
            .await
            .map_err(query_error)?;
        // A membership has no ID of its own.
        let entry = Entry {
            action: "membership.created",
            target_type: "user",
            target_id: user.0,
            details: json!({ "role": role.as_str() }),
        };
        audit::record(&mut tx, tenant, Actor::System, entry).await?;
        tx.commit().await.map_err(query_error)
    }

    /// Fails when the tenant has an active key.
    pub async fn add_signing_key(
        &mut self,
        tenant: TenantId,
        public_key: &[u8],
        kms_key_ref: Option<&str>,
    ) -> Result<SigningKeyId, DbError> {
        let mut tx = self.begin(tenant).await?;
        let id: Uuid = sqlx::query_scalar(
            "INSERT INTO tenant_signing_keys (tenant_id, public_key, kms_key_ref)
             VALUES ($1, $2, $3) RETURNING id",
        )
        .bind(tenant.0)
        .bind(public_key)
        .bind(kms_key_ref)
        .fetch_one(&mut *tx)
        .await
        .map_err(query_error)?;
        let entry = Entry {
            action: "signing_key.created",
            target_type: "signing_key",
            target_id: id,
            details: json!({}),
        };
        audit::record(&mut tx, tenant, Actor::System, entry).await?;
        tx.commit().await.map_err(query_error)?;
        Ok(SigningKeyId(id))
    }

    pub async fn active_signing_key(
        &mut self,
        tenant: TenantId,
    ) -> Result<Option<SigningKey>, DbError> {
        let mut tx = self.begin(tenant).await?;
        // The condition on the tenant is for an owner that is a superuser: no
        // policy holds it back.
        let row: Option<(Uuid, Vec<u8>)> = sqlx::query_as(
            "SELECT id, public_key FROM tenant_signing_keys
             WHERE tenant_id = $1 AND status = 'active'",
        )
        .bind(tenant.0)
        .fetch_optional(&mut *tx)
        .await
        .map_err(query_error)?;
        tx.commit().await.map_err(query_error)?;
        Ok(row.map(|(id, public_key)| SigningKey {
            id: SigningKeyId(id),
            public_key,
        }))
    }

    async fn begin(&mut self, tenant: TenantId) -> Result<Transaction<'_, Postgres>, DbError> {
        let mut tx = self.connection.begin().await.map_err(query_error)?;
        set_tenant(&mut tx, tenant).await?;
        Ok(tx)
    }
}
