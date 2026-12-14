//! Prepares the popup's artist thumbnails before publishing a batch of results.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;

use gpui::{App, AppContext, Task};
use honeyamp_core::library::covers::{CoverCache, CoverSource, Variant};
use honeyamp_core::library::{AlbumKey as LibraryKey, ArtistKey, CoverKey};
use honeyamp_core::net::{ArtistWish, cached_picture, load_picture_thumbnail};
use honeyamp_core::player::{SearchResponse, Target};
use honeyamp_core::store::PlaylistSummary;
use honeyamp_ui::motion::Clock;
use honeyamp_ui::search_popup::ArtistPicture;
use rayon::prelude::*;

use super::{Shared, art, convert};
use crate::app;

// 128 images at 64 square pixels take 2 MiB of decoded pixel data.
const CAPACITY: usize = 128;
type Key = (ArtistKey, u32);
type Thumbnail = Arc<OnceLock<Option<ArtistPicture>>>;

#[derive(Clone)]
enum PlaylistArt {
    Collage(Vec<LibraryKey>),
    Picture(Arc<gpui::RenderImage>),
}

pub(super) struct SearchPictures {
    cache_dir: PathBuf,
    query: Option<String>,
    side: u32,
    shown_side: u32,
    generation: Arc<AtomicU64>,
    pending: Option<Task<()>>,
    playlists: Option<Vec<PlaylistSummary>>,
    artwork: HashMap<i64, PlaylistArt>,
    lru: VecDeque<(Key, Thumbnail)>,
    loading: HashSet<Key>,
}

impl SearchPictures {
    pub(super) fn new(cache_dir: PathBuf) -> Self {
        Self {
            cache_dir,
            query: None,
            side: 0,
            shown_side: 0,
            generation: Arc::default(),
            pending: None,
            playlists: None,
            artwork: HashMap::new(),
            lru: VecDeque::new(),
            loading: HashSet::new(),
        }
    }

    pub(super) fn search(&mut self, query: Option<String>, side: u32) -> bool {
        // A new popup starts without the rows from a previous window. Within one
        // popup, clearing the field keeps the old rows until recent listening arrives.
        if query.is_none() {
            self.shown_side = 0;
            self.playlists = None;
            self.artwork.clear();
        }
        self.query = query;
        self.side = side;
        self.advance();
        self.query.is_some() && side == self.shown_side
    }

    /// Repeat only the query still on screen. An empty field shows recent
    /// listening, and closing the popup or entering command mode clears it.
    pub(super) fn refresh_query(&mut self) -> Option<&str> {
        self.query.as_ref()?;
        self.artwork.clear();
        self.advance();
        self.query.as_deref()
    }

    pub(super) fn playlists_changed(&mut self) -> Option<&str> {
        self.playlists = None;
        self.artwork.clear();
        if self.query.as_deref()?.trim().is_empty() {
            return None;
        }
        self.refresh_query()
    }

    fn advance(&mut self) -> u64 {
        self.pending = None;
        self.generation.fetch_add(1, Ordering::Relaxed) + 1
    }

    fn touch(&mut self, key: Key) -> Option<Thumbnail> {
        let pos = self.lru.iter().position(|(known, _)| *known == key)?;
        let entry = self.lru.remove(pos)?;
        let value = entry.1.clone();
        self.lru.push_back(entry);
        Some(value)
    }

    fn slot(&mut self, key: Key) -> Thumbnail {
        // A superseded search can finish decoding a picture that the next one needs.
        // A missing file is checked again, since a lookup may have since put it on disk.
        if let Some(slot) = self.touch(key)
            && !matches!(slot.get(), Some(None))
        {
            return slot;
        }
        let slot = Arc::default();
        self.keep(key, Arc::clone(&slot));
        slot
    }

    fn keep(&mut self, key: Key, slot: Thumbnail) {
        self.lru.retain(|(known, _)| *known != key);
        self.lru.push_back((key, slot));
        if self.lru.len() > CAPACITY {
            self.lru.pop_front();
        }
    }
}

