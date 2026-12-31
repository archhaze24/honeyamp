//! Plain lyrics for reading and synced lyrics that follow the song.
//!
//! The view is told the playback position and works out the line itself
//! ([`line_at`]). Lines differ in height (they wrap, and the current one is set
//! larger), so the view measures every line once per width and then places the
//! lines by arithmetic; only those inside the viewport become elements. When the
//! current line changes, the new one grows out of itself into the emphasized size
//! and weight and the old one shrinks back ([`crate::lyric_text`]), while the list
//! glides to its new place along the same curve.

use std::{rc::Rc, time::Duration};

use gpui::{
    AnyElement, App, Bounds, ClickEvent, Context, Div, Entity, EventEmitter, FocusHandle, Focusable, Font, FontWeight,
    Hsla, MouseButton, MouseUpEvent, Pixels, Point, Rgba, ScrollDelta, ScrollEvent, SharedString, TextRun, Window, div,
    font, prelude::*, px,
};

use crate::{
    album_grid::layout::device_scroll,
    lyric_text::{LyricLook, LyricShape, WordFill, lyric_painter},
    motion::{Clock, Motion, Spring, Time, Tween},
    theme::{Frame, TextSize, Theme, text},
    tint::mix,
};

/// One line of lyrics.
#[derive(Clone, Debug, PartialEq)]
pub struct LyricLine {
    /// When the line starts, in seconds from the start of the track. Ignored for plain lyrics.
    pub time: f32,
    /// The text. Empty lines mark verse breaks in plain lyrics and instrumental stretches in synced lyrics.
    pub text: SharedString,
    /// End of this voice, independent of other lines.
    pub end: Option<f32>,
    /// Timed words or syllables in text order.
    pub words: Vec<LyricWord>,
}

/// One timed span of the line.
#[derive(Clone, Debug, PartialEq)]
pub struct LyricWord {
    /// Exclusive UTF-8 byte offset.
    pub until: usize,
    /// Start and end in playback seconds.
    pub start: f32,
    /// End of the colour sweep.
    pub end: f32,
}

impl LyricLine {
    /// A plain or legacy LRC line.
    pub fn new(time: f32, text: impl Into<SharedString>) -> Self {
        Self { time, text: text.into(), end: None, words: Vec::new() }
    }

    // Line ends still delimit instrumental gaps. Only word timings drive
    // independent voices. All other lines follow the usual LRC emphasis.
    fn sweep_end(&self) -> Option<f32> {
        self.end.filter(|_| !self.words.is_empty())
    }

    fn intensity(&self, position: f32, reduced: bool, emphasis: f32) -> Option<f32> {
        let end = self.sweep_end()?;
        if position < self.time {
            return Some(0.0);
        }
        // The last syllable finishes the fill. Keep it until the line gives
        // up emphasis, just like LRC. A backing voice can fade on its own.
        if position >= end {
            let tail = if reduced { 0.0 } else { 1.0 - smoothstep(0.0, WORD_TAIL, position - end) };
            return Some(emphasis.clamp(0.0, 1.0).max(tail));
        }
        if reduced {
            return Some(1.0);
        }
        Some(smoothstep(0.0, ((end - self.time) * 0.25).min(0.14), position - self.time))
    }

    fn fills(&self, position: f32, reduced: bool) -> Vec<WordFill> {
        let mut start = 0;
        self.words
            .iter()
            .map(|word| {
                let progress = if self.end.is_some_and(|end| position >= end) {
                    1.0
                } else if position < word.start {
                    0.0
                } else if reduced || position >= word.end {
                    1.0
                } else {
                    (position - word.start) / (word.end - word.start)
                };
                // Walk Unicode scalars, keeping a fractional byte position for
                // the one glyph through which the colour boundary passes.
                let text = self.text.get(start..word.until).unwrap_or_default();
                // Providers can attach the space to either adjacent word.
                let first = start + text.len() - text.trim_start().len();
                let visible = text.trim();
                let at = progress * visible.chars().count() as f32;
                let boundary = visible
                    .char_indices()
                    .nth(at as usize)
                    .map_or(word.until as f32, |(byte, ch)| (first + byte) as f32 + at.fract() * ch.len_utf8() as f32);
                start = word.until;
                // Short syllables get less contrast to avoid a strobe.
                let shine = if reduced {
                    0.0
                } else {
                    let strength = ((word.end - word.start) / 0.4).clamp(0.0, 1.0);
                    strength * smoothstep(0.0, 0.35, progress) * smoothstep(0.0, 0.4, 1.0 - progress)
                };
                // Use time, not the byte boundary. Ease to rest at both ends
                // and attenuate short syllables so they cannot flick up in one frame.
                let rise = smoothstep(0.0, 0.4, progress);
                let fall = 1.0 - smoothstep(0.5, 1.0, progress);
                let lift = rise * fall * smoothstep(0.08, 0.4, word.end - word.start);
                WordFill { until: word.until, boundary, shine, lift }
            })
            .collect()
    }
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

    /// Give a wrapped lyric up to two rows before reserving space for edge
    /// fades. In the shortest header the current row needs the whole view.
    fn for_height(mut self, height: f32) -> Self {
        let padding = self.pad_top + self.pad_bottom;
        let two_rows = 2. * self.current.line;
        if padding > 0. && height < padding + two_rows {
            let body = (height * 0.8).min(two_rows).max(40.);
            let spare = (height - body).max(0.);
            let first = self.current.line / 2. - body * self.anchor;
            self.pad_top = (spare * self.pad_top / padding).max(first);
            self.pad_bottom = (spare - self.pad_top).max(0.);
        }
        self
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

/// A position in plain lyrics, independent of wrapping, font size and viewport.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ReadingPlace {
    line: usize,
    fraction: f32,
}

impl ReadingPlace {
    fn with_timings(self, old: &[LyricLine], new: &[LyricLine]) -> Option<Self> {
        let index = word_near(old, self.line, 0)?;
        let line = matching_line(index, old, new)?;
        Some(Self { line, fraction: if index == self.line { self.fraction } else { 0.0 } })
    }
}

/// What the user did in the lyrics.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LyricsEvent {
    /// Carry the current verse to other layouts of the same plain lyrics.
    Reading(ReadingPlace),
    /// A line was clicked: play from its time.
    LineActivated {
        /// Index of the line.
        index: usize,
        /// Its time in seconds.
        time: f32,
    },
    /// Open lyrics actions at the pointer.
    ContextMenu {
        /// The clicked line's index, if any.
        line: Option<usize>,
        /// The position of the pointer in the window.
        position: Point<Pixels>,
    },
}

/// The line that is being sung at `position`: the last line that has started. `None`
/// before the first line. Lines must be ordered by time.
///
/// ```
/// use honeyamp_ui::lyrics::{LyricLine, line_at};
///
/// let lines = [
///     LyricLine::new(12.0, "first"),
///     LyricLine::new(20.5, "second"),
/// ];
/// assert_eq!(line_at(&lines, 3.0), None);
/// assert_eq!(line_at(&lines, 15.0), Some(0));
/// assert_eq!(line_at(&lines, 20.5), Some(1));
/// ```
pub fn line_at(lines: &[LyricLine], position: f32) -> Option<usize> {
    // A millisecond timestamp may land just before its boundary when
    // seeking to an integral audio frame while paused.
    lines.partition_point(|line| line.time <= position + 0.0005).checked_sub(1)
}

/// Whether `lines` have words to sing: not only empty lines, notes (`♪`) or a mark that
/// the track is instrumental (`[Instrumental]`, `(instrumental)`). Lyrics without words
/// are shown as no lyrics.
///
/// ```
/// use honeyamp_ui::lyrics::{LyricLine, has_words};
///
/// let line = |text: &str| LyricLine::new(0.0, text);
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

pub(crate) mod instrumental;
pub use instrumental::PanelOverlay;
mod pulse;
mod strings;

/// Animation shown with the instrumental label.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum InstrumentalStyle {
    /// Centred spectrum bars.
    Pulse,
    /// Three travelling waves.
    Strings,
}

/// Keep the artwork and its localised label together through track changes.
#[derive(Clone, PartialEq, Eq)]
pub enum LyricsNote {
    /// No lyrics were found.
    Missing(SharedString),
    /// The instrumental or missing lyrics label with the selected artwork.
    Illustrated(SharedString, Option<InstrumentalStyle>),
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
///
/// Heights and resting scroll offsets are whole device pixels, so that at rest every
/// line sits on the pixel grid: a line that starts or stops changing size is drawn
/// where it was, whether it is placed exactly or on the grid ([`Placed::all`]).
#[derive(Clone, Debug, Default, PartialEq)]
struct Geometry {
    normal: Vec<Extent>,
    current: Vec<Extent>,
    /// `prefix[i]` is the top of line `i` when no line is emphasized.
    prefix: Vec<f32>,
    /// Device pixels per pixel; 0 leaves every length as it is.
    scale: f32,
}

impl Geometry {
    /// The geometry of lines of these heights, rounded to whole device pixels at
    /// `scale` device pixels per pixel.
    fn new(normal: Vec<Extent>, current: Vec<Extent>, scale: f32) -> Self {
        let device = |extents: Vec<Extent>| -> Vec<Extent> {
            extents.into_iter().map(|extent| Extent { height: device_scroll(extent.height, scale) }).collect()
        };
        let (normal, current) = (device(normal), device(current));
        let mut prefix = Vec::with_capacity(normal.len() + 1);
        let mut top = 0.0;
        prefix.push(top);
        for extent in &normal {
            top += extent.height;
            prefix.push(top);
        }
        Self { normal, current, prefix, scale }
    }

    /// `value` on whole device pixels.
    fn device(&self, value: f32) -> f32 {
        device_scroll(value, self.scale)
    }

    fn len(&self) -> usize {
        self.normal.len()
    }

    /// How much taller line `index` is when it is the current one.
    fn growth(&self, index: usize) -> f32 {
        self.current[index].height - self.normal[index].height
    }

    /// How far the lines above line `index` push it down, given the emphasized lines
    /// as `(index, emphasis 0..=1)`.
    fn grown(&self, index: usize, emphasized: &[(usize, f32)]) -> f32 {
        emphasized.iter().filter(|(line, _)| *line < index).map(|(line, e)| e * self.growth(*line)).sum()
    }

