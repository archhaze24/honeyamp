use gpui::{
    AnyElement, AnyView, App, Div, FontWeight, Rgba, SharedString, StyleRefinement, Window, div, prelude::*, px,
};

use super::InstrumentalStyle;
use crate::{sized::LiveSlot, spectrum};

/// The shell draws the lyrics or the illustration beside the cached cover and
/// track details. During a crossfade the panel draws the lyrics under the note.
#[derive(Clone, Default)]
pub struct PanelOverlay(LiveSlot<PanelItem>);

#[derive(Clone, Copy)]
enum PanelItem {
    Words,
    Illustration(InstrumentalStyle, f32),
}

impl PanelOverlay {
    pub(crate) fn clear(&self) {
        self.0.clear();
    }

    pub(crate) fn words(&self) -> AnyElement {
        self.0.focusable_placeholder(PanelItem::Words).size_full().into_any_element()
    }

    /// Mount beside the panel, preserving the position and clip of its placeholder.
    pub fn draw(self, words: AnyView) -> impl Fn() -> AnyElement {
        move || {
            let words = words.clone();
            self.0.overlay(move |item, _, _| match item {
                PanelItem::Words => words.cached(StyleRefinement::default().size_full()).into_any_element(),
                PanelItem::Illustration(style, opacity) => div()
                    .id("now-playing-illustration")
                    .size_full()
                    .opacity(opacity)
                    .child(Mark(style))
                    .into_any_element(),
            })
        }
    }
}

pub(crate) fn panel(
    label: SharedString,
    color: Rgba,
    style: Option<InstrumentalStyle>,
    overlay: Option<&PanelOverlay>,
    opacity: f32,
) -> Div {
    div()
        .absolute()
        .inset_0()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .px(px(12.0))
        .gap(px(6.0))
        .text_center()
        .text_color(color)
        .text_size(px(16.0))
        .line_height(px(20.0))
        .font_weight(FontWeight::SEMIBOLD)
        .children(style.map(|style| {
            div()
                .w(px(if style == InstrumentalStyle::Pulse { 108.0 } else { 120.0 }))
                .h(px(if style == InstrumentalStyle::Pulse { 50.0 } else { 54.0 }))
                .min_h_0()
                .child(match overlay {
                    Some(overlay) => {
                        overlay.0.placeholder(PanelItem::Illustration(style, opacity)).size_full().into_any_element()
                    }
                    None => Mark(style).into_any_element(),
                })
        }))
        .child(label)
}

pub(crate) fn inline(label: SharedString, color: Rgba, style: Option<InstrumentalStyle>) -> Div {
    div()
        .flex()
        .items_center()
        .justify_center()
        .pt(px(6.0))
        .gap(px(7.0))
        .text_center()
        .text_color(color)
        .text_size(px(13.0))
        .line_height(px(16.0))
        .font_weight(FontWeight::SEMIBOLD)
        .children(style.map(|style| div().w(px(48.0)).h(px(22.0)).flex_none().child(Mark(style))))
        .child(label)
}

#[derive(IntoElement)]
struct Mark(InstrumentalStyle);

impl RenderOnce for Mark {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        match self.0 {
            InstrumentalStyle::Pulse => window
                .use_keyed_state("instrumental-pulse", cx, |_, cx| {
                    spectrum::observe(cx);
                    super::pulse::Pulse::default()
                })
                .into_any_element(),
            InstrumentalStyle::Strings => window
                .use_keyed_state("instrumental-strings", cx, |_, cx| {
                    spectrum::observe(cx);
                    super::strings::Strings::default()
                })
                .into_any_element(),
        }
    }
}

// A keyed state notifies the view that created it. Keep meter ticks
// separate so that changing the illustration doesn't rebuild the shell.
pub(super) fn illustration<V: 'static, T: 'static>(
    meter: &mut V,
    window: &mut Window,
    cx: &mut gpui::Context<V>,
    signal: fn(&mut V) -> &mut Option<gpui::Entity<()>>,
    sample: fn(&mut V, &mut Window, &mut App) -> T,
    paint: fn(&mut Window, gpui::Bounds<gpui::Pixels>, T),
) -> impl IntoElement + use<V, T> {
    let signal = window.animation_paint_enabled().then(|| signal(meter).get_or_insert_with(|| cx.new(|_| ())).clone());
    let initial = if let Some(tick) = &signal {
        window.with_animation_signal(tick, |window| sample(meter, window, cx))
    } else {
        sample(meter, window, cx)
    };
    let view = cx.entity();
    gpui::canvas(
        |_, _, _| (),
        move |bounds, _, window, cx| {
            window.paint_animation_for(
                signal.as_ref(),
                cx,
                |window, _| paint(window, bounds, initial),
                move |window, cx| {
                    let current = view.update(cx, |meter, cx| sample(meter, window, cx));
                    paint(window, bounds, current);
                },
            );
        },
    )
    .size_full()
}

pub(super) fn levels(
    window: &Window,
    cx: &App,
    what: &'static str,
    tick: &crate::power::PlayingTick,
) -> Option<spectrum::Levels> {
    let pace = spectrum::Pace::Visual;
    // Other views can repaint the window faster than the requested visual rate.
    // At native refresh, a second timer would drop frames on small timing jitter.
    let native = window.refresh_interval(cx).is_some_and(|period| {
        crate::power::rate(window, cx, pace).is_none_or(|fps| period.as_secs_f64() * f64::from(fps) >= 0.99)
    });
    let due = native || tick.due_at(window, cx, pace);
    spectrum::paced_levels(window, cx, what, pace, due)
}
