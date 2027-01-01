//! All input paths go through Session so a command, a key and a point on the plot agree.

use super::{
    Sound, SoundWindow,
    dialogs::{Edit, Editor},
    edit_session, external,
    pages::{self, Control},
    presets::{Action, Browser},
    view::{Modal, Show},
};
use gpui::{Context, Window};
use honeyamp_core::{
    command::sound::{FILTERS, Parameter, SoundCommand, SoundPage},
    sound::{EqMode, Preset, PresetScope},
};
use honeyamp_i18n::tr;
use honeyamp_ui::motion::{Clock, Motion};
use std::sync::Arc;

fn continues_edit(focus: Option<&Control>, target: &Control, selected: usize) -> bool {
    let band = |control: &Control| match control {
        Control::Band(index) => Some(*index),
        Control::Field(Parameter::Frequency | Parameter::Gain | Parameter::Q) => Some(selected),
        _ => None,
    };
    focus == Some(target) || band(target).is_some_and(|index| focus.and_then(band) == Some(index))
}

impl SoundWindow {
    /// A command from another window can change what Enter would edit.
    pub(super) fn edit_interrupted(&self, sound: &Sound) -> bool {
        if self.dismissing {
            return false;
        }
        let output_changed = self.output != sound.signal.device;
        let edit = match &self.modal {
            Some(Modal::Preview(_)) => return output_changed,
            Some(Modal::Kind) => Edit::Exact(Parameter::Frequency),
            Some(Modal::Save | Modal::Export) => Edit::Name(PresetScope::Chain),
            _ => match &self.editor {
                Some(editor) => editor.mode,
                None => return false,
            },
        };
        let next = sound.session.audible();
        output_changed
            || (self.adjusting && !sound.session.previewing())
            || edit.interrupted(&self.settings, &next.settings, self.selected != next.selected)
    }

    pub fn present(&mut self, request: Show, window: &mut Window, cx: &mut Context<Self>) {
        self.finish_adjustment(false, cx);
        self.dismiss(window, cx);
        if external(cx) {
            return;
        }
        match request {
            Show::Page(page) => self.page(page, cx),
            Show::Browse => {
                self.page(SoundPage::Equalizer, cx);
                self.browser = Some(Browser::new("", window, cx));
                self.enter(cx);
            }
            Show::Name(scope) => self.edit(Edit::Name(scope), window, cx),
            Show::Import => self.import(cx),
            Show::Export(scope) => self.export(scope, cx),
            Show::AutoEq => {
                self.page(SoundPage::Equalizer, cx);
                if let Some(model) = super::catalogue::current_match(cx) {
                    cx.global_mut::<Sound>().catalogue.dismiss();
                    self.download(model, cx);
                } else {
                    self.browser = Some(Browser::autoeq(window, cx));
                    self.enter(cx);
                }
            }
            Show::Model(model) => {
                self.page(SoundPage::Equalizer, cx);
                self.download(model, cx);
            }
        }
    }

    pub fn enter(&mut self, cx: &mut Context<Self>) {
        self.keys = Default::default();
        cx.global_mut::<Sound>().session.end_drag();
        self.dismissing = false;
        let clock = Clock::global(cx);
        let now = clock.now();
        let start = if clock.reduce_motion() { 1. } else { 0. };
        self.sheet = clock.tween_at(now, start, 1., Motion::POPUP_SHOW);
        // Keep the backdrop in place when one step opens another, including
        // choosing what to save before entering the preset name.
        self.backdrop = clock.tween_at(now, self.backdrop.value(now).max(start), 1., Motion::POPUP_SHOW);
        cx.notify();
    }

    pub fn finish_dismiss(&mut self) {
        if self.confirming_delete() {
            self.sheet = self.backdrop;
        } else {
            self.browser = None;
            self.backdrop = honeyamp_ui::motion::Tween::fixed(0.);
        }
        self.modal = None;
        self.editor = None;
        self.dismissing = false;
    }

    pub fn close_sheet(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.keys = Default::default();
        self.message = None;
        self.download = None;
        if self.confirming_delete() {
            if let Some(browser) = &self.browser {
                browser.restore_focus(window, cx);
            }
        } else {
            window.focus(&self.handle, cx);
        }
        let clock = Clock::global(cx);
        if clock.reduce_motion() {
            self.finish_dismiss();
        } else {
            self.dismissing = true;
            let now = clock.now();
            self.sheet = clock.tween_at(now, self.sheet.value(now), 0., Motion::POPUP_HIDE);
            if !self.confirming_delete() {
                self.backdrop = clock.tween_at(now, self.backdrop.value(now), 0., Motion::POPUP_HIDE);
            }
        }
        cx.notify();
    }

    pub fn dismiss(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.keys = Default::default();
        self.message = None;
        self.download = None;
        self.browser = None;
        self.finish_dismiss();
        window.focus(&self.handle, cx);
        cx.notify();
    }

