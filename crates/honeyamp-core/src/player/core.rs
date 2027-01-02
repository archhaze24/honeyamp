//! The player thread: owns the queue, the user data and the engine, and turns requests,
//! engine events and library news into playback and published state.
//!
//! The queue follows the engine: when the engine starts a track, that track becomes the
//! queue's current one at once, so that every change to the queue is made relative to what
//! the engine really plays. What is shown as playing switches only once the new track is
//! heard, which is up to the output's latency later.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Component, Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use honeyamp_audio::loudness::{LoudnessSource, MeasuredPeaks};
use honeyamp_audio::{Engine, Event, OutputDelay, PlaybackState, SeekId};
use honeyamp_i18n::tr;
use honeyamp_library::{AlbumId, AlbumKey, Library, LyricsStore, TrackKey};

use crate::browse::{ArrangedView, ViewCache};
use crate::catalog::Catalog;
use crate::command::CommandUsage;
use crate::command::usage::COMMAND_USAGE_SETTING;
use crate::command::{
    Animation, Change, Command, FilterOrder, FrameRate, FrameRates, Instrumental, LyricsChoice, LyricsFetchScope,
    LyricsSync, LyricsVisual, PowerSetting, Zoom,
};
use crate::config::{Config, OutputDelaySetting, RootChange, change_library_roots, default_views};
use crate::gain::GainMode;
use crate::history::Play;
use crate::history_sync::{Report, Worker};
use crate::net::lrclib::Query as LyricsQuery;
use crate::net::lyrics::{LyricsCache, LyricsDone, OnlineLyrics, Urgency};
use crate::net::playback::QueueCollection;
use crate::net::{Gate, NetworkSwitch};
use crate::paths::expand_home;
use crate::queue::{
    Advance, Back, Cursor, EntryId, Placement, Queue, QueueEnd, QueueEndPolicy, QueueSnapshot, Repeat, Selection, Track,
};
use crate::store::{BROWSE_STATE_SETTING, BrowseState, WINDOW_FRAME_SETTING, lyrics_source_setting};

use super::cache_build::{self, CacheBuild, CacheSetup, automatic};
use super::library::{LibraryJob, LibraryMessage, LibraryThread};
use super::listen::Listen;
use super::lyrics::{CurrentLyrics, apply_user_offset, needs_synced_lyrics};
use super::peaks::PeakBook;
use super::picks::Picks;
use super::search::{self, IndexJob, SearchHandle, SearchHit};
use super::state::{GainInfo, NowPlaying, OutputDelayInfo, Playback, PlayerState, QueueView, UiSettings};
use super::userdata::{HISTORY_ROOT, UserData, Write};
use super::waveform::WaveformWorker;
use super::{Input, PlayerEvent, Publish, Request, Target, Update, loudness};
use honeyamp_library::covers::{CoverCache, CoverOptions};

mod position;
mod preferences;
mod restore;
#[cfg(test)]
mod seek_tests;
#[cfg(test)]
mod track_radio_tests;
#[cfg(test)]
mod waveform_tests;
use super::stream_events::{Run, StreamPhase, decoded_format};
use restore::Restore;

/// How often the position is published while playing.
const TICK: Duration = Duration::from_millis(33);

/// The largest lyric offset, either way.
const MAX_LYRIC_OFFSET_MS: i64 = 600_000;

/// Publish a batch even if the remaining cache work stalls or takes hours.
const LYRIC_BATCH_INTERVAL: Duration = Duration::from_secs(8);

/// The longest a track switch waits for the position to arrive at the new track, on top of
/// the output delay.
const MAX_SWITCH_DELAY: Duration = Duration::from_secs(1);

/// How much the latency the output reports has to move before the state shows the new
/// value: it wobbles by a fraction of a device buffer from one callback to the next.
const LATENCY_STEP: Duration = Duration::from_millis(5);

/// How long quitting waits for the library thread to finish what it is doing.
const LIBRARY_PATIENCE: Duration = Duration::from_secs(3);

/// How long quitting waits for the user data to be written.
const USER_DATA_PATIENCE: Duration = Duration::from_secs(5);

/// Played tracks kept in a queue that goes on by itself (next or random album).
const KEEP_PLAYED: usize = 500;

/// The keys of the settings kept in the user data.
pub(super) const TRACK_VERSIONS: &str = "library.flac_versions.v1";
const VOLUME_SETTING: &str = "volume";
const MUTED_SETTING: &str = "muted";
const REPEAT_SETTING: &str = "repeat";
const FORMAT_INFO_SETTING: &str = "ui.format_info";
const WAVEFORM_SETTING: &str = "ui.waveform";
const SPECTRUM_SETTING: &str = "ui.spectrum";
const LANGUAGE_SETTING: &str = "ui.language";
const UI_SCALE_SETTING: &str = "ui.scale";
const LYRICS_BARS_SETTING: &str = "ui.lyrics_bars";
const LYRICS_BAR_COUNT_SETTING: &str = "ui.lyrics_bar_count";
const ZOOM_SETTING: &str = "ui.zoom";
const LYRICS_VISUAL_SETTING: &str = "ui.lyrics_visual";
const LYRICS_SYNC_SETTING: &str = "ui.lyrics_sync";
const INSTRUMENTAL_SETTING: &str = "ui.instrumental";
const FILTER_ORDER_SETTING: &str = "ui.filter_order";
const POWER_SETTING: &str = "ui.power";
const NETWORK_SETTING: &str = "network";
const MUSICBRAINZ_WARNINGS_SETTING: &str = "ui.musicbrainz_warnings";
const ARTIST_PICTURES_SETTING: &str = "ui.artist_pictures";
/// Followed by `.` and the animation's name: `ui.fps.spectrum`.
const FPS_SETTING: &str = "ui.fps";

/// The newest position of the track shown as playing, for [`Player::position`](super::Player::position).
pub(crate) type PositionSlot = Arc<Mutex<position::Latest>>;

/// What the player thread starts with.
pub(crate) struct CoreSetup {
    pub(crate) versions: Sender<honeyamp_library::TrackVersions>,
    pub(crate) media_cache: crate::media_cache::MediaCache,
    pub(crate) profile: Option<crate::net::NetworkPermissions>,
    pub(crate) search: SearchHandle,
    pub(crate) config: Config,
    pub(crate) config_file: Option<PathBuf>,
    pub(crate) user_store: PathBuf,
    pub(crate) restore_session: bool,
    pub(crate) session_interval: Duration,
    pub(crate) start_timeout: Duration,
    pub(crate) position_updates: bool,
    pub(crate) position: PositionSlot,
    pub(crate) engine: Engine,
    pub(crate) waveforms: WaveformWorker,
    /// The waveform cache, where the peaks of tracks played before are found.
    pub(crate) waveform_dir: PathBuf,
    pub(crate) waveform_buckets: usize,
    /// The cache folder, and the cover cache below it, for `cache-build`.
    pub(crate) cache_dir: PathBuf,
    pub(crate) covers: CoverOptions,
    /// The player thread's own input, for the threads it starts.
    pub(crate) input: Sender<Input>,
    pub(crate) jobs: Sender<LibraryJob>,
    pub(crate) library_thread: LibraryThread,
    pub(crate) publish: Publish,
    /// Whether the network may be used, shared with everything that fetches.
    pub(crate) network: NetworkSwitch,
    /// Whether artist pictures are looked up, shared with the picture finder and the cache
    /// build.
    pub(crate) artist_pictures: NetworkSwitch,
    /// The way to the network; `None` when the player has no HTTP client.
    pub(crate) gate: Option<Gate>,
}

/// The thread's body.
pub(crate) fn run(setup: CoreSetup, inputs: &Receiver<Input>) {
    let data = match UserData::open(&setup.user_store, &setup.publish) {
        Ok(data) => data,
        Err(error) => {
            // Not even a store in memory: SQLite cannot work at all, so neither can the player.
            (setup.publish)(Update::Event(PlayerEvent::Error(format!("the player cannot run: {error}"))));
            drop(setup.versions);
            setup.library_thread.stop(&setup.jobs, LIBRARY_PATIENCE);
            return;
        }
    };
    let publish = setup.publish.clone();
    let mut core = Core::new(setup, data);
    let outcome = catch_unwind(AssertUnwindSafe(|| core.run(inputs)));
    if let Err(panic) = outcome {
        let reason = panic
            .downcast_ref::<&str>()
            .map(|text| (*text).to_string())
            .or_else(|| panic.downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "unknown".to_string());
        publish(Update::Event(PlayerEvent::Error(format!(
            "the player stopped after an internal error ({reason}); restart it to go on"
        ))));
    }
    // Save what can be saved and stop the other threads, also after a panic.
    let _ = catch_unwind(AssertUnwindSafe(|| core.shutdown()));
}

/// Where the start generation sits in the id of a track handed to the engine: the bits
/// below hold the queue entry and a bit distinguishing adjacent plays of the
/// same entry. The engine removes already playing IDs from its upcoming list.
const START_SHIFT: u32 = 48;
const REPEAT_BIT: u64 = 1 << (START_SHIFT - 1);
const START_GENERATIONS: u64 = (1 << (64 - START_SHIFT)) - 1;

/// The queue entry of a track the engine reports on.
fn entry_of(id: &honeyamp_audio::TrackId) -> EntryId {
    EntryId(id.0 & (REPEAT_BIT - 1))
}

/// Each play of a repeated entry has its own engine ID. The previous play
/// can still be audible after the engine has started the next one.
struct Listening {
    id: honeyamp_audio::TrackId,
    listen: Listen,
    stream: Option<Run>,
}

impl Listening {
    fn entry(&self) -> EntryId {
        entry_of(&self.id)
    }

    fn stream_update(&mut self, phase: StreamPhase) -> Option<Update> {
        let entry = self.entry();
        let event = self.stream.as_mut()?.event(entry, &self.listen, phase)?;
        Some(Update::Event(PlayerEvent::Stream(event)))
    }
}

/// One request owns the saved queue until the library has checked its files.
/// The allocation identifies this attempt, including retries of the same library.
struct PendingResume {
    library: Arc<str>,
    queue: Queue,
    position: Duration,
    original_len: usize,
}

/// A track the engine started that is not heard yet: events run ahead of the sound by the
/// device's latency, and what is shown switches when the position gets there.
struct PendingStart {
    stream: Option<Run>,
    id: honeyamp_audio::TrackId,
    length: Option<Duration>,
    since: Instant,
    /// The entry still heard (and shown) meanwhile, when it is another one.
    shown: Option<EntryId>,
}

/// What the gain of a queue entry is decided from, except the measured peaks.
#[derive(Clone, Copy, Debug, PartialEq)]
struct GainBasis {
    mode: GainMode,
    tags: Option<honeyamp_library::Loudness>,
    preamp_db: f64,
    r128_offset_db: f64,
    prevent_clipping: bool,
    max_gain_without_peak_db: f64,
}

/// The gain decided for a queue entry, and what it was decided from.
#[derive(Clone, Copy, Debug)]
struct DecidedGain {
    basis: GainBasis,
    loudness: honeyamp_audio::loudness::Loudness,
}

/// One session-local step. Track paths and keys are shared with the live
/// queue until a library update changes them.
struct Undo {
    queue: Queue,
    position: Duration,
    playback: Playback,
    restart: bool,
}

/// The device can stay active with no song. A missing target must never
/// redirect a command to the paused queue.
struct DeviceTrack {
    source: (String, [u8; 32]),
    key: TrackKey,
    query: Option<LyricsQuery>,
    synced: bool,
}

impl DeviceTrack {
    fn approved(&self, grants: &HashMap<String, super::StreamGrant>) -> bool {
        grants.get(&self.source.0).is_some_and(|grant| grant.digest == self.source.1)
    }
}

struct Core {
    external_session: Option<u64>,
    external_lyrics: Option<DeviceTrack>,
    config: Config,
    config_file: Option<PathBuf>,
    file_preferences: bool,
    profile: Option<crate::net::NetworkPermissions>,
    setup_status: Option<crate::store::SetupStatus>,
    engine: Engine,
    /// The sample peaks measured by waveforms, for gains whose tags state none.
    peaks: RefCell<PeakBook>,
    /// The gain decided for each queue entry. A decision stands until what it was made from
    /// changes (the gain mode, the tags, the settings), but not when a peak becomes known:
    /// the peak of the playing track arrives while it plays, and changing its gain then
    /// would be heard as a jump; the tracks of an album queued together keep one level.
    /// A peak learnt now serves entries decided later and fresh starts (see `start_current`).
    gains: RefCell<HashMap<EntryId, DecidedGain>>,
    streams: RefCell<HashMap<EntryId, Arc<crate::net::playback::Source>>>,
    stream_grants: Option<HashMap<String, super::StreamGrant>>,
    preload: super::preload::Worker,
    /// An explicit selection or Play enables speculation. Session restore and
    /// internal restarts leave this flag alone.
    preload_requested: bool,
    preload_dirty: bool,
    /// The active output and its format, once the device opens.
    output_device: Option<honeyamp_audio::output::OutputInfo>,
    /// The output delay correction kept for that device, in milliseconds.
    delay_correction_ms: i32,
    /// The latency the device reports, to the millisecond, as last published.
    reported_latency: Option<Duration>,
    /// Whether the latency reported by the device in use was logged.
    latency_logged: bool,
    queue: Queue,
    undo: Option<Undo>,
    playing_library: String,
    // Keep a copy until the library is used again. The writer may still be busy.
    parked: HashMap<String, (Queue, Duration)>,
    pending_resume: Option<PendingResume>,
    data: UserData,
    history_worker: Option<Worker>,
    history_revision: u64,
    history_status: &'static str,
    history_problem: Option<String>,
    catalog: Arc<Catalog>,
    lyrics: Option<LyricsStore>,
    /// At most one foreground read, even when skipping through a long queue.
    reading_lyrics: bool,
    playing_lyrics: Option<(honeyamp_library::TrackId, LyricsStore)>,
    /// Only the currently displayed synced lyrics can be shifted.
    synced_track: Option<TrackKey>,
    lyrics_local_only: bool,
    forced_instrumental: bool,
    /// Whether the network may be used.
    network: NetworkSwitch,
    /// Whether artist pictures are looked up.
    artist_pictures: NetworkSwitch,
    gate: Option<Gate>,
    media_cache: crate::media_cache::MediaCache,
    /// Cached and pending lyrics from LRCLIB.
    online_lyrics: Option<OnlineLyrics>,
    /// Cache builds can update many recordings in one pass.
    pending_lyrics: HashSet<TrackKey>,
    lyrics_due: Option<Instant>,
    /// A manual rescan also picks up changes outside the watched music folders.
    reread_lyrics_cache: bool,
    /// The playlist tab follows the configured album views.
    view_index: usize,
    tabs: ViewCache,
    view: Arc<ArrangedView>,
    /// The order the queue continues in with `next-album`: the view as the user chose it,
    /// not re-sorted by the plays that the continuing itself adds.
    order_view: Arc<ArrangedView>,
    last_played: HashMap<AlbumKey, SystemTime>,

    /// The engine holds the queue's current track and the ones to come.
    engine_active: bool,
    listening: Option<Listening>,
    /// Until the latest seek lands, the position may still reflect an older
    /// request. Crossing a track boundary can discard a seek without a reply.
    pending_seek: Option<SeekId>,
    /// The listen of an entry restarted in place (its file moved), to go on with.
    carried: Option<Listening>,
    /// Where the next track the engine starts begins, after a start mid-track.
    start_position: Option<(EntryId, Duration)>,
    // Paused streams and cached tracks on disconnected drives have no decoder yet.
    deferred_start: Option<(EntryId, Duration)>,
    /// The gain last given to the engine for the current entry.
    current_gain: Option<(EntryId, f32)>,
    /// Whether the engine started any track since the last start.
    heard_since_start: bool,
    /// How many starts the engine was given, in the top bits of the ids of the tracks
    /// handed to it ([`START_SHIFT`]): a track start the engine reports from a start
    /// that a later one overtook is told apart from the same entry started again.
    start_generation: u64,
    repeat_bit: u64,
    repeat: Repeat,
    /// Entries whose files failed since the last start: the engine went past them.
    failed: HashSet<EntryId>,
    volume: u8,
    muted: bool,
    /// The volume reaching 0 paused the track; cleared once playing goes on or the volume
    /// rises, so the toast can say why the music stopped.
    paused_at_zero_volume: bool,
    ui: UiSettings,
    /// Where the listener was in the browse views, as last saved.
    browse: Option<Arc<BrowseState>>,
    /// How often and lately each command was run from a palette, as last saved.
    command_usage: Arc<CommandUsage>,
    /// The listener's picks from search results.
    picks: Picks,

    search: SearchHandle,
    /// What the recent listening was last built from: the track shown, the plays counted
    /// and the library.
    recent_for: Option<(Option<String>, u64, honeyamp_library::LibraryGeneration)>,
    /// Plays counted in this run.
    plays: u64,

    waveforms: WaveformWorker,
    waveform_dir: PathBuf,
    waveform_buckets: usize,
    cache_dir: PathBuf,
    covers: CoverCache,
    input: Sender<Input>,
    /// The cache build, while one runs.
    cache_build: Option<CacheBuild>,
    automatic: automatic::Schedule,
    fetching_lyrics: Arc<std::sync::atomic::AtomicBool>,
    /// Whether the machine runs at full power, as the interface last said
    /// ([`Request::FullPower`]): the cache build follows it.
    full_power: Arc<std::sync::atomic::AtomicBool>,
    jobs: Sender<LibraryJob>,
    library_thread: Option<LibraryThread>,
    publish: Publish,
    position_slot: PositionSlot,
    position_updates: bool,
    position_visible: bool,

    next_settings_try: Option<Instant>,
    restore: Option<Restore>,
    session_dirty: bool,
    session_queue: Option<Arc<QueueSnapshot>>,
    session_interval: Duration,
    next_save: Instant,
    next_tick: Instant,
    last_position: Option<(EntryId, Duration)>,

    queue_view: Arc<QueueView>,
    up_next: Arc<Vec<EntryId>>,
    queue_dirty: bool,
    next_lyrics_dirty: bool,
    state_dirty: bool,
    published: Option<Arc<PlayerState>>,
    pending_start: Option<PendingStart>,
    /// The entry the last start handed the engine first: track starts reported before it
    /// are from earlier commands.
    awaiting_start: Option<EntryId>,
    /// Whether the last start was paused.
    start_paused: bool,
    start_timeout: Duration,
    /// When a start that the engine has not taken up counts as failed.
    start_deadline: Option<Instant>,
}

/// Playlists supply their own rows. Keep a plain album order for library search
/// and queue continuation while that tab is shown.
fn arrange_tab(
    tabs: &mut ViewCache,
    config: &Config,
    index: usize,
    catalog: Arc<Catalog>,
    last_played: &HashMap<AlbumKey, SystemTime>,
) -> Arc<ArrangedView> {
    if let Some(view) = config.tab_view(index) {
        return tabs.arrange(catalog, view, last_played);
    }
    let mut albums = default_views().remove(0);
    if let Some(name) = config.playlist_tab() {
        name.clone_into(&mut albums.name);
    }
    tabs.arrange(catalog, &albums, last_played)
}

fn local_transport(request: &Request) -> bool {
    use Command::*;
    match request {
        Request::Command(command) | Request::Counted(command, _) => matches!(
            command,
            Play | PlayPause
                | Pause
                | Stop
                | Next
                | Previous
                | NextAlbum
                | PreviousAlbum
                | Undo
                | Seek(_)
                | SeekLine(_)
                | Repeat(_)
                | Shuffle(_)
        ),
        Request::ResumeLibrary(_) => true,
        _ => false,
    }
}

