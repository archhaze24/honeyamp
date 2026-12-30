//! Queue ranges use display order. Headers select blocks, tracks select songs
//! regardless of the fold state of the intervening blocks.
use super::*;
use crate::album_grid::mark_modifiers;
pub(super) use crate::album_grid::toggle_modifier;
use crate::motion::Tween;
use gpui::{ClickEvent, MouseDownEvent};
use std::collections::{BTreeSet, HashSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct Stop {
    block: usize,
    row: Option<usize>,
}

impl Stop {
    fn step(self, albums: &[QueueAlbum], delta: isize) -> Self {
        let Some(mut row) = self.row else {
            let block = self.block.saturating_add_signed(delta).min(albums.len() - 1);
            return Self { block, row: None };
        };
        let mut block = self.block;
        let mut left = delta.unsigned_abs();
        while left > 0 {
            let last = albums[block].tracks.len() - 1;
            if delta < 0 {
                if left <= row || block == 0 {
                    row = row.saturating_sub(left);
                    break;
                }
                left -= row + 1;
                block -= 1;
                row = albums[block].tracks.len() - 1;
            } else {
                if left <= last - row || block + 1 == albums.len() {
                    row = row.saturating_add(left).min(last);
                    break;
                }
                left -= last - row + 1;
                block += 1;
                row = 0;
            }
        }
        Self { block, row: Some(row) }
    }

    fn relocate(self, old: &[QueueAlbum], new: &[QueueAlbum]) -> Option<Self> {
        let album = old.get(self.block)?;
        if let Some(row) = self.row {
            let id = album.tracks.get(row)?.id;
            new.iter().enumerate().find_map(|(block, album)| {
                let row = album.tracks.iter().position(|track| track.id == id)?;
                Some(Self { block, row: Some(row) })
            })
        } else {
            Some(Self { block: new.iter().position(|a| a.id == album.id)?, row: None })
        }
    }

    /// A removed occurrence leaves the cursor on its successor, or the
    /// nearest predecessor at the end. Count occurrences, not visible rows:
    /// folded headers can conceal an arbitrary number of deleted tracks.
    fn landing(self, old: &[QueueAlbum], new: &[QueueAlbum]) -> Option<Self> {
        if let Some(same) = self.relocate(old, new) {
            return Some(same);
        }
        let survivors: HashMap<_, _> = new
            .iter()
            .enumerate()
            .flat_map(|(block, album)| {
                album
                    .tracks
                    .iter()
                    .enumerate()
                    .map(move |(row, track)| (track.id, Self { block, row: self.row.map(|_| row) }))
            })
            .collect();
        let mut previous = None;
        for (block, album) in old.iter().enumerate() {
            for (row, track) in album.tracks.iter().enumerate() {
                let Some(&next) = survivors.get(&track.id) else { continue };
                if (block, row) >= (self.block, self.row.unwrap_or(0)) {
                    return Some(next);
                }
                previous = Some(next);
            }
        }
        previous
    }
}

pub(super) fn cursor_after_change(
    old: &[QueueAlbum],
    new: &[QueueAlbum],
    block: usize,
    row: Option<usize>,
) -> Option<(u64, Option<usize>)> {
    let at = Stop { block, row }.landing(old, new)?;
    Some((new[at.block].id, at.row))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Span {
    anchor: Stop,
    end: Stop,
}

impl Span {
    fn extend(anchor: Stop, mut end: Stop, albums: &[QueueAlbum]) -> Self {
        if anchor.row.is_none() {
            end.row = None;
        } else if end.row.is_none() {
            end.row = Some(if end.block < anchor.block { 0 } else { albums[end.block].tracks.len() - 1 });
        }
        Self { anchor, end }
    }

    fn blocks(self) -> Range<usize> {
        self.anchor.block.min(self.end.block)..self.anchor.block.max(self.end.block) + 1
    }

    fn rows(self, block: usize, len: usize) -> Range<usize> {
        let first = self.anchor.min(self.end);
        let last = self.anchor.max(self.end);
        let start = if block == first.block { first.row.unwrap_or(0) } else { 0 };
        let end = if block == last.block { last.row.map_or(len, |row| row + 1) } else { len };
        start..end
    }

    fn entries(self, albums: &[QueueAlbum]) -> impl Iterator<Item = u64> + '_ {
        self.blocks().flat_map(move |block| {
            let tracks = &albums[block].tracks;
            tracks[self.rows(block, tracks.len())].iter().map(|track| track.id)
        })
    }

    fn contains(self, block: usize, row: Option<usize>) -> bool {
        if self.anchor.row.is_none() {
            return self.blocks().contains(&block);
        }
        let at = Stop { block, row };
        row.is_some() && self.anchor.min(self.end) <= at && at <= self.anchor.max(self.end)
    }

    fn relocate(self, old: &[QueueAlbum], new: &[QueueAlbum]) -> Option<Self> {
        let next = Self { anchor: self.anchor.relocate(old, new)?, end: self.end.relocate(old, new)? };
        // Never include newly inserted songs, or silently drop a missing occurrence.
        self.entries(old).eq(next.entries(new)).then_some(next)
    }

    fn movement(self, albums: &[QueueAlbum], down: bool) -> Option<QueueMove> {
        let edge = if down { self.anchor.max(self.end) } else { self.anchor.min(self.end) };
        let next = edge.step(albums, if down { 1 } else { -1 });
        if next == edge {
            return None;
        }
        let adjacent = &albums[next.block].tracks;
        let row = next.row.unwrap_or_else(|| if down { adjacent.len() - 1 } else { 0 });
        Some(QueueMove { entries: self.entries(albums).collect(), anchor: adjacent[row].id, after: down })
    }
}

/// A block is represented by its header or by individual rows, never both.
/// Track counts include the contents of marked headers for mixed selections.
#[derive(Clone, Default)]
struct Marks {
    items: BTreeSet<Stop>,
    tracks: usize,
    headers: usize,
}

impl Marks {
    fn contains(&self, at: Stop) -> bool {
        self.items.contains(&at) || (at.row.is_some() && self.items.contains(&Stop { row: None, ..at }))
    }

    fn rows(&self, block: usize) -> impl Iterator<Item = Stop> + '_ {
        self.items.range(Stop { block, row: Some(0) }..=Stop { block, row: Some(usize::MAX) }).copied()
    }

    fn add(&mut self, at: Stop, albums: &[QueueAlbum]) {
        if self.contains(at) {
            return;
        }
        if at.row.is_none() {
            for row in self.rows(at.block).collect::<Vec<_>>() {
                self.items.remove(&row);
                self.tracks -= 1;
            }
            self.headers += 1;
            self.tracks += albums[at.block].tracks.len();
        } else {
            self.tracks += 1;
        }
        self.items.insert(at);
    }

    fn toggle(&mut self, at: Stop, albums: &[QueueAlbum]) {
        if self.items.remove(&at) {
            if at.row.is_none() {
                self.headers -= 1;
                self.tracks -= albums[at.block].tracks.len();
            } else {
                self.tracks -= 1;
            }
        } else if at.row.is_some() && self.items.remove(&Stop { row: None, ..at }) {
            // Unmarking a song of a selected album leaves its siblings marked.
            self.headers -= 1;
            self.tracks -= 1;
            self.items.extend(
                (0..albums[at.block].tracks.len())
                    .map(|row| Stop { block: at.block, row: Some(row) })
                    .filter(|stop| *stop != at),
            );
        } else {
            self.add(at, albums);
        }
    }

    fn commit(&mut self, span: Span, albums: &[QueueAlbum]) {
        for block in span.blocks() {
            if span.anchor.row.is_some() {
                for row in span.rows(block, albums[block].tracks.len()) {
                    self.add(Stop { block, row: Some(row) }, albums);
                }
            } else {
                self.add(Stop { block, row: None }, albums);
            }
        }
    }

    fn entries<'a>(&'a self, albums: &'a [QueueAlbum]) -> impl Iterator<Item = u64> + 'a {
        self.items.iter().flat_map(|at| Span { anchor: *at, end: *at }.entries(albums))
    }

    fn relocate(&self, old: &[QueueAlbum], new: &[QueueAlbum]) -> Self {
        if self.items.is_empty() {
            return Self::default();
        }
        let ids: HashSet<_> = self.entries(old).collect();
        let headers: HashSet<_> = self.items.iter().filter(|at| at.row.is_none()).map(|at| old[at.block].id).collect();
        let mut found = Self::default();
        for (block, album) in new.iter().enumerate() {
            if headers.contains(&album.id) && album.tracks.iter().all(|track| ids.contains(&track.id)) {
                found.add(Stop { block, row: None }, new);
            } else {
                for (row, track) in album.tracks.iter().enumerate() {
                    if ids.contains(&track.id) {
                        found.add(Stop { block, row: Some(row) }, new);
                    }
                }
            }
        }
        found
    }
}

