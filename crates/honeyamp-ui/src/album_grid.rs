//! The album grid: covers in rows, and an album that opens in place.
//!
//! The grid is virtualized by hand. Rows have one height, an open album adds a panel
//! of known height under its row, and every frame only the rows, panel lines and
//! covers that intersect the viewport become elements at absolute positions (see
//! [`layout`]). Scrolling, the panel's height and the selection ring are values
//! interpolated here, per frame, because the positions of everything below a panel
//! depend on them.
//!
//! The grid owns no library data. It is given titles, colours and, when they arrive,
//! covers; it says which albums are near the viewport ([`GridEvent::RangeChanged`]) so
//! that the owner can load and release covers, and it asks for the tracks of an album
//! the user opens ([`GridEvent::OpenRequested`]).

pub mod layout;
mod panel;

use std::{collections::HashMap, ops::Range, sync::Arc};

use gpui::{
    AnyElement, App, Bounds, ClickEvent, ColorSpace, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight,
    KeyBinding, ObjectFit, PathBuilder, Pixels, RenderImage, ScrollDelta, ScrollEvent, SharedString, Window, actions,
    canvas, div, img, linear_color_stop, linear_gradient, point, prelude::*, px,
};

pub use layout::{GridLayout, GridMetrics, PanelSlot};
pub use panel::{AlbumDetails, AlbumTrack};
use panel::{PanelGeometry, PanelLine};

use crate::{
    controls::{Button, ButtonStyle},
    icon::{Icon, icon},
    motion::{Clock, Motion, Spring, Time, Tween, lerp},
    sized::{WidthHint, sized},
    theme::{self, Frame, radius, tabular, text},
    tint::{CoverColors, PanelColors, Rgb, placeholder},
};

actions!(
    album_grid,
    [
        /// Move the selection one album to the left.
        MoveLeft,
        /// Move the selection one row down.
        MoveDown,
        /// Move the selection one row up.
        MoveUp,
        /// Move the selection one album to the right.
        MoveRight,
        /// Move the selection half a page down.
        HalfPageDown,
        /// Move the selection half a page up.
        HalfPageUp,
        /// Select the first album.
        JumpToStart,
        /// Select the last album.
        JumpToEnd,
        /// Open the selected album, or close it if it is open.
        ToggleAlbum,
        /// Close the open album.
        CloseAlbum,
    ]
);

/// The key context of the grid; its bindings are limited to it.
pub const KEY_CONTEXT: &str = "AlbumGrid";

/// Binds the default keys of the grid: `h j k l` and the arrows, `g g` and `G`,
/// `ctrl-d` and `ctrl-u`, Enter and Escape. An application with its own keymap binds
/// the actions of this module instead.
pub fn bind_default_keys(cx: &mut App) {
    let grid = Some(KEY_CONTEXT);
    cx.bind_keys([
        KeyBinding::new("h", MoveLeft, grid),
        KeyBinding::new("left", MoveLeft, grid),
        KeyBinding::new("j", MoveDown, grid),
        KeyBinding::new("down", MoveDown, grid),
        KeyBinding::new("k", MoveUp, grid),
        KeyBinding::new("up", MoveUp, grid),
        KeyBinding::new("l", MoveRight, grid),
        KeyBinding::new("right", MoveRight, grid),
        KeyBinding::new("ctrl-d", HalfPageDown, grid),
        KeyBinding::new("pagedown", HalfPageDown, grid),
        KeyBinding::new("ctrl-u", HalfPageUp, grid),
        KeyBinding::new("pageup", HalfPageUp, grid),
        KeyBinding::new("g g", JumpToStart, grid),
        KeyBinding::new("home", JumpToStart, grid),
        KeyBinding::new("shift-g", JumpToEnd, grid),
        KeyBinding::new("end", JumpToEnd, grid),
        KeyBinding::new("enter", ToggleAlbum, grid),
        KeyBinding::new("escape", CloseAlbum, grid),
    ]);
}

/// An album as the grid shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct GridAlbum {
    /// The title under the cover.
    pub title: SharedString,
    /// The artist under the title.
    pub artist: SharedString,
    /// The cover's colours: the placeholder until the cover arrives, and the tint of
    /// the album's panel.
    pub colors: CoverColors,
}

/// What the user did in the grid.
#[derive(Clone, Debug, PartialEq)]
pub enum GridEvent {
    /// The selection moved to this album.
    Selected(usize),
    /// The user asked to open this album. Answer with [`AlbumGrid::open`].
    OpenRequested(usize),
    /// The panel of this album was closed.
    Closed(usize),
    /// Play this album now (the main action button, or a double click on a cover).
    Play(usize),
    /// Play this album after the current one.
    PlayNext(usize),
    /// Add this album to the end of the queue.
    Enqueue(usize),
    /// A track of the open album was clicked.
    TrackActivated {
        /// The album.
        album: usize,
        /// The index of the track in the album's details.
        track: usize,
    },
    /// The albums on screen changed. `visible` are on screen now; `nearby` adds the
    /// rows just outside, whose covers are worth loading ahead.
    RangeChanged {
        /// Albums on screen.
        visible: Range<usize>,
        /// Albums on screen or close to it.
        nearby: Range<usize>,
    },
}

