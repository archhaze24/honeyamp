//! The album grid: tiles in rows, and a tile that opens in place.
//!
//! A tile is an album, or a group of albums (an artist, a year, a genre) shown as a
//! collage of some of its covers. An album opens into a panel with its track list; a
//! group opens into a panel with its albums in a row, and an album of that row opens
//! under it with its track list.
//!
//! The grid is virtualized by hand. Rows have one height, an open tile adds a panel
//! of known height under its row, and every frame only the rows, panel lines and
//! covers that intersect the viewport become elements at absolute positions (see
//! [`layout`]); the row of a group is virtualized sideways the same way. Scrolling,
//! the panel's height and the selection ring are values interpolated here, per frame,
//! because the positions of everything below a panel depend on them.
//!
//! The grid owns no library data. It is given tiles under keys the owner chooses
//! ([`AlbumKey`]), titles, colours and, when they arrive, covers; it says which covers
//! are wanted near the viewport ([`GridEvent::RangeChanged`]) so that the owner can
//! load and release them, and it asks for the content of a tile the user opens
//! ([`GridEvent::OpenRequested`], [`GridEvent::GroupAlbumOpenRequested`]). Everything
//! that names an album, in either direction, names it by its key: an answer that
//! arrives after the tiles have changed can never reach the wrong one.

pub mod cursor;
pub mod layout;
mod model;
mod panel;
mod playback;
mod shadow;
mod visual;
use visual::Scope;
pub use visual::{GroupMembers, VisualChanged, VisualCount};
pub(crate) use visual::{mark_modifiers, toggle_modifier};

use std::{cell::Cell, ops::Range, rc::Rc, sync::Arc};

use gpui::{
    AnyElement, App, Bounds, ClickEvent, ColorSpace, Context, Div, Entity, EventEmitter, FocusHandle, Focusable,
    FontWeight, KeyBinding, MouseButton, MouseDownEvent, ObjectFit, PathBuilder, Pixels, Point, RenderImage, Rgba,
    ScrollEvent, SharedString, Window, actions, canvas, div, img, linear_color_stop, linear_gradient, point,
    prelude::*, px,
};
use honeyamp_i18n::tr;

pub use layout::{GridLayout, GridMetrics, PanelSlot};
pub use model::ScrollMotion;
use model::{AlbumBody, Content, GroupBody, Model, Panel, Place};
pub use panel::{AlbumDetails, AlbumTrack, GroupAlbum, GroupDetails, MetaPart, PanelLayout, TrackMark, TrackSource};
use panel::{GroupGeometry, PanelGeometry, PanelLine, ink};

use crate::{
    controls::{Button, ButtonStyle, button_surface, focus_fade, hover_surface},
    icon::{Icon, icon},
    images::{ImageStore, cover_canvas, strip_boundary},
    marquee,
    motion::{Clock, Motion, Spring, SwipeFeedback, Time, Tween},
    playing_bars::{self, PlayingBars},
    sized::{LiveSlot, WidthHint, sized_rows},
    theme::{self, Frame, Theme, radius, tabular, text},
    tint::{CoverColors, Palette, PanelColors, Rgb, mix, placeholder},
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
        /// Act on what the keyboard cursor is on ([`AlbumGrid::activate`]).
        ToggleAlbum,
        /// Close the innermost open panel ([`AlbumGrid::close_innermost`]).
        CloseAlbum,
    ]
);

/// The key context of the grid; its bindings are limited to it.
pub const KEY_CONTEXT: &str = "AlbumGrid";

/// What a library scan found for a cover already in the grid.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CoverChange {
    /// The scan found no change to this cover.
    Keep,
    /// Keep showing the previous image until its replacement arrives or fails.
    Reload,
    /// The album or its last cover disappeared.
    Remove,
}

/// Decoded pixel bytes held by the grid. Each set counts a shared buffer once.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GridCoverUsage {
    /// Current grid, including off-screen tiles and the large panel cover.
    pub active_bytes: usize,
    /// Saved views and the snapshot from before filtering.
    pub remembered_bytes: usize,
    /// Bytes in both sets. Subtract these once when adding the two sizes.
    pub shared_bytes: usize,
}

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
/// tile down into its panel (the row of a group's albums, the track list of an album),
/// through the panel and out again to the row below or the tile's own row. See
/// [`AlbumGrid::step`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GridStep {
    /// One tile, album, link or column of tracks left.
    Left,
    /// One tile, album, link or column of tracks right.
    Right,
    /// One row, line or track up.
    Up,
    /// One row, line or track down.
    Down,
}

/// Where the keyboard cursor of the grid is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GridFocus {
    /// On the selected tile.
    Tiles,
    /// On the row of albums of an open group.
    Strip,
    /// On the links under the title of an open album.
    Meta,
    /// In the track list of an open album.
    Tracks,
}

/// Where to return after following a library link.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GridCursor {
    /// The selected album or group cover.
    Tiles,
    /// The selected album in an expanded group.
    Strip(AlbumKey),
    /// A link in the album details, in display order.
    Meta(usize),
    /// A track in the open album, in display order.
    Track(usize),
}

/// Identifies a tile or an album of the grid, whatever its place: the owner's own id
/// for it. Keys must be unique within the grid; of tiles that share one, the first
/// counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct AlbumKey(pub u64);

/// A tile as the grid shows it: an album, or a group of albums.
#[derive(Clone, Debug, PartialEq)]
pub struct GridAlbum {
    /// No album artwork exists, as opposed to a thumbnail still loading.
    pub missing_cover: bool,
    /// The tile's key.
    pub key: AlbumKey,
    /// The title under the cover: the album's, or the group's name.
    pub title: SharedString,
    /// The line under the title: the artist, or how many albums the group has.
    pub artist: SharedString,
    /// The cover's colours: the placeholder until the cover arrives, and the tint of
    /// the tile's panel.
    pub colors: CoverColors,
    /// For a group, the albums whose covers make up its tile (up to four); empty for
    /// an album, which shows its own cover. A cover given for the group's own key (an
    /// artist's picture) fades in over the collage and takes its place.
    pub collage: Vec<AlbumKey>,
    /// Notes about the album's tags, a line each (`No MusicBrainz release ID`): a small
    /// warning in the corner of the cover opens them. Empty for none, and for a group.
    pub notes: Vec<SharedString>,
}

/// The item under the pointer when the user requested a menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GridMenuTarget {
    /// A top-level tile. Its owner knows whether it represents an album or a group.
    Tile(AlbumKey),
    /// An album header or cover in an open album panel.
    Album(AlbumKey),
    /// An album tile in an open group's strip.
    AlbumStrip(AlbumKey),
    /// A track in an open album.
    Track {
        /// The album.
        album: AlbumKey,
        /// The index of the track in the album's details.
        track: usize,
    },
}

/// What the user did in the grid.
#[derive(Clone, Debug, PartialEq)]
pub enum GridEvent {
    /// The selection moved to this tile.
    Selected(AlbumKey),
    /// The user asked to open this tile. Answer with [`AlbumGrid::open`] for an
    /// album or [`AlbumGrid::open_group`] for a group.
    OpenRequested(AlbumKey),
    /// The user asked to open an album of an open group. Answer with
    /// [`AlbumGrid::open_group_album`].
    GroupAlbumOpenRequested {
        /// The group's tile.
        group: AlbumKey,
        /// The album.
        album: AlbumKey,
    },
    /// The panel of this tile was closed, by the user or because another tile took
    /// its place or the tile left the grid.
    Closed(AlbumKey),
    /// Play this album now (the main action button, or a double click on a cover).
    Play(AlbumKey),
    /// Play this album after the current one.
    PlayNext(AlbumKey),
    /// Add this album to the end of the queue.
    Enqueue(AlbumKey),
    /// A link in the line under an open album's title was followed.
    LinkActivated {
        /// The album.
        album: AlbumKey,
        /// The owner's id of the link ([`MetaPart::link`]).
        link: u64,
    },
    /// A track of an open album was clicked, or chosen with [`AlbumGrid::play_track`]:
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
    /// The user requested the menu of the item under the pointer.
    ContextMenu {
        /// The item the menu should act on.
        target: GridMenuTarget,
        /// Where the menu was requested, in window coordinates.
        position: Point<Pixels>,
    },
    /// The tiles on screen changed.
    RangeChanged {
        /// The places of the tiles on screen now.
        visible: Range<usize>,
        /// The row at the top, or just the tile owning the open panel there.
        /// Used to mark the current letter.
        top: Range<usize>,
        /// The albums whose covers are worth loading: those of the tiles on screen
        /// first, then those of the albums of an open group, then those of the tiles
        /// in the rows just outside.
        nearby: Vec<AlbumKey>,
    },
}

// A panel can scroll past y = 0. Keep half pixels on the same side of
// the edge above and below it so the whole list moves by exactly one row.
fn snap_row(y: f32, scale: f32) -> f32 {
    (y * scale + 0.5).floor() / scale
}

/// How a tile's title is drawn.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Title {
    /// A marquee: scrolling while the `cursor` is on its tile (the selected one) or the
    /// pointer has rested on it, gliding back when neither is.
    Marquee { cursor: bool },
    /// A plain cut-off text, as every title the cursor or the pointer is not on or
    /// just left.
    Plain,
}

/// Where a panel is drawn in a frame.
#[derive(Clone, Copy)]
struct PanelPlace<'a> {
    panel: &'a Panel,
    tile: &'a GridAlbum,
    /// The panel's index among the model's panels.
    slot: usize,
    /// Its top edge from the top of the viewport.
    top: f32,
    /// Offset to the panel's unrounded position relative to its final pixel.
    scroll_fraction: f32,
    /// Its left edge from the left of the viewport.
    left: f32,
    /// How much of its height is unfolded.
    shown: f32,
    /// Where the keyboard cursor is, while the grid has the keyboard.
    focus: Option<GridFocus>,
    /// The open album to outline inside a group after a click.
    group_album: Option<model::TileRing>,
}

/// The warning of an album with tag notes: its side, how far it sits from the cover's
/// corner, and its colour, a calm amber (a note, not an alarm).
const NOTES_BADGE: f32 = 20.0;
const NOTES_INSET: f32 = 7.0;
const NOTES_AMBER: Rgba = Rgba { r: 0.94, g: 0.78, b: 0.47, a: 1.0 };
/// The widest the list of notes gets.
const NOTES_WIDTH: f32 = 300.0;
/// The warning at the end of the line under an open album's title: its side (a
/// little smaller than on a tile, to sit in a line of text) and its room before it.
const NOTES_BADGE_INLINE: f32 = 16.0;
const NOTES_BADGE_GAP: f32 = 8.0;

/// Tag notes float over the grid, outside the panel's clipping bounds.
struct TagNotes {
    key: AlbumKey,
    notes: Vec<SharedString>,
    left: f32,
    above: f32,
    below: f32,
    width: f32,
    shown: Tween,
}

#[derive(Default)]
struct NotesScroll {
    key: Option<AlbumKey>,
    handle: gpui::ScrollHandle,
    glide: Option<Tween>,
}

impl NotesScroll {
    fn page(&mut self, down: bool, clock: &Clock) -> bool {
        if self.key.is_none() || self.handle.max_offset().y <= px(0.0) {
            return false;
        }
        let now = clock.now();
        let at = -f32::from(self.handle.offset().y);
        let target = self.glide.map_or(at, |motion| motion.target());
        let step = (f32::from(self.handle.bounds().size.height) - text::SMALL.line * 2.0).max(text::SMALL.line);
        let aim = (target + if down { step } else { -step }).clamp(0.0, f32::from(self.handle.max_offset().y));
        self.glide = Some(clock.tween_at(now, at, aim, Motion::PANEL));
        true
    }

    fn update(&mut self, key: Option<AlbumKey>, now: Time) -> bool {
        if key != self.key {
            self.key = key;
            self.glide = None;
            if key.is_some() {
                self.handle = gpui::ScrollHandle::default();
            }
        }
        let Some(motion) = self.glide else {
            return false;
        };
        self.handle.set_offset(point(px(0.0), px(-motion.value(now))));
        if motion.done(now) {
            self.glide = None;
        }
        self.glide.is_some()
    }
}

impl TagNotes {
    /// Settle the background before the text appears so track titles and
    /// warnings never compete for the same line, even during a reversal.
    fn opacity(&self, now: Time) -> (f32, f32) {
        let amount = self.shown.value(now) * 2.0;
        (amount.min(1.0), (amount - 1.0).max(0.0))
    }

    fn obscures(&self, album: Option<AlbumKey>, now: Time) -> bool {
        album == Some(self.key) && self.opacity(now).0 > 0.5
    }

    /// Keep the last text and position through dismissal, even if a scan
    /// has already removed the badge. A reversal keeps the current opacity.
    fn follow(previous: Option<Self>, open: Option<Self>, clock: &Clock, now: Time) -> Option<Self> {
        match (open, previous) {
            (Some(open), Some(card)) if card.key == open.key => {
                let shown = if card.shown.target() < 1.0 {
                    clock.tween_at(now, card.shown.value(now), 1.0, Motion::FADE)
                } else {
                    card.shown
                };
                Some(Self { shown, ..open })
            }
            (Some(open), _) => Some(Self { shown: clock.tween_at(now, 0.0, 1.0, Motion::FADE), ..open }),
            (None, Some(card)) if card.shown.target() > 0.0 => {
                Some(Self { shown: clock.tween_at(now, card.shown.value(now), 0.0, Motion::FADE), ..card })
            }
            (None, Some(card)) if !card.shown.done(now) => Some(card),
            (None, _) => None,
        }
    }

    fn element(
        &self,
        height: f32,
        now: Time,
        reduce: bool,
        palette: &Palette,
        scroll: &gpui::ScrollHandle,
        cx: &mut Context<AlbumGrid>,
    ) -> AnyElement {
        let (background, text) = self.opacity(now);
        let lift = if reduce { 0.0 } else { (1.0 - self.shown.value(now)) * 4.0 };
        let above = self.above > height - self.below;
        let edge = if above { height - self.above } else { self.below };
        let edge = edge.max(8.0);
        let room = (height - edge - 8.0).max(0.0);
        let handle = scroll.clone();
        let ink = palette.white(0.35);
        div()
            .id(("notes-frame", self.key.0))
            .absolute()
            .left(px(self.left))
            .when(above, |card| card.bottom(px(edge - lift)))
            .when(!above, |card| card.top(px(edge - lift)))
            .w(px(self.width))
            .opacity(background)
            .on_scroll(cx.listener(|this, _, _, cx| {
                this.notes_scroll.glide = None;
                cx.stop_propagation();
            }))
            .child(
                notes_card(self.notes.clone(), palette, text)
                    .id(("tag-notes", self.key.0))
                    .max_h(px(room))
                    .overflow_y_scroll()
                    .track_scroll(scroll),
            )
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| {
                        let max = f32::from(handle.max_offset().y);
                        if max <= 0.0 {
                            return;
                        }
                        let height = f32::from(bounds.size.height);
                        let track = (height - 20.0).max(0.0);
                        let thumb = (track * height / (height + max)).max(12.0).min(track);
                        let t = (-f32::from(handle.offset().y) / max).clamp(0.0, 1.0);
                        let rect = Bounds::new(
                            point(bounds.right() - px(6.0), bounds.top() + px(10.0 + (track - thumb) * t)),
                            gpui::size(px(3.0), px(thumb)),
                        );
                        window.paint_quad(gpui::fill(rect, ink).corner_radii(px(1.5)));
                    },
                )
                .absolute()
                .inset_0(),
            )
            .into_any_element()
    }
}

/// The card that lists an album's tag notes, the same on a tile and in its panel: a
/// small heading with the warning, and a line per note. The caller places it.
fn notes_card(notes: Vec<SharedString>, palette: &Palette, opacity: f32) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(5.0))
        .px(px(12.0))
        .py(px(10.0))
        .rounded(px(radius::ROW + 4.0))
        .bg(Rgba { a: 0.96, ..palette.overlay })
        .border_1()
        .border_color(palette.white(0.14))
        .shadow(theme::drop_shadow(12.0, 28.0, -10.0, 0.7))
        .occlude()
        .text_size(px(text::SMALL.size))
        .line_height(px(text::SMALL.line))
        .text_color(palette.text)
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .text_size(px(text::TINY.size))
                .line_height(px(text::TINY.line))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette.text_3)
                .opacity(opacity)
                .child(icon(Icon::Warning, 11.0, NOTES_AMBER))
                .child(tr("ui-tag-notes")),
        )
        .children(
            notes.into_iter().map(|note| div().flex_none().opacity(opacity).text_color(palette.text_2).child(note)),
        )
}

fn like_inset(side: f32, portrait: bool) -> f32 {
    let margin = 4.;
    if !portrait {
        return margin;
    }
    // Place the button centre on the diagonal, one button radius plus the margin inside the rim.
    let radius = side / 2.;
    let button = crate::controls::LIKE_SIZE / 2.;
    radius - (radius - button - margin) * std::f32::consts::FRAC_1_SQRT_2 - button
}

/// The warning that opens an album's tag notes, `side` across: the amber triangle on
/// a dark round backing, which reads on a white cover as on a black one, brighter
/// while the notes are open.
fn notes_badge(side: f32, open: bool, palette: &Palette) -> Div {
    div()
        .size(px(side))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(palette.black(if open { 0.78 } else { 0.58 }))
        .border_1()
        .border_color(palette.white(if open { 0.3 } else { 0.16 }))
        .cursor_pointer()
        .child(icon(Icon::Warning, (side * 0.55).round(), NOTES_AMBER))
}

fn right_click_menu(
    target: GridMenuTarget,
    cx: &Context<AlbumGrid>,
) -> impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static {
    cx.listener(move |_, event: &MouseDownEvent, _, cx| {
        // The grid normally takes focus on a mouse press.
        cx.stop_propagation();
        cx.emit(GridEvent::ContextMenu { target, position: event.position });
    })
}

// GPUI extends a shadow by three blur radii. Include its offset and a
// pixel for snapping, ignoring the negative spread for a conservative bound.
const COVER_SHADOW_Y: f32 = 10.0;
const COVER_SHADOW_BLUR: f32 = 26.0;
const COVER_SHADOW_TAIL: f32 = COVER_SHADOW_Y + 3.0 * COVER_SHADOW_BLUR + 1.0;
const SHADOW_FADE: usize = 14;

fn cover_shadow() -> Vec<gpui::BoxShadow> {
    theme::drop_shadow(COVER_SHADOW_Y, COVER_SHADOW_BLUR, -shadow::INSET, shadow::ALPHA)
}

// Only shadows fade at the viewport edge. Keep covers and the cursor border crisp.
fn fade_shadow(window: &mut Window, shadow_top: Pixels, paint: impl Fn(&mut Window, f32)) {
    let mut clip = window.content_mask();
    let top = clip.bounds.top();
    if shadow_top >= top + px(SHADOW_FADE as f32) {
        paint(window, 1.);
        return;
    }
    let bottom = clip.bounds.bottom();
    let scale = window.scale_factor();
    for i in 0..SHADOW_FADE {
        let (edge, next) = strip_boundary(top + px((i + 1) as f32), scale);
        clip.bounds.size.height = edge - clip.bounds.top();
        if clip.bounds.size.height > px(0.) && edge > shadow_top {
            let t = i as f32 / SHADOW_FADE as f32;
            window.with_content_mask(Some(clip), |window| paint(window, t * t * (3. - 2. * t)));
        }
        if next >= bottom {
            return;
        }
        clip.bounds.origin.y = next;
    }
    clip.bounds.size.height = bottom - clip.bounds.top();
    window.with_content_mask(Some(clip), |window| paint(window, 1.));
}

