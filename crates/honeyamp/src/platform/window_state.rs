//! Where the main window was: its place and size, the display it was on, and whether
//! it was maximized or in full screen, kept across closes and restarts.
//!
//! The window's frame is noted a moment after it last moved or changed size, and at
//! once when it closes or the app quits; each change goes to the player, which keeps
//! it in the user store. At start the frame is read back from the store. A window
//! that opens goes back where it was, moved and shrunk as far as needed to lie on the
//! usable part of its display. When that display is gone, the window opens centred
//! on the main display.
//!
//! Places are kept relative to the top-left corner of their display, in logical
//! pixels, the way GPUI gives a window's bounds on macOS. A compositor that places
//! windows itself (Wayland) keeps only the size and the state.

use std::time::Duration;

use gpui::{
    App, AsyncApp, Bounds, Context, DisplayId, Global, Pixels, Point, Size, Subscription, Task, Window, WindowBounds,
    point, px, size,
};
use honeyamp_core::paths;
use honeyamp_core::store::{UserStore, WindowFrame};

use crate::{log, player};

/// How long the window must keep still before its frame is noted: a drag or a
/// resize is saved once, at its end, and an animated zoom is noted when settled.
const SETTLE_DELAY: Duration = Duration::from_millis(500);
/// How long reading the frame at start may wait for the player's hold on the store.
const STORE_PATIENCE: Duration = Duration::from_millis(500);
/// The smallest frame worth restoring; anything smaller is taken as broken.
const MIN_SIZE: f32 = 120.0;

/// How the window was shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    /// As an ordinary window.
    Windowed,
    /// Filling its display, leaving the menu bar, the Dock or the panels.
    Maximized,
    /// In full screen.
    Fullscreen,
    /// Covering the entire display in the current macOS Space.
    SimpleFullscreen,
}

impl Mode {
    fn of(frame: &WindowFrame) -> Mode {
        if frame.fullscreen {
            Mode::Fullscreen
        } else if frame.maximized {
            Mode::Maximized
        } else {
            Mode::Windowed
        }
    }

    /// `frame` shown this way.
    fn apply(self, frame: WindowFrame) -> WindowFrame {
        WindowFrame {
            maximized: self == Mode::Maximized,
            fullscreen: matches!(self, Mode::Fullscreen | Mode::SimpleFullscreen),
            ..frame
        }
    }
}

/// The frame's bounds as an ordinary window, relative to its display.
fn bounds_of(frame: &WindowFrame) -> Bounds<Pixels> {
    Bounds { origin: point(px(frame.x), px(frame.y)), size: size(px(frame.width), px(frame.height)) }
}

/// Whether the numbers make a window worth restoring.
fn is_usable(frame: &WindowFrame) -> bool {
    [frame.x, frame.y, frame.width, frame.height].iter().all(|value| value.is_finite())
        && frame.width >= MIN_SIZE
        && frame.height >= MIN_SIZE
}

/// A display as [`place`] sees it.
#[derive(Clone, Debug)]
struct Area {
    uuid: Option<String>,
    /// The whole display, in the coordinates of window bounds.
    bounds: Bounds<Pixels>,
    /// The part of it windows may use.
    visible: Bounds<Pixels>,
}

/// What is known of the window's frame.
struct WindowMemory {
    /// The frame last noted (or read at start), and the one last saved.
    noted: Option<WindowFrame>,
    saved: Option<WindowFrame>,
    /// Notes the frame once the window has kept still.
    settle: Option<Task<()>>,
}

impl Global for WindowMemory {}

/// The memory, once [`install`] has run.
fn memory(cx: &mut App) -> Option<&mut WindowMemory> {
    cx.has_global::<WindowMemory>().then(|| cx.global_mut::<WindowMemory>())
}

/// Reads the frame saved last time from the user store. Call once at start, before
/// the main window opens.
pub(crate) fn install(cx: &mut App) {
    let frame = read_saved();
    cx.set_global(WindowMemory { noted: frame.clone(), saved: frame, settle: None });
}

/// The frame in the user store, if there is a store and a frame in it. A store that
/// does not exist yet is not created for this.
fn read_saved() -> Option<WindowFrame> {
    let path = paths::user_store_file().filter(|path| path.exists())?;
    match UserStore::open_with_patience(&path, STORE_PATIENCE).and_then(|store| store.window_frame()) {
        Ok(frame) => frame,
        Err(error) => {
            log::warn(format_args!("cannot read where the window was: {error}"));
            None
        }
    }
}

