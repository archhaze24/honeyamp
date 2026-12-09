//! The content of the global search popup: a large text field, results in sections
//! with the matched parts marked, and a footer of key hints.
//!
//! The view searches nothing. It reports the query as it is typed, is handed
//! results, and reports which one was chosen.
//!
//! The window around it is a borderless overlay, as launchers have: no title bar, a
//! transparent window around the rounded, shadowed popup, in the upper part of the
//! screen. [`window_candidates`] gives the options for it on each platform, best
//! first, [`prepare_window`] finishes it once open, and [`window_content`] lays the
//! popup out inside it.

use std::{cell::Cell, collections::HashMap, ops::Range, sync::Arc, time::Duration};

use gpui::{
    AnyElement, App, Bounds, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, KeyBinding, ObjectFit,
    Pixels, RenderImage, Rgba, ScrollDelta, ScrollEvent, SharedString, Window, actions, div, img, linear_color_stop,
    linear_gradient, prelude::*, px,
};

use crate::{
    command_palette::{self, CommandPalette, PaletteContent},
    controls::Kbd,
    highlight::highlighted,
    icon::{Icon, icon},
    images::ImageStore,
    motion::{Clock, Motion, Spring, Time, Tween},
    sized::sized,
    text_input::{TextInput, TextInputEvent},
    theme::{self, Frame, TextSize, Theme, radius, tabular, text},
    tint::{CoverColors, CoverGlide, PanelColors, placeholder},
};

actions!(
    search_popup,
    [
        /// Select the next result.
        SelectNext,
        /// Select the previous result.
        SelectPrevious,
        /// Choose the selected result for the queue instead of playing it.
        Enqueue,
    ]
);

/// The key context of the popup; its bindings are limited to it.
pub const KEY_CONTEXT: &str = "SearchPopup";

/// Binds the keys of the popup that the text field does not handle: the arrows (and
/// `ctrl-n`, `ctrl-p`) move the selection, Shift-Return enqueues. An application
/// with its own keymap calls [`SearchPopup::select_next`], [`SearchPopup::choose`]
/// and the like instead.
pub fn bind_default_keys(cx: &mut App) {
    let context = Some(KEY_CONTEXT);
    cx.bind_keys([
        KeyBinding::new("down", SelectNext, context),
        KeyBinding::new("ctrl-n", SelectNext, context),
        KeyBinding::new("up", SelectPrevious, context),
        KeyBinding::new("ctrl-p", SelectPrevious, context),
        KeyBinding::new("shift-enter", Enqueue, context),
    ]);
}

/// What stands at the right end of a result.
#[derive(Clone, Debug, PartialEq)]
pub enum SearchMeta {
    /// Nothing.
    None,
    /// A plain note: a track count, a duration.
    Text(SharedString),
    /// A position inside a track, for lyric hits: shown as a chip with a play mark.
    Timestamp(SharedString),
}

/// One search result.
#[derive(Clone)]
pub struct SearchRow {
    /// Identifies the result; events name the result by it, so that one chosen
    /// while new results arrive is never mistaken for another.
    pub id: u64,
    /// The small cover.
    pub cover: Option<Arc<RenderImage>>,
    /// An artist picture over the fallback cover.
    pub artist_picture: Option<ArtistPicture>,
    /// The cover's colours, shown until the cover arrives; the selected row's
    /// colours also glow behind the text field.
    pub colors: CoverColors,
    /// Whether the cover is shown as a circle, as for artists.
    pub round: bool,
    /// The main text.
    pub title: SharedString,
    /// The byte ranges of `title` that matched the query.
    pub matches: Vec<Range<usize>>,
    /// The secondary text: artist, album.
    pub subtitle: SharedString,
    /// Whether the secondary text goes under the main text, as for lyric lines,
    /// instead of after it.
    pub stacked: bool,
    /// What stands at the right end.
    pub meta: SearchMeta,
    /// What Return does with this result, for the footer: `Play album`.
    pub action: SharedString,
}

/// One picture for an artist result, with a fade only when just fetched.
#[derive(Clone)]
pub struct ArtistPicture {
    /// The decoded thumbnail.
    pub image: Arc<RenderImage>,
    /// Moment the picture arrived, or `None` if it was cached before the row appeared.
    pub fade_from: Option<Time>,
}

/// The fade an artist picture starts with when its row is shown again. The same image
/// as the row's picture before keeps that picture's fade, as it stands: a keystroke
/// during the fade, which republishes the picture as cached, neither snaps it to full
/// nor starts it over. A different image fades as it came, unless its row is offscreen:
/// pictures that arrived there are already in place when the row scrolls into view.
fn picture_fade(previous: Option<&ArtistPicture>, incoming: &ArtistPicture, visible: bool) -> Option<Time> {
    match previous.filter(|previous| Arc::ptr_eq(&previous.image, &incoming.image)) {
        Some(previous) => previous.fade_from,
        None if visible => incoming.fade_from,
        None => None,
    }
}

/// Whether the cover of `incoming` is late: its row stands on screen without it, and it
/// comes now. Such a cover fades in over the row's colour instead of popping in. One
/// that came with its row (in memory, or ready within the wait for the results) is there
/// at once, and so is one for a row offscreen.
fn cover_is_late(previous: Option<&SearchRow>, incoming: &SearchRow, visible: bool) -> bool {
    visible && incoming.cover.is_some() && previous.is_some_and(|previous| previous.cover.is_none())
}

/// Width and height of a row's image, in logical pixels.
pub const RESULT_IMAGE_SIDE: f32 = 32.0;

/// A group of results under a heading.
#[derive(Clone)]
pub struct SearchSection {
    /// The heading, such as `Albums`.
    pub title: SharedString,
    /// The note at the right of the heading, such as `3 of 4`.
    pub count: SharedString,
    /// The results.
    pub rows: Vec<SearchRow>,
}

/// What the user did in the popup.
#[derive(Clone, Debug, PartialEq)]
pub enum SearchPopupEvent {
    /// The query changed.
    QueryChanged(String),
    /// Another result was selected: the [`SearchRow::id`] of it.
    SelectionChanged(u64),
    /// A result was chosen with Return, a click or [`SearchPopup::choose`].
    Activated {
        /// The [`SearchRow::id`] of the result.
        id: u64,
        /// What to do with it.
        choice: SearchChoice,
    },
    /// Escape was pressed, or [`SearchPopup::dismiss`] called.
    Dismissed,
    /// A suggestion of the command palette was clicked: its index
    /// ([`SearchPopup::set_command`]).
    CommandPicked(usize),
}

/// What a chosen result is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchChoice {
    /// Play it now (Return, a click).
    Play,
    /// Play it after the current track.
    PlayNext,
    /// Add it to the end of the queue (Shift-Return by default).
    Enqueue,
    /// Play a lyric line from that line rather than its track from the start
    /// (Command-Return); any other result plays as with [`SearchChoice::Play`].
    PlayFromLine,
    /// Show it in the main window instead of playing it (Command-O).
    ShowInWindow,
}

/// A key of the footer while Command is held that shows something the selected result
/// belongs to in the main window, such as its album (Command-1).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelatedHint {
    /// The caps of its keys, such as `⌘` and `1`.
    pub keys: Vec<SharedString>,
    /// What it shows: `Album`.
    pub label: SharedString,
    /// Whether the selected result has it; the hint of one it lacks is dimmed, and its
    /// key does nothing.
    pub available: bool,
}

/// Where the selection goes when the results of the same query are shown again:
/// `chosen` is the result the user moved the selection to for this query, if they did.
/// It stays on that result if it is still among `ids`; otherwise, or if the user chose
/// nothing, it goes to the first row. Returns the row and whether it is still the
/// user's choice.
fn selection_after_refresh(chosen: Option<u64>, ids: &[u64]) -> (usize, bool) {
    match chosen.and_then(|id| ids.iter().position(|candidate| *candidate == id)) {
        Some(row) => (row, true),
        None => (0, false),
    }
}

/// How many rows Option and a digit pick.
pub const QUICK_PICKS: usize = 9;

/// The digit that picks row `flat` with Option, for the first [`QUICK_PICKS`] rows.
fn quick_pick_digit(flat: usize) -> Option<SharedString> {
    (flat < QUICK_PICKS).then(|| (flat + 1).to_string().into())
}

/// Whether the modifier of the platform's shortcuts is held: Command on macOS, Control
/// elsewhere.
fn command_held(modifiers: &gpui::Modifiers) -> bool {
    if cfg!(target_os = "macos") { modifiers.platform } else { modifiers.control }
}

const FIELD: f32 = 66.0;
const FOOTER: f32 = 40.0;
const LIST_PAD_TOP: f32 = 4.0;
const LIST_PAD_BOTTOM: f32 = 8.0;
const LIST_PAD_X: f32 = 10.0;
const HEADING: f32 = 34.0;
const ROW: f32 = 42.0;
const ROW_STACKED: f32 = 52.0;
const ROW_GAP: f32 = 2.0;