/// Space between a cover and the selection ring, and the ring's width.
const RING_GAP: f32 = 3.0;
const RING_WIDTH: f32 = 2.0;
const RING_BLUR: f32 = 22.0;
/// How much the ring grows at the height of its pulse after a jump, as a share of
/// its side.
const PULSE_GROWTH: f32 = 0.06;

/// Near a grid edge, thicken the stroke inward instead of losing it under the clip.
/// Scale the whole pulse so it never stalls halfway through the expansion.
fn ring_pulse_size(side: f32, clearance: f32, pulse: f32) -> (f32, f32) {
    let peak = side * PULSE_GROWTH / 2.0;
    let growth = peak.min((clearance - 1.0).max(0.0));
    (pulse * growth, RING_WIDTH + pulse * (peak - growth).min(1.5))
}

/// Keep the same rounding while the grid moves, when the ring travels
/// alone and on the frame where a new key interrupts it.
#[derive(Clone, Copy)]
struct RingAnchor {
    place: Place,
    scroll_target: Option<(f32, f32)>,
}

impl RingAnchor {
    fn position(self, origin: Point<Pixels>, scale: f32, dx: f32, dy: f32) -> (f32, f32) {
        let x = f32::from(origin.x);
        let y = f32::from(origin.y);
        let left = ((x + (self.place.left + dx)) * scale).round() / scale - x;
        // Round once after subtracting the scroll. A reversal can leave
        // the cursor within a fraction of a pixel of the row boundary.
        let top = if let Some((target, remaining)) = self.scroll_target
            && dy != 0.
        {
            let remaining = remaining + dy;
            if remaining.abs() * scale < 0.25 { target } else { target + remaining }
        } else {
            self.place.top + dy
        };
        let outset = RING_GAP + RING_WIDTH;
        (left - outset, snap_row(y + top, scale) - y - outset)
    }
}

/// Keep a glow that could reach the letter index underneath it. For the
/// critically damped spring, extra travel from positive velocity v is
/// v*t*exp(-k*t), bounded by v/k even on a sudden reversal.
fn clear_of_index(width: f32, place: Place, spring: Spring, now: Time, pulsing: bool) -> bool {
    let extra = spring.value(now).max(0.) + spring.velocity(now).max(0.) / Spring::RING;
    let outset = RING_GAP + RING_WIDTH;
    let edge = place.left + place.side + outset + extra;
    let bloom = if pulsing { 12. * 3. + PULSE_GROWTH * (place.side + 2. * outset) * 0.5 } else { 0. };
    edge + 3. * RING_BLUR + bloom + 2. <= width
}

/// A steady grid can keep its cached rows while the cursor travels or
/// pulses. Use the entire grid's mask even when the target
/// cover moves offscreen before the ring reaches it.
#[derive(Clone, Copy)]
struct MovingRing {
    offset: (Spring, Spring),
    pulse: Option<Time>,
    anchor: RingAnchor,
    side: f32,
    radius: f32,
    color: Rgba,
}

impl MovingRing {
    fn paint(
        mut self,
        grid: Bounds<Pixels>,
        mark: &cursor::Mark,
        shadow: &theme::SoftShadow,
        window: &mut Window,
        cx: &mut App,
    ) {
        let clock = Clock::global(cx);
        let now = clock.now();
        let moving = self.offset.0.settle(now) | self.offset.1.settle(now);
        let (left, top) = self.anchor.position(
            grid.origin,
            window.scale_factor(),
            self.offset.0.value(now),
            self.offset.1.value(now),
        );
        let ring = Bounds::new(grid.origin + point(px(left), px(top)), gpui::size(px(self.side), px(self.side)));
        mark.set(Some(cover_ring(ring, self.radius, self.color, 1.)));
        let pulse = self.pulse.map_or(0., |start| model::pulse_level(start, now));
        let motion = if clock.reduce_motion() { 0.0 } else { pulse };
        let (width, height) = (f32::from(grid.size.width), f32::from(grid.size.height));
        if moving || self.pulse.is_some_and(|start| model::pulse_running(start, now)) {
            crate::debug::animate(window, cx, "grid");
        }
        // The title can remain visible after the cover scrolls out. Keep
        // tracking the cursor for the next move but hide its glow too.
        if !ring_in_view(top, self.side, height) {
            return;
        }
        let clearance = top.min(height - top - self.side).min(left).min(width - left - self.side);
        let (grow, stroke) = ring_pulse_size(self.side, clearance, motion);
        let origin = grid.origin + point(window.pixel_snap(px(left - grow)), window.pixel_snap(px(top - grow)));
        let side = window.pixel_snap(px(self.side + 2. * grow));
        let bounds = Bounds::new(origin, gpui::size(side, side));
        let border = Rgba { a: 1., ..self.color };
        paint_cover_ring(
            bounds,
            self.radius + grow,
            stroke,
            border,
            pulse,
            window,
            (pulse == 0.).then_some((shadow, &*cx)),
        );
    }
}

fn ring_in_view(top: f32, side: f32, height: f32) -> bool {
    top + side > 0. && top < height
}

fn paint_cover_ring(
    bounds: Bounds<Pixels>,
    radius: f32,
    stroke: f32,
    border: Rgba,
    pulse: f32,
    window: &mut Window,
    cached: Option<(&theme::SoftShadow, &App)>,
) {
    let glow = (0.3 + 0.35 * pulse) * border.a;
    let ring = cursor::Shape::ring(bounds, radius, stroke, border.a, glow);
    ring.paint_with_border(window, border, RING_BLUR + 12. * pulse, cached);
}

fn cover_ring(bounds: Bounds<Pixels>, radius: f32, color: Rgba, opacity: f32) -> cursor::Shape {
    let mut shape = cursor::Shape::ring(bounds, radius, RING_WIDTH, opacity, 0.3 * opacity);
    shape.border_color = color;
    shape
}

/// Seconds before the first track line of an opening panel appears, the delay
/// between lines, and how long a line takes to appear.
const LINES_DELAY: f32 = 0.06;
const LINES_STAGGER: f32 = 0.016;
const LINE_FADE: f32 = 0.2;
/// The opacity of the albums of an open group that the filter did not mark, while it
/// marks others.
const UNMARKED: f32 = 0.45;

// GPUI still hit-tests transparent elements. Leave a control out of the
// tree until its fade starts, including when a panel replaces another.
fn panel_opacity(age: f32, delay: f32, reduce: bool) -> Option<f32> {
    if reduce {
        return Some(1.0);
    }
    (age > delay).then(|| ((age - delay) / LINE_FADE).min(1.0))
}

type InitialCovers = Box<dyn FnOnce(&[AlbumKey], &mut App) -> Vec<(AlbumKey, Arc<RenderImage>)>>;

/// Editing requests from the open playlist.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaylistEvent {
    /// Move a row to a gap numbered before removal of the source.
    Drag {
        /// Index of the row being moved.
        from: usize,
        /// Number of rows above the insertion point.
        gap: usize,
    },
    /// Select a row without starting playback.
    Focus(usize),
}

struct PlaylistPress {
    key: AlbumKey,
    from: usize,
    start: Point<Pixels>,
    dragging: bool,
}

impl PlaylistPress {
    fn moved(start: Point<Pixels>, end: Point<Pixels>) -> bool {
        let delta = end - start;
        f32::from(delta.x).hypot(f32::from(delta.y)) >= 5.0
    }

    fn update(&mut self, position: Point<Pixels>) {
        self.dragging |= Self::moved(self.start, position);
    }

    fn gap(&self, index: usize, below: bool) -> Option<usize> {
        let gap = index + usize::from(below);
        (self.dragging && gap != self.from && gap != self.from + 1).then_some(gap)
    }
}

#[derive(Default)]
struct PlaylistDrag {
    press: Option<PlaylistPress>,
    frame: Option<Time>,
    // A click can arrive after the panel has handled mouse-up.
    suppress_click: bool,
}

impl PlaylistDrag {
    fn finish(&mut self, cancelled: bool) -> bool {
        self.frame = None;
        let Some(press) = self.press.take() else { return false };
        self.suppress_click = cancelled || press.dragging;
        true
    }
}

fn playlist_drag_offset(scroll: f32, limit: f32, delta: f32) -> f32 {
    // The grid can already be past the end of the playlist. Scrolling up
    // starts there, even when tiles below the playlist are visible.
    (scroll + delta).clamp(0.0, limit.max(scroll))
}

/// The album grid view.
pub struct AlbumGrid {
    loading: crate::loading::Loading<(AlbumKey, Option<usize>)>,
    likes: std::collections::HashMap<(AlbumKey, Option<usize>), bool>,
    liked_collection: bool,
    model: Model,
    portraits: bool,
    shadow: shadow::Shadow,
    panel_shadow: theme::SoftShadow,
    ring_shadow: theme::SoftShadow,
    ring_slot: Option<LiveSlot<MovingRing>>,
    titles: marquee::LiveTitles,
    ring_separate: bool,
    album_play: bool,
    album_queue_actions: bool,
    cursor_enabled: bool,
    page_viewport: Option<Bounds<Pixels>>,
    page_morph: bool,
    appended: Option<(usize, Tween)>,
    panel_end: Option<bool>,
    playlist_editing: bool,
    playlist_drag: PlaylistDrag,
    visual: visual::Visual,
    swipe: SwipeFeedback,
    initial_covers: Option<InitialCovers>,
    focus: FocusHandle,
    width_hint: WidthHint,
    /// A tile or panel's warning card, including its last frame during dismissal.
    tag_notes: Option<TagNotes>,
    notes_scroll: NotesScroll,
    /// The tiles whose titles may scroll (the selected one, while the grid has the
    /// keyboard, and the one under the pointer), and the ones that were
    /// before with the moment each stopped being one: their titles glide back for a
    /// moment. Every other title is a plain cut-off text, which costs far less to draw
    /// than a marquee.
    marquee_tiles: Vec<AlbumKey>,
    marquee_left: Vec<(AlbumKey, Time)>,
    /// The tile under the pointer.
    pointer_tile: Option<AlbumKey>,
    /// The marker of the playing track in an open album and its heights in the frame
    /// being built: the music moves it only while it is on screen.
    bars: PlayingBars,
    bars_frame: [f32; playing_bars::BARS],
    /// The last cursor shape and target, including the open cover where
    /// keyboard navigation can resume after a click.
    cursor_mark: cursor::Mark,
    cursor_target: Option<cursor::Target>,
    cursor_origin: Pixels,
    /// The cursor gliding between targets.
    morph: Option<cursor::Morph>,
}

/// Keep the same crops, order and outer corners for tiles and search results.
pub(crate) fn collage_cells<T>(
    collage: &[T],
    side: f32,
    radius: Pixels,
    background: Rgba,
    mut loaded: impl FnMut(&T) -> Option<(Arc<RenderImage>, f32)>,
) -> Vec<Div> {
    let mut piece = |key: &T, left: f32, top: f32, width: f32, height: f32, corners: [bool; 4]| {
        let rounded = |element: Div| {
            let element = if corners[0] { element.rounded_tl(radius) } else { element };
            let element = if corners[1] { element.rounded_tr(radius) } else { element };
            let element = if corners[2] { element.rounded_br(radius) } else { element };
            if corners[3] { element.rounded_bl(radius) } else { element }
        };
        let mut cell = rounded(div().absolute().left(px(left)).top(px(top)).w(px(width)).h(px(height)).bg(background));
        if let Some((image, opacity)) = loaded(key) {
            let image = img(image)
                .w(px(width))
                .h(px(height))
                .object_fit(ObjectFit::Cover)
                .opacity(Motion::COVER.easing.apply(opacity));
            let image = if corners[0] { image.rounded_tl(radius) } else { image };
            let image = if corners[1] { image.rounded_tr(radius) } else { image };
            let image = if corners[2] { image.rounded_br(radius) } else { image };
            let image = if corners[3] { image.rounded_bl(radius) } else { image };
            cell = cell.child(image);
        }
        cell
    };
    let half = side / 2.0;
    // Corners: top left, top right, bottom right, bottom left.
    match collage {
        [] => Vec::new(),
        [one] => vec![piece(one, 0.0, 0.0, side, side, [true; 4])],
        [a, b] => vec![
            piece(a, 0.0, 0.0, half, side, [true, false, false, true]),
            piece(b, half, 0.0, half, side, [false, true, true, false]),
        ],
        [a, b, c] => vec![
            piece(a, 0.0, 0.0, half, side, [true, false, false, true]),
            piece(b, half, 0.0, half, half, [false, true, false, false]),
            piece(c, half, half, half, half, [false, false, true, false]),
        ],
        [a, b, c, d, ..] => vec![
            piece(a, 0.0, 0.0, half, half, [true, false, false, false]),
            piece(b, half, 0.0, half, half, [false, true, false, false]),
            piece(c, 0.0, half, half, half, [false, false, false, true]),
            piece(d, half, half, half, half, [false, false, true, false]),
        ],
    }
}

impl EventEmitter<GridEvent> for AlbumGrid {}

/// The tile itself, or a track inside its open panel.
pub struct LikeEvent(pub AlbumKey, pub Option<usize>);
impl EventEmitter<LikeEvent> for AlbumGrid {}
impl EventEmitter<PlaylistEvent> for AlbumGrid {}

impl Focusable for AlbumGrid {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl AlbumGrid {
    /// Update progress on album tiles or individual tracks in an open panel.
    pub fn set_loading(
        &mut self,
        loading: &crate::loading::Loading<(AlbumKey, Option<usize>)>,
        cx: &mut Context<Self>,
    ) {
        if &self.loading != loading {
            self.loading.clone_from(loading);
            cx.notify();
        }
    }

    /// Place the keyboard menu on the same element as the focus ring.
    pub fn menu_anchor(&self) -> Option<gpui::Point<Pixels>> {
        let bounds = self.cursor_mark.get()?.bounds;
        Some(bounds.origin + point(bounds.size.width * 0.5, bounds.size.height))
    }

    /// A grid of the given tiles, with the first one selected.
    pub fn new(albums: Vec<GridAlbum>, cx: &mut Context<Self>) -> Self {
        // Music starting or stopping moves the marker of the playing track.
        crate::spectrum::observe(cx);
        Self {
            model: Model::new(albums),
            portraits: false,
            shadow: Default::default(),
            panel_shadow: Default::default(),
            ring_shadow: Default::default(),
            ring_slot: None,
            titles: marquee::LiveTitles::default(),
            ring_separate: false,
            album_play: true,
            album_queue_actions: true,
            loading: Default::default(),
            cursor_enabled: true,
            page_viewport: None,
            page_morph: false,
            appended: None,
            likes: Default::default(),
            liked_collection: false,
            panel_end: None,
            playlist_editing: false,
            playlist_drag: PlaylistDrag::default(),
            visual: visual::Visual::default(),
            swipe: SwipeFeedback::content(56.0),
            initial_covers: None,
            focus: cx.focus_handle(),
            width_hint: WidthHint::new(),
            tag_notes: None,
            notes_scroll: NotesScroll::default(),
            marquee_tiles: Vec::new(),
            marquee_left: Vec::new(),
            pointer_tile: None,
            bars: PlayingBars::default(),
            bars_frame: playing_bars::REST,
            cursor_mark: cursor::Mark::default(),
            cursor_target: None,
            cursor_origin: px(0.),
            morph: None,
        }
    }

    /// Report a new range when scrolling close to the last loaded track.
    pub fn watch_panel_end(&mut self, more: bool) {
        self.panel_end = more.then_some(false);
    }

    /// The open panel can request another page of tracks.
    pub fn near_panel_end(&self) -> bool {
        self.panel_end == Some(true)
    }

    /// Only the current section draws a cursor when several grids share focus.
    pub fn set_cursor_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if enabled != self.cursor_enabled {
            self.cursor_enabled = enabled;
            cx.notify();
        }
    }

    /// Only provider items with a declared action have a heart.
    pub fn set_track_likes(
        &mut self,
        likes: std::collections::HashMap<(AlbumKey, Option<usize>), bool>,
        liked_collection: bool,
        cx: &mut Context<Self>,
    ) {
        if self.likes != likes || self.liked_collection != liked_collection {
            self.liked_collection = liked_collection;
            self.likes = likes;
            cx.notify();
        }
    }

    fn like_control(
        &self,
        key: AlbumKey,
        track: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Stateful<Div>> {
        let liked = self.likes.get(&(key, track))?;
        let id: gpui::ElementId = match track {
            Some(row) => (SharedString::from(format!("track-like-{}", key.0)), row).into(),
            None => ("tile-like", key.0).into(),
        };
        Some(crate::controls::like_button(id, *liked, window, cx).on_click(cx.listener(
            move |this, _: &ClickEvent, window, cx| {
                cx.stop_propagation();
                window.focus(&this.focus, cx);
                cx.emit(LikeEvent(key, track));
            },
        )))
    }

    /// Follow the same keyboard focus and sidebar animation as the library.
    pub fn share_library_view(&mut self, library: &Self) {
        self.focus = library.focus.clone();
        self.width_hint = library.width_hint.clone();
    }

    /// Use playlist actions and allow reordering the tracks of an open tile.
    /// The reserved key `AlbumKey(u64::MAX)` shows a plus for creating a playlist.
    pub fn enable_playlist_editing(&mut self, shared_focus: FocusHandle) {
        self.focus = shared_focus;
        self.playlist_editing = true;
    }

    /// Cancel the pending playlist drop and ignore the corresponding click.
    pub fn cancel_playlist_drag(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.playlist_drag.finish(true) {
            return false;
        }
        cx.notify();
        true
    }

    fn drag_playlist(&mut self, event: &gpui::MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(press) = &mut self.playlist_drag.press else { return };
        if event.pressed_button != Some(MouseButton::Left) {
            self.playlist_drag.finish(true);
        } else {
            press.update(event.position);
            if !press.dragging {
                return;
            }
        }
        cx.notify();
    }

    fn release_playlist(&mut self, _: &gpui::MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.playlist_drag.finish(false) && self.playlist_drag.suppress_click {
            cx.notify();
        }
    }

    fn scroll_playlist_drag(&mut self, now: Time, bounds: Bounds<Pixels>, window: &Window, cx: &App) {
        let last = self.playlist_drag.frame.take();
        let Some(press) = self.playlist_drag.press.as_ref().filter(|p| p.dragging) else { return };
        let pointer = window.mouse_position();
        if !bounds.contains(&pointer) || self.open_album() != Some(press.key) {
            return;
        }
        let Some(layout) = self.model.layout(now) else { return };
        let Some(panel) = self.model.open_panel() else { return };
        let Some(body) = panel.album_body() else { return };
        let scroll = self.model.scroll.value(now);
        let top = layout.panel_top(layout.row_of(panel.album), false);
        let geometry = body.geometry(self.model.panel_width());
        let y = f32::from(pointer.y - bounds.origin.y);
        let first = (top - scroll).max(0.0) + geometry.list_top();
        let bottom = f32::from(bounds.size.height);
        let speed = ((y - bottom + 40.0).max(0.0) - (first + 40.0 - y).max(0.0)) * 12.0;
        let limit = (top + geometry.height - bottom).clamp(0.0, layout.max_scroll(false));
        if (speed > 0.0 && scroll < limit) || (speed < 0.0 && scroll > 0.0 && y >= first - 12.0) {
            self.playlist_drag.frame = Some(now);
            let elapsed = last.map_or(0.0, |time| now.since(time).min(0.05));
            self.model.restore_scroll(playlist_drag_offset(scroll, limit, speed * elapsed), now);
            crate::debug::animate(window, cx, "playlist drag");
        }
    }

    /// Window bounds of the last rendered album and group content.
    pub fn swipe_bounds(&self) -> Rc<Cell<Option<Bounds<Pixels>>>> {
        self.swipe.bounds()
    }

    /// Follows a signed horizontal drag, or settles back after release.
    pub fn set_swipe_progress(&mut self, progress: Option<f32>, cx: &mut Context<Self>) {
        if self.swipe.set_progress(progress, Clock::global(cx)) {
            cx.notify();
        }
    }

    /// Whether the last frame showed the marker of the playing track.
    pub fn shows_playing_marker(&self) -> bool {
        self.bars.is_drawn()
    }

    /// Runs a change of the model, then reports its events and redraws if needed.
    fn apply(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Model, &Clock) -> bool) {
        let changed = change(&mut self.model, Clock::global(cx));
        if changed {
            if self.playlist_drag.press.as_ref().is_some_and(|press| Some(press.key) != self.open_album()) {
                self.playlist_drag.finish(true);
            }
            self.sync_visual(cx);
        }
        for event in self.model.take_events() {
            cx.emit(event);
        }
        if changed {
            cx.notify();
        }
    }