    /// Top of a line, given the emphasized lines as `(index, emphasis 0..=1)`.
    fn top(&self, index: usize, emphasized: &[(usize, f32)]) -> f32 {
        self.prefix[index.min(self.len())] + self.grown(index, emphasized)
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
    /// view. On whole device pixels.
    fn scroll_for(&self, current: Option<usize>, viewport: f32, anchor: f32) -> f32 {
        let focus = match current {
            Some(index) if index < self.len() => self.prefix[index] + self.current[index].height / 2.0,
            _ => 0.0,
        };
        self.device((focus - viewport * anchor).clamp(0.0, self.max_scroll(current, viewport)))
    }

    /// Wheel scrolling returns to the keyboard cursor while it holds the list.
    /// With no cursor the manual offset goes away and playback takes over.
    fn manual_rest(&self, cursor: Option<usize>, current: Option<usize>, viewport: f32, anchor: f32, base: f32) -> f32 {
        let Some(index) = cursor.filter(|&i| i < self.len()) else { return 0.0 };
        // Moving the cursor doesn't enlarge its line. Only the sung line grows.
        let above = current.filter(|&i| i < index).map_or(0.0, |i| self.growth(i));
        let height = self.height(index, if current == Some(index) { 1.0 } else { 0.0 });
        let focus = self.prefix[index] + above + height * 0.5;
        self.device((focus - viewport * anchor).clamp(0.0, self.max_scroll(current, viewport))) - base
    }

    fn cursor_visible(&self, index: usize, emphasized: &[(usize, f32)], scroll: f32, viewport: f32) -> bool {
        let emphasis = emphasized.iter().find(|(i, _)| *i == index).map_or(0.0, |(_, e)| *e);
        let height = self.height(index, emphasis);
        let top = self.top(index, emphasized) - scroll;
        // A single paragraph may be taller than the viewport.
        (top + height).min(viewport) - top.max(0.0) >= height.min(viewport) * 0.5
    }

    /// The lines that may intersect a viewport at a scroll offset. `slack` bounds
    /// how far emphasized lines can have pushed the others.
    fn visible(&self, scroll: f32, viewport: f32, slack: f32) -> std::ops::Range<usize> {
        let bottoms = self.prefix.get(1..).unwrap_or_default();
        let first = bottoms.partition_point(|bottom| *bottom + slack <= scroll);
        let end = self.prefix.partition_point(|top| *top < scroll + viewport);
        first.min(self.len())..end.min(self.len())
    }

    /// The line at the reading position.
    fn reading_line(&self, scroll: f32, viewport: f32, anchor: f32) -> Option<usize> {
        let last = self.len().checked_sub(1)?;
        Some(self.prefix[1..].partition_point(|bottom| *bottom <= scroll + viewport * anchor).min(last))
    }

    fn place(&self, offset: f32) -> Option<ReadingPlace> {
        let line = self.reading_line(offset, 0.0, 0.0)?;
        let fraction = ((offset - self.prefix[line]) / self.normal[line].height.max(1.0)).clamp(0.0, 1.0);
        Some(ReadingPlace { line, fraction })
    }

    fn restore(&self, place: ReadingPlace, viewport: f32) -> f32 {
        let Some(row) = self.normal.get(place.line) else { return 0.0 };
        let offset = self.prefix[place.line] + row.height * place.fraction;
        self.device(offset.clamp(0.0, self.max_scroll(None, viewport)))
    }

    fn reading_scroll(&self, index: usize, viewport: f32, anchor: f32) -> f32 {
        let focus = self.prefix[index] + self.normal[index].height / 2.0;
        self.device((focus - viewport * anchor).clamp(0.0, self.max_scroll(None, viewport)))
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Timing {
    Plain,
    /// Timing arrived during manual reading. Hold until input goes quiet.
    Holding,
    Synced,
}

impl Timing {
    fn current(self, lines: &[LyricLine], position: f32) -> Option<usize> {
        match self {
            Self::Plain | Self::Holding => None,
            Self::Synced => singing_anchor(lines, position),
        }
    }
}

/// Keep the leading phrase in place as a second voice joins it. A short
/// trailing echo can finish without scrolling the whole page for a beat.
fn singing_anchor(lines: &[LyricLine], position: f32) -> Option<usize> {
    let latest = line_at(lines, position)?;
    let Some(tail) = lines[latest].sweep_end() else { return Some(latest) };
    let mut anchor = latest;
    for index in (latest.saturating_sub(2)..latest).rev() {
        let Some(end) = lines[index].sweep_end() else { break };
        if end <= lines[latest].time || (end <= position && tail > end + 0.5) {
            break;
        }
        anchor = index;
    }
    Some(anchor)
}

fn cursor_target(start: Option<usize>, delta: isize, last: usize) -> usize {
    match start {
        Some(from) => from.saturating_add_signed(delta).min(last),
        None if delta == isize::MAX => last,
        None => 0,
    }
}

/// Blank verse separators occupy space but never hide the reading cursor.
fn word_near(lines: &[LyricLine], target: usize, delta: isize) -> Option<usize> {
    let up = || (0..=target).rev().find(|&index| !is_gap(&lines[index]));
    let down = || (target..lines.len()).find(|&index| !is_gap(&lines[index]));
    if delta < 0 { up().or_else(down) } else { down().or_else(up) }
}

/// Keep the same verse through inserted intros, omitted blank lines and repeated choruses.
fn matching_line(index: usize, old: &[LyricLine], new: &[LyricLine]) -> Option<usize> {
    let last = new.len().checked_sub(1)?;
    let text = old.get(index)?.text.trim();
    Some(
        new.iter()
            .enumerate()
            .filter(|(_, line)| line.text.trim() == text)
            .map(|(i, _)| i)
            .min_by_key(|i| i.abs_diff(index))
            .unwrap_or(index.min(last)),
    )
}

/// Offsets from the selected line, so the highlight moves with the list
/// even while the user scrolls or the singing line changes size.
#[derive(Clone, Copy)]
struct ReadingHighlight {
    index: usize,
    top: Tween,
    height: Tween,
}

impl ReadingHighlight {
    fn follow(
        previous: Option<Self>,
        index: usize,
        top: f32,
        height: f32,
        previous_bounds: Option<(f32, f32)>,
        clock: &Clock,
        now: Time,
    ) -> Self {
        let still = Self { index, top: Tween::fixed(0.), height: Tween::fixed(0.) };
        let (Some(old), Some((y, h))) = (previous, previous_bounds) else { return still };
        if clock.reduce_motion() || index.abs_diff(old.index) > 2 {
            return still;
        }
        if index == old.index {
            return old;
        }
        let motion = Motion { seconds: 0.13, moves: true, ..Motion::POPUP_SHOW };
        let settle = |delta| clock.tween_at(now, delta, 0., motion);
        Self { index, top: settle(y + old.top.value(now) - top), height: settle(h + old.height.value(now) - height) }
    }
}

/// The lyrics view.
pub struct LyricsView {
    lines: Vec<LyricLine>,
    timing: Timing,
    /// Line and offset to restore after measuring the synced text.
    reading_line: Option<(usize, f32)>,
    place: Option<ReadingPlace>,
    style: LyricsStyle,
    current: Option<usize>,
    /// Lines that are gaining or losing the emphasis: `(index, emphasis)`.
    emphasis: Vec<(usize, Tween)>,
    scroll: ListScroll,
    /// What the user added to the scroll offset with the wheel.
    manual: Spring,
    return_timer: Option<gpui::Task<()>>,
    geometry: Geometry,
    /// Every line shaped for drawing at any size between its two styles.
    shapes: Vec<Option<Rc<LyricShape>>>,
    /// The width, the two fonts and the device pixels per pixel the geometry was
    /// measured for.
    measured_for: Option<(f32, SharedString, SharedString, f32)>,
    viewport: f32,
    menu_anchor: (Option<usize>, Point<Pixels>),
    hovered: Option<usize>,
    hover_fades: Vec<(usize, Tween)>,
    highlight: Option<ReadingHighlight>,
    focus: FocusHandle,
    /// The line under the keyboard cursor, while the view has the keyboard.
    cursor: Option<usize>,
    cursor_suspended: bool,
    /// The lyrics of the track before, fading out after a change of track.
    outgoing: Option<Outgoing>,
    /// What was actually painted before a seek or track change reset the clock.
    drawn: Option<LyricsFrame>,
    word_tick: Option<crate::power::PlayingTick>,
    // Only the last layout knows whether motion can reuse its input targets.
    line_tick: Option<Entity<()>>,
    /// How far the change of track has come: the old lines fade out and drift up,
    /// then the new ones fade in from a little below.
    change: LyricsChange,
    /// The playback position last told and when, to count down an instrumental gap
    /// between feeds.
    position: (f32, Time),
    playing: bool,
    /// Dots on screen without a frame scheduled. A seek or feed can move them.
    resting_gap: Option<f32>,
}

struct FadingLine {
    index: usize,
    position: f32,
    gap_fill: f32,
}

struct LyricsFrame {
    paused: bool,
    // Positions of unfinished lines still shrinking after a line seek.
    fading: Vec<FadingLine>,
    seek_start: Option<f32>,
    emphasis: Vec<(usize, f32)>,
    scroll: f32,
    current: Option<usize>,
    gap_progress: f32,
    position: f32,
    reduced: bool,
    sung: Rgba,
}

impl LyricsFrame {
    fn seek(&mut self, target: f32) {
        self.seek_start = Some(target);
        for &(index, _) in &self.emphasis {
            if !self.fading.iter().any(|line| line.index == index) {
                self.fading.push(FadingLine { index, position: self.position, gap_fill: self.gap_fill(index) });
            }
        }
    }

    // A seek skips the rest of the countdown. Shrink the dots with the
    // fill that was on screen, even across several quick line jumps.
    fn gap_fill(&self, index: usize) -> f32 {
        if self.current == Some(index) {
            self.gap_progress
        } else if let Some(line) = self.fading.iter().find(|line| line.index == index) {
            line.gap_fill
        } else {
            f32::from(self.current.is_some_and(|current| index < current))
        }
    }

    fn apply_words(&self, index: usize, line: &LyricLine, emphasis: f32, looks: &mut LineLooks) -> bool {
        if looks.gap.is_some() || line.words.is_empty() {
            return false;
        }
        let frozen = self.fading.iter().find(|line| line.index == index);
        if self.paused && frozen.is_none() {
            // At an exact seek there is no elapsed time to advance the fill.
            if self.current == Some(index) && (self.position - line.time).abs() <= 0.0005 {
                looks.bright = looks.dim;
                return false;
            }
            if self.current != Some(index) && line.end.is_some_and(|end| end <= self.position + 0.0005) {
                looks.bright = looks.dim;
                return false;
            }
        }
        let position = frozen.map_or(self.position, |line| line.position);
        let Some(mut level) = line.intensity(position, self.reduced, emphasis) else { return false };
        looks.bright = looks.dim;
        if frozen.is_some() {
            level = level.min(emphasis);
        } else if self.current != Some(index)
            && self.seek_start.is_some_and(|start| line.end.is_some_and(|end| end <= start))
        {
            // Landing just past a line must not start its natural playback tail.
            return false;
        }
        if level > 0.0 {
            looks.sweep = Some(crate::lyric_text::Sweep {
                words: line.fills(position, self.reduced),
                ink: mix(looks.dim, self.sung, level),
            });
        }
        frozen.is_none() && position >= line.time && line.end.is_some_and(|end| position < end + WORD_TAIL)
    }
}

/// The lines of the track before, frozen where they were when the track changed.
struct Outgoing {
    lines: Vec<LyricLine>,
    plain: bool,
    geometry: Geometry,
    shapes: Vec<Option<Rc<LyricShape>>>,
    frame: LyricsFrame,
    style: LyricsStyle,
    text_width: f32,
}

/// How far the old lines drift up, and the new ones come up, while the track changes.
const CHANGE_DRIFT: f32 = 14.0;

const LINE_FADE: Motion = Motion { seconds: 0.22, ..crate::fades::SWAP_HALF };

struct LyricsChange {
    leaving: Tween,
    arriving: Tween,
    /// Opacity of the outgoing lines when their fade began.
    from: f32,
}

impl LyricsChange {
    fn still() -> Self {
        Self { leaving: Tween::fixed(1.0), arriving: Tween::fixed(1.0), from: 0.0 }
    }

    /// Snapshot the current lines only if they have begun to appear. Otherwise
    /// the lines already fading out keep their place through a second change.
    fn replace(&mut self, clock: &Clock, now: Time, was_empty: bool, empty: bool) -> bool {
        let shown = self.arriving.value(now);
        if !was_empty && shown == 0.0 {
            return false;
        }
        let start = if was_empty {
            // The empty track's note has its own fade. On a quick return the
            // previous lyrics may already be gone while the note is still visible.
            now.after(crate::fades::SWAP_HALF.seconds).max_with(self.leaving.end())
        } else {
            let fade = if empty { crate::fades::SWAP_HALF } else { LINE_FADE };
            self.from = shown;
            self.leaving = clock.tween_at(now, 0.0, 1.0, Motion { seconds: shown * fade.seconds, ..fade });
            self.leaving.end()
        };
        self.arriving = clock.tween_at(start, 0.0, 1.0, LINE_FADE);
        !was_empty
    }

    fn outgoing(&self, now: Time) -> (f32, f32) {
        let gone = self.leaving.value(now);
        // Continue from the opacity and vertical offset reached on entry.
        (self.from * (1.0 - gone), self.from - 1.0 + self.from * gone)
    }
}

impl EventEmitter<LyricsEvent> for LyricsView {}

impl Focusable for LyricsView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl LyricsView {
    /// The visible keyboard or playing line and the menu position beside it.
    pub fn menu_anchor(&self) -> (Option<usize>, Point<Pixels>) {
        self.menu_anchor
    }

    /// An empty lyrics view.
    pub fn new(style: LyricsStyle, cx: &mut Context<Self>) -> Self {
        // A new font is noticed by the next frame through `measured_for`.
        cx.observe_global::<Theme>(|_, cx| cx.notify()).detach();
        Self {
            lines: Vec::new(),
            timing: Timing::Synced,
            reading_line: None,
            place: None,
            style,
            current: None,
            emphasis: Vec::new(),
            scroll: ListScroll::rest(0.0),
            manual: Spring::rest(0.0),
            return_timer: None,
            geometry: Geometry::default(),
            shapes: Vec::new(),
            measured_for: None,
            viewport: 0.0,
            menu_anchor: (None, Point::default()),
            hovered: None,
            hover_fades: Vec::new(),
            highlight: None,
            focus: cx.focus_handle(),
            cursor: None,
            cursor_suspended: false,
            outgoing: None,
            drawn: None,
            word_tick: None,
            line_tick: None,
            change: LyricsChange::still(),
            position: (0.0, Time(0.0)),
            playing: false,
            resting_gap: None,
        }
    }

    /// Whether the current line is an instrumental gap (or the intro before the first
    /// line), whose dots count down to the next line.
    pub fn in_gap(&self) -> bool {
        self.current.and_then(|index| self.lines.get(index)).is_some_and(is_gap)
    }

    /// Pauses or resumes the countdown between position updates.
    pub fn set_playing(&mut self, playing: bool, cx: &mut Context<Self>) {
        if self.playing != playing {
            self.playing = playing;
            self.word_tick = None;
            self.position.1 = Clock::global(cx).now();
            if self.in_gap() || self.lines.iter().any(|line| line.sweep_end().is_some()) {
                cx.notify();
            }
        }
    }

    /// The line under the keyboard cursor. The cursor appears with the first move
    /// while the view has the keyboard and goes when it loses it; meanwhile the list
    /// stays where the cursor is instead of following the song.
    pub fn cursor(&self) -> Option<usize> {
        self.cursor
    }

    /// A narrow window temporarily gives the keyboard to the full-screen layout.
    /// The sidebar can still paint during the transition.
    pub fn suspend_cursor(&mut self, suspended: bool) {
        self.cursor_suspended = suspended;
    }

    /// A closed panel can lose focus without painting another frame.
    pub fn clear_cursor(&mut self, cx: &mut Context<Self>) {
        if self.cursor.take().is_some() && self.timing == Timing::Synced {
            let clock = Clock::global(cx);
            let now = clock.now();
            let goal = self.geometry.scroll_for(self.current, self.viewport, self.style.anchor);
            self.scroll.spring_to(clock, now, goal, Spring::SCROLL * 0.45);
            clock.spring_to(&mut self.manual, 0.0, Spring::SCROLL * 0.5);
        }
    }

    fn manual_rest(&self) -> f32 {
        if self.timing != Timing::Synced
            && let Some(index) = self.cursor.filter(|&i| i < self.geometry.len())
        {
            return self.geometry.reading_scroll(index, self.viewport, self.style.anchor);
        }
        self.geometry.manual_rest(self.cursor, self.current, self.viewport, self.style.anchor, self.scroll.target())
    }

    /// A wheel gesture can leave the keyboard selection outside the panel.
    pub fn reveal_hidden_cursor(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(index) = self.cursor.filter(|&i| i < self.geometry.len()) else { return false };
        let now = Clock::global(cx).now();
        let scroll = self.scroll.value(now) + self.manual.value(now);
        let emphasized = emphasis_at(&self.emphasis, self.current, now);
        if self.geometry.cursor_visible(index, &emphasized, scroll, self.viewport) {
            return false;
        }
        self.move_cursor(0, cx);
        true
    }

    /// Moves the cursor by `delta` lines (negative: up), stopping at the first and
    /// the last line. The first move starts from the current line.
    pub fn move_cursor(&mut self, delta: isize, cx: &mut Context<Self>) {
        let Some(last) = self.lines.len().checked_sub(1) else { return };
        let clock = Clock::global(cx);
        let mut start = self.cursor.or(self.current);
        if start.is_none() && self.timing != Timing::Synced && self.manual.target() > 0.0 {
            start = self.geometry.reading_line(self.manual.value(clock.now()), self.viewport, self.style.anchor);
        }
        let target = cursor_target(start, delta, last);
        self.cursor = if self.is_plain() { word_near(&self.lines, target, delta) } else { Some(target) };
        // The cursor line goes where the current line would be.
        let offset = self.manual_rest();
        self.return_timer = None;
        clock.spring_to(&mut self.manual, offset, Spring::SCROLL * 0.6);
        if self.timing == Timing::Holding {
            self.return_after_idle(cx);
        }
        self.share_place(cx);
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
        if !self.is_plain()
            && let Some(index) = self.cursor
            && let Some(line) = self.lines.get(index)
        {
            cx.emit(LyricsEvent::LineActivated { index, time: line.time });
        }
    }

    /// Plays from a line picked with the pointer and resumes following it.
    pub fn activate_line(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.is_plain() {
            return;
        }
        let Some(time) = self.lines.get(index).map(|line| line.time) else { return };
        self.timing = Timing::Synced;
        self.place = None;
        self.reading_line = None;
        let clock = Clock::global(cx);
        let now = clock.now();
        let held = self.cursor.take().is_some();
        if self.scroll.absorb_manual(&mut self.manual, now) || held {
            self.return_timer = None;
            let target = singing_anchor(&self.lines, time);
            // A change of line starts the glide on the playback feed. A line that
            // is already current or a held keyboard cursor needs the move here.
            if self.current == target || held {
                let goal = self.geometry.scroll_for(target, self.viewport, self.style.anchor);
                self.scroll.glide_to(clock, now, goal);
            }
            cx.notify();
        }
        cx.emit(LyricsEvent::LineActivated { index, time });
    }

    /// Shows untimed lyrics. The reader controls the scroll position.
    pub fn set_plain_lines(&mut self, lines: Vec<LyricLine>, cx: &mut Context<Self>) {
        self.replace_lines(lines, None, cx);
    }

    /// Whether these lyrics have no timings.
    pub fn is_plain(&self) -> bool {
        self.timing == Timing::Plain
    }

    /// Shows synced lyrics, positioned at `position` seconds. Lines
    /// must be ordered by time. The lines shown before fade out, then the new ones fade
    /// in; the same lines again change nothing, and the same lines at other times (a
    /// new lyrics offset) only move the current line on.
    pub fn set_lines(&mut self, lines: Vec<LyricLine>, position: f32, cx: &mut Context<Self>) {
        self.replace_lines(with_gaps(lines), Some(position), cx);
    }

    fn replace_lines(&mut self, lines: Vec<LyricLine>, position: Option<f32>, cx: &mut Context<Self>) {
        if self.is_plain() == position.is_none() && lines == self.lines {
            if let Some(position) = position {
                self.set_position(position, cx);
            }
            return;
        }
        // The same lines at other times (the lyrics offset changed): they keep their
        // places, and the current line moves on as it does when the song moves on.
        let same_text =
            lines.len() == self.lines.len() && lines.iter().zip(&self.lines).all(|(new, old)| new.text == old.text);
        if same_text
            && !self.is_plain()
            && let Some(position) = position
        {
            self.lines = lines;
            if self.in_gap() {
                cx.notify();
            }
            self.set_position(position, cx);
            return;
        }
        let clock = Clock::global(cx);
        let now = clock.now();
        let scroll = self.scroll.value(now) + self.manual.value(now);
        let holding = self.is_plain()
            && position.is_some()
            && !lines.is_empty()
            && (self.cursor.is_some() || self.place.is_some() || scroll > 0.0 || self.manual.target() > 0.0);
        self.reading_line = None;
        let place = self.place.take();
        if holding {
            self.cursor = self.cursor.and_then(|index| matching_line(index, &self.lines, &lines));
            self.reading_line = self
                .geometry
                .reading_line(scroll, self.viewport, self.style.anchor)
                // A verse separator may be missing from the synced version.
                .and_then(|index| word_near(&self.lines, index, 0))
                .and_then(|index| {
                    let line = matching_line(index, &self.lines, &lines)?;
                    Some((line, self.geometry.prefix[index] - scroll))
                });
            // A hidden layout may have received a reading place before its first measurement.
            if self.reading_line.is_none() {
                self.place = place.and_then(|place| place.with_timings(&self.lines, &lines));
            }
        } else {
            self.cursor = None;
        }
        let old = std::mem::take(&mut self.lines);
        let drawn = self.drawn.take();
        if self.change.replace(clock, now, old.is_empty(), lines.is_empty()) {
            self.outgoing = match (&self.measured_for, drawn) {
                (Some((text_width, _, _, _)), Some(frame)) => Some(Outgoing {
                    lines: old,
                    plain: self.is_plain(),
                    geometry: std::mem::take(&mut self.geometry),
                    shapes: std::mem::take(&mut self.shapes),
                    frame,
                    style: self.style.for_width(*text_width + 2.0 * self.style.pad_x),
                    text_width: *text_width,
                }),
                _ => None,
            };
        }
        self.lines = lines;
        self.timing = match position {
            None => Timing::Plain,
            Some(_) if holding => Timing::Holding,
            Some(_) => Timing::Synced,
        };
        self.position = (position.unwrap_or_default(), now);
        self.current = self.timing.current(&self.lines, self.position.0);
        self.emphasis.clear();
        self.scroll = ListScroll::rest(0.0);
        self.manual = Spring::rest(0.0);
        self.return_timer = None;
        self.measured_for = None;
        self.hovered = None;
        self.hover_fades.clear();
        self.highlight = None;
        if holding {
            self.return_after_idle(cx);
        }
        cx.notify();
    }

    /// How far the current line, taken as a gap, has counted down to the next line at
    /// `now`, from 0 to 1.
    fn gap(&self, now: Time) -> Gap {
        let Some(current) = self.current.filter(|current| *current < self.lines.len()) else { return Gap::default() };
        let start = self.lines[current].time;
        let end =
            self.lines.get(current + 1).map(|next| next.time).or(self.lines[current].end).unwrap_or(start + LAST_GAP);
        let (position, at) = self.position;
        Gap::at(start, end, position, now.since(at), self.playing)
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
        if self.is_plain() {
            return Vec::new();
        }
        self.lines.iter().map(|line| (line.time, !is_gap(line))).collect()
    }

    /// Follows playback, redrawing when the line changes or resting dots move.
    pub fn set_position(&mut self, position: f32, cx: &mut Context<Self>) {
        self.follow_position(position, false, cx);
    }

    /// A line seek jumps the playback clock while the old line is still visible.
    pub fn follow_position(&mut self, position: f32, line_seek: bool, cx: &mut Context<Self>) {
        if self.is_plain() {
            return;
        }
        let clock = Clock::global(cx);
        let now = clock.now();
        if position.is_finite() {
            if self.word_tick.is_some() && jumped(self.position.0, now.since(self.position.1), position) {
                self.word_tick = None;
            }
            self.position = (position, now);
        }
        let current = if self.playing
            && !line_seek
            && !clock.reduce_motion()
            && !crate::power::still(cx)
            && self.cursor.is_none()
            && self.timing == Timing::Synced
        {
            playback_anchor(&self.lines, position)
        } else {
            self.timing.current(&self.lines, position)
        };
        if line_seek && let Some(frame) = &mut self.drawn {
            frame.seek(position);
            self.word_tick = None;
        }
        if current == self.current {
            if current.is_some_and(|i| self.lines[i].sweep_end().is_some())
                || self.resting_gap.is_some_and(|shown| self.in_gap() && self.gap(now).progress != shown)
            {
                let tick = self.line_tick.as_ref().map_or_else(|| cx.entity_id(), Entity::entity_id);
                crate::power::notify_playback_view(tick, cx);
            }
            return;
        }
        pass_emphasis(&mut self.emphasis, self.current, current, clock, now);
        self.current = current;
        // While the cursor is out, the list stays with it.
        if self.measured_for.is_some() && self.cursor.is_none() {
            let goal = self.geometry.scroll_for(current, self.viewport, self.style.anchor);
            let limit = self.geometry.max_scroll(current, self.viewport);
            self.scroll.follow(clock, now, goal, limit, &mut self.manual);
        }
        cx.notify();
    }

    /// Consume line keys while reading, including during the handoff to timed lyrics.
    /// Once the current line lights up, the keys can seek again.
    pub fn step_reader(&mut self, next: bool, count: u32, cx: &mut Context<Self>) -> bool {
        if self.timing == Timing::Synced {
            // A line seek ends manual browsing immediately. Absorb the wheel
            // offset before the playback feed retargets the glide.
            let clock = Clock::global(cx);
            let now = clock.now();
            if self.scroll.absorb_manual(&mut self.manual, now) {
                self.return_timer = None;
                self.scroll.glide_to(
                    clock,
                    now,
                    self.geometry.scroll_for(self.current, self.viewport, self.style.anchor),
                );
                cx.notify();
            }
            return false;
        }
        if self.viewport <= 0.0 {
            return true;
        }
        let step = (self.style.line.line + 2.0 * self.style.gap).min(self.viewport) * count.max(1) as f32;
        self.scroll_reader(if next { step } else { -step }, cx);
        true
    }

    /// Page through either kind of lyrics without moving playback. Leave a
    /// row of context where there is room, even in a short stacked window.
    pub fn page_reader(&mut self, half_pages: isize, cx: &mut Context<Self>) {
        let half = self.viewport * 0.5;
        let page = (self.viewport - self.style.line.line).max(half);
        let step = if half_pages.unsigned_abs() == 1 { half } else { page };
        self.scroll_reader(step * half_pages.signum() as f32, cx);
    }

    fn scroll_reader(&mut self, delta: f32, cx: &mut Context<Self>) {
        let base = self.scroll.target();
        let most = self.geometry.max_scroll(self.current, self.viewport);
        let offset = (self.manual.target() + delta).clamp(-base, most - base);
        Clock::global(cx).spring_to(&mut self.manual, offset, Spring::SCROLL);
        self.reader_moved(cx);
    }

    fn share_place(&mut self, cx: &mut Context<Self>) {
        if self.timing != Timing::Synced
            && let Some(place) = self.geometry.place(self.manual.target())
        {
            self.place = Some(place);
            cx.emit(LyricsEvent::Reading(place));
        }
    }

    /// Keep a hidden layout at the same verse, including before its first measurement.
    pub fn follow_reader(&mut self, place: ReadingPlace, cx: &mut Context<Self>) {
        if self.timing != Timing::Synced && place.line < self.lines.len() {
            self.place = Some(place);
            self.reading_line = None;
            if self.timing == Timing::Holding {
                self.return_after_idle(cx);
            }
            self.cursor = None;
            self.manual = Spring::rest(self.geometry.restore(place, self.viewport));
            cx.notify();
        }
    }

    fn on_scroll(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let _work = crate::debug::ui_work(cx, "input: lyrics scroll");
        let clock = Clock::global(cx);
        let now = clock.now();
        // The list can be moved until its first line is at the top or its last line
        // at the bottom.
        let base = self.scroll.target();
        let most = self.geometry.max_scroll(self.current, self.viewport);
        match event.delta {
            ScrollDelta::Pixels(delta) => {
                let offset = (self.manual.value(now) - f32::from(delta.y)).clamp(-base, most - base);
                self.manual = Spring::rest(offset);
            }
            ScrollDelta::Lines(delta) => {
                let step = delta.y * self.style.line.line * 1.5;
                let offset = (self.manual.target() - step).clamp(-base, most - base);
                clock.spring_to_at(now, &mut self.manual, offset, Spring::SCROLL);
            }
        }
        self.reader_moved(cx);
    }

    fn reader_moved(&mut self, cx: &mut Context<Self>) {
        self.share_place(cx);
        if !self.is_plain() {
            self.return_after_idle(cx);
        }
        cx.notify();
    }

    fn return_after_idle(&mut self, cx: &mut Context<Self>) {
        // Replacing the task cancels the previous wait before it wakes the UI.
        self.return_timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(MANUAL_SCROLL_HOLD).await;
            this.update(cx, |this, cx| {
                let _work = crate::debug::ui_work(cx, "timer: lyrics scroll");
                if this.timing == Timing::Holding {
                    this.timing = Timing::Synced;
                    this.place = None;
                    this.reading_line = None;
                    this.cursor = None;
                    let clock = Clock::global(cx);
                    let now = clock.now();
                    this.scroll.absorb_manual(&mut this.manual, now);
                    this.set_position(this.position.0, cx);
                    if this.current.is_none() {
                        this.scroll.glide_to(Clock::global(cx), now, 0.0);
                    }
                } else {
                    let offset = this.manual_rest();
                    Clock::global(cx).spring_to(&mut this.manual, offset, Spring::SCROLL * 0.5);
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// The line at this index, if still available.
    pub fn menu_line(&self, index: usize) -> Option<&LyricLine> {
        self.lines.get(index)
    }

    fn open_menu(&self, line: Option<usize>, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        window.prevent_default();
        cx.stop_propagation();
        cx.emit(LyricsEvent::ContextMenu { line, position });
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
        (family, display_family): (&SharedString, &SharedString),
        window: &Window,
    ) {
        let normal_font = font(family.clone());
        let current_family = if style.current.size >= 22.0 { display_family } else { family };
        let current_font = Font { weight: FontWeight::BOLD, ..font(current_family.clone()) };
        let light = (&normal_font, style.line.size);
        let heavy = (!self.is_plain()).then_some((&current_font, style.current.size));
        let (wrap_font, wrap_size) = heavy.unwrap_or(light);
        let (mut normal, mut current, mut shapes) = (Vec::new(), Vec::new(), Vec::new());
        for line in &self.lines {
            let text = shown_text(line);
            let (rows, box_width) = balanced(&text, wrap_font, wrap_size, width, window);
            let shape = LyricShape::new(&text, light, heavy, box_width, window).map(Rc::new);
            let rows = shape.as_ref().map_or(rows, |shape| shape.rows()) as f32;
            normal.push(Extent { height: rows * style.line.line + 2.0 * style.gap });
            current.push(Extent { height: rows * style.current.line + 2.0 * style.current_gap });
            shapes.push(shape);
        }
        self.geometry = Geometry::new(normal, current, window.scale_factor());
        self.shapes = shapes;
    }

    fn column(
        &mut self,
        bounds: Bounds<Pixels>,
        moving: Option<LineLayout<'_>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<LyricColumn> {
        let frame = if moving.is_some() { Frame::sample(window, cx) } else { Frame::begin(window, cx) };
        let now = frame.now;
        let palette = frame.palette;
        let (width, full_height) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
        let style = self.style.for_width(width).for_height(full_height);
        let text_width = (width - 2.0 * style.pad_x).max(40.0);
        // The column of lines, inside the room above and below it.
        let height = (full_height - style.pad_top - style.pad_bottom).max(40.0);

        // New lines are measured here, before the frame that first shows them: no
        // frame ever shows a line where it does not belong.
        let key = (text_width, frame.font.clone(), frame.display_font.clone(), window.scale_factor());
        let resized = self.viewport != height;
        self.viewport = height;
        let remeasure = self.measured_for.as_ref() != Some(&key);
        if remeasure {
            self.measure(style, text_width, (&frame.font, &frame.display_font), window);
            self.measured_for = Some(key);
        }
        if resized || remeasure {
            self.highlight = None;
            self.scroll = ListScroll::rest(self.geometry.scroll_for(self.current, height, style.anchor));
            if let Some((index, offset)) = self.reading_line.take() {
                let scroll = self.geometry.prefix[index] - offset;
                self.manual = Spring::rest(scroll.clamp(0.0, self.geometry.max_scroll(None, height)));
            } else if self.cursor.is_some() {
                self.manual = Spring::rest(self.manual_rest());
            } else if let Some(place) = self.place {
                self.manual = Spring::rest(self.geometry.restore(place, height));
            } else if self.timing != Timing::Synced {
                self.manual = Spring::rest(self.manual.target().clamp(0.0, self.geometry.max_scroll(None, height)));
            } else {
                let limit = self.geometry.max_scroll(self.current, height);
                self.scroll.fit_manual(Clock::global(cx), now, limit, &mut self.manual);
            }
        }
        // The cursor goes with the keyboard focus, and the list returns to the song.
        let focused = self.focus.is_focused(window);
        if !focused && !self.cursor_suspended {
            self.clear_cursor(cx);
        }

        self.emphasis.retain(|(index, tween)| !(tween.done(now) && Some(*index) != self.current));
        let emphasized = emphasis_at(&self.emphasis, self.current, now);

        // A change of track: the old lines fade out drifting up, then the new ones fade
        // in coming up from a little below.
        let come = self.change.arriving.value(now);
        if self.change.leaving.done(now) {
            self.outgoing = None;
        }
        let drift = if Clock::global(cx).reduce_motion() { 0.0 } else { CHANGE_DRIFT };

        let scrolling = self.scroll.settle(now);
        let manual = self.manual.settle(now);
        let emphasizing = self.emphasis.iter().any(|(_, tween)| !tween.done(now));
        if !self.change.arriving.done(now) {
            crate::debug::animate(window, cx, "lyrics track change");
        }

        let scroll = self.scroll.value(now) + self.manual.value(now);
        let mut content: Vec<AnyElement> = Vec::new();

        if let Some(old) = &self.outgoing {
            let (opacity, offset) = self.change.outgoing(now);
            let old_style = old.style.for_height(full_height);
            let lines = Placed::all(
                &old.geometry,
                &old.frame.emphasis,
                old.frame.scroll + drift * offset,
                height,
                old_style,
                old.plain,
            );
            for placed in lines {
                let index = placed.index;
                if old.plain && is_gap(&old.lines[index]) {
                    continue;
                }
                let past = old.frame.current.is_some_and(|current| index < current);
                let mut looks = LineLooks {
                    text: shown_text(&old.lines[index]),
                    dim: if old.plain {
                        palette.text_2
                    } else if past {
                        palette.text_4
                    } else {
                        palette.text_3
                    },
                    bright: palette.text,
                    sweep: None,
                    opacity: placed.edge * opacity,
                    gap: is_gap(&old.lines[index]).then(|| old.frame.gap_fill(index)),
                };
                old.frame.apply_words(index, &old.lines[index], placed.emphasis, &mut looks);
                let shape = old.shapes.get(index).and_then(Option::as_ref);
                let line = line_element(&placed, old_style, old.text_width, looks, shape);
                content.push(line.into_any_element());
            }
        }

        let placed =
            Placed::all(&self.geometry, &emphasized, scroll - drift * (1.0 - come), height, style, self.is_plain());
        // Rebuild changed rows before sampling word progress or requesting
        // another frame. Only the layout that gets painted should do either.
        if let Some(previous) = moving
            && !previous.accepts(&placed)
        {
            return None;
        }
        let line = placed.iter().find(|line| Some(line.index) == self.cursor.or(self.current) && line.edge > 0.0);
        self.highlight =
            line.filter(|_| self.cursor.is_some() && crate::keyboard_cursor::visible(window, cx)).map(|target| {
                let previous = self.highlight.and_then(|old| placed.iter().find(|p| p.index == old.index));
                let marker = ReadingHighlight::follow(
                    self.highlight,
                    target.index,
                    target.top,
                    target.height,
                    previous.map(|p| (p.top, p.height)),
                    Clock::global(cx),
                    now,
                );
                if !marker.top.done(now) || !marker.height.done(now) {
                    crate::debug::animate(window, cx, "lyrics cursor");
                }
                content.push(
                    div()
                        .absolute()
                        .left(px(style.pad_x))
                        .top(px(target.top + marker.top.value(now)))
                        .w(px(text_width))
                        .h(px((target.height + marker.height.value(now)).max(1.)))
                        .rounded(px(10.))
                        .bg(palette.white(0.09 * come))
                        .into_any_element(),
                );
                marker
            });
        self.hover_fades.retain(|(_, fade)| !fade.done(now));
        if !self.hover_fades.is_empty() {
            crate::debug::animate(window, cx, "lyrics hover");
        }
        let y = line.map_or(full_height / 2.0, |line| line.top + style.pad_top + line.height);
        self.menu_anchor =
            (line.map(|line| line.index), bounds.origin + gpui::point(px(width / 2.0), px(y.min(full_height))));
        // A gap that is the current line counts down to the next line: it moves while
        // it is on screen, and only then. Its dots light up over seconds, so a few frames
        // a second are enough; in the saver tier they follow the playback feed alone.
        let gap = self.gap(now);
        let visible_gap = self.in_gap() && placed.iter().any(|line| Some(line.index) == self.current);
        let counting = visible_gap && gap.moving && !crate::power::still(cx);
        self.resting_gap = (visible_gap && !counting).then_some(gap.progress);
        let gap_progress = gap.progress;
        let reduced = Clock::global(cx).reduce_motion() || crate::power::still(cx);
        let elapsed = now.since(self.position.1);
        let advancing = self.playing && !reduced;
        let mut position = estimate_position(self.position.0, elapsed, advancing);
        let pace = crate::power::Pace::LyricsWords;
        // A hover, scroll or spectrum update can repaint between word ticks.
        // Hold only normal playback. Seeks, new lines and pauses take effect immediately.
        let held = if advancing
            && let Some(tick) = &self.word_tick
            && let Some(previous) = &self.drawn
            && previous.current == self.current
            && !tick.due_at(window, cx, pace)
        {
            position = previous.position;
            true
        } else {
            false
        };
        let mut fading = self.drawn.as_mut().map(|frame| std::mem::take(&mut frame.fading)).unwrap_or_default();
        fading.retain(|line| {
            let i = line.index;
            Some(i) != self.current
                && emphasized.iter().any(|&(index, _)| index == i)
                && !(self.lines[i].time <= position && self.lines[i].end.is_some_and(|end| position < end))
        });
        let drawn = LyricsFrame {
            paused: !self.playing,
            fading,
            seek_start: self
                .drawn
                .as_ref()
                .and_then(|frame| frame.seek_start)
                .filter(|&start| position >= start && position < start + WORD_TAIL),
            emphasis: emphasized,
            scroll,
            current: self.current,
            gap_progress,
            position,
            reduced,
            sung: mix(palette.accent_soft, palette.text, 0.32),
        };
        let mut animating = false;
        let mut rows = Vec::with_capacity(placed.len());
        for placed in placed {
            let index = placed.index;
            if self.is_plain() && is_gap(&self.lines[index]) {
                continue;
            }
            let past = self.current.is_some_and(|current| index < current);
            let dim = if self.is_plain() {
                palette.text_2
            } else if past {
                palette.text_4
            } else {
                palette.text_3
            };
            let hover = self
                .hover_fades
                .iter()
                .find(|(i, _)| *i == index)
                .map_or_else(|| f32::from(self.hovered == Some(index)), |(_, t)| t.value(now));
            let line = &self.lines[index];
            let dim = mix(dim, palette.text_2, hover);
            let mut looks = LineLooks {
                text: shown_text(line),
                dim,
                bright: palette.text,
                sweep: None,
                opacity: placed.edge * come,
                gap: is_gap(&self.lines[index]).then(|| drawn.gap_fill(index)),
            };
            animating |= drawn.apply_words(index, line, placed.emphasis, &mut looks);
            rows.push((placed, looks));
        }
        self.drawn = Some(drawn);
        let filling = animating && advancing && elapsed < POSITION_RUN_ON;
        // A full-rate line change would wake the window between word ticks.
        // Manual scrolling and keyboard navigation keep their own cadence.
        let transition = if (emphasizing || scrolling) && filling && !manual && self.cursor.is_none() {
            crate::power::lyric_transition(window, cx)
        } else {
            crate::power::Pace::Motion
        };
        // Only a timed, unattended column can move as one canvas. Keep
        // full layout for readers, hovering and changes of track.
        if window.animation_paint_enabled()
            && self.timing == Timing::Synced
            && self.playing
            && self.cursor.is_none()
            && self.hovered.is_none()
            && self.hover_fades.is_empty()
            && self.outgoing.is_none()
            && self.change.arriving.done(now)
            && !manual
            && !bounds.contains(&window.mouse_position())
            && !rows.is_empty()
            && rows.iter().all(|(p, look)| look.opacity > 0.0 && (look.gap.is_some() || self.shapes[p.index].is_some()))
        {
            self.line_tick.get_or_insert_with(|| cx.new(|_| ()));
        } else {
            self.line_tick = None;
        }
        let signal = self.line_tick.clone();
        let mut schedule = |window: &mut Window| {
            if counting {
                crate::debug::animate_at(window, cx, "lyrics gap", crate::power::Pace::Gap);
            }
            if emphasizing {
                crate::debug::animate_at(window, cx, "lyrics line", transition);
            }
            if scrolling || manual {
                crate::debug::animate_at(window, cx, "lyrics scroll", transition);
            }
            if filling {
                if self.word_tick.is_none() {
                    self.word_tick.get_or_insert_default().due_at(window, cx, pace);
                }
                if held {
                    // Another animation may have consumed the pending wakeup.
                    crate::power::request_frame(window, cx, pace);
                } else {
                    crate::debug::animate_at(window, cx, "lyrics words", pace);
                }
            } else {
                self.word_tick = None;
            }
        };
        if let Some(tick) = &signal {
            window.with_animation_signal(tick, schedule);
        } else {
            schedule(window);
        }
        let single = if signal.is_some() && !scrolling && !emphasizing && !Theme::global(cx).is_animating(now) {
            single_animated_line(&rows, self.current)
        } else {
            None
        };
        Some(LyricColumn { signal, single, content, rows, style, text_width, font: frame.font })
    }

    fn elements(&self, column: LyricColumn, bounds: Bounds<Pixels>, cx: &mut Context<Self>) -> AnyElement {
        let LyricColumn { signal, single, mut content, rows, style, text_width, font } = column;
        let mut active = single.zip(signal).map(|(index, signal)| {
            (ActiveLine { index, bounds, style, rows: rows.clone(), view: cx.entity() }, signal)
        });
        for (placed, looks) in rows {
            let index = placed.index;
            let visible = looks.opacity > 0.0;
            let shape = self.shapes.get(index).and_then(Option::as_ref);
            let line = line_element(&placed, style, text_width, looks, shape)
                .id(("lyric", index))
                .when(visible && !self.is_plain(), |line| {
                    line.cursor_pointer()
                        .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                            let target = hovered.then_some(index);
                            if target != this.hovered && (*hovered || this.hovered == Some(index)) {
                                let clock = Clock::global(cx);
                                pass_highlight(
                                    &mut this.hover_fades,
                                    this.hovered,
                                    target,
                                    clock,
                                    clock.now(),
                                    Motion::FADE,
                                );
                                this.hovered = target;
                                cx.notify();
                            }
                        }))
                        .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                            if matches!(event, ClickEvent::Mouse(click) if click.up.button == MouseButton::Left) {
                                window.prevent_default();
                                cx.stop_propagation();
                                this.activate_line(index, cx);
                            }
                        }))
                })
                .when(visible, |line| {
                    line.on_mouse_up(
                        MouseButton::Right,
                        cx.listener(move |this, event: &MouseUpEvent, window, cx| {
                            this.open_menu(Some(index), event.position, window, cx);
                        }),
                    )
                });
            let line = line.into_any_element();
            content.push(if let Some((row, signal)) = active.take_if(|(row, _)| row.index == index) {
                row.element(signal, line)
            } else {
                line
            });
        }
        div()
            .w(bounds.size.width)
            .h(bounds.size.height)
            .relative()
            .font_family(font)
            .children(content)
            .into_any_element()
    }
}

impl LineLooks {
    fn color(&self, emphasis: f32) -> Rgba {
        let color = mix(self.dim, self.bright, emphasis);
        Rgba { a: color.a * self.opacity, ..color }
    }
}

struct LyricColumn {
    signal: Option<Entity<()>>,
    single: Option<usize>,
    rows: Vec<(Placed, LineLooks)>,
    content: Vec<AnyElement>,
    style: LyricsStyle,
    text_width: f32,
    font: SharedString,
}

impl LyricColumn {
    // GPUI snaps each absolute length in line_element before layout.
    // Subtracting two snapped coordinates can lose a fraction of a pixel.
    fn rects(&self, bounds: Bounds<Pixels>, window: &Window) -> Vec<Bounds<Pixels>> {
        self.rows.iter().map(|(row, _)| row.rect(bounds, self.style, self.text_width, window)).collect()
    }
}

impl Placed {
    fn rect(&self, bounds: Bounds<Pixels>, style: LyricsStyle, text_width: f32, window: &Window) -> Bounds<Pixels> {
        let mut rect = window.pixel_snap_bounds(Bounds::new(
            gpui::point(px(style.pad_x), px(self.top)),
            gpui::size(px(text_width), px(self.height)),
        ));
        rect.origin += window.pixel_snap_point(bounds.origin);
        rect
    }
}

enum LineLayout<'a> {
    Moving(&'a MovingLines),
    Settled(&'a [(Placed, LineLooks)]),
}

impl LineLayout<'_> {
    fn accepts(&self, rows: &[Placed]) -> bool {
        match self {
            Self::Moving(lines) => lines.same_lines(rows),
            Self::Settled(lines) => lines.iter().map(|(row, _)| row).eq(rows),
        }
    }
}

/// Put the active line in its own paint range only while the whole
/// column is still. Keep its original place among siblings, including
/// the hitbox and any glyphs that extend outside the line.
struct ActiveLine {
    index: usize,
    bounds: Bounds<Pixels>,
    style: LyricsStyle,
    rows: Vec<(Placed, LineLooks)>,
    view: Entity<LyricsView>,
}

impl ActiveLine {
    fn element(self, signal: Entity<()>, line: AnyElement) -> AnyElement {
        let bounds = self.bounds;
        let mut group = div().relative().w(bounds.size.width).h(bounds.size.height).child(line).into_any_element();
        gpui::canvas(
            move |_, window, cx| {
                group.prepaint_as_root(bounds.origin, bounds.size.into(), window, cx);
                group
            },
            move |_, mut group, window, cx| {
                window.paint_moving_layout(
                    &signal,
                    cx,
                    |window, cx| group.paint(window, cx),
                    move |window, cx| self.repaint(window, cx),
                );
            },
        )
        .absolute()
        .inset_0()
        .into_any_element()
    }

