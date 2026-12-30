//! The engine thread.

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, SyncSender, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

use super::opening::{Cancellation, Opening, Prepared};
use super::timeline::{Mark, Position};
use super::{Command, DeviceChange, EngineConfig, Place, PlaybackState, SeekId, Shared, Track, TrackId};
use crate::decode::{StereoMapper, StreamInput, TrackDecoder, TrackInfo, duration_to_frames, frames_to_duration};
use crate::error::{DecodeError, OutputError};
use crate::event::Event;
use crate::output::{Output, OutputEvents, OutputInfo};
use crate::pipeline::{self, CHANNELS, Feeder, Link, StreamConfig};
use crate::resample::{Edge, ResamplerCheckpoint, StreamResampler};
use crate::speed::PlaybackSpeed;
use crate::stretch::Stretch;

/// How long a gain change of the track that is being decoded takes, in seconds.
const GAIN_RAMP_SECONDS: f64 = 0.05;

/// Times in a row the output may fail before the engine stops reopening it.
const MAX_OUTPUT_FAILURES: u32 = 3;

/// An output that worked for this long has recovered from its earlier failures.
const OUTPUT_HEALTHY_AFTER: Duration = Duration::from_secs(10);

/// A gain that is not a number would poison the resampler and the output: it plays at unity.
fn sanitize_gain(gain: f32) -> f32 {
    if gain.is_finite() { gain } else { 1.0 }
}

/// A track that waits to be played.
struct Queued {
    track: Track,
    /// Keep a rewindable response when rebuilding the output for the same queue entry.
    retained: Option<StreamInput>,
    retry_at: Option<Instant>,
    /// Where in the track to start, when not at its beginning.
    start: Option<Place>,
    /// Only the last seek queued before the stream opens can take effect.
    start_request: Option<SeekId>,
    /// The track was playing already and is picked up again (after the output was reopened):
    /// it is not announced a second time.
    resumed: bool,
    /// Previous DSP input, only for resuming this entry on another output.
    warmup: Option<pipeline::Warmup>,
}

enum Reposition {
    Seek(Option<SeekId>),
    SpeedChange(pipeline::Retime),
}

impl Queued {
    fn fresh(track: Track) -> Self {
        Self { track, retained: None, start: None, start_request: None, resumed: false, retry_at: None, warmup: None }
    }

    fn from_flight(flight: Flight) -> Self {
        Self { retained: flight.retained.filter(StreamInput::can_rewind), ..Self::fresh(flight.track) }
    }

    fn open(&self, queue: &Cancellation) -> Opening {
        Opening::spawn(&self.track, self.start, queue, self.retained.clone())
    }
}

/// A track with audio in the stream: decoded, or being decoded, and not played to its end.
struct Flight {
    track: Track,
    info: TrackInfo,
    // Keep this response while the last decoded samples are still audible.
    retained: Option<StreamInput>,
    /// Stream position one past its last frame, once its decoding has ended.
    end: Option<u64>,
    /// [`Event::TrackStarted`] was sent.
    started: bool,
    /// The end is not the track's natural end: decoding broke off, or a seek went past the
    /// end. The track is reported as skipped.
    cut_short: bool,
    /// The state of the stream right after the track's audio, once its decoding has ended.
    checkpoint: Option<Checkpoint>,
}

/// The state of the stream right after the audio of a track, to come back to when what
/// followed it is replaced: the stream then continues exactly as if the replaced audio had
/// never been produced, also inside a resampler session.
struct Checkpoint {
    /// Stream position up to which audio had been produced.
    position: u64,
    session_rate: Option<u32>,
    session_base: u64,
    resampler: Option<ResamplerCheckpoint>,
    speed: PlaybackSpeed,
    stretch: Option<Stretch>,
}

/// The decoder of the last flight and the gain it is played with.
struct Decoding {
    decoder: TrackDecoder,
    mapper: StereoMapper,
    gain: f32,
    gain_target: f32,
    gain_step: f32,
    gain_frames_left: u32,
    /// The frame the decoder was last moved to, until it delivers audio.
    seek_target: Option<u64>,
}

impl Decoding {
    fn new(decoder: TrackDecoder, mapper: StereoMapper, gain: f32) -> Self {
        let gain = sanitize_gain(gain);
        Self { decoder, mapper, gain, gain_target: gain, gain_step: 0.0, gain_frames_left: 0, seek_target: None }
    }

    /// The decoder ended right where a seek put it: the seek went to (or past) the end.
    fn ended_at_seek_target(&self) -> bool {
        self.seek_target == Some(self.decoder.position())
    }

    fn set_gain(&mut self, gain: f32) {
        let gain = sanitize_gain(gain);
        let frames = (f64::from(self.decoder.info().sample_rate) * GAIN_RAMP_SECONDS) as u32;
        self.gain_target = gain;
        self.gain_frames_left = frames.max(1);
        self.gain_step = (gain - self.gain) / self.gain_frames_left as f32;
    }

    fn apply_gain(&mut self, block: &mut [f32]) {
        if self.gain_frames_left == 0 {
            // Unity must not touch the samples at all.
            if self.gain != 1.0 {
                for sample in block.iter_mut() {
                    *sample *= self.gain;
                }
            }
            return;
        }
        let channels = self.mapper.channels().max(1);
        for frame in block.chunks_exact_mut(channels) {
            if self.gain_frames_left > 0 {
                self.gain_frames_left -= 1;
                self.gain = if self.gain_frames_left == 0 { self.gain_target } else { self.gain + self.gain_step };
            }
            for sample in frame {
                *sample *= self.gain;
            }
        }
    }
}

/// An open output with the stream that feeds it.
struct Stream {
    feeder: Feeder,
    link: Arc<Link>,
    events: OutputEvents,
    info: OutputInfo,
    /// Resamplers by the input rate they were built for. Kept between sessions; only the one
    /// of the running session holds state.
    resamplers: Vec<(u32, StreamResampler)>,
    /// Input rate of the running session; `None` between sessions.
    session_rate: Option<u32>,
    /// Stream position at which the session started.
    session_base: u64,
    speed: PlaybackSpeed,
    /// Only active away from the original tempo and pitch.
    stretch: Option<Stretch>,
    stretched: Vec<f32>,
    /// The end of the stream was announced and nothing was produced since.
    ended: bool,
    /// The output was told to stop pulling.
    suspended: bool,
    opened: Instant,
}

impl Stream {
    fn active_resampler(&mut self) -> Option<&mut StreamResampler> {
        let session = self.session_rate.filter(|rate| *rate != self.info.sample_rate)?;
        self.resamplers.iter_mut().find(|(rate, _)| *rate == session).map(|(_, resampler)| resampler)
    }

    /// The resampler for input at `rate`, built when there is none yet.
    fn resampler_for(&mut self, rate: u32) -> Result<&mut StreamResampler, DecodeError> {
        let index = match self.resamplers.iter().position(|(built_for, _)| *built_for == rate) {
            Some(index) => index,
            None => {
                self.resamplers.push((rate, StreamResampler::new(rate, self.info.sample_rate, CHANNELS)?));
                self.resamplers.len() - 1
            }
        };
        Ok(&mut self.resamplers[index].1)
    }

