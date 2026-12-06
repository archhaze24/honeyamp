//! The state of the album grid and everything that changes it, apart from GPUI:
//! which albums there are, which is selected, open, scrolled to and has its cover.
//!
//! The view in the parent module draws this state and turns input into calls. Every
//! call takes the clock and the moment it happens at, so that the behaviour can be
//! tested frame by frame, and leaves what the owner should hear about in an event
//! queue that the view empties.

use std::{collections::HashMap, ops::Range, sync::Arc};

use gpui::{RenderImage, ScrollDelta};

use super::{
    AlbumKey, GridAlbum, GridEvent, GridStep,
    layout::{self, GridLayout, GridMetrics, PanelSlot},
    panel::{self, AlbumDetails, PanelGeometry, PanelLine},
};
use crate::{
    motion::{Clock, Motion, Spring, Time, Tween, lerp},
    tint::CoverColors,
};

/// Rows beyond the viewport that count as nearby.
const NEARBY_ROWS: usize = 2;
/// Distance scrolled per wheel line.
const WHEEL_LINE: f32 = 44.0;

pub(super) struct Cover {
    pub image: Arc<RenderImage>,
    /// When the cover arrived: it fades in from then.
    pub since: Time,
}

/// The scroll offset is driven by a spring while the user moves around, and by a
/// tween while a panel opens or closes, so that it runs in step with the panel.
pub(super) enum ScrollMotion {
    Spring(Spring),
    Tween(Tween),
}

impl ScrollMotion {
    pub fn value(&self, now: Time) -> f32 {
        match self {
            ScrollMotion::Spring(spring) => spring.value(now),
            ScrollMotion::Tween(tween) => tween.value(now),
        }
    }

    pub fn target(&self) -> f32 {
        match self {
            ScrollMotion::Spring(spring) => spring.target(),
            ScrollMotion::Tween(tween) => tween.target(),
        }
    }

    pub fn moving(&self, now: Time) -> bool {
        match self {
            ScrollMotion::Spring(spring) => !spring.settled(now),
            ScrollMotion::Tween(tween) => !tween.done(now),
        }
    }
}

/// The panel of an open or closing album.
pub(super) struct Panel {
    pub key: AlbumKey,
    /// The album's index in the grid.
    pub album: usize,
    pub details: AlbumDetails,
    pub lines: Vec<PanelLine>,
    /// Height the panel had when its current animation started.
    pub from_height: f32,
    /// Progress from `from_height` to the panel's full height, or to zero when closing.
    pub progress: Tween,
    pub closing: bool,
    /// When the current content was put in: its lines appear one after the other.
    pub shown_at: Time,
    /// The track under the keyboard cursor, an index into the tracks.
    pub cursor: usize,
}

impl Panel {
    /// The room the panel takes: now, and when its animation has finished.
    pub fn heights(&self, now: Time, width: f32, row_gap: f32) -> (f32, f32) {
        let rest = if self.closing { 0.0 } else { PanelGeometry::new(width, self.lines.len()).height + row_gap };
        (lerp(self.from_height, rest, self.progress.value(now)), rest)
    }
}

/// What a frame needs from the model once it has been brought up to date.
pub(super) struct Prepared {
    pub layout: GridLayout,
    pub scroll: f32,
    pub visible: Range<usize>,
    /// Whether scrolling, the ring, a reflow or a panel is still moving.
    pub moving: bool,
}

pub(super) struct Model {
    pub albums: Vec<GridAlbum>,
    /// Where each key is in `albums`.
    index: HashMap<AlbumKey, usize>,
    pub metrics: GridMetrics,

    pub selected: usize,
    pub playing: Option<AlbumKey>,
    pub covers: HashMap<AlbumKey, Cover>,
    pub large_cover: Option<(AlbumKey, Arc<RenderImage>)>,

    pub scroll: ScrollMotion,
    /// Offset of the selection ring from the selected cell; it springs to zero.
    pub ring: (Spring, Spring),
    /// At most one panel per row: the open one, and the ones closing elsewhere.
    pub panels: Vec<Panel>,
    /// Content fades in after the column count changed.
    pub reflow: Tween,

    /// Viewport size and column count of the last frame.
    pub viewport: (f32, f32),
    pub cols: usize,
    /// Whether the selection still has to be brought into view (at startup and after
    /// a programmatic selection before the first layout).
    reveal_pending: bool,
    /// Whether the selected row was on screen in the last frame.
    selection_on_screen: bool,
    /// Whether the keyboard cursor is in the track list of the open album rather than
    /// on the selected cover.
    in_tracks: bool,
    /// The visible and nearby albums last reported.
    ranges: Option<(Range<usize>, Range<usize>)>,
    events: Vec<GridEvent>,
}

/// Where each key is; of albums that share a key the first one counts.
fn key_index(albums: &[GridAlbum]) -> HashMap<AlbumKey, usize> {
    let mut index = HashMap::with_capacity(albums.len());
    for (position, album) in albums.iter().enumerate() {
        index.entry(album.key).or_insert(position);
    }
    index
}

impl Model {
    pub fn new(albums: Vec<GridAlbum>) -> Self {
        Self {
            index: key_index(&albums),
            albums,
            metrics: GridMetrics::default(),
            selected: 0,
            playing: None,
            covers: HashMap::new(),
            large_cover: None,
            scroll: ScrollMotion::Spring(Spring::rest(0.0)),
            ring: (Spring::rest(0.0), Spring::rest(0.0)),
            panels: Vec::new(),
            reflow: Tween::fixed(1.0),
            viewport: (0.0, 0.0),
            cols: 0,
            reveal_pending: true,
            selection_on_screen: false,
            in_tracks: false,
            ranges: None,
            events: Vec::new(),
        }
    }

    /// The events gathered since the last call.
    pub fn take_events(&mut self) -> Vec<GridEvent> {
        std::mem::take(&mut self.events)
    }

    pub fn index_of(&self, key: AlbumKey) -> Option<usize> {
        self.index.get(&key).copied()
    }

    pub fn key_at(&self, index: usize) -> Option<AlbumKey> {
        self.albums.get(index).map(|album| album.key)
    }

    pub fn selected_key(&self) -> Option<AlbumKey> {
        self.key_at(self.selected)
    }

    pub fn open_album(&self) -> Option<AlbumKey> {
        self.panels.iter().find(|panel| !panel.closing).map(|panel| panel.key)
    }

    /// The place of the first album on screen in the last frame.
    pub fn first_visible(&self) -> usize {
        self.ranges.as_ref().map_or(0, |(visible, _)| visible.start)
    }

