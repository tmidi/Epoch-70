//! SQS, S3 and KMS P-256 against the running emulator, a Milestone 1 acceptance
//! criterion: run with `just test-emulator`.
//!
//! Each test creates its own resources and deletes what it created. A KMS key
//! cannot be deleted at once: it is scheduled for deletion after the shortest
//! wait KMS allows.

// `allow-unwrap-in-tests` does not reach the helper functions of this file.
#![allow(clippy::unwrap_used)]

mod support;

use std::sync::{Arc, OnceLock};

use aws_sdk_kms::primitives::Blob;
use aws_sdk_kms::types::{KeySpec, KeyUsageType, MessageType, SigningAlgorithmSpec};
use aws_sdk_s3::primitives::ByteStream;
use p256::ecdsa::signature::Verifier;
use p256::ecdsa::{Signature, VerifyingKey};
use p256::pkcs8::DecodePublicKey;
use patchfleet_appenv::aws::SdkConfig;
use support::{s3_client, schedule_key_deletion, with_prefix};
use uuid::Uuid;

async fn delete_queue(cfg: SdkConfig, prefix: String) -> Vec<String> {
    let sqs = aws_sdk_sqs::Client::new(&cfg);
    let name = format!("{prefix}-roundtrip");
    let deleted = match sqs.get_queue_url().queue_name(&name).send().await {
        Ok(found) => sqs
            .delete_queue()
            .set_queue_url(found.queue_url)
            .send()
            .await
            .is_ok(),
        Err(_) => false,
    };
    if deleted { Vec::new() } else { vec![name] }
}

async fn delete_object_and_bucket(cfg: SdkConfig, prefix: String) -> Vec<String> {
    let s3 = s3_client(&cfg);
    let bucket = format!("{prefix}-roundtrip");
    let mut left_behind = Vec::new();
    // Succeeds also when there is no such object.
    let object = s3.delete_object().bucket(&bucket).key("bytes").send().await;
    if object.is_err() {
        left_behind.push(format!("{bucket}/bytes"));
    }
    if s3.delete_bucket().bucket(&bucket).send().await.is_err() {
        left_behind.push(bucket);
    }
    left_behind
}

#[tokio::test]
async fn sqs_send_then_receive() {
    with_prefix(
        |cfg, prefix| async move {
            let sqs = aws_sdk_sqs::Client::new(&cfg);
            let url = sqs
                .create_queue()
                .queue_name(format!("{prefix}-roundtrip"))
                .send()
                .await
                .unwrap()
                .queue_url
                .unwrap();
            let body = format!("hello-{}", Uuid::new_v4());
            sqs.send_message()
                .queue_url(&url)
                .message_body(&body)
                .send()
                .await
                .unwrap();

            // With no visibility timeout the message can be received again at
            // once, so only the delete can make the second receive empty.
            let first = sqs
                .receive_message()
                .queue_url(&url)
                .visibility_timeout(0)
                .wait_time_seconds(5)
                .send()
                .await
                .unwrap();
            let received: Vec<_> = first.messages().iter().map(|m| m.body()).collect();
            assert_eq!(received, [Some(body.as_str())]);

            sqs.delete_message()
                .queue_url(&url)
                .set_receipt_handle(first.messages()[0].receipt_handle.clone())
                .send()
                .await
                .unwrap();
            let second = sqs
                .receive_message()
                .queue_url(&url)
                .wait_time_seconds(1)
                .send()
                .await
                .unwrap();
            assert!(second.messages().is_empty(), "{:?}", second.messages());
        },
        delete_queue,
    )
    .await;
}

#[tokio::test]
async fn s3_put_then_get() {
    with_prefix(
        |cfg, prefix| async move {
            let s3 = s3_client(&cfg);
            let bucket = format!("{prefix}-roundtrip");
            s3.create_bucket().bucket(&bucket).send().await.unwrap();
            let bytes: Vec<u8> = (0..=255).cycle().take(1024).collect();
            s3.put_object()
                .bucket(&bucket)
                .key("bytes")
                .body(ByteStream::from(bytes.clone()))
                .send()
                .await
                .unwrap();

            let object = s3
                .get_object()
                .bucket(&bucket)
                .key("bytes")
                .send()
                .await
                .unwrap();
            let got = object.body.collect().await.unwrap().into_bytes();
            assert_eq!(got.as_ref(), bytes.as_slice());
        },
        delete_object_and_bucket,
    )
    .await;
}

#[tokio::test]
async fn kms_p256_signature_verifies_with_p256() {
    // The service picks the key ID, so the test hands it to the clean-up.
    let created = Arc::new(OnceLock::new());
    let to_delete = Arc::clone(&created);
    with_prefix(
        |cfg, prefix| async move {
            let kms = aws_sdk_kms::Client::new(&cfg);
            let key_id = kms
                .create_key()
                .description(format!("{prefix}-job-signing"))
                .key_spec(KeySpec::EccNistP256)
                .key_usage(KeyUsageType::SignVerify)
                .send()
                .await
                .unwrap()
                .key_metadata
                .unwrap()
                .key_id;
            created.set(key_id.clone()).unwrap();

            let public_key = kms
                .get_public_key()
                .key_id(&key_id)
                .send()
                .await
                .unwrap()
                .public_key
                .unwrap();
            let verifying_key = VerifyingKey::from_public_key_der(public_key.as_ref()).unwrap();

            let message: &[u8] = b"patchfleet-job-v1\0test";
            let signature = kms
                .sign()
                .key_id(&key_id)
                .message(Blob::new(message))
                .message_type(MessageType::Raw)
                .signing_algorithm(SigningAlgorithmSpec::EcdsaSha256)
                .send()
                .await
                .unwrap()
                .signature
                .unwrap();
            let signature = Signature::from_der(signature.as_ref()).unwrap();

            verifying_key.verify(message, &signature).unwrap();
            assert!(
                verifying_key
                    .verify(b"patchfleet-job-v1\0tesT", &signature)
                    .is_err(),
                "the signature also verifies another message"
            );
        },
        |cfg, _| async move {
            let kms = aws_sdk_kms::Client::new(&cfg);
            match to_delete.get() {
                Some(key_id) if !schedule_key_deletion(&kms, key_id).await => {
                    vec![format!("key {key_id}")]
                }
                _ => Vec::new(),
            }
        },
    )
    .await;
}
