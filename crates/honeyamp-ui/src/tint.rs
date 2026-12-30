//! Colours derived from a cover.
//!
//! The window takes its mood from the playing album: a [`Palette`] is derived from the
//! cover's main colour, and an open album's panel gets a gradient of that album's two
//! colours. Everything here is plain arithmetic on sRGB values, so that it can be
//! tested without a window: the rules below keep text readable whether the cover is
//! black, white, grey or loud. [`CoverGlide`] carries colours that follow a selection
//! from one cover to the next.

use gpui::Rgba;

use crate::motion::{Clock, FOLLOW_DELAY, Motion, Time, Tween};

/// GPUI's linear gradient at an offset from the centre of a rectangle.
/// Project along the angle after scaling the short axis for the aspect ratio.
pub fn gradient_position(angle: f32, width: f32, height: f32) -> impl Fn(f32, f32) -> f32 {
    let (mut dy, mut dx) = (angle - 90.).to_radians().sin_cos();
    let longest = width.max(height).max(f32::EPSILON);
    dx *= width / longest;
    dy *= height / longest;
    let length = dx.hypot(dy) * if dx.abs() > dy.abs() { width } else { height };
    let scale = if length > 0. { length.recip() } else { 0. };
    move |x, y| (0.5 + (dx * x + dy * y) * scale).clamp(0., 1.)
}

#[test]
fn the_gradient_follows_the_long_edge_and_keeps_its_midpoint() {
    let across = gradient_position(90., 600., 300.);
    let down = gradient_position(180., 300., 600.);
    for t in [-1., -0.5, 0., 0.5, 1.] {
        let expected = 0.5 + 0.5 * t;
        assert!((across(t * 300., 100.) - expected).abs() < 1e-6);
        assert!((down(100., t * 300.) - expected).abs() < 1e-6);
    }
    let tilt = gradient_position(100., 1600., 900.);
    assert_eq!(tilt(0., 0.), 0.5);
    assert!(tilt(0., 400.) > tilt(0., 0.));
    assert_eq!(tilt(-800., -450.), 0.);
    assert_eq!(gradient_position(100., 0., 0.)(0., 0.), 0.5);
}

/// An opaque sRGB colour with 8 bits per channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Rgb {
    /// Red.
    pub r: u8,
    /// Green.
    pub g: u8,
    /// Blue.
    pub b: u8,
}

impl Rgb {
    /// A colour from its channels.
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    /// A colour from `0xRRGGBB`.
    pub const fn hex(hex: u32) -> Self {
        Self { r: (hex >> 16) as u8, g: (hex >> 8) as u8, b: hex as u8 }
    }

    /// The colour with an alpha value, as GPUI takes it.
    pub fn alpha(self, alpha: f32) -> Rgba {
        Rgba { r: f32::from(self.r) / 255.0, g: f32::from(self.g) / 255.0, b: f32::from(self.b) / 255.0, a: alpha }
    }

    /// The opaque colour, as GPUI takes it.
    pub fn opaque(self) -> Rgba {
        self.alpha(1.0)
    }

    /// Hue in degrees, saturation and lightness in `0..=1`.
    pub fn hsl(self) -> (f32, f32, f32) {
        let (r, g, b) = (f32::from(self.r) / 255.0, f32::from(self.g) / 255.0, f32::from(self.b) / 255.0);
        let max = r.max(g).max(b);
        let min = r.min(g).min(b);
        let lightness = (max + min) / 2.0;
        let delta = max - min;
        if delta < 1e-6 {
            return (0.0, 0.0, lightness);
        }
        let saturation = delta / (1.0 - (2.0 * lightness - 1.0).abs()).max(1e-6);
        let hue = if max == r {
            60.0 * ((g - b) / delta).rem_euclid(6.0)
        } else if max == g {
            60.0 * ((b - r) / delta + 2.0)
        } else {
            60.0 * ((r - g) / delta + 4.0)
        };
        (hue, saturation.min(1.0), lightness)
    }