pub(super) fn show(shared: &Rc<RefCell<Shared>>, response: Arc<SearchResponse>, cx: &mut App) {
    let mut state = shared.borrow_mut();
    let pictures = &mut state.search_pictures;
    if pictures.query.as_deref() != Some(&response.query) {
        return;
    }
    if pictures.playlists.is_none() && !response.query.trim().is_empty() && app::state(cx).config.library.playlists {
        let serial = pictures.advance();
        let target = Rc::downgrade(shared);
        let library = crate::api::active_library(cx).map(|s| s.0);
        let job = cx.background_spawn(async move {
            crate::api::search_playlist_store()
                .and_then(|mut db| db.playlists_for(true, library.as_deref()).list().ok())
                .unwrap_or_default()
        });
        pictures.pending = Some(cx.spawn(async move |cx| {
            let lists = job.await;
            cx.update(|cx| {
                let Some(shared) = target.upgrade() else { return };
                let mut state = shared.borrow_mut();
                if state.search_pictures.generation.load(Ordering::Relaxed) != serial {
                    return;
                }
                state.search_pictures.playlists = Some(lists);
                drop(state);
                prepare(&shared, response, cx);
            });
        }));
        return;
    }
    drop(state);
    prepare(shared, response, cx);
}

fn prepare(shared: &Rc<RefCell<Shared>>, response: Arc<SearchResponse>, cx: &mut App) {
    let mut state = shared.borrow_mut();
    let pictures = &state.search_pictures;
    let mut converted = convert::search(&response, pictures.playlists.as_deref().unwrap_or_default());
    let mut missing = Vec::new();
    for row in converted.results.sections.iter_mut().flat_map(|section| &mut section.rows) {
        let Some(id) = convert::playlist_id(row.id) else { continue };
        match pictures.artwork.get(&id) {
            Some(PlaylistArt::Collage(albums)) => {
                converted.albums.insert(row.id, albums.clone());
            }
            Some(PlaylistArt::Picture(image)) => row.covers.push(Some(image.clone())),
            None => missing.push((row.id, id)),
        }
    }
    // Read only matching rows. Cache the small image or the album keys for the collage.
    if !missing.is_empty()
        && let Some(catalog) = state.view.as_ref().map(|view| view.catalog.clone())
    {
        let side = pictures.side.clamp(64, 128);
        let serial = state.search_pictures.advance();
        let target = Rc::downgrade(shared);
        let cached = crate::api::cached_playlist_tracks(cx);
        let library = crate::api::active_library(cx).map(|s| s.0);
        let job = cx.background_spawn(async move {
            let mut store = crate::api::search_playlist_store()?;
            let mut lists = store.playlists_for(true, library.as_deref());
            Some(
                missing
                    .into_iter()
                    .filter_map(|(row, id)| {
                        if let Ok(Some((_, bytes))) = lists.cover(id)
                            && let Some(image) = art::playlist_image(&bytes, side)
                        {
                            return Some((row, id, PlaylistArt::Picture(image)));
                        }
                        let mut playlist = lists.get(id).ok()?;
                        cached(&mut playlist.entries);
                        let tracks = playlist.entries.iter().map(|e| &e.track);
                        Some((row, id, PlaylistArt::Collage(convert::playlist_artwork(&catalog, tracks))))
                    })
                    .collect::<Vec<_>>(),
            )
        });
        state.search_pictures.pending = Some(cx.spawn(async move |cx| {
            let albums = job.await;
            cx.update(|cx| {
                let Some(shared) = target.upgrade() else { return };
                let mut state = shared.borrow_mut();
                if state.search_pictures.generation.load(Ordering::Relaxed) != serial {
                    return;
                }
                for (row, id, art) in albums.into_iter().flatten() {
                    match &art {
                        PlaylistArt::Collage(keys) => {
                            converted.albums.insert(row, keys.clone());
                        }
                        PlaylistArt::Picture(image) => {
                            if let Some(result) =
                                converted.results.sections.iter_mut().flat_map(|s| &mut s.rows).find(|r| r.id == row)
                            {
                                result.covers.push(Some(image.clone()));
                            }
                        }
                    }
                    state.search_pictures.artwork.insert(id, art);
                }
                drop(state);
                prepare_images(&shared, &response, converted, cx);
            });
        }));
        return;
    }
    drop(state);
    prepare_images(shared, &response, converted, cx);
}