    /// The state of the stream after everything produced so far.
    fn checkpoint(&mut self) -> Checkpoint {
        Checkpoint {
            position: self.feeder.produced(),
            session_rate: self.session_rate,
            session_base: self.session_base,
            resampler: self.active_resampler().map(|resampler| resampler.checkpoint()),
            speed: self.speed,
            stretch: self.stretch.clone(),
        }
    }

    /// Drop everything produced after `checkpoint` and continue from its state. Audio that
    /// is already in the ring buffer is skipped by the output, so what comes next lies further
    /// on in the stream: returns that distance, by which every position from the checkpoint's
    /// on moves.
    fn rewind(&mut self, checkpoint: &Checkpoint) -> u64 {
        if let Some(resampler) = self.active_resampler() {
            resampler.reset();
        }
        let resume = self.feeder.truncate(checkpoint.position);
        let shift = resume.saturating_sub(checkpoint.position);
        self.session_rate = checkpoint.session_rate;
        self.session_base = checkpoint.session_base + shift;
        self.speed = checkpoint.speed;
        self.stretch.clone_from(&checkpoint.stretch);
        if let (Some(rate), Some(state)) = (checkpoint.session_rate, &checkpoint.resampler) {
            let restored = self.resampler_for(rate).and_then(|resampler| resampler.restore(state));
            if restored.is_err() {
                // A resampler that worked for this rate before does not fail now; if it did,
                // the next track starts a session of its own.
                if let Some(resampler) = self.active_resampler() {
                    resampler.reset();
                }
                self.session_rate = None;
                self.stretch = None;
            }
        }
        self.take_back_end();
        shift
    }

    /// Stream position at which the audio fed so far ends, which is where the next track
    /// starts. Both processors can hold back samples. Round once per session so a split
    /// recording has the same length as an uncut one.
    fn boundary(&mut self) -> u64 {
        let frames = if let Some(resampler) = self.active_resampler() {
            resampler.expected_out(resampler.frames_in())
        } else if let Some(stretch) = &self.stretch {
            stretch.frames_in()
        } else {
            return self.feeder.produced();
        };
        self.session_base + self.speed.output_frames(frames)
    }

    /// Stereo at the output rate, including the resampler tail at a rate change.
    fn push_stereo(&mut self, samples: &[f32]) {
        if let Some(stretch) = &mut self.stretch {
            self.stretched.clear();
            stretch.process(samples, &mut self.stretched, |offset, input| {
                self.feeder.remember_input(self.session_base, offset, self.speed, input);
            });
            self.feeder.push(&self.stretched);
        } else {
            self.feeder.push(samples);
        }
    }

    fn finish_session(&mut self, scratch: &mut Vec<f32>) {
        self.finish_at(Edge::Silence, scratch);
    }

    /// Drain the resampler first, then the tempo and pitch processor.
    fn finish_at(&mut self, end: Edge, scratch: &mut Vec<f32>) {
        if let Some(resampler) = self.active_resampler() {
            scratch.clear();
            if resampler.finish(end, scratch).is_ok() {
                self.push_stereo(scratch);
            } else {
                resampler.reset();
            }
        }
        if let Some(mut stretch) = self.stretch.take() {
            scratch.clear();
            stretch.finish(scratch, |offset, input| {
                self.feeder.remember_input(self.session_base, offset, self.speed, input);
            });
            self.feeder.push(scratch);
        }
        self.session_rate = None;
    }

    /// Make sure a session for tracks at `rate` is running. Returns the stream position at
    /// which the next track starts.
    fn begin_track(&mut self, rate: u32, speed: PlaybackSpeed, scratch: &mut Vec<f32>) -> Result<u64, DecodeError> {
        if self.session_rate != Some(rate) || self.speed != speed {
            let edge = if self.session_rate.is_some_and(|old| old != rate) { Edge::RateChange } else { Edge::Silence };
            self.finish_at(edge, scratch);
            if rate != self.info.sample_rate {
                self.resampler_for(rate)?.start(edge);
            }
            self.session_rate = Some(rate);
            self.session_base = self.feeder.produced();
            self.speed = speed;
            self.stretch = (speed != PlaybackSpeed::default()).then(|| Stretch::new(self.info.sample_rate, speed));
        }
        self.take_back_end();
        Ok(self.boundary())
    }

    /// More audio follows after all: if the end of the stream was announced, take it back.
    fn take_back_end(&mut self) {
        if self.ended {
            self.feeder.resume();
            self.ended = false;
        }
    }

    /// Drop the decoder's tail before replacing buffered audio.
    fn discard_session(&mut self) {
        if let Some(resampler) = self.active_resampler() {
            resampler.reset();
        }
        self.session_rate = None;
        self.stretch = None;
        self.ended = false;
    }
}

pub(super) struct Core {
    config: EngineConfig,
    speed: PlaybackSpeed,
    output: Box<dyn Output>,
    on_event: Box<dyn FnMut(Event) + Send>,
    commands: Receiver<Command>,
    /// Commands taken from the channel while decoding, not handled yet.
    inbox: VecDeque<Command>,
    /// Callers of [`Engine::sync`](super::Engine::sync) that wait for an answer.
    syncs: Vec<SyncSender<()>>,
    shared: Arc<Shared>,
    cancelled: Arc<Cancellation>,

    state: PlaybackState,
    upcoming: VecDeque<Queued>,
    flights: VecDeque<Flight>,
    decoding: Option<Decoding>,
    /// The next file, opened ahead of time.
    preopened: Option<(Track, Result<TrackDecoder, DecodeError>)>,
    opening: Option<Opening>,
    open_after: Option<Instant>,
    stream: Option<Stream>,
    /// The output cannot be used until a resume or a device change brings it back.
    device_lost: bool,
    output_failures: u32,
    /// When playback went silent. A replacement output inherits the same idle deadline.
    idle_since: Option<Instant>,
    reported_underruns: u64,

    block: Vec<f32>,
    stereo: Vec<f32>,
    resampled: Vec<f32>,
}

impl Core {
    pub(super) fn new(
        config: EngineConfig,
        output: Box<dyn Output>,
        on_event: Box<dyn FnMut(Event) + Send>,
        commands: Receiver<Command>,
        shared: Arc<Shared>,
        cancelled: Arc<Cancellation>,
    ) -> Self {
        Self {
            config,
            speed: PlaybackSpeed::default(),
            output,
            on_event,
            commands,
            inbox: VecDeque::new(),
            syncs: Vec::new(),
            shared,
            cancelled,
            state: PlaybackState::Stopped,
            upcoming: VecDeque::new(),
            flights: VecDeque::new(),
            decoding: None,
            preopened: None,
            opening: None,
            open_after: None,
            stream: None,
            device_lost: false,
            output_failures: 0,
            idle_since: None,
            reported_underruns: 0,
            block: Vec::with_capacity(8192),
            stereo: Vec::with_capacity(8192),
            resampled: Vec::with_capacity(16_384),
        }
    }

