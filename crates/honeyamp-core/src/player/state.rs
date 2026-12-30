//! What the player tells the interface: a snapshot of its state, published on every
//! change.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use honeyamp_library::{AlbumKey, CoverKey, Rgb, TrackKey};

use crate::catalog::Catalog;
use crate::command::{FilterOrder, FrameRates, Instrumental, LyricsSync, LyricsVisual, PowerSetting};
use crate::config::OutputDelaySetting;
use crate::gain::GainMode;
use crate::queue::{EntryId, Queue, Repeat, Shuffle};
use crate::store::BrowseState;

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
    /// The external session holding the queue paused, if any.
    pub external_session: Option<u64>,
    /// The provider that owns the current queue. None means Local.
    pub playing_library: Option<String>,
    /// Local setup and plugin consent, if the profile could be read.
    pub setup: Option<crate::store::SetupStatus>,
    /// Playing, paused or stopped.
    pub playback: Playback,
    /// Rate and pitch for the audio rendered here. Positions use the track's original time.
    pub speed: honeyamp_audio::PlaybackSpeed,
    /// Active output, including the local ID when the system supplies one.
    pub device: Option<honeyamp_audio::output::OutputInfo>,
    /// The current track, also while paused, and after a stop until the queue changes.
    pub now_playing: Option<NowPlaying>,
    /// Whether the current track is waiting for local lyrics or LRCLIB.
    pub lyrics_fetching: bool,
    /// Whether the current track is set to local lyrics, even if they are missing.
    pub lyrics_local_only: bool,
    /// The position in the current track when the state was published.
    pub position: Duration,
    /// The volume in percent, 0 to 100.
    pub volume: u8,
    /// Whether the sound is muted. The volume is kept for unmuting.
    pub muted: bool,
    /// Whether the volume turned down to 0 paused the track (`playback.pause_at_zero_volume`),
    /// until playing goes on or the volume rises again.
    pub paused_at_zero_volume: bool,
    /// The shuffle mode.
    pub shuffle: Shuffle,
    /// Number of entries left in play order, excluding the current track.
    pub upcoming_count: usize,
    /// The repeat mode.
    pub repeat: Repeat,
    /// The queue, grouped by album, for the queue panel.
    pub queue: Arc<QueueView>,
    /// Upcoming entries in play order, limited to one cycle when repeat is on.
    pub up_next: Arc<Vec<EntryId>>,
    /// Next can finish the current track or choose a new album even
    /// when no other track is queued.
    pub can_advance: bool,
    /// The loudness normalisation of the current track.
    pub gain: Option<GainInfo>,
    /// The output device and how far the sound is behind what the player renders.
    pub output: OutputDelayInfo,
    /// The name of the current browse view.
    pub view: String,
    /// The interface settings the player keeps, so that they survive restarts.
    pub ui: UiSettings,
    /// Where the listener was in the browse views as last saved
    /// ([`Request::SaveBrowseState`](super::Request::SaveBrowseState)), read from the user
    /// data at start: what a window that opens restores. `None` when nothing was saved.
    pub browse: Option<Arc<BrowseState>>,
    /// How often and how lately each command was run from a command palette, as last
    /// saved ([`Request::SaveCommandUsage`](super::Request::SaveCommandUsage)), read from
    /// the user data at start.
    pub command_usage: Arc<crate::command::CommandUsage>,
    /// How many music folders the library has, as the config file lists them now: also
    /// after `library-add` and `library-remove` changed it.
    pub library_folders: usize,
    /// Configured music folders with the home directory expanded, in preference order.
    pub library_roots: Vec<PathBuf>,
    /// The local setting and latest status of listening history exchange.
    pub history_sync: super::HistorySync,
}