/// An entry of the list: a heading or a row, with its place.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Entry {
    Heading { section: usize },
    Row { section: usize, row: usize, flat: usize },
}

/// The vertical arrangement of headings and rows.
#[derive(Clone, Debug, Default, PartialEq)]
struct ListLayout {
    /// Every entry with its top edge and height.
    entries: Vec<(Entry, f32, f32)>,
    height: f32,
    rows: usize,
}

impl ListLayout {
    /// The layout for sections given as the `stacked` flags of their rows.
    fn new(sections: &[Vec<bool>]) -> Self {
        let mut entries = Vec::new();
        let mut top = LIST_PAD_TOP;
        let mut flat = 0;
        for (section, rows) in sections.iter().enumerate() {
            if rows.is_empty() {
                continue;
            }
            entries.push((Entry::Heading { section }, top, HEADING));
            top += HEADING;
            for (row, stacked) in rows.iter().enumerate() {
                let height = if *stacked { ROW_STACKED } else { ROW };
                entries.push((Entry::Row { section, row, flat }, top, height));
                top += height + ROW_GAP;
                flat += 1;
            }
        }
        Self { entries, height: top + LIST_PAD_BOTTOM, rows: flat }
    }

    /// Top and bottom of a row, counted across sections.
    fn row_span(&self, flat: usize) -> Option<(f32, f32)> {
        self.entries.iter().find_map(|(entry, top, height)| match entry {
            Entry::Row { flat: index, .. } if *index == flat => Some((*top, *top + *height)),
            _ => None,
        })
    }

    /// The scroll offset that shows a row from `scroll`. The first row brings its
    /// heading along.
    fn scroll_to_reveal(&self, flat: usize, scroll: f32, viewport: f32) -> f32 {
        let Some((top, bottom)) = self.row_span(flat) else { return scroll };
        let goal = if flat == 0 {
            0.0
        } else if top < scroll {
            top - ROW_GAP
        } else if bottom > scroll + viewport {
            bottom + ROW_GAP + LIST_PAD_BOTTOM - viewport
        } else {
            scroll
        };
        goal.clamp(0.0, (self.height - viewport).max(0.0))
    }
}

/// The title and the grey subtitle of a result on one line, and of a lyric line's
/// result, whose subtitle (the track) goes below it.
const ROW_TITLE: TextSize = TextSize { size: 14.0, line: 20.0 };
const ROW_SUBTITLE: TextSize = TextSize { size: 12.5, line: 16.0 };
const STACKED_TITLE: TextSize = TextSize { size: 14.5, line: 20.0 };
const STACKED_SUBTITLE: TextSize = TextSize { size: 12.0, line: 16.0 };

/// Bars of the small equalizer in the footer.
pub const EQUALIZER_BARS: usize = 5;
/// The heights of the equalizer's bars at rest, as shares of its height: an uneven
/// skyline, as of the bars icon.
pub const EQUALIZER_REST: [f32; EQUALIZER_BARS] = [0.38, 0.66, 0.5, 0.78, 0.44];
/// The lowest bar of the equalizer while music plays, as a share of its height.
const EQUALIZER_FLOOR: f32 = 0.2;

/// The heights of the footer equalizer's bars in the frame being drawn: the shared
/// spectrum while music plays, the resting shape otherwise. The command palette of the
/// main window draws the same footer.
pub fn footer_equalizer(window: &Window, cx: &App) -> [f32; EQUALIZER_BARS] {
    crate::spectrum::levels(window, cx, "palette equalizer", crate::spectrum::Pace::Marker)
        .bars(EQUALIZER_REST, EQUALIZER_FLOOR)
}

/// The search popup view.
pub struct SearchPopup {
    input: Entity<TextInput>,
    sections: Vec<SearchSection>,
    /// The rows whose cover came late and is fading in, by row id, with when it came.
    cover_fades: HashMap<u64, Time>,
    layout: ListLayout,
    selected: usize,
    summary: SharedString,
    scroll: f32,
    viewport: f32,
    /// The colours glowing behind the field, following the selected result.
    glow: Option<CoverGlide>,
    /// The keys that show what the selected result belongs to, and whether Command is
    /// held: the footer then lists them instead of its usual hints.
    related: Vec<RelatedHint>,
    command_held: bool,
    /// Whether Option (Alt) is held: the first rows show the digits that pick them.
    option_held: bool,
    /// Whether every modifier has been let go since the popup opened. Until then the
    /// ones held are those of the shortcut that opened it (Control+Alt+Space), not a
    /// wish to see the Command or Option hints, which would flash as it opens.
    modifiers_released: bool,
    /// Whether the user moved the selection (keys, a click) since the query changed:
    /// only then does it stay on its result when the results are shown again.
    moved: bool,
    /// How far the popup has appeared, from 0 to 1: it fades in when made and out
    /// when hidden ([`SearchPopup::hide`]).
    presence: Tween,
    hiding: bool,
    /// The height of the popup on screen, following the height its results need:
    /// `None` until the first frame, which takes that height at once.
    height: Cell<Option<Spring>>,
    /// The command palette shown in place of the results while a `:` command is typed.
    command: Option<PaletteContent>,
    /// How far the glow of the selected cover shows: it fades out while a command is
    /// typed, which has no cover, and back.
    glow_shown: Tween,
}

impl EventEmitter<SearchPopupEvent> for SearchPopup {}

impl Focusable for SearchPopup {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.input.read(cx).focus_handle(cx)
    }
}

