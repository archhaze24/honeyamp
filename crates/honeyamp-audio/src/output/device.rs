//! The system's default output device, through cpal.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{ErrorKind, FromSample, OutputCallbackInfo, SampleFormat, SizedSample, StreamConfig};

use super::{Output, OutputEvents, OutputInfo, Renderer};
use crate::error::OutputError;
use crate::limiter::PeakEnvelope;
use crate::pipeline::CHANNELS;

/// Frames rendered per step inside one device callback. A callback that asks for more is
/// served in several steps, so the scratch buffer never has to grow on the audio thread.
const SCRATCH_FRAMES: usize = 4096;

/// How long building a stream may take before it counts as failed.
const BUILD_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// Keeps both channels within full scale after loudness adjustment, resampling, DSP and
/// volume control. The envelope runs across track boundaries like the stream itself.
#[derive(Clone, Copy, Debug)]
struct Limiter {
    envelope: PeakEnvelope,
}

fn device_sample<T: SizedSample + FromSample<f32>>(value: f32) -> T {
    // The 24-bit converters multiply by 2^23 and store the result in a wider integer.
    // +1.0 would set the sign bit when the driver packs the low 24 bits.
    let sample = match T::FORMAT {
        SampleFormat::I24 | SampleFormat::U24 => value.min(8_388_607.0 / 8_388_608.0),
        _ => value,
    };
    T::from_sample(sample)
}

impl Limiter {
    fn new(rate: f64) -> Self {
        Self { envelope: PeakEnvelope::new(rate) }
    }

    fn passes_unchanged(&self, stereo: &[f32]) -> bool {
        // With unity gain and no peaks the whole stereo block passes unchanged. Check every
        // sample so the compiler can vectorize the scan. A single peak needs the normal
        // frame order for both the attack and the release.
        self.envelope.at_unity() && stereo.iter().fold(true, |ok, s| ok & (s.abs() <= 1.0))
    }

    fn limit_stereo(&mut self, stereo: &mut [f32]) {
        if !self.passes_unchanged(stereo) {
            for [left, right] in stereo.as_chunks_mut::<CHANNELS>().0 {
                (*left, *right) = self.limited(*left, *right);
            }
        }
    }

    fn write<T: SizedSample + FromSample<f32>>(&mut self, stereo: &[f32], part: &mut [T], channels: usize) {
        if channels == CHANNELS && self.passes_unchanged(stereo) {
            for (out, &sample) in part.iter_mut().zip(stereo) {
                *out = device_sample(sample);
            }
            return;
        }

        for (frame, pair) in part.chunks_exact_mut(channels).zip(stereo.as_chunks::<CHANNELS>().0) {
            let (left, right) = self.limited(pair[0], pair[1]);
            match frame {
                [mono] => *mono = device_sample((left + right) * 0.5),
                [first, second, rest @ ..] => {
                    *first = device_sample(left);
                    *second = device_sample(right);
                    rest.fill(T::EQUILIBRIUM);
                }
                [] => {}
            }
        }
    }

    fn limited(&mut self, left: f32, right: f32) -> (f32, f32) {
        let (left, right) = self.apply(left, right);
        // The clamp catches the rounding of `1 / peak`.
        (left.clamp(-1.0, 1.0), right.clamp(-1.0, 1.0))
    }

    /// One stereo frame through the limiter.
    fn apply(&mut self, left: f32, right: f32) -> (f32, f32) {
        // A bad float sample must not silence its neighbour or affect the gain of later frames.
        let left = if left.is_finite() { left } else { 0.0 };
        let right = if right.is_finite() { right } else { 0.0 };
        self.envelope.apply([f64::from(left), f64::from(right)], 1.0).into()
    }
}

/// What the system states about the output's latency beyond what cpal's callback times
/// include, in frames at the device's rate.
fn extra_latency_frames() -> u32 {
    #[cfg(target_os = "macos")]
    {
        super::coreaudio::default_output_stream_latency().unwrap_or(0)
    }
    #[cfg(not(target_os = "macos"))]
    {
        // ALSA's delay, which cpal uses, covers the whole way to the device, PipeWire and
        // PulseAudio behind it included. On Windows cpal's timestamps come from WASAPI's
        // stream latency and buffer padding, which is all the system tells.
        0
    }
}

