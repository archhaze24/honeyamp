//! Only a current, explicit play
//! request can replace the queue, even if an old guest replies after a switch.
pub(crate) mod artwork;
mod form;
mod likes;
mod native;
mod navigation;
mod position;
mod station;
mod stream_likes;
use super::{CenterView, MainWindow};
use crate::{api, app, player};
use gpui::{prelude::*, *};
use honeyamp_core::command::{Command, Direction, Facet, Vertical};
use honeyamp_core::{
    net::playback::Remote,
    player::{Request as PlayerRequest, Target},
    queue::Placement,
};
use honeyamp_i18n::tr;
use honeyamp_plugins::source::{Descriptor, Item, Kind, Layout, Page, Playback, Reply, Request};
use honeyamp_ui::album_grid::{AlbumGrid, AlbumKey};
use honeyamp_ui::{
    controls::button_surface,
    format::duration_seconds,
    icon::{Icon, icon},
    motion::{Clock, Motion, Tween},
    theme::{Frame, text},
};
use std::collections::HashMap;

fn apply_row(remote: &mut Remote, row: Item) {
    if row.liked.is_some() || remote.liked.is_none() {
        remote.liked = row.liked;
        remote.actions = row.actions.or(remote.actions.take());
    }
    remote.artwork = row.artwork.or(remote.artwork.take());
    remote.artist_id = row.artist_id.or(remote.artist_id.take());
    remote.album_id = row.album_id.or(remote.album_id.take());
    remote.disc = row.disc.and_then(|n| n.try_into().ok());
    remote.number = row.number.and_then(|n| n.try_into().ok());
}

#[derive(Default)]
pub(super) struct Browser {
    // Display only. History, actions and navigation always use the live location.
    preview: Option<Location>,
    artwork: artwork::Artwork,
    pub(super) active: bool,
    lists: bool,
    query: String,
    list_filter: String,
    local_place: Option<super::Place>,
    saved: HashMap<String, Saved>,
    selected: Option<api::SourceId>,
    position: Option<position::Position>,
    descriptor: Option<Descriptor>,
    tab: usize,
    current: Option<Location>,
    history: Vec<Location>,
    prefetch: bool,
    resolving: bool,
    station_playing: bool,
    station_light: station::Light,
    reloading: bool,
    generation: u64,
    busy: bool,
    retry: Option<(Request, Option<Command>)>,
    sign_in: bool,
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
    fn current_query(&self) -> &str {
        self.current
            .iter()
            .chain(self.history.iter().rev())
            .find(|loc| matches!(loc.request, Request::Search { .. } | Request::Browse { .. }))
            .map_or("", Location::query)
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
        self.preview = None;
        self.generation += 1;
        self.resolving = false;
        self.reloading = false;
        self.pending = None;
        self.retry = None;
        self.sign_in = false;
    }
}

struct Location {
    request: Request,
    page: Page,
    cursor: usize,
    native: native::View,
}

// Spacers keep the full scroll extent while only nearby rows need labels and images.
fn visible_rows(count: usize, offset: f32, height: f32) -> std::ops::Range<usize> {
    let first = (offset / artwork::ROW_HEIGHT) as usize;
    let rows = if height > 0. { (height / artwork::ROW_HEIGHT).ceil() as usize } else { 32 };
    first.saturating_sub(6).min(count)..first.saturating_add(rows + 6).min(count)
}

impl Location {
    fn reveal_selection(&self) {
        let scroll = &self.native.scroll;
        let index = self.scroll_index();
        let (top, bottom) = if let Some(section) = self.page.sections.get(index) {
            let Some(bounds) = scroll.bounds_for_item(index) else { return };
            if section.layout == Layout::Grid {
                scroll.scroll_to_item(index);
                return;
            }
            let end = self.page.sections.get(index + 1).map_or(self.page.items.len(), |s| s.start);
            let row_height =
                |item: &Item| if item.kind == Kind::Station { station::HEIGHT } else { artwork::ROW_HEIGHT };
            let bottom = f32::from(bounds.bottom() - scroll.bounds().top())
                - self.page.items[self.cursor + 1..end].iter().map(row_height).sum::<f32>();
            let top = if self.cursor == section.start {
                f32::from(bounds.top() - scroll.bounds().top())
            } else {
                bottom - row_height(&self.page.items[self.cursor])
            };
            (top, bottom)
        } else {
            let top = self.cursor as f32 * artwork::ROW_HEIGHT;
            (top, top + artwork::ROW_HEIGHT)
        };
        let height = f32::from(scroll.bounds().size.height);
        let offset = -f32::from(scroll.offset().y);
        let next = offset.clamp((bottom - height).min(top), top);
        if next != offset {
            scroll.set_offset(point(px(0.), px(-next)));
        }
    }

    fn track_context(&self, cx: &App) -> bool {
        self.native.grid.as_ref().map_or_else(
            || self.page.items.get(self.cursor).is_some_and(|item| item.kind == Kind::Track && item.play),
            |grid| grid.read(cx).in_tracks(),
        )
    }

