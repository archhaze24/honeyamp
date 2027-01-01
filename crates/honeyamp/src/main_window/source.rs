//! Only a current, explicit play
//! request can replace the queue, even if an old guest replies after a switch.
pub(crate) mod artwork;
pub(crate) mod collection;
mod columns;
mod components;
mod filter;
mod form;
mod history;
mod likes;
mod native;
mod navigation;
mod offline;
mod playing;
mod position;
pub(crate) mod shortcuts;
mod station;
pub(super) use station::thumbnail as station_thumbnail;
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
use honeyamp_plugins::source::{Descriptor, Item, Kind, Layout, Page, Playback, Reply, Request, page};
use honeyamp_ui::album_grid::{AlbumGrid, AlbumKey, GridMetrics, ScrollMotion, cursor};
use honeyamp_ui::context_menu::MenuAnchor;
use honeyamp_ui::{
    controls::{button_surface, focus_fade, hover_surface, rated_title},
    format::duration,
    icon::{Icon, icon},
    motion::{Clock, Motion, Spring, Time, Tween},
    theme::{Frame, text},
};
use std::collections::HashMap;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
pub(crate) use stream_likes::{stream_started, subject as stream_item};

pub(super) enum Retry {
    Page(u64),
    Resolve(u64, String, Option<Box<Command>>),
    Station(u64, u64, String, String, String),
    Radio(Arc<AtomicBool>),
}

impl MainWindow {
    fn retry_error(&mut self, message: String, retry: Retry, cx: &mut Context<Self>) {
        self.notify_error(message, cx);
        if let Some(toast) = &mut self.toast {
            toast.retry = Some(retry);
        }
    }

    pub(crate) fn radio_failed(&mut self, cancelled: Arc<AtomicBool>, cx: &mut Context<Self>) {
        self.retry_error(tr("plugins-radio-failed").to_owned(), Retry::Radio(cancelled), cx);
    }

    pub(super) fn retry_toast_label(&self, cx: &App) -> String {
        if matches!(self.toast.as_ref().and_then(|toast| toast.retry.as_ref()), Some(Retry::Page(_))) {
            return self.source.retry_label(cx);
        }
        tr("playlist-retry").to_owned()
    }

    pub(super) fn can_retry(&self) -> bool {
        let Some(toast) = &self.toast else { return false };
        if toast.shown.target() == 0. {
            return false;
        }
        match &toast.retry {
            Some(Retry::Page(generation) | Retry::Resolve(generation, ..) | Retry::Station(generation, ..)) => {
                self.source.active && self.source.generation == *generation && !self.source.playback_superseded()
            }
            Some(Retry::Radio(cancelled)) => !cancelled.load(Ordering::Acquire),
            None => false,
        }
    }

    pub(super) fn retry_toast(&mut self, cx: &mut Context<Self>) {
        if !self.can_retry() {
            return;
        }
        match self.toast.take().and_then(|toast| toast.retry) {
            Some(Retry::Page(_)) => self.retry_source(cx),
            Some(Retry::Resolve(_, id, action)) => {
                self.fetch_source_request(Request::Resolve { id }, action.map(|cmd| *cmd), cx)
            }
            Some(Retry::Station(_, session, station, cursor, name)) => {
                if self.source.selected.as_ref().and_then(|id| api::active_session(id, cx)) == Some(session) {
                    self.start_station(station, cursor, name, cx);
                }
            }
            Some(Retry::Radio(cancelled)) => api::retry_radio(cancelled, cx),
            None => return,
        }
        cx.notify();
    }
}

pub(crate) fn apply_row(remote: &mut Remote, row: Item) {
    remote.explicit |= row.explicit;
    // The stream resolver may have picked a different release of this recording.
    // Never fill gaps in the selected edition with that release's metadata.
    let album = row.album_id.as_ref().or_else(|| row.queue_metadata.as_ref()?.album_id.as_ref());
    if album.zip(remote.album_id.as_ref()).is_some_and(|(selected, resolved)| selected != resolved) {
        remote.artwork = None;
        remote.album_artist = None;
        remote.genre = None;
        remote.year = None;
        remote.disc = None;
        remote.number = None;
    }
    if row.liked.is_some() || remote.liked.is_none() {
        remote.liked = row.liked;
        remote.actions = row.actions.or(remote.actions.take());
    }
    if let Some(selected) = row.queue_metadata
        && row.album_id.as_ref().zip(selected.album_id.as_ref()).is_none_or(|(row, metadata)| row == metadata)
    {
        remote.artist_id = selected.artist_id.or(remote.artist_id.take());
        remote.album_id = selected.album_id.or(remote.album_id.take());
        remote.album = selected.album;
        remote.album_artist = selected.album_artist.or(remote.album_artist.take());
        remote.genre = selected.genre.or(remote.genre.take());
        remote.artwork = selected.artwork.or(remote.artwork.take());
        remote.year = selected.year.or(remote.year);
        remote.disc = selected.disc.or(remote.disc);
        remote.number = selected.number.or(remote.number);
        remote.duration_ms = selected.duration_ms;
    }
    remote.artwork = row.artwork.or(remote.artwork.take());
    remote.artist_id = row.artist_id.or(remote.artist_id.take());
    remote.album_id = row.album_id.or(remote.album_id.take());
    remote.disc = row.disc.and_then(|n| n.try_into().ok()).or(remote.disc);
    remote.number = row.number.and_then(|n| n.try_into().ok()).or(remote.number);
    if let Some(duration) = row.duration_ms.filter(|ms| (1..=u64::from(u32::MAX)).contains(ms)) {
        remote.duration_ms = duration;
    }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum PageFailure {
    #[default]
    Retry,
    SourceChanged,
    SignIn,
    TooLarge,
}

impl PageFailure {
    fn classify(message: &str, can_sign_in: impl FnOnce() -> bool) -> Self {
        match message {
            api::SOURCE_CHANGED => Self::SourceChanged,
            honeyamp_core::net::account::SIGN_IN if can_sign_in() => Self::SignIn,
            honeyamp_plugins::broker::RESPONSE_TOO_LARGE => Self::TooLarge,
            _ => Self::Retry,
        }
    }

    fn notice(self, error: String) -> String {
        if self == Self::TooLarge { tr("source-page-too-large").into() } else { error }
    }
}

// A reopened window can receive several commands before the service describes its tabs.
// Only the latest destination should run when the reply arrives.
enum Destination {
    Detail(String, Option<String>),
    View(Command, u32),
    Search(Option<String>),
    Filter,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TabEntry {
    Browse,
    Direct,
    KeepFilter,
}

impl Destination {
    fn entry(&self, d: &Descriptor) -> TabEntry {
        match self {
            Self::Detail(..) => TabEntry::Direct,
            Self::Filter => TabEntry::KeepFilter,
            Self::View(command, steps) if view_tab(d, 0, command, *steps).is_some() => TabEntry::Direct,
            Self::Search(Some(text)) if d.search && !text.trim().is_empty() => TabEntry::Direct,
            _ => TabEntry::Browse,
        }
    }
}

#[derive(Default)]
pub(super) struct Browser {
    offline: offline::State,
    // Display only. History, actions and navigation always use the live location.
    preview: Option<Location>,
    artwork: artwork::Artwork,
    pub(super) active: bool,
    pub(super) catalog_search: bool,
    catalog_pending: bool,
    query: String,
    saved: HashMap<String, Saved>,
    recent: Vec<VisitedTab>,
    // Only a completed read started after this generation can refresh the tab.
    tab_changed_at: Option<u64>,
    playlist_changed_at: Option<u64>,
    listened: history::History,
    selected: Option<api::SourceId>,
    position: Option<position::Position>,
    track_views: HashMap<String, columns::TrackView>,
    descriptor: Option<Descriptor>,
    // Only the explicit release request may redirect to its album on a miss.
    release: Option<(String, String)>,
    destination: Option<Destination>,
    // The restored page is a Back destination, not the target of this jump.
    opening_destination: bool,
    opening_page: bool,
    return_source: Option<SourceReturn>,
    tab: usize,
    current: Option<Location>,
    history: Vec<Location>,
    prefetch: bool,
    // A list filter may take over the next page before its request completes.
    prefetch_page: Option<filter::Prefetch>,
    // A Play can join a page already loading or wait behind a different request.
    playback: Option<api::PlaybackChoice>,
    resolving: bool,
    loading: honeyamp_ui::loading::Loading<(AlbumKey, Option<usize>)>,
    loading_revision: Option<u64>,
    page_loading: honeyamp_ui::loading::Loading<()>,
    marker: Option<playing::Marker>,
    station_light: std::rc::Rc<station::Light>,
    reloading: bool,
    generation: u64,
    // Only one source request runs at a time. A cancelled request may still
    // own the worker, but it no longer owns mouse or keyboard input.
    in_flight: Option<u64>,
    retry: Option<(Request, Option<Command>)>,
    failure: PageFailure,
    pending: Option<(Request, Option<Command>)>,
}

struct SourceReturn {
    selected: Option<api::SourceId>,
    local: bool,
    depth: usize,
}

const FRESH_FOR: std::time::Duration = std::time::Duration::from_secs(90);

struct VisitedTab {
    index: usize,
    left: std::time::Instant,
    current: Location,
    history: Vec<Location>,
}

struct Saved {
    left: std::time::Instant,
    session: u64,
    digest: [u8; 32],
    tab: String,
    query: String,
    current: Option<Location>,
    history: Vec<Location>,
}

impl Saved {
    fn reload_on_return(&mut self) {
        self.current = None;
        self.history.clear();
        self.query.clear();
    }
}

impl Browser {
    fn action_item(&self, cx: &App) -> Option<&Item> {
        let loc = self.current.as_ref()?;
        loc.action_target(loc.focused_item(cx))
    }

    fn playback_options(&self, cx: &App) -> api::ServicePlayback {
        self.selected.as_ref().map(|source| api::service_playback(source, cx)).unwrap_or_default()
    }

    fn playback_superseded(&self) -> bool {
        self.playback.as_ref().is_some_and(api::PlaybackChoice::superseded)
    }

    fn discard_superseded_playback(&mut self) -> bool {
        if !self.playback_superseded() {
            return false;
        }
        self.cancel_requests();
        true
    }

    fn resolving(&self) -> bool {
        self.resolving && !self.playback_superseded()
    }

    fn finish_resolution(&mut self) -> Option<api::PlaybackChoice> {
        self.resolving = false;
        self.playback.take()
    }

    pub(super) fn cached_art(
        &self,
        source: &api::SourceId,
        state: &api::external::Snapshot,
    ) -> Option<Arc<gpui::RenderImage>> {
        if self.selected.as_ref() != Some(source) {
            return None;
        }
        let loc = self.current.as_ref()?;
        loc.page
            .items
            .iter()
            .filter(|item| Some(&item.id) == state.album_id.as_ref() || Some(&item.id) == state.id.as_ref())
            .find_map(|item| self.artwork.cover(item.artwork.as_ref()?).map(|p| p.image.clone()))
    }

    pub(super) fn can_go_back(&self) -> bool {
        self.return_source.is_some() || !self.history.is_empty()
    }

    fn expired_tab(&self) -> bool {
        let Some((id, _)) = &self.selected else { return false };
        let Some(saved) = self.saved.get(id) else { return false };
        saved.left.elapsed() >= FRESH_FOR
            && saved.current.as_ref().is_some_and(|loc| {
                matches!(loc.request, Request::Browse { cursor: None, .. })
                    && loc.page.form.is_none()
                    && loc.native.filter.is_none()
            })
    }

    fn push_history(&mut self, location: Location) {
        if self.history.len() >= 32 {
            // Evict the filter together with the list its row numbers refer to.
            let remove = 1 + usize::from(self.history[1].native.filter.is_some());
            self.history.drain(..remove);
            if let Some(back) = &mut self.return_source {
                back.depth = back.depth.saturating_sub(remove);
            }
        }
        self.history.push(location);
    }

    fn invalidate_playlist(&mut self, source: &api::SourceId, id: &str) {
        let affected = |loc: &Location| {
            loc.page.form.is_none()
                && !matches!(loc.request, Request::Submit { .. })
                && (matches!(&loc.request, Request::Detail { id: target, .. } if target == id)
                    || loc.page.items.iter().any(|item| item.kind == Kind::Playlist && item.id == id))
        };
        if let Some(saved) = self.saved.get_mut(&source.0)
            && saved.digest == source.1
            && saved.current.iter().chain(&saved.history).any(affected)
        {
            saved.reload_on_return();
        }
        if self.selected.as_ref() != Some(source) || !self.active {
            return;
        }
        self.recent.retain(|tab| !affected(&tab.current) && !tab.history.iter().any(affected));
        for loc in self.current.iter_mut().chain(&mut self.history) {
            if affected(loc) {
                loc.native.playlist_changed = true;
                loc.native.playlist_tracks_changed |= matches!(&loc.request, Request::Detail { id: target, .. } if target == id)
                    || matches!(loc.more_tracks(), Some(Request::Detail { id: target, .. }) if target == id);
            }
        }
        self.playlist_changed_at = self.in_flight;
    }

    fn page_read(req: &Request) -> bool {
        matches!(req, Request::Browse { .. } | Request::Detail { .. } | Request::Search { .. })
    }

    fn stale_playlist_read(&mut self, generation: u64, req: &Request, result: &Result<Reply, String>) -> bool {
        // The account cache can retire the read before it returns a page.
        // Never repeat a form submission or a resolve on behalf of an edit.
        self.playlist_changed_at.take() == Some(generation)
            && Self::page_read(req)
            && (matches!(result, Ok(Reply::Page(_))) || matches!(result, Err(e) if e == api::SOURCE_CHANGED))
    }

    fn retired_read(&mut self) -> Option<(Request, Option<Command>)> {
        // The account revision can change before the edit callback runs.
        if self.active
            && self.failure == PageFailure::SourceChanged
            && self.retry.as_ref().is_some_and(|(req, _)| Self::page_read(req))
        {
            return self.retry.take();
        }
        None
    }

    fn can_refresh(&self) -> bool {
        self.active
            && self.in_flight.is_none()
            && self.retry.is_none()
            && self.position.is_none()
            && self.playback.is_none()
            && !self.resolving
    }

    fn playlist_needs_refresh(&self) -> bool {
        let base = if self.matches().is_some() { self.history.last() } else { self.current.as_ref() };
        base.is_some_and(|loc| loc.native.playlist_changed)
    }

    fn edited_cursor(&self, req: &Request) -> bool {
        self.position.is_none()
            && self.current.as_ref().is_some_and(|loc| {
                loc.native.playlist_changed
                    && (loc.native.after_load.is_none() || loc.native.playlist_tracks_changed)
                    && (loc.next().as_ref() == Some(req) || loc.more_tracks().as_ref() == Some(req))
            })
    }

    fn invalidate_tabs(&mut self, source: &api::SourceId, tabs: &[&str]) {
        // The listener may have switched sources while the action was running.
        // Keep their last tab, but drop its old rows without opening the service.
        if let Some(saved) = self.saved.get_mut(&source.0)
            && saved.digest == source.1
            && tabs.contains(&saved.tab.as_str())
        {
            saved.reload_on_return();
        }
        if self.selected.as_ref() != Some(source) || !self.active {
            return;
        }
        let Some(d) = self.descriptor.as_ref() else { return };
        let changed = |index: usize| d.tabs.get(index).is_some_and(|tab| tabs.contains(&tab.id.as_str()));
        self.recent.retain(|tab| !changed(tab.index));
        if changed(self.tab) {
            self.tab_changed_at = Some(self.generation);
        }
    }

    // Keep the grid entities themselves so the open album and exact scroll offset survive.
    fn swap_tab(&mut self, index: usize) {
        self.recent.retain(|tab| tab.left.elapsed().as_secs() < 600);
        let next = self.recent.iter().position(|tab| tab.index == index).map(|i| self.recent.remove(i));
        let history = std::mem::take(&mut self.history);
        let stale = self.tab_changed_at.take().is_some();
        if let Some(current) = self.current.take()
            && !offline::local(&current.request)
            && !stale
            && self.tab != index
            && history.len() < 8
            && history
                .iter()
                .chain([&current])
                .all(|l| !l.native.playlist_changed && l.page.form.is_none() && l.page.items.len() <= 2048)
        {
            if self.recent.len() >= 5 {
                self.recent.remove(0);
            }
            self.recent.push(VisitedTab { index: self.tab, left: std::time::Instant::now(), current, history });
        }
        self.tab = index;
        if let Some(tab) = next {
            let page = &tab.current.page;
            // refresh_recent patches a non-empty listening history into the existing grid.
            let changed = page.recent_title.is_some()
                && tab.history.is_empty()
                && (self.listened.items.is_empty()
                    || tab.current.native.panel.is_some()
                    || page.next_cursor.is_some()
                    || page.items.first().is_none_or(|i| i.kind != Kind::Station))
                && tab.current.recent_tracks().first().map(|i| &i.id) != self.listened.items.first().map(|i| &i.id);
            if !changed && tab.left.elapsed() < FRESH_FOR {
                self.current = Some(tab.current);
                self.history = tab.history;
            } else {
                // Keep the old grid visible while refreshing a stale tab. A disk
                // preview has no cover URLs and would flash empty tiles.
                self.preview = tab
                    .history
                    .into_iter()
                    .chain([tab.current])
                    .find(|loc| matches!(loc.request, Request::Browse { cursor: None, .. }));
            }
        }
        self.query = self.current_query().to_owned();
    }

    fn empty_label(&self, loc: &Location) -> &'static str {
        if loc.native.filter.is_some() {
            return if self.scan_failed() { tr("source-load-error") } else { tr("source-empty") };
        }
        if matches!(&loc.request, Request::Browse { .. }) && offline::local(&loc.request) {
            return self.offline_empty();
        }
        if let Request::Detail { id, .. } = &loc.request {
            let item = loc
                .page
                .subject
                .as_deref()
                .or_else(|| self.history.last()?.page.items.iter().find(|row| row.id == *id));
            if item.is_some_and(|item| item.kind == Kind::Playlist) {
                return tr("playlist-empty");
            }
        }
        tr("source-empty")
    }

    fn current_query(&self) -> &str {
        self.current
            .iter()
            .chain(self.history.iter().rev())
            .find(|loc| {
                loc.native.filter.is_some() || matches!(loc.request, Request::Search { .. } | Request::Browse { .. })
            })
            .map_or("", Location::query)
    }

    fn showing(&self) -> bool {
        self.active
    }

    fn remember(&mut self, text: &str) {
        if !self.showing() {
            return;
        }
        let Some((id, digest)) = &self.selected else { return };
        let Some(tab) = self.descriptor.as_ref().and_then(|d| d.tabs.get(self.tab)) else { return };
        let Some(session) = self.listened.session else { return };
        self.query.clear();
        let mut saved = Saved {
            left: std::time::Instant::now(),
            session,
            digest: *digest,
            tab: tab.id.clone(),
            query: text.into(),
            current: self.current.take(),
            history: std::mem::take(&mut self.history),
        };
        if self.tab_changed_at.take().is_some()
            || saved.current.as_ref().is_some_and(|l| offline::local(&l.request))
            || saved.current.iter().chain(&saved.history).any(|loc| loc.native.playlist_changed)
        {
            saved.reload_on_return();
        }
        self.saved.insert(id.clone(), saved);
    }

    fn restore(&mut self) -> usize {
        let Some((id, digest)) = &self.selected else { return 0 };
        let Some(saved) =
            self.saved.remove(id).filter(|s| s.digest == *digest && Some(s.session) == self.listened.session)
        else {
            return 0;
        };
        let Some(d) = &self.descriptor else { return 0 };
        let Some(tab) = d.tabs.iter().position(|tab| tab.id == saved.tab) else { return 0 };
        self.tab = tab;
        self.query = saved.query;
        self.current = saved.current;
        self.history = saved.history;
        tab
    }

    pub(super) fn filter_hint(&self) -> &'static str {
        if !self.active {
            tr("app-filter")
        } else if self.searchable_list() && !self.catalog_search {
            tr("source-filter-list")
        } else {
            tr("source-search-all")
        }
    }

    fn needs_first_page(&self) -> bool {
        self.preview.is_none() && self.current.as_ref().is_none_or(Location::waiting_for_playlists)
    }

    fn resume_first_page(&self) -> bool {
        if !matches!(self.failure, PageFailure::Retry | PageFailure::SourceChanged) || !self.needs_first_page() {
            return false;
        }
        let Some((request, None)) = self.retry.as_ref() else { return false };
        match &self.current {
            None => matches!(request, Request::Describe | Request::Browse { cursor: None, .. }),
            Some(loc) => loc.next().as_ref() == Some(request),
        }
    }

    fn blocks_input(&self) -> bool {
        self.in_flight
            .is_some_and(|generation| self.pending.is_some() || (generation == self.generation && !self.prefetch))
    }

    // A late mouse press still has to match the visible occurrence.
    fn accepts_row(&self, index: usize, key: (u64, Option<usize>)) -> bool {
        self.active
            && !self.blocks_input()
            && self.preview.is_none()
            && self.current.as_ref().is_some_and(|loc| index < loc.page.items.len() && loc.row_key(index) == key)
    }

    fn playlist_preview(&self) -> bool {
        self.preview.as_ref().is_some_and(|loc| loc.native.playlist_changed)
    }

    fn waiting_for_destination(&self) -> bool {
        self.in_flight.is_some() && (self.opening_destination || (self.position.is_some() && !self.reloading))
    }

    fn show_loading(&mut self, target: Option<(AlbumKey, Option<usize>)>, page: bool, cx: &App) {
        let clock = Clock::global(cx);
        let now = clock.now();
        let revision = self.current.as_ref().map(|loc| loc.native.revision);
        if revision != self.loading_revision {
            // Tile keys and row numbers are local to a single page.
            self.loading = Default::default();
            self.loading_revision = revision;
        }
        self.loading.set(target, clock, now);
        self.page_loading.set(page.then_some(()), clock, now);
    }

    pub(super) fn edit_filter(&mut self) {
        if self.descriptor.is_none() && self.in_flight.is_some() {
            self.destination = Some(Destination::Filter);
        }
        self.cancel_catalog();
    }

    pub(super) fn awaiting_filter_scope(&self) -> bool {
        self.active
            && !self.catalog_search
            && self.in_flight.is_some()
            && (self.current.is_none() || self.position.is_some())
    }

    pub(super) fn cancel_catalog(&mut self) {
        if self.catalog_pending {
            self.cancel_requests();
        }
    }

    fn cancel_navigation(&mut self) -> bool {
        if self.destination.take().is_some() {
            // Keep Describe running so the service can still open its usual tab.
            return true;
        }
        let searching = self.catalog_pending && self.current.is_some() && !self.reloading;
        if !self.opening_page && !searching {
            return false;
        }
        self.cancel_requests();
        self.position = None;
        true
    }

    fn cancel_requests(&mut self) {
        self.catalog_pending = false;
        self.prefetch_page = None;
        self.release = None;
        if let Some(loc) = &mut self.current {
            loc.native.after_load = None;
        }
        self.destination = None;
        self.opening_destination = false;
        self.opening_page = false;
        self.preview = None;
        self.generation += 1;
        self.playback = None;
        self.resolving = false;
        self.reloading = false;
        self.pending = None;
        self.retry = None;
        self.failure = PageFailure::Retry;
    }
}