/// Settings of the interface that the player keeps in the user data, changed by the
/// commands `toggle-format-info`, `toggle-waveform`, `toggle-spectrum`, `zoom`,
/// `lyrics-visual`, `lyrics-sync`, `instrumental`, `filter-order`, `power`, `fps`, `network`, `musicbrainz-warnings` and
/// `artist-pictures`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UiSettings {
    /// The visualization behind the full-screen lyrics.
    pub lyrics_visual: LyricsVisual,
    /// Word or line highlighting in both lyrics views.
    pub lyrics_sync: LyricsSync,
    /// Animation for instrumental tracks in both lyrics views.
    pub instrumental: Instrumental,
    /// The order of the units the live filter keeps ([`ViewFilter::order`]). Until
    /// `filter-order` changes it, the config's `appearance.filter_order`.
    ///
    /// [`ViewFilter::order`]: super::ViewFilter::order
    pub filter_order: FilterOrder,
    /// Whether the player bar shows the format of the playing track.
    pub format_info: bool,
    /// Whether the seek bar shows the waveform. Until it is toggled, the config's
    /// `appearance.waveform`.
    pub waveform: bool,
    /// Whether the spectrum visualiser is shown. Until it is toggled, the config's
    /// `appearance.spectrum`.
    pub spectrum: bool,
    /// The zoom level of the library grid in percent, from [`UiSettings::MIN_ZOOM`] to
    /// [`UiSettings::MAX_ZOOM`] in steps of [`UiSettings::ZOOM_STEP`].
    pub zoom: u16,
    /// Preferred interface language.
    pub language: honeyamp_i18n::Language,
    /// Interface size in percent.
    pub ui_scale: u16,
    /// Spectrum bars in full-screen lyrics.
    pub lyrics_bars: bool,
    /// The number of bars to show when enabled.
    pub lyrics_bar_count: u8,
    /// How often what moves with the music draws. Until `power` changes it, the
    /// config's `appearance.power`.
    pub power: PowerSetting,
    /// Whether honeyamp may use the network: lyrics from LRCLIB, artist pictures. Until
    /// `network` changes it, the config's `network.enabled`.
    pub network: bool,
    /// Whether the tag notes about missing MusicBrainz IDs are shown. Until
    /// `musicbrainz-warnings` changes it, the config's `library.musicbrainz_warnings`.
    pub musicbrainz_warnings: bool,
    /// Whether artist pictures are used: on the Artists view's tiles and in the search
    /// popup's artist results. Off, covers show instead and no picture is looked up. Until
    /// `artist-pictures` changes it, the config's `appearance.artist_pictures`.
    pub artist_pictures: bool,
    /// The frame rates the `fps` command set; honeyamp's own until then.
    pub fps: FrameRates,
}

impl UiSettings {
    /// The smallest zoom level.
    pub const MIN_ZOOM: u16 = 50;
    /// The largest zoom level.
    pub const MAX_ZOOM: u16 = 200;
    /// What `zoom in` and `zoom out` change the level by.
    pub const ZOOM_STEP: u16 = 10;
    /// The level of `zoom reset`.
    pub const DEFAULT_ZOOM: u16 = 100;
}

impl Default for UiSettings {
    /// No format info, waveform and spectrum shown, 100 %, a glow behind the full-screen
    /// lyrics, the filter by relevance, the network used, every tag note shown, artist
    /// pictures shown.
    fn default() -> UiSettings {
        UiSettings {
            format_info: false,
            waveform: true,
            spectrum: true,
            zoom: UiSettings::DEFAULT_ZOOM,
            language: Default::default(),
            ui_scale: 100,
            lyrics_bars: false,
            lyrics_bar_count: 36,
            lyrics_visual: LyricsVisual::default(),
            lyrics_sync: LyricsSync::default(),
            instrumental: Instrumental::default(),
            filter_order: FilterOrder::default(),
            power: PowerSetting::default(),
            network: true,
            musicbrainz_warnings: false,
            artist_pictures: true,
            fps: FrameRates::default(),
        }
    }
}

