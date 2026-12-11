//! File references on the Windows clipboard.

use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::ptr::{copy_nonoverlapping, null_mut};

use windows_sys::Win32::Foundation::{GetLastError, GlobalFree, HGLOBAL, HWND, NO_ERROR};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardSequenceNumber, OpenClipboard, RegisterClipboardFormatW,
    SetClipboardData,
};
use windows_sys::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows_sys::Win32::System::Ole::{CF_HDROP, DROPEFFECT_COPY};
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::Shell::{CFSTR_PREFERREDDROPEFFECT, DROPFILES};
use windows_sys::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;

use super::chrome::hwnd;

/// Reads the change sequence number when it is available to this process.
pub(crate) fn generation() -> Option<u64> {
    // SAFETY: reads the clipboard sequence number for the current window station.
    let generation = unsafe { GetClipboardSequenceNumber() };
    (generation != 0).then_some(u64::from(generation))
}

/// Publishes a file for Explorer and other apps to copy. Call on the window's thread.
pub(crate) fn write_file(path: &Path, window: &gpui::Window, expected: Option<u64>) -> Result<(), String> {
    let hwnd = hwnd(window).ok_or("the clipboard needs a live Win32 window")?;
    // SAFETY: the HWND came from the live window; we only need its thread ID.
    if unsafe { GetWindowThreadProcessId(hwnd, null_mut()) != GetCurrentThreadId() } {
        return Err("the clipboard must be written on the window thread".into());
    }

    let path = std::path::absolute(path).map_err(|error| format!("invalid clipboard file path: {error}"))?;
    let files = file_list(&path)?;
    let header_size = size_of::<DROPFILES>();
    let header = DROPFILES { pFiles: header_size as u32, fWide: 1, ..Default::default() };
    let drop_files = GlobalMemory::new(header_size + size_of_val(files.as_slice()), |bytes| {
        // SAFETY: the allocation holds the header and the whole list. The header
        // size is a multiple of the alignment of the UTF-16 code units.
        unsafe {
            bytes.cast::<DROPFILES>().write(header);
            copy_nonoverlapping(files.as_ptr(), bytes.add(header_size).cast(), files.len());
        }
    })?;
    // SAFETY: CFSTR_PREFERREDDROPEFFECT is a static NUL-terminated wide string.
    let preferred_effect = unsafe { RegisterClipboardFormatW(CFSTR_PREFERREDDROPEFFECT) };
    if preferred_effect == 0 {
        return Err(last_error("cannot register the clipboard copy effect"));
    }
    let copy_effect = GlobalMemory::new(size_of::<u32>(), |bytes| {
        // SAFETY: GlobalAlloc provides 8-byte alignment and enough room for the DWORD.
        unsafe { bytes.cast::<u32>().write(DROPEFFECT_COPY) };
    })?;

    // Complete registration and both allocations before replacing existing contents.
    let clipboard = Clipboard::open(hwnd)?;
    if expected.is_some_and(|count| generation() != Some(count)) {
        return Err("the clipboard changed while making the ZIP".into());
    }
    clipboard.empty()?;
    clipboard.set(preferred_effect, copy_effect)?;
    if let Err(error) = clipboard.set(u32::from(CF_HDROP), drop_files) {
        // Discard the copy effect if the file list could not be published.
        let _ = clipboard.empty();
        return Err(error);
    }
    Ok(())
}

fn file_list(path: &Path) -> Result<Vec<u16>, String> {
    let mut list: Vec<u16> = path.as_os_str().encode_wide().collect();
    if list.contains(&0) {
        return Err("the clipboard file path contains a NUL".into());
    }
    // One NUL ends the filename and the second ends the list.
    list.extend_from_slice(&[0, 0]);
    Ok(list)
}

struct GlobalMemory(HGLOBAL);

impl GlobalMemory {
    fn new(size: usize, initialize: impl FnOnce(*mut u8)) -> Result<Self, String> {
        // SAFETY: allocates a movable block that this object frees unless handed to the system.
        let handle = unsafe { GlobalAlloc(GMEM_MOVEABLE, size) };
        if handle.is_null() {
            return Err(last_error("cannot allocate clipboard data"));
        }
        let memory = Self(handle);
        // SAFETY: the handle is live and exclusively owned by `memory`.
        let bytes = unsafe { GlobalLock(handle) };
        if bytes.is_null() {
            return Err(last_error("cannot lock clipboard data"));
        }
        initialize(bytes.cast());
        // SAFETY: balances the successful lock above. Zero with NO_ERROR means unlocked.
        if unsafe { GlobalUnlock(handle) == 0 && GetLastError() != NO_ERROR } {
            return Err(last_error("cannot unlock clipboard data"));
        }
        Ok(memory)
    }
}

impl Drop for GlobalMemory {
    fn drop(&mut self) {
        // SAFETY: the handle is still owned by this object.
        unsafe { GlobalFree(self.0) };
    }
}

struct Clipboard;

impl Clipboard {
    fn open(hwnd: HWND) -> Result<Self, String> {
        // SAFETY: the HWND belongs to the calling thread. If another app has the
        // clipboard open, return immediately to the event loop.
        if unsafe { OpenClipboard(hwnd) } == 0 {
            return Err(last_error("cannot open the clipboard"));
        }
        Ok(Self)
    }

    fn empty(&self) -> Result<(), String> {
        // SAFETY: the clipboard is open on this thread while this guard exists.
        if unsafe { EmptyClipboard() } == 0 {
            return Err(last_error("cannot clear the clipboard"));
        }
        Ok(())
    }

    fn set(&self, format: u32, memory: GlobalMemory) -> Result<(), String> {
        // SAFETY: the clipboard is open and owned by the window after EmptyClipboard.
        // `memory` is an unlocked movable block with data for this format.
        if unsafe { SetClipboardData(format, memory.0) }.is_null() {
            return Err(last_error("cannot publish clipboard data"));
        }
        std::mem::forget(memory);
        Ok(())
    }
}

impl Drop for Clipboard {
    fn drop(&mut self) {
        // SAFETY: balances a successful OpenClipboard on the same thread.
        unsafe { CloseClipboard() };
    }
}

fn last_error(message: &str) -> String {
    format!("{message}: {}", io::Error::last_os_error())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_list_keeps_unicode_and_ends_with_two_nuls() {
        let list = file_list(Path::new(r"C:\temp\音楽 🎵.flac")).unwrap();
        assert_eq!(list, r"C:\temp\音楽 🎵.flac".encode_utf16().chain([0, 0]).collect::<Vec<_>>());
    }

    #[test]
    fn file_list_rejects_embedded_nuls() {
        assert!(file_list(Path::new("C:\\bad\0path.flac")).is_err());
    }
}
