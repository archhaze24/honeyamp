//! Provider search has its own result identities. Never send these to the local player.
mod actions;
mod offline;

use super::*;
use crate::api::{self, ServicePlayback, SourceId};
use crate::main_window::key_sheet::ServiceKeys;
pub(super) use crate::main_window::source::shortcuts::related;
use crate::main_window::source::shortcuts::{export_menu, export_shortcut, exportable};
use actions::{Actions, ResultAction};
use honeyamp_i18n::tr;
use honeyamp_plugins::source::{Item, Kind, Page, Reply, Request, search_actions};
use honeyamp_search::{fold, list_readings};
pub(super) use offline::offline_shortcut;
use search_popup::{SearchMeta, SearchRow, SearchSection};
use std::collections::HashSet;
use std::time::Duration;

const COLLECTION_LIMIT: usize = 12;
const PAGE_LIMIT: usize = 128;

#[derive(PartialEq, Eq)]
enum Update {
    Query,
    Collection,
    Catalog,
    Playback,
}

struct Collection {
    next: Option<Request>,
    seen: HashSet<String>,
    liked: Option<Box<Page>>,
}

impl Collection {
    fn new(request: Request) -> Self {
        Self { next: Some(request), seen: HashSet::new(), liked: None }
    }

    fn advance(&mut self, page: &Page) {
        if let Some(liked) = &mut self.liked {
            liked.items.extend_from_slice(&page.items);
            liked.next_cursor.clone_from(&page.next_cursor);
        }
        let Some(token) = page.next_cursor.as_ref().filter(|token| self.seen.insert((*token).clone())) else {
            self.next = None;
            return;
        };
        if let Some(Request::Search { cursor, .. } | Request::Browse { cursor, .. }) = &mut self.next {
            *cursor = Some(token.clone());
        }
    }

    fn cached(&mut self, pages: Vec<(Request, Box<Page>)>) -> Vec<Indexed> {
        let mut batch = Vec::new();
        for (req, page) in pages {
            if self.next.as_ref() != Some(&req) {
                break;
            }
            self.advance(&page);
            batch.extend(page.items.into_iter().map(Indexed::new));
        }
        batch
    }
}

pub(super) struct Service {
    source: SourceId,
    session: Option<u64>,
    offline: bool,
    search_actions: search_actions::Overrides,
    playback: ServicePlayback,
    palette_hit: Option<u64>,
    index: Vec<Indexed>,
    scanned: usize,
    ranked: Vec<usize>,
    ready: async_channel::Receiver<()>,
    indexing: bool,
    catalog_done: bool,
    catalog_error: bool,
    searchable: bool,
    index_job: Option<Task<()>>,
    catalog_job: Option<Task<()>>,
    covers: Option<Task<()>>,
    attempted: HashSet<u64>,
    saved_art: HashSet<String>,
    hits: Vec<Item>,
    // Display order is independent of identity. Even an item first found in
    // the catalog keeps its ID when a later collection page includes it.
    personal: Vec<usize>,
    pub(super) hold_order: bool,
    next_id: u64,
    ids: Vec<u64>,
    previous: Vec<(Item, u64)>,
    catalog: Vec<usize>,
    groups: Vec<(Kind, Vec<usize>)>,
}

struct Indexed {
    item: Item,
    text: String,
    title_len: usize,
}

impl Indexed {
    fn new(item: Item) -> Self {
        let mut text = fold(&item.title);
        let title_len = text.len();
        if let Some(sub) = &item.subtitle {
            text.push(' ');
            text.push_str(&fold(sub));
        }
        Self { item, text, title_len }
    }
}

fn collection_matches(
    index: &[Indexed],
    readings: &[String],
    hold_order: bool,
    scanned: usize,
    matches: &mut Vec<usize>,
) {
    rank_matches(index, readings, hold_order, scanned, matches);
    // A later page can displace an old match but cannot promote a discarded one.
    let mut unique: Vec<usize> = Vec::new();
    for &i in matches.iter() {
        let item = &index[i].item;
        if !unique.iter().any(|&j| index[j].item.kind == item.kind && index[j].item.id == item.id) {
            unique.push(i);
            if unique.len() == COLLECTION_LIMIT {
                break;
            }
        }
    }
    *matches = unique;
}

fn rank_matches(index: &[Indexed], readings: &[String], hold_order: bool, scanned: usize, matches: &mut Vec<usize>) {
    let words: Vec<Vec<_>> = readings.iter().map(|text| text.split_whitespace().collect()).collect();
    matches.extend(
        (scanned..index.len())
            .filter(|&i| words.iter().any(|reading| reading.iter().all(|word| index[i].text.contains(word)))),
    );
    if !hold_order && readings.iter().any(|text| !text.is_empty()) {
        matches.sort_by_cached_key(|&i| {
            let row = &index[i];
            best_rank(&row.text[..row.title_len], readings, row.item.kind, true)
        });
    }
}

fn request(source: &SourceId, req: Request, cx: &mut App) -> Task<Option<Reply>> {
    let job = api::source_job(source.clone(), req, None, cx);
    cx.background_spawn(async move { job().ok() })
}

fn permits_action(item: &Item, action: &str) -> bool {
    item.allows_action(action) && (!matches!(action, "like" | "unlike") || like_action(item) == Some(action))
}

// A catalog can offer an item action without a detail page or a playback provider.
// The descriptor has already dropped actions missing from the source manifest.
fn accessible(item: &Item, rules: &search_actions::Overrides) -> bool {
    if item.open || (item.play && item.kind == Kind::Track) {
        return true;
    }
    matches!(
        rules.get(item.kind).and_then(|rule| rule.primary.as_ref()),
        Some(search_actions::Action::Item(id)) if permits_action(item, id)
    )
}

fn like_action(item: &Item) -> Option<&'static str> {
    let action = if item.liked == Some(true) { "unlike" } else { "like" };
    item.actions.as_ref()?.iter().any(|id| id == action).then_some(action)
}

fn open_id(item: &Item) -> Option<&str> {
    if item.open { Some(&item.id) } else { item.album_id.as_deref() }
}

fn category(kind: Kind) -> &'static str {
    match kind {
        Kind::Artist => "app-artists",
        Kind::Album => "app-albums",
        Kind::Track => "app-tracks",
        Kind::Playlist => "app-playlists",
        Kind::Station => "plugins-radio-title",
        Kind::Collection => "source-catalog",
    }
}

fn rank(title: &str, query: &str, kind: Kind, personal: bool) -> (bool, bool, bool, bool, bool) {
    let exact = !query.is_empty() && title == query;
    (!personal, !(exact && kind == Kind::Album), !exact, !title.starts_with(query), !title.contains(query))
}

fn best_rank(title: &str, readings: &[String], kind: Kind, personal: bool) -> (bool, bool, bool, bool, bool) {
    readings.iter().map(|query| rank(title, query, kind, personal)).min().expect("list_readings includes the query")
}

fn kind_label(kind: Kind) -> &'static str {
    tr(match kind {
        Kind::Artist => "app-artist",
        Kind::Album => "app-album",
        Kind::Track => "app-track",
        Kind::Playlist => "queue-playlist",
        Kind::Station => "plugins-radio-title",
        Kind::Collection => "app-collection",
    })
}

fn append_catalog(
    hits: &mut Vec<Item>,
    items: impl IntoIterator<Item = Item>,
    rules: &search_actions::Overrides,
) -> Vec<usize> {
    let mut catalog = Vec::new();
    for item in items.into_iter().filter(|item| accessible(item, rules)) {
        let index = if let Some(index) = hits.iter().position(|old| old.kind == item.kind && old.id == item.id) {
            // The on-disk liked index deliberately omits artwork URLs.
            if hits[index].artwork.is_none() {
                hits[index].artwork = item.artwork;
            }
            index
        } else {
            hits.push(item);
            hits.len() - 1
        };
        if !catalog.contains(&index) {
            catalog.push(index);
        }
    }
    catalog
}

