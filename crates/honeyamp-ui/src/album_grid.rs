//! The album grid: covers in rows, and an album that opens in place.
//!
//! The grid is virtualized by hand. Rows have one height, an open album adds a panel
//! of known height under its row, and every frame only the rows, panel lines and
//! covers that intersect the viewport become elements at absolute positions (see
//! [`layout`]). Scrolling, the panel's height and the selection ring are values
//! interpolated here, per frame, because the positions of everything below a panel
//! depend on them.
//!
//! The grid owns no library data. It is given albums under keys the owner chooses
//! ([`AlbumKey`]), titles, colours and, when they arrive, covers; it says which
//! albums are near the viewport ([`GridEvent::RangeChanged`]) so that the owner can
//! load and release covers, and it asks for the tracks of an album the user opens
//! ([`GridEvent::OpenRequested`]). Everything that names an album, in either
//! direction, names it by its key: an answer that arrives after the albums have
//! changed can never reach the wrong one.

pub mod layout;
mod model;
mod panel;

use std::{ops::Range, sync::Arc};

use gpui::{
    AnyElement, App, Bounds, ClickEvent, ColorSpace, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight,
    KeyBinding, ObjectFit, PathBuilder, Pixels, RenderImage, ScrollEvent, SharedString, Window, actions, canvas, div,
    img, linear_color_stop, linear_gradient, point, prelude::*, px,
};

pub use layout::{GridLayout, GridMetrics, PanelSlot};
use model::{Model, Panel};
pub use panel::{AlbumDetails, AlbumTrack};
use panel::{PanelGeometry, PanelLine, ink};

use crate::{
    controls::{Button, ButtonStyle},
    icon::{Icon, icon},
    images::ImageStore,
    motion::{Clock, Motion},
    sized::{WidthHint, sized},
    theme::{self, Frame, radius, tabular, text},
    tint::{CoverColors, PanelColors, Rgb, placeholder},
};

actions!(
    album_grid,
    [
        /// Move the keyboard cursor one step left ([`GridStep::Left`]).
        MoveLeft,
        /// Move the keyboard cursor one step down ([`GridStep::Down`]).
        MoveDown,
        /// Move the keyboard cursor one step up ([`GridStep::Up`]).
        MoveUp,
        /// Move the keyboard cursor one step right ([`GridStep::Right`]).
        MoveRight,
        /// Move the selection half a page down.
        HalfPageDown,
        /// Move the selection half a page up.
        HalfPageUp,
        /// Move the selection a page down.
        PageDown,
        /// Move the selection a page up.
        PageUp,
        /// Select the first album.
        JumpToStart,
        /// Select the last album.
        JumpToEnd,
        /// Open the selected album, or close it if it is open; in the open album's
        /// tracks, play from the track under the cursor.
        ToggleAlbum,
        /// Close the open album.
        CloseAlbum,
    ]
);

/// The key context of the grid; its bindings are limited to it.
pub const KEY_CONTEXT: &str = "AlbumGrid";

/// Binds the default keys of the grid: `h j k l` and the arrows, `g g` and `G`,
/// `ctrl-d` and `ctrl-u`, `ctrl-f` and `ctrl-b`, Enter and Escape. An application
/// with its own keymap calls [`AlbumGrid::step`], [`AlbumGrid::move_track`] and the
/// like instead, or dispatches the actions of this module.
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
        KeyBinding::new("ctrl-f", PageDown, grid),
        KeyBinding::new("ctrl-b", PageUp, grid),
        KeyBinding::new("g g", JumpToStart, grid),
        KeyBinding::new("home", JumpToStart, grid),
        KeyBinding::new("shift-g", JumpToEnd, grid),
        KeyBinding::new("end", JumpToEnd, grid),
        KeyBinding::new("enter", ToggleAlbum, grid),
        KeyBinding::new("escape", CloseAlbum, grid),
    ]);
}