    pub(super) fn run(mut self) {
        loop {
            if !self.handle_commands() {
                break;
            }
            self.check_output();
            self.discard_stale_open();
            self.follow_playback();
            self.fill();
            self.follow_playback();
            if self.inbox.is_empty() {
                // Commands have been handled. A remote open can still be pending.
                for waiting in self.syncs.drain(..) {
                    let _ = waiting.send(());
                }
                self.sleep();
            }
        }
        self.close_stream();
    }

    fn emit(&mut self, event: Event) {
        if matches!(event, Event::TrackError { .. } | Event::SeekFailed { .. } | Event::StreamLimited { .. })
            && self.cancelled.all.load(Ordering::Acquire)
        {
            return;
        }
        (self.on_event)(event);
    }

    // -----------------------------------------------------------------------------------------
    // Sleeping and waking
    // -----------------------------------------------------------------------------------------

    /// Sleep until there is something to do: a command, room in the ring buffer, playback
    /// reaching the end of the current track, a report from the output, or the idle timer.
    fn sleep(&mut self) {
        let mut deadline = self.open_after.or_else(|| self.upcoming.front()?.retry_at).filter(|at| {
            *at > Instant::now()
                && self.state == PlaybackState::Playing
                && !self.device_lost
                && self.opening.is_none()
                && self.decoding.is_none()
                && self.upcoming.front().is_some_and(|next| next.track.stream.is_some())
        });
        let can_decode = !self.device_lost && self.state != PlaybackState::Stopped;
        // A remote open or a paused stream waits for an explicit wakeup. An empty
        // output buffer by itself cannot make either one progress.
        let work_left = can_decode
            && match &self.decoding {
                Some(decoding) => self.state != PlaybackState::Paused || !decoding.decoder.is_stream(),
                None => self.upcoming.front().is_some_and(|next| {
                    next.track.stream.is_none()
                        || (self.state == PlaybackState::Playing
                            && deadline.is_none()
                            && self.opening.as_ref().is_none_or(Opening::ready))
                }),
            };
        if let Some(stream) = self.stream.as_mut() {
            if !stream.feeder.pump() {
                // Audio waits for room: sleep until the buffer has drained to half.
                if !stream.feeder.sleep_until_low() {
                    return;
                }
            } else if work_left {
                // The output made room since the last look.
                return;
            }
            let wake_at = self.flights.front().and_then(|flight| flight.end);
            stream.link.wake_at(wake_at);
            if wake_at.is_some_and(|at| stream.link.cursor() >= at) {
                return;
            }
            if let Some(since) = self.idle_since.filter(|_| !stream.suspended) {
                // Let the final fade reach the listener before pausing the hardware.
                let drain = stream.link.drain_time() + self.config.ramp;
                deadline = Some(since + self.config.idle_suspend.max(drain));
            }
        }
        match self.commands.try_recv() {
            Ok(command) => {
                self.inbox.push_back(command);
                return;
            }
            Err(TryRecvError::Disconnected) => {
                self.inbox.push_back(Command::Shutdown);
                return;
            }
            Err(TryRecvError::Empty) => {}
        }
        match deadline {
            None => thread::park(),
            Some(deadline) => {
                let now = Instant::now();
                if deadline > now {
                    thread::park_timeout(deadline - now);
                } else if self.state != PlaybackState::Playing {
                    self.suspend_output();
                }
            }
        }
    }

    /// Tell the output to stop pulling: playback has been silent for a while.
    fn suspend_output(&mut self) {
        if self.state == PlaybackState::Playing {
            return;
        }
        if let Some(stream) = self.stream.as_mut()
            && !stream.suspended
        {
            // Custom outputs that reject pause can continue to pull silence.
            let _ = self.output.pause();
            stream.suspended = true;
        }
    }

    /// Make the output pull again. Returns `false` when it cannot.
    fn wake_output(&mut self) -> bool {
        self.idle_since = None;
        let Some(stream) = self.stream.as_mut() else { return false };
        if stream.suspended {
            stream.suspended = false;
            if let Err(error) = self.output.resume() {
                self.reopen_output((error != OutputError::DeviceChanged).then_some(error));
                return self.stream.is_some();
            }
        }
        if let Some(stream) = &self.stream {
            stream.link.wake_consumer();
        }
        true
    }

    // -----------------------------------------------------------------------------------------
    // The output
    // -----------------------------------------------------------------------------------------

    fn open_stream(&mut self) -> Result<OutputInfo, OutputError> {
        // A new default needs its own format, EQ and filter history. No samples
        // or queue entries have been consumed by a rejected renderer.
        let mut retries = MAX_OUTPUT_FAILURES;
        loop {
            match self.try_open_stream() {
                Err(OutputError::DeviceChanged) if retries > 0 => retries -= 1,
                result => return result,
            }
        }
    }

    fn try_open_stream(&mut self) -> Result<OutputInfo, OutputError> {
        let info = self.output.prepare()?;
        let rate = info.sample_rate;
        let frames = |time: Duration| (time.as_secs_f64() * f64::from(rate)).round();
        let config = StreamConfig {
            sample_rate: rate,
            buffer_frames: frames(self.config.buffer).max(f64::from(rate) / 10.0) as usize,
            ramp_frames: frames(self.config.ramp) as u32,
            volume_ramp_frames: frames(self.config.volume_ramp) as u32,
        };
        let (mut feeder, mut renderer, link) =
            pipeline::stream(config, Arc::clone(&self.shared.controls), thread::current(), info.device_id.as_deref());
        if let Some(queued) = self.upcoming.front().filter(|q| q.start.is_some()) {
            feeder.resume_at(&mut renderer, queued.warmup.as_ref());
        }
        let events = OutputEvents::new(thread::current());
        if let Err(error) = self.output.start(renderer, events.clone()) {
            self.output.close();
            return Err(error);
        }
        self.shared.timeline().attach(Arc::clone(&link));
        self.stream = Some(Stream {
            feeder,
            link,
            events,
            info: info.clone(),
            resamplers: Vec::new(),
            session_rate: None,
            session_base: 0,
            speed: self.speed,
            stretch: None,
            stretched: Vec::new(),
            ended: false,
            suspended: false,
            opened: Instant::now(),
        });
        Ok(info)
    }

    /// Open the output if it is not open. Returns `false`, after reporting why, when it cannot
    /// be opened; playback is paused then.
    fn ensure_stream(&mut self) -> bool {
        match self.open_if_needed() {
            Ok(opened) => {
                if let Some(info) = opened {
                    self.emit(Event::OutputOpened { info });
                }
                true
            }
            Err(error) => {
                self.lose_device(error);
                false
            }
        }
    }

    /// Open the output if it is not open, without reporting anything. Returns what was
    /// opened, if anything.
    fn open_if_needed(&mut self) -> Result<Option<OutputInfo>, OutputError> {
        if self.stream.is_some() && !self.device_lost {
            return Ok(None);
        }
        self.close_stream();
        let info = self.open_stream()?;
        self.device_lost = false;
        Ok(Some(info))
    }

