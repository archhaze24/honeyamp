//! Error types of the crate.
//!
//! Errors travel inside [`Event`](crate::Event)s to other threads, so they own their data and
//! are cheap to clone: foreign error values are kept as text.

use std::io;
use std::path::PathBuf;

use symphonia::core::errors::Error as SymphoniaError;
use thiserror::Error;

/// A file could not be opened, decoded or repositioned.
#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum DecodeError {
    /// A seek went past the end of the downloaded part. The decoder has not moved.
    #[error("this part of the track has not loaded yet")]
    NotBuffered,
    /// The response exceeds the memory limit for seeking. Playback can continue.
    #[error("the track is too large to keep in the seek buffer")]
    BufferLimit,
    /// The service refused a stream request until the specified delay has passed.
    #[error("{message}")]
    RateLimited {
        /// Minimum wait before retrying.
        delay: std::time::Duration,
        /// Safe text for callers that cannot retry.
        message: String,
    },
    /// The file could not be opened or read.
    #[error("cannot read {}: {message}", path.display())]
    Io {
        /// The file.
        path: PathBuf,
        /// The kind of the underlying I/O error.
        kind: io::ErrorKind,
        /// The text of the underlying I/O error.
        message: String,
    },
    /// The container or the codec is not one this crate can play.
    #[error("unsupported format: {0}")]
    Unsupported(String),
    /// The file is damaged beyond what the decoder can skip over.
    #[error("damaged file: {0}")]
    Malformed(String),
    /// The file has no audio track.
    #[error("no audio track")]
    NoAudioTrack,
    /// The container does not state a property that decoding needs.
    #[error("the file does not state its {0}")]
    MissingParameter(&'static str),
    /// The channel count has no defined mapping to stereo.
    #[error("{0} channels cannot be mapped to stereo")]
    UnsupportedChannels(usize),
    /// Integer samples were requested from a decoder that does not produce them.
    #[error("the decoder does not produce integer samples")]
    NotInteger,
    /// The requested position could not be reached.
    #[error("cannot seek: {0}")]
    Seek(String),
    /// The sample rate converter rejected its configuration or input.
    #[error("resampler: {0}")]
    Resampler(String),
}

impl DecodeError {
    pub(crate) fn io(path: &std::path::Path, error: &io::Error) -> Self {
        if let Some(limit @ Self::RateLimited { .. }) = error.get_ref().and_then(|e| e.downcast_ref::<Self>()) {
            return limit.clone();
        }
        Self::Io { path: path.to_path_buf(), kind: error.kind(), message: error.to_string() }
    }

    pub(crate) fn from_symphonia(path: &std::path::Path, error: SymphoniaError) -> Self {
        match error {
            SymphoniaError::IoError(e) => Self::io(path, &e),
            SymphoniaError::DecodeError(msg) => Self::Malformed(msg.to_string()),
            SymphoniaError::SeekError(kind) => Self::Seek(format!("{kind:?}")),
            SymphoniaError::Unsupported(msg) => Self::Unsupported(msg.to_string()),
            other => Self::Malformed(other.to_string()),
        }
    }
}

/// The audio output could not be opened or failed while running.
#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum OutputError {
    /// The system has no default output device.
    #[error("no output device")]
    NoDevice,
    /// The default output changed during startup or while the stream was suspended.
    #[error("the audio output changed before playback could start")]
    DeviceChanged,
    /// The device was unplugged or switched off.
    #[error("the output device is gone: {0}")]
    DeviceLost(String),
    /// The device offers no configuration the engine can drive.
    #[error("unsupported output configuration: {0}")]
    UnsupportedConfig(String),
    /// The audio backend reported an error.
    #[error("audio backend: {0}")]
    Backend(String),
    /// Writing the output file failed.
    #[error("cannot write {}: {message}", path.display())]
    File {
        /// The file.
        path: PathBuf,
        /// The text of the underlying I/O error.
        message: String,
    },
    /// The output was used before it was opened.
    #[error("the output is not open")]
    NotOpen,
}

/// The engine could not be started.
#[derive(Debug, Error)]
pub enum EngineError {
    /// A worker thread could not be spawned.
    #[error("cannot start the engine thread: {0}")]
    Spawn(#[from] io::Error),
}

/// A whole-file analysis did not finish.
#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum AnalysisError {
    /// The caller cancelled the analysis.
    #[error("cancelled")]
    Cancelled,
    /// The file could not be decoded.
    #[error(transparent)]
    Decode(#[from] DecodeError),
}
