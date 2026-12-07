//! Whether the Mac runs on mains power or on its battery, from IOKit's power sources,
//! and a notification when that changes.

use std::ffi::c_void;
use std::sync::OnceLock;

use objc2_foundation::NSString;

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    /// A snapshot of the power sources, owned by the caller (`CFTypeRef`, or null).
    fn IOPSCopyPowerSourcesInfo() -> *const c_void;
    /// The source the snapshot draws from (`CFStringRef` owned by the snapshot, or
    /// null): `"AC Power"`, `"Battery Power"` or `"UPS Power"`.
    fn IOPSGetProvidingPowerSourceType(snapshot: *const c_void) -> *const c_void;
    /// A run loop source that calls `callback` whenever a power source changes
    /// (`CFRunLoopSourceRef` owned by the caller, or null).
    fn IOPSNotificationCreateRunLoopSource(
        callback: extern "C" fn(context: *mut c_void),
        context: *mut c_void,
    ) -> *mut c_void;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(object: *const c_void);
    fn CFRunLoopGetMain() -> *mut c_void;
    fn CFRunLoopAddSource(run_loop: *mut c_void, source: *mut c_void, mode: *const c_void);
    static kCFRunLoopCommonModes: *const c_void;
}

/// Where the power comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Providing {
    /// Mains power, or an uninterruptible power supply.
    Ac,
    /// The battery.
    Battery,
}

/// Where the power comes from now, or `None` when IOKit does not say.
pub(crate) fn providing() -> Option<Providing> {
    // SAFETY: the snapshot is released once, after the string it owns has been read.
    // The string is a `CFString`, toll-free bridged to `NSString`.
    unsafe {
        let snapshot = IOPSCopyPowerSourcesInfo();
        if snapshot.is_null() {
            return None;
        }
        let kind = IOPSGetProvidingPowerSourceType(snapshot);
        let name = (!kind.is_null()).then(|| (*kind.cast::<NSString>()).to_string());
        CFRelease(snapshot);
        match name?.as_str() {
            "AC Power" | "UPS Power" => Some(Providing::Ac),
            "Battery Power" => Some(Providing::Battery),
            _ => None,
        }
    }
}

/// Where the notifications go: one sender for the life of the process.
static CHANGES: OnceLock<async_channel::Sender<()>> = OnceLock::new();

extern "C" fn changed(_: *mut c_void) {
    if let Some(changes) = CHANGES.get() {
        // A change not yet taken is enough: the receiver reads the state afresh.
        let _ = changes.try_send(());
    }
}

/// A receiver that gets a message whenever a power source changes, from the main run
/// loop; `None` when it cannot be set up or was set up already.
pub(crate) fn watch() -> Option<async_channel::Receiver<()>> {
    let (sender, receiver) = async_channel::bounded(1);
    CHANGES.set(sender).ok()?;
    // SAFETY: the source is added to the main run loop, which keeps it; it is never
    // removed, so it is not released either. The callback only touches a static.
    unsafe {
        let source = IOPSNotificationCreateRunLoopSource(changed, std::ptr::null_mut());
        if source.is_null() {
            return None;
        }
        CFRunLoopAddSource(CFRunLoopGetMain(), source, kCFRunLoopCommonModes);
    }
    Some(receiver)
}
