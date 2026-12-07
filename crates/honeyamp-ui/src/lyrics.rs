//! Synced lyrics: the current line emphasized, its neighbours dimmed, the list
//! gliding as the song advances.
//!
//! The view is told the playback position and works out the line itself
//! ([`line_at`]). Lines differ in height (they wrap, and the current one is set
//! larger), so the view measures every line once per width and then places the
//! lines by arithmetic; only those inside the viewport become elements. When the
//! current line changes, the new one grows out of itself into the emphasized size
//! and weight and the old one shrinks back ([`crate::lyric_text`]), while a spring
//! carries the list to its new place.

use std::{rc::Rc, time::Duration};

use gpui::{
    AnyElement, App, Bounds, Context, Div, Entity, EventEmitter, FocusHandle, Focusable, Font, FontWeight, Hsla,
    MouseButton, PathBuilder, Pixels, Rgba, ScrollDelta, ScrollEvent, SharedString, TextRun, Window, canvas, div, font,
    point, prelude::*, px,
};

use crate::{
    lyric_text::{LyricLook, LyricShape, lyric_text},
    lyrics_visual::Bands,
    motion::{Clock, Easing, Motion, Spring, Time, Tween},
    sized::sized,
    spectrum::{self, Pace},
    theme::{Frame, TextSize, Theme, text},
    tint::mix,
};

/// One line of synced lyrics.
#[derive(Clone, Debug, PartialEq)]
pub struct LyricLine {
    /// When the line starts, in seconds from the start of the track.
    pub time: f32,
    /// The text. An empty text marks an instrumental stretch.
    pub text: SharedString,
}

/// How the lines are aligned.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LyricsAlign {
    /// Centred, for the narrow panel.
    Center,
    /// Left-aligned, for the full-screen view.
    Left,
}

/// Sizes of a lyrics view.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LyricsStyle {
    /// Type size of the lines around the current one.
    pub line: TextSize,
    /// Type size of the current line.
    pub current: TextSize,
    /// Space above and below a line.
    pub gap: f32,
    /// Space above and below the current line.
    pub current_gap: f32,
    /// Alignment.
    pub align: LyricsAlign,
    /// Space left and right of the lines.
    pub pad_x: f32,
    /// Where the current line sits in the view, from 0 (top) to 1 (bottom).
    pub anchor: f32,
    /// The share of the view's height over which lines fade in at the top.
    pub fade_top: f32,
    /// The share of the view's height over which lines fade out at the bottom.
    pub fade_bottom: f32,
    /// Room above and below the column of lines, in logical pixels: the first line
    /// starts below the room at the top, the last one ends above the room at the
    /// bottom, and lines passing through the room fade out towards the view's edge.
    pub pad_top: f32,
    /// See [`LyricsStyle::pad_top`].
    pub pad_bottom: f32,
    /// Whether the lines grow when the view is much wider than a side panel: the
    /// panel's lyrics on the main screen of a narrow window.
    pub grow: bool,
}

/// From this width on a view whose style [grows](LyricsStyle::grow) sets its lines
/// larger, by [`GROWN`].
const GROW_FROM: f32 = 420.0;
const GROWN: f32 = 1.4;

impl LyricsStyle {
    /// The style with every size and space multiplied by `factor`.
    fn scaled(self, factor: f32) -> Self {
        let size = |size: TextSize| TextSize { size: size.size * factor, line: size.line * factor };
        Self {
            line: size(self.line),
            current: size(self.current),
            gap: self.gap * factor,
            current_gap: self.current_gap * factor,
            pad_x: self.pad_x * factor,
            ..self
        }
    }

    /// The style for a view `width` wide.
    fn for_width(self, width: f32) -> Self {
        if self.grow && width >= GROW_FROM { self.scaled(GROWN) } else { self }
    }
}

impl LyricsStyle {
    /// The style of the lyrics in the left panel.
    pub fn panel() -> Self {
        Self {
            line: text::LYRIC,
            current: text::LYRIC_CURRENT,
            gap: 4.5,
            current_gap: 8.0,
            align: LyricsAlign::Center,
            pad_x: 22.0,
            anchor: 0.46,
            fade_top: 0.24,
            fade_bottom: 0.28,
            pad_top: 0.0,
            pad_bottom: 0.0,
            grow: true,
        }
    }

    /// The style of full-screen lyrics.
    pub fn full_screen() -> Self {
        Self {
            line: TextSize { size: 25.0, line: 34.0 },
            current: TextSize { size: 40.0, line: 48.0 },
            gap: 15.0,
            current_gap: 27.0,
            align: LyricsAlign::Left,
            pad_x: 30.0,
            anchor: 0.48,
            fade_top: 0.26,
            fade_bottom: 0.28,
            pad_top: 84.0,
            pad_bottom: 56.0,
            grow: false,
        }
    }

    /// The style of full-screen lyrics in a narrow window, under the cover and the
    /// track: a little smaller, with less room above and below, which the header and
    /// the transport row already give.
    pub fn stacked() -> Self {
        Self {
            line: TextSize { size: 22.0, line: 30.0 },
            current: TextSize { size: 34.0, line: 42.0 },
            gap: 12.0,
            current_gap: 22.0,
            anchor: 0.42,
            fade_top: 0.22,
            fade_bottom: 0.26,
            pad_top: 14.0,
            pad_bottom: 30.0,
            ..Self::full_screen()
        }
    }
}

/// What the user did in the lyrics.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LyricsEvent {
    /// A line was clicked: play from its time.
    LineActivated {
        /// Index of the line.
        index: usize,
        /// Its time in seconds.
        time: f32,
    },
}

/// The line that is being sung at `position`: the last line that has started. `None`
/// before the first line. Lines must be ordered by time.
///
/// ```
/// use honeyamp_ui::lyrics::{LyricLine, line_at};
///
/// let lines = [
///     LyricLine { time: 12.0, text: "first".into() },
///     LyricLine { time: 20.5, text: "second".into() },
/// ];
/// assert_eq!(line_at(&lines, 3.0), None);
/// assert_eq!(line_at(&lines, 15.0), Some(0));
/// assert_eq!(line_at(&lines, 20.5), Some(1));
/// ```
pub fn line_at(lines: &[LyricLine], position: f32) -> Option<usize> {
    lines.partition_point(|line| line.time <= position).checked_sub(1)
}

