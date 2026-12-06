//! What the application menu asks of AppKit itself: the standard About panel and
//! bringing every window to the front.

use objc2::MainThreadMarker;
use objc2_app_kit::NSApplication;

/// Shows the standard About panel: the app's name, icon and version from its bundle.
pub(crate) fn show_about_panel() {
    let Some(main_thread) = MainThreadMarker::new() else { return };
    NSApplication::sharedApplication(main_thread).orderFrontStandardAboutPanel(None);
}

/// Brings every window of the app to the front, in their order.
pub(crate) fn bring_all_to_front() {
    let Some(main_thread) = MainThreadMarker::new() else { return };
    NSApplication::sharedApplication(main_thread).arrangeInFront(None);
}