#[derive(Default)]
pub(super) struct Visual {
    marks: Marks,
    // Keep a live range separate until it is committed. Shrinking it restores
    // earlier marks, including marks inside the part that just disappeared.
    span: Option<Span>,
    pub(super) label: Option<SharedString>,
    painted_cursor: Option<Stop>,
    pointer_mark: Option<Stop>,
    highlights: HashMap<Stop, (Tween, bool)>,
}

#[derive(Clone, Copy)]
pub(super) struct SelectionPress {
    pub(super) position: Point<Pixels>,
    anchor: Option<Stop>,
}

impl SelectionPress {
    fn range(self, cursor: Option<Stop>, hit: Stop, albums: &[QueueAlbum]) -> Span {
        let anchor = self.anchor.filter(|&at| Some(at) == cursor).unwrap_or(hit);
        Span::extend(anchor, hit, albums)
    }
}

impl Visual {
    fn resolved(&self, albums: &[QueueAlbum]) -> std::borrow::Cow<'_, Marks> {
        let mut marks = std::borrow::Cow::Borrowed(&self.marks);
        if let Some(span) = self.span {
            marks.to_mut().commit(span, albums);
        }
        marks
    }

    fn commit(&mut self, albums: &[QueueAlbum]) {
        if let Some(span) = self.span.take() {
            self.marks.commit(span, albums);
        }
    }

    fn update_label(&mut self, albums: &[QueueAlbum]) {
        let mut tracks = self.marks.tracks;
        let mut headers = self.marks.headers;
        let mut singles = self.marks.items.len() - headers;
        if let Some(span) = self.span {
            for block in span.blocks() {
                if self.marks.items.contains(&Stop { block, row: None }) {
                    continue;
                }
                let rows = span.rows(block, albums[block].tracks.len());
                let overlap = self
                    .marks
                    .items
                    .range(Stop { block, row: Some(rows.start) }..Stop { block, row: Some(rows.end) })
                    .count();
                tracks += rows.len() - overlap;
                if span.anchor.row.is_some() {
                    singles += rows.len() - overlap;
                } else {
                    headers += 1;
                    singles -= overlap;
                }
            }
        }
        let count = if singles == 0 { headers } else { tracks };
        self.label = (count != 0).then(|| {
            let items = if singles == 0 { crate::format::albums(count) } else { crate::format::tracks(count) };
            let id = if self.span.is_some() { "ui-range" } else { "ui-selected" };
            honeyamp_i18n::format(id, &[("items", items.into())]).into()
        });
    }

    fn contains(&self, at: Stop) -> bool {
        self.marks.contains(at) || self.span.is_some_and(|span| span.contains(at.block, at.row))
    }

    fn contiguous(&self, albums: &[QueueAlbum]) -> Option<Span> {
        let marks = self.resolved(albums);
        let mut first = *marks.items.first()?;
        let mut last = *marks.items.last()?;
        if marks.headers == marks.items.len() {
            if last.block - first.block + 1 != marks.headers {
                return None;
            }
        } else {
            first.row.get_or_insert(0);
            last.row.get_or_insert(albums[last.block].tracks.len() - 1);
            let span = Span { anchor: first, end: last };
            let count: usize = span.blocks().map(|block| span.rows(block, albums[block].tracks.len()).len()).sum();
            if count != marks.tracks {
                return None;
            }
        }
        Some(Span { anchor: first, end: last })
    }

    pub(super) fn relocate(&mut self, old: &[QueueAlbum], new: &[QueueAlbum]) {
        self.reset_anchor();
        if let Some(span) = self.span {
            if let Some(moved) = span.relocate(old, new) {
                self.span = Some(moved);
            } else {
                // Inserting from search can split a live range. Freeze its old
                // membership before matching survivors by occurrence ID.
                self.commit(old);
            }
        }
        self.marks = self.marks.relocate(old, new);
        self.update_label(new);
        self.highlights.clear();
    }

    pub(super) fn pins(&self, block: usize) -> bool {
        self.span.is_some_and(|span| span.anchor.row.is_some() && span.blocks().contains(&block))
            || self.marks.rows(block).next().is_some()
    }

    pub(super) fn tick(&mut self) {
        self.painted_cursor = None;
        // Only keep animation state for rows seen on the last frame.
        self.highlights.retain(|_, (_, seen)| std::mem::take(seen));
    }

    fn reset_anchor(&mut self) {
        self.painted_cursor = None;
        self.pointer_mark = None;
    }

    pub(super) fn clear_pointer_mark(&mut self) {
        // Toggling a mark with v can leave the outline on the same row until the next paint.
        if self.pointer_mark.is_some() {
            self.reset_anchor();
        }
    }

    pub(super) fn paint_cursor(&mut self, block: usize, stop: usize) {
        self.painted_cursor = Some(Stop { block, row: Geometry::track_of(stop) });
    }

    pub(super) fn paint_mark(&mut self, block: usize, row: Option<usize>, area: Range<f32>, height: f32) {
        let at = Stop { block, row };
        if self.pointer_mark == Some(at) && area.start < height && area.end > 0.0 {
            self.painted_cursor = Some(at);
        }
    }

    fn press(&mut self, event: &MouseDownEvent, cursor: Option<Stop>) -> SelectionPress {
        // The window hides the outline on press. The next frame may arrive before the click.
        let anchor = self.painted_cursor.take().filter(|&at| event.modifiers.shift && Some(at) == cursor);
        SelectionPress { position: event.position, anchor }
    }

    fn remember_click(&mut self, end: Stop) {
        self.pointer_mark = self.marks.items.contains(&end).then_some(end);
    }

    fn highlight(&mut self, at: Stop, now: Time, clock: &Clock) -> Tween {
        let selected = self.contains(at) && (at.row.is_none() || !self.contains(Stop { row: None, ..at }));
        let target = f32::from(selected);
        let (fade, seen) = self.highlights.entry(at).or_insert((Tween::fixed(target), true));
        *seen = true;
        if clock.reduce_motion() {
            *fade = Tween::fixed(target);
        } else if fade.target() != target {
            *fade = clock.tween_at(now, fade.value(now), target, Motion { seconds: 0.11, ..Motion::FADE });
        }
        *fade
    }

    pub(super) fn alpha(&mut self, block: usize, row: Option<usize>, now: Time, window: &Window, cx: &App) -> f32 {
        let fade = self.highlight(Stop { block, row }, now, Clock::global(cx));
        if !fade.done(now) {
            crate::debug::animate(window, cx, "queue selection");
        }
        fade.value(now)
    }
}

