//! The service owns its normal pages. A separate local tab presents the listener's
//! copies with the same rows, focus, filter and keyboard navigation.

use super::{Browser, Command, Context, MainWindow, Window, api, player, tr};
use crate::api::offline::{Change, Library, Worker};
use gpui::{App, AppContext, Task};
use honeyamp_core::{
    net::{
        offline::{Error, Pin, Restriction},
        playback::Remote,
    },
    player::Request as PlayerRequest,
    queue::Placement,
    store::PlaylistTrack,
};
use honeyamp_plugins::source::{Heading, Item, Kind, Page, Reply, Request, Tab};
use honeyamp_ui::context_menu::{ContextMenu, MenuHandle, MenuItem};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

// Control characters cannot occur in a provider's validated tab or item IDs.
const TAB: &str = "\u{1f}offline";
const UPDATE: &str = "\u{1f}update";

#[derive(Default)]
pub(super) struct State {
    library: Option<Library>,
    expiry: Option<Task<()>>,
    pub(super) menu: MenuHandle,
    pub(super) describing: bool,
    pub(super) restore_tabs: bool,
    job: Option<Arc<AtomicBool>>,
    queued: VecDeque<Change>,
}

impl Drop for State {
    fn drop(&mut self) {
        self.cancel();
    }
}

impl State {
    pub(super) fn busy(&self) -> bool {
        self.job.is_some()
    }

    // Derive the button on the UI thread. A job can start or finish while the list loads.
    pub(super) fn action(&self) -> Option<Item> {
        let library = self.library.as_ref()?;
        let (label, subtitle) = if self.busy() {
            ("offline-cancel", None)
        } else if library.lists.is_empty() {
            return None;
        } else {
            let subtitle = if library.pending > library.restrictions.len() {
                Some(tr("offline-incomplete").into())
            } else {
                (!library.restrictions.is_empty()).then(|| tr("offline-restricted").into())
            };
            ("offline-update", subtitle)
        };
        Some(folder(UPDATE.into(), Kind::Collection, tr(label).into(), subtitle))
    }

    fn queue_if_busy(&mut self, change: Change) -> Option<Change> {
        if !self.busy() {
            return Some(change);
        }
        let duplicate = self.queued.iter().any(|queued| match (&change, queued) {
            (Change::Keep(a), Change::Keep(b)) => a.kind == b.kind && a.id == b.id,
            (Change::Remove(a), Change::Remove(b)) => a.kind == b.kind && a.id == b.id,
            (Change::Update, Change::Update) => true,
            _ => false,
        });
        // Only the most recent network token is still valid when the worker
        // finishes. Verify access before starting any waiting downloads.
        if matches!(change, Change::Reconnect) {
            if !matches!(self.queued.front(), Some(Change::Reconnect)) {
                self.queued.push_front(change);
            }
        } else if !duplicate && !change.automatic() {
            self.queued.push_back(change);
        }
        None
    }

    fn cancel(&mut self) {
        self.queued.clear();
        if let Some(job) = self.job.take() {
            job.store(true, Ordering::Release);
        }
    }

    pub(super) fn set(&mut self, snapshot: Option<Library>, cx: &mut Context<MainWindow>) {
        self.expiry = snapshot.as_ref().map(|library| {
            let at = Duration::from_secs(library.valid_until);
            cx.spawn(async move |this, cx| {
                loop {
                    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
                    if now >= at {
                        break;
                    }
                    // Bound very long grants and recheck the wall clock on wake.
                    cx.background_executor().timer((at - now).min(Duration::from_secs(86400))).await;
                }
                let Ok(Some((source, refresh))) = this.update(cx, |this, cx| {
                    let source = this.source.selected.clone()?;
                    if this.source.showing_offline() {
                        // Reloading the visible page replaces this timer and rereads the library.
                        this.reload_offline(&source, cx);
                        return None;
                    }
                    let read = api::offline::read(&source, cx);
                    Some((source, cx.background_spawn(async move { read() })))
                }) else {
                    return;
                };
                // Another tab can still have an offline search or a track menu open.
                let snapshot = refresh.await;
                let _ = this.update(cx, |this, cx| {
                    if this.source.selected.as_ref() == Some(&source) {
                        this.source.offline.set(snapshot, cx);
                        this.reload_offline(&source, cx);
                    }
                });
            })
        });
        self.library = snapshot;
    }
}

pub(super) fn local(req: &Request) -> bool {
    match req {
        Request::Browse { tab, .. } => tab == TAB,
        Request::Detail { id, .. } => id.starts_with(TAB),
        _ => false,
    }
}

fn key(pin: &Pin) -> String {
    format!("{TAB}/{}/{}", if pin.kind == Kind::Playlist { "playlist" } else { "album" }, pin.id)
}

