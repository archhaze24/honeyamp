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
    /// Whether it scrolls.
    active: bool,
    /// How far the hidden part is revealed: 0 cut off with an ellipsis, 1 whole (see
    /// [`reveal_looks`]).
    reveal: Tween,
    /// Where the text was in its cycle when the marquee stopped scrolling, and when:
    /// it glides back to its start from there before the ellipsis returns.
    back: (f32, Time),
}

/// How the ellipsis and the hidden part of the text look `reveal` of the way from
/// cut off (0) to whole (1): the ellipsis fades out in the first half, then the hidden
/// letters fade in. Returns their opacities; never both partly there.
fn reveal_looks(reveal: f32) -> (f32, f32) {
    let ease = |t: f32| Easing::InOutCubic.apply(t.clamp(0.0, 1.0));
    (1.0 - ease(2.0 * reveal), ease(2.0 * reveal - 1.0))
}

/// Where the text is on its way back to its start, `t` seconds after it left `from`.
fn back_offset(from: f32, t: f32) -> f32 {
    if from <= 0.0 || t >= RETURN { 0.0 } else { from * (1.0 - back(t)) }
}

/// Where a text `width` wide is cut with an ellipsis, as GPUI's `truncate` cuts it:
/// the byte index the visible part ends at (trailing spaces and punctuation dropped
/// before the ellipsis).
fn cut_index(text: &str, width: f32, font: gpui::Font, size: gpui::Pixels, cx: &gpui::App) -> usize {
    let mut wrapper = cx.text_system().line_wrapper(font, size);
    match wrapper.should_truncate_line(text, px(width), ELLIPSIS, gpui::TruncateFrom::End) {
        Some(index) => text[..index].trim_end_matches(|c: char| c.is_whitespace() || c.is_ascii_punctuation()).len(),
        None => text.len(),
    }
}

/// What a cut-off text ends with.
const ELLIPSIS: &str = "…";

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

/// The whole way from cut off to whole: the ellipsis fading out, then the hidden
/// letters fading in (see [`reveal_looks`]); the same way back.
const REVEAL: Motion = Motion { seconds: 0.36, easing: Easing::Linear, moves: false };

/// A line of text that scrolls when it is wider than its place while `active` (the
/// tile under the cursor, say), and is cut off with an ellipsis otherwise.
///
/// There is always one text at full opacity; only its end changes. Turned active, the
/// ellipsis fades out, then the hidden letters fade in, and the text starts its cycle
/// at rest. Turned inactive, the text glides back to its start, the hidden letters
/// fade out, then the ellipsis fades in. An inactive marquee costs what a cut-off text
/// does.
pub fn marquee_when(id: impl Into<ElementId>, text: impl Into<SharedString>, active: bool) -> Canvas<AnyElement> {
    marquee_from(id.into(), text.into(), active, false)
}

/// How long a marquee turned inactive still moves: back to its start, then the
/// ellipsis returns. Afterwards it looks like a plain cut-off text.
pub const SETTLE_SECONDS: f32 = RETURN + REVEAL.seconds;

/// [`marquee_when`] for a text that has been a plain cut-off text until now (a grid
/// tile, which shows its title plainly while the cursor is elsewhere): when it first
/// shows active, its ellipsis fades out as if it had been inactive before.
pub fn marquee_from_rest(id: impl Into<ElementId>, text: impl Into<SharedString>, active: bool) -> Canvas<AnyElement> {
    marquee_from(id.into(), text.into(), active, true)
}

