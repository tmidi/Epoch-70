//! What an enrolled host keeps: its key, its IDs and its tenant's public key.
//!
//! A directory is enrolled when it holds all three files. Each is written whole or
//! not at all, and the private key is written last, so an enrollment that was cut
//! short is never taken for one.

use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use p256::ecdsa::{SigningKey, VerifyingKey};
use p256::elliptic_curve::pkcs8::{DecodePrivateKey, DecodePublicKey};
use p256::elliptic_curve::zeroize::Zeroizing;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

const KEY_FILE: &str = "host_key.pem";
const HOST_FILE: &str = "host.json";
const TENANT_KEY_FILE: &str = "tenant_signing_key.pem";

/// The directory is for its owner only.
const DIRECTORY_MODE: u32 = 0o700;
/// So is every file in it.
const FILE_MODE: u32 = 0o600;
/// Permission bits that give anyone but the owner access.
const OTHERS_MODE: u32 = 0o077;
/// How many temporary names are tried before a file is given up.
const TEMPORARY_ATTEMPTS: u64 = 16;
/// Far more than any of the three files holds.
const MAX_FILE_BYTES: u64 = 16 * 1024;

/// Numbers the temporary files of this process.
static COUNTER: AtomicU64 = AtomicU64::new(0);

/// Why the state directory cannot be used. No variant carries anything read from
/// a file.
#[derive(Debug, thiserror::Error)]
pub enum StateError {
    /// Something else is at the path of the directory.
    #[error("{} is not a directory", path.display())]
    NotADirectory {
        /// The state directory.
        path: PathBuf,
    },
    /// Others than the owner can access the directory or the key file.
    #[error("{} is accessible to other users; its mode must give them nothing", path.display())]
    Exposed {
        /// The directory or the key file.
        path: PathBuf,
    },
    /// A file of an enrollment is there already.
    #[error("{} exists: this directory holds an earlier enrollment; use another one or remove its files", path.display())]
    AlreadyEnrolled {
        /// The file that is there.
        path: PathBuf,
    },
    /// A file of an enrollment is missing.
    #[error("{} is missing: this host is not enrolled", path.display())]
    NotEnrolled {
        /// The missing file.
        path: PathBuf,
    },
    /// A file does not hold what it should.
    #[error("{} is damaged", path.display())]
    Invalid {
        /// The file.
        path: PathBuf,
    },
    /// The directory or a file could not be read or written.
    #[error("cannot use {}: {source}", path.display())]
    Io {
        /// What was being used.
        path: PathBuf,
        /// What the operating system reported.
        source: io::Error,
    },
}

/// What `host.json` holds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostRecord {
    /// The ID the host signs its requests with.
    pub host_id: Uuid,
    /// The tenant the host belongs to.
    pub tenant_id: Uuid,
    /// The URL of the server the host enrolled with.
    pub server: String,
}

/// What an enrolled host needs to make requests.
pub(crate) struct Enrolled {
    pub key: SigningKey,
    pub host: HostRecord,
}

/// The files of an enrollment, as they are written.
pub(crate) struct NewState<'a> {
    pub key_pem: &'a str,
    pub host: &'a HostRecord,
    pub tenant_key_pem: &'a str,
}

/// The directory in which a host keeps its enrollment.
#[derive(Debug, Clone)]
pub struct StateDir {
    path: PathBuf,
}

impl StateDir {
    /// The state directory at `path`. Nothing is read or written yet.
    pub fn new(path: impl Into<PathBuf>) -> Self {
        StateDir { path: path.into() }
    }

    /// The private key.
    pub fn key_path(&self) -> PathBuf {
        self.path.join(KEY_FILE)
    }

    /// The host's IDs and its server.
    pub fn host_path(&self) -> PathBuf {
        self.path.join(HOST_FILE)
    }

    /// The public key that signs the tenant's jobs.
    pub fn tenant_key_path(&self) -> PathBuf {
        self.path.join(TENANT_KEY_FILE)
    }

