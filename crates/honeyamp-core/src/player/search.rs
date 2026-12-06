//! Search: feeding the index from the library and answering queries on a thread of
//! their own.
//!
//! The index holds the catalog's albums (one copy each, see [`crate::catalog`]), every
//! artist, the tracks of those albums and their synced lyrics, with popularity from play
//! counts on a logarithmic scale (the most played item is 1). Popularity is taken when the
//! index is built: at start, after each rescan and when the lyrics arrive.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use honeyamp_library::lrc::shift_time_ms;
use honeyamp_library::{AlbumId, AlbumKey, ArtistId, Library, LyricsStore, Rgb, TrackId};
use honeyamp_search::{
    Cancel, Item, Kind, LyricHit, LyricSource, NameHit, NameResults, Query, QueryChannel, SearchEngine, SearchOptions,
};

use crate::catalog::Catalog;

use super::{Publish, Target, Update};

/// The results of one query.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SearchResponse {
    /// The query as given to [`Player::search`](super::Player::search).
    pub query: String,
    /// The generation of the index searched.
    pub generation: u64,
    /// The sections with hits, in the order albums, artists, tracks, lyrics.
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
}

/// One result.
#[derive(Clone, Debug, PartialEq)]
pub struct SearchHit {
    /// What the result stands for. Enter plays it ([`Request::Play`](super::Request::Play)):
    /// an album plays, a track plays its album from it, a lyric line plays the track from
    /// the line. Shift+Enter queues it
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
}

/// The most results per section.
const LIMIT: usize = 20;

/// The engine with the catalogs its snapshots were built from.
pub(crate) struct SearchShared {
    engine: SearchEngine,
    /// The catalogs of the last snapshots, by generation, newest last.
    catalogs: Mutex<Vec<(u64, Arc<Catalog>)>>,
}

impl SearchShared {
    pub(crate) fn new(threads: Option<usize>) -> Result<SearchShared, honeyamp_search::Error> {
        Ok(SearchShared { engine: SearchEngine::new(threads.unwrap_or(0))?, catalogs: Mutex::default() })
    }

    fn catalog(&self, generation: u64) -> Option<Arc<Catalog>> {
        let catalogs = self.catalogs.lock().unwrap_or_else(PoisonError::into_inner);
        catalogs.iter().find(|(g, _)| *g == generation).map(|(_, catalog)| catalog.clone())
    }
}

/// What the search index is built from.
pub(crate) struct IndexJob {
    pub(crate) catalog: Arc<Catalog>,
    /// The lyrics, when they are for the catalog's library.
    pub(crate) lyrics: Option<LyricsStore>,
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
    let mut items: Vec<Item<'_>> = Vec::with_capacity(library.tracks.len() + catalog.albums().len());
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
    for (&album_id, genres) in catalog.albums().iter().zip(&genre_lists) {
        let Some(album) = library.album(album_id) else { continue };
        for track_id in album.track_ids() {
            let Some(track) = library.track(track_id) else { continue };
            items.push(Item {
                artist: Some(&track.artist),
                album: (!album.title.is_empty()).then_some(album.title.as_str()),
                year: album.year,
                genres,
                popularity: track_scale.of(track_plays(track_id)),
                ..Item::new(Kind::Track, u64::from(track_id.0), &track.title)
            });
        }
    }
    let names = shared.engine.build_names(&items)?;

    let mut sources: Vec<TrackSource<'_>> = Vec::new();
    if let Some(lyrics) = &job.lyrics {
        for &album in catalog.albums() {
            for track in library.album(album).map(|album| album.track_ids()).into_iter().flatten() {
                if let Ok(Some(lines)) = lyrics.get(library, track) {
                    sources.push(TrackSource { track, lyrics: lines, popularity: track_scale.of(track_plays(track)) });
                }
            }
        }
    }
    let lyrics = shared.engine.build_lyrics(&sources)?;

    // The catalog is registered before the snapshot is set, so a search of the new
    // generation always finds it.
    let mut catalogs = shared.catalogs.lock().unwrap_or_else(PoisonError::into_inner);
    let generation = shared.engine.generation() + 1;
    catalogs.push((generation, job.catalog.clone()));
    let excess = catalogs.len().saturating_sub(2);
    catalogs.drain(..excess);
    Ok(shared.engine.set_snapshot(names, lyrics))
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
    lyrics: honeyamp_library::TrackLyrics<'a>,
    popularity: f32,
}

impl LyricSource for TrackSource<'_> {
    fn track(&self) -> u64 {
        u64::from(self.track.0)
    }

    fn lines(&self) -> impl Iterator<Item = (u32, &str)> {
        let offset = self.lyrics.offset_ms().unwrap_or(0);
        self.lyrics.lines().map(move |line| (shift_time_ms(line.time_ms, offset), line.text))
    }

    fn popularity(&self) -> f32 {
        self.popularity
    }
}

/// The search thread and the channel that cancels older queries.
pub(crate) struct SearchClient {
    channel: QueryChannel,
    queries: Option<Sender<(String, Cancel)>>,
    thread: Option<JoinHandle<()>>,
}

impl SearchClient {
    pub(crate) fn start(shared: Arc<SearchShared>, publish: Publish) -> std::io::Result<SearchClient> {
        let (queries, receiver) = mpsc::channel();
        let thread = thread::Builder::new()
            .name("honeyamp-search".into())
            .spawn(move || answer(&shared, &receiver, &publish))?;
        Ok(SearchClient { channel: QueryChannel::new(), queries: Some(queries), thread: Some(thread) })
    }