/// Whether `lines` have words to sing: not only empty lines, notes (`♪`) or a mark that
/// the track is instrumental (`[Instrumental]`, `(instrumental)`). Lyrics without words
/// are shown as no lyrics.
///
/// ```
/// use honeyamp_ui::lyrics::{LyricLine, has_words};
///
/// let line = |text: &str| LyricLine { time: 0.0, text: text.into() };
/// assert!(has_words(&[line(""), line("Bound by a voice")]));
/// assert!(!has_words(&[line(""), line("[Instrumental]"), line("♪")]));
/// assert!(!has_words(&[]));
/// ```
pub fn has_words(lines: &[LyricLine]) -> bool {
    lines.iter().any(|line| {
        let word: String = line.text.chars().filter(|c| c.is_alphanumeric()).collect();
        !word.is_empty() && !word.eq_ignore_ascii_case("instrumental")
    })
}

/// A line in place of the lyrics, such as `No lyrics`, set like the current line of a
/// lyrics view of `style` that is `width` wide, centred in the area it fills: give it
/// the area of the view. `fonts` are the text and the heading family.
pub fn lyrics_note(
    note: SharedString,
    style: LyricsStyle,
    width: f32,
    color: Rgba,
    fonts: (SharedString, SharedString),
) -> Div {
    let style = style.for_width(width);
    let family = if style.current.size >= 22.0 { fonts.1 } else { fonts.0 };
    div()
        .absolute()
        .inset_0()
        .flex()
        .items_center()
        .justify_center()
        .px(px(style.pad_x))
        .pt(px(style.pad_top))
        .pb(px(style.pad_bottom))
        .child(
            div()
                .text_size(px(style.current.size))
                .line_height(px(style.current.line))
                .font_family(family)
                .font_weight(FontWeight::BOLD)
                .text_color(color)
                .text_center()
                .child(note),
        )
}

/// The text shown for an instrumental stretch.
const PAUSE_MARK: &str = "· · ·";
/// Seconds the list stays where the user scrolled it before it returns to the
/// current line.
const MANUAL_SCROLL_HOLD: Duration = Duration::from_millis(2500);

/// The size of one line in one of its two styles.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Extent {
    /// Height with the space above and below.
    height: f32,
}

/// Where the lines are, given their measured sizes. Pure arithmetic.
#[derive(Clone, Debug, Default, PartialEq)]
struct Geometry {
    normal: Vec<Extent>,
    current: Vec<Extent>,
    /// `prefix[i]` is the top of line `i` when no line is emphasized.
    prefix: Vec<f32>,
}

impl Geometry {
    fn new(normal: Vec<Extent>, current: Vec<Extent>) -> Self {
        let mut prefix = Vec::with_capacity(normal.len() + 1);
        let mut top = 0.0;
        prefix.push(top);
        for extent in &normal {
            top += extent.height;
            prefix.push(top);
        }
        Self { normal, current, prefix }
    }

    fn len(&self) -> usize {
        self.normal.len()
    }

    /// How much taller line `index` is when it is the current one.
    fn growth(&self, index: usize) -> f32 {
        self.current[index].height - self.normal[index].height
    }

    /// Top of a line, given the emphasized lines as `(index, emphasis 0..=1)`.
    fn top(&self, index: usize, emphasized: &[(usize, f32)]) -> f32 {
        let grown: f32 =
            emphasized.iter().filter(|(line, _)| *line < index).map(|(line, e)| e * self.growth(*line)).sum();
        self.prefix[index.min(self.len())] + grown
    }

    fn height(&self, index: usize, emphasis: f32) -> f32 {
        self.normal[index].height + emphasis * self.growth(index)
    }

    /// The height of all lines with `current` emphasized.
    fn total(&self, current: Option<usize>) -> f32 {
        let grown = current.filter(|index| *index < self.len()).map_or(0.0, |index| self.growth(index));
        self.prefix.last().copied().unwrap_or(0.0) + grown
    }

    /// The largest scroll offset with `current` emphasized: the last line at the
    /// bottom of the viewport, or no scrolling at all when everything fits.
    fn max_scroll(&self, current: Option<usize>, viewport: f32) -> f32 {
        (self.total(current) - viewport).max(0.0)
    }

    /// The scroll offset that puts the centre of `current` at `anchor` of the
    /// viewport, with only that line emphasized, as far as the lines allow: the
    /// first line never leaves the top of the viewport, so before the singing starts
    /// the lyrics begin right at the top, and the list stops once the last line is in
    /// view.
    fn scroll_for(&self, current: Option<usize>, viewport: f32, anchor: f32) -> f32 {
        let focus = match current {
            Some(index) if index < self.len() => self.prefix[index] + self.current[index].height / 2.0,
            _ => 0.0,
        };
        (focus - viewport * anchor).clamp(0.0, self.max_scroll(current, viewport))
    }

    /// The lines that may intersect a viewport at a scroll offset. `slack` bounds
    /// how far emphasized lines can have pushed the others.
    fn visible(&self, scroll: f32, viewport: f32, slack: f32) -> std::ops::Range<usize> {
        let bottoms = self.prefix.get(1..).unwrap_or_default();
        let first = bottoms.partition_point(|bottom| *bottom + slack <= scroll);
        let end = self.prefix.partition_point(|top| *top < scroll + viewport);
        first.min(self.len())..end.min(self.len())
    }
}

