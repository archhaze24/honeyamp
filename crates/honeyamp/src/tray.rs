//! The menu bar icon (macOS) or tray icon (Linux, and the notification area of Windows).
//!
//! A left click opens the [panel](crate::platform::panel) with the playing track and
//! the transport buttons, a middle click plays or pauses, and a right click (or a
//! Control-click on macOS) opens the menu: Show honeyamp, Play/Pause, Next, Previous,
//! Launch at Login (checked while it is set), Quit, under the version of a development
//! build or of a release from before 1.0. On macOS the icon is the bee-note as a
//! template image, which the system draws in the colour of the menu bar; on Linux and
//! Windows it is the colour app icon.
//!
//! `tray-icon` draws an `NSStatusItem` on macOS, a notification area icon on Windows
//! and, with its `ksni` feature, offers a StatusNotifierItem over D-Bus on Linux,
//! without GTK. The icon shows only where the desktop has a tray: KDE has one, GNOME
//! needs an extension for it.

use std::io::Cursor;
use std::sync::Arc;

use honeyamp_core::command::{Command, Switch};
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

use crate::app::AppEvent;
use crate::build_info;
use crate::dispatch::{Action, Origin};
use crate::platform::login;
use crate::platform::panel::Anchor;

/// The menu entries: id, label and the command they run.
const ENTRIES: [(&str, &str, Command); 4] = [
    ("show", "Show honeyamp", Command::ShowWindow),
    ("play-pause", "Play/Pause", Command::PlayPause),
    ("next", "Next", Command::Next),
    ("previous", "Previous", Command::Previous),
];
const QUIT: &str = "quit";
const LAUNCH_AT_LOGIN: &str = "launch-at-login";

/// The menu bar icon: the template image at 36 px, drawn at 18 pt on a Retina display.
#[cfg(target_os = "macos")]
const ICON: &[u8] = include_bytes!("../../../assets/icon/menu-bar-template.png");
#[cfg(target_os = "macos")]
const ICON_SCALE: f64 = 2.0;
/// The tray icon: the app icon at 48 px; the tray scales it to its size.
#[cfg(not(target_os = "macos"))]
const ICON: &[u8] =
    include_bytes!("../../../packaging/linux/icons/hicolor/48x48/apps/io.github.archhaze24.honeyamp.png");
#[cfg(not(target_os = "macos"))]
const ICON_SCALE: f64 = 1.0;

/// The mouse button state on which a left click opens the panel: macOS reports both
/// and status items react as the button goes down; the StatusNotifierItem host only
/// reports a click once it is over, and notification area icons act on it then.
#[cfg(target_os = "macos")]
const CLICK_STATE: MouseButtonState = MouseButtonState::Down;
#[cfg(not(target_os = "macos"))]
const CLICK_STATE: MouseButtonState = MouseButtonState::Up;

/// Keeps the icon; dropping it removes the icon.
pub(crate) struct Tray {
    #[cfg_attr(target_os = "linux", allow(dead_code, reason = "Linux does not tell where the icon is"))]
    icon: TrayIcon,
    /// The check item of starting at login.
    launch_at_login: CheckMenuItem,
}

impl Tray {
    /// Checks or unchecks the item of starting at login.
    pub(crate) fn set_launch_at_login(&self, on: bool) {
        self.launch_at_login.set_checked(on);
    }

    /// Where the icon is on the screen, for placing the panel by it; `None` where the
    /// system does not tell (Linux).
    pub(crate) fn anchor(&self) -> Option<Anchor> {
        #[cfg(target_os = "macos")]
        {
            use gpui::{Bounds, DisplayId, point, px, size};

            let frame = crate::platform::macos::status_item::frame(&self.icon)?;
            let bounds = Bounds {
                origin: point(px(frame.x as f32), px(frame.y as f32)),
                size: size(px(frame.width as f32), px(frame.height as f32)),
            };
            Some(Anchor { display: DisplayId::new(u64::from(frame.display)), bounds })
        }
        #[cfg(windows)]
        {
            let rect = self.icon.rect()?;
            crate::platform::windows::chrome::anchor(
                rect.position.x,
                rect.position.y,
                rect.size.width,
                rect.size.height,
            )
        }
        #[cfg(target_os = "linux")]
        None
    }
}

