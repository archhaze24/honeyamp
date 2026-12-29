//! The integration tests of the core crate, built as one test binary: every file is a module.

#[macro_use]
mod common;

mod automatic_caches;
mod caches_and_drives;
mod docs;
mod history_sync;
mod player;
mod player_edge_cases;
mod real_library;
