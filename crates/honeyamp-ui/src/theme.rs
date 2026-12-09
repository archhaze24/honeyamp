//! Design tokens and the window's current colours.
//!
//! Sizes, radii and type sizes are constants. Colours live in the [`Theme`] global: a
//! [`Palette`] that follows the cover of the playing album, with a cross-fade whenever
//! the tint changes. Views read it once per frame through [`Frame::begin`].

use std::sync::{Arc, LazyLock};

use gpui::{App, BorrowAppContext, BoxShadow, FontFeatures, Global, Rgba, SharedString, Window, point, px};

use crate::{
    motion::{Clock, Motion, Time, Tween},
    tint::{CoverColors, Palette},
};

/// The bundled text family.
pub const DEFAULT_FONT: &str = "Inter";
/// The bundled family for large headings: the same design with tighter spacing.
pub const DEFAULT_DISPLAY_FONT: &str = "Inter Display";

/// Corner radii, in logical pixels.
pub mod radius {
    /// Glass panels.
    pub const CARD: f32 = 18.0;
    /// The player bar and the search popup.
    pub const BAR: f32 = 22.0;
    /// Covers in the grid and the large cover of an open album.
    pub const COVER: f32 = 12.0;
    /// The small covers of the queue.
    pub const COVER_SMALL: f32 = 9.0;
    /// The covers of search results.
    pub const COVER_TINY: f32 = 7.0;
    /// Rows of a list: tracks, search results.
    pub const ROW: f32 = 8.0;
    /// Key caps.
    pub const KEY: f32 = 5.0;
}

/// Fixed sizes of the window layout, in logical pixels.
pub mod size {
    /// The gap between panels and around the window content.
    pub const GAP: f32 = 12.0;
    /// The height of the title bar strip.
    pub const TITLE_BAR: f32 = 44.0;
    /// The height of the player bar.
    pub const PLAYER_BAR: f32 = 92.0;
    /// The width of the left panel.
    pub const LEFT_PANEL: f32 = 284.0;
    /// The width of the right panel.
    pub const RIGHT_PANEL: f32 = 300.0;
    /// Room kept free for the macOS window buttons at the left of the title bar.
    pub const TRAFFIC_LIGHTS: f32 = 76.0;
    /// The width of the Windows window buttons at the right of the title bar.
    pub const WINDOW_BUTTONS: f32 = 3.0 * 46.0;
}

/// A font size with its line height, in logical pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextSize {
    /// Font size.
    pub size: f32,
    /// Line height.
    pub line: f32,
}

/// The type scale.
pub mod text {
    use super::TextSize;

    /// Key caps and the smallest labels.
    pub const TINY: TextSize = TextSize { size: 10.5, line: 14.0 };
    /// Durations, counters and secondary lines in dense lists.
    pub const SMALL: TextSize = TextSize { size: 12.0, line: 16.0 };
    /// The default size: lists, tabs, buttons.
    pub const BODY: TextSize = TextSize { size: 13.0, line: 17.0 };
    /// Lyric lines around the current one.
    pub const LYRIC: TextSize = TextSize { size: 14.5, line: 20.0 };
    /// Panel headings and the title in the player bar.
    pub const TITLE: TextSize = TextSize { size: 17.0, line: 22.0 };
    /// The current lyric line.
    pub const LYRIC_CURRENT: TextSize = TextSize { size: 19.0, line: 24.0 };
    /// The title of an open album.
    pub const HEADING: TextSize = TextSize { size: 25.0, line: 30.0 };
    /// The track title over the cover in the left panel.
    pub const HERO: TextSize = TextSize { size: 27.0, line: 30.0 };
    /// The track title when the left panel is the main screen of a narrow window.
    pub const DISPLAY: TextSize = TextSize { size: 38.0, line: 44.0 };
}

