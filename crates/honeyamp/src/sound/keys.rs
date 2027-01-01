use super::{
    Sound, SoundWindow, external,
    pages::{self, Control},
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
        Command, Switch,
        sound::{Parameter, SoundCommand, SoundPage},
    },
    keymap::{Context as KeyContext, Keymap},
    keys::{Key, KeyStroke},
    sound::{EqMode, SoundSettings},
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
    AutoEq,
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
                Command::PREVIEW_AUTOEQ if action.is_none() => action = Some(Self::AutoEq),
                _ => {}
            }
        }
        action
    }

    // Keep a longer window binding or a shorter one waiting for its timeout.
    fn pending(map: &Keymap, prefix: &[KeyStroke]) -> bool {
        map.bindings(KeyContext::Global).any(|(keys, command)| {
            let keys = keys.strokes();
            matches!(command, Command::CloseWindow | Command::Quit | &Command::PREVIEW_AUTOEQ)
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
            WindowKey::AutoEq => super::view::show(Show::AutoEq, cx),
            WindowKey::Close => {
                // A held shortcut must not close the player when it regains focus.
                *cx.default_global::<keyseq::ShortcutPress>() = std::mem::take(&mut self.press);
                let view = cx.entity().downgrade();
                window.defer(cx, move |window, cx| {
                    let _ = view.update(cx, |view, cx| view.close(window, cx));
                });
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
                window.on_mouse_event(move |event: &MouseDownEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture && event.button == gpui::MouseButton::Left {
                        let _ = view.update(cx, |view, cx| {
                            view.keys = WindowKeys::default();
                            if !view.has_sheet() && !view.scroll.pointer {
                                view.scroll.use_pointer();
                                cx.notify();
                            }
                            if let Some(browser) = &view.browser {
                                browser.reset_cursor();
                            }
                        });
                    }
                });
            },
        )
        .absolute()
        .inset_0()
    }

    pub fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.closing.is_some() {
            cx.stop_propagation();
            return;
        }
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
        // Holding Esc must not dismiss the next level after cancelling an edit.
        if key == Key::Escape && event.is_held {
            cx.stop_propagation();
            return;
        }
        if external(cx) {
            if key == Key::Escape {
                cx.stop_propagation();
                self.close(window, cx);
            }
            return;
        }
        if !self.has_sheet() && !mods.ctrl && !mods.cmd && !mods.alt {
            self.scroll.pointer = false;
        }
        if let Some(editor) = &self.editor {
            let value = match key {
                Key::Enter if !event.is_held => Some(editor.text(cx)),
                Key::Escape => None,
                _ => return,
            };
            self.submit(value, window, cx);
        } else if let Some(modal) = &self.modal {
            let count = modal.count();
            match key {
                Key::Escape => self.close_sheet(window, cx),
                Key::Enter | Key::Space if !event.is_held => self.choose(self.choice_cursor.index, window, cx),
                Key::Tab | Key::Up | Key::Left | Key::Down | Key::Right | Key::Char('j' | 'k') => {
                    let back = matches!(key, Key::Up | Key::Left | Key::Char('k')) || (key == Key::Tab && mods.shift);
                    let clock = honeyamp_ui::motion::Clock::global(cx);
                    self.choice_cursor.step(count, back, event.is_held, clock, clock.now());
                }
                _ => {}
            }
        } else if let Some(browser) = &mut self.browser {
            let Some(action) = browser.key(event, window, cx) else { return };
            self.browser_action(action, window, cx);
        } else if self.adjusting {
            if key == Key::Char('b') && mods.shift && !(mods.alt || mods.cmd || mods.ctrl) {
                if !event.is_held {
                    self.compare(cx);
                }
            } else if key == Key::Char('z') && (mods.ctrl || mods.cmd) && !mods.shift && !mods.alt {
                if !event.is_held {
                    self.command(SoundCommand::Undo, cx);
                }
            } else if key == Key::Escape || !self.scroll.reveal_before_edit(event.is_held) {
                self.adjust_key(stroke, event.is_held, cx);
            }
        } else if key == Key::Escape {
            if self.download.is_some() || self.message.is_some() {
                self.dismiss(window, cx);
            } else if self.page == SoundPage::Info {
                self.toggle_info(cx);
            } else {
                self.close(window, cx);
            }
        } else if mods.ctrl || mods.cmd {
            match key {
                Key::Char('z') => self.command(if mods.shift { SoundCommand::Redo } else { SoundCommand::Undo }, cx),
                Key::Char('y') => self.command(SoundCommand::Redo, cx),
                Key::Char('s') if !event.is_held && self.page == SoundPage::Equalizer => {
                    self.modal(Modal::Save, window, cx)
                }
                _ => return,
            }
        } else if mods.alt {
            return;
        } else {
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
                    | Key::Char('h' | 'j' | 'k' | 'l' | '0'..='9' | '-' | '.' | ',')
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
                Key::Char('[' | ']') if !event.is_held => self.step_page(key == Key::Char('['), cx),
                Key::Tab => self.next_focus(mods.shift),
                Key::Char('k' | 'j') | Key::Up | Key::Down | Key::Home | Key::End | Key::PageUp | Key::PageDown
                    if self.page == SoundPage::Info =>
                {
                    scroll(&self.scroll.handle, key);
                }
                Key::Char('h' | 'j' | 'k' | 'l')
                | Key::Up
                | Key::Down
                | Key::Left
                | Key::Right
                | Key::Home
                | Key::End
                    if self.page != SoundPage::Info =>
                {
                    self.navigate(key, window, cx)
                }
                _ if event.is_held => return,
                Key::Char('i') if !mods.shift => self.toggle_info(cx),
                Key::Char('b') if mods.shift => self.compare(cx),
                Key::Char('d') if !mods.shift && cx.global::<Sound>().session.output.is_some() => {
                    let assigned = cx.global::<Sound>().session.assigned();
                    self.command(SoundCommand::Assign(!assigned), cx);
                }
                Key::Enter | Key::Space if self.page == SoundPage::Info => self.toggle_info(cx),
                Key::Enter | Key::Space => {
                    let target = self.keyboard_target();
                    if matches!(target, Control::Field(_) | Control::Band(_)) {
                        self.begin_adjustment(target, cx);
                    } else {
                        self.activate(target, window, cx);
                    }
                }
                Key::Char('0'..='9' | '-' | '+' | '.' | ',') if self.page != SoundPage::Info => {
                    let target = self.keyboard_target();
                    if matches!(target, Control::Field(_)) {
                        self.begin_adjustment(target, cx);
                        self.adjust_key(stroke, false, cx);
                    } else if target == Control::Count {
                        self.edit_count(key, window, cx);
                    }
                }
                _ => match tab_shortcut(self.page, stroke, &self.settings, self.selected) {
                    Some(Control::Command(command)) => {
                        let mode = matches!(command, SoundCommand::Graphic(_) | SoundCommand::Parametric);
                        self.command(command, cx);
                        if mode {
                            self.focus = Some(Control::Band(self.selected));
                        }
                    }
                    Some(Control::Presets) => self.present(Show::Browse, window, cx),
                    Some(Control::Save) => self.modal(Modal::Save, window, cx),
                    Some(control) => self.activate(control, window, cx),
                    None => return,
                },
            }
        }
        cx.stop_propagation();
        cx.notify();
    }

    pub(super) fn step_page(&mut self, back: bool, cx: &mut Context<Self>) {
        let pages = [SoundPage::Equalizer, SoundPage::Dynamics, SoundPage::Speed];
        let index = pages.iter().position(|page| self.page == *page).unwrap_or(if back { 0 } else { 2 });
        self.page(pages[(index + if back { 2 } else { 1 }) % 3], cx);
        self.focus = Some(self.keyboard_target());
    }
}

