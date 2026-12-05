//! The tray (menu bar) icon with a small menu.
//!
//! One crate covers both targets: `tray-icon` uses `NSStatusItem` on macOS
//! and, with its `ksni` feature, a pure D-Bus StatusNotifierItem on Linux (no
//! GTK, no GTK main loop). Menu activations arrive in a process-wide handler
//! and are forwarded to the UI thread through the event channel.

use crate::ShellEvent;

#[cfg(any(target_os = "macos", target_os = "linux"))]
pub use supported::{TrayHandle, init};

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub use unsupported::{TrayHandle, init};

#[cfg(any(target_os = "macos", target_os = "linux"))]
mod supported {
    use std::sync::Arc;

    use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
    use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

    use super::ShellEvent;
    use crate::Source;

    const SHOW_WINDOW: &str = "show-window";
    const TOGGLE_SEARCH: &str = "toggle-search";
    const QUIT: &str = "quit";

    /// Keeps the icon in the tray; dropping it removes the icon.
    pub struct TrayHandle {
        _icon: TrayIcon,
    }

    /// Creates the icon and its menu.
    ///
    /// Must run on the main thread while the application event loop is
    /// running: on macOS both the menu and the status item are AppKit
    /// objects. GPUI calls the `run` closure from
    /// `applicationDidFinishLaunching`, which satisfies both conditions.
    pub fn init(events: async_channel::Sender<ShellEvent>) -> Result<(TrayHandle, String), String> {
        let menu = Menu::new();
        let show_window = MenuItem::with_id(SHOW_WINDOW, "Show window", true, None);
        let toggle_search = MenuItem::with_id(TOGGLE_SEARCH, "Toggle search", true, None);
        let quit = MenuItem::with_id(QUIT, "Quit", true, None);
        menu.append_items(&[&show_window, &toggle_search, &PredefinedMenuItem::separator(), &quit])
            .map_err(|error| format!("cannot build the tray menu: {error}"))?;

        let (rgba, side) = icon_pixels();
        let icon =
            Icon::from_rgba(rgba, side, side).map_err(|error| format!("cannot create the tray icon image: {error}"))?;

        // On macOS a template image is drawn in the menu bar colour (only its
        // alpha channel is used), so it follows light and dark appearance.
        let builder = TrayIconBuilder::new().with_menu(Box::new(menu)).with_tooltip("honeyamp ui-shell spike");
        #[cfg(target_os = "macos")]
        let builder = builder.with_icon_templated(icon);
        #[cfg(not(target_os = "macos"))]
        let builder = builder.with_icon(icon);
        let icon = builder.build().map_err(|error| format!("cannot create the tray icon: {error}"))?;

        MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
            let shell_event = match event.id.0.as_str() {
                SHOW_WINDOW => ShellEvent::ShowWindow(Source::Tray),
                TOGGLE_SEARCH => ShellEvent::TogglePopup(Source::Tray),
                QUIT => ShellEvent::Quit(Source::Tray),
                _ => return,
            };
            let _ = events.try_send(shell_event);
        })));

        let backend = if cfg!(target_os = "macos") {
            "NSStatusItem through tray-icon"
        } else {
            "StatusNotifierItem on D-Bus through tray-icon/ksni \
             (visible only if the desktop has a StatusNotifier host)"
        };
        Ok((TrayHandle { _icon: icon }, backend.to_string()))
    }

    /// Draws a small record: a disc with a groove and a spindle hole.
    fn icon_pixels() -> (Vec<u8>, u32) {
        const SIDE: u32 = 44;
        let center = (SIDE as f32 - 1.) / 2.;
        let mut rgba = Vec::with_capacity((SIDE * SIDE * 4) as usize);
        for y in 0..SIDE {
            for x in 0..SIDE {
                let distance = ((x as f32 - center).powi(2) + (y as f32 - center).powi(2)).sqrt();
                let opaque = distance <= 20. && distance >= 4. && !(11. ..=13.).contains(&distance);
                // Amber on Linux; macOS ignores the colour of a template image.
                rgba.extend_from_slice(&[240, 170, 40, if opaque { 255 } else { 0 }]);
            }
        }
        (rgba, SIDE)
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
mod unsupported {
    use super::ShellEvent;

    pub struct TrayHandle;

    pub fn init(_: async_channel::Sender<ShellEvent>) -> Result<(TrayHandle, String), String> {
        Err("no tray backend for this platform".to_string())
    }
}
