//! The waveform seek bar: the track's loudness as a row of rounded bars, the played
//! part lit.
//!
//! The loudness of the track is supplied as levels from 0 to 1, any number of them,
//! already on a perceptual scale fitted to the track (decibels, normalized per track;
//! [`levels_from_peaks`] makes them of plain peaks), so that its quiet and loud parts
//! differ visibly even when it is mastered loud. The view maps them to as many bars as
//! fit its width ([`resample`]), the quietest a short bar and the loudest the full
//! height ([`bar_height`]). It repaints only when the picture changes: a steady
//! playback position moves the lit edge a quarter of a bar at a time.

use std::{rc::Rc, sync::Arc};

use gpui::{
    AnyElement, Bounds, Context, DispatchPhase, Entity, EventEmitter, MouseExitEvent, Pixels, Rgba, Window, canvas,
    div, fill, point, prelude::*, px, size,
};

use crate::{
    motion::{Clock, Easing, Motion, Time, Tween},
    pointer::{self, Pointer},
    sized::sized,
    theme::{Frame, Theme},
    tint::mix,
};

/// Distance from one bar to the next, and the width of a bar.
const PITCH: f32 = 6.0;
const BAR: f32 = 4.0;
/// The bars of a track whose loudness is not known yet, as a share of the height: a
/// row of dots.
const FLOOR: f32 = 0.1;
/// The height of level 0, the track's quiet end, as a share of the height; level 1
/// fills it.
const LOW: f32 = 0.15;
/// [`levels_from_peaks`]: the percentiles of the peaks that give levels 0 and 1.
const LOW_PERCENTILE: f32 = 0.05;
const HIGH_PERCENTILE: f32 = 0.99;
/// The narrowest and the widest range of loudness spread over the bars, in decibels:
/// a track that hardly changes is not blown up into a jagged picture, and one with
/// long near-silences does not flatten the rest.
const MIN_RANGE_DB: f32 = 9.0;
const MAX_RANGE_DB: f32 = 36.0;
/// Quieter than this counts as silence, in decibels below full scale.
const SILENCE_DB: f32 = -70.0;
/// The lit edge moves in steps of a bar divided by this.
const STEPS_PER_BAR: f32 = 4.0;

/// What the user did on the seek bar. Positions are fractions of the track from 0
/// to 1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum WaveformEvent {
    /// The pointer is over this position, or left the bar (`None`).
    Hover(Option<f32>),
    /// The user is dragging and is at this position.
    Scrub(f32),
    /// The user clicked or released a drag here: seek.
    Seek(f32),
}

/// How many bars fit a width.
pub fn bar_count(width: f32) -> usize {
    if width.is_finite() && width >= BAR { ((width + PITCH - BAR) / PITCH).floor() as usize } else { 0 }
}

/// Maps peaks to `count` bars. With more peaks than bars each bar takes the
/// loudest peak of its stretch, so short loud moments stay visible; with fewer,
/// neighbouring bars repeat a peak. Values are clamped to `0..=1`.
///
/// ```
/// use honeyamp_ui::waveform::resample;
///
/// assert_eq!(resample(&[0.1, 0.9, 0.2, 0.3], 2), vec![0.9, 0.3]);
/// assert_eq!(resample(&[0.1, 0.9], 4), vec![0.1, 0.1, 0.9, 0.9]);
/// ```
pub fn resample(peaks: &[f32], count: usize) -> Vec<f32> {
    if peaks.is_empty() {
        return vec![0.0; count];
    }
    (0..count)
        .map(|bar| {
            let start = bar * peaks.len() / count;
            let end = ((bar + 1) * peaks.len() / count).clamp(start + 1, peaks.len());
            let peak = peaks[start.min(peaks.len() - 1)..end].iter().copied().fold(0.0_f32, f32::max);
            if peak.is_finite() { peak.clamp(0.0, 1.0) } else { 0.0 }
        })
        .collect()
}

/// The height of a bar for a level from 0 (the track's quiet end) to 1 (its loud
/// end), as a share of the full height.
pub fn bar_height(level: f32) -> f32 {
    LOW + (1.0 - LOW) * level.clamp(0.0, 1.0)
}