    /// A colour from hue in degrees, saturation and lightness in `0..=1`.
    pub fn from_hsl(hue: f32, saturation: f32, lightness: f32) -> Self {
        let saturation = saturation.clamp(0.0, 1.0);
        let lightness = lightness.clamp(0.0, 1.0);
        let chroma = (1.0 - (2.0 * lightness - 1.0).abs()) * saturation;
        let sector = hue.rem_euclid(360.0) / 60.0;
        let x = chroma * (1.0 - (sector.rem_euclid(2.0) - 1.0).abs());
        let (r, g, b) = match sector as u32 {
            0 => (chroma, x, 0.0),
            1 => (x, chroma, 0.0),
            2 => (0.0, chroma, x),
            3 => (0.0, x, chroma),
            4 => (x, 0.0, chroma),
            _ => (chroma, 0.0, x),
        };
        let m = lightness - chroma / 2.0;
        let channel = |value: f32| ((value + m) * 255.0).round().clamp(0.0, 255.0) as u8;
        Self::new(channel(r), channel(g), channel(b))
    }

    /// How colourful the colour is, in `0..=1`: zero for greys, black and white.
    pub fn chroma(self) -> f32 {
        let (_, saturation, lightness) = self.hsl();
        saturation * (1.0 - (2.0 * lightness - 1.0).abs())
    }

    /// Relative luminance as defined by WCAG, in `0..=1`.
    pub fn luminance(self) -> f32 {
        luminance(self.opaque())
    }
}

/// The two main colours of a cover.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct CoverColors {
    /// The dominant colour: it tints the window and gives the accent its hue.
    pub primary: Rgb,
    /// The second colour: the other end of the open album's gradient.
    pub secondary: Rgb,
}

impl CoverColors {
    /// Colours for a cover of which only one colour is known: the second one is a
    /// darker neighbour on the colour wheel.
    pub fn single(primary: Rgb) -> Self {
        let (hue, _, lightness) = primary.hsl();
        // As colourful as the first, no more: a darker paper white stays grey rather
        // than turning into a made-up colour.
        let lightness = lightness * 0.8;
        let room = (1.0 - (2.0 * lightness - 1.0).abs()).max(1e-3);
        let saturation = (primary.chroma() / room).min(1.0);
        Self { primary, secondary: Rgb::from_hsl(hue - 40.0, saturation, lightness) }
    }

    /// The colours `t` of the way from these to `to`, channel by channel.
    pub fn lerp(self, to: CoverColors, t: f32) -> CoverColors {
        let t = t.clamp(0.0, 1.0);
        let channel = |from: u8, to: u8| (f32::from(from) + (f32::from(to) - f32::from(from)) * t).round() as u8;
        let rgb = |from: Rgb, to: Rgb| Rgb::new(channel(from.r, to.r), channel(from.g, to.g), channel(from.b, to.b));
        CoverColors { primary: rgb(self.primary, to.primary), secondary: rgb(self.secondary, to.secondary) }
    }
}

/// Cover colours that follow a selection: after each change they wait
/// [`FOLLOW_DELAY`], so that a cursor running over many covers does not flash all of
/// their colours, then glide to the last one ([`Motion::PANEL_TINT`]) without
/// overshooting it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CoverGlide {
    from: CoverColors,
    to: CoverColors,
    progress: Tween,
}

impl CoverGlide {
    /// Colours at rest.
    pub fn new(colors: CoverColors) -> Self {
        Self { from: colors, to: colors, progress: Tween::fixed(1.0) }
    }

    /// The colours at `now`.
    pub fn at(&self, now: Time) -> CoverColors {
        self.from.lerp(self.to, self.progress.value(now))
    }

    /// Whether the colours are waiting to change or changing.
    pub fn moving(&self, now: Time) -> bool {
        !self.progress.done(now)
    }

    /// The colours it is heading for.
    pub fn target(&self) -> CoverColors {
        self.to
    }

    /// An explicit panel change follows the panel's own timeline, including
    /// when a second selection interrupts the first transition.
    pub(crate) fn follow_panel(&mut self, colors: CoverColors, now: Time, progress: Tween) {
        let current = self.at(now);
        self.from = current;
        self.to = colors;
        self.progress = if current == colors { Tween::fixed(1.0) } else { progress };
    }

    /// Heads for `colors` from wherever the colours are at `now`, after the delay.
    pub fn head_for(&mut self, colors: CoverColors, clock: &Clock, now: Time) {
        if colors == self.to {
            return;
        }
        let current = self.at(now);
        self.from = current;
        self.to = colors;
        self.progress = if current == colors {
            Tween::fixed(1.0)
        } else {
            clock.tween_at(now.after(FOLLOW_DELAY), 0.0, 1.0, Motion::PANEL_TINT)
        };
    }
}