impl Core {
    fn new(setup: CoreSetup, mut data: UserData) -> Core {
        // A rebuilt index must choose the same original before publishing any track keys.
        let versions = data.setting(TRACK_VERSIONS).and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_default();
        let _ = setup.versions.send(versions);
        let publish = setup.publish;
        let mut config = setup.config;
        if config.views.is_empty() {
            // A config read from a file always has views; one built in code may not.
            config.views = crate::config::default_views();
        }
        let catalog = Arc::new(Catalog::new(Arc::new(Library::default())));
        // The view the listener was in last.
        let saved = data.setting(BROWSE_STATE_SETTING).and_then(|text| BrowseState::from_setting(&text));
        let (view_index, browse) = saved
            .and_then(|state| Some((config.resolve_tab(&state.view)?, Some(Arc::new(state)))))
            .unwrap_or((0, None));
        let mut tabs = ViewCache::default();
        let view = arrange_tab(&mut tabs, &config, view_index, catalog.clone(), &HashMap::new());
        let waiting = data.waiting_for_store();
        data.restore_lyric_choices(setup.gate.as_ref());
        let (volume, muted) = load_volume(&mut data);
        let repeat = load_repeat(&mut data);
        let (ui, file_preferences) = preferences::load(&mut data, &mut config, setup.config_file.as_deref(), &publish);
        let command_usage = Arc::new(
            data.setting(COMMAND_USAGE_SETTING).map(|text| CommandUsage::from_setting(&text)).unwrap_or_default(),
        );
        let picks = Picks::new(data.search_picks());
        let setup_status = preferences::permissions(&mut data, setup.profile.as_ref());
        setup.network.set(ui.network && preferences::setup_allows_network(setup.profile.as_ref(), setup_status));
        setup.artist_pictures.set(ui.artist_pictures);
        let online_lyrics = setup.gate.clone().and_then(|gate| {
            let input = setup.input.clone();
            OnlineLyrics::start(gate, &setup.cache_dir, move |done| {
                // The player thread outlives the fetcher's answers it cares about.
                let _ = input.send(Input::LyricsFetched(done));
            })
            .ok()
        });
        setup.search.set_filter_order(ui.filter_order);
        setup.search.set_synced_lyrics_only(config.playback.synced_lyrics_only);
        setup.search.set_picks(Arc::new(picks.clone()));
        setup.search.set_view(view.clone());
        let now = Instant::now();
        let mut core = Core {
            config,
            config_file: setup.config_file,
            file_preferences,
            profile: setup.profile,
            setup_status,
            engine: setup.engine,
            peaks: RefCell::new(PeakBook::new(setup.waveform_dir.clone())),
            gains: RefCell::new(HashMap::new()),
            streams: RefCell::default(),
            stream_grants: None,
            preload: Default::default(),
            preload_requested: false,
            preload_dirty: false,
            output_device: None,
            delay_correction_ms: 0,
            reported_latency: None,
            latency_logged: false,
            queue: Queue::new(),
            undo: None,
            playing_library: String::new(),
            parked: HashMap::new(),
            pending_resume: None,
            data,
            history_worker: None,
            history_revision: 0,
            history_status: "card-disabled",
            history_problem: None,
            catalog,
            lyrics: None,
            reading_lyrics: false,
            playing_lyrics: None,
            synced_track: None,
            lyrics_local_only: false,
            forced_instrumental: false,
            network: setup.network,
            artist_pictures: setup.artist_pictures,
            gate: setup.gate,
            media_cache: setup.media_cache,
            online_lyrics,
            pending_lyrics: HashSet::new(),
            lyrics_due: None,
            reread_lyrics_cache: false,
            view_index,
            tabs,
            order_view: view.clone(),
            view,
            last_played: HashMap::new(),
            external_session: None,
            external_lyrics: None,
            engine_active: false,
            listening: None,
            pending_seek: None,
            carried: None,
            start_position: None,
            deferred_start: None,
            current_gain: None,
            heard_since_start: false,
            start_generation: 0,
            repeat_bit: 0,
            repeat,
            failed: HashSet::new(),
            volume,
            muted,
            paused_at_zero_volume: false,
            ui,
            browse,
            command_usage,
            picks,
            search: setup.search,
            recent_for: None,
            plays: 0,
            waveforms: setup.waveforms,
            waveform_dir: setup.waveform_dir,
            waveform_buckets: setup.waveform_buckets,
            cache_dir: setup.cache_dir,
            covers: CoverCache::new(setup.covers),
            input: setup.input,
            cache_build: None,
            automatic: automatic::Schedule::default(),
            fetching_lyrics: Arc::default(),
            full_power: Arc::default(),
            jobs: setup.jobs,
            library_thread: Some(setup.library_thread),
            publish,
            position_slot: setup.position,
            position_updates: setup.position_updates,
            position_visible: true,
            next_settings_try: waiting.then_some(now + Duration::from_secs(1)),
            restore: setup.restore_session.then(Restore::default),
            session_dirty: false,
            session_queue: None,
            session_interval: setup.session_interval,
            next_save: now + setup.session_interval,
            next_tick: now,
            last_position: None,
            queue_view: Arc::default(),
            up_next: Arc::default(),
            queue_dirty: true,
            next_lyrics_dirty: false,
            state_dirty: true,
            published: None,
            pending_start: None,
            awaiting_start: None,
            start_paused: false,
            start_timeout: setup.start_timeout,
            start_deadline: None,
        };
        core.last_played = core.load_last_played();
        core.restore_history_sync();
        core.apply_volume();
        core.apply_output_delay();
        core
    }

    fn restore_history_sync(&mut self) {
        if self.history_revision != 0 {
            return;
        }
        if self.data.history_paused() {
            // Queue the revocation before any plays, even if the store is still busy.
            self.set_history_sync(None, true);
            return;
        }
        if self.config.startup_fallback {
            return;
        }
        if let Some(root) = self.data.setting(HISTORY_ROOT).filter(|root| !root.is_empty()) {
            let root = PathBuf::from(root);
            if self.can_sync_to(&root) {
                self.set_history_sync(Some(root), false);
            } else {
                self.set_history_sync(None, true);
            }
        }
    }

    fn retry_settings(&mut self, now: Instant) {
        if self.data.waiting_for_store() {
            self.next_settings_try = Some(now + Duration::from_secs(1));
            return;
        }
        self.next_settings_try = None;
        self.data.restore_lyric_choices(self.gate.as_ref());
        self.restore_history_sync();
        let (volume, muted) = load_volume(&mut self.data);
        self.volume = volume;
        let repeat = load_repeat(&mut self.data);
        if repeat != self.repeat {
            self.repeat = repeat;
            self.sync_engine();
        }
        // Never start producing sound in the middle of silent playback.
        self.muted = muted || (self.muted && self.playback() == Playback::Playing);
        self.apply_volume();
        if let Some(device) = &self.output_device {
            self.delay_correction_ms = self.data.output_delay_correction(&device.name);
            self.apply_output_delay();
        }
        let old_setup = self.setup_status;
        self.reload_preferences();
        self.search.set_filter_order(self.ui.filter_order);
        self.picks = Picks::new(self.data.search_picks());
        self.search.set_picks(Arc::new(self.picks.clone()));
        if let Some(text) = self.data.setting(COMMAND_USAGE_SETTING) {
            self.command_usage = Arc::new(CommandUsage::from_setting(&text));
        }
        self.artist_pictures.set(self.ui.artist_pictures);
        self.apply_network(old_setup);
        self.refresh_history();
        self.publish_view(false);
        self.publish_lyrics();
        self.request_index();
        self.state_dirty = true;
    }

    fn run(&mut self, inputs: &Receiver<Input>) {
        self.publish_state();
        let mut waiting_for_resume = Vec::new();
        loop {
            let input = match self.wake_in() {
                Some(timeout) => inputs.recv_timeout(timeout),
                None => inputs.recv().map_err(|_| RecvTimeoutError::Disconnected),
            };
            let mut batch = match input {
                Ok(input) => vec![input],
                Err(RecvTimeoutError::Timeout) => Vec::new(),
                Err(RecvTimeoutError::Disconnected) => break,
            };
            batch.extend(inputs.try_iter());
            self.suspend_expired_copy();
            let mut quit = false;
            let mut synced = Vec::new();
            for input in batch {
                match input {
                    Input::Shutdown => quit = true,
                    Input::PositionVisible(visible) => {
                        if visible && !self.position_visible {
                            self.next_tick = Instant::now();
                        }
                        self.position_visible = visible;
                    }
                    Input::Request(request) => self.request(request),
                    Input::SeekFor(entry, change) => {
                        if self.shown_entry() == Some(entry) && self.external_session.is_none() {
                            self.request(Request::Command(Command::Seek(change)));
                        }
                    }
                    Input::Engine(event) => self.engine_event(event),
                    Input::PendingPlaySaved(root) => {
                        if let Some(worker) = self.history_worker.as_ref().filter(|worker| worker.root == root) {
                            let _ = worker.wake.try_send(());
                        }
                    }
                    Input::HistorySynced(revision, report) => self.history_synced(revision, report),
                    Input::MergeData(path, reply) => {
                        self.data.merge_from(expand_home(&path).to_path_buf(), self.input.clone(), Some(reply));
                    }
                    Input::DataMerged { report, reply, revision } => self.data_merged(report, reply, revision),
                    Input::SyncPlayback(done) if self.pending_resume.is_some() => waiting_for_resume.push(done),
                    Input::SyncPlayback(done) => {
                        self.engine.sync();
                        // Process the engine events queued by the sync before replying.
                        let _ = self.input.send(Input::PlaybackSynced(done));
                    }
                    Input::PlaybackSynced(done) => synced.push(done),
                    Input::StartupQueueReady(queue) => self.startup_queue_ready(queue),
                    Input::Library(message) => self.library(message),
                    Input::Peak(path, peak) => self.peaks.get_mut().insert(path, peak),
                    Input::Preloaded(cancel, wave) => {
                        if !cancel.load(std::sync::atomic::Ordering::Acquire)
                            && self.deferred_position().is_some()
                            && self.shown_entry() == Some(wave.entry)
                        {
                            self.send(Update::Waveform(wave));
                        }
                    }
                    // A request can finish before a skip but reach us after it.
                    // Check its token even when playback returns to the same entry.
                    Input::WaveformReady(cancel, wave) => {
                        if !cancel.load(std::sync::atomic::Ordering::Acquire)
                            && self.engine_active
                            && self.shown_entry() == Some(wave.entry)
                            && !self.streams.get_mut().get(&wave.entry).is_some_and(|source| source.saved_expired())
                        {
                            self.send(Update::Waveform(wave));
                        }
                    }
                    Input::LyricsFetched(done) => self.lyrics_fetched(&done),
                    Input::PlayingLyrics(id, lyrics) => {
                        self.reading_lyrics = false;
                        if self.lyrics.is_none() {
                            if lyrics.is_for(self.catalog.library()) {
                                self.playing_lyrics = Some((id, lyrics));
                            }
                            // Recheck the current track: it may have changed during the read.
                            self.publish_lyrics();
                            self.state_dirty = true;
                        }
                    }
                    Input::OfflineLyrics(reply) => {
                        if let Some(gate) = self.gate.as_ref().filter(|gate| gate.lyrics_allowed()) {
                            let _ = reply.send(super::offline_lyrics::Batch {
                                gate: gate.clone(),
                                cache_dir: self.cache_dir.clone(),
                                foreground: self.fetching_lyrics.clone(),
                            });
                        }
                    }
                    Input::CacheLyrics(track) => {
                        if let Some(online) = &mut self.online_lyrics {
                            online.forget(&track);
                        }
                        self.show_fetched_lyrics(track, self.cache_build.is_some());
                    }
                    Input::CacheBuilt(report) => {
                        // The build's thread has ended, or is about to: dropping it waits.
                        let plan = self.cache_build.take().and_then(|build| build.automatic.clone());
                        self.flush_lyric_changes();
                        if let Some(plan) = plan {
                            self.automatic.finished(&plan, Instant::now());
                            if let Some(error) = report.automatic_notice() {
                                self.notice(error);
                            }
                        } else {
                            self.notice(report.message());
                        }
                    }
                    #[cfg(test)]
                    Input::Panic(probe) => {
                        let _ = probe.send(self.jobs.clone());
                        panic!("a test asked for it");
                    }
                }
            }
            if self.pending_resume.is_none() {
                for done in waiting_for_resume.drain(..) {
                    let _ = self.input.send(Input::SyncPlayback(done));
                }
            }
            self.tick();
            self.publish_state();
            for done in synced {
                let _ = done.send(());
            }
            if quit {
                break;
            }
        }
    }

    // Publishing.

    fn send(&self, update: Update) {
        (self.publish)(update);
    }

    fn notice(&self, text: String) {
        self.send(Update::Event(PlayerEvent::Notice(text)));
    }

    fn error(&self, text: String) {
        self.send(Update::Event(PlayerEvent::Error(text)));
    }

    fn can_sync_to(&self, root: &Path) -> bool {
        root.is_absolute()
            && !root.components().any(|part| part == Component::ParentDir)
            && self.config.library.resolved_roots().iter().any(|folder| folder == root)
    }

    fn set_history_sync(&mut self, root: Option<PathBuf>, save: bool) {
        // Use the same outbox key when the user adds a trailing separator.
        // Never resolve symlinks or follow a missing mount to a different root.
        let root = root.map(|path| if save { path.components().collect() } else { path });
        let revision = self.history_revision.wrapping_add(1);
        let worker = if let Some(root) = root.as_deref() {
            if !self.can_sync_to(root) {
                self.notice(tr("card-choose").into());
                return;
            }
            let Some(folder) = root.to_str() else {
                self.error(tr("card-unicode").into());
                return;
            };
            if !save && let Some(worker) = self.history_worker.as_ref().filter(|worker| worker.root == folder) {
                let _ = worker.wake.try_send(());
                return;
            }
            let Some(path) = self.data.file() else {
                self.error(tr("card-writable").into());
                return;
            };
            let input = self.input.clone();
            let allow_empty = save && crate::history_sync::can_initialize_empty(self.catalog.library(), root);
            match Worker::start(folder.into(), path.to_path_buf(), allow_empty, move |report| {
                let _ = input.send(Input::HistorySynced(revision, report));
            }) {
                Ok(worker) => Some(worker),
                Err(error) => {
                    self.error(honeyamp_i18n::format("card-sync-start", &[("error", error.to_string().into())]));
                    return;
                }
            }
        } else {
            None
        };
        self.history_revision = revision;
        self.history_worker = worker;
        self.history_status = if root.is_some() { "card-checking" } else { "card-disabled" };
        self.history_problem = None;
        self.state_dirty = true;
        if save {
            let folder = self.history_worker.as_ref().map(|worker| worker.root.clone()).unwrap_or_default();
            self.save_setting(HISTORY_ROOT, folder);
            self.notice(if root.is_some() { tr("card-history-on") } else { tr("card-history-off") }.into());
        }
    }

    fn history_synced(&mut self, revision: u64, report: Report) {
        if report.imported > 0 {
            // A commit that raced a folder change still belongs to the local history.
            self.refresh_history();
            self.publish_view(false);
            self.request_index();
        }
        if revision != self.history_revision
            || (self.history_status == report.status && self.history_problem == report.problem)
        {
            return;
        }
        let recovering = self.history_problem.is_some();
        self.history_status = report.status;
        self.history_problem.clone_from(&report.problem);
        self.state_dirty = true;
        if let Some(error) = report.problem {
            self.notice(honeyamp_i18n::format("card-sync-error", &[("error", error.into())]));
        } else if recovering {
            self.notice(tr("card-resumed").into());
        }
    }

    fn refresh_history(&mut self) {
        for (album, at) in self.load_last_played() {
            self.last_played.entry(album).and_modify(|last| *last = (*last).max(at)).or_insert(at);
        }
        self.recent_for = None;
    }

    fn data_merged(
        &mut self,
        report: Result<crate::store::MergeReport, crate::store::StoreError>,
        reply: Option<super::userdata::MergeReply>,
        revision: u64,
    ) {
        let result = report
            .map(|report| {
                self.data.take_merged_data(revision);
                self.data.restore_lyric_choices(self.gate.as_ref());
                self.refresh_history();
                self.picks = Picks::new(self.data.search_picks());
                self.search.set_picks(Arc::new(self.picks.clone()));
                self.reload_preferences();
                self.search.set_filter_order(self.ui.filter_order);
                self.command_usage = Arc::new(
                    self.data
                        .setting(COMMAND_USAGE_SETTING)
                        .map(|text| CommandUsage::from_setting(&text))
                        .unwrap_or_default(),
                );
                self.state_dirty = true;
                self.publish_view(true);
                self.publish_lyrics();
                self.request_index();
                report.to_string()
            })
            .map_err(|error| format!("Could not merge user data: {error}"));
        match (reply, result) {
            (Some(reply), result) => {
                let _ = reply.send(result);
            }
            (None, Ok(notice)) => self.notice(notice),
            (None, Err(error)) => self.error(error),
        }
    }

    fn publish_state(&mut self) {
        if self.queue_dirty || self.preload_dirty {
            self.preload_dirty = false;
            self.schedule_preload();
        }
        if self.queue_dirty {
            let shown = self.shown_index();
            self.queue_view = Arc::new(self.queue_view.updated(&self.queue, &self.catalog, shown));
            let mut up_next: Vec<EntryId> = Vec::new();
            if let Some(current) = self.queue.current_index().filter(|&current| Some(current) != shown) {
                // The engine has started it, but it is not heard yet: it is still to come.
                up_next.extend(self.queue.entry_id(current));
            }
            up_next.extend(self.queue.successors(self.repeat).filter_map(|index| self.queue.entry_id(index)));
            self.next_lyrics_dirty |= self.up_next.first() != up_next.first();
            self.up_next = Arc::new(up_next);
            self.queue_dirty = false;
            self.state_dirty = true;
        }
        // Queue edits can replace the next song without touching the current lyrics.
        // Look up only the final choice after all pending commands have run.
        if self.next_lyrics_dirty {
            self.next_lyrics_dirty = false;
            self.want_next_lyrics();
        }
        self.store_progress(self.current_progress());
        if !self.state_dirty {
            return;
        }
        self.state_dirty = false;
        self.update_recent();
        let state = self.build_state();
        self.fetching_lyrics.store(state.lyrics_fetching, std::sync::atomic::Ordering::Release);
        if matches!(state.playback, Playback::Paused | Playback::Playing) {
            self.report_stream(if state.playback == Playback::Paused {
                StreamPhase::Paused
            } else {
                StreamPhase::Resumed
            });
        }
        if self.published.as_deref() != Some(&state) {
            let state = Arc::new(state);
            self.published = Some(state.clone());
            self.send(Update::State(state));
        }
    }

    fn build_state(&self) -> PlayerState {
        let current = self.shown_index();
        let now_playing = current.and_then(|index| self.now_playing(index));
        let lyrics_fetching = !self.forced_instrumental
            && now_playing.as_ref().is_some_and(|now| {
                (self.lyrics.is_none() && self.reading_lyrics)
                    || self.online_lyrics.as_ref().is_some_and(|online| online.is_asking(&now.track))
            });
        PlayerState {
            speed: self.engine.speed(),
            device: self.output_device.clone(),
            external_session: self.external_session,
            playing_library: (!self.playing_library.is_empty()).then(|| self.playing_library.clone()),
            setup: self.setup_status,
            playback: self.playback(),
            now_playing,
            lyrics_fetching,
            lyrics_local_only: self.lyrics_local_only && !self.forced_instrumental,
            position: self.position().unwrap_or_default(),
            volume: self.volume,
            muted: self.muted,
            paused_at_zero_volume: self.paused_at_zero_volume,
            shuffle: self.queue.shuffle(),
            upcoming_count: self.queue.upcoming().count(),
            repeat: self.repeat,
            queue: self.queue_view.clone(),
            up_next: self.up_next.clone(),
            can_advance: current.is_some()
                || !self.up_next.is_empty()
                || match self.queue_end() {
                    QueueEndPolicy::Stop => false,
                    QueueEndPolicy::NextAlbum => self.order_view.albums().next().is_some(),
                    QueueEndPolicy::RandomAlbum => !self.catalog.albums().is_empty(),
                },
            gain: current.map(|index| {
                let (loudness, mode) = self.gain_of(index);
                GainInfo { mode, db: loudness.db, missing_tags: loudness.missing }
            }),
            output: OutputDelayInfo {
                device: self.output_device.as_ref().map(|d| d.name.clone()),
                reported: self.reported_latency,
                correction_ms: self.delay_correction_ms,
                setting: self.config.playback.output_delay,
                delay: self.presentation_delay(),
            },
            view: self.view.name.clone(),
            ui: self.ui,
            browse: self.browse.clone(),
            command_usage: self.command_usage.clone(),
            library_folders: self.config.library.roots.len(),
            library_roots: self.config.library.resolved_roots(),
            history_sync: super::HistorySync {
                root: self.history_worker.as_ref().map(|worker| PathBuf::from(&worker.root)),
                status: tr(self.history_status).into(),
                problem: self.history_problem.clone(),
            },
        }
    }

    /// Hands the search thread the recent listening when what it is built from changed:
    /// the playing track, then the albums last played, the most recent first.
    fn update_recent(&mut self) {
        let shown = self.shown_index().and_then(|index| self.queue.track(index)).map(|track| track.key.clone());
        let basis = (shown, self.plays, self.catalog.library().generation());
        if self.recent_for.as_ref() == Some(&basis) {
            return;
        }
        let library = self.catalog.library();
        let mut hits: Vec<SearchHit> = Vec::with_capacity(search::LIMIT + 1);
        if let Some((_, track)) = basis.0.as_deref().and_then(|key| self.catalog.track_by_text(key))
            && let Some(album) = library.album(track.album)
        {
            hits.push(search::track_hit(track, album));
        }
        let mut played: Vec<(&AlbumKey, &SystemTime)> = self.last_played.iter().collect();
        played.sort_unstable_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
        hits.extend(
            played
                .into_iter()
                .filter_map(|(key, _)| library.album(self.catalog.album(*key)?))
                .take(search::LIMIT)
                .map(search::album_hit),
        );
        self.search.set_recent(hits);
        self.recent_for = Some(basis);
    }

    fn playback(&self) -> Playback {
        if !self.engine_active {
            return if self.deferred_position().is_some() { Playback::Paused } else { Playback::Stopped };
        }
        match self.engine.state() {
            PlaybackState::Paused => Playback::Paused,
            PlaybackState::Playing => Playback::Playing,
            // Between a start and the engine taking it up.
            PlaybackState::Stopped if self.start_paused => Playback::Paused,
            PlaybackState::Stopped => Playback::Playing,
        }
    }

    fn now_playing(&self, index: usize) -> Option<NowPlaying> {
        let queued = self.queue.track(index)?;
        let entry = self.queue.entry_id(index)?;
        let library = self.catalog.library();
        if let Some(item) = &queued.remote {
            return Some(NowPlaying {
                remote: queued.remote.clone(),
                entry,
                track: item.key(),
                album: item.album_key(),
                title: item.title.clone(),
                artist: item.artist.clone(),
                album_title: item.album.clone(),
                album_artist: item.album_artist.as_ref().unwrap_or(&item.artist).clone(),
                year: item.year,
                disc: item.disc.unwrap_or(1),
                number: item.number,
                genres: item.genre.as_slice().to_vec(),
                format: self
                    .listening
                    .as_ref()
                    .filter(|l| l.entry() == entry)
                    .and_then(|l| l.stream.as_ref())
                    .map(|run| run.format.clone())
                    .unwrap_or_default(),
                duration: Some(Duration::from_millis(item.duration_ms)),
                cover_colour: None,
                path: PathBuf::new(),
            });
        }
        let (id, track) = self.catalog.queued(queued)?;
        let album = library.album(track.album)?;
        Some(NowPlaying {
            remote: None,
            entry,
            track: track.key,
            album: album.key,
            title: track.title.clone(),
            artist: track.artist.clone(),
            album_title: album.title.clone(),
            album_artist: album.artist.clone(),
            year: album.year,
            disc: track.disc,
            number: track.number,
            genres: track.genres.iter().filter_map(|&genre| library.genre(genre)).map(str::to_string).collect(),
            format: track.audio.to_string(),
            duration: (track.duration_ms > 0).then(|| Duration::from_millis(u64::from(track.duration_ms))),
            cover_colour: album.cover.as_ref().and_then(|cover| cover.colour),
            path: library.track_path(id).unwrap_or_else(|| queued.path.clone()),
        })
    }

