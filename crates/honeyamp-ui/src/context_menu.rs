//! Pointer menus shared by the player and its popup.

use std::{
    cell::{Cell, OnceCell},
    rc::Rc,
};

use gpui::{
    AnyElement, App, Bounds, ClickEvent, ClipboardItem, FontWeight, MouseButton, MouseUpEvent, Pixels, Point, Rgba,
    ScrollHandle, SharedString, Window, deferred, div, prelude::*, px,
};
use unicode_segmentation::UnicodeSegmentation;

use crate::{
    controls::{label_width, palette},
    motion::{Clock, Easing, Motion, Time, Tween},
    theme::{self, radius, text},
    tint::Palette,
};

const EDGE: Pixels = px(8.0);
const GAP: Pixels = px(4.0);
const WIDTH: Pixels = px(264.0);
const ACTION_HEIGHT: Pixels = px(29.0);
const INSET: Pixels = px(5.0);
const TITLE_HEIGHT: Pixels = px(44.0);
const SECTION_GAP: Pixels = px(4.0);
const DESTRUCTIVE_TEXT: Rgba = Rgba { r: 0.96, g: 0.65, b: 0.67, a: 1.0 };
pub(crate) const SHOW: Motion = Motion { seconds: 0.15, easing: Easing::OutCubic, moves: false };

/// Grow a menu from its anchor without scaling the labels.
pub(crate) fn revealed_size(width: Pixels, height: Pixels, extent: f32) -> (Pixels, Pixels) {
    (width - px(12.0).min(width) * (1.0 - extent), height * (0.32 + 0.68 * extent))
}

/// A pointer, or the two edges a keyboard menu can open from.
#[derive(Clone, Copy, PartialEq)]
pub struct MenuAnchor {
    x: Pixels,
    top: Pixels,
    bottom: Pixels,
}

impl From<Point<Pixels>> for MenuAnchor {
    fn from(point: Point<Pixels>) -> Self {
        Self { x: point.x, top: point.y, bottom: point.y }
    }
}

impl MenuAnchor {
    /// Keep a focused row visible whether the menu opens above or below it.
    pub fn row(bounds: Bounds<Pixels>) -> Self {
        Self { x: bounds.left() + bounds.size.width / 3., top: bounds.top(), bottom: bounds.bottom() }
    }
}

/// Prefer the clicked corner. If neither side fits, slide along the
/// pointer's side before making any actions scroll out of sight.
fn vertical_placement(anchor: MenuAnchor, edge: Pixels, bottom: Pixels, wanted: Pixels) -> (bool, Pixels, Pixels) {
    let low = anchor.bottom.clamp(edge, bottom);
    let high = anchor.top.clamp(edge, bottom);
    let below = bottom - low - GAP;
    let above = high - edge - GAP;
    let down = below >= wanted || below >= above;
    let height = wanted.min(bottom - edge);
    let top = if down { (low + GAP).min(bottom - height) } else { (high - GAP - height).max(edge) };
    (down, top, height)
}

type Select = Rc<dyn Fn(&mut Window, &mut App)>;
type Dismiss = Rc<dyn Fn(&(), &mut Window, &mut App)>;

/// A row or section divider in a [`ContextMenu`].
#[derive(Clone)]
pub struct MenuItem(Entry);

#[derive(Clone)]
enum Entry {
    Action {
        label: SharedString,
        hint: Option<SharedString>,
        compact: Option<SharedString>,
        enabled: bool,
        destructive: bool,
        select: Select,
    },
    Separator,
}

impl MenuItem {
    /// An action with its label, optional key binding, and pointer callback.
    pub fn new(
        label: impl Into<SharedString>,
        hint: Option<SharedString>,
        select: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        Self(Entry::Action {
            label: label.into(),
            hint,
            compact: None,
            enabled: true,
            destructive: false,
            select: Rc::new(select),
        })
    }