    /// Close the output and take back the tracks that were in the stream, so that a new
    /// stream continues where this one was heard.
    fn close_stream(&mut self) {
        let Some(stream) = self.stream.take() else { return };
        stream.link.close();
        self.output.close();
        // Both the position and the recent input must use the final device cursor.
        let position = self.flights.front().and_then(|front| self.shared.timeline().position_in(front.track.id));
        let mut warmup = position.and_then(|_| stream.feeder.warmup());
        // The report was about this device; the next one reports its own.
        self.shared.controls.latency.reset(0);
        self.decoding = None;
        for (index, flight) in self.flights.drain(..).enumerate().rev() {
            let resume = index == 0 && flight.started;
            let mut queued = Queued::from_flight(flight);
            if resume {
                queued.start = position.map(|p| Place::Frame(p.frame));
                queued.resumed = true;
                queued.warmup = warmup.take();
            }
            self.upcoming.push_front(queued);
        }
        self.shared.timeline().detach(position);
    }

    fn lose_device(&mut self, error: OutputError) {
        self.device_lost = true;
        if self.state == PlaybackState::Playing {
            self.set_state(PlaybackState::Paused);
            self.emit(Event::Paused);
        }
        self.emit(Event::DeviceLost { error });
    }

    /// Move to whatever the output is now: the device changed, or the stream failed.
    fn reopen_output(&mut self, failure: Option<OutputError>) {
        if let Some(stream) = &self.stream
            && stream.opened.elapsed() >= OUTPUT_HEALTHY_AFTER
        {
            self.output_failures = 0;
        }
        let was_playing = self.state == PlaybackState::Playing;
        self.close_stream();
        if let Some(error) = failure {
            self.output_failures += 1;
            if self.output_failures > MAX_OUTPUT_FAILURES {
                self.lose_device(error);
                return;
            }
        } else if was_playing && self.config.device_change == DeviceChange::Pause {
            self.set_state(PlaybackState::Paused);
            self.emit(Event::Paused);
        }
        match self.open_stream() {
            Ok(info) => {
                self.device_lost = false;
                self.emit(Event::DeviceChanged { info });
            }
            Err(error) => self.lose_device(error),
        }
    }

    fn check_output(&mut self) {
        let Some(stream) = &self.stream else { return };
        let notices = stream.events.take();
        let underruns = self.shared.controls.underruns.load(std::sync::atomic::Ordering::Relaxed);
        let count = notices.xruns + (underruns - self.reported_underruns);
        self.reported_underruns = underruns;
        if count > 0 {
            self.emit(Event::Underrun { count });
        }
        if let Some(error) = notices.failed {
            self.reopen_output(Some(error));
        } else if notices.device_changed {
            self.reopen_output(None);
        } else if notices.device_lost && !self.device_lost {
            // The stream is kept: on some systems it is what reports the next device.
            self.lose_device(OutputError::NoDevice);
        }
    }

    // -----------------------------------------------------------------------------------------
    // Following what is heard
    // -----------------------------------------------------------------------------------------

    fn set_state(&mut self, state: PlaybackState) {
        self.state = state;
        self.shared.set_state(state);
        self.shared.controls.paused.store(state == PlaybackState::Paused, std::sync::atomic::Ordering::Release);
        self.idle_since = (state != PlaybackState::Playing).then(Instant::now);
        if state == PlaybackState::Stopped {
            // Nothing will be decoded any more: the output must know that this is the end.
            self.finish_stream();
        }
        if let Some(stream) = &self.stream {
            stream.link.wake_consumer();
        }
    }

    /// The position in the current track, for events.
    fn current_position(&self) -> Duration {
        let timeline = self.shared.timeline();
        let position = match self.flights.front() {
            Some(front) => timeline.position_in(front.track.id),
            None => timeline.parked(),
        };
        position.map_or(Duration::ZERO, |p| p.time())
    }

    /// Send the events that the progress of playback calls for.
    fn follow_playback(&mut self) {
        let cursor = self.stream.as_ref().map_or(0, |stream| stream.link.cursor());
        while let Some(front) = self.flights.front_mut() {
            // The first flight is what plays, or what will as soon as the output pulls.
            if !front.started {
                front.started = true;
                let event = Event::TrackStarted { id: front.track.id, info: front.info.clone() };
                self.emit(event);
                continue;
            }
            match front.end {
                Some(end) if cursor >= end => {
                    let id = front.track.id;
                    let event = if front.cut_short {
                        let frames = front.info.frames.unwrap_or(0);
                        let position = self
                            .shared
                            .timeline()
                            .position_in(id)
                            .map_or(frames_to_duration(frames, front.info.sample_rate), |p| p.time());
                        Event::TrackSkipped { id, position }
                    } else {
                        Event::TrackFinished { id }
                    };
                    self.flights.pop_front();
                    self.emit(event);
                }
                _ => break,
            }
        }
        if self.stream.as_ref().is_some_and(|stream| stream.link.take_pause_fade())
            && self.state == PlaybackState::Paused
        {
            self.emit(Event::PauseFaded);
        }
        self.shared.timeline().prune();
        if self.state != PlaybackState::Stopped
            && self.flights.is_empty()
            && self.upcoming.is_empty()
            && self.decoding.is_none()
            // A cancelled open leaves no flight. Let the pending stop or replacement
            // close the queue instead of reporting that it played to the end.
            && !self.cancelled.all.load(Ordering::Acquire)
        {
            self.shared.timeline().clear();
            self.set_state(PlaybackState::Stopped);
            self.emit(Event::QueueEnded);
        }
    }

    // -----------------------------------------------------------------------------------------
    // Decoding
    // -----------------------------------------------------------------------------------------

    /// Decode into the stream until the ring buffer is full, a command arrives or nothing is
    /// left to decode.
    fn fill(&mut self) {
        if self.device_lost || self.state == PlaybackState::Stopped {
            return;
        }
        loop {
            let Some(stream) = self.stream.as_mut() else { return };
            if !stream.feeder.pump() {
                return;
            }
            match self.commands.try_recv() {
                Ok(command) => {
                    self.inbox.push_back(command);
                    return;
                }
                Err(TryRecvError::Disconnected) => {
                    self.inbox.push_back(Command::Shutdown);
                    return;
                }
                Err(TryRecvError::Empty) => {}
            }
            if !self.decode_step() {
                return;
            }
        }
    }

    /// Do one unit of decoding work. Returns `false` when there is none.
    fn decode_step(&mut self) -> bool {
        let Some(decoding) = self.decoding.as_mut() else {
            let Some(next) = self.upcoming.front() else {
                self.finish_stream();
                return false;
            };
            let prepared = if next.track.stream.is_some() {
                if self.state != PlaybackState::Playing {
                    return false;
                }
                let Some(prepared) = self.poll_remote() else { return false };
                Some(prepared)
            } else {
                None
            };
            let queued = self.upcoming.pop_front().expect("next track");
            self.start_track(queued, prepared);
            return true;
        };
        if self.state == PlaybackState::Paused && decoding.decoder.is_stream() {
            return false;
        }
        match decoding.decoder.next_block(&mut self.block) {
            Ok(true) => {
                self.preopen_next();
                if let Err(error) = self.process_block() {
                    self.end_track(Some(error));
                }
            }
            Ok(false) => self.end_track(None),
            Err(error) => self.end_track(Some(error)),
        }
        true
    }

