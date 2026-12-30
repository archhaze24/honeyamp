//! `debug`: an overlay of what the app spends its time and memory on, and traces.
//!
//! The overlay, off by default, lies in a corner of the main window. Four times a
//! second it takes the frame times of every window from
//! [`honeyamp_ui::debug`](honeyamp_ui::debug::snapshot) (how many frames, their
//! intervals, the work of each, and what made each window draw), the CPU use of the
//! process and of each kind of thread and its memory ([`cpu`]), the images the views
//! hold, the audio engine's counters and how long the last search and scan took. It is
//! cheap: the numbers are gathered only while it is shown, and it draws no more than
//! four frames a second itself.
//!
//! `debug trace <seconds>` records the frames, the animations asking for them, the
//! searches and the CPU samples for that long and writes them to the cache folder as
//! Chrome trace JSON, which <https://ui.perfetto.dev> opens.

mod cpu;
mod energy;
mod overlay;

use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime};

use gpui::{AnyElement, App, AppContext, Global, Task, canvas, prelude::*};
use honeyamp_core::audio::EngineReading;
use honeyamp_core::command::DebugAction;
use honeyamp_ui::debug::{self, Snapshot};

use crate::dispatch::Outcome;
use crate::{app, log, player};
use cpu::{CpuMeter, CpuReading};
pub(crate) use overlay::overlay;

/// Place these empty canvases first and last in each window root. Embedded
/// search shares the main window's frame and must not end it early.
pub(crate) fn phase_marks() -> AnyElement {
    use debug::{FramePhase, frame_phase};
    canvas(
        |_, window, cx| frame_phase(window, cx, FramePhase::Prepaint),
        |_, _, window, cx| frame_phase(window, cx, FramePhase::Paint),
    )
    .absolute()
    .size_full()
    .into_any_element()
}

pub(crate) fn painted() -> AnyElement {
    canvas(|_, _, _| (), |_, _, window, cx| debug::frame_painted(window, cx)).absolute().size_full().into_any_element()
}

/// How often the overlay's numbers are taken.
const EVERY: Duration = Duration::from_millis(250);

/// What the overlay shows, as last taken.
#[derive(Clone, Debug, Default)]
pub(crate) struct Readout {
    pub(crate) frames: Snapshot,
    pub(crate) cpu: Option<CpuReading>,
    pub(crate) engine: Option<EngineReading>,
    /// Images the views hold, and their pixels in bytes.
    pub(crate) images: (usize, usize),
    /// The power setting, where the power comes from and the frame rates that follow.
    pub(crate) power: String,
}

/// The overlay's switch, the sampler and what it read last.
#[derive(Default)]
struct Profile {
    overlay: bool,
    meter: CpuMeter,
    readout: Readout,
    sampler: Option<Task<()>>,
    trace_energy: Option<Task<Option<debug::TraceEnergy>>>,
    #[cfg(target_os = "macos")]
    trace_devices: Vec<objc2::rc::Retained<objc2::runtime::ProtocolObject<dyn objc2_metal::MTLDevice>>>,
}

impl Global for Profile {}

/// Whether the overlay is shown.
pub(crate) fn overlay_shown(cx: &App) -> bool {
    cx.try_global::<Profile>().is_some_and(|profile| profile.overlay)
}

/// What the overlay shows now.
pub(crate) fn readout(cx: &App) -> Readout {
    cx.try_global::<Profile>().map(|profile| profile.readout.clone()).unwrap_or_default()
}

/// Carries out `debug`.
pub(crate) fn run(action: DebugAction, cx: &mut App) -> Outcome {
    match action {
        DebugAction::Overlay(switch) => {
            let on = switch.apply(overlay_shown(cx));
            set_overlay(on, cx);
            Ok(None)
        }
        DebugAction::Trace(seconds) => {
            #[cfg(target_os = "macos")]
            {
                // GPUI can use a different GPU than the system default.
                cx.default_global::<Profile>().trace_devices = objc2_metal::MTLCopyAllDevices().iter().collect();
            }
            let interval = debug::start_trace(cx, Duration::from_secs(u64::from(seconds)));
            cx.default_global::<Profile>().meter.begin_trace(interval.start);
            let task = cx.background_spawn(energy::measure(cx.background_executor().clone(), interval));
            cx.default_global::<Profile>().trace_energy = Some(task);
            ensure_sampler(cx);
            Ok(Some(format!("recording a trace for {seconds} s")))
        }
    }
}

/// Shows or hides the overlay.
fn set_overlay(on: bool, cx: &mut App) {
    cx.default_global::<Profile>().overlay = on;
    debug::set_overlay(cx, on);
    if on {
        // The first numbers right away, the CPU once two samples are in.
        take_readout(None, cx);
        ensure_sampler(cx);
    }
    if let Some(main) = app::main_window(cx) {
        main.update(cx, |view, _, cx| view.set_debug_overlay(on, cx)).ok();
    }
}

