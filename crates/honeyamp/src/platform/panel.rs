//! The panel that a left click on the menu bar icon (macOS) or the tray icon (Linux)
//! opens: the cover, the track, play/pause, previous and next, a thin line of
//! progress (a click or a drag on it seeks) and the track that comes next, on a dark
//! rounded panel tinted by the cover.
//!
//! Like the search popup it is a window of its own, created when shown and removed
//! when hidden: a frameless panel under the menu bar icon on macOS, a layer-shell
//! overlay in the top-right corner on Wayland, an undecorated window there on X11.
//! It goes away on Escape, when it loses the keyboard, or with another click on the
//! icon. What it shows comes from [`media`]; what it does goes to the dispatcher.

use std::rc::Rc;
use std::time::Duration;

use gpui::{
    App, Bounds, Context, CursorStyle, DispatchPhase, DisplayId, FocusHandle, Focusable, FontWeight, Hitbox,
    HitboxBehavior, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ObjectFit, Pixels, Point,
    Rgba, SharedString, Task, Window, WindowBackgroundAppearance, WindowBounds, WindowDecorations, WindowHandle,
    WindowKind, WindowOptions, canvas, div, fill, img, linear_color_stop, linear_gradient, point, prelude::*, px, size,
};
use honeyamp_core::command::{Change, Command};
use honeyamp_ui::format;
use honeyamp_ui::icon::{Icon, icon};
use honeyamp_ui::player_bar::{PlayerBarEvent, transport_row};
use honeyamp_ui::theme::{self, Frame, radius, tabular, text};
use honeyamp_ui::tint::PanelColors;

use crate::app::APP_ID;
use crate::dispatch::{self, Action, Origin};
use crate::log;
use crate::platform::media::{self, Media, NowShowing};
use crate::platform::remote::Status;

/// The panel's size in logical pixels.
const PANEL_WIDTH: f32 = 320.0;
const PANEL_HEIGHT: f32 = 244.0;
/// The gap between the menu bar icon and the panel, and between the panel and the
/// edges of the screen.
const GAP: f32 = 6.0;
const SCREEN_EDGE: f32 = 8.0;
/// The panel's drop shadow: how far down it falls, its blur, how far its shape is
/// inset from the panel's edges, and its opacity. GPUI's blur radius is the standard
/// deviation of the Gaussian (half the CSS blur): the shadow fades over three blur
/// radii past its shape.
const SHADOW_Y: f32 = 16.0;
const SHADOW_BLUR: f32 = 14.0;
const SHADOW_INSET: f32 = 13.0;
const SHADOW_ALPHA: f32 = 0.5;
/// How far past the panel's edges the shadow still shows: at two and a half blur
/// radii past its shape it is below one 255th.
const SHADOW_REACH: f32 = 2.5 * SHADOW_BLUR - SHADOW_INSET;
/// Transparent room around the panel inside its window, for all of its shadow: left
/// and right, above, below. Cut short by the window's edges, a soft shadow ends in a
/// visible rectangle with square corners. Above, the window ends at the menu bar.
const MARGIN_X: f32 = SHADOW_REACH;
const MARGIN_TOP: f32 = GAP;
const MARGIN_BOTTOM: f32 = SHADOW_REACH + SHADOW_Y;
const _: () = assert!(SHADOW_REACH - SHADOW_Y <= MARGIN_TOP, "the shadow must not reach above the window");
/// The progress line: how thick it is drawn, and how tall the strip is that takes
/// clicks on it.
const LINE: f32 = 3.0;
const LINE_HIT: f32 = 13.0;
/// The cover's side.
const COVER: f32 = 64.0;
/// How often the progress line may move at most, and how long it may stand still at
/// most while playing.
const TICK_MIN: Duration = Duration::from_millis(250);
const TICK_MAX: Duration = Duration::from_secs(2);

/// Where the icon that opened the panel is: its rectangle relative to the top-left
/// corner of its display, and the display.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Anchor {
    /// The display the icon is on.
    pub display: DisplayId,
    /// The icon's rectangle.
    pub bounds: Bounds<Pixels>,
}

