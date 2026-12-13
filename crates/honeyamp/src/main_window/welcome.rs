//! Folder edits take effect immediately. Network grants wait for setup to finish.

mod view;

use std::{cell::Cell, path::PathBuf, rc::Rc};

use gpui::{Bounds, Context, Pixels, Point, ScrollHandle, Window};
use honeyamp_core::keys::{Key, KeyStroke};
use honeyamp_i18n::Language;
use honeyamp_ui::motion::Time;

use super::MainWindow;

#[derive(Debug, PartialEq)]
pub(super) enum Action {
    SaveFolders,
    PickFolders,
    Language(Language),
    Skip,
    Finish,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Page {
    Start,
    Library,
    Network,
    Ready,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Control {
    Language,
    Remove(usize),
    Add,
    Network,
    Plugin(usize),
    Back,
    Skip,
    Primary,
}

struct Picker {
    choices: Vec<Language>,
    index: usize,
    scroll: ScrollHandle,
}

impl Picker {
    fn new(language: Language) -> Self {
        let choices: Vec<_> = Language::choices().collect();
        let index = choices.iter().position(|choice| *choice == language).unwrap_or_default();
        let scroll = ScrollHandle::new();
        scroll.scroll_to_item(index);
        Self { choices, index, scroll }
    }

    fn navigate(&mut self, key: Key, shift: bool) {
        let count = self.choices.len();
        self.index = match key {
            Key::Home => 0,
            Key::End => count - 1,
            _ if forward(key, shift) => (self.index + 1) % count,
            _ => (self.index + count - 1) % count,
        };
        self.scroll.scroll_to_item(self.index);
    }
}

fn forward(key: Key, shift: bool) -> bool {
    matches!(key, Key::Char('j' | 'l') | Key::Down | Key::Right) || key == Key::Tab && !shift
}

pub(super) struct Welcome {
    motion: super::popup_motion::PopupMotion,
    pub(super) language: Language,
    pub(super) folders: Vec<PathBuf>,
    pub(super) network: bool,
    pub(super) grants: [bool; 2],
    pub(super) error: Option<String>,
    search: Option<String>,
    permissions_only: bool,
    page: Page,
    cursor: Control,
    picker: Option<Picker>,
    language_bounds: Rc<Cell<Bounds<Pixels>>>,
    folders_scroll: ScrollHandle,
    body_scroll: ScrollHandle,
    mouse: bool,
    anchor: Option<Point<Pixels>>,
    opened: Option<Time>,
    pub(super) closing: Option<Time>,
    entered: Option<Time>,
    backwards: bool,
}

impl Welcome {
    pub(super) fn new(
        language: Language,
        folders: Vec<PathBuf>,
        network: bool,
        grants: [bool; 2],
        permissions_only: bool,
        search: Option<String>,
    ) -> Self {
        Self {
            motion: Default::default(),
            language,
            folders,
            network,
            grants,
            permissions_only,
            search,
            error: None,
            page: if permissions_only { Page::Network } else { Page::Start },
            cursor: if permissions_only { Control::Network } else { Control::Primary },
            picker: None,
            language_bounds: Rc::default(),
            folders_scroll: ScrollHandle::new(),
            body_scroll: ScrollHandle::new(),
            mouse: false,
            anchor: None,
            opened: None,
            closing: None,
            entered: None,
            backwards: false,
        }
    }

    pub(super) fn sync_folders(&mut self, folders: Vec<PathBuf>) {
        if self.folders != folders {
            self.folders = folders;
            // Never leave a destructive action selected on a different folder.
            if matches!(self.cursor, Control::Remove(_)) {
                self.cursor = Control::Add;
            }
        }
    }

    pub(super) fn add_folders(&mut self, folders: Vec<PathBuf>) -> Option<Action> {
        if self.closing.is_some() || self.page != Page::Library {
            return None;
        }
        let count = self.folders.len();
        for path in folders {
            if !self.folders.contains(&path) {
                self.folders.push(path);
            }
        }
        if count == self.folders.len() {
            return None;
        }
        if let Some(last) = self.folders.len().checked_sub(1) {
            self.folders_scroll.scroll_to_item(last);
            self.cursor = Control::Primary;
        }
        Some(Action::SaveFolders)
    }

    fn pointer(&mut self, position: Point<Pixels>, pressed: bool) -> bool {
        let anchor = *self.anchor.get_or_insert(position);
        let moved = f32::from(position.x - anchor.x).hypot(f32::from(position.y - anchor.y));
        if !self.mouse && (pressed || moved >= 7.0) {
            self.mouse = true;
            return true;
        }
        false
    }

    fn back(&self) -> Option<Page> {
        match self.page {
            Page::Ready => Some(Page::Network),
            Page::Network if !self.permissions_only => Some(Page::Library),
            Page::Library => Some(Page::Start),
            _ => None,
        }
    }

    fn enter(&mut self, page: Page) {
        self.backwards = page < self.page;
        self.entered = None;
        self.body_scroll.set_offset(Default::default());
        self.page = page;
        self.cursor = match page {
            Page::Library if self.folders.is_empty() => Control::Add,
            Page::Network => Control::Network,
            _ => Control::Primary,
        };
    }

    fn navigate(&mut self, key: Key, shift: bool) {
        use Control::*;
        let mut controls = Vec::new();
        if self.page != Page::Ready {
            controls.push(Language);
        }
        match self.page {
            Page::Library => {
                controls.extend((0..self.folders.len()).map(Remove));
                controls.push(Add);
            }
            Page::Network => {
                controls.push(Network);
                if self.network {
                    controls.extend([Plugin(0), Plugin(1)]);
                }
            }
            _ => {}
        }
        let footer = controls.len();
        if self.back().is_some() {
            controls.push(Back);
        }
        if self.page != Page::Ready {
            controls.push(Skip);
        }
        controls.push(Primary);
        let count = controls.len();
        let at = controls.iter().position(|control| *control == self.cursor).unwrap_or(count - 1);
        let next = forward(key, shift);
        let vertical = matches!(key, Key::Char('j' | 'k') | Key::Up | Key::Down);
        // Tab visits every action. Vertical motion goes directly between the
        // last enabled row and the primary action, skipping Back and Skip.
        let index = match key {
            Key::Tab if next => (at + 1) % count,
            Key::Tab => (at + count - 1) % count,
            _ if at >= footer && vertical => {
                if next || footer == 0 {
                    at
                } else {
                    footer - 1
                }
            }
            _ if at >= footer => {
                if next {
                    (at + 1).min(count - 1)
                } else {
                    at.saturating_sub(1).max(footer)
                }
            }
            _ if !next => at.saturating_sub(1),
            _ if at + 1 == footer => count - 1,
            _ => at + 1,
        };
        self.cursor = controls[index];
        match self.cursor {
            Remove(row) => self.folders_scroll.scroll_to_item(row),
            Language if self.page == Page::Start => self.body_scroll.set_offset(-self.body_scroll.max_offset()),
            Network => self.body_scroll.set_offset(Default::default()),
            Plugin(_) | Add => self.body_scroll.set_offset(-self.body_scroll.max_offset()),
            _ => {}
        }
    }

    fn activate(&mut self, control: Control) -> Option<Action> {
        self.error = None;
        self.cursor = control;
        match control {
            Control::Language => self.picker = Some(Picker::new(self.language)),
            Control::Add => return Some(Action::PickFolders),
            Control::Remove(index) => {
                self.folders.remove(index);
                self.cursor = if self.folders.is_empty() { Control::Add } else { Control::Primary };
                return Some(Action::SaveFolders);
            }
            Control::Network => self.network = !self.network,
            Control::Plugin(index) if self.network => self.grants[index] ^= true,
            Control::Plugin(_) => {}
            Control::Skip => return Some(Action::Skip),
            Control::Back => {
                if let Some(page) = self.back() {
                    self.enter(page);
                }
            }
            Control::Primary => match self.page {
                Page::Start => self.enter(Page::Library),
                Page::Library => self.enter(Page::Network),
                Page::Network if self.permissions_only => return Some(Action::Finish),
                Page::Network => self.enter(Page::Ready),
                Page::Ready => return Some(Action::Finish),
            },
        }
        None
    }

    fn choose(&mut self, language: Language) -> Action {
        self.picker = None;
        self.language = language;
        Action::Language(language)
    }

    pub(super) fn folder_error(&mut self, error: String) {
        self.enter(Page::Library);
        self.error = Some(error);
    }

    fn key(&mut self, stroke: KeyStroke, repeat: bool, pointer: Point<Pixels>) -> Option<Action> {
        if self.closing.is_some() {
            return None;
        }
        let KeyStroke { key, modifiers } = stroke;
        if modifiers.ctrl || modifiers.cmd || modifiers.alt || modifiers.shift && key != Key::Tab {
            return None;
        }
        let moving =
            matches!(key, Key::Up | Key::Down | Key::Left | Key::Right | Key::Tab | Key::Char('h' | 'j' | 'k' | 'l'));
        if !moving && (repeat || !matches!(key, Key::Escape | Key::Enter | Key::Char('b' | 'g') | Key::Home | Key::End))
        {
            return None;
        }
        self.mouse = false;
        self.anchor = Some(pointer);
        if let Some(picker) = &mut self.picker {
            match key {
                Key::Escape | Key::Char('b' | 'g') => self.picker = None,
                Key::Enter => {
                    let language = picker.choices[picker.index];
                    return Some(self.choose(language));
                }
                _ => picker.navigate(key, modifiers.shift),
            }
            return None;
        }
        match key {
            Key::Escape if self.page == Page::Ready => Some(Action::Finish),
            Key::Escape => Some(Action::Skip),
            Key::Char('b') => {
                if let Some(page) = self.back() {
                    self.enter(page);
                }
                None
            }
            Key::Char('g') if self.page != Page::Ready => {
                self.picker = Some(Picker::new(self.language));
                None
            }
            Key::Enter => self.activate(self.cursor),
            _ => {
                if moving {
                    self.navigate(key, modifiers.shift);
                }
                None
            }
        }
    }
}

impl MainWindow {
    pub(super) fn welcome_key(&mut self, stroke: KeyStroke, repeat: bool, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(state) = self.welcome.as_mut()
            && let Some(action) = state.key(stroke, repeat, window.mouse_position())
        {
            self.welcome_action(action, cx);
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{point, px};
    use honeyamp_core::keys::Modifiers;

    fn setup() -> Welcome {
        Welcome::new(Language::default(), vec![], false, [false; 2], false, None)
    }

    fn press(state: &mut Welcome, key: Key) -> Option<Action> {
        state.key(KeyStroke::plain(key), false, Point::default())
    }

    #[test]
    fn enter_only_acts_on_the_cursor_and_waits_for_a_fresh_press() {
        let mut state = setup();
        assert_eq!(state.cursor, Control::Primary);
        assert_eq!(press(&mut state, Key::Enter), None);
        assert_eq!(state.page, Page::Library);
        assert_eq!(state.cursor, Control::Add);
        assert_eq!(state.key(KeyStroke::plain(Key::Enter), true, Point::default()), None);
        assert_eq!(press(&mut state, Key::Enter), Some(Action::PickFolders));
        assert_eq!(state.cursor, Control::Add);
        assert_eq!(state.add_folders(vec!["first".into(), "second".into(), "first".into()]), Some(Action::SaveFolders));
        assert_eq!(state.add_folders(vec!["first".into()]), None);
        assert_eq!(state.folders, [PathBuf::from("first"), PathBuf::from("second")]);
        assert_eq!(state.cursor, Control::Primary);
        press(&mut state, Key::Char('k'));
        assert_eq!(state.cursor, Control::Add);
        press(&mut state, Key::Up);
        assert_eq!(state.cursor, Control::Remove(1));
        assert_eq!(press(&mut state, Key::Enter), Some(Action::SaveFolders));
        assert_eq!(state.folders, [PathBuf::from("first")]);
        assert_eq!(state.cursor, Control::Primary);
        assert_eq!(press(&mut state, Key::Enter), None);
        assert_eq!(state.cursor, Control::Network);
        press(&mut state, Key::Space);
        assert!(!state.network);
    }

    #[test]
    fn external_changes_cannot_redirect_a_pending_removal() {
        let mut state = setup();
        assert_eq!(state.add_folders(vec!["late".into()]), None);
        state.enter(Page::Library);
        state.sync_folders(vec!["old".into()]);
        state.cursor = Control::Remove(0);
        state.sync_folders(vec!["new".into()]);
        assert_eq!(press(&mut state, Key::Enter), Some(Action::PickFolders));
        assert_eq!(state.folders, [PathBuf::from("new")]);
    }

    #[test]
    fn vertical_motion_skips_inactive_grants_and_secondary_actions() {
        let mut state = setup();
        state.enter(Page::Network);
        press(&mut state, Key::Char('j'));
        assert_eq!(state.cursor, Control::Primary);
        press(&mut state, Key::Char('h'));
        assert_eq!(state.cursor, Control::Skip);
        press(&mut state, Key::Left);
        assert_eq!(state.cursor, Control::Back);
        press(&mut state, Key::Char('k'));
        assert_eq!(state.cursor, Control::Network);
        press(&mut state, Key::Enter);
        assert!(state.network);
        assert_eq!(state.grants, [false; 2]);
        press(&mut state, Key::Down);
        press(&mut state, Key::Enter);
        assert_eq!(state.grants, [true, false]);
        press(&mut state, Key::Down);
        assert_eq!(state.cursor, Control::Plugin(1));
        press(&mut state, Key::Down);
        assert_eq!(state.cursor, Control::Primary);
        press(&mut state, Key::Up);
        assert_eq!(state.cursor, Control::Plugin(1));
        press(&mut state, Key::Down);
        press(&mut state, Key::Enter);
        assert_eq!(state.page, Page::Ready);
        assert_eq!(press(&mut state, Key::Escape), Some(Action::Finish));
        press(&mut state, Key::Char('b'));
        assert_eq!(state.page, Page::Network);
        assert_eq!(press(&mut state, Key::Escape), Some(Action::Skip));
    }

    #[test]
    fn upgrade_never_asks_for_folders() {
        let mut state = Welcome::new(Language::default(), vec!["music".into()], false, [false; 2], true, None);
        press(&mut state, Key::Char('b'));
        assert_eq!(state.page, Page::Network);
        press(&mut state, Key::Down);
        press(&mut state, Key::Left);
        press(&mut state, Key::Left);
        assert_eq!(state.cursor, Control::Skip);
    }

    #[test]
    fn language_menu_wraps_and_cancel_preserves_selection_and_focus() {
        let mut state = setup();
        press(&mut state, Key::Char('g'));
        let shift = Modifiers { shift: true, ..Modifiers::NONE };
        state.key(KeyStroke::new(shift, Key::Tab), false, Point::default());
        let picker = state.picker.as_ref().unwrap();
        assert_eq!(picker.index, picker.choices.len() - 1);
        assert_eq!(press(&mut state, Key::Escape), None);
        assert!(state.picker.is_none());
        assert_eq!(state.language, Language::default());
        assert_eq!(state.cursor, Control::Primary);
        press(&mut state, Key::Char('g'));
        press(&mut state, Key::End);
        let last = Language::choices().last().unwrap();
        assert_eq!(press(&mut state, Key::Enter), Some(Action::Language(last)));
        assert!(state.picker.is_none());
    }

    #[test]
    fn small_movements_leave_the_ring_and_the_first_key_moves_it_immediately() {
        let mut state = setup();
        assert!(!state.pointer(Point::default(), false));
        assert!(!state.pointer(point(px(3.0), px(4.0)), false));
        assert!(state.pointer(point(px(7.0), px(0.0)), false));
        assert_eq!(state.cursor, Control::Primary);
        state.enter(Page::Library);
        assert!(state.mouse);
        press(&mut state, Key::Down);
        assert!(!state.mouse);
        assert_eq!(state.cursor, Control::Primary);
        assert!(state.pointer(Point::default(), true));
    }
}
