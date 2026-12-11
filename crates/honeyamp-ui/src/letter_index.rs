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

/// Which entries are shown when `count` of them share `height`: all, or every
/// `step`-th one, the current one always among them.
fn shown_step(count: usize, height: f32) -> usize {
    if count == 0 || height >= count as f32 * ENTRY {
        return 1;
    }
    ((count as f32 * ENTRY / height.max(1.0)).ceil() as usize).max(1)
}

impl RenderOnce for LetterIndex {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let palette = palette(window, cx);
        let step = shown_step(self.entries.len(), self.height);
        let current = self.current;
        let on_select = self.on_select;
        div()
            .w(px(24.0))
            .h_full()
            .flex()
            .flex_col()
            .flex_none()
            .items_center()
            .justify_between()
            .text_size(px(text::TINY.size))
            .line_height(px(18.0))
            .font_weight(FontWeight::SEMIBOLD)
            .children(
                self.entries
                    .into_iter()
                    .enumerate()
                    .filter(|(index, _)| index % step == 0 || Some(*index) == current)
                    .map(move |(index, label)| {
                        let is_current = Some(index) == current;
                        // Labels longer than a letter are set smaller to fit the strip.
                        let wide = label.chars().count() > 1;
                        let hover = palette.text_2;
                        let (entry, amount) =
                            crate::controls::hover_surface(("letter", index), window, cx, |_, _, _| {});
                        let entry = entry
                            .h(px(ENTRY))
                            .min_w(px(ENTRY))
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .rounded_full()
                            .cursor_pointer()
                            .when(wide, |entry| entry.text_size(px(9.0)))
                            .child(label);
                        let entry = if is_current {
                            entry.bg(palette.text).text_color(palette.ink)
                        } else {
                            entry.text_color(crate::tint::mix(
                                if wide { palette.text_3 } else { palette.text_4 },
                                hover,
                                amount,
                            ))
                        };
                        match on_select.clone() {
                            Some(handler) => entry.on_click(move |_, window, cx| handler(index, window, cx)),
                            None => entry,
                        }
                    }),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_thin_out_when_the_strip_is_short() {
        assert_eq!(shown_step(28, 700.0), 1);
        assert_eq!(shown_step(28, 28.0 * ENTRY), 1);
        assert_eq!(shown_step(28, 300.0), 2);
        assert_eq!(shown_step(28, 100.0), 6);
        assert_eq!(shown_step(0, 100.0), 1);
        assert_eq!(shown_step(28, 0.0), 504);
    }
}
