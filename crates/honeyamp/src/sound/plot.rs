//! Editable EQ response before preamp, graphic sliders and compressor transfer curve.

mod input;
mod paint;
mod response;

use gpui::{
    Bounds, Context, CursorStyle, DispatchPhase, HitboxBehavior, MouseButton, MouseDownEvent, PathBuilder,
    ScrollHandle, Window, canvas, div, fill, point, prelude::*, px, size,
};
use honeyamp_core::{
    audio::dsp::{Band, Compressor, DspSettings},
    command::sound::Parameter,
    sound::{EqMode, SoundSettings},
};
use honeyamp_i18n::tr;
use honeyamp_ui::{
    controls::palette,
    debug,
    motion::{Clock, Motion, Tween},
    theme::{radius, tabular, text},
    tint::Palette,
};

use super::SoundWindow;
use input::{Handle, Input, Slider, Surface};
use paint::Chart;
use response::Response;

/// Keep a filter recognizable across tracks. Only its tint follows the album.
pub(super) fn band_color(index: usize, p: Palette) -> gpui::Rgba {
    const COLORS: [u32; 8] = [0xee9d81, 0xf5c377, 0x85dbc2, 0x9cbdfa, 0xc2a4f6, 0xe993be, 0xa3c97b, 0x90dae2];
    honeyamp_ui::tint::mix(gpui::rgb(COLORS[index % COLORS.len()]), p.accent_soft, 0.06)
}

fn frequency(x: f32) -> f32 {
    let (low, high) = Parameter::Frequency.range();
    low * (high / low).powf(x.clamp(0., 1.))
}

fn position(hz: f32) -> f32 {
    let (low, high) = Parameter::Frequency.range();
    (hz / low).ln() / (high / low).ln()
}

fn hz_label(hz: f32) -> String {
    if hz < 1000. { format!("{hz:.0}") } else { format!("{}k", (hz / 100.).round() / 10.) }
}

fn db_label(db: f32) -> String {
    if db > 0. { format!("+{db:.1}") } else { format!("{db:.1}") }
}

pub(super) fn follow<const N: usize>(
    key: &'static str,
    target: [f32; N],
    window: &mut Window,
    cx: &mut Context<SoundWindow>,
) -> [f32; N] {
    let state = window.use_keyed_state(key, cx, |_, _| target.map(Tween::fixed));
    state.update(cx, |values, cx| {
        let clock = Clock::global(cx);
        let now = clock.now();
        for (tween, to) in values.iter_mut().zip(target) {
            if clock.reduce_motion() {
                *tween = Tween::fixed(to);
            } else if tween.target() != to {
                *tween = clock.tween_at(now, tween.value(now), to, Motion { seconds: 0.16, ..Motion::REFLOW });
            }
        }
        if values.iter().any(|t| !t.done(now)) {
            debug::animate(window, cx, "sound controls");
        }
        values.map(|t| t.value(now))
    })
}

pub(super) fn preview(bands: &[Band], rate: u32, palette: Palette) -> impl IntoElement + use<> {
    sparkline(bands, rate, palette, 37., 20., 32)
}

pub(super) fn large_preview(bands: &[Band], rate: u32, palette: Palette) -> impl IntoElement + use<> {
    sparkline(bands, rate, palette, 368., 112., 360)
}

fn sparkline(
    bands: &[Band],
    rate: u32,
    palette: Palette,
    width: f32,
    height: f32,
    samples: usize,
) -> impl IntoElement + use<> {
    let plan = DspSettings { eq_enabled: true, bands: bands.to_vec(), ..Default::default() }.prepare(rate);
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let Ok(plan) = plan else { return };
            let mut curve = PathBuilder::stroke(px(1.7));
            for i in 0..=samples {
                let fraction = i as f32 / samples as f32;
                let db = plan.response_db(frequency(fraction)).clamp(-12., 12.);
                let x = bounds.left() + bounds.size.width * fraction;
                let y = bounds.center().y - px(db * (height - 2.) / 24.);
                if i == 0 {
                    curve.move_to(point(x, y));
                } else {
                    curve.line_to(point(x, y));
                }
            }
            if let Ok(path) = curve.build() {
                window.paint_path(path, palette.accent_soft);
            }
        },
    )
    .w(px(width))
    .h(px(height))
    .flex_none()
}

pub(super) fn slider(
    settings: &SoundSettings,
    selected: usize,
    parameter: Parameter,
    window: &mut Window,
    cx: &mut Context<SoundWindow>,
) -> impl IntoElement + use<> {
    let palette = palette(window, cx);
    let input = Input::new(parameter.key(), window, cx);
    let value = parameter.value(settings, selected);
    let linked = settings.linked;
    canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |bounds, hitbox, window, _| {
            let left = f32::from(bounds.left()) + 8.;
            let width = (f32::from(bounds.size.width) - 16.).max(1.);
            let slider = Slider { parameter, linked, left, width, value };
            let center = point(px(slider.thumb()), bounds.center().y);
            let line = Bounds::new(point(px(left), center.y - px(1.5)), size(px(width), px(3.)));
            window.paint_quad(fill(line, palette.white(0.16)).corner_radii(px(1.5)));
            let active = Bounds::new(line.origin, size(center.x - line.left(), line.size.height));
            window.paint_quad(fill(active, palette.accent_soft).corner_radii(px(1.5)));
            let thumb = Bounds::centered_at(center, size(px(16.), px(16.)));
            window.paint_quad(
                fill(thumb, palette.accent_soft)
                    .corner_radii(px(8.))
                    .border_widths(px(2.))
                    .border_color(palette.ground),
            );
            input.slider(hitbox, slider, window);
        },
    )
    .h(px(26.))
    .min_w(px(70.))
    .flex_1()
}

