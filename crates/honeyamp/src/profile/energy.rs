use std::time::Instant;

use gpui::BackgroundExecutor;
use honeyamp_ui::debug::TraceEnergy;

/// Read the initial process counters before scheduling background work. On
/// Linux, discovering powercap files still belongs on the worker thread.
pub(super) fn measure(
    executor: BackgroundExecutor,
    interval: std::ops::Range<Instant>,
) -> impl Future<Output = Option<TraceEnergy>> {
    let origin = interval.start;
    let until = interval.end;
    let start = Instant::now();
    let before = process_cpu_ns();
    let energy = platform::measure(executor.clone(), origin, until);
    async move {
        let energy = energy.await;
        // The power counter may be missing or stop reporting partway through.
        if let Some(wait) = until.checked_duration_since(Instant::now()) {
            executor.timer(wait).await;
        }
        let elapsed = before.and_then(|before| process_cpu_ns()?.checked_sub(before));
        let end = Instant::now();
        let mut reading = match energy {
            Some(reading) => reading,
            None if elapsed.is_some() => TraceEnergy {
                scope: "honeyamp process",
                sample_start_us: offset_us(origin, start),
                seconds: (end - start).as_secs_f64(),
                ..Default::default()
            },
            None => return None,
        };
        reading.process_interval_us = elapsed.map(|_| [offset_us(origin, start), offset_us(origin, end)]);
        reading.process_cpu_time_ns = elapsed;
        Some(reading)
    }
}

fn offset_us(origin: Instant, sample: Instant) -> u64 {
    sample.saturating_duration_since(origin).as_micros() as u64
}

// The process clock includes workers that exited between samples of the thread list.
#[cfg(any(target_os = "linux", target_os = "macos"))]
fn process_cpu_ns() -> Option<u64> {
    let mut time = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: the output points to a writable timespec for this call.
    if unsafe { libc::clock_gettime(libc::CLOCK_PROCESS_CPUTIME_ID, &mut time) } != 0 {
        return None;
    }
    u64::try_from(time.tv_sec).ok()?.checked_mul(1_000_000_000)?.checked_add(u64::try_from(time.tv_nsec).ok()?)
}