    /// Replaces the tiles. Whatever belongs to tiles that are still there, found by
    /// their keys, stays: the selection, the open panel, the covers, and where the
    /// selection (or else the first visible tile) is on screen. An open tile that is
    /// gone is closed ([`GridEvent::Closed`]); a selection whose tile is gone moves to
    /// the tile now at its place ([`GridEvent::Selected`]).
    pub fn set_albums(&mut self, albums: Vec<GridAlbum>, cx: &mut Context<Self>) {
        self.set_albums_with_selection(albums, None, cx);
    }

    /// Whether a panel is still changing the position of later sections.
    pub fn section_resizing(&self, cx: &App) -> bool {
        let now = Clock::global(cx).now();
        self.model.panels.iter().any(|panel| !panel.progress.done(now))
    }

    /// The page paints the moving outline between a header control and this grid.
    pub fn set_page_morph(&mut self, moving: bool, cx: &mut Context<Self>) {
        if self.page_morph != moving {
            self.page_morph = moving;
            cx.notify();
        }
    }

    /// Measure this section at the current panel animation frame. The parent
    /// scrolls the whole page and clips it once, outside the section shadows.
    pub fn layout_section(&mut self, viewport: Bounds<Pixels>, morph: bool, window: &Window, cx: &App) -> f32 {
        self.page_viewport = Some(viewport);
        if morph && !self.page_morph && self.cursor_enabled {
            // The page supplies the path from the previous section. Do not
            // also glide from this grid's old selection underneath it.
            self.model.ring.0.snap(0.);
            self.model.ring.1.snap(0.);
        }
        self.page_morph = morph && self.cursor_enabled;
        let width = f32::from(viewport.size.width);
        let height = f32::from(viewport.size.height);
        let target = self.width_hint.target_width(width, window.scale_factor()).unwrap_or(width);
        let cols = self.metrics().columns_for(target);
        let now = Clock::global(cx).now();
        if self.section_resizing(cx) {
            crate::debug::animate(window, cx, "section height");
        }
        self.model.layout_for(now, width, height, cols).total_height(false)
    }

    /// Number of columns for navigation between sections.
    pub fn columns(&self) -> usize {
        self.model.cols.max(1)
    }

    /// Window coordinates of the last keyboard cursor.
    pub fn cursor_shape(&self) -> Option<cursor::Shape> {
        self.cursor_mark.get()
    }

    /// Cursor bounds relative to the section, with room for a pinned playlist heading.
    pub fn section_selection(&self, cx: &App) -> Option<(f32, f32, Option<f32>)> {
        let layout = self.model.layout(Clock::global(cx).now())?;
        let mut pitch = None;
        let (top, bottom) = if let Some((top, height)) = self.model.cursor_band(&layout) {
            let header = self
                .model
                .open_panel()
                .and_then(|panel| panel.album_frame(self.model.panel_width()))
                .filter(|(_, geometry)| geometry.playlist)
                .map_or(0., |(_, geometry)| {
                    pitch = Some(geometry.pitch);
                    geometry.list_top()
                });
            let margin = if pitch.is_some() { 0. } else { 8. };
            (top - header - margin, top + height + margin)
        } else {
            let row = layout.row_of(self.model.selected);
            let top = layout.row_top(row, true);
            let mut bottom = top + layout.cell_height();
            if self.open_album().is_some() && self.open_album() == self.selected_key() {
                let viewport = self.page_viewport?;
                let height = f32::from(viewport.size.height);
                let panel_end = layout.row_top(row + 1, true) - layout.metrics.row_gap;
                bottom = panel_end.min(top - layout.metrics.pad_top + height);
            }
            (top - layout.metrics.pad_top, bottom)
        };
        Some((top, bottom, pitch))
    }

    /// Append only newly loaded tiles and fade them in without resetting motion.
    pub fn extend_page(&mut self, albums: Vec<GridAlbum>, cx: &mut Context<Self>) {
        let start = self.len();
        if !albums.is_empty() {
            self.model.append_tiles(albums);
            cx.notify();
            self.appended = Some((start, Clock::global(cx).tween(0., 1., Motion::FADE)));
        }
    }

    /// Keep the cursor on a newly inserted tile when it replaces an action tile.
    pub fn set_albums_with_selection(
        &mut self,
        albums: Vec<GridAlbum>,
        target: Option<AlbumKey>,
        cx: &mut Context<Self>,
    ) {
        self.visual.albums_changed = true;
        self.appended = None;
        if albums.is_empty() {
            self.swipe.clear();
        }
        self.initial_covers = None;
        let playlist = self.playlist_editing;
        self.apply(cx, |model, clock| {
            if playlist && !model.albums.is_empty() {
                model.update_playlists(albums, target, clock, clock.now());
            } else {
                model.replace_albums(albums, target, clock.now());
            }
            true
        });
    }

    /// Replaces the tiles with those of the view `view`. A view that is shown again
    /// comes back as it was left: its selected tile (found by its key; if that is gone,
    /// the tile at its place), its scroll, and the covers it showed around its viewport
    /// at full opacity. A view shown for the first time starts at its first tile. While
    /// a view is not shown, the covers it keeps for its return are bounded in memory.
    /// A live filter of the current view keeps the already visible covers for when
    /// it is cleared. A new arrangement `generation` invalidates that copy.
    pub fn set_view_albums(
        &mut self,
        view: &str,
        albums: Vec<GridAlbum>,
        generation: u64,
        filtered: bool,
        cx: &mut Context<Self>,
    ) {
        self.visual.albums_changed = true;
        if albums.is_empty() {
            self.swipe.clear();
        }
        self.initial_covers = None;
        self.apply(cx, |model, clock| {
            model.update_tiles(view, albums, generation, filtered, clock, clock.now());
            true
        });
    }

    /// Refresh changed covers after a rescan and drop stale copies in other tabs.
    pub fn retain_covers(&mut self, change: impl Fn(AlbumKey) -> CoverChange, cx: &mut Context<Self>) {
        self.model.retain_covers(change);
        cx.notify();
    }

    /// Lets go of the covers that the views not shown keep for their return, such as
    /// the artist pictures once they are switched off.
    pub fn forget_remembered_covers(&mut self) {
        self.model.forget_remembered_covers();
    }

    /// Return the visible artist tiles to their collages as the covers arrive.
    pub fn hide_artist_pictures(&mut self, cx: &mut Context<Self>) {
        self.initial_covers = None;
        self.model.hide_artist_pictures(Clock::global(cx).now());
        cx.notify();
    }

    /// Selects the first tile and shows the top of the grid at once, for tiles that
    /// replace a different list (a new filter, another view).
    pub fn jump_to_first(&mut self, cx: &mut Context<Self>) {
        self.apply(cx, |model, clock| model.jump_to_first(clock.now()));
    }

    /// Changes the sizes of the grid, for example the cover size. The selection stays
    /// in view.
    pub fn set_metrics(&mut self, metrics: GridMetrics, cx: &mut Context<Self>) {
        self.model.set_metrics(metrics);
        cx.notify();
    }

    /// The sizes of the grid.
    pub fn metrics(&self) -> GridMetrics {
        self.model.metrics
    }

    /// Connects the grid to a container that animates its width.
    pub fn set_width_hint(&mut self, hint: WidthHint) {
        self.width_hint = hint;
    }

    /// Number of tiles.
    pub fn len(&self) -> usize {
        self.model.albums.len()
    }

    /// Whether the grid has no tiles.
    pub fn is_empty(&self) -> bool {
        self.model.albums.is_empty()
    }

    /// The tiles marking the current initial, even before the next range event.
    pub fn top_tiles(&self, now: Time) -> Range<usize> {
        self.model.top_tiles(now)
    }

    /// The place of the selected tile.
    pub fn selected(&self) -> usize {
        self.model.selected
    }

    /// The selected tile.
    pub fn selected_key(&self) -> Option<AlbumKey> {
        self.model.selected_key()
    }

    /// The tile whose panel is open, if any.
    pub fn open_album(&self) -> Option<AlbumKey> {
        self.model.open_album()
    }

    /// The first tile of the top row, or the tile owning the panel at the top.
    pub fn first_visible(&self) -> usize {
        self.model.first_visible()
    }

    /// Where the tile with this key is in the grid.
    pub fn index_of(&self, key: AlbumKey) -> Option<usize> {
        self.model.index_of(key)
    }

    /// The key of the tile at this place.
    pub fn key_at(&self, index: usize) -> Option<AlbumKey> {
        self.model.key_at(index)
    }

    /// The title of a tile or an album in an open group.
    pub fn menu_title(&self, key: AlbumKey) -> Option<SharedString> {
        if let Some(index) = self.index_of(key) {
            return Some(self.model.albums[index].title.clone());
        }
        self.model
            .open_panel()?
            .group()?
            .details
            .albums
            .iter()
            .find(|album| album.key == key)
            .map(|album| album.title.clone())
    }

    /// The track named by a pointer action.
    pub fn menu_track(&self, album: AlbumKey, track: usize) -> Option<&AlbumTrack> {
        self.model.panels.iter().filter_map(Panel::album_body).find(|body| body.key == album)?.details.tracks.get(track)
    }

    /// Shows only the playback and queue actions available for the expanded album.
    pub fn set_album_actions(&mut self, play: bool, queue: bool, cx: &mut Context<Self>) {
        if self.album_play != play || self.album_queue_actions != queue {
            self.album_play = play;
            self.album_queue_actions = queue;
            cx.notify();
        }
    }

    /// Marks the playing album, and the tile of the group it belongs to in a view of
    /// groups: their titles take the accent colour.
    pub fn set_playing(&mut self, album: Option<AlbumKey>, group: Option<AlbumKey>, cx: &mut Context<Self>) {
        self.apply(cx, |model, _| model.set_playing(album, group));
    }

    /// Marks the playing track in the open panel of `album`, if that panel is open.
    pub fn set_playing_track(&mut self, album: AlbumKey, track: Option<usize>, cx: &mut Context<Self>) {
        self.apply(cx, |model, _| model.set_playing_track(album, track));
    }

    /// Current colours of the tile, including any measured cover colours.
    pub fn tile_colors(&self, key: AlbumKey) -> Option<CoverColors> {
        Some(self.model.albums.get(self.index_of(key)?)?.colors)
    }

    /// Changes the colours of a tile or an album of an open group, for instance once
    /// they have been taken from its cover.
    pub fn set_colors(&mut self, album: AlbumKey, colors: CoverColors, cx: &mut Context<Self>) {
        self.apply(cx, |model, _| model.set_colors(album, colors));
    }

    /// Gives the grid the cover of an album; it fades in over the placeholder. A
    /// cover nothing in the grid shows is ignored. A new image replaces the previous
    /// one; see [`ImageStore`] for when textures are freed.
    pub fn set_cover(&mut self, album: AlbumKey, image: Arc<RenderImage>, cx: &mut Context<Self>) {
        ImageStore::track(cx, &image);
        self.apply(cx, |model, clock| model.set_cover(album, image, Some(clock.now())));
    }

    /// Keep a library thumbnail and its measured palette together across view changes.
    pub fn set_thumbnail(
        &mut self,
        album: AlbumKey,
        image: Arc<RenderImage>,
        colors: Option<CoverColors>,
        cx: &mut Context<Self>,
    ) {
        ImageStore::track(cx, &image);
        self.apply(cx, |model, clock| model.set_thumbnail(album, image, Some(clock.now()), colors));
    }

    /// Gives a tile its cached cover at full opacity.
    pub fn set_cached_cover(&mut self, album: AlbumKey, image: Arc<RenderImage>, cx: &mut Context<Self>) {
        ImageStore::track(cx, &image);
        self.apply(cx, |model, _| model.set_cover(album, image, None));
    }

    /// Looks up cached covers once, after laying out the first viewport of the new tiles.
    pub fn set_initial_covers(
        &mut self,
        load: impl FnOnce(&[AlbumKey], &mut App) -> Vec<(AlbumKey, Arc<RenderImage>)> + 'static,
    ) {
        self.initial_covers = Some(Box::new(load));
    }

    /// Whether the grid has the current version of an album's cover.
    pub fn has_cover(&self, album: AlbumKey) -> bool {
        self.model.has_cover(album)
    }