fn count(available: usize, total: usize) -> String {
    honeyamp_i18n::format("offline-available", &[("count", available.into()), ("total", total.into())])
}

fn track_item(track: &Remote, available: bool, library: &Library) -> Item {
    let mut row = api::offline::item(track);
    if !available {
        row.play = false;
        row.duration_ms = row.duration_ms.filter(|ms| *ms != 0);
        let reason = match library.restrictions.get(&track.id) {
            Some(Restriction::TooLarge) => tr("offline-too-large"),
            Some(Restriction::NotCacheable) => tr("offline-not-cacheable"),
            None if track.offline_placeholder() => {
                // A provider can supply its own explanation in place of the artist.
                row.subtitle = row.subtitle.filter(|s| !s.is_empty());
                return row;
            }
            None => tr("offline-unavailable"),
        };
        row.subtitle =
            Some(if track.artist.is_empty() { reason.into() } else { format!("{reason} · {}", track.artist) });
    }
    row
}

fn folder(id: String, kind: Kind, title: String, subtitle: Option<String>) -> Item {
    Item {
        id,
        kind,
        title,
        subtitle,
        open: true,
        play: false,
        explicit: false,
        rank: None,
        duration_ms: None,
        disc: None,
        number: None,
        artist_id: None,
        album_id: None,
        liked: None,
        actions: Some(Vec::new()),
        artwork: None,
        radio_cursor: None,
        queue_metadata: None,
        playlist_edit: None,
        event_context: None,
    }
}

fn render(library: &Library, req: &Request) -> Option<Reply> {
    let mut page: Page = serde_json::from_value(serde_json::json!({"items":[]})).ok()?;
    let available: HashSet<_> = library.available.iter().map(|t| t.id.as_str()).collect();
    let ready = |track: &Remote| available.contains(track.id.as_str());
    match req {
        Request::Browse { tab, .. } if tab == TAB => {
            for (pin, tracks) in &library.lists {
                if pin.kind == Kind::Track {
                    if let Some(track) = tracks.first().filter(|t| !ready(t)) {
                        page.items.push(track_item(track, false, library));
                    }
                } else {
                    let playable = tracks.iter().filter(|t| ready(t)).count();
                    page.items.push(folder(key(pin), pin.kind, pin.title.clone(), Some(count(playable, tracks.len()))));
                }
            }
            page.items.extend(library.available.iter().map(api::offline::item));
        }
        Request::Detail { id, .. } => {
            let (pin, tracks) = library.lists.iter().find(|(pin, _)| pin.kind != Kind::Track && key(pin) == *id)?;
            let playable = tracks.iter().filter(|t| ready(t)).count();
            page.heading = Some(Heading {
                title: pin.title.clone(),
                subtitle: Some(count(playable, tracks.len())),
                artwork: None,
            });
            page.items.extend(tracks.iter().map(|track| track_item(track, ready(track), library)));
        }
        _ => return None,
    }
    Some(Reply::Page(Box::new(page)))
}

pub(super) fn load(
    req: &Request,
    name: String,
    worker: Option<Worker>,
    busy: bool,
    online: bool,
    service: impl FnOnce() -> Result<Reply, String>,
) -> (Result<Reply, String>, Option<Library>) {
    if local(req) {
        let data = worker.and_then(|worker| worker.discover(false));
        let result = data.as_ref().and_then(|lib| render(lib, req)).ok_or_else(|| tr("offline-unavailable").into());
        return (result, data);
    }
    let Some(worker) = worker.filter(|_| matches!(req, Request::Describe)) else {
        return (service(), None);
    };
    let (mut reply, data) = if online {
        let reply = service();
        let data = worker.discover(reply.is_ok() && !busy);
        (Some(reply), data)
    } else {
        // A provider with no saved grant may still have local sign-in or setup pages.
        let Some(data) = worker.discover(false) else { return (service(), None) };
        (None, Some(data))
    };
    let Some(data) = data else { return (reply.expect("live reply"), None) };
    let tab = Tab { id: TAB.into(), title: tr("offline-tab").into() };
    if let Some(Ok(Reply::Descriptor(descriptor))) = reply.as_mut() {
        descriptor.tabs.push(tab);
    } else {
        let descriptor = serde_json::from_value(serde_json::json!({
            "name":name, "tabs":[tab], "search":true
        }))
        .expect("local service descriptor");
        reply = Some(Ok(Reply::Descriptor(descriptor)));
    }
    (reply.expect("offline fallback"), Some(data))
}

impl Browser {
    pub(super) fn showing_offline(&self) -> bool {
        self.current.as_ref().is_some_and(|loc| local(&loc.request))
    }

    pub(super) fn stale_offline_page(&self, request: &Request, revision: u64) -> bool {
        local(request) && self.tab_changed_at.is_some_and(|changed| revision <= changed)
    }

