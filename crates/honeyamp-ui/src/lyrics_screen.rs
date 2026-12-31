//! Full-screen lyrics: the cover with the track on the left, the song as a column of
//! large lines in the middle, what plays next on the right where there is room, a
//! visual behind it all, and a slim transport row with the waveform and volume below.
//!
//! In a window narrower than [`STACK_BELOW`] the cover and the track stand in a header
//! above the lyrics instead, the cover as large as the window allows. There the
//! artists, the album and its year are links, the buttons of the config's `[[links]]`
//! stand under them, and a keyboard cursor walks both
//! ([`LyricsScreen::enter_links`]).
//!
//! A track without lyrics (or nothing playing) has the cover large in the middle
//! instead, with the track, its links and buttons under it. A short window keeps
//! them beside the cover to leave the controls clear.
//!
//! When the layout changes (the window is resized across that width, or the next track
//! has lyrics where the last had none), the cover glides from its old place to the new
//! one while the texts and the lyrics of the old layout fade out and those of the new
//! one fade in, never both at once.
//!
//! The view is laid over the whole window ([`crate::shell::Shell::set_overlay`]). It is
//! told the track, the position and the waveform like the player bar, shows the
//! [`LyricsView`]s the owner feeds (one for each layout), and reports what the user
//! asks for as [`PlayerBarEvent`]s, and links followed as [`TrackLink`]s. A new
//! track does not end it: a new cover fades in over the old one, the texts that differ
//! fade out and then in, and a track without lyrics says so quietly.

mod volume;

use std::{cell::Cell, rc::Rc, sync::Arc};

use gpui::{
    AnyElement, App, Bounds, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, Pixels, RenderImage,
    SharedString, StyleRefinement, Window, div, prelude::*, px,
};
use honeyamp_i18n::tr;

use crate::{
    album_grid::MetaPart,
    controls::Kbd,
    fades::{self, ChangingLabel, CoverPicture, Layers, Reveal, SWAP_HALF, Swap, cover_layer},
    format,
    images::ImageStore,
    lyrics::{LyricsStyle, LyricsView},
    lyrics_visual::{LyricsVisual, LyricsVisualView},
    marquee::marquee,
    motion::{Clock, Easing, Motion, SwipeFeedback, Time, Tween},
    now_playing::{
        LinkFocus, LinkHandler, LinkRows, TrackLink, WebLink, focused_link_row, focused_web_link_row, rows_of,
    },
    player_bar::{
        Compact, LikePlaying, PlayerBarEvent, RowLayout, TransportAvailability, elapsed_width, playing_like_button,
        same_text, seek_position,
    },
    shell::{self, drag_area},
    theme::{self, Frame, Theme, size, tabular, text},
    tint::{CoverColors, Palette, Rgb},
    waveform::{SeekMode, Waveform, WaveformEvent},
};

/// Side of the cover beside the lyrics.
pub const COVER: f32 = 380.0;
/// Height of the column under the cover: the title, the artist and the album line
/// with the space between them.
const WIDE_TITLE_GAP: f32 = 30.0;
const UNDER_COVER: f32 = WIDE_TITLE_GAP + 40.0 + 8.0 + 22.0 + 2.0 + 22.0;
/// The narrowest window that shows the cover column beside the lyrics: a narrower one
/// stacks the cover and the track above them.
pub const STACK_BELOW: f32 = 980.0;
/// Height of the transport row at the bottom.
pub const ROW_HEIGHT: f32 = 84.0;
/// Leave the very sides free for panel swipes.
const SWIPE_EDGE_INSET: f32 = 20.0;
const BACK_HEIGHT: f32 = 28.0;
/// Where the header of a narrow window starts: below the window's buttons and the
/// notes at the top right.
const HEADER_TOP: f32 = 56.0;
/// Space between the cover of the header and its text.
const HEADER_GAP: f32 = 22.0;
/// Space between the header and the lyrics.
const HEADER_BELOW: f32 = 6.0;
/// The smallest and the largest cover of the header.
const HEADER_COVER: (f32, f32) = (72.0, 200.0);
/// The colour of the cover's place while nothing plays.
const NOTHING_PLAYING: Rgb = Rgb::hex(0x2a2a33);
/// How long the cover takes to glide to its place in another layout. The texts of the
/// old layout fade out at its start, those of the new one fade in at its end.
const GLIDE: Motion = Motion { seconds: 0.46, easing: Easing::InOutCubic, moves: true };
/// The largest cover in the middle of a screen without lyrics.
const CENTERED_COVER: f32 = 440.0;
/// Room under that cover for the track: the space above the title, the title, the
/// artists, the album line, a row of buttons and the note.
const CENTERED_TEXT: f32 = 26.0 + 38.0 + 6.0 + 22.0 + 22.0 + 32.0 + 28.0;
const SHORT_GAP: f32 = 18.0;
const BUTTON_HEIGHT: f32 = 22.0;
const BUTTON_STEP: f32 = BUTTON_HEIGHT + 6.0;

fn centered_text(links: bool) -> f32 {
    if links { CENTERED_TEXT } else { CENTERED_TEXT - 32.0 }
}
const BARS_GAP: f32 = 16.0;
const MIN_BARS: f32 = 16.0;

/// Keep the centred spectrum below the lyrics status and above the controls.
fn centered_bars(height: f32, cover_bottom: f32, links: bool) -> Option<f32> {
    let spare = height - ROW_HEIGHT - cover_bottom - centered_text(links) - BARS_GAP;
    (spare >= MIN_BARS).then(|| spare.min((height * 0.065).min(64.0)))
}
/// The window width from which a screen without lyrics shows what plays next.
const CENTERED_UP_NEXT: f32 = 1200.0;

/// Whether the screen of a window `width` wide stacks the cover and the track above
/// the lyrics.
pub fn is_stacked(width: f32) -> bool {
    width < STACK_BELOW
}

/// How the screen is laid out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shape {
    /// The cover and the track in a column beside the lyrics.
    Wide,
    /// The cover and the track in a header above the lyrics.
    Stacked,
    /// No lyrics: the cover in the middle, the track under it.
    Centered,
    /// No lyrics and too little height for the title below the cover.
    Short,
}

impl Shape {
    fn of(width: f32, height: f32, lyrics: bool, links: bool) -> Self {
        let minimum = HEADER_TOP + HEADER_COVER.0 + centered_text(links) + ROW_HEIGHT;
        match (lyrics, is_stacked(width)) {
            (false, _) if height < minimum => Shape::Short,
            (false, _) => Shape::Centered,
            (true, true) => Shape::Stacked,
            (true, false) => Shape::Wide,
        }
    }

    /// Whether the artists and the album are links here, with the buttons under them.
    fn has_links(self) -> bool {
        self != Shape::Wide
    }
}

/// Whether a screen without lyrics, `width` wide, shows what plays next.
fn centered_up_next(width: f32) -> bool {
    width >= CENTERED_UP_NEXT
}

/// Space beside or below the cover. The link buttons scroll by complete rows
/// when there would be no room for a line of lyrics or the transport.
struct TrackSpace {
    shape: Shape,
    title_size: f32,
    title_line: f32,
    gap: f32,
    link_gap: f32,
    links: f32,
    bars: f32,
}

impl TrackSpace {
    fn new(shape: Shape, height: f32, cover: Bounds<Pixels>, links: bool, spectrum: bool) -> Self {
        let body = height - ROW_HEIGHT - HEADER_TOP;
        let bottom = f32::from(cover.bottom());
        let side = f32::from(cover.size.width);
        let (size, line, gap, link_gap) = match shape {
            Shape::Centered => (30., 38., 6., 10.),
            Shape::Short => (22., 28., 4., 8.),
            Shape::Stacked if links && body < 170. => (19., 24., 0., 2.),
            _ => (26., 34., 6., 10.),
        };
        let space = match shape {
            Shape::Centered => height - ROW_HEIGHT - bottom - 26. - 28.,
            Shape::Short => body - 28.,
            _ => body - HEADER_BELOW - LyricsStyle::stacked().current.line,
        };
        let free = space - line - gap - 44. - if links { link_gap + BUTTON_HEIGHT } else { 0. };
        let (bars, reserved) = if spectrum && shape == Shape::Centered {
            let bars = centered_bars(height, bottom, links).unwrap_or_default();
            (bars, BARS_GAP + bars)
        } else if spectrum && shape == Shape::Stacked && free >= 12. + MIN_BARS {
            let bars = (side * 0.27).clamp(22., 56.).min(free - 12.);
            (bars, 12. + bars)
        } else {
            (0., 0.)
        };
        let extra = ((free - reserved).max(0.) / BUTTON_STEP).floor();
        let links = BUTTON_HEIGHT + extra * BUTTON_STEP;
        Self { shape, title_size: size, title_line: line, gap, link_gap, links, bars }
    }
}

/// The corner radius of a cover `side` wide.
pub fn cover_corner(side: f32) -> f32 {
    (side / 21.0).clamp(10.0, 18.0)
}

// Linear filtering can reach beyond a small atlas tile. Stay half a
// scaled texel inside the image, plus two pixels for snapped bounds.
fn artwork_inset(side: f32, image: &RenderImage) -> Option<Pixels> {
    let source = image.size(0);
    let short = source.width.min(source.height).0;
    (short > 1).then(|| px((0.5 * side / short as f32).ceil() + 2.0))
}

/// Space from the window's left edge to the cover and the transport row.
fn edge_pad(width: f32) -> f32 {
    if width >= 1200.0 { 96.0 } else { 40.0 }
}

/// At high UI scales give the waveform room before squeezing the time labels.
fn transport_spacing(width: f32) -> (f32, f32, f32) {
    let room = ((width - 320.0) / 180.0).clamp(0.0, 1.0);
    let right = 8.0 + 32.0 * room;
    let left = if width >= 500.0 { edge_pad(width) } else { right };
    (left, right, 4.0 + 12.0 * room)
}

/// Keep the track above the transport row even in a short, wide window.
fn wide_cover(height: f32) -> f32 {
    (height - ROW_HEIGHT - UNDER_COVER - 2.0 * 20.0).clamp(56.0, COVER)
}

fn wide_title_gap(height: f32) -> f32 {
    let spare = height - ROW_HEIGHT - wide_cover(height) - UNDER_COVER - 2.0 * 20.0;
    (spare + WIDE_TITLE_GAP).clamp(12.0, WIDE_TITLE_GAP)
}

/// Place the spectrum in the spare space below the album line.
fn spectrum_place(shape: Shape, cover: Bounds<Pixels>, bottom: Pixels) -> Option<Bounds<Pixels>> {
    let top = cover.bottom() + px(UNDER_COVER + 26.0);
    let room = bottom - top - px(12.0);
    (shape == Shape::Wide && room >= px(16.0))
        .then(|| Bounds::new(gpui::point(cover.left(), top), gpui::size(cover.size.width, room.min(px(80.0)))))
}

/// Where the cover stands as the column on the right opens or closes.
fn cover_place(shape: Shape, width: f32, height: f32, up_next_width: f32) -> Bounds<Pixels> {
    let pad = edge_pad(width);
    let square = |x: f32, y: f32, side: f32| Bounds::new(gpui::point(px(x), px(y)), gpui::size(px(side), px(side)));
    match shape {
        Shape::Stacked => square(pad, HEADER_TOP, header_cover(width, height)),
        Shape::Short => {
            let room = width - up_next_width;
            let tall = height - HEADER_TOP - ROW_HEIGHT;
            let side = (tall * 0.78).min(room * 0.26).min(tall - 42.).clamp(HEADER_COVER.0, 170.0);
            let inset = transport_spacing(room).0;
            let left = ((room - side - SHORT_GAP - 380.0) / 2.0).max(inset);
            square(left, HEADER_TOP + (tall - side) / 2.0, side)
        }
        // The column is centred in the height above the transport row.
        Shape::Wide => {
            let side = wide_cover(height);
            let text = UNDER_COVER - WIDE_TITLE_GAP + wide_title_gap(height);
            square(pad, (height - ROW_HEIGHT - side - text) / 2.0, side)
        }
        Shape::Centered => {
            let room = width - up_next_width;
            let side = centered_cover(room, height);
            // The cover and the track under it, centred in the height above the
            // transport row, below the notes at the top.
            let free = height - ROW_HEIGHT - HEADER_TOP - (side + CENTERED_TEXT);
            let above = (free / 2.0).min(free - BARS_GAP - MIN_BARS).max(0.0);
            square((room - side) / 2.0, HEADER_TOP + above, side)
        }
    }
}

