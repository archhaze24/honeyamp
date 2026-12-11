use std::cell::Cell;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WAIT_OBJECT_0, WAIT_TIMEOUT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::StationsAndDesktops::{
    GetProcessWindowStation, GetUserObjectInformationW, UOI_FLAGS, USEROBJECTFLAGS,
};
use windows_sys::Win32::System::Threading::{CreateEventW, GetCurrentThreadId, SetEvent};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DBT_DEVICEARRIVAL, DBT_DEVICEREMOVECOMPLETE, DBT_DEVTYP_VOLUME, DEV_BROADCAST_HDR, DefWindowProcW,
    DestroyWindow, DispatchMessageW, MSG, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, PM_REMOVE, PeekMessageW,
    PostQuitMessage, QS_ALLINPUT, RegisterClassW, UnregisterClassW, WM_CLOSE, WM_DEVICECHANGE, WM_QUIT, WNDCLASSW,
    WS_POPUP, WSF_VISIBLE,
};

// The watch thread owns the only notification window on its message queue.
thread_local! {
    static VOLUME_CHANGED: Cell<bool> = const { Cell::new(false) };
}

pub(super) fn stop_event() -> Option<OwnedHandle> {
    // SAFETY: creates an unnamed, nonsignaled manual-reset event with default security.
    let event = unsafe { CreateEventW(null(), 1, 0, null()) };
    if event.is_null() {
        return None;
    }
    // SAFETY: the successful call returned a new owned handle.
    Some(unsafe { OwnedHandle::from_raw_handle(event) })
}

pub(super) fn signal_stop(event: &OwnedHandle) {
    // SAFETY: the caller holds the event handle from `stop_event` for this call.
    unsafe { SetEvent(event.as_raw_handle()) };
}

pub(super) struct Notifications {
    window: HWND,
    instance: HINSTANCE,
    class: u16,
}

impl Notifications {
    pub(super) fn open() -> Option<Self> {
        if !interactive_session() {
            return None;
        }
        // SAFETY: gets the executable's borrowed module handle and this thread's ID.
        let (instance, thread_id) = unsafe { (GetModuleHandleW(null()), GetCurrentThreadId()) };
        if instance.is_null() {
            return None;
        }
        // Separate classes let multiple watchers register and unregister independently.
        let name: Vec<_> = format!("HoneyampMountWatcher.{thread_id}\0").encode_utf16().collect();
        let class = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            lpszClassName: name.as_ptr(),
            ..Default::default()
        };
        // SAFETY: the class definition and its terminated name are valid for the call.
        let class = unsafe { RegisterClassW(&class) };
        if class == 0 {
            return None;
        }

        let mut notifications = Self { window: null_mut(), instance, class };
        VOLUME_CHANGED.set(false);
        // Volume broadcasts go to top-level windows. A hidden popup with no parent
        // receives them without calling RegisterDeviceNotification.
        // SAFETY: the class atom was registered with this instance. No window data is passed.
        notifications.window = unsafe {
            CreateWindowExW(
                0,
                notifications.class_name(),
                null(),
                WS_POPUP,
                0,
                0,
                0,
                0,
                null_mut(),
                null_mut(),
                instance,
                null(),
            )
        };
        if notifications.window.is_null() {
            return None;
        }
        Some(notifications)
    }

    fn class_name(&self) -> *const u16 {
        // Win32 accepts a class atom in the low word in place of a name pointer.
        usize::from(self.class) as *const u16
    }

    /// Reports a volume change, a timeout, or `None` when stopped or the message loop fails.
    pub(super) fn wait(&self, stop: &OwnedHandle, timeout: Duration) -> Option<bool> {
        let stop = stop.as_raw_handle();
        let deadline = Instant::now() + timeout;
        loop {
            if VOLUME_CHANGED.take() {
                return Some(true);
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Some(false);
            }
            let millis = u32::try_from(remaining.as_nanos().div_ceil(1_000_000)).unwrap_or(u32::MAX - 1);
            // SAFETY: waits on one valid event handle and this thread's own message queue.
            let ready = unsafe { MsgWaitForMultipleObjectsEx(1, &stop, millis, QS_ALLINPUT, MWMO_INPUTAVAILABLE) };
            if ready == WAIT_TIMEOUT {
                return Some(false);
            }
            if ready != WAIT_OBJECT_0 + 1 {
                // The stop event was signaled, or the wait failed.
                return None;
            }

            let mut message = MSG::default();
            // SAFETY: the message buffer is writable. PeekMessage also dispatches sent
            // broadcasts even if it returns zero because there is no queued message.
            if unsafe { PeekMessageW(&mut message, null_mut(), 0, 0, PM_REMOVE) } != 0 {
                if message.message == WM_QUIT {
                    return None;
                }
                // SAFETY: dispatches the message just retrieved from this thread's queue.
                unsafe { DispatchMessageW(&message) };
            }
        }
    }
}