    /// The albums whose covers the grid holds.
    pub fn covers(&self) -> impl Iterator<Item = AlbumKey> + '_ {
        self.model.covers.keys().copied()
    }

    /// Walks the active and saved images for an occasional memory sample.
    pub fn cover_usage(&self) -> GridCoverUsage {
        self.model.cover_usage()
    }

    /// Release excess images far from the viewport in a single update.
    pub fn trim_covers(&mut self, nearby: &[AlbumKey], playing: Option<AlbumKey>, cx: &mut Context<Self>) {
        self.apply(cx, |model, _| model.trim_covers(nearby, playing));
    }

    /// Lets go of the cover of an album, for albums far from the viewport. Its
    /// texture is freed once nothing else holds the image.
    pub fn release_cover(&mut self, album: AlbumKey, cx: &mut Context<Self>) {
        self.apply(cx, |model, _| model.release_cover(album));
    }

    /// Reports the tiles on screen and nearby again with the next frame
    /// ([`GridEvent::RangeChanged`]), so that the owner asks for their covers anew.
    pub fn report_range_again(&mut self, cx: &mut Context<Self>) {
        self.apply(cx, |model, _| model.report_range_again());
    }

    /// Gives the grid a larger cover for the panel of an album. Until then the panel
    /// shows the grid cover. The previous large cover is let go.
    pub fn set_large_cover(&mut self, album: AlbumKey, image: Arc<RenderImage>, cx: &mut Context<Self>) {
        ImageStore::track(cx, &image);
        self.apply(cx, |model, _| model.set_large_cover(album, image));
    }

    /// Selects the tile at a place and brings it into view.
    pub fn select(&mut self, album: usize, cx: &mut Context<Self>) {
        self.apply(cx, |model, clock| model.select(album, clock, clock.now()));
    }

    /// Move the cursor out of the open panel without closing it.
    pub fn focus_tile(&mut self, album: usize, cx: &mut Context<Self>) {
        self.apply(cx, |model, clock| model.focus_tile(album, clock, clock.now()));
    }

    /// Enter an open album in this section's last row when moving up from the next section.
    pub fn enter_section_from_below(&mut self, cx: &mut Context<Self>) {
        self.apply(cx, |model, clock| model.enter_section_from_below(clock, clock.now()));
    }

    /// Selects a tile by its key and brings it into view.
    pub fn select_key(&mut self, album: AlbumKey, cx: &mut Context<Self>) {
        if let Some(index) = self.model.index_of(album) {
            self.select(index, cx);
        }
    }

    /// Tells the grid that the cursor got where it is by a jump (`gp`, a link, a search
    /// result shown, a place come back to), after the selection, the panel and the
    /// cursor inside it are set. The view goes where a jump puts it: the row near the
    /// top when its panel is open, else in the middle, and not at all when it shows
    /// well already. With `keep_scroll` (a place come back to with its own scroll) the
    /// view stays. Either way the ring pulses once the view is at rest.
    pub fn land(&mut self, keep_scroll: bool, cx: &mut Context<Self>) {
        self.apply(cx, |model, clock| model.land(keep_scroll, clock, clock.now()));
    }

    /// Shows the grid scrolled `offset` logical pixels down at once: a place the grid
    /// comes back to ([`AlbumGrid::scroll_offset`]).
    pub fn restore_scroll(&mut self, offset: f32, cx: &mut Context<Self>) {
        self.apply(cx, |model, clock| model.restore_scroll(offset, clock.now()));
    }

    /// How far the grid is scrolled, in logical pixels, or will be once it comes to
    /// rest.
    pub fn scroll_offset(&self) -> f32 {
        self.model.scroll_offset()
    }

    /// Selects the tile at a place and scrolls so that its row is at the top of the
    /// view, as far as the content allows: for a jump to the first tile of a letter.
    pub fn select_at_top(&mut self, album: usize, cx: &mut Context<Self>) {
        self.apply(cx, |model, clock| model.select_at_top(album, clock, clock.now()));
    }

    /// Scrolls so that the row of the tile at a place is at the top, without
    /// selecting it.
    pub fn scroll_to(&mut self, album: usize, cx: &mut Context<Self>) {
        self.apply(cx, |model, clock| model.scroll_to(album, clock, clock.now()));
    }

    /// Opens the panel of an album with its tracks. If another tile of the same row
    /// is open, its panel changes content and glides to the new height; a panel
    /// elsewhere closes while this one opens. A tile that is not in the grid (any
    /// more) is ignored.
    pub fn open(&mut self, album: AlbumKey, details: AlbumDetails, cx: &mut Context<Self>) {
        self.apply(cx, |model, clock| model.open(album, details, clock, clock.now()));
        if self.visual_count().is_some() && self.track_cursor().is_some_and(|(key, _)| key == album) {
            self.put_track_cursor(0, cx);
        }
    }

    /// Opens the panel of a group with its albums in a row, as [`AlbumGrid::open`]
    /// does for an album.
    pub fn open_group(&mut self, group: AlbumKey, details: GroupDetails, cx: &mut Context<Self>) {
        self.apply(cx, |model, clock| model.open_group(group, details, clock, clock.now()));
    }

    /// Opens an album of the open group `group` under its row of albums, with its
    /// tracks. Ignored when that group is not open or has no such album.
    pub fn open_group_album(
        &mut self,
        group: AlbumKey,
        album: AlbumKey,
        details: AlbumDetails,
        cx: &mut Context<Self>,
    ) {
        self.apply(cx, |model, clock| model.open_group_album(group, album, details, clock, clock.now()));
        if self.visual_count().is_some() && self.track_cursor().is_some_and(|(key, _)| key == album) {
            self.put_track_cursor(0, cx);
        }
    }

    /// Update the albums inside a group that stays open after a rescan.
    pub fn refresh_group(&mut self, group: AlbumKey, details: GroupDetails, cx: &mut Context<Self>) {
        self.visual.albums_changed = true;
        self.apply(cx, |model, clock| model.refresh_group(group, details, clock, clock.now()));
    }

    /// Gives an open album new details without opening it again, for instance other
    /// tracks marked by a new filter.
    pub fn refresh(&mut self, album: AlbumKey, details: AlbumDetails, cx: &mut Context<Self>) {
        // A saved edit can replace the track at the pressed index.
        if self.playlist_drag.press.as_ref().is_some_and(|press| press.key == album) {
            self.cancel_playlist_drag(cx);
        }
        self.refresh_visual_tracks(album, Some(&details), cx);
        self.apply(cx, |model, clock| model.refresh(album, details, clock));
    }

    /// Append a provider page to the open playlist. Like indices refer to the
    /// entire playlist. Ignore a late page after the panel has changed.
    pub fn append_playlist_tracks(
        &mut self,
        key: AlbumKey,
        tracks: Vec<AlbumTrack>,
        sources: Vec<TrackSource>,
        likes: Vec<(usize, bool)>,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.model.append_playlist_tracks(key, tracks, sources) {
            return false;
        }
        self.likes.extend(likes.into_iter().map(|(index, liked)| ((key, Some(index)), liked)));
        self.append_visual_tracks(key);
        cx.notify();
        true
    }

    /// Closes the open panel.
    pub fn close(&mut self, cx: &mut Context<Self>) {
        self.apply(cx, |model, clock| model.close(clock, clock.now()));
    }

    /// Closes what was opened last: the album opened in a group, or else the open
    /// panel. Returns whether there was something to close.
    pub fn close_innermost(&mut self, cx: &mut Context<Self>) -> bool {
        let mut closed = false;
        self.apply(cx, |model, clock| {
            closed = if model.notes_open().is_some() {
                model.close_notes()
            } else if model.close_panel_notes() {
                true
            } else if model.group_album_open() {
                model.close_group_album(clock, clock.now())
            } else {
                model.close(clock, clock.now())
            };
            closed
        });
        closed
    }

    /// Opens the tag notes of the selected tile, or closes them; with the cursor in an
    /// open album's panel (or on the tile of the album open below it), those of that
    /// album, under the line beneath its title. Returns `false` when the album has no
    /// notes (nor are any open).
    pub fn toggle_notes(&mut self, cx: &mut Context<Self>) -> bool {
        let mut changed = false;
        self.apply(cx, |model, _| {
            changed =
                if model.notes_in_panel() { model.toggle_panel_notes() } else { model.toggle_notes(model.selected) };
            changed
        });
        changed
    }

    // ---- the keyboard cursor -------------------------------------------------------

    /// Where the keyboard cursor is: on the tiles, or inside the open panel.
    pub fn focus(&self) -> GridFocus {
        self.model.focus()
    }

    /// The open album and the track under the keyboard cursor in its track list. The
    /// cursor starts on the playing track, or on the first one. It is shown, and the
    /// keys act on it, while [`AlbumGrid::in_tracks`] says so.
    pub fn track_cursor(&self) -> Option<(AlbumKey, usize)> {
        self.model.track_cursor()
    }

    /// Whether the keyboard cursor is in an open album's track list rather than on
    /// the selected tile.
    pub fn in_tracks(&self) -> bool {
        self.model.in_tracks()
    }

    /// Remember the focused part of the current tile for back navigation.
    pub fn saved_cursor(&self) -> GridCursor {
        self.model.saved_cursor()
    }

    /// Restore focus after selecting the tile and opening its saved panels.
    pub fn restore_cursor(&mut self, cursor: GridCursor, cx: &mut Context<Self>) {
        self.apply(cx, |model, clock| model.restore_cursor(cursor, clock, clock.now()));
    }

    /// The album of an open group under the cursor of its row.
    pub fn strip_selection(&self) -> Option<AlbumKey> {
        self.model.strip_selection()
    }

    /// The album opened under the row of an open group, if one is.
    pub fn group_album(&self) -> Option<AlbumKey> {
        self.model.open_panel().and_then(|panel| panel.group()?.open.as_ref().map(|(_, body)| body.key))
    }

    /// The album the keyboard cursor stands for: the selected album of a group's row
    /// or the open album when the cursor is inside a panel, the selected tile on the
    /// tiles (an album, or a group).
    pub fn cursor_album(&self) -> Option<AlbumKey> {
        match self.focus() {
            GridFocus::Tiles => self.selected_key(),
            GridFocus::Strip => self.strip_selection(),
            GridFocus::Meta | GridFocus::Tracks => {
                self.track_cursor().map(|(album, _)| album).or_else(|| self.strip_selection())
            }
        }
    }

    /// Keep a counted move inside one grid update, including when it crosses
    /// into or out of a panel. A Visual range stays in its original list.
    pub fn counted_steps(&mut self, step: GridStep, count: u32, cx: &mut Context<Self>) {
        if self.navigating_visual() && matches!(step, GridStep::Up | GridStep::Down) {
            let count = count as isize;
            self.visual_rows(if matches!(step, GridStep::Up) { -count } else { count }, cx);
            return;
        }
        self.apply(cx, |model, clock| model.counted_steps(step, count as usize, clock));
    }

    /// Moves the keyboard cursor one step over the tiles and the open panel
    /// ([`GridStep`]). Returns whether it moved: `false` means it stands at the
    /// grid's edge in that direction, where the owner may take the cursor elsewhere
    /// (a side panel).
    pub fn step(&mut self, step: GridStep, cx: &mut Context<Self>) -> bool {
        if self.navigating_visual() && matches!(step, GridStep::Up | GridStep::Down) {
            self.visual_rows(if matches!(step, GridStep::Up) { -1 } else { 1 }, cx);
            return true;
        }
        let mut moved = false;
        self.apply(cx, |model, clock| {
            moved = model.step(step, clock, clock.now());
            moved
        });
        moved
    }

    /// Acts on what the keyboard cursor is on: opens or closes the selected tile or
    /// the selected album of a group's row, follows a link, or plays from the track.
    pub fn activate(&mut self, cx: &mut Context<Self>) {
        match self.focus() {
            GridFocus::Tracks => self.play_track(cx),
            GridFocus::Meta => self.apply(cx, |model, clock| model.activate_meta(clock, clock.now())),
            GridFocus::Strip => {
                let index = self.model.open_panel().and_then(Panel::group).map(|group| group.selected);
                if let Some(index) = index {
                    self.apply(cx, |model, clock| model.activate_strip(index, clock, clock.now()));
                }
            }
            GridFocus::Tiles => self.apply(cx, |model, clock| model.activate(model.selected, clock, clock.now())),
        }
    }

    /// Moves the track cursor of the open album by `delta` tracks (negative: up),
    /// stopping at the first and the last track, and scrolls it into view.
    pub fn move_track(&mut self, delta: isize, cx: &mut Context<Self>) {
        self.apply(cx, |model, clock| model.move_track_cursor(delta, clock, clock.now()));
    }

    /// Reveal a keyboard target hidden by scrolling or a warning card.
    pub fn reveal_hidden_cursor(&mut self, cx: &mut Context<Self>) -> bool {
        let clock = Clock::global(cx);
        let now = clock.now();
        let revealed = self.model.reveal_hidden_cursor(clock, now);
        if revealed {
            cx.notify();
        }
        // A move and Enter can arrive before the first frame of dismissal.
        // Ignore the action while the card still hides the row.
        revealed
            || self.in_tracks() && self.tag_notes.as_ref().is_some_and(|card| card.obscures(self.cursor_album(), now))
    }

    /// Scrolls back to the keyboard cursor, wherever it is (a tile, an album of an open
    /// group, a link, a track), without moving it: after the view was scrolled away.
    pub fn reveal_cursor(&mut self, cx: &mut Context<Self>) {
        self.apply(cx, |model, clock| {
            model.close_panel_notes();
            model.reveal_cursor(clock, clock.now())
        });
    }

    /// Puts the keyboard cursor on a track of the open album (or the album open in a
    /// group) and brings it into view. Ignored without an open album.
    pub fn put_track_cursor(&mut self, track: usize, cx: &mut Context<Self>) {
        self.apply(cx, |model, clock| model.put_track_cursor(track, clock, clock.now()));
    }

    /// Half the track lines that fit the grid: how far a half-page moves the cursor.
    pub fn half_track_page(&self) -> isize {
        self.model.half_track_page()
    }

    /// Page through long warnings before paging the tracks underneath.
    pub fn page_tracks(&mut self, half_pages: isize, cx: &mut Context<Self>) {
        if self.notes_scroll.page(half_pages > 0, Clock::global(cx)) {
            cx.notify();
        } else {
            self.move_track(self.half_track_page() * half_pages, cx);
        }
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
        let _work = crate::debug::ui_work(cx, "input: album grid scroll");
        self.apply(cx, |model, clock| {
            // The card consumes its own wheel events. Scrolling the grid
            // outside it should not leave a floating note without its badge.
            model.close_notes();
            model.close_panel_notes();
            model.scroll_by(event.delta, clock, clock.now())
        });
    }

    fn move_by_rows(&mut self, rows: isize, cx: &mut Context<Self>) {
        if self.notes_scroll.page(rows > 0, Clock::global(cx)) {
            cx.notify();
            return;
        }
        if self.navigating_visual() {
            self.visual_rows(rows, cx);
            return;
        }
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
        self.activate(cx);
    }

    fn close_album(&mut self, _: &CloseAlbum, _: &mut Window, cx: &mut Context<Self>) {
        self.close_innermost(cx);
    }

    // ---- per-frame work ------------------------------------------------------------

    /// Animate the cursor without rebuilding the grid on every frame.
    /// Mount outside the cached center. A refresh there rebuilds all
    /// nested views, including the grid.
    pub fn ring_overlay(&mut self) -> impl Fn() -> AnyElement + use<> {
        let slot = LiveSlot::<MovingRing>::default();
        let signal = Rc::new(std::cell::OnceCell::new());
        self.ring_slot = Some(slot.clone());
        let titles = self.titles.clone();
        let mark = self.cursor_mark.clone();
        let shadow = self.ring_shadow.clone();
        move || {
            let shadow = shadow.clone();
            let mark = mark.clone();
            let signal = signal.clone();
            let slot = slot.clone();
            // The ring moves in and out of the cached grid. Reserve its
            // place even while it rests so later controls keep their order.
            let ring = canvas(
                |_, _, _| (),
                move |_, _, window, cx| {
                    let draw = move |window: &mut Window, cx: &mut App| {
                        slot.paint(window, cx, |bounds, ring, window, cx| {
                            ring.paint(bounds, &mark, &shadow, window, cx)
                        });
                    };
                    if window.animation_paint_enabled() {
                        let signal = signal.get_or_init(|| cx.new(|_| ()));
                        window.paint_animation_for(Some(signal), cx, draw.clone(), draw);
                    } else {
                        draw(window, cx);
                    }
                },
            )
            .absolute()
            .size_full();
            div().absolute().inset_0().child(titles.layer()).child(ring).into_any_element()
        }
    }

    /// A page switch can hide the grid without rendering it again. Invalidate
    /// the old placement and keep the cursor with the grid during a crossfade.
    pub fn prepare_ring_overlay(&mut self, visible: bool) {
        self.titles.begin(false);
        if let Some(slot) = &self.ring_slot {
            slot.clear();
        }
        self.ring_separate = visible;
    }

    /// Builds the elements of one frame for the given bounds.
    fn build(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        self.titles.begin(false);
        if let Some(slot) = &self.ring_slot {
            slot.clear();
        }
        let frame = Frame::begin(window, cx);
        let now = frame.now;
        let palette = frame.palette;
        let (width, height) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
        let (origin_x, origin_y) = (f32::from(bounds.origin.x), f32::from(bounds.origin.y));
        let target_width = self.width_hint.target_width(width, window.scale_factor()).unwrap_or(0.0);
        self.scroll_playlist_drag(now, bounds, window, cx);
        let keyboard_visible = crate::keyboard_cursor::grid_visible(window, cx);
        if keyboard_visible {
            self.model.resume_cover(Clock::global(cx), now);
        }
        let resizing = self.model.viewport.0 > 0. && self.model.viewport.0 != width;
        let prepared = self.model.prepare_layout(now, width, height, target_width, origin_x, Clock::global(cx));
        if width > 0.0
            && height > 0.0
            && let Some(load) = self.initial_covers.take()
        {
            let visible = prepared.layout.albums_in(prepared.visible.clone());
            let missing: Vec<_> =
                self.model.albums[visible].iter().map(|tile| tile.key).filter(|key| !self.has_cover(*key)).collect();
            for (key, image) in load(&missing, cx) {
                ImageStore::track(cx, &image);
                self.model.set_cover(key, image, None);
            }
        }
        if let Some(near) = &mut self.panel_end {
            let layout = &prepared.layout;
            let next = layout.panels.iter().any(|slot| {
                slot.height_rest > 0.
                    && layout.panel_top(slot.row, true) + slot.height_rest <= prepared.scroll + height + 200.
            });
            if *near != next {
                *near = next;
                self.model.report_range_again();
            }
        }
        self.model.report_range(&prepared, now);
        for event in self.model.take_events() {
            cx.emit(event);
        }
        let layout = &prepared.layout;
        let cols = layout.cols;
        if layout.rows > 0 {
            self.shadow.prepare(layout.cover, self.portraits, cx);
        }

        // Positions land on device pixels of the window, not only of the grid: the
        // grid itself moves by fractions of a pixel while a side panel slides, and
        // cells placed by their offset alone would shimmer on the way.
        let scale = window.scale_factor();
        // The content moves by whole device pixels, all of it at once: each row
        // rounded on its own from a fractional offset stepped at its own moment, so
        // that rows twitched against each other in the slow tail of a scroll.
        let scroll = self.model.device_scroll(prepared.scroll, scale);
        if layout.rows == 0 {
            self.swipe.clear();
        } else {
            let content_height = (layout.total_height(false) - scroll).min(height);
            self.swipe
                .record_bounds(Bounds::new(bounds.origin, gpui::size(bounds.size.width, px(content_height))), window);
        }
        let (swipe, settling) = self.swipe.sample(now, Clock::global(cx));
        let swipe = px((f32::from(swipe) * scale).round() / scale);
        let snap_x = move |value: f32| ((origin_x + value) * scale).round() / scale - origin_x;
        let snap_y = move |value: f32| snap_row(origin_y + value, scale) - origin_y;
        let mut animating = self.visual.tick(now) || prepared.moving || settling;
        animating |= self.model.update_playing_titles(
            palette.text,
            Theme::global(cx).target_palette().accent_soft,
            Clock::global(cx),
            now,
        );
        self.bars_frame = self.bars.frame(window, cx);
        let mut content: Vec<AnyElement> = Vec::new();
        let selected = self.model.selected;
        let model::CursorFrame { focus, target, tile: ring, group_album } = if self.cursor_enabled {
            self.model.cursor_frame(keyboard_visible, self.focus.is_focused(window), now)
        } else {
            Default::default()
        };
        // The open cover and the selection can be different tiles.
        let mut selected_place = None;
        let mut ring_place = None;

        // A stand-in moves from the previous shape to the new target's laid-out bounds.
        let origin = bounds.top() - px(scroll);
        let delta = origin - std::mem::replace(&mut self.cursor_origin, origin);
        let mut last_shape = self.cursor_mark.take();
        // The layout moves both endpoints while the cursor changes shape.
        if let Some(shape) = &mut last_shape {
            shape.bounds.origin.y += delta;
        }
        if let Some(morph) = &mut self.morph {
            morph.from.bounds.origin.y += delta;
        }
        let clock = Clock::global(cx);
        if !keyboard_visible {
            self.morph = None;
        } else if target != self.cursor_target {
            self.morph = match (self.cursor_target, target, last_shape, self.model.track_ring) {
                (Some(cursor::Target::Track(a, _)), Some(cursor::Target::Track(b, _)), Some(shape), Some(ring))
                    if a == b =>
                {
                    Some(cursor::Morph::along_rows(self.morph, shape, ring, now))
                }
                (Some(from), Some(to), Some(shape), _) => {
                    cursor::Morph::retarget(self.morph, from, to, shape, clock, now)
                }
                _ => None,
            };
        }
        self.cursor_target = target;
        // A reordered track already carries its outline along its own path.
        let follows_row = self.playlist_editing
            && self
                .model
                .open_panel()
                .and_then(Panel::album_body)
                .is_some_and(|body| !body.row_motion.done(now) && body.row_offset(body.cursor, now).abs() > 0.001);
        // A long animated jump can move less than one screen per frame.
        // Leave the ring on its destination instead of sweeping it across unrelated rows.
        let long_jump = (self.model.scroll_offset() - scroll).abs() > height;
        if follows_row
            || long_jump
            || delta.abs() > px(height)
            || clock.reduce_motion()
            || self.morph.is_some_and(|morph| !morph.moving(now))
        {
            self.morph = None;
        }
        let morphing = self.morph.is_some();
        animating |= morphing;

        // Which titles are marquees this frame: the selected tile's (the cursor), the one
        // the pointer is on (which scrolls once it has rested there), and for a moment
        // the ones before them, gliding back to their start.
        let cursor_tile = focus.and_then(|_| self.model.key_at(selected));
        let mut marquee_tiles: Vec<AlbumKey> = cursor_tile.into_iter().collect();
        if let Some(pointer) = self.pointer_tile.filter(|key| Some(*key) != cursor_tile) {
            marquee_tiles.push(pointer);
        }
        for left in self.marquee_tiles.iter().filter(|key| !marquee_tiles.contains(key)) {
            self.marquee_left.push((*left, now));
        }
        self.marquee_left
            .retain(|(key, since)| !marquee_tiles.contains(key) && now.since(*since) < marquee::SETTLE_SECONDS + 0.1);
        self.marquee_tiles = marquee_tiles;
        let settling: Vec<AlbumKey> = self.marquee_left.iter().map(|(key, _)| *key).collect();

        let tiles = || {
            self.model.tile_places(layout, prepared.visible.clone(), scroll, now).map(|(album, place, opacity)| {
                (album, Place { left: snap_x(place.left), top: snap_y(place.top), ..place }, opacity)
            })
        };
        // Only a column change or a playlist insertion can wrap moving tiles
        // across rows. The filter keeps each row separate.
        let mut crossing = Vec::new();
        let mut widest = 0.0_f32;
        let reflow = !self.model.filtering_tiles && !self.model.reflow.done(now);
        // The panel is translucent. During a column change, keep covers,
        // captions, pointer targets and the ring on their own side of it.
        let clip_tile = |index: usize, span: Range<f32>, element: AnyElement| {
            if !reflow || layout.panels.is_empty() {
                return Some(element);
            }
            let band = layout.tile_band(index, scroll);
            if span.end <= band.start || span.start >= band.end || band.is_empty() {
                return None;
            }
            if span.start >= band.start && span.end <= band.end {
                return Some(element);
            }
            let top = snap_y(band.start);
            let bottom = snap_y(band.end);
            Some(
                div()
                    .absolute()
                    .left_0()
                    .top(px(top))
                    .w_full()
                    .h(px(bottom - top))
                    .overflow_hidden()
                    .child(div().absolute().left_0().top(px(-top)).w_full().h(px(height)).child(element))
                    .into_any_element(),
            )
        };
        if reflow {
            for (album, place, opacity) in tiles() {
                if opacity > 0.0 && place.visible_in(layout) {
                    widest = widest.max(place.side);
                    crossing.push((album, place));
                }
            }
            crossing.sort_unstable_by(|a, b| a.1.left.total_cmp(&b.1.left));
        }
        // Departing cells are paint only. Selection and hit testing already
        // belong to the new results, even on the first frame of the fade.
        for (slot, (album, place, opacity)) in self.model.leaving_tiles(now).enumerate() {
            if opacity <= 0.0 || !place.visible_in(layout) {
                continue;
            }
            let side = place.side;
            let (art, _) = self.tile_art(album, side, now, palette.white(0.07), cover_shadow());
            let alpha = model::filter_caption_alpha(opacity);
            let tile = div()
                .id(("leaving-tile", slot))
                .absolute()
                .left(px(snap_x(place.left)))
                .top(px(snap_y(place.top)))
                .w(px(side))
                .h(px(side + layout.metrics.caption))
                .opacity(opacity)
                .child(art)
                .children(self.tile_caption(album, side, Title::Plain, 0.0, alpha, &frame));
            content.push(tile.into_any_element());
        }
        if let Some((last, opacity)) = self.model.leaving_panel(now) {
            let place = PanelPlace {
                panel: &last.panel,
                tile: &last.tile,
                slot: self.model.panels.len(),
                top: snap_y(last.top),
                scroll_fraction: 0.0,
                left: snap_x(self.model.metrics.pad_x),
                shown: last.shown,
                focus: None,
                group_album: None,
            };
            let (panel, _, _) = self.render_panel(place, layout, &frame, window, cx);
            content
                .push(div().id("leaving-panel").absolute().inset_0().opacity(opacity).child(panel).into_any_element());
        }
        for (album, place, mut opacity) in tiles() {
            if album == selected {
                selected_place = Some(place);
            }
            if ring.is_some_and(|r| r.album == album) {
                ring_place = Some(place);
            }
            // An expanded panel can keep a row active long after its tiles left the viewport.
            if opacity == 0.0 || !place.visible_in(layout) {
                continue;
            }
            let key = self.model.albums[album].key;
            let title = if Some(key) == cursor_tile {
                Title::Marquee { cursor: true }
            } else if self.marquee_tiles.contains(&key) || settling.contains(&key) {
                Title::Marquee { cursor: false }
            } else {
                Title::Plain
            };
            let caption = (place.top + place.side < height || title != Title::Plain).then(|| {
                if self.model.filtering_tiles {
                    return (title, model::filter_caption_alpha(opacity));
                }
                let first = crossing.partition_point(|(_, p)| p.left + widest + Place::CAPTION_FADE <= place.left);
                let alpha = crossing[first..]
                    .iter()
                    .take_while(|(_, p)| p.left < place.left + place.side + Place::CAPTION_FADE)
                    .filter(|(index, _)| *index != album)
                    .map(|(_, p)| place.caption_clearance(*p, layout.metrics.caption))
                    .fold(1.0_f32, f32::min);
                (title, alpha)
            });
            if let Some((start, fade)) = self.appended
                && album >= start
                && !fade.done(frame.now)
            {
                opacity *= fade.value(frame.now);
                animating = true;
            }
            let (cell, fading) = self.render_cell(album, place, opacity, caption, layout, &frame, window, cx);
            animating |= fading;
            content.extend(clip_tile(album, place.top..place.top + place.side + layout.metrics.caption, cell));
        }

        // The selection ring, above the covers. It is drawn around the cell where the
        // cell is drawn, also while the cells glide to new columns, so that it never
        // leaves its cell or blinks.
        let model = &self.model;
        let mut tile_ring = None;
        let mut keep_titles_inline = false;
        let mut inline_ring = prepared.pulse.is_some() || prepared.ring_moving;
        if let Some(tile @ model::TileRing { album, opacity, pulse }) = ring {
            let (offset_x, offset_y) = (model.ring.0.value(now), model.ring.1.value(now));
            let outset = RING_GAP + RING_WIDTH;
            let place = ring_place.unwrap_or(Place {
                left: layout.column_left(album % cols),
                top: layout.row_top(layout.row_of(album), false) - scroll,
                side: layout.cover,
            });
            let anchor = RingAnchor {
                place,
                scroll_target: model.reflow.done(now).then(|| {
                    let goal = model.scroll.target();
                    (layout.row_top(layout.row_of(album), false) - goal, goal - prepared.scroll)
                }),
            };
            let (left, top) = anchor.position(bounds.origin, scale, offset_x, offset_y);
            let side = place.side + 2.0 * outset;
            let ring_radius = if self.portraits { side / 2.0 } else { radius::COVER + outset };
            let in_view = ring_in_view(top, side, height);
            if target == Some(cursor::Target::Tiles) && (keyboard_visible || in_view) {
                let ring = Bounds::new(
                    point(bounds.origin.x + px(left) + swipe, bounds.origin.y + px(top)),
                    gpui::size(px(side), px(side)),
                );
                // A move out of the cover starts at the opacity already on screen.
                // A move into it supplies its own fade.
                let alpha = if morphing || self.page_morph { 1. } else { opacity };
                self.cursor_mark.set(Some(cover_ring(ring, ring_radius, palette.text, alpha)));
            }
            // While the cursor glides in from elsewhere, its stand-in is the ring.
            if in_view && opacity > 0.0 && !(focus == Some(GridFocus::Tiles) && (morphing || self.page_morph)) {
                // After a jump the ring swells a little and glows once, where the
                // cursor landed; with reduced motion it only brightens.
                if let Some(slot) = &self.ring_slot
                    && self.ring_separate
                    && inline_ring
                    && !animating
                    && !resizing
                    && ring_place.is_some()
                    && swipe == px(0.)
                    && focus == Some(GridFocus::Tiles)
                    && opacity == 1.
                    && self.tag_notes.is_none()
                    && model.notes_open().is_none()
                    && clear_of_index(width, place, model.ring.0, now, prepared.pulse.is_some())
                {
                    tile_ring = Some(
                        slot.placeholder(MovingRing {
                            offset: model.ring,
                            pulse: prepared.pulse,
                            anchor,
                            side,
                            radius: ring_radius,
                            color: palette.text,
                        })
                        .absolute()
                        .inset_0()
                        .into_any_element(),
                    );
                    inline_ring = false;
                } else {
                    let clearance = top.min(height - top - side).min(left).min(width - left - side);
                    let motion = if Clock::global(cx).reduce_motion() { 0.0 } else { pulse };
                    let (grow, stroke) = ring_pulse_size(side, clearance, motion);
                    let shadow = (!resizing && !reflow && tile.steady()).then(|| self.ring_shadow.clone());
                    keep_titles_inline = !tile.steady()
                        || focus != Some(GridFocus::Tiles)
                        || !clear_of_index(width, place, model.ring.0, now, false);
                    let titles = self.titles.clone();
                    tile_ring = clip_tile(
                        album,
                        top - grow..top + side + grow,
                        canvas(
                            |_, _, _| (),
                            move |bounds, _, window, cx| {
                                let draw = move |window: &mut Window, cx: &mut App| {
                                    let border = Rgba { a: opacity, ..palette.text };
                                    paint_cover_ring(
                                        bounds,
                                        ring_radius + grow,
                                        stroke,
                                        border,
                                        pulse,
                                        window,
                                        shadow.as_ref().map(|s| (s, &*cx)),
                                    );
                                };
                                if titles.scrolling() {
                                    let mask = window.content_mask();
                                    titles.above(move |window, cx| {
                                        window.with_content_mask(Some(mask), |window| draw(window, cx));
                                    });
                                } else {
                                    draw(window, cx);
                                }
                            },
                        )
                        .absolute()
                        .left(px(left - grow))
                        .top(px(top - grow))
                        .size(px(side + 2.0 * grow))
                        .into_any_element(),
                    );
                }
            }
        }

        // The open tag notes, over the covers below their tile: drawn after every cell
        // and panel, so that nothing hides them.
        // They fade in and out: the card that closes stays where it was while it fades.
        let open_card = model.notes_open().zip(selected_place).map(|(index, place)| {
            let card_width = NOTES_WIDTH.min(width - 16.0).max(120.0);
            TagNotes {
                key: model.albums[index].key,
                notes: model.albums[index].notes.clone(),
                left: place.left.min(width - card_width - 8.0).max(8.0),
                above: place.top + NOTES_INSET - 6.0,
                below: place.top + NOTES_INSET + NOTES_BADGE + 6.0,
                width: card_width,
                shown: Tween::fixed(0.0),
            }
        });
        let mut panel_notes = None;
        let mut scroll_fraction = 0.0;
        let goal = model.scroll.target();
        let final_scroll = model.device_scroll(goal, scale);

        // The cursor inside a panel shows only while the grid has the keyboard.
        for slot in &layout.panels {
            let Some(panel) = model.panels.get(slot.panel) else { continue };
            let panel_y = layout.panel_top(slot.row, false);
            let top = panel_y - scroll;
            let shown = (slot.height_now - model.metrics.row_gap).max(0.0);
            if shown < 1.0 || top > height || top + shown < 0.0 {
                continue;
            }
            let focus = focus.filter(|_| !panel.closing);
            let place = PanelPlace {
                panel,
                tile: &model.albums[panel.album],
                slot: slot.panel,
                top: snap_y(top),
                // Start at the final pixel and add the remaining travel. Otherwise
                // the last frame can move one pixel as the row takes over the ring.
                scroll_fraction: snap_y(panel_y - final_scroll) - snap_y(top) + (goal - prepared.scroll),
                left: snap_x(model.metrics.pad_x),
                shown,
                focus,
                group_album: group_album.filter(|_| !panel.closing),
            };
            if focus == Some(GridFocus::Tracks) {
                scroll_fraction = place.scroll_fraction;
            }
            let (element, settling, overlay) = self.render_panel(place, layout, &frame, window, cx);
            animating |= settling;
            if overlay.is_some() {
                panel_notes = overlay;
            }
            content.push(element);
        }
        // Keep both outlines above the panel shadow. Otherwise it darkens the
        // top of the tile ring on the first frame after the transition.
        content.extend(tile_ring);
        // The stand-in of the cursor, above the panels, on its way to where the cursor
        // is drawn in this frame (noted while the frame is prepared, before this paints).
        if let Some(morph) = self.morph {
            let mark = self.cursor_mark.clone();
            // This canvas is outside the rows' clip. Give the moving outline
            // the same top edge while the playlist header is pinned.
            let pinned = model.open_panel().and_then(|panel| {
                let top = layout.panel_top(layout.row_of(panel.album), false) - scroll;
                let (_, geometry) = panel.album_frame(model.panel_width())?;
                (focus == Some(GridFocus::Tracks) && geometry.playlist && top <= 0.0).then(|| geometry.list_top())
            });
            content.push(
                canvas(
                    |_, _, _| (),
                    move |mut bounds, _, window, _| {
                        if let Some(to) = mark.get() {
                            let mut shape = morph.at(&to, now);
                            if morph.track_ring.is_some() {
                                let y = f32::from(shape.bounds.origin.y) + scroll_fraction;
                                shape.bounds.origin.y = px(snap_row(y, scale));
                            }
                            if let Some(height) = pinned {
                                bounds.origin.y += px(height);
                                bounds.size.height = (bounds.size.height - px(height)).max(px(0.0));
                                window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
                                    shape.paint(window)
                                });
                            } else {
                                shape.paint(window);
                            }
                        }
                    },
                )
                .absolute()
                .size_full()
                .into_any_element(),
            );
        }
        self.tag_notes = TagNotes::follow(self.tag_notes.take(), panel_notes.or(open_card), Clock::global(cx), now);
        let card = self.tag_notes.as_ref();
        let key = card.filter(|card| card.shown.target() > 0.0).map(|card| card.key);
        animating |= self.notes_scroll.update(key, now);
        if let Some(card) = card {
            animating |= !card.shown.done(now);
            content.push(card.element(
                layout.clear_height(),
                now,
                Clock::global(cx).reduce_motion(),
                &palette,
                &self.notes_scroll.handle,
                cx,
            ));
        }

        self.titles.begin(
            self.ring_slot.is_some()
                && self.shadow.image(layout.cover).is_some()
                && self.ring_separate
                && !animating
                && !inline_ring
                && !keep_titles_inline
                && !resizing
                && !reflow
                && !model.filtering_tiles
                && model.panels.is_empty()
                && !self.page_morph
                && swipe == px(0.)
                && model.notes_open().is_none()
                && self.tag_notes.is_none()
                && !Clock::global(cx).reduce_motion(),
        );
        if animating || inline_ring {
            crate::debug::animate(window, cx, "grid");
        }
        self.bars.finish(window, cx);

        let content = div()
            .size_full()
            .relative()
            .left(swipe)
            .font_family(frame.font.clone())
            .text_color(palette.text)
            .children(content);
        // A filter can bring a whole row in from beyond either side. Clip
        // its artwork, captions and cursor together, leaving idle shadows free.
        let filtering = model.filtering_tiles && !model.reflow.done(now);
        // The left panel ends one gap before the grid. The letter index
        // starts directly at the right edge.
        let gutter = if filtering && swipe == px(0.0) { theme::size::GAP } else { 0.0 };
        div()
            .relative()
            .left(px(-gutter))
            .pl(px(gutter))
            .w(px(width + gutter))
            .h(px(height))
            .when(filtering || swipe != px(0.0), |grid| grid.overflow_hidden())
            .child(content)
            .into_any_element()
    }

    /// Round both the artwork and the selection ring for artist grids.
    pub fn use_portraits(&mut self) {
        self.portraits = true;
    }

    /// The picture of a tile `side` wide: the album's cover, or the collage of a
    /// group. The flag says whether a cover is still fading in.
    fn tile_art(
        &self,
        album: &GridAlbum,
        side: f32,
        now: Time,
        hairline: Rgba,
        shadow: Vec<gpui::BoxShadow>,
    ) -> (AnyElement, bool) {
        let background = placeholder(album.colors.primary);
        let radius = px(if self.portraits { side / 2.0 } else { radius::COVER });
        let own = self.model.tile_cover(&album.key);
        let collage = self.model.visible_collage(album, now);
        let outgoing = self.model.outgoing.get(&album.key);
        let single = match collage {
            [] if outgoing.is_none() => Some(album.key),
            [key] if own.is_none() && outgoing.is_none() => Some(*key),
            _ => None,
        };
        if let Some(key) = single {
            match self.model.tile_cover(&key) {
                Some(loaded) if loaded.opacity(now) >= 1.0 => {
                    let image = loaded.image.clone();
                    let cover = if self.portraits || image.frame_count() != 1 {
                        img(image)
                            .size(px(side))
                            .rounded(radius)
                            .bg(background)
                            .border_1()
                            .border_color(hairline)
                            .shadow(shadow)
                            .object_fit(ObjectFit::Cover)
                            .into_any_element()
                    } else {
                        cover_canvas(image, side, radius)
                            .rounded(radius)
                            .bg(background)
                            .border_1()
                            .border_color(hairline)
                            .shadow(shadow)
                            .into_any_element()
                    };
                    return (cover, false);
                }
                None => {
                    let mut cover = div()
                        .size(px(side))
                        .rounded(radius)
                        .bg(background)
                        .border_1()
                        .border_color(hairline)
                        .shadow(shadow);
                    if self.playlist_editing && album.key == AlbumKey(u64::MAX) {
                        let ink = Rgba { r: 1.0, g: 1.0, b: 1.0, a: 0.65 };
                        cover = cover.flex().items_center().justify_center().child(icon(Icon::Add, side * 0.4, ink));
                    } else if album.missing_cover {
                        cover = crate::fades::missing_art(cover, side, album.colors.primary);
                    }
                    return (cover.into_any_element(), false);
                }
                Some(_) => {}
            }
        }

        let mut fading = false;
        let pieces = if collage.is_empty() && album.missing_cover && outgoing.is_some() {
            vec![crate::fades::missing_art(div().absolute().inset_0().rounded(radius), side, album.colors.primary)]
        } else {
            let keys = if collage.is_empty() { std::slice::from_ref(&album.key) } else { collage };
            collage_cells(keys, side, radius, background, |key| {
                let loaded = self.model.tile_cover(key)?;
                let opacity = loaded.opacity(now);
                fading |= opacity < 1.0;
                Some((loaded.image.clone(), opacity))
            })
        };
        let picture = own
            .filter(|_| !collage.is_empty())
            .map(|cover| (&cover.image, Motion::COVER.easing.apply(cover.opacity(now))))
            .or_else(|| outgoing.map(|picture| (&picture.image, picture.opacity(now))));
        let over_collage =
            picture.map(|(image, opacity)| {
                fading = true;
                div().absolute().left_0().top_0().size(px(side)).child(
                    img(image.clone()).size(px(side)).rounded(radius).object_fit(ObjectFit::Cover).opacity(opacity),
                )
            });
        let art = div()
            .size(px(side))
            .relative()
            .rounded(radius)
            .shadow(shadow)
            .children(pieces)
            .children(over_collage)
            // A hairline that keeps dark covers apart from the dark ground.
            .child(div().absolute().inset_0().rounded(radius).border_1().border_color(hairline));
        (art.into_any_element(), fading)
    }

    /// One cell at its place; a title that does not fit scrolls while `marquee` (the
    /// selected cell of a focused grid). The flag says whether its cover is still
    /// fading in.
    #[allow(clippy::too_many_arguments)]
    fn render_cell(
        &self,
        index: usize,
        place: Place,
        opacity: f32,
        caption: Option<(Title, f32)>,
        layout: &GridLayout,
        frame: &Frame,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (AnyElement, bool) {
        let album = &self.model.albums[index];
        let key = album.key;
        let palette = &frame.palette;
        let side = place.side;
        // Only build scrolling captions on the few tiles that need them.
        // Each line still waits for the pointer to rest on that line.
        let pointer = cx.listener(move |this, hovered: &bool, _, cx| {
            let target = hovered.then_some(key);
            if (*hovered || this.pointer_tile == Some(key)) && this.pointer_tile != target {
                this.pointer_tile = target;
                cx.notify();
            }
        });
        let (cell, hover) = hover_surface(("album", key.0), window, cx, pointer);
        let fade = place.top < COVER_SHADOW_TAIL + SHADOW_FADE as f32;
        let cached = self.shadow.image(side);
        let separate = fade || cached.is_some();
        let native_shadow = if separate { Vec::new() } else { cover_shadow() };
        let (art, fading) = self.tile_art(album, side, frame.now, palette.white(0.07 + hover * 0.26), native_shadow);
        let shadow = separate.then(|| {
            let titles = self.titles.clone();
            let above = titles.clone();
            let radius = gpui::Corners::all(px(if self.portraits { side / 2. } else { radius::COVER }));
            canvas(
                move |_, _, _| titles.masks(),
                move |bounds, masks, window, _| {
                    let shadow = std::cell::LazyCell::new(cover_shadow);
                    let paint = |window: &mut Window, alpha: f32| {
                        if alpha == 1.
                            && cached.as_ref().is_some_and(|image| shadow::paint(window, bounds, image, &masks, &above))
                        {
                            return;
                        }
                        let mut layer = shadow[0].clone();
                        layer.color.a *= alpha;
                        window.paint_drop_shadows(bounds, radius, &[layer]);
                    };
                    if fade {
                        window.paint_layer(|window| fade_shadow(window, bounds.top() - px(COVER_SHADOW_TAIL), paint));
                    } else {
                        paint(window, 1.);
                    }
                },
            )
            .absolute()
            .top_0()
            .left_0()
            .size(px(side))
        });
        // A small warning in the top left corner of an album whose tags have notes; a
        // click opens them (as `!` does for the selected tile).
        let open = self.model.notes_open() == Some(index);
        let notes = (!album.notes.is_empty()).then(|| {
            notes_badge(NOTES_BADGE, open, palette)
                .id(("notes", index))
                .absolute()
                .top(px(NOTES_INSET))
                .left(px(NOTES_INSET))
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    let _work = crate::debug::ui_work(cx, "input: album notes click");
                    cx.stop_propagation();
                    window.focus(&this.focus, cx);
                    let Some(index) = this.model.index_of(key) else { return };
                    this.apply(cx, |model, clock| model.click_notes(index, clock, clock.now()));
                }))
        });

        let menu = GridMenuTarget::Tile(key);
        let cell = cell
            .absolute()
            .left(px(place.left))
            .top(px(place.top))
            .w(px(side))
            .h(px(side + layout.metrics.caption))
            .opacity(opacity)
            .cursor_pointer()
            .on_mouse_down(MouseButton::Right, right_click_menu(menu, cx))
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                let _work = crate::debug::ui_work(cx, "input: album grid click");
                window.focus(&this.focus, cx);
                // The tiles may have changed since this frame: go by the key.
                let Some(index) = this.model.index_of(key) else { return };
                if !this.playlist_editing && this.visual_click(event, Scope::Tiles, index, cx) {
                    return;
                }
                if event.click_count() >= 2 {
                    cx.emit(GridEvent::Play(key));
                } else {
                    this.apply(cx, |model, clock| model.activate(index, clock, clock.now()));
                }
            }))
            .children(shadow)
            .child(art)
            .children(self.loading.indicator((key, None), frame.now, window, cx).map(|i| i.cover(side)))
            .children(self.like_control(key, None, window, cx).and_then(|heart| {
                let show = (!self.liked_collection && self.likes[&(key, None)])
                    || (self.cursor_enabled
                        && self.model.selected == index
                        && self.focus.is_focused(window)
                        && crate::keyboard_cursor::visible(window, cx));
                let amount = focus_fade(("tile-heart", key.0), show, window, cx).max(hover);
                (amount > 0. || self.pointer_tile == Some(key)).then(|| {
                    let inset = like_inset(side, self.portraits);
                    div()
                        .absolute()
                        .top(px(inset))
                        .right(px(inset))
                        .rounded_full()
                        .opacity(amount)
                        .bg(palette.black(0.62))
                        .child(heart)
                })
            }))
            .children(self.visual.cover(Scope::Tiles, index, key, side, frame))
            .children(notes);
        let Some((title, alpha)) = caption else {
            return (cell.into_any_element(), fading);
        };
        (cell.children(self.tile_caption(album, side, title, hover, alpha, frame)).into_any_element(), fading)
    }

    fn tile_caption(
        &self,
        album: &GridAlbum,
        side: f32,
        title: Title,
        hover: f32,
        alpha: f32,
        frame: &Frame,
    ) -> [AnyElement; 2] {
        let key = album.key;
        let palette = &frame.palette;
        let title_color = self.model.title_color(key, palette.text, frame.now);
        [
            div()
                .id(("cell-title", key.0))
                .opacity(alpha)
                .mt(px(9.0))
                .w(px(side))
                .h(px(text::BODY.line))
                .text_size(px(text::BODY.size))
                .line_height(px(text::BODY.line))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(title_color)
                .map(|line| match title {
                    Title::Marquee { cursor } => {
                        line.child(self.titles.title("cell-title", album.title.clone(), cursor))
                    }
                    Title::Plain => line.truncate().child(crate::format::label(album.title.clone())),
                })
                .into_any_element(),
            div()
                .w(px(side))
                .h(px(text::SMALL.line))
                .opacity(alpha)
                .text_size(px(text::SMALL.size))
                .line_height(px(text::SMALL.line))
                .text_color(mix(palette.text_3, palette.text, hover * 0.48))
                .map(|line| match title {
                    Title::Marquee { cursor } => {
                        line.child(self.titles.title("cell-artist", album.artist.clone(), cursor))
                    }
                    Title::Plain if !album.collage.is_empty() => line.truncate().child(crate::fades::LiveLabel::row(
                        "group-caption",
                        crate::format::label(album.artist.clone()),
                    )),
                    Title::Plain => line.truncate().child(crate::format::label(album.artist.clone())),
                })
                .into_any_element(),
        ]
    }

    /// The panel of a tile. The flag says whether its content is still appearing.
    fn render_panel(
        &self,
        place: PanelPlace<'_>,
        layout: &GridLayout,
        frame: &Frame,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (AnyElement, bool, Option<TagNotes>) {
        let mut overlay = None;
        let PanelPlace { top, shown, panel, .. } = place;
        let palette = &frame.palette;
        let colors = PanelColors::of(panel.tint.at(frame.now));
        let width = layout.width - 2.0 * self.model.metrics.pad_x;
        let reduce = Clock::global(cx).reduce_motion();
        let viewport = layout.height;

        let (children, settling) = match &panel.content {
            Content::Album(body) => {
                let geometry = body.geometry(width);
                let mut children = Vec::new();
                let frame_in = AlbumFrame { left: 0.0, top: 0.0, width, screen_top: top, shown, viewport };
                let settling = self.album_content(
                    body,
                    &geometry,
                    frame_in,
                    place,
                    reduce,
                    frame,
                    &mut children,
                    &mut overlay,
                    window,
                    cx,
                );
                (children, settling)
            }
            Content::Group(group) => {
                self.group_content(panel, group, width, place, reduce, frame, &mut overlay, window, cx)
            }
        };

        let background =
            linear_gradient(105.0, linear_color_stop(colors.start, 0.0), linear_color_stop(colors.end, 1.0))
                .color_space(ColorSpace::Oklab);
        let left = place.left;
        // The notch that joins the panel to the tile it belongs to.
        let notch_x = layout.column_center_x(panel.notch_column(frame.now, layout.cols)) - self.model.metrics.pad_x;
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
                    window.paint_path(path, Rgba { a: notch_color.a + 0.15, ..notch_color });
                }
            },
        )
        .absolute()
        .left_0()
        .top_0()
        .size_full();

        // Use the ordinary shadow while the panel is changing shape. At rest
        // the cached image can follow the panel through scrolling and playback.
        let fixed = panel.progress.done(frame.now) && !panel.closing && !settling;
        let element = div()
            .absolute()
            .left(px(left))
            .top(px(top))
            .w(px(width))
            .h(px(shown))
            .child(notch)
            .when(fixed, |panel| panel.child(self.panel_shadow.drop_layer(radius::CARD, 24., 50., -24., 0.8)))
            .child(
                div()
                    .size_full()
                    .rounded(px(radius::CARD))
                    .overflow_hidden()
                    .bg(background)
                    .border_1()
                    .border_color(palette.white(0.14))
                    .when(!fixed, |card| card.shadow(theme::drop_shadow(24., 50., -24., 0.8)))
                    // Clicks on the panel do not reach the grid below it; the wheel
                    // and the trackpad scroll the grid as anywhere else.
                    .block_mouse_except_scroll()
                    .when(self.playlist_editing && self.open_album() == Some(panel.key), |panel| {
                        panel
                            .on_mouse_move(cx.listener(Self::drag_playlist))
                            .on_mouse_up(MouseButton::Left, cx.listener(Self::release_playlist))
                            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::release_playlist))
                    })
                    .child(div().relative().w_full().h(px(panel.rest_height(width))).children(children))
                    // Closing controls still paint but no longer accept clicks.
                    .when(panel.closing, |body| body.child(div().absolute().inset_0().block_mouse_except_scroll())),
            )
            .into_any_element();
        (element, settling, overlay)
    }

    /// The large cover at the left of an album's panel.
    fn large_cover(&self, key: AlbumKey, colors: CoverColors, missing: bool, side: f32) -> Div {
        let image = self
            .model
            .large_cover
            .as_ref()
            .filter(|(owner, _)| *owner == key)
            .map(|(_, image)| image.clone())
            .or_else(|| self.model.panel_cover(&key).map(|cover| cover.image.clone()));
        let mut cover = div()
            .size(px(side))
            .rounded(px(radius::COVER))
            .bg(placeholder(colors.primary))
            .shadow(theme::drop_shadow(16.0, 36.0, -10.0, 0.65));
        if let Some(image) = image {
            cover = cover.child(img(image).size(px(side)).rounded(px(radius::COVER)).object_fit(ObjectFit::Cover));
        } else if missing {
            cover = crate::fades::missing_art(cover, side, colors.primary);
        }
        cover
    }

    /// The title, the line of links and the track list of an album, laid out by
    /// `geometry` from the place `at` within the panel. Pushes the elements to
    /// `children` and returns whether lines are still appearing.
    #[allow(clippy::too_many_arguments)]
    fn album_content(
        &self,
        body: &AlbumBody,
        geometry: &PanelGeometry,
        at: AlbumFrame,
        place: PanelPlace<'_>,
        reduce: bool,
        frame: &Frame,
        children: &mut Vec<AnyElement>,
        overlay: &mut Option<TagNotes>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let palette = &frame.palette;
        let white = |alpha: f32| palette.white(alpha);
        let key = body.key;
        let album_menu = GridMenuTarget::Album(key);
        let age = frame.now.since(body.shown_at);
        // How far the content has appeared: the header first, then line after line.
        let appear = |delay| panel_opacity(age, delay, reduce);
        let stagger = LINES_STAGGER.min(0.3 / geometry.rows.max(1) as f32);
        let mut settling = !reduce && age < LINES_DELAY + geometry.rows as f32 * stagger + LINE_FADE;
        let in_meta = place.focus == Some(GridFocus::Meta);
        let in_tracks = place.focus == Some(GridFocus::Tracks);
        let morphing = self.morph.is_some() || self.page_morph;
        let id_base = place.slot * 100_000;
        // Panel slots shift as preceding panels finish closing. The same album
        // can also appear in two groups during a transition.
        let panel = place.panel;
        let panel_key = panel.key;
        let meta_id: SharedString = format!("meta-{}-{}", panel_key.0, key.0).into();
        let track_id: SharedString = format!("track-{}-{}", panel_key.0, key.0).into();

        let pin = geometry.pinned_header(at.screen_top);
        if geometry.cover > 0.0
            && let Some(opacity) = appear(0.0)
        {
            let tile = place.tile;
            let side = geometry.cover;
            let cover = if geometry.playlist {
                let (art, fading) = self.tile_art(tile, side, frame.now, white(0.07), cover_shadow());
                settling |= fading;
                div().size(px(side)).child(art)
            } else if let Some(group) = panel.group()
                && let Some((index, _)) = &group.open
            {
                let album = &group.details.albums[*index];
                self.large_cover(key, album.colors, album.missing_cover, side)
            } else {
                self.large_cover(key, tile.colors, tile.missing_cover, side)
            };
            children.push(
                cover
                    .opacity(opacity)
                    .absolute()
                    .left(px(at.left + panel::PAD))
                    .top(px(at.top + panel::PAD + pin))
                    .on_mouse_down(MouseButton::Right, right_click_menu(album_menu, cx))
                    .into_any_element(),
            );
        }

        let text_left = at.left + geometry.text_left();
        let title = self.album_title(key, place);
        let empty_playlist = geometry.playlist && body.details.tracks.is_empty();
        let mut actions = div().flex().flex_none().gap(px(6.0));
        if !empty_playlist && self.album_play {
            actions = actions.child(
                Button::new(("play", id_base + key.0 as usize % 100_000), tr("ui-play"))
                    .icon(Icon::Play)
                    .style(ButtonStyle::Primary)
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(GridEvent::Play(key)))),
            );
            if geometry.all_actions && self.album_queue_actions {
                actions = actions
                    .child(
                        Button::new(("next", id_base), tr("ui-play-next-short"))
                            .on_click(cx.listener(move |_, _, _, cx| cx.emit(GridEvent::PlayNext(key)))),
                    )
                    .child(
                        Button::new(("queue", id_base), tr("ui-enqueue-short"))
                            .on_click(cx.listener(move |_, _, _, cx| cx.emit(GridEvent::Enqueue(key)))),
                    );
            }
        }
        if geometry.playlist {
            actions = actions.child(Button::new(("playlist-menu", id_base), "•••").on_click(cx.listener(
                move |_, _, window, cx| {
                    cx.emit(GridEvent::ContextMenu { target: album_menu, position: window.mouse_position() })
                },
            )));
        }
        // The line under the title: text and links between dots. Its first and last
        // parts (artist and year; tracks and length) always show; the foldable parts
        // between them (genres) that do not fit fold into a `+N` chip, which opens
        // them onto a second line.
        let text_width = (at.width - geometry.text_left() - panel::PAD).max(0.0);
        let meta_parts = &body.details.meta;
        let measure = |text: &str| text_width_of(window, text, &frame.font, META_SIZE);
        let separator = measure("·") + 2.0 * META_SEPARATOR;
        let widths: Vec<f32> = meta_parts.iter().map(|part| measure(&part.text)).collect();
        // The warning of an album with tag notes ends the line; its room is kept.
        let notes = &body.details.notes;
        let badge_room = if notes.is_empty() { 0.0 } else { NOTES_BADGE_GAP + NOTES_BADGE_INLINE };
        let text_width = (text_width - badge_room).max(0.0);
        let less = tr("ui-less");
        let chip_width = |count| measure(&format!("+{count}")).max(measure(less)) + 2.0 * CHIP_PAD + 2.0;
        body.folded.set(panel::fold_count(meta_parts, &widths, separator, text_width, chip_width));
        let room = body.meta_room.value(frame.now);
        let shift = (room - if body.meta_open { 1.0 } else { 0.0 }) * panel::META;
        let layout = panel::MetaLayout::new(meta_parts, body.folded.get(), body.meta_open || room > 0.0);
        let chip_size = if layout.first.contains(&None) { chip_width(body.folded.get()) } else { 0.0 };
        let chip = if body.meta_open { less.to_owned() } else { format!("+{}", body.folded.get()) };
        let fixed = separator * layout.first.len().saturating_sub(1) as f32 + chip_size;
        let first_widths = || layout.first.iter().flatten().map(|&i| widths[i]);
        let line_width = (first_widths().sum::<f32>() + fixed).min(text_width);
        let first_limit = panel::label_limit(first_widths(), text_width - fixed - 2.0);
        let second_limit = panel::label_limit(
            layout.second.iter().map(|&i| widths[i]),
            text_width + badge_room - separator * layout.second.len().saturating_sub(1) as f32 - 2.0,
        );
        let line = || {
            // The line reaches past the text by the links' padding on both sides, so
            // that the pill of a link at either end is not cut.
            div()
                .h(px(panel::META - 3.0))
                .flex()
                .items_center()
                .px(px(4.0))
                .mx(px(-4.0))
                .overflow_hidden()
                .whitespace_nowrap()
        };
        let mut stop = 0;
        let mut part_element = |index: Option<usize>, stop: &mut usize, extra: bool| -> AnyElement {
            let under_cursor = in_meta && body.link == *stop;
            let mut pill = |id: usize, rest: f32, hover: f32| {
                button_surface((meta_id.clone(), id), white(rest), white(hover), window, cx)
                    .flex_none()
                    .px(px(4.0))
                    .mx(px(-4.0))
                    .rounded(px(5.0))
            };
            match index {
                Some(index) => {
                    let part = &meta_parts[index];
                    let limit = if extra { second_limit } else { first_limit };
                    let label = if widths[index] > limit {
                        div()
                            .w(px(limit))
                            .h(px(panel::META - 3.0))
                            .child(marquee::marquee_when(
                                (meta_id.clone(), meta_parts.len() + 1 + index),
                                part.text.clone(),
                                part.link.is_some() && under_cursor,
                            ))
                            .into_any_element()
                    } else {
                        part.text.clone().into_any_element()
                    };
                    let Some(link) = part.link.filter(|_| !extra || body.meta_open) else {
                        return div().flex_none().child(label).into_any_element();
                    };
                    *stop += 1;
                    let rest = if under_cursor && !morphing { 0.22 } else { 0.0 };
                    pill(index, rest, rest + 0.12)
                        .when(under_cursor && !morphing, |link| link.text_color(white(1.0)))
                        .when(under_cursor, |link| {
                            link.child(cursor::marker(
                                &self.cursor_mark,
                                cursor::Shape::pill(Bounds::default(), 5.0, 0.22),
                            ))
                        })
                        .on_click(cx.listener(move |this, _, window, cx| {
                            window.focus(&this.focus, cx);
                            this.apply(cx, |model, _| {
                                model.click_meta(key, link);
                                false
                            });
                        }))
                        .child(label)
                        .into_any_element()
                }
                None => {
                    *stop += 1;
                    let label: SharedString = chip.clone().into();
                    // An id no part has: parts are counted from zero.
                    let rest = if under_cursor && !morphing { 0.3 } else { 0.14 };
                    pill(meta_parts.len(), rest, rest + 0.08)
                        .mx(px(0.0))
                        .w(px(chip_size))
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(under_cursor && !morphing, |chip| chip.text_color(white(1.0)))
                        .when(under_cursor, |chip| {
                            let radius = (panel::META - 3.0) / 2.0;
                            chip.child(cursor::marker(
                                &self.cursor_mark,
                                cursor::Shape::pill(Bounds::default(), radius, 0.3),
                            ))
                        })
                        .rounded_full()
                        .font_weight(FontWeight::SEMIBOLD)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            window.focus(&this.focus, cx);
                            this.apply(cx, |model, clock| model.toggle_meta(key, clock, clock.now()));
                        }))
                        .child(crate::fades::LiveLabel::new("genre-count", label))
                        .into_any_element()
                }
            }
        };
        let mut first = line().mt(px(3.0));
        for (place, part) in layout.first.iter().enumerate() {
            if place > 0 {
                first = first.child(div().flex_none().px(px(META_SEPARATOR)).child("·"));
            }
            first = first.child(part_element(*part, &mut stop, false));
        }
        let second = (!layout.second.is_empty()).then(|| {
            let mut second = line();
            for (place, index) in layout.second.iter().enumerate() {
                if place > 0 {
                    second = second.child(div().flex_none().px(px(META_SEPARATOR)).child("·"));
                }
                second = second.child(part_element(Some(*index), &mut stop, true));
            }
            let alpha = ((room - 0.45) / 0.55).clamp(0.0, 1.0);
            div().h(px(panel::META * room)).overflow_hidden().opacity(alpha).child(second)
        });
        if !notes.is_empty() {
            first = first.child(
                notes_badge(NOTES_BADGE_INLINE, body.notes_open, palette)
                    .id(("panel-notes", id_base))
                    .ml(px(NOTES_BADGE_GAP))
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        cx.stop_propagation();
                        window.focus(&this.focus, cx);
                        this.apply(cx, |model, _| model.toggle_panel_notes());
                    })),
            );
        }
        let meta = div()
            .text_size(px(META_SIZE))
            .line_height(px(panel::META - 3.0))
            .text_color(white(ink::META))
            .child(first)
            .children(second);
        let heading = div()
            .min_w_0()
            .h(px(panel::TITLE))
            .font_family(frame.display_font.clone())
            .font_weight(FontWeight::BOLD)
            .text_size(px(text::HEADING.size))
            .line_height(px(text::HEADING.line))
            .child(marquee::marquee(("panel-title", id_base), title));
        let header = div()
            .absolute()
            .left(px(text_left))
            .w(px((at.width - geometry.text_left() - panel::PAD).max(0.0)))
            .top(px(at.top + panel::PAD + pin))
            .flex()
            .on_mouse_down(MouseButton::Right, right_click_menu(album_menu, cx));
        // A press on an outgoing button must not follow its slot to the next playlist.
        let actions = actions.id(meta_id);
        let header = if geometry.playlist {
            header
                .items_center()
                .gap(px(12.0))
                .child(div().flex_1().min_w_0().flex().flex_col().child(heading.w_full()).child(meta.overflow_hidden()))
                .child(actions.flex_none())
        } else {
            header
                .flex_col()
                .child(div().flex().items_start().gap(px(12.0)).child(heading.flex_1()).child(actions))
                .child(meta)
        };
        children.extend(appear(0.0).map(|opacity| {
            header
                .opacity(opacity)
                .when(geometry.reasons, |header| {
                    header.child(
                        div()
                            .h(px(panel::REASONS))
                            .pt(px(4.0))
                            .flex()
                            .gap(px(5.0))
                            .overflow_hidden()
                            .children(body.details.reasons.iter().map(|reason| reason_chip(reason.clone(), palette))),
                    )
                })
                .into_any_element()
        }));

        // Only the lines on screen are built, whatever the length of the album.
        let rows = geometry.visible_rows(at.screen_top + at.top + shift, at.shown - at.top - shift, at.viewport);
        // A track's grey number and duration stand on the baseline of its title.
        let dim = theme::TextSize { size: text::SMALL.size, line: text::BODY.line };
        let dim_shift = theme::baseline_shift(window, &frame.font, text::BODY, dim);
        let row_start = children.len();
        let list_left = if geometry.playlist { panel::PAD } else { geometry.text_left() };
        let list_width = at.width - list_left - panel::PAD;
        let columns = geometry.columns as f32;
        let column_width = (list_width - (columns - 1.0) * panel::COLUMN_GAP) / columns;
        let column_left =
            |column: usize| at.left + list_left - 8.0 + column as f32 * (column_width + panel::COLUMN_GAP);
        let opacity_at = |row: usize| appear(LINES_DELAY + row as f32 * stagger);
        let moving = geometry.playlist && !reduce && !body.row_motion.done(frame.now);
        let rows = if moving {
            let margin = model::AlbumBody::EDIT_MARGIN;
            rows.start.saturating_sub(margin)..rows.end.saturating_add(margin)
        } else {
            rows
        };
        settling |= moving;
        let line_top = |row: usize| {
            let offset = if moving { body.row_offset(row, frame.now) } else { 0.0 };
            at.top
                + geometry.list_top()
                + shift
                + (row as f32 + offset) * geometry.pitch
                + (1.0 - opacity_at(row).unwrap_or_default()) * 6.0
        };
        // Playlist fills travel with their rows during edits. An album's
        // playing position can move independently of the keyboard outline.
        if !geometry.playlist {
            let playing = body.details.playing.and_then(|track| body.track_line(track)).map(|line| {
                let (column, index) = geometry.place(line);
                playback::Row { column, index }
            });
            settling |= body.playback.borrow_mut().draw(
                playing,
                (geometry.columns, geometry.rows),
                geometry.pitch,
                frame.now,
                Clock::global(cx),
                |row, offset, strength| {
                    let Some(opacity) = opacity_at(row.index) else { return };
                    let top = line_top(row.index) + offset;
                    let screen = at.screen_top + top;
                    if top < at.shown && screen < at.viewport && screen + geometry.pitch > 0.0 {
                        children.push(
                            div()
                                .absolute()
                                .left(px(column_left(row.column) + 1.0))
                                .top(px(top + 1.0))
                                .w(px(column_width + 14.0))
                                .h(px(geometry.pitch - 2.0))
                                .rounded(px(radius::ROW - 1.0))
                                .bg(white(PLAYING_FILL * strength * opacity))
                                .into_any_element(),
                        );
                    }
                },
            );
        }
        // Keep the destination while scrolling virtualizes the row, clipped to
        // the part of the panel that has unfolded.
        if in_tracks && let Some(line) = body.cursor_line() {
            let (column, row) = geometry.place(line);
            let top = line_top(row);
            // A quick j can start the flight before the panel reveals the first track.
            let height = if morphing && !panel.progress.done(frame.now) {
                geometry.pitch
            } else {
                (at.shown - top).min(geometry.pitch)
            };
            if height > 0.0 {
                let shape = cursor::Shape::ring(Bounds::default(), radius::ROW, 1.0, 0.72, 0.0);
                children.push(
                    cursor::marker(&self.cursor_mark, shape)
                        .left(px(column_left(column)))
                        .top(px(top))
                        .w(px(column_width + 16.0))
                        .h(px(height))
                        .into_any_element(),
                );
            }
        }
        let mut lifted = Vec::new();
        for column in 0..geometry.columns {
            let first = geometry.column(column).start;
            for line_index in geometry.lines_in(column, rows.clone()) {
                let row = line_index - first;
                let Some(mut opacity) = opacity_at(row) else { continue };
                if moving {
                    opacity *= body.row_opacity(row, frame.now);
                    if opacity <= 0.0 {
                        continue;
                    }
                }
                let (line, hover) = match &body.lines[line_index] {
                    PanelLine::Disc(_) => (div().id(("disc", id_base + line_index)), 0.0),
                    PanelLine::Track(index) => hover_surface((track_id.clone(), *index), window, cx, |_, _, _| {}),
                };
                let lift = moving
                    && (body.cursor == row || self.visual_track_alpha(key, row, frame.now) > 0.5)
                    && body.row_offset(row, frame.now).abs() > 0.01;
                let line = line
                    .when(lift, |line| {
                        let tint = PanelColors::of(panel.tint.at(frame.now)).at(0.5);
                        let base = crate::tint::over(tint, palette.ground);
                        line.bg(mix(base, palette.text, 0.08))
                    })
                    .absolute()
                    .left(px(column_left(column)))
                    .top(px(line_top(row)))
                    .w(px(column_width + 16.0))
                    .h(px(geometry.pitch))
                    .opacity(opacity)
                    .px(px(9.0))
                    .flex()
                    .items_center()
                    .gap(px(9.0))
                    .rounded(px(radius::ROW))
                    .text_size(px(text::BODY.size))
                    .line_height(px(text::BODY.line));
                let line = match &body.lines[line_index] {
                    PanelLine::Disc(label) => line
                        .text_size(px(text::TINY.size))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(white(ink::DISC))
                        .child(label.clone())
                        .child(div().flex_1().h(px(1.0)).bg(white(0.16)))
                        .into_any_element(),
                    PanelLine::Track(track_index) => {
                        let track_index = *track_index;
                        let menu = GridMenuTarget::Track { album: key, track: track_index };
                        let cursor = in_tracks && body.cursor == track_index;
                        if body.details.playing == Some(track_index) {
                            self.bars.drew();
                        }
                        // While the cursor glides in, its stand-in is the outline.
                        let drawn = cursor && !morphing;
                        let marked = self.visual_track_alpha(key, track_index, frame.now);
                        let source = match &body.details.layout {
                            PanelLayout::Playlist(rows) => rows.get(track_index),
                            PanelLayout::Album => None,
                        };
                        let info = source.map(|source| {
                            let mut cover = div().flex_none().size(px(36.)).rounded(px(5.)).bg(white(0.08));
                            if let Some(art) = source.cover.and_then(|key| self.model.panel_cover(&key)) {
                                let opacity = art.opacity(frame.now);
                                settling |= opacity < 1.;
                                cover = cover.child(
                                    img(art.image.clone())
                                        .size_full()
                                        .rounded(px(5.))
                                        .object_fit(ObjectFit::Cover)
                                        .opacity(opacity),
                                );
                            } else {
                                cover = crate::fades::missing_art(cover, 36., place.tile.colors.primary);
                            }
                            (source, cover, column_width)
                        });
                        let mut line = track_line(
                            line,
                            body,
                            track_index,
                            (drawn, marked, hover),
                            self.bars_frame,
                            dim_shift,
                            palette,
                            info,
                            self.loading.indicator((key, Some(track_index)), frame.now, window, cx),
                            self.like_control(key, Some(track_index), window, cx).map(|heart| {
                                let liked = self.likes[&(key, Some(track_index))];
                                heart.opacity(
                                    focus_fade((track_id.clone(), track_index), liked || cursor, window, cx).max(hover),
                                )
                            }),
                        );
                        if self.playlist_editing && self.open_album() == Some(key) {
                            line = line.on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, event: &MouseDownEvent, _, _| {
                                    this.playlist_drag = PlaylistDrag::default();
                                    if this.visual_count().is_none()
                                        && !event.modifiers.shift
                                        && !toggle_modifier(event.modifiers)
                                    {
                                        this.playlist_drag.press = Some(PlaylistPress {
                                            key,
                                            from: track_index,
                                            start: event.position,
                                            dragging: false,
                                        });
                                    }
                                }),
                            );
                            if self.visual_count().is_none()
                                && let Some(bounds) = self.swipe.bounds().get()
                            {
                                let origin = bounds.origin
                                    + point(
                                        px(place.left + column_left(column) + 1.0),
                                        px(place.top + line_top(row) + 1.0),
                                    );
                                let size = gpui::size(px(column_width + 16.0), px(geometry.pitch));
                                line =
                                    self.playlist_drop_target(line, track_index, Bounds::new(origin, size), window, cx);
                            }
                        }
                        line.on_mouse_down(MouseButton::Right, right_click_menu(menu, cx))
                            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                                // A fast drag can deliver mouse-up before the first move.
                                if this.playlist_editing
                                    && let ClickEvent::Mouse(click) = event
                                    && (this.playlist_drag.suppress_click
                                        || this.playlist_drag.press.as_ref().is_some_and(|press| press.dragging)
                                        || PlaylistPress::moved(click.down.position, click.up.position))
                                {
                                    return;
                                }
                                let current = this.model.open_panel().and_then(Panel::album_body);
                                if current
                                    .is_some_and(|body| body.key == key && track_index < body.details.tracks.len())
                                {
                                    window.focus(&this.focus, cx);
                                    if this.visual_click(event, Scope::Tracks(key), track_index, cx) {
                                        return;
                                    }
                                    if this.playlist_editing {
                                        // Keep the clicked row under the pointer near a viewport edge.
                                        let scroll = this.model.scroll;
                                        this.put_track_cursor(track_index, cx);
                                        this.model.scroll = scroll;
                                        cx.emit(PlaylistEvent::Focus(track_index));
                                    } else {
                                        this.put_track_cursor(track_index, cx);
                                    }
                                    cx.emit(GridEvent::TrackActivated { album: key, track: track_index });
                                }
                            }))
                            .into_any_element()
                    }
                };
                if lift {
                    lifted.push(line);
                } else {
                    children.push(line);
                }
            }
        }

        if geometry.playlist {
            children.extend(lifted);
            // Use one continuous scroll surface. Only the rows pass behind the
            // pinned header, including during momentum and keyboard scrolling.
            let clip = geometry.list_top() + pin;
            let lines = children.split_off(row_start);
            children.push(
                div()
                    .absolute()
                    .left_0()
                    .top(px(clip))
                    .w_full()
                    .h(px((at.shown - clip).max(0.)))
                    .overflow_hidden()
                    .child(div().absolute().top(px(-clip)).left_0().w_full().h(px(geometry.height)).children(lines))
                    .into_any_element(),
            );
        }
        if body.notes_open {
            let column = (at.width - geometry.text_left() - panel::PAD).max(0.0);
            let width = NOTES_WIDTH.min(column).max(120.0);
            let badge = text_left + line_width + NOTES_BADGE_GAP;
            let left = place.left + (badge - 8.0).min(text_left + column - width).max(text_left);
            let row = at.screen_top + at.top + panel::PAD + panel::TITLE;
            *overlay = Some(TagNotes {
                key,
                notes: notes.clone(),
                left,
                above: row - 4.0,
                below: row + panel::META + 6.0 + room * panel::META,
                width,
                shown: Tween::fixed(0.0),
            });
        }
        settling || !body.meta_room.done(frame.now)
    }

    fn playlist_drop_target(
        &self,
        mut line: gpui::Stateful<Div>,
        index: usize,
        bounds: Bounds<Pixels>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let below = move |y| y >= bounds.origin.y + bounds.size.height * 0.5;
        let pointer = window.mouse_position();
        if let Some(press) = self.playlist_drag.press.as_ref().filter(|press| Some(press.key) == self.open_album())
            && bounds.contains(&pointer)
            && press.gap(index, below(pointer.y)).is_some()
        {
            let y = if below(pointer.y) { f32::from(bounds.size.height) } else { 0.0 };
            line = line.child(
                div()
                    .absolute()
                    .left_0()
                    .top(px(y - 2.0))
                    .w_full()
                    .h(px(2.0))
                    .bg(Theme::global(cx).target_palette().accent_soft),
            );
        }
        line.on_mouse_up(
            MouseButton::Left,
            cx.listener(move |this, event: &gpui::MouseUpEvent, window, cx| {
                let open = this.open_album();
                let Some(press) = &mut this.playlist_drag.press else { return };
                press.update(event.position);
                if Some(press.key) == open
                    && let Some(gap) = press.gap(index, below(event.position.y))
                {
                    window.focus(&this.focus, cx);
                    cx.emit(PlaylistEvent::Drag { from: press.from, gap });
                }
            }),
        )
    }

    /// The title of an album shown in a panel: its tile's, or its title in the row of
    /// the open group.
    fn album_title(&self, key: AlbumKey, place: PanelPlace<'_>) -> SharedString {
        if key == place.tile.key {
            return place.tile.title.clone();
        }
        place
            .panel
            .group()
            .and_then(|group| group.details.albums.iter().find(|album| album.key == key))
            .map(|album| album.title.clone())
            .unwrap_or_default()
    }

    /// The content of a group's panel: its name and line, the row of its albums, and
    /// the card of the album opened among them.
    #[allow(clippy::too_many_arguments)]
    fn group_content(
        &self,
        panel: &Panel,
        group: &GroupBody,
        width: f32,
        place: PanelPlace<'_>,
        reduce: bool,
        frame: &Frame,
        overlay: &mut Option<TagNotes>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Vec<AnyElement>, bool) {
        let palette = &frame.palette;
        let white = |alpha: f32| palette.white(alpha);
        let now = frame.now;
        let geometry = group.painted_geometry(width, now);
        let tile = place.tile;
        let age = now.since(panel.shown_at);
        let appear = |delay: f32| if reduce { 1.0 } else { ((age - delay) / LINE_FADE).clamp(0.0, 1.0) };
        let mut settling = !reduce && age < LINES_DELAY + LINE_FADE * 2.0;
        let mut children: Vec<AnyElement> = Vec::new();

        let menu = GridMenuTarget::Tile(panel.key);
        children.push(
            div()
                .absolute()
                .left(px(panel::PAD))
                .right(px(panel::PAD))
                .top(px(panel::PAD))
                .opacity(appear(0.0))
                .on_mouse_down(MouseButton::Right, right_click_menu(menu, cx))
                .child(
                    div()
                        .h(px(panel::TITLE))
                        .font_family(frame.display_font.clone())
                        .font_weight(FontWeight::BOLD)
                        .text_size(px(text::HEADING.size))
                        .line_height(px(text::HEADING.line))
                        .child(marquee::marquee(("group-name", panel.key.0), tile.title.clone())),
                )
                .child(
                    div()
                        .mt(px(3.0))
                        .h(px(panel::META - 3.0))
                        .text_size(px(12.5))
                        .line_height(px(panel::META - 3.0))
                        .text_color(white(ink::META))
                        .child(crate::fades::LiveLabel::new(("group-meta", panel.key.0), group.details.meta.clone())),
                )
                .into_any_element(),
        );

        // The albums in rows: only the rows on screen are built, however many albums
        // the group has.
        let in_strip = place.focus == Some(GridFocus::Strip);
        let strip_opacity = appear(LINES_DELAY);
        let side = geometry.cover;
        let rows = geometry.visible_rows(place.top, place.shown, self.model.viewport.1, 0);
        // While the filter marks some albums, the others step back.
        let marking = group.has_reasons;
        let album_opacity =
            |album: &GroupAlbum| strip_opacity * if marking && album.reasons.is_empty() { UNMARKED } else { 1.0 };
        let albums = (rows.start * geometry.cols).min(geometry.count)..(rows.end * geometry.cols).min(geometry.count);
        for index in albums {
            let album = &group.details.albums[index];
            let key = album.key;
            let menu = GridMenuTarget::AlbumStrip(key);
            let (cell, hover) = hover_surface(("group-album", place.slot * 100_000 + index), window, cx, |_, _, _| {});
            let left = geometry.cell_left(index);
            let top = geometry.row_top(geometry.row_of(index));
            let mut cover = div()
                .size(px(side))
                .relative()
                .rounded(px(radius::COVER))
                .bg(placeholder(album.colors.primary))
                .shadow(theme::drop_shadow(8.0, 22.0, -10.0, 0.6));
            if let Some(loaded) = self.model.panel_cover(&key) {
                let opacity = loaded.opacity(now);
                settling |= opacity < 1.0;
                cover = cover.child(
                    img(loaded.image.clone())
                        .size(px(side))
                        .rounded(px(radius::COVER))
                        .object_fit(ObjectFit::Cover)
                        .opacity(Motion::COVER.easing.apply(opacity)),
                );
            } else if album.missing_cover {
                cover = crate::fades::missing_art(cover, side, album.colors.primary);
            }
            // The hairline that keeps dark covers apart from the panel, as in the grid.
            let cover = cover.child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(px(radius::COVER))
                    .border_1()
                    .border_color(white(0.08 + hover * 0.26)),
            );
            let scope = Scope::Strip(panel.key);
            let selected = in_strip && group.selected == index;
            let title_color = self.model.title_color(key, palette.text, now);
            let reasons = (!album.reasons.is_empty()).then(|| {
                div()
                    .h(px(panel::INNER_REASONS))
                    .pt(px(4.0))
                    .flex()
                    .gap(px(4.0))
                    .overflow_hidden()
                    .children(album.reasons.iter().map(|reason| reason_chip(reason.clone(), palette)))
            });
            children.push(
                cell.absolute()
                    .left(px(left))
                    .top(px(top))
                    .w(px(side))
                    .h(px(geometry.cell))
                    .opacity(album_opacity(album))
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Right, right_click_menu(menu, cx))
                    .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        window.focus(&this.focus, cx);
                        if this.visual_click(event, scope, index, cx) {
                            return;
                        }
                        if event.click_count() >= 2 {
                            cx.emit(GridEvent::Play(key));
                        } else {
                            this.apply(cx, |model, clock| model.activate_strip(index, clock, clock.now()));
                        }
                    }))
                    .child(cover)
                    .children(self.visual.cover(scope, index, album.key, side, frame))
                    .child(
                        div()
                            .mt(px(8.0))
                            .w(px(side))
                            .h(px(text::BODY.line))
                            .text_size(px(text::BODY.size))
                            .line_height(px(text::BODY.line))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(title_color)
                            .child(marquee::marquee_when("group-title", album.title.clone(), selected)),
                    )
                    .child(
                        div()
                            .w(px(side))
                            .h(px(text::SMALL.line))
                            .text_size(px(text::SMALL.size))
                            .line_height(px(text::SMALL.line))
                            .text_color(mix(white(ink::META), palette.text, hover * 0.48))
                            .child(marquee::marquee_when("group-detail", album.detail.clone(), selected)),
                    )
                    .children(reasons)
                    .into_any_element(),
            );
        }

        // The opened album uses the same content and cover layout as its own panel.
        if let (Some((open_index, body)), Some(album_geometry)) =
            (group.open.as_ref().or(group.closing_card.as_ref()), geometry.album)
            && album_geometry.height > 0.0
        {
            let card_start = children.len();
            let card_width = GroupGeometry::card_width(width);
            // A small notch joins the card to its album even when the cursor moves away.
            let notch_x = geometry.cell_left(*open_index) + side / 2.0 - panel::PAD;
            let notch_color = palette.black(0.16);
            let notch = canvas(
                |_, _, _| (),
                move |bounds, _, window, _| {
                    let base = bounds.origin.y;
                    let center = bounds.origin.x + px(notch_x);
                    let mut path = PathBuilder::fill();
                    path.move_to(point(center, base - px(7.0)));
                    path.line_to(point(center + px(8.0), base + px(1.0)));
                    path.line_to(point(center - px(8.0), base + px(1.0)));
                    path.close();
                    if let Ok(path) = path.build() {
                        window.paint_path(path, notch_color);
                    }
                },
            )
            .absolute()
            .left_0()
            .top_0()
            .size_full();
            children.push(
                div()
                    .absolute()
                    .left(px(panel::PAD))
                    .top(px(geometry.album_top))
                    .w(px(card_width))
                    .h(px(album_geometry.height))
                    .rounded(px(radius::CARD - 4.0))
                    .bg(palette.black(0.16))
                    .border_1()
                    .border_color(white(0.1))
                    .child(notch)
                    .into_any_element(),
            );
            let at = AlbumFrame {
                left: panel::PAD,
                top: geometry.album_top,
                width: card_width,
                screen_top: place.top,
                shown: place.shown,
                viewport: self.model.viewport.1,
            };
            settling |=
                self.album_content(body, &album_geometry, at, place, reduce, frame, &mut children, overlay, window, cx);
            if !group.card_motion.done(now) {
                let card = children.split_off(card_start);
                children.push(
                    div()
                        .absolute()
                        .left_0()
                        .top_0()
                        .w_full()
                        .h(px(geometry.album_top + album_geometry.height))
                        .overflow_hidden()
                        .child(div().relative().w_full().h_full().children(card))
                        .into_any_element(),
                );
            }
        }

        // A click marks the open cover. Only a visible cover can start a morph.
        if let Some(model::TileRing { album: index, opacity, .. }) = place.group_album {
            let outset = RING_GAP + RING_WIDTH;
            let left = geometry.cell_left(index) - outset;
            let top = geometry.row_top(geometry.row_of(index)) - outset;
            let size = side + 2. * outset;
            if top < place.shown && place.top + top + size > 0. && place.top + top < self.model.viewport.1 {
                let shape = cover_ring(Bounds::default(), radius::COVER + outset, palette.text, opacity);
                let mark = (self.cursor_target == Some(cursor::Target::Strip)).then(|| self.cursor_mark.clone());
                children.push(
                    canvas(
                        move |bounds, _, _| {
                            let shape = shape.at(bounds);
                            if let Some(mark) = &mark {
                                mark.set(Some(shape));
                            }
                            shape
                        },
                        |_, shape, window, _| shape.paint(window),
                    )
                    .absolute()
                    .left(px(left))
                    .top(px(top))
                    .size(px(size))
                    .into_any_element(),
                );
            }
        } else if in_strip && let Some(album) = group.details.albums.get(group.selected) {
            // Keyboard movement can start while the selected row is still off screen.
            let (left, mut top) = group.cursor_cover_origin(&geometry, now);
            if top != geometry.row_top(geometry.row_of(group.selected)) {
                let scale = window.scale_factor();
                top = snap_row(top + place.scroll_fraction, scale);
            }
            let outset = RING_GAP + RING_WIDTH;
            let ring_radius = radius::COVER + outset;
            let alpha = 0.95 * album_opacity(album);
            // While the cursor changes kinds, the stand-in paints this shape.
            let shown = if self.morph.is_some() { 0.0 } else { self.model.inner_shown(now) };
            let shape = cursor::Shape::ring(Bounds::default(), ring_radius, RING_WIDTH, alpha, 0.0);
            children.push(
                div()
                    .absolute()
                    .left(px(left - outset))
                    .top(px(top - outset))
                    .size(px(side + 2.0 * outset))
                    .rounded(px(ring_radius))
                    .border(px(RING_WIDTH))
                    .border_color(white(alpha * shown))
                    .child(cursor::marker(&self.cursor_mark, shape))
                    .into_any_element(),
            );
        }
        (children, settling)
    }
}

