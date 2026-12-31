//! The layout of the main window.
//!
//! A strip at the top that doubles as the title bar, a glass panel on either side
//! that slides away, the content between them lying directly on the ground, and the
//! player bar at the bottom. The [`Shell`] owns the ground ([`Backdrop`]) and the
//! panel animation; what is inside the regions is supplied as views.

use std::{cell::Cell, rc::Rc, sync::Arc};

use gpui::{
    AnyView, App, Context, CursorStyle, Decorations, Div, EventEmitter, MouseButton, MouseDownEvent, Pixels, Point,
    RenderImage, ResizeEdge, Rgba, Size, StyleRefinement, Tiling, TitlebarOptions, Window, WindowControlArea,
    WindowOptions, div, point, prelude::*, px, size,
};
use honeyamp_i18n::tr;

use crate::{
    backdrop::Backdrop,
    controls::{IconButton, Tooltip},
    icon::{Icon, icon},
    images::ImageStore,
    motion::{Clock, Easing, Motion, Time, Tween},
    sized::WidthHint,
    theme::{self, Frame, Theme, radius, size as sizes},
    tint::Palette,
};

/// Where the macOS window buttons sit inside the title strip.
const TRAFFIC_LIGHTS_AT: Point<f32> = Point { x: 18.0, y: 15.0 };
const TITLE_LIGHTS_WIDTH: f32 = sizes::TRAFFIC_LIGHTS - 4.0;
/// Keeps the controls out of the system menu bar's reveal area in borderless mode.
pub const BORDERLESS_TOP_CLEARANCE: f32 = 30.0;
const TITLE_EDGE: f32 = sizes::GAP + 6.0;
const TITLE_AFTER_LEFT_BUTTON: f32 = 14.0;
/// The space between the panels and the player bar.
const BAR_GAP: f32 = 2.0;

/// The camera cutout in window-relative logical pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Notch {
    /// Depth of the unsafe area measured from the top of the window.
    pub top: f32,
}

impl Notch {
    /// Where controls can start without overlapping the menu bar or camera area.
    pub fn controls_top(self) -> f32 {
        self.top.max(BORDERLESS_TOP_CLEARANCE)
    }
}

/// Window options for a window that hosts a [`Shell`]: no system title bar, the
/// macOS window buttons placed inside the strip, and a sensible minimum size.
pub fn window_options(title: &str) -> WindowOptions {
    WindowOptions {
        titlebar: Some(TitlebarOptions {
            title: Some(title.to_string().into()),
            appears_transparent: true,
            traffic_light_position: Some(point(px(TRAFFIC_LIGHTS_AT.x), px(TRAFFIC_LIGHTS_AT.y))),
        }),
        // The strip is drawn by the shell, which moves the window itself.
        app_owns_titlebar_drag: true,
        window_min_size: Some(size(px(560.0), px(420.0))),
        // Let the compositor negotiate decorations. Debug builds can request client
        // decorations on a compositor that supports both.
        window_decorations: (cfg!(all(target_os = "linux", debug_assertions))
            && std::env::var_os("HONEYAMP_TEST_CSD").is_some())
        .then_some(gpui::WindowDecorations::Client),
        ..Default::default()
    }
}

/// Width of a button in the window's title strip.
const WINDOW_BUTTON_WIDTH: f32 = if cfg!(target_os = "windows") { 46.0 } else { 44.0 };
/// Width reserved for the three window buttons.
pub(crate) const WINDOW_BUTTONS: f32 = 3.0 * WINDOW_BUTTON_WIDTH;
/// The red under the close button of Windows while the pointer is on it.
const CLOSE_HOVER: u32 = 0xc42b1c;

fn client_decorations(window: &Window) -> Option<Tiling> {
    if cfg!(target_os = "linux")
        && let Decorations::Client { tiling } = window.window_decorations()
    {
        return Some(tiling);
    }
    None
}

/// Some X11 window managers give transparent popups a native frame and
/// black margins. Give those margins an opaque backing in the current tint.
pub fn popup_backing(window: &Window, cx: &App) -> Option<gpui::Rgba> {
    (cfg!(target_os = "linux") && cx.compositor_name() != "Wayland" && client_decorations(window).is_none()).then(
        || {
            let surface = crate::theme::Theme::global(cx).palette(crate::motion::Clock::global(cx).now()).overlay;
            gpui::Rgba { r: surface.r * 0.62, g: surface.g * 0.62, b: surface.b * 0.62, a: 1.0 }
        },
    )
}

/// Whether the shell draws the window buttons.
pub fn draws_window_buttons(window: &Window) -> bool {
    (cfg!(target_os = "windows") || client_decorations(window).is_some()) && !window.is_fullscreen()
}

/// The minimize, maximize (or restore) and close buttons. Windows handles these
/// areas natively, including snap layouts. On Linux the buttons handle clicks.
fn window_buttons(window: &mut Window, palette: Palette, shell: gpui::Entity<Shell>, cx: &mut App) -> Div {
    let client = client_decorations(window).is_some();
    let glyph = palette.text_2;
    let maximized = window.is_maximized();
    let mut button = |id: &'static str, area: WindowControlArea, hover: Rgba| {
        // With an id the button keeps its hover state and redraws as soon as the
        // pointer comes or goes, also when nothing else would draw a frame.
        let (button, amount) = crate::controls::hover_surface(id, window, cx, |_, _, _| {});
        button
            .w(px(WINDOW_BUTTON_WIDTH))
            .h(px(sizes::TITLE_BAR))
            .flex()
            .items_center()
            .justify_center()
            .when(!client, |button| button.window_control_area(area))
            .bg(Rgba { a: hover.a * amount, ..hover })
    };
    let soft = Rgba { a: 0.08, ..palette.text };
    let square = |side: f32| div().size(px(side)).border_1().border_color(glyph);
    let maximize = if maximized {
        // Two windows, one behind the other.
        div()
            .size(px(10.0))
            .relative()
            .child(square(8.0).absolute().left_0().bottom_0())
            .child(div().absolute().right_0().top_0().size(px(8.0)).border_t_1().border_r_1().border_color(glyph))
    } else {
        square(10.0)
    };
    div()
        .flex()
        .child(
            button("window-minimize", WindowControlArea::Min, soft)
                .when(client, |button| button.on_click(|_, window, _| window.minimize_window()))
                .child(div().w(px(10.0)).h(px(1.0)).bg(glyph)),
        )
        .child(
            button("window-maximize", WindowControlArea::Max, soft)
                .when(client, |button| button.on_click(|_, window, _| window.zoom_window()))
                .child(maximize),
        )
        .child(
            button("window-close", WindowControlArea::Close, gpui::rgb(CLOSE_HOVER))
                .when(client, |button| {
                    button.on_click(move |_, _, cx| shell.update(cx, |_, cx| cx.emit(ShellEvent::CloseRequested)))
                })
                .child(icon(Icon::Close, 16.0, glyph)),
        )
}

/// AppKit removes the native buttons when entering simple fullscreen.
fn borderless_window_buttons(window: &Window, shell: gpui::Entity<Shell>) -> impl IntoElement {
    let active = window.is_window_active();
    let button = |label: &'static str, color, glyph: Icon, ink, event: ShellEvent| {
        let shell = shell.clone();
        div()
            .id(label)
            .w(px(20.0))
            .h(px(28.0))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .tooltip(move |_, cx| Tooltip::view(tr(label), cx))
            .on_click(move |_, _, cx| shell.update(cx, |_, cx| cx.emit(event)))
            .child(
                div()
                    .size(px(12.0))
                    .rounded_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(gpui::rgb(if active { color } else { 0x777777 }))
                    .group_hover("traffic-lights", move |style| style.bg(gpui::rgb(color)))
                    .child(
                        div()
                            .child(icon(glyph, 10.0, gpui::rgb(ink)))
                            .opacity(0.0)
                            .group_hover("traffic-lights", |style| style.opacity(1.0)),
                    ),
            )
    };
    div()
        .id("borderless-buttons")
        .on_hover(|_, window, _| window.refresh())
        .group("traffic-lights")
        .block_mouse_except_scroll()
        .flex()
        .child(button("ui-close-window", 0xff5f57, Icon::WindowClose, 0x990000, ShellEvent::CloseRequested))
        .child(button("ui-minimize", 0xfebc2e, Icon::WindowMinimize, 0x985600, ShellEvent::MinimizeRequested))
        .child(button(
            "ui-exit-fullscreen",
            0x28c840,
            Icon::WindowFullscreen,
            0x036200,
            ShellEvent::FullscreenRequested,
        ))
}

/// Call once while building the root of a separate Sound or search window.
pub fn enable_auxiliary_paint(window: &mut Window) {
    honeyamp_damage::WindowPolicy::claim_auxiliary();
    window.set_animation_paint_hook(Some(animation_frame));
}

fn animation_frame(window: &mut Window, cx: &mut App, start: bool) {
    if start {
        crate::debug::frame_for(window.window_handle().window_id(), cx, "animation paint");
        crate::debug::frame_begins(window, cx);
    } else {
        crate::debug::frame_painted(window, cx);
    }
}

/// A full-size view containing native title-bar hitboxes. GPUI 0.3 replays
/// the visuals of a cached view without re-registering Windows drag regions.
pub fn title_view(view: AnyView) -> gpui::AnyElement {
    if cfg!(target_os = "windows") {
        view.into_any_element()
    } else {
        view.cached(StyleRefinement::default().size_full()).into_any_element()
    }
}

