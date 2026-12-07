//! A line of text that scrolls by itself when it does not fit.
//!
//! The text rests at its start, glides until its end is in view, rests there a little,
//! and returns to the start quickly, over and over: most of the time it reads from the
//! start. The glide breathes: it starts softly, is a little faster in the middle (at
//! most [`SWELL`] times its speed near the ends) and slows before it stops. The pace
//! grows gently with the distance ([`glide_time`]): a text a little too long for its
//! place drifts over in a moment instead of crawling, and a very long one takes longer
//! but not ages, faster on its way. A text that fits stays put
//! and costs nothing: frames are asked for only while the text moves, and the pauses
//! are timers. With reduced motion the text is cut off with an ellipsis instead.

use std::f32::consts::{PI, TAU};

use gpui::{AnyElement, Canvas, Context, ElementId, SharedString, Task, div, prelude::*, px};

use crate::{
    motion::{Clock, Easing, Motion, Time, Tween},
    sized::sized,
};

/// Seconds the text rests at its start, where it is read, and at its end.
const REST_START: f32 = 3.0;
const REST_END: f32 = 1.2;
/// How long the glide over a distance takes: this many seconds per square root of its
/// logical pixels, so that four times the distance takes twice the time (and goes
/// twice as fast), and never less or more than these.
const GLIDE_PER_ROOT: f32 = 0.26;
const GLIDE_SHORTEST: f32 = 1.6;
const GLIDE_LONGEST: f32 = 7.0;
/// How much faster the middle of the glide is than its ends.
const SWELL: f32 = 1.3;
/// Seconds it takes to get up to speed, and to stop.
const RAMP: f32 = 0.35;
/// Seconds the way back to the start takes, whatever the distance.
const RETURN: f32 = 0.45;
/// Room left after the end of the text when it has scrolled in.
const END_GAP: f32 = 6.0;
/// Steps of the integration of the speed over a glide.
const STEPS: usize = 256;

/// How long the glide over `distance` takes: growing with its square root, between
/// [`GLIDE_SHORTEST`] and [`GLIDE_LONGEST`]. A constant speed would make the time grow
/// with the distance itself: ages for a long title, a sluggish crawl for one that is
/// only a few pixels too long.
fn glide_time(distance: f32) -> f32 {
    if distance <= 0.0 {
        return 0.0;
    }
    (GLIDE_PER_ROOT * distance.sqrt()).clamp(GLIDE_SHORTEST, GLIDE_LONGEST)
}

/// The speed of a glide `u` of the way through it (0 to 1), relative to its ends:
/// [`SWELL`] in the middle, rising from nothing over [`RAMP`] seconds at the start and
/// falling the same way at the end. `ramp` is that time as a share of the glide.
fn relative_speed(u: f32, ramp: f32) -> f32 {
    let swell = 1.0 + (SWELL - 1.0) / 2.0 * (1.0 - (TAU * u).cos());
    let edge = u.min(1.0 - u);
    let soft = if edge < ramp { (1.0 - (PI * edge / ramp).cos()) / 2.0 } else { 1.0 };
    swell * soft
}

/// The integral of [`relative_speed`] from 0 to `u`, by the trapezoid rule on a fixed
/// grid: the same grid for every `u`, so that the result never decreases as `u` grows.
fn covered(u: f32, ramp: f32) -> f32 {
    let u = u.clamp(0.0, 1.0);
    let h = 1.0 / STEPS as f32;
    let mut sum = 0.0;
    let mut left = relative_speed(0.0, ramp);
    for step in 0..STEPS {
        let start = step as f32 * h;
        if start >= u {
            break;
        }
        let right = relative_speed(start + h, ramp);
        // The last interval only up to `u`, along the line between its ends.
        let part = ((u - start) / h).min(1.0);
        let end = left + (right - left) * part;
        sum += (left + end) / 2.0 * h * part;
        left = right;
    }
    sum
}

/// How far the glide over `distance` has come after `t` seconds.
fn glide(distance: f32, t: f32) -> f32 {
    let total = glide_time(distance);
    if total <= 0.0 {
        return distance;
    }
    let u = (t / total).clamp(0.0, 1.0);
    let ramp = (RAMP / total).min(0.5);
    distance * covered(u, ramp) / covered(1.0, ramp)
}

