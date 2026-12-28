//! One clock for everything that moves.
//!
//! GPUI's `with_animation` hands its value to a single element, so anything that moves
//! its neighbours (a panel growing under a grid row, a list scrolling to its current
//! line) is interpolated by the views themselves. They all read the same [`Clock`]:
//! a virtual time that can run slower than real time for reviewing animations, and
//! that knows whether motion should be reduced.
//!
//! A view samples the clock once per frame, evaluates its [`Tween`]s and [`Spring`]s at
//! that moment, and asks for another frame only while one of them is still running.
//! Nothing here owns a timer: an idle window draws nothing.

use std::{cell::Cell, rc::Rc, time::Instant};

use gpui::{App, Bounds, Canvas, Context, Global, Pixels, Styled, Window, canvas, point, px, size};

/// Start an entrance after the new window's first frame. GPUI draws offscreen
/// during creation and runs the first callback before presenting the window.
/// The view can already accept input while the renderer warms up.
pub fn after_first_frame<V: 'static>(
    window: &mut Window,
    cx: &Context<V>,
    start: impl FnOnce(&mut V, &mut Context<V>) + 'static,
) {
    cx.on_next_frame(window, move |_, window, cx| {
        cx.on_next_frame(window, move |view, _, cx| start(view, cx));
    });
}

/// A moment on the animation clock, in seconds since the clock was created.
#[derive(Clone, Copy, Debug, Default, PartialEq, PartialOrd)]
pub struct Time(pub f64);

impl Time {
    /// Seconds from `earlier` to this moment; zero if `earlier` is in the future.
    pub fn since(self, earlier: Time) -> f32 {
        (self.0 - earlier.0).max(0.0) as f32
    }

    /// The moment `seconds` after this one.
    pub fn after(self, seconds: f32) -> Time {
        Time(self.0 + f64::from(seconds))
    }

    /// The later of this moment and `other`.
    pub fn max_with(self, other: Time) -> Time {
        if other.0 > self.0 { other } else { self }
    }
}

/// The shape of a transition.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Easing {
    /// Constant speed.
    Linear,
    /// Fast start, gentle stop.
    OutCubic,
    /// Very fast start and a long, soft landing: the default for things that open.
    OutQuint,
    /// Gentle start and stop, for cross-fades.
    InOutCubic,
    /// Cubic Hermite curve with a given initial slope and zero final speed.
    ToRest {
        /// Initial slope relative to the transition's average speed.
        initial_slope: f32,
    },
    /// Overshoots its target a little before settling, for small things that pop in.
    OutBack,
}

impl Easing {
    /// Maps linear progress in `0..=1` to eased progress.
    pub fn apply(self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        match self {
            Easing::Linear => t,
            Easing::OutCubic => 1.0 - (1.0 - t).powi(3),
            Easing::OutQuint => 1.0 - (1.0 - t).powi(5),
            Easing::InOutCubic => {
                if t < 0.5 {
                    4.0 * t * t * t
                } else {
                    1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
                }
            }
            Easing::ToRest { initial_slope } => {
                t * t * (3.0 - 2.0 * t) + initial_slope.clamp(0.0, 3.0) * t * (1.0 - t).powi(2)
            }
            Easing::OutBack => {
                const OVERSHOOT: f32 = 1.4;
                let u = t - 1.0;
                1.0 + (OVERSHOOT + 1.0) * u * u * u + OVERSHOOT * u * u
            }
        }
    }
}

/// How long a transition takes and how it is shaped.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Motion {
    /// Duration in seconds at normal speed.
    pub seconds: f32,
    /// The curve.
    pub easing: Easing,
    /// Whether the transition moves or resizes things. Such transitions become
    /// instant when motion is reduced; plain fades stay.
    pub moves: bool,
}