/// The root view of the panel window.
pub(crate) struct TrayPanel {
    focus: FocusHandle,
    /// Whether the window has had the keyboard yet: it only hides on losing it once it
    /// has had it.
    was_active: bool,
    /// Redraws the moving progress line, while playing.
    tick: Option<Task<()>>,
    /// Where the progress line is dragged to, as a share of the track, while the
    /// button is held down on it.
    seeking: Option<f32>,
    _subscriptions: [gpui::Subscription; 2],
}

impl TrayPanel {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        window.set_window_title("honeyamp");
        super::make_frameless(window);
        let subscriptions = [
            cx.observe_global::<Media>(|this, cx| {
                // A new state: the progress line is timed anew.
                this.tick = None;
                cx.notify();
            }),
            cx.observe_window_activation(window, |this, window, _| {
                if window.is_window_active() {
                    this.was_active = true;
                } else if this.was_active {
                    window.remove_window();
                }
            }),
        ];
        Self {
            focus: cx.focus_handle(),
            was_active: window.is_window_active(),
            tick: None,
            seeking: None,
            _subscriptions: subscriptions,
        }
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let modifiers = &event.keystroke.modifiers;
        if modifiers.control || modifiers.alt || modifiers.platform {
            return;
        }
        match event.keystroke.key.as_str() {
            "escape" => window.remove_window(),
            "space" => post(Command::PlayPause, cx),
            "left" => post(Command::Previous, cx),
            "right" => post(Command::Next, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    /// Asks for a redraw when the progress line has moved by a pixel, while playing.
    fn schedule_tick(&mut self, now: &NowShowing, line_width: f32, cx: &mut Context<Self>) {
        let duration = now.track.as_ref().and_then(|track| track.duration).unwrap_or_default();
        if now.status != Status::Playing || duration.is_zero() || self.tick.is_some() {
            return;
        }
        let per_pixel = duration.div_f32(line_width.max(1.0)).clamp(TICK_MIN, TICK_MAX);
        self.tick = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(per_pixel).await;
            this.update(cx, |this, cx| {
                this.tick = None;
                cx.notify();
            })
            .ok();
        }));
    }

    /// Follows the pointer on the progress line: a press starts a seek, moves while
    /// the button is held show where it would go, and the release seeks there.
    fn seek_pointer(&mut self, pointer: SeekPointer, duration: Duration, cx: &mut Context<Self>) {
        match pointer {
            SeekPointer::Down(at) => self.seeking = Some(at),
            SeekPointer::Move(at) if self.seeking.is_some() => self.seeking = Some(at),
            SeekPointer::Up(at) if self.seeking.take().is_some() => {
                let millis = (duration.as_secs_f64() * f64::from(at) * 1000.0).round() as i64;
                post(Command::Seek(Change::To(millis)), cx);
            }
            _ => return,
        }
        cx.notify();
    }
}

/// What the pointer does on the progress line, with its position along the line
/// from 0 to 1.
#[derive(Clone, Copy, Debug, PartialEq)]
enum SeekPointer {
    /// The left button went down on the line.
    Down(f32),
    /// The pointer moved, anywhere in the window.
    Move(f32),
    /// The left button was released, anywhere in the window.
    Up(f32),
}

/// The position of `point` along `bounds`, from 0 to 1.
fn fraction_along(bounds: Bounds<Pixels>, point: Point<Pixels>) -> f32 {
    let width = f32::from(bounds.size.width);
    if width <= 0.0 {
        return 0.0;
    }
    (f32::from(point.x - bounds.origin.x) / width).clamp(0.0, 1.0)
}

