//! The queue: the albums that will play, each with its tracks.
//!
//! Whole albums start folded unless they are playing. A click or Enter on
//! any album header toggles its tracks.
//!
//! The list is virtualized like the grid: block and row positions are sums of fixed
//! heights, and only what intersects the viewport becomes elements.

use std::{
    cell::Cell,
    collections::{HashMap, HashSet},
    ops::Range,
    rc::Rc,
    sync::Arc,
    time::Duration,
};

mod cover_window;
pub use cover_window::{QueueCover, QueueCoverProvider};
mod reflow;
mod reorder;
mod replacement;
mod visual;
pub use reorder::QueueMove;

use gpui::{
    AnyElement, App, Bounds, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, MouseButton,
    MouseUpEvent, Pixels, Point, RenderImage, Rgba, ScrollDelta, ScrollEvent, SharedString, Task, Window, div,
    prelude::*, px,
};
use honeyamp_i18n::tr;

use crate::{
    controls::{Button, HoverTint, hover_surface},
    fades::{ChangingLabel, Swap},
    icon::{Icon, icon},
    images::ImageStore,
    marquee::marquee_when,
    motion::{Clock, Motion, Spring, Time, Tween, follow_track},
    playing_bars::{self, PlayingBars},
    scrollbar,
    sized::sized,
    theme::{self, Frame, TextSize, Theme, radius, tabular, text},
    tint::{ColorFade, CoverColors, Palette, mix},
};

/// The row supplies the actual marker bounds and clip during prepaint. They
/// stay valid for as long as GPUI reuses that row's cached scene.
#[derive(Clone, Copy)]
struct Marker {
    bounds: Bounds<Pixels>,
    mask: gpui::ContentMask<Pixels>,
    color: Rgba,
}

/// Paint the moving item last. Hit testing scans the painted order in reverse.
fn paint_order(range: Range<usize>, lifted: impl Fn(usize) -> bool + Copy) -> impl Iterator<Item = usize> {
    range.clone().filter(move |&i| !lifted(i)).chain(range.filter(move |&i| lifted(i)))
}

/// Artwork for a service collection, independent of the first track's album.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CollectionArt {
    /// Liked tracks.
    Likes,
    /// Recently played tracks.
    History,
}

impl CollectionArt {
    fn colors(self, accent: Rgba, amount: f32) -> [Rgba; 3] {
        use crate::tint::Rgb;
        let (start, end, glow, shift) = match self {
            Self::Likes => (0xff9564, 0xc01855, 0xffc089, 49.),
            Self::History => (0x38cad1, 0x4334ac, 0x82eaff, 30.),
        };
        // Move along the hue wheel so yellow deepens to amber instead of muddy olive.
        let channel = |v: f32| (v * 255.).round() as u8;
        let (hue, saturation, _) = Rgb::new(channel(accent.r), channel(accent.g), channel(accent.b)).hsl();
        let shade = Rgb::from_hsl(hue - shift, saturation, 0.42).opaque();
        [
            mix(gpui::rgb(start), accent, amount),
            mix(gpui::rgb(end), shade, amount),
            mix(gpui::rgb(glow), accent, amount),
        ]
    }

    fn tile(self, accent: Rgba, amount: f32) -> gpui::Div {
        use gpui::{linear_color_stop, linear_gradient, rgb};

        let [start, end, glow] = self.colors(accent, amount);
        let glyph = match self {
            Self::Likes => crate::controls::heart_icon(true),
            Self::History => {
                let clock = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none"
                    stroke="white" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
                    <circle cx="12" cy="12" r="10"/><path d="M12 6v6l4 2"/></svg>"#;
                gpui::svg().data(clock.as_slice())
            }
        };
        div()
            .relative()
            .size(px(COVER))
            .flex_none()
            .rounded(px(radius::COVER_SMALL))
            .bg(linear_gradient(145., linear_color_stop(start, 0.), linear_color_stop(end, 1.)))
            .flex()
            .items_center()
            .justify_center()
            .child(div().absolute().size(px(16.)).rounded_full().shadow(theme::glow(glow, 16., 1.)))
            .child(glyph.size(px(28.)).text_color(rgb(0xffffff)))
    }
}

/// An album in the queue.
#[derive(Clone)]
pub struct QueueAlbum {
    /// A named playlist has no album links and shows cover art on each track.
    pub playlist: bool,
    /// Built-in collection artwork for the header only.
    pub collection: Option<CollectionArt>,
    /// No album artwork exists, as opposed to a thumbnail still loading.
    pub missing_cover: bool,
    /// Identifies this entry of the queue; events name the entry by it. An album
    /// queued twice needs two ids.
    pub id: u64,
    /// The album title.
    pub title: SharedString,
    /// The album artist.
    pub artist: SharedString,
    /// The small third line: date, genre, duration.
    pub detail: SharedString,
    /// The cover's colours, shown until the cover arrives.
    pub colors: CoverColors,
    /// The cover.
    pub cover: Option<Arc<RenderImage>>,
    /// The tracks in playing order.
    pub tracks: Vec<QueueTrack>,
    /// Whether a whole album or a playlist is queued: it is then folded to one
    /// row unless it plays or the user unfolds it.
    pub whole: bool,
}

/// A track of an album in the queue.
#[derive(Clone, Debug, PartialEq)]
pub struct QueueTrack {
    /// Whether to show the explicit content badge beside the title.
    pub explicit: bool,
    /// Disc number in the source release.
    pub disc: u16,
    /// Stable queue entry, distinct for every occurrence of the same song.
    pub id: u64,
    /// Position in the upcoming playback order, or None for current and past tracks.
    pub upcoming: Option<usize>,
    /// The track number as shown.
    pub number: SharedString,
    /// The title.
    pub title: SharedString,
    /// The second line of a playlist row.
    pub artist: Option<SharedString>,
    /// The duration as shown.
    pub duration: SharedString,
}

/// What a pointer menu acts on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueueMenuTarget {
    /// The queue as a whole.
    Panel,
    /// An album block, identified by its queue entry.
    Album(u64),
    /// One track in the queue.
    Track {
        /// The album's queue entry.
        entry: u64,
        /// Index of the track in the entry's tracks.
        track: usize,
    },
}

/// Destination of a link in an album header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueueLink {
    /// Album cover or title.
    Album,
    /// Album artist.
    Artist,
    /// Release year.
    Year,
    /// Playing track in a folded album, by row.
    Track(usize),
}

/// Keep the separator with the plain text so the year is the only link.
fn split_year(detail: &str) -> (Option<&str>, &str) {
    if let Some((year, _)) = detail.split_once(" · ")
        && year.parse::<u16>().is_ok()
    {
        (Some(year), &detail[year.len()..])
    } else {
        (None, detail)
    }
}

/// Actions and requests from the queue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueueEvent {
    /// Toggle a source track by its queue block and row.
    Like(u64, usize),
    /// Return from an empty queue to the library.
    BrowseLibrary,
    /// Follow an album header link.
    Link {
        /// The album's queue entry.
        entry: u64,
        /// What was clicked.
        link: QueueLink,
    },
    /// A track was clicked, or chosen with [`QueueView::activate_cursor`]: play it.
    TrackActivated {
        /// The [`QueueAlbum::id`] of the entry.
        entry: u64,
        /// Index of the track in the entry's tracks.
        track: usize,
    },
    /// What is under the cursor is to leave the queue ([`QueueView::remove_at_cursor`]).
    RemoveRequested {
        /// The [`QueueAlbum::id`] of the entry.
        entry: u64,
        /// Index of the track in the entry's tracks, or `None` for the whole entry
        /// (the cursor is on an album header).
        track: Option<usize>,
    },
    /// Open a pointer menu.
    ContextMenu {
        /// The scope of the menu.
        target: QueueMenuTarget,
        /// Where the pointer opened the menu, in window coordinates.
        position: Point<Pixels>,
    },
}

const HEADER: f32 = 46.0;
const PAD_X: f32 = 10.0;
const PAD_TOP: f32 = 4.0;
const PAD_BOTTOM: f32 = 12.0;
const BLOCK_GAP: f32 = 10.0;
const BLOCK_TOP: f32 = 10.0;
const BLOCK_BOTTOM: f32 = 4.0;
/// The album's cover and text, with the space below them.
const BLOCK_HEAD: f32 = 60.0;
/// A folded album: its cover and text, and the space around them.
const FOLDED: f32 = BLOCK_TOP + 52.0 + BLOCK_TOP;
const COVER: f32 = 52.0;
const ROW: f32 = 25.0;
const PLAYLIST_ROW: f32 = 46.0;

#[derive(Clone, Copy)]
struct RowFade {
    active: bool,
    tween: Tween,
}

impl RowFade {
    fn new(active: bool) -> Self {
        Self { active, tween: Tween::fixed(f32::from(active)) }
    }

    fn update(&mut self, active: bool, clock: &Clock, now: Time) -> f32 {
        if clock.reduce_motion() {
            *self = Self::new(active);
        } else if active != self.active {
            self.active = active;
            self.tween = clock.tween_at(now, self.tween.value(now), f32::from(active), Motion::PLAYING_ROW);
        }
        self.tween.value(now)
    }
}

/// A track's title, and its grey number and duration beside it.
const TRACK_TITLE: TextSize = TextSize { size: 12.5, line: 17.0 };
const TRACK_DIM: TextSize = TextSize { size: 11.5, line: 17.0 };
const WHEEL_LINE: f32 = 40.0;
/// How long an album the user unfolded stays unfolded after their attention left it,
/// in seconds.
const AUTO_FOLD: f32 = 30.0;
/// How long the pointer stays on an unfolded album before that counts as attention,
/// in seconds: less is the pointer passing by.
const HOVER_ATTENTION: f32 = 0.3;

/// Where blocks and rows are, from the track counts of the albums and which of them
/// are folded.
///
/// Each header is a cursor stop, followed by one stop per visible track.
#[derive(Clone, Debug, Default, PartialEq)]
struct Geometry {
    /// Top of each block, and one more entry for the end of the content.
    tops: Vec<f32>,
    /// Track rows shown per block: zero for a folded album.
    counts: Vec<usize>,
    folded: Vec<bool>,
    row_heights: Vec<f32>,
    /// (track index, display line) for each non-interactive disc heading.
    discs: Vec<Vec<(usize, usize)>>,
}

fn disc_lines(tracks: &[QueueTrack]) -> Vec<(usize, usize)> {
    let mut lines = Vec::new();
    for (i, pair) in tracks.windows(2).enumerate() {
        if pair[0].disc != pair[1].disc {
            if lines.is_empty() {
                lines.push((0, 0));
            }
            lines.push((i + 1, i + 1 + lines.len()));
        }
    }
    lines
}

/// A block of the queue for [`Geometry::new`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Block {
    tracks: usize,
    folded: bool,
}

impl Block {
    /// Keep a focused track visible when playback moves on or albums regroup.
    fn for_cursor(tracks: usize, closed: bool, pinned: bool, cursor: Option<usize>) -> Self {
        Self { tracks, folded: closed && !pinned && cursor.is_none() }
    }
}

impl Geometry {
    #[cfg(test)]
    fn new(blocks: Vec<Block>) -> Self {
        Self::with_rows(blocks, |_| ROW)
    }

    #[cfg(test)]
    fn with_rows(blocks: Vec<Block>, row_height: impl Fn(usize) -> f32) -> Self {
        Self::with_discs(blocks, row_height, |_| Vec::new())
    }

    fn with_discs(
        blocks: Vec<Block>,
        row_height: impl Fn(usize) -> f32,
        headings: impl Fn(usize) -> Vec<(usize, usize)>,
    ) -> Self {
        let discs: Vec<_> = (0..blocks.len()).map(headings).collect();
        let row_heights: Vec<_> = (0..blocks.len()).map(row_height).collect();
        let mut tops = Vec::with_capacity(blocks.len() + 1);
        let mut top = PAD_TOP;
        let counts: Vec<usize> = blocks.iter().map(|block| if block.folded { 0 } else { block.tracks }).collect();
        let folded: Vec<bool> = blocks.iter().map(|block| block.folded).collect();
        for (i, &count) in counts.iter().enumerate() {
            tops.push(top);
            top += Self::block_height(count + discs[i].len(), folded[i], row_heights[i]) + BLOCK_GAP;
        }
        tops.push(if counts.is_empty() { top } else { top - BLOCK_GAP + PAD_BOTTOM });
        Self { tops, counts, folded, row_heights, discs }
    }

    /// Stop zero is always the album header.
    fn track_of(stop: usize) -> Option<usize> {
        stop.checked_sub(1)
    }

    /// The visible stop for a cursor, using the head while its track is folded away.
    fn cursor_stop(&self, album: usize, track: Option<usize>) -> Option<usize> {
        let last = *self.counts.get(album)?;
        Some(track.map_or(0, |track| track.saturating_add(1).min(last)))
    }

    /// Resolve the track again because its album may have folded.
    fn anchored_scroll(&self, album: usize, track: Option<usize>, offset: f32, viewport: f32) -> Option<f32> {
        let stop = self.cursor_stop(album, track)?;
        Some((self.stop_top(album, stop) - offset).clamp(0.0, self.max_scroll(viewport)))
    }

    fn block_height(tracks: usize, folded: bool, height: f32) -> f32 {
        if folded { FOLDED } else { BLOCK_TOP + BLOCK_HEAD + tracks as f32 * height + BLOCK_BOTTOM }
    }