/// Levels for the seek bar from the peaks of a track, each linear from 0 to 1, for
/// waveforms that know no better (no loudness was measured). The peaks are taken in
/// decibels and fitted to the track: its 5th percentile gives level 0 and its 99th
/// level 1, so a loudly mastered track still shows its quiet and loud parts. Silence
/// is level 0.
///
/// ```
/// use honeyamp_ui::waveform::levels_from_peaks;
///
/// // A track mastered loud: everything between -12 and -3 dB.
/// let loud: Vec<f32> = (0..100).map(|i| 10f32.powf((-12.0 + 9.0 * i as f32 / 99.0) / 20.0)).collect();
/// let levels = levels_from_peaks(&loud);
/// assert!(levels[0] < 0.05 && levels[99] > 0.99, "{} .. {}", levels[0], levels[99]);
/// ```
pub fn levels_from_peaks(peaks: &[f32]) -> Vec<f32> {
    let decibels: Vec<Option<f32>> = peaks
        .iter()
        .map(|value| {
            let value = if value.is_finite() { value.abs().min(1.0) } else { 0.0 };
            let db = 20.0 * value.max(1e-9).log10();
            (db > SILENCE_DB).then_some(db)
        })
        .collect();
    let mut sorted: Vec<f32> = decibels.iter().flatten().copied().collect();
    if sorted.is_empty() {
        return vec![0.0; peaks.len()];
    }
    sorted.sort_by(f32::total_cmp);
    let at = |share: f32| sorted[((sorted.len() - 1) as f32 * share).round() as usize];
    let high = at(HIGH_PERCENTILE);
    let low = at(LOW_PERCENTILE).clamp(high - MAX_RANGE_DB, high - MIN_RANGE_DB);
    decibels.into_iter().map(|db| db.map_or(0.0, |db| ((db - low) / (high - low)).clamp(0.0, 1.0))).collect()
}

/// How much of bar `index` of `count` lies in the played part, from 0 to 1.
pub fn played_share(index: usize, count: usize, progress: f32) -> f32 {
    (progress.clamp(0.0, 1.0) * count as f32 - index as f32).clamp(0.0, 1.0)
}

/// Only the strength fades. Keep the last destination through fade-out while
/// the elapsed label returns to the actual position immediately.
struct Preview {
    at: f32,
    strength: Tween,
}

impl Preview {
    fn off() -> Self {
        Self { at: 0.0, strength: Tween::fixed(0.0) }
    }

    fn follow(&mut self, hover: Option<f32>, now: Time, clock: &Clock) {
        if let Some(at) = hover {
            self.at = at;
        }
        let target = f32::from(hover.is_some());
        if clock.reduce_motion() || self.strength.value(now) == target {
            self.strength = Tween::fixed(target);
        } else if self.strength.target() != target {
            let seconds = if hover.is_some() { 0.09 } else { 0.14 };
            let motion = Motion { seconds, ..Motion::POPUP_SHOW };
            self.strength = clock.tween_at(now, self.strength.value(now), target, motion);
        }
    }

    fn animating(&self, now: Time, progress: f32) -> bool {
        self.at != progress && !self.strength.done(now)
    }
}

/// The difference between the two lit shares is exactly the part of this
/// bar between the playhead and the destination, including partial end bars.
fn preview_alpha(played: f32, destination: f32, strength: f32) -> f32 {
    let change = destination - played;
    change * strength * if change > 0.0 { 0.20 } else { 0.28 }
}

/// How long a bar takes to grow to a new height, and how much later the last bar
/// starts than the first: the change sweeps from left to right.
const GROW: Motion = Motion { seconds: 0.32, easing: Easing::OutCubic, moves: true };
const SWEEP: f32 = 0.22;

/// A bar on its way from one height to another, as shares of the full height.
#[derive(Clone, Copy, Debug, PartialEq)]
struct BarMotion {
    from: f32,
    to: f32,
    start: Time,
    seconds: f32,
}

impl BarMotion {
    fn rest(height: f32) -> Self {
        Self { from: height, to: height, start: Time(0.0), seconds: 0.0 }
    }

    fn value(&self, now: Time) -> f32 {
        if self.seconds <= 0.0 || now.since(self.start) >= self.seconds {
            return self.to;
        }
        let t = GROW.easing.apply(now.since(self.start) / self.seconds);
        self.from + (self.to - self.from) * t
    }

    fn done(&self, now: Time) -> bool {
        self.seconds <= 0.0 || now.since(self.start) >= self.seconds
    }
}

/// Sends bars to new heights from where they are at `now`: each bar whose height
/// changes starts a little after the one to its left. `seconds` is zero to jump.
fn retarget(motions: &mut [BarMotion], targets: &[f32], now: Time, seconds: f32) {
    let count = motions.len().max(1) as f32;
    for (index, (motion, target)) in motions.iter_mut().zip(targets).enumerate() {
        if (motion.to - target).abs() < 1e-4 {
            continue;
        }
        let from = motion.value(now);
        let delay = if seconds > 0.0 { SWEEP * index as f32 / count } else { 0.0 };
        *motion = BarMotion { from, to: *target, start: now.after(delay), seconds };
    }
}

/// External playback has no audio samples to draw.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SeekStyle {
    /// Animate from dots as peaks arrive.
    Waveform,
    /// The listener switched the waveform off.
    Dots,
    /// Continuous progress for an external device.
    External,
}

impl SeekStyle {
    /// Choose a seek bar without depending on the state of the waveform cache.
    pub fn for_playback(external: bool, enabled: bool) -> Self {
        if external {
            Self::External
        } else if enabled {
            Self::Waveform
        } else {
            Self::Dots
        }
    }
}

/// How a seek bar handles pointer input for the current track.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SeekMode {
    /// There is no timeline, or the source only plays forward.
    Disabled,
    /// Hold the requested position while earlier playback ticks arrive.
    Immediate,
    /// The requested part may not have loaded. Wait for the decoder to land.
    Buffered,
}