impl SearchPopup {
    /// An empty popup.
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe_global::<Theme>(|_, cx| cx.notify()).detach();
        let input = cx.new(|cx| TextInput::new("Search", window, cx));
        cx.subscribe(&input, |this, input, event: &TextInputEvent, cx| match event {
            TextInputEvent::Changed => cx.emit(SearchPopupEvent::QueryChanged(input.read(cx).text().to_string())),
            TextInputEvent::Submitted => this.choose(SearchChoice::Play, cx),
            TextInputEvent::Cancelled => cx.emit(SearchPopupEvent::Dismissed),
            TextInputEvent::CompletionAccepted => {}
        })
        .detach();
        // The equalizer of the footer follows the shared spectrum while the popup is
        // drawn; music starting or stopping sets it going.
        crate::spectrum::observe(cx);
        Self {
            input,
            sections: Vec::new(),
            cover_fades: HashMap::new(),
            layout: ListLayout::default(),
            selected: 0,
            summary: SharedString::default(),
            scroll: 0.0,
            viewport: 0.0,
            glow: None,
            related: Vec::new(),
            command_held: false,
            option_held: false,
            // Opened by a click or a command with nothing held: hints from the first key.
            modifiers_released: !window.modifiers().modified(),
            moved: false,
            // It fades in from its first frame on: nothing shows before it is ready.
            presence: Clock::global(cx).tween(0.0, 1.0, Motion::POPUP_SHOW),
            hiding: false,
            height: Cell::new(None),
            command: None,
            glow_shown: Tween::fixed(1.0),
        }
    }

    /// Shows the command palette in place of the results (`Some`), with the popup's
    /// text field as the palette's, or the results again (`None`). The owner decides
    /// when: a `:` typed first turns the popup into the palette.
    pub fn set_command(&mut self, content: Option<PaletteContent>, cx: &mut Context<Self>) {
        if self.command.is_some() != content.is_some() {
            let clock = Clock::global(cx);
            let now = clock.now();
            let target = if content.is_some() { 0.0 } else { 1.0 };
            self.glow_shown = clock.tween_at(now, self.glow_shown.value(now), target, Motion::FADE);
        }
        if self.command != content {
            self.command = content;
            cx.notify();
        }
    }

    /// Whether the command palette is shown in place of the results.
    pub fn in_command_mode(&self) -> bool {
        self.command.is_some()
    }

    /// Fades the popup out. Returns how long that takes in real time: the window can
    /// go once it has passed. A popup that is fading out already keeps fading.
    pub fn hide(&mut self, cx: &mut Context<Self>) -> Duration {
        let clock = Clock::global(cx);
        let (now, scale) = (clock.now(), clock.time_scale());
        if !self.hiding {
            self.hiding = true;
            // From wherever it is: a popup hidden while it appears goes back the short way.
            let from = self.presence.value(now);
            self.presence = clock.tween_at(now, from, 0.0, Motion::POPUP_HIDE);
            cx.notify();
        }
        let left = (1.0 - self.presence.progress(now)) * Motion::POPUP_HIDE.seconds;
        Duration::from_secs_f32(left * scale)
    }

    /// Brings back a popup that is fading out, from where it is.
    pub fn reappear(&mut self, cx: &mut Context<Self>) {
        if self.hiding {
            self.hiding = false;
            let clock = Clock::global(cx);
            let now = clock.now();
            self.presence = clock.tween_at(now, self.presence.value(now), 1.0, Motion::POPUP_SHOW);
            cx.notify();
        }
    }

    /// Whether the popup is fading out.
    pub fn is_hiding(&self) -> bool {
        self.hiding
    }

    /// Sets the keys the footer lists while Command is held, for the selected result:
    /// what each shows of it in the main window and whether it has that.
    pub fn set_related(&mut self, related: Vec<RelatedHint>, cx: &mut Context<Self>) {
        if self.related != related {
            self.related = related;
            cx.notify();
        }
    }

    /// The text field, for setting the query or focusing it.
    pub fn input(&self) -> &Entity<TextInput> {
        &self.input
    }

    /// Shows new results and selects the first. `summary` is the note at the right
    /// of the field, such as `597 matches`.
    pub fn set_results(
        &mut self,
        sections: Vec<SearchSection>,
        summary: impl Into<SharedString>,
        cx: &mut Context<Self>,
    ) {
        // A new query: whatever was chosen for the old one means nothing now.
        self.moved = false;
        self.update_results(sections, summary, cx);
        self.selected = 0;
        self.scroll = 0.0;
    }

    /// Shows the results of the same query again: covers that arrived, sections that
    /// came late, a ranking that changed. The selection stays on the result the user
    /// moved it to, as long as that is still there; otherwise it is on the first row,
    /// the best match of the results as they are now.
    pub fn update_results(
        &mut self,
        mut sections: Vec<SearchSection>,
        summary: impl Into<SharedString>,
        cx: &mut Context<Self>,
    ) {
        let now = Clock::global(cx).now();
        let mut cover_fades = HashMap::new();
        for row in sections.iter_mut().flat_map(|section| &mut section.rows) {
            ImageStore::track_option(cx, row.cover.as_ref());
            if let Some(picture) = &row.artist_picture {
                ImageStore::track(cx, &picture.image);
            }
            let flat = self.flat_of(row.id);
            let before = flat.and_then(|flat| self.row(flat));
            let visible = flat
                .and_then(|flat| self.layout.row_span(flat))
                .is_some_and(|(top, bottom)| top < self.scroll + self.viewport && bottom > self.scroll);
            if let Some(picture) = &mut row.artist_picture {
                picture.fade_from = picture_fade(before.and_then(|row| row.artist_picture.as_ref()), picture, visible);
            }
            if cover_is_late(before, row, visible) {
                cover_fades.insert(row.id, now);
            } else if let Some(&from) = self.cover_fades.get(&row.id)
                && row.cover.is_some()
                && now.since(from) < Motion::COVER.seconds
            {
                cover_fades.insert(row.id, from);
            }
        }
        self.cover_fades = cover_fades;
        let stacked: Vec<Vec<bool>> =
            sections.iter().map(|section| section.rows.iter().map(|row| row.stacked).collect()).collect();
        let selected_id = self.selected_id();
        self.layout = ListLayout::new(&stacked);
        self.sections = sections;
        self.summary = summary.into();
        let ids: Vec<u64> = self.sections.iter().flat_map(|section| section.rows.iter().map(|row| row.id)).collect();
        let (selected, moved) = selection_after_refresh(selected_id.filter(|_| self.moved), &ids);
        if selected != self.selected || !moved {
            self.scroll = if moved { self.layout.scroll_to_reveal(selected, self.scroll, self.viewport) } else { 0.0 };
        }
        self.selected = selected;
        self.moved = moved;
        cx.notify();
    }

    /// The selected result, counted across all sections.
    pub fn selected(&self) -> usize {
        self.selected
    }

    /// The height the popup needs to show all its results, for sizing its window.
    pub fn content_height(&self) -> f32 {
        match &self.command {
            Some(content) => command_palette::height(content.items.len(), content.hint.is_some()),
            None => FIELD + self.layout.height + FOOTER,
        }
    }

    fn row(&self, flat: usize) -> Option<&SearchRow> {
        self.sections.iter().flat_map(|section| section.rows.iter()).nth(flat)
    }

    fn flat_of(&self, id: u64) -> Option<usize> {
        self.sections.iter().flat_map(|section| section.rows.iter()).position(|row| row.id == id)
    }

    fn select(&mut self, flat: usize, cx: &mut Context<Self>) {
        if self.layout.rows == 0 {
            return;
        }
        let flat = flat.min(self.layout.rows - 1);
        // The user chose this row: it stays chosen while the results of the query change.
        self.moved = true;
        if flat != self.selected {
            self.selected = flat;
            self.scroll = self.layout.scroll_to_reveal(flat, self.scroll, self.viewport);
            if let Some(row) = self.row(flat) {
                cx.emit(SearchPopupEvent::SelectionChanged(row.id));
            }
            cx.notify();
        }
    }

    /// Chooses the result in row `flat`, counted across the sections from the top
    /// ([`SearchPopupEvent::Activated`]); nothing when there is no such row.
    pub fn choose_at(&mut self, flat: usize, choice: SearchChoice, cx: &mut Context<Self>) {
        if flat < self.layout.rows {
            self.select(flat, cx);
            self.choose(choice, cx);
        }
    }

    /// Chooses the selected result ([`SearchPopupEvent::Activated`]).
    pub fn choose(&mut self, choice: SearchChoice, cx: &mut Context<Self>) {
        if let Some(row) = self.row(self.selected) {
            cx.emit(SearchPopupEvent::Activated { id: row.id, choice });
        }
    }

    /// Asks for the popup to close ([`SearchPopupEvent::Dismissed`]).
    pub fn dismiss(&mut self, cx: &mut Context<Self>) {
        cx.emit(SearchPopupEvent::Dismissed);
    }

    /// Selects the next result; the selection wraps around, as in a launcher.
    pub fn select_next(&mut self, cx: &mut Context<Self>) {
        let next = if self.selected + 1 >= self.layout.rows { 0 } else { self.selected + 1 };
        self.select(next, cx);
    }

    /// Selects the previous result, wrapping around.
    pub fn select_previous(&mut self, cx: &mut Context<Self>) {
        let previous = if self.selected == 0 { self.layout.rows.saturating_sub(1) } else { self.selected - 1 };
        self.select(previous, cx);
    }

    /// The id of the selected result, if there is one.
    pub fn selected_id(&self) -> Option<u64> {
        self.row(self.selected).map(|row| row.id)
    }

    fn on_select_next(&mut self, _: &SelectNext, _: &mut Window, cx: &mut Context<Self>) {
        self.select_next(cx);
    }

    fn on_select_previous(&mut self, _: &SelectPrevious, _: &mut Window, cx: &mut Context<Self>) {
        self.select_previous(cx);
    }

    fn on_enqueue(&mut self, _: &Enqueue, _: &mut Window, cx: &mut Context<Self>) {
        self.choose(SearchChoice::Enqueue, cx);
    }

    fn on_scroll(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let _work = crate::debug::ui_work(cx, "input: search popup scroll");
        let delta = match event.delta {
            ScrollDelta::Pixels(delta) => f32::from(delta.y),
            ScrollDelta::Lines(delta) => delta.y * ROW,
        };
        let scroll = (self.scroll - delta).clamp(0.0, (self.layout.height - self.viewport).max(0.0));
        if scroll != self.scroll {
            self.scroll = scroll;
            cx.notify();
        }
    }

    /// The list of results for the given bounds; only entries inside them are built.
    fn build_list(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let frame = Frame::begin(window, cx);
        let palette = frame.palette;
        // A row's grey subtitle stands on the baseline of its title.
        let subtitle_shift = theme::baseline_shift(window, &frame.font, ROW_TITLE, ROW_SUBTITLE);
        let (width, height) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
        self.viewport = height;
        self.scroll = self.scroll.clamp(0.0, (self.layout.height - height).max(0.0));
        let scroll = self.scroll;
        let row_width = width - 2.0 * LIST_PAD_X;

        let mut content: Vec<AnyElement> = Vec::new();
        for (entry, top, entry_height) in &self.layout.entries {
            let top = *top - scroll;
            if top > height || top + entry_height < 0.0 {
                continue;
            }
            match *entry {
                Entry::Heading { section } => {
                    let section = &self.sections[section];
                    content.push(
                        div()
                            .absolute()
                            .left(px(LIST_PAD_X))
                            .top(px(top))
                            .w(px(row_width))
                            .h(px(HEADING))
                            .flex()
                            .items_end()
                            .justify_between()
                            .px(px(12.0))
                            .pb(px(5.0))
                            .text_size(px(11.0))
                            .line_height(px(15.0))
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(palette.text_3)
                                    .child(SharedString::from(section.title.to_uppercase())),
                            )
                            .child(
                                div().font_features(tabular()).text_color(palette.text_4).child(section.count.clone()),
                            )
                            .into_any_element(),
                    );
                }
                Entry::Row { section, row, flat } => {
                    let data = &self.sections[section].rows[row];
                    let id = data.id;
                    let selected = flat == self.selected;
                    let corner = if data.round { RESULT_IMAGE_SIDE / 2.0 } else { radius::COVER_TINY };
                    let side = px(RESULT_IMAGE_SIDE);
                    let mut cover = div()
                        .relative()
                        .size(side)
                        .flex_none()
                        .rounded(px(corner))
                        .bg(placeholder(data.colors.primary));
                    let picture = data.artist_picture.as_ref();
                    let opacity = picture
                        .and_then(|picture| picture.fade_from)
                        .map_or(1.0, |from| Motion::COVER.easing.apply(frame.now.since(from) / Motion::COVER.seconds));
                    if (picture.is_none() || opacity < 1.0)
                        && let Some(image) = &data.cover
                    {
                        let shown = self.cover_fades.get(&id).map_or(1.0, |&from| {
                            Motion::COVER.easing.apply(frame.now.since(from) / Motion::COVER.seconds)
                        });
                        if shown < 1.0 {
                            crate::debug::animate(window, cx, "popup cover");
                        }
                        cover = cover.child(
                            img(image.clone())
                                .size(side)
                                .rounded(px(corner))
                                .object_fit(ObjectFit::Cover)
                                .opacity(shown),
                        );
                    }
                    if let Some(picture) = picture {
                        cover = cover.child(
                            img(picture.image.clone())
                                .absolute()
                                .top_0()
                                .left_0()
                                .size(side)
                                .rounded(px(corner))
                                .object_fit(ObjectFit::Cover)
                                .opacity(opacity),
                        );
                        if opacity < 1.0 {
                            crate::debug::animate(window, cx, "popup artist picture");
                        }
                    }
                    let (title_text, subtitle_text) =
                        if data.stacked { (STACKED_TITLE, STACKED_SUBTITLE) } else { (ROW_TITLE, ROW_SUBTITLE) };
                    let title = div()
                        .min_w_0()
                        .truncate()
                        .text_size(px(title_text.size))
                        .line_height(px(title_text.line))
                        .text_color(if selected { palette.text } else { palette.text_2 })
                        .child(highlighted(data.title.clone(), &data.matches, palette.text));
                    let subtitle = div()
                        .truncate()
                        .text_size(px(subtitle_text.size))
                        .line_height(px(subtitle_text.line))
                        .text_color(palette.text_3)
                        .child(data.subtitle.clone());
                    let main = if data.stacked {
                        div().flex_1().min_w_0().child(title).child(subtitle)
                    } else {
                        // Centred, then the subtitle moved onto the title's baseline:
                        // `items_baseline` would line up the bottoms of the two lines.
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(10.0))
                            .child(title.flex_shrink_1())
                            .child(subtitle.flex_shrink_1().min_w(px(40.0)).relative().top(px(subtitle_shift)))
                    };
                    let meta = match &data.meta {
                        SearchMeta::None => None,
                        SearchMeta::Text(label) => Some(
                            div()
                                .flex_none()
                                .text_size(px(text::SMALL.size))
                                .font_features(tabular())
                                .text_color(palette.text_3)
                                .child(label.clone())
                                .into_any_element(),
                        ),
                        SearchMeta::Timestamp(label) => Some(
                            div()
                                .h(px(22.0))
                                .pl(px(7.0))
                                .pr(px(8.0))
                                .flex()
                                .flex_none()
                                .items_center()
                                .gap(px(4.0))
                                .rounded_full()
                                .bg(palette.accent_wash(0.16))
                                .text_size(px(11.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .font_features(tabular())
                                .text_color(palette.accent_soft)
                                .child(icon(Icon::Play, 9.0, palette.accent_soft))
                                .child(label.clone())
                                .into_any_element(),
                        ),
                    };
                    let hover = palette.white(0.06);
                    content.push(
                        div()
                            .id(("result", flat))
                            .absolute()
                            .left(px(LIST_PAD_X))
                            .top(px(top))
                            .w(px(row_width))
                            .h(px(*entry_height))
                            .flex()
                            .items_center()
                            .gap(px(12.0))
                            .px(px(12.0))
                            .rounded(px(11.0))
                            .cursor_pointer()
                            .when(selected, |row| row.bg(palette.white(0.12)))
                            .when(!selected, |row| row.hover(move |style| style.bg(hover)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                // The results may have changed since this frame.
                                if let Some(flat) = this.flat_of(id) {
                                    this.select(flat, cx);
                                    this.choose(SearchChoice::Play, cx);
                                }
                            }))
                            .child(cover)
                            .child(main)
                            .children(meta)
                            // While Option is held, the first nine rows show the digit that
                            // picks them, in place of the Return of the selected one.
                            .map(|row| match (self.option_held, quick_pick_digit(flat)) {
                                (true, Some(digit)) => row.child(Kbd::new(digit)),
                                (true, None) => row,
                                (false, _) if selected => row.child(Kbd::icon(Icon::Enter)),
                                (false, _) => row,
                            })
                            .into_any_element(),
                    );
                }
            }
        }

        div().w(px(width)).h(px(height)).relative().children(content).into_any_element()
    }
}

