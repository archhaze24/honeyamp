//! The sheet of keys: every key binding, by what it does, in a card that looks and
//! moves like the command palette ([`crate::command_palette`]).
//!
//! A large search line with a `?` prompt, the bindings in sections (one per place of
//! the window: everywhere, the grid, an open album…), each line with what it does on the
//! left and its keys as caps on the right, and the palette's footer of key hints. The
//! card is as tall as its lines up to the height it is given, and scrolls beyond.
//!
//! The component draws what it is given; the application builds the sections from its
//! keymap, so the sheet always shows the keys as they are bound, and decides what a
//! search finds: lines it [lights](KeyHelpRow::hits) stand out as the palette's
//! selected row does, and the typed letters are marked in their text.

use std::ops::Range;

use gpui::{App, FontWeight, IntoElement, Rgba, ScrollHandle, SharedString, Window, div, prelude::*, px};

use crate::{
    highlight::highlighted,
    icon::Icon,
    search_popup::{self, FooterHint, FooterHints, HintKey},
    sized::sized,
    theme::{Frame, radius, tabular, text},
};

/// One line of the sheet: the keys that do one thing, and what it is.
#[derive(Clone, Debug, PartialEq)]
pub struct KeyHelpRow {
    /// The key sequences bound to it, each as its caps: `["g", "p"]` for two keys in
    /// turn, `["⌘L"]` for a chord.
    pub keys: Vec<Vec<SharedString>>,
    /// What they do.
    pub label: SharedString,
    /// The byte ranges of `label` that match what was typed, marked.
    pub matches: Vec<Range<usize>>,
    /// The sequences of `keys` the search found, by index: the line is lit, and so are
    /// their caps.
    pub hits: Vec<usize>,
}

/// A titled group of lines, such as the keys of the queue.
#[derive(Clone, Debug, PartialEq)]
pub struct KeyHelpSection {
    /// The heading.
    pub title: SharedString,
    /// The lines.
    pub rows: Vec<KeyHelpRow>,
}

/// The search line at the top of the sheet.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct KeySearch {
    /// What was typed.
    pub text: SharedString,
    /// The keys pressed, as one cap (`⌘L`), in place of text.
    pub chord: Option<SharedString>,
    /// What the search found, at the right: `2 keys`, `not bound`; empty before a search.
    pub note: SharedString,
}

/// The height of the search line, the palette's.
const FIELD: f32 = crate::command_palette::FIELD;
/// The footer, the palette's.
const FOOTER: f32 = 40.0;
const LIST_PAD_TOP: f32 = 4.0;
const LIST_PAD_BOTTOM: f32 = 8.0;
const LIST_PAD_X: f32 = 10.0;
/// A heading, and the first one, which needs no room above it.
const HEADING: f32 = 34.0;
const FIRST_HEADING: f32 = 28.0;
/// A line, as tall as a row of the palette, and the room between lines.
const ROW: f32 = 40.0;
const ROW_GAP: f32 = 2.0;
/// The list while nothing is found: a single quiet line.
const EMPTY: f32 = 48.0;
/// What the search line says before anything is typed.
const PLACEHOLDER: &str = "Search keys and commands, or press a shortcut";

/// The height the sheet needs to show all of `sections`.
///
/// ```
/// use honeyamp_ui::key_help::{KeyHelpRow, KeyHelpSection, height};
///
/// let row = KeyHelpRow { keys: vec![vec!["j".into()]], label: "Down".into(), matches: vec![], hits: vec![] };
/// let one = vec![KeyHelpSection { title: "Grid".into(), rows: vec![row.clone()] }];
/// let two = vec![KeyHelpSection { title: "Grid".into(), rows: vec![row.clone(), row] }];
/// assert_eq!(height(&two) - height(&one), 42.0, "a line and the gap above it");
/// assert!(height(&[]) > 66.0 + 40.0, "an empty list still says so");
/// ```
pub fn height(sections: &[KeyHelpSection]) -> f32 {
    FIELD + list_height(sections) + FOOTER
}

fn list_height(sections: &[KeyHelpSection]) -> f32 {
    if sections.iter().all(|section| section.rows.is_empty()) {
        return EMPTY;
    }
    let lines: f32 = sections
        .iter()
        .enumerate()
        .map(|(index, section)| {
            let rows = section.rows.len() as f32;
            let heading = if index == 0 { FIRST_HEADING } else { HEADING };
            heading + rows * ROW + (rows - 1.0).max(0.0) * ROW_GAP
        })
        .sum();
    LIST_PAD_TOP + lines + LIST_PAD_BOTTOM
}