    fn repaint(&self, window: &mut Window, cx: &mut App) -> bool {
        if self.bounds.contains(&window.mouse_position()) {
            return false;
        }
        self.view.update(cx, |view, cx| {
            let layout = LineLayout::Settled(&self.rows);
            let Some(column) = view.column(self.bounds, Some(layout), window, cx) else { return false };
            if column.single != Some(self.index)
                || column.style != self.style
                || !same_neighbors(&self.rows, &column.rows, self.index)
            {
                return false;
            }
            let Some((placed, looks)) = column.rows.into_iter().find(|(placed, _)| placed.index == self.index) else {
                return false;
            };
            let rect = placed.rect(self.bounds, column.style, column.text_width, window);
            view.paint_line(placed, looks, column.style, self.bounds.origin, rect, window)
        })
    }
}

fn same_neighbors(previous: &[(Placed, LineLooks)], next: &[(Placed, LineLooks)], current: usize) -> bool {
    previous.len() == next.len()
        && previous.iter().zip(next).all(|((_, before), (row, after))| row.index == current || before == after)
}

fn single_animated_line(rows: &[(Placed, LineLooks)], current: Option<usize>) -> Option<usize> {
    let current = current?;
    let mut animated =
        rows.iter().filter(|(row, looks)| looks.sweep.is_some() || (row.index == current && looks.gap.is_some()));
    let index = animated.next()?.0.index;
    (index == current && animated.next().is_none()).then_some(current)
}

struct MovingLines {
    indices: Vec<usize>,
    targets: Vec<gpui::HitboxId>,
}

impl MovingLines {
    fn same_lines(&self, rows: &[Placed]) -> bool {
        self.indices.iter().copied().eq(rows.iter().map(|row| row.index))
    }

