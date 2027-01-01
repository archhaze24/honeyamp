//! Settings are displayed from the active configuration. Edits go back through
//! the window, which refreshes the list only after the change succeeds.

mod catalog;
mod page;
mod plugins;
mod rows;
mod scroll;
mod session;
mod view;

pub(super) use view::section_icon;

use std::{cell::Cell, path::PathBuf, rc::Rc};

use gpui::{AppContext, Bounds, Context, Entity, FocusHandle, Focusable, Pixels, Window};
use honeyamp_core::config::{Config, Preference, PreferenceKind, SettingEdit, SettingValue};
use honeyamp_core::keys::{Key, KeyStroke};
use honeyamp_core::media_cache::CacheKind;
use honeyamp_i18n::tr;
use honeyamp_ui::motion::{Clock, Motion, Time, Tween};
use honeyamp_ui::text_input::{TextInput, TextInputEvent};

use super::{MainWindow, popup_motion::PopupMotion, welcome::Catalog};
use plugins::Review;
use rows::{Item, PluginTab, RowKey, Rows, raw};
pub(super) use scroll::Pane;

pub(super) enum Action {
    Close,
    Setup,
    OpenConfig,
    PickPlugin,
    ReloadPlugins,
    OpenService(String),
    PluginSetting(plugins::SettingEdit),
    Route(String, Option<String>),
    Catalog(Box<catalog::Job>),
    Plugin(Box<Review>),
    Edit(SettingEdit),
    Extra(String, Option<String>),
    PickFolders,
    Folders(Vec<PathBuf>),
    Permission(usize, bool),
    ClearCache(CacheKind),
    ResetAll,
}

pub(super) struct Extra {
    pub category: &'static str,
    pub key: String,
    pub kind: PreferenceKind,
    pub value: SettingValue,
    pub default: SettingValue,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Focus {
    Sidebar,
    Config,
    Search,
    Row,
    Edit,
}

#[derive(Clone, Copy)]
enum Event {
    Close,
    Search,
    Config,
    Section(usize),
    PluginTab(PluginTab),
    Back,
    InstallFile,
    Sections,
    MenuSearch,
    OpenSound(usize),
    Row(usize),
    Activate(usize),
    PickPath(usize),
    Author(usize),
    Access(usize),
    Reset(usize),
    Choose(usize),
    Dialog(usize),
    Cancel,
}

struct PreviousPage {
    section: String,
    query: String,
    tab: PluginTab,
    visible: Vec<Item>,
    scroll: Pane,
    motion: PopupMotion,
    account_motion: view::AccountMotion,
    direction: f32,
    started: Time,
    from: f32,
    start_offset: f32,
}

impl PreviousPage {
    // Negative values show the old page, positive values the new one.
    // Reversing mid-slide starts with the text currently on screen.
    fn progress(&self, now: Time) -> f32 {
        let duration = 0.125 * (1.0 - self.from);
        let t = (now.since(self.started) / duration.max(0.001)).clamp(0.0, 1.0);
        1.0 - (1.0 - self.from) * (1.0 - t).powi(2)
    }

    fn offset(&self, phase: f32) -> f32 {
        if phase < 0. {
            self.start_offset - self.direction * 9.0 * (phase - self.from)
        } else if self.from > 0. {
            self.start_offset * ((1.0 - phase) / (1.0 - self.from).max(f32::EPSILON))
        } else {
            self.direction * 9.0 * (1.0 - phase)
        }
    }
}

struct SearchOrigin {
    focus: Focus,
    cursor: Option<RowKey>,
    index: usize,
    scroll: Pane,
}

impl SearchOrigin {
    fn capture(rows: &Rows, visible: &[Item], index: usize, focus: Focus, scroll: &mut Pane) -> Self {
        // Even an empty query can scroll. A cloned pane would share the previous page's handle.
        let saved = std::mem::take(scroll);
        scroll.handle.set_offset(saved.handle.offset());
        Self { focus, cursor: rows.cursor(visible, index), index, scroll: saved }
    }

    fn restore(self, rows: &Rows, visible: &[Item], pinned: bool) -> (Focus, usize, Pane) {
        let Some(index) = rows.position(visible, self.cursor) else {
            // Enter after Esc must not activate a different row if the original disappeared.
            let focus = if self.focus == Focus::Row { Focus::Sidebar } else { self.focus };
            return (focus, 0, Pane::default());
        };
        if self.focus == Focus::Row {
            self.scroll.follow_page(index, !pinned);
            if pinned && self.index != index {
                self.scroll.preserve_row(self.index, index);
            }
        }
        (self.focus, index, self.scroll)
    }
}

enum FilterKey {
    Edit,
    Stay,
    Navigate,
}

struct Menu {
    index: usize,
    selected: Option<usize>,
    choices: Vec<String>,
    scroll: Pane,
    item: Option<Item>,
    unfiltered: Option<Vec<String>>,
    filtering: bool,
    query: String,
}

impl Menu {
    fn new(choices: Vec<String>, selected: Option<usize>, item: Option<Item>) -> Self {
        let index = selected.unwrap_or(0);
        let scroll = Pane::default();
        scroll.follow(index);
        let unfiltered =
            matches!(item, Some(Item::Scalar(Preference::Language) | Item::SoundPreset)).then(|| choices.clone());
        Self { index, selected, choices, scroll, item, unfiltered, filtering: false, query: String::new() }
    }

    fn filter(&mut self, query: &str) {
        let Some(all) = &self.unfiltered else { return };
        let current = self.selected.and_then(|i| all.get(i));
        self.query = query.into();
        let query = query.trim().to_lowercase();
        self.choices = all
            .iter()
            .filter(|choice| match self.item {
                Some(Item::SoundPreset) => choice.to_lowercase().contains(&query),
                _ => honeyamp_i18n::Language::parse(choice)
                    .is_some_and(|lang| super::welcome::language_matches(lang, &query)),
            })
            .cloned()
            .collect();
        self.index = self.choices.iter().position(|v| Some(v) == current).unwrap_or(0);
        self.scroll = Pane::default();
        self.scroll.follow(self.index);
    }

    fn filter_key(&self, key: Key) -> FilterKey {
        match key {
            Key::Escape => FilterKey::Navigate,
            Key::Enter | Key::Up | Key::Down | Key::Tab if self.choices.is_empty() => FilterKey::Stay,
            Key::Enter | Key::Up | Key::Down | Key::Tab => FilterKey::Navigate,
            _ => FilterKey::Edit,
        }
    }

    fn presentation(&self, state: &Settings) -> Option<(Bounds<Pixels>, Vec<String>)> {
        let Some(item) = self.item else {
            return Some((
                state.section_bounds.get(),
                self.choices.iter().map(|name| state.rows.title(name)).collect(),
            ));
        };
        let anchor = state.rows.get(item)?.bounds.get();
        let labels = self
            .choices
            .iter()
            .map(|option| match item {
                Item::Provider(_) => state.rows.provider_name(option),
                _ => state.rows.option_label(item, option),
            })
            .collect();
        Some((anchor, labels))
    }

    fn selected_choice(&self, option: &str) -> bool {
        let all = self.unfiltered.as_ref().unwrap_or(&self.choices);
        self.selected.and_then(|i| all.get(i)).is_some_and(|v| v == option)
    }
}

struct FadingMenu {
    motion: PopupMotion,
    menu: Menu,
    anchor: Bounds<Pixels>,
    labels: Vec<String>,
}

struct PendingLogin {
    action: Option<String>,
    close_settings: bool,
}

enum Prompt {
    Plugin(Box<Review>),
    Permission(usize),
    Reset,
    ClearFolders,
    Folders(Vec<PathBuf>),
    AddLink,
    AddSource,
    Session(Box<session::Form>),
    Logout(session::Logout),
    Client { id: String, digest: [u8; 32], endpoint: String, secret: Entity<TextInput>, login: Option<PendingLogin> },
    RemoveSource(String),
    RemoveLink(String),
}

#[derive(Default)]
struct Feedback {
    text: Option<String>,
    height: Rc<Cell<Pixels>>,
    amount: f32,
}

impl Feedback {
    fn update(&mut self, message: Option<&String>, amount: f32) {
        self.amount = amount;
        if (message.is_some() || amount == 0.) && self.text.as_ref() != message {
            self.text = message.cloned();
        }
    }
}

struct Dialog {
    feedback: Feedback,
    missing_link: bool,
    technical: bool,
    technical_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    prompt: Prompt,
    index: usize,
    scroll: Pane,
}

impl Prompt {
    fn field_count(&self) -> usize {
        match self {
            Self::Session(form) => form.fields.len(),
            Self::AddLink | Self::AddSource | Self::Client { .. } => 2,
            _ => 0,
        }
    }

