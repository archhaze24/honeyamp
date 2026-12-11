//! What the standard shortcuts and the application menu do with the windows and the
//! app: close, minimize, zoom, full screen, hide, and opening the config file.
//!
//! Each returns an [`Outcome`], so that the dispatcher can run them for commands of
//! the keymap as well. Hiding and showing applications only does something on macOS.

use std::fs;
use std::path::Path;

use gpui::{AnyWindowHandle, App};
use honeyamp_core::config::default_config_text;

use crate::app;
use crate::dispatch::{DispatchError, Outcome};
use crate::log;

/// Closes the window that has the keyboard: the search popup or the menu bar panel
/// if one of them has it, the main window otherwise. Closing the main window leaves
/// the app running in the menu bar.
pub(crate) fn close_window(cx: &mut App) -> Outcome {
    let floating = [app::popup_window(cx), app::panel_window(cx)];
    for window in floating.into_iter().flatten() {
        if is_active(window, cx) && window.update(cx, |_, window, _| window.remove_window()).is_ok() {
            return Ok(None);
        }
    }
    let main = app::main_window(cx).ok_or(DispatchError::NoWindow)?;
    // It opens again where it is now.
    app::remember_main_window(cx);
    main.update(cx, |_, window, _| window.remove_window()).map_err(|_| DispatchError::NoWindow)?;
    Ok(None)
}

/// Sends the main window to the Dock.
pub(crate) fn minimize_window(cx: &mut App) -> Outcome {
    with_main_window(cx, |window| window.minimize_window())
}

/// Zooms the main window to fill the screen, or back.
pub(crate) fn zoom_window(cx: &mut App) -> Outcome {
    with_main_window(cx, |window| window.zoom_window())
}

/// Puts the main window in full screen, or takes it out.
pub(crate) fn toggle_full_screen(cx: &mut App) -> Outcome {
    #[cfg(target_os = "macos")]
    {
        let main = app::main_window(cx).ok_or(DispatchError::NoWindow)?;
        main.update(cx, |_, window, cx| {
            if window.is_simple_fullscreen() {
                window.toggle_simple_fullscreen();
            } else if window.is_fullscreen() {
                window.toggle_fullscreen();
            } else {
                enter_full_screen(window, cx);
            }
        })
        .map_err(|_| DispatchError::NoWindow)?;
        Ok(None)
    }
    #[cfg(not(target_os = "macos"))]
    with_main_window(cx, |window| window.toggle_fullscreen())
}

/// Enters the configured mode on the display where the window actually opened.
#[cfg(target_os = "macos")]
pub(crate) fn enter_full_screen(window: &gpui::Window, cx: &App) {
    use honeyamp_core::config::FullscreenMode;

    let borderless = match app::state(cx).config.appearance.fullscreen {
        FullscreenMode::Auto => super::macos::chrome::has_notch(window),
        FullscreenMode::Borderless => true,
        FullscreenMode::Native => false,
    };
    if borderless {
        window.toggle_simple_fullscreen();
    } else {
        window.toggle_fullscreen();
    }
}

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
    let path = app::config_path(cx).ok_or_else(|| DispatchError::Config("no home folder is known".into()))?;
    if !path.exists() {
        write_default_config(&path).map_err(|error| {
            DispatchError::Config(format!("cannot write the default config to {}: {error}", path.display()))
        })?;
    }
    open_in_editor(&path, cx);
    Ok(Some(format!("{} opened; save it and run `reload-config`", app::config_path_text(cx))))
}

/// Whether a window has the keyboard.
fn is_active(window: AnyWindowHandle, cx: &mut App) -> bool {
    window.update(cx, |_, window, _| window.is_window_active()).unwrap_or(false)
}

/// Runs `f` on the main window, which must be open.
fn with_main_window(cx: &mut App, f: impl FnOnce(&mut gpui::Window)) -> Outcome {
    let main = app::main_window(cx).ok_or(DispatchError::NoWindow)?;
    main.update(cx, |_, window, _| f(window)).map_err(|_| DispatchError::NoWindow)?;
    Ok(None)
}

/// Writes the commented default config, creating its folder.
fn write_default_config(path: &Path) -> std::io::Result<()> {
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    fs::write(path, default_config_text())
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