type CloseHandler = Box<dyn Fn(&mut Window, &mut App)>;

/// The sheet in its card, `height` tall: it fades in while it rises a few pixels into
/// place as `shown` goes from 0 to 1, as the palette does. A press outside the card
/// calls the close handler.
#[derive(IntoElement)]
pub struct KeyHelp {
    sections: Vec<KeyHelpSection>,
    search: KeySearch,
    height: f32,
    shown: f32,
    reduce_motion: bool,
    scroll: Option<ScrollHandle>,
    on_close: Option<CloseHandler>,
}

impl KeyHelp {
    /// A sheet of these sections, `height` tall (at most [`height`] of them is useful),
    /// `shown` from 0 to 1.
    pub fn new(sections: Vec<KeyHelpSection>, height: f32, shown: f32) -> Self {
        Self {
            sections,
            search: KeySearch::default(),
            height,
            shown,
            reduce_motion: false,
            scroll: None,
            on_close: None,
        }
    }

    /// Shows `search` in the search line.
    pub fn search(mut self, search: KeySearch) -> Self {
        self.search = search;
        self
    }

    /// Leaves out the rise, keeping only the fade.
    pub fn reduce_motion(mut self, reduce: bool) -> Self {
        self.reduce_motion = reduce;
        self
    }

    /// Scrolls the lines with `handle`, so that a new search can start them at the top.
    pub fn track_scroll(mut self, handle: &ScrollHandle) -> Self {
        self.scroll = Some(handle.clone());
        self
    }

    /// Calls `close` on a press outside the card.
    pub fn on_close(mut self, close: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_close = Some(Box::new(close));
        self
    }
}

/// A key cap of the sheet: larger and brighter than the palette's hint caps, since the
/// keys are what the sheet is for. A lit cap takes the accent.
fn cap(label: SharedString, lit: bool, palette: crate::tint::Palette, size: f32) -> gpui::Div {
    let ground = if lit { Rgba { a: 0.55, ..palette.accent } } else { palette.white(0.12) };
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .h(px(size))
        .min_w(px(size))
        .px(px(size * 0.28))
        .rounded(px(radius::KEY + 1.0))
        .bg(ground)
        .border_1()
        .border_color(palette.white(if lit { 0.2 } else { 0.06 }))
        .text_size(px(size * 0.52))
        .line_height(px(size * 0.7))
        .font_weight(FontWeight::MEDIUM)
        .text_color(if lit { palette.text } else { Rgba { a: 0.92, ..palette.text } })
        .child(label)
}

/// The footer's hints: clearing and closing, looking up a shortcut, the sheet's own key.
fn hints() -> FooterHints {
    let shortcut = if cfg!(target_os = "macos") { "⌘" } else { "ctrl" };
    FooterHints {
        hints: vec![
            FooterHint::new(0, vec![HintKey::Text("esc".into())], "Clear, then close"),
            FooterHint::new(1, vec![HintKey::Text(shortcut.into())], "Press a shortcut to find it"),
            FooterHint::new(3, vec![HintKey::Icon(Icon::Enter)], "Keys run nothing here"),
            FooterHint::new(2, vec![HintKey::Text("?".into())], "Close"),
        ],
        name_rank: 4,
    }
}

impl RenderOnce for KeyHelp {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let frame = Frame::begin(window, cx);
        let palette = frame.palette;
        let searching = !self.search.text.is_empty() || self.search.chord.is_some();

        let prompt = div()
            .w(px(20.0))
            .flex_none()
            .flex()
            .justify_center()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(palette.accent)
            .child("?");
        let typed = match (&self.search.chord, self.search.text.is_empty()) {
            (Some(chord), _) => div().flex().child(cap(chord.clone(), true, palette, 32.0)).into_any_element(),
            (None, true) => div().truncate().text_color(palette.text_3).child(PLACEHOLDER).into_any_element(),
            (None, false) => div()
                .flex()
                .items_center()
                .min_w_0()
                .child(div().whitespace_nowrap().text_color(palette.text).child(self.search.text.clone()))
                // A caret that stands still: a blinking one would keep the window drawing.
                .child(div().flex_none().ml(px(1.0)).w(px(2.0)).h(px(26.0)).rounded(px(1.0)).bg(palette.accent))
                .into_any_element(),
        };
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
            .child(prompt)
            .child(div().flex_1().min_w_0().overflow_hidden().child(typed))
            .child(
                div()
                    .flex_none()
                    .text_size(px(text::SMALL.size))
                    .line_height(px(text::SMALL.line))
                    .font_features(tabular())
                    .text_color(palette.text_3)
                    .child(self.search.note.clone()),
            );

