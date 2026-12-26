//! Starting honeyamp at login, in the menu bar or tray without its window
//! (`honeyamp --background`), as `launch-at-login` asks.
//!
//! - Linux uses an XDG autostart entry, `~/.config/autostart/io.github.archhaze24.honeyamp.desktop`.
//!   In Flatpak the Background portal manages the entry. The player remembers the
//!   last answer because checking again would ask the user for permission.
//! - macOS: a per-user launch agent, `~/Library/LaunchAgents/io.github.archhaze24.honeyamp.plist`,
//!   which launchd runs once at login. Not `SMAppService.mainApp`: that item takes no
//!   arguments, so a login start could only be told apart from the user opening the
//!   app by the launch Apple event's "launched as login item" flag, which is not
//!   documented to hold for it; and `SMAppService.agent` needs the agent's plist inside
//!   the signed bundle. A launch agent written here passes `--background` plainly and
//!   works for an ad-hoc signed app. macOS 13 and later list it under Login Items, "Allow
//!   in the Background", where it can be switched off: the system then says the agent
//!   needs approval ([`LoginState::Blocked`]), which is shown instead of "on".
//!
//! - Windows: a value in the registry's `Run` key ([`super::windows::login`]); the files
//!   below are not used there.
//!
//! The file names the binary by its path; when that binary is gone (the app moved),
//! [`refresh`] at start writes the current path.

#![cfg_attr(windows, allow(dead_code, reason = "Windows keeps the login entry in the registry"))]

use std::path::{Path, PathBuf};

use honeyamp_i18n::tr;

use crate::app::APP_ID;

#[cfg(target_os = "linux")]
pub(crate) mod portal;

/// Whether honeyamp starts at login.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LoginState {
    /// It does.
    On,
    /// It does not.
    Off,
    /// It is set to, but the system has it switched off (macOS: Login Items in System
    /// Settings; Windows: Startup apps in Task Manager).
    #[cfg_attr(target_os = "linux", allow(dead_code, reason = "Linux cannot switch a login item off"))]
    Blocked,
}

impl LoginState {
    /// Whether it is set to start at login, allowed or not: what a check mark shows.
    pub(crate) fn is_set(self) -> bool {
        self != LoginState::Off
    }

    /// The state in a word or two, for the command palette and messages.
    pub(crate) fn text(self) -> &'static str {
        match self {
            LoginState::On => tr("platform-login-on"),
            LoginState::Off => tr("platform-login-off"),
            LoginState::Blocked => tr("platform-login-blocked"),
        }
    }
}

/// The argument that starts honeyamp without its window.
pub(crate) const BACKGROUND_FLAG: &str = "--background";

/// Whether honeyamp starts at login now.
pub(crate) fn state() -> LoginState {
    #[cfg(target_os = "linux")]
    if portal::active() {
        return portal::state();
    }
    #[cfg(windows)]
    {
        super::windows::login::state()
    }
    #[cfg(not(windows))]
    {
        let Some(path) = entry_path() else { return LoginState::Off };
        match std::fs::read_to_string(&path) {
            Ok(text) if enabled(&text) => system_state(&path),
            _ => LoginState::Off,
        }
    }
}

/// Changes a native login entry. Flatpak uses an asynchronous portal request.
pub(crate) fn set_native(on: bool) -> Result<LoginState, String> {
    #[cfg(windows)]
    {
        super::windows::login::set(on)
    }
    #[cfg(not(windows))]
    {
        set_entry(on)
    }
}

fn set_entry(on: bool) -> Result<LoginState, String> {
    let path = entry_path().ok_or(tr("platform-home-unknown"))?;
    if on {
        let program =
            std::env::current_exe().map_err(|error| format!("{}: {error}", tr("platform-program-unknown")))?;
        write_entry(&path, &program)?;
    } else {
        match std::fs::remove_file(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(honeyamp_i18n::format(
                    "platform-remove-failed",
                    &[("path", path.display().to_string().into()), ("error", error.to_string().into())],
                ));
            }
        }
    }
    Ok(state())
}

