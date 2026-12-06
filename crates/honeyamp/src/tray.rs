//! The menu bar icon (macOS) or tray icon (Linux), with a small menu.
//!
//! `tray-icon` draws an `NSStatusItem` on macOS and, with its `ksni` feature, offers a
//! StatusNotifierItem over D-Bus on Linux, without GTK. The icon shows only where the
//! desktop has a tray: KDE has one, GNOME needs an extension for it.

use std::sync::Arc;

use honeyamp_core::command::Command;
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

use crate::app::AppEvent;
use crate::dispatch::{Action, Origin};

/// The menu entries: id, label and the command they run.
const ENTRIES: [(&str, &str, Command); 4] = [
    ("show", "Show honeyamp", Command::ShowWindow),
    ("play-pause", "Play/Pause", Command::PlayPause),
    ("next", "Next", Command::Next),
    ("previous", "Previous", Command::Previous),
];
const QUIT: &str = "quit";

/// Keeps the icon; dropping it removes the icon.
pub(crate) struct Tray {
    _icon: TrayIcon,
}

/// Creates the icon and its menu; menu choices are posted to `events`.
///
/// Runs on the main thread while the app's event loop runs: on macOS the menu and the
/// status item are AppKit objects. GPUI calls the app's start-up code there.
pub(crate) fn create(events: async_channel::Sender<AppEvent>) -> Result<Tray, String> {
    let menu = Menu::new();
    for (id, label, _) in &ENTRIES {
        menu.append(&MenuItem::with_id(*id, *label, true, None)).map_err(|error| error.to_string())?;
    }
    menu.append_items(&[&PredefinedMenuItem::separator(), &MenuItem::with_id(QUIT, "Quit honeyamp", true, None)])
        .map_err(|error| error.to_string())?;

    let (rgba, side) = icon_pixels();
    let icon = Icon::from_rgba(rgba, side, side).map_err(|error| error.to_string())?;
    let builder = TrayIconBuilder::new().with_menu(Box::new(menu)).with_tooltip("honeyamp");
    // A template image is drawn in the colour of the menu bar, light or dark.
    #[cfg(target_os = "macos")]
    let builder = builder.with_icon_templated(icon);
    #[cfg(not(target_os = "macos"))]
    let builder = builder.with_icon(icon);
    let icon = builder.build().map_err(|error| error.to_string())?;

    MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
        let id = event.id.0.as_str();
        let command = match ENTRIES.iter().find(|(entry, ..)| *entry == id) {
            Some((_, _, command)) => command.clone(),
            None if id == QUIT => Command::Quit,
            None => return,
        };
        let _ = events.try_send(AppEvent::Dispatch { action: Action::Command(command), origin: Origin::Tray });
    })));
    Ok(Tray { _icon: icon })
}

/// The icon: a hexagon of honeycomb with a dot in its middle, honey-coloured (macOS
/// uses only its shape).
fn icon_pixels() -> (Vec<u8>, u32) {
    const SIDE: u32 = 44;
    let center = (SIDE as f32 - 1.0) / 2.0;
    // A hexagon with flat top and bottom edges and the given outer radius.
    let inside = |x: f32, y: f32, radius: f32| {
        let (x, y) = (x.abs(), y.abs());
        let half_height = radius * 3f32.sqrt() / 2.0;
        y <= half_height && 3f32.sqrt() * x + y <= 3f32.sqrt() * radius
    };
    let mut rgba = Vec::with_capacity((SIDE * SIDE * 4) as usize);
    for row in 0..SIDE {
        for column in 0..SIDE {
            let (x, y) = (column as f32 - center, row as f32 - center);
            let filled = (inside(x, y, 21.0) && !inside(x, y, 15.0)) || inside(x, y, 7.0);
            rgba.extend_from_slice(&[244, 184, 74, if filled { 255 } else { 0 }]);
        }
    }
    (rgba, SIDE)
}
