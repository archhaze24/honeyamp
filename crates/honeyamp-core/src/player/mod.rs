//! The player: the library, the queue, playback, statistics, lyrics, search and the
//! session, put together behind one handle.
//!
//! # Using it
//!
//! [`Player::start`] opens everything and returns at once; what the player knows arrives
//! as [`Update`]s through the callback it was given (or the channel of
//! [`Player::with_channel`]). Every call on [`Player`] is a non-blocking send, safe from
//! any thread, including an interface's main thread:
//!
//! - [`Player::command`] runs a [`Command`] of the registry that belongs to the player
//!   (see [`is_player_command`]) and hands any other command back;
//! - [`Player::send`] takes the requests that name albums, tracks and queue entries:
//!   [`Request::Play`], [`Request::PlayTracks`], [`Request::PlayFromLine`], [`Request::Enqueue`], [`Request::Selection`],
//!   [`Request::JumpTo`], [`Request::Remove`]; and [`Request::SaveWindowFrame`] keeps the
//!   frame of the main window for the next start;
//! - [`Player::search`] runs a query on every keystroke and answers with
//!   [`Update::Search`]; an empty query is answered with the recent listening;
//! - [`Player::filter`] filters the current browse view on every keystroke and answers
//!   with [`Update::Filter`];
//! - [`Player::position`] and [`Player::spectrum_tap`] are cheap reads for every frame an
//!   interface draws.
//!
//! # Threads
//!
//! - The **player thread** owns the queue, the user data and the audio engine, and is the
//!   only one that changes them. It wakes on requests and engine events, and while playing
//!   to publish the position at the interface's cadence. A panic on it is reported as
//!   [`PlayerEvent::Error`] and ends the other threads.
//! - The **user data thread** writes plays, lyric offsets, settings and the session, and
//!   keeps trying while another program holds the database.
//! - The **library thread** opens the library from its cache, rescans it (at start, on
//!   request, and when the optional watcher reports changes), loads the lyrics and builds
//!   the search index.
//! - The **search thread** answers queries and filters; a newer query cancels the one
//!   running of the same field (the search popup or the filter).
//! - The **waveform thread** computes the waveform of the playing track, cancelled when
//!   the track changes, and hands the player thread the track's sample peak.
//! - The library thread's **mount watcher** waits for the system to mount or unmount a
//!   drive; the library then prefers the copies in the folders that can be reached.
//! - The **cache build** (`cache-build start`) runs on a thread of its own with one or
//!   two builders at the lowest priority, reporting [`Update::Task`]; quitting stops it.
//! - The audio engine's own threads decode and play; nothing here ever waits for them.
//!
//! # Behaviour
//!
//! - Playing an album replaces the queue; play next and add to the end leave playback as
//!   it is. The engine always holds the queue's tracks to come in play order, so every
//!   change keeps playback gapless.
//! - When the queue runs out, the config's `queue_end` decides: stop, or continue with
//!   the next album of the browse view as it was when the user last chose it (passing
//!   over albums queued already, going round at the end) or with a random album. The
//!   album to continue with is queued when the last track starts, so the change is
//!   gapless too. A queue that goes on like this keeps only its newest played tracks.
//! - A file that cannot be played is skipped once and not tried again in that run of the
//!   queue.
//! - "Previous" restarts the track once more than `previous_restarts_after_seconds` were
//!   played.
//! - Album gain while whole albums play in order, track gain when tracks are shuffled or
//!   the track's album lost a track still to come ([`crate::gain`]); files without gain
//!   tags play as they are and raise [`GainInfo::missing_tags`].
//! - With clipping prevention, a positive gain is bounded by the track's peak: from the
//!   tags, or measured by the waveform where the tags state none (Opus R128 tags never
//!   do), read back from the waveform cache in later runs. The album gain uses the
//!   highest peak of the album's tracks, exact once each was measured. A new measurement
//!   leaves the playing track's gain alone. It can count when the track starts again.
//! - Positions and the spectrum tap allow for the output delay
//!   ([`OutputDelayInfo`]): the latency the device reports plus a correction kept per
//!   device ([`Player::set_output_delay_correction`]), or the config's fixed delay.
//! - A play counts by the config's rule on the time actually heard
//!   ([`crate::history`]); seeking over a part does not count it, restarting a track on
//!   purpose starts a new listen.
//! - The session (queue and position), the volume and mute are saved, and the session is
//!   restored paused at start. Tracks no longer in the library are dropped with a notice;
//!   a session most of whose tracks are missing (a drive not mounted) is kept as it is
//!   until a scan finds them.
//! - After a rescan, queue entries are matched to the new library by their stable keys.
//!   An entry keeps the copy of its track it plays while that file can be reached, and
//!   moves to the preferred copy otherwise (a drive unplugged); new plays take the copy
//!   in the first library folder that can be reached ([`crate::catalog`]).
//! - The interface settings of [`UiSettings`] are kept in the user data.

mod cache_build;
mod core;
mod filter;
mod library;
mod listen;
mod loudness;
mod lyrics;
mod offline_lyrics;
mod peaks;
mod picks;
mod preload;
mod search;
pub use search::{AlbumQuery, AlbumSearch, AlbumSuggestion};
mod state;
mod stream_events;
pub use stream_events::{StreamEvent, StreamPhase};
mod userdata;
mod waveform;

use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use honeyamp_audio::output::{DeviceOutput, NullSink, Output, OutputEvents, OutputInfo, Renderer};
use honeyamp_audio::{EngineConfig, OutputError, SpectrumTap};
use honeyamp_library::{AlbumKey, ArtistKey, CoverKey, Rgb, TrackKey};

