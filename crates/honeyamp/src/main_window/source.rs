//! Provider pages live outside the local grid. Only a current, explicit play
//! request can replace the queue, even if an old guest replies after a switch.
mod artwork;
use super::{CenterView, MainWindow};
use crate::{api, app, player};
use gpui::{prelude::*, *};
use honeyamp_core::command::{Command, Direction, Vertical};
use honeyamp_core::{
    net::playback::Remote,
    player::{Request as PlayerRequest, Target},
    queue::Placement,
};
use honeyamp_i18n::tr;
use honeyamp_plugins::source::{Descriptor, Item, Kind, Layout, Page, Playback, Reply, Request};
use honeyamp_ui::{
    album_grid::{GridLayout, GridMetrics, layout::move_rows},
    controls::button_surface,
    format::duration_seconds,
    icon::{Icon, icon},
    motion::{Clock, Motion, Tween},
    sized::sized,
    theme::{self, Frame, radius, text},
    tint::Palette,
};
use std::collections::HashMap;

#[derive(Default)]
pub(super) struct Browser {
    artwork: artwork::Artwork,
    pub(super) active: bool,
    lists: bool,
    query: String,
    list_filter: String,
    local_place: Option<super::Place>,
    saved: HashMap<String, Saved>,
    selected: Option<api::SourceId>,
    descriptor: Option<Descriptor>,
    tab: usize,
    current: Option<Location>,
    history: Vec<Location>,
    scroll: ScrollHandle,
    grid: Option<GridLayout>,
    generation: u64,
    busy: bool,
    retry: Option<Request>,
    pending: Option<(Request, Option<Command>)>,
}

struct Saved {
    digest: [u8; 32],
    tab: String,
    lists: bool,
    query: String,
    list_filter: String,
    current: Option<Location>,
    history: Vec<Location>,
}

impl Browser {
    fn reset_scroll(&mut self) {
        self.scroll = ScrollHandle::new();
        self.grid = None;
        if let Some(loc) = self.current.as_ref().filter(|loc| loc.page.layout == Layout::Rows) {
            self.scroll.scroll_to_item(loc.cursor + 1);
        }
    }

    fn showing(&self) -> bool {
        self.active || self.lists
    }

    fn remember(&mut self, text: &str) {
        if !self.showing() {
            return;
        }
        let Some((id, digest)) = &self.selected else { return };
        let Some(tab) = self.descriptor.as_ref().and_then(|d| d.tabs.get(self.tab)) else { return };
        if self.lists {
            self.list_filter = text.into();
        } else {
            self.query = text.into();
        }
        self.saved.insert(
            id.clone(),
            Saved {
                digest: *digest,
                tab: tab.id.clone(),
                lists: self.lists,
                query: std::mem::take(&mut self.query),
                list_filter: std::mem::take(&mut self.list_filter),
                current: self.current.take(),
                history: std::mem::take(&mut self.history),
            },
        );
    }

    fn restore(&mut self, playlists: bool) -> usize {
        let Some((id, digest)) = &self.selected else { return 0 };
        let Some(saved) = self.saved.remove(id).filter(|s| s.digest == *digest) else { return 0 };
        let Some(d) = &self.descriptor else { return 0 };
        let Some(tab) = d.tabs.iter().position(|tab| tab.id == saved.tab) else { return 0 };
        self.tab = tab;
        self.query = saved.query;
        self.list_filter = saved.list_filter;
        self.current = saved.current;
        self.history = saved.history;
        if saved.lists && playlists { d.tabs.len() } else { tab }
    }

    fn cancel_requests(&mut self) {
        self.generation += 1;
        self.pending = None;
        self.retry = None;
    }
}

struct Location {
    request: Request,
    page: Page,
    cursor: usize,
}

impl Location {
    fn next(&self) -> Option<Request> {
        let mut request = self.request.clone();
        let token = self.page.next_cursor.clone()?;
        match &mut request {
            Request::Search { cursor, .. } | Request::Browse { cursor, .. } | Request::Detail { cursor, .. } => {
                *cursor = Some(token)
            }
            _ => return None,
        }
        Some(request)
    }
    fn query(&self) -> &str {
        if let Request::Search { query, .. } = &self.request { query } else { "" }
    }
}

impl MainWindow {
    pub(crate) fn sync_source(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let selected = api::selected_source(cx);
        if self.source.selected == selected {
            return;
        }
        self.hide_source(window, cx);
        self.source.descriptor = None;
        self.title.update(cx, |title, cx| {
            title.source_return = None;
            cx.notify();
        });
        self.source.selected = selected;
        if let Some((id, digest)) = &self.source.selected {
            self.source.saved.retain(|name, saved| name != id || saved.digest == *digest);
        }
        if self.source.selected.is_some() {
            api::browse_local(false, cx);
            self.switch_playlist_library(cx);
            self.fetch_source(Request::Describe, cx);
        }
    }

    pub(super) fn leave_source(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        api::browse_local(true, cx);
        self.switch_playlist_library(cx);
        self.hide_source(window, cx);
    }

