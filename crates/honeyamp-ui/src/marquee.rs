//! A line of text that scrolls by itself when it does not fit.
//!
//! The text rests at its start for a moment, glides until its end is in view, rests
//! there as long, and glides back, over and over. Every marquee travels at the same
//! speed whatever the length of its text or the width of its place: a longer text
//! takes longer, never moves faster. A text that fits stays put and costs nothing:
//! frames are asked for only while the text moves, and the pauses are timers. With
//! reduced motion the text is cut off with an ellipsis instead.

use gpui::{AnyElement, Canvas, Context, ElementId, SharedString, Task, div, prelude::*, px};

use crate::{motion::Clock, motion::Time, sized::sized};

/// Seconds the text rests at its start and at its end.
const REST: f32 = 2.2;
/// How fast the text travels, both ways, in logical pixels per second.
const SPEED: f32 = 30.0;
/// Seconds it takes to get up to speed, and to stop: the speed rises and falls
/// softly, without changing the speed in between.
const RAMP: f32 = 0.35;
/// Room left after the end of the text when it has scrolled in.
const END_GAP: f32 = 6.0;

/// How long a glide over `distance` takes, and its ramps: at full speed between two
/// ramps of [`RAMP`], or, for a distance too short to reach full speed, two shorter
/// ramps that peak at it.
fn glide_times(distance: f32) -> (f32, f32) {
    let ramp = RAMP.min(distance / SPEED);
    (distance / SPEED + ramp, ramp)
}

/// How far a glide over `distance` has come after `t` seconds. The speed rises along
/// half a cosine over the first ramp, stays at [`SPEED`], and falls the same way.
fn glide(distance: f32, t: f32) -> f32 {
    let (total, ramp) = glide_times(distance);
    if ramp <= 0.0 {
        return distance;
    }
    let t = t.clamp(0.0, total);
    // Distance covered `t` seconds into a ramp up.
    let ramp_up = |t: f32| SPEED / 2.0 * (t - ramp / std::f32::consts::PI * (std::f32::consts::PI * t / ramp).sin());
    if t < ramp {
        ramp_up(t)
    } else if t > total - ramp {
        distance - ramp_up(total - t)
    } else {
        SPEED * ramp / 2.0 + SPEED * (t - ramp)
    }
}

/// What a marquee remembers between frames: the text it shows and since when, and
/// the timer that ends a pause.
struct MarqueeState {
    text: SharedString,
    since: Time,
    /// When the pending timer fires, and the timer.
    wake: Option<(Time, Task<()>)>,
}

/// Where the text is in its cycle at `elapsed` seconds: its offset from the start,
/// whether it is moving, and when it starts to move again if it rests.
fn cycle(elapsed: f32, overflow: f32) -> (f32, Option<f32>) {
    let distance = overflow + END_GAP;
    let (travel, _) = glide_times(distance);
    let period = 2.0 * (REST + travel);
    let phase = elapsed.rem_euclid(period);
    if phase < REST {
        (0.0, Some(REST - phase))
    } else if phase < REST + travel {
        (glide(distance, phase - REST), None)
    } else if phase < 2.0 * REST + travel {
        (distance, Some(2.0 * REST + travel - phase))
    } else {
        (distance - glide(distance, phase - 2.0 * REST - travel), None)
    }
}

