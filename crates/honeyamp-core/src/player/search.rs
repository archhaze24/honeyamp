//! Search: feeding the index from the library and answering queries and filters on a
//! thread of their own.
//!
//! The index holds the catalog's albums (one copy each, see [`crate::catalog`]), every
//! artist, the tracks of those albums and the lyrics selected for playback. Popularity
//! uses play counts on a logarithmic scale (the most played item is 1). Updating lyrics
//! keeps the play counts from the last catalog build.
//!
//! The search popup and the filter of the view are two fields: a keystroke in one cancels
//! the older query of that field only. An empty query of the popup is answered with the
//! recent listening ([`SectionKind::Recent`]), which the player thread keeps up to date.

use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime};

use honeyamp_library::lrc::shift_time_ms;
use honeyamp_library::{
    Album, AlbumId, AlbumKey, ArtistId, Library, LyricsStore, Rgb, Track, TrackId, TrackKey, TrackLyrics,
};
use honeyamp_search::{
    Cancel, Item, Kind, LyricHit, LyricIndex, LyricSource, NameHit, NameIndex, NameResults, Query, QueryChannel,
    SearchEngine, SearchOptions,
};

use crate::browse::ArrangedView;
use crate::catalog::Catalog;
use crate::command::{FilterOrder, LyricsSync};
use crate::net::lyrics::LyricsCache;
use crate::queue::EntryId;

use super::lyrics::CurrentLyrics;
use super::picks::Picks;

use super::filter::{FieldMatch, Matched, ViewFilter, album_fields};
use super::{Publish, Target, Update};

/// The results of one query.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SearchResponse {
    /// The query as given to [`Player::search`](super::Player::search).
    pub query: String,
    /// The generation of the index searched.
    pub generation: u64,
    /// The sections with hits, in the order albums, artists, tracks, lyrics, except that
    /// the section of an artist or track whose own name equals the query, or of a result
    /// picked often for queries like this one, comes first (see
    /// [`NameResults::ranked_sections`]); lyrics are always last. For an empty query the
    /// one section of recent listening, when there is any.
    pub sections: Vec<SearchSection>,
}

/// One section of a [`SearchResponse`].
#[derive(Clone, Debug, PartialEq)]
pub struct SearchSection {
    /// What the section holds.
    pub kind: SectionKind,
    /// How many items matched, including those not returned.
    pub total: usize,
    /// The best hits, best first.
    pub hits: Vec<SearchHit>,
}

/// What a [`SearchSection`] holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SectionKind {
    /// Albums.
    Albums,
    /// Artists.
    Artists,
    /// Tracks.
    Tracks,
    /// Lyric lines.
    Lyrics,
    /// What was listened to lately, for an empty query: the playing track first, then the
    /// albums last played, the most recent first.
    Recent,
}

/// One result.
#[derive(Clone, Debug, PartialEq)]
pub struct SearchHit {
    /// What the result stands for. Enter plays it ([`Request::Play`](super::Request::Play)):
    /// an album plays, a track or a lyric line plays its album from the track, from the
    /// start of the track. `play-from-line` plays a lyric line's track from the line
    /// ([`Request::PlayFromLine`](super::Request::PlayFromLine)). Shift+Enter queues it
    /// ([`Request::Enqueue`](super::Request::Enqueue)).
    pub target: Target,
    /// The main text: the album or track title, the artist's name, the lyric line.
    pub title: String,
    /// The byte ranges of `title` that matched.
    pub title_ranges: Vec<Range<usize>>,
    /// The secondary text: the artist of an album; the artist and album of a track; the
    /// title and artist of a lyric line's track.
    pub subtitle: String,
    /// The album, for its cover: the album itself or the track's album.
    pub album: Option<AlbumKey>,
    /// The album's year.
    pub year: Option<u16>,
    /// The dominant colour of the album's cover.
    pub cover_colour: Option<Rgb>,
    /// When the hit matched only after correcting a typo: the query as corrected.
    pub correction: Option<String>,
    /// The fields the query matched besides the title, to show why it is a result: the
    /// year, genres or artist of an album, the artist of a track (a guest). A hit matched
    /// by fields alone has no `title_ranges` and comes after the hits matched by name.
    pub fields: Vec<FieldMatch>,
}

/// The most results per section, and the most albums of the recent listening.
pub(crate) const LIMIT: usize = 20;

/// Keep timing flags and track IDs from the same snapshot as the hits.
#[derive(Clone)]
struct IndexedCatalog {
    catalog: Arc<Catalog>,
    lyrics: Arc<LyricIndex>,
    inputs: Option<Arc<LyricInputs>>,
}

/// Sources for the library worker. Search never reads the files or starts a lookup.
struct LyricInputs {
    store: LyricsStore,
    cache: LyricsCache,
    sync: LyricsSync,
    /// Two tracks in the visible albums can share a recording key.
    duplicates: HashMap<TrackKey, Vec<TrackId>>,
}

/// The local-only and instrumental preferences for each recording to refresh.
pub(super) type LyricChanges = HashMap<TrackKey, (bool, bool)>;

/// The engine with the catalogs its snapshots were built from, and what the player thread
/// shares with the search thread.
pub(crate) struct SearchShared {
    engine: SearchEngine,
    /// The catalogs of the last snapshots, by generation, newest last.
    catalogs: Mutex<Vec<(u64, IndexedCatalog)>>,
    /// The view the filter applies to.
    view: Mutex<Option<Arc<ArrangedView>>>,
    /// The answer to an empty query.
    recent: Mutex<Arc<Vec<SearchHit>>>,
    /// The listener's picks, which lift results within their tier.
    picks: Mutex<Arc<Picks>>,
    /// The order of the units the filter keeps.
    filter_order: Mutex<FilterOrder>,
    synced_lyrics_only: AtomicBool,
}

impl SearchShared {
    pub(crate) fn new(threads: Option<usize>) -> Result<SearchShared, honeyamp_search::Error> {
        Ok(SearchShared {
            engine: SearchEngine::new(threads.unwrap_or(0))?,
            catalogs: Mutex::default(),
            view: Mutex::default(),
            recent: Mutex::default(),
            picks: Mutex::default(),
            filter_order: Mutex::default(),
            synced_lyrics_only: AtomicBool::default(),
        })
    }

