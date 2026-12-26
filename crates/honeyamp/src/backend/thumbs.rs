//! Small covers shared by the grid, Visual, queue and search popup.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Weak};

use gpui::RenderImage;
use honeyamp_core::library::covers::{CoverRequest, CoverSource, Variant};
use honeyamp_core::library::{CoverKey, Rgb};
use honeyamp_ui::album_grid::AlbumKey;
use honeyamp_ui::tint::CoverColors;

use super::art::Thumbnail;

/// How many covers nothing shows are kept, besides those the queue and the popup's rows
/// show. A cover is a 320 px thumbnail (about 400 KB decoded, and as much again as a
/// texture once drawn), so this is some 16 MB on top of what is shown: the 20 albums of
/// the recent listening plus the 20 of an earlier query, which are what the first
/// letter, a backspace or a reordering of the rows comes back to.
pub(super) const SPARE: usize = 40;

/// The small covers at hand, by cover. What the queue or the popup shows is always kept;
/// of the rest, the [`SPARE`] most recently shown are.
#[derive(Default)]
pub(super) struct Thumbs {
    /// Only the latest viewport can receive a cover from the pool.
    grid_pending: HashMap<CoverKey, Vec<AlbumKey>>,
    grid_sources: Vec<CoverSource>,
    /// The grid sets its own retention limit. Never pin its images here.
    grid_images: HashMap<CoverKey, GridImage>,
    /// Queue covers and the entries that show each.
    pub(super) queue: HashMap<CoverKey, (CoverSource, Vec<u64>)>,
    /// Only the strip and the visible rows, even when a group spans thousands of albums.
    pub(super) visual: HashMap<CoverKey, CoverSource>,
    /// Covers of the current popup and the rows that show them.
    pub(super) search: HashMap<CoverKey, CoverSource>,
    pub(super) search_rows: HashMap<u64, Vec<CoverKey>>,
    /// Covers arrived for the popup since its last update.
    pub(super) search_dirty: bool,
    images: HashMap<CoverKey, (Thumbnail, u64)>,
    /// Counts the times [`Thumbs::settle`] ran and the covers put in between.
    tick: u64,
}

struct GridImage {
    image: Weak<RenderImage>,
    colour: Option<Rgb>,
    colors: Option<CoverColors>,
}

impl Thumbs {
    /// The popup and pool can finish decoding the same version concurrently.
    pub(super) fn reuse(&self, mut thumb: Thumbnail) -> Thumbnail {
        if let Some(existing) = self.lookup(thumb.key) {
            thumb.image = existing.image;
        }
        thumb
    }

    fn lookup(&self, key: CoverKey) -> Option<Thumbnail> {
        if let Some(thumb) = self.get(&key) {
            return Some(thumb.clone());
        }
        let grid = self.grid_images.get(&key)?;
        Some(Thumbnail { key, image: grid.image.upgrade()?, colour: grid.colour, colors: grid.colors })
    }

    /// A queue or search row now needs its own reference, even if the grid scrolls away.
    pub(super) fn for_row(&mut self, key: CoverKey) -> Option<&Thumbnail> {
        if !self.images.contains_key(&key) {
            self.insert(self.lookup(key)?);
        }
        self.get(&key)
    }

    /// Return hits for deferred delivery. The window is borrowed during the request.
    pub(super) fn replace_grid(&mut self, albums: impl Iterator<Item = (AlbumKey, CoverSource)>) -> Vec<Thumbnail> {
        self.grid_images.retain(|_, grid| grid.image.strong_count() > 0);
        self.grid_pending.clear();
        self.grid_sources.clear();
        let mut ready = Vec::new();
        for (album, source) in albums {
            let waiting = self.grid_pending.entry(source.key).or_default();
            if waiting.contains(&album) {
                continue;
            }
            waiting.push(album);
            if waiting.len() > 1 {
                continue;
            }
            if let Some(thumb) = self.lookup(source.key) {
                ready.push(thumb);
            } else {
                self.grid_sources.push(source);
            }
        }
        ready
    }

