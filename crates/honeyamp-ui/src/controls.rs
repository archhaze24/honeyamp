//! The small pieces: buttons, chips, key caps, tabs and tooltips.
//!
//! All of them are plain elements: built where they are used, coloured from the
//! current [`Palette`], and reporting clicks through a callback.

use gpui::{
    AnyElement, AnyView, App, ClickEvent, Context, ElementId, FontWeight, IntoElement, Rgba, SharedString, Window, div,
    prelude::*, px,
};

use crate::{
    icon::{Icon, icon},
    theme::{self, Theme, radius, text},
    tint::Palette,
};

type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

/// The colours at this moment, for elements that are not views. Like
/// [`theme::Frame::begin`], it asks for the next frame of the view being drawn
/// while the colours are changing, so an element keeps following a cross-fade
/// whatever view it is placed in.
pub fn palette(window: &mut Window, cx: &App) -> Palette {
    theme::Frame::sample(window, cx).palette
}

/// How a [`Button`] looks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ButtonStyle {
    /// The main action of a group: a light pill with dark text.
    Primary,
    /// A secondary action: a translucent pill.
    #[default]
    Secondary,
}

/// A pill-shaped button with a label, an optional icon and a shortcut hint.
#[derive(IntoElement)]
pub struct Button {
    id: ElementId,
    label: SharedString,
    icon: Option<Icon>,
    shortcut: Option<SharedString>,
    style: ButtonStyle,
    on_click: Option<ClickHandler>,
}

impl Button {
    /// A secondary button.
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            icon: None,
            shortcut: None,
            style: ButtonStyle::default(),
            on_click: None,
        }
    }

    /// Puts an icon before the label.
    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    /// Shows the key next to the button label when it is bound.
    pub fn shortcut(mut self, label: Option<SharedString>) -> Self {
        self.shortcut = label;
        self
    }

    /// Sets the look.
    pub fn style(mut self, style: ButtonStyle) -> Self {
        self.style = style;
        self
    }

    /// Calls `handler` when the button is clicked.
    pub fn on_click(mut self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Box::new(handler));
        self
    }
}

impl RenderOnce for Button {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let palette = palette(window, cx);
        let (background, hover, foreground) = match self.style {
            ButtonStyle::Primary => (palette.white(1.0), palette.white(0.86), palette.ink),
            ButtonStyle::Secondary => (palette.white(0.14), palette.white(0.24), palette.white(1.0)),
        };
        div()
            .id(self.id)
            .h(px(28.0))
            .px(px(13.0))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.0))
            .rounded_full()
            .bg(background)
            .text_color(foreground)
            .text_size(px(text::SMALL.size))
            .line_height(px(text::SMALL.line))
            .when(self.style == ButtonStyle::Primary, |button| button.font_weight(FontWeight::SEMIBOLD))
            .cursor_pointer()
            .hover(move |style| style.bg(hover))
            .active(|style| style.opacity(0.8))
            .when_some(self.icon, |button, glyph| button.child(icon(glyph, 11.0, foreground)))
            .child(self.label)
            .when_some(self.shortcut, |button, label| button.child(Kbd::new(label)))
            .when_some(self.on_click, |button, handler| button.on_click(handler))
    }
}

/// A square button that shows only an icon, for toolbars.
#[derive(IntoElement)]
pub struct IconButton {
    id: ElementId,
    icon: Icon,
    active: bool,
    tooltip: Option<SharedString>,
    on_click: Option<ClickHandler>,
}

impl IconButton {
    /// A button showing `icon`.
    pub fn new(id: impl Into<ElementId>, icon: Icon) -> Self {
        Self { id: id.into(), icon, active: false, tooltip: None, on_click: None }
    }

    /// Marks the button as switched on: its icon is brighter.
    pub fn active(mut self, active: bool) -> Self {
        self.active = active;
        self
    }

    /// Shows a tooltip while the pointer rests on the button.
    pub fn tooltip(mut self, text: impl Into<SharedString>) -> Self {
        self.tooltip = Some(text.into());
        self
    }

    /// Calls `handler` when the button is clicked.
    pub fn on_click(mut self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Box::new(handler));
        self
    }
}

impl RenderOnce for IconButton {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let palette = palette(window, cx);
        // A switched-on button is lit: a bright icon on a pale ground.
        let color = if self.active { palette.text } else { palette.text_3 };
        let hover = palette.white(if self.active { 0.18 } else { 0.09 });
        div()
            .id(self.id)
            .size(px(28.0))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .rounded(px(radius::ROW))
            .cursor_pointer()
            .when(self.active, |button| button.bg(palette.white(0.13)))
            .hover(move |style| style.bg(hover))
            .child(icon(self.icon, 16.0, color))
            .when_some(self.tooltip, |button, text| button.tooltip(move |_, cx| Tooltip::view(text.clone(), cx)))
            .when_some(self.on_click, |button, handler| button.on_click(handler))
    }
}

