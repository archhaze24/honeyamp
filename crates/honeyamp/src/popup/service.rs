//! Provider search has its own result identities. Never send these to the local player.
use super::*;
use crate::api::{self, ServicePlayback, SourceId};
pub(super) use crate::main_window::source::shortcuts::related;
use crate::main_window::source::shortcuts::{export_menu, export_shortcut, exportable};
use honeyamp_i18n::tr;
use honeyamp_plugins::source::{Item, Kind, Page, Reply, Request};
use honeyamp_search::{fold, list_readings};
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
            batch.extend(page.items.into_iter().filter(accessible).map(Indexed::new));
        }
        batch
    }
}

pub(super) struct Service {
    source: SourceId,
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

fn request(source: &SourceId, req: Request, cx: &mut App) -> Task<Option<Reply>> {
    let job = api::source_job(source.clone(), req, None, cx);
    cx.background_spawn(async move { job().ok() })
}

fn accessible(item: &Item) -> bool {
    item.open || (item.play && item.kind == Kind::Track)
}

fn like_action(item: &Item) -> Option<&'static str> {
    let action = if item.liked == Some(true) { "unlike" } else { "like" };
    item.actions.as_ref()?.iter().any(|id| id == action).then_some(action)
}

pub(super) fn supports(item: Option<&Item>, command: &Command, playback: ServicePlayback) -> bool {
    match command {
        Command::OpenFolder | Command::CopyOriginal => false,
        Command::Download | Command::CopyFile => item.is_some_and(exportable),
        Command::ShowInWindow(Some(facet)) => item.and_then(|i| related(i, *facet)).is_some(),
        Command::ShowInWindow(None) => item.is_some_and(|i| open_id(i).is_some()),
        Command::Like => item.and_then(like_action).is_some(),
        Command::QueueAdd | Command::PlayNext => item.is_some_and(|i| playback.supports(i, command)),
        Command::PlayFromLine => item.and_then(|i| alternate(i, playback)).is_some(),
        _ => true,
    }
}

fn filter_keys(keys: &mut Keymap, item: Option<&Item>, like: bool, export: bool, playback: ServicePlayback) {
    keys.retain_commands(|context, command| {
        context != KeyContext::Search
            || match command {
                Command::Like => like,
                Command::Download | Command::CopyFile if !export => false,
                _ => supports(item, command, playback),
            }
    });
}

#[derive(Debug, PartialEq, Eq)]
enum ResultAction<'a> {
    Play(Option<Placement>),
    Open(&'a str),
}

fn result_action(item: &Item, choice: SearchChoice, playback: ServicePlayback) -> Option<ResultAction<'_>> {
    let placement = match choice {
        SearchChoice::PlayNext => Some(Placement::Next),
        SearchChoice::Enqueue => Some(Placement::End),
        SearchChoice::ShowInWindow => return open_id(item).map(ResultAction::Open),
        SearchChoice::Play if !playback.supports(item, &Command::Activate) => {
            return open_id(item).map(ResultAction::Open);
        }
        // Keep the old playlist shortcut working without advertising Play twice.
        SearchChoice::PlayFromLine if item.kind != Kind::Playlist => {
            alternate(item, playback)?;
            return open_id(item).map(ResultAction::Open);
        }
        SearchChoice::Play | SearchChoice::PlayFromLine => None,
    };
    playback.accepts(item, placement).then_some(ResultAction::Play(placement))
}

pub(super) fn alternate(item: &Item, playback: ServicePlayback) -> Option<&'static str> {
    if !playback.supports(item, &Command::Activate) {
        return None;
    }
    Some(match item.kind {
        Kind::Artist => "app-open-artist",
        Kind::Track if item.open && item.play => "app-open-track",
        Kind::Track if item.play && item.album_id.is_some() => "app-open-album",
        Kind::Album => "app-open-album",
        _ => return None,
    })
}

pub(super) fn open_id(item: &Item) -> Option<&str> {
    if item.open { Some(&item.id) } else { item.album_id.as_deref() }
}

fn primary_label(item: &Item, playback: ServicePlayback) -> &'static str {
    let play = matches!(result_action(item, SearchChoice::Play, playback), Some(ResultAction::Play(_)));
    match item.kind {
        Kind::Album if play => "app-play-album",
        Kind::Album => "app-open-album",
        Kind::Playlist if play => "playlist-play",
        Kind::Playlist => "app-open-playlist",
        Kind::Artist if play => "app-play-artist",
        Kind::Artist => "app-open-artist",
        Kind::Track if play => "app-play-track",
        Kind::Track if !item.open && item.album_id.is_some() => "app-open-album",
        Kind::Track => "app-open-track",
        _ => "ui-open",
    }
}

