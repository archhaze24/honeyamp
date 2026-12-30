//! How much CPU the process and each of its threads use, and its resident memory: read
//! from `/proc` on Linux, from the Mach thread list on macOS and from a Tool Help
//! snapshot of the threads on Windows (the working set as the resident memory).
//!
//! A reading is the CPU time used between two samples divided by the time between
//! them, so 100 % is one core kept busy. Threads are grouped by what they do, from the
//! names the app and its libraries give them.

use std::time::{Duration, Instant};

/// One thread at the moment of a sample.
#[derive(Clone, Debug, PartialEq)]
struct ThreadTime {
    id: u64,
    name: String,
    /// The thread the UI runs on.
    main: bool,
    cpu: Duration,
}

/// The process at the moment of a sample ([`sample`]).
#[derive(Clone, Debug)]
pub(crate) struct Sample {
    at: Instant,
    threads: Vec<ThreadTime>,
    /// Resident memory in bytes.
    resident: Option<u64>,
}

/// The CPU use of a group of threads, as a share of one core in percent.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ThreadLoad {
    pub(crate) group: &'static str,
    pub(crate) percent: f32,
    pub(crate) threads: usize,
}

/// What the process used since the sample before.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct CpuReading {
    /// All threads together, in percent of one core.
    pub(crate) total: f32,
    /// By group, the busiest first.
    pub(crate) groups: Vec<ThreadLoad>,
    pub(crate) resident: Option<u64>,
}

/// Takes samples and compares each with the one before.
#[derive(Debug, Default)]
pub(crate) struct CpuMeter {
    last: Option<Sample>,
    since: Option<Instant>,
}

impl CpuMeter {
    /// Discard the previous interval and any sample still in flight when the trace started.
    pub(super) fn begin_trace(&mut self, start: Instant) {
        self.last = None;
        self.since = Some(start);
    }

    /// What was used between the last sample and `sample`; `None` for the first one, or
    /// without a sample (where the system says nothing).
    pub(crate) fn read(&mut self, sample: Option<Sample>) -> Option<CpuReading> {
        let sample = sample.filter(|s| self.since.is_none_or(|start| s.at >= start))?;
        self.since = None;
        let reading = self.last.as_ref().map(|last| compare(last, &sample));
        self.last = Some(sample);
        reading
    }
}

/// The CPU used between two samples, by group.
fn compare(before: &Sample, after: &Sample) -> CpuReading {
    let elapsed = after.at.saturating_duration_since(before.at).as_secs_f32().max(1e-3);
    let mut groups: Vec<ThreadLoad> = Vec::new();
    let mut total = 0.0;
    for thread in &after.threads {
        // A thread that began since takes all its time from this span.
        let earlier = before.threads.iter().find(|old| old.id == thread.id).map_or(Duration::ZERO, |old| old.cpu);
        let percent = thread.cpu.saturating_sub(earlier).as_secs_f32() / elapsed * 100.0;
        total += percent;
        let group = group_of(&thread.name, thread.main);
        match groups.iter_mut().find(|load| load.group == group) {
            Some(load) => {
                load.percent += percent;
                load.threads += 1;
            }
            None => groups.push(ThreadLoad { group, percent, threads: 1 }),
        }
    }
    groups.sort_by(|a, b| b.percent.total_cmp(&a.percent).then(a.group.cmp(b.group)));
    CpuReading { total, groups, resident: after.resident }
}

