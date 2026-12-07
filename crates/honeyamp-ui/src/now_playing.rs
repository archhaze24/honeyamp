//! The left panel: the playing track with its cover, its artists and album as links,
//! its format, and the lyrics below.
//!
//! The panel lays itself out for the room it is given. As a side panel the cover
//! fills its top and dissolves into it, the track lying over that part. As the main
//! screen of a narrow window the cover stands beside the track in a header with the
//! lyrics below, and in a wide, short window the cover and the track make a column
//! beside the lyrics. A cover is never drawn larger than its image has pixels for.
//! When the track changes, the old cover and text fade out while the new ones fade in
//! ([`NowPlaying::previous`]); when the layout changes with the window, the new one
//! fades in.

use std::{rc::Rc, sync::Arc};

use gpui::{
    AnyElement, AnyView, App, Div, FontWeight, IntoElement, ObjectFit, RenderImage, SharedString, StyleRefinement,
    Window, div, img, linear_color_stop, linear_gradient, prelude::*, px,
};

use crate::{
    album_grid::MetaPart,
    controls::{Chip, palette},
    icon::{Icon, icon},
    images::ImageStore,
    lyrics::{LyricsStyle, lyrics_note},
    marquee::marquee,
    motion::{Clock, Motion, Time},
    sized::sized,
    theme::{self, TextSize, Theme, radius, size, text},
    tint::{CoverColors, Palette, placeholder},
};

/// Height of the cover area of a side panel, text included.
const HERO: f32 = 322.0;
/// From this width on the panel is the main screen of the window.
const WIDE: f32 = size::LEFT_PANEL + 60.0;
/// From this ratio of width to height on, the main screen shows two columns.
const COLUMNS_ASPECT: f32 = 1.2;
/// The largest cover of the header, and of the column.
const HEADER_COVER: f32 = 300.0;
const COLUMN_COVER: f32 = 360.0;
/// Space around the content of the main screen.
const MARGIN: f32 = 28.0;

/// How far the pill of a hovered or selected link reaches beyond its text.
pub const LINK_PAD: f32 = 4.0;

/// Called with the owner's id of a link ([`MetaPart::link`]) that was clicked.
pub type LinkHandler = Rc<dyn Fn(u64, &mut Window, &mut App)>;

/// Called with the address of a [`WebLink`] that was clicked.
pub type WebLinkHandler = Rc<dyn Fn(&SharedString, &mut Window, &mut App)>;

/// A link of the playing track to a page elsewhere, such as its artist on a music
/// database: a small button under the track.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebLink {
    /// What the button says: `Lyrics on Genius`.
    pub label: SharedString,
    /// Where it leads.
    pub url: SharedString,
}

/// What the panel shows of a track.
#[derive(Clone)]
pub struct PanelTrack {
    /// The title.
    pub title: SharedString,
    /// The artists, as text and links: `Artist feat. Guest`, each name a link.
    pub artists: Vec<MetaPart>,
    /// The line under them: the album and its year, as text and links.
    pub album: Vec<MetaPart>,
    /// The cover's colours, shown until the cover arrives.
    pub colors: CoverColors,
    /// The cover of the side panel, from [`crate::images::hero`]: square, dissolving
    /// towards its bottom edge, where the title lies over it.
    pub cover: Option<Arc<RenderImage>>,
    /// The cover as it is, as large as the library keeps it, for the main screen.
    pub full: Option<Arc<RenderImage>>,
    /// The format chip, such as `Opus 48 kHz 156 kbps`, when it is shown.
    pub format: Option<SharedString>,
}

impl PanelTrack {
    /// A track shown only by its title, without links, covers or format: `Nothing
    /// playing`.
    pub fn plain(title: impl Into<SharedString>, colors: CoverColors) -> Self {
        Self {
            title: title.into(),
            artists: Vec::new(),
            album: Vec::new(),
            colors,
            cover: None,
            full: None,
            format: None,
        }
    }
}

/// The content of the left panel.
#[derive(IntoElement)]
pub struct NowPlaying {
    track: PanelTrack,
    /// The track before, fading out, with how far the change has come (0 to 1).
    previous: Option<(PanelTrack, f32)>,
    lyrics: Option<AnyView>,
    note: Option<SharedString>,
    link_cursor: Option<usize>,
    on_link: Option<LinkHandler>,
    web_links: Vec<WebLink>,
    on_web_link: Option<WebLinkHandler>,
}

