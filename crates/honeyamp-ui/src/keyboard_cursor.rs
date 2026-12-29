//! A click hides the main window's navigation cursor without moving focus.
//! Other windows, text carets and selection marks have their own presentation.

use gpui::{App, Global, Window, WindowId};

#[derive(Default)]
struct Hidden(Option<WindowId>);

impl Global for Hidden {}

/// Whether to draw the keyboard cursor in this window.
pub fn visible(window: &Window, cx: &App) -> bool {
    cx.try_global::<Hidden>().and_then(|state| state.0) != Some(window.window_handle().window_id())
}

/// Called once on pointer press, including presses consumed by child controls.
pub fn hide(window: &mut Window, cx: &mut App) {
    if visible(window, cx) {
        cx.default_global::<Hidden>().0 = Some(window.window_handle().window_id());
        window.refresh();
    }
}

/// Returns true on the first navigation after a click. A hidden target can
/// then be scrolled into view before the next press moves it.
pub fn show(window: &mut Window, cx: &mut App) -> bool {
    if visible(window, cx) {
        return false;
    }
    cx.default_global::<Hidden>().0 = None;
    window.refresh();
    true
}