    fn hide_source(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.source.remember(self.filter.read(cx).text());
        self.restore_local_view(window, cx);
        let s = &mut self.source;
        s.artwork.clear();
        s.cancel_requests();
        s.history.clear();
        s.current = None;
        s.lists = false;
        s.tab = 0;
        if s.active {
            self.filter.update(cx, |field, cx| field.set_text(&self.filter_shown, window, cx));
            s.active = false;
        }
        self.title.update(cx, |t, cx| {
            t.close_more(cx);
            t.source_tabs = None;
            t.source_return = s.descriptor.as_ref().map(|d| d.name.clone().into());
            cx.notify();
        });
        self.center.update(cx, |center, cx| {
            center.source = None;
            cx.notify()
        });
    }

    fn fetch_source(&mut self, req: Request, cx: &mut Context<Self>) {
        self.fetch_source_at(req, None, cx)
    }

    fn fetch_source_at(&mut self, req: Request, action: Option<Command>, cx: &mut Context<Self>) {
        let Some(id) = self.source.selected.clone() else { return };
        self.source.retry = None;
        self.source.generation += 1;
        if self.source.busy {
            self.source.pending = Some((req, action));
            return;
        }
        let generation = self.source.generation;
        let radio = match &req {
            Request::Resolve { id } => self
                .source
                .current
                .as_ref()
                .and_then(|loc| loc.page.items.get(loc.cursor))
                .filter(|item| item.id == *id)
                .map(|item| (item.radio_cursor.clone(), item.event_context.clone())),
            _ => None,
        };
        self.source.busy = true;
        let job = api::source_job(id.clone(), req.clone(), cx);
        let handle = self.window_handle;
        let (tx, rx) = async_channel::bounded(1);
        if let Err(e) = std::thread::Builder::new().name("music-source".into()).spawn(move || {
            let _ = tx.try_send(job());
        }) {
            self.source.busy = false;
            self.notify_error(e.to_string(), cx);
            return;
        }
        self.center.update(cx, |_, cx| cx.notify());
        cx.spawn(async move |this, cx| {
            let result = rx.recv().await.unwrap_or_else(|e| Err(e.to_string()));
            let _ = handle.update(cx, |_, window, cx| {
                let _ = this.update(cx, |this, cx| {
                    this.source.busy = false;
                    if let Some((next, action)) = this.source.pending.take() {
                        this.fetch_source_at(next, action, cx);
                        return;
                    }
                    if this.source.generation != generation || api::selected_source(cx).as_ref() != Some(&id) {
                        this.center.update(cx, |_, cx| cx.notify());
                        return;
                    }
                    match result {
                        Ok(Reply::Descriptor(d)) => {
                            this.source.descriptor = Some(d);
                            this.source_tab(0, window, cx);
                        }
                        Ok(Reply::Page(page)) => {
                            let s = &mut this.source;
                            if let Some(old) = s.current.take() {
                                if s.history.len() >= 32 {
                                    s.history.remove(0);
                                }
                                s.history.push(old);
                            }
                            s.current = Some(Location { request: req, page, cursor: 0 });
                            s.reset_scroll();
                        }
                        Ok(Reply::Playback(playback)) => {
                            let placement = match action {
                                Some(Command::QueueAdd) => Some(Placement::End),
                                Some(Command::PlayNext) => Some(Placement::Next),
                                _ => None,
                            };
                            let add = matches!(action, Some(Command::AddToPlaylist));
                            let request = match playback {
                                Playback::Local { track_key } => {
                                    let Ok(key) = track_key.parse() else { return };
                                    if !player::with(cx, |p, _| p.snapshot()).is_some_and(|s| {
                                        s.catalog
                                            .track(key)
                                            .and_then(|i| s.catalog.queue_track(i))
                                            .is_some_and(|t| s.catalog.is_reachable(&t.path))
                                    }) {
                                        this.notify_error(tr("playlist-missing").to_owned(), cx);
                                        return;
                                    }
                                    if add {
                                        this.add_source_to_playlist(
                                            honeyamp_core::store::PlaylistTrack::Local(key),
                                            cx,
                                        );
                                        return;
                                    }
                                    PlayerRequest::LibrarySelection(id.0, vec![Target::Track(key)], placement)
                                }
                                Playback::Remote { stream } => {
                                    let Request::Resolve { id: track } = req else { return };
                                    let mut item = Remote::new(id.0, id.1, track, &stream);
                                    if !add && let Some((cursor, context)) = radio {
                                        item.event_context = context;
                                        if placement.is_none() {
                                            item.radio_cursor = cursor;
                                        }
                                    }
                                    let item = std::sync::Arc::new(item);
                                    if add {
                                        this.add_source_to_playlist(
                                            honeyamp_core::store::PlaylistTrack::Stream(item),
                                            cx,
                                        );
                                        return;
                                    }
                                    PlayerRequest::Stream(item, placement)
                                }
                            };
                            if placement.is_none() {
                                api::interrupt_playlists(true, cx);
                            }
                            player::with(cx, |p, _| p.source_request(request));
                            if let Some(place) = placement {
                                this.show_feedback(super::feedback::queued(place, None), cx);
                            }
                        }
                        Err(e) => {
                            if this.source.current.is_none() {
                                if this.source.active && matches!(req, Request::Browse { .. } | Request::Search { .. })
                                {
                                    this.source.retry = Some(req);
                                } else {
                                    this.leave_source(window, cx);
                                }
                            }
                            this.notify_error(e, cx);
                        }
                    }
                    this.center.update(cx, |_, cx| cx.notify());
                });
            });
        })
        .detach();
    }

