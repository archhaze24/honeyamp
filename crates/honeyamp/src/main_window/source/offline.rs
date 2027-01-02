//! The service owns its normal pages. A separate local tab presents the listener's
//! copies with the same rows, focus, filter and keyboard navigation.

mod actions;
mod covers;
mod progress;

use super::{Browser, Command, Context, MainWindow, Window, api, player, tr};
use crate::api::offline::{Change, Library, Worker};
pub(super) use actions::Save;
use gpui::{App, AppContext, Task};
use honeyamp_core::{
    net::{
        offline::{Error, Pin, Restriction},
        playback::{QueueList, Remote},
    },
    player::{QueueView, Request as PlayerRequest},
    queue::{EntryId, Placement},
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

// Control characters cannot occur in a provider's validated tab IDs.
const TAB: &str = "\u{1f}offline";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OfflineAction {
    Update,
    Stop,
}

impl OfflineAction {
    pub(in crate::main_window) fn label(self) -> &'static str {
        tr(match self {
            Self::Update => "offline-update",
            Self::Stop => "offline-cancel",
        })
    }
}

#[derive(Default)]
pub(super) struct State {
    library: Option<Library>,
    can_update: bool,
    incomplete: HashMap<String, (usize, usize)>,
    pub(super) images: covers::Images,
    saving: Option<(Kind, String)>,
    progress: Option<progress::Chip>,
    expiry: Option<Task<()>>,
    pub(super) menu: MenuHandle,
    pub(super) describing: bool,
    pub(super) restore_tabs: bool,
    job: Option<Arc<AtomicBool>>,
    queued: VecDeque<Change>,
    stop_metadata: Arc<AtomicBool>,
}

impl Drop for State {
    fn drop(&mut self) {
        self.cancel();
    }
}

impl State {
    pub(super) fn can_pin(&self) -> bool {
        self.library.as_ref().is_some_and(|lib| lib.can_pin)
    }

    pub(super) fn busy(&self) -> bool {
        self.job.is_some()
    }

    fn action(&self) -> Option<OfflineAction> {
        self.library.as_ref()?;
        // An access check or a removal is not a download. Show Stop only
        // while the progress indicator can cancel the current transfer.
        if self.busy() && self.progress.is_some() {
            Some(OfflineAction::Stop)
        } else {
            self.can_update.then_some(OfflineAction::Update)
        }
    }

