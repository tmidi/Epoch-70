use std::process::ExitCode;

use patchfleet_db::DbError;

const USAGE: &str = "usage: patchfleet-devtool migrate";

fn main() -> ExitCode {
    if let Err(error) = patchfleet_appenv::check_process_env() {
        eprintln!("{error}");
        return ExitCode::from(2);
    }
    let mut args = std::env::args_os().skip(1);
    match (args.next(), args.next()) {
        (Some(command), None) if command == "migrate" => migrate(),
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
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("cannot start the async runtime: {error}");
            return ExitCode::FAILURE;
        }
    };
    match runtime.block_on(patchfleet_db::migrate(&database_url)) {
        Ok(applied) => {
            println!("{}", applied_message(applied));
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{error}");
            if matches!(error, DbError::PasswordRejected) {
                eprintln!("if dev/local.env was recreated, run 'just reset'");
            }
            ExitCode::FAILURE
        }
    }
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
