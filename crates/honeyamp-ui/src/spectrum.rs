//! One spectrum for everything that moves with the music: the player bar's bars, the
//! marker of the playing track, the equalizer of the search popup, the glow behind
//! the full-screen lyrics and the menu bar panel.
//!
//! The application installs a [source](set_source) that analyses what is heard into
//! the loudness of [`BANDS`] bands, in decibels. Views ask for [`levels`] while they
//! draw; that is what drives the engine, so nothing is analysed while no view that
//! shows a spectrum is on screen, and the engine itself owns no timer:
//!
//! - Views and windows share an analysis roughly every [`ANALYSIS_EVERY`].
//! - The source sets the reference for the whole track. The same sound always has
//!   the same target height, even after a seek or a long quiet passage.
//! - A bar rises at once to a louder analysis ([`ATTACK`], within a frame), so a beat
//!   shows when it is heard. Falling, it waits a moment at its peak ([`HOLD`]), then
//!   glides down from where it was over most of the time between analyses ([`GLIDE`])
//!   and sinks slowly ([`DECAY`]): drawn at the display's rate, it moves smoothly.
//! - While music plays the views keep asking for frames ([`levels`] asks for the next
//!   one); when it stops the bars settle and the views ease back to their resting
//!   shapes ([`Levels::live`]), then no more frames are asked for. With reduced motion
//!   every view stays at rest.

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::Instant,
};

use gpui::{
    App, Bounds, Canvas, Context, Global, Pixels, Rgba, Window, canvas, fill, linear_color_stop, linear_gradient,
    point, prelude::*, px, size,
};

pub use crate::power::Pace;
use crate::{
    motion::{Clock, lerp},
    theme::{Frame, Theme},
    tint::mix,
};

/// Bands of an analysis, low frequencies first.
pub const BANDS: usize = 12;

/// The loudness of each band in decibels, low frequencies first: one analysis of what
/// is heard.
pub type Analysis = [f32; BANDS];

/// Four spectral probes per compact band.
pub const DETAIL: usize = BANDS * 4;

/// Both views use the same samples and filters.
#[derive(Clone, Copy)]
pub struct Reading {
    /// Full bands for the player bar and background animations.
    pub compact: Analysis,
    /// Narrow bands for the wider spectrum under the cover.
    pub detail: [f32; DETAIL],
}

/// Nominal time between analyses, in seconds.
pub const ANALYSIS_EVERY: f64 = 1.0 / 60.0;

/// A 60 Hz frame can arrive a little early. Reusing the last sample then
/// freezes the target for two frames, especially on 16 ms timers.
fn reuse_analysis(elapsed: f64) -> bool {
    elapsed < ANALYSIS_EVERY - 0.002
}

/// How quickly a bar rises and falls: the time constants of its approach, in seconds.
/// Rising is nearly immediate (nine tenths of the way in one frame at 60 Hz): a slower
/// rise makes the bars look late.
pub const ATTACK: f32 = 0.007;
/// See [`ATTACK`].
pub const DECAY: f32 = 0.06;
/// How long a bar stays at a peak before it falls, in seconds.
pub const HOLD: f32 = 0.02;
/// Over what share of the time between two analyses the bars glide to the newer one.
///
/// On a display faster than the analyses (120 Hz, an analysis every other frame) a
/// glide over much less than the whole gap moves the aim unevenly: most of the way on
/// the first frame, the rest on the second, a 60 Hz judder on every rise. Over nine
/// tenths of the gap the two frames share the way almost evenly (56 % and 44 %), for
/// 15 ms of glide: less than a frame at 60 Hz.
pub const GLIDE: f32 = 0.9;
/// Keep quiet bands linear in dB. Above -27 dB, ease toward full height
/// so a -21 dB peak clears 90% and louder hits still differ.
fn band_level(db: f32) -> f32 {
    if !db.is_finite() {
        return 0.0;
    }
    const KNEE: f32 = 0.76;
    if db <= -27.0 {
        return KNEE * ((db + 54.0) / 27.0).max(0.0);
    }
    1.0 - (1.0 - KNEE) * (-(db + 27.0) / 6.0).exp()
}

/// How long the views take to ease into their resting shapes when the music stops,
/// and out of them when it starts, in seconds.
const LIVE_EASE: f32 = 0.45;
/// A bar lower than this is at rest.
const REST: f32 = 0.002;