    fn focused_item(&self, cx: &App) -> Option<&Item> {
        if let Some(grid) = &self.native.grid
            && grid.read(cx).in_tracks()
            && let Some((key, i)) = grid.read(cx).track_cursor()
            && let Some((album, page)) = &self.native.panel
            && *album == key
        {
            return page.items.get(i);
        }
        self.page.items.get(self.cursor)
    }
    fn next(&self) -> Option<Request> {
        let mut request = self.request.clone();
        let token = self.page.next_cursor.clone()?;
        match &mut request {
            Request::Submit { cursor, .. }
            | Request::Search { cursor, .. }
            | Request::Browse { cursor, .. }
            | Request::Detail { cursor, .. } => *cursor = Some(token),
            _ => return None,
        }
        Some(request)
    }
    fn scroll_index(&self) -> usize {
        if self.page.sections.is_empty() {
            self.cursor
        } else {
            self.page.sections.partition_point(|s| s.start <= self.cursor).saturating_sub(1)
        }
    }

    fn query(&self) -> &str {
        let Request::Search { query, .. } = &self.request else { return "" };
        self.page.selected_category.as_ref().and_then(|prefix| query.strip_prefix(prefix)).unwrap_or(query).trim()
    }
}

impl MainWindow {
    pub(crate) fn refresh_source(&mut self, cx: &mut Context<Self>) {
        self.source.saved.clear();
        if self.source.selected.is_some() {
            self.fetch_source(Request::Describe, cx);
        }
    }