/// Rows beyond the viewport that count as nearby.
const NEARBY_ROWS: usize = 2;
/// Space between a cover and the selection ring, and the ring's width.
const RING_GAP: f32 = 3.0;
const RING_WIDTH: f32 = 2.0;
/// Distance scrolled per wheel line.
const WHEEL_LINE: f32 = 44.0;
/// Seconds before the first track line of an opening panel appears, the delay
/// between lines, and how long a line takes to appear.
const LINES_DELAY: f32 = 0.06;
const LINES_STAGGER: f32 = 0.016;
const LINE_FADE: f32 = 0.2;

struct Cover {
    image: Arc<RenderImage>,
    /// When the cover arrived: it fades in from then.
    since: Time,
}

/// The scroll offset is driven by a spring while the user moves around, and by a
/// tween while a panel opens or closes, so that it runs in step with the panel.
enum ScrollMotion {
    Spring(Spring),
    Tween(Tween),
}

impl ScrollMotion {
    fn value(&self, now: Time) -> f32 {
        match self {
            ScrollMotion::Spring(spring) => spring.value(now),
            ScrollMotion::Tween(tween) => tween.value(now),
        }
    }

    fn target(&self) -> f32 {
        match self {
            ScrollMotion::Spring(spring) => spring.target(),
            ScrollMotion::Tween(tween) => tween.target(),
        }
    }

    fn moving(&self, now: Time) -> bool {
        match self {
            ScrollMotion::Spring(spring) => !spring.settled(now),
            ScrollMotion::Tween(tween) => !tween.done(now),
        }
    }
}

/// The panel of an open or closing album.
struct Panel {
    album: usize,
    details: AlbumDetails,
    lines: Vec<PanelLine>,
    /// Height the panel had when its current animation started.
    from_height: f32,
    /// Progress from `from_height` to the panel's full height, or to zero when closing.
    progress: Tween,
    closing: bool,
    /// When the current content was put in: its lines appear one after the other.
    shown_at: Time,
}

impl Panel {
    /// The room the panel takes: now, and when its animation has finished.
    fn heights(&self, now: Time, width: f32, row_gap: f32) -> (f32, f32) {
        let rest = if self.closing { 0.0 } else { PanelGeometry::new(width, self.lines.len()).height + row_gap };
        (lerp(self.from_height, rest, self.progress.value(now)), rest)
    }
}

/// The album grid view.
pub struct AlbumGrid {
    albums: Vec<GridAlbum>,
    metrics: GridMetrics,
    focus: FocusHandle,
    width_hint: WidthHint,

    selected: usize,
    playing: Option<usize>,
    covers: HashMap<usize, Cover>,
    large_cover: Option<(usize, Arc<RenderImage>)>,

    scroll: ScrollMotion,
    /// Offset of the selection ring from the selected cell; it springs to zero.
    ring: (Spring, Spring),
    panels: Vec<Panel>,
    /// Content fades in after the column count changed.
    reflow: Tween,

    /// Viewport size and column count of the last frame.
    viewport: (f32, f32),
    cols: usize,
    /// Whether the selection still has to be brought into view (at startup and after
    /// a programmatic selection before the first layout).
    reveal_pending: bool,
    ranges: (Range<usize>, Range<usize>),
}

impl EventEmitter<GridEvent> for AlbumGrid {}

impl Focusable for AlbumGrid {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl AlbumGrid {
    /// A grid of the given albums, with the first one selected.
    pub fn new(albums: Vec<GridAlbum>, cx: &mut Context<Self>) -> Self {
        cx.observe_global::<theme::Theme>(|_, cx| cx.notify()).detach();
        Self {
            albums,
            metrics: GridMetrics::default(),
            focus: cx.focus_handle(),
            width_hint: WidthHint::new(),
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
            ranges: (0..0, 0..0),
        }
    }

    /// Replaces the albums. Covers, the open panel and the selection are reset.
    pub fn set_albums(&mut self, albums: Vec<GridAlbum>, window: &mut Window, cx: &mut Context<Self>) {
        for (_, cover) in self.covers.drain() {
            let _ = window.drop_image(cover.image);
        }
        if let Some((_, image)) = self.large_cover.take() {
            let _ = window.drop_image(image);
        }
        self.albums = albums;
        self.panels.clear();
        self.selected = 0;
        self.scroll = ScrollMotion::Spring(Spring::rest(0.0));
        self.ranges = (0..0, 0..0);
        cx.notify();
    }

    /// Changes the sizes of the grid, for example the cover size.
    pub fn set_metrics(&mut self, metrics: GridMetrics, cx: &mut Context<Self>) {
        self.metrics = metrics;
        cx.notify();
    }