impl QueueView {
    /// Whether there are marks or a live range.
    pub fn visual_active(&self) -> bool {
        self.extending_range() || !self.visual.marks.items.is_empty()
    }

    /// Whether moving the cursor extends an unfinished keyboard range.
    pub fn extending_range(&self) -> bool {
        self.visual.span.is_some()
    }

    fn visual_cursor(&self) -> Option<Stop> {
        if !self.keyboard_focus {
            return None;
        }
        let (block, stop) = self.cursor_stop()?;
        Some(Stop { block, row: Geometry::track_of(stop) })
    }

    fn keyboard_stop(&self) -> Option<Stop> {
        self.visual_cursor().or_else(|| {
            let (block, stop) = self.playing_stop().or_else(|| self.geometry.unflat(0))?;
            Some(Stop { block, row: Geometry::track_of(stop) })
        })
    }

    /// Toggle a single album or track. Navigation afterwards leaves the marks alone.
    pub fn toggle_visual(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(at) = self.keyboard_stop() else { return false };
        self.toggle_mark(at, cx);
        true
    }

    fn commit_range(&mut self, cx: &mut Context<Self>) {
        let Some(span) = self.visual.span else { return };
        self.visual.commit(&self.albums);
        // A header can absorb earlier track marks, and a track range can
        // overlap a marked album. Let these blocks fold again after commit.
        let now = Clock::global(cx).now();
        for block in span.blocks() {
            if !self.geometry.folded[block] && !self.visual.pins(block) {
                self.release_block(block, now);
            }
        }
        self.schedule_fold(cx);
    }