/// Where an album's content sits in its panel: its left and top edges within the
/// panel and its width, and for the panel as a whole its top on screen, how much of
/// it is unfolded and the height of the viewport.
#[derive(Clone, Copy)]
struct AlbumFrame {
    left: f32,
    top: f32,
    width: f32,
    screen_top: f32,
    shown: f32,
    viewport: f32,
}

/// The type size of the line under an album's title, the space on either side of the
/// dots between its parts, and the padding of its `+N` chip.
const META_SIZE: f32 = 12.5;
const META_SEPARATOR: f32 = 5.0;
const CHIP_PAD: f32 = 7.0;

/// How wide `text` is in `family` at `size`.
fn text_width_of(window: &Window, text: &str, family: &SharedString, size: f32) -> f32 {
    let run = gpui::TextRun {
        len: text.len(),
        font: gpui::font(family.clone()),
        color: gpui::Hsla::default(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    f32::from(window.text_system().shape_line(SharedString::from(text.to_string()), px(size), &[run], None).width)
}

/// A small chip that says why the live filter matched an album: `artist`,
/// `year 2020`, `lyrics`.
fn reason_chip(text: SharedString, palette: &Palette) -> Div {
    div()
        .flex_none()
        .h(px(18.0))
        .px(px(7.0))
        .flex()
        .items_center()
        .rounded_full()
        .bg(palette.white(0.16))
        .text_size(px(text::TINY.size))
        .line_height(px(text::TINY.line))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(palette.white(0.92))
        .child(text)
}

const PLAYING_FILL: f32 = 0.17;

/// A line of the track list showing a track: number or playing mark, title with the
/// filter's mark, duration.
#[allow(clippy::too_many_arguments)]
fn track_line(
    line: gpui::Stateful<Div>,
    body: &AlbumBody,
    track_index: usize,
    (cursor, marked, hover): (bool, f32, f32),
    bars: [f32; playing_bars::BARS],
    dim_shift: f32,
    palette: &Palette,
    info: Option<(&TrackSource, Div, f32)>,
    loading: Option<crate::loading::Indicator>,
    heart: Option<gpui::Stateful<Div>>,
) -> gpui::Stateful<Div> {
    let white = |alpha: f32| palette.white(alpha);
    let track = &body.details.tracks[track_index];
    let playing = body.details.playing == Some(track_index);
    let number = div()
        .w(px(16.0))
        .flex_none()
        .flex()
        .justify_end()
        .text_size(px(text::SMALL.size))
        .font_features(tabular())
        .text_color(white(ink::NUMBER));
    let number = if playing {
        number.child(playing_bars::marker(bars, 12.0, white(1.0)))
    } else {
        number.relative().top(px(dim_shift)).child(track.number.clone())
    };
    let mut title = div().flex_1().min_w_0().h(px(text::BODY.line)).child(marquee::marquee_when(
        "panel-track-title",
        track.title.clone(),
        cursor,
    ));
    if playing || track.mark != TrackMark::None {
        title = title.font_weight(FontWeight::SEMIBOLD);
    }
    if track.explicit {
        title = crate::controls::rated_marquee(title, track.title.clone(), white(ink::META)).flex_1();
    }
    // What the filter matched: a dot for the title, a quotation mark for the lyrics.
    let mark = match track.mark {
        TrackMark::None => None,
        TrackMark::Match => {
            Some(div().flex_none().size(px(6.0)).rounded_full().bg(palette.accent_soft).into_any_element())
        }
        TrackMark::Lyrics => Some(
            div()
                .flex_none()
                .text_size(px(15.0))
                .line_height(px(12.0))
                .font_weight(FontWeight::BOLD)
                .text_color(palette.accent_soft)
                .child("“")
                .into_any_element(),
        ),
    };
    let album_column = info.as_ref().is_some_and(|(_, _, width)| *width >= 560.);
    let content = if let Some((source, cover, width)) = info {
        let secondary = |label: SharedString| {
            div()
                .min_w_0()
                .truncate()
                .text_size(px(text::SMALL.size))
                .line_height(px(text::SMALL.line))
                .text_color(white(ink::META))
                .child(label)
        };
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_center()
            .gap(px(10.))
            .child(cover)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(title.flex_none().w_full().font_weight(FontWeight::SEMIBOLD))
                    .when(!source.artist.is_empty(), |d| d.child(secondary(source.artist.clone()))),
            )
            .when(album_column, |d| d.child(secondary(source.album.clone()).w(px(width * 0.3))))
    } else {
        title
    };
    line.cursor_pointer()
        // Every line has the border, so that the cursor moves nothing.
        .border_1()
        .border_color(white(if cursor { 0.72 } else { 0.0 }))
        // The transparent one-pixel border keeps adjacent fills apart without
        // changing hit targets or moving the keyboard outline.
        .when(playing || marked > 0.0 || track.mark != TrackMark::None || hover > 0.0, |line| {
            let base = if playing {
                PLAYING_FILL
            } else if track.mark != TrackMark::None {
                0.07
            } else {
                0.0
            };
            let target = if playing { 0.30 } else { 0.18 };
            let rest = base + (target - base) * marked;
            // Composite hover and selection over the separate playback fill.
            let below =
                if playing && !matches!(body.details.layout, PanelLayout::Playlist(_)) { PLAYING_FILL } else { 0.0 };
            let alpha = (rest + 0.08 * hover - below) / (1.0 - below);
            line.when(alpha > 0.0, |line| {
                line.child(div().absolute().inset_0().rounded(px(radius::ROW - 1.0)).bg(white(alpha)))
            })
        })
        .child(number)
        .children(mark)
        .child(content)
        .children(heart)
        .child(
            div()
                .flex_none()
                // Keep the album column aligned across m:ss, mm:ss and h:mm:ss.
                .when(album_column, |d| d.w(px(64.)).text_right())
                .text_size(px(text::SMALL.size))
                .relative()
                .top(px(dim_shift))
                .font_features(tabular())
                .text_color(white(ink::DURATION))
                .child(div().opacity(loading.map_or(1., |i| 1. - i.alpha)).child(track.duration.clone()))
                .children(loading.map(|i| i.ring(14., white(1.)).absolute().right_0().top_0())),
        )
}

impl Render for AlbumGrid {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let entity: Entity<Self> = cx.entity();
        // The grid clips only at its top and bottom: the glow of the selection and the
        // shadows of covers and panels at its sides fade out over the ground beside it
        // instead of ending at an edge.
        div()
            .id("album-grid")
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus)
            .size_full()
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
            .when(self.page_viewport.is_none(), |grid| grid.on_scroll(cx.listener(Self::on_scroll)))
            .child(if let Some(viewport) = self.page_viewport {
                crate::sized::sized(move |mut bounds, window, cx| {
                    let height = bounds.size.height.min(viewport.size.height);
                    let offset = (viewport.top() - bounds.top()).clamp(px(0.), bounds.size.height - height);
                    bounds.origin.y += offset;
                    bounds.size.height = height;
                    let content = entity.update(cx, |this, cx| {
                        this.model.page_offset = Some(f32::from(offset));
                        this.build(bounds, window, cx)
                    });
                    div().relative().top(offset).size_full().child(content).into_any_element()
                })
            } else {
                sized_rows(move |bounds, window, cx| entity.update(cx, |this, cx| this.build(bounds, window, cx)))
            })
    }
}