impl Motion {
    /// The inline album panel opening or closing.
    pub const PANEL: Motion = Motion { seconds: 0.36, easing: Easing::OutQuint, moves: true };
    /// A header alone opens quickly. A screenful of songs gets the full glide.
    pub(crate) fn playlist_open(tracks: usize) -> Motion {
        let seconds = lerp(0.14, 0.44, tracks.min(12) as f32 / 12.0);
        Motion { seconds, easing: Easing::ToRest { initial_slope: 1.8 }, moves: true }
    }

    /// The room of a side panel opening or closing: a gentle start and a soft stop,
    /// so that the content beside it eases over instead of jumping.
    pub const SIDEBAR: Motion = Motion { seconds: 0.24, easing: Easing::InOutCubic, moves: true };
    /// A side panel itself fading in or out over its room.
    pub const SIDEBAR_FADE: Motion = Motion { seconds: 0.2, easing: Easing::InOutCubic, moves: false };
    /// The cells of the grid gliding to their places after the column count changed.
    pub const REFLOW: Motion = Motion { seconds: 0.32, easing: Easing::OutCubic, moves: true };
    /// Rows changing places in a playlist or queue.
    pub const REORDER: Motion = Motion { seconds: 0.235, ..Motion::REFLOW };
    /// A short fade of content.
    pub const FADE: Motion = Motion { seconds: 0.18, easing: Easing::OutCubic, moves: false };
    /// A cover appearing over its placeholder.
    pub const COVER: Motion = Motion { seconds: 0.24, easing: Easing::OutCubic, moves: false };
    /// The window colours following a new cover.
    pub const TINT: Motion = Motion { seconds: 0.8, easing: Easing::InOutCubic, moves: false };
    /// The playing album's title changes quickly to acknowledge the selection.
    pub const PLAYING_TITLE: Motion = Motion { seconds: 0.12, easing: Easing::InOutCubic, moves: false };
    pub(crate) const PLAYING_ROW: Motion = Motion { seconds: 0.18, ..Self::PLAYING_TITLE };
    /// Colours following a selection: an open group's panel following the album the
    /// cursor is on, the search popup's glow following the selected result. They wait
    /// [`FOLLOW_DELAY`] after each change before they set off.
    pub const PANEL_TINT: Motion = Motion { seconds: 0.55, easing: Easing::InOutCubic, moves: false };
    /// A new cover fading in over the old one when the track changes.
    pub const TRACK_CHANGE: Motion = Motion { seconds: 0.3, easing: Easing::InOutCubic, moves: false };
    /// A lyric line taking or losing the emphasis, and the list following it.
    pub const LYRIC: Motion = Motion { seconds: 0.32, easing: Easing::OutCubic, moves: true };
    /// A quiet message taking its place, such as `No lyrics`: a soft, slow fade.
    pub const NOTE: Motion = Motion { seconds: 0.45, easing: Easing::InOutCubic, moves: false };
    /// A small floating piece (the command line) popping in.
    pub const POP: Motion = Motion { seconds: 0.26, easing: Easing::OutBack, moves: true };
    /// A card covers the view behind it faster than its labels appear.
    /// Start gently so this first layer stays smooth at low frame rates.
    pub const CARD_SHOW: Motion =
        Motion { seconds: 0.175, easing: Easing::ToRest { initial_slope: 0.25 }, moves: false };
    /// Reveal the view behind a card over the last few frames of the fade.
    pub const CARD_HIDE: Motion =
        Motion { seconds: 0.15, easing: Easing::ToRest { initial_slope: 1.15 }, moves: false };
    /// A small overlay appearing quickly with a soft landing.
    pub const POPUP_SHOW: Motion = Motion { seconds: 0.16, easing: Easing::OutCubic, moves: false };
    /// A small overlay giving way to the action behind it.
    pub const POPUP_HIDE: Motion = Motion { seconds: 0.11, easing: Easing::InOutCubic, moves: false };
}

/// Seconds colours that follow a selection ([`Motion::PANEL_TINT`]) wait after it
/// changed: a cursor running over many covers leaves the colours where they are
/// until it stops.
pub const FOLLOW_DELAY: f32 = 0.15;

