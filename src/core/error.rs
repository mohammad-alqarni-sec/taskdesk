//! One error type for every layer, with stable machine codes and exit codes.

use std::fmt;

#[derive(Debug)]
pub enum Error {
    /// The task, link or backup does not exist.
    NotFound(String),
    /// Someone else changed the task, or the request would duplicate one.
    Conflict {
        message: String,
        id: i64,
        version: i64,
    },
    /// The input is not acceptable.
    Invalid(String),
    /// Only the person at the desktop may do this.
    NeedsConfirmation(String),
    Storage(rusqlite::Error),
    Io(std::io::Error),
    /// A Windows API failed.
    System(String),
}

pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    pub fn invalid(message: impl Into<String>) -> Self {
        Error::Invalid(message.into())
    }

    /// Stable identifier used in JSON output.
    pub fn code(&self) -> &'static str {
        match self {
            Error::NotFound(_) => "not_found",
            Error::Conflict { .. } => "conflict",
            Error::Invalid(_) => "invalid",
            Error::NeedsConfirmation(_) => "confirmation_required",
            Error::Storage(_) => "storage",
            Error::Io(_) => "io",
            Error::System(_) => "system",
        }
    }

    /// Process exit code (documented in docs/CLI.md). 2 is reserved for usage.
    pub fn exit_code(&self) -> i32 {
        match self {
            Error::NotFound(_) => 3,
            Error::Conflict { .. } => 4,
            Error::NeedsConfirmation(_) => 5,
            Error::Invalid(_) => 6,
            Error::Storage(_) | Error::Io(_) => 7,
            Error::System(_) => 1,
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::NotFound(m) | Error::Invalid(m) | Error::NeedsConfirmation(m) => f.write_str(m),
            Error::Conflict { message, .. } => f.write_str(message),
            Error::Storage(e) => write!(f, "The task database reported an error: {e}"),
            Error::Io(e) => write!(f, "A file could not be read or written: {e}"),
            Error::System(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for Error {}

impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        Error::Storage(e)
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e)
    }
}

impl From<windows::core::Error> for Error {
    fn from(e: windows::core::Error) -> Self {
        Error::System(e.message())
    }
}