    /// Arranges the current view and publishes it. `user` says the user (or the library)
    /// changed what the view holds, which also renews the order the queue continues in;
    /// a re-sort by a new play does not.
    fn publish_view(&mut self, user: bool) {
        self.view = arrange_tab(&mut self.tabs, &self.config, self.view_index, self.catalog.clone(), &self.last_played);
        if user {
            self.order_view = self.view.clone();
        }
        self.send(Update::View(self.view.clone()));
        self.search.set_view(self.view.clone());
        self.state_dirty = true;
    }

    fn publish_lyrics(&mut self) {
        let (local_only, forced) = self
            .shown_index()
            .and_then(|index| self.queue.track(index))
            .map(|track| self.data.lyrics_preference(&track.key))
            .unwrap_or_default();
        if self.lyrics_local_only != local_only || self.forced_instrumental != forced {
            self.forced_instrumental = forced;
            self.lyrics_local_only = local_only;
            self.state_dirty = true;
        }
        let lyrics = self.current_lyrics().map(Arc::new);
        self.synced_track = lyrics.as_ref().filter(|lyrics| lyrics.is_synced()).map(|lyrics| lyrics.track);
        self.send(Update::Lyrics(lyrics));
        self.next_lyrics_dirty = true;
    }

    // Playback and source selection can both precede the full library's lyrics index.
    fn lyrics_store_for<'a>(
        indexed: Option<&'a LyricsStore>,
        playing: Option<&'a (honeyamp_library::TrackId, LyricsStore)>,
        library: &Library,
        id: honeyamp_library::TrackId,
    ) -> Option<&'a LyricsStore> {
        indexed.or_else(|| playing.filter(|(read, store)| *read == id && store.is_for(library)).map(|(_, store)| store))
    }

    /// Show local lyrics while looking for a richer Lyricsfile.
    fn current_lyrics(&mut self) -> Option<CurrentLyrics> {
        let index = self.shown_index()?;
        let entry = self.queue.entry_id(index)?;
        let queued = self.queue.track(index)?;
        let synced_only = self.config.playback.synced_lyrics_only;
        if self.forced_instrumental {
            return Some(CurrentLyrics::instrumental(entry, queued.key.parse().ok()?));
        }
        if let Some(remote) = &queued.remote {
            if self.lyrics_local_only || !self.stream_enabled(remote) {
                return None;
            }
            let key = remote.key();
            let cached = if remote.offline_only() {
                // Both copies use the same recording key. Playing from Offline
                // only reads the cache, even when the network is available.
                if let Some(online) = &mut self.online_lyrics {
                    online.cached(&key)
                } else {
                    LyricsCache::new(&self.cache_dir).read(&key).map(Arc::new)
                }
            } else {
                if !self.gate.as_ref()?.lyrics_allowed() {
                    return None;
                }
                let online = self.online_lyrics.as_mut()?;
                online.want(key, || LyricsQuery::for_stream(remote), Urgency::Now);
                self.state_dirty = true;
                online.cached(&key)
            }?;
            let offset = self.data.lyric_offset(&key.to_string());
            return CurrentLyrics::online(entry, key, &cached.found, offset, None, self.ui.lyrics_sync, synced_only);
        }
        let (id, track) = self.catalog.queued(queued)?;
        let key = track.key;
        let library = self.catalog.library();
        let store = Self::lyrics_store_for(self.lyrics.as_ref(), self.playing_lyrics.as_ref(), library, id);
        let lyrics = if let Some(store) = store {
            store.get(library, id).ok()?
        } else if track.lyrics.is_none() && track.embedded_lyrics == honeyamp_library::EmbeddedLyrics::None {
            None
        } else {
            if !self.reading_lyrics {
                let input = self.input.clone();
                let library = library.clone();
                self.reading_lyrics = std::thread::Builder::new()
                    .name("ha-playing-lyrics".into())
                    .spawn(move || {
                        let _ = input.send(Input::PlayingLyrics(id, LyricsStore::for_track(&library, id)));
                    })
                    .is_ok();
                self.state_dirty = true;
            }
            return None;
        };
        let lyrics = lyrics.filter(|lines| !synced_only || lines.is_synced());
        let offset = self.data.lyric_offset(&key.to_string());
        if !self.lyrics_local_only {
            let cached = if let Some(online) = self.online_lyrics.as_mut() {
                online.want(key, || Some(LyricsQuery::for_track(library, track)), Urgency::Now);
                self.state_dirty = true;
                online.cached(&key)
            } else {
                LyricsCache::new(&self.cache_dir).read(&key).map(Arc::new)
            };
            if let Some(answer) = cached
                && let Some(display) = CurrentLyrics::online(
                    entry,
                    key,
                    &answer.found,
                    offset,
                    lyrics.as_ref().map(|l| l.is_synced()),
                    self.ui.lyrics_sync,
                    synced_only,
                )
            {
                return Some(display);
            }
        }
        lyrics.map(|lines| {
            let offset = if lines.is_synced() { offset } else { 0 };
            CurrentLyrics::new(entry, key, &lines, offset, self.lyrics_local_only)
        })
    }

    /// Asks LRCLIB ahead for the next track in automatic mode.
    fn want_next_lyrics(&mut self) {
        let Some(index) = self.shown_index().and_then(|shown| {
            let current = self.queue.current_index()?;
            if current == shown { self.queue.successors(self.repeat).next() } else { Some(current) }
        }) else {
            return;
        };
        let Some(queued) = self.queue.track(index) else { return };
        let Some((_, track)) = self.catalog.queued(queued) else { return };
        let key = track.key;
        if self.lyrics.is_none() || self.data.lyrics_preference(&queued.key) != (false, false) {
            return;
        }
        if let Some(online) = self.online_lyrics.as_mut() {
            online.want(key, || Some(LyricsQuery::for_track(self.catalog.library(), track)), Urgency::Soon);
        }
    }

    /// What LRCLIB is asked for a track.
    fn lyrics_query(&self, id: honeyamp_library::TrackId) -> Option<LyricsQuery> {
        let library = self.catalog.library();
        Some(LyricsQuery::for_track(library, library.track(id)?))
    }

    /// `lyrics-fetch`: asks LRCLIB again for the playing track, whatever the cache holds.
    fn fetch_current_lyrics(&mut self) {
        if self.external_session.is_some() {
            let Some(song) = &self.external_lyrics else {
                self.notice(tr("player-lyrics-device").into());
                return;
            };
            let (local_only, forced) = self.data.lyrics_preference(&song.key.to_string());
            if forced || local_only {
                self.notice(tr(if forced { "app-instrumental" } else { "player-lyrics-local" }).into());
                return;
            }
            self.refetch_lyrics(song.key, song.query.clone());
            self.publish_external_lyrics(false);
            return;
        }
        let Some(index) = self.shown_index() else {
            self.notice(tr("player-lyrics-stopped").into());
            return;
        };
        let Some(queued) = self.queue.track(index) else { return };
        if self.forced_instrumental {
            self.notice(tr("app-instrumental").into());
            return;
        }
        let (key, query) = if let Some(remote) = &queued.remote {
            if self.lyrics_local_only || !self.stream_enabled(remote) {
                self.notice(
                    tr(if self.lyrics_local_only { "player-lyrics-local" } else { "plugins-stream-unavailable" })
                        .into(),
                );
                return;
            }
            (remote.key(), LyricsQuery::for_stream(remote))
        } else {
            let Some((id, track)) = self.catalog.queued(queued) else { return };
            if self.lyrics_local_only {
                self.notice(tr("player-lyrics-local").into());
                return;
            }
            (track.key, self.lyrics_query(id))
        };
        self.refetch_lyrics(key, query);
    }

    fn refetch_lyrics(&mut self, key: TrackKey, query: Option<LyricsQuery>) {
        let Some(query) = query else {
            self.notice(tr("player-lyrics-missing-tags").into());
            return;
        };
        if self.online_lyrics.as_mut().is_some_and(|online| online.refetch(key, query)) {
            self.notice(tr("player-lyrics-fetch").into());
        } else {
            self.notice(tr("player-lyrics-offline").into());
        }
    }

    /// `lyrics-fetch album`: asks LRCLIB for tracks without local synced lyrics.
    fn fetch_album_lyrics(&mut self, album: AlbumKey) {
        let library = self.catalog.library().clone();
        let Some(id) = self.catalog.album(album) else { return };
        let Some(model) = library.album(id) else { return };
        let title = model.title.clone();
        let tracks: Vec<(TrackKey, LyricsQuery)> = model
            .track_ids()
            .filter(|track_id| needs_synced_lyrics(self.lyrics.as_ref(), &library, *track_id))
            .filter_map(|track_id| Some((library.track(track_id)?.key, self.lyrics_query(track_id)?)))
            .collect();
        let Some(online) = self.online_lyrics.as_mut() else { return };
        match online.fetch_album(title.clone(), tracks) {
            None => self.notice(tr("player-lyrics-offline").into()),
            Some(0) => self.notice(honeyamp_i18n::format("player-lyrics-complete", &[("title", title.into())])),
            Some(count) => self.notice(honeyamp_i18n::format(
                "player-lyrics-album",
                &[("title", title.into()), ("count", count.into()), ("text", crate::task::count(count as u64).into())],
            )),
        }
    }

    fn publish_external_lyrics(&mut self, lookup: bool) {
        let (Some(session), Some(song)) = (self.external_session, &mut self.external_lyrics) else { return };
        let track = song.key;
        let key = track.to_string();
        let (local_only, forced) = self.data.lyrics_preference(&key);
        let mut fetching = false;
        let lyrics = if forced {
            Some(CurrentLyrics::instrumental(EntryId(session), track))
        } else if !local_only
            && self.gate.as_ref().is_some_and(Gate::lyrics_allowed)
            && let Some(online) = self.online_lyrics.as_mut()
        {
            if lookup {
                online.want(track, || song.query.clone(), Urgency::Now);
            }
            fetching = online.is_asking(&track);
            online.cached(&track).and_then(|cached| {
                CurrentLyrics::online(
                    EntryId(session),
                    track,
                    &cached.found,
                    self.data.lyric_offset(&key),
                    None,
                    self.ui.lyrics_sync,
                    self.config.playback.synced_lyrics_only,
                )
            })
        } else {
            None
        };
        song.synced = lyrics.as_ref().is_some_and(CurrentLyrics::is_synced);
        self.send(Update::ExternalLyrics(Arc::new(super::ExternalLyrics {
            session,
            track,
            lyrics: lyrics.map(Arc::new),
            fetching,
            local_only: local_only && !forced,
        })));
    }

    /// LRCLIB answered for a track: the lyrics shown change when it is the one playing.
    fn lyrics_fetched(&mut self, done: &LyricsDone) {
        let Some(online) = self.online_lyrics.as_mut() else { return };
        let album = online.album_request(done);
        let notice = online.done(done);
        if self.external_lyrics.as_ref().is_some_and(|song| song.key == done.track) {
            self.publish_external_lyrics(false);
        }
        self.state_dirty = true;
        if done.synced.is_some() {
            self.show_fetched_lyrics(done.track, album);
        }
        if let Some(text) = notice {
            self.flush_lyric_changes();
            self.notice(text);
        }
    }

    fn show_fetched_lyrics(&mut self, track: TrackKey, bulk: bool) {
        let shown = self.shown_index().and_then(|index| self.queue.track(index)).and_then(|queued| {
            queued.remote.as_ref().map(|r| r.key()).or_else(|| self.catalog.queued(queued).map(|(_, t)| t.key))
        });
        if shown == Some(track) {
            self.publish_lyrics();
        }
        self.lyric_change(track, bulk && shown != Some(track));
    }

    fn lyric_change(&mut self, track: TrackKey, batch: bool) {
        if self.lyrics.is_none() || self.catalog.track(track).is_none() {
            return;
        }
        self.pending_lyrics.insert(track);
        if batch {
            self.lyrics_due.get_or_insert_with(|| Instant::now() + LYRIC_BATCH_INTERVAL);
        } else {
            self.flush_lyric_changes();
        }
    }

    fn flush_lyric_changes(&mut self) {
        self.lyrics_due = None;
        if self.pending_lyrics.is_empty() {
            return;
        }
        let changes =
            self.pending_lyrics.drain().map(|key| (key, self.data.lyrics_preference(&key.to_string()))).collect();
        self.job(LibraryJob::UpdateLyrics(changes));
    }

    /// Takes up the `network` setting: everything that fetches follows it at once.
    fn apply_network(&mut self, previous_setup: Option<crate::store::SetupStatus>) {
        let enabled = self.ui.network && preferences::setup_allows_network(self.profile.as_ref(), self.setup_status);
        let changed = self.network.is_on() != enabled;
        let permissions_changed = previous_setup != self.setup_status;
        self.network.set(enabled);
        self.refresh_automatic_caches();
        self.queue_dirty |= changed;
        self.state_dirty |= permissions_changed;
        if changed
            && self.engine_active
            && self.queue.tracks().any(|t| t.remote.as_ref().is_some_and(|r| !r.offline_only()))
        {
            self.refresh_streams(!enabled);
        }
        if permissions_changed || (changed && self.online_lyrics.is_some()) {
            if let Some(online) = self.online_lyrics.as_mut() {
                online.network_changed();
            }
            if enabled || permissions_changed {
                self.publish_lyrics();
            }
            self.publish_external_lyrics(true);
        }
    }

    // What is shown.

    /// The index of the track shown as playing: the queue's current one, or while the
    /// engine's newest track is not heard yet, the one still heard.
    fn shown_index(&self) -> Option<usize> {
        self.pending_start
            .as_ref()
            .and_then(|pending| pending.shown)
            .and_then(|shown| self.queue.index_of(shown))
            .or_else(|| self.queue.current_index())
    }

    fn shown_entry(&self) -> Option<EntryId> {
        self.shown_index().and_then(|index| self.queue.entry_id(index))
    }

    // Time.

    /// How long until the loop must wake without input: the next position tick while
    /// playing, the next session save while anything changed, a start that is overdue,
    /// a session that waits to be restored.
    fn wake_in(&self) -> Option<Duration> {
        let now = Instant::now();
        let mut wake: Option<Instant> = None;
        let mut at = |instant: Instant| wake = Some(wake.map_or(instant, |earlier| earlier.min(instant)));
        if self.pending_start.is_some() || (self.engine_active && self.engine.state() == PlaybackState::Playing) {
            at(self.next_tick);
        }
        if self.session_dirty {
            at(self.next_save);
        }
        if let Some(deadline) = self.start_deadline {
            at(deadline);
        }
        if let Some(deadline) = self.next_settings_try {
            at(deadline);
        }
        if let Some(deadline) = self.lyrics_due {
            at(deadline);
        }
        if self.cache_build.is_none()
            && let Some(deadline) = self.automatic.due()
        {
            at(deadline);
        }
        if let Some((retry, _)) = self.restore.as_ref().and_then(Restore::retry) {
            at(retry);
        }
        wake.map(|at| at.saturating_duration_since(now))
    }

    fn tick(&mut self) {
        self.switch_when_heard();
        // The engine's state can settle after the event that announced the change.
        if self.published.as_ref().is_some_and(|state| state.playback != self.playback()) {
            self.state_dirty = true;
        }
        let now = Instant::now();
        if now >= self.next_tick {
            if self.engine_active && self.engine.state() == PlaybackState::Playing {
                self.follow_position();
                self.follow_output_latency();
                if let Some(listen) = &self.listening
                    && listen.stream.is_some()
                    && self.shown_entry() == Some(listen.entry())
                    && let Some(source) = self.streams.borrow().get(&listen.entry())
                    && let Some(waveform) =
                        source.waveform(listen.entry(), self.config.network.stream_analysis, &self.input)
                {
                    self.send(Update::Waveform(Arc::new(waveform)));
                }
            }
            self.next_tick = now + self.position_interval();
        }
        if let Some(deadline) = self.start_deadline
            && now >= deadline
        {
            self.start_deadline = None;
            if self.engine_active && self.awaiting_start.is_some() {
                self.error("playback did not start: the audio output took no sound in time".to_string());
                self.stop_engine();
                self.queue_changed();
            }
        }
        if self.next_settings_try.is_some_and(|deadline| now >= deadline) {
            self.retry_settings(now);
        }
        if self.lyrics_due.is_some_and(|deadline| now >= deadline) {
            self.flush_lyric_changes();
        }
        if self.cache_build.is_none()
            && let Some(plan) = self.automatic.take(now)
            && !self.catalog.albums().is_empty()
        {
            self.start_cache_build(crate::command::CacheBuildAction::Start, Some(plan));
        }
        if let Some((at, scanning)) = self.restore.as_ref().and_then(Restore::retry)
            && now >= at
        {
            self.restore_session(scanning);
        }
        if self.session_dirty && now >= self.next_save {
            self.save_session();
        }
    }

    fn progress(&self, id: honeyamp_audio::TrackId, position: Duration) -> super::PlaybackProgress {
        let entry = entry_of(&id);
        let listen = self.listening.as_ref().filter(|l| l.id == id);
        super::PlaybackProgress { entry, position, listen: listen.map(|l| (l.listen.id, l.listen.heard())) }
    }

    /// Reads the engine's position: counts heard time and publishes the position.
    fn follow_position(&mut self) {
        let Some(position) = self.engine.position() else { return };
        let entry = entry_of(&position.id);
        let time = position.time();
        // The renderer can advance before TrackStarted reaches us. Publish that position with its listen.
        let Some(listening) = self.listening.as_mut().filter(|l| l.id == position.id) else { return };
        listening.listen.reached(time);
        self.report_stream(StreamPhase::Started);
        self.count_play();
        if self.shown_entry() == Some(entry) && self.last_position != Some((entry, time)) {
            self.last_position = Some((entry, time));
            self.session_dirty = true;
            self.store_progress(Some(self.progress(position.id, time)));
            if self.position_updates {
                self.send(Update::Position { entry, position: time });
            }
        }
    }

    /// The position in the track shown as playing, when the engine plays it.
    fn deferred_position(&self) -> Option<Duration> {
        self.deferred_start.filter(|(entry, _)| Some(*entry) == self.shown_entry()).map(|(_, at)| at)
    }

    fn current_progress(&self) -> Option<super::PlaybackProgress> {
        let entry = self.shown_entry()?;
        let position = if self.engine_active {
            if let Some(position) = self.engine.position().filter(|p| entry_of(&p.id) == entry) {
                return Some(self.progress(position.id, position.time()));
            }
            self.start_position.filter(|(start, _)| *start == entry)?.1
        } else {
            self.deferred_position()?
        };
        Some(super::PlaybackProgress { entry, position, listen: None })
    }

    fn position(&self) -> Option<Duration> {
        self.current_progress().map(|progress| progress.position)
    }

    // The engine.

    fn stream_enabled(&self, item: &crate::net::playback::Remote) -> bool {
        self.gate.as_ref().is_some_and(|gate| item.offline_only() || gate.is_on())
            && self
                .stream_grants
                .as_ref()
                .is_none_or(|grants| grants.get(&item.provider).is_some_and(|g| g.allows(item)))
    }

    fn schedule_preload(&mut self) {
        let deferred = self.deferred_start.filter(|(entry, _)| Some(*entry) == self.shown_entry());
        // A paused online album can have a local waveform even before
        // the listener presses Play or allows speculative downloads.
        let waveform = deferred.and_then(|(entry, _)| {
            let item = self.queue.current()?.remote.as_ref()?;
            self.stream_enabled(item).then(|| (item.clone(), entry))
        });

        let network = &self.config.network;
        let jobs = if self.preload_requested
            && network.audio_cache_gib > 0
            && self.network.is_on()
            && (self.engine_active || deferred.is_some())
            && waveform.as_ref().is_none_or(|(item, _)| !item.offline_only())
        {
            super::preload::plan(&self.queue, self.repeat, !self.engine_active, network, |item| {
                self.stream_enabled(item)
            })
        } else {
            Vec::new()
        };
        self.preload.schedule(jobs, waveform, self.gate.clone(), &self.input);
    }

    fn refresh_streams(&mut self, revoked: bool) {
        self.queue_dirty = true;
        if !self.engine_active {
            return;
        }
        if self.queue.current().and_then(|t| t.remote.as_ref()).is_some_and(|item| !self.stream_enabled(item)) {
            self.suspend_stream();
        } else if revoked {
            // Discard decoded audio for a revoked successor, even if it is already in the output ring.
            let position = self.position().unwrap_or_default();
            self.carried = self.listening.take();
            self.failed.clear();
            self.start_playback(position, self.is_paused());
        } else {
            self.sync_engine();
        }
    }

    fn engine_id(&self, entry: EntryId) -> honeyamp_audio::TrackId {
        honeyamp_audio::TrackId(entry.0 | self.repeat_bit | (self.start_generation << START_SHIFT))
    }

    fn current_engine_id(&self) -> Option<honeyamp_audio::TrackId> {
        let entry = self.queue.entry_id(self.queue.current_index()?)?;
        Some(self.engine_id(entry))
    }

    fn engine_track(&self, index: usize) -> Option<honeyamp_audio::Track> {
        let track = self.queue.track(index)?;
        let entry = self.queue.entry_id(index)?;
        let stream: Option<Arc<dyn honeyamp_audio::StreamSource>> = if let Some(item) = &track.remote {
            if !self.stream_enabled(item) {
                return None;
            }
            Some(self.streams.borrow_mut().entry(entry).or_insert_with(|| item.source(self.gate.clone())).clone())
        } else {
            None
        };
        let (loudness, _) = self.gain_of(index);
        Some(honeyamp_audio::Track {
            id: self.engine_id(entry),
            path: track.path.clone(),
            stream,
            gain: loudness.linear,
        })
    }

    /// The gain of the queue entry at `index`: as decided before for the entry, unless what
    /// it was decided from changed ([`Core::gains`]).
    fn gain_of(&self, index: usize) -> (honeyamp_audio::loudness::Loudness, GainMode) {
        let playback = &self.config.playback;
        let mode = self.queue.gain_mode(index, playback.gain).unwrap_or(GainMode::Off);
        let queued = self.queue.track(index);
        let found = queued.and_then(|track| self.catalog.queued(track));
        let basis = GainBasis {
            mode,
            tags: found.map(|(_, track)| track.loudness),
            preamp_db: playback.preamp_db,
            r128_offset_db: playback.r128_offset_db,
            prevent_clipping: playback.prevent_clipping,
            max_gain_without_peak_db: playback.max_gain_without_peak_db,
        };
        let entry = self.queue.entry_id(index);
        if let Some(decided) = entry.and_then(|entry| self.gains.borrow().get(&entry).copied())
            && decided.basis == basis
        {
            return (decided.loudness, mode);
        }
        let loudness = loudness::resolve(basis.tags.as_ref(), mode, playback, |scope| {
            let Some(queued) = queued else { return MeasuredPeaks::default() };
            let library = self.catalog.library();
            let album: Vec<PathBuf> = match (scope, found) {
                (super::loudness::PeakScope::Album, Some((_, track))) => library
                    .album(track.album)
                    .map(|album| album.track_ids().filter_map(|id| library.track_path(id)).collect())
                    .unwrap_or_default(),
                _ => Vec::new(),
            };
            self.peaks.borrow_mut().measured(scope, &queued.path, album.iter().map(PathBuf::as_path))
        });
        if let Some(entry) = entry {
            self.gains.borrow_mut().insert(entry, DecidedGain { basis, loudness });
        }
        (loudness, mode)
    }

    /// Hands the engine the queue's current track and the ones to come, starting
    /// `position` into the current one.
    fn start_current(&mut self, position: Duration, paused: bool) {
        self.preload_requested = true;
        self.failed.clear();
        self.start_playback(position, paused);
    }

    fn start_playback(&mut self, position: Duration, paused: bool) {
        // A decoder failure can advance the queue without a user request.
        let paused = paused || self.external_session.is_some();
        self.close_stream(StreamPhase::Stopped);
        let Some(index) = self.queue.current_index() else {
            self.stop_engine();
            return;
        };
        // A deferred start replaces the previous track too, even without a new decoder.
        self.start_generation = (self.start_generation + 1) & START_GENERATIONS;
        // A new connection to a sequential stream always starts at byte zero.
        let position = if self.sequential() { Duration::ZERO } else { position };
        let entry = self.queue.entry_id(index);
        let track = self.queue.track(index);
        // A warm catalog can name a whole queue on a disconnected drive.
        // Opening it would skip every entry on decoder errors and save the end.
        let offline = track.is_some_and(|t| t.remote.is_none() && !self.catalog.is_reachable(&t.path))
            && (paused || self.deferred_position().is_some());
        if offline || track.and_then(|t| t.remote.as_ref()).is_some_and(|item| paused || !self.stream_enabled(item)) {
            self.stop_engine();
            self.deferred_start = entry.map(|e| (e, position));
            self.queue_changed();
            self.publish_lyrics();
            if offline {
                self.notice(tr("player-saved-tracks-unavailable").into());
            } else if !paused {
                self.error(
                    tr(if self.network.is_on() { "plugins-stream-unavailable" } else { "plugins-source-offline" })
                        .into(),
                );
            }
            return;
        }
        self.deferred_start = None;
        // A manual selection is shown immediately, even while the next decoder opens.
        self.waveforms.cancel();
        self.streams.get_mut().clear();
        let gains = self.gains.get_mut();
        if !self.engine_active {
            // A new playback run, including replay of an existing queue, gets fresh gains.
            gains.clear();
        } else if position.is_zero()
            && let Some(entry) = entry
            && gains.get(&entry).is_some_and(|gain| {
                matches!(gain.loudness.source, LoudnessSource::R128Track | LoudnessSource::ReplayGainTrack)
            })
        {
            // A track-level restart can use what its waveform has measured. Keep the
            // album decisions shared by the entries of an album already playing.
            gains.remove(&entry);
        }
        self.repeat_bit = 0;
        self.pending_seek = None;
        self.awaiting_start = entry;
        let tracks: Vec<_> = self.engine_track(index).into_iter().chain(self.engine_upcoming()).collect();
        self.current_gain = entry.zip(tracks.first().map(|track| track.gain));
        self.start_position = entry.map(|entry| (entry, position));
        self.pending_start = None;
        self.heard_since_start = false;
        self.start_paused = paused;
        // A paused start may legitimately wait for an output; a playing one must begin.
        self.start_deadline = (!paused).then(|| Instant::now() + self.start_timeout);
        self.engine.play_from(tracks, position, paused);
        self.engine_active = true;
        self.queue_changed();
        // The track is shown from now on: its lyrics go out before it does, so that the
        // interface knows at once whether it has any.
        self.publish_lyrics();
    }

    /// A decoder can still have packets after its last read. Retire that audio
    /// on the next position tick, or before handling Play on a paused track.
    fn suspend_expired_copy(&mut self) {
        if self.engine_active
            && !self.streams.get_mut().is_empty()
            && let Some(entry) = self.shown_entry()
            && self.streams.get_mut().get(&entry).is_some_and(|source| source.saved_expired())
        {
            self.suspend_stream();
        }
    }

    fn suspend_stream(&mut self) {
        let saved = self.shown_entry().zip(if self.sequential() { Some(Duration::ZERO) } else { self.position() });
        self.stop_engine();
        self.deferred_start = saved;
        self.session_dirty = true;
    }

    fn stop_engine(&mut self) {
        // A saved position must not survive Stop, even if the queue stays intact.
        self.session_dirty |= self.engine_active || self.deferred_start.is_some();
        self.preload.cancel();
        self.waveforms.cancel();
        self.close_stream(StreamPhase::Stopped);
        self.deferred_start = None;
        self.streams.get_mut().clear();
        if self.engine_active {
            self.engine.stop();
            self.engine_active = false;
        }
        self.pending_start = None;
        self.awaiting_start = None;
        self.start_deadline = None;
        self.state_dirty = true;
        self.queue_dirty = true;
    }

    fn is_paused(&self) -> bool {
        self.playback() == Playback::Paused
    }

    // In repeat mode prepare one successor and replenish it on TrackStarted.
    // This also bounds the lookahead when the queue consists of one entry.
    fn engine_upcoming(&self) -> impl Iterator<Item = honeyamp_audio::Track> + '_ {
        let limit = match self.repeat {
            Repeat::Off => self.queue.len(),
            // Wait for TrackStarted to avoid preopening the same file twice
            // if it fails around the time the current track starts.
            _ if self.awaiting_start.is_some() => 0,
            _ => 1,
        };
        self.queue
            .successors(self.repeat)
            .filter_map(|index| {
                let mut track = self.engine_track(index)?;
                if self.failed.contains(&entry_of(&track.id)) {
                    return None;
                }
                if Some(index) == self.queue.current_index() {
                    track.id.0 ^= REPEAT_BIT;
                }
                Some(track)
            })
            .take(limit)
    }

    /// Keeps the engine's upcoming tracks equal to the queue's, with fresh gains, and
    /// adjusts the current track's gain when what the queue holds changed it. The queue's
    /// current track is the one the engine plays, so its upcoming tracks are the engine's.
    fn sync_engine(&mut self) {
        self.queue_changed();
        if !self.engine_active {
            return;
        }
        self.engine.set_upcoming(self.engine_upcoming().collect());
        if let Some(index) = self.queue.current_index()
            && let Some(track) = self.engine_track(index)
        {
            let entry = entry_of(&track.id);
            if self.current_gain != Some((entry, track.gain)) {
                self.engine.set_gain(track.id, track.gain);
                self.current_gain = Some((entry, track.gain));
            }
        }
    }

    fn queue_changed(&mut self) {
        if !self.queue.is_empty() {
            self.restore = None;
        }
        self.queue_dirty = true;
        self.session_dirty = true;
        if self.session_queue.as_ref().is_some_and(|saved| saved.entries.len() != self.queue.len()) {
            self.session_queue = None;
        }
        // Forget the gains of entries that left the queue, now and then rather than at
        // every change.
        let gains = self.gains.get_mut();
        if gains.len() > self.queue.len() + 64 || self.streams.get_mut().len() > self.queue.len() + 64 {
            let queued: HashSet<EntryId> = (0..self.queue.len()).filter_map(|i| self.queue.entry_id(i)).collect();
            gains.retain(|entry, _| queued.contains(entry));
            self.streams.get_mut().retain(|entry, _| queued.contains(entry));
        }
    }

    // Engine events.

    fn engine_event(&mut self, event: Event) {
        if let Event::Seeked { id, request, .. } | Event::SeekFailed { id, request, .. } = &event {
            if !self.engine_active || self.current_engine_id() != Some(*id) {
                return;
            }
            // The engine can already be at B when we handle the reply for A.
            // Reopening the listen at A would count the jump to B as playback.
            if let Some(request) = request {
                if self.pending_seek != Some(*request) {
                    return;
                }
                self.pending_seek = None;
            }
        }
        if let Event::TrackStarted { id, .. } | Event::TrackError { id, .. } | Event::StreamLimited { id, .. } = &event
            && id.0 >> START_SHIFT != self.start_generation
        {
            // A later start overtook this one. Its starts and failures no longer
            // describe the queue the engine was given.
            return;
        }
        self.state_dirty = true;
        // A background timer must not delay a seek or the first audible
        // samples of a track. The normal tick resumes during a handoff.
        if !self.position_visible
            && matches!(
                event,
                Event::TrackStarted { .. } | Event::Seeked { .. } | Event::SeekFailed { .. } | Event::Resumed
            )
        {
            self.next_tick = Instant::now();
        }
        // Anything more about tracks means the pending one has been reached (or left).
        if matches!(
            event,
            Event::TrackStarted { .. }
                | Event::TrackFinished { .. }
                | Event::TrackSkipped { .. }
                | Event::Seeked { .. }
                | Event::SeekFailed { .. }
                | Event::QueueEnded
                | Event::Stopped
        ) && let Some(pending) = self.pending_start.take()
        {
            self.heard(pending);
        }
        match event {
            Event::StreamLimited { id, delay, retrying } => {
                if !self.engine_active || !self.streams.borrow().contains_key(&entry_of(&id)) {
                    return;
                }
                if self.awaiting_start == Some(entry_of(&id)) {
                    self.start_deadline = if retrying {
                        Instant::now().checked_add(delay.saturating_add(self.start_timeout))
                    } else {
                        None
                    };
                }
                let key = if retrying { "plugins-stream-retry" } else { "plugins-stream-throttled" };
                self.notice(honeyamp_i18n::format(key, &[("seconds", delay.as_secs().max(1).to_string().into())]));
            }
            Event::Paused => {
                self.start_deadline = None;
                // Losing the device can pause without a final render callback.
                if self.engine_active && self.engine.state() == PlaybackState::Paused {
                    self.follow_position();
                }
            }
            Event::PauseFaded if self.engine_active && self.engine.state() == PlaybackState::Paused => {
                self.follow_position();
            }
            Event::TrackStarted { id, info } => {
                self.pending_seek = self.pending_seek.filter(|seek| seek.track() == id);
                self.repeat_bit = id.0 & REPEAT_BIT;
                self.engine_started(id, &info);
            }
            Event::TrackFinished { id } => self.end_listen(id, None),
            Event::TrackSkipped { id, position } => self.end_listen(id, Some(position)),
            Event::TrackError { id, path, error } => {
                let entry = entry_of(&id);
                // A sign-in invalidates the old reader. Its next range can fail
                // either before or after the replacement grants arrive.
                if !self.engine_active {
                    return;
                }
                if self.streams.get_mut().get(&entry).is_some_and(|source| source.session_revoked()) {
                    if self.current_engine_id() == Some(id) {
                        self.suspend_stream();
                    }
                    return;
                }
                if self.has_stream(id) {
                    self.close_stream(StreamPhase::Failed);
                }
                // The engine opens files ahead of time, so the error can come before the
                // start of the track it plays first; either way the file is broken.
                self.failed.insert(entry);
                if self.awaiting_start == Some(entry) {
                    // The engine goes on with the track after it.
                    self.awaiting_start = None;
                    self.start_deadline = None;
                } else if self.repeat != Repeat::Off && self.queue.current_index() != self.queue.index_of(entry) {
                    // The single buffered successor failed. Prepare its replacement.
                    self.sync_engine();
                }
                // Stream errors have no file name to put in the file error message.
                if path.as_os_str().is_empty()
                    && let honeyamp_audio::DecodeError::Io { message, .. } = error
                {
                    self.error(message);
                } else {
                    self.send(Update::Event(PlayerEvent::TrackFailed { path, error: error.to_string() }));
                }
            }
            Event::Seeked { id, position, .. } => {
                if self.awaiting_start == Some(entry_of(&id)) {
                    self.start_position = Some((entry_of(&id), position));
                }
                // While paused there is no position tick to schedule a session save.
                self.session_dirty = true;
                if let Some(listening) = self.listening.as_mut().filter(|l| l.id == id) {
                    listening.listen.landed(position);
                    self.report_stream(StreamPhase::Seeked);
                }
            }
            Event::SeekFailed { id, error, .. } => {
                // A failed initial seek leaves the decoder at zero. TrackStarted
                // follows this event, so the new listen must also start at zero.
                if self.awaiting_start == Some(entry_of(&id)) {
                    self.start_position = Some((entry_of(&id), Duration::ZERO));
                }
                match error {
                    honeyamp_audio::DecodeError::NotBuffered if self.awaiting_start == Some(entry_of(&id)) => {
                        self.notice(tr("plugins-stream-resume-unavailable").into());
                    }
                    honeyamp_audio::DecodeError::NotBuffered => {
                        self.send(Update::Event(PlayerEvent::SeekLimited(tr("plugins-stream-not-yet-buffered").into())))
                    }
                    honeyamp_audio::DecodeError::BufferLimit => {
                        self.send(Update::Event(PlayerEvent::SeekLimited(tr("plugins-stream-buffer-limit").into())))
                    }
                    _ => {}
                }
                let at = self.engine.position().filter(|p| p.id == id).map(|p| p.time());
                if let (Some(listening), Some(at)) = (self.listening.as_mut().filter(|l| l.id == id), at)
                    && self.pending_seek.is_none()
                {
                    listening.listen.landed(at);
                }
            }
            Event::QueueEnded => self.queue_ended(),
            Event::OutputOpened { info } | Event::DeviceChanged { info } => self.output_opened(info),
            Event::DeviceLost { error } => {
                self.output_device = None;
                self.reported_latency = None;
                // The device error says what is wrong, and a resume tries again.
                self.start_deadline = None;
                if error == honeyamp_audio::OutputError::DeviceChanged {
                    self.error(tr("sound-output-changing").into());
                } else {
                    self.error(format!("the output device is gone: {error}"));
                }
            }
            _ => {}
        }
    }

    /// The engine started a track: it becomes the queue's current one at once.
    fn engine_started(&mut self, id: honeyamp_audio::TrackId, info: &honeyamp_audio::decode::TrackInfo) {
        let entry = entry_of(&id);
        let length = info.duration();
        if !self.engine_active || self.awaiting_start.is_some_and(|awaited| awaited != entry) {
            // Stopped since, or reported before the engine took up the last start: stale.
            return;
        }
        self.awaiting_start = None;
        self.start_deadline = None;
        self.heard_since_start = true;
        let shown = self.shown_entry().filter(|&shown| shown != entry);
        let Some(index) = self.queue.index_of(entry) else {
            // Removed from the queue while the engine was getting to it.
            self.engine.next();
            return;
        };
        if self.repeat != Repeat::Off {
            // A wrap or a shuffled block can skip entries in either direction.
            self.queue.move_cursor_to(index);
            self.sync_engine();
        } else if self.queue.current_index() != Some(index) {
            // Tracks the engine went past because their files failed count as played;
            // any other track still to come before it stays to come.
            let before = self.queue.upcoming_before(index);
            let failed_before = before.as_ref().is_some_and(|before| {
                before.iter().all(|&i| self.queue.entry_id(i).is_some_and(|e| self.failed.contains(&e)))
            });
            let current = self.queue.current_index().and_then(|i| self.queue.entry_id(i));
            if failed_before {
                self.queue.move_cursor_to(index);
            } else if let Some(current) = current
                && self.queue.move_entries(&[entry], current, true)
            {
                // The engine kept this track across a last-moment queue edit. Reflect
                // the actual transition even if the buffered track moved into history.
                self.queue.next(QueueEndPolicy::Stop);
            } else {
                let _ = self.queue.jump_to(index);
            }
            // Until this track is audible, publish_state still shows the
            // previous row and puts this one first in up_next. The snapshot
            // can be reused for a local successor without skipped tracks.
            if shown.is_some()
                && shown == current
                && before.is_some_and(|before| before.is_empty())
                && self.queue.track(index).is_some_and(|track| track.remote.is_none())
            {
                self.session_dirty = true;
                self.preload_dirty = true;
                self.state_dirty = true;
            } else {
                self.queue_changed();
            }
        }
        let stream = self.queue.track(index).and_then(|track| track.remote.clone()).map(|mut item| {
            let mut format = decoded_format(info);
            if let Some(details) = self.streams.borrow().get(&entry).and_then(|source| source.metadata()) {
                let remote = Arc::make_mut(&mut item);
                remote.refresh(details);
                self.queue.refresh_remote(index, item.clone());
            }
            if let Some(rate) = item.bitrate_kbps {
                format.push_str(&format!(" · {rate} kbps"));
            }
            Run::new(item, id, format)
        });
        self.pending_start = Some(PendingStart { id, stream, length, since: Instant::now(), shown });
        self.switch_when_heard();
        if self.repeat == Repeat::Off && self.queue.upcoming().next().is_none() {
            self.continue_after_last();
        }
    }

    /// Shows the track the engine started once it is heard: when the position has
    /// reached it, when nothing is playing (a start paused), or at the latest after
    /// [`MAX_SWITCH_DELAY`] and the output delay.
    fn switch_when_heard(&mut self) {
        let Some(pending) = &self.pending_start else { return };
        let heard = self.engine.position().is_some_and(|position| position.id == pending.id);
        let patience = MAX_SWITCH_DELAY + self.engine.presentation_delay();
        if (heard || self.engine.state() != PlaybackState::Playing || pending.since.elapsed() >= patience)
            && let Some(pending) = self.pending_start.take()
        {
            self.heard(pending);
        }
    }

    /// The track the engine started is heard: its listen begins and it is shown.
    fn heard(&mut self, pending: PendingStart) {
        let entry = entry_of(&pending.id);
        self.state_dirty = true;
        // A manual start already published this entry. A delayed transition
        // or a stream metadata refresh still needs a new queue snapshot.
        self.queue_dirty |= pending.shown.is_some() || pending.stream.is_some();
        let Some(index) = self.queue.index_of(entry) else { return };
        let start = match self.start_position.take() {
            Some((start, at)) if start == entry => at,
            _ => Duration::ZERO,
        };
        if let Some(track) = self.queue.track(index) {
            match self.carried.take().filter(|carried| carried.entry() == entry) {
                Some(mut carried) => {
                    // The same entry, restarted in place: the listen goes on from there.
                    carried.id = pending.id;
                    carried.listen.landed(start);
                    carried.listen.set_length(pending.length);
                    if let (Some(run), Some(next)) = (&mut carried.stream, pending.stream) {
                        run.id = next.id;
                        run.format = next.format;
                    }
                    self.listening = Some(carried);
                }
                None => {
                    let library_length = self.catalog.queued(track).map(|(_, t)| u64::from(t.duration_ms));
                    let mut listen = Listen::new(
                        track.key.clone(),
                        track.album_key.clone(),
                        library_length.map(Duration::from_millis),
                        start,
                    );
                    listen.set_tempo(self.engine.speed().tempo_factor());
                    listen.set_length(pending.length);
                    self.listening = Some(Listening { id: pending.id, listen, stream: pending.stream });
                }
            }
            if self.pending_seek.is_some()
                && let Some(listening) = &mut self.listening
            {
                // A manual seek overtook TrackStarted. Its destination is not
                // the position of the audio the engine just announced.
                listening.listen.seek_from(None);
            }
            if track.remote.is_none() {
                self.waveforms.request(entry, track.path.clone());
            } else {
                // A gapless transition keeps the previous track visible until now.
                self.waveforms.cancel();
            }
        }
        let gain = self.engine_track(index).map(|track| track.gain);
        self.current_gain = gain.map(|gain| (entry, gain));
        self.last_position = None;
        self.publish_lyrics();
    }

    fn has_stream(&self, id: honeyamp_audio::TrackId) -> bool {
        self.listening.as_ref().and_then(|l| l.stream.as_ref()).is_some_and(|run| run.id == id)
    }

    fn report_stream(&mut self, phase: StreamPhase) {
        if let Some(update) = self.listening.as_mut().and_then(|l| l.stream_update(phase)) {
            self.send(update);
        }
    }

    fn close_stream(&mut self, phase: StreamPhase) {
        let Some(listening) = self.listening.as_mut() else { return };
        let Some(run) = listening.stream.as_ref() else { return };
        if let Some(position) = self.engine.position().filter(|p| p.id == run.id) {
            listening.listen.reached(position.time());
        }
        self.report_stream(StreamPhase::Started);
        self.report_stream(phase);
    }

    fn end_listen(&mut self, id: honeyamp_audio::TrackId, position: Option<Duration>) {
        let entry = entry_of(&id);
        let Some(listening) = self.listening.as_mut().filter(|l| l.id == id) else { return };
        match position {
            Some(position) => listening.listen.reached(position),
            None => listening.listen.finished(),
        }
        self.report_stream(StreamPhase::Started);
        self.report_stream(if position.is_some() { StreamPhase::Stopped } else { StreamPhase::Finished });
        self.count_play();
        if let Some(source) = self.streams.borrow().get(&entry) {
            source.clear_peaks();
        }
        self.listening = None;
    }

    fn count_play(&mut self) {
        let rule = self.config.playback.play_count_rule();
        let Some(play) = self.listening.as_mut().and_then(|l| l.listen.take_play(&rule)) else { return };
        self.record_play(play);
    }

    fn record_play(&mut self, play: Play) {
        let parsed = (play.track_key.parse::<TrackKey>(), play.album_key.parse::<AlbumKey>());
        let started_at = play.started_at;
        let write = match &self.history_worker {
            Some(worker) => Write::SyncedPlay { play, root: worker.root.clone(), wake: worker.wake.clone() },
            None if self.next_settings_try.is_some() && self.history_revision == 0 => Write::PendingPlay {
                play,
                folders: self
                    .config
                    .library
                    .resolved_roots()
                    .into_iter()
                    .filter(|root| self.can_sync_to(root))
                    .collect(),
                input: self.input.clone(),
            },
            None => Write::Play(play),
        };
        if let Err(error) = self.data.write(write) {
            self.error(format!("a play was not recorded: {error}"));
            return;
        }
        let (Ok(track), Ok(album)) = parsed else { return };
        self.last_played.insert(album, started_at);
        self.plays += 1;
        self.state_dirty = true;
        self.send(Update::Event(PlayerEvent::PlayCounted { track, album }));
        if self.config.tab_view(self.view_index).is_some_and(|v| v.sort == crate::config::SortKey::LastPlayed) {
            self.publish_view(false);
        }
    }

    fn queue_ended(&mut self) {
        if !self.engine_active || self.awaiting_start.is_some() {
            // Stale: stopped, or started again, since.
            return;
        }
        self.engine_active = false;
        self.start_deadline = None;
        self.waveforms.cancel();
        // A stream that failed before TrackStarted has no listen to release its reader.
        self.streams.get_mut().clear();
        if self.repeat != Repeat::Off {
            // A very short track can finish before the next one is buffered.
            // Keep the failed set across this fallback so it always terminates
            // when no playable entry remains.
            let next = self
                .queue
                .successors(self.repeat)
                .find(|&index| self.queue.entry_id(index).is_some_and(|entry| !self.failed.contains(&entry)));
            if let Some(index) = next {
                self.queue.move_cursor_to(index);
                self.start_playback(Duration::ZERO, false);
            }
            self.queue_changed();
            return;
        }
        // A trailing file can fail before the last playable track even starts. Skip
        // failed entries in play order, stopping at anything queued just as playback ended.
        let end = loop {
            match self.queue.next(self.queue_end()) {
                Advance::Play(i) if self.queue.entry_id(i).is_some_and(|e| self.failed.contains(&e)) => continue,
                Advance::Play(_) => {
                    self.start_current(Duration::ZERO, false);
                    return;
                }
                Advance::End(end) => break end,
            }
        };
        // When nothing played since the last start, every file failed: going on would only
        // run through the library failing.
        let album = if self.heard_since_start { self.album_to_continue_with(end) } else { None };
        if let Some(album) = album
            && self.continue_with(album)
            && matches!(self.queue.next(QueueEndPolicy::Stop), Advance::Play(_))
        {
            self.start_current(Duration::ZERO, false);
        }
        self.queue_changed();
    }

    /// When the last track of the queue starts and the queue does not stop at its end,
    /// queues the album to continue with, so that the change is gapless.
    fn continue_after_last(&mut self) {
        let end = match self.queue_end() {
            QueueEndPolicy::Stop => return,
            QueueEndPolicy::NextAlbum => {
                QueueEnd::NextAlbumAfter(self.queue.current().map(|track| track.album_key.clone()))
            }
            QueueEndPolicy::RandomAlbum => QueueEnd::RandomAlbum,
        };
        if let Some(album) = self.album_to_continue_with(end)
            && self.continue_with(album)
        {
            self.sync_engine();
        }
    }

    /// Queues the album the queue continues with at its end, dropping the oldest played
    /// tracks of a queue grown long. Returns whether it was queued.
    fn continue_with(&mut self, album: AlbumId) -> bool {
        if self.queue.insert_album(self.catalog.queue_tracks(album), Placement::End).is_err() {
            return false;
        }
        if self.queue.trim_played(KEEP_PLAYED) > 0 {
            self.queue_changed();
        }
        true
    }

    // The local catalog cannot supply a continuation for another provider.
    fn queue_end(&self) -> QueueEndPolicy {
        if self.playing_library.is_empty() { self.config.playback.queue_end } else { QueueEndPolicy::Stop }
    }

    fn album_to_continue_with(&mut self, end: QueueEnd) -> Option<AlbumId> {
        match end {
            QueueEnd::Stop => None,
            QueueEnd::NextAlbumAfter(key) => {
                // Albums queued already (just played, or still to come) are passed over, so
                // the queue moves on through the view instead of going back and forth.
                let queued = self.queue.album_keys();
                self.order_view.album_after_skipping(key.and_then(|key| key.parse().ok()), |candidate| {
                    queued.contains(candidate.to_string().as_str())
                })
            }
            QueueEnd::RandomAlbum => self.random_album(),
        }
    }

    fn random_album(&mut self) -> Option<AlbumId> {
        let library = self.catalog.library().clone();
        let candidates: Vec<(String, AlbumId)> =
            self.catalog.albums().iter().filter_map(|&id| Some((library.album(id)?.key.to_string(), id))).collect();
        self.queue.pick_random_album(&candidates, |(key, _)| key.as_str()).map(|&(_, id)| id)
    }

    // Requests.

    fn can_start_track_radio(&self, anchor: EntryId, first: &crate::net::playback::Remote) -> bool {
        let Some(current) = self.queue.current().and_then(|track| track.remote.as_ref()) else { return false };
        self.external_session.is_none()
            && self.playback() != Playback::Stopped
            && self.shown_entry() == Some(anchor)
            && self.queue.current_index().and_then(|i| self.queue.entry_id(i)) == Some(anchor)
            && !first.provider.is_empty()
            && self.playing_library == first.provider
            && current.provider == first.provider
            && current.id != first.id
            && !current.offline_only()
            && !first.offline_only()
            && self.stream_grants.is_some()
            && self.stream_enabled(current)
            && self.stream_enabled(first)
    }

    fn request(&mut self, request: Request) {
        // Check a late station reply before cancelling a resume or recording an edit.
        if let Request::TrackRadio { anchor, first, .. } = &request
            && !self.can_start_track_radio(*anchor, first)
        {
            return;
        }
        let edits_queue = matches!(
            &request,
            Request::Play(_)
                | Request::PlayAlbumFile(..)
                | Request::PlayTracks(_)
                | Request::Playlist(..)
                | Request::SavedPlaylist(..)
                | Request::LibraryPlaylist(..)
                | Request::SourceTracks(..)
                | Request::PlayCollection { .. }
                | Request::TrackRadio { .. }
                | Request::Stream(..)
                | Request::PlayFromLine(_)
                | Request::JumpTo(_)
                | Request::Selection(..)
                | Request::LibrarySelection(..)
                | Request::SelectionAtFiles(..)
                | Request::Enqueue(..)
                | Request::Remove(_)
                | Request::MoveQueue { .. }
                | Request::Command(Command::QueueRandomAlbum | Command::QueueClear)
                | Request::Counted(Command::QueueRandomAlbum | Command::QueueClear, _)
        );
        // A delayed drive check must not override a newer queue, transport command or handover.
        if edits_queue || local_transport(&request) || matches!(request, Request::ExternalSession(Some(_))) {
            self.pending_resume = None;
        }
        // This also covers late stream resolutions and playlist lookups.
        if self.external_session.is_some() && (edits_queue || local_transport(&request)) {
            self.error(tr("external-stop-first").into());
            return;
        }
        // A late radio reply must not publish a new state that triggers another
        // lookup. Entry IDs change even when a replacement ends in the same song.
        if let Request::ContinueLibrary { provider, digest, tail, tracks } = &request
            && (self.external_session.is_some()
                || provider.is_empty()
                || self.playing_library != *provider
                || match tracks.first().and_then(|t| t.queue_context.as_ref()) {
                    Some(group) => self
                        .queue
                        .track(self.queue.len().saturating_sub(1))
                        .and_then(|t| t.remote.as_ref()?.queue_context.as_ref())
                        .is_none_or(|active| !Arc::ptr_eq(active, group)),
                    None => self.playback() != Playback::Playing,
                }
                || self.queue.current_index().is_none()
                || self.queue.entry_id(self.queue.len().saturating_sub(1)) != Some(EntryId(*tail))
                || self.stream_grants.as_ref().and_then(|grants| grants.get(provider)).map(|g| &g.digest)
                    != Some(digest)
                || !(1..=20).contains(&tracks.len())
                || tracks
                    .iter()
                    .any(|item| item.provider != *provider || item.digest != *digest || !self.stream_enabled(item)))
        {
            return;
        }
        // What only the user data keeps changes nothing the interface shows now.
        let request = match request {
            Request::SaveWindowFrame(frame) => return self.save_setting(WINDOW_FRAME_SETTING, frame.to_setting()),
            Request::SaveSourcePlace(place) => return self.save_setting("ui.source_place", place),
            Request::SaveTrackView { provider, view } => {
                return self.save_setting(&format!("ui.track_view.{provider}"), view.into());
            }
            Request::SaveBrowseState(state) => {
                self.save_setting(BROWSE_STATE_SETTING, state.to_setting());
                self.browse = Some(Arc::new(state));
                return;
            }
            Request::SaveCommandUsage(usage) => {
                self.save_setting(COMMAND_USAGE_SETTING, usage.to_setting());
                self.command_usage = Arc::new(usage);
                return;
            }
            Request::SearchPicked { query, target } => return self.search_picked(&query, &target),
            other => other,
        };
        let previous_library = self.playing_library.clone();
        let undo = edits_queue.then(|| self.before_edit());
        let generation = self.start_generation;
        self.state_dirty = true;
        // Only the volume keeps saying that it paused the track: anything else the listener
        // asks for next (playing on, another track) is the newer reason for what is heard.
        if matches!(
            request,
            Request::Command(_)
                | Request::Counted(..)
                | Request::Play(_)
                | Request::PlayAlbumFile(..)
                | Request::PlayFromLine(_)
                | Request::JumpTo(_)
        ) && !matches!(request, Request::Command(Command::Volume(_)) | Request::Counted(Command::Volume(_), _))
        {
            self.paused_at_zero_volume = false;
        }
        match request {
            Request::ExternalSession(session) => {
                self.external_session = session;
                self.external_lyrics = None;
                if session.is_some() {
                    self.paused_at_zero_volume = false;
                    self.command(Command::Pause, 1);
                }
            }
            Request::ExternalLyrics { session, source, id, artist, title, album, duration_ms } => {
                if self.external_session == Some(session) {
                    self.external_lyrics = id
                        .filter(|id| !id.trim().is_empty())
                        .map(|id| DeviceTrack {
                            key: TrackKey::from_source(&source.0, &id),
                            source,
                            query: LyricsQuery::from_display(&artist, &title, &album, duration_ms),
                            synced: false,
                        })
                        .filter(|song| self.stream_grants.as_ref().is_some_and(|grants| song.approved(grants)));
                    self.publish_external_lyrics(true);
                }
            }
            Request::Command(command) => self.command(command, 1),
            Request::Counted(command, count) => self.command(command, count.clamp(1, 9999)),
            Request::Play(target) => self.play_target(target, false, None),
            Request::PlayAlbumFile(key, file) => self.play_target(Target::Track(key), false, Some(&file)),
            Request::PlayTracks(tracks) => self.play_tracks(
                None,
                None,
                tracks.into_iter().map(|key| (None, crate::store::PlaylistTrack::Local(key))),
                None,
            ),
            Request::Playlist(name, tracks, placement) => {
                self.play_tracks(None, Some(name), tracks.into_iter().map(|track| (None, track)), placement)
            }
            Request::SavedPlaylist(id, name, tracks, placement) => {
                let rows = tracks.into_iter().map(|(entry, track)| (Some((id, entry)), track));
                self.play_tracks(None, Some(name), rows, placement)
            }
            Request::LibraryPlaylist(library, id, name, tracks, placement) => {
                let rows = tracks.into_iter().map(|(entry, track)| (Some((id, entry)), track));
                self.play_tracks(library, Some(name), rows, placement)
            }
            Request::ResumeLibrary(library) => self.resume_library(library.unwrap_or_default()),
            Request::TrackRadio { name, first, .. } => {
                self.queue.track_radio(name, first);
                self.sync_engine();
            }
            Request::ContinueLibrary { tracks, .. } => {
                self.queue.append_batch(tracks.into_iter().map(|item| item.queued()));
                self.sync_engine();
            }
            Request::PlayCollection { collection, tracks, start } => {
                if start >= tracks.len() {
                    return self.error("the selected track is no longer available".into());
                }
                let rows = match self.resolve_collection(&collection, tracks) {
                    Ok(rows) => rows,
                    Err(error) => return self.error(error),
                };
                let group =
                    Selection::Playlist(collection.context.name.clone(), rows.into_iter().map(|t| (None, t)).collect());
                self.apply_selection(&collection.source.0, vec![group], start, None);
                self.queue.bind_collection(collection);
            }
            Request::ContinueCollection { collection, tail, tracks } => {
                if self.external_session.is_some()
                    || self.playing_library != collection.source.0
                    || self.queue.current_index().is_none()
                    || self.queue.tail_collection().is_none_or(|active| !Arc::ptr_eq(active, &collection))
                    || self.queue.entry_id(self.queue.len().saturating_sub(1)) != Some(tail)
                    || !(1..=20).contains(&tracks.len())
                {
                    return;
                }
                let Ok(rows) = self.resolve_collection(&collection, tracks) else {
                    return;
                };
                self.queue.append_batch(rows.into_iter());
                self.sync_engine();
            }
            Request::SourceTracks(provider, name, tracks, start, placement) => {
                self.apply_tracks(Some(provider), name, tracks.into_iter().map(|t| (None, t)), start, placement)
            }
            Request::Stream(item, placement) => {
                if self.stream_enabled(&item) {
                    let library = item.provider.clone();
                    let selection = if item.radio_cursor.is_some() && placement.is_none() {
                        Selection::Playlist(item.title.clone(), vec![(None, item.queued())])
                    } else {
                        Selection::Track(item.queued())
                    };
                    self.apply_selection(&library, vec![selection], 0, placement);
                } else {
                    self.error(
                        tr(if self.network.is_on() { "plugins-stream-unavailable" } else { "plugins-source-offline" })
                            .into(),
                    );
                }
            }
            Request::StreamLike(provider, session, id, patch) => {
                self.queue_dirty |= self.queue.update_likes(&provider, session, &id, &patch);
            }
            Request::StreamGrants(grants) => {
                let next: HashMap<_, _> = grants.into_iter().collect();
                if self.stream_grants.as_ref() == Some(&next) {
                    return;
                }
                let mut revoked = false;
                let mut changed = false;
                for item in self.queue.tracks().filter_map(|t| t.remote.as_ref()) {
                    let allowed = next.get(&item.provider).is_some_and(|g| g.allows(item));
                    if self
                        .stream_grants
                        .as_ref()
                        .is_none_or(|g| g.get(&item.provider).is_some_and(|grant| grant.allows(item)))
                        != allowed
                    {
                        revoked |= !allowed;
                        changed = true;
                    }
                }
                // Save the position before rebinding the track. A different
                // account must not silently restart the old playback.
                if self.engine_active
                    && self.queue.current().and_then(|t| t.remote.as_ref()).is_some_and(|item| {
                        next.get(&item.provider)
                            .is_some_and(|grant| grant.digest == item.digest && Some(grant.session) != item.session)
                    })
                {
                    self.suspend_stream();
                }
                let upgraded = self.queue.upgrade_streams(&next);
                if let Some(undo) = &mut self.undo {
                    undo.queue.upgrade_streams(&next);
                }
                if self.external_lyrics.as_ref().is_some_and(|song| !song.approved(&next)) {
                    self.external_lyrics = None;
                }
                self.stream_grants = Some(next);
                if upgraded {
                    self.session_queue = None;
                    self.queue_changed();
                }
                if changed || upgraded {
                    self.refresh_streams(revoked || upgraded);
                }
            }
            Request::PlayFromLine(target) => self.play_target(target, true, None),
            Request::SaveWindowFrame(_)
            | Request::SaveSourcePlace(_)
            | Request::SaveTrackView { .. }
            | Request::SaveBrowseState(_)
            | Request::SaveCommandUsage(_)
            | Request::SearchPicked { .. } => {}
            Request::Enqueue(target, placement) => self.enqueue(target, placement),
            Request::Selection(targets, placement) => {
                self.selection("", targets.into_iter().map(|t| (t, None)), placement)
            }
            Request::LibrarySelection(library, targets, placement) => {
                self.selection(&library, targets.into_iter().map(|t| (t, None)), placement)
            }
            Request::SelectionAtFiles(targets, placement) => self.selection("", targets.into_iter(), placement),
            Request::JumpTo(entry) => {
                if let Some(index) = self.queue.index_of(entry)
                    && self.queue.jump_to(index).is_ok()
                {
                    self.start_current(Duration::ZERO, false);
                }
            }
            Request::Remove(entries) => self.remove(&entries),
            Request::HistorySync(root) => self.set_history_sync(root, true),
            Request::MoveQueue { entries, anchor, after } => {
                if self.queue.move_entries(&entries, anchor, after) {
                    self.sync_engine();
                }
            }
            Request::Rescan => self.rescan(),
            Request::SetConfig(config) => self.set_config(*config),
            Request::ReloadPermissions => {
                let old = self.setup_status;
                self.setup_status = preferences::permissions(&mut self.data, self.profile.as_ref());
                self.apply_network(old);
            }
            Request::CoverColours(colours) => self.job(LibraryJob::CoverColours(colours)),
            Request::SaveSession => {
                self.session_dirty = true;
                self.save_session();
            }
            Request::OutputDelayCorrection(change) => self.output_delay_correction(change),
            Request::Sound { profiles, speed } => {
                let changed = self.engine.speed() != speed;
                if changed {
                    self.follow_position();
                    self.split_progress();
                }
                let result = speed
                    .validate()
                    .and_then(|()| self.engine.set_dsp_profiles(profiles))
                    .and_then(|()| self.engine.set_speed(speed));
                if let Err(message) = result {
                    self.error(message.to_owned());
                } else if changed && let Some(listening) = self.listening.as_mut() {
                    listening.listen.set_tempo(speed.tempo_factor());
                    if !self.position_visible {
                        self.next_tick = Instant::now();
                    }
                }
            }
            Request::EstimateCaches => self.estimate_caches(),
            Request::FetchAlbumLyrics(album) => self.fetch_album_lyrics(album),
            Request::FullPower(full) => self.full_power.store(full, std::sync::atomic::Ordering::Relaxed),
            Request::AutomaticCaches { enabled, on_battery, data_saver } => {
                self.automatic.settings = automatic::Settings { enabled, on_battery, data_saver };
                self.refresh_automatic_caches();
            }
        }
        if previous_library != self.playing_library {
            self.save_session();
        } else if let Some(mut undo) = undo {
            undo.restart = generation != self.start_generation
                || (undo.playback != Playback::Stopped && self.playback() == Playback::Stopped);
            // Invalid picks and stale drag events must not consume a good step.
            if undo.restart
                || self.queue.len() != undo.queue.len()
                || (0..self.queue.len()).any(|i| self.queue.entry_id(i) != undo.queue.entry_id(i))
            {
                self.undo = Some(undo);
            }
        }
    }

    fn before_edit(&self) -> Undo {
        let mut queue = self.queue.clone();
        // What is audible can trail the engine cursor by the output latency.
        if self.pending_start.is_some()
            && let Some(index) = self.shown_index()
        {
            queue.move_cursor_to(index);
        }
        Undo { queue, position: self.position().unwrap_or_default(), playback: self.playback(), restart: false }
    }

    fn undo(&mut self) {
        let Some(mut undo) = self.undo.take() else {
            self.notice(tr("player-undo-empty").into());
            return;
        };
        // Mere edits must not rewind the song, even if it has advanced since.
        let keep = !undo.restart && undo.queue.follow_playback(&self.queue);
        self.queue.restore_edit(undo.queue);
        if keep {
            self.sync_engine();
        } else if undo.playback != Playback::Stopped && self.queue.current_index().is_some() {
            self.carried = None;
            self.start_current(undo.position, undo.playback == Playback::Paused);
        } else {
            self.stop_engine();
            self.queue_changed();
            self.publish_lyrics();
        }
        self.notice(tr("player-queue-restored").into());
    }

    fn job(&self, job: LibraryJob) {
        // The library thread ends only at shutdown.
        let _ = self.jobs.send(job);
    }

    // The caches of the whole library.

    fn cache_setup(&self) -> CacheSetup {
        CacheSetup {
            automatic: None,
            decoding_waveform: self.waveforms.decoding.clone(),
            fetching_lyrics: self.fetching_lyrics.clone(),
            catalog: self.catalog.clone(),
            cache_dir: self.cache_dir.clone(),
            waveform_dir: self.waveform_dir.clone(),
            buckets: self.waveform_buckets,
            covers: self.covers.clone(),
            input: self.input.clone(),
            publish: self.publish.clone(),
            fast: self.full_power.clone(),
            gate: self.gate.clone(),
            artist_pictures: self.artist_pictures.clone(),
        }
    }

    fn caches_after_scan(&mut self, scope: automatic::Scope) {
        if matches!(scope, automatic::Scope::All)
            && let Some(build) = self.cache_build.as_ref().filter(|build| build.automatic.is_some())
        {
            // The folder list or mount state changed. The previous pass could
            // still refer to files that no longer belong to the library.
            build.stop();
        }
        self.automatic.scanned(scope, Instant::now());
    }

    fn refresh_automatic_caches(&mut self) {
        let ready = !self.config.startup_fallback
            && preferences::setup_allows_network(self.profile.as_ref(), self.setup_status);
        self.automatic.refresh(
            ready,
            self.gate.as_ref(),
            self.ui.artist_pictures,
            self.cache_build.as_ref().and_then(|build| build.automatic.as_deref()),
            Instant::now(),
        );
    }

    fn start_cache_build(&mut self, action: crate::command::CacheBuildAction, automatic: Option<Arc<automatic::Plan>>) {
        let setup = CacheSetup { automatic, ..self.cache_setup() };
        match CacheBuild::start(setup, action) {
            Ok(build) => {
                if build.automatic.is_none() && action == crate::command::CacheBuildAction::Start {
                    self.automatic.clear_pending();
                }
                self.cache_build = Some(build);
            }
            Err(error) => {
                self.error(honeyamp_i18n::format("player-cache-start-error", &[("error", error.to_string().into())]))
            }
        }
    }

    fn cache_build(&mut self, action: crate::command::CacheBuildAction) {
        use crate::command::CacheBuildAction;
        match action {
            // Asking is the interface's: it estimates first.
            CacheBuildAction::Ask => {}
            CacheBuildAction::Start | CacheBuildAction::Pictures | CacheBuildAction::Lyrics => {
                if self.cache_build.is_some() {
                    self.notice(tr("player-cache-active").into());
                } else if action == CacheBuildAction::Pictures && !self.ui.artist_pictures {
                    self.notice(tr("player-cache-pictures-off").into());
                } else if action != CacheBuildAction::Start && !self.gate.as_ref().is_some_and(Gate::is_on) {
                    self.notice(tr("player-cache-offline").into());
                } else if self.gate.as_ref().is_some_and(|gate| {
                    (action == CacheBuildAction::Lyrics && !gate.lyrics_allowed())
                        || (action == CacheBuildAction::Pictures && !gate.pictures_allowed())
                }) {
                    self.notice(tr("player-cache-permission").into());
                } else if self.catalog.albums().is_empty() {
                    self.notice(tr("card-empty").into());
                } else {
                    self.start_cache_build(action, None);
                }
            }
            CacheBuildAction::Stop => {
                self.automatic.stop();
                match &self.cache_build {
                    Some(build) => build.stop(),
                    None => self.notice(tr("player-cache-idle").into()),
                }
            }
        }
    }

    /// Works out what building the caches would take, on a thread of its own: it decodes
    /// a track and a cover to time them.
    fn estimate_caches(&self) {
        let setup = self.cache_setup();
        let publish = self.publish.clone();
        let waiting_for_power = self.automatic.waiting_for_power;
        let spawned = std::thread::Builder::new().name("ha-cache-est".into()).spawn(move || {
            publish(cache_build::estimate_update(|| cache_build::estimate(&setup, waiting_for_power)));
        });
        if let Err(error) = spawned {
            self.send(Update::CacheEstimate(Err(honeyamp_i18n::format(
                "player-cache-estimate-start-error",
                &[("error", error.to_string().into())],
            ))));
        }
    }

    fn command(&mut self, command: Command, steps: u16) {
        if let Some(pending) = &mut self.restore {
            pending.command(&command);
        }
        match command {
            Command::PlayPause => {
                if self.engine_active {
                    self.preload_requested = true;
                    self.preload_dirty = true;
                    self.state_dirty = true;
                    self.engine.toggle_pause();
                } else {
                    self.play();
                }
            }
            Command::Play => self.play(),
            Command::Pause => {
                if self.engine_active {
                    self.engine.pause();
                }
            }
            Command::Stop => self.stop_engine(),
            Command::Next => self.next(steps),
            Command::Previous => self.previous(false, steps),
            Command::NextAlbum => self.next_album(),
            Command::Rescan => self.rescan(),
            Command::CacheBuild(action) => self.cache_build(action),
            Command::PreviousAlbum => self.previous(true, 1),
            Command::Seek(change) => self.seek(change),
            Command::Volume(change) => {
                self.volume = change.apply(i64::from(self.volume)).clamp(0, 100) as u8;
                self.muted = false;
                self.apply_volume();
                self.save_volume();
                if self.volume > 0 {
                    // Rising again does not resume: playing on is the listener's own choice.
                    self.paused_at_zero_volume = false;
                } else if self.config.playback.pause_at_zero_volume && self.playback() == Playback::Playing {
                    // Also a track the engine is about to start: the pause follows the
                    // start in the engine's queue of commands, as `pause` does.
                    self.engine.pause();
                    self.paused_at_zero_volume = true;
                }
            }
            Command::ToggleMute => {
                self.muted = !self.muted;
                self.apply_volume();
                self.save_volume();
            }
            Command::Shuffle(mode) => {
                let mode = mode.unwrap_or_else(|| self.queue.shuffle().cycled());
                self.queue.set_shuffle(mode);
                self.sync_engine();
            }
            Command::Repeat(mode) => {
                self.repeat = mode.unwrap_or_else(|| self.repeat.cycled());
                self.save_setting(REPEAT_SETTING, self.repeat.name().into());
                self.sync_engine();
            }
            Command::QueueRandomAlbum => {
                if let Some(album) = self.random_album()
                    && self.queue.insert_album(self.catalog.queue_tracks(album), Placement::End).is_ok()
                {
                    self.sync_engine();
                }
            }
            Command::Undo => self.undo(),
            Command::QueueClear => {
                self.restore = None;
                self.queue.clear();
                self.stop_engine();
                self.queue_changed();
                self.publish_lyrics();
            }
            Command::LyricsOffset(change) => self.lyrics_offset(change),
            Command::LyricsSource(choice) => self.lyrics_source(choice),
            Command::ForceInstrumental => self.force_instrumental(),
            Command::OutputDelay(change) => self.output_delay_correction(change),
            Command::View(name) => {
                if let Some(index) = self.config.resolve_tab(&name) {
                    self.view_index = index;
                    self.publish_view(true);
                } else {
                    self.notice(format!("there is no view named {name:?}"));
                }
            }
            Command::NextView | Command::PreviousView => {
                let count = self.config.views.len() + usize::from(self.config.playlist_tab().is_some());
                let step = if command == Command::NextView { 1 } else { count - usize::from(steps) % count };
                self.view_index = (self.view_index + step) % count;
                self.publish_view(true);
            }
            Command::LibraryAdd(folder) => {
                let folder = PathBuf::from(folder);
                let folder = if folder.is_relative() && !folder.starts_with("~") {
                    std::path::absolute(&folder).unwrap_or(folder)
                } else {
                    folder
                };
                self.change_roots(RootChange::Add(folder));
            }
            Command::LibraryRemove(folder) => self.change_roots(RootChange::Remove(PathBuf::from(folder))),
            Command::MergeData(file) => self.data.merge_from(PathBuf::from(file), self.input.clone(), None),
            Command::ToggleFormatInfo => {
                self.ui.format_info = !self.ui.format_info;
                self.save_setting(FORMAT_INFO_SETTING, self.ui.format_info.to_string());
            }
            Command::ToggleWaveform => {
                self.ui.waveform = !self.ui.waveform;
                self.save_setting(WAVEFORM_SETTING, self.ui.waveform.to_string());
            }
            Command::ToggleSpectrum => {
                self.ui.spectrum = !self.ui.spectrum;
                self.save_setting(SPECTRUM_SETTING, self.ui.spectrum.to_string());
            }
            Command::Language(language) => {
                self.ui.language = language;
                self.save_setting(LANGUAGE_SETTING, language.code().to_string());
            }
            Command::UiScale(percent) => {
                self.ui.ui_scale = percent.clamp(75, 150);
                self.save_setting(UI_SCALE_SETTING, self.ui.ui_scale.to_string());
            }
            Command::LyricsBarCount(count) => {
                self.ui.lyrics_bar_count = count.clamp(12, 48);
                self.save_setting(LYRICS_BAR_COUNT_SETTING, self.ui.lyrics_bar_count.to_string());
                self.ui.lyrics_bars = true;
                self.save_setting(LYRICS_BARS_SETTING, true.to_string());
            }
            Command::LyricsBars(switch) => {
                self.ui.lyrics_bars = switch.apply(self.ui.lyrics_bars);
                self.save_setting(LYRICS_BARS_SETTING, self.ui.lyrics_bars.to_string());
            }
            Command::Zoom(zoom) => {
                let delta = UiSettings::ZOOM_STEP.saturating_mul(steps);
                self.ui.zoom = match zoom {
                    Zoom::In => self.ui.zoom.saturating_add(delta).min(UiSettings::MAX_ZOOM),
                    Zoom::Out => self.ui.zoom.saturating_sub(delta).max(UiSettings::MIN_ZOOM),
                    Zoom::Reset => UiSettings::DEFAULT_ZOOM,
                };
                self.save_setting(ZOOM_SETTING, self.ui.zoom.to_string());
            }
            Command::LyricsVisual(visual) => {
                self.ui.lyrics_visual = visual.unwrap_or_else(|| self.ui.lyrics_visual.next());
                self.save_setting(LYRICS_VISUAL_SETTING, self.ui.lyrics_visual.name().to_string());
            }
            Command::LyricsSync(mode) => {
                let mode = mode.unwrap_or_else(|| self.ui.lyrics_sync.toggled());
                if self.ui.lyrics_sync != mode {
                    self.ui.lyrics_sync = mode;
                    self.save_setting(LYRICS_SYNC_SETTING, mode.name().to_string());
                    self.publish_lyrics();
                    self.publish_external_lyrics(false);
                    self.request_index();
                }
            }
            Command::Instrumental(mode) => {
                self.ui.instrumental = mode.unwrap_or_else(|| self.ui.instrumental.toggled());
                self.save_setting(INSTRUMENTAL_SETTING, self.ui.instrumental.name().to_string());
            }
            Command::FilterOrder(order) => {
                self.ui.filter_order = order.unwrap_or_else(|| self.ui.filter_order.toggled());
                self.save_setting(FILTER_ORDER_SETTING, self.ui.filter_order.name().to_string());
                self.search.set_filter_order(self.ui.filter_order);
            }
            Command::Power(setting) => {
                self.ui.power = setting.unwrap_or_else(|| self.ui.power.next());
                self.save_setting(POWER_SETTING, self.ui.power.name().to_string());
            }
            Command::Network(switch) => {
                self.ui.network = switch.apply(self.ui.network);
                self.save_setting(NETWORK_SETTING, self.ui.network.to_string());
                self.apply_network(self.setup_status);
            }
            Command::MusicbrainzWarnings(switch) => {
                self.ui.musicbrainz_warnings = switch.apply(self.ui.musicbrainz_warnings);
                self.save_setting(MUSICBRAINZ_WARNINGS_SETTING, self.ui.musicbrainz_warnings.to_string());
            }
            Command::ArtistPictures(switch) => {
                self.ui.artist_pictures = switch.apply(self.ui.artist_pictures);
                self.save_setting(ARTIST_PICTURES_SETTING, self.ui.artist_pictures.to_string());
                self.artist_pictures.set(self.ui.artist_pictures);
                self.refresh_automatic_caches();
            }
            Command::Fps(Some((animation, rate))) => {
                self.ui.fps.set(animation, rate);
                self.save_setting(&format!("{FPS_SETTING}.{}", animation.name()), rate.name());
            }
            Command::LyricsFetch(LyricsFetchScope::Current) => self.fetch_current_lyrics(),
            // Commands of the interface.
            _ => {}
        }
    }

    /// Learns from a result the listener chose: kept in the user data, used by the next
    /// queries.
    fn search_picked(&mut self, query: &str, target: &Target) {
        let Some(pick) = self.picks.record(query, target, SystemTime::now()) else { return };
        self.search.set_picks(Arc::new(self.picks.clone()));
        if let Err(error) = self.data.write(Write::SearchPick(pick)) {
            self.error(format!("the pick from the search results was not saved: {error}"));
        }
    }

    fn save_setting(&mut self, key: &str, value: String) {
        if let Some(edit) = preferences::edit(key, &self.ui)
            && let Some(path) = &self.config_file
        {
            if !self.file_preferences {
                self.error(format!("the setting {key} is temporary until the config and user data can be loaded"));
                return;
            }
            match crate::config::edit_settings(path, &[edit]) {
                Ok(_) => preferences::copy_to_config(&self.ui, &mut self.config),
                Err(error) => self.setting_save_failed(key, error),
            }
            return;
        }
        if let Err(error) = self.data.write(Write::Setting { key: key.to_string(), value }) {
            self.setting_save_failed(key, error);
        }
    }

    fn setting_save_failed(&self, key: &str, error: impl std::fmt::Display) {
        if key == NETWORK_SETTING {
            let id = if self.ui.network { "player-network-temporary-on" } else { "player-network-temporary-off" };
            self.error(honeyamp_i18n::format(id, &[("error", error.to_string().into())]));
        } else {
            self.error(format!("the setting {key} was not saved: {error}"));
        }
    }

    fn save_volume(&mut self) {
        let writes = [(VOLUME_SETTING, self.volume.to_string()), (MUTED_SETTING, self.muted.to_string())];
        for (key, value) in writes {
            if let Err(error) = self.data.write(Write::Setting { key: key.to_string(), value }) {
                self.error(format!("the volume was not saved: {error}"));
            }
        }
    }

    /// Changes the library folders in the config file and takes up the config it then
    /// holds, which rescans the library.
    fn change_roots(&mut self, change: RootChange) {
        let Some(file) = self.config_file.clone() else {
            self.notice("the library folders cannot be changed: there is no config file".to_string());
            return;
        };
        if let RootChange::Add(folder) = &change
            && !expand_home(folder).is_dir()
        {
            self.notice(format!("{} is not a folder", folder.display()));
            return;
        }
        match change_library_roots(&file, &change) {
            Ok(result) if result.changed => {
                let text = match &change {
                    RootChange::Add(folder) => format!("{} was added to the library", folder.display()),
                    RootChange::Remove(folder) => format!("{} was removed from the library", folder.display()),
                };
                self.notice(text);
                self.set_config(result.loaded.config);
            }
            Ok(_) => self.notice(match &change {
                RootChange::Add(folder) => format!("{} is in the library already", folder.display()),
                RootChange::Remove(folder) => format!("{} is not a library folder", folder.display()),
            }),
            Err(error) => self.error(format!("the config file was not changed: {error}")),
        }
    }

    fn play(&mut self) {
        if self.engine_active {
            self.preload_requested = true;
            self.preload_dirty = true;
            self.state_dirty = true;
            // A paused restore may already be visible while the engine is
            // still stopped. Let the engine apply Play in command order.
            self.engine.resume();
            return;
        }
        if self.queue.current_index().is_none() {
            if self.queue.is_empty() {
                return;
            }
            if !matches!(self.queue.next(QueueEndPolicy::Stop), Advance::Play(_)) {
                // The queue ran out: start it over, all of it, also when shuffled.
                self.queue.restart();
                if !matches!(self.queue.next(QueueEndPolicy::Stop), Advance::Play(_)) {
                    return;
                }
            }
        }
        self.start_current(self.deferred_position().unwrap_or_default(), false);
    }

    fn next(&mut self, mut steps: u16) {
        self.close_stream(StreamPhase::Skipped);
        let paused = self.is_paused();
        if self.pending_start.as_ref().is_some_and(|pending| pending.shown.is_some()) {
            // The engine is already one track ahead of what the listener hears.
            self.pending_start = None;
            steps -= 1;
        }
        // Walk in playback order, including automatic continuation. Only
        // prepare the engine and load lyrics once, at the destination.
        for _ in 0..steps {
            if matches!(self.repeat, Repeat::All | Repeat::Block) {
                let next = self.queue.successors(self.repeat).next();
                if let Some(index) = next {
                    self.queue.move_cursor_to(index);
                    continue;
                }
            }
            let advance = self.queue.next(self.queue_end());
            if !self.resolve_advance(advance) {
                return;
            }
        }
        self.start_current(Duration::ZERO, paused);
    }

    /// Goes to the first track of the next album of the queue.
    fn next_album(&mut self) {
        self.close_stream(StreamPhase::Skipped);
        let paused = self.is_paused();
        // While the engine's newest track is not heard yet, the album is the one heard.
        if let Some(shown) = self.pending_start.as_ref().and_then(|pending| pending.shown) {
            self.pending_start = None;
            if let Some(index) = self.queue.index_of(shown) {
                self.queue.move_cursor_to(index);
            }
        }
        let advance = self.queue.next_album(self.queue_end());
        if self.resolve_advance(advance) {
            self.start_current(Duration::ZERO, paused);
        }
    }

    /// Resolve an automatic continuation before starting the destination.
    fn resolve_advance(&mut self, advance: Advance) -> bool {
        let Advance::End(end) = advance else { return true };
        if self.album_to_continue_with(end).is_some_and(|album| {
            self.continue_with(album) && matches!(self.queue.next(QueueEndPolicy::Stop), Advance::Play(_))
        }) {
            return true;
        }
        self.stop_engine();
        self.queue_changed();
        false
    }

    /// Goes back by a track, or by an album with `by_album`.
    fn previous(&mut self, by_album: bool, steps: u16) {
        let paused = self.is_paused();
        let played = self.position().unwrap_or_default();
        // While the engine's newest track is not heard yet, "previous" is about the one
        // still heard: the queue goes back to it, and the engine needs a new start.
        let shown =
            self.pending_start.as_ref().and_then(|pending| pending.shown).and_then(|shown| self.queue.index_of(shown));
        let engine_on_current = match shown {
            Some(shown) => {
                self.pending_start = None;
                self.queue.move_cursor_to(shown);
                self.queue_changed();
                false
            }
            None => true,
        };
        let restart_after = self.config.playback.previous_restarts_after;
        let mut back = match by_album {
            true => self.queue.previous_album(played, restart_after),
            false => self.queue.previous_with_repeat(played, restart_after, self.repeat),
        };
        // Only the first step can use the elapsed time. The engine may
        // still report that same time until it processes the next seek.
        for _ in 1..steps {
            let earlier = self.queue.previous_with_repeat(Duration::ZERO, restart_after, self.repeat);
            if !matches!(earlier, Back::Play(_)) {
                break;
            }
            back = earlier;
        }
        self.go_back(back, paused, engine_on_current);
    }

    fn go_back(&mut self, back: Back, paused: bool, engine_on_current: bool) {
        match back {
            Back::Restart if self.engine_active && engine_on_current && self.can_restart_by_seeking() => {
                self.restart_listen();
                self.seek(Change::To(0));
            }
            Back::Restart | Back::Play(_) => {
                self.start_current(Duration::ZERO, paused);
            }
            Back::Nothing => {}
        }
    }

    /// The current track is played again from its start on purpose: what was heard is
    /// counted now, and hearing it again is a new listen that may count again.
    fn restart_listen(&mut self) {
        if let Some(listening) = self.listening.as_mut()
            && let Some(position) = self.engine.position().filter(|p| p.id == listening.id)
        {
            listening.listen.reached(position.time());
        }
        self.count_play();
        self.close_stream(StreamPhase::Skipped);
        if let Some(listening) = &mut self.listening {
            listening.listen = listening.listen.restarted();
            listening.stream = listening.stream.take().map(Run::restarted);
        }
    }

    /// A seek acts on the track the engine plays: when that one is not heard yet, its
    /// listen begins now, so that the seek is not counted as heard.
    fn reach_pending(&mut self) {
        if let Some(pending) = self.pending_start.take() {
            self.heard(pending);
        }
    }

    fn sequential(&self) -> bool {
        self.queue.current().and_then(|track| track.remote.as_ref()).is_some_and(|item| item.sequential)
    }

    fn can_restart_by_seeking(&self) -> bool {
        !self.sequential()
            && !self.shown_entry().is_some_and(|entry| {
                self.streams.borrow().get(&entry).is_some_and(|source| source.buffer_limit_reached())
            })
    }

    fn seek(&mut self, change: Change) {
        // During the output delay the waveform still belongs to the previous
        // song. A seek must never skip the beginning of its successor.
        if self.sequential() || self.pending_start.as_ref().is_some_and(|p| p.shown.is_some()) {
            return;
        }
        if !self.engine_active {
            // Stop leaves the track visible. An explicit seek prepares it
            // at the requested position, without turning playback back on.
            if let Some(index) = self.queue.current_index() {
                let target = self.initial_seek(index, self.deferred_position().unwrap_or_default(), change);
                if self.deferred_position().is_some() || !target.is_zero() {
                    self.start_current(target, true);
                }
            }
            return;
        }
        self.reach_pending();
        let Some(id) = self.current_engine_id() else { return };
        if let Some(listening) = self.listening.as_mut().filter(|l| l.id == id) {
            // The first timer tick may still be pending. Report the audio
            // already heard before clearing the mark for the seek.
            if let Some(now) = self.engine.position().filter(|p| p.id == id) {
                listening.listen.reached(now.time());
            }
            let started = listening.stream_update(StreamPhase::Started);
            listening.listen.seek_from(None);
            if let Some(update) = started {
                self.send(update);
            }
        }
        self.split_progress();
        // Once started, let the engine apply relative seeks in command order.
        // Its previous seek may not have been reported to the player yet.
        if self.awaiting_start.is_none() {
            let request = match change {
                Change::To(ms) => self.engine.seek_for(id, Duration::from_millis(ms.max(0).unsigned_abs())),
                Change::By(delta) => self.engine.seek_by_millis_for(id, delta),
            };
            self.pending_seek = Some(request);
            return;
        }

        // Until the first stream opens the engine can queue a seek but
        // cannot report a position. Keep the same target for relative seeks,
        // the saved session and the beginning of the listen.
        let start = self.start_position.map(|(_, at)| at).unwrap_or_default();
        let Some(index) = self.queue.current_index() else { return };
        let target = self.initial_seek(index, start, change);
        if let Some(entry) = self.awaiting_start
            && self.shown_entry() == Some(entry)
        {
            self.start_position = Some((entry, target));
            self.session_dirty = true;
            self.state_dirty = true;
        }
        self.pending_seek = Some(self.engine.seek_for(id, target));
    }

    fn initial_seek(&self, index: usize, start: Duration, change: Change) -> Duration {
        let ms = change.apply(i64::try_from(start.as_millis()).unwrap_or(i64::MAX));
        let target = Duration::from_millis(ms.max(0).unsigned_abs());
        if let Some(item) = self.queue.track(index).and_then(|t| t.remote.as_ref()) {
            return target.min(Duration::from_millis(item.duration_ms));
        }
        if let Some((_, track)) = self.queue.track(index).and_then(|track| self.catalog.queued(track))
            && track.duration_ms > 0
        {
            return target.min(Duration::from_millis(u64::from(track.duration_ms)));
        }
        target
    }

    fn apply_volume(&self) {
        let level = if self.muted { 0.0 } else { f32::from(self.volume) / 100.0 };
        // A cubic curve follows the ear: half way is about -18 dB.
        self.engine.set_volume(level * level * level);
    }

    // The output delay.

    /// Tells the engine the delay to allow for: the config's fixed delay, or the device's
    /// report with the correction kept for the device.
    fn apply_output_delay(&self) {
        self.engine.set_output_delay(match self.config.playback.output_delay {
            OutputDelaySetting::Auto => OutputDelay::Reported { correction_ms: self.delay_correction_ms },
            OutputDelaySetting::Fixed(ms) => OutputDelay::Fixed { ms },
        });
    }

    /// The engine opened an output, at start or after a device change: its correction
    /// applies from now on, and its report is logged once it arrives.
    fn output_opened(&mut self, device: honeyamp_audio::output::OutputInfo) {
        if self.output_device.as_ref().is_none_or(|old| old.name != device.name) {
            self.delay_correction_ms = self.data.output_delay_correction(&device.name);
        }
        self.output_device = Some(device);
        self.reported_latency = None;
        self.latency_logged = false;
        self.apply_output_delay();
    }

    fn output_delay_correction(&mut self, change: Change) {
        let Some(device) = self.output_device.as_ref().map(|d| d.name.clone()) else {
            self.notice("no output device has played yet, so there is none to correct the delay of".to_string());
            return;
        };
        let limit = i64::from(OutputDelaySetting::MAX_MS);
        let correction = change.apply(i64::from(self.delay_correction_ms)).clamp(-limit, limit) as i32;
        self.delay_correction_ms = correction;
        self.apply_output_delay();
        if let Err(error) = self.data.write(Write::OutputDelayCorrection { device, correction_ms: correction }) {
            self.error(format!("the output delay correction was not saved: {error}"));
        }
    }

    /// Takes in the latency the device reports, while playing: shown when it moved by
    /// [`LATENCY_STEP`] or more, logged once per device.
    fn follow_output_latency(&mut self) {
        let Some(reported) = self.engine.output_latency() else { return };
        let reported = Duration::from_millis((reported.as_secs_f64() * 1000.0).round() as u64);
        if self.reported_latency.is_none_or(|shown| shown.abs_diff(reported) >= LATENCY_STEP) {
            self.reported_latency = Some(reported);
            self.state_dirty = true;
        }
        if !self.latency_logged {
            self.latency_logged = true;
            log_output_latency(
                self.output_device.as_ref().map_or("the output", |d| d.name.as_str()),
                reported,
                self.config.playback.output_delay,
                self.delay_correction_ms,
                self.presentation_delay(),
            );
        }
    }

    /// The delay the positions and the spectrum allow for, as the state shows it: the
    /// engine's, from the report rounded to the millisecond.
    fn presentation_delay(&self) -> Duration {
        let limit = i64::from(OutputDelaySetting::MAX_MS);
        let ms = match self.config.playback.output_delay {
            OutputDelaySetting::Fixed(ms) => i64::from(ms),
            OutputDelaySetting::Auto => {
                let reported = self.reported_latency.map_or(0, |reported| reported.as_millis() as i64);
                reported + i64::from(self.delay_correction_ms)
            }
        };
        Duration::from_millis(ms.clamp(0, limit) as u64)
    }

    fn lyrics_target(&self) -> Option<String> {
        if self.external_session.is_some() {
            return self.external_lyrics.as_ref().map(|song| song.key.to_string());
        }
        self.shown_index().and_then(|index| self.queue.track(index)).map(|track| track.key.clone())
    }

    fn lyrics_choice(&mut self) -> Option<(String, bool, bool)> {
        let Some(key) = self.lyrics_target() else {
            let message =
                if self.external_session.is_some() { "player-lyrics-device" } else { "player-lyrics-source-stopped" };
            self.notice(tr(message).into());
            return None;
        };
        let (local_only, forced) = self.data.lyrics_preference(&key);
        Some((key, local_only, forced))
    }

    fn lyric_choice_changed(&mut self, target: &str, local: bool, forced: bool) {
        let key = target.parse::<TrackKey>().ok();
        if let (Some(gate), Some(key)) = (&self.gate, key) {
            gate.lyric_choices.lock().unwrap_or_else(PoisonError::into_inner).insert(key, (local, forced));
        }
        self.lyrics_edited(target);
        if let Some(key) = key {
            self.lyric_change(key, false);
        }
    }

    fn lyrics_edited(&mut self, key: &str) {
        if self.external_session.is_some() {
            self.publish_external_lyrics(true);
            // The same song can also be queued from this service.
            if self.shown_index().and_then(|i| self.queue.track(i)).is_none_or(|track| track.key != key) {
                return;
            }
        }
        self.publish_lyrics();
    }

    fn force_instrumental(&mut self) {
        let Some((track, local_only, forced)) = self.lyrics_choice() else { return };
        let value = match (forced, local_only) {
            (false, false) => "instrumental",
            (false, true) => "instrumental-local",
            (true, false) => LyricsChoice::Auto.name(),
            (true, true) => LyricsChoice::Local.name(),
        };
        let key = lyrics_source_setting(&track);
        if let Err(error) = self.data.write(Write::Setting { key, value: value.into() }) {
            self.error(honeyamp_i18n::format("player-lyrics-source-error", &[("error", error.to_string().into())]));
            return;
        }
        self.lyric_choice_changed(&track, local_only, !forced);
        self.notice(
            tr(if !forced {
                "app-instrumental"
            } else if local_only {
                "player-lyrics-local"
            } else {
                "player-lyrics-auto"
            })
            .into(),
        );
    }

    fn lyrics_source(&mut self, choice: LyricsChoice) {
        let Some((target, local_only, forced)) = self.lyrics_choice() else { return };
        if forced {
            self.notice(tr("app-instrumental").into());
            return;
        }
        if choice == LyricsChoice::Local
            && self.external_session.is_none()
            && let Some(track) = self.shown_index().and_then(|index| self.queue.track(index))
            && track.remote.is_none()
        {
            let library = self.catalog.library();
            let local = self.catalog.queued(track).and_then(|(id, _)| {
                Self::lyrics_store_for(self.lyrics.as_ref(), self.playing_lyrics.as_ref(), library, id)?
                    .get(library, id)
                    .ok()
                    .flatten()
            });
            let Some(lines) = local else {
                self.notice(tr("player-lyrics-no-local").into());
                return;
            };
            if self.config.playback.synced_lyrics_only && !lines.is_synced() {
                self.notice(tr("player-lyrics-untimed-local").into());
                return;
            }
        }
        if local_only != (choice == LyricsChoice::Local) {
            let key = lyrics_source_setting(&target);
            if let Err(error) = self.data.write(Write::Setting { key, value: choice.name().into() }) {
                self.error(honeyamp_i18n::format("player-lyrics-source-error", &[("error", error.to_string().into())]));
                return;
            }
            self.lyric_choice_changed(&target, choice == LyricsChoice::Local, false);
        }
        self.notice(match choice {
            LyricsChoice::Local => tr("player-lyrics-local").into(),
            LyricsChoice::Auto => tr("player-lyrics-auto").into(),
        });
    }

    fn lyrics_offset(&mut self, change: Change) {
        let Some(key) = self.lyrics_target() else { return };
        let synced = if self.external_session.is_some() {
            self.external_lyrics.as_ref().is_some_and(|song| song.synced)
        } else {
            self.synced_track.is_some_and(|track| track.to_string() == key)
        };
        if !synced {
            return;
        }
        let offset = change.apply(self.data.lyric_offset(&key)).clamp(-MAX_LYRIC_OFFSET_MS, MAX_LYRIC_OFFSET_MS);
        match self.data.write(Write::LyricOffset { track: key.clone(), offset_ms: offset }) {
            Ok(()) => self.lyrics_edited(&key),
            Err(error) => {
                self.error(honeyamp_i18n::format("player-lyrics-offset-error", &[("error", error.to_string().into())]))
            }
        }
    }

    /// Plays `target`; a lyric line from its line when `from_line` is set, else from the
    /// start of its track.
    fn play_target(&mut self, target: Target, from_line: bool, file: Option<&Path>) {
        let library = self.catalog.library().clone();
        let (albums, start, position) = match &target {
            Target::Album(key) => (self.catalog.album(*key).into_iter().collect(), None, Duration::ZERO),
            Target::Track(key) | Target::LyricLine { track: key, .. } => {
                let Some((album, start)) = self.track_in_album(*key, file) else {
                    self.notice(format!("{key} is not in the library"));
                    return;
                };
                let position = match &target {
                    Target::LyricLine { time, .. } if from_line => {
                        let offset = self.data.lyric_offset(&key.to_string());
                        apply_user_offset(u32::try_from(time.as_millis()).unwrap_or(u32::MAX), offset)
                    }
                    _ => Duration::ZERO,
                };
                (vec![album], Some(start), position)
            }
            Target::Artist(_) | Target::Year(_) | Target::Genre(_) => (self.albums_of(&target), None, Duration::ZERO),
        };
        let Some((&first, rest)) = albums.split_first() else {
            self.notice("nothing to play: it is not in the library".to_string());
            return;
        };
        let tracks = self.catalog.queue_tracks(first);
        if library.album(first).is_none() || tracks.is_empty() || start.is_some_and(|i| i >= tracks.len()) {
            return;
        }
        self.switch_library("");
        if self.queue.play_album(tracks, start).is_err() {
            return;
        }
        for &album in rest {
            let _ = self.queue.insert_album(self.catalog.queue_tracks(album), Placement::End);
        }
        self.carried = None;
        self.start_current(position, false);
    }

    /// The albums a target of several albums stands for, in the order they play; one
    /// album for an album, a track or a lyric line.
    fn albums_of(&self, target: &Target) -> Vec<AlbumId> {
        match target {
            Target::Album(key) => self.catalog.album(*key).into_iter().collect(),
            Target::Track(key) | Target::LyricLine { track: key, .. } => {
                self.track_in_album(*key, None).map(|(album, _)| album).into_iter().collect()
            }
            Target::Artist(key) => self.catalog.artist_albums(*key),
            Target::Year(year) => self.catalog.year_albums(*year),
            Target::Genre(genre) => self.catalog.genre_albums(genre),
        }
    }

    /// The album of a track and the track's index in it.
    fn track_in_album(&self, key: TrackKey, file: Option<&Path>) -> Option<(AlbumId, usize)> {
        let library = self.catalog.library();
        let id = match file {
            Some(file) => self.catalog.track_at_file(key, file)?,
            None => self.catalog.track(key)?,
        };
        let album_id = library.track(id)?.album;
        let album = library.album(album_id)?;
        Some((album_id, id.index().checked_sub(album.first_track as usize)?))
    }

    /// Resolve every item against the same catalog before changing the queue.
    fn resolve_selection(
        &self,
        targets: impl ExactSizeIterator<Item = (Target, Option<PathBuf>)>,
    ) -> Option<Vec<Selection>> {
        if targets.len() == 0 {
            return None;
        }
        targets
            .map(|(target, path)| match target {
                Target::Album(key) if path.is_none() => {
                    let album = self.catalog.library().album(self.catalog.album(key)?)?;
                    let tracks =
                        album.track_ids().map(|id| self.catalog.queue_track(id)).collect::<Option<Vec<_>>>()?;
                    (!tracks.is_empty()).then_some(Selection::Album(tracks))
                }
                Target::Track(key) => {
                    let id = match path {
                        Some(path) => self.catalog.track_at_file(key, &path)?,
                        None => self.catalog.track(key)?,
                    };
                    Some(Selection::Track(self.catalog.queue_track(id)?))
                }
                _ => None,
            })
            .collect()
    }

    fn play_tracks(
        &mut self,
        library: Option<String>,
        name: Option<String>,
        tracks: impl ExactSizeIterator<Item = (Option<crate::queue::PlaylistOrigin>, crate::store::PlaylistTrack)>,
        placement: Option<Placement>,
    ) {
        if !self.config.library.playlists {
            return self.error(crate::store::PlaylistError::Disabled.to_string());
        }
        self.apply_tracks(library, name, tracks, 0, placement)
    }

    // A local key no longer identifies the plugin that resolved it. Keep the
    // grant check at the batch boundary, even for an entirely local window.
    fn resolve_collection(
        &self,
        collection: &QueueCollection,
        tracks: Vec<crate::store::PlaylistTrack>,
    ) -> Result<Vec<Track>, String> {
        let (provider, digest) = &collection.source;
        let grant = self.stream_grants.as_ref().and_then(|grants| grants.get(provider));
        if provider.is_empty() || grant.is_none_or(|g| g.digest != *digest || g.session != collection.list.session) {
            return Err(tr("plugins-stream-unavailable").into());
        }
        tracks
            .into_iter()
            .map(|item| {
                if let crate::store::PlaylistTrack::Stream(remote) = &item
                    && remote.provider != *provider
                {
                    return Err(tr("plugins-stream-unavailable").into());
                }
                self.resolve_queue_track(item)
            })
            .collect()
    }

    fn resolve_queue_track(&self, item: crate::store::PlaylistTrack) -> Result<Track, String> {
        use crate::store::PlaylistTrack;
        let key = match item {
            PlaylistTrack::Local(key) => key,
            PlaylistTrack::Stream(remote) if self.stream_enabled(&remote) => return Ok(remote.queued()),
            _ => return Err(tr("plugins-stream-unavailable").into()),
        };
        let Some(track) = self.catalog.playlist_track(key).and_then(|id| self.catalog.queue_track(id)) else {
            return Err(format!("{key} is not in the library"));
        };
        if !self.catalog.is_reachable(&track.path) {
            return Err(format!("{key} is offline"));
        }
        Ok(track)
    }

    fn apply_tracks(
        &mut self,
        library: Option<String>,
        name: Option<String>,
        tracks: impl ExactSizeIterator<Item = (Option<crate::queue::PlaylistOrigin>, crate::store::PlaylistTrack)>,
        start: usize,
        placement: Option<Placement>,
    ) {
        if tracks.len() == 0 {
            return self.error("the playlist is empty".into());
        }
        if start >= tracks.len() {
            return self.error("the selected track is no longer available".into());
        }
        let mut selection = Vec::with_capacity(tracks.len());
        for (origin, item) in tracks {
            match self.resolve_queue_track(item) {
                Ok(track) => selection.push((origin, track)),
                Err(error) => return self.error(error),
            }
        }
        let selection = match name {
            Some(name) => vec![Selection::Playlist(name, selection)],
            None => selection.into_iter().map(|(_, track)| Selection::Track(track)).collect(),
        };
        self.apply_selection(library.as_deref().unwrap_or_default(), selection, start, placement);
    }

    fn selection(
        &mut self,
        library: &str,
        targets: impl ExactSizeIterator<Item = (Target, Option<PathBuf>)>,
        placement: Option<Placement>,
    ) {
        let Some(selection) = self.resolve_selection(targets) else {
            self.notice("the selection is no longer available".to_string());
            return;
        };
        self.apply_selection(library, selection, 0, placement);
    }

    fn apply_selection(
        &mut self,
        library: &str,
        selection: Vec<Selection>,
        start: usize,
        placement: Option<Placement>,
    ) {
        if placement.is_none() {
            self.switch_library(library);
        }
        self.queue.apply_selection(selection, placement);
        if placement.is_some() {
            self.sync_engine();
        } else {
            if start != 0 {
                self.queue.move_cursor_to(start);
            }
            if !library.is_empty() && self.queue.shuffle() == crate::queue::Shuffle::Tracks {
                self.queue.set_shuffle(crate::queue::Shuffle::Tracks);
            }
            self.paused_at_zero_volume = false;
            self.carried = None;
            self.start_current(Duration::ZERO, false);
        }
    }

    fn enqueue(&mut self, target: Target, placement: Placement) {
        let queued = match target {
            Target::Album(key) => self
                .catalog
                .album(key)
                .is_some_and(|album| self.queue.insert_album(self.catalog.queue_tracks(album), placement).is_ok()),
            Target::Track(key) | Target::LyricLine { track: key, .. } => {
                match self.catalog.track(key).and_then(|id| self.catalog.queue_track(id)) {
                    Some(track) => {
                        self.queue.insert_track(track, placement);
                        true
                    }
                    None => false,
                }
            }
            Target::Artist(_) | Target::Year(_) | Target::Genre(_) => {
                let albums = self.albums_of(&target);
                let tracks = albums.into_iter().map(|album| self.catalog.queue_tracks(album));
                if placement == Placement::Next {
                    self.queue.insert_albums_next(tracks)
                } else {
                    let mut any = false;
                    for album in tracks {
                        any |= self.queue.insert_album(album, placement).is_ok();
                    }
                    any
                }
            }
        };
        if queued {
            self.sync_engine();
        } else {
            self.notice("nothing was queued: it is not in the library".to_string());
        }
    }

    fn remove(&mut self, entries: &[EntryId]) {
        if self.queue.remove_entries(entries) {
            self.move_on();
        } else {
            self.sync_engine();
        }
    }

    /// The current track left the queue: play what follows it, or stop. Its listen ends
    /// with the engine's report that it was left.
    fn move_on(&mut self) {
        if !self.engine_active {
            self.queue_changed();
            return;
        }
        let paused = self.is_paused();
        match self.queue.next(QueueEndPolicy::Stop) {
            Advance::Play(_) => self.start_current(Duration::ZERO, paused),
            Advance::End(_) => {
                self.stop_engine();
                self.queue_changed();
            }
        }
    }

    fn set_config(&mut self, mut config: Config) {
        if config.views.is_empty() {
            // A config read from a file always has views; one built in code may not.
            config.views = crate::config::default_views();
        }
        let recovering = self.config.startup_fallback;
        let roots = config.library.resolved_roots();
        if !config.startup_fallback && (recovering || roots != self.config.library.resolved_roots()) {
            self.pending_resume = None;
            self.job(LibraryJob::SetRoots(roots));
        }
        let playlists_open = self.config.playlist_index() == Some(self.view_index);
        let views_changed =
            config.views != self.config.views || config.playlist_index() != self.config.playlist_index();
        let view_name = self.view.name.clone();
        if self.config.network.private_server != config.network.private_server
            && let Some(gate) = &mut self.gate
        {
            gate.set_server(config.network.private_server.clone());
            self.streams.get_mut().clear();
            if self.engine_active && self.queue.current().is_some_and(|track| track.remote.is_some()) {
                self.suspend_stream();
            } else if self.queue.tracks().any(|track| track.remote.is_some()) {
                self.refresh_streams(true);
            }
        }
        if !config.network.stream_analysis || config.network.audio_cache_gib == 0 {
            for source in self.streams.get_mut().values() {
                source.cancel_analysis();
            }
        }
        if self.config.network != config.network {
            self.preload.cancel();
            self.queue_dirty = true;
        }
        let synced_only_changed = self.config.playback.synced_lyrics_only != config.playback.synced_lyrics_only;
        let publish = self.publish.clone();
        self.media_cache.set_limit_then(config.network.audio_cache_gib, move || publish(Update::AudioCacheTrimmed));
        self.config = config;
        if recovering {
            self.restore_history_sync();
        }
        if self.history_worker.as_ref().is_some_and(|worker| !self.can_sync_to(Path::new(&worker.root))) {
            self.set_history_sync(None, true);
        }
        let old_setup = self.setup_status;
        self.reload_preferences();
        self.search.set_filter_order(self.ui.filter_order);
        self.apply_network(old_setup);
        if synced_only_changed {
            self.search.set_synced_lyrics_only(self.config.playback.synced_lyrics_only);
            if self.setup_status == old_setup {
                self.publish_lyrics();
                self.publish_external_lyrics(false);
            }
        }
        self.artist_pictures.set(self.ui.artist_pictures);
        if views_changed {
            self.view_index = if playlists_open {
                self.config.playlist_index().unwrap_or(0)
            } else {
                self.config.tab_names().iter().position(|v| v.eq_ignore_ascii_case(&view_name)).unwrap_or(0)
            };
            self.publish_view(true);
        }
        self.apply_output_delay();
        self.sync_engine();
    }

    // The library.

    fn rescan(&mut self) {
        self.reread_lyrics_cache = true;
        self.job(LibraryJob::Rescan(None));
    }

    fn library(&mut self, message: LibraryMessage) {
        self.state_dirty = true;
        match message {
            LibraryMessage::Opened { catalog, scanning, moves } => {
                let profile_ready = self.follow_recordings(moves);
                let empty = catalog.albums().is_empty();
                self.set_catalog(catalog);
                if !scanning && profile_ready {
                    self.caches_after_scan(automatic::Scope::All);
                }
                // An empty cache means the first scan is still to come: restore after it.
                if !empty && profile_ready {
                    self.restore_session(scanning);
                }
            }
            LibraryMessage::Versions(versions) => {
                // A scan can finish while the profile is locked. The snapshot
                // keeps its choices until we can merge them on a later start.
                let Some(saved) = self.data.persistent_reader().and_then(|store| store.setting(TRACK_VERSIONS).ok())
                else {
                    return;
                };
                let Ok(mut profile) =
                    saved.as_deref().map(serde_json::from_str::<honeyamp_library::TrackVersions>).transpose()
                else {
                    self.error("could not read the saved FLAC versions".into());
                    return;
                };
                let profile = profile.get_or_insert_default();
                if profile.include_cached(&versions) {
                    match serde_json::to_string(profile) {
                        Ok(value) => self.save_setting(TRACK_VERSIONS, value),
                        Err(error) => self.error(format!("could not save the FLAC versions: {error}")),
                    }
                }
            }
            LibraryMessage::Failed(error) => self.error(format!("the library cannot be opened: {error}")),
            LibraryMessage::Scanning => self.automatic.scanning = true,
            LibraryMessage::Rescanned { catalog, summary, moves, caches } => {
                let reread = std::mem::take(&mut self.reread_lyrics_cache);
                if reread && let Some(online) = &mut self.online_lyrics {
                    online.forget_all();
                }
                let profile_ready = self.follow_recordings(moves);
                if profile_ready
                    && (catalog.library().generation() != self.catalog.library().generation() || self.restore.is_some())
                    && let Err(error) = self.data.write(Write::ReclaimKeys(catalog.clone()))
                {
                    self.error(format!("could not update the names of retagged tracks: {error}"));
                }
                // A drive may have come back since the worker last checked its journal.
                if let Some(worker) = &self.history_worker {
                    let _ = worker.wake.try_send(());
                }
                // A new library, or the same one with other roots reachable.
                let availability_changed = !catalog.same_availability(&self.catalog);
                if catalog.library().generation() != self.catalog.library().generation() || availability_changed {
                    self.set_catalog(catalog);
                } else if reread {
                    self.publish_lyrics();
                    self.request_index();
                }
                if profile_ready {
                    let scope = if availability_changed { automatic::Scope::All } else { caches };
                    self.caches_after_scan(scope);
                    self.restore_session(false);
                }
                self.send(Update::Event(PlayerEvent::LibraryScanned(summary)));
            }
            LibraryMessage::Coloured(catalog) => {
                if catalog.same_availability(&self.catalog) {
                    // The same library with colours: the interface sent them and has them,
                    // so the view is not published again; the queue and the state pick
                    // them up.
                    self.catalog = catalog;
                    self.queue_view = Arc::default();
                    self.queue_dirty = true;
                } else {
                    self.set_catalog(catalog);
                }
            }
            // A drive came or went: other copies may be the ones to play now.
            LibraryMessage::Availability(catalog) => {
                self.set_catalog(catalog);
                self.caches_after_scan(automatic::Scope::All);
            }
            LibraryMessage::SessionFiles { request, files } => self.checked_resume(&request, &files),
            LibraryMessage::Task(progress) => self.send(Update::Task(progress)),
            LibraryMessage::Lyrics(lyrics) => {
                if lyrics.is_for(self.catalog.library()) {
                    self.lyrics = Some(lyrics);
                    self.playing_lyrics = None;
                    self.state_dirty = true;
                    self.publish_lyrics();
                    self.request_index();
                }
            }
            LibraryMessage::Indexed { generation } => {
                self.send(Update::Event(PlayerEvent::SearchReady { generation }));
                self.search.refresh();
            }
            LibraryMessage::Notice(text) => self.notice(text),
        }
    }

    // A provisional catalog can be browsed while the profile is busy, but
    // must not take over a queue that was waiting for a file or a reader.
    fn follow_recordings(&mut self, moves: Option<honeyamp_library::KeyMoves>) -> bool {
        let Some(moves) = moves else {
            if let Some(pending) = &mut self.restore {
                pending.wait_for_scan();
            }
            return false;
        };
        if !moves.is_empty() {
            self.move_keys(moves);
        }
        true
    }

    /// Follow confirmed tag corrections in live queues and saved user data.
    fn move_keys(&mut self, moves: honeyamp_library::KeyMoves) {
        let tracks: HashMap<String, String> =
            moves.tracks.iter().map(|(old, new)| (old.to_string(), new.to_string())).collect();
        let albums: HashMap<String, String> =
            moves.albums.iter().map(|(old, new)| (old.to_string(), new.to_string())).collect();
        for listening in self.listening.iter_mut().chain(&mut self.carried) {
            listening.listen.move_keys(&tracks, &albums);
        }
        let rename = |track: &mut crate::queue::Track| {
            follow_split(track, &moves.split_files);
            if let Some(new) = tracks.get(&track.key) {
                track.key = new.clone();
            }
            if let Some(new) = albums.get(&track.album_key) {
                track.album_key = new.clone();
            }
            true
        };
        self.queue.retain_tracks(rename);
        for (queue, _) in self.parked.values_mut() {
            queue.retain_tracks(rename);
        }
        if let Some(pending) = &mut self.pending_resume {
            pending.queue.retain_tracks(rename);
        }
        if let Some(undo) = &mut self.undo {
            undo.queue.retain_tracks(rename);
        }
        if let Some(pending) = &mut self.restore {
            pending.remember(tracks);
            pending.split_files.extend(moves.split_files.clone());
        }
        for (old, new) in &moves.albums {
            if let Some(time) = self.last_played.remove(old) {
                let kept = self.last_played.entry(*new).or_insert(time);
                *kept = (*kept).max(time);
            }
        }
        if let Some(gate) = &self.gate {
            let mut choices = gate.lyric_choices.lock().unwrap_or_else(PoisonError::into_inner);
            for (old, new) in &moves.tracks {
                if let Some(choice) = choices.remove(old) {
                    choices.insert(*new, choice);
                }
            }
        }
        if let Err(error) = self.data.write(Write::MoveKeys(moves)) {
            self.error(format!("the plays of retagged tracks were not moved to their new keys: {error}"));
        }
        self.session_dirty = true;
    }

    /// Takes up a new version of the library, or the same library with other roots
    /// reachable: the queue is matched to it by stable keys (a queued track keeps the copy
    /// it plays while that file is there and reachable, and moves to the chosen copy
    /// otherwise), the view and the search index are rebuilt.
    fn set_catalog(&mut self, catalog: Arc<Catalog>) {
        let shown = self.shown_index().and_then(|i| self.queue.entry_id(i));
        self.catalog = catalog;
        self.queue_view = Arc::default();
        // Files may have changed: peaks are read from the cache again when needed.
        self.peaks.get_mut().clear();
        if self.lyrics.as_ref().is_some_and(|lyrics| !lyrics.is_for(self.catalog.library())) {
            self.lyrics = None;
        }
        let current_path = self.queue.current().map(|track| track.path.clone());
        let before = self.queue.len();
        let catalog = self.catalog.clone();
        if let Some(undo) = &mut self.undo {
            undo.queue.retain_tracks(|track| remap(&catalog, track));
        }
        let current_removed = self.queue.retain_tracks(|track| remap(&catalog, track));
        let dropped = before - self.queue.len();
        if dropped > 0 {
            self.notice(format!("{dropped} queued tracks are no longer in the library and were removed"));
        }
        if current_removed {
            self.move_on();
        } else if self.engine_active && self.queue.current().map(|track| &track.path) != current_path.as_ref() {
            // The playing file moved: carry on from the same place in its new location,
            // with the same listen.
            self.reach_pending();
            let progress = self.current_progress();
            let position = progress.as_ref().map(|p| p.position).unwrap_or_default();
            let paused = self.is_paused();
            if let Some(mut listening) = self.listening.take() {
                let heard = progress.filter(|p| p.listen.is_some()).map(|p| p.position);
                listening.listen.seek_from(heard);
                self.carried = Some(listening);
            }
            self.failed.clear();
            self.start_playback(position, paused);
        } else {
            self.sync_engine();
        }
        self.publish_view(true);
        // A rescan delivers the replacement lyrics just after the catalog. Clearing
        // the same entry in between would lose the listener's reading position.
        if self.lyrics.is_some() || shown != self.shown_index().and_then(|i| self.queue.entry_id(i)) {
            self.publish_lyrics();
        }
        self.request_index();
    }

    fn request_index(&mut self) {
        self.pending_lyrics.clear();
        self.lyrics_due = None;
        let lyrics = self.lyrics.clone().filter(|lyrics| lyrics.is_for(self.catalog.library()));
        let track_plays = self.data.track_play_counts();
        let album_plays = self.data.album_play_counts();
        let preferences = self.data.lyrics_preferences();
        self.job(LibraryJob::Index(IndexJob {
            catalog: self.catalog.clone(),
            lyrics,
            cache: LyricsCache::new(&self.cache_dir),
            preferences,
            sync: self.ui.lyrics_sync,
            track_plays,
            album_plays,
        }));
    }

    fn load_last_played(&mut self) -> HashMap<AlbumKey, SystemTime> {
        match self.data.albums_last_played() {
            Ok(last) => last.into_iter().filter_map(|(key, time)| Some((key.parse().ok()?, time))).collect(),
            Err(error) => {
                self.error(format!("the listening history cannot be read: {error}"));
                HashMap::new()
            }
        }
    }

    // The session.

    fn switch_library(&mut self, library: &str) {
        if self.playing_library == library {
            return;
        }
        if !self.queue.is_empty() || (self.session_dirty && self.restore.is_none()) {
            self.session_dirty = true;
            let saved = self.before_edit();
            self.parked.insert(self.playing_library.clone(), (saved.queue, saved.position));
        }
        self.save_session();
        self.parked.remove(library);
        self.playing_library = library.to_owned();
        self.restore = None;
        self.undo = None;
        self.session_queue = None;
        self.paused_at_zero_volume = false;
        self.carried = None;
    }

    fn library_enabled(&self, library: &str) -> bool {
        library.is_empty() || self.stream_grants.as_ref().is_some_and(|grants| grants.contains_key(library))
    }

    fn resume_library(&mut self, library: String) {
        if !self.library_enabled(&library) {
            return self.error(tr("plugins-stream-unavailable").into());
        }
        if library == self.playing_library && self.queue.is_empty() && self.session_dirty {
            return self.notice(tr("player-no-saved-queue").into());
        }
        if library == self.playing_library && !self.queue.is_empty() {
            self.paused_at_zero_volume = false;
            self.play();
            return;
        }
        let (mut queue, position) = match self.parked.get(&library) {
            Some(saved) => saved.clone(),
            None => match self.data.load_session(Some(&library)) {
                Some(Ok(Some(saved))) => {
                    let (_, session) = restore::resolve_files(&self.catalog, saved);
                    match Queue::from_snapshot(session.queue, fastrand::Rng::new()) {
                        Ok(queue) => (queue, session.position),
                        Err(error) => return self.error(format!("the last session cannot be restored: {error}")),
                    }
                }
                Some(Err(error)) => return self.error(format!("the last session cannot be restored: {error}")),
                _ => return self.notice(tr("player-no-saved-queue").into()),
            },
        };
        if let Some(grants) = &self.stream_grants {
            queue.upgrade_streams(grants);
        }
        let before = queue.len();
        if before == 0 {
            return self.notice(tr("player-no-saved-queue").into());
        }
        let removed = queue.retain_tracks(|track| remap(&self.catalog, track));
        if removed || queue.is_empty() || queue.len() * 2 < before {
            return self.notice(tr("player-saved-tracks-unavailable").into());
        }
        let files: HashSet<_> = queue.tracks().filter(|t| t.remote.is_none()).map(|t| t.path.clone()).collect();
        if files.is_empty() {
            self.install_resume(&library, queue, position);
            return;
        }
        let library = Arc::from(library);
        let job = LibraryJob::CheckSession { request: Arc::downgrade(&library), files };
        if self.jobs.send(job).is_err() {
            return self.notice(tr("player-saved-tracks-unavailable").into());
        }
        self.pending_resume = Some(PendingResume { library, queue, position, original_len: before });
    }

    fn checked_resume(&mut self, request: &Arc<str>, files: &HashSet<PathBuf>) {
        let Some(mut pending) = self.pending_resume.take_if(|pending| Arc::ptr_eq(&pending.library, request)) else {
            return;
        };
        if !self.library_enabled(request) {
            return self.error(tr("plugins-stream-unavailable").into());
        }
        // A scan may have finished while the check waited behind it. Count
        // occurrences against the original queue, even when several share a file.
        let removed = pending.queue.retain_tracks(|track| {
            remap(&self.catalog, track) && (track.remote.is_some() || files.contains(&track.path))
        });
        if removed || pending.queue.len() * 2 < pending.original_len {
            return self.notice(tr("player-saved-tracks-unavailable").into());
        }
        let previous = self.playing_library.clone();
        self.install_resume(request, pending.queue, pending.position);
        if previous != self.playing_library {
            self.save_session();
        }
    }

    fn install_resume(&mut self, library: &str, mut queue: Queue, position: Duration) {
        if queue.current_index().is_none() && !matches!(queue.next(QueueEndPolicy::Stop), Advance::Play(_)) {
            queue.restart();
            queue.next(QueueEndPolicy::Stop);
        }
        if let Some(track) = queue.current() {
            if let Some(item) = &track.remote {
                if !self.stream_enabled(item) {
                    return self.error(tr("plugins-stream-unavailable").into());
                }
            } else if !self.catalog.is_reachable(&track.path) {
                return self.notice(tr("player-saved-tracks-unavailable").into());
            }
        }
        self.switch_library(library);
        self.queue.install_session(queue);
        self.start_current(position, false);
    }

    fn save_session(&mut self) {
        self.next_save = Instant::now() + self.session_interval;
        // Until the saved session was taken up, it is the one worth keeping.
        if !self.session_dirty || self.restore.is_some() {
            return;
        }
        // Every write can stand alone if it supersedes a pending save. Share
        // the immutable rows across saves, even when only the cursor moved.
        let queue = self
            .session_queue
            .take()
            .filter(|saved| self.queue.matches_contents(saved))
            .unwrap_or_else(|| Arc::new(self.queue.snapshot()));
        self.session_queue = Some(queue.clone());
        let mut cursor = self.queue.cursor();
        let position = self.position();
        // During the output delay the engine can be one track ahead of what is heard.
        // Save the position with its own entry, preserving the shuffled play order.
        if position.is_some()
            && let Some(shown) = self.shown_index().filter(|&i| Some(i) != self.queue.current_index())
            && let Some(at) = queue.order.iter().position(|&i| i == shown)
        {
            cursor = Cursor::At(at);
        }
        let session = Write::Session {
            library: self.playing_library.clone(),
            queue,
            cursor,
            position: position.unwrap_or_default(),
        };
        if let Err(error) = self.data.write(session) {
            self.error(format!("the session was not saved: {error}"));
        } else {
            self.session_dirty = false;
        }
    }

    fn shutdown(&mut self) {
        self.close_stream(StreamPhase::Stopped);
        if let Some(listening) = self.listening.as_mut()
            && let Some(position) = self.engine.position().filter(|p| p.id == listening.id)
        {
            listening.listen.reached(position.time());
        }
        self.count_play();
        self.history_worker = None;
        self.save_session();
        if self.data.file().is_some()
            && let Err(error) = self.data.write(Write::RememberRecordings(self.catalog.clone()))
        {
            self.error(format!("could not save the FLAC recordings: {error}"));
        }
        self.data.shutdown(USER_DATA_PATIENCE);
        self.waveforms.cancel();
        // Stops the cache build and waits for it: a waveform or a cover at most.
        self.cache_build = None;
        if let Some(library) = self.library_thread.take() {
            library.stop(&self.jobs, LIBRARY_PATIENCE);
        }
    }
}

