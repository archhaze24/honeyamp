//! Search saved presets and the local AutoEq index. Only an explicit selection
//! can ask the window to fetch a measurement or apply a preset.

mod results;
mod view;

use gpui::{
    Context, Entity, FocusHandle, Focusable, KeyDownEvent, UniformListScrollHandle, Window, point, prelude::*, px,
};
use honeyamp_core::{
    command::{Command, Direction},
    keymap::{Context as KeyContext, KeyMatch, Keymap},
    keys::{Key, KeyStroke, Modifiers},
    sound::{Preset, SoundLibrary, autoeq::Model},
};
use honeyamp_i18n::tr;
use honeyamp_ui::{
    menu_scroll::MenuScroll,
    motion::Clock,
    text_input::{TextInput, TextInputEvent},
};

use super::SoundWindow;
use crate::{app, keyseq};
use results::{Filter, Item, Results};

pub(super) struct Data<'a> {
    pub(super) library: &'a SoundLibrary,
    pub(super) models: &'a [Model],
    pub(super) loading: bool,
    pub(super) device: &'a str,
    pub(super) current: &'a str,
}

#[derive(Clone, Debug)]
pub(super) enum Action {
    Apply(Preset),
    Download(Model),
    Delete(String),
    Import,
    Export,
    Fetch,
    Dismiss,
    Handled,
}

const ROW: f32 = 52.;

fn visible_offset(selected: usize, count: usize, height: f32, target: f32) -> f32 {
    let top = selected as f32 * ROW;
    let limit = (count as f32 * ROW - height).max(0.);
    target.max(top + ROW - height).min(top).clamp(0., limit)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Focus {
    Search,
    Filter(Filter),
    List,
    Delete,
    Import,
    Export,
    Fetch,
    Close,
}

pub(super) struct Browser {
    input: Entity<TextInput>,
    handle: FocusHandle,
    focus: Focus,
    scroll: UniformListScrollHandle,
    motion: MenuScroll,
    cursor: honeyamp_ui::controls::Outline<(Focus, Option<usize>)>,
    height: f32,
    results: Results,
}

// Share the popup's single Control shortcuts without treating typed text as navigation.
fn result_move(map: &Keymap, stroke: KeyStroke) -> Option<Direction> {
    if !stroke.modifiers.ctrl {
        return None;
    }
    match map.lookup(KeyContext::Search, &[stroke]) {
        KeyMatch::Command(Command::Move(direction @ (Direction::Up | Direction::Down))) => Some(*direction),
        _ => None,
    }
}

fn result_keys(map: &Keymap) -> impl Iterator<Item = KeyStroke> + '_ {
    [(Direction::Down, ['j', 'n']), (Direction::Up, ['k', 'p'])].into_iter().filter_map(|(direction, keys)| {
        keys.into_iter()
            .map(|c| KeyStroke::new(Modifiers { ctrl: true, ..Modifiers::NONE }, Key::Char(c)))
            .find(|&stroke| result_move(map, stroke) == Some(direction))
    })
}

const DELETE_PRESET: KeyStroke =
    KeyStroke { modifiers: Modifiers { ctrl: true, ..Modifiers::NONE }, key: Key::Char('d') };

fn delete_shortcut(focus: Focus, map: &Keymap) -> Option<KeyStroke> {
    // Keep a custom Ctrl+D search binding for moving through the results.
    (matches!(focus, Focus::Search | Focus::List | Focus::Delete) && result_move(map, DELETE_PRESET).is_none())
        .then_some(DELETE_PRESET)
}

impl Browser {
    pub(super) fn new(query: &str, window: &mut Window, cx: &mut Context<SoundWindow>) -> Self {
        let input = cx.new(|cx| TextInput::new(tr("sound-search"), window, cx));
        input.update(cx, |field, cx| field.set_selected_text(query, window, cx));
        cx.subscribe_in(&input, window, |view, input, event: &TextInputEvent, _, cx| {
            if *event == TextInputEvent::Changed
                && let Some(browser) = &mut view.browser
                && &browser.input == input
            {
                browser.focus = Focus::Search;
                browser.search(cx);
            }
        })
        .detach();
        window.focus(&input.read(cx).focus_handle(cx), cx);
        let motion = MenuScroll::default();
        let scroll = UniformListScrollHandle::new();
        scroll.0.borrow_mut().base_handle = motion.handle.clone();
        Self {
            input,
            handle: cx.focus_handle(),
            focus: Focus::Search,
            scroll,
            motion,
            cursor: Default::default(),
            height: 0.,
            results: Results::new(query),
        }
    }

