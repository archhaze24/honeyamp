//! The stream between the engine thread and an output: a lock-free ring buffer of interleaved
//! stereo `f32` at the output's sample rate, with the instructions that travel next to it.
//!
//! ```text
//! engine thread:   decode -> gain -> stereo -> (resample) -> (tempo and pitch) -> Feeder
//! output:          Renderer -> EQ and compressor -> fade and volume -> device callback, file or nothing
//! ```
//!
//! Every frame the [`Feeder`] pushes has a *stream position*: its index in the stream of all
//! frames ever pushed. The [`Renderer`] publishes the position of the next frame it will play.
//! Track boundaries, flushes and the end of the stream are all expressed as stream positions,
//! which is what keeps them sample-exact without any locking:
//!
//! - **Flush** (seek, skip, stop): fade out the current track, skip the rest of the old
//!   queue and continue at the new position, optionally fading in.
//! - **Cut** (the upcoming tracks were replaced after some of their audio was already
//!   buffered): when playback reaches a position, jump to a later one. The track that is
//!   playing is not touched.
//! - **End**: no audio follows a position, so running dry there is the end of the stream and
//!   not an underrun. An end is taken back when tracks are queued before playback reaches it.
//!
//! The renderer is the only code that runs on the audio thread. It never locks, allocates or
//! blocks: it reads the ring buffer and atomics, and wakes the engine thread by unparking it.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU64, Ordering, fence};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, Thread};
use std::time::Duration;

use rtrb::{Consumer, Producer, RingBuffer};

mod history;
pub(crate) use history::Warmup;

use crate::analysis::SpectrumTap;
use crate::dsp::{DspPlan, DspProfiles, FilterHistory, Processor};

/// The stream is always interleaved stereo.
pub(crate) const CHANNELS: usize = 2;

/// "No position" in the atomics below.
const NONE: u64 = u64::MAX;

/// The longest delay between the renderer and the listener's ears that is believed, from the
/// output or from the caller, in milliseconds. Longer ones are taken as this much.
pub(crate) const MAX_DELAY_MS: u32 = 2_000;

/// How far behind the renderer the listener is: what the output reports, and what the caller
/// says about it. Shared by every stream, so that the caller's choice outlives a device
/// change; the report is per stream and starts unknown with each.
///
/// Every field is an atomic: the audio thread reports, any thread reads.
#[derive(Debug)]
pub(crate) struct Latency {
    /// Frames between the renderer and the listener's ears as the output last reported them;
    /// `u32::MAX` while it has not reported.
    reported: AtomicU32,
    /// Sample rate of the stream the frames count in.
    rate: AtomicU32,
    /// A delay that replaces the report, in milliseconds; negative to follow the report.
    fixed_ms: AtomicI32,
    /// Added to the report, in milliseconds (negative: the sound comes earlier than reported).
    correction_ms: AtomicI32,
}

impl Default for Latency {
    fn default() -> Self {
        Self {
            reported: AtomicU32::new(u32::MAX),
            rate: AtomicU32::new(0),
            fixed_ms: AtomicI32::new(-1),
            correction_ms: AtomicI32::new(0),
        }
    }
}

impl Latency {
    /// A new stream at `rate` starts: nothing is reported for it yet.
    pub(crate) fn reset(&self, rate: u32) {
        self.rate.store(rate, Ordering::Relaxed);
        self.reported.store(u32::MAX, Ordering::Relaxed);
    }

    /// The sample rate of the stream; 0 before the first.
    pub(crate) fn rate(&self) -> u32 {
        self.rate.load(Ordering::Relaxed)
    }

    /// The output's report, in frames. Realtime-safe.
    pub(crate) fn report(&self, frames: u32) {
        self.reported.store(frames.min(u32::MAX - 1), Ordering::Relaxed);
    }

    /// Follow the report, corrected by `correction_ms`, or use `fixed_ms` instead of it.
    pub(crate) fn set(&self, fixed_ms: Option<u32>, correction_ms: i32) {
        let limit = MAX_DELAY_MS as i32;
        self.correction_ms.store(correction_ms.clamp(-limit, limit), Ordering::Relaxed);
        self.fixed_ms.store(fixed_ms.map_or(-1, |ms| ms.min(MAX_DELAY_MS) as i32), Ordering::Relaxed);
    }

    /// What the output reported, as a time; `None` before it reported.
    pub(crate) fn reported(&self) -> Option<Duration> {
        let frames = self.reported.load(Ordering::Relaxed);
        let rate = self.rate.load(Ordering::Relaxed);
        (frames != u32::MAX && rate > 0).then(|| Duration::from_secs_f64(f64::from(frames) / f64::from(rate)))
    }

    /// Frames between the renderer and the listener, as far as anybody knows: the fixed
    /// delay, or the report plus the correction (a missing report counts as none), never
    /// below zero or above [`MAX_DELAY_MS`].
    pub(crate) fn frames(&self) -> u64 {
        let rate = i64::from(self.rate.load(Ordering::Relaxed));
        let ms_to_frames = |ms: i64| ms * rate / 1000;
        let fixed = self.fixed_ms.load(Ordering::Relaxed);
        let frames = if fixed >= 0 {
            ms_to_frames(i64::from(fixed))
        } else {
            let reported = match self.reported.load(Ordering::Relaxed) {
                u32::MAX => 0,
                frames => i64::from(frames),
            };
            reported + ms_to_frames(i64::from(self.correction_ms.load(Ordering::Relaxed)))
        };
        frames.clamp(0, ms_to_frames(i64::from(MAX_DELAY_MS))) as u64
    }

    /// [`frames`](Self::frames) as a time.
    pub(crate) fn delay(&self) -> Duration {
        let rate = self.rate.load(Ordering::Relaxed);
        if rate == 0 {
            // No stream yet: only a fixed delay or a correction can be known.
            let fixed = self.fixed_ms.load(Ordering::Relaxed);
            let ms = if fixed >= 0 { fixed } else { self.correction_ms.load(Ordering::Relaxed).max(0) };
            return Duration::from_millis(u64::from(ms.unsigned_abs()));
        }
        Duration::from_secs_f64(self.frames() as f64 / f64::from(rate))
    }
}