/// Plays on the system's default output device, at the sample rate the device is running at.
///
/// The device is never reconfigured: the engine resamples to whatever rate it finds. The
/// engine's stereo stream goes to the first two channels of a device with more, and is mixed
/// to mono for a device with one.
///
/// When the system switches to another default device, the output reports it and the engine
/// reopens the output on the new device. A change of the device's sample rate is reported
/// where the backend reports it, and the engine then reopens the output at the new rate. On
/// macOS it is not reported for the default device: the system converts the stream to the new
/// rate itself, so playback goes on, no longer bit-exact, until the output is reopened, for
/// example after a change of the default device.
///
/// What would go beyond full scale is turned down by a limiter instead of being clipped;
/// audio within full scale passes untouched. Every callback reports the latency the system
/// states for the device ([`Renderer::set_latency`]): on macOS cpal's timing (the device's
/// buffer, latency and safety offset) plus the latency of the device's output stream, on
/// Linux the delay ALSA reports.
#[derive(Default)]
pub struct DeviceOutput {
    prepared: Option<Prepared>,
    active: Option<Active>,
}

struct Active {
    // None while an ALSA device that rejected pause is closed.
    stream: Option<cpal::Stream>,
    events: OutputEvents,
    #[cfg(target_os = "linux")]
    returned: rtrb::Consumer<Audio>,
}

#[derive(PartialEq, Eq)]
struct Prepared {
    config: StreamConfig,
    format: SampleFormat,
    info: OutputInfo,
}

struct Audio {
    renderer: Renderer,
    limiter: Limiter,
}

#[cfg(not(target_os = "linux"))]
type Callback = Audio;

// Some ALSA devices cannot pause. CPAL joins its ALSA worker on stream
// drop, so the callback can return the live renderer before we reopen the
// device. The ring is touched only at teardown, never while rendering.
#[cfg(target_os = "linux")]
struct Callback {
    audio: Option<Audio>,
    return_to: rtrb::Producer<Audio>,
}

#[cfg(target_os = "linux")]
impl Callback {
    fn new(audio: Audio) -> (Self, rtrb::Consumer<Audio>) {
        let (return_to, returned) = rtrb::RingBuffer::new(1);
        (Self { audio: Some(audio), return_to }, returned)
    }
}

#[cfg(target_os = "linux")]
impl Drop for Callback {
    fn drop(&mut self) {
        if let Some(mut audio) = self.audio.take() {
            audio.renderer.suspend();
            let _ = self.return_to.push(audio);
        }
    }
}

fn is_endpoint(id: &str) -> bool {
    // These names follow the default route, even when the headphones change.
    !id.trim().is_empty() && !id.eq_ignore_ascii_case("default") && !id.eq_ignore_ascii_case("output_default")
}

fn device_id(device: &cpal::Device) -> Option<String> {
    device.id().ok().filter(|id| is_endpoint(id.id())).map(|id| id.to_string())
}

fn check_route(prepared: Option<&str>, current: Option<&str>, events: &OutputEvents) -> Result<(), OutputError> {
    if prepared != current || events.route_invalidated() {
        return Err(OutputError::DeviceChanged);
    }
    Ok(())
}

impl Prepared {
    fn play(&self, stream: &cpal::Stream, events: &OutputEvents) -> Result<(), OutputError> {
        // Some backends can follow the system default while the stream is being built.
        // Query on the engine thread, before the first callback or resuming from idle.
        check_route(self.info.device_id.as_deref(), device_id(&default_device()?).as_deref(), events)?;
        stream.play().map_err(backend_error)
    }
}

impl DeviceOutput {
    /// An output on the default device. The device is looked up when playback starts.
    pub fn new() -> Self {
        Self::default()
    }