/// Where the main window opens: where it was, or at `default` the first time. Gives
/// the bounds and the display for the window's options.
pub(crate) fn placement(default: WindowBounds, cx: &App) -> (WindowBounds, Option<DisplayId>) {
    let frame = cx.try_global::<WindowMemory>().and_then(|memory| memory.noted.clone());
    let displays = cx.displays();
    let primary = cx.primary_display().map(|primary| primary.id());
    let areas: Vec<Area> = displays
        .iter()
        .map(|display| Area {
            uuid: display.uuid().ok().map(|uuid| uuid.to_string()),
            bounds: display.bounds(),
            visible: display.visible_bounds(),
        })
        .collect();
    let primary_index = displays.iter().position(|display| Some(display.id()) == primary);
    let Some(frame) = frame else { return (default, None) };
    let Some((bounds, index)) = place(&frame, &areas, primary_index) else { return (default, None) };
    let bounds = match Mode::of(&frame) {
        Mode::Windowed => WindowBounds::Windowed(bounds),
        Mode::Maximized => WindowBounds::Maximized(bounds),
        Mode::Fullscreen | Mode::SimpleFullscreen => WindowBounds::Fullscreen(bounds),
    };
    (bounds, Some(displays[index].id()))
}

/// Keeps track of the main window's frame from now on. Keep the subscription while
/// the window is open.
pub(crate) fn watch<V: 'static>(window: &mut Window, cx: &mut Context<V>) -> Subscription {
    // Closing by the window's own button or the window manager: note the frame
    // while the window is still there.
    window.on_window_should_close(cx, |window, cx| {
        if super::window_actions::quit_instead_of_close(true, cx) {
            return false;
        }
        remember(window, cx);
        true
    });
    cx.observe_window_bounds(window, |_, window, cx| {
        let handle = window.window_handle();
        let settle = cx.spawn(async move |_, cx: &mut AsyncApp| {
            cx.background_executor().timer(SETTLE_DELAY).await;
            handle.update(cx, |_, window, cx| remember(window, cx)).ok();
        });
        if let Some(memory) = memory(cx) {
            memory.settle = Some(settle);
        }
    })
}

/// Notes the window's frame now and saves it if it changed: when it closes, when the
/// app quits, and once it has kept still after a change.
pub(crate) fn remember(window: &Window, cx: &mut App) {
    if let Some(frame) = current_frame(window, cx) {
        remember_frame(frame, cx);
    }
}

/// Captures the current mode and the bounds to restore without updating the store.
pub(super) fn current_frame(window: &Window, cx: &App) -> Option<WindowFrame> {
    let memory = cx.try_global::<WindowMemory>()?;
    let display = window.display(cx);
    let uuid = display.as_ref().and_then(|display| display.uuid().ok()).map(|uuid| uuid.to_string());
    let origin = display.as_ref().map_or_else(|| point(px(0.0), px(0.0)), |display| display.bounds().origin);
    let mode = if window.is_simple_fullscreen() {
        Mode::SimpleFullscreen
    } else if window.is_fullscreen() {
        Mode::Fullscreen
    } else if window.is_maximized() {
        Mode::Maximized
    } else {
        Mode::Windowed
    };
    let restore = match window.window_bounds() {
        WindowBounds::Windowed(bounds) | WindowBounds::Maximized(bounds) | WindowBounds::Fullscreen(bounds) => bounds,
    };
    Some(note(memory.noted.as_ref(), mode, uuid, window.bounds(), restore, origin))
}

/// Saves a snapshot and cancels any pending write from an intermediate resize.
pub(super) fn remember_frame(frame: WindowFrame, cx: &mut App) {
    let Some(memory) = memory(cx) else { return };
    memory.settle = None;
    memory.noted = Some(frame.clone());
    if memory.saved.as_ref() == Some(&frame) {
        return;
    }
    memory.saved = Some(frame.clone());
    player::with(cx, |player, cx| player.save_window_frame(frame, cx));
}

