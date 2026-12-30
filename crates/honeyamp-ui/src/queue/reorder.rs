//! Queue edits use occurrence IDs. A repeated song is a different target each time.
use super::*;
use gpui::{ClickEvent, MouseDownEvent, MouseMoveEvent};

/// A contiguous selection and the entry beside its destination.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueueMove {
    /// Queue entries in their original order.
    pub entries: Vec<u64>,
    /// Entry beside the insertion point.
    pub anchor: u64,
    /// Insert after the anchor instead of before it.
    pub after: bool,
}

impl EventEmitter<QueueMove> for QueueView {}

const HELD: f32 = 0.42;

#[derive(Default)]
pub(super) struct Reorder {
    enabled: bool,
    bounds: Bounds<Pixels>,
    press: Option<(Point<Pixels>, Selection)>,
    // Keep the source dim until the player accepts the drop. If the
    // request is rejected, fade it back in at its original position.
    released: Option<(Selection, Tween)>,
    pub(super) selection_press: Option<visual::SelectionPress>,
    last_frame: Option<Time>,
    pub(super) dragged: bool,
    pub(super) reveal: bool,
    pub(super) scroll: f32,
    painted: Vec<(Range<f32>, Selection)>,
}

impl Reorder {
    pub(super) fn begin_frame(&mut self, scroll: f32) {
        self.scroll = scroll;
        self.painted.clear();
    }

    pub(super) fn record(&mut self, area: Range<f32>, album: usize, row: Option<usize>) {
        self.painted.push((area, Selection { album, row }));
    }

    // During a fold or move, final layout coordinates may point at a different
    // album. Resolve overlaps in paint order, padding by the nearest visible row.
    fn painted_gap(&self, y: f32, track_count: impl FnOnce(usize) -> usize) -> Option<(Gap, f32)> {
        let distance = |area: &Range<f32>| (area.start - y).max(y - area.end).max(0.0);
        let (area, hit) = self.painted.iter().rev().min_by(|(a, _), (b, _)| distance(a).total_cmp(&distance(b)))?;
        let album = hit.album;
        let tracks = track_count(album);
        let (row, line) = if let Some(track) = hit.row {
            let below = y >= (area.start + area.end) * 0.5;
            let row = track + usize::from(below);
            let line = if row == 0 {
                let top = self
                    .painted
                    .iter()
                    .find(|(_, other)| other.album == album && other.row.is_none())
                    .map_or(area.start - BLOCK_TOP - BLOCK_HEAD, |(header, _)| header.start);
                top - BLOCK_GAP * 0.5
            } else if row == tracks {
                area.end + BLOCK_BOTTOM + BLOCK_GAP * 0.5
            } else if below {
                area.end
            } else {
                area.start
            };
            (row, line)
        } else if y >= area.start + FOLDED * 0.5
            && !self.painted.iter().any(|(_, other)| other.album == album && other.row.is_some())
        {
            (tracks, area.start + FOLDED + BLOCK_GAP * 0.5)
        } else {
            (0, area.start - BLOCK_GAP * 0.5)
        };
        Some((Gap { album, row }, line))
    }

    pub(super) fn awaiting_drop(&self) -> bool {
        self.released.is_some()
    }

    pub(super) fn dimmed(&self) -> bool {
        (self.dragged && self.press.is_some()) || self.awaiting_drop()
    }

    pub(super) fn opacity(&self, album: usize, row: Option<usize>, now: Time) -> f32 {
        let target = Selection { album, row };
        if self.dragged && self.press.is_some_and(|(_, source)| source == target) {
            HELD
        } else if let Some((source, fade)) = &self.released
            && *source == target
        {
            fade.value(now)
        } else {
            1.0
        }
    }

    pub(super) fn accept_drop(&mut self) {
        self.released = None;
    }