/// The side of the cover in the middle of a screen without lyrics, `room` wide (what
/// plays next aside) and `height` tall: as large as leaves room for the track under it.
fn centered_cover(room: f32, height: f32) -> f32 {
    let tall = height - ROW_HEIGHT - HEADER_TOP - CENTERED_TEXT - BARS_GAP - MIN_BARS;
    let wide = room - 2.0 * edge_pad(room);
    tall.min(wide).min(CENTERED_COVER).max(HEADER_COVER.0)
}

/// The side of the cover of the header: a share of the width, less in a short window.
fn header_cover(width: f32, height: f32) -> f32 {
    (width * 0.3).min(height * 0.26).clamp(HEADER_COVER.0, HEADER_COVER.1)
}

/// The place `t` of the way from `from` to `to`.
fn between(from: Bounds<Pixels>, to: Bounds<Pixels>, t: f32) -> Bounds<Pixels> {
    let mix = |a: Pixels, b: Pixels| px(f32::from(a) + (f32::from(b) - f32::from(a)) * t);
    Bounds::new(
        gpui::point(mix(from.origin.x, to.origin.x), mix(from.origin.y, to.origin.y)),
        gpui::size(mix(from.size.width, to.size.width), mix(from.size.height, to.size.height)),
    )
}

/// Width of the column of what plays next.
const UP_NEXT_WIDTH: f32 = 290.0;
/// How many of the next tracks it lists at most.
const UP_NEXT_ROWS: usize = 8;
const NEXT_GAP: f32 = 4.0;
const NEXT_HEADING: f32 = text::TINY.line + 10.0;
const NEXT_ROW: f32 = 12.0 + 19.0 + text::SMALL.line;

struct NextSpace {
    top: f32,
    bottom: f32,
}

impl NextSpace {
    fn new(height: f32, back_bottom: f32, rows: f32) -> Self {
        let bottom = height - ROW_HEIGHT;
        let list = NEXT_HEADING + rows * (NEXT_GAP + NEXT_ROW);
        Self { top: ((bottom - list) / 2.0).max(back_bottom + 12.0), bottom }
    }

    /// Keep the heading still as the window shrinks. Bring in another
    /// song only once its title and detail both fit above the waveform.
    fn fits(&self, index: usize, margin: f32) -> bool {
        let end = self.top + NEXT_HEADING + (index + 1) as f32 * (NEXT_GAP + NEXT_ROW);
        end + margin <= self.bottom
    }
}

/// The track shown on the screen.
#[derive(Clone)]
pub struct ScreenTrack {
    /// Whether the bar can seek and when to show the new position.
    pub seek_mode: SeekMode,
    /// The track title.
    pub title: SharedString,
    /// The artist.
    pub artist: SharedString,
    /// The line under the artist, such as `Album · 1990`.
    pub album: SharedString,
    /// The artists as text and links, for the header of a narrow window; empty shows
    /// [`ScreenTrack::artist`] as text.
    pub artists: Vec<MetaPart>,
    /// The album and its year as text and links; empty shows [`ScreenTrack::album`].
    pub album_parts: Vec<MetaPart>,
    /// The format, such as `Opus 48 kHz 156 kbps`; empty hides it.
    pub format: SharedString,
    /// The cover's colours, shown until the cover arrives.
    pub colors: CoverColors,
    /// The cover.
    pub cover: Option<Arc<RenderImage>>,
    /// The duration in seconds; zero when unknown.
    pub duration: f32,
}

/// A track that plays after the current one.
#[derive(Clone, Debug, PartialEq)]
pub struct UpNextTrack {
    /// The title.
    pub title: SharedString,
    /// The artist, or the album.
    pub detail: SharedString,
    /// The duration as shown.
    pub duration: SharedString,
}

/// Keep the same rows on screen when the next track starts. A position
/// just outside the list belongs to a row still leaving it.
struct NextRow {
    index: i32,
    track: Swap<Option<UpNextTrack>>,
}

struct UpNext {
    tracks: Vec<UpNextTrack>,
    rows: Vec<NextRow>,
    offset: Tween,
    count: Tween,
}

impl UpNext {
    fn new() -> Self {
        Self { tracks: Vec::new(), rows: Vec::new(), offset: Tween::fixed(0.0), count: Tween::fixed(0.0) }
    }

    /// Find the longest run that stays in the column after a skip in either
    /// direction. Only a full column can have more songs beyond its last row.
    fn step(old: &[UpNextTrack], new: &[UpNextTrack]) -> i32 {
        let follows = |a: &[UpNextTrack], b: &[UpNextTrack], n: usize| {
            n < a.len() && (a.len() == UP_NEXT_ROWS || a.len() == b.len() + n) && b.starts_with(&a[n..])
        };
        for n in 1..UP_NEXT_ROWS {
            if follows(old, new, n) {
                return n as i32;
            }
            if follows(new, old, n) {
                return -(n as i32);
            }
        }
        0
    }

    fn finish(&mut self) {
        self.offset = Tween::fixed(0.0);
        self.count = Tween::fixed(self.tracks.len() as f32);
        self.rows.clear();
        self.rows.extend(
            self.tracks
                .iter()
                .enumerate()
                .map(|(index, track)| NextRow { index: index as i32, track: Swap::new(Some(track.clone())) }),
        );
    }

    fn set(&mut self, mut tracks: Vec<UpNextTrack>, now: Time, clock: &Clock) -> bool {
        tracks.truncate(UP_NEXT_ROWS);
        if tracks == self.tracks {
            return false;
        }
        if self.tracks.is_empty() || clock.reduce_motion() {
            self.tracks = tracks;
            self.finish();
            return true;
        }
        let count = tracks.len() as f32;
        if count > 0.0 && self.count.target() != count {
            self.count = clock.tween_at(now, self.count.value(now), count, Motion::SIDEBAR);
        }
        let mut step = Self::step(&self.tracks, &tracks);
        if step == 0 && !tracks.is_empty() && !self.tracks.iter().zip(&tracks).any(|(old, new)| old == new) {
            // A jump beyond the visible songs replaces the whole list. Bring
            // it in above the old rows on a return from the tail of the queue.
            step = if tracks.len() > self.tracks.len() { -(tracks.len() as i32) } else { self.tracks.len() as i32 };
        }
        if step != 0 {
            let from = (self.offset.value(now) + step as f32).clamp(-(UP_NEXT_ROWS as f32), UP_NEXT_ROWS as f32);
            self.offset = clock.tween_at(now, from, 0.0, Motion::SIDEBAR);
            for row in &mut self.rows {
                row.index -= step;
            }
        }
        // A reversal can bring back the same row. Keep only the rows that
        // are visible now or will be visible when the slide finishes.
        let offset = self.offset.value(now);
        self.rows.retain(|row| {
            let index = row.index as f32;
            index.max(index + offset) > -1.0 && index.min(index + offset) < UP_NEXT_ROWS as f32
        });
        // A slide already carries the outgoing rows past the edge. Reserve
        // individual label fades for edits that leave the list in place.
        let slots = if step == 0 { UP_NEXT_ROWS } else { tracks.len() };
        for i in 0..slots {
            let index = i as i32;
            let track = tracks.get(i).cloned();
            if let Some(row) = self.rows.iter_mut().find(|row| row.index == index) {
                if step != 0 {
                    row.track = Swap::new(track);
                } else {
                    row.track.set(track, PartialEq::eq, clock);
                }
            } else if track.is_some() {
                self.rows.push(NextRow { index, track: Swap::new(track) });
            }
        }
        self.tracks = tracks;
        true
    }

    fn is_animating(&self, now: Time) -> bool {
        !self.offset.done(now) || !self.count.done(now) || self.rows.iter().any(|row| row.track.is_animating(now))
    }
}

/// Queue animations and scrolling titles invalidate this column independently
/// of the visualizer, the lyrics and the playback position.
struct NextColumn {
    up_next: UpNext,
    next_visible: [Tween; UP_NEXT_ROWS],
    safe_top: Pixels,
}

impl NextColumn {
    fn new(cx: &mut Context<Self>) -> Self {
        cx.observe_global::<Theme>(|_, cx| cx.notify()).detach();
        Self { up_next: UpNext::new(), next_visible: [Tween::fixed(0.0); UP_NEXT_ROWS], safe_top: px(0.0) }
    }

    fn space(&mut self, now: Time, window: &Window, clock: &Clock) -> NextSpace {
        let height = f32::from(shell::content_size(window).height - self.safe_top);
        let back_bottom = f32::from(back_button_top(window, self.safe_top) - self.safe_top) + BACK_HEIGHT;
        let space = NextSpace::new(height, back_bottom, self.up_next.count.value(now));
        for (index, fade) in self.next_visible.iter_mut().enumerate() {
            let target = f32::from(space.fits(index, 10.0));
            if fade.target() != target {
                *fade = clock.tween_at(now, fade.value(now), target, Motion::FADE);
            }
        }
        space
    }
}

fn back_button_top(window: &Window, safe_top: Pixels) -> Pixels {
    if cfg!(target_os = "macos") && window.is_simple_fullscreen() {
        safe_top.max(px(shell::BORDERLESS_TOP_CLEARANCE)) + px((size::TITLE_BAR - BACK_HEIGHT) / 2.0)
    } else {
        safe_top + px(if shell::draws_window_buttons(window) { size::TITLE_BAR + 8.0 } else { 30.0 })
    }
}

impl Render for NextColumn {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let frame = Frame::sample(window, cx);
        let now = frame.now;
        let clock = Clock::global(cx);
        if clock.reduce_motion() && self.up_next.is_animating(now) {
            self.up_next.finish();
        }
        let space = self.space(now, window, clock);
        if self.up_next.is_animating(now) || self.next_visible.iter().any(|fade| !fade.done(now)) {
            crate::debug::animate(window, cx, "up next");
        }
        if !space.fits(0, 0.0) {
            return div();
        }
        let palette = &frame.palette;
        let offset = self.up_next.offset.value(frame.now);
        let visible = (0..UP_NEXT_ROWS).take_while(|i| space.fits(*i, 0.0)).count();
        let rows = self.up_next.count.value(frame.now).min(visible as f32);
        let stride = NEXT_ROW + NEXT_GAP;
        div()
            .w(px(UP_NEXT_WIDTH))
            .flex_none()
            .h_full()
            .pr(px(40.0))
            .pt(px(space.top))
            .flex()
            .flex_col()
            .gap(px(NEXT_GAP))
            .child(
                div()
                    .pb(px(10.0))
                    .text_size(px(text::TINY.size))
                    .line_height(px(text::TINY.line))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(palette.text_3)
                    .child(tr("ui-up-next")),
            )
            .child(div().relative().flex_none().h(px(stride * visible as f32)).overflow_hidden().children(
                self.up_next.rows.iter_mut().filter_map(|row| {
                    let position = row.index as f32 + offset;
                    let edge = (1.0 + position).min(rows - position).clamp(0.0, 1.0);
                    if edge == 0.0 {
                        return None;
                    }
                    let shown = row.track.frame(frame.now).into_iter().next()?;
                    let track = shown.value.as_ref()?;
                    let index = position.round().max(0.0) as usize;
                    let key = (row.index + UP_NEXT_ROWS as i32) as usize;
                    // The tracks further down fade a little: the next one matters most.
                    let fade = (1.0 - position.max(0.0) * 0.07) * shown.opacity * edge;
                    Some(
                        div()
                            .absolute()
                            .left_0()
                            .right_0()
                            .top(px(stride * position))
                            .h(px(NEXT_ROW))
                            .py(px(6.0))
                            .flex()
                            .items_center()
                            .gap(px(12.0))
                            .opacity(fade * self.next_visible[index.min(visible - 1)].value(frame.now))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .text_size(px(text::BODY.size + 1.0))
                                            .line_height(px(19.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(crate::tint::mix(
                                                palette.text,
                                                palette.text_2,
                                                position.clamp(0.0, 1.0),
                                            ))
                                            .h(px(19.0))
                                            .child(marquee(("up-next-title", key), track.title.clone())),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(text::SMALL.size))
                                            .line_height(px(text::SMALL.line))
                                            .text_color(palette.text_3)
                                            .h(px(text::SMALL.line))
                                            .child(marquee(("up-next-detail", key), track.detail.clone())),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .text_size(px(text::SMALL.size))
                                    .font_features(tabular())
                                    .text_color(palette.text_4)
                                    .child(track.duration.clone()),
                            ),
                    )
                }),
            ))
    }
}