/// The animation clock, stored as a GPUI global by [`crate::init`].
pub struct Clock {
    anchor: Instant,
    anchor_time: f64,
    time_scale: f32,
    reduce_motion: bool,
}

impl Global for Clock {}

impl Default for Clock {
    fn default() -> Self {
        Self::new()
    }
}

impl Clock {
    /// A clock at normal speed starting now.
    pub fn new() -> Self {
        Self { anchor: Instant::now(), anchor_time: 0.0, time_scale: 1.0, reduce_motion: false }
    }

    /// The clock installed by [`crate::init`].
    pub fn global(cx: &App) -> &Clock {
        cx.global::<Clock>()
    }

    /// The current moment.
    pub fn now(&self) -> Time {
        self.time_at(Instant::now())
    }

    fn time_at(&self, instant: Instant) -> Time {
        let real = instant.saturating_duration_since(self.anchor).as_secs_f64();
        Time(self.anchor_time + real / f64::from(self.time_scale))
    }

    /// How many times slower than real time the clock runs.
    pub fn time_scale(&self) -> f32 {
        self.time_scale
    }

    /// Slows every animation down by `scale` (1 is normal speed, 10 is slow motion).
    /// Running animations continue from where they are.
    pub fn set_time_scale(&mut self, scale: f32) {
        let now = Instant::now();
        self.anchor_time = self.time_at(now).0;
        self.anchor = now;
        self.time_scale = if scale.is_finite() { scale.clamp(0.05, 200.0) } else { 1.0 };
    }

    /// Whether transitions that move things are skipped.
    pub fn reduce_motion(&self) -> bool {
        self.reduce_motion
    }

    /// Makes transitions that move things instant. Fades are kept.
    pub fn set_reduce_motion(&mut self, reduce: bool) {
        self.reduce_motion = reduce;
    }

    /// Starts a transition from `from` to `to` now.
    pub fn tween(&self, from: f32, to: f32, motion: Motion) -> Tween {
        // A renderer may have sampled this frame's time before calling us.
        // An immediate change must already be visible at that timestamp.
        if self.reduce_motion && motion.moves {
            return Tween::fixed(to);
        }
        self.tween_at(self.now(), from, to, motion)
    }

    /// Starts a transition at a given moment, which may lie in the future (a delay).
    pub fn tween_at(&self, start: Time, from: f32, to: f32, motion: Motion) -> Tween {
        let seconds = if self.reduce_motion && motion.moves { 0.0 } else { motion.seconds };
        Tween { from, to, start, seconds, easing: motion.easing }
    }

    /// Sends a spring to a new target, keeping its current speed. With reduced motion
    /// the spring jumps there.
    pub fn spring_to(&self, spring: &mut Spring, target: f32, stiffness: f32) {
        self.spring_to_at(self.now(), spring, target, stiffness);
    }

    /// Sends a spring to a new target at a given moment, as [`Clock::spring_to`].
    pub fn spring_to_at(&self, now: Time, spring: &mut Spring, target: f32, stiffness: f32) {
        if self.reduce_motion {
            spring.snap(target);
        } else {
            spring.retarget(now, target, stiffness);
        }
    }
}

/// Spend most of the opening on the first screen of tracks. The remaining
/// rows accelerate into place below the viewport, with no change in speed
/// at the join and no jump if the user reverses the animation.
pub(crate) fn playlist_progress(progress: f32, growth: f32, viewport: f32) -> f32 {
    if growth <= viewport || viewport <= 0.0 {
        return progress;
    }
    let visible = (1.25 * viewport / growth).min(1.0);
    let tail = Easing::InOutCubic.apply((progress - 0.8) * 5.0);
    lerp(tail, progress, visible)
}

/// The current moment of the global clock.
pub fn now(cx: &App) -> Time {
    Clock::global(cx).now()
}

/// A value moving from one number to another over a fixed time.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tween {
    from: f32,
    to: f32,
    start: Time,
    seconds: f32,
    easing: Easing,
}

