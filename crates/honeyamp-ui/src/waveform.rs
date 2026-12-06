//! The waveform seek bar: the track's loudness as a row of rounded bars, the played
//! part lit.
//!
//! Peaks are supplied as data, any number of them; the view maps them to as many
//! bars as fit its width ([`resample`]). It repaints only when the picture changes:
//! a steady playback position moves the lit edge a quarter of a bar at a time.

use std::{rc::Rc, sync::Arc};

use gpui::{
    AnyElement, Bounds, Context, Entity, EventEmitter, Pixels, Rgba, Window, canvas, div, fill, point, prelude::*, px,
    size,
};

use crate::{
    motion::{Clock, Easing, Motion, Time},
    pointer::{self, Pointer},
    sized::sized,
    theme::{Frame, Theme},
    tint::mix,
};

/// Distance from one bar to the next, and the width of a bar.
const PITCH: f32 = 6.0;
const BAR: f32 = 4.0;
/// The shortest bar, as a share of the height: silence still shows as a dot.
const FLOOR: f32 = 0.1;
/// Quiet passages are pushed down so that loud ones stand out.
const GAMMA: f32 = 2.2;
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

/// The height of a bar for a peak, as a share of the full height.
pub fn bar_height(peak: f32) -> f32 {
    peak.clamp(0.0, 1.0).powf(GAMMA).max(FLOOR)
}

/// How much of bar `index` of `count` lies in the played part, from 0 to 1.
pub fn played_share(index: usize, count: usize, progress: f32) -> f32 {
    (progress.clamp(0.0, 1.0) * count as f32 - index as f32).clamp(0.0, 1.0)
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

/// The waveform seek bar view.
pub struct Waveform {
    peaks: Arc<[f32]>,
    progress: f32,
    /// Each bar's height for the width of the last frame, on its way to the height
    /// of its peak: bars grow out of the row of dots as peaks arrive, and shrink back
    /// when the track changes.
    bars: Vec<BarMotion>,
    /// Whether the peaks or the shape changed since the heights were last set.
    stale: bool,
    hover: Option<f32>,
    drag: Option<f32>,
    /// Whether the bars follow the peaks; off, the seek bar is a row of dots.
    shape: bool,
}

impl EventEmitter<WaveformEvent> for Waveform {}

impl Waveform {
    /// A seek bar without peaks: a row of dots until they arrive.
    pub fn new(cx: &mut Context<Self>) -> Self {
        cx.observe_global::<Theme>(|_, cx| cx.notify()).detach();
        Self {
            peaks: Arc::from(Vec::new()),
            progress: 0.0,
            bars: Vec::new(),
            stale: false,
            hover: None,
            drag: None,
            shape: true,
        }
    }

    /// Sets the peaks of the track, each from 0 to 1. The bars grow to them, or shrink
    /// back to dots when there are none (a new track until its peaks are known).
    pub fn set_peaks(&mut self, peaks: Arc<[f32]>, cx: &mut Context<Self>) {
        if !Arc::ptr_eq(&self.peaks, &peaks) && *self.peaks != *peaks {
            self.peaks = peaks;
            self.stale = true;
            cx.notify();
        }
    }

    /// Shows the loudness of the track (`true`, the default), or a plain row of dots
    /// that seeks all the same. The peaks are kept either way.
    pub fn set_shape_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        if self.shape != enabled {
            self.shape = enabled;
            self.stale = true;
            cx.notify();
        }
    }

    /// The height of each bar for the peaks and the shape, as shares of the height.
    fn targets(&self, count: usize) -> Vec<f32> {
        if self.shape { resample(&self.peaks, count).into_iter().map(bar_height).collect() } else { vec![FLOOR; count] }
    }

    /// Sets the played share of the track, from 0 to 1. Repaints only when the lit
    /// edge moves by a visible step.
    pub fn set_progress(&mut self, progress: f32, cx: &mut Context<Self>) {
        let progress = if progress.is_finite() { progress.clamp(0.0, 1.0) } else { 0.0 };
        let steps = self.bars.len() as f32 * STEPS_PER_BAR;
        let changed = (self.progress * steps).floor() != (progress * steps).floor();
        self.progress = progress;
        if changed && self.drag.is_none() {
            cx.notify();
        }
    }

    /// The position under the pointer, while it is over the bar or dragging.
    pub fn pointer_position(&self) -> Option<f32> {
        self.drag.or(self.hover)
    }

    fn pointer(&mut self, pointer: Pointer, cx: &mut Context<Self>) {
        match pointer {
            Pointer::Down(at) => {
                self.drag = Some(at);
                cx.emit(WaveformEvent::Scrub(at));
                cx.notify();
            }
            Pointer::Move { inside, at } => {
                if self.drag.is_some() {
                    if self.drag != Some(at) {
                        self.drag = Some(at);
                        cx.emit(WaveformEvent::Scrub(at));
                        cx.notify();
                    }
                    return;
                }
                let hover = inside.then_some(at);
                if hover != self.hover {
                    self.hover = hover;
                    cx.emit(WaveformEvent::Hover(hover));
                    cx.notify();
                }
            }
            Pointer::Up(at) => {
                if self.drag.take().is_some() {
                    self.progress = at;
                    cx.emit(WaveformEvent::Seek(at));
                    cx.notify();
                }
            }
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
        if self.bars.iter().any(|bar| !bar.done(now)) {
            window.request_animation_frame();
        }
        let bars: Rc<[f32]> = self.bars.iter().map(|bar| bar.value(now)).collect();
        let progress = self.drag.unwrap_or(self.progress);
        let hover = if self.drag.is_some() { None } else { self.hover };
        let entity: Entity<Self> = cx.entity();
        let (lit_start, lit_end) = (palette.white(1.0), mix(palette.accent_soft, palette.accent, 0.15));
        let (rest, reach) = (palette.white(0.22), palette.white(0.42));

        canvas(
            |bounds, window, _| pointer::hitbox(bounds, window),
            move |bounds: Bounds<Pixels>, hitbox, window: &mut Window, _| {
                let height = f32::from(bounds.size.height);
                let count = bars.len();
                // The bars are centred in the width left over by the pitch.
                let used = count as f32 * PITCH - (PITCH - BAR);
                let left = bounds.origin.x + px(((f32::from(bounds.size.width) - used) / 2.0).max(0.0));
                for (index, share) in bars.iter().enumerate() {
                    let bar_height = (share * height).max(BAR);
                    let x = index as f32 / count.max(1) as f32;
                    let lit: Rgba = mix(lit_start, lit_end, x);
                    let unlit = match hover {
                        Some(hover) if played_share(index, count, hover) >= 0.5 => reach,
                        _ => rest,
                    };
                    let color = mix(unlit, lit, played_share(index, count, progress));
                    let origin =
                        point(left + px(index as f32 * PITCH), bounds.origin.y + px((height - bar_height) / 2.0));
                    window.paint_quad(
                        fill(Bounds::new(origin, size(px(BAR), px(bar_height))), color).corner_radii(px(BAR / 2.0)),
                    );
                }
                pointer::track(&hitbox, window, move |pointer, _, cx| {
                    entity.update(cx, |this, cx| this.pointer(pointer, cx));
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
            .cursor_pointer()
            .child(sized(move |bounds, window, cx| entity.update(cx, |this, cx| this.build(bounds, window, cx))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn quiet_bars_stay_visible() {
        assert_eq!(bar_height(0.0), FLOOR);
        assert_eq!(bar_height(1.0), 1.0);
        assert!(bar_height(0.5) < 0.5, "quiet passages are pushed down");
        assert_eq!(bar_height(7.0), 1.0);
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