    fn open_index(&self) -> Option<usize> {
        self.panels.iter().find(|panel| !panel.closing).map(|panel| panel.album)
    }

    // ---- data -----------------------------------------------------------------------

    /// Replaces the albums. What belongs to albums that are still there stays: the
    /// selection, the open panel, the covers, and the place on screen of the
    /// selection (or, when it is not on screen, of the first visible album). An open
    /// album that is gone is closed.
    pub fn set_albums(&mut self, albums: Vec<GridAlbum>, now: Time) {
        // The same albums in the same order with new titles or colours: nothing moves,
        // not even a scroll that is under way.
        let same_order =
            self.albums.len() == albums.len() && self.albums.iter().zip(&albums).all(|(old, new)| old.key == new.key);
        if same_order {
            self.albums = albums;
            return;
        }
        let anchor = self.anchor(now);
        let selected_key = self.selected_key();
        self.albums = albums;
        self.index = key_index(&self.albums);

        let index = &self.index;
        self.covers.retain(|key, _| index.contains_key(key));
        if self.large_cover.as_ref().is_some_and(|(key, _)| !index.contains_key(key)) {
            self.large_cover = None;
        }
        // Closing panels simply go; the open one follows its album or closes.
        self.panels.retain(|panel| !panel.closing);
        let mut closed = Vec::new();
        self.panels.retain_mut(|panel| match index.get(&panel.key) {
            Some(&album) => {
                panel.album = album;
                true
            }
            None => {
                closed.push(panel.key);
                false
            }
        });
        self.events.extend(closed.into_iter().map(GridEvent::Closed));

        let kept = selected_key.and_then(|key| self.index_of(key));
        self.selected = kept.unwrap_or_else(|| self.selected.min(self.albums.len().saturating_sub(1)));
        let new_key = self.selected_key();
        if let Some(key) = new_key
            && new_key != selected_key
        {
            self.events.push(GridEvent::Selected(key));
        }

        self.ring = (Spring::rest(0.0), Spring::rest(0.0));
        self.ranges = None;
        let anchored = anchor.and_then(|(key, offset)| Some((self.index_of(key)?, offset)));
        match (self.layout(now), anchored) {
            (Some(layout), Some((album, offset))) => {
                let goal = layout.row_top(layout.row_of(album), false) - offset;
                self.scroll = ScrollMotion::Spring(Spring::rest(goal.clamp(0.0, layout.max_scroll(false))));
            }
            (Some(layout), None) => {
                let goal = self.scroll.value(now).clamp(0.0, layout.max_scroll(false));
                self.scroll = ScrollMotion::Spring(Spring::rest(goal));
                self.reveal_pending |= kept.is_none();
            }
            (None, _) => self.reveal_pending = true,
        }
    }

    /// The album whose place on screen a change of albums keeps, with the distance
    /// of its row from the top of the viewport.
    fn anchor(&self, now: Time) -> Option<(AlbumKey, f32)> {
        let layout = self.layout(now)?;
        let last = self.albums.len().checked_sub(1)?;
        let scroll = self.scroll.value(now).clamp(0.0, layout.max_scroll(false));
        let visible = layout.visible_rows(scroll);
        let album = if visible.contains(&layout.row_of(self.selected)) {
            self.selected
        } else {
            layout.albums_in(visible).start.min(last)
        };
        Some((self.albums[album].key, layout.row_top(layout.row_of(album), false) - scroll))
    }

    pub fn set_metrics(&mut self, metrics: GridMetrics) {
        self.metrics = metrics;
    }

    pub fn set_playing(&mut self, key: Option<AlbumKey>) -> bool {
        let changed = self.playing != key;
        self.playing = key;
        changed
    }

    pub fn set_playing_track(&mut self, key: AlbumKey, track: Option<usize>) -> bool {
        let mut changed = false;
        for panel in self.panels.iter_mut().filter(|panel| panel.key == key) {
            changed |= panel.details.playing != track;
            panel.details.playing = track;
        }
        changed
    }

    pub fn set_colors(&mut self, key: AlbumKey, colors: CoverColors) -> bool {
        let Some(index) = self.index_of(key) else { return false };
        let album = &mut self.albums[index];
        let changed = album.colors != colors;
        album.colors = colors;
        changed
    }

    /// Gives an album its cover. The same image again changes nothing; a new one
    /// replaces the old, which is freed once nothing else holds it.
    pub fn set_cover(&mut self, key: AlbumKey, image: Arc<RenderImage>, now: Time) -> bool {
        if self.index_of(key).is_none() {
            return false;
        }
        if self.covers.get(&key).is_some_and(|cover| Arc::ptr_eq(&cover.image, &image)) {
            return false;
        }
        self.covers.insert(key, Cover { image, since: now });
        true
    }

    pub fn release_cover(&mut self, key: AlbumKey) -> bool {
        self.covers.remove(&key).is_some()
    }

    pub fn set_large_cover(&mut self, key: AlbumKey, image: Arc<RenderImage>) -> bool {
        if self.index_of(key).is_none() {
            return false;
        }
        self.large_cover = Some((key, image));
        true
    }

    // ---- selection and scrolling ---------------------------------------------------

    /// Selects an album and brings it into view.
    pub fn select(&mut self, album: usize, clock: &Clock, now: Time) -> bool {
        let Some(last) = self.albums.len().checked_sub(1) else { return false };
        let album = album.min(last);
        if album == self.selected {
            return false;
        }
        if let Some(layout) = self.layout(now) {
            // Send the ring after the selection: put it back where it was and let it
            // travel. A jump across more than a screen is not worth watching.
            let (old_x, old_y) =
                (layout.column_left(self.selected % layout.cols), layout.row_top(layout.row_of(self.selected), false));
            let (new_x, new_y) = (layout.column_left(album % layout.cols), layout.row_top(layout.row_of(album), false));
            if clock.reduce_motion() || (old_y - new_y).abs() > layout.height {
                self.ring.0.snap(0.0);
                self.ring.1.snap(0.0);
            } else {
                self.ring.0.displace(now, old_x - new_x, Spring::RING);
                self.ring.1.displace(now, old_y - new_y, Spring::RING);
            }
            self.selected = album;
            if let Some(goal) = layout.scroll_to_reveal(layout.row_of(album), self.scroll.target()) {
                self.spring_scroll_to(goal, clock, now);
            }
        } else {
            self.selected = album;
            self.reveal_pending = true;
        }
        self.events.push(GridEvent::Selected(self.albums[album].key));
        true
    }