impl Tween {
    /// A tween that rests at `value`.
    pub fn fixed(value: f32) -> Self {
        Self { from: value, to: value, start: Time(0.0), seconds: 0.0, easing: Easing::Linear }
    }

    /// Fade in a new window once the renderer has drawn its contents.
    pub fn window_fade<V: 'static>(
        window: &mut Window,
        cx: &Context<V>,
        motion: Motion,
        opacity: fn(&mut V) -> &mut Self,
    ) -> Self {
        // At zero the first draw can skip work until the fade is well underway.
        // Keep it nonzero but below half a step in an 8-bit channel.
        let warm = Self::fixed(1.0 / 1024.0);
        after_first_frame(window, cx, move |view, cx| {
            let fade = opacity(view);
            // Closing or reopening the window already replaced the initial tween.
            if *fade == warm {
                *fade = Clock::global(cx).tween(0.0, 1.0, motion);
                cx.notify();
            }
        });
        warm
    }

    /// Reveal a replacement view without pulsing on rapid switches or key repeat.
    pub fn reveal_view(&mut self, clock: &Clock, now: Time) {
        if clock.reduce_motion() {
            *self = Self::fixed(1.0);
        } else if self.done(now) {
            *self = clock.tween_at(now, 0.82, 1.0, Motion { seconds: 0.14, ..Motion::FADE });
        }
    }

    /// Linear progress in `0..=1`.
    pub fn progress(&self, now: Time) -> f32 {
        if self.seconds <= 0.0 {
            return if now >= self.start { 1.0 } else { 0.0 };
        }
        (now.since(self.start) / self.seconds).clamp(0.0, 1.0)
    }

    /// The value at `now`.
    pub fn value(&self, now: Time) -> f32 {
        let progress = self.progress(now);
        if progress >= 1.0 {
            return self.to;
        }
        self.from + (self.to - self.from) * self.easing.apply(progress)
    }

    /// Whether the tween has arrived.
    pub fn done(&self, now: Time) -> bool {
        self.progress(now) >= 1.0
    }

    /// Where the tween ends.
    pub fn target(&self) -> f32 {
        self.to
    }

    /// When the tween arrives.
    pub fn end(&self) -> Time {
        self.start.after(self.seconds)
    }
}

/// Horizontal feedback shared by views that can follow a swipe.
pub struct SwipeFeedback {
    bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    offset: Tween,
    max_offset: f32,
    settle: Motion,
}

impl Default for SwipeFeedback {
    fn default() -> Self {
        Self {
            bounds: Rc::default(),
            offset: Tween::fixed(0.0),
            max_offset: 16.0,
            settle: Motion { seconds: 0.17, easing: Easing::OutCubic, moves: true },
        }
    }
}

impl SwipeFeedback {
    /// Full views have room for more travel and ease into the return after release.
    pub fn content(max_offset: f32) -> Self {
        Self {
            max_offset,
            settle: Motion { seconds: 0.22, easing: Easing::ToRest { initial_slope: 0.6 }, moves: true },
            ..Self::default()
        }
    }

    /// The last visible region used by the gesture monitor.
    pub fn bounds(&self) -> Rc<Cell<Option<Bounds<Pixels>>>> {
        self.bounds.clone()
    }

    /// Measures the stationary region in prepaint, without making a hitbox.
    pub fn measure(&self) -> Canvas<()> {
        let region = self.bounds();
        canvas(move |bounds, window, _| region.set(Self::visible_bounds(bounds, window)), |_, (), _, _| {}).absolute()
    }

    pub(crate) fn record_bounds(&self, bounds: Bounds<Pixels>, window: &Window) {
        self.bounds.set(Self::visible_bounds(bounds, window));
    }