fn prepare_images(shared: &Rc<RefCell<Shared>>, response: &SearchResponse, converted: convert::Search, cx: &mut App) {
    let query = response.query.clone();
    let (generation, serial, side, cache_dir, converted, missing, wanted, cache) = {
        let mut state = shared.borrow_mut();
        let on = state.artist_pictures_on();
        let pictures = &mut state.search_pictures;
        if pictures.query.as_deref() != Some(&query) {
            return;
        }
        let serial = pictures.advance();
        let side = pictures.side;
        let mut missing = Vec::new();
        // With the pictures off, artist results show their covers: nothing to prepare.
        for target in converted.targets.values().filter(|_| on) {
            let Target::Artist(artist) = target else { continue };
            let slot = pictures.slot((*artist, side));
            if slot.get().is_none() {
                missing.push((*artist, slot));
            }
        }
        let (generation, cache_dir) = (pictures.generation.clone(), pictures.cache_dir.clone());
        let rows = converted.results.sections.iter().flat_map(|section| section.rows.iter().map(|row| row.id));
        let wanted = wanted_covers(
            rows,
            &converted.albums,
            |key| state.thumbs.contains_key(key),
            |album| state.cover_source(album),
            READY_ROWS,
        );
        (generation, serial, side, cache_dir, converted, missing, wanted, state.cache.clone())
    };
    if missing.is_empty() && wanted.is_empty() {
        install(shared, query, side, converted, Vec::new(), cx);
        return;
    }
    // Keep the old results on screen until the cached pictures for the new rows are
    // ready, and, for up to `COVER_WAIT`, the covers of the first rows that the cache
    // has. A newer query supersedes the pending batch.
    let pictures = (!missing.is_empty()).then(|| {
        let generation = generation.clone();
        cx.background_spawn(async move {
            missing.into_par_iter().for_each(|(artist, slot)| {
                if generation.load(Ordering::Relaxed) == serial {
                    slot.get_or_init(|| decode(&cached_picture(&cache_dir, artist)?, side));
                }
            });
        })
    });
    let covers = Arc::new(Mutex::new(Vec::new()));
    // The covers' decoding and the deadline each wake the task once; the first counts.
    let (wake, woken) = async_channel::bounded::<()>(2);
    let waiting = !wanted.is_empty();
    let decoding = waiting.then(|| {
        let (covers, wake) = (covers.clone(), wake.clone());
        cx.background_spawn(async move {
            wanted.into_par_iter().for_each(|source| {
                if generation.load(Ordering::Relaxed) == serial
                    && let Some(thumbnail) = decode_cover(&cache, &source)
                {
                    covers.lock().unwrap_or_else(PoisonError::into_inner).push(thumbnail);
                }
            });
            let _ = wake.try_send(());
        })
    });
    let deadline = waiting.then(|| {
        let timer = cx.background_executor().timer(COVER_WAIT);
        cx.background_spawn(async move {
            timer.await;
            let _ = wake.try_send(());
        })
    });
    let target = Rc::downgrade(shared);
    let pending = cx.spawn(async move |cx| {
        if let Some(pictures) = pictures {
            pictures.await;
        }
        if waiting {
            let _ = woken.recv().await;
        }
        // What is still decoding is let go of: the pool brings those covers.
        drop((decoding, deadline));
        cx.update(|cx| {
            let Some(shared) = target.upgrade() else { return };
            if shared.borrow().search_pictures.generation.load(Ordering::Relaxed) != serial {
                return;
            }
            let covers = std::mem::take(&mut *covers.lock().unwrap_or_else(PoisonError::into_inner));
            install(&shared, query, side, converted, covers, cx);
        });
    });
    shared.borrow_mut().search_pictures.pending = Some(pending);
}

/// How many rows from the top of the results have their covers made ready before the
/// results show: the popup shows about eight and scrolls by a row.
const READY_ROWS: usize = 10;
/// The longest the results wait for those covers: a frame of a 120 Hz display, so that a
/// keystroke never feels slower. What is not ready arrives later, through the cover pool.
const COVER_WAIT: Duration = Duration::from_millis(8);

