//! A sink that writes the stream to a WAV file as fast as the decoder can produce it.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::thread;
use std::time::Duration;

use rtrb::Consumer;

use crate::Result;
use crate::engine::{OUT_CHANNELS, Shared, Sink};
use crate::wav::{WavFormat, WavWriter};

pub struct FileSink {
    writer: WavWriter,
    rate: u32,
}

impl FileSink {
    pub fn create(path: &Path, rate: u32, format: WavFormat) -> Result<Self> {
        let writer = WavWriter::create(path, rate, OUT_CHANNELS as u16, format)?;
        Ok(Self { writer, rate })
    }

    /// Frames written to the file.
    pub fn frames(&self) -> u64 {
        self.writer.frames()
    }

    /// Samples that were saturated while converting to an integer format.
    pub fn clipped(&self) -> u64 {
        self.writer.clipped()
    }
}

impl Sink for FileSink {
    fn sample_rate(&self) -> u32 {
        self.rate
    }

    fn producer_backoff(&self) -> Duration {
        // Nothing here runs in real time: keep the decoder thread busy.
        Duration::from_micros(50)
    }

    fn run(&mut self, mut consumer: Consumer<f32>, shared: &Arc<Shared>) -> Result<()> {
        let mut buf = vec![0.0f32; 1 << 16];
        loop {
            // Read the flag before looking at the buffer: once it is set nothing more arrives,
            // so "done and empty" really is the end.
            let done = shared.decoder_done.load(Ordering::Acquire);
            let n = (consumer.slots() / OUT_CHANNELS * OUT_CHANNELS).min(buf.len());
            if n == 0 {
                if done || shared.stop.load(Ordering::Acquire) {
                    break;
                }
                thread::sleep(Duration::from_micros(50));
                continue;
            }
            consumer
                .pop_entire_slice(&mut buf[..n])
                .map_err(|_| "ring buffer returned fewer samples than it reported")?;
            self.writer.write(&buf[..n])?;
            shared.frames_played.fetch_add((n / OUT_CHANNELS) as u64, Ordering::Release);
        }
        self.writer.finish()?;
        Ok(())
    }
}
