//! The `honeyamp` command. Run `honeyamp --help` for what it does.

use std::process::ExitCode;

fn main() -> ExitCode {
    honeyamp::run(std::env::args_os())
}
