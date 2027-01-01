//! Only the login worker can show a user code. The private polling code stays in core.
use super::{Directory, Running};
use crate::main_window::PopupMotion;
use gpui::{prelude::*, *};
use honeyamp_core::keys::Key;
use honeyamp_i18n::tr;
use honeyamp_ui::motion::{Clock, Motion, Time, Tween};

pub(super) struct Code {
    value: String,
    plugin: String,
    copied: bool,
    url: String,
    focus: Choice,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Choice {
    Copy,
    Open,
    Cancel,
}

impl Code {
    pub(super) fn new(value: String, plugin: String, url: String) -> Self {
        Self { value, plugin, url, copied: false, focus: Choice::Copy }
    }

    fn advance(&mut self, forward: bool) {
        use Choice::*;
        self.focus = match (self.focus, forward) {
            (Copy, true) | (Cancel, false) => Open,
            (Open, true) | (Copy, false) => Cancel,
            (Cancel, true) | (Open, false) => Copy,
        };
    }

    fn copied(&mut self) {
        self.copied = true;
        self.focus = Choice::Open;
    }
}

fn active(cx: &App) -> Option<(&Running, &Code)> {
    cx.try_global::<Directory>()?
        .background
        .running
        .values()
        .filter(|run| !run.stop.cancelled())
        .filter_map(|run| Some((run, run.device.as_ref()?)))
        .max_by_key(|(run, _)| run.chip)
}

fn act(chip: u64, choice: Choice, cx: &mut App) {
    let Some(run) = cx
        .default_global::<Directory>()
        .background
        .running
        .values_mut()
        .find(|r| r.chip == chip && !r.stop.cancelled())
    else {
        return;
    };
    let Some(code) = &mut run.device else { return };
    if choice == Choice::Cancel {
        run.stop.cancel();
        run.device = None;
    } else if choice == Choice::Open {
        let url = code.url.clone();
        if url.starts_with("https://") {
            cx.open_url(&url);
        }
    } else {
        code.copied();
        let text = code.value.clone();
        cx.write_to_clipboard(ClipboardItem::new_string(text));
    }
    cx.defer(super::refresh);
}

fn direction(key: Key, shift: bool) -> Option<bool> {
    match key {
        Key::Tab => Some(!shift),
        Key::Down | Key::Right | Key::Char('j' | 'l' | 'J' | 'L') => Some(true),
        Key::Up | Key::Left | Key::Char('k' | 'h' | 'K' | 'H') => Some(false),
        _ => None,
    }
}

// Intercept before the focused input. Leaving focus in place also restores it on expiry.
pub(crate) fn key(key: &Keystroke, window: &mut Window, cx: &mut App) -> bool {
    let Some((run, code)) = active(cx) else { return false };
    let chip = run.chip;
    let Some((stroke, alternate)) = crate::keyseq::read(key, crate::keyseq::layout(cx), false) else { return true };
    if crate::keyseq::modal_quit(&crate::app::state(cx).config.keymap, stroke, alternate) {
        use crate::dispatch::{self, Action, Origin};
        dispatch::post(Action::Command(honeyamp_core::command::Command::Quit), Origin::Keymap, cx);
        return true;
    }
    match stroke.key {
        Key::Escape => act(chip, Choice::Cancel, cx),
        Key::Enter => act(chip, code.focus, cx),
        Key::Space | Key::Char('c' | 'C') => act(chip, Choice::Copy, cx),
        other => {
            let Some(forward) = direction(other, key.modifiers.shift) else { return true };
            honeyamp_ui::keyboard_cursor::show(window, cx);
            if let Some(code) = cx
                .default_global::<Directory>()
                .background
                .running
                .values_mut()
                .find(|r| r.chip == chip)
                .and_then(|r| r.device.as_mut())
            {
                code.advance(forward);
                cx.defer(super::refresh);
            }
        }
    }
    true
}

#[derive(Default)]
pub(crate) struct Popup(Option<Card>);

// Keep only the display data for the exit fade. The worker and keyboard
// handler stop using the code as soon as the login ends.
struct Card {
    chip: u64,
    plugin: String,
    value: String,
    opacity: Tween,
    focus: Choice,
    motion: PopupMotion,
    controls: [Tween; 3],
}

impl Popup {
    fn update(&mut self, active: Option<(u64, &Code)>, clock: &Clock, now: Time) -> Option<&Card> {
        if let Some((chip, code)) = active {
            if self.0.as_ref().is_none_or(|card| card.chip != chip || card.value != code.value) {
                self.0 = Some(Card {
                    chip,
                    plugin: code.plugin.clone(),
                    value: code.value.clone(),
                    opacity: clock.tween_at(now, 0., 1., Motion::POPUP_SHOW),
                    focus: code.focus,
                    motion: PopupMotion::default(),
                    controls: [1., 0., 0.].map(Tween::fixed),
                });
            }
            let card = self.0.as_mut()?;
            card.focus = code.focus;
            if clock.reduce_motion() {
                card.opacity = Tween::fixed(1.);
            }
            let targets =
                [code.focus == Choice::Copy, code.focus == Choice::Open, code.copied && code.focus != Choice::Copy];
            for (control, target) in card.controls.iter_mut().zip(targets) {
                let target = f32::from(target);
                if clock.reduce_motion() {
                    *control = Tween::fixed(target);
                } else if control.target() != target {
                    *control = clock.tween_at(now, control.value(now), target, Motion::FADE);
                }
            }
        } else {
            let card = self.0.as_mut()?;
            if card.opacity.target() != 0. {
                card.opacity = clock.tween_at(now, card.opacity.value(now), 0., Motion::POPUP_HIDE);
            }
            if clock.reduce_motion() || card.opacity.done(now) {
                self.0 = None;
            }
        }
        self.0.as_ref()
    }

