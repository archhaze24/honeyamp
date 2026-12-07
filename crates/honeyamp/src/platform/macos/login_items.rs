//! What the system makes of honeyamp's login item: `SMAppService`'s status of a launch
//! agent in `~/Library/LaunchAgents` (macOS 13 and later), which says whether the user
//! switched it off under Login Items in System Settings.

use std::path::Path;

use objc2::msg_send;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject};
use objc2_foundation::NSString;

// `SMAppService` lives in the ServiceManagement framework, which nothing else links.
#[link(name = "ServiceManagement", kind = "framework")]
unsafe extern "C" {}

/// `SMAppServiceStatus`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Status {
    /// Not known to the system yet (it learns of a new agent at the next login).
    NotRegistered,
    /// Allowed: it runs at login.
    Enabled,
    /// Switched off by the user, or not yet allowed.
    RequiresApproval,
    /// No such item.
    NotFound,
}

/// The status of the launch agent at `path`, or `None` before macOS 13.
pub(crate) fn legacy_status(path: &Path) -> Option<Status> {
    let service = AnyClass::get(c"SMAppService")?;
    let url_class = AnyClass::get(c"NSURL")?;
    let text = NSString::from_str(&path.to_string_lossy());
    // SAFETY: `fileURLWithPath:` takes an `NSString` and returns a new `NSURL`;
    // `statusForLegacyURL:` takes an `NSURL` and returns an `NSInteger`. Both exist
    // where the classes do, as checked above.
    let status: isize = unsafe {
        let url: Option<Retained<AnyObject>> = msg_send![url_class, fileURLWithPath: &*text];
        let url = url?;
        msg_send![service, statusForLegacyURL: &*url]
    };
    Some(match status {
        0 => Status::NotRegistered,
        1 => Status::Enabled,
        2 => Status::RequiresApproval,
        _ => Status::NotFound,
    })
}
