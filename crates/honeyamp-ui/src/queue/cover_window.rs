use super::{App, Arc, BLOCK_HEAD, BLOCK_TOP, ImageStore, QueueView, Range, RenderImage, Time, reflow::BlockFrame};

/// A decoded thumbnail for a queue header or playlist track.
pub struct QueueCover {
    /// Position of the block in the displayed queue.
    pub index: usize,
    /// Stable queue entry of the track (the first track for the header).
    pub entry: u64,
    /// A circular artist header, independent of the first track's album.
    pub portrait: bool,
    /// Image shared with the grid and search.
    pub image: Arc<RenderImage>,
}

/// Return cached artwork for the block window and (block, row, entry) triples
/// before paint. Deliver cache misses later through [`QueueView::set_cover`].
pub type QueueCoverProvider = fn(Range<usize>, Vec<(usize, usize, u64)>, &mut App) -> Option<Vec<QueueCover>>;

const PREFETCH: usize = 10;

// Keep a few blocks in reserve while the next batch loads. Also release excess
// images when a tall window shrinks without scrolling.
fn request(visible: Range<usize>, count: usize, previous: Option<&Range<usize>>) -> Option<Range<usize>> {
    let around = |padding| visible.start.saturating_sub(padding)..(visible.end + padding).min(count);
    let next = if count <= 32 {
        0..count
    } else {
        let reserve = around(4);
        if previous.is_some_and(|old| {
            old.start <= reserve.start && old.end >= reserve.end && old.len() <= visible.len() + 3 * PREFETCH
        }) {
            return None;
        }
        around(PREFETCH)
    };
    (previous != Some(&next)).then_some(next)
}

// Include neighbours that may slide across either viewport edge.
pub(super) fn moving_rows(
    geometry: &super::Geometry,
    block: usize,
    top: f32,
    height: f32,
    count: usize,
) -> Range<usize> {
    let row = geometry.row_heights[block];
    geometry.rows_in(block, -top - BLOCK_TOP - BLOCK_HEAD - 2.0 * row, height + 5.0 * row, count)
}

// A moving block can still be on screen far outside the destination
// window. In that case explicitly request its header via the first track.
fn artwork_rows(rows: Range<usize>, header_in_window: bool) -> impl Iterator<Item = usize> {
    (!header_in_window).then_some(0).into_iter().chain(rows.start.max(1)..rows.end)
}

type CoverRow = (usize, usize, u64);

// Keep the matching prefix across frames and reuse the allocation when scrolling.
fn update_rows(rows: &mut Vec<CoverRow>, mut next: impl Iterator<Item = CoverRow>) -> bool {
    for (index, &previous) in rows.iter().enumerate() {
        let Some(row) = next.next() else {
            rows.truncate(index);
            return true;
        };
        if previous != row {
            rows.truncate(index);
            rows.push(row);
            rows.extend(next);
            return true;
        }
    }
    let before = rows.len();
    rows.extend(next);
    rows.len() != before
}

impl QueueView {
    /// Install the queue's artwork provider before its first frame.
    pub fn set_cover_provider(&mut self, provider: QueueCoverProvider) {
        self.cover_provider = Some(provider);
    }

    pub(super) fn painted_rows(&self, block: usize, scroll: f32, height: f32, layout: BlockFrame) -> Range<usize> {
        if self.reflow.is_some() {
            moving_rows(&self.geometry, block, layout.top - scroll, height, self.albums[block].tracks.len())
        } else {
            self.geometry.visible_rows(block, scroll, height)
        }
    }

    pub(super) fn request_covers(
        &mut self,
        visible: Range<usize>,
        candidates: Range<usize>,
        scroll: f32,
        height: f32,
        now: Time,
        cx: &mut App,
    ) {
        let Some(provider) = self.cover_provider else { return };
        let blocks = request(visible, self.albums.len(), self.cover_window.as_ref());
        let range = blocks.clone().or_else(|| self.cover_window.clone()).unwrap_or_default();
        let mut rows = std::mem::take(&mut self.playlist_rows);
        let next = candidates.filter_map(|index| {
            let album = &self.albums[index];
            let header_in_window = range.contains(&index);
            if (!album.playlist && header_in_window) || album.tracks.is_empty() {
                return None;
            }
            let layout = self.block_frame(index, now);
            if layout.top + layout.height <= scroll || layout.top >= scroll + height {
                return None;
            }
            let painted = if album.playlist && layout.fold < 1.0 {
                self.painted_rows(index, scroll, height, layout)
            } else {
                0..0
            };
            Some(artwork_rows(painted, header_in_window).map(move |row| (index, row, album.tracks[row].id)))
        });
        let changed = update_rows(&mut rows, next.flatten());
        self.playlist_rows = rows;
        if blocks.is_some() || changed {
            if let Some(ready) = provider(range.clone(), self.playlist_rows.clone(), cx) {
                self.covered.retain(|&index| {
                    if range.contains(&index) {
                        return true;
                    }
                    self.albums[index].cover = None;
                    false
                });
                self.playlist_covers.clear();
                self.portraits.clear();
                for cover in ready {
                    self.apply_cover(cover, cx);
                }
            }
            self.cover_window = Some(range);
        }
    }