/// The covers to have ready for the first `limit` rows: those of the albums the rows
/// show, once each, that are not at hand.
fn wanted_covers(
    rows: impl Iterator<Item = u64>,
    albums: &HashMap<u64, Vec<LibraryKey>>,
    at_hand: impl Fn(&CoverKey) -> bool,
    source_of: impl Fn(&LibraryKey) -> Option<CoverSource>,
    limit: usize,
) -> Vec<CoverSource> {
    let mut wanted: Vec<CoverSource> = Vec::new();
    for source in rows.take(limit).filter_map(|id| albums.get(&id)).flatten().filter_map(source_of) {
        if !at_hand(&source.key) && wanted.iter().all(|known| known.key != source.key) {
            wanted.push(source);
        }
    }
    wanted
}

/// A small cover the cache already has, decoded. One it would have to make from the
/// original is the pool's to make: that takes long.
fn decode_cover(cache: &CoverCache, source: &CoverSource) -> Option<art::Thumbnail> {
    art::Thumbnail::new(source.key, cache.load_cached(source.key, Variant::Small)?)
}

fn install(
    shared: &Rc<RefCell<Shared>>,
    query: String,
    side: u32,
    mut converted: convert::Search,
    covers: Vec<art::Thumbnail>,
    cx: &mut App,
) {
    let results = {
        let mut state = shared.borrow_mut();
        for thumbnail in covers {
            let thumbnail = state.thumbs.reuse(thumbnail);
            state.thumbs.insert(thumbnail);
        }
        if let Some((_, sent)) = state.search_sent.take_if(|(asked, _)| *asked == query) {
            honeyamp_ui::debug::measure(cx, "search", sent.elapsed());
        }
        // Switched off while the thumbnails were decoded: the rows keep their covers.
        let on = state.artist_pictures_on();
        let rows = converted.results.sections.iter_mut().flat_map(|section| section.rows.iter_mut());
        for row in rows.filter(|_| on) {
            if let Some(Target::Artist(artist)) = converted.targets.get(&row.id)
                && let Some(slot) = state.search_pictures.touch((*artist, side))
                && let Some(Some(picture)) = slot.get()
            {
                row.artist_picture = Some(picture.clone());
            }
        }
        state.search = converted.results;
        state.targets = converted.targets;
        state.search_query.clone_from(&query);
        state.search_pictures.shown_side = side;
        state.thumbs.clear_search_rows();
        for (row, albums) in converted.albums {
            for album in albums {
                let Some(source) = state.cover_source(&album) else { continue };
                state.thumbs.for_row(source.key);
                state.thumbs.search_rows.entry(row).or_default().push(source.key);
                state.thumbs.search.insert(source.key, source);
            }
        }
        state.request_thumbs();
        request(&state);
        state.search_results()
    };
    app::update_search_results(&query, results, cx);
}

/// Wishes only for rows without a picture, in the order shown in the popup.
pub(super) fn request(state: &Shared) {
    let Some(core) = &state.core else { return };
    if state.search_pictures.query.as_deref() != Some(&state.search_query)
        || !state.state.as_ref().is_some_and(|player| player.ui.network)
        || !state.artist_pictures_on()
    {
        core.search_artist_pictures(Vec::new());
        return;
    }
    let wishes = state.search.sections.iter().flat_map(|section| &section.rows).filter_map(|row| {
        if row.artist_picture.is_some() {
            return None;
        }
        let Target::Artist(artist) = state.targets.get(&row.id)? else { return None };
        Some(ArtistWish { artist: *artist, name: row.title.to_string() })
    });
    core.search_artist_pictures(wishes.collect());
}