    // The core renders the built-in playlist grid. Address its view directly so a
    // provider tab with the same name cannot intercept this request.
    fn show_core_view(&mut self, view: &str, filter: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.filter.update(cx, |field, cx| field.set_text(filter, window, cx));
        if self.view_name != view {
            self.navigating = Some(view.into());
            self.show_view(view, cx);
        }
        player::with(cx, |p, cx| {
            p.source_request(PlayerRequest::Command(Command::View(view.into())));
            p.filter(filter, cx);
        });
    }

    fn restore_local_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(place) = self.source.local_place.take() else { return };
        if app::state(cx).config.resolve_tab(&place.view).is_some() {
            self.show_core_view(&place.view, &place.filter, window, cx);
            if app::state(cx).config.playlist_tab() != Some(&place.view) {
                self.pending_place = Some(place);
            }
        }
    }

    pub(super) fn source_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let playlist = app::state(cx).config.playlist_tab();
        // The extra tab in Local always emits index zero, regardless of where we left.
        let returning = !self.source.showing();
        let index = if returning { self.source.restore(playlist.is_some()) } else { index };
        let Some(d) = self.source.descriptor.as_ref() else { return };
        let lists = playlist.filter(|_| index == d.tabs.len());
        if lists.is_none() && index >= d.tabs.len() {
            self.leave_source(window, cx);
            return;
        }
        let tab = d.tabs.get(index).map(|tab| tab.id.clone());
        let names = tab_names(d, playlist.is_some());
        self.source.cancel_requests();
        api::browse_local(false, cx);
        self.switch_playlist_library(cx);
        self.title.update(cx, |t, cx| {
            t.close_more(cx);
            t.source_return = None;
            t.source_tabs = Some((names, index));
            cx.notify()
        });

        if let Some(playlist) = lists {
            if self.source.lists {
                return;
            }
            if self.source.active {
                self.source.query = self.filter.read(cx).text().into();
            }
            self.source.local_place = Some(self.place(cx));
            self.source.artwork.clear();
            self.source.active = false;
            self.source.lists = true;
            self.center.update(cx, |center, cx| {
                center.source = None;
                cx.notify();
            });
            let filter = self.source.list_filter.clone();
            self.show_core_view(playlist, &filter, window, cx);
            return;
        }

        let resume = (returning || self.source.lists) && self.source.tab == index && self.source.current.is_some();
        if self.source.lists {
            self.source.list_filter = self.filter.read(cx).text().into();
            self.restore_local_view(window, cx);
        }
        self.source.active = true;
        self.source.lists = false;
        self.source.tab = index;
        if !resume {
            self.source.current = None;
            self.source.history.clear();
            self.source.query.clear();
        }
        self.filter.update(cx, |field, cx| field.set_text(&self.source.query, window, cx));
        let owner = cx.weak_entity();
        self.center.update(cx, |center, cx| {
            center.source = Some(owner);
            cx.notify()
        });
        if self.source.current.is_some() {
            self.source.reset_scroll();
        } else if let Some(tab) = tab {
            self.fetch_source(Request::Browse { tab, cursor: None }, cx);
        }
    }

    /// Numbered gt addresses the visible tab bar, including its return tab.
    pub(crate) fn source_number(
        &mut self,
        position: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<bool> {
        let d = self.source.descriptor.as_ref()?;
        if self.source.showing() {
            if position > d.tabs.len() + usize::from(app::state(cx).config.playlist_tab().is_some()) {
                return Some(false);
            }
            self.source_tab(position, window, cx);
        } else if position == app::state(cx).config.tab_names().len() {
            self.source_tab(0, window, cx);
        } else {
            return None;
        }
        Some(true)
    }

    pub(crate) fn source_view(&mut self, command: &Command, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(d) = &self.source.descriptor else { return false };
        let config = &app::state(cx).config;
        if !self.source.showing() {
            let position = config.resolve_tab(&self.view_name);
            let edge = match command {
                Command::NextView => position.is_some_and(|i| i + 1 == config.tab_names().len()),
                Command::PreviousView => position == Some(0),
                _ => false,
            };
            if edge {
                self.source_tab(0, window, cx);
            }
            return edge;
        }
        let playlist = config.playlist_tab();
        let n = d.tabs.len() + 1 + usize::from(playlist.is_some());
        let current = if self.source.lists { d.tabs.len() } else { self.source.tab };
        let index = match command {
            Command::NextView => (current + 1) % n,
            Command::PreviousView => (current + n - 1) % n,
            Command::View(name) => {
                if playlist.is_some_and(|p| {
                    builtin_name().eq_ignore_ascii_case(name)
                        || (self.navigating.is_some() && p.eq_ignore_ascii_case(name))
                }) {
                    d.tabs.len()
                } else if let Some(index) =
                    d.tabs.iter().position(|t| t.id.eq_ignore_ascii_case(name) || t.title.eq_ignore_ascii_case(name))
                {
                    index
                } else if playlist.is_some_and(|p| p.eq_ignore_ascii_case(name)) {
                    d.tabs.len()
                } else {
                    if config.resolve_tab(name).is_some() {
                        self.leave_source(window, cx);
                    }
                    return false;
                }
            }
            _ => return false,
        };
        self.source_tab(index, window, cx);
        true
    }

    pub(super) fn can_clear_filter(&self, cx: &App) -> bool {
        if self.source.active {
            !self.filter.read(cx).text().is_empty()
                || self.source.current.as_ref().is_some_and(|p| !p.query().is_empty())
        } else {
            self.filtered
        }
    }

    pub(super) fn source_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.filter.read(cx).text().trim().to_owned();
        if query.is_empty() {
            self.source_tab(self.source.tab, window, cx);
        } else if self.source.descriptor.as_ref().is_some_and(|d| d.search) {
            self.fetch_source(Request::Search { query, cursor: None }, cx);
        }
        self.focus_grid(window, cx);
    }

    pub(crate) fn search_source(&mut self, query: Option<String>, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if api::active_library(cx).is_none() || !self.source.descriptor.as_ref().is_some_and(|d| d.search) {
            return false;
        }
        if !self.source.active {
            self.source_tab(self.source.tab, window, cx);
        }
        let query = query.unwrap_or_default();
        self.filter.update(cx, |field, cx| field.set_text(&query, window, cx));
        if !query.trim().is_empty() {
            self.source_filter(window, cx);
        } else {
            window.focus(&self.filter.read(cx).focus_handle(cx), cx);
        }
        true
    }

    fn source_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.source.cancel_requests();
        if let Some(old) = self.source.history.pop() {
            self.filter.update(cx, |field, cx| field.set_text(old.query(), window, cx));
            self.source.current = Some(old);
            self.source.reset_scroll();
            self.center.update(cx, |_, cx| cx.notify());
        } else {
            self.leave_source(window, cx);
        }
    }

    fn source_pick(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.source.busy {
            return;
        }
        let Some(loc) = &mut self.source.current else { return };
        loc.cursor = index;
        let request = match loc.page.items.get(index) {
            Some(i) if i.open => Request::Detail { id: i.id.clone(), cursor: None },
            Some(i) if i.play => Request::Resolve { id: i.id.clone() },
            None if let Some(next) = loc.next() => next,
            _ => return,
        };
        self.focus_grid(window, cx);
        self.fetch_source(request, cx);
    }

    pub(crate) fn selected_source_item(&self, source: &api::SourceId) -> Option<Item> {
        let s = &self.source;
        if !s.active || s.busy || s.lists || s.selected.as_ref() != Some(source) {
            return None;
        }
        let loc = s.current.as_ref()?;
        loc.page.items.get(loc.cursor).cloned()
    }

    fn source_menu(&mut self, index: usize, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        use crate::dispatch::{Action, Origin};
        use honeyamp_ui::context_menu::ContextMenu;
        let Some(source) = self.source.selected.clone() else { return };
        let Some(loc) = self.source.current.as_mut() else { return };
        if self.source.busy || index >= loc.page.items.len() {
            return;
        }
        let items: Vec<_> = api::item_actions(&source, cx)
            .into_iter()
            .map(|(action, label)| {
                let command = Command::Plugin { id: source.0.clone(), action };
                super::mouse::menu_action(
                    &label,
                    honeyamp_core::keymap::Context::Grid,
                    Some(command.clone()),
                    Action::Command(command),
                    Origin::Window,
                    cx,
                )
            })
            .collect();
        if items.is_empty() {
            return;
        }
        loc.cursor = index;
        self.focus_grid(window, cx);
        self.context_menu = Some(ContextMenu::new(position, items));
        self.center.update(cx, |_, cx| cx.notify());
        cx.notify();
    }

    pub(super) fn source_command(&mut self, cmd: &Command, window: &mut Window, cx: &mut Context<Self>) -> bool {
        match cmd {
            Command::ContextMenu => {
                if let Some(loc) = &self.source.current {
                    self.source_menu(loc.cursor, self.source.scroll.bounds().center(), window, cx);
                }
            }
            Command::Back | Command::Close => self.source_back(window, cx),
            Command::PlayNext | Command::QueueAdd | Command::AddToPlaylist => {
                if matches!(cmd, Command::AddToPlaylist) && !app::state(cx).config.library.playlists {
                    return true;
                }
                if !self.source.busy
                    && let Some(item) = self
                        .source
                        .current
                        .as_ref()
                        .and_then(|loc| loc.page.items.get(loc.cursor))
                        .filter(|item| item.play)
                {
                    self.fetch_source_at(Request::Resolve { id: item.id.clone() }, Some(cmd.clone()), cx);
                }
            }
            Command::Open | Command::Activate => {
                if let Some(current) = &self.source.current {
                    self.source_pick(current.cursor, window, cx)
                } else if let Some(request) = self.source.retry.take() {
                    self.fetch_source(request, cx);
                }
            }
            Command::Move(Direction::Left | Direction::Right)
                if !self.source.current.as_ref().is_some_and(|loc| loc.page.layout == Layout::Grid) =>
            {
                self.source_view(
                    if matches!(cmd, Command::Move(Direction::Left)) {
                        &Command::PreviousView
                    } else {
                        &Command::NextView
                    },
                    window,
                    cx,
                );
            }
            Command::Move(_) | Command::Top | Command::Bottom | Command::Page(_) | Command::HalfPage(_) => {
                if let Some(loc) = &mut self.source.current
                    && loc.page.layout == Layout::Grid
                {
                    if let Some(grid) = &self.source.grid {
                        loc.cursor = grid_cursor(grid, loc.cursor, cmd);
                        reveal(grid, &self.source.scroll, loc.cursor);
                        self.center.update(cx, |_, cx| cx.notify());
                    }
                } else if let Some(loc) = &mut self.source.current {
                    let delta = match cmd {
                        Command::Top => -isize::MAX,
                        Command::Bottom => isize::MAX,
                        Command::Move(Direction::Up) => -1,
                        Command::Move(_) => 1,
                        Command::Page(Vertical::Up) => -10,
                        Command::HalfPage(Vertical::Up) => -5,
                        Command::Page(_) => 10,
                        _ => 5,
                    };
                    let count = loc.page.items.len() + usize::from(loc.page.next_cursor.is_some());
                    loc.cursor = loc.cursor.saturating_add_signed(delta).min(count.saturating_sub(1));
                    self.source.scroll.scroll_to_item(loc.cursor + 1);
                    self.center.update(cx, |_, cx| cx.notify());
                }
            }
            Command::TagNotes | Command::GotoCursor(_) | Command::RevealCursor | Command::SelectionOrder => {}
            _ => return super::grid_cursor_action(cmd),
        }
        true
    }
}