impl NowPlaying {
    /// The panel for a track.
    pub fn new(track: PanelTrack) -> Self {
        Self {
            track,
            previous: None,
            lyrics: None,
            note: None,
            link_cursor: None,
            on_link: None,
            web_links: Vec::new(),
            on_web_link: None,
        }
    }

    /// Shows the track's links to pages elsewhere as a row of small buttons under it;
    /// a click calls `handler` with the address.
    pub fn web_links(
        mut self,
        links: Vec<WebLink>,
        handler: impl Fn(&SharedString, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.web_links = links;
        self.on_web_link = Some(Rc::new(handler));
        self
    }

    /// The track that was shown before, fading out as the change runs from 0 to 1.
    pub fn previous(mut self, previous: Option<(PanelTrack, f32)>) -> Self {
        self.previous = previous.filter(|(_, change)| *change < 1.0);
        self
    }

    /// Shows a lyrics view in the rest of the panel.
    pub fn lyrics(mut self, lyrics: Option<AnyView>) -> Self {
        self.lyrics = lyrics;
        self
    }

    /// A quiet line in place of the lyrics, such as `No lyrics`.
    pub fn note(mut self, note: Option<SharedString>) -> Self {
        self.note = note;
        self
    }

    /// Marks the link under the keyboard cursor, counted among the links of the
    /// artists, then those of the album line.
    pub fn link_cursor(mut self, cursor: Option<usize>) -> Self {
        self.link_cursor = cursor;
        self
    }

    /// Calls `handler` with the id of a link that is clicked.
    pub fn on_link(mut self, handler: impl Fn(u64, &mut Window, &mut App) + 'static) -> Self {
        self.on_link = Some(Rc::new(handler));
        self
    }
}

/// How the panel is laid out for the room it has.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Shape {
    /// A side panel: the cover at the top, the lyrics below.
    Panel,
    /// The main screen of a narrow window: the cover beside the track at the top, the
    /// lyrics below.
    Header,
    /// The main screen of a short, wide window: the cover over the track on the left,
    /// the lyrics on the right.
    Columns,
}

impl Shape {
    /// The layout for a panel `width` by `height`.
    fn of(width: f32, height: f32) -> Self {
        if width < WIDE {
            Shape::Panel
        } else if width > height * COLUMNS_ASPECT {
            Shape::Columns
        } else {
            Shape::Header
        }
    }
}

/// The side of the cover on the main screen: as large as the layout wants, up to its
/// cap, and never larger than the image has pixels for at the window's scale.
fn cover_side(shape: Shape, width: f32, height: f32, image: Option<&Arc<RenderImage>>, scale: f32) -> f32 {
    let wanted = match shape {
        Shape::Panel => size::LEFT_PANEL - 2.0,
        Shape::Header => (width * 0.4).min(HEADER_COVER),
        Shape::Columns => (height * 0.55).min(width * 0.4).min(COLUMN_COVER),
    };
    let pixels = image.map(|image| {
        let size = image.size(0);
        size.width.0.min(size.height.0).max(0) as f32 / scale.max(1.0)
    });
    match pixels {
        Some(pixels) if pixels >= 1.0 => wanted.min(pixels),
        _ => wanted,
    }
}

/// When the layout last changed, so that the new one fades in.
struct LayoutState {
    shape: Shape,
    since: Time,
}

/// A row of text and links: the links hover like those of an open album, the one
/// under the keyboard cursor is marked, and a click calls `on_link`. `first` is the
/// count of links before this row, for the cursor.
pub fn link_row(
    id: &'static str,
    parts: &[MetaPart],
    first: usize,
    cursor: Option<usize>,
    on_link: Option<LinkHandler>,
    palette: &Palette,
) -> Div {
    let hover = palette.white(0.12);
    // The row reaches past the text by the links' padding on both sides, so that a
    // link's pill at either end is not cut while the text stays where it was.
    let mut row = div().flex().items_center().overflow_hidden().whitespace_nowrap().px(px(LINK_PAD)).mx(px(-LINK_PAD));
    let mut link_index = first;
    for (index, part) in parts.iter().enumerate() {
        row = row.child(match (part.link, on_link.clone()) {
            (Some(link), Some(handler)) => {
                let under_cursor = cursor == Some(link_index);
                link_index += 1;
                div()
                    .id((id, index))
                    .flex_none()
                    .px(px(LINK_PAD))
                    .mx(px(-LINK_PAD))
                    .rounded(px(5.0))
                    .cursor_pointer()
                    .when(under_cursor, |link| link.bg(palette.white(0.2)).text_color(palette.text))
                    .hover(move |style| style.bg(hover))
                    .on_click(move |_, window, cx| handler(link, window, cx))
                    .child(part.text.clone())
                    .into_any_element()
            }
            _ => div().flex_none().child(part.text.clone()).into_any_element(),
        });
    }
    row
}

