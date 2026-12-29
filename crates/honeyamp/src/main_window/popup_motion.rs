//! A single keyboard cursor per popup. Mark the active control during
//! prepaint and draw once above the siblings, including scroll containers.

use std::{cell::RefCell, collections::HashMap, rc::Rc};

use gpui::{
    App, BorderStyle, Bounds, Canvas, Corners, Edges, Pixels, Rgba, Window, canvas, point, prelude::*, px, quad, rgb,
    size,
};
use honeyamp_ui::motion::{Clock, Easing, Motion, Spring, Time, lerp};

#[derive(Clone, Default)]
pub(crate) struct PopupMotion(Rc<RefCell<State>>);

#[derive(Clone)]
struct Change {
    motion: Motion,
    seen: bool,
    highlight: bool,
    from: f32,
    to: f32,
    start: Time,
}

impl Change {
    fn value(&self, now: Time) -> f32 {
        lerp(
            self.from,
            self.to,
            self.motion.easing.apply((now.since(self.start) / self.motion.seconds).clamp(0.0, 1.0)),
        )
    }
}

#[derive(Default)]
struct State {
    now: Time,
    reduced: bool,
    frozen: bool,
    moving: bool,
    following: Option<f32>,
    sliding: bool,
    layer: u8,
    opacity: f32,
    target: Option<Bounds<Pixels>>,
    field: Option<String>,
    scroll_clip: Option<Bounds<Pixels>>,
    entering_pane: bool,
    radius: Pixels,
    drawn_radius: Pixels,
    ring: Option<[Spring; 5]>,
    values: HashMap<String, Change>,
}

impl State {
    fn value(&mut self, key: String, active: bool) -> f32 {
        let motion = if self.following.is_some() { Motion { seconds: 0.045, ..Motion::FADE } } else { Motion::FADE };
        self.animate(key, f32::from(active), motion, true)
    }

    fn animate(&mut self, key: String, target: f32, motion: Motion, highlight: bool) -> f32 {
        if self.frozen {
            return self.values.get(&key).map_or(target, |change| change.value(self.now));
        }
        let change = self.values.entry(key).or_insert(Change {
            motion,
            highlight,
            seen: true,
            from: target,
            to: target,
            start: self.now,
        });
        change.seen = true;
        if self.reduced {
            change.from = target;
            change.to = target;
        } else if change.to != target {
            *change =
                Change { motion, highlight, seen: true, from: change.value(self.now), to: target, start: self.now };
        }
        let value = change.value(self.now);
        self.moving |= (value - target).abs() > 0.0001;
        value
    }

    fn mark(
        &mut self,
        bounds: Bounds<Pixels>,
        clip: Bounds<Pixels>,
        radius: Pixels,
        scrolling: bool,
        field: Option<String>,
    ) {
        // A keyboard scroll can start before the next row is visible.
        let revealing = scrolling && (self.following.is_some() || self.frozen && self.entering_pane);
        if !bounds.intersects(&clip) && !revealing {
            return;
        }
        // A nested list or a clipped row can narrow the mask even when both
        // controls scroll. Let the ring cross the new edge before applying it.
        let entering =
            self.scroll_clip.is_none_or(|previous| clip.top() > previous.top() || clip.bottom() < previous.bottom());
        self.entering_pane = scrolling && self.ring.is_some() && (self.entering_pane || entering);
        let mut target = if scrolling { bounds } else { bounds.intersect(&clip) };
        if self.entering_pane && revealing {
            // Aim at the visible edge while the pane reveals the new row.
            let last = (clip.bottom() - bounds.size.height).max(clip.top());
            target.origin.y = bounds.top().clamp(clip.top(), last);
        }
        // A setting animates its own height as the default value appears. Carry the
        // bottom edge with it instead of running a second spring through the text.
        if field.is_some()
            && self.field == field
            && !self.entering_pane
            && !self.frozen
            && let Some([_, top, _, bottom, _]) = &mut self.ring
        {
            let previous = bottom.target() - top.target();
            bottom.shift(f32::from(target.size.height) - previous);
        }
        self.field = field;
        self.target = Some(target);
        self.scroll_clip = scrolling.then_some(clip);
        self.radius = radius;
    }

