//! Short fades for clocks and counters. Keep a single shaped line so the
//! punctuation and unchanged digits never move or dim during a tick.

use gpui::{App, ElementId, HighlightStyle, SharedString, StyledText, Window};

use crate::motion::{Clock, Easing, Motion, Time, Tween};

const HALF: f32 = 0.065;

/// A tabular label with a short fade on just the digits that changed.
/// Give the parent tabular figures and each label a stable id. Pass `immediate`
/// while scrubbing so both the preview and the return to live time are instant.
pub fn changing_digits(
    id: impl Into<ElementId>,
    text: impl Into<SharedString>,
    immediate: bool,
    window: &mut Window,
    cx: &mut App,
) -> StyledText {
    let text = text.into();
    let state = window.use_keyed_state(id, cx, |_, _| Digits::new(text.clone()));
    state.update(cx, |state, cx| {
        let clock = Clock::global(cx);
        let now = clock.now();
        state.show(text, immediate, now, clock);
        let Some((shown, other, opacity)) = state.transition(now) else {
            return StyledText::new(state.current.clone());
        };
        crate::debug::animate(window, cx, "changing digits");
        let style = HighlightStyle { fade_out: Some(1.0 - opacity), ..Default::default() };
        StyledText::new(shown.clone()).with_highlights(changed(shown, other).map(|i| (i..i + 1, style)))
    })
}

/// Count from the right so that seconds still line up across 9:59 and 10:00.
fn changed<'a>(shown: &'a str, other: &'a str) -> impl Iterator<Item = usize> + 'a {
    let mut before = other.bytes().rev().filter(u8::is_ascii_digit);
    let mut indices = Vec::new();
    for (i, digit) in shown.bytes().enumerate().rev() {
        if digit.is_ascii_digit() && Some(digit) != before.next() {
            indices.push(i);
        }
    }
    indices.into_iter().rev()
}

struct Digits {
    previous: SharedString,
    current: SharedString,
    /// -1 to 0 fades the old digits out, 0 to 1 fades the new ones in.
    phase: Tween,
    preview: bool,
}

impl Digits {
    fn new(current: SharedString) -> Self {
        Self { previous: SharedString::default(), current, phase: Tween::fixed(1.0), preview: false }
    }

    fn show(&mut self, text: SharedString, preview: bool, now: Time, clock: &Clock) {
        let returning = std::mem::replace(&mut self.preview, preview);
        if preview || returning || clock.reduce_motion() {
            self.current = text;
            self.phase = Tween::fixed(1.0);
        } else if self.current != text {
            if self.current.bytes().filter(u8::is_ascii_digit).eq(text.bytes().filter(u8::is_ascii_digit)) {
                self.current = text;
                return;
            }
            let phase = self.phase.value(now);
            if phase < 0.0 && text != self.previous {
                // Still fading out. Replace the unseen target without delaying it.
                self.current = text;
                return;
            }
            self.previous = std::mem::replace(&mut self.current, text);
            let motion = Motion { seconds: HALF * (1.0 + phase), easing: Easing::Linear, moves: false };
            self.phase = clock.tween_at(now, -phase, 1.0, motion);
        }
    }

    fn transition(&self, now: Time) -> Option<(&SharedString, &SharedString, f32)> {
        if self.phase.done(now) {
            return None;
        }
        let phase = self.phase.value(now);
        let (shown, other) =
            if phase < 0.0 { (&self.previous, &self.current) } else { (&self.current, &self.previous) };
        Some((shown, other, Easing::OutCubic.apply(phase.abs())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_different_places_fade_in_a_queue_label() {
        let old = "Shuffle albums · 10:00 left";
        let new = "Shuffle albums · 9:59 left";
        let digits = |a: &str, b: &str| changed(a, b).map(|i| a.as_bytes()[i] as char).collect::<String>();
        assert_eq!(digits(old, new), "1000");
        assert_eq!(digits(new, old), "959");
        assert_eq!(digits("Shuffle tracks · 9:58 left", new), "8");
        assert_eq!(digits("-1:00:00", "-0:00"), "10");
        assert_eq!(digits("15 albums", "14 albums"), "5");
    }

    #[test]
    fn a_label_change_without_a_new_count_needs_no_frames() {
        let clock = Clock::new();
        let mut state = Digits::new("0:14 left".into());
        let now = Time(0.0);
        state.show("Shuffle albums · 0:14 left".into(), false, now, &clock);
        assert!(state.transition(now).is_none());
        assert_eq!(state.current.as_ref(), "Shuffle albums · 0:14 left");
    }

    #[test]
    fn retargeting_drops_unseen_ticks_and_a_reversal_keeps_its_opacity() {
        let clock = Clock::new();
        let mut state = Digits::new("1:00".into());
        let start = Time(0.0);
        state.show("1:01".into(), false, start, &clock);
        let now = start.after(HALF / 2.0);
        let opacity = state.transition(now).unwrap().2;
        state.show("1:02".into(), false, now, &clock);
        assert_eq!(state.transition(now).unwrap().2, opacity);
        assert_eq!(state.transition(start.after(HALF * 1.5)).unwrap().0.as_ref(), "1:02");
        state.show("1:00".into(), false, now, &clock);
        assert_eq!(state.transition(now).unwrap().2, opacity);
        assert!(state.transition(start.after(HALF * 2.0)).is_none());
    }

    #[test]
    fn preview_return_and_reduced_motion_never_wait_for_a_tick() {
        let mut clock = Clock::new();
        let mut state = Digits::new("1:00".into());
        let now = Time(1.0);
        state.show("1:01".into(), false, now, &clock);
        assert!(state.transition(now).is_some());
        for (text, preview) in [("2:23", true), ("2:28", true), ("1:01", false)] {
            state.show(text.into(), preview, now, &clock);
            assert!(state.transition(now).is_none());
            assert_eq!(state.current.as_ref(), text);
        }
        clock.set_reduce_motion(true);
        state.show("1:02".into(), false, now, &clock);
        assert!(state.transition(now).is_none());
    }
}
