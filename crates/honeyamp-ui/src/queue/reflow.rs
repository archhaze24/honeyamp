//! Retarget the painted positions, including a fold interrupted halfway through.
//! The logical queue changes immediately. Only the presentation retains old positions.
use super::*;
use crate::motion::{Motion, Tween, playlist_progress};

const SHIFT: Motion = Motion::REORDER;

#[derive(Clone, Copy)]
pub(super) struct BlockFrame {
    pub top: f32,
    pub height: f32,
    pub alpha: f32,
    pub fold: f32,
    // A folded, idle album has no track summary to fade out when playback opens it.
    pub summary: f32,
}

#[derive(Clone, Copy)]
struct RowFrame {
    block: u64,
    y: f32,
    alpha: f32,
}

impl RowFrame {
    fn captured(block: u64, y: f32, alpha: f32) -> Option<Self> {
        // A second layout change can interrupt Undo before an inserted row
        // has room. It still has no painted origin to interpolate from.
        (alpha > 0.0).then_some(Self { block, y, alpha })
    }
}

impl Reflow {
    pub(super) fn measure(&mut self, albums: &[QueueAlbum], geometry: &Geometry, clock: &Clock) {
        self.travel = 0.0..0.0;
        for (i, album) in albums.iter().enumerate() {
            if let Some(old) = self.blocks.get(&album.id) {
                if album.playlist && old.fold > 0.0 && !geometry.folded[i] && self.growth == 0.0 {
                    let growth = geometry.height_of(i) - old.height;
                    if growth > 0.0 {
                        self.growth = growth;
                        self.phase = clock.tween(0.0, 1.0, Motion::playlist_open(album.tracks.len()));
                    }
                }
                let delta = old.top - geometry.tops[i];
                self.travel.start = self.travel.start.min(delta);
                self.travel.end = self.travel.end.max(delta + old.height - geometry.height_of(i));
            }
        }
    }

    pub(super) fn candidates(&self, geometry: &Geometry, scroll: f32, height: f32) -> Range<usize> {
        // A block intersects if its top has not passed the bottom of the
        // viewport and its bottom still reaches the top at either endpoint.
        let above = self.travel.end.max(0.0) + 1.0;
        let below = (-self.travel.start).max(0.0) + 1.0;
        geometry.visible_blocks(scroll - above, height + above + below)
    }

    pub(super) fn shift_origin(&mut self, delta: f32) {
        for frame in self.blocks.values_mut() {
            frame.top += delta;
        }
        self.total += delta;
        self.travel.start += delta;
        self.travel.end += delta;
    }
}

#[derive(Clone)]
pub(super) struct Moved {
    ids: Arc<std::collections::HashSet<u64>>,
    album: bool,
    slide: bool,
}

impl Moved {
    pub(super) fn contains(&self, id: u64, album: bool) -> bool {
        self.album == album && self.ids.contains(&id)
    }

    // Undo sends the restored queue without a move request. Reuse the drag
    // fade or keyboard lift only if the same entries changed position and
    // both the moved group and the other tracks kept their internal order.
    fn reversed(&self, old: impl Iterator<Item = u64> + Clone, new: impl Iterator<Item = u64> + Clone) -> bool {
        let moved = |id: &u64| self.ids.contains(id);
        let other = |id: &u64| !moved(id);
        old.clone().position(|id| moved(&id)) != new.clone().position(|id| moved(&id))
            && old.clone().filter(moved).eq(new.clone().filter(moved))
            && old.filter(other).eq(new.filter(other))
    }
}

pub(super) struct Reflow {
    phase: Tween,
    growth: f32,
    blocks: HashMap<u64, BlockFrame>,
    rows: HashMap<u64, RowFrame>,
    total: f32,
    moved: Option<Moved>,
    // Extremes of old minus new coordinates of block edges.
    travel: Range<f32>,
}

fn interpolate(start: f32, end: f32, t: f32) -> f32 {
    start + (end - start) * t
}

// Leave space for the neighbours to slide away before revealing the moved item.
fn appear(t: f32) -> f32 {
    ((t - 0.86) / 0.14).clamp(0.0, 1.0)
}

