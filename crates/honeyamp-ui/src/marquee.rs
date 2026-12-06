//! A line of text that scrolls by itself when it does not fit.
//!
//! The text rests at its start for a moment, glides until its end is in view, rests
//! there, and glides back, over and over. A text that fits stays put and costs
//! nothing: frames are asked for only while the text moves, and the pauses are
//! timers. With reduced motion the text is cut off with an ellipsis instead.

use gpui::{AnyElement, Canvas, Context, ElementId, SharedString, Task, div, prelude::*, px};

use crate::{
    motion::{Clock, Easing, Time},
    sized::sized,
};

/// Seconds the text rests at its start, and at its end.
const REST_START: f32 = 2.6;
const REST_END: f32 = 1.6;
/// How fast the text travels to its end, in logical pixels per second, and how long
/// it takes at least.
const SPEED: f32 = 34.0;
const MIN_TRAVEL: f32 = 1.2;
/// Seconds the way back takes.
const RETURN: f32 = 0.7;
/// Room left after the end of the text when it has scrolled in.
const END_GAP: f32 = 6.0;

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
    let travel = (distance / SPEED).max(MIN_TRAVEL);
    let period = REST_START + travel + REST_END + RETURN;
    let phase = elapsed.rem_euclid(period);
    if phase < REST_START {
        (0.0, Some(REST_START - phase))
    } else if phase < REST_START + travel {
        (distance * Easing::InOutCubic.apply((phase - REST_START) / travel), None)
    } else if phase < REST_START + travel + REST_END {
        (distance, Some(REST_START + travel + REST_END - phase))
    } else {
        let back = (phase - REST_START - travel - REST_END) / RETURN;
        (distance * (1.0 - Easing::InOutCubic.apply(back)), None)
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
        let travel = (distance / SPEED).max(MIN_TRAVEL);
        assert_eq!(cycle(0.0, overflow), (0.0, Some(REST_START)));
        let (offset, rest) = cycle(REST_START + travel / 2.0, overflow);
        assert!(rest.is_none() && offset > 0.0 && offset < distance, "{offset}");
        let (offset, rest) = cycle(REST_START + travel + 0.1, overflow);
        assert_eq!(offset, distance);
        assert!(rest.is_some_and(|rest| (rest - (REST_END - 0.1)).abs() < 1e-3));
        let (offset, rest) = cycle(REST_START + travel + REST_END + RETURN / 2.0, overflow);
        assert!(rest.is_none() && offset > 0.0 && offset < distance);
        // And again from the start.
        let period = REST_START + travel + REST_END + RETURN;
        assert_eq!(cycle(period + 0.5, overflow).0, 0.0);
    }

    #[test]
    fn short_overflows_still_travel_gently() {
        let (offset, _) = cycle(REST_START + MIN_TRAVEL / 2.0, 2.0);
        assert!(offset > 0.0 && offset < 2.0 + END_GAP);
    }
}