    pub(crate) fn overlay(&mut self, window: &mut Window, cx: &App) -> Option<Div> {
        let active = active(cx).map(|(run, code)| (run.chip, code));
        if active.is_none() && self.0.is_none() {
            return None;
        }
        let clock = Clock::global(cx);
        let now = clock.now();
        let card = self.update(active, clock, now)?;
        if !card.opacity.done(now) || card.controls.iter().any(|control| !control.done(now)) {
            honeyamp_ui::debug::animate(window, cx, "device sign-in");
        }
        card.motion.begin(window, cx);
        card.motion.opacity(card.opacity.value(now));
        Some(render(card, now))
    }
}

// Interpolating both colours would make the label disappear halfway through.
fn open_colors(amount: f32) -> (Rgba, Rgba) {
    use honeyamp_ui::tint::{contrast, mix};
    let fill = mix(rgb(0x393631), rgb(0xf4b84a), amount);
    let light = rgb(0xfaf8f5);
    let dark = rgb(0x211708);
    (fill, if contrast(fill, light) > contrast(fill, dark) { light } else { dark })
}

fn render(code: &Card, now: Time) -> Div {
    let chip = code.chip;
    let [copy_focus, open, copied] = code.controls.map(|control| control.value(now));
    let (fill, ink) = open_colors(open);
    // Show the shortcut that works now. Crossfading centred labels draws
    // two copies of the same words at different positions.
    let (hint, amount) = if code.focus == Choice::Copy {
        (format!("{} · Enter", tr("platform-copy")), copy_focus)
    } else if code.controls[2].target() == 1. {
        (tr("card-clipboard").to_owned(), copied)
    } else {
        (format!("{} · C", tr("platform-copy")), 1. - copy_focus)
    };
    let browser_focused = code.focus == Choice::Open;
    let copy = div()
        .id("device-copy")
        .w_full()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(12.))
        .cursor_pointer()
        .rounded(px(10.))
        .px(px(16.))
        .py(px(20.))
        .bg(rgb(0x393631))
        .hover(|el| el.bg(rgb(0x49453f)))
        .relative()
        .when(code.focus == Choice::Copy, |el| el.child(code.motion.marker_with_radius(px(10.))))
        .on_click(move |_, _, cx| act(chip, Choice::Copy, cx))
        .child(
            div()
                .text_size(px(if code.value.len() > 12 { 24. } else { 32. }))
                .line_height(px(40.))
                .whitespace_nowrap()
                .font_weight(FontWeight::BOLD)
                .child(code.value.clone()),
        )
        .child(div().w_full().opacity(0.7 + 0.3 * amount).child(hint));
    div()
        .absolute()
        .inset_0()
        .opacity(code.opacity.value(now))
        .p(px(16.))
        .occlude()
        .flex()
        .items_center()
        .justify_center()
        .bg(Rgba { a: 0.6, ..rgb(0) })
        .child(
            div()
                .w(px(480.))
                .max_w_full()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(20.))
                .p(px(28.))
                .rounded(px(16.))
                .bg(rgb(0x242321))
                .text_color(rgb(0xfaf8f5))
                .text_size(px(14.))
                .line_height(px(21.))
                .text_center()
                .child(
                    div()
                        .w_full()
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .child(div().w_full().truncate().child(code.plugin.clone()))
                        .child(
                            div()
                                .text_size(px(20.))
                                .line_height(px(26.))
                                .font_weight(FontWeight::BOLD)
                                .child(tr("plugins-device-code")),
                        ),
                )
                .child(copy)
                .child(
                    div()
                        .id("device-open")
                        .cursor_pointer()
                        .rounded(px(8.))
                        .px(px(18.))
                        .py(px(10.))
                        .bg(fill)
                        .text_color(ink)
                        .hover(|el| el.opacity(0.85))
                        .on_click(move |_, _, cx| act(chip, Choice::Open, cx))
                        .relative()
                        .when(browser_focused, |el| el.child(code.motion.marker_with_radius(px(8.))))
                        // Keep the button at its full width with or without the shortcut.
                        .child(
                            div()
                                .opacity(f32::from(browser_focused))
                                .child(format!("{} · Enter", tr("plugins-device-open"))),
                        )
                        .when(!browser_focused, |el| {
                            el.child(
                                div()
                                    .absolute()
                                    .inset_0()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(tr("plugins-device-open")),
                            )
                        }),
                )
                .child(
                    div()
                        .id("device-cancel")
                        .cursor_pointer()
                        .rounded(px(6.))
                        .p(px(8.))
                        .hover(|el| el.bg(rgb(0x393631)))
                        .relative()
                        .when(code.focus == Choice::Cancel, |el| el.child(code.motion.marker_with_radius(px(6.))))
                        .on_click(move |_, _, cx| act(chip, Choice::Cancel, cx))
                        .child(format!("{} · Esc", tr("ui-cancel"))),
                ),
        )
        .child(code.motion.overlay())
}