    fn filter_order(&self) -> FilterOrder {
        *self.filter_order.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Use the same lyric policy and picks for the popup and the view filter.
    fn personalize(&self, query: Query, text: &str) -> Query {
        let query = query.with_synced_lyrics_only(self.synced_lyrics_only.load(Ordering::Relaxed));
        let picks = self.picks.lock().unwrap_or_else(PoisonError::into_inner).clone();
        let newest =
            self.catalogs.lock().unwrap_or_else(PoisonError::into_inner).last().map(|(_, c)| c.catalog.clone());
        match newest {
            Some(catalog) => query.with_boosts(picks.boosts(text, &catalog, SystemTime::now())),
            None => query,
        }
    }

    fn view(&self) -> Option<Arc<ArrangedView>> {
        self.view.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    fn recent(&self) -> Arc<Vec<SearchHit>> {
        self.recent.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    fn catalog(&self, generation: u64) -> Option<IndexedCatalog> {
        let catalogs = self.catalogs.lock().unwrap_or_else(PoisonError::into_inner);
        catalogs.iter().find(|(g, _)| *g == generation).map(|(_, catalog)| catalog.clone())
    }

    fn install(&self, names: impl Into<Arc<NameIndex>>, index: IndexedCatalog) -> u64 {
        // Register the catalog first so the new generation always finds its IDs.
        let mut catalogs = self.catalogs.lock().unwrap_or_else(PoisonError::into_inner);
        let lyrics = index.lyrics.clone();
        catalogs.push((self.engine.generation() + 1, index));
        let excess = catalogs.len().saturating_sub(2);
        catalogs.drain(..excess);
        self.engine.set_snapshot(names, lyrics)
    }
}

/// What the search index is built from.
pub(crate) struct IndexJob {
    pub(crate) catalog: Arc<Catalog>,
    /// The lyrics, when they are for the catalog's library.
    pub(crate) lyrics: Option<LyricsStore>,
    pub(crate) cache: LyricsCache,
    pub(crate) preferences: LyricChanges,
    pub(crate) sync: LyricsSync,
    /// Plays per track key, in text form.
    pub(crate) track_plays: HashMap<String, u64>,
    /// Plays per album key, in text form.
    pub(crate) album_plays: HashMap<String, u64>,
}

/// Builds the index of a job and puts it to use. Returns its generation.
pub(crate) fn index(shared: &SearchShared, job: IndexJob) -> Result<u64, honeyamp_search::Error> {
    let catalog = &job.catalog;
    let library = catalog.library();
    let track_scale = Scale::new(job.track_plays.values().copied());
    let album_scale = Scale::new(job.album_plays.values().copied());
    let album_plays = |album: AlbumId| {
        library.album(album).and_then(|album| job.album_plays.get(&album.key.to_string())).copied().unwrap_or(0)
    };
    let track_plays = |track: TrackId| {
        library.track(track).and_then(|t| job.track_plays.get(&t.key.to_string())).copied().unwrap_or(0)
    };

    let genre_lists: Vec<Vec<&str>> = catalog
        .albums()
        .iter()
        .map(|&id| {
            library
                .album(id)
                .map(|album| album.genres.iter().filter_map(|&g| library.genre(g)).collect())
                .unwrap_or_default()
        })
        .collect();
    let mut items: Vec<Item<'_>> =
        Vec::with_capacity(library.tracks.len() + catalog.albums().len() + library.artists.len());
    for (&id, genres) in catalog.albums().iter().zip(&genre_lists) {
        let Some(album) = library.album(id).filter(|album| !album.title.is_empty()) else { continue };
        items.push(Item {
            artist: Some(&album.artist),
            year: album.year,
            genres,
            popularity: album_scale.of(album_plays(id)),
            ..Item::new(Kind::Album, u64::from(id.0), &album.title)
        });
    }
    let mut artist_plays: HashMap<ArtistId, u64> = HashMap::new();
    for &id in catalog.albums() {
        for &artist in library.album(id).map(|album| album.artists.as_slice()).unwrap_or_default() {
            *artist_plays.entry(artist).or_default() += album_plays(id);
        }
    }
    let artist_scale = Scale::new(artist_plays.values().copied());
    for (position, artist) in library.artists.iter().enumerate() {
        let id = ArtistId(u32::try_from(position).unwrap_or(u32::MAX));
        items.push(Item {
            artist: artist.sort_name.as_deref().or(artist.other_names.first().map(String::as_str)),
            popularity: artist_scale.of(artist_plays.get(&id).copied().unwrap_or(0)),
            ..Item::new(Kind::Artist, u64::from(id.0), &artist.name)
        });
    }
    // The artists of a track that its display string leaves out, written after it.
    let track_credits: Vec<Option<String>> = catalog
        .albums()
        .iter()
        .filter_map(|&id| library.album(id))
        .flat_map(|album| album.track_ids())
        .map(|track_id| library.track(track_id).and_then(|track| credits(track, library)))
        .collect();
    let mut credits_of = track_credits.iter();
    for (&album_id, genres) in catalog.albums().iter().zip(&genre_lists) {
        let Some(album) = library.album(album_id) else { continue };
        for track_id in album.track_ids() {
            let credited = credits_of.next().and_then(Option::as_deref);
            let Some(track) = library.track(track_id) else { continue };
            items.push(Item {
                artist: Some(credited.unwrap_or(&track.artist)),
                album: (!album.title.is_empty()).then_some(album.title.as_str()),
                year: album.year,
                genres,
                popularity: track_scale.of(track_plays(track_id)),
                artist_differs: artist_differs(track, album),
                ..Item::new(Kind::Track, u64::from(track_id.0), &track.title)
            });
        }
    }
    let names = shared.engine.build_names(&items)?;
    drop(items);
    drop(track_credits);
    drop(genre_lists);

    let mut inputs =
        job.lyrics.map(|store| LyricInputs { store, cache: job.cache, sync: job.sync, duplicates: HashMap::new() });
    let mut sources = Vec::new();
    let mut duplicates = HashMap::<_, Vec<_>>::new();
    if let Some(inputs) = &inputs {
        for &album in catalog.albums() {
            for id in library.album(album).map(|album| album.track_ids()).into_iter().flatten() {
                let Some(track) = library.track(id) else { continue };
                if catalog.track(track.key) != Some(id) {
                    duplicates.entry(track.key).or_default().push(id);
                }
                let preference = job.preferences.get(&track.key).copied().unwrap_or_default();
                let mut source = inputs.source(library, id, track.key, preference);
                source.popularity = track_scale.of(track_plays(id));
                sources.push(source);
            }
        }
    }
    let lyrics = Arc::new(shared.engine.build_lyrics(&sources)?);
    drop(sources);
    if let Some(inputs) = &mut inputs {
        inputs.duplicates = duplicates;
    }
    Ok(shared.install(names, IndexedCatalog { catalog: job.catalog, lyrics, inputs: inputs.map(Arc::new) }))
}

/// The library worker also serializes rescans. Resolve keys in the installed catalog
/// so a late reply can never redirect a line to the track now at its former position.
pub(super) fn update_lyrics(
    shared: &SearchShared,
    changes: LyricChanges,
) -> Result<Option<u64>, honeyamp_search::Error> {
    let Some(mut index) = shared.catalog(shared.engine.generation()) else { return Ok(None) };
    let Some(inputs) = &index.inputs else { return Ok(None) };
    let mut sources = Vec::with_capacity(changes.len());
    for (key, preference) in changes {
        let duplicates = inputs.duplicates.get(&key).into_iter().flatten().copied();
        for id in index.catalog.track(key).into_iter().chain(duplicates) {
            sources.push(inputs.source(index.catalog.library(), id, key, preference));
        }
    }
    if sources.is_empty() {
        return Ok(None);
    }
    index.lyrics = Arc::new(shared.engine.update_lyrics(&sources)?);
    Ok(Some(shared.install(shared.engine.names(), index)))
}

/// The artist of a track as it is searched, when its display string (`ARTIST`) leaves out
/// some of its individual artists (`ARTISTS`): the display string with those names after
/// it, so that a featured artist finds the track. `None` when the display string names
/// them all.
fn credits(track: &Track, library: &Library) -> Option<String> {
    let mut shown = None;
    let mut credited = None;
    for artist in track.artists.iter().filter_map(|&id| library.artist(id)) {
        if artist.name == track.artist {
            continue;
        }
        let shown = shown.get_or_insert_with(|| honeyamp_search::fold(&track.artist));
        let name = honeyamp_search::fold(&artist.name);
        if !name.is_empty() && !shown.contains(&name) {
            let credited = credited.get_or_insert_with(|| track.artist.clone());
            if !credited.is_empty() {
                credited.push_str(" / ");
            }
            credited.push_str(&artist.name);
        }
    }
    credited
}

/// Whether a track's artist is not its album's: a guest on the track, or a track of a
/// compilation. Such a track is found by its artist alone.
fn artist_differs(track: &Track, album: &Album) -> bool {
    if track.artists.iter().any(|artist| !album.artists.contains(artist)) {
        return true;
    }
    track.artist != album.artist
        && !track.artist.is_empty()
        && honeyamp_search::fold(&track.artist) != honeyamp_search::fold(&album.artist)
}

/// Popularity from play counts: `ln(1 + plays) / ln(1 + most plays)`.
struct Scale(f64);

impl Scale {
    fn new(counts: impl Iterator<Item = u64>) -> Scale {
        Scale((counts.max().unwrap_or(0) as f64).ln_1p())
    }

    fn of(&self, plays: u64) -> f32 {
        if self.0 <= 0.0 { 0.0 } else { ((plays as f64).ln_1p() / self.0) as f32 }
    }
}

/// A track's lyrics as the search index reads them: times with the file's own offset.
struct TrackSource<'a> {
    track: TrackId,
    local: Option<TrackLyrics<'a>>,
    cached: Vec<(u32, String)>,
    synced: bool,
    popularity: f32,
}

impl LyricInputs {
    fn source(
        &self,
        library: &Library,
        track: TrackId,
        key: TrackKey,
        (local_only, forced): (bool, bool),
    ) -> TrackSource<'_> {
        let mut source = TrackSource { track, local: None, cached: Vec::new(), synced: false, popularity: 0.0 };
        if forced {
            return source;
        }
        let Ok(local) = self.store.get(library, track) else { return source };
        let local_synced = local.as_ref().map(TrackLyrics::is_synced);
        // Use the display's version and repaired times. The user offset is applied
        // when starting playback. Synced-only filtering happens before ranking.
        let prefer_local = local_only || (self.sync == LyricsSync::Lines && local_synced == Some(true));
        if !prefer_local
            && let Some(cached) = self.cache.read(&key)
            && let Some(lyrics) =
                CurrentLyrics::online(EntryId(0), key, &cached.found, 0, local_synced, self.sync, false)
        {
            source.synced = lyrics.is_synced();
            source.cached = lyrics
                .lines
                .into_iter()
                .map(|line| (u32::try_from(line.time.as_millis()).unwrap_or(u32::MAX), line.text))
                .collect();
        } else {
            source.synced = local_synced.unwrap_or(false);
            source.local = local;
        }
        source
    }
}

impl LyricSource for TrackSource<'_> {
    fn is_synced(&self) -> bool {
        self.synced
    }

