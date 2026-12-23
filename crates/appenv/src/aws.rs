//! AWS SDK configuration for local mode.
//!
//! What decides where the SDK connects is set here in code: the endpoint,
//! static credentials from one file, the region, an empty set of profile files,
//! and an HTTP client that uses no proxy. The SDK's credential chain, region
//! chain, shared config files and proxy variables are not used.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// What [`aws_sdk_config`] returns. For the crates that pass it on: only this one
/// depends on `aws-config`.
pub use aws_config::SdkConfig;
use aws_config::{BehaviorVersion, ConfigLoader, Region};
// Deprecated aliases, but the types they name live in `aws-runtime`, which
// `aws-config` does not re-export.
#[allow(deprecated)]
use aws_config::profile::profile_file::{ProfileFileKind, ProfileFiles};
use aws_credential_types::Credentials;
use aws_smithy_http_client::proxy::ProxyConfig;
use aws_smithy_http_client::tls::{self, rustls_provider::CryptoMode};
use aws_smithy_http_client::{Builder, ConnectorBuilder};
use aws_types::os_shim_internal::{Env, Fs};
use aws_types::sdk_config::SharedHttpClient;

use crate::CheckedEnv;

const CREDENTIALS_FILE: &str = "AWS_SHARED_CREDENTIALS_FILE";
const REGION: &str = "AWS_REGION";

/// Why the AWS SDK configuration could not be built.
///
/// The text holds at most the path of the credentials file, never its content.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum AwsConfigError {
    /// `AWS_SHARED_CREDENTIALS_FILE` is not set.
    #[error("AWS_SHARED_CREDENTIALS_FILE is not set; run 'just up'")]
    CredentialsVariableUnset,
    /// The credentials file cannot be read or parsed.
    #[error("cannot read the credentials file {}; run 'just up'", path.display())]
    CredentialsUnreadable {
        /// Path of the file.
        path: PathBuf,
    },
    /// The `default` profile of the file lacks an access key or a secret key.
    #[error("no static access keys in {}; run 'just up'", path.display())]
    NoStaticKeys {
        /// Path of the file.
        path: PathBuf,
    },
    /// `AWS_REGION` is not set.
    #[error("AWS_REGION is not set")]
    RegionUnset,
}

/// Builds the AWS SDK configuration for the endpoint in `env`.
///
/// The credentials are the static keys of the `default` profile in the file
/// named by `AWS_SHARED_CREDENTIALS_FILE`, and the region is `AWS_REGION`.
/// There is no fallback to any other source for either.
pub async fn aws_sdk_config(env: &CheckedEnv) -> Result<SdkConfig, AwsConfigError> {
    let credentials_file = std::env::var_os(CREDENTIALS_FILE);
    let region = std::env::var_os(REGION);
    Ok(from_variables(env, credentials_file, region)
        .await?
        .load()
        .await)
}

/// Requires both variables and hands them to [`loader`].
async fn from_variables(
    env: &CheckedEnv,
    credentials_file: Option<OsString>,
    region: Option<OsString>,
) -> Result<ConfigLoader, AwsConfigError> {
    let credentials_file = credentials_file
        .filter(|value| !value.is_empty())
        .ok_or(AwsConfigError::CredentialsVariableUnset)?;
    let region = region
        .and_then(|value| value.into_string().ok())
        .filter(|value| !value.is_empty())
        .ok_or(AwsConfigError::RegionUnset)?;
    loader(env, Path::new(&credentials_file), &region).await
}

#[allow(deprecated)]
async fn loader(
    env: &CheckedEnv,
    credentials_file: &Path,
    region: &str,
) -> Result<ConfigLoader, AwsConfigError> {
    let credentials = static_credentials(credentials_file).await?;
    // One empty file held in memory. The builder adds the files in the default
    // locations only when asked to.
    let no_profile_files = ProfileFiles::builder()
        .with_contents(ProfileFileKind::Config, "")
        .build();
    Ok(aws_config::defaults(BehaviorVersion::v2026_12_14())
        .endpoint_url(endpoint_text(env))
        .region(Region::new(region.to_owned()))
        .credentials_provider(credentials)
        .profile_files(no_profile_files)
        .http_client(direct_https_client()))
}

/// The SDK's default HTTPS client with one change: it never uses a proxy, where
/// the default reads `HTTPS_PROXY` and its relatives, loopback included.
///
/// TLS is rustls with aws-lc. The trusted roots are the default ones: the
/// platform's store, or `SSL_CERT_FILE` and `SSL_CERT_DIR` when set.
fn direct_https_client() -> SharedHttpClient {
    Builder::new().build_with_connector_fn(|settings, components| {
        let mut connector = ConnectorBuilder::default()
            .tls_provider(tls::Provider::Rustls(CryptoMode::AwsLc))
            .proxy_config(ProxyConfig::disabled());
        connector.set_connector_settings(settings.cloned());
        if let Some(components) = components {
            connector.set_sleep_impl(components.sleep_impl());
        }
        connector.build()
    })
}

