//! What moves behind the full-screen lyrics: nothing, or one of a few visuals in the
//! colours of the cover that move with the music.
//!
//! - [`LyricsVisual::Glow`]: a wide light in the middle that swells with the music.
//! - [`LyricsVisual::Aurora`]: three soft clouds of the cover's two colours drifting
//!   slowly across the window, each swelling with its part of the spectrum: the bass,
//!   the middle, the treble.
//! - [`LyricsVisual::Halo`]: the cover casts its colours around itself, the light
//!   circling slowly and swelling with the bass and the treble, and a ring of short
//!   bars stands out from its edges, the bass at the top and the treble down the
//!   sides; around the smaller cover of a narrow window it is smaller too. Without a
//!   cover, it glows in the middle instead.
//! - [`LyricsVisual::Drift`]: specks of light rising slowly from above the transport
//!   row, faster and brighter with the music.
//!
//! Each visible effect follows the shared [spectrum](crate::spectrum). Paused,
//! a visual settles into its resting shape and asks for no more frames; with reduced
//! motion it stays at rest. Their light stays above the transport row and behind the
//! text, faint enough for the lyrics to read over it. Switching from one to another
//! cross-fades. With [`LyricsVisual::None`] the view draws nothing and asks for
//! nothing.

mod lighting;

use std::f32::consts::TAU;

use gpui::{
    App, Bounds, BoxShadow, Context, Corners, Pixels, Rgba, Window, canvas, div, fill, linear_color_stop,
    linear_gradient, point, prelude::*, px, size,
};
use smallvec::SmallVec;

use crate::{
    lyrics_screen,
    motion::{Clock, Motion, Time, Tween},
    soft_shadow::SoftShadow,
    spectrum::{self, BANDS, Levels, Pace},
    theme::{Frame, Theme},
    tint::mix,
};

/// The variants of the visual behind the full-screen lyrics.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LyricsVisual {
    /// Nothing.
    None,
    /// A soft glow behind everything that swells with the music's energy.
    Glow,
    /// Soft clouds of the cover's colours drifting slowly behind everything.
    #[default]
    Aurora,
    /// A light behind the cover and a ring of short bars around it.
    Halo,
    /// Specks of light rising slowly.
    Drift,
}

impl LyricsVisual {
    /// Whether the variant moves with the spectrum, which then has to be analysed.
    pub fn wants_spectrum(self) -> bool {
        self != LyricsVisual::None
    }
}

/// How long one visual takes to cross-fade into the next.
const SWITCH: Motion = Motion { seconds: 0.5, ..Motion::NOTE };

// Keep paint order on reversal. Each of the four visible effects occurs at most once.
type Layers = SmallVec<[(LyricsVisual, f32); 4]>;

fn blend(previous: &Layers, target: LyricsVisual, progress: f32) -> Layers {
    let mut layers = Layers::new();
    let mut remaining = progress;
    for &(visual, opacity) in previous {
        let mut alpha = opacity * (1.0 - progress);
        if visual == target {
            alpha += remaining;
            remaining = 0.0;
        }
        if alpha > 0.0 {
            layers.push((visual, alpha));
        }
    }
    if target != LyricsVisual::None && remaining > 0.0 {
        layers.push((target, remaining));
    }
    layers
}

/// How fast the visuals drift, in turns of their slow clock per second: at rest
/// speed, and what the music's energy adds at its loudest.
const FLOW_BASE: f32 = 1.0;
const FLOW_GAIN: f32 = 1.6;

