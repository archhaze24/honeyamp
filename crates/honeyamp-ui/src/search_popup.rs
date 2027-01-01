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

use std::{
    cell::{Cell, OnceCell},
    collections::HashMap,
    ops::Range,
    rc::Rc,
    sync::Arc,
    time::Duration,
};

use gpui::{
    AnyElement, App, Bounds, ClickEvent, Context, Entity, EventEmitter, FocusHandle, Focusable, FontWeight, KeyBinding,
    Modifiers, ObjectFit, Pixels, Point, RenderImage, Rgba, ScrollDelta, ScrollEvent, SharedString, Window, actions,
    div, img, linear_color_stop, linear_gradient, prelude::*, px,
};
use honeyamp_i18n::tr;

use crate::{
    command_palette::{CommandPalette, PaletteContent, PalettePick, RowHighlight},
    controls::{Kbd, Tooltip, button_surface},
    fades::ChangingLabel,
    highlight::highlighted,
    icon::{Icon, icon},
    images::ImageStore,
    motion::{Clock, Motion, Spring, Time, Tween},
    sized::sized,
    text_input::{TextInput, TextInputEvent},
    theme::{self, Frame, TextSize, Theme, radius, tabular, text},
    tint::{CoverColors, CoverGlide, PanelColors},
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
    /// A lyric line with no timestamp. Playback starts at the track's beginning.
    PlainLyrics,
    /// A plain note: a track count, a duration.
    Text(SharedString),
    /// A note for a service result that can open but cannot enter the queue.
    OpenOnly(SharedString),
    /// A position inside a track, for lyric hits: shown as a chip with a play mark.
    Timestamp(SharedString),
}

/// One search result.
#[derive(Clone)]
pub struct SearchRow {
    /// Whether to show the explicit content badge beside the title.
    pub explicit: bool,
    /// No album artwork exists, as opposed to a thumbnail still loading.
    pub missing_cover: bool,
    /// Identifies the result; events name the result by it, so that one chosen
    /// while new results arrive is never mistaken for another.
    pub id: u64,
    /// Up to four covers in display order. A pending thumbnail keeps its place.
    pub covers: Vec<Option<Arc<RenderImage>>>,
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
    /// What the play shortcut does with this result, for the footer: `Play album`.
    pub action: SharedString,
}

/// One picture for an artist result, with a fade only when just fetched.
#[derive(Clone)]
pub struct ArtistPicture {
    /// The decoded thumbnail.
    pub image: Arc<RenderImage>,
    /// The colors of the picture, for the glow of the selected result.
    pub colors: Option<CoverColors>,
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

/// Width and height of a row's image, in logical pixels.
pub const RESULT_IMAGE_SIDE: f32 = 32.0;

fn result_collage(row: &SearchRow, now: Time, window: &mut Window, cx: &mut App) -> gpui::Div {
    // Cached covers appear immediately. Only covers arriving while visible fade in.
    let fades = window.use_keyed_state(("result-collage", row.id), cx, |_, _| {
        row.covers.iter().flatten().map(|image| (image.id, None)).collect::<HashMap<_, Option<Time>>>()
    });
    fades.update(cx, |fades, cx| {
        fades.retain(|id, _| row.covers.iter().flatten().any(|image| image.id == *id));
        let cells = crate::album_grid::collage_cells(
            &row.covers,
            RESULT_IMAGE_SIDE,
            px(radius::COVER_TINY),
            crate::tint::placeholder(row.colors.primary),
            |image| {
                let image = image.as_ref()?;
                let start = fades.entry(image.id).or_insert(Some(now));
                let opacity = start.map_or(1.0, |time| (now.since(time) / Motion::COVER.seconds).min(1.0));
                if opacity < 1.0 {
                    crate::debug::animate(window, cx, "popup collage");
                }
                Some((image.clone(), opacity))
            },
        );
        div().relative().size(px(RESULT_IMAGE_SIDE)).flex_none().children(cells)
    })
}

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
    /// The user opened a result's menu.
    ContextMenu {
        /// The [`SearchRow::id`] of the result under the pointer.
        id: u64,
        /// The click position in the popup window.
        position: Point<Pixels>,
    },
    /// Escape was pressed, or [`SearchPopup::dismiss`] called.
    Dismissed,
    /// A suggestion or an album action in the command palette was clicked.
    CommandPicked(PalettePick),
}

/// What a chosen result is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchChoice {
    /// Run the primary action by pressing Return or clicking the result.
    Play,
    /// Play it after the current track.
    PlayNext,
    /// Add it to the end of the queue (Shift-Return by default).
    Enqueue,
    /// Play a lyric hit from that line or run a service result's secondary action.
    PlayFromLine,
    /// Show it in the main window.
    ShowInWindow,
}

/// A shortcut that shows something the selected result belongs to in the main window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelatedHint {
    /// Modifiers that reveal this particular shortcut.
    pub modifiers: Modifiers,
    /// The caps of its keys, such as `⌘` and `1`.
    pub keys: Vec<SharedString>,
    /// What it shows: `Album`.
    pub label: SharedString,
    /// Whether the selected result has it; the hint of one it lacks is dimmed, and its
    /// key does nothing.
    pub available: bool,
}

/// The displayed caps and physical modifiers of an effective shortcut.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchShortcutHint {
    /// The nonempty sequence of key caps, in display order.
    pub keys: Vec<SharedString>,
    /// The modifiers on the first stroke, after platform and keymap resolution.
    pub modifiers: Modifiers,
}

/// Effective keys shared by the search and palette footers.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FieldShortcuts {
    /// Run or complete the selected suggestion.
    pub activate: Option<SearchShortcutHint>,
    /// Leave the field.
    pub close: Option<SearchShortcutHint>,
    /// Tab advances one suggestion.
    pub tab: bool,
    /// One compact key cap per direction.
    pub select: Vec<SharedString>,
    /// Additional shortcuts shown only when there is room.
    pub alternate: Vec<SharedString>,
}

impl FieldShortcuts {
    pub(crate) fn close_hint(&self, rank: u8) -> Option<FooterHint> {
        self.close.as_ref().map(|key| FooterHint::new(rank, key.caps().collect(), tr("ui-close")))
    }

    pub(crate) fn select_hint(&self, rank: u8) -> Option<FooterHint> {
        let caps = |keys: &[SharedString]| {
            keys.iter()
                .map(|key| match key.as_ref() {
                    "↑" => HintKey::Icon(Icon::ArrowUp),
                    "↓" => HintKey::Icon(Icon::ArrowDown),
                    _ => HintKey::Text(key.clone()),
                })
                .collect()
        };
        if self.select.is_empty() {
            return None;
        }
        let hint = FooterHint::new(rank, caps(&self.select), tr("ui-select"));
        Some(if self.alternate.is_empty() { hint } else { hint.or(rank + 1, caps(&self.alternate)) })
    }
}

/// The host's effective search shortcuts. `None` leaves an action without a key hint.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SearchShortcutHints {
    /// Selection and dismissal.
    pub field: FieldShortcuts,
    /// Run the selected result's primary action.
    pub play: Option<SearchShortcutHint>,
    /// Add the selected result to the end of the queue.
    pub enqueue: Option<SearchShortcutHint>,
    /// Play the selected result after the current track.
    pub play_next: Option<SearchShortcutHint>,
    /// Open the selected result in the main window.
    pub show_in_window: Option<SearchShortcutHint>,
    /// Service action bound to the same shortcut as playing a lyric hit.
    pub alternate: Option<SharedString>,
    /// Play a lyric hit from its line.
    pub play_from_line: Option<SearchShortcutHint>,
    /// Service shortcuts can open a page or run an item action.
    pub service: bool,
    /// Only services that support local playback offer the offline filter.
    pub offline_filter: Option<OfflineFilter>,
    /// Run the primary action by zero-based position among fully visible results.
    pub row_play: [Option<SearchShortcutHint>; QUICK_PICKS],
    /// Enqueue by zero-based position among fully visible results.
    pub row_enqueue: [Option<SearchShortcutHint>; QUICK_PICKS],
}

/// A service can limit search to tracks playable on this device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OfflineFilter {
    /// Only locally available tracks are shown.
    pub active: bool,
    /// The user's search keymap leaves Tab available for this switch.
    pub tab: bool,
}

impl OfflineFilter {
    fn button(
        self,
        palette: crate::tint::Palette,
        window: &mut Window,
        cx: &mut Context<SearchPopup>,
    ) -> gpui::Stateful<gpui::Div> {
        let narrow = window.viewport_size().width < px(580.);
        let color = if self.active { palette.accent_soft } else { palette.text_2 };
        let background = if self.active { palette.accent_wash(0.18) } else { palette.white(0.07) };
        button_surface("offline-filter", background, palette.white(0.2), window, cx)
            .flex()
            .flex_none()
            .items_center()
            .gap(px(7.))
            .h(px(28.))
            .px(px(10.))
            .rounded_full()
            .text_size(px(text::SMALL.size))
            .text_color(color)
            .child(
                div()
                    .flex()
                    .items_center()
                    .w(px(21.))
                    .h(px(12.))
                    .px(px(2.))
                    .rounded_full()
                    .bg(if self.active { palette.accent_soft } else { palette.white(0.24) })
                    .when(self.active, |track| track.justify_end())
                    .child(div().size(px(8.)).rounded_full().bg(palette.ink)),
            )
            .child(tr(if narrow { "offline-tab" } else { "offline-filter" }))
            .when(self.tab, |button| button.child(Kbd::new("Tab")))
            .when(narrow, |button| button.tooltip(|_, cx| Tooltip::view(tr("offline-filter"), cx)))
            .on_click(cx.listener(|_, _, _, cx| cx.emit(ToggleOffline)))
    }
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

/// How many result rows can have direct shortcuts.
pub const QUICK_PICKS: usize = 9;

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

    // Keep one result in common between pages, allowing for headings and two-line results.
    fn page_target(&self, flat: usize, viewport: f32, down: bool) -> usize {
        let Some((top, bottom)) = self.row_span(flat) else { return flat };
        let mut visible = self.entries.iter().filter_map(|(entry, y, height)| match entry {
            Entry::Row { flat, .. } if down && *y >= top && y + height <= top + viewport => Some(*flat),
            Entry::Row { flat, .. } if !down && *y >= bottom - viewport && y + height <= bottom => Some(*flat),
            _ => None,
        });
        if down {
            let next = (flat + 1).min(self.rows - 1);
            visible.next_back().unwrap_or(next).max(next)
        } else {
            let previous = flat.saturating_sub(1);
            visible.next().unwrap_or(previous).min(previous)
        }
    }

    // Entries are ordered and never overlap. Include the clipped rows for
    // painting, even though only complete rows get numbered shortcuts.
    fn visible_entries(&self, scroll: f32, viewport: f32) -> &[(Entry, f32, f32)] {
        let start = self.entries.partition_point(|(_, top, height)| top + height < scroll);
        let rest = &self.entries[start..];
        &rest[..rest.partition_point(|(_, top, _)| *top <= scroll + viewport)]
    }