/// Reports the pointer on the progress line's hitbox until the next frame; call it
/// while painting the line. A press counts only on the line; moves and the release
/// count anywhere in the window, so that a drag past the line's ends goes on.
fn track_seek(hitbox: &Hitbox, window: &mut Window, handler: impl Fn(SeekPointer, &mut App) + 'static) {
    let handler = Rc::new(handler);
    let bounds = hitbox.bounds;
    let (on_down, line) = (handler.clone(), hitbox.clone());
    window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
        if phase == DispatchPhase::Bubble
            && event.button == MouseButton::Left
            && line.is_hovered_at(event.position, window)
        {
            on_down(SeekPointer::Down(fraction_along(bounds, event.position)), cx);
            cx.stop_propagation();
        }
    });
    let on_move = handler.clone();
    window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
        if phase == DispatchPhase::Bubble {
            on_move(SeekPointer::Move(fraction_along(bounds, event.position)), cx);
        }
    });
    window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
        if phase == DispatchPhase::Bubble && event.button == MouseButton::Left {
            handler(SeekPointer::Up(fraction_along(bounds, event.position)), cx);
        }
    });
}

impl Focusable for TrayPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for TrayPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let frame = Frame::begin(window, cx);
        let palette = frame.palette;
        let now = media::now_showing(cx);
        let line_width = PANEL_WIDTH - 2.0 * 18.0;
        if let Some(now) = &now {
            self.schedule_tick(now, line_width, cx);
        }
        let surface = Rgba { a: 1.0, ..palette.overlay };
        let playing = now.as_ref().is_some_and(|now| now.status == Status::Playing);
        let track = now.as_ref().and_then(|now| now.track.clone());

        // The glow of the cover's colours at the top, fading into the panel.
        let glow = now.as_ref().and_then(|now| now.colors).map(|colors| {
            let colors = PanelColors::of(colors);
            div()
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .h(px(150.0))
                .rounded_t(px(radius::CARD))
                .bg(linear_gradient(
                    90.0,
                    linear_color_stop(Rgba { a: 0.5, ..colors.start }, 0.0),
                    linear_color_stop(Rgba { a: 0.42, ..colors.end }, 1.0),
                ))
                .child(div().size_full().bg(linear_gradient(
                    180.0,
                    linear_color_stop(Rgba { a: 0.0, ..surface }, 0.0),
                    linear_color_stop(surface, 1.0),
                )))
        });

        let cover = match now.as_ref().and_then(|now| now.cover.clone()) {
            Some(image) => {
                img(image).size(px(COVER)).rounded(px(radius::COVER)).object_fit(ObjectFit::Cover).into_any_element()
            }
            None => div()
                .size(px(COVER))
                .rounded(px(radius::COVER))
                .bg(palette.white(0.08))
                .flex()
                .items_center()
                .justify_center()
                .child(icon(Icon::Playing, 22.0, palette.text_3))
                .into_any_element(),
        };
        let (title, subtitle, album): (SharedString, SharedString, SharedString) = match &track {
            Some(track) => (track.title.clone().into(), track.artist.clone().into(), track.album.clone().into()),
            None => ("Nothing is playing".into(), "Pick an album in honeyamp".into(), SharedString::default()),
        };
        let heading = div()
            .id("panel-track")
            .flex()
            .items_center()
            .gap(px(14.0))
            .cursor_pointer()
            .on_click(|_, window, cx| {
                post(Command::ShowWindow, cx);
                window.remove_window();
            })
            .child(div().flex_none().shadow(theme::drop_shadow(6.0, 16.0, 0.0, 0.4)).child(cover))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .truncate()
                            .font_family(frame.display_font.clone())
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(text::TITLE.size))
                            .line_height(px(text::TITLE.line))
                            .child(title),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_size(px(text::SMALL.size))
                            .line_height(px(text::SMALL.line))
                            .text_color(palette.text_2)
                            .child(subtitle),
                    )
                    .when(!album.is_empty(), |column| {
                        column.child(
                            div()
                                .truncate()
                                .text_size(px(text::SMALL.size))
                                .line_height(px(text::SMALL.line))
                                .text_color(palette.text_3)
                                .child(album),
                        )
                    }),
            );

        let (mut position, duration) = match (&now, &track) {
            (Some(now), Some(track)) => (now.position, track.duration),
            _ => (Duration::ZERO, None),
        };
        let seekable = duration.filter(|duration| !duration.is_zero());
        if seekable.is_none() {
            self.seeking = None;
        }
        // While the line is dragged, it and the times show where the seek goes.
        if let (Some(at), Some(duration)) = (self.seeking, seekable) {
            position = duration.mul_f32(at);
        }
        let fraction =
            seekable.map_or(0.0, |duration| (position.as_secs_f32() / duration.as_secs_f32()).clamp(0.0, 1.0));
        let (empty, filled) = (palette.white(0.14), palette.accent);
        let panel = cx.entity();
        let progress = canvas(
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |bounds, hitbox, window, _| {
                // A thin line in the middle of a taller strip that is easier to hit.
                let line = Bounds {
                    origin: point(bounds.origin.x, bounds.origin.y + (bounds.size.height - px(LINE)) / 2.0),
                    size: size(bounds.size.width, px(LINE)),
                };
                window.paint_quad(fill(line, empty).corner_radii(px(LINE / 2.0)));
                if fraction > 0.0 {
                    let played = Bounds { size: size(line.size.width * fraction, line.size.height), ..line };
                    window.paint_quad(fill(played, filled).corner_radii(px(LINE / 2.0)));
                }
                let Some(duration) = seekable else { return };
                window.set_cursor_style(CursorStyle::PointingHand, &hitbox);
                track_seek(&hitbox, window, move |pointer, cx| {
                    panel.update(cx, |panel, cx| panel.seek_pointer(pointer, duration, cx));
                });
            },
        )
        .w(px(line_width))
        .h(px(LINE_HIT));
        let remaining = duration.map(|duration| duration.saturating_sub(position));
        let times = div()
            .flex()
            .justify_between()
            .text_size(px(text::TINY.size))
            .line_height(px(text::TINY.line))
            .font_features(tabular())
            .text_color(palette.text_3)
            .child(if track.is_some() { format::position(position.as_secs_f32()) } else { String::new() })
            .child(remaining.map(|left| format!("-{}", format::duration(left.as_secs_f32()))).unwrap_or_default());

        let controls = div().flex().justify_center().child(transport_row(
            playing,
            |event, _, cx| match event {
                PlayerBarEvent::PlayPause => post(Command::PlayPause, cx),
                PlayerBarEvent::Previous => post(Command::Previous, cx),
                PlayerBarEvent::Next => post(Command::Next, cx),
                PlayerBarEvent::Seek(_) | PlayerBarEvent::Volume(_) => {}
            },
            window,
            cx,
        ));

        let next = now.as_ref().and_then(|now| now.next.clone());
        let up_next = div()
            .flex()
            .flex_col()
            .pt(px(10.0))
            .border_t_1()
            .border_color(palette.white(0.09))
            .child(
                div()
                    .text_size(px(text::TINY.size))
                    .line_height(px(text::TINY.line))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(palette.text_3)
                    .child("UP NEXT"),
            )
            .child(
                div()
                    .truncate()
                    .text_size(px(text::BODY.size))
                    .line_height(px(text::BODY.line))
                    .text_color(if next.is_some() { palette.text_2 } else { palette.text_3 })
                    .child(match next {
                        Some(next) if next.artist.is_empty() => next.title,
                        Some(next) => format!("{} · {}", next.title, next.artist).into(),
                        None => SharedString::from("Nothing after this track"),
                    }),
            );

        let panel = div()
            .id("tray-panel")
            .occlude()
            .relative()
            .w(px(PANEL_WIDTH))
            .h(px(PANEL_HEIGHT))
            .flex()
            .flex_col()
            .px(px(18.0))
            .pt(px(16.0))
            .pb(px(14.0))
            .rounded(px(radius::CARD))
            .bg(surface)
            .border_1()
            .border_color(palette.white(0.12))
            .overflow_hidden()
            .shadow(theme::drop_shadow(SHADOW_Y, SHADOW_BLUR, -SHADOW_INSET, SHADOW_ALPHA))
            .font_family(frame.font.clone())
            .text_color(palette.text)
            .children(glow)
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .size_full()
                    .child(heading)
                    // The line's strip is taller than the line: less margin keeps the
                    // line where it was.
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .mt(px(14.0 - (LINE_HIT - LINE) / 2.0))
                            .gap(px(6.0 - (LINE_HIT - LINE) / 2.0))
                            .child(progress)
                            .child(times),
                    )
                    .child(div().mt(px(8.0)).child(controls))
                    .child(div().mt_auto().child(up_next)),
            );

        div()
            .id("tray-panel-window")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key_down))
            // A click beside the panel closes it, as one outside the window would.
            .on_mouse_down(gpui::MouseButton::Left, |_, window, _| window.remove_window())
            .size_full()
            .pt(px(MARGIN_TOP))
            .px(px(MARGIN_X))
            .child(panel)
    }
}