/// After a flush or at the start, a device waits for this much audio before it starts playing,
/// so that the first callbacks cannot outrun the decoder. In milliseconds.
const PREFILL_MS: u64 = 20;

/// Only callers and the thread opening a device touch this state. The renderer gets a
/// separate reader for each stream, so it only ever sees plans made for its own rate.
#[derive(Default)]
struct DspControl {
    profiles: DspProfiles,
    output: Option<DspOutput>,
}

struct DspOutput {
    device: Option<String>,
    rate: u32,
    plan: DspPlan,
    plans: triple_buffer::Input<DspPlan>,
}

/// What the caller controls directly, shared by every stream the engine creates.
pub(crate) struct Controls {
    /// The transport wants silence: fade out and stop consuming.
    pub(crate) paused: AtomicBool,
    /// Target volume as `f32` bits.
    volume: AtomicU32,
    dsp: Mutex<DspControl>,
    /// Dry spells while audio was expected, since the engine started.
    pub(crate) underruns: AtomicU64,
    /// Frames of silence those inserted.
    pub(crate) underrun_frames: AtomicU64,
    /// Frames waiting in the ring buffer after the renderer's last call, and how many it
    /// holds: how far ahead of the device the decoder is, for a debug overlay.
    pub(crate) buffered_frames: AtomicU32,
    pub(crate) buffer_capacity: AtomicU32,
    /// How far the listener is behind the renderer. The tap shares it, so that it hands out
    /// what is heard rather than what was just rendered.
    pub(crate) latency: Arc<Latency>,
    pub(crate) tap: SpectrumTap,
}

impl Controls {
    pub(crate) fn new(volume: f32) -> Self {
        let latency = Arc::new(Latency::default());
        Self {
            paused: AtomicBool::new(false),
            volume: AtomicU32::new(sanitize_volume(volume).to_bits()),
            dsp: Mutex::default(),
            underruns: AtomicU64::new(0),
            underrun_frames: AtomicU64::new(0),
            buffered_frames: AtomicU32::new(0),
            buffer_capacity: AtomicU32::new(0),
            tap: SpectrumTap::new(Arc::clone(&latency)),
            latency,
        }
    }

    pub(crate) fn set_volume(&self, volume: f32) {
        self.volume.store(sanitize_volume(volume).to_bits(), Ordering::Relaxed);
    }

    pub(crate) fn volume(&self) -> f32 {
        f32::from_bits(self.volume.load(Ordering::Relaxed))
    }

    pub(crate) fn set_dsp(&self, profiles: DspProfiles) -> Result<(), &'static str> {
        profiles.validate()?;
        let mut dsp = self.dsp.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(output) = &mut dsp.output {
            output.plan = profiles.prepare(output.device.as_deref(), output.rate)?;
            output.plans.write(output.plan);
        }
        dsp.profiles = profiles;
        Ok(())
    }

    fn open_dsp(&self, device: Option<&str>, rate: u32) -> triple_buffer::Output<DspPlan> {
        let mut dsp = self.dsp.lock().unwrap_or_else(PoisonError::into_inner);
        let plan = dsp.profiles.prepare(device, rate).unwrap_or_else(|_| DspPlan::bypass(rate));
        let (plans, output) = triple_buffer::triple_buffer(&plan);
        dsp.output = Some(DspOutput { device: device.map(str::to_owned), rate, plan, plans });
        output
    }
}

fn sanitize_volume(volume: f32) -> f32 {
    if volume.is_finite() { volume.max(0.0) } else { 1.0 }
}

/// One lock-free update tells the renderer how far it may play the old queue and where
/// the new audio starts. The old queue can contain several more fully buffered songs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Flush {
    to: u64,
    fade_until: u64,
    /// Counts the flushes of the stream. Instructions carry the epoch they were sent in.
    epoch: u16,
    /// Changes only at a discontinuity. A speed edit can supersede an unread
    /// seek, so the latest flush must still carry that seek's reset.
    discontinuity: u32,
    fade_out: bool,
    fade_in: bool,
}

/// Instructions that must be seen in order with the audio.
#[derive(Clone, Copy, Debug)]
enum Instruction {
    /// When playback reaches `from`, continue at `to`.
    Cut { from: u64, to: u64 },
    /// Nothing follows `at`.
    End { at: u64 },
    /// More audio follows the end announced last after all.
    Continue,
}

/// An instruction with the epoch of the flush it follows. A flush supersedes the instructions
/// sent before it, but not the ones sent after it, even when the renderer finds them before it
/// finds the flush.
#[derive(Clone, Copy, Debug)]
struct Tagged {
    epoch: u16,
    instruction: Instruction,
}

/// State of one stream shared by its feeder, its renderer and position readers.
pub(crate) struct Link {
    pub(crate) controls: Arc<Controls>,
    sample_rate: u32,
    /// Position of the next frame the renderer will play.
    cursor: AtomicU64,
    /// One device callback can elapse before the renderer observes a pause.
    callback_frames: AtomicU32,
    /// Old samples a flush would still play while fading to silence.
    fade_frames: AtomicU32,
    /// The engine wants to be woken when the cursor reaches this position.
    wake_at: AtomicU64,
    /// The engine sleeps until the ring buffer has drained to the low-water mark.
    want_data: AtomicBool,
    /// A pause consumed the last frames of its fade after the player stopped ticking.
    pause_faded: AtomicBool,
    /// The output was closed: a blocked pull must return.
    closed: AtomicBool,
    engine: Thread,
    /// A thread blocked in [`Renderer::pull_blocking`].
    consumer_waiting: AtomicBool,
    consumer: Mutex<Option<Thread>>,
}

impl Link {
    pub(crate) fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// Position of the next frame the renderer will play.
    pub(crate) fn cursor(&self) -> u64 {
        self.cursor.load(Ordering::SeqCst)
    }

    /// Time until the first frame of the next callback reaches the listener.
    pub(crate) fn drain_time(&self) -> Duration {
        let frames = self.callback_frames.load(Ordering::Relaxed);
        let period = Duration::from_secs_f64(f64::from(frames) / f64::from(self.sample_rate));
        period + self.controls.latency.reported().unwrap_or_default()
    }

    pub(crate) fn take_pause_fade(&self) -> bool {
        self.pause_faded.load(Ordering::Acquire) && self.pause_faded.swap(false, Ordering::Acquire)
    }

