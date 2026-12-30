//! The app's part of the operating system's interface beyond its own windows.
//!
//! - [`media`]: what plays, for the media keys, the system's Now Playing widget
//!   (macOS) or MPRIS (Linux), and the menu bar panel; [`remote`]: the same in plain
//!   data, as the platform code sees it.
//! - [`panel`]: the panel under the menu bar or tray icon.
//! - [`menu`]: the application menu of macOS and its standard shortcuts;
//!   [`window_actions`]: what they do with the windows and the app.
//! - `macos`: AppKit and the MediaPlayer framework; `mpris`: the session bus on
//!   Linux; `windows`: the console, the registry, the power status and the window frames of Windows.
//! - [`window_state`]: where the main window was, across closes and restarts.
//! - [`login`]: starting at login, without the window.
//! - [`power`]: mains power or the battery, and the frame rates that follow.
//! - [`make_frameless`]: floating windows without the system's frame and shadow.

#[cfg(target_os = "linux")]
pub(crate) mod linux_file_clipboard;
pub(crate) mod login;
#[cfg(target_os = "macos")]
pub(crate) mod macos;
pub(crate) mod media;
pub(crate) mod menu;
#[cfg(target_os = "linux")]
mod mpris;
pub(crate) mod panel;
pub(crate) mod panel_swipe;
pub(crate) mod power;
pub(crate) mod remote;
#[cfg(target_os = "linux")]
pub(crate) mod scope;
#[cfg(target_os = "linux")]
mod wayland;
pub(crate) mod window_actions;
pub(crate) mod window_state;
#[cfg(windows)]
pub(crate) mod windows;

#[cfg(target_os = "macos")]
use std::time::Duration;

#[cfg(target_os = "macos")]
use gpui::AsyncApp;
use gpui::{ActivationPolicy, App, Window};

/// Gives a floating window the keyboard, using the desktop's activation token when available.
pub(crate) fn activate_window(window: &Window, activation_token: Option<&str>) {
    #[cfg(target_os = "linux")]
    if let Some(token) = activation_token.filter(|token| !token.is_empty())
        && wayland::activate(window, token).is_some()
    {
        return;
    }
    let _ = activation_token;
    window.activate_window();
}

/// How often the app looks whether it has stopped being the active application after
/// hiding itself, and how long it waits for that at most (macOS).
#[cfg(target_os = "macos")]
const INACTIVE_POLL: Duration = Duration::from_millis(16);
#[cfg(target_os = "macos")]
const INACTIVE_WAIT: Duration = Duration::from_secs(1);

/// Takes the app out of the Dock and the app switcher (macOS) after the main window
/// closed, unless `still_closed` says it opened again meanwhile.
///
/// An active app that turns into an accessory app takes its menus out of the menu bar
/// on the spot, and macOS then gives the menu bar to some other application abruptly:
/// the menu bar twitched on ⌘W, at once or, with the switch put off, a moment after
/// the window went. So the app first steps back the usual way: it hides, as ⌘H does,
/// and AppKit hands the menu bar to the next application with its normal change. Only
/// once the app is no longer active does it leave the Dock, which then touches neither
/// the menu bar nor the screen; it takes back the hiding (without becoming active), so
/// that the search popup and the menu bar panel open as usual. An app that was not
/// active (the window closed from the command line) leaves the Dock at once.
pub(crate) fn leave_dock_after_close(cx: &mut App, still_closed: fn(&App) -> bool) {
    #[cfg(target_os = "macos")]
    {
        if !macos::application::is_active() {
            cx.set_activation_policy(ActivationPolicy::Accessory);
            return;
        }
        cx.spawn(async move |cx: &mut AsyncApp| {
            // After the event that closed the window: AppKit orders it out at its end.
            cx.update(|_| macos::application::hide());
            let mut waited = Duration::ZERO;
            while macos::application::is_active() && waited < INACTIVE_WAIT {
                cx.background_executor().timer(INACTIVE_POLL).await;
                waited += INACTIVE_POLL;
            }
            cx.update(|cx| {
                if still_closed(cx) {
                    cx.set_activation_policy(ActivationPolicy::Accessory);
                }
                macos::application::unhide_without_activation();
            });
        })
        .detach();
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = still_closed;
        cx.set_activation_policy(ActivationPolicy::Accessory);
    }
}

/// How long a floating window stays hidden on Windows while its frame goes: two frames
/// at 60 Hz, for it to draw itself at its new size.
#[cfg(windows)]
const REVEAL_AFTER: std::time::Duration = std::time::Duration::from_millis(34);

/// Takes the system's frame and shadow away from a floating window that draws its
/// own rounded panel and shadow on a transparent ground (macOS, Windows). On Linux
/// such a window has neither already.
pub(crate) fn make_frameless(window: &Window, cx: &App) {
    #[cfg(target_os = "macos")]
    {
        let _ = cx;
        macos::chrome::make_frameless(window);
    }
    #[cfg(windows)]
    if let Some(hwnd) = windows::chrome::hwnd(window) {
        // Hidden at once, so that the frame it opened with is never seen; the frame
        // goes in a task of its own, not while the app is busy with the window that is
        // opening (the window hears of its new size at once and GPUI updates the app
        // for it); shown again once it has drawn a frame at its new size.
        let resizable = window.is_resizable();
        windows::chrome::conceal(hwnd);
        let timer = cx.background_executor().timer(REVEAL_AFTER);
        cx.foreground_executor()
            .spawn(async move {
                windows::chrome::make_frameless(hwnd, resizable);
                timer.await;
                windows::chrome::reveal(hwnd);
            })
            .detach();
    }
    #[cfg(target_os = "linux")]
    let _ = (window, cx);
}

/// Leaves a window's appearing and disappearing to what it draws: no fade or zoom of
/// the system's own on top of the window's animation (macOS).
pub(crate) fn animate_itself(window: &Window) {
    #[cfg(target_os = "macos")]
    macos::chrome::animate_itself(window);
    #[cfg(not(target_os = "macos"))]
    let _ = window;
}
