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

/// A pill-shaped button with a label and an optional icon.
#[derive(IntoElement)]
pub struct Button {
    id: ElementId,
    label: SharedString,
    icon: Option<Icon>,
    style: ButtonStyle,
    on_click: Option<ClickHandler>,
}

impl Button {
    /// A secondary button.
    pub fn new(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Self {
        Self { id: id.into(), label: label.into(), icon: None, style: ButtonStyle::default(), on_click: None }
    }

    /// Puts an icon before the label.
    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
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
        let color = if self.active { palette.text_2 } else { palette.text_3 };
        let hover = palette.white(0.09);
        div()
            .id(self.id)
            .size(px(28.0))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .rounded(px(radius::ROW))
            .cursor_pointer()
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

/// A row of tabs, one of them current.
#[derive(IntoElement)]
pub struct Tabs {
    labels: Vec<SharedString>,
    current: usize,
    on_select: Option<std::rc::Rc<SelectHandler>>,
}

impl Tabs {
    /// Tabs with the given labels; `current` is the index of the selected one.
    pub fn new(labels: impl IntoIterator<Item = impl Into<SharedString>>, current: usize) -> Self {
        Self { labels: labels.into_iter().map(Into::into).collect(), current, on_select: None }
    }

    /// Calls `handler` with the index of a tab when it is clicked.
    pub fn on_select(mut self, handler: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_select = Some(std::rc::Rc::new(Box::new(handler)));
        self
    }
}

impl RenderOnce for Tabs {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let palette = palette(window, cx);
        let current = self.current;
        let on_select = self.on_select;
        div().flex().flex_none().gap(px(4.0)).text_size(px(text::BODY.size)).line_height(px(text::BODY.line)).children(
            self.labels.into_iter().enumerate().map(move |(index, label)| {
                let hover = palette.text_2;
                let tab = div()
                    .id(("tab", index))
                    .px(px(12.0))
                    .py(px(5.0))
                    .rounded_full()
                    .whitespace_nowrap()
                    .cursor_pointer()
                    .child(label);
                let tab = if index == current {
                    tab.text_color(palette.text).bg(palette.white(0.12)).font_weight(FontWeight::SEMIBOLD)
                } else {
                    tab.text_color(palette.text_3).hover(move |style| style.text_color(hover))
                };
                match on_select.clone() {
                    Some(handler) => tab.on_click(move |_, window, cx| handler(index, window, cx)),
                    None => tab,
                }
            }),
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