    /// Ask for a wake-up of the engine thread when the cursor reaches `position`.
    pub(crate) fn wake_at(&self, position: Option<u64>) {
        self.wake_at.store(position.unwrap_or(NONE), Ordering::SeqCst);
    }

    /// Mark the stream closed and release a thread blocked in a pull.
    pub(crate) fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
        self.wake_consumer();
    }

    /// Wake a thread blocked in [`Renderer::pull_blocking`], if there is one.
    ///
    /// The caller has just made progress visible (pushed audio, an instruction, closed the
    /// stream); the blocked thread announced itself and then looks for progress. The fence
    /// here and the one in `pull_blocking` order each side's store before its load, also on
    /// weakly ordered processors, so at least one side sees the other's store.
    pub(crate) fn wake_consumer(&self) {
        fence(Ordering::SeqCst);
        if self.consumer_waiting.swap(false, Ordering::SeqCst) {
            let guard = self.consumer.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(thread) = guard.as_ref() {
                thread.unpark();
            }
        }
    }
}

/// Sizes of one stream.
#[derive(Clone, Copy, Debug)]
pub(crate) struct StreamConfig {
    pub(crate) sample_rate: u32,
    /// Capacity of the ring buffer in frames.
    pub(crate) buffer_frames: usize,
    /// Length of the pause and seek ramps in frames; 0 switches them off.
    pub(crate) ramp_frames: u32,
    /// Length of a volume change in frames.
    pub(crate) volume_ramp_frames: u32,
}

/// Create a stream. `engine` is the thread the renderer wakes.
pub(crate) fn stream(
    config: StreamConfig,
    controls: Arc<Controls>,
    engine: Thread,
    device: Option<&str>,
) -> (Feeder, Renderer, Arc<Link>) {
    let capacity = config.buffer_frames.max(1024) * CHANNELS;
    let (producer, consumer) = RingBuffer::<f32>::new(capacity);
    let (instruction_tx, instruction_rx) = RingBuffer::<Tagged>::new(32);
    let (flush_tx, flush_rx) = triple_buffer::triple_buffer(&(Flush::default(), None));
    let link = Arc::new(Link {
        controls,
        sample_rate: config.sample_rate,
        cursor: AtomicU64::new(0),
        callback_frames: AtomicU32::new(0),
        fade_frames: AtomicU32::new(0),
        wake_at: AtomicU64::new(NONE),
        want_data: AtomicBool::new(false),
        pause_faded: AtomicBool::new(false),
        closed: AtomicBool::new(false),
        engine,
        consumer_waiting: AtomicBool::new(false),
        consumer: Mutex::new(None),
    });
    link.controls.tap.set_sample_rate(config.sample_rate);
    link.controls.latency.reset(config.sample_rate);
    link.controls.buffer_capacity.store(u32::try_from(capacity / CHANNELS).unwrap_or(u32::MAX), Ordering::Relaxed);
    link.controls.buffered_frames.store(0, Ordering::Relaxed);
    let feeder = Feeder {
        producer,
        instructions: instruction_tx,
        flushes: flush_tx,
        last_flush: Flush::default(),
        media: None,
        alignment: None,
        history: history::History::new(config.sample_rate, capacity, config.ramp_frames > 0),
        backlog: VecDeque::new(),
        link: Arc::clone(&link),
        epoch: 0,
        pushed: 0,
        carry: Vec::with_capacity(16_384),
        carry_start: 0,
        low_water: capacity / 2,
    };
    let volume = link.controls.volume();
    let plans = link.controls.open_dsp(device, config.sample_rate);
    let renderer = Renderer {
        consumer,
        instructions: instruction_rx,
        flushes: flush_rx,
        link: Arc::clone(&link),
        cursor: 0,
        flush: None,
        reset_after_fade: false,
        epoch: 0,
        cuts: Cuts::default(),
        end_at: None,
        dsp: Box::new(Processor::new(*plans.output_buffer())),
        plans,
        fade: Fade::new(config.ramp_frames),
        tail: None,
        volume,
        volume_target: volume,
        volume_step: 0.0,
        volume_left: 0,
        volume_ramp: config.volume_ramp_frames,
        expect_gap: true,
        starved: false,
        wake_notified: NONE,
        low_water: capacity / 2,
        prefill: ((u64::from(config.sample_rate) * PREFILL_MS / 1000) as usize).min(capacity / CHANNELS / 4),
        recording: false,
    };
    (feeder, renderer, link)
}

// ---------------------------------------------------------------------------------------------
// The engine's end
// ---------------------------------------------------------------------------------------------

/// Keep preparation separate from the cut. Reopening or seeking the
/// decoder can fail, in which case playback continues untouched.
pub(crate) struct Retime {
    pub(crate) end: u64,
    prepared: Option<Box<(u64, FilterHistory)>>,
}

/// The engine thread's end of a stream.
pub(crate) struct Feeder {
    producer: Producer<f32>,
    instructions: Producer<Tagged>,
    flushes: triple_buffer::Input<(Flush, Option<FilterHistory>)>,
    last_flush: Flush,
    history: history::History,
    media: Option<history::MediaHistory>,
    alignment: Option<FilterHistory>,
    /// Instructions that did not fit into the ring yet.
    backlog: VecDeque<Tagged>,
    link: Arc<Link>,
    /// Epoch of the last flush.
    epoch: u16,
    /// Frames pushed into the ring buffer.
    pushed: u64,
    /// Samples produced but not pushed yet because the ring buffer was full.
    carry: Vec<f32>,
    carry_start: usize,
    low_water: usize,
}

impl Feeder {
    /// Live sources can skip samples that would otherwise wait in the carry buffer.
    pub(crate) fn free_frames(&self) -> usize {
        self.producer.slots() / CHANNELS
    }

    /// Stream position after everything produced so far.
    pub(crate) fn produced(&self) -> u64 {
        self.pushed + ((self.carry.len() - self.carry_start) / CHANNELS) as u64
    }

    /// Where new audio should pick up after a live speed change. Include both samples
    /// submitted to the device and those the renderer will use to finish the old ramp.
    fn fade_end(&self) -> u64 {
        let cursor = self.link.cursor();
        let fade = self.link.fade_frames.load(Ordering::Relaxed);
        (cursor + u64::from(fade)).min(self.pushed)
    }

