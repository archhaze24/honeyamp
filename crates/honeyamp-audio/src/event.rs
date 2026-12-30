//! What the engine reports to its owner.

use std::path::PathBuf;
use std::time::Duration;

use crate::decode::TrackInfo;
use crate::engine::{SeekId, TrackId};
use crate::error::{DecodeError, OutputError};
use crate::output::OutputInfo;

/// Something that happened in the engine.
///
/// Events are delivered in order, from the engine's own thread. Events about tracks follow what
/// is being played, not what is being decoded: [`TrackStarted`](Event::TrackStarted) arrives
/// when the first frame of a track reaches the output.
///
/// The output's latency comes on top: a device plays a frame some time after it took it, up to
/// a few hundred milliseconds with Bluetooth. Track events therefore arrive up to that latency
/// before the change is audible. Use them for bookkeeping (play counts, the queue) and take
/// what the user sees from [`Engine::position`](crate::Engine::position), which accounts for
/// the latency: the moment its [`Position::id`](crate::Position::id) changes is the moment the
/// next track is heard.
///
/// Every track that started ends with exactly one of [`TrackFinished`](Event::TrackFinished)
/// and [`TrackSkipped`](Event::TrackSkipped).
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum Event {
    /// Opening a stream hit a service limit. The queue stays on this track.
    StreamLimited {
        /// Entry waiting to start.
        id: TrackId,
        /// Minimum delay supplied by the source.
        delay: Duration,
        /// The first refusal schedules one retry. A second pauses playback.
        retrying: bool,
    },
    /// A track became the one that is playing (or, while paused, the one that will play).
    TrackStarted {
        /// The caller's id of the track.
        id: TrackId,
        /// What the file says about itself.
        info: TrackInfo,
    },
    /// A track played to its end.
    TrackFinished {
        /// The caller's id of the track.
        id: TrackId,
    },
    /// A track was left before its end: by a skip, a jump, a new queue or a stop, by a seek to
    /// its end or past it, or because its file could not be decoded any further.
    TrackSkipped {
        /// The caller's id of the track.
        id: TrackId,
        /// How far into the track playback was.
        position: Duration,
    },
    /// A file could not be opened, or broke off while playing. The engine goes on with the
    /// next track. Reported when the engine finds out, which is before the listener would
    /// have reached the place.
    TrackError {
        /// The caller's id of the track.
        id: TrackId,
        /// The audio file the engine tried to use.
        path: PathBuf,
        /// What went wrong.
        error: DecodeError,
    },
    /// Playback moved to another place in the current track.
    Seeked {
        /// The request ID for a track-specific seek, if any.
        request: Option<SeekId>,
        /// The caller's id of the track.
        id: TrackId,
        /// The new position.
        position: Duration,
    },
    /// A seek could not be done. Playback goes on where it was.
    SeekFailed {
        /// The request ID for a track-specific seek, if any.
        request: Option<SeekId>,
        /// The caller's id of the track.
        id: TrackId,
        /// What went wrong.
        error: DecodeError,
    },
    /// The last track finished and nothing is queued: the engine is stopped.
    QueueEnded,
    /// Playback was paused, by the caller or because the output device changed or went away.
    Paused,
    /// The pause fade advanced the playback position. Read [`Engine::position`](crate::Engine::position)
    /// once more. An immediate pause needs no second update.
    PauseFaded,
    /// Playback continues after a pause.
    Resumed,
    /// Playback was stopped by the caller and the queue was dropped.
    Stopped,
    /// The output was opened.
    OutputOpened {
        /// The device and its format.
        info: OutputInfo,
    },
    /// The system switched to another output device, or the device changed its format. The
    /// engine has moved there and continues from where it was, or stays paused if the
    /// [`DeviceChange`](crate::DeviceChange) policy says so.
    DeviceChanged {
        /// The new device and its format.
        info: OutputInfo,
    },
    /// The output cannot be used: there is no device, or it keeps failing. Playback is paused
    /// and a later resume tries again.
    DeviceLost {
        /// What went wrong.
        error: OutputError,
    },
    /// The output ran out of audio while it was playing: silence was heard.
    Underrun {
        /// Dry spells since the last such event.
        count: u64,
    },
}