impl Drop for Core {
    fn drop(&mut self) {
        // Without a regular shutdown (a panic in it), the library thread still has to end.
        if let Some(library) = self.library_thread.take() {
            library.stopping.store(true, std::sync::atomic::Ordering::Release);
            let _ = self.jobs.send(LibraryJob::Shutdown);
        }
    }
}

/// Writes the latency the system reports for an output device to standard error, once per
/// device opening, in the form of the app's log: a tester with Bluetooth headphones can
/// then tell how far the report is from what they hear.
fn log_output_latency(
    device: &str,
    reported: Duration,
    setting: OutputDelaySetting,
    correction_ms: i32,
    delay: Duration,
) {
    let source = match setting {
        OutputDelaySetting::Auto => format!("the report with a correction of {correction_ms:+} ms"),
        OutputDelaySetting::Fixed(ms) => format!("output_delay = {ms}"),
    };
    eprintln!(
        "honeyamp: output {device:?}: the system reports a latency of {} ms; lyrics and visuals are \
         delayed by {} ms ({source})",
        reported.as_millis(),
        delay.as_millis()
    );
}

fn load_repeat(data: &mut UserData) -> Repeat {
    data.setting(REPEAT_SETTING).as_deref().and_then(Repeat::from_name).unwrap_or_default()
}