    pub(crate) fn remember_input(&mut self, start: u64, offset: u64, speed: crate::PlaybackSpeed, samples: &[f32]) {
        history::MediaHistory::record(&mut self.media, &self.history, start, offset, speed, samples);
    }

    /// Snapshot just the input the listener heard, excluding both kinds of buffering.
    pub(crate) fn warmup(&self) -> Option<Warmup> {
        let needs_history = {
            let dsp = self.link.controls.dsp.lock().unwrap_or_else(PoisonError::into_inner);
            std::iter::once(&dsp.profiles.fallback).chain(dsp.profiles.outputs.values()).any(|p| {
                let settings = &p.settings;
                settings.compressor.enabled || (settings.eq_enabled && settings.bands.iter().any(|b| b.enabled))
            })
        };
        if !needs_history {
            return None;
        }
        let cursor = self.link.cursor();
        let heard = cursor.saturating_sub(self.link.controls.latency.frames());
        // A speed change has already removed these frames from the history
        // even if the device closes before the renderer skips them.
        let skipped = self.last_flush.to.saturating_sub(cursor.max(self.last_flush.fade_until));
        let ahead = self.pushed.saturating_sub(skipped).saturating_sub(heard);
        self.media
            .as_ref()
            .and_then(|media| media.before(heard, &self.history, ahead))
            .or_else(|| self.history.before(ahead))
    }

    /// Prime the new processor from recent dry audio, without enqueueing it again.
    pub(crate) fn resume_at(&mut self, renderer: &mut Renderer, warmup: Option<&Warmup>) {
        renderer.fade.jump(false);
        if let Some(warmup) = warmup
            && let Ok(mut input) = warmup.at_rate(self.link.sample_rate())
        {
            self.history.record(&input);
            renderer.dsp.process(&mut input);
        }
    }

    /// Queue interleaved stereo samples and push what fits.
    pub(crate) fn push(&mut self, samples: &[f32]) {
        if self.carry_start == self.carry.len() {
            self.carry.clear();
            self.carry_start = 0;
            self.pump_instructions();
            let pushed = Self::write(&mut self.producer, samples, &self.link);
            self.pushed += (pushed / CHANNELS) as u64;
            self.history.record(&samples[..pushed]);
            self.carry.extend_from_slice(&samples[pushed..]);
        } else {
            self.carry.extend_from_slice(samples);
            self.pump();
        }
    }

    /// Write whole frames straight from the decoder or from a previous block's tail.
    fn write(producer: &mut Producer<f32>, samples: &[f32], link: &Link) -> usize {
        let fit = (producer.slots() / CHANNELS * CHANNELS).min(samples.len());
        if fit == 0 {
            return 0;
        }
        let (_, rest) = producer.push_partial_slice(&samples[..fit]);
        link.wake_consumer();
        fit - rest.len()
    }

    /// Push queued samples and instructions as far as they fit. Returns `true` when no samples
    /// are left waiting, which means the engine may produce more.
    pub(crate) fn pump(&mut self) -> bool {
        self.pump_instructions();
        let waiting = &self.carry[self.carry_start..];
        if !waiting.is_empty() {
            let pushed = Self::write(&mut self.producer, waiting, &self.link);
            self.history.record(&waiting[..pushed]);
            self.carry_start += pushed;
            self.pushed += (pushed / CHANNELS) as u64;
        }
        self.carry_start == self.carry.len()
    }

    fn pump_instructions(&mut self) {
        while let Some(&instruction) = self.backlog.front() {
            if self.instructions.push(instruction).is_err() {
                break;
            }
            self.backlog.pop_front();
        }
    }

    /// Prepare to sleep until the renderer has drained the ring buffer to the low-water mark.
    /// Returns `false` when it already has, in which case the engine must not sleep.
    pub(crate) fn sleep_until_low(&self) -> bool {
        self.link.want_data.store(true, Ordering::SeqCst);
        // Pairs with the fence in `Renderer::process`: the flag is visible before the fill
        // level is read.
        fence(Ordering::SeqCst);
        let filled = self.producer.buffer().capacity() - self.producer.slots();
        if filled <= self.low_water {
            self.link.want_data.store(false, Ordering::SeqCst);
            return false;
        }
        true
    }

    /// Drop everything that has not been played yet. Returns the position at which new audio
    /// continues.
    pub(crate) fn flush(&mut self, fade_out: bool, fade_in: bool, boundary: Option<u64>) -> u64 {
        self.media = None;
        self.alignment = None;
        self.history.clear();
        self.replace_buffer(fade_out, fade_in, boundary, self.last_flush.discontinuity.wrapping_add(1))
    }

    /// Warming a long filter chain can outlast the fade at high sample
    /// rates. Let the old audio play, then choose the cut using a fresh
    /// cursor. Only the intervening frames remain to process.
    pub(crate) fn prepare_retime(&self) -> Retime {
        let prepared = self.media.as_ref().and_then(|media| {
            let at = self.fade_end();
            let discarded = self.pushed.saturating_sub(at.max(self.last_flush.to));
            let (frame, input) = media.whole_frames(at, &self.history, discarded)?;
            let plan = {
                let dsp = self.link.controls.dsp.lock().unwrap_or_else(PoisonError::into_inner);
                dsp.output.as_ref()?.plan
            };
            FilterHistory::prepare(plan, &input.samples).map(|state| Box::new((frame, state)))
        });
        Retime { end: self.fade_end(), prepared }
    }

    /// Repeated edits at the same frame share the correction.
    pub(crate) fn commit_retime(&mut self, change: Retime) {
        let end = change.end;
        let discarded = self.pushed.saturating_sub(end.max(self.last_flush.to));
        self.history.discard_tail(discarded);
        if end > self.last_flush.to {
            self.alignment = None;
        }
        let Some(media) = self.media.take() else { return };
        let Some(input) = media.before(end, &self.history, 0) else { return };
        self.history.clear();
        self.history.record(&input.samples);
        if let Some(prepared) = change.prepared {
            let (frame, state) = *prepared;
            self.alignment = media.catch_up(state, frame, end);
        }
    }

    pub(crate) fn retime(&mut self, end: u64) -> u64 {
        self.replace_buffer(end > self.link.cursor(), true, Some(end), self.last_flush.discontinuity)
    }