    fn visible_bounds(bounds: Bounds<Pixels>, window: &Window) -> Option<Bounds<Pixels>> {
        let clip = window.content_mask().bounds;
        let origin = point(bounds.left().max(clip.left()), bounds.top().max(clip.top()));
        let width = bounds.right().min(clip.right()) - origin.x;
        let height = bounds.bottom().min(clip.bottom()) - origin.y;
        (width > px(0.0) && height > px(0.0)).then(|| Bounds::new(origin, size(width, height)))
    }

    /// Forget a surface when its content leaves the window.
    pub fn clear(&mut self) {
        self.bounds.set(None);
        self.offset = Tween::fixed(0.0);
    }

    /// Follow the drag or settle at the origin on release.
    pub fn set_progress(&mut self, progress: Option<f32>, clock: &Clock) -> bool {
        let previous = self.offset;
        if clock.reduce_motion() || self.bounds.get().is_none() {
            self.offset = Tween::fixed(0.0);
        } else if let Some(progress) = progress {
            let progress = if progress.is_finite() { progress.clamp(-1.0, 1.0) } else { 0.0 };
            self.offset = Tween::fixed(progress * self.max_offset);
        } else if self.offset.target() != 0.0 {
            self.offset = clock.tween(self.offset.target(), 0.0, self.settle);
        }
        self.offset != previous
    }

    /// Current horizontal displacement and whether another frame is needed.
    pub fn sample(&mut self, now: Time, clock: &Clock) -> (Pixels, bool) {
        if clock.reduce_motion() {
            self.offset = Tween::fixed(0.0);
        }
        (px(self.offset.value(now)), !self.offset.done(now))
    }
}

// Callers identify neighbours by track, since a disc heading can add a row.
// Return the stiffness so the list can follow on the same curve.
pub(crate) fn follow_track(highlight: &mut Spring, target: f32, now: Time, clock: &Clock) -> f32 {
    let stiffness = if highlight.settled(now) { Spring::RING } else { 60.0 };
    clock.spring_to_at(now, highlight, target, stiffness);
    stiffness
}

/// A critically damped spring: it approaches its target without overshooting, and can
/// be given a new target at any moment without a jump in speed. Used for scrolling
/// and for things that follow the keyboard, where targets change mid-flight.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spring {
    target: f32,
    /// Offset from the target at `start`.
    offset: f32,
    /// Combined speed term at `start`.
    slope: f32,
    stiffness: f32,
    start: Time,
}

impl Spring {
    /// Spare space and scroll stiffness for a list with a repeating down or up key.
    pub fn list_follow(pitch: f32, travel: f32) -> (f32, f32) {
        // A critically damped spring trails steady input by about 2 / stiffness
        // seconds, plus half a key interval. Budget 14 ms per step for 16 ms repeat.
        let margin = (3.5 * pitch).min(travel.max(0.) * 0.5);
        let lag_rows = (margin / pitch - 0.5).max(0.5);
        (margin, 2.0 / (0.014 * lag_rows))
    }

    /// Stiffness for scrolling a list or a grid to a new place (settles in about 0.3 s).
    pub const SCROLL: f32 = 20.0;
    /// Stiffness for the selection ring (settles in about 0.2 s).
    pub const RING: f32 = 30.0;

    /// A spring at rest at `value`.
    pub fn rest(value: f32) -> Self {
        Self { target: value, offset: 0.0, slope: 0.0, stiffness: Self::SCROLL, start: Time(0.0) }
    }

    /// The position at `now`.
    pub fn value(&self, now: Time) -> f32 {
        let t = now.since(self.start);
        self.target + (self.offset + self.slope * t) * (-self.stiffness * t).exp()
    }

    /// The speed at `now`, in units per second.
    pub fn velocity(&self, now: Time) -> f32 {
        let t = now.since(self.start);
        (self.slope - self.stiffness * (self.offset + self.slope * t)) * (-self.stiffness * t).exp()
    }

    /// Where the spring is heading.
    pub fn target(&self) -> f32 {
        self.target
    }

    /// Whether the spring has come to rest (within a third of a unit).
    pub fn settled(&self, now: Time) -> bool {
        (self.value(now) - self.target).abs() < 0.3 && self.velocity(now).abs() < 8.0
    }