/// Points the login entry at this binary when the one it names is gone: an app moved
/// since would otherwise not start. An entry whose binary is still there is left alone,
/// so that running another build (from a terminal, say) does not take it over. Errors
/// are only logged.
pub(crate) fn refresh() {
    #[cfg(target_os = "linux")]
    if portal::active() {
        return;
    }
    #[cfg(windows)]
    super::windows::login::refresh();
    #[cfg(not(windows))]
    refresh_entry();
}

fn refresh_entry() {
    let (Some(path), Ok(program)) = (entry_path(), std::env::current_exe()) else { return };
    let Ok(text) = std::fs::read_to_string(&path) else { return };
    let named = entry_program(&text);
    if enabled(&text)
        && !named.is_some_and(|named| named.exists())
        && let Err(error) = write_entry(&path, &program)
    {
        crate::log::warn(format_args!("the login item was not brought up to date: {error}"));
    }
}

/// The binary a login entry starts, as written in it.
fn entry_program(text: &str) -> Option<PathBuf> {
    if cfg!(target_os = "macos") {
        let (_, arguments) = text.split_once("<key>ProgramArguments</key>")?;
        let (_, rest) = arguments.split_once("<string>")?;
        let (program, _) = rest.split_once("</string>")?;
        return Some(PathBuf::from(program.replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&")));
    }
    let exec = text.lines().find_map(|line| line.trim().strip_prefix("Exec="))?;
    let program = match exec.strip_prefix('"') {
        Some(quoted) => {
            let mut program = String::new();
            let mut chars = quoted.chars();
            while let Some(c) = chars.next() {
                match c {
                    '\\' => program.extend(chars.next()),
                    '"' => break,
                    c => program.push(c),
                }
            }
            program
        }
        None => exec.split_whitespace().next()?.to_string(),
    };
    Some(PathBuf::from(program.replace("%%", "%")))
}

/// What a login start says: whether it is set and allowed.
pub(crate) fn describe(state: LoginState) -> String {
    match state {
        LoginState::On if cfg!(windows) => tr("platform-login-windows"),
        LoginState::On if cfg!(target_os = "linux") => tr("platform-login-linux"),
        LoginState::On => tr("platform-login-macos"),
        LoginState::Off => tr("platform-login-disabled"),
        LoginState::Blocked if cfg!(windows) => tr("platform-login-blocked-windows"),
        LoginState::Blocked => tr("platform-login-blocked-macos"),
    }
    .into()
}

fn write_entry(path: &Path, program: &Path) -> Result<(), String> {
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder).map_err(|error| {
            honeyamp_i18n::format(
                "platform-create-failed",
                &[("path", folder.display().to_string().into()), ("error", error.to_string().into())],
            )
        })?;
    }
    std::fs::write(path, entry_text(program)).map_err(|error| {
        honeyamp_i18n::format(
            "platform-write-failed",
            &[("path", path.display().to_string().into()), ("error", error.to_string().into())],
        )
    })
}

/// Where the login entry is.
fn entry_path() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from).filter(|home| home.is_absolute());
    if cfg!(target_os = "macos") {
        return Some(home?.join("Library/LaunchAgents").join(format!("{APP_ID}.plist")));
    }
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| home.map(|home| home.join(".config")))?;
    Some(config.join("autostart").join(format!("{APP_ID}.desktop")))
}

/// The login entry that starts `program` without its window.
fn entry_text(program: &Path) -> String {
    if cfg!(target_os = "macos") { launch_agent(program) } else { desktop_entry(program) }
}

/// Whether the entry is not switched off within the file itself: a desktop entry can be
/// `Hidden` or disabled for GNOME by the desktop's own settings.
fn enabled(text: &str) -> bool {
    let off = |key: &str| text.lines().any(|line| line.trim().eq_ignore_ascii_case(key));
    !off("Hidden=true") && !off("X-GNOME-Autostart-enabled=false")
}

/// An XDG autostart entry.
fn desktop_entry(program: &Path) -> String {
    format!(
        "[Desktop Entry]\nType=Application\nName=honeyamp\nComment=Start honeyamp in the tray, without its \
         window\nExec={} {BACKGROUND_FLAG}\nIcon={APP_ID}\nTerminal=false\nX-GNOME-Autostart-enabled=true\n",
        exec_argument(&program.to_string_lossy())
    )
}

