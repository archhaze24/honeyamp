//! The playback engine: a queue of tracks played back to back into one output.
//!
//! # Threads
//!
//! - The **engine thread** owns the queue, the decoder, resampling, tempo, pitch and the
//!   output. It decodes ahead into a ring buffer, sleeps when the buffer is full and is woken
//!   by the output when the buffer has drained to half, by a command, or when playback reaches
//!   a track boundary. It never polls.
//! - A worker prepares one remote track at a time and wakes the engine when ready.
//! - The **audio thread** belongs to the device. It copies from the ring buffer, applies the
//!   EQ, compressor, ramps and volume, and counts what it played. It never locks, allocates
//!   or blocks.
//! - **Callers** talk to the engine through [`Engine`], from any thread. Commands are queued
//!   and return at once. Pause, volume and DSP changes reach the audio thread directly,
//!   without waiting for the engine thread.
//!
//! # Gapless playback
//!
//! Tracks are decoded one after the other into the same stream, and the next file is opened
//! before the current one ends. At a track change nothing is ramped or altered: the last frame
//! of one track is followed by the first frame of the next. When the output runs at another
//! sample rate than the files, one resampler session spans all consecutive tracks of the same
//! rate, so a boundary inside an album leaves no trace in the resampled stream either. Between
//! two tracks of different rates the session ends with its exact tail and a new one starts.
//! Tempo and pitch processing spans the same sessions, after resampling to the output rate.
//!
//! The queue may change after the audio that follows the current track was produced: tracks
//! appended after the end of the stream was announced, or upcoming tracks replaced. As long as
//! the output has not reached the change, the stream is taken back to its state right after
//! the last track that stays, resampler included, and goes on from there. The result is the
//! same, sample for sample, as if the final queue had been given from the start.
//!
//! # Gain
//!
//! Each track is played with the linear gain its [`Track`] carries, applied to the decoded
//! `f32` samples before resampling. That is the earliest point, which makes the gain exact at
//! track boundaries (every frame of a track gets that track's gain, however the resampler
//! smears the boundary), keeps the audio thread free of per-track state, and leaves a track
//! with a gain of 1.0 bit-exact. The volume is a separate, later stage on the audio thread.

mod core;
mod opening;
#[cfg(test)]
mod stream_tests;
mod timeline;

use std::path::PathBuf;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, SyncSender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle, Thread};
use std::time::Duration;

use self::opening::Cancellation;
pub use self::timeline::Position;
use self::timeline::Timeline;
use crate::analysis::SpectrumTap;
use crate::decode::StreamSource;
use crate::dsp::{DspProfile, DspProfiles, DspSettings};
use crate::error::EngineError;
use crate::event::Event;
use crate::output::Output;
use crate::pipeline::Controls;
use crate::speed::PlaybackSpeed;

/// The caller's name for one entry of the queue, used in commands and events.
///
/// Give every queue entry its own id, also when the same file is queued twice.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TrackId(pub u64);

/// Identifies one track-specific seek, including repeated seeks to the same position.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SeekId {
    track: TrackId,
    serial: u64,
}

impl SeekId {
    /// The play this seek targets.
    pub fn track(self) -> TrackId {
        self.track
    }
}

/// One entry of the queue.
#[derive(Clone, Debug)]
pub struct Track {
    /// The caller's id, reported back in events.
    pub id: TrackId,
    /// The file to play, or a display name for errors when playing a stream.
    pub path: PathBuf,
    /// An alternative to opening the file at `path`.
    pub stream: Option<Arc<dyn StreamSource>>,
    /// Linear gain for this track, usually from [`loudness::resolve`](crate::loudness::resolve).
    /// 1.0 leaves the samples untouched, bit for bit. A gain that is not a finite number plays
    /// at unity.
    pub gain: f32,
}

impl PartialEq for Track {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id && self.gain == other.gain && self.same_source(other)
    }
}

impl Track {
    /// A track played without any gain.
    pub fn new(id: u64, path: impl Into<PathBuf>) -> Self {
        Self { id: TrackId(id), path: path.into(), stream: None, gain: 1.0 }
    }