    /// Connects the grid to a container that animates its width.
    pub fn set_width_hint(&mut self, hint: WidthHint) {
        self.width_hint = hint;
    }

    /// Number of albums.
    pub fn len(&self) -> usize {
        self.albums.len()
    }

    /// Whether the grid has no albums.
    pub fn is_empty(&self) -> bool {
        self.albums.is_empty()
    }

    /// The selected album.
    pub fn selected(&self) -> usize {
        self.selected
    }

    /// The album whose panel is open, if any.
    pub fn open_album(&self) -> Option<usize> {
        self.panels.iter().find(|panel| !panel.closing).map(|panel| panel.album)
    }

    /// The first album on screen.
    pub fn first_visible(&self) -> usize {
        self.ranges.0.start
    }

    /// Marks an album as the playing one: its title takes the accent colour.
    pub fn set_playing(&mut self, album: Option<usize>, cx: &mut Context<Self>) {
        if self.playing != album {
            self.playing = album;
            cx.notify();
        }
    }

    /// Marks the playing track in the open panel of `album`, if that panel is open.
    pub fn set_playing_track(&mut self, album: usize, track: Option<usize>, cx: &mut Context<Self>) {
        for panel in self.panels.iter_mut().filter(|panel| panel.album == album) {
            if panel.details.playing != track {
                panel.details.playing = track;
                cx.notify();
            }
        }
    }

    /// Changes the colours of an album, for instance once they have been taken from
    /// its cover.
    pub fn set_colors(&mut self, album: usize, colors: CoverColors, cx: &mut Context<Self>) {
        if let Some(album) = self.albums.get_mut(album)
            && album.colors != colors
        {
            album.colors = colors;
            cx.notify();
        }
    }

    /// Gives the grid the cover of an album; it fades in over the placeholder.
    pub fn set_cover(&mut self, album: usize, image: Arc<RenderImage>, cx: &mut Context<Self>) {
        if album < self.albums.len() {
            let since = Clock::global(cx).now();
            self.covers.insert(album, Cover { image, since });
            cx.notify();
        }
    }

    /// Whether the grid holds the cover of an album.
    pub fn has_cover(&self, album: usize) -> bool {
        self.covers.contains_key(&album)
    }

    /// The albums whose covers the grid holds.
    pub fn covers(&self) -> impl Iterator<Item = usize> + '_ {
        self.covers.keys().copied()
    }

    /// Takes the cover of an album back and frees its texture. The owner calls this
    /// for albums far from the viewport to bound memory.
    pub fn release_cover(&mut self, album: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(cover) = self.covers.remove(&album) {
            let _ = window.drop_image(cover.image);
            cx.notify();
        }
    }

    /// Gives the grid a larger cover for the panel of an album. Until then the panel
    /// shows the grid cover. The previous large cover is freed.
    pub fn set_large_cover(
        &mut self,
        album: usize,
        image: Arc<RenderImage>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some((_, previous)) = self.large_cover.replace((album, image)) {
            let _ = window.drop_image(previous);
        }
        cx.notify();
    }