/// How far the way back has come after `t` of its [`RETURN`] seconds, as a share:
/// it speeds up and slows down evenly (an ease in and out).
fn back(t: f32) -> f32 {
    let u = (t / RETURN).clamp(0.0, 1.0);
    if u < 0.5 { 4.0 * u * u * u } else { 1.0 - (-2.0 * u + 2.0).powi(3) / 2.0 }
}

/// What a marquee remembers between frames: the text it shows and since when, and
/// the timer that ends a pause.
struct MarqueeState {
    text: SharedString,
    since: Time,
    /// When the pending timer fires, and the timer.
    wake: Option<(Time, Task<()>)>,
    /// Whether it scrolls, and how far the scrolling text has replaced the cut-off one.
    active: bool,
    shown: Tween,
}

/// Where the text is in its cycle at `elapsed` seconds: its offset from the start,
/// whether it is moving, and when it starts to move again if it rests.
fn cycle(elapsed: f32, overflow: f32) -> (f32, Option<f32>) {
    let distance = overflow + END_GAP;
    let travel = glide_time(distance);
    let arrived = REST_START + travel;
    let leaves = arrived + REST_END;
    let period = leaves + RETURN;
    let phase = elapsed.rem_euclid(period);
    if phase < REST_START {
        (0.0, Some(REST_START - phase))
    } else if phase < arrived {
        (glide(distance, phase - REST_START), None)
    } else if phase < leaves {
        (distance, Some(leaves - phase))
    } else {
        (distance * (1.0 - back(phase - leaves)), None)
    }
}

/// A line of text that fills its parent and scrolls when it is wider. The parent
/// gives it a width and a height (a line's) and the text style; `id` tells it apart
/// from other marquees of the same view.
pub fn marquee(id: impl Into<ElementId>, text: impl Into<SharedString>) -> Canvas<AnyElement> {
    marquee_when(id, text, true)
}

/// How the cut-off text and the scrolling one cross-fade into each other.
const REVEAL: Motion = Motion { seconds: 0.28, easing: Easing::InOutCubic, moves: false };