    /// Fit a group of choices such as download folders. Compare them once
    /// when the menu opens, so long common prefixes cost nothing during animation.
    pub fn fit_labels(items: &mut [Self]) {
        let labels: Vec<_> = items
            .iter()
            .filter_map(|item| match &item.0 {
                Entry::Action { label, .. } => Some(crate::format::label(label.clone())),
                Entry::Separator => None,
            })
            .collect();
        for item in items {
            if let Entry::Action { label, compact, .. } = &mut item.0 {
                *label = crate::format::label(label.clone());
                *compact = Some(distinguish(label, &labels).unwrap_or_else(|| label.clone()));
            }
        }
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

    fn height(&self) -> Pixels {
        match self.0 {
            Entry::Action { .. } => ACTION_HEIGHT,
            Entry::Separator => SECTION_GAP * 2.0 + px(1.0),
        }
    }

    fn row(
        self,
        index: usize,
        palette: Palette,
        max_hint_width: Pixels,
        dismiss: Option<Dismiss>,
        navigation: &Navigation,
        closing: bool,
    ) -> AnyElement {
        let row = div();
        let Entry::Action { label, hint, enabled, destructive, select, .. } = self.0 else {
            return row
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
        let cursor = navigation.index.clone();
        row.id(index)
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .gap(px(16.0))
            .h(ACTION_HEIGHT)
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
            .when(enabled && !closing, |row| {
                row.cursor_pointer()
                    .on_mouse_move(move |_, window, cx| {
                        cx.stop_propagation();
                        if cursor.replace(Some(index)) != Some(index) {
                            window.refresh();
                        }
                    })
                    .on_click(move |event, window, cx| {
                        if matches!(event, ClickEvent::Mouse(click) if click.up.button == MouseButton::Left) {
                            window.prevent_default();
                            cx.stop_propagation();
                            if let Some(dismiss) = &dismiss {
                                dismiss(&(), window, cx);
                            }
                            select(window, cx);
                        }
                    })
            })
            .into_any_element()
    }
}

#[derive(Clone, Default)]
struct Navigation {
    index: Rc<Cell<Option<usize>>>,
    scroll: ScrollHandle,
    highlight: Rc<Cell<Option<Tween>>>,
}

/// Use list coordinates so the highlight stays attached to the row during
/// scrolling. Jump on wrap and long pointer moves instead of sweeping the list.
pub fn menu_highlight(previous: Option<Tween>, top: f32, clock: &Clock, now: Time) -> Tween {
    let Some(old) = previous else { return Tween::fixed(top) };
    if clock.reduce_motion() || (old.target() - top).abs() > f32::from(ACTION_HEIGHT * 2.) {
        return Tween::fixed(top);
    }
    if old.target() == top {
        return old;
    }
    let motion = Motion { seconds: 0.105, moves: true, ..Motion::POPUP_SHOW };
    clock.tween_at(now, old.value(now), top, motion)
}

impl Navigation {
    fn reveal_hidden(&self, index: usize) -> bool {
        let Some(row) = self.scroll.bounds_for_item(index) else { return false };
        let area = self.scroll.bounds();
        let offset = self.scroll.offset().y;
        if row.top() + offset < area.top() - px(0.5) || row.bottom() + offset > area.bottom() + px(0.5) {
            self.scroll.scroll_to_item(index);
            return true;
        }
        false
    }
}

fn step(items: &[MenuItem], selected: Option<usize>, forward: bool) -> Option<usize> {
    let count = items.len();
    let start = selected.unwrap_or(if forward { count.saturating_sub(1) } else { 0 });
    (1..=count)
        .map(|step| (start + if forward { step } else { count - step }) % count)
        .find(|&index| matches!(items[index].0, Entry::Action { enabled: true, .. }))
}

// Keep the start of the label and some context before the first difference.
fn distinguish(label: &str, choices: &[SharedString]) -> Option<SharedString> {
    let common = choices
        .iter()
        .filter(|other| other.as_ref() != label)
        .map(|other| {
            label.grapheme_indices(true).zip(other.grapheme_indices(true)).take_while(|((_, a), (_, b))| a == b).count()
        })
        .max()?;
    if common < 20 {
        return None;
    }
    let (left, _) = label.grapheme_indices(true).nth(9)?;
    let (right, _) = label.grapheme_indices(true).nth(common - 10)?;
    let head = &label[..left];
    let tail = &label[right..];
    // Prefer a whole word on each side of the ellipsis.
    let head = head.rsplit_once(' ').map(|(part, _)| part).filter(|s| !s.is_empty()).unwrap_or(head);
    let tail = tail.split_once(' ').filter(|(part, _)| part.chars().count() < 5).map_or(tail, |(_, rest)| rest);
    Some(format!("{head}…{tail}").into())
}

/// A focus-free menu rendered over the window content.
///
/// Keep one menu in the window view, render a clone as the last child of its
/// full-size root, and clear the stored menu on Escape.
#[derive(Clone, IntoElement)]
pub struct ContextMenu {
    position: MenuAnchor,
    title: Option<(SharedString, &'static str)>,
    title_copy: Option<(String, Select)>,
    items: Vec<MenuItem>,
    dismiss: Option<Dismiss>,
    outside_press: Rc<Cell<Option<MouseButton>>>,
    first_frame: Rc<OnceCell<Time>>,
    initial_opacity: f32,
    initial_extent: f32,
    navigation: Navigation,
    closing: Option<(Tween, f32)>,
}

impl ContextMenu {
    /// Places the menu at a pointer or a focused row in window coordinates.
    pub fn new(position: impl Into<MenuAnchor>, items: Vec<MenuItem>) -> Self {
        Self {
            position: position.into(),
            title: None,
            title_copy: None,
            items,
            dismiss: None,
            outside_press: Rc::default(),
            first_frame: Rc::default(),
            initial_opacity: 0.4,
            initial_extent: 0.0,
            navigation: Navigation::default(),
            closing: None,
        }
    }

    fn fit_choices(&mut self, mut width: Pixels, available: Pixels, window: &Window, cx: &App) -> Pixels {
        let limit = available.min(px(488.0));
        let measure = |label: &SharedString| {
            px(label_width(label, FontWeight::NORMAL, text::BODY.size, window, cx) + 20.0) + INSET * 2.0
        };
        for item in &mut self.items {
            if let Entry::Action { label, compact: Some(short), .. } = &mut item.0 {
                let mut wanted = measure(label);
                if wanted > limit && short != label {
                    *label = short.clone();
                    wanted = measure(label);
                }
                width = width.max(wanted);
            }
        }
        width.min(limit)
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

    /// The kind of target this menu acts on, when the host supplied one.
    pub fn target_kind(&self) -> Option<&'static str> {
        self.title.as_ref().map(|(_, kind)| *kind)
    }

    /// Only live menus own input. A fading menu is purely visual.
    pub fn is_open(&self) -> bool {
        self.closing.is_none()
    }

    /// Skip dividers and unavailable actions, wrapping at either end.
    pub fn navigate(&self, forward: bool) {
        let index = step(&self.items, self.navigation.index.get(), forward);
        self.navigation.index.set(index);
        if let Some(index) = index {
            self.navigation.scroll.scroll_to_item(index);
        }
    }

    /// Select the first or last enabled action.
    pub fn navigate_edge(&self, first: bool) {
        self.navigation.index.set(None);
        self.navigate(first);
    }

    /// Defer the action until the host has released its own mutable borrow.
    pub fn activate(&self, window: &mut Window, cx: &mut App) -> bool {
        let Some(index) = self.navigation.index.get() else { return false };
        let Some(item) = self.items.get(index) else { return false };
        if self.navigation.reveal_hidden(index) {
            return false;
        }
        let Entry::Action { select, enabled: true, .. } = &item.0 else { return false };
        let select = select.clone();
        window.defer(cx, move |window, cx| select(window, cx));
        true
    }

    /// Copy the clicked target, even when the keyboard cursor or search
    /// selection is elsewhere. Notify the host after it releases its borrow.
    pub fn copy_title(&self, window: &mut Window, cx: &mut App) -> bool {
        let Some((text, copied)) = &self.title_copy else { return false };
        cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
        let copied = copied.clone();
        window.defer(cx, move |window, cx| copied(window, cx));
        true
    }

    /// Replace actions and focus, but keep the motion of the same menu
    /// if it is still visible at this anchor.
    pub fn present(mut self, slot: &mut Option<Self>, cx: &App) {
        if let Some(previous) = slot {
            let clock = Clock::global(cx);
            self.resume(previous, clock, clock.now());
        }
        *slot = Some(self);
    }

    fn resume(&mut self, previous: &Self, clock: &Clock, now: Time) {
        if previous.position == self.position
            && previous.title == self.title
            && previous.items.len() == self.items.len()
            && previous.first_frame.get().is_some()
            && previous.closing.is_none_or(|(fade, _)| !fade.done(now))
        {
            (self.initial_opacity, self.initial_extent) = previous.appearance(clock, now);
        }
    }

    fn appearance(&self, clock: &Clock, now: Time) -> (f32, f32) {
        // Freeze the reveal on early dismissal instead of expanding a fading menu.
        if let Some((fade, extent)) = self.closing {
            return (fade.value(now), extent);
        }
        let start = *self.first_frame.get_or_init(|| now);
        let opacity = clock.tween_at(start, self.initial_opacity, 1.0, SHOW).value(now);
        let extent =
            if clock.reduce_motion() { 1.0 } else { clock.tween_at(start, self.initial_extent, 1.0, SHOW).value(now) };
        (opacity, extent)
    }

    /// Begin dismissing from the current opacity, even during the first frame.
    pub fn close(&mut self, cx: &App) {
        let clock = Clock::global(cx);
        let now = clock.now();
        let (from, extent) = self.appearance(clock, now);
        self.closing = Some((clock.tween_at(now, from, 0.0, Motion::POPUP_HIDE), extent));
    }

    /// Drop the callbacks once the last visible frame has passed.
    pub fn frame(slot: &mut Option<Self>, now: Time) -> Option<Self> {
        if slot.as_ref().and_then(|menu| menu.closing).is_some_and(|(fade, _)| fade.done(now)) {
            *slot = None;
        }
        slot.clone()
    }
}

impl RenderOnce for ContextMenu {
    fn render(mut self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let palette = palette(window, cx);
        let clock = Clock::global(cx);
        let now = clock.now();
        let mut highlighting = false;
        let closing = self.closing.is_some();
        let (opacity, extent) = self.appearance(clock, now);
        if opacity < 1.0 || extent < 1.0 && !closing {
            crate::debug::animate(window, cx, "context menu");
        }
        let edge = EDGE + window.client_inset().unwrap_or_default();
        let viewport = window.viewport_size();
        let right = (viewport.width - edge).max(edge);
        let bottom = (viewport.height - edge).max(edge);
        // Leave enough room for both the label and a three-modifier shortcut.
        let long_hint = self
            .items
            .iter()
            .any(|item| matches!(&item.0, Entry::Action { hint: Some(hint), .. } if hint.chars().count() > 12));
        let width = self.fit_choices(if long_hint { px(320.0) } else { WIDTH }, right - edge, window, cx);
        let x = self.position.x.clamp(edge, right);
        let opens_right = x + GAP + width <= right;
        let left = if opens_right { x + GAP } else { (x - GAP - width).max(edge) };
        let title_height = if self.title.is_some() { TITLE_HEIGHT + SECTION_GAP } else { px(0.0) };
        let actions = self.items.iter().fold(px(0.0), |sum, item| sum + item.height());
        let (down, top, height) = vertical_placement(self.position, edge, bottom, actions + title_height + INSET * 2.0);
        // Stay inside the horizontal padding, even when opening to the left.
        let (shown_width, shown_height) = revealed_size(width, height, extent);
        let reveal = |top: Pixels, row: Pixels| {
            if extent >= 1.0 {
                return 1.0;
            }
            let distance = if down { top } else { height - top - row };
            // Fade each label in as its centre clears the leading edge.
            ((f32::from(shown_height - distance) / f32::from(row) - 0.5) * 2.0).clamp(0.0, 1.0)
        };
        let list_top = INSET + title_height + self.navigation.scroll.offset().y;
        let mut row_top = list_top;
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
        // Lay out every row at its final size and position. Only the frame and
        // clipping rectangle grow, so text never wraps or slides under the pointer.
        let content = div()
            .absolute()
            .left(if opens_right { px(0.0) } else { shown_width - width })
            .top(if down { px(0.0) } else { shown_height - height })
            .w(width)
            .h(height)
            .flex()
            .flex_col()
            .gap(SECTION_GAP)
            .p(INSET)
            .font_family(theme::Theme::global(cx).font_family())
            .text_size(px(text::BODY.size))
            .line_height(px(text::BODY.line))
            .when_some(self.title, |menu, (title, kind)| {
                let (heading, amount) = crate::controls::hover_surface("context-menu-title", window, cx, |_, _, _| {});
                menu.child(
                    div()
                        .opacity(reveal(INSET, TITLE_HEIGHT))
                        .h(TITLE_HEIGHT)
                        .flex_none()
                        .px(px(8.0))
                        .pt(px(3.0))
                        .border_b_1()
                        .border_color(palette.white(0.12))
                        .child(
                            heading
                                .w_full()
                                .h(px(text::BODY.line))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(palette.text)
                                .child(crate::marquee::marquee_when("menu-title", title, true))
                                .when_some(self.title_copy.filter(|_| !closing), |title, (text, copied)| {
                                    let dismiss = dismiss.clone();
                                    title
                                        .cursor_pointer()
                                        .text_color(crate::tint::mix(palette.text, palette.accent_soft, amount))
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
                    .max_h((height - title_height - INSET * 2.0).max(px(0.0)))
                    .when(!closing, |list| list.overflow_y_scroll().track_scroll(&self.navigation.scroll))
                    .when(closing, |list| list.overflow_hidden())
                    .flex()
                    .flex_col()
                    .children(
                        self.items
                            .into_iter()
                            .enumerate()
                            .map(|(index, item)| {
                                let row = item.height();
                                let alpha = reveal(row_top, row);
                                let top = f32::from(row_top - list_top);
                                row_top += row;
                                let selected = self.navigation.index.get() == Some(index);
                                div().flex_none().relative().opacity(alpha)
                                    .when(selected, |row| {
                                        let state = &self.navigation.highlight;
                                        let slide = menu_highlight(state.get(), top, Clock::global(cx), now);
                                        state.set(Some(slide));
                                        highlighting = !slide.done(now);
                                        row.child(div().absolute().left_0().top(px(slide.value(now) - top))
                                            .size_full().rounded(px(radius::KEY)).bg(palette.white(0.1)))
                                    })
                                    .child(item.row(index, palette, width * 0.45, dismiss.clone(), &self.navigation, closing))
                                    // The fading list has no scroll listener. Keep its last painted offset.
                                    .when(closing, |row| row.relative().top(self.navigation.scroll.offset().y))
                            }),
                    ),
            );

        if highlighting && !closing {
            crate::debug::animate(window, cx, "menu highlight");
        }
        let mut menu = div()
            .id("context-menu")
            .absolute()
            .left(if opens_right { left } else { left + width - shown_width })
            .top(if down { top } else { top + height - shown_height })
            .opacity(opacity)
            .w(shown_width)
            .h(shown_height)
            .overflow_hidden()
            .bg(Rgba { a: 1.0, ..palette.overlay })
            .rounded(px(radius::ROW))
            .shadow(theme::drop_shadow(6.0, 14.0, -3.0, 0.6))
            .when(!closing, |menu| {
                menu.occlude().on_any_mouse_down(|_, window, cx| {
                    window.prevent_default();
                    cx.stop_propagation();
                })
            })
            .child(content)
            .child(div().absolute().inset_0().rounded(px(radius::ROW)).border_1().border_color(palette.white(0.16)));
        if closing {
            return deferred(div().absolute().inset_0().child(menu)).with_priority(2);
        }
        menu.interactivity().on_any_mouse_up(end_press(outside_press.clone(), dismiss.clone()));

        let cursor = self.navigation.index.clone();
        let mut shield = div()
            .absolute()
            .inset_0()
            .occlude()
            .on_mouse_move(move |_, window, _| {
                if cursor.take().is_some() {
                    window.refresh();
                }
            })
            .on_any_mouse_down({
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn similar_destinations_keep_their_distinct_part_and_whole_graphemes() {
        let prefix = format!("木々のe\u{301}{}", "long folder ".repeat(9));
        let labels = ["East", "West"].map(|name| SharedString::from(format!("{prefix}{name}/music")));
        for (i, label) in labels.iter().enumerate() {
            let short = distinguish(label, &labels).unwrap();
            assert!(short.starts_with("木々のe\u{301}"));
            assert!(short.contains('…'));
            assert!(short.ends_with(if i == 0 { "East/music" } else { "West/music" }));
            assert!(short.len() < label.len());
        }
        assert!(distinguish("Studio/music", &labels).is_none());
        assert!(distinguish("Studio/music", &[]).is_none());
    }

    #[test]
    fn reopening_a_menu_keeps_the_fade_and_reveal_but_replaces_the_actions() {
        let mut clock = Clock::new();
        for reduced in [false, true] {
            clock.set_reduce_motion(reduced);
            let menu = || ContextMenu::new(Point::default(), vec![MenuItem::new("Play", None, |_, _| {})]);
            let mut first = menu();
            first.navigate(true);
            first.appearance(&clock, Time(0.));
            let closed = Time(0.062);
            let (opacity, extent) = first.appearance(&clock, closed);
            first.closing = Some((clock.tween_at(closed, opacity, 0., Motion::POPUP_HIDE), extent));
            let turn = Time(0.110);
            let frame = first.appearance(&clock, turn);
            assert!(frame.0 < opacity && frame.0 > 0.);
            assert_eq!(frame.1, extent);
            assert_eq!(extent == 1., reduced);
            let mut next = menu();
            next.resume(&first, &clock, turn);
            assert_eq!(next.appearance(&clock, turn), frame);
            assert_eq!(next.navigation.index.get(), None);
            assert_eq!(next.appearance(&clock, Time(1.)), (1., 1.));

            let mut elsewhere = menu();
            elsewhere.position.x = px(20.);
            elsewhere.resume(&first, &clock, turn);
            let mut later = menu();
            later.resume(&first, &clock, Time(1.));
            assert_eq!(elsewhere.appearance(&clock, turn), (0.4, f32::from(reduced)));
            assert_eq!(later.appearance(&clock, Time(1.)), (0.4, f32::from(reduced)));
        }
    }

    #[test]
    fn short_windows_use_both_sides_of_the_click_before_scrolling() {
        let place = |y, h| vertical_placement(gpui::point(px(50.), px(y)).into(), EDGE, px(412.0), px(h));
        assert_eq!(place(40.0, 320.0), (true, px(44.0), px(320.0)));
        assert_eq!(place(400.0, 320.0), (false, px(76.0), px(320.0)));
        assert_eq!(place(289.0, 320.0), (false, EDGE, px(320.0)));
        assert_eq!(place(155.0, 320.0), (true, px(92.0), px(320.0)));
        assert_eq!(place(210.0, 540.0), (true, EDGE, px(404.0)));
    }

    #[test]
    fn keyboard_menus_leave_space_for_the_row_on_either_side() {
        let place = |y| {
            let row = Bounds::new(gpui::point(px(20.), px(y)), gpui::size(px(390.), px(48.)));
            let anchor = MenuAnchor::row(row);
            assert_eq!(anchor.x, px(150.));
            vertical_placement(anchor, EDGE, px(712.), px(320.))
        };
        assert_eq!(place(120.), (true, px(172.), px(320.)));
        assert_eq!(place(472.), (false, px(148.), px(320.)));
    }

    #[test]
    fn changing_menu_direction_continues_from_the_painted_highlight() {
        let mut clock = Clock::new();
        let first = menu_highlight(None, 0., &clock, Time(0.));
        let start = menu_highlight(Some(first), 38., &clock, Time(0.0));
        let turn = Time(0.04);
        let mid = start.value(turn);
        assert!(mid > 0.0 && mid < 38.0);
        let end = menu_highlight(Some(start), 0., &clock, turn);
        assert_eq!(end.value(turn), mid);
        assert_eq!(end.value(Time(1.0)), 0.0);
        assert_eq!(menu_highlight(Some(end), 160., &clock, turn).value(turn), 160.);
        clock.set_reduce_motion(true);
        assert_eq!(menu_highlight(Some(start), 38., &clock, turn).value(turn), 38.);
    }

    #[test]
    fn menu_navigation_wraps_past_dividers_and_disabled_actions() {
        let action = || MenuItem::new("Test", None, |_, _| {});
        let items = [action().disabled(true), action(), MenuItem::separator(), action(), action().disabled(true)];
        assert_eq!(step(&items, None, true), Some(1));
        assert_eq!(step(&items, None, false), Some(3));
        assert_eq!(step(&items, Some(1), true), Some(3));
        assert_eq!(step(&items, Some(3), true), Some(1));
        assert_eq!(step(&items, Some(1), false), Some(3));
        assert_eq!(step(&items[..1], None, true), None);
        assert_eq!(step(&[], None, false), None);
        let menu = ContextMenu::new(Point::default(), items.to_vec());
        menu.navigate_edge(false);
        assert_eq!(menu.navigation.index.get(), Some(3));
        menu.navigate_edge(true);
        assert_eq!(menu.navigation.index.get(), Some(1));
    }
}
