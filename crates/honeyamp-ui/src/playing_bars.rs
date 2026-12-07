//! The marker of the playing track: three bars that dance to the music.
//!
//! At rest the bars stand as the bars icon does. While music plays they follow the
//! loudness of the bass, the middle and the treble, rising quickly and settling slowly
//! as meters do (the same steps as the equalizer of the search popup, see
//! [`step_bars`]); when it pauses they ease back to the icon's shape. With reduced
//! motion they stay still.
//!
//! A view that shows the marker keeps a [`PlayingBars`], feeds it the levels with
//! [`PlayingBars::follow`] at the pace it gets them, and draws [`marker`] with the
//! heights of [`PlayingBars::frame`].
//! Each step that moves the bars costs a frame of that view, so it should feed the
//! levels only while the marker is on screen.

use gpui::{App, Div, Rgba, Window, div, prelude::*, px};

use crate::motion::{Clock, Motion, Time, Tween, lerp};

/// Bars of the marker.
pub const BARS: usize = 3;

/// The heights of the bars at rest, as shares of the tallest: those of the bars icon.
pub const REST: [f32; BARS] = [6.5 / 11.0, 1.0, 8.3 / 11.0];

/// The smallest change of a bar, as a share of its height, worth a frame.
const VISIBLE_STEP: f32 = 0.01;

/// Moves meter bars one step towards `targets`: up quickly, down slowly. Returns
/// whether a bar moved by more than `visible` (a share of its height) and whether
/// every bar has arrived.
pub fn step_bars(bars: &mut [f32], targets: &[f32], visible: f32) -> (bool, bool) {
    let mut moved = false;
    let mut resting = true;
    for (bar, &target) in bars.iter_mut().zip(targets) {
        let rate = if target > *bar { 0.55 } else { 0.2 };
        let next = if (target - *bar).abs() < 0.01 { target } else { *bar + (target - *bar) * rate };
        moved |= (next - *bar).abs() > visible;
        resting &= next == target;
        *bar = next;
    }
    (moved, resting)
}

/// The height a meter bar aims for at a loudness from 0 to 1, as a share of its full
/// height: lifted a little, since a band is rarely near full, and never below `floor`.
pub fn meter_target(level: f32, floor: f32) -> f32 {
    let level = if level.is_finite() { level.clamp(0.0, 1.0) } else { 0.0 };
    floor + (1.0 - floor) * level.powf(0.6)
}

/// The lowest a bar of the marker goes while music plays: still a short bar, so that a
/// quiet passage never turns the marker into three dots (an ellipsis).
const FLOOR: f32 = 0.3;

/// The state of the marker: where its bars are, and their way back to rest.
#[derive(Clone, Debug)]
pub struct PlayingBars {
    heights: [f32; BARS],
    /// Easing back to [`REST`] from `heights`, after the music stopped.
    settling: Option<Tween>,
}

impl Default for PlayingBars {
    fn default() -> Self {
        Self { heights: REST, settling: None }
    }
}

impl PlayingBars {
    /// Moves the bars one step towards the loudness of three bands, bass first, each
    /// from 0 to 1. Returns whether they moved visibly, so that the view draws a frame
    /// only then. Does nothing with reduced motion.
    pub fn follow(&mut self, levels: [f32; BARS], clock: &Clock) -> bool {
        if clock.reduce_motion() {
            return false;
        }
        let now = clock.now();
        if self.settling.is_some() {
            // Music again while settling: on from where the bars are.
            self.heights = self.heights(now);
            self.settling = None;
        }
        let targets = levels.map(|level| meter_target(level, FLOOR));
        step_bars(&mut self.heights, &targets, VISIBLE_STEP).0
    }

    /// The music stopped: the bars ease back to the icon's shape. Returns whether they
    /// have a way to go, so that the view draws frames for it.
    pub fn settle(&mut self, clock: &Clock) -> bool {
        let now = clock.now();
        if self.settling.is_some() || self.heights == REST {
            return false;
        }
        self.settling = Some(clock.tween_at(now, 0.0, 1.0, Motion::NOTE));
        true
    }

