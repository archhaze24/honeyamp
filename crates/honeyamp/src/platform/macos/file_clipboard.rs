//! File references on the AppKit pasteboard.

use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::ptr::NonNull;

use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2_app_kit::NSPasteboard;
use objc2_foundation::{NSArray, NSURL};

/// Reads the pasteboard change count on the main thread.
pub(crate) fn generation() -> Option<u64> {
    MainThreadMarker::new()?;
    Some(NSPasteboard::generalPasteboard().changeCount() as u64)
}

/// Writes a file URL that Finder and other apps can paste. Call on the main thread.
pub(crate) fn write_file(path: &Path, _window: &gpui::Window, expected: Option<u64>) -> Result<(), String> {
    MainThreadMarker::new().ok_or("the pasteboard must be written on the main thread")?;
    let url = file_url(path)?;
    let objects = NSArray::from_slice(&[ProtocolObject::from_ref(&*url)]);
    let pasteboard = NSPasteboard::generalPasteboard();
    if expected.is_some_and(|count| pasteboard.changeCount() as u64 != count) {
        return Err("the pasteboard changed while making the ZIP".into());
    }
    pasteboard.clearContents();
    if !pasteboard.writeObjects(&objects) {
        return Err("the pasteboard did not accept the file URL".into());
    }
    Ok(())
}

fn file_url(path: &Path) -> Result<Retained<NSURL>, String> {
    let path = std::path::absolute(path).map_err(|error| format!("invalid clipboard file path: {error}"))?;
    let path = CString::new(path.as_os_str().as_bytes()).map_err(|_| "the clipboard file path contains a NUL")?;
    // SAFETY: the C string is NUL-terminated and lives through the call.
    Ok(unsafe {
        NSURL::fileURLWithFileSystemRepresentation_isDirectory_relativeToURL(
            NonNull::from(path.as_c_str()).cast(),
            false,
            None,
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_url_preserves_the_path() {
        let url = file_url(Path::new("/tmp/музыка #100%.flac")).unwrap();
        assert!(url.isFileURL());
        assert_eq!(url.path().unwrap().to_string(), "/tmp/музыка #100%.flac");
    }
}