    fn open(&mut self, audio: Audio, events: OutputEvents) -> Result<(), OutputError> {
        self.active = None;
        let prepared = self.prepared.as_ref().ok_or(OutputError::NotOpen)?;
        let device = default_device()?;
        check_route(prepared.info.device_id.as_deref(), device_id(&device).as_deref(), &events)?;
        let config = prepared.config;
        let notices = events.clone();
        #[cfg(target_os = "linux")]
        let (callback, returned) = Callback::new(audio);
        #[cfg(not(target_os = "linux"))]
        let callback = audio;
        let stream = match prepared.format {
            SampleFormat::F32 if usize::from(config.channels) == CHANNELS => {
                build_with(&device, config, callback, events, |renderer, limiter, part| {
                    renderer.render(part);
                    limiter.limit_stereo(part);
                })
            }
            SampleFormat::F32 => build::<f32>(&device, config, callback, events),
            SampleFormat::F64 => build::<f64>(&device, config, callback, events),
            SampleFormat::I8 => build::<i8>(&device, config, callback, events),
            SampleFormat::I16 => build::<i16>(&device, config, callback, events),
            SampleFormat::I24 => build::<cpal::I24>(&device, config, callback, events),
            SampleFormat::I32 => build::<i32>(&device, config, callback, events),
            SampleFormat::I64 => build::<i64>(&device, config, callback, events),
            SampleFormat::U8 => build::<u8>(&device, config, callback, events),
            SampleFormat::U16 => build::<u16>(&device, config, callback, events),
            SampleFormat::U24 => build::<cpal::U24>(&device, config, callback, events),
            SampleFormat::U32 => build::<u32>(&device, config, callback, events),
            SampleFormat::U64 => build::<u64>(&device, config, callback, events),
            other => return Err(OutputError::UnsupportedConfig(format!("sample format {other}"))),
        }?;
        prepared.play(&stream, &notices)?;
        self.active = Some(Active {
            stream: Some(stream),
            events: notices,
            #[cfg(target_os = "linux")]
            returned,
        });
        Ok(())
    }

    #[cfg(target_os = "linux")]
    fn resume_closed(&mut self) -> Result<(), OutputError> {
        let Active { mut returned, events, .. } = self.active.take().ok_or(OutputError::NotOpen)?;
        let audio = returned.pop().map_err(|_| OutputError::NotOpen)?;
        // A default device can change rate or route while it is closed.
        // Let the engine rebuild its resampler and DSP in that case.
        let previous = self.prepared.take().ok_or(OutputError::NotOpen)?;
        self.prepare()?;
        if self.prepared.as_ref() != Some(&previous) {
            return Err(OutputError::DeviceChanged);
        }
        self.open(audio, events)
    }
}

fn backend_error(error: cpal::Error) -> OutputError {
    match error.kind() {
        ErrorKind::DeviceChanged | ErrorKind::StreamInvalidated => OutputError::DeviceChanged,
        ErrorKind::DeviceNotAvailable | ErrorKind::HostUnavailable => OutputError::DeviceLost(error.to_string()),
        ErrorKind::UnsupportedConfig => OutputError::UnsupportedConfig(error.to_string()),
        _ => OutputError::Backend(error.to_string()),
    }
}

fn default_device() -> Result<cpal::Device, OutputError> {
    cpal::default_host().default_output_device().ok_or(OutputError::NoDevice)
}

impl Output for DeviceOutput {
    fn prepare(&mut self) -> Result<OutputInfo, OutputError> {
        let device = default_device()?;
        let name = device.description().map(|d| d.name().to_string()).unwrap_or_else(|_| "unknown device".to_string());
        // The configuration the device is in right now.
        let supported = device.default_output_config().map_err(backend_error)?;
        let format = supported.sample_format();
        let config: StreamConfig = supported.into();
        if config.channels == 0 || config.sample_rate == 0 {
            return Err(OutputError::UnsupportedConfig(format!(
                "{} channels at {} Hz",
                config.channels, config.sample_rate
            )));
        }
        let device_id = device_id(&device);
        let info = OutputInfo { name, device_id, sample_rate: config.sample_rate, channels: config.channels };
        self.prepared = Some(Prepared { config, format, info: info.clone() });
        Ok(info)
    }

    fn start(&mut self, renderer: Renderer, events: OutputEvents) -> Result<(), OutputError> {
        let limiter = Limiter::new(f64::from(renderer.sample_rate()));
        self.open(Audio { renderer, limiter }, events)
    }

    fn pause(&mut self) -> Result<(), OutputError> {
        let active = self.active.as_mut().ok_or(OutputError::NotOpen)?;
        let result = active.stream.as_ref().ok_or(OutputError::NotOpen)?.pause();
        #[cfg(target_os = "linux")]
        if result.is_err() {
            active.stream = None;
            return Ok(());
        }
        result.map_err(backend_error)
    }

    fn resume(&mut self) -> Result<(), OutputError> {
        let active = self.active.as_ref().ok_or(OutputError::NotOpen)?;
        if let Some(stream) = &active.stream {
            return self.prepared.as_ref().ok_or(OutputError::NotOpen)?.play(stream, &active.events);
        }
        #[cfg(target_os = "linux")]
        return self.resume_closed();
        #[cfg(not(target_os = "linux"))]
        Err(OutputError::NotOpen)
    }

    fn close(&mut self) {
        self.active = None;
        self.prepared = None;
    }
}