fn panel(height: f32, palette: Palette) -> gpui::Div {
    div()
        .relative()
        .flex_none()
        .w_full()
        .h(px(height))
        .rounded(px(radius::COVER))
        .bg(gpui::linear_gradient(
            180.,
            gpui::linear_color_stop(gpui::rgb(0x121216), 0.),
            gpui::linear_color_stop(honeyamp_ui::tint::mix(gpui::rgb(0x101014), palette.accent, 0.036), 1.),
        ))
        .border_1()
        .border_color(palette.white(0.05))
        .overflow_hidden()
}

pub(super) fn equalizer(
    view: &SoundWindow,
    selected: usize,
    curve: f32,
    window: &mut Window,
    cx: &mut Context<SoundWindow>,
) -> impl IntoElement + use<> {
    let palette = palette(window, cx);
    let settings = &view.settings;
    let rate = view.rate;
    let active = settings.eq_enabled && !view.comparing;
    let grab = view.adjusting && matches!(view.focus, Some(super::pages::Control::Band(_)));
    let parametric = settings.mode == EqMode::Parametric;
    let bands = std::cell::RefCell::new(settings.eq().bands.clone());
    let target = settings.eq().bands.get(selected).copied();
    let editing = parametric
        && view.adjusting
        && view.digits.is_empty()
        && matches!(
            view.focus,
            Some(
                super::pages::Control::Band(_)
                    | super::pages::Control::Field(Parameter::Frequency | Parameter::Gain | Parameter::Q)
            )
        );
    let input = Input::new(if parametric { "parametric-graph" } else { "graphic-graph" }, window, cx);
    // GPUI forwards notifications on keyed state to the whole window.
    // The animation needs its own signal for the frames between edits.
    let response = window.use_keyed_state("eq-response", cx, |_, cx| (Response::default(), cx.new(|_| ())));
    let direct = editing || input.dragging();
    let glide = editing && !input.dragging() && !Clock::global(cx).reduce_motion();
    let signal = (glide && window.animation_paint_enabled()).then(|| response.read(cx).1.clone());
    let [height, dry, grabbed] = follow("eq-plot-size", [curve, f32::from(!active), f32::from(grab)], window, cx);
    let opacity = 1. - 0.42 * dry;
    let graph = canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |bounds, hitbox, window, cx| {
            let style = window.text_style();
            input.graph(hitbox, signal, window, cx, move |window, cx| {
                let mut bands = bands.borrow_mut();
                // Each tick interpolates towards the actual value, never the
                // previous drawing of the handle.
                if let Some(target) = target {
                    bands[selected] = target;
                }
                let curves = response.update(cx, |(response, _), cx| {
                    let clock = Clock::global(cx);
                    let now = clock.now();
                    let moving = response.glide(&mut bands, glide.then_some(selected), now);
                    let mut curves = response.frame(&bands, parametric, rate, direct, clock, now);
                    curves.selected_target = target;
                    if moving || response.moving(now) {
                        debug::animate(window, cx, "equalizer response");
                    }
                    curves
                });
                let mut chart = Chart::new(bounds, palette, &style, window, cx);
                let handles = chart.equalizer(&curves, &bands, selected, parametric, rate, grabbed);
                let surface = Surface::Graph { width: chart.width, height: chart.height, parametric };
                (handles, surface)
            });
        },
    );
    panel(height, palette).child(div().size_full().opacity(opacity).child(graph.size_full())).when(dry > 0., |panel| {
        panel.child(
            div()
                .absolute()
                .right(px(9.))
                .top(px(4.))
                .text_size(px(text::TINY.size))
                .line_height(px(17.))
                .text_color(palette.text_2)
                .bg(palette.overlay)
                .rounded(px(5.))
                .px(px(6.))
                .opacity(dry)
                .child(tr("sound-bypassed")),
        )
    })
}

pub(super) fn band_scroll(
    id: &'static str,
    selected: usize,
    count: usize,
    window: &mut Window,
    cx: &mut Context<SoundWindow>,
) -> ScrollHandle {
    let state = window.use_keyed_state(id, cx, |_, _| (ScrollHandle::new(), None));
    let shown = (selected, count, window.viewport_size().width);
    state.update(cx, |(handle, previous), _| {
        if previous.replace(shown) != Some(shown) {
            handle.scroll_to_item(selected);
        }
        handle.clone()
    })
}