use crate::browse::ArrangedView;
use crate::command::{CacheBuildAction, Change, Command, LyricsFetchScope};
use crate::config::Config;
use crate::net::pictures::PictureFinder;
use crate::net::{self, ArtistWish, Gate, Http, NetworkSwitch};
use crate::paths;
use crate::queue::{EntryId, Placement};
use crate::store::{BrowseState, WindowFrame};
use honeyamp_library::covers::CoverOptions;

pub use self::cache_build::CacheEstimate;

/// The selected library folder and current state of listening history exchange.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HistorySync {
    /// Only a confirmed library root may receive new plays.
    pub root: Option<PathBuf>,
    /// Short description for the command palette.
    pub status: String,
    /// The latest error, kept available after the brief notification disappears.
    pub problem: Option<String>,
}
pub use self::filter::{AlbumMatch, FieldMatch, TrackMatch, UnitMatch, ViewFilter};
pub use self::library::ScanSummary;
pub use self::lyrics::{CurrentLyrics, LyricLine, LyricWord, LyricsSource};
pub use self::offline_lyrics::OfflineLyrics;
pub use self::search::{SearchHit, SearchResponse, SearchSection, SectionKind};
pub use self::state::{
    GainInfo, NowPlaying, OutputDelayInfo, Playback, PlayerState, QueueAlbum, QueueTrack, QueueView, UiSettings,
};
pub use self::waveform::{LEVEL_RANGE_DB, Waveform};
pub use honeyamp_search::{Place, Relevance, Tier};

/// What to play or queue.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Target {
    /// An album, from its first track (or a random one when tracks are shuffled).
    Album(AlbumKey),
    /// A track. Played, it plays its album from this track; queued, it is queued alone.
    Track(TrackKey),
    /// A line of a track's synced lyrics, at its original time with the lyrics'
    /// offset applied. Played ([`Request::Play`]), it plays the track's album from the
    /// start of this track, as a track does; [`Request::PlayFromLine`] also seeks to the
    /// line (moved by the user's lyric offset for the track). Queued, the track is queued
    /// alone.
    LyricLine {
        /// The track.
        track: TrackKey,
        /// When the line starts.
        time: Duration,
    },
    /// The albums of an artist, oldest first.
    Artist(ArtistKey),
    /// Every album of a release year, by release date, then album artist and title
    /// ([`Catalog::year_albums`](crate::catalog::Catalog::year_albums)).
    Year(u16),
    /// Every album of a genre, chronologically: by release date, then album artist and
    /// title ([`Catalog::genre_albums`](crate::catalog::Catalog::genre_albums)). The genre
    /// is its folded name, as in [`GroupKey::Genre`](crate::browse::GroupKey::Genre).
    Genre(String),
}

/// Only the current digest may run. Prior digests identify saved queue rows, never live replies.
#[derive(Clone, Debug, PartialEq)]
pub struct StreamGrant {
    /// Currently approved package.
    pub digest: [u8; 32],
    /// Local sign-in generation for stream metadata and radio continuations.
    pub session: u64,
    /// Earlier builds with compatible track identities.
    pub queue_predecessors: Vec<[u8; 32]>,
}

impl StreamGrant {
    /// Allow a single package and sign-in pair.
    pub fn new(digest: [u8; 32], session: u64) -> Self {
        Self { digest, session, queue_predecessors: Vec::new() }
    }

    pub(crate) fn allows(&self, item: &crate::net::playback::Remote) -> bool {
        self.digest == item.digest && Some(self.session) == item.session
    }
}