    pub(super) fn autoeq(window: &mut Window, cx: &mut Context<SoundWindow>) -> Self {
        let mut browser = Self::new("", window, cx);
        browser.results.filter = Filter::AutoEq;
        browser.results.search("");
        browser
    }

    fn search(&mut self, cx: &mut Context<SoundWindow>) {
        self.results.search(self.input.read(cx).text());
        self.reveal();
        cx.notify();
    }

    pub(super) fn reset_cursor(&self) {
        self.cursor.reset();
    }

    fn offset(&self) -> f32 {
        visible_offset(self.results.selected, self.results.visible.len(), self.height, self.motion.target())
    }

    fn reveal(&self) {
        let offset = self.offset();
        self.motion.stop();
        self.motion.handle.set_offset(point(px(0.), px(-offset)));
    }

    fn hidden(&self) -> bool {
        (self.offset() - self.motion.target()).abs() > 0.5
    }

    fn follow(&mut self, from: usize, window: &mut Window, cx: &mut Context<SoundWindow>) {
        if self.results.visible.is_empty() {
            return;
        }
        let clock = Clock::global(cx);
        self.motion.follow(from as f32 * ROW, self.results.selected as f32 * ROW, self.offset(), clock, clock.now());
        if self.focus != Focus::Search {
            self.focus(Focus::List, window, cx);
        }
        cx.notify();
    }

    fn focus(&mut self, focus: Focus, window: &mut Window, cx: &mut Context<SoundWindow>) {
        self.focus = focus;
        if matches!(focus, Focus::List | Focus::Delete) {
            self.results.navigated = true;
            if self.hidden() {
                self.reveal();
            }
        }
        self.restore_focus(window, cx);
        cx.notify();
    }

    pub(super) fn restore_focus(&self, window: &mut Window, cx: &mut Context<SoundWindow>) {
        if self.focus == Focus::Search {
            window.focus(&self.input.read(cx).focus_handle(cx), cx);
        } else {
            window.focus(&self.handle, cx);
        }
    }

    fn tab(&self, backward: bool) -> Focus {
        let mut order = vec![Focus::Search];
        order.extend(Filter::ALL.map(Focus::Filter));
        if let Some(item) = self.results.selected() {
            order.push(Focus::List);
            if matches!(item, Item::Mine(_)) {
                order.push(Focus::Delete);
            }
        }
        order.extend([Focus::Import, Focus::Export]);
        if self.results.can_fetch() {
            order.push(Focus::Fetch);
        }
        order.push(Focus::Close);
        let index = order.iter().position(|&focus| focus == self.focus).unwrap_or(0);
        let step = if backward { order.len() - 1 } else { 1 };
        order[(index + step) % order.len()]
    }

    fn activate(&mut self, focus: Focus, window: &mut Window, cx: &mut Context<SoundWindow>) -> Action {
        match focus {
            Focus::Search | Focus::List => self.results.choose(),
            Focus::Delete => self.results.delete(),
            Focus::Filter(filter) => {
                self.results.filter = filter;
                self.search(cx);
                self.focus(focus, window, cx);
                Action::Handled
            }
            Focus::Fetch if self.results.can_fetch() => Action::Fetch,
            Focus::Fetch => Action::Handled,
            Focus::Import => Action::Import,
            Focus::Export => Action::Export,
            Focus::Close => Action::Dismiss,
        }
    }

