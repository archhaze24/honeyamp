//! A sink that plays the stream on the default output device through cpal.
//!
//! The audio callback does nothing but copy samples out of the ring buffer and bump a few
//! atomic counters: no locks, no allocation, no I/O.

use std::io::Write;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{ErrorKind, FromSample, OutputCallbackInfo, SampleFormat, SizedSample, StreamConfig};
use rtrb::Consumer;

use crate::Result;
use crate::engine::{OUT_CHANNELS, Shared, Sink};

pub struct CpalSink {
    device: cpal::Device,
    config: StreamConfig,
    sample_format: SampleFormat,
    name: String,
    /// Xruns reported by the backend itself (not every backend reports them).
    device_xruns: Arc<AtomicU64>,
}

impl CpalSink {
    /// Open the default output device with its default configuration, so that the device is
    /// not reconfigured and the engine resamples to whatever rate it is running at.
    pub fn open_default() -> Result<Self> {
        let host = cpal::default_host();
        let device = host.default_output_device().ok_or("no default output device")?;
        let name = device.description().map(|d| d.name().to_string()).unwrap_or_else(|_| "unknown device".to_string());
        let supported = device.default_output_config()?;
        let sample_format = supported.sample_format();
        let config: StreamConfig = supported.into();
        Ok(Self { device, config, sample_format, name, device_xruns: Arc::default() })
    }

    pub fn device_name(&self) -> &str {
        &self.name
    }

    pub fn channels(&self) -> u16 {
        self.config.channels
    }

    pub fn sample_format(&self) -> SampleFormat {
        self.sample_format
    }

    pub fn device_xruns(&self) -> u64 {
        self.device_xruns.load(Ordering::Acquire)
    }

    fn build<T>(
        &self,
        mut consumer: Consumer<f32>,
        shared: Arc<Shared>,
        drained: Arc<AtomicBool>,
    ) -> Result<cpal::Stream>
    where
        T: SizedSample + FromSample<f32>,
    {
        let channels = usize::from(self.config.channels);
        let xruns = Arc::clone(&self.device_xruns);

        let data_callback = move |data: &mut [T], _: &OutputCallbackInfo| {
            let frames = data.len() / channels;
            let available = consumer.slots() / OUT_CHANNELS;
            let take = frames.min(available);
            let mut written = 0;
            if take > 0 {
                if let Ok(chunk) = consumer.read_chunk(take * OUT_CHANNELS) {
                    let (head, tail) = chunk.as_slices();
                    let mut samples = head.iter().chain(tail.iter()).copied();
                    for frame in data.chunks_exact_mut(channels).take(take) {
                        let left = samples.next().unwrap_or(0.0);
                        let right = samples.next().unwrap_or(0.0);
                        match frame {
                            [mono] => *mono = T::from_sample((left + right) * 0.5),
                            [l, r, rest @ ..] => {
                                *l = T::from_sample(left);
                                *r = T::from_sample(right);
                                rest.fill(T::EQUILIBRIUM);
                            }
                            [] => {}
                        }
                    }
                    chunk.commit_all();
                    written = take;
                }
            }
            data[written * channels..].fill(T::EQUILIBRIUM);
            shared.frames_played.fetch_add(written as u64, Ordering::Relaxed);
            if written < frames {
                if shared.decoder_done.load(Ordering::Acquire) {
                    // The decoder finished and the buffer ran dry: that is the end of the
                    // stream, not an underrun.
                    drained.store(true, Ordering::Release);
                } else {
                    shared.underruns.fetch_add(1, Ordering::Relaxed);
                    shared.underrun_frames.fetch_add((frames - written) as u64, Ordering::Relaxed);
                }
            }
        };

        let error_callback = move |err: cpal::Error| match err.kind() {
            ErrorKind::Xrun => {
                xruns.fetch_add(1, Ordering::Relaxed);
            }
            _ => eprintln!("\nstream error: {err}"),
        };

        Ok(self.device.build_output_stream(self.config, data_callback, error_callback, None)?)
    }
}

impl Sink for CpalSink {
    fn sample_rate(&self) -> u32 {
        self.config.sample_rate
    }

    fn run(&mut self, consumer: Consumer<f32>, shared: &Arc<Shared>) -> Result<()> {
        // Let the decoder thread fill half of the buffer before the device starts pulling.
        let capacity = consumer.buffer().capacity();
        let prefill_deadline = Instant::now() + Duration::from_secs(5);
        while consumer.slots() < capacity / 2
            && !shared.decoder_done.load(Ordering::Acquire)
            && Instant::now() < prefill_deadline
        {
            thread::sleep(Duration::from_millis(5));
        }

        let drained = Arc::new(AtomicBool::new(false));
        let shared_cb = Arc::clone(shared);
        let drained_cb = Arc::clone(&drained);
        let stream = match self.sample_format {
            SampleFormat::F32 => self.build::<f32>(consumer, shared_cb, drained_cb)?,
            SampleFormat::F64 => self.build::<f64>(consumer, shared_cb, drained_cb)?,
            SampleFormat::I16 => self.build::<i16>(consumer, shared_cb, drained_cb)?,
            SampleFormat::I32 => self.build::<i32>(consumer, shared_cb, drained_cb)?,
            SampleFormat::U16 => self.build::<u16>(consumer, shared_cb, drained_cb)?,
            SampleFormat::U8 => self.build::<u8>(consumer, shared_cb, drained_cb)?,
            SampleFormat::I8 => self.build::<i8>(consumer, shared_cb, drained_cb)?,
            other => return Err(format!("unsupported device sample format {other}").into()),
        };
        stream.play()?;

        let rate = f64::from(self.config.sample_rate);
        let mut last_status = Instant::now();
        while !drained.load(Ordering::Acquire) && !shared.stop.load(Ordering::Acquire) {
            thread::sleep(Duration::from_millis(50));
            if last_status.elapsed() >= Duration::from_millis(500) {
                last_status = Instant::now();
                let played = shared.frames_played.load(Ordering::Relaxed) as f64 / rate;
                eprint!(
                    "\r{:7.1} s   underruns: {}   device xruns: {}   ",
                    played,
                    shared.underruns.load(Ordering::Relaxed),
                    self.device_xruns.load(Ordering::Relaxed),
                );
                let _ = std::io::stderr().flush();
            }
        }
        eprintln!();
        // Give the device a moment to play out what it already took from the ring buffer.
        thread::sleep(Duration::from_millis(300));
        drop(stream);
        Ok(())
    }
}
