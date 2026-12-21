//! The letter index: a vertical strip of initials beside the grid, for jumping
//! through a long list.

use std::rc::Rc;

use gpui::{App, FontWeight, IntoElement, SharedString, Window, div, prelude::*, px};

use crate::{controls::palette, theme::text};

/// Height of an entry. With less room per entry the strip shows only every second
/// one, or every third, and so on.
const ENTRY: f32 = 18.0;

type SelectHandler = Rc<dyn Fn(usize, &mut Window, &mut App)>;

/// A vertical strip of entries, spread over the available height, one of them
/// marked as current.
#[derive(IntoElement)]
pub struct LetterIndex {
    entries: Vec<SharedString>,
    current: Option<usize>,
    height: f32,
    on_select: Option<SelectHandler>,
}

impl LetterIndex {
    /// Full width of the strip in logical pixels.
    pub const WIDTH: f32 = 24.0;

    /// An index with the given entries: letters, or a short label for a range
    /// such as `А–Я`.
    pub fn new(entries: impl IntoIterator<Item = impl Into<SharedString>>) -> Self {
        Self {
            entries: entries.into_iter().map(Into::into).collect(),
            current: None,
            height: f32::MAX,
            on_select: None,
        }
    }

    /// Marks an entry as the one the list is at.
    pub fn current(mut self, current: Option<usize>) -> Self {
        self.current = current;
        self
    }

    /// Tells the strip how high it is, so that it can thin out its entries when
    /// they would not fit.
    pub fn height(mut self, height: f32) -> Self {
        self.height = height;
        self
    }

    /// Calls `handler` with the index of an entry when it is clicked.
    pub fn on_select(mut self, handler: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_select = Some(Rc::new(handler));
        self
    }
}

/// Evenly spaced slots stay put while scrolling. Replace just the nearest
/// label with the current initial when there isn't room for every letter.
fn shown_entries(count: usize, height: f32, current: Option<usize>) -> Vec<usize> {
    let slots = count.min(((height / ENTRY) as usize).max(1));
    if slots == 0 {
        return Vec::new();
    }
    let spread = |index: usize, from: usize, to: usize| {
        let span = (from - 1).max(1);
        (index * (to - 1) + span / 2) / span
    };
    let mut entries: Vec<_> = (0..slots).map(|slot| spread(slot, slots, count)).collect();
    if let Some(index) = current.filter(|&index| index < count) {
        entries[spread(index, count, slots)] = index;
    }
    entries
}

impl RenderOnce for LetterIndex {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let palette = palette(window, cx);
        let entries = shown_entries(self.entries.len(), self.height, self.current);
        let current = self.current;
        let on_select = self.on_select;
        div()
            .w(px(Self::WIDTH))
            .h_full()
            .flex()
            .flex_col()
            .flex_none()
            .items_center()
            .justify_between()
            .text_size(px(text::TINY.size))
            .line_height(px(18.0))
            .font_weight(FontWeight::SEMIBOLD)
            .children(entries.into_iter().enumerate().map(|(slot, index)| {
                let label = self.entries[index].clone();
                let target = f32::from(Some(index) == current);
                let state =
                    window.use_keyed_state(("letter-active", slot), cx, |_, _| crate::motion::Tween::fixed(target));
                let active = state.update(cx, |fade, cx| {
                    let clock = crate::motion::Clock::global(cx);
                    let now = clock.now();
                    if fade.target() != target {
                        *fade = clock.tween_at(now, fade.value(now), target, crate::motion::Motion::FADE);
                    }
                    if !fade.done(now) {
                        crate::debug::animate(window, cx, "letter highlight");
                    }
                    fade.value(now)
                });
                // Labels longer than a letter are set smaller to fit the strip.
                let wide = label.chars().count() > 1;
                let hover = palette.text_2;
                let (entry, amount) = crate::controls::hover_surface(("letter", slot), window, cx, |_, _, _| {});
                let entry = entry
                    .h(px(ENTRY))
                    .min_w(px(ENTRY))
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .when(on_select.is_some(), |entry| entry.cursor_pointer())
                    .when(wide, |entry| entry.text_size(px(9.0)))
                    .child(crate::fades::LiveLabel::new("initial", label));
                let rest = crate::tint::mix(if wide { palette.text_3 } else { palette.text_4 }, hover, amount);
                let entry = entry.bg(gpui::Rgba { a: active, ..palette.text }).text_color(crate::tint::mix(
                    rest,
                    palette.ink,
                    active,
                ));
                match on_select.clone() {
                    Some(handler) => entry.on_click(move |_, window, cx| handler(index, window, cx)),
                    None => entry,
                }
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_thin_out_when_the_strip_is_short() {
        assert!(shown_entries(0, 0.0, None).is_empty());
        assert_eq!(shown_entries(28, 0.0, Some(7)), [7]);
        for height in [50.0, 100.0, 220.0, 300.0, 700.0] {
            let rest = shown_entries(28, height, None);
            assert!(rest.len() as f32 * ENTRY <= height);
            for current in 0..28 {
                let shown = shown_entries(28, height, Some(current));
                assert!(shown.contains(&current));
                assert!(shown.windows(2).all(|pair| pair[0] < pair[1]));
                assert_eq!(shown.len(), rest.len());
                assert!(shown.iter().zip(&rest).filter(|(a, b)| a != b).count() <= 1);
            }
        }
    }
}
