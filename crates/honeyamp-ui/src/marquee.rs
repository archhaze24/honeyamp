//! A line of text that scrolls when it does not fit and is being looked at.
//!
//! A text that does not fit is cut off with an ellipsis and stays so, until it is looked
//! at: the pointer rests on it for [`HOVER_INTENT`] seconds (a pointer on its way
//! elsewhere sets nothing moving), or the keyboard cursor is on the item that holds it
//! (the caller says so). Then the ellipsis fades out and the hidden letters fade in; the
//! text rests, glides until its end is in view, rests there a little, and returns to the
//! start quickly, over and over: most of the time it reads from the start. When it is no
//! longer looked at, it glides back to its start from wherever it is, and the ellipsis
//! fades in again.
//!
//! The glide breathes: it starts softly, is a little faster in the middle (at most
//! [`SWELL`] times its speed near the ends) and slows before it stops. The pace grows
//! gently with the distance ([`glide_time`]): a text a little too long for its place
//! drifts over in a moment instead of crawling, and a very long one takes longer but
//! not ages, faster on its way.
//!
//! The moving text is painted by the line itself, not laid out as an element: layout
//! snaps every box to whole device pixels, and a text that moves a fraction of a pixel
//! a frame (a glide is some 40 logical pixels a second, a quarter of a pixel a frame on
//! a 180 Hz display) would then step on irregular frames. GPUI places glyphs on quarter
//! pixels when they are painted at a fractional position, so the position is left
//! fractional and the steps stay even. Its frames come at every refresh of the display
//! ([`crate::power::Pace::Marquee`]): only titles under the pointer or keyboard cursor move.
//!
//! A text that fits stays put and costs nothing but its shaping: frames are asked for
//! only while the text moves, and the pauses are timers. With reduced motion, and in the
//! saver tier, the text is cut off with an ellipsis whatever is looked at.

use std::{
    cell::{Cell, OnceCell, RefCell},
    f32::consts::{PI, TAU},
    rc::Rc,
};

use gpui::{
    AnyElement, App, Bounds, ContentMask, Context, DispatchPhase, ElementId, Entity, Hitbox, HitboxBehavior,
    IntoElement, MouseExitEvent, MouseMoveEvent, Pixels, ShapedLine, SharedString, Task, TextAlign, Window, canvas,
    div, point, prelude::*, px,
};

use crate::motion::{Clock, Easing, Motion, Time, Tween};

/// Seconds the text rests at its start, where it is read, and at its end.
const REST_START: f32 = 3.0;
const REST_END: f32 = 1.2;
/// Seconds the pointer must rest on a text before it counts as looking at it: the
/// time the queue takes to count a pointer as attention.
pub const HOVER_INTENT: f32 = 0.3;
/// Seconds a text a pointer looks at rests at its start before it first moves, from
/// the moment it counts: short, as the one who rests the pointer on a title wants to
/// read it. Under the keyboard cursor it rests [`REST_START`], as it always has: the
/// cursor passes by key presses, and each stop on the way would start moving.
const HOVER_LEAD: f32 = 0.7;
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
const STEP: f32 = 1.0 / STEPS as f32;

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

/// Speed and accumulated distance at each grid point depend only on the glide's duration.
struct Glide {
    total: f32,
    speed: [f32; STEPS + 1],
    covered: [f32; STEPS + 1],
}

/// The trapezoid up to `part` of one interval. Interpolate even for a full interval
/// to preserve the rounding of the original sum.
fn trapezoid(left: f32, right: f32, part: f32) -> f32 {
    let end = left + (right - left) * part;
    (left + end) / 2.0 * STEP * part
}

impl Glide {
    fn new(total: f32) -> Self {
        let ramp = (RAMP / total).min(0.5);
        let mut speed = [0.0; STEPS + 1];
        let mut covered = [0.0; STEPS + 1];
        speed[0] = relative_speed(0.0, ramp);
        for i in 1..=STEPS {
            speed[i] = relative_speed(i as f32 * STEP, ramp);
            covered[i] = covered[i - 1] + trapezoid(speed[i - 1], speed[i], 1.0);
        }
        Self { total, speed, covered }
    }

    fn offset(&self, distance: f32, t: f32) -> f32 {
        let u = (t / self.total).clamp(0.0, 1.0);
        // A power of two makes the grid points and the interval lookup exact.
        const { assert!(STEPS.is_power_of_two()) };
        let i = ((u / STEP) as usize).min(STEPS - 1);
        let part = (u - i as f32 * STEP) / STEP;
        let covered = self.covered[i] + trapezoid(self.speed[i], self.speed[i + 1], part);
        distance * covered / self.covered[STEPS]
    }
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
    label: crate::fades::ChangingLabel,
    /// Where the text is in its cycle is counted from this moment. It may lie in the
    /// future (the text waits for it at its start).
    since: Time,
    /// Only a scrolling title needs a table. Reuse its allocation on resize.
    glide: Cell<Option<Box<Glide>>>,
    /// When the pending timer fires, and the timer.
    wake: Option<(Time, Task<()>)>,
    /// Whether it scrolls.
    active: bool,
    /// When the pointer came onto the text, if it is there.
    hover: Option<Time>,
    /// How far the hidden part is revealed: 0 cut off with an ellipsis, 1 whole (see
    /// [`reveal_looks`]).
    reveal: Tween,
    /// Where the text was in its cycle when the marquee stopped scrolling, and when:
    /// it glides back to its start from there before the ellipsis returns.
    back: (f32, Time),
}

impl MarqueeState {
    /// A marquee at rest, or one that shows its text whole from its first frame.
    fn new(text: SharedString, now: Time, active: bool) -> Self {
        let mut label = crate::fades::ChangingLabel::default();
        label.snap(text);
        Self {
            label,
            since: now,
            glide: Cell::new(None),
            wake: None,
            active,
            hover: None,
            reveal: Tween::fixed(if active { 1.0 } else { 0.0 }),
            back: (0.0, Time(f64::MIN)),
        }
    }

    /// A new text starts its cycle from the beginning.
    fn restart(&mut self, text: SharedString, now: Time, clock: &Clock) {
        self.label.set(text, clock);
        self.since = now;
        self.glide.set(None);
        self.wake = None;
        self.back = (0.0, Time(f64::MIN));
    }