fn build<T>(
    device: &cpal::Device,
    config: StreamConfig,
    callback: Callback,
    events: OutputEvents,
) -> Result<cpal::Stream, OutputError>
where
    T: SizedSample + FromSample<f32>,
{
    let channels = usize::from(config.channels);
    let mut scratch = vec![0.0f32; SCRATCH_FRAMES * CHANNELS];
    build_with(device, config, callback, events, move |renderer, limiter, part: &mut [T]| {
        let stereo = &mut scratch[..part.len() / channels * CHANNELS];
        renderer.render(stereo);
        limiter.write(stereo, part, channels);
    })
}

fn build_with<T: SizedSample>(
    device: &cpal::Device,
    config: StreamConfig,
    mut callback: Callback,
    events: OutputEvents,
    mut render: impl FnMut(&mut Renderer, &mut Limiter, &mut [T]) + Send + 'static,
) -> Result<cpal::Stream, OutputError> {
    let channels = usize::from(config.channels);
    let rate = f64::from(config.sample_rate);
    // Looked up once per stream: it belongs to the device, and a device change reopens the
    // stream.
    let extra_frames = f64::from(extra_latency_frames());

    // Runs on the audio thread: nothing here may lock, allocate or block.
    let data_callback = move |data: &mut [T], info: &OutputCallbackInfo| {
        #[cfg(target_os = "linux")]
        let Some(Audio { renderer, limiter }) = callback.audio.as_mut() else {
            data.fill(T::EQUILIBRIUM);
            return;
        };
        #[cfg(not(target_os = "linux"))]
        let Audio { renderer, limiter } = &mut callback;
        let timestamp = info.timestamp();
        let delay = timestamp.playback.saturating_duration_since(timestamp.callback);
        let latency = (delay.as_secs_f64() * rate + extra_frames).min(rate * 2.0) as u32;
        renderer.set_device_timing(latency, data.len() / channels);

        for part in data.chunks_mut(SCRATCH_FRAMES * channels) {
            render(renderer, limiter, part);
        }
    };

    // May run on the audio thread as well: it only raises flags.
    let error_callback = move |error: cpal::Error| match error.kind() {
        ErrorKind::Xrun => events.xrun(),
        // The backend rerouted the stream to the new default device, or the device changed its
        // sample rate. Either way the stream no longer runs at a rate chosen for the device.
        ErrorKind::DeviceChanged | ErrorKind::StreamInvalidated => events.device_changed(),
        ErrorKind::DeviceNotAvailable | ErrorKind::HostUnavailable => events.device_lost(),
        // The stream plays, only without realtime priority.
        ErrorKind::RealtimeDenied => {}
        _ => events.stream_failed(),
    };

    device.build_output_stream(config, data_callback, error_callback, Some(BUILD_TIMEOUT)).map_err(backend_error)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    fn device_stream(
        ramp_frames: u32,
    ) -> (crate::pipeline::Feeder, Renderer, std::sync::Arc<crate::pipeline::Controls>) {
        use crate::pipeline::{self, Controls};
        use std::{sync::Arc, thread};

        let config =
            pipeline::StreamConfig { sample_rate: 48_000, buffer_frames: 1024, ramp_frames, volume_ramp_frames: 0 };
        let controls = Arc::new(Controls::new(1.));
        let (feeder, mut renderer, _) = pipeline::stream(config, controls.clone(), thread::current(), None);
        renderer.disable_prefill();
        (feeder, renderer, controls)
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn closing_mid_fade_cannot_replay_a_replaced_track() {
        use std::sync::atomic::Ordering;

        let (mut feeder, mut renderer, controls) = device_stream(48);
        feeder.push(&[0.5; 512]);
        let mut frames = [0.; 16 * CHANNELS];
        renderer.render(&mut frames);
        controls.paused.store(true, Ordering::Release);
        renderer.render(&mut frames);
        assert!(frames[0] > frames[frames.len() - 1] && frames[frames.len() - 1] > 0.);

        let (callback, mut returned) = Callback::new(Audio { renderer, limiter: Limiter::new(48_000.) });
        drop(callback);
        feeder.flush(true, true, None);
        feeder.push(&[-0.5; 512]);
        controls.paused.store(false, Ordering::Release);
        let mut renderer = returned.pop().unwrap().renderer;
        assert_eq!(renderer.render(&mut frames), 16);
        assert!(frames.iter().all(|&sample| sample <= 0.));
        assert!(frames[frames.len() - 1] < frames[0]);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn closing_an_unpausable_device_preserves_buffered_frames_and_limiter_gain() {
        let (mut feeder, mut renderer, _) = device_stream(0);
        feeder.push(&[0.25, -0.25, 0.5, -0.5, 0.75, -0.75]);
        let mut frame = [0.; CHANNELS];
        assert_eq!(renderer.render(&mut frame), 1);
        assert_eq!(frame, [0.25, -0.25]);
        let mut limiter = Limiter::new(48_000.);
        limiter.apply(2., -2.);
        let (callback, mut returned) = Callback::new(Audio { renderer, limiter });
        assert!(returned.pop().is_err());
        std::thread::spawn(move || drop(callback)).join().unwrap();
        let mut audio = returned.pop().unwrap();
        assert_eq!(audio.limiter.apply(0.5, -0.5), limiter.apply(0.5, -0.5));
        assert_eq!(audio.renderer.render(&mut frame), 1);
        assert_eq!(frame, [0.5, -0.5]);
        let (callback, mut returned) = Callback::new(audio);
        drop(callback);
        assert_eq!(returned.pop().unwrap().renderer.render(&mut frame), 1);
        assert_eq!(frame, [0.75, -0.75]);
        assert!(returned.pop().is_err());
    }

    #[test]
    fn a_profile_requires_a_stable_output_even_during_stream_construction() {
        for alias in ["", " ", "default", "Default", "output_default"] {
            assert!(!is_endpoint(alias));
        }
        assert!(is_endpoint("default-speaker"));
        let events = OutputEvents::new(std::thread::current());
        let a = Some("usb:a");
        let b = Some("usb:b");
        assert_eq!(check_route(a, a, &events), Ok(()));
        assert_eq!(check_route(None, None, &events), Ok(()));
        for (old, new) in [(a, b), (a, None), (None, b)] {
            assert_eq!(check_route(old, new, &events), Err(OutputError::DeviceChanged));
        }
        events.xrun();
        assert_eq!(check_route(a, a, &events), Ok(()));
        events.device_changed();
        assert_eq!(check_route(a, a, &events), Err(OutputError::DeviceChanged));
        assert!(events.take().device_changed);
        events.device_lost();
        assert_eq!(check_route(None, None, &events), Err(OutputError::DeviceChanged));
    }

    #[test]
    fn both_24_bit_formats_keep_positive_peaks_positive() {
        use cpal::{I24, Sample, U24};
        for channels in [1, 2, 6] {
            for peak in [1.0, 2.0] {
                for sign in [1.0, -1.0] {
                    let mut signed = vec![I24::from_sample(0.0f32); channels];
                    let mut unsigned = vec![U24::from_sample(0.0f32); channels];
                    let stereo = [sign * peak; CHANNELS];
                    Limiter::new(48_000.).write(&stereo, &mut signed, channels);
                    Limiter::new(48_000.).write(&stereo, &mut unsigned, channels);
                    for i in 0..channels {
                        let value = if i >= CHANNELS {
                            0
                        } else if sign > 0. {
                            8_388_607
                        } else {
                            -8_388_608
                        };
                        assert_eq!(signed[i].inner(), value);
                        assert_eq!(unsigned[i].inner(), value + 8_388_608);
                    }
                }
            }
        }
        let mut out = [I24::from_sample(0.0f32); 4];
        Limiter::new(48_000.).write(&[0.5, -0.5, 1.0 / 8_388_608.0, 0.0], &mut out, CHANNELS);
        assert_eq!(out.map(I24::inner), [4_194_304, -4_194_304, 1, 0]);
    }

    #[test]
    fn malformed_samples_silence_only_the_bad_channel_without_triggering_release() {
        let input = [f32::NAN, 0.6, -0.2, f32::INFINITY, f32::NEG_INFINITY, -0.9, 0.25, 0.25];
        let expected = [0., 0.6, -0.2, 0., 0., -0.9, 0.25, 0.25];
        let mut stereo = input;
        Limiter::new(48_000.).limit_stereo(&mut stereo);
        assert_eq!(stereo, expected);
        let mut wide = [0f64; 8];
        Limiter::new(48_000.).write(&input, &mut wide, CHANNELS);
        assert_eq!(wide, expected.map(f64::from));
    }

    #[test]
    fn boosted_dsp_peaks_are_limited_together_across_blocks() {
        use crate::dsp::{DspSettings, Processor};

        let settings = DspSettings { eq_enabled: true, preamp_db: 6.0, ..DspSettings::default() };
        let mut processor = Processor::new(settings.prepare(48_000).unwrap());
        let mut limiter = Limiter::new(48_000.0);
        let mut loud = [1.0, -0.25];
        processor.process(&mut loud);
        assert!(loud[0] > 1.9);
        limiter.limit_stereo(&mut loud);
        assert_eq!(loud, [1.0, -0.25]);
        let mut quiet = [0.25, -0.125];
        processor.process(&mut quiet);
        limiter.limit_stereo(&mut quiet);
        assert!((0.25..0.251).contains(&quiet[0]));
        assert_eq!(quiet[1], -0.5 * quiet[0]);
    }

    #[test]
    fn steady_bass_keeps_its_shape_between_peaks_at_any_gain() {
        for rate in [44_100, 48_000, 96_000] {
            for hz in [20., 50., 100.] {
                for boost in [2., 128., 1e15, f32::MAX] {
                    let mut limiter = Limiter::new(f64::from(rate));
                    let step = std::f64::consts::TAU * hz / f64::from(rate);
                    for i in 0..rate / 5 {
                        let sample = (step * f64::from(i)).cos() as f32;
                        let (left, right) = limiter.limited(sample * boost, -0.25 * sample * boost);
                        assert!(
                            (sample - left).abs() < 1e-5,
                            "{rate} Hz, {hz} Hz, {boost}x, frame {i}: {sample} vs {left}"
                        );
                        assert!((right + 0.25 * sample).abs() < 1e-5);
                    }
                }
            }
        }
    }

    #[test]
    fn stereo_blocks_match_frame_processing_across_peaks_and_release() {
        let mut limiter = Limiter::new(48_000.0);
        let mut direct = limiter;
        let mut reference = limiter;
        let mut input = [0.5; 1024];
        let mut output = [0.0; 1024];
        for block in 0..100 {
            input[1023] = if block == 1 { -2.0 } else { -1.0 };
            limiter.write(&input, &mut output, CHANNELS);
            let mut in_place = input;
            direct.limit_stereo(&mut in_place);
            assert_eq!(in_place, output);
            assert_eq!(direct.envelope, limiter.envelope);
            for (pair, actual) in input.as_chunks::<2>().0.iter().zip(output.as_chunks::<2>().0) {
                let (left, right) = reference.apply(pair[0], pair[1]);
                assert_eq!(*actual, [left.clamp(-1.0, 1.0), right.clamp(-1.0, 1.0)]);
            }
            assert_eq!(limiter.envelope, reference.envelope);
        }
        assert!(limiter.envelope.at_unity());
    }

    #[test]
    fn the_limiter_leaves_full_scale_audio_untouched() {
        let mut limiter = Limiter::new(48_000.0);
        for i in 0..48_000 {
            let left = ((i as f32) * 0.01).sin();
            let right = -1.0 + (i % 3) as f32;
            assert_eq!(limiter.apply(left, right), (left, right), "frame {i}");
        }
    }

    #[test]
    fn the_limiter_turns_a_peak_down_instead_of_clipping_it_and_recovers() {
        let mut limiter = Limiter::new(48_000.0);
        // Twice full scale on the right: both channels are scaled alike, to exactly fit.
        let (left, right) = limiter.apply(0.5, -2.0);
        assert_eq!((left, right), (0.25, -1.0));
        // Hold one half-cycle at 20 Hz, then come back smoothly.
        for _ in 0..1_200 {
            assert_eq!(limiter.apply(0.5, 0.5), (0.25, 0.25));
        }
        let (left, _) = limiter.apply(0.5, 0.5);
        assert!(left > 0.25 && left < 0.26, "{left}");
        let mut last = left;
        let mut frames = 0;
        loop {
            let (left, _) = limiter.apply(0.5, 0.5);
            assert!(left >= last && left <= 0.5, "the recovery is smooth: {last} then {left}");
            last = left;
            frames += 1;
            if left == 0.5 {
                break;
            }
            assert!(frames < 48_000, "recovered within a second");
        }
        assert!(frames > 2_400, "not at once: {frames} frames");
        // Back to exactly 1: untouched again.
        assert_eq!(limiter.apply(0.123, -0.987), (0.123, -0.987));
        // Nothing goes over on the way.
        let mut limiter = Limiter::new(48_000.0);
        for i in 0..4_800 {
            let sample = 3.0 * ((i as f32) * 0.05).sin();
            let (left, right) = limiter.apply(sample, sample * 0.5);
            assert!(left.abs() <= 1.000_001 && right.abs() <= 1.000_001, "frame {i}: {left} {right}");
        }
    }
}