    fn replace_sheet(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let backdrop = self.backdrop;
        self.dismiss(window, cx);
        self.backdrop = backdrop;
    }

    pub fn modal(&mut self, modal: Modal, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(modal, Modal::Delete(_)) {
            // The browser keeps its query, selected row and scroll position.
            self.message = None;
            window.focus(&self.handle, cx);
        } else {
            self.replace_sheet(window, cx);
        }
        let index = match &modal {
            Modal::Kind => {
                FILTERS.iter().position(|f| f.0 == self.settings.eq().bands[self.selected].kind).unwrap_or_default()
            }
            Modal::Delete(_) => 1,
            _ => 0,
        };
        self.choice_cursor = super::overlay::ChoiceCursor::new(index);
        self.modal = Some(modal);
        self.enter(cx);
    }

    pub fn edit(&mut self, edit: Edit, window: &mut Window, cx: &mut Context<Self>) {
        self.replace_sheet(window, cx);
        let text = match edit {
            Edit::Name(_) => String::new(),
            Edit::Count => self.settings.graphic.bands.len().to_string(),
            Edit::Exact(p) => p.value(&self.settings, self.selected).to_string(),
        };
        self.editor = Some(Editor::new(edit, &text, window, cx));
        self.enter(cx);
    }

    pub fn command(&mut self, command: SoundCommand, cx: &mut Context<Self>) {
        self.download = None;
        if self.adjusting && command == SoundCommand::Undo {
            self.finish_adjustment(false, cx);
            return;
        }
        self.message = super::dispatch(command, cx).err().map(|error| error.to_string());
        self.sync(cx);
        cx.notify();
    }

    pub fn activate(&mut self, control: Control, window: &mut Window, cx: &mut Context<Self>) {
        if external(cx) {
            return;
        }
        if self.adjusting && continues_edit(self.focus.as_ref(), &control, self.selected) {
            // Clicking the current band or opening one of its fields keeps the audition.
            if let Control::Field(p) = control {
                self.edit(Edit::Exact(p), window, cx);
            }
            return;
        }
        self.finish_adjustment(false, cx);
        self.focus = Some(control.clone());
        match control {
            Control::Band(i) => self.command(SoundCommand::Select(i), cx),
            Control::Command(command) => self.command(command, cx),
            Control::Field(p) => self.edit(Edit::Exact(p), window, cx),
            Control::Presets => self.present(Show::Browse, window, cx),
            Control::Save => self.modal(Modal::Save, window, cx),
            Control::Count => self.edit(Edit::Count, window, cx),
            Control::Kind => self.modal(Modal::Kind, window, cx),
            Control::ResetDynamics => {
                self.message = edit_session(cx, |session| {
                    session.edit(|s| {
                        s.settings.compressor = Default::default();
                        Ok(())
                    })
                })
                .err()
                .map(str::to_owned);
                self.sync(cx);
                cx.notify();
            }
        }
    }

    pub fn plot_edit(&mut self, target: Control, changes: &[(Parameter, f32)], finished: bool, cx: &mut Context<Self>) {
        if self.has_sheet() || self.closing.is_some() || external(cx) {
            return;
        }
        let selected = match target {
            Control::Band(index) => index,
            Control::Field(_) => self.selected,
            _ => return,
        };
        if selected >= self.settings.eq().bands.len() {
            return;
        }
        self.download = None;
        self.scroll.use_pointer();
        let mut invalid = None;
        let edit = |s: &mut super::session::Snapshot| {
            s.selected = selected;
            for &(parameter, value) in changes {
                parameter
                    .set(value)
                    .ok_or_else(|| {
                        invalid = Some(Edit::Exact(parameter).range_error());
                        tr("sound-write-error")
                    })?
                    .edit(&mut s.settings, &mut s.selected)?;
            }
            Ok(())
        };
        let result = if self.adjusting && continues_edit(self.focus.as_ref(), &target, self.selected) {
            self.digits.clear();
            let result = cx.global_mut::<Sound>().session.adjust_with(edit);
            if result.is_ok() && !changes.is_empty() {
                super::send(cx);
            }
            result
        } else {
            edit_session(cx, |session| session.drag(!finished, edit))
        };
        self.message = invalid.or_else(|| result.err().map(str::to_owned));
        self.focus = Some(target);
        self.sync(cx);
        cx.notify();
    }

    pub fn field(&self, parameter: Parameter, value: f32) -> Option<SoundCommand> {
        if self.settings.linked && parameter == Parameter::Pitch {
            parameter.set(value)?;
            Parameter::Rate.set((value / 12.).exp2())
        } else {
            parameter.set(value)
        }
    }