    fn repaint(
        &self,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        view: &mut LyricsView,
        cx: &mut Context<LyricsView>,
    ) -> bool {
        if bounds.contains(&window.mouse_position()) {
            return false;
        }
        let Some(column) = view.column(bounds, Some(LineLayout::Moving(self)), window, cx) else { return false };
        if column.single.is_some() {
            return false;
        }
        let rects = column.rects(bounds, window);
        if column.signal.is_none() || !window.move_animation_hitboxes(&self.targets, &rects) {
            return false;
        }
        column
            .rows
            .into_iter()
            .zip(rects)
            .all(|((placed, looks), rect)| view.paint_line(placed, looks, column.style, bounds.origin, rect, window))
    }
}

impl LyricsView {
    fn paint_line(
        &self,
        placed: Placed,
        looks: LineLooks,
        style: LyricsStyle,
        origin: Point<Pixels>,
        rect: Bounds<Pixels>,
        window: &mut Window,
    ) -> bool {
        let emphasis = placed.emphasis.clamp(0.0, 1.0);
        if let Some(progress) = looks.gap {
            return GapDots::new(style, &looks, progress, emphasis).paint(style.align, origin, rect, window);
        }
        let color = looks.color(emphasis);
        let shape = self.shapes[placed.index].as_ref().expect("checked above");
        draw_line(&placed, style, looks, shape, color)(rect, window);
        true
    }
}

fn lyric_column(entity: Entity<LyricsView>) -> impl IntoElement {
    let source = entity.clone();
    gpui::canvas(
        move |bounds, window, cx| {
            let (mut element, motion) = source.update(cx, |this, cx| {
                let column = this.column(bounds, None, window, cx).expect("only motion can request a new layout");
                let motion = column.signal.clone().filter(|_| column.single.is_none()).map(|signal| {
                    let indices = column.rows.iter().map(|(row, _)| row.index).collect::<Vec<_>>();
                    (signal, indices, column.rects(bounds, window))
                });
                (this.elements(column, bounds, cx), motion)
            });
            let mut layout = |window: &mut Window| {
                element.prepaint_as_root(bounds.origin, bounds.size.into(), window, cx);
            };
            let motion = if let Some((signal, indices, rects)) = motion {
                let targets = window.capture_animation_hitboxes(&rects, layout);
                Some((signal, targets.map(|targets| MovingLines { indices, targets })))
            } else {
                layout(window);
                None
            };
            (element, motion)
        },
        move |bounds, (mut element, motion), window, cx| {
            if let Some((signal, lines)) = motion {
                window.paint_moving_layout(
                    &signal,
                    cx,
                    |window, cx| element.paint(window, cx),
                    move |window, cx| {
                        lines
                            .as_ref()
                            .is_some_and(|lines| entity.update(cx, |this, cx| lines.repaint(bounds, window, this, cx)))
                    },
                );
            } else {
                element.paint(window, cx);
            }
        },
    )
    .size_full()
}

impl Render for LyricsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport = div()
            .id("lyrics")
            .size_full()
            .relative()
            .overflow_hidden()
            // Mouse interaction leaves the keyboard cursor where it was.
            .on_any_mouse_down(|_, window, _| window.prevent_default())
            .on_mouse_up(
                MouseButton::Right,
                cx.listener(|this, event: &MouseUpEvent, window, cx| {
                    this.open_menu(None, event.position, window, cx);
                }),
            )
            .on_scroll(cx.listener(Self::on_scroll))
            .child(lyric_column(cx.entity()));
        div().track_focus(&self.focus).size_full().child(viewport)
    }
}

