//! A click hides the main window's navigation cursor without moving focus.
//! Other windows, text carets and selection marks have their own presentation.

use gpui::{App, Global, Window, WindowId};

#[derive(Default)]
struct Hidden {
    window: Option<WindowId>,
    first_press: bool,
}

impl Global for Hidden {}

impl Hidden {
    fn press(&mut self, id: WindowId, primary: bool) -> bool {
        let showing = self.window != Some(id);
        let pending = showing && primary;
        let changed = showing || self.first_press != pending;
        self.window = Some(id);
        self.first_press = pending;
        changed
    }

    fn release(&mut self, id: WindowId) -> bool {
        self.window == Some(id) && std::mem::take(&mut self.first_press)
    }

    fn grid_visible(&self, id: WindowId) -> bool {
        self.window != Some(id) || self.first_press
    }
}

/// Whether to draw the keyboard cursor in this window.
pub fn visible(window: &Window, cx: &App) -> bool {
    cx.try_global::<Hidden>().and_then(|state| state.window) != Some(window.window_handle().window_id())
}

/// A cover opens on release. Until then keep the keyboard cursor where it was,
/// or the old cover would light up between pressing and opening the new one.
pub(crate) fn grid_visible(window: &Window, cx: &App) -> bool {
    let id = window.window_handle().window_id();
    cx.try_global::<Hidden>().is_none_or(|state| state.grid_visible(id))
}

/// Called once on pointer press, including presses consumed by child controls.
pub fn press(primary: bool, window: &mut Window, cx: &mut App) {
    if cx.default_global::<Hidden>().press(window.window_handle().window_id(), primary) {
        window.refresh();
    }
}

/// Complete the handover even if a drag cancelled the click.
pub fn release(window: &mut Window, cx: &mut App) {
    if cx.default_global::<Hidden>().release(window.window_handle().window_id()) {
        window.refresh();
    }
}

/// Returns true on the first navigation after a click. A hidden target can
/// then be scrolled into view before the next press moves it.
pub fn show(window: &mut Window, cx: &mut App) -> bool {
    if visible(window, cx) {
        return false;
    }
    *cx.default_global::<Hidden>() = Hidden::default();
    window.refresh();
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_click_keeps_the_grid_cursor_on_the_track_until_release() {
        let mut hidden = Hidden::default();
        let grid = WindowId::from(1);
        let other = WindowId::from(2);
        assert!(hidden.press(grid, true));
        assert!(hidden.grid_visible(grid));
        assert!(!hidden.release(other));
        assert!(hidden.grid_visible(grid));
        assert!(hidden.release(grid));
        assert!(!hidden.grid_visible(grid));
        assert!(hidden.grid_visible(other));
        assert!(!hidden.press(grid, true));
        assert!(!hidden.grid_visible(grid));
        assert!(!hidden.release(grid));
    }

    #[test]
    fn a_context_menu_hides_the_keyboard_cursor_on_press() {
        let mut hidden = Hidden::default();
        let grid = WindowId::from(1);
        assert!(hidden.press(grid, false));
        assert!(!hidden.grid_visible(grid));
        assert!(!hidden.release(grid));
    }
}