/// The visual behind the full-screen lyrics.
pub struct LyricsVisualView {
    /// The variant chosen, kept while the power tier holds what moves still.
    chosen: LyricsVisual,
    /// The variant drawn: the chosen one, or none in the saver tier.
    drawn: LyricsVisual,
    /// What was visible when the current transition started.
    previous: Layers,
    fade: Tween,
    /// The slow clock of the drifting visuals: seconds at rest speed, running faster
    /// with the music and standing still while it is paused.
    flow: f32,
    /// When the slow clock last moved on.
    flowed: Option<Time>,
    /// Where the cover stands, from the view's top left corner, for the halo.
    cover: Option<Bounds<Pixels>>,
    /// The spectrum as the visuals follow it: calmer than the bars ([`SWELL`],
    /// [`EBB`]), so that large soft lights breathe with the music instead of flickering.
    calm: [f32; BANDS],
    /// When `calm` last moved on.
    calmed: Option<Time>,
    /// Aurora's bass, middle and treble before the fade to rest.
    clouds: [f32; 3],
    lights: [SoftShadow; 3],
    background: lighting::Cache,
    ground: Option<crate::backdrop::ReadingGround>,
}

/// How quickly the visuals swell with the music and ebb after it (time constants, in
/// seconds): much slower than the bars of the spectrum, which follow every beat.
const SWELL: f32 = 0.12;
const EBB: f32 = 0.5;

/// Aurora fills much of the window. Soften rapid changes in the clouds' size
/// and opacity without delaying their drift or the response of other visuals.
fn cloud_levels(previous: &mut [f32; 3], levels: &Levels, dt: f32) -> [f32; 3] {
    const RESPONSE: f32 = 0.05;
    let bands = Bands::of(&Levels { live: 1.0, ..*levels });
    let gain = 1.0 - (-dt / RESPONSE).exp();
    for (level, to) in previous.iter_mut().zip([bands.bass, bands.middle, bands.treble]) {
        *level += (to - *level) * gain;
    }
    // A paused or reduced-motion view must reach rest on its last frame.
    previous.map(|level| level * levels.live)
}

impl LyricsVisualView {
    /// A visual at rest.
    pub fn new(cx: &mut Context<Self>) -> Self {
        cx.observe_global::<Theme>(|_, cx| cx.notify()).detach();
        spectrum::observe(cx);
        Self {
            chosen: LyricsVisual::default(),
            drawn: LyricsVisual::default(),
            previous: Layers::new(),
            fade: Tween::fixed(1.0),
            flow: 0.0,
            flowed: None,
            cover: None,
            calm: [0.0; BANDS],
            calmed: None,
            clouds: [0.0; 3],
            lights: Default::default(),
            background: Default::default(),
            ground: None,
        }
    }

    /// Moves the calm spectrum on towards `levels`, to `now`.
    fn calm_on(&mut self, now: Time, levels: &Levels) -> (Levels, [f32; 3]) {
        let dt = self.calmed.map_or(0.0, |last| now.since(last).clamp(0.0, 0.1));
        self.calmed = Some(now);
        for (calm, &level) in self.calm.iter_mut().zip(&levels.bands) {
            let time = if level > *calm { SWELL } else { EBB };
            *calm += (level - *calm) * (1.0 - (-dt / time).exp());
        }
        let levels = Levels { bands: self.calm, live: levels.live };
        let clouds = cloud_levels(&mut self.clouds, &levels, dt);
        (levels, clouds)
    }

    /// The variant chosen; in the saver tier none is drawn meanwhile.
    pub fn visual(&self) -> LyricsVisual {
        self.chosen
    }

    /// Says where the cover stands, from the view's top left corner, or that none is
    /// shown: the halo lights it. The owner sets it as it lays the cover out, before
    /// the view is drawn in the same frame.
    pub fn set_cover(&mut self, cover: Option<Bounds<Pixels>>) {
        self.cover = cover;
    }

    pub(crate) fn set_ground(&mut self, ground: Option<crate::backdrop::ReadingGround>) {
        if ground.is_none() {
            self.background.clear();
        }
        self.ground = ground;
    }

    /// Shows another variant: the one shown fades out as the new one fades in.
    pub fn set_visual(&mut self, visual: LyricsVisual, cx: &mut Context<Self>) {
        self.chosen = visual;
        if self.show(cx) {
            cx.notify();
        }
    }