    /// Play a seekable stream. The path is used only in diagnostics.
    pub fn with_stream(mut self, stream: Arc<dyn StreamSource>) -> Self {
        self.stream = Some(stream);
        self
    }

    fn same_source(&self, other: &Self) -> bool {
        self.path == other.path
            && match (&self.stream, &other.stream) {
                (None, None) => true,
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                _ => false,
            }
    }

    /// The same track with a linear gain.
    pub fn with_gain(mut self, gain: f32) -> Self {
        self.gain = gain;
        self
    }
}

/// What the engine does when the system moves to another output device while playing, for
/// example when headphones are unplugged.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DeviceChange {
    /// Keep playing on the new device.
    #[default]
    Continue,
    /// Move to the new device and pause.
    Pause,
}

/// How far the sound reaching the listener is behind what the engine renders: the delay
/// that [`Engine::position`] and the [`SpectrumTap`] allow for. See
/// [`Engine::set_output_delay`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputDelay {
    /// What the output reports ([`Engine::output_latency`]), plus a correction in
    /// milliseconds: positive when the sound comes later than the system says, as it often
    /// does with Bluetooth headphones.
    Reported {
        /// Added to the report, in milliseconds.
        correction_ms: i32,
    },
    /// A fixed delay in milliseconds, whatever the output reports.
    Fixed {
        /// The delay, in milliseconds.
        ms: u32,
    },
}

impl OutputDelay {
    /// The longest delay believed, and the largest correction either way, in milliseconds:
    /// longer values are taken as this.
    pub const MAX_MS: u32 = crate::pipeline::MAX_DELAY_MS;
}

impl Default for OutputDelay {
    /// The report as it is.
    fn default() -> Self {
        Self::Reported { correction_ms: 0 }
    }
}

/// Settings of an [`Engine`].
#[derive(Clone, Debug, PartialEq)]
pub struct EngineConfig {
    /// How much audio is decoded ahead of the output. More rides out longer stalls of the
    /// disk; it does not delay seeking, pausing or the volume.
    pub buffer: Duration,
    /// Length of the ramp that fades playback out and in at a pause, a seek, a skip or a stop,
    /// so that they never click. Zero switches the ramps off.
    pub ramp: Duration,
    /// How long a volume change takes to arrive.
    pub volume_ramp: Duration,
    /// The volume at the start: a linear factor, 1.0 for full level.
    pub volume: f32,
    /// What to do when the output device changes while playing.
    pub device_change: DeviceChange,
    /// How long playback stays paused or stopped before the output is told to stop pulling, so
    /// that an idle player does not keep the audio hardware awake.
    pub idle_suspend: Duration,
    /// How long before the end of a track the next file is opened.
    pub preopen: Duration,
}

impl Default for EngineConfig {
    fn default() -> Self {
        Self {
            buffer: Duration::from_secs(2),
            ramp: Duration::from_millis(20),
            volume_ramp: Duration::from_millis(30),
            volume: 1.0,
            device_change: DeviceChange::Continue,
            idle_suspend: Duration::from_secs(3),
            preopen: Duration::from_secs(5),
        }
    }
}

/// Whether audio is playing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaybackState {
    /// Nothing is loaded.
    Stopped,
    /// A track is playing.
    Playing,
    /// A track is loaded and silent.
    Paused,
}

impl PlaybackState {
    fn from_u8(raw: u8) -> Self {
        match raw {
            1 => Self::Playing,
            2 => Self::Paused,
            _ => Self::Stopped,
        }
    }
}

/// A place in a track to move to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Place {
    Frame(u64),
    Time(Duration),
}

pub(crate) enum Command {
    Play { tracks: Vec<Track>, start: Option<Place>, paused: bool, cancelled: Arc<Cancellation> },
    SetUpcoming(Vec<Track>),
    Append(Vec<Track>),
    Pause,
    Resume,
    TogglePause,
    Stop(Arc<Cancellation>),
    Next,
    JumpTo(TrackId),
    Seek(Option<SeekId>, Place),
    SeekByMillis(Option<SeekId>, i64),
    SetGain(TrackId, f32),
    SetSpeed(PlaybackSpeed),
    SetDeviceChange(DeviceChange),
    Sync(SyncSender<()>),
    Shutdown,
}

