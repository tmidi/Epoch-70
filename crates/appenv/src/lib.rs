//! Environment check and loopback guard.
//!
//! Every binary calls [`check_process_env`] before anything else, so that no
//! service started for local development can talk to real AWS.

use std::collections::BTreeMap;
use std::ffi::OsString;

use url::{Host, Url};

pub mod aws;

const APP_ENV: &str = "APP_ENV";
const ENDPOINT: &str = "AWS_ENDPOINT_URL";
/// Prefix of the per-service endpoint variables, such as `AWS_ENDPOINT_URL_S3`.
const SERVICE_ENDPOINT_PREFIX: &str = "AWS_ENDPOINT_URL_";

/// The environment the process runs in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppEnv {
    /// Local development against an emulator on a loopback address.
    Local,
}

/// An environment that passed the guard. Only [`check`] builds one.
pub struct CheckedEnv {
    app_env: AppEnv,
    aws_endpoint: Url,
}

impl CheckedEnv {
    /// The environment named by `APP_ENV`.
    pub fn app_env(&self) -> AppEnv {
        self.app_env
    }

    /// The loopback endpoint named by `AWS_ENDPOINT_URL`.
    pub fn aws_endpoint(&self) -> &Url {
        &self.aws_endpoint
    }
}

/// Why the guard refused an environment.
///
/// The text names the variable and at most the host, never the whole URL,
/// which may carry credentials.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum EnvError {
    /// `APP_ENV` is not set.
    #[error("APP_ENV is not set; set it to `local`")]
    AppEnvMissing,
    /// `APP_ENV` has a value other than `local`, or is not UTF-8.
    #[error("APP_ENV is not a known environment; the only one is `local`")]
    AppEnvUnknown,
    /// `AWS_ENDPOINT_URL` is not set.
    #[error("AWS_ENDPOINT_URL is not set; set it to the emulator's loopback address")]
    EndpointMissing,
    /// The endpoint variable is not UTF-8, does not parse as a URL, or does not
    /// write its loopback address in canonical form.
    #[error("{var} is not a valid URL")]
    EndpointInvalid {
        /// Name of the refused variable.
        var: String,
    },
    /// The URL does not use `https`.
    #[error("{var} must use https")]
    EndpointNotHttps {
        /// Name of the refused variable.
        var: String,
    },
    /// The host is not a loopback IP literal.
    #[error("{var} must be a loopback address, but its host is `{host}`")]
    EndpointNotLoopback {
        /// Name of the refused variable.
        var: String,
        /// Host part of the URL.
        host: String,
    },
}

/// Checks a set of environment variables.
///
/// `APP_ENV` must be `local`. `AWS_ENDPOINT_URL` must be set, and it and every
/// `AWS_ENDPOINT_URL_*` variable must be an `https` URL whose host is a
/// loopback IP literal in canonical form, with at most a port added. Host names,
/// `localhost` included, and user information are refused.
pub fn check(vars: &BTreeMap<String, String>) -> Result<CheckedEnv, EnvError> {
    let app_env = match vars.get(APP_ENV).map(String::as_str) {
        None => return Err(EnvError::AppEnvMissing),
        Some("local") => AppEnv::Local,
        Some(_) => return Err(EnvError::AppEnvUnknown),
    };
    let endpoint = vars.get(ENDPOINT).ok_or(EnvError::EndpointMissing)?;
    let aws_endpoint = loopback_url(ENDPOINT, endpoint)?;
    for (name, value) in vars {
        if name.starts_with(SERVICE_ENDPOINT_PREFIX) {
            loopback_url(name, value)?;
        }
    }
    Ok(CheckedEnv {
        app_env,
        aws_endpoint,
    })
}

/// Runs [`check`] on the environment of the current process.
pub fn check_process_env() -> Result<CheckedEnv, EnvError> {
    check(&checked_vars(std::env::vars_os())?)
}

/// Keeps the variables the guard reads. One of them that is not UTF-8 is an
/// error, because skipping it would leave it unchecked.
fn checked_vars(
    vars: impl IntoIterator<Item = (OsString, OsString)>,
) -> Result<BTreeMap<String, String>, EnvError> {
    let mut checked = BTreeMap::new();
    for (name, value) in vars {
        let lossy = name.to_string_lossy();
        if lossy != APP_ENV && lossy != ENDPOINT && !lossy.starts_with(SERVICE_ENDPOINT_PREFIX) {
            continue;
        }
        let (Some(name), Some(value)) = (name.to_str(), value.to_str()) else {
            if lossy == APP_ENV {
                return Err(EnvError::AppEnvUnknown);
            }
            return Err(EnvError::EndpointInvalid {
                var: lossy.into_owned(),
            });
        };
        checked.insert(name.to_owned(), value.to_owned());
    }
    Ok(checked)
}

/// Parses the value of `var` and requires `https` on a loopback IP literal.
fn loopback_url(var: &str, value: &str) -> Result<Url, EnvError> {
    let var = || var.to_owned();
    let url = Url::parse(value).map_err(|_| EnvError::EndpointInvalid { var: var() })?;
    if url.scheme() != "https" {
        return Err(EnvError::EndpointNotHttps { var: var() });
    }
    let loopback = match url.host() {
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        Some(Host::Domain(_)) | None => false,
    };
    if !loopback {
        return Err(EnvError::EndpointNotLoopback {
            var: var(),
            host: url.host_str().unwrap_or_default().to_owned(),
        });
    }
    if !has_canonical_authority(value, &url) {
        return Err(EnvError::EndpointInvalid { var: var() });
    }
    Ok(url)
}

/// True when `value`, the text `url` was parsed from, starts with `https://` and
/// the host exactly as `url` writes it, followed by at most a port.
///
/// `url` normalises what it reads, `127.1` to `127.0.0.1` for example. The SDK
/// reads the per-service variables itself, with another parser, and could take
/// such a value for a host name.
fn has_canonical_authority(value: &str, url: &Url) -> bool {
    let Some(rest) = value.strip_prefix("https://") else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let Some(after_host) = url.host_str().and_then(|host| authority.strip_prefix(host)) else {
        return false;
    };
    match after_host.strip_prefix(':') {
        Some(port) => (1..=5).contains(&port.len()) && port.bytes().all(|b| b.is_ascii_digit()),
        None => after_host.is_empty(),
    }
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::ffi::OsStringExt;

    use super::*;

    fn not_utf8(name: &str) -> [(OsString, OsString); 1] {
        [(OsString::from(name), OsString::from_vec(vec![0xff]))]
    }

    #[test]
    fn an_app_env_that_is_not_utf8_is_unknown() {
        assert_eq!(
            checked_vars(not_utf8("APP_ENV")),
            Err(EnvError::AppEnvUnknown)
        );
    }

    #[test]
    fn an_endpoint_that_is_not_utf8_is_invalid() {
        for name in ["AWS_ENDPOINT_URL", "AWS_ENDPOINT_URL_S3"] {
            assert_eq!(
                checked_vars(not_utf8(name)),
                Err(EnvError::EndpointInvalid {
                    var: name.to_owned()
                })
            );
        }
    }

    #[test]
    fn other_variables_are_ignored() {
        assert_eq!(checked_vars(not_utf8("HOME")), Ok(BTreeMap::new()));
    }
}
