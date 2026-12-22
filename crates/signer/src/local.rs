//! A development key in a file.

use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use p256::ecdsa::signature::Signer as _;
use p256::ecdsa::{Signature, SigningKey};
use p256::elliptic_curve::Generate;
use p256::elliptic_curve::pkcs8::{DecodePrivateKey, EncodePrivateKey, LineEnding};
use p256::elliptic_curve::zeroize::Zeroizing;
use patchfleet_appenv::AppEnv;
use patchfleet_protocol::encoding::public_key_to_sec1;
use sha2::{Digest, Sha256};

use crate::{SignError, Signer};

/// The key file is readable and writable by its owner only.
const KEY_FILE_MODE: u32 = 0o600;
/// Permission bits that give anyone but the owner access.
const OTHERS_MODE: u32 = 0o077;
/// How many temporary names are tried before a new key is refused.
const TEMPORARY_ATTEMPTS: u64 = 16;

/// Numbers the temporary key files of this process.
static COUNTER: AtomicU64 = AtomicU64::new(0);

/// Why the local key could not be used. No variant carries anything read from
/// the key file.
#[derive(Debug, thiserror::Error)]
pub enum LocalSignerError {
    /// `APP_ENV` is not `local`.
    #[error("LocalSigner is only for APP_ENV=local")]
    NotLocal,
    /// Others than the owner can access the key file.
    #[error("{} is accessible to other users; run `chmod 600` on it", path.display())]
    Exposed {
        /// The key file.
        path: PathBuf,
    },
    /// The file does not hold a PKCS#8 PEM P-256 private key.
    #[error("{} does not hold a P-256 private key", path.display())]
    Invalid {
        /// The key file.
        path: PathBuf,
    },
    /// No new key could be made.
    #[error("cannot generate a key")]
    Generate,
    /// Every temporary name for the key file is taken, by files left from
    /// earlier runs. Those files are not touched.
    #[error("cannot write a key: every temporary name {}.<pid>-<n>.tmp is taken; remove the stale files", path.display())]
    TemporaryNamesTaken {
        /// The key file.
        path: PathBuf,
    },
    /// The key file could not be read or written.
    #[error("cannot use the key file {}: {source}", path.display())]
    Io {
        /// The key file.
        path: PathBuf,
        /// What the operating system reported.
        source: io::Error,
    },
}

/// A [`Signer`] whose key is a file on a developer's machine.
pub struct LocalSigner {
    key: SigningKey,
    key_id: String,
}

impl fmt::Debug for LocalSigner {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LocalSigner")
            .field("key_id", &self.key_id)
            .finish_non_exhaustive()
    }
}

impl LocalSigner {
    /// Reads the key at `path`, first generating it if there is no file. The
    /// directory must exist. An existing file is never written to.
    pub fn load_or_generate(path: &Path, app_env: AppEnv) -> Result<Self, LocalSignerError> {
        // `AppEnv` has one value today. One added later is refused here.
        Self::load_if_local(path, matches!(app_env, AppEnv::Local))
    }

    fn load_if_local(path: &Path, local: bool) -> Result<Self, LocalSignerError> {
        if !local {
            return Err(LocalSignerError::NotLocal);
        }
        let io_error = |source| LocalSignerError::Io {
            path: path.to_owned(),
            source,
        };
        let file = match File::open(path) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                generate(path)?;
                File::open(path).map_err(io_error)?
            }
            Err(error) => return Err(io_error(error)),
        };
        read(file, path)
    }
}

/// Reads the key from the open file, after checking the permissions of that
/// same file.
fn read(mut file: File, path: &Path) -> Result<LocalSigner, LocalSignerError> {
    let io_error = |source| LocalSignerError::Io {
        path: path.to_owned(),
        source,
    };
    let mode = file.metadata().map_err(io_error)?.permissions().mode();
    if mode & OTHERS_MODE != 0 {
        return Err(LocalSignerError::Exposed {
            path: path.to_owned(),
        });
    }
    let mut pem = Zeroizing::new(String::new());
    file.read_to_string(&mut pem).map_err(io_error)?;
    let key = SigningKey::from_pkcs8_pem(&pem).map_err(|_| LocalSignerError::Invalid {
        path: path.to_owned(),
    })?;
    let fingerprint: String = Sha256::digest(public_key_to_sec1(key.verifying_key()))
        .iter()
        .take(8)
        .map(|byte| format!("{byte:02x}"))
        .collect();
    Ok(LocalSigner {
        key,
        key_id: format!("local-{fingerprint}"),
    })
}