/// Colours for an album whose cover is unknown: a neutral grey, no hue made up,
/// a little lighter or darker by its position so that neighbours differ.
pub fn fallback_colors(index: usize) -> CoverColors {
    CoverColors::single(Rgb::from_hsl(0.0, 0.0, 0.24 + 0.03 * (index % 3) as f32))
}

#[cfg(test)]
mod tests {
    use super::{
        AlbumKey, Clock, LINES_DELAY, PlaylistDrag, PlaylistPress, RING_GAP, RING_WIDTH, TagNotes, Time, Tween,
        panel_opacity, playlist_drag_offset, ring_pulse_size, snap_row,
    };

    #[test]
    fn a_glow_leaves_with_the_cover_even_when_its_caption_is_visible() {
        assert!(super::ring_in_view(-159., 160., 680.));
        assert!(!super::ring_in_view(-160., 160., 680.));
        assert!(!super::ring_in_view(-161., 160., 680.));
        assert!(super::ring_in_view(679., 160., 680.));
        assert!(!super::ring_in_view(680., 160., 680.));
    }

    #[test]
    fn ring_reversal_does_not_cross_a_half_pixel_at_the_end_of_a_scroll() {
        let inset = RING_GAP + RING_WIDTH;
        for scale in [1., 1.25, 1.5, 1.75, 2.] {
            let anchor = super::RingAnchor {
                place: super::Place { left: 28., top: 11. / scale, side: 144. },
                scroll_target: Some((10.5 / scale, 0.)),
            };
            for dy in [-0.13 / scale, 0., 0.13 / scale] {
                let (_, top) = anchor.position(gpui::Point::default(), scale, 0., dy);
                assert!(((top + inset) * scale - 11.).abs() < 1e-4);
            }
        }
    }

