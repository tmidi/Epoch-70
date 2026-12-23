//! What the service needs before it serves. No error holds a URL or the session
//! key, so each is safe to print.

use std::env;
use std::time::Duration;

use aws_sdk_secretsmanager::error::{ProvideErrorMetadata, SdkError};
use patchfleet_api::AppState;
use patchfleet_appenv::CheckedEnv;
use patchfleet_appenv::aws::AwsConfigError;
use patchfleet_db::{Db, DbError};

/// Never `DATABASE_URL`: that is the owner's.
const DATABASE_URL: &str = "APP_DATABASE_URL";
const SECRET_ID: &str = "SESSION_KEY_SECRET_ID";

/// For everything in [`load`] together. Neither the database nor the secret request
/// has a limit of its own.
const LIMIT: Duration = Duration::from_secs(30);

#[derive(Debug, thiserror::Error)]
pub enum StartError {
    #[error("{0} is not set: run `just up` and start the API with `just dev`")]
    Missing(&'static str),
    #[error(transparent)]
    Aws(#[from] AwsConfigError),
    #[error("the secret {0} does not exist: run `just up`")]
    NoSecret(String),
    #[error("cannot read the secret {id}: {reason}")]
    Unreadable { id: String, reason: String },
    #[error("the secret {0} is not 64 hexadecimal digits")]
    Malformed(String),
    #[error(transparent)]
    Database(#[from] DbError),
    #[error(
        "cannot start: the database or Secrets Manager did not answer within {} seconds: \
         run `just up`",
        .0.as_secs()
    )]
    TooSlow(Duration),
}

/// Reads the settings, fetches the session key and connects to the database.
pub async fn load(checked: &CheckedEnv) -> Result<AppState, StartError> {
    let limit = limit();
    tokio::time::timeout(limit, load_unlimited(checked))
        .await
        .map_err(|_| StartError::TooSlow(limit))?
}

/// Debug builds take a shorter limit from `API_START_LIMIT_SECONDS`, for the test of
/// it. Release builds do not read the variable.
fn limit() -> Duration {
    #[cfg(debug_assertions)]
    if let Some(seconds) = env::var("API_START_LIMIT_SECONDS")
        .ok()
        .and_then(|value| value.parse().ok())
    {
        return LIMIT.min(Duration::from_secs(seconds));
    }
    LIMIT
}

async fn load_unlimited(checked: &CheckedEnv) -> Result<AppState, StartError> {
    let database_url = variable(DATABASE_URL)?;
    let secret_id = variable(SECRET_ID)?;
    let session_key = session_key(checked, secret_id).await?;
    let db = Db::connect(&database_url).await?;
    Ok(AppState::new(db, session_key))
}

fn variable(name: &'static str) -> Result<String, StartError> {
    env::var(name)
        .ok()
        .filter(|value| !value.is_empty())
        .ok_or(StartError::Missing(name))
}

async fn session_key(checked: &CheckedEnv, id: String) -> Result<[u8; 32], StartError> {
    let config = patchfleet_appenv::aws::aws_sdk_config(checked).await?;
    let secret = aws_sdk_secretsmanager::Client::new(&config)
        .get_secret_value()
        .secret_id(&id)
        .send()
        .await;
    let secret = match secret {
        Ok(secret) => secret,
        Err(error)
            if error
                .as_service_error()
                .is_some_and(|error| error.is_resource_not_found_exception()) =>
        {
            return Err(StartError::NoSecret(id));
        }
        Err(error) => {
            let reason = reason(&error);
            return Err(StartError::Unreadable { id, reason });
        }
    };
    secret
        .secret_string()
        .and_then(parse_key)
        .ok_or(StartError::Malformed(id))
}

/// The error's code, or the kind of failure. The details could quote the answer,
/// which holds the key.
fn reason<E: ProvideErrorMetadata, R>(error: &SdkError<E, R>) -> String {
    match error {
        SdkError::ServiceError(error) => error.err().code().unwrap_or("unknown error").to_owned(),
        SdkError::TimeoutError(_) | SdkError::DispatchFailure(_) => {
            "no answer from Secrets Manager: run `just up`".to_owned()
        }
        _ => "the request to Secrets Manager failed".to_owned(),
    }
}

fn parse_key(text: &str) -> Option<[u8; 32]> {
    // `from_str_radix` alone would take a sign.
    if text.len() != 64 || !text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let mut key = [0; 32];
    for (index, byte) in key.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[2 * index..2 * index + 2], 16).ok()?;
    }
    Some(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_is_64_hexadecimal_digits() {
        let mut key = [0; 32];
        key[0] = 0x0f;
        key[31] = 0xa0;
        let text = format!("0f{}a0", "00".repeat(30));
        assert_eq!(parse_key(&text), Some(key));
        assert_eq!(parse_key(&text.to_uppercase()), Some(key));
        for refused in [
            String::new(),
            text[1..].to_owned(),
            format!("{text}00"),
            format!("+f{}a0", "00".repeat(30)),
            format!("{text}\n"),
            "é".repeat(32),
        ] {
            assert_eq!(parse_key(&refused), None, "{refused:?}");
        }
    }
}