/// The synced lyrics view.
pub struct LyricsView {
    lines: Vec<LyricLine>,
    style: LyricsStyle,
    current: Option<usize>,
    /// Lines that are gaining or losing the emphasis: `(index, emphasis)`.
    emphasis: Vec<(usize, Tween)>,
    scroll: Spring,
    /// What the user added to the scroll offset with the wheel.
    manual: Spring,
    manual_generation: u64,
    geometry: Geometry,
    /// Every line shaped for drawing at any size between its two styles.
    shapes: Vec<Option<Rc<LyricShape>>>,
    /// The width and the two fonts the geometry was measured for.
    measured_for: Option<(f32, SharedString, SharedString)>,
    viewport: f32,
    hovered: Option<usize>,
    focus: FocusHandle,
    /// The line under the keyboard cursor, while the view has the keyboard.
    cursor: Option<usize>,
    /// The lyrics of the track before, fading out after a change of track.
    outgoing: Option<Outgoing>,
    /// How far the change of track has come: the old lines fade out and drift up,
    /// then the new ones fade in from a little below.
    change: Tween,
    /// The playback position last told and when, to count down an instrumental gap
    /// between feeds.
    position: (f32, Time),
}

/// The lines of the track before, frozen where they were when the track changed.
struct Outgoing {
    lines: Vec<LyricLine>,
    geometry: Geometry,
    shapes: Vec<Option<Rc<LyricShape>>>,
    current: Option<usize>,
    /// How far the current line had counted down, if it was a gap.
    gap_progress: f32,
    scroll: f32,
    style: LyricsStyle,
    text_width: f32,
}

/// How far the old lines drift up, and the new ones come up, while the track changes.
const CHANGE_DRIFT: f32 = 14.0;

/// The change of track in the lyrics, linear: the old lines go in the first half,
/// the new ones come in the second ([`swap_halves`]), never both on screen.
const TRACK_SWAP: Motion = Motion { seconds: 0.44, easing: crate::motion::Easing::Linear, moves: false };

/// How far the old lines have gone and the new ones have come, each from 0 to 1,
/// `change` of the way through a change of track.
fn swap_halves(change: f32) -> (f32, f32) {
    let ease = |t: f32| crate::motion::Easing::InOutCubic.apply(t.clamp(0.0, 1.0));
    (ease(2.0 * change), ease(2.0 * change - 1.0))
}

impl EventEmitter<LyricsEvent> for LyricsView {}

impl Focusable for LyricsView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl LyricsView {
    /// An empty lyrics view.
    pub fn new(style: LyricsStyle, cx: &mut Context<Self>) -> Self {
        // A new font is noticed by the next frame through `measured_for`.
        cx.observe_global::<Theme>(|_, cx| cx.notify()).detach();
        Self {
            lines: Vec::new(),
            style,
            current: None,
            emphasis: Vec::new(),
            scroll: Spring::rest(0.0),
            manual: Spring::rest(0.0),
            manual_generation: 0,
            geometry: Geometry::default(),
            shapes: Vec::new(),
            measured_for: None,
            viewport: 0.0,
            hovered: None,
            focus: cx.focus_handle(),
            cursor: None,
            outgoing: None,
            change: Tween::fixed(1.0),
            position: (0.0, Time(0.0)),
        }
    }

    /// Whether the current line is an instrumental gap (or the intro before the first
    /// line), whose dots count down to the next line.
    pub fn in_gap(&self) -> bool {
        self.current.and_then(|index| self.lines.get(index)).is_some_and(is_gap)
    }

    /// The line under the keyboard cursor. The cursor appears with the first move
    /// while the view has the keyboard and goes when it loses it; meanwhile the list
    /// stays where the cursor is instead of following the song.
    pub fn cursor(&self) -> Option<usize> {
        self.cursor
    }

    /// Moves the cursor by `delta` lines (negative: up), stopping at the first and
    /// the last line. The first move starts from the current line.
    pub fn move_cursor(&mut self, delta: isize, cx: &mut Context<Self>) {
        let Some(last) = self.lines.len().checked_sub(1) else { return };
        let target = match self.cursor.or(self.current) {
            Some(from) => (from as isize).saturating_add(delta).clamp(0, last as isize) as usize,
            None => 0,
        };
        self.cursor = Some(target);
        // The cursor line goes where the current line would be.
        let clock = Clock::global(cx);
        let offset = self.geometry.scroll_for(Some(target), self.viewport, self.style.anchor) - self.scroll.target();
        self.manual_generation += 1;
        clock.spring_to(&mut self.manual, offset, Spring::SCROLL * 0.6);
        cx.notify();
    }

    /// Puts the cursor on the line sung now (the first line before the singing starts).
    pub fn cursor_to_current(&mut self, cx: &mut Context<Self>) {
        if self.lines.is_empty() {
            return;
        }
        self.cursor = None;
        self.move_cursor(0, cx);
    }

    /// Plays from the line under the cursor ([`LyricsEvent::LineActivated`]).
    pub fn activate_cursor(&mut self, cx: &mut Context<Self>) {
        if let Some(index) = self.cursor
            && let Some(line) = self.lines.get(index)
        {
            cx.emit(LyricsEvent::LineActivated { index, time: line.time });
        }
    }

    /// Shows the lyrics of another track, positioned at `position` seconds. Lines
    /// must be ordered by time. The lines shown before fade out, then the new ones fade
    /// in; the same lines again change nothing, and the same lines at other times (a
    /// new lyrics offset) only move the current line on.
    pub fn set_lines(&mut self, lines: Vec<LyricLine>, position: f32, cx: &mut Context<Self>) {
        let lines = with_intro(lines);
        if lines == self.lines {
            self.set_position(position, cx);
            return;
        }
        // The same lines at other times (the lyrics offset changed): they keep their
        // places, and the current line moves on as it does when the song moves on.
        let same_text =
            lines.len() == self.lines.len() && lines.iter().zip(&self.lines).all(|(new, old)| new.text == old.text);
        if same_text && !self.lines.is_empty() {
            self.lines = lines;
            self.set_position(position, cx);
            return;
        }
        let clock = Clock::global(cx);
        let now = clock.now();
        let gap_progress = self.gap_progress(now);
        let old = std::mem::take(&mut self.lines);
        let still_going = self.outgoing.is_some() && !self.change.done(now);
        match &self.measured_for {
            Some((text_width, _, _)) if !old.is_empty() => {
                self.outgoing = Some(Outgoing {
                    lines: old,
                    geometry: std::mem::take(&mut self.geometry),
                    shapes: std::mem::take(&mut self.shapes),
                    current: self.current,
                    gap_progress,
                    scroll: self.scroll.value(now) + self.manual.value(now),
                    style: self.style.for_width(*text_width + 2.0 * self.style.pad_x),
                    text_width: *text_width,
                });
                self.change = clock.tween_at(now, 0.0, 1.0, TRACK_SWAP);
            }
            // A change of track clears the lines before the new track's arrive: the
            // old lines go on fading out, and the new ones take their turn after.
            _ if old.is_empty() && still_going => {}
            _ => {
                self.outgoing = None;
                self.change = clock.tween_at(now, 0.0, 1.0, TRACK_SWAP);
            }
        }
        self.lines = lines;
        self.current = line_at(&self.lines, position);
        self.emphasis.clear();
        self.manual = Spring::rest(0.0);
        self.measured_for = None;
        self.hovered = None;
        self.cursor = None;
        cx.notify();
    }