impl Render for SearchPopup {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let frame = Frame::begin(window, cx);
        let palette = frame.palette;
        let entity: Entity<Self> = cx.entity();
        let surface = Rgba { a: 1.0, ..palette.overlay };
        let selected = self.row(self.selected);
        let action = selected.map_or_else(|| SharedString::from("Play"), |row| row.action.clone());
        // A lyric line plays its track from the start; with Command, from the line.
        let from_line = selected.is_some_and(|row| matches!(row.meta, SearchMeta::Timestamp(_)));

        // A breath of the selected cover's colours behind the field: its two
        // colours side by side, fading out downwards. They follow the selection a
        // moment late, so that running through the results does not flash them.
        let wanted = selected.map(|row| row.colors);
        // While a command is typed the glow keeps its colours as it fades out.
        let glow_shown = self.glow_shown.value(frame.now);
        if !self.glow_shown.done(frame.now) {
            crate::debug::animate(window, cx, "popup glow fade");
        }
        if let Some(colors) = wanted.filter(|_| self.command.is_none()) {
            let clock = Clock::global(cx);
            match &mut self.glow {
                Some(glow) => glow.head_for(colors, clock, frame.now),
                None => self.glow = Some(CoverGlide::new(colors)),
            }
        }
        let glow_colors = self.glow.filter(|_| wanted.is_some()).map(|glow| {
            if glow.moving(frame.now) {
                crate::debug::animate(window, cx, "popup glow");
            }
            glow.at(frame.now)
        });
        let glow = glow_colors.filter(|_| glow_shown > 0.0).map(|colors| {
            let colors = PanelColors::of(colors);
            div()
                .opacity(glow_shown)
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .h(px(150.0))
                .rounded_t(px(radius::BAR))
                .bg(linear_gradient(
                    90.0,
                    linear_color_stop(Rgba { a: 0.34, ..colors.start }, 0.1),
                    linear_color_stop(Rgba { a: 0.28, ..colors.end }, 0.9),
                ))
                .child(div().size_full().bg(linear_gradient(
                    180.0,
                    linear_color_stop(Rgba { a: 0.0, ..surface }, 0.0),
                    linear_color_stop(surface, 1.0),
                )))
        });

        let equalizer = footer_equalizer(window, cx);
        let accent = palette.accent;
        let dim = palette.text_4;
        let command = self.command.clone();
        let command_mode = command.is_some();
        let hints = if self.command_held {
            command_hints(&self.related, from_line)
        } else if self.option_held {
            option_hints()
        } else {
            usual_hints(action, from_line)
        };

        div()
            .id("search-popup")
            .key_context(KEY_CONTEXT)
            .on_action(cx.listener(Self::on_select_next))
            .on_action(cx.listener(Self::on_select_previous))
            .on_action(cx.listener(Self::on_enqueue))
            .on_modifiers_changed(cx.listener(|this, event: &gpui::ModifiersChangedEvent, _, cx| {
                if !event.modifiers.modified() {
                    this.modifiers_released = true;
                }
                if !this.modifiers_released {
                    return;
                }
                let held = command_held(&event.modifiers);
                let option = event.modifiers.alt && !held && !event.modifiers.control;
                if held != this.command_held || option != this.option_held {
                    this.command_held = held;
                    this.option_held = option;
                    cx.notify();
                }
            }))
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .rounded(px(radius::BAR))
            .bg(surface)
            .border_1()
            .border_color(palette.white(0.14))
            .overflow_hidden()
            .font_family(frame.font.clone())
            .text_color(palette.text)
            .text_size(px(text::BODY.size))
            .line_height(px(text::BODY.line))
            .children(glow)
            .when_some(command, |popup, content| {
                let picked = cx.entity();
                popup.child(CommandPalette::new(self.input.clone(), content).equalizer(equalizer).on_pick(
                    move |index, _, cx| picked.update(cx, |_, cx| cx.emit(SearchPopupEvent::CommandPicked(index))),
                ))
            })
            .when(!command_mode, |popup| {
                popup
                    .child(
                        div()
                            .h(px(FIELD))
                            .flex_none()
                            .relative()
                            .flex()
                            .items_center()
                            .gap(px(14.0))
                            .px(px(22.0))
                            .border_b_1()
                            .border_color(palette.white(0.09))
                            .child(icon(Icon::Search, 20.0, palette.text_3))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(px(23.0))
                                    .line_height(px(30.0))
                                    .child(self.input.clone()),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .text_size(px(text::SMALL.size))
                                    .font_features(tabular())
                                    .text_color(palette.text_3)
                                    .child(self.summary.clone()),
                            ),
                    )
                    .child(
                        div()
                            .id("search-results")
                            .flex_1()
                            .min_h_0()
                            .relative()
                            .overflow_hidden()
                            .on_scroll(cx.listener(Self::on_scroll))
                            .child(sized(move |bounds, window, cx| {
                                entity.update(cx, |this, cx| this.build_list(bounds, window, cx))
                            })),
                    )
                    .child(
                        div()
                            .h(px(FOOTER))
                            .flex_none()
                            .relative()
                            .flex()
                            .items_center()
                            .gap(px(18.0))
                            .px(px(18.0))
                            .border_t_1()
                            .border_color(palette.white(0.09))
                            .bg(palette.black(0.18))
                            // `overflow_hidden` clips to a rectangle, not to the popup's
                            // rounded corners: the footer rounds its own, inside the border.
                            .rounded_b(px(radius::BAR - 1.0))
                            .text_size(px(text::SMALL.size))
                            .text_color(palette.text_3)
                            .child(sized(move |bounds, window, _| {
                                footer_row(f32::from(bounds.size.width), &hints, equalizer, accent, dim, window)
                            })),
                    )
            })
    }
}