    pub(super) fn key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<SoundWindow>,
    ) -> Option<Action> {
        let typing = self.focus == Focus::Search;
        let from = self.results.selected;
        let (stroke, _) = keyseq::read(&event.keystroke, keyseq::layout(cx), typing)?;
        let mods = stroke.modifiers;
        let key = stroke.key;
        let activate = if mods.ctrl || mods.alt || mods.cmd {
            let map = &app::state(cx).config.keymap;
            if Some(stroke) != delete_shortcut(self.focus, map) {
                let direction = result_move(map, stroke)?;
                self.results.step(direction == Direction::Down);
                self.follow(from, window, cx);
                return Some(Action::Handled);
            }
            Some(Focus::Delete)
        } else {
            match key {
                Key::Enter => Some(self.focus),
                Key::Space if !typing => Some(self.focus),
                Key::Delete | Key::Backspace if matches!(self.focus, Focus::List | Focus::Delete) => {
                    Some(Focus::Delete)
                }
                _ => None,
            }
        };
        if let Some(target) = activate {
            if event.is_held {
                return Some(Action::Handled);
            }
            // A wheel scroll can leave the keyboard choice out of sight.
            if matches!(target, Focus::Search | Focus::List | Focus::Delete) && self.hidden() {
                self.reveal();
                return Some(Action::Handled);
            }
            return Some(self.activate(target, window, cx));
        }
        match key {
            Key::Escape => return Some(Action::Dismiss),
            Key::Tab => self.focus(self.tab(mods.shift), window, cx),
            Key::Up if matches!(self.focus, Focus::Filter(_)) => self.focus(Focus::Search, window, cx),
            Key::Down if matches!(self.focus, Focus::Filter(_)) => {
                let focus = if !self.results.visible.is_empty() {
                    Focus::List
                } else if self.results.filter == Filter::AutoEq && self.results.can_fetch() {
                    Focus::Fetch
                } else {
                    Focus::Import
                };
                self.focus(focus, window, cx);
            }
            Key::Up | Key::Down | Key::PageUp | Key::PageDown => {
                if matches!(key, Key::Up | Key::Down) {
                    self.results.step(key == Key::Down);
                } else {
                    let page = (self.height / ROW).max(1.) as isize;
                    let delta = if key == Key::PageUp { -page } else { page };
                    self.results.select(self.results.selected.saturating_add_signed(delta));
                }
                self.follow(from, window, cx);
            }
            _ if typing => return None,
            Key::Home | Key::End if !self.results.visible.is_empty() => {
                self.results.select(if key == Key::Home { 0 } else { usize::MAX });
                self.follow(from, window, cx);
            }
            Key::Left | Key::Right => self.focus(self.tab(key == Key::Left), window, cx),
            Key::Char('/') => self.focus(Focus::Search, window, cx),
            _ => {}
        }
        cx.notify();
        Some(Action::Handled)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeat_reverses_at_the_pending_offset_and_reclamps_after_a_resize_or_search() {
        let height = 5. * ROW;
        let mut offset = 0.;
        for i in 0..15 {
            offset = visible_offset(i, 20, height, offset);
            assert_eq!(offset, (i as f32 - 4.).max(0.) * ROW);
        }
        assert_eq!(visible_offset(13, 20, height, offset), offset);
        assert_eq!(visible_offset(9, 20, height, offset), 9. * ROW);
        assert_eq!(visible_offset(14, 20, ROW, offset), 14. * ROW);
        assert_eq!(visible_offset(10, 11, height, offset), 6. * ROW);
        assert_eq!(visible_offset(0, 0, height, offset), 0.);
        assert_eq!(visible_offset(0, 3, height, offset), 0.);
    }

    #[test]
    fn delete_shortcut_works_from_search_and_yields_to_custom_result_movement() {
        let map = Keymap::default();
        for focus in [Focus::Search, Focus::List, Focus::Delete] {
            assert_eq!(delete_shortcut(focus, &map), Some("<C-d>".parse().unwrap()));
        }
        assert_eq!(delete_shortcut(Focus::Import, &map), None);
        let custom = honeyamp_core::config::Config::from_toml("[keymap.search]\n'<C-d>' = 'move down'").unwrap().config;
        assert_eq!(delete_shortcut(Focus::Search, &custom.keymap), None);
    }

    #[test]
    fn search_movement_uses_the_popup_bindings_and_respects_text_entry() {
        let map = Keymap::default();
        for (key, direction) in
            [("<C-j>", Direction::Down), ("<C-k>", Direction::Up), ("<C-n>", Direction::Down), ("<C-p>", Direction::Up)]
        {
            assert_eq!(result_move(&map, key.parse().unwrap()), Some(direction));
        }
        for key in ["j", "k", "<C-v>", "<D-j>", "<C-S-j>"] {
            assert_eq!(result_move(&map, key.parse().unwrap()), None);
        }
        let custom = honeyamp_core::config::Config::from_toml("[keymap.search]\n'<C-j>' = ''\n").unwrap().config;
        assert_eq!(result_move(&custom.keymap, "<C-j>".parse().unwrap()), None);
        assert_eq!(result_keys(&custom.keymap).next().unwrap().key, Key::Char('n'));
    }
}
