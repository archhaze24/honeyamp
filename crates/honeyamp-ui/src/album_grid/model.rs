//! The state of the album grid and everything that changes it, apart from GPUI:
//! which tiles there are, which is selected, open, scrolled to and has its cover, and
//! where the keyboard cursor is inside an open panel.
//!
//! The view in the parent module draws this state and turns input into calls. Every
//! call takes the clock and the moment it happens at, so that the behaviour can be
//! tested frame by frame, and leaves what the owner should hear about in an event
//! queue that the view empties.

use std::{
    collections::{HashMap, HashSet},
    ops::Range,
    sync::Arc,
};

use gpui::{RenderImage, ScrollDelta};

use super::{
    AlbumKey, GridAlbum, GridEvent, GridFocus, GridStep,
    layout::{self, GridLayout, GridMetrics, PanelSlot},
    panel::{self, AlbumDetails, GroupDetails, GroupGeometry, PanelGeometry, PanelLine},
};
use crate::{
    motion::{Clock, Motion, Spring, Time, Tween, lerp},
    tint::CoverColors,
};

/// Rows beyond the viewport that count as nearby.
const NEARBY_ROWS: usize = 2;
/// Albums beside those on screen in the row of an open group that count as nearby.
const NEARBY_STRIP: usize = 3;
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

/// An album's track list in a panel, with the keyboard's place in it.
pub(super) struct AlbumBody {
    pub key: AlbumKey,
    pub details: AlbumDetails,
    pub lines: Vec<PanelLine>,
    /// The track under the keyboard cursor, an index into the tracks.
    pub cursor: usize,
    /// The link of the line under the title under the cursor, counted among links.
    pub link: usize,
    /// When the content was put in: its lines appear one after the other.
    pub shown_at: Time,
}

impl AlbumBody {
    fn new(key: AlbumKey, details: AlbumDetails, now: Time) -> Self {
        let lines = panel::lines(&details.tracks);
        // The cursor starts on the playing track, or else on the first.
        let cursor = details.playing.unwrap_or(0).min(details.tracks.len().saturating_sub(1));
        Self { key, details, lines, cursor, link: 0, shown_at: now }
    }

    /// Takes new details of the same album: the lines stay on screen, the cursor in
    /// its place.
    fn refresh(&mut self, details: AlbumDetails) {
        self.lines = panel::lines(&details.tracks);
        self.cursor = self.cursor.min(details.tracks.len().saturating_sub(1));
        self.link = self.link.min(link_count(&details).saturating_sub(1));
        self.details = details;
    }

    /// The line the cursor is on.
    fn cursor_line(&self) -> Option<usize> {
        self.lines.iter().position(|line| *line == PanelLine::Track(self.cursor))
    }
}

/// The number of links in the line under an album's title.
fn link_count(details: &AlbumDetails) -> usize {
    details.meta.iter().filter(|part| part.link.is_some()).count()
}

/// Keeps what the content of a panel that opens again for the same tile had: the
/// lines on screen and the cursor of an album, the place in the row of a group and
/// the album opened in it, if the group still has it.
fn merge_content(content: &mut Content, previous: Content) {
    match (content, previous) {
        (Content::Album(new), Content::Album(mut old)) => {
            old.refresh(new.details.clone());
            *new = old;
        }
        (Content::Group(new), Content::Group(old)) => {
            new.selected = old.selected.min(new.details.albums.len().saturating_sub(1));
            new.scroll = old.scroll;
            new.open = old.open.and_then(|(_, body)| {
                let index = new.details.albums.iter().position(|candidate| candidate.key == body.key)?;
                Some((index, body))
            });
        }
        _ => {}
    }
}

/// The albums of an open group and the one opened among them.
pub(super) struct GroupBody {
    pub details: GroupDetails,
    /// The album of the row under the cursor.
    pub selected: usize,
    /// How far the row of albums is scrolled.
    pub scroll: Spring,
    /// The album opened among them, with its index in the row.
    pub open: Option<(usize, AlbumBody)>,
}

/// What a panel shows.
pub(super) enum Content {
    Album(AlbumBody),
    Group(GroupBody),
}

/// The panel of an open or closing tile.
pub(super) struct Panel {
    pub key: AlbumKey,
    /// The tile's index in the grid.
    pub album: usize,
    pub content: Content,
    /// Height the panel had when its current animation started.
    pub from_height: f32,
    /// Progress from `from_height` to the panel's full height, or to zero when closing.
    pub progress: Tween,
    pub closing: bool,
    /// When the current content was put in: its header appears from then.
    pub shown_at: Time,
}

impl Panel {
    /// The height of the content at rest, for a panel `width` wide.
    pub fn rest_height(&self, width: f32) -> f32 {
        match &self.content {
            Content::Album(body) => PanelGeometry::new(width, &body.lines, true).height,
            Content::Group(group) => {
                GroupGeometry::new(width, group.open.as_ref().map(|(_, body)| body.lines.as_slice())).height
            }
        }
    }

    /// The room the panel takes: now, and when its animation has finished.
    pub fn heights(&self, now: Time, width: f32, row_gap: f32) -> (f32, f32) {
        let rest = if self.closing { 0.0 } else { self.rest_height(width) + row_gap };
        (lerp(self.from_height, rest, self.progress.value(now)), rest)
    }

    /// The album whose tracks the keyboard can walk: the album of the panel, or the
    /// one opened in a group.
    pub fn album_body(&self) -> Option<&AlbumBody> {
        match &self.content {
            Content::Album(body) => Some(body),
            Content::Group(group) => group.open.as_ref().map(|(_, body)| body),
        }
    }

    fn album_body_mut(&mut self) -> Option<&mut AlbumBody> {
        match &mut self.content {
            Content::Album(body) => Some(body),
            Content::Group(group) => group.open.as_mut().map(|(_, body)| body),
        }
    }

    pub fn group(&self) -> Option<&GroupBody> {
        match &self.content {
            Content::Group(group) => Some(group),
            Content::Album(_) => None,
        }
    }

    fn group_mut(&mut self) -> Option<&mut GroupBody> {
        match &mut self.content {
            Content::Group(group) => Some(group),
            Content::Album(_) => None,
        }
    }

    /// The top of the album's track list from the top of the panel, and the
    /// geometry of that list, for a panel `width` wide.
    pub fn album_frame(&self, width: f32) -> Option<(f32, PanelGeometry)> {
        match &self.content {
            Content::Album(body) => Some((0.0, PanelGeometry::new(width, &body.lines, true))),
            Content::Group(group) => {
                let (_, body) = group.open.as_ref()?;
                let geometry = GroupGeometry::new(width, Some(&body.lines));
                Some((geometry.album_top, geometry.album?))
            }
        }
    }
}

/// Where a cell is on screen: its left and top edges from the viewport's, and the
/// side of its cover.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Place {
    pub left: f32,
    pub top: f32,
    pub side: f32,
}