    fn bounds(&mut self) -> Option<Bounds<Pixels>> {
        let stiffness = self.following.take().unwrap_or(Spring::RING);
        let Some(target) = self.target else {
            self.ring = None;
            return None;
        };
        let edges = [target.left(), target.top(), target.right(), target.bottom(), self.radius].map(f32::from);
        let springs = self.ring.get_or_insert_with(|| edges.map(Spring::rest));
        for (spring, edge) in springs.iter_mut().zip(edges) {
            if self.frozen {
                // Keep the last painted distance from a moving target during dismissal.
                spring.shift(edge - spring.target());
                continue;
            }
            if self.reduced {
                spring.snap(edge);
            } else if spring.target() != edge {
                spring.retarget(self.now, edge, stiffness);
            }
            self.moving |= spring.settle(self.now);
        }
        let [left, top, right, bottom, radius] = springs.map(|spring| px(spring.value(self.now)));
        self.drawn_radius = radius;
        if self.entering_pane
            && let Some(pane) = self.scroll_clip
        {
            let inside = top >= pane.top() && bottom <= pane.bottom();
            self.entering_pane = !inside && (top != target.top() || bottom != target.bottom());
        }
        Some(Bounds::new(point(left, top), size((right - left).max(px(1.0)), (bottom - top).max(px(1.0)))))
    }
}

impl PopupMotion {
    pub(crate) fn begin(&self, _: &mut Window, cx: &App) {
        let mut state = self.0.borrow_mut();
        let clock = Clock::global(cx);
        state.values.retain(|_, change| std::mem::take(&mut change.seen));
        state.now = clock.now();
        state.reduced = clock.reduce_motion();
        state.moving = false;
        state.opacity = 1.0;
        state.target = None;
    }

    /// Keep a dismissing layer at its last sampled size and highlight. Its
    /// opacity and offset still follow the parent, including the focus ring.
    pub(super) fn snapshot(&self) -> Self {
        let state = self.0.borrow();
        Self(Rc::new(RefCell::new(State {
            now: state.now,
            values: state.values.clone(),
            ring: state.ring,
            radius: state.radius,
            scroll_clip: state.scroll_clip,
            entering_pane: state.entering_pane,
            frozen: true,
            ..State::default()
        })))
    }

    /// Finish most of a step within one repeat interval, preserving velocity.
    pub(super) fn follow(&self) {
        self.follow_at(112.);
    }

    /// Keep a scrolling row and the ring on the same spring curve.
    pub(super) fn follow_at(&self, stiffness: f32) {
        self.0.borrow_mut().following = Some(stiffness);
    }

    /// Wrapping skips intermediate rows. Keep the ring and
    /// the row highlight together, without interrupting unrelated transitions.
    pub(super) fn jump(&self) {
        let mut state = self.0.borrow_mut();
        state.ring = None;
        state.values.retain(|_, change| !change.highlight);
    }

    /// Follow the moving container through its final frame. Resume spring
    /// motion for navigation between controls once their parent has settled.
    pub(super) fn align_while_sliding(&self, sliding: bool) {
        let mut state = self.0.borrow_mut();
        if std::mem::replace(&mut state.sliding, sliding) || sliding {
            state.ring = None;
        }
    }

    /// Bridge the layout pass before a newly selected control can be measured.
    /// A marker in this frame always takes precedence.
    pub(super) fn keep_target(&self) {
        let mut state = self.0.borrow_mut();
        if state.target.is_none()
            && let Some(springs) = state.ring
        {
            let [left, top, right, bottom, _] = springs.map(|spring| px(spring.target()));
            state.target = Some(Bounds::new(point(left, top), size(right - left, bottom - top)));
        }
    }

