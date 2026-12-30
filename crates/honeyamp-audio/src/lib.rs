//! The playback engine of honeyamp: decoding, loudness, resampling and output.
//!
//! The crate plays FLAC, Opus and MP3 files gaplessly on the default output device. It knows
//! nothing about tags or libraries: the caller supplies files or seekable streams and their gain.
//!
//! - [`Engine`] plays a queue of [`Track`]s into an [`Output`](output::Output) and reports
//!   [`Event`]s. This is the entry point; its module documentation describes the threads and
//!   how gapless playback and gain work.
//! - [`loudness`] turns ReplayGain and Opus R128 tag values into the gain of a track.
//! - [`decode`] opens, decodes and seeks single files, with every codec's trimming handled.
//! - [`output`] has the outputs: the default device, a WAV file and a sink to nowhere.
//! - [`waveform_peaks`] and [`SpectrumTap`] provide what a seek bar and a visualizer draw.
//!
//! # Building
//!
//! Opus is decoded by libopus, which is compiled from bundled sources: CMake and a C compiler
//! are needed. On Linux the ALSA development files are needed as well.

#![warn(missing_docs)]

mod analysis;
pub mod decode;
pub mod dsp;
mod engine;
mod error;
mod event;
mod limiter;
pub mod loudness;
pub mod output;
mod panel;
mod pipeline;
mod resample;
mod speed;
pub(crate) mod stretch;
mod wav;

pub use crate::analysis::{Peaks, SpectrumTap, stream_peaks, stream_peaks_with_progress, waveform_peaks};
pub use crate::decode::{StreamBuffer, StreamSource};
pub use crate::engine::{
    DeviceChange, Engine, EngineConfig, EngineReading, EngineStats, OutputDelay, PlaybackState, Position, SeekId,
    Track, TrackId,
};
pub use crate::error::{AnalysisError, DecodeError, EngineError, OutputError};
pub use crate::event::Event;
pub use crate::panel::PanelAudio;
pub use crate::speed::PlaybackSpeed;
pub use crate::wav::WavFormat;
pub use symphonia::core::io::MediaSource;