        let mut lines: Vec<gpui::AnyElement> = Vec::new();
        for (index, section) in self.sections.into_iter().enumerate() {
            let count = section.rows.len();
            lines.push(
                div()
                    .h(px(if index == 0 { FIRST_HEADING } else { HEADING }))
                    .flex_none()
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
                    .child(div().font_features(tabular()).text_color(palette.text_4).child(count.to_string()))
                    .into_any_element(),
            );
            for (row_index, row) in section.rows.into_iter().enumerate() {
                let lit = !row.hits.is_empty();
                let keys =
                    row.keys.into_iter().enumerate().map(|(index, sequence)| {
                        let lit = row.hits.contains(&index);
                        // The keys of a sequence close together, sequences further apart.
                        div().flex().flex_none().gap(px(3.0)).children(
                            sequence.into_iter().map(|label| cap(label, lit, palette, 24.0)).collect::<Vec<_>>(),
                        )
                    });
                lines.push(
                    div()
                        .h(px(ROW))
                        .flex_none()
                        .when(row_index > 0, |line| line.mt(px(ROW_GAP)))
                        .flex()
                        .items_center()
                        .gap(px(16.0))
                        .px(px(12.0))
                        .rounded(px(11.0))
                        .when(lit, |line| line.bg(palette.white(0.12)))
                        // The text gives way to the keys, which stay whole.
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(px(14.0))
                                .line_height(px(20.0))
                                .when(lit, |label| label.font_weight(FontWeight::MEDIUM))
                                .text_color(if lit || !searching { palette.text } else { palette.text_2 })
                                .child(highlighted(row.label, &row.matches, palette.accent_soft)),
                        )
                        .child(div().flex().flex_none().items_center().gap(px(10.0)).children(keys))
                        .into_any_element(),
                );
            }
        }
        let list = if lines.is_empty() {
            div()
                .h(px(EMPTY))
                .flex_none()
                .flex()
                .items_center()
                .px(px(LIST_PAD_X + 12.0))
                .text_size(px(text::SMALL.size))
                .text_color(palette.text_3)
                .child("No key or command fits what is typed")
                .into_any_element()
        } else {
            div()
                .id("key-help-lines")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .when_some(self.scroll.as_ref(), |list, handle| list.track_scroll(handle))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .pt(px(LIST_PAD_TOP))
                        .pb(px(LIST_PAD_BOTTOM))
                        .px(px(LIST_PAD_X))
                        .children(lines),
                )
                .into_any_element()
        };

        let hints = hints();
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
            // card's border.
            .rounded_b(px(radius::BAR - 1.0))
            .text_size(px(text::SMALL.size))
            .text_color(palette.text_3)
            .child(sized(move |bounds, window, _| {
                search_popup::footer_row(
                    f32::from(bounds.size.width),
                    &hints,
                    search_popup::EQUALIZER_REST,
                    accent,
                    dim,
                    window,
                )
            }));

        let shown = self.shown.clamp(0.0, 1.0);
        let rise = if self.reduce_motion { 0.0 } else { (1.0 - shown) * search_popup::POPUP_RISE };
        let close = self.on_close;
        div().pt(px(rise)).w_full().child(
            div()
                .id("key-help")
                .occlude()
                .w_full()
                .h(px(self.height.round()))
                .opacity(shown)
                .rounded(px(radius::BAR))
                .shadow(search_popup::popup_shadow())
                .when_some(close, |card, close| card.on_mouse_down_out(move |_, window, cx| close(window, cx)))
                .child(
                    div()
                        .size_full()
                        .flex()
                        .flex_col()
                        .rounded(px(radius::BAR))
                        .bg(Rgba { a: 1.0, ..palette.overlay })
                        .border_1()
                        .border_color(palette.white(0.14))
                        .overflow_hidden()
                        .font_family(frame.font.clone())
                        .text_color(palette.text)
                        .text_size(px(text::BODY.size))
                        .line_height(px(text::BODY.line))
                        .child(field)
                        .child(list)
                        .child(footer),
                ),
        )
    }
}