    pub(super) fn apply_cover(&mut self, cover: QueueCover, cx: &App) {
        let QueueCover { index, entry, image, portrait } = cover;
        if portrait {
            if self.albums.get(index).is_some_and(|album| album.id == entry) {
                ImageStore::track(cx, &image);
                self.portraits.insert(entry, image);
            }
            return;
        }
        if self.playlist_rows.iter().any(|&(block, row, id)| row > 0 && block == index && id == entry) {
            ImageStore::track(cx, &image);
            self.playlist_covers.insert(entry, image);
            return;
        }
        let Some(album) = self.albums.get_mut(index) else { return };
        if album.id != entry || album.cover.as_ref().is_some_and(|old| Arc::ptr_eq(old, &image)) {
            return;
        }
        ImageStore::track(cx, &image);
        album.cover = Some(image);
        self.covered.insert(index);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::queue::{Block, Geometry, PLAYLIST_ROW};

    fn playlist(tracks: usize) -> Geometry {
        Geometry::with_rows(vec![Block { tracks, folded: false }], |_| PLAYLIST_ROW)
    }

    #[test]
    fn cover_requests_reuse_storage_and_detect_changes_after_a_shared_prefix() {
        let mut rows = Vec::with_capacity(3);
        let storage = rows.as_ptr();
        let first = (0, 1, 21);
        let second = (0, 2, 22);
        let replacement = (0, 2, 23);
        for expected in [vec![first, second], vec![first, replacement], vec![first], vec![]] {
            assert!(update_rows(&mut rows, expected.iter().copied()));
            assert_eq!(rows, expected);
            assert!(!update_rows(&mut rows, expected.iter().copied()));
            assert_eq!(rows.as_ptr(), storage);
        }
    }

    #[test]
    fn reordering_the_first_track_moves_the_previous_header_into_the_row_requests() {
        let requests = |ids: [u64; 3], in_window| {
            let rows = moving_rows(&playlist(ids.len()), 0, 0.0, 400.0, ids.len());
            artwork_rows(rows, in_window).map(|row| ids[row]).collect::<Vec<_>>()
        };
        assert_eq!(requests([11, 12, 13], true), [12, 13]);
        assert_eq!(requests([12, 11, 13], true), [11, 13]);
        assert_eq!(requests([12, 11, 13], false), [12, 11, 13]);
    }

    #[test]
    fn reopening_requests_only_rows_near_the_painted_viewport() {
        assert_eq!(artwork_rows(0..0, true).count(), 0);
        let top = -BLOCK_TOP - BLOCK_HEAD - PLAYLIST_ROW * 5000.0;
        let geometry = playlist(100_000);
        let rows = moving_rows(&geometry, 0, top, PLAYLIST_ROW * 8.0, 100_000);
        assert!(artwork_rows(rows, true).eq(4998..5011));
    }

    #[test]
    fn short_queues_need_one_request() {
        assert_eq!(request(10..14, 32, None), Some(0..32));
        assert_eq!(request(28..32, 32, Some(&(0..32))), None);
        assert_eq!(request(0..0, 0, None), Some(0..0));
    }

    #[test]
    fn scroll_requests_have_a_reserve_in_both_directions() {
        let first = request(20..25, 100_000, None).unwrap();
        assert_eq!(first, 10..35);
        assert_eq!(request(26..31, 100_000, Some(&first)), None);
        assert_eq!(request(27..32, 100_000, Some(&first)), Some(17..42));
        assert_eq!(request(13..18, 100_000, Some(&first)), Some(3..28));
        assert_eq!(request(99_995..100_000, 100_000, Some(&first)), Some(99_985..100_000));
        assert_eq!(request(0..5, 100_000, Some(&first)), Some(0..15));
        assert_eq!(request(0..5, 100_000, Some(&(0..15))), None);
    }

    #[test]
    fn resizing_releases_distant_blocks() {
        assert_eq!(request(40..45, 100, Some(&(10..90))), Some(30..55));
    }
}
