//! Prepares the popup's artist thumbnails before publishing a batch of results.

use std::cell::RefCell;
use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

use gpui::{App, AppContext, RenderImage, Task};
use honeyamp_core::library::ArtistKey;
use honeyamp_core::net::{ArtistWish, cached_picture, load_picture_thumbnail};
use honeyamp_core::player::{SearchResponse, Target};
use honeyamp_ui::motion::Clock;
use honeyamp_ui::search_popup::ArtistPicture;
use rayon::prelude::*;

use super::{Shared, convert};
use crate::app;

// 128 images at 64 square pixels take 2 MiB of decoded pixel data.
const CAPACITY: usize = 128;
type Key = (ArtistKey, u32);
type Thumbnail = Arc<OnceLock<Option<Arc<RenderImage>>>>;

pub(super) struct SearchPictures {
    cache_dir: PathBuf,
    query: Option<String>,
    side: u32,
    shown_side: u32,
    generation: Arc<AtomicU64>,
    pending: Option<Task<()>>,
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
            lru: VecDeque::new(),
            loading: HashSet::new(),
        }
    }

    pub(super) fn search(&mut self, query: Option<String>, side: u32) -> bool {
        self.query = query;
        self.side = side;
        self.advance();
        side == self.shown_side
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

pub(super) fn show(shared: &Rc<RefCell<Shared>>, response: &SearchResponse, cx: &mut App) {
    let query = response.query.clone();
    let (generation, serial, side, cache_dir, converted, missing) = {
        let mut state = shared.borrow_mut();
        let on = state.artist_pictures_on();
        let pictures = &mut state.search_pictures;
        if pictures.query.as_deref() != Some(&query) {
            return;
        }
        let serial = pictures.advance();
        let side = pictures.side;
        let mut missing = Vec::new();
        let converted = convert::search(response);
        // With the pictures off, artist results show their covers: nothing to prepare.
        for target in converted.targets.values().filter(|_| on) {
            let Target::Artist(artist) = target else { continue };
            let slot = pictures.slot((*artist, side));
            if slot.get().is_none() {
                missing.push((*artist, slot));
            }
        }
        (pictures.generation.clone(), serial, side, pictures.cache_dir.clone(), converted, missing)
    };
    if missing.is_empty() {
        install(shared, query, side, converted, cx);
        return;
    }
    // Keep the old results on screen until the cached pictures for the new rows are
    // ready. A newer query supersedes the pending batch.
    let task = cx.background_spawn(async move {
        missing.into_par_iter().for_each(|(artist, slot)| {
            if generation.load(Ordering::Relaxed) == serial {
                slot.get_or_init(|| decode(&cached_picture(&cache_dir, artist)?, side));
            }
        });
    });
    let target = Rc::downgrade(shared);
    let pending = cx.spawn(async move |cx| {
        task.await;
        cx.update(|cx| {
            let Some(shared) = target.upgrade() else { return };
            if shared.borrow().search_pictures.generation.load(Ordering::Relaxed) != serial {
                return;
            }
            install(&shared, query, side, converted, cx);
        });
    });
    shared.borrow_mut().search_pictures.pending = Some(pending);
}

fn install(shared: &Rc<RefCell<Shared>>, query: String, side: u32, mut converted: convert::Search, cx: &mut App) {
    let results = {
        let mut state = shared.borrow_mut();
        if let Some((_, sent)) = state.search_sent.take_if(|(asked, _)| *asked == query) {
            honeyamp_ui::debug::measure(cx, "search", sent.elapsed());
        }
        // Switched off while the thumbnails were decoded: the rows keep their covers.
        let on = state.artist_pictures_on();
        let rows = converted.results.sections.iter_mut().flat_map(|section| section.rows.iter_mut());
        for row in rows.filter(|_| on) {
            if let Some(Target::Artist(artist)) = converted.targets.get(&row.id)
                && let Some(slot) = state.search_pictures.touch((*artist, side))
                && let Some(Some(image)) = slot.get()
            {
                row.artist_picture = Some(ArtistPicture { image: image.clone(), fade_from: None });
            }
        }
        state.search = converted.results;
        state.targets = converted.targets;
        state.search_query.clone_from(&query);
        state.search_pictures.shown_side = side;
        state.search_covers.clear();
        state.search_rows.clear();
        for (row, album) in converted.albums {
            let Some(source) = state.cover_source(&album) else { continue };
            state.search_rows.insert(row, source.key);
            state.search_covers.insert(source.key, source);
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
                    Some(Some(image)) => {
                        row.artist_picture = Some(ArtistPicture { image: image.clone(), fade_from: None });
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

fn decode(path: &Path, side: u32) -> Option<Arc<RenderImage>> {
    let picture = load_picture_thumbnail(path, side)?;
    honeyamp_ui::images::render_image(picture.width, picture.height, picture.rgba)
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
        let image = task.await;
        cx.update(|cx| {
            let (query, results) = {
                let mut state = shared.borrow_mut();
                state.search_pictures.loading.remove(&key);
                let Some(image) = image else { return };
                state.search_pictures.keep(key, Arc::new(OnceLock::from(Some(image.clone()))));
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
                        row.artist_picture = Some(ArtistPicture { image: image.clone(), fade_from });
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