/// A request to the player. See [`Player::send`].
#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    /// Pause the queue and reserve playback for an external session. Release
    /// with None. The queue stays paused until the listener resumes it.
    ExternalSession(Option<u64>),
    /// Resolve lyrics from display metadata without opening a stream or changing the queue.
    ExternalLyrics {
        /// Owning device session.
        session: u64,
        /// Provider ID and approved package digest.
        source: (String, [u8; 32]),
        /// Clear the target when the device has no current track.
        id: Option<String>,
        /// Display artist.
        artist: String,
        /// Display title.
        title: String,
        /// Release name.
        album: String,
        /// Track length in milliseconds.
        duration_ms: u64,
    },
    /// A command of the registry; the player ignores the ones that are not its own.
    Command(Command),
    /// A single key binding with a count. Only track steps, previous view
    /// and relative zoom use the count. Other commands run once.
    Counted(Command, u16),
    /// Replace the queue with the target and play it.
    Play(Target),
    /// Play the album from the selected file, even when two rows share a track key.
    PlayAlbumFile(TrackKey, PathBuf),
    /// Play a playlist in entry order, including repeated tracks. An empty
    /// playlist, a missing track or disabled playlists leave the queue intact
    /// and report [`PlayerEvent::Error`].
    PlayTracks(Vec<TrackKey>),
    /// Play or enqueue a mixed playlist after validating every item.
    Playlist(String, Vec<crate::store::PlaylistTrack>, Option<Placement>),
    /// Like Playlist, retaining the saved playlist ID and each entry's ID.
    SavedPlaylist(i64, String, Vec<(i64, crate::store::PlaylistTrack)>, Option<Placement>),
    /// Play a saved playlist in its own library, or enqueue it in the current queue.
    LibraryPlaylist(Option<String>, i64, String, Vec<(i64, crate::store::PlaylistTrack)>, Option<Placement>),
    /// Continue the library's last queue. None selects Local.
    ResumeLibrary(Option<String>),
    /// Play or enqueue a source selection without requiring saved playlists.
    /// The zero-based start selects an occurrence when replacing the queue.
    SourceTracks(String, Option<String>, Vec<crate::store::PlaylistTrack>, usize, Option<Placement>),
    /// Play one page of a collection that can grow as playback approaches the end.
    PlayCollection {
        /// Approved source, list and unique insertion.
        collection: Arc<crate::net::playback::QueueCollection>,
        /// Locally resolved and streamed tracks in list order.
        tracks: Vec<crate::store::PlaylistTrack>,
        /// Zero-based index of the selected occurrence.
        start: usize,
    },
    /// Extend the same collection if its account, insertion and last entry still match.
    ContinueCollection {
        /// The exact handle supplied to PlayCollection.
        collection: Arc<crate::net::playback::QueueCollection>,
        /// Last entry when the request started.
        tail: EntryId,
        /// One to twenty tracks in playback order.
        tracks: Vec<crate::store::PlaylistTrack>,
    },
    /// Play or enqueue a track from a plugin, independent of playlist settings.
    Stream(std::sync::Arc<crate::net::playback::Remote>, Option<Placement>),
    /// Keep the current track playing and replace the rest of the queue with its station.
    TrackRadio {
        /// Queue entry that was current when the station opened.
        anchor: EntryId,
        /// Station name for the queue header.
        name: String,
        /// First recommendation after the current track.
        first: Arc<crate::net::playback::Remote>,
    },
    /// Append a radio batch only while this provider's queue is still playing
    /// and ends with the entry that requested the batch.
    ContinueLibrary {
        /// Provider of the playing queue and every supplied track.
        provider: String,
        /// Approved package that produced the batch.
        digest: [u8; 32],
        /// Entry ID of the last track in list order when the request started.
        tail: u64,
        /// One to twenty tracks. Invalid batches are ignored as a whole.
        tracks: Vec<std::sync::Arc<crate::net::playback::Remote>>,
    },
    /// Invalidate playback sessions whose provider lost approval or was replaced.
    StreamGrants(Vec<(String, StreamGrant)>),
    /// Patch every occurrence of this track after a provider confirms the action.
    StreamLike((String, [u8; 32]), u64, String, honeyamp_plugins::source::ItemState),
    /// Like [`Request::Play`], but a [`Target::LyricLine`] plays from its line: what the
    /// `play-from-line` command asks for. Any other target plays as with `Play`.
    PlayFromLine(Target),
    /// Remember the frame of the main window in the user data, to restore it at the next
    /// start ([`UserStore::window_frame`](crate::store::UserStore::window_frame)). The
    /// last frame sent before the player stops is the one kept.
    SaveWindowFrame(WindowFrame),
    /// Remember where the listener is in the browse views, for a window that opens again
    /// and for the next start ([`PlayerState::browse`]; the player then starts in its
    /// view). Send it now and then while it changes and when the window closes.
    SaveBrowseState(BrowseState),
    /// Last source tab and position, without search text or provider URLs.
    SaveSourcePlace(String),
    /// Remember the track list layout for one music service, independently of its account.
    SaveTrackView { provider: String, view: &'static str },
    /// Remember how often and how lately each command was run from a command palette,
    /// for its suggestions at the next start ([`PlayerState::command_usage`]).
    SaveCommandUsage(crate::command::CommandUsage),
    /// The listener chose `target` from the results of `query`, in the search popup
    /// (Enter, Shift+Enter, `play-from-line`) or in the filter (activating a result):
    /// what lifts it within its tier when a similar query is typed again. A query without
    /// free text records nothing.
    SearchPicked {
        /// The query as typed.
        query: String,
        /// What was chosen.
        target: Target,
    },
    /// Queue the target after the current track or at the end.
    Enqueue(Target, Placement),
    /// Queue a nonempty selection of albums and tracks in pick order. With no
    /// placement, replace the queue and play just the selection, even for one track.
    /// A selection with an unavailable target leaves the queue unchanged.
    Selection(Vec<Target>, Option<Placement>),
    /// A provider resolved its selection to local tracks.
    LibrarySelection(String, Vec<Target>, Option<Placement>),
    /// Like `Selection`, with exact paths for tracks chosen from an album.
    /// A vanished file must not silently substitute another copy.
    SelectionAtFiles(Vec<(Target, Option<PathBuf>)>, Option<Placement>),
    /// Make this queue entry the current one and play it.
    JumpTo(EntryId),
    /// Remove these queue entries. When the current one is among them, playback moves on
    /// to the next track.
    Remove(Vec<EntryId>),
    /// Begin exchanging new plays in a confirmed music folder, or stop exchanging them.
    HistorySync(Option<PathBuf>),
    /// Move consecutive entries without changing the current track. Ignore
    /// stale moves and moves while shuffle is on.
    MoveQueue {
        /// Entry IDs in their current queue order.
        entries: Vec<EntryId>,
        /// The entry beside the insertion point.
        anchor: EntryId,
        /// Insert after the anchor if true, before it otherwise.
        after: bool,
    },
    /// Rescan the whole library.
    Rescan,
    /// Use a changed config (after `reload-config`): library folders, playback settings
    /// and views take effect at once.
    SetConfig(Box<Config>),
    /// Update local grants even when the config file cannot be read.
    ReloadPermissions,
    /// Store dominant cover colours, as a cover worker computes them, so that the
    /// library has them from now on and at the next start.
    CoverColours(Vec<(CoverKey, Rgb)>),
    /// Save the session now.
    SaveSession,
    /// Work out what building the caches of the whole library would take: answered with
    /// [`Update::CacheEstimate`] after a second or so (the first missing waveform and
    /// cover are made to time them, and stay in the cache).
    EstimateCaches,
    /// Change the output delay correction of the output device in use, in milliseconds
    /// (positive: the sound comes later than the system reports), and keep it for that
    /// device. See [`Player::set_output_delay_correction`].
    OutputDelayCorrection(Change),
    /// Change the live sound chain without replacing the queue.
    Sound { profiles: honeyamp_audio::dsp::DspProfiles, speed: honeyamp_audio::PlaybackSpeed },
    /// Ask LRCLIB for the album's tracks without local synced lyrics, including
    /// those it found nothing for before: `lyrics-fetch album`. A notice says how it went.
    FetchAlbumLyrics(AlbumKey),
    /// Opt into automatic cache builds after setup. Send again when the preference,
    /// power source or network policy changes. Unknown power counts as plugged in.
    AutomaticCaches {
        /// Allow background builds after library scans.
        enabled: bool,
        /// The computer is known to be running on battery power.
        on_battery: bool,
        /// Defer background network lookups while still preparing local files.
        data_saver: bool,
    },
    /// Whether the machine runs at full power: on mains power, and not in a saver mode
    /// (the `power` setting, Low Power Mode). Until told so, the player assumes it does
    /// not. With full power, `cache-build` uses half of the cores (2 to 6) at a priority
    /// just below the interface; without, one or two builders at the lowest priority. A
    /// build that runs follows a change within a second.
    FullPower(bool),
}

