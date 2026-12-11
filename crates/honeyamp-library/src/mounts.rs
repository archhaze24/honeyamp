//! Telling when drives come and go.
//!
//! [`watch_mounts`] calls back on a thread of its own whenever the system mounts or
//! unmounts a file system: an external drive plugged in or ejected, a network share
//! connected or lost. It asks the operating system to be told, so it costs nothing while
//! nothing happens:
//!
//! - On Linux it waits with `poll(2)` on `/proc/self/mountinfo`, which the kernel marks
//!   (`POLLPRI`) whenever the mount table changes.
//! - On macOS it waits on a `kqueue` for file system events (`EVFILT_FS`), which the
//!   kernel sends when a volume is mounted or unmounted, the same events Disk
//!   Arbitration and the Finder learn of.
//! - On Windows it listens for volume broadcasts on a hidden window, or checks the
//!   drive letters twice a second if the window cannot receive notifications. It also
//!   calls back every [`FALLBACK_INTERVAL`] for changes such as a network share reconnecting.
//! - Elsewhere it calls back every [`FALLBACK_INTERVAL`], so that a caller still finds
//!   out, a little later.
//!
//! A burst of changes (a drive with several partitions, a desktop mounting its trash
//! folders) is reported once it has been quiet for [`QUIET`]. The callback only says
//! that something may have changed: look at the folders of interest then
//! ([`available_roots`](crate::available_roots) does it for the library).

use std::io;
use std::thread::{self, JoinHandle};
use std::time::Duration;

/// How long the mount table must stay unchanged before a burst of changes is reported.
pub const QUIET: Duration = Duration::from_millis(300);
/// The longest a burst that does not end delays the report.
pub const MAX_DELAY: Duration = Duration::from_secs(2);
/// How often the callback is called where the system tells nothing.
pub const FALLBACK_INTERVAL: Duration = Duration::from_secs(5);

/// A running watch. Dropping it stops the thread and waits for it, unless dropped from
/// its own callback.
pub struct MountWatcher {
    stop: Option<imp::Stop>,
    thread: Option<JoinHandle<()>>,
}

impl std::fmt::Debug for MountWatcher {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MountWatcher").finish_non_exhaustive()
    }
}

impl Drop for MountWatcher {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            stop.signal();
        }
        if let Some(thread) = self.thread.take()
            && thread.thread().id() != thread::current().id()
        {
            let _ = thread.join();
        }
    }
}

/// Calls `on_change` on a thread of its own after the system mounted or unmounted a
/// file system (see the [module](self) for how it finds out).
///
/// # Errors
///
/// When the system's notification cannot be set up, or the thread cannot be started.
pub fn watch_mounts(on_change: impl FnMut() + Send + 'static) -> io::Result<MountWatcher> {
    let (waiter, stop) = imp::open()?;
    let thread = thread::Builder::new().name("ha-mounts".into()).spawn(move || waiter.run(on_change))?;
    Ok(MountWatcher { stop: Some(stop), thread: Some(thread) })
}

/// Waits out the rest of a burst: `wait(timeout)` waits at most `timeout` for the next
/// change and says whether one came (`Some(true)`), the time ran out (`Some(false)`) or
/// the watch was stopped (`None`). Returns `false` when stopped.
#[cfg(any(target_os = "linux", target_os = "macos", windows))]
fn settle(mut wait: impl FnMut(Duration) -> Option<bool>) -> bool {
    let started = std::time::Instant::now();
    loop {
        let left = MAX_DELAY.saturating_sub(started.elapsed());
        if left.is_zero() {
            return true;
        }
        match wait(QUIET.min(left)) {
            Some(true) => {}
            Some(false) => return true,
            None => return false,
        }
    }
}

/// Milliseconds for a system call's timeout.
#[cfg(target_os = "linux")]
fn millis(duration: Duration) -> i32 {
    i32::try_from(duration.as_millis()).unwrap_or(i32::MAX)
}

#[cfg(target_os = "linux")]
mod imp {
    use std::fs::File;
    use std::io;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::sync::Arc;
    use std::time::Duration;

    /// The mount table, and the event that stops the wait.
    pub(super) struct Waiter {
        mounts: File,
        stop: Arc<OwnedFd>,
    }