    fn discard_stale_open(&mut self) {
        if let Some(opening) = &self.opening
            && (self.state != PlaybackState::Playing
                || self.device_lost
                || self.upcoming.front().is_none_or(|next| !opening.matches(&next.track, next.start)))
        {
            opening.cancel();
            if opening.ready() {
                self.opening = None;
            }
        }
    }

    fn poll_remote(&mut self) -> Option<Prepared> {
        self.discard_stale_open();
        if self.open_after.is_some_and(|at| Instant::now() < at) {
            return None;
        }
        self.open_after = None;
        let next = self.upcoming.front_mut()?;
        if next.retry_at.is_some_and(|at| Instant::now() < at) {
            return None;
        }
        let opening = self.opening.get_or_insert_with(|| next.open(&self.cancelled));
        if !opening.matches(&next.track, next.start) {
            return None;
        }
        let prepared = opening.poll()?;
        self.opening = None;
        if let Err(DecodeError::RateLimited { delay, .. }) = &prepared.opened {
            let id = next.track.id;
            let delay = *delay;
            let retry = Instant::now().checked_add(delay);
            let retrying = next.retry_at.is_none() && retry.is_some();
            next.retry_at = retry;
            if !retrying {
                self.pause();
            }
            self.emit(Event::StreamLimited { id, delay, retrying });
            return None;
        }
        Some(prepared)
    }

    /// Open the next file while the current one still has audio left, so that probing it never
    /// delays the stream.
    fn preopen_next(&mut self) {
        if self.preopened.is_some() {
            return;
        }
        let (Some(decoding), Some(next)) = (&self.decoding, self.upcoming.front()) else { return };
        let rate = decoding.decoder.info().sample_rate;
        let ahead = self.speed.media_frames(duration_to_frames(self.config.preopen, rate), rate, rate);
        if decoding.decoder.frames_left().is_none_or(|left| left <= ahead) {
            if next.track.stream.is_some() {
                if self.state == PlaybackState::Playing && self.opening.is_none() {
                    self.opening = Some(next.open(&self.cancelled));
                }
            } else {
                self.preopened = Some((next.track.clone(), TrackDecoder::open_track(&next.track, &self.cancelled.all)));
            }
        }
    }

    fn start_failed(&mut self, track: Track, resumed: bool, error: DecodeError) {
        let id = track.id;
        self.emit(Event::TrackError { id, path: track.path, error });
        if resumed {
            // The next track must not inherit the restored filter response, for
            // example when access to a retained stream has expired.
            if let Some(stream) = &mut self.stream {
                stream.feeder.flush(false, false, None);
            }
            // This track was announced on the old device. Close it at the last heard frame.
            let position = self.current_position();
            self.shared.timeline().park(None);
            self.emit(Event::TrackSkipped { id, position });
        }
    }

    fn start_track(&mut self, queued: Queued, remote: Option<Prepared>) {
        let Queued { track, start, start_request, resumed, .. } = queued;
        let mut seek_target = None;
        let opened = if let Some(prepared) = remote {
            match prepared.seek {
                Some(Ok(frame)) => seek_target = Some(frame),
                Some(Err(error)) => self.emit(Event::SeekFailed { id: track.id, error, request: start_request }),
                None => {}
            }
            prepared.opened.and_then(|decoder| {
                decoder.check_access()?;
                Ok(decoder)
            })
        } else {
            match self.preopened.take() {
                Some((opened, result)) if opened.id == track.id && opened.same_source(&track) => result,
                _ => TrackDecoder::open_track(&track, &self.cancelled.all),
            }
        };
        let prepared = opened.and_then(|decoder| {
            let mapper = decoder.stereo_mapper()?;
            Ok((decoder, mapper))
        });
        let (mut decoder, mapper) = match prepared {
            Ok(prepared) => prepared,
            Err(error) => return self.start_failed(track, resumed, error),
        };
        let info = decoder.info().clone();
        if let Some(place) = start
            && track.stream.is_none()
        {
            let frame = match place {
                Place::Frame(frame) => frame,
                Place::Time(time) => duration_to_frames(time, info.sample_rate),
            };
            match decoder.seek(frame) {
                Ok(reached) => seek_target = Some(reached),
                Err(error) => {
                    self.emit(Event::SeekFailed { id: track.id, error, request: start_request });
                    // Whatever state the failed seek left behind, a fresh decoder starts clean.
                    match TrackDecoder::open_track(&track, &self.cancelled.all) {
                        Ok(fresh) => decoder = fresh,
                        Err(error) => return self.start_failed(track, resumed, error),
                    }
                }
            }
        }
        // The end of the stream was announced, but the output has not reached it: the stream
        // goes on as if this track had been queued all along.
        if let Some(stream) = &self.stream
            && stream.ended
            && let Some(last) = self.flights.len().checked_sub(1)
            && self.flights[last].checkpoint.as_ref().is_some_and(|point| stream.link.cursor() <= point.position)
        {
            self.rewind_to(last);
        }
        let Some(stream) = self.stream.as_mut() else { return };
        if resumed && !matches!(start, Some(Place::Frame(frame)) if seek_target == Some(frame)) {
            // A failed or imprecise seek starts at a different point in the recording.
            stream.feeder.flush(false, true, None);
        }
        let begin = match stream.begin_track(info.sample_rate, self.speed, &mut self.resampled) {
            Ok(begin) => begin,
            Err(error) => return self.start_failed(track, resumed, error),
        };
        self.shared.timeline().push(Mark {
            start: begin,
            previous_end: None,
            id: track.id,
            rate: info.sample_rate,
            speed: self.speed,
            first_frame: decoder.position(),
            frames: info.frames,
        });
        if let (Some(request), Some(reached)) = (start_request, seek_target) {
            // Confirm the applied position before announcing the track. A newer
            // seek may already be waiting in the player's command queue.
            self.emit(Event::Seeked {
                id: track.id,
                position: frames_to_duration(reached, info.sample_rate),
                request: Some(request),
            });
        }
        let retained = decoder.retained_stream();
        let mut decoding = Decoding::new(decoder, mapper, track.gain);
        decoding.seek_target = seek_target;
        self.decoding = Some(decoding);
        self.flights.push_back(Flight {
            track,
            info,
            retained,
            end: None,
            started: resumed,
            cut_short: false,
            checkpoint: None,
        });
    }

    /// Drop everything produced after the track `index` of the flights and continue from the
    /// state the stream was in right after it.
    fn rewind_to(&mut self, index: usize) {
        let (Some(stream), Some(point)) = (self.stream.as_mut(), self.flights[index].checkpoint.as_ref()) else {
            return;
        };
        let shift = stream.rewind(point);
        if shift == 0 {
            return;
        }
        // The audio from the checkpoint on now continues `shift` frames later in the stream.
        let from = point.position;
        for flight in self.flights.iter_mut().take(index + 1) {
            if let Some(end) = flight.end.as_mut().filter(|end| **end >= from) {
                *end += shift;
            }
            if let Some(point) = flight.checkpoint.as_mut().filter(|point| point.position >= from) {
                point.position += shift;
                point.session_base += shift;
            }
        }
        self.shared.timeline().shift_from(from, shift);
    }