    /// Draws the chosen variant, or none while the power tier holds what moves still
    /// ([`crate::power::still`]), fading from the one drawn. Returns whether it changed.
    fn show(&mut self, cx: &App) -> bool {
        let wanted = if crate::power::still(cx) { LyricsVisual::None } else { self.chosen };
        if self.drawn == wanted {
            return false;
        }
        let clock = Clock::global(cx);
        let now = clock.now();
        self.previous = blend(&self.previous, self.drawn, self.fade.value(now));
        self.drawn = wanted;
        self.fade = clock.tween_at(now, 0.0, 1.0, SWITCH);
        true
    }

    /// Moves the slow clock on to `now`, at the pace the music sets.
    fn flow_on(&mut self, now: Time, energy: f32, live: f32) -> f32 {
        let dt = self.flowed.map_or(0.0, |then| now.since(then).clamp(0.0, 0.05));
        self.flowed = Some(now);
        self.flow += dt * (FLOW_BASE + FLOW_GAIN * energy) * live;
        self.flow
    }
}

/// The music as the visuals hear it, each part from 0 to 1 and eased to 0 as the
/// music stops.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Bands {
    /// The lowest quarter of the bands.
    pub bass: f32,
    /// The middle.
    pub middle: f32,
    /// The highest third.
    pub treble: f32,
    /// All of them.
    pub energy: f32,
    /// How much the visual follows the music, from 0 (at rest) to 1.
    pub live: f32,
}

impl Bands {
    /// The parts of `levels`.
    pub fn of(levels: &Levels) -> Bands {
        let mean = |range: std::ops::Range<usize>| {
            let count = range.len().max(1) as f32;
            levels.bands[range].iter().sum::<f32>() / count * levels.live
        };
        Bands {
            bass: mean(0..3),
            middle: mean(3..8),
            treble: mean(8..BANDS),
            energy: mean(0..BANDS),
            live: levels.live,
        }
    }
}

/// What one frame of a visual is drawn from.
#[derive(Clone, Copy, Debug)]
struct Scene {
    bands: Bands,
    clouds: [f32; 3],
    levels: [f32; BANDS],
    flow: f32,
    light: Rgba,
    light_2: Rgba,
}

impl Scene {
    fn aurora_colors(&self) -> [Rgba; 3] {
        [self.light, self.light_2, mix(self.light, self.light_2, 0.5)]
    }
}

impl Render for LyricsVisualView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let frame = Frame::begin(window, cx);
        let root = div().absolute().inset_0();
        // The power tier may have changed since the last frame.
        self.show(cx);
        let now = frame.now;
        let fading = !self.fade.done(now);
        if !fading {
            self.previous.clear();
        }

        if self.drawn == LyricsVisual::None && self.previous.is_empty() {
            self.flowed = None;
            self.calmed = None;
            self.background.clear();
            return root.when_some(self.ground.clone(), |root, ground| root.child(ground.layer()));
        }
        let pace = if self.drawn == LyricsVisual::Aurora { Pace::Aurora } else { Pace::Visual };
        let heard = spectrum::levels(window, cx, "lyrics visual", pace);
        let (levels, clouds) = self.calm_on(now, &heard);
        if fading {
            crate::debug::animate(window, cx, "lyrics visual change");
        }
        let bands = Bands::of(&levels);
        let flow = self.flow_on(now, bands.energy, bands.live);
        let scene = Scene {
            bands,
            clouds,
            levels: std::array::from_fn(|band| levels.bands[band] * levels.live),
            flow,
            light: frame.palette.light,
            light_2: frame.palette.light_2,
        };
        let mut root = root;
        if let Some(ground) = self.ground.clone() {
            if !fading
                && let Some(effect) = lighting::Effect::for_visual(self.drawn, self.cover)
                && effect.can_combine(window.viewport_size(), ground.texels())
            {
                return root.child(self.background.layer(ground, self.lights.clone(), scene, effect));
            }
            root = root.child(ground.layer());
        }
        self.background.clear();
        let layers = blend(&self.previous, self.drawn, self.fade.value(now));
        let cover = self.cover;
        for (visual, alpha) in layers {
            if visual == LyricsVisual::Aurora {
                for (i, color) in scene.aurora_colors().into_iter().enumerate() {
                    let part = scene.clouds[i];
                    let opacity = Cloud::opacity(part) * alpha;
                    if opacity <= 0.002 {
                        continue;
                    }
                    let shadow = self.lights[i].clone();
                    let layer = canvas(
                        |_, _, _| (),
                        move |bounds, _, window, cx| {
                            let (shape, radius, blur) = CLOUDS[i].shape(bounds, scene.flow, part);
                            let color = with_alpha(color, 1.0);
                            if !shadow.paint(shape, radius, blur, color, window, cx) {
                                Light { shape, radius, color, blur }.paint(window, 1.0);
                            }
                        },
                    );
                    root = root.child(div().absolute().inset_0().opacity(opacity).child(layer.size_full()));
                }
                continue;
            }
            let effect = lighting::Effect::for_visual(visual, cover);
            let tiles = (!fading && effect.is_some()).then(|| self.lights.clone());
            let layer = canvas(
                |_, _, _| (),
                move |bounds, _, window, cx| {
                    if let Some(effect) = effect {
                        effect.paint(&scene, bounds, alpha, tiles.as_ref(), window, cx);
                    } else if visual == LyricsVisual::Drift {
                        drift(&scene, alpha, bounds, window);
                    }
                },
            );
            root = root.child(layer.absolute().size_full());
        }
        root
    }
}