    /// How far the current line, taken as a gap, has counted down to the next line at
    /// `now`, from 0 to 1.
    fn gap_progress(&self, now: Time) -> f32 {
        let Some(current) = self.current.filter(|current| *current < self.lines.len()) else { return 0.0 };
        let start = self.lines[current].time;
        let end = self.lines.get(current + 1).map_or(start + LAST_GAP, |next| next.time);
        // Between feeds the position runs on with the clock, a little way at most.
        let (position, at) = self.position;
        let estimate = position + now.since(at).min(POSITION_RUN_ON);
        if end > start { ((estimate - start) / (end - start)).clamp(0.0, 1.0) } else { 1.0 }
    }

    /// Whether there are lyrics to show.
    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    /// Whether there is anything to draw: lines, or the lines of the track before
    /// while they fade out. A view that hides the lyrics while they are empty keeps
    /// them on screen for that.
    pub fn has_content(&self) -> bool {
        !self.lines.is_empty() || self.outgoing.is_some()
    }

    /// The current line.
    pub fn current(&self) -> Option<usize> {
        self.current
    }

    /// When each line starts, in seconds, and whether it is sung: not an instrumental
    /// gap or the intro before the first line. In the order of the lines, as
    /// [`LyricsView::current`] counts them.
    pub fn line_starts(&self) -> Vec<(f32, bool)> {
        self.lines.iter().map(|line| (line.time, !is_gap(line))).collect()
    }

    /// Follows the playback position. Costs nothing unless the line changes.
    pub fn set_position(&mut self, position: f32, cx: &mut Context<Self>) {
        let clock = Clock::global(cx);
        let now = clock.now();
        if position.is_finite() {
            self.position = (position, now);
        }
        let current = line_at(&self.lines, position);
        if current == self.current {
            return;
        }
        let value = |emphasis: &[(usize, Tween)], line: usize, rest: f32| {
            emphasis.iter().find(|(index, _)| *index == line).map_or(rest, |(_, tween)| tween.value(now))
        };
        if let Some(old) = self.current {
            let from = value(&self.emphasis, old, 1.0);
            self.emphasis.retain(|(index, _)| *index != old);
            self.emphasis.push((old, clock.tween_at(now, from, 0.0, Motion::LYRIC)));
        }
        if let Some(new) = current {
            let from = value(&self.emphasis, new, 0.0);
            self.emphasis.retain(|(index, _)| *index != new);
            self.emphasis.push((new, clock.tween_at(now, from, 1.0, Motion::LYRIC)));
        }
        self.current = current;
        // While the cursor is out, the list stays with it. It follows a little slower
        // than the line grows ([`Motion::LYRIC`]), so the growth leads.
        if self.measured_for.is_some() && self.cursor.is_none() {
            let goal = self.geometry.scroll_for(current, self.viewport, self.style.anchor);
            clock.spring_to(&mut self.scroll, goal, Spring::SCROLL * 0.6);
        }
        cx.notify();
    }