    /// Scrolls so that the row of an album is at the top, without selecting it.
    pub fn scroll_to(&mut self, album: usize, clock: &Clock, now: Time) -> bool {
        let Some(layout) = self.layout(now) else { return false };
        let row = layout.row_of(album.min(self.albums.len().saturating_sub(1)));
        let goal = (layout.row_top(row, true) - self.metrics.pad_top).clamp(0.0, layout.max_scroll(true));
        self.spring_scroll_to(goal, clock, now);
        true
    }

    pub fn scroll_by(&mut self, delta: ScrollDelta, clock: &Clock, now: Time) -> bool {
        let Some(layout) = self.layout(now) else { return false };
        let max = layout.max_scroll(true);
        match delta {
            // Trackpads report pixels, with the system's own momentum: follow them 1:1.
            ScrollDelta::Pixels(delta) => {
                let goal = (self.scroll.value(now) - f32::from(delta.y)).clamp(0.0, max);
                self.scroll = ScrollMotion::Spring(Spring::rest(goal));
            }
            // Wheel notches are coarse: glide to the new position.
            ScrollDelta::Lines(delta) => {
                let goal = (self.scroll.target() - delta.y * WHEEL_LINE).clamp(0.0, max);
                self.spring_scroll_to(goal, clock, now);
            }
        }
        true
    }

    pub fn move_by_rows(&mut self, rows: isize, clock: &Clock, now: Time) -> bool {
        layout::move_rows(self.selected, rows, self.cols, self.albums.len())
            .is_some_and(|target| self.select(target, clock, now))
    }

    pub fn half_page(&self) -> isize {
        (self.page() / 2).max(1)
    }

    /// The rows a page moves: as many as fit the viewport.
    pub fn page(&self) -> isize {
        let pitch = self.layout(Time(0.0)).map_or(1.0, |layout| layout.row_pitch());
        ((self.viewport.1 / pitch).floor() as isize).max(1)
    }

    // ---- the track cursor of the open album ------------------------------------------

    fn open_panel(&self) -> Option<&Panel> {
        self.panels.iter().find(|panel| !panel.closing)
    }

    /// The open album and the track under the cursor, if the album has tracks.
    pub fn track_cursor(&self) -> Option<(AlbumKey, usize)> {
        let panel = self.open_panel()?;
        (!panel.details.tracks.is_empty()).then_some((panel.key, panel.cursor))
    }

    /// Half the track lines that fit the viewport, for paging through a long album.
    pub fn half_track_page(&self) -> isize {
        ((self.viewport.1 / panel::LINE / 2.0).floor() as isize).max(1)
    }

    /// Moves the cursor of the open album by `delta` tracks, stopping at the first
    /// and the last, and scrolls it into view.
    pub fn move_track_cursor(&mut self, delta: isize, clock: &Clock, now: Time) -> bool {
        let Some(panel) = self.panels.iter_mut().find(|panel| !panel.closing) else { return false };
        let Some(last) = panel.details.tracks.len().checked_sub(1) else { return false };
        let target = (panel.cursor as isize).saturating_add(delta).clamp(0, last as isize) as usize;
        if target == panel.cursor {
            return false;
        }
        panel.cursor = target;
        self.reveal_track_cursor(clock, now);
        true
    }

    /// Scrolls so that the cursor line of the open album is in view, with a line of
    /// room around it.
    fn reveal_track_cursor(&mut self, clock: &Clock, now: Time) {
        let (Some(layout), Some(panel)) = (self.layout(now), self.open_panel()) else { return };
        let geometry = PanelGeometry::new(self.panel_width(), panel.lines.len());
        let Some(line) = panel.lines.iter().position(|line| *line == PanelLine::Track(panel.cursor)) else { return };
        let row = line % geometry.rows.max(1);
        let top = layout.panel_top(layout.row_of(panel.album), true) + geometry.list_top() + row as f32 * panel::LINE;
        let (current, clear) = (self.scroll.target(), layout.clear_height());
        let goal = if top - panel::LINE < current {
            top - panel::LINE
        } else if top + 2.0 * panel::LINE > current + clear {
            top + 2.0 * panel::LINE - clear
        } else {
            return;
        };
        self.spring_scroll_to(goal.clamp(0.0, layout.max_scroll(true)), clock, now);
    }

    // ---- moving the cursor in space ------------------------------------------------

    /// Whether the keyboard cursor is in the track list of the open album.
    pub fn in_tracks(&self) -> bool {
        self.in_tracks && self.track_cursor().is_some()
    }

    /// Moves the keyboard cursor one step, across the covers and into and out of the
    /// open album's track list as they lie on screen. Returns whether it moved:
    /// `false` means it stands at the edge of the grid in that direction.
    pub fn step(&mut self, step: GridStep, clock: &Clock, now: Time) -> bool {
        match step {
            GridStep::Down => self.step_down(clock, now),
            GridStep::Up => self.step_up(clock, now),
            GridStep::Left => self.step_sideways(-1, clock, now),
            GridStep::Right => self.step_sideways(1, clock, now),
        }
    }

    /// The open album's place, track count and playing track, if it has tracks.
    fn open_tracks(&self) -> Option<(usize, usize, Option<usize>)> {
        let panel = self.open_panel()?;
        let count = panel.details.tracks.len();
        (count > 0).then_some((panel.album, count, panel.details.playing))
    }

    /// Puts the cursor in the open album's track list, on `track`.
    fn enter_tracks(&mut self, track: usize, clock: &Clock, now: Time) -> bool {
        let Some(panel) = self.panels.iter_mut().find(|panel| !panel.closing) else { return false };
        panel.cursor = track.min(panel.details.tracks.len().saturating_sub(1));
        self.in_tracks = true;
        self.reveal_track_cursor(clock, now);
        true
    }

    /// Takes the cursor out of the track list, back to the selected cover.
    fn leave_tracks(&mut self, clock: &Clock, now: Time) {
        self.in_tracks = false;
        if let Some(layout) = self.layout(now)
            && let Some(goal) = layout.scroll_to_reveal(layout.row_of(self.selected), self.scroll.target())
        {
            self.spring_scroll_to(goal, clock, now);
        }
    }

