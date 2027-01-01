//! The command palette: where a `:` command is typed, in the main window and in the
//! search popup alike, and where `?` looks up the keys.
//!
//! A large text field with a `:` prompt, a line of help or an error under it, the
//! commands and argument values that fit what is typed (each with what it does, the
//! current value of what it changes, and the keys bound to it), and a footer of key
//! hints. In the keys mode ([`PaletteMode::Keys`]) the prompt is `?` and the rows are
//! the commands bound to keys, the keys found by what is typed or pressed lit; a key
//! pressed shows as a cap in the field. The look is that of the search popup: in the popup the palette takes the
//! popup's place while a command is typed ([`crate::search_popup::SearchPopup::set_command`]);
//! in the main window it floats in the upper third in a card of its own
//! ([`PaletteCard`]).
//!
//! The palette runs nothing. Its owner keeps the text field, lists the suggestions
//! and listens to clicks on them.

use std::{ops::Range, rc::Rc};

use gpui::{App, Entity, FontWeight, IntoElement, Rgba, ScrollDelta, SharedString, Window, div, prelude::*, px};
use honeyamp_i18n::tr;

use crate::{
    album_grid::AlbumKey,
    controls::{button_surface, hover_surface, palette},
    fades::{LiveLabel, Reveal, Swap},
    highlight::highlighted,
    icon::Icon,
    motion::{Clock, Motion, Time, Tween},
    search_popup::{self, EQUALIZER_BARS, FooterHint, FooterHints, FooterMeter, HintKey},
    sized::sized,
    text_input::TextInput,
    theme::{Frame, SoftShadow, TextSize, radius, tabular, text},
};

/// Artwork shared by frames of an album suggestion.
#[derive(Clone)]
pub struct AlbumCover(pub std::sync::Arc<gpui::RenderImage>);

impl std::fmt::Debug for AlbumCover {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("AlbumCover").field(&self.0.id).finish()
    }
}

impl PartialEq for AlbumCover {
    fn eq(&self, other: &Self) -> bool {
        self.0.id == other.0.id
    }
}
impl Eq for AlbumCover {}

/// A suggestion of the palette: a command or an argument value that fits what is
/// typed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Suggestion {
    /// The release cover for an album suggestion.
    pub cover: Option<AlbumCover>,
    /// What is typed when it is taken, such as `seek` or `left`.
    pub name: SharedString,
    /// The byte ranges of `name` that match what is typed, marked.
    pub matches: Vec<Range<usize>>,
    /// The arguments it takes, such as `<position>`; empty for none.
    pub arguments: SharedString,
    /// What it does.
    pub description: SharedString,
    /// The current value of what it changes, such as `45%` for `volume` or `on` for
    /// `toggle-waveform`; `None` for a command that changes no state.
    pub state: Option<SharedString>,
    /// The keys bound to it, as the keyboard names them (`s`, `⇧→`, `g p`): shown as key
    /// caps at the right end. Empty for none.
    pub keys: Vec<SharedString>,
    /// Which of `keys` the keys typed or pressed in the keys mode found, by index: their
    /// caps are lit.
    pub keys_lit: Vec<usize>,
}

/// What the palette is for, which its prompt shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PaletteMode {
    /// Commands are typed (`:`).
    #[default]
    Commands,
    /// The keys are looked up (`?`): the commands with their keys, found by what they do
    /// or by a key pressed.
    Keys,
}

/// The line under the field.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PaletteHint {
    /// How the command typed is written, and what it does.
    Usage(SharedString),
    /// Why the command cannot run.
    Error(SharedString),
    /// A command ran and the palette stayed open for another (Shift-Return), or what a
    /// command answered.
    Done(SharedString),
}

/// A choice in the command palette. Album actions name their target so a late
/// click cannot affect another suggestion that has taken the same place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PalettePick {
    /// Take a suggestion just like Enter.
    Select(usize),
    /// Leave this album out of the picks for 30 days.
    Hide(AlbumKey),
    /// Bring back the last hidden album.
    UndoHide(AlbumKey),
}

/// Contextual buttons for local album suggestions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DigControls {
    /// Album keys in the same order as the visible suggestions.
    pub albums: Vec<AlbumKey>,
    /// Shortcut for hiding the selected album, if available.
    pub hide_key: Option<SharedString>,
    /// Most recent hide in this palette, even after the last result disappears.
    pub undo: Option<AlbumKey>,
    /// Shortcut for bringing the last album back, if available.
    pub undo_key: Option<SharedString>,
}

/// What the palette shows besides the text field.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PaletteContent {
    /// Local album actions, if the listener is choosing an album.
    pub dig: Option<DigControls>,
    /// Keys from the command-line context.
    pub shortcuts: search_popup::FieldShortcuts,
    /// The scroll position shared with the window handling Enter.
    pub scroll: Option<Entity<PaletteScroll>>,
    /// The suggestions, best first.
    pub items: Vec<Suggestion>,
    /// Rows to reserve while a request is pending. Previous results stay visible but cannot be picked.
    pub preview_rows: Option<usize>,
    /// The one selected, if any.
    pub selected: Option<usize>,
    /// The line under the field.
    pub hint: Option<PaletteHint>,
    /// What Return does, for the footer: `Run`, or `Complete` while the suggestion
    /// taken still needs an argument.
    pub enter: SharedString,
    /// Whether Shift-Enter can run the selection without closing the palette.
    pub stay_open: bool,
    /// The note at the right of the field, such as `62 commands`.
    pub summary: SharedString,
    /// What the palette is for: its prompt is `:` or `?`.
    pub mode: PaletteMode,
    /// A key pressed in the keys mode in place of text, as a cap in the field, such as
    /// `⌘L`.
    pub chord: Option<SharedString>,
    /// What the list says while nothing fits; a default line when empty.
    pub empty: SharedString,
}

impl PaletteContent {
    /// Keep the card steady without leaving stale suggestions clickable.
    pub fn fitted_height(&self, room: f32) -> f32 {
        fitted_height(self.preview_rows.unwrap_or(self.items.len()), self.hint.is_some(), room)
    }

    /// Return true if Enter brought a suggestion hidden by wheel scrolling
    /// back into view. A subsequent press can take the suggestion.
    pub fn reveal_selection(&self, cx: &mut App) -> bool {
        let (Some(scroll), Some(index)) = (&self.scroll, self.selected) else { return false };
        scroll.update(cx, |state, cx| {
            let revealed = state.reveal_selection(index);
            if revealed {
                cx.notify();
            }
            revealed
        })
    }
}