    pub(super) fn offline_empty(&self) -> &'static str {
        tr(if self.offline.library.as_ref().is_some_and(|lib| lib.can_pin) {
            "offline-empty"
        } else {
            "offline-cache-empty"
        })
    }

    pub(in crate::main_window) fn offline_retry(&self) -> bool {
        self.active && self.offline.library.is_none() && self.retry.as_ref().is_some_and(|(req, _)| local(req))
    }

    pub(super) fn forget_offline_page(&mut self) {
        // A failed refresh must not leave the old tracks visible or selectable.
        self.current = None;
        self.preview = None;
        self.history.clear();
        self.position = None;
        self.query.clear();
        self.reloading = false;
        self.opening_destination = false;
        self.failure = super::PageFailure::Retry;
        self.retry = Some((Request::Browse { tab: TAB.into(), cursor: None }, None));
    }

    pub(super) fn finish_offline_request(&mut self, generation: u64) {
        if std::mem::take(&mut self.offline.describing) {
            // Back or a new filter can supersede the descriptor before the online tabs arrive.
            self.offline.restore_tabs = self.generation != generation && self.offline_only();
        }
    }

    fn take_offline_reconnect(&mut self) -> bool {
        self.in_flight.is_none() && !self.offline.busy() && std::mem::take(&mut self.offline.restore_tabs)
    }

    fn sync_offline_action(&mut self) {
        for loc in self.current.iter_mut().chain(&mut self.history) {
            if matches!(&loc.request, Request::Browse {tab, ..} if tab == TAB)
                && let Some(hit) = &mut loc.native.filter
            {
                hit.invalidate_last_row();
            }
            if let Some(button) = loc.page.items.last_mut().filter(|row| row.id == UPDATE)
                && let Some(action) = self.offline.action()
            {
                *button = action;
            }
        }
    }

    pub(super) fn offline_only(&self) -> bool {
        self.descriptor.as_ref().is_some_and(|d| d.tabs.first().is_some_and(|tab| tab.id == TAB))
    }
}

impl MainWindow {
    pub(super) fn reconnect_offline(&mut self, cx: &mut Context<Self>) {
        let needs_access = self.source.offline.library.is_none()
            && self.source.selected.as_ref().is_some_and(|id| api::offline::supported(id, cx));
        if self.source.offline.describing && self.source.pending.is_none() {
            // The old descriptor can omit Offline after losing its network token.
            // Replace it before restoring tabs, or the cursor jumps to another tab.
            self.fetch_source(Request::Describe, cx);
        } else if self.source.offline_only() || needs_access {
            self.source.offline.restore_tabs = true;
            self.restore_offline_tabs(cx);
        } else if self.source.offline.busy() || self.source.offline.library.is_some() {
            self.change_offline(Change::Reconnect, cx);
        }
    }

    pub(super) fn restore_offline_tabs(&mut self, cx: &mut Context<Self>) {
        if self.source.take_offline_reconnect()
            && super::super::setup::plugin_network(cx).allowed()
            && self.source.selected == api::selected_source(cx)
        {
            self.refresh_source(cx);
        }
    }

    pub(in crate::main_window) fn retry_offline(&mut self, cx: &mut Context<Self>) {
        if !self.source.offline.busy() {
            // Retry the access check. Data Saver still requires an explicit update.
            self.change_offline(Change::Reconnect, cx);
            self.center.update(cx, |_, cx| cx.notify());
        }
    }

    pub(super) fn background_offline(&mut self, cx: &mut Context<Self>) {
        if self.source.offline.job.is_none()
            && self
                .source
                .offline
                .library
                .as_ref()
                .is_some_and(|lib| lib.pending != 0 || lib.lists.iter().any(|(pin, _)| pin.kind == Kind::Playlist))
            && super::super::setup::plugin_network(cx).allowed()
        {
            self.change_offline(Change::Resume, cx);
        }
    }

