//! Keyboard edits are audible until accepted, cancelled or superseded by another source.
use super::{Sound, SoundWindow, dialogs::Editor, edit_session, keys::nudge, pages::Control, send};
use gpui::{Context, Window};
use honeyamp_core::{
    command::sound::Parameter,
    keys::{Key, KeyStroke},
    sound::EqMode,
};
use honeyamp_i18n::tr;

impl SoundWindow {
    pub(super) fn compare(&mut self, cx: &mut Context<Self>) {
        let session = &mut cx.global_mut::<Sound>().session;
        session.comparing = !session.comparing;
        send(cx);
        self.sync(cx);
        cx.notify();
    }

    pub(super) fn edit_count(&mut self, key: Key, window: &mut Window, cx: &mut Context<Self>) {
        if let Key::Char(c @ '0'..='9') = key {
            self.dismiss(window, cx);
            self.editor = Some(Editor::typed_count(c, window, cx));
            self.enter(cx);
        }
    }

    pub(super) fn begin_adjustment(&mut self, target: Control, cx: &mut Context<Self>) {
        self.focus = Some(target);
        cx.global_mut::<Sound>().session.begin();
        self.sync(cx);
        self.scroll.follow();
    }

    pub(super) fn finish_adjustment(&mut self, commit: bool, cx: &mut Context<Self>) {
        if !self.adjusting {
            return;
        }
        let Some(next) = cx.global_mut::<Sound>().session.take_preview() else {
            self.sync(cx);
            return;
        };
        self.message = None;
        if commit {
            let committed = edit_session(cx, |s| {
                s.edit(|draft| {
                    *draft = next;
                    Ok(())
                })
            });
            if let Err(message) = committed {
                self.message = Some(message.into());
                send(cx);
            }
        } else {
            send(cx);
        }
        self.sync(cx);
        cx.notify();
    }

    pub(super) fn adjust_key(&mut self, stroke: KeyStroke, held: bool, cx: &mut Context<Self>) {
        let key = stroke.key;
        let mods = stroke.modifiers;
        if mods.ctrl || mods.alt || mods.cmd {
            return;
        }
        if key == Key::Escape {
            self.finish_adjustment(false, cx);
            return;
        }
        if matches!(key, Key::Enter | Key::Space) {
            if !held {
                if let Some(Control::Field(p)) = self.focus
                    && !self.digits.is_empty()
                    && self.digits.parse().ok().and_then(|v| self.field(p, v)).is_none()
                {
                    self.message = Some(tr("sound-range-error").into());
                    return;
                }
                self.finish_adjustment(true, cx);
            }
            return;
        }
        let (p, value) = match self.focus {
            Some(Control::Band(_)) => {
                let parametric = self.settings.mode == EqMode::Parametric;
                let p = match key {
                    Key::Left | Key::Right | Key::Char('h' | 'l') if parametric => Parameter::Frequency,
                    Key::Up | Key::Down | Key::Char('j' | 'k') if parametric && mods.shift => Parameter::Q,
                    Key::Up | Key::Down | Key::Char('j' | 'k')
                        if self.settings.eq().bands[self.selected].kind.uses_gain() =>
                    {
                        Parameter::Gain
                    }
                    _ => return,
                };
                let value = p.value(&self.settings, self.selected);
                let next = if p == Parameter::Frequency {
                    move_frequency(value, matches!(key, Key::Left | Key::Char('h')), mods.shift)
                } else {
                    nudge(p, value, key, false)
                };
                (p, next)
            }
            Some(Control::Field(p)) => {
                self.message = None;
                match key {
                    Key::Up
                    | Key::Down
                    | Key::Left
                    | Key::Right
                    | Key::Char('j' | 'k' | 'h' | 'l')
                    | Key::Home
                    | Key::End => {
                        self.digits.clear();
                        (p, nudge(p, p.value(&self.settings, self.selected), key, mods.shift))
                    }
                    Key::Backspace | Key::Char('0'..='9' | '+' | '-' | '.' | ',') => {
                        type_number(&mut self.digits, key);
                        if self.digits.is_empty() {
                            cx.global_mut::<Sound>().session.begin();
                            send(cx);
                            self.sync(cx);
                            return;
                        }
                        let Ok(value) = self.digits.parse() else { return };
                        (p, value)
                    }
                    _ => return,
                }
            }
            _ => return,
        };
        let Some(command) = self.field(p, value) else { return };
        match cx.global_mut::<Sound>().session.adjust(&command) {
            Ok(()) => send(cx),
            Err(message) => self.message = Some(message.into()),
        }
        self.sync(cx);
    }
}

fn type_number(text: &mut String, key: Key) {
    match key {
        Key::Backspace => {
            text.pop();
        }
        Key::Char(c @ ('-' | '+')) if text.is_empty() => text.push(c),
        Key::Char('.' | ',') if !text.contains('.') && text.len() < 8 => text.push('.'),
        Key::Char(n @ '0'..='9') if text.len() < 8 => text.push(n),
        _ => {}
    }
}

fn move_frequency(hz: f32, left: bool, coarse: bool) -> f32 {
    let (min, max) = Parameter::Frequency.range();
    let step = if coarse { 1. / 12. } else { 1. / 96. };
    (hz * f32::exp2(if left { -step } else { step })).clamp(min, max)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn frequency_motion_has_a_constant_ratio_across_the_plot() {
        let lo = move_frequency(30., false, false) / 30.;
        let hi = move_frequency(10000., false, false) / 10000.;
        assert!((lo - hi).abs() < 1e-6);
        assert_eq!(move_frequency(20., true, true), 20.);
        assert_eq!(move_frequency(20000., false, true), 20000.);
        let octave = (0..12).fold(440., |f, _| move_frequency(f, false, true));
        assert!((octave - 880.).abs() < 0.001);
    }

    #[test]
    fn decimal_input_supports_a_sign_and_either_decimal_separator() {
        let mut text = String::new();
        for c in "-3,2.4".chars() {
            type_number(&mut text, Key::Char(c));
        }
        type_number(&mut text, Key::Backspace);
        assert_eq!(text, "-3.2");
    }
}