    pub(crate) fn query(&self, text: &str) {
        let cancel = self.channel.next_query();
        if let Some(queries) = &self.queries {
            // The thread ends only when the client is dropped.
            let _ = queries.send((text.to_string(), cancel));
        }
    }
}

impl Drop for SearchClient {
    fn drop(&mut self) {
        self.channel.next_query();
        self.queries = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn answer(shared: &SearchShared, queries: &Receiver<(String, Cancel)>, publish: &Publish) {
    while let Ok(mut next) = queries.recv() {
        while let Ok(newer) = queries.try_recv() {
            next = newer;
        }
        let (text, cancel) = next;
        if let Some(response) = respond(shared, &text, &cancel) {
            publish(Update::Search(Arc::new(response)));
        }
    }
}

/// Runs one query; `None` when it was cancelled.
fn respond(shared: &SearchShared, text: &str, cancel: &Cancel) -> Option<SearchResponse> {
    let query = Query::parse(text);
    let mut response = SearchResponse { query: text.to_string(), ..SearchResponse::default() };
    if query.is_empty() {
        return Some(response);
    }
    let options = SearchOptions { limit: LIMIT, ..SearchOptions::default() };
    let results = shared.engine.search(&query, &options, cancel).ok()?;
    response.generation = results.names.generation;
    // Without the catalog the ids mean nothing; that is only the case before the first
    // index, when there are no results either.
    let Some(catalog) = shared.catalog(response.generation) else { return Some(response) };
    let library = catalog.library();
    response.sections = name_sections(&results.names, library);
    let lyric_hits: Vec<SearchHit> = results.lyrics.hits.iter().filter_map(|hit| lyric_hit(hit, library)).collect();
    if !lyric_hits.is_empty() {
        response.sections.push(SearchSection {
            kind: SectionKind::Lyrics,
            total: results.lyrics.total,
            hits: lyric_hits,
        });
    }
    Some(response)
}

fn name_sections(results: &NameResults, library: &Library) -> Vec<SearchSection> {
    results
        .sections()
        .into_iter()
        .filter_map(|(kind, section)| {
            let hits: Vec<SearchHit> = section.hits.iter().filter_map(|hit| name_hit(hit, library)).collect();
            let kind = match kind {
                Kind::Album => SectionKind::Albums,
                Kind::Artist => SectionKind::Artists,
                Kind::Track => SectionKind::Tracks,
            };
            (!hits.is_empty()).then_some(SearchSection { kind, total: section.total, hits })
        })
        .collect()
}

fn name_hit(hit: &NameHit, library: &Library) -> Option<SearchHit> {
    let id = u32::try_from(hit.id).ok()?;
    let correction = hit.correction.clone();
    let title_ranges = hit.name_ranges.clone();
    match hit.kind {
        Kind::Album => {
            let album = library.album(AlbumId(id))?;
            Some(SearchHit {
                target: Target::Album(album.key),
                title: album.title.clone(),
                title_ranges,
                subtitle: album.artist.clone(),
                album: Some(album.key),
                year: album.year,
                cover_colour: album.cover.as_ref().and_then(|cover| cover.colour),
                correction,
            })
        }
        Kind::Artist => {
            let artist = library.artist(ArtistId(id))?;
            Some(SearchHit {
                target: Target::Artist(artist.key),
                title: artist.name.clone(),
                title_ranges,
                subtitle: String::new(),
                album: None,
                year: None,
                cover_colour: None,
                correction,
            })
        }
        Kind::Track => {
            let track = library.track(TrackId(id))?;
            let album = library.album(track.album)?;
            Some(SearchHit {
                target: Target::Track(track.key),
                title: track.title.clone(),
                title_ranges,
                subtitle: join(&track.artist, &album.title),
                album: Some(album.key),
                year: album.year,
                cover_colour: album.cover.as_ref().and_then(|cover| cover.colour),
                correction,
            })
        }
    }
}

fn lyric_hit(hit: &LyricHit, library: &Library) -> Option<SearchHit> {
    let track = library.track(TrackId(u32::try_from(hit.track).ok()?))?;
    let album = library.album(track.album)?;
    Some(SearchHit {
        target: Target::LyricLine { track: track.key, time: Duration::from_millis(u64::from(hit.time_ms)) },
        title: hit.text.clone(),
        title_ranges: vec![hit.range.clone()],
        subtitle: join(&track.title, &track.artist),
        album: Some(album.key),
        year: album.year,
        cover_colour: album.cover.as_ref().and_then(|cover| cover.colour),
        correction: None,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn popularity_scale() {
        let scale = Scale::new([0, 3, 99].into_iter());
        assert_eq!(scale.of(0), 0.0);
        assert!((scale.of(99) - 1.0).abs() < 1e-6);
        assert!(scale.of(3) > 0.2 && scale.of(3) < 0.4);
        assert_eq!(Scale::new(std::iter::empty()).of(5), 0.0);
    }

    #[test]
    fn subtitles() {
        assert_eq!(join("A", "B"), "A · B");
        assert_eq!(join("", "B"), "B");
        assert_eq!(join("A", ""), "A");
    }
}
