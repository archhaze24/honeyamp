use super::{
    Sound, SoundWindow, pages, plot,
    presets::Data,
    view::{Modal, column, row},
};
use crate::preferences;
use gpui::{Context, Div, FontWeight, MouseButton, Window, div, prelude::*, px, rgb};
use honeyamp_core::command::sound::FILTERS;
use honeyamp_i18n::tr;
use honeyamp_ui::{
    controls::{Kbd, button_surface, palette},
    icon::Icon,
    motion::Clock,
    theme::{Frame, radius, text},
};

impl Modal {
    pub fn count(&self) -> usize {
        match self {
            Self::Kind => FILTERS.len(),
            _ => 2,
        }
    }
}

impl SoundWindow {
    pub fn overlay(&mut self, frame: &Frame, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let p = frame.palette;
        let size = super::view::sheet_size(window);
        let shade = self.backdrop.value(frame.now);
        let amount = self.sheet.value(frame.now);
        let nested = self.confirming_delete();
        let lift = if Clock::global(cx).reduce_motion() { 0. } else { 7. };
        let card = |width: f32, body: Div, opacity: f32| {
            div()
                .w(px(width).min(size.width))
                .max_h(size.height)
                .rounded(px(18.))
                .bg(rgb(preferences::DIALOG))
                .border_1()
                .border_color(p.white(0.11))
                .shadow_lg()
                .p(px(17.))
                .relative()
                .top(px(lift * (1. - opacity)))
                .child(body)
                .occlude()
                .opacity(opacity)
        };
        let center = || div().absolute().inset_0().flex().items_center().justify_center();
        let (width, body) = self.content(window, cx);
        let outside = |opacity| {
            div().absolute().inset_0().bg(p.black(opacity)).on_mouse_down(
                MouseButton::Left,
                cx.listener(|v, _, window, cx| {
                    cx.stop_propagation();
                    v.close_sheet(window, cx);
                }),
            )
        };
        let mut panel =
            card(width, body, if nested { shade } else { amount }).when_some(self.message.clone(), |d, message| {
                d.child(
                    div()
                        .pt(px(9.))
                        .text_size(px(12.))
                        .text_color(p.accent_soft)
                        .when(self.browser.is_some(), |d| d.truncate())
                        .child(message),
                )
            });
        if nested {
            panel = panel.child(outside(0.52 * amount).rounded(px(17.)).occlude());
        }
        let mut stack = center().occlude().child(outside(0.58 * shade).rounded(px(radius::CARD - 1.))).child(panel);
        if nested {
            // Shade only the list. The rest of the window stays at the same brightness.
            let (width, choices) = self.choices(window, cx);
            stack = stack.child(center().child(card(width, choices, amount)));
        }
        stack.when(self.dismissing, |d| d.child(div().absolute().inset_0().occlude()))
    }

    fn content(&mut self, window: &mut Window, cx: &mut Context<Self>) -> (f32, Div) {
        if let Some(editor) = &self.editor {
            return (416., editor.render(window, cx));
        }
        if let Some(browser) = &mut self.browser {
            let sound = cx.global::<Sound>();
            let library = sound.session.library.clone();
            let models = sound.catalogue.models.clone();
            let loading = sound.catalogue.loading;
            let error = sound.catalogue.error.clone();
            let device = sound.signal.name().to_owned();
            let current = super::selected(cx).unwrap_or_default();
            let data = Data { library: &library, models: &models, loading, device: &device, current: &current };
            let reserved = if error.is_some() { 27. } else { 0. } + if self.message.is_some() { 28. } else { 0. };
            let list = browser.render(&data, reserved, window, cx);
            return (504., column(8.).child(list).when_some(error, |d, msg| d.child(div().truncate().child(msg))));
        }
        self.choices(window, cx)
    }

    fn choices(&self, window: &mut Window, cx: &mut Context<Self>) -> (f32, Div) {
        let p = palette(window, cx);
        let Some(modal) = self.modal.as_ref() else { return (0., div()) };
        let (title, options) = match modal {
            Modal::Save => (tr("sound-save"), vec![tr("sound-eq-only"), tr("sound-chain")]),
            Modal::Export => (tr("sound-export"), vec![tr("sound-eq-only"), tr("sound-chain")]),
            Modal::Delete(_) => (tr("sound-confirm-delete"), vec![tr("sound-delete"), tr("ui-cancel")]),
            Modal::Kind => (tr("sound-filter"), FILTERS.iter().map(|(kind, _)| pages::kind(*kind)).collect()),
            Modal::Preview(_) => (tr("sound-preview"), vec![tr("sound-apply"), tr("ui-cancel")]),
        };
        let size = super::view::sheet_size(window);
        let short = size.height < px(458.);
        let header = row(6.)
            .w_full()
            .flex_none()
            .mb(px(8.))
            .child(div().flex_1().text_size(px(text::TITLE.size)).font_weight(FontWeight::SEMIBOLD).child(title));
        let mut panel = column(7.).w_full().child(header);
        match modal {
            Modal::Delete(name) => panel = panel.child(div().truncate().text_color(p.text_2).child(name.clone())),
            Modal::Preview(preset) => {
                let line = format!(
                    "{} · {} · {} {} dB",
                    if preset.chain.is_some() { tr("sound-chain") } else { tr("sound-eq-only") },
                    super::pages::band_count(preset.eq.bands.len()),
                    tr("sound-preamp"),
                    preset.eq.preamp_db
                );
                panel = panel.child(plot::large_preview(&preset.eq.bands, self.rate, p)).child(
                    row(12.).child(
                        column(3.)
                            .min_w_0()
                            .child(div().truncate().child(preset.name.clone()))
                            .child(div().text_color(p.text_2).child(line)),
                    ),
                );
            }
            _ => {}
        }
        for (index, title) in options.into_iter().enumerate() {
            let active = self.index == index;
            let button = button_surface(
                ("sound-choice", index),
                if active { p.accent_wash(0.17) } else { p.white(0.045) },
                p.white(0.12),
                window,
                cx,
            )
            .px(px(12.))
            .py(px(if short { 6. } else { 9. }))
            .flex_none()
            .rounded(px(radius::ROW))
            .cursor_pointer()
            .border_1()
            .border_color(p.white(0.02))
            .when(active, |d| d.child(self.choice_cursor.marker()))
            .text_color(if active { p.accent_soft } else { p.text })
            .flex()
            .items_center()
            .justify_between()
            .child(title)
            .when(active, |d| d.child(Kbd::icon(Icon::Enter)))
            .when(!active && matches!(modal, Modal::Preview(_) | Modal::Delete(_)) && index == 1, |d| {
                d.child(Kbd::new("esc"))
            })
            .on_click(cx.listener(move |v, _, window, cx| v.choose(index, window, cx)));
            panel = panel.child(button);
        }
        (410., panel.child(self.choice_cursor.overlay(self.index, radius::ROW, 1., p.accent)))
    }
}