/// A line of text that fills its parent and scrolls when it is wider. The parent
/// gives it a width and a height (a line's) and the text style; `id` tells it apart
/// from other marquees of the same view.
pub fn marquee(id: impl Into<ElementId>, text: impl Into<SharedString>) -> Canvas<AnyElement> {
    let id = id.into();
    let text = text.into();
    sized(move |bounds, window, cx| {
        let (width, height) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
        let still = |text: SharedString| div().w(px(width)).h(px(height)).truncate().child(text).into_any_element();
        let clock = Clock::global(cx);
        let (now, reduce, scale) = (clock.now(), clock.reduce_motion(), clock.time_scale());
        let style = window.text_style();
        let size = style.font_size.to_pixels(window.rem_size());
        let shaped = window.text_system().shape_line(text.clone(), size, &[style.to_run(text.len())], None);
        let overflow = f32::from(shaped.width) - width;
        if overflow <= 0.5 || reduce {
            return still(text);
        }

        let state = window.use_keyed_state(id, cx, |_, _| MarqueeState { text: text.clone(), since: now, wake: None });
        let since = state.update(cx, |state, _| {
            if state.text != text {
                // A new text starts its cycle from the beginning.
                state.text = text.clone();
                state.since = now;
                state.wake = None;
            }
            state.since
        });
        let (offset, rest) = cycle(now.since(since), overflow);
        match rest {
            None => window.request_animation_frame(),
            Some(seconds) => {
                // A timer ends the pause; no frames are drawn meanwhile.
                let at = now.after(seconds);
                state.update(cx, |state, cx: &mut Context<MarqueeState>| {
                    if state.wake.as_ref().is_none_or(|(when, _)| (when.0 - at.0).abs() > 0.01) {
                        let wait = std::time::Duration::from_secs_f32(seconds * scale + 0.005);
                        let task = cx.spawn(async move |this, cx| {
                            cx.background_executor().timer(wait).await;
                            this.update(cx, |state, cx| {
                                state.wake = None;
                                cx.notify();
                            })
                            .ok();
                        });
                        state.wake = Some((at, task));
                    }
                });
            }
        }
        div()
            .w(px(width))
            .h(px(height))
            .relative()
            .overflow_hidden()
            .child(div().absolute().top_0().left(px(-offset)).h(px(height)).whitespace_nowrap().child(text))
            .into_any_element()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_text_rests_glides_rests_and_returns() {
        let overflow = 100.0;
        let distance = overflow + END_GAP;
        let (travel, _) = glide_times(distance);
        assert_eq!(cycle(0.0, overflow), (0.0, Some(REST)));
        let (offset, rest) = cycle(REST + travel / 2.0, overflow);
        assert!(rest.is_none() && (offset - distance / 2.0).abs() < 0.01, "{offset}");
        let (offset, rest) = cycle(REST + travel + 0.1, overflow);
        assert_eq!(offset, distance);
        assert!(rest.is_some_and(|rest| (rest - (REST - 0.1)).abs() < 1e-3), "the same rest at both ends");
        let (offset, rest) = cycle(2.0 * REST + travel + travel / 2.0, overflow);
        assert!(rest.is_none() && (offset - distance / 2.0).abs() < 0.01, "back at the same speed: {offset}");
        // And again from the start.
        assert_eq!(cycle(2.0 * (REST + travel) + 0.5, overflow).0, 0.0);
    }

    /// The fastest the text moves over a glide, sampled finely.
    fn top_speed(distance: f32) -> f32 {
        let (total, _) = glide_times(distance);
        let step = 1.0 / 240.0;
        let mut fastest = 0.0_f32;
        let mut t = 0.0;
        while t < total {
            fastest = fastest.max((glide(distance, t + step) - glide(distance, t)) / step);
            t += step;
        }
        fastest
    }

    #[test]
    fn every_text_travels_at_the_same_speed() {
        for overflow in [20.0, 80.0, 300.0, 1200.0] {
            let speed = top_speed(overflow + END_GAP);
            assert!((speed - SPEED).abs() < 0.5, "{overflow}: {speed}");
            let (total, ramp) = glide_times(overflow + END_GAP);
            assert!((total - ramp - (overflow + END_GAP) / SPEED).abs() < 1e-3, "time grows with the distance");
        }
        // Too short to reach full speed: never faster than it, and still lands.
        assert!(top_speed(3.0) <= SPEED + 0.5);
        assert!((glide(3.0, 10.0) - 3.0).abs() < 1e-4);
    }

    #[test]
    fn the_glide_is_continuous_and_monotonic() {
        let distance = 140.0;
        let (total, _) = glide_times(distance);
        let mut previous = 0.0;
        let mut t = 0.0;
        while t <= total + 0.01 {
            let value = glide(distance, t);
            assert!(value >= previous - 1e-4 && value - previous < 1.0, "{t}: {previous} -> {value}");
            previous = value;
            t += 0.005;
        }
        assert!((previous - distance).abs() < 1e-3);
    }
}
