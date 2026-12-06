//! The queue: the albums that will play, each with its tracks.
//!
//! The list is virtualized like the grid: block and row positions are sums of fixed
//! heights, and only what intersects the viewport becomes elements.

use std::{ops::Range, sync::Arc};

use gpui::{
    AnyElement, Bounds, Context, Entity, EventEmitter, FontWeight, ObjectFit, Pixels, RenderImage, ScrollDelta,
    ScrollEvent, SharedString, Window, div, img, prelude::*, px,
};

use crate::{
    icon::{Icon, icon},
    images::ImageStore,
    motion::{Clock, Spring},
    scrollbar,
    sized::sized,
    theme::{self, Frame, Theme, radius, tabular, text},
    tint::{CoverColors, placeholder},
};

/// An album in the queue.
#[derive(Clone)]
pub struct QueueAlbum {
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
}

/// A track of an album in the queue.
#[derive(Clone, Debug, PartialEq)]
pub struct QueueTrack {
    /// The track number as shown.
    pub number: SharedString,
    /// The title.
    pub title: SharedString,
    /// The duration as shown.
    pub duration: SharedString,
}

/// What the user did in the queue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueueEvent {
    /// A track was clicked: play it.
    TrackActivated {
        /// The [`QueueAlbum::id`] of the entry.
        entry: u64,
        /// Index of the track in the entry's tracks.
        track: usize,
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
const COVER: f32 = 52.0;
const ROW: f32 = 25.0;
const WHEEL_LINE: f32 = 40.0;

/// Where blocks and rows are, from the track counts of the albums.
#[derive(Clone, Debug, Default, PartialEq)]
struct Geometry {
    /// Top of each block, and one more entry for the end of the content.
    tops: Vec<f32>,
    counts: Vec<usize>,
}

impl Geometry {
    fn new(counts: Vec<usize>) -> Self {
        let mut tops = Vec::with_capacity(counts.len() + 1);
        let mut top = PAD_TOP;
        for count in &counts {
            tops.push(top);
            top += Self::block_height(*count) + BLOCK_GAP;
        }
        tops.push(if counts.is_empty() { top } else { top - BLOCK_GAP + PAD_BOTTOM });
        Self { tops, counts }
    }

    fn block_height(tracks: usize) -> f32 {
        BLOCK_TOP + BLOCK_HEAD + tracks as f32 * ROW + BLOCK_BOTTOM
    }

    fn total(&self) -> f32 {
        self.tops.last().copied().unwrap_or(0.0)
    }

    fn max_scroll(&self, viewport: f32) -> f32 {
        (self.total() - viewport).max(0.0)
    }

    /// Top of a track row in content coordinates.
    fn row_top(&self, album: usize, track: usize) -> f32 {
        self.tops[album] + BLOCK_TOP + BLOCK_HEAD + track as f32 * ROW
    }

    /// The blocks that intersect the viewport.
    fn visible_blocks(&self, scroll: f32, viewport: f32) -> Range<usize> {
        let count = self.counts.len();
        let first = (0..count)
            .position(|block| self.tops[block] + Self::block_height(self.counts[block]) > scroll)
            .unwrap_or(count);
        let end = (first..count).find(|block| self.tops[*block] >= scroll + viewport).unwrap_or(count);
        first..end
    }

    /// The rows of a block that intersect the viewport.
    fn visible_rows(&self, album: usize, scroll: f32, viewport: f32) -> Range<usize> {
        let first_top = self.row_top(album, 0);
        let first = ((scroll - first_top) / ROW).floor().max(0.0) as usize;
        let end = ((scroll + viewport - first_top) / ROW).ceil().max(0.0) as usize;
        first.min(self.counts[album])..end.min(self.counts[album])
    }

    /// The scroll offset that brings a track into view with a little room around
    /// it, or `None` if it is in view.
    fn scroll_to_reveal(&self, album: usize, track: usize, scroll: f32, viewport: f32) -> Option<f32> {
        let top = self.row_top(album, track);
        let margin = 2.0 * ROW;
        let goal = if top - margin < scroll {
            // Near the start of an album show its header too.
            if track < 3 { self.tops[album] - PAD_TOP } else { top - margin }
        } else if top + ROW + margin > scroll + viewport {
            top + ROW + margin - viewport
        } else {
            return None;
        };
        Some(goal.clamp(0.0, self.max_scroll(viewport)))
    }
}

/// The queue view: a heading with the time left, and the albums below it.
pub struct QueueView {
    albums: Vec<QueueAlbum>,
    /// The playing track as `(entry id, track)`.
    playing: Option<(u64, usize)>,
    remaining: SharedString,
    geometry: Geometry,
    scroll: Spring,
    viewport: f32,
}

impl EventEmitter<QueueEvent> for QueueView {}

impl QueueView {
    /// An empty queue.
    pub fn new(cx: &mut Context<Self>) -> Self {
        cx.observe_global::<Theme>(|_, cx| cx.notify()).detach();
        Self {
            albums: Vec::new(),
            playing: None,
            remaining: SharedString::default(),
            geometry: Geometry::default(),
            scroll: Spring::rest(0.0),
            viewport: 0.0,
        }
    }

    /// Replaces the albums of the queue.
    pub fn set_albums(&mut self, albums: Vec<QueueAlbum>, cx: &mut Context<Self>) {
        for album in &albums {
            ImageStore::track_option(cx, album.cover.as_ref());
        }
        self.geometry = Geometry::new(albums.iter().map(|album| album.tracks.len()).collect());
        self.albums = albums;
        cx.notify();
    }

    /// Sets the cover of the entry with this id.
    pub fn set_cover(&mut self, entry: u64, cover: Arc<RenderImage>, cx: &mut Context<Self>) {
        if let Some(album) = self.albums.iter_mut().find(|album| album.id == entry) {
            ImageStore::track(cx, &cover);
            album.cover = Some(cover);
            cx.notify();
        }
    }

    fn position_of(&self, entry: u64) -> Option<usize> {
        self.albums.iter().position(|album| album.id == entry)
    }

    /// Marks the playing track as `(entry id, track)` and brings it into view.
    /// Tracks before it are shown as played.
    pub fn set_playing(&mut self, playing: Option<(u64, usize)>, cx: &mut Context<Self>) {
        if self.playing == playing {
            return;
        }
        self.playing = playing;
        if let Some((entry, track)) = playing
            && let Some(album) = self.position_of(entry)
            && self.viewport > 0.0
            && let Some(goal) = self.geometry.scroll_to_reveal(album, track, self.scroll.target(), self.viewport)
        {
            Clock::global(cx).spring_to(&mut self.scroll, goal, Spring::SCROLL);
        }
        cx.notify();
    }

    /// Sets the text at the right of the heading, such as `59:19 left`.
    pub fn set_remaining(&mut self, remaining: impl Into<SharedString>, cx: &mut Context<Self>) {
        let remaining = remaining.into();
        if self.remaining != remaining {
            self.remaining = remaining;
            cx.notify();
        }
    }

    fn on_scroll(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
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

    fn build(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let frame = Frame::begin(window, cx);
        let now = frame.now;
        let palette = frame.palette;
        let (width, height) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
        let playing = self.playing.and_then(|(entry, track)| Some((self.position_of(entry)?, track)));
        if self.viewport == 0.0
            && let Some((album, track)) = playing
        {
            // First layout: start with the playing track in view.
            let goal = self.geometry.scroll_to_reveal(album, track, 0.0, height).unwrap_or(0.0);
            self.scroll = Spring::rest(goal);
        }
        self.viewport = height;
        if self.scroll.settle(now) {
            window.request_animation_frame();
        }
        let scroll = self.scroll.value(now).clamp(0.0, self.geometry.max_scroll(height));

        let block_width = width - 2.0 * PAD_X;
        let mut content: Vec<AnyElement> = Vec::new();
        for block in self.geometry.visible_blocks(scroll, height) {
            let album = &self.albums[block];
            let top = self.geometry.tops[block] - scroll;
            let current = playing.is_some_and(|(playing, _)| playing == block);
            let entry = album.id;
            let mut cover = div()
                .size(px(COVER))
                .flex_none()
                .rounded(px(radius::COVER_SMALL))
                .bg(placeholder(album.colors.primary))
                .shadow(theme::drop_shadow(6.0, 16.0, -6.0, 0.7));
            if let Some(image) = &album.cover {
                cover = cover.child(
                    img(image.clone()).size(px(COVER)).rounded(px(radius::COVER_SMALL)).object_fit(ObjectFit::Cover),
                );
            }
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
                        .child(div().font_weight(FontWeight::SEMIBOLD).truncate().child(album.title.clone()))
                        .child(
                            div()
                                .text_size(px(text::SMALL.size))
                                .line_height(px(text::SMALL.line))
                                .text_color(palette.text_2)
                                .truncate()
                                .child(album.artist.clone()),
                        )
                        .child(
                            div()
                                .text_size(px(11.0))
                                .line_height(px(15.0))
                                .text_color(palette.text_3)
                                .font_features(tabular())
                                .truncate()
                                .child(album.detail.clone()),
                        ),
                );

            let mut element = div()
                .absolute()
                .left(px(PAD_X))
                .top(px(top))
                .w(px(block_width))
                .h(px(Geometry::block_height(album.tracks.len())))
                .rounded(px(14.0))
                .when(current, |block| block.bg(palette.white(0.055)))
                .child(head);

            for row in self.geometry.visible_rows(block, scroll, height) {
                let track = &album.tracks[row];
                let state = playing.filter(|(playing, _)| *playing == block).map(|(_, playing)| row.cmp(&playing));
                let is_playing = state == Some(std::cmp::Ordering::Equal);
                let past = state == Some(std::cmp::Ordering::Less);
                let dim = if past { palette.text_4 } else { palette.text_3 };
                let title_color = if is_playing {
                    palette.text
                } else if past {
                    palette.text_4
                } else {
                    palette.text_2
                };
                let number = div().w(px(16.0)).flex_none().flex().justify_end().text_size(px(11.5)).text_color(dim);
                let number = if is_playing {
                    number.child(icon(Icon::Playing, 12.0, palette.accent))
                } else {
                    number.child(track.number.clone())
                };
                let hover = palette.white(0.06);
                element = element.child(
                    div()
                        .id(("queue-track", block * 100_000 + row))
                        .absolute()
                        .left(px(4.0))
                        .top(px(BLOCK_TOP + BLOCK_HEAD + row as f32 * ROW))
                        .w(px(block_width - 8.0))
                        .h(px(ROW))
                        .px(px(8.0))
                        .flex()
                        .items_center()
                        .gap(px(9.0))
                        .rounded(px(radius::ROW))
                        .text_size(px(12.5))
                        .font_features(tabular())
                        .cursor_pointer()
                        .when(is_playing, |row| row.bg(palette.white(0.12)))
                        .when(!is_playing, |row| row.hover(move |style| style.bg(hover)))
                        .on_click(
                            cx.listener(move |_, _, _, cx| cx.emit(QueueEvent::TrackActivated { entry, track: row })),
                        )
                        .child(number)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_color(title_color)
                                .when(is_playing, |title| title.font_weight(FontWeight::SEMIBOLD))
                                .child(track.title.clone()),
                        )
                        .child(div().flex_none().text_size(px(11.5)).text_color(dim).child(track.duration.clone())),
                );
            }
            content.push(element.into_any_element());
        }

        if let Some(thumb) = scrollbar::thumb(height, self.geometry.total(), scroll) {
            content.push(scrollbar::bar(thumb, palette.white(0.16)).into_any_element());
        }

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
        div()
            .size_full()
            .flex()
            .flex_col()
            .font_family(frame.font.clone())
            .child(
                div()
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
                            .text_color(palette.text)
                            .child("Queue"),
                    )
                    .child(
                        div()
                            .text_size(px(text::SMALL.size))
                            .line_height(px(18.0))
                            .text_color(palette.text_3)
                            .font_features(tabular())
                            .child(self.remaining.clone()),
                    ),
            )
            .child(
                div()
                    .id("queue-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .on_scroll(cx.listener(Self::on_scroll))
                    .child(sized(move |bounds, window, cx| {
                        entity.update(cx, |this, cx| this.build(bounds, window, cx))
                    })),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_follow_each_other() {
        let geometry = Geometry::new(vec![10, 9]);
        let first = Geometry::block_height(10);
        assert_eq!(geometry.tops[0], PAD_TOP);
        assert_eq!(geometry.tops[1], PAD_TOP + first + BLOCK_GAP);
        assert_eq!(geometry.total(), geometry.tops[1] + Geometry::block_height(9) + PAD_BOTTOM);
        assert_eq!(geometry.row_top(1, 2), geometry.tops[1] + BLOCK_TOP + BLOCK_HEAD + 2.0 * ROW);
        assert_eq!(Geometry::new(Vec::new()).max_scroll(500.0), 0.0);
        assert_eq!(Geometry::default().total(), 0.0);
    }

    #[test]
    fn only_blocks_and_rows_in_the_viewport_are_visible() {
        let geometry = Geometry::new(vec![40, 40, 40]);
        assert_eq!(geometry.visible_blocks(0.0, 300.0), 0..1);
        let second = geometry.tops[1];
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
    fn playing_track_is_brought_into_view() {
        let geometry = Geometry::new(vec![40, 40]);
        assert_eq!(geometry.scroll_to_reveal(0, 1, 0.0, 300.0), None);
        let down = geometry.scroll_to_reveal(0, 30, 0.0, 300.0).expect("row 30 is below the viewport");
        let top = geometry.row_top(0, 30);
        assert!(top >= down && top + ROW <= down + 300.0);
        // Going back to the start of an album shows its header.
        assert_eq!(geometry.scroll_to_reveal(1, 0, 3000.0, 300.0), Some(geometry.tops[1] - PAD_TOP));
        let up = geometry.scroll_to_reveal(0, 20, 3000.0, 300.0).expect("row 20 is above the viewport");
        assert!(up <= geometry.row_top(0, 20));
    }
}