    /// The heights of the bars at `now`, as shares of the tallest.
    pub fn heights(&self, now: Time) -> [f32; BARS] {
        match &self.settling {
            Some(tween) => {
                let t = tween.value(now);
                std::array::from_fn(|bar| lerp(self.heights[bar], REST[bar], t))
            }
            None => self.heights,
        }
    }

    /// The heights to draw in the frame at `now`, for [`marker`]. While the bars
    /// settle it asks `window` for the next frame.
    pub fn frame(&mut self, now: Time, window: &mut Window, cx: &App) -> [f32; BARS] {
        if let Some(tween) = &self.settling {
            if tween.done(now) {
                self.heights = REST;
                self.settling = None;
            } else {
                crate::debug::animate(window, cx, "playing bars settle");
            }
        }
        self.heights(now)
    }
}

/// The marker `size` wide and tall in `color`, its bars at `heights` (shares of the
/// tallest): at [`REST`], the bars icon at that size.
pub fn marker(heights: [f32; BARS], size: f32, color: Rgba) -> Div {
    // The icon's geometry on its 16-unit grid: bars 2.6 wide, 1.6 apart, standing on a
    // line 2.5 above the bottom and at most 11 tall, with round corners.
    let unit = size / 16.0;
    let width = 2.6 * unit;
    let tallest = 11.0 * unit;
    let bars = heights.map(|share| {
        div()
            .w(px(width))
            // A quiet bar is a short bar, never shorter than it is wide.
            .h(px((share * tallest).max(width)))
            .flex_none()
            .rounded(px(0.7 * unit))
            .bg(color)
    });
    div()
        .size(px(size))
        .flex_none()
        .flex()
        .items_end()
        .justify_center()
        .gap(px(1.6 * unit))
        .pb(px(2.5 * unit))
        .children(bars)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn meters_rise_quickly_and_settle_slowly() {
        let mut bars = [0.2_f32; 2];
        let (moved, resting) = step_bars(&mut bars, &[1.0, 0.2], 0.004);
        assert!(moved && !resting);
        assert!((bars[0] - 0.64).abs() < 1e-6, "{bars:?}");
        let mut falling = [1.0_f32];
        step_bars(&mut falling, &[0.2], 0.004);
        assert!((falling[0] - 0.84).abs() < 1e-6, "slower down than up: {falling:?}");
        // Close enough, a bar lands exactly.
        let mut near = [0.505_f32];
        assert_eq!(step_bars(&mut near, &[0.5], 0.004), (true, true));
        assert_eq!(near, [0.5]);
    }

    #[test]
    fn quiet_bands_stay_bars() {
        assert_eq!(meter_target(0.0, 0.2), 0.2);
        assert_eq!(meter_target(1.0, 0.2), 1.0);
        assert_eq!(meter_target(f32::NAN, 0.2), 0.2);
        assert!(meter_target(0.5, 0.2) > 0.5);
        // The marker's quietest bar is taller than it is wide: a bar, not a dot.
        let size = 12.0 / 16.0;
        assert!(meter_target(0.0, FLOOR) * 11.0 * size > 2.6 * size);
    }

    #[test]
    fn the_bars_follow_the_music_and_ease_back_to_the_icon() {
        let clock = Clock::new();
        let mut bars = PlayingBars::default();
        assert_eq!(bars.heights(clock.now()), REST, "at rest, the icon");
        assert!(bars.follow([1.0, 0.0, 0.0], &clock));
        let now = clock.now();
        let moving = bars.heights(now);
        assert!(moving[0] > REST[0] && moving[1] < REST[1], "{moving:?}");
        assert!(bars.settle(&clock));
        assert!(!bars.settle(&clock), "settling already");
        let later = now.after(Motion::NOTE.seconds + 0.1);
        assert_eq!(bars.heights(later), REST);
        // Music again: the bars go on from where they are, not from the icon.
        assert!(bars.follow([0.0; BARS], &clock));
        assert!(bars.settling.is_none());
    }

    #[test]
    fn reduced_motion_keeps_the_icon() {
        let mut clock = Clock::new();
        clock.set_reduce_motion(true);
        let mut bars = PlayingBars::default();
        assert!(!bars.follow([1.0; BARS], &clock));
        assert_eq!(bars.heights(clock.now()), REST);
        assert!(!bars.settle(&clock), "nothing to settle");
    }
}
