//! A card that asks before something big starts: what it will do and cost, with Return
//! to go ahead and Esc to leave it.
//!
//! It floats where the toast does, in the same glass, a little wider: a title, a few
//! lines of facts, and two buttons that name their keys. The window routes input
//! and drives the transition with [`ConfirmCard::shown`].
//! While the facts are still being worked out, the card says so and the button that
//! goes ahead waits. Each line of facts is one line, cut with an ellipsis when it does
//! not fit, so that the card keeps its height when the facts arrive; they fade in
//! ([`ConfirmCard::facts_shown`]).

use std::rc::Rc;

use gpui::{App, FontWeight, IntoElement, SharedString, Window, div, prelude::*, px};
use honeyamp_i18n::tr;

use crate::{
    controls::{Kbd, button_surface, palette},
    icon::Icon,
    motion::Clock,
    theme::{self, text},
};

/// What a button of the card does.
pub type CardAction = Rc<dyn Fn(&mut Window, &mut App)>;

/// The card.
#[derive(IntoElement)]
pub struct ConfirmCard {
    title: SharedString,
    lines: Vec<(SharedString, bool)>,
    body: Option<gpui::AnyElement>,
    confirm: SharedString,
    ready: bool,
    shown: f32,
    facts_shown: f32,
    on_confirm: Option<CardAction>,
    on_cancel: Option<CardAction>,
}

impl ConfirmCard {
    /// A card titled `title` whose button that goes ahead says `confirm` (`Start`).
    pub fn new(title: impl Into<SharedString>, confirm: impl Into<SharedString>) -> Self {
        Self {
            title: title.into(),
            lines: Vec::new(),
            body: None,
            confirm: confirm.into(),
            ready: true,
            shown: 1.0,
            facts_shown: 1.0,
            on_confirm: None,
            on_cancel: None,
        }
    }

    /// A line of facts under the title. An empty line keeps its room.
    pub fn line(mut self, line: impl Into<SharedString>) -> Self {
        self.lines.push((line.into(), false));
        self
    }

    /// A quieter line of facts: a note, in the dimmer colour.
    pub fn note(mut self, line: impl Into<SharedString>) -> Self {
        self.lines.push((line.into(), true));
        self
    }

    /// Replaces the fixed lines with interactive or scrollable content.
    pub fn body(mut self, content: impl IntoElement) -> Self {
        self.body = Some(content.into_any_element());
        self
    }

    /// How far the lines of facts have appeared, from 0 to 1: they fade in when they
    /// arrive after the card. Notes do not fade.
    pub fn facts_shown(mut self, shown: f32) -> Self {
        self.facts_shown = shown;
        self
    }

    /// Whether the card can be confirmed yet: while it is not, the button that goes
    /// ahead is dim and takes no clicks.
    pub fn ready(mut self, ready: bool) -> Self {
        self.ready = ready;
        self
    }

    /// How far the card has appeared, from 0 to 1.
    pub fn shown(mut self, shown: f32) -> Self {
        self.shown = shown;
        self
    }

    /// What a click on the button that goes ahead does (Return is the owner's).
    pub fn on_confirm(mut self, action: CardAction) -> Self {
        self.on_confirm = Some(action);
        self
    }

    /// What a click on the button that leaves does (Esc is the owner's).
    pub fn on_cancel(mut self, action: CardAction) -> Self {
        self.on_cancel = Some(action);
        self
    }
}

impl RenderOnce for ConfirmCard {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let palette = palette(window, cx);
        let opacity = self.shown.clamp(0.0, 1.0);
        // It rises a few pixels into place, as the toast does, unless motion is reduced.
        let lift = if Clock::global(cx).reduce_motion() { 0.0 } else { (1.0 - opacity) * 8.0 };
        let hover = palette.white(0.14);
        let mut button =
            |id: &'static str, label: SharedString, key: Kbd, enabled: bool, action: Option<CardAction>| {
                let rest = palette.white(0.07);
                let mut button = if enabled && action.is_some() {
                    button_surface(id, rest, hover, window, cx)
                } else {
                    div().id(id).bg(rest)
                }
                .h(px(28.0))
                .px(px(10.0))
                .flex()
                .items_center()
                .gap(px(7.0))
                .rounded(px(8.0))
                .text_color(if enabled { palette.text } else { palette.text_3 })
                .font_weight(FontWeight::SEMIBOLD)
                .child(label)
                .child(key);
                if enabled && let Some(action) = action {
                    button = button.on_click(move |_, window, cx| action(window, cx));
                }
                button
            };
        let mut facts = div().flex().flex_col().gap(px(2.0)).text_color(palette.text_2);
        let facts_shown = self.facts_shown.clamp(0.0, 1.0);
        for (index, (line, quiet)) in self.lines.into_iter().enumerate() {
            // A line without text keeps its height; a note stays as it is while the facts
            // arrive.
            let line = if line.is_empty() { SharedString::from("\u{a0}") } else { line };
            let row = div().h(px(text::SMALL.line + 2.0)).w_full().child(crate::marquee::marquee_when(
                ("confirmation-line", index),
                line,
                true,
            ));
            facts = facts.child(if quiet { row.text_color(palette.text_3) } else { row.opacity(facts_shown) });
        }
        let fade = crate::fades::CardFade::new(opacity);
        let content = div()
            .opacity(fade.content)
            .flex()
            .flex_col()
            .gap(px(10.0))
            .child(
                div()
                    .text_size(px(text::BODY.size))
                    .line_height(px(text::BODY.line))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(palette.text)
                    .child(crate::fades::LiveLabel::new("confirmation-title", self.title)),
            )
            .child(self.body.unwrap_or_else(|| facts.into_any_element()))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .justify_end()
                    .gap(px(8.0))
                    .child(button("confirm-cancel", tr("ui-cancel").into(), Kbd::new("esc"), true, self.on_cancel))
                    .child(button("confirm-go", self.confirm, Kbd::icon(Icon::Enter), self.ready, self.on_confirm)),
            );
        div().relative().top(px(lift)).opacity(fade.surface).child(
            div()
                .w(px(540.0))
                .max_w_full()
                .px(px(18.0))
                .pt(px(14.0))
                .pb(px(12.0))
                .rounded(px(18.0))
                .occlude()
                .text_color(palette.text)
                .bg(gpui::Rgba { a: 0.96, ..palette.overlay })
                .border_1()
                .border_color(palette.white(0.14))
                .shadow(theme::drop_shadow(14.0, 30.0, -10.0, 0.7))
                .text_size(px(text::SMALL.size))
                .line_height(px(text::SMALL.line + 2.0))
                .child(content),
        )
    }
}
