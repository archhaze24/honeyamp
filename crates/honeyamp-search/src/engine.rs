//! The search engine: thread pools and the current snapshot of the indexes.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, RwLock};

use crate::error::{Cancelled, Error};
use crate::lyrics::{LyricIndex, LyricMatches, LyricResults, LyricSource};
use crate::names::{Item, NameIndex, NameMatches, NameResults};
use crate::query::Query;

/// The stack of a worker thread. A worker that waits for a part of a scan runs other
/// parts meanwhile, on top of its own stack; over a large library, and with the bigger
/// frames of an unoptimized build, that nests deeper than the default 2 MiB allow. The
/// memory is only reserved, and used as the nesting needs it.
const STACK_SIZE: usize = 8 * 1024 * 1024;

/// A handle that cancels a running search.
///
/// Clones share one flag. Give a clone to the search and call [`Cancel::cancel`] from
/// anywhere, typically when the next keystroke arrives; the search then returns
/// [`Cancelled`] at its next checkpoint, a few hundred microseconds away at most.
#[derive(Clone, Debug, Default)]
pub struct Cancel(Arc<AtomicBool>);

impl Cancel {
    /// A handle that is not cancelled.
    pub fn new() -> Cancel {
        Cancel::default()
    }

    /// Asks every search holding a clone of this handle to stop.
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    /// Whether [`Cancel::cancel`] was called.
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

/// The queries of one search field, one after another: each new query cancels the one
/// before it.
///
/// Keep one per field that searches as it is typed into. Fields do not cancel each
/// other's queries.
///
/// ```
/// use honeyamp_search::QueryChannel;
///
/// let field = QueryChannel::new();
/// let older = field.next_query();
/// let newer = field.next_query();
/// assert!(older.is_cancelled() && !newer.is_cancelled());
/// ```
#[derive(Debug, Default)]
pub struct QueryChannel {
    latest: Mutex<Cancel>,
}

impl QueryChannel {
    /// A channel with no query yet.
    pub fn new() -> QueryChannel {
        QueryChannel::default()
    }

    /// Cancels the handle this method returned last time and returns a fresh one: call it
    /// once per keystroke and pass the result to that keystroke's searches, and an older
    /// query of this field never outlives a newer one.
    pub fn next_query(&self) -> Cancel {
        let fresh = Cancel::new();
        let mut latest = self.latest.lock().unwrap_or_else(PoisonError::into_inner);
        latest.cancel();
        *latest = fresh.clone();
        fresh
    }
}

/// How a search should run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SearchOptions {
    /// The most results returned per section. Totals still count every match.
    pub limit: usize,
    /// Whether the words of a query are corrected against the library's vocabulary. The
    /// correction only runs when no reading of the query matches cleanly: at word
    /// beginnings, or as initials and whole words.
    pub typo_tolerance: bool,
}

impl Default for SearchOptions {
    fn default() -> SearchOptions {
        SearchOptions { limit: 20, typo_tolerance: true }
    }
}

/// Name and lyric results of one query, see [`SearchEngine::search`]. Both come from one
/// snapshot.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SearchResults {
    /// Albums, artists and tracks.
    pub names: NameResults,
    /// Lyric lines.
    pub lyrics: LyricResults,
}

/// The indexes in use, set together.
#[derive(Default)]
struct Snapshot {
    names: Arc<NameIndex>,
    lyrics: Arc<LyricIndex>,
    generation: u64,
}