    /// Puts a spring that has come to rest exactly on its target, so that later
    /// frames do not drift by the fraction of a pixel it had left. Returns whether
    /// the spring is still moving. Call it once per frame.
    pub fn settle(&mut self, now: Time) -> bool {
        if !self.settled(now) {
            return true;
        }
        if self.offset != 0.0 || self.slope != 0.0 {
            self.snap(self.target);
        }
        false
    }

    /// Moves the spring to `value` at once.
    pub fn snap(&mut self, value: f32) {
        *self = Self { stiffness: self.stiffness, ..Self::rest(value) };
    }

    /// Shifts position and target together, as when content is inserted above.
    pub fn shift(&mut self, delta: f32) {
        self.target += delta;
    }

    /// Heads for a new target from the current position and speed.
    pub fn retarget(&mut self, now: Time, target: f32, stiffness: f32) {
        let position = self.value(now);
        let velocity = self.velocity(now);
        let offset = position - target;
        *self = Self { target, offset, slope: velocity + stiffness * offset, stiffness, start: now };
    }

    /// Moves the current position by `delta` without touching the target or the
    /// speed: the spring then travels the extra distance. This is how something that
    /// follows a selection is sent after it: displaced back to where it was, it
    /// springs to the new place.
    pub fn displace(&mut self, now: Time, delta: f32, stiffness: f32) {
        let offset = self.value(now) - self.target + delta;
        let velocity = self.velocity(now);
        *self = Self { target: self.target, offset, slope: velocity + stiffness * offset, stiffness, start: now };
    }
}

/// Linear interpolation.
pub fn lerp(from: f32, to: f32, t: f32) -> f32 {
    from + (to - from) * t
}

#[cfg(test)]
mod tests {
    use super::*;

    const MOTION: Motion = Motion { seconds: 0.2, easing: Easing::OutCubic, moves: true };

    #[test]
    fn playlist_opening_crosses_the_first_screen_at_the_same_speed_for_long_lists() {
        for growth in [1200.0, 5_000_000.0] {
            let mut last = 0.0;
            for frame in 0..=100 {
                let t = frame as f32 / 100.0;
                let progress = playlist_progress(t, growth, 600.0);
                assert!(progress >= last);
                if frame <= 80 {
                    assert!((growth * progress - t * 750.0).abs() < 0.01);
                }
                last = progress;
            }
            assert_eq!(last, 1.0);
        }
    }

    #[test]
    fn easings_start_at_zero_and_end_at_one() {
        for easing in [Easing::Linear, Easing::OutCubic, Easing::OutQuint, Easing::InOutCubic, Easing::OutBack] {
            assert!(easing.apply(0.0).abs() < 1e-5, "{easing:?} at 0");
            assert!((easing.apply(1.0) - 1.0).abs() < 1e-5, "{easing:?} at 1");
            assert_eq!(easing.apply(-3.0), easing.apply(0.0));
            assert_eq!(easing.apply(7.0), easing.apply(1.0));
        }
        assert!(Easing::OutCubic.apply(0.5) > 0.5, "ease-out is past the midpoint halfway");
        assert!((Easing::InOutCubic.apply(0.5) - 0.5).abs() < 1e-5);
        assert!(Easing::OutBack.apply(0.7) > 1.0, "ease-out-back overshoots");
    }

    #[test]
    fn tween_runs_from_start_to_end() {
        let clock = Clock::new();
        let start = Time(10.0);
        let tween = clock.tween_at(start, 10.0, 20.0, MOTION);
        assert_eq!(tween.value(start), 10.0);
        assert_eq!(tween.value(Time(5.0)), 10.0, "a tween that has not started holds its first value");
        let middle = tween.value(start.after(0.1));
        assert!(middle > 15.0 && middle < 20.0, "{middle}");
        assert_eq!(tween.value(start.after(0.2)), 20.0);
        assert!(!tween.done(start.after(0.19)));
        assert!(tween.done(start.after(1.0)));
        assert_eq!(tween.target(), 20.0);
    }