/// How the engine is doing, read from any thread: see [`Engine::stats`].
#[derive(Clone)]
pub struct EngineStats {
    controls: Arc<Controls>,
    engine: std::sync::Weak<Shared>,
}

/// A reading of [`EngineStats`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct EngineReading {
    /// Times the output ran dry while playing, since the engine started.
    pub underruns: u64,
    /// The audio decoded ahead of the device; zero before anything played.
    pub buffered: Duration,
    /// How much audio the buffer between the decoder and the device holds.
    pub buffer_capacity: Duration,
    /// What the output reports as its latency; `None` before it reported.
    pub output_latency: Option<Duration>,
    /// The delay the position and the spectrum allow for.
    pub presentation_delay: Duration,
}

impl EngineStats {
    /// Read the audible position under the same short lock as [`Engine::position`].
    /// The handle does not keep the engine or its audio output alive.
    pub fn position(&self) -> Option<Position> {
        self.engine.upgrade()?.timeline().position()
    }

    /// The counters now. A few relaxed loads: cheap enough for every frame.
    pub fn read(&self) -> EngineReading {
        let controls = &self.controls;
        let rate = f64::from(controls.latency.rate().max(1));
        let time = |frames: u32| Duration::from_secs_f64(f64::from(frames) / rate);
        EngineReading {
            underruns: controls.underruns.load(Ordering::Relaxed),
            buffered: time(controls.buffered_frames.load(Ordering::Relaxed)),
            buffer_capacity: time(controls.buffer_capacity.load(Ordering::Relaxed)),
            output_latency: controls.latency.reported(),
            presentation_delay: controls.latency.delay(),
        }
    }
}

/// What the engine thread shares with the [`Engine`] handle.
pub(crate) struct Shared {
    pub(crate) controls: Arc<Controls>,
    pub(crate) timeline: Mutex<Timeline>,
    state: AtomicU8,
}

impl Shared {
    pub(crate) fn set_state(&self, state: PlaybackState) {
        self.state.store(state as u8, Ordering::Release);
    }

    pub(crate) fn timeline(&self) -> std::sync::MutexGuard<'_, Timeline> {
        self.timeline.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The playback engine.
///
/// The engine plays a queue of [`Track`]s gaplessly into one [`Output`] and reports what
/// happens as [`Event`]s. It does not read tags and keeps no history: the caller owns the play
/// queue and hands the engine the track to play and the ones that follow.
///
/// All methods return at once; the work happens on the engine's thread and its results arrive
/// as events. Dropping the engine stops playback and closes the output.
///
/// ```no_run
/// use honeyamp_audio::output::DeviceOutput;
/// use honeyamp_audio::{Engine, EngineConfig, Event, Track};
///
/// let (engine, events) = Engine::with_channel(EngineConfig::default(), DeviceOutput::new())?;
/// engine.play(vec![Track::new(1, "01. first.flac"), Track::new(2, "02. second.flac")]);
/// for event in events {
///     match event {
///         Event::TrackStarted { id, .. } => println!("now playing {id:?}"),
///         Event::QueueEnded => break,
///         _ => {}
///     }
/// }
/// # Ok::<(), honeyamp_audio::EngineError>(())
/// ```
pub struct Engine {
    commands: Sender<Command>,
    next_seek: AtomicU64,
    cancelled: Mutex<Arc<Cancellation>>,
    speed: Mutex<PlaybackSpeed>,
    thread: Thread,
    shared: Arc<Shared>,
    worker: Option<JoinHandle<()>>,
}

impl Engine {
    /// Start an engine that plays into `output` and reports to `on_event`.
    ///
    /// `on_event` runs on the engine's thread and must not block: forward the event to where
    /// it is handled. Nothing is opened until something is played.
    pub fn start(
        config: EngineConfig,
        output: impl Output + 'static,
        on_event: impl FnMut(Event) + Send + 'static,
    ) -> Result<Self, EngineError> {
        let (commands, receiver) = mpsc::channel();
        let shared = Arc::new(Shared {
            controls: Arc::new(Controls::new(config.volume)),
            timeline: Mutex::new(Timeline::default()),
            state: AtomicU8::new(PlaybackState::Stopped as u8),
        });
        let cancelled = Arc::default();
        let core = core::Core::new(
            config,
            Box::new(output),
            Box::new(on_event),
            receiver,
            Arc::clone(&shared),
            Arc::clone(&cancelled),
        );
        let worker = thread::Builder::new().name("ha-decode".into()).spawn(move || core.run())?;
        Ok(Self {
            commands,
            next_seek: AtomicU64::default(),
            cancelled: Mutex::new(cancelled),
            speed: Mutex::default(),
            thread: worker.thread().clone(),
            shared,
            worker: Some(worker),
        })
    }