/// Something that happened that is not part of the state.
#[derive(Clone, Debug, PartialEq)]
pub enum PlayerEvent {
    /// A listening event for the specific approved package that supplied the stream.
    Stream(StreamEvent),
    /// A file could not be played and was skipped.
    TrackFailed {
        /// The file.
        path: PathBuf,
        /// What went wrong.
        error: String,
    },
    /// A play was counted.
    PlayCounted {
        /// The track.
        track: TrackKey,
        /// Its album.
        album: AlbumKey,
    },
    /// A rescan finished.
    LibraryScanned(ScanSummary),
    /// A new search index is in use; results carry its generation.
    SearchReady {
        /// The generation of the index.
        generation: u64,
    },
    /// Something the user may want to know, in plain words: queued tracks that are gone,
    /// lyrics files that cannot be read, a library folder that is not watched.
    Notice(String),
    /// A seek went past the available audio. Dismiss this hint when a seek
    /// succeeds or the listener leaves this stream.
    SeekLimited(String),
    /// Something failed that the player works around: user data that cannot be written,
    /// an output device that is gone.
    Error(String),
}

/// Lyrics and timing for a device, independent of the paused queue.
#[derive(Clone, Debug)]
pub struct ExternalLyrics {
    /// Owning device session.
    pub session: u64,
    /// Provider-scoped track identity.
    pub track: honeyamp_library::TrackKey,
    /// The lines to show, or none if no lyrics are available.
    pub lyrics: Option<Arc<CurrentLyrics>>,
    /// The lyrics provider has a request in flight.
    pub fetching: bool,
    /// The listener has turned off online lookups for this track.
    pub local_only: bool,
}

/// What the player publishes.
#[derive(Clone, Debug)]
pub enum Update {
    /// The state changed.
    State(Arc<PlayerState>),
    /// The position while playing, about 30 times a second with a visible window.
    Position {
        /// The entry playing.
        entry: EntryId,
        /// The position in it.
        position: Duration,
    },
    /// The library or the current browse view changed: the view's albums, with the
    /// catalog they belong to.
    View(Arc<ArrangedView>),
    /// The lyrics of the current track; `None` when it has none.
    Lyrics(Option<Arc<CurrentLyrics>>),
    /// Lyrics for the active device track, separate from the paused local entry.
    ExternalLyrics(Arc<ExternalLyrics>),
    /// The waveform of the current track.
    Waveform(Arc<Waveform>),
    /// The results of a query.
    Search(Arc<SearchResponse>),
    /// The units of the current view that match the filter.
    Filter(Arc<ViewFilter>),
    /// Something happened.
    Event(PlayerEvent),
    /// How far a long-running task is: a rescan, the cache build. A few times a second
    /// at most while it runs, and once with [`TaskProgress::finished`] at its end.
    Task(crate::task::TaskProgress),
    /// What building the caches would take, as asked with [`Request::EstimateCaches`].
    CacheEstimate(Result<Arc<CacheEstimate>, String>),
    /// The cache worker applied a lower audio limit. Refresh open offline pages and sizes.
    AudioCacheTrimmed,
    /// The picture of an artist wished for with [`Player::artist_pictures`]: a square JPEG
    /// in the cache folder ([`crate::net::load_picture`] decodes it), or `None` when there
    /// is none to be had.
    ArtistPicture {
        /// The artist.
        artist: ArtistKey,
        /// The picture.
        picture: Option<PathBuf>,
        /// Whether the answer came from disk without a network lookup.
        cached: bool,
    },
}

/// Where the sound goes.
pub enum OutputChoice {
    /// The system's default output device.
    Device,
    /// Nowhere, at the pace of a real device: for trying the player without sound.
    Null,
    /// An output of the caller's, such as a file sink in tests.
    Custom(Box<dyn Output>),
}

impl std::fmt::Debug for OutputChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            OutputChoice::Device => "Device",
            OutputChoice::Null => "Null",
            OutputChoice::Custom(_) => "Custom",
        })
    }
}

