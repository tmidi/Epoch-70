use std::process::ExitCode;

use tokio::signal::unix::{SignalKind, signal};

fn main() -> ExitCode {
    if let Err(error) = patchfleet_appenv::check_process_env() {
        eprintln!("{error}");
        return ExitCode::from(2);
    }
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .init();
    if let Err(error) = wait_for_shutdown() {
        tracing::error!(%error, "cannot wait for a signal");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

/// Returns on SIGINT or SIGTERM.
#[tokio::main(flavor = "current_thread")]
async fn wait_for_shutdown() -> std::io::Result<()> {
    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut terminate = signal(SignalKind::terminate())?;
    tracing::info!("ready");
    tokio::select! {
        _ = interrupt.recv() => {}
        _ = terminate.recv() => {}
    }
    Ok(())
}