fn with_alpha(color: Rgba, alpha: f32) -> Rgba {
    Rgba { a: alpha.clamp(0.0, 1.0), ..color }
}

/// A rectangle of `width` by `height` centred on `(x, y)`.
fn centred(x: f32, y: f32, width: f32, height: f32) -> Bounds<Pixels> {
    Bounds::new(point(px(x - width / 2.0), px(y - height / 2.0)), size(px(width), px(height)))
}

#[derive(Clone, Copy, PartialEq)]
struct Light {
    shape: Bounds<Pixels>,
    radius: f32,
    blur: f32,
    color: Rgba,
}

impl Light {
    fn paint(self, window: &mut Window, opacity: f32) {
        let color = with_alpha(self.color, self.color.a * opacity);
        if color.a <= 0.002 {
            return;
        }
        let shadow = BoxShadow {
            color: color.into(),
            offset: point(px(0.0), px(0.0)),
            blur_radius: px(self.blur),
            spread_radius: px(0.0),
            inset: false,
        };
        window.paint_drop_shadows(self.shape, Corners::all(px(self.radius)), &[shadow]);
    }
}

const GLOW_BLUR: f32 = 240.0;

/// A wide light in the middle, brighter and larger with the energy of the music.
fn glow(scene: &Scene, bounds: Bounds<Pixels>) -> Light {
    let energy = scene.bands.energy;
    let center = bounds.center();
    let color = with_alpha(scene.light, 0.06 + 0.24 * energy);
    let shape = centred(f32::from(center.x), f32::from(center.y), 640.0, 200.0);
    Light { shape: shape.dilate(px(30.0 + 110.0 * energy)), radius: 100., blur: GLOW_BLUR, color }
}

/// One cloud of the aurora: where it wanders and what moves it.
struct Cloud {
    /// Share of the window's width and height of the cloud.
    size: (f32, f32),
    /// The middle of its path, as shares of the window above the transport row.
    home: (f32, f32),
    /// How far it wanders from there, as shares.
    reach: (f32, f32),
    /// Turns of its path per second of the slow clock, across and down.
    speed: (f32, f32),
    /// Where on its path it starts, in turns.
    phase: (f32, f32),
}

const CLOUDS: [Cloud; 3] = [
    // The bass: the largest, low and to the left, behind the cover.
    Cloud { size: (0.5, 0.42), home: (0.36, 0.5), reach: (0.16, 0.12), speed: (0.031, 0.043), phase: (0.0, 0.25) },
    // The middle: high and to the right, behind the lyrics.
    Cloud { size: (0.46, 0.38), home: (0.64, 0.36), reach: (0.18, 0.12), speed: (0.027, 0.037), phase: (0.5, 0.6) },
    // The treble: small and quick, wandering widest.
    Cloud { size: (0.3, 0.26), home: (0.5, 0.42), reach: (0.3, 0.16), speed: (0.047, 0.053), phase: (0.2, 0.9) },
];

