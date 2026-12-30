use std::mem::{MaybeUninit, size_of_val};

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

#[allow(deprecated)] // libc still exposes the same Mach calls as mach2.
fn task_power() -> Option<TaskPower> {
    const TASK_POWER_INFO_V2: libc::task_flavor_t = 26;
    let mut sample = TaskPower::default();
    let mut count = u32::try_from(size_of::<TaskPower>() / size_of::<u32>()).ok()?;
    // SAFETY: query this process only. The initialized buffer is aligned
    // for the Mach structure and has room for count integer_t words.
    let result = unsafe {
        libc::task_info(libc::mach_task_self(), TASK_POWER_INFO_V2, std::ptr::from_mut(&mut sample).cast(), &mut count)
    };
    let prefix_words = std::mem::offset_of!(TaskPower, tail) / size_of::<u32>();
    (result == libc::KERN_SUCCESS && count as usize >= prefix_words).then_some(sample)
}

#[cfg(test)]
#[test]
fn reads_own_task_power_counters() {
    let _sample = task_power().expect("task power info");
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

// Apple Silicon charges GPU work to a resource coalition. It can include
// other processes, so keep this reading separate from the task counter.
fn coalition_gpu() -> Option<(u64, u64)> {
    // XNU bsd/sys/proc_info_private.h, proc_pidcoalitioninfo.
    const PROC_PIDCOALITIONINFO: libc::c_int = 20;
    let mut ids = [0u64; 5];
    let len = size_of_val(&ids) as libc::c_int;
    // SAFETY: the buffer contains two coalition IDs and three reserved
    // words. Request only our own IDs and require an exact size match.
    let bytes = unsafe { libc::proc_pidinfo(libc::getpid(), PROC_PIDCOALITIONINFO, 0, ids.as_mut_ptr().cast(), len) };
    let resource_id = ids[0];
    if bytes != len || resource_id == 0 {
        return None;
    }

    // XNU mach/coalition.h, coalition_resource_usage through gpu_time.
    // The kernel accepts a prefix and copies at most the provided size.
    type ReadUsage = unsafe extern "C" fn(u64, *mut u64, usize) -> libc::c_int;
    // SAFETY: this optional libSystem symbol takes a coalition ID, a
    // writable buffer and its length. Do not require it at launch.
    let read = unsafe {
        let symbol = libc::dlsym(libc::RTLD_DEFAULT, c"coalition_info_resource_usage".as_ptr());
        if symbol.is_null() {
            return None;
        }
        std::mem::transmute::<*mut libc::c_void, ReadUsage>(symbol)
    };
    let mut prefix = [0u64; 9];
    // SAFETY: the initialized prefix has the alignment and length described above.
    let result = unsafe { read(resource_id, prefix.as_mut_ptr(), size_of_val(&prefix)) };
    (result == 0).then_some((resource_id, prefix[8]))
}

fn has_core_split() -> bool {
    let mut levels: libc::c_int = 0;
    let mut size = size_of_val(&levels);
    // SAFETY: hw.nperflevels is an integer. The output has exactly that
    // size and there is no input buffer for this read-only query.
    let result = unsafe {
        libc::sysctlbyname(
            c"hw.nperflevels".as_ptr(),
            std::ptr::from_mut(&mut levels).cast(),
            &mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    result == 0 && size == size_of_val(&levels) && levels > 1
}

pub(super) fn measure(
    executor: BackgroundExecutor,
    origin: Instant,
    until: Instant,
) -> impl Future<Output = Option<TraceEnergy>> {
    let first = sample();
    let start = Instant::now();
    let power = task_power();
    let coalition = coalition_gpu();
    async move {
        executor.timer(until.saturating_duration_since(Instant::now())).await;
        let last = sample();
        let seconds = start.elapsed().as_secs_f64();
        let activity = power.zip(task_power());
        let coalitions = coalition.zip(coalition_gpu());
        let mut reading = TraceEnergy {
            scope: "honeyamp process CPU power (macOS rusage)",
            sample_start_us: offset_us(origin, start),
            seconds,
            ..Default::default()
        };
        if let Some((before, after)) = &activity {
            after.record(before, &mut reading);
        }
        if let Some((before, after)) = coalitions {
            reading.coalition_gpu_time_ns = coalition_delta(before, after);
        }
        match (first, last) {
            (Some(Sample::V6(a)), Some(Sample::V6(b))) => {
                let split = has_core_split();
                if b.ri_energy_nj != 0
                    && let Some(delta) = b.ri_energy_nj.checked_sub(a.ri_energy_nj)
                {
                    reading.average_mw = average_mw(delta, 1_000_000.0, seconds);
                    reading.p_core_energy_share = b
                        .ri_penergy_nj
                        .checked_sub(a.ri_penergy_nj)
                        .filter(|p| split && delta > 0 && *p <= delta)
                        .map(|p| p as f64 / delta as f64);
                }
                reading.cycles =
                    b.v4.ri_cycles
                        .checked_sub(a.v4.ri_cycles)
                        .map(|total| (total, b.ri_pcycles.checked_sub(a.ri_pcycles).filter(|_| split)));
                reading.instructions =
                    b.v4.ri_instructions
                        .checked_sub(a.v4.ri_instructions)
                        .map(|total| (total, b.ri_pinstructions.checked_sub(a.ri_pinstructions).filter(|_| split)));
            }
            (Some(Sample::V4(a)), Some(Sample::V4(b))) => {
                reading.cycles = b.ri_cycles.checked_sub(a.ri_cycles).map(|total| (total, None));
                reading.instructions = b.ri_instructions.checked_sub(a.ri_instructions).map(|total| (total, None));
            }
            _ if activity.is_none() && reading.coalition_gpu_time_ns.is_none() => return None,
            _ => {}
        }
        Some(reading)
    }
}