/// The artist pictures were switched on or off: the rows of the results change at once.
/// Off, they show their covers. On, those whose thumbnail was decoded before show it
/// with no wait, the others as soon as their cached picture is decoded.
pub(super) fn switched(shared: &Rc<RefCell<Shared>>, cx: &mut App) {
    let (query, results, cache_dir, later) = {
        let mut state = shared.borrow_mut();
        let on = state.artist_pictures_on();
        let side = state.search_pictures.shown_side;
        let cache_dir = state.search_pictures.cache_dir.clone();
        let Shared { search, targets, search_pictures, .. } = &mut *state;
        let mut later = Vec::new();
        for row in search.sections.iter_mut().flat_map(|section| &mut section.rows) {
            let Some(Target::Artist(artist)) = targets.get(&row.id) else { continue };
            if !on {
                row.artist_picture = None;
            } else if row.artist_picture.is_none() {
                match search_pictures.touch((*artist, side)).as_ref().and_then(|slot| slot.get()) {
                    Some(Some(picture)) => {
                        row.artist_picture = Some(picture.clone());
                    }
                    _ => later.push(*artist),
                }
            }
        }
        request(&state);
        (state.search_query.clone(), state.search_results(), cache_dir, later)
    };
    app::update_search_results(&query, results, cx);
    for artist in later {
        if let Some(path) = cached_picture(&cache_dir, artist) {
            deliver(shared, artist, path, true, cx);
        }
    }
}

fn decode(path: &Path, side: u32) -> Option<ArtistPicture> {
    let picture = load_picture_thumbnail(path, side)?;
    let colors = honeyamp_ui::images::cover_colors(picture.width, picture.height, &picture.rgba);
    let image = honeyamp_ui::images::render_image(picture.width, picture.height, picture.rgba)?;
    Some(ArtistPicture { image, colors, fade_from: None })
}

/// A lookup (on demand or from cache-build) answered while an artist result was shown.
pub(super) fn deliver(shared: &Rc<RefCell<Shared>>, artist: ArtistKey, path: PathBuf, cached: bool, cx: &mut App) {
    let (key, slot) = {
        let mut state = shared.borrow_mut();
        if state.search_pictures.query.is_none() || !state.artist_pictures_on() || !needs_picture(&state, artist) {
            return;
        }
        let key = (artist, state.search_pictures.shown_side);
        if !state.search_pictures.loading.insert(key) {
            return;
        }
        (key, state.search_pictures.slot(key))
    };
    let task = cx.background_spawn(async move {
        // A concurrent cache check may have finished just before this file arrived.
        slot.get_or_init(|| decode(&path, key.1)).clone().or_else(|| decode(&path, key.1))
    });
    let shared = shared.clone();
    cx.spawn(async move |cx| {
        let picture = task.await;
        cx.update(|cx| {
            let (query, results) = {
                let mut state = shared.borrow_mut();
                state.search_pictures.loading.remove(&key);
                let Some(picture) = picture else { return };
                state.search_pictures.keep(key, Arc::new(OnceLock::from(Some(picture.clone()))));
                if state.search_pictures.shown_side != key.1
                    || !state.artist_pictures_on()
                    || !needs_picture(&state, artist)
                {
                    return;
                }
                let id =
                    state.targets.iter().find_map(|(&id, target)| (*target == Target::Artist(artist)).then_some(id));
                for row in state.search.sections.iter_mut().flat_map(|section| &mut section.rows) {
                    if Some(row.id) == id {
                        let fade_from = (!cached).then(|| Clock::global(cx).now());
                        row.artist_picture = Some(ArtistPicture { fade_from, ..picture.clone() });
                    }
                }
                (state.search_query.clone(), state.search_results())
            };
            app::update_search_results(&query, results, cx);
        });
    })
    .detach();
}