    /// Like [`start`](Self::start), with the events delivered through a channel.
    pub fn with_channel(
        config: EngineConfig,
        output: impl Output + 'static,
    ) -> Result<(Self, Receiver<Event>), EngineError> {
        let (sender, receiver) = mpsc::channel();
        let engine = Self::start(config, output, move |event| {
            // Nobody listening is not an error.
            let _ = sender.send(event);
        })?;
        Ok((engine, receiver))
    }

    fn send(&self, command: Command) {
        // The engine thread only goes away in `drop`.
        if self.commands.send(command).is_ok() {
            self.thread.unpark();
        }
    }

    // Signal blocked readers from the caller's thread. Serialize replacements so concurrent
    // callers always cancel the flag sent with the previous queue.
    fn replace_queue(&self, command: impl FnOnce(Arc<Cancellation>) -> Command) {
        let mut flag = self.cancelled.lock().unwrap_or_else(PoisonError::into_inner);
        flag.cancel();
        *flag = Arc::default();
        self.send(command(Arc::clone(&flag)));
    }

    /// Drop whatever is playing and queued, and play `tracks` from the first one. What was
    /// playing fades out first.
    pub fn play(&self, tracks: Vec<Track>) {
        self.replace_queue(|cancelled| Command::Play { tracks, start: None, paused: false, cancelled });
    }

    /// Like [`play`](Self::play), starting `position` into the first track, and paused if
    /// `paused` is set. This is how a session is restored.
    pub fn play_from(&self, tracks: Vec<Track>, position: Duration, paused: bool) {
        self.replace_queue(|cancelled| Command::Play { tracks, start: Some(Place::Time(position)), paused, cancelled });
    }

    /// Replace everything that follows the current track. An empty list clears the queue: the
    /// current track then plays to its end and the engine stops.
    ///
    /// The track that is playing is not touched, also when the next one was already buffered,
    /// and the stream comes out exactly as if the new list had followed it from the start. A
    /// following track that has begun to sound, or is about to within a quarter of a second,
    /// counts as current: it stays. A track that stays is never played twice: wherever the new
    /// list names its id, that entry is left out. Tracks already buffered that the new list
    /// starts with (same id, file and gain) are kept as they are.
    ///
    /// Right after [`play`](Self::play), before its first track is decoded, that track is the
    /// current one and stays, as it does while there is no output.
    pub fn set_upcoming(&self, tracks: Vec<Track>) {
        self.send(Command::SetUpcoming(tracks));
    }

    /// Add tracks to the end of the queue. Tracks added before the end of the last one is
    /// heard follow it exactly as if they had been queued from the start.
    pub fn append(&self, tracks: Vec<Track>) {
        self.send(Command::Append(tracks));
    }

    /// Fade out and hold. Nothing is lost: [`resume`](Self::resume) continues with the very
    /// next frame.
    pub fn pause(&self) {
        // Acts on the audio thread at once; the engine thread follows up.
        self.shared.controls.paused.store(true, Ordering::Release);
        self.send(Command::Pause);
    }

    /// Toggle after processing earlier commands, even when opening the output
    /// or applying a previous pause is still in progress.
    pub fn toggle_pause(&self) {
        self.send(Command::TogglePause);
    }

    /// Continue after a pause. On a stopped engine with tracks queued, start playing them.
    pub fn resume(&self) {
        self.send(Command::Resume);
    }