// Local shortcuts follow the controls on the visible tab. Header actions stay
// in key_down, including B for comparison while a field is being adjusted.
fn tab_shortcut(page: SoundPage, stroke: KeyStroke, settings: &SoundSettings, selected: usize) -> Option<Control> {
    use SoundPage::{Dynamics, Equalizer, Speed};
    let parametric = settings.mode == EqMode::Parametric;
    let key = match stroke.key {
        Key::Char(c) if stroke.modifiers.shift => Key::Char(c.to_ascii_uppercase()),
        other => other,
    };
    Some(Control::Command(match (page, key) {
        (Equalizer, Key::Char('p')) => return Some(Control::Presets),
        (Equalizer, Key::Char('s')) => return Some(Control::Save),
        (Equalizer, Key::Char('b')) => SoundCommand::Eq(!settings.eq_enabled),
        (Equalizer, Key::Char('m')) if parametric => SoundCommand::Graphic(None),
        (Equalizer, Key::Char('m')) => SoundCommand::Parametric,
        (Equalizer, Key::Char('t')) => SoundCommand::Band(!settings.eq().bands[selected].enabled),
        (Equalizer, Key::Char('A')) => pages::preamp_toggle(settings),
        (Equalizer, Key::Char('a')) if parametric => SoundCommand::Add(None),
        (Equalizer, Key::Char('f')) if parametric => return Some(Control::Kind),
        (Equalizer, Key::Delete | Key::Backspace) if parametric && settings.parametric.bands.len() > 1 => {
            SoundCommand::Remove
        }
        (Equalizer, Key::Char('R')) => SoundCommand::Flatten,
        (Dynamics, Key::Char('c')) => SoundCommand::Compressor(!settings.compressor.enabled),
        (Dynamics, Key::Char('o')) => SoundCommand::Mono(Switch::Toggle),
        (Dynamics, Key::Char('R')) => return Some(Control::ResetDynamics),
        (Speed, Key::Char('n')) => SoundCommand::Nightcore,
        (Speed, Key::Char('D')) => SoundCommand::Daycore,
        (Speed, Key::Char('x')) => SoundCommand::Link(!settings.linked),
        (Speed, Key::Char('M')) => SoundCommand::Remember(!settings.remember_speed),
        (Speed, Key::Char('R')) => SoundCommand::ResetSpeed,
        _ => return None,
    }))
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

/// Field and plot edits share the same steps. Use the platform's repeat events
/// so a single tap stays precise and releasing a key stops the edit immediately.
pub(super) fn nudge(p: Parameter, value: f32, key: Key, held: bool, coarse: bool) -> f32 {
    use Parameter::*;
    let (lo, hi) = p.range();
    let down = match key {
        Key::Home => return lo,
        Key::End => return hi,
        Key::Left | Key::Down | Key::Char('h' | 'j') => true,
        Key::Right | Key::Up | Key::Char('l' | 'k') => false,
        _ => return value,
    };
    let step = |tap, repeat, large| {
        if coarse {
            large
        } else if held {
            repeat
        } else {
            tap
        }
    };
    let sign = if down { -1. } else { 1. };
    // An equal distance on the frequency axis spans more Hz at the treble end.
    // The time controls likewise cover several orders of magnitude.
    let scale = |octaves: f32, minimum: f32| (value * (f32::exp2(sign * octaves) - 1.)).abs().max(minimum);
    let delta = match p {
        Frequency => scale(step(1. / 24., 1. / 12., 1. / 6.), 1.),
        Attack | Release => scale(step(1. / 12., 1. / 6., 1. / 3.), if p == Attack { 0.1 } else { 1. }),
        Rate | Tempo => step(0.02, 0.04, 0.1),
        Q => step(0.05, 0.15, 0.25),
        Ratio => step(0.1, 0.3, 1.),
        Pitch => step(0.25, 0.5, 1.),
        Threshold => step(0.5, 1., 2.),
        Preamp | Gain | Makeup => step(0.2, 0.5, 1.),
    };
    let precision = match p {
        Frequency | Release => 1.,
        Attack => 10.,
        _ => 100.,
    };
    (((value + sign * delta) * precision).round() / precision).clamp(lo, hi)
}

#[cfg(test)]
mod tests {
    use super::*;
    use honeyamp_core::{config::Config, keys::KeyboardLayout};

    #[test]
    fn only_the_current_tabs_controls_respond() {
        use SoundPage::*;
        let settings = SoundSettings::default();
        for (page, keys) in [(Equalizer, "psbmtAafR"), (Dynamics, "coR"), (Speed, "nDxMR"), (Info, "")] {
            for c in "psbmtAafRconDxMBdr".chars() {
                let shortcut = tab_shortcut(page, KeyStroke::plain(Key::Char(c)), &settings, 0);
                assert_eq!(shortcut.is_some(), keys.contains(c), "{page:?}: {c}");
            }
        }
        let graphic = SoundSettings { mode: EqMode::Graphic, ..settings };
        for key in [Key::Char('a'), Key::Char('f'), Key::Delete, Key::Backspace] {
            assert_eq!(tab_shortcut(Equalizer, KeyStroke::plain(key), &graphic, 0), None);
        }
    }

    fn map(config: &str) -> Keymap {
        Config::from_toml(config).unwrap().config.keymap
    }

    fn press(keys: &mut WindowKeys, map: &Keymap, key: &str, sheet: bool) -> Option<WindowKey> {
        keys.feed(map, (key.parse().unwrap(), None), sheet)
    }

    #[test]
    fn preview_uses_the_mapped_sequence_outside_text_fields() {
        let map = Keymap::default();
        let mut keys = WindowKeys::default();
        assert_eq!(press(&mut keys, &map, "g", false), Some(WindowKey::Handled));
        assert_eq!(press(&mut keys, &map, "E", false), Some(WindowKey::AutoEq));
        assert_eq!(press(&mut keys, &map, "g", true), None);
        assert_eq!(press(&mut keys, &map, "E", true), None);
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
        for key in ["q", "W", "j", "g", "<Enter>"] {
            assert_eq!(press(&mut keys, &map, key, true), None, "{key}");
        }
        assert_eq!(press(&mut keys, &map, "q", false), Some(WindowKey::Quit));
        assert_eq!(press(&mut keys, &map, "W", false), Some(WindowKey::Close));
        for key in ["1", "3", "p", "<Space>", "<C-z>", "<Tab>", ",", "<Esc>"] {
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
    fn field_and_plot_keys_follow_the_same_log_frequency_axis() {
        let hz = |value, key| nudge(Parameter::Frequency, value, key, false, false);
        assert_eq!(hz(20., Key::Char('k')), 21.);
        assert_eq!(hz(30., Key::Char('h')), 29.);
        assert_eq!(hz(1660., Key::Char('k')), 1709.);
        assert_eq!(hz(1660., Key::Char('l')), 1709.);
        assert_eq!(hz(1660., Key::Char('j')), 1613.);
        let low = hz(500., Key::Right) / 500.;
        let high = hz(10000., Key::Right) / 10000.;
        assert!((low - high).abs() < 0.001);
        assert_eq!(hz(20., Key::Left), 20.);
        assert_eq!(hz(20000., Key::Right), 20000.);
    }

    #[test]
    fn arrows_hit_exact_steps_and_stay_within_limits() {
        assert_eq!(nudge(Parameter::Gain, 3.8, Key::Down, false, true), 2.8);
        assert_eq!(nudge(Parameter::Gain, 11.9, Key::Up, true, false), 12.);
        assert_eq!(nudge(Parameter::Tempo, 1.25, Key::Char('j'), false, false), 1.23);
        assert_eq!(nudge(Parameter::Frequency, 32., Key::Home, false, false), 20.);
    }

    #[test]
    fn holds_accelerate_all_fields_and_reach_both_ends() {
        use Parameter::*;
        for p in [Preamp, Gain, Frequency, Q, Threshold, Ratio, Attack, Release, Makeup, Tempo, Pitch, Rate] {
            let (lo, hi) = p.range();
            let start = (lo + hi) / 2.;
            for (key, end) in [(Key::Char('j'), lo), (Key::Char('k'), hi)] {
                let one = nudge(p, start, key, false, false);
                let held = nudge(p, start, key, true, false);
                assert!((held - end).abs() < (one - end).abs(), "{p:?}");
                let opposite = if end == lo { hi } else { lo };
                let limit = (0..128).fold(opposite, |v, _| nudge(p, v, key, true, false));
                assert_eq!(limit, end, "{p:?}");
                assert_eq!(nudge(p, start, key, false, false), one);
            }
        }
    }
}