/// The base surface under everything when nothing tints the window.
const BASE_GROUND: Rgb = Rgb::hex(0x0f0f11);
/// The base colour of glass panels.
const BASE_GLASS: Rgb = Rgb::hex(0x121214);
/// Text: a warm white.
const TEXT: Rgb = Rgb::hex(0xfbf7f4);
/// The accent of the untinted window: honey. A window tinted by a cover never shows it.
const HONEY: Rgb = Rgb::hex(0xf4b84a);
const HONEY_SOFT: Rgb = Rgb::hex(0xfadfa8);
/// The brightness (relative luminance) of the accent of a tinted window, and of its
/// light version, whatever the cover's hue, grey included.
const ACCENT_LUMINANCE: f32 = 0.40;
const SOFT_LUMINANCE: f32 = 0.62;

/// The brightest the blurred backdrop may get, as relative luminance. Dim text is
/// laid directly on the backdrop, so this bounds its contrast from below.
pub const BACKDROP_MAX_LUMINANCE: f32 = 0.07;

/// The colours of a window. All of them can be interpolated, which is how a change of
/// tint animates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Palette {
    /// The window background under the backdrop image.
    pub ground: Rgba,
    /// Side panels: dark glass over the backdrop.
    pub glass: Rgba,
    /// The player bar: slightly denser glass.
    pub glass_dense: Rgba,
    /// Floating surfaces that need to stay readable over covers (popup, command line).
    pub overlay: Rgba,
    /// The hairline around glass panels.
    pub line: Rgba,
    /// Primary text.
    pub text: Rgba,
    /// Secondary text.
    pub text_2: Rgba,
    /// Dim text.
    pub text_3: Rgba,
    /// The faintest text: past lyric lines, played queue tracks.
    pub text_4: Rgba,
    /// The accent: the playing marker, the caret, the glow of the play button.
    pub accent: Rgba,
    /// A light version of the accent for text on dark surfaces.
    pub accent_soft: Rgba,
    /// Text and icons on light surfaces (the play button, the primary action).
    pub ink: Rgba,
    /// Light cast over a surface, such as the glow behind full-screen lyrics: the
    /// cover's hue, or a plain white light for a cover without colour.
    pub light: Rgba,
    /// A second light for what has room for two: the hue of the cover's second
    /// colour, or a dimmer, warmer white for a cover without colour.
    pub light_2: Rgba,
}

/// The light of a window without colour: white, a touch cool like the surfaces.
const WHITE_LIGHT: Rgb = Rgb::hex(0xe8e8ee);
/// The second light of a window without colour.
const SECOND_WHITE_LIGHT: Rgb = Rgb::hex(0xb9b4ae);

impl Palette {
    /// The palette of an untinted window: neutral dark surfaces and a honey accent.
    pub fn neutral() -> Self {
        Self::build(BASE_GROUND, BASE_GLASS, HONEY, HONEY_SOFT, Rgb::hex(0x17171c), (WHITE_LIGHT, SECOND_WHITE_LIGHT))
    }

    /// The palette of a window tinted by a cover.
    ///
    /// Surfaces keep their darkness and take a little of the cover's hue, and only as
    /// much as the cover has: a cover without colour (grey, black, white) leaves them
    /// neutral grey, with no hue made up for it. The accent takes the hue at a fixed
    /// brightness, so that a dark cover still gives a visible accent and a pale one
    /// does not wash out. A cover without colour gets a light grey accent of the same
    /// brightness, and one with little colour an accent between the two: the honey of
    /// the untinted window never shows next to a cover.
    ///
    /// ```
    /// use honeyamp_ui::tint::{CoverColors, Palette, Rgb, contrast, over};
    ///
    /// let palette = Palette::tinted(CoverColors::single(Rgb::hex(0xec4224)));
    /// // Secondary text on the window's ground is comfortably readable.
    /// assert!(contrast(over(palette.text_2, palette.ground), palette.ground) > 4.5);
    /// // A grey cover gets a grey accent.
    /// let grey = Palette::tinted(CoverColors::single(Rgb::hex(0x808080))).accent;
    /// assert!(grey.r == grey.g && grey.g == grey.b);
    /// ```
    pub fn tinted(colors: CoverColors) -> Self {
        let (hue, _, _) = colors.primary.hsl();
        let colourful = smoothstep(0.05, 0.2, colors.primary.chroma());
        let surface = |base: Rgb, lightness: f32| mix_rgb(base, Rgb::from_hsl(hue, 0.35, lightness), 0.4 * colourful);
        let ground = surface(BASE_GROUND, 0.07);
        let glass = surface(BASE_GLASS, 0.075);
        // The grey and the hue at the same brightness: mixed, the brightness stays.
        let accent =
            mix_rgb(with_luminance(0.0, 0.0, ACCENT_LUMINANCE), with_luminance(hue, 1.0, ACCENT_LUMINANCE), colourful);
        let accent_soft =
            mix_rgb(with_luminance(0.0, 0.0, SOFT_LUMINANCE), with_luminance(hue, 1.0, SOFT_LUMINANCE), colourful);
        let (ink_hue, _, _) = colors.secondary.hsl();
        let ink = mix_rgb(Rgb::hex(0x17171c), Rgb::from_hsl(ink_hue, 0.3, 0.12), colourful);
        let light = mix_rgb(WHITE_LIGHT, with_luminance(hue, 1.0, 0.5), colourful);
        let second_colourful = smoothstep(0.05, 0.2, colors.secondary.chroma());
        let light_2 = mix_rgb(SECOND_WHITE_LIGHT, with_luminance(ink_hue, 1.0, 0.42), second_colourful);
        Self::build(ground, glass, accent, accent_soft, ink, (light, light_2))
    }

