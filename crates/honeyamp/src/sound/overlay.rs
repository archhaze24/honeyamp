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
    motion::{Clock, Spring, Time},
    theme::{Frame, radius, text},
    tint::mix,
};

const HEIGHT: f32 = 40.;
const GAP: f32 = 7.;
const PITCH: f32 = HEIGHT + GAP;

pub(super) struct ChoiceCursor {
    pub index: usize,
    top: Spring,
}

impl ChoiceCursor {
    pub fn new(index: usize) -> Self {
        Self { index, top: Spring::rest(index as f32 * PITCH) }
    }

    pub fn step(&mut self, count: usize, back: bool, held: bool, clock: &Clock, now: Time) {
        let next = (self.index + if back { count - 1 } else { 1 }) % count;
        // Crossing either end takes one step, without lighting up every row in between.
        if self.index.abs_diff(next) > 1 {
            let span = count as f32 * PITCH;
            self.top.shift(if back { span } else { -span });
        }
        self.index = next;
        let target = next as f32 * PITCH;
        let fast = held || !self.top.settled(now);
        let y = self.top.value(now);
        if (target - y) * self.top.velocity(now) < 0. {
            self.top.snap(y);
        }
        clock.spring_to_at(now, &mut self.top, target, if fast { 120. } else { 60. });
    }

    fn sample(&mut self, now: Time, clock: &Clock) -> (f32, bool) {
        if clock.reduce_motion() {
            self.top.snap(self.top.target());
        }
        let moving = self.top.settle(now);
        (self.top.value(now) / PITCH, moving)
    }
}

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

    fn choices(&mut self, window: &mut Window, cx: &mut Context<Self>) -> (f32, Div) {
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
        let height = if size.height < px(458.) { 34. } else { HEIGHT };
        let header = row(6.)
            .w_full()
            .flex_none()
            .mb(px(8.))
            .child(div().flex_1().text_size(px(text::TITLE.size)).font_weight(FontWeight::SEMIBOLD).child(title));
        let mut panel = column(GAP).w_full().child(header);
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
        let clock = Clock::global(cx);
        let (position, moving) = self.choice_cursor.sample(clock.now(), clock);
        if moving {
            honeyamp_ui::debug::animate(window, cx, "sound choices");
        }
        let count = options.len() as f32;
        let position = position.rem_euclid(count);
        let cursor = |row: f32| {
            div()
                .absolute()
                .top(px(row * (height + GAP)))
                .left_0()
                .w_full()
                .h(px(height))
                .rounded(px(radius::ROW))
                .border_1()
                .border_color(p.accent)
                .bg(p.accent_wash(0.17))
                .flex()
                .items_center()
                .justify_end()
                .pr(px(12.))
                .child(Kbd::icon(Icon::Enter))
        };
        // The highlight and Enter travel together behind the fixed click targets.
        let mut list = column(GAP)
            .relative()
            .w_full()
            .flex_none()
            .overflow_hidden()
            .child(cursor(position))
            .when(position > count - 1., |d| d.child(cursor(position - count)));
        for (index, title) in options.into_iter().enumerate() {
            let distance = (position - index as f32).abs();
            let distance = distance.min(count - distance).clamp(0., 1.);
            let button = button_surface(("sound-choice", index), p.white(0.045 * distance), p.white(0.12), window, cx)
                .h(px(height))
                .px(px(12.))
                .flex_none()
                .rounded(px(radius::ROW))
                .border_1()
                .border_color(p.white(0.02))
                .text_color(mix(p.accent_soft, p.text, distance))
                .flex()
                .items_center()
                .justify_between()
                .child(div().flex_1().min_w_0().pr(px(36.)).truncate().child(title))
                .when(matches!(modal, Modal::Preview(_) | Modal::Delete(_)) && index == 1, |d| {
                    let opacity = (2. * distance - 1.).max(0.);
                    d.child(div().opacity(opacity).child(Kbd::new("esc")))
                })
                .on_click(cx.listener(move |v, _, window, cx| v.choose(index, window, cx)));
            list = list.child(button);
        }
        (410., panel.child(list))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_cursor_keeps_up_through_wraps_and_reversals() {
        let clock = Clock::new();
        let count = Modal::Kind.count();
        for interval in [0.016, 0.033] {
            let mut cursor = ChoiceCursor::new(0);
            let mut now = Time::default();
            cursor.step(count, false, false, &clock, now);
            let (y, moving) = cursor.sample(now.after(0.025), &clock);
            assert!(moving && (0.1..0.9).contains(&y));
            now = now.after(0.4);
            assert_eq!(cursor.sample(now, &clock), (1., false));
            for back in [false, true] {
                for _ in 0..2 * count {
                    let before = cursor.sample(now, &clock).0;
                    cursor.step(count, back, true, &clock, now);
                    let start = cursor.sample(now, &clock).0;
                    let shift = (start - before).abs();
                    assert!(shift < 0.001 || (shift - count as f32).abs() < 0.001);
                    now = now.after(interval);
                    let (y, _) = cursor.sample(now, &clock);
                    assert!((y - cursor.index as f32).abs() < 0.6);
                }
            }
            assert_eq!(cursor.sample(now.after(0.2), &clock), (1., false));
        }
    }

    #[test]
    fn confirm_starts_on_cancel_and_reduced_motion_stops_in_flight() {
        let mut clock = Clock::new();
        let now = Time::default();
        let mut cursor = ChoiceCursor::new(1);
        assert_eq!(cursor.sample(now, &clock), (1., false));
        cursor.step(2, false, false, &clock, now);
        assert_eq!(cursor.index, 0);
        let (y, moving) = cursor.sample(now.after(0.02), &clock);
        assert!(moving && (0.1..0.9).contains(&y));
        clock.set_reduce_motion(true);
        assert_eq!(cursor.sample(now.after(0.02), &clock), (0., false));
        cursor.step(2, true, true, &clock, now.after(0.03));
        assert_eq!(cursor.sample(now.after(0.03), &clock), (1., false));
    }
}
