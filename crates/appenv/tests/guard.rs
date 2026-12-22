//! Table tests for the environment check and loopback guard.

use std::collections::BTreeMap;

use patchfleet_appenv::{AppEnv, EnvError, check};

const LOOPBACK: &str = "https://127.0.0.1:9297";

fn vars(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
        .collect()
}

fn outcome(pairs: &[(&str, &str)]) -> Result<(), EnvError> {
    check(&vars(pairs)).map(|_| ())
}

fn endpoint(value: &str) -> Result<(), EnvError> {
    outcome(&[("APP_ENV", "local"), ("AWS_ENDPOINT_URL", value)])
}

#[test]
fn loopback_ip_literals_are_accepted() {
    for value in [
        "https://127.0.0.1:9297",
        "https://127.0.0.2:9297",
        "https://[::1]:9297",
    ] {
        assert_eq!(endpoint(value), Ok(()), "{value}");
    }
}

#[test]
fn every_other_host_is_refused() {
    for value in [
        "https://localhost:9297",
        "https://127.0.0.1.example.com:9297",
        "https://127.0.0.1@example.com:9297",
        "https://example.com/#@127.0.0.1",
        "https://[::ffff:127.0.0.1]:9297",
        "https://0.0.0.0:9297",
        "https://169.254.169.254",
        "https://10.0.0.5:9297",
        "https://sqs.us-east-1.amazonaws.com",
    ] {
        let result = endpoint(value);
        assert!(
            matches!(
                &result,
                Err(EnvError::EndpointNotLoopback { var, .. }) if var == "AWS_ENDPOINT_URL"
            ),
            "{value}: {result:?}"
        );
    }
}

#[test]
fn plain_http_is_refused() {
    assert_eq!(
        endpoint("http://127.0.0.1:9297"),
        Err(EnvError::EndpointNotHttps {
            var: "AWS_ENDPOINT_URL".to_owned()
        })
    );
}

#[test]
fn unparsable_endpoints_are_refused() {
    for value in ["", "127.0.0.1:9297", "not a url"] {
        assert_eq!(
            endpoint(value),
            Err(EnvError::EndpointInvalid {
                var: "AWS_ENDPOINT_URL".to_owned()
            }),
            "{value:?}"
        );
    }
}

#[test]
fn the_global_endpoint_is_required() {
    assert_eq!(
        outcome(&[("APP_ENV", "local")]),
        Err(EnvError::EndpointMissing)
    );
    assert_eq!(
        outcome(&[("APP_ENV", "local"), ("AWS_ENDPOINT_URL_SQS", LOOPBACK)]),
        Err(EnvError::EndpointMissing)
    );
}

#[test]
fn service_endpoints_are_checked_too() {
    let result = outcome(&[
        ("APP_ENV", "local"),
        ("AWS_ENDPOINT_URL", LOOPBACK),
        ("AWS_ENDPOINT_URL_S3", "https://s3.amazonaws.com"),
    ]);
    assert!(
        matches!(
            &result,
            Err(EnvError::EndpointNotLoopback { var, .. }) if var == "AWS_ENDPOINT_URL_S3"
        ),
        "{result:?}"
    );
    assert_eq!(
        outcome(&[
            ("APP_ENV", "local"),
            ("AWS_ENDPOINT_URL", LOOPBACK),
            ("AWS_ENDPOINT_URL_SQS", LOOPBACK),
        ]),
        Ok(())
    );
}

#[test]
fn app_env_is_required() {
    assert_eq!(
        outcome(&[("AWS_ENDPOINT_URL", LOOPBACK)]),
        Err(EnvError::AppEnvMissing)
    );
}

#[test]
fn app_env_must_be_exactly_local() {
    for value in ["Local", "LOCAL", " local", "dev", "production", ""] {
        assert_eq!(
            outcome(&[("APP_ENV", value), ("AWS_ENDPOINT_URL", LOOPBACK)]),
            Err(EnvError::AppEnvUnknown),
            "{value:?}"
        );
    }
}

#[test]
fn the_checked_environment_carries_its_values() {
    let env = check(&vars(&[
        ("APP_ENV", "local"),
        ("AWS_ENDPOINT_URL", LOOPBACK),
    ]));
    let Ok(env) = env else {
        panic!("a loopback environment must be accepted");
    };
    assert_eq!(env.app_env(), AppEnv::Local);
    assert_eq!(env.aws_endpoint().as_str(), "https://127.0.0.1:9297/");
}

#[test]
fn error_text_never_contains_the_url() {
    for value in [
        "https://user:hunter2@example.com",
        "http://user:hunter2@127.0.0.1",
        "user:hunter2",
        "https://user:hunter2@exa mple.com",
    ] {
        let Err(error) = endpoint(value) else {
            panic!("{value} must be refused");
        };
        assert!(!error.to_string().contains("hunter2"), "{error}");
        assert!(!format!("{error:?}").contains("hunter2"), "{error:?}");
    }
}

#[test]
fn the_loopback_error_names_the_variable() {
    let Err(error) = endpoint("https://sqs.us-east-1.amazonaws.com") else {
        panic!("a real AWS endpoint must be refused");
    };
    let text = error.to_string();
    assert!(
        text.contains("AWS_ENDPOINT_URL must be a loopback address"),
        "{text}"
    );
}
