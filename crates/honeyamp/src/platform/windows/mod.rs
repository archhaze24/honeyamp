//! The Win32 calls of the app: the console of a start from a terminal, the login entry
//! in the registry ([`login`]), where the power comes from, and frameless floating
//! windows and the place of the tray icon ([`chrome`]), and the media overlay
//! ([`smtc`]).

pub(crate) mod chrome;
pub(crate) mod file_clipboard;
pub(crate) mod login;
mod registry;
pub(crate) mod smtc;

use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
use windows_sys::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_OUTPUT_HANDLE};
use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};

/// Writes the output of `honeyamp cmd`, `--help` and the log to the console of the
/// terminal honeyamp was started from.
///
/// honeyamp is a GUI program on Windows, so that no console window opens with the
/// player; such a program gets no console of its own. Started from a terminal, it takes
/// the terminal's; started from Explorer or at login there is none, and the output goes
/// nowhere, as before. Output redirected to a file or a pipe is left as it is.
pub(crate) fn attach_console() {
    // SAFETY: plain calls without pointers. Rust's standard streams look up the
    // standard handles at every write, so they find the console once it is attached.
    unsafe {
        let output = GetStdHandle(STD_OUTPUT_HANDLE);
        if output.is_null() || output == INVALID_HANDLE_VALUE {
            // Fails without a parent console, which is fine.
            let _ = AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }
}

/// Whether the taskbar, and with it the notification area, is light: the "Windows
/// mode" of the colour settings, apart from the apps' mode. Dark when unknown, as by
/// default.
pub(crate) fn taskbar_is_light() -> bool {
    registry::read_number(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize", "SystemUsesLightTheme")
        .is_some_and(|light| light != 0)
}

/// Where the power comes from, as Windows says: `Some(true)` on mains power,
/// `Some(false)` on the battery, `None` when it does not know.
pub(crate) fn on_mains_power() -> Option<bool> {
    let mut status = SYSTEM_POWER_STATUS {
        ACLineStatus: 0,
        BatteryFlag: 0,
        BatteryLifePercent: 0,
        SystemStatusFlag: 0,
        BatteryLifeTime: 0,
        BatteryFullLifeTime: 0,
    };
    // SAFETY: fills the struct it is given.
    if unsafe { GetSystemPowerStatus(&mut status) } == 0 {
        return None;
    }
    match status.ACLineStatus {
        0 => Some(false),
        1 => Some(true),
        _ => None,
    }
}