/// A path as an argument of a desktop entry's `Exec`: quoted when it holds a character
/// the specification reserves, with `"`, `` ` ``, `$` and `\` escaped inside the quotes;
/// a `%` is doubled either way, as field codes start with it.
fn exec_argument(path: &str) -> String {
    let path = path.replace('%', "%%");
    let reserved = |c: char| c.is_whitespace() || "\"'\\><~|&;$*?#()`".contains(c);
    if !path.contains(reserved) {
        return path;
    }
    let mut quoted = String::from("\"");
    for c in path.chars() {
        if matches!(c, '"' | '`' | '$' | '\\') {
            quoted.push('\\');
        }
        quoted.push(c);
    }
    quoted.push('"');
    quoted
}

/// A launch agent that launchd runs once at login, in the graphical session.
fn launch_agent(program: &Path) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>Label</key>
	<string>{APP_ID}</string>
	<key>ProgramArguments</key>
	<array>
		<string>{}</string>
		<string>{BACKGROUND_FLAG}</string>
	</array>
	<key>RunAtLoad</key>
	<true/>
	<key>LimitLoadToSessionType</key>
	<string>Aqua</string>
	<key>ProcessType</key>
	<string>Interactive</string>
</dict>
</plist>
"#,
        xml_text(&program.to_string_lossy())
    )
}

/// Text with the characters XML reserves written as entities.
fn xml_text(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// What the system makes of the entry at `path`.
#[cfg(target_os = "macos")]
fn system_state(path: &Path) -> LoginState {
    match super::macos::login_items::legacy_status(path) {
        Some(super::macos::login_items::Status::RequiresApproval) => LoginState::Blocked,
        _ => LoginState::On,
    }
}

#[cfg(not(target_os = "macos"))]
fn system_state(_: &Path) -> LoginState {
    LoginState::On
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_desktop_entry_starts_the_binary_in_the_background() {
        let entry = desktop_entry(Path::new("/usr/bin/honeyamp"));
        assert!(entry.starts_with("[Desktop Entry]\n"));
        assert!(entry.contains("\nExec=/usr/bin/honeyamp --background\n"), "{entry}");
        assert!(entry.contains("\nType=Application\n"));
        assert!(enabled(&entry));
        assert!(!enabled(&entry.replace("X-GNOME-Autostart-enabled=true", "X-GNOME-Autostart-enabled=false")));
        assert!(!enabled(&format!("{entry}Hidden=true\n")));
    }

    #[test]
    fn the_program_is_read_back_from_the_entry() {
        for program in ["/usr/bin/honeyamp", "/home/me/My Apps/honey$amp", "/tmp/100%/honeyamp"] {
            let text = entry_text(Path::new(program));
            assert_eq!(entry_program(&text), Some(PathBuf::from(program)), "{text}");
        }
    }

    #[test]
    fn exec_paths_are_quoted_as_the_specification_says() {
        assert_eq!(exec_argument("/opt/honeyamp/honeyamp"), "/opt/honeyamp/honeyamp");
        assert_eq!(exec_argument("/home/me/My Apps/honeyamp"), "\"/home/me/My Apps/honeyamp\"");
        assert_eq!(exec_argument("/tmp/a$b"), "\"/tmp/a\\$b\"");
        assert_eq!(exec_argument("/tmp/100%"), "/tmp/100%%");
    }

    #[test]
    fn the_launch_agent_runs_once_at_login_with_the_flag() {
        let agent = launch_agent(Path::new("/Applications/honey & amp.app/Contents/MacOS/honeyamp"));
        assert!(agent.contains("<string>/Applications/honey &amp; amp.app/Contents/MacOS/honeyamp</string>"));
        assert!(agent.contains("<string>--background</string>"));
        assert!(agent.contains("<key>RunAtLoad</key>\n\t<true/>"));
        assert!(agent.contains(&format!("<string>{APP_ID}</string>")));
        assert!(!agent.contains("KeepAlive"), "quitting must not start it again");
    }
}