/// How the player starts.
#[derive(Debug)]
pub struct PlayerOptions {
    /// The config.
    pub config: Config,
    /// The cache folder: the library cache and the waveforms live below it.
    pub cache_dir: PathBuf,
    /// The user data store.
    pub user_store: PathBuf,
    /// Where the sound goes.
    pub output: OutputChoice,
    /// The audio engine's settings. The volume is the player's.
    pub engine: EngineConfig,
    /// Rescan the library in the background after opening it from the cache.
    pub rescan_on_start: bool,
    /// Watch the library folders and rescan what changes.
    pub watch: bool,
    /// Restore the saved session at start.
    pub restore_session: bool,
    /// How often the session is saved while the queue is not empty.
    pub session_interval: Duration,
    /// The number of buckets of a waveform.
    pub waveform_buckets: usize,
    /// The cover cache, which `cache-build` fills: the same as the interface's cover
    /// workers use. Below the cache folder by default.
    pub covers: CoverOptions,
    /// Threads for searching; `None` for the search crate's default.
    pub search_threads: Option<usize>,
    /// The config file, which the `library-add` and `library-remove` commands change;
    /// `None` leaves the library folders to the config given.
    pub config_file: Option<PathBuf>,
    /// How long a start may take before it counts as failed: the player then reports it
    /// and stops instead of showing "playing" without sound.
    pub start_timeout: Duration,
    /// Whether to publish [`Update::Position`] while playing. See [`Player::set_position_visible`].
    /// An interface that reads [`Player::position`] when it draws can switch it off, so
    /// that nothing piles up while it does not take in updates.
    pub position_updates: bool,
    /// How the player reaches the network (lyrics from LRCLIB, artist pictures), while
    /// the `network` setting allows it; `None` never touches the network.
    /// [`PlayerOptions::new`] gives [`net::default_client`].
    pub http: Option<Arc<dyn Http>>,
    /// Explicit grants for embedded players. By default the desktop app reads
    /// local permissions from the user store before allowing any requests.
    pub permissions: Option<net::NetworkPermissions>,
    #[cfg(test)]
    pub(crate) test_registry: Option<PathBuf>,
}

impl PlayerOptions {
    /// Options with the platform's folders ([`paths`]) and everything switched on.
    ///
    /// # Errors
    ///
    /// [`PlayerError::NoHome`] when the platform folders cannot be determined.
    pub fn new(config: Config) -> Result<PlayerOptions, PlayerError> {
        let cache_dir = paths::cache_dir().ok_or(PlayerError::NoHome)?;
        let user_store = paths::user_store_file().ok_or(PlayerError::NoHome)?;
        let mut options = PlayerOptions::with_paths(config, cache_dir, user_store);
        options.config_file = paths::config_file();
        options.http = Some(net::default_client());
        options.permissions = None;
        Ok(options)
    }

    /// Options with the given folders, no config file, no network and everything else
    /// switched on.
    pub fn with_paths(config: Config, cache_dir: PathBuf, user_store: PathBuf) -> PlayerOptions {
        let covers = CoverOptions::new(cache_dir.join("covers"));
        PlayerOptions {
            covers,
            config_file: None,
            start_timeout: Duration::from_secs(10),
            position_updates: true,
            config,
            cache_dir,
            user_store,
            output: OutputChoice::Device,
            engine: EngineConfig::default(),
            rescan_on_start: true,
            watch: true,
            restore_session: true,
            session_interval: Duration::from_secs(30),
            waveform_buckets: 1024,
            search_threads: None,
            http: None,
            permissions: Some(net::NetworkPermissions::new(true, true)),
            #[cfg(test)]
            test_registry: None,
        }
    }
}

