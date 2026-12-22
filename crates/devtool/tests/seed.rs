//! The seed against the running emulator: run with `just test-emulator`.
//!
//! Each test uses its own name prefix and deletes what it created. A KMS key
//! cannot be deleted at once: its alias is deleted and the key is scheduled for
//! deletion after the shortest wait KMS allows.

// `allow-unwrap-in-tests` does not reach the helper functions of this file.
#![allow(clippy::unwrap_used)]

use std::future::Future;

use aws_config::SdkConfig;
use aws_sdk_kms::types::{KeySpec, KeyUsageType};
use aws_sdk_sqs::types::QueueAttributeName;
use patchfleet_devtool::{Outcome, SeedReport, seed};
use rand::TryRng;
use rand::rngs::SysRng;
use serde_json::{Value, json};

const HINT: &str = "run `just up`, then `just test-emulator`";

async fn config() -> SdkConfig {
    let env =
        patchfleet_appenv::check_process_env().unwrap_or_else(|error| panic!("{error}: {HINT}"));
    patchfleet_appenv::aws::aws_sdk_config(&env)
        .await
        .unwrap_or_else(|error| panic!("{error}: {HINT}"))
}

fn s3_client(cfg: &SdkConfig) -> aws_sdk_s3::Client {
    let config = aws_sdk_s3::config::Builder::from(cfg)
        .force_path_style(true)
        .build();
    aws_sdk_s3::Client::from_conf(config)
}

/// Runs `test` with a fresh prefix and cleans up after it, also when it fails.
async fn with_prefix<F, Fut>(test: F)
where
    F: FnOnce(SdkConfig, String) -> Fut,
    Fut: Future<Output = ()> + Send + 'static,
{
    let cfg = config().await;
    let mut random = [0; 4];
    SysRng.try_fill_bytes(&mut random).unwrap();
    let prefix = format!("pf-test-{:08x}", u32::from_le_bytes(random));

    let result = tokio::spawn(test(cfg.clone(), prefix.clone())).await;
    let left_behind = clean_up(&cfg, &prefix).await;

    if let Err(error) = result {
        std::panic::resume_unwind(error.into_panic());
    }
    assert!(left_behind.is_empty(), "not cleaned up: {left_behind:?}");
}

/// Deletes the queues, bucket, secret and key alias, schedules the key for
/// deletion, and returns what could not be done.
async fn clean_up(cfg: &SdkConfig, prefix: &str) -> Vec<String> {
    let mut left_behind = Vec::new();
    let sqs = aws_sdk_sqs::Client::new(cfg);
    for name in [format!("{prefix}-events"), format!("{prefix}-events-dlq")] {
        let deleted = match sqs.get_queue_url().queue_name(&name).send().await {
            Ok(found) => sqs
                .delete_queue()
                .set_queue_url(found.queue_url)
                .send()
                .await
                .is_ok(),
            Err(_) => false,
        };
        if !deleted {
            left_behind.push(name);
        }
    }
    let bucket = format!("{prefix}-artifacts");
    if s3_client(cfg)
        .delete_bucket()
        .bucket(&bucket)
        .send()
        .await
        .is_err()
    {
        left_behind.push(bucket);
    }
    let secret = format!("{prefix}/session-key");
    if aws_sdk_secretsmanager::Client::new(cfg)
        .delete_secret()
        .secret_id(&secret)
        .force_delete_without_recovery(true)
        .send()
        .await
        .is_err()
    {
        left_behind.push(secret);
    }
    clean_up_key(cfg, prefix, &mut left_behind).await;
    left_behind
}

async fn clean_up_key(cfg: &SdkConfig, prefix: &str, left_behind: &mut Vec<String>) {
    let kms = aws_sdk_kms::Client::new(cfg);
    let alias = format!("alias/{prefix}-job-signing");
    // The key ID must be read while the alias still names it.
    let key_id = kms
        .describe_key()
        .key_id(&alias)
        .send()
        .await
        .ok()
        .and_then(|found| found.key_metadata)
        .map(|key| key.key_id);
    let Some(key_id) = key_id else {
        left_behind.push(alias);
        return;
    };
    if kms.delete_alias().alias_name(&alias).send().await.is_err() {
        left_behind.push(alias);
    }
    if kms
        .schedule_key_deletion()
        .key_id(&key_id)
        .pending_window_in_days(7)
        .send()
        .await
        .is_err()
    {
        left_behind.push(format!("key {key_id}"));
    }
}

/// The report of a seed in which every resource had the same outcome.
fn all(prefix: &str, outcome: Outcome) -> Vec<(String, Outcome)> {
    [
        format!("queue {prefix}-events-dlq"),
        format!("queue {prefix}-events"),
        format!("bucket {prefix}-artifacts"),
        format!("key alias/{prefix}-job-signing"),
        format!("secret {prefix}/session-key"),
    ]
    .into_iter()
    .map(|item| (item, outcome))
    .collect()
}

