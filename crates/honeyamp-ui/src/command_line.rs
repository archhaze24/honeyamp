//! The two places text is typed in the main window: the search field of the title
//! bar (with how many things match and a note of a corrected spelling) and the
//! command line, a pill that floats over the content while a `:` command is typed,
//! with the list of [`Suggestions`] above it.
//!
//! Both are frames around a [`TextInput`] that the owner keeps and listens to.

use gpui::{App, Entity, Focusable, IntoElement, MouseButton, Rgba, SharedString, Window, div, prelude::*, px};

use crate::{
    controls::{Kbd, palette},
    icon::{Icon, icon},
    text_input::TextInput,
    theme::{self, text},
};

/// The search field of the title bar: a pill with a magnifying glass, the text,
/// and a hint of the key that focuses it.
#[derive(IntoElement)]
pub struct SearchField {
    input: Entity<TextInput>,
    key_hint: Option<SharedString>,
    width: f32,
    count: Option<SharedString>,
    correction: Option<SharedString>,
}

impl SearchField {
    /// A search field around `input`.
    pub fn new(input: Entity<TextInput>) -> Self {
        Self { input, key_hint: None, width: 200.0, count: None, correction: None }
    }

    /// Shows how many things match what is typed, such as `12`, at the right end of
    /// the field.
    pub fn count(mut self, count: Option<SharedString>) -> Self {
        self.count = count;
        self
    }

    /// Shows a small note before the field that the search looked for something
    /// else than what is typed (a typo or keyboard layout corrected), such as
    /// `radiohead`. The typed text is never changed.
    pub fn correction(mut self, correction: Option<SharedString>) -> Self {
        self.correction = correction;
        self
    }

    /// Shows the key that focuses the field at its right end while it is empty and
    /// not focused.
    pub fn key_hint(mut self, key: impl Into<SharedString>) -> Self {
        self.key_hint = Some(key.into());
        self
    }

    /// Sets the width of the field.
    pub fn width(mut self, width: f32) -> Self {
        self.width = width;
        self
    }
}

impl RenderOnce for SearchField {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let palette = palette(window, cx);
        let (focus, empty) = {
            let input = self.input.read(cx);
            (input.focus_handle(cx), input.text().is_empty())
        };
        let focused = focus.is_focused(window);
        let show_hint = !focused && empty;
        let correction = self.correction.filter(|_| !empty).map(|corrected| {
            div()
                .flex_none()
                .max_w(px(220.0))
                .truncate()
                .text_size(px(text::TINY.size))
                .line_height(px(text::TINY.line))
                .text_color(palette.text_3)
                .child(SharedString::from(format!("corrected to “{corrected}”")))
        });
        let field = div()
            .w(px(self.width))
            .h(px(28.0))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(7.0))
            .px(px(12.0))
            .rounded_full()
            .bg(palette.white(if focused { 0.14 } else { 0.09 }))
            .text_size(px(text::SMALL.size))
            .line_height(px(text::SMALL.line))
            .text_color(palette.text)
            // A click anywhere on the pill goes to the text.
            .on_mouse_down(MouseButton::Left, move |_, window, cx| window.focus(&focus, cx))
            .child(icon(Icon::Search, 13.0, palette.text_3))
            .child(div().flex_1().min_w_0().child(self.input))
            .when_some(self.count.filter(|_| !empty), |field, count| {
                field.child(
                    div()
                        .flex_none()
                        .text_size(px(text::TINY.size))
                        .line_height(px(text::TINY.line))
                        .text_color(palette.text_3)
                        .child(count),
                )
            })
            .when_some(self.key_hint.filter(|_| show_hint), |field, key| field.child(Kbd::new(key).bare()));
        div().flex().flex_none().items_center().gap(px(10.0)).children(correction).child(field)
    }
}

/// The command line: a floating pill with a prompt, the typed command, a
/// completion hint and the key that takes it.
#[derive(IntoElement)]
pub struct CommandLine {
    input: Entity<TextInput>,
    prompt: SharedString,
    shown: f32,
    completion_key: Option<SharedString>,
}

impl CommandLine {
    /// A command line around `input` with a `:` prompt.
    pub fn new(input: Entity<TextInput>) -> Self {
        Self { input, prompt: ":".into(), shown: 1.0, completion_key: Some("tab".into()) }
    }

    /// Sets the prompt shown before the text.
    pub fn prompt(mut self, prompt: impl Into<SharedString>) -> Self {
        self.prompt = prompt.into();
        self
    }

    /// How far the pill has appeared, from 0 to 1: the owner animates it in and
    /// out. Values above 1 (an overshooting curve) lift it a little further.
    pub fn shown(mut self, shown: f32) -> Self {
        self.shown = shown;
        self
    }

    /// Sets the key named at the right end as the one that takes the completion,
    /// or hides the hint.
    pub fn completion_key(mut self, key: Option<SharedString>) -> Self {
        self.completion_key = key;
        self
    }
}

/// A suggestion of the command line: a command or an argument that fits what is
/// typed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Suggestion {
    /// What is typed when it is taken, such as `seek` or `left`.
    pub name: SharedString,
    /// The arguments it takes, such as `<position>`; empty for none.
    pub arguments: SharedString,
    /// What it does.
    pub description: SharedString,
    /// The keys bound to it, as the keyboard names them (`s`, `Shift-→`): shown as key
    /// caps at the right end. Empty for none.
    pub keys: Vec<SharedString>,
}

/// Suggestions shown at a time; the list scrolls to keep the selected one in view.
const SUGGESTIONS_SHOWN: usize = 8;