    /// Carry the ring with the pane without losing its velocity between rows.
    pub(super) fn scroll_by(&self, delta: Pixels) {
        let mut state = self.0.borrow_mut();
        if !state.entering_pane
            && let Some([_, top, _, bottom, _]) = &mut state.ring
        {
            top.shift(delta.into());
            bottom.shift(delta.into());
        }
    }

    pub(super) fn layer(&self, layer: u8) {
        let mut state = self.0.borrow_mut();
        if state.layer != layer {
            state.layer = layer;
            state.ring = None;
        }
    }

    pub(crate) fn opacity(&self, alpha: f32) {
        self.0.borrow_mut().opacity = alpha;
    }

    pub(super) fn value(&self, key: impl Into<String>, active: bool) -> f32 {
        self.0.borrow_mut().value(key.into(), active)
    }

    pub(super) fn visibility(&self, key: &str, visible: bool) -> f32 {
        // A cubic fade-out can lose most of its opacity in a single frame
        // when a credential prompt also has to release keyboard focus.
        let motion = Motion {
            seconds: if visible { 0.18 } else { 0.15 },
            easing: Easing::ToRest { initial_slope: 1.15 },
            ..Motion::FADE
        };
        self.0.borrow_mut().animate(key.into(), f32::from(visible), motion, false)
    }

    pub(super) fn disclosure(&self, expanded: bool) -> f32 {
        let motion = Motion { seconds: 0.22, ..Motion::SIDEBAR };
        self.0.borrow_mut().animate("technical".into(), f32::from(expanded), motion, false)
    }

    pub(super) fn dimension(&self, key: String, target: f32) -> f32 {
        self.0.borrow_mut().animate(key, target, Motion::SIDEBAR, false)
    }

    pub(super) fn reflow(&self, key: String, target: f32) -> f32 {
        self.0.borrow_mut().animate(key, target, Motion { seconds: 0.14, ..Motion::REFLOW }, false)
    }

    pub(super) fn marker(&self) -> Canvas<()> {
        self.marker_with_radius(px(8.))
    }

    pub(crate) fn marker_with_radius(&self, radius: Pixels) -> Canvas<()> {
        self.marker_in_pane(radius, false)
    }

    pub(super) fn marker_in_pane(&self, radius: Pixels, scrolling: bool) -> Canvas<()> {
        self.marker_for(radius, scrolling, None)
    }

    pub(super) fn field_marker(&self, radius: Pixels, key: &str) -> Canvas<()> {
        self.marker_for(radius, true, Some(key.to_owned()))
    }