    fn change_offline(&mut self, change: Change, cx: &mut Context<Self>) {
        let Some(id) = self.source.selected.clone() else { return };
        let Some(session) = api::active_session(&id, cx) else { return };
        let Some(worker) = Worker::new(&id, cx) else { return };
        let automatic = change.automatic();
        let failure = match change {
            Change::Keep(_) => "offline-keep-failed",
            Change::Remove(_) => "offline-remove-failed",
            _ => "offline-incomplete",
        };
        let removing = matches!(change, Change::Remove(_));
        let cached = matches!(&change, Change::Keep(item) if item.kind == Kind::Track &&
            self.source.offline.library.as_ref().is_some_and(|lib| lib.available.iter().any(|t| t.id == item.id)));
        if !removing && !cached && !super::super::setup::plugin_network(cx).allowed() {
            self.notify_error(tr("offline-retry").to_owned(), cx);
            return;
        }
        let Some(change) = self.source.offline.queue_if_busy(change) else { return };
        let cancel = Arc::new(AtomicBool::new(false));
        self.source.offline.job = Some(cancel.clone());
        if !automatic && !removing {
            self.show_offline_progress(cx);
        }
        let stop = cancel.clone();
        let (tx, rx) = async_channel::bounded(1);
        let started = std::thread::Builder::new().name("offline-music".into()).spawn(move || {
            let mut refreshed = Vec::new();
            let result = worker.run(change, stop, &mut refreshed);
            let _ = tx.try_send((result, refreshed));
        });
        if started.is_err() {
            self.source.offline.cancel();
            self.dismiss_offline_progress(cx);
            self.notify_error(tr(failure).into(), cx);
            return;
        }
        self.source.sync_offline_action();
        if self.source.showing_offline() {
            self.center.update(cx, |_, cx| cx.notify());
        }
        cx.spawn(async move |this, cx| {
            let (outcome, refreshed) = rx.recv().await.unwrap_or_else(|_| (Err(Error::Incomplete), Vec::new()));
            let _ = this.update(cx, |this, cx| {
                if !this.source.offline.job.as_ref().is_some_and(|job| Arc::ptr_eq(job, &cancel)) {
                    return;
                }
                this.source.offline.job = None;
                this.dismiss_offline_progress(cx);
                if this.source.selected.as_ref() != Some(&id) || api::active_session(&id, cx) != Some(session) {
                    this.source.offline.cancel();
                    return;
                }
                for next in &mut this.source.offline.queued {
                    if let Change::Remove(pin) = next
                        && let Some((_, updated)) = refreshed.iter().find(|(old, _)| old == pin)
                    {
                        pin.clone_from(updated);
                    }
                }
                if let Ok(result) = outcome {
                    this.source.offline.set(Some(result.library), cx);
                    if result.offer {
                        this.notify_plugin(tr("offline-offer").into(), false, cx);
                    } else if result.restricted {
                        this.notify_error(tr("offline-restricted").into(), cx);
                    } else if result.failed {
                        this.notify_error(tr("offline-incomplete").into(), cx);
                    } else if !automatic {
                        this.notify_plugin(tr("offline-updated").into(), false, cx);
                    }
                } else if matches!(outcome, Err(Error::Denied)) {
                    this.source.offline.queued.retain(|change| matches!(change, Change::Reconnect));
                    this.source.offline.set(None, cx);
                    if this.source.showing_offline() {
                        this.source.forget_offline_page();
                    } else if !this.source.offline_retry() {
                        this.notify_error(tr("offline-unavailable").into(), cx);
                    }
                } else if !automatic {
                    this.notify_error(tr(failure).into(), cx);
                }
                while !this.source.offline.busy() {
                    let Some(next) = this.source.offline.queued.pop_front() else { break };
                    this.change_offline(next, cx);
                }
                this.reload_offline(&id, cx);
            });
        })
        .detach();
    }

    pub(in crate::main_window) fn audio_cache_changed(&mut self, cx: &mut Context<Self>) {
        let Some(source) = api::selected_source(cx) else { return };
        let Some(session) = self.source.listened.session else { return };
        if self.source.selected.as_ref() == Some(&source) && api::active_session(&source, cx) == Some(session) {
            self.reload_offline(&source, cx);
        }
    }

    pub(super) fn reload_offline(&mut self, source: &api::SourceId, cx: &mut Context<Self>) {
        // A saved count or row action can become obsolete while its menu is open.
        if self.context_menu.as_ref().is_some_and(|menu| self.source.offline.menu.matches(menu)) {
            self.dismiss_menu(cx);
        }
        self.source.sync_offline_action();
        self.source.invalidate_tabs(source, &[TAB]);
        cx.set_global(api::offline::Changed(source.clone()));
        self.restore_offline_tabs(cx);
        if self.source.active
            && self.source.offline.library.is_some()
            && let Some((req, _)) = self.source.retry.as_ref().filter(|(req, _)| local(req))
        {
            // Access was restored or the last pin was removed while its detail was open.
            self.fetch_source(req.clone(), cx);
        } else if self.source.showing_offline() {
            self.reload_changed_tab(cx);
        }
        self.center.update(cx, |_, cx| cx.notify());
    }

    fn stop_offline(&mut self, cx: &mut Context<Self>) {
        self.source.offline.cancel();
        self.dismiss_offline_progress(cx);
        if let Some(source) = self.source.selected.clone() {
            self.reload_offline(&source, cx);
        }
    }