    fn quick_picks(&self, scroll: f32, viewport: f32) -> impl Iterator<Item = usize> + '_ {
        self.visible_entries(scroll, viewport)
            .iter()
            .filter_map(move |(entry, top, height)| match entry {
                Entry::Row { flat, .. } if *top >= scroll && top + height <= scroll + viewport => Some(*flat),
                _ => None,
            })
            .take(QUICK_PICKS)
    }

    fn hidden_selection(&self, flat: usize, scroll: f32, viewport: f32) -> Option<f32> {
        let (top, bottom) = self.row_span(flat)?;
        (viewport >= bottom - top && (top < scroll || bottom > scroll + viewport))
            .then(|| self.scroll_to_reveal(flat, scroll, viewport).clamp(bottom - viewport, top))
    }

    fn scroll_after_resize(&self, flat: usize, scroll: f32, old: f32, new: f32) -> f32 {
        // Follow a visible selection as the share buttons take room below
        // the results. Leave a row scrolled out of view by hand alone.
        if new < old
            && let Some((top, bottom)) = self.row_span(flat)
            && top >= scroll
            && bottom <= scroll + old
            && bottom - top <= new
        {
            return scroll.max(bottom - new);
        }
        scroll.clamp(0.0, (self.height - new).max(0.0))
    }

    fn service_anchor(&self, chosen: Option<usize>, wheeled: bool, scroll: f32, viewport: f32) -> Option<(usize, f32)> {
        // After a wheel scroll the selection may be offscreen. Keep the first
        // visible track in place when the collection appears above the catalog.
        if wheeled {
            if scroll == 0. {
                return None;
            }
            return self.visible_entries(scroll, viewport).iter().find_map(|(entry, top, height)| match entry {
                Entry::Row { flat, .. } if top + height > scroll && *top < scroll + viewport => {
                    Some((*flat, top - scroll))
                }
                _ => None,
            });
        }
        let flat = chosen?;
        self.row_span(flat).map(|(top, _)| (flat, top - scroll))
    }

    fn anchored_scroll(&self, flat: usize, y: f32, viewport: f32) -> f32 {
        let top = self.row_span(flat).map_or(0., |(top, _)| top);
        (top - y).clamp(0., (self.height - viewport).max(0.))
    }

    fn scroll_after_refresh(&self, previous: (usize, bool), current: (usize, bool), scroll: f32, viewport: f32) -> f32 {
        // A wheel scroll does not change the selection. A late picture should
        // never pull that list back to the default first row.
        if previous == current {
            scroll
        } else if current.1 {
            self.scroll_to_reveal(current.0, scroll, viewport)
        } else {
            0.0
        }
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

fn page_slide(from: f32, to: f32, viewport: f32, clock: &Clock, now: Time) -> Option<Tween> {
    // Never race through many pages if key repeat outruns the animation.
    if clock.reduce_motion() || from == to || (from - to).abs() > viewport * 1.5 {
        return None;
    }
    let motion = Motion { seconds: 0.105, moves: true, ..Motion::POPUP_SHOW };
    Some(clock.tween_at(now, from, to, motion))
}

/// Align the menu with the title, halfway down the visible part of the row.
fn menu_anchor(bounds: Bounds<Pixels>, top: f32, height: f32) -> Option<Point<Pixels>> {
    let bottom = (top + height).min(f32::from(bounds.size.height));
    let top = top.max(0.0);
    let x = LIST_PAD_X + 12.0 + RESULT_IMAGE_SIDE + 12.0;
    (bottom > top).then(|| bounds.origin + gpui::point(px(x), px((top + bottom) / 2.0)))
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

const SEARCH_DELAY: Duration = Duration::from_millis(160);
const WAITING_OPACITY: f32 = 0.6;

fn fade_to(fade: &mut Tween, target: f32, clock: &Clock, now: Time) {
    if clock.reduce_motion() {
        *fade = Tween::fixed(target);
    } else if fade.target() != target {
        *fade = clock.tween_at(now, fade.value(now), target, Motion::FADE);
    }
}

struct SearchGlow {
    colors: Option<CoverGlide>,
    shown: Tween,
}

impl SearchGlow {
    fn follow(&mut self, wanted: Option<CoverColors>, clock: &Clock, now: Time) {
        if let Some(colors) = wanted {
            match &mut self.colors {
                Some(glow) if !clock.reduce_motion() => glow.head_for(colors, clock, now),
                _ => self.colors = Some(CoverGlide::new(colors)),
            }
        } else if self.shown.target() > 0.0 {
            // Freeze an unfinished glide at the visible colours for the fade out.
            self.colors = self.colors.map(|glow| CoverGlide::new(glow.at(now)));
        }
        fade_to(&mut self.shown, if wanted.is_some() { 1.0 } else { 0.0 }, clock, now);
    }
}

/// The search popup view.
pub struct SearchPopup {
    input: Entity<TextInput>,
    sections: Vec<SearchSection>,
    /// Dropping the task cancels a short wait before it changes the display.
    pending: Option<gpui::Task<()>>,
    row_opacity: Tween,
    arrivals: HashMap<u64, Tween>,
    visible_service_rows: Vec<u64>,
    mode_shown: Tween,
    meter: FooterMeter,
    layout: ListLayout,
    selected: usize,
    highlight: Option<RowHighlight>,
    /// The same IDs drive the badges and the key actions until the next draw.
    quick_picks: [Option<u64>; QUICK_PICKS],
    /// Window position of the highlighted result in the last frame.
    menu_anchor: Option<(u64, Point<Pixels>)>,
    summary: SharedString,
    summary_label: ChangingLabel,
    /// Selection and repeated page keys use the target. Badges and pointer
    /// actions use the rows painted at the current offset.
    page_scroll: Option<Tween>,
    scroll: f32,
    viewport: f32,
    wheeled: bool,
    /// The colours glowing behind the field, following the selected result.
    glow: SearchGlow,
    /// The keys that show what the selected result belongs to.
    related: Vec<RelatedHint>,
    shortcuts: SearchShortcutHints,
    held: Modifiers,
    /// Whether every modifier has been let go since the popup opened. Until then the
    /// popup suppresses the modifiers of the shortcut that opened it.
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
    shadow: theme::SoftShadow,
    /// The command palette shown in place of the results while a `:` command is typed.
    command: Option<PaletteContent>,
}

impl EventEmitter<SearchPopupEvent> for SearchPopup {}

/// IDs of service results that need thumbnails in the current viewport.
pub struct ServiceCovers(pub Vec<u64>);
impl EventEmitter<ServiceCovers> for SearchPopup {}

/// Toggle the filter without changing the query or selecting a result.
pub struct ToggleOffline;
impl EventEmitter<ToggleOffline> for SearchPopup {}

impl Focusable for SearchPopup {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.input.read(cx).focus_handle(cx)
    }
}

impl SearchPopup {
    /// A popup in a newly opened window.
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let presence = Tween::window_fade(window, cx, Motion::CARD_SHOW, |this| &mut this.presence);
        Self::with_presence(window, cx, presence)
    }

    /// The main window is already visible. Start its overlay immediately.
    pub fn embedded(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let presence = Clock::global(cx).tween(0.0, 1.0, Motion::CARD_SHOW);
        Self::with_presence(window, cx, presence)
    }

    fn with_presence(window: &mut Window, cx: &mut Context<Self>, presence: Tween) -> Self {
        cx.observe_global::<Theme>(|_, cx| cx.notify()).detach();
        let input = cx.new(|cx| TextInput::new(tr("ui-search"), window, cx));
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
            pending: None,
            row_opacity: Tween::fixed(1.0),
            arrivals: HashMap::new(),
            visible_service_rows: Vec::new(),
            mode_shown: Tween::fixed(1.0),
            meter: FooterMeter::default(),
            layout: ListLayout::default(),
            selected: 0,
            highlight: None,
            quick_picks: [None; QUICK_PICKS],
            menu_anchor: None,
            summary: SharedString::default(),
            summary_label: ChangingLabel::default(),
            page_scroll: None,
            scroll: 0.0,
            viewport: 0.0,
            wheeled: false,
            glow: SearchGlow { colors: None, shown: Tween::fixed(0.0) },
            related: Vec::new(),
            shortcuts: SearchShortcutHints {
                play: Some(SearchShortcutHint { keys: vec!["enter".into()], modifiers: Modifiers::default() }),
                enqueue: Some(SearchShortcutHint {
                    keys: vec!["shift".into(), "enter".into()],
                    modifiers: Modifiers { shift: true, ..Modifiers::default() },
                }),
                ..SearchShortcutHints::default()
            },
            held: Modifiers::default(),
            // Opened by a click or a command with nothing held: hints from the first key.
            modifiers_released: !window.modifiers().modified(),
            moved: false,
            // It fades in from its first frame on: nothing shows before it is ready.
            presence,
            hiding: false,
            height: Cell::new(None),
            shadow: theme::SoftShadow::default(),
            command: None,
        }
    }

    /// Shows the command palette in place of the results (`Some`), with the popup's
    /// text field as the palette's, or the results again (`None`). The owner decides
    /// when: a `:` typed first turns the popup into the palette.
    pub fn set_command(&mut self, content: Option<PaletteContent>, cx: &mut Context<Self>) {
        if content.is_some() && self.command.is_none() {
            self.set_results_pending(false, cx);
            self.set_results(Vec::new(), "", cx);
        }
        if self.command.is_some() != content.is_some() {
            let clock = Clock::global(cx);
            self.mode_shown.reveal_view(clock, clock.now());
            self.highlight = None;
            self.quick_picks.fill(None);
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
            self.presence = clock.tween_at(now, from, 0.0, Motion::CARD_HIDE);
            cx.notify();
        }
        let left = (1.0 - self.presence.progress(now)) * Motion::CARD_HIDE.seconds;
        Duration::from_secs_f32(left * scale)
    }

    /// Brings back a popup that is fading out, from where it is.
    pub fn reappear(&mut self, cx: &mut Context<Self>) {
        if self.hiding {
            self.hiding = false;
            let clock = Clock::global(cx);
            let now = clock.now();
            self.presence = clock.tween_at(now, self.presence.value(now), 1.0, Motion::CARD_SHOW);
            cx.notify();
        }
    }

    /// Whether the popup is fading out.
    pub fn is_hiding(&self) -> bool {
        self.hiding
    }

    /// Sets the related-result hints for the current selection.
    pub fn set_related(&mut self, related: Vec<RelatedHint>, cx: &mut Context<Self>) {
        if self.related != related {
            self.related = related;
            cx.notify();
        }
    }

    /// Replaces the footer and row shortcut hints with the host's current bindings.
    pub fn set_shortcut_hints(&mut self, hints: SearchShortcutHints, cx: &mut Context<Self>) {
        if self.shortcuts != hints {
            self.shortcuts = hints;
            cx.notify();
        }
    }

    /// The text field, for setting the query or focusing it.
    pub fn input(&self) -> &Entity<TextInput> {
        &self.input
    }

    /// Blocks interaction with the rows retained while a new query is running.
    pub fn set_results_pending(&mut self, pending: bool, cx: &mut Context<Self>) {
        if self.has_pending_results() == pending {
            return;
        }
        self.quick_picks.fill(None);
        self.menu_anchor = None;
        self.page_scroll = None;
        if pending {
            self.pending = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(SEARCH_DELAY).await;
                this.update(cx, |this, cx| {
                    let clock = Clock::global(cx);
                    fade_to(&mut this.row_opacity, WAITING_OPACITY, clock, clock.now());
                    cx.notify();
                })
                .ok();
            }));
        } else {
            self.pending = None;
            // Reset the viewport and highlight only when the replacement arrives.
            self.highlight = None;
            self.scroll = 0.0;
            self.selected = 0;
            self.moved = false;
            self.wheeled = false;
            let clock = Clock::global(cx);
            fade_to(&mut self.row_opacity, 1.0, clock, clock.now());
        }
        cx.notify();
    }

    /// Whether the current query is still waiting for its own results.
    pub fn has_pending_results(&self) -> bool {
        self.pending.is_some()
    }

    /// Only completed rows belong to the current query.
    pub fn current_sections(&self) -> &[SearchSection] {
        if self.has_pending_results() { &[] } else { &self.sections }
    }

    /// Shows new results and selects the first. `summary` is the note at the right
    /// of the field, such as `597 matches`.
    pub fn set_results(
        &mut self,
        sections: Vec<SearchSection>,
        summary: impl Into<SharedString>,
        cx: &mut Context<Self>,
    ) {
        // Retained rows belong to the previous query and must not jump to the
        // top or lose their thumbnails while the replacement is on its way.
        if self.has_pending_results() && !sections.is_empty() {
            return;
        }
        // A new query: whatever was chosen for the old one means nothing now.
        self.highlight = None;
        self.page_scroll = None;
        self.moved = false;
        self.quick_picks.fill(None);
        self.menu_anchor = None;
        self.update_results(sections, summary, cx);
        self.selected = 0;
        self.scroll = 0.0;
        self.wheeled = false;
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
        // Index the previous layout once. Searching the full list and its
        // geometry for every arriving picture made each refresh quadratic.
        let mut previous = HashMap::with_capacity(self.layout.rows);
        for &(entry, top, height) in &self.layout.entries {
            if let Entry::Row { section, row, .. } = entry {
                let old = &self.sections[section].rows[row];
                let visible = top < self.scroll + self.viewport && top + height > self.scroll;
                previous.entry(old.id).or_insert((old, visible));
            }
        }
        for row in sections.iter_mut().flat_map(|section| &mut section.rows) {
            for image in row.covers.iter().flatten() {
                ImageStore::track(cx, image);
            }
            if let Some(picture) = &row.artist_picture {
                ImageStore::track(cx, &picture.image);
            }
            let (before, visible) = match previous.get(&row.id) {
                Some(&(old, visible)) => (Some(old), visible),
                None => (None, false),
            };
            if let Some(picture) = &mut row.artist_picture {
                picture.fade_from = picture_fade(before.and_then(|row| row.artist_picture.as_ref()), picture, visible);
            }
        }
        let stacked: Vec<Vec<bool>> =
            sections.iter().map(|section| section.rows.iter().map(|row| row.stacked).collect()).collect();
        let selected_id = self.row(self.selected).map(|row| row.id);
        let layout = ListLayout::new(&stacked);
        if self.layout != layout {
            self.highlight = None;
            self.page_scroll = None;
        }
        self.layout = layout;
        self.sections = sections;
        if !self.has_pending_results() || self.sections.is_empty() {
            self.summary = summary.into();
        }
        let ids: Vec<u64> = self.sections.iter().flat_map(|section| section.rows.iter().map(|row| row.id)).collect();
        let (selected, moved) = selection_after_refresh(selected_id.filter(|_| self.moved), &ids);
        if self.selected != selected || selected_id != ids.get(selected).copied() {
            self.highlight = None;
            self.page_scroll = None;
        }
        self.scroll = self.layout.scroll_after_refresh(
            (self.selected, self.moved),
            (selected, moved),
            self.scroll,
            self.viewport,
        );
        self.selected = selected;
        self.moved = moved;
        cx.notify();
    }

    /// A service appends batches to the same query. Fade in just the new rows
    /// and their headings without dimming a selection in an earlier batch.
    pub fn service_results(
        &mut self,
        mut sections: Vec<SearchSection>,
        summary: &'static str,
        reset: bool,
        cx: &mut Context<Self>,
    ) {
        if reset {
            self.visible_service_rows.clear();
        }
        let previous: HashMap<_, _> = self.sections.iter().flat_map(|s| &s.rows).map(|r| (r.id, r)).collect();
        for row in sections.iter_mut().flat_map(|s| &mut s.rows) {
            if let Some(old) = previous.get(&row.id) {
                if row.missing_cover != old.missing_cover {
                    self.visible_service_rows.clear();
                } else {
                    row.covers.clone_from(&old.covers);
                }
            }
        }
        let clock = Clock::global(cx);
        let now = clock.now();
        // Replacing a populated list must never leave a blank frame. The
        // list opacity already animates the transition out of a pending query.
        let replacing = (reset || self.has_pending_results()) && self.layout.rows > 0;
        let fade = if replacing { Tween::fixed(1.) } else { service_reveal(clock, now) };
        self.arrivals = sections
            .iter()
            .flat_map(|s| &s.rows)
            .map(|r| (r.id, self.arrivals.get(&r.id).copied().unwrap_or(fade)))
            .collect();
        self.set_results_pending(false, cx);
        if reset {
            self.set_results(sections, summary, cx);
        } else {
            let anchor = self
                .layout
                .service_anchor(self.moved.then_some(self.selected), self.wheeled, self.scroll, self.viewport)
                .and_then(|(flat, y)| self.row(flat).map(|row| (row.id, y)));
            self.update_results(sections, summary, cx);
            if let Some((id, y)) = anchor
                && let Some(flat) = self.flat_of(id)
            {
                self.scroll = self.layout.anchored_scroll(flat, y, self.viewport);
            }
        }
    }

    /// An image may finish after the query or the source changes.
    pub fn service_cover(&mut self, id: u64, image: Arc<RenderImage>, cx: &mut Context<Self>) {
        if let Some(row) = self.sections.iter_mut().flat_map(|s| &mut s.rows).find(|r| r.id == id) {
            ImageStore::track(cx, &image);
            row.covers = vec![Some(image)];
            cx.notify();
        }
    }

    /// The selected result, counted across all sections.
    pub fn selected(&self) -> usize {
        self.selected
    }

    /// The height the popup needs to show all its results, for sizing its window.
    pub fn content_height(&self) -> f32 {
        self.height_in(f32::INFINITY)
    }

    fn height_in(&self, room: f32) -> f32 {
        match &self.command {
            Some(content) => content.fitted_height(room),
            None => (FIELD + self.layout.height + FOOTER).min(room),
        }
    }

    fn row(&self, flat: usize) -> Option<&SearchRow> {
        self.sections.iter().flat_map(|section| section.rows.iter()).nth(flat)
    }

    fn flat_of(&self, id: u64) -> Option<usize> {
        self.sections.iter().flat_map(|section| section.rows.iter()).position(|row| row.id == id)
    }

    fn open_context_menu(&self, id: u64, position: Point<Pixels>, cx: &mut Context<Self>) {
        if self.result(id).is_some() {
            cx.emit(SearchPopupEvent::ContextMenu { id, position });
        }
    }

    /// Only open a menu on the result highlighted in the last frame.
    pub fn selected_menu_target(&self) -> Option<(u64, Point<Pixels>)> {
        let id = self.selected_id()?;
        self.menu_anchor.filter(|(drawn, _)| *drawn == id)
    }

    fn select(&mut self, flat: usize, cx: &mut Context<Self>) {
        if self.has_pending_results() || self.layout.rows == 0 {
            return;
        }
        let flat = flat.min(self.layout.rows - 1);
        // The user chose this row: it stays chosen while the results of the query change.
        self.moved = true;
        let wheeled = std::mem::take(&mut self.wheeled);
        if flat == self.selected && wheeled {
            self.scroll = self.layout.scroll_to_reveal(flat, self.scroll, self.viewport);
            cx.notify();
        }
        if flat != self.selected {
            self.page_scroll = None;
            self.selected = flat;
            self.scroll = self.layout.scroll_to_reveal(flat, self.scroll, self.viewport);
            if let Some(row) = self.row(flat) {
                cx.emit(SearchPopupEvent::SelectionChanged(row.id));
            }
            cx.notify();
        }
    }

    /// An Enter press after scrolling past the selection reveals the row
    /// first. Pointer actions and numbered shortcuts have their own targets.
    pub fn reveal_selection(&mut self, cx: &mut Context<Self>) -> bool {
        if let Some(command) = &self.command {
            return command.reveal_selection(cx);
        }
        if self.has_pending_results() || !self.wheeled {
            return false;
        }
        let Some(scroll) = self.layout.hidden_selection(self.selected, self.scroll, self.viewport) else {
            return false;
        };
        self.scroll = scroll;
        self.wheeled = false;
        self.moved = true;
        cx.notify();
        true
    }

    /// Chooses the result in row `flat`, counted across the sections from the top
    /// ([`SearchPopupEvent::Activated`]); nothing when there is no such row.
    pub fn choose_at(&mut self, flat: usize, choice: SearchChoice, cx: &mut Context<Self>) {
        if flat < self.layout.rows {
            self.highlight = None;
            self.select(flat, cx);
            self.choose(choice, cx);
        }
    }

    /// Uses the last drawn row for this direct shortcut. A partial row or a
    /// slot beyond the visible results has no shortcut.
    pub fn choose_visible(&mut self, slot: usize, choice: SearchChoice, cx: &mut Context<Self>) {
        if let Some(Some(id)) = self.quick_picks.get(slot)
            && let Some(flat) = self.flat_of(*id)
            && !(choice == SearchChoice::Enqueue
                && self.row(flat).is_some_and(|row| matches!(row.meta, SearchMeta::OpenOnly(_))))
        {
            self.choose_at(flat, choice, cx);
        }
    }

    /// Chooses the selected result ([`SearchPopupEvent::Activated`]).
    pub fn choose(&mut self, choice: SearchChoice, cx: &mut Context<Self>) {
        if let Some(id) = self.selected_id() {
            cx.emit(SearchPopupEvent::Activated { id, choice });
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

    /// Move by the visible height of the result list without wrapping at the ends.
    pub fn select_page(&mut self, down: bool, cx: &mut Context<Self>) {
        let clock = Clock::global(cx);
        let now = clock.now();
        let from = self.painted_scroll(now);
        let previous = self.selected;
        self.select(self.layout.page_target(self.selected, self.viewport, down), cx);
        if self.selected == previous {
            return;
        }
        let clock = Clock::global(cx);
        if let Some(marker) = self.highlight
            && let Some((top, bottom)) = self.layout.row_span(self.selected)
        {
            self.highlight = Some(marker.slide(self.selected, top - self.scroll, bottom - top, clock, now));
            self.page_scroll = page_slide(from, self.scroll, self.viewport, clock, now);
        }
    }

    fn painted_scroll(&self, now: Time) -> f32 {
        self.page_scroll.map_or(self.scroll, |motion| motion.value(now))
    }

    /// Selects the previous result, wrapping around.
    pub fn select_previous(&mut self, cx: &mut Context<Self>) {
        let previous = if self.selected == 0 { self.layout.rows.saturating_sub(1) } else { self.selected - 1 };
        self.select(previous, cx);
    }

    /// The id of the selected result for the current query, if there is one.
    pub fn selected_id(&self) -> Option<u64> {
        if self.has_pending_results() {
            return None;
        }
        self.row(self.selected).map(|row| row.id)
    }

    /// The search result under the pointer.
    pub fn result(&self, id: u64) -> Option<&SearchRow> {
        if self.has_pending_results() {
            return None;
        }
        self.row(self.flat_of(id)?)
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
        let from = self.painted_scroll(Clock::global(cx).now());
        let scroll = (from - delta).clamp(0.0, (self.layout.height - self.viewport).max(0.0));
        if scroll != self.scroll {
            self.highlight = None;
            self.page_scroll = None;
            self.menu_anchor = None;
            self.scroll = scroll;
            self.wheeled = true;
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
        if self.viewport != height
            || Clock::global(cx).reduce_motion()
            || self.page_scroll.is_some_and(|motion| motion.done(frame.now))
        {
            self.page_scroll = None;
        }
        self.scroll = self.layout.scroll_after_resize(self.selected, self.scroll, self.viewport, height);
        self.viewport = height;
        let scroll = self.painted_scroll(frame.now);
        let row_width = width - 2.0 * LIST_PAD_X;
        let pending = self.has_pending_results();
        self.quick_picks = if pending {
            [None; QUICK_PICKS]
        } else {
            let mut rows = self.layout.quick_picks(scroll, height);
            std::array::from_fn(|_| self.row(rows.next()?).map(|row| row.id))
        };

        let mut highlight = if self.page_scroll.is_some() {
            crate::debug::animate(window, cx, "search page");
            self.highlight
        } else {
            None
        };
        self.menu_anchor = None;
        let mut content: Vec<AnyElement> = Vec::new();
        let mut visible = Vec::new();
        let mut fading = false;
        let mut arrival = |id: u64| {
            let Some(fade) = self.arrivals.get(&id) else { return 1. };
            fading |= !fade.done(frame.now);
            fade.value(frame.now)
        };
        for (entry, top, entry_height) in self.layout.visible_entries(scroll, height) {
            let top = *top - scroll;
            match *entry {
                Entry::Heading { section } => {
                    let section = &self.sections[section];
                    content.push(
                        div()
                            .opacity(section.rows.iter().map(|r| arrival(r.id)).fold(0., f32::max))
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
                    if !pending && !data.missing_cover && self.arrivals.contains_key(&id) {
                        visible.push(id);
                    }
                    let selected = flat == self.selected;
                    if selected {
                        if !pending {
                            self.menu_anchor = menu_anchor(bounds, top, *entry_height).map(|point| (id, point));
                        }
                        if self.page_scroll.is_none() {
                            highlight = Some(RowHighlight::follow(
                                self.highlight,
                                flat,
                                top,
                                *entry_height,
                                Clock::global(cx),
                                frame.now,
                            ));
                        }
                    }
                    let corner = if data.round { RESULT_IMAGE_SIDE / 2.0 } else { radius::COVER_TINY };
                    let side = px(RESULT_IMAGE_SIDE);
                    let picture = data.artist_picture.as_ref();
                    let opacity = picture
                        .and_then(|picture| picture.fade_from)
                        .map_or(1.0, |from| Motion::COVER.easing.apply(frame.now.since(from) / Motion::COVER.seconds));
                    let mut cover = if data.covers.len() > 1 {
                        result_collage(data, frame.now, window, cx)
                    } else if opacity < 1.0 || picture.is_none() {
                        let image = data.covers.first().cloned().flatten();
                        crate::fades::thumbnail(
                            ("result-cover", id),
                            (image.is_some() || data.missing_cover)
                                .then(|| crate::fades::CoverPicture::new(image, data.colors.primary)),
                            data.colors.primary,
                            RESULT_IMAGE_SIDE,
                            px(corner),
                            window,
                            cx,
                        )
                    } else {
                        div().relative().size(side).flex_none()
                    };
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
                        .child(highlighted(crate::format::label(data.title.clone()), &data.matches, palette.text));
                    let title = crate::controls::rated_title(title, data.explicit, palette.text_2);
                    let subtitle = div()
                        .truncate()
                        .text_size(px(subtitle_text.size))
                        .line_height(px(subtitle_text.line))
                        .text_color(palette.text_3)
                        .child(crate::format::label(data.subtitle.clone()));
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
                            // Reserve a little context, then give the title first
                            // use of the remaining width, even for long credits.
                            .when(!data.subtitle.is_empty(), |row| {
                                row.child(subtitle.flex_1().min_w(px(96.0)).relative().top(px(subtitle_shift)))
                            })
                    };
                    let meta = match &data.meta {
                        SearchMeta::None | SearchMeta::PlainLyrics => None,
                        SearchMeta::Text(label) | SearchMeta::OpenOnly(label) => Some(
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
                    let slot = self.quick_picks.iter().position(|&pick| pick == Some(id));
                    let row_play = slot.and_then(|i| row_shortcut(&self.shortcuts.row_play, i, self.held));
                    let row_enqueue = slot
                        .filter(|_| !matches!(data.meta, SearchMeta::OpenOnly(_)))
                        .and_then(|i| row_shortcut(&self.shortcuts.row_enqueue, i, self.held));
                    let alternate = held_alternate(&self.shortcuts, self.held);
                    let selected_play = alternate
                        .or(self.shortcuts.play.as_ref())
                        .filter(|_| !pending && selected && row_enqueue.is_none());
                    let badge = |hint: &SearchShortcutHint, key: &'static str, label: SharedString| {
                        div()
                            .id((key, id))
                            .flex()
                            .min_w_0()
                            .overflow_hidden()
                            .items_center()
                            .gap(px(3.0))
                            .children(hint.caps().map(HintKey::kbd))
                            .tooltip(move |_, cx| Tooltip::view(label.clone(), cx))
                    };
                    let (row, amount) = crate::controls::hover_surface(("result", id), window, cx, |_, _, _| {});
                    content.push(
                        row.absolute()
                            .opacity(arrival(id))
                            .left(px(LIST_PAD_X))
                            .top(px(top))
                            .w(px(row_width))
                            .h(px(*entry_height))
                            .flex()
                            .items_center()
                            .gap(px(12.0))
                            .px(px(12.0))
                            .rounded(px(11.0))
                            .when(!pending, |row| {
                                row.cursor_pointer()
                                    .when(!selected, |row| row.bg(Rgba { a: hover.a * amount, ..hover }))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        // The results may have changed since this frame.
                                        if let Some(flat) = this.flat_of(id) {
                                            this.choose_at(flat, SearchChoice::Play, cx);
                                        }
                                    }))
                                    .on_aux_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                                        if event.is_right_click() {
                                            this.open_context_menu(id, event.position(), cx);
                                        }
                                    }))
                            })
                            .child(cover)
                            .child(main)
                            .children(meta)
                            .children(row_play.or(selected_play).map(|hint| {
                                let label = self
                                    .shortcuts
                                    .alternate
                                    .as_ref()
                                    .filter(|_| selected && alternate.is_some() && row_play.is_none())
                                    .cloned()
                                    .unwrap_or_else(|| data.action.clone());
                                badge(hint, "activate", label)
                            }))
                            .children(row_enqueue.map(|hint| badge(hint, "enqueue", tr("ui-enqueue").into())))
                            .into_any_element(),
                    );
                }
            }
        }

        if fading {
            crate::debug::animate(window, cx, "service results");
        }
        if self.visible_service_rows != visible {
            self.visible_service_rows.clone_from(&visible);
            cx.emit(ServiceCovers(visible));
        }
        self.highlight = highlight;
        if !self.row_opacity.done(frame.now) {
            crate::debug::animate(window, cx, "popup results");
        }
        div()
            .opacity(self.row_opacity.value(frame.now))
            .w(px(width))
            .h(px(height))
            .relative()
            .children(
                highlight.map(|row| {
                    row.paint(frame.now, palette.white(0.12), window, cx).left(px(LIST_PAD_X)).w(px(row_width))
                }),
            )
            .children(content)
            .into_any_element()
    }
}