/// Creates the icon and its menu; clicks and menu choices are posted to `events`.
///
/// Runs on the main thread while the app's event loop runs: on macOS the menu and the
/// status item are AppKit objects. GPUI calls the app's start-up code there.
pub(crate) fn create(events: async_channel::Sender<AppEvent>) -> Result<Tray, String> {
    let menu = Menu::new();
    // A build that will still change says so at the top, as a line that does nothing.
    if let Some(mark) = build_info::Mark::current() {
        let note = format!("honeyamp {} · {}", build_info::CRATE_VERSION, mark.label());
        menu.append_items(&[&MenuItem::new(note, false, None), &PredefinedMenuItem::separator()])
            .map_err(|error| error.to_string())?;
    }
    for (id, label, _) in &ENTRIES {
        menu.append(&MenuItem::with_id(*id, *label, true, None)).map_err(|error| error.to_string())?;
    }
    let launch_at_login =
        CheckMenuItem::with_id(LAUNCH_AT_LOGIN, "Launch at Login", true, login::state().is_set(), None);
    menu.append_items(&[
        &PredefinedMenuItem::separator(),
        &launch_at_login,
        &PredefinedMenuItem::separator(),
        &MenuItem::with_id(QUIT, "Quit honeyamp", true, None),
    ])
    .map_err(|error| error.to_string())?;

    let (rgba, width, height) = decode_png(ICON)?;
    let icon = Icon::from_rgba_with_scale(rgba, width, height, ICON_SCALE).map_err(|error| error.to_string())?;
    let builder =
        TrayIconBuilder::new().with_menu(Box::new(menu)).with_menu_on_left_click(false).with_tooltip("honeyamp");
    // A template image is drawn in the colour of the menu bar, light or dark.
    #[cfg(target_os = "macos")]
    let builder = builder.with_icon_templated(icon);
    #[cfg(not(target_os = "macos"))]
    let builder = builder.with_icon(icon);
    let icon = builder.build().map_err(|error| error.to_string())?;

    let menu_events = events.clone();
    MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
        let id = event.id.0.as_str();
        let command = match ENTRIES.iter().find(|(entry, ..)| *entry == id) {
            Some((_, _, command)) => command.clone(),
            None if id == QUIT => Command::Quit,
            // The item checks itself as it is clicked; the command sets the state and
            // checks it again from what the system says.
            None if id == LAUNCH_AT_LOGIN => Command::LaunchAtLogin(Switch::Toggle),
            None => return,
        };
        let _ = menu_events.try_send(AppEvent::Dispatch { action: Action::Command(command), origin: Origin::Tray });
    })));
    TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
        let TrayIconEvent::Click { button, button_state, .. } = event else { return };
        let posted = match (button, button_state) {
            (MouseButton::Left, state) if state == CLICK_STATE => AppEvent::TogglePanel,
            (MouseButton::Middle, MouseButtonState::Up) => {
                AppEvent::Dispatch { action: Action::Command(Command::PlayPause), origin: Origin::Tray }
            }
            _ => return,
        };
        let _ = events.try_send(posted);
    }));
    Ok(Tray { icon, launch_at_login })
}

/// Decodes an 8-bit RGBA PNG into its pixels, width and height.
pub(crate) fn decode_png(bytes: &[u8]) -> Result<(Vec<u8>, u32, u32), String> {
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::EXPAND);
    let mut reader = decoder.read_info().map_err(|error| format!("the icon cannot be read: {error}"))?;
    let size = reader.output_buffer_size().ok_or("the icon is too large")?;
    let mut pixels = vec![0; size];
    let frame = reader.next_frame(&mut pixels).map_err(|error| format!("the icon cannot be read: {error}"))?;
    if (frame.color_type, frame.bit_depth) != (png::ColorType::Rgba, png::BitDepth::Eight) {
        return Err(format!("the icon is {:?} {:?}, not 8-bit RGBA", frame.color_type, frame.bit_depth));
    }
    pixels.truncate(frame.buffer_size());
    Ok((pixels, frame.width, frame.height))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_icon_is_square_rgba() {
        let (pixels, width, height) = decode_png(ICON).expect("the bundled icon decodes");
        assert_eq!(width, height);
        assert_eq!(pixels.len(), (width * height * 4) as usize);
        assert!(pixels.chunks(4).any(|pixel| pixel[3] == 0), "a transparent ground");
        assert!(pixels.chunks(4).any(|pixel| pixel[3] == 255), "an opaque glyph");
    }
}
