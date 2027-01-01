//! What the app asks of AppKit itself: bringing every window to the front, and
//! stepping back from the front gently before it leaves the Dock. (The About item
//! shows the app's own card, not the standard panel.)

use objc2::MainThreadMarker;
use objc2_app_kit::{NSApplication, NSEvent, NSEventType};

/// Brings every window of the app to the front, in their order.
pub(crate) fn bring_all_to_front() {
    let Some(main_thread) = MainThreadMarker::new() else { return };
    NSApplication::sharedApplication(main_thread).arrangeInFront(None);
}

/// Whether the app is the active one: the one whose menus the menu bar shows.
pub(crate) fn is_active() -> bool {
    MainThreadMarker::new().is_some_and(|main_thread| NSApplication::sharedApplication(main_thread).isActive())
}

/// GPUI also reports a completed swipe as a navigation press, without a release.
/// Only an actual mouse-down event has a button number we can use here.
pub(crate) fn other_mouse_down() -> Option<usize> {
    let event = NSApplication::sharedApplication(MainThreadMarker::new()?).currentEvent()?;
    (event.r#type() == NSEventType::OtherMouseDown).then(|| event.buttonNumber() as usize)
}

pub(crate) fn pressed_mouse_buttons() -> usize {
    NSEvent::pressedMouseButtons()
}

/// Hides the app, as ⌘H does: AppKit makes the next application active and gives it
/// the menu bar with its usual change.
pub(crate) fn hide() {
    let Some(main_thread) = MainThreadMarker::new() else { return };
    NSApplication::sharedApplication(main_thread).hide(None);
}

/// Takes back [`hide`] without making the app active again, so that a window it opens
/// later shows at once.
pub(crate) fn unhide_without_activation() {
    let Some(main_thread) = MainThreadMarker::new() else { return };
    let app = NSApplication::sharedApplication(main_thread);
    if app.isHidden() {
        app.unhideWithoutActivation();
    }
}
use objc2_foundation::NSString;

/// Keep the English titles while GPUI registers the windows menu and AppKit
/// installs its full-screen item, then translate both titles in place.
pub(crate) fn localize_menus() {
    let Some(main_thread) = MainThreadMarker::new() else { return };
    let Some(menu) = NSApplication::sharedApplication(main_thread).mainMenu() else { return };
    for (name, key) in [("View", "platform-view"), ("Window", "platform-window")] {
        if let Some(item) = menu.itemWithTitle(&NSString::from_str(name)) {
            let title = NSString::from_str(honeyamp_i18n::tr(key));
            item.setTitle(&title);
            if let Some(submenu) = item.submenu() {
                submenu.setTitle(&title);
            }
        }
    }
}