/// Posts a command to the dispatcher, from the panel.
fn post(command: Command, cx: &mut App) {
    dispatch::post(Action::Command(command), Origin::Tray, cx);
}

/// The size of the panel's window, shadow room included.
fn window_size() -> gpui::Size<Pixels> {
    size(px(PANEL_WIDTH + 2.0 * MARGIN_X), px(PANEL_HEIGHT + MARGIN_TOP + MARGIN_BOTTOM))
}

/// Where the panel's window goes for an icon at `icon` on a display of
/// `display_width`: centred under the icon, kept on the display.
fn window_bounds_under(icon: Bounds<Pixels>, display_width: Pixels) -> Bounds<Pixels> {
    let size = window_size();
    let centre = icon.origin.x + icon.size.width / 2.0;
    let highest = display_width - px(PANEL_WIDTH + SCREEN_EDGE);
    let left = (centre - px(PANEL_WIDTH / 2.0)).min(highest).max(px(SCREEN_EDGE));
    let top = icon.origin.y + icon.size.height + px(GAP);
    Bounds { origin: point(left - px(MARGIN_X), top - px(MARGIN_TOP)), size }
}

/// Where the panel's window goes without an icon to hang under: the top-right corner
/// of the usable part of a display.
fn window_bounds_in_corner(visible: Bounds<Pixels>) -> Bounds<Pixels> {
    let size = window_size();
    let right = visible.origin.x + visible.size.width;
    Bounds { origin: point(right - size.width, visible.origin.y), size }
}

