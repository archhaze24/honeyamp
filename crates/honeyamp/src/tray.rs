//! The menu bar icon (macOS) or tray icon (Linux, and the notification area of Windows).
//!
//! A left click opens the [panel](crate::platform::panel) with the playing track and
//! the transport buttons, a middle click plays or pauses, and a right click (or a
//! Control-click on macOS) opens the menu: Show honeyamp, Play/Pause, Next, Previous,
//! Launch at Login (checked while it is set), Quit, under the version of a development
//! build or of a release from before 1.0. The icon is the bee-note in one colour: on
//! macOS a template image, which the system draws in the colour of the menu bar; on
//! Linux and Windows white, or black on a light panel.
//!
//! `tray-icon` draws an `NSStatusItem` on macOS, a notification area icon on Windows
//! and, with its `ksni` feature, offers a StatusNotifierItem over D-Bus on Linux,
//! without GTK. The icon shows only where the desktop has a tray: KDE has one, GNOME
//! needs an extension for it.

use std::io::Cursor;
use std::sync::Arc;

use honeyamp_core::command::{Command, Switch};
use honeyamp_i18n::tr;
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

use crate::app::AppEvent;
use crate::build_info;
use crate::dispatch::{Action, Origin};
use crate::platform::login;
use crate::platform::panel::Anchor;

/// The menu entries: id, translation key and the command they run.
const ENTRIES: [(&str, &str, Command); 4] = [
    ("show", "platform-show-honeyamp", Command::ShowWindow),
    ("play-pause", "platform-play-pause", Command::PlayPause),
    ("next", "platform-next", Command::Next),
    ("previous", "platform-previous", Command::Previous),
];
const QUIT: &str = "quit";
const LAUNCH_AT_LOGIN: &str = "launch-at-login";

/// The icon: the bee-note in one colour at 36 px. macOS draws it as a template image at
/// 18 pt on a Retina display, in the colour of the menu bar; elsewhere it is drawn white
/// or black for the panel it sits in ([`panel_is_light`]) and the tray scales it.
const ICON: &[u8] = include_bytes!("../../../assets/icon/menu-bar-template.png");
#[cfg(target_os = "macos")]
const ICON_SCALE: f64 = 2.0;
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
    entries: Vec<(MenuItem, &'static str)>,
    version: Option<MenuItem>,
    /// The check item of starting at login.
    launch_at_login: CheckMenuItem,
}

fn version_label() -> Option<String> {
    build_info::Mark::current().map(|mark| format!("honeyamp {} · {}", build_info::CRATE_VERSION, mark.label()))
}