/// A key cap of a footer hint.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum HintKey {
    Icon(Icon),
    Text(SharedString),
}

impl HintKey {
    pub(crate) fn kbd(self) -> Kbd {
        match self {
            HintKey::Icon(glyph) => Kbd::icon(glyph),
            HintKey::Text(label) => Kbd::new(label),
        }
    }
}

/// A hint of the footer: its keys and what they do, with its rank: the lower, the
/// longer it stays when the footer is short of room. A rank of 0 always stays.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct FooterHint {
    rank: u8,
    keys: Vec<HintKey>,
    label: SharedString,
    /// Whether it is dimmed, for a key that does nothing for the selected result.
    dimmed: bool,
    /// More keys that do the same, shown after `keys` only while there is room for
    /// them, with their own rank ([`FooterHint::or`]).
    more: Option<(u8, Vec<HintKey>)>,
}

impl FooterHint {
    pub(crate) fn new(rank: u8, keys: Vec<HintKey>, label: impl Into<SharedString>) -> Self {
        Self { rank, keys, label: label.into(), dimmed: false, more: None }
    }

    /// Adds `keys` that do the same, shown after the hint's own keys while the footer
    /// has room for them at `rank` (a rank above the hint's: they go before it does).
    pub(crate) fn or(mut self, rank: u8, keys: Vec<HintKey>) -> Self {
        self.more = Some((rank.max(self.rank.saturating_add(1)), keys));
        self
    }
}

/// A key with Control on one key cap, as the palette's rows name such keys: `⌃J` on
/// macOS, `Ctrl+J` elsewhere.
pub(crate) fn control_cap(key: &str) -> HintKey {
    HintKey::Text(if cfg!(target_os = "macos") { format!("⌃{key}") } else { format!("Ctrl+{key}") }.into())
}

/// The hints of the footer in the order shown, and the rank of the app's name.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct FooterHints {
    pub(crate) hints: Vec<FooterHint>,
    pub(crate) name_rank: u8,
}

/// The name of the platform's shortcut modifier on a key cap.
fn command_cap() -> HintKey {
    HintKey::Text(if cfg!(target_os = "macos") { "⌘" } else { "ctrl" }.into())
}

/// The modifier that plays a lyric line from the line with Return: Command on macOS;
/// elsewhere Control with Return plays next, so it is Alt (`<A-Enter>`, bound on every
/// platform).
fn from_line_cap() -> HintKey {
    HintKey::Text(if cfg!(target_os = "macos") { "⌘" } else { "alt" }.into())
}

/// The usual hints: what Return does with the selected result, the queue, the main
/// window, closing and selecting.
fn usual_hints(action: SharedString, from_line: bool) -> FooterHints {
    let mut hints = vec![FooterHint::new(0, vec![HintKey::Icon(Icon::Enter)], action)];
    if from_line {
        hints.push(FooterHint::new(1, vec![from_line_cap(), HintKey::Icon(Icon::Enter)], "From the line"));
    }
    hints.extend([
        FooterHint::new(2, vec![HintKey::Icon(Icon::Shift), HintKey::Icon(Icon::Enter)], "Add to queue"),
        FooterHint::new(3, vec![command_cap(), HintKey::Text("O".into())], "Open in honeyamp"),
        // Control with J and K select too, shown while there is room; short of room,
        // Close goes first (Esc closing the popup goes without saying), then they do.
        FooterHint::new(6, vec![HintKey::Icon(Icon::ArrowUp), HintKey::Icon(Icon::ArrowDown)], "Select")
            .or(7, vec![control_cap("J"), control_cap("K")]),
        FooterHint::new(8, vec![HintKey::Text("esc".into())], "Close"),
    ]);
    FooterHints { hints, name_rank: 5 }
}

/// The hints while Command is held: the keys with Command, those that show what the
/// selected result belongs to first. The name of the app gives way first, the hints
/// with Return and O next; what the result lacks stays in its place, dimmed, so that
/// the keys do not move as the selection does.
fn command_hints(related: &[RelatedHint], from_line: bool) -> FooterHints {
    let mut hints = Vec::new();
    // Only where the key is Command with Return; elsewhere it is not a Control key.
    if from_line && cfg!(target_os = "macos") {
        hints.push(FooterHint::new(5, vec![command_cap(), HintKey::Icon(Icon::Enter)], "From the line"));
    }
    for (index, hint) in related.iter().enumerate() {
        let keys = hint.keys.iter().cloned().map(HintKey::Text).collect();
        let rank = u8::try_from(index).unwrap_or(u8::MAX).saturating_add(1);
        hints.push(FooterHint { dimmed: !hint.available, ..FooterHint::new(rank, keys, hint.label.clone()) });
    }
    hints.push(FooterHint::new(6, vec![command_cap(), HintKey::Text("O".into())], "Open"));
    FooterHints { hints, name_rank: 7 }
}

/// The hints while Option is held: a digit picks the row it stands at, with Shift it
/// adds that row to the queue.
fn option_hints() -> FooterHints {
    let option = HintKey::Text(if cfg!(target_os = "macos") { "⌥" } else { "alt" }.into());
    let digits = HintKey::Text(format!("1–{QUICK_PICKS}").into());
    FooterHints {
        hints: vec![
            FooterHint::new(0, vec![option.clone(), digits.clone()], "Pick that row"),
            FooterHint::new(1, vec![option, HintKey::Icon(Icon::Shift), digits], "Add it to the queue"),
        ],
        name_rank: 2,
    }
}

/// What of the footer fits: which hints, which of them with their more keys, and
/// whether the name does.
#[derive(Clone, Debug, PartialEq)]
struct Fitted {
    shown: Vec<bool>,
    more: Vec<bool>,
    name: bool,
}

/// Which hints of these widths (and ranks) fit in `width` with the equalizer, taken by
/// rank (a rank of 0 always); which of those have room for their more keys as well
/// (`more`: the hint's index, the rank of its more keys and their width); and whether
/// the name of `name_width` does too at `name_rank`.
fn fit(hints: &[(u8, f32)], more: &[(usize, u8, f32)], name: (u8, f32), width: f32) -> Fitted {
    enum Item {
        Hint(usize),
        More(usize),
        Name,
    }
    let mut used = EQUALIZER_WIDTH;
    let mut fitted = Fitted { shown: vec![false; hints.len()], more: vec![false; hints.len()], name: false };
    let mut ranks: Vec<(u8, Item)> =
        hints.iter().enumerate().map(|(index, (rank, _))| (*rank, Item::Hint(index))).collect();
    ranks.extend(more.iter().enumerate().map(|(index, (_, rank, _))| (*rank, Item::More(index))));
    ranks.push((name.0, Item::Name));
    // A stable sort: of equal ranks, the one shown first is taken first.
    ranks.sort_by_key(|(rank, _)| *rank);
    for (_, item) in ranks {
        match item {
            Item::Hint(index) => {
                let (rank, hint_width) = hints[index];
                if used + HINT_GAP + hint_width <= width || rank == 0 {
                    used += HINT_GAP + hint_width;
                    fitted.shown[index] = true;
                }
            }
            // More keys go inside their hint, so without a gap of their own.
            Item::More(index) => {
                let (hint, _, keys_width) = more[index];
                if fitted.shown.get(hint).copied().unwrap_or(false) && used + keys_width <= width {
                    used += keys_width;
                    fitted.more[hint] = true;
                }
            }
            Item::Name => {
                if used + name.1 <= width {
                    used += name.1;
                    fitted.name = true;
                }
            }
        }
    }
    fitted
}