    /// Apply gain, map to stereo, resample, then adjust tempo and pitch.
    fn process_block(&mut self) -> Result<(), DecodeError> {
        let (Some(decoding), Some(stream)) = (self.decoding.as_mut(), self.stream.as_mut()) else { return Ok(()) };
        decoding.apply_gain(&mut self.block);
        let samples: &[f32] = if decoding.mapper.is_passthrough() {
            &self.block
        } else {
            decoding.mapper.map(&self.block, &mut self.stereo);
            &self.stereo
        };
        // A forward-only response cannot replace previously decoded samples. Its buffered
        // part plays out at the old tempo and the next block starts a new session.
        if stream.speed != self.speed
            && let Some(flight) = self.flights.back()
        {
            let rate = flight.info.sample_rate;
            let start = stream.begin_track(rate, self.speed, &mut self.resampled)?;
            let first_frame = decoding.decoder.position().saturating_sub((samples.len() / CHANNELS) as u64);
            self.shared.timeline().push(Mark {
                start,
                previous_end: None,
                id: flight.track.id,
                rate,
                speed: self.speed,
                first_frame,
                frames: flight.info.frames,
            });
        }
        match stream.active_resampler() {
            Some(resampler) => {
                self.resampled.clear();
                resampler.process(samples, &mut self.resampled)?;
                stream.push_stereo(&self.resampled);
            }
            None => stream.push_stereo(samples),
        }
        Ok(())
    }

    /// The track that is being decoded has no more audio, by its end or by an error.
    fn end_track(&mut self, error: Option<DecodeError>) {
        let past_the_end = self.decoding.take().is_some_and(|decoding| decoding.ended_at_seek_target());
        let (boundary, checkpoint) = match self.stream.as_mut() {
            Some(stream) => (Some(stream.boundary()), Some(stream.checkpoint())),
            None => (None, None),
        };
        let Some(flight) = self.flights.back_mut() else { return };
        flight.end = boundary;
        flight.checkpoint = checkpoint;
        // A seek to the end leaves nothing to play: that is not a track played to its end.
        flight.cut_short = past_the_end;
        if let Some(error) = error {
            flight.cut_short = true;
            let id = flight.track.id;
            let path = flight.track.path.clone();
            self.emit(Event::TrackError { id, path, error });
        }
    }

    /// Nothing is left to decode: let the resampler's tail out and announce the end.
    fn finish_stream(&mut self) {
        if let Some(stream) = self.stream.as_mut()
            && !stream.ended
        {
            stream.finish_session(&mut self.resampled);
            stream.feeder.end();
            stream.ended = true;
        }
    }

    // -----------------------------------------------------------------------------------------
    // Commands
    // -----------------------------------------------------------------------------------------

    /// Work through the commands that arrived. Returns `false` when the engine is to shut down.
    fn handle_commands(&mut self) -> bool {
        loop {
            let command = match self.inbox.pop_front() {
                Some(command) => command,
                None => match self.commands.try_recv() {
                    Ok(command) => command,
                    Err(TryRecvError::Empty) => return true,
                    Err(TryRecvError::Disconnected) => return false,
                },
            };
            match command {
                Command::Play { tracks, start, paused, cancelled } => {
                    self.cancelled = cancelled;
                    self.play(tracks, start, paused);
                }
                Command::SetUpcoming(tracks) => self.set_upcoming(tracks),
                Command::Append(tracks) => self.upcoming.extend(tracks.into_iter().map(Queued::fresh)),
                Command::Pause => self.pause(),
                Command::Resume => self.resume(),
                Command::TogglePause if self.state == PlaybackState::Playing => self.pause(),
                Command::TogglePause => self.resume(),
                Command::Stop(cancelled) => {
                    self.cancelled = cancelled;
                    self.stop();
                }
                Command::Next => self.skip_to(None),
                Command::JumpTo(id) => self.skip_to(Some(id)),
                Command::Seek(Some(seek), _) | Command::SeekByMillis(Some(seek), _) if !self.can_seek(seek.track) => {
                    continue;
                }
                Command::Seek(request, place) => self.seek(place, request),
                Command::SeekByMillis(request, delta) => {
                    let at = match self.upcoming.front().and_then(|queued| queued.start) {
                        Some(Place::Time(at)) if self.flights.is_empty() => at,
                        _ => self.current_position(),
                    };
                    let step = Duration::from_millis(delta.unsigned_abs());
                    let to = if delta < 0 { at.saturating_sub(step) } else { at.saturating_add(step) };
                    self.seek(Place::Time(to), request);
                }
                Command::SetGain(id, gain) => self.set_gain(id, gain),
                Command::SetSpeed(mut speed) => {
                    // A drag may have queued several edits before the decoder woke up.
                    while let Ok(next) = self.commands.try_recv() {
                        match next {
                            Command::SetSpeed(new) => speed = new,
                            other => {
                                self.inbox.push_back(other);
                                break;
                            }
                        }
                    }
                    self.set_speed(speed);
                }
                Command::SetDeviceChange(policy) => self.config.device_change = policy,
                // Answered once the commands before it have had their effect.
                Command::Sync(done) => self.syncs.push(done),
                Command::Shutdown => return false,
            }
        }
    }

    /// Report the current track as skipped and forget everything in the stream. Tracks behind
    /// the current one are returned, in play order, for the caller to queue again or drop.
    fn abandon_stream(&mut self, fade_in: bool) -> VecDeque<Flight> {
        let position = self.current_position();
        let boundary = self.flights.front().and_then(|flight| flight.end);
        let current = match self.flights.pop_front() {
            Some(front) => front.started.then_some(front.track.id),
            // A pending start is current too, but only a resumed track was announced.
            None if self.state != PlaybackState::Stopped => {
                self.upcoming.pop_front().filter(|queued| queued.resumed).map(|queued| queued.track.id)
            }
            None => None,
        };
        if let Some(id) = current {
            self.emit(Event::TrackSkipped { id, position });
        }
        let rest = std::mem::take(&mut self.flights);
        self.decoding = None;
        self.shared.timeline().clear();
        if let Some(stream) = self.stream.as_mut() {
            stream.discard_session();
            stream.feeder.flush(true, fade_in, boundary);
        }
        rest
    }

    fn play(&mut self, tracks: Vec<Track>, start: Option<Place>, paused: bool) {
        // Only coalesce replacements of an unfinished stream. A normal start,
        // local playback and gapless transitions never wait for more input.
        self.open_after = (!paused
            && self.flights.is_empty()
            && (self.opening.is_some() || self.open_after.is_some())
            && tracks.first().is_some_and(|track| track.stream.is_some()))
        .then(|| Instant::now() + Duration::from_millis(150));
        self.abandon_stream(start.is_some());
        self.preopened = None;
        self.upcoming = tracks.into_iter().map(Queued::fresh).collect();
        if let Some(first) = self.upcoming.front_mut() {
            first.start = start;
        }
        self.begin_playing(paused);
    }