/// The track's links to pages elsewhere: small quiet buttons with the arrow of a link,
/// wrapping onto a second line when they do not fit.
fn web_link_row(links: &[WebLink], on_click: Option<WebLinkHandler>, palette: &Palette) -> Div {
    let hover = palette.white(0.12);
    let hover_text = palette.text_2;
    div().flex().flex_wrap().flex_none().gap(px(6.0)).pt(px(10.0)).children(links.iter().enumerate().map(
        |(index, link)| {
            let url = link.url.clone();
            let on_click = on_click.clone();
            div()
                .id(("web-link", index))
                .h(px(22.0))
                .px(px(9.0))
                .flex()
                .flex_none()
                .items_center()
                .gap(px(5.0))
                .rounded_full()
                .bg(palette.white(0.06))
                .text_size(px(11.0))
                .line_height(px(text::TINY.line))
                .text_color(palette.text_3)
                .cursor_pointer()
                .hover(move |style| style.bg(hover).text_color(hover_text))
                .when_some(on_click, |button, on_click| {
                    button.on_click(move |_, window, cx| on_click(&url, window, cx))
                })
                .child(icon(Icon::Link, 10.0, palette.text_3))
                .child(link.label.clone())
        },
    ))
}

/// The type of the track's text in each layout: the title, and the lines under it.
fn type_of(shape: Shape) -> (TextSize, TextSize) {
    match shape {
        Shape::Panel => (text::HERO, text::BODY),
        Shape::Header | Shape::Columns => (text::DISPLAY, text::TITLE),
    }
}

