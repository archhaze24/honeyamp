//! Folder edits take effect immediately. Network grants wait for setup to finish.

mod view;

use std::{cell::Cell, path::PathBuf, rc::Rc};

use gpui::{AppContext, Bounds, Context, Entity, FocusHandle, Focusable, Pixels, Point, ScrollHandle, Window};
use honeyamp_core::{
    command::Command,
    config::Config,
    keymap::Context as KeyContext,
    keys::{Key, KeySequence, KeyStroke},
};
use honeyamp_i18n::Language;
use honeyamp_ui::{
    command_palette::PaletteMode,
    motion::Time,
    text_input::{TextInput, TextInputEvent},
};

use super::{MainWindow, moves_focus};

#[derive(Debug, PartialEq)]
pub(super) enum Action {
    SaveFolders,
    PickFolders,
    Language(Language),
    Close,
    Skip,
    Finish(Option<Catalog>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Catalog {
    Official,
    Custom,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Page {
    Library,
    Network,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Control {
    Language,
    Remove(usize),
    Add,
    Services,
    AutomaticCaches,
    Network,
    Plugin(usize),
    CheckForUpdates,
    CustomCatalog,
    Back,
    Skip,
    Primary,
}

fn setup_control(stroke: KeyStroke) -> bool {
    let KeyStroke { key, modifiers } = stroke;
    if modifiers.ctrl || modifiers.cmd || modifiers.alt || modifiers.shift && key != Key::Tab {
        return false;
    }
    moves_focus(key) || matches!(key, Key::Escape | Key::Enter | Key::Char('g') | Key::Home | Key::End)
}

#[derive(Default)]
pub(super) struct Shortcuts {
    hints: [Option<String>; 3],
    bindings: Vec<(KeySequence, PaletteMode)>,
    pending: Vec<KeyStroke>,
}

#[derive(Debug, PartialEq, Eq)]
enum Shortcut {
    Pending,
    Open(PaletteMode),
}

impl Shortcuts {
    pub(super) fn new(config: &Config) -> Self {
        let search = config.hotkeys.bindings().find_map(|(key, command)| {
            (*command == Command::ToggleSearchPopup).then(|| super::key_sheet::chord_text(key).to_string())
        });
        let bindings: Vec<_> = config
            .keymap
            .effective_bindings(KeyContext::Grid)
            .filter_map(|(keys, command)| {
                let mode = match command {
                    Command::CommandLine => PaletteMode::Commands,
                    Command::Help(None) => PaletteMode::Keys,
                    _ => return None,
                };
                // The setup controls are available even if a grid key was rebound.
                let first = *keys.strokes().first()?;
                if setup_control(first)
                    || first == KeyStroke::plain(Key::Space)
                    || first == KeyStroke::plain(Key::Char('/'))
                {
                    return None;
                }
                Some((keys.clone(), mode))
            })
            .collect();
        // A complete shortcut opens immediately. Do not advertise a longer
        // spelling which would already have opened the other palette.
        let bindings: Vec<_> = bindings
            .iter()
            .filter(|(keys, _)| {
                !bindings.iter().any(|(prefix, _)| prefix != keys && keys.strokes().starts_with(prefix.strokes()))
            })
            .cloned()
            .collect();
        let label = |mode| {
            bindings
                .iter()
                .filter(|(_, action)| *action == mode)
                .map(|(keys, _)| super::key_sheet::keys_text(keys.strokes()))
                .min_by_key(|label| label.chars().count())
        };
        let hints = [search, label(PaletteMode::Commands), label(PaletteMode::Keys)];
        Self { hints, bindings, pending: Vec::new() }
    }

    fn extend(&mut self, stroke: KeyStroke) -> Option<Shortcut> {
        self.pending.push(stroke);
        let mut prefix = false;
        for (keys, mode) in &self.bindings {
            if keys.strokes() == self.pending {
                self.pending.clear();
                return Some(Shortcut::Open(*mode));
            }
            prefix |= keys.strokes().starts_with(&self.pending);
        }
        if prefix {
            return Some(Shortcut::Pending);
        }
        self.pending.pop();
        None
    }

    fn read(&mut self, stroke: KeyStroke, alternate: Option<KeyStroke>) -> Option<Shortcut> {
        if let Some(key) = self.extend(stroke).or_else(|| alternate.and_then(|key| self.extend(key))) {
            return Some(key);
        }
        if self.pending.is_empty() {
            return None;
        }
        self.pending.clear();
        if stroke == KeyStroke::plain(Key::Escape) {
            return Some(Shortcut::Pending);
        }
        self.extend(stroke).or_else(|| alternate.and_then(|key| self.extend(key)))
    }
}

struct Picker {
    choices: Vec<Language>,
    index: usize,
    scroll: ScrollHandle,
    query: String,
    editor: Option<(Entity<TextInput>, Option<FocusHandle>)>,
}

pub(super) fn language_matches(language: Language, query: &str) -> bool {
    let query = query.trim().to_lowercase();
    language.name().to_lowercase().contains(&query) || language.code().to_lowercase().contains(&query)
}

impl Picker {
    fn new(language: Language) -> Self {
        let choices: Vec<_> = Language::choices().collect();
        let index = choices.iter().position(|choice| *choice == language).unwrap_or_default();
        let scroll = ScrollHandle::new();
        scroll.scroll_to_item(index);
        Self { choices, index, scroll, query: String::new(), editor: None }
    }

    fn filter(&mut self, query: &str) {
        self.query = query.into();
        self.choices = Language::choices().filter(|&lang| language_matches(lang, query)).collect();
        self.index = 0;
        self.scroll.set_offset(Default::default());
    }

    fn blur(&mut self, window: &mut Window, cx: &mut Context<MainWindow>) {
        if let Some((_, Some(prior))) = self.editor.take() {
            window.focus(&prior, cx);
        }
    }

    fn navigate(&mut self, key: Key, shift: bool) {
        let count = self.choices.len();
        if count == 0 {
            return;
        }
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

#[derive(Clone, Copy)]
enum Entrance {
    New,
    Warming,
    First(Time),
    Reopen(Time),
}

pub(super) struct Welcome {
    motion: super::popup_motion::PopupMotion,
    shadow: honeyamp_ui::theme::SoftShadow,
    pub(super) language: Language,
    pub(super) folders: Vec<PathBuf>,
    pub(super) network: bool,
    pub(super) check_for_updates: bool,
    pub(super) updates_edited: bool,
    pub(super) automatic_caches: bool,
    pub(super) caches_edited: bool,
    network_edited: bool,
    pub(super) grants: [bool; 2],
    pub(super) error: Option<String>,
    shortcuts: Shortcuts,
    permissions_only: bool,
    services: bool,
    page: Page,
    cursor: Control,
    picker: Option<Picker>,
    pick: Option<Rc<()>>,
    language_bounds: Rc<Cell<Bounds<Pixels>>>,
    folder_rows: view::FolderRows,
    folders_scroll: ScrollHandle,
    body_scroll: [ScrollHandle; 2],
    focus: Rc<view::Focus>,
    mouse: bool,
    anchor: Option<Point<Pixels>>,
    entrance: Entrance,
    pub(super) closing: Option<Time>,
    leaving_picker: Option<Picker>,
}

impl Welcome {
    pub(super) fn reopen(&mut self, now: Time) {
        self.entrance = Entrance::Reopen(now);
    }

    pub(super) fn editing_text(&self) -> bool {
        self.picker.as_ref().is_some_and(|picker| picker.editor.is_some())
    }

    pub(super) fn new(
        language: Language,
        folders: Vec<PathBuf>,
        network: bool,
        grants: [bool; 2],
        permissions_only: bool,
        shortcuts: Shortcuts,
    ) -> Self {
        let cursor = if permissions_only {
            Control::Network
        } else if folders.is_empty() {
            Control::Add
        } else {
            Control::Primary
        };
        Self {
            motion: Default::default(),
            shadow: Default::default(),
            language,
            folders,
            network,
            network_edited: false,
            check_for_updates: true,
            updates_edited: false,
            automatic_caches: !permissions_only,
            caches_edited: false,
            grants,
            permissions_only,
            shortcuts,
            error: None,
            page: if permissions_only { Page::Network } else { Page::Library },
            services: false,
            cursor,
            picker: None,
            pick: None,
            language_bounds: Rc::default(),
            folder_rows: Default::default(),
            folders_scroll: ScrollHandle::new(),
            body_scroll: [ScrollHandle::new(), ScrollHandle::new()],
            focus: Rc::default(),
            mouse: false,
            anchor: None,
            entrance: Entrance::New,
            closing: None,
            leaving_picker: None,
        }
    }

    pub(super) fn update_shortcuts(&mut self, config: &Config) {
        self.shortcuts = Shortcuts::new(config);
    }

    pub(super) fn sync_network(&mut self, enabled: bool) {
        if self.closing.is_some() {
            return;
        }
        self.network = enabled;
        self.network_edited = false;
        if !enabled && self.page == Page::Network && !self.control_enabled(self.cursor) {
            self.cursor = Control::Network;
            self.focus.follow();
        }
    }

    /// An unchanged online draft must not overwrite a later refusal in the file.
    pub(super) fn requested_network(&self) -> bool {
        self.network && self.network_edited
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

    // A native chooser may finish after a page change or a new setup session.
    pub(super) fn begin_pick(&mut self) -> Option<Rc<()>> {
        if self.pick.is_some() || self.closing.is_some() || self.page != Page::Library {
            return None;
        }
        let ticket = Rc::new(());
        self.pick = Some(ticket.clone());
        Some(ticket)
    }

    pub(super) fn finish_pick(&mut self, ticket: &Rc<()>) -> bool {
        if self.pick.as_ref().is_some_and(|pending| Rc::ptr_eq(ticket, pending)) {
            self.pick = None;
            self.closing.is_none() && self.page == Page::Library
        } else {
            false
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

    fn focused(&self, control: Control) -> bool {
        self.picker.is_none() && self.cursor == control
    }

    fn pointer(&mut self, position: Point<Pixels>, pressed: bool) -> bool {
        if pressed {
            self.shortcuts.pending.clear();
        }
        let anchor = *self.anchor.get_or_insert(position);
        let moved = f32::from(position.x - anchor.x).hypot(f32::from(position.y - anchor.y));
        if !self.mouse && (pressed || moved >= 7.0) {
            self.mouse = true;
            return true;
        }
        false
    }

    fn back(&self) -> Option<Page> {
        (self.page == Page::Network && !self.permissions_only).then_some(Page::Library)
    }

    fn enter(&mut self, page: Page) {
        self.page = page;
        self.pick = None;
        self.body_scroll[page as usize].set_offset(Default::default());
        self.cursor = match page {
            Page::Network => Control::Network,
            Page::Library if self.services => Control::Services,
            Page::Library if self.folders.is_empty() => Control::Add,
            Page::Library => Control::Primary,
        };
        self.focus.follow();
    }

    fn can_continue(&self) -> bool {
        self.page == Page::Library || !self.services || self.network
    }

    fn updates_checked(&self) -> bool {
        self.network && self.check_for_updates
    }

    fn control_enabled(&self, control: Control) -> bool {
        use Control::*;
        match control {
            Add | Services | AutomaticCaches | Remove(_) => self.page == Page::Library,
            Network => self.page == Page::Network,
            Plugin(_) | CheckForUpdates => self.page == Page::Network && self.network,
            CustomCatalog => self.page == Page::Network && self.network && self.services,
            Primary => self.can_continue(),
            Language | Back | Skip => true,
        }
    }

    fn navigate(&mut self, key: Key, shift: bool) {
        use Control::*;
        let mut controls = vec![Language];
        match self.page {
            Page::Library => {
                controls.extend((0..self.folders.len()).map(Remove));
                controls.extend([Add, Services, AutomaticCaches]);
            }
            Page::Network => {
                controls.push(Network);
                let choices = [CheckForUpdates, Plugin(0), Plugin(1), CustomCatalog];
                controls.extend(choices.into_iter().filter(|&control| self.control_enabled(control)));
            }
        }
        let footer = controls.len();
        if self.back().is_some() {
            controls.push(Back);
        }
        controls.push(Skip);
        if self.can_continue() {
            controls.push(Primary);
        }
        let count = controls.len();
        let at = controls.iter().position(|control| *control == self.cursor).unwrap_or(count - 1);
        let next = forward(key, shift);
        let vertical = matches!(key, Key::Char('j' | 'k') | Key::Up | Key::Down);
        // Tab visits every action. Vertical motion goes directly between the
        // last enabled row and the primary action, skipping Back and Skip.
        let index = match key {
            Key::Home => 0,
            Key::End if !self.can_continue() => footer - 1,
            Key::End => count - 1,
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
            _ if !vertical && !next && matches!(self.cursor, Add | Services) => footer,
            _ if !vertical && !next && self.cursor == Network => footer,
            _ if !next => at.saturating_sub(1),
            _ if at + 1 == footer && !self.can_continue() => footer,
            _ if at + 1 == footer => count - 1,
            _ => at + 1,
        };
        self.cursor = controls[index];
        self.focus.follow();
        match self.cursor {
            Remove(row) => self.folders_scroll.scroll_to_item(self.folder_rows.item(row)),
            Language => self.body_scroll[self.page as usize].set_offset(Default::default()),
            _ => {}
        }
    }

    fn activate(&mut self, control: Control) -> Option<Action> {
        if self.closing.is_some() || self.picker.is_some() || !self.control_enabled(control) {
            return None;
        }
        self.error = None;
        self.cursor = control;
        match control {
            Control::Language => self.open_picker(),
            Control::Services => {
                self.services = true;
                self.enter(Page::Network);
            }
            Control::AutomaticCaches => {
                self.automatic_caches ^= true;
                self.caches_edited = true;
            }
            Control::Add => return Some(Action::PickFolders),
            Control::Remove(index) => {
                self.folders.remove(index);
                self.cursor = if self.folders.is_empty() { Control::Add } else { Control::Primary };
                return Some(Action::SaveFolders);
            }
            Control::Network => {
                self.network = !self.network;
                self.network_edited = true;
            }
            Control::Plugin(index) => self.grants[index] ^= true,
            Control::CheckForUpdates => {
                self.check_for_updates ^= true;
                self.updates_edited = true;
            }
            Control::CustomCatalog => return Some(Action::Finish(Some(Catalog::Custom))),
            Control::Skip if matches!(self.entrance, Entrance::Reopen(_)) => return Some(Action::Close),
            Control::Skip => return Some(Action::Skip),
            Control::Back => {
                if let Some(page) = self.back() {
                    self.enter(page);
                }
            }
            Control::Primary => match self.page {
                Page::Library => {
                    self.services = false;
                    self.enter(Page::Network);
                }
                Page::Network => return Some(Action::Finish(self.services.then_some(Catalog::Official))),
            },
        }
        None
    }

    fn open_picker(&mut self) {
        self.leaving_picker = None;
        self.picker = Some(Picker::new(self.language));
    }

    fn close_picker(&mut self) {
        self.leaving_picker = self.picker.take();
    }

    fn choose(&mut self, language: Language) -> Action {
        self.close_picker();
        self.language = language;
        self.focus.follow();
        Action::Language(language)
    }

    pub(super) fn folder_error(&mut self, error: String) {
        self.enter(Page::Library);
        self.error = Some(error);
    }

    fn reveal_hidden_focus(&self) -> bool {
        if let Some(picker) = &self.picker {
            let Some(row) = picker.scroll.bounds_for_item(picker.index) else { return false };
            let pane = picker.scroll.bounds();
            let offset = picker.scroll.offset().y;
            if row.top() + offset >= pane.top() - gpui::px(0.5)
                && row.bottom() + offset <= pane.bottom() + gpui::px(0.5)
            {
                return false;
            }
            picker.scroll.scroll_to_item(picker.index);
        } else if self.focus.hidden(self.cursor) {
            self.focus.follow();
        } else {
            return false;
        }
        true
    }

    fn key(&mut self, stroke: KeyStroke, repeat: bool, pointer: Point<Pixels>) -> Option<Action> {
        let KeyStroke { key, modifiers } = stroke;
        if self.closing.is_some() || !setup_control(stroke) || repeat && !moves_focus(key) {
            return None;
        }
        if key == Key::Escape && self.picker.is_none() && self.back().is_none() {
            return None;
        }
        self.mouse = false;
        self.anchor = Some(pointer);
        if repeat {
            self.motion.follow();
        }
        if let Some(picker) = &mut self.picker {
            match key {
                Key::Escape | Key::Char('g') => self.close_picker(),
                Key::Enter => {
                    let language = *picker.choices.get(picker.index)?;
                    return Some(self.choose(language));
                }
                _ => {
                    let old = picker.index;
                    picker.navigate(key, modifiers.shift);
                    if picker.index.abs_diff(old) > 1 {
                        self.motion.jump();
                    }
                }
            }
            return None;
        }
        match key {
            Key::Escape => {
                if let Some(page) = self.back() {
                    self.enter(page);
                }
                None
            }
            Key::Char('g') => {
                self.open_picker();
                None
            }
            Key::Enter => self.activate(self.cursor),
            _ => {
                self.navigate(key, modifiers.shift);
                None
            }
        }
    }
}

impl MainWindow {
    fn search_languages(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(picker) = self.welcome.as_mut().and_then(|state| state.picker.as_mut()) else { return };
        let prior = window.focused(cx);
        let input = cx.new(|cx| TextInput::new(honeyamp_i18n::tr("ui-search"), window, cx));
        input.update(cx, |input, cx| input.set_text(&picker.query, window, cx));
        cx.subscribe_in(&input, window, |this, input, event: &TextInputEvent, _, cx| {
            if *event == TextInputEvent::Changed
                && let Some(state) = this.welcome.as_mut()
                && let Some(picker) = state.picker.as_mut()
            {
                picker.filter(input.read(cx).text());
                state.motion.jump();
                cx.notify();
            }
        })
        .detach();
        window.focus(&input.read(cx).focus_handle(cx), cx);
        picker.editor = Some((input, prior));
        cx.notify();
    }

    // Keep requests for another dialog and commands that act on a hidden
    // selection in the palette. Language changes preview the same draft as g.
    pub(super) fn welcome_command(&mut self, command: &Command, window: &mut Window, cx: &mut Context<Self>) -> bool {
        use honeyamp_ui::command_palette::PaletteHint;

        let Some(setup) = &mut self.welcome else { return false };
        match command {
            Command::Language(language) => {
                let action = setup.choose(*language);
                self.close_command_line(window, cx);
                self.welcome_action(action, cx);
            }
            Command::Help(None) => self.toggle_key_help(window, cx),
            Command::CommandLine => self.open_palette(PaletteMode::Commands, window, cx),
            _ if super::setup::needs_setup_done(command) => {
                self.palette.set_message(PaletteHint::Error(honeyamp_i18n::tr("welcome-command-blocked").into()));
                self.show_palette(cx);
            }
            _ => return false,
        }
        true
    }

    pub(super) fn welcome_shortcut(
        &mut self,
        stroke: KeyStroke,
        alternate: Option<KeyStroke>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if let Some(state) = self.welcome.as_mut()
            && !state.editing_text()
            && state.closing.is_none()
            && let Some(shortcut) = state.shortcuts.read(stroke, alternate)
        {
            if let Shortcut::Open(mode) = shortcut {
                self.open_palette(mode, window, cx);
            }
            return true;
        }
        false
    }

    pub(super) fn welcome_key(
        &mut self,
        stroke: KeyStroke,
        alternate: Option<KeyStroke>,
        press: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let repeat = press.is_held;
        if !repeat && self.welcome_shortcut(stroke, alternate, window, cx) {
            return true;
        }
        if stroke == KeyStroke::plain(Key::Space) {
            return false;
        }
        if let Some(state) = self.welcome.as_mut()
            && let Some(picker) = &mut state.picker
        {
            if picker.editor.is_some() {
                match stroke.key {
                    Key::Escape | Key::Enter if repeat => return true,
                    Key::Enter | Key::Up | Key::Down | Key::Tab if picker.choices.is_empty() => return true,
                    Key::Escape | Key::Enter | Key::Up | Key::Down | Key::Tab => picker.blur(window, cx),
                    _ => return false,
                }
            } else if stroke == KeyStroke::plain(Key::Char('/')) {
                self.search_languages(window, cx);
                return true;
            }
        }
        if setup_control(stroke)
            && let Some(state) = self.welcome.as_mut()
        {
            let reveal = (moves_focus(stroke.key) || stroke.key == Key::Enter) && state.reveal_hidden_focus();
            if (super::navigation_key(stroke.key) || reveal) && honeyamp_ui::keyboard_cursor::show(window, cx) {
                state.motion.jump();
            }
            if reveal {
                cx.default_global::<crate::keyseq::ShortcutPress>().capture(&press.keystroke.key);
                cx.notify();
                return true;
            }
        }
        if let Some(state) = self.welcome.as_mut()
            && let Some(action) = state.key(stroke, repeat, window.mouse_position())
        {
            self.welcome_action(action, cx);
        }
        cx.notify();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{point, px};
    use honeyamp_core::keys::Modifiers;

    fn setup() -> Welcome {
        Welcome::new(Language::default(), vec![], false, [false; 2], false, Default::default())
    }

    fn press(state: &mut Welcome, key: Key) -> Option<Action> {
        state.key(KeyStroke::plain(key), false, Point::default())
    }

    #[test]
    fn setup_opens_just_the_palettes_shown_in_its_tips() {
        let mut shortcuts = Shortcuts::new(&Config::default());
        let key = |c| KeyStroke::plain(Key::Char(c));
        assert_eq!(shortcuts.hints[1].as_deref(), Some(":"));
        assert_eq!(shortcuts.hints[2].as_deref(), Some("?"));
        assert_eq!(shortcuts.read(key(':'), None), Some(Shortcut::Open(PaletteMode::Commands)));
        assert_eq!(shortcuts.read(key('Ж'), Some(key(':'))), Some(Shortcut::Open(PaletteMode::Commands)));
        assert_eq!(shortcuts.read(key('?'), None), Some(Shortcut::Open(PaletteMode::Keys)));
        for c in "gjklh/Lif".chars() {
            assert_eq!(shortcuts.read(key(c), None), None);
        }
    }

    #[test]
    fn setup_respects_custom_bindings_without_losing_its_controls() {
        let mut state = setup();
        let config = Config::from_toml(
            "[keymap.global]\n\":\" = \"\"\n\"?\" = \"\"\nzz = \"command-palette\"\nqr = \"help\"\n\
             [keymap.grid]\nj = \"help\"\ng = \"command-palette\"\n\"<Enter>\" = \"help\"\n",
        )
        .unwrap()
        .config;
        state.update_shortcuts(&config);
        let key = |c| KeyStroke::plain(Key::Char(c));
        assert_eq!(state.shortcuts.hints[1].as_deref().unwrap().replace(' ', ""), "zz");
        assert_eq!(state.shortcuts.hints[2].as_deref().unwrap().replace(' ', ""), "qr");
        for stroke in [key(':'), key('?'), key('j'), key('g'), KeyStroke::plain(Key::Enter)] {
            assert_eq!(state.shortcuts.read(stroke, None), None);
        }
        let read = |state: &mut Welcome, c| state.shortcuts.read(key(c), None);
        assert_eq!(read(&mut state, 'z'), Some(Shortcut::Pending));
        assert_eq!(read(&mut state, 'z'), Some(Shortcut::Open(PaletteMode::Commands)));
        assert_eq!(read(&mut state, 'q'), Some(Shortcut::Pending));
        state.pointer(Point::default(), true);
        assert_eq!(read(&mut state, 'r'), None);
        assert_eq!(read(&mut state, 'q'), Some(Shortcut::Pending));
        assert_eq!(state.shortcuts.read(KeyStroke::plain(Key::Escape), None), Some(Shortcut::Pending));
        assert_eq!(read(&mut state, 'r'), None);
        assert_eq!(read(&mut state, 'z'), Some(Shortcut::Pending));
        assert_eq!(read(&mut state, 'q'), Some(Shortcut::Pending));
        assert_eq!(read(&mut state, 'r'), Some(Shortcut::Open(PaletteMode::Keys)));
    }

    #[test]
    fn enter_only_acts_on_the_cursor_and_waits_for_a_fresh_press() {
        let mut state = setup();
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
        assert_eq!(state.cursor, Control::AutomaticCaches);
        assert!(state.automatic_caches);
        press(&mut state, Key::Enter);
        assert!(!state.automatic_caches);
        press(&mut state, Key::Up);
        assert_eq!(state.cursor, Control::Services);
        press(&mut state, Key::Up);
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
    fn only_the_current_folder_picker_can_add_music() {
        let mut state = setup();
        let first = state.begin_pick().unwrap();
        assert!(state.begin_pick().is_none());
        state.enter(Page::Network);
        assert!(state.begin_pick().is_none());
        state.enter(Page::Library);
        let second = state.begin_pick().unwrap();
        assert!(!state.finish_pick(&first));
        assert!(state.finish_pick(&second));
        assert!(!state.finish_pick(&second));
        let last = state.begin_pick().unwrap();
        state.closing = Some(Time(0.0));
        assert!(!state.finish_pick(&last));
    }

    #[test]
    fn external_changes_cannot_redirect_a_pending_removal() {
        let mut state = setup();
        state.enter(Page::Network);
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
        assert_eq!(state.cursor, Control::CheckForUpdates);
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
        assert_eq!(press(&mut state, Key::Enter), Some(Action::Finish(None)));
        assert_eq!(press(&mut state, Key::Escape), None);
        assert_eq!(state.page, Page::Library);
        assert_eq!(press(&mut state, Key::Escape), None);
        assert_eq!(state.page, Page::Library);
        press(&mut state, Key::Char('h'));
        assert_eq!(press(&mut state, Key::Enter), Some(Action::Skip));
    }

    #[test]
    fn daily_checks_default_on_when_online_and_ignore_offline_clicks() {
        let mut state = setup();
        state.enter(Page::Network);
        assert!(!state.updates_checked());
        assert_eq!(state.activate(Control::CheckForUpdates), None);
        assert_eq!(state.cursor, Control::Network);
        press(&mut state, Key::Tab);
        assert_eq!(state.cursor, Control::Back);
        press(&mut state, Key::Up);
        press(&mut state, Key::Enter);
        assert!(state.updates_checked());
        assert!(!state.updates_edited);
        press(&mut state, Key::Tab);
        assert_eq!(state.cursor, Control::CheckForUpdates);
        assert_eq!(press(&mut state, Key::Enter), None);
        assert!(state.updates_edited && !state.check_for_updates);
        assert_eq!(state.grants, [false; 2]);
        state.activate(Control::Network);
        state.activate(Control::Network);
        assert!(state.network && !state.updates_checked());
    }

    #[test]
    fn a_saved_decline_and_an_explicit_opt_in_survive_network_changes() {
        let mut state = setup();
        state.check_for_updates = false;
        state.activate(Control::Services);
        state.activate(Control::Network);
        assert!(!state.updates_checked() && !state.updates_edited);
        state.pointer(Point::default(), true);
        assert_eq!(state.activate(Control::CheckForUpdates), None);
        assert!(state.focused(Control::CheckForUpdates));
        assert!(state.updates_edited && state.updates_checked());
        state.sync_network(false);
        assert!(state.check_for_updates && !state.updates_checked());
        assert_eq!(state.activate(Control::CheckForUpdates), None);
        assert!(state.focused(Control::Network));
        state.sync_network(true);
        assert!(state.updates_checked() && state.updates_edited);
        press(&mut state, Key::Escape);
        state.activate(Control::Primary);
        assert!(state.updates_checked());
    }

    #[test]
    fn music_services_need_consent_but_not_folders_or_extra_grants() {
        let mut state = setup();
        press(&mut state, Key::Down);
        assert_eq!(state.cursor, Control::Services);
        assert_eq!(press(&mut state, Key::Enter), None);
        assert_eq!(state.page, Page::Network);
        assert_eq!(state.cursor, Control::Network);
        assert!(!state.can_continue());
        assert_eq!(state.activate(Control::Primary), None);
        assert!(!state.network);
        assert_eq!(state.key(KeyStroke::plain(Key::Enter), true, Point::default()), None);
        assert!(!state.network);
        press(&mut state, Key::Enter);
        assert!(state.network && state.can_continue());
        press(&mut state, Key::End);
        assert_eq!(press(&mut state, Key::Enter), Some(Action::Finish(Some(Catalog::Official))));
        assert!(state.services && state.folders.is_empty());
        assert_eq!(state.grants, [false; 2]);
    }

    #[test]
    fn back_restores_the_chosen_path_and_skip_never_opens_the_catalog() {
        let mut state = setup();
        state.activate(Control::Services);
        press(&mut state, Key::Escape);
        assert_eq!(state.cursor, Control::Services);
        state.activate(Control::Primary);
        assert_eq!(state.page, Page::Network);
        assert!(!state.services);
        assert!(state.can_continue());
        press(&mut state, Key::Escape);
        assert_eq!(state.cursor, Control::Add);
        state.activate(Control::Services);
        state.activate(Control::Network);
        assert_eq!(state.activate(Control::Skip), Some(Action::Skip));
        // Keep the labels still during the exit animation.
        assert!(state.services);
    }

    #[test]
    fn going_offline_in_another_window_disables_the_current_setup_action() {
        use Control::*;
        for control in [Plugin(0), Plugin(1), CheckForUpdates, CustomCatalog, Primary] {
            let mut state = setup();
            state.reopen(Time(0.0));
            state.activate(Services);
            state.activate(Network);
            assert!(state.requested_network());
            state.cursor = control;
            state.sync_network(false);
            assert!(!state.network);
            assert!(!state.can_continue());
            assert_eq!(state.cursor, Network);
            assert_eq!(state.activate(Primary), None);
            state.sync_network(true);
            assert!(state.network && !state.requested_network());
            assert!(state.can_continue());
        }
    }

    #[test]
    fn closing_reopened_setup_never_submits_the_draft_as_a_first_run_skip() {
        let mut state = setup();
        state.reopen(Time(0.0));
        assert_eq!(state.activate(Control::Skip), Some(Action::Close));
        state.activate(Control::Services);
        state.activate(Control::Network);
        state.activate(Control::Plugin(0));
        press(&mut state, Key::End);
        press(&mut state, Key::Left);
        assert_eq!(press(&mut state, Key::Enter), Some(Action::Close));
    }

    #[test]
    fn only_a_deliberate_choice_can_request_a_catalog() {
        let mut state = setup();
        state.activate(Control::Services);
        assert_eq!(state.activate(Control::CustomCatalog), None);
        state.activate(Control::Network);
        press(&mut state, Key::End);
        press(&mut state, Key::Up);
        assert_eq!(state.cursor, Control::CustomCatalog);
        assert_eq!(press(&mut state, Key::Enter), Some(Action::Finish(Some(Catalog::Custom))));
        state.activate(Control::Back);
        state.activate(Control::Primary);
        assert_eq!(state.activate(Control::CustomCatalog), None);
        assert_eq!(state.activate(Control::Primary), Some(Action::Finish(None)));
    }

    #[test]
    fn upgrade_never_asks_for_folders() {
        let mut state =
            Welcome::new(Language::default(), vec!["music".into()], false, [false; 2], true, Default::default());
        assert_eq!(press(&mut state, Key::Escape), None);
        assert_eq!(state.page, Page::Network);
        press(&mut state, Key::Down);
        press(&mut state, Key::Left);
        press(&mut state, Key::Left);
        assert_eq!(state.cursor, Control::Skip);
    }

    #[test]
    fn language_search_matches_native_names_and_codes_and_handles_empty_results() {
        let mut state = setup();
        press(&mut state, Key::Char('g'));
        let picker = state.picker.as_mut().unwrap();
        picker.filter(" РУСС ");
        let russian = Language::parse("ru").unwrap();
        assert_eq!(picker.choices, [russian]);
        picker.filter("RU");
        assert!(picker.choices.contains(&russian));
        picker.filter("missing");
        assert!(picker.choices.is_empty());
        assert_eq!(press(&mut state, Key::Down), None);
        assert_eq!(press(&mut state, Key::Enter), None);
        state.picker.as_mut().unwrap().filter("рус");
        assert_eq!(press(&mut state, Key::Enter), Some(Action::Language(russian)));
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
        assert_eq!(state.cursor, Control::Add);
        press(&mut state, Key::Char('g'));
        press(&mut state, Key::End);
        let last = Language::choices().last().unwrap();
        assert_eq!(press(&mut state, Key::Enter), Some(Action::Language(last)));
        assert!(state.picker.is_none());
    }

    #[test]
    fn choosing_folders_by_mouse_keeps_the_next_keyboard_action_visible() {
        let mut state = setup();
        assert!(state.pointer(Point::default(), true));
        assert_eq!(state.activate(Control::Add), Some(Action::PickFolders));
        assert_eq!(state.add_folders(vec!["album".into()]), Some(Action::SaveFolders));
        assert!(state.mouse && state.focused(Control::Primary));
        assert_eq!(press(&mut state, Key::Enter), None);
        assert!(state.focused(Control::Network));
        assert!(state.pointer(point(px(15.), px(60.)), false));
        assert!(state.focused(Control::Network));
        state.open_picker();
        assert!(!state.focused(Control::Network));
        state.close_picker();
        assert!(state.focused(Control::Network));
    }

    #[test]
    fn small_movements_leave_the_ring_and_the_first_key_moves_it_immediately() {
        let mut state = setup();
        assert!(!state.pointer(Point::default(), false));
        assert!(!state.pointer(point(px(3.0), px(4.0)), false));
        assert!(state.pointer(point(px(7.0), px(0.0)), false));
        assert_eq!(state.cursor, Control::Add);
        assert_eq!(press(&mut state, Key::Escape), None);
        assert!(state.mouse);
        state.enter(Page::Library);
        assert!(state.mouse);
        press(&mut state, Key::Down);
        assert!(!state.mouse);
        assert_eq!(state.cursor, Control::Services);
        assert!(state.pointer(Point::default(), true));
    }
}