    pub(super) fn take_grid(&mut self, thumb: &Thumbnail) -> Option<Vec<AlbumKey>> {
        let albums = self.grid_pending.remove(&thumb.key)?;
        let grid = GridImage { image: Arc::downgrade(&thumb.image), colour: thumb.colour, colors: thumb.colors };
        self.grid_images.insert(thumb.key, grid);
        Some(albums)
    }

    pub(super) fn failed(&mut self, key: CoverKey) -> Option<Vec<AlbumKey>> {
        self.grid_pending.remove(&key)
    }

    /// Grid first, then missing queue and popup covers. One request per version in this batch.
    pub(super) fn requests(&self) -> Vec<CoverRequest> {
        let grid = self.grid_sources.iter().filter(|source| self.grid_pending.contains_key(&source.key));
        let rows =
            self.visual.values().chain(self.queue.values().map(|(source, _)| source)).chain(self.search.values());
        let mut asked = HashSet::new();
        grid.chain(rows.filter(|source| !self.images.contains_key(&source.key)))
            .filter(|source| asked.insert(source.key))
            .map(|source| CoverRequest::Image { source: source.clone(), variant: Variant::Small })
            .collect()
    }

    pub(super) fn get(&self, key: &CoverKey) -> Option<&Thumbnail> {
        self.images.get(key).map(|(thumbnail, _)| thumbnail)
    }

    pub(super) fn contains_key(&self, key: &CoverKey) -> bool {
        self.images.contains_key(key) || self.grid_images.get(key).is_some_and(|grid| grid.image.strong_count() > 0)
    }

    /// Keeps a cover that arrived, the most recent of all.
    pub(super) fn insert(&mut self, thumbnail: Thumbnail) {
        self.tick += 1;
        self.images.insert(thumbnail.key, (thumbnail, self.tick));
    }

    /// Ignore late arrivals unless a visible row still needs them.
    pub(super) fn deliver(&mut self, thumbnail: &Thumbnail) -> Vec<u64> {
        let entries = self.queue.get(&thumbnail.key).map(|(_, entries)| entries.clone());
        let in_search = self.search.contains_key(&thumbnail.key);
        if entries.is_some() || in_search || self.visual.contains_key(&thumbnail.key) {
            self.insert(thumbnail.clone());
            self.search_dirty |= in_search;
        }
        entries.unwrap_or_default()
    }

    pub(super) fn clear_search_rows(&mut self) {
        self.search.clear();
        self.search_rows.clear();
        self.search_dirty = false;
    }

    pub(super) fn end_search(&mut self) {
        self.clear_search_rows();
        self.settle(SPARE);
    }

    /// Shown covers count as just used. The unshown ones beyond `spare` go,
    /// the longest unused first.
    pub(super) fn settle(&mut self, spare: usize) {
        self.tick += 1;
        let tick = self.tick;
        let mut unshown = Vec::new();
        for (key, (_, used)) in &mut self.images {
            if self.queue.contains_key(key) || self.search.contains_key(key) || self.visual.contains_key(key) {
                *used = tick;
            } else {
                unshown.push((*used, *key));
            }
        }
        if unshown.len() > spare {
            unshown.sort_unstable();
            for (_, key) in &unshown[..unshown.len() - spare] {
                self.images.remove(key);
            }
        }
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.images.len()
    }
}

#[cfg(test)]
mod tests {
    use honeyamp_ui::tint::{CoverColors, Rgb};

    use super::*;

    fn key(number: u8) -> CoverKey {
        CoverKey([number; 16])
    }

    fn thumbnail(number: u8) -> Thumbnail {
        let image = honeyamp_ui::images::render_image(1, 1, vec![0; 4]).expect("one pixel");
        Thumbnail { key: key(number), image, colour: None, colors: Some(CoverColors::single(Rgb::new(0, 0, number))) }
    }

    fn source(number: u8) -> CoverSource {
        CoverSource { key: key(number), path: Default::default(), embedded: false }
    }