    #[test]
    fn switching_views_during_a_reveal_keeps_its_brightness_and_deadline() {
        let mut clock = Clock::new();
        let start = Time(1.0);
        let mut shown = Tween::fixed(1.0);
        shown.reveal_view(&clock, start);
        assert!(shown.value(start) < 1.0);
        let first = shown;
        shown.reveal_view(&clock, start.after(0.07));
        assert_eq!(shown, first);
        assert!(shown.done(start.after(0.15)));
        clock.set_reduce_motion(true);
        shown.reveal_view(&clock, start.after(0.2));
        assert_eq!(shown, Tween::fixed(1.0));
    }

    #[test]
    fn fixed_tween_is_done() {
        let tween = Tween::fixed(3.0);
        assert!(tween.done(Time(0.0)));
        assert_eq!(tween.value(Time(100.0)), 3.0);
    }

    #[test]
    fn swipe_settles_once_and_a_new_drag_takes_over() {
        let mut clock = Clock::new();
        let mut swipe = SwipeFeedback::default();
        let bounds = swipe.bounds();
        bounds.set(Some(Bounds::new(point(px(10.0), px(20.0)), size(px(100.0), px(100.0)))));

        assert!(swipe.set_progress(Some(-2.0), &clock));
        assert_eq!(swipe.sample(clock.now(), &clock), (px(-16.0), false));
        assert!(swipe.set_progress(None, &clock));
        let return_home = swipe.offset;
        assert!(!swipe.set_progress(None, &clock));
        assert_eq!(swipe.offset, return_home);
        assert_eq!(swipe.sample(return_home.end().after(0.01), &clock), (px(0.0), false));

        assert!(swipe.set_progress(Some(0.5), &clock));
        assert_eq!(swipe.sample(clock.now(), &clock), (px(8.0), false));
        clock.set_reduce_motion(true);
        assert_eq!(swipe.sample(clock.now(), &clock), (px(0.0), false));
        clock.set_reduce_motion(false);
        assert_eq!(swipe.sample(clock.now(), &clock), (px(0.0), false));
        assert!(Rc::ptr_eq(&bounds, &swipe.bounds()));
    }

    #[test]
    fn content_swipe_returns_smoothly_from_the_last_drag_position() {
        let clock = Clock::new();
        let mut swipe = SwipeFeedback::content(56.0);
        swipe.bounds.set(Some(Bounds::new(point(px(0.0), px(0.0)), size(px(500.0), px(500.0)))));

        assert!(swipe.set_progress(Some(-0.75), &clock));
        assert_eq!(swipe.sample(clock.now(), &clock), (px(-42.0), false));
        assert!(swipe.set_progress(Some(-0.5), &clock));
        assert!(swipe.set_progress(None, &clock));
        let start = swipe.offset.start;
        assert_eq!(swipe.sample(start, &clock), (px(-28.0), true));
        let (early, moving) = swipe.sample(start.after(0.02), &clock);
        assert!(moving && early > px(-28.0) && early < px(-25.0));
        assert_eq!(swipe.sample(swipe.offset.end().after(0.001), &clock), (px(0.0), false));
    }

    #[test]
    fn a_reduced_move_started_during_render_is_final_on_that_frame() {
        let mut clock = Clock::new();
        clock.set_reduce_motion(true);
        // Rendering can read the frame's timestamp before constructing the tween.
        let frame = Time(0.0);
        let immediate = clock.tween(0.65, 1.0, Motion::REFLOW);
        assert_eq!(immediate.value(frame), 1.0);
        assert!(immediate.done(frame));

        let delayed = clock.tween_at(frame.after(0.1), 0.65, 1.0, Motion::REFLOW);
        assert_eq!(delayed.value(frame), 0.65);
        assert!(!delayed.done(frame));
        assert_eq!(delayed.value(frame.after(0.1)), 1.0);
    }