/// The layout and the change to it: the texts and the lyrics of the old one fade out,
/// then those of the new one fade in, while the cover glides from where it stood to its
/// place in the new one.
struct Layout {
    /// The layout wanted now.
    shape: Shape,
    /// The layout drawn before the change.
    from: Shape,
    since: Time,
    /// How far the cover has come from where it stood when the layout changed, from 0
    /// to 1, and that place.
    glide: Tween,
    glide_from: Option<Bounds<Pixels>>,
    last_cover: Option<Bounds<Pixels>>,
    up_next: Reveal,
    format_width: Option<Tween>,
}

impl Layout {
    /// A layout shown at once.
    fn new(shape: Shape, up_next: bool) -> Self {
        Self {
            shape,
            from: shape,
            since: Time(f64::MIN),
            glide: Tween::fixed(1.0),
            glide_from: None,
            last_cover: None,
            up_next: Reveal::new(up_next),
            format_width: None,
        }
    }

    /// Changes to another layout at `now`, the cover standing at `cover`.
    fn change(&mut self, shape: Shape, cover: Bounds<Pixels>, now: Time, clock: &Clock) {
        // The texts drawn now fade out from where they are; none drawn: none to fade.
        let (drawn, opacity) = self.drawn(now);
        self.from = drawn;
        self.shape = shape;
        // Started part of the way out when the old texts are part of the way in.
        let out = (1.0 - opacity).clamp(0.0, 1.0) * SWAP_HALF.seconds;
        self.since = now.after(-out);
        self.glide_from = Some(cover);
        self.glide = clock.tween_at(now, 0.0, 1.0, GLIDE);
    }

    /// The layout whose texts are drawn at `now`, and their opacity: the old one fades
    /// out as the cover sets off, the new one fades in as it arrives.
    fn drawn(&self, now: Time) -> (Shape, f32) {
        let t = now.since(self.since);
        let fade_in_from = GLIDE.seconds - SWAP_HALF.seconds;
        if t < SWAP_HALF.seconds {
            (self.from, 1.0 - SWAP_HALF.easing.apply(t / SWAP_HALF.seconds))
        } else if t < fade_in_from {
            (self.shape, 0.0)
        } else {
            (self.shape, SWAP_HALF.easing.apply(((t - fade_in_from) / SWAP_HALF.seconds).min(1.0)))
        }
    }

    fn is_animating(&self, now: Time) -> bool {
        now.since(self.since) < GLIDE.seconds
            || !self.glide.done(now)
            || self.up_next.is_animating(now)
            || self.format_width.is_some_and(|width| !width.done(now))
    }

    /// Keep a change of codec or bitrate from jerking the waveform sideways.
    fn format_width(&mut self, text: &SharedString, frame: &Frame, window: &Window, clock: &Clock) -> Pixels {
        let mut run = window.text_style().to_run(text.len());
        run.font = gpui::Font { weight: FontWeight::SEMIBOLD, features: tabular(), ..gpui::font(frame.font.clone()) };
        let target = f32::from(window.text_system().shape_line(text.clone(), px(10.0), &[run], None).width.ceil());
        let width = self.format_width.get_or_insert_with(|| Tween::fixed(target));
        if width.target() != target {
            *width = clock.tween_at(frame.now, width.value(frame.now), target, Motion::SIDEBAR);
        }
        px(width.value(frame.now))
    }

    /// Where the cover stands at `now` on a screen `width` by `height`.
    fn cover(&self, now: Time, width: f32, height: f32) -> Bounds<Pixels> {
        let to = cover_place(self.shape, width, height, UP_NEXT_WIDTH * self.up_next.room(now));
        let Some(from) = self.glide_from.filter(|_| !self.glide.done(now)) else { return to };
        // A second resize can shrink the window below the cover's starting
        // position while the animation is already in flight.
        let mut cover = between(from, to, self.glide.value(now));
        let bottom = px((height - ROW_HEIGHT).max(0.));
        let side = cover.size.width.min(bottom).min(px(width));
        cover.size = gpui::size(side, side);
        cover.origin.x = cover.left().clamp(px(0.), px(width) - side);
        cover.origin.y = cover.top().clamp(px(0.), bottom - side);
        cover
    }
}

/// The full-screen lyrics view.
pub struct LyricsScreen {
    focus: FocusHandle,
    track: Option<ScreenTrack>,
    swipe: SwipeFeedback,
    /// The cover: a new one fades in over the old one, the same one stays.
    cover: Layers<CoverPicture>,
    opaque_cover: Option<(gpui::ImageId, bool)>,
    shadow: crate::soft_shadow::SoftShadow,
    pub(crate) flight: shell::CoverFlight,
    /// The title, the artist and the album line: each that differs fades out, then in.
    title: Swap<SharedString>,
    artist: Swap<SharedString>,
    album: Swap<SharedString>,
    /// The artists and the album line as links, for the header of a narrow window.
    artist_links: Swap<Vec<MetaPart>>,
    album_links: Swap<Vec<MetaPart>>,
    /// The lyrics beside the cover, and those under the header of a narrow window.
    lyrics: Entity<LyricsView>,
    stacked_lyrics: Entity<LyricsView>,
    visual: Entity<LyricsVisualView>,
    bars: Option<Entity<crate::spectrum::LyricsBars>>,
    bars_reveal: Tween,
    waveform: Entity<Waveform>,
    volume: volume::ScreenVolume,
    /// The layout and its change; `None` until the next frame takes it at once.
    layout: Option<Layout>,
    /// Whether the layout stays as it is while the screen fades out.
    layout_frozen: bool,
    /// The buttons of the config's `[[links]]` under the track in the header.
    web_links: Vec<WebLink>,
    web_scroll: gpui::ScrollHandle,
    web_target: Option<(usize, Shape, gpui::Size<Pixels>)>,
    /// The link of the header under the keyboard cursor, while the cursor is there.
    link_cursor: Option<usize>,
    playing: bool,
    available: TransportAvailability,
    position: f32,
    format_shown: bool,
    format_label: ChangingLabel,
    format_text: SharedString,
    format_reveal: Reveal,
    up_next: Entity<NextColumn>,
    /// The quiet line shown under the track when it has no lyrics, such as `No lyrics`.
    lyrics_note: Swap<Option<crate::lyrics::LyricsNote>>,
    /// A note at the top right, such as the lyrics offset.
    note: SharedString,
    note_label: ChangingLabel,
    like: Option<bool>,
    back_shortcut: Option<SharedString>,
    safe_top: Pixels,
}

impl EventEmitter<LikePlaying> for LyricsScreen {}
impl EventEmitter<PlayerBarEvent> for LyricsScreen {}
impl EventEmitter<TrackLink> for LyricsScreen {}

/// The Back button was clicked in full-screen lyrics.
pub struct LyricsScreenBack;

impl EventEmitter<LyricsScreenBack> for LyricsScreen {}

impl Focusable for LyricsScreen {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

/// The parts of a line, or its text alone when it has no parts.
fn parts_or(parts: &[MetaPart], text: &SharedString) -> Vec<MetaPart> {
    if parts.is_empty() { vec![MetaPart::text(text.clone())] } else { parts.to_vec() }
}

impl LyricsScreen {
    /// The key context of the screen.
    pub const KEY_CONTEXT: &'static str = "LyricsScreen";

    /// A screen showing `lyrics`, a lyrics view in [`LyricsStyle::full_screen`], beside
    /// the cover, and `stacked`, one in [`LyricsStyle::stacked`], under the header of a
    /// narrow window. Feed both the same lines and position.
    pub fn new(lyrics: Entity<LyricsView>, stacked: Entity<LyricsView>, cx: &mut Context<Self>) -> Self {
        cx.observe_global::<Theme>(|_, cx| cx.notify()).detach();
        let waveform = cx.new(Waveform::new);
        cx.subscribe(&waveform, |this, _, event: &WaveformEvent, cx| match event {
            WaveformEvent::Hover(_) | WaveformEvent::Scrub(_) => cx.notify(),
            WaveformEvent::Seek(at) => {
                let duration = this.track.as_ref().map_or(0.0, |track| track.duration);
                if let Some(position) = seek_position(*at, duration) {
                    if this.track.as_ref().is_some_and(|track| track.seek_mode == SeekMode::Immediate) {
                        this.position = position;
                    }
                    cx.emit(PlayerBarEvent::Seek(position));
                }
                cx.notify();
            }
        })
        .detach();
        let mut cover = Layers::new();
        cover.snap(CoverPicture::new(None, NOTHING_PLAYING));
        Self {
            focus: cx.focus_handle(),
            track: None,
            swipe: SwipeFeedback::content(44.0),
            cover,
            opaque_cover: None,
            shadow: Default::default(),
            flight: shell::CoverFlight::default(),
            title: Swap::new(SharedString::new_static(tr("ui-nothing-playing"))),
            artist: Swap::new(SharedString::default()),
            album: Swap::new(SharedString::default()),
            artist_links: Swap::new(Vec::new()),
            album_links: Swap::new(Vec::new()),
            lyrics,
            stacked_lyrics: stacked,
            visual: cx.new(LyricsVisualView::new),
            bars: None,
            bars_reveal: Tween::fixed(0.0),
            waveform,
            volume: volume::ScreenVolume::new(),
            layout: None,
            layout_frozen: false,
            web_links: Vec::new(),
            web_scroll: gpui::ScrollHandle::new(),
            web_target: None,
            link_cursor: None,
            playing: false,
            available: TransportAvailability::ALL,
            position: 0.0,
            format_shown: false,
            format_label: ChangingLabel::default(),
            format_text: SharedString::default(),
            format_reveal: Reveal::new(false),
            up_next: cx.new(NextColumn::new),
            lyrics_note: Swap::new(None),
            note: SharedString::default(),
            note_label: ChangingLabel::default(),
            like: None,
            back_shortcut: None,
            safe_top: px(0.0),
        }
    }

    /// Window bounds of the last rendered cover and lyrics region.
    pub fn swipe_bounds(&self) -> Rc<Cell<Option<Bounds<Pixels>>>> {
        self.swipe.bounds()
    }

    /// Follows a signed horizontal drag, or settles back after release.
    pub fn set_swipe_progress(&mut self, progress: Option<f32>, cx: &mut Context<Self>) {
        if self.swipe.set_progress(progress, Clock::global(cx)) {
            cx.notify();
        }
    }

    /// Shows another track, or nothing: a new cover fades in over the old one (the
    /// same cover stays), the texts that differ fade out and then in. The waveform is
    /// cleared until [`LyricsScreen::set_peaks`]. A keyboard cursor in the header goes
    /// to the first link of the new track.
    pub fn set_track(&mut self, track: Option<ScreenTrack>, cx: &mut Context<Self>) {
        self.show_track(track, true, cx);
    }

