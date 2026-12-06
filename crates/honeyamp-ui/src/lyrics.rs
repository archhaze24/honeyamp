//! Synced lyrics: the current line emphasized, its neighbours dimmed, the list
//! gliding as the song advances.
//!
//! The view is told the playback position and works out the line itself
//! ([`line_at`]). Lines differ in height (they wrap, and the current one is set
//! larger), so the view measures every line once per width and then places the
//! lines by arithmetic; only those inside the viewport become elements. When the
//! current line changes, the old and the new line cross-fade between their two
//! sizes while a spring carries the list to its new place.

use std::time::Duration;

use gpui::{
    AnyElement, App, Bounds, Context, Entity, EventEmitter, FocusHandle, Focusable, Font, FontWeight, Hsla,
    MouseButton, Pixels, Rgba, ScrollDelta, ScrollEvent, SharedString, TextRun, Window, div, font, prelude::*, px,
};

use crate::{
    motion::{Clock, Motion, Spring, Tween},
    sized::sized,
    theme::{Frame, TextSize, Theme, text},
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
        }
    }

    /// The style of full-screen lyrics.
    pub fn full_screen() -> Self {
        Self {
            line: TextSize { size: 25.0, line: 34.0 },
            current: TextSize { size: 40.0, line: 48.0 },
            gap: 9.0,
            current_gap: 21.0,
            align: LyricsAlign::Left,
            pad_x: 30.0,
            anchor: 0.48,
            fade_top: 0.3,
            fade_bottom: 0.32,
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
    /// Width of the text box: narrowed so that wrapped lines are balanced.
    width: f32,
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
    /// The width and the two fonts the geometry was measured for.
    measured_for: Option<(f32, SharedString, SharedString)>,
    viewport: f32,
    hovered: Option<usize>,
    focus: FocusHandle,
    /// The line under the keyboard cursor, while the view has the keyboard.
    cursor: Option<usize>,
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
            measured_for: None,
            viewport: 0.0,
            hovered: None,
            focus: cx.focus_handle(),
            cursor: None,
        }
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

    /// Plays from the line under the cursor ([`LyricsEvent::LineActivated`]).
    pub fn activate_cursor(&mut self, cx: &mut Context<Self>) {
        if let Some(index) = self.cursor
            && let Some(line) = self.lines.get(index)
        {
            cx.emit(LyricsEvent::LineActivated { index, time: line.time });
        }
    }

    /// Shows the lyrics of another track, positioned at `position` seconds. Lines
    /// must be ordered by time.
    pub fn set_lines(&mut self, lines: Vec<LyricLine>, position: f32, cx: &mut Context<Self>) {
        self.lines = lines;
        self.current = line_at(&self.lines, position);
        self.emphasis.clear();
        self.manual = Spring::rest(0.0);
        self.measured_for = None;
        self.hovered = None;
        self.cursor = None;
        cx.notify();
    }

    /// Whether there are lyrics to show.
    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    /// The current line.
    pub fn current(&self) -> Option<usize> {
        self.current
    }

    /// Follows the playback position. Costs nothing unless the line changes.
    pub fn set_position(&mut self, position: f32, cx: &mut Context<Self>) {
        let current = line_at(&self.lines, position);
        if current == self.current {
            return;
        }
        let clock = Clock::global(cx);
        let now = clock.now();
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
        // While the cursor is out, the list stays with it.
        if self.measured_for.is_some() && self.cursor.is_none() {
            let goal = self.geometry.scroll_for(current, self.viewport, self.style.anchor);
            clock.spring_to(&mut self.scroll, goal, Spring::SCROLL * 0.45);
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

    /// Measures every line in both styles for a text width.
    fn measure(&mut self, width: f32, family: &SharedString, display_family: &SharedString, window: &Window) {
        let style = self.style;
        let normal_font = font(family.clone());
        let current_family = if style.current.size >= 22.0 { display_family } else { family };
        let current_font = Font { weight: FontWeight::BOLD, ..font(current_family.clone()) };
        let extent = |text: &SharedString, font: &Font, size: TextSize, gap: f32| {
            let (rows, width) = balanced(text, font, size.size, width, window);
            Extent { height: rows as f32 * size.line + 2.0 * gap, width }
        };
        let texts: Vec<SharedString> = self.lines.iter().map(shown_text).collect();
        let normal = texts.iter().map(|text| extent(text, &normal_font, style.line, style.gap)).collect();
        let current = texts.iter().map(|text| extent(text, &current_font, style.current, style.current_gap)).collect();
        self.geometry = Geometry::new(normal, current);
    }

    fn build(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let frame = Frame::begin(window, cx);
        let now = frame.now;
        let palette = frame.palette;
        let style = self.style;
        let (width, height) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
        let text_width = (width - 2.0 * style.pad_x).max(40.0);

        let key = (text_width, frame.font.clone(), frame.display_font.clone());
        let resized = self.viewport != height;
        self.viewport = height;
        if self.measured_for.as_ref() != Some(&key) {
            self.measure(text_width, &frame.font, &frame.display_font, window);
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
        let emphasis_of =
            |line: usize| emphasized.iter().find(|(index, _)| *index == line).map_or(0.0, |(_, emphasis)| *emphasis);

        let scrolling = self.scroll.settle(now);
        let manual = self.manual.settle(now);
        let animating = self.emphasis.iter().any(|(_, tween)| !tween.done(now)) || scrolling || manual;
        if animating {
            window.request_animation_frame();
        }

        let scroll = self.scroll.value(now) + self.manual.value(now);
        let slack: f32 = emphasized.iter().map(|(index, _)| self.geometry.growth(*index).abs()).sum();
        let visible = self.geometry.visible(scroll, height, slack);
        // An edge fades only where lines go on beyond it, and only as far as they do:
        // the first line at the top of the view is as clear as the current one.
        let total = self.geometry.top(self.geometry.len(), &emphasized);
        let fade_top = (scroll / (style.fade_top * height).max(1.0)).clamp(0.0, 1.0);
        let fade_bottom = ((total - scroll - height) / (style.fade_bottom * height).max(1.0)).clamp(0.0, 1.0);
        let current_family = if style.current.size >= 22.0 { frame.display_font.clone() } else { frame.font.clone() };

        let mut content: Vec<AnyElement> = Vec::with_capacity(visible.len());
        for index in visible {
            let emphasis = emphasis_of(index);
            let top = self.geometry.top(index, &emphasized) - scroll;
            let line_height = self.geometry.height(index, emphasis);
            if top > height || top + line_height < 0.0 {
                continue;
            }
            // Lines fade towards the top and bottom edges of the view.
            let center = (top + line_height / 2.0) / height.max(1.0);
            let top_edge = 1.0 - fade_top * (1.0 - smoothstep(0.0, style.fade_top, center));
            let bottom_edge = 1.0 - fade_bottom * smoothstep(1.0 - style.fade_bottom, 1.0, center);
            let edge = top_edge * bottom_edge;
            if edge <= 0.004 {
                continue;
            }
            let text = shown_text(&self.lines[index]);
            let past = self.current.is_some_and(|current| index < current);
            let dim = if self.hovered == Some(index) {
                palette.text_2
            } else if past {
                palette.text_4
            } else {
                palette.text_3
            };
            let variant = |extent: Extent, size: TextSize, color: Rgba, opacity: f32| {
                let text_box = div()
                    .w(px(extent.width))
                    .text_size(px(size.size))
                    .line_height(px(size.line))
                    .text_color(Rgba { a: color.a * opacity, ..color });
                let text_box = match style.align {
                    LyricsAlign::Center => text_box.text_center(),
                    LyricsAlign::Left => text_box,
                };
                let wrapper = div().absolute().inset_0().flex().items_center();
                match style.align {
                    LyricsAlign::Center => wrapper.justify_center(),
                    LyricsAlign::Left => wrapper,
                }
                .child(text_box.child(text.clone()))
            };
            let mut line = div()
                .id(("lyric", index))
                .absolute()
                .left(px(style.pad_x))
                .top(px(top))
                .w(px(text_width))
                .h(px(line_height))
                .rounded(px(10.0))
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
            // The two sizes of a line cross-fade. Squaring keeps the one that is on
            // its way out faint, so the two never read as doubled text.
            if emphasis < 1.0 {
                let opacity = (1.0 - emphasis).powi(2) * edge;
                line = line.child(variant(self.geometry.normal[index], style.line, dim, opacity));
            }
            if emphasis > 0.0 {
                line = line.child(
                    variant(self.geometry.current[index], style.current, palette.text, emphasis.powi(2) * edge)
                        .font_family(current_family.clone())
                        .font_weight(FontWeight::BOLD),
                );
            }
            content.push(line.into_any_element());
        }

        div().w(px(width)).h(px(height)).relative().font_family(frame.font.clone()).children(content).into_any_element()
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
        let normal = vec![Extent { height: 30.0, width: 100.0 }; 5];
        let current = vec![Extent { height: 50.0, width: 120.0 }; 5];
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
        let normal = vec![Extent { height: 30.0, width: 100.0 }; 20];
        let current = vec![Extent { height: 50.0, width: 120.0 }; 20];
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
        let normal = vec![Extent { height: 30.0, width: 100.0 }; 100];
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
    fn empty_lines_show_a_pause_mark() {
        assert_eq!(shown_text(&LyricLine { time: 0.0, text: "  ".into() }).as_ref(), PAUSE_MARK);
        assert_eq!(shown_text(&LyricLine { time: 0.0, text: "la".into() }).as_ref(), "la");
    }
}
