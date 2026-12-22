//! The contract every `Signer` keeps, run for `LocalSigner`, and the rules of
//! its key file.

use std::fs::{self, Permissions};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

use patchfleet_appenv::AppEnv;
use patchfleet_signer::{LocalSigner, LocalSignerError, Signer, contract_suite};

/// A new empty directory, removed when dropped.
struct TempDir(PathBuf);

impl TempDir {
    fn new(name: &str) -> std::io::Result<Self> {
        let path = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path)?;
        Ok(Self(path))
    }

    fn key(&self) -> PathBuf {
        self.0.join("key.pem")
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn load(dir: &TempDir) -> Result<LocalSigner, LocalSignerError> {
    LocalSigner::load_or_generate(&dir.key(), AppEnv::Local)
}

#[tokio::test]
async fn local_signer_passes_the_contract() {
    let dir = TempDir::new("contract").unwrap();
    contract_suite(&load(&dir).unwrap()).await;
}

#[test]
fn the_key_file_is_private() {
    let dir = TempDir::new("private").unwrap();
    load(&dir).unwrap();
    let mode = fs::metadata(dir.key()).unwrap().permissions().mode();
    assert_eq!(mode & 0o7777, 0o600);
    let pem = fs::read_to_string(dir.key()).unwrap();
    assert!(pem.starts_with("-----BEGIN PRIVATE KEY-----\n"));
    // Nothing else is left behind, such as a second copy of the key.
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);
}

#[test]
fn loading_twice_gives_the_same_key() {
    let dir = TempDir::new("twice").unwrap();
    let first = load(&dir).unwrap();
    let pem = fs::read(dir.key()).unwrap();
    let second = load(&dir).unwrap();
    assert_eq!(first.public_key_sec1(), second.public_key_sec1());
    assert_eq!(first.key_id(), second.key_id());
    assert_eq!(fs::read(dir.key()).unwrap(), pem);
}

#[test]
fn loading_at_the_same_time_gives_one_key() {
    let dir = TempDir::new("race").unwrap();
    let keys: Vec<_> = std::thread::scope(|scope| {
        let loads: Vec<_> = (0..16)
            .map(|_| scope.spawn(|| load(&dir).unwrap().public_key_sec1()))
            .collect();
        loads.into_iter().map(|load| load.join().unwrap()).collect()
    });
    assert!(keys.iter().all(|key| *key == keys[0]));
    assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);
}

#[test]
fn a_world_readable_key_file_is_refused() {
    let dir = TempDir::new("readable").unwrap();
    load(&dir).unwrap();
    for mode in [0o644, 0o640, 0o604, 0o620] {
        fs::set_permissions(dir.key(), Permissions::from_mode(mode)).unwrap();
        let result = load(&dir);
        assert!(
            matches!(result, Err(LocalSignerError::Exposed { .. })),
            "{mode:o}: {result:?}"
        );
    }
}

#[test]
fn a_file_that_is_not_a_key_is_refused_and_kept() {
    let dir = TempDir::new("garbage").unwrap();
    let contents = "-----BEGIN PRIVATE KEY-----\nc2VjcmV0LWxvb2tpbmc=\n";
    fs::write(dir.key(), contents).unwrap();
    fs::set_permissions(dir.key(), Permissions::from_mode(0o600)).unwrap();
    let error = load(&dir).unwrap_err();
    assert!(matches!(error, LocalSignerError::Invalid { .. }));
    // The error names the file and never quotes it.
    let text = format!("{error} {error:?}");
    assert!(!text.contains("c2VjcmV0"), "{text}");
    assert_eq!(fs::read_to_string(dir.key()).unwrap(), contents);
}

#[test]
fn debug_output_never_shows_the_private_key() {
    let dir = TempDir::new("debug").unwrap();
    let signer = load(&dir).unwrap();
    let text = format!("{signer:?}");
    assert_eq!(
        text,
        format!("LocalSigner {{ key_id: {:?}, .. }}", signer.key_id())
    );
}