impl Place {
    /// The place `t` of the way from this one to `to`.
    fn towards(self, to: Place, t: f32) -> Place {
        Place { left: lerp(self.left, to.left, t), top: lerp(self.top, to.top, t), side: lerp(self.side, to.side, t) }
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
    /// The albums whose covers make up the tiles of groups.
    collage_keys: HashSet<AlbumKey>,
    pub metrics: GridMetrics,

    pub selected: usize,
    pub playing: Option<AlbumKey>,
    /// The tile of the group the playing album belongs to.
    pub playing_group: Option<AlbumKey>,
    pub covers: HashMap<AlbumKey, Cover>,
    pub large_cover: Option<(AlbumKey, Arc<RenderImage>)>,

    pub scroll: ScrollMotion,
    /// Offset of the selection ring from the selected cell; it springs to zero.
    pub ring: (Spring, Spring),
    /// At most one panel per row: the open one, and the ones closing elsewhere.
    pub panels: Vec<Panel>,
    /// After the column count changed: how far the cells have glided to their new
    /// places, and where those on screen were before.
    pub reflow: Tween,
    reflow_from: HashMap<usize, Place>,
    /// The width the grid was laid out for when its container started to change
    /// width; kept until the change is over.
    frozen_width: Option<f32>,

    /// Viewport size and column count of the last frame.
    pub viewport: (f32, f32),
    pub cols: usize,
    /// Whether the selection still has to be brought into view (at startup and after
    /// a programmatic selection before the first layout).
    reveal_pending: bool,
    /// Whether the selected row was on screen in the last frame.
    selection_on_screen: bool,
    /// Where the keyboard cursor is: on the tiles or inside the open panel.
    focus: GridFocus,
    /// The tiles on screen and nearby, and the albums nearby in the row of an open
    /// group, last reported.
    ranges: Option<(Range<usize>, Range<usize>, Range<usize>)>,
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

fn collage_keys(albums: &[GridAlbum]) -> HashSet<AlbumKey> {
    albums.iter().flat_map(|album| album.collage.iter().copied()).collect()
}

impl Model {
    pub fn new(albums: Vec<GridAlbum>) -> Self {
        Self {
            index: key_index(&albums),
            collage_keys: collage_keys(&albums),
            albums,
            metrics: GridMetrics::default(),
            selected: 0,
            playing: None,
            playing_group: None,
            covers: HashMap::new(),
            large_cover: None,
            scroll: ScrollMotion::Spring(Spring::rest(0.0)),
            ring: (Spring::rest(0.0), Spring::rest(0.0)),
            panels: Vec::new(),
            reflow: Tween::fixed(1.0),
            reflow_from: HashMap::new(),
            frozen_width: None,
            viewport: (0.0, 0.0),
            cols: 0,
            reveal_pending: true,
            selection_on_screen: false,
            focus: GridFocus::Tiles,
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
        self.open_panel().map(|panel| panel.key)
    }

    /// The place of the first album on screen in the last frame.
    pub fn first_visible(&self) -> usize {
        self.ranges.as_ref().map_or(0, |(visible, _, _)| visible.start)
    }

    fn open_index(&self) -> Option<usize> {
        self.open_panel().map(|panel| panel.album)
    }

    pub fn open_panel(&self) -> Option<&Panel> {
        self.panels.iter().find(|panel| !panel.closing)
    }

    fn open_panel_mut(&mut self) -> Option<&mut Panel> {
        self.panels.iter_mut().find(|panel| !panel.closing)
    }

    /// Whether the grid wants the cover of this album: a tile's own, one of a
    /// collage, or one of the albums of an open group.
    pub fn wants_cover(&self, key: AlbumKey) -> bool {
        self.index.contains_key(&key)
            || self.collage_keys.contains(&key)
            || self
                .panels
                .iter()
                .filter_map(Panel::group)
                .any(|group| group.details.albums.iter().any(|album| album.key == key))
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
            self.collage_keys = collage_keys(&albums);
            self.albums = albums;
            return;
        }
        let anchor = self.anchor(now);
        let selected_key = self.selected_key();
        self.albums = albums;
        self.index = key_index(&self.albums);
        self.collage_keys = collage_keys(&self.albums);

        // Closing panels simply go; the open one follows its album or closes.
        self.panels.retain(|panel| !panel.closing);
        let mut closed = Vec::new();
        let index = &self.index;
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
        if !closed.is_empty() {
            self.focus = GridFocus::Tiles;
        }
        self.events.extend(closed.into_iter().map(GridEvent::Closed));
        let covers = std::mem::take(&mut self.covers);
        self.covers = covers.into_iter().filter(|(key, _)| self.wants_cover(*key)).collect();
        if self.large_cover.as_ref().is_some_and(|(key, _)| !self.index.contains_key(key)) {
            self.large_cover = None;
        }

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

    /// Selects the first tile and shows the top of the grid at once, without an
    /// animation: for a list that has been replaced by another, such as a new filter.
    pub fn jump_to_first(&mut self, now: Time) -> bool {
        let previous = self.selected_key();
        self.selected = 0;
        self.ring = (Spring::rest(0.0), Spring::rest(0.0));
        let top = match (self.layout(now), self.open_index()) {
            (Some(layout), Some(open)) if layout.row_of(open) == 0 => {
                Self::scroll_for_open_row(&layout, 0, 0.0).min(layout.row_top(0, true))
            }
            _ => 0.0,
        };
        self.scroll = ScrollMotion::Spring(Spring::rest(top));
        if let Some(key) = self.selected_key()
            && Some(key) != previous
        {
            self.events.push(GridEvent::Selected(key));
        }
        true
    }

    pub fn set_metrics(&mut self, metrics: GridMetrics) {
        self.metrics = metrics;
        // The selection stays in view whatever the new sizes.
        self.reveal_pending = true;
    }

    pub fn set_playing(&mut self, key: Option<AlbumKey>, group: Option<AlbumKey>) -> bool {
        let changed = self.playing != key || self.playing_group != group;
        self.playing = key;
        self.playing_group = group;
        changed
    }

    pub fn set_playing_track(&mut self, key: AlbumKey, track: Option<usize>) -> bool {
        let mut changed = false;
        for body in self.panels.iter_mut().filter_map(Panel::album_body_mut).filter(|body| body.key == key) {
            changed |= body.details.playing != track;
            body.details.playing = track;
        }
        changed
    }

    pub fn set_colors(&mut self, key: AlbumKey, colors: CoverColors) -> bool {
        let mut changed = false;
        if let Some(index) = self.index_of(key) {
            let album = &mut self.albums[index];
            changed |= album.colors != colors;
            album.colors = colors;
        }
        for group in self.panels.iter_mut().filter_map(Panel::group_mut) {
            for album in group.details.albums.iter_mut().filter(|album| album.key == key) {
                changed |= album.colors != colors;
                album.colors = colors;
            }
        }
        changed
    }

    /// Gives an album its cover. The same image again changes nothing; a new one
    /// replaces the old, which is freed once nothing else holds it.
    pub fn set_cover(&mut self, key: AlbumKey, image: Arc<RenderImage>, now: Time) -> bool {
        if !self.wants_cover(key) {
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

    /// Scrolls the row of albums of the open group sideways. Returns whether it is
    /// there to scroll.
    pub fn scroll_strip_by(&mut self, delta: ScrollDelta, clock: &Clock, now: Time) -> bool {
        let strip = GroupGeometry::strip_width(self.panel_width());
        let Some(group) = self.open_panel_mut().and_then(Panel::group_mut) else { return false };
        let max = GroupGeometry::strip_max_scroll(group.details.albums.len(), strip);
        match delta {
            ScrollDelta::Pixels(delta) => {
                // A sideways swipe, or a vertical one where there is no sideways motion.
                let moved = if delta.x != gpui::px(0.0) { delta.x } else { delta.y };
                group.scroll = Spring::rest((group.scroll.value(now) - f32::from(moved)).clamp(0.0, max));
            }
            ScrollDelta::Lines(delta) => {
                let moved = if delta.x != 0.0 { delta.x } else { delta.y };
                let goal = (group.scroll.target() - moved * WHEEL_LINE * 2.0).clamp(0.0, max);
                clock.spring_to_at(now, &mut group.scroll, goal, Spring::SCROLL);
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

    // ---- the cursor inside the open panel ------------------------------------------

    /// Where the keyboard cursor is, as far as the open panel allows.
    pub fn focus(&self) -> GridFocus {
        let Some(panel) = self.open_panel() else { return GridFocus::Tiles };
        match self.focus {
            GridFocus::Tracks if panel.album_body().is_some_and(|body| !body.details.tracks.is_empty()) => {
                GridFocus::Tracks
            }
            GridFocus::Meta if panel.album_body().is_some_and(|body| link_count(&body.details) > 0) => GridFocus::Meta,
            GridFocus::Strip if panel.group().is_some_and(|group| !group.details.albums.is_empty()) => GridFocus::Strip,
            _ => GridFocus::Tiles,
        }
    }

    /// The album whose tracks the cursor walks and the track under it, if the album
    /// has tracks.
    pub fn track_cursor(&self) -> Option<(AlbumKey, usize)> {
        let body = self.open_panel()?.album_body()?;
        (!body.details.tracks.is_empty()).then_some((body.key, body.cursor))
    }

    /// The album of the open group under the cursor of its row.
    pub fn strip_selection(&self) -> Option<AlbumKey> {
        let group = self.open_panel()?.group()?;
        group.details.albums.get(group.selected).map(|album| album.key)
    }

    /// The album whose line under the title the cursor is on, and the link's id.
    pub fn meta_cursor(&self) -> Option<(AlbumKey, u64)> {
        let body = self.open_panel()?.album_body()?;
        let link = body.details.meta.iter().filter_map(|part| part.link).nth(body.link)?;
        Some((body.key, link))
    }

    /// Half the track lines that fit the viewport, for paging through a long album.
    pub fn half_track_page(&self) -> isize {
        ((self.viewport.1 / panel::LINE / 2.0).floor() as isize).max(1)
    }

    /// Moves the cursor of the open album by `delta` tracks, stopping at the first
    /// and the last, and scrolls it into view.
    pub fn move_track_cursor(&mut self, delta: isize, clock: &Clock, now: Time) -> bool {
        let Some(body) = self.open_panel_mut().and_then(Panel::album_body_mut) else { return false };
        let Some(last) = body.details.tracks.len().checked_sub(1) else { return false };
        let target = (body.cursor as isize).saturating_add(delta).clamp(0, last as isize) as usize;
        if target == body.cursor {
            return false;
        }
        body.cursor = target;
        self.reveal_track_cursor(clock, now);
        true
    }

    /// Scrolls so that a band of the open panel (from `top`, `height` high, in the
    /// panel's coordinates) is in view, with `margin` of room around it.
    fn reveal_in_panel(&mut self, top: f32, height: f32, margin: f32, clock: &Clock, now: Time) {
        let (Some(layout), Some(panel)) = (self.layout(now), self.open_panel()) else { return };
        let top = layout.panel_top(layout.row_of(panel.album), true) + top;
        let (current, clear) = (self.scroll.target(), layout.clear_height());
        let goal = if top - margin < current {
            top - margin
        } else if top + height + margin > current + clear {
            top + height + margin - clear
        } else {
            return;
        };
        self.spring_scroll_to(goal.clamp(0.0, layout.max_scroll(true)), clock, now);
    }

    /// Scrolls so that the cursor line of the open album is in view, with a line of
    /// room around it.
    fn reveal_track_cursor(&mut self, clock: &Clock, now: Time) {
        let width = self.panel_width();
        let Some(panel) = self.open_panel() else { return };
        let (Some(body), Some((album_top, geometry))) = (panel.album_body(), panel.album_frame(width)) else {
            return;
        };
        let Some(line) = body.cursor_line() else { return };
        let (_, row) = geometry.place(line);
        let top = album_top + geometry.list_top() + row as f32 * panel::LINE;
        self.reveal_in_panel(top, panel::LINE, panel::LINE, clock, now);
    }

    /// Scrolls so that the title and its line of the open album are in view.
    fn reveal_meta(&mut self, clock: &Clock, now: Time) {
        let width = self.panel_width();
        let Some((album_top, _)) = self.open_panel().and_then(|panel| panel.album_frame(width)) else { return };
        self.reveal_in_panel(album_top, panel::PAD + panel::TITLE + panel::META, panel::LINE, clock, now);
    }

    /// Scrolls so that the row of albums of the open group is in view, and the
    /// selected album within the row.
    fn reveal_strip(&mut self, clock: &Clock, now: Time) {
        let width = self.panel_width();
        let strip = GroupGeometry::strip_width(width);
        if let Some(group) = self.open_panel_mut().and_then(Panel::group_mut) {
            let count = group.details.albums.len();
            if let Some(goal) = GroupGeometry::strip_reveal(group.selected, count, strip, group.scroll.target()) {
                clock.spring_to_at(now, &mut group.scroll, goal, Spring::SCROLL);
            }
        }
        let top = GroupGeometry::new(width, None).strip_top;
        self.reveal_in_panel(top, panel::STRIP_COVER + panel::STRIP_CAPTION, panel::PAD, clock, now);
    }

    // ---- moving the cursor in space ------------------------------------------------

    /// Whether the keyboard cursor is in the track list of an open album.
    pub fn in_tracks(&self) -> bool {
        self.focus() == GridFocus::Tracks
    }

    /// Moves the keyboard cursor one step, across the covers and into and out of the
    /// open panel as things lie on screen. Returns whether it moved: `false` means it
    /// stands at the edge of the grid in that direction.
    pub fn step(&mut self, step: GridStep, clock: &Clock, now: Time) -> bool {
        match step {
            GridStep::Down => self.step_down(clock, now),
            GridStep::Up => self.step_up(clock, now),
            GridStep::Left => self.step_sideways(-1, clock, now),
            GridStep::Right => self.step_sideways(1, clock, now),
        }
    }

    /// Puts the cursor in the open album's track list, on `track`.
    fn enter_tracks(&mut self, track: usize, clock: &Clock, now: Time) -> bool {
        let Some(body) = self.open_panel_mut().and_then(Panel::album_body_mut) else { return false };
        if body.details.tracks.is_empty() {
            return false;
        }
        body.cursor = track.min(body.details.tracks.len() - 1);
        self.focus = GridFocus::Tracks;
        self.reveal_track_cursor(clock, now);
        true
    }

    /// The column of the open album's track list under the selected tile, as the
    /// cursor comes down or up into the list: the list's columns share the grid's
    /// width the way the tiles do.
    fn track_column_under_cursor(&self) -> usize {
        let width = self.panel_width();
        let Some((_, geometry)) = self.open_panel().and_then(|panel| panel.album_frame(width)) else { return 0 };
        let cols = self.cols.max(1);
        let place = (self.selected % cols) as f32 + 0.5;
        ((place / cols as f32 * geometry.columns as f32) as usize).min(geometry.columns.saturating_sub(1))
    }

    /// Puts the cursor in the open album's track list, in the column under the selected
    /// tile: on its first track coming from above, on its last coming from below.
    fn enter_tracks_column(&mut self, from_below: bool, clock: &Clock, now: Time) -> bool {
        let column = self.track_column_under_cursor();
        self.enter_tracks_in(column, from_below, clock, now)
    }

    /// Puts the cursor in column `column` of the open album's track list: on its first
    /// track, or on its last one `from_below`.
    fn enter_tracks_in(&mut self, column: usize, from_below: bool, clock: &Clock, now: Time) -> bool {
        let width = self.panel_width();
        let Some(panel) = self.open_panel() else { return false };
        let (Some(body), Some((_, geometry))) = (panel.album_body(), panel.album_frame(width)) else { return false };
        let lines = &body.lines[geometry.column(column)];
        let track = |line: &PanelLine| match line {
            PanelLine::Track(track) => Some(*track),
            PanelLine::Disc(_) => None,
        };
        let found = if from_below { lines.iter().rev().find_map(track) } else { lines.iter().find_map(track) };
        // An empty column (a short album) falls back to the list's own ends.
        let fallback = if from_below { body.details.tracks.len().checked_sub(1) } else { Some(0) };
        match found.or(fallback) {
            Some(track) => self.enter_tracks(track, clock, now),
            None => false,
        }
    }

    /// The track above (`-1`) or below (`1`) the cursor in its column of the track
    /// list, if there is one.
    fn track_in_column(&self, delta: isize) -> Option<usize> {
        let width = self.panel_width();
        let panel = self.open_panel()?;
        let (body, (_, geometry)) = (panel.album_body()?, panel.album_frame(width)?);
        let line = body.cursor_line()?;
        let (column, _) = geometry.place(line);
        let lines = geometry.column(column);
        let track = |line: &PanelLine| match line {
            PanelLine::Track(track) => Some(*track),
            PanelLine::Disc(_) => None,
        };
        if delta < 0 {
            body.lines[lines.start..line].iter().rev().find_map(track)
        } else {
            body.lines[line + 1..lines.end].iter().find_map(track)
        }
    }

    /// Puts the cursor on the row of albums of the open group.
    fn enter_strip(&mut self, clock: &Clock, now: Time) -> bool {
        let Some(group) = self.open_panel_mut().and_then(Panel::group_mut) else { return false };
        if group.details.albums.is_empty() {
            return false;
        }
        if let Some((open, _)) = group.open {
            group.selected = open;
        }
        group.selected = group.selected.min(group.details.albums.len() - 1);
        self.focus = GridFocus::Strip;
        self.reveal_strip(clock, now);
        true
    }

    /// Puts the cursor on the links under the open album's title.
    fn enter_meta(&mut self, clock: &Clock, now: Time) -> bool {
        let Some(body) = self.open_panel_mut().and_then(Panel::album_body_mut) else { return false };
        let links = link_count(&body.details);
        if links == 0 {
            return false;
        }
        body.link = body.link.min(links - 1);
        self.focus = GridFocus::Meta;
        self.reveal_meta(clock, now);
        true
    }

    /// Takes the cursor up out of the panel, to the open tile's row: on the tile in the
    /// selected tile's column, so that the next step up goes on through the grid.
    fn leave_panel(&mut self, clock: &Clock, now: Time) {
        self.focus = GridFocus::Tiles;
        let cols = self.cols.max(1);
        if let Some(album) = self.open_index() {
            let row_start = album / cols * cols;
            let target = (row_start + self.selected % cols).min(self.albums.len().saturating_sub(1));
            if target != self.selected {
                self.select(target, clock, now);
                return;
            }
        }
        if let Some(layout) = self.layout(now)
            && let Some(goal) = layout.scroll_to_reveal(layout.row_of(self.selected), self.scroll.target())
        {
            self.spring_scroll_to(goal, clock, now);
        }
    }

    /// From the bottom of the open panel to the cover below the selected one.
    fn leave_panel_down(&mut self, clock: &Clock, now: Time) -> bool {
        let cols = self.cols.max(1);
        let Some(album) = self.open_index() else { return false };
        let below = (album / cols + 1) * cols;
        if below >= self.albums.len() {
            return false;
        }
        self.focus = GridFocus::Tiles;
        let target = (below + self.selected % cols).min(self.albums.len() - 1);
        self.select(target, clock, now);
        true
    }

    fn is_group_open(&self) -> bool {
        self.open_panel().is_some_and(|panel| panel.group().is_some())
    }

    fn step_down(&mut self, clock: &Clock, now: Time) -> bool {
        let cols = self.cols.max(1);
        match self.focus() {
            // Down a column of the track list, and out below its last track.
            GridFocus::Tracks => match self.track_in_column(1) {
                Some(track) => self.enter_tracks(track, clock, now),
                None => self.leave_panel_down(clock, now),
            },
            // From the links or a group's albums, both at the top left, to the first track.
            GridFocus::Meta | GridFocus::Strip => {
                self.enter_tracks_in(0, false, clock, now) || self.leave_panel_down(clock, now)
            }
            GridFocus::Tiles => match self.open_index() {
                // From the open tile's row into the panel.
                Some(album) if self.selected / cols == album / cols => {
                    if self.is_group_open() {
                        self.enter_strip(clock, now)
                    } else {
                        self.enter_tracks_column(false, clock, now) || self.move_by_rows(1, clock, now)
                    }
                }
                _ => self.move_by_rows(1, clock, now),
            },
        }
    }

    fn step_up(&mut self, clock: &Clock, now: Time) -> bool {
        let cols = self.cols.max(1);
        match self.focus() {
            // Up a column of the track list, and out above its first track: to the
            // links under the title, the row of a group's albums, or the tile's row.
            GridFocus::Tracks => {
                if let Some(track) = self.track_in_column(-1) {
                    return self.enter_tracks(track, clock, now);
                }
                if self.enter_meta(clock, now) || self.enter_strip(clock, now) {
                    return true;
                }
                self.leave_panel(clock, now);
                true
            }
            GridFocus::Meta => {
                if !self.enter_strip(clock, now) {
                    self.leave_panel(clock, now);
                }
                true
            }
            GridFocus::Strip => {
                self.leave_panel(clock, now);
                true
            }
            GridFocus::Tiles => match self.open_index() {
                // From the row below the open tile into the bottom of its panel: the
                // last track of the column above the cursor, or a group's albums.
                Some(album) if self.selected / cols == album / cols + 1 => {
                    self.enter_tracks_column(true, clock, now)
                        || self.enter_strip(clock, now)
                        || self.move_by_rows(-1, clock, now)
                }
                _ => self.move_by_rows(-1, clock, now),
            },
        }
    }

    /// One step left (`-1`) or right (`1`): to the next cover in the row, the next
    /// album of an open group, the next link, or the track in the next column.
    fn step_sideways(&mut self, delta: isize, clock: &Clock, now: Time) -> bool {
        match self.focus() {
            GridFocus::Tracks => self.step_track_column(delta, clock, now),
            GridFocus::Meta => {
                let Some(body) = self.open_panel_mut().and_then(Panel::album_body_mut) else { return false };
                let target = body.link as isize + delta;
                if target < 0 || target as usize >= link_count(&body.details) {
                    return false;
                }
                body.link = target as usize;
                true
            }
            GridFocus::Strip => {
                let Some(group) = self.open_panel_mut().and_then(Panel::group_mut) else { return false };
                let target = group.selected as isize + delta;
                if target < 0 || target as usize >= group.details.albums.len() {
                    return false;
                }
                group.selected = target as usize;
                self.reveal_strip(clock, now);
                true
            }
            GridFocus::Tiles => {
                let Some(last) = self.albums.len().checked_sub(1) else { return false };
                let column = self.selected % self.cols.max(1);
                let at_edge =
                    if delta < 0 { column == 0 } else { column + 1 == self.cols.max(1) || self.selected == last };
                if at_edge {
                    return false;
                }
                let target = if delta < 0 { self.selected - 1 } else { self.selected + 1 };
                self.select(target, clock, now)
            }
        }
    }

    /// Moves the track cursor to the nearest track in the column of the track list
    /// to the left (`-1`) or right (`1`). Returns `false` when there is none.
    fn step_track_column(&mut self, delta: isize, clock: &Clock, now: Time) -> bool {
        let width = self.panel_width();
        let Some(panel) = self.open_panel_mut() else { return false };
        let Some((_, geometry)) = panel.album_frame(width) else { return false };
        let Some(body) = panel.album_body_mut() else { return false };
        let Some(line) = body.cursor_line() else { return false };
        let (column, row) = geometry.place(line);
        let column = column as isize + delta;
        if column < 0 || column as usize >= geometry.columns {
            return false;
        }
        let lines = geometry.column(column as usize);
        if lines.is_empty() {
            return false;
        }
        // The track on the same row, or the nearest one below it, or above it.
        let wanted = (lines.start + row).min(lines.end - 1);
        let track_at = |line: &PanelLine| match line {
            PanelLine::Track(track) => Some(*track),
            PanelLine::Disc(_) => None,
        };
        let found = body.lines[wanted..lines.end]
            .iter()
            .find_map(track_at)
            .or_else(|| body.lines[lines.start..wanted].iter().rev().find_map(track_at));
        let Some(track) = found else { return false };
        body.cursor = track;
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

    /// A click or Enter on a tile: opens it, or closes it if it is the open one.
    pub fn activate(&mut self, album: usize, clock: &Clock, now: Time) -> bool {
        let Some(key) = self.key_at(album) else { return false };
        self.select(album, clock, now);
        self.focus = GridFocus::Tiles;
        if self.open_index() == Some(album) {
            self.close(clock, now);
        } else {
            self.events.push(GridEvent::OpenRequested(key));
        }
        true
    }

    /// A click or Enter on an album of the open group: opens it under the row, or
    /// closes it if it is the open one.
    pub fn activate_strip(&mut self, index: usize, clock: &Clock, now: Time) -> bool {
        let Some(panel) = self.open_panel_mut() else { return false };
        let group_key = panel.key;
        let Some(group) = panel.group_mut() else { return false };
        let Some(album) = group.details.albums.get(index).map(|album| album.key) else { return false };
        group.selected = index;
        self.focus = GridFocus::Strip;
        self.reveal_strip(clock, now);
        let open = self.open_panel().and_then(Panel::group).and_then(|group| group.open.as_ref().map(|(i, _)| *i));
        if open == Some(index) {
            self.close_group_album(clock, now);
        } else {
            self.events.push(GridEvent::GroupAlbumOpenRequested { group: group_key, album });
        }
        true
    }

    /// Follows the link under the cursor in the line under the open album's title.
    pub fn activate_meta(&mut self) -> bool {
        let Some((album, link)) = self.meta_cursor() else { return false };
        self.events.push(GridEvent::LinkActivated { album, link });
        true
    }

    /// Follows the link `link` of the line under the title of `album`, clicked.
    pub fn click_meta(&mut self, album: AlbumKey, link: u64) {
        if let Some(body) = self.open_panel_mut().and_then(Panel::album_body_mut).filter(|body| body.key == album)
            && let Some(place) = body.details.meta.iter().filter_map(|part| part.link).position(|id| id == link)
        {
            body.link = place;
        }
        self.events.push(GridEvent::LinkActivated { album, link });
    }

    /// Opens the panel of an album with its tracks.
    pub fn open(&mut self, key: AlbumKey, details: AlbumDetails, clock: &Clock, now: Time) -> bool {
        let content = Content::Album(AlbumBody::new(key, details, now));
        self.open_content(key, content, clock, now)
    }

    /// Opens the panel of a group with its albums.
    pub fn open_group(&mut self, key: AlbumKey, details: GroupDetails, clock: &Clock, now: Time) -> bool {
        let content = Content::Group(GroupBody { details, selected: 0, scroll: Spring::rest(0.0), open: None });
        self.open_content(key, content, clock, now)
    }

    /// Opens an album of the open group `group` under its row of albums.
    pub fn open_group_album(
        &mut self,
        group: AlbumKey,
        album: AlbumKey,
        details: AlbumDetails,
        clock: &Clock,
        now: Time,
    ) -> bool {
        let (width, row_gap) = (self.panel_width(), self.metrics.row_gap);
        let Some(panel) = self.open_panel_mut().filter(|panel| panel.key == group) else { return false };
        let height = panel.heights(now, width, row_gap).0;
        let Some(body) = panel.group_mut() else { return false };
        let Some(index) = body.details.albums.iter().position(|candidate| candidate.key == album) else {
            return false;
        };
        match &mut body.open {
            Some((open, existing)) if existing.key == album => {
                *open = index;
                existing.refresh(details);
                return true;
            }
            open => *open = Some((index, AlbumBody::new(album, details, now))),
        }
        body.selected = index;
        panel.from_height = height;
        panel.progress = clock.tween_at(now, 0.0, 1.0, Motion::PANEL);
        self.reveal_strip(clock, now);
        self.reveal_group_album(clock, now);
        true
    }

    /// Scrolls so that the album opened in the open group is in view below the row of
    /// albums, as much of it as fits with the row.
    fn reveal_group_album(&mut self, clock: &Clock, now: Time) {
        let width = self.panel_width();
        let Some(layout) = self.layout(now) else { return };
        let Some(panel) = self.open_panel() else { return };
        let Some((_, body)) = panel.group().and_then(|group| group.open.as_ref()) else { return };
        let geometry = GroupGeometry::new(width, Some(&body.lines));
        let card = geometry.album.map_or(0.0, |album| album.height);
        let room = layout.clear_height() - 2.0 * panel::PAD;
        let band = (geometry.album_top + card - geometry.strip_top).min(room);
        self.reveal_in_panel(geometry.strip_top, band, panel::PAD, clock, now);
    }

    /// Closes the album opened in the open group, keeping the group open.
    pub fn close_group_album(&mut self, clock: &Clock, now: Time) -> bool {
        let (width, row_gap) = (self.panel_width(), self.metrics.row_gap);
        let Some(panel) = self.open_panel_mut() else { return false };
        let height = panel.heights(now, width, row_gap).0;
        let Some(group) = panel.group_mut() else { return false };
        if group.open.take().is_none() {
            return false;
        }
        panel.from_height = height;
        panel.progress = clock.tween_at(now, 0.0, 1.0, Motion::PANEL);
        if matches!(self.focus, GridFocus::Tracks | GridFocus::Meta) {
            self.focus = GridFocus::Strip;
        }
        true
    }

    /// Whether an album is open inside the open group.
    pub fn group_album_open(&self) -> bool {
        self.open_panel().and_then(Panel::group).is_some_and(|group| group.open.is_some())
    }

    /// Gives an open album new details (a new filter marks other tracks, say)
    /// without opening it again. Returns whether the album is open.
    pub fn refresh(&mut self, album: AlbumKey, details: AlbumDetails) -> bool {
        let mut found = false;
        for body in self.panels.iter_mut().filter_map(Panel::album_body_mut).filter(|body| body.key == album) {
            body.refresh(details.clone());
            found = true;
        }
        found
    }

    /// Opens a panel with `content` under the tile `key`.
    ///
    /// There is never more than one panel under a row. A tile of a row whose panel
    /// is open takes that panel over, which glides to its new height; a panel that is
    /// closing turns back from wherever it is. Panels of other rows close meanwhile.
    fn open_content(&mut self, key: AlbumKey, content: Content, clock: &Clock, now: Time) -> bool {
        let Some(album) = self.index_of(key) else { return false };
        // The keyboard stays inside only when the same tile opens again.
        if self.open_album() != Some(key) {
            self.focus = GridFocus::Tiles;
        }
        let progress = clock.tween_at(now, 0.0, 1.0, Motion::PANEL);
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
                content,
                from_height: 0.0,
                progress: Tween::fixed(1.0),
                closing: false,
                shown_at: Time(f64::MIN),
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
                let same = panel.key == key;
                if !same && !panel.closing {
                    self.events.push(GridEvent::Closed(panel.key));
                }
                if !same {
                    panel.shown_at = now;
                }
                let previous = std::mem::replace(&mut panel.content, content);
                if same {
                    merge_content(&mut panel.content, previous);
                }
                panel.key = key;
                panel.album = album;
                panel.from_height = height;
                panel.progress = progress;
                panel.closing = false;
            }
            None => {
                self.start_closing(now, clock, None);
                self.panels.push(Panel {
                    key,
                    album,
                    content,
                    from_height: 0.0,
                    progress,
                    closing: false,
                    shown_at: now,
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
        self.focus = GridFocus::Tiles;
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

    /// Notes where the cells on screen are before the columns change, so that they
    /// glide from there to their new places ([`Model::reflow_place`]) instead of
    /// jumping.
    fn remember_places(&mut self, now: Time, clock: &Clock) {
        let Some(layout) = self.layout(now) else { return };
        let scroll = self.scroll.value(now).clamp(0.0, layout.max_scroll(false));
        let previous = std::mem::take(&mut self.reflow_from);
        let progress = self.reflow.value(now);
        self.reflow_from = layout
            .albums_in(layout.visible_rows(scroll))
            .map(|index| {
                let here = Place {
                    left: layout.column_left(index % layout.cols),
                    top: layout.row_top(layout.row_of(index), false) - scroll,
                    side: layout.cover,
                };
                // A cell still gliding from an earlier change starts from where it is.
                let here = match previous.get(&index) {
                    Some(from) if progress < 1.0 => from.towards(here, progress),
                    _ => here,
                };
                (index, here)
            })
            .collect();
        self.reflow =
            if clock.reduce_motion() { Tween::fixed(1.0) } else { clock.tween_at(now, 0.0, 1.0, Motion::REFLOW) };
    }

    /// Where the cell of tile `index` is drawn while the columns change: between the
    /// place it had and `target`. Cells that were not on screen before fade in at their
    /// target instead; the second value is the cell's opacity.
    pub fn reflow_place(&self, index: usize, target: Place, now: Time) -> (Place, f32) {
        let progress = self.reflow.value(now);
        if progress >= 1.0 {
            return (target, 1.0);
        }
        match self.reflow_from.get(&index) {
            Some(from) => (from.towards(target, progress), 1.0),
            None => (target, progress),
        }
    }

    /// The covers worth loading for the tiles in `tiles`: their own, or those of
    /// their collages.
    fn cover_keys(&self, tiles: Range<usize>) -> impl Iterator<Item = AlbumKey> + '_ {
        self.albums[tiles].iter().flat_map(|album| {
            let own = album.collage.is_empty().then_some(album.key);
            own.into_iter().chain(album.collage.iter().copied())
        })
    }

    /// Brings the state up to date for a frame of the given size and returns its
    /// geometry. `hint` is the width the grid is about to gain or lose.
    pub fn prepare(&mut self, now: Time, width: f32, height: f32, hint: f32, clock: &Clock) -> Prepared {
        // While the container's width animates, the grid keeps one arrangement: the
        // one for the narrower end, so that nothing is hidden under what slides in and
        // the cells stay put while room opens beside them. It takes the final width
        // once the animation is over.
        let first_layout = self.cols == 0;
        let width = if hint.abs() > 0.5 {
            let start = *self.frozen_width.get_or_insert(if first_layout { width } else { self.viewport.0 });
            start.min(width + hint)
        } else {
            self.frozen_width = None;
            width
        };
        let cols = self.metrics.columns_for(width);
        let reflowed = !first_layout && cols != self.cols;
        let resized = !first_layout && (width, height) != self.viewport;
        if reflowed {
            self.remember_places(now, clock);
        }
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
        if self.reflow.done(now) && !self.reflow_from.is_empty() {
            self.reflow_from.clear();
        }
        // The rows of open groups glide too, and stay within their content when the
        // grid narrows.
        let strip = GroupGeometry::strip_width(width - 2.0 * self.metrics.pad_x);
        let mut strip_moving = false;
        for group in self.panels.iter_mut().filter_map(Panel::group_mut) {
            let max = GroupGeometry::strip_max_scroll(group.details.albums.len(), strip);
            if group.scroll.target() > max {
                group.scroll = Spring::rest(max);
            }
            strip_moving |= group.scroll.settle(now);
        }

        let scroll = self.scroll.value(now).clamp(0.0, layout.max_scroll(false));
        let visible = layout.visible_rows(scroll);
        let nearby = visible.start.saturating_sub(NEARBY_ROWS)..(visible.end + NEARBY_ROWS).min(layout.rows);
        let strip_nearby = self
            .open_panel()
            .and_then(Panel::group)
            .filter(|_| self.open_index().is_some_and(|open| nearby.contains(&layout.row_of(open))))
            .map_or(0..0, |group| {
                GroupGeometry::strip_visible(group.details.albums.len(), strip, group.scroll.value(now), NEARBY_STRIP)
            });
        let ranges = (layout.albums_in(visible.clone()), layout.albums_in(nearby), strip_nearby);
        if self.ranges.as_ref() != Some(&ranges) {
            let (on_screen, around, strip_range) = &ranges;
            let mut seen = HashSet::new();
            let strip_keys: Vec<AlbumKey> = self
                .open_panel()
                .and_then(Panel::group)
                .map(|group| group.details.albums[strip_range.clone()].iter().map(|album| album.key).collect())
                .unwrap_or_default();
            let keys = self
                .cover_keys(on_screen.clone())
                .chain(strip_keys)
                .chain(self.cover_keys(around.start..on_screen.start))
                .chain(self.cover_keys(on_screen.end.max(around.start)..around.end))
                .filter(|key| seen.insert(*key))
                .collect();
            self.events.push(GridEvent::RangeChanged { visible: on_screen.clone(), nearby: keys });
            self.ranges = Some(ranges);
        }
        self.selection_on_screen = !self.albums.is_empty() && visible.contains(&layout.row_of(self.selected));

        let moving = self.scroll.moving(now)
            || !self.reflow.done(now)
            || ring_moving
            || strip_moving
            || self.panels.iter().any(|panel| !panel.progress.done(now));
        Prepared { layout, scroll, visible, moving }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        album_grid::{AlbumTrack, GroupAlbum, MetaPart, TrackMark},
        images,
        tint::Rgb,
    };

    const WIDTH: f32 = 776.0;
    const HEIGHT: f32 = 600.0;

    fn album(key: u64) -> GridAlbum {
        GridAlbum {
            key: AlbumKey(key),
            title: format!("Album {key}").into(),
            artist: "Artist".into(),
            colors: CoverColors::single(Rgb::hex(0x804020)),
            collage: Vec::new(),
        }
    }

    fn albums(keys: impl IntoIterator<Item = u64>) -> Vec<GridAlbum> {
        keys.into_iter().map(album).collect()
    }

    fn details(tracks: usize) -> AlbumDetails {
        AlbumDetails {
            meta: vec![MetaPart::link("Artist", 1), MetaPart::link("1991", 2), MetaPart::text("9 tracks")],
            tracks: (0..tracks)
                .map(|number| AlbumTrack {
                    disc: 1,
                    number: number.to_string().into(),
                    title: "Track".into(),
                    duration: "3:00".into(),
                    mark: TrackMark::None,
                })
                .collect(),
            playing: None,
        }
    }

    fn group(albums: impl IntoIterator<Item = u64>) -> GroupDetails {
        GroupDetails {
            meta: "albums".into(),
            albums: albums
                .into_iter()
                .map(|key| GroupAlbum {
                    key: AlbumKey(key),
                    title: "Album".into(),
                    detail: "1999".into(),
                    colors: CoverColors::single(Rgb::hex(0x204080)),
                })
                .collect(),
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
        model.set_playing(Some(AlbumKey(40)), None);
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

        // The 6 tracks list in two columns of three. Down from the open row enters the
        // column under the cursor (column 2 of 5 is over the second one) at its top.
        assert!(model.step(GridStep::Down, &clock, at));
        assert!(model.in_tracks());
        assert_eq!(model.track_cursor(), Some((AlbumKey(7), 3)));
        assert!(model.step(GridStep::Down, &clock, at));
        assert!(model.step(GridStep::Down, &clock, at));
        assert_eq!(model.track_cursor(), Some((AlbumKey(7), 5)));
        // Down from the last track goes to the cover below the selected one.
        assert!(model.step(GridStep::Down, &clock, at));
        assert!(!model.in_tracks());
        assert_eq!(model.selected, 12);
        // Up from the row below comes back into the bottom of that column.
        assert!(model.step(GridStep::Up, &clock, at));
        assert!(model.in_tracks());
        assert_eq!(model.track_cursor(), Some((AlbumKey(7), 5)));
        assert!(model.move_track_cursor(isize::MIN, &clock, at));
        // Up from the first track goes to the links under the title, then out.
        assert!(model.step(GridStep::Up, &clock, at));
        assert_eq!(model.focus(), GridFocus::Meta);
        assert_eq!(model.meta_cursor(), Some((AlbumKey(7), 1)));
        assert!(model.step(GridStep::Right, &clock, at));
        assert_eq!(model.meta_cursor(), Some((AlbumKey(7), 2)));
        assert!(!model.step(GridStep::Right, &clock, at), "the plain text is no link");
        assert!(model.activate_meta());
        assert_eq!(model.take_events().last(), Some(&GridEvent::LinkActivated { album: AlbumKey(7), link: 2 }));
        // Out of the panel upwards lands on the open album's row, in the cursor's column.
        assert!(model.step(GridStep::Up, &clock, at));
        assert_eq!(model.focus(), GridFocus::Tiles);
        assert_eq!(model.selected, 7);
        assert!(model.step(GridStep::Up, &clock, at));
        assert_eq!(model.selected, 2, "and goes on up through the grid");
        model.select(6, &clock, at);
        assert!(model.step(GridStep::Down, &clock, at), "a neighbour in the open row also leads into the tracks");
        assert_eq!(model.track_cursor(), Some((AlbumKey(7), 0)), "column 1 of 5 is over the first column");
        assert!(model.step(GridStep::Up, &clock, at));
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

    /// Walks into an open album's track list from below and from above, in grids
    /// whose panels list the tracks in one, two and three columns, and checks that the
    /// cursor goes through the panel and on, never back and forth.
    #[test]
    fn the_track_list_is_walked_through_from_below_and_from_above() {
        for (width, tracks, expected_columns) in [(520.0, 9, 1), (WIDTH, 12, 2), (1100.0, 24, 3)] {
            let clock = Clock::new();
            let mut model = Model::new(albums(0..60));
            model.prepare(Time(0.0), width, HEIGHT, 0.0, &clock);
            let cols = model.cols;
            let at = Time(1.0);
            // The album in row 1, column 1 is open.
            let open = cols + 1;
            model.select(open, &clock, at);
            model.open(AlbumKey(open as u64), details(tracks), &clock, at);
            model.prepare(Time(2.0), width, HEIGHT, 0.0, &clock);
            let geometry = PanelGeometry::new(model.panel_width(), &panel::lines(&details(tracks).tracks), true);
            assert_eq!(geometry.columns, expected_columns, "{width}");
            for column in 0..cols {
                let under = ((column as f32 + 0.5) / cols as f32 * geometry.columns as f32) as usize;
                let lines = geometry.column(under);

                // From the row below: into the bottom of the column above the cursor,
                // up through it, out over the links to the album's row, and on up.
                model.select(2 * cols + column, &clock, at);
                assert!(model.step(GridStep::Up, &clock, at));
                assert_eq!(model.track_cursor(), Some((AlbumKey(open as u64), lines.end - 1)), "{width} {column}");
                for track in (lines.start..lines.end - 1).rev() {
                    assert!(model.step(GridStep::Up, &clock, at));
                    assert_eq!(model.track_cursor(), Some((AlbumKey(open as u64), track)));
                }
                assert!(model.step(GridStep::Up, &clock, at));
                assert_eq!(model.focus(), GridFocus::Meta);
                assert!(model.step(GridStep::Up, &clock, at));
                assert_eq!((model.focus(), model.selected), (GridFocus::Tiles, cols + column), "the album's row");
                assert!(model.step(GridStep::Up, &clock, at));
                assert_eq!(model.selected, column, "on up through the grid");

                // From the album's row: into the top of the column under the cursor,
                // down through it and out to the row below.
                model.select(cols + column, &clock, at);
                assert!(model.step(GridStep::Down, &clock, at));
                assert_eq!(model.track_cursor(), Some((AlbumKey(open as u64), lines.start)), "{width} {column}");
                for track in lines.start + 1..lines.end {
                    assert!(model.step(GridStep::Down, &clock, at));
                    assert_eq!(model.track_cursor(), Some((AlbumKey(open as u64), track)));
                }
                assert!(model.step(GridStep::Down, &clock, at));
                assert_eq!((model.focus(), model.selected), (GridFocus::Tiles, 2 * cols + column), "the row below");
            }
            // Sideways steps go from column to column, keeping the row.
            if geometry.columns > 1 {
                model.select(cols, &clock, at);
                assert!(model.step(GridStep::Down, &clock, at));
                assert_eq!(model.track_cursor(), Some((AlbumKey(open as u64), 0)));
                for column in 1..geometry.columns {
                    assert!(model.step(GridStep::Right, &clock, at));
                    assert_eq!(model.track_cursor(), Some((AlbumKey(open as u64), geometry.column(column).start)));
                }
                assert!(!model.step(GridStep::Right, &clock, at), "the last column is the edge");
            }
        }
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
        assert_eq!(model.track_cursor(), Some((AlbumKey(2), 15)), "the top of the second column");
        model.move_track_cursor(-12, &clock, at);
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

    #[test]
    fn a_group_opens_its_albums_and_an_album_among_them() {
        let (mut model, clock) = grid();
        let at = Time(1.0);
        model.select(7, &clock, at);
        model.open_group(AlbumKey(7), group(1000..1012), &clock, at);
        model.prepare(Time(2.0), WIDTH, HEIGHT, 0.0, &clock);
        let closed_height = panel_height(&model, Time(2.0));
        // The covers of the albums on screen in the row are wanted.
        let ranged = model.take_events().into_iter().find_map(|event| match event {
            GridEvent::RangeChanged { nearby, .. } => Some(nearby),
            _ => None,
        });
        assert!(ranged.expect("a range is reported").contains(&AlbumKey(1000)));
        assert!(model.wants_cover(AlbumKey(1003)));

        // Down enters the row of albums, sideways walks it.
        assert!(model.step(GridStep::Down, &clock, at));
        assert_eq!(model.focus(), GridFocus::Strip);
        assert_eq!(model.strip_selection(), Some(AlbumKey(1000)));
        assert!(!model.step(GridStep::Left, &clock, at));
        assert!(model.step(GridStep::Right, &clock, at));
        assert_eq!(model.strip_selection(), Some(AlbumKey(1001)));
        // Enter asks for the album, which opens under the row.
        assert!(model.activate_strip(1, &clock, at));
        assert_eq!(
            model.take_events(),
            vec![GridEvent::GroupAlbumOpenRequested { group: AlbumKey(7), album: AlbumKey(1001) }]
        );
        assert!(model.open_group_album(AlbumKey(7), AlbumKey(1001), details(5), &clock, Time(2.0)));
        assert!(panel_height(&model, Time(4.0)) > closed_height, "the panel grows for the tracks");
        // Down goes into its tracks, up through the links back to the row.
        assert!(model.step(GridStep::Down, &clock, at));
        assert_eq!(model.track_cursor(), Some((AlbumKey(1001), 0)));
        assert!(model.step(GridStep::Up, &clock, at));
        assert_eq!(model.focus(), GridFocus::Meta);
        assert!(model.step(GridStep::Up, &clock, at));
        assert_eq!(model.focus(), GridFocus::Strip);
        assert!(model.step(GridStep::Up, &clock, at));
        assert_eq!(model.focus(), GridFocus::Tiles);
        // From the row below, up lands on the last track of the opened album.
        model.select(12, &clock, at);
        assert!(model.step(GridStep::Up, &clock, at));
        assert_eq!(model.track_cursor(), Some((AlbumKey(1001), 4)));
        // Enter on the opened album again closes it; the group stays open.
        assert!(model.activate_strip(1, &clock, Time(5.0)));
        assert!(!model.group_album_open());
        assert_eq!(model.open_album(), Some(AlbumKey(7)));
        assert_eq!(model.focus(), GridFocus::Strip);
    }

    #[test]
    fn collages_ask_for_the_covers_they_show() {
        let clock = Clock::new();
        let mut tiles = albums(0..10);
        tiles[0].collage = vec![AlbumKey(100), AlbumKey(101)];
        let mut model = Model::new(tiles);
        model.prepare(Time(0.0), WIDTH, HEIGHT, 0.0, &clock);
        let nearby = model
            .take_events()
            .into_iter()
            .find_map(|event| match event {
                GridEvent::RangeChanged { nearby, .. } => Some(nearby),
                _ => None,
            })
            .expect("a range is reported");
        assert_eq!(&nearby[..3], &[AlbumKey(100), AlbumKey(101), AlbumKey(1)]);
        assert!(model.set_cover(AlbumKey(101), image(), Time(1.0)));
        assert!(!model.set_cover(AlbumKey(555), image(), Time(1.0)), "nothing shows that one");
    }

    #[test]
    fn a_jump_to_the_first_tile_is_instant() {
        let (mut model, clock) = grid();
        model.select(40, &clock, Time(0.0));
        model.prepare(Time(2.0), WIDTH, HEIGHT, 0.0, &clock);
        model.take_events();
        assert!(model.jump_to_first(Time(2.0)));
        assert_eq!(model.selected, 0);
        assert_eq!(model.scroll.value(Time(2.0)), 0.0);
        assert_eq!(model.take_events(), vec![GridEvent::Selected(AlbumKey(0))]);
    }
}