fn include_personal<'a>(
    hits: &mut Vec<Item>,
    personal: &mut Vec<usize>,
    candidates: impl Iterator<Item = &'a Item>,
    hold_order: bool,
) {
    for item in candidates {
        if personal.len() >= COLLECTION_LIMIT {
            break;
        }
        let index = match hits.iter().position(|old| old.id == item.id && old.kind == item.kind) {
            // Keep the current ranking after keyboard navigation.
            Some(_) if hold_order => continue,
            Some(index) => index,
            None => {
                hits.push(item.clone());
                hits.len() - 1
            }
        };
        if !personal.contains(&index) {
            personal.push(index);
        }
    }
}

fn group_results(
    groups: &mut Vec<(Kind, Vec<usize>)>,
    hits: &[Item],
    personal: &[usize],
    catalog: &[usize],
    readings: &[String],
    hold_order: bool,
) {
    let mut order = personal.to_vec();
    order.extend(catalog.iter().copied().filter(|i| !personal.contains(i)));
    // Once a collection result leads, keep it under Enter even if a later
    // page contains another saved item with an exact title.
    let saved_first = groups.first().and_then(|(_, rows)| rows.first()).is_some_and(|i| personal.contains(i));
    if !hold_order && !saved_first {
        groups.clear();
        order.sort_by_cached_key(|&i| {
            let item = &hits[i];
            best_rank(&fold(&item.title), readings, item.kind, personal.contains(&i) || item.liked == Some(true))
        });
    } else if !hold_order {
        // A later page can displace a saved result even when the first row stays.
        // Keep its identity and position only if it still appears in either list.
        groups.retain_mut(|(_, rows)| {
            rows.retain(|i| order.contains(i));
            !rows.is_empty()
        });
    }
    // The best match sets the category order. Once the user navigates,
    // append within each category without moving any existing choice.
    for i in order {
        let kind = hits[i].kind;
        if let Some((_, group)) = groups.iter_mut().find(|(k, _)| *k == kind) {
            if !group.contains(&i) {
                group.push(i);
            }
        } else {
            groups.push((kind, vec![i]));
        }
    }
}

impl Service {
    fn collection(
        requested: SourceId,
        session: Option<u64>,
        described: async_channel::Sender<()>,
        cx: &mut Context<PopupWindow>,
    ) -> Task<()> {
        let describe = request(&requested, Request::Describe, cx);
        cx.spawn(async move |this, cx| {
            let mut descriptor = describe.await;
            if let Some(Reply::Descriptor(d)) = &mut descriptor {
                let Ok(Some(())) = this.update(cx, |this, cx| {
                    this.current_service(cx).filter(|s| s.source == requested && s.session == session)?;
                    let service = this.service.as_mut()?;
                    service.searchable = d.search;
                    service.search_actions = std::mem::take(&mut d.search_actions);
                    Some(())
                }) else {
                    return;
                };
            }
            drop(described);
            let mut scans = std::collections::VecDeque::new();
            if let Some(Reply::Descriptor(mut d)) = descriptor
                && let Some(query) = d.collection_query
            {
                scans.push_back(Collection::new(Request::Search { query, cursor: None }));
                if let Some(tab) = d.roles.remove("collection_tracks") {
                    let tracks = Collection::new(Request::Browse { tab, cursor: None });
                    // Validate the saved track index before waiting for albums and playlists.
                    if cx.update(|cx| app::state(cx).config.network.data_saver) {
                        scans.push_back(tracks);
                    } else {
                        scans.push_front(tracks);
                    }
                }
            }
            let mut remaining = PAGE_LIMIT;
            let mut save = None;
            'scans: while let Some(mut scan) = scans.pop_front() {
                while let Some(req) = scan.next.clone() {
                    if remaining == 0 {
                        break;
                    }
                    remaining -= 1;
                    let first = scan.seen.is_empty();
                    let tracks = matches!(req, Request::Browse { .. });
                    let Ok(Some(job)) = this.update(cx, |this, cx| {
                        let source = this.current_service(cx)?.source.clone();
                        Some(request(&source, req, cx))
                    }) else {
                        return;
                    };
                    let Some(Reply::Page(page)) = job.await else { break 'scans };
                    let Ok(Some(read)) = this.update(cx, |this, cx| {
                        let source = this.current_service(cx)?.source.clone();
                        scan.advance(&page);
                        if app::state(cx).config.network.data_saver && !page.items.is_empty() {
                            remaining = 0;
                        }
                        let read = scan
                            .next
                            .clone()
                            .filter(|_| first && remaining > 0)
                            .map(|req| api::cached_list(source, req, &page, cx));
                        if read.is_some() && !page.queue_ids.is_empty() {
                            scan.liked = Some(page.clone());
                        }
                        this.extend_collection(page.items.into_iter().map(Indexed::new), cx);
                        Some(read)
                    }) else {
                        return;
                    };
                    if let Some(read) = read {
                        let (updated, batch, writer, count) = cx
                            .background_spawn(async move {
                                let (mut pages, writer) = read();
                                pages.truncate(remaining);
                                if writer.is_none() {
                                    scan.liked = None;
                                }
                                let count = pages.len();
                                let batch = scan.cached(pages);
                                (scan, batch, writer, count)
                            })
                            .await;
                        scan = updated;
                        remaining -= count;
                        if tracks {
                            save = writer;
                        }
                        if !batch.is_empty() {
                            let _ = this.update(cx, |this, cx| this.extend_collection(batch, cx));
                        }
                    }
                    // Alternate cold pages so a large collection cannot starve the other results.
                    if scan.next.is_some() && !scans.is_empty() && remaining > 0 {
                        scans.push_back(scan);
                        continue 'scans;
                    }
                }
                if let Some(page) = scan.liked
                    && page.next_cursor.is_none()
                    && let Some(write) = save.take()
                {
                    cx.background_spawn(async move { write(*page) }).detach();
                }
            }
            let _ = this.update(cx, |this, cx| {
                if let Some(service) = &mut this.service {
                    service.indexing = false;
                }
                this.publish_service(Update::Collection, cx);
            });
        })
    }

    fn new(source: SourceId, offline: bool, cx: &mut Context<PopupWindow>) -> Self {
        let session = api::active_session(&source, cx);
        let (described, ready) = async_channel::bounded(1);
        let job = if offline {
            offline::load(source.clone(), session, cx)
        } else {
            Self::collection(source.clone(), session, described, cx)
        };
        Self {
            source,
            session,
            offline,
            search_actions: Default::default(),
            playback: ServicePlayback::default(),
            palette_hit: None,
            index: Vec::new(),
            scanned: 0,
            ranked: Vec::new(),
            ready,
            indexing: true,
            catalog_done: false,
            catalog_error: false,
            searchable: offline,
            index_job: Some(job),
            catalog_job: None,
            hits: Vec::new(),
            personal: Vec::new(),
            hold_order: false,
            next_id: 1,
            ids: Vec::new(),
            previous: Vec::new(),
            catalog: Vec::new(),
            groups: Vec::new(),
            covers: None,
            attempted: HashSet::new(),
            saved_art: HashSet::new(),
        }
    }

    // Stop requesting pages during the closing animation, before a tab switch
    // starts its own requests. Keep row IDs until the window is gone.
    pub(super) fn retire(&mut self) {
        self.index_job = None;
        self.catalog_job = None;
        self.covers = None;
    }

    fn collect(&mut self, query: &str) {
        let readings = list_readings(query.trim());
        if self.offline {
            self.collect_offline(&readings);
            return;
        }
        if self.scanned < self.index.len() {
            collection_matches(&self.index, &readings, self.hold_order, self.scanned, &mut self.ranked);
            self.scanned = self.index.len();
        }
        if !self.hold_order {
            self.personal.clear();
        }
        include_personal(
            &mut self.hits,
            &mut self.personal,
            self.ranked.iter().map(|&i| &self.index[i].item),
            self.hold_order,
        );
        for item in &self.hits[self.ids.len()..] {
            let id = self
                .previous
                .iter()
                .find(|(old, _)| old.kind == item.kind && old.id == item.id && old.artwork == item.artwork)
                .map(|(_, id)| *id)
                .unwrap_or_else(|| {
                    let id = self.next_id;
                    self.next_id += 1;
                    id
                });
            self.ids.push(id);
        }
        group_results(&mut self.groups, &self.hits, &self.personal, &self.catalog, &readings, self.hold_order);
    }