    #[test]
    fn reduced_motion_skips_moves_but_keeps_fades() {
        let mut clock = Clock::new();
        clock.set_reduce_motion(true);
        let start = Time(1.0);
        let moving = clock.tween_at(start, 0.0, 100.0, MOTION);
        assert_eq!(moving.value(start), 100.0);
        assert!(moving.done(start));
        let fade = clock.tween_at(start, 0.0, 1.0, Motion::FADE);
        assert!(!fade.done(start.after(0.01)));

        let mut spring = Spring::rest(0.0);
        clock.spring_to(&mut spring, 50.0, Spring::SCROLL);
        assert_eq!(spring.value(Time(0.0)), 50.0);
    }

    #[test]
    fn time_scale_slows_the_clock_without_a_jump() {
        let mut clock = Clock::new();
        let real = clock.anchor + std::time::Duration::from_secs(2);
        assert!((clock.time_at(real).0 - 2.0).abs() < 1e-9);
        clock.set_time_scale(10.0);
        let before = clock.now().0;
        let later = clock.anchor + std::time::Duration::from_secs(10);
        let advanced = clock.time_at(later).0 - before;
        assert!((advanced - 1.0).abs() < 0.01, "ten real seconds are one clock second: {advanced}");
        clock.set_time_scale(f32::NAN);
        assert_eq!(clock.time_scale(), 1.0);
    }

    #[test]
    fn spring_reaches_its_target_without_overshoot() {
        let mut spring = Spring::rest(0.0);
        let start = Time(1.0);
        spring.retarget(start, 100.0, Spring::SCROLL);
        assert!((spring.value(start)).abs() < 1e-4);
        let mut previous = 0.0;
        for step in 1..=100 {
            let value = spring.value(start.after(step as f32 * 0.01));
            assert!(value >= previous - 1e-3 && value <= 100.0 + 1e-3, "monotonic, no overshoot: {value}");
            previous = value;
        }
        assert!(!spring.settled(start.after(0.05)));
        assert!(spring.settled(start.after(1.0)));
        assert_eq!(spring.target(), 100.0);
    }

    #[test]
    fn spring_keeps_its_speed_when_retargeted() {
        let mut spring = Spring::rest(0.0);
        spring.retarget(Time(0.0), 100.0, Spring::SCROLL);
        let now = Time(0.05);
        let (position, velocity) = (spring.value(now), spring.velocity(now));
        assert!(velocity > 0.0);
        spring.retarget(now, 300.0, Spring::SCROLL);
        assert!((spring.value(now) - position).abs() < 1e-3);
        assert!((spring.velocity(now) - velocity).abs() < 1e-2);
    }

    #[test]
    fn displaced_spring_returns_to_its_target() {
        let mut spring = Spring::rest(0.0);
        let now = Time(2.0);
        spring.displace(now, -80.0, Spring::RING);
        assert!((spring.value(now) + 80.0).abs() < 1e-3);
        assert_eq!(spring.target(), 0.0);
        assert!(spring.value(now.after(0.05)) > -80.0);
        assert!(spring.settled(now.after(1.0)));
    }

    #[test]
    fn settled_spring_lands_exactly_on_its_target() {
        let mut spring = Spring::rest(0.0);
        spring.retarget(Time(0.0), 100.0, Spring::SCROLL);
        assert!(spring.settle(Time(0.05)), "still moving early on");
        let late = Time(0.6);
        assert!(spring.settled(late));
        assert_ne!(spring.value(late), 100.0, "an unsettled spring keeps a residue");
        assert!(!spring.settle(late));
        assert_eq!(spring.value(late), 100.0);
        assert_eq!(spring.value(Time(50.0)), 100.0, "and stays there");
    }

    #[test]
    fn spring_shift_moves_position_and_target() {
        let mut spring = Spring::rest(10.0);
        spring.shift(5.0);
        assert_eq!(spring.value(Time(3.0)), 15.0);
        assert_eq!(spring.target(), 15.0);
    }
}