struct Location {
    request: Request,
    page: Page,
    cursor: usize,
    native: native::View,
}

impl Location {
    fn pending_track(&self) -> Option<(AlbumKey, Option<usize>)> {
        let (index, _) = self.native.after_load.as_ref()?;
        Some(self.native.panel.as_ref().map_or((AlbumKey(*index as u64), None), |(key, _)| (*key, Some(*index))))
    }

    // Only a live, unchanged tab can keep its grid. A nested panel may have stale tracks.
    fn reusable(&self, request: &Request, page: &Page) -> bool {
        matches!(request, Request::Browse { cursor: None, .. })
            && self.request == *request
            && self.native.panel.is_none()
            && self.native.filter.is_none()
            && self.page.form.is_none()
            && self.page == *page
    }
}

// Reveal a fresh list or its new tail. A refresh must not blink the existing
// rows when metadata, the order or the number of loaded pages changes.
fn fresh_tab_rows(request: &Request, page: &Page, visible: Option<&Location>) -> Option<usize> {
    if !matches!(request, Request::Browse { cursor: None, .. })
        || page.layout != Layout::Rows
        || !page.sections.is_empty()
        || page.form.is_some()
    {
        return None;
    }
    let old = visible.filter(|l| l.request == *request).map_or(&[][..], |l| l.page.items.as_slice());
    let rows = &page.items;
    if old.len() == 1 && rows.len() == 1 && rows[0].id != old[0].id {
        return Some(0);
    }
    (old.len() < rows.len() && old.iter().zip(rows).all(|(a, b)| a.id == b.id)).then_some(old.len())
}

// A precise scroll can overshoot before GPUI clamps it during layout. Use
// the same row bounds for spacers and thumbnails, even on the last page.
fn row_window(count: usize, offset: f32, height: f32, margin: usize) -> std::ops::Range<usize> {
    let max = (count as f32 * artwork::ROW_HEIGHT - height).max(0.);
    let start = offset.clamp(0., max);
    let first = (start / artwork::ROW_HEIGHT).floor() as usize;
    let last = ((start + height) / artwork::ROW_HEIGHT).ceil() as usize;
    first.saturating_sub(margin).min(count)..last.saturating_add(margin).min(count)
}

fn visible_rows(count: usize, offset: f32, height: f32) -> std::ops::Range<usize> {
    let height = if height > 0. { height } else { 32. * artwork::ROW_HEIGHT };
    row_window(count, offset, height, 6)
}

fn source_metrics(mut metrics: GridMetrics, page: &Page) -> GridMetrics {
    // Standalone grids lack the section heading above the first row.
    if page.sections.is_empty() {
        metrics.pad_top = metrics.pad_top.max(20.);
    }
    metrics
}

// A section header and at least one caption must fit in a short window.
fn section_metrics(mut metrics: GridMetrics, width: f32, height: f32) -> GridMetrics {
    let room = (height - SECTION_HEADER - metrics.pad_top - metrics.caption - metrics.bottom_inset).max(80.);
    let columns = metrics.columns_for(width);
    if metrics.cover_for(width, columns) > room {
        let fit = ((width - 2. * metrics.pad_x + metrics.column_gap) / (room + metrics.column_gap)).ceil();
        metrics.cover = metrics.cover_for(width, fit as usize);
    }
    metrics
}

fn release_index(page: &Page, album: &str) -> Option<usize> {
    page.subject.as_deref().filter(|item| item.kind == Kind::Artist)?;
    page.items.iter().position(|item| item.kind == Kind::Album && item.id == album)
}

impl Location {
    fn advance_scroll(&self, now: Time, window: &Window, cx: &App) {
        // GPUI clamps the offset to the height of the opening panel on each layout.
        // Reapply it through the final layout, unless the user has taken over.
        if let Some(offset) = self.native.restore_offset.take() {
            self.native.scroll.set_offset(point(px(0.), px(-offset)));
            if self.native.sections.iter().any(|(_, grid)| grid.read(cx).section_resizing(cx)) {
                self.native.restore_offset.set(Some(offset));
                honeyamp_ui::debug::animate(window, cx, "source restore");
            }
            return;
        }
        if self.native.reveal_after_layout.get()
            && !matches!(self.native.glide.get(), Some((ScrollMotion::Tween(_), _)))
        {
            // Virtual rows use two spacers, so a logical index need not have a layout node.
            if !self.page.sections.is_empty() && self.section_bounds(self.scroll_index()).is_none() {
                honeyamp_ui::debug::animate(window, cx, "source layout");
                return;
            }
            self.native.reveal_after_layout.set(false);
            self.reveal_selection_at(now, cx);
        }
        let Some((motion, previous)) = self.native.glide.take() else {
            if self.native.reveal_after_layout.get() {
                honeyamp_ui::debug::animate(window, cx, "source layout");
            }
            return;
        };
        let scroll = &self.native.scroll;
        // A wheel or trackpad gesture takes over immediately.
        if f32::from(scroll.offset().y - previous).abs() > 0.5 {
            return;
        }
        let moving = motion.moving(now);
        let at = if moving { motion.value(now) } else { motion.target() };
        let y = px(-at.clamp(0., f32::from(scroll.max_offset().y).max(0.)));
        scroll.set_offset(point(px(0.), y));
        if moving {
            self.native.glide.set(Some((motion, y)));
            honeyamp_ui::debug::animate(window, cx, "source scroll");
        } else if self.native.reveal_after_layout.get() {
            honeyamp_ui::debug::animate(window, cx, "source layout");
        }
    }

    fn adjacent_section(&self, direction: Vertical) -> Option<usize> {
        if self.page.sections.len() < 2 {
            return None;
        }
        let index = self.scroll_index();
        let target = match direction {
            Vertical::Up => index.saturating_sub(1),
            Vertical::Down if index + 1 == self.page.sections.len() => return self.page.items.len().checked_sub(1),
            Vertical::Down => index + 1,
        };
        Some(self.page.sections[target].start)
    }

    fn select_item(&mut self, index: usize, cx: &mut Context<MainWindow>) {
        self.cursor = index;
        self.native.set_section(index, cx);
        if let Some(grid) = &self.native.grid {
            grid.update(cx, |g, cx| g.select_key(AlbumKey(index as u64), cx));
        }
    }

    fn land_on_release(&mut self, index: usize, cx: &mut Context<MainWindow>) {
        self.select_item(index, cx);
        if let Some(grid) = &self.native.grid {
            grid.update(cx, |grid, cx| grid.land(false, cx));
        }
        // GPUI consumes a scroll request before it records the first viewport.
        self.native.reveal_after_layout.set(!self.page.sections.is_empty());
    }

    fn featured_artist(&self, index: usize) -> bool {
        index == 0
            && matches!(self.request, Request::Search { .. })
            && self.page.sections.first().is_some_and(|s| s.layout == Layout::Rows)
            && self.page.items.first().is_some_and(|item| item.kind == Kind::Artist)
    }

    fn row_height(&self, i: usize) -> f32 {
        let size = self.row_size(i);
        if self.featured_artist(i) {
            ARTIST_HEIGHT
        } else if (!self.page.sections.is_empty() || self.page.items.len() == 1)
            && self.page.items.get(i).is_some_and(|item| item.kind == Kind::Station)
        {
            components::station_height(size)
        } else {
            components::row_height(size)
        }
    }

    fn menu_anchor(&self, cx: &App) -> MenuAnchor {
        let viewport = self.native.scroll.bounds();
        if self.native.navigation.is_some() {
            return self
                .native
                .header_mark
                .get()
                .map_or_else(|| viewport.origin.into(), |shape| MenuAnchor::row(shape.bounds.dilate(px(4.))));
        }
        if let Some(position) = self.native.grid.as_ref().and_then(|grid| grid.read(cx).menu_anchor()) {
            return position.into();
        }
        // A key can arrive before the first frame of the move. Anchor to the
        // destination, including a pending scroll, not the passing outline.
        if let Some((_, bottom, _)) = self.selection_bounds(cx) {
            let scroll = self.native.restore_offset.get().unwrap_or_else(|| self.native.scroll_spring().target());
            let column = self.cursor % self.columns();
            let height = self.row_height(self.cursor);
            let row = row_bounds(viewport, column as f32, self.columns(), bottom - scroll - height, height);
            return MenuAnchor::row(row.intersect(&viewport));
        }
        self.native.outline.get().map_or_else(|| viewport.origin.into(), |shape| MenuAnchor::row(shape.bounds))
    }

    fn selection_bounds(&self, cx: &App) -> Option<(f32, f32, Option<f32>)> {
        let scroll = &self.native.scroll;
        let index = self.scroll_index();
        Some(if let Some(section) = self.page.sections.get(index) {
            let bounds = self.section_bounds(index)?;
            if section.layout == Layout::Grid {
                let top = f32::from(bounds.top() - scroll.bounds().top());
                let (start, end, pitch) = self.native.grid.as_ref()?.read(cx).section_selection(cx)?;
                let bottom = top + SECTION_HEADER + end;
                let show_header = start <= 0. && bottom - top <= f32::from(scroll.bounds().size.height);
                (if show_header { top } else { top + SECTION_HEADER + start }, bottom, pitch)
            } else {
                let end = self.page.sections.get(index + 1).map_or(self.page.items.len(), |s| s.start);
                let bottom = f32::from(bounds.bottom() - scroll.bounds().top())
                    - (self.cursor + 1..end).map(|i| self.row_height(i)).sum::<f32>();
                let top = if self.cursor == section.start {
                    f32::from(bounds.top() - scroll.bounds().top())
                } else {
                    bottom - self.row_height(self.cursor)
                };
                (top, bottom, (self.cursor != section.start).then_some(self.row_height(self.cursor)))
            }
        } else {
            let top = self.row(self.cursor) as f32 * artwork::ROW_HEIGHT;
            let height = self.row_height(self.cursor);
            (top, top + height, Some(height))
        })
    }

    fn reveal_hidden(&self, cx: &mut Context<MainWindow>) -> bool {
        if let Some(inputs) = &self.native.form {
            return inputs.scroll.reveal_hidden(self.cursor);
        }
        if self.native.navigation.is_some() || self.page.items.is_empty() {
            return false;
        }
        if self.page.sections.is_empty()
            && let Some(grid) = &self.native.grid
        {
            return grid.update(cx, |g, cx| g.reveal_hidden_cursor(cx));
        }
        let Some((top, bottom, _)) = self.selection_bounds(cx) else { return false };
        let height = f32::from(self.native.scroll.bounds().size.height);
        let center = (top + bottom) / 2. - self.native.scroll_spring().target();
        if height <= 0. || (0.0..=height).contains(&center) {
            return false;
        }
        self.reveal_selection(cx);
        true
    }

    fn reveal_selection(&self, cx: &App) {
        self.reveal_selection_at(Clock::global(cx).now(), cx);
    }

    fn reveal_selection_at(&self, now: Time, cx: &App) {
        self.native.restore_offset.set(None);
        let scroll = &self.native.scroll;
        if self.native.sections.iter().any(|(_, grid)| grid.read(cx).section_resizing(cx)) {
            self.native.reveal_after_layout.set(true);
        }
        let Some((top, bottom, pitch)) = self.selection_bounds(cx) else { return };
        let height = f32::from(scroll.bounds().size.height);
        let offset = -f32::from(scroll.offset().y);
        let mut spring = self.native.scroll_spring();
        let lower = (bottom - height).min(top);
        let (margin, stiffness) = pitch.map_or((0., Spring::SCROLL), |pitch| Spring::list_follow(pitch, top - lower));
        let next = spring.target().max(lower + margin).min(top - margin);
        let next = next.clamp(0., f32::from(scroll.max_offset().y).max(0.));
        // A follow margin should not leave half a title or a sliver of Show All
        // above the list. Keep the whole header when the selection still fits.
        let next = if !self.page.sections.is_empty()
            && let Some(bounds) = self.section_bounds(self.scroll_index())
        {
            let header = f32::from(bounds.top() - scroll.bounds().top());
            if self.scrolling_intro() && self.scroll_index() == 0 && top == header && bottom <= height {
                0.
            } else if lower <= header && next > header && next < header + SECTION_HEADER {
                header
            } else {
                next
            }
        } else {
            next
        };
        self.follow_selection(Clock::global(cx), now, &mut spring, next, stiffness);
        let moving = next != offset || !spring.settled(now);
        self.native.glide.set(moving.then_some((ScrollMotion::Spring(spring), scroll.offset().y)));
    }

    fn follow_selection(&self, clock: &Clock, now: Time, scroll: &mut Spring, next: f32, stiffness: f32) {
        if next != scroll.target() {
            clock.spring_to_at(now, scroll, next, stiffness);
        }
        // Retarget both at the key event. Waiting until paint would give the
        // scroll a frame's head start on every repeat.
        if self.native.grid.is_none() && self.native.navigation.is_none() {
            self.native.row_ring.set(Some(self.row_spring(clock, now, stiffness)));
        }
    }

    fn row_spring(&self, clock: &Clock, now: Time, stiffness: f32) -> Spring {
        let target = self.row(self.cursor) as f32 * self.row_height(self.cursor);
        let mut ring = self.native.row_ring.get().unwrap_or_else(|| Spring::rest(target));
        if ring.target() != target {
            clock.spring_to_at(now, &mut ring, target, stiffness);
        }
        ring
    }

    fn track_context(&self, cx: &App) -> bool {
        self.native.grid.as_ref().map_or_else(
            || self.page.items.get(self.cursor).is_some_and(|item| item.kind == Kind::Track && item.play),
            |grid| grid.read(cx).in_tracks(),
        )
    }

    fn action_target<'a>(&'a self, cursor: Option<&'a Item>) -> Option<&'a Item> {
        if self.native.navigation.is_some() { self.page.subject.as_deref() } else { cursor }
    }

    fn page_track(&self) -> Option<&Item> {
        self.page.items.get(self.cursor).filter(|item| item.play && item.kind == Kind::Track)
    }

    fn focused_item(&self, cx: &App) -> Option<&Item> {
        if let Some(track) = self.header_track() {
            return Some(track);
        }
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
        if let Some(request) = self.next_playlists() {
            return Some(request);
        }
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
        if let Some(hit) = &self.native.filter {
            return &hit.query;
        }
        let Request::Search { query, .. } = &self.request else { return "" };
        self.page.selected_category.as_ref().and_then(|prefix| query.strip_prefix(prefix)).unwrap_or(query).trim()
    }
}

impl MainWindow {
    pub(crate) fn account_changed(&mut self, cx: &mut Context<Self>) {
        self.dismiss_menu(cx);
        self.source.offline = offline::State::default();
        self.refresh_task(cx);
        self.source.listened.clear();
        self.forget_station_image(cx);
        self.source.cancel_requests();
        self.source.history.clear();
        self.source.current = None;
        self.source.query.clear();
        self.source.position = None;
        self.refresh_source(cx);
        self.center.update(cx, |_, cx| cx.notify());
    }