    /// Stops a [`Waiter`].
    pub(super) struct Stop(Arc<OwnedFd>);

    pub(super) fn open() -> io::Result<(Waiter, Stop)> {
        let mounts = File::open("/proc/self/mountinfo")?;
        // SAFETY: creates a new file descriptor, checked below; no pointers.
        let fd = unsafe { libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `fd` was just created and is owned by nothing else.
        let stop = Arc::new(unsafe { OwnedFd::from_raw_fd(fd) });
        Ok((Waiter { mounts, stop: stop.clone() }, Stop(stop)))
    }

    impl Stop {
        pub(super) fn signal(self) {
            let one: u64 = 1;
            // SAFETY: writes eight bytes from a local into an eventfd this value owns a
            // reference to. A failure (the counter full) still leaves it readable.
            unsafe {
                let _ = libc::write(self.0.as_raw_fd(), (&raw const one).cast(), 8);
            }
        }
    }

    /// What one wait saw.
    enum Woke {
        Changed,
        TimedOut,
        Stopped,
    }

    impl Waiter {
        /// Waits at most `timeout` (`None`: for ever).
        fn wait(&self, timeout: Option<Duration>) -> io::Result<Woke> {
            let mut fds = [
                libc::pollfd { fd: self.mounts.as_raw_fd(), events: libc::POLLPRI, revents: 0 },
                libc::pollfd { fd: self.stop.as_raw_fd(), events: libc::POLLIN, revents: 0 },
            ];
            let timeout = timeout.map_or(-1, super::millis);
            loop {
                // SAFETY: `fds` is a valid array of two pollfd structs for the call.
                let ready = unsafe { libc::poll(fds.as_mut_ptr(), 2, timeout) };
                if ready < 0 {
                    let error = io::Error::last_os_error();
                    if error.kind() == io::ErrorKind::Interrupted {
                        continue;
                    }
                    return Err(error);
                }
                if fds[1].revents != 0 {
                    return Ok(Woke::Stopped);
                }
                // The kernel resets the mark as it reports it: nothing needs to be read.
                if fds[0].revents & (libc::POLLPRI | libc::POLLERR) != 0 {
                    return Ok(Woke::Changed);
                }
                return Ok(Woke::TimedOut);
            }
        }

        pub(super) fn run(self, mut on_change: impl FnMut()) {
            loop {
                match self.wait(None) {
                    Ok(Woke::Changed) => {}
                    Ok(Woke::TimedOut) => continue,
                    Ok(Woke::Stopped) | Err(_) => return,
                }
                let settled = super::settle(|timeout| match self.wait(Some(timeout)) {
                    Ok(Woke::Changed) => Some(true),
                    Ok(Woke::TimedOut) => Some(false),
                    Ok(Woke::Stopped) | Err(_) => None,
                });
                if !settled {
                    return;
                }
                on_change();
            }
        }
    }
}

#[cfg(target_os = "macos")]
mod imp {
    use std::io;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::sync::Arc;
    use std::time::Duration;

    // Kinds of file system events, from `<sys/mount.h>`.
    /// A file system did not answer (a network share lost).
    const VQ_NOTRESP: u32 = 0x0001;
    /// A file system was mounted.
    const VQ_MOUNT: u32 = 0x0008;
    /// A file system was unmounted.
    const VQ_UNMOUNT: u32 = 0x0010;
    /// A file system is dead and must be unmounted.
    const VQ_DEAD: u32 = 0x0020;
    /// A mounted file system changed its options.
    const VQ_UPDATE: u32 = 0x0100;
    /// The events that can make a folder appear or disappear.
    const CHANGES: u32 = VQ_NOTRESP | VQ_MOUNT | VQ_UNMOUNT | VQ_DEAD | VQ_UPDATE;
    /// The identifier of the user event that stops the wait.
    const STOP_EVENT: usize = 1;

    /// The kernel queue the events arrive on.
    pub(super) struct Waiter {
        queue: Arc<OwnedFd>,
    }

    /// Stops a [`Waiter`].
    pub(super) struct Stop(Arc<OwnedFd>);