impl Drop for Notifications {
    fn drop(&mut self) {
        // SAFETY: destroys the window on its creating thread, then unregisters its class.
        unsafe {
            if !self.window.is_null() {
                DestroyWindow(self.window);
            }
            UnregisterClassW(self.class_name(), self.instance);
        }
    }
}

fn interactive_session() -> bool {
    // SAFETY: borrows the process's window station handle.
    let station = unsafe { GetProcessWindowStation() };
    if station.is_null() {
        return false;
    }
    let mut flags = USEROBJECTFLAGS::default();
    // SAFETY: UOI_FLAGS writes a USEROBJECTFLAGS into the supplied buffer.
    let result = unsafe {
        GetUserObjectInformationW(
            station,
            UOI_FLAGS,
            (&raw mut flags).cast(),
            size_of::<USEROBJECTFLAGS>() as u32,
            null_mut(),
        )
    };
    result != 0 && flags.dwFlags & WSF_VISIBLE as u32 != 0
}

unsafe extern "system" fn window_proc(window: HWND, message: u32, event: WPARAM, data: LPARAM) -> LRESULT {
    if message == WM_CLOSE {
        // SAFETY: asks our watch thread to leave the message loop. It owns window teardown.
        unsafe { PostQuitMessage(0) };
        return 0;
    }
    // SAFETY: for the applicable system messages Win32 supplies a device broadcast header.
    if message == WM_DEVICECHANGE && unsafe { is_volume_change(event, data) } {
        VOLUME_CHANGED.set(true);
        return 1;
    }
    // SAFETY: forwards the original window procedure arguments to default processing.
    unsafe { DefWindowProcW(window, message, event, data) }
}

/// A nonzero `data` for an arrival or completed removal must point to a broadcast header.
unsafe fn is_volume_change(event: WPARAM, data: LPARAM) -> bool {
    if (event != DBT_DEVICEARRIVAL as WPARAM && event != DBT_DEVICEREMOVECOMPLETE as WPARAM) || data == 0 {
        return false;
    }
    // SAFETY: the caller supplies the header for these two events.
    unsafe { (*(data as *const DEV_BROADCAST_HDR)).dbch_devicetype == DBT_DEVTYP_VOLUME }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        DBT_DEVICEREMOVEPENDING, DBT_DEVTYP_PORT, DEV_BROADCAST_VOLUME, PostMessageW, SendMessageW,
    };

    #[test]
    fn only_volume_arrivals_and_completed_removals_count() {
        let volume = DEV_BROADCAST_HDR { dbch_devicetype: DBT_DEVTYP_VOLUME, ..Default::default() };
        let port = DEV_BROADCAST_HDR { dbch_devicetype: DBT_DEVTYP_PORT, ..Default::default() };
        // SAFETY: each nonzero data parameter points to a live broadcast header.
        unsafe {
            assert!(is_volume_change(DBT_DEVICEARRIVAL as WPARAM, (&raw const volume) as LPARAM));
            assert!(is_volume_change(DBT_DEVICEREMOVECOMPLETE as WPARAM, (&raw const volume) as LPARAM));
            assert!(!is_volume_change(DBT_DEVICEREMOVEPENDING as WPARAM, (&raw const volume) as LPARAM));
            assert!(!is_volume_change(DBT_DEVICEARRIVAL as WPARAM, (&raw const port) as LPARAM));
            assert!(!is_volume_change(DBT_DEVICEARRIVAL as WPARAM, 0));
        }
    }

    #[test]
    fn a_window_reports_a_volume_message_and_quits_on_close() {
        if !interactive_session() {
            return;
        }
        let window = Notifications::open().expect("create a hidden notification window");
        let stop = stop_event().expect("create a stop event");
        let volume = DEV_BROADCAST_VOLUME {
            dbcv_size: size_of::<DEV_BROADCAST_VOLUME>() as u32,
            dbcv_devicetype: DBT_DEVTYP_VOLUME,
            dbcv_unitmask: 1,
            ..Default::default()
        };
        // SAFETY: the window is owned by this thread, and SendMessage returns before
        // the volume payload goes out of scope.
        unsafe {
            SendMessageW(window.window, WM_DEVICECHANGE, DBT_DEVICEARRIVAL as WPARAM, (&raw const volume) as LPARAM);
        }
        assert_eq!(window.wait(&stop, Duration::from_secs(1)), Some(true));

        // SAFETY: posts a close request with no payload to our own live window.
        assert_ne!(unsafe { PostMessageW(window.window, WM_CLOSE, 0, 0) }, 0);
        while let Some(changed) = window.wait(&stop, Duration::from_secs(1)) {
            assert!(changed, "the posted close request should end the wait");
        }
    }
}