impl Cloud {
    fn opacity(part: f32) -> f32 {
        0.13 + 0.24 * part
    }

    fn blur(diameter: f32) -> f32 {
        (diameter * 0.45).clamp(60.0, 220.0)
    }

    fn shape(&self, bounds: Bounds<Pixels>, flow: f32, part: f32) -> (Bounds<Pixels>, f32, f32) {
        let width = f32::from(bounds.size.width);
        let area = (f32::from(bounds.size.height) - lyrics_screen::ROW_HEIGHT).max(1.0);
        let turn = |speed: f32, phase: f32| ((flow * speed + phase) * TAU).sin();
        let x = width * (self.home.0 + self.reach.0 * turn(self.speed.0, self.phase.0));
        let y = area * (self.home.1 + self.reach.1 * turn(self.speed.1, self.phase.1));
        let swell = 1.0 + 0.3 * part;
        let (base_w, base_h) = (width * self.size.0, area * self.size.1);
        let (w, h) = (base_w * swell, base_h * swell);
        // Keep the cloud's bounds and opacity continuous. At either blur limit
        // a fixed radius would change its texture on every small change of level.
        // Scale the same texture through each 1% step, within 0.5% of the limit.
        let reference = (swell * 100.0).round() / 100.0;
        let blur = Self::blur(base_w.min(base_h) * reference) * (swell / reference);
        let shape = centred(x + f32::from(bounds.origin.x), y + f32::from(bounds.origin.y), w, h);
        (shape, w.min(h) / 2.0, blur)
    }
}

/// Bars of the halo along each lit edge of the cover.
const HALO_BARS: usize = 22;
const HALO_BLUR: [f32; 2] = [70., 90.];
/// How far the bars stand off the full-size cover, how wide and how long they are at
/// most; around a smaller cover they stand closer and reach less far.
const HALO_GAP: f32 = 12.0;
const HALO_BAR_WIDTH: f32 = 3.0;
const HALO_BAR_LENGTH: f32 = 26.0;

/// The level of the spectrum at `place` from 0 (the lowest band) to 1 (the highest),
/// between bands where it falls between them.
fn level_at(levels: &[f32; BANDS], place: f32) -> f32 {
    let at = place.clamp(0.0, 1.0) * (BANDS - 1) as f32;
    let low = at.floor() as usize;
    let high = (low + 1).min(BANDS - 1);
    levels[low] + (levels[high] - levels[low]) * (at - low as f32)
}

fn halo_scale(width: f32) -> f32 {
    (width / lyrics_screen::COVER).clamp(0.5, 1.0)
}

/// Two pools of light turn around opposite sides of the cover.
fn halo(scene: &Scene, cover: Bounds<Pixels>) -> [Light; 2] {
    let Bands { bass, treble, .. } = scene.bands;
    let width = f32::from(cover.size.width);
    let scale = halo_scale(width);
    let radius = lyrics_screen::cover_corner(width);
    let angle = scene.flow * 0.22;
    let reach = (14.0 + 16.0 * bass) * scale;
    let offset = point(px(angle.cos() * reach), px(angle.sin() * reach));
    [
        Light {
            shape: (cover + offset).dilate(px((4.0 + 26.0 * bass) * scale)),
            radius,
            blur: HALO_BLUR[0] * scale,
            color: with_alpha(scene.light, 0.22 + 0.3 * bass),
        },
        Light {
            shape: (cover - offset).dilate(px((2.0 + 22.0 * treble) * scale)),
            radius,
            blur: HALO_BLUR[1] * scale,
            color: with_alpha(scene.light_2, 0.18 + 0.28 * treble),
        },
    ]
}

