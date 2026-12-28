//! Delayed progress feedback for an item that stays interactive during a request.
use crate::motion::{Clock, Motion, Time, Tween};
use gpui::{App, Div, Rgba, Window, div, prelude::*, px};

/// One active request and any previous indicators still fading out.
#[derive(Clone, Debug, PartialEq)]
pub struct Loading<K>(Vec<(K, Time, Tween)>);

impl<K> Default for Loading<K> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<K: Eq> Loading<K> {
    /// Follow the requested occurrence even when the selection moves away.
    pub fn set(&mut self, target: Option<K>, clock: &Clock, now: Time) {
        self.0.retain_mut(|(key, _, fade)| {
            let active = Some(&*key) == target.as_ref();
            if active != (fade.target() > 0.) {
                *fade = clock.tween_at(now, fade.value(now), if active { 1. } else { 0. }, Motion::FADE);
            }
            active || fade.value(now) > 0.
        });
        if let Some(key) = target
            && !self.0.iter().any(|(k, ..)| k == &key)
        {
            self.0.push((key, now, clock.tween_at(now.after(0.15), 0., 1., Motion::FADE)));
        }
    }

    /// Sample only visible items. A static ring replaces rotation under Reduce Motion.
    pub fn indicator(&self, key: K, now: Time, window: &Window, cx: &App) -> Option<Indicator> {
        let (_, start, fade) = self.0.iter().find(|(k, ..)| *k == key)?;
        let rotate = !Clock::global(cx).reduce_motion();
        if !fade.done(now) || (rotate && fade.target() > 0.) {
            crate::debug::animate(window, cx, "loading");
        }
        let alpha = fade.value(now);
        (alpha > 0.).then_some(Indicator { alpha, phase: if rotate { now.since(*start) * 1.25 } else { 0. } })
    }
}

/// A single frame of a progress ring.
#[derive(Clone, Copy)]
pub struct Indicator {
    /// Fade out the underlying glyph by the same amount.
    pub alpha: f32,
    phase: f32,
}

impl Indicator {
    /// Draw a trail of dots in a fixed square without moving adjacent labels.
    pub fn ring(self, side: f32, ink: Rgba) -> Div {
        let dot = side * 0.16;
        let radius = (side - dot) * 0.5;
        let mut ring = div().relative().flex_none().size(px(side)).opacity(self.alpha);
        for i in 0..10 {
            let step = i as f32 / 10.;
            let (y, x) = ((self.phase - step) * std::f32::consts::TAU).sin_cos();
            ring = ring.child(
                div()
                    .absolute()
                    .left(px(radius * (1. + x)))
                    .top(px(radius * (1. + y)))
                    .size(px(dot))
                    .rounded_full()
                    .bg(ink)
                    .opacity(1. - step),
            );
        }
        ring
    }

    /// Centre the indicator on artwork of any brightness.
    pub fn cover(self, side: f32) -> Div {
        div().absolute().size(px(side)).top_0().left_0().flex().justify_center().items_center().child(
            div()
                .rounded_full()
                .p_1()
                .bg(gpui::rgba(0x000000aa))
                .opacity(self.alpha)
                .child(Self { alpha: 1., ..self }.ring((side * 0.24).clamp(16., 28.), gpui::rgb(0xffffff))),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_page_does_not_flash_or_restart_between_requests() {
        let clock = Clock::new();
        let mut loading = Loading::default();
        loading.set(Some(()), &clock, Time(2.));
        loading.set(Some(()), &clock, Time(2.02));
        loading.set(None, &clock, Time(2.03));
        assert!(loading.0.is_empty());

        loading.set(Some(()), &clock, Time(3.));
        loading.set(Some(()), &clock, Time(3.1));
        loading.set(Some(()), &clock, Time(3.2));
        let (_, start, fade) = loading.0[0];
        assert_eq!(start, Time(3.));
        let visible = fade.value(Time(3.2));
        assert!(visible > 0. && visible < 1.);
        loading.set(None, &clock, Time(3.2));
        assert_eq!(loading.0[0].2.value(Time(3.2)), visible);
        assert_eq!(loading.0[0].2.value(Time(3.4)), 0.);
    }

    #[test]
    fn short_requests_stay_hidden_and_interrupted_fades_reverse_in_place() {
        let mut clock = Clock::new();
        clock.set_reduce_motion(true);
        let mut loading = Loading::default();
        loading.set(Some(1), &clock, Time(0.));
        loading.set(None, &clock, Time(0.1));
        assert!(loading.0.is_empty());
        loading.set(Some(1), &clock, Time(1.));
        let at = Time(1.2);
        let partial = loading.0[0].2.value(at);
        assert!(partial > 0. && partial < 1.);
        loading.set(Some(2), &clock, at);
        assert_eq!(loading.0[0].2.value(at), partial);
        let back = Time(1.25);
        let dim = loading.0[0].2.value(back);
        assert!(dim > 0. && dim < partial);
        loading.set(Some(1), &clock, back);
        assert_eq!(loading.0.len(), 1);
        assert_eq!(loading.0[0].2.value(back), dim);
        assert_eq!(loading.0[0].2.value(Time(2.)), 1.);
    }
}