impl SeekMode {
    /// A finite stream can allow seeking only within the bytes received so far.
    pub fn for_track(seekable: bool, buffered: bool) -> Self {
        if !seekable {
            Self::Disabled
        } else if buffered {
            Self::Buffered
        } else {
            Self::Immediate
        }
    }

    pub(crate) fn with_duration(self, duration: f32) -> Self {
        if duration.is_finite() && duration > 0.0 { self } else { Self::Disabled }
    }
}

/// The waveform seek bar view.
pub struct Waveform {
    peaks: Arc<[f32]>,
    /// The bar height for each level in `peaks` ([`bar_height`]).
    heights: Vec<f32>,
    progress: f32,
    progress_tick: Option<Entity<()>>,
    /// Each bar's height for the width of the last frame, on its way to the height
    /// of its peak: bars grow out of the row of dots as peaks arrive, and shrink back
    /// when the track changes.
    bars: Vec<BarMotion>,
    /// Whether the peaks or the shape changed since the heights were last set.
    stale: bool,
    hover: Option<f32>,
    preview: Preview,
    drag: Option<pointer::Drag>,
    // Position before release and when the command went out. Older decoder
    // ticks can arrive until the requested range has been read.
    seeking: Option<(f32, std::time::Instant)>,
    seek_mode: SeekMode,
    style: SeekStyle,
}

impl EventEmitter<WaveformEvent> for Waveform {}

impl Waveform {
    /// A seek bar without peaks: a row of dots until they arrive.
    pub fn new(cx: &mut Context<Self>) -> Self {
        cx.observe_global::<Theme>(|_, cx| cx.notify()).detach();
        Self::empty()
    }

    fn empty() -> Self {
        Self {
            peaks: Arc::from(Vec::new()),
            heights: Vec::new(),
            progress: 0.0,
            progress_tick: None,
            bars: Vec::new(),
            stale: false,
            hover: None,
            preview: Preview::off(),
            drag: None,
            seeking: None,
            seek_mode: SeekMode::Disabled,
            style: SeekStyle::Waveform,
        }
    }

    /// With no track or no duration the bar is just a placeholder.
    pub fn set_seek_mode(&mut self, mode: SeekMode, cx: &mut Context<Self>) {
        if self.seek_mode != mode {
            self.seek_mode = mode;
            self.cancel_pointer(cx);
            cx.notify();
        }
    }

    /// Sets the loudness of the track over its length: levels from 0 (its quiet end)
    /// to 1 (its loud end) on a perceptual scale fitted to the track (see the module's
    /// introduction). The bars grow to it, or shrink back to dots until the next track’s peaks arrive.
    pub fn set_peaks(&mut self, peaks: Arc<[f32]>, cx: &mut Context<Self>) {
        if !Arc::ptr_eq(&self.peaks, &peaks) && *self.peaks != *peaks {
            self.heights = peaks.iter().map(|level| bar_height(if level.is_finite() { *level } else { 0.0 })).collect();
            self.peaks = peaks;
            self.stale = true;
            cx.notify();
        }
    }

    /// Switch the seek bar without discarding the track's peaks.
    pub fn set_style(&mut self, style: SeekStyle, cx: &mut Context<Self>) {
        if self.style != style {
            self.style = style;
            self.stale = true;
            cx.notify();
        }
    }

    /// The height of each bar for the peaks and the shape, as shares of the height.
    fn targets(&self, count: usize) -> Vec<f32> {
        if self.style == SeekStyle::Waveform {
            resample(&self.heights, count).into_iter().map(|height| height.max(FLOOR)).collect()
        } else {
            vec![FLOOR; count]
        }
    }

    /// Sets the played share of the track, from 0 to 1. Repaints only when the lit
    /// edge moves by a visible step. Returns false for a stale tick so the
    /// elapsed time label can stay at the same position as the playhead.
    pub fn set_progress(&mut self, progress: f32, cx: &mut Context<Self>) -> bool {
        let progress = if progress.is_finite() { progress.clamp(0.0, 1.0) } else { 0.0 };
        if self.stale_tick(progress, std::time::Instant::now()) {
            return false;
        }
        let steps = self.bars.len() as f32 * STEPS_PER_BAR;
        let changed = (self.progress * steps).floor() != (progress * steps).floor();
        self.progress = progress;
        if changed && (self.drag.is_none() || self.seek_mode == SeekMode::Buffered) {
            let tick = self.progress_tick.as_ref().map_or_else(|| cx.entity_id(), Entity::entity_id);
            crate::power::notify_playback_view(tick, cx);
        }
        true
    }

    fn stale_tick(&mut self, progress: f32, now: std::time::Instant) -> bool {
        let Some((old, sent)) = self.seeking else { return false };
        if now.duration_since(sent).as_secs_f32() < 5.0 && (progress - old).abs() < (progress - self.progress).abs() {
            return true;
        }
        self.seeking = None;
        false
    }