    /// Cut off, nothing looked at: with reduced motion and in the saver tier.
    fn cut_off(&mut self, now: Time) {
        self.glide.set(None);
        self.hover = None;
        self.wake = None;
        self.active = false;
        self.since = now;
        self.back = (0.0, Time(f64::MIN));
        self.reveal = Tween::fixed(0.0);
    }

    /// The text fits: nothing moves, nothing is hidden; if it is looked at by the cursor
    /// and stops fitting, it starts from its beginning and is shown whole.
    fn fits(&mut self, cursor: bool, now: Time) {
        self.glide.set(None);
        self.hover = None;
        self.wake = None;
        self.active = cursor;
        self.since = now;
        self.back = (0.0, Time(f64::MIN));
        self.reveal = Tween::fixed(if cursor { 1.0 } else { 0.0 });
    }

    /// Whether the text is looked at at `now`: the cursor is on it, or the pointer has
    /// rested on it long enough.
    fn looked_at(&self, cursor: bool, now: Time) -> bool {
        cursor || hover_counts(self.hover, now)
    }

    /// The text starts or stops moving at `now`. `cursor` says what looks at it, which
    /// decides how long it rests before it first moves.
    ///
    /// Started, it is revealed, and rests at its start before it moves, once it is back
    /// there from an earlier glide. Stopped, it glides back to its start from where it
    /// is (never jumps), and only then does the ellipsis return.
    fn turn(&mut self, clock: &Clock, now: Time, active: bool, cursor: bool, overflow: f32) {
        let from = self.reveal.value(now);
        let returning = back_offset(self.back.0, now.since(self.back.1));
        if active {
            let base = if returning > 0.0 { self.back.1.after(RETURN).max_with(now) } else { now };
            let lead = if cursor { REST_START } else { HOVER_LEAD };
            self.since = base.after(lead - REST_START);
            self.reveal = clock.tween_at(now, from, 1.0, scaled(REVEAL, 1.0 - from));
        } else {
            // Back to the start first, then the ellipsis returns.
            let offset = if self.active { self.cycle(elapsed(now, self.since), overflow).0 } else { 0.0 };
            self.glide.set(None);
            let offset = offset.max(returning);
            self.back = (offset, now);
            let wait = if offset > 0.5 { RETURN } else { 0.0 };
            self.reveal = clock.tween_at(now.after(wait), from, 0.0, scaled(REVEAL, from));
        }
        self.active = active;
        self.wake = None;
    }

    /// Where the text is at `now`: its offset from the start, and for how long it rests
    /// if it does while looked at.
    fn place(&self, now: Time, active: bool, overflow: f32) -> (f32, Option<f32>) {
        let returning = back_offset(self.back.0, now.since(self.back.1));
        let (cycled, rest) = if active { self.cycle(elapsed(now, self.since), overflow) } else { (0.0, None) };
        (cycled + returning, rest)
    }

    /// Before the cycle begins the text rests at its start. Each pause returns the
    /// time left until the next movement.
    fn cycle(&self, elapsed: f32, overflow: f32) -> (f32, Option<f32>) {
        if elapsed < 0.0 {
            return (0.0, Some(REST_START - elapsed));
        }
        let distance = overflow + END_GAP;
        let travel = glide_time(distance);
        let arrived = REST_START + travel;
        let leaves = arrived + REST_END;
        let period = leaves + RETURN;
        let phase = elapsed.rem_euclid(period);
        if phase < REST_START {
            (0.0, Some(REST_START - phase))
        } else if phase < arrived {
            let mut glide = self.glide.take().unwrap_or_else(|| Box::new(Glide::new(travel)));
            if glide.total != travel {
                *glide = Glide::new(travel);
            }
            let offset = glide.offset(distance, phase - REST_START);
            self.glide.set(Some(glide));
            (offset, None)
        } else if phase < leaves {
            (distance, Some(leaves - phase))
        } else {
            (distance * (1.0 - back(phase - leaves)), None)
        }
    }

    fn revealing(&self, now: Time) -> bool {
        !self.reveal.done(now) || back_offset(self.back.0, now.since(self.back.1)) > 0.0
    }

    fn can_repaint_reveal(&self, cursor: bool, now: Time) -> bool {
        self.looked_at(cursor, now) == self.active && self.revealing(now)
    }

    /// Whether the text is cut off and stays so.
    fn resting(&self, now: Time, active: bool) -> bool {
        !active && self.reveal.value(now) <= 0.0 && !self.revealing(now)
    }
}

/// Seconds from `since` to `now`; negative before it.
fn elapsed(now: Time, since: Time) -> f32 {
    (now.0 - since.0) as f32
}

/// Whether a pointer that came onto the text at `hover` has rested on it long enough.
fn hover_counts(hover: Option<Time>, now: Time) -> bool {
    hover.is_some_and(|since| now.since(since) >= HOVER_INTENT)
}

/// How much longer a pointer that came onto the text at `hover` has to rest on it to
/// count, if it is there and does not count yet.
fn intent_left(hover: Option<Time>, now: Time) -> Option<f32> {
    hover.filter(|_| !hover_counts(hover, now)).map(|since| (HOVER_INTENT - now.since(since)).max(0.0))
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
    match wrapper.truncation_range(text, px(width), ELLIPSIS, gpui::TruncateFrom::End) {
        Some(range) => {
            text[..range.start].trim_end_matches(|c: char| c.is_whitespace() || c.is_ascii_punctuation()).len()
        }
        None => text.len(),
    }
}

/// What a cut-off text ends with.
const ELLIPSIS: &str = "…";

/// A line of text that fills its parent and scrolls when it is wider, while the
/// pointer rests on it. The parent gives it a width and a height (a line's) and the
/// text style; `id` tells it apart from other marquees of the same view.
pub fn marquee(id: impl Into<ElementId>, text: impl Into<SharedString>) -> impl IntoElement {
    marquee_when(id, text, false)
}

/// The whole way from cut off to whole: the ellipsis fading out, then the hidden
/// letters fading in (see [`reveal_looks`]); the same way back.
const REVEAL: Motion = Motion { seconds: 0.36, easing: Easing::Linear, moves: false };

/// A line of text that scrolls when it is wider than its place while the pointer rests
/// on it, or while `cursor` (the keyboard cursor is on the item that holds it: the
/// tile, the queue's album), and is cut off with an ellipsis otherwise.
///
/// There is always one text at full opacity; only its end changes. Looked at, the
/// ellipsis fades out, then the hidden letters fade in, and the text starts its cycle
/// at rest. No longer looked at, the text glides back to its start, the hidden letters
/// fade out, then the ellipsis fades in. A marquee that is not looked at costs what a
/// cut-off text does, and a little for finding out whether the text fits.
pub fn marquee_when(id: impl Into<ElementId>, text: impl Into<SharedString>, cursor: bool) -> impl IntoElement {
    marquee_from(id.into(), text.into(), cursor, Start::Current)
}