/// The bars of the engine at one moment.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Levels<const COUNT: usize = BANDS> {
    /// The level of each band from 0 to 1, low frequencies first.
    pub bands: [f32; COUNT],
    /// How much the views follow the music, from 0 (at rest: they show their resting
    /// shape) to 1 (playing).
    pub live: f32,
}

impl<const COUNT: usize> Levels<COUNT> {
    /// Everything at rest.
    pub const REST: Self = Levels { bands: [0.0; COUNT], live: 0.0 };
}

impl Levels {
    /// The heights of `N` bars, as shares of the full height: the bands shared out
    /// among them ([`group`]), each at least `floor` while music plays, and eased into
    /// `rest` (the view's resting shape) as the music stops.
    pub fn bars<const N: usize>(&self, rest: [f32; N], floor: f32) -> [f32; N] {
        let grouped: [f32; N] = group(&self.bands);
        std::array::from_fn(|bar| lerp(rest[bar], meter_target(grouped[bar], floor), self.live))
    }
}

/// The height a bar aims for at a level from 0 to 1, as a share of its full height,
/// never below `floor`.
pub fn meter_target(level: f32, floor: f32) -> f32 {
    let level = if level.is_finite() { level.clamp(0.0, 1.0) } else { 0.0 };
    floor + (1.0 - floor) * level
}

/// The bands shared out evenly among `N` bars, each as loud as its loudest band: a
/// mean of several bands would hardly move.
pub fn group<const N: usize>(levels: &[f32]) -> [f32; N] {
    let count = levels.len();
    std::array::from_fn(|bar| {
        let start = bar * count / N;
        let end = ((bar + 1) * count / N).max(start + 1).min(count);
        levels.get(start..end).unwrap_or_default().iter().copied().fold(0.0, f32::max)
    })
}

/// The state of the bars between frames; [`levels`] drives the one the application
/// shares. Times are seconds on any steady clock.
#[derive(Clone, Debug)]
pub struct Meter<const COUNT: usize = BANDS> {
    levels: [f32; COUNT],
    /// Where the bars aim, gliding from `from` to `to` over `interval` after `to_at`.
    from: [f32; COUNT],
    to: [f32; COUNT],
    to_at: f64,
    interval: f32,
    /// Since when each bar has stood at or above its aim.
    held: [f32; COUNT],
    /// When the last analysis came, and the last step.
    analysed: Option<f64>,
    stepped: Option<f64>,
    live: f32,
    playing: bool,
}

impl<const COUNT: usize> Default for Meter<COUNT> {
    fn default() -> Self {
        Self {
            levels: [0.0; COUNT],
            from: [0.0; COUNT],
            to: [0.0; COUNT],
            to_at: 0.0,
            interval: ANALYSIS_EVERY as f32,
            held: [0.0; COUNT],
            analysed: None,
            stepped: None,
            live: 0.0,
            playing: false,
        }
    }
}

impl<const COUNT: usize> Meter<COUNT> {
    /// Bars at rest.
    pub fn new() -> Self {
        Self::default()
    }

    /// Takes an analysis made at `at`.
    pub fn push(&mut self, analysis: &[f32; COUNT], at: f64) {
        let since = self.analysed.map_or(ANALYSIS_EVERY as f32, |last| (at - last) as f32);
        self.analysed = Some(at);
        self.aim(analysis.map(band_level), at, since);
        self.playing = true;
    }

    /// Nothing plays at `at`: the bars fall to rest and the views ease into their
    /// resting shapes.
    pub fn silence(&mut self, at: f64) {
        if self.playing || self.to.iter().any(|&to| to > 0.0) {
            let since = self.analysed.map_or(ANALYSIS_EVERY as f32, |last| (at - last) as f32);
            self.aim([0.0; COUNT], at, since);
        }
        self.analysed = Some(at);
        self.playing = false;
    }

    /// Glides from where the bars aim now to `targets`, over part of the time the last
    /// analysis took to come.
    fn aim(&mut self, targets: [f32; COUNT], at: f64, since: f32) {
        self.from = std::array::from_fn(|band| self.target(band, at));
        self.to = targets;
        self.to_at = at;
        self.interval = (since * GLIDE).clamp(1.0 / 240.0, 0.1);
    }