    fn track(&self) -> u64 {
        u64::from(self.track.0)
    }

    fn lines(&self) -> impl Iterator<Item = (u32, &str)> {
        let local = self.local.into_iter().flat_map(|lyrics| {
            let offset = lyrics.offset_ms().unwrap_or(0);
            lyrics.lines().map(move |line| (shift_time_ms(line.time_ms, offset), line.text))
        });
        local.chain(self.cached.iter().map(|(time, text)| (*time, text.as_str())))
    }

    fn popularity(&self) -> f32 {
        self.popularity
    }
}

/// Work for the search thread.
enum Job {
    /// A query of the search popup.
    Search(String, Cancel),
    /// A filter of the view.
    Filter(String, Cancel),
    /// End the thread.
    Shutdown,
}

#[derive(Default)]
struct SearchField {
    channel: QueryChannel,
    text: Mutex<String>,
}

/// What the player's handle and the player thread use to reach the search thread.
#[derive(Clone)]
pub(crate) struct SearchHandle {
    jobs: Sender<Job>,
    shared: Arc<SearchShared>,
    searches: Arc<SearchField>,
    filters: Arc<SearchField>,
}

/// A read-only query on the existing index, independent of the popup and view filter.
#[derive(Clone)]
pub struct AlbumSearch(Arc<SearchShared>);

/// Inputs from one edit of the album picker.
pub struct AlbumQuery<'a> {
    /// Search terms, including any release date or field filters.
    pub text: &'a str,
    /// Maximum total playing time, inclusive.
    pub limit_ms: Option<u64>,
    /// Leave the album already playing out of the results.
    pub current: Option<AlbumKey>,
    /// Albums the listener has temporarily hidden from these suggestions.
    pub hidden: &'a HashSet<AlbumKey>,
    /// Most recent counted play by album key.
    pub history: &'a HashMap<String, SystemTime>,
    /// Use the same day for ordering and the last-played labels.
    pub now: SystemTime,
}

/// A complete release that fits the requested filters.
pub struct AlbumSuggestion {
    /// Album in the requested catalog.
    pub id: AlbumId,
    /// Most recent counted play of any track.
    pub last: Option<SystemTime>,
    /// A matching track, guest artist or genre to show beside the artist and year.
    pub detail: Option<String>,
}

struct DigMatch {
    tier: honeyamp_search::Tier,
    found: honeyamp_search::MatchedIn,
    track: Option<honeyamp_library::TrackKey>,
}

impl DigMatch {
    // Resolve display strings only for the three winners, using the current catalog.
    fn detail(&self, query: &Query, catalog: &Catalog, id: AlbumId) -> Option<String> {
        let library = catalog.library();
        if let Some(key) = self.track {
            let track = library.track(catalog.track(key)?)?;
            if self.found.name {
                return Some(format!("♪ {}", track.title));
            }
            if self.found.artist {
                return Some(track.artist.clone());
            }
        }
        let album = library.album(id)?;
        if self.found.genre || !query.filters().is_empty() {
            let mut genres = album.genres.iter().filter_map(|&id| library.genre(id));
            if let Some(genre) =
                genres.find(|g| (self.found.genre && query.matches_genre(g)) || query.matches_genre_filter(g))
            {
                return Some(genre.to_owned());
            }
        }
        None
    }
}

// Hash the stable key, not its position in the search results. Changing the
// filter or rescanning must not shuffle the remaining suggestions again.
fn daily_order(day: u64, key: AlbumKey) -> u64 {
    let mut hasher = DefaultHasher::new();
    (day, key).hash(&mut hasher);
    hasher.finish()
}

impl AlbumSearch {
    /// Up to three complete albums within the time budget. Any counted track
    /// updates that album's last play. Break ties by fit and then stable key.
    pub fn suggest(
        &self,
        catalog: &Catalog,
        text: &str,
        limit_ms: u64,
        current: Option<AlbumKey>,
        history: &HashMap<String, SystemTime>,
    ) -> Option<Vec<AlbumSuggestion>> {
        let query = AlbumQuery {
            text,
            limit_ms: Some(limit_ms),
            current,
            hidden: &HashSet::new(),
            history,
            now: SystemTime::now(),
        };
        self.suggest_with_cancel(catalog, query, &Cancel::new())
    }

