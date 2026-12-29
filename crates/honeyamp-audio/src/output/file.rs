//! A sink that writes the stream to a WAV file.

use std::path::{Path, PathBuf};
use std::thread::{self, JoinHandle};

use super::{Output, OutputEvents, OutputInfo, Renderer, StreamState};
use crate::error::OutputError;
use crate::pipeline::CHANNELS;
use crate::wav::{WavFormat, WavWriter};

/// An output that writes the engine's stream to a stereo WAV file, as fast as the engine can
/// decode.
///
/// The file holds exactly what a device would have been given: pauses add nothing to it, and
/// what a seek or a skip dropped is not in it. The file is complete once the engine has shut
/// down.
pub struct FileSink {
    path: PathBuf,
    sample_rate: u32,
    format: WavFormat,
    worker: Option<JoinHandle<()>>,
}

impl FileSink {
    /// A sink that will write `path` at `sample_rate` in `format`. The file is created when
    /// playback starts.
    pub fn new(path: &Path, sample_rate: u32, format: WavFormat) -> Self {
        Self { path: path.to_path_buf(), sample_rate, format, worker: None }
    }
}

fn file_error(path: &Path, error: &std::io::Error) -> OutputError {
    OutputError::File { path: path.to_path_buf(), message: error.to_string() }
}

impl Output for FileSink {
    fn prepare(&mut self) -> Result<OutputInfo, OutputError> {
        if self.sample_rate == 0 {
            return Err(OutputError::UnsupportedConfig("a sample rate of 0 Hz".into()));
        }
        Ok(OutputInfo {
            name: self.path.display().to_string(),
            device_id: None,
            sample_rate: self.sample_rate,
            channels: CHANNELS as u16,
        })
    }

    fn start(&mut self, mut renderer: Renderer, events: OutputEvents) -> Result<(), OutputError> {
        self.close();
        let path = self.path.clone();
        let mut writer = WavWriter::create(&path, self.sample_rate, CHANNELS as u16, self.format)
            .map_err(|e| file_error(&path, &e))?;
        let worker = thread::Builder::new().name("ha-file-sink".into()).spawn(move || {
            let mut buffer = vec![0.0f32; 16_384 * CHANNELS];
            let mut failed = false;
            loop {
                let pulled = renderer.pull_blocking(&mut buffer, true);
                // After a failed write the audio is still consumed, so that the engine does
                // not stall; it is told once.
                if !failed && let Err(e) = writer.write(&buffer[..pulled.frames * CHANNELS]) {
                    failed = true;
                    events.error(file_error(&path, &e));
                }
                if pulled.state == StreamState::Closed {
                    break;
                }
            }
            if !failed && let Err(e) = writer.finish() {
                events.error(file_error(&path, &e));
            }
        });
        self.worker = Some(worker.map_err(|e| OutputError::Backend(format!("cannot start the sink thread: {e}")))?);
        Ok(())
    }

    fn close(&mut self) {
        if let Some(worker) = self.worker.take() {
            // The worker leaves when the engine closes the stream, which it does before
            // calling this.
            worker.thread().unpark();
            let _ = worker.join();
        }
    }
}