    pub(super) fn sync_collection(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.source.selected.clone() else { return };
        let job = api::invalidate_collection(id.clone(), cx);
        cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(async move { job() }).await;
            let _ = this.update(cx, |this, cx| {
                if this.source.selected.as_ref() == Some(&id) {
                    if let Err(message) = result {
                        this.notify_error(message, cx);
                    } else {
                        this.refresh_source(cx);
                    }
                }
            });
        })
        .detach();
    }

    pub(crate) fn refresh_source(&mut self, cx: &mut Context<Self>) {
        self.source.recent.clear();
        self.source.artwork.clear();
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
        let names = tab_names(d);
        crate::platform::menu::source_views(Some(&names), cx);
        let index = s.tab;
        self.title.update(cx, |title, cx| {
            title.source_tabs = Some((names, index));
            cx.notify();
        });
        let keep_offline = tab.is_some() && s.current.as_ref().is_some_and(|loc| offline::local(&loc.request));
        if !same_start && !keep_offline || tab.is_none() {
            s.current = None;
            s.history.clear();
            self.source_tab(0, window, cx);
            return;
        }
        // A filtered cursor indexes matches, not the list that will be reloaded.
        let refilter = s.saved_filter(cx);
        if refilter.is_some() {
            s.current = s.history.pop();
        }
        if keep_offline {
            // Esc must still reach the local list. Recheck its rows against the new grant on return.
            s.history.retain(|loc| offline::local(&loc.request));
            s.tab_changed_at = Some(s.generation);
        } else {
            s.history.clear();
        }
        if let Some(loc) = &s.current {
            if matches!(loc.request, Request::Submit { .. }) {
                self.source_tab(index, window, cx);
                return;
            }
            s.position = Some(position::Position {
                refilter,
                source: s.selected.clone().unwrap(),
                tab: d.tabs[s.tab].id.clone(),
                start: d.tabs[0].id.clone(),
                local: false,
                ..position::Position::capture(loc, cx)
            });
            let request = loc.request.clone();
            s.reloading = true;
            self.fetch_source(request, cx);
        } else {
            self.source_tab(index, window, cx);
        }
    }

    pub(super) fn resume_source_read(&mut self, cx: &mut Context<Self>) {
        self.reconnect_offline(cx);
        if self.source.active
            && self.source.in_flight.is_none()
            && self.source.resume_first_page()
            && self.source.selected == api::selected_source(cx)
        {
            self.retry_source(cx);
        }
    }

    pub(crate) fn sync_source(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let selected = api::selected_source(cx);
        if self.source.selected == selected {
            return;
        }
        self.hide_source(window, cx);
        self.back.retain(|target| !matches!(target, super::BackTarget::Service));
        self.source.descriptor = None;
        self.title.update(cx, |title, cx| {
            title.source_return = None;
            cx.notify();
        });
        self.source.artwork.clear();
        self.source.offline = offline::State::default();
        self.refresh_task(cx);
        self.source.listened.clear();
        self.forget_station_image(cx);
        self.source.selected = selected;
        self.source.position = None;
        if let Some((id, digest)) = &self.source.selected {
            self.source.saved.retain(|name, saved| name != id || saved.digest == *digest);
        }
        if self.source.selected.is_some() {
            // The service may still own playback while the listener browses local albums.
            // Keep that scope for commands arriving as the window reopens.
            if api::active_library(cx).is_none() {
                self.fetch_source(Request::Describe, cx);
                return;
            }
            self.switch_playlist_library(cx);
            self.source.active = true;
            self.title.update(cx, |title, cx| {
                title.source_tabs = Some((Vec::new(), 0));
                cx.notify();
            });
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
        self.source.return_source = None;
        self.source.recent.clear();
        crate::platform::menu::source_views(None, cx);
        self.source.remember(self.filter.read(cx).text());
        let s = &mut self.source;
        s.artwork.suspend();
        s.cancel_requests();
        s.history.clear();
        s.current = None;
        s.tab = 0;
        if s.active {
            self.filter.update(cx, |field, cx| {
                field.set_placeholder(tr("app-filter"), cx);
                field.set_text(&self.filter_shown, window, cx);
            });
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
        let placement = match action {
            Some(Command::QueueAdd) => Some(Placement::End),
            Some(Command::PlayNext) => Some(Placement::Next),
            _ => None,
        };
        if let Request::Resolve { id } = &req {
            let Some(source) = &self.source.selected else { return };
            let Some(item) = self.source.current.as_ref().and_then(|loc| loc.focused_item(cx)) else { return };
            let playback = self.source.playback_options(cx);
            if &item.id != id || !playback.supports(item, action.as_ref().unwrap_or(&Command::Activate)) {
                return;
            }
            if playback.external {
                api::external_item(source, item, placement, cx);
                return;
            }
        }
        self.source.playback = (matches!(req, Request::Resolve { .. }) || action.is_some())
            .then(|| api::PlaybackChoice::begin(placement, cx));
        self.fetch_source_request(req, action, cx);
    }

    fn fetch_source_request(&mut self, req: Request, action: Option<Command>, cx: &mut Context<Self>) {
        if self.source.discard_superseded_playback() {
            self.reload_changed_tab(cx);
            self.center.update(cx, |_, cx| cx.notify());
            return;
        }
        // Never join tracks from two revisions. A partial list cannot prove
        // which copy the listener selected after an earlier row was removed.
        if self.source.edited_cursor(&req) {
            let interrupted = self.source.playback.is_some();
            self.source.cancel_requests();
            self.reload_changed_tab(cx);
            if interrupted {
                self.notify_error(tr("playlist-stale").to_owned(), cx);
            }
            return;
        }
        // Playback can wait on the page already in flight. Keep its generation
        // and cursor so even a failed request reaches the normal retry path.
        if self.source.pending.is_none()
            && self.source.prefetch_page.as_ref().is_some_and(|(page, _)| page == &req)
            && let Some(target) = self.source.current.as_ref().and_then(Location::pending_track)
        {
            self.source.show_loading(Some(target), false, cx);
            self.center.update(cx, |_, cx| cx.notify());
            return;
        }
        if self.source.preview.as_ref().is_some_and(|p| p.request != req && !p.native.playlist_changed) {
            self.source.preview = None;
        }
        if let Some((artist, album)) = &self.source.release
            && !matches!(&req, Request::Detail { id, cursor: None } if self.source.descriptor.as_ref().and_then(|d| d.release_id(artist, album)).as_ref() == Some(id))
        {
            self.source.release = None;
        }
        let Some(id) = self.source.selected.clone() else { return };
        let Some(session) = api::active_session(&id, cx) else { return };
        self.source.retry = None;
        self.source.failure = PageFailure::Retry;
        self.source.resolving = false;
        self.source.generation += 1;
        self.source.catalog_pending = matches!(req, Request::Search { cursor: None, .. });
        self.source.opening_page =
            matches!(req, Request::Detail { cursor: None, .. } | Request::Submit { cursor: None, .. })
                && action.is_none()
                && self.source.current.is_some()
                && !self.source.reloading;
        if let Some(loc) = &mut self.source.current
            && loc.native.after_load.is_some()
            && loc.more_tracks().as_ref() != Some(&req)
            && loc.next().as_ref() != Some(&req)
        {
            loc.native.after_load = None;
        }
        if self.source.in_flight.is_some() {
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
        let panel_page = self.source.current.as_ref().is_some_and(|l| l.more_tracks().as_ref() == Some(&req));
        self.source.in_flight = Some(generation);
        let target = self.source.current.as_ref().and_then(|loc| {
            if let Some(target) = loc.pending_track() {
                return Some(target);
            }
            let key = AlbumKey(loc.cursor as u64);
            match &req {
                Request::Resolve { id } if loc.focused_item(cx)?.id == *id => {
                    let panel = loc.native.grid.as_ref().map(|g| g.read(cx)).filter(|g| g.in_tracks());
                    Some(panel.and_then(|g| g.track_cursor()).map_or((key, None), |(key, i)| (key, Some(i))))
                }
                Request::Detail { id, cursor: None } if loc.page.items.get(loc.cursor)?.id == *id => Some((key, None)),
                _ => None,
            }
        });
        self.source.show_loading(target, target.is_none() && !self.source.prefetch, cx);
        let describe = matches!(req, Request::Describe);
        let history = describe.then(|| self.source.listened.read(id.clone())).flatten();
        let local = self.source.listened.page(&req, self.source.current.as_ref().map(|loc| &loc.page));
        let job = api::source_job(id.clone(), req.clone(), None, cx);
        let offline_request = req.clone();
        let offline_worker = (describe || offline::local(&req)).then(|| api::offline::Worker::new(&id, cx)).flatten();
        let describes_offline = describe && offline_worker.is_some();
        let offline_name = if describe { api::plugin_name(&id.0, cx) } else { String::new() };
        let online = super::setup::plugin_network(cx).allowed();
        let busy = self.source.offline.busy();
        let handle = self.window_handle;
        let (tx, rx) = async_channel::bounded(1);
        let forward = (self.source.prefetch && action.is_none()).then(|| {
            let (send, receive) = async_channel::bounded(1);
            self.source.prefetch_page = Some((req.clone(), receive));
            send
        });
        let provider = describe.then(|| id.0.clone());
        if let Err(e) = std::thread::Builder::new().name("music-source".into()).spawn(move || {
            let position = provider.as_deref().map(position::Position::load).unwrap_or_default();
            let (result, library) = offline::load(&offline_request, offline_name, offline_worker, busy, online, || {
                local.map_or_else(job, Ok)
            });
            let _ = tx.try_send((result, position, history.and_then(|rx| rx.recv().ok()), library));
        }) {
            self.source.in_flight = None;
            self.source.opening_page = false;
            self.source.catalog_pending = false;
            self.source.prefetch_page = None;
            self.source.prefetch = false;
            self.source.retry = Some((req, action));
            self.notify_error(e.to_string(), cx);
            return;
        }
        self.source.offline.describing = describes_offline;
        self.center.update(cx, |_, cx| cx.notify());
        cx.spawn(async move |this, cx| {
            let (result, (position, view), history, mut library) =
                rx.recv().await.unwrap_or_else(|e| (Err(e.to_string()), Default::default(), None, None));
            let _ = handle.update(cx, |_, window, cx| {
                let _ = this.update(cx, |this, cx| {
                    this.source.in_flight = None;
                    let same_source =
                        api::selected_source(cx).as_ref() == Some(&id) && api::active_session(&id, cx) == Some(session);
                    this.source.finish_offline_request(generation);
                    // A click on a visible tab can supersede an online descriptor
                    // while its offline access check is still running.
                    if describes_offline
                        && online
                        && same_source
                        && this.source.generation != generation
                        && this.source.selected.as_ref() == Some(&id)
                        && matches!(result, Ok(Reply::Descriptor(_)))
                        && let Some(data) = library.take()
                    {
                        this.restore_offline_access(&id, data, cx);
                    }
                    if same_source && this.source.offline.restore_tabs {
                        // Finish the local page (including any pending navigation) before describing the service.
                        cx.defer_in(window, |this, _, cx| this.restore_offline_tabs(cx));
                    }
                    this.source.opening_page = false;
                    this.source.catalog_pending = false;
                    this.source.prefetch = false;
                    this.source.prefetch_page = None;
                    if let Some((next, action)) = this.source.pending.take() {
                        this.fetch_source_request(next, action, cx);
                        return;
                    }
                    let panel_closed = panel_page
                        && !this.source.current.as_ref().is_some_and(|l| l.more_tracks().as_ref() == Some(&req));
                    if this.source.generation != generation || !same_source || panel_closed {
                        // Only the filter that claimed this request still holds a receiver.
                        if same_source {
                            if let Some(send) = forward {
                                let _ = send.try_send(result);
                            }
                            this.reload_changed_tab(cx);
                        }
                        this.center.update(cx, |_, cx| cx.notify());
                        return;
                    }
                    let action = if this.source.discard_superseded_playback() {
                        // Keep a useful prefetched page, but discard its playback action.
                        if !matches!(result, Ok(Reply::Page(_))) || forward.is_none() {
                            this.reload_changed_tab(cx);
                            this.center.update(cx, |_, cx| cx.notify());
                            return;
                        }
                        None
                    } else {
                        action
                    };
                    if this.source.stale_playlist_read(generation, &req, &result)
                        || this.source.stale_offline_page(&req, generation)
                    {
                        this.fetch_source_request(req, action, cx);
                        return;
                    }
                    if action.is_none() && matches!(req, Request::Browse { cursor: None, .. }) {
                        if this.source.tab_changed_at == Some(generation) {
                            this.fetch_source(req, cx);
                            return;
                        }
                        if matches!(result, Ok(Reply::Page(_))) {
                            this.source.tab_changed_at = None;
                        }
                    }
                    let preview = if this.source.playlist_preview() && matches!(result, Ok(Reply::Page(_))) {
                        None
                    } else {
                        this.source.preview.take()
                    };
                    if describe || offline::local(&req) {
                        this.source.offline.set(library, cx);
                        if describe && api::offline::supported(&id, cx) {
                            cx.set_global(api::offline::Changed(id.clone()));
                        }
                    }
                    if offline::local(&req) && result.is_err() {
                        this.source.forget_offline_page();
                        this.reload_offline(&id, cx);
                        return;
                    }
                    if matches!(result, Ok(Reply::Descriptor(_))) {
                        this.background_offline(cx);
                        // Remember a page only under the sign-in that opened it.
                        // A busy user store can prevent a recent-history read.
                        this.source.listened.restore(history.unwrap_or((session, Vec::new())), Some(session));
                        if let Some(view) = view {
                            this.source.track_views.entry(id.0.clone()).or_insert(view);
                        }
                    }
                    match result {
                        Ok(Reply::Descriptor(d)) if this.source.descriptor.is_some() => {
                            this.refresh_source_tabs(d, window, cx)
                        }
                        Ok(Reply::Descriptor(d)) => {
                            let position = position.filter(|p| {
                                Some(p.session) == this.source.listened.session
                                    && p.matches(&id, &d)
                                    && !this.source.saved.contains_key(&id.0)
                            });
                            this.open_source_destination(&id, d, position, window, cx);
                        }
                        Ok(Reply::Page(mut page)) => {
                            if matches!(req, Request::Browse { .. })
                                && offline::local(&req)
                                && let Some(action) = this.source.offline.action()
                            {
                                page.items.push(action);
                            }
                            let opening = this.source.current.is_none() || this.source.position.is_some();
                            let recent_count = stream_likes::add_recent(&mut page, &this.source.listened.items);
                            if let Some((artist, album)) = this.source.release.take() {
                                let Some(index) = release_index(&page, &album) else {
                                    this.fetch_source(Request::Detail { id: album, cursor: None }, cx);
                                    return;
                                };
                                if let Some(subject) = page.subject.as_deref_mut() {
                                    subject.id.clone_from(&artist);
                                }
                                this.accept_source_page(
                                    Request::Detail { id: artist, cursor: None },
                                    *page,
                                    recent_count,
                                    action,
                                    window,
                                    cx,
                                );
                                if let Some(loc) = &mut this.source.current {
                                    loc.land_on_release(index, cx);
                                }
                            } else if action.is_none() && preview.as_ref().is_some_and(|old| old.reusable(&req, &page))
                            {
                                this.source.current = preview;
                            } else {
                                let first =
                                    fresh_tab_rows(&req, &page, preview.as_ref().or(this.source.current.as_ref()));
                                let play_rows = matches!(action, Some(Command::PlayAlbum))
                                    && this.source.current.as_ref().is_some_and(|loc| loc.native.grid.is_none());
                                this.accept_source_page(req, *page, recent_count, action, window, cx);
                                if let Some(first) = first
                                    && let Some(loc) = &mut this.source.current
                                {
                                    loc.fade_appended_rows(first, Clock::global(cx));
                                }
                                if play_rows
                                    && let Some(loc) = &this.source.current
                                    && let Some(index) =
                                        loc.page.items.iter().position(|i| i.kind == Kind::Track && i.play)
                                {
                                    let choice = this.source.playback.take();
                                    this.resolve_source_list(0..loc.page.items.len(), index, choice, cx);
                                }
                            }
                            let refilter = this.source.position.as_ref().and_then(|p| p.refilter.clone());
                            if let Some(next) = this.source.restore_position(cx) {
                                this.fetch_source(next, cx);
                            } else {
                                if let Some(old) = this.source.preview.take()
                                    && let Some(loc) = &mut this.source.current
                                {
                                    loc.refresh_open_playlist(old, cx);
                                }
                                if let Some(saved) = refilter {
                                    this.restore_filter(saved, window, cx);
                                } else if opening && this.filter.read(cx).focus_handle(cx).is_focused(window) {
                                    this.filter_source_list(window, cx);
                                }
                            }
                            this.schedule_save(cx);
                        }
                        Ok(Reply::Playback(playback)) => {
                            let choice = this.source.finish_resolution();
                            this.reload_changed_tab(cx);
                            let placement = match action {
                                Some(Command::QueueAdd) => Some(Placement::End),
                                Some(Command::PlayNext) => Some(Placement::Next),
                                _ => None,
                            };
                            let request = match playback {
                                Playback::Unavailable { .. } => {
                                    this.notify_error(tr("playlist-unavailable").to_owned(), cx);
                                    return;
                                }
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
                                    PlayerRequest::LibrarySelection(id.0, vec![Target::Track(key)], placement)
                                }
                                Playback::Remote { stream } => {
                                    let Request::Resolve { id: track } = req else { return };
                                    let mut item = Remote::new(id.0, id.1, track, &stream).in_session(session);
                                    if let Some(mut row) = selected_row {
                                        item.event_context = row.event_context.take();
                                        if placement.is_none() {
                                            item.radio_cursor = row.radio_cursor.take();
                                        }
                                        apply_row(&mut item, row);
                                    }
                                    let item = std::sync::Arc::new(item);
                                    PlayerRequest::Stream(item, placement)
                                }
                            };
                            let Some(choice) = choice else { return };
                            choice.accepted();
                            player::with(cx, |p, _| p.source_request(request));
                            if let Some(place) = placement {
                                this.show_feedback(super::feedback::queued(place, None), cx);
                            }
                        }
                        Err(e) => {
                            // Retrying Describe must not submit an earlier query.
                            this.source.destination = None;
                            if let Some((_, album)) = this.source.release.take()
                                && e != honeyamp_core::net::account::SIGN_IN
                            {
                                this.fetch_source(Request::Detail { id: album, cursor: None }, cx);
                                return;
                            }
                            let failure = PageFailure::classify(&e, || api::source_login(&id, cx).is_some());
                            if failure != PageFailure::SignIn
                                && let Request::Resolve { id } = req
                            {
                                this.retry_error(
                                    failure.notice(e),
                                    Retry::Resolve(generation, id, action.map(Box::new)),
                                    cx,
                                );
                            } else {
                                this.source.retry = Some((req, action));
                                this.source.failure = failure;
                                if matches!(failure, PageFailure::Retry | PageFailure::SourceChanged)
                                    || this.source.current.is_some()
                                    || this.source.preview.is_some()
                                {
                                    this.retry_error(failure.notice(e), Retry::Page(generation), cx);
                                }
                            }
                        }
                    }
                    if this.source.in_flight.is_none() {
                        this.source.opening_destination = false;
                        this.reload_changed_tab(cx);
                    }
                    this.center.update(cx, |_, cx| cx.notify());
                });
            });
        })
        .detach();
    }

    fn open_source_destination(
        &mut self,
        id: &api::SourceId,
        descriptor: Descriptor,
        position: Option<position::Position>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let destination = self.source.destination.take();
        let entry = destination.as_ref().map_or(TabEntry::Browse, |target| target.entry(&descriptor));
        let local = api::active_library(cx).is_none() || position.as_ref().is_some_and(|p| p.local);
        self.source.position = position;
        self.source.descriptor = Some(descriptor);
        if local && matches!(destination, None | Some(Destination::Search(_) | Destination::Filter)) {
            self.leave_source(window, cx);
            if destination.is_some() {
                self.notify_error(tr("source-search-changed").to_owned(), cx);
            }
            return;
        }

        self.source.active = false;
        self.enter_source_tab(0, entry, window, cx);
        match destination {
            Some(Destination::Detail(detail, artist)) => self.open_source_release(id, detail, artist, window, cx),
            Some(Destination::View(command, steps)) => {
                self.source_view(&command, steps, window, cx);
            }
            Some(Destination::Search(query)) => {
                if let Err(message) = self.search_source(query, window, cx) {
                    self.notify_error(message.to_owned(), cx);
                }
            }
            Some(Destination::Filter) => {
                self.filter_source_list(window, cx);
            }
            None => return,
        }
        self.source.opening_destination = entry == TabEntry::Direct && self.source.in_flight.is_some();
    }

    pub(crate) fn return_to_service(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.source.active {
            self.prepare_navigation(window, cx);
            self.source_tab(0, window, cx);
        }
    }

    pub(super) fn source_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.cancel_playlist_picker();
        self.source.return_source = None;
        self.enter_source_tab(index, TabEntry::Browse, window, cx);
    }

    fn enter_source_tab(&mut self, index: usize, entry: TabEntry, window: &mut Window, cx: &mut Context<Self>) {
        let direct_jump = entry == TabEntry::Direct;
        // The extra tab in Local always emits index zero, regardless of where we left.
        let returning = !self.source.showing();
        if returning {
            self.back.retain(|target| !matches!(target, super::BackTarget::Service));
        }
        let expired = returning && !direct_jump && self.source.expired_tab();
        let index = if returning {
            let saved = self.source.restore();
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
        let Some(tab) = d.tabs.get(index).map(|tab| tab.id.clone()) else { return };
        let names = tab_names(d);
        crate::platform::menu::source_views(Some(&names), cx);
        self.source.cancel_requests();
        api::browse_local(false, cx);
        self.switch_playlist_library(cx);
        self.title.update(cx, |t, cx| {
            t.close_more(cx);
            t.source_return = None;
            t.source_tabs = Some((names, index));
            cx.notify()
        });

        let resume = returning && self.source.tab == index && self.source.current.is_some();
        self.source.active = true;
        self.source.catalog_search = false;
        if !resume {
            self.source.swap_tab(index);
            if returning {
                self.source.preview = None;
            }
        }
        if expired
            && resume
            && let Some(loc) = self.source.current.as_ref()
        {
            self.source.position =
                Some(position::Position { tab: tab.clone(), ..position::Position::capture(loc, cx) });
            self.source.current = None;
        }
        if !direct_jump {
            self.refresh_recent(window, cx);
            self.continue_filter(cx);
        }
        if entry != TabEntry::KeepFilter {
            self.filter.update(cx, |field, cx| field.set_text(&self.source.query, window, cx));
        }
        let owner = cx.weak_entity();
        self.center.update(cx, |center, cx| {
            center.source = Some(owner);
            center.view_changed(cx);
            cx.notify()
        });
        if self.source.current.is_some() {
            self.schedule_save(cx);
        } else if !direct_jump {
            self.fetch_source(Request::Browse { tab, cursor: None }, cx);
        }
    }

    /// Only the window knows about the extra tab that returns to the service.
    pub(crate) fn previous_tab_with_return(&self, steps: u32, cx: &App) -> Option<usize> {
        if self.source.showing() || self.source.descriptor.is_none() {
            return None;
        }
        let config = &app::state(cx).config;
        let current = config.resolve_tab(&self.view_name)?;
        Some(previous_tab(current, config.tab_names().len() + 1, steps))
    }

    /// Numbered gt addresses the visible tab bar, including its return tab.
    pub(crate) fn source_number(
        &mut self,
        position: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<bool> {
        let Some(d) = self.source.descriptor.as_ref() else {
            if self.source.active && self.source.in_flight.is_some() {
                let view = Command::View((position + 1).to_string());
                return Some(self.source_view(&view, 1, window, cx));
            }
            return self.source.active.then_some(false);
        };
        if self.source.showing() {
            if position >= d.tabs.len() {
                return Some(false);
            }
            self.select_source_view(position, window, cx);
        } else if position == app::state(cx).config.tab_names().len() {
            self.source_tab(0, window, cx);
        } else {
            return None;
        }
        Some(true)
    }

    pub(crate) fn source_view(
        &mut self,
        command: &Command,
        steps: u32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        self.cancel_playlist_picker();
        let Some(d) = &self.source.descriptor else {
            if self.source.active && self.source.in_flight.is_some() {
                self.source.destination = Some(Destination::View(command.clone(), steps));
            }
            return self.source.active;
        };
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
        if let Command::View(name) = command
            && shortcuts::history_view(name)
        {
            if !self.source.listened.items.is_empty() {
                self.prepare_navigation(window, cx);
                self.leave_lyrics_fullscreen(window, cx);
                self.end_takeover(window, cx);
                self.focus_grid(window, cx);
                self.fetch_source(Request::Detail { id: history::ALL.into(), cursor: None }, cx);
            }
            return true;
        }
        if let Some(index) = view_tab(d, self.source.tab, command, steps) {
            // A whole lap must not reload the page or discard a drill-down.
            if index == self.source.tab
                && matches!(command, Command::PreviousView | Command::NextView)
                && (self.source.current.is_some() || self.source.in_flight.is_some())
            {
                return true;
            }
            self.select_source_view(index, window, cx);
        } else {
            self.notify_error(tr("app-missing-view").to_owned(), cx);
        }
        true
    }

    fn select_source_view(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.prepare_navigation(window, cx);
        self.leave_lyrics_fullscreen(window, cx);
        self.end_takeover(window, cx);
        self.source_tab(index, window, cx);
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
        self.source.position = None;
        if self.filter_source_list(window, cx) {
            self.retry_filter(cx);
            self.focus_grid(window, cx);
            return;
        }
        let query = self.filter.read(cx).text().trim().to_owned();
        if query.is_empty() && self.source.searchable_list() {
            self.source.cancel_catalog();
            self.source.catalog_search = false;
            self.focus_grid(window, cx);
            return;
        }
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

    pub(crate) fn search_source(
        &mut self,
        query: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), &'static str> {
        // Catalog search shares the filter field. A dialog above it would
        // still handle the query's keystrokes, including Enter to remove a track.
        if !self.can_focus_browser(cx) {
            return Err(tr("app-dialog-open"));
        }
        if self.source.selected.is_none() || self.source.selected != api::active_library(cx) {
            return Err(tr("source-search-changed"));
        }
        if self.source.descriptor.is_none() && self.source.active && self.source.in_flight.is_some() {
            self.source.destination = Some(Destination::Search(query));
            return Ok(());
        }
        if !self.source.descriptor.as_ref().ok_or_else(|| tr("app-unavailable"))?.search {
            return Err(tr("source-search-unsupported"));
        }
        let submit = query.is_some();
        let returning = !self.source.active;
        if returning {
            self.source.return_source = None;
            let searching = query.as_deref().is_some_and(|text| !text.trim().is_empty());
            let entry = if searching { TabEntry::Direct } else { TabEntry::Browse };
            self.enter_source_tab(self.source.tab, entry, window, cx);
        }
        self.set_source_scope(true, window, cx);
        if let Some(query) = query {
            self.filter.update(cx, |field, cx| field.set_text(&query, window, cx));
        }
        let query = self.filter.read(cx).text().to_owned();
        if submit && !query.trim().is_empty() {
            self.source_filter(window, cx);
            self.source.opening_destination = returning && self.source.in_flight.is_some();
        } else {
            window.focus(&self.filter.read(cx).focus_handle(cx), cx);
        }
        Ok(())
    }

    pub(super) fn source_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.source.catalog_search = false;
        if self.source.current.is_none()
            && (self.source.catalog_pending || matches!(self.source.retry, Some((Request::Search { .. }, _))))
        {
            self.source_tab(self.source.tab, window, cx);
            return;
        }
        if self.source.cancel_navigation() {
            self.filter.update(cx, |input, cx| input.set_text(self.source.current_query(), window, cx));
            self.focus_grid(window, cx);
            self.source.show_loading(None, false, cx);
            self.center.update(cx, |_, cx| cx.notify());
            return;
        }
        if self.source.matches().is_some() {
            self.restore_list(cx);
            self.source.refresh_history();
            self.reload_changed_tab(cx);
            self.filter.update(cx, |input, cx| input.set_text(self.source.current_query(), window, cx));
            self.focus_grid(window, cx);
            return;
        }
        if self.source.return_source.as_ref().is_some_and(|back| self.source.history.len() <= back.depth) {
            let back = self.source.return_source.take().unwrap();
            if self.source.selected == back.selected {
                self.leave_source(window, cx);
            } else {
                api::select_source_then(back.selected.map(|s| s.0), cx, move |cx| {
                    if back.local
                        && let Some(handle) = app::main_window(cx)
                    {
                        let _ = handle.update(cx, |main, window, cx| main.leave_source(window, cx));
                    }
                });
            }
            self.focus_grid(window, cx);
            return;
        }
        if self.source.history.is_empty() {
            // A direct search in a reopened window has no previous page to pop.
            if self.source.current.as_ref().is_some_and(|loc| matches!(loc.request, Request::Search { .. })) {
                self.source_tab(self.source.tab, window, cx);
            }
            return;
        }
        self.source.cancel_requests();
        self.source.position = None;
        if let Some(old) = self.source.history.pop() {
            self.source.current = Some(old);
            self.reload_changed_tab(cx);
            self.refresh_recent(window, cx);
            self.continue_filter(cx);
            self.filter.update(cx, |field, cx| field.set_text(self.source.current_query(), window, cx));
            self.focus_grid(window, cx);
            self.schedule_save(cx);
            self.center.update(cx, |_, cx| cx.notify());
        }
    }

    fn source_pick(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.source.blocks_input() {
            return;
        }
        if self.pick_offline(index, &Command::Activate, window, cx) {
            return;
        }
        let playback = self.source.playback_options(cx);
        if self
            .source
            .current
            .as_ref()
            .and_then(|loc| loc.page.items.get(index))
            .is_some_and(|row| row.kind == Kind::Track && playback.supports(row, &Command::Activate))
            && self.play_filtered(index, window, cx)
        {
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
                } else if !self.source.resolving() {
                    self.start_station(station, cursor, name, cx);
                }
                return;
            }
            Some(i) if i.kind == Kind::Track && playback.supports(i, &Command::Activate) => {
                if let Some(range) = loc.track_list(index) {
                    self.focus_grid(window, cx);
                    self.play_source_list(range, index, cx);
                    return;
                }
                Request::Resolve { id: i.id.clone() }
            }
            Some(i) if i.open => Request::Detail { id: i.id.clone(), cursor: None },
            _ => return,
        };
        self.focus_grid(window, cx);
        self.fetch_source(request, cx);
    }

    fn start_station(&mut self, station: String, cursor: String, name: String, cx: &mut Context<Self>) {
        let Some(session) = self.source.selected.as_ref().and_then(|id| api::active_session(id, cx)) else { return };
        self.source.cancel_requests();
        self.source.playback = Some(api::PlaybackChoice::begin(None, cx));
        self.station_attempt(session, station, cursor, name, 0, cx);
    }

    fn station_attempt(
        &mut self,
        session: u64,
        station: String,
        cursor: String,
        name: String,
        attempt: usize,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = self.source.selected.clone() else { return };
        if api::active_session(&id, cx) != Some(session) {
            return;
        }
        let generation = self.source.generation;
        self.source.resolving = true;
        self.center.update(cx, |_, cx| cx.notify());
        if let Some(loc) = &self.source.current {
            self.source.show_loading(Some((AlbumKey(loc.cursor as u64), None)), false, cx);
        }
        let Some(choice) = self.source.playback.clone() else { return };
        let request = api::RadioStart::Station { id: station.clone(), cursor: cursor.clone() };
        let job = api::start_radio_job(id.clone(), session, request, choice, attempt, cx);
        cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(async move { job() }).await;
            if let Err((_, Some(delay))) = &result {
                cx.background_executor().timer(*delay).await;
            }
            let _ = this.update(cx, |this, cx| {
                if this.source.generation != generation
                    || !this.source.active
                    || api::selected_source(cx).as_ref() != Some(&id)
                    || api::active_session(&id, cx) != Some(session)
                {
                    return;
                }
                this.source.resolving = false;
                this.center.update(cx, |_, cx| cx.notify());
                if this.source.playback_superseded() {
                    return;
                }
                match result {
                    Ok(track) => {
                        let Some(choice) = this.source.playback.take() else { return };
                        choice.accepted();
                        player::with(cx, |p, _| {
                            p.source_request(PlayerRequest::SourceTracks(
                                id.0,
                                Some(name),
                                vec![honeyamp_core::store::PlaylistTrack::Stream(track)],
                                0,
                                None,
                            ))
                        });
                    }
                    Err((_, Some(_))) => this.station_attempt(session, station, cursor, name, attempt + 1, cx),
                    Err((e, None)) => {
                        this.retry_error(e, Retry::Station(generation, session, station, cursor, name), cx)
                    }
                }
            });
        })
        .detach();
    }

    pub(crate) fn selected_source_item(&self, source: &api::SourceId, cx: &App) -> Option<Item> {
        let s = &self.source;
        if !s.active || s.blocks_input() || s.selected.as_ref() != Some(source) {
            return None;
        }
        s.action_item(cx).cloned()
    }

    pub(crate) fn expire_source_page(&mut self, source: &api::SourceId) {
        if let Some(saved) = self.source.saved.get_mut(&source.0)
            && saved.digest == source.1
            && saved.current.as_ref().is_some_and(|l| matches!(l.request, Request::Browse { .. }))
        {
            saved.reload_on_return();
        }
    }

    pub(crate) fn refresh_source_collections(&mut self, source: &api::SourceId, tabs: &[&str], cx: &mut Context<Self>) {
        self.source.invalidate_tabs(source, tabs);
        if self.source.selected.as_ref() == Some(source) {
            self.reload_changed_tab(cx);
        }
    }

    pub(super) fn service_playlist_changed(&mut self, source: &api::SourceId, playlist: &str, cx: &mut Context<Self>) {
        self.source.invalidate_playlist(source, playlist);
        if self.source.selected.as_ref() == Some(source) {
            if self.source.active && !self.source.playlist_needs_refresh() {
                self.refresh_filter_scan(cx);
            }
            if let Some((req, action)) = self.source.retired_read() {
                self.fetch_source_request(req, action, cx);
                return;
            }
            self.reload_changed_tab(cx);
        }
    }

    // Leave navigation, playback, forms and filters alone. For a late reply on a
    // visible collection, reuse the normal refresh path to retain the selected row.
    fn reload_changed_tab(&mut self, cx: &mut Context<Self>) {
        let s = &mut self.source;
        if !s.can_refresh() {
            return;
        }
        // An offline detail and its parent list share the same invalidation.
        // Each page needs one fresh read, including when returning from a filter.
        let offline = s.current.as_ref().is_some_and(|loc| s.stale_offline_page(&loc.request, loc.native.revision));
        if offline || s.playlist_needs_refresh() {
            let refilter = s.saved_filter(cx);
            if refilter.is_some() {
                s.current = s.history.pop();
            }
            let Some(loc) = &mut s.current else { return };
            let mut pos = position::Position::capture(loc, cx);
            pos.refilter = refilter;
            if let Request::Browse { tab, .. } = &loc.request {
                pos.tab = tab.clone();
            }
            // After a playlist edit keep the physical row. A cache change can
            // move an available track, so follow its ID and nearest occurrence.
            if !offline && matches!(loc.request, Request::Detail { .. }) && loc.native.grid.is_none() {
                pos.focus = None;
            }
            let request = loc.request.clone();
            s.position = Some(pos);
            s.reloading = true;
            self.fetch_source(request, cx);
            return;
        }
        if s.tab_changed_at.is_none() || !s.history.is_empty() {
            return;
        }
        let Some(loc) = s.current.as_ref() else { return };
        let Request::Browse { tab, cursor: None } = &loc.request else { return };
        if loc.page.form.is_some() || loc.native.filter.is_some() || loc.native.panel.is_some() {
            return;
        }
        let request = loc.request.clone();
        s.position = Some(position::Position { tab: tab.clone(), ..position::Position::capture(loc, cx) });
        s.reloading = true;
        self.fetch_source(request, cx);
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
        // A membership change can add or remove a row on any collection tab.
        self.source.recent.clear();
        if kind == Kind::Track {
            self.source.listened.update(source, id, state);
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

    fn source_menu(
        &mut self,
        index: usize,
        position: impl Into<MenuAnchor>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let position = position.into();
        use crate::dispatch::{Action, Origin};
        use honeyamp_ui::context_menu::ContextMenu;
        let Some(source) = self.source.selected.clone() else { return };
        if self.source.blocks_input() {
            return;
        }
        let Some(loc) = self.source.current.as_mut() else { return };
        if index >= loc.page.items.len() {
            return;
        }
        loc.cursor = index;
        loc.focus_navigation(None, cx);
        loc.native.set_section(index, cx);
        let Some(loc) = self.source.current.as_ref() else { return };
        let Some(item) = loc.focused_item(cx) else { return };
        let context = if loc.track_context(cx) {
            honeyamp_core::keymap::Context::Album
        } else {
            honeyamp_core::keymap::Context::Grid
        };
        let playlists = Self::service_playlist_menu(self.source.playlist_target(cx), context, cx);
        let plugin_actions: Vec<_> = api::item_actions(&source, cx)
            .into_iter()
            .filter(|(action, _)| match action.as_str() {
                "like" | "unlike" => likes::action(item) == Some(action.as_str()),
                _ => item.allows_action(action),
            })
            .map(|(action, label)| {
                let label = loc.page.action_labels.get(&action).cloned().unwrap_or(label);
                let command = Command::Plugin { id: source.0.clone(), action };
                super::mouse::menu_action(
                    &label,
                    context,
                    Some(if matches!(&command, Command::Plugin {action, ..} if matches!(action.as_str(), "like" | "unlike")) {Command::Like} else {command.clone()}),
                    Action::Command(command),
                    Origin::Window,
                    cx,
                )
            })
            .collect();
        let mut items = Vec::new();
        let action = |label, command: Command| {
            let hint = if command == Command::Open && item.kind == Kind::Track {
                Command::OpenFolder
            } else {
                command.clone()
            };
            super::mouse::menu_action(tr(label), context, Some(hint), Action::Command(command), Origin::Window, cx)
        };
        let playback = api::service_playback(&source, cx);
        if item.open {
            items.push(action("ui-open", Command::Open));
            if (item.kind == Kind::Album
                || item.kind == Kind::Playlist && (loc.native.grid.is_some() || self.source.showing_offline()))
                && playback.supports(item, &Command::PlayAlbum)
            {
                let play = if loc.track_context(cx) { Command::PlayAlbum } else { Command::PlaySelection };
                items.push(action(if item.kind == Kind::Album { "app-play-album" } else { "app-play" }, play));
            }
        }
        if item.kind == Kind::Artist && playback.supports(item, &Command::PlaySelection) {
            items.push(action("app-play-artist", Command::PlaySelection));
        } else if item.play && (item.kind == Kind::Station || playback.supports(item, &Command::Activate)) {
            // Enter opens a track tile's details. The grid's play command works even
            // when the tile can also open, and has its own keyboard/controller hint.
            let play = if item.kind == Kind::Track && context == honeyamp_core::keymap::Context::Grid {
                if crate::controller::active(cx) { Command::PlaySelection } else { Command::PlayAlbum }
            } else {
                Command::Activate
            };
            items.push(action("app-play", play));
        }
        if item.kind == Kind::Track || loc.native.grid.is_some() && matches!(item.kind, Kind::Album | Kind::Playlist) {
            if playback.supports(item, &Command::PlayNext) {
                items.push(action("app-play-next", Command::PlayNext));
            }
            if playback.supports(item, &Command::QueueAdd) {
                items.push(action("app-enqueue", Command::QueueAdd));
            }
        }
        if !self.source.showing_offline()
            && let Some(station) = api::TrackStation::for_item(&source, item, cx)
        {
            items.push(super::mouse::station_menu_item(station, Some(context), cx));
        }
        items.extend(playlists);
        if item.kind != Kind::Album && shortcuts::related(item, Facet::Album).is_some() {
            items.push(action("app-show-album", Command::GotoCursor(Facet::Album)));
        }
        if item.kind != Kind::Artist && shortcuts::related(item, Facet::Artist).is_some() {
            items.push(action("app-show-artist", Command::GotoCursor(Facet::Artist)));
        }
        if !self.source.showing_offline() {
            items.extend(plugin_actions);
            items.extend(shortcuts::export_menu(&source, item, cx));
        }
        let offline = self.offline_menu(item, loc.offline_hint(false, cx), cx);
        let tracks_offline = !offline.is_empty() || self.source.showing_offline();
        items.extend(offline);
        let section = loc.scroll_index();
        if loc.section_link(section).is_some() {
            let owner = cx.weak_entity();
            let hint = show_all_hint(context, cx).map(SharedString::from);
            items.push(honeyamp_ui::context_menu::MenuItem::new(tr("platform-show-all"), hint, move |w, cx| {
                let _ = owner.update(cx, |m, cx| m.show_section(section, w, cx));
            }));
        }
        if let Some(view) = self.track_view_item(position, cx) {
            if !items.is_empty() {
                items.push(honeyamp_ui::context_menu::MenuItem::separator());
            }
            items.push(view);
        }
        if items.is_empty() {
            return;
        }
        self.focus_grid(window, cx);
        let menu = ContextMenu::new(position, items);
        if tracks_offline {
            self.source.offline.menu = menu.handle();
        }
        menu.present(&mut self.context_menu, cx);
        self.center.update(cx, |_, cx| cx.notify());
        cx.notify();
    }

    pub(super) fn show_active_section(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.source.preview.is_none()
            && let Some(loc) = &self.source.current
            && loc.native.navigation.is_none()
        {
            self.show_section(loc.scroll_index(), window, cx);
        }
    }

    pub(super) fn reveal_source_cursor(&self, cx: &mut Context<Self>) -> bool {
        let revealed = self.source.current.as_ref().is_some_and(|loc| loc.reveal_hidden(cx));
        if revealed {
            self.center.update(cx, |_, cx| cx.notify());
        }
        revealed
    }

    pub(super) fn source_command(&mut self, cmd: &Command, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let cmd = source_binding(cmd);
        if matches!(cmd, Command::SearchNext | Command::SearchPrevious) {
            self.step_source_match(*cmd == Command::SearchNext, cx);
            return true;
        }
        if matches!(cmd, Command::LyricsFetch(_)) {
            return true;
        }
        // A preview has no actionable IDs. Never dispatch to the page underneath.
        if self.source.preview.is_some() || self.source.waiting_for_destination() {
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
                        | Command::TagNotes
                        | Command::Like
                        | Command::TrackWave
                        | Command::RevealCursor
                        | Command::SelectionOrder
                );
        }
        if (super::grid_cursor_action(cmd)
            || matches!(cmd, Command::Like | Command::TrackWave | Command::GotoCursor(_)))
            && self.reveal_source_cursor(cx)
        {
            honeyamp_ui::keyboard_cursor::show(window, cx);
            return true;
        }
        if matches!(cmd, Command::KeepOffline | Command::KeepListOffline) {
            self.keep_offline(*cmd == Command::KeepListOffline, cx);
            return true;
        }
        if self.offline_command(cmd, window, cx) {
            return true;
        }
        if matches!(cmd, Command::Download | Command::CopyFile) {
            let Some((source, item)) = self.source.export_target(cx) else { return true };
            if let Some(items) = shortcuts::export_shortcut(source, item, *cmd == Command::Download, window, cx) {
                let position = self.source.current.as_ref().unwrap().menu_anchor(cx);
                self.choose_download_folder(position, items, cx);
            }
            return true;
        }
        if matches!(cmd, Command::CopyOriginal) {
            return true;
        }
        if matches!(cmd, Command::LikePlaying | Command::TrackWave | Command::CopySelection) {
            return false;
        }
        if matches!(cmd, Command::Like) {
            // Preserve header focus until the command has picked its subject.
            return false;
        }
        if *cmd == Command::AddToPlaylist {
            if let Some(track) = self.source.playlist_target(cx).filter(api::ServiceTrack::can_add) {
                self.open_service_playlist_picker(track, None, window, cx);
            }
            return true;
        }
        if matches!(cmd, Command::PlayAlbum | Command::QueueAdd | Command::PlayNext)
            && !self.source_shortcut_allowed(honeyamp_core::keymap::Context::Grid, cmd, cx)
        {
            return true;
        }
        if matches!(cmd, Command::Open | Command::Activate)
            && self.source.matches().is_some_and(filter::Matches::retry_on_activate)
        {
            self.retry_filter(cx);
            return true;
        }
        if matches!(cmd, Command::Open | Command::Activate)
            && self.source.needs_first_page()
            && self.source.retry.is_some()
        {
            self.retry_source(cx);
            return true;
        }
        // Use the same featured tracks as artist results in global search.
        // Leave the grid or list open while the profile loads.
        if *cmd == Command::PlayAlbum
            && let Some(loc) = &self.source.current
            && loc.native.navigation.is_none()
            && let Some(item) = loc.focused_item(cx).filter(|i| i.kind == Kind::Artist && i.open)
            && let Some(source) = self.source.selected.clone()
        {
            let artist = item.clone();
            self.source.cancel_requests();
            api::play_service_hit(source, artist, None, cx);
            return true;
        }
        if self.form_command(cmd, window, cx)
            || self.navigation_command(cmd, window, cx)
            || self.native_command(cmd, window, cx)
        {
            return true;
        }
        if let Some(loc) = &mut self.source.current
            && let Some(index) = loc.step_track(cmd)
        {
            loc.select_item(index, cx);
            loc.reveal_selection(cx);
            self.schedule_save(cx);
            self.center.update(cx, |_, cx| cx.notify());
            return true;
        }
        match cmd {
            Command::ContextMenu => {
                if let Some(loc) = &self.source.current {
                    self.source_menu(loc.cursor, loc.menu_anchor(cx), window, cx);
                }
            }
            Command::Back | Command::Close => self.source_back(window, cx),
            Command::PlayNext | Command::QueueAdd => {
                if !self.source.blocks_input()
                    && let Some(item) = self.source.current.as_ref().and_then(Location::page_track)
                {
                    self.fetch_source_at(Request::Resolve { id: item.id.clone() }, Some(cmd.clone()), cx);
                }
            }
            Command::PlayAlbum => {
                if let Some(loc) = &self.source.current
                    && let Some(item) = loc.page.items.get(loc.cursor)
                {
                    if item.kind == Kind::Track && item.play {
                        self.source_pick(loc.cursor, window, cx);
                    } else if item.kind == Kind::Album && item.open {
                        if self.source.playback_options(cx).external {
                            if let Some(source) = &self.source.selected {
                                api::external_item(source, item, None, cx);
                            }
                        } else {
                            self.fetch_source_at(
                                Request::Detail { id: item.id.clone(), cursor: None },
                                Some(cmd.clone()),
                                cx,
                            );
                        }
                    }
                }
            }
            Command::Open | Command::Activate => {
                if let Some(loc) = &self.source.current {
                    if !matches!(cmd, Command::Activate)
                        && let Some(item) = loc.page.items.get(loc.cursor).filter(|i| i.open)
                    {
                        if !self.source.blocks_input() {
                            self.fetch_source(Request::Detail { id: item.id.clone(), cursor: None }, cx);
                        }
                    } else {
                        self.source_pick(loc.cursor, window, cx);
                    }
                }
            }
            // Horizontal moves stop at the edge, including in single-column lists.
            Command::Move(Direction::Left | Direction::Right) => {}
            Command::GotoCursor(facet) => {
                let id = self
                    .source
                    .current
                    .as_ref()
                    .and_then(|l| l.focused_item(cx))
                    .and_then(|item| shortcuts::related(item, *facet))
                    .map(str::to_owned);
                if let Some(id) = id {
                    self.fetch_source(Request::Detail { id, cursor: None }, cx);
                }
            }
            Command::RevealCursor => {
                if let Some(loc) = &self.source.current {
                    loc.reveal_selection(cx);
                    self.center.update(cx, |_, cx| cx.notify());
                }
            }
            Command::TagNotes | Command::SelectionOrder => {}
            _ => return super::grid_cursor_action(cmd),
        }
        true
    }
}

