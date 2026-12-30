use super::{
    Sound, SoundWindow,
    dialogs::Edit,
    external,
    pages::Control,
    view::{Modal, Show},
};
use crate::keyseq;
use gpui::{Context, KeyDownEvent, ScrollHandle, Window, point, px};
use honeyamp_core::{
    command::sound::{Parameter, SoundCommand, SoundPage},
    keys::Key,
    sound::EqMode,
};

impl SoundWindow {
    pub fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // A departing sheet must not eat the next shortcut.
        if self.dismissing {
            self.finish_dismiss();
        }
        let Some((stroke, _)) = keyseq::read(&event.keystroke, keyseq::layout(cx), self.editor.is_some()) else {
            return;
        };
        let key = stroke.key;
        let mods = stroke.modifiers;
        if (mods.cmd || mods.ctrl) && key == Key::Char('w') {
            cx.stop_propagation();
            window.remove_window();
            return;
        }
        if external(cx) {
            if key == Key::Escape {
                cx.stop_propagation();
                window.remove_window();
            }
            return;
        }
        if let Some(editor) = &self.editor {
            let value = match key {
                Key::Enter if !event.is_held => Some(editor.text(cx)),
                Key::Escape => None,
                _ => return,
            };
            self.submit(value, window, cx);
        } else if let Some(browser) = &mut self.browser {
            let Some(action) = browser.key(event, window, cx) else { return };
            self.browser_action(action, window, cx);
        } else if let Some(modal) = &self.modal {
            let count = modal.count();
            match key {
                Key::Escape => self.close_sheet(window, cx),
                Key::Enter | Key::Space if !event.is_held => self.choose(self.index, window, cx),
                _ if matches!(modal, Modal::Help) => scroll(&self.help, key),
                Key::Tab | Key::Up | Key::Left | Key::Down | Key::Right | Key::Char('j' | 'k') => {
                    let back = matches!(key, Key::Up | Key::Left | Key::Char('k')) || (key == Key::Tab && mods.shift);
                    self.index = (self.index + if back { count - 1 } else { 1 }) % count;
                }
                _ => {}
            }
        } else if key == Key::Escape {
            if self.download.is_some() || self.message.is_some() {
                self.dismiss(window, cx);
            } else if self.page == SoundPage::Info {
                self.page(SoundPage::Equalizer, cx);
            } else {
                window.remove_window();
            }
        } else if mods.ctrl || mods.cmd {
            match key {
                Key::Char('z') => self.command(if mods.shift { SoundCommand::Redo } else { SoundCommand::Undo }, cx),
                Key::Char('y') => self.command(SoundCommand::Redo, cx),
                Key::Char('s') if !event.is_held => self.modal(Modal::Save, window, cx),
                Key::Tab => self.step_page(mods.shift, cx),
                _ => return,
            }
        } else if mods.alt {
            return;
        } else if key == Key::Char('?') || (key == Key::Char('/') && mods.shift) {
            self.modal(Modal::Help, window, cx);
        } else if key == Key::Char(':') || (key == Key::Char(';') && mods.shift) {
            self.commands(window, cx);
        } else {
            let eq = self.page == SoundPage::Equalizer;
            let speed = self.page == SoundPage::Speed;
            self.message = None;
            if matches!(
                key,
                Key::Tab
                    | Key::Enter
                    | Key::Space
                    | Key::Up
                    | Key::Down
                    | Key::Left
                    | Key::Right
                    | Key::Home
                    | Key::End
                    | Key::Char('h' | 'j' | 'k' | 'l')
            ) {
                // Wheel scrolling can hide a selected field. Bring it back before
                // moving focus, changing its value or opening an editor.
                if self.focus.is_some() && self.scroll.reveal_before_edit(event.is_held) {
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
            }
            match key {
                Key::Char('1') => self.page(SoundPage::Equalizer, cx),
                Key::Char('2') => self.page(SoundPage::Dynamics, cx),
                Key::Char('3') => self.page(SoundPage::Speed, cx),
                Key::Char('4' | 'i') => self.page(SoundPage::Info, cx),
                Key::Char('p') => self.present(Show::Browse, window, cx),
                Key::Char('s') => self.modal(Modal::Save, window, cx),
                Key::Char('b') if !event.is_held => self.command(SoundCommand::Eq(!self.settings.eq_enabled), cx),
                Key::Char('d') if !event.is_held => {
                    let assigned = cx.global::<Sound>().session.assigned();
                    self.command(SoundCommand::Assign(!assigned), cx);
                }
                Key::Char('a') if eq && self.settings.mode == EqMode::Parametric && !event.is_held => {
                    self.command(SoundCommand::Add(None), cx)
                }
                Key::Delete | Key::Backspace if eq && !event.is_held => self.command(SoundCommand::Remove, cx),
                Key::Char('r') if speed => self.command(SoundCommand::ResetSpeed, cx),
                Key::Char('n') if speed => self.activate(Control::Nightcore, window, cx),
                Key::Tab => self.next_focus(mods.shift),
                Key::Char('k' | 'j') | Key::Up | Key::Down | Key::Home | Key::End | Key::PageUp | Key::PageDown
                    if self.page == SoundPage::Info =>
                {
                    scroll(&self.scroll.handle, key);
                }
                Key::PageDown | Key::Char(']') => self.step_page(false, cx),
                Key::PageUp | Key::Char('[') => self.step_page(true, cx),
                Key::Enter | Key::Space if !event.is_held => {
                    if self.page == SoundPage::Info {
                        self.page(SoundPage::Equalizer, cx);
                    } else if let Some(control) = self.focus.clone().filter(|c| !matches!(c, Control::Band(_))) {
                        self.activate(control, window, cx);
                    } else {
                        self.edit(Edit::Exact(self.default_field()), window, cx);
                    }
                }
                Key::Left | Key::Right | Key::Char('h' | 'l')
                    if eq && (matches!(key, Key::Char(_)) || matches!(self.focus, None | Some(Control::Band(_)))) =>
                {
                    self.select_band(if matches!(key, Key::Left | Key::Char('h')) { -1 } else { 1 }, cx);
                }
                Key::Char('k' | 'j') | Key::Up | Key::Down | Key::Left | Key::Right | Key::Home | Key::End
                    if self.page != SoundPage::Info =>
                {
                    let parameter = match (&self.focus, key) {
                        (Some(Control::Field(p)), k) if !matches!(k, Key::Char(_)) => *p,
                        _ => self.default_field(),
                    };
                    let value = parameter.value(&self.settings, self.selected);
                    let value = nudge(parameter, value, key, mods.shift);
                    if let Some(cmd) = self.field(parameter, value) {
                        if !eq || matches!(self.focus, Some(Control::Field(_))) {
                            self.focus = Some(Control::Field(parameter));
                        } else {
                            self.focus = Some(Control::Band(self.selected));
                        }
                        self.command(cmd, cx);
                    }
                }
                _ => return,
            }
        }
        cx.stop_propagation();
        cx.notify();
    }

