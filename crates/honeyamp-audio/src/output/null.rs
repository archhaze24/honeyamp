//! A sink that plays to nowhere.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use super::{Output, OutputEvents, OutputInfo, Renderer, StreamState};
use crate::error::OutputError;
use crate::pipeline::CHANNELS;

/// Frames per simulated device callback.
const PERIOD_FRAMES: usize = 512;

struct Worker {
    handle: JoinHandle<()>,
    stop: Arc<AtomicBool>,
    paused: Arc<AtomicBool>,
}

/// An output that discards the audio.
///
/// [`NullSink::new`] consumes as fast as the engine produces, much faster than real time, and
/// waits for the engine instead of inserting silence: a whole queue plays in a moment, with
/// every event in order. [`NullSink::paced`] behaves like a device instead: it asks for a
/// fixed amount of audio at fixed intervals and gets silence when the engine is late, which
/// counts as an underrun.
pub struct NullSink {
    sample_rate: u32,
    /// Playback speed relative to real time; `None` for "as fast as possible".
    speed: Option<f64>,
    frames: Arc<AtomicU64>,
    worker: Option<Worker>,
}

impl NullSink {
    /// A sink at `sample_rate` that runs as fast as the engine can decode.
    pub fn new(sample_rate: u32) -> Self {
        Self { sample_rate, speed: None, frames: Arc::default(), worker: None }
    }

    /// A sink at `sample_rate` with a clock like a device's, running at `speed` times real
    /// time (1.0 is real time).
    pub fn paced(sample_rate: u32, speed: f64) -> Self {
        let speed = if speed.is_finite() && speed > 0.0 { speed } else { 1.0 };
        Self { sample_rate, speed: Some(speed), frames: Arc::default(), worker: None }
    }

    /// A counter of the frames of audio consumed so far. Take it before handing the sink to
    /// the engine.
    pub fn frames(&self) -> Arc<AtomicU64> {
        Arc::clone(&self.frames)
    }
}

impl Output for NullSink {
    fn prepare(&mut self) -> Result<OutputInfo, OutputError> {
        if self.sample_rate == 0 {
            return Err(OutputError::UnsupportedConfig("a sample rate of 0 Hz".into()));
        }
        Ok(OutputInfo {
            name: "null".into(),
            device_id: None,
            sample_rate: self.sample_rate,
            channels: CHANNELS as u16,
        })
    }

    fn start(&mut self, mut renderer: Renderer, _events: OutputEvents) -> Result<(), OutputError> {
        self.close();
        let stop = Arc::new(AtomicBool::new(false));
        let paused = Arc::new(AtomicBool::new(false));
        let frames = Arc::clone(&self.frames);
        let spawned = match self.speed {
            None => thread::Builder::new().name("ha-null-sink".into()).spawn(move || {
                let mut buffer = vec![0.0f32; 16_384 * CHANNELS];
                loop {
                    let pulled = renderer.pull_blocking(&mut buffer, true);
                    frames.fetch_add(pulled.frames as u64, Ordering::Relaxed);
                    if pulled.state == StreamState::Closed {
                        break;
                    }
                }
            }),
            Some(speed) => {
                let (stop, paused) = (Arc::clone(&stop), Arc::clone(&paused));
                let period = Duration::from_secs_f64(PERIOD_FRAMES as f64 / f64::from(self.sample_rate) / speed);
                thread::Builder::new().name("ha-null-sink".into()).spawn(move || {
                    let mut buffer = vec![0.0f32; PERIOD_FRAMES * CHANNELS];
                    let mut due = Instant::now();
                    while !stop.load(Ordering::Acquire) {
                        if paused.load(Ordering::Acquire) {
                            thread::park();
                            due = Instant::now();
                            continue;
                        }
                        let rendered = renderer.render(&mut buffer);
                        frames.fetch_add(rendered as u64, Ordering::Relaxed);
                        due += period;
                        let now = Instant::now();
                        match due.checked_duration_since(now) {
                            Some(wait) => thread::sleep(wait),
                            // Far behind, as after a suspended process: do not try to catch up.
                            None if now.duration_since(due) > period * 50 => due = now,
                            None => {}
                        }
                    }
                })
            }
        };
        let handle = spawned.map_err(|e| OutputError::Backend(format!("cannot start the sink thread: {e}")))?;
        self.worker = Some(Worker { handle, stop, paused });
        Ok(())
    }

    fn pause(&mut self) -> Result<(), OutputError> {
        if let Some(worker) = &self.worker {
            worker.paused.store(true, Ordering::Release);
        }
        Ok(())
    }

    fn resume(&mut self) -> Result<(), OutputError> {
        if let Some(worker) = &self.worker {
            worker.paused.store(false, Ordering::Release);
            worker.handle.thread().unpark();
        }
        Ok(())
    }

    fn close(&mut self) {
        if let Some(worker) = self.worker.take() {
            worker.stop.store(true, Ordering::Release);
            worker.handle.thread().unpark();
            // The unpaced worker leaves when the engine closes the stream, which it does
            // before calling this.
            let _ = worker.handle.join();
        }
    }
}
