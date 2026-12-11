//! The panel that says how a key sequence can go on: after the first key of a
//! binding of several keys, the keys that may follow and what each does.
//!
//! The panel floats at the bottom of the window. The owner decides when it appears
//! (after a short pause, so that someone who types the whole sequence quickly never
//! sees it) and fades it with [`WhichKey::shown`].

use gpui::{App, FontWeight, IntoElement, Rgba, SharedString, Window, div, prelude::*, px};

use crate::{
    controls::{Kbd, palette},
    motion::Clock,
    theme::{self, radius, text},
};

/// The most entries in a column of the panel.
const PER_COLUMN: usize = 8;

/// A key that may come next and what the sequence then does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NextKey {
    /// The key, as the keyboard names it (`g`, `Shift-→`).
    pub key: SharedString,
    /// What it does: a command, or the name of a group of longer sequences.
    pub label: SharedString,
    /// Whether more keys follow after this one.
    pub more: bool,
    /// The heading of the group the entry is listed under, such as `places` or
    /// `views`; entries of one group stand together, groups in the order they first
    /// come. Empty lists the entry without a heading.
    pub group: SharedString,
}

/// The entries in groups, each group in the order its entries come, the groups in the
/// order they first come.
fn grouped(keys: Vec<NextKey>) -> Vec<(SharedString, Vec<NextKey>)> {
    let mut groups: Vec<(SharedString, Vec<NextKey>)> = Vec::new();
    for key in keys {
        match groups.iter_mut().find(|(name, _)| *name == key.group) {
            Some((_, entries)) => entries.push(key),
            None => groups.push((key.group.clone(), vec![key])),
        }
    }
    groups
}

/// The panel of keys that may follow.
#[derive(IntoElement)]
pub struct WhichKey {
    typed: SharedString,
    keys: Vec<NextKey>,
    shown: f32,
}

impl WhichKey {
    /// A panel for the keys `typed` so far and the `keys` that may follow them.
    pub fn new(typed: impl Into<SharedString>, keys: Vec<NextKey>) -> Self {
        Self { typed: typed.into(), keys, shown: 1.0 }
    }

    /// How far the panel has appeared, from 0 to 1.
    pub fn shown(mut self, shown: f32) -> Self {
        self.shown = shown;
        self
    }
}

impl RenderOnce for WhichKey {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let palette = palette(window, cx);
        let opacity = self.shown.clamp(0.0, 1.0);
        // A column per group, a long group in as few columns as it needs, filled
        // evenly; the heading over its first column.
        let mut columns: Vec<(Option<SharedString>, Vec<NextKey>)> = Vec::new();
        for (name, entries) in grouped(self.keys) {
            let per_column = entries.len().div_ceil(entries.len().div_ceil(PER_COLUMN).max(1)).max(1);
            for (index, chunk) in entries.chunks(per_column).enumerate() {
                let heading = (index == 0 && !name.is_empty()).then(|| name.clone());
                columns.push((heading, chunk.to_vec()));
            }
        }
        let headings = columns.iter().any(|(heading, _)| heading.is_some());
        let lift = if Clock::global(cx).reduce_motion() { 0.0 } else { (1.0 - opacity) * 10.0 };
        div().pt(px(lift)).opacity(opacity).child(
            div()
                .flex()
                .flex_col()
                .gap(px(10.0))
                .px(px(18.0))
                .py(px(14.0))
                .rounded(px(radius::BAR))
                .bg(Rgba { a: 0.96, ..palette.overlay })
                .border_1()
                .border_color(palette.white(0.14))
                .shadow(theme::drop_shadow(18.0, 40.0, -12.0, 0.8))
                .occlude()
                .text_size(px(text::SMALL.size))
                .line_height(px(text::SMALL.line))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .text_color(palette.text_3)
                        .child(Kbd::new(self.typed))
                        .child("then"),
                )
                .child(div().flex().items_start().gap(px(26.0)).children(columns.into_iter().map(
                    |(heading, column)| {
                        let heading = headings.then(|| {
                            div()
                                .h(px(text::TINY.line))
                                .text_size(px(text::TINY.size))
                                .line_height(px(text::TINY.line))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(palette.text_4)
                                .children(heading.map(|heading| SharedString::from(heading.to_uppercase())))
                        });
                        div().flex().flex_col().gap(px(5.0)).children(heading).children(column.into_iter().map(
                            |next| {
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(10.0))
                                    .child(div().min_w(px(26.0)).flex().child(Kbd::new(next.key)))
                                    .child(
                                        div()
                                            .text_color(if next.more { palette.accent_soft } else { palette.text_2 })
                                            .when(next.more, |label| label.font_weight(FontWeight::SEMIBOLD))
                                            .child(if next.more {
                                                SharedString::from(format!("{} …", next.label))
                                            } else {
                                                next.label
                                            }),
                                    )
                            },
                        ))
                    },
                ))),
        )
    }
}
