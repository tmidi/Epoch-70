mod config;

use std::env::{self, VarError};
use std::net::SocketAddr;
use std::process::ExitCode;

use patchfleet_api::AppState;
use tokio::net::TcpListener;
use tokio::signal::unix::{SignalKind, signal};

const DEFAULT_BIND: &str = "127.0.0.1:3000";

#[tokio::main]
async fn main() -> ExitCode {
    let checked = match patchfleet_appenv::check_process_env() {
        Ok(checked) => checked,
        Err(error) => {
            eprintln!("{error}");
            return ExitCode::from(2);
        }
    };
    let Some(address) = bind_address() else {
        eprintln!("API_BIND is not a socket address such as {DEFAULT_BIND}");
        return ExitCode::from(2);
    };
    let state = match config::load(&checked).await {
        Ok(state) => state,
        Err(error) => {
            eprintln!("{error}");
            return ExitCode::FAILURE;
        }
    };
    // Not before: a failure above is one line, without what the libraries log.
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .init();
    if let Err(error) = serve(address, state).await {
        tracing::error!(%error, "cannot serve");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

/// `API_BIND`, or the default when it is not set.
fn bind_address() -> Option<SocketAddr> {
    match env::var("API_BIND") {
        Ok(value) => value.parse().ok(),
        Err(VarError::NotPresent) => DEFAULT_BIND.parse().ok(),
        Err(VarError::NotUnicode(_)) => None,
    }
}

/// Serves requests until SIGINT or SIGTERM.
async fn serve(address: SocketAddr, state: AppState) -> std::io::Result<()> {
    let listener = TcpListener::bind(address).await?;
    // Registered before `ready`, so that a signal sent after it is not lost.
    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut terminate = signal(SignalKind::terminate())?;
    tracing::info!("ready");
    let app = patchfleet_api::router(state).into_make_service_with_connect_info::<SocketAddr>();
    axum::serve(listener, app)
        .with_graceful_shutdown(async move {
            tokio::select! {
                _ = interrupt.recv() => {}
                _ = terminate.recv() => {}
            }
        })
        .await
}