impl RenderOnce for NowPlaying {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let palette = palette(window, cx);
        for track in std::iter::once(&self.track).chain(self.previous.as_ref().map(|(track, _)| track)) {
            ImageStore::track_option(cx, track.cover.as_ref());
            ImageStore::track_option(cx, track.full.as_ref());
        }
        let theme = Theme::global(cx);
        let (font, display) = (theme.font_family(), theme.display_font_family());
        sized(move |bounds, window, cx| {
            let (width, height) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
            let shape = Shape::of(width, height);
            // A new layout fades in, so that a resize across a breakpoint does not jump.
            let clock = Clock::global(cx);
            let now = clock.now();
            let state =
                window.use_keyed_state("now-playing-layout", cx, |_, _| LayoutState { shape, since: Time(f64::MIN) });
            let since = state.update(cx, |state, _| {
                if state.shape != shape {
                    state.shape = shape;
                    state.since = now;
                }
                state.since
            });
            let arrival = (now.since(since) / Motion::FADE.seconds).min(1.0);
            if arrival < 1.0 {
                crate::debug::animate(window, cx, "left panel cover");
            }
            let scale = window.scale_factor();
            let change = self.previous.as_ref().map_or(1.0, |(_, change)| *change);
            let links = (self.link_cursor, self.on_link.clone());
            let tracks: Vec<(&PanelTrack, f32, bool)> = self
                .previous
                .iter()
                .map(|(track, _)| (track, 1.0 - change, false))
                .chain(std::iter::once((&self.track, change, true)))
                .collect();

            // A note in place of the lyrics fades in softly from when it first shows.
            let note_shown = self.note.as_ref().map(|_| {
                let state = window.use_keyed_state("now-playing-note", cx, |_, _| now);
                let since = *state.read(cx);
                let shown = (now.since(since) / Motion::NOTE.seconds).min(1.0);
                if shown < 1.0 {
                    crate::debug::animate(window, cx, "left panel note");
                }
                Motion::NOTE.easing.apply(shown)
            });
            let lyrics = |area: Div| match (self.lyrics.clone(), self.note.clone()) {
                (Some(lyrics), _) => Some(area.child(lyrics.cached(StyleRefinement::default().size_full()))),
                // Set like the current line of the lyrics it stands for, in the middle
                // of their place.
                (None, Some(note)) => Some(
                    area.relative().child(
                        lyrics_note(note, LyricsStyle::panel(), width, palette.text, (font.clone(), display.clone()))
                            .opacity(change * note_shown.unwrap_or(1.0)),
                    ),
                ),
                (None, None) => None,
            };
            let format = |width: Option<f32>| {
                self.track.format.clone().map(|format| {
                    div()
                        .flex()
                        .flex_none()
                        .pt(px(12.0))
                        .when_some(width, |row, width| row.w(px(width)))
                        .child(Chip::new(format))
                })
            };
            // The links go with the format chip: quiet, under the track, in its column.
            let web_links = |width: Option<f32>| {
                (!self.web_links.is_empty()).then(|| {
                    web_link_row(&self.web_links, self.on_web_link.clone(), &palette)
                        .when_some(width, |row, width| row.w(px(width)))
                })
            };
            let root = div().w(px(width)).h(px(height)).font_family(font.clone()).opacity(arrival);

            match shape {
                Shape::Panel => {
                    let side = cover_side(shape, width, height, None, scale);
                    let mut hero = div().w(px(side)).h(px(HERO)).flex_none().relative();
                    for (track, opacity, current) in &tracks {
                        hero = hero.child(hero_cover(track, side, *opacity));
                        let links = if *current { links.clone() } else { (None, None) };
                        let id = if *current { "title" } else { "previous-title" };
                        hero = hero.child(
                            track_text(id, track, shape, &display, links, &palette)
                                .absolute()
                                .left(px(20.0))
                                .right(px(20.0))
                                .bottom_0()
                                .opacity(*opacity),
                        );
                    }
                    root.flex()
                        .flex_col()
                        .items_center()
                        .child(hero)
                        .children(format(Some(side)).map(|row| row.px(px(20.0))))
                        .children(web_links(Some(side)).map(|row| row.px(px(20.0))))
                        .children(lyrics(div().w_full().flex_1().min_h_0().mt(px(14.0))))
                        .into_any_element()
                }
                Shape::Header => {
                    let image = self.track.full.as_ref();
                    let side = cover_side(shape, width, height, image, scale);
                    let mut covers = div().size(px(side)).flex_none().relative();
                    let mut texts = div().flex_1().min_w_0().relative().h(px(side));
                    for (track, opacity, current) in &tracks {
                        covers = covers.child(full_cover(track, side, *opacity));
                        let links = if *current { links.clone() } else { (None, None) };
                        let id = if *current { "title" } else { "previous-title" };
                        texts = texts.child(
                            track_text(id, track, shape, &display, links, &palette)
                                .absolute()
                                .top_0()
                                .left_0()
                                .right_0()
                                .opacity(*opacity),
                        );
                    }
                    root.flex()
                        .flex_col()
                        .px(px(MARGIN))
                        .pt(px(MARGIN))
                        .child(div().flex().flex_none().gap(px(24.0)).child(covers).child(texts.pt(px(4.0))))
                        .children(format(None))
                        .children(web_links(None))
                        .children(lyrics(div().w_full().flex_1().min_h_0().mt(px(18.0))))
                        .into_any_element()
                }
                Shape::Columns => {
                    let image = self.track.full.as_ref();
                    let side = cover_side(shape, width, height, image, scale);
                    let mut covers = div().size(px(side)).flex_none().relative();
                    let (title, line) = type_of(shape);
                    let text_height = title.line + 2.0 * (line.line + 1.0) + 8.0;
                    let mut texts = div().w(px(side)).h(px(text_height)).flex_none().relative().mt(px(18.0));
                    for (track, opacity, current) in &tracks {
                        covers = covers.child(full_cover(track, side, *opacity));
                        let links = if *current { links.clone() } else { (None, None) };
                        let id = if *current { "title" } else { "previous-title" };
                        texts = texts.child(
                            track_text(id, track, shape, &display, links, &palette)
                                .absolute()
                                .top_0()
                                .left_0()
                                .right_0()
                                .opacity(*opacity),
                        );
                    }
                    root.flex()
                        .items_center()
                        .gap(px(40.0))
                        .px(px(MARGIN + 12.0))
                        .child(
                            div()
                                .flex_none()
                                .flex()
                                .flex_col()
                                .child(covers)
                                .child(texts)
                                .children(format(Some(side)))
                                .children(web_links(Some(side))),
                        )
                        .children(lyrics(div().flex_1().min_w_0().h_full().py(px(24.0))))
                        .into_any_element()
                }
            }
        })
    }
}

