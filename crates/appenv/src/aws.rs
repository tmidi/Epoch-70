//! AWS SDK configuration pinned to the checked loopback endpoint.

use aws_config::{BehaviorVersion, ConfigLoader, SdkConfig};

use crate::CheckedEnv;

/// Loads the AWS SDK configuration with the endpoint taken from `env`.
///
/// For service clients built from the result, an endpoint set in code wins over
/// `AWS_ENDPOINT_URL*` variables and config files, both the global setting and
/// the per-service ones. The SDK does not hand this endpoint to the credential
/// providers it builds, which still resolve their own.
pub async fn aws_sdk_config(env: &CheckedEnv) -> SdkConfig {
    loader(env).load().await
}

fn loader(env: &CheckedEnv) -> ConfigLoader {
    aws_config::defaults(BehaviorVersion::v2026_12_14()).endpoint_url(endpoint_text(env))
}

/// The endpoint as the SDK receives it: the parsed URL written out again, so
/// the SDK reads the same host the guard checked. The `/` that `url` adds to an
/// empty path is removed.
fn endpoint_text(env: &CheckedEnv) -> &str {
    let url = env.aws_endpoint();
    let text = url.as_str();
    if url.path() == "/" {
        text.strip_suffix('/').unwrap_or(text)
    } else {
        text
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    // Deprecated aliases, but the types they name live in `aws-runtime`, which
    // `aws-config` does not re-export.
    #[allow(deprecated)]
    use aws_config::profile::profile_file::{ProfileFileKind, ProfileFiles};

    use super::*;

    #[tokio::test]
    #[allow(deprecated)]
    async fn a_config_file_endpoint_cannot_override_the_checked_one() {
        let vars = BTreeMap::from([
            ("APP_ENV".to_owned(), "local".to_owned()),
            (
                "AWS_ENDPOINT_URL".to_owned(),
                "https://127.0.0.1:9297".to_owned(),
            ),
        ]);
        let env = crate::check(&vars).map_err(|error| error.to_string());
        let Ok(env) = env else {
            panic!("a loopback environment must be accepted");
        };
        // The region is set so that nothing asks the EC2 metadata service.
        let path = std::env::temp_dir().join(format!(
            "patchfleet-appenv-aws-config-{}",
            std::process::id()
        ));
        std::fs::write(
            &path,
            "[default]\nregion = us-east-1\nendpoint_url = https://192.0.2.1:1\n",
        )
        .unwrap();
        let files = ProfileFiles::builder()
            .with_file(ProfileFileKind::Config, &path)
            .build();

        // The profile name is fixed so that `AWS_PROFILE` cannot skip the file.
        let config = loader(&env)
            .profile_files(files)
            .profile_name("default")
            .load()
            .await;
        std::fs::remove_file(&path).unwrap();

        assert_eq!(config.endpoint_url(), Some("https://127.0.0.1:9297"));
    }
}