    fn height_of(&self, block: usize) -> f32 {
        Self::block_height(self.counts[block] + self.discs[block].len(), self.folded[block], self.row_heights[block])
    }

    fn total(&self) -> f32 {
        self.tops.last().copied().unwrap_or(0.0)
    }

    fn max_scroll(&self, viewport: f32) -> f32 {
        (self.total() - viewport).max(0.0)
    }

    /// Top of a stop in content coordinates: a track row, or the head of a block.
    fn stop_top(&self, album: usize, stop: usize) -> f32 {
        match Geometry::track_of(stop) {
            Some(track) => self.track_top(album, track),
            None => self.tops[album],
        }
    }

    fn cursor_shape(&self, album: usize, stop: usize) -> [f32; 4] {
        let y = self.stop_top(album, stop);
        if stop != 0 {
            [y, self.row_heights[album], 4.0, radius::ROW]
        } else if self.folded[album] {
            [y, FOLDED, 0.0, 14.0]
        } else {
            [y + BLOCK_TOP - 5.0, COVER + 10.0, 4.0, 10.0]
        }
    }

    /// Top of a track row in content coordinates.
    fn track_top(&self, album: usize, track: usize) -> f32 {
        self.tops[album] + self.row_offset(album, track)
    }

    // A heading takes one line but no track number. A click two tracks
    // away has the same distance as a single step across a disc boundary.
    fn follow_playing(
        &self,
        block: usize,
        from: usize,
        to: usize,
        highlight: &mut Spring,
        now: Time,
        clock: &Clock,
    ) -> Option<f32> {
        let target = self.track_top(block, to);
        if from.abs_diff(to) != 1 || highlight.target() != self.track_top(block, from) {
            highlight.snap(target);
            return None;
        }
        Some(follow_track(highlight, target, now, clock))
    }

    fn row_offset(&self, album: usize, track: usize) -> f32 {
        let headings = self.discs[album].partition_point(|&(row, _)| row <= track);
        BLOCK_TOP + BLOCK_HEAD + (track + headings) as f32 * self.row_heights[album]
    }

    /// A separator belongs to the following track for clipping and drops only.
    fn row_at(&self, album: usize, line: usize) -> usize {
        line - self.discs[album].partition_point(|&(_, at)| at < line)
    }

    fn rows_in(&self, album: usize, offset: f32, viewport: f32, count: usize) -> Range<usize> {
        let first = (offset / self.row_heights[album]).floor().max(0.0) as usize;
        let end = ((offset + viewport) / self.row_heights[album]).ceil().max(0.0) as usize;
        let last = end.checked_sub(1).map_or(0, |line| self.row_at(album, line) + 1);
        self.row_at(album, first).min(count)..last.min(count)
    }

    /// Height of a stop.
    fn stop_height(&self, album: usize, stop: usize) -> f32 {
        match Geometry::track_of(stop) {
            Some(_) => self.row_heights[album],
            None if self.folded[album] => FOLDED,
            None => BLOCK_TOP + COVER,
        }
    }

    /// The blocks that intersect the viewport.
    fn visible_blocks(&self, scroll: f32, viewport: f32) -> Range<usize> {
        let tops = &self.tops[..self.counts.len()];
        let mut first = tops.partition_point(|top| *top <= scroll).saturating_sub(1);
        if first < tops.len() && tops[first] + self.height_of(first) <= scroll {
            first += 1;
        }
        let end = tops.partition_point(|top| *top < scroll + viewport);
        first..end
    }

    /// The rows of a block that intersect the viewport.
    fn visible_rows(&self, album: usize, scroll: f32, viewport: f32) -> Range<usize> {
        if self.folded[album] {
            return 0..0;
        }
        self.rows_in(album, scroll - self.tops[album] - BLOCK_TOP - BLOCK_HEAD, viewport, self.counts[album])
    }

    fn stop_visible(&self, album: usize, stop: usize, scroll: f32, viewport: f32) -> bool {
        let top = self.stop_top(album, stop) - scroll;
        let height = self.stop_height(album, stop);
        // Ignore subpixel rounding. A stop taller than the viewport cannot
        // ever fit in full, so require some overlap instead.
        if viewport < height {
            top < viewport && top + height > 0.0
        } else {
            top >= -0.5 && top + height <= viewport + 0.5
        }
    }

    /// The scroll offset that brings a stop into view with a little room around it,
    /// or `None` if it is in view.
    fn scroll_to_reveal(&self, album: usize, stop: usize, scroll: f32, viewport: f32) -> Option<f32> {
        let top = self.stop_top(album, stop);
        let height = self.stop_height(album, stop);
        let margin = (2.0 * self.row_heights[album]).min(((viewport - height) / 2.0).max(0.0));
        let goal = if top - margin < scroll {
            // Disc headings and tall playlist rows can push even the second
            // track below a short viewport when aligned to the album header.
            let header = self.tops[album] - PAD_TOP;
            if stop < 3 && top + height <= header + viewport { header } else { top - margin }
        } else if top + height + margin > scroll + viewport {
            top + height + margin - viewport
        } else {
            return None;
        };
        Some(goal.clamp(0.0, self.max_scroll(viewport)))
    }

    /// The scroll offset a jump to a stop goes to (the playing track, `gq`): the stop
    /// in the middle of the view, as far as the list allows, unless it shows already
    /// with a few rows of room from either edge; `None` then.
    fn scroll_for_jump(&self, album: usize, stop: usize, scroll: f32, viewport: f32) -> Option<f32> {
        let top = self.stop_top(album, stop);
        let height = self.stop_height(album, stop);
        let zone = (3.0 * self.row_heights[album]).min(((viewport - height) / 2.0 - 1.0).max(0.0));
        if top - scroll >= zone && top + height - scroll <= viewport - zone {
            return None;
        }
        let goal = (top + height / 2.0 - viewport / 2.0).clamp(0.0, self.max_scroll(viewport));
        ((goal - scroll).abs() >= 0.5).then_some(goal)
    }

    /// Keep a previously visible row in sight without undoing a manual scroll.
    fn resized_scroll(&self, stop: Option<(usize, usize)>, scroll: f32, before: f32, after: f32) -> f32 {
        if let Some((album, stop)) = stop
            && after < before
            && self.stop_visible(album, stop, scroll, before)
            && !self.stop_visible(album, stop, scroll, after)
        {
            let height = self.stop_height(album, stop);
            let margin = self.row_heights[album].min(((after - height) / 2.0).max(0.0));
            let bottom = self.stop_top(album, stop) + height;
            return (bottom + margin - after).clamp(0.0, self.max_scroll(after));
        }
        scroll.clamp(0.0, self.max_scroll(after))
    }

    /// The stops of a block.
    fn stops(&self, album: usize) -> usize {
        1 + self.counts[album]
    }

    /// The place of a stop counted across all blocks.
    fn flat(&self, album: usize, track: usize) -> usize {
        (0..album).map(|block| self.stops(block)).sum::<usize>() + track.min(self.stops(album).saturating_sub(1))
    }

    /// The block and stop at a place counted across all blocks.
    fn unflat(&self, mut place: usize) -> Option<(usize, usize)> {
        for album in 0..self.counts.len() {
            let stops = self.stops(album);
            if place < stops {
                return Some((album, place));
            }
            place -= stops;
        }
        None
    }

    fn total_stops(&self) -> usize {
        (0..self.counts.len()).map(|block| self.stops(block)).sum()
    }

    fn move_target(&self, from: Option<(usize, usize)>, delta: isize) -> Option<(usize, usize)> {
        let place = match from {
            Some((album, stop)) => self.flat(album, stop).saturating_add_signed(delta),
            None if delta == isize::MAX => usize::MAX,
            None => 0,
        };
        self.landing(place)
    }

    /// Follow the stored row even when an automatic fold hides it. Only a
    /// wholesale replacement needs the old visible position as a fallback.
    fn relocate_cursor(
        &self,
        cursor: &mut Option<(u64, Option<usize>)>,
        block: usize,
        old: &[QueueAlbum],
        new: &[QueueAlbum],
    ) -> Option<usize> {
        let (_, row) = (*cursor)?;
        *cursor = visual::cursor_after_change(old, new, block, row);
        if cursor.is_some() {
            return None;
        }
        Some(self.flat(block, self.cursor_stop(block, row)?))
    }

    /// Where a cursor that was at `place` (counted across all blocks) lands when what
    /// it was on is gone: on what took its place, or on the last stop when it was at
    /// the end. `None` for a queue without stops.
    fn landing(&self, place: usize) -> Option<(usize, usize)> {
        self.unflat(place.min(self.total_stops().checked_sub(1)?))
    }
}

/// Interpolate all four edges and the corner together, including when a
/// header changes shape halfway through a keyboard move.
struct CursorRing {
    shape: [Spring; 4],
    shown: Tween,
}

impl CursorRing {
    fn new(shape: [f32; 4]) -> Self {
        Self { shape: shape.map(Spring::rest), shown: Tween::fixed(0.0) }
    }

    // The top on screen is the difference of these two springs. Start both
    // at the key event, even when several repeats arrive before the next paint.
    fn follow(&mut self, shape: [f32; 4], scroll: &mut Spring, goal: Option<f32>, clock: &Clock, now: Time) {
        self.update(shape, true, clock, now);
        if let Some(target) = goal.filter(|&y| y != scroll.target()) {
            clock.spring_to_at(now, scroll, target, Spring::RING);
        }
    }

    fn update(&mut self, shape: [f32; 4], visible: bool, clock: &Clock, now: Time) -> bool {
        if self.shown.target() != f32::from(visible) {
            let motion = if visible { Motion::POPUP_SHOW } else { Motion::POPUP_HIDE };
            self.shown = clock.tween_at(now, self.shown.value(now), f32::from(visible), motion);
        }
        let mut moving = !self.shown.done(now);
        for (spring, target) in self.shape.iter_mut().zip(shape) {
            if clock.reduce_motion() {
                spring.snap(target);
            } else if spring.target() != target {
                clock.spring_to_at(now, spring, target, Spring::RING);
            }
            moving |= spring.settle(now);
        }
        moving
    }
}

/// The queue view: a heading with the time left, and the albums below it.
pub struct QueueView {
    visual: visual::Visual,
    reorder: reorder::Reorder,
    reflow: Option<reflow::Reflow>,
    moving: Option<reflow::Moved>,
    last_move: Option<reflow::Moved>,
    cursor_ring: Option<CursorRing>,
    replacement: Tween,
    outgoing: Option<Box<QueueView>>,
    albums: Vec<QueueAlbum>,
    /// Block ids survive reordering. Resolve the cursor and playing marker without
    /// scanning the queue on every animation frame.
    positions: HashMap<u64, usize>,
    cover_provider: Option<QueueCoverProvider>,
    cover_window: Option<Range<usize>>,
    playlist_rows: Vec<(usize, usize, u64)>,
    likes: HashMap<u64, bool>,
    playlist_covers: HashMap<u64, Arc<RenderImage>>,
    playlist_headers: HashMap<u64, Arc<RenderImage>>,
    stations: HashSet<u64>,
    station_view: Option<gpui::AnyView>,
    portraits: HashMap<u64, Arc<RenderImage>>,
    covered: HashSet<usize>,
    /// The playing track as `(entry id, track)`.
    playing: Option<(u64, usize)>,
    remaining: SharedString,
    heading: ChangingLabel,
    mode: Swap<&'static str>,
    empty_shown: Tween,
    browse_shown: Tween,
    browse_shortcut: Option<SharedString>,
    showing_marks: bool,
    /// Albums queued whole that the user unfolded, with when they last had the user's
    /// attention (the pointer over them, a click, the cursor in them): each folds
    /// again by itself [`AUTO_FOLD`] after that.
    unfolded: HashMap<u64, Time>,
    /// Manual folds of blocks that would otherwise stay open.
    closed: HashSet<u64>,
    /// The album the pointer is over, and whether it has stayed there long enough
    /// ([`HOVER_ATTENTION`]) to count as attention.
    hovered: Option<(u64, bool)>,
    /// Marks the hovered album as attended once the pointer has stayed on it.
    hover_timer: Option<Task<()>>,
    /// The one timer that folds the albums whose time is up, set for the earliest.
    fold_timer: Option<(Time, Task<()>)>,
    geometry: Geometry,
    scroll: Spring,
    viewport: f32,
    menu_anchor: Point<Pixels>,
    focus: FocusHandle,
    keyboard_focus: bool,
    /// The album entry and track under the keyboard cursor, with no track at its head.
    /// A track survives automatic folds while keyboard focus is elsewhere.
    cursor: Option<(u64, Option<usize>)>,
    /// The top of the playing track's highlight in content coordinates: it glides
    /// to the next track instead of jumping.
    highlight: Spring,
    crossfade: bool,
    /// The marker of the playing track: the music moves it only while it is on screen.
    bars: PlayingBars,
    marker: Option<Rc<Cell<Option<Marker>>>>,
    /// The playing entry and its marker colour.
    playing_accent: Option<Rgba>,
    marker_color: Option<(u64, ColorFade)>,
}

impl EventEmitter<QueueEvent> for QueueView {}

impl Focusable for QueueView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl QueueView {
    /// Place the keyboard menu just below the current row.
    pub fn menu_anchor(&self) -> Point<Pixels> {
        self.menu_anchor
    }

