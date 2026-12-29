//! What the system's media controls see of the player, and what they ask of it, in
//! plain data: the media keys, the Now Playing widget of macOS, MPRIS on Linux, the media
//! overlay of Windows.
//!
//! The platform code turns a [`Snapshot`] into its own form and reports the controls
//! the user touches as [`RemoteCommand`]s; [`super::media`] keeps the snapshot and
//! hands the commands to the dispatcher.

use std::path::PathBuf;
use std::time::Duration;

/// Whether music plays.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Status {
    /// Nothing is loaded.
    #[default]
    Stopped,
    /// A track plays.
    Playing,
    /// A track is loaded and silent.
    Paused,
}

/// The current track.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Track {
    pub sequential: bool,
    pub buffered: bool,
    /// Names this play of the track: its queue entry. Changes when the next track
    /// starts, also when it is the same file again.
    pub id: u64,
    /// The title.
    pub title: String,
    /// The track artist.
    pub artist: String,
    /// The album title; empty for a track without an album.
    pub album: String,
    /// The album artist.
    pub album_artist: String,
    /// The track number.
    pub number: Option<u16>,
    /// The length, if known.
    pub duration: Option<Duration>,
}

/// What the media controls show.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Snapshot {
    /// Playing, paused or stopped.
    pub status: Status,
    /// The current track, also while paused.
    pub track: Option<Track>,
    /// The position in the track when the snapshot was taken. While playing, the
    /// controls move it on by themselves.
    pub position: Duration,
    /// Media seconds per wall second. An external device owns its playback clock.
    pub local_tempo: Option<f64>,
    /// An image file of the cover, once it is at hand.
    pub artwork: Option<PathBuf>,
}

impl Snapshot {
    pub fn tempo(&self) -> f64 {
        self.local_tempo.unwrap_or(1.0)
    }
}

/// What a media control asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RemoteCommand {
    /// Start or resume playback.
    Play,
    /// Pause.
    Pause,
    /// Pause if playing, play otherwise.
    #[cfg_attr(windows, allow(dead_code, reason = "the media overlay of Windows asks for play or pause"))]
    PlayPause,
    /// Stop.
    Stop,
    /// The next track.
    Next,
    /// The previous track.
    Previous,
    /// Move the position by this many milliseconds (negative: back).
    #[cfg_attr(any(target_os = "macos", windows), allow(dead_code, reason = "only MPRIS clients ask for this"))]
    SeekBy(i64),
    /// Move to this position in the current track.
    SeekTo(Duration),
    /// Bring the main window to the front.
    #[cfg_attr(any(target_os = "macos", windows), allow(dead_code, reason = "only MPRIS clients ask for this"))]
    Raise,
    /// Quit the player.
    #[cfg_attr(any(target_os = "macos", windows), allow(dead_code, reason = "only MPRIS clients ask for this"))]
    Quit,
}
