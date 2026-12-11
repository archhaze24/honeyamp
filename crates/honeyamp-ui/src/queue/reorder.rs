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

#[derive(Default)]
pub(super) struct Reorder {
    enabled: bool,
    bounds: Bounds<Pixels>,
    press: Option<(Point<Pixels>, Selection)>,
    selection_press: Option<Point<Pixels>>,
    last_frame: Option<Time>,
    pub(super) dragged: bool,
    pub(super) reveal: bool,
    painted: Vec<(Range<f32>, Selection)>,
}

impl Reorder {
    pub(super) fn begin_frame(&mut self) {
        self.painted.clear();
    }

    pub(super) fn record(&mut self, area: Range<f32>, album: usize, row: Option<usize>) {
        self.painted.push((area, Selection { album, row }));
    }

    pub(super) fn opacity(&self, album: usize, row: Option<usize>) -> f32 {
        if self.dragged && self.press.is_some_and(|(_, source)| source.album == album && source.row == row) {
            0.42
        } else {
            1.0
        }
    }

    pub(super) fn cancel(&mut self) {
        self.selection_press = None;
        self.press = None;
        self.last_frame = None;
    }
}

#[derive(Clone, Copy)]
struct Selection {
    album: usize,
    row: Option<usize>,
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
        let offset = y - self.track_top(album, 0);
        let row = (!self.folded[album] && offset >= 0.0).then(|| (offset / ROW) as usize);
        if row.is_some_and(|row| row >= self.counts[album]) {
            return None;
        }
        Some(Selection { album, row })
    }

    fn gap_at(&self, y: f32, tracks: usize, album: usize) -> (Gap, f32) {
        let top = self.tops[album];
        let first = self.track_top(album, 0);
        let row = if self.folded[album] {
            if y < top + FOLDED / 2.0 { 0 } else { tracks }
        } else {
            ((y - first) / ROW).round().clamp(0.0, tracks as f32) as usize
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
        if self.reorder.press.is_none() {
            return false;
        }
        self.reorder.dragged = true;
        self.reorder.cancel();
        cx.notify();
        true
    }

    fn upcoming(&self, album: usize, row: usize) -> bool {
        self.reorder.enabled
            && self.playing.is_none_or(|(entry, track)| {
                self.position_of(entry).is_some_and(|current| (album, row) > (current, track))
            })
    }

    fn movement(&self, source: Selection, gap: Gap) -> Option<(&[QueueTrack], u64, bool)> {
        let tracks = &self.albums.get(source.album)?.tracks;
        let start = source.row.unwrap_or(0);
        let end = source.row.map_or(tracks.len(), |row| row + 1);
        let destination = &self.albums.get(gap.album)?.tracks;
        if !self.upcoming(source.album, start) || !self.upcoming(gap.album, gap.row) {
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

    fn content_y(&self, position: Point<Pixels>, now: Time) -> f32 {
        f32::from(position.y - self.reorder.bounds.origin.y)
            + self.scroll.value(now).clamp(0.0, (self.painted_total(now) - self.viewport).max(0.0))
    }

    pub(super) fn press_queue(&mut self, event: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.reorder.dragged = false;
        self.reorder.cancel();
        let hit = if self.reflow.is_some() {
            // Mouse-down belongs to the last frame the user saw, including an
            // interrupted fold. The final geometry can be several rows away.
            let y = f32::from(event.position.y - self.reorder.bounds.origin.y);
            self.reorder.painted.iter().rev().find(|(area, _)| area.contains(&y)).map(|(_, hit)| *hit)
        } else {
            self.geometry.hit(self.content_y(event.position, Clock::global(cx).now()))
        };
        let marking = event.modifiers.shift || visual::toggle_modifier(event.modifiers);
        if marking || self.visual_active() {
            if hit.is_none() && !marking {
                self.clear_visual(cx);
            }
            self.reorder.selection_press = Some(event.position);
            return;
        }
        if let Some(source) = hit
            && self.upcoming(source.album, source.row.unwrap_or(0))
        {
            self.reorder.press = Some((event.position, source));
        }
    }

    pub(super) fn drag_queue(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(start) = self.reorder.press.map(|(point, _)| point).or(self.reorder.selection_press) else { return };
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

    fn destination(&self, position: Point<Pixels>, now: Time) -> Option<(Gap, f32)> {
        if !self.reorder.bounds.contains(&position) {
            return None;
        }
        let y = self.content_y(position, now);
        let album = self
            .geometry
            .tops
            .partition_point(|top| *top - BLOCK_GAP / 2.0 <= y)
            .saturating_sub(1)
            .min(self.albums.len().checked_sub(1)?);
        Some(self.geometry.gap_at(y, self.albums[album].tracks.len(), album))
    }

    pub(super) fn release_queue(&mut self, event: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.reorder.selection_press = None;
        let Some((_, source)) = self.reorder.press else { return };
        self.reorder.cancel();
        if self.reorder.dragged {
            if let Some((gap, _)) = self.destination(event.position, Clock::global(cx).now())
                && let Some(movement) = self.request_move(source, gap)
            {
                self.place(movement, false, cx);
            }
            cx.notify();
        }
    }

    pub(super) fn drag_line(&mut self, bounds: Bounds<Pixels>, now: Time, window: &Window, cx: &App) -> Option<f32> {
        self.reorder.bounds = bounds;
        let (_, source) = self.reorder.press?;
        let pointer = window.mouse_position();
        if !self.reorder.dragged || !bounds.contains(&pointer) {
            return None;
        }
        let y = f32::from(pointer.y - bounds.origin.y);
        let elapsed = self.reorder.last_frame.replace(now).map_or(0.0, |last| now.since(last).min(0.05));
        let speed = ((y - self.viewport + 40.0).max(0.0) - (40.0 - y).max(0.0)) * 12.0;
        let max = self.geometry.max_scroll(self.viewport);
        let scroll = self.scroll.value(now).clamp(0.0, max);
        if (speed < 0.0 && scroll > 0.0) || (speed > 0.0 && scroll < max) {
            self.scroll.snap((scroll + speed * elapsed).clamp(0.0, max));
            crate::debug::animate(window, cx, "queue drag");
        }
        let (gap, line) = self.destination(pointer, now)?;
        self.movement(source, gap).map(|_| line)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drag_hit_testing_distinguishes_headers_tracks_and_padding() {
        let geometry = Geometry::new(vec![
            Block { tracks: 3, folded: false, foldable: true },
            Block { tracks: 8, folded: true, foldable: true },
        ]);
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