/// The height of the text field, the same as the search popup's.
pub const FIELD: f32 = 66.0;
/// The height of the line under the field, when there is one.
const HINT: f32 = 30.0;
/// The footer, the same as the search popup's.
const FOOTER: f32 = 40.0;
const LIST_PAD_TOP: f32 = 6.0;
const LIST_PAD_BOTTOM: f32 = 8.0;
const LIST_PAD_X: f32 = 10.0;
const ROW: f32 = 40.0;
const ROW_GAP: f32 = 2.0;
/// The list's height while nothing fits what is typed: a single quiet line.
const EMPTY: f32 = 48.0;
/// Suggestions shown at a time; the list moves to keep the selected one in view.
pub const ROWS_SHOWN: usize = 8;
/// The width of the card in the main window, the same as the search popup.
pub const CARD_WIDTH: f32 = search_popup::POPUP_SIZE.0;

/// Shared resting position for search, commands and key help. Leave the input
/// in place as results arrive, reserving room for a full list below it.
pub fn overlay_layout(window: &Window) -> (f32, f32, f32) {
    const MARGIN: f32 = 16.0;
    let viewport = crate::shell::content_size(window);
    let room = f32::from(viewport.height);
    let width = CARD_WIDTH.min(f32::from(viewport.width) - 2.0 * MARGIN);
    let top = (room * 0.2).min(room - height(ROWS_SHOWN, true) - MARGIN).max(MARGIN);
    (top, width, (room - top - MARGIN).max(0.0))
}

/// The colour of error messages.
const ERROR_TEXT: Rgba = Rgba { r: 1.0, g: 0.56, b: 0.52, a: 1.0 };

/// The name and the description of a row; the description stands on the name's
/// baseline.
const ROW_NAME: TextSize = TextSize { size: 14.0, line: 20.0 };
const ROW_DESCRIPTION: TextSize = TextSize { size: 12.5, line: 16.0 };

/// The height the palette needs for `rows` suggestions, with or without the line under
/// the field.
///
/// ```
/// use honeyamp_ui::command_palette::height;
///
/// assert!(height(3, false) < height(3, true));
/// assert_eq!(height(20, false), height(8, false), "eight rows at most");
/// assert!(height(0, false) > 66.0 + 40.0, "an empty list still says so");
/// ```
pub fn height(rows: usize, hint: bool) -> f32 {
    let shown = rows.min(ROWS_SHOWN);
    let list =
        if shown == 0 { EMPTY } else { LIST_PAD_TOP + shown as f32 * (ROW + ROW_GAP) - ROW_GAP + LIST_PAD_BOTTOM };
    FIELD + if hint && shown > 0 { HINT } else { 0.0 } + list + FOOTER + 2.0 // card border
}

/// Keep whole suggestions above the footer when the window is short.
pub fn fitted_height(rows: usize, hint: bool, room: f32) -> f32 {
    let mut shown = rows.min(ROWS_SHOWN);
    while shown > 1 && height(shown, hint) > room {
        shown -= 1;
    }
    height(shown, hint).min(room.max(0.0))
}

/// The suggestions shown of `count` with `selected` among them: a window of at most
/// [`ROWS_SHOWN`] that keeps the selection in view.
///
/// ```
/// use honeyamp_ui::command_palette::shown_window;
///
/// assert_eq!(shown_window(3, None), 0..3);
/// assert_eq!(shown_window(20, Some(0)), 0..8);
/// assert_eq!(shown_window(20, Some(12)), 5..13);
/// assert_eq!(shown_window(20, Some(19)), 12..20);
/// ```
pub fn shown_window(count: usize, selected: Option<usize>) -> Range<usize> {
    PaletteScroll::default().layout(count, selected, ROWS_SHOWN as f32 * STRIDE - ROW_GAP).0
}

type PickHandler = Rc<dyn Fn(PalettePick, &mut Window, &mut App)>;

/// Wheel motion moves the list independently of the keyboard cursor. Reveal
/// the cursor again on a key step, or if shrinking the card would clip it.
#[derive(Default)]
pub struct PaletteScroll {
    offset: f32,
    viewport: f32,
    selected: Option<usize>,
    wheeled: bool,
    highlight: Option<SuggestionHighlight>,
    arrival: Option<Tween>,
    commands: CommandRows,
}

// While the card contracts, keep the disappearing rows below the last match
// for paint only. Selection, scrolling and clicks use the live result count.
#[derive(Default)]
struct CommandRows(Vec<(Suggestion, Tween)>);

impl CommandRows {
    fn update(&mut self, items: &mut Vec<Suggestion>, clock: &Clock, now: Time) -> [f32; ROWS_SHOWN] {
        let mut opacity = [1.; ROWS_SHOWN];
        let count = items.len().min(ROWS_SHOWN);
        let same_prefix = self
            .0
            .iter()
            .zip(items.iter())
            .all(|((old, _), new)| old.name == new.name && old.arguments == new.arguments);
        if count == 0 || clock.reduce_motion() {
            self.0.clear();
            return opacity;
        }
        if !same_prefix {
            self.0.clear();
        }
        for (index, (row, fade)) in self.0.iter_mut().enumerate() {
            let visible = index < count;
            let target = f32::from(visible);
            if fade.target() != target {
                let motion = if visible { Motion::POPUP_SHOW } else { Motion::POPUP_HIDE };
                *fade = clock.tween_at(now, fade.value(now), target, motion);
            }
            opacity[index] = fade.value(now);
            if visible {
                if *row != items[index] {
                    row.clone_from(&items[index]);
                }
            } else if !fade.done(now) {
                items.push(row.clone());
            } else {
                break;
            }
        }
        self.0.truncate(items.len());
        for item in items.iter().take(count).skip(self.0.len()) {
            self.0.push((item.clone(), Tween::fixed(1.)));
        }
        opacity
    }
}

struct SuggestionHighlight {
    row: RowHighlight,
    name: SharedString,
    opacity: Tween,
}

const STRIDE: f32 = ROW + ROW_GAP;

/// A background shared by the palette and search. Only the paint moves. The
/// viewport, hit targets and selected action always use the current layout.
#[derive(Clone, Copy)]
pub(crate) struct RowHighlight {
    index: usize,
    top: Tween,
    height: Tween,
}

impl RowHighlight {
    /// Viewport coordinates keep the highlight at the edge when the list scrolls
    /// underneath it. A wrap or a layout change should not sweep across the list.
    pub(crate) fn follow(
        previous: Option<Self>,
        index: usize,
        top: f32,
        height: f32,
        clock: &Clock,
        now: Time,
    ) -> Self {
        let snap = Self { index, top: Tween::fixed(top), height: Tween::fixed(height) };
        let Some(old) = previous else { return snap };
        if clock.reduce_motion() {
            return snap;
        }
        if index == old.index && top == old.top.target() && height == old.height.target() {
            return old;
        }
        if index.abs_diff(old.index) != 1 {
            return snap;
        }
        old.slide(index, top, height, clock, now)
    }