/// A step of the keyboard cursor, as the arrow keys or `h j k l` give it.
///
/// The cursor moves over the grid as things lie on screen: from the row of an open
/// album down into its track list (onto the playing track, or the first), through the
/// tracks and their columns, and out again to the row below or the album's own row.
/// See [`AlbumGrid::step`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GridStep {
    /// One cover left, or one column of tracks left.
    Left,
    /// One cover right, or one column of tracks right.
    Right,
    /// One row or one track up.
    Up,
    /// One row or one track down.
    Down,
}

/// Identifies an album of the grid, whatever its place: the owner's own id for it.
/// Keys must be unique within the grid; of albums that share one, the first counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct AlbumKey(pub u64);

/// An album as the grid shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct GridAlbum {
    /// The album's key.
    pub key: AlbumKey,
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
    Selected(AlbumKey),
    /// The user asked to open this album. Answer with [`AlbumGrid::open`].
    OpenRequested(AlbumKey),
    /// The panel of this album was closed, by the user or because another album
    /// took its place or the album left the grid.
    Closed(AlbumKey),
    /// Play this album now (the main action button, or a double click on a cover).
    Play(AlbumKey),
    /// Play this album after the current one.
    PlayNext(AlbumKey),
    /// Add this album to the end of the queue.
    Enqueue(AlbumKey),
    /// A track of the open album was clicked, or chosen with [`AlbumGrid::play_track`]:
    /// play the album from it.
    TrackActivated {
        /// The album.
        album: AlbumKey,
        /// The index of the track in the album's details.
        track: usize,
    },
    /// Play this track after the current one ([`AlbumGrid::play_track_next`]).
    TrackPlayNext {
        /// The album.
        album: AlbumKey,
        /// The index of the track in the album's details.
        track: usize,
    },
    /// Add this track to the end of the queue ([`AlbumGrid::enqueue_track`]).
    TrackEnqueue {
        /// The album.
        album: AlbumKey,
        /// The index of the track in the album's details.
        track: usize,
    },
    /// The albums on screen changed.
    RangeChanged {
        /// The places of the albums on screen now, for things that follow the
        /// position in the list (a letter index).
        visible: Range<usize>,
        /// The albums on screen and in the rows just outside, whose covers are worth
        /// loading: those on screen first.
        nearby: Vec<AlbumKey>,
    },
}

/// Where a panel is drawn in a frame.
#[derive(Clone, Copy)]
struct PanelPlace {
    /// The panel's index among the model's panels.
    slot: usize,
    /// Its top edge from the top of the viewport.
    top: f32,
    /// How much of its height is unfolded.
    shown: f32,
    /// Whether the grid has the keyboard, so that the track cursor shows.
    focused: bool,
}

/// Space between a cover and the selection ring, and the ring's width.
const RING_GAP: f32 = 3.0;
const RING_WIDTH: f32 = 2.0;
/// Seconds before the first track line of an opening panel appears, the delay
/// between lines, and how long a line takes to appear.
const LINES_DELAY: f32 = 0.06;
const LINES_STAGGER: f32 = 0.016;
const LINE_FADE: f32 = 0.2;