    /// The position under the pointer, while it is over the bar or dragging.
    pub fn pointer_position(&self) -> Option<f32> {
        self.drag.map(|drag| drag.at).or(self.hover)
    }

    /// Escape cancels a held seek, but a simple hover must not eat the key.
    pub fn cancel_drag(&mut self, cx: &mut Context<Self>) -> bool {
        if self.drag.is_none() {
            return false;
        }
        self.cancel_pointer(cx);
        cx.emit(WaveformEvent::Hover(None));
        true
    }

    /// Drop any preview or drag so releasing the button cannot seek a new track.
    pub fn cancel_pointer(&mut self, cx: &mut Context<Self>) {
        if self.clear_pointer(Clock::global(cx).now()) {
            cx.notify();
        }
    }

    fn clear_pointer(&mut self, now: Time) -> bool {
        let changed = self.pointer_position().is_some() || self.preview.strength.value(now) > 0.0;
        self.hover = None;
        self.preview = Preview::off();
        self.drag = None;
        self.seeking = None;
        changed
    }

    fn pointer(&mut self, pointer: Pointer, bounds: Bounds<Pixels>, cx: &mut Context<Self>) {
        if let Some(event) = self.handle_pointer_at(pointer, bounds) {
            cx.emit(event);
            cx.notify();
        }
    }

    fn handle_pointer_at(&mut self, pointer: Pointer, bounds: Bounds<Pixels>) -> Option<WaveformEvent> {
        if self.seek_mode == SeekMode::Disabled {
            return None;
        }
        if !matches!(pointer, Pointer::Down(_)) && self.drag.is_some_and(|drag| drag.displaced(bounds)) {
            self.drag = None;
            self.preview = Preview::off();
            return Some(WaveformEvent::Hover(None));
        }
        match pointer {
            Pointer::Down(at) => {
                self.hover = None;
                if self.seek_mode == SeekMode::Immediate {
                    self.preview = Preview::off();
                }
                self.drag = Some(pointer::Drag::new(at, bounds));
                Some(WaveformEvent::Scrub(at))
            }
            Pointer::Move { at, .. } if self.drag.is_some() => {
                let previous = self.drag.replace(pointer::Drag::new(at, bounds))?;
                (previous.at != at).then_some(WaveformEvent::Scrub(at))
            }
            Pointer::Move { inside, at } => {
                let hover = inside.then_some(at);
                let changed = self.hover != hover;
                self.hover = hover;
                changed.then_some(WaveformEvent::Hover(hover))
            }
            Pointer::Up { inside, at } => {
                self.drag.take()?;
                self.hover = inside.then_some(at);
                if self.seek_mode == SeekMode::Immediate {
                    self.seeking =
                        Some((self.seeking.map_or(self.progress, |(old, _)| old), std::time::Instant::now()));
                    self.progress = at;
                }
                Some(WaveformEvent::Seek(at))
            }
        }
    }

    // A buffered track can reject the seek. While dragging, tint the preview
    // just as on hover and leave the bright bars at the last confirmed time.
    fn playhead_and_preview(&self) -> (f32, Option<f32>) {
        if self.seek_mode == SeekMode::Buffered {
            (self.progress, self.pointer_position())
        } else {
            (self.drag.map_or(self.progress, |drag| drag.at), self.hover)
        }
    }