fn marquee_from(id: ElementId, text: SharedString, active: bool, from_rest: bool) -> Canvas<AnyElement> {
    sized(move |bounds, window, cx| {
        let (width, height) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
        let still = |text: SharedString| div().w(px(width)).h(px(height)).truncate().child(text).into_any_element();
        // In the saver tier titles do not scroll, as with reduced motion: they end in an
        // ellipsis.
        let (now, reduce, scale) = {
            let clock = Clock::global(cx);
            (clock.now(), clock.reduce_motion() || crate::power::still(cx), clock.time_scale())
        };
        let start = if active { 1.0 } else { 0.0 };
        // A text that was plain until now starts as an inactive marquee at rest.
        let born_active = active && !from_rest;
        let state = window.use_keyed_state(id, cx, |_, _| MarqueeState {
            text: text.clone(),
            since: now,
            wake: None,
            active: born_active,
            reveal: Tween::fixed(if born_active { start } else { 0.0 }),
            back: (0.0, Time(f64::MIN)),
        });
        let (turned, resting) = {
            let state = state.read(cx);
            let resting = state.reveal.value(now) <= 0.0 && state.reveal.done(now);
            (state.active != active, resting && !active)
        };
        if state.read(cx).text != text {
            // A new text starts its cycle from the beginning.
            state.update(cx, |state, _| {
                state.text = text.clone();
                state.since = now;
                state.wake = None;
                state.back = (0.0, Time(f64::MIN));
            });
        }
        // Cut off and staying so: what a plain cut-off text costs.
        if reduce || (resting && !turned) {
            if turned {
                state.update(cx, |state, _| state.active = active);
            }
            return still(text);
        }
        let style = window.text_style();
        let size = style.font_size.to_pixels(window.rem_size());
        let shaped = window.text_system().shape_line(text.clone(), size, &[style.to_run(text.len())], None);
        let overflow = f32::from(shaped.width) - width;
        if overflow <= 0.5 {
            state.update(cx, |state, _| {
                state.active = active;
                state.reveal = Tween::fixed(start);
            });
            return still(text);
        }

        let (since, reveal, back_from) = state.update(cx, |state, cx| {
            let clock = Clock::global(cx);
            if turned {
                let from = state.reveal.value(now);
                let returning = back_offset(state.back.0, now.since(state.back.1));
                if active {
                    // Revealed, it rests at its start before it moves, once it is back
                    // there from an earlier glide.
                    let back_end = state.back.1.after(RETURN);
                    state.since = if returning > 0.0 { back_end.max_with(now) } else { now };
                    state.reveal = clock.tween_at(now, from, 1.0, scaled(REVEAL, 1.0 - from));
                } else {
                    // Back to the start first, then the ellipsis returns.
                    let offset = if state.active { cycle(now.since(state.since), overflow).0 } else { 0.0 };
                    let offset = offset.max(returning);
                    state.back = (offset, now);
                    let wait = if offset > 0.5 { RETURN } else { 0.0 };
                    state.reveal = clock.tween_at(now.after(wait), from, 0.0, scaled(REVEAL, from));
                }
                state.active = active;
                state.wake = None;
            }
            (state.since, state.reveal, state.back)
        });
        let returning = back_offset(back_from.0, now.since(back_from.1));
        if !reveal.done(now) || returning > 0.0 {
            crate::debug::animate(window, cx, "marquee reveal");
        }
        let reveal = reveal.value(now);

        let (cycled, rest) = if active { cycle(now.since(since), overflow) } else { (0.0, None) };
        let offset = cycled + returning;
        match rest {
            None if active => crate::debug::animate_at(window, cx, "marquee", crate::power::Pace::Marquee),
            None => {}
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
                                let _work = crate::debug::ui_work(cx, "timer: marquee pause");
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
        let line = div().w(px(width)).h(px(height)).relative().overflow_hidden();
        let moving = div().absolute().top_0().left(px(-offset)).h(px(height)).whitespace_nowrap();
        if reveal >= 1.0 {
            return line.child(moving.child(text.clone())).into_any_element();
        }
        // On the way between cut off and whole: one text, its visible part at full
        // opacity, the hidden part and the ellipsis after the cut fading in turn.
        let (ellipsis, hidden) = reveal_looks(reveal);
        let cut = cut_index(&text, width, style.font(), size, cx);
        let cut_x = f32::from(shaped.x_for_index(cut));
        let fade = gpui::HighlightStyle { fade_out: Some(1.0 - hidden), ..Default::default() };
        let styled = gpui::StyledText::new(text.clone()).with_highlights([(cut..text.len(), fade)]);
        line.child(moving.child(styled))
            .when(ellipsis > 0.0, |line| {
                line.child(
                    div()
                        .absolute()
                        .top_0()
                        .left(px(cut_x - offset))
                        .h(px(height))
                        .whitespace_nowrap()
                        .opacity(ellipsis)
                        .child(ELLIPSIS),
                )
            })
            .into_any_element()
    })
}

/// `motion` over `share` of its time: the rest of a way that was partly gone.
fn scaled(motion: Motion, share: f32) -> Motion {
    Motion { seconds: motion.seconds * share.clamp(0.0, 1.0), ..motion }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ellipsis_and_the_hidden_letters_take_turns() {
        assert_eq!(reveal_looks(0.0), (1.0, 0.0), "cut off: the ellipsis, no hidden letters");
        assert_eq!(reveal_looks(1.0), (0.0, 1.0), "whole");
        for step in 0..=100 {
            let (ellipsis, hidden) = reveal_looks(step as f32 / 100.0);
            assert!(ellipsis <= 0.0 || hidden <= 0.0, "both partly there at {step}: {ellipsis} {hidden}");
        }
        // The way back to the start is quick and ends at the start.
        assert_eq!(back_offset(80.0, 0.0), 80.0);
        assert!(back_offset(80.0, RETURN / 2.0) < 80.0);
        assert_eq!(back_offset(80.0, RETURN), 0.0);
    }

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