    fn author(&self) -> Option<&honeyamp_plugins::Manifest> {
        match self {
            Self::Plugin(review) => Some(&review.manifest),
            Self::Permission(i) => Some(honeyamp_core::net::bundled_provider(*i == 1)),
            _ => None,
        }
    }

    fn author_url(&self) -> Option<&str> {
        self.author()?.author_link.as_deref()
    }
}

impl Dialog {
    // The title and introduction share the first child. Interactive body
    // rows follow in keyboard order. The action buttons stay outside the pane.
    fn reveal(&self) {
        match &self.prompt {
            Prompt::Folders(folders) => self.scroll.follow(self.index.min(folders.len()) + 1),
            Prompt::Plugin(review) if review.is_details() && self.index + 1 == self.cancel() => self.scroll.follow(1),
            Prompt::Plugin(_) | Prompt::Permission(_) if self.index == 0 => self.scroll.follow(0),
            Prompt::Plugin(_) => {}
            Prompt::Session(form) => self.scroll.follow(self.index.min(form.fields.len() - 1) + 1),
            Prompt::AddLink | Prompt::AddSource | Prompt::Client { .. } => self.scroll.follow(self.index.min(2) + 1),
            _ if self.index == 0 => self.scroll.handle.set_offset(Default::default()),
            _ => self.scroll.handle.set_offset(-self.scroll.handle.max_offset()),
        }
    }

    // A package can be much taller than the pane. Its author link and
    // disclosure button each have their own measured target inside the body.
    fn scroll_target(&self) -> Option<usize> {
        match &self.prompt {
            _ if self.index == 0 && self.prompt.author_url().is_some() => Some(0),
            Prompt::Plugin(review) if review.is_details() && self.index + 1 == self.cancel() => Some(1),
            Prompt::Folders(folders) if self.index <= folders.len() => Some(self.index + 1),
            prompt if self.index < prompt.field_count() => Some(self.index + 1),
            _ => None,
        }
    }

    fn close_only(&self) -> bool {
        match &self.prompt {
            Prompt::Plugin(review) => review.is_details(),
            Prompt::Logout(logout) => logout.mode == session::LogoutMode::Expired,
            _ => false,
        }
    }

    fn offers_keep(&self) -> bool {
        matches!(&self.prompt, Prompt::Logout(logout) if logout.mode == session::LogoutMode::Choose)
    }

    fn button_count(&self) -> usize {
        if self.close_only() {
            self.cancel() + 1
        } else if self.offers_keep() {
            3
        } else {
            self.cancel() + 2
        }
    }

    fn cancel(&self) -> usize {
        match &self.prompt {
            Prompt::Folders(folders) => folders.len() + 1,
            Prompt::Plugin(review) => {
                usize::from(self.prompt.author_url().is_some())
                    + usize::from(review.install_choice().is_some() || review.is_details())
            }
            prompt if prompt.author_url().is_some() => 1,
            prompt => prompt.field_count(),
        }
    }
}

pub(super) struct Settings {
    cache_usage: Option<honeyamp_core::media_cache::CacheUsage>,
    cache_busy: bool,
    cache_refresh: bool,
    client_check: u64,
    account_reads: std::collections::BTreeMap<String, plugins::AccountRead>,
    account_jobs: std::collections::BTreeMap<String, u64>,
    history: Vec<page::Origin>,
    pub(super) original: Config,
    pub(super) error: Option<String>,
    feedback: Feedback,
    legend_height: Rc<Cell<Pixels>>,
    card: Entity<view::SettingsCard>,
    shadow: honeyamp_ui::theme::SoftShadow,
    account_motion: view::AccountMotion,
    rows: Rows,
    working: Option<plugins::Job>,
    downloading: Option<catalog::Pending>,
    prepared: Option<catalog::Prepared>,
    from_setup: bool,
    connect_after_setup: bool,
    section: String,
    visible: Vec<Item>,
    index: usize,
    focus: Focus,
    after_edit: Focus,
    before_search: Option<SearchOrigin>,
    keyboard_pointer: Rc<Cell<Option<gpui::Point<Pixels>>>>,
    handle: FocusHandle,
    prior: Option<FocusHandle>,
    query: String,
    input: Entity<TextInput>,
    link_url: Entity<TextInput>,
    menu: Option<Menu>,
    dialog: Option<Dialog>,
    fading_menu: Option<FadingMenu>,
    fading_dialog: Option<(Dialog, PopupMotion)>,
    section_bounds: Rc<Cell<Bounds<Pixels>>>,
    sidebar: Pane,
    scroll: Pane,
    motion: PopupMotion,
    hovered: Rc<Cell<Option<(&'static str, usize)>>>,
    opened: Option<Time>,
    pub(super) previous_exit: Option<Exit>,
    previous: Option<PreviousPage>,
    pub(super) closing: Option<Time>,
    picker_generation: u64,
}

// A fresh Settings page can reverse a dismissal without keeping old controls or drafts.
#[derive(Clone, Copy)]
pub(super) struct Exit {
    opacity: Tween,
    top: f32,
}

const DISMISS: Motion = Motion { moves: true, ..Motion::CARD_HIDE };

fn entrance(clock: &Clock, start: Time, now: Time, setup: bool, previous: Option<Exit>) -> (f32, f32) {
    let progress = clock.tween_at(start, 0.0, 1.0, Motion::REFLOW).value(now);
    let remaining = 1.0 - progress;
    if setup {
        // Let the outgoing setup labels fade before the catalog text appears.
        let shown = (progress * 2.0 - 1.0).max(0.0);
        return (shown, 9.0 * (1.0 - shown));
    }
    if let Some(exit) = previous.filter(|exit| !exit.opacity.done(start)) {
        let from = exit.opacity.value(start);
        return (from + (1.0 - from) * progress, exit.top * remaining);
    }
    (progress, 9.0 * remaining)
}

fn closes_settings(KeyStroke { key, modifiers }: KeyStroke) -> bool {
    key == Key::Char(',') && (modifiers.ctrl || modifiers.cmd) && !modifiers.shift && !modifiers.alt
}

fn card_width(viewport: f32) -> f32 {
    (viewport - 20.0).clamp(1.0, 865.0)
}

fn narrow(viewport: f32) -> bool {
    card_width(viewport) < 590.0
}

fn destination(at: usize, count: usize, key: Key, shift: bool) -> usize {
    if count == 0 {
        return 0;
    }
    match key {
        Key::Home => 0,
        Key::End => count - 1,
        Key::Up | Key::Left | Key::Char('k' | 'h') => (at + count - 1) % count,
        Key::Tab if shift => (at + count - 1) % count,
        _ => (at + 1) % count,
    }
}

impl Settings {
    fn entrance_at(&self, clock: &Clock, now: Time) -> (f32, f32) {
        entrance(clock, self.opened.unwrap_or(now), now, self.from_setup, self.previous_exit)
    }

    pub(super) fn reviewing_grants(&self) -> bool {
        matches!(
            self.dialog.as_ref().map(|d| &d.prompt),
            Some(
                Prompt::Plugin(_)
                    | Prompt::Permission(_)
                    | Prompt::AddSource
                    | Prompt::Client { .. }
                    | Prompt::Session(_)
            )
        )
    }