    pub(super) fn offline_menu(&self, item: &Item, cx: &mut Context<Self>) -> Vec<MenuItem> {
        let Some(lib) = self.source.offline.library.as_ref() else { return Vec::new() };
        let Some(id) = self.source.selected.clone() else { return Vec::new() };
        let Some(session) = api::active_session(&id, cx) else { return Vec::new() };
        let mut menu = Vec::new();
        let local = self.source.showing_offline();
        let pin = lib
            .lists
            .iter()
            .find(|(pin, _)| {
                pin.kind == item.kind
                    && if local && pin.kind != Kind::Track { key(pin) == item.id } else { pin.id == item.id }
            })
            .map(|(pin, _)| pin.clone());
        let can_keep = lib.can_pin
            && match item.kind {
                Kind::Track => item.play,
                Kind::Album | Kind::Playlist => item.open && !local,
                _ => false,
            };
        let owner = cx.weak_entity();
        let current = move |cx: &App| {
            api::selected_source(cx).as_ref() == Some(&id) && api::active_session(&id, cx) == Some(session)
        };
        if pin.is_some() || can_keep {
            let label = if pin.is_some() { "offline-remove" } else { "offline-keep" };
            let current = current.clone();
            let owner = owner.clone();
            let item = item.clone();
            menu.push(MenuItem::new(tr(label), None, move |_, cx| {
                if current(cx) {
                    let change = pin.clone().map_or_else(|| Change::Keep(Box::new(item.clone())), Change::Remove);
                    let _ = owner.update(cx, |this, cx| this.change_offline(change, cx));
                }
            }));
        }
        if self.source.offline.job.is_some() || !lib.lists.is_empty() && local {
            let busy = self.source.offline.job.is_some();
            menu.push(MenuItem::new(tr(if busy { "offline-cancel" } else { "offline-update" }), None, move |_, cx| {
                if current(cx) {
                    let _ = owner.update(cx, |this, cx| {
                        if busy {
                            this.stop_offline(cx);
                        } else {
                            this.change_offline(Change::Update, cx);
                        }
                    });
                }
            }));
        }
        menu
    }

    pub(super) fn offline_command(&mut self, cmd: &Command, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.source.showing_offline()
            || self.source.current.as_ref().is_some_and(|loc| loc.native.navigation.is_some())
        {
            return false;
        }
        match cmd {
            Command::Like | Command::AddToPlaylist | Command::Download | Command::CopyFile => {
                let edit = matches!(cmd, Command::Like | Command::AddToPlaylist);
                let message = if edit && super::super::setup::plugin_network(cx).allowed() {
                    "offline-edit-service"
                } else {
                    "offline-retry"
                };
                self.notify_error(tr(message).to_owned(), cx);
            }
            Command::Activate
            | Command::Open
            | Command::PlayAlbum
            | Command::PlaySelection
            | Command::PlayNext
            | Command::QueueAdd => {
                if let Some(loc) = self.source.current.as_ref().filter(|_| !self.source.blocks_input()) {
                    self.pick_offline(loc.cursor, cmd, window, cx);
                }
            }
            _ => return false,
        }
        true
    }

    pub(super) fn pick_offline(
        &mut self,
        index: usize,
        cmd: &Command,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.source.showing_offline() {
            return false;
        }
        let Some(item) = self.source.current.as_ref().and_then(|loc| loc.page.items.get(index)).cloned() else {
            return true;
        };
        // Play in the original order. Queue commands still take just the highlighted track.
        if item.kind == Kind::Track
            && !matches!(cmd, Command::PlayNext | Command::QueueAdd)
            && self.play_filtered(index, window, cx)
        {
            return true;
        }
        let Some(loc) = &mut self.source.current else { return true };
        loc.select_item(index, cx);
        self.focus_grid(window, cx);
        if item.id == UPDATE {
            if !matches!(cmd, Command::Activate | Command::Open) || self.source.offline.action().is_none() {
                return true;
            }
            if self.source.offline.job.is_some() {
                self.stop_offline(cx);
            } else {
                self.change_offline(Change::Update, cx);
            }
        } else if item.kind != Kind::Track && matches!(cmd, Command::Activate | Command::Open) {
            self.fetch_source(Request::Detail { id: item.id, cursor: None }, cx);
        } else {
            let placement = match cmd {
                Command::QueueAdd => Some(Placement::End),
                Command::PlayNext => Some(Placement::Next),
                _ => None,
            };
            self.play_offline(&item, index, placement, false, cx);
        }
        true
    }

    pub(super) fn play_offline_heading(&mut self, shuffle: bool, cx: &mut Context<Self>) {
        if let Some(item) = self.source.current.as_ref().and_then(|loc| loc.page.items.first()).cloned() {
            self.play_offline(&item, 0, None, shuffle, cx);
        }
    }

