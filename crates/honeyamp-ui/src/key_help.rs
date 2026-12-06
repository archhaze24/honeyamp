//! A sheet of keys laid over the window: what each key does, in sections.
//!
//! The component draws what it is given; the application builds the sections from
//! its keymap, so the sheet always shows the keys as they are bound.

use gpui::{App, ClickEvent, IntoElement, SharedString, Window, div, prelude::*, px};

use crate::{
    controls::{Kbd, palette},
    theme::{self, Theme, radius, text},
};

/// One line of the sheet: the keys that do one thing, and what it is.
#[derive(Clone, Debug, PartialEq)]
pub struct KeyHelpRow {
    /// The keys, each as written in the keymap, such as `j`, `<Down>` or `g g`.
    pub keys: Vec<SharedString>,
    /// What they do.
    pub label: SharedString,
}

/// A titled group of lines, such as the keys of the queue.
#[derive(Clone, Debug, PartialEq)]
pub struct KeyHelpSection {
    /// The heading.
    pub title: SharedString,
    /// The lines.
    pub rows: Vec<KeyHelpRow>,
}

type CloseHandler = Box<dyn Fn(&mut Window, &mut App)>;

/// The sheet: a dimmed window with the sections in columns on a card in the middle,
/// and a line saying how to close it. A click anywhere calls the close handler.
#[derive(IntoElement)]
pub struct KeyHelp {
    sections: Vec<KeyHelpSection>,
    footer: SharedString,
    on_close: Option<CloseHandler>,
}

/// The widest a column of the sheet gets.
const COLUMN_WIDTH: f32 = 300.0;

impl KeyHelp {
    /// A sheet with these sections. `footer` is the line at the bottom, such as how to
    /// close the sheet.
    pub fn new(sections: Vec<KeyHelpSection>, footer: impl Into<SharedString>) -> Self {
        Self { sections, footer: footer.into(), on_close: None }
    }

    /// Calls `close` when the sheet is clicked.
    pub fn on_close(mut self, close: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_close = Some(Box::new(close));
        self
    }
}

/// Splits sections into `columns` columns of similar height, in order.
fn columns(sections: Vec<KeyHelpSection>, columns: usize) -> Vec<Vec<KeyHelpSection>> {
    let columns = columns.max(1);
    let weight = |section: &KeyHelpSection| section.rows.len() + 2;
    let total: usize = sections.iter().map(weight).sum();
    let per_column = total.div_ceil(columns);
    let mut result: Vec<Vec<KeyHelpSection>> = vec![Vec::new()];
    let mut filled = 0;
    for section in sections {
        let full = result.last().is_some_and(|column| !column.is_empty());
        if full && filled + weight(&section) / 2 > per_column && result.len() < columns {
            result.push(Vec::new());
            filled = 0;
        }
        filled += weight(&section);
        if let Some(column) = result.last_mut() {
            column.push(section);
        }
    }
    result
}

impl RenderOnce for KeyHelp {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let palette = palette(window, cx);
        let theme = Theme::global(cx);
        let width = f32::from(window.viewport_size().width);
        let count = (((width - 120.0) / (COLUMN_WIDTH + 28.0)).floor() as usize).clamp(1, 4);

        let key = |keys: Vec<SharedString>| {
            div().flex().flex_none().flex_wrap().justify_end().gap(px(8.0)).w(px(124.0)).children(keys.into_iter().map(
                |key| {
                    // A sequence of several keys gets one cap per key.
                    div().flex().gap(px(2.0)).children(
                        key.split(' ').map(|part| Kbd::new(SharedString::from(part.to_string()))).collect::<Vec<_>>(),
                    )
                },
            ))
        };
        let column = |sections: Vec<KeyHelpSection>| {
            div().flex().flex_col().gap(px(14.0)).w(px(COLUMN_WIDTH)).children(sections.into_iter().map(|section| {
                div()
                    .flex()
                    .flex_col()
                    .gap(px(5.0))
                    .child(
                        div()
                            .pb(px(2.0))
                            .text_size(px(text::TINY.size))
                            .line_height(px(text::TINY.line))
                            .text_color(palette.text_3)
                            .child(SharedString::from(section.title.to_uppercase())),
                    )
                    .children(section.rows.into_iter().map(|row| {
                        div()
                            .flex()
                            .items_start()
                            .gap(px(12.0))
                            .child(key(row.keys))
                            .child(div().flex_1().min_w_0().text_color(palette.text_2).child(row.label))
                    }))
            }))
        };

        let close = self.on_close.map(std::rc::Rc::new);
        div()
            .id("key-help")
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .bg(palette.black(0.5))
            .font_family(theme.font_family())
            .text_size(px(text::SMALL.size))
            .line_height(px(text::SMALL.line))
            .when_some(close, |sheet, close| sheet.on_click(move |_: &ClickEvent, window, cx| close(window, cx)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(18.0))
                    .p(px(26.0))
                    .rounded(px(radius::BAR))
                    .bg(gpui::Rgba { a: 0.97, ..palette.overlay })
                    .border_1()
                    .border_color(palette.white(0.12))
                    .shadow(theme::drop_shadow(30.0, 80.0, -20.0, 0.6))
                    .child(
                        div()
                            .font_family(theme.display_font_family())
                            .font_weight(gpui::FontWeight::BOLD)
                            .text_size(px(text::TITLE.size))
                            .line_height(px(text::TITLE.line))
                            .text_color(palette.text)
                            .child("Keys"),
                    )
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .gap(px(28.0))
                            .children(columns(self.sections, count).into_iter().map(column).collect::<Vec<_>>()),
                    )
                    .child(div().text_color(palette.text_3).child(self.footer)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn section(title: &str, rows: usize) -> KeyHelpSection {
        KeyHelpSection {
            title: title.into(),
            rows: (0..rows).map(|row| KeyHelpRow { keys: vec!["x".into()], label: row.to_string().into() }).collect(),
        }
    }

    #[test]
    fn sections_spread_over_columns_in_order() {
        let sections = vec![section("a", 10), section("b", 3), section("c", 8), section("d", 2)];
        let split = columns(sections.clone(), 2);
        assert_eq!(split.len(), 2);
        let titles: Vec<Vec<&str>> =
            split.iter().map(|column| column.iter().map(|section| section.title.as_ref()).collect()).collect();
        assert_eq!(titles, vec![vec!["a", "b"], vec!["c", "d"]]);
        assert_eq!(columns(sections.clone(), 1).len(), 1);
        assert!(columns(Vec::new(), 3).iter().all(Vec::is_empty));
        assert!(columns(sections, 9).len() <= 4);
    }
}