/// What a thread does, by its name. Linux cuts names at 15 bytes, so prefixes count.
fn group_of(name: &str, main: bool) -> &'static str {
    if main {
        return "UI";
    }
    let lower = name.to_ascii_lowercase();
    let starts = |prefix: &str| lower.starts_with(prefix);
    if matches!(lower.as_str(), "ha-decode" | "ha-open") {
        "audio engine, decoding"
    } else if starts("ha-plugin-")
        || matches!(lower.as_str(), "ha-plugin" | "ha-action" | "ha-event" | "ha-resident" | "music-source")
    {
        "plugins"
    } else if starts("ha-playing-ly") {
        "lyrics"
    } else if lower == "ha-history" {
        "listening history"
    } else if lower == "ha-browser" {
        "browser launch"
    } else if lower == "ha-player" {
        "player"
    } else if lower == "ha-waveform" {
        "waveform"
    } else if lower == "ha-search" || starts("ha-query-") || starts("ha-index-") {
        "search"
    } else if lower == "ha-library" || starts("ha-scan-") || starts("ha-rayon-") {
        "library scan"
    } else if starts("ha-watch-") || lower == "ha-mounts" {
        "library watcher"
    } else if starts("ha-cache-") {
        // The cache build, its builders and its estimate.
        "cache build"
    } else if starts("ha-cover-") {
        "covers"
    } else if lower == "ha-userdata" {
        "user data"
    } else if matches!(lower.as_str(), "ha-ipc" | "ha-ipc-client" | "ha-merge-reply") {
        "control socket"
    } else if matches!(lower.as_str(), "ha-lyrics-net" | "ha-artist-net") {
        "network"
    } else if matches!(lower.as_str(), "ha-null-sink" | "ha-file-sink")
        || ["audio", "alsa", "cpal", "pipewire", "pw-", "data-loop", "pulse"].iter().any(|word| lower.contains(word))
    {
        // The device callback runs on a thread of the sound system.
        "audio output"
    } else if ["llvmpipe", ":disk$", "gfx", "metal", "mtl", "vulkan", "wgpu"].iter().any(|word| lower.contains(word)) {
        // The graphics driver's own workers: on a machine without a GPU, they draw.
        "graphics driver"
    } else if lower == "honeyamp" || lower.is_empty() {
        // Dependency workers can inherit the process name on Linux or have no name.
        "unnamed app threads"
    } else {
        "other"
    }
}

/// The id of the calling thread as [`sample`] names it; call it on the UI thread.
pub(crate) fn this_thread() -> u64 {
    #[cfg(target_os = "linux")]
    {
        // The main thread's id is the process id.
        u64::from(std::process::id())
    }
    #[cfg(target_os = "macos")]
    {
        // SAFETY: returns the Mach port of the calling thread, kept by the thread.
        #[allow(deprecated)]
        u64::from(unsafe { libc::pthread_mach_thread_np(libc::pthread_self()) })
    }
    #[cfg(target_os = "windows")]
    {
        // SAFETY: no arguments.
        u64::from(unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() })
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
    0
}

/// The threads of the process and their CPU time; `ui` is the UI thread's id
/// ([`this_thread`]). It may take a while (on Windows it lists every thread of the
/// system), so it is taken off the UI thread.
#[cfg(target_os = "linux")]
pub(crate) fn sample(ui: u64) -> Option<Sample> {
    let _ = ui;
    use std::fs;

    let at = Instant::now();
    // SAFETY: sysconf only reads a configuration value.
    let ticks = unsafe { libc::sysconf(libc::_SC_CLK_TCK) }.max(1) as f64;
    // SAFETY: as above.
    let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) }.max(1) as u64;
    let pid = u64::from(std::process::id());
    let mut threads = Vec::new();
    for entry in fs::read_dir("/proc/self/task").ok()?.flatten() {
        let Some(id) = entry.file_name().to_str().and_then(|name| name.parse::<u64>().ok()) else { continue };
        let Ok(stat) = fs::read_to_string(entry.path().join("stat")) else { continue };
        let Some((name, cpu_ticks)) = parse_stat(&stat) else { continue };
        threads.push(ThreadTime { id, name, main: id == pid, cpu: Duration::from_secs_f64(cpu_ticks as f64 / ticks) });
    }
    let resident = fs::read_to_string("/proc/self/statm")
        .ok()
        .and_then(|text| text.split_whitespace().nth(1)?.parse::<u64>().ok())
        .map(|pages| pages * page);
    Some(Sample { at, threads, resident })
}