    fn play_offline(
        &mut self,
        item: &Item,
        index: usize,
        placement: Option<Placement>,
        shuffle: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(loc) = self.source.current.as_ref() else { return };
        let Some(source) = self.source.selected.clone() else { return };
        let Some(session) = api::active_session(&source, cx) else { return };
        let Some(library) = &self.source.offline.library else { return };
        let (title, mut ids, selected) = if item.kind != Kind::Track {
            let Some((pin, tracks)) = library.lists.iter().find(|(pin, _)| key(pin) == item.id) else { return };
            (pin.title.clone(), tracks.iter().map(|t| t.id.clone()).collect(), 0)
        } else if placement.is_some() {
            (item.title.clone(), vec![item.id.clone()], 0)
        } else {
            let tracks = loc.page.items.iter().filter(|i| i.kind == Kind::Track).map(|i| i.id.clone()).collect();
            let start = loc.page.items.iter().take(index).filter(|i| i.kind == Kind::Track).count();
            let name = loc.page.heading.as_ref().map_or_else(|| tr("offline-tab").to_owned(), |h| h.title.clone());
            (name, tracks, start)
        };
        if shuffle {
            fastrand::shuffle(&mut ids);
        }
        let selection =
            Selection { source, session, generation: self.source.generation, title, ids, selected, placement };
        let ready = selection.ready(library);
        if ready.is_empty() {
            self.notify_error(tr("offline-unavailable").into(), cx);
        } else if ready.len() == selection.ids.len() {
            self.enqueue_offline(selection, ready, cx);
        } else {
            let anchor = loc.menu_anchor(cx);
            let owner = cx.weak_entity();
            let label = honeyamp_i18n::format("offline-play", &[("count", ready.len().into())]);
            let confirm = MenuItem::new(label, None, move |_, cx| {
                let _ = owner.update(cx, |this, cx| this.enqueue_offline(selection.clone(), ready.clone(), cx));
            });
            let menu = ContextMenu::new(anchor, vec![confirm]);
            self.source.offline.menu = menu.handle();
            menu.navigate_edge(true);
            menu.present(&mut self.context_menu, cx);
            cx.notify();
        }
    }

    fn enqueue_offline(&mut self, selection: Selection, expected: Vec<usize>, cx: &mut Context<Self>) {
        if !selection.current(self, cx) {
            return;
        }
        let read = api::offline::read(&selection.source, cx);
        let (choice, previous, done) = cx.default_global::<api::PlaylistOrder>().reserve(selection.placement);
        cx.spawn(async move |this, cx| {
            let _done = done;
            let resolved = cx.background_spawn(async move { read() }).await;
            if let Some(previous) = previous {
                let _ = previous.recv().await;
            }
            let _ = this.update(cx, |this, cx| {
                if choice.superseded() || !selection.current(this, cx) {
                    return;
                }
                let Some(library) = resolved.filter(|lib| selection.ready(lib) == expected) else {
                    this.notify_error(tr("offline-unavailable").into(), cx);
                    this.reload_offline(&selection.source, cx);
                    return;
                };
                let by_id: HashMap<_, _> = library.available.into_iter().map(|t| (t.id.clone(), Arc::new(t))).collect();
                let start = expected.iter().position(|&i| i >= selection.selected).unwrap_or(0);
                let tracks =
                    expected.into_iter().map(|i| PlaylistTrack::Stream(by_id[&selection.ids[i]].clone())).collect();
                choice.accepted();
                let request = PlayerRequest::SourceTracks(
                    selection.source.0,
                    Some(selection.title),
                    tracks,
                    start,
                    selection.placement,
                );
                player::with(cx, |p, _| p.source_request(request));
                if let Some(place) = selection.placement {
                    this.show_feedback(super::super::feedback::queued(place, None), cx);
                }
            });
        })
        .detach();
    }
}

#[derive(Clone)]
struct Selection {
    source: api::SourceId,
    session: u64,
    generation: u64,
    title: String,
    ids: Vec<String>,
    selected: usize,
    placement: Option<Placement>,
}

impl Selection {
    fn current(&self, main: &MainWindow, cx: &App) -> bool {
        let playback = api::service_playback(&self.source, cx);
        main.source.generation == self.generation
            && api::active_library(cx).as_ref() == Some(&self.source)
            && api::active_session(&self.source, cx) == Some(self.session)
            && playback.resolver
            && !playback.other_device
            && !playback.external
    }