    fn entered(&self, mode: Edit, value: &str) -> Result<SoundCommand, String> {
        let value = value.trim();
        let range = || mode.range_error();
        let command = match mode {
            Edit::Name(scope) => {
                if !Preset::valid_name(value) {
                    return Err(tr("sound-name-error").into());
                }
                SoundCommand::Save(scope, value.to_owned())
            }
            Edit::Count => SoundCommand::parse("eq", &format!("graphic {value}"))
                .filter(|_| !value.is_empty())
                .ok_or_else(range)?,
            Edit::Exact(parameter) => {
                self.field(parameter, value.replace(',', ".").parse().map_err(|_| range())?).ok_or_else(range)?
            }
        };
        Ok(command)
    }

    pub fn submit(&mut self, value: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        if self.dismissing {
            return;
        }
        let (Some(value), Some(editor)) = (value, &self.editor) else {
            self.close_sheet(window, cx);
            return;
        };
        match self.entered(editor.mode, &value) {
            Ok(cmd) => {
                if self.adjusting && matches!(editor.mode, Edit::Exact(_)) {
                    match cx.global_mut::<Sound>().session.adjust(&cmd) {
                        Ok(()) => self.finish_adjustment(true, cx),
                        Err(error) => self.message = Some(error.into()),
                    }
                } else {
                    self.command(cmd, cx);
                }
                if self.message.is_none() {
                    self.close_sheet(window, cx);
                }
            }
            Err(error) => {
                self.message = Some(error);
                cx.notify();
            }
        }
    }

    pub fn browser_action(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        match action {
            Action::Handled => (),
            Action::Dismiss => self.close_sheet(window, cx),
            Action::Fetch => super::catalogue::fetch(cx),
            Action::Apply(preset) => {
                self.close_sheet(window, cx);
                self.message = edit_session(cx, |s| s.apply(&preset)).err().map(str::to_owned);
            }
            Action::Download(model) => self.present(Show::Model(model), window, cx),
            Action::Delete(name) => self.modal(Modal::Delete(name), window, cx),
            Action::Import => self.present(Show::Import, window, cx),
            Action::Export => self.modal(Modal::Export, window, cx),
        }
        cx.notify();
    }

    pub fn choose(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.dismissing {
            return;
        }
        let Some(modal) = self.modal.clone() else { return };
        self.close_sheet(window, cx);
        match modal {
            Modal::Kind => {
                if let Some((kind, _)) = FILTERS.get(index) {
                    self.command(SoundCommand::Filter(*kind), cx);
                }
            }
            Modal::Save | Modal::Export => {
                let scope = if index == 0 { PresetScope::Eq } else { PresetScope::Chain };
                if matches!(modal, Modal::Save) {
                    self.edit(Edit::Name(scope), window, cx);
                } else {
                    self.export(scope, cx);
                }
            }
            Modal::Delete(name) => {
                if index == 0 {
                    self.message = edit_session(cx, |s| {
                        Arc::make_mut(&mut s.library).presets.retain(|p| p.name != name);
                        Ok(true)
                    })
                    .err()
                    .map(str::to_owned);
                }
            }
            Modal::Preview(preset) if index == 0 => {
                let result = edit_session(cx, |s| {
                    let name = Arc::make_mut(&mut s.library).insert(*preset)?;
                    s.command(&SoundCommand::Preset(name))?;
                    Ok(true)
                });
                self.message = result.err().map(str::to_owned);
            }
            Modal::Preview(_) => {}
        }
        cx.notify();
    }

    pub fn next_focus(&mut self, back: bool) {
        let list = pages::controls(self);
        if list.is_empty() {
            return;
        }
        let current = self.focus.as_ref().and_then(|f| list.iter().position(|c| c == f));
        let next = if back {
            (current.unwrap_or(0) + list.len() - 1) % list.len()
        } else {
            current.map_or(0, |i| (i + 1) % list.len())
        };
        self.focus = Some(list[next].clone());
    }

    pub fn default_field(&self) -> Parameter {
        match self.page {
            SoundPage::Dynamics => Parameter::Threshold,
            SoundPage::Speed if self.settings.linked => Parameter::Rate,
            SoundPage::Speed => Parameter::Tempo,
            _ if self.settings.mode == EqMode::Parametric
                && !self.settings.eq().bands[self.selected].kind.uses_gain() =>
            {
                Parameter::Frequency
            }
            _ => Parameter::Gain,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_gesture_on_the_same_band_or_slider_continues_an_edit() {
        let field = Control::Field;
        let gain = field(Parameter::Gain);
        let preamp = field(Parameter::Preamp);
        let point = Control::Band(2);
        for from in [&point, &gain] {
            for to in [&point, &gain, &field(Parameter::Q), &field(Parameter::Frequency)] {
                assert!(continues_edit(Some(from), to, 2));
            }
            assert!(!continues_edit(Some(from), &Control::Band(1), 2));
            assert!(!continues_edit(Some(from), &preamp, 2));
        }
        assert!(continues_edit(Some(&preamp), &preamp, 2));
        assert!(!continues_edit(Some(&preamp), &point, 2));
        assert!(!continues_edit(None, &point, 2));
    }
}
