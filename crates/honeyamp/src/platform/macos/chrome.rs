//! Windows that float as bare panels.
//!
//! GPUI opens even a window without a title bar as a titled `NSWindow` whose title
//! bar is hidden. AppKit still draws the frame of a titled window (rounded corners
//! and a thin rim) and a shadow around the whole rectangle, also when the window is
//! transparent. The search popup and the menu bar panel draw a rounded panel with a
//! soft shadow of their own on a transparent ground, so both would show a rectangle
//! around them. [`make_frameless`] takes the window's frame and its shadow away.

use gpui::Window;
use honeyamp_ui::shell::Notch;
use objc2::rc::Retained;
use objc2_app_kit::{NSScreen, NSView, NSWindow, NSWindowAnimationBehavior, NSWindowStyleMask};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

pub(super) fn appkit_window(window: &impl HasWindowHandle) -> Option<Retained<NSWindow>> {
    let handle = window.window_handle().ok()?;
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else { return None };
    // SAFETY: the live AppKit window owns this content view; this runs on its main thread.
    unsafe { handle.ns_view.cast::<NSView>().as_ref() }.window()
}

fn notched_screen(window: &NSWindow) -> Option<Retained<NSScreen>> {
    window.screen().filter(|screen| screen.safeAreaInsets().top > 0.0)
}

/// Whether this window is on a screen with a camera housing.
pub(crate) fn has_notch(window: &Window) -> bool {
    appkit_window(window).is_some_and(|window| notched_screen(&window).is_some())
}

/// The area to keep clear in a borderless window. Native full screen handles its own safe area.
pub(crate) fn notch(window: &Window) -> Option<Notch> {
    if !window.is_simple_fullscreen() {
        return None;
    }
    let window = appkit_window(window)?;
    let screen = notched_screen(&window)?;
    let top = screen.safeAreaInsets().top as f32;
    let frame = window.frame();
    let safe_left = screen.auxiliaryTopLeftArea();
    let safe_right = screen.auxiliaryTopRightArea();
    // AppKit gives both rectangles in global screen coordinates. If an auxiliary
    // rectangle is absent, lay the whole strip below the camera housing.
    let (left, right) = if safe_left.size.width > 0.0 && safe_right.size.width > 0.0 {
        (
            (safe_left.origin.x + safe_left.size.width - frame.origin.x) as f32,
            (safe_right.origin.x - frame.origin.x) as f32,
        )
    } else {
        (0.0, frame.size.width as f32)
    };
    Some(Notch { top, left, right })
}

/// Turns an open window into a frameless one: no title bar, no rim, no system shadow.
/// Only what the window draws shows. Call it on the main thread right after the
/// window opens; a window that is not an AppKit window is left as it is.
pub(crate) fn make_frameless(window: &impl HasWindowHandle) {
    let Ok(handle) = window.window_handle() else { return };
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else { return };
    // SAFETY: an AppKit window handle holds the window's content `NSView`, alive while
    // the window is; the caller is on the main thread, where AppKit objects are used.
    let view: &NSView = unsafe { handle.ns_view.cast::<NSView>().as_ref() };
    let Some(window) = view.window() else { return };
    let mask = window.styleMask();
    if mask.contains(NSWindowStyleMask::Titled) {
        // A borderless window has a different top-level view, so AppKit rebuilds the
        // frame around the content; the content view and its subviews stay.
        window.setStyleMask(mask.difference(NSWindowStyleMask::Titled));
        // Rebuilding the frame may hand the keyboard to the window itself: give it
        // back to the view, which takes the keys and the typed text.
        window.makeFirstResponder(Some(view));
    }
    window.setHasShadow(false);
}

/// Turns off AppKit's own animation of a window ordered in or out (GPUI gives pop-up
/// panels the utility window's), for a window that fades itself in and out.
pub(crate) fn animate_itself(window: &impl HasWindowHandle) {
    let Ok(handle) = window.window_handle() else { return };
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else { return };
    // SAFETY: as in `make_frameless`.
    let view: &NSView = unsafe { handle.ns_view.cast::<NSView>().as_ref() };
    let Some(window) = view.window() else { return };
    window.setAnimationBehavior(NSWindowAnimationBehavior::None);
}