/// A line of text that scrolls when it is wider than its place while `active` (the
/// tile under the cursor, say), and is cut off with an ellipsis otherwise. The two
/// cross-fade when `active` changes: the ellipsis gives way to the rest of the text,
/// which then starts its cycle at rest; the scrolling text fades back into the cut-off
/// one. An inactive marquee costs what a cut-off text does.
pub fn marquee_when(id: impl Into<ElementId>, text: impl Into<SharedString>, active: bool) -> Canvas<AnyElement> {
    let id = id.into();
    let text = text.into();
    sized(move |bounds, window, cx| {
        let (width, height) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
        let still = |text: SharedString| div().w(px(width)).h(px(height)).truncate().child(text).into_any_element();
        let clock = Clock::global(cx);
        let (now, reduce, scale) = (clock.now(), clock.reduce_motion(), clock.time_scale());
        let start = if active { 1.0 } else { 0.0 };
        let state = window.use_keyed_state(id, cx, |_, _| MarqueeState {
            text: text.clone(),
            since: now,
            wake: None,
            active,
            shown: Tween::fixed(start),
        });
        let turned = {
            let state = state.read(cx);
            (state.active != active).then(|| Clock::global(cx).tween_at(now, state.shown.value(now), start, REVEAL))
        };
        let (since, shown) = state.update(cx, |state, _| {
            if state.text != text {
                // A new text starts its cycle from the beginning.
                state.text = text.clone();
                state.since = now;
                state.wake = None;
            }
            if let Some(shown) = turned {
                state.active = active;
                state.shown = shown;
                if active {
                    // Revealed, it rests at its start before it moves.
                    state.since = now;
                    state.wake = None;
                }
            }
            (state.since, state.shown)
        });
        if !shown.done(now) {
            crate::debug::animate(window, cx, "marquee reveal");
        }
        let shown = shown.value(now);
        if shown <= 0.0 || reduce {
            return still(text);
        }
        let style = window.text_style();
        let size = style.font_size.to_pixels(window.rem_size());
        let shaped = window.text_system().shape_line(text.clone(), size, &[style.to_run(text.len())], None);
        let overflow = f32::from(shaped.width) - width;
        if overflow <= 0.5 {
            return still(text);
        }

        let (offset, rest) = cycle(now.since(since), overflow);
        match rest {
            None => crate::debug::animate(window, cx, "marquee"),
            Some(_) if !active => {}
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
        let moving = div().absolute().top_0().left(px(-offset)).h(px(height)).whitespace_nowrap().child(text.clone());
        let line = div().w(px(width)).h(px(height)).relative().overflow_hidden();
        if shown >= 1.0 {
            return line.child(moving).into_any_element();
        }
        // Between the two: the cut-off text fades as the scrolling one appears.
        line.child(div().absolute().inset_0().opacity(1.0 - shown).truncate().child(text))
            .child(moving.opacity(shown))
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
        let travel = glide_time(distance);
        assert_eq!(cycle(0.0, overflow), (0.0, Some(REST_START)));
        let (offset, rest) = cycle(REST_START + travel / 2.0, overflow);
        assert!(rest.is_none() && (offset - distance / 2.0).abs() < 0.5, "symmetric glide: {offset}");
        let (offset, rest) = cycle(REST_START + travel + 0.1, overflow);
        assert_eq!(offset, distance);
        assert!(rest.is_some_and(|rest| (rest - (REST_END - 0.1)).abs() < 1e-3), "{rest:?}");
        const { assert!(REST_START > REST_END, "it rests longer where it is read") };
        // The way back is quick, and as quick for any distance.
        let leaves = REST_START + travel + REST_END;
        let (offset, rest) = cycle(leaves + RETURN / 2.0, overflow);
        assert!(rest.is_none() && (offset - distance / 2.0).abs() < 0.01, "{offset}");
        let (offset, rest) = cycle(leaves + RETURN + 0.01, overflow);
        assert!(offset == 0.0 && rest.is_some_and(|rest| (rest - (REST_START - 0.01)).abs() < 1e-3));
        let far = 1200.0 + END_GAP;
        let far_leaves = REST_START + glide_time(far) + REST_END;
        assert!(cycle(far_leaves + RETURN + 0.01, 1200.0).0 == 0.0, "back within the same time");
    }

    /// The speed of a glide at `t` seconds, measured over a short step.
    fn speed_at(distance: f32, t: f32) -> f32 {
        let step = 1.0 / 480.0;
        (glide(distance, t + step) - glide(distance, t)) / step
    }

    /// The speed of the glide over `distance` near its ends, between the ramps.
    fn edge_speed(distance: f32) -> f32 {
        let total = glide_time(distance);
        distance / (total * covered(1.0, (RAMP / total).min(0.5)))
    }

    #[test]
    fn the_speed_swells_a_little_in_the_middle() {
        for overflow in [80.0, 300.0, 1200.0] {
            let distance = overflow + END_GAP;
            let total = glide_time(distance);
            let edge = edge_speed(distance);
            // Between the ramps it never drops below its speed near the ends, and the
            // middle is SWELL times that, not more.
            let middle = speed_at(distance, total / 2.0);
            assert!((middle / (edge * SWELL) - 1.0).abs() < 0.03, "{overflow}: middle {middle}");
            let slowest = (1..100)
                .map(|step| RAMP + 0.1 + (total - 2.0 * RAMP - 0.2) * step as f32 / 100.0)
                .map(|t| speed_at(distance, t))
                .fold(f32::MAX, f32::min);
            assert!(slowest > edge * 0.94, "{overflow}: slowest {slowest}");
        }
    }

    #[test]
    fn the_pace_grows_gently_with_the_distance() {
        // A text a few pixels too long drifts over in the shortest glide, not a crawl.
        assert_eq!(glide_time(4.0 + END_GAP), GLIDE_SHORTEST);
        // A medium one: between, longer than a short one but by less than its length.
        let (short, medium) = (glide_time(80.0 + END_GAP), glide_time(300.0 + END_GAP));
        assert!(GLIDE_SHORTEST < short && short < medium && medium < GLIDE_LONGEST, "{short} {medium}");
        assert!(medium / short < 300.0 / 80.0 / 1.5, "time grows slower than the distance");
        // A very long one takes the longest glide, never more.
        assert_eq!(glide_time(1500.0 + END_GAP), GLIDE_LONGEST);
        assert_eq!(glide_time(20_000.0), GLIDE_LONGEST);
        // A longer text goes faster.
        let speeds = [20.0, 80.0, 300.0, 1500.0].map(|overflow: f32| edge_speed(overflow + END_GAP));
        assert!(speeds.windows(2).all(|pair| pair[0] < pair[1]), "{speeds:?}");
        assert!((glide(3.0, 10.0) - 3.0).abs() < 1e-4, "a short glide lands");
    }

    #[test]
    fn the_glide_is_continuous_and_monotonic() {
        let distance = 140.0;
        let total = glide_time(distance);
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