    fn step_down(&mut self, clock: &Clock, now: Time) -> bool {
        let cols = self.cols.max(1);
        let open = self.open_tracks();
        if self.in_tracks() {
            let Some((album, count, _)) = open else { return false };
            let cursor = self.track_cursor().map_or(0, |(_, cursor)| cursor);
            if cursor + 1 < count {
                return self.move_track_cursor(1, clock, now);
            }
            // From the last track to the cover below the selected one.
            let below = (album / cols + 1) * cols;
            if below >= self.albums.len() {
                return false;
            }
            self.in_tracks = false;
            let target = (below + self.selected % cols).min(self.albums.len() - 1);
            self.select(target, clock, now);
            return true;
        }
        match open {
            // From the open album's row into its tracks: the playing one, or the first.
            Some((album, _, playing)) if self.selected / cols == album / cols => {
                self.enter_tracks(playing.unwrap_or(0), clock, now)
            }
            _ => self.move_by_rows(1, clock, now),
        }
    }

    fn step_up(&mut self, clock: &Clock, now: Time) -> bool {
        let cols = self.cols.max(1);
        let open = self.open_tracks();
        if self.in_tracks() {
            let cursor = self.track_cursor().map_or(0, |(_, cursor)| cursor);
            if cursor > 0 {
                return self.move_track_cursor(-1, clock, now);
            }
            self.leave_tracks(clock, now);
            return true;
        }
        match open {
            // From the row below the open album into its last track.
            Some((album, count, _)) if self.selected / cols == album / cols + 1 => {
                self.enter_tracks(count - 1, clock, now)
            }
            _ => self.move_by_rows(-1, clock, now),
        }
    }

    /// One step left (`-1`) or right (`1`): to the next cover in the row, or to the
    /// track in the next column of the track list.
    fn step_sideways(&mut self, delta: isize, clock: &Clock, now: Time) -> bool {
        if self.in_tracks() {
            return self.step_track_column(delta, clock, now);
        }
        let Some(last) = self.albums.len().checked_sub(1) else { return false };
        let column = self.selected % self.cols.max(1);
        let at_edge = if delta < 0 { column == 0 } else { column + 1 == self.cols.max(1) || self.selected == last };
        if at_edge {
            return false;
        }
        let target = if delta < 0 { self.selected - 1 } else { self.selected + 1 };
        self.select(target, clock, now)
    }

    /// Moves the track cursor to the nearest track in the column of the track list
    /// to the left (`-1`) or right (`1`). Returns `false` when there is none.
    fn step_track_column(&mut self, delta: isize, clock: &Clock, now: Time) -> bool {
        let width = self.panel_width();
        let Some(panel) = self.panels.iter_mut().find(|panel| !panel.closing) else { return false };
        let geometry = PanelGeometry::new(width, panel.lines.len());
        let rows = geometry.rows.max(1);
        let Some(line) = panel.lines.iter().position(|line| *line == PanelLine::Track(panel.cursor)) else {
            return false;
        };
        let column = (line / rows) as isize + delta;
        if column < 0 || column as usize >= geometry.columns {
            return false;
        }
        let start = column as usize * rows;
        let end = (start + rows).min(panel.lines.len());
        if start >= end {
            return false;
        }
        // The track on the same row, or the nearest one below it, or above it.
        let wanted = (start + line % rows).min(end - 1);
        let track_at = |line: &PanelLine| match line {
            PanelLine::Track(track) => Some(*track),
            PanelLine::Disc(_) => None,
        };
        let found = panel.lines[wanted..end]
            .iter()
            .find_map(track_at)
            .or_else(|| panel.lines[start..wanted].iter().rev().find_map(track_at));
        let Some(track) = found else { return false };
        panel.cursor = track;
        self.reveal_track_cursor(clock, now);
        true
    }

    fn spring_scroll_to(&mut self, goal: f32, clock: &Clock, now: Time) {
        let mut spring = match &self.scroll {
            ScrollMotion::Spring(spring) => *spring,
            ScrollMotion::Tween(tween) => Spring::rest(tween.value(now)),
        };
        clock.spring_to_at(now, &mut spring, goal, Spring::SCROLL);
        self.scroll = ScrollMotion::Spring(spring);
    }

    // ---- panels ---------------------------------------------------------------------

    /// A click or Enter on an album: opens it, or closes it if it is the open one.
    pub fn activate(&mut self, album: usize, clock: &Clock, now: Time) -> bool {
        let Some(key) = self.key_at(album) else { return false };
        self.select(album, clock, now);
        if self.open_index() == Some(album) {
            self.close(clock, now);
        } else {
            self.events.push(GridEvent::OpenRequested(key));
        }
        true
    }

    /// Opens the panel of an album with its tracks.
    ///
    /// There is never more than one panel under a row. An album of a row whose panel
    /// is open takes that panel over, which glides to its new height; a panel that is
    /// closing turns back from wherever it is. Panels of other rows close meanwhile.
    pub fn open(&mut self, key: AlbumKey, details: AlbumDetails, clock: &Clock, now: Time) -> bool {
        let Some(album) = self.index_of(key) else { return false };
        // The keyboard stays in the tracks only when the same album opens again.
        if self.open_album() != Some(key) {
            self.in_tracks = false;
        }
        let progress = clock.tween_at(now, 0.0, 1.0, Motion::PANEL);
        let lines = panel::lines(&details.tracks);
        // The cursor starts on the playing track, or else on the first.
        let cursor = details.playing.unwrap_or(0).min(details.tracks.len().saturating_sub(1));
        let Some(before) = self.layout(now) else {
            // Not laid out yet: the panel is simply there on the first frame.
            let gone: Vec<AlbumKey> = self
                .panels
                .drain(..)
                .filter(|panel| !panel.closing && panel.key != key)
                .map(|panel| panel.key)
                .collect();
            self.events.extend(gone.into_iter().map(GridEvent::Closed));
            self.panels.push(Panel {
                key,
                album,
                details,
                lines,
                from_height: 0.0,
                progress: Tween::fixed(1.0),
                closing: false,
                shown_at: Time(f64::MIN),
                cursor,
            });
            self.reveal_pending = true;
            return true;
        };
        let (width, row_gap) = (self.panel_width(), self.metrics.row_gap);
        let row = before.row_of(album);
        let in_row = |panel: &Panel| panel.album / before.cols == row;
        let existing = self
            .panels
            .iter()
            .position(|panel| !panel.closing && in_row(panel))
            .or_else(|| self.panels.iter().position(in_row));
        match existing {
            Some(index) => {
                self.start_closing(now, clock, Some(index));
                let panel = &mut self.panels[index];
                let height = panel.heights(now, width, row_gap).0;
                if panel.key != key {
                    if !panel.closing {
                        self.events.push(GridEvent::Closed(panel.key));
                    }
                    panel.shown_at = now;
                    panel.cursor = cursor;
                } else {
                    panel.cursor = panel.cursor.min(details.tracks.len().saturating_sub(1));
                }
                // The same album keeps its lines on screen: they do not appear again.
                panel.key = key;
                panel.album = album;
                panel.details = details;
                panel.lines = lines;
                panel.from_height = height;
                panel.progress = progress;
                panel.closing = false;
            }
            None => {
                self.start_closing(now, clock, None);
                self.panels.push(Panel {
                    key,
                    album,
                    details,
                    lines,
                    from_height: 0.0,
                    progress,
                    closing: false,
                    shown_at: now,
                    cursor,
                });
            }
        }

        // Scroll in step with the panel.
        if let Some(layout) = self.layout(now) {
            let scroll = self.scroll.value(now);
            let goal = Self::scroll_for_open_row(&layout, row, scroll);
            self.scroll = ScrollMotion::Tween(clock.tween_at(now, scroll, goal, Motion::PANEL));
        }
        true
    }