    fn hit(&self, id: u64) -> Option<&Item> {
        self.item_at(self.ids.iter().position(|&candidate| candidate == id)?)
    }

    fn item_at(&self, index: usize) -> Option<&Item> {
        if self.offline { self.index.get(index).map(|row| &row.item) } else { self.hits.get(index) }
    }

    fn playback_target(&self, cx: &App) -> ServicePlayback {
        let target = api::service_playback(&self.source, cx);
        if self.offline { offline::local_target(target) } else { target }
    }

    fn actions(&self, cx: &App) -> Actions<'_> {
        Actions {
            source: &self.source.0,
            playback: self.playback_target(cx),
            track_radio: !self.offline && api::TrackStation::available(&self.source, cx),
            rules: &self.search_actions,
            declared: api::item_actions(&self.source, cx),
        }
    }

    fn sections(&self, actions: &Actions<'_>) -> Vec<SearchSection> {
        let mut sections = Vec::new();
        for (kind, range) in &self.groups {
            let label = category(*kind);
            let rows: Vec<_> = range
                .iter()
                .filter_map(|&index| {
                    let item = self.item_at(index)?;
                    let primary = actions.command(item, &Command::Activate)?;
                    let label = item
                        .duration_ms
                        .map(|ms| honeyamp_ui::format::duration_seconds(ms / 1000))
                        .unwrap_or_else(|| kind_label(item.kind).into())
                        .into();
                    Some(SearchRow {
                        id: self.ids[index],
                        title: item.title.clone().into(),
                        explicit: item.explicit,
                        subtitle: item.subtitle.clone().unwrap_or_default().into(),
                        matches: Vec::new(),
                        meta: if actions.playback.supports(item, &Command::QueueAdd) {
                            SearchMeta::Text(label)
                        } else {
                            SearchMeta::OpenOnly(label)
                        },
                        action: primary.label(item),
                        round: item.kind == Kind::Artist,
                        colors: honeyamp_ui::album_grid::fallback_colors(self.ids[index] as usize),
                        missing_cover: item.artwork.is_none() && !self.saved_art.contains(&item.id),
                        artist_picture: None,
                        covers: Vec::new(),
                        stacked: false,
                    })
                })
                .collect();
            if !rows.is_empty() {
                sections.push(SearchSection { title: tr(label).into(), count: rows.len().to_string().into(), rows });
            }
        }
        sections
    }
}

impl PopupWindow {
    fn extend_collection(&mut self, batch: impl IntoIterator<Item = Indexed>, cx: &mut Context<Self>) {
        let Some(service) = self.service.as_mut() else { return };
        service.index.extend(batch.into_iter().filter(|row| accessible(&row.item, &service.search_actions)));
        self.publish_service(Update::Collection, cx);
    }

    pub(super) fn current_service(&self, cx: &App) -> Option<&Service> {
        self.scope.check(cx).ok()?;
        self.service.as_ref().filter(|s| {
            s.index_job.is_some()
                && Some(&s.source) == api::active_library(cx).as_ref()
                && s.session.is_some()
                && s.session == api::active_session(&s.source, cx)
        })
    }

    pub(super) fn refresh_service_playback(&mut self, cx: &mut Context<Self>) {
        if let Some(service) = self.current_service(cx)
            && service.playback != service.playback_target(cx)
        {
            self.dismiss_context_menu(cx);
            if let Some(mut palette) = self.palette.take() {
                self.configure_service_palette(&mut palette, cx);
                self.palette = Some(palette);
            } else {
                self.publish_service(Update::Playback, cx);
            }
        }
    }

    fn reset_service(&mut self, source: SourceId, offline: bool, cx: &mut Context<Self>) {
        // A click from the last frame must never resolve to a different source's row.
        let next_id = self.service.as_ref().map_or(1, |s| s.next_id);
        self.result_actions = None;
        self.popup.update(cx, |popup, cx| popup.service_results(Vec::new(), "", true, cx));
        let mut service = Service::new(source, offline, cx);
        service.next_id = next_id;
        self.service = Some(service);
    }

