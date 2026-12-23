//! What the tests against the running emulator share.

// `allow-unwrap-in-tests` does not reach the helper functions of this module.
#![allow(clippy::unwrap_used)]

use std::future::Future;

use patchfleet_appenv::aws::SdkConfig;
use rand::TryRng;
use rand::rngs::SysRng;

const HINT: &str = "run `just up`, then `just test-emulator`";

async fn config() -> SdkConfig {
    let env =
        patchfleet_appenv::check_process_env().unwrap_or_else(|error| panic!("{error}: {HINT}"));
    patchfleet_appenv::aws::aws_sdk_config(&env)
        .await
        .unwrap_or_else(|error| panic!("{error}: {HINT}"))
}

pub fn s3_client(cfg: &SdkConfig) -> aws_sdk_s3::Client {
    let config = aws_sdk_s3::config::Builder::from(cfg)
        .force_path_style(true)
        .build();
    aws_sdk_s3::Client::from_conf(config)
}

/// Runs `test` with a fresh prefix and cleans up after it, also when it fails.
/// `clean_up` returns what could not be removed.
pub async fn with_prefix<F, Fut, C, CleanFut>(test: F, clean_up: C)
where
    F: FnOnce(SdkConfig, String) -> Fut,
    Fut: Future<Output = ()> + Send + 'static,
    C: FnOnce(SdkConfig, String) -> CleanFut,
    CleanFut: Future<Output = Vec<String>>,
{
    let cfg = config().await;
    let mut random = [0; 4];
    SysRng.try_fill_bytes(&mut random).unwrap();
    let prefix = format!("pf-test-{:08x}", u32::from_le_bytes(random));

    let result = tokio::spawn(test(cfg.clone(), prefix.clone())).await;
    let left_behind = clean_up(cfg, prefix).await;

    if let Err(error) = result {
        std::panic::resume_unwind(error.into_panic());
    }
    assert!(left_behind.is_empty(), "not cleaned up: {left_behind:?}");
}

/// Schedules the key for deletion after the shortest wait KMS allows, and
/// returns whether that worked.
pub async fn schedule_key_deletion(kms: &aws_sdk_kms::Client, key_id: &str) -> bool {
    kms.schedule_key_deletion()
        .key_id(key_id)
        .pending_window_in_days(7)
        .send()
        .await
        .is_ok()
}
