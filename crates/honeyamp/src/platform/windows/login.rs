//! Starting at login on Windows: the value `honeyamp` under
//! `HKEY_CURRENT_USER\Software\Microsoft\Windows\CurrentVersion\Run`, the command that
//! starts this binary with `--background`.
//!
//! Task Manager (Startup apps) and Settings (Apps, Startup) switch such an entry off
//! without removing it, by a mark under `Explorer\StartupApproved\Run`: the entry is
//! then [`LoginState::Blocked`]. Turning it on from honeyamp takes the mark away again.

use std::path::{Path, PathBuf};

use honeyamp_i18n::tr;

use super::registry;
use crate::platform::login::{BACKGROUND_FLAG, LoginState};

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
const NAME: &str = "honeyamp";

/// Whether honeyamp starts at login now.
pub(crate) fn state() -> LoginState {
    if registry::read_string(RUN, NAME).is_none() {
        return LoginState::Off;
    }
    // The first byte of the mark is even while the entry is allowed, odd once switched off.
    match registry::read_binary(APPROVED, NAME) {
        Some(mark) if mark.first().is_some_and(|byte| byte & 1 == 1) => LoginState::Blocked,
        _ => LoginState::On,
    }
}

/// Makes honeyamp start at login, or stop doing so. Returns the state afterwards.
pub(crate) fn set(on: bool) -> Result<LoginState, String> {
    if on {
        let program =
            std::env::current_exe().map_err(|error| format!("{}: {error}", tr("platform-program-unknown")))?;
        write(&program)?;
    } else {
        registry::delete(RUN, NAME).map_err(|error| format!("{}: {error}", tr("platform-login-remove-failed")))?;
    }
    // Switched on or off here, the system's own switch has no say any more.
    let _ = registry::delete(APPROVED, NAME);
    Ok(state())
}

/// Points the login entry at this binary when the one it names is gone (the app moved).
pub(crate) fn refresh() {
    let Some(command) = registry::read_string(RUN, NAME) else { return };
    let Ok(program) = std::env::current_exe() else { return };
    if !program_of(&command).is_some_and(|named| named.exists())
        && let Err(error) = write(&program)
    {
        crate::log::warn(format_args!("the login item was not brought up to date: {error}"));
    }
}

fn write(program: &Path) -> Result<(), String> {
    registry::write_string(RUN, NAME, &command_line(program))
        .map_err(|error| format!("{}: {error}", tr("platform-login-write-failed")))
}

/// The command of the login entry. A Windows path holds no `"`, so quoting is enough.
fn command_line(program: &Path) -> String {
    format!("\"{}\" {BACKGROUND_FLAG}", program.display())
}

/// The program a login entry's command starts.
fn program_of(command: &str) -> Option<PathBuf> {
    let command = command.trim_start();
    let program = match command.strip_prefix('"') {
        Some(quoted) => quoted.split('"').next()?,
        None => command.split_whitespace().next()?,
    };
    (!program.is_empty()).then(|| PathBuf::from(program))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_program_is_read_back_from_the_command() {
        let program = Path::new(r"C:\Users\me\scoop\apps\honeyamp\current\honey amp.exe");
        let command = command_line(program);
        assert_eq!(command, r#""C:\Users\me\scoop\apps\honeyamp\current\honey amp.exe" --background"#);
        assert_eq!(program_of(&command).as_deref(), Some(program));
        assert_eq!(program_of(r"C:\honeyamp.exe --background").as_deref(), Some(Path::new(r"C:\honeyamp.exe")));
        assert_eq!(program_of("  "), None);
    }
}