type PickHandler = std::rc::Rc<dyn Fn(usize, &mut Window, &mut App)>;

/// The list of suggestions that floats over the command line while a command is
/// typed: one row per suggestion, the selected one marked.
#[derive(IntoElement)]
pub struct Suggestions {
    items: Vec<Suggestion>,
    selected: Option<usize>,
    shown: f32,
    on_pick: Option<PickHandler>,
}

impl Suggestions {
    /// A list of `items` with the one at `selected` marked.
    pub fn new(items: Vec<Suggestion>, selected: Option<usize>) -> Self {
        Self { items, selected, shown: 1.0, on_pick: None }
    }

    /// How far the list has appeared, from 0 to 1.
    pub fn shown(mut self, shown: f32) -> Self {
        self.shown = shown;
        self
    }

    /// Calls `handler` with the index of a suggestion when it is clicked.
    pub fn on_pick(mut self, handler: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_pick = Some(std::rc::Rc::new(handler));
        self
    }
}

/// The suggestions shown of `count` with `selected` among them: a window of at most
/// [`SUGGESTIONS_SHOWN`] that keeps the selection in view.
///
/// ```
/// use honeyamp_ui::command_line::shown_window;
///
/// assert_eq!(shown_window(3, None), 0..3);
/// assert_eq!(shown_window(20, Some(0)), 0..8);
/// assert_eq!(shown_window(20, Some(12)), 5..13);
/// assert_eq!(shown_window(20, Some(19)), 12..20);
/// ```
pub fn shown_window(count: usize, selected: Option<usize>) -> std::ops::Range<usize> {
    let end = selected.map_or(0, |selected| selected + 1).max(SUGGESTIONS_SHOWN).min(count);
    end.saturating_sub(SUGGESTIONS_SHOWN)..end
}

impl RenderOnce for Suggestions {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let palette = palette(window, cx);
        let opacity = self.shown.clamp(0.0, 1.0);
        let range = shown_window(self.items.len(), self.selected);
        let (above, below) = (range.start, self.items.len() - range.end);
        let on_pick = self.on_pick;
        let more = |count: usize| {
            div()
                .px(px(12.0))
                .text_size(px(text::TINY.size))
                .line_height(px(text::TINY.line))
                .text_color(palette.text_4)
                .child(SharedString::from(format!("{count} more")))
        };
        div()
            .w(px(560.0))
            .max_w_full()
            .opacity(opacity)
            .flex()
            .flex_col()
            .gap(px(1.0))
            .p(px(6.0))
            .rounded(px(16.0))
            .bg(Rgba { a: 0.96, ..palette.overlay })
            .border_1()
            .border_color(palette.white(0.12))
            .shadow(theme::drop_shadow(18.0, 40.0, -12.0, 0.8))
            .occlude()
            .text_size(px(text::SMALL.size))
            .line_height(px(text::SMALL.line))
            .when(above > 0, |list| list.child(more(above)))
            .children(range.map(|index| {
                let item = &self.items[index];
                let selected = self.selected == Some(index);
                let on_pick = on_pick.clone();
                let hover = palette.white(0.07);
                div()
                    .id(("suggestion", index))
                    .h(px(28.0))
                    .px(px(12.0))
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .rounded(px(10.0))
                    .cursor_pointer()
                    .when(selected, |row| row.bg(palette.white(0.13)))
                    .when(!selected, |row| row.hover(move |style| style.bg(hover)))
                    .when_some(on_pick, |row, on_pick| row.on_click(move |_, window, cx| on_pick(index, window, cx)))
                    .child(
                        div()
                            .flex_none()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(if selected { palette.accent_soft } else { palette.text })
                            .child(item.name.clone()),
                    )
                    .child(div().flex_none().text_color(palette.text_3).child(item.arguments.clone()))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .justify_end()
                            .text_color(palette.text_3)
                            .child(div().truncate().child(item.description.clone())),
                    )
                    // The keys stay whole; the description gives way to them.
                    .when(!item.keys.is_empty(), |row| {
                        row.child(
                            div()
                                .flex()
                                .flex_none()
                                .items_center()
                                .gap(px(4.0))
                                .children(item.keys.iter().cloned().map(Kbd::new)),
                        )
                    })
            }))
            .when(below > 0, |list| list.child(more(below)))
    }
}

impl RenderOnce for CommandLine {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let palette = palette(window, cx);
        let opacity = self.shown.clamp(0.0, 1.0);
        // The pill rises a few pixels into place as it appears.
        let lift = (1.0 - self.shown) * 14.0;
        div().pt(px(lift.max(0.0))).mt(px(lift.min(0.0))).opacity(opacity).child(
            div()
                .h(px(38.0))
                .min_w(px(340.0))
                .max_w(px(560.0))
                .flex()
                .items_center()
                .gap(px(8.0))
                .px(px(16.0))
                .rounded_full()
                // Nearly opaque: nothing blurs the covers under the pill.
                .bg(Rgba { a: 0.96, ..palette.overlay })
                .border_1()
                .border_color(palette.white(0.16))
                .shadow(theme::drop_shadow(18.0, 40.0, -12.0, 0.8))
                // Clicks on the pill do not reach what it floats over.
                .occlude()
                .text_size(px(text::BODY.size))
                .line_height(px(text::BODY.line))
                .text_color(palette.text)
                .child(div().flex_none().text_color(palette.accent).child(self.prompt))
                .child(div().flex_1().min_w_0().child(self.input))
                .when_some(self.completion_key, |pill, key| pill.child(div().pl(px(14.0)).child(Kbd::new(key).bare()))),
        )
    }
}
