//! Windows that float as bare panels, and where the notification area icon is.
//!
//! GPUI opens a pop-up window on Windows as an overlapped tool window, which the
//! system always gives a caption and a thin frame. GPUI hides the caption, but the
//! frame stays on the left, right and bottom, and the desktop window manager draws a
//! border around the whole window, also when the window is transparent. The search
//! popup and the tray panel draw a rounded panel with a soft shadow of their own on a
//! transparent ground, so both showed a rectangle around them. [`make_frameless`]
//! takes the frame, the border, the rounded corners and the shadow away.

use std::ffi::c_void;

use gpui::{Bounds, DisplayId, point, px, size};
use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
use windows_sys::Win32::Graphics::Dwm::{
    DWMNCRP_DISABLED, DWMWA_BORDER_COLOR, DWMWA_CLOAK, DWMWA_COLOR_NONE, DWMWA_NCRENDERING_POLICY,
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND, DwmSetWindowAttribute,
};
use windows_sys::Win32::Graphics::Gdi::{ClientToScreen, MONITOR_DEFAULTTONEAREST, MonitorFromPoint};
use windows_sys::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GWL_STYLE, GetClientRect, GetWindowLongPtrW, IsWindowVisible, SPI_SETNONCLIENTMETRICS, SWP_FRAMECHANGED,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SendMessageW, SetWindowLongPtrW, SetWindowPos,
    WM_SETTINGCHANGE, WS_BORDER, WS_CAPTION, WS_DLGFRAME, WS_POPUP, WS_THICKFRAME,
};

use crate::platform::panel::Anchor;

/// The dots per inch of a display at 100 %.
const BASE_DPI: f32 = 96.0;

/// The handle of an open window, or `None` for a window that is not a Win32 one.
pub(crate) fn hwnd(window: &impl raw_window_handle::HasWindowHandle) -> Option<HWND> {
    match window.window_handle().ok()?.as_raw() {
        raw_window_handle::RawWindowHandle::Win32(handle) => Some(handle.hwnd.get() as HWND),
        _ => None,
    }
}

/// Hides a window that has just opened until [`make_frameless`] and [`reveal`] are
/// done with it, so that its frame is never seen; takes the border and the rounded
/// corners of Windows 11 away at once. Safe to call while the app handles an event:
/// nothing of it changes the window's size.
pub(crate) fn conceal(hwnd: HWND) {
    let attributes: [(u32, u32); 3] = [
        (DWMWA_CLOAK as u32, 1),
        (DWMWA_BORDER_COLOR as u32, DWMWA_COLOR_NONE),
        (DWMWA_WINDOW_CORNER_PREFERENCE as u32, DWMWCP_DONOTROUND as u32),
    ];
    set_attributes(hwnd, &attributes);
}

/// Shows a window [`conceal`] hid.
pub(crate) fn reveal(hwnd: HWND) {
    set_attributes(hwnd, &[(DWMWA_CLOAK as u32, 0)]);
}

/// Sets attributes of the desktop window manager on a window. Older versions of
/// Windows refuse those they do not know, which is fine.
fn set_attributes(hwnd: HWND, attributes: &[(u32, u32)]) {
    for (attribute, value) in attributes {
        // SAFETY: the value is a `u32` that outlives the call; a closed window only
        // makes it fail.
        let _ = unsafe { DwmSetWindowAttribute(hwnd, *attribute, (&raw const *value).cast::<c_void>(), 4) };
    }
}

/// Turns an open window into a frameless one: no frame or shadow of the system's;
/// only what the window draws shows. A visible window keeps the place of its drawn
/// area.
///
/// Call it from a task of its own, not while the app handles an event: the window
/// hears of its new size at once, and GPUI handles that by updating the app.
pub(crate) fn make_frameless(hwnd: HWND, resizable: bool) {
    // SAFETY: plain Win32 calls on a window of this thread, with pointers to locals
    // that outlive the calls. A window closed meanwhile only makes them fail.
    unsafe {
        // Where the drawn area is now, on the screen.
        let mut client = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        let mut origin = POINT { x: 0, y: 0 };
        let placed = IsWindowVisible(hwnd) != 0
            && GetClientRect(hwnd, &mut client) != 0
            && ClientToScreen(hwnd, &mut origin) != 0;

        let style = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;
        // Keep the native resize edges on Sound. Search and the tray panel have a fixed size.
        let remove = WS_CAPTION | WS_BORDER | WS_DLGFRAME | if resizable { 0 } else { WS_THICKFRAME };
        let frameless = (style & !remove) | WS_POPUP;
        if frameless != style {
            SetWindowLongPtrW(hwnd, GWL_STYLE, frameless as isize);
        }
        let flags = SWP_FRAMECHANGED | SWP_NOZORDER | SWP_NOACTIVATE;
        if placed {
            // The window shrinks to its drawn area, which stays where it was.
            SetWindowPos(hwnd, std::ptr::null_mut(), origin.x, origin.y, client.right, client.bottom, flags);
        } else {
            SetWindowPos(hwnd, std::ptr::null_mut(), 0, 0, 0, 0, flags | SWP_NOMOVE | SWP_NOSIZE);
        }
        // GPUI keeps the size of the frame, to size the window for a drawn area of a
        // given size; it measures it again on a change of the system's frame metrics.
        SendMessageW(hwnd, WM_SETTINGCHANGE, SPI_SETNONCLIENTMETRICS as usize, 0);
    }
    // No shadow of the system's.
    set_attributes(hwnd, &[(DWMWA_NCRENDERING_POLICY as u32, DWMNCRP_DISABLED as u32)]);
}

/// Where a rectangle of the screen in device pixels is, as the panel's windows are
/// placed: the display it is on and its bounds in that display's logical pixels, in
/// the coordinates of the whole desktop (as GPUI places windows on Windows).
pub(crate) fn anchor(x: f64, y: f64, width: u32, height: u32) -> Option<Anchor> {
    let centre = POINT { x: (x + f64::from(width) / 2.0) as i32, y: (y + f64::from(height) / 2.0) as i32 };
    // SAFETY: plain calls; the out pointers point to locals.
    let (monitor, dpi) = unsafe {
        let monitor = MonitorFromPoint(centre, MONITOR_DEFAULTTONEAREST);
        if monitor.is_null() {
            return None;
        }
        let (mut dpi_x, mut dpi_y) = (0u32, 0u32);
        if GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) < 0 || dpi_x == 0 {
            return None;
        }
        (monitor, dpi_x)
    };
    let scale = dpi as f32 / BASE_DPI;
    let bounds = Bounds {
        origin: point(px(x as f32 / scale), px(y as f32 / scale)),
        size: size(px(width as f32 / scale), px(height as f32 / scale)),
    };
    Some(Anchor { display: DisplayId::new(monitor as u64), bounds })
}