/// Reads the static keys of the `default` profile with the SDK's profile file
/// parser, which resolves no credentials.
#[allow(deprecated)]
async fn static_credentials(path: &Path) -> Result<Credentials, AwsConfigError> {
    let unreadable = || AwsConfigError::CredentialsUnreadable {
        path: path.to_owned(),
    };
    let contents = std::fs::read_to_string(path).map_err(|_| unreadable())?;
    let files = ProfileFiles::builder()
        .with_contents(ProfileFileKind::Credentials, contents)
        .build();
    // The parser gets the file's content and an empty environment. Its error
    // is dropped because it may quote the file.
    let profiles = aws_config::profile::load(
        &Fs::real(),
        &Env::from_slice(&[]),
        &files,
        Some("default".into()),
    )
    .await
    .map_err(|_| unreadable())?;

    let value = |key| profiles.get(key).filter(|value| !value.is_empty());
    let (Some(access_key_id), Some(secret_access_key)) =
        (value("aws_access_key_id"), value("aws_secret_access_key"))
    else {
        return Err(AwsConfigError::NoStaticKeys {
            path: path.to_owned(),
        });
    };
    Ok(Credentials::new(
        access_key_id,
        secret_access_key,
        value("aws_session_token").map(str::to_owned),
        None,
        "PatchFleetCredentialsFile",
    ))
}

