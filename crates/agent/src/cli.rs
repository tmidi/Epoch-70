//! The command line and the enrollment token.

use std::ffi::OsString;
use std::fs::File;
use std::io::{self, Read};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

/// The line that every usage error ends with.
#[cfg(not(debug_assertions))]
pub const USAGE: &str =
    "usage: patchfleet-agent enroll --server <url> --state-dir <dir> [--token-file <path>]";
/// The line that every usage error ends with.
#[cfg(debug_assertions)]
pub const USAGE: &str = "usage: patchfleet-agent enroll --server <url> --state-dir <dir> \
     [--token-file <path>] [--allow-insecure-http]";

/// Permission bits with which others than the owner can read a file.
const OTHERS_READ: u32 = 0o044;
/// More than a token and its line ending take.
const MAX_TOKEN_INPUT: u64 = 1024;

/// `enroll` and its options.
#[derive(Debug, PartialEq, Eq)]
pub struct Enroll {
    /// The server URL, not yet checked.
    pub server: String,
    /// Where the enrollment is kept.
    pub state_dir: PathBuf,
    /// Where the token is. `None`: on standard input.
    pub token_file: Option<PathBuf>,
    /// Let an `http` server through.
    #[cfg(debug_assertions)]
    pub allow_insecure_http: bool,
}

/// A wrong command line. No variant quotes an argument: a token that was given as
/// one must not be printed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum UsageError {
    /// Not `enroll`.
    #[error("the command must be `enroll`")]
    Command,
    /// An option this program does not have.
    #[error("unknown option")]
    UnknownOption,
    /// An argument that belongs to no option.
    #[error("unexpected argument (the token is never one: use --token-file or standard input)")]
    UnexpectedArgument,
    /// An option at the end of the line.
    #[error("an option has no value")]
    NoValue,
    /// An option that was given before.
    #[error("an option is repeated")]
    Repeated,
    /// `--server` or `--state-dir` is not there.
    #[error("--server and --state-dir are required")]
    Required,
}

/// Reads the arguments that follow the program's name.
pub fn parse(arguments: impl IntoIterator<Item = OsString>) -> Result<Enroll, UsageError> {
    let mut arguments = arguments.into_iter();
    if arguments.next().is_none_or(|command| command != "enroll") {
        return Err(UsageError::Command);
    }
    let (mut server, mut state_dir, mut token_file) = (None, None, None);
    #[cfg(debug_assertions)]
    let mut allow_insecure_http = false;
    while let Some(argument) = arguments.next() {
        let slot = match argument.to_str() {
            Some("--server") => &mut server,
            Some("--state-dir") => &mut state_dir,
            Some("--token-file") => &mut token_file,
            #[cfg(debug_assertions)]
            Some("--allow-insecure-http") => {
                allow_insecure_http = true;
                continue;
            }
            _ if argument.as_encoded_bytes().starts_with(b"-") => {
                return Err(UsageError::UnknownOption);
            }
            _ => return Err(UsageError::UnexpectedArgument),
        };
        let value = arguments.next().ok_or(UsageError::NoValue)?;
        if slot.replace(value).is_some() {
            return Err(UsageError::Repeated);
        }
    }
    let (Some(server), Some(state_dir)) = (server, state_dir) else {
        return Err(UsageError::Required);
    };
    Ok(Enroll {
        // A URL that is not text is no URL: the check refuses the empty one.
        server: server.into_string().unwrap_or_default(),
        state_dir: state_dir.into(),
        token_file: token_file.map(PathBuf::from),
        #[cfg(debug_assertions)]
        allow_insecure_http,
    })
}

/// Why there is no token. Nothing of what was read is kept.
#[derive(Debug, thiserror::Error)]
pub enum TokenError {
    /// The token file could not be read. Its path is not repeated: it may be the
    /// token itself, given where the path belongs.
    #[error("cannot read the token file given with --token-file: {0}")]
    File(io::ErrorKind),
    /// Standard input could not be read.
    #[error("cannot read the token from standard input: {0}")]
    Input(io::Error),
    /// Nothing but a line ending.
    #[error("the token is empty")]
    Empty,
    /// Longer than any token.
    #[error("the token is too long")]
    TooLong,
}