    fn on_scroll(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let now = Clock::global(cx).now();
        let delta = match event.delta {
            ScrollDelta::Pixels(delta) => f32::from(delta.y),
            ScrollDelta::Lines(delta) => delta.y * self.style.line.line * 1.5,
        };
        // The list can be moved until its first line is at the top or its last line
        // at the bottom.
        let base = self.scroll.target();
        let most = self.geometry.max_scroll(self.current, self.viewport);
        let offset = (self.manual.value(now) - delta).clamp(-base, most - base);
        self.manual = Spring::rest(offset);
        self.manual_generation += 1;
        let generation = self.manual_generation;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(MANUAL_SCROLL_HOLD).await;
            this.update(cx, |this, cx| {
                if this.manual_generation == generation {
                    Clock::global(cx).spring_to(&mut this.manual, 0.0, Spring::SCROLL * 0.5);
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Measures and shapes every line for a text width.
    ///
    /// A line wraps where it wraps as the current line, in both styles: it grows
    /// and shrinks without its rows changing on the way, so the height of a line is
    /// its rows times the line height of the moment.
    fn measure(
        &mut self,
        style: LyricsStyle,
        width: f32,
        family: &SharedString,
        display_family: &SharedString,
        window: &Window,
    ) {
        let normal_font = font(family.clone());
        let current_family = if style.current.size >= 22.0 { display_family } else { family };
        let current_font = Font { weight: FontWeight::BOLD, ..font(current_family.clone()) };
        let (mut normal, mut current, mut shapes) = (Vec::new(), Vec::new(), Vec::new());
        for line in &self.lines {
            let text = shown_text(line);
            let (rows, box_width) = balanced(&text, &current_font, style.current.size, width, window);
            let shape = LyricShape::new(
                &text,
                (&normal_font, style.line.size),
                (&current_font, style.current.size),
                box_width,
                window,
            )
            .map(Rc::new);
            let rows = shape.as_ref().map_or(rows, |shape| shape.rows()) as f32;
            normal.push(Extent { height: rows * style.line.line + 2.0 * style.gap });
            current.push(Extent { height: rows * style.current.line + 2.0 * style.current_gap });
            shapes.push(shape);
        }
        self.geometry = Geometry::new(normal, current);
        self.shapes = shapes;
    }

    fn build(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let frame = Frame::begin(window, cx);
        let now = frame.now;
        let palette = frame.palette;
        let (width, full_height) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
        let style = self.style.for_width(width);
        let text_width = (width - 2.0 * style.pad_x).max(40.0);
        // The column of lines, inside the room above and below it.
        let height = (full_height - style.pad_top - style.pad_bottom).max(40.0);

        // New lines are measured here, before the frame that first shows them: no
        // frame ever shows a line where it does not belong.
        let key = (text_width, frame.font.clone(), frame.display_font.clone());
        let resized = self.viewport != height;
        self.viewport = height;
        if self.measured_for.as_ref() != Some(&key) {
            self.measure(style, text_width, &frame.font, &frame.display_font, window);
            self.measured_for = Some(key);
            self.scroll = Spring::rest(self.geometry.scroll_for(self.current, height, style.anchor));
        } else if resized {
            self.scroll = Spring::rest(self.geometry.scroll_for(self.current, height, style.anchor));
        }
        // The cursor goes with the keyboard focus, and the list returns to the song.
        let focused = self.focus.is_focused(window);
        if self.cursor.is_some() && !focused {
            self.cursor = None;
            let clock = Clock::global(cx);
            let goal = self.geometry.scroll_for(self.current, height, style.anchor);
            clock.spring_to(&mut self.scroll, goal, Spring::SCROLL * 0.45);
            clock.spring_to(&mut self.manual, 0.0, Spring::SCROLL * 0.5);
        }

        self.emphasis.retain(|(index, tween)| !(tween.done(now) && Some(*index) != self.current));
        let mut emphasized: Vec<(usize, f32)> =
            self.emphasis.iter().map(|(index, tween)| (*index, tween.value(now))).collect();
        if let Some(current) = self.current
            && !emphasized.iter().any(|(index, _)| *index == current)
        {
            emphasized.push((current, 1.0));
        }

        // A change of track: the old lines fade out drifting up, then the new ones fade
        // in coming up from a little below.
        let (gone, come) = swap_halves(self.change.value(now));
        if self.change.done(now) {
            self.outgoing = None;
        }
        let drift = if Clock::global(cx).reduce_motion() { 0.0 } else { CHANGE_DRIFT };

        let scrolling = self.scroll.settle(now);
        let manual = self.manual.settle(now);
        if self.emphasis.iter().any(|(_, tween)| !tween.done(now)) {
            crate::debug::animate(window, cx, "lyrics line");
        }
        if scrolling || manual {
            crate::debug::animate(window, cx, "lyrics scroll");
        }
        if !self.change.done(now) {
            crate::debug::animate(window, cx, "lyrics track change");
        }

        let scroll = self.scroll.value(now) + self.manual.value(now);
        let mut content: Vec<AnyElement> = Vec::new();

        if let Some(old) = &self.outgoing {
            let emphasized: Vec<(usize, f32)> = old.current.map(|current| (current, 1.0)).into_iter().collect();
            let lines = Placed::all(&old.geometry, &emphasized, old.scroll + drift * gone, height, old.style);
            for placed in lines {
                let index = placed.index;
                let past = old.current.is_some_and(|current| index < current);
                let looks = LineLooks {
                    text: shown_text(&old.lines[index]),
                    dim: if past { palette.text_4 } else { palette.text_3 },
                    bright: palette.text,
                    opacity: placed.edge * (1.0 - gone),
                    gap: is_gap(&old.lines[index]).then_some(gap_fill(index, old.current, old.gap_progress)),
                    breath: [0.0; 3],
                    inhale: false,
                };
                let shape = old.shapes.get(index).and_then(Option::as_ref);
                let line = line_element(&placed, old.style, old.text_width, looks, shape);
                content.push(line.into_any_element());
            }
        }

        let placed = Placed::all(&self.geometry, &emphasized, scroll - drift * (1.0 - come), height, style);
        // A gap that is the current line counts down to the next line: it moves while
        // it is on screen, and only then.
        let gap = self.current.filter(|current| self.in_gap() && placed.iter().any(|line| line.index == *current));
        if gap.is_some() {
            crate::debug::animate(window, cx, "lyrics gap");
        }
        // Its dots breathe with the music: the bass, the middle and the treble, one
        // each. The spectrum rests while the music is paused and with reduced motion,
        // which also keeps the last dot from drawing its breath.
        let breath = match gap {
            Some(_) => {
                let bands = Bands::of(&spectrum::levels(window, cx, "lyrics gap", Pace::Marker));
                [bands.bass, bands.middle, bands.treble].map(|part| part.clamp(0.0, 1.0))
            }
            None => [0.0; 3],
        };
        let inhale = !Clock::global(cx).reduce_motion();
        let gap_progress = self.gap_progress(now);
        for placed in placed {
            let index = placed.index;
            let past = self.current.is_some_and(|current| index < current);
            let dim = if self.hovered == Some(index) {
                palette.text_2
            } else if past {
                palette.text_4
            } else {
                palette.text_3
            };
            let looks = LineLooks {
                text: shown_text(&self.lines[index]),
                dim,
                bright: palette.text,
                opacity: placed.edge * come,
                gap: is_gap(&self.lines[index]).then_some(gap_fill(index, self.current, gap_progress)),
                breath: if gap == Some(index) { breath } else { [0.0; 3] },
                inhale,
            };
            let shape = self.shapes.get(index).and_then(Option::as_ref);
            let line = line_element(&placed, style, text_width, looks, shape)
                .id(("lyric", index))
                .when(self.cursor == Some(index), |line| line.bg(palette.white(0.09)))
                .cursor_pointer()
                .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                    let target = hovered.then_some(index);
                    if *hovered || this.hovered == Some(index) {
                        this.hovered = target;
                        cx.notify();
                    }
                }))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(line) = this.lines.get(index) {
                        cx.emit(LyricsEvent::LineActivated { index, time: line.time });
                    }
                }));
            content.push(line.into_any_element());
        }

        div()
            .w(px(width))
            .h(px(full_height))
            .relative()
            .font_family(frame.font.clone())
            .children(content)
            .into_any_element()
    }
}