    pub(super) fn step_page(&mut self, back: bool, cx: &mut Context<Self>) {
        let pages = [SoundPage::Equalizer, SoundPage::Dynamics, SoundPage::Speed];
        let index = pages.iter().position(|page| self.page == *page).unwrap_or(if back { 0 } else { 2 });
        self.page(pages[(index + if back { 2 } else { 1 }) % 3], cx);
    }
}

fn scroll(handle: &ScrollHandle, key: Key) {
    let at = handle.offset();
    let page = handle.bounds().size.height;
    let limit = handle.max_offset().y;
    let y = match key {
        Key::Up | Key::Char('k') => at.y + px(32.),
        Key::Down | Key::Char('j') => at.y - px(32.),
        Key::PageUp => at.y + page,
        Key::PageDown => at.y - page,
        Key::Home => px(0.),
        Key::End => -limit,
        _ => return,
    };
    handle.set_offset(point(at.x, y.clamp(-limit, px(0.))));
}

fn nudge(p: Parameter, value: f32, key: Key, coarse: bool) -> f32 {
    use Parameter::*;
    let (lo, hi) = p.range();
    let step = match p {
        Rate | Tempo | Q => 0.01,
        Frequency | Release => 1.,
        _ => 0.1,
    } * if coarse { 10. } else { 1. };
    let adjusted = match key {
        Key::Home => lo,
        Key::End => hi,
        Key::Left | Key::Down | Key::Char('j') => value - step,
        _ => value + step,
    };
    ((adjusted * 100.).round() / 100.).clamp(lo, hi)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn arrows_hit_exact_steps_and_stay_within_limits() {
        assert_eq!(nudge(Parameter::Gain, 3.8, Key::Down, true), 2.8);
        assert_eq!(nudge(Parameter::Gain, 11.9, Key::Up, true), 12.);
        assert_eq!(nudge(Parameter::Tempo, 1.25, Key::Char('j'), false), 1.24);
        assert_eq!(nudge(Parameter::Frequency, 32., Key::Home, false), 20.);
    }
}