fn outcome_of(report: &SeedReport, item: &str) -> Outcome {
    let found = report.items.iter().find(|(name, _)| name == item);
    found
        .unwrap_or_else(|| panic!("no `{item}` in {:?}", report.items))
        .1
}

async fn run_seed(cfg: &SdkConfig, prefix: &str) -> SeedReport {
    seed(cfg, prefix)
        .await
        .unwrap_or_else(|error| panic!("{error}"))
}

async fn signing_key(cfg: &SdkConfig, prefix: &str) -> aws_sdk_kms::types::KeyMetadata {
    aws_sdk_kms::Client::new(cfg)
        .describe_key()
        .key_id(format!("alias/{prefix}-job-signing"))
        .send()
        .await
        .unwrap()
        .key_metadata
        .unwrap()
}

async fn queue_attribute(cfg: &SdkConfig, queue: &str, name: QueueAttributeName) -> String {
    let sqs = aws_sdk_sqs::Client::new(cfg);
    let url = sqs.get_queue_url().queue_name(queue).send().await.unwrap();
    let output = sqs
        .get_queue_attributes()
        .set_queue_url(url.queue_url)
        .attribute_names(name.clone())
        .send()
        .await
        .unwrap();
    output.attributes().unwrap()[&name].clone()
}

async fn assert_redrives_to_the_dead_letter_queue(cfg: &SdkConfig, prefix: &str) {
    let dead_letter_arn = queue_attribute(
        cfg,
        &format!("{prefix}-events-dlq"),
        QueueAttributeName::QueueArn,
    )
    .await;
    let policy = queue_attribute(
        cfg,
        &format!("{prefix}-events"),
        QueueAttributeName::RedrivePolicy,
    )
    .await;
    let policy: Value = serde_json::from_str(&policy).unwrap();
    assert_eq!(
        policy,
        json!({ "deadLetterTargetArn": dead_letter_arn, "maxReceiveCount": 5 })
    );
}

async fn secret_value(cfg: &SdkConfig, prefix: &str) -> String {
    aws_sdk_secretsmanager::Client::new(cfg)
        .get_secret_value()
        .secret_id(format!("{prefix}/session-key"))
        .send()
        .await
        .unwrap()
        .secret_string
        .unwrap()
}

#[tokio::test]
async fn second_run_changes_nothing() {
    with_prefix(|cfg, prefix| async move {
        let first = run_seed(&cfg, &prefix).await;
        assert_eq!(first.items, all(&prefix, Outcome::Created));
        let key = signing_key(&cfg, &prefix).await;
        assert_eq!(key.key_spec, Some(KeySpec::EccNistP256));
        assert_eq!(key.key_usage, Some(KeyUsageType::SignVerify));
        assert_redrives_to_the_dead_letter_queue(&cfg, &prefix).await;
        let secret = secret_value(&cfg, &prefix).await;
        assert_eq!(secret.len(), 64, "32 bytes in hex");
        assert!(secret.bytes().all(|b| b"0123456789abcdef".contains(&b)));

        let second = run_seed(&cfg, &prefix).await;
        assert_eq!(second.items, all(&prefix, Outcome::Exists));
        assert_eq!(signing_key(&cfg, &prefix).await.key_id, key.key_id);
        // Not `assert_eq`, which would print the values.
        assert!(secret_value(&cfg, &prefix).await == secret);
    })
    .await;
}

#[tokio::test]
async fn repairs_queue_without_redrive() {
    with_prefix(|cfg, prefix| async move {
        aws_sdk_sqs::Client::new(&cfg)
            .create_queue()
            .queue_name(format!("{prefix}-events"))
            .send()
            .await
            .unwrap();

        let report = run_seed(&cfg, &prefix).await;

        let item = format!("queue {prefix}-events");
        assert_eq!(outcome_of(&report, &item), Outcome::Updated);
        assert_redrives_to_the_dead_letter_queue(&cfg, &prefix).await;
    })
    .await;
}

#[tokio::test]
async fn existing_secret_is_kept() {
    with_prefix(|cfg, prefix| async move {
        aws_sdk_secretsmanager::Client::new(&cfg)
            .create_secret()
            .name(format!("{prefix}/session-key"))
            .secret_string("keep-me")
            .send()
            .await
            .unwrap();

        let report = run_seed(&cfg, &prefix).await;

        let item = format!("secret {prefix}/session-key");
        assert_eq!(outcome_of(&report, &item), Outcome::Exists);
        assert_eq!(secret_value(&cfg, &prefix).await, "keep-me");
    })
    .await;
}