    pub(super) fn new(
        config: &Config,
        grants: Option<[bool; 2]>,
        extras: Vec<Extra>,
        window: &mut Window,
        cx: &mut Context<MainWindow>,
    ) -> Self {
        let rows = Rows::new(config, grants, extras);
        let section = "general";
        let visible = rows.visible(section, "");
        let prior = window.focused(cx);
        let handle = cx.focus_handle();
        window.focus(&handle, cx);
        let input = cx.new(|cx| TextInput::new("", window, cx));
        let link_url = cx.new(|cx| TextInput::new("", window, cx));
        cx.subscribe_in(&input, window, |this, input, event: &TextInputEvent, _, cx| {
            if let Some(state) = &mut this.settings
                && *event == TextInputEvent::Changed
            {
                if let Some(menu) = state.menu.as_mut().filter(|m| m.filtering) {
                    menu.filter(input.read(cx).text());
                    state.motion.jump();
                    cx.notify();
                    return;
                }
                if state.dialog.is_some() || state.focus == Focus::Edit {
                    state.draft_changed();
                } else if state.focus == Focus::Search {
                    state.query = input.read(cx).text().into();
                    state.update_list();
                }
                cx.notify();
            }
        })
        .detach();
        cx.subscribe(&link_url, |this, _, event: &TextInputEvent, cx| {
            if *event == TextInputEvent::Changed
                && let Some(state) = &mut this.settings
                && state.dialog.is_some()
            {
                state.draft_changed();
                cx.notify();
            }
        })
        .detach();
        Self {
            rows,
            cache_usage: None,
            cache_busy: false,
            cache_refresh: false,
            client_check: 0,
            account_reads: Default::default(),
            account_jobs: Default::default(),
            history: Vec::new(),
            original: config.clone(),
            section: section.into(),
            visible,
            prior,
            handle,
            input,
            link_url,
            error: None,
            feedback: Feedback::default(),
            legend_height: Rc::default(),
            card: view::SettingsCard::bind(cx),
            shadow: Default::default(),
            account_motion: view::AccountMotion::default(),
            index: 0,
            focus: Focus::Sidebar,
            after_edit: Focus::Row,
            before_search: None,
            keyboard_pointer: Rc::default(),
            query: String::new(),
            menu: None,
            dialog: None,
            fading_menu: None,
            fading_dialog: None,
            working: None,
            downloading: None,
            prepared: None,
            from_setup: false,
            connect_after_setup: false,
            section_bounds: Rc::default(),
            sidebar: Pane::default(),
            scroll: Pane::default(),
            motion: PopupMotion::default(),
            hovered: Rc::default(),
            opened: None,
            previous_exit: None,
            previous: None,
            closing: None,
            picker_generation: 0,
        }
    }