    fn build(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let frame = Frame::begin(window, cx);
        let palette = frame.palette;
        let now = frame.now;
        let count = bar_count(f32::from(bounds.size.width));
        if self.bars.len() != count {
            // A new width: the bars are simply there at their heights.
            self.bars = self.targets(count).into_iter().map(BarMotion::rest).collect();
            self.stale = false;
        } else if std::mem::take(&mut self.stale) {
            let seconds = if Clock::global(cx).reduce_motion() { 0.0 } else { GROW.seconds };
            let targets = self.targets(count);
            retarget(&mut self.bars, &targets, now, seconds);
        }
        let (progress, preview) = self.playhead_and_preview();
        self.preview.follow(
            preview.filter(|_| self.drag.is_some() || window.is_window_hovered()),
            now,
            Clock::global(cx),
        );
        let animating =
            self.bars.iter().any(|bar| !bar.done(now)) || (count > 0 && self.preview.animating(now, progress));
        if animating {
            crate::debug::animate(window, cx, "waveform");
        }
        let plain = self.style == SeekStyle::External;
        let accent = if plain && Theme::global(cx).tint_enabled() {
            Theme::global(cx).tint().map_or(palette.accent, |colors| {
                if colors.primary.chroma() < 0.1 && colors.secondary.chroma() > colors.primary.chroma() {
                    crate::tint::Palette::tinted(crate::tint::CoverColors::single(colors.secondary)).accent
                } else {
                    palette.accent
                }
            })
        } else {
            palette.accent
        };
        let bars: Rc<[f32]> = if plain { Rc::from([]) } else { self.bars.iter().map(|bar| bar.value(now)).collect() };
        let strength = self.preview.strength.value(now);
        let destination = (strength > 0.0).then_some(self.preview.at);
        if window.animation_paint_enabled()
            && !animating
            && destination.is_none()
            && self.hover.is_none()
            && self.drag.is_none()
        {
            self.progress_tick.get_or_insert_with(|| cx.new(|_| ()));
        } else {
            self.progress_tick = None;
        }
        let signal = self.progress_tick.clone();
        let entity: Entity<Self> = cx.entity();
        let (lit_start, lit_end) = (palette.white(1.0), mix(palette.accent_soft, palette.accent, 0.15));
        let rest = palette.white(0.22);

        canvas(
            |bounds, window, _| pointer::hitbox(bounds, window),
            move |bounds: Bounds<Pixels>, hitbox, window: &mut Window, cx| {
                let draw = move |progress: f32, window: &mut Window| {
                    let height = f32::from(bounds.size.height);
                    let count = bars.len();
                    // The bars are centred in the width left over by the pitch.
                    let used = count as f32 * PITCH - (PITCH - BAR);
                    let left = bounds.origin.x + px(((f32::from(bounds.size.width) - used) / 2.0).max(0.0));
                    // One layer for all the bars: the scene orders them as one shape instead
                    // of placing each of hundreds of quads among the rest, every frame.
                    window.paint_layer(|window| {
                        if plain {
                            let width = f32::from(bounds.size.width);
                            let thickness = 40.0_f32.min(height);
                            let radius = 9.0_f32.min(thickness.min(width) / 2.);
                            let mut segment = |fraction: f32, color: gpui::Background| {
                                let w = width * fraction;
                                if w > 0.0 {
                                    let origin = bounds.origin + point(px(0.), px((height - thickness) / 2.));
                                    // Keep the left corners inside the track even in the first few pixels.
                                    let shape = Bounds::new(origin, size(px(w.max(2. * radius)), px(thickness)));
                                    let clip =
                                        gpui::ContentMask { bounds: Bounds::new(origin, size(px(w), px(thickness))) };
                                    window.with_content_mask(Some(clip), |window| {
                                        window.paint_quad(fill(shape, color).corner_radii(px(radius)));
                                    });
                                }
                            };
                            segment(1., mix(palette.white(0.10), accent, 0.06).into());
                            segment(
                                progress,
                                gpui::linear_gradient(
                                    95.,
                                    gpui::linear_color_stop(mix(accent, palette.glass_dense, 0.32), 0.),
                                    gpui::linear_color_stop(accent, 1.),
                                ),
                            );
                            if let Some(at) = destination {
                                segment(at, palette.white(0.16 * strength).into());
                            }
                            return;
                        }
                        for (index, share) in bars.iter().enumerate() {
                            let bar_height = (share * height).max(BAR);
                            let x = index as f32 / count.max(1) as f32;
                            let lit: Rgba = mix(lit_start, lit_end, x);
                            let played = played_share(index, count, progress);
                            let mut color = mix(rest, lit, played);
                            if let Some(at) = destination {
                                color.a += preview_alpha(played, played_share(index, count, at), strength);
                            }
                            let origin = point(
                                left + px(index as f32 * PITCH),
                                bounds.origin.y + px((height - bar_height) / 2.0),
                            );
                            window.paint_quad(
                                fill(Bounds::new(origin, size(px(BAR), px(bar_height))), color)
                                    .corner_radii(px(BAR / 2.0)),
                            );
                        }
                    });
                };
                if let Some(tick) = signal {
                    let view = entity.clone();
                    let first = draw.clone();
                    window.paint_animation_for(
                        Some(&tick),
                        cx,
                        |window, _| first(progress, window),
                        move |window, cx| draw(view.read(cx).progress, window),
                    );
                } else {
                    draw(progress, window);
                }
                // A window can lose the pointer without a final move. A drag
                // still tracks outside the bar until release or cancellation.
                let exited = entity.clone();
                window.on_mouse_event(move |_: &MouseExitEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble && exited.read(cx).hover.is_some() {
                        exited
                            .update(cx, |this, cx| this.pointer(Pointer::Move { inside: false, at: 0.0 }, bounds, cx));
                    }
                });
                pointer::track(&hitbox, window, move |pointer, _, cx| {
                    entity.update(cx, |this, cx| this.pointer(pointer, bounds, cx));
                });
            },
        )
        .size_full()
        .into_any_element()
    }
}