    /// A page key can cross several visible rows without wrapping.
    pub(crate) fn slide(self, index: usize, top: f32, height: f32, clock: &Clock, now: Time) -> Self {
        let old = self;
        if clock.reduce_motion() || (top == old.top.value(now) && height == old.height.value(now)) {
            return Self { index, top: Tween::fixed(top), height: Tween::fixed(height) };
        }
        let motion = Motion { seconds: 0.105, moves: true, ..Motion::POPUP_SHOW };
        Self {
            index,
            top: clock.tween_at(now, old.top.value(now), top, motion),
            height: clock.tween_at(now, old.height.value(now), height, motion),
        }
    }

    pub(crate) fn paint(self, now: Time, color: Rgba, window: &Window, cx: &App) -> gpui::Div {
        if !self.top.done(now) || !self.height.done(now) {
            crate::debug::animate(window, cx, "row highlight");
        }
        div().absolute().top(px(self.top.value(now))).h(px(self.height.value(now))).rounded(px(11.0)).bg(color)
    }
}

impl PaletteScroll {
    /// Start an edited query at the top. Keep a visible first suggestion's
    /// fade so that typing and backspacing do not restart it on every key.
    pub fn reset_query(&mut self) {
        let highlight = self.highlight.take().filter(|h| h.row.index == 0 && self.offset == 0.);
        let commands = std::mem::take(&mut self.commands);
        *self = Self { highlight, commands, ..Self::default() };
    }

    fn highlight(
        &mut self,
        visible: &Range<usize>,
        name: Option<&SharedString>,
        clock: &Clock,
        now: Time,
    ) -> Option<(RowHighlight, Tween)> {
        let last = self.highlight.take();
        let index = self.selected.or_else(|| last.as_ref().map(|h| h.row.index))?;
        let name = name.filter(|_| visible.contains(&index))?;
        // A typed argument can clear the selection. Only fade over the same
        // suggestion. A replacement row must never look selected.
        let target = f32::from(self.selected.is_some());
        if self.selected.is_none() && last.as_ref()?.name != *name {
            return None;
        }
        let mut opacity = last.as_ref().map_or(Tween::fixed(0.), |h| h.opacity);
        // Scrolling can bring an existing selection back into view. It is
        // already selected, so expose it with the row on the first frame.
        if self.wheeled || clock.reduce_motion() {
            opacity = Tween::fixed(target);
        } else if opacity.target() != target {
            opacity = clock.tween_at(now, opacity.value(now), target, Motion::POPUP_HIDE);
        }
        if target == 0. && opacity.done(now) {
            return None;
        }
        let y = index as f32 * STRIDE - self.offset;
        let row = RowHighlight::follow(last.map(|h| h.row), index, y, ROW, clock, now);
        self.highlight = Some(SuggestionHighlight { row, name: name.clone(), opacity });
        Some((row, opacity))
    }

    // Animate the first results after an empty wait. While editing a visible
    // list, keep it at full opacity so every letter doesn't pulse the rows.
    fn results(&mut self, waiting: bool, clock: &Clock, now: Time) -> Option<Tween> {
        if waiting {
            self.arrival = Some(Tween::fixed(0.));
            return None;
        }
        let fade = self.arrival.as_mut()?;
        if fade.target() == 0. {
            *fade = clock.tween_at(now, 0., 1., Motion::REFLOW);
        }
        if fade.done(now) {
            self.arrival = None;
        }
        self.arrival
    }

    fn maximum(&self, count: usize) -> f32 {
        (count as f32 * STRIDE - ROW_GAP - self.viewport).max(0.0)
    }

    fn reveal_selection(&mut self, index: usize) -> bool {
        if !self.wheeled || self.selected != Some(index) || self.viewport < ROW {
            return false;
        }
        let previous = self.offset;
        self.reveal(index);
        self.offset != previous
    }

    fn reveal(&mut self, index: usize) {
        let top = index as f32 * STRIDE;
        self.offset = self.offset.clamp((top + ROW - self.viewport).min(top), top);
        self.wheeled = false;
    }

    fn layout(&mut self, count: usize, selected: Option<usize>, viewport: f32) -> (Range<usize>, f32) {
        let shrank = viewport < self.viewport;
        self.viewport = viewport;
        if (selected != self.selected || shrank)
            && let Some(index) = selected
        {
            self.reveal(index);
        }
        self.selected = selected;
        self.offset = self.offset.min(self.maximum(count));
        let first = (self.offset / STRIDE).floor() as usize;
        let end = ((self.offset + viewport) / STRIDE).ceil() as usize;
        (first..end.min(count), first as f32 * STRIDE - self.offset)
    }
}

/// The palette's content: the field, the line under it, the suggestions and the
/// footer, filling what holds it. [`PaletteCard`] holds it in the main window; the
/// search popup holds it in its own frame.
#[derive(IntoElement)]
pub struct CommandPalette {
    input: Entity<TextInput>,
    content: PaletteContent,
    equalizer: [f32; EQUALIZER_BARS],
    meter: Option<FooterMeter>,
    on_pick: Option<PickHandler>,
    shown: f32,
}

impl CommandPalette {
    /// Fade the suggestions and hints while keeping the shared input fully visible.
    pub(crate) fn reveal(mut self, shown: f32) -> Self {
        self.shown = shown;
        self
    }

    /// A palette around `input` showing `content`.
    pub fn new(input: Entity<TextInput>, content: PaletteContent) -> Self {
        Self { input, content, equalizer: search_popup::EQUALIZER_REST, meter: None, on_pick: None, shown: 1.0 }
    }

    /// The heights of the footer's equalizer bars, as shares of its height: the popup's
    /// follow the music; elsewhere they rest as the bars icon.
    pub fn equalizer(mut self, equalizer: [f32; EQUALIZER_BARS]) -> Self {
        self.equalizer = equalizer;
        self
    }

    /// Leave space for a moving meter drawn beside the cached suggestions.
    pub fn meter(mut self, meter: FooterMeter) -> Self {
        self.meter = Some(meter);
        self
    }

    /// Calls `handler` when a suggestion or one of its buttons is clicked.
    pub fn on_pick(mut self, handler: impl Fn(PalettePick, &mut Window, &mut App) + 'static) -> Self {
        self.on_pick = Some(Rc::new(handler));
        self
    }
}