    #[test]
    fn visual_loads_beyond_collages_and_releases_rows_after_dismissal() {
        let mut thumbs = Thumbs::default();
        for id in 1..=6 {
            thumbs.visual.insert(key(id), source(id));
        }
        thumbs.replace_grid((1..=4).map(|id| (AlbumKey(id.into()), source(id))));
        assert_eq!(thumbs.requests().len(), 6);
        for id in 1..=6 {
            thumbs.deliver(&thumbnail(id));
        }
        thumbs.replace_grid(std::iter::empty());
        thumbs.settle(0);
        assert_eq!(thumbs.len(), 6);
        assert!(thumbs.requests().is_empty());
        thumbs.visual.clear();
        thumbs.settle(0);
        thumbs.deliver(&thumbnail(6));
        assert_eq!(thumbs.len(), 0);
    }

    #[test]
    fn grid_images_are_shared_with_rows_without_pinning_the_pixels() {
        let mut thumbs = Thumbs::default();
        let grid = thumbnail(1);
        assert!(thumbs.replace_grid([(AlbumKey(1), source(1))].into_iter()).is_empty());
        assert_eq!(thumbs.take_grid(&grid), Some(vec![AlbumKey(1)]));
        assert_eq!(Arc::strong_count(&grid.image), 1);
        assert!(thumbs.contains_key(&key(1)), "the popup can skip its own decode");
        let row = thumbs.for_row(key(1)).expect("the grid holds the image");
        assert!(Arc::ptr_eq(&row.image, &grid.image));
        assert_eq!(row.colors, grid.colors);
        assert!(Arc::ptr_eq(&thumbs.reuse(thumbnail(1)).image, &grid.image));
        let weak = Arc::downgrade(&grid.image);
        drop(grid);
        assert!(weak.upgrade().is_some(), "the row still holds the cover");
        thumbs.settle(0);
        assert!(weak.upgrade().is_none());
        assert!(!thumbs.contains_key(&key(1)));
        assert!(thumbs.replace_grid([(AlbumKey(1), source(1))].into_iter()).is_empty());
        assert_eq!(thumbs.requests().len(), 1);
        assert!(thumbs.grid_images.is_empty());
    }

    #[test]
    fn grid_reuses_a_row_cover_only_for_the_same_version() {
        let mut thumbs = Thumbs::default();
        let row = thumbnail(1);
        thumbs.insert(row.clone());
        let ready = thumbs.replace_grid([(AlbumKey(7), source(1)), (AlbumKey(8), source(1))].into_iter());
        assert_eq!(ready.len(), 1);
        assert!(Arc::ptr_eq(&ready[0].image, &row.image));
        assert!(thumbs.requests().is_empty());
        assert_eq!(thumbs.take_grid(&ready[0]), Some(vec![AlbumKey(7), AlbumKey(8)]));
        assert!(thumbs.replace_grid([(AlbumKey(7), source(2))].into_iter()).is_empty());
        assert_eq!(thumbs.requests().len(), 1);
        assert!(thumbs.take_grid(&row).is_none());
        assert_eq!(thumbs.take_grid(&thumbnail(2)), Some(vec![AlbumKey(7)]));
    }

    #[test]
    fn failed_grid_load_releases_only_albums_waiting_for_that_version() {
        let mut thumbs = Thumbs::default();
        let album = AlbumKey(7);
        thumbs.replace_grid([(album, source(1))].into_iter());
        thumbs.replace_grid([(album, source(2)), (AlbumKey(8), source(2))].into_iter());
        assert!(thumbs.failed(key(1)).is_none());
        assert_eq!(thumbs.failed(key(2)), Some(vec![album, AlbumKey(8)]));
        assert!(thumbs.requests().is_empty());

        thumbs.replace_grid([(album, source(3))].into_iter());
        assert_eq!(thumbs.take_grid(&thumbnail(3)), Some(vec![album]));
        assert!(thumbs.failed(key(3)).is_none());
    }

    #[test]
    fn replacing_the_viewport_drops_stale_destinations_but_keeps_the_queue() {
        let mut thumbs = Thumbs::default();
        thumbs.queue.insert(key(1), (source(1), vec![3]));
        thumbs.replace_grid([(AlbumKey(1), source(1)), (AlbumKey(2), source(1))].into_iter());
        assert_eq!(thumbs.requests().len(), 1, "one request for all three destinations");
        thumbs.replace_grid([(AlbumKey(4), source(2))].into_iter());
        let late = thumbnail(1);
        assert!(thumbs.take_grid(&late).is_none());
        assert_eq!(thumbs.deliver(&late), [3]);
        assert_eq!(thumbs.requests().len(), 1);
        thumbs.replace_grid(std::iter::empty());
        assert!(thumbs.requests().is_empty());
        assert!(thumbs.take_grid(&thumbnail(2)).is_none());
    }

