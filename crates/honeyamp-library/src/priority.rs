//! How much of the computer the cover workers take.
//!
//! Making the covers of a whole library (after a new root is added, say) keeps the
//! workers busy for minutes. That work must yield to the interface and the audio, so
//! the workers ask the system for a lower priority:
//!
//! - On macOS each request sets its thread's quality of service: background for work
//!   nothing on screen waits for (the system then runs it on the efficiency cores and
//!   slows its disk access), user-initiated for covers on screen.
//! - On Linux a worker lowers its own priority once (a nice value of
//!   [`LINUX_NICE`]): an ordinary user cannot raise it again, so covers on screen are
//!   made at that priority too. It only matters while the processor is busy, and
//!   then the interface should win anyway.
//! - On Windows a worker lowers its own thread priority once, to below normal.
//! - Elsewhere the workers run as they are.
//!
//! [`background_worker`] is for threads that do nothing anybody waits for at all, such
//! as building the caches of a whole library: the lowest priority for the processor,
//! and on Linux and Windows also for the disk.

/// The nice value of a cover worker on Linux: well below normal work, above idle.
#[cfg(target_os = "linux")]
const LINUX_NICE: libc::c_int = 10;

/// The nice value of a [`background_worker`] on Linux: the lowest there is.
#[cfg(target_os = "linux")]
const LINUX_NICE_LOWEST: libc::c_int = 19;

/// Gives the calling thread the lowest priority for work nobody waits for: on macOS the
/// background quality of service (the efficiency cores, throttled disk access), on Linux
/// the lowest nice value and the idle class of disk access, which reads only while no
/// other program does, on Windows the background mode of the thread (low priority for
/// the processor, the disk and memory). Elsewhere it does nothing. A failure leaves the
/// priority as it was. Call it once, first thing on the thread.
pub fn background_worker() {
    #[cfg(target_os = "windows")]
    {
        use windows_sys::Win32::System::Threading::{
            GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN,
        };
        // SAFETY: sets the priority of the calling thread through its pseudo handle.
        unsafe {
            let _ = SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN);
        }
    }
    #[cfg(target_os = "macos")]
    {
        // SAFETY: sets the quality of service of the calling thread; no pointers.
        unsafe {
            let _ = libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_BACKGROUND, 0);
        }
    }
    #[cfg(target_os = "linux")]
    {
        /// `IOPRIO_WHO_PROCESS`, which on Linux names a single thread by its id.
        const IOPRIO_WHO_PROCESS: libc::c_int = 1;
        /// `IOPRIO_CLASS_IDLE` in the class bits of an I/O priority.
        const IOPRIO_IDLE: libc::c_int = 3 << 13;
        // SAFETY: plain system calls on the calling thread, with no pointers. A thread's
        // nice value and I/O priority are its own on Linux.
        unsafe {
            let thread = libc::gettid();
            let _ = libc::setpriority(libc::PRIO_PROCESS, thread as libc::id_t, LINUX_NICE_LOWEST);
            let _ = libc::syscall(libc::SYS_ioprio_set, IOPRIO_WHO_PROCESS, thread, IOPRIO_IDLE);
        }
    }
}

/// Gives the calling thread the priority of a builder of the caches of the whole library:
/// with `fast` (on mains power) the utility quality of service on macOS, which runs on
/// every core but below the interface, on Linux a nice value of [`LINUX_NICE`] with
/// the lowest best-effort class of disk access, on Windows a thread priority below
/// normal outside the background mode; without it, [`background_worker`]. Call
/// it on the thread, again when `fast` changes. A failure leaves the priority as it was:
/// on Linux an ordinary user cannot lower a thread's nice value again, so a builder that
/// was slowed down stays at the lowest priority.
pub fn cache_builder(fast: bool) {
    if !fast {
        background_worker();
        return;
    }
    #[cfg(target_os = "windows")]
    {
        use windows_sys::Win32::System::Threading::{
            GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_END, THREAD_PRIORITY_BELOW_NORMAL,
        };
        // SAFETY: sets the priority of the calling thread through its pseudo handle.
        // Leaving the background mode fails, harmlessly, for a thread not in it; unlike
        // Linux, Windows lets a thread go back and forth.
        unsafe {
            let thread = GetCurrentThread();
            let _ = SetThreadPriority(thread, THREAD_MODE_BACKGROUND_END);
            let _ = SetThreadPriority(thread, THREAD_PRIORITY_BELOW_NORMAL);
        }
    }
    #[cfg(target_os = "macos")]
    {
        // SAFETY: sets the quality of service of the calling thread; no pointers.
        unsafe {
            let _ = libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_UTILITY, 0);
        }
    }
    #[cfg(target_os = "linux")]
    {
        /// `IOPRIO_WHO_PROCESS`, which on Linux names a single thread by its id.
        const IOPRIO_WHO_PROCESS: libc::c_int = 1;
        /// `IOPRIO_CLASS_BE` with its lowest level, 7.
        const IOPRIO_BEST_EFFORT_LOWEST: libc::c_int = (2 << 13) | 7;
        // SAFETY: plain system calls on the calling thread, with no pointers.
        unsafe {
            let thread = libc::gettid();
            let _ = libc::setpriority(libc::PRIO_PROCESS, thread as libc::id_t, LINUX_NICE);
            let _ = libc::syscall(libc::SYS_ioprio_set, IOPRIO_WHO_PROCESS, thread, IOPRIO_BEST_EFFORT_LOWEST);
        }
    }
}

/// Called once by each worker when it starts.
pub(crate) fn worker_started() {
    #[cfg(target_os = "windows")]
    {
        use windows_sys::Win32::System::Threading::{
            GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL,
        };
        // SAFETY: sets the priority of the calling thread through its pseudo handle. A
        // failure leaves the priority as it was, which is harmless.
        unsafe {
            let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
        }
    }
    #[cfg(target_os = "linux")]
    {
        // SAFETY: plain system calls on the calling thread, with no pointers. On Linux
        // a thread's nice value is its own, so this lowers only this worker. A
        // failure leaves the priority as it was, which is harmless.
        unsafe {
            let thread = libc::gettid();
            let _ = libc::setpriority(libc::PRIO_PROCESS, thread as libc::id_t, LINUX_NICE);
        }
    }
}

/// Called by a worker before each request: `urgent` for covers on screen.
pub(crate) fn serving(urgent: bool) {
    #[cfg(target_os = "macos")]
    {
        let class =
            if urgent { libc::qos_class_t::QOS_CLASS_USER_INITIATED } else { libc::qos_class_t::QOS_CLASS_BACKGROUND };
        // SAFETY: sets the quality of service of the calling thread; no pointers. A
        // failure leaves it as it was, which is harmless.
        unsafe {
            let _ = libc::pthread_set_qos_class_self_np(class, 0);
        }
    }
    #[cfg(not(target_os = "macos"))]
    let _ = urgent;
}
