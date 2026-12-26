use std::time::Instant;

use gpui::BackgroundExecutor;
use honeyamp_ui::debug::TraceEnergy;

/// Samples on the background executor for the lifetime of the recording.
pub(super) async fn measure(executor: BackgroundExecutor, until: Instant) -> Option<TraceEnergy> {
    platform::measure(executor, until).await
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

    pub(super) async fn measure(executor: BackgroundExecutor, until: Instant) -> Option<TraceEnergy> {
        let mut packages = Vec::new();
        for entry in fs::read_dir("/sys/class/powercap").ok()? {
            let path = entry.ok()?.path();
            if is_package(&path) {
                packages.push(Package::open(&path)?);
            }
        }
        if packages.is_empty() {
            return None;
        }
        let start = Instant::now();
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
            seconds,
            average_mw: average_mw(delta, 1_000.0, seconds),
            p_core_energy_share: None,
            cycles: None,
            instructions: None,
        })
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use std::mem::MaybeUninit;

    use super::*;

    const RUSAGE_INFO_V6: libc::c_int = 6;

    // sys/resource.h in XNU 8792 (macOS 13). Later versions use some of the
    // reserved words for other counters while retaining the same ABI.
    #[repr(C)]
    struct RusageV6 {
        v4: libc::rusage_info_v4,
        ri_flags: u64,
        ri_user_ptime: u64,
        ri_system_ptime: u64,
        ri_pinstructions: u64,
        ri_pcycles: u64,
        ri_energy_nj: u64,
        ri_penergy_nj: u64,
        reserved: [u64; 14],
    }

    const _: () = assert!(size_of::<RusageV6>() == 464);

    enum Sample {
        V6(RusageV6),
        V4(libc::rusage_info_v4),
    }

    fn sample() -> Option<Sample> {
        let mut v6 = MaybeUninit::<RusageV6>::uninit();
        // SAFETY: the C API writes the specified flavor's struct into the
        // supplied buffer. libc's pointer typedef is the API's historical
        // signature, but the argument points directly to the struct.
        if unsafe { libc::proc_pid_rusage(libc::getpid(), RUSAGE_INFO_V6, v6.as_mut_ptr().cast()) } == 0 {
            // SAFETY: success initializes the flavor's entire struct.
            return Some(Sample::V6(unsafe { v6.assume_init() }));
        }
        // Monterey has V4's total cycles and instructions, but no CPU energy
        // counter in nanojoules. Preserve the supported counts.
        let mut v4 = MaybeUninit::<libc::rusage_info_v4>::uninit();
        // SAFETY: the buffer matches the V4 flavor.
        if unsafe { libc::proc_pid_rusage(libc::getpid(), libc::RUSAGE_INFO_V4, v4.as_mut_ptr().cast()) } == 0 {
            // SAFETY: success initializes the V4 struct.
            return Some(Sample::V4(unsafe { v4.assume_init() }));
        }
        None
    }

    pub(super) async fn measure(executor: BackgroundExecutor, until: Instant) -> Option<TraceEnergy> {
        let first = sample()?;
        let start = Instant::now();
        executor.timer(until.saturating_duration_since(start)).await;
        let last = sample()?;
        let seconds = start.elapsed().as_secs_f64();
        let mut reading = TraceEnergy {
            scope: "honeyamp process CPU power (macOS rusage)",
            seconds,
            average_mw: None,
            p_core_energy_share: None,
            cycles: None,
            instructions: None,
        };
        match (first, last) {
            (Sample::V6(a), Sample::V6(b)) => {
                if b.ri_energy_nj != 0 {
                    let delta = b.ri_energy_nj.checked_sub(a.ri_energy_nj)?;
                    reading.average_mw = average_mw(delta, 1_000_000.0, seconds);
                    reading.p_core_energy_share = b
                        .ri_penergy_nj
                        .checked_sub(a.ri_penergy_nj)
                        .filter(|p| delta > 0 && *p <= delta)
                        .map(|p| p as f64 / delta as f64);
                }
                reading.cycles =
                    b.v4.ri_cycles
                        .checked_sub(a.v4.ri_cycles)
                        .map(|total| (total, b.ri_pcycles.checked_sub(a.ri_pcycles)));
                reading.instructions =
                    b.v4.ri_instructions
                        .checked_sub(a.v4.ri_instructions)
                        .map(|total| (total, b.ri_pinstructions.checked_sub(a.ri_pinstructions)));
            }
            (Sample::V4(a), Sample::V4(b)) => {
                reading.cycles = b.ri_cycles.checked_sub(a.ri_cycles).map(|total| (total, None));
                reading.instructions = b.ri_instructions.checked_sub(a.ri_instructions).map(|total| (total, None));
            }
            _ => return None,
        }
        Some(reading)
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
mod platform {
    use super::*;

    pub(super) async fn measure(_: BackgroundExecutor, _: Instant) -> Option<TraceEnergy> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