    /// Fade out, drop the queue and close the session. The current track is reported as
    /// skipped.
    pub fn stop(&self) {
        self.replace_queue(Command::Stop);
    }

    /// Skip to the next track. On the last track, playback ends.
    pub fn next(&self) {
        self.send(Command::Next);
    }

    /// Skip to the queued track `id`, dropping the ones before it. Asking for the current
    /// track restarts it; an id that is not queued is ignored.
    pub fn jump_to(&self, id: TrackId) {
        self.send(Command::JumpTo(id));
    }

    /// Move to `position` in the current track. Positions past the end move to the end, which
    /// lets the next track begin; the track is then reported as
    /// [`TrackSkipped`](Event::TrackSkipped), not as finished.
    ///
    /// The seek is exact to the sample: playback continues with the frame that a decode from
    /// the start would deliver at that position.
    pub fn seek(&self, position: Duration) {
        self.send(Command::Seek(None, Place::Time(position)));
    }

    fn seek_id(&self, track: TrackId) -> SeekId {
        SeekId { track, serial: self.next_seek.fetch_add(1, Ordering::Relaxed) }
    }

    /// Like [`seek`](Self::seek), but only while `id` is current on the engine thread.
    /// Match the returned ID against [`Event::Seeked`] or [`Event::SeekFailed`].
    /// A track that has already ended produces no seek event. When several
    /// seeks precede opening the stream, only the last position takes effect.
    pub fn seek_for(&self, id: TrackId, position: Duration) -> SeekId {
        let request = self.seek_id(id);
        self.send(Command::Seek(Some(request), Place::Time(position)));
        request
    }

    /// Move relative to the position reached by earlier commands on the engine thread.
    pub fn seek_by_millis(&self, delta: i64) {
        self.send(Command::SeekByMillis(None, delta));
    }

    /// Like [`seek_by_millis`](Self::seek_by_millis), but only while `id` is current on the engine thread.
    /// The ID has the same meaning as in [`seek_for`](Self::seek_for).
    pub fn seek_by_millis_for(&self, id: TrackId, delta: i64) -> SeekId {
        let request = self.seek_id(id);
        self.send(Command::SeekByMillis(Some(request), delta));
        request
    }

    /// Like [`seek`](Self::seek), with the position as a frame of the current track.
    pub fn seek_to_frame(&self, frame: u64) {
        self.send(Command::Seek(None, Place::Frame(frame)));
    }

    /// Change the gain of a queued track. A gain that is not a finite number plays at unity,
    /// as it does in a [`Track`]. For a track that has not been decoded yet the new
    /// gain applies from its first frame. For the track that is being decoded it is ramped in
    /// over 50 ms, and becomes audible once the audio buffered so far has played.
    pub fn set_gain(&self, id: TrackId, gain: f32) {
        self.send(Command::SetGain(id, gain));
    }

    /// Apply EQ and compression to the audio about to play, including already buffered frames.
    /// Invalid settings leave the current sound unchanged. Each output gets coefficients for
    /// its own sample rate, even after a device change.
    pub fn set_dsp(&self, settings: DspSettings) -> Result<(), &'static str> {
        self.set_dsp_profiles(DspProfiles {
            fallback: DspProfile { settings, auto_preamp: false },
            ..DspProfiles::default()
        })
    }