fn needs_picture(state: &Shared, artist: ArtistKey) -> bool {
    state
        .search
        .sections
        .iter()
        .flat_map(|section| &section.rows)
        .any(|row| row.artist_picture.is_none() && state.targets.get(&row.id) == Some(&Target::Artist(artist)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playlist_edits_refresh_a_live_query_without_interrupting_recent_listening() {
        let mut pictures = SearchPictures::new(PathBuf::new());
        pictures.search(Some("ночь".into()), 64);
        pictures.playlists = Some(Vec::new());
        pictures.artwork.insert(1, PlaylistArt::Collage(vec![LibraryKey::from_names("artist", "old")]));
        assert_eq!(pictures.playlists_changed(), Some("ночь"));
        assert!(pictures.artwork.is_empty());
        assert!(pictures.playlists.is_none());
        pictures.search(Some(String::new()), 64);
        pictures.artwork.insert(1, PlaylistArt::Collage(Vec::new()));
        let serial = pictures.generation.load(Ordering::Relaxed);
        assert_eq!(pictures.playlists_changed(), None);
        assert!(pictures.artwork.is_empty());
        assert_eq!(pictures.generation.load(Ordering::Relaxed), serial);
        pictures.playlists = Some(Vec::new());
        pictures.search(None, 0);
        assert!(pictures.playlists.is_none());
        assert_eq!(pictures.playlists_changed(), None);
    }

    #[test]
    fn index_refresh_supersedes_pending_pictures_only_for_a_live_query() {
        let mut pictures = SearchPictures::new(PathBuf::new());
        assert_eq!(pictures.refresh_query(), None);
        pictures.search(Some("first".into()), 64);
        pictures.search(Some("last".into()), 64);
        let serial = pictures.generation.load(Ordering::Relaxed);
        assert_eq!(pictures.refresh_query(), Some("last"));
        assert_ne!(pictures.generation.load(Ordering::Relaxed), serial);
        pictures.search(Some(String::new()), 64);
        assert_eq!(pictures.refresh_query(), Some(""));
        pictures.search(None, 0);
        assert_eq!(pictures.refresh_query(), None);
    }

    #[test]
    fn clearing_search_keeps_the_rows_until_recent_listening_arrives() {
        let mut pictures = SearchPictures::new(PathBuf::new());
        assert!(!pictures.search(Some("album".into()), 64));
        pictures.shown_side = 64;
        assert!(pictures.search(Some(String::new()), 64));
        assert!(!pictures.search(Some(String::new()), 128));
        assert!(!pictures.search(None, 0));
        assert!(!pictures.search(Some(String::new()), 64));
    }

    #[test]
    fn only_the_first_rows_covers_that_are_not_at_hand_are_made_ready() {
        let album = |number: u64| LibraryKey::from_names("artist", &number.to_string());
        let key = |number: u64| CoverKey([number as u8; 16]);
        // Rows 1..=6 show albums 1..=6, except 3 (a track of album 2: the same cover)
        // and 5 (no album).
        let mut albums: HashMap<u64, Vec<LibraryKey>> =
            [(1, 1), (2, 2), (3, 2), (4, 4), (6, 6)].into_iter().map(|(row, a)| (row, vec![album(a)])).collect();
        let source_of = |wanted: &LibraryKey| {
            (1..=6).find(|number| album(*number) == *wanted).map(|number| CoverSource {
                key: key(number),
                path: PathBuf::new(),
                embedded: false,
            })
        };
        let keys = |wanted: Vec<CoverSource>| wanted.into_iter().map(|source| source.key).collect::<Vec<_>>();
        // Cover 1 is in memory already; 2 is asked once for two rows; 5 has none.
        let wanted = wanted_covers(1..=6, &albums, |known| *known == key(1), source_of, 5);
        assert_eq!(keys(wanted), [key(2), key(4)], "row 6 is past the limit");
        let wanted = wanted_covers(1..=6, &albums, |_| false, source_of, 99);
        assert_eq!(keys(wanted), [key(1), key(2), key(4), key(6)]);
        albums.insert(1, vec![album(3), album(2), album(1)]);
        let wanted = wanted_covers(1..=6, &albums, |_| false, source_of, 2);
        assert_eq!(keys(wanted), [key(3), key(2), key(1)]);
    }

    #[test]
    fn thumbnails_reuse_in_flight_work_and_keep_recent_sizes() {
        let mut pictures = SearchPictures::new(PathBuf::new());
        let artist = ArtistKey::from_name("One artist");
        let small = pictures.slot((artist, 32));
        let large = pictures.slot((artist, 64));
        assert!(Arc::ptr_eq(&small, &pictures.slot((artist, 32))));
        assert!(!Arc::ptr_eq(&small, &large));
        for size in 0..CAPACITY - 1 {
            pictures.slot((artist, 128 + size as u32));
        }
        assert!(pictures.touch((artist, 64)).is_none());
        assert!(Arc::ptr_eq(&small, &pictures.slot((artist, 32))));
        assert_eq!(pictures.lru.len(), CAPACITY);
    }
}