#[cfg(test)]
mod tests {
    use super::{Choice, Clock, Code, Popup, Time};

    #[test]
    fn browser_focus_keeps_the_label_legible_as_the_fill_turns_yellow() {
        assert_eq!(super::open_colors(0.).0, gpui::rgb(0x393631));
        assert_eq!(super::open_colors(1.).0, gpui::rgb(0xf4b84a));
        for step in 0..=100 {
            let (fill, ink) = super::open_colors(step as f32 / 100.);
            assert!(honeyamp_ui::tint::contrast(fill, ink) >= 4.);
        }
    }

    #[test]
    fn dismissal_reverses_the_opening_and_releases_the_card() {
        let clock = Clock::new();
        let mut popup = Popup::default();
        let code = Code::new(String::new(), String::new(), String::new());
        let now = Time(0.06);
        let opacity = popup.update(Some((1, &code)), &clock, Time(0.)).unwrap().opacity.value(now);
        assert!(opacity > 0. && opacity < 1.);
        let closing = popup.update(None, &clock, now).unwrap().opacity;
        assert_eq!(closing.value(now), opacity);
        assert!(popup.update(None, &clock, Time(1.)).is_none());
    }

    #[test]
    fn copy_focus_changes_immediately_and_reduced_motion_settles_the_controls() {
        let mut clock = Clock::new();
        let mut popup = Popup::default();
        let mut code = Code::new(String::new(), String::new(), String::new());
        popup.update(Some((1, &code)), &clock, Time(0.));
        code.copied();
        let now = Time(1.05);
        let card = popup.update(Some((1, &code)), &clock, Time(1.)).unwrap();
        let [copy, open, copied] = card.controls.map(|t| t.value(now));
        assert_eq!(code.focus, Choice::Open);
        assert_eq!(card.focus, Choice::Open);
        assert!(copy > 0. && open > 0. && open < 1.);
        assert_eq!(open, copied);
        clock.set_reduce_motion(true);
        let card = popup.update(Some((1, &code)), &clock, now).unwrap();
        assert_eq!(card.controls.map(|t| t.value(now)), [0., 1., 1.]);
        code.advance(true);
        let card = popup.update(Some((1, &code)), &clock, now).unwrap();
        assert_eq!(card.focus, Choice::Cancel);
        assert_eq!(card.controls.map(|t| t.value(now)), [0., 0., 1.]);
        assert!(popup.update(None, &clock, now).is_none());
    }

    #[test]
    fn login_navigation_uses_physical_keys_and_only_shift_tab_reverses() {
        use honeyamp_core::keys::{Key, KeyboardLayout};
        for (letter, forward) in [("о", true), ("д", true), ("л", false), ("р", false)] {
            let event =
                gpui::Keystroke { key: letter.into(), key_char: Some(letter.into()), modifiers: Default::default() };
            let (stroke, _) = crate::keyseq::read(&event, KeyboardLayout::RussianMac, false).unwrap();
            assert_eq!(super::direction(stroke.key, false), Some(forward));
        }
        assert_eq!(super::direction(Key::Tab, true), Some(false));
        assert_eq!(super::direction(Key::Down, true), Some(true));
        assert_eq!(super::direction(Key::Right, true), Some(true));
    }

    #[test]
    fn enter_copies_then_focuses_the_browser_and_allows_copying_again() {
        let mut code = Code::new(String::new(), String::new(), String::new());
        assert_eq!(code.focus, Choice::Copy);
        code.copied();
        assert_eq!(code.focus, Choice::Open);
        code.advance(true);
        assert_eq!(code.focus, Choice::Cancel);
        code.advance(true);
        assert_eq!(code.focus, Choice::Copy);
        code.advance(false);
        assert_eq!(code.focus, Choice::Cancel);
    }
}