    fn replace_buffer(&mut self, fade_out: bool, fade_in: bool, boundary: Option<u64>, discontinuity: u32) -> u64 {
        self.carry.clear();
        self.carry_start = 0;
        self.backlog.clear();
        self.epoch = self.epoch.wrapping_add(1);
        let mut fade_until = if fade_out { boundary.unwrap_or(self.pushed).min(self.pushed) } else { 0 };
        // A second replacement can arrive before the first reaches the output. It
        // must never extend the original fade into audio that was already dropped.
        if self.link.cursor() < self.last_flush.to {
            fade_until = fade_until.min(self.last_flush.fade_until);
        }
        let flush = Flush { to: self.pushed, fade_until, epoch: self.epoch, discontinuity, fade_out, fade_in };
        self.last_flush = flush;
        self.flushes.write((flush, self.alignment.clone()));
        self.link.wake_consumer();
        self.pushed
    }

    /// Drop everything produced from `position` on, without touching what comes before it.
    /// Returns the position at which new audio continues.
    pub(crate) fn truncate(&mut self, position: u64) -> u64 {
        if position >= self.produced() {
            return self.produced();
        }
        if position >= self.pushed {
            // The unwanted frames never reached the ring buffer.
            let keep = (position - self.pushed) as usize * CHANNELS;
            self.carry.truncate(self.carry_start + keep);
            return position;
        }
        self.carry.clear();
        self.carry_start = 0;
        self.media = None;
        self.alignment = None;
        self.history.clear();
        self.instruct(Instruction::Cut { from: position, to: self.pushed });
        self.pushed
    }

    /// Announce that nothing follows what was produced so far.
    pub(crate) fn end(&mut self) {
        self.instruct(Instruction::End { at: self.produced() });
    }

    /// Take back the end announced last: more audio follows. Without this, a renderer that
    /// reached the end before the new audio could be pushed (the ring buffer still held audio
    /// that a cut drops) would take the stream for ended and start again only after a gap.
    pub(crate) fn resume(&mut self) {
        self.instruct(Instruction::Continue);
    }

    fn instruct(&mut self, instruction: Instruction) {
        self.backlog.push_back(Tagged { epoch: self.epoch, instruction });
        self.pump();
        self.link.wake_consumer();
    }
}

// ---------------------------------------------------------------------------------------------
// The output's end
// ---------------------------------------------------------------------------------------------

/// A raised-cosine-like ramp between silence and full level, counted in frames.
#[derive(Clone, Copy)]
struct Fade {
    position: u32,
    length: u32,
    rising: bool,
    instant: bool,
    // When a flush shortens the fade, keep the same starting level.
    fall_scale: f32,
}

impl Fade {
    fn new(ramp_frames: u32) -> Self {
        let length = ramp_frames.max(1);
        Self { position: length, length, rising: true, instant: ramp_frames == 0, fall_scale: 1.0 }
    }

    fn is_silent(&self) -> bool {
        self.position == 0
    }

    fn is_full(&self) -> bool {
        self.position == self.length
    }

    fn jump(&mut self, full: bool) {
        self.fall_scale = 1.0;
        self.rising = full;
        self.position = if full { self.length } else { 0 };
    }

    fn aim(&mut self, full: bool) {
        self.rising = full;
        if self.instant {
            self.jump(full);
        }
    }

    /// Stretch the remaining shape over the frames that belong to this track.
    fn finish_within(&mut self, frames: u64) {
        self.aim(false);
        if frames > 0 && frames < u64::from(self.position) {
            self.fall_scale *= self.position as f32 / frames as f32;
            self.position = frames as u32;
        }
    }

    /// Frames until the ramp reaches what it aims at.
    fn left(&self) -> usize {
        (if self.rising { self.length - self.position } else { self.position }) as usize
    }

    /// Advance by one frame and return its gain.
    fn next(&mut self) -> f32 {
        if self.rising {
            self.position = (self.position + 1).min(self.length);
        } else {
            self.position = self.position.saturating_sub(1);
        }
        let x = self.position as f32 * self.fall_scale / self.length as f32;
        x * x * (3.0 - 2.0 * x)
    }
}

/// Cuts that playback has not reached yet, in stream order. More than one can be pending only
/// when the upcoming tracks are replaced several times within the buffered second or two.
#[derive(Default)]
struct Cuts {
    pending: [(u64, u64); 4],
    len: usize,
}

impl Cuts {
    fn first(&self) -> Option<(u64, u64)> {
        (self.len > 0).then(|| self.pending[0])
    }

    fn pop(&mut self) {
        self.pending.copy_within(1.., 0);
        self.len = self.len.saturating_sub(1);
    }

    fn clear(&mut self) {
        self.len = 0;
    }

    /// Add a cut. A cut that starts where an earlier one starts, or inside it, extends that
    /// one. Returns `false` when there is no room.
    fn add(&mut self, from: u64, to: u64) -> bool {
        // Later cuts replace audio that the new one drops as well.
        while self.len > 0 && self.pending[self.len - 1].0 >= from {
            self.len -= 1;
        }
        if self.len > 0 && self.pending[self.len - 1].1 >= from {
            self.pending[self.len - 1].1 = to;
            return true;
        }
        if self.len == self.pending.len() {
            return false;
        }
        self.pending[self.len] = (from, to);
        self.len += 1;
        true
    }
}

/// Why a render call stopped before its buffer was full.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stop {
    Full,
    Starved,
    Paused,
    Ended,
}

/// The state of the stream after a pull.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StreamState {
    /// The buffer was filled; more may follow.
    Running,
    /// The engine has not produced the next frames yet.
    Waiting,
    /// Playback is paused.
    Paused,
    /// The stream has ended. It continues if the engine is given more to play.
    Ended,
    /// The engine closed this output: stop pulling.
    Closed,
}

/// The result of [`Renderer::pull`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pulled {
    /// Frames written to the front of the buffer.
    pub frames: usize,
    /// Why no more was written, or [`StreamState::Running`].
    pub state: StreamState,
}