/// Searches the names and lyrics of a library on its own threads.
///
/// The engine holds one snapshot: a [`NameIndex`] and a [`LyricIndex`] of the same
/// library, numbered by a generation. A new snapshot can be built and set at any time,
/// also while searches run. Building runs on threads of its own, so that the searches of
/// the meantime do not wait for it.
///
/// Searches block the calling thread until they finish or are cancelled, so call them
/// from a background thread; names and lyrics are separate calls because names are needed
/// first and take a fraction of the time.
///
/// ```
/// use honeyamp_search::{Cancel, Item, Kind, Query, QueryChannel, SearchEngine, SearchOptions, TrackLyrics};
///
/// let engine = SearchEngine::new(2)?;
/// let names = engine.build_names(&[
///     Item { artist: Some("The Tin Foxes"), ..Item::new(Kind::Album, 1, "Quiet Water") },
///     Item::new(Kind::Artist, 1, "The Tin Foxes"),
///     Item { artist: Some("The Tin Foxes"), album: Some("Quiet Water"), ..Item::new(Kind::Track, 1, "Harbor Lights") },
/// ])?;
/// let lines = [(12_000, "Paper boats on a copper lake")];
/// let lyrics = engine.build_lyrics(&[TrackLyrics { track: 1, lines: &lines[..], popularity: 0.0 }])?;
/// let generation = engine.set_snapshot(names, lyrics);
///
/// let field = QueryChannel::new();
/// let query = Query::parse("qw");
/// let names = engine.search_names(&query, &SearchOptions::default(), &field.next_query())?;
/// assert_eq!(names.generation, generation);
/// assert_eq!(names.albums.hits[0].id, 1);
/// assert_eq!(names.albums.hits[0].name_ranges, [0..1, 6..7]);
///
/// let query = Query::parse("copper");
/// let lyrics = engine.search_lyrics(&query, &SearchOptions::default(), &field.next_query())?;
/// assert_eq!((lyrics.hits[0].track, lyrics.hits[0].time_ms), (1, 12_000));
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub struct SearchEngine {
    pool: rayon::ThreadPool,
    build_pool: rayon::ThreadPool,
    current: RwLock<Arc<Snapshot>>,
}

impl std::fmt::Debug for SearchEngine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let snapshot = self.snapshot();
        f.debug_struct("SearchEngine")
            .field("threads", &self.threads())
            .field("generation", &snapshot.generation)
            .field("names", &snapshot.names)
            .field("lyrics", &snapshot.lyrics)
            .finish()
    }
}

impl SearchEngine {
    /// Creates an engine with `threads` worker threads for searching and empty indexes, at
    /// generation 0. Zero means one thread per available core. Building gets half as many
    /// threads of its own, at least one.
    pub fn new(threads: usize) -> Result<SearchEngine, Error> {
        let threads = match threads {
            0 => std::thread::available_parallelism().map_or(1, |count| count.get()),
            count => count,
        };
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .stack_size(STACK_SIZE)
            .thread_name(|number| format!("ha-query-{number}"))
            .build()?;
        let build_pool = rayon::ThreadPoolBuilder::new()
            .num_threads(threads.div_ceil(2))
            .stack_size(STACK_SIZE)
            .thread_name(|number| format!("ha-index-{number}"))
            .build()?;
        Ok(SearchEngine { pool, build_pool, current: RwLock::default() })
    }

    /// Number of worker threads for searching.
    pub fn threads(&self) -> usize {
        self.pool.current_num_threads()
    }