fn load_volume(data: &mut UserData) -> (u8, bool) {
    let volume = data.setting(VOLUME_SETTING).and_then(|value| value.parse::<u8>().ok()).map_or(100, |v| v.min(100));
    (volume, data.protected_flag(MUTED_SETTING, false, true))
}

/// The interface settings: as stored, or the defaults with the config's waveform and
/// spectrum.
fn load_ui(data: &mut UserData, config: &Config) -> UiSettings {
    let mut flag = |key: &str, default: bool| data.setting(key).map_or(default, |value| value == "true");
    let format_info = flag(FORMAT_INFO_SETTING, false);
    let waveform = flag(WAVEFORM_SETTING, config.appearance.waveform);
    let spectrum = flag(SPECTRUM_SETTING, config.appearance.spectrum);
    let artist_pictures = data.protected_flag(ARTIST_PICTURES_SETTING, config.appearance.artist_pictures, false);
    let zoom = data
        .setting(ZOOM_SETTING)
        .and_then(|value| value.parse::<u16>().ok())
        .map_or(UiSettings::DEFAULT_ZOOM, |zoom| zoom.clamp(UiSettings::MIN_ZOOM, UiSettings::MAX_ZOOM));
    let ui_scale = data
        .setting(UI_SCALE_SETTING)
        .and_then(|value| value.parse::<u16>().ok())
        .unwrap_or(config.appearance.ui_scale)
        .clamp(75, 150);
    // Older profiles with no explicit choice have always used Glow.
    let visual_name = data.setting(LYRICS_VISUAL_SETTING).or_else(|| data.setting(crate::store::DEFAULT_VISUAL));
    let mut lyrics_visual = visual_name.as_deref().and_then(LyricsVisual::from_stored).unwrap_or(LyricsVisual::Glow);
    if visual_name.as_deref() == Some("bars") {
        lyrics_visual = LyricsVisual::Off;
        if data.setting(LYRICS_BARS_SETTING).is_none() {
            let _ = data.write(Write::Setting { key: LYRICS_BARS_SETTING.into(), value: "true".into() });
        }
    }
    let lyrics_bars = data.setting(LYRICS_BARS_SETTING).as_deref() == Some("true");
    let filter_order = data
        .setting(FILTER_ORDER_SETTING)
        .and_then(|name| FilterOrder::from_name(&name))
        .unwrap_or(config.appearance.filter_order);
    let power =
        data.setting(POWER_SETTING).and_then(|name| PowerSetting::from_name(&name)).unwrap_or(config.appearance.power);
    let network = data.protected_flag(NETWORK_SETTING, config.network.enabled, false);
    let musicbrainz_warnings =
        data.setting(MUSICBRAINZ_WARNINGS_SETTING).map_or(config.library.musicbrainz_warnings, |value| value == "true");
    let mut fps = FrameRates::default();
    for animation in Animation::ALL {
        let stored = data.setting(&format!("{FPS_SETTING}.{}", animation.name()));
        if let Some(rate) = stored.and_then(|name| FrameRate::from_name(&name)) {
            fps.set(animation, rate);
        }
    }
    UiSettings {
        fps,
        format_info,
        waveform,
        spectrum,
        zoom,
        lyrics_visual,
        lyrics_sync: data.setting(LYRICS_SYNC_SETTING).as_deref().and_then(LyricsSync::from_name).unwrap_or_default(),
        instrumental: data
            .setting(INSTRUMENTAL_SETTING)
            .as_deref()
            .and_then(Instrumental::from_name)
            .unwrap_or_default(),
        lyrics_bars,
        lyrics_bar_count: data
            .setting(LYRICS_BAR_COUNT_SETTING)
            .and_then(|value| value.parse().ok())
            .filter(|n| (12..=48).contains(n))
            .unwrap_or(36),
        language: data
            .setting(LANGUAGE_SETTING)
            .as_deref()
            .and_then(honeyamp_i18n::Language::parse)
            .unwrap_or(config.appearance.language),
        ui_scale,
        filter_order,
        power,
        network,
        musicbrainz_warnings,
        artist_pictures,
    }
}

/// A pre-upgrade key can identify several masters. Only move the named file.
fn follow_split(track: &mut Track, files: &HashMap<PathBuf, (TrackKey, TrackKey)>) {
    if track.remote.is_none()
        && let Some((old, new)) = files.get(&track.path)
        && track.key == old.to_string()
    {
        track.key = new.to_string();
    }
}

/// Update the path and album together. A missing track drops out of the queue.
fn remap(catalog: &Catalog, track: &mut Track) -> bool {
    if track.remote.is_some() {
        return true;
    }
    let Some((id, found)) = catalog.queued(track) else { return false };
    let Some(path) = catalog.library().track_path(id) else { return false };
    let Some(album) = catalog.library().album(found.album) else { return false };
    track.path = path;
    track.album_key = album.key.to_string();
    true
}