impl Render for LyricsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let entity: Entity<Self> = cx.entity();
        div()
            .id("lyrics")
            .track_focus(&self.focus)
            // A click in the lyrics gives them the keyboard.
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, window, cx| window.focus(&this.focus, cx)))
            .size_full()
            .overflow_hidden()
            .on_scroll(cx.listener(Self::on_scroll))
            .child(sized(move |bounds, window, cx| entity.update(cx, |this, cx| this.build(bounds, window, cx))))
    }
}

/// A line on screen in one frame: where it is, how far it is emphasized and how
/// much the edges of the view fade it.
struct Placed {
    index: usize,
    top: f32,
    height: f32,
    emphasis: f32,
    edge: f32,
}

impl Placed {
    /// The lines of `geometry` that show in a column `height` high at `scroll`, with
    /// the lines in `emphasized` emphasized as far as they are. Their tops are counted
    /// from the top of the view, above the column's room ([`LyricsStyle::pad_top`]).
    fn all(
        geometry: &Geometry,
        emphasized: &[(usize, f32)],
        scroll: f32,
        height: f32,
        style: LyricsStyle,
    ) -> Vec<Self> {
        let emphasis_of =
            |line: usize| emphasized.iter().find(|(index, _)| *index == line).map_or(0.0, |(_, emphasis)| *emphasis);
        let slack: f32 = emphasized.iter().map(|(index, _)| geometry.growth(*index).abs()).sum();
        // An edge fades only where lines go on beyond it, and only as far as they do:
        // the first line at the top of the view is as clear as the current one.
        let total = geometry.top(geometry.len(), emphasized);
        let fade_top = (scroll / (style.fade_top * height).max(1.0)).clamp(0.0, 1.0);
        let fade_bottom = ((total - scroll - height) / (style.fade_bottom * height).max(1.0)).clamp(0.0, 1.0);
        // Lines also show in the room above and below the column, fading out
        // completely towards the view's edges.
        let (pad_top, pad_bottom) = (style.pad_top, style.pad_bottom);
        geometry
            .visible(scroll - pad_top, height + pad_top + pad_bottom, slack)
            .filter_map(|index| {
                let emphasis = emphasis_of(index);
                let top = geometry.top(index, emphasized) - scroll;
                let line_height = geometry.height(index, emphasis);
                if top > height + pad_bottom || top + line_height < -pad_top {
                    return None;
                }
                // Lines fade towards the top and bottom edges of the column.
                let middle = top + line_height / 2.0;
                let center = middle / height.max(1.0);
                let top_edge = 1.0 - fade_top * (1.0 - smoothstep(0.0, style.fade_top, center));
                let bottom_edge = 1.0 - fade_bottom * smoothstep(1.0 - style.fade_bottom, 1.0, center);
                // And out in the room around it.
                let above = if pad_top > 0.0 { smoothstep(-pad_top, 0.0, middle) } else { 1.0 };
                let below = if pad_bottom > 0.0 { 1.0 - smoothstep(height, height + pad_bottom, middle) } else { 1.0 };
                let edge = top_edge * bottom_edge * above * below;
                (edge > 0.004).then_some(Placed { index, top: top + pad_top, height: line_height, emphasis, edge })
            })
            .collect()
    }
}

/// How a line is drawn: its text, its colours dim and emphasized, and its opacity.
struct LineLooks {
    text: SharedString,
    dim: Rgba,
    bright: Rgba,
    opacity: f32,
    /// For a gap: how far it has counted down, 0 to 1.
    gap: Option<f32>,
    /// For the gap sung now: how far each dot swells with the music (the bass, the
    /// middle, the treble), from 0 to 1; zero for every other line, paused and with
    /// reduced motion.
    breath: [f32; 3],
    /// Whether the last dot draws a breath before the line after the gap.
    inhale: bool,
}

/// How much a dot of the current gap swells with its part of the music, at most.
const BREATH: f32 = 0.1;
/// How much the last dot swells as the line after the gap comes, and over what part of
/// the gap.
const INHALE: f32 = 0.16;
const INHALE_FROM: f32 = 0.88;

/// The dots of a gap: three small dim dots like the pause mark while the gap rests,
/// growing into large ones as it becomes the current line, and shrinking back as the
/// next line takes over (`emphasis`). As the gap counts down to the next line they
/// fill one after another, each over its third of the gap (`progress`), from a faint
/// ring to the colour of a current line; meanwhile they breathe a little with the
/// music, and the last one draws a breath just before the line comes. They are round
/// paths, which GPUI places and sizes at fractions of a pixel: a rounded div snaps to
/// whole device pixels and would step as the dots swell.
fn gap_dots(style: LyricsStyle, looks: &LineLooks, progress: f32, emphasis: f32) -> impl IntoElement {
    let between = |rest: f32, current: f32| rest + (current - rest) * emphasis;
    // At rest the dots sit as the dots of the pause mark do; as the current line they
    // stand apart by most of their size.
    let current_diameter = style.current.size * 0.36;
    let radius = between(style.line.size * 0.2, current_diameter) / 2.0;
    let pitch = between(style.line.size * 0.62, current_diameter * 1.9);
    // An empty dot of the current gap is faint, a full one as bright as a current line;
    // at rest every dot is as dim as the lines around.
    let empty = Rgba { a: looks.dim.a * 0.5, ..looks.dim };
    let ring = mix(looks.dim, empty, emphasis);
    let full = mix(looks.dim, looks.bright, emphasis);
    let inhale = if looks.inhale { INHALE * smoothstep(INHALE_FROM, 1.0, progress) * emphasis } else { 0.0 };
    let dots: [(f32, f32, f32); 3] = std::array::from_fn(|dot| {
        let fill = Easing::InOutCubic.apply((progress * 3.0 - dot as f32).clamp(0.0, 1.0));
        let breath = looks.breath[dot] * emphasis;
        let swell = 1.0 + BREATH * breath + if dot == 2 { inhale } else { 0.0 };
        // The music also lifts a filled dot's light a little.
        let light = 1.0 - BREATH * (1.0 - breath) * emphasis;
        (swell, fill, light)
    });
    let opacity = looks.opacity;
    let centered = style.align == LyricsAlign::Center;
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let middle = f32::from(bounds.center().y);
            let left = if centered { f32::from(bounds.center().x) - 1.5 * pitch } else { f32::from(bounds.origin.x) };
            let disc = |x: f32, r: f32| {
                let (x, y, r) = (px(x), px(middle), px(r));
                let mut path = PathBuilder::fill();
                path.move_to(point(x + r, y));
                path.arc_to(point(r, r), px(0.0), false, true, point(x - r, y));
                path.arc_to(point(r, r), px(0.0), false, true, point(x + r, y));
                path.close();
                path.build().ok()
            };
            for (dot, (swell, fill, light)) in dots.into_iter().enumerate() {
                let x = left + pitch * (dot as f32 + 0.5);
                let r = radius * swell;
                if let Some(path) = disc(x, r) {
                    window.paint_path(path, Rgba { a: ring.a * opacity, ..ring });
                }
                // The fill grows from the dot's middle.
                if fill > 0.0
                    && let Some(path) = disc(x, r * fill)
                {
                    // At rest a filled dot is as dim as an empty one.
                    window.paint_path(path, Rgba { a: full.a * opacity * light * emphasis, ..full });
                }
            }
        },
    )
    .size_full()
}