/// How long a marquee no longer looked at still moves: back to its start, then the
/// ellipsis returns. Afterwards it looks like a plain cut-off text.
pub const SETTLE_SECONDS: f32 = RETURN + REVEAL.seconds;

/// [`marquee_when`] for a text that has been a plain cut-off text until now (a grid
/// tile, which shows its title plainly while nothing looks at it): when the cursor
/// first comes to it, its ellipsis fades out as if it had been cut off before.
pub fn marquee_from_rest(id: impl Into<ElementId>, text: impl Into<SharedString>, cursor: bool) -> impl IntoElement {
    marquee_from(id.into(), text.into(), cursor, Start::Rest)
}

/// What a marquee draws in a frame.
enum Body {
    /// The text as a plain element, cut off with an ellipsis where it does not fit.
    Still(AnyElement),
    /// A single line already shaped to test whether it fits.
    Fits(Box<ShapedLine>, Pixels),
    Moving(Box<MovingLine>, f32),
    InLayer,
}

/// What a marquee prepares in a frame and paints.
struct Drawn {
    body: Body,
    /// Where the pointer is told from, for a text that does not fit.
    hover: Option<(Hitbox, Entity<MarqueeState>)>,
}

impl Drawn {
    fn paint(self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        if let Some((hitbox, state)) = self.hover {
            track_hover(hitbox, state, window, cx);
        }
        match self.body {
            Body::InLayer => {}
            Body::Still(mut element) => element.paint(window, cx),
            Body::Fits(line, height) => window.with_content_mask(Some(ContentMask { bounds }), |window| {
                line.paint_background(bounds.origin, height, TextAlign::Left, None, window, cx).ok();
                line.paint(bounds.origin, height, TextAlign::Left, None, window, cx).ok();
            }),
            Body::Moving(line, offset) => window.with_content_mask(Some(ContentMask { bounds }), |window| {
                line.paint(bounds, offset, window, cx);
            }),
        }
    }
}

/// Keep one shaped line as letters cross the edges. Reshaping differently
/// coloured runs as the line moves can shift kerning or break ligatures.
struct MovingLine {
    line: ShapedLine,
    size: Pixels,
    height: Pixels,
    color: gpui::Hsla,
    cut: usize,
    hidden: f32,
    dots: Option<ShapedLine>,
}

/// Fade over about one letter, but leave the first and last letters fully
/// readable when the line rests against that edge.
fn edge_alpha(center: f32, clipped: f32, fade: f32) -> f32 {
    let t = (center / fade).clamp(0.0, 1.0);
    1.0 - (clipped / fade).clamp(0.0, 1.0) * (1.0 - t * t * (3.0 - 2.0 * t))
}

fn shape_dots(ellipsis: f32, size: Pixels, window: &Window, run: impl FnOnce() -> gpui::TextRun) -> Option<ShapedLine> {
    (ellipsis > 0.0).then(|| {
        let mut run = run();
        run.color.fade_out(1.0 - ellipsis);
        window.text_system().shape_line(ELLIPSIS.into(), size, &[run], None)
    })
}

impl MovingLine {
    fn paint(&self, bounds: Bounds<Pixels>, offset: f32, window: &mut Window, cx: &mut App) {
        self.paint_end(bounds, offset, self.hidden, self.dots.as_ref(), window, cx);
    }

    fn paint_end(
        &self,
        bounds: Bounds<Pixels>,
        offset: f32,
        hidden: f32,
        dots: Option<&ShapedLine>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let width = f32::from(bounds.size.width);
        let fade = f32::from(self.size).min(width * 0.22).max(1.0);
        let baseline = (self.height - self.line.ascent - self.line.descent) / 2.0 + self.line.ascent;
        let origin = point(bounds.left() - px(offset), bounds.top());
        let right = f32::from(self.line.width) - offset - width;
        let mut glyphs =
            self.line.runs.iter().flat_map(|run| run.glyphs.iter().map(move |glyph| (run.font_id, glyph))).peekable();
        while let Some((font, glyph)) = glyphs.next() {
            let x = f32::from(glyph.position.x) - offset;
            if x < -2.0 * f32::from(self.size) || x > width + f32::from(self.size) {
                continue;
            }
            let end = glyphs.peek().map_or(self.line.width, |(_, next)| next.position.x);
            let center = x + f32::from(end - glyph.position.x) * 0.5;
            let mut color = self.color;
            color.a *= edge_alpha(center, offset, fade) * edge_alpha(width - center, right, fade);
            if glyph.index >= self.cut {
                color.a *= hidden;
            }
            if color.a <= 0.0 {
                continue;
            }
            let at = origin + glyph.position + point(px(0.0), baseline);
            if glyph.is_emoji {
                window.paint_emoji(at, font, glyph.id, self.size).ok();
            } else {
                window.paint_glyph(at, font, glyph.id, self.size, color).ok();
            }
        }
        if let Some(dots) = dots {
            let at = origin + point(self.line.x_for_index(self.cut), px(0.0));
            dots.paint(at, self.height, TextAlign::Left, None, window, cx).ok();
        }
    }
}

/// A text cut off with an ellipsis where it does not fit, as a plain element.
fn still(text: impl IntoElement, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) -> Body {
    let mut element = div().w(bounds.size.width).h(bounds.size.height).truncate().child(text).into_any_element();
    element.prepaint_as_root(bounds.origin, bounds.size.into(), window, cx);
    Body::Still(element)
}

/// Tells the state whether the pointer is on the text, from the hitbox, for the next
/// frame: on every move of the pointer, when it leaves the window, and when the content
/// moves under a pointer that does not (the hitbox then says it at once).
fn track_hover(hitbox: Hitbox, state: Entity<MarqueeState>, window: &mut Window, cx: &mut App) {
    let hovered = |hitbox: &Hitbox, window: &Window, cx: &App| !cx.has_active_drag() && hitbox.is_hovered(window);
    let now = hovered(&hitbox, window, cx);
    if now != state.read(cx).hover.is_some() {
        let state = state.clone();
        window.defer(cx, move |_, cx| set_hover(&state, now, cx));
    }
    let moved = state.clone();
    window.on_mouse_event(move |_: &MouseMoveEvent, phase, window, cx| {
        if phase == DispatchPhase::Bubble {
            set_hover(&moved, hovered(&hitbox, window, cx), cx);
        }
    });
    // The pointer can leave the window without a last move.
    window.on_mouse_event(move |_: &MouseExitEvent, phase, _, cx| {
        if phase == DispatchPhase::Bubble {
            set_hover(&state, false, cx);
        }
    });
}