impl Render for SearchPopup {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let frame = Frame::sample(window, cx);
        self.meter.clear();
        let palette = frame.palette;
        let entity: Entity<Self> = cx.entity();
        let surface = Rgba { a: 1.0, ..palette.overlay };
        let selected = self.row(self.selected);
        let action = selected.map(|row| row.action.clone());
        // A lyric hit can also play its track starting at the matched line.
        let from_line = selected.is_some_and(|row| matches!(row.meta, SearchMeta::Timestamp(_)));

        // A breath of the selected cover's colours behind the field: its two
        // colours side by side, fading out downwards. They follow the selection a
        // moment late, so that running through the results does not flash them.
        let wanted =
            selected.map(|row| row.artist_picture.as_ref().and_then(|picture| picture.colors).unwrap_or(row.colors));
        self.glow.follow(wanted.filter(|_| self.command.is_none()), Clock::global(cx), frame.now);
        let glow_shown = self.glow.shown.value(frame.now);
        if !self.glow.shown.done(frame.now) {
            crate::debug::animate(window, cx, "popup glow fade");
        }
        let glow = self.glow.colors.filter(|_| glow_shown > 0.0).map(|glow| {
            if glow.moving(frame.now) {
                crate::debug::animate(window, cx, "popup glow");
            }
            let colors = PanelColors::of(glow.at(frame.now));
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

        let mode_shown = self.mode_shown.value(frame.now);
        if !self.mode_shown.done(frame.now) {
            crate::debug::animate(window, cx, "popup mode");
        }
        let command = self.command.clone();
        let command_mode = command.is_some();
        let show_searching = self.row_opacity.target() < 1.0;
        if !command_mode {
            let summary = if show_searching { tr("ui-searching").into() } else { self.summary.clone() };
            self.summary_label.set(summary, Clock::global(cx));
            if self.summary_label.is_animating(frame.now) {
                crate::debug::animate(window, cx, "popup summary");
            }
        }
        let hints = if self.has_pending_results() {
            pending_hints(&self.shortcuts, &self.related, self.held, self.layout.rows, &self.summary, show_searching)
        } else {
            let mut shortcuts = std::borrow::Cow::Borrowed(&self.shortcuts);
            let mut visible = 0;
            for (slot, flat) in self.layout.quick_picks(self.painted_scroll(frame.now), self.viewport).enumerate() {
                visible += 1;
                if row_shortcut(&self.shortcuts.row_enqueue, slot, self.held).is_some()
                    && self.row(flat).is_some_and(|row| matches!(row.meta, SearchMeta::OpenOnly(_)))
                {
                    shortcuts.to_mut().row_enqueue[slot] = None;
                }
            }
            if self.wheeled && self.layout.hidden_selection(self.selected, self.scroll, self.viewport).is_some() {
                hidden_hints(&shortcuts, self.held, visible)
            } else {
                search_hints(&shortcuts, &self.related, self.held, visible, action, from_line)
            }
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
                if event.modifiers != this.held {
                    this.held = event.modifiers;
                    cx.notify();
                }
            }))
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .overflow_hidden()
            .font_family(frame.font.clone())
            .text_color(palette.text)
            .text_size(px(text::BODY.size))
            .line_height(px(text::BODY.line))
            .children(glow)
            .when_some(command, |popup, content| {
                let picked = cx.entity();
                popup.child(
                    CommandPalette::new(self.input.clone(), content)
                        .when_else(
                            self.mode_shown.done(frame.now) && window.animation_paint_enabled(),
                            |palette| palette.meter(self.meter.clone()),
                            |palette| palette.equalizer(footer_equalizer(window, cx)),
                        )
                        .reveal(mode_shown)
                        .on_pick(move |pick, _, cx| {
                            picked.update(cx, |_, cx| cx.emit(SearchPopupEvent::CommandPicked(pick)))
                        }),
                )
            })
            .when(!command_mode, |popup| {
                let bars = if self.mode_shown.done(frame.now) {
                    self.meter.placeholder(palette.accent)
                } else {
                    self.meter.live(palette.accent, window, cx)
                };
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
                            .child(icon(Icon::Search, 20.0, palette.text_3).opacity(mode_shown))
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
                                    .opacity(mode_shown)
                                    .when(self.shortcuts.offline_filter.is_some(), |summary| {
                                        summary.max_w(gpui::relative(0.36)).truncate()
                                    })
                                    .child(self.summary_label.element(frame.now)),
                            )
                            .when_some(self.shortcuts.offline_filter, |field, filter| {
                                field.child(filter.button(palette, window, cx).opacity(mode_shown))
                            }),
                    )
                    .child(
                        div()
                            .id("search-results")
                            .opacity(mode_shown)
                            .flex_1()
                            .min_h_0()
                            .relative()
                            .overflow_hidden()
                            .on_scroll(cx.listener(Self::on_scroll))
                            .child(sized(move |bounds, window, cx| {
                                entity.update(cx, |this, cx| this.build_list(bounds, window, cx))
                            })),
                    )
                    .child(footer(hints, bars, palette).opacity(mode_shown))
            })
    }
}