/// A small label in a pill: a format, a tag.
#[derive(IntoElement)]
pub struct Chip {
    label: SharedString,
}

impl Chip {
    /// A chip showing `label`.
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self { label: label.into() }
    }
}

impl RenderOnce for Chip {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let palette = palette(window, cx);
        div()
            .h(px(22.0))
            .px(px(9.0))
            .flex()
            .flex_none()
            .items_center()
            .rounded_full()
            .bg(palette.white(0.08))
            .text_color(palette.text_2)
            .text_size(px(text::TINY.size))
            .line_height(px(text::TINY.line))
            .whitespace_nowrap()
            .child(self.label)
    }
}

/// A chip that opens something elsewhere: accent-coloured, with a link icon.
#[derive(IntoElement)]
pub struct LinkChip {
    id: ElementId,
    label: SharedString,
    on_click: Option<ClickHandler>,
}

impl LinkChip {
    /// A link chip showing `label`.
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self { id: id.into(), label: label.into(), on_click: None }
    }

    /// Calls `handler` when the chip is clicked.
    pub fn on_click(mut self, handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self {
        self.on_click = Some(Box::new(handler));
        self
    }
}

impl RenderOnce for LinkChip {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let palette = palette(window, cx);
        let hover = palette.accent_wash(0.22);
        div()
            .id(self.id)
            .h(px(22.0))
            .px(px(9.0))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(5.0))
            .rounded_full()
            .bg(palette.accent_wash(0.13))
            .text_color(palette.accent_soft)
            .text_size(px(11.5))
            .line_height(px(text::SMALL.line))
            .whitespace_nowrap()
            .cursor_pointer()
            .hover(move |style| style.bg(hover))
            .child(icon(Icon::Link, 11.0, palette.accent_soft))
            .child(self.label)
            .when_some(self.on_click, |chip, handler| chip.on_click(handler))
    }
}

/// What a key cap shows.
enum KeyFace {
    Text(SharedString),
    Icon(Icon),
}

/// A key cap, for key hints.
#[derive(IntoElement)]
pub struct Kbd {
    face: KeyFace,
    bare: bool,
}

impl Kbd {
    /// A key cap with a text label such as `esc` or `tab`.
    pub fn new(label: impl Into<SharedString>) -> Self {
        Self { face: KeyFace::Text(label.into()), bare: false }
    }

    /// A key cap with a symbol, such as the Return arrow.
    pub fn icon(icon: Icon) -> Self {
        Self { face: KeyFace::Icon(icon), bare: false }
    }

    /// Draws only the label, without the cap: a hint inside another control.
    pub fn bare(mut self) -> Self {
        self.bare = true;
        self
    }
}

impl RenderOnce for Kbd {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let palette = palette(window, cx);
        let color = if self.bare { palette.text_3 } else { palette.text_2 };
        let face: AnyElement = match self.face {
            KeyFace::Text(label) => label.into_any_element(),
            KeyFace::Icon(glyph) => icon(glyph, 11.0, color).into_any_element(),
        };
        let cap = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .text_color(color)
            .text_size(px(if self.bare { text::TINY.size } else { 11.0 }))
            .line_height(px(text::TINY.line))
            .child(face);
        if self.bare {
            cap
        } else {
            cap.h(px(20.0)).min_w(px(20.0)).px(px(5.0)).rounded(px(radius::KEY)).bg(palette.white(0.1))
        }
    }
}

type SelectHandler = Box<dyn Fn(usize, &mut Window, &mut App) + 'static>;

type ToggleHandler = std::rc::Rc<dyn Fn(&mut Window, &mut App) + 'static>;

/// How tabs fit a row of limited width: the width, whether the menu of the tabs
/// that do not fit is open, and what opens or closes it.
struct Fit {
    width: f32,
    menu_open: bool,
    on_toggle: ToggleHandler,
}

/// A row of tabs, one of them current.
///
/// Given a width ([`Tabs::fit`]), the tabs that do not fit fold into a `More` chip
/// whose menu lists them; the current tab always stays in the row.
#[derive(IntoElement)]
pub struct Tabs {
    labels: Vec<SharedString>,
    current: usize,
    menu_cursor: Option<usize>,
    on_select: Option<std::rc::Rc<SelectHandler>>,
    fit: Option<Fit>,
}

/// Horizontal padding of a tab, on each side.
const TAB_PAD: f32 = 12.0;
/// Space between tabs.
const TAB_GAP: f32 = 4.0;
/// Room kept for the `More` chip.
const MORE_CHIP: f32 = 76.0;

