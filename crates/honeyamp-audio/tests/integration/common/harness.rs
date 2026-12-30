//! Ways to run the engine in tests: into a WAV file, and into an output that the test itself
//! pulls from, frame by frame, like a device whose clock the test holds.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use honeyamp_audio::output::{FileSink, Output, OutputEvents, OutputInfo, Renderer, StreamState};
use honeyamp_audio::{Engine, EngineConfig, Event, OutputError, Track, WavFormat};

use super::{WavData, read_wav};

/// How long a test waits for the engine before it gives up.
const PATIENCE: Duration = Duration::from_secs(60);

/// How long a pull waits for audio that the engine owes.
const STALL: Duration = Duration::from_secs(20);

/// Tracks with ids 1, 2, 3, ... and the given gains (1.0 when `None`).
pub fn tracks(files: &[PathBuf], gains: Option<&[f32]>) -> Vec<Track> {
    files
        .iter()
        .enumerate()
        .map(|(i, path)| Track::new(i as u64 + 1, path).with_gain(gains.map_or(1.0, |g| g[i])))
        .collect()
}

/// Collect events until `last` returns true for one, which is included.
pub fn events_until(events: &Receiver<Event>, last: impl Fn(&Event) -> bool) -> Vec<Event> {
    let deadline = Instant::now() + PATIENCE;
    let mut seen = Vec::new();
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        match events.recv_timeout(left) {
            Ok(event) => {
                let done = last(&event);
                seen.push(event);
                if done {
                    return seen;
                }
            }
            Err(_) => panic!("the engine did not report what the test waits for; events so far: {seen:#?}"),
        }
    }
}

/// The events that are waiting right now.
pub fn drain(events: &Receiver<Event>) -> Vec<Event> {
    events.try_iter().collect()
}

/// Play `queue` through the engine into a WAV file and read the result back. Returns every
/// event up to the end of the queue.
pub fn render(queue: Vec<Track>, rate: u32, format: WavFormat, out: &Path) -> (Vec<Event>, WavData) {
    // A small buffer on purpose: the stream wraps around it hundreds of times.
    let config = EngineConfig { buffer: Duration::from_millis(100), ..EngineConfig::default() };
    let (engine, events) = Engine::with_channel(config, FileSink::new(out, rate, format)).unwrap();
    engine.play(queue);
    let seen = events_until(&events, |event| matches!(event, Event::QueueEnded));
    assert_eq!(engine.underruns(), 0);
    drop(engine);
    let data = read_wav(out);
    assert_eq!(data.rate, rate);
    assert_eq!(data.channels, 2);
    (seen, data)
}

/// The ids of the tracks that started, in order.
pub fn started(events: &[Event]) -> Vec<u64> {
    events
        .iter()
        .filter_map(|event| match event {
            Event::TrackStarted { id, .. } => Some(id.0),
            _ => None,
        })
        .collect()
}

/// The ids of the tracks that finished, in order.
pub fn finished(events: &[Event]) -> Vec<u64> {
    events
        .iter()
        .filter_map(|event| match event {
            Event::TrackFinished { id } => Some(id.0),
            _ => None,
        })
        .collect()
}

struct Slot {
    renderer: Option<Renderer>,
    events: Option<OutputEvents>,
    suspended: bool,
}

struct PullShared {
    rate: AtomicU32,
    device: Mutex<Option<String>>,
    fail_prepare: AtomicU32,
    next_routes: Mutex<std::collections::VecDeque<(Option<String>, u32)>>,
    opened: AtomicUsize,
    slot: Mutex<Slot>,
    ready: Condvar,
}

/// An output without a clock of its own: the test pulls the audio through a [`PullHandle`].
/// It can also pretend that the device changed or disappeared.
pub struct PullSink {
    shared: Arc<PullShared>,
}

/// The test's end of a [`PullSink`].
pub struct PullHandle {
    shared: Arc<PullShared>,
    renderer: Option<Renderer>,
}

impl PullSink {
    pub fn new(rate: u32) -> (Self, PullHandle) {
        let shared = Arc::new(PullShared {
            rate: AtomicU32::new(rate),
            device: Mutex::default(),
            fail_prepare: AtomicU32::new(0),
            next_routes: Mutex::default(),
            opened: AtomicUsize::new(0),
            slot: Mutex::new(Slot { renderer: None, events: None, suspended: false }),
            ready: Condvar::new(),
        });
        (Self { shared: Arc::clone(&shared) }, PullHandle { shared, renderer: None })
    }
}

impl PullSink {
    fn check_route(&self) -> Result<(), OutputError> {
        if let Some((device, rate)) = self.shared.next_routes.lock().unwrap().pop_front() {
            *self.shared.device.lock().unwrap() = device;
            self.shared.rate.store(rate, Ordering::Release);
            return Err(OutputError::DeviceChanged);
        }
        Ok(())
    }
}

impl Output for PullSink {
    fn prepare(&mut self) -> Result<OutputInfo, OutputError> {
        if self.shared.fail_prepare.load(Ordering::Acquire) > 0 {
            return Err(OutputError::NoDevice);
        }
        let rate = self.shared.rate.load(Ordering::Acquire);
        let device_id = self.shared.device.lock().unwrap().clone();
        Ok(OutputInfo { name: format!("test device at {rate} Hz"), device_id, sample_rate: rate, channels: 2 })
    }

    fn start(&mut self, renderer: Renderer, events: OutputEvents) -> Result<(), OutputError> {
        self.check_route()?;
        let mut slot = self.shared.slot.lock().unwrap();
        slot.suspended = false;
        slot.renderer = Some(renderer);
        slot.events = Some(events);
        self.shared.opened.fetch_add(1, Ordering::AcqRel);
        self.shared.ready.notify_all();
        Ok(())
    }