pub(super) fn graphic(
    settings: &SoundSettings,
    selected: usize,
    focused: Option<&super::scroll::PageScroll>,
    window: &mut Window,
    cx: &mut Context<SoundWindow>,
) -> impl IntoElement + use<> {
    let palette = palette(window, cx);
    let bands = &settings.graphic.bands;
    let scroll = band_scroll("graphic-scroll", selected, bands.len(), window, cx);
    if let Some(focus) = focused {
        focus.follow_band(&scroll, selected);
    }
    let input = Input::new("eq-strip-drag", window, cx);
    let [opacity] = follow("graphic-opacity", [if settings.eq_enabled { 1. } else { 0.65 }], window, cx);
    let mut strip = div()
        .id("graphic-faders")
        .flex()
        .gap(px(3.))
        .w_full()
        .min_h(px(64.))
        .flex_1()
        .track_scroll(&scroll)
        .overflow_x_scroll()
        .when(super::scroll::short_window(window), |d| d.restrict_scroll_to_axis())
        .opacity(opacity)
        .font_features(tabular())
        .text_size(px(text::TINY.size))
        .line_height(px(16.))
        .text_color(palette.text_2);
    for (index, &band) in bands.iter().enumerate() {
        let hot = selected == index;
        let controls = input.clone();
        let rail = canvas(
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |bounds, hitbox, window, _| {
                let center = f32::from(bounds.center().x);
                let top = f32::from(bounds.top()) + 6.;
                let height = (f32::from(bounds.size.height) - 12.).max(1.);
                let zero = top + height / 2.;
                let y = zero - band.gain_db * height / 24.;
                let mut bar = |top, width: f32, height, color| {
                    let rect = Bounds::new(point(px(center - width / 2.), px(top)), size(px(width), px(height)));
                    window.paint_quad(fill(rect, color).corner_radii(px(4.5)));
                };
                bar(top, 4., height, palette.white(0.13));
                bar(zero, 22., 1., palette.white(0.18));
                if y != zero {
                    bar(zero.min(y), 4., (y - zero).abs(), palette.accent);
                }
                bar(y - 3.5, 18., 10., palette.black(0.3));
                bar(y - 4.5, 17., 9., if hot { palette.accent } else { palette.accent_soft });
                let handle = Handle { index, band, center: point(px(center), px(y)) };
                window.set_cursor_style(CursorStyle::ResizeUpDown, &hitbox);
                window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble
                        && event.button == MouseButton::Left
                        && bounds.contains(&event.position)
                        && hitbox.is_hovered_at(event.position, window)
                    {
                        controls.press(handle, Surface::Fader { top, height }, event, cx);
                    }
                });
            },
        )
        .w_full()
        .flex_1();
        strip = strip.child(
            div()
                .id(("graphic-fader", index))
                .flex()
                .flex_col()
                .items_center()
                .flex_1()
                .min_w(px(41.))
                .h_full()
                .py(px(4.))
                .rounded(px(7.))
                .border(px(1.5))
                .border_color(palette.accent_wash(if hot { 0.35 } else { 0. }))
                .when_some(focused.filter(|_| hot), |d, focus| d.child(focus.cursor.marker()).child(focus.marker(true)))
                .bg(palette.white(if hot { 0.045 } else { 0. }))
                .hover(move |d| d.bg(palette.white(0.065)))
                .when(!band.enabled, |d| d.opacity(0.52))
                .on_click(
                    cx.listener(move |view, _, _, cx| {
                        view.plot_edit(super::pages::Control::Band(index), &[], true, cx)
                    }),
                )
                .child(
                    div()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(palette.accent_soft)
                        .child(db_label(band.gain_db)),
                )
                .child(rail)
                .child(hz_label(band.frequency_hz)),
        );
    }
    strip.child(canvas(|_, _, _| (), move |_, _, window, _| input.track(window)).absolute().inset_0())
}

pub(super) fn dynamics(
    view: &SoundWindow,
    window: &mut Window,
    cx: &mut Context<SoundWindow>,
) -> impl IntoElement + use<> {
    let palette = palette(window, cx);
    let mut comp = view.settings.compressor;
    comp.enabled &= !view.comparing;
    let [threshold_db, ratio, makeup_db, enabled] = follow(
        "compressor-curve",
        [comp.threshold_db, comp.ratio, comp.makeup_db, if comp.enabled { 1. } else { 0. }],
        window,
        cx,
    );
    let compressor = Compressor { threshold_db, ratio, makeup_db, ..comp };
    let fields = if super::view::page_width(window) < 590. { 132. } else { 62. };
    let height = (super::view::page_height(window) - 34. - 3. * 17. - fields - 32.).max(144.);
    panel(height, palette).opacity(0.65 + 0.35 * enabled).child(
        canvas(
            |_, _, _| (),
            move |bounds, _, window, cx| {
                Chart::new(bounds, palette, &window.text_style(), window, cx).dynamics(compressor, enabled)
            },
        )
        .size_full(),
    )
}