/// Starts taking numbers four times a second, unless that runs already; it stops by
/// itself once neither the overlay nor a trace wants them.
fn ensure_sampler(cx: &mut App) {
    if cx.default_global::<Profile>().sampler.is_some() {
        return;
    }
    let ui = cpu::this_thread();
    let task = cx.spawn(async move |cx| {
        loop {
            cx.background_executor().timer(EVERY).await;
            // Off the UI thread: listing the threads can take longer than a frame.
            let sample = cx.background_executor().spawn(async move { cpu::sample(ui) }).await;
            let go_on = cx.update(|cx| {
                {
                    let _work = debug::ui_work(cx, "timer: debug sampler");
                    take_readout(sample, cx);
                }
                finish_trace_when_due(cx);
                let wanted = overlay_shown(cx) || debug::trace_until(cx).is_some();
                if !wanted {
                    cx.default_global::<Profile>().sampler = None;
                }
                wanted
            });
            if !go_on {
                break;
            }
        }
    });
    cx.default_global::<Profile>().sampler = Some(task);
}

/// Takes the numbers, keeps them for the overlay and, during a trace, records the
/// sampled ones there.
fn take_readout(sample: Option<cpu::Sample>, cx: &mut App) {
    let frames = debug::snapshot(cx);
    let engine = player::with(cx, |player, cx| player.engine_stats(cx));
    let usage = honeyamp_ui::images::ImageStore::usage_details(cx);
    let images = (usage.count, usage.bytes);
    let cpu = cx.default_global::<Profile>().meter.read(sample);
    if debug::trace_until(cx).is_some() {
        let mut memory = vec![
            ("decoded image buffers".to_string(), usage.bytes as f64 / 1e6),
            ("images awaiting first sweep".into(), usage.awaiting_sweep_bytes as f64 / 1e6),
            ("images pending other windows".into(), usage.pending_bytes as f64 / 1e6),
        ];
        if let Some(main) = app::main_window(cx).and_then(|window| window.read(cx).ok()) {
            let grid = main.grid_cover_usage(cx);
            memory.push(("active grid covers".into(), grid.active_bytes as f64 / 1e6));
            memory.push(("other grid covers".into(), (grid.remembered_bytes - grid.shared_bytes) as f64 / 1e6));
        }
        if let Some(cpu) = &cpu {
            let mut values: Vec<(String, f64)> =
                cpu.groups.iter().map(|load| (load.group.to_string(), f64::from(load.percent))).collect();
            values.push(("total".to_string(), f64::from(cpu.total)));
            debug::counter(cx, "CPU % of one core", values);
            if let Some(bytes) = cpu.resident {
                memory.push(("resident".to_string(), bytes as f64 / 1e6));
            }
        }
        #[cfg(target_os = "macos")]
        {
            use objc2_metal::MTLDevice;

            // These allocations can overlap RSS.
            let devices = &cx.global::<Profile>().trace_devices;
            if !devices.is_empty() {
                let bytes: usize = devices.iter().map(|device| device.currentAllocatedSize()).sum();
                memory.push(("Metal allocations".into(), bytes as f64 / 1e6));
            }
        }
        debug::counter(cx, "memory MB", memory);
        if let Some(engine) = &engine {
            debug::counter(
                cx,
                "audio",
                vec![
                    ("buffered ms".to_string(), engine.buffered.as_secs_f64() * 1000.0),
                    ("underruns".to_string(), engine.underruns as f64),
                ],
            );
        }
    }
    let shown = overlay_shown(cx);
    let power = honeyamp_ui::power::describe(cx);
    let profile = cx.default_global::<Profile>();
    // A reading needs two samples: keep the last one while the first comes.
    let cpu = cpu.or_else(|| profile.readout.cpu.take());
    profile.readout = Readout { frames, cpu, engine, images, power };
    if shown && let Some(main) = app::main_window(cx) {
        main.update(cx, |view, window, cx| view.debug_tick(window, cx)).ok();
    }
}

/// Writes the trace once its time is up and says where it went.
fn finish_trace_when_due(cx: &mut App) {
    if debug::trace_until(cx).is_none_or(|until| Instant::now() < until) {
        return;
    }
    let Some(trace) = debug::finish_trace(cx) else { return };
    #[cfg(target_os = "macos")]
    cx.default_global::<Profile>().trace_devices.clear();
    let energy = cx.default_global::<Profile>().trace_energy.take();
    let Some(path) = trace_path() else {
        app::notify_main_window("the trace was not saved: there is no cache folder".to_string(), cx);
        return;
    };
    let write = cx.background_spawn({
        let path = path.clone();
        async move {
            let energy = match energy {
                Some(task) => task.await,
                None => None,
            };
            let json = trace.to_json(crate::build_info::VERSION, energy);
            if let Some(folder) = path.parent() {
                std::fs::create_dir_all(folder)?;
            }
            std::fs::write(&path, json)
        }
    });
    cx.spawn(async move |cx| {
        let message = match write.await {
            Ok(()) => {
                log::info(format_args!("trace saved to {}", path.display()));
                format!("trace saved to {}", path.display())
            }
            Err(error) => format!("the trace was not saved to {}: {error}", path.display()),
        };
        cx.update(|cx| app::notify_main_window(message, cx));
    })
    .detach();
}

/// Where a trace finished now goes: `traces/` in the cache folder, named by the time.
fn trace_path() -> Option<PathBuf> {
    let seconds = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |since| since.as_secs());
    Some(honeyamp_core::paths::cache_dir()?.join("traces").join(format!("honeyamp-trace-{seconds}.json")))
}