/// Mount the bars beside a cached card so a spectrum tick can reuse the card.
#[derive(Clone, Default)]
pub struct FooterMeter {
    slot: crate::sized::LiveSlot<Rgba>,
    tick: Rc<OnceCell<Entity<()>>>,
}

impl Render for FooterMeter {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.overlay()
    }
}

impl FooterMeter {
    /// Forget the previous location when rebuilding the card.
    pub fn clear(&self) {
        self.slot.clear();
    }

    pub(crate) fn placeholder(&self, accent: Rgba) -> AnyElement {
        self.slot.placeholder(accent).w(px(EQUALIZER_WIDTH)).h(px(EQUALIZER_HEIGHT)).flex_none().into_any_element()
    }

    /// Draw after the cached card, with the clip and colour of its footer.
    pub fn overlay(&self) -> AnyElement {
        let meter = self.clone();
        self.slot.overlay(move |accent, window, cx| meter.live(accent, window, cx))
    }

    // Under a modal or during a fade, draw at the original depth and opacity.
    fn live(&self, accent: Rgba, window: &Window, cx: &App) -> AnyElement {
        if !window.animation_paint_enabled() {
            return footer_bars(footer_equalizer(window, cx), accent);
        }
        let signal = self.tick.clone();
        gpui::canvas(
            move |_, window, cx| {
                let tick = signal.get_or_init(|| cx.new(|_| ())).clone();
                let first = window.with_animation_signal(&tick, |window| footer_equalizer(window, cx));
                (tick, first)
            },
            move |bounds, (tick, first), window, cx| {
                let paint = move |levels, window: &mut Window| paint_footer_bars(bounds, levels, accent, window);
                window.paint_animation_for(
                    Some(&tick),
                    cx,
                    |window, _| paint(first, window),
                    move |window, cx| paint(footer_equalizer(window, cx), window),
                );
            },
        )
        .w(px(EQUALIZER_WIDTH))
        .h(px(EQUALIZER_HEIGHT))
        .flex_none()
        .into_any_element()
    }
}

// Match the footer's flex row. GPUI rounds absolute lengths to device
// pixels before placing the five bars along the bottom of the slot.
fn paint_footer_bars(bounds: Bounds<Pixels>, levels: [f32; EQUALIZER_BARS], accent: Rgba, window: &mut Window) {
    let width = window.pixel_snap(px(EQUALIZER_BAR));
    let stride = width + window.pixel_snap(px(EQUALIZER_BAR_GAP));
    let radius = px(EQUALIZER_BAR / 2.).min(width / 2.);
    let edge = gpui::Hsla { a: 0., ..accent.into() };
    let mut x = bounds.left();
    for share in levels {
        let height = window.pixel_snap(px((share * EQUALIZER_HEIGHT).max(EQUALIZER_BAR)));
        let bar = Bounds::new(gpui::point(x, bounds.bottom() - height), gpui::size(width, height));
        window.paint_quad(gpui::fill(bar, accent).corner_radii(radius).border_color(edge));
        x += stride;
    }
}

pub(crate) fn footer_bars(equalizer: [f32; EQUALIZER_BARS], accent: Rgba) -> AnyElement {
    // A quiet bar is a round dot, never shorter than it is wide.
    let bars = equalizer.map(|share| {
        div()
            .w(px(EQUALIZER_BAR))
            .h(px((share * EQUALIZER_HEIGHT).max(EQUALIZER_BAR)))
            .flex_none()
            .rounded(px(EQUALIZER_BAR / 2.0))
            .bg(accent)
    });
    div()
        .w(px(EQUALIZER_WIDTH))
        .h(px(EQUALIZER_HEIGHT))
        .flex()
        .flex_none()
        .items_end()
        .gap(px(EQUALIZER_BAR_GAP))
        .children(bars)
        .into_any_element()
}