    /// Where to scroll when the panel under `row` opens: keep the row where it is
    /// on screen while panels above it close, then bring the whole panel into view,
    /// but never push the album's own row out at the top.
    pub fn scroll_for_open_row(layout: &GridLayout, row: usize, scroll: f32) -> f32 {
        let metrics = layout.metrics;
        let row_top = layout.row_top(row, true);
        let panel_bottom = layout.row_top(row + 1, true) - metrics.row_gap + metrics.pad_top;
        let mut goal = scroll + row_top - layout.row_top(row, false);
        if panel_bottom > goal + layout.clear_height() {
            goal = panel_bottom - layout.clear_height();
        }
        if row_top - metrics.pad_top < goal {
            goal = row_top - metrics.pad_top;
        }
        goal.clamp(0.0, layout.max_scroll(true))
    }

    /// Closes the open panel.
    pub fn close(&mut self, clock: &Clock, now: Time) -> bool {
        self.in_tracks = false;
        let Some(before) = self.layout(now) else {
            let gone: Vec<AlbumKey> =
                self.panels.drain(..).filter(|panel| !panel.closing).map(|panel| panel.key).collect();
            let closed = !gone.is_empty();
            self.events.extend(gone.into_iter().map(GridEvent::Closed));
            return closed;
        };
        if !self.start_closing(now, clock, None) {
            return false;
        }
        // Keep the first fully visible row where it is while the panel folds.
        let scroll = self.scroll.value(now);
        let anchor = before.first_row_starting_at(scroll);
        if let Some(layout) = self.layout(now) {
            let goal = scroll + layout.row_top(anchor, true) - layout.row_top(anchor, false);
            let goal = goal.clamp(0.0, layout.max_scroll(true));
            self.scroll = ScrollMotion::Tween(clock.tween_at(now, scroll, goal, Motion::PANEL));
        }
        true
    }

    /// Starts the closing animation of every open panel but `except`. Returns whether
    /// there was one.
    fn start_closing(&mut self, now: Time, clock: &Clock, except: Option<usize>) -> bool {
        let (width, row_gap) = (self.panel_width(), self.metrics.row_gap);
        let progress = clock.tween_at(now, 0.0, 1.0, Motion::PANEL);
        let mut closed = Vec::new();
        for (index, panel) in self.panels.iter_mut().enumerate() {
            if panel.closing || Some(index) == except {
                continue;
            }
            panel.from_height = panel.heights(now, width, row_gap).0;
            panel.closing = true;
            panel.progress = progress;
            closed.push(panel.key);
        }
        let any = !closed.is_empty();
        self.events.extend(closed.into_iter().map(GridEvent::Closed));
        any
    }

    // ---- geometry -------------------------------------------------------------------

    pub fn panel_width(&self) -> f32 {
        self.viewport.0 - 2.0 * self.metrics.pad_x
    }

    /// The geometry at `now`, once the grid has been laid out at least once.
    pub fn layout(&self, now: Time) -> Option<GridLayout> {
        (self.cols > 0).then(|| self.layout_for(now, self.viewport.0, self.viewport.1, self.cols))
    }

    fn layout_for(&self, now: Time, width: f32, height: f32, cols: usize) -> GridLayout {
        let panel_width = width - 2.0 * self.metrics.pad_x;
        let panels = self
            .panels
            .iter()
            .enumerate()
            .map(|(index, panel)| {
                let (height_now, height_rest) = panel.heights(now, panel_width, self.metrics.row_gap);
                PanelSlot { panel: index, row: panel.album / cols.max(1), height_now, height_rest }
            })
            .collect();
        GridLayout::new(self.metrics, self.albums.len(), cols, width, height, panels)
    }