    fn refresh_source_tabs(&mut self, d: Descriptor, window: &mut Window, cx: &mut Context<Self>) {
        let s = &mut self.source;
        let old = s.descriptor.replace(d).expect("refresh requires a descriptor");
        let d = s.descriptor.as_ref().unwrap();
        let same_start = d.tabs[0].id == old.tabs[0].id;
        let tab = old.tabs.get(s.tab).and_then(|t| d.tabs.iter().position(|v| t.id == v.id));
        s.tab = tab.unwrap_or(0);
        if !s.showing() {
            self.title.update(cx, |title, cx| {
                title.source_return = Some(d.name.clone().into());
                cx.notify();
            });
            return;
        }
        let names = tab_names(d, app::state(cx).config.playlist_tab().is_some());
        let index = if s.lists { d.tabs.len() } else { s.tab };
        self.title.update(cx, |title, cx| {
            title.source_tabs = Some((names, index));
            cx.notify();
        });
        if s.lists {
            s.current = None;
            return;
        }
        if !same_start || tab.is_none() {
            self.source_tab(0, window, cx);
            return;
        }
        s.history.clear();
        if let Some(loc) = &s.current {
            if matches!(loc.request, Request::Submit { .. }) {
                self.source_tab(index, window, cx);
                return;
            }
            s.position = Some(position::Position {
                source: s.selected.clone().unwrap(),
                tab: d.tabs[s.tab].id.clone(),
                start: d.tabs[0].id.clone(),
                local: false,
                cursor: loc.cursor,
                scroll: loc.scroll_offset(cx),
            });
            let request = loc.request.clone();
            s.reloading = true;
            self.fetch_source(request, cx);
        } else {
            self.source_tab(index, window, cx);
        }
    }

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
        self.source.position = None;
        if let Some((id, digest)) = &self.source.selected {
            self.source.saved.retain(|name, saved| name != id || saved.digest == *digest);
        }
        if self.source.selected.is_some() {
            api::browse_local(false, cx);
            self.switch_playlist_library(cx);
            self.source.active = true;
            let owner = cx.weak_entity();
            self.center.update(cx, |center, cx| {
                center.source = Some(owner);
                cx.notify();
            });
            self.fetch_source(Request::Describe, cx);
        }
    }

    pub(super) fn leave_source(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        api::browse_local(true, cx);
        self.switch_playlist_library(cx);
        self.hide_source(window, cx);
        self.schedule_save(cx);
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
        self.source.preview = None;
        let Some(id) = self.source.selected.clone() else { return };
        self.source.retry = None;
        self.source.sign_in = false;
        self.source.resolving = false;
        self.source.generation += 1;
        if self.source.busy {
            self.source.pending = Some((req, action));
            return;
        }
        let generation = self.source.generation;
        let selected_row = match &req {
            Request::Resolve { id } => {
                self.source.current.as_ref().and_then(|loc| loc.focused_item(cx)).filter(|item| item.id == *id).cloned()
            }
            _ => None,
        };
        self.source.prefetch = self
            .source
            .current
            .as_ref()
            .is_some_and(|l| l.next().as_ref() == Some(&req) || l.more_tracks().as_ref() == Some(&req));
        self.source.busy = true;
        let describe = matches!(req, Request::Describe);
        let (preview, cached) = async_channel::bounded(1);
        let job = api::source_job(id.clone(), req.clone(), preview, cx);
        let online = super::setup::plugin_network(cx);
        let handle = self.window_handle;
        let (tx, rx) = async_channel::bounded(1);
        if let Err(e) = std::thread::Builder::new().name("music-source".into()).spawn(move || {
            let position = describe.then(position::Position::load).flatten();
            let _ = tx.try_send((job(), position));
        }) {
            self.source.busy = false;
            self.notify_error(e.to_string(), cx);
            return;
        }
        self.center.update(cx, |_, cx| cx.notify());
        cx.spawn(async move |this, cx| {
            if let Ok(page) = cached.recv().await && action.is_none() && rx.is_empty() {
                let _ = handle.update(cx, |_, window, cx| {
                    let _ = this.update(cx, |this, cx| {
                        if this.source.generation == generation && online.allowed()
                            && api::active_library(cx).as_ref() == Some(&id)
                            && !matches!(req, Request::Detail { .. } if this.source.current.as_ref().is_some_and(|l| l.native.grid.is_some()))
                        {
                            let mut loc = Location { request: req.clone(), page, cursor: 0, native: native::View::default() };
                            loc.sync_grids(&this.grid, window, cx);
                            this.source.preview = Some(loc);
                            this.center.update(cx, |_, cx| cx.notify());
                        }
                    });
                });
            }
            let (result, position) = rx.recv().await.unwrap_or_else(|e| (Err(e.to_string()), None));
            let _ = handle.update(cx, |_, window, cx| {
                let _ = this.update(cx, |this, cx| {
                    this.source.preview = None;
                    this.source.busy = false;
                    this.source.prefetch = false;
                    if let Some((next, action)) = this.source.pending.take() {
                        this.fetch_source_at(next, action, cx);
                        return;
                    }
                    if this.source.generation != generation || api::selected_source(cx).as_ref() != Some(&id) {
                        this.center.update(cx, |_, cx| cx.notify());
                        return;
                    }
                    match result {
                        Ok(Reply::Descriptor(d)) if this.source.descriptor.is_some() => {
                            this.refresh_source_tabs(d, window, cx)
                        }
                        Ok(Reply::Descriptor(d)) => {
                            let position =
                                position.filter(|p| p.matches(&id, &d) && !this.source.saved.contains_key(&id.0));
                            let local = position.as_ref().is_some_and(|p| p.local);
                            this.source.position = position;
                            this.source.descriptor = Some(d);
                            if local {
                                this.leave_source(window, cx);
                            } else {
                                this.source.active = false;
                                this.source_tab(0, window, cx);
                            }
                        }
                        Ok(Reply::Page(page)) => {
                            this.accept_source_page(req, *page, action, window, cx);
                            this.source.restore_position(cx);
                            this.schedule_save(cx);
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
                                            vec![honeyamp_core::store::PlaylistTrack::Local(key)],
                                            cx,
                                        );
                                        return;
                                    }
                                    PlayerRequest::LibrarySelection(id.0, vec![Target::Track(key)], placement)
                                }
                                Playback::Remote { stream } => {
                                    let Request::Resolve { id: track } = req else { return };
                                    let mut item = Remote::new(id.0, id.1, track, &stream);
                                    if let Some(mut row) = selected_row {
                                        if !add {
                                            item.event_context = row.event_context.take();
                                            if placement.is_none() {
                                                item.radio_cursor = row.radio_cursor.take();
                                            }
                                        }
                                        apply_row(&mut item, row);
                                    }
                                    let item = std::sync::Arc::new(item);
                                    if add {
                                        this.add_source_to_playlist(
                                            vec![honeyamp_core::store::PlaylistTrack::Stream(item)],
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
                            if !matches!(req, Request::Resolve { .. }) {
                                this.source.sign_in =
                                    e == honeyamp_core::net::account::SIGN_IN && api::source_login(&id, cx).is_some();
                                this.source.retry = Some((req, action));
                            }
                            if !this.source.sign_in {
                                this.notify_error(e, cx);
                            }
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
        let index = if returning {
            let saved = self.source.restore(playlist.is_some());
            self.source
                .position
                .as_ref()
                .and_then(|p| self.source.descriptor.as_ref()?.tabs.iter().position(|t| t.id == p.tab))
                .unwrap_or(saved)
        } else {
            self.source.position = None;
            index
        };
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
            self.schedule_save(cx);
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
            if let Some(i) = self.source.history.iter().rposition(|l| matches!(l.request, Request::Browse { .. })) {
                self.source.history.truncate(i + 1);
                self.source_back(window, cx);
            } else if self.source.current.is_none() {
                self.source_tab(self.source.tab, window, cx);
            } else {
                self.source.cancel_requests();
            }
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
        if self.source.history.is_empty() {
            return;
        }
        self.source.cancel_requests();
        self.source.position = None;
        if let Some(old) = self.source.history.pop() {
            self.source.current = Some(old);
            self.filter.update(cx, |field, cx| field.set_text(self.source.current_query(), window, cx));
            self.focus_grid(window, cx);
            self.schedule_save(cx);
            self.center.update(cx, |_, cx| cx.notify());
        }
    }

    fn source_pick(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.source.busy && !self.source.prefetch {
            return;
        }
        let Some(loc) = &mut self.source.current else { return };
        loc.cursor = index;
        loc.focus_navigation(None, cx);
        loc.native.set_section(index, cx);
        let request = match loc.page.items.get(index) {
            Some(i) if i.kind == Kind::Station => {
                let Some(cursor) = i.radio_cursor.clone() else { return };
                let station = i.id.clone();
                let name = i.title.clone();
                self.focus_grid(window, cx);
                if self.source.station_status(&station, cx).is_some() {
                    use crate::dispatch::{self, Action, Origin};
                    dispatch::post(Action::Command(Command::PlayPause), Origin::Window, cx);
                } else if !self.source.resolving {
                    self.start_station(station, cursor, name, cx);
                }
                return;
            }
            Some(i) if i.open => Request::Detail { id: i.id.clone(), cursor: None },
            Some(i) if i.play => Request::Resolve { id: i.id.clone() },
            _ => return,
        };
        self.focus_grid(window, cx);
        self.fetch_source(request, cx);
    }

    fn start_station(&mut self, station: String, cursor: String, name: String, cx: &mut Context<Self>) {
        let Some(id) = self.source.selected.clone() else { return };
        self.source.cancel_requests();
        let generation = self.source.generation;
        self.source.resolving = true;
        self.center.update(cx, |_, cx| cx.notify());
        let job = api::start_radio_job(id.clone(), station, cursor, cx);
        cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(async move { job() }).await;
            let _ = this.update(cx, |this, cx| {
                if this.source.generation != generation
                    || !this.source.active
                    || api::selected_source(cx).as_ref() != Some(&id)
                {
                    return;
                }
                this.source.resolving = false;
                this.center.update(cx, |_, cx| cx.notify());
                match result {
                    Ok(track) => {
                        api::interrupt_playlists(true, cx);
                        player::with(cx, |p, _| {
                            p.source_request(PlayerRequest::SourceTracks(
                                id.0,
                                Some(name),
                                vec![honeyamp_core::store::PlaylistTrack::Stream(track)],
                                None,
                            ))
                        });
                    }
                    Err(e) => this.notify_error(e, cx),
                }
            });
        })
        .detach();
    }

    pub(crate) fn selected_source_item(&self, source: &api::SourceId, cx: &App) -> Option<Item> {
        let s = &self.source;
        if !s.active || (s.busy && !s.prefetch) || s.lists || s.selected.as_ref() != Some(source) {
            return None;
        }
        let loc = s.current.as_ref()?;
        loc.focused_item(cx).cloned()
    }

    pub(crate) fn update_source_item(
        &mut self,
        source: &api::SourceId,
        kind: Kind,
        id: &str,
        state: &honeyamp_plugins::source::ItemState,
        cx: &mut Context<Self>,
    ) {
        if kind == Kind::Track {
            self.update_stream_like(source, id, state, cx);
        }
        if self.source.selected.as_ref() != Some(source) {
            return;
        }
        for loc in self.source.current.iter_mut().chain(&mut self.source.history) {
            let panel = loc.native.panel.iter_mut().flat_map(|(_, page)| &mut page.items);
            for item in loc.page.items.iter_mut().chain(loc.page.subject.as_deref_mut()).chain(panel) {
                if item.kind == kind && item.id == id {
                    item.apply_state(state);
                }
            }
            loc.sync_likes(cx);
        }
        self.center.update(cx, |_, cx| cx.notify());
    }

    fn source_menu(&mut self, index: usize, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        use crate::dispatch::{Action, Origin};
        use honeyamp_ui::context_menu::ContextMenu;
        let Some(source) = self.source.selected.clone() else { return };
        let Some(loc) = self.source.current.as_mut() else { return };
        if self.source.busy && !self.source.prefetch || index >= loc.page.items.len() {
            return;
        }
        loc.cursor = index;
        loc.focus_navigation(None, cx);
        loc.native.set_section(index, cx);
        let Some(item) = loc.focused_item(cx) else { return };
        let context = if loc.track_context(cx) {
            honeyamp_core::keymap::Context::Album
        } else {
            honeyamp_core::keymap::Context::Grid
        };
        let mut items: Vec<_> = api::item_actions(&source, cx)
            .into_iter()
            .filter(|(action, _)| item.allows_action(action))
            .map(|(action, label)| {
                let label = loc.page.action_labels.get(&action).cloned().unwrap_or(label);
                let command = Command::Plugin { id: source.0.clone(), action };
                super::mouse::menu_action(
                    &label,
                    context,
                    Some(command.clone()),
                    Action::Command(command),
                    Origin::Window,
                    cx,
                )
            })
            .collect();
        let mut add = |label, command: Command| {
            items.insert(
                0,
                super::mouse::menu_action(
                    tr(label),
                    context,
                    Some(command.clone()),
                    Action::Command(command),
                    Origin::Window,
                    cx,
                ),
            )
        };
        if item.artist_id.is_some() {
            add("app-show-artist", Command::GotoCursor(Facet::Artist));
        }
        if item.album_id.is_some() {
            add("app-show-album", Command::GotoCursor(Facet::Album));
        }
        if item.kind == Kind::Track && item.play
            || matches!(item.kind, Kind::Album | Kind::Playlist) && item.open && loc.native.grid.is_some()
        {
            if app::state(cx).config.library.playlists {
                add("playlist-add", Command::AddToPlaylist);
            }
            add("app-enqueue", Command::QueueAdd);
            add("app-play-next", Command::PlayNext);
        }
        if item.play {
            add("app-play", Command::Activate);
        }
        if item.open {
            if matches!(item.kind, Kind::Album | Kind::Playlist) && loc.native.grid.is_some() {
                add(if item.kind == Kind::Album { "app-play-album" } else { "app-play" }, Command::PlayAlbum);
            }
            add("ui-open", Command::Open);
        }
        if items.is_empty() {
            return;
        }
        self.focus_grid(window, cx);
        self.context_menu = Some(ContextMenu::new(position, items));
        self.center.update(cx, |_, cx| cx.notify());
        cx.notify();
    }

    pub(super) fn source_command(&mut self, cmd: &Command, window: &mut Window, cx: &mut Context<Self>) -> bool {
        // A preview has no actionable IDs. Never dispatch to the page underneath.
        if self.source.preview.is_some() {
            if matches!(cmd, Command::Back | Command::Close) {
                self.source_back(window, cx);
                return true;
            }
            return super::grid_cursor_action(cmd)
                || matches!(
                    cmd,
                    Command::Move(_)
                        | Command::Top
                        | Command::Bottom
                        | Command::Page(_)
                        | Command::HalfPage(_)
                        | Command::GotoCursor(_)
                        | Command::AddToPlaylist
                        | Command::TagNotes
                        | Command::Like
                        | Command::RevealCursor
                        | Command::SelectionOrder
                );
        }
        if matches!(cmd, Command::Like) {
            // Preserve header focus until the command has picked its subject.
            return false;
        }
        if matches!(cmd, Command::Open | Command::Activate) && self.source.retry.is_some() {
            self.retry_source(cx);
            return true;
        }
        if self.form_command(cmd, window, cx)
            || self.navigation_command(cmd, window, cx)
            || self.native_command(cmd, window, cx)
        {
            return true;
        }
        match cmd {
            Command::ContextMenu => {
                if let Some(loc) = &self.source.current {
                    self.source_menu(loc.cursor, loc.native.scroll.bounds().center(), window, cx);
                }
            }
            Command::Back | Command::Close => self.source_back(window, cx),
            Command::PlayNext | Command::QueueAdd | Command::AddToPlaylist => {
                if matches!(cmd, Command::AddToPlaylist) && !app::state(cx).config.library.playlists {
                    return true;
                }
                if (!self.source.busy || self.source.prefetch)
                    && let Some(item) = self
                        .source
                        .current
                        .as_ref()
                        .and_then(|loc| loc.page.items.get(loc.cursor))
                        .filter(|item| item.play && item.kind == Kind::Track)
                {
                    self.fetch_source_at(Request::Resolve { id: item.id.clone() }, Some(cmd.clone()), cx);
                }
            }
            Command::Open | Command::Activate => {
                if matches!(cmd, Command::Activate)
                    && let Some(item) = self
                        .source
                        .current
                        .as_ref()
                        .and_then(|loc| loc.page.items.get(loc.cursor))
                        .filter(|i| i.play && i.kind == Kind::Track)
                {
                    self.fetch_source(Request::Resolve { id: item.id.clone() }, cx);
                } else if let Some(current) = &self.source.current {
                    self.source_pick(current.cursor, window, cx)
                }
            }
            Command::Move(Direction::Left | Direction::Right) => {
                if matches!(cmd, Command::Move(Direction::Left)) {
                    self.source_back(window, cx);
                } else if let Some(loc) = &self.source.current
                    && loc.page.items.get(loc.cursor).is_some_and(|item| item.open)
                {
                    self.source_pick(loc.cursor, window, cx);
                }
            }
            Command::Move(_) | Command::Top | Command::Bottom | Command::Page(_) | Command::HalfPage(_) => {
                if let Some(loc) = &mut self.source.current {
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
                    let count = loc.page.items.len();
                    loc.cursor = loc.cursor.saturating_add_signed(delta).min(count.saturating_sub(1));
                    loc.native.set_section(loc.cursor, cx);
                    if let Some(grid) = &loc.native.grid {
                        grid.update(cx, |g, cx| g.select_key(AlbumKey(loc.cursor as u64), cx));
                    }
                    loc.reveal_selection();
                    self.schedule_save(cx);
                    self.center.update(cx, |_, cx| cx.notify());
                }
            }
            Command::GotoCursor(facet) => {
                let id = self.source.current.as_ref().and_then(|l| l.focused_item(cx)).and_then(|item| match facet {
                    Facet::Artist => item.artist_id.clone(),
                    Facet::Album => item.album_id.clone(),
                    _ => None,
                });
                if let Some(id) = id {
                    self.fetch_source(Request::Detail { id, cursor: None }, cx);
                }
            }
            Command::RevealCursor => {
                if let Some(loc) = &self.source.current {
                    loc.reveal_selection();
                    self.center.update(cx, |_, cx| cx.notify());
                }
            }
            Command::TagNotes | Command::SelectionOrder => {}
            _ => return super::grid_cursor_action(cmd),
        }
        true
    }
}

fn builtin_name() -> String {
    format!("{} · {}", tr("app-playlists"), tr("source-local"))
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

fn glyph(item: &Item, color: Rgba) -> Svg {
    use honeyamp_plugins::source::Icon as Glyph;
    let kind = match item.kind {
        Kind::Artist | Kind::Station => Glyph::Radio,
        Kind::Album => Glyph::Disc,
        Kind::Playlist | Kind::Collection => Glyph::Folder,
        Kind::Track => Glyph::Music,
    };
    source_icon(kind, color)
}

pub(super) fn render(owner: Entity<MainWindow>, window: &mut Window, cx: &mut Context<CenterView>) -> AnyElement {
    let content = render_page(owner.clone(), window, cx);
    let source = &owner.read(cx).source;
    let preview = source.preview.is_some();
    if !preview && (source.current.is_none() || (!source.busy && !source.resolving && source.retry.is_none())) {
        return content;
    }
    let retry = source.retry.as_ref().map(|_| source.retry_label(cx));
    let p = Frame::begin(window, cx).palette;
    let notice = div().absolute().bottom_2().right_2().rounded_full().bg(p.overlay).text_color(p.text);
    let notice = if let Some(label) = retry {
        notice.child(
            honeyamp_ui::controls::Button::new("source-retry", label)
                .on_click(move |_, _, cx| owner.update(cx, |m, cx| m.retry_source(cx))),
        )
    } else {
        notice.px_3().py_1().text_size(px(text::SMALL.size)).child(tr("source-loading"))
    };
    div()
        .relative()
        .size_full()
        .child(content)
        .when(preview, |root| root.child(div().absolute().inset_0().occlude()))
        .child(notice)
        .into_any_element()
}

fn render_page(owner: Entity<MainWindow>, window: &mut Window, cx: &mut Context<CenterView>) -> AnyElement {
    let frame = Frame::begin(window, cx);
    let p = frame.palette;
    owner.update(cx, |main, cx| {
        main.prepare_source(cx);
        let s = &mut main.source;
        let mut root = div().size_full().flex().flex_col().text_color(p.text);
        if s.current.is_none() && s.preview.is_none() {
            if s.retry.is_some() {
                let retry = owner.clone();
                let button = honeyamp_ui::controls::Button::new("source-retry", s.retry_label(cx))
                    .on_click(move |_, _, cx| retry.update(cx, |m, cx| m.retry_source(cx)));
                if s.sign_in
                    && let Some(d) = &s.descriptor
                {
                    return root
                        .child(super::views::empty_message(&frame, d.name.clone(), None, Some(button)).flex_1())
                        .into_any_element();
                }
                return root
                    .child(super::views::empty_message(&frame, tr("source-load-error"), None, Some(button)).flex_1())
                    .into_any_element();
            }
            if s.busy {
                return root
                    .child(super::views::empty_message(&frame, tr("source-loading"), None, None).flex_1())
                    .into_any_element();
            }
        }
        if let Some(loc) = s.preview.as_ref().or(s.current.as_ref()) {
            root = root.children(navigation::header(&owner, loc, s, &frame, false, window, cx));
            if let Some(heading) = &loc.page.heading {
                let mut profile = div().flex().items_center().gap_3().pb_3().px_3();
                if let Some(url) = &heading.artwork {
                    let mut tile = div().size(px(72.)).flex_none().rounded_full().bg(p.white(0.06)).overflow_hidden();
                    if let Some((image, opacity)) = s.artwork.image(url, window, cx) {
                        tile = tile.child(img(image).size_full().rounded_full().opacity(opacity));
                    }
                    profile = profile.child(tile);
                }
                let menu = owner.clone();
                root = root.child(
                    profile
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(
                                    div()
                                        .truncate()
                                        .font_family(frame.display_font.clone())
                                        .font_weight(FontWeight::BOLD)
                                        .text_size(px(text::HEADING.size))
                                        .line_height(px(text::HEADING.line))
                                        .mb_1()
                                        .child(heading.title.clone()),
                                )
                                .children(
                                    heading
                                        .subtitle
                                        .as_ref()
                                        .map(|sub| div().truncate().text_color(p.text_2).child(sub.clone())),
                                ),
                        )
                        .on_mouse_down(MouseButton::Right, move |event, _, cx| {
                            menu.update(cx, |main, cx| main.subject_menu(event.position, cx));
                        }),
                );
                root = root.children(navigation::header(&owner, loc, s, &frame, true, window, cx));
            }
            if let Some(form) = &loc.page.form {
                return root.child(form::render(owner.clone(), form, loc, window, cx)).into_any_element();
            }
            if loc.page.sections.is_empty()
                && let Some(grid) = &loc.native.grid
            {
                return root
                    .child(div().flex_1().min_h_0().child(grid.clone().cached(StyleRefinement::default().size_full())))
                    .into_any_element();
            }
            let transition = window.use_keyed_state("source-reveal", cx, |_, _| (None, Tween::fixed(1.)));
            let amount = transition.update(cx, |(prev, tween), cx| {
                let clock = Clock::global(cx);
                let now = clock.now();
                if *prev != Some(loc.native.revision) {
                    *prev = Some(loc.native.revision);
                    *tween = clock.tween_at(now, 0., 1., Motion::REFLOW);
                }
                if !tween.done(now) {
                    honeyamp_ui::debug::animate(window, cx, "source page");
                }
                tween.value(now)
            });
            let body = div().relative().opacity(0.65 + 0.35 * amount).flex_1().min_h_0();
            let mut list = body.id("source-items").overflow_y_scroll().track_scroll(&loc.native.scroll);
            let count = loc.page.items.len();
            let artwork = loc.page.items.iter().any(|item| item.artwork.is_some() || item.kind == Kind::Track);
            let ranked = loc.page.items.iter().any(|item| item.rank.is_some());
            if count == 0 {
                return root
                    .child(super::views::empty_message(&frame, tr("source-empty"), None, None).flex_1())
                    .into_any_element();
            }
            if loc.page.sections.is_empty()
                && loc.native.navigation.is_none()
                && !(count == 1 && loc.page.items[0].kind == Kind::Station)
            {
                let top = loc.cursor as f32 * artwork::ROW_HEIGHT;
                let y = super::playlists::glide(("source-ring", loc.native.revision).into(), top, window, cx);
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
            let mut row_at = |i: usize| {
                let item = loc.page.items.get(i);
                if let Some(station) = item.filter(|item| item.kind == Kind::Station)
                    && (!loc.page.sections.is_empty() || count == 1)
                {
                    return station::card(&owner, s, station, i, &frame, window, cx).into_any_element();
                }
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
                    if ranked {
                        row = row.child(
                            div()
                                .flex_none()
                                .w(px(42.))
                                .text_right()
                                .text_color(p.text_2)
                                .child(item.rank.map(|n| n.to_string()).unwrap_or_default()),
                        );
                    }
                    if item.kind == Kind::Station {
                        row = row.child(
                            div()
                                .flex_none()
                                .size(px(36.))
                                .rounded_full()
                                .bg(p.accent)
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(icon(Icon::Play, 16., p.text)),
                        );
                    } else if artwork {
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
                    if let Some(sub) = &item.subtitle
                        && !loc.page.heading.as_ref().is_some_and(|heading| &heading.title == sub)
                    {
                        labels = labels.child(
                            div().truncate().text_size(px(text::SMALL.size)).text_color(p.text_2).child(sub.clone()),
                        );
                    }
                    row = row.child(labels);
                    if let Some((liked, label)) = likes::heart(item, &loc.page) {
                        let like = owner.clone();
                        let show =
                            liked || item.kind != Kind::Track || (loc.native.navigation.is_none() && loc.cursor == i);
                        row = row.group("source-track").child(
                            honeyamp_ui::controls::like_button(("source-like", i), liked, label, window, cx)
                                .when(!show, |button| {
                                    button.opacity(0.).group_hover("source-track", |style| style.opacity(1.))
                                })
                                .on_click(move |_, w, cx| {
                                    cx.stop_propagation();
                                    like.update(cx, |main, cx| {
                                        if main.source.generation != generation {
                                            return;
                                        }
                                        if let Some(loc) = &mut main.source.current {
                                            loc.focus_navigation(None, cx);
                                            loc.native.set_section(i, cx);
                                            loc.cursor = i;
                                        }
                                        main.focus_grid(w, cx);
                                        main.like_source_item(cx);
                                    })
                                }),
                        );
                    }
                    if let Some(ms) = item.duration_ms {
                        row = row.child(
                            div()
                                .text_size(px(text::SMALL.size))
                                .text_color(p.text_2)
                                .child(duration_seconds(ms / 1000)),
                        );
                    }
                    if item.play && item.kind != Kind::Station {
                        row = row.child(icon(Icon::Play, 12., p.accent));
                    }
                }
                row.when(!loc.page.sections.is_empty() && loc.native.navigation.is_none() && loc.cursor == i, |r| {
                    r.bg(p.white(0.08)).border_1().border_color(p.text_2)
                })
                .on_click(move |_, window, cx| pick.update(cx, |m, cx| m.source_pick(i, window, cx)))
                .into_any_element()
            };
            if loc.page.sections.is_empty() {
                let scroll = &loc.native.scroll;
                let visible =
                    visible_rows(count, -f32::from(scroll.offset().y), f32::from(scroll.bounds().size.height));
                let spacer = |n: usize| div().h(px(n as f32 * artwork::ROW_HEIGHT));
                list = list
                    .child(spacer(visible.start))
                    .children(visible.clone().map(row_at))
                    .child(spacer(count - visible.end));
                root = root.child(list);
            } else {
                let mut blocks = Vec::new();
                for (i, section) in loc.page.sections.iter().enumerate() {
                    let end = loc.page.sections.get(i + 1).map_or(count, |s| s.start);
                    let single_station =
                        end == section.start + 1 && loc.page.items[section.start].kind == Kind::Station;
                    let mut block = div().w_full().when(!single_station, |block| {
                        block.child(
                            div()
                                .px_3()
                                .py_2()
                                .text_size(px(text::TITLE.size))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(section.title.clone()),
                        )
                    });
                    let grid =
                        loc.native.sections.iter().find(|(r, _)| r.start == section.start).map(|(_, g)| g.clone());
                    if grid.is_none() {
                        block = block.children((section.start..end).map(&mut row_at));
                    }
                    blocks.push((block, grid));
                }
                root =
                    root.child(div().flex_1().min_h_0().child(honeyamp_ui::sized::sized_rows(move |bounds, _, cx| {
                        let width = f32::from(bounds.size.width);
                        let height = f32::from(bounds.size.height);
                        for (mut block, grid) in blocks {
                            if let Some(grid) = grid {
                                let g = grid.read(cx);
                                let metrics = g.metrics();
                                let cols = metrics.columns_for(width).max(1);
                                let layout = honeyamp_ui::album_grid::GridLayout::new(
                                    metrics,
                                    g.len(),
                                    cols,
                                    width,
                                    height,
                                    vec![],
                                );
                                let h = if g.open_album().is_some() {
                                    height - 40.
                                } else {
                                    layout.total_height(true).min(height - 40.)
                                };
                                block = block.child(div().h(px(h.max(1.))).w_full().child(grid));
                            }
                            list = list.child(block);
                        }
                        // GPUI clips a scroll container on both axes. Extend its mask into the
                        // gutters and keep the grid aligned with the unsectioned library.
                        let gutter = 48.;
                        div().size_full().child(list.h_full().mx(px(-gutter)).px(px(gutter))).into_any_element()
                    })));
            }
        }
        root.into_any_element()
    })
}

#[cfg(test)]
mod tests {
    use super::{Browser, Command, Descriptor, Location, Page, Request, artwork, tab_names, tr, visible_rows};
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
            page: Page {
                form: None,
                links: Vec::new(),
                heading: None,
                subject: None,
                action_labels: Default::default(),
                liked_collection: false,
                categories: Vec::new(),
                selected_category: None,
                sections: Vec::new(),
                items: Vec::new(),
                next_cursor: None,
                layout: Default::default(),
            },
            cursor,
            native: Default::default(),
        }
    }

    #[test]
    fn row_window_stays_put_as_a_chart_grows() {
        let offset = artwork::ROW_HEIGHT * 200.5;
        let height = artwork::ROW_HEIGHT * 10.;
        let rows = visible_rows(250, offset, height);
        assert!(rows.contains(&200) && rows.contains(&210));
        assert_eq!(visible_rows(500, offset, height), rows);
        assert_eq!(visible_rows(0, offset, height), 0..0);
        assert_eq!(visible_rows(10, 0., 0.), 0..10);
    }

    #[test]
    fn removed_tab_discards_its_history_and_uses_the_configured_start() {
        let mut b = browser();
        b.current = Some(location(8));
        b.history.push(location(5));
        b.remember("night");
        b.descriptor.as_mut().unwrap().tabs.pop();
        assert_eq!(b.restore(false), 0);
        assert!(b.current.is_none() && b.history.is_empty());
        assert!(b.query.is_empty());
    }

    #[test]
    fn detail_pages_keep_the_latest_search_text() {
        let mut b = browser();
        b.history.push(location(0));
        let mut detail = location(1);
        detail.request = Request::Detail { id: "artist".into(), cursor: None };
        b.history.push(detail);
        assert_eq!(b.current_query(), "night");
        b.current = Some(location(0));
        b.current.as_mut().unwrap().request = Request::Browse { tab: "home".into(), cursor: None };
        assert_eq!(b.current_query(), "");
    }

    #[test]
    fn restoring_a_tab_respects_new_start_preferences_and_package_changes() {
        let b = browser();
        let mut d = b.descriptor.unwrap();
        let source = b.selected.unwrap();
        let place = super::position::Position {
            source: source.clone(),
            start: "artists".into(),
            tab: "mix".into(),
            local: false,
            cursor: 16,
            scroll: 120.,
        };
        assert!(place.matches(&source, &d));
        d.tabs[1].title = "New label".into();
        assert!(place.matches(&source, &d));
        assert!(!place.matches(&("one".into(), [2; 32]), &d));
        d.tabs.swap(0, 1);
        assert!(!place.matches(&source, &d));
        d.tabs.swap(0, 1);
        d.tabs.pop();
        assert!(!place.matches(&source, &d));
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