    /// Where a band aims at `at`.
    fn target(&self, band: usize, at: f64) -> f32 {
        let t = (((at - self.to_at) as f32) / self.interval).clamp(0.0, 1.0);
        lerp(self.from[band], self.to[band], t)
    }

    /// Moves the bars on to `at`.
    pub fn step(&mut self, at: f64) {
        let dt = self.stepped.map_or(0.0, |last| ((at - last) as f32).clamp(0.0, 0.1));
        self.stepped = Some(at);
        if dt <= 0.0 {
            return;
        }
        let rise = 1.0 - (-dt / ATTACK).exp();
        let fall = 1.0 - (-dt / DECAY).exp();
        for band in 0..COUNT {
            // A louder analysis is aimed at straight away; only falls glide.
            let target = if self.to[band] > self.from[band] { self.to[band] } else { self.target(band, at) };
            let level = &mut self.levels[band];
            if target >= *level {
                *level += (target - *level) * rise;
                self.held[band] = 0.0;
            } else {
                self.held[band] += dt;
                if self.held[band] > HOLD {
                    *level += (target - *level) * fall;
                }
            }
            if *level < REST && target <= 0.0 {
                *level = 0.0;
            }
        }
        let goal = if self.playing { 1.0 } else { 0.0 };
        let way = dt / LIVE_EASE;
        self.live = if goal > self.live { (self.live + way).min(goal) } else { (self.live - way).max(goal) };
    }

    /// The bars now.
    pub fn levels(&self) -> Levels<COUNT> {
        Levels { bands: self.levels, live: self.live }
    }

    /// Whether the bars move: music plays, or the bars and the views are still on
    /// their way to rest.
    pub fn is_active(&self) -> bool {
        self.playing || self.live > 0.0 || self.levels.iter().any(|&level| level > 0.0)
    }
}

/// What analyses the music: the loudness of each band while music plays, `None`
/// while it does not.
pub type Source = Rc<dyn Fn() -> Option<Reading>>;

/// The engine the application shares, a GPUI global.
pub struct Engine {
    source: Option<Source>,
    meter: RefCell<Meter>,
    lyrics: RefCell<Meter<DETAIL>>,
    anchor: Instant,
    /// When the source was last asked.
    asked: Cell<Option<(f64, Option<Reading>)>>,
}

impl Global for Engine {}

impl Engine {
    fn invalidate(&self) {
        // A cached pause on the first frame after Play would leave a resting
        // meter with no reason to request another frame.
        self.asked.set(None);
    }

    fn sample(&self, now: f64, still: bool) -> (f64, Option<Reading>) {
        if let Some(sample) = self.asked.get().filter(|(at, _)| reuse_analysis(now - at)) {
            return sample;
        }
        let sample = (now, self.source.as_ref().filter(|_| !still).and_then(|source| source()));
        self.asked.set(Some(sample));
        sample
    }
}

impl Default for Engine {
    fn default() -> Self {
        Self {
            source: None,
            meter: RefCell::default(),
            lyrics: RefCell::default(),
            anchor: Instant::now(),
            asked: Cell::new(None),
        }
    }
}

/// Installs what analyses the music ([`Source`]). Without one every spectrum stays at
/// rest.
pub fn set_source(cx: &mut App, source: impl Fn() -> Option<Analysis> + 'static) {
    set_detailed_source(cx, move || {
        let compact = source()?;
        Some(Reading { compact, detail: std::array::from_fn(|i| compact[i * BANDS / DETAIL]) })
    });
}

/// Install an analyser that measures both resolutions in a single pass.
pub fn set_detailed_source(cx: &mut App, source: impl Fn() -> Option<Reading> + 'static) {
    cx.default_global::<Engine>().source = Some(Rc::new(source));
    wake(cx);
}

/// Music started or stopped: the views that show a spectrum draw a frame, which
/// gets them following it (or settling) again. Views observe the [`Engine`] global
/// for this ([`observe`]).
pub fn wake(cx: &mut App) {
    cx.update_default_global::<Engine, _>(|engine, _| engine.invalidate());
}

/// Makes a view draw a frame whenever music starts or stops ([`wake`]).
pub fn observe<V: 'static>(cx: &mut Context<V>) {
    cx.observe_global::<Engine>(|_, cx| cx.notify()).detach();
}