    pub(super) fn cancel(&mut self) {
        self.selection_press = None;
        self.press = None;
        self.last_frame = None;
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Selection {
    album: usize,
    row: Option<usize>,
}

impl Selection {
    fn drop_cursor(self, focused: bool) -> Option<(usize, usize)> {
        focused.then_some((self.album, self.row.map_or(0, |row| row + 1)))
    }
}

// A gap before a track or at the very end of a block.
#[derive(Clone, Copy)]
struct Gap {
    album: usize,
    row: usize,
}

impl Geometry {
    fn hit(&self, y: f32) -> Option<Selection> {
        let album = self.tops.partition_point(|top| *top <= y).checked_sub(1)?;
        if album >= self.counts.len() || y >= self.tops[album] + self.height_of(album) {
            return None;
        }
        let offset = y - self.tops[album] - BLOCK_TOP - BLOCK_HEAD;
        let row = (!self.folded[album] && offset >= 0.0)
            .then(|| self.row_at(album, (offset / self.row_heights[album]) as usize));
        if row.is_some_and(|row| row >= self.counts[album] || y < self.track_top(album, row)) {
            return None;
        }
        Some(Selection { album, row })
    }

    fn gap_at(&self, y: f32, tracks: usize, album: usize) -> (Gap, f32) {
        let top = self.tops[album];
        let row = if self.folded[album] {
            if y < top + FOLDED / 2.0 { 0 } else { tracks }
        } else {
            let line = ((y - top - BLOCK_TOP - BLOCK_HEAD) / self.row_heights[album]).round().max(0.0) as usize;
            self.row_at(album, line).min(tracks)
        };
        let line = if row == 0 {
            top - BLOCK_GAP / 2.0
        } else if row == tracks {
            top + self.height_of(album) + BLOCK_GAP / 2.0
        } else {
            self.track_top(album, row)
        };
        (Gap { album, row }, line.max(2.0))
    }
}

impl QueueView {
    /// Enable manual ordering only when playback follows the displayed order.
    pub fn set_reorder(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if enabled != self.reorder.enabled {
            self.reorder.enabled = enabled;
            self.reorder.cancel();
            cx.notify();
        }
    }

    /// Whether playback follows the displayed order.
    pub fn can_reorder(&self) -> bool {
        self.reorder.enabled
    }

    /// Stop a pointer move without activating the row under the button.
    pub fn cancel_drag(&mut self, cx: &mut Context<Self>) -> bool {
        let moving = self.reorder.press.is_some();
        self.reorder.cancel();
        if !moving {
            return false;
        }
        self.reorder.dragged = true;
        cx.notify();
        true
    }

    fn movement(&self, source: Selection, gap: Gap) -> Option<(&[QueueTrack], u64, bool)> {
        let tracks = &self.albums.get(source.album)?.tracks;
        let start = source.row.unwrap_or(0);
        let end = source.row.map_or(tracks.len(), |row| row + 1);
        let destination = &self.albums.get(gap.album)?.tracks;
        if !self.can_reorder() {
            return None;
        }
        // Both representations of a gap between adjacent albums mean the same thing.
        let before = gap.row == 0 && gap.album == source.album + 1 && end == tracks.len();
        let after = gap.row == destination.len() && gap.album + 1 == source.album && start == 0;
        if before || after || (source.album == gap.album && (start..=end).contains(&gap.row)) {
            return None;
        }
        let after = gap.row == destination.len();
        let anchor = if after { destination.last()? } else { destination.get(gap.row)? };
        Some((tracks.get(start..end)?, anchor.id, after))
    }

    fn request_move(&self, source: Selection, gap: Gap) -> Option<QueueMove> {
        let (tracks, anchor, after) = self.movement(source, gap)?;
        Some(QueueMove { entries: tracks.iter().map(|track| track.id).collect(), anchor, after })
    }

    /// Move one track by one song, or a header by one block.
    pub fn step_move(&self, entry: u64, row: Option<usize>, down: bool) -> Option<QueueMove> {
        let album = self.position_of(entry)?;
        let source = Selection { album, row };
        let gap = match row {
            Some(row) if down && row + 1 < self.albums[album].tracks.len() => Gap { album, row: row + 2 },
            Some(row) if !down && row > 0 => Gap { album, row: row - 1 },
            _ => {
                let other = if down { album + 1 } else { album.checked_sub(1)? };
                let n = self.albums.get(other)?.tracks.len();
                let step = if row.is_some() { 1 } else { n };
                Gap { album: other, row: if down { step } else { n.checked_sub(step)? } }
            }
        };
        self.request_move(source, gap)
    }

    pub(super) fn click_header(&mut self, entry: u64, event: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.visual_click(entry, None, event, window, cx) {
            self.toggle_fold(entry, cx);
        }
    }

    pub(super) fn press_queue(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.reorder.dragged = false;
        self.reorder.cancel();
        let y = f32::from(event.position.y - self.reorder.bounds.origin.y);
        let hit = if !self.reorder.painted.is_empty() {
            // Mouse-down belongs to the last frame the user saw, including an
            // interrupted fold. The final geometry can be several rows away.
            self.reorder.painted.iter().rev().find(|(area, _)| area.contains(&y)).map(|(_, hit)| *hit)
        } else {
            self.geometry.hit(y + self.reorder.scroll)
        };
        let marking = event.modifiers.shift || visual::toggle_modifier(event.modifiers);
        if marking || self.visual_active() || !self.can_reorder() {
            if hit.is_none() && !marking {
                self.clear_visual(cx);
            }
            self.press_selection(event, window);
            return;
        }
        if let Some(source) = hit {
            self.reorder.press = Some((event.position, source));
        }
    }

    pub(super) fn drag_queue(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let selection = self.reorder.selection_press.map(|press| press.position);
        let Some(start) = self.reorder.press.map(|(point, _)| point).or(selection) else { return };
        if event.pressed_button != Some(MouseButton::Left) {
            self.reorder.cancel();
            cx.notify();
            return;
        }
        let delta = event.position - start;
        if self.reorder.dragged || f32::from(delta.x).hypot(f32::from(delta.y)) >= 5.0 {
            self.reorder.dragged = true;
            cx.notify();
        }
    }

    fn destination(&self, position: Point<Pixels>) -> Option<(Gap, f32)> {
        if !self.reorder.bounds.contains(&position) {
            return None;
        }
        let local = f32::from(position.y - self.reorder.bounds.origin.y);
        if !self.reorder.painted.is_empty() {
            return self.reorder.painted_gap(local, |i| self.albums[i].tracks.len());
        }
        let y = local + self.reorder.scroll;
        let album = self
            .geometry
            .tops
            .partition_point(|top| *top - BLOCK_GAP / 2.0 <= y)
            .saturating_sub(1)
            .min(self.albums.len().checked_sub(1)?);
        let (gap, line) = self.geometry.gap_at(y, self.albums[album].tracks.len(), album);
        Some((gap, line - self.reorder.scroll))
    }

    pub(super) fn release_queue(&mut self, event: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.reorder.selection_press = None;
        let Some((_, source)) = self.reorder.press else { return };
        self.reorder.cancel();
        if self.reorder.dragged {
            if let Some((gap, _)) = self.destination(event.position)
                && let Some(movement) = self.request_move(source, gap)
            {
                // Follow the dragged occurrence through the reorder. Revealing
                // the old cursor would scroll back past a distant drop.
                if let Some((album, stop)) = source.drop_cursor(self.focus.is_focused(window)) {
                    self.set_cursor(album, stop);
                }
                let clock = Clock::global(cx);
                let fade = clock.tween_at(clock.now().after(0.08), HELD, 1.0, Motion::FADE);
                self.reorder.released = Some((source, fade));
                self.place(movement, false, cx);
            }
            cx.notify();
        }
    }

    pub(super) fn scroll_drag(&mut self, bounds: Bounds<Pixels>, now: Time, window: &Window, cx: &App) {
        self.reorder.bounds = bounds;
        if let Some((_, fade)) = &self.reorder.released {
            if fade.done(now) {
                self.reorder.released = None;
                self.moving = None;
            } else {
                crate::debug::animate(window, cx, "queue drop");
            }
        }
        let previous = self.reorder.last_frame.take();
        let pointer = window.mouse_position();
        if self.reorder.press.is_none() || !self.reorder.dragged || !bounds.contains(&pointer) {
            return;
        }
        let y = f32::from(pointer.y - bounds.origin.y);
        let speed = ((y - self.viewport + 40.0).max(0.0) - (40.0 - y).max(0.0)) * 12.0;
        let max = (self.painted_total(now) - self.viewport).max(0.0);
        let scroll = self.scroll.value(now).clamp(0.0, max);
        if (speed < 0.0 && scroll > 0.0) || (speed > 0.0 && scroll < max) {
            self.reorder.last_frame = Some(now);
            let elapsed = previous.map_or(0.0, |last| now.since(last).min(0.05));
            self.scroll.snap((scroll + speed * elapsed).clamp(0.0, max));
            crate::debug::animate(window, cx, "queue drag");
        }
    }

    pub(super) fn drag_line(&self, pointer: Point<Pixels>) -> Option<f32> {
        let (_, source) = self.reorder.press?;
        if !self.reorder.dragged {
            return None;
        }
        let (gap, line) = self.destination(pointer)?;
        self.movement(source, gap).map(|_| line.clamp(2.0, (self.viewport - 2.0).max(2.0)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_focused_drop_moves_the_cursor_to_the_dragged_item() {
        let geometry = Geometry::new(vec![Block { tracks: 24, folded: false }, Block { tracks: 2, folded: true }]);
        let song = geometry.hit(geometry.track_top(0, 1) + ROW / 2.0).unwrap();
        let header = geometry.hit(geometry.tops[1] + FOLDED / 2.0).unwrap();
        let previous = Some((0, 1));
        assert_eq!(song.drop_cursor(false).or(previous), previous);
        assert_eq!(song.drop_cursor(true).or(previous), Some((0, 2)));
        assert_eq!(header.drop_cursor(true).or(previous), Some((1, 0)));
    }

    #[test]
    fn disc_headings_are_visible_but_never_selected_or_dragged() {
        let layout =
            |folded| Geometry::with_discs(vec![Block { tracks: 4, folded }; 2], |_| ROW, |_| vec![(0, 0), (2, 3)]);
        let geometry = layout(false);
        let first = geometry.track_top(0, 0);
        let second = geometry.track_top(0, 2);
        assert_eq!(second, first + 3.0 * ROW);
        for (row, top) in [(0, first), (2, second)] {
            assert!(geometry.hit(top - 1.0).is_none());
            assert_eq!(geometry.hit(top).unwrap().row, Some(row));
            assert_eq!(geometry.gap_at(top - 1.0, 4, 0).0.row, row);
            assert_eq!(geometry.visible_rows(0, top - ROW, ROW), row..row + 1);
            assert_eq!(geometry.stop_top(0, row + 1), top);
        }
        assert_eq!(geometry.tops[1], second + 2.0 * ROW + BLOCK_BOTTOM + BLOCK_GAP);
        assert_eq!(layout(true).height_of(0), FOLDED);
        assert!(layout(true).visible_rows(0, 0.0, 900.0).is_empty());
    }

    #[test]
    fn playlist_rows_share_their_bounds_with_scrolling_and_drop_targets() {
        let geometry =
            Geometry::with_rows(
                vec![Block { tracks: 3, folded: false }; 3],
                |i| {
                    if i == 1 { PLAYLIST_ROW } else { ROW }
                },
            );
        let first = geometry.track_top(1, 0);
        let second = first + PLAYLIST_ROW;
        assert_eq!(geometry.stop_height(1, 2), PLAYLIST_ROW);
        assert_eq!(geometry.stop_top(1, 2), second);
        assert_eq!(geometry.visible_rows(1, second, PLAYLIST_ROW), 1..2);
        assert_eq!(geometry.hit(second - 1.0).unwrap().row, Some(0));
        assert_eq!(geometry.hit(second).unwrap().row, Some(1));
        assert_eq!(geometry.gap_at(second, 3, 1).0.row, 1);
        assert_eq!(geometry.tops[2], first + 3.0 * PLAYLIST_ROW + BLOCK_BOTTOM + BLOCK_GAP);
        assert_eq!(geometry.stop_height(2, 1), ROW);
    }

    #[test]
    fn dropping_above_disc_one_uses_the_block_edge_during_motion() {
        let mut drag = Reorder::default();
        drag.record(100.0..170.0, 0, None);
        drag.record(195.0..220.0, 0, Some(0));
        let (gap, line) = drag.painted_gap(198.0, |_| 4).unwrap();
        assert_eq!(gap.row, 0);
        assert_eq!(line, 100.0 - BLOCK_GAP / 2.0);
    }

    #[test]
    fn dropping_during_a_fold_uses_the_visible_rows_and_header() {
        let mut drag = Reorder::default();
        drag.record(0.0..70.0, 0, None);
        drag.record(70.0..95.0, 0, Some(0));
        drag.record(95.0..120.0, 0, Some(1));
        drag.record(134.0..204.0, 1, None);
        let target = |y| {
            let (gap, line) = drag.painted_gap(y, |_| 12).unwrap();
            (gap.album, gap.row, line)
        };
        assert_eq!(target(91.0), (0, 1, 95.0));
        assert_eq!(target(97.0), (0, 1, 95.0));
        assert_eq!(target(136.0), (1, 0, 129.0));
        assert_eq!(target(200.0), (1, 12, 211.0));
    }

    #[test]
    fn drag_hit_testing_distinguishes_headers_tracks_and_padding() {
        let geometry = Geometry::new(vec![Block { tracks: 3, folded: false }, Block { tracks: 8, folded: true }]);
        let first = geometry.track_top(0, 0);
        assert_eq!(geometry.hit(first - 1.0).unwrap().row, None);
        assert_eq!(geometry.hit(first + ROW).unwrap().row, Some(1));
        assert!(geometry.hit(first + 3.0 * ROW).is_none());
        assert_eq!(geometry.gap_at(first + 0.6 * ROW, 3, 0).0.row, 1);
        let top = geometry.tops[1];
        assert_eq!(geometry.gap_at(top + 10.0, 8, 1).0.row, 0);
        assert_eq!(geometry.gap_at(top + FOLDED - 1.0, 8, 1).0.row, 8);
        assert!(geometry.hit(geometry.total()).is_none());
    }
}