/// Window options for the panel in a window of `kind` with these bounds.
fn options(kind: WindowKind, bounds: Bounds<Pixels>, display: Option<DisplayId>) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: None,
        focus: true,
        show: true,
        kind,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        display_id: display,
        window_background: WindowBackgroundAppearance::Transparent,
        app_id: Some(APP_ID.to_string()),
        window_decorations: Some(WindowDecorations::Client),
        ..Default::default()
    }
}

/// The ways to open the panel's window, best first, with a name for messages.
fn candidates(anchor: Option<Anchor>, cx: &App) -> Vec<(&'static str, WindowOptions)> {
    let display = anchor
        .and_then(|anchor| cx.displays().into_iter().find(|display| display.id() == anchor.display))
        .or_else(|| cx.primary_display());
    let corner = || {
        let visible = display
            .as_ref()
            .map_or(Bounds::new(point(px(0.0), px(0.0)), window_size()), |display| display.visible_bounds());
        window_bounds_in_corner(visible)
    };
    let bounds = match (&anchor, &display) {
        (Some(anchor), Some(display)) => window_bounds_under(anchor.bounds, display.bounds().size.width),
        _ => corner(),
    };
    let display_id = display.as_ref().map(|display| display.id());
    let mut candidates = Vec::new();
    if cfg!(target_os = "macos") {
        candidates.push(("pop-up panel", options(WindowKind::PopUp, bounds, display_id)));
        return candidates;
    }
    #[cfg(target_os = "linux")]
    if cx.compositor_name() == "Wayland" {
        use gpui::layer_shell::{Anchor as Edge, KeyboardInteractivity, Layer, LayerShellOptions};
        let layer = WindowKind::LayerShell(LayerShellOptions {
            namespace: format!("{APP_ID}.panel"),
            layer: Layer::Overlay,
            // The window's own transparent margins keep the panel off the edges.
            anchor: Edge::TOP | Edge::RIGHT,
            // Like the search popup: a surface that may take the keyboard only on
            // demand loses it again at once on some compositors.
            keyboard_interactivity: KeyboardInteractivity::Exclusive,
            ..Default::default()
        });
        candidates.push(("layer-shell overlay", options(layer, bounds, display_id)));
    }
    candidates.push(("undecorated window", options(WindowKind::Normal, bounds, display_id)));
    candidates
}