impl Tabs {
    /// Tabs with the given labels; `current` is the index of the selected one.
    pub fn new(labels: impl IntoIterator<Item = impl Into<SharedString>>, current: usize) -> Self {
        Self {
            labels: labels.into_iter().map(Into::into).collect(),
            current,
            menu_cursor: None,
            on_select: None,
            fit: None,
        }
    }

    /// Calls `handler` with the index of a tab when it is clicked.
    pub fn on_select(mut self, handler: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_select = Some(std::rc::Rc::new(Box::new(handler)));
        self
    }

    /// Keeps the row within `width`: tabs that do not fit go into the menu of a
    /// `More` chip, shown while `menu_open`; `on_toggle` is called when the chip is
    /// clicked. The owner keeps whether the menu is open and closes it when a tab is
    /// chosen.
    pub fn fit(mut self, width: f32, menu_open: bool, on_toggle: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.fit = Some(Fit { width, menu_open, on_toggle: std::rc::Rc::new(on_toggle) });
        self
    }

    /// Marks the tab under the keyboard cursor in the overflow menu.
    pub fn menu_cursor(mut self, cursor: Option<usize>) -> Self {
        self.menu_cursor = cursor;
        self
    }

    /// The indices the keyboard can visit in the overflow menu, in display order.
    pub fn hidden(labels: &[SharedString], current: usize, width: f32, window: &mut Window, cx: &App) -> Vec<usize> {
        split_tabs(labels, current, width, window, cx).1
    }

    /// Whether the row fits, including the current tab and the overflow chip.
    pub fn fits(labels: &[SharedString], current: usize, width: f32, window: &mut Window, cx: &App) -> bool {
        let widths = tab_widths(labels, window, cx);
        let kept = tabs_that_fit(&widths, current, width);
        let hidden = widths.len() - kept.len();
        let visible = kept.iter().map(|&index| widths[index]).sum::<f32>();
        let occupied = if hidden == 0 {
            visible + TAB_GAP * kept.len().saturating_sub(1) as f32
        } else {
            let chip = SharedString::from(format!("More · {hidden}"));
            visible + tab_label_width(&chip, FontWeight::NORMAL, window, cx) + TAB_GAP * kept.len() as f32
        };
        occupied <= width
    }
}