fn source_binding(cmd: &Command) -> &Command {
    match cmd {
        Command::PlaySelection => &Command::PlayAlbum,
        _ => cmd,
    }
}

fn show_all_hint(context: honeyamp_core::keymap::Context, cx: &App) -> Option<&'static str> {
    use honeyamp_core::keys::{Key, KeyStroke};
    let key = KeyStroke::plain(Key::Char('A'));
    app::state(cx).config.keymap.allows_fallback(context, key).then_some("A")
}

fn previous_tab(current: usize, n: usize, steps: u32) -> usize {
    (current + n - steps as usize % n) % n
}

fn view_tab(d: &Descriptor, current: usize, command: &Command, steps: u32) -> Option<usize> {
    let n = d.tabs.len();
    match command {
        Command::NextView if n > 0 => Some((current + 1) % n),
        Command::PreviousView if n > 0 => Some(previous_tab(current, n, steps)),
        Command::View(name) if !shortcuts::history_view(name) => match name.parse::<usize>() {
            Ok(number) => number.checked_sub(1).filter(|&i| i < n),
            Err(_) => shortcuts::tab(d, name),
        },
        _ => None,
    }
}

fn tab_names(d: &Descriptor) -> Vec<SharedString> {
    d.tabs.iter().map(|t| SharedString::from(t.title.clone())).collect()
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
    let source = &owner.read(cx).source;
    let playlists = source.current.is_some() && source.retry.is_none() && source.needs_first_page();
    let content = if (source.waiting_for_destination() && !source.playlist_preview())
        || (source.in_flight.is_some() && source.needs_first_page())
        || (source.offline_retry() && source.offline.busy())
        || playlists
    {
        owner.update(cx, |main, cx| {
            if playlists && main.source.in_flight.is_none() {
                main.prepare_source(cx);
            }
            // Keep one progress ring through all requests for the first page.
            // A fast reply can finish before the ring becomes visible.
            let clock = Clock::global(cx);
            main.source.page_loading.set(Some(()), clock, clock.now());
        });
        div().size_full().into_any_element()
    } else {
        render_page(owner.clone(), window, cx)
    };
    let frame = Frame::begin(window, cx);
    let source = &owner.read(cx).source;
    let preview = source.preview.is_some();
    let spinner = source.page_loading.indicator((), frame.now, window, cx);
    if !preview && spinner.is_none() {
        return content;
    }
    let p = frame.palette;
    div()
        .relative()
        .size_full()
        .child(content)
        .when(preview, |root| root.child(div().absolute().inset_0().occlude()))
        .children(
            spinner.map(|i| {
                div().absolute().inset_0().flex().justify_center().items_center().child(i.ring(24., p.accent))
            }),
        )
        .into_any_element()
}