/// The current track with what the interface shows about it.
#[derive(Clone, Debug, PartialEq)]
pub struct NowPlaying {
    /// Provider metadata for a remote track, without credentials or a stream URL.
    pub remote: Option<std::sync::Arc<crate::net::playback::Remote>>,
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

impl NowPlaying {
    /// Whether this entry supports random access, independent of its reported duration.
    pub fn seekable(&self) -> bool {
        self.remote.as_ref().is_none_or(|item| !item.sequential)
    }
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

/// The output device and the delay between rendering and hearing that the player allows
/// for (`playback.output_delay` in the config).
///
/// Every position the player publishes ([`PlayerState::position`],
/// [`Update::Position`](super::Update::Position), [`Player::position`](super::Player::position))
/// and the spectrum tap ([`Player::spectrum_tap`](super::Player::spectrum_tap)) already
/// follow [`delay`](Self::delay): lyrics, the waveform's playhead, the playing track and the
/// spectrum shown from them match what is heard without shifting anything. The other fields
/// say where the delay comes from, for showing it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OutputDelayInfo {
    /// The name of the output device, once one was opened.
    pub device: Option<String>,
    /// The latency the system reports for the device, to the millisecond; `None` until it
    /// reported (it does once sound plays) and for outputs that never report.
    pub reported: Option<Duration>,
    /// The correction kept for the device, in milliseconds: added to the report with
    /// `output_delay = "auto"`, ignored with a fixed delay.
    pub correction_ms: i32,
    /// The config's setting.
    pub setting: OutputDelaySetting,
    /// The delay in use: the fixed delay, or the report plus the correction, never below
    /// zero.
    pub delay: Duration,
}

/// The queue for the queue panel: runs of tracks of one album as one block.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct QueueView {
    /// Source allowed to extend the last block of this queue.
    pub tail_collection: Option<Arc<crate::net::playback::QueueCollection>>,
    /// The blocks in list order.
    pub albums: Vec<QueueAlbum>,
    /// The current entry.
    pub current: Option<EntryId>,
    /// The number of tracks.
    pub track_count: usize,
    /// The total length of the tracks.
    pub duration: Duration,
}

/// Consecutive tracks from one album or one insertion of a playlist.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueueAlbum {
    /// True for a named playlist block, which may span many albums.
    pub playlist: bool,
    /// Blocks split by Play Next retain the same playlist insertion.
    pub insertion: Option<u64>,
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
    pub tracks: Vec<Arc<QueueTrack>>,
    /// Whether the block is the whole album: all its tracks, in album order. Such a block
    /// can be shown collapsed to one line.
    pub whole: bool,
}