    /// Selects an album and brings it into view.
    pub fn select(&mut self, album: usize, cx: &mut Context<Self>) {
        if self.albums.is_empty() {
            return;
        }
        let album = album.min(self.albums.len() - 1);
        if album == self.selected {
            return;
        }
        let clock = Clock::global(cx);
        let now = clock.now();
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
                self.spring_scroll_to(goal, cx);
            }
        } else {
            self.selected = album;
            self.reveal_pending = true;
        }
        cx.emit(GridEvent::Selected(album));
        cx.notify();
    }

    /// Scrolls so that the row of an album is at the top, without selecting it.
    pub fn scroll_to(&mut self, album: usize, cx: &mut Context<Self>) {
        let now = Clock::global(cx).now();
        if let Some(layout) = self.layout(now) {
            let row = layout.row_of(album.min(self.albums.len().saturating_sub(1)));
            let goal = (layout.row_top(row, true) - self.metrics.pad_top).clamp(0.0, layout.max_scroll(true));
            self.spring_scroll_to(goal, cx);
            cx.notify();
        }
    }

    /// Opens the panel of an album with its tracks. If another album of the same row
    /// is open, its panel changes content and glides to the new height; a panel
    /// elsewhere closes while this one opens.
    pub fn open(&mut self, album: usize, details: AlbumDetails, cx: &mut Context<Self>) {
        if album >= self.albums.len() {
            return;
        }
        let clock = Clock::global(cx);
        let now = clock.now();
        let progress = clock.tween_at(now, 0.0, 1.0, Motion::PANEL);
        let lines = panel::lines(&details.tracks);
        let Some(before) = self.layout(now) else {
            // Not laid out yet: the panel is simply there on the first frame.
            self.panels.retain(|panel| panel.album != album);
            self.panels.push(Panel {
                album,
                details,
                lines,
                from_height: 0.0,
                progress: Tween::fixed(1.0),
                closing: false,
                shown_at: Time(f64::MIN),
            });
            self.reveal_pending = true;
            cx.notify();
            return;
        };
        let (width, row_gap) = (self.panel_width(), self.metrics.row_gap);
        let row = before.row_of(album);
        let same_row = self.panels.iter_mut().find(|panel| !panel.closing && panel.album / before.cols == row);
        if let Some(panel) = same_row {
            panel.from_height = panel.heights(now, width, row_gap).0;
            panel.album = album;
            panel.details = details;
            panel.lines = lines;
            panel.progress = progress;
            panel.shown_at = now;
        } else {
            self.start_closing(now, cx);
            self.panels.push(Panel {
                album,
                details,
                lines,
                from_height: 0.0,
                progress,
                closing: false,
                shown_at: now,
            });
        }

        // Scroll in step with the panel.
        if let Some(layout) = self.layout(now) {
            let scroll = self.scroll.value(now);
            let goal = Self::scroll_for_open_row(&layout, row, scroll);
            self.scroll = ScrollMotion::Tween(Clock::global(cx).tween_at(now, scroll, goal, Motion::PANEL));
        }
        cx.notify();
    }

    /// Where to scroll when the panel under `row` opens: keep the row where it is
    /// on screen while panels above it close, then bring the whole panel into view,
    /// but never push the album's own row out at the top.
    fn scroll_for_open_row(layout: &GridLayout, row: usize, scroll: f32) -> f32 {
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
    pub fn close(&mut self, cx: &mut Context<Self>) {
        let now = Clock::global(cx).now();
        let Some(before) = self.layout(now) else {
            self.panels.clear();
            return;
        };
        if !self.start_closing(now, cx) {
            return;
        }
        // Keep the first fully visible row where it is while the panel folds.
        let scroll = self.scroll.value(now);
        let anchor = before.first_row_starting_at(scroll);
        if let Some(layout) = self.layout(now) {
            let goal = scroll + layout.row_top(anchor, true) - layout.row_top(anchor, false);
            let goal = goal.clamp(0.0, layout.max_scroll(true));
            self.scroll = ScrollMotion::Tween(Clock::global(cx).tween_at(now, scroll, goal, Motion::PANEL));
        }
        cx.notify();
    }

    /// Starts the closing animation of every open panel. Returns whether there was one.
    fn start_closing(&mut self, now: Time, cx: &mut Context<Self>) -> bool {
        let (width, row_gap) = (self.panel_width(), self.metrics.row_gap);
        let progress = Clock::global(cx).tween_at(now, 0.0, 1.0, Motion::PANEL);
        let mut closed = Vec::new();
        for panel in self.panels.iter_mut().filter(|panel| !panel.closing) {
            panel.from_height = panel.heights(now, width, row_gap).0;
            panel.closing = true;
            panel.progress = progress;
            closed.push(panel.album);
        }
        for album in &closed {
            cx.emit(GridEvent::Closed(*album));
        }
        !closed.is_empty()
    }

    fn panel_width(&self) -> f32 {
        self.viewport.0 - 2.0 * self.metrics.pad_x
    }

    /// The geometry at `now`, once the grid has been laid out at least once.
    fn layout(&self, now: Time) -> Option<GridLayout> {
        (self.cols > 0).then(|| self.layout_for(now, self.viewport.0, self.viewport.1, self.cols))
    }

    fn layout_for(&self, now: Time, width: f32, height: f32, cols: usize) -> GridLayout {
        let panel_width = width - 2.0 * self.metrics.pad_x;
        let panels = self
            .panels
            .iter()
            .map(|panel| {
                let (height_now, height_rest) = panel.heights(now, panel_width, self.metrics.row_gap);
                PanelSlot { row: panel.album / cols.max(1), height_now, height_rest }
            })
            .collect();
        GridLayout::new(self.metrics, self.albums.len(), cols, width, height, panels)
    }

    fn spring_scroll_to(&mut self, goal: f32, cx: &App) {
        let clock = Clock::global(cx);
        let now = clock.now();
        let mut spring = match &self.scroll {
            ScrollMotion::Spring(spring) => *spring,
            ScrollMotion::Tween(tween) => Spring::rest(tween.value(now)),
        };
        clock.spring_to(&mut spring, goal, Spring::SCROLL);
        self.scroll = ScrollMotion::Spring(spring);
    }

    // ---- input ---------------------------------------------------------------------

    fn on_scroll(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let now = Clock::global(cx).now();
        let Some(layout) = self.layout(now) else { return };
        let max = layout.max_scroll(true);
        match event.delta {
            // Trackpads report pixels, with the system's own momentum: follow them 1:1.
            ScrollDelta::Pixels(delta) => {
                let goal = (self.scroll.value(now) - f32::from(delta.y)).clamp(0.0, max);
                self.scroll = ScrollMotion::Spring(Spring::rest(goal));
            }
            // Wheel notches are coarse: glide to the new position.
            ScrollDelta::Lines(delta) => {
                let goal = (self.scroll.target() - delta.y * WHEEL_LINE).clamp(0.0, max);
                self.spring_scroll_to(goal, cx);
            }
        }
        cx.notify();
    }

    fn move_by_rows(&mut self, rows: isize, cx: &mut Context<Self>) {
        if let Some(target) = layout::move_rows(self.selected, rows, self.cols, self.albums.len()) {
            self.select(target, cx);
        }
    }

    fn half_page(&self) -> isize {
        let pitch = self.layout(Time(0.0)).map_or(1.0, |layout| layout.row_pitch());
        ((self.viewport.1 / pitch / 2.0).floor() as isize).max(1)
    }

    fn move_left(&mut self, _: &MoveLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.select(self.selected.saturating_sub(1), cx);
    }

    fn move_right(&mut self, _: &MoveRight, _: &mut Window, cx: &mut Context<Self>) {
        self.select(self.selected + 1, cx);
    }

    fn move_down(&mut self, _: &MoveDown, _: &mut Window, cx: &mut Context<Self>) {
        self.move_by_rows(1, cx);
    }

    fn move_up(&mut self, _: &MoveUp, _: &mut Window, cx: &mut Context<Self>) {
        self.move_by_rows(-1, cx);
    }

    fn half_page_down(&mut self, _: &HalfPageDown, _: &mut Window, cx: &mut Context<Self>) {
        self.move_by_rows(self.half_page(), cx);
    }

    fn half_page_up(&mut self, _: &HalfPageUp, _: &mut Window, cx: &mut Context<Self>) {
        self.move_by_rows(-self.half_page(), cx);
    }

    fn jump_to_start(&mut self, _: &JumpToStart, _: &mut Window, cx: &mut Context<Self>) {
        self.select(0, cx);
    }

    fn jump_to_end(&mut self, _: &JumpToEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.select(usize::MAX, cx);
    }

    fn toggle_album(&mut self, _: &ToggleAlbum, _: &mut Window, cx: &mut Context<Self>) {
        self.activate(self.selected, cx);
    }

    fn close_album(&mut self, _: &CloseAlbum, _: &mut Window, cx: &mut Context<Self>) {
        self.close(cx);
    }

    /// A click or Enter on an album: opens it, or closes it if it is the open one.
    fn activate(&mut self, album: usize, cx: &mut Context<Self>) {
        self.select(album, cx);
        if self.open_album() == Some(album) {
            self.close(cx);
        } else {
            cx.emit(GridEvent::OpenRequested(album));
        }
    }

    // ---- per-frame work ------------------------------------------------------------

    /// Builds the elements of one frame for the given bounds.
    fn build(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let frame = Frame::begin(window, cx);
        let now = frame.now;
        let palette = frame.palette;
        let (width, height) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
        let cols = self.metrics.columns_for(width + self.width_hint.get());
        let first_layout = self.cols == 0;
        let reflowed = !first_layout && cols != self.cols;
        self.viewport = (width, height);
        self.cols = cols;

        self.panels.retain(|panel| !(panel.closing && panel.progress.done(now)));
        if reflowed || self.reveal_pending {
            // The rows are new: put the selection in view at once and let the new
            // arrangement fade in.
            self.reveal_pending = false;
            self.ring = (Spring::rest(0.0), Spring::rest(0.0));
            let layout = self.layout_for(now, width, height, cols);
            let current = if first_layout { 0.0 } else { self.scroll.target() };
            let selected_row = layout.row_of(self.selected);
            let mut goal = layout.scroll_to_reveal(selected_row, current).unwrap_or(current);
            // An open album wins over the selection: its panel must be in view.
            if let Some(open) = self.open_album() {
                goal = Self::scroll_for_open_row(&layout, layout.row_of(open), goal);
            }
            self.scroll = ScrollMotion::Spring(Spring::rest(goal.clamp(0.0, layout.max_scroll(true))));
            if reflowed {
                self.reflow = Clock::global(cx).tween_at(now, 0.35, 1.0, Motion::FADE);
            }
        }

        let layout = self.layout_for(now, width, height, cols);
        let scroll = self.scroll.value(now).clamp(0.0, layout.max_scroll(false));
        let visible = layout.visible_rows(scroll);
        let nearby = visible.start.saturating_sub(NEARBY_ROWS)..(visible.end + NEARBY_ROWS).min(layout.rows);
        let ranges = (layout.albums_in(visible.clone()), layout.albums_in(nearby));
        if ranges != self.ranges {
            self.ranges = ranges.clone();
            cx.emit(GridEvent::RangeChanged { visible: ranges.0, nearby: ranges.1 });
        }

        // Positions land on device pixels, so text and covers stay crisp mid-scroll.
        let scale = window.scale_factor();
        let snap = move |value: f32| (value * scale).round() / scale;
        let reflow = self.reflow.value(now);
        let mut animating = self.scroll.moving(now) || !self.reflow.done(now);
        let mut content: Vec<AnyElement> = Vec::new();

        for row in visible.clone() {
            let top = snap(layout.row_top(row, false) - scroll);
            for album in layout.albums_in(row..row + 1) {
                let (cell, fading) = self.render_cell(album, &layout, top, reflow, &frame, cx);
                animating |= fading;
                content.push(cell);
            }
        }

        // The selection ring, above the covers.
        if !self.albums.is_empty() {
            let (offset_x, offset_y) = (self.ring.0.value(now), self.ring.1.value(now));
            animating |= !self.ring.0.settled(now) || !self.ring.1.settled(now);
            let outset = RING_GAP + RING_WIDTH;
            let left = layout.column_left(self.selected % cols) + offset_x - outset;
            let top = layout.row_top(layout.row_of(self.selected), false) + offset_y - scroll - outset;
            let side = layout.cover + 2.0 * outset;
            if top + side > 0.0 && top < height {
                let visible = if self.focus.is_focused(window) { 1.0 } else { 0.55 };
                content.push(
                    div()
                        .absolute()
                        .left(px(snap(left)))
                        .top(px(snap(top)))
                        .size(px(side))
                        .rounded(px(radius::COVER + outset))
                        .border(px(RING_WIDTH))
                        .border_color(gpui::Rgba { a: visible * reflow, ..palette.text })
                        .shadow(theme::glow(palette.white(0.3 * visible * reflow), 30.0, 0.0))
                        .into_any_element(),
                );
            }
        }

        for (index, slot) in layout.panels.iter().enumerate() {
            let Some(panel) = self.panels.iter().find(|panel| panel.album / cols == slot.row) else { continue };
            let top = layout.panel_top(slot.row, false) - scroll;
            let shown = (slot.height_now - self.metrics.row_gap).max(0.0);
            animating |= !panel.progress.done(now);
            if shown < 1.0 || top > height || top + shown < 0.0 {
                continue;
            }
            let (element, settling) = self.render_panel(index, panel, &layout, snap(top), shown, &frame, cx);
            animating |= settling;
            content.push(element);
        }

        if animating {
            window.request_animation_frame();
        }

        div()
            .w(px(width))
            .h(px(height))
            .relative()
            .font_family(frame.font.clone())
            .text_color(palette.text)
            .children(content)
            .into_any_element()
    }

    /// One cell. The flag says whether its cover is still fading in.
    fn render_cell(
        &self,
        index: usize,
        layout: &GridLayout,
        top: f32,
        reflow: f32,
        frame: &Frame,
        cx: &mut Context<Self>,
    ) -> (AnyElement, bool) {
        let album = &self.albums[index];
        let palette = &frame.palette;
        let side = layout.cover;
        let mut fading = false;

        let mut cover = div()
            .size(px(side))
            .rounded(px(radius::COVER))
            .bg(placeholder(album.colors.primary))
            .shadow(theme::drop_shadow(10.0, 26.0, -12.0, 0.75));
        if let Some(loaded) = self.covers.get(&index) {
            let opacity = (frame.now.since(loaded.since) / Motion::COVER.seconds).min(1.0);
            fading = opacity < 1.0;
            cover = cover.child(
                img(loaded.image.clone())
                    .size(px(side))
                    .rounded(px(radius::COVER))
                    .object_fit(ObjectFit::Cover)
                    .opacity(Motion::COVER.easing.apply(opacity)),
            );
        }
        // A hairline that keeps dark covers apart from the dark ground.
        let cover = cover
            .child(div().absolute().inset_0().rounded(px(radius::COVER)).border_1().border_color(palette.white(0.07)));

        let title_color = if self.playing == Some(index) { palette.accent_soft } else { palette.text };
        let cell = div()
            .id(("album", index))
            .absolute()
            .left(px(layout.column_left(index % layout.cols)))
            .top(px(top))
            .w(px(side))
            .h(px(layout.cell_height()))
            .opacity(reflow)
            .cursor_pointer()
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                window.focus(&this.focus, cx);
                if event.click_count() >= 2 {
                    cx.emit(GridEvent::Play(index));
                } else {
                    this.activate(index, cx);
                }
            }))
            .child(cover.relative())
            .child(
                div()
                    .mt(px(9.0))
                    .h(px(text::BODY.line))
                    .text_size(px(text::BODY.size))
                    .line_height(px(text::BODY.line))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(title_color)
                    .truncate()
                    .child(album.title.clone()),
            )
            .child(
                div()
                    .h(px(text::SMALL.line))
                    .text_size(px(text::SMALL.size))
                    .line_height(px(text::SMALL.line))
                    .text_color(palette.text_3)
                    .truncate()
                    .child(album.artist.clone()),
            );
        (cell.into_any_element(), fading)
    }

    /// The panel of an album. The flag says whether its lines are still appearing.
    #[allow(clippy::too_many_arguments)]
    fn render_panel(
        &self,
        slot: usize,
        panel: &Panel,
        layout: &GridLayout,
        top: f32,
        shown: f32,
        frame: &Frame,
        cx: &mut Context<Self>,
    ) -> (AnyElement, bool) {
        let palette = &frame.palette;
        let album_index = panel.album;
        let album = &self.albums[album_index];
        let colors = PanelColors::of(album.colors);
        let width = layout.width - 2.0 * self.metrics.pad_x;
        let geometry = PanelGeometry::new(width, panel.lines.len());
        let white = |alpha: f32| palette.white(alpha);
        let age = frame.now.since(panel.shown_at);
        let reduce = Clock::global(cx).reduce_motion();
        // How far the content has appeared: the header first, then line after line.
        let appear = |delay: f32| if reduce { 1.0 } else { ((age - delay) / LINE_FADE).clamp(0.0, 1.0) };
        let stagger = LINES_STAGGER.min(0.3 / geometry.rows.max(1) as f32);
        let settling = !reduce && age < LINES_DELAY + geometry.rows as f32 * stagger + LINE_FADE;

        let mut children: Vec<AnyElement> = Vec::new();

        if geometry.cover > 0.0 {
            let image = self
                .large_cover
                .as_ref()
                .filter(|(owner, _)| *owner == album_index)
                .map(|(_, image)| image.clone())
                .or_else(|| self.covers.get(&album_index).map(|cover| cover.image.clone()));
            let mut cover = div()
                .absolute()
                .left(px(panel::PAD))
                .top(px(panel::PAD))
                .size(px(geometry.cover))
                .rounded(px(radius::COVER))
                .bg(placeholder(album.colors.primary))
                .shadow(theme::drop_shadow(16.0, 36.0, -10.0, 0.65));
            if let Some(image) = image {
                cover = cover
                    .child(img(image).size(px(geometry.cover)).rounded(px(radius::COVER)).object_fit(ObjectFit::Cover));
            }
            children.push(cover.into_any_element());
        }

        let text_left = geometry.text_left();
        let header_opacity = appear(0.0);
        let mut actions = div().flex().flex_none().gap(px(6.0)).child(
            Button::new(("play", album_index), "Play")
                .icon(Icon::Play)
                .style(ButtonStyle::Primary)
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(GridEvent::Play(album_index)))),
        );
        if geometry.all_actions {
            actions = actions
                .child(
                    Button::new(("next", album_index), "Next")
                        .on_click(cx.listener(move |_, _, _, cx| cx.emit(GridEvent::PlayNext(album_index)))),
                )
                .child(
                    Button::new(("queue", album_index), "Queue")
                        .on_click(cx.listener(move |_, _, _, cx| cx.emit(GridEvent::Enqueue(album_index)))),
                );
        }
        children.push(
            div()
                .absolute()
                .left(px(text_left))
                .right(px(panel::PAD))
                .top(px(panel::PAD))
                .opacity(header_opacity)
                .flex()
                .flex_col()
                .child(
                    div()
                        .flex()
                        .items_start()
                        .gap(px(12.0))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .h(px(panel::TITLE))
                                .font_family(frame.display_font.clone())
                                .font_weight(FontWeight::BOLD)
                                .text_size(px(text::HEADING.size))
                                .line_height(px(text::HEADING.line))
                                .truncate()
                                .child(album.title.clone()),
                        )
                        .child(actions),
                )
                .child(
                    div()
                        .mt(px(3.0))
                        .h(px(panel::META - 3.0))
                        .text_size(px(12.5))
                        .line_height(px(panel::META - 3.0))
                        .text_color(white(0.72))
                        .truncate()
                        .child(panel.details.meta.clone()),
                )
                .into_any_element(),
        );

        // Only the lines on screen are built, whatever the length of the album.
        let rows = geometry.visible_rows(top, shown, layout.height);
        let list_width = width - text_left - panel::PAD;
        let column_width = (list_width - (geometry.columns - 1) as f32 * panel::COLUMN_GAP) / geometry.columns as f32;
        for column in 0..geometry.columns {
            let lines = geometry.lines_in(column, rows.clone(), panel.lines.len());
            let left = text_left - 8.0 + column as f32 * (column_width + panel::COLUMN_GAP);
            for line_index in lines {
                let row = line_index - column * geometry.rows;
                let opacity = appear(LINES_DELAY + row as f32 * stagger);
                let line_top = geometry.list_top() + row as f32 * panel::LINE + (1.0 - opacity) * 6.0;
                let line = div()
                    .absolute()
                    .left(px(left))
                    .top(px(line_top))
                    .w(px(column_width + 16.0))
                    .h(px(panel::LINE))
                    .opacity(opacity)
                    .px(px(9.0))
                    .flex()
                    .items_center()
                    .gap(px(9.0))
                    .rounded(px(radius::ROW))
                    .text_size(px(text::BODY.size))
                    .line_height(px(text::BODY.line));
                let line = match &panel.lines[line_index] {
                    PanelLine::Disc(label) => line
                        .text_size(px(text::TINY.size))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(white(0.56))
                        .child(label.clone())
                        .child(div().flex_1().h(px(1.0)).bg(white(0.16)))
                        .into_any_element(),
                    PanelLine::Track(track_index) => {
                        let track_index = *track_index;
                        let track = &panel.details.tracks[track_index];
                        let playing = panel.details.playing == Some(track_index);
                        let number = div()
                            .w(px(16.0))
                            .flex_none()
                            .flex()
                            .justify_end()
                            .text_size(px(text::SMALL.size))
                            .font_features(tabular())
                            .text_color(white(0.5));
                        let number = if playing {
                            number.child(icon(Icon::Playing, 12.0, white(1.0)))
                        } else {
                            number.child(track.number.clone())
                        };
                        let mut title = div().flex_1().min_w_0().truncate().child(track.title.clone());
                        if playing {
                            title = title.font_weight(FontWeight::SEMIBOLD);
                        }
                        line.id(("track", slot * 100_000 + track_index))
                            .cursor_pointer()
                            .when(playing, |line| line.bg(white(0.17)))
                            .when(!playing, |line| {
                                line.hover(|style| style.bg(gpui::Rgba { r: 1.0, g: 1.0, b: 1.0, a: 0.08 }))
                            })
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(GridEvent::TrackActivated { album: album_index, track: track_index })
                            }))
                            .child(number)
                            .child(title)
                            .child(
                                div()
                                    .flex_none()
                                    .text_size(px(text::SMALL.size))
                                    .font_features(tabular())
                                    .text_color(white(0.58))
                                    .child(track.duration.clone()),
                            )
                            .into_any_element()
                    }
                };
                children.push(line);
            }
        }

        let background =
            linear_gradient(105.0, linear_color_stop(colors.start, 0.0), linear_color_stop(colors.end, 1.0))
                .color_space(ColorSpace::Oklab);
        let left = self.metrics.pad_x;
        // The notch that joins the panel to the cover it belongs to.
        let notch_x = layout.cell_center_x(album_index) - left;
        let notch_color = colors.at(notch_x / width.max(1.0));
        let notch_shown = (shown / 40.0).min(1.0);
        let notch = canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                let base = bounds.origin.y;
                let center = bounds.origin.x + px(notch_x);
                let mut path = PathBuilder::fill();
                path.move_to(point(center, base - px(10.0 * notch_shown)));
                path.line_to(point(center + px(12.0), base + px(1.0)));
                path.line_to(point(center - px(12.0), base + px(1.0)));
                path.close();
                if let Ok(path) = path.build() {
                    window.paint_path(path, gpui::Rgba { a: notch_color.a + 0.15, ..notch_color });
                }
            },
        )
        .absolute()
        .left_0()
        .top_0()
        .size_full();

        let element = div()
            .absolute()
            .left(px(left))
            .top(px(top))
            .w(px(width))
            .h(px(shown))
            .child(notch)
            .child(
                div()
                    .size_full()
                    .rounded(px(radius::CARD))
                    .overflow_hidden()
                    .bg(background)
                    .border_1()
                    .border_color(white(0.14))
                    .shadow(theme::drop_shadow(24.0, 50.0, -24.0, 0.8))
                    // Clicks on the panel do not reach the grid below it.
                    .occlude()
                    .child(div().relative().w_full().h(px(geometry.height)).children(children)),
            )
            .into_any_element();
        (element, settling)
    }
}

impl Render for AlbumGrid {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let entity: Entity<Self> = cx.entity();
        div()
            .id("album-grid")
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus)
            .size_full()
            .overflow_hidden()
            .on_action(cx.listener(Self::move_left))
            .on_action(cx.listener(Self::move_right))
            .on_action(cx.listener(Self::move_down))
            .on_action(cx.listener(Self::move_up))
            .on_action(cx.listener(Self::half_page_down))
            .on_action(cx.listener(Self::half_page_up))
            .on_action(cx.listener(Self::jump_to_start))
            .on_action(cx.listener(Self::jump_to_end))
            .on_action(cx.listener(Self::toggle_album))
            .on_action(cx.listener(Self::close_album))
            .on_scroll(cx.listener(Self::on_scroll))
            .child(sized(move |bounds, window, cx| entity.update(cx, |this, cx| this.build(bounds, window, cx))))
    }
}

/// A colour for an album whose cover is unknown, derived from its position so that
/// neighbours differ.
pub fn fallback_colors(index: usize) -> CoverColors {
    CoverColors::single(Rgb::from_hsl((index as f32 * 47.0) % 360.0, 0.35, 0.3))
}
