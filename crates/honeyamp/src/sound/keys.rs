use super::{
    Sound, SoundWindow,
    dialogs::Edit,
    external,
    pages::Control,
    view::{Modal, Show},
};
use crate::{
    app,
    dispatch::{self, Action, Origin},
    keyseq::{self, KeySequencer, Resolved, Step},
};
use gpui::{
    Context, DispatchPhase, KeyDownEvent, MouseDownEvent, ScrollHandle, Task, Window, canvas, point, prelude::*, px,
};
use honeyamp_core::{
    command::{
        Command,
        sound::{Parameter, SoundCommand, SoundPage},
    },
    keymap::{Context as KeyContext, Keymap},
    keys::{Key, KeyStroke},
    sound::EqMode,
};

#[derive(Default)]
pub(super) struct WindowKeys {
    sequence: KeySequencer,
    timer: Option<Task<()>>,
    pub press: keyseq::ShortcutPress,
}

#[derive(Debug, PartialEq, Eq)]
enum WindowKey {
    Handled,
    Close,
    Quit,
}

impl WindowKey {
    // A failed continuation can run both the prefix and a new shortcut.
    // Quit takes precedence and two close commands still close only Sound.
    fn resolved(commands: Vec<Resolved>) -> Option<Self> {
        let mut action = None;
        for resolved in commands {
            match resolved.command {
                Command::Quit => return Some(Self::Quit),
                Command::CloseWindow => action = Some(Self::Close),
                _ => {}
            }
        }
        action
    }

    // Keep a longer window binding or a shorter one waiting for its timeout.
    fn pending(map: &Keymap, prefix: &[KeyStroke]) -> bool {
        map.bindings(KeyContext::Global).any(|(keys, command)| {
            let keys = keys.strokes();
            matches!(command, Command::CloseWindow | Command::Quit)
                && (keys.starts_with(prefix) || prefix.starts_with(keys))
        })
    }
}

impl WindowKeys {
    fn feed(&mut self, map: &Keymap, reading: (KeyStroke, Option<KeyStroke>), sheet: bool) -> Option<WindowKey> {
        let (stroke, alternate) = reading;
        let mods = stroke.modifiers;
        let cancel = self.sequence.is_pending() && stroke == KeyStroke::plain(Key::Escape);
        // Text, navigation and confirmation belong to the editor, preset browser or dialog.
        if sheet && !cancel && !(mods.ctrl || mods.alt || mods.cmd || matches!(stroke.key, Key::F(_))) {
            self.sequence.reset();
            return None;
        }
        let step = self.sequence.feed(map, KeyContext::Global, stroke, alternate);
        if let Step::Run(run) = step
            && let Some(action) = WindowKey::resolved(run)
        {
            self.sequence.reset();
            return Some(action);
        }
        // Other global commands, their prefixes and counts must leave Sound's own keys alone.
        if cancel || self.sequence.pending().is_some_and(|(_, prefix)| WindowKey::pending(map, prefix)) {
            return Some(WindowKey::Handled);
        }
        self.sequence.reset();
        None
    }

    fn timeout(&mut self) -> Option<WindowKey> {
        WindowKey::resolved(self.sequence.timeout())
    }

    fn run(&mut self, action: WindowKey, window: &mut Window, cx: &mut Context<SoundWindow>) {
        match action {
            WindowKey::Handled => {}
            WindowKey::Close => {
                // A held shortcut must not close the player when it regains focus.
                *cx.default_global::<keyseq::ShortcutPress>() = std::mem::take(&mut self.press);
                window.remove_window();
            }
            WindowKey::Quit => dispatch::post(Action::Command(Command::Quit), Origin::Keymap, cx),
        }
    }

    fn handle(
        &mut self,
        key: &str,
        reading: (KeyStroke, Option<KeyStroke>),
        sheet: bool,
        window: &mut Window,
        cx: &mut Context<SoundWindow>,
    ) -> bool {
        if self.sequence.is_pending() && self.press.consume_repeat(key) {
            return true;
        }
        let action = self.feed(&app::state(cx).config.keymap, reading, sheet);
        self.timer = self.sequence.wants_timeout().then(|| {
            cx.spawn_in(window, async move |this, cx| {
                cx.background_executor().timer(keyseq::SEQUENCE_TIMEOUT).await;
                this.update_in(cx, |view, window, cx| {
                    if let Some(action) = view.keys.timeout() {
                        view.keys.run(action, window, cx);
                    }
                })
                .ok();
            })
        });
        let Some(action) = action else { return false };
        self.press.capture(key);
        self.run(action, window, cx);
        true
    }
}

