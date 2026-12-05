//! The playback engine: a decoder thread that turns a queue of tracks into one continuous
//! stereo `f32` stream and feeds it to a [`Sink`] through a lock-free ring buffer.
//!
//! ```text
//! decoder thread:  decode -> gain -> (resample) -> rtrb producer
//! sink:            rtrb consumer -> file, or the device's audio callback
//! ```
//!
//! Gapless playback falls out of the structure: tracks are decoded back to back into the same
//! stream, the next file is opened before the current one ends, and the resampler keeps its
//! state across tracks of the same sample rate.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread;
use std::time::Duration;

use rtrb::{Consumer, Producer, RingBuffer};

use crate::Result;
use crate::decode::TrackDecoder;
use crate::resample::StreamResampler;

/// The stream between the decoder thread and the sink is always interleaved stereo.
pub const OUT_CHANNELS: usize = 2;

/// How long before the end of a track the next one is opened.
const PREOPEN_SECONDS: u64 = 5;

/// One entry of the play queue.
#[derive(Clone, Debug)]
pub struct QueueItem {
    pub path: PathBuf,
    /// Linear gain for this track (1.0 leaves the samples untouched, bit for bit).
    pub gain: f32,
}

/// State shared between the decoder thread, the sink and the caller. Atomics only: the audio
/// callback reads and writes it without locking.
#[derive(Default)]
pub struct Shared {
    /// Set by the decoder thread after the last sample was pushed.
    pub decoder_done: AtomicBool,
    /// Set by anyone to make everybody wind down.
    pub stop: AtomicBool,
    /// Frames the sink has consumed.
    pub frames_played: AtomicU64,
    /// Callbacks that found the ring buffer short while the decoder was still producing.
    pub underruns: AtomicU64,
    /// Frames of silence inserted by those callbacks.
    pub underrun_frames: AtomicU64,
}

/// Where audio goes. `run` owns the consumer side of the ring buffer until the stream ends.
pub trait Sink {
    /// The sample rate the sink wants. The engine resamples to it.
    fn sample_rate(&self) -> u32;

    /// How long the decoder thread sleeps when the ring buffer is full.
    fn producer_backoff(&self) -> Duration {
        Duration::from_millis(10)
    }

    /// Consume interleaved stereo `f32` until `shared.decoder_done` is set and the buffer is
    /// empty, or until `shared.stop` is set.
    fn run(&mut self, consumer: Consumer<f32>, shared: &Arc<Shared>) -> Result<()>;
}

/// Where a track landed in the output stream.
#[derive(Clone, Debug)]
pub struct TrackMark {
    pub index: usize,
    pub path: PathBuf,
    /// Output frame at which the track starts.
    pub start_frame: u64,
    /// Frames decoded from the file, at its own sample rate.
    pub source_frames: u64,
    pub source_rate: u32,
    pub gain: f32,
    pub decode_errors: u32,
    /// Frames the container promised, if it knows.
    pub expected_frames: Option<u64>,
}

#[derive(Clone, Debug, Default)]
pub struct PlayReport {
    pub out_rate: u32,
    pub marks: Vec<TrackMark>,
    /// Frames the decoder thread pushed into the ring buffer.
    pub frames_pushed: u64,
    /// Files that could not be played, with the reason.
    pub skipped: Vec<(PathBuf, String)>,
    pub frames_played: u64,
    pub underruns: u64,
    pub underrun_frames: u64,
}

/// Play `items` through `sink` and block until the stream has ended.
///
/// `ring_frames` is the capacity of the ring buffer in frames: the lead the decoder thread has
/// over the device.
pub fn play(items: Vec<QueueItem>, sink: &mut dyn Sink, ring_frames: usize) -> Result<PlayReport> {
    play_with(items, sink, ring_frames, Arc::new(Shared::default()))
}

/// Like [`play`], with the shared state supplied by the caller so that another thread can stop
/// playback (`shared.stop`) or watch its progress.
pub fn play_with(
    items: Vec<QueueItem>,
    sink: &mut dyn Sink,
    ring_frames: usize,
    shared: Arc<Shared>,
) -> Result<PlayReport> {
    let out_rate = sink.sample_rate();
    let backoff = sink.producer_backoff();
    let (producer, consumer) = RingBuffer::<f32>::new(ring_frames.max(1024) * OUT_CHANNELS);

    let decoder = {
        let shared = Arc::clone(&shared);
        thread::Builder::new()
            .name("decoder".into())
            .spawn(move || decode_queue(items, out_rate, producer, &shared, backoff))?
    };

    let sink_result = sink.run(consumer, &shared);
    // Whatever made the sink return, the decoder thread has nothing left to do.
    shared.stop.store(true, Ordering::Release);
    let mut report = decoder.join().map_err(|_| "decoder thread panicked")?;
    sink_result?;

    report.out_rate = out_rate;
    report.frames_played = shared.frames_played.load(Ordering::Acquire);
    report.underruns = shared.underruns.load(Ordering::Acquire);
    report.underrun_frames = shared.underrun_frames.load(Ordering::Acquire);
    Ok(report)
}

/// The producer end of the ring buffer plus the bookkeeping around it.
struct Pusher<'a> {
    producer: Producer<f32>,
    shared: &'a Shared,
    backoff: Duration,
    frames_pushed: u64,
}