    fn build(ground: Rgb, glass: Rgb, accent: Rgb, accent_soft: Rgb, ink: Rgb, (light, light_2): (Rgb, Rgb)) -> Self {
        Self {
            ground: ground.opaque(),
            glass: glass.alpha(0.52),
            glass_dense: glass.alpha(0.62),
            overlay: mix_rgb(glass, Rgb::new(24, 24, 28), 0.5).alpha(0.9),
            line: Rgb::new(255, 255, 255).alpha(0.09),
            text: TEXT.opaque(),
            text_2: TEXT.alpha(0.68),
            text_3: TEXT.alpha(0.44),
            text_4: TEXT.alpha(0.26),
            accent: accent.opaque(),
            accent_soft: accent_soft.opaque(),
            ink: ink.opaque(),
            light: light.opaque(),
            light_2: light_2.opaque(),
        }
    }

    /// The palette `t` of the way from this one to `other`.
    pub fn lerp(&self, other: &Palette, t: f32) -> Palette {
        let t = t.clamp(0.0, 1.0);
        Palette {
            ground: mix(self.ground, other.ground, t),
            glass: mix(self.glass, other.glass, t),
            glass_dense: mix(self.glass_dense, other.glass_dense, t),
            overlay: mix(self.overlay, other.overlay, t),
            line: mix(self.line, other.line, t),
            text: mix(self.text, other.text, t),
            text_2: mix(self.text_2, other.text_2, t),
            text_3: mix(self.text_3, other.text_3, t),
            text_4: mix(self.text_4, other.text_4, t),
            accent: mix(self.accent, other.accent, t),
            accent_soft: mix(self.accent_soft, other.accent_soft, t),
            ink: mix(self.ink, other.ink, t),
            light: mix(self.light, other.light, t),
            light_2: mix(self.light_2, other.light_2, t),
        }
    }

    /// White at the given opacity: the fills of chips, selections and hover states.
    pub fn white(&self, alpha: f32) -> Rgba {
        Rgba { r: 1.0, g: 1.0, b: 1.0, a: alpha }
    }

    /// Black at the given opacity: shadows and inset wells.
    pub fn black(&self, alpha: f32) -> Rgba {
        Rgba { r: 0.0, g: 0.0, b: 0.0, a: alpha }
    }

    /// The accent at the given opacity: the wash behind link chips and timestamps.
    pub fn accent_wash(&self, alpha: f32) -> Rgba {
        Rgba { a: alpha, ..self.accent }
    }
}

/// The gradient of an open album's panel.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PanelColors {
    /// The colour at the left edge.
    pub start: Rgba,
    /// The colour at the right edge.
    pub end: Rgba,
}

impl PanelColors {
    /// The gradient for an album: its second colour on the left, its main colour on
    /// the right, both brought into a range where white text stays readable.
    pub fn of(colors: CoverColors) -> Self {
        let main = panel_color(colors.primary).opaque();
        let other = panel_color(colors.secondary).opaque();
        Self { start: Rgba { a: 0.62, ..mix(other, main, 0.35) }, end: Rgba { a: 0.6, ..mix(main, other, 0.15) } }
    }