    fn event(ident: usize, filter: i16, flags: u16, fflags: u32) -> libc::kevent {
        libc::kevent { ident, filter, flags, fflags, data: 0, udata: std::ptr::null_mut() }
    }

    pub(super) fn open() -> io::Result<(Waiter, Stop)> {
        // SAFETY: creates a new file descriptor, checked below; no pointers.
        let fd = unsafe { libc::kqueue() };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `fd` was just created and is owned by nothing else.
        let queue = Arc::new(unsafe { OwnedFd::from_raw_fd(fd) });
        let changes = [
            event(0, libc::EVFILT_FS, libc::EV_ADD | libc::EV_CLEAR, 0),
            event(STOP_EVENT, libc::EVFILT_USER, libc::EV_ADD | libc::EV_CLEAR, 0),
        ];
        // SAFETY: registers the two events of a local array; no events are read back.
        let result =
            unsafe { libc::kevent(queue.as_raw_fd(), changes.as_ptr(), 2, std::ptr::null_mut(), 0, std::ptr::null()) };
        if result < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok((Waiter { queue: queue.clone() }, Stop(queue)))
    }

    impl Stop {
        pub(super) fn signal(self) {
            let trigger = [event(STOP_EVENT, libc::EVFILT_USER, 0, libc::NOTE_TRIGGER)];
            // SAFETY: triggers the user event registered in `open`; no events are read.
            unsafe {
                let _ =
                    libc::kevent(self.0.as_raw_fd(), trigger.as_ptr(), 1, std::ptr::null_mut(), 0, std::ptr::null());
            }
        }
    }

    /// What one wait saw.
    enum Woke {
        Changed,
        TimedOut,
        Stopped,
    }

    impl Waiter {
        /// Waits at most `timeout` (`None`: for ever).
        fn wait(&self, timeout: Option<Duration>) -> io::Result<Woke> {
            let limit = timeout.map(|timeout| libc::timespec {
                tv_sec: libc::time_t::try_from(timeout.as_secs()).unwrap_or(libc::time_t::MAX),
                tv_nsec: libc::c_long::from(timeout.subsec_nanos()),
            });
            let limit_ptr = limit.as_ref().map_or(std::ptr::null(), std::ptr::from_ref);
            let mut events = [event(0, 0, 0, 0); 8];
            loop {
                // SAFETY: reads at most eight events into a local array of that size.
                let count = unsafe {
                    libc::kevent(self.queue.as_raw_fd(), std::ptr::null(), 0, events.as_mut_ptr(), 8, limit_ptr)
                };
                if count < 0 {
                    let error = io::Error::last_os_error();
                    if error.kind() == io::ErrorKind::Interrupted {
                        continue;
                    }
                    return Err(error);
                }
                let seen = &events[..usize::try_from(count).unwrap_or(0)];
                if seen.iter().any(|event| event.filter == libc::EVFILT_USER) {
                    return Ok(Woke::Stopped);
                }
                if seen.iter().any(|event| event.filter == libc::EVFILT_FS && event.fflags & CHANGES != 0) {
                    return Ok(Woke::Changed);
                }
                if count == 0 {
                    return Ok(Woke::TimedOut);
                }
                // Events of no interest (free space, say): wait on, for the same time
                // again at most.
            }
        }

        pub(super) fn run(self, mut on_change: impl FnMut()) {
            loop {
                match self.wait(None) {
                    Ok(Woke::Changed) => {}
                    Ok(Woke::TimedOut) => continue,
                    Ok(Woke::Stopped) | Err(_) => return,
                }
                let settled = super::settle(|timeout| match self.wait(Some(timeout)) {
                    Ok(Woke::Changed) => Some(true),
                    Ok(Woke::TimedOut) => Some(false),
                    Ok(Woke::Stopped) | Err(_) => None,
                });
                if !settled {
                    return;
                }
                on_change();
            }
        }
    }
}

#[cfg(windows)]
mod windows;

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
mod imp {
    use std::io;
    use std::sync::{Arc, Condvar, Mutex, PoisonError};
    use std::time::Duration;

    use super::FALLBACK_INTERVAL;

    /// A flag set when the watch stops, with the means to wake the thread.
    struct Signal {
        stopped: Mutex<bool>,
        wake: Condvar,
        #[cfg(windows)]
        event: Option<std::os::windows::io::OwnedHandle>,
    }

