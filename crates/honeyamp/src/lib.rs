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

mod api;
pub mod app;
pub mod backend;
mod build_info;
pub mod cli;
mod controller;
pub mod covers;
mod crash;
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
mod panels;
mod platform;
pub mod player;
pub mod popup;
mod preferences;
mod profile;
mod sound;
mod tray;
mod updates;
mod volume_buttons;

use std::ffi::OsString;
use std::process::ExitCode;

use clap::Parser;
use serde_json::Value;

use crate::cli::{Cli, Invocation};
use crate::instance::{Endpoint, Reply, Request, SendError};

/// Runs `honeyamp` with the given arguments (the first is the program name) and
/// returns its exit status: 0 on success, 1 when the running player could not do
/// what was asked, 2 for invalid arguments.
pub fn run(args: impl IntoIterator<Item = OsString>) -> ExitCode {
    #[cfg(windows)]
    platform::windows::attach_console();
    let args: Vec<_> = args.into_iter().collect();
    let invocation = match Cli::try_parse_from(&args) {
        Ok(cli) => cli.invocation(),
        Err(error)
            if error.use_stderr()
                && args
                    .iter()
                    .skip(1)
                    .find(|arg| !arg.to_string_lossy().starts_with('-'))
                    .is_some_and(|arg| arg == "api") =>
        {
            println!("{}", cli::api_error(&Value::Null, "invalid_request", "Expected api METHOD [PARAMS] or api -."));
            return ExitCode::from(2);
        }
        Err(error) => {
            // `--help` and `--version` are "errors" that go to standard output.
            let _ = error.print();
            return if error.use_stderr() { ExitCode::from(2) } else { ExitCode::SUCCESS };
        }
    };
    match invocation {
        Ok(Invocation::Start { options, demo, null_audio }) => app::start(options, demo, move |config, cx| {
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
        Err(cli::CliError::Api(error)) => {
            println!("{error}");
            ExitCode::from(2)
        }
        Err(error) => {
            eprintln!("honeyamp: {error}");
            ExitCode::from(2)
        }
    }
}

/// Sends a request to the running player and prints its reply.
fn send(request: &Request) -> ExitCode {
    if let Request::Api(text) = request {
        let body = serde_json::from_str::<Value>(text).unwrap_or_default();
        let id = &body["id"];
        let response = match Endpoint::locate() {
            Ok(endpoint) => api_response(id, endpoint.send(request)),
            Err(error) => cli::api_error(id, "transport_error", error),
        };
        println!("{response}");
        return if response.get("error").is_some() { ExitCode::FAILURE } else { ExitCode::SUCCESS };
    }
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

fn api_response(id: &Value, reply: Result<Reply, SendError>) -> Value {
    let message = match reply {
        Ok(Reply::Ok(Some(text))) => text,
        Ok(Reply::Ok(None)) => String::new(),
        Ok(Reply::Error(error)) => return cli::api_error(id, "transport_error", error),
        Err(SendError::NotRunning) => return cli::api_error(id, "not_running", SendError::NotRunning),
        Err(error) => return cli::api_error(id, "transport_error", error),
    };
    if let Ok(body) = serde_json::from_str::<Value>(&message)
        && body["api"] == 1
        && (body.get("id") == Some(id)
            || (body.get("id") == Some(&Value::Null) && body["error"]["code"] == "invalid_request"))
        && matches!((body.get("result"), body.get("error")), (Some(_), None) | (None, Some(_)))
        && body.get("error").is_none_or(|error| error["code"].is_string() && error["message"].is_string())
    {
        return body;
    }
    cli::api_error(id, "invalid_reply", "The player returned an invalid API response.")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn api_preserves_results_and_structured_errors() {
        let id = json!("caller");
        let result = json!({"api":1, "id":id, "result":null});
        let error = cli::api_error(&id, "invalid_params", "Unknown field.");
        for expected in [result, error] {
            assert_eq!(api_response(&id, Ok(Reply::Ok(Some(expected.to_string())))), expected);
        }
        let offline = api_response(&id, Err(SendError::NotRunning));
        assert_eq!(offline["error"]["code"], "not_running");
        assert_eq!(offline["id"], id);
        let legacy = api_response(&id, Ok(Reply::Error("unknown request".into())));
        assert_eq!(legacy["error"]["code"], "transport_error");
        for reply in [
            None,
            Some("ok".into()),
            Some(json!({"api":1,"id":2,"result":true}).to_string()),
            Some(json!({"api":1,"id":id,"result":[],"error":{}}).to_string()),
        ] {
            assert_eq!(api_response(&id, Ok(Reply::Ok(reply)))["error"]["code"], "invalid_reply");
        }
    }
}
