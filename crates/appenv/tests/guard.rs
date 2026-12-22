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

/// The outcome of `value` in the global variable, then in a per-service one.
fn in_both_variables(value: &str) -> [(&'static str, Result<(), EnvError>); 2] {
    [
        ("AWS_ENDPOINT_URL", endpoint(value)),
        (
            "AWS_ENDPOINT_URL_S3",
            outcome(&[
                ("APP_ENV", "local"),
                ("AWS_ENDPOINT_URL", LOOPBACK),
                ("AWS_ENDPOINT_URL_S3", value),
            ]),
        ),
    ]
}

/// `url` reads each of these as a loopback address. The SDK reads a per-service
/// variable with another parser, which may not.
#[test]
fn a_loopback_address_not_in_canonical_form_is_refused() {
    let mut wrong = Vec::new();
    for value in [
        "https://127.0.0.1.:9297",
        "https://2130706433:9297",
        "https://0x7f.1:9297",
        "https://017700000001:9297",
        "https://127.1:9297",
        "https://[0:0:0:0:0:0:0:1]:9297",
        "HTTPS://127.0.0.1:9297",
        "https:127.0.0.1:9297",
        "https://user:pw@127.0.0.1:9297",
        "https://@127.0.0.1:9297",
        "https://127.0.0.1\\@example.com",
        " https://127.0.0.1:9297",
        "https://127.0.0.1:9297\t",
        "https://127.0.0.1:",
        "https://127.0.0.1:/",
        "https://127.0.0.1:009297",
        "https://127.0.0.1:+9297",
    ] {
        for (name, result) in in_both_variables(value) {
            let expected = Err(EnvError::EndpointInvalid {
                var: name.to_owned(),
            });
            if result != expected {
                wrong.push(format!("{name}={value:?}: {result:?}"));
            }
        }
    }
    assert!(wrong.is_empty(), "not refused:\n{}", wrong.join("\n"));
}

#[test]
fn a_canonical_loopback_address_is_accepted_in_every_variable() {
    for value in [
        "https://127.0.0.1:9297",
        "https://127.0.0.1:9297/",
        "https://127.0.0.2:9297",
        "https://[::1]:9297",
        "https://127.0.0.1",
    ] {
        for (name, result) in in_both_variables(value) {
            assert_eq!(result, Ok(()), "{name}={value:?}");
        }
    }
}

#[test]
fn error_text_never_contains_the_user_information() {
    for (name, result) in in_both_variables("https://user:pw@127.0.0.1:9297") {
        let Err(error) = result else {
            panic!("user information in {name} must be refused");
        };
        for text in [error.to_string(), format!("{error:?}")] {
            assert!(!text.contains("pw"), "{text}");
            assert!(!text.contains("user"), "{text}");
        }
    }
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