    /// A reopened window already has a current song. Show it without a transition from idle.
    pub fn finish_track_change(&mut self, cx: &mut Context<Self>) {
        self.cover.finish();
        self.title.finish();
        self.artist.finish();
        self.album.finish();
        self.artist_links.finish();
        self.album_links.finish();
        cx.notify();
    }

    /// Keep the playhead and any pointer interaction while tags or artwork change.
    pub fn refresh_track(&mut self, track: ScreenTrack, cx: &mut Context<Self>) {
        self.show_track(Some(track), false, cx);
    }

    fn show_track(&mut self, track: Option<ScreenTrack>, reset: bool, cx: &mut Context<Self>) {
        ImageStore::track_option(cx, track.as_ref().and_then(|track| track.cover.as_ref()));
        let clock = Clock::global(cx);
        let picture = match &track {
            Some(track) => CoverPicture::new(track.cover.clone(), track.colors.primary),
            None => CoverPicture::new(None, NOTHING_PLAYING),
        };
        fades::show_cover(&mut self.cover, picture, clock);
        let text = |pick: fn(&ScreenTrack) -> &SharedString| {
            track.as_ref().map(pick).cloned().map(crate::format::label).unwrap_or_default()
        };
        let title =
            track.as_ref().map_or(SharedString::new_static(tr("ui-nothing-playing")), |track| track.title.clone());
        self.title.set(crate::format::label(title), |a, b| a == b, clock);
        self.artist.set(text(|track| &track.artist), |a, b| !reset || a == b, clock);
        self.album.set(text(|track| &track.album), |a, b| !reset || a == b, clock);
        if let Some(track) = track.as_ref().filter(|track| !track.format.is_empty()) {
            self.format_text = track.format.to_uppercase().into();
            self.format_label.set(self.format_text.clone(), clock);
        }
        let artists = track.as_ref().map(|track| parts_or(&track.artists, &track.artist)).unwrap_or_default();
        let album = track.as_ref().map(|track| parts_or(&track.album_parts, &track.album)).unwrap_or_default();
        self.artist_links.set(artists, |a, b| !reset || same_text(a, b), clock);
        self.album_links.set(album, |a, b| !reset || same_text(a, b), clock);
        if self.link_cursor.is_some() {
            if reset {
                self.link_cursor = Some(0);
            } else {
                self.move_link(0, cx);
            }
        }
        self.track = track;
        if self.track.is_none() {
            self.swipe.clear();
        }
        if reset {
            self.position = 0.0;
        }
        self.waveform.update(cx, |waveform, cx| {
            if reset {
                waveform.cancel_pointer(cx);
                waveform.set_peaks(Arc::from(Vec::new()), cx);
                waveform.set_progress(0.0, cx);
            }
            waveform.set_seek_mode(
                self.track.as_ref().map_or(SeekMode::Disabled, |track| track.seek_mode.with_duration(track.duration)),
                cx,
            );
        });
        cx.notify();
    }

    /// The cover of the shown track.
    pub fn cover(&self) -> Option<Arc<RenderImage>> {
        self.track.as_ref().and_then(|track| track.cover.clone())
    }

    /// Gives the shown track its cover and the colours measured from it.
    pub fn set_cover(&mut self, cover: Option<Arc<RenderImage>>, colors: CoverColors, cx: &mut Context<Self>) {
        ImageStore::track_option(cx, cover.as_ref());
        if let Some(track) = &mut self.track {
            track.cover = cover.clone();
            track.colors = colors;
            fades::show_cover(&mut self.cover, CoverPicture::new(cover, colors.primary), Clock::global(cx));
            cx.notify();
        }
    }

    /// Shows the track's links to pages elsewhere as buttons under it, in the header of
    /// a narrow window.
    pub fn set_web_links(&mut self, links: Vec<WebLink>, cx: &mut Context<Self>) {
        if self.web_links != links {
            self.web_links = links;
            self.web_scroll = gpui::ScrollHandle::new();
            self.web_target = None;
            cx.notify();
        }
    }

    /// Shows or hides the format of the track in the transport row.
    pub fn set_format_shown(&mut self, shown: bool, cx: &mut Context<Self>) {
        if self.format_shown != shown {
            self.format_shown = shown;
            cx.notify();
        }
    }

    /// Lists the next tracks on the right when the window has room.
    pub fn set_up_next(&mut self, tracks: Vec<UpNextTrack>, cx: &mut Context<Self>) {
        if self.up_next.update(cx, |column, cx| {
            let clock = Clock::global(cx);
            let changed = column.up_next.set(tracks, clock.now(), clock);
            if changed {
                cx.notify();
            }
            changed
        }) {
            cx.notify();
        }
    }

    /// Says that the track has no lyrics, with a quiet line such as `No lyrics`, or that
    /// it has (`None`). Without lyrics the screen shows the cover in the middle, the
    /// track and the line under it; the cover glides there from beside the lyrics.
    pub fn set_lyrics_note(&mut self, note: Option<crate::lyrics::LyricsNote>, cx: &mut Context<Self>) {
        if self.lyrics_note.current() != &note {
            self.lyrics_note.set(note, PartialEq::eq, Clock::global(cx));
            cx.notify();
        }
    }

    /// Sets the waveform peaks of the shown track, each from 0 to 1.
    pub fn set_peaks(&mut self, peaks: Arc<[f32]>, cx: &mut Context<Self>) {
        self.waveform.update(cx, |waveform, cx| waveform.set_peaks(peaks, cx));
    }

    /// Shows the loudness of the track in the waveform, dots or external playback progress.
    pub fn set_seek_style(&mut self, style: crate::waveform::SeekStyle, cx: &mut Context<Self>) {
        self.waveform.update(cx, |waveform, cx| waveform.set_style(style, cx));
    }

    /// Toggle the spectrum independently of the background.
    pub fn set_bars(&mut self, enabled: bool, count: u8, cx: &mut Context<Self>) {
        if enabled {
            let bars = self.bars.get_or_insert_with(|| {
                cx.new(|cx| {
                    crate::spectrum::observe(cx);
                    crate::spectrum::LyricsBars(count)
                })
            });
            if bars.read(cx).0 != count {
                bars.update(cx, |bars, cx| {
                    bars.0 = count;
                    cx.notify();
                });
            }
        }
        let target = if enabled { 1.0 } else { 0.0 };
        if self.bars_reveal.target() != target {
            let clock = Clock::global(cx);
            let now = clock.now();
            self.bars_reveal = if self.layout.is_none() || crate::power::still(cx) {
                Tween::fixed(target)
            } else {
                clock.tween_at(now, self.bars_reveal.value(now), target, Motion::SIDEBAR)
            };
            cx.notify();
        }
    }

    /// The visual behind the lyrics.
    pub fn visual(&self, cx: &App) -> LyricsVisual {
        self.visual.read(cx).visual()
    }

    /// Shows another visual behind the lyrics.
    pub fn set_visual(&mut self, visual: LyricsVisual, cx: &mut Context<Self>) {
        self.visual.update(cx, |view, cx| view.set_visual(visual, cx));
    }

    /// Keep unavailable buttons in place without offering a click.
    pub fn set_available(&mut self, available: TransportAvailability, cx: &mut Context<Self>) {
        if self.available != available {
            self.available = available;
            cx.notify();
        }
    }

    /// Shows the pause symbol (`true`) or the play symbol.
    pub fn set_playing(&mut self, playing: bool, cx: &mut Context<Self>) {
        if self.playing != playing {
            self.playing = playing;
            cx.notify();
        }
    }

    /// Follows the playback position, in seconds. Repaints only when the shown
    /// second or the lit edge of the waveform changes.
    pub fn set_position(&mut self, position: f32, cx: &mut Context<Self>) {
        let position = if position.is_finite() { position.max(0.0) } else { 0.0 };
        let duration = self.track.as_ref().map_or(0.0, |track| track.duration);
        let progress = if duration > 0.0 { position / duration } else { 0.0 };
        if !self.waveform.update(cx, |waveform, cx| waveform.set_progress(progress, cx)) {
            return;
        }
        let second_changed = position.floor() != self.position.floor();
        self.position = position;
        if second_changed {
            crate::power::notify_playback(cx);
        }
    }

    /// Sets the note at the top right, such as `offset +200 ms`; empty hides it.
    pub fn set_note(&mut self, note: impl Into<SharedString>, cx: &mut Context<Self>) {
        let note = note.into();
        if self.note != note {
            self.note = note;
            self.note_label.set(self.note.clone(), Clock::global(cx));
            cx.notify();
        }
    }

    /// Set the playing track's heart, or hide it for a source without likes.
    pub fn set_like(&mut self, like: Option<bool>, cx: &mut Context<Self>) {
        if self.like != like {
            self.like = like;
            cx.notify();
        }
    }

    /// Shows the configured shortcut for the Back button.
    pub fn set_back_shortcut(&mut self, shortcut: Option<SharedString>, cx: &mut Context<Self>) {
        if self.back_shortcut != shortcut {
            self.back_shortcut = shortcut;
            cx.notify();
        }
    }

    /// Keeps the contents below the camera housing while the backdrop fills the screen.
    #[cfg(target_os = "macos")]
    pub fn set_safe_top(&mut self, top: f32, cx: &mut Context<Self>) {
        if self.safe_top != px(top) {
            self.safe_top = px(top);
            self.up_next.update(cx, |column, cx| {
                column.safe_top = px(top);
                cx.notify();
            });
            cx.notify();
        }
    }

    /// Cancel a held seek or volume adjustment, leaving the lyrics on screen.
    pub fn cancel_drag(&mut self, cx: &mut Context<Self>) -> bool {
        self.cancel_volume_drag(cx) || self.waveform.update(cx, Waveform::cancel_drag)
    }

    /// A release in another window must not leave either control dragging.
    pub fn cancel_pointer(&mut self, cx: &mut Context<Self>) {
        if self.volume.cancel(Clock::global(cx)) {
            cx.notify();
        }
        self.waveform.update(cx, Waveform::cancel_pointer);
    }

    /// Call as the screen comes to be shown: it takes the layout of the window at once,
    /// instead of changing to it from the one it was last shown in, and no link is under
    /// the keyboard cursor.
    pub fn reset_layout(&mut self, cx: &mut Context<Self>) {
        self.cancel_pointer(cx);
        self.layout = None;
        self.layout_frozen = false;
        self.link_cursor = None;
        cx.notify();
    }

    /// Call as the screen starts to fade out: it keeps its layout meanwhile, even if
    /// the window that dismissed it by widening now has room for another.
    pub fn freeze_layout(&mut self, cx: &mut Context<Self>) {
        self.cancel_pointer(cx);
        self.visual.update(cx, |visual, _| visual.set_ground(None));
        self.layout_frozen = true;
        self.link_cursor = None;
        cx.notify();
    }

    /// The reader in the active layout, including during a resize.
    pub fn reader(&self) -> &Entity<LyricsView> {
        if self.layout.as_ref().is_some_and(|layout| layout.shape == Shape::Stacked) {
            &self.stacked_lyrics
        } else {
            &self.lyrics
        }
    }

    /// Whether the layout shown (or being changed to) has the artists and the album as
    /// links, with the buttons under them: in a narrow window, or without lyrics.
    fn shows_links(&self) -> bool {
        self.layout.as_ref().is_some_and(|layout| layout.shape.has_links())
    }

    /// Whether the screen shows its layout without lyrics: the track has none, or
    /// nothing plays.
    fn without_lyrics(&self) -> bool {
        self.track.is_none() || self.lyrics_note.current().is_some()
    }

    // ---- the links of the header -----------------------------------------------------

    fn track_link_count(&self) -> usize {
        self.artist_links.current().iter().chain(self.album_links.current()).filter(|p| p.link.is_some()).count()
    }

    fn link_count(&self) -> usize {
        self.track_link_count() + self.web_links.len()
    }