/// A popup footer with the live equalizer and shortcuts in display order.
/// Each shortcut gives its priority (lowest rank stays longest), keys and label.
/// Reserve space for both readings of a key whose action changes with focus.
pub fn shortcut_footer(
    shortcuts: &[(u8, &str, &'static str)],
    alternate: Option<(&str, &'static str)>,
    meter: &FooterMeter,
    overlay: bool,
    palette: crate::tint::Palette,
    window: &Window,
    cx: &App,
) -> gpui::Div {
    let hints = shortcuts
        .iter()
        .map(|&(rank, keys, label)| {
            let caps = keys.split_whitespace().map(|key| HintKey::cap(key.to_owned().into())).collect();
            let mut hint = FooterHint::new(rank, caps, label);
            hint.alternate = alternate.filter(|(key, _)| *key == keys).map(|(_, text)| text);
            hint
        })
        .collect();
    let bars = if overlay { meter.placeholder(palette.accent) } else { meter.live(palette.accent, window, cx) };
    footer(FooterHints { hints, name_rank: 3 }, bars, palette)
}

fn footer_surface(palette: crate::tint::Palette) -> gpui::Div {
    div()
        .flex_none()
        .relative()
        .flex()
        .items_center()
        .px(px(18.0))
        .border_t_1()
        .border_color(palette.white(0.09))
        .bg(palette.black(0.18))
        // Clipping is rectangular, so round the footer inside the popup's border.
        .rounded_b(px(radius::BAR - 1.0))
        .text_size(px(text::SMALL.size))
        .text_color(palette.text_3)
}

/// Replace the shortcut row while a message is active. The scroll area above
/// it only shrinks if the text wraps, so its focus target stays visible.
pub fn message_footer(message: String, action: impl IntoElement, palette: crate::tint::Palette) -> gpui::Div {
    let label = div().flex_1().min_w_0().line_height(px(text::SMALL.line)).text_color(palette.accent_soft);
    let label = if message.starts_with("~/") || std::path::Path::new(&message).is_absolute() {
        label.overflow_hidden().whitespace_nowrap().text_ellipsis_middle()
    } else {
        label.line_clamp(3).text_ellipsis()
    };
    footer_surface(palette)
        .min_h(px(FOOTER))
        .occlude()
        .gap(px(12.))
        .py(px(5.))
        .child(label.child(message))
        .child(action)
}

fn footer(hints: FooterHints, equalizer: AnyElement, palette: crate::tint::Palette) -> gpui::Div {
    footer_surface(palette).h(px(FOOTER)).child(sized(move |bounds, window, cx| {
        footer_row(f32::from(bounds.size.width), &hints, equalizer, palette.text_4, window, cx)
    }))
}

/// A key cap of a footer hint.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum HintKey {
    Icon(Icon),
    Text(SharedString),
}

impl HintKey {
    fn cap(key: SharedString) -> Self {
        match key.as_ref() {
            "escape" => Self::Text("esc".into()),
            "enter" | "Enter" | "Return" | "↵" | "⏎" => Self::Icon(Icon::Enter),
            "shift" | "Shift" | "⇧" => Self::Icon(Icon::Shift),
            _ => Self::Text(key),
        }
    }

    pub(crate) fn kbd(self) -> Kbd {
        match self {
            HintKey::Icon(glyph) => Kbd::icon(glyph),
            HintKey::Text(label) => Kbd::new(label),
        }
    }
}

impl SearchShortcutHint {
    pub(crate) fn caps(&self) -> impl Iterator<Item = HintKey> + '_ {
        self.keys.iter().cloned().map(HintKey::cap)
    }
}

/// A hint of the footer: its keys and what they do, with its rank: the lower, the
/// longer it stays when the footer is short of room. A rank of 0 always stays.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct FooterHint {
    rank: u8,
    keys: Vec<HintKey>,
    label: SharedString,
    /// Use the short label only if it makes room for another action.
    short: Option<&'static str>,
    alternate: Option<&'static str>,
    /// Whether it is dimmed, for a key that does nothing for the selected result.
    dimmed: bool,
    /// More keys that do the same, shown after `keys` only while there is room for
    /// them, with their own rank ([`FooterHint::or`]).
    more: Option<(u8, Vec<HintKey>)>,
}

impl FooterHint {
    pub(crate) fn new(rank: u8, keys: Vec<HintKey>, label: impl Into<SharedString>) -> Self {
        Self { rank, keys, label: label.into(), short: None, alternate: None, dimmed: false, more: None }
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
#[cfg(test)]
fn control_cap(key: &str) -> HintKey {
    HintKey::Text(if cfg!(target_os = "macos") { format!("⌃{key}") } else { format!("Ctrl+{key}") }.into())
}

/// The hints of the footer in the order shown, and the rank of the app's name.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct FooterHints {
    pub(crate) hints: Vec<FooterHint>,
    pub(crate) name_rank: u8,
}

fn row_shortcut(
    shortcuts: &[Option<SearchShortcutHint>; QUICK_PICKS],
    row: usize,
    held: Modifiers,
) -> Option<&SearchShortcutHint> {
    shortcuts.get(row)?.as_ref().filter(|hint| hint.modifiers == held)
}

fn row_action_label(shortcuts: &SearchShortcutHints) -> &'static str {
    tr(if shortcuts.service { "ui-pick-keys" } else { "ui-play-keys" })
}

fn pending_hints(
    shortcuts: &SearchShortcutHints,
    related: &[RelatedHint],
    held: Modifiers,
    rows: usize,
    summary: &str,
    show_searching: bool,
) -> FooterHints {
    // While the library still shows "no matches", keep its footer in place.
    // Dropping Open for a frame restarts the label fade on every keystroke.
    if !shortcuts.service && rows == 0 && !summary.is_empty() && !show_searching {
        return search_hints(shortcuts, related, held, 0, None, false);
    }
    FooterHints { hints: shortcuts.field.close_hint(0).into_iter().collect(), name_rank: 8 }
}

/// Keep direct row shortcuts available, but don't promise playback or
/// navigation when the next press only brings the selection back.
fn hidden_hints(shortcuts: &SearchShortcutHints, held: Modifiers, rows: usize) -> FooterHints {
    let mut hints = Vec::new();
    for (bindings, label) in
        [(&shortcuts.row_play, row_action_label(shortcuts)), (&shortcuts.row_enqueue, tr("ui-enqueue-keys"))]
    {
        if (0..rows.min(QUICK_PICKS)).any(|row| row_shortcut(bindings, row, held).is_some()) {
            hints.push(FooterHint::new(0, Vec::new(), label));
        }
    }
    let bindings = [&shortcuts.play, &shortcuts.enqueue, &shortcuts.play_next, &shortcuts.show_in_window];
    if let Some(binding) = bindings.into_iter().flatten().next() {
        hints.push(FooterHint::new(0, binding.caps().collect(), tr("ui-reveal")));
    }
    hints.extend(shortcuts.field.close_hint(8));
    FooterHints { hints, name_rank: 5 }
}

fn held_alternate(shortcuts: &SearchShortcutHints, held: Modifiers) -> Option<&SearchShortcutHint> {
    shortcuts.alternate.as_ref()?;
    shortcuts.play_from_line.as_ref().filter(|hint| hint.modifiers == held)
}

/// A held modifier can reveal per-row shortcuts, related facets, or both.
fn search_hints(
    shortcuts: &SearchShortcutHints,
    related: &[RelatedHint],
    held: Modifiers,
    rows: usize,
    action: Option<SharedString>,
    from_line: bool,
) -> FooterHints {
    let active_row = |shortcuts| (0..rows.min(QUICK_PICKS)).any(|row| row_shortcut(shortcuts, row, held).is_some());
    let row_play = active_row(&shortcuts.row_play);
    let row_enqueue = active_row(&shortcuts.row_enqueue);
    let show_related = held.modified() && related.iter().any(|hint| hint.modifiers == held);
    let contextual =
        held.modified() && (show_related || row_play || row_enqueue || held_alternate(shortcuts, held).is_some());
    let mut hints = Vec::new();
    if row_play {
        hints.push(FooterHint::new(0, Vec::new(), row_action_label(shortcuts)));
    }
    if row_enqueue {
        hints.push(FooterHint::new(0, Vec::new(), tr("ui-enqueue-keys")));
    }
    let active_hint = |binding: &Option<SearchShortcutHint>, rank, label: SharedString| {
        binding
            .as_ref()
            .filter(|binding| !contextual || binding.modifiers == held)
            .map(|binding| FooterHint::new(rank, binding.caps().collect(), label))
    };
    if let Some(action) = action {
        hints.extend(active_hint(&shortcuts.play, 0, action));
        if let Some(label) = &shortcuts.alternate {
            hints.extend(active_hint(&shortcuts.play_from_line, if contextual { 0 } else { 1 }, label.clone()));
        } else if from_line {
            hints.extend(active_hint(
                &shortcuts.play_from_line,
                if contextual { 5 } else { 1 },
                tr("ui-from-line").into(),
            ));
        }
        for (binding, rank, label, short) in [
            (&shortcuts.enqueue, 2, "ui-enqueue", "ui-enqueue-short"),
            (&shortcuts.play_next, if contextual { 5 } else { 4 }, "ui-play-next", "ui-play-next-short"),
        ] {
            if let Some(mut hint) = active_hint(binding, rank, tr(label).into()) {
                hint.short = Some(tr(short));
                hints.push(hint);
            }
        }
    }
    if show_related {
        for (index, hint) in related.iter().filter(|hint| hint.modifiers == held).enumerate() {
            let keys = hint.keys.iter().cloned().map(HintKey::Text).collect();
            let rank = u8::try_from(index).unwrap_or(u8::MAX).saturating_add(1);
            hints.push(FooterHint { dimmed: !hint.available, ..FooterHint::new(rank, keys, hint.label.clone()) });
        }
    }
    let (open_rank, open) = if contextual { (6, tr("ui-open")) } else { (3, tr("ui-open-window")) };
    hints.extend(active_hint(&shortcuts.show_in_window, open_rank, open.into()));
    if !contextual {
        if rows > 0 {
            hints.extend(shortcuts.field.select_hint(6));
        }
        hints.extend(shortcuts.field.close_hint(8));
    }
    FooterHints { hints, name_rank: if contextual { 7 } else { 5 } }
}