#[cfg(target_os = "windows")]
fn process_cpu_ns() -> Option<u64> {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};

    let [mut created, mut exit, mut kernel, mut user] = [FILETIME::default(); 4];
    // SAFETY: the process pseudo-handle needs no close. Each FILETIME is a distinct writable output.
    if unsafe { GetProcessTimes(GetCurrentProcess(), &mut created, &mut exit, &mut kernel, &mut user) } == 0 {
        return None;
    }
    let ticks = |t: FILETIME| (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
    ticks(kernel).checked_add(ticks(user))?.checked_mul(100)
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
fn process_cpu_ns() -> Option<u64> {
    None
}

/// Delta between consecutive RAPL readings, using the range exported in microjoules.
#[cfg(any(target_os = "linux", test))]
fn wrapped_delta(before: u64, after: u64, range: u64) -> Option<u64> {
    if range == 0 || before > range || after > range {
        return None;
    }
    Some(after.checked_sub(before).unwrap_or_else(|| range - before + after))
}

#[cfg(any(target_os = "linux", target_os = "macos", test))]
fn average_mw(delta: u64, units_per_millijoule: f64, seconds: f64) -> Option<f64> {
    if seconds > 0.0 { Some(delta as f64 / units_per_millijoule / seconds) } else { None }
}

#[cfg(target_os = "linux")]
mod platform {
    use std::{
        fs,
        path::{Path, PathBuf},
        time::Duration,
    };

    use super::*;

    struct Package {
        energy_path: PathBuf,
        last: u64,
        range: u64,
        delta: u64,
    }

    impl Package {
        fn open(path: &Path) -> Option<Self> {
            let energy_path = path.join("energy_uj");
            let range = number(&path.join("max_energy_range_uj"))?;
            let last = number(&energy_path)?;
            (range != 0 && last <= range).then_some(Self { energy_path, last, range, delta: 0 })
        }

        fn sample(&mut self) -> Option<()> {
            let value = number(&self.energy_path)?;
            self.delta = self.delta.checked_add(wrapped_delta(self.last, value, self.range)?)?;
            self.last = value;
            Some(())
        }
    }

    fn number(path: &Path) -> Option<u64> {
        fs::read_to_string(path).ok()?.trim().parse().ok()
    }

    fn is_package(path: &Path) -> bool {
        let Some((driver, domain)) =
            path.file_name().and_then(|name| name.to_str()).and_then(|name| name.split_once(':'))
        else {
            return false;
        };
        // Only top-level energy domains. Exclude child zones (e.g. cores and DRAM)
        // and the Intel MMIO driver, which can expose another copy of the package.
        if !matches!(driver, "intel-rapl" | "amd-rapl") || domain.parse::<u32>().is_err() {
            return false;
        }
        fs::read_to_string(path.join("name"))
            .ok()
            .is_some_and(|name| name.trim() == "package" || name.trim().starts_with("package-"))
    }

    pub(super) async fn measure(executor: BackgroundExecutor, origin: Instant, until: Instant) -> Option<TraceEnergy> {
        let mut packages = Vec::new();
        for entry in fs::read_dir("/sys/class/powercap").ok()? {
            let path = entry.ok()?.path();
            if is_package(&path) {
                packages.push(Package::open(&path)?);
            }
        }
        let start = Instant::now();
        if packages.is_empty() || start >= until {
            return None;
        }
        loop {
            // Read frequently enough to track rollovers even in long traces.
            executor.timer(until.saturating_duration_since(Instant::now()).min(Duration::from_millis(250))).await;
            for package in &mut packages {
                package.sample()?;
            }
            if Instant::now() >= until {
                break;
            }
        }
        let seconds = start.elapsed().as_secs_f64();
        let delta = packages.iter().try_fold(0u64, |sum, package| sum.checked_add(package.delta))?;
        Some(TraceEnergy {
            scope: "whole-system CPU package power (RAPL)",
            sample_start_us: offset_us(origin, start),
            seconds,
            average_mw: average_mw(delta, 1_000.0, seconds),
            ..Default::default()
        })
    }
}

/// The common prefix of XNU's task_power_info_v2 from mach/task_info.h.
/// Leave room for all reserved and architecture-specific counters, including
/// the extra u64 on arm64. Mach reports lengths in 32-bit words.
#[cfg(any(target_os = "macos", test))]
#[repr(C)]
#[derive(Default)]
struct TaskPower {
    cpu_time: [u64; 2],
    interrupt_wakeups: u64,
    platform_idle_wakeups: u64,
    timer_wakeups: [u64; 2],
    gpu_time_ns: u64,
    tail: [u64; 6],
}

#[cfg(any(target_os = "macos", test))]
impl TaskPower {
    fn record(&self, before: &Self, reading: &mut TraceEnergy) {
        // Some drivers never account GPU time. A nonzero lifetime counter
        // distinguishes an idle recording from an unsupported counter.
        reading.gpu_time_ns = self.gpu_time_ns.checked_sub(before.gpu_time_ns).filter(|_| self.gpu_time_ns > 0);
        reading.interrupt_wakeups = self.interrupt_wakeups.checked_sub(before.interrupt_wakeups);
        reading.platform_idle_wakeups = self.platform_idle_wakeups.checked_sub(before.platform_idle_wakeups);
    }
}

#[cfg(any(target_os = "macos", test))]
fn coalition_delta((id, before): (u64, u64), (current, after): (u64, u64)) -> Option<u64> {
    after.checked_sub(before).filter(|_| id == current && after > 0)
}

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
use macos as platform;

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
mod platform {
    use super::*;

    pub(super) async fn measure(_: BackgroundExecutor, _: Instant, _: Instant) -> Option<TraceEnergy> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    #[test]
    fn process_time_never_goes_backwards() {
        let before = process_cpu_ns().expect("process CPU clock");
        assert!(process_cpu_ns().expect("process CPU clock") >= before);
    }

    #[test]
    fn coalition_time_requires_the_same_group_and_a_supported_counter() {
        assert_eq!(coalition_delta((1, 0), (1, 0)), None);
        assert_eq!(coalition_delta((1, 2), (1, 2)), Some(0));
        assert_eq!(coalition_delta((1, 5), (1, 2)), None);
        assert_eq!(coalition_delta((1, 2), (7, 5)), None);
        assert_eq!(coalition_delta((1, 2), (1, 5)), Some(3));
    }

    #[test]
    fn task_counters_distinguish_unsupported_idle_and_busy_gpu() {
        assert_eq!(size_of::<TaskPower>(), 104);
        assert_eq!(std::mem::offset_of!(TaskPower, gpu_time_ns), 48);
        let mut reading = TraceEnergy { scope: "test", seconds: 1.0, ..Default::default() };
        let start = TaskPower { interrupt_wakeups: 23, platform_idle_wakeups: 2, ..Default::default() };
        start.record(&start, &mut reading);
        assert_eq!(reading.gpu_time_ns, None);
        let end =
            TaskPower { gpu_time_ns: 7_000_000, interrupt_wakeups: 30, platform_idle_wakeups: 5, ..Default::default() };
        end.record(&start, &mut reading);
        assert_eq!(reading.gpu_time_ns, Some(7_000_000));
        assert_eq!(reading.interrupt_wakeups, Some(7));
        assert_eq!(reading.platform_idle_wakeups, Some(3));
        end.record(&end, &mut reading);
        assert_eq!(reading.gpu_time_ns, Some(0));
        let reset = TaskPower { gpu_time_ns: 1, interrupt_wakeups: 31, ..Default::default() };
        reset.record(&end, &mut reading);
        assert_eq!(reading.gpu_time_ns, None);
        assert_eq!(reading.interrupt_wakeups, Some(1));
        assert_eq!(reading.platform_idle_wakeups, None);
    }

    #[test]
    fn calculates_energy_deltas_across_rollovers() {
        assert_eq!(wrapped_delta(10, 30, 100), Some(20));
        assert_eq!(wrapped_delta(95, 4, 100), Some(9));
        assert_eq!(wrapped_delta(99, 0, 100), Some(1));
        assert_eq!(wrapped_delta(0, 0, 100), Some(0));
        assert_eq!(wrapped_delta(100, 1, 100), Some(1));
        assert_eq!(wrapped_delta(0, 100, 100), Some(100));
        assert_eq!(wrapped_delta(0, 101, 100), None);
        assert_eq!(wrapped_delta(0, 0, 0), None);
    }

    #[test]
    fn converts_energy_and_elapsed_time_to_milliwatts() {
        assert_eq!(average_mw(600_000, 1_000.0, 2.0), Some(300.0));
        assert_eq!(average_mw(600_000_000, 1_000_000.0, 2.0), Some(300.0));
        assert_eq!(average_mw(600_000, 1_000.0, 0.0), None);
    }
}
