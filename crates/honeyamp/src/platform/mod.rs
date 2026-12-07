//! The app's part of the operating system's interface beyond its own windows.
//!
//! - [`media`]: what plays, for the media keys, the system's Now Playing widget
//!   (macOS) or MPRIS (Linux), and the menu bar panel; [`remote`]: the same in plain
//!   data, as the platform code sees it.
//! - [`panel`]: the panel under the menu bar or tray icon.
//! - [`menu`]: the application menu of macOS and its standard shortcuts;
//!   [`window_actions`]: what they do with the windows and the app.
//! - `macos`: AppKit and the MediaPlayer framework; `mpris`: the session bus on
//!   Linux.
//! - [`window_state`]: where the main window was, across closes and restarts.
//! - [`login`]: starting at login, without the window.
//! - [`make_frameless`]: floating windows without the system's frame and shadow.

pub(crate) mod login;
#[cfg(target_os = "macos")]
pub(crate) mod macos;
pub(crate) mod media;
pub(crate) mod menu;
#[cfg(target_os = "linux")]
mod mpris;
pub(crate) mod panel;
pub(crate) mod remote;
pub(crate) mod window_actions;
pub(crate) mod window_state;

use gpui::Window;

/// Takes the system's frame and shadow away from a floating window that draws its
/// own rounded panel and shadow on a transparent ground (macOS). Elsewhere such a
/// window has neither already.
pub(crate) fn make_frameless(window: &Window) {
    #[cfg(target_os = "macos")]
    macos::chrome::make_frameless(window);
    #[cfg(not(target_os = "macos"))]
    let _ = window;
}

/// Leaves a window's appearing and disappearing to what it draws: no fade or zoom of
/// the system's own on top of the window's animation (macOS).
pub(crate) fn animate_itself(window: &Window) {
    #[cfg(target_os = "macos")]
    macos::chrome::animate_itself(window);
    #[cfg(not(target_os = "macos"))]
    let _ = window;
}