impl Render for Waveform {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let entity: Entity<Self> = cx.entity();
        div()
            .size_full()
            .when(self.seek_mode != SeekMode::Disabled, |bar| bar.cursor_pointer())
            .child(sized(move |bounds, window, cx| entity.update(cx, |this, cx| this.build(bounds, window, cx))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    impl Waveform {
        fn handle_pointer(&mut self, pointer: Pointer) -> Option<WaveformEvent> {
            self.handle_pointer_at(pointer, Bounds::default())
        }
    }

    #[test]
    fn moving_the_waveform_under_a_held_pointer_cancels_the_preview() {
        let bounds = Bounds::new(point(px(100.), px(15.)), size(px(120.), px(20.)));
        for mode in [SeekMode::Immediate, SeekMode::Buffered] {
            for event in [Pointer::Move { inside: false, at: 1. }, Pointer::Up { inside: true, at: 0.1 }] {
                let mut bar = Waveform::empty();
                bar.seek_mode = mode;
                bar.progress = 0.25;
                bar.handle_pointer_at(Pointer::Down(0.5), bounds);
                let mut resized = bounds;
                resized.size.width += px(100.);
                assert_eq!(bar.handle_pointer_at(event, resized), Some(WaveformEvent::Hover(None)));
                assert_eq!(bar.pointer_position(), None);
                assert_eq!(bar.handle_pointer_at(Pointer::Up { inside: true, at: 0.1 }, resized), None);
                assert_eq!(bar.progress, 0.25);
                bar.handle_pointer_at(Pointer::Down(0.6), resized);
                assert_eq!(
                    bar.handle_pointer_at(Pointer::Up { inside: true, at: 0.7 }, resized),
                    Some(WaveformEvent::Seek(0.7))
                );
            }
        }
    }

    #[test]
    fn only_the_span_between_playhead_and_pointer_changes_including_its_edges() {
        let changes = |from, to| {
            std::array::from_fn::<_, 5, _>(|i| preview_alpha(played_share(i, 5, from), played_share(i, 5, to), 1.0))
        };
        assert_eq!(changes(0.3, 0.7), [0.0, 0.10, 0.20, 0.10, 0.0]);
        assert_eq!(changes(0.7, 0.3), [0.0, -0.14, -0.28, -0.14, 0.0]);
        assert_eq!(changes(0.3, 0.3), [0.0; 5]);
    }

    #[test]
    fn moving_the_preview_is_immediate_and_reversing_its_fade_is_continuous() {
        let clock = Clock::new();
        let mut preview = Preview::off();
        let start = Time(0.0);
        preview.follow(Some(0.8), start, &clock);
        let middle = start.after(0.04);
        let strength = preview.strength.value(middle);
        assert!(strength > 0.0 && strength < 1.0);
        let end = preview.strength.end();
        preview.follow(Some(0.2), middle, &clock);
        assert_eq!(preview.at, 0.2);
        assert_eq!(preview.strength.end(), end);
        preview.follow(None, middle, &clock);
        assert_eq!(preview.at, 0.2);
        assert_eq!(preview.strength.value(middle), strength);
        let back = middle.after(0.04);
        let faded = preview.strength.value(back);
        assert!(faded < strength);
        preview.follow(Some(0.9), back, &clock);
        assert_eq!(preview.strength.value(back), faded);
        assert!(!preview.animating(back, 0.9));
        assert!(preview.animating(back, 0.4));
        assert!(!preview.animating(back.after(0.2), 0.4));
    }

    #[test]
    fn a_drag_or_track_change_discards_even_a_fading_preview() {
        let clock = Clock::new();
        let mut waveform = Waveform::empty();
        waveform.seek_mode = SeekMode::Immediate;
        let now = Time(1.0);
        waveform.preview.follow(Some(0.8), Time(0.0), &clock);
        waveform.preview.follow(None, now, &clock);
        assert!(waveform.clear_pointer(now));
        assert!(!waveform.preview.animating(now, 0.4));
        assert!(!waveform.clear_pointer(now));
        waveform.preview.follow(Some(0.8), now, &clock);
        waveform.handle_pointer(Pointer::Down(0.1));
        assert_eq!(waveform.pointer_position(), Some(0.1));
        assert_eq!(waveform.preview.strength.value(now.after(0.2)), 0.0);
        assert!(waveform.clear_pointer(now));
        assert_eq!(waveform.handle_pointer(Pointer::Up { inside: true, at: 0.9 }), None);
        assert_eq!(waveform.pointer_position(), None);
    }

    #[test]
    fn reduced_motion_and_idle_previews_need_no_frames() {
        let mut clock = Clock::new();
        let mut preview = Preview::off();
        let now = Time(1.0);
        preview.follow(None, now, &clock);
        assert!(!preview.animating(now, 0.4));
        clock.set_reduce_motion(true);
        for at in [Some(0.7), None] {
            preview.follow(at, now, &clock);
            assert_eq!(preview.strength.value(now), f32::from(at.is_some()));
            assert!(!preview.animating(now, 0.4));
        }
    }

    #[test]
    fn buffered_seek_previews_the_drag_without_moving_playback_before_confirmation() {
        let mut bar = Waveform::empty();
        bar.seek_mode = SeekMode::Buffered;
        bar.progress = 0.01;
        bar.handle_pointer(Pointer::Down(0.6));
        assert_eq!(bar.playhead_and_preview(), (0.01, Some(0.6)));
        bar.handle_pointer(Pointer::Move { inside: true, at: 0.65 });
        assert_eq!(bar.playhead_and_preview(), (0.01, Some(0.65)));
        assert_eq!(bar.handle_pointer(Pointer::Up { inside: true, at: 0.6 }), Some(WaveformEvent::Seek(0.6)));
        bar.handle_pointer(Pointer::Move { inside: false, at: 0.6 });
        assert_eq!(bar.playhead_and_preview(), (0.01, None));
        assert!(!bar.stale_tick(0.01, std::time::Instant::now()));
        assert!(!bar.stale_tick(0.6, std::time::Instant::now()));
        assert_eq!(SeekMode::Buffered.with_duration(0.0), SeekMode::Disabled);
    }

    #[test]
    fn backwards_seek_holds_the_release_position_through_old_ticks() {
        let mut bar = Waveform::empty();
        bar.seek_mode = SeekMode::Immediate;
        bar.progress = 0.8;
        bar.handle_pointer(Pointer::Down(0.25));
        bar.handle_pointer(Pointer::Up { inside: true, at: 0.25 });
        let now = std::time::Instant::now();
        for tick in [0.8, 0.801, 0.802] {
            assert!(bar.stale_tick(tick, now));
            assert_eq!(bar.progress, 0.25);
        }
        assert!(!bar.stale_tick(0.251, now));
        assert!(!bar.stale_tick(0.8, now));
        bar.seeking = Some((0.8, now));
        assert!(!bar.stale_tick(0.8, now + std::time::Duration::from_secs(5)));
    }

    #[test]
    fn a_released_seek_never_reveals_the_hover_from_before_the_drag() {
        for inside in [true, false] {
            let mut waveform = Waveform::empty();
            waveform.seek_mode = SeekMode::Immediate;
            waveform.handle_pointer(Pointer::Move { inside: true, at: 0.1 });
            waveform.handle_pointer(Pointer::Down(0.1));
            waveform.handle_pointer(Pointer::Move { inside: true, at: 0.5 });
            let release = Pointer::Up { inside, at: 0.75 };
            assert_eq!(waveform.handle_pointer(release), Some(WaveformEvent::Seek(0.75)));
            assert_eq!(waveform.pointer_position(), inside.then_some(0.75));
            assert_eq!(waveform.handle_pointer(release), None);
        }
    }

    #[test]
    fn only_external_devices_use_a_solid_seek_bar() {
        let mut bar = Waveform::empty();
        assert!(bar.style == SeekStyle::Waveform);
        assert_eq!(bar.targets(3), vec![FLOOR; 3]);
        bar.heights = vec![0.4, 0.6, 0.8];
        assert_eq!(bar.targets(3), bar.heights);
        bar.style = SeekStyle::for_playback(false, false);
        assert_eq!(bar.targets(3), vec![FLOOR; 3]);
        for enabled in [true, false] {
            assert!(SeekStyle::for_playback(true, enabled) == SeekStyle::External);
        }
    }

    #[test]
    fn placeholder_does_not_preview_or_commit_a_seek() {
        let mut waveform = Waveform::empty();
        assert_eq!(waveform.handle_pointer(Pointer::Move { inside: true, at: 0.1 }), None);
        assert_eq!(waveform.handle_pointer(Pointer::Down(0.7)), None);
        assert_eq!(waveform.handle_pointer(Pointer::Up { inside: true, at: 0.7 }), None);
        assert_eq!(waveform.pointer_position(), None);
        assert_eq!(waveform.progress, 0.0);
    }

    #[test]
    fn bars_fill_the_width() {
        assert_eq!(bar_count(0.0), 0);
        assert_eq!(bar_count(3.0), 0);
        assert_eq!(bar_count(4.0), 1);
        assert_eq!(bar_count(9.9), 1);
        assert_eq!(bar_count(10.0), 2);
        assert_eq!(bar_count(598.0), 100);
        assert_eq!(bar_count(f32::NAN), 0);
        assert_eq!(bar_count(-10.0), 0);
    }

    #[test]
    fn many_peaks_keep_their_loudest_moment() {
        let peaks: Vec<f32> = (0..1000).map(|index| if index == 505 { 1.0 } else { 0.2 }).collect();
        let bars = resample(&peaks, 100);
        assert_eq!(bars.len(), 100);
        assert_eq!(bars[50], 1.0, "peak 505 falls into bar 50");
        assert!(bars.iter().enumerate().all(|(index, bar)| index == 50 || *bar == 0.2));
    }

    #[test]
    fn few_peaks_are_stretched() {
        let bars = resample(&[0.1, 0.9], 6);
        assert_eq!(bars, vec![0.1, 0.1, 0.1, 0.9, 0.9, 0.9]);
        assert_eq!(resample(&[0.5], 3), vec![0.5; 3]);
    }

    #[test]
    fn odd_inputs_do_not_break_the_mapping() {
        assert_eq!(resample(&[], 4), vec![0.0; 4]);
        assert!(resample(&[0.3, 0.4], 0).is_empty());
        assert_eq!(resample(&[2.0, -1.0, f32::NAN], 3), vec![1.0, 0.0, 0.0]);
        // Every peak lands in exactly one bar, whatever the two lengths are.
        for (peaks, count) in [(7, 3), (3, 7), (480, 137), (1, 1)] {
            let mut covered = 0;
            for bar in 0..count {
                let start = bar * peaks / count;
                let end = ((bar + 1) * peaks / count).clamp(start + 1, peaks);
                assert!(start < peaks && end <= peaks);
                covered = covered.max(end);
            }
            assert_eq!(covered, peaks);
        }
    }

    #[test]
    fn levels_map_to_heights_above_the_dots() {
        assert_eq!(bar_height(0.0), LOW);
        assert_eq!(bar_height(1.0), 1.0);
        assert!((bar_height(0.5) - (LOW + 1.0) / 2.0).abs() < 1e-6, "linear in level");
        assert_eq!(bar_height(7.0), 1.0);
        assert!(bar_height(-1.0) > FLOOR, "the quietest sound stands above the dots of no data");
    }

    fn amplitude(db: f32) -> f32 {
        10f32.powf(db / 20.0)
    }

    #[test]
    fn a_track_mastered_loud_still_shows_its_quiet_parts() {
        // Verses at -14 dB, choruses at -6 dB, a quiet bridge at -24 dB.
        let mut peaks = vec![amplitude(-14.0); 40];
        peaks.extend(vec![amplitude(-6.0); 40]);
        peaks.extend(vec![amplitude(-24.0); 20]);
        let bars: Vec<f32> = levels_from_peaks(&peaks).into_iter().map(bar_height).collect();
        let (verse, chorus, bridge) = (bars[0], bars[50], bars[90]);
        assert!(chorus > 0.99, "the loudest part fills the height: {chorus}");
        assert!(bridge < 0.2, "the quietest part sits at the bottom: {bridge}");
        assert!(verse > bridge + 0.3 && verse < chorus - 0.2, "{bridge} < {verse} < {chorus}");
    }

    #[test]
    fn levels_are_fitted_to_the_track_not_to_full_scale() {
        // The same shape 20 dB quieter gives the same levels.
        let shape = [-20.0, -12.0, -8.0, -3.0, -15.0];
        let loud = levels_from_peaks(&shape.map(amplitude));
        let quiet = levels_from_peaks(&shape.map(|db| amplitude(db - 20.0)));
        for (a, b) in loud.iter().zip(&quiet) {
            assert!((a - b).abs() < 1e-3, "{loud:?} vs {quiet:?}");
        }
    }

    #[test]
    fn a_flat_track_is_not_blown_up() {
        // Peaks that hardly change (0.5 dB) stay close together near the top.
        let peaks: Vec<f32> = (0..50).map(|i| amplitude(-1.0 + 0.5 * (i % 2) as f32)).collect();
        let levels = levels_from_peaks(&peaks);
        let (low, high) = levels.iter().fold((1.0_f32, 0.0_f32), |(lo, hi), level| (lo.min(*level), hi.max(*level)));
        assert!(high - low < 0.1 && low > 0.85, "{low} .. {high}");
    }

    #[test]
    fn silence_and_odd_peaks_are_level_zero() {
        assert_eq!(levels_from_peaks(&[0.0, 0.0]), vec![0.0, 0.0]);
        assert_eq!(levels_from_peaks(&[]), Vec::<f32>::new());
        let levels = levels_from_peaks(&[f32::NAN, 0.5, -0.5, 4.0]);
        assert_eq!(levels[0], 0.0);
        assert_eq!(levels[1], levels[2], "the sign does not matter");
        assert_eq!(levels[3], 1.0);
    }

    #[test]
    fn bars_grow_from_left_to_right_and_land_on_their_heights() {
        let mut bars = vec![BarMotion::rest(FLOOR); 10];
        let start = Time(1.0);
        retarget(&mut bars, &[0.8; 10], start, GROW.seconds);
        assert_eq!(bars[0].value(start), FLOOR, "they start from the dots");
        let early = start.after(0.1);
        assert!(bars[0].value(early) > bars[9].value(early), "the left bar is ahead");
        let late = start.after(GROW.seconds + SWEEP);
        assert!(bars.iter().all(|bar| bar.done(late) && bar.value(late) == 0.8));
        // A change midway starts from where each bar is, without a jump.
        let midway = start.after(0.15);
        let before: Vec<f32> = bars.iter().map(|bar| bar.value(midway)).collect();
        retarget(&mut bars, &[FLOOR; 10], midway, GROW.seconds);
        let after: Vec<f32> = bars.iter().map(|bar| bar.value(midway)).collect();
        assert_eq!(before, after);
        // Jumping is instant.
        retarget(&mut bars, &[0.5; 10], midway, 0.0);
        assert!(bars.iter().all(|bar| bar.done(midway) && bar.value(midway) == 0.5));
    }

    #[test]
    fn played_part_ends_inside_a_bar() {
        assert_eq!(played_share(0, 10, 0.0), 0.0);
        assert_eq!(played_share(0, 10, 0.05), 0.5);
        assert_eq!(played_share(0, 10, 0.5), 1.0);
        assert_eq!(played_share(5, 10, 0.5), 0.0);
        assert_eq!(played_share(9, 10, 1.0), 1.0);
        assert_eq!(played_share(9, 10, 5.0), 1.0);
        assert_eq!(played_share(3, 0, 0.5), 0.0);
    }
}