/// Space between the hints of the footer, and between a hint's keys and its label.
const HINT_GAP: f32 = 18.0;
const HINT_INNER_GAP: f32 = 6.0;
/// The equalizer's bars: their width, the room between them, and their full height,
/// the cap height of the footer's text, so that the bars stand as tall as the letters
/// of the name beside them. Wide enough to read as bars at that size, with round ends.
const EQUALIZER_BAR: f32 = 2.6;
const EQUALIZER_BAR_GAP: f32 = 1.5;
const EQUALIZER_HEIGHT: f32 = 9.0;
/// The equalizer's width, and the space between it and the name beside it.
const EQUALIZER_WIDTH: f32 = EQUALIZER_BARS as f32 * EQUALIZER_BAR + (EQUALIZER_BARS - 1) as f32 * EQUALIZER_BAR_GAP;
const EQUALIZER_GAP: f32 = 7.0;

/// The footer's content `width` wide: the equalizer with the name of the app at the
/// left, the key hints at the right. What does not fit is left out by rank (the
/// usual hints: the arrows, then the name, then the others; the action of Return
/// always stays). Nothing ever overlaps.
pub(crate) fn footer_row(
    width: f32,
    hints: &FooterHints,
    equalizer: [f32; EQUALIZER_BARS],
    accent: Rgba,
    dim: Rgba,
    window: &mut Window,
) -> AnyElement {
    const NAME: &str = "honeyamp";

    let style = window.text_style();
    let measure = |text: &str, size: f32| {
        let run = style.to_run(text.len());
        let line = window.text_system().shape_line(SharedString::from(text.to_string()), px(size), &[run], None);
        f32::from(line.width).ceil() + 1.0
    };
    // A cap is at least 20 wide: an icon of 11 or a label of 11 with 5 on each side.
    let cap = |key: &HintKey| match key {
        HintKey::Icon(_) => 21.0,
        HintKey::Text(label) => (measure(label, 11.0) + 10.0).max(20.0),
    };
    let keys_width = |keys: &[HintKey]| -> f32 { keys.iter().map(|key| cap(key) + HINT_INNER_GAP).sum() };
    let measured: Vec<(u8, f32)> = hints
        .hints
        .iter()
        .map(|hint| (hint.rank, keys_width(&hint.keys) + measure(&hint.label, text::SMALL.size)))
        .collect();
    let more: Vec<(usize, u8, f32)> = hints
        .hints
        .iter()
        .enumerate()
        .filter_map(|(index, hint)| hint.more.as_ref().map(|(rank, keys)| (index, *rank, keys_width(keys))))
        .collect();
    let name_width = measure(NAME, text::SMALL.size) + EQUALIZER_GAP;
    let fitted = fit(&measured, &more, (hints.name_rank, name_width), width);
    let with_name = fitted.name;

    // A quiet bar is a round dot, never shorter than it is wide.
    let bars = equalizer.map(|share| {
        div()
            .w(px(EQUALIZER_BAR))
            .h(px((share * EQUALIZER_HEIGHT).max(EQUALIZER_BAR)))
            .flex_none()
            .rounded(px(EQUALIZER_BAR / 2.0))
            .bg(accent)
    });
    let left = div()
        .flex()
        .flex_1()
        .min_w_0()
        .overflow_hidden()
        .items_center()
        .gap(px(EQUALIZER_GAP))
        .child(
            div()
                .w(px(EQUALIZER_WIDTH))
                .h(px(EQUALIZER_HEIGHT))
                .flex()
                .flex_none()
                .items_end()
                .gap(px(EQUALIZER_BAR_GAP))
                .children(bars),
        )
        .when(with_name, |left| left.child(div().flex_none().child(NAME)));
    let shown = hints.hints.iter().zip(fitted.shown).zip(fitted.more).filter(|((_, shown), _)| *shown);
    let hints = shown.map(|((hint, _), with_more)| {
        let more = hint.more.as_ref().filter(|_| with_more).map(|(_, keys)| keys.clone()).unwrap_or_default();
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(HINT_INNER_GAP))
            .when(hint.dimmed, |hint| hint.text_color(dim))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(HINT_INNER_GAP))
                    .when(hint.dimmed, |keys| keys.opacity(0.4))
                    .children(hint.keys.iter().cloned().chain(more).map(HintKey::kbd)),
            )
            .child(hint.label.clone())
    });
    div()
        .w(px(width))
        .h_full()
        .flex()
        .items_center()
        .gap(px(HINT_GAP))
        .overflow_hidden()
        .child(left)
        .children(hints)
        .into_any_element()
}

// ---- the window ------------------------------------------------------------------

/// The size of the popup, in logical pixels: its width, and the most height its
/// results may take.
pub const POPUP_SIZE: (f32, f32) = (720.0, 480.0);
/// The popup's drop shadow: how far down it falls, its blur, how far its shape is
/// inset from the popup's edges, and its opacity.
///
/// GPUI's blur radius is the standard deviation of the Gaussian, not the CSS blur
/// (twice that): the shadow fades over three blur radii past its shape.
const SHADOW_Y: f32 = 20.0;
const SHADOW_BLUR: f32 = 26.0;
const SHADOW_INSET: f32 = 6.0;
const SHADOW_ALPHA: f32 = 0.5;
/// How far past the popup's edges the shadow still shows: at two and a half blur
/// radii past its shape it is below one 255th.
const SHADOW_REACH: f32 = 2.5 * SHADOW_BLUR - SHADOW_INSET;
/// Transparent room around the popup inside its window, for all of its shadow: left
/// and right, above, and below (the shadow falls downwards). Cut short by the window's
/// edges, a soft shadow ends in a visible rectangle with square corners.
const MARGIN_X: f32 = SHADOW_REACH;
const MARGIN_TOP: f32 = SHADOW_REACH - SHADOW_Y;
const MARGIN_BOTTOM: f32 = SHADOW_REACH + SHADOW_Y;
/// Where the popup's top edge sits, as a share of the screen's height.
const SCREEN_POSITION: f32 = 0.2;

/// The size of the popup's window, shadow room included.
fn window_size() -> gpui::Size<Pixels> {
    gpui::size(px(POPUP_SIZE.0 + 2.0 * MARGIN_X), px(POPUP_SIZE.1 + MARGIN_TOP + MARGIN_BOTTOM))
}

/// Where the popup's window goes on a screen with these usable bounds: centred, with
/// the popup's top a fifth of the way down.
fn window_bounds_on(screen: Bounds<Pixels>) -> Bounds<Pixels> {
    let size = window_size();
    let x = screen.origin.x + (screen.size.width - size.width) / 2.0;
    let y = screen.origin.y + screen.size.height * SCREEN_POSITION - px(MARGIN_TOP);
    Bounds { origin: gpui::point(x, y.max(screen.origin.y)), size }
}

/// Window options for the popup in a window of `kind`, on the main screen.
fn window_options(kind: gpui::WindowKind, app_id: &str, cx: &App) -> gpui::WindowOptions {
    let display = cx.primary_display();
    let bounds = match &display {
        Some(display) => window_bounds_on(display.visible_bounds()),
        None => Bounds { origin: gpui::point(px(0.0), px(0.0)), size: window_size() },
    };
    gpui::WindowOptions {
        window_bounds: Some(gpui::WindowBounds::Windowed(bounds)),
        // No title bar: on macOS that also leaves out the window buttons.
        titlebar: None,
        focus: true,
        // macOS: GPUI orders a window in as it creates it, before its first frame and
        // as a titled window with the system's frame and shadow, which the app takes
        // away only afterwards. Shown that way, the popup flashed for a frame. It opens
        // hidden instead and is shown by activating it once ready
        // (`Window::activate_window`), which draws its first frame as it orders it in.
        // Windows: the same, so that the frame the app takes away is never seen. On
        // Linux the window shows with its first frame anyway.
        show: cfg!(target_os = "linux"),
        kind,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        display_id: display.map(|display| display.id()),
        window_background: gpui::WindowBackgroundAppearance::Transparent,
        app_id: Some(app_id.to_string()),
        window_decorations: Some(gpui::WindowDecorations::Client),
        ..Default::default()
    }
}