fn builtin_name() -> String {
    format!("{} · honeyamp", tr("app-playlists"))
}

fn tab_names(d: &Descriptor, playlists: bool) -> Vec<SharedString> {
    let mut names: Vec<_> = d.tabs.iter().map(|t| SharedString::from(t.title.clone())).collect();
    if playlists {
        names.push(builtin_name().into());
    }
    names.push(tr("source-local").into());
    names
}

fn source_icon(kind: honeyamp_plugins::source::Icon, color: Rgba) -> Svg {
    use honeyamp_plugins::source::Icon::*;
    let path = match kind {
        Music => "M9 17V5l11-2v12M9 17a3 3 0 1 1-6 0 3 3 0 1 1 6 0M20 15a3 3 0 1 1-6 0 3 3 0 1 1 6 0",
        Disc => {
            "M22 12a10 10 0 1 1-20 0 10 10 0 1 1 20 0M14 12a2 2 0 1 1-4 0 2 2 0 1 1 4 0M6 11a6 6 0 0 1 5-5m7 7a6 6 0 0 1-5 5"
        }
        Radio => {
            "M5 5a10 10 0 0 0 0 14M19 5a10 10 0 0 1 0 14M8 8a6 6 0 0 0 0 8M16 8a6 6 0 0 1 0 8M14 12a2 2 0 1 1-4 0 2 2 0 1 1 4 0"
        }
        Cloud => "M7 19a5 5 0 1 1 0-10 6 6 0 0 1 12 1 4.5 4.5 0 0 1-1 9Z",
        Folder => "M2 5h8l2 3h10v12H2Z",
    };
    let data = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="white" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="{path}"/></svg>"#
    );
    svg().data(data.as_bytes()).size(px(19.)).flex_none().text_color(color)
}

