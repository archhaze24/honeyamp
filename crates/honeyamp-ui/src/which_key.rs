//! The panel that says how a key sequence can go on: after the first key of a
//! binding of several keys, the keys that may follow and what each does.
//!
//! The panel floats at the bottom of the window. The owner decides when it appears
//! (after a short pause, so that someone who types the whole sequence quickly never
//! sees it) and fades it with [`WhichKey::shown`].

use gpui::{App, FontWeight, IntoElement, Rgba, SharedString, Window, div, prelude::*, px};

use crate::{
    controls::{Kbd, label_width, palette},
    theme::{self, radius, text},
    tint::Palette,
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
    closing: bool,
}

impl WhichKey {
    /// Space for playback controls below the hint.
    pub const BOTTOM: f32 = theme::size::PLAYER_BAR + theme::size::GAP * 2.0 + 6.0;

    /// A panel for the keys `typed` so far and the `keys` that may follow them.
    pub fn new(typed: impl Into<SharedString>, keys: Vec<NextKey>) -> Self {
        Self { typed: typed.into(), keys, shown: 1.0, closing: false }
    }

    /// Release pointer and wheel input while the hint fades away.
    pub fn closing(mut self, closing: bool) -> Self {
        self.closing = closing;
        self
    }

    /// How far the panel has appeared, from 0 to 1.
    pub fn shown(mut self, shown: f32) -> Self {
        self.shown = shown;
        self
    }
}

type Section = (Option<SharedString>, Vec<NextKey>);

/// Keep groups together when possible. A single long group still uses both
/// columns. Put a short final section below the less populated column.
fn compact_columns(groups: Vec<(SharedString, Vec<NextKey>)>) -> Vec<Vec<Section>> {
    let half = groups.iter().map(|(_, keys)| keys.len()).sum::<usize>().div_ceil(2).max(1);
    let mut columns = vec![vec![], vec![]];
    let mut rows = [0; 2];
    for (name, keys) in groups {
        for chunk in keys.chunks(half) {
            let at = usize::from(rows[1] < rows[0]);
            rows[at] += chunk.len() + usize::from(!name.is_empty());
            columns[at].push(((!name.is_empty()).then(|| name.clone()), chunk.to_vec()));
        }
    }
    columns.retain(|column| !column.is_empty());
    columns
}

impl RenderOnce for WhichKey {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let palette = palette(window, cx);
        let opacity = self.shown.clamp(0.0, 1.0);
        // A column per group, a long group in as few columns as it needs, filled
        // evenly; the heading over its first column.
        let groups = grouped(self.keys);
        let headings = groups.len() > 1 && groups.iter().any(|(name, _)| !name.is_empty());
        let mut wide = Vec::new();
        let mut required = 38.0;
        for (name, entries) in &groups {
            let per_column = entries.len().div_ceil(entries.len().div_ceil(PER_COLUMN).max(1)).max(1);
            for (index, chunk) in entries.chunks(per_column).enumerate() {
                let heading = (index == 0 && !name.is_empty()).then(|| name.clone());
                let width = chunk
                    .iter()
                    .map(|item| {
                        let key = label_width(&item.key, FontWeight::NORMAL, 11.0, window, cx);
                        let label = label_width(&item.label, FontWeight::NORMAL, text::SMALL.size, window, cx);
                        (key + 10.0).max(26.0) + 10.0 + label + if item.more { 24.0 } else { 0.0 }
                    })
                    .fold(0.0_f32, f32::max);
                required += width + if wide.is_empty() { 0.0 } else { 26.0 };
                wide.push(vec![(heading, chunk.to_vec())]);
            }
        }
        let viewport = crate::shell::content_size(window);
        let width = (f32::from(viewport.width) - 24.0).max(1.0);
        let height = (f32::from(viewport.height) - Self::BOTTOM - 12.0).max(60.0);
        let compact = required > width;
        let columns = if compact { compact_columns(groups) } else { wide };
        let pad = if compact { 10.0 } else { 14.0 };
        let gap = if compact { 2.0 } else { 5.0 };
        let column_gap = if compact { 14.0 } else { 26.0 };
        let count = columns.len().max(1) as f32;
        let column_width = ((width - 38.0 - (count - 1.0) * column_gap) / count).floor();
        div().opacity(opacity).child(
            div()
                .flex()
                .flex_col()
                .gap(px(8.0))
                .max_w(px(width))
                .px(px(18.0))
                .py(px(pad))
                .rounded(px(radius::BAR))
                .bg(Rgba { a: 0.96, ..palette.overlay })
                .border_1()
                .border_color(palette.white(0.14))
                .shadow(theme::drop_shadow(18.0, 40.0, -12.0, 0.8))
                .when(!self.closing, |hint| hint.occlude())
                .text_size(px(text::SMALL.size))
                .line_height(px(text::SMALL.line))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .text_color(palette.text_3)
                        .child(Kbd::new(self.typed.clone()))
                        .child(honeyamp_i18n::tr("ui-then")),
                )
                .child(
                    div()
                        .id(SharedString::from(format!("key-continuations-{}", self.typed)))
                        .max_h(px(height - pad * 2.0 - 30.0))
                        .overflow_hidden()
                        .when(!self.closing, |list| list.overflow_y_scroll())
                        .flex()
                        .items_start()
                        .gap(px(column_gap))
                        .children(columns.into_iter().map(|sections| {
                            div()
                                .flex()
                                .flex_none()
                                .flex_col()
                                .gap(px(gap + 3.0))
                                .when(compact, |col| col.w(px(column_width)))
                                .children(
                                    sections
                                        .into_iter()
                                        .map(|section| render_section(section, headings, gap, &palette)),
                                )
                        })),
                ),
        )
    }
}

fn render_section((heading, column): Section, headings: bool, gap: f32, palette: &Palette) -> gpui::Div {
    let heading = headings.then(|| {
        div()
            .h(px(text::TINY.line))
            .text_size(px(text::TINY.size))
            .line_height(px(text::TINY.line))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(palette.text_4)
            .children(heading.map(|heading| SharedString::from(heading.to_uppercase())))
    });
    div().flex().flex_none().flex_col().gap(px(gap)).children(heading).children(column.into_iter().map(|next| {
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(10.0))
            .child(div().min_w(px(26.0)).flex_none().flex().child(Kbd::new(next.key)))
            .child(
                div()
                    .min_w_0()
                    .text_color(if next.more { palette.accent_soft } else { palette.text_2 })
                    .when(next.more, |label| label.font_weight(FontWeight::SEMIBOLD))
                    .child(if next.more { SharedString::from(format!("{} …", next.label)) } else { next.label }),
            )
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compact_hints_balance_groups_and_keep_each_key_once() {
        let group = |name: &'static str, count| {
            (
                name.into(),
                (0..count)
                    .map(|i| NextKey {
                        key: format!("{name}{i}").into(),
                        label: name.into(),
                        more: false,
                        group: name.into(),
                    })
                    .collect(),
            )
        };
        let columns = compact_columns(vec![group("views", 8), group("places", 9), group("other", 1)]);
        assert_eq!(columns[0].len(), 2);
        assert_eq!(columns[1].len(), 1);
        assert_eq!(columns[0][1].1[0].key.as_ref(), "other0");
        let columns = compact_columns(vec![group("other", 13)]);
        let keys: Vec<_> =
            columns.iter().flatten().flat_map(|(_, rows)| rows.iter().map(|key| key.key.as_ref())).collect();
        assert_eq!(keys, (0..13).map(|n| format!("other{n}")).collect::<Vec<_>>());
    }
}
