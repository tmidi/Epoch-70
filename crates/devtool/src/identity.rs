//! Creates what a login and an enrollment need on a developer's machine: a
//! tenant, its job-signing key and an admin user. Safe to run again.
//!
//! Each step looks before it writes, so that a run after one that stopped half
//! way completes it. Nothing that exists is replaced: not a key, not a password.

use std::fs::DirBuilder;
use std::io;
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};

use patchfleet_api::password;
use patchfleet_appenv::AppEnv;
use patchfleet_db::{DbError, Provisioner, Role, TenantId};
use patchfleet_signer::{LocalSigner, LocalSignerError, Signer};

use crate::Outcome;

/// Hexadecimal digits of the admin's password, as `just up` makes it.
const PASSWORD_DIGITS: usize = 32;
/// Only the owner may look into the directory of the key.
const KEY_DIRECTORY_MODE: u32 = 0o700;

/// Without `Debug`: the password and the URL must not reach a log.
pub struct IdentitySettings<'a> {
    /// The owner of the tables.
    pub owner_url: &'a str,
    pub tenant_name: &'a str,
    pub email: &'a str,
    pub password: &'a str,
    /// The private job-signing key. Its directory is created; the one above
    /// must exist.
    pub key_path: &'a Path,
    pub app_env: AppEnv,
}

#[derive(Debug)]
pub struct IdentityReport {
    /// The tenant, the key and the user, as in [`SeedReport`](crate::SeedReport).
    pub items: Vec<(String, Outcome)>,
    /// The user existed with another password than the one given, which it keeps.
    pub password_differs: bool,
}

/// Why the seed stopped. One line, without a password or a key.
#[derive(Debug, thiserror::Error)]
pub enum IdentityError {
    #[error("DEV_ADMIN_EMAIL is not set: run `just up`")]
    Email,
    #[error(
        "DEV_ADMIN_PASSWORD must be {PASSWORD_DIGITS} hexadecimal digits: delete its line \
         in dev/local.env, if there is one, and run `just up`"
    )]
    Password,
    #[error(
        "the database has a signing key for the tenant {tenant}, but {} is missing: \
         run `just reset`",
        path.display()
    )]
    KeyMissing { tenant: String, path: PathBuf },
    #[error(
        "{} holds another key than the database has for the tenant {tenant}: \
         run `just reset`",
        path.display()
    )]
    KeyDiffers { tenant: String, path: PathBuf },
    #[error("cannot use the key directory {}: {source}", path.display())]
    KeyDirectory { path: PathBuf, source: io::Error },
    #[error(transparent)]
    Key(#[from] LocalSignerError),
    #[error(transparent)]
    Hash(#[from] password::HashError),
    #[error(transparent)]
    Database(#[from] DbError),
}

/// Ensures the tenant, its signing key and its admin user exist, in this order.
pub async fn seed_identity(
    settings: IdentitySettings<'_>,
) -> Result<IdentityReport, IdentityError> {
    // Before anything is written.
    if settings.email.is_empty() {
        return Err(IdentityError::Email);
    }
    if settings.password.len() != PASSWORD_DIGITS
        || !settings
            .password
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit())
    {
        return Err(IdentityError::Password);
    }
    let mut provisioner = Provisioner::connect(settings.owner_url).await?;

    let (tenant, tenant_outcome) = ensure_tenant(&mut provisioner, settings.tenant_name).await?;
    let key_outcome = ensure_signing_key(&mut provisioner, tenant, &settings).await?;
    let (user_outcome, password_differs) =
        ensure_admin(&mut provisioner, tenant, &settings).await?;

    Ok(IdentityReport {
        items: vec![
            (format!("tenant {}", settings.tenant_name), tenant_outcome),
            (
                format!("signing key {}", settings.key_path.display()),
                key_outcome,
            ),
            (format!("user {}", settings.email), user_outcome),
        ],
        password_differs,
    })
}

async fn ensure_tenant(
    provisioner: &mut Provisioner,
    name: &str,
) -> Result<(TenantId, Outcome), DbError> {
    match provisioner.find_tenant_by_name(name).await? {
        Some(tenant) => Ok((tenant, Outcome::Exists)),
        None => Ok((provisioner.create_tenant(name).await?, Outcome::Created)),
    }
}

/// The tenant's active key in the database is the public half of the key file.
async fn ensure_signing_key(
    provisioner: &mut Provisioner,
    tenant: TenantId,
    settings: &IdentitySettings<'_>,
) -> Result<Outcome, IdentityError> {
    let path = settings.key_path;
    let stored = provisioner.active_signing_key(tenant).await?;
    // A link that leads nowhere counts as a file: the signer reports it.
    if path.symlink_metadata().is_err() {
        // A new key would not be the one the database has.
        if stored.is_some() {
            return Err(IdentityError::KeyMissing {
                tenant: settings.tenant_name.to_owned(),
                path: path.to_owned(),
            });
        }
        create_key_directory(path)?;
    }
    let signer = LocalSigner::load_or_generate(path, settings.app_env)?;
    let public_key = signer.public_key_sec1();
    match stored {
        None => {
            provisioner
                .add_signing_key(tenant, &public_key, None)
                .await?;
            Ok(Outcome::Created)
        }
        Some(stored) if stored.public_key == public_key => Ok(Outcome::Exists),
        Some(_) => Err(IdentityError::KeyDiffers {
            tenant: settings.tenant_name.to_owned(),
            path: path.to_owned(),
        }),
    }
}

fn create_key_directory(key_path: &Path) -> Result<(), IdentityError> {
    let Some(directory) = key_path.parent() else {
        return Ok(());
    };
    match DirBuilder::new().mode(KEY_DIRECTORY_MODE).create(directory) {
        Err(source) if source.kind() != io::ErrorKind::AlreadyExists => {
            Err(IdentityError::KeyDirectory {
                path: directory.to_owned(),
                source,
            })
        }
        _ => Ok(()),
    }
}

/// The user and its membership. Also says whether an existing user has another
/// password.
async fn ensure_admin(
    provisioner: &mut Provisioner,
    tenant: TenantId,
    settings: &IdentitySettings<'_>,
) -> Result<(Outcome, bool), IdentityError> {
    let (user, mut outcome, password_differs) =
        match provisioner.find_user_by_email(settings.email).await? {
            Some(user) => {
                let hash = provisioner.password_hash(user).await?;
                let matches = password::verify(settings.password.to_owned(), Some(hash)).await;
                (user, Outcome::Exists, !matches)
            }
            None => {
                let hash = password::hash(settings.password.to_owned()).await?;
                let user = provisioner
                    .create_user(tenant, settings.email, &hash)
                    .await?;
                (user, Outcome::Created, false)
            }
        };
    // A role that the user has already is left as it is.
    if !provisioner.is_member(tenant, user).await? {
        provisioner
            .add_membership(tenant, user, Role::Admin)
            .await?;
        outcome = Outcome::Created;
    }
    Ok((outcome, password_differs))
}