/// How far below the top of its line box GPUI draws the baseline of text in `family`
/// at `text`'s size and line height: it centres the glyphs' ascent and descent in the
/// line.
pub fn baseline(window: &Window, family: &SharedString, text: TextSize) -> f32 {
    let system = window.text_system();
    let font = system.resolve_font(&gpui::font(family.clone()));
    f32::from(system.baseline_offset(font, px(text.size), px(text.line)))
}

/// How far down to move a line of `follow` text (with a relative offset, which leaves
/// the layout alone) for its baseline to meet that of the `lead` text beside it, when
/// both line boxes are centred in their row (`items_center`). Layout knows no baselines:
/// `items_baseline` lines up the bottoms of the boxes instead, so a smaller grey
/// subtitle beside a title sits low unless it is placed from the font's metrics.
pub fn baseline_shift(window: &Window, family: &SharedString, lead: TextSize, follow: TextSize) -> f32 {
    let centred = |text: TextSize| baseline(window, family, text) - text.line / 2.0;
    centred(lead) - centred(follow)
}

/// The font feature set for numbers that must not jitter: times, track numbers.
pub fn tabular() -> FontFeatures {
    static TABULAR: LazyLock<Arc<Vec<(String, u32)>>> = LazyLock::new(|| Arc::new(vec![("tnum".into(), 1)]));
    FontFeatures(TABULAR.clone())
}

/// A soft drop shadow below an element, like CSS `0 <y> <blur> <spread> rgba(0,0,0,<alpha>)`.
pub fn drop_shadow(y: f32, blur: f32, spread: f32, alpha: f32) -> Vec<BoxShadow> {
    vec![BoxShadow {
        color: Rgba { r: 0.0, g: 0.0, b: 0.0, a: alpha }.into(),
        offset: point(px(0.0), px(y)),
        blur_radius: px(blur),
        spread_radius: px(spread),
        inset: false,
    }]
}

/// A glow of the given colour around an element.
pub fn glow(color: Rgba, blur: f32, spread: f32) -> Vec<BoxShadow> {
    vec![BoxShadow {
        color: color.into(),
        offset: point(px(0.0), px(0.0)),
        blur_radius: px(blur),
        spread_radius: px(spread),
        inset: false,
    }]
}

/// The look shared by every window: fonts and the tint.
pub struct Theme {
    font_family: SharedString,
    display_font_family: SharedString,
    tint_enabled: bool,
    colors: Option<CoverColors>,
    from: Palette,
    to: Palette,
    transition: Tween,
}

impl Global for Theme {}

impl Default for Theme {
    fn default() -> Self {
        Self {
            font_family: DEFAULT_FONT.into(),
            display_font_family: DEFAULT_DISPLAY_FONT.into(),
            tint_enabled: true,
            colors: None,
            from: Palette::neutral(),
            to: Palette::neutral(),
            transition: Tween::fixed(1.0),
        }
    }
}

impl Theme {
    /// The theme installed by [`crate::init`].
    pub fn global(cx: &App) -> &Theme {
        cx.global::<Theme>()
    }

    /// The colours at `now`: mid-way between two palettes while the tint changes.
    pub fn palette(&self, now: Time) -> Palette {
        if self.transition.done(now) { self.to } else { self.from.lerp(&self.to, self.transition.value(now)) }
    }

    /// The palette of the current cover, before applying the window's cross-fade.
    pub(crate) fn target_palette(&self) -> Palette {
        self.to
    }

    /// Whether the colours are still changing at `now`.
    pub fn is_animating(&self, now: Time) -> bool {
        !self.transition.done(now)
    }

    /// The family used for text.
    pub fn font_family(&self) -> SharedString {
        self.font_family.clone()
    }

    /// The family used for large headings.
    pub fn display_font_family(&self) -> SharedString {
        self.display_font_family.clone()
    }

    /// Whether covers tint the window.
    pub fn tint_enabled(&self) -> bool {
        self.tint_enabled
    }

