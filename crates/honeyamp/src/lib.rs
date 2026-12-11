//! honeyamp, an album-centric, keyboard-first music player: the application.
//!
//! The `honeyamp` binary is [`run`]. The library holds the application shell, which
//! the player plugs into through [`player::Player`]:
//!
//! - [`cli`]: the command line, which starts the app or controls the running one.
//! - [`instance`]: one instance per user, controlled over a Unix domain socket (a
//!   named pipe on Windows).
//! - [`app`]: start-up, the state the windows share, the events from other threads.
//! - [`dispatch`]: the one dispatcher that every input ends in, and where each core
//!   command goes.
//! - [`player`]: the seam to the player, and a stand-in until one is wired in;
//!   [`covers`]: its sibling for the covers of the grid.
//! - [`keyseq`]: key sequences with counts and a leader, read with the core keymap.
//! - [`main_window`] and [`popup`]: the two windows; the main window's methods are
//!   how the player shows its state. `palette`: the `:` command palette both show.
//! - [`backend`]: the real player behind those seams, the core player with the
//!   library's covers; [`demo`]: a made-up library behind the same seams
//!   (`honeyamp --demo`).
//! - `hotkey` and `tray`: the global hotkey and the menu bar or tray icon; `nap`:
//!   keeping macOS from throttling the app while it plays.
//! - `platform`: the rest of the system's interface: the media keys and Now Playing
//!   (MPRIS on Linux), the menu bar panel, the application menu and the standard
//!   shortcuts of macOS, frameless floating windows.

#![warn(missing_docs)]

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
compile_error!("honeyamp runs on macOS, Linux and Windows only for now");

pub mod app;
pub mod backend;
mod build_info;
pub mod cli;
pub mod covers;
pub mod demo;
pub mod dispatch;
mod file_share;
mod hotkey;
pub mod instance;
pub mod keyseq;
mod log;
pub mod main_window;
mod nap;
mod palette;
mod platform;
pub mod player;
pub mod popup;
mod profile;
mod tray;

use std::ffi::OsString;
use std::process::ExitCode;

use clap::Parser;

use crate::cli::{Cli, Invocation};
use crate::instance::{Endpoint, Reply, Request, SendError};

/// Runs `honeyamp` with the given arguments (the first is the program name) and
/// returns its exit status: 0 on success, 1 when the running player could not do
/// what was asked, 2 for invalid arguments.
pub fn run(args: impl IntoIterator<Item = OsString>) -> ExitCode {
    #[cfg(windows)]
    platform::windows::attach_console();
    let invocation = match Cli::try_parse_from(args) {
        Ok(cli) => cli.invocation(),
        Err(error) => {
            // `--help` and `--version` are "errors" that go to standard output.
            let _ = error.print();
            return if error.use_stderr() { ExitCode::from(2) } else { ExitCode::SUCCESS };
        }
    };
    match invocation {
        Ok(Invocation::Start { options, demo, null_audio }) => app::start(options, move |config, cx| {
            if demo {
                return demo::backend();
            }
            backend::start(config, backend::BackendOptions { null_audio }, cx).unwrap_or_else(|error| {
                eprintln!("honeyamp: the player cannot start, so nothing will play: {error}");
                app::Backend::none()
            })
        }),
        Ok(Invocation::Send(request)) => send(&request),
        Ok(Invocation::Print(text)) => {
            print!("{text}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("honeyamp: {error}");
            ExitCode::from(2)
        }
    }
}

/// Sends a request to the running player and prints its reply.
fn send(request: &Request) -> ExitCode {
    let endpoint = match Endpoint::locate() {
        Ok(endpoint) => endpoint,
        Err(error) => {
            eprintln!("honeyamp: {error}");
            return ExitCode::FAILURE;
        }
    };
    match endpoint.send(request) {
        Ok(Reply::Ok(message)) => {
            if let Some(message) = message {
                println!("{message}");
            }
            ExitCode::SUCCESS
        }
        Ok(Reply::Error(message)) => {
            eprintln!("honeyamp: {message}");
            ExitCode::FAILURE
        }
        // Nothing to quit is as good as quitting.
        Err(SendError::NotRunning) if *request == Request::Quit => {
            eprintln!("honeyamp is not running");
            ExitCode::SUCCESS
        }
        Err(SendError::NotRunning) => {
            eprintln!("honeyamp is not running; start it with `honeyamp`");
            ExitCode::FAILURE
        }
        Err(error) => {
            eprintln!("honeyamp: {error}");
            ExitCode::FAILURE
        }
    }
}
