//! Creates the AWS resources the services expect. Safe to run again.
//!
//! Each resource is looked up before it is created, so that a second run, or a
//! run after one that stopped half way, only adds or repairs what is missing.

use std::fmt::{self, Write as _};

use aws_sdk_kms::types::{KeySpec, KeyUsageType};
use aws_sdk_sqs::error::{ProvideErrorMetadata, SdkError};
use aws_sdk_sqs::types::QueueAttributeName;
use patchfleet_appenv::aws::SdkConfig;
use rand::TryRng;
use rand::rngs::SysRng;
use serde_json::{Value, json};

/// Receives of a message before SQS moves it to the dead-letter queue.
const MAX_RECEIVE_COUNT: u32 = 5;
const SECRET_BYTES: usize = 32;

/// What the seed did about one resource.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// It did not exist.
    Created,
    /// It existed with a wrong setting, which is now right.
    Updated,
    /// It existed and was left alone.
    Exists,
}

impl fmt::Display for Outcome {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Created => "created",
            Self::Updated => "updated",
            Self::Exists => "exists",
        })
    }
}

/// The result of a seed.
#[derive(Debug)]
pub struct SeedReport {
    /// `<kind> <name>` of each resource, in the order they were seeded.
    pub items: Vec<(String, Outcome)>,
}

/// Why the seed stopped.
///
/// The text holds no secret value and no credentials.
#[derive(Debug, thiserror::Error)]
pub enum SeedError {
    /// A request failed.
    #[error("{operation} {resource} failed: {reason}")]
    Request {
        /// Name of the API operation.
        operation: &'static str,
        /// Name of the resource.
        resource: String,
        /// The service's error, or why no answer arrived.
        reason: String,
    },
    /// A response lacked a field the seed needs.
    #[error("{operation} {resource} returned no {field}")]
    MissingField {
        /// Name of the API operation.
        operation: &'static str,
        /// Name of the resource.
        resource: String,
        /// Name of the missing field.
        field: &'static str,
    },
    /// The operating system gave no random bytes for the secret.
    #[error("cannot get random bytes from the operating system: {0}")]
    Random(String),
}

/// Ensures the queues, bucket, signing key and session secret named with
/// `prefix` exist.
pub async fn seed(cfg: &SdkConfig, prefix: &str) -> Result<SeedReport, SeedError> {
    let sqs = aws_sdk_sqs::Client::new(cfg);
    // The emulator takes the bucket in the path only, never in the host name.
    let s3 = aws_sdk_s3::Client::from_conf(
        aws_sdk_s3::config::Builder::from(cfg)
            .force_path_style(true)
            .build(),
    );
    let kms = aws_sdk_kms::Client::new(cfg);
    let secrets = aws_sdk_secretsmanager::Client::new(cfg);

    let dead_letter_queue = format!("{prefix}-events-dlq");
    let queue = format!("{prefix}-events");
    let bucket = format!("{prefix}-artifacts");
    let alias = format!("alias/{prefix}-job-signing");
    let secret = format!("{prefix}/session-key");

    let (dead_letter_outcome, dead_letter_arn) =
        ensure_dead_letter_queue(&sqs, &dead_letter_queue).await?;
    let queue_outcome = ensure_queue(&sqs, &queue, &dead_letter_arn).await?;
    let bucket_outcome = ensure_bucket(&s3, &bucket).await?;
    let key_outcome = ensure_signing_key(&kms, &alias).await?;
    let secret_outcome = ensure_secret(&secrets, &secret).await?;

    Ok(SeedReport {
        items: vec![
            (format!("queue {dead_letter_queue}"), dead_letter_outcome),
            (format!("queue {queue}"), queue_outcome),
            (format!("bucket {bucket}"), bucket_outcome),
            (format!("key {alias}"), key_outcome),
            (format!("secret {secret}"), secret_outcome),
        ],
    })
}

/// Returns the outcome and the queue's ARN.
async fn ensure_dead_letter_queue(
    sqs: &aws_sdk_sqs::Client,
    name: &str,
) -> Result<(Outcome, String), SeedError> {
    let (outcome, url) = match find_queue(sqs, name).await? {
        Some(url) => (Outcome::Exists, url),
        None => {
            let created = sqs
                .create_queue()
                .queue_name(name)
                .send()
                .await
                .map_err(|error| request_error("CreateQueue", name, &error))?;
            let url = created
                .queue_url
                .ok_or_else(|| missing("CreateQueue", name, "queue URL"))?;
            (Outcome::Created, url)
        }
    };
    let arn = queue_attribute(sqs, name, &url, QueueAttributeName::QueueArn)
        .await?
        .ok_or_else(|| missing("GetQueueAttributes", name, "queue ARN"))?;
    Ok((outcome, arn))
}