/// The footer's hints: what Return does, Shift-Return to stay, completing (not in the
/// keys mode, where Tab only selects), selecting (with the arrows, and with Control-J
/// and Control-K while there is room for them) and closing.
pub(crate) fn footer_hints(
    enter: SharedString,
    mode: PaletteMode,
    stay_open: bool,
    shortcuts: &search_popup::FieldShortcuts,
) -> FooterHints {
    let mut hints = Vec::new();
    if let Some(key) = &shortcuts.activate {
        hints.push(FooterHint::new(0, key.caps().collect(), enter));
    }
    if stay_open {
        hints.push(FooterHint::new(1, vec![HintKey::Icon(Icon::Shift), HintKey::Icon(Icon::Enter)], tr("ui-run-open")));
    }
    if mode == PaletteMode::Commands && shortcuts.tab {
        hints.push(FooterHint::new(3, vec![HintKey::Text("tab".into())], tr("ui-next")));
    }
    hints.extend(shortcuts.select_hint(5));
    hints.extend(shortcuts.close_hint(7));
    // Short of room, the name of the app goes first, then Close (Esc closing goes without
    // saying), then the Control keys.
    FooterHints { hints, name_rank: 8 }
}

/// A key cap of a row, as [`Kbd`](crate::controls::Kbd) draws one; a lit cap (a key the keys mode found)
/// takes the accent.
fn key_cap(label: SharedString, lit: bool, palette: crate::tint::Palette) -> gpui::Div {
    div()
        .h(px(20.0))
        .min_w(px(20.0))
        .px(px(5.0))
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .rounded(px(radius::KEY))
        .bg(if lit { Rgba { a: 0.55, ..palette.accent } } else { palette.white(0.1) })
        .text_size(px(11.0))
        .line_height(px(text::TINY.line))
        .text_color(if lit { palette.text } else { palette.text_2 })
        .child(label)
}

fn dig_button(
    pick: PalettePick,
    key: Option<SharedString>,
    handler: Option<PickHandler>,
    window: &mut Window,
    cx: &mut App,
) -> gpui::Stateful<gpui::Div> {
    let palette = palette(window, cx);
    let (id, label) = match pick {
        PalettePick::Hide(album) => (("dig-hide", album.0), tr("app-dig-hide")),
        PalettePick::UndoHide(album) => (("dig-undo", album.0), tr("platform-undo")),
        PalettePick::Select(_) => unreachable!(),
    };
    button_surface(id, palette.white(0.06), palette.white(0.14), window, cx)
        .flex()
        .flex_none()
        .items_center()
        .rounded(px(radius::KEY + 2.0))
        .gap(px(6.0))
        .h(px(26.0))
        .px(px(7.0))
        .text_size(px(text::SMALL.size))
        .text_color(palette.text_2)
        .child(label)
        .when_some(key, |button, key| button.child(key_cap(key, false, palette)))
        .on_mouse_down(gpui::MouseButton::Left, |_, window, cx| {
            window.prevent_default();
            cx.stop_propagation();
        })
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            if let Some(handler) = &handler {
                handler(pick, window, cx);
            }
        })
}

// When saving a hide or undo, keep outgoing titles and artwork together even
// as the card shrinks. Rows before the first change don't need a transition.
struct DigRows {
    albums: Vec<AlbumKey>,
    items: Vec<Suggestion>,
    undo: Option<AlbumKey>,
    empty: SharedString,
}

#[derive(Clone, Copy)]
struct DigFrame {
    first: usize,
    opacity: f32,
    current: bool,
}

fn dig_frame(content: &mut PaletteContent, window: &mut Window, cx: &mut App) -> Option<DigFrame> {
    let dig = content.dig.as_mut()?;
    let rows = |dig: &DigControls, items: &[Suggestion], empty: &SharedString| DigRows {
        albums: dig.albums.clone(),
        items: items.to_vec(),
        undo: dig.undo,
        empty: empty.clone(),
    };
    let state =
        window.use_keyed_state("dig-rows", cx, |_, _| (Swap::new(rows(dig, &content.items, &content.empty)), 0));
    state.update(cx, |(swap, first), cx| {
        let clock = Clock::global(cx);
        let now = clock.now();
        let old = swap.current();
        if old.albums != dig.albums || old.undo != dig.undo || old.empty != content.empty {
            let swap_rows = old.undo != dig.undo && old.albums != dig.albums && !clock.reduce_motion();
            *first = old.albums.iter().zip(&dig.albums).take_while(|(a, b)| a == b).count();
            swap.set(rows(dig, &content.items, &content.empty), |_, _| !swap_rows, clock);
            if !swap_rows {
                swap.finish();
            }
        }
        if !swap.is_animating(now) || clock.reduce_motion() {
            swap.finish();
            return None;
        }
        crate::debug::animate(window, cx, "album suggestions");
        let Some(visible) = swap.frame(now).into_iter().next() else {
            return Some(DigFrame { first: *first, opacity: 0.0, current: false });
        };
        if !visible.current {
            dig.albums.clone_from(&visible.value.albums);
            content.items.clone_from(&visible.value.items);
            content.empty = visible.value.empty.clone();
        }
        Some(DigFrame { first: *first, opacity: visible.opacity, current: visible.current })
    })
}

fn dig_selection(index: usize, selected: bool, window: &mut Window, cx: &mut App) -> f32 {
    let state = window.use_keyed_state(("dig-selected", index), cx, |_, _| Tween::fixed(f32::from(selected)));
    state.update(cx, |fade, cx| {
        let clock = Clock::global(cx);
        let now = clock.now();
        let target = f32::from(selected);
        if fade.target() != target {
            *fade = clock.tween_at(now, fade.value(now), target, Motion::POPUP_SHOW);
        }
        if !fade.done(now) {
            crate::debug::animate(window, cx, "album suggestion button");
        }
        fade.value(now)
    })
}