    /// Fails when a host may not enroll here: a file of an enrollment exists, or
    /// the directory is there and not private.
    pub fn ensure_unenrolled(&self) -> Result<(), StateError> {
        self.check_directory()?;
        for path in [self.key_path(), self.host_path(), self.tenant_key_path()] {
            match fs::symlink_metadata(&path) {
                Ok(_) => return Err(StateError::AlreadyEnrolled { path }),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(source) => return Err(StateError::Io { path, source }),
            }
        }
        Ok(())
    }

    /// Creates the directory if it is not there, and makes sure that a file can be
    /// written into it and linked, as [`write`](Self::write) does: to find out
    /// after the server has counted a token use would be too late.
    pub(crate) fn prepare(&self) -> Result<(), StateError> {
        let io_error = |source| StateError::Io {
            path: self.path.clone(),
            source,
        };
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent).map_err(io_error)?;
        }
        match DirBuilder::new().mode(DIRECTORY_MODE).create(&self.path) {
            // The umask may have taken the owner's bits away.
            Ok(()) => fs::set_permissions(&self.path, fs::Permissions::from_mode(DIRECTORY_MODE))
                .map_err(io_error)?,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                self.check_directory()?;
            }
            Err(source) => return Err(io_error(source)),
        }
        let (_, probe) = create_temporary(&self.host_path())?;
        let mut second = probe.clone().into_os_string();
        second.push(".link");
        // Not every filesystem has hard links.
        let linked = fs::hard_link(&probe, &second).and_then(|()| fs::remove_file(&second));
        // The link's name goes first: while it is there, so is the name it was
        // made from, which no later run takes.
        let removed = fs::remove_file(&probe);
        linked.and(removed).map_err(io_error)
    }

    /// Writes the three files, the key last. None of them is ever replaced. On
    /// failure, the files that this call wrote are removed again.
    pub(crate) fn write(&self, state: &NewState) -> Result<(), StateError> {
        let mut host = serde_json::to_vec(state.host).map_err(|error| StateError::Io {
            path: self.host_path(),
            source: error.into(),
        })?;
        host.push(b'\n');
        let files = [
            (self.host_path(), host.as_slice()),
            (self.tenant_key_path(), state.tenant_key_pem.as_bytes()),
            (self.key_path(), state.key_pem.as_bytes()),
        ];
        let mut written = Vec::new();
        let result = files
            .into_iter()
            .try_for_each(|(path, bytes)| {
                write_new(&path, bytes)?;
                written.push(path);
                Ok(())
            })
            // The names last too, not only what the files hold.
            .and_then(|()| {
                File::open(&self.path)
                    .and_then(|directory| directory.sync_all())
                    .map_err(|source| StateError::Io {
                        path: self.path.clone(),
                        source,
                    })
            });
        if result.is_err() {
            for path in written {
                // The first error is the one to report.
                let _ = fs::remove_file(path);
            }
        }
        result
    }

    /// Reads the enrollment. All three files must be there and sound.
    pub(crate) fn load(&self) -> Result<Enrolled, StateError> {
        self.check_directory()?;
        let invalid = |path| StateError::Invalid { path };

        let path = self.key_path();
        let (pem, mode) = read(&path)?;
        if mode & OTHERS_MODE != 0 {
            return Err(StateError::Exposed { path });
        }
        let key = SigningKey::from_pkcs8_pem(&pem).map_err(|_| invalid(path))?;

        let path = self.host_path();
        let (json, _) = read(&path)?;
        let host = serde_json::from_str(&json).map_err(|_| invalid(path))?;

        // Not used to make requests, but without it the host is not enrolled.
        let path = self.tenant_key_path();
        let (pem, _) = read(&path)?;
        VerifyingKey::from_public_key_pem(&pem).map_err(|_| invalid(path))?;

        Ok(Enrolled { key, host })
    }

    /// Fails when something is at the path that is not a private directory.
    fn check_directory(&self) -> Result<(), StateError> {
        let path = self.path.clone();
        match fs::metadata(&path) {
            Ok(found) if !found.is_dir() => Err(StateError::NotADirectory { path }),
            Ok(found) if found.permissions().mode() & OTHERS_MODE != 0 => {
                Err(StateError::Exposed { path })
            }
            Ok(_) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(source) => Err(StateError::Io { path, source }),
        }
    }
}

