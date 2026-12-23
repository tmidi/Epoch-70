//! Password hashing with Argon2id. Slow on purpose, so it runs on the threads for
//! blocking work.

use argon2::password_hash::phc::PasswordHash;
use argon2::password_hash::{PasswordHasher, PasswordVerifier};
use argon2::{Algorithm, Argon2, Params, Version};
use rand::TryRng;
use rand::rngs::SysRng;
use tokio::task::spawn_blocking;

const MEMORY_KIB: u32 = 19 * 1024;
const ITERATIONS: u32 = 2;
const LANES: u32 = 1;
const SALT_BYTES: usize = 16;

/// A hash with the parameters above that belongs to nobody. Checked when the user
/// is unknown, so that the answer takes as long as for a known one.
const DUMMY_HASH: &str = "$argon2id$v=19$m=19456,t=2,p=1$AAAAAAAAAAAAAAAAAAAAAA$\
                          AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";

/// Why a password could not be hashed. Says nothing about the password.
#[derive(Debug, thiserror::Error)]
#[error("cannot hash the password: {0}")]
pub struct HashError(String);

/// Hashes a new password. The result is a PHC string.
pub async fn hash(password: String) -> Result<String, HashError> {
    spawn_blocking(move || {
        let failed = |error: &dyn std::fmt::Display| HashError(error.to_string());
        let params =
            Params::new(MEMORY_KIB, ITERATIONS, LANES, None).map_err(|error| failed(&error))?;
        let mut salt = [0; SALT_BYTES];
        SysRng
            .try_fill_bytes(&mut salt)
            .map_err(|error| failed(&error))?;
        let hash: PasswordHash = Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
            .hash_password_with_salt(password.as_bytes(), &salt)
            .map_err(|error| failed(&error))?;
        Ok(hash.to_string())
    })
    .await
    .map_err(|error| HashError(error.to_string()))?
}

/// Whether `password` is the one that `phc` was made from. `None`, for an unknown
/// user, takes as long and is never right.
pub async fn verify(password: String, phc: Option<String>) -> bool {
    spawn_blocking(move || {
        let known = phc.is_some();
        let Ok(hash) = PasswordHash::new(phc.as_deref().unwrap_or(DUMMY_HASH)) else {
            return false;
        };
        // The parameters are the hash's own.
        let matches = Argon2::default().verify_password(password.as_bytes(), &hash);
        matches.is_ok() && known
    })
    .await
    .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn only_the_same_password_matches() {
        let phc = hash("hunter2".to_owned()).await.unwrap();
        assert!(verify("hunter2".to_owned(), Some(phc.clone())).await);
        assert!(!verify("hunter3".to_owned(), Some(phc.clone())).await);
        assert!(!verify(String::new(), Some(phc)).await);
        assert!(!verify("hunter2".to_owned(), Some("not a hash".to_owned())).await);
        assert!(!verify("hunter2".to_owned(), None).await);
    }

    #[tokio::test]
    async fn every_hash_has_its_own_salt() {
        let first = hash("hunter2".to_owned()).await.unwrap();
        let second = hash("hunter2".to_owned()).await.unwrap();
        assert_ne!(first, second);
    }

    /// Or an unknown user would be answered sooner than a known one.
    #[tokio::test]
    async fn the_dummy_hash_costs_as_much_as_a_real_one() {
        let real = hash("hunter2".to_owned()).await.unwrap();
        let real = PasswordHash::new(&real).unwrap();
        let dummy = PasswordHash::new(DUMMY_HASH).unwrap();
        assert_eq!(dummy.algorithm, real.algorithm);
        assert_eq!(dummy.version, real.version);
        assert_eq!(dummy.params, real.params);
        let lengths = |hash: &PasswordHash| {
            (
                hash.salt.as_ref().unwrap().len(),
                hash.hash.as_ref().unwrap().len(),
            )
        };
        assert_eq!(lengths(&dummy), lengths(&real));
    }
}