/// The token of `file`, or of `input` without one, without its line ending. The
/// second value is a warning to show.
pub fn read_token(
    file: Option<&Path>,
    input: impl Read,
) -> Result<(String, Option<String>), TokenError> {
    let Some(path) = file else {
        return Ok((token_of(input, TokenError::Input)?, None));
    };
    let read_error = |error: io::Error| TokenError::File(error.kind());
    let file = File::open(path).map_err(read_error)?;
    let found = file.metadata().map_err(read_error)?;
    // A pipe or a terminal has a mode of its own, which says nothing.
    let exposed = found.is_file() && found.permissions().mode() & OTHERS_READ != 0;
    // The file was opened, so this is its path and not a token.
    let warning = exposed.then(|| {
        let path = path.display();
        format!("warning: {path} is readable by group or others")
    });
    Ok((token_of(file, read_error)?, warning))
}

fn token_of(
    input: impl Read,
    read_error: impl FnOnce(io::Error) -> TokenError,
) -> Result<String, TokenError> {
    let mut token = String::new();
    input
        .take(MAX_TOKEN_INPUT + 1)
        .read_to_string(&mut token)
        .map_err(read_error)?;
    if token.len() as u64 > MAX_TOKEN_INPUT {
        return Err(TokenError::TooLong);
    }
    if token.ends_with('\n') {
        token.pop();
        if token.ends_with('\r') {
            token.pop();
        }
    }
    if token.is_empty() {
        return Err(TokenError::Empty);
    }
    Ok(token)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_words(words: &[&str]) -> Result<Enroll, UsageError> {
        parse(words.iter().map(OsString::from))
    }

    #[test]
    fn enroll_takes_its_options_in_any_order() {
        let parsed = parse_words(&[
            "enroll",
            "--token-file",
            "t",
            "--state-dir",
            "d",
            "--server",
            "u",
        ])
        .unwrap();
        assert_eq!(parsed.server, "u");
        assert_eq!(parsed.state_dir, Path::new("d"));
        assert_eq!(parsed.token_file.as_deref(), Some(Path::new("t")));
    }

    #[test]
    fn a_wrong_command_line_is_refused_without_quoting_it() {
        let full = ["enroll", "--server", "u", "--state-dir", "d"];
        for (words, expected) in [
            (vec![], UsageError::Command),
            (vec!["pfe_secret"], UsageError::Command),
            (
                [&full[..], &["pfe_secret"]].concat(),
                UsageError::UnexpectedArgument,
            ),
            (
                [&full[..], &["--token", "pfe_secret"]].concat(),
                UsageError::UnknownOption,
            ),
            (
                [&full[..], &["--server", "pfe_secret"]].concat(),
                UsageError::Repeated,
            ),
            ([&full[..], &["--token-file"]].concat(), UsageError::NoValue),
            (vec!["enroll", "--server", "u"], UsageError::Required),
        ] {
            let error = parse_words(&words).unwrap_err();
            assert_eq!(error, expected, "{words:?}");
            assert!(!error.to_string().contains("secret"), "{error}");
        }
    }

    #[test]
    fn one_line_ending_is_taken_off_the_token_and_nothing_else() {
        for (input, token) in [
            ("abc", "abc"),
            ("abc\n", "abc"),
            ("abc\r\n", "abc"),
            ("abc\n\n", "abc\n"),
            (" abc \n", " abc "),
            ("abc\r", "abc\r"),
        ] {
            let (read, warning) = read_token(None, input.as_bytes()).unwrap();
            assert_eq!(read, token, "{input:?}");
            assert_eq!(warning, None);
        }
        for empty in ["", "\n", "\r\n"] {
            assert!(matches!(
                read_token(None, empty.as_bytes()),
                Err(TokenError::Empty)
            ));
        }
        assert!(matches!(
            read_token(None, io::repeat(b'a')),
            Err(TokenError::TooLong)
        ));
    }
}