    /// Like [Self::suggest], but discard partial results when the caller cancels
    /// an edit. Without a time limit, shuffle tied suggestions once per UTC day.
    pub fn suggest_with_cancel(
        &self,
        catalog: &Catalog,
        query: AlbumQuery<'_>,
        cancel: &Cancel,
    ) -> Option<Vec<AlbumSuggestion>> {
        if cancel.is_cancelled() {
            return None;
        }
        let AlbumQuery { text, limit_ms, current, hidden, history, now } = query;
        let day = now.duration_since(SystemTime::UNIX_EPOCH).unwrap_or_default().as_secs() / 86_400;
        let query = Query::parse_releases(text);
        let matches = if text.is_empty() { None } else { Some(self.matching(&query, cancel)?) };
        let library = catalog.library();
        let mut best = Vec::with_capacity(4);
        for &id in catalog.albums() {
            if cancel.is_cancelled() {
                return None;
            }
            let Some(album) = library.album(id) else { continue };
            if album.kind != honeyamp_library::AlbumKind::Album
                || album.duration_ms == 0
                || limit_ms.is_some_and(|limit| album.duration_ms > limit)
                || current == Some(album.key)
                || hidden.contains(&album.key)
                || matches.as_ref().is_some_and(|keys| !keys.contains_key(&album.key))
                || library.album_tracks(id).iter().any(|t| t.duration_ms == 0)
            {
                continue;
            }
            let last = if history.is_empty() { None } else { history.get(&album.key.to_string()).copied() };
            let tier = matches.as_ref().and_then(|hits| hits.get(&album.key)).map(|hit| hit.tier);
            let order = if limit_ms.is_some() { u64::MAX - album.duration_ms } else { daily_order(day, album.key) };
            let rank = (tier, last, order, album.key);
            let at = best.partition_point(|(other, _)| *other < rank);
            if at < 3 {
                best.insert(at, (rank, id));
                best.truncate(3);
            }
        }
        Some(
            best.into_iter()
                .map(|((_, last, _, key), id)| {
                    let detail = matches
                        .as_ref()
                        .and_then(|hits| hits.get(&key))
                        .and_then(|hit| hit.detail(&query, catalog, id));
                    AlbumSuggestion { id, last, detail }
                })
                .collect(),
        )
    }

    /// Return stable release keys so a concurrent rescan cannot redirect a match.
    /// A pending filter must not silently broaden the selection.
    fn matching(&self, query: &Query, cancel: &Cancel) -> Option<HashMap<AlbumKey, DigMatch>> {
        if query.is_empty() || !query.pending_filters().is_empty() {
            return Some(HashMap::new());
        }
        let names = self.0.engine.match_names(query, cancel).ok()?;
        let index = self.0.catalog(names.generation)?;
        let library = index.catalog.library();
        let mut hits = HashMap::new();
        for (at, id) in names.albums.into_iter().enumerate() {
            if cancel.is_cancelled() {
                return None;
            }
            let album = library.album(AlbumId(id as u32))?;
            let found = names.albums_in[at];
            hits.insert(album.key, DigMatch { tier: names.albums_relevance[at].tier, found, track: None });
        }
        for (at, id) in names.tracks.into_iter().enumerate() {
            if cancel.is_cancelled() {
                return None;
            }
            let track = library.track(TrackId(id as u32))?;
            let key = library.album(track.album)?.key;
            let tier = names.tracks_relevance[at].tier;
            if hits.get(&key).is_some_and(|hit| hit.tier <= tier) {
                continue;
            }
            let found = names.tracks_in[at];
            hits.insert(key, DigMatch { tier, found, track: Some(track.key) });
        }
        Some(hits)
    }
}

impl SearchHandle {
    pub(crate) fn albums(&self) -> AlbumSearch {
        AlbumSearch(self.shared.clone())
    }

    fn send(&self, job: Job) {
        // The thread ends only when the client is dropped.
        let _ = self.jobs.send(job);
    }

    pub(crate) fn query(&self, text: &str) {
        self.submit(&self.searches, Some(text), Job::Search);
    }

    pub(crate) fn filter(&self, text: &str) {
        self.submit(&self.filters, Some(text), Job::Filter);
    }

    /// Filters the view again with the text in use, when there is one: after the view or
    /// the index changed.
    pub(crate) fn refilter(&self) {
        self.submit(&self.filters, None, Job::Filter);
    }

    pub(crate) fn set_synced_lyrics_only(&self, enabled: bool) {
        if self.shared.synced_lyrics_only.swap(enabled, Ordering::Relaxed) != enabled {
            self.refresh();
        }
    }

    pub(crate) fn refresh(&self) {
        self.submit(&self.searches, None, Job::Search);
        self.refilter();
    }

    fn submit(&self, field: &SearchField, edit: Option<&str>, job: fn(String, Cancel) -> Job) {
        // Keep edits and refreshes in the same order through cancellation and posting.
        // The channel is unbounded, so this never waits for the search to finish.
        let mut current = field.text.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(text) = edit {
            text.clone_into(&mut current);
        } else if current.trim().is_empty() {
            return;
        }
        self.send(job(current.clone(), field.channel.next_query()));
    }

    /// Makes `view` the one the filter applies to, and filters it.
    pub(crate) fn set_view(&self, view: Arc<ArrangedView>) {
        *self.shared.view.lock().unwrap_or_else(PoisonError::into_inner) = Some(view);
        self.refilter();
    }

    /// Sets the answer to an empty query.
    pub(crate) fn set_recent(&self, hits: Vec<SearchHit>) {
        *self.shared.recent.lock().unwrap_or_else(PoisonError::into_inner) = Arc::new(hits);
    }

    /// Sets the listener's picks, for the queries from now on.
    pub(crate) fn set_picks(&self, picks: Arc<Picks>) {
        *self.shared.picks.lock().unwrap_or_else(PoisonError::into_inner) = picks;
    }

    /// Sets the order of the units the filter keeps, and filters again when it changed.
    pub(crate) fn set_filter_order(&self, order: FilterOrder) {
        let changed = {
            let mut current = self.shared.filter_order.lock().unwrap_or_else(PoisonError::into_inner);
            std::mem::replace(&mut *current, order) != order
        };
        if changed {
            self.refilter();
        }
    }
}

/// The search thread, with its handle.
pub(crate) struct SearchClient {
    handle: SearchHandle,
    thread: Option<JoinHandle<()>>,
}

impl SearchClient {
    pub(crate) fn start(shared: Arc<SearchShared>, publish: Publish) -> std::io::Result<SearchClient> {
        let (jobs, receiver) = mpsc::channel();
        let thread = thread::Builder::new().name("ha-search".into()).spawn({
            let shared = shared.clone();
            move || answer(&shared, &receiver, &publish)
        })?;
        let handle = SearchHandle { jobs, shared, searches: Arc::default(), filters: Arc::default() };
        Ok(SearchClient { handle, thread: Some(thread) })
    }

    pub(crate) fn handle(&self) -> &SearchHandle {
        &self.handle
    }
}