/// An output's end of the engine's stream: the source of the audio to play.
///
/// An [`Output`](crate::output::Output) receives a renderer when it is opened and calls it
/// whenever it needs audio. The audio is interleaved stereo `f32` at the output's sample rate,
/// with pause and seek ramps and the volume already applied.
///
/// A device calls [`render`](Self::render) from its audio callback: it always fills the buffer
/// (with silence when there is nothing to play), and it never locks, allocates or blocks. An
/// output without a clock (a file) calls [`pull_blocking`](Self::pull_blocking) from a thread
/// of its own, which waits for the engine instead of inserting silence.
pub struct Renderer {
    consumer: Consumer<f32>,
    instructions: Consumer<Tagged>,
    flushes: triple_buffer::Output<(Flush, Option<FilterHistory>)>,
    link: Arc<Link>,
    /// Stream position of the next frame to play.
    cursor: u64,
    flush: Option<Flush>,
    reset_after_fade: bool,
    /// Epoch of the last flush taken.
    epoch: u16,
    cuts: Cuts,
    end_at: Option<u64>,
    dsp: Box<Processor>,
    plans: triple_buffer::Output<DspPlan>,
    fade: Fade,
    // Last wanted sample of a queue that ended before its shortest smooth fade.
    tail: Option<([f32; CHANNELS], Fade)>,
    volume: f32,
    volume_target: f32,
    volume_step: f32,
    volume_left: u32,
    volume_ramp: u32,
    /// Running dry is expected: nothing was played since the start, a flush or the end.
    expect_gap: bool,
    /// In a dry spell that was already counted as an underrun.
    starved: bool,
    wake_notified: u64,
    /// Fill level in samples at which the engine is woken to produce more.
    low_water: usize,
    /// Frames a device waits for before it starts playing after a gap.
    prefill: usize,
    /// The spectrum tap records what this call renders.
    recording: bool,
}

impl Renderer {
    /// The closed output is silent even if it missed the last callback of a fade.
    /// A seek or track change while suspended must never replay that release.
    #[cfg(target_os = "linux")]
    pub(crate) fn suspend(&mut self) {
        self.fade.jump(false);
        self.tail = None;
        self.link.fade_frames.store(0, Ordering::Relaxed);
    }

    /// A short interactive sound may be the only packet the panel sends.
    pub(crate) fn disable_prefill(&mut self) {
        self.prefill = 0;
    }

    /// Sample rate of the stream.
    pub fn sample_rate(&self) -> u32 {
        self.link.sample_rate
    }

    pub(crate) fn set_device_timing(&self, latency: u32, callback_frames: usize) {
        self.link.callback_frames.store(callback_frames as u32, Ordering::Relaxed);
        self.set_latency(latency);
    }

    /// Tell the engine how many frames lie between this renderer and the listener's ears, so
    /// that the reported playback position and the spectrum tap follow what is being heard.
    /// A device calls it from every callback with what the system reports; an output that
    /// never calls it counts as having no latency. Realtime-safe.
    pub fn set_latency(&self, frames: u32) {
        self.link.controls.latency.report(frames);
    }

    /// Fill `out` (interleaved stereo, an even number of samples) for a device callback. What
    /// cannot be filled with audio is filled with silence. Returns the frames of audio written.
    ///
    /// Realtime-safe: no locks, no allocation, no blocking.
    pub fn render(&mut self, out: &mut [f32]) -> usize {
        let (mut frames, _) = self.process(out, true);
        // The replacement decoder can still be opening. Finish the release on
        // the device clock without advancing the new track or its position.
        if let Some((_, fade)) = self.tail {
            let count = fade.left().min(out.len() / CHANNELS - frames);
            let release = &mut out[frames * CHANNELS..(frames + count) * CHANNELS];
            release.fill(0.0);
            self.mix_tail(release);
            self.apply_level(release, self.recording);
            frames += count;
        }
        let silence = &mut out[frames * CHANNELS..];
        silence.fill(0.0);
        // The tap hands out what is heard, which is what was rendered a latency ago: the
        // silence of a pause has to reach it too, or a visualizer would hold the last music
        // it saw.
        if self.recording && !silence.is_empty() {
            self.link.controls.tap.record(silence, 1.0);
        }
        frames
    }

    /// Write the audio that is ready now to the front of `out` (interleaved stereo) and report
    /// why there is no more. Never inserts silence and never waits.
    pub fn pull(&mut self, out: &mut [f32]) -> Pulled {
        if self.link.closed.load(Ordering::Acquire) {
            return Pulled { frames: 0, state: StreamState::Closed };
        }
        let (frames, stop) = self.process(out, false);
        let state = match stop {
            Stop::Full => StreamState::Running,
            Stop::Starved => StreamState::Waiting,
            Stop::Paused => StreamState::Paused,
            Stop::Ended => StreamState::Ended,
        };
        Pulled { frames, state }
    }

    /// Like [`pull`](Self::pull), but waits for the engine while the stream is merely behind,
    /// so that the buffer is filled unless playback is paused, has ended or the output was
    /// closed. With `wait_when_idle`, it also waits through pauses and past the end of the
    /// stream, and returns less than a full buffer only when the output was closed.
    ///
    /// Blocks the calling thread: not for audio callbacks.
    pub fn pull_blocking(&mut self, out: &mut [f32], wait_when_idle: bool) -> Pulled {
        let mut done = 0;
        loop {
            let pulled = self.pull(&mut out[done * CHANNELS..]);
            done += pulled.frames;
            let wait = match pulled.state {
                StreamState::Running | StreamState::Closed => false,
                StreamState::Waiting => true,
                // Deliver what was played up to the pause or the end before waiting there.
                StreamState::Paused | StreamState::Ended => wait_when_idle && done == 0,
            };
            if !wait {
                return Pulled { frames: done, state: pulled.state };
            }
            // Register, look again, then sleep: a wake-up between the two looks is not lost.
            *self.link.consumer.lock().unwrap_or_else(PoisonError::into_inner) = Some(thread::current());
            self.link.consumer_waiting.store(true, Ordering::SeqCst);
            // Pairs with the fence in `Link::wake_consumer`: without it, the loads below may
            // be served before the store is visible to the engine thread on weakly ordered
            // processors, and both sides would miss each other.
            fence(Ordering::SeqCst);
            let again = self.pull(&mut out[done * CHANNELS..]);
            done += again.frames;
            if again.frames == 0 && again.state == pulled.state {
                thread::park();
            }
        }
    }