    fn toggle_mark(&mut self, at: Stop, cx: &mut Context<Self>) {
        self.commit_range(cx);
        let pinned = self.visual.pins(at.block);
        self.visual.marks.toggle(at, &self.albums);
        if pinned && !self.visual.pins(at.block) {
            self.release_block(at.block, Clock::global(cx).now());
        }
        self.focus_visual(at, cx);
    }

    /// Begin an additive range at the cursor or commit the current range.
    pub fn toggle_visual_range(&mut self, cx: &mut Context<Self>) -> bool {
        if let Some(span) = self.visual.span {
            self.commit_range(cx);
            self.focus_visual(span.end, cx);
        } else {
            let Some(at) = self.keyboard_stop() else { return false };
            self.select_span(Span { anchor: at, end: at }, false, cx);
        }
        true
    }

    /// Clear all marks and the range without moving the cursor.
    pub fn clear_visual(&mut self, cx: &mut Context<Self>) -> bool {
        self.visual.reset_anchor();
        if !self.visual_active() {
            return false;
        }
        let now = Clock::global(cx).now();
        let marks = std::mem::take(&mut self.visual.marks);
        for at in marks.items {
            if at.row.is_some() {
                self.release_block(at.block, now);
            }
        }
        if let Some(span) = self.visual.span.take()
            && span.anchor.row.is_some()
        {
            for block in span.blocks() {
                self.release_block(block, now);
            }
        }
        self.visual.label = None;
        self.schedule_fold(cx);
        cx.notify();
        true
    }

    /// Unique occurrence IDs in display order, including tracks in folded blocks.
    pub fn visual_entries(&self) -> Option<Vec<u64>> {
        self.visual_active().then(|| self.visual.resolved(&self.albums).entries(&self.albums).collect())
    }

    /// The earliest marked track as its block and row.
    pub fn visual_first(&self) -> Option<(u64, usize)> {
        let first = self
            .visual
            .span
            .map(|span| span.anchor.min(span.end))
            .into_iter()
            .chain(self.visual.marks.items.first().copied())
            .min()?;
        Some((self.albums[first.block].id, first.row.unwrap_or(0)))
    }

    /// Whether all marked occurrences form one uninterrupted run in the queue.
    pub fn visual_contiguous(&self) -> bool {
        self.visual.contiguous(&self.albums).is_some()
    }

    /// Move a contiguous selection by one song, or one block for album-only marks.
    pub fn visual_move(&self, down: bool) -> Option<QueueMove> {
        if !self.can_reorder() {
            return None;
        }
        self.visual.contiguous(&self.albums)?.movement(&self.albums, down)
    }

    /// Pin the moving occurrences before the list changes. The cursor may have
    /// wandered away from the marks while the listener was choosing tracks.
    pub fn move_visual(&mut self, movement: QueueMove, cx: &mut Context<Self>) {
        self.commit_range(cx);
        if let Some(first) = self.visual.marks.items.first().copied() {
            let at = self.visual_cursor().filter(|at| self.visual.marks.contains(*at)).unwrap_or(first);
            self.focus_visual(at, cx);
        }
        self.request_reorder(movement, cx);
    }

    /// Right-clicking a marked item acts on the entire selection.
    pub fn visual_contains(&self, target: QueueMenuTarget) -> bool {
        let (entry, row) = match target {
            QueueMenuTarget::Panel => return false,
            QueueMenuTarget::Album(entry) => (entry, None),
            QueueMenuTarget::Track { entry, track } => (entry, Some(track)),
        };
        self.visual_active() && self.position_of(entry).is_some_and(|block| self.visual.contains(Stop { block, row }))
    }