impl RenderOnce for CommandPalette {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let frame = Frame::begin(window, cx);
        let palette = frame.palette;
        let mut content = self.content;
        let keys_escape = if content.mode == PaletteMode::Keys {
            let searched = content.chord.is_some() || !self.input.read(cx).text().is_empty();
            let label = if searched { tr("ui-clear") } else { tr("ui-close") };
            content.shortcuts.close.take().map(|key| FooterHint::new(7, key.caps().collect(), label))
        } else {
            None
        };
        let preview = content.preview_rows.is_some();
        let on_pick = self.on_pick.filter(|_| !preview);
        let wide = f32::from(crate::shell::content_size(window).width) >= 600.0;
        let undo = content.dig.as_ref().and_then(|dig| {
            let state = window.use_keyed_state("dig-undo-visibility", cx, |_, _| (None, Reveal::new(false)));
            let (album, opacity) = state.update(cx, |(key, shown), cx| {
                let clock = Clock::global(cx);
                let now = clock.now();
                *key = dig.undo.or(*key);
                shown.set(dig.undo.is_some(), clock);
                if shown.is_animating(now) {
                    crate::debug::animate(window, cx, "undo album hide");
                }
                (key.filter(|_| !shown.is_closed(now)), shown.opacity(now))
            });
            let key = if wide { dig.undo_key.clone() } else { None };
            let button = dig_button(PalettePick::UndoHide(album?), key, on_pick.clone(), window, cx);
            Some(button.opacity(opacity * self.shown))
        });
        let transition = dig_frame(&mut content, window, cx);
        let scroll = content
            .scroll
            .unwrap_or_else(|| window.use_keyed_state("palette-scroll", cx, |_, _| PaletteScroll::default()));