/// The ways to open the popup's window on this platform, best first, each with a name
/// for messages. Try them in order until one opens, and activate the window that did
/// (`Window::activate_window`): on macOS and Windows it opens hidden, to show with its
/// first frame.
///
/// - macOS: a non-activating panel ([`gpui::WindowKind::PopUp`]) that floats over
///   other applications without bringing the rest of the application forward.
/// - Windows: the same kind of window, which is a topmost tool window there: out of the
///   taskbar and the window switcher; an undecorated window if it cannot open.
/// - Wayland: a layer-shell overlay with the keyboard to itself, as launchers are;
///   where the compositor has no layer shell (GNOME), an undecorated window.
/// - X11 and elsewhere: an undecorated window. (A pop-up there is a window that the
///   window manager never gives the keyboard.)
pub fn window_candidates(app_id: &str, gnome_overlay: bool, cx: &App) -> Vec<(&'static str, gpui::WindowOptions)> {
    let mut candidates = Vec::new();
    if cfg!(any(target_os = "macos", target_os = "windows")) {
        candidates.push(("pop-up panel", window_options(gpui::WindowKind::PopUp, app_id, cx)));
        if cfg!(target_os = "macos") {
            return candidates;
        }
    }
    #[cfg(target_os = "linux")]
    if cx.compositor_name() == "Wayland" {
        use gpui::layer_shell::{Anchor, KeyboardInteractivity, Layer, LayerShellOptions};
        // Anchored to the top edge only, the surface is centred horizontally; the
        // margin puts it a fifth of the way down the screen.
        let top = cx
            .primary_display()
            .map_or(px(120.0), |display| display.visible_bounds().size.height * SCREEN_POSITION - px(MARGIN_TOP));
        let layer = gpui::WindowKind::LayerShell(LayerShellOptions {
            namespace: format!("{app_id}.search"),
            layer: Layer::Overlay,
            anchor: Anchor::TOP,
            margin: Some((top.max(px(0.0)), px(0.0), px(0.0), px(0.0))),
            keyboard_interactivity: KeyboardInteractivity::Exclusive,
            ..Default::default()
        });
        candidates.push(("layer-shell overlay", window_options(layer, app_id, cx)));
    }
    let toplevel = || window_options(gpui::WindowKind::Normal, app_id, cx);
    if gnome_overlay {
        let mut options = toplevel();
        // Mutter paints black behind fullscreen surfaces; maximized ones can show the desktop.
        options.window_bounds = options.window_bounds.map(|bounds| gpui::WindowBounds::Maximized(bounds.get_bounds()));
        candidates.push(("GNOME maximized overlay", options));
    }
    candidates.push(("undecorated window", toplevel()));
    candidates
}

/// Finishes the popup's window once it is open: names it, and on macOS hides the
/// remains of the system title bar, window buttons included.
pub fn prepare_window(window: &mut Window) {
    window.set_window_title("honeyamp search");
    #[cfg(target_os = "macos")]
    window.set_native_titlebar_visibility(false);
}

/// How far below its place the popup starts as it fades in (and ends as it fades
/// out), in logical pixels: it rises into place. Reduced motion leaves only the fade.
pub(crate) const POPUP_RISE: f32 = 6.0;

/// The popup's drop shadow, also under the command palette and the About card of the
/// main window.
pub fn popup_shadow() -> Vec<gpui::BoxShadow> {
    theme::drop_shadow(SHADOW_Y, SHADOW_BLUR, -SHADOW_INSET, SHADOW_ALPHA)
}

