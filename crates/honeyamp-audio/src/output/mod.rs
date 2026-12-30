//! Where the audio goes: the default device, a WAV file, or nowhere.
//!
//! An [`Output`] pulls audio from the engine through a [`Renderer`]. The engine owns the output
//! and drives it from its own thread: it asks what sample rate the output runs at, hands over
//! a renderer for a stream at that rate, and suspends, resumes or reopens the output as
//! playback requires. An output reports what happens to it through [`OutputEvents`].
//!
//! The trait is public so that tests and tools can supply their own outputs.

#[cfg(target_os = "macos")]
mod coreaudio;
mod device;
mod file;
mod null;

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::Thread;

pub use self::device::DeviceOutput;
pub use self::file::FileSink;
pub use self::null::NullSink;
use crate::error::OutputError;
pub use crate::pipeline::{Pulled, Renderer, StreamState};

/// What an output runs at, as found by [`Output::prepare`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutputInfo {
    /// A name for people: the device name, or what kind of sink this is.
    pub name: String,
    /// Opaque local identifier when the audio backend provides one.
    pub device_id: Option<String>,
    /// The sample rate the engine resamples to.
    pub sample_rate: u32,
    /// Channels of the device. The engine's stream is stereo whatever this says.
    pub channels: u16,
}

/// A destination for the engine's audio.
///
/// The engine calls these methods from its own thread, never concurrently, in this order:
/// `prepare`, `start`, any number of `pause` and `resume`, `close`; then possibly `prepare`
/// again, when the device changed or failed.
pub trait Output: Send {
    /// Find the device and report what it runs at. Nothing is played yet.
    fn prepare(&mut self) -> Result<OutputInfo, OutputError>;

    /// Start pulling audio from `renderer`, whose stream has the sample rate that the last
    /// `prepare` reported. If the device changed in the meantime, return
    /// [`OutputError::DeviceChanged`] before pulling any audio. Report later problems through `events`.
    fn start(&mut self, renderer: Renderer, events: OutputEvents) -> Result<(), OutputError>;

    /// Stop pulling until [`resume`](Self::resume), preserving the renderer. Called when playback
    /// has been silent for a while, so that an idle player does not keep the audio hardware
    /// busy. An output that cannot do this returns an error and simply keeps running.
    fn pause(&mut self) -> Result<(), OutputError> {
        Ok(())
    }

    /// Pull again after a [`pause`](Self::pause).
    fn resume(&mut self) -> Result<(), OutputError> {
        Ok(())
    }

    /// Stop and let go of the device and of the renderer. Before this call the engine has
    /// closed the stream, so a blocked [`Renderer::pull_blocking`] has returned.
    fn close(&mut self);
}

const DEVICE_CHANGED: u32 = 1;
const DEVICE_LOST: u32 = 1 << 1;
const FAILED: u32 = 1 << 2;

struct Notices {
    flags: AtomicU32,
    xruns: AtomicU64,
    error: Mutex<Option<OutputError>>,
    engine: Thread,
}

/// What happened to an output since the engine last looked.
#[derive(Debug, Default)]
pub(crate) struct OutputNotices {
    pub(crate) device_changed: bool,
    pub(crate) device_lost: bool,
    pub(crate) failed: Option<OutputError>,
    pub(crate) xruns: u64,
}

/// The way an [`Output`] tells the engine what happens to it.
///
/// All methods except [`error`](Self::error) are realtime-safe and may be called from an audio
/// callback: they set a flag and wake the engine thread.
#[derive(Clone)]
pub struct OutputEvents {
    notices: Arc<Notices>,
}

impl OutputEvents {
    pub(crate) fn new(engine: Thread) -> Self {
        Self {
            notices: Arc::new(Notices {
                flags: AtomicU32::new(0),
                xruns: AtomicU64::new(0),
                error: Mutex::new(None),
                engine,
            }),
        }
    }

    fn raise(&self, flag: u32) {
        self.notices.flags.fetch_or(flag, Ordering::AcqRel);
        self.notices.engine.unpark();
    }

    /// The system's default device changed, or the device changed its configuration: the
    /// engine reopens the output and continues where it was.
    pub fn device_changed(&self) {
        self.raise(DEVICE_CHANGED);
    }

    /// The device is gone and there is none to replace it.
    pub fn device_lost(&self) {
        self.raise(DEVICE_LOST);
    }

    /// The stream stopped working for a reason the output cannot name: the engine tries to
    /// reopen it.
    pub fn stream_failed(&self) {
        self.raise(FAILED);
    }

    /// The device reported that it ran out of audio.
    pub fn xrun(&self) {
        self.notices.xruns.fetch_add(1, Ordering::Relaxed);
        self.notices.engine.unpark();
    }

    /// The output failed with an error worth showing. Not realtime-safe.
    pub fn error(&self, error: OutputError) {
        *self.notices.error.lock().unwrap_or_else(PoisonError::into_inner) = Some(error);
        self.raise(FAILED);
    }

    /// A native listener can report a change while the backend is building a stream.
    fn route_invalidated(&self) -> bool {
        self.notices.flags.load(Ordering::Acquire) & (DEVICE_CHANGED | DEVICE_LOST) != 0
    }

    /// Take what was reported since the last call.
    pub(crate) fn take(&self) -> OutputNotices {
        let flags = self.notices.flags.swap(0, Ordering::AcqRel);
        let failed = (flags & FAILED != 0).then(|| {
            let stored = self.notices.error.lock().unwrap_or_else(PoisonError::into_inner).take();
            stored.unwrap_or_else(|| OutputError::Backend("the output stream failed".into()))
        });
        OutputNotices {
            device_changed: flags & DEVICE_CHANGED != 0,
            device_lost: flags & DEVICE_LOST != 0,
            failed,
            xruns: self.notices.xruns.swap(0, Ordering::Relaxed),
        }
    }
}

impl std::fmt::Debug for OutputEvents {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OutputEvents").finish_non_exhaustive()
    }
}