/// Opens the panel under `anchor` (or in the corner of the screen without one) and
/// gives it the keyboard.
pub(crate) fn open(anchor: Option<Anchor>, cx: &mut App) -> Result<WindowHandle<TrayPanel>, String> {
    let mut failures = Vec::new();
    for (kind, options) in candidates(anchor, cx) {
        match cx.open_window(options, |window, cx| cx.new(|cx| TrayPanel::new(window, cx))) {
            Ok(handle) => {
                if !failures.is_empty() {
                    log::info(format_args!("menu bar panel opened as {kind}; {}", failures.join("; ")));
                }
                handle
                    .update(cx, |panel, window, cx| {
                        window.focus(&panel.focus, cx);
                        window.activate_window();
                    })
                    .ok();
                return Ok(handle);
            }
            Err(error) => failures.push(format!("{kind}: {error:#}")),
        }
    }
    Err(failures.join("; "))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bounds(x: f32, y: f32, width: f32, height: f32) -> Bounds<Pixels> {
        Bounds { origin: point(px(x), px(y)), size: size(px(width), px(height)) }
    }

    #[test]
    fn the_panel_hangs_centred_under_its_icon() {
        let icon = bounds(1000.0, 0.0, 24.0, 24.0);
        let window = window_bounds_under(icon, px(1440.0));
        let panel_left = window.origin.x + px(MARGIN_X);
        assert_eq!(panel_left + px(PANEL_WIDTH / 2.0), px(1012.0), "centred");
        assert_eq!(window.origin.y + px(MARGIN_TOP), px(24.0 + GAP), "just under the menu bar");
        assert_eq!(window.size, window_size());
    }

    #[test]
    fn the_panel_stays_on_the_display() {
        let near_right = window_bounds_under(bounds(1420.0, 0.0, 20.0, 24.0), px(1440.0));
        assert_eq!(near_right.origin.x + px(MARGIN_X + PANEL_WIDTH), px(1440.0 - SCREEN_EDGE));
        let near_left = window_bounds_under(bounds(0.0, 0.0, 20.0, 24.0), px(1440.0));
        assert_eq!(near_left.origin.x + px(MARGIN_X), px(SCREEN_EDGE));
    }

    #[test]
    fn the_shadow_fits_in_the_window() {
        // Above, the window ends where the menu bar does.
        let window = window_bounds_under(bounds(1000.0, 0.0, 24.0, 24.0), px(1440.0));
        assert_eq!(window.origin.y, px(24.0));
        let size = window_size();
        assert!(f32::from(size.width) >= PANEL_WIDTH + 2.0 * SHADOW_REACH);
        assert!(f32::from(size.height) >= PANEL_HEIGHT + MARGIN_TOP + SHADOW_REACH + SHADOW_Y);
    }

    #[test]
    fn a_point_on_the_progress_line_is_a_share_of_it() {
        let line = bounds(100.0, 50.0, 200.0, 13.0);
        assert_eq!(fraction_along(line, point(px(150.0), px(55.0))), 0.25);
        assert_eq!(fraction_along(line, point(px(20.0), px(0.0))), 0.0, "before the start");
        assert_eq!(fraction_along(line, point(px(900.0), px(0.0))), 1.0, "past the end");
        assert_eq!(fraction_along(bounds(0.0, 0.0, 0.0, 13.0), point(px(5.0), px(0.0))), 0.0);
    }

    #[test]
    fn without_an_icon_the_panel_takes_the_top_right_corner() {
        let window = window_bounds_in_corner(bounds(0.0, 30.0, 1920.0, 1050.0));
        assert_eq!(window.origin.x + window.size.width, px(1920.0), "at the right edge");
        assert_eq!(window.origin.y, px(30.0), "under the top bar");
    }
}