/// Ensures the queue exists and moves failing messages to the dead-letter queue.
async fn ensure_queue(
    sqs: &aws_sdk_sqs::Client,
    name: &str,
    dead_letter_arn: &str,
) -> Result<Outcome, SeedError> {
    let policy = json!({
        "deadLetterTargetArn": dead_letter_arn,
        "maxReceiveCount": MAX_RECEIVE_COUNT,
    })
    .to_string();
    let Some(url) = find_queue(sqs, name).await? else {
        sqs.create_queue()
            .queue_name(name)
            .attributes(QueueAttributeName::RedrivePolicy, policy)
            .send()
            .await
            .map_err(|error| request_error("CreateQueue", name, &error))?;
        return Ok(Outcome::Created);
    };
    let current = queue_attribute(sqs, name, &url, QueueAttributeName::RedrivePolicy).await?;
    if current.is_some_and(|current| redrives_to(&current, dead_letter_arn)) {
        return Ok(Outcome::Exists);
    }
    sqs.set_queue_attributes()
        .queue_url(url)
        .attributes(QueueAttributeName::RedrivePolicy, policy)
        .send()
        .await
        .map_err(|error| request_error("SetQueueAttributes", name, &error))?;
    Ok(Outcome::Updated)
}

/// The queue's URL, or `None` if there is no such queue.
async fn find_queue(sqs: &aws_sdk_sqs::Client, name: &str) -> Result<Option<String>, SeedError> {
    match sqs.get_queue_url().queue_name(name).send().await {
        Ok(found) => found
            .queue_url
            .map(Some)
            .ok_or_else(|| missing("GetQueueUrl", name, "queue URL")),
        Err(error)
            if error
                .as_service_error()
                .is_some_and(|error| error.is_queue_does_not_exist()) =>
        {
            Ok(None)
        }
        Err(error) => Err(request_error("GetQueueUrl", name, &error)),
    }
}

async fn queue_attribute(
    sqs: &aws_sdk_sqs::Client,
    name: &str,
    url: &str,
    attribute: QueueAttributeName,
) -> Result<Option<String>, SeedError> {
    let output = sqs
        .get_queue_attributes()
        .queue_url(url)
        .attribute_names(attribute.clone())
        .send()
        .await
        .map_err(|error| request_error("GetQueueAttributes", name, &error))?;
    Ok(output
        .attributes
        .and_then(|mut attributes| attributes.remove(&attribute)))
}

/// Whether a redrive policy is the wanted one. SQS returns it as JSON text, in
/// which the count may be a number or a string.
fn redrives_to(policy: &str, dead_letter_arn: &str) -> bool {
    let Ok(policy) = serde_json::from_str::<Value>(policy) else {
        return false;
    };
    let count = &policy["maxReceiveCount"];
    policy["deadLetterTargetArn"] == dead_letter_arn
        && (*count == MAX_RECEIVE_COUNT
            || count.as_str().and_then(|count| count.parse().ok()) == Some(MAX_RECEIVE_COUNT))
}

async fn ensure_bucket(s3: &aws_sdk_s3::Client, name: &str) -> Result<Outcome, SeedError> {
    match s3.head_bucket().bucket(name).send().await {
        Ok(_) => return Ok(Outcome::Exists),
        Err(error)
            if error
                .as_service_error()
                .is_some_and(|error| error.is_not_found()) => {}
        Err(error) => return Err(request_error("HeadBucket", name, &error)),
    }
    // No location constraint: the local region is us-east-1, which takes none.
    s3.create_bucket()
        .bucket(name)
        .send()
        .await
        .map_err(|error| request_error("CreateBucket", name, &error))?;
    Ok(Outcome::Created)
}

/// Ensures `alias` names a key. An alias that exists is never moved.
async fn ensure_signing_key(kms: &aws_sdk_kms::Client, alias: &str) -> Result<Outcome, SeedError> {
    match kms.describe_key().key_id(alias).send().await {
        Ok(_) => return Ok(Outcome::Exists),
        Err(error)
            if error
                .as_service_error()
                .is_some_and(|error| error.is_not_found_exception()) => {}
        Err(error) => return Err(request_error("DescribeKey", alias, &error)),
    }
    let created = kms
        .create_key()
        .key_spec(KeySpec::EccNistP256)
        .key_usage(KeyUsageType::SignVerify)
        .send()
        .await
        .map_err(|error| request_error("CreateKey", alias, &error))?;
    let key = created
        .key_metadata
        .ok_or_else(|| missing("CreateKey", alias, "key metadata"))?;
    kms.create_alias()
        .alias_name(alias)
        .target_key_id(key.key_id)
        .send()
        .await
        .map_err(|error| request_error("CreateAlias", alias, &error))?;
    Ok(Outcome::Created)
}