/// The bars for the frame `window` draws, for the view animation `what` (named in the
/// debug overlay) of `pace`. While the bars move it asks for the next frame of the
/// view that draws, as often as the power tier allows `pace`
/// ([`crate::power::request_frame`]); at rest, and with reduced motion, it asks for
/// nothing. Where the power tier holds what moves still ([`crate::power::still`]),
/// the music is not analysed and the bars settle as if it had stopped.
pub fn levels(window: &Window, cx: &App, what: &'static str, pace: Pace) -> Levels {
    draw_levels(window, cx, what, pace, |engine| &engine.meter, |r| r.compact)
}

/// Return None when the view should paint its previous value unchanged.
pub(crate) fn playing_levels(
    window: &Window,
    cx: &App,
    what: &'static str,
    tick: &crate::power::PlayingTick,
) -> Option<Levels> {
    paced_levels(window, cx, what, Pace::Playing, tick.due(window, cx))
}

pub(crate) fn paced_levels(window: &Window, cx: &App, what: &'static str, pace: Pace, due: bool) -> Option<Levels> {
    if Clock::global(cx).reduce_motion() {
        return Some(Levels::REST);
    }
    if due {
        return Some(levels(window, cx, what, pace));
    }
    // A faster reminder can displace ours, or Play can wake a resting
    // meter in the same tick. Leave a settled, paused view asleep.
    if let Some(engine) = cx.try_global::<Engine>()
        && (engine.asked.get().is_none() || engine.meter.borrow().is_active())
    {
        crate::power::request_frame(window, cx, pace);
    }
    None
}

fn draw_levels<const N: usize>(
    window: &Window,
    cx: &App,
    what: &'static str,
    pace: Pace,
    select: impl Fn(&Engine) -> &RefCell<Meter<N>>,
    bands: impl Fn(Reading) -> [f32; N],
) -> Levels<N> {
    let Some(engine) = cx.try_global::<Engine>() else { return Levels::REST };
    if Clock::global(cx).reduce_motion() {
        return Levels::REST;
    }
    let still = crate::power::still(cx);
    let now = engine.anchor.elapsed().as_secs_f64();
    let meter = select(engine);
    let Ok(mut meter) = meter.try_borrow_mut() else { return Levels::REST };
    let (at, analysis) = engine.sample(now, still);
    // A hidden meter may have missed both a pause and a change of track.
    if meter.analysed.is_some_and(|last| at - last > 1.0) {
        *meter = Meter::new();
    }
    if meter.analysed != Some(at) {
        match analysis.map(bands) {
            Some(analysis) => meter.push(&analysis, at),
            None => meter.silence(at),
        }
    }
    meter.step(now);
    if meter.is_active() {
        crate::debug::animate_at(window, cx, what, pace);
    }
    meter.levels()
}

/// A separate view keeps fast spectrum frames out of the lyrics layout.
pub(crate) struct LyricsBars(pub(crate) u8);

impl Render for LyricsBars {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Frame::begin(window, cx).palette;
        let heard = draw_levels(window, cx, "lyrics bars", Pace::LyricsBars, |e| &e.lyrics, |r| r.detail);
        bars(&heard, usize::from(self.0), palette.accent, palette.accent_soft)
    }
}

/// Space between bars, as a share of a bar's width.
const GAP_SHARE: f32 = 0.7;
/// The shortest bar, as a share of the height.
const FLOOR: f32 = 0.08;

/// The small spectrum of the player bar: one bar per band, rising from the floor.
pub struct Spectrum {
    bars: usize,
}

impl Spectrum {
    /// A spectrum of `bars` bars (the bands are shared out among them).
    pub fn new(bars: usize, cx: &mut Context<Self>) -> Self {
        cx.observe_global::<Theme>(|_, cx| cx.notify()).detach();
        observe(cx);
        Self { bars: bars.max(1) }
    }

    /// Number of bars.
    pub fn bars(&self) -> usize {
        self.bars
    }
}