impl Tray {
    /// Update the installed menu without replacing the icon or its event handlers.
    pub(crate) fn refresh_language(&self) {
        for (item, key) in &self.entries {
            item.set_text(tr(key));
        }
        self.launch_at_login.set_text(tr("platform-launch-at-login"));
        if let (Some(item), Some(note)) = (&self.version, version_label()) {
            item.set_text(note);
        }
    }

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

/// Whether the panel the icon sits in is light, so that the icon is drawn black on it
/// rather than white (Linux, Windows; macOS tints the icon itself).
///
/// Windows says so for the taskbar. Linux does not: GNOME's top bar is dark in the
/// light style too, and most other panels are dark, so only KDE in the light style
/// counts as light.
pub(crate) fn panel_is_light(cx: &gpui::App) -> bool {
    #[cfg(windows)]
    {
        let _ = cx;
        crate::platform::windows::taskbar_is_light()
    }
    #[cfg(target_os = "linux")]
    {
        let kde = std::env::var("XDG_CURRENT_DESKTOP")
            .is_ok_and(|desktop| desktop.split(':').any(|name| name.eq_ignore_ascii_case("kde")));
        kde && matches!(cx.window_appearance(), gpui::WindowAppearance::Light | gpui::WindowAppearance::VibrantLight)
    }
    #[cfg(target_os = "macos")]
    {
        let _ = cx;
        false
    }
}

/// Paints every pixel of a one-colour icon white, or black on a light panel, keeping its
/// transparency.
#[cfg_attr(target_os = "macos", allow(dead_code, reason = "macOS tints the template image itself"))]
fn paint(rgba: &mut [u8], light_panel: bool) {
    let value = if light_panel { 0 } else { 255 };
    for pixel in rgba.as_chunks_mut::<4>().0 {
        // swaybar passes the pixmap to Cairo without premultiplying its alpha.
        // Keep fully transparent pixels clear in both straight and premultiplied RGBA.
        let color = if pixel[3] == 0 { 0 } else { value };
        pixel[..3].fill(color);
    }
}

/// Creates the icon and its menu; clicks and menu choices are posted to `events`.
/// `light_panel`: whether the panel it sits in is light ([`panel_is_light`]).
///
/// Runs on the main thread while the app's event loop runs: on macOS the menu and the
/// status item are AppKit objects. GPUI calls the app's start-up code there.
pub(crate) fn create(events: async_channel::Sender<AppEvent>, light_panel: bool) -> Result<Tray, String> {
    let menu = Menu::new();
    // A build that will still change says so at the top, as a line that does nothing.
    let version = version_label().map(|note| MenuItem::new(note, false, None));
    if let Some(item) = &version {
        menu.append_items(&[item, &PredefinedMenuItem::separator()]).map_err(|error| error.to_string())?;
    }
    let mut entries = Vec::new();
    for (id, key, _) in ENTRIES {
        let item = MenuItem::with_id(id, tr(key), true, None);
        menu.append(&item).map_err(|error| error.to_string())?;
        entries.push((item, key));
    }
    let quit = MenuItem::with_id(QUIT, tr("platform-quit-honeyamp"), true, None);
    let launch_at_login =
        CheckMenuItem::with_id(LAUNCH_AT_LOGIN, tr("platform-launch-at-login"), true, login::state().is_set(), None);
    menu.append_items(&[&PredefinedMenuItem::separator(), &launch_at_login, &PredefinedMenuItem::separator(), &quit])
        .map_err(|error| error.to_string())?;

    entries.push((quit, "platform-quit-honeyamp"));

    #[cfg_attr(target_os = "macos", allow(unused_mut, reason = "the template image stays as it is"))]
    let (mut rgba, width, height) = decode_png(ICON)?;
    #[cfg(not(target_os = "macos"))]
    paint(&mut rgba, light_panel);
    #[cfg(target_os = "macos")]
    let _ = light_panel;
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
            (MouseButton::Left, state) if state == CLICK_STATE => {
                #[cfg(target_os = "linux")]
                let activation_token = ksni::current_xdg_activation_token();
                #[cfg(not(target_os = "linux"))]
                let activation_token = None;
                AppEvent::TogglePanel(activation_token)
            }
            (MouseButton::Middle, MouseButtonState::Up) => {
                AppEvent::Dispatch { action: Action::Command(Command::PlayPause), origin: Origin::Tray }
            }
            _ => return,
        };
        let _ = events.try_send(posted);
    }));
    Ok(Tray { icon, entries, version, launch_at_login })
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

    #[test]
    fn the_icon_is_white_on_a_dark_panel_and_black_on_a_light_one() {
        let (mut pixels, ..) = decode_png(ICON).expect("the bundled icon decodes");
        let alpha: Vec<u8> = pixels.chunks(4).map(|pixel| pixel[3]).collect();
        paint(&mut pixels, false);
        assert!(pixels.as_chunks::<4>().0.iter().all(|pixel| {
            let expected = if pixel[3] == 0 { 0 } else { 255 };
            pixel[..3] == [expected; 3]
        }));
        paint(&mut pixels, true);
        assert!(pixels.chunks(4).all(|pixel| pixel[..3] == [0, 0, 0]));
        assert_eq!(pixels.chunks(4).map(|pixel| pixel[3]).collect::<Vec<_>>(), alpha, "the shape stays");
    }
}
