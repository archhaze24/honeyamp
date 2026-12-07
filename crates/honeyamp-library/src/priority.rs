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
//! - Elsewhere the workers run as they are.

/// The nice value of a cover worker on Linux: well below normal work, above idle.
#[cfg(target_os = "linux")]
const LINUX_NICE: libc::c_int = 10;

/// Called once by each worker when it starts.
pub(crate) fn worker_started() {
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
