//! The small pieces: buttons, chips, key caps, tabs and tooltips.
//!
//! All of them are plain elements: built where they are used, coloured from the
//! current [`Palette`], and reporting clicks through a callback.

mod outline;

pub use outline::Outline;

use gpui::{
    AnyElement, AnyView, App, ClickEvent, Context, ElementId, FontWeight, IntoElement, Rgba, SharedString, Window, div,
    prelude::*, px,
};

use crate::{
    icon::{Icon, icon},
    menu_scroll::MenuScroll,
    motion::{Clock, Motion, Time, Tween},
    theme::{self, Theme, radius, text},
    tint::Palette,
};

type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

const FOCUS: Motion = Motion { seconds: 0.15, ..Motion::FADE };

/// Interpolate a control's focus or visibility, including a reversal mid-fade.
pub fn focus_fade(id: impl Into<ElementId>, active: bool, window: &mut Window, cx: &mut App) -> f32 {
    // The same element can independently track pointer hover with a Tween.
    struct Focus(Tween);
    let target = f32::from(active);
    let state = window.use_keyed_state(id, cx, |_, _| Focus(Tween::fixed(target)));
    state.update(cx, |Focus(fade), cx| {
        let clock = Clock::global(cx);
        let now = clock.now();
        follow(fade, target, FOCUS, clock, now);
        if !fade.done(now) {
            crate::debug::animate(window, cx, "control focus");
        }
        fade.value(now)
    })
}

/// Keep the rating visible even when the title scrolls or gets cut off.
pub fn explicit_badge(color: Rgba) -> gpui::Div {
    // Font bearings shift a single glyph inside the small square.
    let letter = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 12 12">
        <path fill="white" d="M3 2h6v1H4v2.5h4.5v1H4V9h5v1H3Z"/></svg>"#;
    div()
        .flex_none()
        .size(px(14.0))
        .rounded(px(3.0))
        .border_1()
        .border_color(Rgba { a: color.a * 0.6, ..color })
        .flex()
        .items_center()
        .justify_center()
        .child(gpui::svg().data(letter.as_slice()).size(px(10.)).text_color(color))
}

/// Place the rating after a title without changing the layout of unrated rows.
pub fn rated_title(title: gpui::Div, explicit: bool, color: Rgba) -> gpui::Div {
    if !explicit {
        return title;
    }
    div().flex().min_w_0().items_center().gap(px(5.0)).child(title.min_w_0()).child(explicit_badge(color))
}

/// A marquee fills its canvas. Measure the text so the badge follows short titles too.
pub(crate) fn rated_marquee(title: gpui::Div, text: SharedString, color: Rgba) -> gpui::Div {
    let measured = div()
        .relative()
        .whitespace_nowrap()
        .overflow_hidden()
        .child(div().opacity(0.0).child(crate::format::label(text)))
        .child(div().absolute().inset_0().child(title));
    rated_title(measured, true, color)
}

pub(crate) const LIKE_SIZE: f32 = 24.;

pub(crate) fn heart_icon(solid: bool) -> gpui::Svg {
    macro_rules! shape {
        ($fill:literal) => {
            concat!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill=""#,
                $fill,
                r#"" stroke="white" stroke-width="2" stroke-linejoin="round"><path d="M12 21 4 13C-3 5 7 0 12 6C17 0 27 5 20 13Z"/></svg>"#
            ).as_bytes()
        };
    }
    gpui::svg().data(if solid { shape!("white") } else { shape!("none") })
}