    pub(super) fn service_search(&mut self, source: SourceId, cx: &mut Context<Self>) {
        if self.current_service(cx).is_none() {
            let offline = api::offline::supported(&source, cx) && !setup::plugin_network(cx).allowed();
            self.reset_service(source, offline, cx);
        } else if self.current_service(cx).is_some_and(|s| s.offline && !s.searchable && !s.indexing) {
            self.reset_service(source, true, cx);
        }
        let Some(service) = self.service.as_mut() else { return };
        service.palette_hit = None;
        if !service.hits.is_empty() {
            service.previous = service.hits.drain(..).zip(service.ids.drain(..)).collect();
        }
        service.groups.clear();
        service.scanned = 0;
        service.ranked.clear();
        service.catalog.clear();
        service.personal.clear();
        service.hold_order = false;
        service.catalog_done = service.offline || self.query.trim().is_empty();
        service.catalog_error = false;
        service.catalog_job = None;
        service.covers = None;
        service.attempted.clear();
        let query = self.query.trim().to_owned();
        if !service.catalog_done {
            let delay = if crate::app::state(cx).config.network.data_saver { 550 } else { 180 };
            let ready = service.ready.clone();
            service.catalog_job = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_millis(delay)).await;
                // Start the catalog request as soon as the provider advertises search.
                let _ = ready.recv().await;
                let Ok(Some(job)) = this.update(cx, |this, cx| {
                    let service = this.current_service(cx).filter(|s| s.searchable)?;
                    Some(request(&service.source, Request::Search { query, cursor: None }, cx))
                }) else {
                    return;
                };
                let result = job.await;
                // Allow a cold first page to arrive without waiting on the entire collection.
                if this
                    .update(cx, |this, cx| {
                        this.current_service(cx).is_some_and(|s| s.indexing && s.personal.is_empty())
                    })
                    .unwrap_or(false)
                {
                    cx.background_executor().timer(Duration::from_millis(120)).await;
                }
                let _ = this.update(cx, |this, cx| {
                    if this.current_service(cx).is_none() || this.palette.is_some() || this.is_hiding() {
                        return;
                    }
                    let Some(service) = this.service.as_mut() else { return };
                    service.catalog_done = true;
                    if let Some(Reply::Page(page)) = result {
                        service.catalog = append_catalog(&mut service.hits, page.items, &service.search_actions);
                    } else {
                        service.catalog_error = true;
                    }
                    this.publish_service(Update::Catalog, cx);
                });
            }));
        }
        self.publish_service(Update::Query, cx);
    }

    fn publish_service(&mut self, update: Update, cx: &mut Context<Self>) {
        if self.current_service(cx).is_none() || self.palette.is_some() || self.is_hiding() {
            return;
        }
        let Some(service) = self.service.as_mut() else { return };
        let previous = service.groups.clone();
        service.collect(&self.query);
        // Most collection pages add no visible matches. Leave the current
        // highlight, cover requests and scroll animation alone in that case.
        if update == Update::Collection && !service.catalog_error && !previous.is_empty() && previous == service.groups
        {
            return;
        }
        let actions = service.actions(cx);
        let sections = service.sections(&actions);
        service.playback = actions.playback;
        let unavailable = service.ready.is_closed() && !service.searchable;
        let pending = !unavailable && sections.is_empty() && (service.indexing || !service.catalog_done);
        let summary = if unavailable && service.offline {
            if setup::plugin_network(cx).allowed() { tr("offline-unavailable") } else { tr("offline-retry") }
        } else if service.offline && !service.playback.resolver {
            tr("offline-unavailable")
        } else if unavailable {
            tr("app-unavailable")
        } else if service.catalog_error {
            tr("source-load-error")
        } else if sections.is_empty() && (service.offline || !self.query.trim().is_empty()) {
            tr("source-empty")
        } else {
            ""
        };
        self.popup.update(cx, |popup, cx| {
            if pending {
                popup.set_results_pending(true, cx);
            } else {
                popup.service_results(sections, summary, update == Update::Query, cx);
            }
        });
        self.refresh_related(cx);
    }

    pub(super) fn service_covers(&mut self, ids: &[u64], cx: &mut Context<Self>) {
        let online = crate::main_window::setup::plugin_network(cx);
        let Some(current) = self.current_service(cx) else { return };
        if current.offline {
            self.offline_covers(ids, cx);
            return;
        }
        if !online.allowed() {
            return;
        }
        let Some(service) = self.service.as_mut() else { return };
        let source = service.source.clone();
        let wanted: Vec<_> = ids
            .iter()
            .filter_map(|&id| {
                let row = service.hit(id)?;
                if service.attempted.contains(&id)
                    || self.popup.read(cx).result(id).is_some_and(|r| !r.covers.is_empty())
                {
                    return None;
                }
                Some((id, row.artwork.clone()?))
            })
            .collect();
        service.covers = Some(cx.spawn(async move |this, cx| {
            for (id, url) in wanted {
                let source = source.clone();
                let allowed = online.clone();
                let result = cx
                    .background_spawn(async move {
                        crate::main_window::source::artwork::fetch(
                            &source,
                            &url,
                            64,
                            || allowed.allowed(),
                            allowed.server(&source.0),
                        )
                    })
                    .await;
                let Ok(image) = result else { break };
                if this
                    .update(cx, |this, cx| {
                        if !online.allowed() || this.current_service(cx).is_none() {
                            return;
                        }
                        let Some(service) = this.service.as_mut() else { return };
                        service.attempted.insert(id);
                        if let Some(image) = image {
                            this.popup.update(cx, |popup, cx| popup.service_cover(id, image, cx));
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        }));
    }

    pub(super) fn service_selection(&self, cx: &App) -> Option<&Item> {
        let service = self.current_service(cx)?;
        let id = self.popup.read(cx).selected_id()?;
        service.hit(id)
    }

    pub(super) fn service_hints(&self, cx: &App) -> (Option<gpui::SharedString>, bool, bool, bool) {
        let Some(service) = self.current_service(cx) else { return Default::default() };
        let Some(item) = self.popup.read(cx).selected_id().and_then(|id| service.hit(id)) else {
            return Default::default();
        };
        let actions = service.actions(cx);
        (
            actions.alternate(item).map(|action| action.label(item)),
            actions.supports(Some(item), &Command::QueueAdd),
            actions.supports(Some(item), &Command::PlayNext),
            actions.supports(Some(item), &Command::ShowInWindow(None)),
        )
    }

    pub(super) fn configure_service_palette(&mut self, opened: &mut Palette, cx: &mut Context<Self>) {
        // Opening the palette removes the visible rows. Switching between commands
        // and key help must keep the original selection until search resumes.
        let refreshing = self.popup.read(cx).in_command_mode();
        let Some(service) = &mut self.service else { return };
        if !refreshing {
            service.palette_hit = self.popup.read(cx).selected_id();
        }
        service.playback = service.playback_target(cx);
        let Some(service) = self.current_service(cx) else { return };
        let item = service.palette_hit.and_then(|id| service.hit(id));
        if !service.offline && opened.track_station.is_none() {
            opened.track_station = item.and_then(|item| api::TrackStation::for_item(&service.source, item, cx));
        }
        let actions = service.actions(cx);
        let mut keys = ServiceKeys::from(app::state(cx).config.keymap.clone());
        let export = !service.offline && api::mp3_export_folder(&service.source, cx).is_some();
        actions.filter_keys(&mut keys.map, item, export);
        if opened.mode() == PaletteMode::Commands {
            opened.hide_unavailable(|cmd| {
                !matches!(cmd, Command::Download | Command::CopyFile) && actions.supports(item, cmd)
            });
        }
        let mut unavailable = Vec::new();
        for (id, label) in &actions.declared {
            let command = Command::Plugin { id: service.source.0.clone(), action: id.clone() };
            if actions.supports(item, &command) {
                keys.search_labels.push((command, label.clone().into()));
            } else {
                unavailable.push(command);
            }
        }
        if opened.mode() == PaletteMode::Commands {
            opened.hide_actions(unavailable);
        }
        if let Some(item) = item {
            for command in [Command::Activate, Command::PlayFromLine] {
                if let Some(action) = actions.command(item, &command) {
                    keys.search_labels.push((command, action.label(item)));
                }
            }
        }
        if refreshing {
            let text = self.popup.read(cx).input().read(cx).text().to_string();
            opened.refresh_search_keys(keys, &text, cx);
        } else {
            opened.service_keys(keys, cx);
        }
    }

    pub(super) fn is_service_item_command(&self, command: &Command, cx: &App) -> bool {
        let Some(service) = &self.service else { return false };
        match command {
            Command::Like | Command::TrackWave => true,
            Command::Plugin { id, action } if id == &service.source.0 => {
                self.current_service(cx).is_none() || service.actions(cx).owns(id, action)
            }
            _ => false,
        }
    }

    pub(super) fn run_service_palette_command(
        &mut self,
        command: &Command,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if *command == Command::TrackWave {
            let station = self
                .current_service(cx)
                .filter(|s| !s.offline)
                .and_then(|_| self.palette.as_ref()?.track_station.clone());
            if station.is_some_and(|station| station.start(cx)) {
                palette::remember(command, cx);
                self.hide(window, cx);
            } else if let Some(current) = &mut self.palette {
                current.set_message(PaletteHint::Error(tr("app-unavailable").into()));
                self.show_palette(cx);
            }
            return true;
        }
        let Some(service) = &self.service else { return false };
        if !matches!(command, Command::Activate | Command::PlayFromLine | Command::QueueAdd | Command::PlayNext)
            && !self.is_service_item_command(command, cx)
        {
            return false;
        }
        let id = service.palette_hit;
        if id.is_some_and(|id| self.run_service_command(id, command, None, cx)) {
            palette::remember(command, cx);
            self.hide(window, cx);
        } else if let Some(current) = &mut self.palette {
            current.set_message(PaletteHint::Error(tr("app-unavailable").into()));
            self.show_palette(cx);
        }
        true
    }

    pub(super) fn export_selection(&mut self, save: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(service) = self.current_service(cx).filter(|s| !s.offline) else { return };
        let Some(item) = self.service_selection(cx) else { return };
        if let Some(items) = export_shortcut(&service.source, item, save, window, cx)
            && let Some((id, position)) = self.popup.read(cx).selected_menu_target()
        {
            self.present_result_menu(id, true, super::ContextMenu::new(position, items), cx);
        }
    }

    pub(super) fn service_related(&mut self, id: u64, facet: Facet, cx: &mut Context<Self>) -> bool {
        let Some(service) = self.current_service(cx) else { return false };
        let Some(target) = service.hit(id).and_then(|item| related(item, facet)) else { return false };
        self.open_service_result(service.source.clone(), target.to_owned(), None, cx)
    }

    fn open_service_result(
        &mut self,
        source: SourceId,
        id: String,
        artist: Option<String>,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.can_open_result(cx) {
            return false;
        }
        let scope = self.scope;
        cx.defer(move |cx| {
            if scope.check(cx).is_ok() && api::active_library(cx).as_ref() == Some(&source) {
                let opened = dispatch::open_target(Some(player::LinkTarget::Source(source, id, artist)), cx);
                dispatch::finish(opened, cx, |result, cx| dispatch::report(result, dispatch::Origin::Popup, cx));
            }
        });
        true
    }

    pub(super) fn service_menu(&self, id: u64, cx: &Context<Self>) -> Option<(&'static str, Vec<MenuItem>)> {
        let service = self.current_service(cx)?;
        let item = service.hit(id)?;
        let actions = service.actions(cx);
        let primary = actions.command(item, &Command::Activate)?;
        let secondary = actions.alternate(item);
        let action = |label: gpui::SharedString, command: Command| {
            let expected = actions.command(item, &command).map(ResultAction::intent);
            let hint = mouse::shortcut_hint(cx, KeyContext::Search, &command);
            let host = cx.weak_entity();
            MenuItem::new(label, hint, move |window, cx| {
                let _ = host.update(cx, |popup, cx| {
                    if popup.is_hiding() || popup.menu_result != Some(id) || popup.popup.read(cx).result(id).is_none() {
                        return;
                    }
                    let done = match &command {
                        Command::ShowInWindow(Some(facet)) => popup.service_related(id, *facet, cx),
                        _ => popup.run_service_command(id, &command, expected.as_ref(), cx),
                    };
                    if done {
                        popup.hide(window, cx);
                    }
                });
            })
        };
        let mut items = vec![action(primary.label(item), Command::Activate)];
        if let Some(secondary) = secondary {
            items.push(action(secondary.label(item), Command::PlayFromLine));
        }
        if actions.playback.supports(item, &Command::PlayNext) {
            items.push(action(tr("app-play-next").into(), Command::PlayNext));
        }
        if actions.playback.supports(item, &Command::QueueAdd) {
            items.push(action(tr("app-enqueue").into(), Command::QueueAdd));
        }
        if actions.supports(Some(item), &Command::TrackWave) {
            items.push(action(tr("command-track-wave").into(), Command::TrackWave));
        }
        for (name, _) in &actions.declared {
            let Some(extra) = actions.item(item, name) else { continue };
            if extra == primary || Some(extra) == secondary {
                continue;
            }
            let command = if like_action(item) == Some(name) {
                Command::Like
            } else {
                Command::Plugin { id: service.source.0.clone(), action: name.clone() }
            };
            items.push(action(extra.label(item), command));
        }
        for (facet, label) in
            [(None, "app-window"), (Some(Facet::Album), "app-show-album"), (Some(Facet::Artist), "app-show-artist")]
        {
            let command = Command::ShowInWindow(facet);
            if matches!((item.kind, facet), (Kind::Album, Some(Facet::Album)) | (Kind::Artist, Some(Facet::Artist))) {
                continue;
            }
            if actions.supports(Some(item), &command) {
                items.push(action(tr(label).into(), command));
            }
        }
        if !service.offline {
            items.extend(export_menu(&service.source, item, cx));
        }
        Some((kind_label(item.kind), items))
    }

    pub(super) fn activate_service(&mut self, id: u64, choice: SearchChoice, cx: &mut Context<Self>) -> bool {
        let command = match choice {
            SearchChoice::Play => Command::Activate,
            SearchChoice::PlayFromLine => Command::PlayFromLine,
            SearchChoice::PlayNext => Command::PlayNext,
            SearchChoice::Enqueue => Command::QueueAdd,
            SearchChoice::ShowInWindow => Command::ShowInWindow(None),
        };
        self.run_service_command(id, &command, None, cx)
    }

    pub(super) fn run_service_command(
        &mut self,
        id: u64,
        command: &Command,
        expected: Option<&search_actions::Action>,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(service) = self.current_service(cx) else { return false };
        if self.palette.is_some() && service.palette_hit != Some(id)
            || self.palette.is_none() && self.popup.read(cx).result(id).is_none()
        {
            return false;
        }
        let Some(item) = service.hit(id) else { return false };
        let actions = service.actions(cx);
        if *command == Command::TrackWave {
            return actions.supports(Some(item), command)
                && api::TrackStation::for_item(&service.source, item, cx).is_some_and(|station| station.start(cx));
        }
        let Some(action) = actions.command(item, command) else { return false };
        if expected.is_some_and(|expected| action.intent() != *expected) {
            return false;
        }
        match action {
            ResultAction::Play(placement) if service.offline => {
                offline::play(service.source.clone(), item.clone(), placement, cx);
            }
            ResultAction::Play(placement) => {
                api::play_service_hit(service.source.clone(), item.clone(), placement, cx);
            }
            ResultAction::Open(id) => {
                let artist = (item.kind == Kind::Album).then(|| item.artist_id.clone()).flatten();
                return self.open_service_result(service.source.clone(), id.to_owned(), artist, cx);
            }
            ResultAction::Item(name, _) => {
                if let Err(error) = api::subject_action(&service.source, item.clone(), name, cx) {
                    let message = ToastText::Error(sentence(&error).into());
                    ToastSlot::show(self, |this| &mut this.toast, message, STATE_TIME, cx);
                    return false;
                }
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const RESOLVER: ServicePlayback = ServicePlayback { resolver: true, external: false, other_device: false };
    const DEVICE: ServicePlayback = ServicePlayback { resolver: false, external: true, other_device: false };

    fn track(id: &str) -> Item {
        serde_json::from_value(json!({
            "id": id, "kind": "track", "title": "Синий свет", "subtitle": "Night Sky", "play": true
        }))
        .unwrap()
    }

    #[test]
    fn cached_collection_stops_at_the_end_or_a_repeated_cursor() {
        let page = |cursor: Option<&str>| -> Page {
            serde_json::from_value(json!({"items":[track("one")],"next_cursor":cursor})).unwrap()
        };
        let mut collection = Collection::new(Request::Search { query: "saved".into(), cursor: None });
        collection.advance(&page(Some("a")));
        let req = Request::Search { query: "saved".into(), cursor: Some("a".into()) };
        let hits = collection.cached(vec![(req, Box::new(page(None)))]);
        assert_eq!(hits.len(), 1);
        assert!(collection.next.is_none());
        let mut tracks = Collection::new(Request::Browse { tab: "liked".into(), cursor: None });
        tracks.advance(&page(Some("a")));
        assert_eq!(tracks.next, Some(Request::Browse { tab: "liked".into(), cursor: Some("a".into()) }));
        tracks.advance(&page(Some("a")));
        assert!(tracks.next.is_none());
    }

    fn actions(playback: ServicePlayback) -> Actions<'static> {
        static DEFAULTS: search_actions::Overrides = search_actions::Overrides(Vec::new());
        Actions { source: "music", playback, track_radio: false, rules: &DEFAULTS, declared: Vec::new() }
    }

    #[test]
    fn track_radio_never_replaces_play_or_accepts_locked_and_station_rows() {
        let mut service = actions(RESOLVER);
        let mut item = track("one");
        assert!(!service.supports(Some(&item), &Command::TrackWave));
        service.track_radio = true;
        assert!(service.supports(Some(&item), &Command::TrackWave));
        assert_eq!(service.command(&item, &Command::Activate), Some(ResultAction::Play(None)));
        assert!(!service.supports(None, &Command::TrackWave));
        item.play = false;
        item.open = true;
        assert!(!service.supports(Some(&item), &Command::TrackWave));
        item.play = true;
        item.radio_cursor = Some("old".into());
        assert!(!service.supports(Some(&item), &Command::TrackWave));
        item.kind = Kind::Album;
        item.radio_cursor = None;
        assert!(!service.supports(Some(&item), &Command::TrackWave));
    }

    #[test]
    fn a_station_requires_a_permitted_primary_item_action_in_popup_search() {
        let rules = serde_json::from_value(json!([{"kind":"station","primary":{"item":"visit"}}])).unwrap();
        let mut service =
            Actions { rules: &rules, declared: vec![("visit".into(), "Visit".into())], ..actions(RESOLVER) };
        let mut station = track("mix");
        station.kind = Kind::Station;
        station.radio_cursor = Some("start".into());
        station.actions = Some(vec!["visit".into()]);
        assert_eq!(kind_label(station.kind), tr("plugins-radio-title"));
        assert!(!accessible(&station, actions(RESOLVER).rules));
        assert_eq!(service.command(&station, &Command::Activate), Some(ResultAction::Item("visit", "Visit")));
        for action in [Command::PlayFromLine, Command::PlayNext, Command::QueueAdd, Command::TrackWave] {
            assert!(!service.supports(Some(&station), &action));
        }
        station.actions = Some(vec![]);
        assert!(!accessible(&station, &rules));
        station.actions = Some(vec!["visit".into()]);
        service.declared.clear();
        assert_eq!(service.command(&station, &Command::Activate), None);
    }

    #[test]
    fn artist_override_keeps_open_queue_and_next_independent_of_the_primary_action() {
        use ResultAction::{Open, Play};
        let rules = serde_json::from_value(json!([{"kind":"artist","primary":"open","secondary":"play"}])).unwrap();
        let mut actions = Actions { rules: &rules, ..actions(RESOLVER) };
        let mut artist = track("artist");
        artist.kind = Kind::Artist;
        artist.open = true;
        artist.play = false;
        assert_eq!(actions.command(&artist, &Command::Activate), Some(Open("artist")));
        assert_eq!(actions.command(&artist, &Command::PlayFromLine), Some(Play(None)));
        assert_eq!(actions.alternate(&artist).unwrap().label(&artist).as_ref(), tr("app-play-artist"));
        assert_eq!(actions.command(&artist, &Command::ShowInWindow(None)), Some(Open("artist")));
        assert_eq!(actions.command(&artist, &Command::PlayNext), Some(Play(Some(Placement::Next))));
        assert_eq!(actions.command(&artist, &Command::QueueAdd), Some(Play(Some(Placement::End))));
        assert_eq!(actions.command(&track("song"), &Command::Activate), Some(Play(None)));
        actions.playback = DEVICE;
        assert_eq!(actions.command(&artist, &Command::Activate), Some(Open("artist")));
        assert!(actions.alternate(&artist).is_none());
        assert!(!actions.supports(Some(&artist), &Command::PlayFromLine));
        assert_eq!(actions.command(&artist, &Command::PlayNext), None);
    }

    #[test]
    fn item_actions_require_a_declaration_and_a_grant_for_this_hit() {
        let rules = serde_json::from_value(json!([{"kind":"track","secondary":{"item":"radio"}}])).unwrap();
        let mut actions = Actions { rules: &rules, ..actions(RESOLVER) };
        let mut selected = track("chosen");
        selected.open = true;
        selected.actions = Some(vec!["radio".into()]);
        let radio = Command::Plugin { id: "music".into(), action: "radio".into() };
        let other = Command::Plugin { id: "other".into(), action: "radio".into() };
        assert_eq!(actions.alternate(&selected), Some(ResultAction::Open("chosen")));
        assert!(actions.command(&selected, &radio).is_none());
        actions.declared.push(("radio".into(), "Start radio".into()));
        let action = ResultAction::Item("radio", "Start radio");
        assert_eq!(actions.command(&selected, &Command::Activate), Some(ResultAction::Play(None)));
        assert_eq!(actions.alternate(&selected), Some(action));
        assert_eq!(actions.command(&selected, &radio), Some(action));
        assert_eq!(actions.command(&selected, &other), None);
        let mut denied = track("denied");
        denied.actions = Some(Vec::new());
        assert_eq!(actions.alternate(&denied), None);
        assert!(!actions.supports(Some(&denied), &radio));
        assert_eq!(actions.command(&denied, &radio), None);
        assert_eq!(actions.command(&denied, &Command::Activate), Some(ResultAction::Play(None)));
        actions.declared.clear();
        assert_ne!(actions.alternate(&selected).unwrap().intent(), action.intent());
    }

    #[test]
    fn item_shortcut_wins_a_remapped_key_only_while_the_item_allows_it() {
        let rules = serde_json::from_value(json!([{"kind":"track","primary":{"item":"radio"}}])).unwrap();
        let actions =
            Actions { rules: &rules, declared: vec![("radio".into(), "Start radio".into())], ..actions(RESOLVER) };
        let map = honeyamp_core::config::Config::from_toml(
            r#"[keymap.search]
"<Enter>" = "plugin music radio"
"<C-y>" = "activate"
"#,
        )
        .unwrap()
        .config
        .keymap;
        let mut item = track("one");
        let radio = Command::Plugin { id: "music".into(), action: "radio".into() };
        for allowed in [true, false] {
            item.actions = Some(if allowed { vec!["radio".into()] } else { Vec::new() });
            let mut keys = map.clone();
            actions.filter_keys(&mut keys, Some(&item), false);
            let hint = |command| shortcut_hint(&keys, KeyContext::Search, command, None);
            assert!(hint(Command::Activate).unwrap().modifiers.control);
            assert_eq!(hint(radio.clone()).is_some(), allowed);
            let primary = actions.command(&item, &Command::Activate);
            assert_eq!(matches!(primary, Some(ResultAction::Item("radio", _))), allowed);
        }
    }

    #[test]
    fn service_facets_require_a_page_or_a_link() {
        let mut item = track("one");
        let available = |i: &Item, facet| actions(RESOLVER).supports(Some(i), &Command::ShowInWindow(Some(facet)));
        assert!(!available(&item, Facet::Album));
        assert!(!available(&item, Facet::Artist));
        assert!(!actions(RESOLVER).supports(Some(&item), &Command::PlayFromLine));
        item.album_id = Some("album".into());
        item.artist_id = Some("artist".into());
        assert_eq!(related(&item, Facet::Album), Some("album"));
        assert_eq!(related(&item, Facet::Artist), Some("artist"));
        assert!(!available(&item, Facet::Year));
        assert!(!available(&item, Facet::Genre));
        item.open = true;
        item.kind = Kind::Album;
        assert_eq!(related(&item, Facet::Album), Some("one"));
        item.kind = Kind::Artist;
        assert_eq!(related(&item, Facet::Artist), Some("one"));
    }

    #[test]
    fn service_help_keeps_custom_bindings_only_for_available_actions() {
        let mut keys = honeyamp_core::config::Config::from_toml(
            r#"[keymap.search]
"<D-1>" = ""
"<C-y>" = "open-in-window album"
"<C-u>" = "like"
"#,
        )
        .unwrap()
        .config
        .keymap;
        let mut item = track("one");
        item.album_id = Some("album".into());
        actions(RESOLVER).filter_keys(&mut keys, Some(&item), false);
        let hint = |command| shortcut_hint(&keys, KeyContext::Search, command, None);
        let album = hint(Command::ShowInWindow(Some(Facet::Album))).unwrap();
        assert!(album.modifiers.control);
        assert!(hint(Command::ShowInWindow(Some(Facet::Artist))).is_none());
        assert!(hint(Command::ShowInWindow(Some(Facet::Year))).is_none());
        assert!(hint(Command::Like).is_none());
        assert!(hint(Command::Download).is_none());
        assert!(hint(Command::CopyFile).is_none());
    }

    #[test]
    fn search_never_saves_the_selection_in_the_window_behind_it() {
        let item = track("one");
        for cmd in [Command::KeepOffline, Command::KeepListOffline] {
            assert!(!actions(RESOLVER).supports(Some(&item), &cmd));
            assert!(!actions(RESOLVER).supports(None, &cmd));
        }
    }

    #[test]
    fn exports_require_a_playable_track_or_an_openable_collection() {
        let mut item = track("one");
        for cmd in [Command::Download, Command::CopyFile] {
            item.kind = Kind::Track;
            item.play = true;
            assert!(actions(RESOLVER).supports(Some(&item), &cmd));
            item.play = false;
            assert!(!actions(RESOLVER).supports(Some(&item), &cmd));
            for kind in [Kind::Album, Kind::Playlist, Kind::Artist] {
                item.kind = kind;
                item.open = false;
                assert!(!actions(RESOLVER).supports(Some(&item), &cmd));
                item.open = true;
                assert_eq!(actions(RESOLVER).supports(Some(&item), &cmd), kind != Kind::Artist);
            }
        }
    }

    #[test]
    fn service_likes_require_the_action_for_the_current_state() {
        let mut item = track("one");
        assert_eq!(like_action(&item), None);
        item.actions = Some(vec!["like".into()]);
        assert_eq!(like_action(&item), Some("like"));
        item.liked = Some(true);
        assert_eq!(like_action(&item), None);
        item.actions = Some(vec!["unlike".into()]);
        assert_eq!(like_action(&item), Some("unlike"));
    }

    #[test]
    fn enter_plays_supported_service_results() {
        use ResultAction::{Open, Play};
        let mut item = track("one");
        assert_eq!(actions(RESOLVER).command(&item, &Command::Activate), Some(Play(None)));
        item.open = true;
        item.play = false;
        item.kind = Kind::Artist;
        assert_eq!(actions(RESOLVER).command(&item, &Command::Activate), Some(Play(None)));
        assert_eq!(actions(RESOLVER).command(&item, &Command::PlayFromLine), Some(Open("one")));
        assert_eq!(actions(RESOLVER).command(&item, &Command::ShowInWindow(None)), Some(Open("one")));
        item.kind = Kind::Album;
        assert_eq!(actions(RESOLVER).command(&item, &Command::Activate), Some(Play(None)));
        assert_eq!(actions(RESOLVER).command(&item, &Command::QueueAdd), Some(Play(Some(Placement::End))));
        assert_eq!(actions(RESOLVER).command(&item, &Command::PlayFromLine), Some(Open("one")));
        assert_eq!(
            actions(RESOLVER).command(&item, &Command::Activate).unwrap().label(&item).as_ref(),
            tr("app-play-album")
        );
        assert_eq!(actions(RESOLVER).alternate(&item).unwrap().label(&item).as_ref(), tr("app-open-album"));
        item.artist_id = Some("artist".into());
        // The album can open on its artist's page, but the selected destination stays the album.
        assert_eq!(actions(RESOLVER).alternate(&item).unwrap().label(&item).as_ref(), tr("app-open-album"));
        assert_eq!(actions(RESOLVER).command(&item, &Command::PlayFromLine), Some(Open("one")));
        item.kind = Kind::Playlist;
        assert_eq!(actions(RESOLVER).command(&item, &Command::Activate), Some(Play(None)));
        assert_eq!(
            actions(RESOLVER).command(&item, &Command::Activate).unwrap().label(&item).as_ref(),
            tr("playlist-play")
        );
        assert_eq!(actions(RESOLVER).alternate(&item), None);
        assert_eq!(actions(RESOLVER).command(&item, &Command::ShowInWindow(None)), Some(Open("one")));
        assert_eq!(actions(RESOLVER).command(&item, &Command::PlayFromLine), Some(Play(None)));
        assert_eq!(actions(RESOLVER).command(&item, &Command::QueueAdd), Some(Play(Some(Placement::End))));
        assert_eq!(actions(RESOLVER).command(&item, &Command::PlayNext), Some(Play(Some(Placement::Next))));
        item.kind = Kind::Track;
        item.play = true;
        assert_eq!(actions(RESOLVER).command(&item, &Command::PlayFromLine), Some(Open("one")));
    }

    #[test]
    fn service_playback_opens_browse_results_and_only_appends_playable_device_tracks() {
        use ResultAction::{Open, Play};
        let browse = ServicePlayback::default();
        let mut item = track("one");
        item.open = true;
        for kind in [Kind::Track, Kind::Artist, Kind::Album, Kind::Playlist] {
            item.kind = kind;
            item.play = kind == Kind::Track;
            assert_eq!(actions(browse).command(&item, &Command::Activate), Some(Open("one")));
            assert_eq!(actions(browse).command(&item, &Command::QueueAdd), None);
            assert_eq!(actions(browse).command(&item, &Command::PlayNext), None);
            assert_eq!(actions(browse).command(&item, &Command::PlayFromLine), None);
            assert_eq!(actions(DEVICE).command(&item, &Command::PlayNext), None);
            let queue = (kind == Kind::Track).then_some(Play(Some(Placement::End)));
            assert_eq!(actions(DEVICE).command(&item, &Command::QueueAdd), queue);
            let expected = match kind {
                Kind::Track | Kind::Album | Kind::Playlist => Play(None),
                _ => Open("one"),
            };
            assert_eq!(actions(DEVICE).command(&item, &Command::Activate), Some(expected));
        }
        item.kind = Kind::Playlist;
        assert_eq!(
            actions(DEVICE).command(&item, &Command::Activate).unwrap().label(&item).as_ref(),
            tr("playlist-play")
        );
        assert_eq!(actions(DEVICE).alternate(&item), None);
        for mode in [browse, ServicePlayback { other_device: true, ..RESOLVER }] {
            assert_eq!(
                actions(mode).command(&item, &Command::Activate).unwrap().label(&item).as_ref(),
                tr("app-open-playlist")
            );
            assert_eq!(actions(mode).command(&item, &Command::Activate), Some(Open("one")));
            assert_eq!(actions(mode).command(&item, &Command::PlayFromLine), None);
            assert_eq!(actions(mode).alternate(&item), None);
        }
        item.kind = Kind::Artist;
        assert_eq!(
            actions(DEVICE).command(&item, &Command::Activate).unwrap().label(&item).as_ref(),
            tr("app-open-artist")
        );
        assert_eq!(actions(DEVICE).alternate(&item), None);
        item.kind = Kind::Track;
        for mode in [DEVICE, RESOLVER] {
            assert_eq!(actions(mode).command(&item, &Command::Activate), Some(Open("one")));
            assert_eq!(actions(mode).command(&item, &Command::QueueAdd), None);
            assert_eq!(actions(mode).command(&item, &Command::PlayNext), None);
        }
    }

    #[test]
    fn a_track_without_its_own_page_opens_its_album_when_available() {
        let mut item = track("one");
        assert_eq!(open_id(&item), None);
        assert_eq!(actions(RESOLVER).alternate(&item), None);
        item.album_id = Some("album".into());
        assert_eq!(open_id(&item), Some("album"));
        assert_eq!(actions(RESOLVER).alternate(&item).unwrap().label(&item).as_ref(), tr("app-open-album"));
        item.open = true;
        assert_eq!(open_id(&item), Some("one"));
        assert_eq!(actions(RESOLVER).alternate(&item).unwrap().label(&item).as_ref(), tr("app-open-track"));
    }

    #[test]
    fn saved_matches_precede_exact_catalog_albums() {
        let album = rank("blue", "blue", Kind::Album, false);
        assert!(rank("blue", "blue", Kind::Track, true) < album);
        assert!(rank("blue deluxe", "blue", Kind::Album, true) < album);
        assert!(album < rank("blue", "blue", Kind::Track, false));
        assert!(rank("blue", "blue", Kind::Album, true) < album);
    }

    #[test]
    fn late_exact_album_cannot_displace_a_visible_saved_track() {
        let readings = list_readings("синий свет");
        let mut hits = [track("saved"), track("catalog"), track("edition")];
        hits[2].kind = Kind::Album;
        let mut groups = Vec::new();
        group_results(&mut groups, &hits, &[0], &[1, 0], &readings, false);
        assert_eq!(groups, [(Kind::Track, vec![0, 1])]);
        group_results(&mut groups, &hits, &[0], &[1, 0, 2], &readings, false);
        assert_eq!(groups, [(Kind::Track, vec![0, 1]), (Kind::Album, vec![2])]);
        group_results(&mut groups, &hits, &[0, 2], &[1, 0], &readings, true);
        assert_eq!(groups, [(Kind::Track, vec![0, 1]), (Kind::Album, vec![2])]);
        group_results(&mut groups, &hits, &[0, 2], &[1, 0], &readings, false);
        assert_eq!(groups, [(Kind::Track, vec![0, 1]), (Kind::Album, vec![2])]);
        groups.clear();
        group_results(&mut groups, &hits, &[0, 2], &[1, 0], &readings, false);
        assert_eq!(groups, [(Kind::Album, vec![2]), (Kind::Track, vec![0, 1])]);
    }

    #[test]
    fn late_matches_displace_earlier_pages_without_duplicate_rows() {
        let readings = list_readings("sky");
        let mut rows: Vec<_> = (0..24)
            .map(|i| {
                let mut item = track(&format!("song-{i}"));
                item.title = format!("Sky {i}");
                Indexed::new(item)
            })
            .collect();
        let mut ranked = Vec::new();
        collection_matches(&rows, &readings, false, 0, &mut ranked);
        assert_eq!(ranked, (0..COLLECTION_LIMIT).collect::<Vec<_>>());
        for _ in 0..2 {
            let mut exact = track("late");
            exact.title = "Sky".into();
            rows.push(Indexed::new(exact));
        }
        collection_matches(&rows, &readings, false, 24, &mut ranked);
        let mut full = Vec::new();
        collection_matches(&rows, &readings, false, 0, &mut full);
        assert_eq!(ranked, full);
        assert_eq!(ranked[0], 24);
        assert_eq!(ranked[1], 0);
    }

    #[test]
    fn collection_matches_words_in_title_and_artist() {
        let index = [Indexed::new(track("one"))];
        let matches = |query| {
            let mut rows = Vec::new();
            collection_matches(&index, &list_readings(query), false, 0, &mut rows);
            !rows.is_empty()
        };
        assert!(matches("sky син"));
        assert!(matches("  свет  ni "));
        assert!(!matches("night sea"));
    }

    #[test]
    fn collection_reads_both_layouts_and_keeps_symbol_names() {
        let index = ["Jóga", "Ёлка live", "Ёлка", "Radiohead", "!!!"].map(|title| {
            let mut item = track(title);
            item.title = title.into();
            item.subtitle = (title == "Jóga").then(|| "Björk".into());
            Indexed::new(item)
        });
        let titles = |query, hold_order| {
            let mut rows = Vec::new();
            collection_matches(&index, &list_readings(query), hold_order, 0, &mut rows);
            rows.into_iter().map(|i| index[i].item.title.as_str()).collect::<Vec<_>>()
        };
        assert_eq!(titles("bjork", false), ["Jóga"]);
        assert_eq!(titles("bjork joga", false), ["Jóga"]);
        assert_eq!(titles("tkrf", false), ["Ёлка", "Ёлка live"]);
        assert_eq!(titles("tkrf", true), ["Ёлка live", "Ёлка"]);
        assert_eq!(titles("кфвшщруфв", false), ["Radiohead"]);
        assert_eq!(titles("!!!", false), ["!!!"]);
        assert!(titles("???", false).is_empty());
    }

    #[test]
    fn catalog_restores_artwork_without_replacing_saved_metadata() {
        let mut hits = vec![track("one")];
        let mut item = hits[0].clone();
        item.title = "Catalog".into();
        item.artwork = Some(serde_json::from_value(json!("https://example.org/a")).unwrap());
        assert_eq!(append_catalog(&mut hits, [item], &Default::default()), [0]);
        assert_eq!(hits[0].title, track("one").title);
        assert!(hits[0].artwork.is_some());
    }

    #[test]
    fn catalog_can_offer_a_primary_action_without_playback_or_a_detail_page() {
        let rules = serde_json::from_value(json!([{"kind":"track","primary":{"item":"visit"},
            "secondary":{"item":"save"}}]))
        .unwrap();
        let mut actions = Actions {
            rules: &rules,
            declared: vec![("visit".into(), "Visit".into()), ("save".into(), "Save".into())],
            ..actions(ServicePlayback::default())
        };
        let mut link = track("one");
        link.play = false;
        let mut locked = link.clone();
        locked.id = "two".into();
        locked.actions = Some(vec!["save".into()]);
        let mut hits = Vec::new();
        assert_eq!(append_catalog(&mut hits, [link.clone(), locked.clone()], &rules), [0]);
        assert_eq!(hits, [link.clone()]);
        assert_eq!(actions.command(&link, &Command::Activate), Some(ResultAction::Item("visit", "Visit")));
        assert_eq!(actions.alternate(&link), Some(ResultAction::Item("save", "Save")));
        for command in [Command::QueueAdd, Command::PlayNext, Command::ShowInWindow(None)] {
            assert_eq!(actions.command(&link, &command), None);
        }
        assert_eq!(actions.command(&locked, &Command::Activate), None);
        assert_eq!(actions.alternate(&locked), None);
        actions.declared.clear();
        assert_eq!(actions.command(&link, &Command::Activate), None);
        assert!(!accessible(&link, &Default::default()));
        link.actions = Some(vec![]);
        assert!(!accessible(&link, &rules));
    }

    #[test]
    fn catalog_only_appends_distinct_actionable_results() {
        let mut hits = vec![track("one"), track("two")];
        let selected = hits[1].clone();
        let mut duplicate = selected.clone();
        duplicate.title = "Another edition".into();
        let mut disabled = track("unavailable");
        disabled.play = false;
        append_catalog(&mut hits, [duplicate, disabled, track("three"), track("three")], &Default::default());
        assert_eq!(hits.len(), 3);
        assert_eq!(hits[1], selected);
        assert_eq!(hits[2].id, "three");
    }

    #[test]
    fn late_favorites_keep_the_catalog_identity_and_do_not_duplicate_tracks() {
        let mut hits = vec![track("catalog"), track("selected")];
        let mut personal = Vec::new();
        let late = [track("late"), track("selected")];
        include_personal(&mut hits, &mut personal, late.iter(), true);
        assert_eq!(personal, [2]);
        assert_eq!(hits[1].id, "selected");
        include_personal(&mut hits, &mut personal, late.iter(), false);
        assert_eq!(hits[1].id, "selected");
        assert_eq!(hits.len(), 3);
        assert_eq!(personal, [2, 1]);
        include_personal(&mut hits, &mut personal, late.iter(), false);
        assert_eq!(personal, [2, 1]);
    }

    #[test]
    fn late_album_replaces_the_last_saved_match_unless_the_user_navigated() {
        let readings = list_readings("синий свет");
        let mut hits: Vec<_> = (0..COLLECTION_LIMIT).map(|id| track(&id.to_string())).collect();
        hits[COLLECTION_LIMIT - 1].kind = Kind::Artist;
        let mut album = track("edition");
        album.kind = Kind::Album;
        let mut personal: Vec<_> = (0..COLLECTION_LIMIT).collect();
        let mut groups = Vec::new();
        group_results(&mut groups, &hits, &personal, &[], &readings, false);
        let original = groups.clone();
        include_personal(&mut hits, &mut personal, std::iter::once(&album), true);
        group_results(&mut groups, &hits, &personal, &[], &readings, true);
        assert_eq!(groups, original);

        let ranked = std::iter::once(&album).chain(hits.iter()).cloned().collect::<Vec<_>>();
        personal.clear();
        include_personal(&mut hits, &mut personal, ranked.iter(), false);
        group_results(&mut groups, &hits, &personal, &[], &readings, false);
        let tracks: Vec<_> = (0..COLLECTION_LIMIT - 1).collect();
        assert_eq!(groups, [(Kind::Track, tracks), (Kind::Album, vec![COLLECTION_LIMIT])]);
    }

    #[test]
    fn collection_limit_leaves_room_for_catalog() {
        let mut hits = Vec::new();
        let favorites: Vec<_> = (0..100).map(|id| track(&id.to_string())).collect();
        include_personal(&mut hits, &mut Vec::new(), favorites.iter(), false);
        assert_eq!(hits.len(), COLLECTION_LIMIT);
        append_catalog(&mut hits, [track("catalog")], &Default::default());
        assert_eq!(hits[COLLECTION_LIMIT].id, "catalog");
    }
}