    fn ready(&self, library: &Library) -> Vec<usize> {
        let ids: HashSet<_> = library.available.iter().map(|t| t.id.as_str()).collect();
        self.ids.iter().enumerate().filter_map(|(i, id)| ids.contains(id.as_str()).then_some(i)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn track(id: &str) -> Remote {
        let metadata = serde_json::from_value(json!({
            "title":id, "artist":"Sky", "album":"Blue", "duration_ms":1000, "extension":"flac"
        }))
        .unwrap();
        Remote::from_metadata("demo".into(), [1; 32], id.into(), metadata).in_session(3).for_offline()
    }

    #[test]
    fn only_missing_copies_show_their_storage_restriction() {
        let library = Library {
            available: vec![],
            lists: vec![],
            can_pin: true,
            pending: 3,
            restrictions: HashMap::from([
                ("long".into(), Restriction::TooLarge),
                ("live".into(), Restriction::NotCacheable),
            ]),
            valid_until: 1,
        };
        for (id, label) in
            [("long", "offline-too-large"), ("live", "offline-not-cacheable"), ("paused", "offline-unavailable")]
        {
            let item = track(id);
            let missing = track_item(&item, false, &library);
            assert!(!missing.play);
            assert_eq!(missing.subtitle.unwrap(), format!("{} · Sky", tr(label)));
            assert_eq!(track_item(&item, true, &library), api::offline::item(&item));
        }
    }

    #[test]
    fn missing_provider_rows_keep_one_explanation_and_never_invent_a_duration() {
        let library = Library {
            available: vec![],
            lists: vec![],
            can_pin: true,
            pending: 2,
            restrictions: HashMap::new(),
            valid_until: 1,
        };
        let row = |data| {
            let item = serde_json::from_value(data).unwrap();
            let missing = Remote::unavailable_offline("demo".into(), [1; 32], item);
            track_item(&missing, false, &library)
        };
        let empty = row(json!({"id":"lost","kind":"track","title":"Unavailable"}));
        assert_eq!(empty.title, "Unavailable");
        assert!(!empty.play && empty.duration_ms.is_none() && empty.subtitle.is_none());
        let known =
            row(json!({"id":"held","kind":"track","title":"Sky","subtitle":"Unavailable · Blue","duration_ms":9000}));
        assert_eq!(known.subtitle.as_deref(), Some("Unavailable · Blue"));
        assert!(!known.play && known.duration_ms == Some(9000));
    }

    #[test]
    fn selections_keep_occurrences_and_skip_missing_ids() {
        let mut library = Library {
            available: vec![],
            lists: vec![],
            can_pin: true,
            pending: 0,
            restrictions: HashMap::new(),
            valid_until: 1,
        };
        let selection = Selection {
            source: ("demo".into(), [1; 32]),
            session: 3,
            generation: 1,
            title: "Test".into(),
            ids: ["one", "gone", "two", "one"].map(String::from).into(),
            selected: 1,
            placement: None,
        };
        assert!(selection.ready(&library).is_empty());
        library.available = vec![track("two"), track("one")];
        assert_eq!(selection.ready(&library), [0, 2, 3]);
        library.available.push(track("gone"));
        assert_eq!(selection.ready(&library), [0, 1, 2, 3]);
    }

    #[test]
    fn a_local_page_never_calls_the_provider_even_when_access_has_expired() {
        for request in [
            Request::Browse { tab: TAB.into(), cursor: None },
            Request::Detail { id: format!("{TAB}/album/record"), cursor: None },
        ] {
            let (reply, data) = load(&request, "Music".into(), None, false, true, || panic!("called service"));
            assert!(reply.is_err());
            assert!(data.is_none());
        }
    }

    #[test]
    fn losing_offline_access_drops_the_selection_and_retries_the_tab_instead_of_the_detail() {
        use super::super::tests::{browser, location};
        let mut b = browser();
        let mut loc = location(1);
        loc.request = Request::Detail { id: format!("{TAB}/playlist/mix"), cursor: None };
        b.current = Some(loc);
        b.history.push(location(0));
        b.preview = Some(location(0));
        b.query = "old title".into();
        b.reloading = true;
        b.forget_offline_page();
        assert!(b.needs_first_page() && b.offline_retry());
        assert!(b.history.is_empty() && b.query.is_empty() && !b.reloading);
        assert!(matches!(&b.retry, Some((Request::Browse { cursor: None, .. }, None))));
        assert!(!b.accepts_row(1, (0, None)));
        b.active = false;
        assert!(!b.offline_retry());
    }

    #[test]
    fn a_cache_only_service_never_suggests_unavailable_pin_actions() {
        let mut b = super::super::tests::browser();
        for can_pin in [true, false] {
            b.offline.library = Some(Library {
                lists: vec![],
                available: vec![],
                can_pin,
                pending: 0,
                restrictions: HashMap::new(),
                valid_until: 1,
            });
            let message = if can_pin { "offline-empty" } else { "offline-cache-empty" };
            assert_eq!(b.offline_empty(), tr(message));
        }
    }

    #[test]
    fn offline_detail_and_parent_reload_once_per_cache_change() {
        let mut browser = super::super::tests::browser();
        let source = browser.selected.clone().unwrap();
        browser.descriptor.as_mut().unwrap().tabs[browser.tab].id = TAB.into();
        let parent = Request::Browse { tab: TAB.into(), cursor: None };
        let detail = Request::Detail { id: format!("{TAB}/album/record"), cursor: None };
        browser.generation = 4;
        browser.in_flight = Some(4);
        assert!(!browser.stale_offline_page(&detail, 4));
        browser.invalidate_tabs(&source, &[TAB]);
        assert!(!browser.can_refresh());
        assert!(browser.stale_offline_page(&detail, 4));
        assert!(!browser.stale_offline_page(&Request::Detail { id: "record".into(), cursor: None }, 4));

        browser.in_flight = None;
        browser.generation += 1;
        assert!(browser.can_refresh());
        assert!(!browser.stale_offline_page(&detail, browser.generation));
        assert!(browser.stale_offline_page(&parent, 3));
        assert!(!browser.stale_offline_page(&parent, browser.generation));
        browser.invalidate_tabs(&source, &[TAB]);
        assert!(browser.stale_offline_page(&detail, browser.generation));
    }

    #[test]
    fn reconnect_waits_for_the_local_read_and_the_download_once() {
        let mut b = super::super::tests::browser();
        b.in_flight = Some(3);
        b.offline.restore_tabs = true;
        assert!(!b.take_offline_reconnect());
        b.offline.job = Some(Arc::new(AtomicBool::new(false)));
        b.in_flight = None;
        assert!(!b.take_offline_reconnect());
        b.offline.cancel();
        assert!(b.take_offline_reconnect());
        assert!(!b.take_offline_reconnect());
    }

    #[test]
    fn back_during_reconnect_retries_the_descriptor_once_while_only_offline_is_visible() {
        let mut b = super::super::tests::browser();
        b.descriptor.as_mut().unwrap().tabs[0].id = TAB.into();
        b.offline.describing = true;
        let generation = b.generation;
        b.cancel_requests();
        b.finish_offline_request(generation);
        assert!(b.take_offline_reconnect());
        assert!(!b.offline.describing);
        b.offline.describing = true;
        b.finish_offline_request(b.generation);
        assert!(!b.take_offline_reconnect());

        b.descriptor.as_mut().unwrap().tabs[0].id = "songs".into();
        b.offline.describing = true;
        b.finish_offline_request(generation);
        assert!(!b.take_offline_reconnect());
    }

    #[test]
    fn a_slow_download_changes_the_action_in_the_filter_and_its_original_list() {
        use super::super::tests::{browser, location};
        let mut b = browser();
        b.offline.library = Some(Library {
            lists: vec![],
            available: vec![],
            can_pin: true,
            pending: 2,
            restrictions: HashMap::new(),
            valid_until: 1,
        });
        let page = || {
            let mut loc = location(1);
            loc.request = Request::Browse { tab: TAB.into(), cursor: None };
            loc.page.items = vec![
                api::offline::item(&track("one")),
                folder(
                    UPDATE.into(),
                    Kind::Collection,
                    tr("offline-update").into(),
                    Some(tr("offline-incomplete").into()),
                ),
            ];
            loc
        };
        b.current = Some(page());
        b.history.push(page());
        b.offline.job = Some(Arc::new(AtomicBool::new(false)));
        b.sync_offline_action();
        for list in b.current.iter().chain(&b.history) {
            assert_eq!(list.cursor, 1);
            assert_eq!(list.page.items[0].id, "one");
            let button = &list.page.items[1];
            assert_eq!(button.title, tr("offline-cancel"));
            assert!(button.subtitle.is_none());
        }
        b.offline.cancel();
        assert!(b.offline.action().is_none());
    }

    #[test]
    fn consecutive_pins_wait_their_turn_and_stop_cancels_the_batch() {
        let mut state = State::default();
        let keep = |id| Change::Keep(Box::new(api::offline::item(&track(id))));
        assert!(state.queue_if_busy(keep("a")).is_some());
        let active = Arc::new(AtomicBool::new(false));
        state.job = Some(active.clone());
        for change in [
            keep("b"),
            keep("c"),
            keep("b"),
            Change::Reconnect,
            Change::Update,
            Change::Update,
            Change::Resume,
            Change::Reconnect,
        ] {
            assert!(state.queue_if_busy(change).is_none());
        }
        assert!(!active.load(Ordering::Acquire));
        assert_eq!(state.queued.len(), 4);
        assert!(matches!(state.queued.pop_front(), Some(Change::Reconnect)));
        assert!(matches!(state.queued.pop_front(),Some(Change::Keep(item)) if item.id=="b"));
        assert!(matches!(state.queued.pop_front(),Some(Change::Keep(item)) if item.id=="c"));
        state.cancel();
        assert!(state.queued.is_empty());
        assert!(active.load(Ordering::Acquire));
    }
}