impl SoundWindow {
    /// A click in an editor or preset sheet must also cancel a pending shortcut.
    /// Those controls occlude the root div, so listen across the whole window.
    pub(super) fn cancel_shortcut_on_click(cx: &Context<Self>) -> impl IntoElement {
        let view = cx.entity().downgrade();
        canvas(
            |_, _, _| (),
            move |_, _, window, _| {
                window.on_mouse_event(move |_: &MouseDownEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture {
                        let _ = view.update(cx, |view, _| view.keys = WindowKeys::default());
                    }
                });
            },
        )
        .absolute()
        .inset_0()
    }

    pub fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if keyseq::pass_native_close(event, cx) {
            if !event.is_held
                && let Some(stroke) = keyseq::key_stroke(&event.keystroke)
                && self.keys.sequence.binds(&app::state(cx).config.keymap, KeyContext::Global, stroke)
                && self.keys.handle(&event.keystroke.key, (stroke, None), self.has_sheet(), window, cx)
            {
                cx.stop_propagation();
            }
            return;
        }
        // A departing sheet must not eat the next shortcut.
        if self.dismissing {
            self.finish_dismiss();
        }
        let Some(reading @ (stroke, _)) = keyseq::read(&event.keystroke, keyseq::layout(cx), self.editor.is_some())
        else {
            return;
        };
        if self.keys.handle(&event.keystroke.key, reading, self.has_sheet(), window, cx) {
            cx.stop_propagation();
            return;
        }
        let key = stroke.key;
        let mods = stroke.modifiers;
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
    use honeyamp_core::{config::Config, keys::KeyboardLayout};

    fn map(config: &str) -> Keymap {
        Config::from_toml(config).unwrap().config.keymap
    }

    fn press(keys: &mut WindowKeys, map: &Keymap, key: &str, sheet: bool) -> Option<WindowKey> {
        keys.feed(map, (key.parse().unwrap(), None), sheet)
    }

    #[test]
    fn close_and_quit_require_the_exact_platform_shortcut() {
        let map = Keymap::default();
        let mac = cfg!(target_os = "macos");
        for sheet in [false, true] {
            for (key, action) in [
                ("<C-w>", (!mac).then_some(WindowKey::Close)),
                ("<A-w>", (!mac).then_some(WindowKey::Close)),
                ("<D-w>", mac.then_some(WindowKey::Close)),
                ("<C-q>", (!mac).then_some(WindowKey::Quit)),
                ("<A-q>", (!mac).then_some(WindowKey::Quit)),
                ("<D-q>", mac.then_some(WindowKey::Quit)),
                ("<C-S-w>", None),
                ("<D-S-w>", None),
                ("<C-A-w>", None),
                ("<A-S-q>", None),
            ] {
                assert_eq!(press(&mut WindowKeys::default(), &map, key, sheet), action, "{key}");
            }
        }
    }

    #[test]
    fn sound_uses_global_bindings_and_the_configured_app_modifier() {
        let map = map(r#"
            [keymap]
            command-modifier = "super"
            [keymap.global]
            "<F9>" = "close-window"
            "<F10>" = "quit"
            "<C-w>" = ""
            "<C-q>" = "pause"
            [keymap.grid]
            "<F8>" = "quit"
            "<F9>" = "quit"
            "#);
        for sheet in [false, true] {
            let mut keys = WindowKeys::default();
            for key in ["<C-w>", "<C-q>", "<A-w>", "<A-q>", "<F8>"] {
                assert_eq!(press(&mut keys, &map, key, sheet), None, "{key}");
            }
            for key in ["<F9>", "<D-w>"] {
                assert_eq!(press(&mut keys, &map, key, sheet), Some(WindowKey::Close), "{key}");
            }
            for key in ["<F10>", "<D-q>"] {
                assert_eq!(press(&mut keys, &map, key, sheet), Some(WindowKey::Quit), "{key}");
            }
        }
    }

    #[test]
    fn disabling_portable_bindings_leaves_only_the_explicit_replacement() {
        let map = map("[keymap.global]\n'<D-w>' = ''\n'<D-q>' = ''\n'<C-S-w>' = 'close-window'");
        let mut keys = WindowKeys::default();
        for key in ["<C-w>", "<A-w>", "<D-w>", "<C-q>", "<A-q>", "<D-q>"] {
            assert_eq!(press(&mut keys, &map, key, false), None, "{key}");
        }
        assert_eq!(press(&mut keys, &map, "<C-S-w>", false), Some(WindowKey::Close));
    }

    #[test]
    fn sheets_keep_text_and_navigation_even_if_rebound_globally() {
        let map = map("[keymap.global]\nq = 'quit'\nW = 'close-window'\nj = 'quit'\n'<Enter>' = 'close-window'\n");
        let mut keys = WindowKeys::default();
        for key in ["q", "W", "j", "<Enter>"] {
            assert_eq!(press(&mut keys, &map, key, true), None, "{key}");
        }
        assert_eq!(press(&mut keys, &map, "q", false), Some(WindowKey::Quit));
        assert_eq!(press(&mut keys, &map, "W", false), Some(WindowKey::Close));
        for key in ["1", "3", "p", "<Space>", "<C-z>", "<Tab>", "g", ",", "<Esc>"] {
            assert_eq!(press(&mut keys, &map, key, false), None, "{key}");
        }
    }

    #[test]
    fn window_sequences_cancel_or_wait_for_the_longer_binding() {
        let map = map("[keymap.global]\n'<F9>' = 'close-window'\n'<F9> q' = 'quit'\n'<leader> w' = 'close-window'");
        let mut keys = WindowKeys::default();
        assert_eq!(press(&mut keys, &map, "<F9>", false), Some(WindowKey::Handled));
        assert_eq!(keys.timeout(), Some(WindowKey::Close));
        assert_eq!(press(&mut keys, &map, "<F9>", false), Some(WindowKey::Handled));
        assert_eq!(press(&mut keys, &map, "q", false), Some(WindowKey::Quit));
        assert_eq!(keys.timeout(), None);
        assert_eq!(press(&mut keys, &map, "<F9>", false), Some(WindowKey::Handled));
        let quit = map.resolve("<D-q>").unwrap().strokes()[0];
        assert_eq!(keys.feed(&map, (quit, None), false), Some(WindowKey::Quit));
        assert_eq!(press(&mut keys, &map, "<F9>", false), Some(WindowKey::Handled));
        assert_eq!(press(&mut keys, &map, "<Esc>", false), Some(WindowKey::Handled));
        assert_eq!(keys.timeout(), None);
        assert_eq!(press(&mut keys, &map, ",", false), Some(WindowKey::Handled));
        assert_eq!(press(&mut keys, &map, "w", false), Some(WindowKey::Close));
        assert_eq!(press(&mut keys, &map, ",", false), Some(WindowKey::Handled));
        assert_eq!(press(&mut keys, &map, "1", false), None);
        assert!(!keys.sequence.is_pending());
        assert_eq!(press(&mut keys, &map, "<F9>", true), Some(WindowKey::Handled));
        assert_eq!(press(&mut keys, &map, "q", true), None);
        assert_eq!(keys.timeout(), None);
    }

    #[test]
    fn layout_fallback_only_runs_when_the_physical_key_is_free() {
        let event = gpui::Keystroke {
            key: "ц".into(),
            key_char: None,
            modifiers: gpui::Modifiers { control: true, ..Default::default() },
        };
        let reading = keyseq::read(&event, KeyboardLayout::RussianPc, true).unwrap();
        let mut keys = WindowKeys::default();
        let bound = map("[keymap.global]\n'<C-w>' = 'pause'\n'<C-ц>' = 'quit'");
        assert_eq!(keys.feed(&bound, reading, true), None);
        let unbound = map("[keymap.global]\n'<C-w>' = ''\n'<C-ц>' = 'quit'");
        assert_eq!(keys.feed(&unbound, reading, true), Some(WindowKey::Quit));
    }

    #[test]
    fn arrows_hit_exact_steps_and_stay_within_limits() {
        assert_eq!(nudge(Parameter::Gain, 3.8, Key::Down, true), 2.8);
        assert_eq!(nudge(Parameter::Gain, 11.9, Key::Up, true), 12.);
        assert_eq!(nudge(Parameter::Tempo, 1.25, Key::Char('j'), false), 1.24);
        assert_eq!(nudge(Parameter::Frequency, 32., Key::Home, false), 20.);
    }
}
