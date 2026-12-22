//! Argument handling and error reporting. The password test needs `just up`.

use std::process::{Command, Output};

/// Runs the binary in a local environment that passes the start-up guard.
fn run(args: &[&str], vars: &[(&str, &str)]) -> std::io::Result<Output> {
    Command::new(env!("CARGO_BIN_EXE_patchfleet-devtool"))
        .args(args)
        .env_clear()
        .env("APP_ENV", "local")
        .env("AWS_ENDPOINT_URL", "https://127.0.0.1:9297")
        .envs(vars.iter().copied())
        .output()
}

#[test]
fn anything_but_a_known_subcommand_prints_the_usage() -> std::io::Result<()> {
    for args in [
        &[][..],
        &["frobnicate"],
        &["migrate", "extra"],
        &["seed", "extra"],
    ] {
        let output = run(args, &[])?;
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert_eq!(
            String::from_utf8_lossy(&output.stderr),
            "usage: patchfleet-devtool migrate | seed\n",
            "{args:?}"
        );
        assert!(output.stdout.is_empty(), "{args:?}");
    }
    Ok(())
}

#[test]
fn migrate_without_a_database_url_fails() -> std::io::Result<()> {
    let output = run(&["migrate"], &[])?;
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "stderr: {stderr}");
    assert!(stderr.contains("DATABASE_URL"), "stderr: {stderr}");
    assert!(output.stdout.is_empty(), "stdout must be empty");
    Ok(())
}

#[test]
fn migrate_without_the_app_role_password_fails() -> std::io::Result<()> {
    let url = "postgres://postgres:secret-pw@127.0.0.1:1/patchfleet";
    let output = run(&["migrate"], &[("DATABASE_URL", url)])?;
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "stderr: {stderr}");
    assert_eq!(stderr, "APP_DATABASE_PASSWORD is not set: run `just up`\n");
    assert!(output.stdout.is_empty(), "stdout must be empty");
    Ok(())
}

#[test]
fn seed_without_credentials_fails() -> std::io::Result<()> {
    let output = run(&["seed"], &[])?;
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "stderr: {stderr}");
    assert!(
        stderr.contains("AWS_SHARED_CREDENTIALS_FILE"),
        "stderr: {stderr}"
    );
    assert!(output.stdout.is_empty(), "stdout must be empty");
    Ok(())
}

#[test]
fn a_rejected_password_comes_with_a_way_out() -> std::io::Result<()> {
    let url = "postgres://postgres:wrong-secret-pw@127.0.0.1:5432/patchfleet";
    let app_password = "0123456789abcdef0123456789abcdef";
    let vars = [
        ("DATABASE_URL", url),
        ("APP_DATABASE_PASSWORD", app_password),
    ];
    let output = run(&["migrate"], &vars)?;
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(1), "stderr: {stderr}");
    assert!(
        stderr.contains("password in DATABASE_URL was rejected"),
        "stderr: {stderr}"
    );
    assert!(
        stderr.contains("if dev/local.env was recreated, run 'just reset'"),
        "stderr: {stderr}"
    );
    assert!(!stderr.contains("wrong-secret-pw"), "stderr: {stderr}");
    assert!(output.stdout.is_empty(), "stdout must be empty");
    Ok(())
}