/// An empty stretch of the title strip: dragging it moves the window, a double click
/// zooms it. Use it for the free space between the controls of a title bar.
pub fn drag_area() -> Div {
    div()
        .h_full()
        .window_control_area(WindowControlArea::Drag)
        .on_mouse_down(MouseButton::Left, |event: &MouseDownEvent, window, _| {
            let client = client_decorations(window).is_some();
            if window.is_simple_fullscreen() || (client && window.is_fullscreen()) {
                return;
            }
            if event.click_count >= 2 {
                if client {
                    window.zoom_window();
                } else {
                    window.titlebar_double_click();
                }
            } else {
                window.start_window_move();
            }
        })
        .on_mouse_down(MouseButton::Right, |event, window, _| {
            if client_decorations(window).is_some() && !window.is_fullscreen() {
                window.show_window_menu(event.position);
            }
        })
}

/// Invisible space outside the content for the compositor's resize grab.
const RESIZE_MARGIN: Pixels = px(6.0);

fn resize_tiling(window: &Window) -> Option<Tiling> {
    client_decorations(window).filter(|_| !window.is_maximized() && !window.is_fullscreen() && window.is_resizable())
}

/// Size inside the resize margins.
pub fn content_size(window: &Window) -> Size<Pixels> {
    let mut viewport = window.viewport_size();
    if let Some(tiling) = resize_tiling(window) {
        viewport.width -= RESIZE_MARGIN * (u8::from(!tiling.left) + u8::from(!tiling.right)) as f32;
        viewport.height -= RESIZE_MARGIN * (u8::from(!tiling.top) + u8::from(!tiling.bottom)) as f32;
    }
    viewport
}

/// Gives Linux client-decorated windows resize margins on their free sides.
pub fn decorate(window: &mut Window, content: Div) -> Div {
    let tiling = resize_tiling(window);
    if client_decorations(window).is_some() && window.client_inset() != Some(RESIZE_MARGIN) {
        // GPUI excludes the inset from the Wayland geometry on each untiled side.
        window.set_client_inset(RESIZE_MARGIN);
    }
    let Some(tiling) = tiling else { return content };
    let resize = |edge, cursor| {
        div().absolute().occlude().cursor(cursor).on_mouse_down(MouseButton::Left, move |_, window, cx| {
            cx.stop_propagation();
            window.start_window_resize(edge);
        })
    };
    div()
        .size_full()
        .relative()
        .when(!tiling.top, |root| root.pt(RESIZE_MARGIN))
        .when(!tiling.bottom, |root| root.pb(RESIZE_MARGIN))
        .when(!tiling.left, |root| root.pl(RESIZE_MARGIN))
        .when(!tiling.right, |root| root.pr(RESIZE_MARGIN))
        .child(content)
        .when(!tiling.top, |root| {
            root.child(resize(ResizeEdge::Top, CursorStyle::ResizeUp).top_0().left_0().right_0().h(RESIZE_MARGIN))
        })
        .when(!tiling.bottom, |root| {
            root.child(
                resize(ResizeEdge::Bottom, CursorStyle::ResizeDown).bottom_0().left_0().right_0().h(RESIZE_MARGIN),
            )
        })
        .when(!tiling.left, |root| {
            root.child(resize(ResizeEdge::Left, CursorStyle::ResizeLeft).left_0().top_0().bottom_0().w(RESIZE_MARGIN))
        })
        .when(!tiling.right, |root| {
            root.child(
                resize(ResizeEdge::Right, CursorStyle::ResizeRight).right_0().top_0().bottom_0().w(RESIZE_MARGIN),
            )
        })
        .when(!tiling.top && !tiling.left, |root| {
            root.child(
                resize(ResizeEdge::TopLeft, CursorStyle::ResizeUpLeftDownRight).top_0().left_0().size(RESIZE_MARGIN),
            )
        })
        .when(!tiling.top && !tiling.right, |root| {
            root.child(
                resize(ResizeEdge::TopRight, CursorStyle::ResizeUpRightDownLeft).top_0().right_0().size(RESIZE_MARGIN),
            )
        })
        .when(!tiling.bottom && !tiling.left, |root| {
            root.child(
                resize(ResizeEdge::BottomLeft, CursorStyle::ResizeUpRightDownLeft)
                    .bottom_0()
                    .left_0()
                    .size(RESIZE_MARGIN),
            )
        })
        .when(!tiling.bottom && !tiling.right, |root| {
            root.child(
                resize(ResizeEdge::BottomRight, CursorStyle::ResizeUpLeftDownRight)
                    .bottom_0()
                    .right_0()
                    .size(RESIZE_MARGIN),
            )
        })
}

/// The views shown in the regions of the window.
pub struct ShellSlots {
    /// The title strip between the panel buttons: tabs, search field.
    pub title: AnyView,
    /// The left panel.
    pub left: AnyView,
    /// The content between the panels.
    pub center: AnyView,
    /// The right panel.
    pub right: AnyView,
    /// The player bar.
    pub bottom: AnyView,
}

/// A control in the shell was used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShellEvent {
    /// The window's close button was clicked.
    CloseRequested,
    /// The borderless window's minimize button was clicked.
    MinimizeRequested,
    /// The borderless window's exit-full-screen button was clicked.
    FullscreenRequested,
    /// The left panel is now open (`true`) or hidden.
    LeftToggled(bool),
    /// The right panel is now open (`true`) or hidden.
    RightToggled(bool),
}

/// A side of the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShellSide {
    /// The left panel.
    Left,
    /// The right panel.
    Right,
}

/// The widest a side panel gets while it takes the place of the content.
const TAKEOVER_WIDTH: f32 = 760.0;

/// How long an opening panel waits for its room to open before it fades in.
const PANEL_FADE_DELAY: f32 = 0.04;
const SWIPE_VELOCITY_SAMPLE: f32 = 1.0 / 120.0;
const SWIPE_VELOCITY_EXPIRY: f32 = 0.08;
const LYRICS_CHROME_RELEASE: f32 = 0.2;

enum SwipeLayout {
    Sidebar { right_yields: bool },
    Takeover,
    Lyrics(AnyView),
}

/// Space reserved by the sidebars, including their gaps, in device pixels.
struct SidebarRooms {
    left: f32,
    right: f32,
}

impl SidebarRooms {
    fn new(left: f32, right: f32, scale: f32) -> Self {
        Self {
            left: (left * (sizes::LEFT_PANEL + sizes::GAP) * scale).round(),
            right: (right * (sizes::RIGHT_PANEL + sizes::GAP) * scale).round(),
        }
    }

    // A window can shrink by both panels in one frame. Their closing
    // animations must not take space the grid no longer has to spare.
    fn fit(&self, width: f32, scale: f32) -> Self {
        let inner = ((width - 2.0 * sizes::GAP) * scale).round();
        let spare = (inner - (CENTER_MIN * scale).round()).max(0.0);
        let left = self.left.min(spare);
        Self { left, right: self.right.min(spare - left) }
    }

    fn total(&self) -> f32 {
        self.left + self.right
    }