/// The endpoint set in code: the parsed `AWS_ENDPOINT_URL` written out again,
/// without the `/` that `url` adds to an empty path.
///
/// The SDK reads an `AWS_ENDPOINT_URL_<SERVICE>` variable itself, as raw text,
/// and prefers it to this one. The guard therefore accepts only the canonical
/// form of a loopback address, which the SDK reads as the same host.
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
    use std::net::TcpListener;
    use std::path::PathBuf;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    // Deprecated aliases, but the types they name live in `aws-runtime`, which
    // `aws-config` does not re-export.
    #[allow(deprecated)]
    use aws_config::profile::profile_file::{ProfileFileKind, ProfileFiles};
    use aws_credential_types::provider::ProvideCredentials;
    use aws_types::service_config::ServiceConfigKey;

    use super::*;

    const ENDPOINT: &str = "https://127.0.0.1:9297";
    const SECRET: &str = "hunter2-secret-key";
    const TOKEN: &str = "hunter2-session-token";

    /// A directory under the system's temporary one, removed when dropped.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir()
                .join(format!("patchfleet-appenv-{name}-{}", std::process::id()));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }

        fn file(&self, name: &str, contents: &str) -> PathBuf {
            let path = self.0.join(name);
            std::fs::write(&path, contents).unwrap();
            path
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn checked_env() -> CheckedEnv {
        let vars = BTreeMap::from([
            ("APP_ENV".to_owned(), "local".to_owned()),
            ("AWS_ENDPOINT_URL".to_owned(), ENDPOINT.to_owned()),
        ]);
        let Ok(env) = crate::check(&vars) else {
            panic!("a loopback environment must be accepted");
        };
        env
    }

    fn static_keys() -> String {
        format!("[default]\naws_access_key_id = local-key\naws_secret_access_key = {SECRET}\n")
    }

    async fn refusal(path: &Path) -> AwsConfigError {
        match loader(&checked_env(), path, "eu-west-1").await {
            Ok(_) => panic!("{} must be refused", path.display()),
            Err(error) => error,
        }
    }

    fn assert_safe_credential_error(error: &AwsConfigError) {
        let display = error.to_string();
        let debug = format!("{error:?}");
        assert!(display.ends_with("run 'just up'"), "{display}");
        for text in [display, debug] {
            assert!(!text.contains("hunter2"), "{text}");
        }
    }

    #[tokio::test]
    async fn the_config_holds_the_file_keys_the_region_and_the_endpoint() {
        let dir = TempDir::new("static-keys");
        let path = dir.file(
            "credentials",
            &format!(
                "[other]\naws_access_key_id = other-key\naws_secret_access_key = other\n{}",
                static_keys()
            ),
        );

        let config = loader(&checked_env(), &path, "eu-west-1")
            .await
            .unwrap()
            .load()
            .await;

        let provider = config.credentials_provider().unwrap();
        let credentials = provider.provide_credentials().await.unwrap();
        assert_eq!(credentials.access_key_id(), "local-key");
        assert_eq!(credentials.secret_access_key(), SECRET);
        assert_eq!(credentials.session_token(), None);
        assert_eq!(config.region().map(AsRef::as_ref), Some("eu-west-1"));
        assert_eq!(config.endpoint_url(), Some(ENDPOINT));
    }

    #[tokio::test]
    async fn a_session_token_in_the_file_is_used() {
        let dir = TempDir::new("session-token");
        let path = dir.file(
            "credentials",
            &format!("{}aws_session_token = {TOKEN}\n", static_keys()),
        );

        let config = loader(&checked_env(), &path, "eu-west-1")
            .await
            .unwrap()
            .load()
            .await;

        let provider = config.credentials_provider().unwrap();
        let credentials = provider.provide_credentials().await.unwrap();
        assert_eq!(credentials.session_token(), Some(TOKEN));
    }

    #[tokio::test]
    async fn a_file_without_static_keys_is_refused() {
        let dir = TempDir::new("no-static-keys");
        for contents in [
            "[default]\nrole_arn = arn:aws:iam::123456789012:role/x\nsource_profile = base\n\
             [base]\naws_access_key_id = k\naws_secret_access_key = hunter2\n",
            "[default]\nsso_session = x\nsso_account_id = 123456789012\n",
            "[default]\naws_secret_access_key = hunter2\n",
            "[default]\naws_access_key_id = k\n",
            "[default]\naws_access_key_id =\naws_secret_access_key = hunter2\n",
            "",
        ] {
            let path = dir.file("credentials", contents);
            let error = refusal(&path).await;
            assert_eq!(
                error,
                AwsConfigError::NoStaticKeys { path: path.clone() },
                "{contents:?}"
            );
            assert_safe_credential_error(&error);
        }
    }

    #[tokio::test]
    async fn an_unreadable_file_is_refused() {
        let dir = TempDir::new("unreadable");
        let missing = dir.0.join("missing");
        let malformed = dir.file("malformed", "aws_secret_access_key = hunter2\n[default\n");
        for path in [missing, malformed] {
            let error = refusal(&path).await;
            assert_eq!(
                error,
                AwsConfigError::CredentialsUnreadable { path: path.clone() }
            );
            assert!(error.to_string().contains(&path.display().to_string()));
            assert_safe_credential_error(&error);
        }
    }

    #[tokio::test]
    async fn an_unset_credentials_variable_is_refused() {
        for value in [None, Some(OsString::new())] {
            let result = from_variables(&checked_env(), value, Some("eu-west-1".into())).await;
            let Err(error) = result else {
                panic!("an unset credentials variable must be refused");
            };
            assert_eq!(error, AwsConfigError::CredentialsVariableUnset);
            assert_safe_credential_error(&error);
        }
    }

    #[tokio::test]
    async fn an_unset_region_is_refused() {
        let dir = TempDir::new("no-region");
        let path = dir.file("credentials", &static_keys());
        for region in [None, Some(OsString::new())] {
            let result = from_variables(&checked_env(), Some(path.clone().into()), region).await;
            let Err(error) = result else {
                panic!("an unset region must be refused");
            };
            assert_eq!(error, AwsConfigError::RegionUnset);
            assert!(!format!("{error} {error:?}").contains("hunter2"));
        }
    }

    #[tokio::test]
    #[allow(deprecated)]
    async fn a_config_file_endpoint_cannot_override_the_checked_one() {
        let dir = TempDir::new("config-endpoint");
        let credentials = dir.file("credentials", &static_keys());
        let config_file = dir.file("config", "[default]\nendpoint_url = https://192.0.2.1:1\n");
        let files = ProfileFiles::builder()
            .with_file(ProfileFileKind::Config, &config_file)
            .build();

        // This puts a config file back into the loader, so the endpoint set in
        // code is all that protects the result.
        let config = loader(&checked_env(), &credentials, "eu-west-1")
            .await
            .unwrap()
            .profile_files(files)
            .profile_name("default")
            .load()
            .await;

        assert_eq!(config.endpoint_url(), Some(ENDPOINT));
    }

    /// Set in the child process of the test below.
    const CHILD: &str = "PATCHFLEET_APPENV_TEST_CHILD";

    /// Runs [`aws_sdk_config`] in a child process, whose environment points at
    /// config files that the SDK would read by default.
    #[test]
    fn the_public_function_reads_no_shared_config_file() {
        let dir = TempDir::new("shared-config");
        let settings = "[default]\nmax_attempts = 7\nservices = x\n\
                        [services x]\nsts =\n  endpoint_url = https://192.0.2.1:1\n";
        let config_file = dir.file("config", settings);
        let credentials = dir.file(
            "credentials",
            &format!("{}max_attempts = 7\n", static_keys()),
        );

        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "aws::tests::child_loads_the_sdk_config"])
            .arg("--include-ignored")
            .env_clear()
            .env(CHILD, "1")
            .env("HOME", &dir.0)
            .env("AWS_CONFIG_FILE", config_file)
            .env("AWS_SHARED_CREDENTIALS_FILE", credentials)
            .env("AWS_REGION", "eu-west-1")
            // Must not make the SDK drop the endpoint set in code.
            .env("AWS_IGNORE_CONFIGURED_ENDPOINT_URLS", "true")
            .output()
            .unwrap();

        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success(), "{stdout}");
        assert!(stdout.contains("1 passed"), "{stdout}");
    }

    #[tokio::test]
    #[ignore = "run by the_public_function_reads_no_shared_config_file"]
    async fn child_loads_the_sdk_config() {
        if std::env::var_os(CHILD).is_none() {
            return;
        }
        let config = aws_sdk_config(&checked_env()).await.unwrap();

        assert_eq!(config.region().map(AsRef::as_ref), Some("eu-west-1"));
        assert_eq!(config.endpoint_url(), Some(ENDPOINT));
        assert_eq!(config.retry_config().map(|c| c.max_attempts()), Some(3));
        let key = ServiceConfigKey::builder()
            .service_id("STS")
            .env("AWS_ENDPOINT_URL")
            .profile("endpoint_url")
            .build()
            .unwrap();
        let service = config.service_config().unwrap();
        assert_eq!(service.load_config(key), None);
    }

    /// Accepts and closes every waiting connection, and returns how many there
    /// were. The listener must be non-blocking.
    fn drain(listener: &TcpListener) -> usize {
        std::iter::from_fn(|| listener.accept().ok()).count()
    }

    fn local_listener() -> (TcpListener, String) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let address = listener.local_addr().unwrap().to_string();
        (listener, address)
    }

    /// Sends a request from a child process whose proxy variables all name one
    /// local listener, while the checked endpoint names another.
    #[test]
    fn a_proxy_variable_does_not_redirect_requests() {
        let dir = TempDir::new("proxy");
        let credentials = dir.file("credentials", &static_keys());
        let (proxy, proxy_address) = local_listener();
        let (endpoint, endpoint_address) = local_listener();
        let proxy_url = format!("http://{proxy_address}");

        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "aws::tests::child_sends_a_request"])
            .arg("--include-ignored")
            .env_clear()
            .env(CHILD, format!("https://{endpoint_address}"))
            .env("HTTPS_PROXY", &proxy_url)
            .env("https_proxy", &proxy_url)
            .env("HTTP_PROXY", &proxy_url)
            .env("ALL_PROXY", &proxy_url)
            .env("AWS_SHARED_CREDENTIALS_FILE", credentials)
            .env("AWS_REGION", "eu-west-1")
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();

        // Neither listener speaks TLS or HTTP, so the request fails. All that
        // matters is which one the connections reached.
        let deadline = Instant::now() + Duration::from_secs(60);
        let (mut to_proxy, mut to_endpoint) = (0, 0);
        loop {
            let finished = child.try_wait().unwrap().is_some();
            to_proxy += drain(&proxy);
            to_endpoint += drain(&endpoint);
            if finished {
                break;
            }
            if Instant::now() > deadline {
                child.kill().unwrap();
                panic!("the child did not finish in time");
            }
            std::thread::sleep(Duration::from_millis(5));
        }

        let output = child.wait_with_output().unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success(), "{stdout}");
        assert!(stdout.contains("1 passed"), "{stdout}");
        assert_eq!(to_proxy, 0, "connections reached the proxy");
        assert!(to_endpoint > 0, "no connection reached the endpoint");
    }

    #[tokio::test]
    #[ignore = "run by a_proxy_variable_does_not_redirect_requests"]
    async fn child_sends_a_request() {
        let Ok(endpoint) = std::env::var(CHILD) else {
            return;
        };
        let vars = BTreeMap::from([
            ("APP_ENV".to_owned(), "local".to_owned()),
            ("AWS_ENDPOINT_URL".to_owned(), endpoint),
        ]);
        let Ok(env) = crate::check(&vars) else {
            panic!("a loopback environment must be accepted");
        };
        let config = aws_sdk_config(&env).await.unwrap();

        let result = aws_sdk_sts::Client::new(&config)
            .get_caller_identity()
            .send()
            .await;

        assert!(result.is_err(), "nothing answers at the endpoint");
    }
}