    /// Take over the instructions the engine sent since the last call.
    fn take_instructions(&mut self) {
        self.take_flush();
        self.take_queued();
    }

    /// Take over a flush the engine made since the last look.
    fn take_flush(&mut self) {
        let previous = self.flushes.output_buffer().0.discontinuity;
        if self.flushes.update() {
            let mut flush = self.flushes.output_buffer().0;
            self.reset_after_fade |= flush.discontinuity != previous;
            if let Some((from, _)) = self.cuts.first() {
                flush.fade_until = flush.fade_until.min(from);
            }
            // A flush supersedes everything that concerned the audio it drops. If an earlier
            // flush is still fading out, the fade simply continues.
            self.flush = Some(flush);
            self.epoch = flush.epoch;
            self.cuts.clear();
            self.end_at = None;
        }
    }

    /// Take over the instructions in the queue.
    fn take_queued(&mut self) {
        while let Ok(Tagged { epoch, instruction }) = self.instructions.pop() {
            if epoch != self.epoch {
                // Sent after a flush that was not taken yet. The engine stored the flush
                // before it queued this, so it is visible now; it must be taken first, or it
                // would later wipe out what this instruction says.
                self.take_flush();
                if epoch != self.epoch {
                    // Sent before a flush: it concerns dropped audio.
                    continue;
                }
            }
            let floor = self.flush.map_or(self.cursor, |flush| flush.to.max(self.cursor));
            match instruction {
                // Instructions about audio that is being flushed or was played are stale.
                Instruction::End { at } if at >= floor => self.end_at = Some(at),
                Instruction::Continue => self.end_at = None,
                Instruction::Cut { from, to } if to > floor => {
                    if from < self.cursor || !self.cuts.add(from.max(floor), to) {
                        // Too late to be seamless: treat what is left as a flush.
                        self.reset_after_fade = true;
                        self.flush = Some(Flush {
                            to,
                            fade_until: to,
                            fade_out: true,
                            fade_in: false,
                            ..self.flushes.output_buffer().0
                        });
                        self.cuts.clear();
                    }
                    if self.end_at.is_some_and(|end| end < to) {
                        self.end_at = None;
                    }
                }
                _ => {}
            }
        }
    }

    fn update_volume(&mut self) {
        let target = self.link.controls.volume();
        if target != self.volume_target {
            self.volume_target = target;
            if self.volume_ramp == 0 || self.fade.is_silent() {
                self.volume = target;
                self.volume_left = 0;
            } else {
                self.volume_left = self.volume_ramp;
                self.volume_step = (target - self.volume) / self.volume_ramp as f32;
            }
        }
    }

    /// Drop up to `frames` frames from the ring buffer.
    fn discard(&mut self, frames: usize) {
        let frames = frames.min(self.consumer.slots() / CHANNELS);
        if let Ok(chunk) = self.consumer.read_chunk(frames * CHANNELS) {
            chunk.commit_all();
            self.cursor += frames as u64;
        }
    }

    /// Mix in the last sample of a short fade. Never read a sample from the dropped track.
    fn mix_tail(&mut self, out: &mut [f32]) {
        let Some((held, fade)) = self.tail.as_mut() else { return };
        for frame in out.as_chunks_mut::<CHANNELS>().0.iter_mut().take(fade.left()) {
            let gain = fade.next();
            frame[0] += held[0] * gain;
            frame[1] += held[1] * gain;
        }
        if fade.is_silent() {
            self.tail = None;
        }
    }

    /// Move `out.len() / 2` frames from the ring buffer to `out`, applying DSP, fade and volume.
    /// The caller made sure that many frames are in the ring buffer.
    fn play(&mut self, out: &mut [f32], record: bool) {
        match self.consumer.read_chunk(out.len()) {
            Ok(chunk) => {
                let (first, second) = chunk.as_slices();
                out[..first.len()].copy_from_slice(first);
                out[first.len()..].copy_from_slice(second);
                chunk.commit_all();
            }
            Err(_) => out.fill(0.0),
        }
        self.dsp.process(out);
        let last = self.flush.and_then(|flush| {
            let count = out.len() / CHANNELS;
            (self.cursor + count as u64 == flush.fade_until && self.fade.left() > count)
                .then(|| out.as_chunks::<CHANNELS>().0[count - 1])
        });
        if !(self.fade.is_full() && self.fade.rising) {
            for frame in out.as_chunks_mut::<CHANNELS>().0 {
                let gain = self.fade.next();
                frame[0] *= gain;
                frame[1] *= gain;
            }
        }
        self.mix_tail(out);
        if let Some(sample) = last {
            self.tail = Some((sample.map(|x| if x.is_finite() { x } else { 0.0 }), self.fade));
        }
        self.apply_level(out, record);
        self.cursor += (out.len() / CHANNELS) as u64;
        self.expect_gap = false;
        self.starved = false;
    }

    fn apply_level(&mut self, out: &mut [f32], record: bool) {
        if record {
            self.link.controls.tap.record(out, 1.0);
        }
        if self.volume_left > 0 {
            for frame in out.as_chunks_mut::<CHANNELS>().0 {
                if self.volume_left > 0 {
                    self.volume += self.volume_step;
                    self.volume_left -= 1;
                    if self.volume_left == 0 {
                        self.volume = self.volume_target;
                    }
                }
                frame[0] *= self.volume;
                frame[1] *= self.volume;
            }
        } else if self.volume != 1.0 {
            for sample in out.iter_mut() {
                *sample *= self.volume;
            }
        }
    }