/// How far a line growing by `emphasis` has turned from its light face to its heavy
/// one: the change of weight sits in the middle of the growth, where the line moves
/// fastest, and is over before the line settles.
fn weight_for(emphasis: f32) -> f32 {
    smoothstep(0.1, 0.8, emphasis)
}

/// The element of a placed line: one text, at the size, weight and colour its
/// emphasis puts it at, between its resting and its current style.
fn line_element(
    placed: &Placed,
    style: LyricsStyle,
    text_width: f32,
    looks: LineLooks,
    shape: Option<&Rc<LyricShape>>,
) -> Div {
    let emphasis = placed.emphasis.clamp(0.0, 1.0);
    let between = |rest: f32, current: f32| rest + (current - rest) * emphasis;
    let line = div()
        .absolute()
        .left(px(style.pad_x))
        .top(px(placed.top))
        .w(px(text_width))
        .h(px(placed.height))
        .rounded(px(10.0));
    if let Some(progress) = looks.gap {
        return line.child(gap_dots(style, &looks, progress, emphasis));
    }
    let size = between(style.line.size, style.current.size);
    let line_height = between(style.line.line, style.current.line);
    let color = mix(looks.dim, looks.bright, emphasis);
    let color = Rgba { a: color.a * looks.opacity, ..color };
    let Some(shape) = shape else {
        // Shaping failed: the plain text, which at least reads.
        return line.flex().items_center().child(
            div()
                .w_full()
                .text_size(px(size))
                .line_height(px(line_height))
                .text_color(color)
                .when(style.align == LyricsAlign::Center, |text| text.text_center())
                .child(looks.text),
        );
    };
    // The rows sit in the middle of the line's height, the rest being its gap.
    let rows_height = shape.rows() as f32 * line_height;
    let look = LyricLook {
        size,
        rest: (style.line.size, style.current.size),
        weight: weight_for(emphasis),
        line_height,
        color,
        centered: style.align == LyricsAlign::Center,
    };
    line.child(
        div()
            .absolute()
            .left_0()
            .top(px((placed.height - rows_height) / 2.0))
            .w(px(text_width))
            .h(px(rows_height))
            .child(lyric_text(shape.clone(), look)),
    )
}

/// How far the dots of the gap at `index` are filled: the current gap as far as it
/// has counted down (`progress`), a gap that has passed fully, so that it shrinks
/// back counted down, and a gap still to come not at all.
fn gap_fill(index: usize, current: Option<usize>, progress: f32) -> f32 {
    match current {
        Some(current) if current == index => progress,
        Some(current) if index < current => 1.0,
        _ => 0.0,
    }
}

/// Whether a line marks an instrumental stretch: it has no words.
fn is_gap(line: &LyricLine) -> bool {
    line.text.trim().is_empty()
}

/// The lines with a gap before the first one when the song takes a while to start
/// singing: the intro counts down too.
fn with_intro(mut lines: Vec<LyricLine>) -> Vec<LyricLine> {
    if lines.first().is_some_and(|first| first.time > INTRO && !is_gap(first)) {
        lines.insert(0, LyricLine { time: 0.0, text: SharedString::default() });
    }
    lines
}

/// The shortest intro that counts down before the first line, in seconds; a gap
/// that is the last line counts down over this long; how far the position may run on
/// with the clock between two feeds.
const INTRO: f32 = 2.0;
const LAST_GAP: f32 = 8.0;
const POSITION_RUN_ON: f32 = 0.3;

fn shown_text(line: &LyricLine) -> SharedString {
    if line.text.trim().is_empty() { PAUSE_MARK.into() } else { line.text.clone() }
}

