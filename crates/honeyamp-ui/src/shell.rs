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
pub(crate) const BORDERLESS_TOP_CLEARANCE: f32 = 30.0;
/// Where the title slot starts when the left panel is open: above the content.
const TITLE_LEFT_OPEN: f32 = 360.0;
const TITLE_EDGE: f32 = sizes::GAP + 6.0;
const PANEL_BUTTON: f32 = 28.0;
const TITLE_AFTER_LEFT_BUTTON: f32 = 14.0;
const CAMERA_PAD: f32 = sizes::GAP;
/// The space between the panels and the player bar.
const BAR_GAP: f32 = 2.0;

/// The camera cutout in window-relative logical pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Notch {
    /// Depth of the unsafe area measured from the top of the window.
    pub top: f32,
    /// Horizontal coordinate of the left edge.
    pub left: f32,
    /// Horizontal coordinate of the right edge.
    pub right: f32,
}

impl Notch {
    /// Where controls can start without overlapping the menu bar or camera area.
    pub fn controls_top(self) -> f32 {
        self.top.max(BORDERLESS_TOP_CLEARANCE)
    }

    /// Widths available to the title view on either side of the camera, after
    /// reserving the panel buttons, window edges and clearance from the cutout.
    pub fn title_widths(self, window_width: f32) -> Option<(f32, f32)> {
        let left = self.left - CAMERA_PAD - TITLE_EDGE - TITLE_LIGHTS_WIDTH - PANEL_BUTTON - TITLE_AFTER_LEFT_BUTTON;
        let right = window_width - self.right - CAMERA_PAD - TITLE_EDGE - PANEL_BUTTON;
        (self.left <= self.right && left > 0.0 && right > 0.0).then_some((left, right))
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

/// Whether the shell draws the window buttons.
pub fn draws_window_buttons(window: &Window) -> bool {
    (cfg!(target_os = "windows") || client_decorations(window).is_some()) && !window.is_fullscreen()
}

/// Keeps dragging and window controls available over a full-window setup screen.
pub fn setup_window_chrome(window: &Window, shell: gpui::Entity<Shell>, cx: &App) -> Div {
    let borderless = cfg!(target_os = "macos") && window.is_simple_fullscreen();
    let top = shell.read(cx).controls_top(borderless);
    let palette = Palette::neutral();
    div()
        .absolute()
        .left_0()
        .right_0()
        .top(px(top))
        .h(px(sizes::TITLE_BAR))
        .flex()
        .items_center()
        .when(borderless, |strip| {
            strip.pl(px(TRAFFIC_LIGHTS_AT.x - 4.0)).child(borderless_window_buttons(window, shell.clone()))
        })
        .child(drag_area().h_full().flex_1())
        .when(draws_window_buttons(window), |strip| strip.child(window_buttons(window, palette, shell)))
}

/// The minimize, maximize (or restore) and close buttons. Windows handles these
/// areas natively, including snap layouts. On Linux the buttons handle clicks.
fn window_buttons(window: &Window, palette: Palette, shell: gpui::Entity<Shell>) -> Div {
    let client = client_decorations(window).is_some();
    let glyph = palette.text_2;
    let button = |id: &'static str, area: WindowControlArea, hover: Rgba| {
        // With an id the button keeps its hover state and redraws as soon as the
        // pointer comes or goes, also when nothing else would draw a frame.
        div()
            .id(id)
            .w(px(WINDOW_BUTTON_WIDTH))
            .h(px(sizes::TITLE_BAR))
            .flex()
            .items_center()
            .justify_center()
            .when(!client, |button| button.window_control_area(area))
            .hover(move |style| style.bg(hover))
    };
    let soft = Rgba { a: 0.08, ..palette.text };
    let square = |side: f32| div().size(px(side)).border_1().border_color(glyph);
    let maximize = if window.is_maximized() {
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
fn borderless_window_buttons(window: &Window, shell: gpui::Entity<Shell>) -> Div {
    let active = window.is_window_active();
    let button = |label: &'static str, color, glyph: Div, event: ShellEvent| {
        let shell = shell.clone();
        div()
            .id(label)
            .w(px(20.0))
            .h(px(28.0))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .tooltip(move |_, cx| Tooltip::view(label, cx))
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
                    .child(glyph.opacity(0.0).group_hover("traffic-lights", |style| style.opacity(1.0))),
            )
    };
    let ink = gpui::rgba(0x000000a6);
    let corner = || div().absolute().size(px(3.0)).border_color(ink);
    let restore = div()
        .relative()
        .size(px(8.0))
        .child(corner().left_0().top_0().border_r_1().border_b_1())
        .child(corner().right_0().bottom_0().border_l_1().border_t_1());
    div()
        .group("traffic-lights")
        .block_mouse_except_scroll()
        .flex()
        .child(button("Close window", 0xff5f57, div().child(icon(Icon::Close, 9.0, ink)), ShellEvent::CloseRequested))
        .child(button("Minimize window", 0xfebc2e, div().w(px(7.0)).h(px(1.0)).bg(ink), ShellEvent::MinimizeRequested))
        .child(button("Exit full screen", 0x28c840, restore, ShellEvent::FullscreenRequested))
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

/// How far a side panel travels while it fades in or out, in logical pixels: enough
/// to show where it comes from, too little to sweep across the window.
const PANEL_SLIDE: f32 = 14.0;
/// How long an opening panel waits for its room to open before it fades in.
const PANEL_FADE_DELAY: f32 = 0.04;
const SWIPE_VELOCITY_SAMPLE: f32 = 1.0 / 120.0;
const SWIPE_VELOCITY_EXPIRY: f32 = 0.08;
const LYRICS_CHROME_RELEASE: f32 = 0.2;

enum SwipeLayout {
    Sidebar { initial_exposure: (f32, f32), right_yields: bool },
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

struct Side {
    /// Whether the user wants the panel.
    open: bool,
    /// Whether the window is wide enough for it.
    fits: bool,
    /// The room the panel takes, from 0 (none) to 1 (all of it). The content beside
    /// the panel eases over as it changes.
    room: Tween,
    /// The panel's own opacity, from 0 (hidden) to 1 (shown). The panel stays at the
    /// window's edge and only fades and moves a few pixels, while its room opens.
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

type TitleNotchFit = Box<dyn Fn(Notch, f32, &mut Window, &App) -> bool>;

/// The main window layout.
pub struct Shell {
    slots: ShellSlots,
    notch: Option<Notch>,
    title_fits_notch: Option<TitleNotchFit>,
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
    /// The side panel shown in place of the content because the window is too narrow
    /// for it beside the content, with its fade.
    takeover: Option<ShellSide>,
    takeover_shown: Tween,
    /// Whether a left panel in place of the content is drawn there; when not, its owner
    /// shows something of its own for it (over the window).
    left_in_place: bool,
    width_hint: WidthHint,
    window_width: f32,
    panel_swipe: Option<PanelSwipe>,
    /// Whether a frame has been drawn: what does not fit the first one is hidden
    /// without an animation.
    laid_out: bool,
    /// The side panel that has the keyboard, whose edge is lit.
    focused: Option<ShellSide>,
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
            notch: None,
            title_fits_notch: None,
            left: Side::new(true),
            right: Side::new(true),
            backdrop: Backdrop::new(),
            wanted_backdrop: None,
            tint_enabled: Theme::global(cx).tint_enabled(),
            obscured: Obscured::default(),
            overlay: None,
            overlay_shown: Tween::fixed(0.0),
            takeover: None,
            takeover_shown: Tween::fixed(0.0),
            left_in_place: true,
            width_hint: WidthHint::new(),
            window_width: 0.0,
            panel_swipe: None,
            laid_out: false,
            focused: None,
        }
    }

    /// Lets the title view decide whether its controls fit beside the camera.
    pub fn with_title_notch_fit(mut self, fits: impl Fn(Notch, f32, &mut Window, &App) -> bool + 'static) -> Self {
        self.title_fits_notch = Some(Box::new(fits));
        self
    }

    /// Sets the camera cutout for the current fullscreen display.
    pub fn set_notch(&mut self, notch: Option<Notch>, cx: &mut Context<Self>) {
        if self.notch != notch {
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

    /// The width the centre is about to gain or lose while a panel slides. Hand it to
    /// a grid in the centre so that it lays out for the final width at once.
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
            self.panel_swipe.take().is_some()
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
                    initial_exposure: (self.left.room.value(now), self.right.room.value(now)),
                    right_yields: side == ShellSide::Left && self.right.open && room_without_left && !room_with_left,
                }
            } else if side == ShellSide::Left && !self.left_in_place {
                let Some(view) = narrow_left else { return };
                SwipeLayout::Lyrics(view)
            } else {
                SwipeLayout::Takeover
            };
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
        let swipe = self
            .panel_swipe
            .as_mut()
            .filter(|swipe| swipe.side == side && swipe.open == open && swipe.phase == SwipePhase::AwaitingToggle);
        let committing = swipe.is_some();
        let right_yields = if let Some(swipe) = swipe {
            swipe.settle(true, Clock::global(cx));
            matches!(swipe.layout, SwipeLayout::Sidebar { right_yields: true, .. })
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
        let clock = Clock::global(cx);
        let now = clock.now();
        if open && !fits {
            // No room beside the content: the panel takes its place.
            if self.takeover != Some(side) {
                self.takeover = Some(side);
                self.takeover_shown =
                    if committing { Tween::fixed(1.0) } else { clock.tween_at(now, 0.0, 1.0, Motion::FADE) };
            }
        } else if !open && self.takeover == Some(side) {
            self.takeover = None;
            self.takeover_shown = Tween::fixed(0.0);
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
        self.left = Side::new(left);
        self.right = Side::new(right);
        self.laid_out = false;
        cx.notify();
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
            clock.tween_at(now, self.overlay_shown.value(now), target, Motion::FADE)
        };
        if view.is_some() {
            self.overlay = view;
        }
        cx.notify();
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
            self.takeover_shown = Tween::fixed(0.0);
        }
        let takeover = self.takeover();

        let reduce_motion = Clock::global(cx).reduce_motion();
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
        let mut center_width = None;
        let mut takeover_swipe = None;
        let mut lyrics_swipe = None;
        if let Some(swipe) = swipe {
            let exposure = swipe.exposure.value(now);
            match &swipe.layout {
                SwipeLayout::Sidebar { initial_exposure: (initial_left, initial_right), right_yields } => {
                    // Keep the grid still under the fingers. At commit its existing
                    // width hint lets it reflow alongside the panel's last movement.
                    if swipe.phase != SwipePhase::Committed {
                        let initial = SidebarRooms::new(*initial_left, *initial_right, scale);
                        center_width = Some((width - 2.0 * sizes::GAP - initial.total() / scale).max(0.0));
                    }
                    match swipe.side {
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
                    }
                }
                SwipeLayout::Takeover => {
                    takeover_swipe = Some((swipe.side, exposure));
                    match swipe.side {
                        ShellSide::Left => left = 0.0,
                        ShellSide::Right => right = 0.0,
                    }
                }
                SwipeLayout::Lyrics(view) => {
                    left = 0.0;
                    lyrics_swipe = Some((view.clone(), exposure, swipe.lyrics_chrome.value(now)));
                }
            }
        }
        // The clipped centre keeps its initial width during a swipe. During a
        // transition, predict its final width from the same rooms used for layout.
        let rooms = SidebarRooms::new(left, right, scale);
        let target_rooms = SidebarRooms::new(self.left.target(), self.right.target(), scale);
        let left_width = rooms.left / scale;
        let right_width = rooms.right / scale;
        self.width_hint.set(if center_width.is_some() { 0.0 } else { rooms.pending_center_width(&target_rooms) });
        let slide = if reduce_motion { 0.0 } else { PANEL_SLIDE };

        if self.overlay_shown.done(now) && self.overlay_shown.target() == 0.0 {
            self.overlay = None;
        }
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
            || !self.takeover_shown.done(now)
            || swipe.is_some_and(|swipe| swipe.settling(now));
        if animating {
            crate::debug::animate(window, cx, "panels");
        }

        // AppKit draws the lights in a regular window. Borderless mode draws its own.
        let borderless = cfg!(target_os = "macos") && window.is_simple_fullscreen();
        let split = self
            .notch
            .is_some_and(|notch| self.title_fits_notch.as_ref().is_some_and(|fits| fits(notch, width, window, cx)));
        let lights = if self.notch.is_some() || (cfg!(target_os = "macos") && (!window.is_fullscreen() || borderless)) {
            TITLE_LIGHTS_WIDTH
        } else {
            0.0
        };
        let toolbar_end = TITLE_EDGE + lights + PANEL_BUTTON;
        let title_left = self.left.room.value(now);
        let title_gap = TITLE_AFTER_LEFT_BUTTON
            + if split { 0.0 } else { (TITLE_LEFT_OPEN - toolbar_end - TITLE_AFTER_LEFT_BUTTON).max(0.0) * title_left };
        let controls_top = self.controls_top(borderless);
        // Keep the split title's bounds at the top so it can lay out around the cutout.
        // Lower its controls as a row, together with the panel toggles and window buttons.
        let strip_top = if split { 0.0 } else { controls_top };
        let strip_padding = if split { controls_top } else { 0.0 };
        let body_top = self.panel_swipe_top_inset(window);
        let bar_height = sizes::PLAYER_BAR + sizes::GAP;

        // The window buttons take the top-right corner.
        let buttons = draws_window_buttons(window);
        let entity = cx.entity();
        let toggle_left = entity.clone();
        let toggle_right = entity.clone();
        let strip = div()
            .mt(px(strip_top))
            .h(px(sizes::TITLE_BAR + strip_padding))
            .flex_none()
            .flex()
            .items_center()
            .px(px(TITLE_EDGE))
            .when(buttons, |strip| strip.pr(px(WINDOW_BUTTONS + 6.0)))
            .child(drag_area().w(px(lights)).flex_none())
            .child(
                div().flex().flex_none().pt(px(strip_padding)).child(
                    IconButton::new("toggle-left", Icon::PanelLeft)
                        .active(self.left_visible() || takeover == Some(ShellSide::Left))
                        .tooltip("Left panel")
                        .on_click(move |_, _, cx| {
                            toggle_left.update(cx, |shell, cx| shell.toggle(ShellSide::Left, cx))
                        }),
                ),
            )
            .child(drag_area().w(px(title_gap)).flex_none())
            .child(div().flex_1().min_w_0().h_full().child(self.slots.title.clone()))
            .child(
                div().flex().flex_none().pt(px(strip_padding)).child(
                    IconButton::new("toggle-right", Icon::PanelRight)
                        .active(self.right_visible() || takeover == Some(ShellSide::Right))
                        .tooltip("Right panel")
                        .on_click(move |_, _, cx| {
                            toggle_right.update(cx, |shell, cx| shell.toggle(ShellSide::Right, cx))
                        }),
                ),
            );

        let focused = self.focused;
        let outline = |width: f32| div().absolute().top_0().bottom(px(BAR_GAP)).w(px(width)).rounded(px(radius::CARD));
        let card = |view: &AnyView, width: f32, side: ShellSide| {
            // The panel with the keyboard says so with a lit edge.
            let lit = focused == Some(side);
            outline(width)
                .bg(palette.glass)
                .border_1()
                .border_color(if lit { Rgba { a: 0.55, ..palette.accent_soft } } else { palette.line })
                .overflow_hidden()
                .child(view.clone().cached(StyleRefinement::default().size_full()))
        };
        // The glow around the lit panel, drawn outside the room that clips the panel:
        // clipped there, it ended in a hard edge a gap away from the panel.
        let glow = |width: f32, side: ShellSide| {
            (focused == Some(side))
                .then(|| outline(width).shadow(theme::glow(Rgba { a: 0.16, ..palette.accent_soft }, 18.0, 0.0)))
        };
        let panel_room = |side: ShellSide, exposure: f32, swiping: bool, shown: f32| {
            let (view, panel_width, room_width) = match side {
                ShellSide::Left => (&self.slots.left, sizes::LEFT_PANEL, left_width),
                ShellSide::Right => (&self.slots.right, sizes::RIGHT_PANEL, right_width),
            };
            let offset = px(snap(if swiping { -panel_width * (1.0 - exposure) } else { slide * (1.0 - shown) }));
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
                    div()
                        .absolute()
                        .inset_0()
                        .overflow_hidden()
                        .child(position(card(view, panel_width, side)).opacity(opacity))
                        .when(swiping, |clip| clip.child(div().absolute().inset_0().occlude())),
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
                    .child(view.clone().cached(StyleRefinement::default().size_full())),
            )
        };
        let drawn_in_place =
            takeover.filter(|side| takeover_swipe.is_none() && (*side == ShellSide::Right || self.left_in_place));
        let middle = div()
            .flex_1()
            .min_w_0()
            .h_full()
            .relative()
            .child(match drawn_in_place {
                Some(side) => panel_in_place(side).h_full().opacity(self.takeover_shown.value(now)),
                None => div()
                    .h_full()
                    .pb(px(sizes::GAP))
                    .when_some(center_width, |center, width| {
                        center.overflow_hidden().child(
                            div()
                                .w(px(width))
                                .h_full()
                                .child(self.slots.center.clone().cached(StyleRefinement::default().size_full())),
                        )
                    })
                    .when(center_width.is_none(), |center| {
                        center.child(self.slots.center.clone().cached(StyleRefinement::default().size_full()))
                    }),
            })
            .when_some(takeover_swipe, |middle, (side, exposure)| {
                let x = sizes::GAP + left_width;
                let room = (width - x - sizes::GAP - right_width).max(0.0);
                let offset = snap((1.0 - exposure) * room) * if side == ShellSide::Left { -1.0 } else { 1.0 };
                middle.child(
                    div()
                        .absolute()
                        .inset_0()
                        .overflow_hidden()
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
                                .child(panel_in_place(side).h_full()),
                        )
                        .child(div().absolute().inset_0().occlude()),
                )
            });
        let body = div()
            .flex_1()
            .min_h_0()
            .flex()
            .px(px(sizes::GAP))
            .when(left > 0.0 || left_swipe, |body| {
                body.child(panel_room(ShellSide::Left, left, left_swipe, self.left.shown.value(now)))
            })
            .child(middle)
            .when(right > 0.0 || right_swipe, |body| {
                body.child(panel_room(ShellSide::Right, right, right_swipe, self.right.shown.value(now)))
            });