/// Keep the outline in place as the solid heart fades in or out.
pub fn like_button(
    id: impl Into<ElementId>,
    liked: bool,
    window: &mut Window,
    cx: &mut App,
) -> gpui::Stateful<gpui::Div> {
    let id = id.into();
    let p = palette(window, cx);
    let fill = focus_fade(id.clone(), liked, window, cx);
    let color = crate::tint::mix(p.text_2, p.accent_soft, fill);
    let heart = |solid| heart_icon(solid).size(px(16.)).text_color(color);
    button_surface(id, p.white(0.), p.white(0.14), window, cx)
        .size(px(LIKE_SIZE))
        .rounded_full()
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .child(heart(fill >= 1.))
        .when(fill > 0. && fill < 1., |button| {
            button.child(div().absolute().top(px(4.)).left(px(4.)).opacity(fill).child(heart(true)))
        })
        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

/// The colours at this moment, for elements that are not views. Like
/// [`theme::Frame::begin`], it asks for the next frame of the view being drawn
/// while the colours are changing, so an element keeps following a cross-fade
/// whatever view it is placed in.
pub fn palette(window: &mut Window, cx: &App) -> Palette {
    theme::Frame::sample(window, cx).palette
}

fn follow(tween: &mut Tween, target: f32, motion: Motion, clock: &Clock, now: Time) {
    if tween.target() != target {
        *tween = clock.tween_at(now, tween.value(now), target, motion);
    }
}

/// A toolbar button with a fading background and immediate press feedback.
pub fn button_surface(
    id: impl Into<ElementId>,
    rest: Rgba,
    hover: Rgba,
    window: &mut Window,
    cx: &mut App,
) -> gpui::Stateful<gpui::Div> {
    let (surface, amount) = hover_surface(id, window, cx, |_, _, _| {});
    surface.bg(crate::tint::mix(rest, hover, amount)).cursor_pointer().active(|style| style.opacity(0.8))
}

/// A keyed element and the current strength of its hover effect. Share one
/// listener with the caller so entering a row can also update its tooltip.
pub fn hover_surface(
    id: impl Into<ElementId>,
    window: &mut Window,
    cx: &mut App,
    on_hover: impl Fn(&bool, &mut Window, &mut App) + 'static,
) -> (gpui::Stateful<gpui::Div>, f32) {
    animate_hover(div().id(id), window, cx, on_hover)
}

fn animate_hover(
    element: gpui::Stateful<gpui::Div>,
    window: &mut Window,
    cx: &mut App,
    on_hover: impl Fn(&bool, &mut Window, &mut App) + 'static,
) -> (gpui::Stateful<gpui::Div>, f32) {
    let Some(id) = gpui::Element::id(&element) else { return (element, 0.0) };
    let state = window.use_keyed_state(id, cx, |_, _| Tween::fixed(0.0));
    let now = Clock::global(cx).now();
    let fade = state.read(cx);
    if !fade.done(now) {
        crate::debug::animate(window, cx, "button");
    }
    let amount = fade.value(now);
    let surface = element.on_hover(move |inside, window, cx| {
        state.update(cx, |fade, cx| {
            let clock = Clock::global(cx);
            let motion = Motion { seconds: 0.12, ..Motion::POPUP_SHOW };
            follow(fade, f32::from(*inside), motion, clock, clock.now());
            cx.notify();
        });
        on_hover(inside, window, cx);
    });
    (surface, amount)
}

/// Hover feedback for links and other elements built outside a view's render method.
/// The wrapped element keeps its own layout, hit box and click handlers.
#[derive(IntoElement)]
pub struct HoverTint {
    element: gpui::Stateful<gpui::Div>,
    rest: Rgba,
    hover: Rgba,
    ink: Option<(Rgba, Rgba)>,
}

impl HoverTint {
    /// Interpolate between two background colours.
    pub fn new(element: gpui::Stateful<gpui::Div>, rest: Rgba, hover: Rgba) -> Self {
        Self { element, rest, hover, ink: None }
    }

    /// Interpolate text colour alongside the background.
    pub fn ink(mut self, rest: Rgba, hover: Rgba) -> Self {
        self.ink = Some((rest, hover));
        self
    }
}

impl RenderOnce for HoverTint {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (element, amount) = animate_hover(self.element, window, cx, |_, _, _| {});
        element
            .bg(crate::tint::mix(self.rest, self.hover, amount))
            .when_some(self.ink, |element, (rest, hover)| element.text_color(crate::tint::mix(rest, hover, amount)))
    }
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
    shortcut_active: Option<bool>,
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
            shortcut_active: None,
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

    /// Reserve room for one key and fade it in when its section has focus.
    pub fn section_shortcut(mut self, key: &'static str, active: bool) -> Self {
        self.shortcut = Some(key.into());
        self.shortcut_active = Some(active);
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
        let hint = self.shortcut_active.map(|active| focus_fade(self.id.clone(), active, window, cx));
        // A button fading out with its message no longer has a click target.
        let surface = if self.on_click.is_some() {
            button_surface(self.id, background, hover, window, cx)
        } else {
            div().id(self.id).bg(background)
        };
        surface
            .h(px(28.0))
            .px(px(13.0))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.0))
            .rounded_full()
            .text_color(foreground)
            .text_size(px(text::SMALL.size))
            .line_height(px(text::SMALL.line))
            .when(self.style == ButtonStyle::Primary, |button| button.font_weight(FontWeight::SEMIBOLD))
            .when_some(self.icon, |button, glyph| button.child(icon(glyph, 11.0, foreground)))
            .when_some(hint, |button, amount| button.pl(px(13.0 + 13.0 * (1.0 - amount))).pr(px(13.0 * amount)))
            .child(self.label)
            .when_some(self.shortcut, |button, label| {
                if let Some(amount) = hint {
                    button.child(div().flex_none().opacity(amount).child(Kbd::new(label)))
                } else {
                    button.child(Kbd::new(label))
                }
            })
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
        button_surface(self.id, palette.white(if self.active { 0.13 } else { 0.0 }), hover, window, cx)
            .size(px(28.0))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .rounded(px(radius::ROW))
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
        button_surface(self.id, palette.accent_wash(0.13), hover, window, cx)
            .h(px(22.0))
            .px(px(9.0))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(5.0))
            .rounded_full()
            .text_color(palette.accent_soft)
            .text_size(px(11.5))
            .line_height(px(text::SMALL.line))
            .whitespace_nowrap()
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

