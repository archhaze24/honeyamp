//! What the application menu asks of AppKit itself: bringing every window to the
//! front. (The About item shows the app's own card, not the standard panel.)

use objc2::MainThreadMarker;
use objc2_app_kit::NSApplication;

/// Brings every window of the app to the front, in their order.
pub(crate) fn bring_all_to_front() {
    let Some(main_thread) = MainThreadMarker::new() else { return };
    NSApplication::sharedApplication(main_thread).arrangeInFront(None);
}