fn grid_cursor(grid: &GridLayout, cursor: usize, cmd: &Command) -> usize {
    let page = ((grid.height / grid.row_pitch()).floor() as isize).max(1);
    let half = (page / 2).max(1);
    let last = grid.count.saturating_sub(1);
    let rows = match cmd {
        Command::Top => return 0,
        Command::Bottom => return last,
        Command::Move(Direction::Left) => return cursor.saturating_sub(usize::from(!cursor.is_multiple_of(grid.cols))),
        Command::Move(Direction::Right) => return (cursor + usize::from(cursor % grid.cols + 1 < grid.cols)).min(last),
        Command::Move(Direction::Up) => -1,
        Command::Move(Direction::Down) => 1,
        Command::Page(Vertical::Up) => -page,
        Command::Page(Vertical::Down) => page,
        Command::HalfPage(Vertical::Up) => -half,
        Command::HalfPage(Vertical::Down) => half,
        _ => return cursor,
    };
    move_rows(cursor, rows, grid.cols, grid.count).unwrap_or(cursor)
}

fn reveal(grid: &GridLayout, scroll: &ScrollHandle, cursor: usize) {
    if let Some(top) = grid.scroll_to_reveal(grid.row_of(cursor), -f32::from(scroll.offset().y)) {
        scroll.set_offset(point(px(0.), px(-top)));
    }
}

fn glyph(item: &Item, color: Rgba) -> Svg {
    use honeyamp_plugins::source::Icon as Glyph;
    let kind = match item.kind {
        Kind::Artist => Glyph::Radio,
        Kind::Album => Glyph::Disc,
        Kind::Playlist | Kind::Collection => Glyph::Folder,
        Kind::Track => Glyph::Music,
    };
    source_icon(kind, color)
}

