//! What the binary needs before it serves. The tests that start it with a session
//! key need the emulator of `just up`.

// `allow-unwrap-in-tests` does not reach helper functions.
#![allow(clippy::unwrap_used)]

use std::net::TcpListener;
use std::process::{Command, Output};

use patchfleet_db::testing::TestDatabase;

/// The session key that `devtool seed` creates.
const SECRET_ID: &str = "patchfleet-local/session-key";

/// Runs the binary with the environment of `dev/emulator.env` and `vars`. It
/// listens on no fixed port, should it get that far.
fn run(vars: &[(&str, &str)]) -> Output {
    let emulator = ["AWS_SHARED_CREDENTIALS_FILE", "SSL_CERT_FILE"].map(|name| {
        let value =
            std::env::var(name).unwrap_or_else(|_| panic!("{name} is not set: use `just test`"));
        (name, value)
    });
    command(vars).envs(emulator).output().unwrap()
}

fn command(vars: &[(&str, &str)]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_patchfleet-api"));
    command
        .env_clear()
        .env("APP_ENV", "local")
        .env("AWS_ENDPOINT_URL", "https://127.0.0.1:9297")
        .env("AWS_REGION", "us-east-1")
        .env("API_BIND", "127.0.0.1:0")
        .envs(vars.iter().copied());
    command
}

/// Fails unless the binary exited with status 1 and one line on stderr, which is
/// returned.
#[track_caller]
fn refusal(output: Output) -> String {
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert_eq!(output.status.code(), Some(1), "stderr: {stderr}");
    assert_eq!(stderr.lines().count(), 1, "stderr: {stderr}");
    assert!(output.stdout.is_empty(), "stdout must be empty");
    assert!(!stderr.contains("postgres://"), "a URL in: {stderr}");
    stderr
}

#[test]
fn the_api_refuses_the_owner_database_role() {
    let owner_url = TestDatabase::shared().owner_url();
    let stderr = refusal(run(&[
        ("APP_DATABASE_URL", owner_url),
        ("SESSION_KEY_SECRET_ID", SECRET_ID),
    ]));
    assert!(
        stderr.contains("services connect as patchfleet_app"),
        "{stderr}"
    );
}

#[test]
fn a_missing_app_database_url_is_one_line() {
    for vars in [
        &[("SESSION_KEY_SECRET_ID", SECRET_ID)][..],
        &[
            ("SESSION_KEY_SECRET_ID", SECRET_ID),
            ("APP_DATABASE_URL", ""),
        ],
        // The owner's URL is not a substitute.
        &[
            ("SESSION_KEY_SECRET_ID", SECRET_ID),
            (
                "DATABASE_URL",
                "postgres://postgres:hunter2@127.0.0.1/patchfleet",
            ),
        ],
    ] {
        let stderr = refusal(command(vars).output().unwrap());
        assert!(stderr.contains("APP_DATABASE_URL"), "{stderr}");
        assert!(stderr.contains("just up"), "{stderr}");
        assert!(!stderr.contains("hunter2"), "{stderr}");
    }
}

#[test]
fn a_missing_secret_id_is_one_line() {
    let url = "postgres://patchfleet_app:hunter2@127.0.0.1/patchfleet";
    let stderr = refusal(command(&[("APP_DATABASE_URL", url)]).output().unwrap());
    assert!(stderr.contains("SESSION_KEY_SECRET_ID"), "{stderr}");
    assert!(!stderr.contains("hunter2"), "{stderr}");
}

#[test]
fn a_missing_secret_says_to_run_just_up() {
    let stderr = refusal(run(&[
        ("APP_DATABASE_URL", TestDatabase::shared().app_url()),
        ("SESSION_KEY_SECRET_ID", "patchfleet-local/no-such-secret"),
    ]));
    assert!(
        stderr.contains("patchfleet-local/no-such-secret"),
        "{stderr}"
    );
    assert!(stderr.contains("run `just up`"), "{stderr}");
}

#[test]
fn a_database_url_that_does_not_work_is_one_line_without_it() {
    let app_url = TestDatabase::shared().app_url();
    let wrong_password = app_url.replacen("patchfleet_app:", "patchfleet_app:hunter2", 1);
    for url in [&wrong_password, "hunter2"] {
        let stderr = refusal(run(&[
            ("APP_DATABASE_URL", url),
            ("SESSION_KEY_SECRET_ID", SECRET_ID),
        ]));
        assert!(stderr.contains("APP_DATABASE_URL"), "{stderr}");
        assert!(!stderr.contains("hunter2"), "{stderr}");
    }
}

#[test]
fn a_database_that_never_answers_ends_the_start() {
    // The kernel accepts the connection, and nobody ever answers on it.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let url = format!("postgres://patchfleet_app:hunter2@{address}/patchfleet");

    let stderr = refusal(run(&[
        ("APP_DATABASE_URL", &url),
        ("SESSION_KEY_SECRET_ID", SECRET_ID),
        ("API_START_LIMIT_SECONDS", "3"),
    ]));

    assert!(stderr.contains("within 3 seconds"), "{stderr}");
    for private in ["hunter2", SECRET_ID, &address.to_string()] {
        assert!(!stderr.contains(private), "{stderr}");
    }
    // It was the database that it waited for, not the emulator before it.
    listener.set_nonblocking(true).unwrap();
    listener.accept().unwrap();
}
