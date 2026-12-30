//! What the standard shortcuts and the application menu do with the windows and the
//! app: close, minimize, zoom, full screen, hide, and opening the config file.
//!
//! Each returns an [`Outcome`], so that the dispatcher can run them for commands of
//! the keymap as well. Hiding and showing applications only does something on macOS.

use std::path::Path;

use gpui::{AnyWindowHandle, App};
use honeyamp_core::config::ensure_config_file;

#[cfg(target_os = "macos")]
use super::macos::fullscreen::{self, ExitAction};
use crate::app;
use crate::dispatch::{DispatchError, Outcome};
use crate::log;

/// The macOS Window menu and Command+W always leave the app running.
fn quits_on_close(enabled: bool, mac: bool, button: bool) -> bool {
    enabled && (!mac || button)
}

/// Let the normal quit path save the session after this window update returns.
pub(super) fn quit_instead_of_close(button: bool, cx: &mut App) -> bool {
    if !quits_on_close(app::state(cx).config.appearance.quit_on_close, cfg!(target_os = "macos"), button) {
        return false;
    }
    cx.defer(app::quit);
    true
}

/// The close preference only applies to the main window.
pub(crate) fn close_window(button: bool, cx: &mut App) -> Outcome {
    if crate::sound::handle(cx).is_some_and(|window| is_active(window, cx)) && crate::sound::close(cx) {
        return Ok(None);
    }
    let floating = [app::popup_window(cx), app::panel_window(cx)];
    for window in floating.into_iter().flatten() {
        if is_active(window, cx) && window.update(cx, |_, window, _| window.remove_window()).is_ok() {
            return Ok(None);
        }
    }
    with_main_window(cx, |window, cx| {
        if quit_instead_of_close(button, cx) {
            return;
        }
        #[cfg(target_os = "macos")]
        if fullscreen::after_borderless_exit(window, cx, ExitAction::Close) {
            return;
        }
        super::window_state::remember(window, cx);
        window.remove_window();
    })
}

/// Sends the main window to the Dock.
pub(crate) fn minimize_window(cx: &mut App) -> Outcome {
    with_main_window(cx, |window, _cx| {
        #[cfg(target_os = "macos")]
        if fullscreen::after_borderless_exit(window, _cx, ExitAction::Minimize) {
            return;
        }
        window.minimize_window();
    })
}

/// Zooms the main window to fill the screen, or back.
pub(crate) fn zoom_window(cx: &mut App) -> Outcome {
    with_main_window(cx, |window, _| window.zoom_window())
}

/// Puts the main window in full screen, or takes it out.
pub(crate) fn toggle_full_screen(cx: &mut App) -> Outcome {
    #[cfg(target_os = "macos")]
    {
        with_main_window(cx, |window, cx| {
            if window.is_fullscreen() {
                window.toggle_fullscreen();
            } else {
                enter_full_screen(window, cx);
            }
        })
    }
    #[cfg(not(target_os = "macos"))]
    with_main_window(cx, |window, _| window.toggle_fullscreen())
}

/// Enters the configured mode on the display where the window actually opened.
#[cfg(target_os = "macos")]
pub(crate) fn enter_full_screen(window: &gpui::Window, cx: &App) {
    if fullscreen::uses_borderless(window, cx) {
        fullscreen::toggle_borderless(window, cx);
    } else {
        window.toggle_fullscreen();
    }
}

#[test]
fn closing_only_quits_when_requested_and_command_w_stays_in_the_background() {
    for mac in [false, true] {
        for button in [false, true] {
            assert!(!quits_on_close(false, mac, button));
        }
        assert!(quits_on_close(true, mac, true));
    }
    assert!(quits_on_close(true, false, false));
    assert!(!quits_on_close(true, true, false));
}

#[cfg(target_os = "macos")]
pub(crate) use super::macos::fullscreen::install as install_native_full_screen;

/// Hides the app's windows (macOS).
pub(crate) fn hide_app(cx: &mut App) -> Outcome {
    cx.hide();
    Ok(None)
}

/// Hides the windows of the other applications (macOS).
pub(crate) fn hide_other_apps(cx: &mut App) -> Outcome {
    cx.hide_other_apps();
    Ok(None)
}

/// Shows the windows of every application again (macOS).
pub(crate) fn show_all_apps(cx: &mut App) -> Outcome {
    cx.unhide_other_apps();
    Ok(None)
}

/// Opens the config file in the user's text editor, writing the default one first if
/// there is none yet. Saved changes take effect with `reload-config`.
pub(crate) fn open_config(cx: &mut App) -> Outcome {
    let path =
        app::config_path(cx).ok_or_else(|| DispatchError::Config(honeyamp_i18n::tr("platform-home-unknown").into()))?;
    ensure_config_file(&path).map_err(|error| {
        DispatchError::Config(honeyamp_i18n::format(
            "platform-config-write-failed",
            &[("path", path.display().to_string().into()), ("error", error.to_string().into())],
        ))
    })?;
    open_in_editor(&path, cx);
    Ok(Some(honeyamp_i18n::format("platform-config-opened", &[("path", app::config_path_text(cx).to_string().into())])))
}

/// Open the active profile's crash reports, even before the first panic.
pub(crate) fn open_crash_logs(cx: &mut App) -> Outcome {
    let folder = crate::crash::directory().map_err(|error| {
        DispatchError::CrashLogs(honeyamp_i18n::format(
            "platform-create-failed",
            &[("path", crate::crash::FOLDER.into()), ("error", error.to_string().into())],
        ))
    })?;
    cx.open_with_system(&folder);
    Ok(Some(honeyamp_core::paths::display(&folder)))
}

/// Whether a window has the keyboard.
fn is_active(window: AnyWindowHandle, cx: &mut App) -> bool {
    window.update(cx, |_, window, _| window.is_window_active()).unwrap_or(false)
}

/// Runs `f` on the main window, which must be open.
fn with_main_window(cx: &mut App, action: impl FnOnce(&mut gpui::Window, &mut App)) -> Outcome {
    let main = app::main_window(cx).ok_or(DispatchError::NoWindow)?;
    main.update(cx, |_, window, cx| action(window, cx)).map_err(|_| DispatchError::NoWindow)?;
    Ok(None)
}

/// Opens a text file in the user's editor: on macOS the default text editor (a
/// `.toml` file often has no application of its own there), elsewhere the
/// application the desktop has for the file.
fn open_in_editor(path: &Path, cx: &mut App) {
    #[cfg(target_os = "macos")]
    {
        use gpui::AppContext as _;

        match std::process::Command::new("open").arg("-t").arg(path).spawn() {
            // `open` hands the file over and exits; waiting for it keeps no zombie.
            Ok(mut child) => cx
                .background_spawn(async move {
                    let _ = child.wait();
                })
                .detach(),
            Err(error) => log::warn(format_args!("cannot run `open` for {}: {error}", path.display())),
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        log::info(format_args!("opening {}", path.display()));
        cx.open_with_system(path);
    }
}