    pub(super) fn extend_visual(&mut self, delta: isize, cx: &mut Context<Self>) -> bool {
        let Some(mut span) = self.visual.span else { return false };
        span.end = span.end.step(&self.albums, delta);
        self.select_span(span, false, cx);
        true
    }

    fn release_block(&mut self, block: usize, now: Time) {
        if self.albums[block].whole {
            self.unfolded.insert(self.albums[block].id, now);
        }
    }

    fn select_span(&mut self, span: Span, commit: bool, cx: &mut Context<Self>) {
        let anchor = self.anchor();
        let expanding = span.end.row.is_some() && self.geometry.folded[span.blocks()].contains(&true);
        if expanding {
            self.capture(cx);
        }
        let now = Clock::global(cx).now();
        if let Some(old) = self.visual.span.replace(span)
            && old.anchor.row.is_some()
            && old.end.block != span.end.block
        {
            for block in old.blocks().filter(|&block| !span.blocks().contains(&block)) {
                if !self.visual.pins(block) {
                    self.release_block(block, now);
                }
            }
        }
        if commit {
            self.commit_range(cx);
        }
        if expanding {
            self.relayout(cx);
            self.restore_anchor(anchor);
        }
        self.focus_visual(span.end, cx);
    }

    fn focus_visual(&mut self, at: Stop, cx: &mut Context<Self>) {
        self.cancel_drag(cx);
        self.visual.update_label(&self.albums);
        if let Some(stop) = self.geometry.cursor_stop(at.block, at.row) {
            self.focus_stop(at.block, stop, cx);
        }
    }

    pub(super) fn press_selection(&mut self, event: &MouseDownEvent, window: &Window) {
        let cursor = self.visual_cursor().filter(|_| self.focus.is_focused(window));
        self.reorder.selection_press = Some(self.visual.press(event, cursor));
    }

