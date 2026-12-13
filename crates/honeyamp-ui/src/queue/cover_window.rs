use super::{Arc, Context, ImageStore, QueueEvent, QueueView, Range, RenderImage};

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

impl QueueView {
    /// Block, row and stable entry for the visible playlist artwork.
    pub fn playlist_rows(&self) -> &[(usize, usize, u64)] {
        &self.playlist_rows
    }

    pub(super) fn request_covers(&mut self, visible: Range<usize>, scroll: f32, height: f32, cx: &mut Context<Self>) {
        let mut rows = Vec::new();
        for index in visible.clone() {
            let album = &self.albums[index];
            if album.playlist {
                for row in self.geometry.visible_rows(index, scroll, height) {
                    // The first row already shares the header's artwork.
                    if row > 0 {
                        rows.push((index, row, album.tracks[row].id));
                    }
                }
            }
        }
        let blocks = request(visible, self.albums.len(), self.cover_window.as_ref());
        if blocks.is_some() || rows != self.playlist_rows {
            self.playlist_covers.retain(|entry, _| rows.iter().any(|(_, _, id)| id == entry));
            self.playlist_rows = rows;
            let range = blocks.or_else(|| self.cover_window.clone()).unwrap_or_default();
            cx.emit(QueueEvent::CoverWindow { start: range.start, end: range.end });
            self.cover_window = Some(range);
        }
    }

    /// Release covers outside the range served by the cover provider.
    pub fn retain_covers(&mut self, range: Range<usize>, cx: &mut Context<Self>) {
        let before = self.covered.len();
        self.covered.retain(|&index| {
            if range.contains(&index) {
                return true;
            }
            self.albums[index].cover = None;
            false
        });
        if self.covered.len() != before {
            cx.notify();
        }
    }

    /// Apply a cached image only if the requested block still occupies this slot.
    pub fn set_cover_at(&mut self, index: usize, entry: u64, cover: Arc<RenderImage>, cx: &mut Context<Self>) {
        if self.playlist_rows.iter().any(|&(block, _, id)| block == index && id == entry) {
            self.set_cover(entry, cover, cx);
            return;
        }
        let Some(album) = self.albums.get_mut(index) else { return };
        if album.id != entry || album.cover.as_ref().is_some_and(|image| Arc::ptr_eq(image, &cover)) {
            return;
        }
        ImageStore::track(cx, &cover);
        album.cover = Some(cover);
        self.covered.insert(index);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