    /// Builds a name index from all albums, artists and tracks of the library, in any
    /// order. The engine keeps using its current snapshot until [`SearchEngine::set_snapshot`].
    pub fn build_names<G: AsRef<str> + Sync>(&self, items: &[Item<'_, G>]) -> Result<NameIndex, Error> {
        self.build_pool.install(|| NameIndex::build(items))
    }

    /// Builds a lyric index from the lyrics of all tracks. The engine keeps using its
    /// current snapshot until [`SearchEngine::set_snapshot`].
    pub fn build_lyrics<T: LyricSource>(&self, tracks: &[T]) -> Result<LyricIndex, Error> {
        self.build_pool.install(|| LyricIndex::build(tracks))
    }

    /// Replace the lyrics of tracks in the current snapshot, keeping their popularity
    /// and order. Include tracks without lyrics in the original build so they can be
    /// filled later. An empty replacement clears a track. Unknown tracks are ignored.
    /// Publish the result with [`Self::set_snapshot`] and the same name index.
    pub fn update_lyrics<T: LyricSource>(&self, tracks: &[T]) -> Result<LyricIndex, Error> {
        let current = self.lyrics();
        self.build_pool.install(|| current.updated(tracks))
    }

    /// Replaces the snapshot with the names and lyrics of one library, and returns the
    /// new generation, one more than the last. Searches that are running finish on the
    /// old snapshot and report its generation.
    ///
    /// The two are set together because the filters of a query reach lyrics through the
    /// track identifiers of the name index: lyrics are always filtered through the names
    /// they were set with. An index that did not change can be passed again as the
    /// [`Arc`] that [`SearchEngine::names`] or [`SearchEngine::lyrics`] returned, as long
    /// as the track identifiers still agree; an empty part is `Default::default()`.
    pub fn set_snapshot(&self, names: impl Into<Arc<NameIndex>>, lyrics: impl Into<Arc<LyricIndex>>) -> u64 {
        let (names, lyrics) = (names.into(), lyrics.into());
        let mut current = self.current.write().unwrap_or_else(PoisonError::into_inner);
        let generation = current.generation + 1;
        *current = Arc::new(Snapshot { names, lyrics, generation });
        generation
    }

    fn snapshot(&self) -> Arc<Snapshot> {
        self.current.read().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// The generation of the current snapshot.
    pub fn generation(&self) -> u64 {
        self.snapshot().generation
    }

    /// The current name index.
    pub fn names(&self) -> Arc<NameIndex> {
        self.snapshot().names.clone()
    }

    /// The current lyric index.
    pub fn lyrics(&self) -> Arc<LyricIndex> {
        self.snapshot().lyrics.clone()
    }

    /// Searches albums, artists and tracks.
    pub fn search_names(
        &self,
        query: &Query,
        options: &SearchOptions,
        cancel: &Cancel,
    ) -> Result<NameResults, Cancelled> {
        self.names_in(&self.snapshot(), query, options, cancel)
    }

    /// Searches lyric lines for the query's text as a substring. When the query has
    /// filters, only lines of tracks that pass them are reported.
    pub fn search_lyrics(
        &self,
        query: &Query,
        options: &SearchOptions,
        cancel: &Cancel,
    ) -> Result<LyricResults, Cancelled> {
        self.lyrics_in(&self.snapshot(), query, options, cancel)
    }

    /// Searches names, then lyrics, in one snapshot. Interfaces that show names first
    /// should call [`SearchEngine::search_names`] and [`SearchEngine::search_lyrics`]
    /// themselves and compare the generations.
    pub fn search(&self, query: &Query, options: &SearchOptions, cancel: &Cancel) -> Result<SearchResults, Cancelled> {
        let snapshot = self.snapshot();
        // Submit one job so the calling thread only wakes once. Each scan
        // can still split its work across the pool.
        self.pool.install(|| {
            let names = self.names_in(&snapshot, query, options, cancel)?;
            let lyrics = self.lyrics_in(&snapshot, query, options, cancel)?;
            Ok(SearchResults { names, lyrics })
        })
    }

    /// Every album, artist and track that matches the query, as identifiers without
    /// ranking or highlights: for filtering a whole list on every keystroke. The same
    /// items match as for [`SearchEngine::search_names`] with an unlimited limit, typo
    /// correction included.
    ///
    /// ```
    /// use honeyamp_search::{Cancel, Item, Kind, LyricIndex, Query, SearchEngine};
    ///
    /// let engine = SearchEngine::new(1)?;
    /// let names = engine.build_names(&[
    ///     Item { artist: Some("The Tin Foxes"), ..Item::new(Kind::Album, 1, "Quiet Water") },
    ///     Item { artist: Some("The Tin Foxes"), ..Item::new(Kind::Album, 2, "Loud Fire") },
    ///     Item { artist: Some("The Tin Foxes"), album: Some("Loud Fire"), ..Item::new(Kind::Track, 7, "Water Song") },
    /// ])?;
    /// engine.set_snapshot(names, LyricIndex::default());
    /// let matches = engine.match_names(&Query::parse("water"), &Cancel::new())?;
    /// assert_eq!((matches.albums, matches.tracks), (vec![1], vec![7]));
    /// # Ok::<(), Box<dyn std::error::Error>>(())
    /// ```
    pub fn match_names(&self, query: &Query, cancel: &Cancel) -> Result<NameMatches, Cancelled> {
        let snapshot = self.snapshot();
        let mut matches = self.pool.install(|| snapshot.names.matching(query, cancel))?;
        matches.generation = snapshot.generation;
        Ok(matches)
    }

    /// Every track with a lyric line that contains the query's text, as identifiers: the
    /// tracks of the lines [`SearchEngine::search_lyrics`] would count. When the query has
    /// filters, only tracks that pass them.
    pub fn match_lyric_tracks(&self, query: &Query, cancel: &Cancel) -> Result<LyricMatches, Cancelled> {
        let snapshot = self.snapshot();
        let found = if !query.can_match_lyrics() || snapshot.lyrics.is_empty() {
            if cancel.is_cancelled() {
                return Err(Cancelled);
            }
            Vec::new()
        } else {
            self.pool.install(|| {
                let allowed = snapshot.names.tracks_passing(query);
                snapshot.lyrics.matching_tracks(query, allowed.as_deref(), cancel)
            })?
        };
        let (tracks, first_line_ms) = found.into_iter().unzip();
        Ok(LyricMatches { generation: snapshot.generation, tracks, first_line_ms })
    }

    fn names_in(
        &self,
        snapshot: &Snapshot,
        query: &Query,
        options: &SearchOptions,
        cancel: &Cancel,
    ) -> Result<NameResults, Cancelled> {
        let mut results = self.pool.install(|| snapshot.names.search(query, options, cancel))?;
        results.generation = snapshot.generation;
        Ok(results)
    }

    fn lyrics_in(
        &self,
        snapshot: &Snapshot,
        query: &Query,
        options: &SearchOptions,
        cancel: &Cancel,
    ) -> Result<LyricResults, Cancelled> {
        let mut results = if !query.can_match_lyrics() || snapshot.lyrics.is_empty() {
            if cancel.is_cancelled() {
                return Err(Cancelled);
            }
            LyricResults::default()
        } else {
            self.pool.install(|| {
                let allowed = snapshot.names.tracks_passing(query);
                snapshot.lyrics.search(query, options, allowed.as_deref(), cancel)
            })?
        };
        results.generation = snapshot.generation;
        Ok(results)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_engine_is_shareable_between_threads() {
        fn shareable<T: Send + Sync>() {}
        shareable::<SearchEngine>();
        shareable::<Cancel>();
        shareable::<QueryChannel>();
        shareable::<Query>();
        shareable::<NameIndex>();
        shareable::<LyricIndex>();
    }

    #[test]
    fn thread_count_is_respected() {
        let engine = SearchEngine::new(3).unwrap();
        assert_eq!(engine.threads(), 3);
        assert_eq!(engine.build_pool.current_num_threads(), 2);
        assert_eq!(SearchEngine::new(1).unwrap().build_pool.current_num_threads(), 1);
        assert!(SearchEngine::new(0).unwrap().threads() >= 1);
    }

    #[test]
    fn next_query_cancels_the_previous_one_of_its_channel_only() {
        let (field, other) = (QueryChannel::new(), QueryChannel::new());
        let first = field.next_query();
        let elsewhere = other.next_query();
        assert!(!first.is_cancelled());
        let second = field.next_query();
        assert!(first.is_cancelled());
        assert!(!second.is_cancelled());
        assert!(!elsewhere.is_cancelled(), "another field's query keeps running");
    }

    #[test]
    fn generations_count_the_snapshots() {
        let engine = SearchEngine::new(1).unwrap();
        assert_eq!(engine.generation(), 0);
        assert_eq!(engine.set_snapshot(NameIndex::default(), LyricIndex::default()), 1);
        assert_eq!(engine.set_snapshot(engine.names(), engine.lyrics()), 2);
        assert_eq!(engine.generation(), 2);
    }
}
