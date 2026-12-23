//! `patchfleet-agent`.

mod cli;

use std::io::{self, Write};
use std::process::ExitCode;

use patchfleet_agent::enroll::{HostIdentity, enroll};
use patchfleet_agent::state::StateDir;
use patchfleet_agent::transport::check_server_url;

/// The exit code of a wrong command line or server URL.
const USAGE_ERROR: u8 = 2;

fn main() -> ExitCode {
    let command = match cli::parse(std::env::args_os().skip(1)) {
        Ok(command) => command,
        Err(error) => {
            eprintln!("{error}; {}", cli::USAGE);
            return ExitCode::from(USAGE_ERROR);
        }
    };
    let server = match check_server_url(
        &command.server,
        #[cfg(debug_assertions)]
        command.allow_insecure_http,
    ) {
        Ok(server) => server,
        Err(error) => {
            eprintln!("{error}");
            return ExitCode::from(USAGE_ERROR);
        }
    };
    let state_dir = StateDir::new(command.state_dir);
    // Before the token is read: there is no use for it here.
    if let Err(error) = state_dir.ensure_unenrolled() {
        return failure(&error);
    }
    let token = match cli::read_token(command.token_file.as_deref(), io::stdin().lock()) {
        Ok((token, warning)) => {
            if let Some(warning) = warning {
                eprintln!("{warning}");
            }
            token
        }
        Err(error) => return failure(&error),
    };
    let identity = match HostIdentity::detect() {
        Ok(identity) => identity,
        Err(error) => return failure(&error),
    };
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => return failure(&error),
    };
    match runtime.block_on(enroll(&server, &token, &state_dir, identity)) {
        Ok(enrolled) => {
            // The host is enrolled, whether or not anyone reads this.
            let _ = writeln!(
                io::stdout(),
                "enrolled: host {}, tenant {}",
                enrolled.host_id,
                enrolled.tenant_id
            );
            ExitCode::SUCCESS
        }
        Err(error) => failure(&error),
    }
}

fn failure(error: &dyn std::error::Error) -> ExitCode {
    eprintln!("{error}");
    ExitCode::FAILURE
}