// Undo can insert several tracks above rows that still occupy their slots.
// Wait for the sliding text to clear, including for large restored ranges.
fn inserted_alpha(growth: f32, row_height: f32, t: f32) -> f32 {
    let remaining = growth * (1.0 - t);
    (1.0 - remaining / (row_height * 0.25)).clamp(0.0, 1.0)
}

impl QueueView {
    // A block is named after its first occurrence. Moving that song must not
    // make the stationary cover and all its remaining tracks disappear.
    pub(super) fn match_blocks(&mut self, next: &[QueueAlbum]) {
        self.reorder.accept_drop();
        let movement = self.moving.take();
        let previous = self.last_move.take();
        let Some(flow) = &mut self.reflow else { return };
        flow.moved = movement;
        self.last_move = flow.moved.clone();
        if flow.moved.is_none() {
            fn entries(albums: &[QueueAlbum]) -> impl Iterator<Item = u64> + Clone {
                albums.iter().flat_map(|album| &album.tracks).map(|track| track.id)
            }
            flow.moved = previous.filter(|m| m.reversed(entries(&self.albums), entries(next)));
        }
        let mut origins = HashMap::new();
        for album in &self.albums {
            if let Some(m) = flow.moved.as_ref().filter(|m| m.album && m.ids.contains(&album.id)) {
                if m.slide {
                    origins.insert(album.id, album.id);
                }
                continue;
            }
            if let Some(track) =
                album.tracks.iter().find(|track| flow.moved.as_ref().is_none_or(|m| !m.ids.contains(&track.id)))
            {
                origins.insert(track.id, album.id);
            }
        }
        let mut used = std::collections::HashSet::new();
        let mut blocks = HashMap::with_capacity(next.len());
        for album in next {
            let Some(&origin) = album.tracks.iter().find_map(|track| origins.get(&track.id)) else { continue };
            if !used.insert(origin) {
                continue;
            }
            blocks.insert(album.id, flow.blocks[&origin]);
            if origin != album.id {
                for track in &album.tracks {
                    if let Some(row) = flow.rows.get_mut(&track.id) {
                        row.block = album.id;
                    }
                }
            }
        }
        if blocks.is_empty() {
            self.reflow = None;
            self.cursor_ring = None;
        } else {
            flow.blocks = blocks;
        }
    }

    /// A step carries the selection over its neighbour. A drag can span many
    /// screens, so only the neighbours slide and the dropped item fades in.
    pub fn request_reorder(&mut self, movement: QueueMove, cx: &mut Context<Self>) {
        self.place(movement, true, cx);
    }

    pub(super) fn place(&mut self, movement: QueueMove, slide: bool, cx: &mut Context<Self>) {
        self.moving = movement.entries.first().map(|&first| {
            // The selection can include several entire blocks. The last
            // occurrence must end a block, or we're moving individual rows.
            let album = self.position_of(first).is_some()
                && self.albums.iter().any(|a| a.tracks.last().map(|t| t.id) == movement.entries.last().copied());
            Moved { ids: Arc::new(movement.entries.iter().copied().collect()), album, slide }
        });
        cx.emit(movement);
    }

    pub(super) fn block_frame(&self, block: usize, now: Time) -> BlockFrame {
        let id = self.albums[block].id;
        let target = BlockFrame {
            top: self.geometry.tops[block],
            height: self.geometry.height_of(block),
            alpha: 1.0,
            fold: f32::from(self.geometry.folded[block]),
            summary: f32::from(self.geometry.folded[block] && self.playing.is_some_and(|(entry, _)| entry == id)),
        };
        let Some(flow) = &self.reflow else { return target };
        let t = flow.phase.value(now);
        let Some(old) = flow.blocks.get(&id) else {
            return BlockFrame { alpha: appear(t), ..target };
        };
        let travel = playlist_progress(t, flow.growth, self.viewport);
        BlockFrame {
            top: interpolate(old.top, target.top, travel),
            height: interpolate(old.height, target.height, travel),
            alpha: interpolate(old.alpha, 1.0, t),
            fold: interpolate(old.fold, target.fold, t),
            summary: interpolate(old.summary, target.summary, t),
        }
    }