/// The root of the popup's window: the popup, as tall as its results need, with its
/// shadow in the transparent room around it. A click in that room dismisses the
/// popup ([`SearchPopupEvent::Dismissed`]), as a click outside the window would.
///
/// The popup fades in as it rises a few pixels into place, and fades out when hidden;
/// its height follows its results smoothly instead of jumping as they change.
pub fn window_content(popup: &Entity<SearchPopup>, gnome_overlay: bool, window: &Window, cx: &App) -> gpui::Div {
    let clock = Clock::global(cx);
    let now = clock.now();
    let viewport_height = f32::from(window.viewport_size().height);
    let top = if gnome_overlay { (viewport_height * SCREEN_POSITION).max(MARGIN_TOP) } else { MARGIN_TOP };
    let mut room = viewport_height - top - MARGIN_BOTTOM;
    if gnome_overlay {
        room = room.min(POPUP_SIZE.1);
    }
    let view = popup.read(cx);
    let wanted = view.content_height().min(room.max(FIELD + FOOTER));
    let mut height = view.height.get().unwrap_or_else(|| Spring::rest(wanted));
    if !view.presence.done(now) && !view.hiding {
        // While it appears it takes the height it needs at once: the window's first
        // frames may still be sized by the compositor, and the popup must not be seen
        // growing into its place.
        height.snap(wanted);
    } else if height.target() != wanted {
        clock.spring_to_at(now, &mut height, wanted, Spring::RING);
    }
    let growing = height.settle(now);
    view.height.set(Some(height));
    let shown = view.presence.value(now).clamp(0.0, 1.0);
    if growing || !view.presence.done(now) {
        crate::debug::animate(window, cx, "popup size");
    }
    let rise = if clock.reduce_motion() { 0.0 } else { (1.0 - shown) * POPUP_RISE };
    let dismissed = popup.clone();
    div()
        .size_full()
        .pt(px(top + rise))
        .px(px(MARGIN_X))
        .when(gnome_overlay, |root| root.flex().flex_col().items_center())
        .on_mouse_down(gpui::MouseButton::Left, move |_, _, cx| dismissed.update(cx, |popup, cx| popup.dismiss(cx)))
        .child(
            div()
                // The popup itself takes its own clicks.
                .occlude()
                .w_full()
                .when(gnome_overlay, |card| card.max_w(px(POPUP_SIZE.0)).flex_none())
                .h(px(height.value(now).round()))
                .opacity(shown)
                .rounded(px(radius::BAR))
                .shadow(popup_shadow())
                .child(popup.clone()),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_sits_in_the_upper_part_of_the_screen() {
        let screen = Bounds { origin: gpui::point(px(0.0), px(25.0)), size: gpui::size(px(1440.0), px(875.0)) };
        let bounds = window_bounds_on(screen);
        assert_eq!(bounds.size, window_size());
        assert_eq!(bounds.origin.x + bounds.size.width / 2.0, px(720.0), "centred");
        assert_eq!(bounds.origin.y + px(MARGIN_TOP), px(25.0 + 875.0 * SCREEN_POSITION), "popup a fifth down");
        // A screen too small for the room above still keeps the window on it.
        let tiny = Bounds { origin: gpui::point(px(0.0), px(0.0)), size: gpui::size(px(800.0), px(100.0)) };
        assert_eq!(window_bounds_on(tiny).origin.y, px(0.0));
    }

    fn related(available: [bool; 4]) -> Vec<RelatedHint> {
        ["Album", "Artist", "Year", "Genre"]
            .iter()
            .zip(available)
            .enumerate()
            .map(|(index, (label, available))| RelatedHint {
                keys: vec!["⌘".into(), (index + 1).to_string().into()],
                label: (*label).into(),
                available,
            })
            .collect()
    }

    #[test]
    fn only_a_cover_that_comes_after_its_row_fades() {
        let row = |cover: bool| SearchRow {
            id: 1,
            cover: cover.then(|| crate::images::render_image(1, 1, vec![0; 4]).expect("one pixel")),
            artist_picture: None,
            colors: CoverColors::single(crate::tint::Rgb::new(40, 40, 40)),
            round: false,
            title: "Title".into(),
            matches: Vec::new(),
            subtitle: "Subtitle".into(),
            stacked: false,
            meta: SearchMeta::None,
            action: "Play".into(),
        };
        // The row stood there bare, the cover comes: it fades.
        assert!(cover_is_late(Some(&row(false)), &row(true), true));
        // The row comes with its cover (in memory, or made ready in time): at once.
        assert!(!cover_is_late(None, &row(true), true));
        // A row that had it, or has none, or is offscreen, has nothing to fade.
        assert!(!cover_is_late(Some(&row(true)), &row(true), true));
        assert!(!cover_is_late(Some(&row(false)), &row(false), true));
        assert!(!cover_is_late(Some(&row(false)), &row(true), false));
    }

    #[test]
    fn a_picture_keeps_its_fade_across_a_republish() {
        let image = || crate::images::render_image(1, 1, vec![0; 4]).expect("one pixel");
        let shown = image();
        let fading = ArtistPicture { image: shown.clone(), fade_from: Some(Time(2.0)) };
        // The picture comes again as cached, with no fade of its own: the fade goes on.
        let republished = ArtistPicture { image: shown.clone(), fade_from: None };
        assert_eq!(picture_fade(Some(&fading), &republished, true), Some(Time(2.0)));
        assert_eq!(picture_fade(Some(&fading), &republished, false), Some(Time(2.0)));
        // One that was in place stays in place, whatever the new value says.
        let settled = ArtistPicture { image: shown.clone(), fade_from: None };
        let again = ArtistPicture { image: shown, fade_from: Some(Time(5.0)) };
        assert_eq!(picture_fade(Some(&settled), &again, true), None);
        // Another image fades as it came, if its row is on screen; offscreen it is in place.
        let fresh = ArtistPicture { image: image(), fade_from: Some(Time(5.0)) };
        assert_eq!(picture_fade(Some(&fading), &fresh, true), Some(Time(5.0)));
        assert_eq!(picture_fade(None, &fresh, true), Some(Time(5.0)));
        assert_eq!(picture_fade(None, &fresh, false), None);
        let cached = ArtistPicture { image: image(), fade_from: None };
        assert_eq!(picture_fade(None, &cached, true), None);
    }

    #[test]
    fn a_refresh_keeps_only_a_row_the_user_chose() {
        // `radioh`, In Rainbows (3) first; `radiohead` puts the artist (1) first. The
        // user had not moved: the first row, the artist, is selected.
        assert_eq!(selection_after_refresh(None, &[1, 3, 4]), (0, false));
        // The user moved to In Rainbows for this query: it stays selected where it went.
        assert_eq!(selection_after_refresh(Some(3), &[1, 3, 4]), (1, true));
        // The row they chose is gone: the first row, and the choice is forgotten.
        assert_eq!(selection_after_refresh(Some(9), &[1, 3, 4]), (0, false));
        // No results at all.
        assert_eq!(selection_after_refresh(Some(3), &[]), (0, false));
    }

    #[test]
    fn option_lists_the_rows_digits() {
        assert_eq!(quick_pick_digit(0).as_deref(), Some("1"));
        assert_eq!(quick_pick_digit(8).as_deref(), Some("9"));
        assert_eq!(quick_pick_digit(9), None, "rows past the ninth have no digit");
        let hints = option_hints();
        assert_eq!(hints.hints.len(), 2);
        assert_eq!(hints.hints[0].rank, 0, "it always stays");
    }

    #[test]
    fn holding_command_lists_what_the_result_belongs_to() {
        // An artist's result: only Command-2 shows something.
        let hints = command_hints(&related([false, true, false, false]), false);
        let labels: Vec<&str> = hints.hints.iter().map(|hint| hint.label.as_ref()).collect();
        assert_eq!(labels, ["Album", "Artist", "Year", "Genre", "Open"]);
        let dimmed: Vec<bool> = hints.hints.iter().map(|hint| hint.dimmed).collect();
        assert_eq!(dimmed, [true, false, true, true, false], "what it lacks stays in place, dimmed");
        assert_eq!(hints.hints[1].keys, [HintKey::Text("⌘".into()), HintKey::Text("2".into())]);
        // A lyric line also plays from the line with Command, on macOS; elsewhere that
        // is Alt with Return, among the usual hints.
        let line = command_hints(&related([true; 4]), true);
        assert_eq!(line.hints[0].label.as_ref() == "From the line", cfg!(target_os = "macos"));
        let usual = usual_hints("Play track".into(), true);
        assert_eq!(usual.hints[1].label.as_ref(), "From the line");
        let modifier = if cfg!(target_os = "macos") { "⌘" } else { "alt" };
        assert_eq!(usual.hints[1].keys[0], HintKey::Text(modifier.into()));
        // Without Command, the usual hints.
        let usual = usual_hints("Play album".into(), false);
        assert!(usual.hints.iter().all(|hint| hint.label.as_ref() != "Album"));
    }

    #[test]
    fn the_footer_never_overlaps() {
        let mut hints = command_hints(&related([true; 4]), true);
        // The hints of macOS, with playing from the line among the Command keys.
        if !cfg!(target_os = "macos") {
            let from_line = FooterHint::new(5, vec![command_cap(), HintKey::Icon(Icon::Enter)], "From the line");
            hints.hints.insert(0, from_line);
        }
        // Every hint 90 wide, the name 70: what fits is taken by rank.
        let sized: Vec<(u8, f32)> = hints.hints.iter().map(|hint| (hint.rank, 90.0)).collect();
        let used = |shown: &[bool], name: bool| {
            EQUALIZER_WIDTH
                + shown.iter().filter(|shown| **shown).count() as f32 * (HINT_GAP + 90.0)
                + if name { 70.0 } else { 0.0 }
        };
        for width in [300.0, 520.0, 684.0, 900.0] {
            let fitted = fit(&sized, &[], (hints.name_rank, 70.0), width);
            assert!(used(&fitted.shown, fitted.name) <= width, "{width}");
        }
        // Short of room, the name goes first, then the hints with Return and O; the
        // keys of what the result belongs to stay longest.
        let fitted = fit(&sized, &[], (hints.name_rank, 70.0), 684.0);
        assert!(!fitted.name);
        assert_eq!(fitted.shown, [true; 6]);
        let fitted = fit(&sized, &[], (hints.name_rank, 70.0), 600.0);
        assert_eq!(fitted.shown, [true, true, true, true, true, false]);
        let fitted = fit(&sized, &[], (hints.name_rank, 70.0), 520.0);
        assert_eq!(fitted.shown, [false, true, true, true, true, false]);
        // The action of Return always stays among the usual hints.
        let usual = usual_hints("Play album".into(), false);
        let sized: Vec<(u8, f32)> = usual.hints.iter().map(|hint| (hint.rank, 200.0)).collect();
        assert!(fit(&sized, &[], (usual.name_rank, 70.0), 100.0).shown[0]);
    }

    #[test]
    fn more_keys_show_only_while_there_is_room_for_them() {
        // Two hints 100 wide, the second with more keys 60 wide that go first; the name
        // 70 wide.
        let sized = [(0, 100.0), (1, 100.0)];
        let more = [(1, 3, 60.0)];
        let room = |extra: f32| EQUALIZER_WIDTH + 2.0 * (HINT_GAP + 100.0) + extra;
        let fitted = fit(&sized, &more, (2, 70.0), room(70.0 + 60.0));
        assert_eq!((fitted.shown, fitted.more, fitted.name), (vec![true, true], vec![false, true], true));
        // A little less room: the more keys go, the name and both hints stay.
        let fitted = fit(&sized, &more, (2, 70.0), room(70.0 + 59.0));
        assert_eq!((fitted.shown, fitted.more, fitted.name), (vec![true, true], vec![false, false], true));
        // A hint left out takes its more keys with it, however much room is left.
        let fitted = fit(&[(0, 100.0), (1, 400.0)], &[(1, 3, 10.0)], (2, 70.0), room(0.0));
        assert_eq!((fitted.shown, fitted.more), (vec![true, false], vec![false, false]));
        // The palette's arrows say that Control with J and K select too, when there is room.
        let palette = crate::command_palette::footer_hints("Run".into(), crate::command_palette::PaletteMode::Keys);
        let select = palette.hints.iter().find(|hint| hint.label.as_ref() == "Select").expect("listed");
        let (rank, keys) = select.more.clone().expect("Control keys");
        assert!(rank > select.rank);
        assert_eq!(keys, [control_cap("J"), control_cap("K")]);
        // Short of room, Close goes before them.
        let close = palette.hints.iter().find(|hint| hint.label.as_ref() == "Close").expect("listed");
        assert!(close.rank > rank);
        // And so do the search's: after Close, before anything else.
        let usual = usual_hints("Play album".into(), true);
        let select = usual.hints.iter().find(|hint| hint.label.as_ref() == "Select").expect("listed");
        let (rank, keys) = select.more.clone().expect("Control keys");
        let close = usual.hints.iter().find(|hint| hint.label.as_ref() == "Close").expect("listed");
        assert!(close.rank > rank, "Close goes first");
        let others = usual.hints.iter().filter(|hint| hint.label.as_ref() != "Close");
        assert!(others.into_iter().all(|hint| hint.rank < rank) && usual.name_rank < rank, "then they go");
        assert_eq!(keys, [control_cap("J"), control_cap("K")]);
    }

    /// Three plain rows, an empty section, and two stacked rows.
    fn layout() -> ListLayout {
        ListLayout::new(&[vec![false, false, false], Vec::new(), vec![true, true]])
    }

    #[test]
    fn rows_are_counted_across_sections() {
        let layout = layout();
        assert_eq!(layout.rows, 5);
        // Two headings: the empty section has none.
        let headings = layout.entries.iter().filter(|(entry, ..)| matches!(entry, Entry::Heading { .. })).count();
        assert_eq!(headings, 2);
        assert_eq!(layout.row_span(0), Some((LIST_PAD_TOP + HEADING, LIST_PAD_TOP + HEADING + ROW)));
        let (top, bottom) = layout.row_span(3).expect("row 3 exists");
        assert_eq!(bottom - top, ROW_STACKED);
        assert_eq!(top, LIST_PAD_TOP + 2.0 * HEADING + 3.0 * (ROW + ROW_GAP));
        assert_eq!(layout.row_span(5), None);
        assert_eq!(layout.height, layout.row_span(4).expect("last row").1 + ROW_GAP + LIST_PAD_BOTTOM);
        assert_eq!(ListLayout::new(&[]).rows, 0);
    }

    #[test]
    fn selection_is_kept_in_view() {
        let layout = layout();
        let viewport = 150.0;
        assert_eq!(layout.scroll_to_reveal(1, 0.0, viewport), 0.0, "already in view");
        let down = layout.scroll_to_reveal(4, 0.0, viewport);
        let (top, bottom) = layout.row_span(4).expect("last row");
        assert!(top >= down && bottom <= down + viewport);
        assert_eq!(down, layout.height - viewport, "the last row scrolls to the end");
        assert_eq!(layout.scroll_to_reveal(0, down, viewport), 0.0, "the first row shows its heading");
        let up = layout.scroll_to_reveal(1, down, viewport);
        assert!(up <= layout.row_span(1).expect("row 1").0);
        // Everything fits: never scroll.
        assert_eq!(layout.scroll_to_reveal(4, 0.0, 1000.0), 0.0);
        assert_eq!(layout.scroll_to_reveal(99, 12.0, viewport), 12.0);
    }
}
