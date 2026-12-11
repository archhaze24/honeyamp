//! Pointer menus shared by the player and its popup.

use std::{
    cell::{Cell, OnceCell},
    rc::Rc,
};

use gpui::{
    AnyElement, App, ClickEvent, ClipboardItem, FontWeight, MouseButton, MouseUpEvent, Pixels, Point, Rgba,
    SharedString, Window, deferred, div, prelude::*, px,
};

use crate::{
    controls::palette,
    motion::{Clock, Easing, Motion, Time},
    theme::{self, radius, text},
    tint::Palette,
};

const EDGE: Pixels = px(8.0);
const GAP: Pixels = px(4.0);
const WIDTH: Pixels = px(264.0);
const ROOM_BELOW: Pixels = px(260.0);
const TITLE_HEIGHT: Pixels = px(44.0);
const SECTION_GAP: Pixels = px(4.0);
const DESTRUCTIVE_TEXT: Rgba = Rgba { r: 0.96, g: 0.65, b: 0.67, a: 1.0 };
const SHOW: Motion = Motion { seconds: 0.15, easing: Easing::OutCubic, moves: false };

type Select = Rc<dyn Fn(&mut Window, &mut App)>;
type Dismiss = Rc<dyn Fn(&(), &mut Window, &mut App)>;

/// A row or section divider in a [`ContextMenu`].
#[derive(Clone)]
pub struct MenuItem(Entry);

#[derive(Clone)]
enum Entry {
    Action { label: SharedString, hint: Option<SharedString>, enabled: bool, destructive: bool, select: Select },
    Separator,
}

impl MenuItem {
    /// An action with its label, optional key binding, and pointer callback.
    pub fn new(
        label: impl Into<SharedString>,
        hint: Option<SharedString>,
        select: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        Self(Entry::Action { label: label.into(), hint, enabled: true, destructive: false, select: Rc::new(select) })
    }

    /// Draws an unavailable action in muted text.
    pub fn disabled(mut self, disabled: bool) -> Self {
        if let Entry::Action { enabled, .. } = &mut self.0 {
            *enabled = !disabled;
        }
        self
    }

    /// Highlights an action that removes something.
    pub fn destructive(mut self) -> Self {
        if let Entry::Action { destructive, .. } = &mut self.0 {
            *destructive = true;
        }
        self
    }

    /// A divider between groups of actions.
    pub fn separator() -> Self {
        Self(Entry::Separator)
    }

    fn row(self, index: usize, palette: Palette, max_hint_width: Pixels, dismiss: Option<Dismiss>) -> AnyElement {
        let Entry::Action { label, hint, enabled, destructive, select } = self.0 else {
            return div()
                .py(SECTION_GAP)
                .px(px(4.0))
                .flex_none()
                .child(div().h(px(1.0)).bg(palette.white(0.12)))
                .into_any_element();
        };
        let label_color = match (enabled, destructive) {
            (false, _) => palette.text_4,
            (true, false) => palette.text,
            (true, true) => DESTRUCTIVE_TEXT,
        };
        div()
            .id(index)
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .gap(px(16.0))
            .h(px(29.0))
            .px(px(8.0))
            .rounded(px(radius::KEY))
            .child(div().min_w_0().truncate().text_color(label_color).child(label))
            .children(hint.map(|hint| {
                div()
                    .flex_none()
                    .max_w(max_hint_width)
                    .truncate()
                    .text_right()
                    .text_size(px(text::SMALL.size))
                    .line_height(px(text::SMALL.line))
                    .text_color(if enabled { palette.text_3 } else { palette.text_4 })
                    .child(hint)
            }))
            .when(enabled, |row| {
                row.cursor_pointer().hover(move |style| style.bg(palette.white(0.09))).on_click(
                    move |event, window, cx| {
                        if matches!(event, ClickEvent::Mouse(click) if click.up.button == MouseButton::Left) {
                            window.prevent_default();
                            cx.stop_propagation();
                            if let Some(dismiss) = &dismiss {
                                dismiss(&(), window, cx);
                            }
                            select(window, cx);
                        }
                    },
                )
            })
            .into_any_element()
    }
}

/// A focus-free menu rendered over the window content.
///
/// Keep one menu in the window view, render a clone as the last child of its
/// full-size root, and clear the stored menu on Escape.
#[derive(Clone, IntoElement)]
pub struct ContextMenu {
    position: Point<Pixels>,
    title: Option<(SharedString, &'static str)>,
    title_copy: Option<(String, Select)>,
    items: Vec<MenuItem>,
    dismiss: Option<Dismiss>,
    outside_press: Rc<Cell<Option<MouseButton>>>,
    first_frame: Rc<OnceCell<Time>>,
}

impl ContextMenu {
    /// Places the menu at a pointer position in window coordinates.
    pub fn new(position: Point<Pixels>, items: Vec<MenuItem>) -> Self {
        Self {
            position,
            title: None,
            title_copy: None,
            items,
            dismiss: None,
            outside_press: Rc::default(),
            first_frame: Rc::default(),
        }
    }

    /// Names the clicked target above the scrolling list of actions.
    pub fn with_title(mut self, title: impl Into<SharedString>, kind: &'static str) -> Self {
        self.title = Some((title.into(), kind));
        self
    }