        let bar = div().flex_none().h(px(bar_height)).px(px(sizes::GAP)).pb(px(sizes::GAP)).child(
            div()
                .size_full()
                .rounded(px(radius::BAR))
                .bg(palette.glass_dense)
                .border_1()
                .border_color(palette.line)
                .child(self.slots.bottom.clone().cached(StyleRefinement::default().size_full())),
        );

        let overlay_shown = self.overlay_shown.value(now);
        let overlay = self.overlay.clone().filter(|_| lyrics_swipe.is_none() && overlay_shown > 0.0);
        div()
            .size_full()
            .relative()
            .font_family(frame.font.clone())
            .text_color(palette.text)
            .text_size(px(theme::text::BODY.size))
            .line_height(px(theme::text::BODY.line))
            .child(self.backdrop.ground(now, palette.ground))
            .when(!obscured, |root| {
                root.child(div().absolute().inset_0().flex().flex_col().child(strip).child(body).child(bar))
            })
            .when_some(overlay, |root, overlay| {
                root.child(
                    div()
                        .absolute()
                        .inset_0()
                        .occlude()
                        .opacity(overlay_shown)
                        .child(self.backdrop.ground(now, palette.ground))
                        .child(div().absolute().inset_0().child(overlay)),
                )
            })
            .when_some(lyrics_swipe, |root, (lyrics, exposure, chrome)| {
                // Keep the lyrics at their full-screen size and origin. Only the
                // body is exposed here, so the shell still supplies the controls.
                // In a regular window the lyrics' Back control extends below the title.
                let back_bottom = if buttons { sizes::TITLE_BAR + 8.0 } else { 30.0 } + 28.0;
                let top = snap(body_top.max(back_bottom) * (1.0 - chrome));
                let bottom = snap(bar_height * (1.0 - chrome));
                root.child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .top(px(top))
                        .bottom(px(bottom))
                        .overflow_hidden()
                        .child(
                            div()
                                .absolute()
                                .left(px(-snap(width * (1.0 - exposure))))
                                .top(px(-top))
                                .w(viewport.width)
                                .h(viewport.height)
                                .child(self.backdrop.ground(now, palette.ground))
                                .child(div().absolute().inset_0().child(lyrics)),
                        )
                        .child(div().absolute().inset_0().occlude()),
                )
            })
            // Over the overlay too: the full-screen lyrics keep the window's buttons.
            .when(buttons, |root| {
                root.child(div().absolute().top_0().right_0().child(window_buttons(window, palette, entity.clone())))
            })
            .when(borderless, |root| {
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
    fn title_uses_the_actual_width_on_each_side_of_the_camera() {
        let notch = Notch { top: 38.0, left: 570.0, right: 750.0 };
        assert_eq!(notch.title_widths(1440.0), Some((426.0, 632.0)));
        assert_eq!(notch.title_widths(806.0), None);
        assert_eq!(Notch { left: 72.0, ..notch }.title_widths(1440.0), None);
    }

    #[test]
    fn unknown_side_areas_put_the_title_below_the_notch() {
        assert_eq!(Notch { top: 38.0, left: 0.0, right: 1440.0 }.title_widths(1440.0), None);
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
