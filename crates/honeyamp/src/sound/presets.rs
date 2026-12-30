//! Search saved presets and the local AutoEq index. Only an explicit selection
//! can ask the window to fetch a measurement or apply a preset.

mod results;
mod view;

use gpui::{
    Context, Entity, FocusHandle, Focusable, KeyDownEvent, ScrollStrategy, UniformListScrollHandle, Window, prelude::*,
};
use honeyamp_core::{
    keys::Key,
    sound::{Preset, SoundLibrary, autoeq::Model},
};
use honeyamp_i18n::tr;
use honeyamp_ui::text_input::{TextInput, TextInputEvent};

use super::SoundWindow;
use crate::keyseq;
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
    height: f32,
    results: Results,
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
        Self {
            input,
            handle: cx.focus_handle(),
            focus: Focus::Search,
            scroll: UniformListScrollHandle::new(),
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

    fn reveal(&self) {
        if !self.results.visible.is_empty() {
            self.scroll.scroll_to_item(self.results.selected, ScrollStrategy::Nearest);
        }
    }

    fn hidden(&self) -> bool {
        let scroll = self.scroll.0.borrow();
        let top = self.results.selected as f32 * ROW + f32::from(scroll.base_handle.offset().y);
        let height = f32::from(scroll.base_handle.bounds().size.height);
        height >= ROW && (top < -0.5 || top + ROW > height + 0.5)
    }

    fn focus(&mut self, focus: Focus, window: &mut Window, cx: &mut Context<SoundWindow>) {
        self.focus = focus;
        if matches!(focus, Focus::List | Focus::Delete) {
            self.reveal();
        }
        if focus == Focus::Search {
            window.focus(&self.input.read(cx).focus_handle(cx), cx);
        } else {
            window.focus(&self.handle, cx);
        }
        cx.notify();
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
        let (stroke, _) = keyseq::read(&event.keystroke, keyseq::layout(cx), typing)?;
        let mods = stroke.modifiers;
        let key = stroke.key;
        if mods.ctrl || mods.alt || mods.cmd {
            return None;
        }
        match key {
            Key::Escape => return Some(Action::Dismiss),
            Key::Tab => self.focus(self.tab(mods.shift), window, cx),
            Key::Enter | Key::Space if !typing || key == Key::Enter => {
                if event.is_held {
                    return Some(Action::Handled);
                }
                // A wheel scroll can leave the keyboard choice out of sight.
                if matches!(self.focus, Focus::Search | Focus::List | Focus::Delete) && self.hidden() {
                    self.reveal();
                } else {
                    return Some(self.activate(self.focus, window, cx));
                }
            }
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
                let delta = match key {
                    Key::Up => -1,
                    Key::Down => 1,
                    Key::PageUp => -5,
                    _ => 5,
                };
                let index = self.results.selected.saturating_add_signed(delta);
                self.results.select(index);
                if typing {
                    self.reveal();
                } else if !self.results.visible.is_empty() {
                    self.focus(Focus::List, window, cx);
                }
            }
            _ if typing => return None,
            Key::Home | Key::End if !self.results.visible.is_empty() => {
                self.results.select(if key == Key::Home { 0 } else { usize::MAX });
                self.focus(Focus::List, window, cx);
            }
            Key::Left | Key::Right => self.focus(self.tab(key == Key::Left), window, cx),
            Key::Delete | Key::Backspace if matches!(self.focus, Focus::List | Focus::Delete) && !event.is_held => {
                if self.hidden() {
                    self.reveal();
                } else {
                    return Some(self.results.delete());
                }
            }
            Key::Char('/') => self.focus(Focus::Search, window, cx),
            _ => {}
        }
        cx.notify();
        Some(Action::Handled)
    }
}