/// Why the player cannot start.
#[derive(Debug, thiserror::Error)]
pub enum PlayerError {
    /// The home folder, and with it the platform folders, cannot be determined.
    #[error("the home folder cannot be determined")]
    NoHome,
    /// The audio engine cannot be started.
    #[error("the audio engine cannot be started: {0}")]
    Engine(#[from] honeyamp_audio::EngineError),
    /// The search engine cannot be started.
    #[error("search cannot be started: {0}")]
    Search(#[from] honeyamp_search::Error),
    /// A thread cannot be started.
    #[error("a thread cannot be started: {0}")]
    Thread(#[from] std::io::Error),
}

/// Whether a command of the registry is carried out by the player: playback, the queue as
/// a whole, the lyric offset, the browse views and the interface settings it keeps
/// ([`UiSettings`]: format info, waveform, spectrum, zoom, the visualization of the
/// full-screen lyrics). The others (navigation, focus, panels, the selection, the filter,
/// search popups, windows, help, quitting) belong to the interface.
pub fn is_player_command(command: &Command) -> bool {
    matches!(
        command,
        Command::PlayPause
            | Command::Play
            | Command::Pause
            | Command::Stop
            | Command::Next
            | Command::Previous
            | Command::Seek(_)
            | Command::Volume(_)
            | Command::ToggleMute
            | Command::Shuffle(_)
            | Command::Repeat(_)
            | Command::QueueRandomAlbum
            | Command::QueueClear
            | Command::Undo
            | Command::LyricsOffset(_)
            | Command::ForceInstrumental
            | Command::LyricsSource(_)
            | Command::OutputDelay(_)
            | Command::View(_)
            | Command::NextView
            | Command::PreviousView
            | Command::LibraryAdd(_)
            | Command::LibraryRemove(_)
            | Command::MergeData(_)
            | Command::ToggleFormatInfo
            | Command::ToggleWaveform
            | Command::ToggleSpectrum
            | Command::Language(_)
            | Command::UiScale(_)
            | Command::LyricsBars(_)
            | Command::LyricsBarCount(_)
            | Command::Zoom(_)
            | Command::LyricsVisual(_)
            | Command::LyricsSync(_)
            | Command::Instrumental(_)
            | Command::FilterOrder(_)
            | Command::Power(_)
            | Command::Fps(_)
            | Command::Network(_)
            | Command::MusicbrainzWarnings(_)
            | Command::ArtistPictures(_)
            | Command::LyricsFetch(LyricsFetchScope::Current)
            | Command::NextAlbum
            | Command::PreviousAlbum
            | Command::Rescan
            | Command::CacheBuild(
                CacheBuildAction::Start
                    | CacheBuildAction::Pictures
                    | CacheBuildAction::Lyrics
                    | CacheBuildAction::Stop
            )
    )
}

/// What reaches the player thread.
pub(crate) enum Input {
    PositionVisible(bool),
    Request(Request),
    SeekFor(EntryId, Change),
    Engine(honeyamp_audio::Event),
    PendingPlaySaved(String),
    HistorySynced(u64, crate::history_sync::Report),
    MergeData(PathBuf, userdata::MergeReply),
    DataMerged {
        report: Result<crate::store::MergeReport, crate::store::StoreError>,
        reply: Option<userdata::MergeReply>,
        revision: u64,
    },
    SyncPlayback(Sender<()>),
    PlaybackSynced(Sender<()>),
    /// The current track and enough of this exact queue still match the cached catalog.
    StartupQueueReady(std::sync::Weak<crate::queue::Queue>),
    Library(library::LibraryMessage),
    /// The waveform worker measured the sample peak of a file.
    Peak(PathBuf, f32),
    /// A file or stream finished analysis. Check the request before publishing it.
    WaveformReady(Arc<AtomicBool>, Arc<Waveform>),
    Preloaded(Arc<AtomicBool>, Arc<Waveform>),
    /// The cache build ended.
    CacheBuilt(cache_build::BuildReport),
    /// LRCLIB answered for a track, or did not.
    LyricsFetched(crate::net::lyrics::LyricsDone),
    PlayingLyrics(honeyamp_library::TrackId, honeyamp_library::LyricsStore),
    CacheLyrics(honeyamp_library::TrackKey),
    OfflineLyrics(Sender<offline_lyrics::Batch>),
    Shutdown,
    /// Makes the player thread panic, to test what follows.
    #[cfg(test)]
    Panic(Sender<Sender<library::LibraryJob>>),
}

/// The publishing callback, shared by the player's threads.
pub(crate) type Publish = Arc<dyn Fn(Update) + Send + Sync>;

/// The handle of a running player. Dropping it saves the session and stops everything.
pub struct Player {
    media_cache: crate::media_cache::MediaCache,
    input: Sender<Input>,
    search: search::SearchClient,
    thread: Option<JoinHandle<()>>,
    position: core::PositionSlot,
    spectrum: SpectrumTap,
    engine_stats: honeyamp_audio::EngineStats,
    pictures: Option<PictureFinder>,
}

impl std::fmt::Debug for Player {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Player").finish_non_exhaustive()
    }
}

#[derive(Clone, Copy, Debug)]
pub struct PlaybackProgress {
    pub entry: EntryId,
    pub position: Duration,
    /// Process-local play ID and audio heard, excluding skipped time.
    pub listen: Option<(u64, Duration)>,
}

impl Player {
    pub fn media_cache(&self) -> crate::media_cache::MediaCache {
        self.media_cache.clone()
    }

    /// Access to the player's lyric cache for the offline download worker.
    pub fn offline_lyrics(&self) -> OfflineLyrics {
        OfflineLyrics(self.input.clone())
    }

    /// Starts the player. `on_update` is called from the player's threads and must not
    /// block: hand the update to where it is shown.
    ///
    /// The library opens from its cache in the background: the first [`Update::View`]
    /// follows within milliseconds of a warm start. A user data store that another program
    /// holds is written as soon as it is free; one that cannot be used at all (not
    /// honeyamp's, or from a newer version) is reported as [`PlayerEvent::Error`] and left
    /// untouched, and the player keeps its data in memory for this run.
    ///
    /// # Errors
    ///
    /// When the audio engine, the search engine or a thread cannot be started.
    pub fn start(
        options: PlayerOptions,
        on_update: impl Fn(Update) + Send + Sync + 'static,
    ) -> Result<Player, PlayerError> {
        let publish: Publish = Arc::new(on_update);
        let (input, inputs) = mpsc::channel::<Input>();
        let engine_input = input.clone();
        let output = match options.output {
            OutputChoice::Device => BoxedOutput(Box::new(DeviceOutput::new())),
            OutputChoice::Null => BoxedOutput(Box::new(NullSink::paced(48_000, 1.0))),
            OutputChoice::Custom(output) => BoxedOutput(output),
        };
        let engine = honeyamp_audio::Engine::start(options.engine, output, move |event| {
            // The player thread outlives the engine.
            let _ = engine_input.send(Input::Engine(event));
        })?;
        let spectrum = engine.spectrum_tap();
        let engine_stats = engine.stats();
        let position: core::PositionSlot = Arc::default();
        let search_shared = Arc::new(search::SearchShared::new(options.search_threads)?);
        let search = search::SearchClient::start(search_shared.clone(), publish.clone())?;
        let waveform_dir = options.cache_dir.join("waveforms");
        let decoding_waveform = Arc::new(AtomicBool::new(false));
        let waveforms = waveform::WaveformWorker::start(
            waveform_dir.clone(),
            options.waveform_buckets,
            decoding_waveform.clone(),
            input.clone(),
        )?;

        // Off until the player thread has read the setting.
        let network = NetworkSwitch::new(false);
        let profile = options.permissions.is_none().then(|| net::NetworkPermissions::new(false, false));
        let registry = profile.as_ref().and_then(|_| crate::paths::data_dir()).map(|p| p.join("plugins.sqlite"));
        #[cfg(test)]
        let registry = options.test_registry.or(registry);
        let permissions = options.permissions.or_else(|| profile.clone());
        let notify = publish.clone();
        let media_cache = crate::media_cache::MediaCache::open(
            &options.cache_dir,
            options.config.network.audio_cache_gib,
            move || notify(Update::AudioCacheTrimmed),
        );
        let gate = options.http.map(|http| {
            let mut gate =
                Gate::new(http, network.clone()).with_registry(registry).with_permissions(permissions.expect("grants"));
            gate.set_server(options.config.network.private_server.clone());
            gate.media_cache = Some(media_cache.clone());
            gate
        });
        // On until the player thread has read the setting, which it does first thing.
        let artist_pictures = NetworkSwitch::new(true);
        let pictures = match &gate {
            Some(gate) => {
                let publish = publish.clone();
                Some(PictureFinder::start(
                    gate.clone(),
                    &options.cache_dir,
                    artist_pictures.clone(),
                    move |artist, picture, cached| {
                        publish(Update::ArtistPicture { artist, picture, cached });
                    },
                )?)
            }
            None => None,
        };

        let (jobs, job_receiver) = mpsc::channel();
        let stopping = Arc::new(AtomicBool::new(false));
        let (version_sender, version_receiver) = mpsc::channel();
        let setup = library::LibrarySetup {
            versions: version_receiver,
            user_store: options.user_store.clone(),
            cache_dir: options.cache_dir.join("library"),
            roots: (!options.config.startup_fallback).then(|| options.config.library.resolved_roots()),
            rescan: options.rescan_on_start,
            watch: options.watch,
            search: search_shared,
            decoding_waveform,
            stopping: stopping.clone(),
        };
        let library_input = input.clone();
        let own_jobs = jobs.clone();
        let (done, done_receiver) = mpsc::channel();
        let done = library::DoneSignal(done);
        let handle = thread::Builder::new()
            .name("ha-library".into())
            .spawn(move || library::run(setup, job_receiver, own_jobs, library_input, done))?;
        let library_thread = library::LibraryThread { handle, done: done_receiver, stopping };

        let core_setup = core::CoreSetup {
            versions: version_sender,
            media_cache: media_cache.clone(),
            profile,
            search: search.handle().clone(),
            config: options.config,
            config_file: options.config_file,
            user_store: options.user_store,
            restore_session: options.restore_session,
            session_interval: options.session_interval,
            start_timeout: options.start_timeout,
            position_updates: options.position_updates,
            position: position.clone(),
            engine,
            waveforms,
            waveform_dir,
            waveform_buckets: options.waveform_buckets,
            cache_dir: options.cache_dir.clone(),
            covers: options.covers,
            input: input.clone(),
            jobs,
            library_thread,
            publish,
            network,
            artist_pictures,
            gate,
        };
        let thread = thread::Builder::new().name("ha-player".into()).spawn(move || core::run(core_setup, &inputs))?;
        Ok(Player { media_cache, input, search, thread: Some(thread), position, spectrum, engine_stats, pictures })
    }

    /// Like [`start`](Player::start), with the updates delivered through a channel.
    ///
    /// # Errors
    ///
    /// As for [`start`](Player::start).
    pub fn with_channel(options: PlayerOptions) -> Result<(Player, Receiver<Update>), PlayerError> {
        let (sender, receiver) = mpsc::channel();
        let player = Player::start(options, move |update| {
            // Nobody listening is not an error.
            let _ = sender.send(update);
        })?;
        Ok((player, receiver))
    }

    /// Sends a request. Returns at once.
    pub fn send(&self, request: Request) {
        // The player thread only ends when the handle is dropped.
        let _ = self.input.send(Input::Request(request));
    }

    /// Seek only if the given queue entry is still on screen when the request arrives.
    pub fn seek_for(&self, entry: EntryId, change: Change) {
        let _ = self.input.send(Input::SeekFor(entry, change));
    }

    /// Requests an import and receives its summary or error after the store has finished.
    pub fn merge_data(&self, path: PathBuf) -> Receiver<Result<String, String>> {
        let (reply, result) = mpsc::channel();
        let _ = self.input.send(Input::MergeData(path, reply));
        result
    }

    /// Waits for earlier requests to reach the engine and for resulting updates to be
    /// published. Used by tests that advance the output one step at a time.
    #[doc(hidden)]
    pub fn sync_playback(&self, timeout: Duration) -> bool {
        let (done, synced) = mpsc::channel();
        self.input.send(Input::SyncPlayback(done)).is_ok() && synced.recv_timeout(timeout).is_ok()
    }

    /// Runs a command if it belongs to the player ([`is_player_command`]); any other
    /// command is handed back for the interface to carry out.
    ///
    /// # Errors
    ///
    /// The command, when it is not the player's.
    pub fn command(&self, command: Command) -> Result<(), Command> {
        if !is_player_command(&command) {
            return Err(command);
        }
        self.send(Request::Command(command));
        Ok(())
    }

    /// Searches the library: call it on every keystroke. The results arrive as
    /// [`Update::Search`] with the same `query`; a newer query cancels an older one that
    /// is still running. An empty query clears the results.
    pub fn search(&self, query: &str) {
        self.search.handle().query(query);
    }

    /// Filters the current browse view: call it on every keystroke. The units that match
    /// arrive as [`Update::Filter`], by name within milliseconds and with the matches in
    /// lyrics in a second update; a newer text cancels an older one that is still being
    /// matched. Empty text removes the filter. While a filter is set, a new view (another
    /// view chosen, a rescan) is filtered too.
    pub fn filter(&self, text: &str) {
        self.search.handle().filter(text);
    }

    /// Query albums on a worker without changing either live search field.
    pub fn album_search(&self) -> AlbumSearch {
        self.search.handle().albums()
    }

    /// Use the normal 30 Hz clock for the visible player (the default).
    /// When hidden, publish only as often as the system media controls need.
    pub fn set_position_visible(&self, visible: bool) {
        let _ = self.input.send(Input::PositionVisible(visible));
    }

    /// The track shown as playing and the position in it. Cheap enough to
    /// call whenever the interface draws. `None` when nothing plays.
    pub fn position(&self) -> Option<(EntryId, Duration)> {
        self.progress().map(|p| (p.entry, p.position))
    }

    /// Return position and listening time from the same engine update.
    pub fn progress(&self) -> Option<PlaybackProgress> {
        self.position.lock().unwrap_or_else(PoisonError::into_inner).read(&self.engine_stats)
    }

    /// The tap for a spectrum visualiser: a handle to read the samples being heard from
    /// while the spectrum is shown. It costs nothing while nobody reads it. Its samples
    /// follow the output delay ([`OutputDelayInfo`]), as the positions do.
    pub fn spectrum_tap(&self) -> SpectrumTap {
        self.spectrum.clone()
    }

    /// How the audio engine is doing now: underruns, the audio decoded ahead of the
    /// device, the output's latency. A few atomic loads, for a debug overlay.
    pub fn engine_stats(&self) -> honeyamp_audio::EngineReading {
        self.engine_stats.read()
    }

    /// Changes the output delay correction of the output device in use, in milliseconds:
    /// positive when the sound comes later than the system reports (Bluetooth headphones
    /// often do), negative when earlier. The correction is kept per device, by its name,
    /// and comes back whenever that device is used; `Change::To(0)` forgets it. It is
    /// clamped to [`OutputDelaySetting::MAX_MS`](crate::config::OutputDelaySetting::MAX_MS)
    /// either way.
    ///
    /// It applies with `playback.output_delay = "auto"`; with a fixed delay it is kept but
    /// has no effect. Before any device was opened in this run there is nothing to keep it
    /// for: a [`PlayerEvent::Notice`] says so. The result shows in
    /// [`PlayerState::output`].
    pub fn set_output_delay_correction(&self, change: Change) {
        self.send(Request::OutputDelayCorrection(change));
    }

    /// Wishes for the pictures of the artists whose tiles are on screen, nearest first;
    /// each call replaces the wishes before. Each one is answered with
    /// [`Update::ArtistPicture`] once it is known: at once from the cache, else after a
    /// lookup in the background (MusicBrainz, Wikidata, Wikimedia Commons), which happens
    /// only while the `network` setting allows it. Answered pictures need not be wished
    /// for again. While the `artist-pictures` setting is off, nothing is looked up or
    /// answered, and the wishes made before are dropped.
    pub fn artist_pictures(&self, wishes: Vec<ArtistWish>) {
        if let Some(pictures) = &self.pictures {
            pictures.wish(wishes);
        }
    }

    /// Wishes for the popup's artist pictures, independently of the grid; answered as
    /// [`Player::artist_pictures`] says.
    pub fn search_artist_pictures(&self, wishes: Vec<ArtistWish>) {
        if let Some(pictures) = &self.pictures {
            pictures.wish_search(wishes);
        }
    }

    /// Whether the player thread is still running. It ends only at shutdown, or after an
    /// internal error that it reports as [`PlayerEvent::Error`].
    pub fn is_running(&self) -> bool {
        self.thread.as_ref().is_some_and(|thread| !thread.is_finished())
    }

    /// Saves the session, stops playback and waits for the player's threads to end.
    /// Dropping the handle does the same.
    pub fn shutdown(mut self) {
        self.stop();
    }

    fn stop(&mut self) {
        let _ = self.input.send(Input::Shutdown);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Lets an output chosen at run time drive the engine.
struct BoxedOutput(Box<dyn Output>);

impl Output for BoxedOutput {
    fn prepare(&mut self) -> Result<OutputInfo, OutputError> {
        self.0.prepare()
    }

    fn start(&mut self, renderer: Renderer, events: OutputEvents) -> Result<(), OutputError> {
        self.0.start(renderer, events)
    }

    fn pause(&mut self) -> Result<(), OutputError> {
        self.0.pause()
    }

    fn resume(&mut self) -> Result<(), OutputError> {
        self.0.resume()
    }

    fn close(&mut self) {
        self.0.close();
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;

    #[test]
    fn a_panic_on_the_player_thread_is_reported_and_ends_the_other_threads() {
        let dir = tempfile::tempdir().expect("temp dir");
        let mut options =
            PlayerOptions::with_paths(Config::default(), dir.path().join("cache"), dir.path().join("user.sqlite"));
        options.output = OutputChoice::Null;
        options.watch = false;
        options.rescan_on_start = false;
        options.search_threads = Some(1);
        let (player, updates) = Player::with_channel(options).expect("starts");
        assert!(player.is_running());
        let (probe, jobs) = mpsc::channel();
        player.input.send(Input::Panic(probe)).expect("sent");
        let jobs = jobs.recv_timeout(Duration::from_secs(10)).expect("player reached the panic");
        let panicked = Instant::now();
        let reported = std::iter::from_fn(|| updates.recv_timeout(Duration::from_secs(5)).ok())
            .any(|update| matches!(update, Update::Event(PlayerEvent::Error(text)) if text.contains("internal error")));
        assert!(reported, "the panic is reported");
        while player.is_running() {
            assert!(panicked.elapsed() < Duration::from_secs(10), "the player thread ends");
            thread::sleep(Duration::from_millis(10));
        }
        // The library owns the only receiver. Check its lifetime directly,
        // independently of the time taken to create and flush both databases.
        assert!(jobs.send(library::LibraryJob::Shutdown).is_err(), "library still accepts work");
        assert!(dir.path().join("user.sqlite").exists());
    }
}