/// The album grid view.
pub struct AlbumGrid {
    model: Model,
    focus: FocusHandle,
    width_hint: WidthHint,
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
        Self { model: Model::new(albums), focus: cx.focus_handle(), width_hint: WidthHint::new() }
    }

    /// Runs a change of the model, then reports its events and redraws if needed.
    fn apply(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Model, &Clock) -> bool) {
        let changed = change(&mut self.model, Clock::global(cx));
        for event in self.model.take_events() {
            cx.emit(event);
        }
        if changed {
            cx.notify();
        }
    }

    /// Replaces the albums. Whatever belongs to albums that are still there, found by
    /// their keys, stays: the selection, the open panel, the covers, and where the
    /// selection (or else the first visible album) is on screen. An open album that
    /// is gone is closed ([`GridEvent::Closed`]); a selection whose album is gone
    /// moves to the album now at its place ([`GridEvent::Selected`]).
    pub fn set_albums(&mut self, albums: Vec<GridAlbum>, cx: &mut Context<Self>) {
        self.apply(cx, |model, clock| {
            model.set_albums(albums, clock.now());
            true
        });
    }

    /// Changes the sizes of the grid, for example the cover size.
    pub fn set_metrics(&mut self, metrics: GridMetrics, cx: &mut Context<Self>) {
        self.model.set_metrics(metrics);
        cx.notify();
    }

    /// Connects the grid to a container that animates its width.
    pub fn set_width_hint(&mut self, hint: WidthHint) {
        self.width_hint = hint;
    }

    /// Number of albums.
    pub fn len(&self) -> usize {
        self.model.albums.len()
    }

    /// Whether the grid has no albums.
    pub fn is_empty(&self) -> bool {
        self.model.albums.is_empty()
    }

    /// The place of the selected album.
    pub fn selected(&self) -> usize {
        self.model.selected
    }

    /// The selected album.
    pub fn selected_key(&self) -> Option<AlbumKey> {
        self.model.selected_key()
    }

    /// The album whose panel is open, if any.
    pub fn open_album(&self) -> Option<AlbumKey> {
        self.model.open_album()
    }

    /// The place of the first album on screen.
    pub fn first_visible(&self) -> usize {
        self.model.first_visible()
    }

    /// Where the album with this key is in the grid.
    pub fn index_of(&self, key: AlbumKey) -> Option<usize> {
        self.model.index_of(key)
    }

    /// The key of the album at this place.
    pub fn key_at(&self, index: usize) -> Option<AlbumKey> {
        self.model.key_at(index)
    }

    /// Marks an album as the playing one: its title takes the accent colour.
    pub fn set_playing(&mut self, album: Option<AlbumKey>, cx: &mut Context<Self>) {
        self.apply(cx, |model, _| model.set_playing(album));
    }

    /// Marks the playing track in the open panel of `album`, if that panel is open.
    pub fn set_playing_track(&mut self, album: AlbumKey, track: Option<usize>, cx: &mut Context<Self>) {
        self.apply(cx, |model, _| model.set_playing_track(album, track));
    }

    /// Changes the colours of an album, for instance once they have been taken from
    /// its cover.
    pub fn set_colors(&mut self, album: AlbumKey, colors: CoverColors, cx: &mut Context<Self>) {
        self.apply(cx, |model, _| model.set_colors(album, colors));
    }

    /// Gives the grid the cover of an album; it fades in over the placeholder. A new
    /// image replaces the previous one; see [`ImageStore`] for when textures are
    /// freed.
    pub fn set_cover(&mut self, album: AlbumKey, image: Arc<RenderImage>, cx: &mut Context<Self>) {
        ImageStore::track(cx, &image);
        self.apply(cx, |model, clock| model.set_cover(album, image, clock.now()));
    }

    /// Whether the grid holds the cover of an album.
    pub fn has_cover(&self, album: AlbumKey) -> bool {
        self.model.covers.contains_key(&album)
    }

    /// The albums whose covers the grid holds.
    pub fn covers(&self) -> impl Iterator<Item = AlbumKey> + '_ {
        self.model.covers.keys().copied()
    }

    /// Lets go of the cover of an album, for albums far from the viewport. Its
    /// texture is freed once nothing else holds the image.
    pub fn release_cover(&mut self, album: AlbumKey, cx: &mut Context<Self>) {
        self.apply(cx, |model, _| model.release_cover(album));
    }

    /// Gives the grid a larger cover for the panel of an album. Until then the panel
    /// shows the grid cover. The previous large cover is let go.
    pub fn set_large_cover(&mut self, album: AlbumKey, image: Arc<RenderImage>, cx: &mut Context<Self>) {
        ImageStore::track(cx, &image);
        self.apply(cx, |model, _| model.set_large_cover(album, image));
    }

    /// Selects the album at a place and brings it into view.
    pub fn select(&mut self, album: usize, cx: &mut Context<Self>) {
        self.apply(cx, |model, clock| model.select(album, clock, clock.now()));
    }

    /// Selects an album by its key and brings it into view.
    pub fn select_key(&mut self, album: AlbumKey, cx: &mut Context<Self>) {
        if let Some(index) = self.model.index_of(album) {
            self.select(index, cx);
        }
    }

    /// Scrolls so that the row of the album at a place is at the top, without
    /// selecting it.
    pub fn scroll_to(&mut self, album: usize, cx: &mut Context<Self>) {
        self.apply(cx, |model, clock| model.scroll_to(album, clock, clock.now()));
    }

    /// Opens the panel of an album with its tracks. If another album of the same row
    /// is open, its panel changes content and glides to the new height; a panel
    /// elsewhere closes while this one opens. An album that is not in the grid (any
    /// more) is ignored.
    pub fn open(&mut self, album: AlbumKey, details: AlbumDetails, cx: &mut Context<Self>) {
        self.apply(cx, |model, clock| model.open(album, details, clock, clock.now()));
    }

    /// Closes the open panel.
    pub fn close(&mut self, cx: &mut Context<Self>) {
        self.apply(cx, |model, clock| model.close(clock, clock.now()));
    }

    // ---- the track cursor ----------------------------------------------------------

    /// The open album and the track under the keyboard cursor in its panel. The
    /// cursor starts on the playing track, or on the first one. It is shown, and
    /// the keys act on it, while [`AlbumGrid::in_tracks`] says so.
    pub fn track_cursor(&self) -> Option<(AlbumKey, usize)> {
        self.model.track_cursor()
    }

    /// Whether the keyboard cursor is in the open album's track list rather than on
    /// the selected cover.
    pub fn in_tracks(&self) -> bool {
        self.model.in_tracks()
    }

    /// Moves the keyboard cursor one step over the covers and the open album's
    /// tracks ([`GridStep`]). Returns whether it moved: `false` means it stands at the
    /// grid's edge in that direction, where the owner may take the cursor elsewhere
    /// (a side panel).
    pub fn step(&mut self, step: GridStep, cx: &mut Context<Self>) -> bool {
        let mut moved = false;
        self.apply(cx, |model, clock| {
            moved = model.step(step, clock, clock.now());
            moved
        });
        moved
    }

    /// Moves the track cursor of the open album by `delta` tracks (negative: up),
    /// stopping at the first and the last track, and scrolls it into view.
    pub fn move_track(&mut self, delta: isize, cx: &mut Context<Self>) {
        self.apply(cx, |model, clock| model.move_track_cursor(delta, clock, clock.now()));
    }

    /// Half the track lines that fit the grid: how far a half-page moves the cursor.
    pub fn half_track_page(&self) -> isize {
        self.model.half_track_page()
    }

    /// Plays the open album from the track under the cursor
    /// ([`GridEvent::TrackActivated`]).
    pub fn play_track(&mut self, cx: &mut Context<Self>) {
        if let Some((album, track)) = self.track_cursor() {
            cx.emit(GridEvent::TrackActivated { album, track });
        }
    }

    /// Asks for the track under the cursor to play next ([`GridEvent::TrackPlayNext`]).
    pub fn play_track_next(&mut self, cx: &mut Context<Self>) {
        if let Some((album, track)) = self.track_cursor() {
            cx.emit(GridEvent::TrackPlayNext { album, track });
        }
    }

    /// Asks for the track under the cursor to be queued ([`GridEvent::TrackEnqueue`]).
    pub fn enqueue_track(&mut self, cx: &mut Context<Self>) {
        if let Some((album, track)) = self.track_cursor() {
            cx.emit(GridEvent::TrackEnqueue { album, track });
        }
    }

    // ---- input ---------------------------------------------------------------------

    fn on_scroll(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.apply(cx, |model, clock| model.scroll_by(event.delta, clock, clock.now()));
    }

    fn move_by_rows(&mut self, rows: isize, cx: &mut Context<Self>) {
        self.apply(cx, |model, clock| model.move_by_rows(rows, clock, clock.now()));
    }

    fn move_left(&mut self, _: &MoveLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.step(GridStep::Left, cx);
    }

    fn move_right(&mut self, _: &MoveRight, _: &mut Window, cx: &mut Context<Self>) {
        self.step(GridStep::Right, cx);
    }

    fn move_down(&mut self, _: &MoveDown, _: &mut Window, cx: &mut Context<Self>) {
        self.step(GridStep::Down, cx);
    }

    fn move_up(&mut self, _: &MoveUp, _: &mut Window, cx: &mut Context<Self>) {
        self.step(GridStep::Up, cx);
    }

    fn half_page_down(&mut self, _: &HalfPageDown, _: &mut Window, cx: &mut Context<Self>) {
        self.move_by_rows(self.model.half_page(), cx);
    }

    fn half_page_up(&mut self, _: &HalfPageUp, _: &mut Window, cx: &mut Context<Self>) {
        self.move_by_rows(-self.model.half_page(), cx);
    }

    fn page_down(&mut self, _: &PageDown, _: &mut Window, cx: &mut Context<Self>) {
        self.move_by_rows(self.model.page(), cx);
    }

    fn page_up(&mut self, _: &PageUp, _: &mut Window, cx: &mut Context<Self>) {
        self.move_by_rows(-self.model.page(), cx);
    }

    fn jump_to_start(&mut self, _: &JumpToStart, _: &mut Window, cx: &mut Context<Self>) {
        self.select(0, cx);
    }

    fn jump_to_end(&mut self, _: &JumpToEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.select(usize::MAX, cx);
    }

    fn toggle_album(&mut self, _: &ToggleAlbum, _: &mut Window, cx: &mut Context<Self>) {
        if self.in_tracks() {
            self.play_track(cx);
            return;
        }
        let selected = self.model.selected;
        self.apply(cx, |model, clock| model.activate(selected, clock, clock.now()));
    }

    fn close_album(&mut self, _: &CloseAlbum, _: &mut Window, cx: &mut Context<Self>) {
        self.close(cx);
    }

    // ---- per-frame work ------------------------------------------------------------

    /// Builds the elements of one frame for the given bounds.
    fn build(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let frame = Frame::begin(window, cx);
        let now = frame.now;
        let palette = frame.palette;
        let (width, height) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
        let prepared = self.model.prepare(now, width, height, self.width_hint.get(), Clock::global(cx));
        for event in self.model.take_events() {
            cx.emit(event);
        }
        let layout = &prepared.layout;
        let scroll = prepared.scroll;
        let cols = layout.cols;

        // Positions land on device pixels, so text and covers stay crisp mid-scroll.
        let scale = window.scale_factor();
        let snap = move |value: f32| (value * scale).round() / scale;
        let reflow = self.model.reflow.value(now);
        let mut animating = prepared.moving;
        let mut content: Vec<AnyElement> = Vec::new();

        for row in prepared.visible.clone() {
            let top = snap(layout.row_top(row, false) - scroll);
            for album in layout.albums_in(row..row + 1) {
                let (cell, fading) = self.render_cell(album, layout, top, reflow, &frame, cx);
                animating |= fading;
                content.push(cell);
            }
        }

        // The selection ring, above the covers.
        let model = &self.model;
        if !model.albums.is_empty() {
            let (offset_x, offset_y) = (model.ring.0.value(now), model.ring.1.value(now));
            let outset = RING_GAP + RING_WIDTH;
            let left = layout.column_left(model.selected % cols) + offset_x - outset;
            let top = layout.row_top(layout.row_of(model.selected), false) + offset_y - scroll - outset;
            let side = layout.cover + 2.0 * outset;
            if top + side > 0.0 && top < height {
                // Bright while the keyboard is on the cover, dim while it is elsewhere.
                let visible = if self.focus.is_focused(window) && !model.in_tracks() { 1.0 } else { 0.55 };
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

        // The track cursor shows only while the grid has the keyboard and it is in
        // the tracks.
        let focused = self.focus.is_focused(window) && model.in_tracks();
        for slot in &layout.panels {
            let Some(panel) = model.panels.get(slot.panel) else { continue };
            let top = layout.panel_top(slot.row, false) - scroll;
            let shown = (slot.height_now - model.metrics.row_gap).max(0.0);
            if shown < 1.0 || top > height || top + shown < 0.0 {
                continue;
            }
            let place = PanelPlace { slot: slot.panel, top: snap(top), shown, focused };
            let (element, settling) = self.render_panel(place, panel, layout, &frame, cx);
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
        let album = &self.model.albums[index];
        let key = album.key;
        let palette = &frame.palette;
        let side = layout.cover;
        let mut fading = false;

        let mut cover = div()
            .size(px(side))
            .rounded(px(radius::COVER))
            .bg(placeholder(album.colors.primary))
            .shadow(theme::drop_shadow(10.0, 26.0, -12.0, 0.75));
        if let Some(loaded) = self.model.covers.get(&key) {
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

        let title_color = if self.model.playing == Some(key) { palette.accent_soft } else { palette.text };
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
                // The albums may have changed since this frame: go by the key.
                let Some(index) = this.model.index_of(key) else { return };
                if event.click_count() >= 2 {
                    cx.emit(GridEvent::Play(key));
                } else {
                    this.apply(cx, |model, clock| model.activate(index, clock, clock.now()));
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
    fn render_panel(
        &self,
        place: PanelPlace,
        panel: &Panel,
        layout: &GridLayout,
        frame: &Frame,
        cx: &mut Context<Self>,
    ) -> (AnyElement, bool) {
        let PanelPlace { slot, top, shown, focused } = place;
        let palette = &frame.palette;
        let key = panel.key;
        let album_index = panel.album;
        let album = &self.model.albums[album_index];
        let colors = PanelColors::of(album.colors);
        let width = layout.width - 2.0 * self.model.metrics.pad_x;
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
                .model
                .large_cover
                .as_ref()
                .filter(|(owner, _)| *owner == key)
                .map(|(_, image)| image.clone())
                .or_else(|| self.model.covers.get(&key).map(|cover| cover.image.clone()));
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
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(GridEvent::Play(key)))),
        );
        if geometry.all_actions {
            actions = actions
                .child(
                    Button::new(("next", album_index), "Next")
                        .on_click(cx.listener(move |_, _, _, cx| cx.emit(GridEvent::PlayNext(key)))),
                )
                .child(
                    Button::new(("queue", album_index), "Queue")
                        .on_click(cx.listener(move |_, _, _, cx| cx.emit(GridEvent::Enqueue(key)))),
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
                        .text_color(white(ink::META))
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
                        .text_color(white(ink::DISC))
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
                            .text_color(white(ink::NUMBER));
                        let number = if playing {
                            number.child(icon(Icon::Playing, 12.0, white(1.0)))
                        } else {
                            number.child(track.number.clone())
                        };
                        let mut title = div().flex_1().min_w_0().truncate().child(track.title.clone());
                        if playing {
                            title = title.font_weight(FontWeight::SEMIBOLD);
                        }
                        let cursor = focused && !panel.closing && panel.cursor == track_index;
                        line.id(("track", slot * 100_000 + track_index))
                            .cursor_pointer()
                            // Every line has the border, so that the cursor moves nothing.
                            .border_1()
                            .border_color(white(if cursor { 0.72 } else { 0.0 }))
                            .when(playing, |line| line.bg(white(0.17)))
                            .when(!playing, |line| {
                                line.hover(|style| style.bg(gpui::Rgba { r: 1.0, g: 1.0, b: 1.0, a: 0.08 }))
                            })
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.emit(GridEvent::TrackActivated { album: key, track: track_index })
                            }))
                            .child(number)
                            .child(title)
                            .child(
                                div()
                                    .flex_none()
                                    .text_size(px(text::SMALL.size))
                                    .font_features(tabular())
                                    .text_color(white(ink::DURATION))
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
        let left = self.model.metrics.pad_x;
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
            .on_action(cx.listener(Self::page_down))
            .on_action(cx.listener(Self::page_up))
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