fn grid_layout(width: f32, height: f32, count: usize) -> GridLayout {
    let metrics = GridMetrics::default();
    GridLayout::new(metrics, count, metrics.columns_for(width), width, height, vec![])
}

fn grid_body(
    owner: Entity<MainWindow>,
    size: Size<Pixels>,
    p: Palette,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    owner.update(cx, |main, cx| {
        let s = &mut main.source;
        let Some(loc) = &s.current else { return div().into_any_element() };
        let count = loc.page.items.len() + usize::from(loc.page.next_cursor.is_some());
        let grid = grid_layout(size.width.into(), size.height.into(), count);
        if s.grid.as_ref() != Some(&grid) {
            reveal(&grid, &s.scroll, loc.cursor);
        }
        s.artwork.update(s.selected.as_ref(), Some(&loc.page), Some(&grid), &s.scroll, cx);
        let visible = grid.visible_rows(-f32::from(s.scroll.offset().y));
        let mut content = div().relative().w_full().h(px(grid.total_height(false)));
        let generation = s.generation;
        let side = grid.cover;
        for i in grid.albums_in(visible.start.saturating_sub(1)..visible.end + 1) {
            let item = loc.page.items.get(i);
            let pick = owner.clone();
            let menu = owner.clone();
            let mut card = button_surface(("source-card", i), p.white(0.), p.white(0.06), window, cx)
                .absolute()
                .left(px(grid.column_left(i % grid.cols)))
                .top(px(grid.row_top(grid.row_of(i), false)))
                .w(px(side))
                .h(px(grid.cell_height()))
                .rounded(px(radius::COVER))
                .on_mouse_down(MouseButton::Right, move |event, window, cx| {
                    menu.update(cx, |main, cx| {
                        if main.source.generation == generation {
                            main.source_menu(i, event.position, window, cx);
                        }
                    });
                })
                .on_click(move |_, window, cx| {
                    pick.update(cx, |main, cx| {
                        if main.source.generation == generation {
                            main.source_pick(i, window, cx);
                        }
                    });
                });
            let artist = item.is_some_and(|item| item.kind == Kind::Artist);
            let corner = px(if artist { side / 2. } else { radius::COVER });
            let mut cover = div()
                .size(px(side))
                .flex()
                .items_center()
                .justify_center()
                .rounded(corner)
                .bg(p.white(0.06))
                .border_1()
                .border_color(p.white(0.08))
                .shadow(theme::drop_shadow(10., 26., -12., 0.75));
            let title = if let Some(item) = item {
                if let Some((image, opacity)) = item.artwork.as_ref().and_then(|u| s.artwork.image(u, window, cx)) {
                    cover = cover.child(img(image).size_full().rounded(corner).opacity(opacity));
                } else {
                    cover = cover.child(glyph(item, p.text_2).size(px(side * 0.32)));
                }
                item.title.clone()
            } else {
                cover = cover.child(icon(Icon::ChevronRight, 32., p.accent));
                tr("source-next").to_owned()
            };
            card = card.child(cover).child(
                div()
                    .mt(px(9.))
                    .truncate()
                    .text_size(px(text::BODY.size))
                    .line_height(px(text::BODY.line))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            );
            if let Some(sub) = item.and_then(|item| item.subtitle.as_ref()) {
                card = card.child(
                    div()
                        .truncate()
                        .text_size(px(text::SMALL.size))
                        .line_height(px(text::SMALL.line))
                        .text_color(p.text_2)
                        .child(sub.clone()),
                );
            }
            content = content.child(card);
        }
        let x = super::playlists::glide("source-grid-x".into(), grid.column_left(loc.cursor % grid.cols), window, cx);
        let top = grid.row_top(grid.row_of(loc.cursor), false);
        let y = super::playlists::glide("source-grid-y".into(), top, window, cx);
        let artist = loc.page.items.get(loc.cursor).is_some_and(|item| item.kind == Kind::Artist);
        content = content.child(
            div()
                .absolute()
                .left(px(x - 5.))
                .top(px(y - 5.))
                .size(px(side + 10.))
                .rounded(px(if artist { side / 2. + 5. } else { radius::COVER + 5. }))
                .border(px(2.))
                .border_color(p.text)
                .shadow(theme::glow(p.white(0.30), 30., 0.)),
        );
        s.grid = Some(grid);
        div()
            .id("source-grid")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&s.scroll)
            .child(content)
            .into_any_element()
    })
}

