//! The binary refuses to start outside a loopback-only local environment.

use std::process::{Command, Output};

fn run(vars: &[(&str, &str)]) -> std::io::Result<Output> {
    Command::new(env!("CARGO_BIN_EXE_patchfleet-devtool"))
        .env_clear()
        .envs(vars.iter().copied())
        .output()
}

fn assert_refused(vars: &[(&str, &str)], message: &str) -> std::io::Result<()> {
    let output = run(vars)?;
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "stderr: {stderr}");
    assert!(stderr.contains(message), "stderr: {stderr}");
    assert!(output.stdout.is_empty(), "stdout must be empty");
    Ok(())
}

#[test]
fn a_real_aws_endpoint_is_refused() -> std::io::Result<()> {
    assert_refused(
        &[
            ("APP_ENV", "local"),
            ("AWS_ENDPOINT_URL", "https://sqs.us-east-1.amazonaws.com"),
        ],
        "AWS_ENDPOINT_URL must be a loopback address",
    )
}

#[test]
fn a_missing_app_env_is_refused() -> std::io::Result<()> {
    assert_refused(
        &[("AWS_ENDPOINT_URL", "https://sqs.us-east-1.amazonaws.com")],
        "APP_ENV",
    )
}