/// A track of a [`QueueAlbum`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueueTrack {
    /// Saved playlist and entry IDs, independent of the queue insertion.
    pub origin: Option<(i64, i64)>,
    /// Source album for artwork and navigation within a playlist.
    pub album: Option<AlbumKey>,
    /// Original album title for a row in a playlist.
    pub album_title: Option<String>,
    /// Provider metadata for a remote track, without credentials or a stream URL.
    pub remote: Option<std::sync::Arc<crate::net::playback::Remote>>,
    /// The entry: what [`Request::JumpTo`](super::Request::JumpTo) and
    /// [`Request::Remove`](super::Request::Remove) take.
    pub entry: EntryId,
    /// The track's stable key in its text form.
    pub key: String,
    /// The indexed source file this entry plays from.
    pub file: Option<PathBuf>,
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
    /// Apply the regular grouping rules to a device queue without changing the saved queue.
    pub fn for_device(
        tracks: Vec<Arc<crate::net::playback::Remote>>,
        current: usize,
        playlist: Option<String>,
    ) -> Self {
        use crate::queue::Selection;
        if current >= tracks.len() {
            return Self::default();
        }
        let tracks = tracks.into_iter().map(|t| t.queued());
        let selection = match playlist {
            Some(name) => vec![Selection::Playlist(name, tracks.map(|track| (None, track)).collect())],
            None => tracks.map(Selection::Track).collect(),
        };
        let mut queue = Queue::for_device();
        queue.apply_selection(selection, None);
        Self::new(&queue, &Catalog::new(Arc::default()), Some(current))
    }

    /// Find a saved row in the playing insertion, including across a Play Next
    /// split. Another queued copy can have exactly the same saved row IDs.
    pub fn current_playlist_entry(&self, origin: crate::queue::PlaylistOrigin) -> Option<EntryId> {
        let current = self.albums.iter().find(|block| block.tracks.iter().any(|row| row.current))?;
        let insertion = current.insertion?;
        self.albums
            .iter()
            .filter(|block| block.insertion == Some(insertion))
            .flat_map(|block| &block.tracks)
            .find(|row| row.origin == Some(origin))
            .map(|row| row.entry)
    }

    /// Entry IDs survive cursor moves and shuffle. The player discards this
    /// snapshot on a catalog change or when restoring a fresh set of IDs.
    pub(crate) fn updated(&self, queue: &Queue, catalog: &Catalog, current: Option<usize>) -> Self {
        if self.track_count != queue.len() {
            return Self::new(queue, catalog, current);
        }
        let mut view = self.clone();
        view.current = current.and_then(|index| queue.entry_id(index));
        let rows = view.albums.iter_mut().flat_map(|block| block.tracks.iter_mut().enumerate());
        for (index, (position, row)) in rows.enumerate() {
            if queue.entry_id(index) != Some(row.entry)
                || (index > 0 && queue.same_block(index - 1, index) != (position > 0))
            {
                return Self::new(queue, catalog, current);
            }
            // Stream refreshes replace links, likes and artwork on this occurrence.
            if let Some(item) = queue.track(index).and_then(|track| track.remote.as_ref())
                && let Some(old) = &row.remote
                && !Arc::ptr_eq(old, item)
            {
                if old.title != item.title
                    || old.artist != item.artist
                    || old.album_artist != item.album_artist
                    || old.album != item.album
                    || old.year != item.year
                    || old.number != item.number
                    || old.disc != item.disc
                    || old.duration_ms != item.duration_ms
                    || old.queue_context != item.queue_context
                    || old.collection != item.collection
                {
                    return Self::new(queue, catalog, current);
                }
                Arc::make_mut(row).remote = Some(item.clone());
            }
            if row.current != (current == Some(index)) {
                Arc::make_mut(row).current = current == Some(index);
            }
        }
        view
    }

    /// Builds the view of `queue` with the display data from `catalog`; `current` is the
    /// index of the track shown as playing.
    pub(crate) fn new(queue: &Queue, catalog: &Catalog, current: Option<usize>) -> QueueView {
        let library = catalog.library();
        let mut view = QueueView {
            tail_collection: queue.tail_collection().cloned(),
            current: current.and_then(|index| queue.entry_id(index)),
            track_count: queue.len(),
            ..QueueView::default()
        };
        for (index, track) in queue.tracks().enumerate() {
            let Some(entry) = queue.entry_id(index) else { continue };
            let found = catalog.queued(track);
            let album = found.and_then(|(_, t)| library.album(t.album));
            let playlist = queue.playlist(index);
            let album_title = || {
                album
                    .map(|album| album.title.clone())
                    .or_else(|| track.remote.as_ref().map(|r| r.album.clone()))
                    .unwrap_or_default()
            };
            let mut queue_track = QueueTrack {
                origin: playlist.and_then(|p| p.origin),
                album: album.map(|a| a.key),
                album_title: playlist.map(|_| album_title()),
                remote: track.remote.clone(),
                entry,
                key: track.key.clone(),
                file: found.and_then(|(id, _)| library.track_path(id)),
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
            if let Some(remote) = &track.remote {
                queue_track.disc = remote.disc.unwrap_or(1);
                queue_track.number = remote.number;
                queue_track.title = remote.title.clone();
                queue_track.artist = remote.artist.clone();
                queue_track.duration = Duration::from_millis(remote.duration_ms);
            }
            view.duration += queue_track.duration;
            let queue_track = Arc::new(queue_track);
            match (view.albums.last_mut(), playlist) {
                (Some(block), _) if queue.same_block(index - 1, index) => {
                    if !block.playlist && block.year.is_none() {
                        block.year = track.remote.as_ref().and_then(|r| r.year);
                    }
                    block.tracks.push(queue_track);
                }
                (_, Some(playlist)) => view.albums.push(QueueAlbum {
                    playlist: true,
                    insertion: Some(playlist.id),
                    id: entry,
                    album: None,
                    title: playlist.name.to_string(),
                    artist: track
                        .remote
                        .as_ref()
                        .and_then(|r| r.queue_context.as_ref()?.subtitle.clone())
                        .unwrap_or_default(),
                    year: None,
                    cover_colour: album.and_then(|album| album.cover.as_ref()).and_then(|cover| cover.colour),
                    cover: album.and_then(|album| album.cover.as_ref()).map(|cover| cover.key),
                    tracks: vec![queue_track],
                    whole: false,
                }),
                _ => view.albums.push(QueueAlbum {
                    playlist: false,
                    insertion: None,
                    id: entry,
                    album: album.map(|album| album.key),
                    title: album_title(),
                    artist: album.map(|album| album.artist.clone()).unwrap_or_default(),
                    year: album.and_then(|album| album.year).or_else(|| track.remote.as_ref()?.year),
                    cover_colour: album.and_then(|album| album.cover.as_ref()).and_then(|cover| cover.colour),
                    cover: album.and_then(|album| album.cover.as_ref()).map(|cover| cover.key),
                    tracks: vec![queue_track],
                    whole: false,
                }),
            }
        }
        for block in &mut view.albums {
            if !block.playlist
                && let Some(first) = block.tracks.first().and_then(|row| row.remote.as_ref())
            {
                block.artist = block
                    .tracks
                    .iter()
                    .find_map(|row| row.remote.as_ref()?.album_artist.as_ref())
                    .unwrap_or(&first.artist)
                    .clone();
            }
            block.whole = block.album.and_then(|key| catalog.album(key)).is_some_and(|id| {
                let tracks = library.album_tracks(id);
                tracks.len() == block.tracks.len()
                    && tracks.iter().zip(&block.tracks).all(|(track, queued)| track.key.to_string() == queued.key)
            });
        }
        view
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::queue::Placement;
    use crate::testlib::{AlbumSpec, library};

    #[test]
    fn playlist_copies_keep_order_metadata_and_boundaries_across_restore() {
        use crate::queue::Selection;
        let catalog = library(&[
            AlbumSpec::new("One", "A", 2000).tracks(&["1"]),
            AlbumSpec::new("Two", "B", 2001).tracks(&["2"]),
        ]);
        let ids = catalog.albums();
        let first = catalog.queue_tracks(ids[0]);
        let second = catalog.queue_tracks(ids[1]);
        let mix = || {
            Selection::Playlist(
                "Mix".into(),
                vec![
                    (Some((7, 9)), first[0].clone()),
                    (Some((7, 3)), second[0].clone()),
                    (Some((7, 8)), first[0].clone()),
                ],
            )
        };
        let mut queue = Queue::new();
        queue.apply_selection(vec![mix()], None);
        queue.insert_album(first.clone(), Placement::End).unwrap();
        queue.apply_selection(vec![mix()], Some(Placement::Next));
        let mut queue = Queue::from_snapshot(queue.snapshot(), fastrand::Rng::new()).unwrap();
        queue.apply_selection(vec![mix()], Some(Placement::End));
        queue.apply_selection(vec![mix()], Some(Placement::End));
        let view = QueueView::new(&queue, &catalog, Some(1));
        let lengths: Vec<_> = view.albums.iter().map(|b| b.tracks.len()).collect();
        assert_eq!(lengths, [1, 3, 2, 1, 3, 3]);
        assert!(view.albums[3].whole && !view.albums[3].playlist);
        let block = &view.albums[1];
        assert!(block.playlist && !block.whole && block.album.is_none());
        assert_eq!(block.title, "Mix");
        assert!(block.tracks[0].current);
        assert_eq!(block.tracks[1].album_title.as_deref(), Some("Two"));
        assert_eq!(block.tracks[0].key, block.tracks[2].key);
        assert_ne!(block.tracks[0].entry, block.tracks[2].entry);
        assert_eq!(block.tracks[0].origin, Some((7, 9)));
        assert_eq!(block.tracks[2].origin, Some((7, 8)));
        assert_eq!(view.albums[0].tracks[0].origin, block.tracks[0].origin);
        assert_eq!(view.albums[3].tracks[0].origin, None);
        assert_eq!(view.current_playlist_entry((7, 8)), queue.entry_id(3));
        let before_split = QueueView::new(&queue, &catalog, Some(0));
        assert_eq!(before_split.current_playlist_entry((7, 8)), queue.entry_id(5));
        let after_split = QueueView::new(&queue, &catalog, Some(5));
        assert_eq!(after_split.current_playlist_entry((7, 9)), queue.entry_id(0));
        assert_eq!(queue.gain_mode(1, crate::gain::GainSetting::Auto), Some(GainMode::Track));
        assert_eq!(queue.gain_mode(6, crate::gain::GainSetting::Auto), Some(GainMode::Album));
        queue.remove(5..6).unwrap();
        let missing = QueueView::new(&queue, &catalog, Some(0));
        assert_eq!(missing.current_playlist_entry((7, 8)), None);
    }

    #[test]
    fn collection_navigation_crosses_both_sides_of_the_selected_row() {
        use crate::queue::{Advance, Back, QueueEndPolicy, Selection};
        let catalog = library(&[
            AlbumSpec::new("One", "A", 2000).tracks(&["1", "2"]),
            AlbumSpec::new("Two", "B", 2001).tracks(&["3", "4"]),
        ]);
        let rows = catalog.albums().iter().flat_map(|id| catalog.queue_tracks(*id)).map(|t| (None, t)).collect();
        let mut queue = Queue::new();
        queue.apply_selection(vec![Selection::Playlist("Liked tracks".into(), rows)], None);
        assert!(queue.move_cursor_to(2));
        let view = QueueView::new(&queue, &catalog, Some(2));
        assert_eq!(view.albums.len(), 1);
        assert_eq!(view.albums[0].title, "Liked tracks");
        assert!(view.albums[0].tracks[2].current);
        assert_eq!(queue.previous(Duration::ZERO, Duration::ZERO), Back::Play(1));
        assert_eq!(queue.next(QueueEndPolicy::Stop), Advance::Play(2));
        assert_eq!(queue.next(QueueEndPolicy::Stop), Advance::Play(3));
    }

    #[test]
    fn switching_repeated_tracks_only_copies_the_two_playing_markers() {
        use crate::queue::Selection;
        let catalog = library(&[AlbumSpec::new("One", "A", 2000).tracks(&["1"])]);
        let song = catalog.queue_tracks(catalog.albums()[0]).remove(0);
        let mut queue = Queue::new();
        queue.apply_selection(vec![Selection::Playlist("Mix".into(), vec![(None, song); 2273])], None);
        let before = QueueView::new(&queue, &catalog, Some(0));
        let after = before.updated(&queue, &catalog, Some(1));
        assert_eq!(after, QueueView::new(&queue, &catalog, Some(1)));
        let reused = before.albums[0]
            .tracks
            .iter()
            .zip(&after.albums[0].tracks)
            .filter(|(old, new)| Arc::ptr_eq(old, new))
            .count();
        assert_eq!(reused, 2271);
    }

    #[test]
    fn stream_refresh_keeps_the_selected_edition_in_one_block() {
        use crate::net::playback::Remote;
        use crate::queue::Selection;
        use serde_json::json;

        let metadata = |album, year, disc, number| {
            serde_json::from_value(json!({
                "title":"Song", "artist":"Sky", "album":"Night", "album_id":album,
                "year":year, "disc":disc, "number":number, "duration_ms":42000, "extension":"flac",
                "artwork":format!("https://example.org/{album}")
            }))
            .unwrap()
        };
        let original = metadata("original", 1991, 1, 3);
        let remote = |id: &str, data| Remote::from_metadata("example.music".into(), [1; 32], id.into(), data);
        let mut first = remote("a", metadata("deluxe", 2021, 1, 1));
        first.year = None;
        let mut next = remote("b", metadata("deluxe", 2021, 2, 12));
        let other = remote("c", original.clone());
        let mut queue = Queue::new();
        let selection = [first, next.clone(), other].map(|r| Selection::Track(Arc::new(r).queued()));
        queue.apply_selection(selection.into(), None);
        let catalog = library(&[]);
        let view = QueueView::new(&queue, &catalog, Some(0));
        next.refresh(original);
        assert_eq!(next.artwork, view.albums[0].tracks[0].remote.as_ref().unwrap().artwork);
        assert_eq!(view.albums[0].artist, "Sky");
        next.album_artist = Some("Sky & Friends".into());
        queue.refresh_remote(1, Arc::new(next));
        let updated = view.updated(&queue, &catalog, Some(1));
        assert_eq!(updated, QueueView::new(&queue, &catalog, Some(1)));
        assert_eq!(updated.albums.len(), 2);
        assert_eq!(updated.albums[0].year, Some(2021));
        assert_eq!(updated.albums[0].artist, "Sky & Friends");
        assert_eq!(updated.albums[1].artist, "Sky");
        let row = &updated.albums[0].tracks[1];
        assert!(row.current);
        assert_eq!((row.disc, row.number), (2, Some(12)));
    }

    #[test]
    fn playlist_streams_share_the_local_tracks_block() {
        let catalog = library(&[AlbumSpec::new("One", "A", 2000).tracks(&["1"])]);
        let mut tracks = catalog.queue_tracks(catalog.albums()[0]);
        let remote = crate::net::playback::Remote {
            offline_only: false,
            sequential: false,
            buffered: false,
            provider: "example.music".into(),
            digest: [1; 32],
            session: Some(5),
            id: "stream".into(),
            title: "Song".into(),
            artist: "Sky".into(),
            album: "Night".into(),
            duration_ms: 42000,
            radio_cursor: None,
            explicit: false,
            station_id: None,
            event_context: None,
            year: None,
            disc: None,
            number: None,
            liked: None,
            actions: None,
            artwork: None,
            queue_context: None,
            queue_origin: None,
            collection: None,
            artist_id: None,
            album_id: None,
            album_artist: None,
            genre: None,
            bitrate_kbps: None,
            extension: "flac".into(),
        };
        let remote = Arc::new(remote);
        tracks.push(remote.clone().queued());
        tracks.push(remote.queued());
        let mut queue = Queue::new();
        let rows = tracks.into_iter().map(|track| (None, track)).collect();
        queue.apply_selection(vec![crate::queue::Selection::Playlist("Mixed".into(), rows)], None);
        let view = QueueView::new(&queue, &catalog, Some(1));
        assert_eq!(view.albums.len(), 1);
        let row = &view.albums[0].tracks[1];
        assert!(row.current && row.remote.is_some());
        assert_eq!(row.origin, None);
        assert_eq!(row.artist, "Sky");
        assert_eq!(row.album_title.as_deref(), Some("Night"));

        let patch = honeyamp_plugins::source::ItemState { liked: true, actions: vec!["unlike".into()] };
        assert!(!queue.update_likes(&("example.music".into(), [2; 32]), 5, "stream", &patch));
        assert!(!queue.update_likes(&("example.music".into(), [1; 32]), 6, "stream", &patch));
        assert!(queue.update_likes(&("example.music".into(), [1; 32]), 5, "stream", &patch));
        let updated = view.updated(&queue, &catalog, Some(2));
        assert_eq!(updated, QueueView::new(&queue, &catalog, Some(2)));
        assert!(Arc::ptr_eq(&view.albums[0].tracks[0], &updated.albums[0].tracks[0]));
        assert!(updated.albums[0].tracks[0].remote.is_none());
        for track in &updated.albums[0].tracks[1..] {
            let item = track.remote.as_ref().unwrap();
            assert_eq!(item.liked, Some(true));
            assert_eq!(item.like_action(), Some("unlike"));
        }
        assert_eq!(row.remote.as_ref().unwrap().liked, None);
    }

    #[test]
    fn blocks_say_whether_they_hold_the_whole_album() {
        let catalog = library(&[
            AlbumSpec::new("Whole", "A", 2000).tracks(&["1", "2", "3"]),
            AlbumSpec::new("Part", "B", 2001).tracks(&["1", "2", "3"]),
        ]);
        let ids = catalog.albums().to_vec();
        let mut queue = Queue::new();
        queue.play_album(catalog.queue_tracks(ids[0]), None).expect("queued");
        let part = catalog.queue_tracks(ids[1]);
        queue.insert_track(part[2].clone(), Placement::End);
        queue.insert_track(part[0].clone(), Placement::End);
        let view = QueueView::new(&queue, &catalog, Some(0));
        let whole: Vec<(String, bool)> = view.albums.iter().map(|block| (block.title.clone(), block.whole)).collect();
        assert_eq!(whole, [("Whole".to_string(), true), ("Part".to_string(), false)]);
    }
}