        let field = div()
            .h(px(FIELD))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(12.0))
            .px(px(22.0))
            .border_b_1()
            .border_color(palette.white(0.09))
            .text_size(px(23.0))
            .line_height(px(30.0))
            // As wide as the popup's magnifying glass, so that the text starts where a
            // query does.
            .child(
                div()
                    .w(px(20.0))
                    .flex_none()
                    .flex()
                    .justify_center()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(palette.accent)
                    .opacity(self.shown)
                    .child(match content.mode {
                        PaletteMode::Commands => ":",
                        PaletteMode::Keys => "?",
                    }),
            )
            // A key pressed stands in the field as its cap, where the text would be.
            .when_some(content.chord.clone(), |field, chord| {
                field.child(
                    div()
                        .flex_none()
                        .h(px(30.0))
                        .px(px(10.0))
                        .flex()
                        .items_center()
                        .rounded(px(radius::KEY + 2.0))
                        .bg(Rgba { a: 0.55, ..palette.accent })
                        .border_1()
                        .border_color(palette.white(0.2))
                        .text_size(px(17.0))
                        .line_height(px(22.0))
                        .text_color(palette.text)
                        .child(chord),
                )
            })
            .child(div().flex_1().min_w_0().child(self.input))
            .child(
                div()
                    .flex_none()
                    .text_size(px(text::SMALL.size))
                    .line_height(px(text::SMALL.line))
                    .font_features(tabular())
                    .text_color(palette.text_3)
                    .opacity(self.shown)
                    .child(LiveLabel::new("palette-summary", content.summary.clone())),
            )
            .children(undo);

        let count = content.items.len();
        let (arrival, row_opacity) = scroll.update(cx, |state, cx| {
            if count == 0 {
                state.highlight = None;
            }
            let clock = Clock::global(cx);
            let arrival = state.results(preview && count == 0, clock, frame.now);
            let rows = if content.mode == PaletteMode::Commands
                && content.dig.is_none()
                && !preview
                && content.selected == Some(0)
                && state.offset == 0.
                && content.hint.is_none()
            {
                state.commands.update(&mut content.items, clock, frame.now)
            } else {
                state.commands.0.clear();
                [1.; ROWS_SHOWN]
            };
            (arrival, rows)
        });
        let painted = content.items.len();
        if painted > count || row_opacity.iter().take(count).any(|opacity| *opacity < 1.) {
            crate::debug::animate(window, cx, "command suggestions");
        }
        let opacity = arrival.map_or(1., |fade| {
            crate::debug::animate(window, cx, "palette results");
            fade.value(frame.now)
        });
        let mut hint = content.hint.clone().map(|hint| {
            let error = matches!(hint, PaletteHint::Error(_));
            let (text, color) = match hint {
                PaletteHint::Usage(text) => (text, palette.text_3),
                PaletteHint::Error(text) => (text, ERROR_TEXT),
                PaletteHint::Done(text) => (text, palette.accent_soft),
            };
            let line = if count == 0 { div().items_center() } else { div().items_end() };
            line.h(px(if count == 0 { EMPTY } else { HINT }))
                .flex_none()
                .flex()
                .px(px(LIST_PAD_X + 12.0))
                .text_size(px(text::SMALL.size))
                .line_height(px(text::SMALL.line))
                .text_color(color)
                .child(if error {
                    div().flex_1().min_w_0().h(px(text::SMALL.line)).child(crate::marquee::marquee_when(
                        "palette-error",
                        text,
                        true,
                    ))
                } else {
                    div().truncate().child(LiveLabel::new("palette-message", text))
                })
        });

        let cursor = content.selected;
        let highlight_name = cursor
            .or_else(|| scroll.read(cx).highlight.as_ref().map(|h| h.row.index))
            .and_then(|index| content.items.get(index))
            .map(|item| item.name.clone());
        let draw_row =
            move |index: usize, width: f32, window: &mut Window, cx: &mut App| {
                let item = &content.items[index];
                let fade = transition.filter(|change| index >= change.first);
                let shown = fade.map_or_else(|| row_opacity.get(index).copied().unwrap_or(1.), |f| f.opacity);
                let selected = cursor == Some(index);
                let current = index < count && fade.is_none_or(|f| f.current);
                let hover = palette.white(if selected || preview || !current { 0.0 } else { 0.06 });
                let on_pick = on_pick.clone().filter(|_| current);
                let (surface, over) = hover_surface(("palette-row", index), window, cx, |_, _, _| {});
                let hide = content.dig.as_ref().and_then(|dig| {
                    let album = *dig.albums.get(index)?;
                    let focus = dig_selection(index, selected, window, cx);
                    let amount = over.max(focus);
                    if amount <= 0.0 {
                        return None;
                    }
                    let key = if width >= 560.0 && (selected || focus > 0.0) { dig.hide_key.clone() } else { None };
                    Some(dig_button(PalettePick::Hide(album), key, on_pick.clone(), window, cx).opacity(amount))
                });
                let stacked = content.mode == PaletteMode::Keys && width < 620.0;
                let name = div()
                    .min_w_0()
                    .truncate()
                    .text_size(px(ROW_NAME.size))
                    .line_height(px(if stacked { 17.0 } else { ROW_NAME.line }))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(if selected { palette.text } else { palette.text_2 })
                    .child(highlighted(item.name.clone(), &item.matches, palette.accent_soft));
                let details =
                    div()
                        .flex()
                        .flex_1()
                        .items_center()
                        .gap(px(10.0))
                        .when(!item.arguments.is_empty(), |row| {
                            row.child(
                                div()
                                    .flex_none()
                                    .text_size(px(ROW_DESCRIPTION.size))
                                    .line_height(px(ROW_DESCRIPTION.line))
                                    .text_color(palette.text_3)
                                    .child(item.arguments.clone()),
                            )
                        })
                        // The description gives way to the value and the keys, which stay
                        // whole.
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .when(!stacked, |label| label.pl(px(4.0)))
                                .text_size(px(ROW_DESCRIPTION.size))
                                .line_height(px(ROW_DESCRIPTION.line))
                                .text_color(palette.text_3)
                                .h(px(ROW_DESCRIPTION.line))
                                .child(crate::marquee::marquee_when(
                                    ("palette-description", index),
                                    item.description.clone(),
                                    selected,
                                )),
                        )
                        .children(hide)
                        .when_some(item.state.clone(), |row, state| {
                            row.child(
                                div()
                                    .flex_none()
                                    .h(px(20.0))
                                    .px(px(8.0))
                                    .flex()
                                    .items_center()
                                    .rounded_full()
                                    .bg(palette.white(0.06))
                                    .text_size(px(11.5))
                                    .line_height(px(text::TINY.line))
                                    .font_features(tabular())
                                    .text_color(palette.text_2)
                                    .child(LiveLabel::new("palette-state", state)),
                            )
                        })
                        .when(!item.keys.is_empty(), |row| {
                            row.child(div().flex().flex_none().items_center().gap(px(4.0)).children(
                                item.keys.iter().enumerate().map(|(index, keys)| {
                                    key_cap(keys.clone(), item.keys_lit.contains(&index), palette)
                                }),
                            ))
                        });
                surface
                    .bg(Rgba { a: hover.a * over, ..hover })
                    .when(current, |row| row.cursor_pointer().active(|style| style.opacity(0.8)))
                    .h(px(ROW))
                    .flex_none()
                    .flex()
                    .when(stacked, |row| row.flex_col().justify_center())
                    .when(!stacked, |row| row.items_center().gap(px(10.0)))
                    .px(px(12.0))
                    .rounded(px(11.0))
                    .when_some(on_pick, |row, on_pick| {
                        row.on_click(move |_, window, cx| on_pick(PalettePick::Select(index), window, cx))
                    })
                    .when_some(item.cover.as_ref(), |row, cover| {
                        crate::images::ImageStore::track(cx, &cover.0);
                        row.child(gpui::img(cover.0.clone()).size(px(32.0)).flex_none().rounded(px(5.0)))
                    })
                    .child(name)
                    .child(details)
                    .opacity(shown)
                    .into_any_element()
            };

        let list = if count == 0 {
            div().flex_1().min_h_0().overflow_hidden().child(hint.take().unwrap_or_else(|| {
                div()
                    .h(px(EMPTY))
                    .flex_none()
                    .flex()
                    .items_center()
                    .px(px(LIST_PAD_X + 12.0))
                    .text_size(px(text::SMALL.size))
                    .text_color(palette.text_3)
                    .child(LiveLabel::new(
                        "palette-empty",
                        if content.empty.is_empty() && !preview {
                            SharedString::from(tr("ui-command-empty"))
                        } else {
                            content.empty.clone()
                        },
                    ))
            }))
        } else {
            div()
                .flex_1()
                .min_h_0()
                .mt(px(LIST_PAD_TOP))
                .mb(px(LIST_PAD_BOTTOM))
                .mx(px(LIST_PAD_X))
                .overflow_hidden()
                .child(sized(move |bounds, window, cx| {
                    let (range, top, highlight) = scroll.update(cx, |state, cx| {
                        let (range, top) = state.layout(count, cursor, f32::from(bounds.size.height));
                        let highlight = state.highlight(&range, highlight_name.as_ref(), Clock::global(cx), frame.now);
                        (range, top, highlight)
                    });
                    div()
                        .id("palette-list")
                        .w(bounds.size.width)
                        .h(bounds.size.height)
                        .relative()
                        .on_scroll(move |event, _, cx| {
                            let dy = match event.delta {
                                ScrollDelta::Pixels(delta) => f32::from(delta.y),
                                ScrollDelta::Lines(delta) => delta.y * STRIDE,
                            };
                            scroll.update(cx, |state, cx| {
                                let next = (state.offset - dy).clamp(0.0, state.maximum(count));
                                if next != state.offset {
                                    state.highlight = None;
                                    state.offset = next;
                                    state.wheeled = true;
                                    cx.notify();
                                }
                            });
                        })
                        .children(highlight.map(|(row, opacity)| {
                            if !opacity.done(frame.now) {
                                crate::debug::animate(window, cx, "suggestion highlight");
                            }
                            row.paint(frame.now, palette.white(0.12 * opacity.value(frame.now)), window, cx)
                                .left_0()
                                .w_full()
                        }))
                        .child(
                            div().absolute().top(px(top)).w_full().flex().flex_col().gap(px(ROW_GAP)).children(
                                range
                                    .chain(count..painted)
                                    .map(|index| draw_row(index, f32::from(bounds.size.width), window, cx)),
                            ),
                        )
                        .into_any_element()
                }))
        };

        let mut hints = if content.preview_rows.unwrap_or(count) == 0 {
            FooterHints { hints: content.shortcuts.close_hint(0).into_iter().collect(), name_rank: 8 }
        } else {
            footer_hints(
                if content.enter.is_empty() { tr("ui-run").into() } else { content.enter.clone() },
                content.mode,
                content.stay_open,
                &content.shortcuts,
            )
        };
        hints.hints.extend(keys_escape);
        let equalizer = self.equalizer;
        let meter = self.meter;
        let (accent, dim) = (palette.accent, palette.text_4);
        let footer = div()
            .h(px(FOOTER))
            .flex_none()
            .relative()
            .flex()
            .items_center()
            .px(px(18.0))
            .border_t_1()
            .border_color(palette.white(0.09))
            .bg(palette.black(0.18))
            // Clipping is rectangular: the footer rounds its own corners, inside the
            // frame's border.
            .rounded_b(px(radius::BAR - 1.0))
            .text_size(px(text::SMALL.size))
            .text_color(palette.text_3)
            .child(sized(move |bounds, window, cx| {
                search_popup::footer_row(
                    f32::from(bounds.size.width),
                    &hints,
                    meter
                        .as_ref()
                        .map_or_else(|| search_popup::footer_bars(equalizer, accent), |m| m.placeholder(accent)),
                    dim,
                    window,
                    cx,
                )
            }));

        div()
            .size_full()
            .flex()
            .flex_col()
            .font_family(frame.font.clone())
            .text_color(palette.text)
            .text_size(px(text::BODY.size))
            .line_height(px(text::BODY.line))
            .child(field)
            .children(hint.map(|line| line.opacity(self.shown)))
            .child(
                list.opacity(
                    self.shown * opacity * if count == 0 { transition.map_or(1.0, |f| f.opacity) } else { 1.0 },
                ),
            )
            .child(footer.opacity(self.shown))
    }
}