fn smoothstep(edge_0: f32, edge_1: f32, x: f32) -> f32 {
    if edge_1 <= edge_0 {
        return if x >= edge_1 { 1.0 } else { 0.0 };
    }
    let t = ((x - edge_0) / (edge_1 - edge_0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Rows `text` takes when wrapped at `width`, and its unwrapped width.
fn wrap(text: &SharedString, font: &Font, size: f32, width: f32, window: &Window) -> (usize, f32) {
    let run = TextRun {
        len: text.len(),
        font: font.clone(),
        color: Hsla::default(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    match window.text_system().shape_text(text.clone(), px(size), &[run], Some(px(width)), None) {
        Ok(lines) => {
            let rows = lines.iter().map(|line| line.wrap_boundaries.len() + 1).sum::<usize>().max(1);
            let unwrapped = lines.iter().map(|line| f32::from(line.unwrapped_layout.width)).fold(0.0, f32::max);
            (rows, unwrapped)
        }
        Err(_) => (1, width),
    }
}

/// Rows a text takes at `max_width`, and the narrowest box that still gives that
/// many rows: wrapped lines then have rows of similar length instead of a full row
/// followed by a single word.
fn balanced(text: &SharedString, font: &Font, size: f32, max_width: f32, window: &Window) -> (usize, f32) {
    let (rows, unwrapped) = wrap(text, font, size, max_width, window);
    if rows <= 1 {
        return (1, (unwrapped + 1.0).min(max_width));
    }
    let (mut low, mut high) = ((unwrapped / rows as f32).min(max_width), max_width);
    for _ in 0..7 {
        let middle = (low + high) / 2.0;
        if wrap(text, font, size, middle, window).0 <= rows {
            high = middle;
        } else {
            low = middle;
        }
    }
    (rows, (high + 1.0).min(max_width))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(times: &[f32]) -> Vec<LyricLine> {
        times.iter().map(|time| LyricLine { time: *time, text: "la".into() }).collect()
    }

    #[test]
    fn line_selection_for_a_position() {
        let lines = lines(&[10.0, 20.5, 20.5, 31.0]);
        assert_eq!(line_at(&lines, 0.0), None, "nothing is sung before the first line");
        assert_eq!(line_at(&lines, 9.99), None);
        assert_eq!(line_at(&lines, 10.0), Some(0));
        assert_eq!(line_at(&lines, 15.0), Some(0));
        assert_eq!(line_at(&lines, 20.5), Some(2), "of lines with one timestamp the last is current");
        assert_eq!(line_at(&lines, 30.99), Some(2));
        assert_eq!(line_at(&lines, 1.0e6), Some(3));
        assert_eq!(line_at(&[], 5.0), None);
        assert_eq!(line_at(&lines, f32::NAN), None);
    }

    fn geometry() -> Geometry {
        let normal = vec![Extent { height: 30.0 }; 5];
        let current = vec![Extent { height: 50.0 }; 5];
        Geometry::new(normal, current)
    }

    #[test]
    fn emphasized_lines_push_the_ones_below() {
        let geometry = geometry();
        assert_eq!(geometry.top(0, &[]), 0.0);
        assert_eq!(geometry.top(3, &[]), 90.0);
        assert_eq!(geometry.top(3, &[(1, 1.0)]), 110.0);
        assert_eq!(geometry.top(1, &[(1, 1.0)]), 30.0, "a line does not push itself");
        // Mid-change: line 1 half gone, line 2 half there.
        assert_eq!(geometry.top(3, &[(1, 0.5), (2, 0.5)]), 110.0);
        assert_eq!(geometry.height(2, 0.5), 40.0);
        assert_eq!(geometry.top(5, &[]), 150.0);
    }

    #[test]
    fn current_line_is_scrolled_to_the_anchor_within_the_lines() {
        let normal = vec![Extent { height: 30.0 }; 20];
        let current = vec![Extent { height: 50.0 }; 20];
        let geometry = Geometry::new(normal, current);
        // Line 10 starts at 300 and is 50 high when current: its centre is at 325.
        assert_eq!(geometry.scroll_for(Some(10), 200.0, 0.5), 225.0);
        // Before the first line and early on, the lyrics start at the top.
        assert_eq!(geometry.scroll_for(None, 200.0, 0.5), 0.0);
        assert_eq!(geometry.scroll_for(Some(1), 200.0, 0.5), 0.0);
        assert_eq!(geometry.scroll_for(Some(99), 200.0, 0.5), 0.0);
        // At the end the last line rests at the bottom: 600 + 20 high, 200 shown.
        assert_eq!(geometry.scroll_for(Some(19), 200.0, 0.5), 420.0);
        // Lyrics shorter than the view do not scroll.
        assert_eq!(super::tests::geometry().scroll_for(Some(4), 400.0, 0.5), 0.0);
    }

    #[test]
    fn only_lines_in_the_viewport_are_visible() {
        let normal = vec![Extent { height: 30.0 }; 100];
        let geometry = Geometry::new(normal.clone(), normal);
        assert_eq!(geometry.visible(0.0, 90.0, 0.0), 0..3);
        assert_eq!(geometry.visible(300.0, 90.0, 0.0), 10..13);
        assert_eq!(geometry.visible(310.0, 90.0, 0.0), 10..14);
        assert_eq!(geometry.visible(-500.0, 90.0, 0.0), 0..0);
        assert_eq!(geometry.visible(1.0e6, 90.0, 0.0), 100..100);
        // With slack the range starts earlier, never later.
        assert_eq!(geometry.visible(300.0, 90.0, 40.0).start, 8);
        assert!(Geometry::default().visible(0.0, 100.0, 0.0).is_empty());
    }

    #[test]
    fn a_change_of_track_shows_one_set_of_lines_at_a_time() {
        assert_eq!(swap_halves(0.0), (0.0, 0.0));
        assert_eq!(swap_halves(1.0), (1.0, 1.0));
        for step in 0..=100 {
            let (gone, come) = swap_halves(step as f32 / 100.0);
            assert!(gone >= 1.0 || come <= 0.0, "old lines still there as new ones come at {step}: {gone} {come}");
        }
    }

    #[test]
    fn a_long_intro_counts_down_as_a_gap_of_its_own() {
        let late = vec![LyricLine { time: 12.0, text: "first".into() }];
        let lines = with_intro(late);
        assert_eq!(lines.len(), 2);
        assert!(is_gap(&lines[0]) && lines[0].time == 0.0);
        assert_eq!(line_at(&lines, 3.0), Some(0), "the intro is the current line");
        // A short intro, or one already marked, gets none.
        assert_eq!(with_intro(vec![LyricLine { time: 1.0, text: "la".into() }]).len(), 1);
        assert_eq!(with_intro(vec![LyricLine { time: 9.0, text: " ".into() }]).len(), 1);
        assert!(with_intro(Vec::new()).is_empty());
    }

    #[test]
    fn empty_lines_show_a_pause_mark() {
        assert_eq!(shown_text(&LyricLine { time: 0.0, text: "  ".into() }).as_ref(), PAUSE_MARK);
        assert_eq!(shown_text(&LyricLine { time: 0.0, text: "la".into() }).as_ref(), "la");
    }
}
