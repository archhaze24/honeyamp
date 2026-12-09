//! The integration tests of the library crate, built as one test binary: every file is a module.

#[macro_use]
mod common;

mod library;
mod real_library;
mod robustness;
