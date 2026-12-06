//! Where the menu bar icon is, for placing the panel under it.

use objc2::MainThreadMarker;
use objc2_app_kit::NSScreen;
use objc2_foundation::{NSNumber, NSString};
use tray_icon::TrayIcon;

/// The rectangle of the menu bar icon, in points, relative to the top-left corner of
/// the screen it is on, as GPUI places windows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ItemFrame {
    /// The display the icon is on (its `CGDirectDisplayID`, GPUI's display id).
    pub display: u32,
    /// The left edge.
    pub x: f64,
    /// The top edge.
    pub y: f64,
    /// The width.
    pub width: f64,
    /// The height.
    pub height: f64,
}

/// Where the icon is now, or `None` if it is not on a screen (hidden by the system for
/// lack of room, say). Call it on the main thread.
pub(crate) fn frame(tray: &TrayIcon) -> Option<ItemFrame> {
    let mtm = MainThreadMarker::new()?;
    let item = tray.ns_status_item()?;
    let window = item.button(mtm)?.window()?;
    let screen = window.screen()?;
    let frame = window.frame();
    let screen_frame = screen.frame();
    // AppKit counts from the bottom-left corner of the main screen, upwards.
    let top = screen_frame.origin.y + screen_frame.size.height - (frame.origin.y + frame.size.height);
    Some(ItemFrame {
        display: display_id(&screen)?,
        x: frame.origin.x - screen_frame.origin.x,
        y: top,
        width: frame.size.width,
        height: frame.size.height,
    })
}

/// The `CGDirectDisplayID` of a screen.
fn display_id(screen: &NSScreen) -> Option<u32> {
    let description = screen.deviceDescription();
    let number = description.objectForKey(&NSString::from_str("NSScreenNumber"))?;
    Some(number.downcast::<NSNumber>().ok()?.as_u32())
}