/// Passes the emphasis from line `old` to line `new` at `now`: each turns from where it
/// is over [`Motion::LYRIC`].
fn pass_emphasis(emphasis: &mut Vec<(usize, Tween)>, old: Option<usize>, new: Option<usize>, clock: &Clock, now: Time) {
    pass_highlight(emphasis, old, new, clock, now, Motion::LYRIC);
}

fn pass_highlight(
    emphasis: &mut Vec<(usize, Tween)>,
    old: Option<usize>,
    new: Option<usize>,
    clock: &Clock,
    now: Time,
    motion: Motion,
) {
    let mut turn = |line: usize, rest: f32, to: f32| {
        let from = emphasis.iter().find(|(index, _)| *index == line).map_or(rest, |(_, tween)| tween.value(now));
        emphasis.retain(|(index, _)| *index != line);
        emphasis.push((line, clock.tween_at(now, from, to, motion)));
    };
    if let Some(old) = old {
        turn(old, 1.0, 0.0);
    }
    if let Some(new) = new {
        turn(new, 0.0, 1.0);
    }
}

/// How far each line that is not at rest is emphasized at `now`, the current line
/// included: `(index, emphasis 0..=1)`.
fn emphasis_at(emphasis: &[(usize, Tween)], current: Option<usize>, now: Time) -> Vec<(usize, f32)> {
    let mut emphasized: Vec<(usize, f32)> = emphasis.iter().map(|(index, tween)| (*index, tween.value(now))).collect();
    if let Some(current) = current
        && !emphasized.iter().any(|(index, _)| *index == current)
    {
        emphasized.push((current, 1.0));
    }
    emphasized
}

/// The scroll offset of the list: a spring for the moves that come of themselves (the
/// return to the song after the keyboard cursor), and a glide that carries the list
/// through a change of line.
#[derive(Clone, Copy, Debug, PartialEq)]
struct ListScroll {
    spring: Spring,
    /// What is left of the way to the spring's target; it runs out over a change of line.
    glide: Tween,
}

impl ListScroll {
    fn rest(value: f32) -> Self {
        Self { spring: Spring::rest(value), glide: Tween::fixed(0.0) }
    }

    fn value(&self, now: Time) -> f32 {
        self.spring.value(now) + self.glide.value(now)
    }

    /// Where the list is heading.
    fn target(&self) -> f32 {
        self.spring.target()
    }

    fn fit_manual(&self, clock: &Clock, now: Time, limit: f32, manual: &mut Spring) {
        let base = self.target();
        let bound = |offset: f32| offset.clamp(-base, limit - base);
        let shown = manual.value(now);
        let target = manual.target();
        if bound(shown) != shown || bound(target) != target {
            manual.snap(bound(shown));
            clock.spring_to_at(now, manual, bound(target), Spring::SCROLL);
        }
    }

    /// Keep a reader's offset across line changes unless it would carry the
    /// list past an edge, for example after seeking to the end of the song.
    fn follow(&mut self, clock: &Clock, now: Time, goal: f32, limit: f32, manual: &mut Spring) {
        let fits = |offset: f32| (0.0..=limit).contains(&(goal + offset));
        if !fits(manual.target()) || !fits(manual.value(now)) {
            self.absorb_manual(manual, now);
        }
        self.glide_to(clock, now, goal);
    }

    /// Keeps the currently visible position when playback takes over from manual scrolling.
    fn absorb_manual(&mut self, manual: &mut Spring, now: Time) -> bool {
        let offset = manual.value(now);
        if offset == 0.0 && manual.target() == 0.0 {
            return false;
        }
        *self = Self::rest(self.value(now) + offset);
        *manual = Spring::rest(0.0);
        true
    }

    /// Carries the list to `goal` with a change of line, from where it is at `now`,
    /// over the time and the curve the lines grow and shrink with ([`Motion::LYRIC`]).
    /// Every point on screen is then the same blend of where it was and where it goes,
    /// and none turns back on its way. A list that followed on a spring of its own
    /// started later than the lines grew: a line growing by a row more than the one
    /// shrinking pushed the lines below down a little before the list took them up.
    fn glide_to(&mut self, clock: &Clock, now: Time, goal: f32) {
        let shown = self.value(now);
        *self = Self { spring: Spring::rest(goal), glide: clock.tween_at(now, shown - goal, 0.0, Motion::LYRIC) };
    }

    /// Sends the spring to `goal`, keeping its speed.
    fn spring_to(&mut self, clock: &Clock, now: Time, goal: f32, stiffness: f32) {
        clock.spring_to_at(now, &mut self.spring, goal, stiffness);
    }

    /// Whether the list is still moving; puts a spring that has come to rest on its
    /// target ([`Spring::settle`]). Call it once per frame.
    fn settle(&mut self, now: Time) -> bool {
        let spring = self.spring.settle(now);
        spring || !self.glide.done(now)
    }
}

/// A line on screen in one frame: where it is, how far it is emphasized and how
/// much the edges of the view fade it.
#[derive(Clone, Copy, PartialEq)]
struct Placed {
    fade: EdgeFade,
    index: usize,
    /// The top of its element, on whole device pixels.
    top: f32,
    /// How far below `top` the line really starts, less than a device pixel. Lines
    /// that keep their size move by whole device pixels, all by the same amount, and
    /// are drawn where their elements are; a line that grows or shrinks is drawn
    /// where it really is ([`LyricLook::top`]).
    offset: f32,
    height: f32,
    emphasis: f32,
    edge: f32,
}

#[derive(Clone, Copy, PartialEq)]
struct EdgeFade {
    height: f32,
    top: f32,
    bottom: f32,
    style: LyricsStyle,
}

impl EdgeFade {
    fn at(self, middle: f32) -> f32 {
        let center = middle / self.height.max(1.0);
        let top = 1.0 - self.top * (1.0 - smoothstep(0.0, self.style.fade_top, center));
        let bottom = 1.0 - self.bottom * smoothstep(1.0 - self.style.fade_bottom, 1.0, center);
        let above = if self.style.pad_top > 0.0 { smoothstep(-self.style.pad_top, 0.0, middle) } else { 1.0 };
        let below = if self.style.pad_bottom > 0.0 {
            1.0 - smoothstep(self.height, self.height + self.style.pad_bottom, middle)
        } else {
            1.0
        };
        top * bottom * above * below
    }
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
        mut style: LyricsStyle,
        plain: bool,
    ) -> Vec<Self> {
        if plain {
            // No highlighted line in the reader: keep whole rows legible even in a tall window.
            let limit = (style.line.line * 0.75) / height.max(1.0);
            style.fade_top = style.fade_top.min(limit);
            style.fade_bottom = style.fade_bottom.min(limit);
        }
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
                // Lines that keep their size move together by whole device pixels: one
                // rounding for all of them, as in the album grid. Each rounded on its
                // own, neighbours at different fractions of a pixel stepped in
                // different frames while the list slowed down.
                let shift = geometry.grown(index, emphasized) - scroll;
                let changing = emphasis > 0.0 && emphasis < 1.0;
                let shift = if changing { shift } else { geometry.device(shift) };
                let top = geometry.prefix[index] + shift;
                let line_height = geometry.height(index, emphasis);
                if top > height + pad_bottom || top + line_height < -pad_top {
                    return None;
                }
                // A wrapped line can span the whole screen. Only its individual
                // rows may fade off the edges, even when its centre is far outside.
                let fade = EdgeFade { height, top: fade_top, bottom: fade_bottom, style };
                let wrapped = geometry.normal[index].height > style.line.line + 2.0 * style.gap + 0.5;
                let edge = if wrapped { 1.0 } else { fade.at(top + line_height / 2.0) };
                let exact = top + pad_top;
                let drawn = geometry.device(exact);
                (edge > 0.004).then_some(Placed {
                    fade,
                    index,
                    top: drawn,
                    offset: exact - drawn,
                    height: line_height,
                    emphasis,
                    edge,
                })
            })
            .collect()
    }
}

/// How a line is drawn: its text, its colours dim and emphasized, and its opacity.
#[derive(Clone, PartialEq)]
struct LineLooks {
    text: SharedString,
    dim: Rgba,
    bright: Rgba,
    sweep: Option<crate::lyric_text::Sweep>,
    opacity: f32,
    /// For a gap: how far it has counted down, 0 to 1.
    gap: Option<f32>,
}

/// The dots of a gap: three small dim dots like the pause mark while the gap rests,
/// growing into large ones as it becomes the current line, and shrinking back as the
/// next line takes over (`emphasis`). As the gap counts down to the next line they
/// fill one after another (`progress`).
struct GapDots {
    diameter: Pixels,
    pitch: Pixels,
    colors: [Rgba; 3],
}

impl GapDots {
    fn new(style: LyricsStyle, looks: &LineLooks, progress: f32, emphasis: f32) -> Self {
        let between = |rest: f32, current: f32| rest + (current - rest) * emphasis;
        // At rest the dots sit as the dots of the pause mark do; as the current line they
        // stand apart by most of their size.
        let current_diameter = style.current.size * 0.36;
        let diameter = between(style.line.size * 0.2, current_diameter);
        let pitch = between(style.line.size * 0.62, current_diameter * 1.9);
        let colors = std::array::from_fn(|dot| {
            let fill = (progress * 3.0 - dot as f32).clamp(0.0, 1.0);
            // An empty dot of the current gap is faint, a full one as bright as a current
            // line; at rest every dot is as dim as the lines around.
            let empty = Rgba { a: looks.dim.a * 0.5, ..looks.dim };
            let color = mix(looks.dim, mix(empty, looks.bright, fill), emphasis);
            Rgba { a: color.a * looks.opacity, ..color }
        });
        Self { diameter: px(diameter), pitch: px(pitch), colors }
    }

    fn paint(self, align: LyricsAlign, origin: Point<Pixels>, rect: Bounds<Pixels>, window: &mut Window) -> bool {
        // Match the three centered flex children below. Centering can
        // land at half a device pixel. GPUI rounds that towards zero,
        // relative to the column, including partially visible rows.
        let origin = window.pixel_snap_point(origin);
        let scale = window.scale_factor();
        let device = |p: Pixels| (f32::from(p) * scale).round();
        let diameter = window.pixel_snap(self.diameter);
        let d = device(diameter);
        let pitch = device(window.pixel_snap(self.pitch));
        let row = Bounds::new(rect.origin - origin, rect.size).map(device);
        let Some(points) = Self::positions(align, row, pitch, d) else { return false };
        for (dot, color) in points.into_iter().zip(self.colors) {
            let at = origin + dot.map(|v| px(v / scale));
            let bounds = Bounds::new(at, gpui::size(diameter, diameter));
            window.paint_quad(
                gpui::fill(bounds, color).corner_radii(diameter / 2.0).border_color(Hsla { a: 0.0, ..color.into() }),
            );
        }
        true
    }

    /// Origins in whole screen pixels, relative to the column.
    fn positions(align: LyricsAlign, row: Bounds<f32>, pitch: f32, diameter: f32) -> Option<[Point<f32>; 3]> {
        // Leave shrinking to the flex layout if the three cells do not fit.
        if row.size.width < 3.0 * pitch {
            return None;
        }
        let start = row.origin.x
            + match align {
                LyricsAlign::Center => (row.size.width - diameter) / 2.0 - pitch,
                LyricsAlign::Left => (pitch - diameter) / 2.0,
            };
        let y = row.origin.y + (row.size.height - diameter) / 2.0;
        Some(std::array::from_fn(|i| gpui::point((start + pitch * i as f32).trunc(), y.trunc())))
    }
}

fn gap_dots(style: LyricsStyle, looks: &LineLooks, progress: f32, emphasis: f32) -> Div {
    let GapDots { pitch, diameter, colors } = GapDots::new(style, looks, progress, emphasis);
    let dots = colors.into_iter().map(|color| {
        div()
            .w(pitch)
            .h_full()
            .flex()
            .items_center()
            .justify_center()
            .child(div().size(diameter).rounded_full().bg(color))
    });
    let row = div().absolute().inset_0().flex().items_center();
    match style.align {
        LyricsAlign::Center => row.justify_center(),
        LyricsAlign::Left => row,
    }
    .children(dots)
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
    let color = looks.color(emphasis);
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
    let paint = draw_line(placed, style, looks, shape, color);
    line.child(gpui::canvas(|_, _, _| (), move |bounds, _, window, _| paint(bounds, window)).absolute().inset_0())
}

fn draw_line(
    placed: &Placed,
    style: LyricsStyle,
    looks: LineLooks,
    shape: &Rc<LyricShape>,
    color: Rgba,
) -> impl FnOnce(Bounds<Pixels>, &mut Window) + use<> {
    let rows = shape.rows();
    let look = text_look(placed, style, color, rows);
    let fade = placed.fade;
    let first = placed.top + look.top - style.pad_top + look.line_height / 2.0;
    let sweep = looks.sweep.map(|mut sweep| {
        sweep.ink.a *= looks.opacity;
        sweep
    });
    lyric_painter(shape.clone(), look, sweep, move |row| {
        if rows > 1 { fade.at(first + row as f32 * look.line_height) } else { 1.0 }
    })
}

/// How the text of a placed line of `rows` rows is drawn in its element: at the size
/// and weight its emphasis puts it at, the rows in the middle of the line's height, the
/// rest being its gap.
fn text_look(placed: &Placed, style: LyricsStyle, color: Rgba, rows: usize) -> LyricLook {
    let emphasis = placed.emphasis.clamp(0.0, 1.0);
    let between = |rest: f32, current: f32| rest + (current - rest) * emphasis;
    let line_height = between(style.line.line, style.current.line);
    LyricLook {
        size: between(style.line.size, style.current.size),
        rest: (style.line.size, style.current.size),
        weight: weight_for(emphasis),
        line_height,
        top: placed.offset + (placed.height - rows as f32 * line_height) / 2.0,
        color,
        centered: style.align == LyricsAlign::Center,
    }
}

