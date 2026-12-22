use std::process::ExitCode;

use patchfleet_appenv::CheckedEnv;
use patchfleet_db::DbError;
use tokio::runtime::Runtime;

const USAGE: &str = "usage: patchfleet-devtool migrate | seed";
/// Start of the name of every local AWS resource.
const SEED_PREFIX: &str = "patchfleet-local";

fn main() -> ExitCode {
    let env = match patchfleet_appenv::check_process_env() {
        Ok(env) => env,
        Err(error) => {
            eprintln!("{error}");
            return ExitCode::from(2);
        }
    };
    let mut args = std::env::args_os().skip(1);
    match (args.next(), args.next()) {
        (Some(command), None) if command == "migrate" => migrate(),
        (Some(command), None) if command == "seed" => seed(&env),
        _ => {
            eprintln!("{USAGE}");
            ExitCode::from(2)
        }
    }
}

fn migrate() -> ExitCode {
    let Ok(database_url) = std::env::var("DATABASE_URL") else {
        eprintln!("DATABASE_URL is not set: run `just up`");
        return ExitCode::FAILURE;
    };
    let Ok(app_password) = std::env::var("APP_DATABASE_PASSWORD") else {
        eprintln!("APP_DATABASE_PASSWORD is not set: run `just up`");
        return ExitCode::FAILURE;
    };
    let Some(runtime) = runtime() else {
        return ExitCode::FAILURE;
    };
    let result = runtime.block_on(async {
        let applied = patchfleet_db::migrate(&database_url).await?;
        println!("{}", applied_message(applied));
        patchfleet_db::set_app_role_password(&database_url, &app_password).await
    });
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            if matches!(error, DbError::PasswordRejected(_)) {
                eprintln!("if dev/local.env was recreated, run 'just reset'");
            }
            ExitCode::FAILURE
        }
    }
}

fn seed(env: &CheckedEnv) -> ExitCode {
    let Some(runtime) = runtime() else {
        return ExitCode::FAILURE;
    };
    let result = runtime.block_on(async {
        let config = patchfleet_appenv::aws::aws_sdk_config(env)
            .await
            .map_err(|error| error.to_string())?;
        patchfleet_devtool::seed(&config, SEED_PREFIX)
            .await
            .map_err(|error| error.to_string())
    });
    match result {
        Ok(report) => {
            for (item, outcome) in report.items {
                println!("{outcome} {item}");
            }
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

/// The async runtime, or `None` after saying why it could not start.
fn runtime() -> Option<Runtime> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .inspect_err(|error| eprintln!("cannot start the async runtime: {error}"))
        .ok()
}

fn applied_message(applied: usize) -> String {
    let plural = if applied == 1 { "" } else { "s" };
    format!("applied {applied} migration{plural}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_one_migration_is_singular() {
        assert_eq!(applied_message(0), "applied 0 migrations");
        assert_eq!(applied_message(1), "applied 1 migration");
        assert_eq!(applied_message(2), "applied 2 migrations");
    }
}