    /// An empty queue.
    pub fn new(cx: &mut Context<Self>) -> Self {
        cx.observe_global::<Theme>(|_, cx| cx.notify()).detach();
        // Music starting or stopping moves the marker of the playing track.
        crate::spectrum::observe(cx);
        Self::empty(cx.focus_handle())
    }

    fn empty(focus: FocusHandle) -> Self {
        Self {
            visual: visual::Visual::default(),
            reorder: reorder::Reorder::default(),
            reflow: None,
            moving: None,
            last_move: None,
            cursor_ring: None,
            replacement: Tween::fixed(1.0),
            outgoing: None,
            albums: Vec::new(),
            positions: HashMap::new(),
            cover_provider: None,
            cover_window: None,
            playlist_rows: Vec::new(),
            likes: HashMap::new(),
            playlist_covers: HashMap::new(),
            playlist_headers: HashMap::new(),
            stations: HashSet::new(),
            station_view: None,
            portraits: HashMap::new(),
            covered: Default::default(),
            playing: None,
            remaining: SharedString::default(),
            heading: ChangingLabel::default(),
            mode: Swap::new(""),
            empty_shown: Tween::fixed(0.0),
            browse_shown: Tween::fixed(0.0),
            browse_shortcut: None,
            showing_marks: false,
            unfolded: HashMap::new(),
            closed: HashSet::new(),
            hovered: None,
            hover_timer: None,
            fold_timer: None,
            geometry: Geometry::default(),
            scroll: Spring::rest(0.0),
            viewport: 0.0,
            menu_anchor: Point::default(),
            focus,
            keyboard_focus: false,
            cursor: None,
            highlight: Spring::rest(0.0),
            crossfade: false,
            bars: PlayingBars::default(),
            marker: None,
            playing_accent: None,
            marker_color: None,
        }
    }

    /// Install this beside the cached queue in the shell. A spectrum tick
    /// then repaints three bars without laying out the queue's text again.
    pub fn marker_overlay(&mut self) -> impl Fn() -> AnyElement + use<> {
        let slot = Rc::new(Cell::new(None::<Marker>));
        self.marker = Some(slot.clone());
        let bars = Rc::new(PlayingBars::default());
        move || {
            let bars = bars.clone();
            let slot = slot.clone();
            gpui::canvas(
                move |_, window, cx| {
                    let Marker { bounds, mask, color } = slot.get()?;
                    let bars = bars.heights(window, cx);
                    let mut element = playing_bars::marker(bars, 12.0, color).into_any_element();
                    window.with_content_mask(Some(mask), |window| {
                        element.prepaint_as_root(bounds.origin, bounds.size.into(), window, cx);
                    });
                    Some((element, mask))
                },
                |_, marker, window, cx| {
                    if let Some((mut element, mask)) = marker {
                        window.with_content_mask(Some(mask), |window| element.paint(window, cx));
                    }
                },
            )
            .absolute()
            .size_full()
            .into_any_element()
        }
    }

    /// Whether the last frame showed the marker of the playing track.
    pub fn shows_playing_marker(&self) -> bool {
        self.bars.is_drawn() || self.marker.as_ref().is_some_and(|slot| slot.get().is_some())
    }

    /// Whether the album at `index` starts folded: it is queued whole and does not play.
    fn starts_folded(&self, index: usize) -> bool {
        let album = &self.albums[index];
        album.whole && self.playing.is_none_or(|(entry, _)| entry != album.id)
    }

    fn relayout(&mut self, cx: &mut Context<Self>) {
        let selection = self.cursor.filter(|_| self.keyboard_focus);
        let blocks = (0..self.albums.len())
            .map(|index| {
                let album = &self.albums[index];
                let cursor = selection.filter(|(entry, _)| *entry == album.id).and_then(|(_, track)| track);
                let automatic = self.starts_folded(index);
                let closed = if automatic {
                    // Once playback leaves a whole album, return to automatic
                    // folding so its next play starts with the tracks visible.
                    self.closed.remove(&album.id);
                    !self.unfolded.contains_key(&album.id)
                } else {
                    self.closed.contains(&album.id)
                };
                let pinned = self.visual.pins(index);
                let block = Block::for_cursor(album.tracks.len(), closed, pinned, cursor);
                if closed && !block.folded {
                    self.closed.remove(&album.id);
                    if automatic && !pinned {
                        self.unfolded.insert(album.id, Clock::global(cx).now());
                    }
                }
                block
            })
            .collect();
        self.geometry = Geometry::with_discs(
            blocks,
            |i| if self.albums[i].playlist { PLAYLIST_ROW } else { ROW },
            |i| if self.albums[i].playlist { Vec::new() } else { disc_lines(&self.albums[i].tracks) },
        );
        if let Some(flow) = &mut self.reflow {
            flow.measure(&self.albums, &self.geometry, Clock::global(cx));
        }
        self.cursor = self.cursor.and_then(|(entry, track)| {
            let album = self.position_of(entry)?;
            let count = self.albums[album].tracks.len();
            let track = track.and_then(|track| count.checked_sub(1).map(|last| track.min(last)));
            (self.geometry.stops(album) > 0).then_some((entry, track))
        });
    }

    /// Follow the same occurrence through moves and regrouping. When it
    /// disappears, prefer the next surviving occurrence in the old queue.
    /// Apply the playing position with the new blocks. Laying them out with
    /// the previous entry first would briefly fold the playing album.
    /// A hidden panel discards the old list immediately.
    pub fn set_queue(
        &mut self,
        albums: Vec<QueueAlbum>,
        playing: Option<(u64, usize)>,
        visible: bool,
        cx: &mut Context<Self>,
    ) {
        let changed = !replacement::same_order(&self.albums, &albums);
        let playing_changed = self.playing != playing;
        let entry_changed = self.playing.map(|p| p.0) != playing.map(|p| p.0);
        let anchor = if playing_changed && !changed && self.keyboard_focus && self.cursor.is_some() {
            self.anchor()
        } else {
            None
        };
        // A new queue snapshot can change artwork without moving a single
        // entry, for example after signing in to another account. Ask for the
        // visible rows again before painting a previous session's thumbnails.
        if changed || !self.playlist_covers.is_empty() || !self.portraits.is_empty() {
            self.cover_window = None;
        }
        if !visible {
            self.finish_replacement();
        }
        let replaced = changed && self.replaced_by(&albums);
        let mut resumed = false;
        let mut place = None;
        if changed {
            if replaced {
                place = self.cursor_stop().map(|(block, stop)| self.geometry.flat(block, stop));
                resumed = self.begin_replacement(&albums, playing, visible, Clock::global(cx));
            } else {
                self.capture(cx);
                self.visual.relocate(&self.albums, &albums);
            }
            self.playlist_rows.clear();
            self.playlist_covers.clear();
            self.portraits.clear();
            self.match_blocks(&albums);
            self.cancel_drag(cx);
            self.reorder.begin_frame(self.reorder.scroll);
        } else if entry_changed && self.reflow.is_none() {
            self.capture(cx);
        }
        self.covered.clear();
        for (index, album) in albums.iter().enumerate() {
            if let Some(cover) = &album.cover {
                self.covered.insert(index);
                ImageStore::track(cx, cover);
            }
        }
        if changed && let Some(block) = self.cursor.and_then(|(entry, _)| self.position_of(entry)) {
            place = self.geometry.relocate_cursor(&mut self.cursor, block, &self.albums, &albums);
        }
        // Cursor relocation above still needs the old positions.
        if changed {
            self.positions = albums.iter().enumerate().map(|(index, album)| (album.id, index)).collect();
            self.closed.retain(|id| self.positions.contains_key(id));
            self.unfolded.retain(|id, _| self.positions.contains_key(id));
        }
        if entry_changed {
            self.playing_accent = None;
        }
        let previous =
            self.playing.filter(|_| !changed && !entry_changed && self.reflow.is_none()).map(|(_, track)| track);
        self.playing = playing;
        self.albums = albums;
        self.relayout(cx);
        if self.cursor.is_none()
            && let Some((album, stop)) = place.and_then(|place| self.geometry.landing(place))
        {
            self.set_cursor(album, stop);
        }
        if replaced && !resumed {
            let focus = self.cursor_stop().filter(|_| self.keyboard_focus).or_else(|| self.playing_stop());
            if let Some((block, stop)) = focus
                && let Some(y) = self.geometry.scroll_to_reveal(block, stop, self.scroll.target(), self.viewport)
            {
                self.scroll.snap(y);
            }
        }
        if changed {
            self.reorder.reveal = !resumed;
        }
        if playing_changed {
            self.schedule_fold(cx);
            let browsing = self.keyboard_focus && self.cursor.is_some();
            self.follow_playback(previous, !resumed && !browsing, cx);
            if anchor.is_some() {
                self.restore_anchor(anchor);
            }
        }
        cx.notify();
    }

    /// The active binding for returning to the library from an empty queue.
    pub fn set_browse_shortcut(&mut self, shortcut: Option<SharedString>, cx: &mut Context<Self>) {
        if self.browse_shortcut != shortcut {
            self.browse_shortcut = shortcut;
            cx.notify();
        }
    }

    /// Whether the queue holds no tracks.
    pub fn is_empty(&self) -> bool {
        self.albums.iter().all(|album| album.tracks.is_empty())
    }

    /// Keep a keyboard selection in view while browsing. On leaving the queue,
    /// follow the playing track again.
    pub fn set_keyboard_focus(&mut self, focused: bool, cx: &mut Context<Self>) {
        if !focused {
            self.clear_visual(cx);
        }
        if self.keyboard_focus == focused {
            return;
        }
        self.keyboard_focus = focused;
        if let Some((entry, _)) = self.cursor {
            self.attend(entry, cx);
        }
        self.relayout(cx);
        let target = if focused { self.cursor_stop() } else { self.playing_stop() };
        if let Some((album, stop)) = target {
            self.reveal(album, stop, cx);
        }
        cx.notify();
    }

    /// The entry under the keyboard cursor and the track there, `None` on the head
    /// of an album that folds. The cursor shows while the queue has the keyboard.
    pub fn cursor(&self) -> Option<(u64, Option<usize>)> {
        let (album, stop) = self.cursor_stop()?;
        Some((self.albums[album].id, Geometry::track_of(stop)))
    }

    fn cursor_stop(&self) -> Option<(usize, usize)> {
        let (entry, track) = self.cursor?;
        let album = self.position_of(entry)?;
        Some((album, self.geometry.cursor_stop(album, track)?))
    }

    fn set_cursor(&mut self, album: usize, stop: usize) {
        self.visual.clear_pointer_mark();
        self.cursor = Some((self.albums[album].id, Geometry::track_of(stop)));
    }

    /// The playing track or its folded header, as `(block, stop)`.
    fn playing_stop(&self) -> Option<(usize, usize)> {
        let (entry, track) = self.playing?;
        let album = self.position_of(entry)?;
        Some((album, self.geometry.cursor_stop(album, Some(track))?))
    }

    // Start both springs at the same time. At the edge the rows travel
    // under a stationary highlight, even if a new skip interrupts this one.
    fn follow_playback(&mut self, previous: Option<usize>, reveal: bool, cx: &App) {
        let Some((block, stop)) = self.playing_stop() else { return };
        let clock = Clock::global(cx);
        let now = clock.now();
        let mut stiffness = Spring::SCROLL;
        self.crossfade = false;
        if let Some(to) = Geometry::track_of(stop) {
            if let Some(from) = previous {
                let step = self.geometry.follow_playing(block, from, to, &mut self.highlight, now, clock);
                self.crossfade = step.is_none();
                stiffness = step.unwrap_or(Spring::SCROLL);
            } else {
                self.highlight.snap(self.geometry.track_top(block, to));
            }
        }
        if reveal
            && self.viewport > 0.0
            && let Some(goal) = self.geometry.scroll_to_reveal(block, stop, self.scroll.target(), self.viewport)
        {
            clock.spring_to_at(now, &mut self.scroll, goal, stiffness);
        }
    }

    /// Moves the cursor by `delta` stops across the albums (negative: up), stopping
    /// at the first and the last, and scrolls it into view. The first move starts
    /// from the playing track.
    pub fn move_cursor(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.extend_visual(delta, cx) {
            return;
        }
        let from = self.cursor_stop().or_else(|| self.playing_stop());
        let Some((album, stop)) = self.geometry.move_target(from, delta) else { return };
        self.focus_stop(album, stop, cx);
    }

    fn focus_stop(&mut self, album: usize, stop: usize, cx: &mut Context<Self>) {
        let left = self.cursor.map(|(entry, _)| entry).filter(|entry| *entry != self.albums[album].id);
        self.set_cursor(album, stop);
        // An unfolded album the cursor leaves has its time to fold counted from now.
        if let Some(entry) = left {
            self.attend(entry, cx);
        }
        let goal = (self.viewport > 0.0)
            .then(|| self.geometry.scroll_to_reveal(album, stop, self.scroll.target(), self.viewport))
            .flatten();
        self.follow_cursor(album, stop, goal, cx);
        cx.notify();
    }

    fn follow_cursor(&mut self, album: usize, stop: usize, goal: Option<f32>, cx: &App) {
        let clock = Clock::global(cx);
        let shape = self.geometry.cursor_shape(album, stop);
        if let Some(ring) = &mut self.cursor_ring
            && self.keyboard_focus
        {
            ring.follow(shape, &mut self.scroll, goal, clock, clock.now());
        } else if let Some(target) = goal {
            clock.spring_to(&mut self.scroll, target, Spring::SCROLL);
        }
    }