    /// What the popup does for a list of covers: those not at hand are the ones asked for.
    fn show(thumbs: &mut Thumbs, covers: &[u8]) -> Vec<u8> {
        thumbs.search = covers.iter().map(|&number| (key(number), source(number))).collect();
        let missing: Vec<u8> = covers.iter().copied().filter(|&number| !thumbs.contains_key(&key(number))).collect();
        for &number in &missing {
            thumbs.insert(thumbnail(number));
        }
        thumbs.settle(SPARE);
        missing
    }

    #[test]
    fn covers_of_the_history_come_back_with_the_first_letter_and_a_backspace() {
        let mut thumbs = Thumbs::default();
        let history: Vec<u8> = (0..20).collect();
        assert_eq!(show(&mut thumbs, &history).len(), 20, "the first time they are asked for");
        // The first letter: results share some albums with the history, the rest are new.
        let results: Vec<u8> = (15..35).collect();
        assert_eq!(show(&mut thumbs, &results), (20..35).collect::<Vec<u8>>(), "only the new ones");
        let shared = thumbs.get(&key(16)).unwrap().clone();
        // A backspace shows the history again: not one cover is asked for.
        assert_eq!(show(&mut thumbs, &history), Vec::<u8>::new());
        let restored = thumbs.get(&key(16)).unwrap();
        assert!(Arc::ptr_eq(&restored.image, &shared.image), "the same image, no reload");
        assert_eq!(restored.colors, shared.colors);
    }

    #[test]
    fn what_is_shown_is_never_dropped_and_the_rest_is_bounded() {
        let mut thumbs = Thumbs::default();
        let big: Vec<u8> = (0..100).collect();
        show(&mut thumbs, &big);
        assert_eq!(thumbs.len(), 100, "all of it is shown");
        show(&mut thumbs, &[100]);
        assert_eq!(thumbs.len(), 1 + SPARE, "the one shown and the spare");
        assert!(thumbs.contains_key(&key(100)));
        let kept = (0..100).filter(|&number| thumbs.contains_key(&key(number))).count();
        assert_eq!(kept, SPARE);
    }

    #[test]
    fn the_longest_unused_goes_first() {
        let mut thumbs = Thumbs::default();
        for number in 0..3 {
            show(&mut thumbs, &[number]);
        }
        // 0 and 1 are not shown, 0 for longer; with room for one, 0 goes.
        thumbs.settle(1);
        assert!(!thumbs.contains_key(&key(0)) && thumbs.contains_key(&key(1)) && thumbs.contains_key(&key(2)));
    }

    #[test]
    fn closing_search_keeps_queue_covers_and_ignores_late_popup_deliveries() {
        let mut thumbs = Thumbs::default();
        thumbs.queue.insert(key(0), (source(0), vec![7]));
        thumbs.search.insert(key(0), source(0));
        thumbs.search_rows.insert(1, vec![key(0)]);
        assert_eq!(thumbs.deliver(&thumbnail(0)), [7]);
        assert!(thumbs.search_dirty);
        show(&mut thumbs, &(0..100).collect::<Vec<_>>());
        // More covers are still on their way when the popup closes.
        thumbs.search.insert(key(100), source(100));
        thumbs.search.insert(key(101), source(101));
        thumbs.queue.insert(key(101), (source(101), vec![8]));
        thumbs.end_search();
        assert!(thumbs.search.is_empty() && thumbs.search_rows.is_empty() && !thumbs.search_dirty);
        assert_eq!(thumbs.len(), 1 + SPARE);
        assert!(thumbs.contains_key(&key(0)));
        assert!(thumbs.deliver(&thumbnail(100)).is_empty());
        assert_eq!(thumbs.deliver(&thumbnail(101)), [8]);
        assert!(!thumbs.search_dirty);
        assert_eq!(show(&mut thumbs, &[0, 100, 101]), [100]);
    }
}