    /// Go from whatever state to playing (or paused) what is queued.
    fn begin_playing(&mut self, paused: bool) {
        if self.upcoming.is_empty() && self.flights.is_empty() {
            if self.state != PlaybackState::Stopped {
                self.set_state(PlaybackState::Stopped);
                self.emit(Event::QueueEnded);
            }
            return;
        }
        let before = self.state;
        if paused {
            // Paused whether or not there is an output to pause on.
            self.set_state(PlaybackState::Paused);
            let announce = before != PlaybackState::Paused;
            match self.open_if_needed() {
                Ok(opened) => {
                    if let Some(info) = opened {
                        self.emit(Event::OutputOpened { info });
                    }
                    if announce {
                        self.emit(Event::Paused);
                    }
                }
                Err(error) => {
                    if announce {
                        self.emit(Event::Paused);
                    }
                    self.lose_device(error);
                }
            }
            return;
        }
        if before != PlaybackState::Paused {
            // Without an output this ends paused, which `ensure_stream` reports.
            self.set_state(PlaybackState::Playing);
        }
        // A suspended stream may have lost its device while idle. Keep a
        // paused session paused unless the replacement can actually play.
        if !self.ensure_stream() || !self.wake_output() {
            return;
        }
        self.set_state(PlaybackState::Playing);
        if before == PlaybackState::Paused {
            self.emit(Event::Resumed);
        }
    }

    fn pause(&mut self) {
        if self.state == PlaybackState::Playing {
            self.set_state(PlaybackState::Paused);
            self.emit(Event::Paused);
        } else {
            // `Engine::pause` set the flag ahead of this thread: put it back in line.
            self.set_state(self.state);
        }
    }

    fn resume(&mut self) {
        match self.state {
            PlaybackState::Playing => {}
            PlaybackState::Paused => {
                if !self.ensure_stream() || !self.wake_output() {
                    return;
                }
                self.set_state(PlaybackState::Playing);
                self.emit(Event::Resumed);
            }
            PlaybackState::Stopped => self.begin_playing(false),
        }
    }

    fn stop(&mut self) {
        self.open_after = None;
        if self.state == PlaybackState::Stopped && self.upcoming.is_empty() {
            return;
        }
        self.abandon_stream(false);
        self.upcoming.clear();
        self.preopened = None;
        self.set_state(PlaybackState::Stopped);
        self.emit(Event::Stopped);
    }

    // While opening a stream or waiting for the device, the current track
    // stays at the head of the queue.
    fn current_track(&self) -> Option<TrackId> {
        match self.flights.front() {
            Some(flight) => Some(flight.track.id),
            None if self.state != PlaybackState::Stopped => self.upcoming.front().map(|queued| queued.track.id),
            None => None,
        }
    }

    fn can_seek(&self, id: TrackId) -> bool {
        // The output may have consumed the last frame since follow_playback.
        // The audible position can still name that track during output delay.
        let end = self.flights.front().and_then(|flight| flight.end);
        self.current_track() == Some(id)
            && end.zip(self.stream.as_ref()).is_none_or(|(end, stream)| stream.link.cursor() < end)
    }

    /// Skip to the next track, or to the queued track `target`.
    fn skip_to(&mut self, target: Option<TrackId>) {
        if let Some(id) = target {
            if self.current_track() == Some(id) {
                return self.seek(Place::Frame(0), None);
            }
            let queued = self.flights.iter().skip(1).any(|f| f.track.id == id)
                || self.upcoming.iter().any(|q| q.track.id == id && !q.resumed);
            if !queued {
                return;
            }
        }
        if self.flights.is_empty() && self.upcoming.is_empty() {
            return;
        }
        let rest = self.abandon_stream(false);
        for flight in rest.into_iter().rev() {
            self.upcoming.push_front(Queued::from_flight(flight));
        }
        if let Some(id) = target {
            while self.upcoming.front().is_some_and(|queued| queued.track.id != id) {
                self.upcoming.pop_front();
            }
        }
        self.forget_stale_preopened();
        if self.upcoming.is_empty() && self.state != PlaybackState::Stopped {
            self.set_state(PlaybackState::Stopped);
            self.emit(Event::QueueEnded);
        }
    }

    fn set_speed(&mut self, speed: PlaybackSpeed) {
        if self.speed == speed {
            return;
        }
        self.speed = speed;
        // A track may have ended since the last command. Retune the entry the output is
        // playing now, even when the decoder has already moved on to the next one.
        self.follow_playback();
        let Some(stream) = self.stream.as_ref() else { return };
        // Never get a second network response merely to change speed. If one of the
        // buffered entries cannot rewind, apply the edit in process_block instead.
        if self.flights.iter().any(|flight| {
            flight.track.stream.is_some() && !flight.retained.as_ref().is_some_and(StreamInput::can_rewind)
        }) {
            return;
        }
        // A short fade may cross one or more gapless boundaries. The previous tempo
        // plays through the fade, so resume at the frame *after* it in the right entry.
        // Leave the natural ending alone if the entire queue fits in the ramp.
        let change = stream.feeder.prepare_retime();
        let end = change.end;
        let Some(index) = self.flights.iter().position(|f| f.end.is_none_or(|limit| end < limit)) else {
            return;
        };
        let position = self.shared.timeline().position_at(self.flights[index].track.id, end);
        if let Some(position) = position
            && position.frames != Some(position.frame)
        {
            self.seek_flight(index, position.frame, Reposition::SpeedChange(change));
        }
    }

    fn seek(&mut self, place: Place, request: Option<SeekId>) {
        let Some(front) = self.flights.front() else {
            // No stream: the current track waits at the head of the queue.
            let parked = self.shared.timeline().parked();
            if self.state == PlaybackState::Stopped {
                return;
            }
            let Some(queued) = self.upcoming.front_mut() else { return };
            queued.warmup = None;
            match parked {
                // Where it would be is unknown: it starts there when the output is back.
                None => {
                    queued.start = Some(place);
                    queued.start_request = request;
                }
                Some(parked) => {
                    let frame = match place {
                        Place::Frame(frame) => frame,
                        Place::Time(time) => duration_to_frames(time, parked.sample_rate),
                    };
                    let frame = parked.frames.map_or(frame, |total| frame.min(total));
                    queued.start = Some(Place::Frame(frame));
                    queued.start_request = None;
                    let position = Position { frame, ..parked };
                    self.shared.timeline().park(Some(position));
                    self.emit(Event::Seeked { id: position.id, position: position.time(), request });
                }
            }
            return;
        };
        let frame = match place {
            Place::Frame(frame) => frame,
            Place::Time(time) => duration_to_frames(time, front.info.sample_rate),
        };
        self.seek_flight(0, frame, Reposition::Seek(request));
    }