    fn marker_for(&self, radius: Pixels, scrolling: bool, field: Option<String>) -> Canvas<()> {
        let state = self.0.clone();
        canvas(
            move |bounds, window, _| {
                state.borrow_mut().mark(bounds, window.content_mask().bounds, radius, scrolling, field);
            },
            |_, _, _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    }

    pub(crate) fn overlay(&self) -> Canvas<()> {
        let state = self.0.clone();
        canvas(
            |_, _, _| (),
            move |_, _, window, cx| {
                let mut state = state.borrow_mut();
                if let Some(bounds) = state.bounds()
                    && honeyamp_ui::keyboard_cursor::visible(window, cx)
                {
                    let white = |a| Rgba { a: a * state.opacity, ..rgb(0xffffff) };
                    let ring = quad(
                        bounds,
                        Corners::all(state.drawn_radius),
                        white(0.012),
                        Edges::all(px(1.0)),
                        white(0.69),
                        BorderStyle::Solid,
                    );
                    // Keep the full width while moving between panes.
                    let mask = state.scroll_clip.filter(|_| !state.entering_pane).map(|pane| {
                        let mut clip = window.content_mask();
                        clip.bounds.origin.y = pane.top();
                        clip.bounds.size.height = pane.size.height;
                        clip
                    });
                    window.with_content_mask(mask, |window| window.paint_quad(ring));
                }
                if state.moving {
                    honeyamp_ui::debug::animate(window, cx, "popup-controls");
                }
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f32, y: f32, width: f32, height: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(width), px(height)))
    }

    #[test]
    fn settings_ring_resizes_with_its_row_and_still_glides_between_fields() {
        let mut state = State::default();
        let pane = rect(0., 0., 600., 300.);
        let first = |height| rect(10., 20., 580., height);
        for (frame, height) in [66., 69., 76., 84., 79., 66.].into_iter().enumerate() {
            state.now = Time(frame as f64 / 60.);
            state.mark(first(height), pane, px(8.), true, Some("volume".into()));
            assert_eq!(state.bounds(), Some(first(height)));
        }

        let next = rect(10., 86., 580., 84.);
        state.mark(next, pane, px(8.), true, Some("gain".into()));
        assert_eq!(state.bounds(), Some(first(66.)));
        state.now = Time(0.13);
        let moving = state.bounds().unwrap();
        assert!(moving.top() > first(66.).top() && moving.top() < next.top());
        state.mark(rect(10., 86., 580., 78.), pane, px(8.), true, Some("gain".into()));
        let resized = state.bounds().unwrap();
        assert_eq!(resized.top(), moving.top());
        assert_eq!(resized.bottom(), moving.bottom() - px(6.));
    }

    #[test]
    fn entering_a_scroll_pane_keeps_the_whole_ring_until_it_clears_the_footer() {
        let mut state = State::default();
        let card = rect(0., 0., 700., 400.);
        let pane = rect(20., 20., 660., 300.);
        let close = rect(610., 331., 65., 39.);
        let details = rect(17., 280., 146., 39.);
        state.mark(close, card, px(11.), false, None);
        assert_eq!(state.bounds(), Some(close));
        state.mark(details, pane, px(11.), true, None);
        assert_eq!(state.bounds(), Some(close));
        assert!(state.entering_pane);
        state.now = Time(0.06);
        let mid = state.bounds().unwrap();
        assert!(mid.left() > details.left() && mid.left() < close.left());
        assert!(mid.bottom() > pane.bottom() && state.entering_pane);
        state.mark(close, card, px(11.), false, None);
        assert_eq!(state.bounds(), Some(mid));
        assert!(!state.entering_pane);
        state.now = Time(0.09);
        let back = state.bounds();
        state.mark(details, pane, px(11.), true, None);
        assert_eq!(state.bounds(), back);
        state.now = Time(1.);
        assert_eq!(state.bounds(), Some(details));
        assert!(!state.entering_pane);
        assert_eq!(state.scroll_clip, Some(pane));
    }

    #[test]
    fn corner_radius_changes_with_the_outline_and_settles_without_motion() {
        let mut state = State::default();
        let card = rect(0., 0., 460., 360.);
        let small = rect(320., 60., 30., 30.);
        let large = rect(230., 268., 160., 44.);
        state.mark(small, card, px(8.), true, None);
        state.bounds();
        state.mark(large, card, px(12.), false, None);
        state.bounds();
        assert_eq!(state.drawn_radius, px(8.));
        state.now = Time(0.055);
        state.bounds();
        assert!(state.drawn_radius > px(8.) && state.drawn_radius < px(12.));
        state.reduced = true;
        state.bounds();
        assert_eq!(state.drawn_radius, px(12.));
    }

    #[test]
    fn moving_between_clipped_rows_keeps_the_ring_visible_during_a_reversal() {
        let mut state = State::default();
        let card = rect(0., 0., 600., 460.);
        let first = rect(20., 100., 550., 64.);
        let second = rect(20., 164., 550., 64.);
        let below = rect(20., 236., 160., 36.);
        state.mark(below, card, px(8.), true, None);
        assert_eq!(state.bounds(), Some(below));
        state.mark(second, second, px(10.), true, None);
        assert_eq!(state.bounds(), Some(below));
        assert!(state.entering_pane);
        state.now = Time(1.);
        assert_eq!(state.bounds(), Some(second));
        assert!(!state.entering_pane);
        state.mark(first, first, px(10.), true, None);
        assert_eq!(state.bounds(), Some(second));
        assert!(state.entering_pane);
        state.now = Time(1.05);
        let mid = state.bounds().unwrap();
        assert!(mid.top() < second.top() && mid.bottom() > first.bottom());
        state.mark(second, second, px(10.), true, None);
        assert_eq!(state.bounds(), Some(mid));
        assert!(state.entering_pane);
        state.now = Time(2.);
        assert_eq!(state.bounds(), Some(second));
        assert!(!state.entering_pane);
        // Scrolling within the same mask must still clip a departing row.
        state.mark(rect(20., 122., 550., 64.), second, px(10.), true, None);
        state.bounds();
        assert!(!state.entering_pane);
    }

    #[test]
    fn a_layout_pass_can_bridge_an_invisible_target_but_never_override_a_measured_one() {
        let motion = PopupMotion::default();
        let card = rect(0., 0., 460., 360.);
        let from = rect(20., 260., 420., 70.);
        let to = rect(20., 288., 170., 38.);
        motion.0.borrow_mut().mark(from, card, px(10.), true, None);
        assert_eq!(motion.0.borrow_mut().bounds(), Some(from));
        motion.0.borrow_mut().target = None;
        motion.keep_target();
        assert_eq!(motion.0.borrow_mut().bounds(), Some(from));
        motion.0.borrow_mut().mark(to, card, px(8.), true, None);
        motion.keep_target();
        assert_eq!(motion.0.borrow_mut().bounds(), Some(from));
        motion.0.borrow_mut().now = Time(0.06);
        let middle = motion.0.borrow_mut().bounds().unwrap();
        assert!(middle.top() > from.top() && middle.top() < to.top());
        // Ordinary scrolling needs no bridge. The hidden outline goes away.
        motion.0.borrow_mut().target = None;
        assert_eq!(motion.0.borrow_mut().bounds(), None);
    }

    #[test]
    fn revealing_hidden_details_preserves_the_footer_origin_and_dismissal_in_flight() {
        let motion = PopupMotion::default();
        let mut state = motion.0.borrow_mut();
        let card = rect(0., 0., 700., 400.);
        let pane = rect(20., 20., 660., 300.);
        let close = rect(610., 331., 65., 39.);
        let hidden = rect(17., 396., 146., 39.);
        state.mark(close, card, px(11.), false, None);
        state.bounds();
        state.following = Some(45.);
        state.mark(hidden, pane, px(11.), true, None);
        assert_eq!(state.bounds(), Some(close));
        assert_eq!(state.target.unwrap().bottom(), pane.bottom());
        state.now = Time(0.03);
        let mid = state.bounds();
        drop(state);
        motion.scroll_by(px(-40.));
        assert_eq!(motion.0.borrow_mut().bounds(), mid);
        let snapshot = motion.snapshot();
        let mut frozen = snapshot.0.borrow_mut();
        frozen.mark(hidden, pane, px(11.), true, None);
        assert_eq!(frozen.bounds(), mid);
        let mut state = motion.0.borrow_mut();
        state.target = None;
        state.mark(hidden, pane, px(11.), true, None);
        assert_eq!(state.bounds(), None, "manually scrolling a row away must still hide its ring");
    }

    #[test]
    fn closing_between_buttons_keeps_the_ring_at_its_last_position() {
        let motion = PopupMotion::default();
        let button = |x, y| Bounds::new(point(px(x), px(y)), size(px(40.), px(20.)));
        let mut state = motion.0.borrow_mut();
        state.target = Some(button(0., 0.));
        state.bounds();
        state.target = Some(button(100., 0.));
        state.bounds();
        state.now = Time(0.06);
        let x = state.bounds().unwrap().left();
        assert!(x > px(0.) && x < px(100.));
        drop(state);
        let closing = motion.snapshot();
        let mut state = closing.0.borrow_mut();
        state.target = Some(button(100., 8.));
        let bounds = state.bounds().unwrap();
        assert_eq!(bounds.left(), x);
        assert_eq!(bounds.top(), px(8.));
        assert!(!state.moving);
    }

    #[test]
    fn closing_mid_disclosure_preserves_the_visible_height() {
        let motion = PopupMotion::default();
        motion.disclosure(false);
        motion.disclosure(true);
        motion.0.borrow_mut().now = Time(0.1);
        let half = motion.disclosure(true);
        assert!(half > 0. && half < 1.);
        let last = motion.snapshot();
        motion.0.borrow_mut().now = Time(0.4);
        assert_eq!(motion.disclosure(true), 1.);
        assert_eq!(last.disclosure(true), half);
        assert_eq!(last.disclosure(false), half);
    }

    #[test]
    fn closing_a_popup_retains_the_first_frames_and_can_reverse() {
        let motion = PopupMotion::default();
        assert_eq!(motion.visibility("dialog", true), 1.);
        assert_eq!(motion.visibility("dialog", false), 1.);
        motion.0.borrow_mut().now = Time(1. / 30.);
        let mid = motion.visibility("dialog", false);
        assert!(mid > 0.65 && mid < 0.8);
        assert_eq!(motion.visibility("dialog", true), mid);
        motion.0.borrow_mut().now = Time(0.25);
        assert_eq!(motion.visibility("dialog", true), 1.);
        motion.0.borrow_mut().reduced = true;
        assert_eq!(motion.visibility("dialog", false), 0.);
    }

    #[test]
    fn ring_tracks_the_popup_until_it_stops_then_glides_between_fields() {
        let motion = PopupMotion::default();
        for y in [9., 5., 2., 0.] {
            motion.align_while_sliding(y > 0.);
            let mut state = motion.0.borrow_mut();
            state.target = Some(Bounds::new(point(px(0.), px(y)), size(px(80.), px(20.))));
            assert_eq!(state.bounds(), state.target);
        }
        motion.align_while_sliding(false);
        let mut state = motion.0.borrow_mut();
        state.target.as_mut().unwrap().origin.y = px(40.);
        assert_eq!(state.bounds().unwrap().top(), px(0.));
    }

    #[test]
    fn wrapping_reanchors_the_ring_and_highlight_without_cancelling_resize() {
        let motion = PopupMotion::default();
        let target = |y| Some(Bounds::new(point(px(10.), px(y)), size(px(40.), px(20.))));
        motion.0.borrow_mut().target = target(0.);
        motion.0.borrow_mut().bounds();
        motion.value("option", false);
        motion.dimension("control".into(), 24.);
        motion.jump();
        motion.0.borrow_mut().target = target(90.);
        assert_eq!(motion.0.borrow_mut().bounds(), target(90.));
        assert_eq!(motion.value("option", true), 1.);
        assert_eq!(motion.dimension("control".into(), 60.), 24.);
    }

    #[test]
    fn scrolling_carries_the_cursor_without_snapping_to_the_new_row() {
        let motion = PopupMotion::default();
        let target = |y| Some(Bounds::new(point(px(10.), px(y)), size(px(80.), px(24.))));
        motion.0.borrow_mut().target = target(40.);
        motion.0.borrow_mut().bounds();
        motion.scroll_by(px(-10.));
        let mut state = motion.0.borrow_mut();
        state.target = target(70.);
        assert_eq!(state.bounds(), target(30.));
        state.now = Time(0.02);
        let y = state.bounds().unwrap().top();
        assert!(y > px(30.) && y < px(70.));
    }

    #[test]
    fn scrolling_one_row_per_repeat_does_not_push_the_ring_back_up() {
        let motion = PopupMotion::default();
        let pitch = 67.;
        let (_, stiffness) = Spring::list_follow(pitch, 492.);
        let mut scroll = Spring::rest(0.);
        let mut previous = 0.;
        let mut y = 0.;
        for frame in 0..80 {
            let now = Time(f64::from(frame) / 60.);
            let row = (frame / 3) as f32 * pitch;
            if frame % 3 == 0 {
                scroll.retarget(now, row, stiffness);
                motion.follow_at(stiffness);
            }
            let at = scroll.value(now);
            motion.scroll_by(px(previous - at));
            let mut state = motion.0.borrow_mut();
            state.now = now;
            state.target = Some(Bounds::new(point(px(0.), px(240. + row - at)), size(px(420.), px(63.))));
            let current = f32::from(state.bounds().unwrap().top());
            assert!((current - 240.).abs() < 0.5, "frame {frame}: {current}, previous {y}");
            previous = at;
            y = current;
        }
    }

    #[test]
    fn held_cursor_interpolates_and_keeps_up_with_repeats() {
        let mut state = State::default();
        for i in 0..24 {
            let y = i as f32 * 30.;
            state.target = Some(Bounds::new(point(px(0.), px(y)), size(px(30.), px(30.))));
            state.following = Some(112.);
            let start = state.bounds().unwrap().top();
            state.now = state.now.after(0.016);
            let mid = state.bounds().unwrap().top();
            if i > 0 {
                assert!(start < mid && mid < px(y));
            }
            state.now = state.now.after(0.017);
            assert!((state.bounds().unwrap().top() - px(y)).abs() < px(5.));
        }
    }

    #[test]
    fn retargeting_does_not_jump_and_reduced_motion_snaps() {
        let mut state = State::default();
        let target = |y| Some(Bounds::new(point(px(10.0), px(y)), size(px(50.0), px(20.0))));
        state.target = target(0.0);
        assert_eq!(state.bounds(), state.target);
        state.target = target(100.0);
        assert_eq!(state.bounds(), target(0.0));
        state.now = Time(0.06);
        let mid = state.bounds();
        assert!(mid.unwrap().top() > px(0.0) && mid.unwrap().top() < px(100.0));
        state.target = target(30.0);
        assert_eq!(state.bounds(), mid);
        state.reduced = true;
        assert_eq!(state.bounds(), state.target);
        state.target = None;
        assert!(state.bounds().is_none());
    }

    #[test]
    fn disclosure_reverses_at_the_current_height_and_respects_reduced_motion() {
        let popup = PopupMotion::default();
        assert_eq!(popup.disclosure(false), 0.);
        assert_eq!(popup.disclosure(true), 0.);
        popup.0.borrow_mut().now = Time(0.11);
        let half = popup.disclosure(true);
        assert!((half - 0.5).abs() < 0.001);
        assert_eq!(popup.disclosure(false), half);
        popup.0.borrow_mut().now = Time(0.22);
        assert!(popup.disclosure(false) < half);
        popup.0.borrow_mut().reduced = true;
        assert_eq!(popup.disclosure(true), 1.);
        assert_eq!(popup.disclosure(false), 0.);
    }

    #[test]
    fn reversing_a_switch_keeps_its_in_flight_value() {
        let mut state = State::default();
        assert_eq!(state.value("switch".into(), false), 0.0);
        state.value("switch".into(), true);
        state.now = Time(0.06);
        let mid = state.value("switch".into(), true);
        assert!(mid > 0.0 && mid < 1.0);
        assert_eq!(state.value("switch".into(), false), mid);
        state.now = Time(1.0);
        assert_eq!(state.value("switch".into(), false), 0.0);
    }
}