    /// Brings the state up to date for a frame of the given size and returns its
    /// geometry. `hint` is the width the grid is about to gain or lose.
    pub fn prepare(&mut self, now: Time, width: f32, height: f32, hint: f32, clock: &Clock) -> Prepared {
        let cols = self.metrics.columns_for(width + hint);
        let first_layout = self.cols == 0;
        let reflowed = !first_layout && cols != self.cols;
        let resized = !first_layout && (width, height) != self.viewport;
        self.viewport = (width, height);
        self.cols = cols;

        self.panels.retain(|panel| !(panel.closing && panel.progress.done(now)));
        if reflowed {
            // The rows are new: a closing panel could now share a row with the open one.
            self.panels.retain(|panel| !panel.closing);
        }
        if reflowed || self.reveal_pending {
            // Put the selection in view at once and let the new arrangement fade in.
            self.reveal_pending = false;
            self.ring = (Spring::rest(0.0), Spring::rest(0.0));
            let layout = self.layout_for(now, width, height, cols);
            let current = if first_layout { 0.0 } else { self.scroll.target() };
            let selected_row = layout.row_of(self.selected);
            let mut goal = layout.scroll_to_reveal(selected_row, current).unwrap_or(current);
            // An open album wins over the selection: its panel must be in view.
            if let Some(open) = self.open_index() {
                goal = Self::scroll_for_open_row(&layout, layout.row_of(open), goal);
            }
            self.scroll = ScrollMotion::Spring(Spring::rest(goal.clamp(0.0, layout.max_scroll(true))));
            if reflowed {
                self.reflow = clock.tween_at(now, 0.35, 1.0, Motion::FADE);
            }
        } else if resized && self.selection_on_screen && !self.albums.is_empty() {
            // A selection that was on screen stays there when the window changes size.
            let layout = self.layout_for(now, width, height, cols);
            let current = self.scroll.target().min(layout.max_scroll(true));
            if let Some(goal) = layout.scroll_to_reveal(layout.row_of(self.selected), current) {
                self.scroll = ScrollMotion::Spring(Spring::rest(goal));
            }
        }

        let layout = self.layout_for(now, width, height, cols);
        // A scroll that has come to rest beyond the content (the window grew taller)
        // is brought back, and a settled spring lands exactly on its target.
        let max_rest = layout.max_scroll(true);
        let rest = match &mut self.scroll {
            ScrollMotion::Spring(spring) => (!spring.settle(now) && spring.target() > max_rest).then_some(max_rest),
            ScrollMotion::Tween(tween) => tween.done(now).then(|| tween.target().min(max_rest)),
        };
        if let Some(rest) = rest {
            self.scroll = ScrollMotion::Spring(Spring::rest(rest));
        }
        let ring_moving = self.ring.0.settle(now) | self.ring.1.settle(now);

        let scroll = self.scroll.value(now).clamp(0.0, layout.max_scroll(false));
        let visible = layout.visible_rows(scroll);
        let nearby = visible.start.saturating_sub(NEARBY_ROWS)..(visible.end + NEARBY_ROWS).min(layout.rows);
        let ranges = (layout.albums_in(visible.clone()), layout.albums_in(nearby));
        if self.ranges.as_ref() != Some(&ranges) {
            let (on_screen, around) = &ranges;
            let keys = on_screen
                .clone()
                .chain(around.clone().filter(|album| !on_screen.contains(album)))
                .map(|album| self.albums[album].key)
                .collect();
            self.events.push(GridEvent::RangeChanged { visible: on_screen.clone(), nearby: keys });
            self.ranges = Some(ranges);
        }
        self.selection_on_screen = !self.albums.is_empty() && visible.contains(&layout.row_of(self.selected));

        let moving = self.scroll.moving(now)
            || !self.reflow.done(now)
            || ring_moving
            || self.panels.iter().any(|panel| !panel.progress.done(now));
        Prepared { layout, scroll, visible, moving }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{album_grid::AlbumTrack, images, tint::Rgb};

    const WIDTH: f32 = 776.0;
    const HEIGHT: f32 = 600.0;

    fn album(key: u64) -> GridAlbum {
        GridAlbum {
            key: AlbumKey(key),
            title: format!("Album {key}").into(),
            artist: "Artist".into(),
            colors: CoverColors::single(Rgb::hex(0x804020)),
        }
    }

    fn albums(keys: impl IntoIterator<Item = u64>) -> Vec<GridAlbum> {
        keys.into_iter().map(album).collect()
    }

    fn details(tracks: usize) -> AlbumDetails {
        AlbumDetails {
            meta: "meta".into(),
            tracks: (0..tracks)
                .map(|number| AlbumTrack {
                    disc: 1,
                    number: number.to_string().into(),
                    title: "Track".into(),
                    duration: "3:00".into(),
                })
                .collect(),
            playing: None,
        }
    }

    fn image() -> Arc<RenderImage> {
        images::render_image(1, 1, vec![1, 2, 3, 255]).expect("one pixel")
    }

    /// 50 albums keyed 0..50 in 5 columns, laid out once at time 0.
    fn grid() -> (Model, Clock) {
        let clock = Clock::new();
        let mut model = Model::new(albums(0..50));
        model.prepare(Time(0.0), WIDTH, HEIGHT, 0.0, &clock);
        assert_eq!(model.cols, 5);
        model.take_events();
        (model, clock)
    }

    fn panel_height(model: &Model, now: Time) -> f32 {
        model.layout(now).expect("laid out").panels.iter().map(|slot| slot.height_now).sum()
    }

    #[test]
    fn reopening_a_closing_panel_turns_it_around() {
        let (mut model, clock) = grid();
        model.open(AlbumKey(1), details(8), &clock, Time(1.0));
        model.prepare(Time(2.0), WIDTH, HEIGHT, 0.0, &clock);
        model.take_events();
        let full = panel_height(&model, Time(2.0));
        model.close(&clock, Time(2.0));
        assert_eq!(model.take_events(), vec![GridEvent::Closed(AlbumKey(1))]);

        // Halfway through closing, the same album is opened again.
        let midway = Time(2.1);
        let before = panel_height(&model, midway);
        assert!(before > 0.0 && before < full, "{before} of {full}");
        model.open(AlbumKey(1), details(8), &clock, midway);
        assert_eq!(model.panels.len(), 1, "one panel, not a closing and an opening one");
        assert!(!model.panels[0].closing);
        assert!((panel_height(&model, midway) - before).abs() < 1e-3, "no jump");
        assert!((panel_height(&model, Time(5.0)) - full).abs() < 1e-3, "it grows back to full height");
        assert!(model.take_events().is_empty(), "nothing new was closed");
    }

    #[test]
    fn a_neighbour_takes_over_a_closing_panel_of_its_row() {
        let (mut model, clock) = grid();
        model.open(AlbumKey(1), details(8), &clock, Time(1.0));
        model.close(&clock, Time(3.0));
        model.take_events();
        model.open(AlbumKey(2), details(3), &clock, Time(3.1));
        assert_eq!(model.panels.len(), 1);
        assert_eq!(model.open_album(), Some(AlbumKey(2)));
        assert!(model.take_events().is_empty(), "album 1 was already reported closed");
        // The slots of the layout name the panel they belong to.
        let layout = model.layout(Time(3.2)).expect("laid out");
        assert_eq!(layout.panels.len(), 1);
        assert_eq!(model.panels[layout.panels[0].panel].key, AlbumKey(2));

        // An open neighbour hands its panel over and is reported closed.
        model.open(AlbumKey(3), details(3), &clock, Time(3.2));
        assert_eq!(model.panels.len(), 1);
        assert_eq!(model.take_events(), vec![GridEvent::Closed(AlbumKey(2))]);
    }

    #[test]
    fn a_panel_elsewhere_closes_while_the_new_one_opens() {
        let (mut model, clock) = grid();
        model.open(AlbumKey(1), details(8), &clock, Time(1.0));
        model.open(AlbumKey(12), details(8), &clock, Time(3.0));
        assert_eq!(model.panels.len(), 2);
        assert_eq!(model.take_events(), vec![GridEvent::Closed(AlbumKey(1))]);
        assert_eq!(model.open_album(), Some(AlbumKey(12)));
        // Once closed, the old panel is gone.
        model.prepare(Time(5.0), WIDTH, HEIGHT, 0.0, &clock);
        assert_eq!(model.panels.len(), 1);
    }

    #[test]
    fn a_reflow_drops_closing_panels() {
        let (mut model, clock) = grid();
        model.open(AlbumKey(1), details(8), &clock, Time(1.0));
        model.open(AlbumKey(7), details(8), &clock, Time(3.0));
        assert_eq!(model.panels.len(), 2);
        // Ten columns: albums 1 and 7 now share a row.
        model.prepare(Time(3.05), 1800.0, HEIGHT, 0.0, &clock);
        assert_ne!(model.cols, 5);
        assert_eq!(model.panels.len(), 1);
        assert_eq!(model.open_album(), Some(AlbumKey(7)));
    }

    #[test]
    fn new_albums_keep_what_belongs_to_the_old_ones() {
        let (mut model, clock) = grid();
        model.select(22, &clock, Time(1.0));
        model.open(AlbumKey(22), details(4), &clock, Time(1.0));
        for key in [3, 22, 40] {
            model.set_cover(AlbumKey(key), image(), Time(1.0));
        }
        model.set_playing(Some(AlbumKey(40)));
        model.prepare(Time(2.0), WIDTH, HEIGHT, 0.0, &clock);
        let layout = model.layout(Time(2.0)).expect("laid out");
        let offset = layout.row_top(layout.row_of(22), false) - model.scroll.value(Time(2.0));
        model.take_events();

        // Ten albums are added in front and album 3 disappears.
        let keys: Vec<u64> = (100..110).chain((0..50).filter(|key| *key != 3)).collect();
        model.set_albums(albums(keys), Time(2.0));
        assert_eq!(model.selected, 31, "the selection follows its album");
        assert_eq!(model.selected_key(), Some(AlbumKey(22)));
        assert_eq!(model.open_album(), Some(AlbumKey(22)));
        assert_eq!(model.panels[0].album, 31);
        assert!(model.covers.contains_key(&AlbumKey(22)) && model.covers.contains_key(&AlbumKey(40)));
        assert!(!model.covers.contains_key(&AlbumKey(3)), "the cover of a gone album is let go");
        assert_eq!(model.playing, Some(AlbumKey(40)));
        assert!(model.take_events().is_empty(), "nothing the owner did not know about changed");
        // The selected row stays where it was on screen.
        let layout = model.layout(Time(2.0)).expect("laid out");
        let moved = layout.row_top(layout.row_of(31), false) - model.scroll.value(Time(2.0));
        assert!((moved - offset).abs() < 1e-3, "{moved} vs {offset}");
        // The next frame reports the albums around the viewport by their keys.
        model.prepare(Time(2.1), WIDTH, HEIGHT, 0.0, &clock);
        let ranged = model.take_events().into_iter().find_map(|event| match event {
            GridEvent::RangeChanged { nearby, .. } => Some(nearby),
            _ => None,
        });
        assert!(ranged.expect("a range is reported").contains(&AlbumKey(22)));
    }

    #[test]
    fn an_open_album_that_disappears_is_closed() {
        let (mut model, clock) = grid();
        model.select(6, &clock, Time(1.0));
        model.open(AlbumKey(6), details(4), &clock, Time(1.0));
        model.take_events();
        model.set_albums(albums((0..50).filter(|key| *key != 6)), Time(2.0));
        assert_eq!(model.open_album(), None);
        assert!(model.panels.is_empty());
        let events = model.take_events();
        assert!(events.contains(&GridEvent::Closed(AlbumKey(6))), "{events:?}");
        // The selection stays at its place, now on the album that moved up.
        assert_eq!(model.selected, 6);
        assert!(events.contains(&GridEvent::Selected(AlbumKey(7))), "{events:?}");
        // Calls naming the gone album do nothing.
        assert!(!model.open(AlbumKey(6), details(4), &clock, Time(3.0)));
        assert!(!model.set_cover(AlbumKey(6), image(), Time(3.0)));
        // An empty grid is fine too.
        model.set_albums(Vec::new(), Time(4.0));
        assert_eq!(model.selected, 0);
        model.prepare(Time(4.1), WIDTH, HEIGHT, 0.0, &clock);
        assert!(!model.select(3, &clock, Time(4.2)));
    }

    #[test]
    fn the_same_cover_again_does_not_fade_in_again() {
        let (mut model, _) = grid();
        let cover = image();
        assert!(model.set_cover(AlbumKey(1), cover.clone(), Time(1.0)));
        assert!(!model.set_cover(AlbumKey(1), cover, Time(2.0)));
        assert_eq!(model.covers[&AlbumKey(1)].since, Time(1.0));
        assert!(model.set_cover(AlbumKey(1), image(), Time(3.0)), "a new picture replaces the old one");
    }

    #[test]
    fn a_selection_on_screen_stays_on_screen_when_the_window_shrinks() {
        let (mut model, clock) = grid();
        // Row 2 is the last one fully on screen in a 600 px viewport.
        model.select(12, &clock, Time(0.0));
        model.prepare(Time(1.0), WIDTH, HEIGHT, 0.0, &clock);
        assert!(model.selection_on_screen);
        model.prepare(Time(1.1), WIDTH, 300.0, 0.0, &clock);
        let layout = model.layout(Time(1.1)).expect("laid out");
        assert_eq!(layout.scroll_to_reveal(layout.row_of(12), model.scroll.target()), None, "still fully in view");

        // Scrolled far away from the selection, a resize does not drag it back.
        let mut model = grid().0;
        model.scroll_by(ScrollDelta::Lines(gpui::point(0.0, -100.0)), &clock, Time(0.0));
        model.prepare(Time(1.0), WIDTH, HEIGHT, 0.0, &clock);
        assert!(!model.selection_on_screen);
        let scrolled = model.scroll.target();
        model.prepare(Time(1.1), WIDTH, 500.0, 0.0, &clock);
        assert!((model.scroll.target() - scrolled).abs() < 1.0 || model.scroll.target() <= scrolled);
    }

    #[test]
    fn scroll_beyond_the_content_is_brought_back() {
        let (mut model, clock) = grid();
        model.scroll_to(49, &clock, Time(0.0));
        model.prepare(Time(2.0), WIDTH, HEIGHT, 0.0, &clock);
        let bottom = model.scroll.target();
        // A taller window has less to scroll.
        model.prepare(Time(2.1), WIDTH, 1500.0, 0.0, &clock);
        let layout = model.layout(Time(2.1)).expect("laid out");
        assert!(model.scroll.target() <= layout.max_scroll(true) + 1e-3);
        assert!(model.scroll.target() < bottom);
    }

    #[test]
    fn the_track_cursor_moves_within_the_open_album() {
        let (mut model, clock) = grid();
        assert_eq!(model.track_cursor(), None, "no album is open");
        assert!(!model.move_track_cursor(1, &clock, Time(0.0)));
        let mut playing = details(40);
        playing.playing = Some(3);
        model.open(AlbumKey(1), playing, &clock, Time(1.0));
        assert_eq!(model.track_cursor(), Some((AlbumKey(1), 3)), "it starts on the playing track");
        assert!(model.move_track_cursor(-10, &clock, Time(2.0)));
        assert_eq!(model.track_cursor(), Some((AlbumKey(1), 0)), "it stops at the first track");
        assert!(!model.move_track_cursor(-1, &clock, Time(2.0)));
        model.prepare(Time(3.0), WIDTH, HEIGHT, 0.0, &clock);
        let before = model.scroll.target();
        // The panel lists 20 rows in two columns; row 18 lies below the viewport.
        assert!(model.move_track_cursor(18, &clock, Time(3.0)));
        assert!(model.scroll.target() > before, "the cursor is scrolled into view");
        assert!(model.move_track_cursor(isize::MAX, &clock, Time(3.0)));
        assert_eq!(model.track_cursor(), Some((AlbumKey(1), 39)));

        // Another album starts afresh; the same album keeps its place.
        model.open(AlbumKey(2), details(5), &clock, Time(4.0));
        assert_eq!(model.track_cursor(), Some((AlbumKey(2), 0)));
        model.move_track_cursor(2, &clock, Time(4.0));
        model.open(AlbumKey(2), details(5), &clock, Time(4.5));
        assert_eq!(model.track_cursor(), Some((AlbumKey(2), 2)));
        model.close(&clock, Time(5.0));
        assert_eq!(model.track_cursor(), None);
    }

    #[test]
    fn steps_go_into_the_open_album_and_out_again() {
        let (mut model, clock) = grid();
        let at = Time(1.0);
        // Album 7 (row 1, column 2) is open with 6 tracks, track 4 playing.
        model.select(7, &clock, at);
        let mut playing = details(6);
        playing.playing = Some(4);
        model.open(AlbumKey(7), playing, &clock, at);
        model.prepare(Time(2.0), WIDTH, HEIGHT, 0.0, &clock);
        assert!(!model.in_tracks());

        // Down from the open row enters the tracks on the playing one.
        assert!(model.step(GridStep::Down, &clock, at));
        assert!(model.in_tracks());
        assert_eq!(model.track_cursor(), Some((AlbumKey(7), 4)));
        assert!(model.step(GridStep::Down, &clock, at));
        assert_eq!(model.track_cursor(), Some((AlbumKey(7), 5)));
        // Down from the last track goes to the cover below the selected one.
        assert!(model.step(GridStep::Down, &clock, at));
        assert!(!model.in_tracks());
        assert_eq!(model.selected, 12);
        // Up from the row below comes back into the last track.
        assert!(model.step(GridStep::Up, &clock, at));
        assert!(model.in_tracks());
        assert_eq!(model.track_cursor(), Some((AlbumKey(7), 5)));
        assert!(model.move_track_cursor(isize::MIN, &clock, at));
        // Up from the first track returns to the album's row, and on above it.
        assert!(model.step(GridStep::Up, &clock, at));
        assert!(!model.in_tracks());
        assert_eq!(model.selected, 12, "the selection stayed where it was");
        model.select(6, &clock, at);
        assert!(model.step(GridStep::Down, &clock, at), "a neighbour in the open row also leads into the tracks");
        assert!(model.in_tracks());
        model.move_track_cursor(isize::MIN, &clock, at);
        assert!(model.step(GridStep::Up, &clock, at));
        assert_eq!(model.selected, 6);
        assert!(model.step(GridStep::Up, &clock, at));
        assert_eq!(model.selected, 1);
        // Closing the album takes the cursor out of the tracks for good.
        model.select(7, &clock, at);
        model.step(GridStep::Down, &clock, at);
        model.close(&clock, Time(3.0));
        assert!(!model.in_tracks());
    }

    #[test]
    fn sideways_steps_stop_at_the_edges() {
        let (mut model, clock) = grid();
        let at = Time(1.0);
        model.select(5, &clock, at);
        assert!(!model.step(GridStep::Left, &clock, at), "column 0 is the left edge");
        assert!(model.step(GridStep::Right, &clock, at));
        assert_eq!(model.selected, 6);
        model.select(9, &clock, at);
        assert!(!model.step(GridStep::Right, &clock, at), "the last column is the right edge");
        model.select(49, &clock, at);
        assert!(!model.step(GridStep::Right, &clock, at), "so is the last album");

        // In the tracks, sideways steps change columns: 30 tracks list 15 per column.
        model.select(2, &clock, at);
        model.open(AlbumKey(2), details(30), &clock, at);
        model.prepare(Time(2.0), WIDTH, HEIGHT, 0.0, &clock);
        model.step(GridStep::Down, &clock, at);
        model.move_track_cursor(3, &clock, at);
        assert!(!model.step(GridStep::Left, &clock, at));
        assert!(model.step(GridStep::Right, &clock, at));
        assert_eq!(model.track_cursor(), Some((AlbumKey(2), 18)));
        assert!(!model.step(GridStep::Right, &clock, at), "two columns only");
        assert!(model.step(GridStep::Left, &clock, at));
        assert_eq!(model.track_cursor(), Some((AlbumKey(2), 3)));
    }

    #[test]
    fn new_colours_for_the_same_albums_leave_a_scroll_alone() {
        let (mut model, clock) = grid();
        model.select(49, &clock, Time(0.0));
        let target = model.scroll.target();
        assert!(model.scroll.moving(Time(0.01)), "the scroll is under way");
        let mut recoloured = albums(0..50);
        recoloured[3].colors = CoverColors::single(Rgb::hex(0x2040a0));
        model.set_albums(recoloured, Time(0.01));
        assert_eq!(model.scroll.target(), target, "still heading for the selection");
        assert_eq!(model.albums[3].colors, CoverColors::single(Rgb::hex(0x2040a0)));
        assert_eq!(model.selected, 49);
    }

    #[test]
    fn a_page_is_the_rows_that_fit() {
        let (model, _) = grid();
        let pitch = model.layout(Time(0.0)).expect("laid out").row_pitch();
        assert_eq!(model.page(), (HEIGHT / pitch).floor() as isize);
        assert_eq!(model.half_page(), (model.page() / 2).max(1));
    }
}
