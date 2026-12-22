use std::process::ExitCode;

fn main() -> ExitCode {
    if let Err(error) = patchfleet_appenv::check_process_env() {
        eprintln!("{error}");
        return ExitCode::from(2);
    }
    ExitCode::SUCCESS
}