pub(super) fn render(owner: Entity<MainWindow>, window: &mut Window, cx: &mut Context<CenterView>) -> AnyElement {
    let frame = Frame::begin(window, cx);
    let p = frame.palette;
    owner.update(cx, |main, cx| {
        let s = &mut main.source;
        let page = s.current.as_ref().map(|loc| &loc.page);
        let grid = page.is_some_and(|page| page.layout == Layout::Grid && !page.items.is_empty());
        if !grid {
            s.artwork.update(s.selected.as_ref(), page, None, &s.scroll, cx);
        }
        let Some(d) = &s.descriptor else { return div().into_any_element() };
        let mut header = div().flex().items_center().gap_3().h(px(48.)).flex_none();
        let back = owner.clone();
        header = header.child(
            button_surface("source-back", p.white(0.04), p.white(0.10), window, cx)
                .px_3()
                .py_1()
                .rounded_md()
                .cursor_pointer()
                .child(tr("source-back"))
                .on_click(move |_, w, cx| back.update(cx, |m, cx| m.source_back(w, cx))),
        );
        if let Some(kind) = d.icon {
            header = header.child(source_icon(kind, p.accent));
        }
        header = header.child(
            div().truncate().min_w_0().text_color(p.accent).text_size(px(text::TITLE.size)).child(d.name.clone()),
        );
        if s.busy {
            header = header.child(div().text_color(p.text_2).child(tr("source-loading")));
        }
        let mut root = div().size_full().flex().flex_col().px_3().text_color(p.text).child(header);
        if s.retry.is_some() {
            let retry = owner.clone();
            return root
                .child(
                    div().flex().justify_center().pt_4().child(
                        button_surface("source-retry", p.white(0.04), p.white(0.10), window, cx)
                            .px_3()
                            .py_1()
                            .rounded_md()
                            .cursor_pointer()
                            .child(tr("playlist-retry"))
                            .on_click(move |_, _, cx| {
                                retry.update(cx, |m, cx| {
                                    if let Some(request) = m.source.retry.take() {
                                        m.fetch_source(request, cx);
                                    }
                                })
                            }),
                    ),
                )
                .into_any_element();
        }
        if let Some(loc) = &s.current {
            let transition = window.use_keyed_state("source-reveal", cx, |_, _| (None, Tween::fixed(1.)));
            let amount = transition.update(cx, |(prev, tween), cx| {
                let clock = Clock::global(cx);
                let now = clock.now();
                if !s.busy && *prev != Some(s.generation) {
                    *prev = Some(s.generation);
                    *tween = clock.tween_at(now, 0., 1., Motion::REFLOW);
                }
                if !tween.done(now) {
                    honeyamp_ui::debug::animate(window, cx, "source page");
                }
                tween.value(now)
            });
            let body = div().relative().top(px((1. - amount) * 9.)).opacity(0.65 + 0.35 * amount).flex_1().min_h_0();
            if grid {
                let owner = owner.clone();
                return root
                    .child(body.child(sized(move |bounds, window, cx| grid_body(owner, bounds.size, p, window, cx))))
                    .into_any_element();
            }
            let mut list = body.id("source-items").overflow_y_scroll().track_scroll(&s.scroll);
            let count = loc.page.items.len() + usize::from(loc.page.next_cursor.is_some());
            let artwork = loc.page.items.iter().any(|item| item.artwork.is_some());
            if count == 0 {
                list = list.child(div().pt_6().text_center().text_color(p.text_2).child(tr("source-empty")));
            }
            if count > 0 {
                let top = loc.cursor as f32 * artwork::ROW_HEIGHT;
                let y = super::playlists::glide("source-ring".into(), top, window, cx);
                list = list.child(
                    div()
                        .absolute()
                        .top(px(y))
                        .left_0()
                        .right_0()
                        .h(px(artwork::ROW_HEIGHT))
                        .rounded_lg()
                        .bg(p.white(0.08))
                        .border_1()
                        .border_color(p.text_2),
                );
            }
            for i in 0..count {
                let item = loc.page.items.get(i);
                let pick = owner.clone();
                let menu = owner.clone();
                let generation = s.generation;
                let mut row = button_surface(("source-row", i), p.white(0.), p.white(0.06), window, cx)
                    .on_mouse_down(MouseButton::Right, move |event, window, cx| {
                        menu.update(cx, |main, cx| {
                            if main.source.generation == generation {
                                main.source_menu(i, event.position, window, cx);
                            }
                        });
                    })
                    .flex()
                    .items_center()
                    .gap_3()
                    .h(px(artwork::ROW_HEIGHT))
                    .px_3()
                    .rounded_lg()
                    .cursor_pointer();
                if let Some(item) = item {
                    if artwork {
                        let mut tile = div()
                            .flex_none()
                            .size(px(36.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(p.white(0.06))
                            .rounded_md()
                            .overflow_hidden();
                        if let Some((image, opacity)) =
                            item.artwork.as_ref().and_then(|u| s.artwork.image(u, window, cx))
                        {
                            tile = tile.child(img(image).size_full().opacity(opacity).rounded_md());
                        } else {
                            tile = tile.child(glyph(item, p.text_2));
                        }
                        row = row.child(tile);
                    }
                    let mut labels = div().flex_1().min_w_0().child(div().truncate().child(item.title.clone()));
                    if let Some(sub) = &item.subtitle {
                        labels = labels.child(
                            div().truncate().text_size(px(text::SMALL.size)).text_color(p.text_2).child(sub.clone()),
                        );
                    }
                    row = row.child(labels);
                    if let Some(ms) = item.duration_ms {
                        row = row.child(
                            div()
                                .text_size(px(text::SMALL.size))
                                .text_color(p.text_2)
                                .child(duration_seconds(ms / 1000)),
                        );
                    }
                    if item.play {
                        row = row.child(icon(Icon::Play, 12., p.accent));
                    }
                } else {
                    row = row.child(div().text_color(p.accent).child(tr("source-next")));
                }
                list = list
                    .child(row.on_click(move |_, window, cx| pick.update(cx, |m, cx| m.source_pick(i, window, cx))));
            }
            root = root.child(list);
        }
        root.into_any_element()
    })
}

#[cfg(test)]
mod tests {
    use super::{
        Browser, Command, Descriptor, Direction, Location, Page, Request, ScrollHandle, Vertical, grid_cursor,
        grid_layout, reveal, tab_names, tr,
    };
    use honeyamp_plugins::source::Tab;

    fn browser() -> Browser {
        Browser {
            active: true,
            selected: Some(("one".into(), [1; 32])),
            descriptor: Some(Descriptor {
                name: "Library".into(),
                icon: None,
                search: true,
                tabs: vec![
                    Tab { id: "artists".into(), title: "Artists".into() },
                    Tab { id: "mix".into(), title: tr("app-playlists").into() },
                ],
            }),
            tab: 1,
            ..Default::default()
        }
    }

    fn location(cursor: usize) -> Location {
        Location {
            request: Request::Search { query: "night".into(), cursor: None },
            page: Page { items: Vec::new(), next_cursor: None, layout: Default::default() },
            cursor,
        }
    }

    #[test]
    fn card_navigation_matches_the_visible_columns_and_the_short_final_row() {
        let grid = grid_layout(666., 450., 10);
        assert_eq!(grid.cols, 4);
        assert_eq!(grid.rows, 3);
        assert_eq!(grid.cover, 150.);
        let step = |at, direction| grid_cursor(&grid, at, &Command::Move(direction));
        assert_eq!(step(0, Direction::Left), 0);
        assert_eq!(step(3, Direction::Right), 3);
        assert_eq!(step(3, Direction::Down), 7);
        assert_eq!(step(7, Direction::Down), 9);
        assert_eq!(step(9, Direction::Down), 9);
        assert_eq!(step(9, Direction::Left), 8);
        assert_eq!(step(8, Direction::Up), 4);
        assert_eq!(grid_cursor(&grid, 1, &Command::Page(Vertical::Down)), 9);
        assert_eq!(grid_cursor(&grid, 9, &Command::HalfPage(Vertical::Up)), 5);
        assert_eq!(grid_cursor(&grid, 9, &Command::Top), 0);
        assert_eq!(grid_cursor(&grid, 0, &Command::Bottom), 9);
    }

    #[test]
    fn restoring_or_resizing_a_grid_reveals_the_selected_card() {
        let scroll = ScrollHandle::new();
        for width in [666., 330., 995.] {
            let grid = grid_layout(width, 420., 100);
            reveal(&grid, &scroll, 63);
            let top = -f32::from(scroll.offset().y);
            assert!(top > 0.);
            assert!(grid.albums_in(grid.visible_rows(top)).contains(&63));
            let y = grid.row_top(grid.row_of(63), false);
            assert!(top <= y && y + grid.cell_height() <= top + grid.height);
        }
        reveal(&grid_layout(666., 420., 100), &scroll, 0);
        assert_eq!(f32::from(scroll.offset().y), 0.);
    }

    #[test]
    fn provider_places_follow_tab_ids_and_do_not_cross_packages() {
        let mut b = browser();
        b.current = Some(location(17));
        b.history.push(location(4));
        b.remember("night");
        b.selected = Some(("two".into(), [1; 32]));
        assert_eq!(b.restore(true), 0);
        assert!(b.current.is_none());
        assert!(b.history.is_empty());
        b.selected = Some(("one".into(), [1; 32]));
        b.descriptor.as_mut().unwrap().tabs.reverse();
        assert_eq!(b.restore(true), 0);
        assert_eq!(b.query, "night");
        assert_eq!(b.current.as_ref().unwrap().cursor, 17);
        assert_eq!(b.history[0].cursor, 4);
        b.remember("night");
        b.selected = Some(("one".into(), [2; 32]));
        assert_eq!(b.restore(true), 0);
        assert!(b.current.is_none());
        assert!(b.saved.is_empty());
    }

    #[test]
    fn built_in_lists_have_a_separate_tab_and_filter() {
        let mut b = browser();
        let descriptor = b.descriptor.as_ref().unwrap();
        let tabs = tab_names(descriptor, true);
        assert_eq!(tabs.len(), 4);
        assert_ne!(tabs[1], tabs[2]);
        assert_eq!(tabs[3].as_ref(), tr("source-local"));
        assert_eq!(tab_names(descriptor, false).len(), 3);
        b.query = "night".into();
        b.active = false;
        b.lists = true;
        b.remember("party");
        assert_eq!(b.restore(true), 2);
        assert_eq!(b.tab, 1);
        assert_eq!(b.query, "night");
        assert_eq!(b.list_filter, "party");
        b.remember("party");
        assert_eq!(b.restore(false), 1);
    }

    #[test]
    fn leaving_invalidates_a_running_request_and_discards_queued_playback() {
        let mut b = browser();
        let started = b.generation;
        b.pending = Some((Request::Resolve { id: "track".into() }, Some(Command::PlayNext)));
        b.cancel_requests();
        assert_ne!(started, b.generation);
        assert!(b.pending.is_none());
    }
}
