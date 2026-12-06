//! The system's default output device, through cpal.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{ErrorKind, FromSample, OutputCallbackInfo, SampleFormat, SizedSample, StreamConfig};

use super::{Output, OutputEvents, OutputInfo, Renderer};
use crate::error::OutputError;
use crate::pipeline::CHANNELS;

/// Frames rendered per step inside one device callback. A callback that asks for more is
/// served in several steps, so the scratch buffer never has to grow on the audio thread.
const SCRATCH_FRAMES: usize = 4096;

/// How long building a stream may take before it counts as failed.
const BUILD_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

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
#[derive(Default)]
pub struct DeviceOutput {
    prepared: Option<(StreamConfig, SampleFormat)>,
    stream: Option<cpal::Stream>,
}

impl DeviceOutput {
    /// An output on the default device. The device is looked up when playback starts.
    pub fn new() -> Self {
        Self::default()
    }
}

fn backend_error(error: cpal::Error) -> OutputError {
    match error.kind() {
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
        let info = OutputInfo { name, sample_rate: config.sample_rate, channels: config.channels };
        self.prepared = Some((config, format));
        Ok(info)
    }

    fn start(&mut self, renderer: Renderer, events: OutputEvents) -> Result<(), OutputError> {
        self.stream = None;
        let (config, format) = self.prepared.ok_or(OutputError::NotOpen)?;
        // Looked up again instead of kept: the handle must not outlive a device change.
        let device = default_device()?;
        let stream = match format {
            SampleFormat::F32 => build::<f32>(&device, config, renderer, events),
            SampleFormat::F64 => build::<f64>(&device, config, renderer, events),
            SampleFormat::I8 => build::<i8>(&device, config, renderer, events),
            SampleFormat::I16 => build::<i16>(&device, config, renderer, events),
            SampleFormat::I24 => build::<cpal::I24>(&device, config, renderer, events),
            SampleFormat::I32 => build::<i32>(&device, config, renderer, events),
            SampleFormat::I64 => build::<i64>(&device, config, renderer, events),
            SampleFormat::U8 => build::<u8>(&device, config, renderer, events),
            SampleFormat::U16 => build::<u16>(&device, config, renderer, events),
            SampleFormat::U24 => build::<cpal::U24>(&device, config, renderer, events),
            SampleFormat::U32 => build::<u32>(&device, config, renderer, events),
            SampleFormat::U64 => build::<u64>(&device, config, renderer, events),
            other => return Err(OutputError::UnsupportedConfig(format!("sample format {other}"))),
        }?;
        stream.play().map_err(backend_error)?;
        self.stream = Some(stream);
        Ok(())
    }

    fn pause(&mut self) -> Result<(), OutputError> {
        self.stream.as_ref().ok_or(OutputError::NotOpen)?.pause().map_err(backend_error)
    }

    fn resume(&mut self) -> Result<(), OutputError> {
        self.stream.as_ref().ok_or(OutputError::NotOpen)?.play().map_err(backend_error)
    }

    fn close(&mut self) {
        self.stream = None;
        self.prepared = None;
    }
}

fn build<T>(
    device: &cpal::Device,
    config: StreamConfig,
    mut renderer: Renderer,
    events: OutputEvents,
) -> Result<cpal::Stream, OutputError>
where
    T: SizedSample + FromSample<f32>,
{
    let channels = usize::from(config.channels);
    let rate = f64::from(config.sample_rate);
    let mut scratch = vec![0.0f32; SCRATCH_FRAMES * CHANNELS];

    // Runs on the audio thread: nothing here may lock, allocate or block.
    let data_callback = move |data: &mut [T], info: &OutputCallbackInfo| {
        let timestamp = info.timestamp();
        let delay = timestamp.playback.saturating_duration_since(timestamp.callback);
        renderer.set_latency((delay.as_secs_f64() * rate).min(rate * 2.0) as u32);

        for part in data.chunks_mut(SCRATCH_FRAMES * channels) {
            let stereo = &mut scratch[..part.len() / channels * CHANNELS];
            renderer.render(stereo);
            for (frame, pair) in part.chunks_exact_mut(channels).zip(stereo.as_chunks::<CHANNELS>().0) {
                // Full scale is the limit of every device: what exceeds it is clipped here,
                // where it is at least defined.
                let left = pair[0].clamp(-1.0, 1.0);
                let right = pair[1].clamp(-1.0, 1.0);
                match frame {
                    [mono] => *mono = T::from_sample((left + right) * 0.5),
                    [first, second, rest @ ..] => {
                        *first = T::from_sample(left);
                        *second = T::from_sample(right);
                        rest.fill(T::EQUILIBRIUM);
                    }
                    [] => {}
                }
            }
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