/// The text of the file at `path` and the permissions of that same file.
fn read(path: &Path) -> Result<(Zeroizing<String>, u32), StateError> {
    let io_error = |source| StateError::Io {
        path: path.to_owned(),
        source,
    };
    let file = File::open(path).map_err(|source| {
        if source.kind() == io::ErrorKind::NotFound {
            StateError::NotEnrolled {
                path: path.to_owned(),
            }
        } else {
            io_error(source)
        }
    })?;
    let mode = file.metadata().map_err(io_error)?.permissions().mode();
    let mut text = Zeroizing::new(String::new());
    file.take(MAX_FILE_BYTES)
        .read_to_string(&mut text)
        .map_err(io_error)?;
    Ok((text, mode))
}

/// Writes `bytes` to a new private file at `path`.
///
/// They are written to a private file beside `path`, which is then linked to
/// `path`. So `path` never exists half written or readable by others, and
/// linking, unlike renaming, does not replace a file.
fn write_new(path: &Path, bytes: &[u8]) -> Result<(), StateError> {
    let (mut file, temporary) = create_temporary(path)?;
    let linked = file
        .write_all(bytes)
        .and_then(|()| file.sync_all())
        .and_then(|()| fs::hard_link(&temporary, path));
    // Whether the file was written is what the link says. A temporary name that
    // cannot be removed stays behind, private like the file, and undoes nothing:
    // reporting it as a failure would leave a file that the caller takes for
    // never written.
    let _ = fs::remove_file(&temporary);
    linked.map_err(|source| {
        let path = path.to_owned();
        if source.kind() == io::ErrorKind::AlreadyExists {
            StateError::AlreadyEnrolled { path }
        } else {
            StateError::Io { path, source }
        }
    })
}

/// Creates a new private file beside `path`. A name that is taken, perhaps by
/// a file left by a crashed run, is skipped: only names this process creates
/// are ever written to.
fn create_temporary(path: &Path) -> Result<(File, PathBuf), StateError> {
    let io_error = |source| StateError::Io {
        path: path.to_owned(),
        source,
    };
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
            .mode(FILE_MODE)
            .open(&temporary)
        {
            Ok(file) => return Ok((file, temporary)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(source) => return Err(io_error(source)),
        }
    }
    Err(io_error(io::ErrorKind::AlreadyExists.into()))
}

#[cfg(test)]
mod tests {
    use p256::elliptic_curve::Generate;
    use p256::elliptic_curve::pkcs8::{EncodePrivateKey, EncodePublicKey, LineEnding};

    use super::*;