    /// Update the current output and choose the matching profile before the first
    /// sample on each new output. Invalid assignments leave all profiles intact.
    pub fn set_dsp_profiles(&self, profiles: DspProfiles) -> Result<(), &'static str> {
        self.shared.controls.set_dsp(profiles)
    }

    /// Set tempo and pitch for the current queue and future playback. Positions and seek
    /// targets stay in the original track's time. Use [`PlaybackSpeed::linked`] to change both
    /// controls together. A stream that cannot rewind changes speed after its buffered audio
    /// has played.
    pub fn set_speed(&self, speed: PlaybackSpeed) -> Result<(), &'static str> {
        speed.validate()?;
        let mut requested = self.speed.lock().unwrap_or_else(PoisonError::into_inner);
        if *requested != speed {
            *requested = speed;
            self.send(Command::SetSpeed(speed));
        }
        Ok(())
    }

    /// The last requested tempo and pitch. Invalid edits leave these unchanged.
    pub fn speed(&self) -> PlaybackSpeed {
        *self.speed.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Set the volume: a linear factor, 0.0 for silence and 1.0 for full level. The change is
    /// ramped and audible at once. May be called from any thread.
    pub fn set_volume(&self, volume: f32) {
        self.shared.controls.set_volume(volume);
    }

    /// The volume last set.
    pub fn volume(&self) -> f32 {
        self.shared.controls.volume()
    }

    /// Change what happens when the output device changes while playing.
    pub fn set_device_change(&self, policy: DeviceChange) {
        self.send(Command::SetDeviceChange(policy));
    }

    /// Whether audio is playing. Follows the commands as the engine thread works through them.
    pub fn state(&self) -> PlaybackState {
        PlaybackState::from_u8(self.shared.state.load(Ordering::Acquire))
    }

    /// The track and the frame that are being heard right now, or `None` when nothing is
    /// loaded.
    ///
    /// This is cheap enough to call for every frame a UI draws, and it never makes the audio
    /// thread wait: that thread publishes its progress in an atomic, and the track boundaries
    /// it is compared with are kept by the engine thread. The position advances in steps of
    /// one device buffer.
    ///
    /// The position accounts for the output's latency ([`presentation_delay`](Self::presentation_delay)),
    /// which track events do not (see [`Event`]): it is what a UI shows, and its `id` changes
    /// when the next track is heard.
    pub fn position(&self) -> Option<Position> {
        self.shared.timeline().position()
    }

    /// Choose the delay between rendering and hearing that [`position`](Self::position) and
    /// the [`spectrum_tap`](Self::spectrum_tap) allow for: the output's report with a
    /// correction, or a fixed delay. Takes effect at once, also across device changes,
    /// until it is set again. Values beyond [`OutputDelay::MAX_MS`] are taken as that.
    pub fn set_output_delay(&self, delay: OutputDelay) {
        let latency = &self.shared.controls.latency;
        match delay {
            OutputDelay::Reported { correction_ms } => latency.set(None, correction_ms),
            OutputDelay::Fixed { ms } => latency.set(Some(ms), 0),
        }
    }

    /// The latency the output reports for the device it plays on: on macOS the device's
    /// buffer, latency, safety offset and stream latency; on Linux the delay ALSA (or
    /// PipeWire and PulseAudio behind it) states for the stream. `None` before the output
    /// has reported, while nothing is open, and for outputs that never report (files, the
    /// null sink). It may move a little from one device buffer to the next.
    pub fn output_latency(&self) -> Option<Duration> {
        self.shared.controls.latency.reported()
    }

    /// The delay [`position`](Self::position) and the spectrum tap allow for now: the
    /// fixed delay, or the output's report plus the correction, never below zero.
    pub fn presentation_delay(&self) -> Duration {
        self.shared.controls.latency.delay()
    }

    /// The tap for a spectrum visualizer.
    pub fn spectrum_tap(&self) -> SpectrumTap {
        self.shared.controls.tap.clone()
    }

    /// Times the output ran dry while playing, since the engine started.
    pub fn underruns(&self) -> u64 {
        self.shared.controls.underruns.load(Ordering::Relaxed)
    }

    /// Read counters and the audible position from any thread without
    /// keeping the engine alive.
    pub fn stats(&self) -> EngineStats {
        EngineStats { controls: Arc::clone(&self.shared.controls), engine: Arc::downgrade(&self.shared) }
    }

    /// Wait until the engine thread has worked through every command sent before this call.
    /// Pending remote opens can still complete and deliver events afterwards.
    pub fn sync(&self) {
        let (sender, receiver) = mpsc::sync_channel(1);
        self.send(Command::Sync(sender));
        // An error means the engine thread is gone, and then there is nothing to wait for.
        let _ = receiver.recv();
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.replace_queue(|_| Command::Shutdown);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl std::fmt::Debug for Engine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Engine").field("state", &self.state()).finish_non_exhaustive()
    }
}
