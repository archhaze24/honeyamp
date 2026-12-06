//! The log: one line per event on standard error.
//!
//! Config problems, failed hotkeys and commands that cannot run yet are written here
//! until the window has a place to show them.

use std::fmt::Display;

/// Writes something worth knowing.
pub(crate) fn info(message: impl Display) {
    eprintln!("honeyamp: {message}");
}

/// Writes a problem that the app works around.
pub(crate) fn warn(message: impl Display) {
    eprintln!("honeyamp: warning: {message}");
}