/// Tabs available for selection in the open menu.
#[derive(Clone, Copy)]
pub enum TabMenu {
    /// Every tab, even when the filter takes the place of the strip.
    All,
    /// Only tabs behind More.
    Hidden {
        /// Space reserved for the strip when the menu opened.
        room: f32,
    },
}

struct Fit {
    width: Option<f32>,
    menu: Option<TabMenu>,
    on_toggle: ToggleHandler,
}

/// The active tab moves under a cached title strip. The strip records the
/// row during prepaint so its text and hitboxes can stay put during the slide.
#[derive(Clone, Default)]
pub struct TabHighlight(crate::sized::LiveSlot<Slide>);

#[derive(Clone, Copy)]
struct Slide {
    left: Tween,
    width: Tween,
    color: Rgba,
}

impl TabHighlight {
    /// Mount directly behind the title strip that owns the tabs.
    pub fn underlay(&self) -> impl Fn() -> AnyElement + use<> {
        let slot = self.0.clone();
        move || {
            slot.paint_at(|mut bounds, slide, window, cx| {
                let now = Clock::global(cx).now();
                // Match layout's rounding of the left inset and width separately.
                // Otherwise moving a tab can take a pixel off its width.
                let offset =
                    |value: Tween| window.pixel_snap(px(value.value(now))) - window.pixel_snap(px(value.target()));
                bounds.origin.x += offset(slide.left);
                bounds.size.width += offset(slide.width);
                let radius = bounds.size.height.min(bounds.size.width) * 0.5;
                window.paint_quad(gpui::fill(bounds, slide.color).corner_radii(radius));
                if !slide.left.done(now) || !slide.width.done(now) {
                    crate::debug::animate(window, cx, "tabs");
                }
            })
        }
    }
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
    menu_scroll: MenuScroll,
    on_point: Option<std::rc::Rc<SelectHandler>>,
    on_select: Option<std::rc::Rc<SelectHandler>>,
    fit: Option<Fit>,
    highlight: Option<(TabHighlight, f32)>,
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
            labels: labels.into_iter().map(|label| crate::format::label(label.into())).collect(),
            current,
            menu_cursor: None,
            menu_scroll: MenuScroll::default(),
            on_point: None,
            on_select: None,
            fit: None,
            highlight: None,
        }
    }

    /// Calls `handler` with the index of a tab when it is clicked.
    pub fn on_select(mut self, handler: impl Fn(usize, &mut Window, &mut App) + 'static) -> Self {
        self.on_select = Some(std::rc::Rc::new(Box::new(handler)));
        self
    }

    /// Let the shell animate the highlight independently of the title strip.
    pub fn highlight(mut self, slot: TabHighlight, opacity: f32) -> Self {
        slot.0.clear();
        self.highlight = Some((slot, opacity));
        self
    }

    /// Fit as many tabs as possible beside More. Without room for the strip,
    /// keep the keyboard menu available on its own.
    pub fn fit(
        mut self,
        width: Option<f32>,
        menu: Option<TabMenu>,
        on_toggle: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        self.fit = Some(Fit { width, menu, on_toggle: std::rc::Rc::new(on_toggle) });
        self
    }

    /// Shares the menu selection between the keyboard and pointer.
    pub fn menu_cursor(
        mut self,
        cursor: Option<usize>,
        scroll: MenuScroll,
        point: impl Fn(usize, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.menu_cursor = cursor;
        self.menu_scroll = scroll;
        self.on_point = Some(std::rc::Rc::new(Box::new(point)));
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
            let chip = SharedString::from(honeyamp_i18n::format("ui-more", &[("count", hidden.into())]));
            visible + tab_label_width(&chip, FontWeight::NORMAL, window, cx) + TAB_GAP * kept.len() as f32
        };
        occupied <= width
    }
}