    pub(super) struct Waiter(Arc<Signal>);

    /// Stops a [`Waiter`].
    pub(super) struct Stop(Arc<Signal>);

    pub(super) fn open() -> io::Result<(Waiter, Stop)> {
        let signal = Arc::new(Signal {
            stopped: Mutex::new(false),
            wake: Condvar::new(),
            #[cfg(windows)]
            event: super::windows::stop_event(),
        });
        Ok((Waiter(signal.clone()), Stop(signal)))
    }

    impl Stop {
        pub(super) fn signal(self) {
            *self.0.stopped.lock().unwrap_or_else(PoisonError::into_inner) = true;
            self.0.wake.notify_all();
            #[cfg(windows)]
            if let Some(event) = &self.0.event {
                super::windows::signal_stop(event);
            }
        }
    }

    impl Waiter {
        pub(super) fn run(self, mut on_change: impl FnMut()) {
            let Signal { stopped, wake, .. } = &*self.0;
            #[cfg(windows)]
            if let Some(event) = &self.0.event
                && let Some(window) = super::windows::Notifications::open()
            {
                while let Some(changed) = window.wait(event, FALLBACK_INTERVAL) {
                    if changed && !super::settle(|timeout| window.wait(event, timeout)) {
                        break;
                    }
                    if *stopped.lock().unwrap_or_else(PoisonError::into_inner) {
                        return;
                    }
                    on_change();
                }
            }
            let mut drives = drive_letters();
            let mut since_call = Duration::ZERO;
            let mut guard = stopped.lock().unwrap_or_else(PoisonError::into_inner);
            while !*guard {
                let (next, _) = wake.wait_timeout(guard, LOOK_INTERVAL).unwrap_or_else(PoisonError::into_inner);
                guard = next;
                if *guard {
                    return;
                }
                since_call += LOOK_INTERVAL;
                let now = drive_letters();
                if now == drives && since_call < FALLBACK_INTERVAL {
                    continue;
                }
                drives = now;
                since_call = Duration::ZERO;
                drop(guard);
                on_change();
                guard = stopped.lock().unwrap_or_else(PoisonError::into_inner);
            }
        }
    }

    /// How often the drive letters are looked at: a plain call that reads a mask.
    #[cfg(windows)]
    const LOOK_INTERVAL: Duration = Duration::from_millis(500);
    #[cfg(not(windows))]
    const LOOK_INTERVAL: Duration = FALLBACK_INTERVAL;

    /// The drive letters in use (Windows): a drive plugged in or ejected adds or takes
    /// away one, so it is noticed within [`LOOK_INTERVAL`]. A change that keeps the
    /// letters (a share reconnected) waits for [`FALLBACK_INTERVAL`].
    #[cfg(windows)]
    fn drive_letters() -> u32 {
        // SAFETY: no arguments; returns a bit mask, 0 on failure.
        unsafe { windows_sys::Win32::Storage::FileSystem::GetLogicalDrives() }
    }
    #[cfg(not(windows))]
    fn drive_letters() -> u32 {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn a_watch_starts_and_stops_at_once() {
        let started = Instant::now();
        let watcher = watch_mounts(|| {}).expect("the watch starts");
        thread::sleep(Duration::from_millis(20));
        drop(watcher);
        assert!(started.elapsed() < Duration::from_secs(2), "{:?}", started.elapsed());
    }

    #[cfg(any(target_os = "linux", target_os = "macos", windows))]
    #[test]
    fn a_burst_is_reported_once_it_is_quiet_or_too_long() {
        // Two more changes, then quiet: reported.
        let mut waits = [Some(true), Some(true), Some(false)].into_iter();
        assert!(settle(|_| waits.next().flatten()));
        // Stopped in the middle: not reported.
        let mut waits = [Some(true), None].into_iter();
        assert!(!settle(|_| waits.next().flatten()));
        // Changes that never end: reported after the longest delay.
        let started = Instant::now();
        assert!(settle(|timeout| {
            thread::sleep(timeout.min(Duration::from_millis(50)));
            Some(true)
        }));
        assert!(started.elapsed() >= MAX_DELAY);
    }
}