/// Paint these sharp edges at the native resolution, above the soft lights.
fn halo_bars(scene: &Scene, alpha: f32, cover: Bounds<Pixels>, window: &mut Window) {
    let live = scene.bands.live;
    let (left, top) = (f32::from(cover.origin.x), f32::from(cover.origin.y));
    let (width, height) = (f32::from(cover.size.width), f32::from(cover.size.height));
    let scale = halo_scale(width);
    let corner = lyrics_screen::cover_corner(width);
    let (gap, bar_length) = (HALO_GAP * scale, HALO_BAR_LENGTH * scale);
    if live <= 0.0 {
        return;
    }
    // The bars: up the left edge, across the top and down the right edge, the bass in
    // the middle of the top and the treble at the bottom of the sides.
    let along = |length: f32, index: usize| {
        let free = length - 2.0 * corner;
        corner + free * (index as f32 + 0.5) / HALO_BARS as f32
    };
    // Brighter as they reach further, from the cover's light at the base to the second
    // light at the tip.
    let radius = px(HALO_BAR_WIDTH / 2.0);
    let paint_bar = |window: &mut Window, bar: Bounds<Pixels>, angle: f32, level: f32| {
        let base = with_alpha(scene.light, (0.35 + 0.5 * level) * alpha * live);
        let tip = with_alpha(scene.light_2, (0.12 + 0.3 * level) * alpha * live);
        let gradient = linear_gradient(angle, linear_color_stop(base, 0.0), linear_color_stop(tip, 1.0));
        window.paint_quad(fill(bar, gradient).corner_radii(radius));
    };
    for index in 0..HALO_BARS {
        // Where in the spectrum each bar is, from 0 (the bass) to 1 (the treble): the
        // treble at the bottom of the sides, rising to the middle at the top corners,
        // the bass in the middle of the top edge.
        let side_place = 1.0 - 0.5 * index as f32 / (HALO_BARS - 1) as f32;
        let top_place = ((index as f32 + 0.5) / HALO_BARS as f32 - 0.5).abs();
        let side_level = level_at(&scene.levels, side_place);
        let top_level = level_at(&scene.levels, top_place);
        // Squared, so that the bars stay short around the band's mean and reach out on
        // its peaks: a ring of even bars would read as a ruler.
        let side_length = 2.0 + bar_length * side_level * side_level;
        let top_length = 2.0 + bar_length * top_level * top_level;
        // Left edge, from the bottom up; right edge, the same.
        let y = top + height - along(height, index);
        let left_bar = Bounds::new(
            point(px(left - gap - side_length), px(y - HALO_BAR_WIDTH / 2.0)),
            size(px(side_length), px(HALO_BAR_WIDTH)),
        );
        let right_bar = Bounds::new(
            point(px(left + width + gap), px(y - HALO_BAR_WIDTH / 2.0)),
            size(px(side_length), px(HALO_BAR_WIDTH)),
        );
        // Top edge, from the left.
        let x = left + along(width, index);
        let top_bar = Bounds::new(
            point(px(x - HALO_BAR_WIDTH / 2.0), px(top - gap - top_length)),
            size(px(HALO_BAR_WIDTH), px(top_length)),
        );
        paint_bar(window, left_bar, 270.0, side_level);
        paint_bar(window, right_bar, 90.0, side_level);
        paint_bar(window, top_bar, 0.0, top_level);
    }
}

/// Specks of the drift.
const SPECKS: usize = 56;

/// A number from 0 to 1 that looks random, the same for the same `seed`.
fn noise(seed: u32) -> f32 {
    let mut x = seed.wrapping_mul(0x9e37_79b9) ^ 0x85eb_ca6b;
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^= x >> 16;
    (x & 0x00ff_ffff) as f32 / 0x0100_0000 as f32
}

fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// The drift: specks of the cover's light rising from above the transport row and
/// fading out on the way up, swaying a little, brighter with the treble.
fn drift(scene: &Scene, alpha: f32, bounds: Bounds<Pixels>, window: &mut Window) {
    let (width, height) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
    let bottom = height - lyrics_screen::ROW_HEIGHT - 24.0;
    let top = 40.0;
    let travel = (bottom - top).max(1.0);
    let Bands { treble, live, .. } = scene.bands;
    for index in 0..SPECKS {
        let seed = index as u32 * 5;
        let (r1, r2, r3, r4, r5) = (noise(seed), noise(seed + 1), noise(seed + 2), noise(seed + 3), noise(seed + 4));
        let speed = 0.6 + 0.8 * r2;
        let rise = (r4 + scene.flow * speed / 26.0).fract();
        let sway = (6.0 + 16.0 * r5) * ((scene.flow * (0.25 + 0.35 * r1) + r4 * TAU).sin());
        let x = r1 * width + sway;
        let y = bottom - rise * travel;
        let fade = smoothstep(0.0, 0.12, rise) * (1.0 - smoothstep(0.65, 1.0, rise));
        let twinkle = 0.5 + 0.5 * ((scene.flow * (1.3 + r3) + r5 * TAU).sin());
        let brightness = 0.22 + live * (0.18 * twinkle + 0.45 * treble);
        let speck_alpha = fade * brightness * alpha;
        if speck_alpha <= 0.004 {
            continue;
        }
        let radius = 1.0 + 2.4 * r3 * r3 + 1.2 * treble * r3;
        let color = if index % 3 == 0 { scene.light_2 } else { scene.light };
        let origin = bounds.origin;
        let dot = centred(x + f32::from(origin.x), y + f32::from(origin.y), radius * 2.0, radius * 2.0);
        if radius > 2.0 {
            Light { shape: dot, radius, color, blur: radius * 3.0 }.paint(window, speck_alpha * 0.55);
        }
        window.paint_quad(fill(dot, with_alpha(color, speck_alpha)).corner_radii(px(radius)));
    }
}

/// The light behind the play button and the About icon.
#[derive(Clone, Copy, Default)]
pub struct MusicLight {
    average: f32,
    playing_for: f32,
    /// Current brightness and spread, from zero to one.
    pub level: f32,
}