/// The name and the user plus system time, in clock ticks, from a line of
/// `/proc/<pid>/task/<tid>/stat`. The name is in parentheses and may itself hold
/// spaces and parentheses, so the fields are counted from the last `)`.
#[cfg(any(target_os = "linux", test))]
fn parse_stat(stat: &str) -> Option<(String, u64)> {
    let open = stat.find('(')?;
    let close = stat.rfind(')')?;
    let name = stat.get(open + 1..close)?.to_string();
    let fields: Vec<&str> = stat.get(close + 1..)?.split_whitespace().collect();
    // After the name: state, ppid, pgrp, session, tty, tpgid, flags, minflt, cminflt,
    // majflt, cmajflt, utime, stime.
    let user: u64 = fields.get(11)?.parse().ok()?;
    let system: u64 = fields.get(12)?.parse().ok()?;
    Some((name, user + system))
}

#[cfg(target_os = "macos")]
#[allow(deprecated)] // libc points to the mach2 crate for these; the calls are the same.
pub(crate) fn sample(ui: u64) -> Option<Sample> {
    use std::ffi::CStr;
    use std::mem::{MaybeUninit, size_of};

    unsafe extern "C" {
        // Not in libc: releases the send right that `task_threads` gave for a thread.
        fn mach_port_deallocate(task: libc::mach_port_t, name: libc::mach_port_t) -> libc::kern_return_t;
    }

    let at = Instant::now();
    let time = |value: libc::time_value_t| {
        Duration::from_secs(value.seconds.max(0) as u64) + Duration::from_micros(value.microseconds.max(0) as u64)
    };
    // SAFETY: Mach calls on this task with buffers of the sizes they are told; every
    // thread port and the list itself are given back before returning.
    unsafe {
        let task = libc::mach_task_self();
        let mut list: libc::thread_act_array_t = std::ptr::null_mut();
        let mut count: libc::mach_msg_type_number_t = 0;
        if libc::task_threads(task, &mut list, &mut count) != libc::KERN_SUCCESS {
            return None;
        }
        let mut threads = Vec::with_capacity(count as usize);
        for index in 0..count as usize {
            let port = *list.add(index);
            let mut info = MaybeUninit::<libc::thread_basic_info>::zeroed();
            let mut size = libc::THREAD_BASIC_INFO_COUNT;
            let found = libc::thread_info(
                port,
                libc::THREAD_BASIC_INFO as libc::thread_flavor_t,
                info.as_mut_ptr().cast(),
                &mut size,
            );
            if found == libc::KERN_SUCCESS {
                let info = info.assume_init();
                let mut name = [0 as libc::c_char; 64];
                let thread = libc::pthread_from_mach_thread_np(port);
                // libc declares `pthread_t` as an integer on macOS; 0 is no thread.
                if thread != 0 {
                    libc::pthread_getname_np(thread, name.as_mut_ptr(), name.len());
                }
                let name = CStr::from_ptr(name.as_ptr()).to_string_lossy().into_owned();
                threads.push(ThreadTime {
                    id: u64::from(port),
                    name,
                    main: u64::from(port) == ui,
                    cpu: time(info.user_time) + time(info.system_time),
                });
            }
            // The list holds a reference to every thread, the UI thread's too.
            mach_port_deallocate(task, port);
        }
        libc::vm_deallocate(
            task,
            list as libc::vm_address_t,
            count as usize * size_of::<libc::thread_act_t>() as libc::vm_size_t,
        );
        let mut info = MaybeUninit::<libc::mach_task_basic_info>::zeroed();
        let mut size = libc::MACH_TASK_BASIC_INFO_COUNT;
        let resident = (libc::task_info(task, libc::MACH_TASK_BASIC_INFO, info.as_mut_ptr().cast(), &mut size)
            == libc::KERN_SUCCESS)
            .then(|| info.assume_init().resident_size);
        Some(Sample { at, threads, resident })
    }
}

