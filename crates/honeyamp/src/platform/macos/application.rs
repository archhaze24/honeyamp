//! What the app asks of AppKit itself: bringing every window to the front, and
//! stepping back from the front gently before it leaves the Dock. (The About item
//! shows the app's own card, not the standard panel.)

use objc2::MainThreadMarker;
use objc2_app_kit::NSApplication;

/// Brings every window of the app to the front, in their order.
pub(crate) fn bring_all_to_front() {
    let Some(main_thread) = MainThreadMarker::new() else { return };
    NSApplication::sharedApplication(main_thread).arrangeInFront(None);
}

/// Whether the app is the active one: the one whose menus the menu bar shows.
pub(crate) fn is_active() -> bool {
    MainThreadMarker::new().is_some_and(|main_thread| NSApplication::sharedApplication(main_thread).isActive())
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