/// Whether a line marks an instrumental stretch: it has no words.
fn is_gap(line: &LyricLine) -> bool {
    line.text.trim().is_empty()
}

/// Count down a long outro to the end of the recording after all voices finish.
pub fn add_outro(lines: &mut Vec<LyricLine>, duration: f32) {
    let Some(last) = lines.last() else { return };
    if !duration.is_finite() || is_gap(last) || last.words.is_empty() || last.end.is_none() {
        return;
    }
    let end = lines.iter().filter_map(|line| line.end).fold(0.0, f32::max);
    if duration - end >= INTERLUDE && end > last.time {
        lines.push(LyricLine { end: Some(duration), ..LyricLine::new(end, SharedString::default()) });
    }
}

/// A Lyricsfile may leave instrumental passages implicit. Keep the end of
/// the longest singing voice, even if a shorter harmony started after it.
/// A blank line already counts down to the next lyric. LRC has no end times.
fn with_gaps(lines: Vec<LyricLine>) -> Vec<LyricLine> {
    if !lines.iter().any(|line| line.end.is_some()) {
        return with_intro(lines);
    }
    let mut result = Vec::with_capacity(lines.len());
    let mut until = Some(0.0_f32);
    for line in lines {
        if is_gap(&line) {
            until = None;
        } else {
            if let Some(end) = until
                && (result.is_empty() && line.time > INTRO || line.time - end >= INTERLUDE)
            {
                result.push(LyricLine::new(end, SharedString::default()));
            }
            until = line.end.map(|end| end.max(until.unwrap_or_default()));
        }
        result.push(line);
    }
    hold_before_dots(&mut result);
    result
}

// Only Lyricsfile reaches this pass. Measure from the completed fill so a
// restored break that already includes a second of reading time stays put.
fn hold_before_dots(lines: &mut [LyricLine]) {
    let mut finished = None::<f32>;
    for i in 0..lines.len() {
        let line = &lines[i];
        if !is_gap(line) {
            if let Some(end) = line.end {
                let fill = line.words.iter().map(|word| word.end).reduce(f32::max).unwrap_or(end);
                finished = Some(finished.unwrap_or_default().max(fill.min(end)));
            }
            continue;
        }
        let Some(last) = finished.take() else { continue };
        let held = last + 1.0;
        let next = lines.get(i + 1).map(|next| next.time).or(line.end);
        if held > line.time && next.is_none_or(|end| held < end) {
            lines[i].time = held;
        }
    }
}

/// The lines with a gap before the first one when the song takes a while to start
/// singing: the intro counts down too.
fn with_intro(mut lines: Vec<LyricLine>) -> Vec<LyricLine> {
    if lines.first().is_some_and(|first| first.time > INTRO && !is_gap(first)) {
        lines.insert(0, LyricLine::new(0.0, SharedString::default()));
    }
    lines
}

/// The shortest intro that counts down before the first line, in seconds; a gap
/// that is the last line counts down over this long; how far the position may run on
/// with the clock between two feeds.
const INTRO: f32 = 2.0;
const INTERLUDE: f32 = 5.0;
const LAST_GAP: f32 = 8.0;
const POSITION_RUN_ON: f32 = 0.3;
const WORD_TAIL: f32 = 0.18;

#[derive(Default)]
struct Gap {
    progress: f32,
    moving: bool,
}

fn estimate_position(position: f32, elapsed: f32, playing: bool) -> f32 {
    if playing { position + elapsed.min(POSITION_RUN_ON) } else { position }
}

// Compare consecutive playback samples. The last painted word can be much
// older than either sample when the window is limited to a few frames per second.
fn jumped(last: f32, elapsed: f32, position: f32) -> bool {
    (position - estimate_position(last, elapsed, true)).abs() >= 0.05
}