fn category(kind: Kind) -> &'static str {
    match kind {
        Kind::Artist => "app-artists",
        Kind::Album => "app-albums",
        Kind::Track => "app-tracks",
        Kind::Playlist => "app-playlists",
        _ => "source-catalog",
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
        _ => "ui-open",
    })
}

fn append_catalog(hits: &mut Vec<Item>, items: impl IntoIterator<Item = Item>) -> Vec<usize> {
    let mut catalog = Vec::new();
    for item in items.into_iter().filter(accessible) {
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
    fn new(source: SourceId, cx: &mut Context<PopupWindow>) -> Self {
        let describe = request(&source, Request::Describe, cx);
        let (described, ready) = async_channel::bounded(1);
        let job = cx.spawn(async move |this, cx| {
            let descriptor = describe.await;
            let searchable = matches!(&descriptor, Some(Reply::Descriptor(d)) if d.search);
            let _ = this.update(cx, |this, _| {
                if let Some(service) = &mut this.service {
                    service.searchable = searchable;
                }
            });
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
                        this.extend_collection(page.items.into_iter().filter(accessible).map(Indexed::new), cx);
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
        });
        Self {
            source,
            index: Vec::new(),
            scanned: 0,
            ranked: Vec::new(),
            ready,
            indexing: true,
            catalog_done: false,
            catalog_error: false,
            searchable: false,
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
        self.hits.get(self.ids.iter().position(|&candidate| candidate == id)?)
    }

    fn like(&self, item: &Item, cx: &App) -> Option<(&'static str, String)> {
        let name = like_action(item)?;
        let (_, label) = api::item_actions(&self.source, cx).into_iter().find(|(id, _)| id == name)?;
        Some((name, label))
    }

    fn sections(&self, playback: ServicePlayback) -> Vec<SearchSection> {
        let mut sections = Vec::new();
        for (kind, range) in &self.groups {
            let label = category(*kind);
            let rows: Vec<_> = range
                .iter()
                .filter(|&&index| result_action(&self.hits[index], SearchChoice::Play, playback).is_some())
                .map(|&index| {
                    let item = &self.hits[index];
                    let label = item
                        .duration_ms
                        .map(|ms| honeyamp_ui::format::duration_seconds(ms / 1000))
                        .unwrap_or_else(|| kind_label(item.kind).into())
                        .into();
                    SearchRow {
                        id: self.ids[index],
                        title: item.title.clone().into(),
                        explicit: item.explicit,
                        subtitle: item.subtitle.clone().unwrap_or_default().into(),
                        matches: Vec::new(),
                        meta: if playback.supports(item, &Command::QueueAdd) {
                            SearchMeta::Text(label)
                        } else {
                            SearchMeta::OpenOnly(label)
                        },
                        action: tr(primary_label(item, playback)).into(),
                        round: item.kind == Kind::Artist,
                        colors: honeyamp_ui::album_grid::fallback_colors(self.ids[index] as usize),
                        missing_cover: item.artwork.is_none(),
                        artist_picture: None,
                        covers: Vec::new(),
                        stacked: false,
                    }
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
        service.index.extend(batch);
        self.publish_service(Update::Collection, cx);
    }

    pub(super) fn current_service(&self, cx: &App) -> Option<&Service> {
        self.service.as_ref().filter(|s| s.index_job.is_some() && Some(&s.source) == api::active_library(cx).as_ref())
    }

    pub(super) fn service_playback(&self, cx: &App) -> ServicePlayback {
        self.current_service(cx).map(|service| api::service_playback(&service.source, cx)).unwrap_or_default()
    }

    pub(super) fn service_search(&mut self, source: SourceId, cx: &mut Context<Self>) {
        // A click from the last frame must never resolve to a different source's row.
        let next_id = self.service.as_ref().map_or(1, |s| s.next_id);
        if self.current_service(cx).is_none() {
            self.result_actions = None;
            self.popup.update(cx, |popup, cx| popup.service_results(Vec::new(), "", true, cx));
            self.service = Some(Service::new(source, cx));
        }
        let Some(service) = self.service.as_mut() else { return };
        service.next_id = next_id;
        if !service.hits.is_empty() {
            service.previous = service.hits.drain(..).zip(service.ids.drain(..)).collect();
        }
        service.groups.clear();
        service.scanned = 0;
        service.ranked.clear();
        service.catalog.clear();
        service.personal.clear();
        service.hold_order = false;
        service.catalog_done = self.query.trim().is_empty();
        service.catalog_error = false;
        service.catalog_job = None;
        service.covers = None;
        service.attempted.clear();
        let query = self.query.trim().to_owned();
        if !query.is_empty() {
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
                        service.catalog = append_catalog(&mut service.hits, page.items);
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
        let sections = service.sections(api::service_playback(&service.source, cx));
        let unavailable = service.ready.is_closed() && !service.searchable;
        let pending = !unavailable && sections.is_empty() && (service.indexing || !service.catalog_done);
        let summary = if unavailable {
            tr("app-unavailable")
        } else if service.catalog_error {
            tr("source-load-error")
        } else if sections.is_empty() && !self.query.trim().is_empty() {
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
        if self.current_service(cx).is_none() || !online.allowed() {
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

    pub(super) fn service_keys(&self, cx: &App) -> Keymap {
        let mut keys = app::state(cx).config.keymap.clone();
        let item = self.service_selection(cx);
        let like = item.and_then(|item| self.current_service(cx)?.like(item, cx)).is_some();
        let export = self.current_service(cx).and_then(|s| api::mp3_export_folder(&s.source, cx)).is_some();
        filter_keys(&mut keys, item, like, export, self.service_playback(cx));
        keys
    }

    pub(super) fn export_selection(&mut self, save: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(service) = self.current_service(cx) else { return };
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
        cx.defer(move |cx| {
            if api::active_library(cx).as_ref() == Some(&source) {
                let opened = dispatch::open_target(Some(player::LinkTarget::Source(source, id, artist)), cx);
                dispatch::finish(opened, cx, |result, cx| dispatch::report(result, dispatch::Origin::Popup, cx));
            }
        });
        true
    }

    pub(super) fn service_like(&mut self, id: u64, expected: Option<&str>, cx: &mut Context<Self>) -> bool {
        let Some(service) = self.current_service(cx) else { return false };
        let Some(item) = service.hit(id) else { return false };
        let Some((action, _)) = service.like(item, cx) else { return false };
        if expected.is_some_and(|name| name != action) {
            return false;
        }
        if let Err(error) = api::subject_action(&service.source, item.clone(), action, cx) {
            ToastSlot::show(self, |this| &mut this.toast, ToastText::Error(sentence(&error).into()), STATE_TIME, cx);
            return false;
        }
        true
    }

    pub(super) fn service_menu(&self, id: u64, cx: &Context<Self>) -> Option<(&'static str, Vec<MenuItem>)> {
        let service = self.current_service(cx)?;
        let item = service.hit(id)?;
        let declared = service.like(item, cx);
        let like = declared.as_ref().map(|(name, _)| *name);
        let action = |label: gpui::SharedString, command: Command| {
            let hint = mouse::shortcut_hint(cx, KeyContext::Search, &command);
            let host = cx.weak_entity();
            MenuItem::new(label, hint, move |window, cx| {
                let _ = host.update(cx, |popup, cx| {
                    if popup.is_hiding() || popup.menu_result != Some(id) || popup.popup.read(cx).result(id).is_none() {
                        return;
                    }
                    let done = match command {
                        Command::Activate => popup.activate_service(id, SearchChoice::Play, cx),
                        Command::PlayFromLine => popup.activate_service(id, SearchChoice::PlayFromLine, cx),
                        Command::PlayNext => popup.activate_service(id, SearchChoice::PlayNext, cx),
                        Command::QueueAdd => popup.activate_service(id, SearchChoice::Enqueue, cx),
                        Command::ShowInWindow(None) => popup.activate_service(id, SearchChoice::ShowInWindow, cx),
                        Command::ShowInWindow(Some(facet)) => popup.service_related(id, facet, cx),
                        Command::Like => popup.service_like(id, like, cx),
                        _ => false,
                    };
                    if done {
                        popup.hide(window, cx);
                    }
                });
            })
        };
        let playback = self.service_playback(cx);
        let mut items = vec![action(tr(primary_label(item, playback)).into(), Command::Activate)];
        if let Some(label) = alternate(item, playback) {
            items.push(action(tr(label).into(), Command::PlayFromLine));
        }
        if playback.supports(item, &Command::PlayNext) {
            items.push(action(tr("app-play-next").into(), Command::PlayNext));
        }
        if playback.supports(item, &Command::QueueAdd) {
            items.push(action(tr("app-enqueue").into(), Command::QueueAdd));
        }
        if let Some((_, label)) = declared {
            items.push(action(label.into(), Command::Like));
        }
        for (facet, label) in
            [(None, "app-window"), (Some(Facet::Album), "app-show-album"), (Some(Facet::Artist), "app-show-artist")]
        {
            let command = Command::ShowInWindow(facet);
            if matches!((item.kind, facet), (Kind::Album, Some(Facet::Album)) | (Kind::Artist, Some(Facet::Artist))) {
                continue;
            }
            if supports(Some(item), &command, playback) {
                items.push(action(tr(label).into(), command));
            }
        }
        items.extend(export_menu(&service.source, item, cx));
        Some((kind_label(item.kind), items))
    }

    pub(super) fn activate_service(&mut self, id: u64, choice: SearchChoice, cx: &mut Context<Self>) -> bool {
        let Some(service) = self.current_service(cx) else { return false };
        let Some(item) = service.hit(id) else {
            return false;
        };
        match result_action(item, choice, self.service_playback(cx)) {
            Some(ResultAction::Play(placement)) => {
                api::play_service_hit(service.source.clone(), item.clone(), placement, cx);
            }
            Some(ResultAction::Open(id)) => {
                let artist = (item.kind == Kind::Album).then(|| item.artist_id.clone()).flatten();
                return self.open_service_result(service.source.clone(), id.to_owned(), artist, cx);
            }
            None => return false,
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

    #[test]
    fn service_facets_require_a_page_or_a_link() {
        let mut item = track("one");
        let available = |i: &Item, facet| supports(Some(i), &Command::ShowInWindow(Some(facet)), RESOLVER);
        assert!(!available(&item, Facet::Album));
        assert!(!available(&item, Facet::Artist));
        assert!(!supports(Some(&item), &Command::PlayFromLine, RESOLVER));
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
        filter_keys(&mut keys, Some(&item), false, false, RESOLVER);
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
    fn exports_require_a_playable_track_or_an_openable_collection() {
        let mut item = track("one");
        for cmd in [Command::Download, Command::CopyFile] {
            item.kind = Kind::Track;
            item.play = true;
            assert!(supports(Some(&item), &cmd, RESOLVER));
            item.play = false;
            assert!(!supports(Some(&item), &cmd, RESOLVER));
            for kind in [Kind::Album, Kind::Playlist, Kind::Artist] {
                item.kind = kind;
                item.open = false;
                assert!(!supports(Some(&item), &cmd, RESOLVER));
                item.open = true;
                assert_eq!(supports(Some(&item), &cmd, RESOLVER), kind != Kind::Artist);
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
        assert_eq!(result_action(&item, SearchChoice::Play, RESOLVER), Some(Play(None)));
        item.open = true;
        item.play = false;
        item.kind = Kind::Artist;
        assert_eq!(result_action(&item, SearchChoice::Play, RESOLVER), Some(Play(None)));
        assert_eq!(result_action(&item, SearchChoice::PlayFromLine, RESOLVER), Some(Open("one")));
        assert_eq!(result_action(&item, SearchChoice::ShowInWindow, RESOLVER), Some(Open("one")));
        item.kind = Kind::Album;
        assert_eq!(result_action(&item, SearchChoice::Play, RESOLVER), Some(Play(None)));
        assert_eq!(result_action(&item, SearchChoice::Enqueue, RESOLVER), Some(Play(Some(Placement::End))));
        assert_eq!(result_action(&item, SearchChoice::PlayFromLine, RESOLVER), Some(Open("one")));
        assert_eq!(primary_label(&item, RESOLVER), "app-play-album");
        assert_eq!(alternate(&item, RESOLVER), Some("app-open-album"));
        item.artist_id = Some("artist".into());
        // The album can open on its artist's page, but the selected destination stays the album.
        assert_eq!(alternate(&item, RESOLVER), Some("app-open-album"));
        assert_eq!(result_action(&item, SearchChoice::PlayFromLine, RESOLVER), Some(Open("one")));
        item.kind = Kind::Playlist;
        assert_eq!(result_action(&item, SearchChoice::Play, RESOLVER), Some(Play(None)));
        assert_eq!(primary_label(&item, RESOLVER), "playlist-play");
        assert_eq!(alternate(&item, RESOLVER), None);
        assert_eq!(result_action(&item, SearchChoice::ShowInWindow, RESOLVER), Some(Open("one")));
        assert_eq!(result_action(&item, SearchChoice::PlayFromLine, RESOLVER), Some(Play(None)));
        assert_eq!(result_action(&item, SearchChoice::Enqueue, RESOLVER), Some(Play(Some(Placement::End))));
        assert_eq!(result_action(&item, SearchChoice::PlayNext, RESOLVER), Some(Play(Some(Placement::Next))));
        item.kind = Kind::Track;
        item.play = true;
        assert_eq!(result_action(&item, SearchChoice::PlayFromLine, RESOLVER), Some(Open("one")));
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
            assert_eq!(result_action(&item, SearchChoice::Play, browse), Some(Open("one")));
            assert_eq!(result_action(&item, SearchChoice::Enqueue, browse), None);
            assert_eq!(result_action(&item, SearchChoice::PlayNext, browse), None);
            assert_eq!(result_action(&item, SearchChoice::PlayFromLine, browse), None);
            assert_eq!(result_action(&item, SearchChoice::PlayNext, DEVICE), None);
            let queue = (kind == Kind::Track).then_some(Play(Some(Placement::End)));
            assert_eq!(result_action(&item, SearchChoice::Enqueue, DEVICE), queue);
            let expected = match kind {
                Kind::Track | Kind::Album | Kind::Playlist => Play(None),
                _ => Open("one"),
            };
            assert_eq!(result_action(&item, SearchChoice::Play, DEVICE), Some(expected));
        }
        item.kind = Kind::Playlist;
        assert_eq!(primary_label(&item, DEVICE), "playlist-play");
        assert_eq!(alternate(&item, DEVICE), None);
        for mode in [browse, ServicePlayback { other_device: true, ..RESOLVER }] {
            assert_eq!(primary_label(&item, mode), "app-open-playlist");
            assert_eq!(result_action(&item, SearchChoice::Play, mode), Some(Open("one")));
            assert_eq!(result_action(&item, SearchChoice::PlayFromLine, mode), None);
            assert_eq!(alternate(&item, mode), None);
        }
        item.kind = Kind::Artist;
        assert_eq!(primary_label(&item, DEVICE), "app-open-artist");
        assert_eq!(alternate(&item, DEVICE), None);
        item.kind = Kind::Track;
        for mode in [DEVICE, RESOLVER] {
            assert_eq!(result_action(&item, SearchChoice::Play, mode), Some(Open("one")));
            assert_eq!(result_action(&item, SearchChoice::Enqueue, mode), None);
            assert_eq!(result_action(&item, SearchChoice::PlayNext, mode), None);
        }
    }

    #[test]
    fn a_track_without_its_own_page_opens_its_album_when_available() {
        let mut item = track("one");
        assert_eq!(open_id(&item), None);
        assert_eq!(alternate(&item, RESOLVER), None);
        item.album_id = Some("album".into());
        assert_eq!(open_id(&item), Some("album"));
        assert_eq!(alternate(&item, RESOLVER), Some("app-open-album"));
        item.open = true;
        assert_eq!(open_id(&item), Some("one"));
        assert_eq!(alternate(&item, RESOLVER), Some("app-open-track"));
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
        assert_eq!(append_catalog(&mut hits, [item]), [0]);
        assert_eq!(hits[0].title, track("one").title);
        assert!(hits[0].artwork.is_some());
    }

    #[test]
    fn catalog_only_appends_distinct_actionable_results() {
        let mut hits = vec![track("one"), track("two")];
        let selected = hits[1].clone();
        let mut duplicate = selected.clone();
        duplicate.title = "Another edition".into();
        let mut disabled = track("unavailable");
        disabled.play = false;
        append_catalog(&mut hits, [duplicate, disabled, track("three"), track("three")]);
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
        append_catalog(&mut hits, [track("catalog")]);
        assert_eq!(hits[COLLECTION_LIMIT].id, "catalog");
    }
}