    /// The colour at a horizontal position in `0..=1`.
    pub fn at(&self, x: f32) -> Rgba {
        mix(self.start, self.end, x.clamp(0.0, 1.0))
    }
}

fn panel_color(color: Rgb) -> Rgb {
    /// Brighter than this, the dimmer white text on the panel (track numbers,
    /// durations) drops under a contrast of 3.
    const MAX_LUMINANCE: f32 = 0.18;
    let (hue, saturation, lightness) = color.hsl();
    // Keep muted artwork muted, even when lifting shadows or darkening paper.
    let mut lightness = lightness.clamp(0.26, 0.5);
    // At mid lightness even a pale tint can turn vivid at unchanged HSL
    // saturation. Keep the original spread between RGB channels as a ceiling.
    let chroma = color.chroma();
    let saturation = saturation.min(chroma / (2.0 * lightness)).min(0.55) * smoothstep(0.04, 0.10, chroma);
    // Yellows and greens are bright at a lightness where blues are still dark.
    while lightness > 0.1 && Rgb::from_hsl(hue, saturation, lightness).luminance() > MAX_LUMINANCE {
        lightness -= 0.01;
    }
    Rgb::from_hsl(hue, saturation, lightness)
}

/// The flat colour shown in place of a cover that has not arrived yet.
pub fn placeholder(color: Rgb) -> Rgba {
    let (hue, saturation, lightness) = color.hsl();
    // A colour with next to no chroma (paper white, a grey) gives a grey, not beige.
    let saturation = saturation.min(0.55) * smoothstep(0.03, 0.08, color.chroma());
    Rgb::from_hsl(hue, saturation, lightness.clamp(0.14, 0.36)).opaque()
}

/// The colour of hue `hue` whose relative luminance is `target`, found by adjusting
/// lightness. Equal lightness is not equal brightness: blue needs far more of it than
/// yellow to be as visible.
fn with_luminance(hue: f32, saturation: f32, target: f32) -> Rgb {
    let (mut low, mut high) = (0.0_f32, 1.0_f32);
    for _ in 0..16 {
        let middle = (low + high) / 2.0;
        if Rgb::from_hsl(hue, saturation, middle).luminance() < target {
            low = middle;
        } else {
            high = middle;
        }
    }
    Rgb::from_hsl(hue, saturation, high)
}