    /// Scroll to the playing track or its folded header and put the cursor there.
    pub fn cursor_to_playing(&mut self, cx: &mut Context<Self>) {
        self.clear_visual(cx);
        let Some((album, stop)) = self.playing_stop() else { return };
        self.set_cursor(album, stop);
        // A jump: the playing track goes to the middle, not to an edge.
        let goal = (self.viewport > 0.0)
            .then(|| self.geometry.scroll_for_jump(album, stop, self.scroll.target(), self.viewport))
            .flatten();
        self.follow_cursor(album, stop, goal, cx);
        cx.notify();
    }

    /// Notes that an unfolded album had the user's attention now, and sets the timer
    /// that folds albums again for the earliest of them.
    fn attend(&mut self, entry: u64, cx: &mut Context<Self>) {
        let now = Clock::global(cx).now();
        if let Some(seen) = self.unfolded.get_mut(&entry) {
            *seen = now;
        }
        self.schedule_fold(cx);
    }

    /// Whether an unfolded album may fold by itself now: it does not play, and the
    /// cursor is not on it. The pointer resting on it does not keep it open: a hover
    /// only starts its time again ([`QueueView::on_block_hover`]).
    fn may_fold(&self, entry: u64) -> bool {
        self.playing.is_none_or(|(playing, _)| playing != entry)
            && (!self.keyboard_focus || self.cursor.is_none_or(|(cursor, _)| cursor != entry))
    }

