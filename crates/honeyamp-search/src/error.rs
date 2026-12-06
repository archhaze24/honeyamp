//! Error types.

use std::fmt;

/// Why an index or an engine could not be built.
#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    /// The worker threads could not be started.
    ThreadPool(rayon::ThreadPoolBuildError),
    /// The data does not fit the index: offsets are 32 bits wide, which allows about two
    /// billion characters of names, four gigabytes of lyrics and 65 535 distinct genres.
    TooLarge {
        /// What overflowed.
        what: &'static str,
    },
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::ThreadPool(_) => f.write_str("could not start the search threads"),
            Error::TooLarge { what } => write!(f, "too much data for the search index: {what}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::ThreadPool(source) => Some(source),
            Error::TooLarge { .. } => None,
        }
    }
}

impl From<rayon::ThreadPoolBuildError> for Error {
    fn from(source: rayon::ThreadPoolBuildError) -> Error {
        Error::ThreadPool(source)
    }
}

/// The search was cancelled through its [`Cancel`](crate::Cancel) handle before it finished.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cancelled;

impl fmt::Display for Cancelled {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the search was cancelled")
    }
}

impl std::error::Error for Cancelled {}