#[cfg(target_os = "windows")]
pub(crate) fn sample(ui: u64) -> Option<Sample> {
    use std::mem::size_of;

    use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, INVALID_HANDLE_VALUE, LocalFree};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
    };
    use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, GetCurrentProcessId, GetThreadDescription, GetThreadTimes, OpenThread,
        THREAD_QUERY_LIMITED_INFORMATION,
    };

    // FILETIME counts 100 ns.
    let time = |time: FILETIME| {
        Duration::from_nanos(((u64::from(time.dwHighDateTime) << 32) | u64::from(time.dwLowDateTime)) * 100)
    };
    let at = Instant::now();
    // SAFETY: Win32 calls with structs and buffers of the sizes they are told; every
    // handle opened here is closed, and the description is freed as documented.
    unsafe {
        let process = GetCurrentProcessId();
        // A snapshot holds the threads of every process: slow, so not on the UI thread.
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return None;
        }
        let mut entry: THREADENTRY32 = std::mem::zeroed();
        entry.dwSize = size_of::<THREADENTRY32>() as u32;
        let mut threads = Vec::new();
        let mut more = Thread32First(snapshot, &mut entry) != 0;
        while more {
            if entry.th32OwnerProcessID == process {
                let id = entry.th32ThreadID;
                let thread = OpenThread(THREAD_QUERY_LIMITED_INFORMATION, 0, id);
                if !thread.is_null() {
                    let zero = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
                    let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
                    if GetThreadTimes(thread, &mut created, &mut exited, &mut kernel, &mut user) != 0 {
                        let mut description = std::ptr::null_mut();
                        let mut name = String::new();
                        if GetThreadDescription(thread, &mut description) >= 0 && !description.is_null() {
                            let length = (0..).take_while(|&index| *description.add(index) != 0).count();
                            name = String::from_utf16_lossy(std::slice::from_raw_parts(description, length));
                            LocalFree(description.cast());
                        }
                        threads.push(ThreadTime {
                            id: u64::from(id),
                            name,
                            main: u64::from(id) == ui,
                            cpu: time(kernel) + time(user),
                        });
                    }
                    CloseHandle(thread);
                }
            }
            more = Thread32Next(snapshot, &mut entry) != 0;
        }
        CloseHandle(snapshot);
        let mut counters: PROCESS_MEMORY_COUNTERS = std::mem::zeroed();
        counters.cb = size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
        let resident = (K32GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, counters.cb) != 0)
            .then_some(counters.WorkingSetSize as u64);
        Some(Sample { at, threads, resident })
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
pub(crate) fn sample(_ui: u64) -> Option<Sample> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stat_line_gives_the_name_and_the_time() {
        let line = "4242 (ha-waveform) S 1 2 3 0 -1 4194368 10 0 0 0 150 25 0 0 20 0 1 0 100 0 0";
        assert_eq!(parse_stat(line), Some(("ha-waveform".to_string(), 175)));
        // A name with spaces and parentheses.
        let odd = "7 (a (b) c) R 1 2 3 0 -1 0 0 0 0 0 3 4 0 0";
        assert_eq!(parse_stat(odd), Some(("a (b) c".to_string(), 7)));
        assert_eq!(parse_stat("garbage"), None);
    }

    #[test]
    fn threads_are_grouped_by_what_they_do() {
        assert_eq!(group_of("anything", true), "UI");
        assert_eq!(group_of("ha-decode", false), "audio engine, decoding");
        assert_eq!(group_of("ha-waveform", false), "waveform");
        assert_eq!(group_of("com.apple.audio.IOThread.client", false), "audio output");
        assert_eq!(group_of("cpal_alsa_out", false), "audio output");
        assert_eq!(group_of("ha-cover-3", false), "covers");
        assert_eq!(group_of("ha-cache-est", false), "cache build");
        assert_eq!(group_of("ha-mounts", false), "library watcher");
        assert_eq!(group_of("ha-watch-events", false), "library watcher");
        assert_eq!(group_of("ha-query-3", false), "search");
        assert_eq!(group_of("ha-index-3", false), "search");
        assert_eq!(group_of("ha-scan-3", false), "library scan");
        assert_eq!(group_of("ha-rayon-3", false), "library scan");
        assert_eq!(group_of("ha-lyrics-net", false), "network");
        assert_eq!(group_of("ha-ipc-client", false), "control socket");
        assert_eq!(group_of("llvmpipe-4", false), "graphics driver");
        assert_eq!(group_of("honeyamp", false), "unnamed app threads");
        assert_eq!(group_of("", false), "unnamed app threads");
        assert_eq!(group_of("ha-resident", false), "plugins");
        for worker in ["ha-plugin-read", "ha-plugin-write", "ha-plugin-stop"] {
            assert_eq!(group_of(worker, false), "plugins");
        }
        assert_eq!(group_of("music-source", false), "plugins");
        assert_eq!(group_of("ha-playing-lyri", false), "lyrics");
        assert_eq!(group_of("ha-browser", false), "browser launch");
        assert_eq!(group_of("tokio-runtime-w", false), "other");
    }

    #[test]
    fn trace_readings_exclude_the_previous_recording_and_late_samples() {
        let start = Instant::now();
        let sample = |ms| Some(Sample { at: start + Duration::from_millis(ms), threads: Vec::new(), resident: None });
        let mut meter = CpuMeter::default();
        assert!(meter.read(sample(0)).is_none());
        assert!(meter.read(sample(250)).is_some());
        meter.begin_trace(start + Duration::from_millis(1000));
        assert!(meter.read(sample(999)).is_none());
        assert!(meter.read(sample(1000)).is_none());
        assert!(meter.read(sample(1250)).is_some());
    }

    #[test]
    fn a_reading_compares_two_samples() {
        let start = Instant::now();
        let thread = |id: u64, name: &str, main: bool, ms: u64| ThreadTime {
            id,
            name: name.into(),
            main,
            cpu: Duration::from_millis(ms),
        };
        let before = Sample {
            at: start,
            threads: vec![thread(1, "main", true, 100), thread(2, "ha-cover-0", false, 0)],
            resident: None,
        };
        let after = Sample {
            at: start + Duration::from_millis(500),
            threads: vec![
                thread(1, "main", true, 150),
                thread(2, "ha-cover-0", false, 100),
                thread(3, "ha-cover-1", false, 50),
            ],
            resident: Some(1 << 20),
        };
        let reading = compare(&before, &after);
        assert!((reading.total - 40.0).abs() < 0.01, "{reading:?}");
        assert_eq!(reading.groups[0].group, "covers");
        assert_eq!(reading.groups[0].threads, 2);
        assert!((reading.groups[0].percent - 30.0).abs() < 0.01);
        assert!((reading.groups[1].percent - 10.0).abs() < 0.01);
        assert_eq!(reading.resident, Some(1 << 20));
    }

    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    #[test]
    fn sampler_recognizes_named_plugin_workers() {
        let ui = this_thread();
        std::thread::Builder::new()
            .name("ha-plugin-write".into())
            .spawn(move || {
                // On Linux this_thread() identifies the process leader, even here.
                let current = std::thread::current();
                let name = current.name().unwrap();
                let snapshot = sample(ui).expect("CPU sample");
                let worker = snapshot.threads.iter().find(|thread| thread.name == name).expect("worker thread");
                assert_eq!(group_of(&worker.name, worker.main), "plugins");
            })
            .unwrap()
            .join()
            .unwrap();
    }

    #[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
    #[test]
    fn this_process_can_be_sampled() {
        let mut meter = CpuMeter::default();
        let ui = this_thread();
        assert_eq!(meter.read(sample(ui)), None, "the first sample has nothing to compare with");
        let main_thread = |sample: &Sample| {
            let thread = sample.threads.iter().find(|thread| thread.main).expect("sampled main thread");
            (thread.id, thread.cpu)
        };
        let (before_id, before_cpu) = main_thread(meter.last.as_ref().expect("first sample"));
        let reading = meter.read(sample(ui)).expect("a reading");
        let (after_id, after_cpu) = main_thread(meter.last.as_ref().expect("second sample"));
        assert_eq!(before_id, after_id);
        assert!(after_cpu >= before_cpu);
        assert!(reading.total.is_finite() && reading.total >= 0.0, "{reading:?}");
        assert!(reading.groups.iter().any(|group| group.group == "UI" && group.threads == 1));
        assert!(reading.resident.is_some_and(|bytes| bytes > 0));
    }
}