    /// The pointer entered or left the block of an album. Once it has stayed on an
    /// unfolded album for [`HOVER_ATTENTION`], the album's time to fold starts again,
    /// and starts once more when the pointer leaves; passing over it changes nothing.
    fn on_block_hover(&mut self, entry: u64, hovered: bool, cx: &mut Context<Self>) {
        let _work = crate::debug::ui_work(cx, "input: queue hover");
        if hovered {
            if self.hovered.is_some_and(|(current, _)| current == entry) {
                return;
            }
            self.hovered = Some((entry, false));
            let clock = Clock::global(cx);
            let wait = Duration::from_secs_f32(HOVER_ATTENTION * clock.time_scale());
            self.hover_timer = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(wait).await;
                this.update(cx, |this, cx| {
                    let _work = crate::debug::ui_work(cx, "timer: queue hover");
                    if let Some((current, attended)) = &mut this.hovered
                        && *current == entry
                    {
                        *attended = true;
                        this.attend(entry, cx);
                    }
                })
                .ok();
            }));
        } else if let Some((current, attended)) = self.hovered
            && current == entry
        {
            self.hovered = None;
            self.hover_timer = None;
            if attended {
                self.attend(entry, cx);
            }
        }
    }

    /// Sets the one timer for the earliest unfolded album that may fold; none when no
    /// album waits. Nothing runs meanwhile.
    fn schedule_fold(&mut self, cx: &mut Context<Self>) {
        let due = self
            .unfolded
            .iter()
            .filter(|(entry, _)| self.may_fold(**entry))
            .map(|(_, seen)| seen.after(AUTO_FOLD))
            .min_by(|a, b| a.0.total_cmp(&b.0));
        let Some(due) = due else {
            self.fold_timer = None;
            return;
        };
        if self.fold_timer.as_ref().is_some_and(|(at, _)| at.0 <= due.0 + 0.01) {
            return;
        }
        let clock = Clock::global(cx);
        let wait = Duration::from_secs_f32((due.since(clock.now()) * clock.time_scale()).max(0.0) + 0.02);
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(wait).await;
            this.update(cx, |this, cx| {
                let _work = crate::debug::ui_work(cx, "timer: queue fold");
                this.fold_timer = None;
                this.fold_expired(cx);
            })
            .ok();
        });
        self.fold_timer = Some((due, task));
    }

    /// Folds the unfolded albums whose time is up, keeping what the cursor or the
    /// playing track is on where it is on screen.
    fn fold_expired(&mut self, cx: &mut Context<Self>) {
        let now = Clock::global(cx).now();
        let expired: Vec<u64> = self
            .unfolded
            .iter()
            .filter(|(entry, seen)| self.may_fold(**entry) && now.since(**seen) >= AUTO_FOLD - 0.05)
            .map(|(entry, _)| *entry)
            .collect();
        if !expired.is_empty() {
            let anchor = self.anchor();
            self.capture(cx);
            for entry in &expired {
                self.unfolded.remove(entry);
            }
            self.relayout(cx);
            self.restore_anchor(anchor);
            cx.notify();
        }
        self.schedule_fold(cx);
    }

    /// What should stay put on screen when blocks above it change height: the stop
    /// under the cursor, or the playing track, with its distance from the top of the
    /// view.
    fn anchor(&self) -> Option<(u64, Option<usize>, f32)> {
        let (album, stop) = self.cursor_stop().filter(|_| self.keyboard_focus).or_else(|| self.playing_stop())?;
        let offset = self.geometry.stop_top(album, stop) - self.scroll.target();
        Some((self.albums[album].id, Geometry::track_of(stop), offset))
    }

    /// Scrolls so that the anchored stop is where it was on screen.
    fn restore_anchor(&mut self, anchor: Option<(u64, Option<usize>, f32)>) {
        let Some((entry, track, offset)) = anchor else { return };
        let Some(album) = self.position_of(entry) else { return };
        let Some(goal) = self.geometry.anchored_scroll(album, track, offset, self.viewport) else { return };
        if goal == self.scroll.target() {
            return;
        }
        // The scroll moves by what the blocks above changed, at once: nothing that
        // stays on screen moves.
        if let Some(flow) = &mut self.reflow {
            flow.shift_origin(goal - self.scroll.target());
        }
        self.scroll = Spring::rest(goal);
    }

    fn reveal(&mut self, album: usize, track: usize, cx: &mut Context<Self>) {
        if self.viewport > 0.0
            && let Some(goal) = self.geometry.scroll_to_reveal(album, track, self.scroll.target(), self.viewport)
        {
            Clock::global(cx).spring_to(&mut self.scroll, goal, Spring::SCROLL);
        }
    }

    /// Half the track rows that fit the view: how far a half-page moves the cursor.
    pub fn half_page(&self) -> isize {
        let height = self.cursor_stop().map_or(ROW, |(block, _)| self.geometry.row_heights[block]);
        ((self.viewport / height / 2.0).floor() as isize).max(1)
    }

    /// If scrolling hid the keyboard target, show it before acting on it.
    /// Use the destination so quick keyboard moves can still be followed by Enter.
    pub fn reveal_hidden_cursor(&mut self, cx: &mut Context<Self>) -> bool {
        let Some((album, stop)) = self.cursor_stop() else { return false };
        if self.viewport <= 0.0 || self.geometry.stop_visible(album, stop, self.scroll.target(), self.viewport) {
            return false;
        }
        let goal = self.geometry.scroll_for_jump(album, stop, self.scroll.target(), self.viewport);
        if let Some(goal) = goal {
            Clock::global(cx).spring_to(&mut self.scroll, goal, Spring::SCROLL);
            cx.notify();
        }
        goal.is_some()
    }

    /// Plays the track under the cursor ([`QueueEvent::TrackActivated`]), or folds or
    /// unfolds the album whose head it is on.
    pub fn activate_cursor(&mut self, cx: &mut Context<Self>) {
        match self.cursor() {
            Some((entry, Some(track))) => cx.emit(QueueEvent::TrackActivated { entry, track }),
            Some((entry, None)) => self.toggle_fold(entry, cx),
            None if self.is_empty() => cx.emit(QueueEvent::BrowseLibrary),
            None => {}
        }
    }

    /// Fold the cursor's album without reopening an already folded block.
    pub fn fold_cursor(&mut self, cx: &mut Context<Self>) {
        if let Some((album, _)) = self.cursor_stop()
            && !self.geometry.folded[album]
        {
            self.toggle_fold(self.albums[album].id, cx);
        }
    }

    /// Show or hide the tracks under this header.
    pub fn toggle_fold(&mut self, entry: u64, cx: &mut Context<Self>) {
        let Some(album) = self.position_of(entry) else { return };
        if self.visual.pins(album) {
            return;
        }
        self.capture(cx);
        if self.geometry.folded[album] {
            self.closed.remove(&entry);
            if self.albums[album].whole {
                self.unfolded.insert(entry, Clock::global(cx).now());
            }
        } else {
            self.unfolded.remove(&entry);
            if !self.starts_folded(album) {
                self.closed.insert(entry);
            }
        }
        // A manual fold or unfold acts on the header. Keep the keyboard there
        // if it was in this block, so it cannot act on a hidden old track.
        if self.cursor.is_some_and(|(cursor, _)| cursor == entry) {
            self.cursor = Some((entry, None));
        }
        self.relayout(cx);
        self.schedule_fold(cx);
        self.reveal(album, 0, cx);
        cx.notify();
    }

    /// The album, and whether it is open if its header can fold.
    pub fn menu_album(&self, entry: u64) -> Option<(&QueueAlbum, Option<bool>)> {
        let index = self.position_of(entry)?;
        Some((&self.albums[index], (!self.visual.pins(index)).then(|| !self.geometry.folded[index])))
    }

    /// Asks for what is under the cursor to leave the queue
    /// ([`QueueEvent::RemoveRequested`]): the track, or the whole album on its head.
    pub fn remove_at_cursor(&mut self, cx: &mut Context<Self>) {
        let Some((entry, track)) = self.cursor() else { return };
        cx.emit(QueueEvent::RemoveRequested { entry, track });
    }

    /// Round station headers and mount the live artwork on the visible current station.
    pub fn set_stations(&mut self, ids: HashSet<u64>, view: Option<gpui::AnyView>, cx: &mut Context<Self>) {
        self.stations = ids;
        self.station_view = view;
        cx.notify();
    }

    /// Device snapshots reuse entry IDs even when the tracks at those positions change.
    pub fn refresh_device_covers(&mut self, header: Option<(u64, Arc<RenderImage>)>, cx: &mut Context<Self>) {
        self.cover_window = None;
        self.set_playlist_headers(header.into_iter().collect(), cx);
    }

    /// Header artwork is separate because the first track shares the block's ID.
    pub fn set_playlist_headers(&mut self, headers: HashMap<u64, Arc<RenderImage>>, cx: &mut Context<Self>) {
        if self.playlist_headers.is_empty() && headers.is_empty() {
            return;
        }
        for image in headers.values() {
            ImageStore::track(cx, image);
        }
        self.playlist_headers = headers;
        cx.notify();
    }

    /// A track without a supported action has no heart.
    pub fn track_like(&self, block: u64, row: usize) -> Option<bool> {
        let track = self.menu_album(block)?.0.tracks.get(row)?;
        self.likes.get(&track.id).copied()
    }

    /// Set available actions by queue entry, independent of the current selection.
    pub fn set_likes(&mut self, likes: HashMap<u64, bool>, cx: &mut Context<Self>) {
        if self.likes != likes {
            self.likes = likes;
            cx.notify();
        }
    }

    /// Sets the cover of the entry with this id.
    pub fn set_cover(&mut self, entry: u64, cover: Arc<RenderImage>, cx: &mut Context<Self>) {
        // Most asynchronous deliveries target a known, small window even
        // when the queue contains thousands of blocks.
        let row = self.playlist_rows.iter().find(|&&(_, _, id)| id == entry).map(|row| row.0);
        let nearby = self.cover_window.clone().and_then(|mut range| range.find(|&i| self.albums[i].id == entry));
        if let Some(index) = row.or(nearby).or_else(|| self.position_of(entry)) {
            self.apply_cover(QueueCover { index, entry, image: cover, portrait: false }, cx);
            cx.notify();
        }
    }

    /// Delivers artwork for a visible artist block.
    pub fn set_portrait(&mut self, entry: u64, image: Arc<RenderImage>, cx: &mut Context<Self>) {
        if let Some(index) = self.position_of(entry) {
            self.apply_cover(QueueCover { index, entry, image, portrait: true }, cx);
            cx.notify();
        }
    }

    fn position_of(&self, entry: u64) -> Option<usize> {
        self.positions.get(&entry).copied()
    }

    /// Gives the marker the playing album's cover colours, including refinements
    /// as its artwork finishes loading.
    pub fn set_playing_colors(&mut self, colors: Option<CoverColors>, cx: &mut Context<Self>) {
        let accent = colors.map(|colors| Palette::tinted(colors).accent);
        if self.playing_accent != accent {
            self.playing_accent = accent;
            cx.notify();
        }
    }

    /// Fade the play order separately so the clock never pulses with it.
    pub fn set_mode(&mut self, mode: &'static str, cx: &mut Context<Self>) {
        if *self.mode.current() != mode {
            self.mode.set(mode, PartialEq::eq, Clock::global(cx));
            cx.notify();
        }
    }

    /// Sets the text at the right of the heading, such as `59:19 left`.
    pub fn set_remaining(&mut self, remaining: impl Into<SharedString>, cx: &mut Context<Self>) {
        let remaining = remaining.into();
        if self.remaining != remaining {
            self.remaining = remaining;
            crate::power::notify_playback(cx);
        }
    }

    fn on_scroll(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let _work = crate::debug::ui_work(cx, "input: queue scroll");
        self.reorder.selection_press = None;
        let clock = Clock::global(cx);
        let max = self.geometry.max_scroll(self.viewport);
        match event.delta {
            ScrollDelta::Pixels(delta) => {
                let goal = (self.scroll.value(clock.now()) - f32::from(delta.y)).clamp(0.0, max);
                self.scroll = Spring::rest(goal);
            }
            ScrollDelta::Lines(delta) => {
                let goal = (self.scroll.target() - delta.y * WHEEL_LINE).clamp(0.0, max);
                clock.spring_to(&mut self.scroll, goal, Spring::SCROLL);
            }
        }
        cx.notify();
    }

    fn open_menu(target: QueueMenuTarget) -> impl Fn(&mut Self, &MouseUpEvent, &mut Window, &mut Context<Self>) {
        move |this, event, window, cx| {
            window.prevent_default();
            cx.stop_propagation();
            if !this.visual_contains(target) {
                this.clear_visual(cx);
            }
            cx.emit(QueueEvent::ContextMenu { target, position: event.position });
        }
    }

    fn build(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let _work = crate::debug::ui_work(cx, "queue: build rows");
        let frame = Frame::begin(window, cx);
        let now = frame.now;
        let palette = frame.palette;
        let playing = self.playing.and_then(|(entry, track)| Some((self.position_of(entry)?, track)));
        let marker_color = if let Some((album, _)) = playing {
            let tinted = Theme::global(cx).tint_enabled();
            let own =
                if tinted { Palette::tinted(self.albums[album].colors).accent } else { Palette::neutral().accent };
            let accent = self.playing_accent.filter(|_| tinted).unwrap_or(own);
            // A new playing entry starts in its own album's colour at once; only later
            // refinements of that colour fade.
            let entry = self.albums[album].id;
            if self.marker_color.as_ref().is_none_or(|(shown, _)| *shown != entry) {
                self.marker_color = Some((entry, ColorFade::new(own)));
            }
            let (_, fade) = self.marker_color.as_mut().expect("set above");
            fade.fade_to(accent, Clock::global(cx), now, Motion::TINT);
            if fade.is_animating(now) {
                crate::debug::animate_at(window, cx, "playing marker", crate::power::Pace::Playing);
            }
            fade.at(now)
        } else {
            self.marker_color = None;
            palette.text
        };
        let (width, height) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
        if self.viewport != height && height > 0.0 {
            let focus = if self.keyboard_focus { self.cursor_stop() } else { self.playing_stop() };
            if self.viewport == 0.0 {
                if let Some((album, stop)) = focus {
                    let goal = self.geometry.scroll_to_reveal(album, stop, 0.0, height).unwrap_or(0.0);
                    self.scroll = Spring::rest(goal);
                }
            } else {
                let goal = self.geometry.resized_scroll(focus, self.scroll.target(), self.viewport, height);
                if goal != self.scroll.target() {
                    Clock::global(cx).spring_to(&mut self.scroll, goal, Spring::SCROLL);
                }
            }
            self.viewport = height;
        }
        if std::mem::take(&mut self.reorder.reveal)
            && self.focus.is_focused(window)
            && let Some((album, stop)) = self.cursor_stop()
        {
            self.reveal(album, stop, cx);
        }
        // Layout changes follow the row without a second playback animation.
        let playing_height = playing.map_or(ROW, |(block, _)| self.geometry.row_heights[block]);
        let highlight_target = playing
            .filter(|(album, _)| !self.geometry.folded[*album])
            .map(|(album, track)| self.geometry.track_top(album, track));
        if let Some(target) = highlight_target
            && target != self.highlight.target()
        {
            self.crossfade = false;
            self.highlight.snap(target);
        }
        if self.scroll.settle(now) | self.highlight.settle(now) {
            crate::debug::animate(window, cx, "queue scroll");
        }
        self.tick_reflow(now, window, cx);
        self.visual.tick();
        self.scroll_drag(bounds, now, window, cx);
        let total = self.painted_total(now);
        let scroll = self.scroll.value(now).clamp(0.0, (total - height).max(0.0));
        let y = self.cursor_stop().map_or(0.0, |(album, stop)| {
            self.geometry.stop_top(album, stop) + self.geometry.stop_height(album, stop) - scroll
        });
        self.menu_anchor = bounds.origin + gpui::point(px(width * 0.33), px(y.clamp(0.0, height)));
        let bars = self.bars.frame(window, cx);
        // A track's grey number and duration stand on the baseline of its title.
        let dim_shift = theme::baseline_shift(window, &frame.font, TRACK_TITLE, TRACK_DIM);

        let block_width = width - 2.0 * PAD_X;
        // The cursor shows only while the queue has the keyboard.
        let cursor =
            self.cursor_stop().filter(|_| self.focus.is_focused(window) && crate::keyboard_cursor::visible(window, cx));
        let mut content: Vec<AnyElement> = Vec::new();
        self.reorder.begin_frame(scroll);
        let fade_background = self.crossfade || self.reflow.is_some();
        if highlight_target.is_some() && !fade_background {
            content.push(
                div()
                    .absolute()
                    .left(px(PAD_X + 4.0))
                    .top(px(self.highlight.value(now) - scroll))
                    .w(px(width - 2.0 * PAD_X - 8.0))
                    .h(px(playing_height))
                    .rounded(px(radius::ROW))
                    .bg(palette.white(0.12))
                    .into_any_element(),
            );
        }
        let visible = self.geometry.visible_blocks(scroll, height);
        let blocks = if let Some(flow) = &self.reflow {
            // Include blocks still leaving the viewport, even if the scroll moved too.
            flow.candidates(&self.geometry, scroll, height)
        } else {
            visible.clone()
        };
        self.request_covers(visible, blocks.clone(), scroll, height, now, cx);
        let lifted = self.lifted(now);
        // Keep the marker inside its row during fades and drag operations:
        // the row can be translucent or painted underneath a lifted item.
        if let Some(slot) = &self.marker {
            slot.set(None);
        }
        let overlay = self.marker.as_ref().filter(|_| {
            self.reflow.is_none()
                && lifted.is_none()
                && !self.reorder.dimmed()
                && self.empty_shown.value(now) == 0.0
                && self.replacement.done(now)
        });
        let marker = || {
            if let Some(slot) = overlay {
                let slot = slot.clone();
                gpui::canvas(
                    move |bounds, window, _| {
                        let mask = window.content_mask();
                        if bounds.intersects(&mask.bounds) {
                            slot.set(Some(Marker { bounds, mask, color: marker_color }));
                        }
                    },
                    |_, _, _, _| {},
                )
                .size(px(12.0))
                .flex_none()
                .into_any_element()
            } else {
                self.bars.drew();
                playing_bars::marker(bars, 12.0, marker_color).into_any_element()
            }
        };
        let lifted_block = |i: usize| lifted.as_ref().is_some_and(|(m, _)| m.contains(self.albums[i].id, true));
        let backing = Rgba { a: lifted.as_ref().map_or(0.0, |(_, alpha)| *alpha), ..palette.overlay };
        let highlight = |surface: gpui::Stateful<gpui::Div>, amount| {
            surface
                .when(amount > 0.0, |row| row.bg(mix(palette.white(0.0), palette.white(0.06), amount)))
                .active(|style| style.bg(palette.white(0.1)))
        };
        for block in paint_order(blocks, lifted_block) {
            let album = &self.albums[block];
            let folded = self.geometry.folded[block];
            let layout = self.block_frame(block, now);
            let top = layout.top - scroll;
            if top > height || top + layout.height < 0.0 || layout.alpha <= 0.0 {
                continue;
            }
            let current = playing.is_some_and(|(playing, _)| playing == block);
            let header_area = top..top + layout.height.min(BLOCK_TOP + BLOCK_HEAD);
            if self.reflow.is_some() {
                self.reorder.record(header_area.clone(), block, None);
            }
            let entry = album.id;
            let target = QueueMenuTarget::Album(entry);
            let portrait = self.portraits.get(&entry);
            let station = self.stations.contains(&entry);
            let header = portrait.or_else(|| self.playlist_headers.get(&entry)).or(album.cover.as_ref());
            let cover = if let Some(collection) = album.collection {
                let theme = Theme::global(cx);
                let active = current && theme.tint_enabled() && theme.tint().is_some();
                let amount = crate::controls::focus_fade(("queue-collection", entry), active, window, cx);
                collection.tile(palette.accent, amount)
            } else {
                crate::fades::thumbnail(
                    ("queue-cover", entry),
                    (header.is_some() || album.missing_cover)
                        .then(|| crate::fades::CoverPicture::new(header.cloned(), album.colors.primary)),
                    album.colors.primary,
                    COVER,
                    px(if station || portrait.is_some() { COVER / 2.0 } else { radius::COVER_SMALL }),
                    window,
                    cx,
                )
            }
            .shadow(theme::drop_shadow(6.0, 16.0, -6.0, 0.7))
            .when(station && current && top + BLOCK_TOP < height && top + BLOCK_TOP + COVER > 0., |tile| {
                tile.children(self.station_view.clone())
            });
            let link = |id: &'static str, link: QueueLink, label: gpui::Div| {
                let target =
                    label.id((id, entry)).cursor_pointer().on_click(cx.listener(move |this, event, window, cx| {
                        // Let the list finish a drag. A click belongs only to the
                        // link, even when a modifier turns it into a selection.
                        if this.reorder.dragged {
                            return;
                        }
                        cx.stop_propagation();
                        if !this.visual_click(entry, None, event, window, cx) {
                            cx.emit(QueueEvent::Link { entry, link });
                        }
                        this.reorder.cancel();
                    }));
                HoverTint::new(target, palette.white(0.0), palette.white(0.12))
            };
            let cover = cover.when(!album.playlist, |cover| {
                cover.child(link(
                    "queue-cover-link",
                    QueueLink::Album,
                    div().absolute().inset_0().rounded(px(radius::COVER_SMALL)),
                ))
            });
            // Fade from album details to the current track halfway through a fold.
            let summary = playing
                .filter(|(index, _)| *index == block && layout.summary > 0.5)
                .and_then(|(_, track)| album.tracks.get(track).map(|row| (track, row)));
            let count = (!current && layout.fold > 0.0).then(|| {
                let tracks = crate::format::tracks(album.tracks.len());
                let prefix: SharedString =
                    if album.detail.is_empty() { tracks.into() } else { format!("{tracks} · ").into() };
                let mut line = div()
                    .flex_none()
                    .whitespace_nowrap()
                    .child(crate::fades::LiveLabel::row(("queue-count", entry), prefix.clone()));
                if layout.fold < 1.0 {
                    let mut run = window.text_style().to_run(prefix.len());
                    run.font = gpui::Font { features: tabular(), ..gpui::font(frame.font.clone()) };
                    let width = window.text_system().shape_line(prefix, px(11.0), &[run], None).width;
                    // Fade the complete count before reclaiming its width. Clipping
                    // it during the slide would leave half a word next to the year.
                    let alpha = ((layout.fold - 0.6) / 0.4).max(0.0);
                    let space = (layout.fold / 0.6).min(1.0);
                    line = line.w(width * space).overflow_hidden().opacity(alpha);
                }
                line
            });
            let foldable = !self.visual.pins(block);
            // The title of the album the cursor is in scrolls when it does not fit, and
            // so does any title the pointer rests on.
            let title_moves = cursor.is_some_and(|(album, _)| album == block);
            // Measure short names at their natural width so the rest of the
            // header can still toggle the album. Long names keep their marquee.
            let pill = || div().min_w_0().px(px(3.0)).mx(px(-3.0)).rounded(px(5.0));
            let name = |id, destination, text: SharedString| {
                let label =
                    pill().whitespace_nowrap().child(
                        div().relative().overflow_hidden().child(div().opacity(0.0).child(text.clone())).child(
                            div().absolute().inset_0().child(marquee_when("queue-link-label", text, title_moves)),
                        ),
                    );
                if album.playlist && !matches!(destination, QueueLink::Track(_)) {
                    label.into_any_element()
                } else {
                    link(id, destination, label).into_any_element()
                }
            };
            let title = div().flex().h(px(text::BODY.line)).font_weight(FontWeight::SEMIBOLD).child(name(
                "queue-title",
                QueueLink::Album,
                album.title.clone(),
            ));
            let line = div()
                .text_size(px(11.0))
                .line_height(px(15.0))
                .text_color(palette.text_3)
                .font_features(tabular())
                .flex()
                .overflow_hidden()
                .when(current, |line| line.opacity((2.0 * layout.summary - 1.0).abs()));
            let line = if let Some((row, track)) = summary {
                line.items_center()
                    .gap(px(4.0))
                    .text_color(palette.text)
                    .child(marker())
                    .child(name("queue-playing", QueueLink::Track(row), track.title.clone()))
                    .when(track.explicit, |line| line.child(crate::controls::explicit_badge(palette.text_2)))
            } else {
                let (year, detail) = split_year(&album.detail);
                let detail = crate::fades::LiveLabel::row(("queue-detail", entry), detail.to_owned().into());
                line.children(count)
                    .when_some(year, |line, year| {
                        line.child(link("queue-year", QueueLink::Year, pill().flex_none().child(year.to_owned())))
                    })
                    .child(div().min_w_0().truncate().child(detail))
            };
            let chevron = foldable.then(|| {
                let angle = std::f32::consts::FRAC_PI_2 * (1.0 - layout.fold);
                icon(Icon::ChevronRight, 14.0, palette.text_3)
                    .with_transformation(gpui::Transformation::rotate(gpui::radians(angle)))
            });
            let head = div()
                .absolute()
                .left(px(PAD_X))
                .top(px(BLOCK_TOP))
                .w(px(block_width - 2.0 * PAD_X))
                .h(px(COVER))
                .flex()
                .items_center()
                .gap(px(11.0))
                .child(cover)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(title)
                        .child(
                            div()
                                .text_size(px(text::SMALL.size))
                                .line_height(px(text::SMALL.line))
                                .text_color(palette.text_2)
                                .h(px(text::SMALL.line))
                                .flex()
                                .child(name("queue-artist", QueueLink::Artist, album.artist.clone())),
                        )
                        .child(line),
                )
                .children(chevron);

            let collapsing = folded && layout.height > FOLDED + 0.1;
            let marked = self.visual.alpha(block, None, now, window, cx);
            if marked > 0.0 {
                self.visual.paint_mark(block, None, header_area, height);
            }
            // A pointer that stays on an unfolded album starts its time to fold
            // again, and so does leaving it.
            let attend = cx.listener(move |this, hovered: &bool, _, cx| this.on_block_hover(entry, *hovered, cx));
            let (surface, amount) = hover_surface(("queue-block", entry), window, cx, attend);
            let mut element = surface
                .absolute()
                .left(px(PAD_X))
                .top(px(top))
                .w(px(block_width))
                .h(px(layout.height))
                .opacity(layout.alpha * self.reorder.opacity(block, None, now))
                .when(self.reflow.is_some(), |block| block.overflow_hidden())
                .rounded(px(14.0))
                .on_mouse_up(MouseButton::Right, cx.listener(Self::open_menu(target)))
                .when(current, |element| element.bg(palette.white(0.055)))
                .when(marked > 0.0, |element| {
                    element.bg(palette.white(marked * 0.14 + if current { 0.055 } else { 0.0 }))
                })
                .when(lifted_block(block), |element| element.bg(backing).occlude())
                .when(folded && !collapsing, |element| {
                    element
                        .cursor_pointer()
                        .when(!lifted_block(block) && marked == 0.0, |element| highlight(element, amount))
                        .on_click(
                            cx.listener(move |this, event, window, cx| this.click_header(entry, event, window, cx)),
                        )
                })
                // The head of an unfolded album folds it again.
                .when(!folded || collapsing, |element| {
                    let (header, amount) = hover_surface(("queue-head", entry), window, cx, |_, _, _| {});
                    element.child(
                        header
                            .absolute()
                            .left(px(4.0))
                            .top(px(BLOCK_TOP - 5.0))
                            .w(px(block_width - 8.0))
                            .h(px(COVER + 10.0))
                            .rounded(px(10.0))
                            .when(foldable, |header| highlight(header, amount).cursor_pointer())
                            .on_click(
                                cx.listener(move |this, event, window, cx| this.click_header(entry, event, window, cx)),
                            ),
                    )
                })
                .child(head);

            let row_height = self.geometry.row_heights[block];
            let rows = self.painted_rows(block, scroll, height, layout);
            let lifted_row = |r: usize| lifted.as_ref().is_some_and(|(m, _)| m.contains(album.tracks[r].id, false));
            for row in paint_order(rows, lifted_row) {
                let (y, alpha) = self.row_frame(block, row, now);
                let edge = ((layout.height - y - row_height * 0.65) / (row_height * 0.35)).clamp(0.0, 1.0);
                let alpha = alpha * edge;
                if alpha <= 0.0 {
                    continue;
                }
                let track = &album.tracks[row];
                if self.geometry.discs[block].binary_search_by_key(&row, |&(track, _)| track).is_ok() {
                    let label = honeyamp_i18n::format("ui-disc", &[("number", u32::from(track.disc).into())]);
                    element = element.child(
                        div()
                            .absolute()
                            .left(px(12.0))
                            .right(px(12.0))
                            .top(px(y - row_height))
                            .h(px(row_height))
                            .opacity(alpha)
                            .flex()
                            .items_center()
                            .gap(px(9.0))
                            .text_size(px(text::TINY.size))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette.text_3)
                            .child(label)
                            .child(div().flex_1().h(px(1.0)).bg(palette.white(0.16))),
                    );
                }
                let area = top + y..top + (y + row_height).min(layout.height);
                if self.reflow.is_some() {
                    self.reorder.record(area.clone(), block, Some(row));
                }
                let target = QueueMenuTarget::Track { entry, track: row };
                let track_cursor = cursor == Some((block, 1 + row));
                let is_playing = playing == Some((block, row));
                let selected = self.visual.alpha(block, Some(row), now, window, cx);
                if selected > 0.0 {
                    self.visual.paint_mark(block, Some(row), area, height);
                }
                let past = playing.is_some() && !is_playing && track.upcoming.is_none();
                let fades = window.use_keyed_state(("queue-emphasis", track.id), cx, |_, _| {
                    (RowFade::new(is_playing), RowFade::new(past))
                });
                let (strength, played, moving) = fades.update(cx, |(title, history), cx| {
                    let clock = Clock::global(cx);
                    let strength = title.update(is_playing, clock, now);
                    let played = history.update(past, clock, now);
                    (strength, played, !title.tween.done(now) || !history.tween.done(now))
                });
                if moving {
                    crate::debug::animate(window, cx, "queue title");
                }
                let dim = mix(palette.text_3, palette.text_4, played);
                let base = if album.playlist { palette.text } else { palette.text_2 };
                let title_color = mix(mix(base, palette.text_4, played), palette.text, strength);
                let number = div()
                    .w(px(16.0))
                    .flex_none()
                    .flex()
                    .justify_end()
                    .text_size(px(TRACK_DIM.size))
                    .line_height(px(TRACK_DIM.line))
                    .text_color(dim);
                let number = if is_playing {
                    number.child(marker())
                } else {
                    number.relative().top(px(dim_shift)).child(track.number.clone())
                };
                let (surface, amount) = hover_surface(("queue-track", track.id), window, cx, |_, _, _| {});
                element = element.child(
                    surface
                        .absolute()
                        .left(px(4.0))
                        .top(px(y))
                        .opacity(alpha * self.reorder.opacity(block, Some(row), now))
                        .w(px(block_width - 8.0))
                        .h(px(row_height))
                        .px(px(8.0))
                        .flex()
                        .items_center()
                        .gap(px(9.0))
                        .rounded(px(radius::ROW))
                        .text_size(px(TRACK_TITLE.size))
                        .line_height(px(TRACK_TITLE.line))
                        .font_features(tabular())
                        .cursor_pointer()
                        .when(selected > 0.0, |row| {
                            // Inset the paint, keeping the full row clickable.
                            row.child(
                                div()
                                    .absolute()
                                    .left_0()
                                    .right_0()
                                    .top(px(1.0))
                                    .bottom(px(1.0))
                                    .rounded(px(radius::ROW))
                                    .bg(palette.white(0.16 * selected)),
                            )
                        })
                        .when(lifted_row(row), |row| row.bg(backing).occlude())
                        .when(!lifted_row(row) && selected == 0.0, |row| {
                            let hover = amount * (1.0 - strength);
                            if fade_background {
                                row.bg(palette.white(0.12 * strength + 0.06 * hover))
                            } else {
                                highlight(row, hover)
                            }
                        })
                        .on_mouse_up(MouseButton::Right, cx.listener(Self::open_menu(target)))
                        .on_click(cx.listener(move |this, event, window, cx| {
                            if this.position_of(entry).is_some_and(|album| row < this.geometry.counts[album])
                                && !this.visual_click(entry, Some(row), event, window, cx)
                            {
                                cx.emit(QueueEvent::TrackActivated { entry, track: row });
                            }
                        }))
                        .child(number)
                        .when(album.playlist, |line| {
                            let picture =
                                if row == 0 { album.cover.as_ref() } else { self.playlist_covers.get(&track.id) };
                            line.child(crate::fades::thumbnail(
                                ("queue-track-cover", track.id),
                                Some(crate::fades::CoverPicture::new(picture.cloned(), album.colors.primary)),
                                album.colors.primary,
                                36.0,
                                px(5.0),
                                window,
                                cx,
                            ))
                        })
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .w_full()
                                        .h(px(TRACK_TITLE.line))
                                        .text_color(title_color)
                                        .child(marquee_when("queue-track-title", track.title.clone(), track_cursor))
                                        .when(track.explicit, |title| {
                                            crate::controls::rated_marquee(title, track.title.clone(), title_color)
                                        })
                                        .when(is_playing, |title| title.font_weight(FontWeight::SEMIBOLD)),
                                )
                                .when_some(track.artist.as_ref().filter(|a| !a.is_empty()), |lines, artist| {
                                    lines.child(
                                        div()
                                            .w_full()
                                            .h(px(TRACK_DIM.line))
                                            .text_size(px(TRACK_DIM.size))
                                            .line_height(px(TRACK_DIM.line))
                                            .text_color(mix(palette.text_2, palette.text_4, played))
                                            .child(marquee_when("queue-track-artist", artist.clone(), track_cursor)),
                                    )
                                }),
                        )
                        .when_some(self.likes.get(&track.id), |line, liked| {
                            line.child(
                                crate::controls::like_button(("queue-like", track.id), *liked, window, cx)
                                    .opacity(
                                        crate::controls::focus_fade(
                                            ("queue-heart", track.id),
                                            *liked || track_cursor,
                                            window,
                                            cx,
                                        )
                                        .max(amount),
                                    )
                                    .on_click(cx.listener(move |_, _, _, cx| {
                                        cx.stop_propagation();
                                        cx.emit(QueueEvent::Like(entry, row));
                                    })),
                            )
                        })
                        .child(
                            div()
                                .flex_none()
                                .text_size(px(TRACK_DIM.size))
                                .line_height(px(TRACK_DIM.line))
                                .relative()
                                .top(px(dim_shift))
                                .text_color(dim)
                                .child(track.duration.clone()),
                        ),
                );
            }
            content.push(element.into_any_element());
        }

        let fading = self.cursor_ring.as_ref().is_some_and(|ring| ring.shown.value(now) > 0.0);
        if let Some((album, stop)) = cursor.or_else(|| fading.then(|| self.cursor_stop()).flatten()) {
            let shape = self.geometry.cursor_shape(album, stop);
            let y = shape[0];
            let frame = self.block_frame(album, now);
            let mut offset = frame.top - self.geometry.tops[album];
            let mut alpha = frame.alpha;
            if let Some(row) = Geometry::track_of(stop) {
                let (top, opacity) = self.row_frame(album, row, now);
                offset += top - self.geometry.row_offset(album, row);
                alpha *= opacity;
            }
            let ring = self.cursor_ring.get_or_insert_with(|| CursorRing::new(shape));
            // Reflow carries the cursor. A second spring would send it past
            // the selected item. Skip long jumps across the viewport too.
            if alpha < 1.0 {
                // A drop fades in at its destination. Its ring belongs to
                // the same row, never to the empty space on the way there.
                ring.shape = shape.map(Spring::rest);
            } else if offset != 0.0 || (ring.shape[0].target() - y).abs() > height {
                ring.shape[0].snap(y);
            }
            if !self.reorder.awaiting_drop() && ring.update(shape, cursor.is_some(), Clock::global(cx), now) {
                crate::debug::animate(window, cx, "queue cursor");
            }
            // Shift-click starts at the visible ring, including during reflow.
            let [top, size, inset, corner] = ring.shape.each_ref().map(|spring| spring.value(now));
            let ring_top = top + offset - scroll;
            let opacity = alpha * ring.shown.value(now);
            if opacity > 0.0 && cursor.is_some() && ring_top < height && ring_top + size > 0.0 {
                self.visual.paint_cursor(album, stop);
            }
            content.push(
                div()
                    .absolute()
                    .left(px(PAD_X + inset))
                    .top(px(ring_top))
                    .w(px(block_width - 2.0 * inset))
                    .h(px(size))
                    .rounded(px(corner))
                    .border_1()
                    .border_color(palette.white(0.6 * opacity))
                    .into_any_element(),
            );
        } else {
            self.cursor_ring = None;
        }

        if let Some(y) = self.drag_line(window.mouse_position()) {
            content.push(
                div()
                    .absolute()
                    .left(px(PAD_X))
                    .top(px(y - 1.0))
                    .w(px(block_width))
                    .h(px(2.0))
                    .rounded(px(1.0))
                    .bg(palette.accent)
                    .into_any_element(),
            );
        }
        if let Some(thumb) = scrollbar::thumb(height, total, scroll) {
            content.push(scrollbar::bar(thumb, palette.white(0.16)).into_any_element());
        }
        self.bars.finish(window, cx);

        div()
            .w(px(width))
            .h(px(height))
            .relative()
            .font_family(frame.font.clone())
            .text_color(palette.text)
            .text_size(px(text::BODY.size))
            .line_height(px(text::BODY.line))
            .children(content)
            .into_any_element()
    }
}