    pub(super) fn visual_click(
        &mut self,
        entry: u64,
        row: Option<usize>,
        event: &ClickEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.reorder.dragged {
            return true;
        }
        let modifiers = mark_modifiers(event);
        if !modifiers.shift && !toggle_modifier(modifiers) {
            self.clear_visual(cx);
            return false;
        }
        // A scroll or queue edit can cancel the press before the row receives the click.
        let Some(press) = self.reorder.selection_press.take() else { return true };
        let Some(block) = self.position_of(entry) else { return true };
        let hit = Stop { block, row };
        let cursor = self.visual_cursor().filter(|_| self.focus.is_focused(window));
        let scroll = self.scroll;
        let height = self.geometry.total();
        window.focus(&self.focus, cx);
        let end = if modifiers.shift {
            let span = press.range(cursor, hit, &self.albums);
            self.commit_range(cx);
            self.select_span(span, true, cx);
            span.end
        } else {
            self.toggle_mark(hit, cx);
            hit
        };
        self.visual.remember_click(end);
        if self.geometry.total() == height {
            self.scroll = scroll;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::queue::tests::album;
    use gpui::Modifiers;

    #[test]
    fn labels_follow_each_disc_change_in_manual_order() {
        let mut block = album(&[1, 2, 3, 4, 5]);
        assert!(disc_lines(&block.tracks).is_empty());
        block.tracks[2].disc = 2;
        block.tracks[4].disc = 2;
        assert_eq!(disc_lines(&block.tracks), [(0, 0), (2, 3), (3, 5), (4, 7)]);
    }

    fn track(block: usize, row: usize) -> Stop {
        Stop { block, row: Some(row) }
    }

    fn header(block: usize) -> Stop {
        Stop { block, row: None }
    }

    fn shift_press() -> MouseDownEvent {
        MouseDownEvent { modifiers: Modifiers { shift: true, ..Default::default() }, ..Default::default() }
    }

    #[test]
    fn shift_click_keeps_the_outlined_occurrence_across_repaints() {
        let albums = [album(&[12, 4, 17]), album(&[21, 8, 3])];
        let start = track(0, 1);
        let end = track(1, 1);
        for frames in [0, 1, 10] {
            for marked in [false, true] {
                let mut visual = Visual::default();
                visual.paint_cursor(0, 2);
                if marked {
                    visual.marks.toggle(start, &albums);
                    visual.clear_pointer_mark();
                }
                let press = visual.press(&shift_press(), Some(start));
                for _ in 0..frames {
                    visual.tick();
                }
                let span = press.range(Some(start), end, &albums);
                visual.marks.commit(span, &albums);
                assert_eq!(visual.marks.entries(&albums).collect::<Vec<_>>(), [4, 17, 21, 8]);
            }
        }
    }

    #[test]
    fn a_visible_pointer_mark_starts_the_next_range_without_an_outline() {
        let albums = [album(&[1, 2, 3, 4, 5, 6, 7])];
        let start = track(0, 4);
        let end = track(0, 1);
        for toggle in [false, true] {
            let mut visual = Visual::default();
            visual.marks.toggle(track(0, 6), &albums);
            if toggle {
                visual.marks.toggle(start, &albums);
            } else {
                let first = visual.press(&shift_press(), None).range(None, start, &albums);
                visual.marks.commit(first, &albums);
            }
            visual.remember_click(start);
            visual.tick();
            visual.paint_mark(0, start.row, 10.0..35.0, 200.0);
            let press = visual.press(&shift_press(), Some(start));
            visual.tick();
            visual.marks.commit(press.range(Some(start), end, &albums), &albums);
            assert_eq!(visual.marks.entries(&albums).collect::<Vec<_>>(), [2, 3, 4, 5, 7]);
        }
    }

    #[test]
    fn only_a_visible_header_can_anchor_a_block_range() {
        let albums = [album(&[1, 2]), album(&[3, 4]), album(&[5, 6])];
        let mut visual = Visual::default();
        let start = header(0);
        let hit = track(1, 0);
        visual.marks.toggle(start, &albums);
        visual.remember_click(start);
        for area in [-70.0..0.0, 100.0..170.0] {
            visual.tick();
            visual.paint_mark(0, None, area, 100.0);
            let press = visual.press(&shift_press(), Some(start));
            assert_eq!(press.range(Some(start), hit, &albums).anchor, hit);
        }
        visual.paint_mark(0, None, -10.0..60.0, 100.0);
        let press = visual.press(&shift_press(), Some(start));
        visual.tick();
        let span = press.range(Some(start), hit, &albums);
        assert_eq!(span.end, header(1));
        assert_eq!(span.entries(&albums).collect::<Vec<_>>(), [1, 2, 3, 4]);
    }

    #[test]
    fn a_hidden_moved_or_unmarked_cursor_cannot_start_a_range() {
        let albums = [album(&[1, 2, 3, 4])];
        let mut visual = Visual::default();
        let start = track(0, 1);
        let hit = track(0, 3);
        visual.paint_cursor(0, 2);
        visual.tick();
        let hidden = visual.press(&shift_press(), Some(start));
        assert_eq!(hidden.range(Some(start), hit, &albums).anchor, hit);
        visual.paint_cursor(0, 2);
        let press = visual.press(&shift_press(), Some(start));
        assert_eq!(press.range(None, hit, &albums).anchor, hit);
        assert_eq!(press.range(Some(track(0, 2)), hit, &albums).anchor, hit);
        visual.marks.toggle(start, &albums);
        visual.paint_mark(0, start.row, 20.0..45.0, 100.0);
        assert!(visual.press(&shift_press(), Some(start)).anchor.is_none());
        visual.remember_click(start);
        visual.marks.toggle(start, &albums);
        visual.remember_click(start);
        visual.paint_mark(0, start.row, 20.0..45.0, 100.0);
        assert!(visual.press(&shift_press(), Some(start)).anchor.is_none());
    }

    #[test]
    fn a_queue_edit_cancels_the_press_before_another_copy_takes_the_same_row() {
        let old = [album(&[1, 2, 3, 4])];
        let new = [album(&[1, 3, 2, 4])];
        let mut visual = Visual::default();
        let mut reorder = reorder::Reorder::default();
        let start = track(0, 1);
        visual.marks.toggle(start, &old);
        visual.remember_click(start);
        visual.paint_mark(0, start.row, 10.0..35.0, 200.0);
        reorder.selection_press = Some(visual.press(&shift_press(), Some(start)));
        reorder.begin_frame(0.0);
        assert_eq!(reorder.selection_press.unwrap().anchor, Some(start));

        visual.relocate(&old, &new);
        reorder.cancel();
        assert!(reorder.selection_press.is_none());
        assert_eq!(visual.marks.entries(&new).collect::<Vec<_>>(), [2]);
        visual.paint_mark(0, start.row, 10.0..35.0, 200.0);
        assert!(visual.press(&shift_press(), Some(start)).anchor.is_none());
    }

    #[test]
    fn appending_after_an_automatic_fold_keeps_the_track_in_the_second_copy() {
        let old = [album(&[1, 2]), album(&[3, 4])];
        let new = [album(&[1, 2]), album(&[3, 4]), album(&[5, 6])];
        let folded = Geometry::new(vec![Block { tracks: 2, folded: true }, Block { tracks: 2, folded: true }]);
        let mut cursor = Some((3, Some(1)));
        assert_eq!(folded.cursor_stop(1, Some(1)), Some(0));
        assert_eq!(folded.relocate_cursor(&mut cursor, 1, &old, &new), None);
        assert_eq!(cursor, Some((3, Some(1))));

        // A manual fold explicitly puts the cursor on the header.
        cursor = Some((3, None));
        assert_eq!(folded.relocate_cursor(&mut cursor, 1, &old, &new), None);
        assert_eq!(cursor, Some((3, None)));
    }

    #[test]
    fn deleting_across_albums_lands_on_the_first_survivor_in_either_direction() {
        let old = [album(&[1, 2, 3, 4, 5, 6]), album(&[7, 8, 9, 10]), album(&[11]), album(&[12]), album(&[13])];
        let new = [album(&[1, 2]), album(&[9, 10]), album(&[11]), album(&[12]), album(&[13])];
        for cursor in [track(0, 2), track(1, 1)] {
            assert_eq!(cursor.landing(&old, &new), Some(track(1, 0)));
        }
        assert_eq!(track(1, 3).landing(&old, &new), Some(track(1, 1)));
        assert_eq!(track(1, 1).landing(&old, &new[..1]), Some(track(0, 1)));
        assert_eq!(header(1).landing(&old, &new[2..]), Some(header(0)));
        assert_eq!(header(4).landing(&old, &new[..2]), Some(header(1)));
        assert_eq!(track(0, 0).landing(&old, &[]), None);
    }

    #[test]
    fn header_anchor_skips_tracks_even_when_the_pointer_lands_on_one() {
        let albums = [album(&[1, 2]), album(&[3, 4, 5]), album(&[6]), album(&[7, 8])];
        let span = Span::extend(header(2), track(1, 1), &albums);
        assert_eq!(span.end, header(1));
        assert_eq!(span.end.step(&albums, 1), header(2));
        assert_eq!(span.end.step(&albums, isize::MIN), header(0));
        assert_eq!(span.end.step(&albums, isize::MAX), header(3));
        let mut visual = Visual { span: Some(span), ..Default::default() };
        visual.update_label(&albums);
        assert_eq!(visual.label.as_deref(), Some("Range · 2 albums selected"));
        assert!(span.contains(1, Some(2)));
        assert!(span.contains(2, None));
        assert!(!span.contains(3, None));
        assert_eq!(span.movement(&albums, true), Some(QueueMove { entries: vec![3, 4, 5, 6], anchor: 8, after: true }));
        assert_eq!(span.movement(&albums, false).unwrap().anchor, 1);
    }

    #[test]
    fn track_steps_cross_folded_blocks_in_both_directions_and_pin_the_range() {
        let albums = [album(&[1, 2]), album(&[3]), album(&[4, 5, 6]), album(&[7])];
        let anchor = track(2, 1);
        assert_eq!(anchor.step(&albums, -2), track(1, 0));
        assert_eq!(anchor.step(&albums, isize::MIN), track(0, 0));
        assert_eq!(anchor.step(&albums, isize::MAX), track(3, 0));
        assert_eq!(track(0, 1).step(&albums, 3), anchor);
        let span = Span::extend(anchor, anchor.step(&albums, -3), &albums);
        assert_eq!(span.entries(&albums).collect::<Vec<_>>(), [2, 3, 4, 5]);
        assert!(!span.contains(0, Some(0)));
        assert!(span.contains(1, Some(0)));
        assert!(!span.contains(1, None));
        assert!(!span.contains(2, Some(2)));
        let mut visual = Visual { span: Some(span), ..Default::default() };
        visual.update_label(&albums);
        assert_eq!(visual.label.as_deref(), Some("Range · 4 tracks selected"));
        assert!(visual.pins(0) && visual.pins(1) && visual.pins(2) && !visual.pins(3));
        assert!(!Block::for_cursor(1, true, visual.pins(1), None).folded);
        assert_eq!(span.movement(&albums, true), Some(QueueMove { entries: vec![2, 3, 4, 5], anchor: 6, after: true }));
        assert_eq!(span.movement(&albums, false).unwrap().anchor, 1);
    }

    #[test]
    fn regrouping_keeps_exact_occurrences_or_cancels_the_range() {
        let albums = [album(&[1, 2]), album(&[3, 4])];
        let span = Span::extend(track(1, 1), track(0, 1), &albums);
        let merged = [album(&[2, 3, 4, 5])];
        let moved = span.relocate(&albums, &merged).unwrap();
        assert_eq!((moved.anchor, moved.end), (track(0, 2), track(0, 0)));
        assert_eq!(moved.entries(&merged).collect::<Vec<_>>(), [2, 3, 4]);
        assert!(span.relocate(&albums, &[album(&[1, 2, 4])]).is_none());
        assert!(span.relocate(&albums, &[album(&[2, 8, 3, 4])]).is_none());
        assert!(span.relocate(&albums, &[album(&[1, 2, 3, 8])]).is_none());
    }

    #[test]
    fn inserting_from_search_preserves_the_original_songs_as_separate_marks() {
        let old = [album(&[1, 2, 3]), album(&[4, 5])];
        let inserted = [album(&[1]), album(&[6, 7]), album(&[2, 3]), album(&[4, 5])];
        for (start, end) in [(track(0, 0), track(0, 2)), (track(0, 2), track(0, 0)), (header(0), header(0))] {
            let mut visual = Visual { span: Some(Span::extend(start, end, &old)), ..Default::default() };
            visual.marks.toggle(track(1, 1), &old);
            visual.relocate(&old, &inserted);
            assert!(visual.span.is_none());
            assert_eq!(visual.label.as_deref(), Some("4 tracks selected"));
            assert_eq!(visual.marks.entries(&inserted).collect::<Vec<_>>(), [1, 2, 3, 5]);
            assert!(visual.contiguous(&inserted).is_none());
        }
    }

    #[test]
    fn unrelated_edits_keep_the_range_live_and_losing_an_endpoint_keeps_its_survivors() {
        let old = [album(&[1, 2, 3])];
        let appended = [album(&[1, 2, 3]), album(&[4, 5])];
        let mut visual = Visual { span: Some(Span::extend(track(0, 1), track(0, 2), &old)), ..Default::default() };
        visual.relocate(&old, &appended);
        assert!(visual.span.is_some());
        let shorter = [album(&[1, 3]), album(&[4, 5])];
        visual.relocate(&appended, &shorter);
        assert!(visual.span.is_none());
        assert_eq!(visual.marks.entries(&shorter).collect::<Vec<_>>(), [3]);
        visual.relocate(&shorter, &[album(&[6, 7])]);
        assert!(visual.label.is_none());
    }

    #[test]
    fn additive_range_restores_marks_on_reversal_and_deduplicates_on_commit() {
        let albums = [album(&[1, 2, 3]), album(&[4, 5]), album(&[6])];
        let mut visual = Visual::default();
        visual.marks.toggle(track(1, 1), &albums);
        visual.marks.toggle(track(0, 0), &albums);
        assert_eq!(visual.marks.entries(&albums).collect::<Vec<_>>(), [1, 5]);
        assert!(visual.contiguous(&albums).is_none());
        visual.span = Some(Span::extend(track(0, 1), track(1, 1), &albums));
        visual.update_label(&albums);
        assert_eq!(visual.label.as_deref(), Some("Range · 5 tracks selected"));
        assert_eq!(visual.contiguous(&albums).unwrap().movement(&albums, true).unwrap().anchor, 6);
        visual.span.as_mut().unwrap().end = track(0, 2);
        assert_eq!(visual.resolved(&albums).entries(&albums).collect::<Vec<_>>(), [1, 2, 3, 5]);
        assert!(visual.contiguous(&albums).is_none());
        visual.span.as_mut().unwrap().end = track(1, 1);
        visual.commit(&albums);
        assert!(visual.span.is_none());
        visual.update_label(&albums);
        assert_eq!(visual.label.as_deref(), Some("5 tracks selected"));
        assert_eq!(visual.marks.entries(&albums).collect::<Vec<_>>(), [1, 2, 3, 4, 5]);
        visual.marks.toggle(track(0, 1), &albums);
        assert_eq!(visual.marks.entries(&albums).collect::<Vec<_>>(), [1, 3, 4, 5]);
    }

    #[test]
    fn album_marks_absorb_rows_and_unmarking_a_song_keeps_the_rest() {
        let albums = [album(&[1, 2, 3]), album(&[4, 5]), album(&[6, 7])];
        let mut visual = Visual::default();
        visual.marks.toggle(track(0, 1), &albums);
        visual.span = Some(Span::extend(header(1), track(0, 2), &albums));
        visual.update_label(&albums);
        assert_eq!(visual.label.as_deref(), Some("Range · 2 albums selected"));
        visual.commit(&albums);
        assert_eq!(visual.marks.entries(&albums).collect::<Vec<_>>(), [1, 2, 3, 4, 5]);
        assert_eq!(visual.contiguous(&albums).unwrap().movement(&albums, true).unwrap().anchor, 7);
        visual.marks.toggle(track(0, 0), &albums);
        visual.update_label(&albums);
        assert_eq!(visual.label.as_deref(), Some("4 tracks selected"));
        assert!(visual.pins(0));
        assert_eq!(visual.contiguous(&albums).unwrap().movement(&albums, true).unwrap().anchor, 6);
        let regrouped = [album(&[8, 2]), album(&[3]), album(&[4, 5]), album(&[6, 7])];
        visual.relocate(&albums, &regrouped);
        assert_eq!(visual.marks.entries(&regrouped).collect::<Vec<_>>(), [2, 3, 4, 5]);
        assert!(visual.contains(header(2)));
        assert!(visual.pins(1));
    }

    #[test]
    fn pointer_toggle_uses_the_platform_copy_modifier() {
        assert_eq!(toggle_modifier(Modifiers { platform: true, ..Default::default() }), cfg!(target_os = "macos"));
        assert_eq!(toggle_modifier(Modifiers { control: true, ..Default::default() }), !cfg!(target_os = "macos"));
    }

    #[test]
    fn reversing_a_range_preserves_opacity_and_reduced_motion_is_immediate() {
        let albums = [album(&[1, 2])];
        let span = Span::extend(track(0, 1), track(0, 0), &albums);
        let mut visual = Visual::default();
        let mut clock = Clock::new();
        let at = track(0, 0);
        visual.highlight(at, Time(0.0), &clock);
        visual.span = Some(span);
        let first = visual.highlight(at, Time(0.0), &clock);
        let turn = Time(0.03);
        let alpha = first.value(turn);
        assert!(alpha > 0.0 && alpha < 1.0);
        visual.span = None;
        assert_eq!(visual.highlight(at, turn, &clock).value(turn), alpha);
        clock.set_reduce_motion(true);
        visual.span = Some(span);
        assert_eq!(visual.highlight(at, turn, &clock).value(turn), 1.0);
        assert_eq!(visual.highlight(header(0), turn, &clock).value(turn), 0.0);
    }
}