    /// A speed change continues the queue after `previous_end`. Only an explicit seek
    /// replaces the timeline immediately and sends a seek event.
    fn seek_flight(&mut self, index: usize, frame: u64, reason: Reposition) {
        let (change, request) = match reason {
            Reposition::Seek(request) => (None, request),
            Reposition::SpeedChange(change) => (Some(change), None),
        };
        let Some(target) = self.flights.get(index) else { return };
        let (id, rate, gain) = (target.track.id, target.info.sample_rate, target.track.gain);
        let boundary = target.end;
        // Keep a later track's decoder in place until the seek succeeds.
        let reuse = self.flights.len() == index + 1 && self.decoding.is_some();
        let mut decoding = match self.decoding.take_if(|_| reuse) {
            Some(decoding) => decoding,
            None => {
                let opened = TrackDecoder::reopen(&target.track, &self.cancelled.all, target.retained.as_ref())
                    .and_then(|decoder| {
                        let mapper = decoder.stereo_mapper()?;
                        Ok(Decoding::new(decoder, mapper, gain))
                    });
                match opened {
                    Ok(decoding) => decoding,
                    Err(error) => {
                        // The audio already in the stream plays on.
                        self.emit(Event::SeekFailed { id, error, request });
                        return;
                    }
                }
            }
        };
        let reached = match decoding.decoder.seek(frame) {
            Ok(reached) => reached,
            Err(error) => {
                if reuse {
                    self.decoding = Some(decoding);
                }
                self.emit(Event::SeekFailed { id, error, request });
                return;
            }
        };

        // Later tracks that were already in the stream go back to the head of the queue.
        while self.flights.len() > index + 1 {
            if let Some(flight) = self.flights.pop_back() {
                self.upcoming.push_front(Queued::from_flight(flight));
            }
        }
        self.forget_stale_preopened();
        let Some(stream) = self.stream.as_mut() else { return };
        stream.discard_session();
        let previous_end = change.map(|change| {
            let end = change.end;
            stream.feeder.commit_retime(change);
            end
        });
        let frames = decoding.decoder.info().frames;
        let begin = {
            // The renderer can skip the discarded buffer as soon as flush publishes it.
            // A position reader must see the new mark if it sees that cursor.
            let mut timeline = self.shared.timeline();
            let begin = match previous_end {
                Some(end) => stream.feeder.retime(end),
                None => stream.feeder.flush(true, true, boundary),
            };
            let mark = Mark { start: begin, previous_end, id, rate, speed: self.speed, first_frame: reached, frames };
            if previous_end.is_some() {
                timeline.change_speed(mark);
            } else {
                timeline.clear();
                timeline.push(mark);
            }
            begin
        };
        // Build the new processors without blocking position readers. The previous
        // session was discarded, so it contributes no tail to the new start.
        match stream.begin_track(rate, self.speed, &mut self.resampled) {
            Ok(start) => debug_assert_eq!(start, begin),
            Err(error) => {
                self.emit(Event::SeekFailed { id, error, request });
                return;
            }
        }
        if let Some(target) = self.flights.get_mut(index) {
            target.end = None;
            target.cut_short = false;
            target.checkpoint = None;
        }
        decoding.seek_target = Some(reached);
        self.decoding = Some(decoding);
        if previous_end.is_none() {
            self.emit(Event::Seeked { id, position: frames_to_duration(reached, rate), request });
        }
    }

    fn set_upcoming(&mut self, tracks: Vec<Track>) {
        let mut tracks: VecDeque<Track> = tracks.into();
        let Some(stream) = self.stream.as_ref().filter(|_| !self.flights.is_empty()) else {
            // Nothing is in the stream yet (a track was just asked for and is not decoded, or
            // there is no stream at all): the current track waits at the head of the queue.
            // Keep it there, whether it is picked up again or has not started yet.
            let current = self.upcoming.pop_front();
            if let Some(current) = &current {
                tracks.retain(|track| track.id != current.track.id);
            }
            self.upcoming = tracks.into_iter().map(Queued::fresh).collect();
            if let Some(current) = current {
                self.upcoming.push_front(current);
            }
            self.forget_stale_preopened();
            return;
        };
        // Later tracks with audio in the stream that are already sounding, or will be before
        // the output could act on a cut, count as current: they stay, and the new list follows
        // them. A track that stays is never played twice: the new list loses every entry with
        // its id.
        let horizon = stream.link.cursor() + u64::from(stream.info.sample_rate) / 4;
        let mut keep = 1;
        while keep < self.flights.len() && self.flights[keep - 1].end.is_some_and(|end| end <= horizon) {
            keep += 1;
        }
        let staying: Vec<TrackId> = self.flights.iter().take(keep).map(|flight| flight.track.id).collect();
        tracks.retain(|track| !staying.contains(&track.id));
        // Tracks in the stream that the new list begins with stay where they are.
        while keep < self.flights.len() && tracks.front() == Some(&self.flights[keep].track) {
            tracks.pop_front();
            keep += 1;
        }
        // Extending the queue must not reset a pending successor's retry budget.
        let pending = self.upcoming.front().and_then(|next| next.retry_at.map(|at| (next.track.id, at)));
        self.upcoming = tracks.into_iter().map(Queued::fresh).collect();
        if let (Some((id, at)), Some(next)) = (pending, self.upcoming.front_mut())
            && next.track.id == id
        {
            next.retry_at = Some(at);
        }
        if keep < self.flights.len() {
            // The rest is dropped, and the stream continues from where it was right after the
            // last track that stays.
            let dropped: Vec<TrackId> = self.flights.drain(keep..).map(|flight| flight.track.id).collect();
            self.decoding = None;
            let last = &self.flights[keep - 1];
            match (last.checkpoint.as_ref().map(|point| point.position), last.end) {
                (Some(from), _) => {
                    self.shared.timeline().remove_from(from, &dropped);
                    self.rewind_to(keep - 1);
                }
                // Every track that is followed by another has a checkpoint; without one, the
                // stream is cut at the end of the last track that stays.
                (None, Some(end)) => {
                    if let Some(stream) = self.stream.as_mut() {
                        stream.finish_session(&mut self.resampled);
                        stream.feeder.truncate(end);
                        stream.take_back_end();
                    }
                    self.shared.timeline().remove_from(end, &dropped);
                }
                (None, None) => {}
            }
        }
        self.forget_stale_preopened();
    }

    /// Drop the file opened ahead unless it is the next one to start.
    fn forget_stale_preopened(&mut self) {
        let next = self.upcoming.iter().find(|queued| !queued.resumed);
        if self
            .preopened
            .as_ref()
            .is_some_and(|(track, _)| next.is_none_or(|q| q.track.id != track.id || !q.track.same_source(track)))
        {
            self.preopened = None;
        }
    }

    fn set_gain(&mut self, id: TrackId, gain: f32) {
        for queued in self.upcoming.iter_mut().filter(|queued| queued.track.id == id) {
            queued.track.gain = gain;
        }
        let last = self.flights.len().saturating_sub(1);
        for (index, flight) in self.flights.iter_mut().enumerate() {
            if flight.track.id == id {
                flight.track.gain = gain;
                if index == last
                    && let Some(decoding) = self.decoding.as_mut()
                {
                    decoding.set_gain(gain);
                }
            }
        }
    }
}