/// The dissolving cover of a side panel, at `opacity`: the cover itself, or a wash of
/// its colour fading down while it is missing. The panel clips to a rectangle, so the
/// cover rounds its own top corners.
fn hero_cover(track: &PanelTrack, side: f32, opacity: f32) -> AnyElement {
    let corner = px(radius::CARD - 1.0);
    match &track.cover {
        Some(image) => img(image.clone())
            .absolute()
            .top_0()
            .left_0()
            .size(px(side))
            .object_fit(ObjectFit::Cover)
            .rounded_t(corner)
            .opacity(opacity)
            .into_any_element(),
        None => {
            let tint = placeholder(track.colors.primary);
            div()
                .absolute()
                .top_0()
                .left_0()
                .size(px(side))
                .rounded_t(corner)
                .opacity(opacity)
                .bg(linear_gradient(
                    180.0,
                    linear_color_stop(tint, 0.3),
                    linear_color_stop(gpui::Rgba { a: 0.0, ..tint }, 1.0),
                ))
                .into_any_element()
        }
    }
}

/// The whole cover of the main screen, rounded and lifted off the ground, at
/// `opacity`; its colour while it is missing.
fn full_cover(track: &PanelTrack, side: f32, opacity: f32) -> AnyElement {
    let corner = px(radius::CARD);
    div()
        .absolute()
        .inset_0()
        .rounded(corner)
        .bg(placeholder(track.colors.primary))
        .shadow(theme::drop_shadow(24.0, 60.0, -20.0, 0.8))
        .opacity(opacity)
        .when_some(track.full.clone(), |cover, image| {
            cover.child(img(image).size(px(side)).rounded(corner).object_fit(ObjectFit::Cover))
        })
        .into_any_element()
}

/// The title, artists and album line of a track; `id` tells the scrolling title of
/// the track apart from that of the track fading out. `links` is the cursor among
/// the links and what a click on one calls, for the track that stays.
fn track_text(
    id: &'static str,
    track: &PanelTrack,
    shape: Shape,
    display: &SharedString,
    links: (Option<usize>, Option<LinkHandler>),
    palette: &Palette,
) -> Div {
    let (title, line) = type_of(shape);
    let (cursor, on_link) = links;
    let artist_links = track.artists.iter().filter(|part| part.link.is_some()).count();
    div()
        .child(
            div()
                .h(px(title.line))
                .font_family(display.clone())
                .font_weight(FontWeight::BOLD)
                .text_size(px(title.size))
                .line_height(px(title.line))
                .text_color(palette.text)
                .child(marquee(id, track.title.clone())),
        )
        .child(
            link_row("artist-link", &track.artists, 0, cursor, on_link.clone(), palette)
                .mt(px(if shape == Shape::Panel { 5.0 } else { 8.0 }))
                .text_size(px(line.size))
                .line_height(px(line.line + 1.0))
                .text_color(palette.text_2),
        )
        .child(
            link_row("album-link", &track.album, artist_links, cursor, on_link, palette)
                .text_size(px(line.size))
                .line_height(px(line.line + 1.0))
                .text_color(palette.text_3),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_layout_follows_the_room() {
        assert_eq!(Shape::of(size::LEFT_PANEL, 900.0), Shape::Panel);
        assert_eq!(Shape::of(720.0, 900.0), Shape::Header);
        assert_eq!(Shape::of(730.0, 520.0), Shape::Columns);
    }

    #[test]
    fn a_cover_is_never_drawn_larger_than_its_pixels() {
        // Without an image the layout decides alone, up to its cap.
        assert_eq!(cover_side(Shape::Header, 720.0, 900.0, None, 2.0), 288.0);
        assert_eq!(cover_side(Shape::Header, 2000.0, 2400.0, None, 2.0), HEADER_COVER);
        assert!(cover_side(Shape::Columns, 1400.0, 900.0, None, 2.0) <= COLUMN_COVER);
        // A 400-pixel cover on a screen of two device pixels per point: 200 points.
        let image = crate::images::render_image(400, 400, vec![0; 400 * 400 * 4]).expect("an image");
        assert_eq!(cover_side(Shape::Header, 720.0, 900.0, Some(&image), 2.0), 200.0);
        assert_eq!(cover_side(Shape::Header, 720.0, 900.0, Some(&image), 1.0), 288.0);
    }
}