    pub(super) fn row_frame(&self, block: usize, row: usize, now: Time) -> (f32, f32) {
        let target = self.geometry.row_offset(block, row);
        let Some(flow) = &self.reflow else { return (target, 1.0) };
        let album = &self.albums[block];
        let id = album.tracks[row].id;
        let t = flow.phase.value(now);
        if flow.moved.as_ref().is_some_and(|m| !m.slide && m.ids.contains(&id)) {
            return (target, appear(t));
        }
        let Some(old) = flow.rows.get(&id).filter(|old| old.block == album.id) else {
            // Opening a folded block already clips rows at its moving edge.
            let alpha = flow.blocks.get(&album.id).filter(|old| old.fold == 0.0).map_or(1.0, |old| {
                inserted_alpha(self.geometry.height_of(block) - old.height, self.geometry.row_heights[block], t)
            });
            return (target, alpha);
        };
        (interpolate(old.y, target, t), interpolate(old.alpha, 1.0, t))
    }

    pub(super) fn lifted(&self, now: Time) -> Option<(Moved, f32)> {
        let flow = self.reflow.as_ref()?;
        let moved = flow.moved.as_ref().filter(|m| m.slide)?;
        let phase = flow.phase.value(now);
        // Keep the backing opaque until the rows have crossed.
        Some((moved.clone(), ((1.0 - phase) * 10.0).min(1.0)))
    }

    pub(super) fn painted_total(&self, now: Time) -> f32 {
        let total = self.geometry.total();
        self.reflow.as_ref().map_or(total, |flow| {
            interpolate(flow.total, total, playlist_progress(flow.phase.value(now), flow.growth, self.viewport))
        })
    }

    pub(super) fn capture(&mut self, cx: &App) {
        let clock = Clock::global(cx);
        if self.viewport == 0.0 || self.albums.is_empty() || clock.reduce_motion() {
            self.reflow = None;
            return;
        }
        let now = clock.now();
        let scroll = self.scroll.value(now);
        let mut blocks = HashMap::with_capacity(self.albums.len());
        let mut rows = HashMap::new();
        for (block, album) in self.albums.iter().enumerate() {
            let frame = self.block_frame(block, now);
            blocks.insert(album.id, frame);
            // Only rows near the viewport can visibly move within their block.
            for row in
                cover_window::moving_rows(&self.geometry, block, frame.top - scroll, self.viewport, album.tracks.len())
            {
                let (y, alpha) = self.row_frame(block, row, now);
                if let Some(frame) = RowFrame::captured(album.id, y, alpha) {
                    rows.insert(album.tracks[row].id, frame);
                }
            }
        }
        self.reflow = Some(Reflow {
            phase: clock.tween_at(now, 0.0, 1.0, SHIFT),
            growth: 0.0,
            total: self.painted_total(now),
            blocks,
            rows,
            moved: None,
            travel: 0.0..0.0,
        });
    }