/// Ensures the secret exists. A value that is there is never replaced.
async fn ensure_secret(
    secrets: &aws_sdk_secretsmanager::Client,
    name: &str,
) -> Result<Outcome, SeedError> {
    match secrets.describe_secret().secret_id(name).send().await {
        Ok(_) => return Ok(Outcome::Exists),
        Err(error)
            if error
                .as_service_error()
                .is_some_and(|error| error.is_resource_not_found_exception()) => {}
        Err(error) => return Err(request_error("DescribeSecret", name, &error)),
    }
    secrets
        .create_secret()
        .name(name)
        .secret_string(random_hex()?)
        .send()
        .await
        .map_err(|error| SeedError::Request {
            operation: "CreateSecret",
            resource: name.to_owned(),
            reason: reason_without_message(&error),
        })?;
    Ok(Outcome::Created)
}

/// Random bytes from the operating system, hex encoded.
fn random_hex() -> Result<String, SeedError> {
    let mut bytes = [0; SECRET_BYTES];
    SysRng
        .try_fill_bytes(&mut bytes)
        .map_err(|error| SeedError::Random(error.to_string()))?;
    let mut hex = String::with_capacity(2 * SECRET_BYTES);
    for byte in bytes {
        // Writing to a `String` cannot fail.
        let _ = write!(hex, "{byte:02x}");
    }
    Ok(hex)
}

/// Why a request that holds a secret failed. A service's message may quote
/// what it refused, so only the error code is kept.
fn reason_without_message<E, R>(error: &SdkError<E, R>) -> String
where
    E: ProvideErrorMetadata + std::error::Error + 'static,
    R: fmt::Debug + Send + Sync + 'static,
{
    match error.as_service_error() {
        Some(service) => service.code().unwrap_or("unknown error").to_owned(),
        // No service answered, so there is no message to keep out.
        None => causes(error),
    }
}

fn request_error<E, R>(operation: &'static str, resource: &str, error: &SdkError<E, R>) -> SeedError
where
    E: ProvideErrorMetadata + std::error::Error + 'static,
    R: fmt::Debug + Send + Sync + 'static,
{
    let reason = match error.as_service_error() {
        Some(service) => format!(
            "{}: {}",
            service.code().unwrap_or("unknown error"),
            service.message().unwrap_or("no message")
        ),
        None => causes(error),
    };
    SeedError::Request {
        operation,
        resource: resource.to_owned(),
        reason,
    }
}

/// The messages of an error and its causes. Unlike `Debug`, they do not include
/// the request or the response.
fn causes(error: &(dyn std::error::Error + 'static)) -> String {
    std::iter::successors(Some(error), |error| error.source())
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(": ")
}

fn missing(operation: &'static str, resource: &str, field: &'static str) -> SeedError {
    SeedError::MissingField {
        operation,
        resource: resource.to_owned(),
        field,
    }
}

#[cfg(test)]
mod tests {
    use aws_sdk_secretsmanager::error::ErrorMetadata;
    use aws_sdk_secretsmanager::operation::create_secret::CreateSecretError;

    use super::*;

    #[test]
    fn a_service_message_never_reaches_a_secret_request_error() {
        for (code, reason) in [
            (Some("ValidationException"), "ValidationException"),
            (None, "unknown error"),
        ] {
            let mut metadata = ErrorMetadata::builder().message("refused value hunter2");
            if let Some(code) = code {
                metadata = metadata.code(code);
            }
            let error = SdkError::service_error(CreateSecretError::generic(metadata.build()), ());

            assert_eq!(reason_without_message(&error), reason);
        }
    }

    #[test]
    fn a_secret_request_without_an_answer_says_why() {
        let error: SdkError<CreateSecretError, ()> =
            SdkError::timeout_error(std::io::Error::other("no answer in time"));

        let reason = reason_without_message(&error);

        assert!(reason.ends_with(": no answer in time"), "{reason}");
    }

    #[test]
    fn a_redrive_policy_is_compared_by_meaning() {
        let arn = "arn:aws:sqs:us-east-1:000000000000:q-dlq";
        for wanted in [
            format!(r#"{{"deadLetterTargetArn":"{arn}","maxReceiveCount":5}}"#),
            format!(r#"{{ "maxReceiveCount": "5", "deadLetterTargetArn": "{arn}" }}"#),
        ] {
            assert!(redrives_to(&wanted, arn), "{wanted}");
        }
        for other in [
            format!(r#"{{"deadLetterTargetArn":"{arn}","maxReceiveCount":4}}"#),
            r#"{"deadLetterTargetArn":"arn:other","maxReceiveCount":5}"#.to_owned(),
            "not json".to_owned(),
        ] {
            assert!(!redrives_to(&other, arn), "{other}");
        }
    }
}