impl Gap {
    fn at(start: f32, end: f32, position: f32, elapsed: f32, playing: bool) -> Self {
        // Extrapolate only while playing and only briefly between feeds.
        let estimate = estimate_position(position, elapsed, playing);
        let progress = if end > start { ((estimate - start) / (end - start)).clamp(0.0, 1.0) } else { 1.0 };
        Self { progress, moving: playing && elapsed < POSITION_RUN_ON && progress < 1.0 }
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
    // Long paragraphs read naturally at full width. Avoid shaping the whole
    // paragraph seven more times for a marginal change to the last row.
    if rows > 8 {
        return (rows, max_width);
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

// Start the size change and scroll together, a quarter glide before the next
// vocal. Keep the actual playback clock for ink, gaps and line seeks.
fn playback_anchor(lines: &[LyricLine], position: f32) -> Option<usize> {
    let anchor = singing_anchor(lines, position)?;
    let line = &lines[anchor];
    if let Some(next) = lines.get(anchor + 1)
        && line.sweep_end().is_some_and(|end| end <= next.time)
        && next.sweep_end().is_some()
        && position >= next.time - (Motion::LYRIC.seconds * 0.25).min((next.time - line.time) * 0.125)
    {
        return Some(anchor + 1);
    }
    Some(anchor)
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};

    use super::*;

    fn lines(times: &[f32]) -> Vec<LyricLine> {
        times.iter().map(|time| LyricLine::new(*time, "la")).collect()
    }

    #[test]
    fn moving_lines_keep_clicks_only_while_the_same_rows_remain_visible() {
        let normal = vec![Extent { height: 32. }; 20];
        let geometry = Geometry::new(normal.clone(), normal, 1.25);
        let rows = |scroll| Placed::all(&geometry, &[], scroll, 120., LyricsStyle::panel(), false);
        // Stay inside the row for the first move. Then advance a
        // complete row while keeping the visible count unchanged.
        let original = rows(66.);
        let moving = MovingLines { indices: original.iter().map(|row| row.index).collect(), targets: vec![] };
        let shifted = rows(68.);
        assert_ne!(original[0].top, shifted[0].top);
        assert!(moving.same_lines(&shifted));
        let next = rows(98.);
        assert_eq!(next.len(), original.len());
        assert!(!moving.same_lines(&next));
        assert!(!moving.same_lines(&original[1..]));
    }

    #[test]
    fn word_fill_reuses_only_unchanged_neighbors_at_rest() {
        let normal = vec![Extent { height: 32. }; 20];
        let geometry = Geometry::new(normal.clone(), normal, 1.25);
        let rows = |scroll| Placed::all(&geometry, &[], scroll, 120., LyricsStyle::panel(), false);
        let mut frame: Vec<_> = rows(66.)
            .into_iter()
            .map(|row| {
                (
                    row,
                    LineLooks {
                        text: "la".into(),
                        dim: gpui::black().into(),
                        bright: gpui::white().into(),
                        sweep: None,
                        opacity: row.edge,
                        gap: None,
                    },
                )
            })
            .collect();
        let current = frame[1].0.index;
        assert_eq!(single_animated_line(&frame, Some(current)), None);
        frame[1].1.gap = Some(0.7);
        assert_eq!(single_animated_line(&frame, Some(current)), Some(current));
        frame[1].1.gap = None;
        frame[1].1.sweep = Some(crate::lyric_text::Sweep { words: Vec::new(), ink: gpui::white().into() });
        let previous = frame.clone();
        let layout = LineLayout::Settled(&previous);
        assert!(layout.accepts(&rows(66.)));
        assert!(!layout.accepts(&rows(67.)));
        assert!(!layout.accepts(&rows(101.)));
        assert_eq!(single_animated_line(&frame, Some(current)), Some(current));
        assert_eq!(single_animated_line(&frame, Some(current + 1)), None);
        frame[1].1.sweep.as_mut().unwrap().ink.a = 0.3;
        assert!(same_neighbors(&previous, &frame, current));
        frame[0].1.opacity = 0.4;
        assert!(!same_neighbors(&previous, &frame, current));
        frame[0].1.sweep = frame[1].1.sweep.clone();
        assert_eq!(single_animated_line(&frame, Some(current)), None);
    }

    #[test]
    fn gap_dots_follow_the_flex_rows_above_and_below_the_clip() {
        let row = |top, width| Bounds::new(gpui::point(20., top), gpui::size(width, 20.));
        for (top, rounded) in [(-13., -4.), (13., 21.)] {
            for (align, x) in [(LyricsAlign::Center, 103.), (LyricsAlign::Left, 23.)] {
                let dots = GapDots::positions(align, row(top, 188.), 9., 3.).unwrap();
                assert_eq!(dots, [x, x + 9., x + 18.].map(|x| gpui::point(x, rounded)));
            }
        }
        assert!(GapDots::positions(LyricsAlign::Center, row(0., 26.), 9., 3.).is_none());
    }

    #[test]
    fn short_full_screen_views_reserve_the_current_line_before_the_edge_fades() {
        for base in [LyricsStyle::stacked(), LyricsStyle::full_screen()] {
            for h in (base.current.line as u32)..420 {
                let h = h as f32;
                let style = base.for_height(h);
                let body = (h - style.pad_top - style.pad_bottom).max(40.);
                let center = style.pad_top + style.anchor * body;
                let half = style.current.line / 2.;
                assert!(center - half >= -0.01 && center + half <= h + 0.01, "line at {center} in {h}");
                assert!(style.pad_top >= 0. && style.pad_bottom >= 0.);
            }
            let tall = base.for_height(500.);
            assert_eq!((tall.pad_top, tall.pad_bottom), (base.pad_top, base.pad_bottom));
        }
        let panel = LyricsStyle::panel().for_height(40.);
        assert_eq!((panel.pad_top, panel.pad_bottom), (0., 0.));
    }

    #[test]
    fn reading_highlight_reverses_during_scroll_and_wraps_to_a_taller_line() {
        let mut clock = Clock::new();
        let first = ReadingHighlight::follow(None, 0, 40., 24., None, &clock, Time(0.));
        let next = ReadingHighlight::follow(Some(first), 2, 88., 48., Some((40., 24.)), &clock, Time(0.));
        let now = Time(0.04);
        assert!(next.top.value(now) < 0. && next.top.value(now) > -48.);
        // The entire list has scrolled up by ten pixels.
        let back = ReadingHighlight::follow(Some(next), 0, 30., 24., Some((78., 48.)), &clock, now);
        assert_eq!(30. + back.top.value(now), 78. + next.top.value(now));
        assert_eq!(24. + back.height.value(now), 48. + next.height.value(now));
        assert_eq!(back.top.value(Time(1.)), 0.);
        assert_eq!(back.height.value(Time(1.)), 0.);
        let jump = ReadingHighlight::follow(Some(back), 9, 300., 24., Some((30., 24.)), &clock, now);
        assert_eq!(jump.top.value(now), 0.);
        clock.set_reduce_motion(true);
        let reduced = ReadingHighlight::follow(Some(next), 2, 78., 48., Some((78., 48.)), &clock, now);
        assert_eq!(reduced.top.value(now), 0.);
        assert_eq!(reduced.height.value(now), 0.);
    }

    #[test]
    fn plain_lyrics_do_not_follow_playback_even_with_zero_timestamps() {
        let words = lines(&[0.0, 0.0, 0.0]);
        assert_eq!(Timing::Plain.current(&words, 12.0), None);
        let timed = lines(&[0.0, 5.0, 10.0]);
        assert_eq!(Timing::Holding.current(&timed, 12.0), None);
        assert_eq!(Timing::Synced.current(&timed, 12.0), Some(2));
    }

    #[test]
    fn bottom_reaches_the_last_line_before_a_cursor_or_sung_line_exists() {
        assert_eq!(cursor_target(None, isize::MAX, 4), 4);
        assert_eq!(cursor_target(None, 1, 4), 0);
        assert_eq!(cursor_target(Some(3), isize::MIN, 4), 0);
        assert_eq!(cursor_target(Some(3), isize::MAX, 4), 4);
    }

    #[test]
    fn a_hidden_reader_keeps_its_place_when_timings_arrive_before_measurement() {
        let mut words = lines(&[0.0; 4]);
        words[1].text = "".into();
        words[2].text = "next".into();
        let mut timed = words.clone();
        timed[0].time = 10.0;
        let timed = with_intro(timed);
        let place = ReadingPlace { line: 2, fraction: 0.5 };
        let mapped = place.with_timings(&words, &timed).unwrap();
        assert_eq!(mapped, ReadingPlace { line: 3, fraction: 0.5 });
        assert_eq!(geometry().restore(mapped, 30.0), 105.0);
        let separator = ReadingPlace { line: 1, fraction: 0.5 };
        assert_eq!(separator.with_timings(&words, &timed), Some(ReadingPlace { line: 3, fraction: 0.0 }));
    }

    #[test]
    fn reading_cursor_skips_verse_breaks_and_tracks_a_new_intro() {
        let mut words = lines(&[0.0; 3]);
        words[1].text = "".into();
        words[2].text = "next".into();
        assert_eq!(word_near(&words, 1, 1), Some(2));
        assert_eq!(word_near(&words, 1, -1), Some(0));
        let mut timed = words.clone();
        timed[0].time = 10.0;
        let timed = with_intro(timed);
        assert_eq!(matching_line(2, &words, &timed), Some(3));
        assert_eq!(matching_line(2, &words, &timed[..2]), Some(1));
        assert_eq!(matching_line(2, &words, &[]), None);
    }

    #[test]
    fn plain_reading_keeps_the_same_part_of_a_wrapped_line_after_resize() {
        let old = geometry();
        let place = old.place(45.0).unwrap();
        assert_eq!(place, ReadingPlace { line: 1, fraction: 0.5 });
        let new = measured(LyricsStyle::stacked(), &[2, 3, 1, 1, 1], 1.0);
        assert_eq!(new.restore(place, 80.0), 84.0 + 57.0);
        assert_eq!(new.restore(place, 1000.0), 0.0);
        assert_eq!(old.restore(place, 60.0), 45.0);
        assert_eq!(Geometry::default().place(0.0), None);
    }

    #[test]
    fn a_paragraph_taller_than_the_reader_keeps_its_visible_rows() {
        let style = LyricsStyle::stacked();
        let geometry = measured(style, &[35], 1.0);
        for scroll in [0.0, 360.0, 954.0] {
            let placed = Placed::all(&geometry, &[], scroll, 120.0, style, true);
            assert_eq!(placed.len(), 1);
            let line = &placed[0];
            assert_eq!(line.fade.at(60.0), 1.0);
            assert_eq!(line.fade.at(160.0), 0.0);
            assert_eq!(line.fade.at(-30.0), 0.0);
        }
    }

    #[test]
    fn reading_scroll_uses_unemphasized_heights() {
        let geometry = geometry();
        assert_eq!(geometry.reading_scroll(2, 60.0, 0.5), 45.0);
        assert_eq!(geometry.reading_scroll(4, 60.0, 0.5), 90.0);
        assert_eq!(geometry.reading_line(50.0, 60.0, 0.5), Some(2));
    }

    #[test]
    fn only_the_scroll_leads_the_next_word_timed_line() {
        let mut lines = lines(&[1.0, 3.0, 3.4]);
        for line in &mut lines {
            line.end = Some(line.time + 0.4);
            line.words.push(LyricWord { until: 2, start: line.time, end: line.time + 0.4 });
        }
        assert_eq!(playback_anchor(&lines, 2.91), Some(0));
        assert_eq!(playback_anchor(&lines, 2.93), Some(1));
        assert_eq!(lines[1].intensity(2.93, false, 1.0), Some(0.0));
        assert_eq!(line_at(&lines, 2.93), Some(0));
        assert_eq!(playback_anchor(&lines, 3.34), Some(1));
        assert_eq!(playback_anchor(&lines, 3.36), Some(2));
        lines[0].end = Some(3.2);
        assert_eq!(playback_anchor(&lines, 2.95), Some(0));
        lines[0].end = Some(2.8);
        lines[1].words.clear();
        assert_eq!(playback_anchor(&lines, 2.95), Some(0));
    }

    #[test]
    fn a_brief_echo_does_not_take_over_the_leading_line() {
        let mut lines = lines(&[1.0, 2.0, 4.0]);
        for line in &mut lines {
            line.words.push(LyricWord { until: 2, start: line.time, end: line.time + 0.8 });
        }
        lines[0].end = Some(3.0);
        lines[1].end = Some(3.3);
        lines[2].end = Some(5.0);
        assert_eq!(singing_anchor(&lines, 2.5), Some(0));
        assert_eq!(singing_anchor(&lines, 3.2), Some(0));
        assert_eq!(singing_anchor(&lines, 4.0), Some(2));
        lines[1].end = Some(3.9);
        assert_eq!(singing_anchor(&lines, 3.2), Some(1));
        assert_eq!(singing_anchor(&lines, 1.5), Some(0));
        lines[1].words.clear();
        assert_eq!(singing_anchor(&lines, 2.5), Some(1));
    }

    #[test]
    fn line_only_lyricsfile_follows_lrc_across_overlaps_and_silence() {
        let lrc = lines(&[1.0, 2.0, 4.0]);
        let mut timed = lrc.clone();
        for (line, end) in timed.iter_mut().zip([2.4, 3.0, 5.0]) {
            line.end = Some(end);
        }
        for position in [0.0, 1.0, 2.1, 3.5, 4.0, 6.0] {
            assert_eq!(singing_anchor(&timed, position), singing_anchor(&lrc, position));
            for line in &timed {
                assert_eq!(line.intensity(position, false, 0.0), None);
                assert_eq!(line.intensity(position, true, 0.0), None);
            }
        }
    }

    fn fill(until: usize, boundary: f32) -> WordFill {
        WordFill { until, boundary, shine: 0.0, lift: 0.0 }
    }

    #[test]
    fn word_lift_eases_at_both_ends_and_skips_tiny_syllables() {
        let mut line = LyricLine::new(0.0, "光");
        line.words.push(LyricWord { until: 3, start: 0.0, end: 0.5 });
        let lift = |at| line.fills(at, false)[0].lift;
        assert_eq!((lift(0.0), lift(0.25), lift(0.5)), (0.0, 1.0, 0.0));
        assert_eq!(lift(0.2), 1.0);
        assert!(lift(0.01) < 0.01 && lift(0.49) < 0.01);
        assert_eq!(line.fills(0.25, true)[0].lift, 0.0);
        line.words[0].end = 0.05;
        assert_eq!(line.fills(0.025, false)[0].lift, 0.0);
    }

    #[test]
    fn spaces_on_either_side_do_not_delay_the_sweep_over_short_words() {
        let mut line = LyricLine::new(0.0, "for the");
        for split in [3, 4] {
            line.words =
                vec![LyricWord { until: split, start: 0.0, end: 0.2 }, LyricWord { until: 7, start: 0.2, end: 0.4 }];
            assert_eq!(line.fills(0.1, false)[0].boundary, 1.5);
            assert_eq!(line.fills(0.3, false)[1].boundary, 5.5);
        }
    }

    #[test]
    fn slow_word_updates_distinguish_normal_playback_from_seeks() {
        assert!(!jumped(5.0, 0.11, 5.11));
        assert!(!jumped(5.0, 0.03, 5.05));
        assert!(jumped(5.0, 0.03, 5.2));
        assert!(jumped(5.0, 0.03, 4.9));
        assert!(jumped(5.0, 1.0, 6.0));
    }

    #[test]
    fn overlapping_words_seek_pause_and_reduced_motion() {
        let mut line = LyricLine::new(1.0, "光る");
        line.end = Some(3.0);
        line.words = vec![LyricWord { until: 3, start: 1.0, end: 2.0 }, LyricWord { until: 6, start: 1.5, end: 2.5 }];
        let mut echo = LyricLine { end: Some(2.0), ..LyricLine::new(1.5, "Echo") };
        echo.words.push(LyricWord { until: 4, start: 1.5, end: 2.0 });
        assert_eq!(line.intensity(1.6, false, 0.0), Some(1.0));
        let entering = echo.intensity(1.6, false, 0.0).unwrap();
        assert!(entering > 0.0 && entering < 1.0);
        assert_eq!(echo.intensity(1.7, false, 0.0), Some(1.0));
        let both = line.fills(1.75, false);
        assert_eq!((both[0].boundary, both[1].boundary), (2.25, 3.75));
        assert!(both[0].shine > 0.0 && both[1].shine > 0.0);
        assert_eq!(line.fills(1.75, true), [fill(3, 3.0), fill(6, 6.0)]);
        assert_eq!(line.fills(1.25, false)[0].boundary, 0.75);
        assert_eq!(line.fills(1.25, false)[1], fill(6, 3.0));
        assert_eq!(line.intensity(3.2, false, 0.0), Some(0.0));
        assert_eq!(line.intensity(2.9, false, 0.0), Some(1.0));
        assert_eq!(line.intensity(2.9, true, 0.0), Some(1.0));
        assert_eq!(estimate_position(1.75, 4.0, false), 1.75);
        assert_eq!(estimate_position(1.75, 4.0, true), 1.75 + POSITION_RUN_ON);
    }

    #[test]
    fn seeking_out_of_a_gap_preserves_the_drawn_countdown_while_it_shrinks() {
        let mut frame = LyricsFrame {
            paused: true,
            fading: Vec::new(),
            seek_start: None,
            emphasis: vec![(1, 1.0)],
            scroll: 0.0,
            current: Some(1),
            gap_progress: 0.12,
            position: 11.2,
            reduced: false,
            sung: gpui::rgb(0xffffff),
        };
        frame.seek(20.0);
        frame.current = Some(2);
        frame.gap_progress = 0.0;
        assert_eq!(frame.gap_fill(1), 0.12);
        frame.seek(0.0);
        frame.current = Some(0);
        assert_eq!(frame.gap_fill(1), 0.12);
        frame.current = Some(1);
        frame.gap_progress = 0.6;
        assert_eq!(frame.gap_fill(1), 0.6);
        frame.fading.clear();
        frame.current = Some(2);
        assert_eq!(frame.gap_fill(1), 1.0);
    }

    #[test]
    fn line_seeks_never_finish_the_previous_word_or_light_a_skipped_line() {
        let mut line = LyricLine { end: Some(3.0), ..LyricLine::new(1.0, "Stay") };
        line.words.push(LyricWord { until: 4, start: 1.0, end: 3.0 });
        let mut frame = LyricsFrame {
            paused: false,
            fading: Vec::new(),
            seek_start: None,
            emphasis: vec![(0, 1.0)],
            scroll: 0.0,
            current: Some(0),
            gap_progress: 0.0,
            position: 2.0,
            reduced: false,
            sung: gpui::rgb(0xffcc88),
        };
        let mut looks = LineLooks {
            text: line.text.clone(),
            dim: gpui::rgb(0x777777),
            bright: gpui::rgb(0xffffff),
            sweep: None,
            opacity: 1.0,
            gap: None,
        };
        for target in [3.0, 5.0, 0.0] {
            frame.seek(target);
            frame.position = target;
            for step in (1..=12).rev() {
                assert!(!frame.apply_words(0, &line, step as f32 / 12.0, &mut looks));
                assert_eq!(
                    looks.sweep.take().unwrap().words,
                    [WordFill { until: 4, boundary: 2.0, shine: 1.0, lift: 1.0 }]
                );
            }
            frame.apply_words(1, &line, 0.0, &mut looks);
            assert!(looks.sweep.is_none());
        }
    }

    #[test]
    fn fading_track_keeps_the_drawn_word_boundary() {
        let mut line = LyricLine { end: Some(3.0), ..LyricLine::new(1.0, "Stay") };
        line.words.push(LyricWord { until: 4, start: 1.0, end: 3.0 });
        let frame = LyricsFrame {
            paused: false,
            fading: Vec::new(),
            seek_start: None,
            emphasis: vec![(0, 1.0)],
            scroll: 0.0,
            current: Some(0),
            gap_progress: 0.0,
            position: 2.0,
            reduced: false,
            sung: gpui::rgb(0xffcc88),
        };
        for opacity in [1.0, 0.75, 0.1] {
            let mut looks = LineLooks {
                text: line.text.clone(),
                dim: gpui::rgb(0x777777),
                bright: gpui::rgb(0xffffff),
                sweep: None,
                opacity,
                gap: None,
            };
            frame.apply_words(0, &line, 1.0, &mut looks);
            assert_eq!(looks.bright, looks.dim);
            assert_eq!(looks.sweep.unwrap().words, [WordFill { until: 4, boundary: 2.0, shine: 1.0, lift: 1.0 }]);
        }
    }

    #[test]
    fn completed_fill_stays_until_the_line_loses_emphasis() {
        let mut line = LyricLine { end: Some(3.0), ..LyricLine::new(1.0, "Stay") };
        line.words.push(LyricWord { until: 4, start: 1.0, end: 3.0 });
        for reduced in [false, true] {
            for position in [3.0, 3.5, 15.0] {
                assert_eq!(line.intensity(position, reduced, 1.0), Some(1.0));
                assert_eq!(line.fills(position, reduced), [fill(4, 4.0)]);
            }
            assert_eq!(line.intensity(4.0, reduced, 0.4), Some(0.4));
            assert_eq!(line.intensity(4.0, reduced, 0.0), Some(0.0));
        }
    }

    #[test]
    fn line_selection_for_a_position() {
        let lines = lines(&[10.0, 20.5, 20.5, 31.0]);
        assert_eq!(line_at(&lines, 0.0), None, "nothing is sung before the first line");
        assert_eq!(line_at(&lines, 9.99), None);
        assert_eq!(line_at(&lines, 9.999), None);
        assert_eq!(line_at(&lines, 9.99998), Some(0));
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
        Geometry::new(normal, current, 2.0)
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
        let geometry = Geometry::new(normal, current, 2.0);
        // Line 10 starts at 300 and is 50 high when current: its centre is at 325.
        assert_eq!(geometry.scroll_for(Some(10), 200.0, 0.5), 225.0);
        // On whole device pixels: 225.25 at twice the pixels is 225.5.
        assert_eq!(geometry.scroll_for(Some(10), 199.5, 0.5), 225.5);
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
    fn after_wheeling_the_list_returns_to_a_held_cursor_or_follows_the_song() {
        let lines = vec![Extent { height: 30.0 }; 30];
        let geometry = Geometry::new(lines.clone(), lines, 1.0);
        let base = geometry.scroll_for(Some(7), 200.0, 0.5);
        assert_eq!(geometry.manual_rest(None, Some(7), 200.0, 0.5, base), 0.0);
        assert_eq!(geometry.manual_rest(Some(19), Some(7), 200.0, 0.5, base), 360.0);
        assert_eq!(geometry.manual_rest(Some(3), Some(7), 200.0, 0.5, base), -120.0);
    }

    #[test]
    fn revealing_a_line_accounts_for_wrapping_and_the_sung_line_above_it() {
        let normal = vec![Extent { height: 30.0 }; 10];
        let mut current = normal.clone();
        current[1].height = 180.0;
        let geometry = Geometry::new(normal, current, 1.0);
        let emphasized = [(1, 1.0)];
        assert!(!geometry.cursor_visible(2, &emphasized, 60.0, 100.0));
        assert!(geometry.cursor_visible(1, &emphasized, 60.0, 100.0));
        let offset = geometry.manual_rest(Some(2), Some(1), 100.0, 0.5, 60.0);
        assert!(geometry.cursor_visible(2, &emphasized, 60.0 + offset, 100.0));
        assert!(!geometry.cursor_visible(2, &emphasized, 230.0, 100.0));
    }

    #[test]
    fn a_seek_after_scrolling_never_carries_the_lyrics_past_either_edge() {
        let now = Time(10.0);
        for reduced in [false, true] {
            let mut clock = Clock::new();
            clock.set_reduce_motion(reduced);
            for (offset, goal) in [(-300.0, 0.0), (300.0, 800.0)] {
                let mut scroll = ListScroll::rest(400.0);
                let mut manual = Spring::rest(offset);
                scroll.follow(&clock, now, goal, 800.0, &mut manual);
                let start = 400.0 + offset;
                assert_eq!(scroll.value(now), if reduced { goal } else { start });
                assert_eq!(manual.value(now), 0.0);
                assert_eq!(scroll.value(now.after(Motion::LYRIC.seconds)), goal);
                assert_eq!(manual.target(), 0.0);
            }
        }
    }

    #[test]
    fn resizing_synced_lyrics_bounds_both_the_wheel_position_and_its_target() {
        let now = Time(10.0);
        let clock = Clock::new();
        let mut manual = Spring::rest(-80.0);
        manual.retarget(now, 90.0, Spring::SCROLL);
        ListScroll::rest(20.0).fit_manual(&clock, now, 60.0, &mut manual);
        assert_eq!(manual.value(now), -20.0);
        assert_eq!(manual.target(), 40.0);
        ListScroll::rest(0.0).fit_manual(&clock, now, 0.0, &mut manual);
        assert_eq!(manual.value(now), 0.0);
        assert_eq!(manual.target(), 0.0);
    }

    #[test]
    fn a_line_change_keeps_a_manual_offset_that_still_fits() {
        let mut scroll = ListScroll::rest(400.0);
        let mut manual = Spring::rest(120.0);
        scroll.follow(&Clock::new(), Time(10.0), 430.0, 800.0, &mut manual);
        assert_eq!(scroll.target() + manual.target(), 550.0);
    }

    #[test]
    fn seeking_during_a_wheel_scroll_glides_from_the_drawn_position() {
        let clock = Clock::new();
        let start = Time(10.0);
        let mut scroll = ListScroll::rest(750.0);
        let mut manual = Spring::rest(0.0);
        scroll.glide_to(&clock, start, 800.0);
        clock.spring_to_at(start, &mut manual, -290.0, Spring::SCROLL);
        let clicked = start.after(0.12);
        let shown = scroll.value(clicked) + manual.value(clicked);
        assert!(manual.value(clicked) > manual.target());

        assert!(scroll.absorb_manual(&mut manual, clicked));
        assert_eq!(manual.value(clicked), 0.0);
        assert_eq!(scroll.value(clicked), shown);
        scroll.glide_to(&clock, clicked, 520.0);
        assert_eq!(scroll.value(clicked), shown);
        assert_eq!(scroll.value(clicked.after(Motion::LYRIC.seconds)), 520.0);
        assert_eq!(manual.value(clicked.after(2.5)), 0.0);
    }

    #[test]
    fn only_lines_in_the_viewport_are_visible() {
        let normal = vec![Extent { height: 30.0 }; 100];
        let geometry = Geometry::new(normal.clone(), normal, 1.0);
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
        let clock = Clock::new();
        let mut change = LyricsChange::still();
        assert!(change.replace(&clock, Time(0.), false, false));
        assert_eq!(change.outgoing(Time(0.)), (1., 0.));
        for ms in 0..=440 {
            let now = Time(f64::from(ms) / 1000.);
            assert!(change.outgoing(now).0 == 0. || change.arriving.value(now) == 0.);
        }
        assert_eq!(change.arriving.value(Time(0.44)), 1.);
    }

    #[test]
    fn switching_lyrics_sources_again_keeps_the_visible_lines_and_their_opacity() {
        let clock = Clock::new();
        let mut change = LyricsChange::still();
        assert!(change.replace(&clock, Time(0.), false, false));
        for ms in [55, 140] {
            let now = Time(f64::from(ms) / 1000.);
            let before = change.outgoing(now);
            assert!(!change.replace(&clock, now, false, false));
            assert_eq!(change.outgoing(now), before);
            assert_eq!(change.arriving.value(now), 0.);
        }
        for ms in [230, 330, 415] {
            let now = Time(f64::from(ms) / 1000.);
            let shown = change.arriving.value(now);
            assert!(shown > 0. && shown < 1.);
            let mut interrupted = LyricsChange { ..change };
            assert!(interrupted.replace(&clock, now, false, false));
            assert_eq!(interrupted.outgoing(now), (shown, shown - 1.));
            assert_eq!(interrupted.arriving.value(now), 0.);
            assert_eq!(interrupted.outgoing(now.after(LINE_FADE.seconds)).0, 0.);
        }
    }

    #[test]
    fn returning_from_a_track_without_lyrics_waits_for_the_note_to_fade() {
        for reduced in [false, true] {
            let mut clock = Clock::new();
            clock.set_reduce_motion(reduced);
            for ms in [70, 145, 245, 380] {
                let mut change = LyricsChange::still();
                change.replace(&clock, Time(0.), false, true);
                let back = Time(f64::from(ms) / 1000.);
                let previous = change.outgoing(back);
                assert!(!change.replace(&clock, back, true, false));
                assert_eq!(change.outgoing(back), previous);
                assert_eq!(change.arriving.value(back.after(crate::fades::SWAP_HALF.seconds)), 0.);
                assert_eq!(change.arriving.value(back.after(0.4)), 1.);
            }
        }
    }

    #[test]
    fn interlude_starts_after_all_voices_and_never_duplicates_a_gap() {
        let mut song = lines(&[1.0, 3.0, 5.0, 37.0, 41.0]);
        for (line, end) in song.iter_mut().zip([7.0, 4.0, 6.0, 38.0, 42.0]) {
            line.end = Some(end);
        }
        let expanded = with_gaps(song);
        assert_eq!(expanded.len(), 6);
        assert!(is_gap(&expanded[3]));
        assert_eq!(expanded[3].time, 8.0);
        assert_eq!(singing_anchor(&expanded, 22.0), Some(3));
        assert_eq!(singing_anchor(&expanded, 37.0), Some(4));
        assert_eq!(with_gaps(expanded.clone()), expanded);
        assert_eq!(with_gaps(lines(&[0.0, 37.0])).len(), 2);
    }

    #[test]
    fn outro_waits_for_the_longest_voice_and_uses_the_track_duration() {
        let mut song = lines(&[1.0, 3.0]);
        add_outro(&mut song, 90.0);
        assert_eq!(song.len(), 2);
        for (line, end) in song.iter_mut().zip([10.0, 7.0]) {
            line.end = Some(end);
            line.words.push(LyricWord { until: 2, start: line.time, end });
        }
        for duration in [0.0, 14.9, f32::NAN] {
            add_outro(&mut song, duration);
            assert_eq!(song.len(), 2);
        }
        add_outro(&mut song, 90.0);
        add_outro(&mut song, 90.0);
        let song = with_gaps(song);
        assert_eq!(song.len(), 3);
        assert!(is_gap(&song[2]));
        assert_eq!((song[2].time, song[2].end), (11.0, Some(90.0)));
    }

    #[test]
    fn lyricsfile_holds_the_completed_fill_once_before_dots() {
        let mut line = LyricLine::new(42.1, "Sky");
        line.end = Some(48.497);
        line.words.push(LyricWord { until: 3, start: 47.887, end: 48.497 });
        let next = LyricLine::new(54.66, "Blue");
        let song = with_gaps(vec![line.clone(), next.clone()]);
        assert_eq!(song[2].time, 49.497);
        assert_eq!(song[1].fills(48.6, false)[0].boundary, 3.0);
        assert_eq!(playback_anchor(&song, 49.49), Some(1));
        assert_eq!(playback_anchor(&song, 49.5), Some(2));
        assert_eq!(playback_anchor(&song, 54.66), Some(3));
        assert_eq!(with_gaps(song.clone()), song);

        let blank = LyricLine::new(48.497, "");
        let explicit = with_gaps(vec![line.clone(), blank.clone(), next.clone()]);
        assert_eq!(explicit[2].time, 49.497);
        line.end = Some(49.497);
        assert_eq!(with_gaps(vec![line, next])[2].time, 49.497);

        let lrc = vec![LyricLine::new(0.0, "Sky"), blank, LyricLine::new(54.66, "Blue")];
        assert_eq!(with_gaps(lrc.clone()), lrc);
    }

    #[test]
    fn paused_boundary_leaves_the_new_line_unfilled_and_clears_the_previous_tail() {
        let mut frame = LyricsFrame {
            paused: true,
            fading: Vec::new(),
            seek_start: None,
            emphasis: vec![(1, 1.0)],
            scroll: 0.0,
            current: Some(1),
            gap_progress: 0.0,
            position: 2.0,
            reduced: false,
            sung: gpui::rgb(0xffcc88),
        };
        let mut looks = LineLooks {
            text: "la".into(),
            dim: gpui::rgb(0x777777),
            bright: gpui::rgb(0xffffff),
            sweep: None,
            opacity: 1.0,
            gap: None,
        };
        for (i, start) in [1.0, 2.0].into_iter().enumerate() {
            let mut line = LyricLine::new(start, "la");
            line.end = Some(start + 1.0);
            line.words.push(LyricWord { until: 2, start, end: start + 1.0 });
            for position in [1.9999, 2.0, 2.0001] {
                frame.position = position;
                looks.bright = gpui::rgb(0xffffff);
                frame.apply_words(i, &line, f32::from(i == 1), &mut looks);
                assert!(looks.sweep.is_none());
                assert_eq!(looks.bright, looks.dim);
            }
            if i == 1 {
                frame.position = 2.5;
                frame.apply_words(i, &line, 1.0, &mut looks);
                assert_eq!(looks.sweep.unwrap().words[0].boundary, 1.0);
                break;
            }
        }
    }

    #[test]
    fn timed_lines_fade_in_without_saturating_on_the_first_frame() {
        let mut line = LyricLine { end: Some(12.0), ..LyricLine::new(8.0, "Stay") };
        line.words.push(LyricWord { until: 4, start: 8.0, end: 12.0 });
        assert_eq!(line.intensity(8.0, false, 0.0), Some(0.0));
        assert!((line.intensity(8.07, false, 0.0).unwrap() - 0.5).abs() < 0.001);
        assert_eq!(line.intensity(8.2, false, 0.0), Some(1.0));
        assert_eq!(line.intensity(8.0, true, 0.0), Some(1.0));
    }

    #[test]
    fn a_paused_gap_follows_seeks_without_asking_for_frames() {
        let paused = Gap::at(0.0, 12.0, 3.0, 10.0, false);
        assert_eq!(paused.progress, 0.25);
        assert!(!paused.moving);
        let sought = Gap::at(0.0, 12.0, 6.0, 0.1, false);
        assert_eq!(sought.progress, 0.5);
        assert!(!sought.moving);
        let resumed = Gap::at(0.0, 12.0, 6.0, 0.1, true);
        assert!(resumed.moving && resumed.progress > sought.progress);
    }

    #[test]
    fn a_gap_rests_after_the_last_dot_or_a_stalled_feed() {
        let end = 20.0 + LAST_GAP;
        let complete = Gap::at(20.0, end, end, 0.0, true);
        assert_eq!(complete.progress, 1.0);
        assert!(!complete.moving);
        let stalled = Gap::at(20.0, end, 21.0, POSITION_RUN_ON, true);
        assert!(!stalled.moving);
        assert_eq!(stalled.progress, Gap::at(20.0, end, 21.0, 10.0, true).progress);
        assert!(Gap::at(20.0, end, 22.0, 0.0, true).moving);
    }

    #[test]
    fn a_long_intro_counts_down_as_a_gap_of_its_own() {
        let late = vec![LyricLine::new(12.0, "first")];
        let lines = with_intro(late);
        assert_eq!(lines.len(), 2);
        assert!(is_gap(&lines[0]) && lines[0].time == 0.0);
        assert_eq!(line_at(&lines, 3.0), Some(0), "the intro is the current line");
        // A short intro, or one already marked, gets none.
        assert_eq!(with_intro(vec![LyricLine::new(1.0, "la")]).len(), 1);
        assert_eq!(with_intro(vec![LyricLine::new(9.0, " ")]).len(), 1);
        assert!(with_intro(Vec::new()).is_empty());
    }

    /// Height of the view in the tests of a change of line.
    const VIEW: f32 = 700.0;

    /// Where the rows of the lines on screen land in one frame as GPUI draws them: the
    /// baseline of each row, `(line, row) -> y`, on the device pixel grid. GPUI puts each
    /// line's element on the grid, then each glyph's baseline once more.
    type Drawn = BTreeMap<(usize, usize), f32>;

    fn drawn(
        geometry: &Geometry,
        rows: &[usize],
        emphasized: &[(usize, f32)],
        scroll: f32,
        style: LyricsStyle,
    ) -> Drawn {
        let scale = geometry.scale;
        // GPUI's rounding, halves toward zero.
        let grid = |value: f32| ((value * scale).abs() - 0.5).ceil().copysign(value) / scale;
        let color = Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };
        let mut drawn = Drawn::new();
        for placed in Placed::all(geometry, emphasized, scroll, VIEW - style.pad_top - style.pad_bottom, style, false) {
            let rows = rows[placed.index];
            // The faces of a heading and a text family differ in their metrics.
            let shape = LyricShape::metrics_only(rows, (0.93, 0.24), (1.02, 0.27));
            let look = text_look(&placed, style, color, rows);
            let top = grid(placed.top);
            for row in 0..rows {
                drawn.insert((placed.index, row), grid(top + shape.baseline(&look, row)));
            }
        }
        drawn
    }

    /// Lines of so many `rows` each, measured in `style` at `scale` device pixels per
    /// pixel.
    fn measured(style: LyricsStyle, rows: &[usize], scale: f32) -> Geometry {
        let extents = |size: TextSize, gap: f32| -> Vec<Extent> {
            rows.iter().map(|rows| Extent { height: *rows as f32 * size.line + 2.0 * gap }).collect()
        };
        Geometry::new(extents(style.line, style.gap), extents(style.current, style.current_gap), scale)
    }

    /// The frames a display of `hz` shows from just before line `from` passes the
    /// emphasis on to the next line until long after.
    fn change_of_line(geometry: &Geometry, rows: &[usize], style: LyricsStyle, from: usize, hz: f64) -> Vec<Drawn> {
        let viewport = VIEW - style.pad_top - style.pad_bottom;
        let clock = Clock::new();
        let start = Time(10.0);
        let mut scroll = ListScroll::rest(geometry.scroll_for(Some(from), viewport, style.anchor));
        let mut frames = vec![drawn(geometry, rows, &emphasis_at(&[], Some(from), start), scroll.value(start), style)];
        let mut emphasis = Vec::new();
        pass_emphasis(&mut emphasis, Some(from), Some(from + 1), &clock, start);
        scroll.glide_to(&clock, start, geometry.scroll_for(Some(from + 1), viewport, style.anchor));
        for frame in 0..(0.5 * hz) as usize {
            // The playback position that changes the line comes between two frames.
            let now = start.after(((frame as f64 + 0.37) / hz) as f32);
            let emphasized = emphasis_at(&emphasis, Some(from + 1), now);
            frames.push(drawn(geometry, rows, &emphasized, scroll.value(now), style));
        }
        frames
    }

    #[test]
    fn lines_move_in_step_through_a_change_of_line() {
        // Before: in the panel grown for a narrow window, whose heights are fractions of
        // a pixel, neighbouring lines stepped a device pixel apart in 325 of 410 frames
        // at 60 Hz. Lines below a line that grew by more rows than the one shrinking
        // went down by up to 1.2 px (2 device pixels) before the list took them up.
        let rows = [1, 1, 2, 1, 1, 3, 1, 2, 2, 1, 1, 1, 2, 1, 1, 1].repeat(3);
        let panel = LyricsStyle::panel();
        for (name, style, scale) in [
            ("full screen", LyricsStyle::full_screen(), 2.0),
            ("stacked", LyricsStyle::stacked(), 2.0),
            ("panel", panel, 2.0),
            ("panel", panel, 1.0),
            ("grown panel", panel.for_width(GROW_FROM), 2.0),
            ("grown panel", panel.for_width(GROW_FROM), 1.5),
        ] {
            let geometry = measured(style, &rows, scale);
            let viewport = VIEW - style.pad_top - style.pad_bottom;
            for hz in [60.0, 120.0] {
                for from in 14..28 {
                    let case = format!("{name} at {scale}x, {hz} Hz, line {from} to {}", from + 1);
                    let frames = change_of_line(&geometry, &rows, style, from, hz);
                    let even = geometry.growth(from) == geometry.growth(from + 1);
                    for (at, pair) in frames.windows(2).enumerate() {
                        // How far the lines that keep their size moved, in device pixels:
                        // all by as much on either side of the two lines that change, and
                        // on both sides alike when those two change by as much.
                        let (mut above, mut below) = (BTreeSet::new(), BTreeSet::new());
                        for ((line, row), y) in &pair[1] {
                            let Some(before) = pair[0].get(&(*line, *row)) else { continue };
                            let step = ((y - before) * scale).round() as i32;
                            if *line < from {
                                above.insert(step);
                            } else if *line > from + 1 {
                                below.insert(step);
                            }
                        }
                        assert!(above.len() <= 1 && below.len() <= 1, "{case}, frame {at}: {above:?} {below:?}");
                        if even && !above.is_empty() && !below.is_empty() {
                            assert_eq!(above, below, "{case}, frame {at}: the sides move apart");
                        }
                    }
                    // No row of any line, growing, shrinking or neither, turns back.
                    let (first, last) = (&frames[0], &frames[frames.len() - 1]);
                    for (key, end) in last {
                        let Some(begin) = first.get(key) else { continue };
                        let way = (end - begin).signum();
                        let mut before = *begin;
                        for (at, frame) in frames.iter().enumerate() {
                            let Some(y) = frame.get(key) else { continue };
                            let back = if way == 0.0 { *y != *begin } else { (y - before) * way < -1e-3 };
                            assert!(
                                !back,
                                "{case}: line {} row {} goes back at frame {at}: {before} to {y}",
                                key.0, key.1
                            );
                            before = *y;
                        }
                    }
                    // And the change ends where the lines rest, without a last step.
                    let goal = geometry.scroll_for(Some(from + 1), viewport, style.anchor);
                    let rest = drawn(&geometry, &rows, &[(from + 1, 1.0)], goal, style);
                    assert_eq!(last, &rest, "{case}: the last frame is not the resting one");
                }
            }
        }
    }

    #[test]
    fn empty_lines_show_a_pause_mark() {
        assert_eq!(shown_text(&LyricLine::new(0.0, "  ")).as_ref(), PAUSE_MARK);
        assert_eq!(shown_text(&LyricLine::new(0.0, "la")).as_ref(), "la");
    }
}