/// The palette in a card of its own, as the main window shows it: the search popup's
/// surface, border and shadow, `height` tall. It fades in while it rises a few pixels
/// into place as `shown` goes from 0 to 1, and back; a click inside stays inside.
#[derive(IntoElement)]
pub struct PaletteCard {
    palette: gpui::AnyElement,
    shown: f32,
    height: f32,
    reduce_motion: bool,
}

impl PaletteCard {
    /// A card around `palette`, `height` tall, `shown` from 0 to 1.
    pub fn new(palette: impl IntoElement, height: f32, shown: f32) -> Self {
        Self { palette: palette.into_any_element(), shown, height, reduce_motion: false }
    }

    /// Leaves out the rise, keeping only the fade.
    pub fn reduce_motion(mut self, reduce: bool) -> Self {
        self.reduce_motion = reduce;
        self
    }
}

impl RenderOnce for PaletteCard {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let palette = palette(window, cx);
        let shown = self.shown.clamp(0.0, 1.0);
        let rise = search_popup::popup_rise(shown, self.reduce_motion);
        let fade = crate::fades::CardFade::new(shown);
        let height = self.height.round();
        let state = window.use_keyed_state("palette-shadow", cx, |_, _| (height, SoftShadow::default()));
        let shadow = state.update(cx, |(previous, tile), _| {
            let settled = *previous == height;
            *previous = height;
            settled.then(|| tile.clone())
        });
        div().pt(px(rise)).w_full().child(
            div()
                .occlude()
                .w_full()
                .h(px(height))
                .opacity(fade.surface)
                .rounded(px(radius::BAR))
                .map(|card| search_popup::shade_popup(card, shadow.as_ref()))
                .child(search_popup::popup_surface(self.palette, fade, &palette)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn completing_a_command_fades_only_the_extra_rows_and_can_reverse_midway() {
        let clock = Clock::new();
        let mut rows = CommandRows::default();
        let row = |name| Suggestion { name: SharedString::from(name), ..Default::default() };
        let mut edit = |full: bool, time| {
            let mut items = vec![row("eq")];
            if !full {
                items.push(row("next"));
            }
            let opacity = rows.update(&mut items, &clock, Time(time));
            assert_eq!(opacity[0], 1.);
            (items.len(), opacity[1])
        };
        assert_eq!(edit(false, 0.), (2, 1.));
        assert_eq!(edit(true, 1.), (2, 1.));
        let mid = edit(true, 1.05);
        assert!(mid.1 > 0. && mid.1 < 1.);
        assert_eq!(edit(false, 1.05), mid);
        assert_eq!(edit(false, 1.3), (2, 1.));
        assert_eq!(edit(true, 1.4), (2, 1.));
        assert_eq!(edit(true, 1.6).0, 1);
    }

    #[test]
    fn reordering_or_reducing_motion_cannot_replay_discarded_commands() {
        let mut clock = Clock::new();
        let mut rows = CommandRows::default();
        let row = |name| Suggestion { name: SharedString::from(name), ..Default::default() };
        for reduce in [false, true] {
            let mut items = vec![row("eq"), row("next")];
            rows.update(&mut items, &clock, Time(1.));
            clock.set_reduce_motion(reduce);
            let name = if reduce { "eq" } else { "next" };
            let mut rest = vec![row(name)];
            rows.update(&mut rest, &clock, Time(1.1));
            assert_eq!(rest, vec![row(name)]);
        }
    }

    #[test]
    fn clearing_and_restoring_the_selection_reverses_the_current_highlight() {
        let clock = Clock::new();
        let mut list = PaletteScroll::default();
        let off = SharedString::from("off");
        let mut edit = |selected, now| {
            list.reset_query();
            let (range, _) = list.layout(2, selected, STRIDE * 2.);
            list.highlight(&range, Some(&off), &clock, now).map(|(_, opacity)| opacity)
        };
        let enter = edit(Some(0), Time(1.)).unwrap();
        assert_eq!(enter.value(Time(1.)), 0.);
        assert_eq!(edit(Some(0), Time(1.03)), Some(enter));
        let turn = Time(1.06);
        let exit = edit(None, turn).unwrap();
        assert_eq!(exit.value(turn), enter.value(turn));
        assert!(exit.value(turn) > 0. && exit.value(turn) < 1.);
        let back = Time(1.1);
        let resume = edit(Some(0), back).unwrap();
        assert_eq!(resume.value(back), exit.value(back));
        assert!(resume.value(back) < exit.value(turn));
        assert_eq!(resume.value(Time(1.5)), 1.);
        assert_eq!(edit(None, Time(2.)).unwrap().value(Time(2.)), 1.);
        assert_eq!(edit(None, Time(2.5)), None);
        assert!(list.highlight.is_none());
    }

    #[test]
    fn incomplete_suggestions_never_light_a_replacement_or_hidden_row() {
        let mut clock = Clock::new();
        let mut list = PaletteScroll::default();
        let (off, on) = (SharedString::from("off"), SharedString::from("on"));
        let mut paint = |cursor, name: &SharedString, clock: &Clock, now| {
            let (range, _) = list.layout(3, cursor, STRIDE);
            list.highlight(&range, Some(name), clock, now).map(|(_, opacity)| opacity)
        };
        assert!(paint(Some(0), &off, &clock, Time(1.)).is_some());
        assert_eq!(paint(None, &on, &clock, Time(1.3)), None);
        clock.set_reduce_motion(true);
        assert_eq!(paint(Some(0), &off, &clock, Time(2.)), Some(Tween::fixed(1.)));
        assert_eq!(paint(None, &off, &clock, Time(2.03)), None);
        assert_eq!(paint(Some(2), &off, &clock, Time(3.)), Some(Tween::fixed(1.)));
        assert!(list.highlight(&(0..1), Some(&off), &clock, Time(3.1)).is_none());
        assert!(list.highlight.is_none());
    }

    #[test]
    fn wheeling_a_selected_row_into_view_keeps_it_lit_on_every_frame() {
        let clock = Clock::new();
        let name = SharedString::from("activate");
        let mut list = PaletteScroll { selected: Some(1), wheeled: true, ..Default::default() };
        for offset in [STRIDE * 3., STRIDE, 6., 3., 0.] {
            list.offset = offset;
            list.highlight = None;
            let (range, _) = list.layout(12, Some(1), STRIDE * 4.);
            let highlight = list.highlight(&range, Some(&name), &clock, Time(1.));
            if offset > STRIDE {
                assert!(highlight.is_none());
            } else {
                let (row, opacity) = highlight.unwrap();
                assert_eq!(row.top, Tween::fixed(STRIDE - offset));
                assert_eq!(opacity, Tween::fixed(1.));
            }
        }
    }

    #[test]
    fn row_highlight_reverses_at_its_visible_bounds_and_stops() {
        let clock = Clock::new();
        let start = Time(1.0);
        let first = RowHighlight::follow(None, 0, 0.0, ROW, &clock, start);
        let down = RowHighlight::follow(Some(first), 1, STRIDE, ROW + 10.0, &clock, start);
        let turn = Time(1.035);
        assert!(down.top.value(turn) > 0.0 && down.top.value(turn) < STRIDE);
        assert!(down.height.value(turn) > ROW && down.height.value(turn) < ROW + 10.0);
        let back = RowHighlight::follow(Some(down), 0, 0.0, ROW, &clock, turn);
        assert_eq!(back.top.value(turn), down.top.value(turn));
        assert_eq!(back.height.value(turn), down.height.value(turn));
        let redraw = RowHighlight::follow(Some(back), 0, 0.0, ROW, &clock, Time(1.1));
        assert!(redraw.top.done(Time(1.15)));
        assert_eq!(redraw.top.value(Time(1.15)), 0.0);
        assert_eq!(redraw.height.value(Time(1.15)), ROW);
    }

    #[test]
    fn a_page_step_can_travel_between_non_adjacent_rows_without_changing_wrap_behavior() {
        let mut clock = Clock::new();
        let now = Time(0.);
        let first = RowHighlight::follow(None, 0, 0., ROW, &clock, now);
        let slide = first.slide(5, 200., ROW + 10., &clock, now);
        let turn = Time(0.04);
        let y = slide.top.value(turn);
        assert!(y > 0. && y < 200.);
        assert_eq!(slide.slide(0, 0., ROW, &clock, turn).top.value(turn), y);
        clock.set_reduce_motion(true);
        assert_eq!(slide.slide(0, 0., ROW, &clock, turn).top.value(turn), 0.);
    }

    #[test]
    fn row_highlight_snaps_on_wrap_scroll_and_reduced_motion() {
        let mut clock = Clock::new();
        let now = Time(1.0);
        let last = RowHighlight::follow(None, 7, 7.0 * STRIDE, ROW, &clock, now);
        let first = RowHighlight::follow(Some(last), 0, 0.0, ROW, &clock, now);
        assert!(first.top.done(now));
        let wheel = RowHighlight::follow(Some(first), 0, -4.0, ROW, &clock, now);
        assert_eq!(wheel.top.value(now), -4.0);
        let next = RowHighlight::follow(Some(last), 8, 7.0 * STRIDE, ROW, &clock, now);
        assert!(next.top.done(now), "stationary viewport edge");
        let moving = RowHighlight::follow(Some(first), 1, STRIDE, ROW, &clock, now);
        clock.set_reduce_motion(true);
        let reduced = RowHighlight::follow(Some(moving), 1, STRIDE, ROW, &clock, now);
        assert!(reduced.top.done(now));
        assert_eq!(reduced.top.value(now), STRIDE);
    }

    #[test]
    fn delayed_suggestions_keep_room_and_enter_once_without_replaying_on_edits() {
        let pending = PaletteContent { preview_rows: Some(3), ..Default::default() };
        assert_eq!(pending.fitted_height(600.), height(3, false));
        let mut list = PaletteScroll::default();
        let mut clock = Clock::new();
        assert!(list.results(false, &clock, Time(1.)).is_none());
        assert!(list.results(true, &clock, Time(2.)).is_none());
        let fade = list.results(false, &clock, Time(2.1)).unwrap();
        assert_eq!(fade.value(Time(2.1)), 0.);
        assert_eq!(list.results(false, &clock, Time(2.17)), Some(fade));
        assert!(list.results(false, &clock, Time(3.)).is_none());
        clock.set_reduce_motion(true);
        assert!(list.results(true, &clock, Time(4.)).is_none());
        assert!(list.results(false, &clock, Time(4.1)).is_none());
    }

    #[test]
    fn short_cards_fit_whole_rows_and_an_error_replaces_the_empty_line() {
        let room = 420.0 - 32.0;
        assert_eq!(fitted_height(90, false, room), height(6, false));
        assert_eq!(fitted_height(90, true, room), height(5, true));
        assert_eq!(fitted_height(90, true, search_popup::POPUP_SIZE.1), height(7, true));
        assert_eq!(height(0, false), height(0, true));
    }

    #[test]
    fn enter_reveals_a_wheel_clipped_suggestion_only_once() {
        let viewport = 2.0 * STRIDE - ROW_GAP;
        let mut list = PaletteScroll { offset: 1.0, viewport, selected: Some(0), wheeled: true, ..Default::default() };
        assert!(list.reveal_selection(0));
        assert_eq!(list.offset, 0.0);
        assert!(!list.reveal_selection(0));
        list.wheeled = true;
        assert!(!list.reveal_selection(0), "already visible");
        list.selected = Some(8);
        list.wheeled = true;
        assert!(list.reveal_selection(8));
        assert_eq!(list.offset, 7.0 * STRIDE);
        assert!(!list.reveal_selection(8));
    }

    #[test]
    fn enter_does_not_wait_for_layout_or_an_impossibly_small_viewport() {
        let mut list = PaletteScroll { selected: Some(8), wheeled: true, ..Default::default() };
        assert!(!list.reveal_selection(8));
        list.viewport = ROW - 1.0;
        assert!(!list.reveal_selection(8));
        list.viewport = 2.0 * ROW;
        assert!(!list.reveal_selection(7), "new cursor before next layout");
        list.wheeled = false;
        assert!(!list.reveal_selection(8));
    }

    #[test]
    fn wheel_scroll_survives_redraws_and_keyboard_steps_reveal_the_cursor() {
        let viewport = 6.0 * STRIDE - ROW_GAP;
        let mut list = PaletteScroll { offset: 10.5 * STRIDE, ..Default::default() };
        assert_eq!(list.layout(90, None, viewport), (10..17, -0.5 * STRIDE));
        assert_eq!(list.layout(90, None, viewport), (10..17, -0.5 * STRIDE));
        assert_eq!(list.layout(90, Some(0), viewport), (0..6, 0.0));
        assert_eq!(list.layout(90, Some(89), viewport), (84..90, 0.0));
        assert_eq!(list.layout(90, Some(89), viewport - STRIDE), (85..90, 0.0));
        assert_eq!(list.layout(3, None, viewport), (0..3, 0.0));
    }
}