    #[test]
    fn the_glow_stays_below_the_letter_index_until_the_ring_clears_it() {
        let place = super::Place { left: 32., top: 20., side: 144. };
        let mut x = super::Spring::rest(0.);
        x.displace(Time(0.), 160., super::Spring::RING);
        assert!(!super::clear_of_index(364., place, x, Time(0.), false));
        assert!(super::clear_of_index(364., place, x, Time(0.35), true));
        assert!(super::clear_of_index(266., place, x, Time(0.35), false));
        assert!(!super::clear_of_index(266., place, x, Time(0.35), true));
    }

    #[test]
    fn snapping_a_panel_above_the_viewport_keeps_the_same_row_spacing() {
        // Each starting edge is exactly half way between two physical pixels.
        for (scale, y) in [(1., 12.5), (1.25, 10.), (1.5, 9.), (2., 6.25)] {
            let pitch = 28.;
            let before = snap_row(y, scale);
            let after = snap_row(y - pitch, scale);
            assert!((before - after - pitch).abs() < 0.001, "scale {scale}: {before} to {after}");
        }
    }

    #[test]
    fn tag_notes_keep_the_last_card_through_dismissal_and_reverse_without_a_jump() {
        let card = || TagNotes {
            key: AlbumKey(0),
            notes: vec!["Missing track number".into()],
            left: 18.0,
            above: 120.0,
            below: 150.0,
            width: 260.0,
            shown: Tween::fixed(0.0),
        };
        for reduce in [false, true] {
            let mut clock = Clock::new();
            clock.set_reduce_motion(reduce);
            let shown = TagNotes::follow(None, Some(card()), &clock, Time(0.0));
            let fading = TagNotes::follow(shown, None, &clock, Time(1.0)).unwrap();
            assert_eq!(fading.shown.value(Time(1.0)), 1.0);
            assert!(fading.obscures(Some(AlbumKey(0)), Time(1.0)));
            assert!(!fading.obscures(Some(AlbumKey(1)), Time(1.0)));
            for step in 0..18 {
                let (background, text) = fading.opacity(Time(1.0 + f64::from(step) / 100.0));
                assert!(text == 0.0 || background == 1.0);
            }
            let now = Time(1.075);
            let fading = TagNotes::follow(Some(fading), None, &clock, now).unwrap();
            assert!(!fading.obscures(Some(AlbumKey(0)), now));
            assert_eq!(fading.notes, card().notes);
            assert_eq!(fading.below, card().below);
            let opacity = fading.shown.value(now);
            assert!(opacity > 0.0 && opacity < 1.0);
            let reversed = TagNotes::follow(Some(fading), Some(card()), &clock, now).unwrap();
            assert_eq!(reversed.shown.value(now), opacity);
            assert_eq!(reversed.shown.target(), 1.0);
            let fading = TagNotes::follow(Some(reversed), None, &clock, Time(1.09));
            assert!(TagNotes::follow(fading, None, &clock, Time(2.0)).is_none());
        }
    }