fn smoothstep(edge_0: f32, edge_1: f32, x: f32) -> f32 {
    let t = ((x - edge_0) / (edge_1 - edge_0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn mix_rgb(from: Rgb, to: Rgb, t: f32) -> Rgb {
    let channel = |a: u8, b: u8| (f32::from(a) + (f32::from(b) - f32::from(a)) * t).round().clamp(0.0, 255.0) as u8;
    Rgb::new(channel(from.r, to.r), channel(from.g, to.g), channel(from.b, to.b))
}

/// The colour `t` of the way from `from` to `to`, alpha included.
pub fn mix(from: Rgba, to: Rgba, t: f32) -> Rgba {
    Rgba {
        r: from.r + (to.r - from.r) * t,
        g: from.g + (to.g - from.g) * t,
        b: from.b + (to.b - from.b) * t,
        a: from.a + (to.a - from.a) * t,
    }
}

/// A colour transition that can be redirected from its current colour.
pub(crate) struct ColorFade {
    from: Rgba,
    to: Rgba,
    progress: Tween,
}

impl ColorFade {
    pub fn new(color: Rgba) -> Self {
        Self { from: color, to: color, progress: Tween::fixed(1.0) }
    }

    pub fn at(&self, now: Time) -> Rgba {
        if self.progress.done(now) { self.to } else { mix(self.from, self.to, self.progress.value(now)) }
    }

    pub fn is_animating(&self, now: Time) -> bool {
        !self.progress.done(now)
    }

    pub fn fade_to(&mut self, to: Rgba, clock: &Clock, now: Time, motion: Motion) {
        if self.to != to {
            self.from = self.at(now);
            self.to = to;
            self.progress = clock.tween_at(now, 0.0, 1.0, motion);
        }
    }
}

/// `top` painted over the opaque colour `bottom`.
pub fn over(top: Rgba, bottom: Rgba) -> Rgba {
    Rgba {
        r: top.r * top.a + bottom.r * (1.0 - top.a),
        g: top.g * top.a + bottom.g * (1.0 - top.a),
        b: top.b * top.a + bottom.b * (1.0 - top.a),
        a: 1.0,
    }
}

/// Relative luminance of an opaque colour as defined by WCAG.
pub fn luminance(color: Rgba) -> f32 {
    let linear = |value: f32| if value <= 0.04045 { value / 12.92 } else { ((value + 0.055) / 1.055).powf(2.4) };
    0.2126 * linear(color.r) + 0.7152 * linear(color.g) + 0.0722 * linear(color.b)
}

/// WCAG contrast ratio of two opaque colours, from 1 (equal) to 21 (black on white).
pub fn contrast(a: Rgba, b: Rgba) -> f32 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// The grey whose relative luminance is `luminance`.
pub fn grey_of_luminance(luminance: f32) -> Rgba {
    let linear = luminance.clamp(0.0, 1.0);
    let value = if linear <= 0.003_130_8 { linear * 12.92 } else { 1.055 * linear.powf(1.0 / 2.4) - 0.055 };
    Rgba { r: value, g: value, b: value, a: 1.0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Covers that stress the derivation: black, white, greys, and loud colours of
    /// every hue, dark and light.
    fn covers() -> Vec<Rgb> {
        let mut covers = vec![
            Rgb::hex(0x000000),
            Rgb::hex(0xffffff),
            Rgb::hex(0x808080),
            Rgb::hex(0x2a2a2a),
            Rgb::hex(0xd8d8d8),
            Rgb::hex(0xec4224),
            Rgb::hex(0x5650be),
        ];
        for hue in (0..360).step_by(30) {
            for lightness in [0.08, 0.3, 0.5, 0.7, 0.93] {
                covers.push(Rgb::from_hsl(hue as f32, 1.0, lightness));
                covers.push(Rgb::from_hsl(hue as f32, 0.4, lightness));
            }
        }
        covers
    }

    /// The brightest surface text can lie on: the backdrop at its cap.
    fn brightest_backdrop() -> Rgba {
        grey_of_luminance(BACKDROP_MAX_LUMINANCE)
    }

    #[test]
    fn hsl_round_trips() {
        for color in covers() {
            let (hue, saturation, lightness) = color.hsl();
            let back = Rgb::from_hsl(hue, saturation, lightness);
            for (a, b) in [(color.r, back.r), (color.g, back.g), (color.b, back.b)] {
                assert!(a.abs_diff(b) <= 2, "{color:?} -> {back:?}");
            }
        }
        assert_eq!(Rgb::hex(0xff8a5c), Rgb::new(255, 138, 92));
        assert_eq!(Rgb::from_hsl(0.0, 0.0, 1.0), Rgb::new(255, 255, 255));
        assert_eq!(Rgb::from_hsl(-120.0, 1.0, 0.5), Rgb::new(0, 0, 255));
    }

    #[test]
    fn contrast_matches_known_values() {
        let black = Rgb::hex(0x000000).opaque();
        let white = Rgb::hex(0xffffff).opaque();
        assert!((contrast(black, white) - 21.0).abs() < 0.01);
        assert!((contrast(white, white) - 1.0).abs() < 1e-6);
        assert!((luminance(grey_of_luminance(0.07)) - 0.07).abs() < 1e-4);
    }

    #[test]
    fn text_stays_readable_on_the_backdrop_for_any_cover() {
        for cover in covers() {
            let palette = Palette::tinted(CoverColors::single(cover));
            for backdrop in [palette.ground, brightest_backdrop()] {
                let on = |text: Rgba| contrast(over(text, backdrop), backdrop);
                assert!(on(palette.text) >= 7.0, "text on {cover:?}: {}", on(palette.text));
                assert!(on(palette.text_2) >= 4.5, "text_2 on {cover:?}: {}", on(palette.text_2));
                assert!(on(palette.text_3) >= 2.8, "text_3 on {cover:?}: {}", on(palette.text_3));
                assert!(on(palette.accent_soft) >= 4.5, "accent_soft on {cover:?}: {}", on(palette.accent_soft));
                assert!(on(palette.accent) >= 3.0, "accent on {cover:?}: {}", on(palette.accent));
            }
        }
    }

    #[test]
    fn text_stays_readable_on_glass_for_any_cover() {
        for cover in covers() {
            let palette = Palette::tinted(CoverColors::single(cover));
            let glass = over(palette.glass, brightest_backdrop());
            assert!(contrast(over(palette.text_2, glass), glass) >= 4.5, "{cover:?}");
            assert!(contrast(over(palette.text_3, glass), glass) >= 3.0, "{cover:?}");
            // Dark text on the light buttons.
            assert!(contrast(palette.ink, palette.text) >= 10.0, "{cover:?}");
        }
    }

    #[test]
    fn surfaces_stay_dark_for_any_cover() {
        for cover in covers() {
            let palette = Palette::tinted(CoverColors::single(cover));
            assert!(luminance(palette.ground) < 0.012, "{cover:?}");
            assert!(luminance(Rgba { a: 1.0, ..palette.glass }) < 0.012, "{cover:?}");
        }
    }

    #[test]
    fn colourless_covers_get_a_grey_accent() {
        let achromatic = |color: Rgba| color.r == color.g && color.g == color.b;
        for grey in [0x000000, 0xffffff, 0x808080, 0x2a2a2a] {
            let palette = Palette::tinted(CoverColors::single(Rgb::hex(grey)));
            assert!(achromatic(palette.accent) && achromatic(palette.accent_soft), "{grey:06x}: {palette:?}");
            // The glow is white light, a touch cool like the surfaces.
            not_warm(palette.light, "the light");
            // As bright as any hue's accent, and the soft one lighter still.
            assert!((0.36..0.45).contains(&luminance(palette.accent)), "{grey:06x}");
            assert!(luminance(palette.accent_soft) > luminance(palette.accent));
        }
        let red = Palette::tinted(CoverColors::single(Rgb::hex(0xec4224))).accent;
        assert!(red.r > 0.95 && red.b < 0.6 && red.g < 0.65, "{red:?}");
        // The untinted window keeps its honey.
        let honey = Palette::neutral().accent;
        assert!(honey.r > honey.b + 0.3, "{honey:?}");
    }

    #[test]
    fn a_black_and_white_cover_has_no_honey_anywhere() {
        // Black and white, with a touch of warm paper: what With the Lights Out is.
        let colors = CoverColors { primary: Rgb::hex(0x141414), secondary: Rgb::hex(0xe9e6df) };
        let palette = Palette::tinted(colors);
        for (color, what) in
            [(palette.accent, "accent"), (palette.accent_soft, "soft accent"), (palette.light, "light")]
        {
            not_warm(color, what);
        }
        // Marks in the accent stay visible on the ground, and the ink on a light button.
        assert!(contrast(palette.accent, palette.ground) > 4.5);
        assert!(contrast(palette.accent_soft, palette.ground) > 7.0);
        assert!(contrast(palette.ink, palette.accent_soft) > 7.0);
    }

    #[test]
    fn low_chroma_covers_fade_between_grey_and_their_hue() {
        // A desaturated blue: from grey towards blue as the chroma grows, never warm.
        let mut previous_blueness = -1.0;
        for saturation in [0.0, 0.05, 0.1, 0.15, 0.2, 0.3, 0.5] {
            let cover = Rgb::from_hsl(220.0, saturation, 0.45);
            let accent = Palette::tinted(CoverColors::single(cover)).accent;
            not_warm(accent, "the accent of a bluish cover");
            let blueness = accent.b - accent.r;
            assert!(blueness >= previous_blueness - 1e-3, "{saturation}: {accent:?}");
            previous_blueness = blueness;
        }
    }

    #[test]
    fn colourless_covers_leave_a_neutral_window() {
        for grey in [0x000000, 0x808080, 0xffffff, 0xf4f1ea] {
            let palette = Palette::tinted(CoverColors::single(Rgb::hex(grey)));
            for surface in [palette.ground, palette.glass] {
                let spread = surface.r.max(surface.g).max(surface.b) - surface.r.min(surface.g).min(surface.b);
                assert!(spread < 0.015, "{grey:06x}: grey, not warm: {surface:?}");
            }
        }
    }

    /// No colour made up: `color` (opaque) shows no more red over blue than this.
    fn not_warm(color: Rgba, what: &str) {
        assert!(color.r - color.b < 0.02, "{what} is warm: {color:?}");
    }

    #[test]
    fn a_white_cover_with_navy_gives_no_warm_colour_anywhere() {
        let (white, navy) = (Rgb::hex(0xf2efe8), Rgb::hex(0x1f2f6e));
        for colors in [
            CoverColors { primary: navy, secondary: white },
            CoverColors { primary: white, secondary: navy },
            CoverColors::single(white),
        ] {
            let palette = Palette::tinted(colors);
            not_warm(palette.ground, "the ground");
            not_warm(Rgba { a: 1.0, ..palette.glass }, "the glass");
            let panel = PanelColors::of(colors);
            not_warm(Rgba { a: 1.0, ..panel.start }, "the left of the panel");
            not_warm(Rgba { a: 1.0, ..panel.end }, "the right of the panel");
            not_warm(placeholder(colors.primary), "the placeholder");
        }
    }

    #[test]
    fn accents_are_equally_bright_across_hues() {
        for hue in (0..360).step_by(15) {
            let palette = Palette::tinted(CoverColors::single(Rgb::from_hsl(hue as f32, 0.9, 0.45)));
            let brightness = luminance(palette.accent);
            assert!((0.36..0.45).contains(&brightness), "hue {hue}: {brightness}");
        }
    }

    #[test]
    fn white_text_is_readable_on_the_album_panel() {
        let white = Rgb::hex(0xffffff).opaque();
        for cover in covers() {
            let panel = PanelColors::of(CoverColors::single(cover));
            for x in [0.0, 0.5, 1.0] {
                for backdrop in [Palette::neutral().ground, brightest_backdrop()] {
                    let surface = over(panel.at(x), backdrop);
                    assert!(contrast(white, surface) >= 4.5, "{cover:?} at {x}: {}", contrast(white, surface));
                }
            }
        }
    }

    #[test]
    fn album_panel_keeps_colour_only_where_the_cover_has_some() {
        let saturation = |color: Rgb| panel_color(color).hsl().1;
        let indigo = Rgb::new(74, 68, 103);
        assert!((saturation(indigo) - indigo.hsl().1).abs() < 0.01);
        // A warm white does not turn into a brown panel.
        assert!(saturation(Rgb::hex(0xf4f1ea)) < 0.03);
        assert!(saturation(Rgb::hex(0x808080)) < 0.01);
        let pale = Rgb::hex(0xf8ceca);
        assert!(panel_color(pale).chroma() <= pale.chroma() + 0.005);
        assert!((0.53..0.57).contains(&saturation(Rgb::hex(0xec4224))));
    }

    #[test]
    fn palettes_interpolate() {
        let from = Palette::neutral();
        let to = Palette::tinted(CoverColors::single(Rgb::hex(0xec4224)));
        assert_eq!(from.lerp(&to, 0.0), from);
        assert_eq!(from.lerp(&to, 1.0), to);
        let middle = from.lerp(&to, 0.5);
        assert!((middle.accent.g - (from.accent.g + to.accent.g) / 2.0).abs() < 1e-6);
        assert_eq!(from.lerp(&to, 9.0), to);
    }

    #[test]
    fn followed_colours_wait_then_glide_without_overshoot() {
        let clock = Clock::new();
        let (red, green, blue) = (Rgb::hex(0xc02020), Rgb::hex(0x20c020), Rgb::hex(0x2020c0));
        let mut glide = CoverGlide::new(CoverColors::single(red));
        let start = Time(1.0);
        glide.head_for(CoverColors::single(green), &clock, start);
        assert_eq!(glide.at(start.after(FOLLOW_DELAY * 0.9)).primary, red, "it waits first");
        assert!(glide.moving(start));
        // A cursor running on: the colours stay where they are until it stops.
        let later = start.after(FOLLOW_DELAY * 0.5);
        glide.head_for(CoverColors::single(blue), &clock, later);
        assert_eq!(glide.at(later.after(FOLLOW_DELAY * 0.9)).primary, red);
        let mut previous = red.b;
        let set_off = later.after(FOLLOW_DELAY);
        for step in 0..=50 {
            let colour = glide.at(set_off.after(step as f32 * Motion::PANEL_TINT.seconds / 50.0)).primary;
            assert!(colour.b >= previous && colour.b <= blue.b, "steadily towards blue, never past it");
            previous = colour.b;
        }
        let end = set_off.after(Motion::PANEL_TINT.seconds);
        assert_eq!(glide.at(end).primary, blue);
        assert!(!glide.moving(end));
        assert_eq!(glide.target().primary, blue);
        // Back to where the colours already are: nothing to wait for.
        glide.head_for(CoverColors::single(blue), &clock, end);
        assert!(!glide.moving(end));
    }

    #[test]
    fn placeholder_is_dim_but_keeps_the_hue() {
        let placeholder = placeholder(Rgb::hex(0xffffff));
        assert!(luminance(placeholder) < 0.15);
        let red = super::placeholder(Rgb::hex(0xff2000));
        assert!(red.r > red.g && red.r > red.b);
    }
}