impl MusicLight {
    /// Advance the light by `dt` seconds, using the same easing as Aurora.
    pub fn follow(mut self, bands: Bands, dt: f32) -> Self {
        // Leave headroom for a loud entrance, even in a track with little bass.
        let energy = 0.45 * bands.bass + 0.55 * bands.energy;
        // The meter fades in on Play. Learn the level of the passage before
        // comparing it to its recent past, also when a view opens mid-song.
        self.playing_for = if bands.live < 1.0 { 0.0 } else { self.playing_for + dt };
        let starting = self.playing_for <= 0.25;
        if starting {
            self.average = energy;
        } else {
            self.average += (energy - self.average) * (1.0 - (-dt / 1.2).exp());
        }
        let surge = (energy - self.average).max(0.0);
        // Keep the track-relative level even after the rolling average
        // catches up. Accents only use the remaining headroom.
        let sustained = 0.86 * smoothstep(0.06, 0.91, energy);
        let accent = 0.48 * smoothstep(0.0, 0.65, surge);
        let target = sustained + (1.0 - sustained) * accent;
        let seconds = if !starting && target > self.level { SWELL } else { EBB };
        self.level += (target - self.level) * (1.0 - (-dt / seconds).exp());
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interrupted_visuals_keep_their_visible_opacity_and_paint_order() {
        use LyricsVisual::{Aurora, Drift, Glow, Halo, None};

        let partial = blend(&Layers::new(), Aurora, 0.25);
        assert_eq!(blend(&partial, None, 0.0), partial);
        assert_eq!(blend(&partial, None, 0.5).as_slice(), &[(Aurora, 0.125)]);
        assert!(blend(&partial, None, 1.0).is_empty());

        let mut layers = blend(&partial, Glow, 0.5);
        assert_eq!(blend(&layers, Aurora, 0.5).as_slice(), &[(Aurora, 0.5625), (Glow, 0.25)]);
        for target in [Halo, Drift, Glow, Aurora, None].into_iter().cycle().take(100) {
            assert_eq!(blend(&layers, target, 0.0), layers);
            layers = blend(&layers, target, 0.25);
            assert!(layers.len() <= 4);
        }
        assert_eq!(blend(&layers, Halo, 1.0).as_slice(), &[(Halo, 1.0)]);
    }

    #[test]
    fn every_visual_but_none_wants_the_spectrum() {
        assert!(!LyricsVisual::None.wants_spectrum());
        for visual in [LyricsVisual::Glow, LyricsVisual::Aurora, LyricsVisual::Halo, LyricsVisual::Drift] {
            assert!(visual.wants_spectrum(), "{visual:?}");
        }
        assert_eq!(LyricsVisual::default(), LyricsVisual::Aurora);
    }

    #[test]
    fn bands_ease_out_with_the_music() {
        let playing = Levels { bands: [0.5; BANDS], live: 1.0 };
        let bands = Bands::of(&playing);
        assert!((bands.bass - 0.5).abs() < 1e-6 && (bands.treble - 0.5).abs() < 1e-6);
        let settling = Levels { bands: [0.5; BANDS], live: 0.5 };
        assert!((Bands::of(&settling).energy - 0.25).abs() < 1e-6);
        assert_eq!(Bands::of(&Levels::REST), Bands::default());
    }

    #[test]
    fn small_changes_in_level_keep_the_same_blur_profile_even_at_the_limits() {
        for (width, height) in [(640., 400.), (1260., 720.), (2560., 1440.), (3840., 2160.)] {
            let frame = Bounds::new(point(px(0.), px(0.)), size(px(width), px(height)));
            for cloud in &CLOUDS {
                let mut last = None;
                let mut changes = 0;
                for i in 0..=600 {
                    let (bounds, radius, blur) = cloud.shape(frame, 0.0, i as f32 / 600.);
                    let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
                    let expected = (w.min(h) * 0.45).clamp(60., 220.);
                    assert!((blur - expected).abs() <= 0.0051 * expected);
                    let profile = [w, h, radius].map(|v| (v / blur * 256.).round());
                    if let Some((old_w, old_profile)) = last {
                        assert!(w > old_w);
                        changes += usize::from(old_profile != profile);
                    }
                    last = Some((w, profile));
                }
                assert!(changes <= 30, "{width} × {height}: {changes}");
            }
        }
    }

    #[test]
    fn aurora_follows_each_cloud_over_elapsed_time_and_rests_without_an_extra_frame() {
        let levels = Levels {
            bands: std::array::from_fn(|i| {
                if i < 3 {
                    1.0
                } else if i < 8 {
                    0.5
                } else {
                    0.0
                }
            }),
            live: 1.0,
        };
        for fps in [30, 60, 120] {
            let mut clouds = [0.0; 3];
            for _ in 0..fps / 10 {
                cloud_levels(&mut clouds, &levels, 1.0 / fps as f32);
            }
            let expected = 1.0 - (-2.0_f32).exp();
            assert!((clouds[0] - expected).abs() < 1e-6);
            assert!((clouds[1] - 0.5 * expected).abs() < 1e-6);
            assert_eq!(clouds[2], 0.0);
            let held = clouds;
            assert_eq!(cloud_levels(&mut clouds, &levels, 0.0), held);
            assert_eq!(cloud_levels(&mut clouds, &Levels::REST, 0.0), [0.0; 3]);
            let resuming = Levels { live: 0.1, ..levels };
            assert_eq!(cloud_levels(&mut clouds, &resuming, 0.0), held.map(|v| v * 0.1));
        }
    }

    #[test]
    fn levels_between_bands() {
        let mut levels = [0.0; BANDS];
        levels[0] = 1.0;
        assert_eq!(level_at(&levels, 0.0), 1.0);
        assert!(level_at(&levels, 0.5 / (BANDS - 1) as f32) - 0.5 < 1e-6);
        assert_eq!(level_at(&levels, 1.0), 0.0);
        assert_eq!(level_at(&levels, 7.0), 0.0, "clamped");
    }

    #[test]
    fn noise_is_spread_and_repeatable() {
        let values: Vec<f32> = (0..1000).map(noise).collect();
        assert!(values.iter().all(|value| (0.0..1.0).contains(value)));
        let mean = values.iter().sum::<f32>() / values.len() as f32;
        assert!((mean - 0.5).abs() < 0.05, "{mean}");
        assert_eq!(noise(42), noise(42));
    }
}