    /// Copies `text` when the primary title is clicked, then dismisses the menu.
    pub fn with_title_copy(mut self, text: String, on_copied: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        if !text.trim().is_empty() {
            self.title_copy = Some((text, Rc::new(on_copied)));
        }
        self
    }

    /// Clears the host's open menu when the user clicks outside or chooses an action.
    pub fn on_dismiss(mut self, dismiss: impl Fn(&(), &mut Window, &mut App) + 'static) -> Self {
        self.dismiss = Some(Rc::new(dismiss));
        self
    }
}

impl RenderOnce for ContextMenu {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let palette = palette(window, cx);
        let clock = Clock::global(cx);
        let now = clock.now();
        // The interaction that opened the menu may have waited for a draw.
        let start = *self.first_frame.get_or_init(|| now);
        let opacity = if clock.reduce_motion() { 1.0 } else { clock.tween_at(start, 0.4, 1.0, SHOW).value(now) };
        if opacity < 1.0 {
            crate::debug::animate(window, cx, "context menu");
        }
        let edge = EDGE + window.client_inset().unwrap_or_default();
        let viewport = window.viewport_size();
        let right = (viewport.width - edge).max(edge);
        let bottom = (viewport.height - edge).max(edge);
        let width = (right - edge).min(WIDTH);
        let x = self.position.x.clamp(edge, right);
        let y = self.position.y.clamp(edge, bottom);
        let left = if x + GAP + width <= right { x + GAP } else { (x - GAP - width).max(edge) };
        let below = bottom - y - GAP;
        let above = y - GAP - edge;
        // The pointer chooses the side. Adding a title or changing the menu items
        // only changes how far the menu extends from the same edge.
        let down = below >= ROOM_BELOW || below >= above;
        let height = (if down { below } else { above }).max(px(0.0));
        let title_height = if self.title.is_some() { TITLE_HEIGHT + SECTION_GAP } else { px(0.0) };
        let outside_press = self.outside_press;
        let dismiss = self.dismiss;
        let end_press = |outside_press: Rc<Cell<Option<MouseButton>>>, dismiss: Option<Dismiss>| {
            move |event: &MouseUpEvent, window: &mut Window, cx: &mut App| {
                window.prevent_default();
                cx.stop_propagation();
                if outside_press.get() == Some(event.button) {
                    outside_press.set(None);
                    if let Some(dismiss) = &dismiss {
                        dismiss(&(), window, cx);
                    }
                }
            }
        };
        let mut menu = div()
            .id("context-menu")
            .absolute()
            .left(left)
            .when(down, |menu| menu.top(y + GAP))
            .when(!down, |menu| menu.bottom(viewport.height - y + GAP))
            .opacity(opacity)
            .occlude()
            .w(width)
            .max_h(height)
            .flex()
            .flex_col()
            .gap(SECTION_GAP)
            .p(px(4.0))
            .bg(Rgba { a: 1.0, ..palette.overlay })
            .rounded(px(radius::ROW))
            .border_1()
            .border_color(palette.white(0.16))
            .shadow(theme::drop_shadow(6.0, 14.0, -3.0, 0.6))
            .text_size(px(text::BODY.size))
            .line_height(px(text::BODY.line))
            .on_any_mouse_down(|_, window, cx| {
                window.prevent_default();
                cx.stop_propagation();
            })
            .when_some(self.title, |menu, (title, kind)| {
                menu.child(
                    div()
                        .h(TITLE_HEIGHT)
                        .flex_none()
                        .px(px(8.0))
                        .pt(px(3.0))
                        .border_b_1()
                        .border_color(palette.white(0.12))
                        .child(
                            div()
                                .id("context-menu-title")
                                .truncate()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(palette.text)
                                .child(title)
                                .when_some(self.title_copy, |title, (text, copied)| {
                                    let dismiss = dismiss.clone();
                                    title
                                        .cursor_pointer()
                                        .hover(move |style| style.text_color(palette.accent_soft))
                                        .on_click(move |event, window, cx| {
                                            if matches!(event, ClickEvent::Mouse(click) if click.up.button == MouseButton::Left) {
                                                window.prevent_default();
                                                cx.stop_propagation();
                                                cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                                                if let Some(dismiss) = &dismiss {
                                                    dismiss(&(), window, cx);
                                                }
                                                copied(window, cx);
                                            }
                                        })
                                }),
                        )
                        .child(
                            div()
                                .truncate()
                                .text_size(px(text::TINY.size))
                                .line_height(px(text::TINY.line))
                                .text_color(palette.text_3)
                                .child(kind),
                        ),
                )
            })
            .child(
                div()
                    .id("context-menu-actions")
                    .max_h((height - title_height - px(10.0)).max(px(0.0)))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .children(
                        self.items
                            .into_iter()
                            .enumerate()
                            .map(|(index, item)| item.row(index, palette, width * 0.45, dismiss.clone())),
                    ),
            );

        menu.interactivity().on_any_mouse_up(end_press(outside_press.clone(), dismiss.clone()));

        let mut shield = div().absolute().inset_0().occlude().on_any_mouse_down({
            let outside_press = outside_press.clone();
            move |event, window, cx| {
                outside_press.set(Some(event.button));
                window.prevent_default();
                cx.stop_propagation();
            }
        });
        // Consume both halves of a dismissal click. The release of the
        // button that opened the menu has no matching press here.
        shield.interactivity().on_any_mouse_up(end_press(outside_press, dismiss));
        deferred(shield.child(menu)).with_priority(2)
    }
}