const ARTIST_HEIGHT: f32 = 128.;
const SECTION_HEADER: f32 = 40.;

fn row_outline(color: Rgba) -> cursor::Shape {
    let mut shape = cursor::Shape::ring(Default::default(), 8., 1., color.a, 0.);
    shape.border_color = color;
    shape.fill_alpha = 0.08;
    shape
}

fn row_bounds(viewport: Bounds<Pixels>, column: f32, columns: usize, top: f32, height: f32) -> Bounds<Pixels> {
    let width = viewport.size.width / columns as f32;
    Bounds::new(point(viewport.left() + width * column, viewport.top() + px(top)), size(width, px(height)))
}

fn render_page(owner: Entity<MainWindow>, window: &mut Window, cx: &mut Context<CenterView>) -> AnyElement {
    let frame = Frame::begin(window, cx);
    let p = frame.palette;
    owner.update(cx, |main, cx| {
        main.source.arrange_tracks(main.shell.read(cx).center_width(), Clock::global(cx), frame.now);
        if let Some(loc) = main.source.preview.as_ref().or(main.source.current.as_ref()) {
            loc.advance_scroll(frame.now, window, cx);
        }
        main.prepare_source(cx);
        let mut root = div().size_full().flex().flex_col().text_color(p.text);
        if main.source.searchable_list() {
            root = root.children(filter::scope_bar(&owner, main, &frame, window, cx));
        }
        let s = &mut main.source;
        if s.needs_first_page() && s.retry.is_some() {
            let fade = window.use_keyed_state("source-retry", cx, |_, cx| {
                Clock::global(cx).tween_at(frame.now, 0.65, 1.0, Motion::FADE)
            });
            let fade = fade.read(cx);
            if !fade.done(frame.now) {
                honeyamp_ui::debug::animate(window, cx, "source retry");
            }
            root = root.opacity(fade.value(frame.now));
            let retry = owner.clone();
            let button = honeyamp_ui::controls::Button::new("source-empty-retry", s.retry_label(cx))
                .shortcut(s.offline_retry().then(|| "F5".into()))
                .on_click(move |_, _, cx| retry.update(cx, |m, cx| m.retry_source(cx)));
            let (title, hint) = match (s.failure, &s.descriptor) {
                _ if s.offline_retry() => (tr("offline-unavailable").into(), None),
                (PageFailure::SignIn, Some(d)) => (SharedString::from(d.name.clone()), None),
                (PageFailure::TooLarge, descriptor) => (
                    tr("source-page-too-large").into(),
                    descriptor.as_ref().is_some_and(|d| d.search).then(|| tr("source-page-search")),
                ),
                _ => (tr("source-load-error").into(), None),
            };
            return root
                .child(super::views::empty_message(&frame, title, hint, Some(button)).flex_1())
                .into_any_element();
        }
        if let Some(loc) = s.preview.as_ref().or(s.current.as_ref()) {
            let composition = loc.page.components.as_ref();
            let reveal = loc
                .native
                .reveal
                .filter(|fade| !fade.done(frame.now) && (composition.is_none() || !Clock::global(cx).reduce_motion()))
                .map(|fade| fade.value(frame.now));
            if let Some(amount) = reveal {
                honeyamp_ui::debug::animate(window, cx, "source page");
                if composition.is_none() {
                    root = root.opacity(amount);
                }
            }
            let notice = composition.and_then(page::Composition::notice);
            let mut page_header = s.page_header(cx);
            root = root.children(navigation::header(&owner, loc, &mut page_header, &frame, false, window, cx));
            let mut introduction = None;
            if let Some(heading) = &loc.page.heading {
                let style = composition.and_then(page::Composition::heading);
                let scale = components::scale(style.unwrap_or_default().size);
                let artist = loc.page.subject.as_deref().is_some_and(|item| item.kind == Kind::Artist);
                let track = loc.page.subject.as_deref().filter(|item| item.kind == Kind::Track);
                let side = if artist || track.is_some() {
                    ((f32::from(window.viewport_size().height) * 0.18).clamp(112., 144.) * scale).min(160.)
                } else {
                    72. * scale
                };
                let mut profile = div().flex().items_center().gap_4().pt_3().pb_3().px_3();
                let saved = match &loc.request {
                    Request::Detail { id, .. } if offline::local(&loc.request) => Some(id),
                    _ => None,
                };
                if artist || heading.artwork.is_some() || saved.is_some_and(|id| s.offline.images.has(id)) {
                    let radius = if artist { side / 2. } else { 12. };
                    let mut tile =
                        div().size(px(side)).flex_none().rounded(px(radius)).bg(p.white(0.06)).overflow_hidden();
                    if let Some((image, opacity)) = heading
                        .artwork
                        .as_ref()
                        .and_then(|url| s.artwork.image(url, window, cx))
                        .or_else(|| saved.and_then(|id| s.offline.images.image(id, window, cx)))
                    {
                        tile = tile.child(img(image).size_full().rounded(px(radius)).opacity(opacity));
                    } else if artist {
                        tile = tile
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(side * 0.4))
                            .font_family(frame.display_font.clone())
                            .child(heading.title.chars().take(1).collect::<String>());
                    }
                    profile = profile.child(tile);
                }
                let menu = owner.clone();
                let mut actions = navigation::header(&owner, loc, &mut page_header, &frame, true, window, cx);
                let profile = profile
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                rated_title(
                                    div()
                                        .truncate()
                                        .font_family(frame.display_font.clone())
                                        .font_weight(FontWeight::BOLD)
                                        .text_size(px(text::HEADING.size * scale))
                                        .line_height(px(text::HEADING.line * scale))
                                        .when_some(style.and_then(components::accent), |title, color| {
                                            title.text_color(color)
                                        })
                                        .child(track.map_or(&heading.title, |item| &item.title).clone()),
                                    track.is_some_and(|item| item.explicit),
                                    p.text_2,
                                )
                                .mb_1(),
                            )
                            .children(navigation::subtitle(&owner, loc, &page_header, &frame))
                            .when(artist || track.is_some(), |column| {
                                column.children(actions.take().map(|bar| bar.pt_2()))
                            }),
                    )
                    .when_some(components::opacity(style, reveal), |profile, amount| profile.opacity(amount))
                    .on_mouse_down(MouseButton::Right, move |event, _, cx| {
                        menu.update(cx, |main, cx| main.subject_menu(event.position, cx));
                    });
                if loc.scrolling_intro() {
                    introduction = Some(div().child(profile).children(actions.take()));
                } else if artist && loc.page.sections.first().is_some_and(|section| section.layout == Layout::Rows) {
                    introduction = Some(profile);
                } else {
                    root = root.child(profile);
                }
                root = root.children(actions);
            }
            if let Some((page::State::Partial, message)) = notice {
                let line = div().px_3().py_2().truncate().text_color(p.text_2).child(message.to_owned());
                introduction = Some(introduction.unwrap_or_else(div).child(line));
            }
            if let (Some(form), Some(inputs)) = (&loc.page.form, &loc.native.form) {
                return root
                    .child(inputs.render(owner.clone(), form, loc.cursor, &frame, window, cx))
                    .into_any_element();
            }
            use native::FocusTarget;
            let now = frame.now;
            let plain = loc.page.sections.is_empty();
            let header = loc.native.navigation.is_some();
            let target = if let Some(i) = loc.native.navigation {
                FocusTarget::Header(i)
            } else if loc.native.grid.is_some() {
                FocusTarget::Grid(if plain { 0 } else { loc.scroll_index() })
            } else if plain {
                FocusTarget::List
            } else {
                FocusTarget::Rows { section: loc.scroll_index(), height: loc.row_height(loc.cursor) }
            };
            let previous = loc.native.focus_target.replace(Some(target));
            if previous != Some(target) {
                loc.native.row_ring.set(None);
            }
            let row_shift = if matches!(target, FocusTarget::List | FocusTarget::Rows { .. }) {
                // Pointer selection can change rows without requesting a scroll.
                let mut ring = loc.row_spring(Clock::global(cx), now, Spring::RING);
                if ring.settle(now) {
                    honeyamp_ui::debug::animate(window, cx, "source row");
                }
                loc.native.row_ring.set(Some(ring));
                ring.value(now) - ring.target()
            } else {
                0.
            };
            let offset = loc.native.scroll.offset().y;
            let prior_offset = loc.native.outline_offset.replace(offset);
            if let Some(motion) = previous.and_then(|old| old.motion(target)) {
                let from = loc.native.outline.get();
                let scroll_start =
                    (!header && !matches!(previous, Some(FocusTarget::Header(_)))).then_some(prior_offset);
                loc.native
                    .transition
                    .set(from.map(|shape| (shape, scroll_start, Clock::global(cx).tween_at(now, 0., 1., motion))));
            }
            let transition = loc.native.transition.get().filter(|(_, _, tween)| !tween.done(now));
            if transition.is_some() {
                honeyamp_ui::debug::animate(window, cx, "source cursor");
            }
            let destination = cursor::Mark::default();
            let row_mark = destination.clone();
            let mark = loc.native.header_mark.clone();
            mark.set(None);
            let outline = loc.native.outline.clone();
            let active = loc.native.grid.clone();
            let scroll = loc.native.scroll.clone();
            let list_height =
                ((plain || composition.is_some()) && active.is_none()).then(|| scroll.bounds().size.height);
            let count = loc.page.items.len();
            let columns = loc.columns();
            let fraction = 1. / columns as f32;
            let inset = if columns > 1 { 4. } else { 0. };
            let cell =
                (target == FocusTarget::List && count > 0 && !(count == 1 && loc.page.items[0].kind == Kind::Station))
                    .then(|| {
                        let top = loc.row(loc.cursor) as f32 * artwork::ROW_HEIGHT + row_shift;
                        let column = if columns == 1 {
                            0.
                        } else {
                            let key = loc.native.revision.wrapping_mul(3).wrapping_add(columns as u64);
                            let selected = (loc.cursor % columns) as f32;
                            super::playlists::glide(("source-ring-x", key).into(), selected * 1000., window, cx) / 1000.
                        };
                        (column, top)
                    });
            let row_style = row_outline(p.text_2);
            // The cursor crosses the list clip on its way to the header.
            let overlay = canvas(
                |_, _, _| (),
                move |_, _, window, cx| {
                    // Refresh the row window once layout has measured it. When
                    // motion is reduced, a cache hit may be the last frame.
                    if list_height.is_some_and(|height| height != scroll.bounds().size.height) {
                        honeyamp_ui::debug::animate(window, cx, "source layout");
                    }
                    let end = if header {
                        mark.get().map(|shape| shape.at(shape.bounds.dilate(px(4.))))
                    } else if let Some((column, top)) = cell {
                        // Combine offsets before snapping to pixels. Rounding them
                        // separately shakes a stationary outline by one pixel.
                        let y = top + f32::from(scroll.offset().y);
                        let mut bounds = row_bounds(scroll.bounds(), column, columns, y, artwork::ROW_HEIGHT);
                        bounds.origin.x += px(inset);
                        bounds.size.width -= px(inset * 2.);
                        let scale = window.scale_factor();
                        bounds.origin.y = (bounds.origin.y * scale).round() / scale;
                        Some(row_style.at(bounds))
                    } else {
                        active.as_ref().and_then(|g| g.read(cx).cursor_shape()).or(row_mark.get())
                    };
                    let Some(mut end) = end else {
                        outline.set(None);
                        return;
                    };
                    if matches!(target, FocusTarget::Rows { .. }) {
                        end.bounds.origin.y += px(row_shift);
                    }
                    let shape = transition.map_or(end, |(mut from, start, motion)| {
                        if let Some(start) = start {
                            from.bounds.origin.y += offset - start;
                        }
                        from.towards(&end, motion.value(now))
                    });
                    outline.set(Some(shape));
                    if !honeyamp_ui::keyboard_cursor::visible(window, cx) {
                        return;
                    }
                    if header || transition.is_some_and(|(_, start, _)| start.is_none()) {
                        shape.paint(window);
                    } else if active.is_none() || !plain && transition.is_some() {
                        let mut clip = window.content_mask();
                        clip.bounds.origin.y = scroll.bounds().top();
                        clip.bounds.size.height = scroll.bounds().size.height;
                        window.with_content_mask(Some(clip), |window| shape.paint(window));
                    }
                },
            )
            .absolute()
            .inset_0();
            root = root.relative();
            if plain && let Some(grid) = &loc.native.grid {
                grid.update(cx, |g, cx| g.set_page_morph(transition.is_some(), cx));
                return root
                    .child(div().flex_1().min_h_0().child(grid.clone().cached(StyleRefinement::default().size_full())))
                    .child(overlay)
                    .into_any_element();
            }
            let body = div().relative().flex_1().min_h_0();
            let mut list = body.id("source-items").overflow_y_scroll().track_scroll(&loc.native.scroll);
            let local = offline::local(&loc.request);
            let artwork = local || loc.page.items.iter().any(|item| item.artwork.is_some() || item.kind == Kind::Track);
            let ranked = loc.page.items.iter().any(|item| item.rank.is_some());
            if count == 0 {
                let message = match notice {
                    Some((page::State::Empty, text)) => SharedString::from(text.to_owned()),
                    _ if s.scanning() => tr("ui-searching").into(),
                    _ => s.empty_label(loc).into(),
                };
                return root
                    .child(super::views::empty_message(&frame, message, None, None).flex_1())
                    .child(overlay)
                    .into_any_element();
            }
            use honeyamp_core::keymap::Context::{Album, Grid};
            let context = if loc.track_context(cx) { Album } else { Grid };
            let show_all = show_all_hint(context, cx).filter(|_| loc.native.navigation.is_none());
            let playback = s.playback_options(cx);
            let base_metrics = main.grid.read(cx).metrics();
            let wheel = owner.clone();
            let revision = loc.native.revision;
            let wheel = move |event: &ScrollEvent, _: &mut Window, cx: &mut App| {
                let Some(loc) = wheel.read(cx).source.current.as_ref() else { return };
                if loc.native.revision != revision {
                    return;
                }
                loc.native.reveal_after_layout.set(false);
                loc.native.restore_offset.set(None);
                // Precise trackpad deltas already include momentum from the OS.
                let ScrollDelta::Lines(lines) = event.delta else { return };
                if lines.y == 0. {
                    return;
                }
                let handle = &loc.native.scroll;
                let y = handle.offset().y;
                let from = -f32::from(y);
                let mut spring = loc.native.scroll_spring();
                if (spring.target() - from) * lines.y > 0. {
                    spring.snap(from);
                }
                let to = (spring.target() - lines.y * 40.).clamp(0., f32::from(handle.max_offset().y).max(0.));
                Clock::global(cx).spring_to(&mut spring, to, Spring::SCROLL);
                loc.native.glide.set(Some((ScrollMotion::Spring(spring), y)));
                let center = wheel.read(cx).center.clone();
                center.update(cx, |_, cx| cx.notify());
                cx.stop_propagation();
            };
            let appended = loc.native.appended.filter(|(_, fade)| !fade.done(frame.now));
            let recent = loc
                .native
                .recent
                .as_ref()
                .and_then(|reveal| reveal.amount(Clock::global(cx), frame.now).map(|amount| (reveal, amount)));
            if appended.is_some() || recent.is_some() {
                honeyamp_ui::debug::animate(window, cx, "source rows");
            }
            let subject_row = loc.subject_row();
            // A page can open while its track is already playing.
            s.marker = playing::Marker::current(s, cx);
            let playing_row = s.playing_rows(loc);
            let controller = crate::controller::active(cx);
            let mut row_at = |i: usize, accent: Option<Rgba>| {
                let item = loc.page.items.get(i);
                let featured = loc.featured_artist(i);
                let height = loc.row_height(i);
                if let Some(station) = item.filter(|item| item.kind == Kind::Station)
                    && (!loc.page.sections.is_empty() || count == 1)
                {
                    return station::card(&owner, s, (station, i), (height, accent), &frame, window, cx)
                        .when(!plain && !header && loc.cursor == i, |row| {
                            row.child(cursor::marker(
                                &destination,
                                cursor::Shape::ring(Default::default(), station::RADIUS, 2., 1., 0.),
                            ))
                        })
                        .into_any_element();
                }
                let accent = accent.unwrap_or(p.accent);
                let thumbnail = if featured { 112. } else { height - 12. };
                let pick = owner.clone();
                let menu = owner.clone();
                let row_key = loc.row_key(i);
                let still_visible = move |s: &Browser| s.accepts_row(i, row_key);
                let (surface, hover) = hover_surface(("source-row", i), window, cx, |_, _, _| {});
                let selected = loc.native.navigation.is_none()
                    && loc.cursor == i
                    && honeyamp_ui::keyboard_cursor::visible(window, cx);
                let playing = playing_row(i);
                let fill = match playing {
                    Some(true) => 0.17,
                    Some(false) => 0.11,
                    None => 0.,
                };
                let mut row = surface
                    .when_some(appended.filter(|(first, _)| i >= *first), |row, (_, fade)| {
                        row.opacity(fade.value(frame.now))
                    })
                    .when_some(recent.filter(|(reveal, _)| reveal.includes(i)), |row, (_, amount)| row.opacity(amount))
                    .bg(p.white(fill + 0.06 * hover))
                    .active(|style| style.opacity(0.8))
                    .on_mouse_down(MouseButton::Right, move |event, window, cx| {
                        menu.update(cx, |main, cx| {
                            if still_visible(&main.source) {
                                main.source_menu(i, event.position, window, cx);
                            }
                        });
                    })
                    .flex()
                    .items_center()
                    .gap_3()
                    .h(px(height))
                    .px_3()
                    .when(columns > 1, |row| row.gap_2().px_2().w_full())
                    .rounded_lg()
                    .cursor_pointer();
                if let Some(item) = item {
                    let playable =
                        item.play && (item.kind == Kind::Station || playback.supports(item, &Command::Activate));
                    let loading = if s.preview.is_none() {
                        s.loading.indicator((AlbumKey(i as u64), None), frame.now, window, cx)
                    } else {
                        None
                    };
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
                    } else if featured || artwork {
                        let mut tile = div()
                            .flex_none()
                            .size(px(thumbnail))
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(p.white(0.06))
                            .rounded_md()
                            .when(featured, |tile| tile.rounded_full())
                            .overflow_hidden();
                        let image = if local {
                            s.offline.images.image(&item.id, window, cx)
                        } else {
                            item.artwork.as_ref().and_then(|u| s.artwork.image(u, window, cx))
                        };
                        if let Some((image, opacity)) = image {
                            tile = tile.child(
                                img(image)
                                    .size_full()
                                    .opacity(opacity)
                                    .rounded_md()
                                    .when(featured, |img| img.rounded_full()),
                            );
                        } else {
                            tile = tile.child(glyph(item, p.text_2));
                        }
                        if !playable {
                            tile = tile.relative().children(loading.map(|i| i.cover(thumbnail)));
                        }
                        row = row.child(tile);
                    }
                    let unavailable = item.kind == Kind::Track && !item.play && local;
                    let collection = local && matches!(item.kind, Kind::Album | Kind::Playlist);
                    let title = div()
                        .truncate()
                        .when(playing.is_some() || collection, |title| title.font_weight(FontWeight::SEMIBOLD))
                        .when(unavailable, |title| title.text_color(p.text_2))
                        .when(subject_row == Some(i), |title| title.text_color(accent));
                    let title = title.when(featured, |title| {
                        title
                            .font_family(frame.display_font.clone())
                            .font_weight(FontWeight::BOLD)
                            .text_size(px(text::HEADING.size))
                            .line_height(px(text::HEADING.line))
                    });
                    let title = rated_title(title.child(item.title.clone()), item.explicit, p.text_2);
                    let title = if collection {
                        let label = if item.kind == Kind::Album { "app-album" } else { "queue-playlist" };
                        div()
                            .flex()
                            .gap_2()
                            .items_center()
                            .child(
                                div()
                                    .flex_none()
                                    .rounded(px(4.))
                                    .px_1()
                                    .bg(p.white(0.11))
                                    .text_size(px(10.))
                                    .line_height(px(14.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(accent)
                                    .child(tr(label)),
                            )
                            .child(title)
                            .into_any_element()
                    } else {
                        title.into_any_element()
                    };
                    let mut labels = div().flex_1().min_w_0().child(title);
                    if let Some(sub) = &item.subtitle
                        && !loc.page.heading.as_ref().is_some_and(|heading| &heading.title == sub)
                    {
                        labels = labels.child(
                            div().truncate().text_size(px(text::SMALL.size)).text_color(p.text_2).child(sub.clone()),
                        );
                    }
                    row = row.child(labels);
                    if let Some(liked) = likes::heart(item) {
                        let like = owner.clone();
                        let show = liked || selected;
                        let amount = focus_fade(("source-heart", i), show, window, cx).max(hover);
                        row = row.child(
                            honeyamp_ui::controls::like_button(("source-like", i), liked, window, cx)
                                .opacity(amount)
                                .on_click(move |_, w, cx| {
                                    cx.stop_propagation();
                                    like.update(cx, |main, cx| {
                                        if !still_visible(&main.source) {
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
                                .child(duration(ms as f32 / 1000.0)),
                        );
                    }
                    if collection {
                        row = row.child(icon(Icon::ChevronRight, 14., p.text_2));
                    } else if item.kind == Kind::Track || playable && item.kind != Kind::Station {
                        // Reserve the same space on every track so durations stay aligned as playback moves.
                        let glyph = match playing {
                            None if item.kind == Kind::Track => None,
                            Some(false) => Some(Icon::Pause),
                            _ => Some(Icon::Play),
                        };
                        let opacity = loading.map_or(1., |i| 1. - i.alpha);
                        row = row.child(
                            div()
                                .relative()
                                .flex_none()
                                .size(px(14.))
                                .children(glyph.map(|kind| icon(kind, 12., accent).opacity(opacity)))
                                .children(loading.map(|i| i.ring(14., accent).absolute().top_0().left_0())),
                        );
                    }
                }
                row.when(!loc.page.sections.is_empty(), |r| {
                    r.relative()
                        .when(selected, |row| row.child(cursor::marker(&destination, row_style)))
                        .border_1()
                        .border_color(p.white(0.))
                })
                .on_click(move |_, window, cx| {
                    pick.update(cx, |m, cx| {
                        if still_visible(&m.source) {
                            m.source_pick(i, window, cx);
                        }
                    })
                })
                .into_any_element()
            };
            if loc.page.sections.is_empty() {
                let scroll = &loc.native.scroll;
                let visible =
                    visible_rows(loc.rows(), -f32::from(scroll.offset().y), f32::from(scroll.bounds().size.height));
                let spacer = |n: usize| div().h(px(n as f32 * artwork::ROW_HEIGHT));
                let rows = div().id("source-visible-rows").w_full().on_scroll(wheel);
                let rows = if columns == 1 {
                    rows.children(visible.clone().map(|i| row_at(i, None)))
                } else {
                    rows.children(visible.clone().map(|r| {
                        div().w_full().flex().h(px(artwork::ROW_HEIGHT)).children(
                            loc.row_items(r..r + 1)
                                .map(|i| div().flex_none().w(relative(fraction)).px(px(inset)).child(row_at(i, None))),
                        )
                    }))
                };
                list = list.child(spacer(visible.start)).child(rows).child(spacer(loc.rows() - visible.end));
                root = root.child(list);
            } else {
                if loc.scrolling_intro()
                    && let Some(intro) = introduction.take()
                {
                    list = list.child(intro.id("source-intro").on_scroll(wheel.clone()));
                }
                let mut blocks = Vec::new();
                for (i, section) in loc.page.sections.iter().enumerate() {
                    let component = loc.component(i);
                    let style = component.map(page::Component::style);
                    let accent = style.and_then(components::accent);
                    let size = style.unwrap_or_default().size;
                    let columns = component.and_then(page::Component::columns);
                    let end = loc.page.sections.get(i + 1).map_or(count, |s| s.start);
                    let single_station = loc.single_station(section.start, end);
                    let mut block = div().w_full().children(introduction.take()).when(!single_station, |block| {
                        block.child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .px_3()
                                .py_1()
                                .h(px(SECTION_HEADER))
                                .when_some(recent.filter(|(reveal, _)| i == 1 && reveal.header), |bar, (_, amount)| {
                                    bar.opacity(amount)
                                })
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(px(text::TITLE.size * components::scale(size)))
                                        .when_some(accent, |title, color| title.text_color(color))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(section.title.clone()),
                                )
                                .when(loc.section_link(i).is_some(), |bar| {
                                    let pick = owner.clone();
                                    bar.child(
                                        honeyamp_ui::controls::Button::new(("source-all", i), tr("platform-show-all"))
                                            .when(!controller, |button| {
                                                button.section_shortcut(
                                                    "A",
                                                    show_all.is_some() && loc.scroll_index() == i,
                                                )
                                            })
                                            .on_click(move |_, w, cx| {
                                                pick.update(cx, |m, cx| m.show_section(i, w, cx))
                                            }),
                                    )
                                }),
                        )
                    });
                    let grid =
                        loc.native.sections.iter().find(|(r, _)| r.start == section.start).map(|(_, g)| g.clone());
                    if grid.is_none() {
                        block = block.children((section.start..end).map(|i| row_at(i, accent)));
                    }
                    if let Some((_, fade)) = appended.filter(|(first, _)| section.start >= *first) {
                        block = block.opacity(fade.value(frame.now));
                    } else if let Some(amount) = components::opacity(style, reveal) {
                        block = block.opacity(amount);
                    }
                    blocks.push((block.id(("source-block", i)).on_scroll(wheel.clone()), grid, size, columns));
                }
                root = root.child(div().flex_1().min_h_0().child(honeyamp_ui::sized::sized_rows(
                    move |bounds, window, cx| {
                        let width = f32::from(bounds.size.width);
                        let height = f32::from(bounds.size.height);
                        for (mut block, grid, size, columns) in blocks {
                            if let Some(grid) = grid {
                                let metrics = components::grid_metrics(base_metrics, width, height, size, columns);
                                if grid.read(cx).metrics() != metrics {
                                    grid.update(cx, |grid, cx| grid.set_metrics(metrics, cx));
                                }
                                let h =
                                    grid.update(cx, |g, cx| g.layout_section(bounds, transition.is_some(), window, cx));
                                block = block.child(div().h(px(h.max(1.))).w_full().child(grid));
                            }
                            list = list.child(block);
                        }
                        // GPUI clips a scroll container on both axes. Extend its mask into the
                        // gutters and keep the grid aligned with the unsectioned library.
                        let gutter = 48.;
                        div()
                            .relative()
                            .size_full()
                            .child(list.h_full().mx(px(-gutter)).px(px(gutter)))
                            .into_any_element()
                    },
                )));
            }
            root = root.child(overlay);
        }
        root.into_any_element()
    })
}

#[cfg(test)]
mod tests {
    use super::{Browser, Command, Descriptor, Location, Page, Request, artwork, tab_names, tr, visible_rows};
    use honeyamp_plugins::source::Tab;

    #[test]
    fn track_menu_follows_the_selected_cell_inside_the_scrolled_viewport() {
        use gpui::{Bounds, point, px, size};
        let view = Bounds::new(point(px(300.), px(42.)), size(px(1200.), px(610.)));
        let cell = |i: usize, n, bottom: f32| {
            super::row_bounds(view, i as f32, n, bottom - artwork::ROW_HEIGHT, artwork::ROW_HEIGHT).intersect(&view)
        };
        assert_eq!(cell(0, 1, 268.), Bounds::new(point(px(300.), px(262.)), size(px(1200.), px(48.))));
        assert_eq!(cell(1, 2, 48.), Bounds::new(point(px(900.), px(42.)), size(px(600.), px(48.))));
        assert_eq!(cell(2, 3, 622.), Bounds::new(point(px(1100.), px(616.)), size(px(400.), px(36.))));
        assert_eq!(cell(1, 3, 12.).size.height, px(12.));
    }

    #[test]
    fn large_pages_offer_manual_retry_without_requesting_another_sign_in() {
        use super::PageFailure;
        use honeyamp_core::net::account::SIGN_IN;
        let failure = PageFailure::classify(honeyamp_plugins::broker::RESPONSE_TOO_LARGE, || panic!());
        assert!(failure == PageFailure::TooLarge);
        assert_eq!(failure.notice("internal detail".into()), tr("source-page-too-large"));
        assert!(PageFailure::classify(SIGN_IN, || true) == PageFailure::SignIn);
        assert!(PageFailure::classify(SIGN_IN, || false) == PageFailure::Retry);
        assert!(PageFailure::classify("network", || panic!()) == PageFailure::Retry);
        let mut browser = Browser { failure, ..Default::default() };
        browser.cancel_requests();
        assert!(browser.failure == PageFailure::Retry);
    }

    #[test]
    fn incomplete_editions_only_inherit_artwork_and_numbers_from_the_same_album() {
        use serde_json::json;
        for same in [false, true] {
            let metadata = json!({
                "artist":"Sky", "album":"Night", "title":"Song", "album_id":"original",
                "artwork":"https://example.org/original.jpg", "bitrate_kbps":320,
                "album_artist":"Sky", "genre":"Jazz",
                "duration_ms":1000, "extension":"mp3", "disc":1, "number":3, "year":1991
            });
            let mut remote = super::Remote::from_metadata(
                "example.music".into(),
                [1; 32],
                "song".into(),
                serde_json::from_value(metadata).unwrap(),
            );
            let album = if same { "original" } else { "deluxe" };
            let row = serde_json::from_value(json!({
                "kind":"track", "id":"song", "title":"Song", "play":true,
                "queue_metadata":{
                    "artist":"Sky", "artist_id":"sky", "album":"Night", "title":"Song", "album_id":album,
                    "duration_ms":1000, "extension":"mp3"
                }
            }))
            .unwrap();
            super::apply_row(&mut remote, row);
            assert_eq!(remote.album_id.as_deref(), Some(album));
            assert_eq!(remote.artist_id.as_deref(), Some("sky"));
            assert_eq!(remote.artwork.is_some(), same);
            assert_eq!(remote.album_artist.as_deref(), same.then_some("Sky"));
            assert_eq!(remote.genre.as_deref(), same.then_some("Jazz"));
            assert_eq!(remote.year, same.then_some(1991));
            assert_eq!(remote.disc, same.then_some(1));
            assert_eq!(remote.number, same.then_some(3));
            assert_eq!(remote.bitrate_kbps, Some(320));
        }
    }

    #[test]
    fn a_row_album_takes_precedence_over_a_conflicting_metadata_hint() {
        use serde_json::json;
        let metadata = json!({
            "artist":"Sky", "album":"Night", "title":"Song", "album_id":"original",
            "duration_ms":1000, "extension":"mp3", "year":1991
        });
        let mut remote = super::Remote::from_metadata(
            "example.music".into(),
            [1; 32],
            "song".into(),
            serde_json::from_value(metadata.clone()).unwrap(),
        );
        let row = serde_json::from_value(json!({
            "kind":"track", "id":"song", "title":"Song", "play":true,
            "album_id":"deluxe", "number":7, "queue_metadata":metadata
        }))
        .unwrap();
        super::apply_row(&mut remote, row);
        assert_eq!(remote.album_id.as_deref(), Some("deluxe"));
        assert_eq!(remote.year, None);
        assert_eq!(remote.number, Some(7));
    }

    #[test]
    fn direct_play_keeps_release_metadata_from_the_selected_row() {
        use serde_json::json;
        let metadata = json!({
            "artist":"Sky", "album":"Night", "title":"Song", "album_id":"original",
            "duration_ms":1000, "extension":"flac", "disc":1, "number":3, "year":1991
        });
        let mut remote = super::Remote::from_metadata(
            "example.music".into(),
            [1; 32],
            "song".into(),
            serde_json::from_value(metadata).unwrap(),
        );
        let row = serde_json::from_value(json!({
            "kind":"track", "id":"song", "title":"Song", "play":true,
            "queue_metadata":{
                "artist":"Sky", "album":"Night Deluxe", "title":"Song", "album_id":"deluxe",
                "album_artist":"Sky Duo", "genre":"Pop",
                "duration_ms":1200, "extension":"flac", "disc":2, "number":12, "year":2021
            }
        }))
        .unwrap();
        super::apply_row(&mut remote, row);
        assert_eq!(remote.album_id.as_deref(), Some("deluxe"));
        assert_eq!(remote.album, "Night Deluxe");
        assert_eq!(remote.album_artist.as_deref(), Some("Sky Duo"));
        assert_eq!(remote.genre.as_deref(), Some("Pop"));
        assert_eq!(remote.duration_ms, 1200);
        assert_eq!((remote.year, remote.disc, remote.number), (Some(2021), Some(2), Some(12)));
    }

    pub(super) fn browser() -> Browser {
        let mut b = Browser {
            active: true,
            selected: Some(("one".into(), [1; 32])),
            descriptor: Some(Descriptor {
                name: "Library".into(),
                icon: None,
                search: true,
                search_actions: Default::default(),
                collection_query: None,
                roles: Default::default(),
                playlists_detail: None,
                saved_playlists_link: None,
                playlist_add_for_recent: false,
                track_radio: false,
                release_separator: None,
                external_service: None,
                tabs: vec![
                    Tab { id: "artists".into(), title: "Artists".into() },
                    Tab { id: "mix".into(), title: tr("app-playlists").into() },
                ],
            }),
            tab: 1,
            ..Default::default()
        };
        b.listened.session = Some(1);
        b
    }

    pub(super) fn location(cursor: usize) -> Location {
        Location {
            request: Request::Search { query: "night".into(), cursor: None },
            page: Page {
                form: None,
                components: None,
                links: Vec::new(),
                heading: None,
                subject: None,
                action_labels: Default::default(),
                liked_collection: false,
                track_columns: false,
                queue_ids: Vec::new(),
                playlist_add_for_queue_ids: false,
                prefetch_albums: false,
                recent_title: None,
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
    fn held_keys_keep_the_service_outline_still_while_the_rows_scroll() {
        use super::{Clock, Spring, Time};
        for (columns, interval) in [(1, 0.016), (2, 0.033), (3, 0.051)] {
            let mut clock = Clock::new();
            let mut loc = location(0);
            loc.native.track_columns = columns;
            let pitch = artwork::ROW_HEIGHT;
            let mut scroll = Spring::rest(0.);
            let (_, stiffness) = Spring::list_follow(pitch, 600.);
            for (step, row) in (0..35).chain((0..34).rev()).enumerate() {
                let t = step as f64 * interval;
                loc.cursor = (row + 8) * columns + columns - 1;
                loc.follow_selection(&clock, Time(t), &mut scroll, row as f32 * pitch, stiffness);
                let ring = loc.native.row_ring.get().unwrap();
                for dt in [0., 0.008, 0.013, 0.14, 0.55] {
                    let now = Time(t + dt);
                    let y = ring.value(now) - scroll.value(now);
                    assert!((y - 8. * pitch).abs() < 0.01, "step {step}, y {y}");
                }
            }
            clock.set_reduce_motion(true);
            loc.cursor = columns * 30;
            loc.follow_selection(&clock, Time(4.), &mut scroll, 22. * pitch, stiffness);
            assert_eq!(loc.native.row_ring.get().unwrap().value(Time(4.)), 30. * pitch);
            assert_eq!(scroll.value(Time(4.)), 22. * pitch);
        }
    }

    #[test]
    fn only_a_supported_query_or_destination_can_replace_the_initial_tab_request() {
        use super::{Destination, TabEntry};
        let mut d = browser().descriptor.unwrap();
        let query = Destination::Search(Some("night".into()));
        assert_eq!(query.entry(&d), TabEntry::Direct);
        assert_eq!(Destination::Search(None).entry(&d), TabEntry::Browse);
        assert_eq!(Destination::Search(Some("  ".into())).entry(&d), TabEntry::Browse);
        assert_eq!(Destination::Filter.entry(&d), TabEntry::KeepFilter);
        d.search = false;
        assert_eq!(query.entry(&d), TabEntry::Browse);
        assert_eq!(Destination::Detail("track".into(), None).entry(&d), TabEntry::Direct);
        assert_eq!(Destination::View(Command::PreviousView, 2).entry(&d), TabEntry::Direct);
        assert_eq!(Destination::View(Command::View("8".into()), 1).entry(&d), TabEntry::Browse);
    }

    #[test]
    fn back_drops_the_queued_query_without_cancelling_describe() {
        let mut b = browser();
        b.descriptor = None;
        b.in_flight = Some(b.generation);
        b.destination = Some(super::Destination::Search(Some("night".into())));
        assert!(b.cancel_navigation());
        assert_eq!(b.in_flight, Some(b.generation));
        assert!(b.destination.is_none());
        assert!(!b.cancel_navigation());

        b.destination = Some(super::Destination::Search(Some("day".into())));
        b.cancel_requests();
        assert!(b.destination.is_none());
        assert_ne!(b.in_flight, Some(b.generation));
    }

    #[test]
    fn a_list_filter_supersedes_a_pending_catalog_search_and_waits_for_its_scope() {
        let mut b = browser();
        let d = b.descriptor.take();
        b.in_flight = Some(b.generation);
        b.destination = Some(super::Destination::Search(Some("night".into())));
        b.edit_filter();
        assert!(matches!(b.destination, Some(super::Destination::Filter)));
        assert!(b.awaiting_filter_scope());
        b.descriptor = d;
        assert!(b.awaiting_filter_scope());
        b.catalog_search = true;
        assert!(!b.awaiting_filter_scope());
        b.catalog_search = false;
        b.current = Some(location(0));
        assert!(!b.awaiting_filter_scope());
    }

    #[test]
    fn back_during_detail_keeps_the_current_page_and_invalidates_the_reply() {
        let mut b = browser();
        b.current = Some(location(2));
        b.in_flight = Some(b.generation);
        assert!(!b.cancel_navigation());
        b.opening_page = true;
        let generation = b.generation;
        assert!(b.cancel_navigation());
        assert_ne!(b.generation, generation);
        assert_eq!(b.current.as_ref().unwrap().cursor, 2);
        assert!(b.in_flight.is_some());
        assert!(!b.cancel_navigation());
    }

    #[test]
    fn back_during_catalog_search_restores_the_visible_query_even_without_history() {
        let mut b = browser();
        b.current = Some(location(1));
        b.catalog_pending = true;
        b.in_flight = Some(b.generation);
        b.pending = Some((Request::Search { query: "new".into(), cursor: None }, None));
        let generation = b.generation;
        assert!(b.cancel_navigation());
        assert_ne!(b.generation, generation);
        assert_eq!(b.current_query(), "night");
        assert!(b.pending.is_none());
        assert!(!b.cancel_navigation());
    }

    #[test]
    fn filtering_can_claim_only_the_pending_page_of_this_list() {
        let mut b = browser();
        let mut loc = location(0);
        loc.request = Request::Browse { tab: "liked".into(), cursor: None };
        loc.page.next_cursor = Some("next".into());
        let req = loc.next().unwrap();
        b.current = Some(loc);
        let (send, receive) = async_channel::bounded(1);
        b.prefetch_page = Some((req.clone(), receive));
        let (claimed, pending) = b.take_filter_prefetch().unwrap();
        b.cancel_requests();
        assert_eq!(claimed, req);
        assert!(b.take_filter_prefetch().is_none());
        send.try_send(Err("offline".into())).unwrap();
        assert_eq!(pending.try_recv().unwrap().unwrap_err(), "offline");

        let (send, receive) = async_channel::bounded(1);
        b.prefetch_page = Some((req, receive));
        b.current.as_mut().unwrap().page.next_cursor = Some("different".into());
        assert!(b.take_filter_prefetch().is_none());
        assert!(send.is_closed());
    }

    #[test]
    fn filter_scope_follows_the_open_list_and_excludes_catalog_results_and_home() {
        let mut b = browser();
        let mut loc = location(0);
        loc.page = serde_json::from_value(serde_json::json!({
            "items":[{"kind":"track","id":"song","title":"Rain"}]
        }))
        .unwrap();
        b.current = Some(loc);
        assert!(!b.searchable_list());
        b.descriptor.as_mut().unwrap().roles.insert("home".into(), "landing".into());
        for (tab, searchable) in [("landing", false), ("songs", true), ("picks", true)] {
            b.current.as_mut().unwrap().request = Request::Browse { tab: tab.into(), cursor: None };
            assert_eq!(b.searchable_list(), searchable);
        }
        b.current.as_mut().unwrap().request = Request::Detail { id: super::history::ALL.into(), cursor: None };
        assert!(b.searchable_list());
        b.preview = Some(location(0));
        assert!(!b.searchable_list());
    }

    #[test]
    fn service_actions_follow_header_focus_instead_of_the_first_track() {
        let mut loc = location(0);
        for kind in ["artist", "playlist"] {
            loc.page = serde_json::from_value(serde_json::json!({
                "heading":{"title":"Heading"},
                "subject":{"kind":kind,"id":"subject","title":"Heading","actions":["follow"]},
                "items":[{"kind":"track","id":"first","title":"Song","play":true}]
            }))
            .unwrap();
            loc.native.navigation = Some(0);
            assert_eq!(loc.action_target(loc.page.items.first()).unwrap().id, "subject");
            assert_eq!(loc.action_target(None).unwrap().id, "subject");
            loc.native.navigation = None;
            assert_eq!(loc.action_target(loc.page.items.first()).unwrap().id, "first");
        }
        loc.page.subject = None;
        loc.native.navigation = Some(0);
        assert!(loc.action_target(loc.page.items.first()).is_none());
    }

    #[test]
    fn tab_numbers_are_absolute_but_previous_view_counts_back_from_the_current_tab() {
        let mut d = browser().descriptor.unwrap();
        for id in ["albums", "saved", "songs"] {
            d.tabs.push(Tab { id: id.into(), title: id.into() });
        }
        let target = |current, command, steps| super::view_tab(&d, current, &command, steps);
        assert_eq!(target(4, Command::View("3".into()), 1), Some(2));
        assert_eq!(target(4, Command::PreviousView, 3), Some(1));
        assert_eq!(target(0, Command::PreviousView, 8), Some(2));
        assert_eq!(target(1, Command::PreviousView, 5), Some(1));
        assert_eq!(target(4, Command::NextView, 1), Some(0));
        assert_eq!(target(1, Command::View("saved".into()), 1), Some(3));
        for name in ["0", "6", "missing", "Recently played"] {
            assert_eq!(target(0, Command::View(name.into()), 1), None);
        }
    }

    #[test]
    fn service_keys_follow_ids_instead_of_localized_tab_order() {
        use honeyamp_core::{
            keymap::{Context, Keymap},
            keys::{Key, KeyStroke},
        };
        let mut s = browser();
        let d = s.descriptor.as_mut().unwrap();
        d.roles = ["discover", "playlists", "albums", "home", "favorites", "artists"]
            .into_iter()
            .enumerate()
            .map(|(i, k)| (k.to_owned(), format!("shelf{i}")))
            .collect();
        d.tabs = [
            ("shelf0", "Подборки"),
            ("shelf1", "Мои плейлисты"),
            ("shelf2", "Альбомы"),
            ("shelf3", "Главная"),
            ("shelf4", "Любимые"),
            ("shelf5", "Исполнители"),
        ]
        .into_iter()
        .map(|(id, title)| Tab { id: id.into(), title: title.into() })
        .collect();
        for (alias, index) in [("Albums", 2), ("Artists", 5), ("Playlists", 1)] {
            assert_eq!(super::shortcuts::tab(d, alias), Some(index));
        }
        assert_eq!(super::shortcuts::tab(d, "Years"), None);
        let base = Keymap::default();
        for context in [Context::Album, Context::Grid, Context::Queue, Context::Filter] {
            let map = s.tab_keys(&base, context);
            for (letter, role) in [('f', "favorites"), ('o', "home"), ('u', "discover")] {
                let seq = ['g', letter].map(|key| KeyStroke::plain(Key::Char(key)));
                let command = map.lookup(context, &seq);
                if context.is_text_input() {
                    assert_eq!(command, base.lookup(context, &seq));
                } else {
                    assert_eq!(command, honeyamp_core::keymap::KeyMatch::Command(&Command::View(role.into())));
                }
            }
        }
    }

    #[test]
    fn back_arrow_follows_the_service_history_and_cross_library_jumps() {
        let mut b = browser();
        assert!(!b.can_go_back());
        b.push_history(location(4));
        assert!(b.can_go_back());
        b.history.pop();
        b.return_source = Some(super::SourceReturn { selected: b.selected.clone(), local: true, depth: 0 });
        assert!(b.can_go_back());
        b.return_source = None;
        assert!(!b.can_go_back());
    }

    #[test]
    fn returning_from_local_only_expires_a_saved_browse_page() {
        let mut b = browser();
        b.current = Some(location(12));
        b.remember("night");
        b.saved.get_mut("one").unwrap().left -= super::FRESH_FOR;
        assert!(!b.expired_tab());
        b.restore();
        b.current.as_mut().unwrap().request = Request::Browse { tab: "mix".into(), cursor: None };
        b.remember("");
        assert!(!b.expired_tab());
        b.saved.get_mut("one").unwrap().left -= super::FRESH_FOR;
        assert!(b.expired_tab());
    }

    #[test]
    fn jump_hides_the_restored_page_until_the_target_arrives_or_the_jump_is_cancelled() {
        let mut b = browser();
        b.current = Some(location(12));
        b.in_flight = Some(b.generation);
        assert!(!b.waiting_for_destination());
        b.opening_destination = true;
        assert!(b.waiting_for_destination());
        b.in_flight = None;
        assert!(!b.waiting_for_destination());
        b.in_flight = Some(b.generation);
        b.cancel_requests();
        assert!(!b.waiting_for_destination());
        assert_eq!(b.current.unwrap().cursor, 12);
    }

    #[test]
    fn a_changed_tab_fades_new_rows_without_blinking_the_selection() {
        let request = Request::Browse { tab: "saved".into(), cursor: None };
        let row =
            |id| serde_json::from_value(serde_json::json!({"kind":"album","id":id,"title":"Mix","open":true})).unwrap();
        let mut old = location(0);
        old.request = request.clone();
        old.page.items = vec![row("a")];
        let mut page = old.page.clone();
        assert_eq!(super::fresh_tab_rows(&request, &page, None), Some(0));
        assert_eq!(super::fresh_tab_rows(&request, &page, Some(&old)), None);
        page.items.push(row("b"));
        assert_eq!(super::fresh_tab_rows(&request, &page, Some(&old)), Some(1));
        page.items.reverse();
        assert_eq!(super::fresh_tab_rows(&request, &page, Some(&old)), None);
        page.items.pop();
        assert_eq!(super::fresh_tab_rows(&request, &page, Some(&old)), Some(0));
        page.layout = super::Layout::Grid;
        assert_eq!(super::fresh_tab_rows(&request, &page, None), None);
    }

    #[test]
    fn playlist_edits_invalidate_only_the_affected_pages_of_the_same_service() {
        let mut b = browser();
        let source = b.selected.clone().unwrap();
        let mut detail = location(2);
        detail.request = Request::Detail { id: "mix".into(), cursor: None };
        b.current = Some(detail);
        b.swap_tab(0);
        let mut grid = location(4);
        grid.page.items.push(
            serde_json::from_value(serde_json::json!({
                "kind":"playlist", "id":"mix", "title":"Morning", "open":true
            }))
            .unwrap(),
        );
        b.history.push(grid);
        b.current = Some(location(7));
        b.in_flight = Some(3);

        b.invalidate_playlist(&(source.0.clone(), [2; 32]), "mix");
        assert_eq!(b.recent.len(), 1);
        assert!(b.playlist_changed_at.is_none());
        assert!(!b.history[0].native.playlist_changed);
        b.invalidate_playlist(&source, "mix");
        assert!(b.recent.is_empty());
        assert_eq!(b.playlist_changed_at, Some(3));
        assert!(b.history[0].native.playlist_changed);
        assert!(!b.current.as_ref().unwrap().native.playlist_changed);
        assert_eq!(b.current.as_ref().unwrap().cursor, 7);
    }

    #[test]
    fn a_playlist_edit_restarts_a_retired_page_read_once_in_either_reply_order() {
        let mut b = browser();
        let source = b.selected.clone().unwrap();
        let next = Request::Detail { id: "mix".into(), cursor: Some("next".into()) };
        let retired = Err(crate::api::SOURCE_CHANGED.to_owned());
        b.in_flight = Some(3);
        b.invalidate_playlist(&source, "mix");
        b.in_flight = None;
        assert!(b.stale_playlist_read(3, &next, &retired));
        assert!(!b.stale_playlist_read(3, &next, &retired));

        b.retry = Some((next.clone(), Some(Command::Activate)));
        b.failure = super::PageFailure::classify(crate::api::SOURCE_CHANGED, || panic!());
        b.invalidate_playlist(&source, "mix");
        assert_eq!(b.retired_read(), Some((next, Some(Command::Activate))));
        assert!(b.retired_read().is_none());
    }

    #[test]
    fn a_partial_playlist_cannot_use_an_old_cursor_after_an_edit() {
        let mut b = browser();
        let source = b.selected.clone().unwrap();
        let mut detail = location(1);
        detail.request = Request::Detail { id: "mix".into(), cursor: None };
        detail.page.next_cursor = Some("2".into());
        detail.native.after_load = Some((1, Command::Activate));
        let next = detail.next().unwrap();
        let first = detail.request.clone();
        b.current = Some(detail);
        b.invalidate_playlist(&source, "other");
        assert!(!b.edited_cursor(&next));
        b.invalidate_playlist(&source, "mix");
        assert!(b.edited_cursor(&next));
        assert!(!b.edited_cursor(&first));

        let mut grid = location(0);
        let panel = b.current.take().unwrap().page;
        grid.native.panel = Some((super::AlbumKey(0), panel));
        grid.page.items = serde_json::from_value(serde_json::json!([
            {"kind":"playlist", "id":"mix", "title":"Morning", "open":true},
            {"kind":"playlist", "id":"other", "title":"Evening", "open":true}
        ]))
        .unwrap();
        grid.native.after_load = Some((1, Command::Activate));
        assert_eq!(grid.more_tracks(), Some(next.clone()));
        b.current = Some(grid);
        b.invalidate_playlist(&source, "other");
        assert!(!b.edited_cursor(&next));
        b.invalidate_playlist(&source, "mix");
        assert!(b.edited_cursor(&next));
        b.cancel_requests();
        assert!(b.edited_cursor(&next));
        assert!(!b.edited_cursor(&first));
    }

    #[test]
    fn playlist_refresh_leaves_other_failures_and_cancelled_requests_alone() {
        let mut b = browser();
        let source = b.selected.clone().unwrap();
        let page = Ok(super::Reply::Page(Box::new(location(0).page)));
        let browse = Request::Browse { tab: "mix".into(), cursor: None };
        let retired = Err(crate::api::SOURCE_CHANGED.to_owned());
        b.in_flight = Some(3);
        b.invalidate_playlist(&source, "mix");
        assert!(!b.stale_playlist_read(4, &browse, &page));
        b.invalidate_playlist(&source, "mix");
        assert!(b.stale_playlist_read(3, &browse, &page));
        b.invalidate_playlist(&source, "mix");
        assert!(!b.stale_playlist_read(3, &browse, &Err("network".into())));
        b.retry = Some((browse, None));
        assert!(b.retired_read().is_none());
        for request in [
            Request::Submit { id: "form".into(), fields: Default::default(), cursor: None },
            Request::Resolve { id: "track".into() },
        ] {
            b.invalidate_playlist(&source, "mix");
            assert!(!b.stale_playlist_read(3, &request, &retired));
            b.failure = super::PageFailure::SourceChanged;
            b.retry = Some((request, None));
            assert!(b.retired_read().is_none());
        }
        b.cancel_requests();
        assert!(b.retired_read().is_none());
    }

    #[test]
    fn a_playlist_refresh_waits_for_the_running_play_and_keeps_its_choice() {
        let mut b = browser();
        let source = b.selected.clone().unwrap();
        let mut detail = location(1);
        detail.request = Request::Detail { id: "mix".into(), cursor: None };
        b.current = Some(detail);
        let mut order = crate::api::PlaylistOrder::default();
        b.playback = Some(order.begin(None));
        b.resolving = true;
        b.invalidate_playlist(&source, "mix");
        assert!(b.playlist_needs_refresh());
        assert!(!b.can_refresh());
        let choice = b.finish_resolution().unwrap();
        assert!(b.can_refresh() && b.playlist_needs_refresh());
        assert!(!choice.superseded());
        order.interrupt(false);
        assert!(choice.superseded());

        b.resolving = true;
        assert!(!b.can_refresh());
        assert!(b.finish_resolution().is_none());
        assert!(b.can_refresh() && b.playlist_needs_refresh());
    }

    #[test]
    fn item_action_refreshes_the_changed_collection_but_keeps_other_tabs() {
        let mut b = browser();
        b.descriptor.as_mut().unwrap().tabs.push(Tab { id: "saved".into(), title: "Saved".into() });
        b.current = Some(location(9));
        b.history.push(location(4));
        b.swap_tab(2);
        b.current = Some(location(0));
        b.swap_tab(0);
        b.current = Some(location(3));

        b.invalidate_tabs(&b.selected.clone().unwrap(), &["missing", "saved"]);
        assert!(b.tab_changed_at.is_none());
        assert_eq!(b.current.as_ref().unwrap().cursor, 3);
        b.swap_tab(1);
        assert_eq!(b.current.as_ref().unwrap().cursor, 9);
        assert_eq!(b.history[0].cursor, 4);
        b.swap_tab(2);
        assert!(b.current.is_none());
        assert!(b.preview.is_none());
        b.swap_tab(0);
        assert_eq!(b.current.as_ref().unwrap().cursor, 3);
    }

    #[test]
    fn late_item_action_cannot_keep_a_stale_page_when_leaving() {
        let mut b = browser();
        b.current = Some(location(8));
        let source = b.selected.clone().unwrap();
        b.invalidate_tabs(&source, &["mix"]);
        assert_eq!(b.tab_changed_at, Some(b.generation));
        assert_eq!(b.current.as_ref().unwrap().cursor, 8);
        b.swap_tab(0);
        assert!(b.tab_changed_at.is_none());
        assert!(b.recent.is_empty());
        b.current = Some(location(7));
        b.invalidate_tabs(&source, &["artists"]);
        b.remember("");
        assert!(b.tab_changed_at.is_none());
        assert!(b.saved["one"].current.is_none());
        assert_eq!(b.restore(), 0);

        b.tab = 1;
        b.current = Some(location(8));
        b.history.push(location(5));
        b.remember("night");
        b.selected = None;
        b.invalidate_tabs(&("one".into(), [2; 32]), &["mix"]);
        b.invalidate_tabs(&source, &["artists"]);
        assert!(b.saved["one"].current.is_some());
        b.invalidate_tabs(&source, &["mix"]);
        b.selected = Some(source);
        assert_eq!(b.restore(), 1);
        assert!(b.current.is_none());
        assert!(b.history.is_empty());
        assert!(b.query.is_empty());
    }

    #[test]
    fn switching_tabs_restores_selection_history_and_query_until_expiry() {
        let mut b = browser();
        b.current = Some(location(12));
        b.history.push(location(7));
        b.swap_tab(0);
        assert!(b.current.is_none() && b.history.is_empty() && b.query.is_empty());
        b.current = Some(location(9));
        b.current.as_mut().unwrap().request = Request::Browse { tab: "home".into(), cursor: None };
        b.swap_tab(1);
        assert_eq!(b.current.as_ref().unwrap().cursor, 12);
        assert_eq!(b.history[0].cursor, 7);
        assert_eq!(b.query, "night");
        b.recent[0].left -= std::time::Duration::from_secs(91);
        b.swap_tab(0);
        assert!(b.current.is_none());
        assert_eq!(b.preview.as_ref().unwrap().cursor, 9);
        let old = b.preview.unwrap();
        assert!(old.reusable(&old.request, &old.page));
        let mut changed = old.page.clone();
        changed.next_cursor = Some("next".into());
        assert!(!old.reusable(&old.request, &changed));
        assert!(!old.reusable(&Request::Browse { tab: "elsewhere".into(), cursor: None }, &old.page));
    }

    #[test]
    fn empty_playlist_is_distinct_from_an_empty_search() {
        let mut b = browser();
        let mut parent = location(0);
        parent.page.items.push(
            serde_json::from_value(serde_json::json!({
                "kind":"playlist", "id":"p1", "title":"Later", "open":true
            }))
            .unwrap(),
        );
        b.history.push(parent);
        let mut loc = location(0);
        assert_eq!(b.empty_label(&loc), tr("source-empty"));
        loc.request = Request::Detail { id: "p1".into(), cursor: None };
        assert_eq!(b.empty_label(&loc), tr("playlist-empty"));
        loc.request = Request::Detail { id: "other".into(), cursor: None };
        assert_eq!(b.empty_label(&loc), tr("source-empty"));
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
    fn precise_scroll_overshoot_keeps_the_rows_at_either_edge() {
        let height = 560.;
        for offset in [4048., 4500., 5400.] {
            assert_eq!(visible_rows(96, offset, height), 78..96);
        }
        assert_eq!(visible_rows(96, -5400., height), visible_rows(96, 0., height));
        assert_eq!(visible_rows(3, 5400., height), 0..3);
    }

    #[test]
    fn removed_tab_discards_its_history_and_uses_the_configured_start() {
        let mut b = browser();
        b.current = Some(location(8));
        b.history.push(location(5));
        b.remember("night");
        b.descriptor.as_mut().unwrap().tabs.pop();
        assert_eq!(b.restore(), 0);
        assert!(b.current.is_none() && b.history.is_empty());
        assert!(b.query.is_empty());
    }

    #[test]
    fn only_a_leading_search_artist_in_rows_gets_the_large_portrait() {
        let mut loc = location(0);
        loc.page = serde_json::from_value(serde_json::json!({
            "items":[{"kind":"artist","id":"one","title":"Night","open":true}],
            "sections":[{"title":"Artist","start":0,"layout":"rows"}]
        }))
        .unwrap();
        assert!(loc.featured_artist(0));
        assert!(!loc.featured_artist(1));
        loc.page.sections[0].layout = super::Layout::Grid;
        assert!(!loc.featured_artist(0));
        loc.page.sections[0].layout = super::Layout::Rows;
        loc.request = Request::Browse { tab: "home".into(), cursor: None };
        assert!(!loc.featured_artist(0));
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
            ..Default::default()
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
    fn a_page_without_a_known_session_cannot_be_restored() {
        let mut b = browser();
        b.listened.clear();
        b.current = Some(location(17));
        b.remember("night");
        assert!(b.saved.is_empty());
    }

    #[test]
    fn account_switch_discards_the_in_memory_page_and_query() {
        let mut b = browser();
        b.listened.session = Some(12);
        b.current = Some(location(17));
        b.history.push(location(4));
        b.remember("night");
        b.listened.session = Some(13);
        assert_eq!(b.restore(), 0);
        assert!(b.current.is_none());
        assert!(b.query.is_empty());
        assert!(b.history.is_empty());
    }

    #[test]
    fn provider_places_follow_tab_ids_and_do_not_cross_packages() {
        let mut b = browser();
        b.current = Some(location(17));
        b.history.push(location(4));
        b.remember("night");
        b.selected = Some(("two".into(), [1; 32]));
        assert_eq!(b.restore(), 0);
        assert!(b.current.is_none());
        assert!(b.history.is_empty());
        b.selected = Some(("one".into(), [1; 32]));
        b.descriptor.as_mut().unwrap().tabs.reverse();
        assert_eq!(b.restore(), 0);
        assert_eq!(b.query, "night");
        assert_eq!(b.current.as_ref().unwrap().cursor, 17);
        assert_eq!(b.history[0].cursor, 4);
        b.remember("night");
        b.selected = Some(("one".into(), [2; 32]));
        assert_eq!(b.restore(), 0);
        assert!(b.current.is_none());
        assert!(b.saved.is_empty());
    }

    #[test]
    fn standalone_grid_leaves_room_for_the_first_ring_below_the_header() {
        let base = super::GridMetrics::default();
        let adjusted = super::source_metrics(base, &location(0).page);
        assert_eq!(adjusted.pad_top, 20.);
        assert_eq!(adjusted.cover, base.cover);
        assert_eq!(adjusted.pad_x, base.pad_x);
    }

    #[test]
    fn section_captions_fit_below_the_cover_on_short_screens() {
        let base = super::GridMetrics::default();
        assert_eq!(super::section_metrics(base, 640., 610.), base);
        let small = super::section_metrics(base, 536., 222.);
        let cover = small.cover_for(536., small.columns_for(536.));
        assert!(40. + small.pad_top + cover + small.caption <= 222.);
    }

    #[test]
    fn profile_links_and_release_selection_follow_sections_not_track_metadata() {
        let request = Request::Detail { id: "artist:1:album:9".into(), cursor: None };
        let super::Reply::Page(page) = request
            .reply(serde_json::json!({
                "heading":{"title":"First", "subtitle":"Rock"},
                "subject":{"kind":"artist","id":"artist:1:album:9","title":"First"},
                "sections":[
                    {"start":0,"layout":"rows","title":"Tracks"},
                    {"start":2,"layout":"grid","title":"Albums"},
                    {"start":3,"layout":"grid","title":"Singles"}
                ],
                "links":[{"title":"Singles","id":"singles:1"},{"title":"Tracks","id":"songs:1"}],
                "items":[
                    {"kind":"track","id":"song:1","title":"Song","album_id":"album:9","play":true},
                    {"kind":"track","id":"song:2","title":"Song two","play":true},
                    {"kind":"album","id":"album:2","title":"Second","open":true},
                    {"kind":"album","id":"album:9","title":"Ninth","open":true}
                ]
            }))
            .unwrap()
        else {
            panic!()
        };
        let mut loc = Location { request, page: *page, cursor: 1, native: Default::default() };
        assert_eq!(loc.section_link(0), Some("songs:1"));
        assert_eq!(loc.section_link(1), None);
        assert_eq!(loc.section_link(2), Some("singles:1"));
        assert_eq!(loc.adjacent_section(super::Vertical::Down), Some(2));
        assert_eq!(super::release_index(&loc.page, "album:404"), None);
        loc.cursor = super::release_index(&loc.page, "album:9").unwrap();
        assert_eq!(loc.cursor, 3);
        assert_eq!(loc.scroll_index(), 2);
        assert_eq!(loc.adjacent_section(super::Vertical::Up), Some(2));
        loc.page.subject = None;
        assert_eq!(super::release_index(&loc.page, "album:9"), None);
    }

    #[test]
    fn grid_and_panel_play_the_same_release_on_shift_enter() {
        use honeyamp_core::keymap::{Context, KeyMatch, Keymap};
        let map = Keymap::default();
        for context in [Context::Grid, Context::Album] {
            use honeyamp_core::keys::{Key, KeyStroke, Modifiers};
            assert_eq!(map.lookup(context, &[KeyStroke::plain(Key::Char('A'))]), KeyMatch::None);
            let key = KeyStroke::new(Modifiers { shift: true, ..Default::default() }, Key::Enter);
            let KeyMatch::Command(cmd) = map.lookup(context, &[key]) else { panic!("missing Shift+Enter") };
            assert_eq!(super::source_binding(cmd), &Command::PlayAlbum);
        }
    }

    #[test]
    fn streaming_tabs_only_include_the_active_provider() {
        let b = browser();
        let tabs = tab_names(b.descriptor.as_ref().unwrap());
        assert_eq!(tabs.len(), 2);
        assert_eq!(tabs[0].as_ref(), "Artists");
        assert_eq!(tabs[1].as_ref(), tr("app-playlists"));
    }

    #[test]
    fn clearing_catalog_invalidates_the_query_but_not_ordinary_pagination() {
        let mut b = browser();
        let started = b.generation;
        b.in_flight = Some(b.generation);
        b.cancel_catalog();
        assert_eq!(b.generation, started);
        b.catalog_pending = true;
        b.pending = Some((Request::Search { query: "night".into(), cursor: None }, None));
        b.cancel_catalog();
        assert_ne!(b.generation, started);
        assert!(b.pending.is_none());
        assert!(!b.catalog_pending);
        assert!(b.in_flight.is_some());
    }

    #[test]
    fn cancelling_a_request_frees_the_same_row_before_the_worker_returns() {
        let mut b = browser();
        let mut loc = location(1);
        loc.page = serde_json::from_value(serde_json::json!({"items":[
            {"kind":"track", "id":"a", "title":"One"}, {"kind":"track", "id":"b", "title":"Two"}
        ]}))
        .unwrap();
        let key = loc.row_key(1);
        b.current = Some(loc);
        b.in_flight = Some(b.generation);
        assert!(!b.accepts_row(1, key));
        b.cancel_requests();
        assert!(b.in_flight.is_some());
        assert!(b.accepts_row(1, key));
        assert!(!b.accepts_row(2, key));
        assert!(!b.accepts_row(1, (key.0 + 1, None)));
        assert!(!b.accepts_row(1, (key.0, Some(0))));
        b.pending = Some((Request::Detail { id: "other".into(), cursor: None }, None));
        assert!(!b.accepts_row(1, key));
    }

    #[test]
    fn cancelling_a_request_also_clears_the_action_waiting_for_the_next_page() {
        let mut b = browser();
        let mut page = location(1);
        page.native.after_load = Some((1, Command::PlayNext));
        b.current = Some(page);
        b.cancel_requests();
        assert!(b.current.unwrap().native.after_load.is_none());
    }

    #[test]
    fn playback_order_stops_play_waiting_for_a_page_without_leaving_the_source() {
        let mut order = crate::api::PlaylistOrder::default();
        let mut b = browser();
        let mut page = location(1);
        page.native.after_load = Some((1, Command::Activate));
        b.current = Some(page);
        b.playback = Some(order.begin(None));
        b.resolving = true;
        assert!(b.resolving());
        order.interrupt(false);
        assert!(!b.resolving());
        assert!(b.discard_superseded_playback());
        assert!(b.active);
        assert!(b.current.unwrap().native.after_load.is_none());
    }

    #[test]
    fn playback_order_keeps_enqueues_after_a_jump_but_not_queue_clear() {
        let mut order = crate::api::PlaylistOrder::default();
        let mut b = browser();
        b.pending = Some((Request::Resolve { id: "track".into() }, Some(Command::PlayNext)));
        b.playback = Some(order.begin(Some(super::Placement::Next)));
        order.interrupt(false);
        assert!(!b.discard_superseded_playback());
        assert!(b.pending.is_some());
        order.interrupt(true);
        assert!(b.discard_superseded_playback());
        assert!(b.pending.is_none());
    }

    #[test]
    fn leaving_invalidates_a_running_request_and_discards_queued_playback() {
        let mut b = browser();
        let started = b.generation;
        b.release = Some(("artist:1".into(), "album:2".into()));
        b.pending = Some((Request::Resolve { id: "track".into() }, Some(Command::PlayNext)));
        b.cancel_requests();
        assert_ne!(started, b.generation);
        assert!(b.pending.is_none());
        assert!(b.release.is_none());
    }
}
