//! The errors of the library store.
//!
//! Bad music files are never errors: a scan lists them as
//! [problems](crate::problem::Problem). An error means the store itself could not do what
//! was asked.

use std::path::PathBuf;

/// What can go wrong in the library store.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The cache folder cannot be created or written to.
    #[error("cannot use the cache folder {path}: {source}")]
    CacheDir {
        /// The cache folder.
        path: PathBuf,
        /// The underlying error.
        #[source]
        source: std::io::Error,
    },
    /// The library database cannot be opened, even after starting it afresh.
    #[error("cannot use the library database: {0}")]
    Database(#[from] rusqlite::Error),
    /// A cache file cannot be written.
    #[error("cannot write {path}: {source}")]
    Write {
        /// The file.
        path: PathBuf,
        /// The underlying error.
        #[source]
        source: std::io::Error,
    },
    /// A library folder's path is not valid Unicode. Such a path cannot be stored.
    #[error("the library folder path {0:?} is not valid Unicode")]
    RootNotUnicode(PathBuf),
    /// A relative library folder could not be made absolute.
    #[error("cannot resolve the library folder {path}: {source}")]
    RootNotResolved {
        /// The folder as given.
        path: PathBuf,
        /// The underlying error.
        #[source]
        source: std::io::Error,
    },
}

/// Result type of the library store.
pub type Result<T> = std::result::Result<T, Error>;