/// The frame to note for a window shown in `mode` on the display `uuid` at `origin`,
/// with its `bounds` now and the `restore` bounds GPUI gives for it.
///
/// A maximized or full-screen window keeps the ordinary bounds noted before, if they
/// were on the same display: macOS gives the zoomed bounds of a maximized window as
/// its restore bounds, which would make unzooming do nothing next time.
fn note(
    previous: Option<&WindowFrame>,
    mode: Mode,
    uuid: Option<String>,
    bounds: Bounds<Pixels>,
    restore: Bounds<Pixels>,
    origin: Point<Pixels>,
) -> WindowFrame {
    let windowed = match (mode, previous) {
        (Mode::Windowed, _) => bounds,
        // GPUI captured the exact frame on entry, including a resize made before the save timer fired.
        (Mode::SimpleFullscreen, _) => restore,
        (_, Some(previous)) if previous.display == uuid && is_usable(previous) => {
            return mode.apply(previous.clone());
        }
        _ => restore,
    };
    mode.apply(WindowFrame {
        x: f32::from(windowed.origin.x - origin.x),
        y: f32::from(windowed.origin.y - origin.y),
        width: f32::from(windowed.size.width),
        height: f32::from(windowed.size.height),
        display: uuid,
        maximized: false,
        fullscreen: false,
    })
}

/// Where a window with this frame goes among these displays: its bounds and the
/// display's index. On its own display it keeps its place as far as that lies in the
/// usable part; a frame without a display goes on the main one the same way; a frame
/// whose display is gone is centred on the main one. `None` for a frame not worth
/// restoring or without any display.
fn place(frame: &WindowFrame, areas: &[Area], primary: Option<usize>) -> Option<(Bounds<Pixels>, usize)> {
    if !is_usable(frame) {
        return None;
    }
    let primary = primary.or(if areas.is_empty() { None } else { Some(0) })?;
    let own = match &frame.display {
        Some(uuid) => areas.iter().position(|area| area.uuid.as_ref() == Some(uuid)),
        None => Some(primary),
    };
    let bounds = bounds_of(frame);
    Some(match own {
        Some(index) => {
            let area = &areas[index];
            let at = Bounds { origin: area.bounds.origin + bounds.origin, size: bounds.size };
            (fit(at, area.visible), index)
        }
        None => (centred(bounds.size, areas[primary].visible), primary),
    })
}

/// `bounds` moved, and shrunk if needed, to lie inside `area`.
fn fit(bounds: Bounds<Pixels>, area: Bounds<Pixels>) -> Bounds<Pixels> {
    let size = size(bounds.size.width.min(area.size.width), bounds.size.height.min(area.size.height));
    let x = bounds.origin.x.min(area.origin.x + area.size.width - size.width).max(area.origin.x);
    let y = bounds.origin.y.min(area.origin.y + area.size.height - size.height).max(area.origin.y);
    Bounds { origin: point(x, y), size }
}