/// Writes a new key to `path`, unless a file is there by then.
///
/// The key is written to a private file beside `path`, which is then linked to
/// `path`. So `path` never exists half written or readable by others, and
/// linking, unlike renaming, does not replace a file.
fn generate(path: &Path) -> Result<(), LocalSignerError> {
    let io_error = |source| LocalSignerError::Io {
        path: path.to_owned(),
        source,
    };
    let key = SigningKey::try_generate().map_err(|_| LocalSignerError::Generate)?;
    let pem = key
        .to_pkcs8_pem(LineEnding::LF)
        .map_err(|_| LocalSignerError::Generate)?;

    let (mut file, temporary) = create_temporary(path)?;
    let linked = file
        .write_all(pem.as_bytes())
        .and_then(|()| file.sync_all())
        .and_then(|()| match fs::hard_link(&temporary, path) {
            // Another process created the key first; that one is used.
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(()),
            result => result,
        });
    let removed = fs::remove_file(&temporary);
    linked.and(removed).map_err(io_error)
}

/// Creates a new private file beside `path`. A name that is taken, perhaps by
/// a file left by a crashed run, is skipped: only names this process creates
/// are ever written to.
fn create_temporary(path: &Path) -> Result<(File, PathBuf), LocalSignerError> {
    for _ in 0..TEMPORARY_ATTEMPTS {
        let mut temporary = path.as_os_str().to_owned();
        temporary.push(format!(
            ".{}-{}.tmp",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let temporary = PathBuf::from(temporary);
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(KEY_FILE_MODE)
            .open(&temporary)
        {
            Ok(file) => return Ok((file, temporary)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(source) => {
                return Err(LocalSignerError::Io {
                    path: path.to_owned(),
                    source,
                });
            }
        }
    }
    Err(LocalSignerError::TemporaryNamesTaken {
        path: path.to_owned(),
    })
}

impl Signer for LocalSigner {
    fn key_id(&self) -> &str {
        &self.key_id
    }

    fn public_key_sec1(&self) -> [u8; 65] {
        public_key_to_sec1(self.key.verifying_key())
    }

    async fn sign(&self, message: &[u8]) -> Result<Vec<u8>, SignError> {
        let signature: Signature = self.key.try_sign(message).map_err(|_| SignError)?;
        Ok(signature.to_der().as_bytes().to_vec())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // `AppEnv` has no value but `Local`, so the refusal is tested one step in.
    #[test]
    fn local_signer_refuses_to_load_outside_local() {
        let path = std::env::temp_dir().join(format!(
            "patchfleet-signer-not-local-{}.pem",
            std::process::id()
        ));
        let result = LocalSigner::load_if_local(&path, false);
        assert!(matches!(result, Err(LocalSignerError::NotLocal)));
        assert!(!path.exists(), "the key file was created");
    }

    #[test]
    fn a_stale_temporary_file_does_not_block_key_creation() {
        let path = std::env::temp_dir().join(format!(
            "patchfleet-signer-stale-{}.pem",
            std::process::id()
        ));
        // The name the next generation tries first, left behind by a crashed run.
        let mut stale = path.as_os_str().to_owned();
        stale.push(format!(
            ".{}-{}.tmp",
            std::process::id(),
            COUNTER.load(Ordering::Relaxed)
        ));
        let stale = PathBuf::from(stale);
        fs::write(&stale, b"left by a crash").unwrap();

        let result = LocalSigner::load_or_generate(&path, AppEnv::Local);
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(fs::read(&stale).unwrap(), b"left by a crash");
        assert!(path.exists(), "the key file was not created");

        fs::remove_file(&stale).unwrap();
        fs::remove_file(&path).unwrap();
    }
}