impl Pusher<'_> {
    /// Push interleaved stereo samples, waiting while the buffer is full. Returns `false` when
    /// playback was stopped.
    fn push(&mut self, mut data: &[f32]) -> bool {
        let frames = (data.len() / OUT_CHANNELS) as u64;
        while !data.is_empty() {
            let (pushed, rest) = self.producer.push_partial_slice(data);
            data = rest;
            if pushed.is_empty() {
                if self.shared.stop.load(Ordering::Acquire) || self.producer.is_abandoned() {
                    return false;
                }
                thread::sleep(self.backoff);
            }
        }
        self.frames_pushed += frames;
        true
    }
}

fn decode_queue(
    items: Vec<QueueItem>,
    out_rate: u32,
    producer: Producer<f32>,
    shared: &Shared,
    backoff: Duration,
) -> PlayReport {
    let mut report = PlayReport::default();
    let mut pusher = Pusher { producer, shared, backoff, frames_pushed: 0 };

    // The resampler lives across tracks for as long as the source rate stays the same.
    let mut resampler: Option<StreamResampler> = None;
    let mut current_rate: Option<u32> = None;
    // Output frames delivered before the current resampler session started.
    let mut session_base: u64 = 0;

    let mut block: Vec<f32> = Vec::with_capacity(8192);
    let mut stereo: Vec<f32> = Vec::with_capacity(8192);
    let mut resampled: Vec<f32> = Vec::with_capacity(16384);

    let mut preopened: Option<(usize, Result<TrackDecoder>)> = None;
    let mut stopped = false;

    'queue: for (index, item) in items.iter().enumerate() {
        let opened = match preopened.take() {
            Some((i, result)) if i == index => result,
            _ => TrackDecoder::open(&item.path),
        };
        let mut decoder = match opened {
            Ok(decoder) => decoder,
            Err(e) => {
                report.skipped.push((item.path.clone(), e.to_string()));
                continue;
            }
        };
        let info = decoder.info().clone();
        if info.channels == 0 || info.channels > OUT_CHANNELS {
            report.skipped.push((item.path.clone(), format!("{} channels are not supported", info.channels)));
            continue;
        }

        if current_rate != Some(info.sample_rate) {
            // A different source rate ends the resampler session: drain its tail first.
            if let Some(mut old) = resampler.take() {
                resampled.clear();
                if old.flush(&mut resampled).is_ok() && !pusher.push(&resampled) {
                    stopped = true;
                    break 'queue;
                }
            }
            session_base = pusher.frames_pushed;
            resampler = if info.sample_rate == out_rate {
                None
            } else {
                match StreamResampler::new(info.sample_rate, out_rate, OUT_CHANNELS) {
                    Ok(r) => Some(r),
                    Err(e) => {
                        report.skipped.push((item.path.clone(), format!("resampler: {e}")));
                        current_rate = None;
                        continue;
                    }
                }
            };
            current_rate = Some(info.sample_rate);
        }

        let start_frame = match &resampler {
            Some(r) => session_base + r.expected_out(r.frames_in()),
            None => pusher.frames_pushed,
        };

        let preopen_at = PREOPEN_SECONDS * u64::from(info.sample_rate);
        let mut failure: Option<String> = None;
        loop {
            match decoder.next_f32(&mut block) {
                Ok(true) => {}
                Ok(false) => break,
                Err(e) => {
                    failure = Some(e.to_string());
                    break;
                }
            }

            // Open the next file while this one still has audio left, so that probing it never
            // delays the stream.
            if preopened.is_none()
                && index + 1 < items.len()
                && decoder.frames_left().is_none_or(|left| left <= preopen_at)
            {
                preopened = Some((index + 1, TrackDecoder::open(&items[index + 1].path)));
            }

            if item.gain != 1.0 {
                for s in &mut block {
                    *s *= item.gain;
                }
            }
            let samples: &[f32] = if info.channels == 1 {
                stereo.clear();
                stereo.extend(block.iter().flat_map(|&s| [s, s]));
                &stereo
            } else {
                &block
            };
            let ok = match &mut resampler {
                Some(r) => {
                    resampled.clear();
                    match r.process(samples, &mut resampled) {
                        Ok(()) => pusher.push(&resampled),
                        Err(e) => {
                            failure = Some(format!("resampler: {e}"));
                            break;
                        }
                    }
                }
                None => pusher.push(samples),
            };
            if !ok {
                stopped = true;
                break;
            }
        }

        report.marks.push(TrackMark {
            index,
            path: item.path.clone(),
            start_frame,
            source_frames: decoder.frames_out(),
            source_rate: info.sample_rate,
            gain: item.gain,
            decode_errors: decoder.decode_errors(),
            expected_frames: info.playable_frames(),
        });
        if let Some(reason) = failure {
            report.skipped.push((item.path.clone(), format!("stopped mid-track: {reason}")));
        }
        if stopped {
            break;
        }
    }

    if !stopped {
        if let Some(mut last) = resampler.take() {
            resampled.clear();
            if last.flush(&mut resampled).is_ok() {
                pusher.push(&resampled);
            }
        }
    }
    report.frames_pushed = pusher.frames_pushed;
    shared.decoder_done.store(true, Ordering::Release);
    report
}
