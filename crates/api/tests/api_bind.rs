//! The binary stops at once when `API_BIND` cannot be used.

use std::process::Command;

#[test]
fn an_api_bind_that_is_not_a_socket_address_is_refused() -> std::io::Result<()> {
    let output = Command::new(env!("CARGO_BIN_EXE_patchfleet-api"))
        .env_clear()
        .env("APP_ENV", "local")
        .env("AWS_ENDPOINT_URL", "https://127.0.0.1:9297")
        .env("API_BIND", "localhost")
        .output()?;

    let stderr = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(2), "stderr: {stderr}");
    assert!(stderr.contains("API_BIND"), "stderr: {stderr}");
    assert!(output.stdout.is_empty(), "stdout must be empty");
    Ok(())
}
