//! What the player tells the interface: a snapshot of its state, published on every
//! change.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use honeyamp_library::{AlbumKey, CoverKey, Rgb, TrackKey};

use crate::catalog::Catalog;
use crate::gain::GainMode;
use crate::queue::{EntryId, Queue, Shuffle};

/// Whether audio is playing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Playback {
    /// Nothing is loaded.
    #[default]
    Stopped,
    /// A track is playing.
    Playing,
    /// A track is loaded and silent.
    Paused,
}

/// The player's state as the interface shows it. Published whole on every change, except
/// the position, which [`Update::Position`](super::Update::Position) carries while
/// playing.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlayerState {
    /// Playing, paused or stopped.
    pub playback: Playback,
    /// The current track, also while paused, and after a stop until the queue changes.
    pub now_playing: Option<NowPlaying>,
    /// The position in the current track when the state was published.
    pub position: Duration,
    /// The volume in percent, 0 to 100.
    pub volume: u8,
    /// Whether the sound is muted. The volume is kept for unmuting.
    pub muted: bool,
    /// The shuffle mode.
    pub shuffle: Shuffle,
    /// The queue, grouped by album, for the queue panel.
    pub queue: Arc<QueueView>,
    /// The entries still to play, in the order they will play: the same as the queue's
    /// list order unless shuffle is on.
    pub up_next: Arc<Vec<EntryId>>,
    /// The loudness normalisation of the current track.
    pub gain: Option<GainInfo>,
    /// The name of the current browse view.
    pub view: String,
}

/// The current track with what the interface shows about it.
#[derive(Clone, Debug, PartialEq)]
pub struct NowPlaying {
    /// The queue entry.
    pub entry: EntryId,
    /// The track's stable key.
    pub track: TrackKey,
    /// The album's stable key.
    pub album: AlbumKey,
    /// The track title.
    pub title: String,
    /// The track artist.
    pub artist: String,
    /// The album title; empty for non-album tracks.
    pub album_title: String,
    /// The album artist.
    pub album_artist: String,
    /// The album's year.
    pub year: Option<u16>,
    /// The disc number.
    pub disc: u16,
    /// The track number.
    pub number: Option<u16>,
    /// The genres of the track.
    pub genres: Vec<String>,
    /// The format line: `FLAC 44.1 kHz 16 bit 912 kbps`.
    pub format: String,
    /// The track's length.
    pub duration: Option<Duration>,
    /// The dominant colour of the album's cover, once the library has computed it.
    pub cover_colour: Option<Rgb>,
    /// The audio file.
    pub path: PathBuf,
}

/// The loudness normalisation applied to the current track.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GainInfo {
    /// Album gain, track gain or none, as chosen by the setting and the queue.
    pub mode: GainMode,
    /// The gain applied, in dB.
    pub db: f64,
    /// The file has no loudness tags and plays as it is: worth a small warning.
    pub missing_tags: bool,
}

/// The queue for the queue panel: runs of tracks of one album as one block.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct QueueView {
    /// The blocks in list order.
    pub albums: Vec<QueueAlbum>,
    /// The current entry.
    pub current: Option<EntryId>,
    /// The number of tracks.
    pub track_count: usize,
    /// The total length of the tracks.
    pub duration: Duration,
}

/// Tracks of one album that follow each other in the queue.
#[derive(Clone, Debug, PartialEq)]
pub struct QueueAlbum {
    /// The entry of the block's first track: stable while the block exists, so it can
    /// identify the block in the interface.
    pub id: EntryId,
    /// The album, when its tracks are in the library.
    pub album: Option<AlbumKey>,
    /// The album title.
    pub title: String,
    /// The album artist.
    pub artist: String,
    /// The year.
    pub year: Option<u16>,
    /// The dominant colour of the cover.
    pub cover_colour: Option<Rgb>,
    /// The album's cover, for a thumbnail.
    pub cover: Option<CoverKey>,
    /// The tracks in list order.
    pub tracks: Vec<QueueTrack>,
}

/// A track of a [`QueueAlbum`].
#[derive(Clone, Debug, PartialEq)]
pub struct QueueTrack {
    /// The entry: what [`Request::JumpTo`](super::Request::JumpTo) and
    /// [`Request::Remove`](super::Request::Remove) take.
    pub entry: EntryId,
    /// The track's stable key in its text form.
    pub key: String,
    /// The title, or the file name for a track no longer in the library.
    pub title: String,
    /// The track artist.
    pub artist: String,
    /// The disc number.
    pub disc: u16,
    /// The track number.
    pub number: Option<u16>,
    /// The length.
    pub duration: Duration,
    /// Whether this is the current track.
    pub current: bool,
}

impl QueueView {
    /// Builds the view of `queue` with the display data from `catalog`; `current` is the
    /// index of the track shown as playing.
    pub(crate) fn new(queue: &Queue, catalog: &Catalog, current: Option<usize>) -> QueueView {
        let library = catalog.library();
        let mut view = QueueView {
            current: current.and_then(|index| queue.entry_id(index)),
            track_count: queue.len(),
            ..QueueView::default()
        };
        let mut previous_group = None;
        for (index, track) in queue.tracks().enumerate() {
            let Some(entry) = queue.entry_id(index) else { continue };
            let found = catalog.track_by_text(&track.key);
            let album = found.and_then(|(_, t)| library.album(t.album));
            let queue_track = QueueTrack {
                entry,
                key: track.key.clone(),
                title: found.map_or_else(
                    || track.path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default(),
                    |(_, t)| t.title.clone(),
                ),
                artist: found.map(|(_, t)| t.artist.clone()).unwrap_or_default(),
                disc: found.map_or(1, |(_, t)| t.disc),
                number: found.and_then(|(_, t)| t.number),
                duration: Duration::from_millis(found.map_or(0, |(_, t)| u64::from(t.duration_ms))),
                current: current == Some(index),
            };
            view.duration += queue_track.duration;
            let group = (track.album_key.as_str(), queue.group(index).map(|g| g.id));
            match view.albums.last_mut() {
                Some(block) if previous_group == Some(group) => block.tracks.push(queue_track),
                _ => view.albums.push(QueueAlbum {
                    id: entry,
                    album: album.map(|album| album.key),
                    title: album.map(|album| album.title.clone()).unwrap_or_default(),
                    artist: album.map(|album| album.artist.clone()).unwrap_or_default(),
                    year: album.and_then(|album| album.year),
                    cover_colour: album.and_then(|album| album.cover.as_ref()).and_then(|cover| cover.colour),
                    cover: album.and_then(|album| album.cover.as_ref()).map(|cover| cover.key),
                    tracks: vec![queue_track],
                }),
            }
            previous_group = Some(group);
        }
        view
    }
}
