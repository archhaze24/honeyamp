//! The small covers of the queue and the search popup, kept in memory.

use honeyamp_core::library::CoverKey;
use std::collections::HashMap;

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
    images: HashMap<CoverKey, (Thumbnail, u64)>,
    /// Counts the times [`Thumbs::settle`] ran and the covers put in between.
    tick: u64,
}

impl Thumbs {
    pub(super) fn get(&self, key: &CoverKey) -> Option<&Thumbnail> {
        self.images.get(key).map(|(thumbnail, _)| thumbnail)
    }

    pub(super) fn contains_key(&self, key: &CoverKey) -> bool {
        self.images.contains_key(key)
    }

    /// Keeps a cover that arrived, the most recent of all.
    pub(super) fn insert(&mut self, thumbnail: Thumbnail) {
        self.tick += 1;
        self.images.insert(thumbnail.key, (thumbnail, self.tick));
    }

    /// After what is shown changed: the covers `shown` says are shown count as just
    /// used, and the unshown ones beyond `spare` go, the longest unused first.
    pub(super) fn settle(&mut self, shown: impl Fn(&CoverKey) -> bool, spare: usize) {
        self.tick += 1;
        let tick = self.tick;
        let mut unshown = Vec::new();
        for (key, (_, used)) in &mut self.images {
            if shown(key) {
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
    use std::collections::HashSet;
    use std::sync::Arc;

    use honeyamp_ui::tint::{CoverColors, Rgb};

    use super::*;

    fn key(number: u8) -> CoverKey {
        CoverKey([number; 16])
    }

    fn thumbnail(number: u8) -> Thumbnail {
        let image = honeyamp_ui::images::render_image(1, 1, vec![0; 4]).expect("one pixel");
        Thumbnail { key: key(number), image, colour: None, colors: Some(CoverColors::single(Rgb::new(0, 0, number))) }
    }

    /// What the popup does for a list of covers: those not at hand are the ones asked for.
    fn show(thumbs: &mut Thumbs, covers: &[u8]) -> Vec<u8> {
        let shown: HashSet<CoverKey> = covers.iter().map(|&number| key(number)).collect();
        let missing: Vec<u8> = covers.iter().copied().filter(|&number| !thumbs.contains_key(&key(number))).collect();
        for &number in &missing {
            thumbs.insert(thumbnail(number));
        }
        thumbs.settle(|key| shown.contains(key), SPARE);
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
        thumbs.settle(|shown| *shown == key(2), 1);
        assert!(!thumbs.contains_key(&key(0)) && thumbs.contains_key(&key(1)) && thumbs.contains_key(&key(2)));
    }
}