    fn pause(&mut self) -> Result<(), OutputError> {
        self.shared.slot.lock().unwrap().suspended = true;
        self.shared.ready.notify_all();
        Ok(())
    }

    fn resume(&mut self) -> Result<(), OutputError> {
        self.check_route()?;
        self.prepare()?;
        self.shared.slot.lock().unwrap().suspended = false;
        Ok(())
    }

    fn close(&mut self) {
        let mut slot = self.shared.slot.lock().unwrap();
        slot.renderer = None;
        slot.events = None;
    }
}

impl PullHandle {
    pub fn wait_suspended(&self) {
        let slot = self.shared.slot.lock().unwrap();
        let (_slot, timeout) = self.shared.ready.wait_timeout_while(slot, PATIENCE, |slot| !slot.suspended).unwrap();
        assert!(!timeout.timed_out(), "the output was not suspended");
    }

    /// Times the engine opened the output.
    pub fn opened(&self) -> usize {
        self.shared.opened.load(Ordering::Acquire)
    }

    pub fn set_device(&self, device: Option<&str>) {
        *self.shared.device.lock().unwrap() = device.map(str::to_owned);
    }

    /// Change the default between preparation and the next start or resume.
    pub fn switch_before_play(&self, device: Option<&str>, rate: u32) {
        self.shared.next_routes.lock().unwrap().push_back((device.map(str::to_owned), rate));
    }

    /// The sample rate the next `prepare` reports.
    pub fn set_rate(&self, rate: u32) {
        self.shared.rate.store(rate, Ordering::Release);
    }

    /// Make `prepare` fail (or work again), as when there is no device.
    pub fn set_unavailable(&self, unavailable: bool) {
        self.shared.fail_prepare.store(u32::from(unavailable), Ordering::Release);
    }

    fn events(&self) -> OutputEvents {
        self.shared.slot.lock().unwrap().events.clone().expect("the output is not open")
    }

    /// Report that the default device changed.
    pub fn device_changed(&self) {
        self.events().device_changed();
    }

    /// Report that the device is gone.
    pub fn device_lost(&self) {
        self.events().device_lost();
    }

    /// Report a stream failure.
    pub fn stream_failed(&self) {
        self.events().stream_failed();
    }

    /// Wait for the engine to hand over a renderer, after the first open or a reopen.
    fn renderer(&mut self) -> &mut Renderer {
        if self.renderer.is_none() {
            let slot = self.shared.slot.lock().unwrap();
            let (mut slot, timeout) =
                self.shared.ready.wait_timeout_while(slot, PATIENCE, |slot| slot.renderer.is_none()).unwrap();
            assert!(!timeout.timed_out(), "the engine did not open the output");
            self.renderer = slot.renderer.take();
        }
        self.renderer.as_mut().unwrap()
    }

    /// Report a latency, as a device does from its callbacks.
    pub fn set_latency(&mut self, frames: u32) {
        self.renderer().set_latency(frames);
    }

    /// Pull up to `frames` frames, waiting for the engine while it is merely behind. Returns
    /// fewer when playback is paused or the stream has ended, and says which.
    pub fn pull(&mut self, frames: usize) -> (Vec<f32>, StreamState) {
        let mut out = vec![0.0f32; frames * 2];
        let mut done = 0;
        // Polling instead of `pull_blocking`, so that an engine that never delivers fails the
        // test instead of hanging it.
        let deadline = Instant::now() + STALL;
        loop {
            let pulled = self.renderer().pull(&mut out[done * 2..]);
            done += pulled.frames;
            match pulled.state {
                StreamState::Running | StreamState::Paused | StreamState::Ended => {
                    out.truncate(done * 2);
                    return (out, pulled.state);
                }
                // The engine reopened the output: carry on with the new stream.
                StreamState::Closed => self.renderer = None,
                StreamState::Waiting => {
                    assert!(Instant::now() < deadline, "the engine stalled after {done} of {frames} frames");
                    std::thread::sleep(Duration::from_micros(200));
                }
            }
        }
    }

    /// Pull exactly `frames` frames; the stream must not pause or end before.
    pub fn pull_exact(&mut self, frames: usize) -> Vec<f32> {
        let (out, state) = self.pull(frames);
        assert_eq!(out.len(), frames * 2, "the stream gave {} of {frames} frames: {state:?}", out.len() / 2);
        out
    }

    /// Pull everything up to the end of the stream.
    pub fn pull_to_end(&mut self) -> Vec<f32> {
        let mut all = Vec::new();
        loop {
            let (out, state) = self.pull(8192);
            all.extend_from_slice(&out);
            match state {
                StreamState::Running => {}
                StreamState::Ended => return all,
                other => panic!("the stream stopped with {other:?} after {} frames", all.len() / 2),
            }
        }
    }
}

/// An engine with a [`PullSink`] at `rate` and the ramps switched off, so that every sample
/// can be compared.
pub fn pull_engine(rate: u32) -> (Engine, Receiver<Event>, PullHandle) {
    pull_engine_with(
        rate,
        EngineConfig { ramp: Duration::ZERO, volume_ramp: Duration::ZERO, ..EngineConfig::default() },
    )
}

pub fn pull_engine_with(rate: u32, config: EngineConfig) -> (Engine, Receiver<Event>, PullHandle) {
    let (sink, handle) = PullSink::new(rate);
    let (engine, events) = Engine::with_channel(config, sink).unwrap();
    (engine, events, handle)
}