impl Drop for SearchClient {
    fn drop(&mut self) {
        self.handle.searches.channel.next_query();
        self.handle.filters.channel.next_query();
        self.handle.send(Job::Shutdown);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn answer(shared: &SearchShared, jobs: &Receiver<Job>, publish: &Publish) {
    while let Ok(first) = jobs.recv() {
        // Only the newest query of each field is worth answering.
        let (mut search, mut filter) = (None, None);
        for job in std::iter::once(first).chain(jobs.try_iter()) {
            match job {
                Job::Search(text, cancel) => search = Some((text, cancel)),
                Job::Filter(text, cancel) => filter = Some((text, cancel)),
                Job::Shutdown => return,
            }
        }
        if let Some((text, cancel)) = search
            && let Some(response) = respond(shared, &text, &cancel)
        {
            publish(Update::Search(Arc::new(response)));
        }
        if let Some((text, cancel)) = filter {
            run_filter(shared, &text, &cancel, &mut |filter| publish(Update::Filter(Arc::new(filter))));
        }
    }
}

/// Filters the shared view: hands over the matches by name, then, when there are lyrics
/// to search, the complete filter. Stops quietly when cancelled.
fn run_filter(shared: &SearchShared, text: &str, cancel: &Cancel, deliver: &mut dyn FnMut(ViewFilter)) {
    let Some(view) = shared.view() else { return };
    let query = Query::parse(text);
    let order = shared.filter_order();
    if query.is_empty() {
        deliver(ViewFilter {
            text: text.to_string(),
            view_generation: view.generation,
            complete: true,
            order,
            ..ViewFilter::default()
        });
        return;
    }
    let query = shared.personalize(query, text);
    let Ok(names) = shared.engine.match_names(&query, cancel) else { return };
    // Before the first index there is nothing to match against but the view's names.
    let index = shared.catalog(names.generation).unwrap_or_else(|| IndexedCatalog {
        catalog: view.catalog.clone(),
        lyrics: Arc::default(),
        inputs: None,
    });
    let mut matched = Matched::new(&view, text, &query, &index.catalog, &names, order);
    let generation = names.generation;
    drop(names);
    if cancel.is_cancelled() {
        return;
    }
    let lyrics_to_search = query.can_match_lyrics() && !shared.engine.lyrics().is_empty();
    if !lyrics_to_search {
        deliver(matched.filter(true));
        return;
    }
    let first = matched.filter(false);
    deliver(first.clone());
    let Ok(lyrics) = shared.engine.match_lyric_tracks(&query, cancel) else { return };
    // A different index cannot contribute its track ids. Without any new
    // matches, share the already ranked units and only mark the result final.
    if lyrics.generation != generation || lyrics.tracks.is_empty() {
        deliver(ViewFilter { complete: true, ..first });
        return;
    }
    drop(first);
    matched.add_lyrics(&index.catalog, &lyrics, &index.lyrics);
    deliver(matched.filter(true));
}

/// Runs one query; `None` when it was cancelled.
fn respond(shared: &SearchShared, text: &str, cancel: &Cancel) -> Option<SearchResponse> {
    let query = Query::parse(text);
    let mut response = SearchResponse { query: text.to_string(), ..SearchResponse::default() };
    if text.trim().is_empty() {
        let recent = shared.recent();
        if !recent.is_empty() {
            let hits = recent.as_ref().clone();
            response.sections.push(SearchSection { kind: SectionKind::Recent, total: hits.len(), hits });
        }
        return Some(response);
    }
    if query.is_empty() {
        return Some(response);
    }
    let query = shared.personalize(query, text);
    let options = SearchOptions { limit: LIMIT, ..SearchOptions::default() };
    let results = shared.engine.search(&query, &options, cancel).ok()?;
    response.generation = results.names.generation;
    // Without the catalog the ids mean nothing; that is only the case before the first
    // index, when there are no results either.
    let Some(catalog) = shared.catalog(response.generation) else { return Some(response) };
    let library = catalog.catalog.library();
    response.sections = name_sections(&results.names, library, &query);
    let lyric_hits: Vec<SearchHit> = results.lyrics.hits.iter().filter_map(|hit| lyric_hit(hit, &catalog)).collect();
    if !lyric_hits.is_empty() {
        response.sections.push(SearchSection {
            kind: SectionKind::Lyrics,
            total: results.lyrics.total,
            hits: lyric_hits,
        });
    }
    Some(response)
}

fn name_sections(results: &NameResults, library: &Library, query: &Query) -> Vec<SearchSection> {
    // The popup selects the first row, so the section that comes first decides what Enter
    // plays.
    results
        .ranked_sections()
        .into_iter()
        .filter_map(|(kind, section)| {
            let hits: Vec<SearchHit> = section.hits.iter().filter_map(|hit| name_hit(hit, library, query)).collect();
            let kind = match kind {
                Kind::Album => SectionKind::Albums,
                Kind::Artist => SectionKind::Artists,
                Kind::Track => SectionKind::Tracks,
            };
            (!hits.is_empty()).then_some(SearchSection { kind, total: section.total, hits })
        })
        .collect()
}

fn name_hit(hit: &NameHit, library: &Library, query: &Query) -> Option<SearchHit> {
    let id = u32::try_from(hit.id).ok()?;
    let correction = hit.correction.clone();
    let title_ranges = hit.name_ranges.clone();
    match hit.kind {
        Kind::Album => {
            let album = library.album(AlbumId(id))?;
            let fields = album_fields(album, library, query, hit.matched_in);
            Some(SearchHit { title_ranges, correction, fields, ..album_hit(album) })
        }
        Kind::Artist => {
            let artist = library.artist(ArtistId(id))?;
            let artwork = artist
                .albums
                .iter()
                .chain(&artist.appears_on)
                .filter_map(|&album| library.album(album))
                .find(|album| album.cover.is_some());
            Some(SearchHit {
                target: Target::Artist(artist.key),
                title: artist.name.clone(),
                title_ranges,
                subtitle: String::new(),
                album: artwork.map(|album| album.key),
                year: None,
                cover_colour: artwork.and_then(|album| album.cover.as_ref()?.colour),
                correction,
                fields: Vec::new(),
            })
        }
        Kind::Track => {
            let track = library.track(TrackId(id))?;
            let album = library.album(track.album)?;
            // A track's own artist is worth saying when it is all that matched.
            let fields = match hit.matched_in.artist && !hit.matched_in.name {
                true => vec![FieldMatch::Artist(credits(track, library).unwrap_or_else(|| track.artist.clone()))],
                false => Vec::new(),
            };
            Some(SearchHit { title_ranges, correction, fields, ..track_hit(track, album) })
        }
    }
}

/// An album as a result, without highlights.
pub(crate) fn album_hit(album: &Album) -> SearchHit {
    SearchHit {
        target: Target::Album(album.key),
        title: album.title.clone(),
        title_ranges: Vec::new(),
        subtitle: album.artist.clone(),
        album: Some(album.key),
        year: album.year,
        cover_colour: album.cover.as_ref().and_then(|cover| cover.colour),
        correction: None,
        fields: Vec::new(),
    }
}

/// A track of `album` as a result, without highlights.
pub(crate) fn track_hit(track: &Track, album: &Album) -> SearchHit {
    SearchHit {
        target: Target::Track(track.key),
        title: track.title.clone(),
        title_ranges: Vec::new(),
        subtitle: join(&track.artist, &album.title),
        album: Some(album.key),
        year: album.year,
        cover_colour: album.cover.as_ref().and_then(|cover| cover.colour),
        correction: None,
        fields: Vec::new(),
    }
}

fn lyric_hit(hit: &LyricHit, index: &IndexedCatalog) -> Option<SearchHit> {
    let library = index.catalog.library();
    let track = library.track(TrackId(u32::try_from(hit.track).ok()?))?;
    let album = library.album(track.album)?;
    Some(SearchHit {
        target: if index.lyrics.is_synced(hit.track) {
            Target::LyricLine { track: track.key, time: Duration::from_millis(u64::from(hit.time_ms)) }
        } else {
            Target::Track(track.key)
        },
        title: hit.text.clone(),
        title_ranges: vec![hit.range.clone()],
        subtitle: join(&track.title, &track.artist),
        album: Some(album.key),
        year: album.year,
        cover_colour: album.cover.as_ref().and_then(|cover| cover.colour),
        correction: None,
        fields: Vec::new(),
    })
}

/// Two parts of a subtitle, `a · b`, leaving out an empty one.
fn join(a: &str, b: &str) -> String {
    match (a.is_empty(), b.is_empty()) {
        (false, false) => format!("{a} · {b}"),
        (false, true) => a.to_string(),
        _ => b.to_string(),
    }
}

/// Indexes `catalog` with made-up lyrics (lines per track), as the library thread would
/// with real ones.
#[cfg(test)]
pub(super) fn index_with_lyrics(
    shared: &SearchShared,
    catalog: Arc<Catalog>,
    lyrics: &[(TrackId, Vec<(u32, String)>)],
) {
    let job = IndexJob {
        catalog: catalog.clone(),
        lyrics: None,
        cache: LyricsCache::new(std::path::Path::new("")),
        preferences: HashMap::new(),
        sync: LyricsSync::default(),
        track_plays: HashMap::new(),
        album_plays: HashMap::new(),
    };
    index(shared, job).expect("indexed");
    if lyrics.is_empty() {
        return;
    }
    let sources: Vec<honeyamp_search::TrackLyrics<'_, String>> = lyrics
        .iter()
        .map(|(track, lines)| honeyamp_search::TrackLyrics { track: u64::from(track.0), lines, popularity: 0.0 })
        .collect();
    let built = shared.engine.build_lyrics(&sources).expect("lyrics fit");
    shared.install(shared.engine.names(), IndexedCatalog { catalog, lyrics: Arc::new(built), inputs: None });
}

#[cfg(test)]
impl SearchShared {
    pub(super) fn engine_for_test(&self) -> &SearchEngine {
        &self.engine
    }

    pub(super) fn order_for_test(&self, order: FilterOrder) {
        *self.filter_order.lock().unwrap_or_else(PoisonError::into_inner) = order;
    }

    pub(super) fn picks_for_test(&self, picks: Picks) {
        *self.picks.lock().unwrap_or_else(PoisonError::into_inner) = Arc::new(picks);
    }
}

/// Filters `view` at once, returning every step delivered.
#[cfg(test)]
pub(super) fn filter_now(shared: &SearchShared, view: Arc<ArrangedView>, text: &str) -> Vec<ViewFilter> {
    *shared.view.lock().unwrap_or_else(PoisonError::into_inner) = Some(view);
    let mut steps = Vec::new();
    run_filter(shared, text, &Cancel::new(), &mut |filter| steps.push(filter));
    steps
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cached_lyrics_update_every_visible_copy_and_reuse_the_name_index() {
        use crate::net::lrclib::{Found, LineEdition, Lyricsfile};
        use crate::testlib::{AlbumSpec, library};
        let dir = tempfile::tempdir().unwrap();
        let catalog = library(&[
            AlbumSpec::new("One", "Band", 1999).tracks(&["Morning"]),
            AlbumSpec::new("Two", "Band", 2003).tracks(&["Morning"]),
        ]);
        let mut library = catalog.library().as_ref().clone();
        let key = library.tracks[0].key;
        library.tracks[1].key = key;
        let (store, _) = LyricsStore::load(&library, dir.path());
        let catalog = Arc::new(Catalog::new(Arc::new(library)));
        let shared = SearchShared::new(Some(2)).unwrap();
        let cache = LyricsCache::new(dir.path());
        let job = |sync| IndexJob {
            catalog: catalog.clone(),
            lyrics: Some(store.clone()),
            cache: cache.clone(),
            sync,
            preferences: HashMap::new(),
            track_plays: HashMap::new(),
            album_plays: HashMap::new(),
        };
        index(&shared, job(LyricsSync::Lines)).unwrap();
        let names = shared.engine.names();
        assert!(shared.engine.lyrics().is_empty());
        let mut file: Lyricsfile = serde_json::from_value(serde_json::json!({
            "version":"1.0", "metadata":{"title":"Morning", "artist":"Band"}, "plain":"Appendix",
            "lines":[{"text":"Richer", "start_ms":0, "end_ms":74000,
                "words":[{"text":"Rich", "start_ms":0}, {"text":"er", "start_ms":72000}]}]
        }))
        .unwrap();
        file.line_edition = Some(LineEdition::Lrc("[01:09] Earlier".into()));
        cache.write(&key, &Found::Lyricsfile(Box::new(file)), 1000).unwrap();
        let update = |forced| update_lyrics(&shared, HashMap::from([(key, (false, forced))])).unwrap();
        let matches = |query| shared.engine.match_lyric_tracks(&Query::parse(query), &Cancel::new()).unwrap();
        let generation = update(false).unwrap();
        assert!(Arc::ptr_eq(&names, &shared.engine.names()));
        assert_eq!(matches("earlier").generation, generation);
        assert_eq!(matches("earlier").tracks, [0, 1]);
        assert_eq!(matches("earlier album:two").first_line_ms, [69000]);
        assert!(matches("richer").tracks.is_empty());
        assert!(matches("appendix").tracks.is_empty());
        index(&shared, job(LyricsSync::Words)).unwrap();
        assert!(matches("earlier").tracks.is_empty());
        assert_eq!(matches("richer").first_line_ms, [70000, 70000]);
        update(true).unwrap();
        assert!(matches("richer").tracks.is_empty());
    }

    #[test]
    fn concurrent_refreshes_never_cancel_a_newer_filter_with_older_text() {
        let (jobs, receiver) = mpsc::channel();
        let handle = SearchHandle {
            jobs,
            shared: Arc::new(SearchShared::new(Some(1)).unwrap()),
            searches: Arc::default(),
            filters: Arc::default(),
        };
        handle.filter("0");
        let start = std::sync::Barrier::new(2);
        thread::scope(|scope| {
            scope.spawn(|| {
                start.wait();
                for _ in 0..256 {
                    handle.refilter();
                }
            });
            start.wait();
            for edit in 1..=256 {
                handle.filter(&edit.to_string());
            }
        });

        let mut previous = 0;
        let posted = receiver.try_iter().collect::<Vec<_>>();
        assert_eq!(posted.len(), 1 + 256 + 256);
        for (index, job) in posted.iter().enumerate() {
            let Job::Filter(text, cancel) = job else { panic!("expected a filter") };
            let edit = text.parse::<usize>().unwrap();
            assert!(edit >= previous, "a refresh posted {edit} after {previous}");
            assert_eq!(cancel.is_cancelled(), index + 1 < posted.len(), "only the last job stays active");
            previous = edit;
        }
        assert_eq!(previous, 256);

        handle.filter("");
        handle.refilter();
        assert!(
            matches!(receiver.try_recv(), Ok(Job::Filter(text, cancel)) if text.is_empty() && !cancel.is_cancelled())
        );
        assert!(receiver.try_recv().is_err());
    }

    #[test]
    fn album_suggestions_fit_the_budget_and_keep_recent_plays_as_fallbacks() {
        use crate::testlib::{AlbumSpec, library};
        let catalog = library(&[
            AlbumSpec::new("Long", "Band", 1999).tracks(&["A", "B", "C"]),
            AlbumSpec::new("Exact", "Band", 1999).tracks(&["D", "E"]),
            AlbumSpec::new("Short", "Band", 1999).tracks(&["F"]),
            AlbumSpec::new("Recent", "Band", 1999).tracks(&["G"]),
            AlbumSpec::new("Old", "Band", 1999).tracks(&["H"]),
        ]);
        let search = AlbumSearch(Arc::new(SearchShared::new(Some(2)).unwrap()));
        let key = |name| AlbumKey::from_names("Band", name);
        let history = HashMap::from([
            (key("Old").to_string(), SystemTime::UNIX_EPOCH),
            (key("Recent").to_string(), SystemTime::UNIX_EPOCH + Duration::from_secs(60)),
        ]);
        let titles = |limit, current| {
            search
                .suggest(&catalog, "", limit, current, &history)
                .unwrap()
                .into_iter()
                .map(|pick| catalog.library().album(pick.id).unwrap().title.as_str())
                .collect::<Vec<_>>()
        };
        assert_eq!(titles(360_000, None), ["Exact", "Short", "Old"]);
        assert_eq!(titles(359_999, None), ["Short", "Old", "Recent"]);
        assert_eq!(titles(360_000, Some(key("Short"))), ["Exact", "Old", "Recent"]);
        assert!(titles(179_999, None).is_empty());
    }

    #[test]
    fn equal_suggestions_survive_a_rescan_in_another_order() {
        use crate::testlib::{AlbumSpec, library};
        let search = AlbumSearch(Arc::new(SearchShared::new(Some(2)).unwrap()));
        let picks = |titles: [&str; 4]| {
            let catalog = library(&titles.map(|name| AlbumSpec::new(name, "Duo", 2000).tracks(&["Theme"])));
            search
                .suggest(&catalog, "", 180_000, None, &HashMap::new())
                .unwrap()
                .into_iter()
                .map(|pick| catalog.library().album(pick.id).unwrap().key)
                .collect::<Vec<_>>()
        };
        let albums = picks(["North", "South", "East", "West"]);
        assert_eq!(albums.len(), 3);
        assert_eq!(albums, picks(["West", "East", "South", "North"]));
    }

    #[test]
    fn dig_replaces_a_hidden_album_before_limiting_the_picks() {
        use crate::testlib::{AlbumSpec, library};
        let catalog = library(
            &["North", "South", "East", "West"].map(|title| AlbumSpec::new(title, "Duo", 1999).tracks(&["Theme"])),
        );
        let shared = Arc::new(SearchShared::new(Some(2)).unwrap());
        index_with_lyrics(&shared, catalog.clone(), &[]);
        let search = AlbumSearch(shared);
        let picks = |text, hidden: &HashSet<AlbumKey>| {
            let query = AlbumQuery {
                text,
                limit_ms: None,
                current: None,
                hidden,
                history: &HashMap::new(),
                now: SystemTime::UNIX_EPOCH,
            };
            search
                .suggest_with_cancel(&catalog, query, &Cancel::new())
                .unwrap()
                .into_iter()
                .map(|pick| catalog.library().album(pick.id).unwrap().key)
                .collect::<Vec<_>>()
        };
        let original = picks("90s", &HashSet::new());
        let next = picks("90s", &HashSet::from([original[1]]));
        assert_eq!(next.len(), 3);
        assert_eq!(next[..2], [original[0], original[2]]);
        assert!(!original.contains(&next[2]));
        let only = picks("album:North", &HashSet::new());
        assert_eq!(only.len(), 1);
        assert!(picks("album:North", &HashSet::from([only[0]])).is_empty());
    }

    #[test]
    fn daily_suggestions_are_stable_across_edits_and_rescans() {
        use crate::testlib::{AlbumSpec, library};
        let shared = Arc::new(SearchShared::new(Some(2)).unwrap());
        let search = AlbumSearch(shared.clone());
        let picks = |titles: [&str; 5], text: &str, day| {
            let catalog = library(&titles.map(|title| AlbumSpec::new(title, "Duo", 1999).tracks(&["Theme"])));
            index_with_lyrics(&shared, catalog.clone(), &[]);
            let now = SystemTime::UNIX_EPOCH + Duration::from_secs(day * 86_400u64);
            let history = HashMap::from([(AlbumKey::from_names("Duo", "Recent").to_string(), now)]);
            let query =
                AlbumQuery { text, limit_ms: None, current: None, hidden: &HashSet::new(), history: &history, now };
            search
                .suggest_with_cancel(&catalog, query, &Cancel::new())
                .unwrap()
                .into_iter()
                .map(|pick| catalog.library().album(pick.id).unwrap().key)
                .collect::<Vec<_>>()
        };
        let names = ["North", "South", "East", "West", "Recent"];
        let albums = picks(names, "", 7u64);
        assert_eq!(albums.len(), 3);
        assert!(!albums.contains(&AlbumKey::from_names("Duo", "Recent")));
        assert_eq!(albums, picks(["West", "Recent", "East", "South", "North"], "90s artist:Duo", 7));
        assert!((8..15).any(|day| picks(names, "", day) != albums));
    }

    #[test]
    fn dig_prefers_an_exact_genre_to_a_fragment_of_a_track_title() {
        use crate::testlib::{AlbumSpec, library};
        let catalog = library(&[
            AlbumSpec::new("Long", "Band", 2001)
                .genres(&["Post-Rock", "Rock"])
                .tracks(&["A Poor Man's Memory", "Other"]),
            AlbumSpec::new("Short", "Duo", 1999).genres(&["Emo"]).tracks(&["Home"]),
        ]);
        let shared = Arc::new(SearchShared::new(Some(2)).unwrap());
        index_with_lyrics(&shared, catalog.clone(), &[]);
        let search = AlbumSearch(shared);
        let cancelled = Cancel::new();
        cancelled.cancel();
        for filter in ["", "emo"] {
            let query = AlbumQuery {
                text: filter,
                limit_ms: Some(3_000_000),
                hidden: &HashSet::new(),
                current: None,
                history: &HashMap::new(),
                now: SystemTime::now(),
            };
            assert!(search.suggest_with_cancel(&catalog, query, &cancelled).is_none());
        }
        let picks = |text| search.suggest(&catalog, text, 3_000_000, None, &HashMap::new()).unwrap();
        let free = picks("emo");
        assert_eq!(free.len(), 2);
        assert_eq!(free[0].detail.as_deref(), Some("Emo"));
        assert_eq!(free[1].detail.as_deref(), Some("♪ A Poor Man's Memory"));
        let genre = picks("genre:emo");
        assert_eq!(genre.len(), 1);
        assert_eq!(genre[0].id, free[0].id);
        assert_eq!(genre[0].detail.as_deref(), Some("Emo"));
    }

    #[test]
    fn album_search_keeps_complete_releases_and_combines_filters() {
        use crate::testlib::{AlbumSpec, library};
        let catalog = library(&[
            AlbumSpec::new("Quiet Water", "The Tin Foxes", 1995).genres(&["Shoegaze"]).tracks(&["Harbor Lights"]),
            AlbumSpec::new("Night Drive", "Velvet North", 2007).genres(&["Shoegaze"]).tracks(&["Echo"]),
        ]);
        let shared = Arc::new(SearchShared::new(Some(2)).unwrap());
        index_with_lyrics(&shared, catalog.clone(), &[]);
        let search = AlbumSearch(shared);
        let key = catalog.library().albums.iter().find(|a| a.title == "Quiet Water").unwrap().key;
        let matching = |text| search.matching(&Query::parse(text), &Cancel::new()).unwrap();
        assert_eq!(matching("genre:shoegaze").len(), 2);
        for filter in ["genre:shoegaze year:1990s", "artist:\"tin foxes\"", "album:quiet", "harbor"] {
            assert_eq!(matching(filter).into_keys().collect::<Vec<_>>(), [key], "{filter}");
        }
        assert!(matching("genre:shoegaze year:").is_empty());
    }

    #[test]
    fn popularity_scale() {
        let scale = Scale::new([0, 3, 99].into_iter());
        assert_eq!(scale.of(0), 0.0);
        assert!((scale.of(99) - 1.0).abs() < 1e-6);
        assert!(scale.of(3) > 0.2 && scale.of(3) < 0.4);
        assert_eq!(Scale::new(std::iter::empty()).of(5), 0.0);
    }

    #[test]
    fn hits_say_which_fields_matched() {
        use crate::testlib::{AlbumSpec, library};
        let made = library(&[
            AlbumSpec::new("Quiet Water", "The Tin Foxes", 1995).genres(&["Dream Pop"]).tracks(&["Harbor Lights"]),
            AlbumSpec::new("Night Drive", "Velvet North", 1997).tracks(&["Lanterns", "Echo"]).guest(1, "Grey Rooms"),
        ]);
        // A display string that leaves the guest out: the guest is still found.
        let mut changed = made.library().as_ref().clone();
        let echo = changed.tracks.iter().position(|track| track.title == "Echo").expect("a track");
        changed.tracks[echo].artist = "Velvet North".into();
        let catalog = Arc::new(Catalog::new(Arc::new(changed)));
        let shared = SearchShared::new(Some(2)).expect("search starts");
        index_with_lyrics(&shared, catalog, &[]);
        let section = |text: &str, kind: SectionKind| {
            let response = respond(&shared, text, &Cancel::new()).expect("not cancelled");
            response.sections.into_iter().find(|section| section.kind == kind).map(|section| section.hits)
        };
        let years = section("1997", SectionKind::Albums).expect("albums");
        assert_eq!(
            (years[0].title.as_str(), years[0].fields.as_slice()),
            ("Night Drive", &[FieldMatch::Year(1997)][..])
        );
        assert!(years[0].title_ranges.is_empty());
        let dream = section("dream", SectionKind::Albums).expect("albums");
        assert_eq!(dream[0].fields, [FieldMatch::Genre("Dream Pop".into())]);
        let by_artist = section("foxes", SectionKind::Albums).expect("albums");
        assert_eq!(by_artist[0].fields, [FieldMatch::Artist("The Tin Foxes".into())]);
        let guest = section("grey rooms", SectionKind::Tracks).expect("tracks");
        assert_eq!(guest.len(), 1);
        let credited = FieldMatch::Artist("Velvet North / Grey Rooms".into());
        assert_eq!((guest[0].title.as_str(), guest[0].fields.as_slice()), ("Echo", &[credited][..]));
        // The album artist's own tracks come with the album, not one by one; a track with a
        // guest is a track of its own.
        let own = section("velvet", SectionKind::Tracks).expect("tracks");
        assert_eq!(own.iter().map(|hit| hit.title.as_str()).collect::<Vec<_>>(), ["Echo"]);
        let title = section("harbor", SectionKind::Tracks).expect("tracks");
        assert!(title[0].fields.is_empty() && !title[0].title_ranges.is_empty());
    }

    #[test]
    fn an_artist_or_track_named_by_the_query_comes_first() {
        use crate::testlib::{AlbumSpec, library};
        let catalog = library(&[
            AlbumSpec::new("In Rainbows", "Radiohead", 2007).tracks(&["Nude", "Reckoner"]),
            AlbumSpec::new("Pablo Honey", "Radiohead", 1993).tracks(&["Creep"]),
            AlbumSpec::new("Weezer", "Weezer", 1994).tracks(&["Buddy Holly"]),
            AlbumSpec::new("Pinkerton", "Weezer", 1996).tracks(&["El Scorcho"]),
        ]);
        let shared = SearchShared::new(Some(2)).expect("search starts");
        index_with_lyrics(&shared, catalog.clone(), &[]);
        let first = |text: &str| {
            let response = respond(&shared, text, &Cancel::new()).expect("not cancelled");
            let kinds: Vec<SectionKind> = response.sections.iter().map(|section| section.kind).collect();
            (kinds, response.sections[0].hits[0].clone())
        };
        let library = catalog.library();
        let radiohead = library.artists.iter().find(|artist| artist.name == "Radiohead").expect("an artist").key;
        // The artist's whole name: the artist, whom Enter plays, then the albums found by it.
        let (kinds, hit) = first("radiohead");
        assert_eq!(kinds, [SectionKind::Artists, SectionKind::Albums]);
        assert_eq!((hit.title.as_str(), &hit.target), ("Radiohead", &Target::Artist(radiohead)));
        assert_eq!(first("RádioHead").0, [SectionKind::Artists, SectionKind::Albums], "folded");
        // A track's whole title.
        let (kinds, hit) = first("creep");
        assert_eq!((kinds[0], hit.title.as_str()), (SectionKind::Tracks, "Creep"));
        // Less than the whole name: the albums stay first.
        assert_eq!(first("radioh").0, [SectionKind::Albums, SectionKind::Artists]);
        // A self-titled album: its artist first, then the album above the artist's others.
        let (kinds, hit) = first("weezer");
        assert_eq!(kinds, [SectionKind::Artists, SectionKind::Albums]);
        assert_eq!(hit.title, "Weezer");
        let response = respond(&shared, "weezer", &Cancel::new()).expect("not cancelled");
        assert_eq!(response.sections[1].hits[0].title, "Weezer");

        // An album picked once for the artist's name stays below the artist; picked twice it
        // comes first, as what the listener wants from this query.
        let rainbows = library.albums.iter().find(|album| album.title == "In Rainbows").expect("an album").key;
        let mut picks = Picks::default();
        let now = SystemTime::now();
        picks.record("Radiohead", &Target::Album(rainbows), now);
        shared.picks_for_test(picks.clone());
        let (kinds, hit) = first("radiohead");
        assert_eq!((kinds[0], hit.title.as_str()), (SectionKind::Artists, "Radiohead"));
        picks.record("radiohead", &Target::Album(rainbows), now);
        shared.picks_for_test(picks);
        let (kinds, hit) = first("radiohead");
        assert_eq!(kinds, [SectionKind::Albums, SectionKind::Artists]);
        assert_eq!(hit.target, Target::Album(rainbows));
    }

    #[test]
    fn subtitles() {
        assert_eq!(join("A", "B"), "A · B");
        assert_eq!(join("", "B"), "B");
        assert_eq!(join("A", ""), "A");
    }
}