/// What of the footer fits: which hints, which of them with their more keys, and
/// whether the name does.
#[derive(Clone, Debug, PartialEq)]
struct Fitted {
    compact: bool,
    shown: Vec<bool>,
    more: Vec<bool>,
    name: bool,
    reserved: Option<(usize, f32)>,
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
    let mut fitted = Fitted {
        compact: false,
        shown: vec![false; hints.len()],
        more: vec![false; hints.len()],
        name: false,
        reserved: None,
    };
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
const FOOTER_NAME: &str = "honeyamp";

// Equalizer frames and accent transitions do not change the widths of shortcut labels.
struct FooterLayout {
    font: gpui::Font,
    width: f32,
    hints: FooterHints,
    fitted: Fitted,
}

impl FooterLayout {
    fn matches(&self, font: &gpui::Font, width: f32, hints: &FooterHints) -> bool {
        self.width == width && self.font == *font && self.hints == *hints
    }
}

/// The footer's content `width` wide: the equalizer with the name of the app at the
/// left, the key hints at the right. What does not fit is left out by rank (the
/// usual hints: the arrows, then the name, then the others; the action of Return
/// always stays). Nothing ever overlaps.
pub(crate) fn footer_row(
    width: f32,
    hints: &FooterHints,
    equalizer: AnyElement,
    dim: Rgba,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let cache = window.use_keyed_state("footer-layout", cx, |_, _| None::<FooterLayout>);
    let style = window.text_style();
    let font = style.font();
    if !cache.read(cx).as_ref().is_some_and(|layout| layout.matches(&font, width, hints)) {
        let fitted = measure_footer(width, hints, window);
        cache.update(cx, |layout, _| *layout = Some(FooterLayout { font, width, hints: hints.clone(), fitted }));
    }
    let fitted = &cache.read(cx).as_ref().expect("measured footer").fitted;
    footer_content(width, hints, equalizer, dim, fitted)
}

fn measure_footer(width: f32, hints: &FooterHints, window: &Window) -> Fitted {
    let style = window.text_style();
    let measure = |text: &SharedString, size: f32| {
        let run = style.to_run(text.len());
        let line = window.text_system().shape_line(text.clone(), px(size), &[run], None);
        f32::from(line.width).ceil() + 1.0
    };
    fit_labels(width, hints, measure)
}

fn fit_labels(width: f32, hints: &FooterHints, measure: impl Fn(&SharedString, f32) -> f32) -> Fitted {
    // A cap is at least 20 wide: an icon of 11 or a label of 11 with 5 on each side.
    let cap = |key: &HintKey| match key {
        HintKey::Icon(_) => 21.0,
        HintKey::Text(label) => (measure(label, 11.0) + 10.0).max(20.0),
    };
    let keys_width = |keys: &[HintKey]| -> f32 { keys.iter().map(|key| cap(key) + HINT_INNER_GAP).sum() };
    let mut reserved = None;
    let mut measured: Vec<(u8, f32)> = hints
        .hints
        .iter()
        .enumerate()
        .map(|(index, hint)| {
            let mut width = measure(&hint.label, text::SMALL.size);
            if let Some(other) = hint.alternate {
                width = width.max(measure(&other.into(), text::SMALL.size));
                reserved = Some((index, width));
            }
            (hint.rank, keys_width(&hint.keys) + width)
        })
        .collect();
    let more: Vec<(usize, u8, f32)> = hints
        .hints
        .iter()
        .enumerate()
        .filter_map(|(index, hint)| hint.more.as_ref().map(|(rank, keys)| (index, *rank, keys_width(keys))))
        .collect();
    let name_width = measure(&FOOTER_NAME.into(), text::SMALL.size) + EQUALIZER_GAP;
    let name = (hints.name_rank, name_width);
    let full = Fitted { reserved, ..fit(&measured, &more, name, width) };
    let missing = |fitted: &Fitted| {
        hints.hints.iter().zip(&fitted.shown).filter(|(hint, shown)| hint.short.is_some() && !**shown).count()
    };
    if missing(&full) == 0 {
        return full;
    }
    for (hint, (_, size)) in hints.hints.iter().zip(&mut measured) {
        if let Some(short) = hint.short {
            *size = keys_width(&hint.keys) + measure(&short.into(), text::SMALL.size);
        }
    }
    let compact = fit(&measured, &more, name, width);
    if missing(&compact) < missing(&full) { Fitted { compact: true, reserved, ..compact } } else { full }
}

fn footer_content(width: f32, hints: &FooterHints, equalizer: AnyElement, dim: Rgba, fitted: &Fitted) -> AnyElement {
    let with_name = fitted.name;
    let left = div()
        .flex()
        .flex_1()
        .min_w_0()
        .overflow_hidden()
        .items_center()
        .gap(px(EQUALIZER_GAP))
        .child(equalizer)
        .when(with_name, |left| left.child(div().flex_none().child(FOOTER_NAME)));
    let shown = hints
        .hints
        .iter()
        .zip(fitted.shown.iter().copied())
        .zip(fitted.more.iter().copied())
        .enumerate()
        .filter(|(_, ((_, shown), _))| *shown);
    // Keep a label's animation state even if an earlier hint stops fitting.
    let hints = shown.map(|(index, ((hint, _), with_more))| {
        let more = hint.more.as_ref().filter(|_| with_more).map(|(_, keys)| keys.clone()).unwrap_or_default();
        let label = hint.short.filter(|_| fitted.compact).map_or_else(|| hint.label.clone(), SharedString::from);
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(HINT_INNER_GAP))
            .when(hint.dimmed, |hint| hint.text_color(dim))
            .when(!hint.keys.is_empty(), |row| {
                row.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(HINT_INNER_GAP))
                        .when(hint.dimmed, |keys| keys.opacity(0.4))
                        .children(hint.keys.iter().cloned().chain(more).map(HintKey::kbd)),
                )
            })
            .child({
                let text = crate::fades::LiveLabel::new(("footer-hint", index), label);
                if let Some((_, width)) = fitted.reserved.filter(|(slot, _)| *slot == index) {
                    div().w(px(width)).flex_none().child(text).into_any_element()
                } else {
                    text.into_any_element()
                }
            })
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
    let scale = crate::scale::factor();
    let mut size = window_size().map(|value| value * scale);
    size.width = size.width.min(screen.size.width);
    size.height = size.height.min(screen.size.height);
    let x = screen.origin.x + (screen.size.width - size.width) / 2.0;
    let y = screen.origin.y + screen.size.height * SCREEN_POSITION - px(MARGIN_TOP * scale);
    let y = y.min(screen.bottom() - size.height);
    Bounds { origin: gpui::point(x, y.max(screen.origin.y)), size }
}

/// Window options for a search window of `kind`.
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
    window.set_window_title(tr("ui-search-window"));
    #[cfg(target_os = "macos")]
    window.set_native_titlebar_visibility(false);
}

/// How far below its place the popup starts as it fades in (and ends as it fades
/// out), in logical pixels: it rises into place. Reduced motion leaves only the fade.
pub(crate) fn popup_rise(shown: f32, reduced: bool) -> f32 {
    if reduced { 0.0 } else { (1.0 - shown) * 6.0 }
}

/// The popup's drop shadow, also under the command palette and the About card of the
/// main window.
pub fn popup_shadow() -> Vec<gpui::BoxShadow> {
    theme::drop_shadow(SHADOW_Y, SHADOW_BLUR, -SHADOW_INSET, SHADOW_ALPHA)
}

/// The same drop shadow behind a card of settled size.
pub fn popup_shadow_layer(shadow: &theme::SoftShadow, corner: f32) -> gpui::Div {
    shadow.drop_layer(corner, SHADOW_Y, SHADOW_BLUR, -SHADOW_INSET, SHADOW_ALPHA)
}

// Use a native shadow during a resize so each new height doesn't need its own texture.
pub(crate) fn shade_popup(card: gpui::Div, shadow: Option<&theme::SoftShadow>) -> gpui::Div {
    match shadow {
        Some(shadow) => card.child(popup_shadow_layer(shadow, radius::BAR)),
        None => card.shadow(popup_shadow()),
    }
}

/// The search popup and command palette share the same frame and clipping.
pub(crate) fn popup_surface(
    content: impl IntoElement,
    fade: crate::fades::CardFade,
    palette: &crate::tint::Palette,
) -> gpui::Div {
    div()
        .size_full()
        .rounded(px(radius::BAR))
        .bg(Rgba { a: 1.0, ..palette.overlay })
        .border_1()
        .border_color(palette.white(0.14))
        .overflow_hidden()
        .child(div().size_full().opacity(fade.content).child(content))
}

/// The root of the popup's window: the popup, as tall as its results need, with its
/// shadow in the transparent room around it. A click in that room dismisses the
/// popup ([`SearchPopupEvent::Dismissed`]), as a click outside the window would.
///
/// The popup fades in as it rises a few pixels into place, and fades out when hidden;
/// its height follows its results smoothly instead of jumping as they change.
pub fn window_content(
    popup: &Entity<SearchPopup>,
    gnome_overlay: bool,
    toast: Option<gpui::AnyElement>,
    controls: Option<gpui::AnyElement>,
    window: &mut Window,
    cx: &mut App,
) -> gpui::Div {
    popup_content(popup, gnome_overlay, false, toast, controls, window, cx)
}

/// In the player the search card shares the palette's bounds and motion.
pub fn embedded_content(
    popup: &Entity<SearchPopup>,
    toast: Option<gpui::AnyElement>,
    controls: Option<gpui::AnyElement>,
    window: &mut Window,
    cx: &mut App,
) -> gpui::Div {
    popup_content(popup, false, true, toast, controls, window, cx)
}