fn tab_label_width(label: &SharedString, weight: FontWeight, window: &mut Window, cx: &App) -> f32 {
    label_width(label, weight, text::BODY.size, window, cx) + 2.0 * TAB_PAD
}

/// Width of a single line in the current theme's font, in logical pixels.
pub fn label_width(label: &SharedString, weight: FontWeight, size: f32, window: &Window, cx: &App) -> f32 {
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
    let shaped = window.text_system().shape_line(crate::format::label(label.clone()), px(size), &[run], None);
    f32::from(shaped.width).ceil()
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

/// Keep the current tab legible when it cannot share the strip with More.
/// The current label and a chevron then open the same hidden tabs menu.
fn single_tab_width(tab: f32, room: f32, more: f32) -> (f32, bool) {
    let available = (room - more - TAB_GAP).max(0.);
    if available < tab.min(MORE_CHIP) { ((tab + 12.).min(room.max(0.)), true) } else { (tab.min(available), false) }
}

/// Center the initial choice. On resize, move only as far as necessary to keep
/// the selected row visible, leaving the same padding at both ends.
fn tab_scroll(initial: Option<f32>, index: usize, count: usize, pitch: f32, height: f32) -> f32 {
    let top = pitch * index as f32;
    let overflow = (12. + pitch * count as f32 - height).max(0.);
    let room = (height - 12. - pitch).max(0.);
    initial.unwrap_or(top - room * 0.5).clamp(top - room, top).clamp(0., overflow).round()
}

struct TabMotion {
    current: usize,
    left: Tween,
    width: Tween,
    menu: Tween,
    extent: f32,
    menu_height: f32,
    anchor: f32,
    items: Vec<SharedString>,
    cursor: Option<usize>,
    highlight: Option<f32>,
    scroll: gpui::Pixels,
}

impl TabMotion {
    fn select(&mut self, current: usize, left: f32, width: f32, clock: &Clock, now: Time) {
        if current == self.current {
            // A reflow should track the layout exactly, even during a resize.
            if self.left.target() != left || self.width.target() != width {
                self.left = Tween::fixed(left);
                self.width = Tween::fixed(width);
            }
            return;
        }
        self.current = current;
        let slide = Motion { moves: true, ..Motion::POPUP_SHOW };
        follow(&mut self.left, left, slide, clock, now);
        follow(&mut self.width, width, slide, clock, now);
    }
}

impl RenderOnce for Tabs {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let palette = palette(window, cx);
        let current = self.current;
        let on_select = self.on_select;
        let strip = self.fit.as_ref().is_none_or(|fit| fit.width.is_some());
        let mut widths = if strip { tab_widths(&self.labels, window, cx) } else { Vec::new() };
        let room = self.fit.as_ref().and_then(|fit| fit.width).unwrap_or(f32::INFINITY);
        let kept = tabs_that_fit(&widths, current, room);
        let hidden: Vec<_> = (0..widths.len()).filter(|index| !kept.contains(index)).collect();
        let chip = SharedString::from(honeyamp_i18n::format("ui-more", &[("count", hidden.len().into())]));
        let mut clipped = false;
        let mut compact = false;
        if let [index] = kept.as_slice() {
            let tab = widths[*index];
            if hidden.is_empty() {
                widths[*index] = tab.min(room.max(0.));
            } else {
                let more = tab_label_width(&chip, FontWeight::NORMAL, window, cx);
                (widths[*index], compact) = single_tab_width(tab, room, more);
            }
            clipped = widths[*index] < tab;
        }
        let visible = if compact { &[][..] } else { kept.as_slice() };
        let left = kept.iter().take_while(|&&i| i != current).map(|&i| widths[i] + TAB_GAP).sum();
        let width = widths.get(current).copied().unwrap_or_default();
        let menu = self.fit.as_ref().and_then(|fit| fit.menu);
        let all = matches!(menu, Some(TabMenu::All));
        let open = menu.is_some() && if all { !self.labels.is_empty() } else { !hidden.is_empty() };
        let tabs = window.use_keyed_state("tabs-motion", cx, |_, _| TabMotion {
            current,
            left: Tween::fixed(left),
            width: Tween::fixed(width),
            menu: Tween::fixed(0.0),
            extent: 0.0,
            menu_height: 0.0,
            anchor: 0.0,
            items: Vec::new(),
            cursor: None,
            highlight: None,
            scroll: px(0.0),
        });
        let row_height = text::BODY.line + 10.0;
        let viewport = crate::shell::content_size(window);
        let available = (f32::from(viewport.height) - 72.0).max(row_height + 14.0);
        let now = Clock::global(cx).now();
        tabs.update(cx, |state, cx| {
            let clock = Clock::global(cx);
            state.select(current, left, width, clock, now);
            follow(
                &mut state.menu,
                f32::from(open),
                if open { crate::context_menu::SHOW } else { Motion::POPUP_HIDE },
                clock,
                now,
            );
            if open {
                state.extent = if clock.reduce_motion() { 1.0 } else { state.menu.value(now) };
                if all {
                    state.anchor = if strip { left } else { 0. };
                    state.items.clone_from(&self.labels);
                    state.cursor = self.menu_cursor.filter(|&i| i < state.items.len());
                } else {
                    state.anchor = visible.iter().map(|&i| widths[i] + TAB_GAP).sum();
                    state.items = hidden.iter().map(|&i| self.labels[i].clone()).collect();
                    state.cursor = hidden.iter().position(|&i| Some(i) == self.menu_cursor);
                }
                let pitch = row_height + 2.;
                let height = (12. + pitch * state.items.len() as f32).min(available);
                let scroll = &self.menu_scroll;
                if let Some(slot) = state.cursor {
                    let fresh = scroll.handle.bounds_for_item(slot).is_none();
                    if fresh || state.menu_height != height {
                        let current = (!fresh).then(|| -f32::from(scroll.handle.offset().y));
                        let top = tab_scroll(current, slot, state.items.len(), pitch, height);
                        scroll.stop();
                        scroll.handle.set_offset(gpui::point(px(0.), px(-top)));
                    }
                }
                state.menu_height = height;
                state.highlight = self.menu_scroll.advance(state.cursor, clock, now, window.scale_factor());
                state.scroll = self.menu_scroll.handle.offset().y;
            } else if state.menu.done(now) {
                state.items.clear();
                state.highlight = None;
            }
        });
        let state = tabs.read(cx);
        if self.highlight.is_none() && (!state.left.done(now) || !state.width.done(now))
            || !state.menu.done(now)
            || open && state.highlight.is_some()
        {
            crate::debug::animate(window, cx, "tabs");
        }
        let row = div()
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(TAB_GAP))
            .text_size(px(text::BODY.size))
            .line_height(px(text::BODY.line))
            .map(|row| match self.highlight {
                Some((slot, opacity)) => row.child(
                    slot.0
                        .placeholder(Slide {
                            left: state.left,
                            width: state.width,
                            color: palette.white(0.12 * opacity),
                        })
                        .absolute()
                        .left(px(state.left.target()))
                        .top_0()
                        .bottom_0()
                        .w(px(state.width.target())),
                ),
                None => row.child(
                    div()
                        .absolute()
                        .left(px(state.left.value(now)))
                        .top_0()
                        .bottom_0()
                        .w(px(state.width.value(now)))
                        .rounded_full()
                        .bg(palette.white(0.12)),
                ),
            })
            .children(visible.iter().map(|&index| {
                let label = self.labels[index].clone();
                let (tab, amount) = hover_surface(("tab", index), window, cx, |_, _, _| {});
                tab.w(px(widths[index]))
                    .flex_none()
                    .py(px(5.0))
                    .text_center()
                    .whitespace_nowrap()
                    .when(clipped, |tab| {
                        let full = label.clone();
                        tab.px(px(TAB_PAD)).truncate().tooltip(move |_, cx| Tooltip::view(full.clone(), cx))
                    })
                    .cursor_pointer()
                    .text_color(crate::tint::mix(palette.text_3, palette.text_2, amount))
                    .when(index == current, |tab| tab.text_color(palette.text).font_weight(FontWeight::SEMIBOLD))
                    .when_some(on_select.clone(), |tab, handler| {
                        tab.on_click(move |_, window, cx| handler(index, window, cx))
                    })
                    .child(label)
            }));
        let Some(fit) = self.fit else { return row };
        let row =
            if strip { row } else { div().relative().text_size(px(text::BODY.size)).line_height(px(text::BODY.line)) };
        let toggle = fit.on_toggle.clone();
        let state = tabs.read(cx);
        let menu = (open || !state.menu.done(now)).then(|| {
            let close = fit.on_toggle;
            let progress = state.menu.value(now);
            let extent = state.extent;
            let natural = px(14.0
                + state
                    .items
                    .iter()
                    .map(|label| tab_label_width(label, FontWeight::NORMAL, window, cx))
                    .fold(0.0, f32::max));
            let width = natural.min((viewport.width - px(16.0)).max(px(14.0)));
            let height = px(state.menu_height.min(available));
            let (shown_width, shown_height) = crate::context_menu::revealed_size(width, height, extent);
            let rows = state.items.iter().enumerate().map(|(slot, label)| {
                let top = 7.0 + slot as f32 * (row_height + 2.0) + f32::from(state.scroll);
                let alpha = if shown_height >= height {
                    1.0
                } else {
                    ((f32::from(shown_height) - top) / row_height * 2.0 - 1.0).clamp(0.0, 1.0)
                };
                let row = div()
                    .id(("more-tab", slot))
                    .relative()
                    .flex_none()
                    .opacity(alpha)
                    .px(px(TAB_PAD))
                    .py(px(5.0))
                    .rounded_full()
                    .whitespace_nowrap()
                    .text_color(palette.text_3)
                    .when(state.cursor == Some(slot), |row| {
                        row.text_color(palette.text).child(
                            div()
                                .absolute()
                                .left_0()
                                .top(px(state.highlight.unwrap_or_default()))
                                .size_full()
                                .rounded_full()
                                .bg(palette.white(0.12)),
                        )
                    })
                    .map(|row| {
                        if natural > width && px(tab_label_width(label, FontWeight::NORMAL, window, cx) + 14.) > width {
                            let full = label.clone();
                            // Clip the text alone so the highlight can move between rows.
                            row.child(div().w_full().truncate().child(label.clone()))
                                .tooltip(move |_, cx| Tooltip::view(full.clone(), cx))
                        } else {
                            row.child(label.clone())
                        }
                    });
                if !open {
                    return row.top(state.scroll);
                }
                let index = if all { slot } else { hidden[slot] };
                row.cursor_pointer()
                    .when_some(self.on_point.clone(), |row, point| {
                        row.on_mouse_move(move |_, window, cx| {
                            cx.stop_propagation();
                            point(index, window, cx);
                        })
                    })
                    .when_some(on_select.clone(), |row, handler| {
                        row.on_click(move |_, window, cx| handler(index, window, cx))
                    })
            });
            gpui::deferred(
                gpui::anchored()
                    .offset(gpui::point(px(state.anchor), px(32.0)))
                    .snap_to_window_with_margin(px(8.0))
                    .child(
                        div().w(width).h(height).child(
                            div()
                                .id("tabs-more-menu")
                                .w(shown_width)
                                .h(shown_height)
                                .overflow_hidden()
                                .opacity(progress)
                                .when(open, |menu| {
                                    menu.occlude().on_mouse_down_out(move |_, window, cx| close(window, cx))
                                })
                                .rounded(px(14.0))
                                .bg(Rgba { a: 0.97, ..palette.overlay })
                                .border_1()
                                .border_color(palette.white(0.14))
                                .shadow(theme::drop_shadow(12.0, 30.0, -8.0, 0.75))
                                .child(
                                    div()
                                        .absolute()
                                        .top_0()
                                        .left_0()
                                        .w(width - px(2.0))
                                        .h(height - px(2.0))
                                        .id("more-scroll")
                                        .when(open, |list| {
                                            let scroll = self.menu_scroll.clone();
                                            list.overflow_y_scroll()
                                                .track_scroll(&scroll.handle)
                                                .on_scroll(move |_, _, _| scroll.stop())
                                        })
                                        .when(!open, |list| list.overflow_hidden())
                                        .flex()
                                        .flex_col()
                                        .gap(px(2.0))
                                        .p(px(6.0))
                                        .children(rows),
                                ),
                        ),
                    ),
            )
            .with_priority(1)
        });
        // Keep the anchor fixed until the outgoing menu has faded, even if a
        // new tab takes a different amount of space or there is no More chip.
        // A direct absolute child of the flex row would be vertically centered
        // against the strip and overlap it when the list is tall.
        let row = row.when_some(menu, |row, menu| row.child(div().absolute().left_0().top_0().child(menu)));
        if !strip || hidden.is_empty() {
            return row;
        }
        let (more, amount) = hover_surface("tabs-more", window, cx, |_, _, _| {});
        row.child(
            more.relative()
                .px(px(TAB_PAD))
                .py(px(5.0))
                .rounded_full()
                .whitespace_nowrap()
                .cursor_pointer()
                .text_color(crate::tint::mix(palette.text_3, palette.text_2, amount))
                .when(open && !all, |chip| chip.bg(palette.white(0.08)))
                // While open, a press on More is already a press outside the menu.
                .when(!open, |chip| {
                    chip.on_mouse_down(gpui::MouseButton::Left, move |_, window, cx| toggle(window, cx))
                })
                .map(|more| {
                    if !compact {
                        return more.child(chip);
                    }
                    let label = self.labels[current].clone();
                    let hint = format!("{label} · {chip}");
                    more.w(px(width))
                        .px(px(8.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .gap(px(4.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.text)
                        .bg(palette.white(0.08 * amount))
                        .when(width >= 60., |more| more.child(div().min_w_0().truncate().child(label)))
                        .child(icon(Icon::ChevronDown, 12., palette.text))
                        .when(!open, |more| more.tooltip(move |_, cx| Tooltip::view(hint.clone(), cx)))
                }),
        )
    }
}

/// The view shown as a tooltip.
pub struct Tooltip {
    text: SharedString,
    shown: Tween,
}

impl Tooltip {
    /// A tooltip view for GPUI's `tooltip` hook.
    pub fn view(text: impl Into<SharedString>, cx: &mut App) -> AnyView {
        let text = text.into();
        cx.new(|cx| Self::new(text, cx)).into()
    }

    fn new(text: SharedString, cx: &App) -> Self {
        Self { text, shown: Clock::global(cx).tween(0.0, 1.0, Motion::POPUP_SHOW) }
    }

    /// The hover delay can outlast the action that changed the button. Read its
    /// label on opening and keep it current while the pointer stays still.
    pub(crate) fn observing<T: 'static>(
        source: &gpui::Entity<T>,
        label: fn(&T) -> SharedString,
        cx: &mut App,
    ) -> AnyView {
        cx.new(|cx| {
            cx.observe(source, move |this: &mut Self, source, cx| {
                let text = label(source.read(cx));
                if this.text != text {
                    this.text = text;
                    cx.notify();
                }
            })
            .detach();
            Self::new(label(source.read(cx)), cx)
        })
        .into()
    }
}

impl Render for Tooltip {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = palette(window, cx);
        let now = Clock::global(cx).now();
        if !self.shown.done(now) {
            crate::debug::animate(window, cx, "tooltip");
        }
        let theme = Theme::global(cx);
        div().pt(px(6.0)).opacity(self.shown.value(now)).child(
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
                .child(crate::fades::LiveLabel::new("tip-label", self.text.clone())),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn focus_handoff_stays_complementary_through_a_reversal() {
        let mut clock = Clock::new();
        clock.set_reduce_motion(true);
        let mut station = Tween::fixed(1.);
        let mut tile = Tween::fixed(0.);
        follow(&mut station, 0., FOCUS, &clock, Time(0.));
        follow(&mut tile, 1., FOCUS, &clock, Time(0.));
        let now = Time(0.05);
        let mid = tile.value(now);
        assert!(mid > 0. && mid < 1.);
        assert!((station.value(now) + mid - 1.).abs() < 0.001);
        follow(&mut station, 1., FOCUS, &clock, now);
        follow(&mut tile, 0., FOCUS, &clock, now);
        assert_eq!(tile.value(now), mid);
        assert!((station.value(Time(0.10)) + tile.value(Time(0.10)) - 1.).abs() < 0.001);
        assert_eq!(tile.value(Time(0.21)), 0.);
        assert_eq!(station.value(Time(0.21)), 1.);
    }

    #[test]
    fn crowded_tabs_use_one_menu_without_pushing_buttons_out_of_the_window() {
        assert_eq!(single_tab_width(67., 77., 72.), (77., true));
        assert_eq!(single_tab_width(67., 143., 72.), (67., false));
        assert_eq!(single_tab_width(180., 116., 96.), (116., true));
        assert_eq!(single_tab_width(180., 200., 96.), (100., false));
    }

    #[test]
    fn initial_tab_scroll_reveals_the_current_tab_even_at_the_ends() {
        for available in [41., 254., 438., 1200.] {
            for i in 0..36 {
                let top = 7. + i as f32 * 29. - tab_scroll(None, i, 36, 29., available);
                assert!(top >= 7. && top + 27. <= available - 7., "index {i} at {top} in {available}");
            }
        }
        assert_eq!(tab_scroll(None, 17, 36, 29., 419.), 304.);
        assert_eq!(tab_scroll(Some(300.), 17, 36, 29., 419.), 300.);
        assert_eq!(tab_scroll(Some(300.), 17, 36, 29., 180.), 354.);
        assert_eq!(tab_scroll(Some(815.), 35, 36, 29., 438.), 618.);
    }

    #[test]
    fn tab_reversal_starts_at_the_visible_position_and_size() {
        let mut clock = Clock::new();
        let mut tabs = TabMotion {
            current: 0,
            left: Tween::fixed(0.0),
            width: Tween::fixed(64.0),
            menu: Tween::fixed(0.0),
            extent: 0.0,
            menu_height: 0.0,
            anchor: 0.0,
            items: Vec::new(),
            cursor: None,
            highlight: None,
            scroll: px(0.0),
        };
        tabs.select(2, 160.0, 124.0, &clock, Time(0.0));
        let now = Time(0.06);
        let at = (tabs.left.value(now), tabs.width.value(now));
        assert!(at.0 > 0.0 && at.0 < 160.0 && at.1 > 64.0 && at.1 < 124.0);
        tabs.select(0, 0.0, 64.0, &clock, now);
        assert_eq!((tabs.left.value(now), tabs.width.value(now)), at);
        assert_eq!(tabs.left.value(Time(1.0)), 0.0);
        tabs.select(0, 0.0, 45.0, &clock, Time(1.0));
        assert_eq!(tabs.width.value(Time(1.0)), 45.0);
        clock.set_reduce_motion(true);
        tabs.select(1, 68.0, 94.0, &clock, now);
        assert_eq!((tabs.left.value(now), tabs.width.value(now)), (68.0, 94.0));
    }
}