    #[test]
    fn landing_on_the_first_result_keeps_the_ring_inside_the_grid() {
        for clearance in [0.0, 1.0, 2.5, 6.0, 20.0] {
            for step in 0..=20 {
                let pulse = step as f32 / 20.0;
                let (grow, stroke) = ring_pulse_size(200.0, clearance, pulse);
                assert!(grow <= clearance);
                assert!(stroke < RING_WIDTH + RING_GAP);
                assert_eq!(grow > 0.0 || stroke > RING_WIDTH, step > 0);
            }
        }
        assert_eq!(ring_pulse_size(200.0, 20.0, 1.0), (6.0, RING_WIDTH));
    }

    #[test]
    fn panel_controls_enter_the_hit_tree_on_the_first_visible_frame() {
        for delay in [0.0, LINES_DELAY] {
            assert_eq!(panel_opacity(0.0, delay, false), None);
            assert_eq!(panel_opacity(delay, delay, false), None);
            assert!(panel_opacity(delay + 0.001, delay, false).is_some_and(|alpha| alpha > 0.0));
            assert_eq!(panel_opacity(0.0, delay, true), Some(1.0));
        }
    }

    #[test]
    fn cancelled_playlist_press_cannot_drop_or_activate_a_replacement_row() {
        let mut drag = PlaylistDrag {
            press: Some(PlaylistPress { key: AlbumKey(1), from: 1, start: Default::default(), dragging: false }),
            ..Default::default()
        };
        assert!(drag.finish(true));
        assert!(drag.press.is_none());
        assert!(!drag.finish(false));
        assert!(drag.suppress_click);
    }

    #[test]
    fn playlist_release_suppresses_click_only_after_dragging() {
        for dragging in [false, true] {
            let mut drag = PlaylistDrag {
                press: Some(PlaylistPress { key: AlbumKey(1), from: 1, start: Default::default(), dragging }),
                ..Default::default()
            };
            assert!(drag.finish(false));
            assert_eq!(drag.suppress_click, dragging);
        }
    }

    #[test]
    fn playlist_drag_scroll_starts_at_the_current_grid_offset() {
        assert_eq!(playlist_drag_offset(500., 300., 0.), 500.);
        assert_eq!(playlist_drag_offset(500., 300., -4.), 496.);
        assert_eq!(playlist_drag_offset(299., 300., 4.), 300.);
        assert_eq!(playlist_drag_offset(1., 300., -4.), 0.);
    }

    #[test]
    fn shadow_strips_meet_after_outward_rounding() {
        for scale in [1.0_f32, 1.1, 1.25, 1.5, 1.75, 2.] {
            for top in [0., 80., 81.25, 99.5, 112.75] {
                let mut start = top;
                let mut first_pixel = (top * scale).floor();
                for i in 1..=super::SHADOW_FADE {
                    let (end, next) = super::strip_boundary(gpui::px(top + i as f32), scale);
                    let height = f32::from(end) - start;
                    assert!(height > 0.);
                    assert_eq!((start * scale).floor(), first_pixel);
                    first_pixel = ((start + height) * scale).ceil();
                    start = f32::from(next);
                }
                // The banner glow continues at full opacity after the last strip.
                assert_eq!((start * scale).floor(), first_pixel);
            }
        }
    }

    #[test]
    fn portrait_heart_keeps_the_square_cover_margin_at_every_size() {
        for side in [64., 112., 181.5, 320.] {
            let button = crate::controls::LIKE_SIZE / 2.;
            let offset = side / 2. - super::like_inset(side, true) - button;
            let margin = side / 2. - offset.hypot(offset) - button;
            assert!((margin - super::like_inset(side, false)).abs() < 0.001);
        }
    }

    #[test]
    fn playlist_drag_stays_a_drag_when_the_pointer_returns_to_the_row() {
        let mut press = PlaylistPress { key: AlbumKey(1), from: 2, start: Default::default(), dragging: false };
        press.update(gpui::point(gpui::px(2.), gpui::px(3.)));
        assert!(!press.dragging);
        press.update(gpui::point(gpui::px(3.), gpui::px(4.)));
        assert!(press.dragging);
        press.update(press.start);
        assert!(press.dragging);
        assert_eq!(press.gap(2, false), None);
    }

    #[test]
    fn playlist_drop_counts_gaps_before_removal_and_skips_no_ops() {
        let mut press = PlaylistPress { key: AlbumKey(1), from: 2, start: Default::default(), dragging: false };
        assert_eq!(press.gap(0, false), None);
        press.dragging = true;
        assert_eq!(press.gap(0, false), Some(0));
        assert_eq!(press.gap(1, true), None);
        assert_eq!(press.gap(3, false), None);
        assert_eq!(press.gap(3, true), Some(4));
    }
}
