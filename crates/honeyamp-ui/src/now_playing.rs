//! The left panel: the playing track with its cover, its format, links, and the
//! lyrics below.

use std::{rc::Rc, sync::Arc};

use gpui::{
    AnyView, App, FontWeight, IntoElement, ObjectFit, RenderImage, SharedString, StyleRefinement, Window, div, img,
    linear_color_stop, linear_gradient, prelude::*, px,
};

use crate::{
    controls::{Chip, LinkChip, palette},
    images::ImageStore,
    theme::{Theme, radius, size, text},
    tint::{CoverColors, placeholder},
};

/// Height of the cover area, text included.
const HERO: f32 = 322.0;

type LinkHandler = Rc<dyn Fn(&mut Window, &mut App)>;

/// The content of the left panel.
///
/// The cover should come from [`crate::images::hero`], which makes it square and lets
/// it dissolve towards its bottom edge; the title lies over that part.
#[derive(IntoElement)]
pub struct NowPlaying {
    cover: Option<Arc<RenderImage>>,
    full_cover: Option<Arc<RenderImage>>,
    colors: CoverColors,
    title: SharedString,
    artist: SharedString,
    album: SharedString,
    format: Option<SharedString>,
    links: Vec<(SharedString, LinkHandler)>,
    lyrics: Option<AnyView>,
}

impl NowPlaying {
    /// The panel for a track. `album` is the line under the artist, such as
    /// `Album · 1990`.
    pub fn new(
        title: impl Into<SharedString>,
        artist: impl Into<SharedString>,
        album: impl Into<SharedString>,
        colors: CoverColors,
    ) -> Self {
        Self {
            cover: None,
            full_cover: None,
            colors,
            title: title.into(),
            artist: artist.into(),
            album: album.into(),
            format: None,
            links: Vec::new(),
            lyrics: None,
        }
    }

    /// Sets the cover.
    pub fn cover(mut self, cover: Option<Arc<RenderImage>>) -> Self {
        self.cover = cover;
        self
    }

    /// Sets the cover as it is, without the dissolving edge: shown whole and with the
    /// text under it while there are no lyrics to fill the panel.
    pub fn full_cover(mut self, cover: Option<Arc<RenderImage>>) -> Self {
        self.full_cover = cover;
        self
    }

    /// Shows the format of the track in a chip, such as `Opus 48 kHz 156 kbps`.
    pub fn format(mut self, format: impl Into<SharedString>) -> Self {
        self.format = Some(format.into());
        self
    }

    /// Adds a link chip that calls `open` when clicked.
    pub fn link(mut self, label: impl Into<SharedString>, open: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.links.push((label.into(), Rc::new(open)));
        self
    }

    /// Shows a lyrics view in the rest of the panel.
    pub fn lyrics(mut self, lyrics: Option<AnyView>) -> Self {
        self.lyrics = lyrics;
        self
    }
}

impl RenderOnce for NowPlaying {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let palette = palette(window, cx);
        ImageStore::track_option(cx, self.cover.as_ref());
        ImageStore::track_option(cx, self.full_cover.as_ref());
        let theme = Theme::global(cx);
        let width = size::LEFT_PANEL - 2.0;
        // The panel clips to a rectangle, so the cover rounds its own top corners.
        let corner = radius::CARD - 1.0;
        let text_block = div()
            .child(
                div()
                    .font_family(theme.display_font_family())
                    .font_weight(FontWeight::BOLD)
                    .text_size(px(text::HERO.size))
                    .line_height(px(text::HERO.line))
                    .text_color(palette.text)
                    .line_clamp(2)
                    .child(self.title),
            )
            .child(
                div()
                    .mt(px(5.0))
                    .text_size(px(text::BODY.size))
                    .line_height(px(18.0))
                    .text_color(palette.text_2)
                    .truncate()
                    .child(self.artist),
            )
            .child(
                div()
                    .text_size(px(text::BODY.size))
                    .line_height(px(18.0))
                    .text_color(palette.text_3)
                    .truncate()
                    .child(self.album),
            );

        let mut chips = div().flex().flex_wrap().flex_none().gap(px(6.0)).px(px(20.0)).pt(px(12.0));
        if let Some(format) = self.format {
            chips = chips.child(Chip::new(format));
        }
        for (index, (label, open)) in self.links.into_iter().enumerate() {
            chips = chips.child(LinkChip::new(("link", index), label).on_click(move |_, window, cx| open(window, cx)));
        }

        // Without lyrics the cover is shown whole, as large as the panel allows, and the
        // text goes under it.
        if self.lyrics.is_none()
            && let Some(full) = self.full_cover
        {
            return div()
                .size_full()
                .flex()
                .flex_col()
                // In a wider panel (one shown in place of the grid) the column stays
                // as wide as the side panel, in the middle.
                .items_center()
                .font_family(theme.font_family())
                .child(
                    img(full)
                        .flex_none()
                        .size(px(width))
                        .rounded_t(px(corner))
                        .object_fit(ObjectFit::Cover)
                        .bg(placeholder(self.colors.primary)),
                )
                .child(text_block.flex_none().w(px(width)).px(px(20.0)).pt(px(18.0)))
                .child(chips.w(px(width)))
                .into_any_element();
        }

        let cover = match self.cover {
            Some(image) => img(image)
                .absolute()
                .top_0()
                .left_0()
                .size(px(width))
                .rounded_t(px(corner))
                .object_fit(ObjectFit::Cover)
                .into_any_element(),
            None => {
                let tint = placeholder(self.colors.primary);
                div()
                    .absolute()
                    .top_0()
                    .left_0()
                    .size(px(width))
                    .rounded_t(px(corner))
                    .bg(linear_gradient(
                        180.0,
                        linear_color_stop(tint, 0.3),
                        linear_color_stop(gpui::Rgba { a: 0.0, ..tint }, 1.0),
                    ))
                    .into_any_element()
            }
        };

        let hero = div()
            .w(px(width))
            .h(px(HERO))
            .flex_none()
            .relative()
            .child(cover)
            .child(text_block.absolute().left(px(20.0)).right(px(20.0)).bottom_0());

        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .font_family(theme.font_family())
            .child(hero)
            .child(chips.w(px(width)))
            .when_some(self.lyrics, |panel, lyrics| {
                panel.child(
                    div()
                        .w_full()
                        .flex_1()
                        .min_h_0()
                        .mt(px(14.0))
                        .child(lyrics.cached(StyleRefinement::default().size_full())),
                )
            })
            .into_any_element()
    }
}