    /// A tracked GPUI scroll view stores the layout of its direct children
    /// in its handle. This includes the buttons above and below the viewport.
    fn link_rows(&self) -> LinkRows {
        let tops = (0..self.web_links.len())
            .map(|index| self.web_scroll.bounds_for_item(index).map_or(0., |rect| f32::from(rect.top())));
        LinkRows::new(self.track_link_count(), rows_of(tops))
    }

    /// When a wheel gesture has hidden the selected button, the first key
    /// brings it back. Enter must not open a page the user cannot see.
    fn reveal_link(&self, cx: &mut Context<Self>) -> bool {
        let Some(index) = self.link_cursor.and_then(|at| at.checked_sub(self.track_link_count())) else {
            return false;
        };
        let Some(row) = self.web_scroll.bounds_for_item(index) else { return false };
        let viewport = self.web_scroll.bounds();
        let y = self.web_scroll.offset().y;
        if row.top() + y < viewport.top() - px(0.5) || row.bottom() + y > viewport.bottom() + px(0.5) {
            self.web_scroll.scroll_to_item(index);
            cx.notify();
            return true;
        }
        false
    }

    /// Whether the screen shows links for the keyboard cursor: its layout has them (in a
    /// narrow window, or without lyrics) and the track has links or buttons.
    pub fn has_links(&self) -> bool {
        self.shows_links() && self.link_count() > 0
    }

    /// Whether the keyboard cursor is on the links of the header.
    pub fn links_active(&self) -> bool {
        self.link_cursor.is_some()
    }

    /// Puts the keyboard cursor on the links of the header: on the first link of the
    /// track, or `from_below` on the first link of the lowest row. Returns whether there
    /// are links to put it on.
    pub fn enter_links(&mut self, from_below: bool, cx: &mut Context<Self>) -> bool {
        if !self.has_links() {
            return false;
        }
        let rows = self.link_rows();
        self.link_cursor = Some(if from_below { rows.last_row() } else { 0 });
        cx.notify();
        true
    }

    /// Takes the keyboard cursor off the links: the keys go to the lyrics again.
    pub fn leave_links(&mut self, cx: &mut Context<Self>) {
        if self.link_cursor.take().is_some() {
            cx.notify();
        }
    }

    /// Moves the cursor over the links and the buttons by `delta`, stopping at the ends.
    pub fn move_link(&mut self, delta: isize, cx: &mut Context<Self>) {
        let Some(at) = self.link_cursor else { return };
        if self.reveal_link(cx) {
            return;
        }
        let Some(last) = self.link_count().checked_sub(1) else { return };
        let target = (at as isize).saturating_add(delta).clamp(0, last as isize) as usize;
        if target != at {
            self.link_cursor = Some(target);
            cx.notify();
        }
    }

    /// Moves the cursor a row down (from the links of the track to the buttons under
    /// them, from one row of buttons to the next) or up. Returns `false` where there is
    /// no row that way.
    pub fn move_link_row(&mut self, down: bool, cx: &mut Context<Self>) -> bool {
        let Some(at) = self.link_cursor else { return false };
        if self.reveal_link(cx) {
            return true;
        }
        let rows = self.link_rows();
        match if down { rows.down(at) } else { rows.up(at) } {
            Some(target) => {
                self.link_cursor = Some(target);
                cx.notify();
                true
            }
            None => false,
        }
    }

    /// Follows the link under the cursor ([`TrackLink`]), or opens the page of the
    /// button under it.
    pub fn activate_link(&mut self, cx: &mut Context<Self>) {
        let Some(at) = self.link_cursor else { return };
        if self.reveal_link(cx) {
            return;
        }
        let links: Vec<u64> =
            self.artist_links.current().iter().chain(self.album_links.current()).filter_map(|p| p.link).collect();
        if let Some(link) = links.get(at).copied() {
            cx.emit(TrackLink::Follow(link));
        } else if let Some(button) = self.web_links.get(at - links.len()) {
            cx.open_url(&button.url);
        }
    }

    // ---- drawing -------------------------------------------------------------------

    /// The title, the artist and the album line in the column under the cover, `pad`
    /// from the window's edge, with the cover's place above them (the cover is drawn
    /// on its own, so that it can glide to the header). Each text that changed fades
    /// out, then in.
    fn side(&mut self, pad: f32, height: f32, frame: &Frame) -> AnyElement {
        let palette = &frame.palette;
        let now = frame.now;
        let line = |id: &'static str, swap: &mut Swap<SharedString>, color: gpui::Rgba| {
            let mut row = div().w(px(COVER)).h(px(22.0)).relative().text_color(color);
            for text in swap.frame(now) {
                row = row.child(
                    div().absolute().inset_0().opacity(text.opacity).child(marquee((id, text.key), text.value.clone())),
                );
            }
            row
        };
        let mut title = div()
            .mt(px(wide_title_gap(height)))
            .w(px(COVER))
            .h(px(40.0))
            .relative()
            .font_family(frame.display_font.clone())
            .font_weight(FontWeight::BOLD)
            .text_size(px(32.0))
            .line_height(px(40.0));
        for text in self.title.frame(now) {
            title = title.child(
                div()
                    .absolute()
                    .inset_0()
                    .opacity(text.opacity)
                    .child(marquee(("screen-title", text.key), text.value.clone())),
            );
        }
        div()
            .absolute()
            .top_0()
            .bottom_0()
            .left(px(pad))
            .right_0()
            .flex()
            .flex_col()
            .justify_center()
            .child(div().size(px(wide_cover(height))).flex_none())
            .child(title)
            .child(div().mt(px(8.0)).text_size(px(16.0)).line_height(px(22.0)).child(line(
                "screen-artist",
                &mut self.artist,
                palette.text_2,
            )))
            .child(div().mt(px(2.0)).text_size(px(16.0)).line_height(px(22.0)).child(line(
                "screen-album",
                &mut self.album,
                palette.text_3,
            )))
            .into_any_element()
    }

    /// The title, artists, album, link buttons and lyrics status. Only a tall
    /// window without lyrics centres the text below the cover.
    fn track_text(
        &mut self,
        space: &TrackSpace,
        side: f32,
        frame: &Frame,
        focus: &LinkFocus,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let palette = frame.palette;
        let now = frame.now;
        let entity = cx.entity();
        let on_link: LinkHandler = Rc::new(move |link, _, cx| entity.update(cx, |_, cx| cx.emit(link)));
        let centered = space.shape == Shape::Centered;
        let mut title = div()
            .h(px(space.title_line))
            .relative()
            .font_family(frame.display_font.clone())
            .font_weight(FontWeight::BOLD)
            .text_size(px(space.title_size))
            .line_height(px(space.title_line))
            .text_color(palette.text);
        for text in self.title.frame(now) {
            let layer = div().absolute().inset_0().opacity(text.opacity);
            title = title.child(
                layer
                    .when(centered, |layer| layer.text_center())
                    .child(marquee(("stacked-title", text.key), text.value.clone())),
            );
        }
        let artist_count = self.artist_links.current().iter().filter(|part| part.link.is_some()).count();
        let track_links = artist_count + self.album_links.current().iter().filter(|part| part.link.is_some()).count();
        let row = |swap: &mut Swap<Vec<MetaPart>>, kind, id: &'static str, first: usize, color: gpui::Rgba| {
            let mut row = div().h(px(22.0)).relative().text_size(px(15.0)).line_height(px(22.0)).text_color(color);
            for text in swap.frame(now) {
                // Only the text that stays takes the cursor and clicks.
                let handler = text.current.then(|| on_link.clone());
                row = row.child(
                    focused_link_row(id, kind, text.value, first, focus, handler, &palette)
                        .when(centered, |row| row.justify_center())
                        .absolute()
                        .top_0()
                        .left_0()
                        .right_0()
                        .opacity(text.opacity),
                );
            }
            row
        };
        let artists =
            row(&mut self.artist_links, crate::now_playing::LinkLine::Artists, "screen-artist-link", 0, palette.text_2);
        let album = row(
            &mut self.album_links,
            crate::now_playing::LinkLine::Album,
            "screen-album-link",
            artist_count,
            palette.text_3,
        );
        let web_cursor = focus.after(track_links);
        let web = (!self.web_links.is_empty()).then(|| {
            let open: crate::now_playing::WebLinkHandler = Rc::new(|url, _, cx| cx.open_url(url));
            let buttons = focused_web_link_row(&self.web_links, &web_cursor, Some(open), None, &palette)
                .when(centered, |row| row.justify_center())
                .pt_0()
                .pr(px(6.))
                .max_h(px(space.links))
                .id("screen-web-links")
                .overflow_y_scroll()
                .track_scroll(&self.web_scroll);
            div()
                .relative()
                .flex_none()
                .mt(px(space.link_gap))
                .child(buttons)
                .child(crate::scrollbar::compact(&self.web_scroll, palette.white(0.28)))
        });
        let block = div()
            .flex()
            .flex_col()
            .child(title)
            .child(artists.mt(px(space.gap)))
            .child(album)
            .children(web)
            .children(focus.overlay());
        if matches!(space.shape, Shape::Short | Shape::Centered) {
            let playing = self.track.is_some();
            block.children(self.lyrics_note.frame(now).into_iter().filter_map(|note| {
                let label = match note.value.clone().filter(|_| playing)? {
                    crate::lyrics::LyricsNote::Missing(text) => text,
                    crate::lyrics::LyricsNote::Illustrated(label, style) => {
                        return Some(
                            crate::lyrics::instrumental::inline(label, palette.accent_soft, style)
                                .when(!centered, |note| note.justify_start().text_left())
                                .opacity(note.opacity),
                        );
                    }
                };
                Some(
                    div()
                        .opacity(note.opacity)
                        .pt(px(12.0))
                        .when(centered, |note| note.text_center())
                        .truncate()
                        .text_size(px(text::SMALL.size))
                        .line_height(px(text::SMALL.line))
                        .text_color(palette.text_4)
                        .child(label),
                )
            }))
        } else {
            // Centre the whole stack. Growing the gap and the meter together
            // moves the links and their hit boxes with the title.
            let reveal = self.bars_reveal.value(now);
            block.flex_1().min_w_0().min_h(px(side)).justify_center().when_some(
                self.bars.clone().filter(|_| reveal > 0.0 && space.bars > 0.0),
                |block, bars| {
                    block.child(
                        div()
                            .mt(px(12.0 * reveal))
                            .h(px(space.bars * reveal))
                            .max_w(px(COVER))
                            .opacity(reveal)
                            .child(bars),
                    )
                },
            )
        }
    }

    /// The shadow of the cover at `place`, drawn once around the covers and growing
    /// with them. It lies under the texts: the title under the cover of a screen
    /// without lyrics stands in it, and a shadow drawn over the title would dim it.
    fn cover_shadow(&self, place: Bounds<Pixels>, now: Time) -> AnyElement {
        let side = f32::from(place.size.width);
        let scale = side / COVER;
        let shadow = self.shadow.drop_layer(
            cover_corner(side),
            40. * scale,
            90. * scale,
            -30. * scale,
            0.9 * self.cover.presence(now),
        );
        div().absolute().left(place.origin.x).top(place.origin.y).size(px(side)).child(shadow).into_any_element()
    }

    /// The cover at `place`, over the texts as it glides: a new one fades in over the
    /// old one.
    fn cover_element(&mut self, place: Bounds<Pixels>, now: Time, opacity: f32) -> AnyElement {
        let side = f32::from(place.size.width);
        let corner = px(cover_corner(side));
        let presence = self.cover.presence(now);
        let mut cover = div()
            .absolute()
            .left(place.origin.x)
            .top(place.origin.y)
            .size(px(side))
            .rounded(corner)
            .opacity(presence * opacity);
        // Opaque rectangles in GPUI's depth pass hide the clouds and
        // shadow under the picture. Keep the edges and all transitions clear.
        if self.flight.reading.borrow().is_some()
            && presence * opacity >= 1.0
            && side >= 128.0
            && !self.cover.is_animating(now)
            && let Some(picture) = self.cover.top()
            && let Some(image) = &picture.image
            && image.frame_count() == 1
            && let Some(inset) = artwork_inset(side, image)
        {
            if self.opaque_cover.is_none_or(|(id, _)| id != image.id) {
                self.opaque_cover = Some((image.id, crate::images::opaque_frame(image)));
            }
            if self.opaque_cover.is_some_and(|(_, opaque)| opaque) {
                cover = cover.child(
                    div()
                        .absolute()
                        .left(inset)
                        .right(inset)
                        .top(corner + inset)
                        .bottom(corner + inset)
                        .bg(picture.color.opaque()),
                );
            }
        }
        for (picture, opacity) in self.cover.frame(now) {
            cover = cover.child(cover_layer(picture, side, corner, opacity / presence.max(1e-3)));
        }
        cover.into_any_element()
    }

    fn transport(&self, entity: Entity<Self>, palette: Palette) -> Compact {
        Compact {
            layout: RowLayout::COMPACT,
            motion: Some(self.flight.play.clone()),
            playing: self.playing,
            available: self.available,
            palette,
            on_event: Rc::new(move |event, _, cx| entity.update(cx, |_, cx| cx.emit(event))),
        }
    }

    /// The buttons follow a single path across the window, outside the
    /// scrolling and clipping of the lyrics and the bar.
    pub(crate) fn moving_buttons(
        &self,
        entity: Entity<Self>,
        viewport: gpui::Size<Pixels>,
        palette: Palette,
        amount: f32,
    ) -> impl IntoElement + use<> {
        let (pad, _, _) = transport_spacing(f32::from(viewport.width));
        let center =
            gpui::point(px(pad + RowLayout::COMPACT.width() / 2.0), viewport.height - px((ROW_HEIGHT + 6.0) / 2.0));
        self.transport(entity, palette).moving(self.flight.transport.clone(), center, amount)
    }

    fn up_next_column(&self, now: Time, reveal: Reveal) -> gpui::Div {
        let opacity = reveal.opacity(now);
        div().w(px(UP_NEXT_WIDTH * reveal.room(now))).flex_none().h_full().overflow_hidden().opacity(opacity).when(
            opacity > 0.0,
            |column| {
                let style = StyleRefinement::default().w(px(UP_NEXT_WIDTH)).h_full().flex_none();
                column.child(self.up_next.clone().cached(style))
            },
        )
    }

    /// Whether the column of what plays next shows in `shape` on a screen `width` wide.
    fn up_next_in(&self, shape: Shape, width: f32, cx: &App) -> bool {
        !self.up_next.read(cx).up_next.tracks.is_empty()
            && match shape {
                Shape::Wide => width >= 1560.0,
                Shape::Short | Shape::Centered => centered_up_next(width),
                Shape::Stacked => false,
            }
    }
}