    /// The common part of rendering and pulling. Returns the frames written to the front of
    /// `out` and why it stopped.
    fn process(&mut self, out: &mut [f32], realtime: bool) -> (usize, Stop) {
        let want = out.len() / CHANNELS;
        self.take_instructions();
        self.update_volume();
        let paused = self.link.controls.paused.load(Ordering::Relaxed);
        let audible = !self.fade.is_silent();
        // Keep only the last edit made in silence. A temporary bypass during
        // pause should not clear the compressor or filters before resuming.
        if (audible || !paused) && self.plans.update() {
            self.dsp.change_plan(*self.plans.output_buffer(), audible);
        }
        let was_fading_out = !self.fade.rising && !self.fade.is_silent();
        let record = self.link.controls.tap.advance(want);
        self.recording = record;

        let mut done = 0;
        let stop = loop {
            if done == want {
                break Stop::Full;
            }
            let available = self.consumer.slots() / CHANNELS;

            if let Some(flush) = self.flush {
                let stale = (flush.to.saturating_sub(self.cursor) as usize).min(available);
                if flush.fade_until > self.cursor && stale > 0 && !self.fade.is_silent() {
                    let left = flush.fade_until - self.cursor;
                    // Compress the fade by up to 8x. At the default 20 ms this leaves at
                    // least 2.5 ms to smooth a switch made on the very last sample.
                    self.fade.finish_within(left.max(u64::from(self.fade.length / 8)));
                    let n = (want - done).min(stale).min(self.fade.left()).min(left as usize);
                    if n > 0 {
                        self.play(&mut out[done * CHANNELS..(done + n) * CHANNELS], record);
                        done += n;
                        continue;
                    }
                }
                self.discard(stale);
                if self.cursor < flush.to {
                    // The engine pushes before it flushes, so this does not happen; if it did,
                    // waiting is the safe answer.
                    break Stop::Starved;
                }
                self.flush = None;
                // Only a new signal needs fresh filters and compression. A speed
                // edit drains the same signal through the end of the fade.
                if std::mem::take(&mut self.reset_after_fade) {
                    self.dsp.reset();
                } else if let Some(history) = &self.flushes.output_buffer().1 {
                    self.dsp.align_filters(history);
                }
                // When the stale audio ran out before its fade-out did (nothing was buffered
                // past what was just played), the new audio ramps in instead, so that a flush
                // never steps straight from one signal at full level to another. After the end
                // of the stream there is nothing to step from.
                let cut_short = flush.fade_out && !self.fade.is_silent() && !self.expect_gap;
                self.fade.jump(!(flush.fade_in || paused || cut_short));
                self.expect_gap = true;
                continue;
            }

            if let Some((from, to)) = self.cuts.first()
                && self.cursor >= from
            {
                self.discard(to.saturating_sub(self.cursor) as usize);
                if self.cursor < to {
                    break Stop::Starved;
                }
                self.cuts.pop();
                continue;
            }
            if let Some(end) = self.end_at
                && self.cursor >= end
            {
                if available > 0 {
                    // The engine was given more to play after it announced the end.
                    self.end_at = None;
                    continue;
                }
                break Stop::Ended;
            }

            let mut n = (want - done).min(available);
            let mut boundary_ahead = false;
            if let Some((from, _)) = self.cuts.first() {
                let until = (from - self.cursor) as usize;
                boundary_ahead |= until <= available;
                n = n.min(until);
            }
            if let Some(end) = self.end_at {
                let until = (end - self.cursor) as usize;
                boundary_ahead |= until <= available;
                n = n.min(until);
            }

            if paused {
                if self.fade.is_silent() {
                    break Stop::Paused;
                }
                self.fade.aim(false);
                n = n.min(self.fade.left());
                if n == 0 {
                    // Nothing left to fade with.
                    self.fade.jump(false);
                    break Stop::Paused;
                }
            } else {
                self.fade.aim(true);
                if n == 0 {
                    break Stop::Starved;
                }
                // A device does not start on a trickle of audio.
                if realtime && (self.expect_gap || self.starved) && available < self.prefill && !boundary_ahead {
                    break Stop::Starved;
                }
            }
            self.play(&mut out[done * CHANNELS..(done + n) * CHANNELS], record);
            done += n;
        };

        // A pulled output doesn't ask for silence during a pause. Drop any
        // remaining release there so it doesn't play on a later resume.
        if !realtime && matches!(stop, Stop::Paused | Stop::Ended) {
            self.tail = None;
        }
        match stop {
            Stop::Starved if realtime && !self.expect_gap => {
                let controls = &self.link.controls;
                if !self.starved {
                    self.starved = true;
                    controls.underruns.fetch_add(1, Ordering::Relaxed);
                    // Tell the engine: it reports the underrun and has work to do anyway.
                    self.link.engine.unpark();
                }
                controls.underrun_frames.fetch_add((want - done) as u64, Ordering::Relaxed);
                // Come back with a ramp instead of a step.
                self.fade.jump(false);
            }
            Stop::Ended => self.expect_gap = true,
            _ => {}
        }

        // The engine thread sets a flag and then looks at the progress made here; this thread
        // publishes its progress and then looks at the flags. A sequentially consistent fence
        // on each side (here, and in `Feeder::sleep_until_low`; the cursor and `wake_at` are
        // both sequentially consistent) guarantees that at least one of the two sees the
        // other, so a wake-up cannot be missed. The fence also orders the ring buffer's own
        // update, made just before, ahead of the loads below. A fence is a barrier
        // instruction, not a lock: it is realtime-safe.
        let fade = if self.fade.instant { 0 } else { self.fade.position };
        self.link.fade_frames.store(fade, Ordering::Relaxed);
        self.link.cursor.store(self.cursor, Ordering::SeqCst);
        // One relaxed store per call: what is left for the next callbacks.
        let buffered = u32::try_from(self.consumer.slots() / CHANNELS).unwrap_or(u32::MAX);
        self.link.controls.buffered_frames.store(buffered, Ordering::Relaxed);
        fence(Ordering::SeqCst);
        if self.link.want_data.load(Ordering::SeqCst)
            && self.consumer.slots() <= self.low_water
            && self.link.want_data.swap(false, Ordering::SeqCst)
        {
            self.link.engine.unpark();
        }
        // A fade can end exactly at the buffer boundary (Stop::Full), or run
        // out of samples on the next pull. Signal once, after publishing the cursor.
        if paused && (done > 0 || was_fading_out) && self.fade.is_silent() {
            self.link.pause_faded.store(true, Ordering::Release);
            self.link.engine.unpark();
        }
        let wake_at = self.link.wake_at.load(Ordering::SeqCst);
        if self.cursor >= wake_at && self.wake_notified != wake_at {
            self.wake_notified = wake_at;
            self.link.engine.unpark();
        }
        (done, stop)
    }
}

#[cfg(test)]
mod tests;

impl std::fmt::Debug for Renderer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Renderer")
            .field("sample_rate", &self.link.sample_rate)
            .field("cursor", &self.cursor)
            .finish_non_exhaustive()
    }
}