    pub(super) fn tick_reflow(&mut self, now: Time, window: &Window, cx: &App) {
        if let Some(flow) = &self.reflow {
            if flow.phase.done(now) || Clock::global(cx).reduce_motion() {
                self.reflow = None;
                let max = self.geometry.max_scroll(self.viewport);
                if self.scroll.target() > max {
                    self.scroll.snap(max);
                }
            } else {
                crate::debug::animate(window, cx, "queue layout");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn undo_reuses_the_moved_rows_only_for_a_reorder() {
        let movement = Moved { ids: Arc::new(HashSet::from([2])), album: false, slide: false };
        let after_drag = [1, 3, 4, 5, 6, 2];
        let undo = |next: &[u64]| movement.reversed(after_drag.into_iter(), next.iter().copied());
        assert!(undo(&[1, 2, 3, 4, 5, 6]));
        assert!(!undo(&after_drag));
        assert!(!undo(&[1, 3, 4, 5, 6]));
        assert!(!undo(&[1, 3, 4, 5, 6, 7, 2]));
        assert!(!undo(&[1, 2, 4, 3, 5, 6]));
    }

    #[test]
    fn recapturing_an_undo_keeps_occluded_tracks_hidden() {
        let growth = ROW * 2.0;
        let halfway = inserted_alpha(growth, ROW, 0.5);
        assert!(RowFrame::captured(1, ROW, halfway).is_none());
        let remaining = growth * 0.5;
        assert_eq!(inserted_alpha(remaining, ROW, 0.5), 0.0);
        let visible = inserted_alpha(remaining, ROW, 0.875);
        assert_eq!(RowFrame::captured(1, ROW, visible).unwrap().alpha, 0.5);
    }

    #[test]
    fn restored_tracks_wait_for_room_even_when_undo_inserts_a_range() {
        for rows in [1.0, 2.0, 16.0, 500.0] {
            for step in 0..=100 {
                let t = step as f32 / 100.0;
                let alpha = inserted_alpha(rows * ROW, ROW, t);
                if rows * (1.0 - t) >= 0.25 {
                    assert_eq!(alpha, 0.0);
                }
            }
            assert_eq!(inserted_alpha(rows * ROW, ROW, 1.0), 1.0);
        }
        assert_eq!(inserted_alpha(0.0, ROW, 0.0), 1.0);
        assert_eq!(inserted_alpha(-ROW, ROW, 0.0), 1.0);
    }

    #[test]
    fn reflow_candidates_include_every_visible_frame_during_an_anchored_fold() {
        let geometry =
            |fold| Geometry::new((0..1000).map(|i| Block { tracks: 12, folded: i != 500 || fold }).collect());
        let before = geometry(false);
        let after = geometry(true);
        let albums: Vec<_> = (0..1000)
            .map(|id| QueueAlbum {
                playlist: false,
                collection: None,
                missing_cover: false,
                id,
                title: SharedString::default(),
                artist: SharedString::default(),
                detail: SharedString::default(),
                colors: CoverColors::single(crate::tint::Rgb::new(1, 2, 3)),
                cover: None,
                tracks: Vec::new(),
                whole: true,
            })
            .collect();
        let mut flow = Reflow {
            phase: Tween::fixed(0.0),
            growth: 0.0,
            total: 0.0,
            moved: None,
            rows: HashMap::new(),
            travel: 0.0..0.0,
            blocks: (0..1000)
                .map(|i| {
                    let frame = BlockFrame {
                        top: before.tops[i],
                        height: before.height_of(i),
                        alpha: 1.0,
                        fold: 0.0,
                        summary: 0.0,
                    };
                    (i as u64, frame)
                })
                .collect(),
        };
        flow.measure(&albums, &after, &Clock::new());
        flow.shift_origin(-147.0);
        for step in 0..=20 {
            let t = step as f32 / 20.0;
            let scroll = after.tops[500] - 400.0 + t * 850.0;
            let candidates = flow.candidates(&after, scroll, 512.0);
            assert!(candidates.len() < 20);
            for (i, album) in albums.iter().enumerate() {
                let old = flow.blocks[&album.id];
                let top = interpolate(old.top, after.tops[i], t);
                let height = interpolate(old.height, after.height_of(i), t);
                if top <= scroll + 512.0 && top + height >= scroll {
                    assert!(candidates.contains(&i));
                }
            }
        }
    }

    #[test]
    fn step_moves_paint_the_selection_over_its_neighbours() {
        assert_eq!(paint_order(1..6, |i| (2..5).contains(&i)).collect::<Vec<_>>(), [1, 5, 2, 3, 4]);
        assert_eq!(paint_order(1..5, |i| i == 2).collect::<Vec<_>>(), [1, 3, 4, 2]);
        assert_eq!(paint_order(1..4, |i| i == 0).collect::<Vec<_>>(), [1, 2, 3]);
        assert_eq!(paint_order(0..3, |_| false).collect::<Vec<_>>(), [0, 1, 2]);
    }

    #[test]
    fn folding_can_reverse_from_the_current_height() {
        let mut clock = Clock::new();
        let height = Geometry::block_height(10, false, ROW);
        let opening = clock.tween_at(Time(0.0), FOLDED, height, SHIFT);
        let now = Time(0.07);
        let mid = opening.value(now);
        assert!(mid > FOLDED && mid < height);
        let closing = clock.tween_at(now, mid, FOLDED, SHIFT);
        assert_eq!(closing.value(now), mid);
        assert_eq!(closing.value(Time(1.0)), FOLDED);
        clock.set_reduce_motion(true);
        assert_eq!(clock.tween_at(now, height, FOLDED, SHIFT).value(now), FOLDED);
    }
}
