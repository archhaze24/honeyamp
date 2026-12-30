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
                window.on_mouse_event(move |_: &MouseDownEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture {
                        let _ = view.update(cx, |view, cx| {
                            view.keys = WindowKeys::default();
                            view.scroll.cursor.reset();
                            if let Some(browser) = &view.browser {
                                browser.reset_cursor();
                            }
                            view.finish_adjustment(false, cx);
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
                Key::Tab | Key::Up | Key::Left | Key::Down | Key::Right | Key::Char('j' | 'k') => {
                    let back = matches!(key, Key::Up | Key::Left | Key::Char('k')) || (key == Key::Tab && mods.shift);
                    self.index = (self.index + if back { count - 1 } else { 1 }) % count;
                }
                _ => {}
            }
        } else if self.adjusting {
            if key == Key::Char('b') && mods.shift && !(mods.alt || mods.cmd || mods.ctrl) {
                if !event.is_held {
                    self.compare(cx);
                }
            } else {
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
                Key::Char('s') if !event.is_held => self.modal(Modal::Save, window, cx),
                _ => return,
            }
        } else if mods.alt {
            return;
        } else {
            let eq = self.page == SoundPage::Equalizer;
            let speed = self.page == SoundPage::Speed;
            let parametric = eq && self.settings.mode == EqMode::Parametric;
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
                Key::Char('i') => self.toggle_info(cx),
                Key::Char('p') => self.present(Show::Browse, window, cx),
                Key::Char('s') => self.modal(Modal::Save, window, cx),
                Key::Char('b') if mods.shift => self.compare(cx),
                Key::Char('b') => self.command(SoundCommand::Eq(!self.settings.eq_enabled), cx),
                Key::Char('c') => self.command(SoundCommand::Compressor(!self.settings.compressor.enabled), cx),
                Key::Char('o') => self.command(SoundCommand::Mono(!self.settings.mono), cx),
                Key::Char('n') => self.command(SoundCommand::Nightcore, cx),
                Key::Char('d') if mods.shift => self.command(SoundCommand::Daycore, cx),
                Key::Char('d') => {
                    let assigned = cx.global::<Sound>().session.assigned();
                    self.command(SoundCommand::Assign(!assigned), cx);
                }
                Key::Char('m') if eq => {
                    let mode = if parametric { SoundCommand::Graphic(None) } else { SoundCommand::Parametric };
                    self.command(mode, cx);
                    self.focus = Some(Control::Band(self.selected));
                }
                Key::Char('t') if eq => {
                    self.command(SoundCommand::Band(!self.settings.eq().bands[self.selected].enabled), cx);
                }
                Key::Char('a') if eq && mods.shift => self.command(pages::preamp_toggle(&self.settings), cx),
                Key::Char('a') if parametric => self.command(SoundCommand::Add(None), cx),
                Key::Char('f') if parametric => self.activate(Control::Kind, window, cx),
                Key::Delete | Key::Backspace if parametric && self.settings.parametric.bands.len() > 1 => {
                    self.command(SoundCommand::Remove, cx)
                }
                Key::Char('x') if speed => self.command(SoundCommand::Link(!self.settings.linked), cx),
                Key::Char('m') if speed && mods.shift => {
                    self.command(SoundCommand::Remember(!self.settings.remember_speed), cx)
                }
                Key::Char('r') if mods.shift && speed => self.command(SoundCommand::ResetSpeed, cx),
                Key::Char('r') if mods.shift && eq => self.command(SoundCommand::Flatten, cx),
                Key::Char('r') if mods.shift && self.page == SoundPage::Dynamics => {
                    self.activate(Control::ResetDynamics, window, cx)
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
        self.focus = Some(self.keyboard_target());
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
