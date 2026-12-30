use std::sync::Arc;
use std::thread;

use crate::output::{DeviceOutput, NullSink, Output, OutputEvents, Renderer};
use crate::pipeline::{self, CHANNELS, Controls, Feeder, Link, StreamConfig};

const RATE: u32 = 44_100;
const MAX_BYTES: usize = RATE as usize / 10 * CHANNELS * size_of::<i16>();

/// A live stereo stream for one interactive panel, independent of album playback.
pub struct PanelAudio {
    output: Box<dyn Output>,
    events: OutputEvents,
    feeder: Feeder,
    link: Arc<Link>,
    samples: Vec<f32>,
    previous: Option<[f32; CHANNELS]>,
    phase: u64,
}

impl PanelAudio {
    /// Open the default device, or a paced null sink when `null_audio` is set.
    pub fn new(null_audio: bool) -> Result<Self, String> {
        let output: Box<dyn Output> =
            if null_audio { Box::new(NullSink::paced(RATE, 1.0)) } else { Box::new(DeviceOutput::new()) };
        let (mut panel, renderer) = Self::prepare(output)?;
        panel.output.start(renderer, panel.events.clone()).map_err(|e| e.to_string())?;
        Ok(panel)
    }

    fn prepare(mut output: Box<dyn Output>) -> Result<(Self, Renderer), String> {
        let sample_rate = output.prepare().map_err(|e| e.to_string())?.sample_rate;
        let config = StreamConfig {
            sample_rate,
            buffer_frames: sample_rate.div_ceil(10) as usize,
            ramp_frames: 0,
            volume_ramp_frames: 0,
        };
        let events = OutputEvents::new(thread::current());
        let (feeder, mut renderer, link) =
            pipeline::stream(config, Arc::new(Controls::new(1.0)), thread::current(), None);
        renderer.disable_prefill();
        let samples = Vec::with_capacity(config.buffer_frames * CHANNELS);
        Ok((Self { output, events, feeder, link, samples, previous: None, phase: 0 }, renderer))
    }

    /// Set linear gain between silence and unity.
    pub fn set_volume(&mut self, volume: f32) {
        self.link.controls.set_volume(volume.clamp(0.0, 1.0));
    }

    /// Queue up to 100 ms of interleaved stereo PCM, signed 16-bit little-endian at 44,100 Hz.
    /// Drop any frames that do not fit. The producer never waits for space.
    pub fn push(&mut self, pcm: &[u8]) -> Result<(), String> {
        if pcm.len() > MAX_BYTES || !pcm.len().is_multiple_of(4) {
            return Err("expected at most 4410 complete stereo PCM frames".into());
        }
        let notices = self.events.take();
        if let Some(error) = notices.failed {
            return Err(error.to_string());
        }
        if notices.device_changed || notices.device_lost {
            return Err("panel audio output device changed or disconnected".into());
        }

        // Interpolate across packet boundaries without waiting for a full FFT block.
        // Phase counts time to the next output frame in units of 1 / (RATE * device_rate).
        let rate = u64::from(self.link.sample_rate());
        self.samples.clear();
        for &[a, b, c, d] in pcm.as_chunks::<4>().0 {
            let frame = [i16::from_le_bytes([a, b]), i16::from_le_bytes([c, d])].map(|s| f32::from(s) / 32768.0);
            if let Some(previous) = self.previous.replace(frame) {
                while self.phase <= rate {
                    let t = self.phase as f32 / rate as f32;
                    for i in 0..CHANNELS {
                        self.samples.push(previous[i] + t * (frame[i] - previous[i]));
                    }
                    self.phase += u64::from(RATE);
                }
                self.phase -= rate;
            } else {
                self.samples.extend_from_slice(&frame);
                self.phase = u64::from(RATE);
            }
        }
        let fit = self.samples.len().min(self.feeder.free_frames() * CHANNELS);
        self.feeder.push(&self.samples[..fit]);
        Ok(())
    }

    /// Reset interpolation now and discard pending audio on the next callback.
    pub fn clear(&mut self) {
        self.feeder.flush(false, false, None);
        self.previous = None;
    }
}

impl Drop for PanelAudio {
    fn drop(&mut self) {
        self.link.close();
        self.output.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn null_output_runs_on_the_panel_thread() {
        let mut panel = PanelAudio::new(true).unwrap();
        thread::spawn(move || {
            assert!(panel.push(&[0; 3]).is_err());
            assert!(panel.push(&[0; MAX_BYTES + 4]).is_err());
            panel.push(&[0; MAX_BYTES]).unwrap();
            panel.clear();
        })
        .join()
        .unwrap();
    }

    #[test]
    fn short_sounds_play_immediately_and_clear_discards_old_samples() {
        let (mut panel, mut renderer) = PanelAudio::prepare(Box::new(NullSink::new(RATE))).unwrap();
        panel.push(&[0; 4]).unwrap();
        panel.clear();
        panel.push(&[0, 128, 0, 64]).unwrap();
        let mut out = [1.0; 4];
        assert_eq!(renderer.render(&mut out), 1);
        assert_eq!(out, [-1.0, 0.5, 0.0, 0.0]);
        panel.set_volume(0.0);
        panel.push(&[0, 128, 0, 64]).unwrap();
        assert_eq!(renderer.render(&mut out), 1);
        assert_eq!(out, [0.0; 4]);
    }

    #[test]
    fn overflow_never_enters_the_carry_buffer() {
        let (mut panel, mut renderer) = PanelAudio::prepare(Box::new(NullSink::new(RATE))).unwrap();
        for _ in 0..10 {
            panel.push(&[0; MAX_BYTES]).unwrap();
        }
        assert_eq!(panel.feeder.produced(), u64::from(RATE / 10));
        renderer.render(&mut [0.0; 2]);
        panel.push(&[0; 8]).unwrap();
        assert_eq!(panel.feeder.produced(), u64::from(RATE / 10) + 1);
    }

    #[test]
    fn interpolation_stops_at_a_clear() {
        let (mut panel, mut renderer) = PanelAudio::prepare(Box::new(NullSink::new(2 * RATE))).unwrap();
        panel.push(&[0, 128, 0, 64]).unwrap();
        panel.push(&[0; 4]).unwrap();
        let mut out = [0.0; 6];
        assert_eq!(renderer.render(&mut out), 3);
        assert_eq!(out, [-1.0, 0.5, -0.5, 0.25, 0.0, 0.0]);
        panel.clear();
        panel.push(&[0, 128, 0, 64]).unwrap();
        assert_eq!(renderer.render(&mut out), 1);
        assert_eq!(out, [-1.0, 0.5, 0.0, 0.0, 0.0, 0.0]);
    }

    #[test]
    fn device_rate_conversion_preserves_phase_between_packets() {
        let (mut panel, mut renderer) = PanelAudio::prepare(Box::new(NullSink::new(48000))).unwrap();
        for _ in 0..6 {
            panel.push(&[0; 735 * 4]).unwrap();
        }
        assert_eq!(renderer.render(&mut [0.0; 4800 * CHANNELS]), 4799);
        panel.push(&[0; 4]).unwrap();
        assert_eq!(renderer.render(&mut [0.0; 4]), 2);
    }
}