impl Render for LyricsScreen {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let frame = Frame::begin(window, cx);
        let palette = frame.palette;
        let viewport = shell::content_size(window);
        let (width, height) = (f32::from(viewport.width), f32::from(viewport.height - self.safe_top));
        let now = frame.now;
        // Whether the window draws its buttons in the top-right corner.
        let buttons = shell::draws_window_buttons(window);
        let (back, amount) = crate::controls::hover_surface("lyrics-back", window, cx, |_, _, _| {});
        let back_top = back_button_top(window, self.safe_top);
        // The layout follows the window and the lyrics: when it changes (across the
        // width that stacks it, or the next track has lyrics where the last had none),
        // the cover glides to its new place while the rest fades out and in.
        let wanted = Shape::of(width, height, !self.without_lyrics(), !self.web_links.is_empty());
        let wanted = self.layout.as_ref().filter(|_| self.layout_frozen).map_or(wanted, |layout| layout.shape);
        let show_next = self.up_next_in(wanted, width, cx);
        let clock = Clock::global(cx);
        let show_format =
            self.format_shown && width >= 900.0 && self.track.as_ref().is_some_and(|track| !track.format.is_empty());
        if self.layout.is_none() {
            self.format_reveal = Reveal::new(show_format);
        }
        if self.layout.is_none() || crate::power::still(cx) || clock.reduce_motion() {
            self.bars_reveal = Tween::fixed(self.bars_reveal.target());
        }
        let bars_alpha = self.bars_reveal.value(now);
        if self.bars_reveal.done(now) && bars_alpha == 0.0 {
            self.bars = None;
        }
        self.format_reveal.set(show_format, clock);
        let layout = self.layout.get_or_insert_with(|| Layout::new(wanted, show_next));
        if clock.reduce_motion() && (layout.shape != wanted || !layout.glide.done(now)) {
            // A snapped cover also needs its new text immediately.
            *layout = Layout::new(wanted, show_next);
        }
        if layout.shape != wanted {
            let from = layout.last_cover.unwrap_or_else(|| layout.cover(now, width, height));
            layout.change(wanted, from, now, clock);
        }
        layout.up_next.set(show_next, clock);
        let up_next = layout.up_next;
        if up_next.wanted() && up_next.opacity(now) == 0.0 {
            // Start the row fades as space opens. Hidden rows must not capture hover.
            self.up_next.update(cx, |column, cx| {
                column.space(now, window, Clock::global(cx));
            });
        }
        let column_width = UP_NEXT_WIDTH * up_next.room(now);
        let (shape, shown) = layout.drawn(now);
        let mut cover_now = layout.cover(now, width, height);
        layout.last_cover = Some(cover_now);
        let place = if shape == wanted { cover_place(shape, width, height, column_width) } else { cover_now };
        cover_now.origin.y += self.safe_top;
        let (swipe, settling) = self.swipe.sample(now, Clock::global(cx));
        let swipe = if shape == Shape::Stacked { swipe * 0.75 } else { swipe };
        cover_now.origin.x += swipe;
        let transition = self.flight.controls.get();
        let drawer_offset = transition.and_then(|t| t.swipe_offset);
        let overlay = transition.filter(|_| drawer_offset.is_none());
        let progress = overlay.map_or(1.0, |t| t.shown);
        let shown = shown * overlay.map_or(1.0, |t| t.lyrics_opacity());
        let back_opacity = transition.filter(|_| drawer_offset.is_some()).map_or(1.0, |t| t.screen_opacity());
        let flight = self.flight.place(window);
        let labels = transition.filter(|_| flight.is_some()).map_or(1.0, |t| t.screen_opacity());
        let cover_opacity = if let Some((bar, progress)) = flight {
            cover_now = between(bar, cover_now, progress);
            1.0
        } else {
            progress
        };
        if settling {
            crate::debug::animate(window, cx, "full-screen lyrics swipe");
        }
        let format_width = if self.format_reveal.is_closed(now) {
            layout.format_width = None;
            None
        } else {
            Some(layout.format_width(&self.format_text, &frame, window, Clock::global(cx)))
        };
        if layout.is_animating(now) {
            crate::debug::animate(window, cx, "full-screen lyrics layout");
        }
        // The links go with the layouts that have them.
        if !wanted.has_links() {
            self.link_cursor = None;
        }
        if let Some(cursor) = self.link_cursor {
            let total = self.link_count();
            self.link_cursor = (total > 0).then(|| cursor.min(total - 1));
        }
        let presence = self.cover.presence(now);
        self.visual.update(cx, |visual, _| {
            visual.set_cover((presence > 0.0).then_some(cover_now));
            visual.set_ground(self.flight.reading.borrow().clone());
        });

        let swipe_region = self.track.as_ref().map(|_| {
            let right = column_width.max(SWIPE_EDGE_INSET);
            self.swipe
                .measure()
                .left(px(SWIPE_EDGE_INSET))
                .right(px(right))
                .top((back_top + px(BACK_HEIGHT)).max(self.safe_top + px(size::TITLE_BAR)))
                .bottom(px(ROW_HEIGHT))
        });
        let pad = edge_pad(width);
        let entity = cx.entity();
        let track = self.track.clone();
        let duration = track.as_ref().map_or(0.0, |track| track.duration);
        let changing = self.cover.is_animating(now)
            || self.note_label.is_animating(now)
            || self.format_reveal.is_animating(now)
            || !self.bars_reveal.done(now)
            || (show_format && self.format_label.is_animating(now))
            || self.lyrics_note.is_animating(now)
            || self.title.is_animating(now)
            || self.artist.is_animating(now)
            || self.album.is_animating(now)
            || self.artist_links.is_animating(now)
            || self.album_links.is_animating(now);
        if changing {
            crate::debug::animate(window, cx, "full-screen lyrics track change");
        }