/// Notes that the pointer came onto the text, or left it, and draws the view again.
fn set_hover(state: &Entity<MarqueeState>, hovered: bool, cx: &mut App) {
    state.update(cx, |state, cx| {
        if state.hover.is_some() != hovered {
            state.hover = hovered.then(|| Clock::global(cx).now());
            cx.notify();
        }
    });
}

fn wake_after(state: &Entity<MarqueeState>, now: Time, seconds: f32, scale: f32, cx: &mut App) {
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

enum Start {
    Current,
    Rest,
    Cell(LiveTitles),
}

// Leave the hitbox in the cell. While the title fades or scrolls,
// give it its own view beside the cached grid. Its clock can then request
// a frame without measuring every visible album or following a faster meter.
#[derive(Clone, Default)]
pub(crate) struct LiveTitles {
    layer: Rc<RefCell<Option<Layer>>>,
    signal: Rc<OnceCell<Entity<()>>>,
}

type DrawAbove = Box<dyn Fn(&mut Window, &mut App)>;

#[derive(Default)]
struct Layer {
    entries: Vec<Placement>,
    reveal_owner: Option<gpui::EntityId>,
    above: Vec<DrawAbove>,
}

struct Placement {
    bounds: Bounds<Pixels>,
    mask: ContentMask<Pixels>,
    view: Entity<Scrolling>,
    reveal: Option<Reveal>,
}

// The grid owns the original truncated label. Revisit the cell when the
// fade or slide home ends, including on an intervening input frame.
struct Reveal {
    offset: f32,
    cursor: bool,
    dots: gpui::TextRun,
}

impl Placement {
    fn paint(&self, first: bool, window: &mut Window, cx: &mut App) -> bool {
        if let Some(reveal) = &self.reveal {
            let view = self.view.read(cx);
            let line = view.line.clone();
            if first {
                line.paint(self.bounds, reveal.offset, window, cx);
            } else {
                let clock = Clock::global(cx);
                let now = clock.now();
                let state = view.state.read(cx);
                if clock.reduce_motion() || crate::power::still(cx) || !state.can_repaint_reveal(reveal.cursor, now) {
                    return false;
                }
                let offset = state.place(now, state.active, view.overflow).0;
                let (ellipsis, hidden) = reveal_looks(state.reveal.value(now));
                let dots = shape_dots(ellipsis, line.size, window, || reveal.dots.clone());
                line.paint_end(self.bounds, offset, hidden, dots.as_ref(), window, cx);
            }
            crate::debug::animate(window, cx, "marquee reveal");
        } else {
            let offset = self.view.update(cx, |scrolling, cx| scrolling.offset(window, cx));
            let line = self.view.read(cx).line.clone();
            line.paint(self.bounds, offset, window, cx);
        }
        true
    }
}

impl LiveTitles {
    pub(crate) fn begin(&self, enabled: bool) {
        *self.layer.borrow_mut() = enabled.then(Layer::default);
    }

    pub(crate) fn title(&self, id: &'static str, text: SharedString, cursor: bool) -> impl IntoElement + use<> {
        marquee_from(id.into(), text, cursor, Start::Cell(self.clone()))
    }

    /// Keep a later shadow or cursor above the scrolling glyphs. Reuse
    /// the draw call while the grid stays cached.
    pub(crate) fn above(&self, draw: impl Fn(&mut Window, &mut App) + 'static) {
        if let Some(layer) = self.layer.borrow_mut().as_mut() {
            layer.above.push(Box::new(draw));
        }
    }

    pub(crate) fn scrolling(&self) -> bool {
        self.layer.borrow().as_ref().is_some_and(|layer| !layer.entries.is_empty())
    }

    // A shadow in the next cell can overlap the preceding title and artist.
    pub(crate) fn masks(&self) -> smallvec::SmallVec<[Bounds<Pixels>; 2]> {
        self.layer
            .borrow()
            .iter()
            .flat_map(|layer| &layer.entries)
            .map(|entry| entry.mask.bounds)
            .filter(|b| b.size.width > px(0.) && b.size.height > px(0.))
            .collect()
    }

    fn paint_titles(&self, first: bool, window: &mut Window, cx: &mut App) -> bool {
        if let Some(layer) = self.layer.borrow().as_ref() {
            for entry in &layer.entries {
                if !window.with_content_mask(Some(entry.mask), |window| entry.paint(first, window, cx)) {
                    return false;
                }
            }
        }
        true
    }

    pub(crate) fn layer(&self) -> impl IntoElement + use<> {
        let titles = self.clone();
        let front = self.clone();
        canvas(
            move |_, window, cx| {
                let mut elements = Vec::new();
                if window.animation_paint_enabled() {
                    return elements;
                }
                if let Some(layer) = titles.layer.borrow().as_ref() {
                    for entry in &layer.entries {
                        let mut view =
                            entry.view.clone().cached(gpui::StyleRefinement::default().size_full()).into_any_element();
                        window.with_content_mask(Some(entry.mask), |window| {
                            view.prepaint_as_root(entry.bounds.origin, entry.bounds.size.into(), window, cx);
                        });
                        elements.push((view, entry.mask));
                    }
                }
                elements
            },
            move |_, elements, window, cx| {
                // Reserve the same draw order while the titles rest. Starting
                // a scroll must not reorder the entire queue and player bar.
                if window.animation_paint_enabled() {
                    let signal = front.signal.get_or_init(|| cx.new(|_| ()));
                    let titles = front.clone();
                    let owner = front.layer.borrow().as_ref().and_then(|layer| layer.reveal_owner);
                    let first = |window: &mut Window, cx: &mut App| {
                        front.paint_titles(true, window, cx);
                    };
                    if let Some(owner) = owner {
                        window.paint_moving_overlay(owner, signal, cx, first, move |window, cx| {
                            titles.paint_titles(false, window, cx)
                        });
                    } else {
                        window.paint_animation_for(Some(signal), cx, first, move |window, cx| {
                            titles.paint_titles(false, window, cx);
                        });
                    }
                }
                for (mut element, mask) in elements {
                    window.with_content_mask(Some(mask), |window| element.paint(window, cx));
                }
                if let Some(layer) = front.layer.borrow().as_ref() {
                    for draw in &layer.above {
                        draw(window, cx);
                    }
                }
            },
        )
        .absolute()
        .size_full()
    }
}

struct Scrolling {
    state: Entity<MarqueeState>,
    line: Rc<MovingLine>,
    overflow: f32,
}

impl Scrolling {
    fn offset(&self, window: &mut Window, cx: &mut App) -> f32 {
        let clock = Clock::global(cx);
        let state = self.state.read(cx);
        let now = clock.now();
        let (offset, rest) = state.place(now, state.active, self.overflow);
        if let Some(seconds) = rest {
            // Waking the keyed state revisits the cell at the end of the pause.
            wake_after(&self.state, now, seconds, clock.time_scale(), cx);
        } else if state.active && !clock.reduce_motion() && !crate::power::still(cx) {
            crate::debug::animate_at(window, cx, "marquee", crate::power::Pace::Marquee);
        }
        offset
    }
}

impl gpui::Render for Scrolling {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let offset = self.offset(window, cx);
        let line = self.line.clone();
        canvas(|_, _, _| (), move |bounds, _, window, cx| line.paint(bounds, offset, window, cx)).size_full()
    }
}