fn popup_content(
    popup: &Entity<SearchPopup>,
    gnome_overlay: bool,
    embedded: bool,
    toast: Option<gpui::AnyElement>,
    controls: Option<gpui::AnyElement>,
    window: &mut Window,
    cx: &mut App,
) -> gpui::Div {
    let frame = Frame::begin(window, cx);
    let clock = Clock::global(cx);
    let now = frame.now;
    let viewport_height = f32::from(window.viewport_size().height);
    let (top, width, available) = if embedded {
        crate::command_palette::overlay_layout(window)
    } else {
        let top = if gnome_overlay { (viewport_height * SCREEN_POSITION).max(MARGIN_TOP) } else { MARGIN_TOP };
        let width = (f32::from(window.viewport_size().width) - 24.0).clamp(1.0, POPUP_SIZE.0);
        (top, width, viewport_height - top - MARGIN_BOTTOM)
    };
    let controls_height = if controls.is_some() { 48.0 } else { 0.0 };
    let mut room = available - controls_height;
    if gnome_overlay || embedded {
        room = room.min(POPUP_SIZE.1);
    }
    let view = popup.read(cx);
    let wanted = view.height_in(room.max(FIELD + FOOTER));
    let mut height = view.height.get().unwrap_or_else(|| Spring::rest(wanted));
    if view.presence.value(now) < 0.1 && !view.hiding {
        // The compositor can size the window and recent results can arrive before
        // the card is visible. Once it shows, use the same height transition as typing.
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
    let rise = popup_rise(shown, clock.reduce_motion());
    let fade = crate::fades::CardFade::new(shown);
    let palette = frame.palette;
    // Keep the search results in place while the meter moves. A second layout
    // root would snap fractional viewport edges twice. The palette has its own meter.
    let contents = if window.scale_factor().fract() == 0.0
        && !growing
        && shown == 1.
        && view.command.is_none()
        && view.mode_shown.done(now)
    {
        popup.clone().cached(gpui::StyleRefinement::default().size_full()).into_any_element()
    } else {
        popup.clone().into_any_element()
    };
    let dismissed = popup.clone();
    div()
        .size_full()
        .when(!embedded, |root| root.when_some(crate::shell::popup_backing(window, cx), |root, tint| root.bg(tint)))
        .when(embedded, |root| root.occlude())
        .pt(px(top + rise))
        .px(px(if embedded { 0.0 } else { MARGIN_X }))
        .flex()
        .flex_col()
        .when(gnome_overlay || embedded, |root| root.items_center())
        .on_mouse_down(gpui::MouseButton::Left, move |_, _, cx| dismissed.update(cx, |popup, cx| popup.dismiss(cx)))
        .child(
            div()
                // The popup itself takes its own clicks.
                .occlude()
                .relative()
                .w_full()
                .flex_none()
                .when(gnome_overlay || embedded, |card| card.max_w(px(width)))
                .h(px(height.value(now).round()))
                .opacity(fade.surface)
                .rounded(px(radius::BAR))
                .map(|card| shade_popup(card, (!growing).then_some(&view.shadow)))
                .child(popup_surface(div().size_full().child(contents).child(view.meter.overlay()), fade, &palette))
                .when_some(toast, |card, toast| {
                    card.child(
                        div()
                            .absolute()
                            .left_0()
                            .right_0()
                            .bottom(px(FOOTER + 8.0))
                            .opacity(fade.content)
                            .flex()
                            .justify_center()
                            .child(toast),
                    )
                }),
        )
        .children(controls.map(|controls| {
            div()
                .w_full()
                .h(px(controls_height))
                .opacity(shown)
                .flex_none()
                .flex()
                .items_end()
                .justify_center()
                .child(controls)
        }))
}

fn service_reveal(clock: &Clock, now: Time) -> Tween {
    let mut reveal = Tween::fixed(0.);
    fade_to(&mut reveal, 1., clock, now);
    reveal
}

#[cfg(test)]
mod tests {
    #[test]
    fn service_rows_fade_between_frames_and_respect_reduced_motion() {
        let mut clock = Clock::new();
        let start = Time(1.);
        let reveal = service_reveal(&clock, start);
        let mid = start.after(Motion::FADE.seconds / 2.);
        assert_eq!(reveal.value(start), 0.);
        assert!(reveal.value(mid) > 0. && reveal.value(mid) < 1.);
        assert_eq!(reveal.value(start.after(1.)), 1.);
        clock.set_reduce_motion(true);
        assert_eq!(service_reveal(&clock, start).value(start), 1.);
    }

    use super::*;

    #[test]
    fn wheel_scroll_keeps_the_first_visible_track_when_favorites_arrive() {
        let before = ListLayout::new(&[vec![false; 10]]);
        let after = ListLayout::new(&[vec![false; 3], vec![false; 10]]);
        let scroll = before.row_span(3).unwrap().0 + 8.;
        for chosen in [None, Some(1)] {
            let (flat, y) = before.service_anchor(chosen, true, scroll, 180.).unwrap();
            assert_eq!((flat, y), (3, -8.));
            let offset = after.anchored_scroll(flat + 3, y, 180.);
            assert_eq!(after.row_span(6).unwrap().0 - offset, -8.);
            assert_eq!(before.service_anchor(chosen, true, 0., 180.), None);
        }
        assert_eq!(before.service_anchor(Some(1), false, scroll, 180.).unwrap().0, 1);
    }

    #[test]
    fn late_collection_rows_preserve_the_selected_catalog_rows_screen_position() {
        let before = ListLayout::new(&[vec![false; 10]]);
        let after = ListLayout::new(&[vec![false; 3], vec![false; 10]]);
        let y = before.row_span(3).unwrap().0 - 50.;
        let offset = after.anchored_scroll(6, y, 180.);
        assert_eq!(after.row_span(6).unwrap().0 - offset, y);
        assert_eq!(before.anchored_scroll(0, y, 900.), 0.);
    }

    #[test]
    fn appending_service_catalog_preserves_selection_and_wheel_position() {
        let previous = ListLayout::new(&[vec![false; 6]]);
        let next = ListLayout::new(&[vec![false; 6], vec![false; 8]]);
        let chosen = selection_after_refresh(Some(13), &[10, 11, 12, 13, 14, 15, 16, 17]);
        assert_eq!(chosen, (3, true));
        assert_eq!(previous.row_span(3), next.row_span(3));
        assert_eq!(next.scroll_after_refresh((3, true), chosen, 54., 170.), 54.);
    }

    #[test]
    fn a_response_restores_rows_from_their_current_opacity() {
        let mut clock = Clock::new();
        let start = clock.now();
        let mut opacity = Tween::fixed(1.0);
        fade_to(&mut opacity, 1.0, &clock, start);
        assert!(opacity.done(start));
        fade_to(&mut opacity, WAITING_OPACITY, &clock, start);
        let response = start.after(Motion::FADE.seconds / 2.0);
        let dimmed = opacity.value(response);
        assert!((WAITING_OPACITY..1.0).contains(&dimmed));
        fade_to(&mut opacity, 1.0, &clock, response);
        assert_eq!(opacity.value(response), dimmed);
        assert_eq!(opacity.value(response.after(1.0)), 1.0);
        clock.set_reduce_motion(true);
        fade_to(&mut opacity, WAITING_OPACITY, &clock, response);
        assert_eq!(opacity.value(response), WAITING_OPACITY);
    }

    #[test]
    fn losing_the_selection_freezes_the_glow_and_reentry_reverses_the_fade() {
        let clock = Clock::new();
        let start = clock.now();
        let red = CoverColors::single(crate::tint::Rgb::hex(0xff0000));
        let blue = CoverColors::single(crate::tint::Rgb::hex(0x0000ff));
        let mut glow = SearchGlow { colors: Some(CoverGlide::new(red)), shown: Tween::fixed(1.0) };
        glow.follow(Some(blue), &clock, start);
        let empty = start.after(crate::motion::FOLLOW_DELAY + Motion::PANEL_TINT.seconds / 2.0);
        let frozen = glow.colors.unwrap().at(empty);
        assert_ne!(frozen, red);
        assert_ne!(frozen, blue);
        glow.follow(None, &clock, empty);
        let back = empty.after(Motion::FADE.seconds / 2.0);
        let opacity = glow.shown.value(back);
        assert!(opacity > 0.0 && opacity < 1.0);
        assert_eq!(glow.shown.value(empty.after(1.0)), 0.0);
        glow.follow(Some(red), &clock, back);
        assert_eq!(glow.shown.value(back), opacity);
        assert_eq!(glow.colors.unwrap().at(back), frozen);
        assert_eq!(glow.colors.unwrap().at(back.after(1.0)), red);
        assert_eq!(glow.shown.value(back.after(1.0)), 1.0);
    }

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

    #[test]
    fn popup_motion_has_the_same_endpoints_in_both_hosts() {
        assert_eq!(popup_rise(0.0, false), 6.0);
        assert_eq!(popup_rise(0.5, false), 3.0);
        assert_eq!(popup_rise(1.0, false), 0.0);
        assert_eq!(popup_rise(0.0, true), 0.0);
    }

    fn related(available: [bool; 4]) -> Vec<RelatedHint> {
        ["Album", "Artist", "Year", "Genre"]
            .iter()
            .zip(available)
            .enumerate()
            .map(|(index, (label, available))| RelatedHint {
                modifiers: Modifiers { platform: true, ..Default::default() },
                keys: vec!["⌘".into(), (index + 1).to_string().into()],
                label: (*label).into(),
                available,
            })
            .collect()
    }

    fn shortcut(keys: &[&str], modifiers: Modifiers) -> Option<SearchShortcutHint> {
        Some(SearchShortcutHint { keys: keys.iter().copied().map(SharedString::from).collect(), modifiers })
    }

    fn selected_shortcuts() -> SearchShortcutHints {
        let platform = Modifiers { platform: true, ..Modifiers::default() };
        SearchShortcutHints {
            field: FieldShortcuts {
                close: shortcut(&["escape"], Modifiers::default()),
                select: vec!["↑".into(), "↓".into()],
                alternate: ["J", "K"]
                    .map(|key| {
                        if cfg!(target_os = "macos") {
                            format!("⌃{key}").into()
                        } else {
                            format!("Ctrl+{key}").into()
                        }
                    })
                    .to_vec(),
                ..Default::default()
            },
            play: shortcut(&["enter"], Modifiers::default()),
            enqueue: shortcut(&["shift", "enter"], Modifiers { shift: true, ..Modifiers::default() }),
            show_in_window: shortcut(&["⌘", "O"], platform),
            play_from_line: shortcut(&["⌘", "enter"], platform),
            ..SearchShortcutHints::default()
        }
    }

    #[test]
    fn a_picture_keeps_its_fade_across_a_republish() {
        let image = || crate::images::render_image(1, 1, vec![0; 4]).expect("one pixel");
        let shown = image();
        let fading = ArtistPicture { image: shown.clone(), colors: None, fade_from: Some(Time(2.0)) };
        // The picture comes again as cached, with no fade of its own: the fade goes on.
        let republished = ArtistPicture { image: shown.clone(), colors: None, fade_from: None };
        assert_eq!(picture_fade(Some(&fading), &republished, true), Some(Time(2.0)));
        assert_eq!(picture_fade(Some(&fading), &republished, false), Some(Time(2.0)));
        // One that was in place stays in place, whatever the new value says.
        let settled = ArtistPicture { image: shown.clone(), colors: None, fade_from: None };
        let again = ArtistPicture { image: shown, colors: None, fade_from: Some(Time(5.0)) };
        assert_eq!(picture_fade(Some(&settled), &again, true), None);
        // Another image fades as it came, if its row is on screen; offscreen it is in place.
        let fresh = ArtistPicture { image: image(), colors: None, fade_from: Some(Time(5.0)) };
        assert_eq!(picture_fade(Some(&fading), &fresh, true), Some(Time(5.0)));
        assert_eq!(picture_fade(None, &fresh, true), Some(Time(5.0)));
        assert_eq!(picture_fade(None, &fresh, false), None);
        let cached = ArtistPicture { image: image(), colors: None, fade_from: None };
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
    fn hidden_selection_keeps_the_same_reveal_hint_beside_direct_shortcuts() {
        let ctrl = Modifiers { control: true, ..Modifiers::default() };
        let mut shortcuts = selected_shortcuts();
        shortcuts.row_play[0] = shortcut(&["ctrl", "1"], ctrl);
        let plain = hidden_hints(&shortcuts, Modifiers::default(), 2);
        let numbered = hidden_hints(&shortcuts, ctrl, 2);
        assert_eq!(plain.hints[0].label.as_ref(), "Scroll to selected result");
        assert_eq!(plain.hints, numbered.hints[1..]);
        assert_eq!(hidden_hints(&shortcuts, ctrl, 0).hints, plain.hints);
        assert_eq!(hidden_hints(&SearchShortcutHints::default(), ctrl, 2).hints.len(), 0);
    }

    #[test]
    fn row_shortcuts_follow_their_effective_binding_and_modifier() {
        let ctrl = Modifiers { control: true, ..Modifiers::default() };
        let ctrl_shift = Modifiers { shift: true, ..ctrl };
        let mut shortcuts = selected_shortcuts();
        shortcuts.row_play[0] = shortcut(&["ctrl", "P"], ctrl);
        shortcuts.row_enqueue[0] = shortcut(&["ctrl", "shift", "P"], ctrl_shift);
        assert_eq!(row_shortcut(&shortcuts.row_play, 0, ctrl).map(|hint| hint.keys[1].as_ref()), Some("P"));
        assert_eq!(row_shortcut(&shortcuts.row_play, 1, ctrl), None, "an unbound row has no badge");
        assert_eq!(row_shortcut(&shortcuts.row_play, QUICK_PICKS, ctrl), None);
        assert_eq!(row_shortcut(&shortcuts.row_play, 0, ctrl_shift), None);
        let action = Some("Play track".into());
        let play = search_hints(&shortcuts, &[], ctrl, 1, action.clone(), false);
        assert_eq!(play.hints, [FooterHint::new(0, Vec::new(), "Play with the keys shown on each row")]);
        let enqueue = search_hints(&shortcuts, &[], ctrl_shift, 1, action, false);
        assert_eq!(enqueue.hints, [FooterHint::new(0, Vec::new(), "Queue with the keys shown on each row")]);
    }

    #[test]
    fn command_prioritizes_the_selected_service_action() {
        let mut shortcuts = selected_shortcuts();
        shortcuts.alternate = Some("Play album".into());
        let held = Modifiers { platform: true, ..Default::default() };
        let hints = search_hints(&shortcuts, &[], held, 1, Some("Open album".into()), false);
        assert_eq!(hints.hints[0].label.as_ref(), "Play album");
        assert!(!hints.hints.iter().any(|hint| hint.label.as_ref() == "Open album"));
    }

    #[test]
    fn service_shortcuts_follow_item_labels_and_never_promise_playback_by_number() {
        let mut shortcuts = selected_shortcuts();
        shortcuts.service = true;
        shortcuts.alternate = Some(String::from("Start radio").into());
        let held = Modifiers { platform: true, ..Default::default() };
        let hints = search_hints(&shortcuts, &[], held, 1, Some("Open".into()), false);
        assert_eq!(hints.hints[0].label.as_ref(), "Start radio");
        let ctrl = Modifiers { control: true, ..Modifiers::default() };
        shortcuts.row_play[0] = shortcut(&["ctrl", "1"], ctrl);
        let direct = search_hints(&shortcuts, &[], ctrl, 1, Some("Open".into()), false);
        for hints in [direct, hidden_hints(&shortcuts, ctrl, 1)] {
            assert_eq!(hints.hints[0].label.as_ref(), tr("ui-pick-keys"));
        }
    }

    #[test]
    fn holding_command_lists_what_the_result_belongs_to() {
        let shortcuts = selected_shortcuts();
        let held = Modifiers { platform: true, ..Default::default() };
        let hints =
            search_hints(&shortcuts, &related([false, true, false, false]), held, 1, Some("Play".into()), false);
        let labels: Vec<&str> = hints.hints.iter().map(|hint| hint.label.as_ref()).collect();
        assert_eq!(labels, ["Album", "Artist", "Year", "Genre", "Open"]);
        let dimmed: Vec<bool> = hints.hints.iter().map(|hint| hint.dimmed).collect();
        assert_eq!(dimmed, [true, false, true, true, false], "what it lacks stays in place, dimmed");
        assert_eq!(hints.hints[1].keys, [HintKey::Text("⌘".into()), HintKey::Text("2".into())]);
        let line = search_hints(&shortcuts, &related([true; 4]), held, 1, Some("Play track".into()), true);
        assert_eq!(line.hints[0].label.as_ref(), "From the line");
        assert_eq!(line.hints[0].keys, [HintKey::Text("⌘".into()), HintKey::Icon(Icon::Enter)]);
        let usual =
            search_hints(&shortcuts, &related([true; 4]), Modifiers::default(), 1, Some("Play album".into()), false);
        assert!(usual.hints.iter().all(|hint| !matches!(hint.label.as_ref(), "Album" | "From the line")));
    }

    #[test]
    fn remapped_hints_use_the_supplied_caps_and_unbound_actions_disappear() {
        let alt = Modifiers { alt: true, ..Modifiers::default() };
        let ctrl = Modifiers { control: true, ..Modifiers::default() };
        let mut shortcuts = SearchShortcutHints {
            play_next: shortcut(&["ctrl", "P"], ctrl),
            show_in_window: shortcut(&["ctrl", "O"], ctrl),
            ..SearchShortcutHints::default()
        };
        shortcuts.row_play[0] = shortcut(&["ctrl", "1"], ctrl);
        let action = Some("Play album".into());
        let mut related = related([true; 4]);
        related[1].modifiers = alt;
        let usual = search_hints(&shortcuts, &related, Modifiers::default(), 1, action.clone(), true);
        let labels: Vec<&str> = usual.hints.iter().map(|hint| hint.label.as_ref()).collect();
        assert_eq!(labels, ["Play next", "Open in window"]);
        assert_eq!(usual.hints[0].keys, [HintKey::Text("ctrl".into()), HintKey::Text("P".into())]);
        let picks = search_hints(&shortcuts, &related, ctrl, 1, action.clone(), false);
        assert!(picks.hints.iter().any(|hint| hint.label.as_ref() == "Play with the keys shown on each row"));
        assert!(picks.hints.iter().any(|hint| hint.label.as_ref() == "Open"));
        assert!(picks.hints.iter().all(|hint| hint.label.as_ref() != "Album"));
        let facets = search_hints(&shortcuts, &related, alt, 1, action, false);
        let labels: Vec<&str> = facets.hints.iter().map(|hint| hint.label.as_ref()).collect();
        assert_eq!(labels, ["Artist"]);
    }

    #[test]
    fn changing_the_enter_action_never_moves_the_other_shortcuts() {
        let fitted = |width, label: &'static str, other: &'static str| {
            let mut enter = FooterHint::new(0, vec![HintKey::Icon(Icon::Enter)], label);
            enter.alternate = Some(other);
            let hints = FooterHints {
                hints: vec![enter, FooterHint::new(4, vec![], "Save preset"), FooterHint::new(2, vec![], "Close")],
                name_rank: 3,
            };
            fit_labels(width, &hints, |text, _| text.len() as f32 * 8.)
        };
        for width in 180..480 {
            let edit = fitted(width as f32, "Edit", "Select");
            let select = fitted(width as f32, "Select", "Edit");
            assert_eq!(edit.reserved, Some((0, 48.)));
            assert_eq!(edit, select);
        }
    }

    #[test]
    fn shorten_queue_labels_only_when_another_queue_action_fits() {
        let mut shortcuts = selected_shortcuts();
        shortcuts.play_next = shortcut(&["ctrl", "enter"], Modifiers { control: true, ..Default::default() });
        let hints = search_hints(&shortcuts, &[], Modifiers::default(), 1, Some("Play playlist".into()), false);
        let measured = |width| fit_labels(width, &hints, |text, _| text.chars().count() as f32 * 10.);
        let full = measured(900.);
        assert!(!full.compact);
        let compact = measured(700.);
        assert!(compact.compact);
        assert!(compact.shown[..4].iter().all(|visible| *visible));
        assert_eq!(hints.hints[2].keys, [HintKey::Text("ctrl".into()), HintKey::Icon(Icon::Enter)]);
        assert!(!measured(200.).compact);
    }

    #[test]
    fn footer_layout_depends_on_width_font_and_shortcuts() {
        let font = gpui::font("sans");
        let mut hints = FooterHints { hints: vec![], name_rank: 3 };
        let layout = FooterLayout {
            font: font.clone(),
            width: 300.,
            hints: hints.clone(),
            fitted: fit(&[], &[], (3, 60.), 300.),
        };
        assert!(layout.matches(&font, 300., &hints));
        assert!(!layout.matches(&font, 299., &hints));
        assert!(!layout.matches(&gpui::font("mono"), 300., &hints));
        hints.hints.push(FooterHint::new(1, vec![], "Open"));
        assert!(!layout.matches(&font, 300., &hints));
    }

    #[test]
    fn the_footer_never_overlaps() {
        let shortcuts = selected_shortcuts();
        let action = Some("Play album".into());
        let hints = search_hints(
            &shortcuts,
            &related([true; 4]),
            Modifiers { platform: true, ..Default::default() },
            1,
            action.clone(),
            true,
        );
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
        let usual = search_hints(&shortcuts, &[], Modifiers::default(), 1, action, false);
        let sized: Vec<(u8, f32)> = usual.hints.iter().map(|hint| (hint.rank, 200.0)).collect();
        assert!(fit(&sized, &[], (usual.name_rank, 70.0), 100.0).shown[0]);
    }

    #[test]
    fn stay_open_hint_is_independent_of_the_enter_label() {
        let shortcuts = selected_shortcuts();
        for stay_open in [true, false] {
            let hints = crate::command_palette::footer_hints(
                "Execute".into(),
                crate::command_palette::PaletteMode::Commands,
                stay_open,
                &shortcuts.field,
            );
            assert_eq!(hints.hints.iter().any(|hint| hint.label.as_ref() == tr("ui-run-open")), stay_open);
        }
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
        let palette = crate::command_palette::footer_hints(
            "Run".into(),
            crate::command_palette::PaletteMode::Keys,
            true,
            &selected_shortcuts().field,
        );
        let select = palette.hints.iter().find(|hint| hint.label.as_ref() == "Select").expect("listed");
        let (rank, keys) = select.more.clone().expect("Control keys");
        assert!(rank > select.rank);
        assert_eq!(keys, [control_cap("J"), control_cap("K")]);
        // Short of room, Close goes before them.
        let close = palette.hints.iter().find(|hint| hint.label.as_ref() == "Close").expect("listed");
        assert!(close.rank > rank);
        // And so do the search's: after Close, before anything else.
        let usual = search_hints(&selected_shortcuts(), &[], Modifiers::default(), 1, Some("Play album".into()), true);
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
    fn result_pages_account_for_headings_and_never_wrap() {
        let layout = layout();
        let (top, _) = layout.row_span(0).unwrap();
        let (_, bottom) = layout.row_span(2).unwrap();
        let height = bottom - top;
        assert_eq!(layout.page_target(0, height, true), 2);
        assert_eq!(layout.page_target(2, height, false), 0);
        assert_eq!(layout.page_target(2, height, true), 3);
        assert_eq!(layout.page_target(3, 10., true), 4);
        assert_eq!(layout.page_target(4, height, true), 4);
        assert_eq!(layout.page_target(0, height, false), 0);
        assert_eq!(ListLayout::new(&[]).page_target(0, height, true), 0);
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
    fn late_covers_preserve_wheel_scroll_even_without_a_keyboard_selection() {
        let layout = layout();
        let top = (0, false);
        assert_eq!(layout.scroll_after_refresh(top, top, 96.0, 130.0), 96.0);
        assert_eq!(layout.scroll_after_refresh((2, true), (2, true), 96.0, 130.0), 96.0);
        assert_eq!(layout.scroll_after_refresh((2, true), top, 96.0, 130.0), 0.0);
        assert!(layout.scroll_after_refresh((2, true), (4, true), 96.0, 130.0) > 96.0);
    }

    #[test]
    fn visible_entries_match_clipping_across_headings_gaps_and_partial_rows() {
        let layout = layout();
        for scroll in 0..=layout.height as usize + 1 {
            let scroll = scroll as f32;
            for viewport in [0., 1.5, ROW, ROW_STACKED + HEADING, layout.height] {
                let expected: Vec<_> = layout
                    .entries
                    .iter()
                    .copied()
                    .filter(|(_, top, height)| top - scroll <= viewport && top - scroll + height >= 0.)
                    .collect();
                assert_eq!(layout.visible_entries(scroll, viewport), expected);
            }
        }
        assert!(ListLayout::default().visible_entries(0., ROW).is_empty());
    }

    #[test]
    fn page_keys_follow_the_drawn_offset_and_digits_follow_complete_rows() {
        let mut clock = Clock::new();
        let layout = ListLayout::new(&[vec![false; 50]]);
        let viewport = 200.;
        let slide = page_slide(0., 180., viewport, &clock, Time(0.)).unwrap();
        let now = Time(0.035);
        let at = slide.value(now);
        assert!(at > 0. && at < 180.);
        let first = layout.quick_picks(at, viewport).next().unwrap();
        assert!(layout.row_span(first).unwrap().0 >= at);
        assert!(layout.row_span(first - 1).unwrap().0 < at);
        assert_eq!(page_slide(at, 0., viewport, &clock, now).unwrap().value(now), at);
        assert!(page_slide(at, 800., viewport, &clock, now).is_none());
        clock.set_reduce_motion(true);
        assert!(page_slide(at, 0., viewport, &clock, now).is_none());
    }

    #[test]
    fn direct_shortcuts_skip_headings_and_both_clipped_edges() {
        let layout = layout();
        let top = layout.row_span(0).unwrap().0;
        let bottom = layout.row_span(4).unwrap().1;
        let complete = |from, to| layout.quick_picks(from, to - from).collect::<Vec<_>>();
        assert_eq!(complete(top, bottom), [0, 1, 2, 3, 4]);
        assert_eq!(complete(top + 1.0, bottom - 1.0), [1, 2, 3]);
        assert!(complete(top, top + ROW - 1.0).is_empty());
        let long = ListLayout::new(&[vec![false; 50]]);
        assert_eq!(long.quick_picks(0.0, long.height).count(), QUICK_PICKS);
    }

    #[test]
    fn empty_search_does_not_offer_selection_or_playback() {
        let hints = search_hints(&selected_shortcuts(), &[], Modifiers::default(), 0, None, false);
        assert_eq!(hints.hints.iter().map(|hint| hint.label.as_ref()).collect::<Vec<_>>(), ["Open in window", "Close"]);
    }

    #[test]
    fn quick_edits_keep_the_no_matches_footer() {
        let shortcuts = selected_shortcuts();
        let related = related([false; 4]);
        for held in [Modifiers::default(), Modifiers { platform: true, ..Default::default() }] {
            let empty = search_hints(&shortcuts, &related, held, 0, None, false);
            assert_eq!(pending_hints(&shortcuts, &related, held, 0, "no matches", false), empty);
        }
    }

    #[test]
    fn loading_and_stale_results_only_offer_close() {
        let mut shortcuts = selected_shortcuts();
        let held = Modifiers::default();
        let close = FooterHints { hints: vec![shortcuts.field.close_hint(0).unwrap()], name_rank: 8 };
        assert_eq!(pending_hints(&shortcuts, &[], held, 0, "", false), close);
        assert_eq!(pending_hints(&shortcuts, &[], held, 0, "no matches", true), close);
        assert_eq!(pending_hints(&shortcuts, &[], held, 1, "1 match", false), close);
        shortcuts.service = true;
        assert_eq!(pending_hints(&shortcuts, &[], held, 0, "no matches", false), close);
    }

    #[test]
    fn menu_uses_window_coordinates_and_skips_offscreen_rows() {
        let bounds = Bounds::new(gpui::point(px(100.0), px(70.0)), gpui::size(px(500.0), px(100.0)));
        let at = |top| menu_anchor(bounds, top, 40.0).map(|point| point.y);
        assert_eq!(at(-40.0), None);
        assert_eq!(at(-20.0), Some(px(80.0)));
        assert_eq!(at(20.0), Some(px(110.0)));
        assert_eq!(at(80.0), Some(px(160.0)));
        assert_eq!(at(100.0), None);
    }

    #[test]
    fn enter_reveals_any_clipped_row_if_the_viewport_can_show_it() {
        let layout = layout();
        let top = layout.row_span(0).unwrap().0;
        let bottom = layout.row_span(4).unwrap().1;
        assert_eq!(layout.hidden_selection(0, top, ROW), None);
        assert_eq!(layout.hidden_selection(0, top + 1.0, ROW), Some(top));
        assert_eq!(layout.hidden_selection(4, 0.0, ROW_STACKED), Some(bottom - ROW_STACKED));
        assert_eq!(layout.hidden_selection(4, 0.0, ROW_STACKED - 1.0), None);
        assert_eq!(layout.hidden_selection(0, top + ROW, 0.0), None);
        assert_eq!(layout.hidden_selection(5, 0.0, 100.0), None);
    }

    #[test]
    fn shrinking_the_list_keeps_a_visible_selection_clear_of_the_footer() {
        let layout = layout();
        let bottom = layout.row_span(4).unwrap().1;
        assert_eq!(layout.scroll_after_resize(4, 0.0, bottom, bottom - 12.0), 12.0);
        assert_eq!(layout.scroll_after_resize(4, 12.0, bottom - 12.0, bottom - 48.0), 48.0);
        assert_eq!(layout.scroll_after_resize(4, 0.0, bottom - 1.0, bottom - 48.0), 0.0);
        assert_eq!(layout.scroll_after_resize(4, 48.0, bottom - 48.0, layout.height), 0.0);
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
