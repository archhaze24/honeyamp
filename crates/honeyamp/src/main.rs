//! The `honeyamp` command. Run `honeyamp --help` for what it does.

// A Windows GUI program: no console window opens with the player. Started from a
// terminal, it writes to the terminal's console (see `platform::windows`).
#![cfg_attr(windows, windows_subsystem = "windows")]

use std::process::ExitCode;

fn main() -> ExitCode {
    honeyamp::run(std::env::args_os())
}