        let pointer = self.waveform.read(cx).pointer_position();
        let elapsed = match pointer {
            Some(at) => format::position(at * duration),
            None => format::position(self.position),
        };
        let total = SharedString::from(format::track_duration(duration));
        let elapsed_width = elapsed_width(&total, &frame.font, text::SMALL.size, FontWeight::SEMIBOLD, window);
        let time = |label: SharedString, color: gpui::Rgba| {
            div()
                .flex_none()
                .text_size(px(text::SMALL.size))
                .font_weight(FontWeight::SEMIBOLD)
                .font_features(tabular())
                .text_color(color)
                .child(label)
        };
        let elapsed_color = if pointer.is_some() { palette.accent_soft } else { palette.text };
        let transport = if transition.is_some_and(|t| t.moving) {
            div().w(px(RowLayout::COMPACT.width())).flex_none().into_any_element()
        } else {
            self.transport(entity, palette).into_any_element()
        };
        // Keep the time labels and waveform beside the window's buttons
        // while the lyrics slide underneath them.
        let (left, right, gap) = transport_spacing(width);
        let volume = self.volume_control(width, &frame, window, cx);
        // A rapid resize can leave the old format label fading on a narrow screen.
        let format_width = format_width.filter(|_| width > 640.0).map(|w| w.min(px(width - 640.0)));
        let row = div()
            .when_some(drawer_offset, |row, offset| row.relative().left(-offset))
            .h(px(ROW_HEIGHT))
            .opacity(transition.map_or(1.0, |t| t.screen_opacity()))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(gap))
            .pl(px(left))
            .pr(px(right))
            .pb(px(6.0))
            .child(transport)
            .child(time(elapsed.into(), elapsed_color).min_w(elapsed_width).text_right())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h(px(40.0))
                    .child(self.waveform.clone().cached(StyleRefinement::default().size_full())),
            )
            .child(time(total, palette.text_3))
            .when_some(format_width, |row, width| {
                let room = self.format_reveal.room(now);
                row.child(
                    div()
                        .flex_none()
                        // Include the row's gap in the closing space.
                        .ml(px(30.0 * room - gap))
                        .w(width * room)
                        .text_right()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .opacity(self.format_reveal.opacity(now))
                        .text_size(px(10.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .font_features(tabular())
                        .text_color(palette.text_3)
                        .child(self.format_label.element(now)),
                )
            })
            .children(volume);

        let focus = LinkFocus::frame("screen-links", self.link_cursor, now, window, cx);
        let target = focus.index.map(|index| (index, shape, viewport));
        if target != self.web_target {
            self.web_target = target;
            if let Some((index, ..)) = target {
                self.web_scroll.scroll_to_item(index.saturating_sub(self.track_link_count()));
            }
        }
        let details = TrackSpace::new(
            shape,
            height,
            place,
            !self.web_links.is_empty(),
            self.bars.is_some() && self.track.is_some() && !crate::power::still(cx),
        );
        let bottom = viewport.height - px(ROW_HEIGHT);
        let bars = if matches!(shape, Shape::Short | Shape::Stacked) && details.bars == 0. {
            // In a low window the lyrics need the space under the title.
            // Let the spectrum use the small gap under the cover instead.
            let top = place.bottom() + self.safe_top + px(4.);
            let reserve = if shape == Shape::Stacked { HEADER_BELOW + LyricsStyle::stacked().current.line } else { 0. };
            let h = (bottom - top - px(reserve)).min(px(22.));
            (h >= px(10.) && self.bars.is_some() && !crate::power::still(cx))
                .then(|| Bounds::new(gpui::point(place.left() + swipe, top), gpui::size(place.size.width, h)))
        } else {
            spectrum_place(shape, place + gpui::point(swipe, self.safe_top), bottom)
        };
        let content = match shape {
            Shape::Short | Shape::Centered => {
                let side = f32::from(place.size.width);
                let room = px(width - column_width);
                let text = self.track_text(&details, side, &frame, &focus, cx);
                let block = if shape == Shape::Short {
                    let left = place.right() + px(SHORT_GAP);
                    div()
                        .absolute()
                        .top(place.top())
                        .h(place.size.height)
                        .left(left + swipe)
                        .w((room - left - place.left()).max(px(120.)))
                        .flex()
                        .flex_col()
                        .justify_center()
                        .child(text.flex_none())
                } else {
                    let max = room - px(2. * pad);
                    let width = px(side.max(420.)).min(max).max(px(120.));
                    let spectrum = self.bars.clone().filter(|_| details.bars > 0.);
                    text.absolute()
                        .left(place.center().x - width / 2. + swipe)
                        .top(place.bottom() + px(26.))
                        .w(width)
                        .when_some(spectrum, |text, bars| {
                            let w = place.size.width.min(width);
                            text.child(
                                div()
                                    .mt(px(BARS_GAP))
                                    .ml((width - w) / 2.)
                                    .w(w)
                                    .h(px(details.bars))
                                    .opacity(bars_alpha)
                                    .child(bars),
                            )
                        })
                };
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .opacity(shown)
                    .child(div().flex_1().min_w_0().h_full().relative().opacity(labels).child(block))
                    .child(self.up_next_column(now, up_next))
            }
            Shape::Stacked => {
                // The cover's place and the track beside it at the top, the lyrics below,
                // their lines lined up with the cover's edge.
                let side = header_cover(width, height);
                let inset = (pad - LyricsStyle::stacked().pad_x).max(0.0);
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .relative()
                    .left(swipe)
                    .opacity(shown)
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .items_start()
                            .gap(px(HEADER_GAP))
                            .pt(px(HEADER_TOP))
                            .px(px(pad))
                            .child(div().size(px(side)).flex_none().when_some(bars, |slot, area| {
                                slot.h(px(side) + (area.size.height + px(4.)) * bars_alpha)
                            }))
                            .child(self.track_text(&details, side, &frame, &focus, cx)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .mt(px(HEADER_BELOW))
                            .mx(px(inset))
                            .child(self.stacked_lyrics.clone().cached(StyleRefinement::default().size_full())),
                    )
            }
            Shape::Wide => {
                let side = div()
                    .w(px(COVER + 84.0 + pad))
                    .flex_none()
                    .h_full()
                    .relative()
                    .left(swipe)
                    .opacity(labels)
                    .child(self.side(pad, height, &frame));
                let right = crate::motion::lerp(110.0, 20.0, up_next.room(now));
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .opacity(shown)
                    .child(side)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .pr(px(right))
                            .relative()
                            .left(swipe)
                            .child(self.lyrics.clone().cached(StyleRefinement::default().size_full())),
                    )
                    .child(self.up_next_column(now, up_next))
            }
        };

        // Keep the moving picture opaque while the rest of the overlay fades.
        let screen = div()
            .absolute()
            .inset_0()
            .opacity(progress)
            .flex()
            .flex_col()
            .pt(self.safe_top)
            .font_family(frame.font.clone())
            .text_color(palette.text)
            .when(self.flight.reading.borrow().is_none(), |d| d.bg(crate::backdrop::reading_veil()))
            // Drawn with the screen, not on its own: it lights the cover where the
            // screen has just laid it out.
            .child(self.visual.clone())
            .child(self.cover_shadow(cover_now, now))
            .when_some(bars.zip(self.bars.clone()).filter(|_| !crate::power::still(cx)), |root, (area, bars)| {
                root.child(
                    div()
                        .absolute()
                        .left(area.left())
                        .top(area.top())
                        .w(area.size.width)
                        .h(area.size.height)
                        .opacity(shown * bars_alpha * labels)
                        .child(bars),
                )
            })
            // An outgoing layout can be taller than the new window during the fade.
            .child(content.overflow_hidden())
            .child(row)
            .children(swipe_region)
            // The screen covers the window's title strip: its top edge moves the window
            // as the strip does, up to the window buttons where the window draws them
            // (over them it would take their clicks). The header's links start below it.
            .child(
                drag_area()
                    .absolute()
                    .top_0()
                    .left_0()
                    .right(px(if buttons { shell::WINDOW_BUTTONS } else { 0.0 }))
                    .h(px(size::TITLE_BAR))
                    .block_mouse_except_scroll(),
            )
            .child(
                div()
                    .absolute()
                    // Under the window buttons, where the window draws them.
                    .right(px(if buttons { 20.0 } else { 40.0 }) + drawer_offset.unwrap_or_default())
                    .top(back_top)
                    .opacity(back_opacity)
                    .flex()
                    .items_center()
                    .gap(px(18.0))
                    .text_size(px(text::SMALL.size))
                    .text_color(palette.text_3)
                    .when(!self.note.is_empty(), |notes| notes.child(self.note_label.element(now)))
                    .when_some(self.like, |row, liked| {
                        row.child(playing_like_button("lyrics-like", liked, window, cx).block_mouse_except_scroll())
                    })
                    .child(
                        back.block_mouse_except_scroll()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .h(px(BACK_HEIGHT))
                            .px(px(6.0))
                            .rounded(px(theme::radius::KEY))
                            .cursor_pointer()
                            .bg(palette.white(0.1 * amount))
                            .text_color(crate::tint::mix(palette.text_3, palette.text, amount))
                            .active(move |style| style.bg(palette.white(0.16)))
                            .children(self.back_shortcut.clone().map(Kbd::new))
                            .child(tr("ui-back"))
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(LyricsScreenBack))),
                    ),
            );
        div()
            .key_context(Self::KEY_CONTEXT)
            .track_focus(&self.focus)
            .size_full()
            .relative()
            .child(screen)
            .child(self.cover_element(cover_now, now, cover_opacity))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn narrow_controls_leave_room_for_seeking_between_two_hour_labels() {
        for width in 320..=560 {
            let width = width as f32;
            let (left, right, gap) = transport_spacing(width);
            let controls = RowLayout::COMPACT.width() + 28.0;
            assert!(width - left - right - 4.0 * gap - controls - 2.0 * 48.0 >= 40.0);
        }
        assert_eq!(transport_spacing(560.0), (40.0, 40.0, 16.0));
        assert_eq!(transport_spacing(1200.0), (96.0, 40.0, 16.0));
    }

    fn upcoming(first: usize, count: usize) -> Vec<UpNextTrack> {
        (first..first + count)
            .map(|id| UpNextTrack { title: id.to_string().into(), detail: "Artist".into(), duration: "1:30".into() })
            .collect()
    }

    #[test]
    fn upcoming_tracks_stay_visible_during_skip_and_reversal() {
        let clock = Clock::new();
        let start = Time(0.0);
        for (count, skip) in [(2, 1), (5, 1), (8, 1), (12, 1), (4, 3), (8, 3), (9, 3), (12, 3), (16, 7)] {
            let mut list = UpNext::new();
            list.set(upcoming(0, count), start, &clock);
            let shared = list.tracks[skip].clone();
            assert!(list.set(upcoming(skip, count - skip), start, &clock));
            assert_eq!(list.offset.value(start), skip as f32);
            let half = start.after(Motion::SIDEBAR.seconds * 0.5);
            let locate = |list: &UpNext, now| {
                let row = list.rows.iter().find(|row| row.track.current().as_ref() == Some(&shared)).unwrap();
                assert!(!row.track.is_animating(now));
                row.index as f32 + list.offset.value(now)
            };
            assert_eq!(locate(&list, start), skip as f32);
            assert_eq!(locate(&list, half), skip as f32 * 0.5);
            assert!(!list.set(upcoming(skip, count - skip), half, &clock));
            list.set(upcoming(0, count), half, &clock);
            assert_eq!(locate(&list, half), skip as f32 * 0.5);
            assert_eq!(locate(&list, start.after(1.0)), skip as f32);
            assert_eq!(list.count.target(), count.min(UP_NEXT_ROWS) as f32);
        }
    }

    #[test]
    fn upcoming_tracks_never_blank_the_column_or_double_a_row_during_jumps() {
        let mut clock = Clock::new();
        let mut list = UpNext::new();
        let mut now = Time(0.0);
        list.set(upcoming(0, 8), now, &clock);
        for (first, count, frames) in [(3, 6, 31), (0, 8, 7), (20, 8, 31), (32, 1, 31), (40, 6, 31)] {
            list.set(upcoming(first, count), now, &clock);
            for _ in 0..frames {
                let offset = list.offset.value(now);
                let mut slots = Vec::new();
                for row in &mut list.rows {
                    if (0.0..list.count.value(now)).contains(&(row.index as f32 + offset)) {
                        assert!(!slots.contains(&row.index));
                        slots.push(row.index);
                        let shown = row.track.frame(now);
                        assert_eq!(shown.len(), 1);
                        assert!(shown[0].value.is_some());
                        assert_eq!(shown[0].opacity, 1.0);
                    }
                }
                assert!(!slots.is_empty());
                now = now.after(0.01);
            }
        }

        list.set(upcoming(43, 3), now, &clock);
        now = now.after(0.07);
        assert!(list.is_animating(now));
        clock.set_reduce_motion(true);
        list.set(upcoming(40, 6), now, &clock);
        assert!(!list.is_animating(now));
        assert_eq!(list.offset.value(now), 0.0);
        assert_eq!(list.count.value(now), 6.0);
        list.set(upcoming(60, 8), now, &clock);
        assert!(!list.is_animating(now));
        assert_eq!(list.rows.len(), 8);
        for (i, row) in list.rows.iter().enumerate() {
            assert_eq!(row.index, i as i32);
            assert_eq!(row.track.current().as_ref(), list.tracks.get(i));
        }
    }

    #[test]
    fn upcoming_tracks_bound_rapid_skips_and_respect_reduced_motion() {
        for reduced in [true, false] {
            let mut clock = Clock::new();
            clock.set_reduce_motion(reduced);
            let mut list = UpNext::new();
            for i in 0..100 {
                let now = Time(i as f64 / 1000.0);
                assert!(list.set(upcoming(i, UP_NEXT_ROWS), now, &clock));
                if reduced {
                    assert_eq!(list.offset.value(now), 0.0);
                }
                assert!(list.rows.len() <= 2 * UP_NEXT_ROWS);
                assert_eq!(
                    list.rows.iter().find(|row| row.index == 0).unwrap().track.current().as_ref(),
                    list.tracks.first()
                );
            }
            assert!(!list.is_animating(Time(1.0)));
        }
        assert_eq!(UpNext::step(&upcoming(0, 4), &upcoming(3, 5)), 0);
        assert_eq!(UpNext::step(&upcoming(0, 1), &[]), 0);
    }

    #[test]
    fn short_windows_keep_the_first_song_clear_of_back_and_transport() {
        for back in [58.0, 80.0] {
            for height in [380.0, 420.0, 540.0, 630.0, 900.0] {
                let space = NextSpace::new(height, back, UP_NEXT_ROWS as f32);
                assert!(space.top >= back + 12.0);
                assert!(space.fits(0, 10.0));
                let visible = (0..UP_NEXT_ROWS).take_while(|i| space.fits(*i, 10.0)).count();
                assert!(space.top + NEXT_HEADING + visible as f32 * (NEXT_GAP + NEXT_ROW) <= height - ROW_HEIGHT);
                if height == 420.0 {
                    assert_eq!(visible, 4);
                } else if height >= 630.0 {
                    assert_eq!(visible, UP_NEXT_ROWS);
                }
            }
        }
    }

    #[test]
    fn a_short_screen_shows_links_and_status_above_the_transport_at_every_width() {
        for width in [560. / 1.5, 560., 980., 1440.] {
            let queue = if centered_up_next(width) { UP_NEXT_WIDTH } else { 0. };
            for h in (280..960).step_by(2) {
                let height = h as f32;
                for links in [false, true] {
                    let shape = Shape::of(width, height, false, links);
                    let cover = cover_place(shape, width, height, queue);
                    let block = TrackSpace::new(shape, height, cover, links, true);
                    let mut text = block.title_line + block.gap + 44. + 28.;
                    if links {
                        text += block.link_gap + block.links;
                    }
                    if block.bars > 0. {
                        text += BARS_GAP + block.bars;
                    }
                    let bottom = height - ROW_HEIGHT;
                    assert!(cover.top() >= px(HEADER_TOP) && cover.bottom() <= px(bottom));
                    match shape {
                        Shape::Short => {
                            assert!(f32::from(cover.left() + cover.right()) + SHORT_GAP + 160. <= width - queue);
                            assert!(HEADER_TOP + text <= bottom);
                        }
                        Shape::Centered => assert!(f32::from(cover.bottom()) + 26. + text <= bottom + 0.01),
                        _ => panic!("missing lyrics must leave the track links visible"),
                    }
                }
            }
        }
    }

    #[test]
    fn wrapped_buttons_leave_at_least_one_sung_row_visible() {
        for h in 280..720 {
            let height = h as f32;
            let cover = cover_place(Shape::Stacked, 373., height, 0.);
            for spectrum in [false, true] {
                let block = TrackSpace::new(Shape::Stacked, height, cover, true, spectrum);
                let buttons = block.link_gap + block.links;
                let bars = if block.bars > 0. { 12. + block.bars } else { 0. };
                let header = block.title_line + block.gap + 44. + buttons + bars;
                assert!(block.links >= BUTTON_HEIGHT);
                assert_eq!((block.links - BUTTON_HEIGHT) % BUTTON_STEP, 0.);
                let lyrics = height - ROW_HEIGHT - HEADER_TOP - header.max(f32::from(cover.size.height)) - HEADER_BELOW;
                assert!(lyrics >= LyricsStyle::stacked().current.line - 0.01, "height {h} left {lyrics}");
            }
        }
    }

    #[test]
    fn reversing_a_glide_in_a_shorter_window_keeps_the_cover_clear_of_the_waveform() {
        let clock = Clock::new();
        let mut layout = Layout::new(Shape::Centered, false);
        let initial = layout.cover(Time(0.), 900., 900.);
        layout.change(Shape::Stacked, initial, Time(1.), &clock);
        let mid = Time(1.13);
        let small = layout.cover(mid, 373., 280.);
        assert!(small.bottom() <= px(280. - ROW_HEIGHT) && small.right() <= px(373.));
        layout.change(Shape::Short, small, mid, &clock);
        assert_eq!(layout.cover(mid, 373., 280.), small);
        assert_eq!(layout.cover(Time(2.), 373., 280.), cover_place(Shape::Short, 373., 280., 0.));
    }

    #[test]
    fn centered_spectrum_fits_with_or_without_the_queue() {
        for width in [600.0, 1440.0] {
            for queue in [0.0, UP_NEXT_WIDTH] {
                for height in [480.0, 720.0, 900.0, 1100.0] {
                    let cover = cover_place(Shape::Centered, width, height, queue);
                    let bars = centered_bars(height, f32::from(cover.bottom()), true).unwrap();
                    let bottom = f32::from(cover.bottom()) + CENTERED_TEXT + BARS_GAP + bars;
                    assert!(bottom <= height - ROW_HEIGHT);
                    assert!(cover.top() >= px(HEADER_TOP));
                }
            }
        }
        assert!(centered_bars(380.0, HEADER_TOP + HEADER_COVER.0, true).is_none());
    }

    #[test]
    fn spectrum_stays_between_the_album_and_the_controls() {
        for shape in [Shape::Wide, Shape::Centered, Shape::Stacked] {
            for height in [480.0, 900.0] {
                let cover = cover_place(shape, 1280.0, height, 0.0);
                let bottom = px(height - ROW_HEIGHT);
                let bars = spectrum_place(shape, cover, bottom);
                assert_eq!(bars.is_some(), shape == Shape::Wide && height == 900.0);
                if let Some(bars) = bars {
                    assert_eq!(bars.size.width, cover.size.width);
                    assert!(bars.top() > cover.bottom() + px(UNDER_COVER));
                    assert!(bars.bottom() < bottom);
                }
            }
        }
    }

    #[test]
    fn the_wide_cover_leaves_room_for_the_track_and_transport() {
        for height in [280., 300., 380.0, 420.0, 480.0, 520.0, 590.0, 900.0] {
            let place = cover_place(Shape::Wide, 1000.0, height, 0.0);
            let gap = if height < 300. { 16. } else { 20. };
            let text = UNDER_COVER - WIDE_TITLE_GAP + wide_title_gap(height);
            assert!(place.origin.y >= px(gap));
            assert!(place.bottom() + px(text + gap) <= px(height - ROW_HEIGHT));
        }
    }

    #[test]
    fn a_narrow_window_stacks_the_cover_above_the_lyrics() {
        assert!(is_stacked(600.0));
        assert!(is_stacked(STACK_BELOW - 1.0));
        assert!(!is_stacked(STACK_BELOW));
        // The header's cover fits the window: a share of its width, less when short.
        assert_eq!(header_cover(600.0, 900.0), 180.0);
        assert_eq!(header_cover(600.0, 420.0), 420.0 * 0.26);
        assert_eq!(header_cover(2000.0, 2000.0), HEADER_COVER.1);
        assert_eq!(header_cover(100.0, 100.0), HEADER_COVER.0);
        let header = cover_place(Shape::Stacked, 600.0, 900.0, 0.0);
        assert_eq!((f32::from(header.origin.y), f32::from(header.size.width)), (HEADER_TOP, 180.0));
        assert_eq!(f32::from(cover_place(Shape::Wide, 1400.0, 900.0, 0.0).size.width), COVER);
    }

    #[test]
    fn a_track_without_lyrics_has_its_cover_in_the_middle() {
        assert_eq!(Shape::of(1400.0, 900.0, false, false), Shape::Centered);
        assert_eq!(Shape::of(600.0, 900.0, false, false), Shape::Centered);
        assert_eq!(Shape::of(1400.0, 900.0, true, false), Shape::Wide);
        assert_eq!(Shape::of(600.0, 900.0, true, false), Shape::Stacked);
        // Centred in the room left of what plays next, as large as leaves room for
        // the track under it, and never larger than its cap.
        let place = cover_place(Shape::Centered, 1400.0, 900.0, 0.0);
        let side = f32::from(place.size.width);
        assert!((f32::from(place.origin.x) + side / 2.0 - 700.0).abs() < 0.01);
        assert!(f32::from(place.origin.y) + side + CENTERED_TEXT <= 900.0 - ROW_HEIGHT);
        let beside = cover_place(Shape::Centered, 1400.0, 900.0, UP_NEXT_WIDTH);
        assert!((f32::from(beside.origin.x) + side / 2.0 - (1400.0 - UP_NEXT_WIDTH) / 2.0).abs() < 0.01);
        assert_eq!(f32::from(cover_place(Shape::Centered, 3000.0, 2000.0, 0.0).size.width), CENTERED_COVER);
        // A narrow window: within its margins.
        let narrow = cover_place(Shape::Centered, 600.0, 900.0, 0.0);
        assert!(f32::from(narrow.size.width) <= 600.0 - 2.0 * 40.0);
    }

    #[test]
    fn the_cover_glides_from_where_it_stands() {
        let clock = Clock::new();
        let (width, height) = (900.0, 800.0);
        let place = |shape| cover_place(shape, width, height, 0.0);
        let mut layout = Layout::new(Shape::Wide, false);
        assert_eq!(layout.cover(Time(0.0), width, height), place(Shape::Wide), "shown at once");
        layout.change(Shape::Stacked, place(Shape::Wide), Time(1.0), &clock);
        // Half way: between the two places, the old texts gone, the new ones not yet in.
        let half = Time(1.0).after(GLIDE.seconds / 2.0);
        let between = layout.cover(half, width, height);
        assert!(between.size.width < place(Shape::Wide).size.width);
        assert!(between.size.width > place(Shape::Stacked).size.width);
        assert_eq!(layout.drawn(half), (Shape::Stacked, 0.0), "nothing drawn at the turn");
        assert_eq!(layout.drawn(Time(1.0).after(0.01)).0, Shape::Wide, "the old texts fade out first");
        assert_eq!(layout.cover(Time(3.0), width, height), place(Shape::Stacked));
        assert_eq!(layout.drawn(Time(3.0)), (Shape::Stacked, 1.0));
        // Changed again on the way (the next track has lyrics after all), it sets off
        // from where it is: no jump.
        let mut again = Layout::new(Shape::Wide, false);
        again.change(Shape::Centered, place(Shape::Wide), Time(1.0), &clock);
        let on_the_way = again.cover(half, width, height);
        again.change(Shape::Wide, on_the_way, half, &clock);
        assert_eq!(again.cover(half, width, height), on_the_way);
        // The texts were not drawn then: none fade out, the new ones wait for the cover.
        assert_eq!(again.drawn(half.after(0.01)).1, 0.0);
    }

    #[test]
    fn the_last_track_reclaims_the_column_after_the_list_fades() {
        let clock = Clock::new();
        let mut layout = Layout::new(Shape::Centered, true);
        layout.up_next.set(false, &clock);
        let start = clock.now();
        let x = |time| layout.cover(time, 1400.0, 900.0).origin.x;
        let initial = x(start);
        assert_eq!(initial, x(start.after(Motion::FADE.seconds / 2.0)));
        let during = start.after(Motion::FADE.seconds + Motion::SIDEBAR.seconds / 2.0);
        assert!(layout.is_animating(during));
        assert!(x(during) > initial && x(during) < x(start.after(1.0)));
        assert_eq!(x(start.after(1.0)), initial + px(UP_NEXT_WIDTH / 2.0));
        assert!(!layout.is_animating(start.after(1.0)));
    }

    #[test]
    fn returning_from_the_last_track_moves_only_when_motion_is_enabled() {
        for reduced in [false, true] {
            let mut clock = Clock::new();
            clock.set_reduce_motion(reduced);
            let mut layout = Layout::new(Shape::Centered, false);
            layout.up_next.set(true, &clock);
            let start = clock.now();
            let end = layout.cover(start.after(1.0), 1400.0, 900.0);
            let during = layout.cover(start.after(Motion::SIDEBAR.seconds / 2.0), 1400.0, 900.0);
            if reduced {
                assert_eq!(during, end);
            } else {
                assert!(during.origin.x > end.origin.x);
                assert!(during.origin.x < layout.cover(start, 1400.0, 900.0).origin.x);
            }
        }
    }

    #[test]
    fn upscaled_art_leaves_room_for_filtering_at_each_edge() {
        let inset = |w: u32, h: u32| {
            let image = crate::images::render_image(w, h, vec![255; (w * h * 4) as usize]).unwrap();
            artwork_inset(380., &image)
        };
        assert_eq!(inset(1, 1), None);
        assert_eq!(inset(32, 90), Some(px(8.)));
        assert_eq!(inset(90, 32), Some(px(8.)));
        assert_eq!(inset(512, 512), Some(px(3.)));
    }

    #[test]
    fn a_corner_fits_the_size_of_the_cover() {
        assert_eq!(cover_corner(COVER), 18.0);
        assert_eq!(cover_corner(100.0), 10.0);
    }
}