fn marquee_from(id: ElementId, text: SharedString, cursor: bool, start: Start) -> impl IntoElement {
    canvas(
        move |bounds, window, cx| prepare(id, crate::format::label(text), cursor, start, bounds, window, cx),
        |bounds, drawn: Drawn, window, cx| drawn.paint(bounds, window, cx),
    )
    .size_full()
}

/// Builds what a marquee draws in this frame, and asks for what it needs next: frames
/// while the text moves, a timer where it rests.
fn prepare(
    id: ElementId,
    text: SharedString,
    cursor: bool,
    start: Start,
    bounds: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
) -> Drawn {
    let width = f32::from(bounds.size.width);
    // In the saver tier titles do not scroll, as with reduced motion: they end in an
    // ellipsis.
    let (now, reduce, scale) = {
        let clock = Clock::global(cx);
        (clock.now(), clock.reduce_motion() || crate::power::still(cx), clock.time_scale())
    };
    // A text that was plain until now starts as an inactive marquee at rest.
    let born_active = cursor && matches!(start, Start::Current);
    let state = window.use_keyed_state(id, cx, |_, _| MarqueeState::new(text.clone(), now, born_active));
    if state.read(cx).label.text() != text.as_ref() {
        state.update(cx, |state, cx| state.restart(text.clone(), now, Clock::global(cx)));
    }
    if reduce {
        state.update(cx, |state, _| state.cut_off(now));
        return Drawn { body: still(text, bounds, window, cx), hover: None };
    }
    let stationary = |state: &Entity<MarqueeState>, window: &mut Window, cx: &mut App| {
        let label = &state.read(cx).label;
        if label.is_animating(now) {
            crate::debug::animate(window, cx, "marquee text");
            still(label.element(now), bounds, window, cx)
        } else {
            still(text.clone(), bounds, window, cx)
        }
    };
    let style = window.text_style();
    let size = style.font_size.to_pixels(window.rem_size());
    let shaped = window.text_system().shape_line(text.clone(), size, &[style.to_run(text.len())], None);
    let overflow = f32::from(shaped.width) - width;
    if overflow <= 0.5 {
        state.update(cx, |state, _| state.fits(cursor, now));
        // Plain left-aligned text already fits its clip. Reuse the measured
        // glyphs and the same snapped line height as GPUI's text element.
        // Leave fractional overflows to GPUI's normal truncation rules.
        let body = if overflow <= 0.0 && style.text_align == TextAlign::Left && !state.read(cx).label.is_animating(now)
        {
            Body::Fits(Box::new(shaped), window.pixel_snap(style.line_height_in_pixels(window.rem_size())))
        } else {
            stationary(&state, window, cx)
        };
        return Drawn { body, hover: None };
    }

    let (active, turned) = {
        let state = state.read(cx);
        let active = state.looked_at(cursor, now);
        (active, state.active != active)
    };
    if turned {
        state.update(cx, |state, cx| state.turn(Clock::global(cx), now, active, cursor, overflow));
    }
    let (offset, rest, reveal, resting, changing, intent) = {
        let state = state.read(cx);
        let (offset, rest) = state.place(now, active, overflow);
        let changing = state.revealing(now);
        (offset, rest, state.reveal, state.resting(now, active), changing, intent_left(state.hover, now))
    };
    let live = if changing { window.animation_paint_enabled() } else { active && rest.is_none() };
    let layer = match start {
        Start::Cell(titles) if live && titles.layer.borrow().is_some() => Some(titles),
        _ => None,
    };
    if changing && layer.is_none() {
        crate::debug::animate(window, cx, "marquee reveal");
    }
    let wake = match (active, rest) {
        (true, None) => {
            if layer.is_none() {
                crate::debug::animate_at(window, cx, "marquee", crate::power::Pace::Marquee);
            }
            None
        }
        // A timer ends the pause; no frames are drawn meanwhile.
        (true, Some(seconds)) => Some(seconds),
        // A timer ends the time the pointer must rest on the text to count.
        (false, _) => intent,
    };
    if let Some(seconds) = wake {
        wake_after(&state, now, seconds, scale, cx);
    }

    let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
    // Cut off and staying so: what a plain cut-off text costs.
    if resting {
        return Drawn { body: stationary(&state, window, cx), hover: Some((hitbox, state)) };
    }
    let line_height = style.line_height_in_pixels(window.rem_size());
    let reveal = reveal.value(now);
    let (ellipsis, hidden) = reveal_looks(reveal);
    // A title that starts its return fully visible will need the cut again
    // when it gets home, without another layout in between.
    let fading = changing && layer.is_some();
    let cut = if reveal >= 1.0 && !fading { text.len() } else { cut_index(&text, width, style.font(), size, cx) };
    let dots = shape_dots(ellipsis, size, window, || style.to_run(ELLIPSIS.len()));
    let moving = MovingLine {
        line: shaped,
        size,
        height: line_height,
        color: style.to_run(text.len()).color,
        cut,
        hidden,
        dots,
    };
    let body = if let Some(titles) = layer
        && let Some(layer) = titles.layer.borrow_mut().as_mut()
    {
        let mask = ContentMask { bounds: bounds.intersect(&window.content_mask().bounds) };
        let view = cx.new(|_| Scrolling { state: state.clone(), line: Rc::new(moving), overflow });
        let reveal = changing.then(|| {
            layer.reveal_owner = Some(window.current_view());
            Reveal { offset, cursor, dots: style.to_run(ELLIPSIS.len()) }
        });
        layer.entries.push(Placement { bounds, mask, view, reveal });
        Body::InLayer
    } else {
        Body::Moving(Box::new(moving), offset)
    };
    Drawn { body, hover: Some((hitbox, state)) }
}