impl Render for QueueView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let frame = Frame::begin(window, cx);
        let palette = frame.palette;
        let entity: Entity<Self> = cx.entity();
        let clock = Clock::global(cx);
        let phase = self.replacement_frame(clock, frame.now);
        let leaving = phase < 0.0;
        if !self.replacement.done(frame.now) {
            crate::debug::animate(window, cx, "queue replacement");
        }
        if !leaving {
            if let Some(label) = &self.visual.label {
                self.heading.set(label.clone(), clock);
            } else if self.showing_marks {
                self.heading.set(self.remaining.clone(), clock);
            } else if !self.heading.is_animating(frame.now) {
                self.heading.snap(self.remaining.clone());
            }
            self.showing_marks = self.visual_active();
        }
        if self.heading.is_animating(frame.now) || (!self.showing_marks && self.mode.is_animating(frame.now)) {
            crate::debug::animate(window, cx, "queue heading");
        }
        let shown = self.outgoing.as_deref().unwrap_or(self);
        let empty = shown.is_empty();
        let has_time = !shown.remaining.is_empty();
        if clock.reduce_motion() || !self.replacement.done(frame.now) {
            self.empty_shown = Tween::fixed(f32::from(empty));
        } else if self.empty_shown.target() != f32::from(empty) {
            self.empty_shown =
                clock.tween_at(frame.now, self.empty_shown.value(frame.now), f32::from(empty), Motion::FADE);
        }
        let browse = empty && self.keyboard_focus && crate::keyboard_cursor::visible(window, cx);
        if self.browse_shown.target() != f32::from(browse) {
            self.browse_shown =
                clock.tween_at(frame.now, self.browse_shown.value(frame.now), f32::from(browse), Motion::FADE);
        }
        let amount = self.empty_shown.value(frame.now) * phase.abs();
        let button = self.browse_shown.value(frame.now);
        if !self.empty_shown.done(frame.now) || !self.browse_shown.done(frame.now) {
            crate::debug::animate(window, cx, "empty queue");
        }
        let panel = div()
            // The focus handle lives on the parent. Suppress its automatic pointer focus.
            .on_any_mouse_down(|_, window, _| window.prevent_default())
            .on_mouse_up(MouseButton::Right, cx.listener(Self::open_menu(QueueMenuTarget::Panel)))
            .size_full()
            .flex()
            .flex_col()
            .font_family(frame.font.clone())
            .child(
                div()
                    .id("queue-heading")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.clear_visual(cx);
                    }))
                    .h(px(HEADER))
                    .flex_none()
                    .flex()
                    .items_end()
                    .justify_between()
                    .px(px(18.0))
                    .pb(px(9.0))
                    .child(
                        div()
                            .font_weight(FontWeight::BOLD)
                            .text_size(px(text::TITLE.size))
                            .line_height(px(text::TITLE.line))
                            // The heading takes the accent while the queue has the keyboard.
                            .text_color(if self.focus.is_focused(window) { palette.accent_soft } else { palette.text })
                            .child(tr("ui-queue")),
                    )
                    .child(
                        div()
                            .text_size(px(text::SMALL.size))
                            .line_height(px(18.0))
                            .text_color(palette.text_3)
                            .font_features(tabular())
                            .opacity(phase.abs())
                            .flex()
                            .items_center()
                            .when(!self.showing_marks, |row| {
                                row.children(
                                    self.mode.frame(frame.now).into_iter().filter(|label| !label.value.is_empty()).map(
                                        |label| {
                                            div()
                                                .flex()
                                                .opacity(label.opacity)
                                                .child(*label.value)
                                                .when(has_time, |mode| mode.child(" · "))
                                        },
                                    ),
                                )
                            })
                            .child(self.heading.element(frame.now)),
                    ),
            )
            .child(
                div()
                    .id("queue-list")
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .when(!leaving, |list| {
                        list.on_scroll(cx.listener(Self::on_scroll))
                            .on_mouse_down(MouseButton::Left, cx.listener(Self::press_queue))
                            .on_mouse_move(cx.listener(Self::drag_queue))
                            .on_mouse_up(MouseButton::Left, cx.listener(Self::release_queue))
                            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::release_queue))
                    })
                    .child(div().size_full().opacity(phase.abs()).child(sized(move |bounds, window, cx| {
                        entity.update(cx, |this, cx| {
                            if leaving && let Some(old) = &mut this.outgoing {
                                return old.build(bounds, window, cx);
                            }
                            this.build(bounds, window, cx)
                        })
                    })))
                    .when(empty, |list| {
                        list.child(
                            div()
                                .absolute()
                                .inset_0()
                                .pb(px(HEADER))
                                .flex()
                                .flex_col()
                                .items_center()
                                .justify_center()
                                .gap(px(12.0))
                                .opacity(amount)
                                .child(
                                    div()
                                        .max_w(px(210.0))
                                        .text_center()
                                        .text_color(palette.text_3)
                                        .text_size(px(text::BODY.size))
                                        .line_height(px(text::BODY.line))
                                        .child(tr("ui-queue-empty")),
                                )
                                .child(div().h(px(28.0)).opacity(button).when(browse || button > 0.0, |row| {
                                    row.child(
                                        Button::new("browse-library", tr("ui-browse"))
                                            .shortcut(self.browse_shortcut.clone())
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                if this.is_empty() && this.keyboard_focus {
                                                    cx.emit(QueueEvent::BrowseLibrary);
                                                }
                                            })),
                                    )
                                })),
                        )
                    })
                    .when(leaving, |list| list.child(div().absolute().inset_0().occlude())),
            );
        div().track_focus(&self.focus).size_full().child(panel)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn album(ids: &[u64]) -> QueueAlbum {
        QueueAlbum {
            playlist: false,
            collection: None,
            missing_cover: false,
            id: ids[0],
            title: "Repeated album".into(),
            artist: SharedString::default(),
            detail: SharedString::default(),
            colors: CoverColors::single(crate::tint::Rgb::new(1, 2, 3)),
            cover: None,
            tracks: ids
                .iter()
                .enumerate()
                .map(|(i, &id)| QueueTrack {
                    explicit: false,
                    disc: 1,
                    artist: None,
                    id,
                    upcoming: Some(i),
                    number: SharedString::default(),
                    title: "Repeated song".into(),
                    duration: SharedString::default(),
                })
                .collect(),
            whole: true,
        }
    }

    #[test]
    fn active_collection_matches_the_accent_but_keeps_its_own_shade() {
        let warm = gpui::rgb(0xff0000);
        let cool = gpui::rgb(0x00ffff);
        for art in [CollectionArt::Likes, CollectionArt::History] {
            assert_eq!(art.colors(warm, 0.), art.colors(cool, 0.));
            let amber = art.colors(gpui::rgb(0xefd510), 1.)[1];
            assert!(amber.r > 0.7 && amber.g < 0.5 && amber.b < 0.15);
            for accent in [warm, cool, gpui::rgb(0xefd510)] {
                let [start, _, glow] = art.colors(accent, 1.);
                for color in [start, glow] {
                    assert!((color.r - accent.r).abs() < 1e-6);
                    assert!((color.g - accent.g).abs() < 1e-6);
                    assert!((color.b - accent.b).abs() < 1e-6);
                }
                assert_ne!(CollectionArt::History.colors(accent, 1.)[1], CollectionArt::Likes.colors(accent, 1.)[1]);
            }
        }
    }

    #[test]
    fn title_reverses_without_resetting_even_on_rapid_clicks() {
        let mut clock = Clock::new();
        let mut fade = RowFade::new(false);
        let start = Time(0.0);
        assert_eq!(fade.update(true, &clock, start), 0.0);
        let mid = start.after(0.09);
        let value = fade.update(true, &clock, mid);
        assert!((value - 0.5).abs() < 0.01);
        assert_eq!(fade.update(false, &clock, mid), value);
        assert_eq!(fade.update(false, &clock, mid.after(0.2)), 0.0);
        clock.set_reduce_motion(true);
        assert_eq!(fade.update(true, &clock, mid), 1.0);
    }

    #[test]
    fn held_skips_keep_moving() {
        let clock = Clock::new();
        let mut highlight = Spring::rest(0.0);
        let mut now = Time(0.0);
        for i in 1..10 {
            let before = highlight.value(now);
            let target = ROW * i as f32;
            follow_track(&mut highlight, target, now, &clock);
            assert!((highlight.value(now) - before).abs() < 0.001);
            now = now.after(0.033);
            assert!((highlight.value(now) - target).abs() < ROW);
        }
    }

    #[test]
    fn skipping_a_disc_glides_but_a_two_track_jump_still_fades() {
        let mut clock = Clock::new();
        let geometry = Geometry::with_discs(
            vec![Block { tracks: 32, folded: false }],
            |_| ROW,
            |_| vec![(0, 0), (9, 10), (18, 20)],
        );
        let top = |row| geometry.track_top(0, row);
        assert_eq!(top(9) - top(8), top(8) - top(6));
        let mut mark = Spring::rest(top(8));
        let mut time = Time(0.);
        for (from, to) in [(8, 9), (9, 8), (8, 9), (9, 10)] {
            let at = mark.value(time);
            assert!(geometry.follow_playing(0, from, to, &mut mark, time, &clock).is_some());
            assert!((mark.value(time) - at).abs() < 0.001);
            time = time.after(0.055);
            assert_ne!(mark.value(time), top(to));
        }
        assert!(geometry.follow_playing(0, 10, 12, &mut mark, time, &clock).is_none());
        assert_eq!(mark.value(time), top(12));
        clock.set_reduce_motion(true);
        mark.snap(top(17));
        geometry.follow_playing(0, 17, 18, &mut mark, time, &clock);
        assert_eq!(mark.value(time), top(18));
    }

    #[test]
    fn changing_tracks_while_scrolling_keeps_the_highlight_at_the_edge() {
        let geometry = Geometry::with_discs(
            vec![Block { tracks: 80, folded: false }],
            |_| ROW,
            |_| (0..8).map(|d| (d * 9, d * 10)).collect(),
        );
        let clock = Clock::new();
        let height = 270.;
        for (start, delta) in [(11usize, 1isize), (57, -1)] {
            let mut from = start;
            let mut mark = Spring::rest(geometry.track_top(0, from));
            let edge = if delta == 1 { height - ROW * 3. } else { ROW * 2. };
            let mut scroll = Spring::rest(mark.target() - edge);
            let mut now = Time(0.);
            for n in 0..34 {
                let to = from.saturating_add_signed(delta);
                let goal = geometry.scroll_to_reveal(0, to + 1, scroll.target(), height).unwrap();
                let stiffness = geometry.follow_playing(0, from, to, &mut mark, now, &clock).unwrap();
                clock.spring_to_at(now, &mut scroll, goal, stiffness);
                now = now.after([0.033, 0.055, 0.008, 0.017][n % 4]);
                mark.settle(now);
                scroll.settle(now);
                assert!((mark.value(now) - scroll.value(now) - edge).abs() < 0.01);
                from = to;
            }
        }
    }

    fn open(counts: &[usize]) -> Geometry {
        Geometry::new(counts.iter().map(|count| Block { tracks: *count, folded: false }).collect())
    }

    #[test]
    fn only_a_leading_year_is_linked_in_the_detail_line() {
        assert_eq!(split_year("2001 · 1:04:02"), (Some("2001"), " · 1:04:02"));
        assert_eq!(split_year("1998 · Rock · 38:05"), (Some("1998"), " · Rock · 38:05"));
        assert_eq!(split_year("38:05"), (None, "38:05"));
        assert_eq!(split_year("Rock · 38:05"), (None, "Rock · 38:05"));
        assert_eq!(split_year(""), (None, ""));
    }

    #[test]
    fn ring_reverses_without_jumping_and_respects_reduced_motion() {
        let mut clock = Clock::new();
        let closed = [10.0, FOLDED, 0.0, 14.0];
        let open = [15.0, COVER + 10.0, 4.0, 10.0];
        let mut ring = CursorRing::new(closed);
        assert!(ring.update(open, true, &clock, Time(0.0)));
        let now = Time(0.04);
        let before = ring.shape.each_ref().map(|spring| spring.value(now));
        assert!(before[2] > 0.0 && before[2] < 4.0);
        assert!(before[3] < 14.0 && before[3] > 10.0);
        assert!(ring.update(closed, false, &clock, now));
        for (spring, previous) in ring.shape.iter().zip(before) {
            assert!((spring.value(now) - previous).abs() < 0.001);
        }
        assert!(!ring.update(closed, false, &clock, Time(1.0)));
        assert_eq!(ring.shown.value(Time(1.0)), 0.0);
        clock.set_reduce_motion(true);
        ring.update(open, true, &clock, Time(2.0));
        assert_eq!(ring.shape.each_ref().map(|spring| spring.value(Time(2.0))), open);
    }

    #[test]
    fn held_steps_keep_the_ring_at_the_scroll_margin_across_discs() {
        let clock = Clock::new();
        let geometry = Geometry::with_discs(
            vec![Block { tracks: 72, folded: false }],
            |_| ROW,
            |_| (0..8).map(|disc| (disc * 9, disc * 10)).collect(),
        );
        let height = 223.0;
        for (start, delta) in [(12, 1), (55, -1)] {
            let shape = geometry.cursor_shape(0, start);
            let edge = if delta == 1 { height - ROW * 3. } else { ROW * 2. };
            let mut ring = CursorRing::new(shape);
            let mut scroll = Spring::rest(shape[0] - edge);
            let mut now = Time(0.);
            let mut stop = start;
            for step in 0..36 {
                stop = stop.saturating_add_signed(delta);
                let goal = geometry.scroll_to_reveal(0, stop, scroll.target(), height);
                let shape = geometry.cursor_shape(0, stop);
                ring.follow(shape, &mut scroll, goal, &clock, now);
                // Repeats and repaints may have different cadences.
                now = now.after([0.016, 0.008, 0.024][step % 3]);
                if step % 2 == 0 {
                    ring.update(shape, true, &clock, now);
                    scroll.settle(now);
                }
                let top = ring.shape[0].value(now) - scroll.value(now);
                assert!((top - edge).abs() < 0.01, "stop {stop}: {top} expected {edge}");
            }
        }
    }

    #[test]
    fn blocks_follow_each_other() {
        let geometry = open(&[10, 9]);
        let first = Geometry::block_height(10, false, ROW);
        assert_eq!(geometry.tops[0], PAD_TOP);
        assert_eq!(geometry.tops[1], PAD_TOP + first + BLOCK_GAP);
        assert_eq!(geometry.total(), geometry.tops[1] + Geometry::block_height(9, false, ROW) + PAD_BOTTOM);
        assert_eq!(geometry.stop_top(1, 3), geometry.tops[1] + BLOCK_TOP + BLOCK_HEAD + 2.0 * ROW);
        assert_eq!(open(&[]).max_scroll(500.0), 0.0);
        assert_eq!(Geometry::default().total(), 0.0);
    }

    #[test]
    fn the_cursor_runs_across_albums() {
        let geometry = open(&[3, 2]);
        assert_eq!(geometry.total_stops(), 7);
        assert_eq!(geometry.flat(1, 1), 5);
        assert_eq!(geometry.unflat(3), Some((0, 3)));
        assert_eq!(geometry.unflat(4), Some((1, 0)));
        assert_eq!(geometry.unflat(7), None);
    }

    #[test]
    fn bottom_without_a_cursor_or_playing_track_goes_to_the_last_stop() {
        let folded = Geometry::new(vec![Block { tracks: 3, folded: true }, Block { tracks: 2, folded: true }]);
        assert_eq!(folded.move_target(None, isize::MAX), Some((1, 0)));
        assert_eq!(folded.move_target(None, isize::MIN), Some((0, 0)));
        assert_eq!(folded.move_target(None, 1), Some((0, 0)));
        assert_eq!(open(&[3, 2]).move_target(None, isize::MAX), Some((1, 2)));
        assert_eq!(open(&[]).move_target(None, isize::MAX), None);
    }

    #[test]
    fn a_replaced_queue_uses_the_same_place_or_the_last_visible_stop() {
        let before = open(&[3, 2, 2]);
        let place = before.flat(1, 0);
        assert_eq!(place, 4);
        assert_eq!(open(&[3, 2]).landing(place), Some((1, 0)));
        let last = before.flat(2, 2);
        assert_eq!(open(&[3, 2, 1]).landing(last), Some((2, 1)));
        assert_eq!(open(&[3, 2]).landing(last), Some((1, 2)));
        // A folded album removed: the head of the next one, whatever its shape.
        let folded = Geometry::new(vec![
            Block { tracks: 3, folded: false },
            Block { tracks: 5, folded: true },
            Block { tracks: 4, folded: true },
        ]);
        let head = folded.flat(1, 0);
        let after = Geometry::new(vec![Block { tracks: 3, folded: false }, Block { tracks: 4, folded: true }]);
        assert_eq!(after.landing(head), Some((1, 0)));
        // Nothing left: no cursor.
        assert_eq!(open(&[]).landing(place), None);
    }

    #[test]
    fn a_folded_album_is_one_row_and_one_stop() {
        let geometry = Geometry::new(vec![Block { tracks: 12, folded: true }, Block { tracks: 3, folded: false }]);
        assert_eq!(geometry.height_of(0), FOLDED);
        assert_eq!(geometry.tops[1], PAD_TOP + FOLDED + BLOCK_GAP);
        assert_eq!(geometry.total_stops(), 5);
        assert_eq!(geometry.unflat(0), Some((0, 0)));
        assert_eq!(Geometry::track_of(0), None, "the folded album's head");
        assert_eq!(geometry.unflat(1), Some((1, 0)));
        assert_eq!(geometry.flat(1, 2), 3);
        assert!(geometry.visible_rows(0, 0.0, 500.0).is_empty(), "no track rows are built for it");
    }

    #[test]
    fn an_unfolded_album_keeps_its_head_as_a_stop_to_fold_it_again() {
        let geometry = Geometry::new(vec![Block { tracks: 4, folded: false }, Block { tracks: 3, folded: false }]);
        assert_eq!(geometry.total_stops(), 1 + 4 + 1 + 3);
        assert_eq!(Geometry::track_of(0), None);
        assert_eq!(Geometry::track_of(1), Some(0));
        assert_eq!(geometry.stop_top(0, 0), geometry.tops[0]);
        assert_eq!(geometry.stop_top(0, 1), geometry.track_top(0, 0));
        assert_eq!(geometry.unflat(5), Some((1, 0)));
        assert_eq!(geometry.unflat(6), Some((1, 1)));
    }

    #[test]
    fn a_track_cursor_is_kept_when_the_same_album_changes_shape() {
        let track = Some(2);
        let folded = Geometry::new(vec![Block { tracks: 4, folded: true }]);
        let expanded = Geometry::new(vec![Block { tracks: 4, folded: false }]);

        assert_eq!(folded.cursor_stop(0, track), Some(0));
        assert_eq!(expanded.cursor_stop(0, track), Some(3));
    }

    #[test]
    fn playback_leaving_a_selected_track_does_not_turn_it_into_an_album_action() {
        let track = Some(9);
        let before = open(&[13]);
        let after = Geometry::new(vec![Block::for_cursor(13, true, false, track)]);
        let stop = after.cursor_stop(0, track).expect("selected stop");
        assert_eq!(Geometry::track_of(stop), track);
        assert_eq!(after.stop_top(0, stop), before.stop_top(0, 10));
        assert!(Block::for_cursor(13, true, false, None).folded);
    }

    #[test]
    fn playback_changes_above_the_selected_track_preserve_its_viewport_offset() {
        let before =
            Geometry::new(vec![Block::for_cursor(13, false, false, None), Block::for_cursor(20, true, false, Some(8))]);
        let after =
            Geometry::new(vec![Block::for_cursor(13, true, false, None), Block::for_cursor(20, false, false, Some(8))]);
        let offset = before.stop_top(1, 9) - 600.0;
        let goal = after.anchored_scroll(1, Some(8), offset, 300.0).expect("same track");
        assert!(goal < 600.0);
        assert_eq!(after.track_top(1, 8) - goal, offset);
    }

    #[test]
    fn playback_entering_a_selected_album_preserves_its_header_and_track_stops() {
        let before = Geometry::new(vec![Block::for_cursor(8, true, false, None)]);
        let after = Geometry::new(vec![Block::for_cursor(8, false, false, None)]);
        assert_eq!(before.cursor_stop(0, None), Some(0));
        assert_eq!(after.cursor_stop(0, None), Some(0));
        assert_eq!(before.stops(0), 1);
        assert_eq!(after.stops(0), 9);
        assert_eq!(Geometry::track_of(8), Some(7));
    }

    #[test]
    fn folding_the_playing_album_reveals_its_header_even_for_a_late_track() {
        let geometry = Geometry::new(vec![
            Block { tracks: 25, folded: false },
            Block { tracks: 50, folded: true },
            Block { tracks: 25, folded: false },
        ]);
        let stop = geometry.cursor_stop(1, Some(49)).unwrap();
        assert_eq!(stop, 0);
        let scroll = geometry.scroll_to_reveal(1, stop, 0.0, 300.0).unwrap();
        assert!(geometry.stop_visible(1, 0, scroll, 300.0));
        let jump = geometry.scroll_for_jump(1, stop, 0.0, 300.0).unwrap();
        assert!(geometry.stop_visible(1, 0, jump, 300.0));
    }

    #[test]
    fn a_keyboard_action_needs_a_visible_header_or_track() {
        let geometry = Geometry::new(vec![Block { tracks: 10, folded: false }, Block { tracks: 5, folded: true }]);
        for (album, stop) in [(0, 4), (1, 0)] {
            let top = geometry.stop_top(album, stop);
            let height = geometry.stop_height(album, stop);
            assert!(!geometry.stop_visible(album, stop, top + 2.0, 200.0));
            assert!(!geometry.stop_visible(album, stop, top + height - 201.0, 200.0));
            assert!(geometry.stop_visible(album, stop, top, 200.0));
            let scroll = geometry.scroll_for_jump(album, stop, 0.0, 150.0).unwrap();
            assert!(geometry.stop_visible(album, stop, scroll, 150.0));
        }
    }

    #[test]
    fn shrinking_keeps_a_visible_stop_but_does_not_jump_to_a_hidden_one() {
        let geometry = Geometry::new(vec![Block { tracks: 50, folded: false }]);
        let stop = Some((0, 12));
        let scroll = geometry.resized_scroll(stop, 0.0, 600.0, 220.0);
        assert!(geometry.stop_visible(0, 12, scroll, 220.0));
        assert_eq!(geometry.resized_scroll(stop, 0.0, 220.0, 150.0), 0.0);
        assert_eq!(geometry.resized_scroll(stop, geometry.max_scroll(220.0), 220.0, 600.0), geometry.max_scroll(600.0));
    }

    #[test]
    fn only_blocks_and_rows_in_the_viewport_are_visible() {
        let geometry = open(&[40, 40, 40]);
        assert_eq!(geometry.visible_blocks(0.0, 300.0), 0..1);
        let second = geometry.tops[1];
        assert_eq!(geometry.visible_blocks(second - BLOCK_GAP, BLOCK_GAP), 1..1);
        assert_eq!(geometry.visible_blocks(second, ROW), 1..2);
        assert_eq!(open(&[]).visible_blocks(0.0, 100.0), 0..0);
        assert_eq!(geometry.visible_blocks(second - 100.0, 300.0), 0..2);
        assert_eq!(geometry.visible_blocks(second + 50.0, 300.0), 1..2);
        assert_eq!(geometry.visible_blocks(1.0e6, 300.0), 3..3);

        let rows = geometry.visible_rows(0, 0.0, 300.0);
        assert_eq!(rows.start, 0);
        assert!(rows.len() <= 10, "{rows:?}");
        let rows = geometry.visible_rows(0, 500.0, 300.0);
        assert!(rows.start > 10 && rows.len() <= 13, "{rows:?}");
        assert!(geometry.visible_rows(0, second + 400.0, 300.0).is_empty());
    }

    #[test]
    fn revealing_early_tracks_only_includes_the_header_when_both_fit() {
        let blocks = vec![Block { tracks: 40, folded: false }; 2];
        let discs = Geometry::with_discs(blocks.clone(), |_| ROW, |_| vec![(0, 0), (20, 21)]);
        let playlist = Geometry::with_rows(blocks, |_| PLAYLIST_ROW);
        for geometry in [discs, playlist] {
            let scroll = geometry.track_top(1, 25);
            let short = geometry.scroll_to_reveal(1, 2, scroll, 140.0).unwrap();
            assert!(geometry.stop_visible(1, 2, short, 140.0));
            let tall = geometry.scroll_to_reveal(1, 2, scroll, 300.0).unwrap();
            assert_eq!(tall, geometry.tops[1] - PAD_TOP);
            assert!(geometry.stop_visible(1, 2, tall, 300.0));
        }
    }

    #[test]
    fn playing_track_is_brought_into_view() {
        let geometry = open(&[40, 40]);
        assert_eq!(geometry.scroll_to_reveal(0, 1, 0.0, 300.0), None);
        let down = geometry.scroll_to_reveal(0, 30, 0.0, 300.0).expect("row 30 is below the viewport");
        let top = geometry.stop_top(0, 30);
        assert!(top >= down && top + ROW <= down + 300.0);
        // Going back to the start of an album shows its header.
        assert_eq!(geometry.scroll_to_reveal(1, 0, 3000.0, 300.0), Some(geometry.tops[1] - PAD_TOP));
        let up = geometry.scroll_to_reveal(0, 20, 3000.0, 300.0).expect("row 20 is above the viewport");
        assert!(up <= geometry.stop_top(0, 20));
    }

    #[test]
    fn a_jump_puts_the_playing_track_in_the_middle() {
        let geometry = open(&[40, 40]);
        let viewport = 300.0;
        // Far below: in the middle of the view.
        let goal = geometry.scroll_for_jump(0, 30, 0.0, viewport).expect("row 30 is out of view");
        let middle = geometry.stop_top(0, 30) + geometry.stop_height(0, 30) / 2.0 - goal;
        assert!((middle - viewport / 2.0).abs() < 1.0, "{middle}");
        // Shown well already: the view stays, and a centred row stays centred.
        assert_eq!(geometry.scroll_for_jump(0, 30, goal, viewport), None);
        // At the very start or end the middle is out of reach: as far as the list goes.
        assert_eq!(geometry.scroll_for_jump(0, 0, 500.0, viewport), Some(0.0));
        let last_stop = geometry.stops(1) - 1;
        let last = geometry.scroll_for_jump(1, last_stop, 0.0, viewport).expect("the last row is out of view");
        assert_eq!(last, geometry.max_scroll(viewport));
    }
}
