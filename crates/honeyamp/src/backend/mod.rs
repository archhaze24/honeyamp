//! The real player behind the shell: the core player, with what it publishes shown in
//! the main window, and the library's cover pool for the covers.
//!
//! The core player and the cover pool report on threads of their own. Both hand what
//! they report to one channel, which a single task on the main thread drains; it keeps
//! the latest state (the view and its catalog, the player state, lyrics, waveform,
//! search results) and pushes it into the main window through its methods. The latest
//! catalog answers the questions the window asks synchronously: the tracks of an album,
//! the albums that match the search field. Keys of the grid are derived from the
//! library's stable keys as [`keys`] describes.

mod art;
pub(crate) use art::render as render_cover;
mod convert;
pub(crate) mod keys;
mod search_pictures;
pub(crate) mod spectrum;
pub(crate) mod stream_art;
pub(crate) use convert::{colors, lyrics};
pub(crate) fn device_queue(
    view: &honeyamp_core::player::QueueView,
) -> (Vec<honeyamp_ui::queue::QueueAlbum>, Option<(u64, usize)>, convert::QueueTime) {
    let next: Vec<_> =
        view.albums.iter().flat_map(|b| &b.tracks).skip_while(|t| !t.current).skip(1).map(|t| t.entry).collect();
    convert::queue(view, &next, &mut convert::QueueRows::default())
}
pub(crate) use convert::Link as PlaybackLink;
pub(crate) use convert::QueueTime;
mod thumbs;

pub(crate) use art::playlist_image;
pub(crate) use convert::playlist_artwork;

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gpui::{App, AppContext, RenderImage, WeakEntity};
use honeyamp_core::browse::{ArrangedView, GroupKey, Units, ViewGroup};
use honeyamp_core::config::{Config, GroupBy};
use honeyamp_core::library::covers::{CoverCache, CoverEvent, CoverPool, CoverRequest, CoverSource, Variant};
use honeyamp_core::library::{AlbumKey as LibraryKey, ArtistKey, CoverKey, Rgb as LibraryRgb};
use honeyamp_core::net::{ArtistWish, cached_picture};
use honeyamp_core::player::{
    CurrentLyrics, LyricsSource, OutputChoice, Playback, Player as CorePlayer, PlayerEvent, PlayerOptions, PlayerState,
    Request, StreamPhase, Target, Update, ViewFilter, Waveform,
};
use honeyamp_core::queue::{EntryId, Placement};
use honeyamp_core::share_archive::{ArchiveError, ArchivePlan, ArtistArchivePlan, TrackPlan};
use honeyamp_core::store::PlaylistTrack;
use honeyamp_ui::album_grid::{AlbumDetails, AlbumKey, CoverChange, GroupDetails};

use crate::app::{self, Backend};
use crate::covers::{Cover, CoverProvider, CoverSink, QueueCover};
use crate::main_window::{Filtered, LinkTags, MainWindow, NowPlaying, Watched, scanned};
use crate::platform::media;
use crate::player::{
    BrowsePlace, EstimateDone, LinkTarget, Pick, Player, PlayerCommand, PlayerError, SearchResults, ShareArchive,
    ShareItem, named,
};
use crate::{log, nap, palette};
use art::{Art, Thumbnail};
use honeyamp_core::browse::UnitKey;
use honeyamp_core::command::{Area, Facet, FilterOrder};
use honeyamp_core::store::BrowseState;
use honeyamp_core::task::{TaskKind, TaskProgress};
use keys::{KeyTable, grid_key};
use rayon::prelude::*;
use spectrum::Analyser;

/// Threads that make covers.
const COVER_WORKERS: usize = 2;
/// How long a rescan runs before the window shows it.
const RESCAN_SHOWN_AFTER: Duration = Duration::from_millis(400);
/// How long measured cover colours are collected before they go to the library.
const COLOUR_BATCH: Duration = Duration::from_secs(5);

/// How the real player starts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BackendOptions {
    /// Play into nothing at the pace of a sound card, for machines without one.
    pub null_audio: bool,
}