    fn pending_center_width(&self, target: &Self) -> f32 {
        self.total() - target.total()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SwipePhase {
    Following,
    AwaitingToggle,
    Returning,
    Committed,
}

struct PanelSwipe {
    side: ShellSide,
    open: bool,
    layout: SwipeLayout,
    exposure: Tween,
    lyrics_chrome: Tween,
    sampled_exposure: f32,
    sampled_at: Time,
    velocity: f32,
    phase: SwipePhase,
}

impl PanelSwipe {
    fn follow(&mut self, exposure: f32, chrome: f32, now: Time) {
        let elapsed = now.since(self.sampled_at);
        if elapsed >= SWIPE_VELOCITY_SAMPLE {
            self.velocity =
                if elapsed <= SWIPE_VELOCITY_EXPIRY { (exposure - self.sampled_exposure) / elapsed } else { 0.0 };
            self.sampled_exposure = exposure;
            self.sampled_at = now;
        }
        self.exposure = Tween::fixed(exposure);
        self.lyrics_chrome = Tween::fixed(chrome);
    }

    fn settle(&mut self, commit: bool, clock: &Clock) {
        let now = clock.now();
        let to = u8::from(self.open == commit) as f32;
        let velocity = self.velocity * (1.0 - now.since(self.sampled_at) / SWIPE_VELOCITY_EXPIRY).max(0.0);
        self.exposure = swipe_to_rest(clock, now, self.exposure.value(now), to, velocity);
        if matches!(self.layout, SwipeLayout::Lyrics(_)) {
            let chrome = self.lyrics_chrome.value(now);
            let velocity =
                if !self.open && (0.0..1.0).contains(&chrome) { velocity / LYRICS_CHROME_RELEASE } else { 0.0 };
            self.lyrics_chrome = swipe_to_rest(clock, now, chrome, to, velocity);
        }
        self.phase = if commit { SwipePhase::Committed } else { SwipePhase::Returning };
    }

    fn settling(&self, now: Time) -> bool {
        !self.exposure.done(now) || !self.lyrics_chrome.done(now)
    }
}

fn swipe_to_rest(clock: &Clock, now: Time, from: f32, to: f32, velocity: f32) -> Tween {
    let remaining = to - from;
    if remaining == 0.0 || clock.reduce_motion() {
        return Tween::fixed(to);
    }
    // A longer trip gets more time. Keep movement toward the target when the
    // fingers lift, without letting momentum overshoot a window edge.
    let seconds = 0.16 + 0.075 * remaining.abs().sqrt();
    let initial_slope = velocity * seconds / remaining;
    clock.tween_at(now, from, to, Motion { seconds, easing: Easing::ToRest { initial_slope }, moves: true })
}

fn queue_slide(clock: &Clock, now: Time, current: Tween, open: bool) -> Tween {
    let to = u8::from(open) as f32;
    if clock.reduce_motion() {
        Tween::fixed(to)
    } else if current.target() == to {
        current
    } else {
        swipe_to_rest(clock, now, current.value(now), to, 0.0)
    }
}

struct Side {
    /// Whether the user wants the panel.
    open: bool,
    /// Whether the window is wide enough for it.
    fits: bool,
    /// The room the panel takes, from 0 (none) to 1 (all of it). The content beside
    /// the panel eases over as it changes.
    room: Tween,
    /// Opacity rises slightly after the room opens. A drag keeps the panel opaque.
    shown: Tween,
}

impl Side {
    fn new(open: bool) -> Self {
        let value = if open { 1.0 } else { 0.0 };
        Self { open, fits: true, room: Tween::fixed(value), shown: Tween::fixed(value) }
    }

    /// Where the panel is heading: 1 when it is wanted and fits.
    fn target(&self) -> f32 {
        if self.open && self.fits { 1.0 } else { 0.0 }
    }

    /// Whether the room or the fade is still changing.
    fn moving(&self, now: Time) -> bool {
        !self.room.done(now) || !self.shown.done(now)
    }

    // If the window gets wider again before this close ends, continue from
    // what was on screen. Clipped space must not reappear for a frame.
    fn trim_close(&mut self, fraction: f32, now: Time, clock: &Clock) {
        if self.room.target() == 0.0 && self.room.value(now) > fraction {
            let motion = Motion { seconds: self.room.end().since(now), ..Motion::SIDEBAR };
            self.room = clock.tween_at(now, fraction, 0.0, motion);
        }
    }

    /// Changes what the user wants or what fits. Returns whether the wish changed.
    fn set(&mut self, open: bool, fits: bool, animate: bool, cx: &App) -> bool {
        let changed = self.open != open;
        let before = self.target();
        self.open = open;
        self.fits = fits;
        let target = self.target();
        if target != before {
            let clock = Clock::global(cx);
            let now = clock.now();
            if animate {
                self.room = clock.tween_at(now, self.room.value(now), target, Motion::SIDEBAR);
                // An opening panel appears once its room has started to open; a
                // closing one starts to fade at once.
                let start = if target > 0.0 { now.after(PANEL_FADE_DELAY) } else { now };
                self.shown = clock.tween_at(start, self.shown.value(now), target, Motion::SIDEBAR_FADE);
            } else {
                self.room = Tween::fixed(target);
                self.shown = Tween::fixed(target);
            }
        }
        changed
    }
}

/// Whether a view laid over the whole window hides everything under it. The
/// [`Shell`] writes it every frame; whoever feeds something costly that the overlay
/// hides (the spectrum of the player bar) reads it.
#[derive(Clone, Debug, Default)]
pub struct Obscured(Rc<Cell<bool>>);

impl Obscured {
    /// Whether the content of the window is hidden.
    pub fn get(&self) -> bool {
        self.0.get()
    }

    fn set(&self, obscured: bool) {
        self.0.set(obscured);
    }
}

/// The bar records its cover in window coordinates. During the overlay fade
/// the lyrics screen paints the only copy, using the shell's exact frame time.
#[derive(Clone, Default)]
pub(crate) struct CoverFlight {
    pub bar: Rc<Cell<Option<gpui::Bounds<Pixels>>>>,
    pub progress: Rc<Cell<Option<f32>>>,
    pub transport: Rc<Cell<Option<gpui::Bounds<Pixels>>>>,
    pub play: Rc<crate::player_bar::PlayMotion>,
    pub controls: Rc<Cell<Option<ControlTransition>>>,
}

/// While the buttons move, the two seek bars fade separately to avoid
/// drawing one waveform on top of the other.
#[derive(Clone, Copy)]
pub(crate) struct ControlTransition {
    pub shown: f32,
    pub moving: bool,
    /// Horizontal offset of the lyrics drawer from the window.
    pub swipe_offset: Option<Pixels>,
}

impl ControlTransition {
    /// Keep a little time at either end for the labels next to the cover
    /// and the buttons. Reversals retrace the same positions and opacity.
    pub fn travel(self) -> f32 {
        Easing::ToRest { initial_slope: 0.0 }.apply((self.shown - 0.22) / 0.56)
    }

    // The lyrics and album labels share the same space. Let the grid
    // recede before the text appears, including on a quick reversal.
    const TEXT_SWITCH: f32 = 0.36;

    fn library_opacity(self) -> f32 {
        (1.0 - self.shown / Self::TEXT_SWITCH).max(0.0)
    }

    pub fn lyrics_opacity(self) -> f32 {
        ((self.shown - Self::TEXT_SWITCH) / 0.52).clamp(0.0, 1.0)
    }

    fn bar_opacity(self) -> f32 {
        if self.moving {
            (1.0 - 4.0 * self.shown).max(0.0)
        } else if self.shown < 0.5 {
            // The overlay already dims the whole bar.
            1.0
        } else {
            0.0
        }
    }

    pub fn screen_opacity(self) -> f32 {
        if self.moving {
            (4.0 * self.shown - 3.0).max(0.0)
        } else if self.shown >= 0.5 {
            // The screen itself fades. Don't multiply that fade again.
            1.0
        } else {
            0.0
        }
    }
}

impl CoverFlight {
    fn motion(from: f32, target: f32) -> Motion {
        Motion { seconds: 0.36 * (target - from).abs(), easing: Easing::Linear, moves: true }
    }

    fn enabled(&self, width: f32, reduced: bool) -> bool {
        !reduced && !crate::lyrics_screen::is_stacked(width) && self.bar.get().is_some()
    }

    pub fn place(&self, window: &Window) -> Option<(gpui::Bounds<Pixels>, f32)> {
        let progress = self.progress.get()?;
        let mut bar = self.bar.get()?;
        if let Some(tiling) = resize_tiling(window) {
            if !tiling.left {
                bar.origin.x -= RESIZE_MARGIN;
            }
            if !tiling.top {
                bar.origin.y -= RESIZE_MARGIN;
            }
        }
        Some((bar, progress))
    }
}

/// The main window layout.
pub struct Shell {
    damage: honeyamp_damage::WindowPolicy,
    slots: ShellSlots,
    title_underlay: Option<Box<dyn Fn() -> gpui::AnyElement>>,
    left_overlay: Option<Box<dyn Fn() -> gpui::AnyElement>>,
    right_overlay: Option<Box<dyn Fn() -> gpui::AnyElement>>,
    center_overlay: Option<Box<dyn Fn() -> gpui::AnyElement>>,
    bottom_underlay: Option<Box<dyn Fn() -> gpui::AnyElement>>,
    bottom_overlay: Option<Box<dyn Fn() -> gpui::AnyElement>>,
    action_height: f32,
    notch: Option<Notch>,
    native_buttons: bool,
    left: Side,
    right: Side,
    backdrop: Backdrop,
    /// The backdrop the owner asked for, shown while the tint is on.
    wanted_backdrop: Option<Arc<RenderImage>>,
    tint_enabled: bool,
    obscured: Obscured,
    /// A view laid over the whole window (full-screen lyrics), with its fade.
    overlay: Option<AnyView>,
    overlay_shown: Tween,
    shared_cover: Option<(gpui::Entity<crate::lyrics_screen::LyricsScreen>, CoverFlight)>,
    /// The side panel shown in place of the content because the window is too narrow
    /// for it beside the content. Keyboard focus follows this state immediately.
    takeover: Option<ShellSide>,
    left_fade: Tween,
    /// The queue can still be sliding out after the grid gets focus back.
    queue_slide: Tween,
    /// Whether a left panel in place of the content is drawn there; when not, its owner
    /// shows something of its own for it (over the window).
    left_in_place: bool,
    width_hint: WidthHint,
    center_width: f32,
    window_width: f32,
    panel_swipe: Option<PanelSwipe>,
    /// Whether a frame has been drawn: what does not fit the first one is hidden
    /// without an animation.
    laid_out: bool,
    /// The side panel that has the keyboard, whose edge is lit.
    focused: Option<ShellSide>,
    panel_glow: theme::SoftShadow,
}

/// The narrowest the content between the panels may get before a panel gives way.
const CENTER_MIN: f32 = 420.0;

/// Which side panels a window of this width has room for, as `(left, right)`. The
/// right one is given up first; it also gets the room of a left panel the user
/// has closed.
fn panels_that_fit(window_width: f32, left_open: bool) -> (bool, bool) {
    let room = window_width - 2.0 * sizes::GAP;
    let left_room = sizes::LEFT_PANEL + sizes::GAP;
    let right_room = sizes::RIGHT_PANEL + sizes::GAP;
    let left = room >= left_room + CENTER_MIN;
    let taken = if left && left_open { left_room } else { 0.0 };
    (left, room >= taken + right_room + CENTER_MIN)
}

impl EventEmitter<ShellEvent> for Shell {}

impl Shell {
    /// A window layout with both panels open.
    pub fn new(slots: ShellSlots, cx: &mut Context<Self>) -> Self {
        cx.observe_global::<Theme>(|this, cx| {
            // Tint off hides the backdrop too; tint on brings the last one back.
            let enabled = Theme::global(cx).tint_enabled();
            if enabled != this.tint_enabled {
                this.tint_enabled = enabled;
                let image = this.wanted_backdrop.clone().filter(|_| enabled);
                this.backdrop.set(image, cx);
            }
            cx.notify();
        })
        .detach();
        Self {
            slots,
            damage: honeyamp_damage::WindowPolicy::claim(),
            title_underlay: None,
            left_overlay: None,
            right_overlay: None,
            center_overlay: None,
            bottom_overlay: None,
            bottom_underlay: None,
            notch: None,
            native_buttons: false,
            left: Side::new(true),
            right: Side::new(true),
            backdrop: Backdrop::new(),
            wanted_backdrop: None,
            tint_enabled: Theme::global(cx).tint_enabled(),
            obscured: Obscured::default(),
            overlay: None,
            overlay_shown: Tween::fixed(0.0),
            shared_cover: None,
            action_height: 0.0,
            takeover: None,
            left_fade: Tween::fixed(0.0),
            queue_slide: Tween::fixed(0.0),
            left_in_place: true,
            width_hint: WidthHint::new(),
            center_width: 0.0,
            window_width: 0.0,
            panel_swipe: None,
            laid_out: false,
            focused: None,
            panel_glow: theme::SoftShadow::default(),
        }
    }

    /// Keep persistent actions above the player clear of scrollable panels.
    pub fn set_action_height(&mut self, height: f32, cx: &mut Context<Self>) {
        if self.action_height != height {
            self.action_height = height;
            cx.notify();
        }
    }

    /// Reserve the same space whether AppKit or the fallback draws the controls.
    pub fn set_window_chrome(&mut self, notch: Option<Notch>, native_buttons: bool, cx: &mut Context<Self>) {
        if self.notch != notch || self.native_buttons != native_buttons {
            self.native_buttons = native_buttons;
            self.notch = notch;
            cx.notify();
        }
    }

    fn controls_top(&self, borderless: bool) -> f32 {
        if borderless {
            self.notch.map_or(BORDERLESS_TOP_CLEARANCE, Notch::controls_top)
        } else {
            self.notch.map_or(0.0, |notch| notch.top)
        }
    }

    /// Height of the title strip and its top clearance in logical pixels.
    pub fn panel_swipe_top_inset(&self, window: &Window) -> f32 {
        let borderless = cfg!(target_os = "macos") && window.is_simple_fullscreen();
        sizes::TITLE_BAR + self.controls_top(borderless)
    }

    /// Says which side panel has the keyboard (`None`: the content between them); its
    /// edge is lit so that the user sees where the keys go.
    pub fn set_focused(&mut self, side: Option<ShellSide>, cx: &mut Context<Self>) {
        if self.focused != side {
            self.focused = side;
            cx.notify();
        }
    }

    /// Available width in logical pixels between the current panel edges.
    pub fn center_width(&self) -> f32 {
        self.center_width
    }

    /// The width the centre is about to gain or lose while a panel slides. Hand it to
    /// a grid in the centre so it can choose its column count once per toggle.
    pub fn width_hint(&self) -> WidthHint {
        self.width_hint.clone()
    }

    /// The ground of the window, for content that fades into it.
    pub fn backdrop(&self) -> &Backdrop {
        &self.backdrop
    }

    /// Changes the ground image; the change cross-fades. `None` shows the plain
    /// ground colour. While the tint is off ([`Theme::set_tint_enabled`]) the image
    /// is kept but not shown.
    pub fn set_backdrop(&mut self, image: Option<Arc<RenderImage>>, cx: &mut Context<Self>) {
        ImageStore::track_option(cx, image.as_ref());
        self.wanted_backdrop = image.clone();
        if self.tint_enabled {
            self.backdrop.set(image, cx);
            cx.notify();
        }
        // Also release unseen covers when the tint is disabled.
        ImageStore::prune_unseen(cx);
    }

    /// The flag that says whether the overlay hides the window's content. Hand it
    /// to the player bar ([`crate::player_bar::PlayerBar::set_obscured`]).
    pub fn obscured(&self) -> Obscured {
        self.obscured.clone()
    }

    /// Whether the left panel is open.
    pub fn left_open(&self) -> bool {
        self.left.open
    }

    /// Whether the right panel is open.
    pub fn right_open(&self) -> bool {
        self.right.open
    }

    /// Whether the left panel is open and the window has room for it: whether it is
    /// on screen once its animation is over.
    pub fn left_visible(&self) -> bool {
        self.left.target() > 0.0
    }

    /// Paint a moving detail above the cached left panel.
    pub fn set_left_overlay(&mut self, overlay: impl Fn() -> gpui::AnyElement + 'static) {
        self.left_overlay = Some(Box::new(overlay));
    }

    /// Paint a moving detail above the cached right panel without invalidating
    /// the panel's layout on each animation tick.
    pub fn set_right_overlay(&mut self, overlay: impl Fn() -> gpui::AnyElement + 'static) {
        self.right_overlay = Some(Box::new(overlay));
    }

    /// Draw a moving cursor above the cached library.
    pub fn set_center_overlay(&mut self, overlay: impl Fn() -> gpui::AnyElement + 'static) {
        self.center_overlay = Some(Box::new(overlay));
    }

    /// Draw the tab highlight below the title text while it moves.
    pub fn set_title_underlay(&mut self, underlay: impl Fn() -> gpui::AnyElement + 'static) {
        self.title_underlay = Some(Box::new(underlay));
    }

    /// Paint a moving light behind the cached player bar.
    pub fn set_bottom_underlay(&mut self, underlay: impl Fn() -> gpui::AnyElement + 'static) {
        self.bottom_underlay = Some(Box::new(underlay));
    }

    /// Paint the player bar's spectrum independently of its controls.
    pub fn set_bottom_overlay(&mut self, overlay: impl Fn() -> gpui::AnyElement + 'static) {
        self.bottom_overlay = Some(Box::new(overlay));
    }

    /// Whether the right panel is open and the window has room for it.
    pub fn right_visible(&self) -> bool {
        self.right.target() > 0.0
    }

    /// Whether the window has room for the left panel beside the content.
    pub fn left_fits(&self) -> bool {
        self.left.fits
    }

    /// Says whether a left panel the window is too narrow for is drawn in place of the
    /// content (the default). Without that, [`Shell::takeover`] still says when it
    /// would be, the content stays, and the owner shows the panel its own way.
    pub fn set_left_in_place(&mut self, drawn: bool, cx: &mut Context<Self>) {
        if self.left_in_place != drawn {
            self.left_in_place = drawn;
            self.panel_swipe = None;
            cx.notify();
        }
    }

    /// Takes the room the window has now, `window_width` wide, at once rather than at
    /// the next frame: a panel that no longer fits starts to give way, one that fits
    /// again comes back. Call it when the window is resized, before asking what fits.
    pub fn fit_width(&mut self, window_width: f32, cx: &mut Context<Self>) {
        let interrupted = if self.window_width != window_width {
            self.window_width = window_width;
            // If resizing ends a lyrics gesture, continue from the controls
            // that are actually visible. The committed overlay can still be
            // fully open after the bar has already returned to the grid.
            let interrupted = self.panel_swipe.take();
            if let Some(swipe) = &interrupted
                && matches!(swipe.layout, SwipeLayout::Lyrics(_))
                && self.overlay.is_some()
            {
                let clock = Clock::global(cx);
                let now = clock.now();
                let from = swipe.lyrics_chrome.value(now);
                let to = self.overlay_shown.target();
                self.overlay_shown = clock.tween_at(now, from, to, CoverFlight::motion(from, to));
            }
            interrupted.is_some()
        } else {
            false
        };
        let (left_fits, right_fits) = panels_that_fit(window_width, self.left.open);
        let before = (self.left.fits, self.right.fits);
        let animate = self.laid_out;
        let (left_open, right_open) = (self.left.open, self.right.open);
        self.left.set(left_open, left_fits, animate, cx);
        self.right.set(right_open, right_fits, animate, cx);
        if interrupted || before != (left_fits, right_fits) {
            cx.notify();
        }
    }

    /// Shows a panel following a swipe. Progress is measured from the initial
    /// position toward the requested one, including when closing.
    pub fn preview_panel_swipe(
        &mut self,
        side: ShellSide,
        open: bool,
        progress: f32,
        narrow_left: Option<AnyView>,
        cx: &mut Context<Self>,
    ) {
        if !progress.is_finite() {
            return;
        }
        let panel = match side {
            ShellSide::Left => &self.left,
            ShellSide::Right => &self.right,
        };
        let takeover = self.takeover();
        let shown = panel.target() > 0.0 || takeover == Some(side);
        if shown == open
            || takeover.is_some_and(|active| active != side)
            || (self.has_overlay() && takeover != Some(ShellSide::Left))
        {
            return;
        }

        let clock = Clock::global(cx);
        let reduce_motion = clock.reduce_motion();
        let progress = if reduce_motion { 0.0 } else { progress.clamp(0.0, 1.0) };
        let now = clock.now();
        let exposure = if open { progress } else { 1.0 - progress };
        // The narrow lyrics view owns its chrome at rest. Give the shell back its
        // title and transport during the first part of the closing movement.
        let lyrics_chrome = if open { 0.0 } else { (1.0 - progress / LYRICS_CHROME_RELEASE).max(0.0) };
        if let Some(swipe) = self.panel_swipe.as_mut()
            && swipe.side == side
            && swipe.open == open
            && swipe.phase == SwipePhase::Following
        {
            if swipe.exposure.value(now) == exposure {
                return;
            }
            swipe.follow(exposure, lyrics_chrome, now);
        } else {
            let layout = if panel.fits {
                let (_, room_without_left) = panels_that_fit(self.window_width, false);
                let (_, room_with_left) = panels_that_fit(self.window_width, true);
                SwipeLayout::Sidebar {
                    right_yields: side == ShellSide::Left && self.right.open && room_without_left && !room_with_left,
                }
            } else if side == ShellSide::Left && !self.left_in_place {
                let Some(view) = narrow_left else { return };
                SwipeLayout::Lyrics(view)
            } else {
                SwipeLayout::Takeover
            };
            // From here the gesture owns the movement, including its release.
            self.queue_slide = Tween::fixed(u8::from(takeover == Some(ShellSide::Right)) as f32);
            self.panel_swipe = Some(PanelSwipe {
                side,
                open,
                layout,
                exposure: Tween::fixed(exposure),
                lyrics_chrome: Tween::fixed(lyrics_chrome),
                sampled_exposure: exposure,
                sampled_at: now,
                velocity: 0.0,
                phase: SwipePhase::Following,
            });
        }
        if !reduce_motion {
            cx.notify();
        }
    }

    /// Settles from the current swipe exposure. Call this before the ordinary
    /// toggle in the same update when committing.
    pub fn finish_panel_swipe(&mut self, side: ShellSide, open: bool, commit: bool, cx: &mut Context<Self>) {
        if let Some(swipe) = self.panel_swipe.as_mut()
            && swipe.side == side
            && swipe.open == open
            && swipe.phase == SwipePhase::Following
        {
            if commit {
                swipe.phase = SwipePhase::AwaitingToggle;
            } else {
                swipe.settle(false, Clock::global(cx));
            }
            cx.notify();
        }
    }

    /// Settles an interrupted swipe back to the committed panel state.
    pub fn cancel_panel_swipe(&mut self, cx: &mut Context<Self>) {
        if let Some(swipe) = self.panel_swipe.as_mut()
            && matches!(swipe.phase, SwipePhase::Following | SwipePhase::AwaitingToggle)
        {
            swipe.settle(false, Clock::global(cx));
            cx.notify();
        }
    }

    /// Shows or hides the left panel. A panel the window is too narrow for takes the
    /// place of the content instead, until it is hidden again or there is room.
    pub fn set_left_open(&mut self, open: bool, cx: &mut Context<Self>) {
        self.set_open(ShellSide::Left, open, cx);
    }

    /// Shows or hides the right panel, as [`Shell::set_left_open`] does the left one.
    pub fn set_right_open(&mut self, open: bool, cx: &mut Context<Self>) {
        self.set_open(ShellSide::Right, open, cx);
    }

    /// Shows a side panel that is not on screen, or hides one that is (beside the
    /// content or in its place).
    pub fn toggle(&mut self, side: ShellSide, cx: &mut Context<Self>) {
        let shown = match side {
            ShellSide::Left => self.left_visible(),
            ShellSide::Right => self.right_visible(),
        } || self.takeover() == Some(side);
        self.set_open(side, !shown, cx);
    }

    /// The side panel shown in place of the content, if one is.
    pub fn takeover(&self) -> Option<ShellSide> {
        self.takeover.filter(|side| {
            let panel = match side {
                ShellSide::Left => &self.left,
                ShellSide::Right => &self.right,
            };
            panel.open && !panel.fits
        })
    }

    /// Hides the side panel shown in place of the content, which comes back.
    /// Returns whether there was one.
    pub fn end_takeover(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(side) = self.takeover() else { return false };
        self.set_open(side, false, cx);
        true
    }

    fn set_open(&mut self, side: ShellSide, open: bool, cx: &mut Context<Self>) {
        let clock = Clock::global(cx);
        let now = clock.now();
        let queue = self
            .panel_swipe
            .as_ref()
            .filter(|swipe| swipe.side == ShellSide::Right && matches!(swipe.layout, SwipeLayout::Takeover))
            .map_or(self.queue_slide, |swipe| Tween::fixed(swipe.exposure.value(now)));
        let swipe = self
            .panel_swipe
            .as_mut()
            .filter(|swipe| swipe.side == side && swipe.open == open && swipe.phase == SwipePhase::AwaitingToggle);
        let committing = swipe.is_some();
        let right_yields = if let Some(swipe) = swipe {
            swipe.settle(true, Clock::global(cx));
            matches!(swipe.layout, SwipeLayout::Sidebar { right_yields: true })
        } else {
            self.panel_swipe = None;
            false
        };
        let panel = match side {
            ShellSide::Left => &mut self.left,
            ShellSide::Right => &mut self.right,
        };
        let fits = panel.fits;
        let changed = panel.set(open, fits, !committing, cx);
        if committing {
            let rest = Tween::fixed(panel.target());
            panel.room = rest;
            panel.shown = rest;
        }
        if right_yields {
            let (_, fits) = panels_that_fit(self.window_width, open);
            self.right.set(self.right.open, fits, false, cx);
        }
        if open && !fits {
            // No room beside the content: the panel takes its place.
            if self.takeover != Some(side) {
                self.takeover = Some(side);
                if side == ShellSide::Left {
                    self.queue_slide = Tween::fixed(0.0);
                    self.left_fade =
                        if committing { Tween::fixed(1.0) } else { clock.tween_at(now, 0.0, 1.0, Motion::FADE) };
                }
            }
        } else if !open && self.takeover == Some(side) {
            self.takeover = None;
            self.left_fade = Tween::fixed(0.0);
        }
        if side == ShellSide::Right && !fits && self.takeover != Some(ShellSide::Left) {
            self.queue_slide =
                if committing { Tween::fixed(u8::from(open) as f32) } else { queue_slide(clock, now, queue, open) };
        }
        if changed {
            cx.emit(match side {
                ShellSide::Left => ShellEvent::LeftToggled(open),
                ShellSide::Right => ShellEvent::RightToggled(open),
            });
        }
        cx.notify();
    }

    /// Shows or hides the panels at once, without animation: for the state a
    /// window opens in.
    pub fn set_panels_immediately(&mut self, left: bool, right: bool, cx: &mut Context<Self>) {
        self.panel_swipe = None;
        self.takeover = None;
        self.queue_slide = Tween::fixed(0.0);
        self.left_fade = Tween::fixed(0.0);
        self.left = Side::new(left);
        self.right = Side::new(right);
        self.laid_out = false;
        cx.notify();
    }

    /// Share the bar's cover with the full-screen lyrics as the overlay fades.
    pub fn connect_cover(
        &mut self,
        bar: &gpui::Entity<crate::player_bar::PlayerBar>,
        screen: &gpui::Entity<crate::lyrics_screen::LyricsScreen>,
        cx: &mut Context<Self>,
    ) {
        let flight = bar.read(cx).flight.clone();
        screen.update(cx, |screen, _| screen.flight = flight.clone());
        self.shared_cover = Some((screen.clone(), flight));
    }

    /// Lays a view over the whole window, or removes it with `None`. It fades in
    /// and out.
    pub fn set_overlay(&mut self, view: Option<AnyView>, cx: &mut Context<Self>) {
        let clock = Clock::global(cx);
        let now = clock.now();
        let target = if view.is_some() { 1.0 } else { 0.0 };
        let swipe_handoff = self.panel_swipe.as_ref().is_some_and(|swipe| {
            let SwipeLayout::Lyrics(lyrics) = &swipe.layout else { return false };
            swipe.phase == SwipePhase::Committed
                && if swipe.open { view.as_ref() == Some(lyrics) } else { view.is_none() }
        });
        self.overlay_shown = if swipe_handoff {
            Tween::fixed(target)
        } else {
            self.panel_swipe = None;
            let from = self.overlay_shown.value(now);
            let moving = !clock.reduce_motion()
                && self.shared_cover.as_ref().is_some_and(|(screen, _)| {
                    view.as_ref().or(self.overlay.as_ref()).is_some_and(|v| v.entity_id() == screen.entity_id())
                });
            let motion = if moving { CoverFlight::motion(from, target) } else { Motion::FADE };
            clock.tween_at(now, from, target, motion)
        };
        if view.is_some() {
            self.overlay = view;
        }
        cx.notify();
    }

    /// Only the ordinary layout can share its meter's timer with the clock.
    /// Keep the overlay's own timing throughout a swipe or a cover flight.
    pub fn can_share_meter_frame(&self) -> bool {
        self.overlay.is_none() && self.panel_swipe.is_none()
    }

    /// Whether a view lies over the window.
    pub fn has_overlay(&self) -> bool {
        self.overlay_shown.target() > 0.0
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let frame = Frame::begin(window, cx);
        let now = frame.now;
        let palette = frame.palette;
        self.backdrop.prune(now);
        // Widths and offsets land on device pixels, so that what lies beside a sliding
        // panel moves in whole pixels and never shimmers.
        let scale = window.scale_factor();
        let snap = move |value: f32| (value * scale).round() / scale;
        // A narrow window gives up the right panel first, then the left one.
        let viewport = content_size(window);
        let width = f32::from(viewport.width);
        self.fit_width(width, cx);
        self.laid_out = true;
        // A panel that now fits beside the content gives the content its place back.
        if self.takeover.is_some() && self.takeover().is_none() {
            self.takeover = None;
            self.left_fade = Tween::fixed(0.0);
        }
        let takeover = self.takeover();

        let reduce_motion = Clock::global(cx).reduce_motion();
        if self.right.fits || reduce_motion {
            self.queue_slide = Tween::fixed(u8::from(takeover == Some(ShellSide::Right)) as f32);
        }
        if let Some(swipe) = self.panel_swipe.as_mut()
            && swipe.phase == SwipePhase::AwaitingToggle
        {
            swipe.settle(false, Clock::global(cx));
        }
        if self.panel_swipe.as_ref().is_some_and(|swipe| {
            matches!(swipe.phase, SwipePhase::Returning | SwipePhase::Committed)
                && (reduce_motion || !swipe.settling(now))
        }) {
            self.panel_swipe = None;
        }
        let swipe = self.panel_swipe.as_ref().filter(|_| !reduce_motion);
        let (mut left, mut right) = (self.left.room.value(now), self.right.room.value(now));
        let mut left_swipe = false;
        let mut right_swipe = false;
        let mut takeover_slide = (!self.queue_slide.done(now)).then(|| (ShellSide::Right, self.queue_slide.value(now)));
        let mut lyrics_swipe = None;
        if let Some(swipe) = swipe {
            let exposure = swipe.exposure.value(now);
            match &swipe.layout {
                SwipeLayout::Sidebar { right_yields } => match swipe.side {
                    ShellSide::Left => {
                        left = exposure;
                        left_swipe = true;
                        if *right_yields {
                            right = 1.0 - exposure;
                            right_swipe = true;
                        }
                    }
                    ShellSide::Right => {
                        right = exposure;
                        right_swipe = true;
                    }
                },
                SwipeLayout::Takeover => {
                    takeover_slide = Some((swipe.side, exposure));
                }
                SwipeLayout::Lyrics(view) => {
                    left = 0.0;
                    let offset = px(-snap(width * (1.0 - exposure)));
                    lyrics_swipe = Some((view.clone(), offset, swipe.lyrics_chrome.value(now)));
                }
            }
        }
        // A sidebar may still be collapsing after a resize. Never mount its
        // view both at the edge and in the middle, even for one frame.
        match takeover_slide.map(|(side, _)| side).or(takeover) {
            // The separate lyrics overlay has its own view. In that case
            // the old sidebar can finish fading with the rest of the grid.
            Some(ShellSide::Left) if self.left_in_place => left = 0.0,
            Some(ShellSide::Right) => right = 0.0,
            _ => {}
        }
        // The centre and letter index follow the live edges. Panel targets
        // keep the original column count until the gesture commits.
        let proposed = SidebarRooms::new(left, right, scale);
        let rooms = proposed.fit(width, scale);
        self.center_width = (snap(width - 2.0 * sizes::GAP) - rooms.total() / scale).max(0.0);
        let target_rooms = SidebarRooms::new(self.left.target(), self.right.target(), scale).fit(width, scale);
        let left_width = rooms.left / scale;
        let right_width = rooms.right / scale;
        if !left_swipe && rooms.left < proposed.left {
            self.left.trim_close(left_width / (sizes::LEFT_PANEL + sizes::GAP), now, Clock::global(cx));
        }
        if !right_swipe && rooms.right < proposed.right {
            self.right.trim_close(right_width / (sizes::RIGHT_PANEL + sizes::GAP), now, Clock::global(cx));
        }
        // During automatic expansion the grid is fading away. Let it keep
        // the columns that fit at the sidebar threshold instead of wrapping
        // into the wider layout hidden behind the lyrics.
        if takeover == Some(ShellSide::Left) && !self.left_in_place && left > 0.0 && self.has_overlay() {
            let room = (width - 2.0 * sizes::GAP) * scale - rooms.total();
            self.width_hint.set((CENTER_MIN * scale).round() - room.round());
        } else {
            self.width_hint.set(rooms.pending_center_width(&target_rooms));
        }

        if self.overlay_shown.done(now) && self.overlay_shown.target() == 0.0 {
            self.overlay = None;
        }
        self.damage.enable(self.can_share_meter_frame());
        window.set_animation_paint_hook(self.can_share_meter_frame().then_some(animation_frame));
        // Once the overlay covers the window, the UI underneath can stop drawing.
        let obscured = lyrics_swipe.is_none()
            && self.overlay.is_some()
            && self.overlay_shown.done(now)
            && self.overlay_shown.target() >= 1.0;
        self.obscured.set(obscured);

        let animating = self.left.moving(now)
            || self.right.moving(now)
            || self.backdrop.is_animating(now)
            || !self.overlay_shown.done(now)
            || !self.left_fade.done(now)
            || !self.queue_slide.done(now)
            || swipe.is_some_and(|swipe| swipe.settling(now));
        if animating {
            crate::debug::animate(window, cx, "panels");
        }

        // AppKit draws the lights in a regular window. Borderless mode draws its own.
        let borderless = cfg!(target_os = "macos") && window.is_simple_fullscreen();
        let lights = if self.notch.is_some() || (cfg!(target_os = "macos") && (!window.is_fullscreen() || borderless)) {
            TITLE_LIGHTS_WIDTH
        } else {
            0.0
        };
        let controls_top = self.controls_top(borderless);
        let body_top = self.panel_swipe_top_inset(window);
        let bar_height = sizes::PLAYER_BAR + sizes::GAP;

        // The window buttons take the top-right corner.
        let buttons = draws_window_buttons(window);
        let entity = cx.entity();
        let toggle_left = entity.clone();
        let toggle_right = entity.clone();
        let strip = div()
            .mt(px(controls_top))
            .h(px(sizes::TITLE_BAR))
            .flex_none()
            .flex()
            .items_center()
            .px(px(TITLE_EDGE))
            .when(buttons, |strip| strip.pr(px(WINDOW_BUTTONS + 6.0)))
            .child(drag_area().w(px(lights)).flex_none())
            .child(
                div().flex().flex_none().child(
                    IconButton::new("toggle-left", Icon::PanelLeft)
                        .active(self.left_visible() || takeover == Some(ShellSide::Left))
                        .tooltip(tr("ui-left-panel"))
                        .on_click(move |_, _, cx| {
                            toggle_left.update(cx, |shell, cx| shell.toggle(ShellSide::Left, cx))
                        }),
                ),
            )
            .child(drag_area().w(px(TITLE_AFTER_LEFT_BUTTON)).flex_none())
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .children(self.title_underlay.as_ref().map(|build| build()))
                    .child(title_view(self.slots.title.clone())),
            )
            .child(
                div().flex().flex_none().child(
                    IconButton::new("toggle-right", Icon::PanelRight)
                        .active(self.right_visible() || takeover == Some(ShellSide::Right))
                        .tooltip(tr("ui-right-panel"))
                        .on_click(move |_, _, cx| {
                            toggle_right.update(cx, |shell, cx| shell.toggle(ShellSide::Right, cx))
                        }),
                ),
            );

        let focused = self.focused.filter(|_| crate::keyboard_cursor::visible(window, cx));
        let outline = |width: f32| div().absolute().top_0().bottom(px(BAR_GAP)).w(px(width)).rounded(px(radius::CARD));
        let panel_overlay = |side| {
            match side {
                ShellSide::Left => &self.left_overlay,
                ShellSide::Right => &self.right_overlay,
            }
            .as_ref()
            .map(|build| build())
        };
        let card = |view: &AnyView, width: f32, side: ShellSide| {
            // The panel with the keyboard says so with a lit edge.
            let lit = focused == Some(side);
            outline(width)
                .bg(palette.glass)
                .border_1()
                .border_color(if lit { Rgba { a: 0.95, ..palette.accent_soft } } else { palette.line })
                .overflow_hidden()
                .child(view.clone().cached(StyleRefinement::default().size_full()))
                .children(panel_overlay(side))
        };
        let glow = |width: f32, side: ShellSide| {
            (focused == Some(side)).then(|| {
                let color = Rgba { a: 0.24, ..palette.accent_soft };
                if Theme::global(cx).is_animating(now) {
                    outline(width).shadow(theme::glow(color, 18., 0.))
                } else {
                    outline(width).child(self.panel_glow.glow_layer(radius::CARD, 18., color))
                }
            })
        };
        let panel_room = |side: ShellSide, exposure: f32, swiping: bool, shown: f32| {
            let (view, panel_width, room_width) = match side {
                ShellSide::Left => (&self.slots.left, sizes::LEFT_PANEL, left_width),
                ShellSide::Right => (&self.slots.right, sizes::RIGHT_PANEL, right_width),
            };
            // The card follows the grid edge at its full width. Only the
            // window edge clips it, so the cover, outline and glow travel together.
            let offset = px(snap(room_width - sizes::GAP - panel_width));
            let position = |panel: Div| match side {
                ShellSide::Left => panel.left(offset),
                ShellSide::Right => panel.right(offset),
            };
            let opacity = if swiping { 1.0 } else { shown };
            div()
                .w(px(room_width))
                .h_full()
                .flex_none()
                .relative()
                .children(
                    glow(panel_width, side)
                        .map(|glow| position(glow).opacity(if swiping { exposure } else { opacity })),
                )
                .child(
                    position(card(view, panel_width, side))
                        .opacity(opacity)
                        .when(swiping || opacity == 0.0, |panel| panel.child(div().absolute().inset_0().occlude())),
                )
        };
        let panel_in_place = |side: ShellSide| {
            let view = match side {
                ShellSide::Left => &self.slots.left,
                ShellSide::Right => &self.slots.right,
            };
            // The left panel spreads its cover across the whole window; the queue
            // keeps to a width that reads well.
            let edge = side == ShellSide::Left;
            div().flex().justify_center().pb(px(BAR_GAP)).when(edge, |middle| middle.mx(px(-sizes::GAP))).child(
                div()
                    .h_full()
                    .w_full()
                    .when(!edge, |panel| panel.max_w(px(TAKEOVER_WIDTH)))
                    .child(view.clone().cached(StyleRefinement::default().size_full()))
                    .children(panel_overlay(side)),
            )
        };
        let drawn_in_place =
            takeover.filter(|side| takeover_slide.is_none() && (*side == ShellSide::Right || self.left_in_place));
        let middle = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .relative()
            .child(match drawn_in_place {
                Some(ShellSide::Right) => panel_in_place(ShellSide::Right).h_full(),
                Some(ShellSide::Left) => panel_in_place(ShellSide::Left).h_full().opacity(self.left_fade.value(now)),
                None => div()
                    .h_full()
                    .pb(px(sizes::GAP))
                    .child(self.slots.center.clone().cached(StyleRefinement::default().size_full()).retain_paint())
                    .children(self.center_overlay.as_ref().map(|build| build())),
            })
            .when_some(takeover_slide, |middle, (side, exposure)| {
                let x = sizes::GAP + left_width;
                let room = (width - x - sizes::GAP - right_width).max(0.0);
                let offset = snap((1.0 - exposure) * room) * if side == ShellSide::Left { -1.0 } else { 1.0 };
                // During a toggle only the visible part of the destination
                // accepts clicks. A gesture keeps the whole middle covered.
                let opening = takeover == Some(side);
                middle.child(
                    div()
                        .absolute()
                        .inset_0()
                        .overflow_hidden()
                        .when(swipe.is_none() && opening, |clip| clip.child(div().absolute().inset_0().occlude()))
                        .child(
                            div()
                                .absolute()
                                .left(px(offset))
                                .top_0()
                                .size_full()
                                .overflow_hidden()
                                .child(
                                    div()
                                        .absolute()
                                        .left(px(-x - offset))
                                        .top(px(-body_top))
                                        .w(viewport.width)
                                        .h(viewport.height)
                                        .child(self.backdrop.ground(now, palette.ground)),
                                )
                                .child(panel_in_place(side).h_full())
                                .when(swipe.is_none() && !opening, |panel| {
                                    panel.child(div().absolute().inset_0().occlude())
                                }),
                        )
                        .when(swipe.is_some(), |clip| clip.child(div().absolute().inset_0().occlude())),
                )
            });
        let body = div()
            .flex_1()
            .min_h_0()
            .flex()
            .px(px(sizes::GAP))
            .when(left_width > 0.0 || left_swipe, |body| {
                body.child(panel_room(ShellSide::Left, left, left_swipe, self.left.shown.value(now)))
            })
            .child(middle)
            .when(right_width > 0.0 || right_swipe, |body| {
                body.child(panel_room(ShellSide::Right, right, right_swipe, self.right.shown.value(now)))
            });

        let overlay_shown = self.overlay_shown.value(now);
        let overlay = self.overlay.clone().filter(|_| lyrics_swipe.is_none() && overlay_shown > 0.0);
        let controls = self.shared_cover.as_ref().and_then(|(screen, flight)| {
            let controls = if let Some((view, offset, chrome)) = &lyrics_swipe {
                (view.entity_id() == screen.entity_id()).then_some(ControlTransition {
                    shown: *chrome,
                    moving: *chrome > 0.0 && !reduce_motion,
                    swipe_offset: Some(*offset),
                })
            } else {
                (overlay.as_ref().is_some_and(|view| view.entity_id() == screen.entity_id()) && overlay_shown < 1.0)
                    .then_some(ControlTransition { shown: overlay_shown, moving: !reduce_motion, swipe_offset: None })
            };
            flight.controls.set(controls);
            flight.progress.set(
                controls
                    .filter(|t| t.swipe_offset.is_none() && flight.enabled(width, reduce_motion))
                    .map(ControlTransition::travel),
            );
            controls
        });
        let switching = controls.is_some();
        let moving_buttons = controls.filter(|t| t.moving).and_then(|t| {
            let (screen, _) = self.shared_cover.as_ref()?;
            Some(screen.read(cx).moving_buttons(screen.clone(), viewport, palette, t.travel()))
        });
        // Cached content would keep its old opacity and the small cover.
        let bottom = self.slots.bottom.clone();
        let bottom = if switching {
            bottom.into_any_element()
        } else {
            bottom.cached(StyleRefinement::default().size_full()).into_any_element()
        };
        let bar = div().flex_none().h(px(bar_height)).px(px(sizes::GAP)).pb(px(sizes::GAP)).child(
            div()
                .size_full()
                .rounded(px(radius::BAR))
                .bg(palette.glass_dense)
                .border_1()
                .border_color(palette.line)
                .when_some(controls, |bar, fade| bar.opacity(fade.bar_opacity()))
                .children(
                    self.bottom_underlay.as_ref().filter(|_| !controls.is_some_and(|t| t.moving)).map(|build| build()),
                )
                .child(bottom)
                .children(self.bottom_overlay.as_ref().map(|build| build())),
        );

        div()
            .size_full()
            .relative()
            .font_family(frame.font.clone())
            .text_color(palette.text)
            .text_size(px(theme::text::BODY.size))
            .line_height(px(theme::text::BODY.line))
            .child(self.backdrop.root_ground(now, palette.ground))
            .when(!obscured, |root| {
                let body = body.mb(px(self.action_height));
                let base = div().absolute().inset_0().flex().flex_col();
                let Some((lyrics, offset, _)) = lyrics_swipe else {
                    let opacity = controls.map_or(1.0, ControlTransition::library_opacity);
                    return root.child(base.child(strip.opacity(opacity)).child(body.opacity(opacity)).child(bar));
                };
                // Swipe only the content. A growing vertical clip would cut
                // through the tabs and paint parts of both Play buttons.
                let side = div()
                    .absolute()
                    .left(offset)
                    .top_0()
                    .w(viewport.width)
                    .h(viewport.height)
                    .child(self.backdrop.ground(now, palette.ground))
                    .child(div().absolute().inset_0().child(lyrics));
                root.child(base.pt(px(body_top)).pb(px(bar_height)).child(body))
                    .child(div().absolute().inset_0().overflow_hidden().child(side))
                    .child(
                        strip
                            .absolute()
                            .top_0()
                            .left_0()
                            .right_0()
                            .opacity(controls.map_or(1.0, ControlTransition::bar_opacity)),
                    )
                    .child(bar.absolute().bottom_0().left_0().right_0())
                    .child(div().absolute().inset_0().occlude())
            })
            .when_some(overlay, |root, overlay| {
                root.child(
                    div()
                        .absolute()
                        .inset_0()
                        .occlude()
                        .when(!obscured || palette.ground.a < 1.0, |cover| {
                            cover.child(self.backdrop.ground(now, palette.ground).opacity(overlay_shown))
                        })
                        .child(
                            div()
                                .absolute()
                                .inset_0()
                                .opacity(if switching { 1.0 } else { overlay_shown })
                                .child(overlay),
                        ),
                )
            })
            .children(moving_buttons)
            // Over the overlay too: the full-screen lyrics keep the window's buttons.
            .when(buttons, |root| {
                root.child(div().absolute().top_0().right_0().child(window_buttons(
                    window,
                    palette,
                    entity.clone(),
                    cx,
                )))
            })
            .when(borderless && !self.native_buttons, |root| {
                root.child(
                    div()
                        .absolute()
                        .top(px(controls_top + (sizes::TITLE_BAR - 28.0) / 2.0))
                        .left(px(TRAFFIC_LIGHTS_AT.x - 4.0))
                        .child(borderless_window_buttons(window, entity)),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlay_never_paints_two_transport_rows() {
        for i in 0..=100 {
            let shown = i as f32 / 100.0;
            for moving in [true, false] {
                let fade = ControlTransition { shown, moving, swipe_offset: None };
                let bar = fade.bar_opacity();
                let screen = fade.screen_opacity();
                assert!(bar == 0.0 || screen == 0.0);
                assert!(fade.library_opacity() == 0.0 || fade.lyrics_opacity() == 0.0);
                if moving {
                    // Neither endpoint may run across an adjacent time label.
                    assert!(bar == 0.0 || fade.travel() < 0.01);
                    assert!(screen == 0.0 || fade.travel() > 0.99);
                } else {
                    // With reduced motion one stationary row must stay visible.
                    assert!(bar * (1.0 - shown) + screen * shown >= 0.5);
                }
            }
        }
    }

    #[test]
    fn cover_flight_needs_a_measured_bar_cover_and_room_to_move() {
        let flight = CoverFlight::default();
        let wide = crate::lyrics_screen::STACK_BELOW;
        assert!(!flight.enabled(wide, false));
        flight.bar.set(Some(gpui::Bounds::new(point(px(28.0), px(770.0)), size(px(64.0), px(64.0)))));
        assert!(flight.enabled(wide, false));
        assert!(!flight.enabled(wide - 1.0, false));
        assert!(!flight.enabled(wide, true));
    }

    #[test]
    fn reversing_the_cover_flight_retraces_only_the_distance_travelled() {
        let clock = Clock::new();
        let start = Time(0.0);
        let motion = CoverFlight::motion(0.0, 1.0);
        let opening = clock.tween_at(start, 0.0, 1.0, motion);
        let turn = start.after(motion.seconds / 2.0);
        let from = opening.value(turn);
        let closing = clock.tween_at(turn, from, 0.0, CoverFlight::motion(from, 0.0));
        assert_eq!(closing.value(turn), from);
        assert!(closing.value(turn.after(motion.seconds / 4.0)) < from);
        assert!(closing.done(turn.after(motion.seconds / 2.0)));
    }

    #[test]
    fn borderless_controls_clear_both_the_camera_and_the_menu_bar() {
        assert_eq!(Notch { top: 38.0 }.controls_top(), 38.0);
        assert_eq!(Notch { top: 24.0 }.controls_top(), BORDERLESS_TOP_CLEARANCE);
    }

    #[test]
    fn a_narrow_window_gives_up_the_right_panel_first() {
        assert_eq!(panels_that_fit(1440.0, true), (true, true));
        assert_eq!(panels_that_fit(1100.0, true), (true, true));
        assert_eq!(panels_that_fit(1000.0, true), (true, false));
        assert_eq!(panels_that_fit(760.0, true), (true, false));
        assert_eq!(panels_that_fit(700.0, true), (false, false));
        assert_eq!(panels_that_fit(0.0, true), (false, false));
    }

    #[test]
    fn a_closed_left_panel_leaves_its_room_to_the_right_one() {
        assert_eq!(panels_that_fit(1000.0, false), (true, true));
        assert_eq!(panels_that_fit(780.0, false), (true, true));
        assert_eq!(panels_that_fit(740.0, false), (true, false));
    }

    #[test]
    fn collapsing_panels_leave_room_for_the_grid_on_every_frame() {
        let clock = Clock::new();
        let start = Time(0.0);
        let closing = clock.tween_at(start, 1.0, 0.0, Motion::SIDEBAR);
        for scale in [1.0_f32, 1.25, 1.5, 2.0, 2.5] {
            for width in [420.0, 444.0, 560.0, 739.5, 740.0, 756.0, 991.0, 1051.5, 1052.0, 1120.0] {
                let (left, right) = panels_that_fit(width, true);
                let target = SidebarRooms::new(f32::from(left), f32::from(right), scale).fit(width, scale);
                let inner = ((width - 2.0 * sizes::GAP) * scale).round();
                let reserve = inner.min((CENTER_MIN * scale).round());
                for frame in 0..=45 {
                    let v = closing.value(start.after(frame as f32 / 180.0));
                    let current = SidebarRooms::new(if left { 1.0 } else { v }, if right { 1.0 } else { v }, scale)
                        .fit(width, scale);
                    let center = inner - current.total();
                    assert!(center >= reserve, "width {width}, scale {scale}, frame {frame}");
                    assert!(current.left >= target.left && current.right >= target.right);
                    assert_eq!(center + current.pending_center_width(&target), inner - target.total());
                }
            }
        }
    }

    #[test]
    fn widening_again_does_not_restore_clipped_space_during_a_close() {
        let clock = Clock::new();
        let start = Time(0.0);
        let mut side = Side::new(false);
        side.room = clock.tween_at(start, 1.0, 0.0, Motion::SIDEBAR);
        let end = side.room.end();
        let now = start.after(0.04);
        side.trim_close(0.32, now, &clock);
        assert_eq!(side.room.value(now), 0.32);
        assert_eq!(side.room.end().since(now), end.since(now));
        let later = now.after(0.08);
        let width = side.room.value(later);
        assert!(width > 0.0 && width < 0.32);
        side.trim_close(0.5, later, &clock);
        assert_eq!(side.room.value(later), width);
        side.trim_close(0.0, later, &clock);
        assert_eq!(side.room.value(later.after(0.01)), 0.0);
    }

    #[test]
    fn a_single_visible_sidebar_can_take_the_remaining_space() {
        for scale in [1.0, 1.25, 1.5, 2.0, 2.5] {
            let both = SidebarRooms::new(1.0, 1.0, scale).fit(740.0, scale);
            assert_eq!(both.left, 296.0 * scale);
            assert_eq!(both.right, 0.0);
            let queue = SidebarRooms::new(0.0, 1.0, scale).fit(756.0, scale);
            assert_eq!(queue.right, 312.0 * scale);
        }
    }

    #[test]
    fn sidebar_width_hint_stays_on_the_same_side_of_a_column_threshold() {
        use crate::album_grid::layout::GridMetrics;

        let metrics = GridMetrics::default();
        let clock = Clock::new();
        let start = Time(0.0);
        let hint = WidthHint::new();
        assert_eq!(metrics.columns_for(749.9), 4);
        for scale in [1.0, 1.25, 1.5, 2.0, 2.5] {
            // End as close as the device pixels allow to the fifth column.
            let final_center = (750.0_f32 * scale).ceil();
            for (left, right) in [(1.0, 0.0), (0.0, 1.0), (1.0, 1.0)] {
                let target = SidebarRooms::new(left, right, scale);
                let inner_width = final_center + target.total();
                let left = clock.tween_at(start, 0.0, left, Motion::SIDEBAR);
                let right = clock.tween_at(start, 0.0, right, Motion::SIDEBAR);
                for frame in 0..=44 {
                    let now = start.after(frame as f32 / 180.0);
                    let current = SidebarRooms::new(left.value(now), right.value(now), scale);
                    let width = (inner_width - current.total()) / scale;
                    hint.set(current.pending_center_width(&target));
                    let predicted = hint.target_width(width, scale).unwrap_or(width);
                    assert_eq!(predicted, final_center / scale, "scale {scale}, frame {frame}");
                    assert_eq!(metrics.columns_for(predicted), 5, "scale {scale}, frame {frame}");
                }
            }
        }
    }

    #[test]
    fn queue_toggles_reverse_in_place_and_repeated_focus_keeps_the_same_landing_time() {
        let clock = Clock::new();
        let start = Time(0.0);
        let opening = queue_slide(&clock, start, Tween::fixed(0.0), true);
        let now = start.after(0.1);
        let shown = opening.value(now);
        assert!(shown > 0.0 && shown < 1.0);
        assert_eq!(queue_slide(&clock, now, opening, true), opening);
        let closing = queue_slide(&clock, now, opening, false);
        assert_eq!(closing.value(now), shown);
        assert_eq!(closing.value(closing.end()), 0.0);
        let now = now.after(0.05);
        let reopened = queue_slide(&clock, now, closing, true);
        assert_eq!(reopened.value(now), closing.value(now));
        assert!(reopened.value(now) < shown);
        assert_eq!(reopened.value(reopened.end()), 1.0);
    }

    #[test]
    fn reduced_motion_skips_both_queue_transitions_even_mid_slide() {
        let mut clock = Clock::new();
        let start = Time(0.0);
        let opening = queue_slide(&clock, start, Tween::fixed(0.0), true);
        clock.set_reduce_motion(true);
        let now = start.after(0.1);
        assert_eq!(queue_slide(&clock, now, opening, true), Tween::fixed(1.0));
        assert_eq!(queue_slide(&clock, now, opening, false), Tween::fixed(0.0));
    }

    #[test]
    fn a_released_swipe_settles_from_its_last_exposure() {
        let clock = Clock::new();
        for (open, commit, target) in [(true, true, 1.0), (true, false, 0.0), (false, true, 0.0), (false, false, 1.0)] {
            let mut swipe = PanelSwipe {
                side: ShellSide::Right,
                open,
                layout: SwipeLayout::Takeover,
                exposure: Tween::fixed(0.35),
                lyrics_chrome: Tween::fixed(0.0),
                sampled_exposure: 0.35,
                sampled_at: clock.now(),
                velocity: 0.0,
                phase: SwipePhase::Following,
            };
            let before = clock.now();
            swipe.settle(commit, &clock);
            assert_eq!(swipe.exposure.value(before), 0.35);
            assert_eq!(swipe.exposure.value(swipe.exposure.end()), target);
        }
    }

    #[test]
    fn swipe_release_carries_speed_and_arrives_without_overshooting() {
        let clock = Clock::new();
        let now = clock.now();
        for (from, to, speed) in [(0.4, 1.0, 2.0), (0.6, 0.0, -2.0)] {
            let moving = swipe_to_rest(&clock, now, from, to, speed);
            let stationary = swipe_to_rest(&clock, now, from, to, -speed);
            let first = now.after(0.001);
            assert!(((moving.value(first) - from) / 0.001 - speed).abs() < 0.1);
            assert!((stationary.value(first) - from).abs() < 0.001);
            let mut last = from;
            for frame in 1..=240 {
                let next = moving.value(now.after(frame as f32 / 1000.0));
                assert!((to - next).abs() <= (to - last).abs());
                assert!((from.min(to)..=from.max(to)).contains(&next));
                last = next;
            }
            assert_eq!(moving.value(moving.end()), to);
        }
    }
}