impl Render for Spectrum {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = Frame::begin(window, cx).palette;
        let levels = self::levels(window, cx, "spectrum", Pace::Spectrum);
        let (low, high) = (palette.accent, mix(palette.accent_soft, palette.white(1.0), 0.35));
        let count = self.bars;
        let heights = bar_heights(&levels, count);
        canvas(
            |_, _, _| (),
            move |bounds, _, window, cx| {
                window.paint_animation(
                    cx,
                    |window, _| paint_bars::<BANDS>(bounds, window, &heights, low, high),
                    move |window, cx| {
                        let palette = Frame::sample(window, cx).palette;
                        let levels = self::levels(window, cx, "spectrum", Pace::Spectrum);
                        let high = mix(palette.accent_soft, palette.white(1.0), 0.35);
                        paint_bars::<BANDS>(bounds, window, &bar_heights(&levels, count), palette.accent, high);
                    },
                );
            },
        )
        .size_full()
    }
}

/// Interpolate between measured bands on wide displays. Keep peak levels when
/// several bands share a bar in a small meter.
fn bar_level<const N: usize>(bands: &[f32; N], bar: usize, count: usize) -> f32 {
    if N == DETAIL && count <= N {
        // Average by overlap so non-divisors such as 36 have equally wide bands.
        let start = bar * N;
        let end = start + N;
        let mut sum = 0.0;
        for (i, band) in bands.iter().enumerate().take(end.div_ceil(count)).skip(start / count) {
            let overlap = end.min((i + 1) * count) - start.max(i * count);
            sum += band * overlap as f32;
        }
        return sum / N as f32;
    }
    if count > N {
        let at = bar as f32 * (N - 1) as f32 / (count - 1) as f32;
        let left = at.floor() as usize;
        return lerp(bands[left], bands[(left + 1).min(N - 1)], at.fract());
    }
    let start = bar * N / count;
    let end = (bar + 1) * N / count;
    bands[start..end].iter().copied().fold(0.0, f32::max)
}

/// `count` bars of `levels` rising from a floor, filling their parent, coloured from
/// `low` at the bottom to `high` at the top: the look of the player bar's spectrum.
pub fn bars<const N: usize>(levels: &Levels<N>, count: usize, low: Rgba, high: Rgba) -> Canvas<()> {
    let heights = bar_heights(levels, count);
    canvas(|_, _, _| (), move |bounds, _, window, _| paint_bars::<N>(bounds, window, &heights, low, high)).size_full()
}

fn bar_heights<const N: usize>(levels: &Levels<N>, count: usize) -> Vec<f32> {
    let count = count.max(1);
    (0..count)
        .map(|bar| {
            let level = bar_level(&levels.bands, bar, count);
            lerp(FLOOR, meter_target(level, FLOOR), levels.live)
        })
        .collect()
}