/// `motion` over `share` of its time: the rest of a way that was partly gone.
fn scaled(motion: Motion, share: f32) -> Motion {
    Motion { seconds: motion.seconds * share.clamp(0.0, 1.0), ..motion }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edges_clear_at_rest_and_fade_only_near_hidden_letters() {
        for center in 0..=20 {
            let center = center as f32;
            assert_eq!(edge_alpha(center, 0.0, 12.0), 1.0);
            assert!(edge_alpha(center, 20.0, 12.0) <= edge_alpha(center + 1.0, 20.0, 12.0));
        }
        assert_eq!(edge_alpha(12.0, 20.0, 12.0), 1.0);
        assert_eq!(edge_alpha(0.0, 20.0, 12.0), 0.0);
        assert_eq!(edge_alpha(0.0, 6.0, 12.0), 0.5);
    }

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
        let text = state(true);
        let overflow = 100.0;
        let distance = overflow + END_GAP;
        let travel = glide_time(distance);
        assert_eq!(text.cycle(0.0, overflow), (0.0, Some(REST_START)));
        let (offset, rest) = text.cycle(REST_START + travel / 2.0, overflow);
        assert!(rest.is_none() && (offset - distance / 2.0).abs() < 0.5, "symmetric glide: {offset}");
        let (offset, rest) = text.cycle(REST_START + travel + 0.1, overflow);
        assert_eq!(offset, distance);
        assert!(rest.is_some_and(|rest| (rest - (REST_END - 0.1)).abs() < 1e-3), "{rest:?}");
        const { assert!(REST_START > REST_END, "it rests longer where it is read") };
        // The way back is quick, and as quick for any distance.
        let leaves = REST_START + travel + REST_END;
        let (offset, rest) = text.cycle(leaves + RETURN / 2.0, overflow);
        assert!(rest.is_none() && (offset - distance / 2.0).abs() < 0.01, "{offset}");
        let (offset, rest) = text.cycle(leaves + RETURN + 0.01, overflow);
        assert!(offset == 0.0 && rest.is_some_and(|rest| (rest - (REST_START - 0.01)).abs() < 1e-3));
        let far = 1200.0 + END_GAP;
        let far_leaves = REST_START + glide_time(far) + REST_END;
        assert!(text.cycle(far_leaves + RETURN + 0.01, 1200.0).0 == 0.0, "back within the same time");
    }

    /// The original integration, repeated for each position without a table.
    fn uncached_covered(u: f32, ramp: f32) -> f32 {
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
            let part = ((u - start) / h).min(1.0);
            let end = left + (right - left) * part;
            sum += (left + end) / 2.0 * h * part;
            left = right;
        }
        sum
    }

    #[test]
    fn cached_positions_match_the_original_in_both_directions_after_resizing() {
        let text = state(true);
        // Include pairs with the same duration but different distances at both limits.
        for overflow in [0.51, 15.0, 80.25, 300.75, 1200.0, 20_000.0, 80.25] {
            let distance = overflow + END_GAP;
            let travel = glide_time(distance);
            let ramp = (RAMP / travel).min(0.5);
            let full = uncached_covered(1.0, ramp);
            let leaves = REST_START + travel + REST_END;
            for sample in 0..4 * STEPS {
                let fraction = sample as f32 / (4 * STEPS) as f32;
                let at = REST_START + travel * fraction;
                let u = (at - REST_START) / travel;
                let expected = distance * uncached_covered(u, ramp) / full;
                assert_eq!(text.cycle(at, overflow).0.to_bits(), expected.to_bits(), "out: {overflow} at {at}");

                let at = leaves + RETURN * fraction;
                let expected = distance * (1.0 - back(at - leaves));
                assert_eq!(text.cycle(at, overflow).0.to_bits(), expected.to_bits(), "back: {overflow} at {at}");
            }
            assert_eq!(text.cycle(REST_START + travel, overflow).0.to_bits(), distance.to_bits());
            assert_eq!(text.cycle(leaves + RETURN, overflow), (0.0, Some(REST_START)));
        }
    }

    #[test]
    fn only_a_scrolling_title_keeps_one_glide_table() {
        const { assert!(size_of::<Glide>() <= 2 * 1024 + 16) };
        let mut text = state(true);
        let moving = Time(100.0).after(REST_START + 0.5);
        assert_eq!(text.place(moving, false, 100.0), (0.0, None));
        assert!(text.place(Time(100.5), true, 100.0).1.is_some());
        assert!(text.cycle(REST_START, -END_GAP).1.is_some());
        assert!(text.glide.get_mut().is_none());

        assert!(text.place(moving, true, 100.0).0 > 0.0);
        let storage = |text: &mut MarqueeState| std::ptr::from_ref(text.glide.get_mut().as_deref().unwrap());
        let first = storage(&mut text);
        for overflow in [100.0, 0.51, 300.0, 1200.0] {
            assert!(text.place(moving, true, overflow).0 > 0.0);
            assert_eq!(storage(&mut text), first);
        }
        text.fits(true, moving);
        assert!(text.glide.get_mut().is_none());
    }

    /// The speed of a glide at `t` seconds, measured over a short step.
    fn speed_at(distance: f32, t: f32) -> f32 {
        let step = 1.0 / 480.0;
        let glide = Glide::new(glide_time(distance));
        (glide.offset(distance, t + step) - glide.offset(distance, t)) / step
    }

    /// The speed of the glide over `distance` near its ends, between the ramps.
    fn edge_speed(distance: f32) -> f32 {
        let total = glide_time(distance);
        distance / (total * uncached_covered(1.0, (RAMP / total).min(0.5)))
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
        assert!((Glide::new(glide_time(3.0)).offset(3.0, 10.0) - 3.0).abs() < 1e-4, "a short glide lands");
    }

    #[test]
    fn the_glide_is_continuous_and_monotonic() {
        let distance = 140.0;
        let total = glide_time(distance);
        let glide = Glide::new(total);
        let mut previous = 0.0;
        let mut t = 0.0;
        while t <= total + 0.01 {
            let value = glide.offset(distance, t);
            assert!(value >= previous - 1e-4 && value - previous < 1.0, "{t}: {previous} -> {value}");
            previous = value;
            t += 0.005;
        }
        assert!((previous - distance).abs() < 1e-3);
    }

    /// Where GPUI puts a glyph painted at `x` logical pixels: the nearest quarter of a
    /// device pixel, in device pixels.
    fn on_quarters(x: f32, scale: f32) -> f32 {
        (x * scale * 4.0).round() / 4.0
    }

    /// Where layout puts a box at `x` logical pixels: the nearest whole device pixel.
    fn on_whole(x: f32, scale: f32) -> f32 {
        (x * scale).round()
    }

    /// The most a frame's step of the text, as the display shows it, differs from the
    /// step it should be, in device pixels, over the glide at `hz` refreshes a second.
    fn step_error(overflow: f32, hz: f32, scale: f32, snap: fn(f32, f32) -> f32) -> f32 {
        let distance = overflow + END_GAP;
        let total = glide_time(distance);
        let glide = Glide::new(total);
        // The middle of the glide, between its ramps.
        let (from, to) = (RAMP + 0.1, total - RAMP - 0.1);
        let frames = ((to - from) * hz) as usize;
        (0..frames)
            .map(|frame| {
                let t = from + frame as f32 / hz;
                let (a, b) = (glide.offset(distance, t), glide.offset(distance, t + 1.0 / hz));
                ((snap(b, scale) - snap(a, scale)) - (b - a) * scale).abs()
            })
            .fold(0.0, f32::max)
    }

    #[test]
    fn a_fractional_position_keeps_the_steps_even_at_any_refresh_rate() {
        for (hz, scale) in [(60.0, 2.0), (120.0, 2.0), (180.0, 2.0), (180.0, 1.0)] {
            for overflow in [30.0, 80.0, 300.0, 1200.0] {
                // On quarter pixels no frame's step is off by more than a quarter of a
                // pixel: two positions, each at most an eighth away.
                let quarters = step_error(overflow, hz, scale, on_quarters);
                assert!(quarters <= 0.25 + 1e-3, "{hz} Hz x{scale}, {overflow}: {quarters}");
            }
        }
        // The slow glides of a text a little too long are the ones whole pixels break:
        // a frame that steps and one that stays.
        let whole = step_error(80.0, 180.0, 2.0, on_whole);
        assert!(whole >= 0.5, "whole pixels step unevenly: {whole}");
    }

    fn state(active: bool) -> MarqueeState {
        MarqueeState::new("A title that does not fit".into(), Time(100.0), active)
    }

    #[test]
    fn a_pointer_counts_after_it_has_rested() {
        let came = Time(10.0);
        assert!(!hover_counts(None, came));
        assert!(!hover_counts(Some(came), came.after(HOVER_INTENT - 0.01)), "passing by sets nothing moving");
        assert!(hover_counts(Some(came), came.after(HOVER_INTENT)));
        assert_eq!(intent_left(None, came), None);
        assert!(
            intent_left(Some(came), came.after(0.1)).is_some_and(|left| (left - (HOVER_INTENT - 0.1)).abs() < 1e-5)
        );
        assert_eq!(intent_left(Some(came), came.after(HOVER_INTENT + 1.0)), None, "it counts: nothing to wait for");
        let at_rest = state(false);
        assert!(!at_rest.looked_at(false, came));
        assert!(at_rest.looked_at(true, came), "the cursor needs no rest");
        let hovered = MarqueeState { hover: Some(came), ..state(false) };
        assert!(!hovered.looked_at(false, came.after(0.1)));
        assert!(hovered.looked_at(false, came.after(HOVER_INTENT + 0.1)));
    }

    #[test]
    fn a_reveal_reuses_the_cell_until_focus_or_phase_changes() {
        let clock = Clock::new();
        let now = Time(100.0);
        let mut text = state(false);
        text.turn(&clock, now, true, true, 200.);
        assert!(text.can_repaint_reveal(true, now.after(0.1)));
        assert!(!text.can_repaint_reveal(false, now.after(0.1)));
        assert!(!text.can_repaint_reveal(true, now.after(REVEAL.seconds + 0.01)));

        let left = now.after(REVEAL.seconds + 0.1);
        text.turn(&clock, left, false, false, 200.);
        text.hover = Some(left);
        assert!(text.can_repaint_reveal(false, left.after(HOVER_INTENT - 0.01)));
        assert!(!text.can_repaint_reveal(false, left.after(HOVER_INTENT + 0.01)));
    }

    #[test]
    fn a_text_looked_at_by_the_pointer_moves_sooner_than_one_under_the_cursor() {
        let clock = Clock::new();
        let now = Time(200.0);
        let overflow = 100.0;
        let mut pointer = state(false);
        pointer.turn(&clock, now, true, false, overflow);
        let mut cursor = state(false);
        cursor.turn(&clock, now, true, true, overflow);
        // Both rest at the start for their lead, with the time left to it known.
        let (offset, rest) = pointer.place(now, true, overflow);
        assert_eq!(offset, 0.0);
        assert!(rest.is_some_and(|rest| (rest - HOVER_LEAD).abs() < 1e-3), "{rest:?}");
        let (_, rest) = cursor.place(now, true, overflow);
        assert!(rest.is_some_and(|rest| (rest - REST_START).abs() < 1e-3), "{rest:?}");
        // The pointer's text is moving once its lead is over; the cursor's still rests.
        let later = now.after(HOVER_LEAD + 0.6);
        let (offset, rest) = pointer.place(later, true, overflow);
        assert!(offset > 0.0 && rest.is_none(), "{offset} {rest:?}");
        assert_eq!(cursor.place(later, true, overflow).0, 0.0);
        const { assert!(HOVER_LEAD < REST_START) };
        // It is revealed from the moment it counts.
        assert!(pointer.reveal.value(now.after(REVEAL.seconds)) >= 1.0);
        assert!(!pointer.resting(now.after(0.1), true));
    }

    #[test]
    fn a_text_that_is_let_go_glides_back_without_a_jump() {
        let clock = Clock::new();
        let overflow = 200.0;
        let mut text = state(false);
        let began = Time(300.0);
        text.turn(&clock, began, true, false, overflow);
        // Let go in the middle of a glide.
        let left = began.after(HOVER_LEAD + 1.5);
        let (before, _) = text.place(left, true, overflow);
        assert!(before > 5.0);
        text.turn(&clock, left, false, false, overflow);
        assert!(text.glide.get_mut().is_none());
        let (after, rest) = text.place(left, false, overflow);
        assert_eq!(after.to_bits(), before.to_bits(), "no jump: {before} -> {after}");
        assert!(rest.is_none());
        // It goes back evenly and arrives in RETURN seconds, the ellipsis still away.
        let mut previous = after;
        for step in 1..=9 {
            let t = left.after(RETURN * step as f32 / 10.0);
            let (offset, _) = text.place(t, false, overflow);
            assert!(offset < previous, "step {step}: {previous} -> {offset}");
            assert!(text.reveal.value(t) >= 1.0, "the letters stay until it is home");
            assert!(!text.resting(t, false));
            assert!(text.can_repaint_reveal(false, t));
            previous = offset;
        }
        let home = left.after(RETURN);
        assert_eq!(text.place(home, false, overflow).0, 0.0);
        // Then the hidden letters and the ellipsis take their turns; at last it rests.
        assert!(text.reveal.value(home.after(REVEAL.seconds / 2.0)) < 1.0);
        let settled = home.after(REVEAL.seconds + 0.01);
        assert!(text.resting(settled, false), "a plain cut-off text again");
        assert!(!text.can_repaint_reveal(false, settled));
    }

    #[test]
    fn a_text_let_go_at_its_start_needs_no_way_back() {
        let clock = Clock::new();
        let mut text = state(false);
        let began = Time(400.0);
        text.turn(&clock, began, true, false, 100.0);
        // Let go before it moved: the ellipsis returns at once.
        let left = began.after(0.2);
        text.turn(&clock, left, false, false, 100.0);
        assert_eq!(text.place(left, false, 100.0).0, 0.0);
        assert!(text.reveal.value(left.after(REVEAL.seconds * 0.4)) < 1.0, "fading back already");
        assert!(text.resting(left.after(REVEAL.seconds + 0.01), false));
    }

    #[test]
    fn a_pointer_back_during_the_way_home_starts_from_home() {
        let clock = Clock::new();
        let overflow = 200.0;
        let mut text = state(false);
        let began = Time(500.0);
        text.turn(&clock, began, true, false, overflow);
        let left = began.after(HOVER_LEAD + 2.0);
        text.turn(&clock, left, false, false, overflow);
        // Back on the text a little after, with the way home not over.
        let again = left.after(0.2);
        let (offset, _) = text.place(again, false, overflow);
        assert!(offset > 0.0);
        text.turn(&clock, again, true, false, overflow);
        // It carries on home, no jump, and starts only after resting there.
        let (now, rest) = text.place(again, true, overflow);
        assert!((now - offset).abs() < 1e-3 && rest.is_some());
        let home = left.after(RETURN);
        let (offset, rest) = text.place(home, true, overflow);
        assert_eq!(offset, 0.0);
        assert!(rest.is_some_and(|rest| (rest - HOVER_LEAD).abs() < 0.02), "{rest:?}");
        assert!(text.place(home.after(HOVER_LEAD + 0.5), true, overflow).0 > 0.0);
    }

    #[test]
    fn a_cursor_that_arrives_during_the_way_home_waits_for_it() {
        let clock = Clock::new();
        let overflow = 200.0;
        let mut text = state(false);
        let left = Time(600.0);
        text.turn(&clock, left, true, false, overflow);
        let at = left.after(REST_START + 2.0);
        text.turn(&clock, at, false, false, overflow);
        text.turn(&clock, at.after(0.1), true, true, overflow);
        let (_, rest) = text.place(at.after(0.1), true, overflow);
        let home = at.after(RETURN);
        // The rest counts from the arrival at the start.
        assert!(rest.is_some_and(|rest| (rest - (REST_START + (home.0 - at.0 - 0.1) as f32)).abs() < 0.02), "{rest:?}");
    }

    #[test]
    fn a_text_that_fits_forgets_everything_and_starts_over_when_it_stops_fitting() {
        let clock = Clock::new();
        let mut text = state(false);
        text.hover = Some(Time(0.0));
        text.turn(&clock, Time(100.0), true, true, 100.0);
        text.fits(true, Time(900.0));
        assert!(text.hover.is_none() && text.active);
        // Stopping to fit again later: its cycle begins then, at rest, revealed.
        let (offset, rest) = text.place(Time(900.5), true, 100.0);
        assert_eq!(offset, 0.0, "not in the middle of an old cycle");
        assert!(rest.is_some());
        assert!(text.reveal.value(Time(900.5)) >= 1.0);
        text.fits(false, Time(960.0));
        assert!(text.resting(Time(960.0), false));
    }

    #[test]
    fn nothing_is_looked_at_with_reduced_motion() {
        let mut text = state(true);
        text.hover = Some(Time(0.0));
        assert!(text.place(Time(104.0), true, 100.0).0 > 0.0);
        text.cut_off(Time(104.0));
        assert!(text.glide.get_mut().is_none());
        assert!(text.hover.is_none() && !text.active);
        assert_eq!(text.label.text(), "A title that does not fit", "the text stays");
        assert!(text.resting(Time(104.0), false));
    }

    #[test]
    fn a_new_text_starts_its_cycle_over() {
        let clock = Clock::new();
        let mut text = state(false);
        text.turn(&clock, Time(100.0), true, true, 100.0);
        assert!(text.place(Time(104.0), true, 100.0).0 > 0.0);
        text.restart("Another".into(), Time(130.0), &clock);
        assert!(text.glide.get_mut().is_none());
        assert_eq!(text.label.text(), "Another");
        assert_eq!(text.place(Time(130.0), true, 100.0).0, 0.0);
        assert!(text.place(Time(130.0), true, 100.0).1.is_some());
    }

    #[test]
    fn the_cycle_before_its_start_rests() {
        let (offset, rest) = state(true).cycle(-0.4, 100.0);
        assert_eq!(offset, 0.0);
        assert!(rest.is_some_and(|rest| (rest - (REST_START + 0.4)).abs() < 1e-5));
    }
}