/// Why the real player cannot start.
#[derive(Debug, thiserror::Error)]
pub enum BackendError {
    /// The core player refused to start.
    #[error(transparent)]
    Player(#[from] honeyamp_core::player::PlayerError),
    /// The cover workers cannot be started.
    #[error("the cover workers cannot be started: {0}")]
    Covers(#[from] std::io::Error),
}

/// What reaches the main thread.
enum Event {
    Update(Update),
    Thumbnail(Thumbnail),
    ThumbnailFailed(CoverKey),
    ColourFailed(CoverKey),
    Colour(CoverKey, LibraryRgb),
}

/// Starts the core player and the cover pool, and the task that shows what they report.
pub fn start(config: &Config, options: BackendOptions, cx: &mut App) -> Result<Backend, BackendError> {
    // Work outside the dedicated scan and search pools, such as reading lyric sidecars,
    // uses Rayon's shared workers. Keep the default size and give those workers names too.
    let _ = rayon::ThreadPoolBuilder::new().thread_name(|number| format!("ha-rayon-{number}")).build_global();
    let started = Instant::now();
    let (events, receiver) = async_channel::unbounded::<Event>();

    let mut player_options = PlayerOptions::new(config.clone())?;
    crate::main_window::setup::initialize(&player_options, cx);
    cx.set_global(crate::panels::AudioMode(options.null_audio));
    if options.null_audio {
        player_options.output = OutputChoice::Null;
    }
    let cover_options = player_options.covers.clone();
    let cache_dir = player_options.cache_dir.clone();
    let to_main = events.clone();
    let positions = Arc::new(Mutex::new(PositionFeed::default()));
    let feed = positions.clone();
    let core = CorePlayer::start(player_options, move |update| {
        if let Update::Position { entry, position } = &update
            && !feed.lock().unwrap_or_else(std::sync::PoisonError::into_inner).forward(
                *entry,
                *position,
                Instant::now(),
            )
        {
            return;
        }
        // The app is gone when nobody listens: nothing to do.
        let _ = to_main.try_send(Event::Update(update));
    })?;

    // The same cover cache as the player's, which `cache-build` fills.
    let cache = CoverCache::new(cover_options);
    let pool = CoverPool::new(cache.clone(), COVER_WORKERS, move |event| {
        let event = match event {
            CoverEvent::Image { key, variant: Variant::Small, loaded } => {
                Thumbnail::new(key, loaded).map_or(Event::ThumbnailFailed(key), Event::Thumbnail)
            }
            CoverEvent::Failed { key, variant: Some(Variant::Small), .. } => Event::ThumbnailFailed(key),
            CoverEvent::Failed { key, variant: None, .. } => Event::ColourFailed(key),
            CoverEvent::Prepared { key, prepared } => match prepared.colour {
                Some(colour) => Event::Colour(key, colour),
                None => return,
            },
            CoverEvent::Image { .. } | CoverEvent::Failed { .. } => return,
        };
        let _ = events.try_send(event);
    })?;

    let shared = Rc::new(RefCell::new(Shared::new(core, pool, cache, cache_dir.clone(), started)));
    // Every spectrum on screen follows the music while it plays; the views ask for it
    // while they draw.
    let levels = Rc::downgrade(&shared);
    honeyamp_ui::spectrum::set_detailed_source(cx, move || {
        let shared = levels.upgrade()?;
        let mut shared = shared.try_borrow_mut().ok()?;
        if !shared.analysing {
            return None;
        }
        let gain = shared.state.as_ref().and_then(|state| state.gain).map_or(0.0, |gain| gain.db as f32);
        let entry = shared.shown_entry;
        Some(shared.analyser.analysis(entry, gain))
    });
    let drained = shared.clone();
    cx.spawn(async move |cx| {
        let mut batch = Vec::new();
        while let Ok(event) = receiver.recv().await {
            cx.update(|cx| {
                let _work = honeyamp_ui::debug::ui_work(cx, "task: backend event pump");
                // Whatever else is waiting goes in the same turn.
                for event in std::iter::once(event).chain(std::iter::from_fn(|| receiver.try_recv().ok())) {
                    push_event(&mut batch, event);
                }
                for event in batch.drain(..) {
                    handle(&drained, event, cx);
                }
                flush_search_covers(&drained, cx);
                flush_colours(&drained, cx);
            });
        }
    })
    .detach();
    Ok(Backend {
        player: Box::new(LivePlayer { shared: shared.clone(), positions }),
        covers: Box::new(LiveCovers { shared, cache_dir }),
    })
}

/// The core still tracks every tick. With the window hidden, keep the media
/// clock within a tenth of a second and send jumps and new seconds immediately.
#[derive(Default)]
struct PositionFeed {
    visible: bool,
    sent: Option<(EntryId, Duration, Instant)>,
}

impl PositionFeed {
    fn forward(&mut self, entry: EntryId, position: Duration, now: Instant) -> bool {
        const INTERVAL: Duration = Duration::from_millis(90);
        if !self.visible
            && let Some((previous, last, at)) = self.sent
            && previous == entry
            && position.as_secs() == last.as_secs()
            && position.checked_sub(last).is_some_and(|step| step < INTERVAL)
            && now.saturating_duration_since(at) < INTERVAL
        {
            return false;
        }
        self.sent = Some((entry, position, now));
        true
    }
}

/// Consecutive position ticks can accumulate while a window is hidden. Keep just
/// the latest, without crossing another update such as a track change.
fn push_event(batch: &mut Vec<Event>, event: Event) {
    let is_position = |event: &Event| matches!(event, Event::Update(Update::Position { .. }));
    if is_position(&event) && batch.last().is_some_and(is_position) {
        batch.pop();
    }
    batch.push(event);
}

/// What the main thread knows of the player.
struct Shared {
    core: Option<CorePlayer>,
    pool: CoverPool,
    cache: CoverCache,
    started: Instant,
    window: Option<WeakEntity<MainWindow>>,
    /// Where the listener was in the main window, as it last told or as saved before
    /// the last restart: a window that opens is put back there.
    browse: Option<BrowsePlace>,
    /// Whether the place saved before the restart has been taken up.
    browse_restored: bool,
    /// The current view, with the catalog that answers questions about albums.
    view: Option<Arc<ArrangedView>>,
    keys: KeyTable,
    /// The group tiles of the current view, by grid key: their places among its groups.
    groups: HashMap<AlbumKey, usize>,
    /// The latest live filter, and the group views the links of open albums lead to.
    filter: Option<Arc<ViewFilter>>,
    /// Settings used to build the filtered tiles currently on screen.
    filtered_notes: Option<convert::NoteFilter>,
    links: HashMap<u64, convert::Link>,
    state: Option<Arc<PlayerState>>,
    lyrics: Option<Arc<CurrentLyrics>>,
    waveform: Option<Arc<Waveform>>,
    /// The entry whose track the window shows, and the position in it.
    shown_entry: Option<EntryId>,
    position: Duration,
    /// The core reuses a snapshot until a queue or catalog edit. A new window
    /// still needs its own first copy, even when playback hasn't changed.
    shown_queue: Option<Arc<honeyamp_core::player::QueueView>>,
    queue_rows: convert::QueueRows,
    queue_window: std::ops::Range<usize>,
    playlist_rows: Vec<(usize, usize, u64)>,
    queue_time: convert::QueueTime,
    /// The images of the playing album, once loaded, and the album being loaded.
    art: Option<((LibraryKey, CoverKey), Art)>,
    stream_art: stream_art::Covers,
    art_loading: Option<(LibraryKey, CoverKey)>,
    /// The latest search results, and what their ids stand for.
    search: SearchResults,
    targets: HashMap<u64, Target>,
    /// Covers whose colour is being measured in the background, with their album.
    colours_pending: HashMap<CoverKey, AlbumKey>,
    sink: Option<CoverSink>,
    /// Measured cover colours the library does not have yet.
    colours: Vec<(CoverKey, LibraryRgb)>,
    first_view_logged: bool,
    first_cover_logged: bool,
    /// Whether a batch of colours is about to be sent.
    colour_flush_pending: bool,
    /// The small covers shared by the grid, queue and search results.
    thumbs: thumbs::Thumbs,
    /// The query of the latest search results.
    search_query: String,
    search_pictures: search_pictures::SearchPictures,
    /// The spectrum of the player bar.
    analyser: Analyser,
    /// Whether the spectrum should read live analysis from the engine.
    analysing: bool,
    /// Whether the user asked for a rescan that has not finished yet: its end is told.
    rescan_asked: bool,
    /// The last query sent to the search and to the filter, and when: the debug overlay
    /// shows how long the answer took to come back.
    search_sent: Option<(String, Instant)>,
    filter_sent: Option<(String, Instant)>,
    filter_query: String,
    /// Long-running work that runs, with when it was first heard of.
    tasks: BTreeMap<TaskKind, (Instant, TaskProgress)>,
    /// Who waits for an estimate of the caches.
    estimates: Vec<EstimateDone>,
    /// Discard in-flight results for folders or online settings no longer in use.
    estimate_stale: bool,
    /// The artist pictures the player answered: the file in its cache, or `None` for an
    /// artist without one. Asked for once per artist and run.
    artist_pictures: HashMap<ArtistKey, Option<PathBuf>>,
    artist_pictures_loading: HashSet<AlbumKey>,
    /// Whether the machine runs at full power, as last told to the player.
    full_power_told: Option<bool>,
}

/// Before the first layout seed only the beginning of a long queue.
fn seed_window(previous: std::ops::Range<usize>, count: usize) -> std::ops::Range<usize> {
    if count <= 32 {
        0..count
    } else if previous.is_empty() || previous.start >= count {
        0..16
    } else {
        previous.start..previous.end.min(count)
    }
}

impl Shared {
    fn new(core: CorePlayer, pool: CoverPool, cache: CoverCache, cache_dir: PathBuf, started: Instant) -> Self {
        Self {
            analyser: Analyser::new(core.spectrum_tap()),
            core: Some(core),
            pool,
            cache,
            started,
            window: None,
            browse: None,
            browse_restored: false,
            view: None,
            keys: KeyTable::default(),
            groups: HashMap::new(),
            filter: None,
            filtered_notes: None,
            links: HashMap::new(),
            state: None,
            lyrics: None,
            waveform: None,
            shown_entry: None,
            position: Duration::ZERO,
            shown_queue: None,
            queue_rows: Default::default(),
            queue_window: 0..0,
            playlist_rows: Vec::new(),
            queue_time: Default::default(),
            art: None,
            stream_art: Default::default(),
            art_loading: None,
            search: SearchResults::default(),
            targets: HashMap::new(),
            colours_pending: HashMap::new(),
            sink: None,
            colours: Vec::new(),
            first_view_logged: false,
            first_cover_logged: false,
            colour_flush_pending: false,
            thumbs: thumbs::Thumbs::default(),
            search_query: String::new(),
            search_pictures: search_pictures::SearchPictures::new(cache_dir),
            analysing: false,
            rescan_asked: false,
            search_sent: None,
            filter_sent: None,
            filter_query: String::new(),
            tasks: BTreeMap::new(),
            estimates: Vec::new(),
            estimate_stale: false,
            artist_pictures: HashMap::new(),
            artist_pictures_loading: HashSet::new(),
            full_power_told: None,
        }
    }

    /// The work the window shows: a rescan only once it has run for a moment, so that
    /// the many short rescans of the file watcher never flash by.
    fn shown_tasks(&self) -> Vec<TaskProgress> {
        self.tasks
            .values()
            .filter(|(since, progress)| !progress.kind.is_scan() || since.elapsed() >= RESCAN_SHOWN_AFTER)
            .map(|(_, progress)| progress.clone())
            .collect()
    }

    /// The parts of the state the window's toasts speak of: the settings, the volume,
    /// the playing track's lyric offset and the end of the queue.
    fn watched(&self, cx: &App) -> Option<Watched> {
        let state = self.state.as_ref()?;
        let lyrics = self.lyrics.as_ref().filter(|lyrics| Some(lyrics.entry) == self.shown_entry);
        let lyrics_offset = lyrics.filter(|lyrics| lyrics.is_synced()).map(|lyrics| lyrics.offset_ms);
        let mut watched = Watched {
            device: None,
            history_sync: state.history_sync.clone(),
            shuffle: state.shuffle,
            repeat: state.repeat,
            volume: state.volume,
            muted: state.muted,
            paused_at_zero_volume: state.paused_at_zero_volume,
            ui: state.ui,
            lyrics_offset,
            lyrics_local: (state.lyrics_local_only || lyrics.is_some_and(|lyrics| lyrics.has_local))
                .then_some(state.lyrics_local_only),
            queue_tracks: state.queue.track_count,
            last_queued: state.queue.albums.last().map(|block| (block.id.0, named(&block.title, &block.artist, " — "))),
            output: state.output.clone(),
            cache_build: self.tasks.get(&TaskKind::CacheBuild).map(|(_, progress)| progress.clone()),
        };
        crate::api::external::watch(&mut watched, cx);
        Some(watched)
    }

    /// The library's album or track of a target, with the track's place in the album.
    fn album_of(
        &self,
        target: &Target,
    ) -> Option<(honeyamp_core::library::AlbumId, Option<(usize, &honeyamp_core::library::Track)>)> {
        let view = self.view.as_ref()?;
        match target {
            Target::Album(key) => Some((view.catalog.album(*key)?, None)),
            Target::Track(key) | Target::LyricLine { track: key, .. } => {
                let (place, track) = view.catalog.track_in_album(*key)?;
                Some((track.album, Some((place, track))))
            }
            Target::Artist(_) | Target::Year(_) | Target::Genre(_) => None,
        }
    }

    /// Where the cover of a library album comes from, if it has one.
    fn cover_source(&self, album: &LibraryKey) -> Option<CoverSource> {
        let view = self.view.as_ref()?;
        CoverSource::of_album(view.catalog.library(), view.catalog.album(*album)?)
    }

    /// The queue for the queue panel with the thumbnails at hand, and the playing
    /// track as `(block id, track)`. Notes the covers it shows.
    fn queue_albums(
        &mut self,
        queue: &honeyamp_core::player::QueueView,
        next: &[EntryId],
    ) -> (Vec<honeyamp_ui::queue::QueueAlbum>, Option<(u64, usize)>) {
        let (mut albums, playing, time) = convert::queue(queue, next, &mut self.queue_rows);
        self.queue_time = time;
        // A moved block may be outside the old viewport until the animation
        // settles. Carry its current image only if the cover version still matches.
        let range = seed_window(self.queue_window.clone(), albums.len());
        if range.len() < albums.len() && !self.thumbs.queue.is_empty() {
            let previous: HashSet<_> = self.thumbs.queue.values().flat_map(|(_, ids)| ids.iter().copied()).collect();
            for (index, block) in queue.albums.iter().enumerate() {
                if !range.contains(&index) && previous.contains(&block.id.0) {
                    albums[index].cover =
                        block.cover.and_then(|key| self.thumbs.get(&key)).map(|thumb| thumb.image.clone());
                }
            }
        }
        for cover in self.queue_thumbnails(queue, range) {
            if !cover.portrait && albums[cover.index].id == cover.entry {
                albums[cover.index].cover = Some(cover.image);
            }
        }
        (albums, playing)
    }

    fn queue_thumbnails(
        &mut self,
        queue: &honeyamp_core::player::QueueView,
        range: std::ops::Range<usize>,
    ) -> Vec<QueueCover> {
        self.queue_window = range.clone();
        self.stream_art.set_rows(queue, range.clone(), &self.playlist_rows);
        self.thumbs.queue.clear();
        let mut ready = self.stream_art.ready_rows();
        let headers = range.filter_map(|index| {
            let block = queue.albums.get(index)?;
            Some((index, block.id.0, block.tracks.first()?.album?))
        });
        let rows = self.playlist_rows.iter().filter_map(|&(index, row, entry)| {
            let track = queue.albums.get(index)?.tracks.get(row)?;
            (track.entry.0 == entry).then_some((index, entry, track.album?))
        });
        for (index, entry, key) in headers.chain(rows) {
            let Some(source) = self.cover_source(&key) else { continue };
            if let Some(thumb) = self.thumbs.for_row(source.key) {
                ready.push(QueueCover { index, entry, image: thumb.image.clone(), portrait: false });
            }
            self.thumbs.queue.entry(source.key).or_insert_with(|| (source, Vec::new())).1.push(entry);
        }
        ready
    }

    /// The latest search results with the thumbnails at hand.
    fn search_results(&self) -> SearchResults {
        let mut results = self.search.clone();
        for row in results.sections.iter_mut().flat_map(|section| section.rows.iter_mut()) {
            let Some(keys) = self.thumbs.search_rows.get(&row.id) else {
                row.missing_cover = row.covers.is_empty();
                continue;
            };
            row.missing_cover = false;
            for key in keys {
                let thumb = self.thumbs.get(key);
                if row.covers.is_empty()
                    && let Some(thumb) = thumb
                {
                    row.colors = thumb.colors.or_else(|| thumb.colour.map(art::colors_of)).unwrap_or(row.colors);
                }
                row.covers.push(thumb.map(|thumb| thumb.image.clone()));
            }
        }
        results
    }

    /// Lets go of the thumbnails nothing shows beyond the spare ones, and asks the cover
    /// pool for those missing, after the grid's covers.
    fn request_thumbs(&mut self) {
        self.thumbs.settle(thumbs::SPARE);
        self.pool.prioritize_thumbnails(self.thumbs.sources());
    }

    fn send(&self, request: Request) {
        if let Some(core) = &self.core {
            core.send(request);
        }
    }

    /// The library album behind a grid key, with the library it is in.
    fn album(&self, key: AlbumKey) -> Option<(&Arc<honeyamp_core::library::Library>, honeyamp_core::library::AlbumId)> {
        let view = self.view.as_ref()?;
        Some((view.catalog.library(), self.keys.album(key)?))
    }

    fn cover_key(&self, key: AlbumKey) -> Option<CoverKey> {
        let (library, id) = self.album(key)?;
        Some(library.album(id)?.cover.as_ref()?.key)
    }

    /// The filter of the current view, if one is set and made for it.
    fn current_filter(&self) -> Option<&ViewFilter> {
        let (view, filter) = (self.view.as_ref()?, self.filter.as_deref()?);
        (filter.active && filter.view_generation == view.generation).then_some(filter)
    }

    /// The group of the current view behind a group tile.
    fn group(&self, key: AlbumKey) -> Option<&ViewGroup> {
        self.view.as_ref()?.groups.get(*self.groups.get(&key)?)
    }

    fn queue_source(&self, pick: Pick, facet: Facet) -> Option<LinkTarget> {
        let (entry, row) = match pick {
            Pick::QueueTrack { entry, track } => (entry, track),
            Pick::QueueAlbum { entry } => (entry, 0),
            _ => return None,
        };
        let remote = self.queue_block(entry)?.tracks.get(row)?.remote.as_ref()?;
        source_target(remote, facet)
    }

    /// What a pick stands for in the library.
    fn target(&self, pick: Pick) -> Option<Target> {
        match pick {
            Pick::Album { album } => {
                let (library, id) = self.album(album)?;
                Some(Target::Album(library.album(id)?.key))
            }
            Pick::Group { group } => {
                let group = self.group(group)?;
                match &group.key {
                    GroupKey::Artist(artist) => Some(Target::Artist(*artist)),
                    GroupKey::Year(year) => Some(Target::Year(*year)),
                    GroupKey::Genre(genre) => Some(Target::Genre(genre.clone())),
                    // No target holds these: their first album stands for them.
                    GroupKey::All | GroupKey::Unknown | GroupKey::Decade(_) => {
                        let library = self.view.as_ref()?.catalog.library();
                        Some(Target::Album(library.album(*group.albums.first()?)?.key))
                    }
                }
            }
            Pick::AlbumTrack { album, track } => {
                let (library, id) = self.album(album)?;
                Some(Target::Track(library.album_tracks(id).get(track)?.key))
            }
            Pick::SearchResult { id } => self.targets.get(&id).cloned(),
            Pick::QueueAlbum { entry } => self.queue_block(entry)?.album.map(Target::Album),
            Pick::QueueTrack { entry, track } => {
                Some(Target::Track(self.queue_block(entry)?.tracks.get(track)?.key.parse().ok()?))
            }
        }
    }

    /// The queue entry of a track of a queue block.
    fn entry(&self, block: u64, track: usize) -> Option<EntryId> {
        Some(self.queue_block(block)?.tracks.get(track)?.entry)
    }

    fn target_at_file(&self, pick: Pick) -> Option<(Target, Option<PathBuf>)> {
        let file = if let Pick::AlbumTrack { album, track } = pick {
            let (library, id) = self.album(album)?;
            Some(library.track_path(library.album(id)?.track_ids().nth(track)?)?)
        } else {
            None
        };
        Some((self.target(pick)?, file))
    }

    /// The queue entries of the tracks of a queue block.
    fn block_entries(&self, block: u64) -> Option<Vec<EntryId>> {
        Some(self.queue_block(block)?.tracks.iter().map(|track| track.entry).collect())
    }

    fn queue_block(&self, block: u64) -> Option<&honeyamp_core::player::QueueAlbum> {
        let queue = &self.state.as_ref()?.queue;
        queue.albums.iter().find(|candidate| candidate.id.0 == block)
    }

    /// Tells the player what was chosen from a search result or from the tiles the live
    /// filter keeps, with the text that found it: what was picked rises for similar
    /// text later.
    fn note_pick(&self, pick: Pick, target: &Target) {
        let query = match pick {
            Pick::SearchResult { .. } => self.search_query.clone(),
            Pick::Album { .. } | Pick::Group { .. } | Pick::AlbumTrack { .. } => {
                self.current_filter().map(|filter| filter.text.clone()).unwrap_or_default()
            }
            Pick::QueueAlbum { .. } | Pick::QueueTrack { .. } => String::new(),
        };
        if !query.trim().is_empty() {
            self.send(Request::SearchPicked { query, target: target.clone() });
        }
    }

    /// A saved place in the terms of the window: the grid's keys for the library's.
    /// The track under the cursor is found once the view holds the album.
    fn place_of(&self, saved: &BrowseState) -> BrowsePlace {
        let unit = |key: &UnitKey| match key {
            UnitKey::Album(album) => grid_key(album),
            UnitKey::Group(group) => convert::group_key(group),
        };
        let open_album = saved.open_album.as_ref().map(grid_key);
        let open_group = saved.open_group.as_ref().map(convert::group_key);
        let track = saved.track_cursor.as_ref().zip(saved.open_album.as_ref()).and_then(|(track, album)| {
            let view = self.view.as_ref()?;
            let id = view.catalog.album(*album)?;
            view.catalog.library().album_tracks(id).iter().position(|candidate| candidate.key == *track)
        });
        let focus = match saved.focus.as_str() {
            "queue" | "right" => Area::Queue,
            "lyrics" | "left" => Area::Lyrics,
            _ => Area::Grid,
        };
        BrowsePlace {
            view: saved.view.clone(),
            selected: saved.selected.as_ref().map(unit),
            // In a view of groups the group is open, with the album inside it.
            open: open_group.or(open_album),
            inner: open_group.and(open_album),
            track,
            scroll: saved.scroll,
            focus,
        }
    }

    /// A place of the window in the library's terms, to keep across restarts; `None`
    /// before the view is there to translate the keys.
    fn browse_state(&self, place: &BrowsePlace) -> Option<BrowseState> {
        let view = self.view.as_ref()?;
        let library = view.catalog.library();
        let album_key = |key: AlbumKey| Some(library.album(self.keys.album(key)?)?.key);
        let group_key = |key: AlbumKey| Some(view.groups.get(*self.groups.get(&key)?)?.key.clone());
        let unit = |key: AlbumKey| match group_key(key) {
            Some(group) => Some(UnitKey::Group(group)),
            None => album_key(key).map(UnitKey::Album),
        };
        let (open_group, open_album) = match (place.open.and_then(group_key), place.inner) {
            (Some(group), inner) => (Some(group), inner.and_then(album_key)),
            (None, _) => (None, place.open.and_then(album_key)),
        };
        let track_cursor = place.track.zip(open_album).and_then(|(track, album)| {
            let id = view.catalog.album(album)?;
            Some(library.album_tracks(id).get(track)?.key)
        });
        Some(BrowseState {
            view: place.view.clone(),
            selected: place.selected.and_then(unit),
            open_album,
            open_group,
            track_cursor,
            scroll: place.scroll,
            // The names `focus` takes.
            focus: match place.focus {
                Area::Grid => "grid",
                Area::Queue => "queue",
                Area::Lyrics => "lyrics",
            }
            .to_string(),
        })
    }

    /// The playing track as the window shows it, with its artists, album and year as
    /// links into the views `views` group by.
    fn now_playing(&mut self, views: &[GroupBy]) -> Option<NowPlaying> {
        let now = self.state.as_ref()?.now_playing.clone()?;
        let mut track = 0;
        let (mut artists, mut album_parts) = (Vec::new(), Vec::new());
        if let Some(view) = self.view.as_ref() {
            let library = view.catalog.library();
            if let Some(id) = view.catalog.album(now.album) {
                let tracks = library.album_tracks(id);
                track = view.catalog.playing_row(id, now.track, &now.path).unwrap_or(0);
                let mut links = Vec::new();
                if let Some(record) = tracks.get(track) {
                    let (parts, made) = convert::artist_parts(library, record, views);
                    artists = parts;
                    links.extend(made);
                }
                if let Some(album) = library.album(id) {
                    let (parts, made) = convert::album_parts(album, track, views);
                    album_parts = parts;
                    links.extend(made);
                }
                self.links.extend(links);
            }
        }
        if let Some(remote) = &now.remote {
            let provider = (remote.provider.clone(), remote.digest);
            let mut links = Vec::new();
            if let Some(id) = &remote.artist_id {
                artists.push(
                    convert::Link::Source(provider.clone(), id.clone(), None).part(now.artist.clone(), &mut links),
                );
            }
            if let Some(id) = &remote.album_id {
                album_parts.push(
                    convert::Link::Source(provider, id.clone(), remote.artist_id.clone())
                        .part(now.album_title.clone(), &mut links),
                );
                if let Some(year) = now.year {
                    use honeyamp_ui::album_grid::MetaPart;
                    album_parts.push(MetaPart::text(" · "));
                    album_parts.push(MetaPart::text(year.to_string()));
                }
            }
            self.links.extend(links);
        }
        let now = &now;
        let stream_cover = now.remote.as_deref().and_then(|r| self.stream_art.cover(r));
        let stream_hero = now.remote.as_deref().and_then(|r| self.stream_art.hero(r));
        let art = self.art.as_ref().filter(|((album, _), _)| *album == now.album).map(|(_, art)| art);
        // The colours measured from the cover once it is loaded; until then the
        // library's colour of it.
        let colors =
            stream_hero.and_then(|hero| hero.colors).or_else(|| art.and_then(|art| art.colors)).unwrap_or_else(|| {
                let album =
                    self.view.as_ref().and_then(|view| view.catalog.library().album(view.catalog.album(now.album)?));
                let colour =
                    album.map_or(now.cover_colour, |album| album.cover.as_ref().and_then(|cover| cover.colour));
                convert::colors(colour, 0)
            });
        let (codec, detail) = convert::split_format(&now.format);
        let album_line = match now.year {
            Some(year) if !now.album_title.is_empty() => format!("{} · {year}", now.album_title),
            _ => now.album_title.clone(),
        };
        Some(NowPlaying {
            seek_mode: honeyamp_ui::waveform::SeekMode::for_track(
                now.seekable(),
                now.remote.as_ref().is_some_and(|r| r.buffered),
            ),
            album: grid_key(&now.album),
            track,
            title: now.title.clone().into(),
            artist: now.artist.clone().into(),
            album_title: now.album_title.clone().into(),
            album_line: album_line.into(),
            codec,
            detail,
            duration: now.duration.map_or(0.0, convert::seconds),
            colors,
            cover: stream_cover.or_else(|| art.and_then(|art| art.cover.clone())),
            hero: stream_hero.map(|hero| hero.image.clone()).or_else(|| art.and_then(|art| art.hero.clone())),
            pending_palette: now.remote.as_deref().is_some_and(|r| self.stream_art.pending_palette(r)),
            backdrop: stream_hero
                .and_then(|hero| hero.backdrop.clone())
                .or_else(|| art.and_then(|art| art.backdrop.clone())),
            no_gain: now.remote.is_none()
                && self.state.as_ref().and_then(|state| state.gain).is_some_and(|gain| gain.missing_tags),
            explicit: now.remote.as_deref().is_some_and(|track| track.explicit),
            group: self.group_of(now.album),
            artists,
            album_parts,
            tags: LinkTags {
                artist: now.artist.clone(),
                album_artist: now.album_artist.clone(),
                album: now.album_title.clone(),
                title: now.title.clone(),
                year: now.year,
                genre: now.genres.first().cloned(),
            },
        })
    }

    /// Whether artist pictures are used (the `artist-pictures` setting); until the player
    /// has told, they are.
    fn artist_pictures_on(&self) -> bool {
        self.state.as_ref().is_none_or(|state| state.ui.artist_pictures)
    }

    /// The tile of the first group of the current view that holds the album, when the
    /// view shows groups.
    fn group_of(&self, album: LibraryKey) -> Option<AlbumKey> {
        let view = self.view.as_ref()?;
        if self.groups.is_empty() {
            return None;
        }
        let id = view.catalog.album(album)?;
        view.groups.iter().find(|group| group.albums.contains(&id)).map(|group| convert::group_key(&group.key))
    }
}

/// Which tag notes are left out: missing gain tags while loudness is not normalised
/// (the gain setting is off), and the MusicBrainz ID notes while `musicbrainz-warnings`
/// is off.
fn note_filter(shared: &Shared, cx: &App) -> convert::NoteFilter {
    convert::NoteFilter {
        without_loudness: app::state(cx).config.playback.gain == honeyamp_core::gain::GainSetting::Off,
        without_musicbrainz: !show_musicbrainz_notes(shared, cx),
    }
}

fn show_musicbrainz_notes(shared: &Shared, cx: &App) -> bool {
    shared
        .state
        .as_ref()
        .map_or_else(|| app::state(cx).config.library.musicbrainz_warnings, |state| state.ui.musicbrainz_warnings)
}

/// Runs `f` on the main window, if it is open.
fn with_window(
    shared: &Rc<RefCell<Shared>>,
    cx: &mut App,
    f: impl FnOnce(&mut MainWindow, &mut gpui::Context<MainWindow>),
) {
    let window = shared.borrow().window.clone();
    if let Some(window) = window {
        window.update(cx, f).ok();
    }
}

fn handle(shared: &Rc<RefCell<Shared>>, event: Event, cx: &mut App) {
    match event {
        Event::Update(Update::View(view)) => show_view(shared, view, cx),
        Event::Update(Update::State(state)) => show_state(shared, state, cx),
        Event::Update(Update::Position { entry, position }) => show_position(shared, entry, position, cx),
        Event::Update(Update::Lyrics(lyrics)) => show_lyrics(shared, lyrics, cx),
        Event::Update(Update::ExternalLyrics(update)) => {
            if crate::api::external::accept_lyrics(update, cx)
                && let Some(watched) = shared.borrow().watched(cx)
            {
                palette::publish_state(watched, cx);
            }
        }
        Event::Update(Update::Waveform(waveform)) => show_waveform(shared, waveform, cx),
        Event::Update(Update::Filter(filter)) => show_filter(shared, filter, cx),
        Event::Update(Update::Search(response)) => search_pictures::show(shared, response, cx),
        Event::Update(Update::Event(event)) => show_event(shared, event, cx),
        Event::Update(Update::Task(progress)) => show_task(shared, progress, cx),
        Event::Update(Update::AudioCacheTrimmed) => with_window(shared, cx, MainWindow::audio_cache_trimmed),
        Event::Update(Update::CacheEstimate(estimate)) => {
            if std::mem::take(&mut shared.borrow_mut().estimate_stale) {
                shared.borrow().send(Request::EstimateCaches);
                return;
            }
            let waiting = std::mem::take(&mut shared.borrow_mut().estimates);
            for done in waiting {
                done(estimate.clone(), cx);
            }
        }
        Event::Update(Update::ArtistPicture { artist, picture, cached }) => {
            artist_picture(shared, artist, picture, cached, cx);
        }
        Event::Thumbnail(thumbnail) => {
            shared.borrow().pool.thumbnail_received(thumbnail.key);
            deliver_cover(shared, thumbnail, cx);
        }
        Event::ColourFailed(key) => {
            shared.borrow_mut().colours_pending.remove(&key);
        }
        Event::ThumbnailFailed(key) => {
            let mut state = shared.borrow_mut();
            state.pool.thumbnail_received(key);
            let Some(mut albums) = state.thumbs.failed(key) else { return };
            albums.retain(|album| state.cover_key(*album) == Some(key));
            drop(state);
            if !albums.is_empty() {
                with_window(shared, cx, |window, cx| window.grid_cover_failed(&albums, cx));
            }
        }
        Event::Colour(key, colour) => colour_prepared(shared, key, colour, cx),
    }
}

fn show_view(shared: &Rc<RefCell<Shared>>, view: Arc<ArrangedView>, cx: &mut App) {
    if shared.borrow().view.as_ref().is_none_or(|old| !Arc::ptr_eq(old.catalog.library(), view.catalog.library())) {
        crate::api::library_changed(cx);
    }
    let (table, clashes) = KeyTable::new(&view.catalog);
    if clashes > 0 {
        log::warn(format_args!("{clashes} album(s) share a grid key with another and are not shown"));
    }
    let tiles = {
        let state = shared.borrow();
        state
            .filter_query
            .trim()
            .is_empty()
            .then(|| convert::tiles(&view, note_filter(&state, cx), 0..view.unit_count()))
    };
    // Compare only images the grid actually holds. Switching tabs and sorting
    // reuse the library, so they do not need to touch the image cache.
    {
        let state = shared.borrow();
        if let Some(old) = &state.view
            && !Arc::ptr_eq(old.catalog.library(), view.catalog.library())
        {
            with_window(shared, cx, |window, cx| {
                window.library_changed(
                    |key| {
                        let library = view.catalog.library();
                        let id = table.album(key);
                        let next = id.and_then(|id| Some(library.album(id)?.cover.as_ref()?.key));
                        if next == state.cover_key(key) {
                            CoverChange::Keep
                        } else if id.and_then(|id| CoverSource::of_album(library, id)).is_some() {
                            CoverChange::Reload
                        } else {
                            CoverChange::Remove
                        }
                    },
                    |key| table.album(key).is_some(),
                    cx,
                );
            });
        }
    }
    let shown = {
        let mut state = shared.borrow_mut();
        if !state.first_view_logged
            && let Some(tiles) = &tiles
            && !tiles.is_empty()
        {
            state.first_view_logged = true;
            log::info(format_args!("{} tiles after {} ms", tiles.len(), state.started.elapsed().as_millis()));
        }
        state.keys = table;
        state.groups = match view.units() {
            Units::Groups(groups) => {
                groups.iter().enumerate().map(|(index, group)| (convert::group_key(&group.key), index)).collect()
            }
            Units::Albums(_) => HashMap::new(),
        };
        state.view = Some(view.clone());
        state.filtered_notes = None;
        prepare_colours(&mut state, &view);
        // The group tile the playing album is in belongs to the view: it changes with it.
        let playing = state.state.as_ref().and_then(|s| s.now_playing.as_ref()).map(|now| now.album);
        let playing_group = playing.and_then(|album| state.group_of(album));
        // While a filter is set, the grid waits for the filter of the new view, which
        // follows within milliseconds, instead of showing every tile in between.
        let shown = tiles.map(|tiles| Filtered {
            view: view.name.clone(),
            generation: view.generation,
            text: String::new(),
            groups: view.group != GroupBy::None,
            letters: convert::letters(&view, 0..tiles.len()),
            tiles,
            count: None,
            correction: None,
        });
        (shown, playing_group)
    };
    let (shown, playing_group) = shown;
    with_window(shared, cx, |window, cx| {
        let members = match view.units() {
            Units::Groups(groups) => groups
                .iter()
                .map(|group| {
                    let albums = group
                        .albums
                        .iter()
                        .filter_map(|id| view.catalog.library().album(*id))
                        .map(|album| (grid_key(&album.key), convert::album_title(album).into()))
                        .collect();
                    (convert::group_key(&group.key), albums)
                })
                .collect(),
            Units::Albums(_) => HashMap::new(),
        };
        window.set_visual_groups(members, cx);
        window.set_playing_group(playing_group, cx);
        if let Some(shown) = shown {
            window.set_filtered(shown, cx);
        }
        window.show_view(&view.name, cx);
    });
    // The playing album may have been waiting for the catalog to find its cover.
    load_art(shared, cx);
}

fn same_tiles(previous: &ViewFilter, next: &ViewFilter) -> bool {
    previous.active
        && next.active
        && previous.view_generation == next.view_generation
        && previous.order == next.order
        && previous.units.len() == next.units.len()
        && previous.units.iter().zip(&next.units).all(|(a, b)| a.index == b.index)
}

/// Shows the tiles of the current view that match the live filter.
fn show_filter(shared: &Rc<RefCell<Shared>>, filter: Arc<ViewFilter>, cx: &mut App) {
    // The first pass only knows about names. Keep the current tiles until
    // we have matches to show or the lyric search confirms an empty result.
    if !filter.complete && filter.units.is_empty() {
        return;
    }
    let shown = {
        let mut state = shared.borrow_mut();
        let Some(view) = state.view.clone() else { return };
        if filter.view_generation != view.generation || filter.text != state.filter_query {
            // Neither an old view's result nor a superseded query can fill this grid.
            return;
        }
        // Timed to its complete answer: with the lyrics searched too.
        if filter.complete
            && let Some((_, sent)) = state.filter_sent.take_if(|(text, _)| *text == filter.text)
        {
            honeyamp_ui::debug::measure(cx, "filter", sent.elapsed());
        }
        let notes = note_filter(&state, cx);
        // A more specific query can change the matching tracks without moving
        // any album. Keep the grid and refresh only the open panel and count.
        let reuse =
            state.filtered_notes == Some(notes) && state.filter.as_ref().is_some_and(|old| same_tiles(old, &filter));
        state.filter = Some(filter.clone());
        state.filtered_notes =
            (filter.active && app::state(cx).config.playlist_tab() != Some(view.name.as_str())).then_some(notes);
        if reuse && state.filtered_notes.is_some() {
            drop(state);
            with_window(shared, cx, |window, cx| window.refine_filter(&filter.text, filter.correction.clone(), cx));
            return;
        }
        if filter.active {
            let places = filter.units.iter().map(|unit| unit.index).filter(|i| *i < view.unit_count());
            // Units by relevance follow no letters: the index hides meanwhile.
            let letters = match filter.order {
                FilterOrder::Relevance => Vec::new(),
                FilterOrder::View => convert::letters(&view, places.clone()),
            };
            let tiles = convert::tiles(&view, notes, places);
            Filtered {
                view: view.name.clone(),
                generation: view.generation,
                text: filter.text.clone(),
                groups: view.group != GroupBy::None,
                count: Some(tiles.len()),
                tiles,
                letters,
                correction: filter.correction.clone(),
            }
        } else {
            Filtered {
                view: view.name.clone(),
                generation: view.generation,
                text: filter.text.clone(),
                groups: view.group != GroupBy::None,
                letters: convert::letters(&view, 0..view.unit_count()),
                tiles: convert::tiles(&view, notes, 0..view.unit_count()),
                count: None,
                correction: None,
            }
        }
    };
    with_window(shared, cx, |window, cx| window.set_filtered(shown, cx));
}

fn show_state(shared: &Rc<RefCell<Shared>>, state: Arc<PlayerState>, cx: &mut App) {
    crate::api::record(&state, cx);
    let (first, language_changed) = crate::main_window::setup::sync(&state, cx);
    if first {
        with_window(shared, cx, MainWindow::show_initial_setup);
    }
    if language_changed {
        shared.borrow_mut().filtered_notes = None;
        crate::app::refresh_language(cx);
        let tasks = shared.borrow().shown_tasks();
        let credit = lyrics_credit(
            shared.borrow().lyrics.as_deref().filter(|l| Some(l.entry) == state.now_playing.as_ref().map(|t| t.entry)),
        );
        media::tasks(&tasks, cx);
        with_window(shared, cx, |window, cx| {
            window.refresh_language(cx);
            window.set_lyrics_credit(credit, cx);
            window.set_tasks(&tasks, cx);
        });
        let (query, results) = {
            let data = shared.borrow();
            (data.search_query.clone(), data.search_results())
        };
        app::update_search_results(&query, results, cx);
    }
    // The place saved before the restart, once: the window goes back there.
    let restore = {
        let mut shared = shared.borrow_mut();
        let first = !shared.browse_restored;
        shared.browse_restored = true;
        state.browse.as_deref().filter(|_| first && shared.browse.is_none()).map(|saved| shared.place_of(saved))
    };
    // What the palettes ran before the restart, once: they keep it from then on.
    crate::palette::load_usage(&state.command_usage, cx);
    if let Some(place) = restore {
        shared.borrow_mut().browse = Some(place.clone());
        with_window(shared, cx, |window, cx| window.restore_place(place, cx));
    }
    let entry = state.now_playing.as_ref().map(|now| now.entry);
    let playing_now = state.playback == Playback::Playing;
    nap::set_playing(playing_now || crate::api::external::snapshot(cx).is_some_and(|s| s.playing));
    let stream_art = state.now_playing.as_ref().and_then(|now| {
        let remote = now.remote.as_deref()?;
        let shared = shared.borrow();
        let cover = shared.stream_art.cover(remote)?;
        let file = shared.stream_art.hero(remote).and_then(|hero| hero.file.as_ref());
        Some((cover, file.map(|file| file.path().to_owned())))
    });
    media::player_state(&state, stream_art, cx);
    crate::api::external::confirm(&state, cx);
    crate::sound::sync(&state, cx);
    // A confirmation is only valid for the folders and online work the listener saw.
    let (folders, online) = shared.borrow().state.as_ref().map_or((false, false), |old| {
        (
            old.library_roots != state.library_roots,
            old.setup != state.setup
                || old.ui.network != state.ui.network
                || old.ui.artist_pictures != state.ui.artist_pictures,
        )
    });
    // A library-add/remove command can change the roots while setup is open.
    // Ignore superseded snapshots from rapid consecutive folder edits.
    if folders
        && app::state(cx).config.library.resolved_roots() != state.library_roots
        && let Some(path) = app::config_path(cx)
        && let Ok(loaded) = Config::load(&path)
        && loaded.config.library.resolved_roots() == state.library_roots
    {
        cx.global_mut::<app::AppState>().config.library.roots = loaded.config.library.roots;
        #[cfg(target_os = "macos")]
        crate::platform::menu::rebuild(cx);
        with_window(shared, cx, |window, cx| window.sync_setup_folders(cx));
    }
    if folders || online {
        let mut player = shared.borrow_mut();
        player.estimate_stale = !player.estimates.is_empty();
        drop(player);
        with_window(shared, cx, |window, cx| window.dismiss_stale_confirmations(folders, cx));
    }
    // Distinguish an empty scan from a library with no folders configured.
    with_window(shared, cx, |window, cx| window.set_library_folders(state.library_folders, cx));
    // The tiles show their tag notes anew when the MusicBrainz ID notes are switched.
    let renotes = {
        let shared = shared.borrow();
        (language_changed || show_musicbrainz_notes(&shared, cx) != state.ui.musicbrainz_warnings)
            .then(|| (shared.view.clone(), shared.filter.clone().filter(|filter| filter.active)))
    };
    // The tiles and the popup's results change their pictures when those are switched.
    let pictures_switched = shared
        .borrow()
        .state
        .as_ref()
        .is_some_and(|old| old.ui.artist_pictures != state.ui.artist_pictures)
        .then_some(state.ui.artist_pictures);
    let (entry_changed, changed, now, peaks, lyrics, albums, playback_changed) = {
        let mut shared = shared.borrow_mut();
        shared.position = state.position;
        let network_on = state.ui.network
            && shared.state.as_ref().is_none_or(|previous| !previous.ui.network || previous.setup != state.setup);
        // Tags, format and gain warnings can change without replacing the queue entry.
        let returning =
            shared.state.as_ref().is_some_and(|old| old.external_session.is_some() && state.external_session.is_none());
        let entry_changed = returning || shared.shown_entry != entry;
        let changed = entry_changed
            || shared.state.as_ref().is_none_or(|old| {
                old.now_playing != state.now_playing
                    || old.gain.is_some_and(|gain| gain.missing_tags)
                        != state.gain.is_some_and(|gain| gain.missing_tags)
            });
        shared.state = Some(state.clone());
        if network_on {
            search_pictures::request(&shared);
        }
        shared.shown_entry = entry;
        let peaks = shared
            .waveform
            .as_ref()
            .filter(|waveform| changed && Some(waveform.entry) == entry)
            .map(|w| convert::peaks(w));
        let shown_lyrics = shared.lyrics.as_ref().filter(|lyrics| changed && Some(lyrics.entry) == entry);
        let lyrics = shown_lyrics.map(|l| (convert::lyrics(l), lyrics_credit(Some(l)), !l.is_synced(), l.instrumental));
        let albums = if !returning
            && !language_changed
            && shared.shown_queue.as_ref().is_some_and(|queue| Arc::ptr_eq(queue, &state.queue))
        {
            None
        } else {
            shared.shown_queue = Some(state.queue.clone());
            let albums = shared.queue_albums(&state.queue, &state.up_next);
            shared.request_thumbs();
            Some(albums)
        };
        let playback_changed = shared.analysing != playing_now;
        shared.analysing = playing_now;
        let views = link_views(cx);
        (entry_changed, changed, shared.now_playing(&views), peaks, lyrics, albums, playback_changed)
    };
    // The menu bar panel offers the same links as the window's player bar.
    if let (Some(entry), Some(now)) = (entry, now.as_ref()) {
        let links = media::TrackLinks { artists: now.artists.clone(), album: now.album_parts.clone() };
        media::track_links(entry, links, cx);
    }
    let watched = shared.borrow().watched(cx);
    // The palettes show it too, the popup's while the window is closed.
    if let Some(watched) = &watched {
        palette::publish_state(watched.clone(), cx);
    }
    // Every window draws at the rates of the player's `power` setting.
    crate::platform::power::apply_setting(state.ui.power, cx);
    crate::platform::power::apply_rates(state.ui.fps, cx);
    tell_power(shared, cx);
    if playback_changed {
        // Music started or stopped: the spectra on screen follow it, or settle.
        honeyamp_ui::spectrum::wake(cx);
    }
    let remaining = shared.borrow().queue_time.remaining(state.position);
    honeyamp_ui::set_ui_scale(state.ui.ui_scale, cx);
    let position = convert::seconds(state.position);
    with_window(shared, cx, |window, cx| {
        if crate::api::external::snapshot(cx).is_none() {
            window.set_transport(media::transport(&state), cx);
            window.set_queue_mode(convert::shuffle_mode(state.shuffle), cx);
            let refresh_likes = albums.is_some() || changed;
            if let Some((albums, playing)) = albums {
                window.set_queue(albums, playing, remaining, cx);
                window.set_playlist_blocks(&state.queue, cx);
            } else {
                window.set_queue_remaining(remaining, cx);
            }
            if refresh_likes {
                window.set_stream_likes(&state, cx);
            }
            window.set_lyrics_fetching(state.lyrics_fetching, cx);
            if changed {
                window.show_queue_track(now, entry_changed, cx);
                if let Some(peaks) = peaks {
                    window.set_peaks(peaks, cx);
                }
                let (lines, credit, plain, instrumental) = lyrics.unwrap_or_default();
                window.set_lyrics_credit(credit, cx);
                window.set_lyrics(lines, position, plain, instrumental, cx);
            }
            window.tempo = state.speed.tempo;
            window.set_playing(state.playback == Playback::Playing, cx);
            window.set_volume(f32::from(state.volume) / 100.0, state.muted, cx);
            window.set_position(position, cx);
        } else if albums.is_some() {
            window.set_playlist_blocks(&state.queue, cx);
        }
        window.set_ui_settings(state.ui, cx);
        window.show_view(&state.view, cx);
        if let Some(watched) = watched {
            window.set_watched(watched, cx);
        }
    });
    stream_art::request(shared, cx);
    if changed {
        load_art(shared, cx);
    }
    if let Some(on) = pictures_switched {
        with_window(shared, cx, |window, cx| window.set_artist_pictures(on, cx));
        search_pictures::switched(shared, cx);
    }
    match renotes {
        Some((_, Some(filter))) => show_filter(shared, filter, cx),
        Some((Some(view), None)) => show_view(shared, view, cx),
        _ => {}
    }
}

// The core already sends positions at about 30 Hz. Polling its latest
// position on another timer can advance the clock before the matching
// event reaches the queue, making the remaining time skip a second.
fn show_position(shared: &Rc<RefCell<Shared>>, entry: EntryId, position: Duration, cx: &mut App) {
    media::position(entry, position, cx);
    let remaining = {
        let mut shared = shared.borrow_mut();
        if shared.shown_entry != Some(entry) {
            return;
        }
        let time = &shared.queue_time;
        let new_second = time.remaining_seconds(shared.position) != time.remaining_seconds(position);
        shared.position = position;
        new_second.then(|| shared.queue_time.remaining(position))
    };
    with_window(shared, cx, |window, cx| {
        if crate::api::external::snapshot(cx).is_none() {
            window.follow_position(convert::seconds(position), remaining, cx);
        }
    });
}

fn show_lyrics(shared: &Rc<RefCell<Shared>>, lyrics: Option<Arc<CurrentLyrics>>, cx: &mut App) {
    let (lines, credit, position, plain, instrumental) = {
        let mut shared = shared.borrow_mut();
        shared.lyrics = lyrics.clone();
        let shown = lyrics.as_ref().filter(|lyrics| Some(lyrics.entry) == shared.shown_entry);
        let lines = shown.map(|l| convert::lyrics(l));
        (
            lines.unwrap_or_default(),
            lyrics_credit(shown.map(Arc::as_ref)),
            convert::seconds(shared.position),
            shown.is_some_and(|l| !l.is_synced()),
            shown.is_some_and(|l| l.instrumental),
        )
    };
    // A changed lyric offset comes with the lyrics.
    let watched = shared.borrow().watched(cx);
    if let Some(watched) = &watched {
        palette::publish_state(watched.clone(), cx);
    }
    with_window(shared, cx, |window, cx| {
        if crate::api::external::snapshot(cx).is_none() {
            window.set_lyrics_credit(credit, cx);
            window.set_lyrics(lines, position, plain, instrumental, cx);
        }
        if let Some(watched) = watched {
            window.set_watched(watched, cx);
        }
    });
}

/// The faint line that says where lyrics come from, for those not from the track's own
/// `.lrc` file.
pub(crate) fn lyrics_credit(lyrics: Option<&CurrentLyrics>) -> Option<gpui::SharedString> {
    match lyrics?.source {
        LyricsSource::File | LyricsSource::Embedded | LyricsSource::Instrumental => None,
        LyricsSource::Lrclib => {
            let credit = honeyamp_i18n::tr("app-lrclib");
            match lyrics?.language.as_deref() {
                Some(lang) if lang.len() == 2 && lang.bytes().all(|b| b.is_ascii_alphabetic()) => {
                    Some(format!("{credit} · {}", lang.to_ascii_uppercase()).into())
                }
                _ => Some(credit.into()),
            }
        }
    }
}

fn show_waveform(shared: &Rc<RefCell<Shared>>, waveform: Arc<Waveform>, cx: &mut App) {
    let entry = waveform.entry;
    let peaks = convert::peaks(&waveform);
    let current = {
        let mut shared = shared.borrow_mut();
        let current = shared.shown_entry == Some(entry);
        shared.analyser.set_reference(entry, &waveform.rms);
        shared.waveform = Some(waveform);
        current
    };
    // The menu bar panel shows it too, while that entry plays.
    media::waveform(entry, peaks.clone(), cx);
    if current && crate::api::external::snapshot(cx).is_none() {
        with_window(shared, cx, |window, cx| window.set_peaks(peaks, cx));
    }
}

fn show_event(shared: &Rc<RefCell<Shared>>, event: PlayerEvent, cx: &mut App) {
    let (message, error) = match event {
        PlayerEvent::TrackFailed { path, error } => {
            log::info(format_args!("cannot play {}: {error}", path.display()));
            let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
            with_window(shared, cx, |window, cx| window.notify_error(format!("cannot play {name}: {error}"), cx));
            return;
        }
        PlayerEvent::Notice(text) => (text, false),
        PlayerEvent::SeekLimited(text) => {
            if crate::api::external::snapshot(cx).is_none() {
                with_window(shared, cx, |window, cx| window.show_seek_limit(text, cx));
            }
            return;
        }
        PlayerEvent::Error(text) => (text, true),
        PlayerEvent::LibraryScanned(summary) => {
            honeyamp_ui::debug::measure(cx, "library scan", summary.elapsed);
            log::info(format_args!(
                "library scanned in {} ms: {} albums added, {} changed, {} removed, {} problems",
                summary.elapsed.as_millis(),
                summary.albums_added,
                summary.albums_changed,
                summary.albums_removed,
                summary.problems
            ));
            for line in summary.problem_lines() {
                log::info(format_args!("  {line}"));
            }
            // A rescan the user asked for says what it found; the watcher's do not.
            if std::mem::take(&mut shared.borrow_mut().rescan_asked) {
                let found = scanned(summary.albums_added, summary.albums_changed, summary.albums_removed);
                with_window(shared, cx, |window, cx| window.show_feedback(found, cx));
            }
            return;
        }
        PlayerEvent::SearchReady { .. } => {
            let mut state = shared.borrow_mut();
            let Shared { core, search_pictures, .. } = &mut *state;
            if let Some(core) = core
                && let Some(query) = search_pictures.refresh_query()
            {
                core.search(query);
            }
            return;
        }
        PlayerEvent::Stream(event) => {
            if matches!(
                event.kind,
                StreamPhase::Seeked
                    | StreamPhase::Skipped
                    | StreamPhase::Stopped
                    | StreamPhase::Failed
                    | StreamPhase::Finished
            ) {
                with_window(shared, cx, |window, cx| window.dismiss_seek_limit(cx));
            }
            crate::main_window::source::stream_started(&event, cx);
            return crate::api::stream_event(event, cx);
        }
        PlayerEvent::PlayCounted { .. } => return,
    };
    log::info(&message);
    if error {
        with_window(shared, cx, |window, cx| window.notify_error(message, cx));
    } else {
        app::notify_main_window(message, cx);
    }
}

/// Keeps how far long-running work is and shows it: the chip of the player bar, the
/// menu bar panel and the value the palettes show beside `cache-build`.
/// Tells the player whether the machine runs at full power, when that changed: the
/// cache build follows it. Looked at with every state and every report of a task, so
/// a build that runs follows the power source within a second.
fn tell_power(shared: &Rc<RefCell<Shared>>, cx: &App) {
    let full = honeyamp_ui::power::tier(cx) == honeyamp_ui::power::Tier::Full;
    let mut state = shared.borrow_mut();
    if state.full_power_told != Some(full) {
        state.full_power_told = Some(full);
        state.send(Request::FullPower(full));
    }
}

fn show_task(shared: &Rc<RefCell<Shared>>, progress: TaskProgress, cx: &mut App) {
    tell_power(shared, cx);
    if progress.kind.is_scan() {
        with_window(shared, cx, |window, cx| window.set_scan_progress(&progress, cx));
    }
    let (shown, watched) = {
        let mut state = shared.borrow_mut();
        if progress.finished {
            state.tasks.remove(&progress.kind);
        } else {
            let since = state.tasks.get(&progress.kind).map_or_else(Instant::now, |(since, _)| *since);
            state.tasks.insert(progress.kind, (since, progress));
        }
        (state.shown_tasks(), state.watched(cx))
    };
    media::tasks(&shown, cx);
    if let Some(watched) = &watched {
        palette::publish_state(watched.clone(), cx);
    }
    with_window(shared, cx, |window, cx| {
        window.set_tasks(&shown, cx);
        if let Some(watched) = watched {
            window.set_watched(watched, cx);
        }
    });
}

/// Hands a small cover to the queue entries that show it, and notes it for the search
/// results that do: [`flush_search_covers`] shows what arrived in the same turn at once.
fn deliver_thumbnail(shared: &Rc<RefCell<Shared>>, thumbnail: &Thumbnail, cx: &mut App) {
    let entries = shared.borrow_mut().thumbs.deliver(thumbnail);
    let visual = shared.borrow().thumbs.visual.contains_key(&thumbnail.key);
    if visual || !entries.is_empty() {
        let image = thumbnail.image.clone();
        with_window(shared, cx, move |window, cx| {
            if visual {
                window.visual_cover_ready(cx);
            }
            for entry in entries {
                window.set_queue_cover(entry, image.clone(), cx);
            }
        });
    }
}

/// Shows the search results again with the covers that arrived since: one update for
/// all that came in the turn, not one for each.
fn flush_search_covers(shared: &Rc<RefCell<Shared>>, cx: &mut App) {
    let (query, results) = {
        let mut state = shared.borrow_mut();
        if !std::mem::take(&mut state.thumbs.search_dirty) {
            return;
        }
        (state.search_query.clone(), state.search_results())
    };
    app::update_search_results(&query, results, cx);
}

fn deliver_cover(shared: &Rc<RefCell<Shared>>, thumbnail: Thumbnail, cx: &mut App) {
    let thumbnail = shared.borrow().thumbs.reuse(thumbnail);
    deliver_thumbnail(shared, &thumbnail, cx);
    deliver_grid(shared, thumbnail, cx);
}

/// Hands a grid cover to the albums that still need it and notes a missing library colour.
fn deliver_grid(shared: &Rc<RefCell<Shared>>, thumbnail: Thumbnail, cx: &mut App) {
    let (albums, sink) = {
        let mut state = shared.borrow_mut();
        let Some(mut albums) = state.thumbs.take_grid(&thumbnail) else { return };
        // A worker can finish between a rescan and the next range request.
        albums.retain(|album| state.cover_key(*album) == Some(thumbnail.key));
        // A colour the library lacks came with the thumbnail: the background job for it
        // has nothing left to do.
        if let Some(colour) = thumbnail.colour
            && state.colours_pending.remove(&thumbnail.key).is_some()
        {
            state.colours.push((thumbnail.key, colour));
        }
        if !state.first_cover_logged {
            state.first_cover_logged = true;
            log::info(format_args!("first cover after {} ms", state.started.elapsed().as_millis()));
        }
        (albums, state.sink.clone())
    };
    let Some(sink) = sink else { return };
    let colors = thumbnail.colors.or(thumbnail.colour.map(art::colors_of));
    for album in albums {
        sink.deliver(album, Cover { image: thumbnail.image.clone(), colors }, cx);
    }
}

/// Sends the measured colours to the library, which keeps them, a few seconds after
/// the first of them: each batch makes the library publish its albums anew, so on a
/// first start, when hundreds of colours come in, they go in a few batches.
fn flush_colours(shared: &Rc<RefCell<Shared>>, cx: &mut App) {
    {
        let mut state = shared.borrow_mut();
        if state.colours.is_empty() || state.colour_flush_pending {
            return;
        }
        state.colour_flush_pending = true;
    }
    let shared = shared.clone();
    cx.spawn(async move |cx| {
        cx.background_executor().timer(COLOUR_BATCH).await;
        let _work = cx.update(|cx| honeyamp_ui::debug::ui_work(cx, "timer: cover colour batch"));
        let mut state = shared.borrow_mut();
        state.colour_flush_pending = false;
        let colours = std::mem::take(&mut state.colours);
        state.send(Request::CoverColours(colours));
    })
    .detach();
}

/// Loads the images of the playing album in the background, once per album, and shows
/// them when they are ready.
fn load_art(shared: &Rc<RefCell<Shared>>, cx: &mut App) {
    let (key, file, task) = {
        let mut state = shared.borrow_mut();
        let Some(album) = state.state.as_ref().and_then(|s| s.now_playing.as_ref()).map(|now| now.album) else {
            state.art_loading = None;
            return;
        };
        let Some(view) = state.view.clone() else { return };
        let Some(id) = view.catalog.album(album) else { return };
        let Some(source) = CoverSource::of_album(view.catalog.library(), id) else {
            state.art_loading = None;
            if state.art.as_ref().is_some_and(|((loaded, _), _)| *loaded == album) {
                state.art = None;
                drop(state);
                show_art(shared, album, None, cx);
            }
            return;
        };
        // A rescan can replace the picture without changing the album or the song.
        let key = (album, source.key);
        if state.art.as_ref().is_some_and(|(loaded, _)| *loaded == key) {
            state.art_loading = None;
            return;
        }
        if state.art_loading == Some(key) {
            return;
        }
        let colour = view.catalog.library().album(id).and_then(|album| album.cover.as_ref()).and_then(|c| c.colour);
        state.art_loading = Some(key);
        let cache = state.cache.clone();
        let colors = convert::colors(colour, 0);
        let file = cache.cached_path(source.key, Variant::Large);
        (key, file, cx.background_spawn(async move { art::load(&cache, &source, colors) }))
    };
    let album = key.0;
    let shared = shared.clone();
    cx.spawn(async move |cx| {
        let art = task.await;
        cx.update(|cx| {
            let _work = honeyamp_ui::debug::ui_work(cx, "task: now playing artwork");
            {
                let mut state = shared.borrow_mut();
                if state.art_loading != Some(key) {
                    return;
                }
                state.art_loading = None;
                if state.state.as_ref().and_then(|s| s.now_playing.as_ref()).map(|now| now.album) != Some(album) {
                    return;
                }
                state.art = art.map(|art| (key, art));
            }
            show_art(&shared, album, Some(file), cx);
        });
    })
    .detach();
}

fn show_art(shared: &Rc<RefCell<Shared>>, album: LibraryKey, file: Option<PathBuf>, cx: &mut App) {
    let (now, peaks, position) = {
        let mut state = shared.borrow_mut();
        let peaks = state
            .waveform
            .as_ref()
            .filter(|waveform| Some(waveform.entry) == state.shown_entry)
            .map(|w| convert::peaks(w));
        (state.now_playing(&link_views(cx)), peaks, convert::seconds(state.position))
    };
    let image = now.as_ref().and_then(|now| now.cover.clone());
    let file = file.filter(|_| image.is_some());
    media::artwork(album, image, file, cx);
    if crate::api::external::snapshot(cx).is_some() {
        return;
    }
    with_window(shared, cx, |window, cx| {
        window.set_now_playing(now, cx);
        if let Some(peaks) = peaks {
            window.set_peaks(peaks, cx);
        }
        window.set_position(position, cx);
    });
}

fn source_target(remote: &honeyamp_core::net::playback::Remote, facet: Facet) -> Option<LinkTarget> {
    let id = match facet {
        Facet::Album => remote.album_id.as_ref().unwrap_or(&remote.id),
        Facet::Artist => remote.artist_id.as_ref()?,
        _ => return None,
    };
    let artist = if facet == Facet::Album && remote.album_id.is_some() { remote.artist_id.clone() } else { None };
    Some(LinkTarget::Source((remote.provider.clone(), remote.digest), id.clone(), artist))
}

/// What the views of the config group by: where links can lead.
fn link_views(cx: &App) -> Vec<GroupBy> {
    app::state(cx).config.views.iter().map(|view| view.group).collect()
}

/// The core player behind the [`Player`] seam.
struct LivePlayer {
    shared: Rc<RefCell<Shared>>,
    positions: Arc<Mutex<PositionFeed>>,
}

fn playlist_hit(pick: Pick) -> Option<i64> {
    let Pick::SearchResult { id } = pick else { return None };
    convert::playlist_id(id)
}

/// Recent listening also arrives asynchronously. Only a cached answer for
/// the same query can be used before the search worker replies.
fn search_pending(query: &str, cached: Option<&str>, running: bool) -> bool {
    running && cached != Some(query)
}

impl LivePlayer {
    fn play_playlist(&self, id: i64, placement: Option<Placement>, cx: &mut App) -> Result<(), PlayerError> {
        let snapshot = self.snapshot().ok_or(PlayerError::Gone { what: honeyamp_i18n::tr("queue-playlist") })?;
        crate::api::play_playlist_hit(id, placement, snapshot, cx);
        Ok(())
    }
}

impl Player for LivePlayer {
    fn media_cache(&self) -> Option<honeyamp_core::media_cache::MediaCache> {
        self.shared.borrow().core.as_ref().map(CorePlayer::media_cache)
    }

    fn album_search(&self) -> Option<(honeyamp_core::player::AlbumSearch, CoverCache)> {
        let shared = self.shared.borrow();
        Some((shared.core.as_ref()?.album_search(), shared.cache.clone()))
    }

    fn main_visibility(&mut self, visible: bool) -> Option<(f32, gpui::SharedString)> {
        self.positions.lock().unwrap_or_else(std::sync::PoisonError::into_inner).visible = visible;
        if !visible {
            return None;
        }
        let mut shared = self.shared.borrow_mut();
        let (entry, position) = shared.core.as_ref()?.position()?;
        if shared.shown_entry != Some(entry) {
            return None;
        }
        shared.position = position;
        Some((convert::seconds(position), shared.queue_time.remaining(position)))
    }

    fn window_opened(&mut self, window: WeakEntity<MainWindow>, cx: &mut App) {
        let (view, state, lyrics, waveform, browse) = {
            let mut shared = self.shared.borrow_mut();
            shared.window = Some(window);
            shared.shown_entry = None;
            shared.shown_queue = None;
            // Wake the spectrum when the new window receives its first playing state.
            shared.analysing = false;
            let browse = shared.browse.clone();
            // Position events continue while closed. The last full snapshot
            // can be minutes behind, so don't paint it or publish it to media controls.
            let mut state = shared.state.clone();
            if let Some(snapshot) = &mut state
                && snapshot.position != shared.position
            {
                Arc::make_mut(snapshot).position = shared.position;
            }
            (shared.view.clone(), state, shared.lyrics.clone(), shared.waveform.clone(), browse)
        };
        // Filling the window asks the player again (album details for the place it
        // comes back to), and the player is busy with this very call: fill it right
        // after, before the window's first frame.
        let shared = self.shared.clone();
        cx.defer(move |cx| {
            // A window that opens again comes back where the last one was, before its
            // tiles arrive: no frame shows the top of the grid first.
            if let Some(place) = browse {
                with_window(&shared, cx, |window, cx| window.restore_place(place, cx));
            }
            if let Some(view) = view {
                show_view(&shared, view, cx);
            }
            if let Some(state) = state {
                show_state(&shared, state, cx);
                with_window(&shared, cx, MainWindow::finish_track_restore);
            }
            show_lyrics(&shared, lyrics, cx);
            if let Some(waveform) = waveform {
                show_waveform(&shared, waveform, cx);
            }
            let tasks = shared.borrow().shown_tasks();
            with_window(&shared, cx, |window, cx| window.set_tasks(&tasks, cx));
        });
    }

    fn run(&mut self, command: PlayerCommand, cx: &mut App) -> Result<(), PlayerError> {
        use honeyamp_core::command::Command;
        let mut shared = self.shared.borrow_mut();
        if *command.command() == honeyamp_core::command::Command::Rescan {
            shared.rescan_asked = true;
        }
        if let Some(core) = &shared.core {
            if let (Command::Seek(change), Some(entry)) = (command.command(), command.seek_target) {
                core.seek_for(entry, *change);
                return Ok(());
            }
            match command.command() {
                Command::QueueClear | Command::Undo => crate::api::interrupt_playlists(true, cx),
                Command::Play
                | Command::Pause
                | Command::PlayPause
                | Command::Stop
                | Command::Next
                | Command::Previous
                | Command::NextAlbum
                | Command::PreviousAlbum => {
                    crate::api::interrupt_playlists(false, cx);
                }
                _ => {}
            }
            // The dispatcher sends only the player's commands.
            if command.count() > 1 {
                core.send(Request::Counted(command.command().clone(), command.count()));
            } else {
                let _ = core.command(command.command().clone());
            }
        }
        Ok(())
    }

    fn play(&mut self, pick: Pick, cx: &mut App) -> Result<(), PlayerError> {
        if let Some(id) = playlist_hit(pick) {
            return self.play_playlist(id, None, cx);
        }
        let shared = self.shared.borrow();
        let request = match pick {
            Pick::QueueTrack { entry, track } => Request::JumpTo(
                shared.entry(entry, track).ok_or(PlayerError::Gone { what: honeyamp_i18n::tr("app-that-track") })?,
            ),
            Pick::QueueAlbum { entry } => Request::JumpTo(
                shared.entry(entry, 0).ok_or(PlayerError::Gone { what: honeyamp_i18n::tr("app-that-album") })?,
            ),
            pick => {
                let (target, file) = shared
                    .target_at_file(pick)
                    .ok_or(PlayerError::Gone { what: honeyamp_i18n::tr("app-that-album") })?;
                shared.note_pick(pick, &target);
                match (target, file) {
                    (Target::Track(key), Some(file)) => shared
                        .state
                        .as_ref()
                        .and_then(|state| convert::current_block_entry(&state.queue, &key.to_string(), &file))
                        .map_or(Request::PlayAlbumFile(key, file), Request::JumpTo),
                    (target, _) => Request::Play(target),
                }
            }
        };
        crate::api::interrupt_playlists(matches!(request, Request::Play(_) | Request::PlayAlbumFile(..)), cx);
        shared.send(request);
        Ok(())
    }

    fn play_from_line(&mut self, pick: Pick, cx: &mut App) -> Result<(), PlayerError> {
        let shared = self.shared.borrow();
        let target = match pick {
            Pick::SearchResult { .. } => shared.target(pick),
            // A track the filter found in its lyrics: from the first line it found.
            Pick::AlbumTrack { .. } => shared.target(pick).map(|target| match target {
                Target::Track(track) => shared
                    .current_filter()
                    .and_then(|filter| {
                        filter
                            .units
                            .iter()
                            .flat_map(|unit| &unit.albums)
                            .flat_map(|album| &album.tracks)
                            .find(|found| found.key == track)
                    })
                    .and_then(|found| found.line)
                    .map_or(Target::Track(track), |time| Target::LyricLine { track, time }),
                other => other,
            }),
            _ => {
                drop(shared);
                return self.play(pick, cx);
            }
        };
        let target = target.ok_or(PlayerError::Gone { what: honeyamp_i18n::tr("app-that-line") })?;
        shared.note_pick(pick, &target);
        crate::api::interrupt_playlists(true, cx);
        shared.send(Request::PlayFromLine(target));
        Ok(())
    }

    fn fetch_album_lyrics(&mut self, pick: Pick, _: &mut App) -> Result<(), PlayerError> {
        let shared = self.shared.borrow();
        let album = match pick {
            Pick::Album { album } | Pick::AlbumTrack { album, .. } => {
                shared.album(album).and_then(|(library, id)| Some(library.album(id)?.key))
            }
            _ => None,
        };
        shared.send(Request::FetchAlbumLyrics(
            album.ok_or(PlayerError::Gone { what: honeyamp_i18n::tr("app-that-album") })?,
        ));
        Ok(())
    }

    fn enqueue(&mut self, pick: Pick, placement: Placement, cx: &mut App) -> Result<(), PlayerError> {
        if let Some(id) = playlist_hit(pick) {
            return self.play_playlist(id, Some(placement), cx);
        }
        let shared = self.shared.borrow();
        let (target, file) =
            shared.target_at_file(pick).ok_or(PlayerError::Gone { what: honeyamp_i18n::tr("app-that-album") })?;
        shared.note_pick(pick, &target);
        shared.send(match file {
            Some(path) => Request::SelectionAtFiles(vec![(target, Some(path))], Some(placement)),
            None => Request::Enqueue(target, placement),
        });
        Ok(())
    }

    fn selection(&mut self, picks: Vec<Pick>, placement: Option<Placement>, cx: &mut App) -> Result<(), PlayerError> {
        Pick::validate_selection(&picks)?;
        let shared = self.shared.borrow();
        let targets = picks
            .iter()
            .map(|&pick| shared.target_at_file(pick))
            .collect::<Option<Vec<_>>>()
            .ok_or(PlayerError::Gone { what: honeyamp_i18n::tr("app-that-selection") })?;
        // A range does not express a preference for any one filter result.
        if let [(target, _)] = targets.as_slice() {
            shared.note_pick(picks[0], target);
        }
        if placement.is_none() {
            crate::api::interrupt_playlists(true, cx);
        }
        shared.send(Request::SelectionAtFiles(targets, placement));
        Ok(())
    }

    fn playlist_tracks(&self, picks: Vec<Pick>) -> Option<Vec<PlaylistTrack>> {
        let shared = self.shared.borrow();
        let mut tracks = Vec::new();
        for pick in picks {
            match pick {
                Pick::Album { album } => {
                    let (library, id) = shared.album(album)?;
                    let album = library.album_tracks(id);
                    if album.is_empty() {
                        return None;
                    }
                    tracks.extend(album.iter().map(|track| PlaylistTrack::Local(track.key)));
                }
                Pick::AlbumTrack { album, track } => {
                    let (library, id) = shared.album(album)?;
                    tracks.push(PlaylistTrack::Local(library.album_tracks(id).get(track)?.key));
                }
                _ => return None,
            }
        }
        (!tracks.is_empty()).then_some(tracks)
    }

    fn remove(&mut self, pick: Pick, _: &mut App) -> Result<(), PlayerError> {
        let shared = self.shared.borrow();
        match pick {
            Pick::QueueTrack { entry, track } => {
                let entry = shared
                    .entry(entry, track)
                    .ok_or(PlayerError::Gone { what: honeyamp_i18n::tr("app-that-track") })?;
                shared.send(Request::Remove(vec![entry]));
            }
            Pick::QueueAlbum { entry } => {
                let entries = shared
                    .block_entries(entry)
                    .ok_or(PlayerError::Gone { what: honeyamp_i18n::tr("app-that-album") })?;
                shared.send(Request::Remove(entries));
            }
            Pick::Album { .. } | Pick::Group { .. } | Pick::AlbumTrack { .. } | Pick::SearchResult { .. } => {}
        }
        Ok(())
    }

    fn history_sync(&self) -> Option<(Vec<std::path::PathBuf>, honeyamp_core::player::HistorySync)> {
        let shared = self.shared.borrow();
        let state = shared.state.as_ref()?;
        Some((state.library_roots.clone(), state.history_sync.clone()))
    }

    fn set_history_sync(&mut self, root: Option<std::path::PathBuf>) {
        self.shared.borrow().send(Request::HistorySync(root));
    }

    fn remove_entries(&mut self, entries: Vec<u64>, _: &mut App) -> Result<(), PlayerError> {
        self.shared.borrow().send(Request::Remove(entries.into_iter().map(EntryId).collect()));
        Ok(())
    }

    fn move_queue(&mut self, movement: &honeyamp_ui::queue::QueueMove) {
        self.shared.borrow().send(Request::MoveQueue {
            entries: movement.entries.iter().copied().map(EntryId).collect(),
            anchor: EntryId(movement.anchor),
            after: movement.after,
        });
    }

    fn queue_menu_entries(&self, block: u64) -> Option<Vec<u64>> {
        Some(self.shared.borrow().block_entries(block)?.into_iter().map(|entry| entry.0).collect())
    }

    fn album_details(&mut self, album: AlbumKey, cx: &mut App) -> Option<AlbumDetails> {
        let mut shared = self.shared.borrow_mut();
        let (library, id) = shared.album(album)?;
        let library = library.clone();
        let playing = shared
            .state
            .as_ref()
            .and_then(|state| state.now_playing.as_ref())
            .filter(|now| library.album(id).is_some_and(|album| album.key == now.album))
            .and_then(|now| shared.view.as_ref()?.catalog.playing_row(id, now.track, &now.path));
        let matched = library.album(id).and_then(|record| {
            let filter = shared.current_filter()?;
            filter
                .units
                .iter()
                .flat_map(|unit| unit.albums.iter())
                .find(|found| found.id == id && found.key == record.key)
        });
        // The links lead to the group views the config has.
        let views = link_views(cx);
        let (details, links) =
            convert::album_details(&library, id, playing, matched, &views, note_filter(&shared, cx))?;
        shared.links.extend(links);
        Some(details)
    }

    fn group_details(&mut self, group: AlbumKey, _: &mut App) -> Option<GroupDetails> {
        let shared = self.shared.borrow();
        let library = shared.view.as_ref()?.catalog.library().clone();
        // The albums of the group the live filter matched, with the reasons.
        let index = *shared.groups.get(&group)?;
        let matched = shared
            .current_filter()
            .and_then(|filter| filter.units.iter().find(|unit| unit.index == index))
            .map_or(&[][..], |unit| unit.albums.as_slice());
        Some(convert::group_details(&library, shared.group(group)?, matched))
    }

    fn save_place(&mut self, place: BrowsePlace, _: &mut App) {
        let mut shared = self.shared.borrow_mut();
        if let Some(state) = shared.browse_state(&place) {
            shared.send(Request::SaveBrowseState(state));
        }
        shared.browse = Some(place);
    }

    fn locate(&mut self, pick: Pick, cx: &mut App) -> Option<LinkTarget> {
        if let Some(target) = self.shared.borrow().queue_source(pick, Facet::Album) {
            return Some(target);
        }
        if let Some(id) = playlist_hit(pick) {
            return Some(LinkTarget::Playlist(id));
        }
        let shared = self.shared.borrow();
        let library = shared.view.as_ref()?.catalog.library().clone();
        let views = &app::state(cx).config.views;
        let group = |by: GroupBy, key: GroupKey| convert::link_target(&convert::Link::Group { by, key }, views);
        let target = shared.target(pick)?;
        match &target {
            Target::Artist(key) => return group(GroupBy::Artist, GroupKey::Artist(*key)),
            Target::Year(year) => return group(GroupBy::Year, GroupKey::Year(*year)),
            Target::Genre(genre) => return group(GroupBy::Genre, GroupKey::Genre(genre.clone())),
            Target::Album(_) | Target::Track(_) | Target::LyricLine { .. } => {}
        }
        let (album, track) = shared.album_of(&target)?;
        let link =
            convert::Link::Album { album: library.album(album)?.key, track: track.map_or(0, |(place, _)| place) };
        convert::link_target(&link, views)
    }

    fn locate_related(&mut self, pick: Pick, facet: Facet, cx: &mut App) -> Option<LinkTarget> {
        if let Some(target) = self.shared.borrow().queue_source(pick, facet) {
            return Some(target);
        }
        let shared = self.shared.borrow();
        let library = shared.view.as_ref()?.catalog.library().clone();
        let views = &app::state(cx).config.views;
        let group = |by: GroupBy, key: GroupKey| convert::link_target(&convert::Link::Group { by, key }, views);
        let target = shared.target(pick)?;
        // An artist, a year or a genre has only itself.
        match (&target, facet) {
            (Target::Artist(key), Facet::Artist) => return group(GroupBy::Artist, GroupKey::Artist(*key)),
            (Target::Year(year), Facet::Year) => return group(GroupBy::Year, GroupKey::Year(*year)),
            (Target::Genre(genre), Facet::Genre) => return group(GroupBy::Genre, GroupKey::Genre(genre.clone())),
            (Target::Artist(_) | Target::Year(_) | Target::Genre(_), _) => return None,
            (Target::Album(_) | Target::Track(_) | Target::LyricLine { .. }, _) => {}
        }
        let (id, track) = shared.album_of(&target)?;
        let album = library.album(id)?;
        let first = |by: GroupBy| GroupKey::of_album(by, album, &library).into_iter().next();
        match facet {
            Facet::Album => {
                let track = track.map_or(0, |(place, _)| place);
                convert::link_target(&convert::Link::Album { album: album.key, track }, views)
            }
            Facet::Artist => {
                if let Some(artist) = track.and_then(|(_, track)| track.artists.first()).copied() {
                    let link =
                        convert::artist_link(&library, artist, views.iter().any(|view| view.group == GroupBy::Artist))?;
                    convert::link_target(&link, views)
                } else {
                    group(GroupBy::Artist, first(GroupBy::Artist)?)
                }
            }
            Facet::Year => group(GroupBy::Year, GroupKey::Year(album.year?)),
            Facet::Genre => group(GroupBy::Genre, first(GroupBy::Genre)?),
        }
    }

    fn folder_for(&mut self, pick: Pick) -> Option<PathBuf> {
        let shared = self.shared.borrow();
        let catalog = &shared.view.as_ref()?.catalog;
        let library = catalog.library();
        // Queue occurrences retain the exact file, even when two library
        // roots contain copies with the same tags and recording key.
        let track = match pick {
            Pick::QueueTrack { entry, track } => shared.queue_block(entry)?.tracks.get(track)?,
            Pick::QueueAlbum { entry } => shared.queue_block(entry)?.tracks.first()?,
            Pick::Group { .. } => return None,
            Pick::Album { album } => return library.album_dir(shared.album(album)?.1),
            Pick::AlbumTrack { album, track } => {
                let id = library.album(shared.album(album)?.1)?.track_ids().nth(track)?;
                return Some(library.track_path(id)?.parent()?.to_owned());
            }
            Pick::SearchResult { .. } => {
                return match shared.target(pick)? {
                    Target::Album(key) => library.album_dir(catalog.album(key)?),
                    Target::Track(key) | Target::LyricLine { track: key, .. } => {
                        Some(library.track_path(catalog.track(key)?)?.parent()?.to_owned())
                    }
                    _ => None,
                };
            }
        };
        let path = track.file.as_deref()?;
        if matches!(pick, Pick::QueueAlbum { .. }) {
            let id = catalog.track_at_file(track.key.parse().ok()?, path)?;
            library.album_dir(library.track(id)?.album)
        } else {
            Some(path.parent()?.to_owned())
        }
    }

    fn file_to_share(&mut self, pick: Pick) -> Option<Result<ShareItem, ArchiveError>> {
        let shared = self.shared.borrow();
        let view = shared.view.as_ref()?;
        let library = view.catalog.library();
        let album_archive = |album| {
            ArchivePlan::new(library, album).map(|plan| ShareItem::Archive(ShareArchive::Album(Arc::new(plan))))
        };
        match pick {
            Pick::QueueTrack { entry, track } => {
                let block = shared.queue_block(entry)?;
                let queued = block.tracks.get(track)?;
                let path = queued.file.clone()?;
                let id = queued.key.parse().ok().and_then(|key| view.catalog.track_at_file(key, &path));
                let album = queued.album_title.as_deref().unwrap_or(&block.title);
                let plan = id.and_then(|id| TrackPlan::new(library, id));
                return Some(Ok(ShareItem::track(path, plan, &queued.title, &queued.artist, album)));
            }
            Pick::QueueAlbum { entry } => {
                let block = shared.queue_block(entry).filter(|block| block.whole)?;
                let first = block.tracks.first()?;
                let track = view.catalog.track_at_file(first.key.parse().ok()?, first.file.as_deref()?)?;
                let album = library.track(track)?.album;
                let ids = library.album(album)?.track_ids();
                if ids.len() != block.tracks.len()
                    || !ids.zip(&block.tracks).all(|(id, queued)| library.track_path(id) == queued.file)
                {
                    return None;
                }
                return Some(album_archive(album));
            }
            _ => {}
        }
        match shared.target(pick)? {
            Target::Album(key) if !matches!(pick, Pick::Group { .. }) => Some(album_archive(view.catalog.album(key)?)),
            Target::Track(key) | Target::LyricLine { track: key, .. } => {
                let id = match pick {
                    Pick::AlbumTrack { album, track } => {
                        library.album(shared.album(album)?.1)?.track_ids().nth(track)?
                    }
                    _ => view.catalog.track(key)?,
                };
                ShareItem::library_track(library, id).map(Ok)
            }
            Target::Artist(artist) => Some(
                ArtistArchivePlan::new(&view.catalog, artist)
                    .map(|plan| ShareItem::Archive(ShareArchive::Artist(Arc::new(plan)))),
            ),
            _ => None,
        }
    }

    fn describe(&mut self, pick: Pick, separator: &str, _: &mut App) -> Option<String> {
        let shared = self.shared.borrow();
        match pick {
            Pick::QueueAlbum { entry } => {
                let album = shared.queue_block(entry)?;
                return Some(named(&album.title, &album.artist, separator));
            }
            Pick::QueueTrack { entry, track } => {
                let track = shared.queue_block(entry)?.tracks.get(track)?;
                return Some(named(&track.title, &track.artist, separator));
            }
            _ => {}
        }
        let library = shared.view.as_ref()?.catalog.library().clone();
        let target = shared.target(pick)?;
        match &target {
            Target::Artist(key) => library.artist(library.artist_by_key(*key)?).map(|artist| artist.name.clone()),
            Target::Year(year) => Some(year.to_string()),
            Target::Genre(genre) => Some(genre.clone()),
            Target::Album(_) | Target::Track(_) | Target::LyricLine { .. } => match shared.album_of(&target)? {
                (_, Some((_, track))) => Some(named(&track.title, &track.artist, separator)),
                (album, None) => library.album(album).map(|album| named(&album.title, &album.artist, separator)),
            },
        }
    }

    fn follow_link(&mut self, link: u64, cx: &mut App) -> Option<LinkTarget> {
        if let Some(state) = crate::api::external::snapshot(cx)
            && let Some((source, _)) = crate::api::external::provider(cx)
        {
            for id in [&state.artist_id, &state.album_id].into_iter().flatten() {
                let target = convert::Link::Source(source.clone(), id.clone(), None);
                if target.id() == link {
                    return convert::link_target(&target, &app::state(cx).config.views);
                }
            }
        }
        let target = self.shared.borrow().links.get(&link).cloned()?;
        convert::link_target(&target, &app::state(cx).config.views)
    }

    fn playing_target(&mut self, facet: Facet, cx: &mut App) -> Option<LinkTarget> {
        if let Some(state) = crate::api::external::snapshot(cx) {
            let (source, _) = crate::api::external::provider(cx)?;
            let id = match facet {
                Facet::Album => state.album_id.as_ref().or(state.id.as_ref()),
                Facet::Artist => state.artist_id.as_ref(),
                _ => None,
            }?;
            return Some(LinkTarget::Source(source.clone(), id.clone(), None));
        }
        let shared = self.shared.borrow();
        let now = shared.state.as_ref()?.now_playing.as_ref()?;
        if let Some(remote) = &now.remote {
            return source_target(remote, facet);
        }
        let view = shared.view.as_ref()?;
        let library = view.catalog.library();
        let id = view.catalog.album(now.album)?;
        let album = library.album(id)?;
        let first = |by: GroupBy| GroupKey::of_album(by, album, library).into_iter().next();
        let link = match facet {
            Facet::Artist => convert::Link::Group { by: GroupBy::Artist, key: first(GroupBy::Artist)? },
            Facet::Year => convert::Link::Group { by: GroupBy::Year, key: GroupKey::Year(album.year?) },
            Facet::Genre => convert::Link::Group { by: GroupBy::Genre, key: first(GroupBy::Genre)? },
            Facet::Album => {
                let track = view.catalog.playing_row(id, now.track, &now.path).unwrap_or(0);
                convert::Link::Album { album: album.key, track }
            }
        };
        convert::link_target(&link, &app::state(cx).config.views)
    }

    fn search(&mut self, query: &str, thumbnail_side: u32, _: &mut App) -> SearchResults {
        let mut shared = self.shared.borrow_mut();
        let retain = shared.search_pictures.search(Some(query.to_string()), thumbnail_side);
        if let Some(core) = &shared.core {
            core.search(query);
        }
        shared.search_sent = Some((query.to_string(), Instant::now()));
        if !retain {
            shared.search = SearchResults::default();
        }
        // A language or cover refresh can republish this snapshot before the new rows arrive.
        shared.search.pending = search_pending(query, retain.then_some(&shared.search_query), shared.core.is_some());
        shared.search_results()
    }

    fn playlists_changed(&mut self) {
        let mut state = self.shared.borrow_mut();
        let Shared { core, search_pictures, .. } = &mut *state;
        if let Some(core) = core
            && let Some(query) = search_pictures.playlists_changed()
        {
            core.search(query);
        }
    }

    fn end_search(&mut self) {
        let mut shared = self.shared.borrow_mut();
        shared.search_pictures.search(None, 0);
        // A posted pick still needs the targets and query, but the rows are gone.
        shared.search = SearchResults::default();
        shared.thumbs.end_search();
        search_pictures::request(&shared);
    }

    fn filter_line(&self, query: &str, tile: AlbumKey) -> Option<Pick> {
        let shared = self.shared.borrow();
        let filter = shared.current_filter()?;
        if filter.text != query || shared.filter_query != query {
            return None;
        }
        // Grid positions need not be filter indices. Duplicate album tiles collapse.
        let key = if let Some(group) = shared.group(tile) {
            UnitKey::Group(group.key.clone())
        } else {
            let (library, id) = shared.album(tile)?;
            UnitKey::Album(library.album(id)?.key)
        };
        let (album, hit) = filter.units.iter().find(|unit| unit.key == key)?.first_lyric()?;
        let album = grid_key(&album.key);
        let (library, id) = shared.album(album)?;
        let track = library.album(id)?.track_ids().position(|track| track == hit.id)?;
        Some(Pick::AlbumTrack { album, track })
    }

    fn filter(&mut self, text: &str, _: &mut App) {
        let mut shared = self.shared.borrow_mut();
        text.clone_into(&mut shared.filter_query);
        if text.trim().is_empty() {
            shared.filter = None;
        }
        if let Some(core) = &shared.core {
            core.filter(text);
        }
        shared.filter_sent = Some((text.to_string(), Instant::now()));
    }

    fn engine_stats(&mut self, _: &mut App) -> Option<honeyamp_core::audio::EngineReading> {
        self.shared.borrow().core.as_ref().map(CorePlayer::engine_stats)
    }

    fn estimate_caches(&mut self, done: EstimateDone, _: &mut App) {
        let mut shared = self.shared.borrow_mut();
        // One estimate answers everybody who asked meanwhile.
        if shared.estimates.is_empty() {
            shared.send(Request::EstimateCaches);
        }
        shared.estimates.push(done);
    }

    fn merge_data(&mut self, path: std::path::PathBuf, _: &mut App) -> Option<crate::player::MergeResult> {
        self.shared.borrow().core.as_ref().map(|core| core.merge_data(path))
    }

    fn task(&mut self, kind: TaskKind, _: &mut App) -> Option<TaskProgress> {
        self.shared.borrow().tasks.get(&kind).map(|(_, progress)| progress.clone())
    }

    fn snapshot(&self) -> Option<crate::player::Snapshot> {
        let shared = self.shared.borrow();
        let state = shared.state.clone()?;
        let catalog = shared.view.as_ref()?.catalog.clone();
        let progress = shared
            .core
            .as_ref()?
            .progress()
            .filter(|p| state.now_playing.as_ref().is_some_and(|track| track.entry == p.entry));
        let position = progress.map_or(shared.position, |p| p.position);
        let listen = progress.and_then(|p| p.listen);
        Some(crate::player::Snapshot { state, catalog, position, listen })
    }

    fn source_request(&mut self, request: Request) {
        self.shared.borrow().send(request);
    }

    fn permissions_changed(&mut self) {
        self.shared.borrow().send(Request::ReloadPermissions);
    }

    fn config_changed(&mut self, config: &Config, _: &mut App) {
        self.shared.borrow().send(Request::SetConfig(Box::new(config.clone())));
        self.playlists_changed();
    }

    fn save_window_frame(&mut self, frame: honeyamp_core::store::WindowFrame, _: &mut App) {
        self.shared.borrow().send(Request::SaveWindowFrame(frame));
    }

    fn save_command_usage(&mut self, usage: honeyamp_core::command::CommandUsage, _: &mut App) {
        self.shared.borrow().send(Request::SaveCommandUsage(usage));
    }

    fn quitting(&mut self, _: &mut App) {
        let mut shared = self.shared.borrow_mut();
        let colours = std::mem::take(&mut shared.colours);
        if !colours.is_empty() {
            shared.send(Request::CoverColours(colours));
        }
        let core = shared.core.take();
        drop(shared);
        if let Some(core) = core {
            // Saves the session and waits for the player's threads.
            core.shutdown();
        }
    }
}

/// The library's cover pool behind the [`CoverProvider`] seam.
struct LiveCovers {
    shared: Rc<RefCell<Shared>>,
    cache_dir: PathBuf,
}

impl CoverProvider for LiveCovers {
    fn visual_covers(&mut self, albums: &[AlbumKey]) -> HashMap<AlbumKey, Arc<RenderImage>> {
        let mut shared = self.shared.borrow_mut();
        let mut ready = HashMap::new();
        let mut wanted = HashSet::new();
        for &album in albums {
            let Some((library, id)) = shared.album(album) else { continue };
            let Some(key) = library.album(id).and_then(|album| album.cover.as_ref()).map(|cover| cover.key) else {
                continue;
            };
            wanted.insert(key);
            if let Some(thumb) = shared.thumbs.for_row(key) {
                ready.insert(album, thumb.image.clone());
            }
        }
        // A repaint or a thumbnail arriving must not restart the cover pool.
        if shared.thumbs.visual.len() != wanted.len() || shared.thumbs.visual.keys().any(|key| !wanted.contains(key)) {
            shared.thumbs.visual = albums
                .iter()
                .filter_map(|&album| shared.album(album))
                .filter_map(|(library, id)| CoverSource::of_album(library, id))
                .map(|source| (source.key, source))
                .collect();
            shared.request_thumbs();
        }
        ready
    }

    fn queue_covers(
        &mut self,
        range: std::ops::Range<usize>,
        rows: Vec<(usize, usize, u64)>,
        cx: &mut App,
    ) -> Option<Vec<QueueCover>> {
        let mut shared = self.shared.borrow_mut();
        if crate::api::external::snapshot(cx).is_some() {
            let queue = cx.try_global::<crate::api::external::DeviceQueue>()?;
            shared.stream_art.set_rows(&queue.view, range, &rows);
            let ready = shared.stream_art.ready_rows();
            drop(shared);
            stream_art::request(&self.shared, cx);
            return Some(ready);
        }
        let queue = shared.shown_queue.clone()?;
        if shared.queue_window == range && shared.playlist_rows.is_empty() && rows.is_empty() {
            return Some(Vec::new());
        }
        shared.playlist_rows = rows;
        let ready = shared.queue_thumbnails(&queue, range);
        shared.request_thumbs();
        drop(shared);
        stream_art::request(&self.shared, cx);
        Some(ready)
    }

    fn initial_artist_pictures(&self, tiles: &[AlbumKey]) -> Vec<(AlbumKey, Arc<RenderImage>)> {
        let artists: Vec<_> = {
            let shared = self.shared.borrow();
            if !shared.artist_pictures_on() {
                return Vec::new();
            }
            tiles
                .iter()
                .filter_map(|&tile| match shared.group(tile)?.key {
                    GroupKey::Artist(artist) => Some((tile, artist)),
                    _ => None,
                })
                .collect()
        };
        let cache_dir = &self.cache_dir;
        // Only the first viewport waits on these local files. Later range changes
        // use the ordinary background requests.
        artists
            .into_par_iter()
            .filter_map(|(tile, artist)| {
                let path = cached_picture(cache_dir, artist)?;
                Some((tile, decode_picture(&path)?))
            })
            .collect()
    }

    fn request(&mut self, albums: Vec<AlbumKey>, sink: CoverSink, cx: &mut App) {
        let mut shared = self.shared.borrow_mut();
        shared.sink = Some(sink);
        let Some(view) = shared.view.clone() else { return };
        let library = view.catalog.library();
        // The tiles of artists ask for the artists' pictures: those known are loaded,
        // the others wished for, nearest first.
        let mut wishes = Vec::new();
        let mut known = Vec::new();
        let pictures_on = shared.artist_pictures_on();
        for album in albums.iter().filter(|_| pictures_on) {
            let Some(GroupKey::Artist(artist)) = shared.group(*album).map(|group| &group.key) else { continue };
            match shared.artist_pictures.get(artist) {
                Some(Some(path)) => known.push((*album, path.clone())),
                Some(None) => {}
                None => wishes.push(ArtistWish {
                    artist: *artist,
                    name: shared.group(*album).map_or_else(String::new, |g| g.title.clone()),
                }),
            }
        }
        if let Some(core) = &shared.core {
            core.artist_pictures(wishes);
        }
        let Shared { keys, thumbs, .. } = &mut *shared;
        let ready = thumbs.replace_grid(albums.into_iter().filter_map(|album| {
            let source = CoverSource::of_album(library, keys.album(album)?)?;
            Some((album, source))
        }));
        shared.request_thumbs();
        drop(shared);
        if !ready.is_empty() {
            let shared = self.shared.clone();
            cx.defer(move |cx| {
                for thumbnail in ready {
                    deliver_grid(&shared, thumbnail, cx);
                }
                flush_colours(&shared, cx);
            });
        }
        for (tile, path) in known {
            load_picture(&self.shared, tile, path, true, cx);
        }
    }
}

/// The player answered for an artist's picture: kept for the run, and shown on the
/// artist's tile when the current view has one.
fn artist_picture(
    shared: &Rc<RefCell<Shared>>,
    artist: ArtistKey,
    picture: Option<PathBuf>,
    cached: bool,
    cx: &mut App,
) {
    let tile = {
        let mut state = shared.borrow_mut();
        // An answer that was on its way when the pictures were switched off.
        if !state.artist_pictures_on() {
            return;
        }
        state.artist_pictures.insert(artist, picture.clone());
        let key = convert::group_key(&GroupKey::Artist(artist));
        state.groups.contains_key(&key).then_some(key)
    };
    if let Some(path) = picture {
        if let Some(tile) = tile {
            load_picture(shared, tile, path.clone(), cached, cx);
        }
        search_pictures::deliver(shared, artist, path, cached, cx);
    }
}

fn decode_picture(path: &std::path::Path) -> Option<Arc<RenderImage>> {
    let picture = honeyamp_core::net::load_picture(path)?;
    honeyamp_ui::images::render_image(picture.width, picture.height, picture.rgba)
}

/// Decodes an artist's picture in the background and hands it to the grid.
fn load_picture(shared: &Rc<RefCell<Shared>>, tile: AlbumKey, path: PathBuf, cached: bool, cx: &mut App) {
    if !shared.borrow_mut().artist_pictures_loading.insert(tile) {
        return;
    }
    let task = cx.background_spawn(async move { decode_picture(&path) });
    let shared = shared.clone();
    cx.spawn(async move |cx| {
        let image = task.await;
        cx.update(|cx| {
            let _work = honeyamp_ui::debug::ui_work(cx, "task: artist picture");
            let (sink, on) = {
                let mut state = shared.borrow_mut();
                state.artist_pictures_loading.remove(&tile);
                (state.sink.clone(), state.artist_pictures_on())
            };
            // Decoded while the pictures were switched off: not shown.
            if let (Some(sink), Some(image), true) = (sink, image, on) {
                sink.deliver_artist_picture(tile, image, cached, cx);
            }
        });
    })
    .detach();
}

/// Asks the cover pool, behind whatever is on screen, for the colours of the covers
/// the library has no colour for yet: they colour the placeholders of the grid, and the
/// library keeps them for the next start.
fn prepare_colours(shared: &mut Shared, view: &ArrangedView) {
    let library = view.catalog.library();
    let mut requests = Vec::new();
    for &id in view.catalog.albums() {
        let Some(album) = library.album(id) else { continue };
        if album.cover.as_ref().is_none_or(|cover| cover.colour.is_some()) {
            continue;
        }
        let Some(source) = CoverSource::of_album(library, id) else { continue };
        if let std::collections::hash_map::Entry::Vacant(slot) = shared.colours_pending.entry(source.key) {
            slot.insert(grid_key(&album.key));
            requests.push(CoverRequest::Prepare { source, need_colour: true });
        }
    }
    shared.pool.enqueue(requests);
}

/// A colour measured in the background: it goes to the grid and to the library.
fn colour_prepared(shared: &Rc<RefCell<Shared>>, key: CoverKey, colour: LibraryRgb, cx: &mut App) {
    let album = {
        let mut state = shared.borrow_mut();
        let Some(album) = state.colours_pending.remove(&key) else { return };
        state.colours.push((key, colour));
        if state.cover_key(album) != Some(key) {
            return;
        }
        album
    };
    with_window(shared, cx, |window, cx| window.set_album_colors(vec![(album, art::colors_of(colour))], cx));
}

#[cfg(test)]
mod tests {
    use super::{Duration, EntryId, Event, Instant, PositionFeed, Update, push_event, seed_window};

    #[test]
    fn recent_listening_is_pending_until_the_empty_query_returns() {
        use super::search_pending;
        assert!(search_pending("", None, true));
        assert!(!search_pending("", None, false));
        assert!(search_pending("", Some("night"), true));
        assert!(!search_pending("", Some(""), true));
        assert!(!search_pending("night", Some("night"), true));
    }

    #[test]
    fn playing_track_without_an_album_opens_itself_and_never_uses_an_artist_as_a_release() {
        use super::{Facet, LinkTarget, source_target};
        let mut track: honeyamp_core::net::playback::Remote = serde_json::from_value(serde_json::json!({
            "provider":"music", "digest":vec![1;32], "id":"song", "title":"Song", "artist":"Sky", "artist_id":"artist",
            "album":"", "duration_ms":1000, "extension":"mp3"
        }))
        .unwrap();
        assert!(matches!(source_target(&track,Facet::Album), Some(LinkTarget::Source(_,id,None)) if id=="song"));
        assert!(source_target(&track, Facet::Year).is_none());
        assert!(source_target(&track, Facet::Genre).is_none());
        track.album_id = Some("release".into());
        assert!(
            matches!(source_target(&track,Facet::Album), Some(LinkTarget::Source(_,id,Some(artist))) if id=="release" && artist=="artist")
        );
    }

    #[test]
    fn keeping_tiles_requires_an_active_filter_on_the_same_view_and_order() {
        use super::{FilterOrder, GroupKey, UnitKey, ViewFilter, same_tiles};
        use honeyamp_core::player::{Place, Relevance, Tier, UnitMatch};
        let unit = |index| UnitMatch {
            index,
            key: UnitKey::Group(GroupKey::Genre(format!("genre {index}"))),
            name: true,
            albums: vec![],
            relevance: Relevance {
                tier: Tier::Word,
                detail: Tier::Word,
                place: Place::Name,
                boost: 0,
                popularity: 0,
                score: 1,
            },
        };
        let old =
            ViewFilter { active: true, text: "sky".into(), units: vec![unit(2), unit(0)], ..ViewFilter::default() };
        let mut next = ViewFilter { text: "sky blue".into(), complete: true, ..old.clone() };
        assert!(same_tiles(&old, &next));
        next.units.reverse();
        assert!(!same_tiles(&old, &next));
        next.units.reverse();
        next.order = FilterOrder::View;
        assert!(!same_tiles(&old, &next));
        next.order = old.order;
        next.view_generation += 1;
        assert!(!same_tiles(&old, &next));
        assert!(!same_tiles(&old, &ViewFilter { active: false, ..old.clone() }));
    }

    #[test]
    fn hidden_position_feed_preserves_new_tracks_seeks_seconds_and_elapsed_time() {
        let start = Instant::now();
        let mut feed = PositionFeed::default();
        let mut tick = |entry, ms, after| {
            feed.forward(EntryId(entry), Duration::from_millis(ms), start + Duration::from_millis(after))
        };
        assert!(tick(1, 960, 0));
        assert!(!tick(1, 993, 33));
        assert!(tick(1, 1026, 66));
        assert!(tick(2, 1059, 99));
        assert!(tick(2, 1030, 132));
        assert!(tick(2, 1310, 165));
        assert!(!tick(2, 1343, 198));
        assert!(tick(2, 1376, 350));
        feed.visible = true;
        assert!(feed.forward(EntryId(2), Duration::from_millis(1399), start + Duration::from_millis(383)));
    }

    #[test]
    fn only_consecutive_position_ticks_are_replaced() {
        let tick = |id| Event::Update(Update::Position { entry: EntryId(id), position: Duration::from_secs(id) });
        let mut batch = Vec::new();
        for event in [tick(1), tick(2), Event::Update(Update::Lyrics(None)), tick(3), tick(4)] {
            push_event(&mut batch, event);
        }
        assert!(matches!(
            batch.as_slice(),
            [
                Event::Update(Update::Position { entry: EntryId(2), .. }),
                Event::Update(Update::Lyrics(None)),
                Event::Update(Update::Position { entry: EntryId(4), .. })
            ]
        ));
    }

    #[test]
    fn a_queue_snapshot_only_seeds_a_bounded_range() {
        assert_eq!(seed_window(0..0, 100_000), 0..16);
        assert_eq!(seed_window(980..1010, 100_000), 980..1010);
        assert_eq!(seed_window(980..1010, 999), 980..999);
        assert_eq!(seed_window(980..1010, 50), 0..16);
        assert_eq!(seed_window(980..1010, 12), 0..12);
        assert_eq!(seed_window(0..16, 0), 0..0);
    }
}