/// A window of `size`, shrunk if needed, centred in `area`.
fn centred(size: Size<Pixels>, area: Bounds<Pixels>) -> Bounds<Pixels> {
    let size = gpui::size(size.width.min(area.size.width), size.height.min(area.size.height));
    let origin = point(
        area.origin.x + (area.size.width - size.width) / 2.0,
        area.origin.y + (area.size.height - size.height) / 2.0,
    );
    Bounds { origin, size }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f32, y: f32, width: f32, height: f32) -> Bounds<Pixels> {
        Bounds { origin: point(px(x), px(y)), size: size(px(width), px(height)) }
    }

    fn frame(display: Option<&str>, x: f32, y: f32, width: f32, height: f32) -> WindowFrame {
        WindowFrame { x, y, width, height, display: display.map(str::to_string), maximized: false, fullscreen: false }
    }

    /// A laptop screen as the main display with a menu bar, and a larger display to
    /// its right.
    fn areas() -> Vec<Area> {
        vec![
            Area {
                uuid: Some("laptop".into()),
                bounds: rect(0.0, 0.0, 1440.0, 900.0),
                visible: rect(0.0, 25.0, 1440.0, 875.0),
            },
            Area {
                uuid: Some("external".into()),
                bounds: rect(1440.0, 0.0, 2560.0, 1440.0),
                visible: rect(1440.0, 0.0, 2560.0, 1440.0),
            },
        ]
    }

    #[test]
    fn a_window_goes_back_to_its_place_on_its_display() {
        let placed = place(&frame(Some("external"), 100.0, 200.0, 1200.0, 800.0), &areas(), Some(0));
        assert_eq!(placed, Some((rect(1540.0, 200.0, 1200.0, 800.0), 1)));
    }

    #[test]
    fn a_window_is_kept_on_the_usable_part_of_its_display() {
        // Under the menu bar and past the right edge: moved in.
        let placed = place(&frame(Some("laptop"), 600.0, 0.0, 1000.0, 600.0), &areas(), Some(0));
        assert_eq!(placed, Some((rect(440.0, 25.0, 1000.0, 600.0), 0)));
        // Larger than the display: shrunk to it.
        let placed = place(&frame(Some("laptop"), 0.0, 0.0, 2000.0, 1200.0), &areas(), Some(0));
        assert_eq!(placed, Some((rect(0.0, 25.0, 1440.0, 875.0), 0)));
    }

    #[test]
    fn a_window_whose_display_is_gone_is_centred_on_the_main_one() {
        let placed = place(&frame(Some("projector"), 3000.0, 100.0, 1000.0, 600.0), &areas(), Some(0));
        assert_eq!(placed, Some((rect(220.0, 162.5, 1000.0, 600.0), 0)));
    }

    #[test]
    fn a_window_without_a_display_keeps_its_place_on_the_main_one() {
        let placed = place(&frame(None, 50.0, 60.0, 800.0, 600.0), &areas(), Some(1));
        assert_eq!(placed, Some((rect(1490.0, 60.0, 800.0, 600.0), 1)));
    }

    #[test]
    fn broken_frames_are_not_restored() {
        assert_eq!(place(&frame(None, 0.0, 0.0, 10.0, 600.0), &areas(), Some(0)), None);
        assert_eq!(place(&frame(None, f32::NAN, 0.0, 800.0, 600.0), &areas(), Some(0)), None);
        assert_eq!(place(&frame(None, 0.0, 0.0, 800.0, 600.0), &[], None), None);
    }

    #[test]
    fn an_ordinary_window_notes_its_bounds_relative_to_its_display() {
        let noted = note(
            None,
            Mode::Windowed,
            Some("external".into()),
            rect(1540.0, 200.0, 1200.0, 800.0),
            rect(0.0, 0.0, 1.0, 1.0),
            point(px(1440.0), px(0.0)),
        );
        assert_eq!(noted, frame(Some("external"), 100.0, 200.0, 1200.0, 800.0));
    }

    #[test]
    fn a_maximized_window_keeps_its_ordinary_bounds() {
        let before = frame(Some("laptop"), 100.0, 100.0, 1000.0, 700.0);
        let zoomed = rect(0.0, 25.0, 1440.0, 875.0);
        let noted =
            note(Some(&before), Mode::Maximized, Some("laptop".into()), zoomed, zoomed, point(px(0.0), px(0.0)));
        assert_eq!(noted, WindowFrame { maximized: true, ..before.clone() });
        assert_eq!(Mode::of(&noted), Mode::Maximized);
        // On another display, or the first time: the restore bounds GPUI gives.
        let restore = rect(1500.0, 50.0, 900.0, 600.0);
        let noted =
            note(Some(&before), Mode::Fullscreen, Some("external".into()), zoomed, restore, point(px(1440.0), px(0.0)));
        assert_eq!(noted, WindowFrame { fullscreen: true, ..frame(Some("external"), 60.0, 50.0, 900.0, 600.0) });
        assert_eq!(Mode::of(&noted), Mode::Fullscreen);
    }

    #[test]
    fn borderless_fullscreen_keeps_the_frame_captured_on_entry() {
        let stale = frame(Some("external"), 60.0, 50.0, 900.0, 600.0);
        let noted = note(
            Some(&stale),
            Mode::SimpleFullscreen,
            Some("external".into()),
            rect(1440.0, 0.0, 1920.0, 1080.0),
            rect(1560.0, 75.0, 1040.0, 680.0),
            point(px(1440.0), px(0.0)),
        );
        assert_eq!(noted, WindowFrame { fullscreen: true, ..frame(Some("external"), 120.0, 75.0, 1040.0, 680.0) });
        assert_eq!(Mode::of(&noted), Mode::Fullscreen);
    }
}