fn paint_bars<const N: usize>(bounds: Bounds<Pixels>, window: &mut Window, heights: &[f32], low: Rgba, high: Rgba) {
    let (width, height) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
    let count = heights.len().max(1) as f32;
    let bar = width / (count + (count - 1.0) * GAP_SHARE);
    // One layer for all the bars, which the scene then orders as one shape.
    window.paint_layer(|window| {
        for (index, share) in heights.iter().enumerate() {
            // The wide spectrum settles into circles, even in a short window.
            let bar_height = if N == DETAIL {
                let floor = bar.min(height);
                lerp(floor, height, ((share - FLOOR) / (1.0 - FLOOR)).clamp(0.0, 1.0))
            } else {
                share * height
            };
            let origin = point(
                bounds.origin.x + px(index as f32 * bar * (1.0 + GAP_SHARE)),
                bounds.origin.y + px(height - bar_height),
            );
            let gradient = linear_gradient(0.0, linear_color_stop(low, 0.0), linear_color_stop(high, 1.0));
            window.paint_quad(
                fill(Bounds::new(origin, size(px(bar), px(bar_height))), gradient)
                    .corner_radii(px(bar.min(bar_height) / 2.0)),
            );
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waking_between_frames_replaces_cached_silence_and_shares_the_new_sample() {
        let playing = Rc::new(Cell::new(false));
        let state = playing.clone();
        let engine = Engine {
            source: Some(Rc::new(move || {
                state.get().then_some(Reading { compact: [-12.0; BANDS], detail: [-12.0; DETAIL] })
            })),
            ..Engine::default()
        };
        assert!(engine.sample(0.0, false).1.is_none());
        playing.set(true);
        engine.invalidate();
        let (at, reading) = engine.sample(0.001, false);
        let mut meter = Meter::new();
        meter.push(&reading.unwrap().compact, at);
        assert!(meter.is_active());
        assert_eq!(engine.sample(0.002, false).0, at);
        playing.set(false);
        engine.invalidate();
        assert!(engine.sample(0.003, false).1.is_none());
    }

    #[test]
    fn early_frames_get_fresh_samples_but_views_share_one_reading() {
        assert!(reuse_analysis(0.001));
        assert!(reuse_analysis(1.0 / 120.0));
        assert!(reuse_analysis(2.0 / 180.0));
        assert!(!reuse_analysis(0.015));
        assert!(!reuse_analysis(0.016));
        assert!(!reuse_analysis(ANALYSIS_EVERY));
    }

    #[test]
    fn lyrics_bars_cover_the_same_spectrum_at_every_density() {
        let bands = std::array::from_fn::<_, DETAIL, _>(|i| i as f32);
        for count in 12..=48 {
            let mean = (0..count).map(|i| bar_level(&bands, i, count)).sum::<f32>() / count as f32;
            assert!((mean - 23.5).abs() < 0.001);
        }
        assert_eq!(bar_level(&bands, 0, 36), 0.25);
        assert_eq!(bar_level(&bands, 47, 48), 47.0);
    }

    #[test]
    fn loud_peaks_reach_the_top_without_flattening_the_chorus() {
        let mut meter = Meter::<DETAIL>::new();
        let peaks = std::array::from_fn(|i| -18.0 + i as f32 * 0.5);
        meter.push(&peaks, 0.0);
        assert!(meter.to.windows(2).all(|pair| pair[0] < pair[1]));
        assert!(meter.to[0] > 0.9 && meter.to[DETAIL - 1] < 1.0);
        assert_eq!(band_level(f32::NAN), 0.0);
        assert_eq!(band_level(-60.0), 0.0);
    }

    #[test]
    fn wide_bars_interpolate_and_compact_bars_keep_peaks() {
        let mut bands = [0.0; BANDS];
        bands[0] = 1.0;
        bands[BANDS - 1] = 0.75;
        assert_eq!(bar_level(&bands, 1, 2 * BANDS - 1), 0.5);
        assert_eq!(bar_level(&bands, 39, 40), 0.75);
        assert_eq!(bar_level(&bands, 0, 1), 1.0);
    }

    /// Runs the meter for `seconds` at 60 frames a second, an analysis per frame.
    fn run(meter: &mut Meter, start: f64, seconds: f64, analysis: impl Fn(f64) -> Option<Analysis>) -> f64 {
        let mut at = start;
        while at < start + seconds {
            match analysis(at) {
                Some(analysis) => meter.push(&analysis, at),
                None => meter.silence(at),
            }
            meter.step(at);
            at += 1.0 / 60.0;
        }
        at
    }

    #[test]
    fn sustained_chorus_keeps_its_height_and_leaves_room_for_the_finale() {
        let mut meter = Meter::new();
        let at = run(&mut meter, 0.0, 1.0, |_| Some([-24.0; BANDS]));
        let first = meter.levels().bands[0];
        let at = run(&mut meter, at, 6.0, |_| Some([-24.0; BANDS]));
        assert!((meter.levels().bands[0] - first).abs() < 0.001);
        let at = run(&mut meter, at, 2.0, |_| Some([-14.0; BANDS]));
        assert!(meter.levels().bands[0] > first + 0.10);
        let at = run(&mut meter, at, 1.0, |_| Some([-24.0; BANDS]));
        assert!((meter.levels().bands[0] - first).abs() < 0.001);
        run(&mut meter, at, 1.0, |_| Some([-44.0; BANDS]));
        assert!((0.2..0.3).contains(&meter.levels().bands[0]));
    }

    #[test]
    fn a_quiet_band_stays_low_beside_a_loud_one() {
        let mut meter = Meter::new();
        let mut analysis = [-20.0; BANDS];
        analysis[BANDS - 1] = -70.0;
        run(&mut meter, 0.0, 8.0, |_| Some(analysis));
        let levels = meter.levels();
        assert!(levels.bands[0] > 0.5, "steady music stands a little over the middle: {levels:?}");
        assert!(levels.bands[BANDS - 1] < 0.05, "near silence is not lifted into noise: {levels:?}");
    }

    #[test]
    fn a_second_hit_after_a_tenth_of_a_second_is_visible() {
        let mut meter = Meter::new();
        let at = run(&mut meter, 0.0, 1.0, |_| Some([-32.0; BANDS]));
        let heights: [f32; 7] = std::array::from_fn(|frame| {
            let db = if frame == 0 || frame == 6 { -18.0 } else { -32.0 };
            let now = at + frame as f64 * ANALYSIS_EVERY;
            meter.push(&[db; BANDS], now);
            meter.step(now);
            meter.levels().bands[0]
        });
        assert!(heights[0] - heights[5] > 0.15, "{heights:?}");
        assert!(heights[6] - heights[5] > 0.15, "{heights:?}");
    }

    #[test]
    fn bars_rise_quickly_hold_and_fall_slowly() {
        let mut meter = Meter::new();
        run(&mut meter, 0.0, 1.0, |_| Some([-80.0; BANDS]));
        meter.push(&[-10.0; BANDS], 1.0);
        meter.step(1.0);
        meter.step(1.0 + 1.0 / 60.0);
        let first = meter.levels().bands[0];
        assert!(first > 0.8 * meter.to[0], "most of the way up in one frame: {first}");
        for step in 2..=6 {
            meter.step(1.0 + f64::from(step) / 60.0);
        }
        let risen = meter.levels().bands[0];
        assert!(risen > 0.8, "up within 0.1 s: {risen}");
        meter.push(&[-80.0; BANDS], 1.1);
        meter.step(1.1 + 1.0 / 60.0);
        let held = meter.levels().bands[0];
        assert!((held - risen).abs() < 0.05, "held at the peak a moment: {held}");
        for step in 2..=9 {
            meter.step(1.1 + f64::from(step) / 60.0);
        }
        let falling = meter.levels().bands[0];
        assert!(falling < held - 0.3 && falling > 0.08, "falls, not drops: {falling}");
    }

    #[test]
    fn between_analyses_the_bars_glide() {
        let mut meter = Meter::new();
        meter.push(&[-80.0; BANDS], 0.0);
        meter.step(0.0);
        meter.push(&[-10.0; BANDS], 0.1);
        // Halfway to the next analysis, the aim is halfway there.
        let halfway = meter.target(0, 0.15);
        let end = meter.target(0, 0.2);
        assert!(halfway > 0.0 && halfway < end, "{halfway} {end}");
    }

    #[test]
    fn silence_settles_and_stops() {
        let mut meter = Meter::new();
        let at = run(&mut meter, 0.0, 2.0, |_| Some([-15.0; BANDS]));
        assert!(meter.is_active());
        assert!((meter.levels().live - 1.0).abs() < 1e-6);
        run(&mut meter, at, 3.0, |_| None);
        assert!(!meter.is_active(), "at rest: {:?}", meter.levels());
        assert_eq!(meter.levels(), Levels::REST);
    }

    #[test]
    fn views_ease_into_their_resting_shape() {
        let rest = [0.4, 0.9, 0.6];
        assert_eq!(Levels::REST.bars(rest, 0.2), rest);
        let playing = Levels { bands: [1.0; BANDS], live: 1.0 };
        assert_eq!(playing.bars(rest, 0.2), [1.0; 3]);
        let half = Levels { bands: [0.0; BANDS], live: 0.5 };
        assert!((half.bars(rest, 0.2)[1] - 0.55).abs() < 1e-6);
    }

    #[test]
    fn bars_take_the_loudest_band_of_their_share() {
        let mut levels = [0.0; BANDS];
        levels[0] = 0.9;
        levels[BANDS / 2] = 0.5;
        levels[BANDS - 1] = 0.7;
        assert_eq!(group::<3>(&levels), [0.9, 0.5, 0.7]);
        assert_eq!(group::<4>(&[0.25, 0.75]), [0.25, 0.25, 0.75, 0.75]);
        assert_eq!(group::<2>(&[]), [0.0, 0.0]);
        assert_eq!(meter_target(0.0, 0.2), 0.2);
        assert_eq!(meter_target(f32::NAN, 0.2), 0.2);
        assert_eq!(meter_target(1.0, 0.2), 1.0);
    }
}