fn tab_label_width(label: &SharedString, weight: FontWeight, window: &mut Window, cx: &App) -> f32 {
    let family = Theme::global(cx).font_family();
    let font = gpui::Font { weight, ..gpui::font(family) };
    let run = gpui::TextRun {
        len: label.len(),
        font,
        color: gpui::rgb(0).into(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let shaped = window.text_system().shape_line(label.clone(), px(text::BODY.size), &[run], None);
    f32::from(shaped.width) + 2.0 * TAB_PAD
}

fn tab_widths(labels: &[SharedString], window: &mut Window, cx: &App) -> Vec<f32> {
    // Measure tabs in the semibold of the current tab, the widest they get.
    labels.iter().map(|label| tab_label_width(label, FontWeight::SEMIBOLD, window, cx)).collect()
}

fn split_tabs(
    labels: &[SharedString],
    current: usize,
    width: f32,
    window: &mut Window,
    cx: &App,
) -> (Vec<usize>, Vec<usize>) {
    let kept = tabs_that_fit(&tab_widths(labels, window, cx), current, width);
    let hidden = (0..labels.len()).filter(|index| !kept.contains(index)).collect();
    (kept, hidden)
}

/// Which of tabs `widths` wide stay in a row `width` wide: the current one always,
/// then the others in order while they fit, with room for the `More` chip when some
/// do not.
///
/// ```
/// use honeyamp_ui::controls::tabs_that_fit;
///
/// assert_eq!(tabs_that_fit(&[60.0, 60.0, 60.0], 0, 400.0), vec![0, 1, 2]);
/// // The current tab stays even when those before it give way.
/// assert_eq!(tabs_that_fit(&[60.0, 60.0, 60.0, 60.0], 3, 220.0), vec![0, 3]);
/// ```
pub fn tabs_that_fit(widths: &[f32], current: usize, width: f32) -> Vec<usize> {
    let gap = |count: usize| count.saturating_sub(1) as f32 * TAB_GAP;
    let all: f32 = widths.iter().sum::<f32>() + gap(widths.len());
    if all <= width {
        return (0..widths.len()).collect();
    }
    let room = width - MORE_CHIP;
    let mut used = widths.get(current).copied().unwrap_or(0.0);
    let mut kept = vec![current];
    for (index, tab) in widths.iter().enumerate() {
        if index == current {
            continue;
        }
        if used + tab + TAB_GAP > room {
            break;
        }
        used += tab + TAB_GAP;
        kept.push(index);
    }
    kept.sort_unstable();
    kept.retain(|index| *index < widths.len());
    kept
}

impl RenderOnce for Tabs {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let palette = palette(window, cx);
        let current = self.current;
        let on_select = self.on_select;
        let tab = move |index: usize, label: SharedString, limit: Option<f32>| {
            let hover = palette.text_2;
            let tab = div()
                .id(("tab", index))
                .px(px(TAB_PAD))
                .py(px(5.0))
                .rounded_full()
                .whitespace_nowrap()
                .when_some(limit, |tab, width| {
                    let full = label.clone();
                    tab.max_w(px(width)).truncate().tooltip(move |_, cx| Tooltip::view(full.clone(), cx))
                })
                .cursor_pointer()
                .child(label);
            let tab = if index == current {
                tab.text_color(palette.text).bg(palette.white(0.12)).font_weight(FontWeight::SEMIBOLD)
            } else if self.menu_cursor == Some(index) {
                tab.text_color(palette.text).bg(palette.white(0.12))
            } else {
                tab.text_color(palette.text_3).hover(move |style| style.text_color(hover))
            };
            match on_select.clone() {
                Some(handler) => tab.on_click(move |_, window, cx| handler(index, window, cx)),
                None => tab,
            }
        };
        let row = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(TAB_GAP))
            .text_size(px(text::BODY.size))
            .line_height(px(text::BODY.line));
        let Some(fit) = self.fit else {
            return row.children(self.labels.into_iter().enumerate().map(|(index, label)| tab(index, label, None)));
        };
        let (kept, hidden) = split_tabs(&self.labels, current, fit.width, window, cx);
        // The current tab stays even when its full label and More cannot both fit.
        let limit = if kept.len() == 1 {
            let reserved = if hidden.is_empty() {
                0.0
            } else {
                let chip = SharedString::from(format!("More · {}", hidden.len()));
                tab_label_width(&chip, FontWeight::NORMAL, window, cx) + TAB_GAP
            };
            let room = (fit.width - reserved).max(0.0);
            (tab_label_width(&self.labels[kept[0]], FontWeight::SEMIBOLD, window, cx) > room).then_some(room)
        } else {
            None
        };
        let row = row.children(kept.iter().map(|index| tab(*index, self.labels[*index].clone(), limit)));
        if hidden.is_empty() {
            return row;
        }
        let toggle = fit.on_toggle.clone();
        let menu = fit.menu_open.then(|| {
            let close = fit.on_toggle;
            gpui::deferred(
                gpui::anchored().offset(gpui::point(px(0.0), px(32.0))).snap_to_window_with_margin(px(8.0)).child(
                    div()
                        .id("tabs-more-menu")
                        .occlude()
                        .on_mouse_down_out(move |_, window, cx| close(window, cx))
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .p(px(6.0))
                        .rounded(px(14.0))
                        .bg(Rgba { a: 0.97, ..palette.overlay })
                        .border_1()
                        .border_color(palette.white(0.14))
                        .shadow(theme::drop_shadow(12.0, 30.0, -8.0, 0.75))
                        .children(hidden.iter().map(|index| tab(*index, self.labels[*index].clone(), None))),
                ),
            )
            .with_priority(1)
        });
        row.child(
            div()
                .id("tabs-more")
                .relative()
                .px(px(TAB_PAD))
                .py(px(5.0))
                .rounded_full()
                .whitespace_nowrap()
                .cursor_pointer()
                .text_color(palette.text_3)
                .hover(move |style| style.text_color(palette.text_2))
                .when(fit.menu_open, |chip| chip.bg(palette.white(0.08)))
                // While open, a press on More is already a press outside the menu.
                .when(!fit.menu_open, |chip| {
                    chip.on_mouse_down(gpui::MouseButton::Left, move |_, window, cx| toggle(window, cx))
                })
                .child(SharedString::from(format!("More · {}", hidden.len())))
                .children(menu),
        )
    }
}

/// The view shown as a tooltip.
pub struct Tooltip {
    text: SharedString,
}

impl Tooltip {
    /// A tooltip view for GPUI's `tooltip` hook.
    pub fn view(text: impl Into<SharedString>, cx: &mut App) -> AnyView {
        let text = text.into();
        cx.new(|_| Tooltip { text }).into()
    }
}

impl Render for Tooltip {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = palette(window, cx);
        let theme = Theme::global(cx);
        div().pt(px(6.0)).child(
            div()
                .px(px(9.0))
                .py(px(5.0))
                .rounded(px(radius::ROW))
                .bg(Rgba { a: 0.96, ..palette.overlay })
                .border_1()
                .border_color(palette.white(0.14))
                .shadow(theme::drop_shadow(8.0, 20.0, -6.0, 0.7))
                .font_family(theme.font_family())
                .text_color(palette.text_2)
                .text_size(px(text::SMALL.size))
                .line_height(px(text::SMALL.line))
                .child(self.text.clone()),
        )
    }
}