    /// A path that does not exist, in a directory of its own that is removed at
    /// the end.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> Self {
            let path = std::env::temp_dir().join(format!("patchfleet-state-{}", Uuid::new_v4()));
            fs::create_dir(&path).unwrap();
            Scratch(path)
        }

        fn state(&self) -> StateDir {
            StateDir::new(self.0.join("state"))
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn mode(path: &Path) -> u32 {
        fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    fn set_mode(path: &Path, mode: u32) {
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }

    fn write(state: &StateDir) -> Result<(), StateError> {
        let key = SigningKey::try_generate().unwrap();
        state.write(&NewState {
            key_pem: &key.to_pkcs8_pem(LineEnding::LF).unwrap(),
            host: &HostRecord {
                host_id: Uuid::new_v4(),
                tenant_id: Uuid::new_v4(),
                server: "https://h.example/".to_owned(),
            },
            tenant_key_pem: &key
                .verifying_key()
                .to_public_key_pem(LineEnding::LF)
                .unwrap(),
        })
    }

    fn entries(path: &Path) -> Vec<String> {
        let mut names: Vec<_> = fs::read_dir(path)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn what_is_written_is_private_and_reads_back() {
        let scratch = Scratch::new();
        let state = scratch.state();
        state.prepare().unwrap();
        assert_eq!(mode(&state.path), 0o700);
        assert!(entries(&state.path).is_empty(), "the probe was left");

        write(&state).unwrap();

        assert_eq!(entries(&state.path), [HOST_FILE, KEY_FILE, TENANT_KEY_FILE]);
        for file in [state.key_path(), state.host_path(), state.tenant_key_path()] {
            assert_eq!(mode(&file), 0o600, "{}", file.display());
        }
        assert_eq!(state.load().unwrap().host.server, "https://h.example/");
    }

    #[test]
    fn an_enrollment_with_a_file_missing_is_not_loaded() {
        let scratch = Scratch::new();
        let state = scratch.state();
        state.prepare().unwrap();
        write(&state).unwrap();
        for file in [state.key_path(), state.host_path(), state.tenant_key_path()] {
            let aside = file.with_extension("aside");
            fs::rename(&file, &aside).unwrap();
            assert!(
                matches!(state.load(), Err(StateError::NotEnrolled { .. })),
                "{}",
                file.display()
            );
            fs::write(&file, b"cut short").unwrap();
            set_mode(&file, 0o600);
            assert!(
                matches!(state.load(), Err(StateError::Invalid { .. })),
                "{}",
                file.display()
            );
            fs::rename(&aside, &file).unwrap();
        }
    }

    #[test]
    fn any_file_of_an_enrollment_refuses_another() {
        for name in [KEY_FILE, HOST_FILE, TENANT_KEY_FILE] {
            let scratch = Scratch::new();
            let state = scratch.state();
            state.prepare().unwrap();
            // A link that leads nowhere is a file that is there.
            std::os::unix::fs::symlink("/nowhere", state.path.join(name)).unwrap();
            assert!(
                matches!(
                    state.ensure_unenrolled(),
                    Err(StateError::AlreadyEnrolled { .. })
                ),
                "{name}"
            );
        }
    }

    #[test]
    fn a_file_that_is_there_is_never_replaced_and_the_others_are_removed() {
        let scratch = Scratch::new();
        let state = scratch.state();
        state.prepare().unwrap();
        // The last one to be written.
        fs::write(state.key_path(), b"someone else's").unwrap();
        assert!(matches!(
            write(&state),
            Err(StateError::AlreadyEnrolled { .. })
        ));
        assert_eq!(entries(&state.path), [KEY_FILE]);
        assert_eq!(fs::read(state.key_path()).unwrap(), b"someone else's");
    }

    #[test]
    fn a_stale_temporary_file_is_left_alone_and_does_not_block() {
        let scratch = Scratch::new();
        let state = scratch.state();
        state.prepare().unwrap();
        // Every name that the next writes of this process could try first.
        let next = COUNTER.load(Ordering::Relaxed);
        let stale: Vec<_> = (next..next + 3)
            .map(|number| {
                let name = format!("{HOST_FILE}.{}-{number}.tmp", std::process::id());
                let path = state.path.join(name);
                fs::write(&path, b"left by a crash").unwrap();
                path
            })
            .collect();
        write(&state).unwrap();
        for path in stale {
            assert_eq!(fs::read(&path).unwrap(), b"left by a crash");
        }
    }

    #[test]
    fn a_directory_that_others_can_access_is_refused_and_not_changed() {
        for wider in [0o755, 0o750, 0o701, 0o770] {
            let scratch = Scratch::new();
            let state = scratch.state();
            fs::create_dir(&state.path).unwrap();
            set_mode(&state.path, wider);
            for result in [state.ensure_unenrolled(), state.prepare()] {
                assert!(
                    matches!(result, Err(StateError::Exposed { .. })),
                    "{wider:o}"
                );
            }
            assert_eq!(mode(&state.path), wider);
        }
    }

    #[test]
    fn a_key_that_others_can_read_is_not_loaded() {
        let scratch = Scratch::new();
        let state = scratch.state();
        state.prepare().unwrap();
        write(&state).unwrap();
        set_mode(&state.key_path(), 0o640);
        assert!(matches!(state.load(), Err(StateError::Exposed { .. })));
    }

    #[test]
    fn a_file_where_the_directory_belongs_is_refused() {
        let scratch = Scratch::new();
        let state = scratch.state();
        fs::write(&state.path, b"").unwrap();
        assert!(matches!(
            state.ensure_unenrolled(),
            Err(StateError::NotADirectory { .. })
        ));
    }
}