    pub(super) fn update_cache(&mut self, clear: Option<CacheKind>, cx: &mut Context<MainWindow>) {
        if self.cache_busy {
            self.cache_refresh |= clear.is_none();
            return;
        }
        let Some(cache) = crate::player::with(cx, |p, _| p.media_cache()) else { return };
        self.cache_busy = true;
        let handle = self.handle.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    match clear {
                        Some(kind) => cache.clear(kind).map(|()| None),
                        None => cache.usage().map(Some),
                    }
                })
                .await;
            this.update(cx, |this, cx| {
                // Refresh the library before reading the size, even if Settings closed.
                let cleared = matches!(result, Ok(None));
                if cleared && clear != Some(CacheKind::Metadata) {
                    this.audio_cache_changed(cx);
                }
                let Some(view) = this.settings.as_mut() else { return };
                if view.handle != handle {
                    if cleared {
                        view.update_cache(None, cx);
                    }
                    return;
                }
                view.cache_busy = false;
                match result {
                    Ok(Some(usage)) => view.cache_usage = Some(usage),
                    Ok(None) => view.cache_refresh = true,
                    Err(error) => view.error = Some(error.to_string()),
                }
                if std::mem::take(&mut view.cache_refresh) {
                    view.update_cache(None, cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    // The tray and CLI can change this while an unrelated field is being edited.
    pub(super) fn set_launch_at_login(&mut self, on: bool) {
        let Some(field) =
            self.rows.fields.iter_mut().find(|f| matches!(f.item, Item::Extra(_)) && f.key == "launch-at-login")
        else {
            return;
        };
        if field.checked() == on {
            return;
        }
        field.value = SettingValue::Bool(on);
        self.refresh_modified();
    }

    pub(super) fn set_network(&mut self, on: bool) {
        if self.original.network.enabled == on {
            return;
        }
        self.original.network.enabled = on;
        if !on {
            self.prepared = None;
        }
        self.rows.set_network(on);
        self.refresh_modified();
        self.refresh_steps();
    }

    fn refresh_modified(&mut self) {
        if self.section == "modified" {
            let cursor = self.rows.cursor(&self.visible, self.index);
            if self.reselect_item(cursor).is_none() && self.focus == Focus::Row {
                self.focus = Focus::Sidebar;
            }
        }
    }

    pub(super) fn refresh(&mut self, config: &Config, grants: Option<[bool; 2]>, extras: Vec<Extra>) {
        let cursor = self.rows.cursor(&self.visible, self.index);
        let installed = std::mem::take(&mut self.rows.installed);
        let sources = std::mem::take(&mut self.rows.sources);
        let selections = std::mem::take(&mut self.rows.selections);
        let accounts = std::mem::take(&mut self.rows.accounts);
        let unavailable = std::mem::take(&mut self.rows.unavailable);
        let tab = self.rows.plugin_tab;
        self.rows = Rows::new(config, grants, extras);
        self.rows.plugin_tab = tab;
        self.rows.selections = selections;
        self.rows.set_plugins(installed);
        self.rows.accounts = accounts;
        self.rows.unavailable = unavailable;
        self.rows.sources = sources;
        if !config.network.enabled {
            self.prepared = None;
        }
        self.original = config.clone();
        self.error = None;
        self.dismiss_dialog();
        self.reselect_item(cursor);
    }

    fn reselect(&mut self) {
        self.reselect_item(self.rows.cursor(&self.visible, self.index));
    }

    fn reselect_item(&mut self, cursor: Option<RowKey>) -> Option<usize> {
        self.previous = None;
        if !self.history.is_empty()
            && !self.rows.sections.contains(&self.section)
            && !rows::PLUGINS.contains(&self.section.as_str())
            && self.rows.page_entry(&self.section).is_none()
        {
            self.menu = None;
            self.back(None);
            return None;
        }
        if self.history.is_empty() && !self.rows.sections.contains(&self.section) {
            self.section = "plugins".into();
            self.menu = None;
            self.sidebar.follow(self.section_index());
        }
        self.visible = self.rows.visible(&self.section, &self.query);
        let step = matches!(cursor, Some(RowKey::Fixed(Item::Step(_))));
        let position = self.rows.position(&self.visible, cursor);
        self.index =
            position.unwrap_or_else(|| if step { 0 } else { self.index.min(self.visible.len().saturating_sub(1)) });
        if self.focus == Focus::Row {
            if self.visible.is_empty() {
                self.focus = Focus::Sidebar;
            } else {
                self.reveal();
            }
        }
        position
    }

    pub(super) fn add_folders(&mut self, paths: Vec<PathBuf>) {
        if let Some(dialog) = &mut self.dialog
            && let Prompt::Folders(folders) = &mut dialog.prompt
        {
            for path in paths {
                if !folders.contains(&path) {
                    folders.push(path);
                }
            }
            dialog.index = folders.len() + 2;
            dialog.reveal();
        }
    }

    pub(super) fn editing_text(&self) -> bool {
        self.menu.as_ref().is_some_and(|m| m.filtering)
            || matches!(self.focus, Focus::Search | Focus::Edit)
            || self.dialog.as_ref().is_some_and(|d| d.index < d.prompt.field_count())
    }

    pub(super) fn plugin_input(&self) -> Option<Entity<TextInput>> {
        if self.closing.is_some() {
            return None;
        }
        if let Some(dialog) = &self.dialog {
            return match (&dialog.prompt, dialog.index) {
                (Prompt::AddLink, 0) => Some(self.input.clone()),
                (Prompt::AddLink, 1) => Some(self.link_url.clone()),
                _ => None,
            };
        }
        if let Some(menu) = &self.menu {
            return menu.filtering.then(|| self.input.clone());
        }
        matches!(self.focus, Focus::Search | Focus::Edit).then(|| self.input.clone())
    }

    pub(super) fn discover_plugins(&mut self, choice: Catalog, window: &mut Window, cx: &mut Context<MainWindow>) {
        self.from_setup = true;
        self.section = "plugins".into();
        self.rows.plugin_tab = PluginTab::Catalog;
        self.update_list();
        self.sidebar.follow(self.section_index());
        self.select(0);
        match choice {
            Catalog::Official => self.connect_after_setup = true,
            Catalog::Custom => self.add_source(window, cx),
        }
    }

    fn add_source(&mut self, window: &mut Window, cx: &mut Context<MainWindow>) {
        self.prompt(Prompt::AddSource, 0);
        self.link_url.update(cx, |input, cx| input.set_text("", window, cx));
        self.edit_input("", window, cx);
    }

    fn update_list(&mut self) {
        self.visible = self.rows.visible(&self.section, &self.query);
        self.index = 0;
        self.scroll = Pane::default();
    }

    fn section_index(&self) -> usize {
        self.rows.sections.iter().position(|name| name == self.menu_section()).unwrap_or_default()
    }

    fn sidebar_index(&self) -> usize {
        if self.focus == Focus::Config { self.rows.sections.len() } else { self.section_index() }
    }

    fn scroll_index(&self) -> usize {
        // Plugin tabs stay pinned above the list. Other pages scroll their title.
        let title = self.section != "plugins" || !self.query.trim().is_empty();
        self.index + usize::from(title)
    }

    fn reveal(&self) {
        if self.visible.get(self.index) == Some(&Item::AddPlugin) {
            self.scroll.manual();
        } else {
            self.scroll.follow_page(self.index, self.section != "plugins" || !self.query.trim().is_empty());
        }
    }

    fn select(&mut self, index: usize) {
        if index < self.visible.len() {
            self.index = index;
            self.focus = Focus::Row;
            self.reveal();
        }
    }

    fn prompt(&mut self, prompt: Prompt, index: usize) {
        let mut dialog = Dialog {
            feedback: Default::default(),
            missing_link: false,
            technical: false,
            technical_bounds: Rc::default(),
            prompt,
            index,
            scroll: Pane::default(),
        };
        if matches!(dialog.prompt, Prompt::Plugin(_) | Prompt::Permission(_)) {
            dialog.index = dialog.cancel();
        }
        dialog.reveal();
        self.dialog = Some(dialog);
    }

    fn edit_input(&self, value: &str, window: &mut Window, cx: &mut Context<MainWindow>) {
        self.input.update(cx, |input, cx| input.set_selected_text(value, window, cx));
        let focus = self.input.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
    }

    fn dismiss_menu(&mut self) {
        if let Some(menu) = self.menu.take()
            && let Some((anchor, labels)) = menu.presentation(self)
        {
            self.fading_menu = Some(FadingMenu { motion: self.motion.snapshot(), menu, anchor, labels });
        }
    }

    fn dismiss_dialog(&mut self) {
        if let Some(dialog) = self.dialog.take() {
            self.fading_dialog = Some((dialog, self.motion.snapshot()));
        }
    }

    fn draft_changed(&mut self) {
        self.error = None;
        if let Some(dialog) = &self.dialog {
            dialog.reveal();
        } else if self.focus == Focus::Edit {
            self.reveal();
        }
    }

    fn activate(&mut self, index: usize, window: &mut Window, cx: &mut Context<MainWindow>) -> Option<Action> {
        let item = *self.visible.get(index)?;
        if self.plugin_edit_busy(item) {
            return None;
        }
        match item {
            Item::Official if self.working.is_none() => {
                return Some(Action::Catalog(Box::new(catalog::Job::official())));
            }
            Item::PluginClient(i) if self.working.is_none() => {
                let plugin = self.rows.installed.get(i)?;
                let prompt = Prompt::Client {
                    id: plugin.manifest.id.clone(),
                    digest: plugin.digest,
                    endpoint: plugin.manifest.account.as_ref()?.token_url.clone(),
                    secret: cx.new(|cx| TextInput::new_secret(window, cx)),
                    login: None,
                };
                self.prompt(prompt, 0);
                self.edit_input("", window, cx);
            }
            Item::AddSource if self.working.is_none() => self.add_source(window, cx),
            Item::RefreshSource(n) if self.working.is_none() => {
                let source = self.rows.sources.get(n)?;
                return Some(Action::Catalog(Box::new(catalog::Job::Refresh(source.id.clone(), source.url.clone()))));
            }
            Item::Release(n, j) => return self.download(n, j),
            Item::RemoveSource(n) if self.working.is_none() => {
                self.prompt(Prompt::RemoveSource(self.rows.sources.get(n)?.id.clone()), 0)
            }
            Item::AddPlugin if self.working.is_none() => return Some(Action::PickPlugin),
            Item::Plugin(i) if self.working.is_none() => {
                let section = format!("plugin:{}", self.rows.installed.get(i)?.manifest.id);
                self.select(index);
                self.show_page(section, cx);
            }
            Item::Bundled(i) => {
                self.select(index);
                self.show_page(rows::PLUGINS[i].into(), cx);
            }
            Item::Step(step) => {
                self.select(index);
                return self.step(step, window, cx);
            }
            Item::Setup => return Some(Action::Setup),
            Item::ClearCache(kind) => return Some(Action::ClearCache(kind)),
            Item::ResetAll => self.prompt(Prompt::Reset, 0),
            Item::Folders => self.prompt(Prompt::Folders(self.rows.folders.clone()), self.rows.folders.len()),
            Item::Permission(i) | Item::BundledDetails(i) => {
                self.select(index);
                self.prompt(Prompt::Permission(i), 0);
            }
            _ => {
                let field = self.rows.get(item)?;
                match field.kind {
                    PreferenceKind::Choice(choices) => {
                        let (choices, current) = if item == Item::SoundPreset {
                            if crate::sound::external(cx) {
                                return None;
                            }
                            (crate::sound::profiles(cx), crate::sound::selected(cx).unwrap_or_default())
                        } else {
                            (self.rows.choices(item, choices), raw(&field.value))
                        };
                        let selected = choices.iter().position(|s| *s == current);
                        self.reveal();
                        self.menu = Some(Menu::new(choices, selected, Some(item)));
                    }
                    PreferenceKind::Toggle => return self.change(Some((!field.checked()).to_string())),
                    _ if field.key == "link-add" => {
                        self.prompt(Prompt::AddLink, 0);
                        self.link_url.update(cx, |input, cx| input.set_text("", window, cx));
                        self.edit_input("", window, cx);
                    }
                    _ if field.key.starts_with("link-remove:") => self.prompt(Prompt::RemoveLink(field.key.clone()), 0),
                    _ => {
                        self.after_edit = self.focus;
                        self.focus = Focus::Edit;
                        self.reveal();
                        self.edit_input(&raw(&field.value), window, cx);
                    }
                }
            }
        }
        None
    }

    fn plugin_edit_busy(&mut self, item: Item) -> bool {
        if self.working.is_some()
            && matches!(
                item,
                Item::PluginSetting(..) | Item::PluginClient(_) | Item::Provider(_) | Item::Step(_) | Item::Plugin(_)
            )
        {
            self.error = Some(tr("plugins-busy").into());
            return true;
        }
        false
    }

    fn select_preset(&self, name: String, cx: &mut Context<MainWindow>) {
        // Applying a preset can refresh the main window while Settings has it borrowed.
        let entity = cx.weak_entity();
        let handle = self.handle.clone();
        cx.defer(move |cx| {
            if let Err(error) = crate::sound::select(&name, cx) {
                let _ = entity.update(cx, |main, cx| {
                    if let Some(state) = main.settings.as_mut().filter(|s| s.handle == handle) {
                        state.error = Some(error);
                        cx.notify();
                    }
                });
            }
        });
    }

    fn change(&mut self, value: Option<String>) -> Option<Action> {
        let item = *self.visible.get(self.index)?;
        if self.plugin_edit_busy(item) {
            return None;
        }
        let field = self.rows.get(item)?;
        match self.rows.change(field, value) {
            Ok(action) => Some(action),
            Err(_) => {
                self.error = Some(tr("settings-invalid").into());
                None
            }
        }
    }

    fn dialog_action(&mut self, index: usize, window: &mut Window, cx: &mut Context<MainWindow>) -> Option<Action> {
        let dialog = self.dialog.as_mut()?;
        let cancel = dialog.cancel();
        if index == cancel {
            return self.event(Event::Cancel, window, cx);
        }
        if index == 0
            && let Some(url) = dialog.prompt.author_url()
        {
            cx.open_url(url);
            return None;
        }
        if index + 1 == cancel && matches!(&dialog.prompt, Prompt::Plugin(r) if r.is_details()) {
            dialog.technical = !dialog.technical;
            dialog.index = index;
            dialog.reveal();
            return None;
        }
        let mut action = None;
        match &mut dialog.prompt {
            Prompt::Folders(folders) if index < cancel => {
                if index == folders.len() {
                    return Some(Action::PickFolders);
                }
                folders.remove(index);
                dialog.index = index;
                dialog.reveal();
                return None;
            }
            Prompt::Folders(folders) if index > cancel => action = Some(Action::Folders(folders.clone())),
            Prompt::Permission(i) if index > cancel => {
                let grant = self.rows.get(Item::Permission(*i))?.checked();
                action = Some(Action::Permission(*i, !grant));
            }
            Prompt::Plugin(review) if review.install_choice().is_some() && index + 1 == cancel => {
                review.toggle_install_choice();
                dialog.index = index;
                dialog.reveal();
                return None;
            }
            Prompt::Plugin(review) if index > cancel => {
                if review.remaining() > 0 || self.working.is_some() {
                    return None;
                }
                if review.is_details() {
                    return None;
                }
                let review = review.clone();
                self.dismiss_dialog();
                return Some(Action::Plugin(review));
            }
            Prompt::Reset if index > cancel => action = Some(Action::ResetAll),
            Prompt::ClearFolders if index > cancel => action = Some(Action::Folders(Vec::new())),
            Prompt::RemoveLink(key) if index > cancel => action = Some(Action::Extra(key.clone(), None)),
            Prompt::Logout(_) => {
                self.finish_logout(index, cx);
                return None;
            }
            Prompt::Session(form) => {
                if self.working.is_some() {
                    return None;
                }
                if index < cancel {
                    window.focus(&form.fields[index].1.read(cx).focus_handle(cx), cx);
                    dialog.index = index;
                    dialog.reveal();
                    return None;
                }
                let values = match form.values(cx) {
                    Ok(values) => values,
                    Err((i, reason)) => {
                        self.error = Some(tr(reason).into());
                        window.focus(&form.fields[i].1.read(cx).focus_handle(cx), cx);
                        dialog.index = i;
                        dialog.reveal();
                        return None;
                    }
                };
                self.error = None;
                window.focus(&self.handle, cx);
                return Some(Action::PluginSetting(plugins::SettingEdit::Session {
                    id: form.id.clone(),
                    digest: form.digest,
                    values: Some(values),
                }));
            }
            Prompt::AddLink | Prompt::AddSource | Prompt::Client { .. } if index < cancel => {
                let input = match (&dialog.prompt, index) {
                    (_, 0) => &self.input,
                    (Prompt::Client { secret, .. }, _) => secret,
                    _ => &self.link_url,
                };
                window.focus(&input.read(cx).focus_handle(cx), cx);
                dialog.index = index;
                dialog.reveal();
                return None;
            }
            Prompt::RemoveSource(id) if index > cancel => {
                let job = catalog::Job::Remove(id.clone());
                self.dismiss_dialog();
                return Some(Action::Catalog(Box::new(job)));
            }
            Prompt::Client { id, digest, secret, .. } if index > cancel => {
                if self.working.is_some() {
                    self.error = Some(tr("plugins-busy").into());
                    return None;
                }
                let Some(client) = honeyamp_core::net::account::Client::new(
                    self.input.read(cx).text().trim().to_owned(),
                    secret.read(cx).secret()?.to_owned(),
                ) else {
                    self.error = Some(tr("settings-invalid").into());
                    return None;
                };
                let edit = plugins::SettingEdit::Client { id: id.clone(), digest: *digest, client };
                // The keyring or registry can fail. Keep both drafts for a retry.
                window.focus(&self.handle, cx);
                return Some(Action::PluginSetting(edit));
            }
            Prompt::AddSource if index > cancel => {
                let url = self.input.read(cx).text().trim();
                let key = self.link_url.read(cx).text().trim();
                let Some(job) = catalog::connect(url, key) else {
                    self.error = Some(tr("plugins-source-invalid").into());
                    return None;
                };
                if !super::setup::plugin_network(cx).allowed() {
                    self.error = Some(tr("plugins-source-offline").into());
                    return None;
                }
                self.dismiss_dialog();
                return Some(Action::Catalog(Box::new(job)));
            }
            Prompt::AddLink if index > cancel => {
                let label = self.input.read(cx).text().trim();
                let url = self.link_url.read(cx).text().trim();
                if label.is_empty() || url.is_empty() {
                    let missing = usize::from(!label.is_empty());
                    self.dialog_action(missing, window, cx);
                    self.error = Some(tr("plugins-web-required").into());
                    return None;
                }
                action = Some(Action::Extra("link-add".into(), Some(format!("{label}\n{url}"))));
            }
            _ => {}
        }
        // Keep drafts while saving. A failed edit leaves the user in the
        // prompt, with both the original text and the validation error.
        if action.is_none() {
            self.dismiss_dialog();
            window.focus(&self.handle, cx);
        }
        action
    }

    fn event(&mut self, event: Event, window: &mut Window, cx: &mut Context<MainWindow>) -> Option<Action> {
        if self.closing.is_some() {
            return None;
        }
        self.picker_generation += 1;
        self.error = None;
        if !matches!(event, Event::Dialog(_)) {
            window.focus(&self.handle, cx);
        }
        match event {
            Event::Access(index) => {
                if let Some(Item::Bundled(i) | Item::Permission(i) | Item::BundledDetails(i)) = self.visible.get(index)
                {
                    self.prompt(Prompt::Permission(*i), 0);
                } else if self.has_permissions() && !self.plugin_edit_busy(Item::Step(page::Step::Details)) {
                    return self.step(page::Step::Details, window, cx);
                }
            }
            Event::Author(index) => {
                let manifest = match self.visible.get(index)? {
                    Item::Plugin(i) => &self.rows.installed.get(*i)?.manifest,
                    Item::Step(_) | Item::PluginSetting(..) | Item::PluginClient(_) if self.query.trim().is_empty() => {
                        &self.rows.page_entry(&self.section)?.manifest
                    }
                    Item::Bundled(i) | Item::Permission(i) | Item::BundledDetails(i) => {
                        honeyamp_core::net::bundled_provider(*i == 1)
                    }
                    _ => return None,
                };
                if let Some(url) = manifest.author_link.as_deref() {
                    cx.open_url(url)
                }
            }
            Event::Close => self.closing = Some(Clock::global(cx).now()),
            Event::OpenSound(_) => cx.defer(crate::sound::open),
            Event::MenuSearch => {
                let menu = self.menu.as_mut().filter(|m| m.unfiltered.is_some())?;
                menu.filtering = true;
                let query = menu.query.clone();
                self.edit_input(&query, window, cx);
            }
            Event::Search => {
                self.previous = None;
                let focus = if self.focus == Focus::Edit { self.after_edit } else { self.focus };
                self.before_search.get_or_insert_with(|| {
                    SearchOrigin::capture(&self.rows, &self.visible, self.index, focus, &mut self.scroll)
                });
                self.focus = Focus::Search;
                self.edit_input(&self.query, window, cx);
            }
            Event::Config => {
                self.focus = Focus::Config;
                return Some(Action::OpenConfig);
            }
            Event::Sections => {
                self.focus = Focus::Sidebar;
                self.menu = Some(Menu::new(self.rows.sections.clone(), Some(self.section_index()), None));
            }
            Event::Section(index) => {
                if self.sidebar_index().abs_diff(index) > 1 {
                    self.motion.jump();
                }
                if self.section != self.rows.sections[index] || !self.query.is_empty() {
                    let direction = if index < self.section_index() { -1.0 } else { 1.0 };
                    self.navigate(
                        self.rows.sections[index].clone(),
                        self.rows.plugin_tab,
                        String::new(),
                        direction,
                        cx,
                    );
                }
                self.history.clear();
                self.focus = Focus::Sidebar;
                self.before_search = None;
                self.sidebar.follow(index);
            }
            Event::Back => {
                self.back(Some(cx));
                self.check_account(cx);
            }
            Event::InstallFile => {
                if self.working.is_none() {
                    return Some(Action::PickPlugin);
                }
                self.error = Some(tr("plugins-busy").into());
            }
            Event::PluginTab(tab) => {
                if tab == self.rows.plugin_tab {
                    return None;
                }
                self.before_search = None;
                let direction = if (tab as usize) < self.rows.plugin_tab as usize { -1. } else { 1. };
                self.navigate("plugins".into(), tab, String::new(), direction, cx);
                if self.visible.is_empty() || self.focus != Focus::Row {
                    self.focus = Focus::Sidebar;
                }
            }
            Event::Row(index) => self.select(index),
            Event::Activate(index) => return self.activate(index, window, cx),
            Event::PickPath(index) => self.pick_path(index, cx),
            Event::Reset(index) => {
                let item = *self.visible.get(index)?;
                if self.rows.get(item)?.resettable() {
                    match item {
                        Item::Folders => self.prompt(Prompt::ClearFolders, 0),
                        Item::Permission(i) => self.prompt(Prompt::Permission(i), 0),
                        _ => return self.change(None),
                    }
                }
            }
            Event::Dialog(index) => return self.dialog_action(index, window, cx),
            Event::Choose(index) => {
                let menu = self.menu.as_ref()?;
                let choice = menu.choices.get(index)?.clone();
                let item = menu.item;
                self.dismiss_menu();
                let Some(item) = item else {
                    return self.event(Event::Section(index), window, cx);
                };
                if self.visible.get(self.index) != Some(&item) {
                    return None;
                }
                if item == Item::SoundPreset {
                    self.select_preset(choice, cx);
                    return None;
                }
                return self.change(Some(choice));
            }
            Event::Cancel => {
                if self.menu.is_some() {
                    self.dismiss_menu();
                    return None;
                }
                if let Some(dialog) = &self.dialog {
                    let close_settings = match &dialog.prompt {
                        Prompt::Logout(_) => {
                            self.finish_logout(dialog.cancel(), cx);
                            return None;
                        }
                        Prompt::Session(form) => {
                            window.focus(&self.handle, cx);
                            form.close_settings
                        }
                        Prompt::Client { login: Some(login), .. } => login.close_settings,
                        _ => false,
                    };
                    if close_settings {
                        // The form leaves with Settings. Don't expose the page
                        // underneath it for the duration of the closing fade.
                        self.closing = Some(Clock::global(cx).now());
                    } else {
                        self.dismiss_dialog();
                        self.motion.jump();
                    }
                    return None;
                }
                if self.focus == Focus::Edit {
                    self.focus = self.after_edit;
                } else if let Some(origin) = self.before_search.take() {
                    self.query.clear();
                    self.visible = self.rows.visible(&self.section, "");
                    (self.focus, self.index, self.scroll) =
                        origin.restore(&self.rows, &self.visible, self.section == "plugins");
                    self.motion.jump();
                } else if !self.history.is_empty() {
                    self.back(Some(cx));
                    self.check_account(cx);
                } else if self.focus == Focus::Row {
                    self.focus = Focus::Sidebar;
                    self.sidebar.follow(self.section_index());
                } else {
                    return self.event(Event::Close, window, cx);
                }
            }
        }
        None
    }

    fn reveal_hidden_focus(&self) -> bool {
        if let Some(menu) = &self.menu {
            return menu.scroll.reveal_hidden(menu.index);
        }
        if let Some(dialog) = &self.dialog {
            return dialog.scroll_target().is_some_and(|index| dialog.scroll.reveal_hidden(index));
        }
        match self.focus {
            Focus::Sidebar => self.sidebar.reveal_hidden(self.section_index()),
            Focus::Row if self.visible.get(self.index) != Some(&Item::AddPlugin) => {
                self.scroll.reveal_hidden(self.scroll_index())
            }
            _ => false,
        }
    }

    fn key(
        &mut self,
        stroke: KeyStroke,
        press: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<MainWindow>,
    ) -> (bool, Option<Action>) {
        let repeat = press.is_held;
        let KeyStroke { key, modifiers } = stroke;
        let shift = modifiers.shift;
        let vertical = matches!(key, Key::Up | Key::Down | Key::Char('j' | 'k') | Key::Home | Key::End);
        let left = matches!(key, Key::Left | Key::Char('h'));
        let right = matches!(key, Key::Right | Key::Char('l'));
        let activate = key == Key::Enter;
        let handled = (true, None);
        if self.closing.is_some() || repeat && matches!(key, Key::Enter | Key::Escape) {
            return handled;
        }
        if closes_settings(stroke) {
            if repeat {
                return handled;
            }
            return (true, self.event(Event::Close, window, cx));
        }
        if let Some(menu) = self.menu.as_mut().filter(|m| m.filtering) {
            match menu.filter_key(key) {
                FilterKey::Edit => return (false, None),
                FilterKey::Stay => return handled,
                FilterKey::Navigate => {
                    menu.filtering = false;
                    window.focus(&self.handle, cx);
                }
            }
        }
        if repeat && (left || right) && !self.editing_text() {
            return handled;
        }
        if repeat && vertical {
            self.motion.follow();
        }
        if key == Key::Space {
            if let Some(dialog) = &self.dialog
                && matches!(&dialog.prompt, Prompt::Plugin(r) if r.install_choice().is_some() || r.is_details())
                && dialog.index + 1 == dialog.cancel()
            {
                if repeat {
                    return handled;
                }
                honeyamp_ui::keyboard_cursor::show(window, cx);
                if self.reveal_hidden_focus() {
                    cx.default_global::<crate::keyseq::ShortcutPress>().capture(&press.keystroke.key);
                    return handled;
                }
                return (true, self.event(Event::Dialog(dialog.index), window, cx));
            }
            return (false, None);
        }
        let editing = self.editing_text();
        let navigating = navigates_settings(key, self.focus, editing);
        if navigating || matches!(key, Key::Enter | Key::Escape) {
            self.hovered.set(None);
            self.keyboard_pointer.set(Some(window.mouse_position()));
            // Vertical keys scroll the permission text without moving the selection.
            let reading = vertical
                && self.dialog.as_ref().is_some_and(|d| {
                    matches!(d.prompt, Prompt::Plugin(_)) && d.scroll.handle.max_offset().y > gpui::px(0.)
                });
            let reveal = (navigating && super::moves_focus(key) && !reading || activate && !editing)
                && self.reveal_hidden_focus();
            if (navigating || activate) && honeyamp_ui::keyboard_cursor::show(window, cx) {
                self.motion.jump();
            }
            if reveal {
                cx.default_global::<crate::keyseq::ShortcutPress>().capture(&press.keystroke.key);
                return handled;
            }
        }
        let event = if key == Key::Escape {
            Event::Cancel
        } else if let Some(menu) = &mut self.menu {
            if key == Key::Char('/') && menu.unfiltered.is_some() {
                Event::MenuSearch
            } else if key == Key::Enter {
                if menu.choices.is_empty() {
                    return handled;
                }
                Event::Choose(menu.index)
            } else {
                if vertical || key == Key::Tab || left || right {
                    let prior = menu.index;
                    menu.index = destination(menu.index, menu.choices.len(), key, shift);
                    if prior.abs_diff(menu.index) > 1 {
                        self.motion.jump();
                    }
                    menu.scroll.follow(menu.index);
                }
                return handled;
            }
        } else if let Some(dialog) = &mut self.dialog {
            if vertical && matches!(dialog.prompt, Prompt::Plugin(_)) {
                let max = f32::from(dialog.scroll.handle.max_offset().y);
                if max > 0. {
                    let offset = f32::from(dialog.scroll.handle.offset().y);
                    let delta = match key {
                        Key::Home => -max,
                        Key::End => max,
                        Key::Up | Key::Char('k') => -44.,
                        _ => 44.,
                    };
                    dialog.scroll.by(delta, -offset, Clock::global(cx));
                    return handled;
                }
            }
            let fields = dialog.prompt.field_count();
            if dialog.index < fields && !matches!(key, Key::Enter | Key::Tab) {
                return (false, None);
            }
            if key == Key::Enter && dialog.index < fields {
                Event::Dialog(if dialog.index + 1 < fields {
                    dialog.index + 1
                } else if !matches!(dialog.prompt, Prompt::AddLink) {
                    window.focus(&self.handle, cx);
                    dialog.index = fields + 1;
                    dialog.reveal();
                    return handled;
                } else {
                    3
                })
            } else if activate && !repeat {
                Event::Dialog(dialog.index)
            } else if vertical || left || right || key == Key::Tab {
                dialog.index = destination(dialog.index, dialog.button_count(), key, shift);
                if dialog.index < fields {
                    Event::Dialog(dialog.index)
                } else {
                    window.focus(&self.handle, cx);
                    dialog.reveal();
                    return handled;
                }
            } else {
                return handled;
            }
        } else if self.focus == Focus::Search {
            if !matches!(key, Key::Enter | Key::Down | Key::Up | Key::Tab) {
                return (false, None);
            }
            if self.visible.is_empty() {
                return handled;
            }
            Event::Row(if shift || key == Key::Up { self.visible.len() - 1 } else { 0 })
        } else if self.focus == Focus::Edit {
            if !matches!(key, Key::Enter | Key::Tab) {
                return (false, None);
            }
            self.error = None;
            self.reveal();
            let action = self.change(Some(self.input.read(cx).text().into()));
            return (true, action);
        } else if key == Key::Char('/') || key == Key::Char('f') && (modifiers.ctrl || modifiers.cmd) {
            Event::Search
        } else if modifiers.ctrl || modifiers.cmd || modifiers.alt || repeat && !vertical && !left && !right {
            return handled;
        } else if self.section == "plugins" && self.query.trim().is_empty() && matches!(key, Key::Char('[' | ']')) {
            Event::PluginTab(self.rows.plugin_tab.step(key == Key::Char(']')))
        } else if key == Key::Char('c') {
            Event::Config
        } else if matches!(self.focus, Focus::Sidebar | Focus::Config) {
            if vertical {
                let config = self.rows.sections.len();
                let current = self.sidebar_index();
                let next = destination(current, config + 1, key, shift);
                if next == config {
                    if current.abs_diff(next) > 1 {
                        self.motion.jump();
                    }
                    self.picker_generation += 1;
                    self.focus = Focus::Config;
                    return handled;
                }
                Event::Section(next)
            } else if activate && self.focus == Focus::Config {
                Event::Config
            } else if activate && narrow(window.viewport_size().width.into()) {
                Event::Sections
            } else if (right || activate || key == Key::Tab) && !self.visible.is_empty() {
                Event::Row(self.index)
            } else {
                return handled;
            }
        } else if left && self.before_search.is_some() {
            Event::Search
        } else if left && !self.history.is_empty() {
            Event::Back
        } else if left {
            self.picker_generation += 1;
            self.focus = Focus::Sidebar;
            self.sidebar.follow(self.section_index());
            return handled;
        } else if vertical || key == Key::Tab {
            let next = destination(self.index, self.visible.len(), key, shift);
            if self.index.abs_diff(next) > 1 {
                self.motion.jump();
            }
            Event::Row(next)
        } else if key == Key::Char('a')
            && (matches!(self.visible.get(self.index), Some(Item::Plugin(_))) || self.has_permissions())
        {
            Event::Author(self.index)
        } else if key == Key::Char('r') {
            Event::Reset(self.index)
        } else if key == Key::Char('p') && self.visible.get(self.index) == Some(&Item::SoundPreset) {
            Event::OpenSound(self.index)
        } else if key == Key::Char('p') && self.has_path_picker() {
            Event::PickPath(self.index)
        } else if key == Key::Char('p') && self.has_permissions() {
            Event::Access(self.index)
        } else if right || activate {
            Event::Activate(self.index)
        } else {
            return handled;
        };
        if matches!(
            event,
            Event::Author(_) | Event::Access(_) | Event::PickPath(_) | Event::OpenSound(_) | Event::Reset(_)
        ) && self.reveal_hidden_focus()
        {
            honeyamp_ui::keyboard_cursor::show(window, cx);
            cx.default_global::<crate::keyseq::ShortcutPress>().capture(&press.keystroke.key);
            return handled;
        }
        let action = self.event(event, window, cx);
        if repeat && matches!(event, Event::Row(_)) && !matches!(key, Key::Home | Key::End) {
            self.scroll.repeat();
        }
        (true, action)
    }
}

impl MainWindow {
    pub(crate) fn audio_cache_trimmed(&mut self, cx: &mut Context<Self>) {
        self.audio_cache_changed(cx);
        if let Some(view) = &mut self.settings {
            view.update_cache(None, cx);
        }
    }

    pub(crate) fn prompt_login_client(
        &mut self,
        id: String,
        digest: [u8; 32],
        endpoint: String,
        action: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let close_settings = self.settings.is_none();
        self.open_settings(window, cx);
        let Some(view) = self.settings.as_mut() else { return false };
        if view.closing.is_some() || view.dialog.is_some() || view.menu.is_some() || view.editing_text() {
            return false;
        }
        if close_settings {
            view.section = "plugins".into();
            view.rows.plugin_tab = PluginTab::Installed;
            view.update_list();
            view.sidebar.follow(view.section_index());
        }
        let prompt = Prompt::Client {
            id,
            digest,
            endpoint,
            secret: cx.new(|cx| TextInput::new_secret(window, cx)),
            login: Some(PendingLogin { action: Some(action), close_settings }),
        };
        view.prompt(prompt, 0);
        view.edit_input("", window, cx);
        cx.notify();
        true
    }

    fn settings_event(&mut self, event: Event, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(state) = self.settings.as_mut() {
            if matches!(event, Event::PluginTab(_)) {
                state.focus = Focus::Sidebar;
            }
            state.keyboard_pointer.set(None);
            // A pointer chooses the setting to change without navigating the keyboard cursor.
            if let Event::Row(index) | Event::Activate(index) | Event::Reset(index) | Event::OpenSound(index) = event {
                if index >= state.visible.len() {
                    return;
                }
                state.index = index;
                state.focus = Focus::Sidebar;
                if matches!(event, Event::Row(_)) {
                    state.picker_generation += 1;
                    window.focus(&state.handle, cx);
                    cx.notify();
                    return;
                }
            }
            let action = state.event(event, window, cx);
            self.settings_dispatch(action, window, cx);
        }
    }

    fn settings_dispatch(&mut self, action: Option<Action>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(action) = action {
            if matches!(action, Action::Close | Action::Setup)
                && let Some(prior) = self.settings.as_ref().and_then(|state| state.prior.as_ref())
            {
                window.focus(prior, cx);
            }
            let editing =
                self.settings.as_ref().is_some_and(|state| state.focus == Focus::Edit || state.dialog.is_some());
            self.settings_action(action, window, cx);
            if editing
                && let Some(state) = self.settings.as_mut()
                && state.error.is_none()
                && state.dialog.is_none()
            {
                if state.focus == Focus::Edit {
                    state.focus = if state.visible.is_empty() { Focus::Sidebar } else { state.after_edit };
                    if state.focus == Focus::Row {
                        state.reveal();
                    }
                }
                window.focus(&state.handle, cx);
            }
        }
        cx.notify();
    }

    pub(super) fn finish_settings_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(state) = &self.settings
            && let Some(start) = state.closing
        {
            if self.welcome.is_some() {
                // Reopen setup already returned focus to the previous control.
                self.settings = None;
                cx.notify();
            } else {
                let clock = Clock::global(cx);
                let (shown, top) = state.entrance_at(clock, start);
                let opacity = clock.tween_at(start, shown, 0.0, DISMISS);
                self.settings_exit = (!opacity.done(clock.now())).then_some(Exit { opacity, top });
                self.settings_dispatch(Some(Action::Close), window, cx);
            }
        }
    }

    pub(super) fn settings_key(
        &mut self,
        stroke: KeyStroke,
        press: &gpui::KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(state) = self.settings.as_mut() else { return false };

        let (handled, action) = state.key(stroke, press, window, cx);
        if handled {
            self.settings_dispatch(action, window, cx);
        }
        handled
    }
}

fn navigates_settings(key: Key, focus: Focus, editing: bool) -> bool {
    if editing {
        key == Key::Tab || focus == Focus::Search && matches!(key, Key::Up | Key::Down)
    } else {
        super::navigation_key(key)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typing_and_caret_movement_leave_the_keyboard_outline_hidden() {
        for key in [Key::Left, Key::Right, Key::Home, Key::End].into_iter().chain("hjkl".chars().map(Key::Char)) {
            assert!(!navigates_settings(key, Focus::Search, true));
            assert!(!navigates_settings(key, Focus::Edit, true));
            assert!(navigates_settings(key, Focus::Row, false));
        }
        for key in [Key::Up, Key::Down] {
            assert!(navigates_settings(key, Focus::Search, true));
            assert!(!navigates_settings(key, Focus::Edit, true));
        }
        assert!(navigates_settings(Key::Tab, Focus::Edit, true));
        assert!(!navigates_settings(Key::Space, Focus::Row, false));
    }

    #[test]
    fn feedback_holds_the_last_error_through_a_reversal_and_clears_at_rest() {
        let mut feedback = Feedback::default();
        let error = String::from("Invalid number");
        feedback.update(Some(&error), 0.);
        assert_eq!(feedback.text.as_ref(), Some(&error));
        feedback.update(Some(&error), 0.8);
        feedback.update(None, 0.4);
        assert_eq!(feedback.text.as_ref(), Some(&error));
        let next = String::from("Invalid URL");
        feedback.update(Some(&next), 0.4);
        assert_eq!(feedback.text.as_ref(), Some(&next));
        feedback.update(None, 0.);
        assert_eq!(feedback.text, None);
    }

    #[test]
    fn reopening_settings_keeps_the_visible_opacity_and_position() {
        let mut clock = Clock::new();
        let start = Time(0.0);
        for delay in [0.045, 0.4] {
            let close = start.after(delay);
            let (shown, top) = entrance(&clock, start, close, false, None);
            let opacity = clock.tween_at(close, shown, 0., DISMISS);
            let exit = Some(Exit { opacity, top });
            let reopen = close.after(0.026);
            assert_eq!(entrance(&clock, reopen, reopen, false, exit), (opacity.value(reopen), top));
            assert_eq!(entrance(&clock, reopen, reopen.after(0.4), false, exit), (1., 0.));
            let later = close.after(0.25);
            assert_eq!(entrance(&clock, later, later, false, exit), (0., 9.));
            assert_eq!(entrance(&clock, reopen, reopen, true, exit), (0., 9.));
            clock.set_reduce_motion(true);
            assert_eq!(entrance(&clock, reopen, reopen, false, exit), (1., 0.));
            clock.set_reduce_motion(false);
        }
    }

    #[test]
    fn switching_sections_mid_slide_keeps_the_visible_opacity_and_position() {
        let start = Time(0.);
        for elapsed in [0., 0.035, 0.09, 0.165, 0.245] {
            let mut page = PreviousPage {
                section: "general".into(),
                query: String::new(),
                tab: PluginTab::Installed,
                visible: vec![],
                scroll: Pane::default(),
                motion: PopupMotion::default(),
                account_motion: view::AccountMotion::default(),
                direction: 1.,
                started: start,
                from: -1.,
                start_offset: 0.,
            };
            let now = start.after(elapsed);
            let phase = page.progress(now);
            let position = page.offset(phase);
            page.start_offset = position;
            page.from = -phase;
            page.direction = -1.;
            page.started = now;
            assert!((page.progress(now).abs() - phase.abs()).abs() < 0.0001);
            assert!((page.offset(page.progress(now)) - position).abs() < 0.0001);
            let end = page.progress(now.after(0.25));
            assert_eq!(end, 1.);
            assert_eq!(page.offset(end), 0.);
        }
    }

    #[test]
    fn scrolling_an_empty_query_does_not_move_the_original_page() {
        let rows = Rows::new(&Config::default(), Some([false; 2]), vec![]);
        let visible = rows.visible("general", "");
        let mut scroll = Pane::default();
        let offset = gpui::point(gpui::px(0.), gpui::px(-32.));
        scroll.handle.set_offset(offset);
        let origin = SearchOrigin::capture(&rows, &visible, 1, Focus::Row, &mut scroll);
        assert_eq!(scroll.handle.offset(), offset);
        scroll.handle.set_offset(Default::default());
        let (focus, index, restored) = origin.restore(&rows, &visible, false);
        assert!(focus == Focus::Row);
        assert_eq!(index, 1);
        assert_eq!(restored.handle.offset(), offset);
    }

    #[test]
    fn language_filter_preserves_the_checked_language_across_result_changes() {
        let options: Vec<_> = honeyamp_i18n::Language::choices().map(|lang| lang.code().to_owned()).collect();
        let selected = options.iter().position(|code| code == "ru");
        let mut menu = Menu::new(options, selected, Some(Item::Scalar(Preference::Language)));
        menu.filter("рус");
        assert_eq!(menu.choices, ["ru"]);
        assert!(menu.selected_choice("ru"));
        menu.filter("pirate");
        assert!(!menu.selected_choice("pirate"));
        menu.filter("xx-invalid");
        assert!(menu.choices.is_empty());
        for key in [Key::Up, Key::Down, Key::Enter, Key::Tab] {
            assert!(matches!(menu.filter_key(key), FilterKey::Stay));
        }
        assert!(matches!(menu.filter_key(Key::Escape), FilterKey::Navigate));
        assert!(matches!(menu.filter_key(Key::Char('a')), FilterKey::Edit));
        menu.filter("");
        assert_eq!(Some(menu.index), selected);
        assert!(matches!(menu.filter_key(Key::Down), FilterKey::Navigate));
    }

    #[test]
    fn preset_filter_keeps_the_selected_name_and_matches_user_text() {
        let names = vec!["Flat".into(), "true".into(), "Бас".into()];
        let mut menu = Menu::new(names, Some(2), Some(Item::SoundPreset));
        menu.filter(" БА ");
        assert_eq!(menu.choices, ["Бас"]);
        assert!(menu.selected_choice("Бас"));
        menu.filter("true");
        assert_eq!(menu.choices, ["true"]);
        assert!(!menu.selected_choice("true"));
        menu.filter("missing");
        assert!(matches!(menu.filter_key(Key::Enter), FilterKey::Stay));
        menu.filter("");
        assert_eq!(menu.index, 2);
        assert_eq!(Item::SoundPreset.label("true"), "true");
    }

    #[test]
    fn settings_close_shortcut_requires_control_or_command_without_shift_or_alt() {
        use honeyamp_core::keys::Modifiers;

        let comma = Key::Char(',');
        assert!(!closes_settings(KeyStroke::plain(comma)));
        for ctrl in [false, true] {
            let modifiers = Modifiers { ctrl, cmd: !ctrl, ..Modifiers::NONE };
            assert!(closes_settings(KeyStroke::new(modifiers, comma)));
            assert!(!closes_settings(KeyStroke::new(Modifiers { shift: true, ..modifiers }, comma)));
            assert!(!closes_settings(KeyStroke::new(Modifiers { alt: true, ..modifiers }, comma)));
        }
    }

    #[test]
    fn navigation_wraps_in_either_direction_and_handles_empty_results() {
        assert_eq!(destination(0, 3, Key::Char('k'), false), 2);
        assert_eq!(destination(2, 3, Key::Down, false), 0);
        assert_eq!(destination(0, 3, Key::Tab, true), 2);
        assert_eq!(destination(0, 0, Key::Down, false), 0);
    }
}
