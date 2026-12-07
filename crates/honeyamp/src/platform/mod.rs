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
//! - [`power`]: mains power or the battery, and the frame rates that follow.
//! - [`make_frameless`]: floating windows without the system's frame and shadow.

pub(crate) mod login;
#[cfg(target_os = "macos")]
pub(crate) mod macos;
pub(crate) mod media;
pub(crate) mod menu;
#[cfg(target_os = "linux")]
mod mpris;
pub(crate) mod panel;
pub(crate) mod power;
pub(crate) mod remote;
pub(crate) mod window_actions;
pub(crate) mod window_state;

use std::time::Duration;

use gpui::{ActivationPolicy, App, AsyncApp, Window};

/// How long after the main window closed the app leaves the Dock: longer than AppKit
/// takes to order the window out and hand the menu bar to the next application.
const LEAVE_DOCK_AFTER: Duration = Duration::from_millis(350);

/// Takes the app out of the Dock and the app switcher (macOS) after the main window
/// closed, once the window is off the screen, unless `still_closed` says it opened
/// again meanwhile.
///
/// Done at once, while AppKit still had the window on screen (it closes a window at
/// the end of the event that asked for it), the switch to an accessory app took the
/// menu bar away under a zoomed window and gave it back as the window went: the menu
/// bar twitched on ⌘W.
pub(crate) fn leave_dock_after_close(cx: &mut App, still_closed: fn(&App) -> bool) {
    cx.spawn(async move |cx: &mut AsyncApp| {
        cx.background_executor().timer(LEAVE_DOCK_AFTER).await;
        cx.update(|cx| {
            if still_closed(cx) {
                cx.set_activation_policy(ActivationPolicy::Accessory);
            }
        });
    })
    .detach();
}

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