    fn queue_if_busy(&mut self, change: Change) -> Option<Change> {
        if !self.busy() {
            return Some(change);
        }
        if let Change::Keep(item) = &change
            && self.saving(item)
        {
            return None;
        }
        let duplicate = self.queued.iter().any(|queued| match (&change, queued) {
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
            let at = self.queued.iter().position(|c| matches!(c, Change::Metadata { .. })).unwrap_or(self.queued.len());
            self.queued.insert(at, change);
        }
        self.update_priority();
        None
    }

    fn update_priority(&self) {
        let waiting = self.job.as_ref().is_some_and(|job| job.load(Ordering::Acquire))
            || self.queued.iter().any(|change| !matches!(change, Change::Metadata { .. }));
        self.stop_metadata.store(waiting, Ordering::Release);
    }

    fn stop(&mut self) {
        self.queued.clear();
        self.saving = None;
        self.progress = None;
        if let Some(job) = &self.job {
            job.store(true, Ordering::Release);
        }
        self.stop_metadata.store(true, Ordering::Release);
    }

    fn cancel(&mut self) {
        self.stop();
        self.job = None;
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
        self.replace_library(snapshot);
    }

    fn replace_library(&mut self, snapshot: Option<Library>) {
        // Check for missing covers once per snapshot, not on every keystroke or scroll.
        self.can_update = snapshot.as_ref().is_some_and(|lib| !lib.lists.is_empty() || lib.needs_covers());
        self.incomplete.clear();
        if let Some(lib) = &snapshot
            && !lib.pending.is_empty()
        {
            // Count entries as the Offline tab does, including repeats. A
            // pending pin can already be playable from the ordinary cache.
            let available: HashSet<_> = lib.available.iter().map(|t| t.id.as_str()).collect();
            for (pin, tracks) in &lib.lists {
                if tracks.iter().any(|t| lib.pending.contains(&t.id)) {
                    let ready = playable_count(tracks, &available);
                    self.incomplete.insert(key(pin), (ready, tracks.len()));
                }
            }
        }
        self.images.bind(snapshot.as_ref());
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
    let kind = match pin.kind {
        Kind::Playlist => "playlist",
        Kind::Track => "track",
        _ => "album",
    };
    format!("{TAB}/{kind}/{}", pin.id)
}

fn playable_count(tracks: &[Remote], available: &HashSet<&str>) -> usize {
    tracks.iter().filter(|track| available.contains(track.id.as_str())).count()
}

pub(super) fn count(available: usize, total: usize) -> String {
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

fn album_artist(tracks: &[Remote]) -> Option<&str> {
    let tracks = tracks.iter().filter(|t| !t.offline_placeholder());
    if let Some(name) = tracks.clone().filter_map(|t| t.album_artist.as_deref()).map(str::trim).find(|s| !s.is_empty())
    {
        return Some(name);
    }
    let mut names = tracks.map(|t| t.artist.trim()).filter(|s| !s.is_empty());
    let first = names.next()?;
    Some(if names.all(|name| name == first) { first } else { tr("offline-various") })
}

fn folder_subtitle(kind: Kind, tracks: &[Remote], ready: usize) -> String {
    let availability = count(ready, tracks.len());
    if kind == Kind::Album
        && let Some(artist) = album_artist(tracks)
    {
        format!("{artist} · {availability}")
    } else {
        availability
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
                    let subtitle = folder_subtitle(pin.kind, tracks, playable_count(tracks, &available));
                    page.items.push(folder(key(pin), pin.kind, pin.title.clone(), Some(subtitle)));
                }
            }
            page.items.extend(library.available.iter().map(api::offline::item));
        }
        Request::Detail { id, .. } => {
            let (pin, tracks) = library.lists.iter().find(|(pin, _)| pin.kind != Kind::Track && key(pin) == *id)?;
            let playable = playable_count(tracks, &available);
            page.heading = Some(Heading {
                title: pin.title.clone(),
                subtitle: Some(folder_subtitle(pin.kind, tracks, playable)),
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
    let tab = offline_tab();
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

fn offline_tab() -> Tab {
    Tab { id: TAB.into(), title: tr("offline-tab").into() }
}

impl Browser {
    fn append_offline_tab(&mut self) -> bool {
        let Some(descriptor) = self.descriptor.as_mut() else { return false };
        if self.offline.library.is_some() || self.offline.busy() || descriptor.tabs.iter().any(|tab| tab.id == TAB) {
            return false;
        }
        descriptor.tabs.push(offline_tab());
        true
    }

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

    // The control updates the whole offline library. Keep it out of the media
    // rows, including filtered copies and the pages in navigation history.
    pub(in crate::main_window) fn offline_action(&self) -> Option<OfflineAction> {
        if self.active && matches!(&self.current.as_ref()?.request, Request::Browse { tab, .. } if tab == TAB) {
            self.offline.action()
        } else {
            None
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

    // Only the grant is current. Keep the listener's destination, cursor and
    // history instead of applying an older descriptor or reopening the tab.
    pub(super) fn restore_offline_access(&mut self, source: &api::SourceId, library: Library, cx: &mut Context<Self>) {
        if !self.source.append_offline_tab() {
            return;
        }
        self.source.offline.set(Some(library), cx);
        if self.source.showing()
            && let Some(descriptor) = &self.source.descriptor
        {
            let names = super::tab_names(descriptor);
            crate::platform::menu::source_views(Some(&names), cx);
            let index = self.source.tab;
            self.title.update(cx, |title, cx| {
                title.source_tabs = Some((names, index));
                cx.notify();
            });
        }
        cx.set_global(api::offline::Changed(source.clone()));
        self.center.update(cx, |_, cx| cx.notify());
        self.background_offline(cx);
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
            && self.source.offline.library.as_ref().is_some_and(|lib| {
                !lib.pending.is_empty()
                    || lib.lists.iter().any(|(pin, _)| pin.kind == Kind::Playlist)
                    || !super::super::setup::plugin_network(cx).saving_data()
                        && (lib.needs_covers() || !lib.lists.is_empty())
            })
            && super::super::setup::plugin_network(cx).allowed()
        {
            self.change_offline(Change::Resume, cx);
        }
    }

    fn change_offline(&mut self, change: Change, cx: &mut Context<Self>) {
        let Some(id) = self.source.selected.clone() else { return };
        let Some(session) = api::active_session(&id, cx) else { return };
        let Some(mut worker) = Worker::new(&id, cx) else { return };
        // A deferred lyrics pass can outlive a partial download. It must not
        // clear that error or announce that the missing audio was saved.
        let requested = matches!(change, Change::Keep(_) | Change::Update | Change::Remove(_));
        let failure = match change {
            Change::Keep(_) => "offline-keep-failed",
            Change::Remove(_) => "offline-remove-failed",
            _ => "offline-incomplete",
        };
        let removing = matches!(change, Change::Remove(_));
        let cached = matches!(&change, Change::Keep(item) if item.kind == Kind::Track &&
            self.source.offline.library.as_ref().is_some_and(|lib| lib.available.iter().any(|t| t.id == item.id)));
        if !removing && !cached && !super::super::setup::plugin_network(cx).allowed() {
            if matches!(change, Change::Metadata { .. }) {
                return;
            }
            self.offline_error(tr("offline-retry"), cx);
            return;
        }
        let Some(change) = self.source.offline.queue_if_busy(change) else {
            self.refresh_task(cx);
            self.center.update(cx, |_, cx| cx.notify());
            return;
        };
        if requested {
            self.dismiss_offline_error(cx);
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.source.offline.job = Some(cancel.clone());
        self.source.offline.stop_metadata = worker.stop_metadata.clone();
        self.source.offline.update_priority();
        self.source.offline.progress = match &change {
            Change::Keep(item) => {
                self.source.offline.saving = Some((item.kind, item.id.clone()));
                Some(progress::Chip::new(&cancel, Some(item.title.clone())))
            }
            Change::Update => Some(progress::Chip::new(&cancel, None)),
            _ => None,
        };
        self.refresh_task(cx);
        let stop = cancel.clone();
        let (tx, rx) = async_channel::bounded(1);
        let (updates, progress) = async_channel::bounded(1);
        let started = std::thread::Builder::new().name("offline-music".into()).spawn(move || {
            let mut refreshed = Vec::new();
            let result = worker.run(change, stop, &mut refreshed, |counts| {
                let _ = updates.force_send(counts);
            });
            // Stopping a transfer keeps completed recordings and the pin. A
            // cancellation during a write can end the worker before its snapshot.
            let partial =
                if result.is_err() && !matches!(result, Err(Error::Denied)) { worker.discover(false) } else { None };
            let _ = tx.try_send((result, refreshed, partial));
        });
        if started.is_err() {
            self.source.offline.cancel();
            self.refresh_task(cx);
            if requested {
                self.notify_error(tr(failure).into(), cx);
            }
            return;
        }
        self.center.update(cx, |_, cx| cx.notify());
        cx.spawn(async move |this, cx| {
            while let Ok(counts) = progress.recv().await {
                let _ = this.update(cx, |this, cx| this.offline_progress(&cancel, counts, cx));
            }
            let (outcome, refreshed, partial) =
                rx.recv().await.unwrap_or_else(|_| (Err(Error::Incomplete), Vec::new(), None));
            let _ = this.update(cx, |this, cx| {
                if !this.source.offline.job.as_ref().is_some_and(|job| Arc::ptr_eq(job, &cancel)) {
                    return;
                }
                this.source.offline.job = None;
                if this.source.selected.as_ref() != Some(&id) || api::active_session(&id, cx) != Some(session) {
                    this.source.offline.cancel();
                    this.refresh_task(cx);
                    return;
                }
                let stopped = cancel.load(Ordering::Acquire);
                let success = !stopped
                    && requested
                    && !removing
                    && outcome.as_ref().is_ok_and(|r| !r.failed && !r.restricted && !r.offer);
                let target = this.source.offline.saving.take();
                this.finish_download(success, cx);
                for next in &mut this.source.offline.queued {
                    if let Change::Remove(pin) = next
                        && let Some((_, updated)) = refreshed.iter().find(|(old, _)| old == pin)
                    {
                        pin.clone_from(updated);
                    }
                }
                if let Ok(result) = outcome {
                    if !stopped && let Some(deferred) = result.deferred {
                        this.source.offline.queued.push_back(deferred);
                    }
                    this.source.offline.set(Some(result.library), cx);
                    if result.offer && !stopped {
                        this.notify_plugin(tr("offline-offer").into(), false, cx);
                    } else if result.restricted && !stopped {
                        this.offline_error(tr("offline-restricted"), cx);
                    } else if result.failed && !stopped && !this.source.showing_resume(target) {
                        this.offline_error(tr("offline-incomplete"), cx);
                    }
                } else if matches!(outcome, Err(Error::Denied)) {
                    this.source.offline.queued.retain(|change| matches!(change, Change::Reconnect));
                    this.source.offline.set(None, cx);
                    if this.source.showing_offline() {
                        this.source.forget_offline_page();
                    } else if !this.source.offline_retry() {
                        this.notify_error(tr("offline-unavailable").into(), cx);
                    }
                } else {
                    if partial.is_some() {
                        this.source.offline.set(partial, cx);
                    }
                    if requested && !stopped {
                        this.offline_error(tr(failure), cx);
                    }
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

    pub(in crate::main_window) fn run_offline_action(&mut self, action: OfflineAction, cx: &mut Context<Self>) {
        if !self.source.active || self.source.offline.action() != Some(action) {
            return;
        }
        match action {
            OfflineAction::Update if self.source.showing_offline() => self.change_offline(Change::Update, cx),
            OfflineAction::Update => {}
            OfflineAction::Stop => self.stop_offline(cx),
        }
    }

    fn stop_offline(&mut self, cx: &mut Context<Self>) {
        self.source.offline.stop();
        self.refresh_task(cx);
        if let Some(source) = self.source.selected.clone() {
            self.reload_offline(&source, cx);
        }
    }

    pub(super) fn offline_menu(
        &self,
        item: &Item,
        hint: Option<gpui::SharedString>,
        cx: &mut Context<Self>,
    ) -> Vec<MenuItem> {
        if self.source.offline.library.is_none() {
            return Vec::new();
        }
        let Some(id) = self.source.selected.clone() else { return Vec::new() };
        let Some(session) = api::active_session(&id, cx) else { return Vec::new() };
        let mut menu = Vec::new();
        let local = self.source.showing_offline();
        let pin = self.source.offline.pin(item, local).cloned();
        let state = self.source.offline.state(item, local);
        let owner = cx.weak_entity();
        let current = move |cx: &App| {
            api::selected_source(cx).as_ref() == Some(&id) && api::active_session(&id, cx) == Some(session)
        };
        if let Some(save) = state.filter(|s| s.can_start()) {
            let item = item.clone();
            let current = current.clone();
            let owner = owner.clone();
            menu.push(MenuItem::new(tr(save.label()), hint, move |_, cx| {
                if current(cx) {
                    let _ = owner.update(cx, |this, cx| this.change_offline(Change::Keep(Box::new(item.clone())), cx));
                }
            }));
        }
        if let Some(pin) = pin {
            let current = current.clone();
            let owner = owner.clone();
            menu.push(MenuItem::new(tr("offline-remove"), None, move |_, cx| {
                if current(cx) {
                    let _ = owner.update(cx, |this, cx| this.change_offline(Change::Remove(pin.clone()), cx));
                }
            }));
        }
        if let Some(action) = self.source.offline.action()
            && (local || action == OfflineAction::Stop)
        {
            let hint = (self.source.offline_action() == Some(OfflineAction::Update)).then(|| "F5".into());
            menu.push(MenuItem::new(action.label(), hint, move |_, cx| {
                if current(cx) {
                    let _ = owner.update(cx, |this, cx| this.run_offline_action(action, cx));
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
        if item.kind != Kind::Track && matches!(cmd, Command::Activate | Command::Open) {
            self.fetch_source(Request::Detail { id: item.id, cursor: None }, cx);
        } else {
            let launch = match cmd {
                Command::QueueAdd => Launch::Add(Placement::End),
                Command::PlayNext => Launch::Add(Placement::Next),
                _ if item.kind == Kind::Track => Launch::Track,
                _ => Launch::Play,
            };
            self.play_offline(&item, index, launch, cx);
        }
        true
    }

    pub(super) fn play_offline_heading(&mut self, shuffle: bool, cx: &mut Context<Self>) {
        if let Some(item) = self.source.current.as_ref().and_then(|loc| loc.page.items.first()).cloned() {
            self.play_offline(&item, 0, if shuffle { Launch::Shuffle } else { Launch::Play }, cx);
        }
    }

    fn play_offline(&mut self, item: &Item, index: usize, launch: Launch, cx: &mut Context<Self>) {
        let Some(loc) = self.source.current.as_ref() else { return };
        let Some(source) = self.source.selected.clone() else { return };
        let Some(session) = api::active_session(&source, cx) else { return };
        let Some(library) = &self.source.offline.library else { return };
        let list = if item.kind == Kind::Track {
            let Some(list) = loc.queue_list(Some(session), index) else { return };
            list
        } else {
            super::collection::detail_list(&item.id, session)
        };
        let single = item.kind == Kind::Track && launch.placement().is_some();
        let album = if single || list.tab { None } else { saved_album(library, &list.id) };
        let (title, ids, selected) = if item.kind != Kind::Track {
            let Some((pin, tracks)) = library.lists.iter().find(|(pin, _)| key(pin) == item.id) else { return };
            (pin.title.clone(), tracks.iter().map(|t| t.id.clone()).collect(), 0)
        } else if single {
            (item.title.clone(), vec![item.id.clone()], 0)
        } else {
            let tracks = loc.page.items.iter().filter(|i| i.kind == Kind::Track).map(|i| i.id.clone()).collect();
            let start = loc.page.items.iter().take(index).filter(|i| i.kind == Kind::Track).count();
            let name = loc.page.heading.as_ref().map_or_else(|| tr("offline-tab").to_owned(), |h| h.title.clone());
            (name, tracks, start)
        };
        let selection =
            Selection { source, list, generation: self.source.generation, title, album, ids, selected, launch };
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
        let placement = selection.launch.placement();
        let (choice, previous, done) = cx.default_global::<api::PlaylistOrder>().reserve(placement);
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
                let Some(library) = resolved.filter(|lib| selection.confirmed(lib, &expected)) else {
                    this.notify_error(tr("offline-unavailable").into(), cx);
                    this.reload_offline(&selection.source, cx);
                    return;
                };
                let snapshot = player::with(cx, |p, _| p.snapshot())
                    .filter(|s| s.state.playing_library.as_ref() == Some(&selection.source.0));
                let queue = snapshot.as_ref().map(|s| s.state.queue.as_ref());
                let request = selection.request(&library.available, &expected, queue);
                if let PlayerRequest::JumpTo(entry) = request {
                    api::jump_playlist(entry, cx);
                    return;
                }
                choice.accepted();
                player::with(cx, |p, _| p.source_request(request));
                if let Some(place) = placement {
                    this.show_feedback(super::super::feedback::queued(place, None), cx);
                }
            });
        })
        .detach();
    }
}

fn saved_album(library: &Library, id: &str) -> Option<(String, Option<String>)> {
    let (pin, tracks) = library.lists.iter().find(|(pin, _)| pin.kind == Kind::Album && key(pin) == id)?;
    Some((pin.id.clone(), album_artist(tracks).map(str::to_owned)))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Launch {
    Track,
    Play,
    Shuffle,
    Add(Placement),
}

impl Launch {
    fn placement(self) -> Option<Placement> {
        if let Self::Add(place) = self { Some(place) } else { None }
    }
}

#[derive(Clone)]
struct Selection {
    source: api::SourceId,
    list: QueueList,
    generation: u64,
    title: String,
    album: Option<(String, Option<String>)>,
    ids: Vec<String>,
    selected: usize,
    launch: Launch,
}

impl Selection {
    fn current(&self, main: &MainWindow, cx: &App) -> bool {
        let playback = api::service_playback(&self.source, cx);
        main.source.generation == self.generation
            && api::active_library(cx).as_ref() == Some(&self.source)
            && api::active_session(&self.source, cx) == Some(self.list.session)
            && api::offline::supported(&self.source, cx)
            && playback.resolver
            && !playback.other_device
            && !playback.external
    }

    fn ready(&self, library: &Library) -> Vec<usize> {
        let ids: HashSet<_> = library.available.iter().map(|t| t.id.as_str()).collect();
        self.ids.iter().enumerate().filter_map(|(i, id)| ids.contains(id.as_str()).then_some(i)).collect()
    }

    fn confirmed(&self, library: &Library, expected: &[usize]) -> bool {
        // A saved playlist can change while the confirmation or an earlier request is pending.
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();
        now < library.valid_until
            && self.ready(library) == expected
            && (self.list.tab
                || self.launch.placement().is_some()
                || library.lists.iter().any(|(pin, tracks)| {
                    key(pin) == self.list.id && pin.title == self.title && tracks.iter().map(|t| &t.id).eq(&self.ids)
                }))
    }

    fn queued_entry(&self, queue: &QueueView, ids: &[String], start: usize) -> Option<EntryId> {
        let id = &ids[start];
        let occurrence = ids[..start].iter().filter(|other| *other == id).count();
        queue
            .albums
            .iter()
            .filter(|album| !album.playlist || album.title == self.title)
            .flat_map(|album| &album.tracks)
            .find_map(|row| {
                let track = row.remote.as_deref()?;
                let (list, n) = track.queue_origin.as_ref()?;
                (track.offline_only()
                    && track.provider == self.source.0
                    && track.digest == self.source.1
                    && track.session == Some(self.list.session)
                    && track.id == *id
                    && *n == occurrence
                    && **list == self.list)
                    .then_some(row.entry)
            })
    }

    fn request(mut self, available: &[Remote], expected: &[usize], queue: Option<&QueueView>) -> PlayerRequest {
        let start = expected.iter().position(|&i| i >= self.selected).unwrap_or(0);
        let ids: Arc<[String]> = expected.iter().map(|&i| std::mem::take(&mut self.ids[i])).collect();
        self.list.tracks = Some(ids.clone());
        if self.launch == Launch::Track
            && let Some(entry) = queue.and_then(|queue| self.queued_entry(queue, &ids, start))
        {
            return PlayerRequest::JumpTo(entry);
        }
        let placement = self.launch.placement();
        let list = placement.is_none().then(|| Arc::new(self.list));
        let by_id: HashMap<_, _> = available.iter().map(|track| (&track.id, track)).collect();
        // Record each playable occurrence before shuffling so the page can still identify it.
        let occurrences = super::collection::occurrences(ids.iter().map(String::as_str));
        let mut tracks: Vec<_> = ids
            .iter()
            .zip(occurrences)
            .map(|(id, occurrence)| {
                let mut track = by_id[id].clone();
                track.queue_origin = list.as_ref().map(|list| (list.clone(), occurrence));
                if let Some((id, artist)) = &self.album {
                    // An older cache entry may have no release ID or album credit.
                    track.album_id.get_or_insert_with(|| id.clone());
                    if track.album.is_empty() {
                        track.album.clone_from(&self.title);
                    }
                    if track.album_artist.is_none() {
                        track.album_artist.clone_from(artist);
                    }
                }
                PlaylistTrack::Stream(Arc::new(track))
            })
            .collect();
        if self.launch == Launch::Shuffle {
            fastrand::shuffle(&mut tracks);
        }
        PlayerRequest::SourceTracks(self.source.0, self.album.is_none().then_some(self.title), tracks, start, placement)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn stream(id: &str) -> Remote {
        let metadata = serde_json::from_value(json!({
            "title":id, "artist":"Sky", "album":"Blue", "duration_ms":1000, "extension":"flac"
        }))
        .unwrap();
        Remote::from_metadata("demo".into(), [1; 32], id.into(), metadata).in_session(3)
    }

    fn track(id: &str) -> Remote {
        stream(id).for_offline()
    }

    #[test]
    fn album_link_works_without_a_parent_tile_but_never_uses_an_unrelated_detail() {
        let mut loc = super::super::tests::location(0);
        loc.page.heading = Some(Heading { title: "Blue".into(), subtitle: Some("Sky".into()), artwork: None });
        let mut row = api::offline::item(&track("one"));
        row.album_id = Some("disc".into());
        loc.page.items.push(row);
        assert!(loc.offline_heading().is_none());
        loc.request = Request::Detail { id: "disc".into(), cursor: None };
        let album = loc.offline_heading().unwrap();
        assert_eq!((album.kind, album.id.as_str(), album.title.as_str()), (Kind::Album, "disc", "Blue"));
        loc.request = Request::Detail { id: "mix".into(), cursor: None };
        assert!(loc.offline_heading().is_none());
        loc.native.origin = Some(Kind::Playlist);
        assert_eq!(loc.offline_heading().unwrap().kind, Kind::Playlist);
        loc.page.subject = Some(Box::new(album));
        assert!(loc.offline_heading().is_none());
        loc.page.subject = None;
        loc.native.origin = Some(Kind::Artist);
        assert!(loc.offline_heading().is_none());
        loc.request = Request::Detail { id: format!("{TAB}disc"), cursor: None };
        loc.native.origin = Some(Kind::Album);
        assert!(loc.offline_heading().is_none());
    }

    #[test]
    fn list_availability_counts_repeated_songs_but_excludes_other_albums() {
        let tracks = [track("one"), track("two"), track("two")];
        assert_eq!(playable_count(&tracks, &HashSet::from(["three"])), 0);
        assert_eq!(playable_count(&tracks, &HashSet::from(["two", "three"])), 2);
        assert_eq!(playable_count(&tracks, &HashSet::from(["one", "two"])), 3);
    }

    #[test]
    fn offline_album_caption_prefers_the_album_artist_and_keeps_the_count() {
        let mut tracks = [track("one"), track("two")];
        let caption = folder_subtitle(Kind::Album, &tracks, 1);
        assert_eq!(caption, format!("Sky · {}", count(1, 2)));
        assert_eq!(folder_subtitle(Kind::Playlist, &tracks, 1), count(1, 2));
        tracks[1].artist = "Guest".into();
        assert_eq!(album_artist(&tracks), Some(tr("offline-various")));
        tracks[1].album_artist = Some("  The Duo  ".into());
        assert_eq!(album_artist(&tracks), Some("The Duo"));
        assert_eq!(album_artist(&[]), None);
    }

    #[test]
    fn only_missing_copies_show_their_storage_restriction() {
        let library = Library {
            covers: HashSet::new(),
            cover_lookup: false,
            available: vec![],
            lists: vec![],
            can_pin: true,
            pending: HashSet::from(["long".into(), "live".into(), "paused".into()]),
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
            covers: HashSet::new(),
            cover_lookup: false,
            available: vec![],
            lists: vec![],
            can_pin: true,
            pending: HashSet::from(["one".into(), "two".into()]),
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

    fn selection(selected: usize) -> Selection {
        Selection {
            source: ("demo".into(), [1; 32]),
            list: super::super::collection::detail_list(&format!("{TAB}/playlist/mix"), 3),
            generation: 1,
            title: "Test".into(),
            album: None,
            ids: ["one", "gone", "two", "one"].map(String::from).into(),
            selected,
            launch: Launch::Track,
        }
    }

    fn queue(request: PlayerRequest) -> QueueView {
        let PlayerRequest::SourceTracks(_, title, tracks, start, None) = request else {
            panic!("expected a new queue")
        };
        let rows = tracks
            .into_iter()
            .map(|row| match row {
                PlaylistTrack::Stream(track) => track,
                _ => panic!("expected a saved track"),
            })
            .collect();
        QueueView::for_device(rows, start, title)
    }

    #[test]
    fn selections_keep_occurrences_and_skip_missing_ids() {
        let mut library = Library {
            covers: HashSet::new(),
            cover_lookup: false,
            available: vec![],
            lists: vec![],
            can_pin: true,
            pending: HashSet::new(),
            restrictions: HashMap::new(),
            valid_until: 1,
        };
        let mut selection = selection(1);
        selection.list.tab = true;
        selection.list.id = TAB.into();
        assert!(selection.ready(&library).is_empty());
        library.available = vec![track("two"), track("one")];
        assert_eq!(selection.ready(&library), [0, 2, 3]);
        assert!(!selection.confirmed(&library, &[0, 2, 3]));
        library.valid_until = u64::MAX;
        assert!(selection.confirmed(&library, &[0, 2, 3]));
        library.available.push(track("gone"));
        assert!(!selection.confirmed(&library, &[0, 2, 3]));
        assert_eq!(selection.ready(&library), [0, 1, 2, 3]);
    }

    #[test]
    fn picking_another_offline_row_jumps_to_its_original_occurrence_after_queue_edits() {
        let tracks = [track("two"), track("one")];
        let ready = [0, 2, 3];
        let mut queue = queue(selection(0).request(&tracks, &ready, None));
        let rows = &mut queue.albums[0].tracks;
        let [first, middle, last] = rows.as_slice() else { panic!("expected three songs") };
        let entries = [first.entry, middle.entry, last.entry];
        rows.reverse();
        for (index, expected) in [(0, entries[0]), (1, entries[1]), (2, entries[1]), (3, entries[2])] {
            let request = selection(index).request(&tracks, &ready, Some(&queue));
            assert!(matches!(request, PlayerRequest::JumpTo(entry) if entry == expected));
        }
        queue.albums[0].tracks.remove(0);
        let request = selection(3).request(&tracks, &ready, Some(&queue));
        assert!(matches!(request, PlayerRequest::SourceTracks(_, _, _, 2, None)));
    }

    #[test]
    fn offline_jumps_require_the_same_source_list_and_playable_order() {
        let tracks = [track("two"), track("one"), track("gone")];
        let ready = [0, 2, 3];
        let mut queue = queue(selection(0).request(&tracks, &ready, None));
        let replace = |pick: Selection, expected: &[usize]| {
            assert!(matches!(pick.request(&tracks, expected, Some(&queue)), PlayerRequest::SourceTracks(..)));
        };
        replace(selection(2), &[0, 1, 2, 3]);
        let mut changed = selection(2);
        changed.ids.swap(0, 2);
        replace(changed, &ready);
        let mut other = selection(2);
        other.list.id = format!("{TAB}/playlist/other");
        replace(other, &ready);
        let mut newer = selection(2);
        newer.list.session += 1;
        replace(newer, &ready);
        let mut package = selection(2);
        package.source.1 = [2; 32];
        replace(package, &ready);
        let row = Arc::make_mut(&mut queue.albums[0].tracks[1]);
        let mut online = stream("two");
        online.queue_origin = row.remote.as_ref().unwrap().queue_origin.clone();
        row.remote = Some(Arc::new(online));
        assert!(matches!(selection(2).request(&tracks, &ready, Some(&queue)), PlayerRequest::SourceTracks(..)));
    }

    #[test]
    fn offline_play_shuffle_and_queue_commands_keep_their_own_behavior() {
        let tracks = [track("one"), track("two")];
        let ready = [0, 2, 3];
        let initial = queue(selection(0).request(&tracks, &ready, None));
        for launch in [Launch::Play, Launch::Shuffle] {
            let next = Selection { launch, ..selection(0) };
            let queue = queue(next.request(&tracks, &ready, Some(&initial)));
            let entry = queue.albums[0]
                .tracks
                .iter()
                .find(|row| row.remote.as_ref().unwrap().queue_origin.as_ref().unwrap().1 == 1)
                .unwrap()
                .entry;
            let request = selection(3).request(&tracks, &ready, Some(&queue));
            assert!(matches!(request, PlayerRequest::JumpTo(id) if id == entry));
        }
        for place in [Placement::Next, Placement::End] {
            let add = Selection { launch: Launch::Add(place), ids: vec!["one".into()], ..selection(0) };
            let PlayerRequest::SourceTracks(_, _, rows, 0, Some(target)) = add.request(&tracks, &[0], Some(&initial))
            else {
                panic!("expected one addition");
            };
            assert_eq!(place, target);
            assert!(matches!(&rows[..], [PlaylistTrack::Stream(t)] if t.id == "one" && t.queue_origin.is_none()));
        }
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
            b.offline.replace_library(Some(Library {
                covers: HashSet::new(),
                cover_lookup: false,
                lists: vec![],
                available: vec![],
                can_pin,
                pending: HashSet::new(),
                restrictions: HashMap::new(),
                valid_until: 1,
            }));
            let message = if can_pin { "offline-empty" } else { "offline-cache-empty" };
            assert_eq!(b.offline_empty(), tr(message));
        }
    }

    #[test]
    fn a_streamed_track_can_refresh_missing_art_without_pinning_or_replaying_it() {
        let mut b = super::super::tests::browser();
        b.offline.replace_library(Some(Library {
            covers: HashSet::new(),
            cover_lookup: true,
            lists: vec![],
            available: vec![track("old")],
            can_pin: false,
            pending: HashSet::new(),
            restrictions: HashMap::new(),
            valid_until: 1,
        }));
        let item = api::offline::item(&track("old"));
        assert!(b.offline.state(&item, true).is_none());
        assert_eq!(b.offline.action(), Some(OfflineAction::Update));
        let mut lib = b.offline.library.take().unwrap();
        lib.covers.insert("old".into());
        b.offline.replace_library(Some(lib));
        assert!(b.offline.action().is_none());
        let mut lib = b.offline.library.take().unwrap();
        lib.covers.clear();
        lib.cover_lookup = false;
        b.offline.replace_library(Some(lib));
        assert!(b.offline.action().is_none());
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
    fn opening_an_album_during_reconnect_keeps_the_grant_without_reopening_home() {
        let mut b = super::super::tests::browser();
        let count = b.descriptor.as_ref().unwrap().tabs.len();
        let tab = b.tab;
        b.offline.describing = true;
        let generation = b.generation;
        b.cancel_requests();
        b.finish_offline_request(generation);
        assert!(b.append_offline_tab());
        assert_eq!(b.tab, tab);
        assert_eq!(b.descriptor.as_ref().unwrap().tabs[count].id, TAB);
        assert!(!b.append_offline_tab());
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
    fn the_offline_control_changes_without_adding_a_row_or_moving_the_cursor() {
        use super::super::tests::{browser, location};
        let mut b = browser();
        b.offline.replace_library(Some(Library {
            covers: HashSet::new(),
            cover_lookup: true,
            lists: vec![],
            available: vec![track("one"), track("two")],
            can_pin: true,
            pending: HashSet::new(),
            restrictions: HashMap::new(),
            valid_until: 1,
        }));
        let mut loc = location(1);
        loc.request = Request::Browse { tab: TAB.into(), cursor: None };
        let Some(Reply::Page(page)) = render(b.offline.library.as_ref().unwrap(), &loc.request) else { panic!() };
        loc.page = *page;
        b.current = Some(loc);
        assert_eq!(b.offline_action(), Some(OfflineAction::Update));
        let job = Arc::new(AtomicBool::new(false));
        b.offline.job = Some(job.clone());
        assert_eq!(b.offline_action(), Some(OfflineAction::Update));
        b.offline.progress = Some(progress::Chip::new(&job, None));
        assert_eq!(b.offline_action(), Some(OfflineAction::Stop));
        b.offline.stop();
        assert_eq!(b.offline_action(), Some(OfflineAction::Update));
        b.offline.cancel();
        assert_eq!(b.offline_action(), Some(OfflineAction::Update));
        let loc = b.current.as_ref().unwrap();
        assert_eq!(loc.page.items.len(), 2);
        assert_eq!(loc.page.items[loc.cursor].id, "two");
        b.active = false;
        assert!(b.offline_action().is_none());
        b.active = true;
        b.current.as_mut().unwrap().request = Request::Detail { id: format!("{TAB}1"), cursor: None };
        assert!(b.offline_action().is_none());
    }

    #[test]
    fn new_audio_precedes_the_rest_of_a_lyric_lookup_without_stopping_the_previous_save() {
        let active = Arc::new(AtomicBool::new(false));
        let mut state = State::default();
        state.job = Some(active.clone());
        state.queued.push_back(Change::Metadata { only: None, automatic: true });
        state.update_priority();
        assert!(!state.stop_metadata.load(Ordering::Acquire));
        assert!(state.queue_if_busy(Change::Keep(Box::new(api::offline::item(&track("b"))))).is_none());
        assert!(state.stop_metadata.load(Ordering::Acquire));
        assert!(!active.load(Ordering::Acquire));
        assert!(matches!(state.queued.pop_front(),Some(Change::Keep(item)) if item.id=="b"));
        state.update_priority();
        assert!(!state.stop_metadata.load(Ordering::Acquire));
        assert!(matches!(state.queued.pop_front(), Some(Change::Metadata { .. })));
        state.stop();
        assert!(active.load(Ordering::Acquire));
        assert!(state.stop_metadata.load(Ordering::Acquire));
        assert!(state.queue_if_busy(Change::Resume).is_none());
        assert!(state.stop_metadata.load(Ordering::Acquire));
    }

    #[test]
    fn consecutive_pins_wait_their_turn_and_stop_cancels_the_batch() {
        let mut state = State::default();
        let keep = |id| Change::Keep(Box::new(api::offline::item(&track(id))));
        assert!(state.queue_if_busy(keep("a")).is_some());
        let active = Arc::new(AtomicBool::new(false));
        state.job = Some(active.clone());
        state.saving = Some((Kind::Track, "a".into()));
        assert!(state.queue_if_busy(keep("a")).is_none());
        assert!(state.queued.is_empty());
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