    /// The cover colours the window follows, if any.
    pub fn tint(&self) -> Option<CoverColors> {
        self.colors
    }

    /// Makes the window follow the colours of a cover, or none. The change animates.
    pub fn set_tint(cx: &mut App, colors: Option<CoverColors>) {
        Self::change(cx, |theme| theme.colors = colors);
    }

    /// Switches tinting on or off. Off, the window keeps a neutral dark palette
    /// whatever plays, and a [`crate::shell::Shell`] shows the plain ground instead
    /// of its backdrop image; on again, the backdrop it was last given returns. The
    /// change animates.
    pub fn set_tint_enabled(cx: &mut App, enabled: bool) {
        Self::change(cx, |theme| theme.tint_enabled = enabled);
    }

    /// Uses one font family for all text, headings included. Pass
    /// [`DEFAULT_FONT`] to return to the bundled one.
    pub fn set_font_family(cx: &mut App, family: impl Into<SharedString>) {
        let family = family.into();
        let display = if family.as_ref() == DEFAULT_FONT { DEFAULT_DISPLAY_FONT.into() } else { family.clone() };
        cx.update_global::<Theme, _>(|theme, _| {
            theme.font_family = family;
            theme.display_font_family = display;
        });
    }

    fn change(cx: &mut App, apply: impl FnOnce(&mut Theme)) {
        let clock = Clock::global(cx);
        let now = clock.now();
        let transition = clock.tween_at(now, 0.0, 1.0, Motion::TINT);
        let started = cx.update_global::<Theme, _>(|theme, _| {
            let current = theme.palette(now);
            apply(theme);
            let target = match theme.colors {
                Some(colors) if theme.tint_enabled => Palette::tinted(colors),
                _ => Palette::neutral(),
            };
            let started = target != theme.to;
            if started {
                theme.from = current;
                theme.to = target;
                theme.transition = transition;
            }
            started
        });
        if started {
            // Every view redraws once, cached or not; those that read the colours
            // through `Frame::begin` or `controls::palette` then keep asking for
            // frames until the cross-fade ends.
            cx.refresh_windows();
        }
    }
}

/// What a view needs at the start of a frame: the moment and the colours.
///
/// The rule for views and elements outside this crate that use the theme's
/// colours: take them from [`Frame::begin`] (in a view) or
/// [`crate::controls::palette`] (in an element), never by reading the [`Theme`]
/// directly. Both ask for the next frame while the colours are changing, so the
/// view follows a cross-fade to its end; a change of tint redraws every window, so
/// nothing has to observe the theme for that.
pub struct Frame {
    /// The moment on the animation clock at which this frame is drawn.
    pub now: Time,
    /// The colours at that moment.
    pub palette: Palette,
    /// The text family.
    pub font: SharedString,
    /// The heading family.
    pub display_font: SharedString,
}

impl Frame {
    /// Samples the clock and the theme. While the tint is changing this also asks for
    /// the next frame, so a view that calls it in `render` follows the cross-fade.
    /// It also frees the textures of images nothing uses any more
    /// ([`crate::images::ImageStore::sweep`]) and, when the frame-time HUD is on,
    /// counts the frame ([`crate::debug`]).
    pub fn begin(window: &mut Window, cx: &App) -> Frame {
        crate::debug::frame_begins(window, cx);
        crate::images::ImageStore::sweep(window, cx);
        Self::sample(window, cx)
    }

    /// [`Frame::begin`] without the sweep, for the many small elements of a view.
    pub(crate) fn sample(window: &mut Window, cx: &App) -> Frame {
        let now = Clock::global(cx).now();
        let theme = Theme::global(cx);
        if theme.is_animating(now) {
            crate::debug::animate(window, cx, "tint");
        }
        Frame {
            now,
            palette: theme.palette(now),
            font: theme.font_family.clone(),
            display_font: theme.display_font_family.clone(),
        }
    }
}
