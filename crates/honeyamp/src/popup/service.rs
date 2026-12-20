//! Provider search has its own result identities. Never send these to the local player.
use super::*;
use crate::api::{self, SourceId};
use honeyamp_i18n::tr;
use honeyamp_plugins::source::{Item, Kind, Reply, Request};
use search_popup::{SearchMeta, SearchRow, SearchSection};
use std::collections::HashSet;
use std::time::Duration;

const COLLECTION_LIMIT: usize = 12;
const PAGE_LIMIT: usize = 128;

pub(super) struct Service {
    pub(super) retired: bool,
    source: SourceId,
    index: Vec<Indexed>,
    ready: async_channel::Receiver<()>,
    indexing: bool,
    catalog_done: bool,
    catalog_error: bool,
    searchable: bool,
    _index_job: Task<()>,
    catalog_job: Option<Task<()>>,
    covers: Option<Task<()>>,
    attempted: HashSet<u64>,
    hits: Vec<Item>,
    // Display order is independent of identity. Even an item first found in
    // the catalog keeps its ID when a later collection page includes it.
    personal: Vec<usize>,
    pub(super) hold_order: bool,
    first_id: u64,
}

struct Indexed {
    item: Item,
    text: String,
    title_len: usize,
}

impl Indexed {
    fn new(item: Item) -> Self {
        let mut text = item.title.to_lowercase();
        let title_len = text.len();
        if let Some(sub) = &item.subtitle {
            text.push(' ');
            text.push_str(&sub.to_lowercase());
        }
        Self { item, text, title_len }
    }

    fn matches(&self, query: &str) -> bool {
        query.split_whitespace().all(|word| self.text.contains(word))
    }
}

fn request(source: &SourceId, req: Request, cx: &mut App) -> Task<Option<Reply>> {
    let job = api::source_job(source.clone(), req, None, cx);
    cx.background_spawn(async move { job().ok() })
}

fn accessible(item: &Item) -> bool {
    item.open || (item.play && item.kind == Kind::Track)
}

fn plays_result(item: &Item, choice: SearchChoice) -> bool {
    if choice == SearchChoice::ShowInWindow {
        return false;
    }
    match item.kind {
        Kind::Track => item.play,
        Kind::Artist => item.open && choice != SearchChoice::PlayFromLine,
        _ => false,
    }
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

fn append_catalog(hits: &mut Vec<Item>, items: impl IntoIterator<Item = Item>) {
    for item in items {
        if accessible(&item) && !hits.iter().any(|old| old.id == item.id && old.kind == item.kind) {
            hits.push(item);
        }
    }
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
            // After keyboard navigation, moving an existing result to another
            // heading can displace the selection even at scroll offset zero.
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
            let mut more = matches!(descriptor, Some(Reply::Descriptor(d)) if d.search && d.collection_search);
            let mut seen = HashSet::new();
            let mut cursor = None;
            while more {
                let Ok(Some(job)) = this.update(cx, |this, cx| {
                    let service = this.current_service(cx)?;
                    let req = Request::Search { query: "collection:".into(), cursor: cursor.take() };
                    Some(request(&service.source, req, cx))
                }) else {
                    return;
                };
                let Some(Reply::Page(page)) = job.await else { break };
                let page = *page;
                cursor = page.next_cursor;
                let limit = if cx.update(|cx| app::state(cx).config.network.data_saver) { 1 } else { PAGE_LIMIT };
                more = cursor.as_ref().is_some_and(|c| seen.insert(c.clone()) && seen.len() < limit);
                if this
                    .update(cx, |this, cx| {
                        let Some(service) = this.service.as_mut() else { return };
                        service.index.extend(page.items.into_iter().filter(accessible).map(Indexed::new));
                        this.publish_service(false, cx);
                    })
                    .is_err()
                {
                    return;
                }
            }
            let _ = this.update(cx, |this, cx| {
                if let Some(service) = &mut this.service {
                    service.indexing = false;
                }
                this.publish_service(false, cx);
            });
        });
        Self {
            retired: false,
            source,
            index: Vec::new(),
            ready,
            indexing: true,
            catalog_done: false,
            catalog_error: false,
            searchable: false,
            _index_job: job,
            catalog_job: None,
            hits: Vec::new(),
            personal: Vec::new(),
            hold_order: false,
            first_id: 1,
            covers: None,
            attempted: HashSet::new(),
        }
    }

    fn collect(&mut self, query: &str) {
        let query = query.trim().to_lowercase();
        let mut matches: Vec<_> = self.index.iter().filter(|row| row.matches(&query)).collect();
        if !query.is_empty() {
            matches.sort_by_key(|row| {
                let title = &row.text[..row.title_len];
                (title != query, !title.starts_with(&query), !title.contains(&query))
            });
        }
        include_personal(&mut self.hits, &mut self.personal, matches.into_iter().map(|row| &row.item), self.hold_order);
    }

    fn sections(&self) -> Vec<SearchSection> {
        let mut sections = Vec::new();
        let catalog: Vec<_> = (0..self.hits.len()).filter(|i| !self.personal.contains(i)).collect();
        for (range, label) in [(&self.personal, "source-collection"), (&catalog, "source-catalog")] {
            if range.is_empty() {
                continue;
            }
            let rows = range
                .iter()
                .map(|&index| {
                    let item = &self.hits[index];
                    SearchRow {
                        id: self.first_id + index as u64,
                        title: item.display_title().into(),
                        subtitle: item.subtitle.clone().unwrap_or_default().into(),
                        matches: Vec::new(),
                        meta: SearchMeta::Text(
                            item.duration_ms
                                .map(|ms| honeyamp_ui::format::duration_seconds(ms / 1000))
                                .unwrap_or_else(|| kind_label(item.kind).into())
                                .into(),
                        ),
                        action: tr(match item.kind {
                            Kind::Track if item.play => "app-play-track",
                            Kind::Artist => "app-play-artist",
                            _ => "ui-open",
                        })
                        .into(),
                        round: item.kind == Kind::Artist,
                        colors: honeyamp_ui::album_grid::fallback_colors(index),
                        missing_cover: item.artwork.is_none(),
                        artist_picture: None,
                        covers: Vec::new(),
                        stacked: false,
                    }
                })
                .collect();
            sections.push(SearchSection { title: tr(label).into(), count: "".into(), rows });
        }
        sections
    }
}

impl PopupWindow {
    pub(super) fn current_service(&self, cx: &App) -> Option<&Service> {
        self.service.as_ref().filter(|s| !s.retired && Some(&s.source) == api::active_library(cx).as_ref())
    }

    pub(super) fn service_search(&mut self, source: SourceId, cx: &mut Context<Self>) {
        // A click from the last frame must never resolve to a different source's row.
        let first_id = self.service.as_ref().map_or(1, |s| s.first_id + s.hits.len() as u64 + 1);
        if self.current_service(cx).is_none() {
            self.popup.update(cx, |popup, cx| popup.service_results(Vec::new(), "", true, cx));
            self.service = Some(Service::new(source, cx));
        }
        let Some(service) = self.service.as_mut() else { return };
        service.first_id = first_id;
        service.hits.clear();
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
                        append_catalog(&mut service.hits, page.items);
                    } else {
                        service.catalog_error = true;
                    }
                    this.publish_service(false, cx);
                });
            }));
        }
        self.publish_service(true, cx);
    }

    fn publish_service(&mut self, reset: bool, cx: &mut Context<Self>) {
        if self.current_service(cx).is_none() || self.palette.is_some() || self.is_hiding() {
            return;
        }
        let Some(service) = self.service.as_mut() else { return };
        service.collect(&self.query);
        let unavailable = service.ready.is_closed() && !service.searchable;
        let pending = !unavailable && service.hits.is_empty() && (service.indexing || !service.catalog_done);
        let summary = if unavailable {
            tr("app-unavailable")
        } else if service.catalog_error {
            tr("source-load-error")
        } else if service.hits.is_empty() && !self.query.trim().is_empty() {
            tr("source-empty")
        } else {
            ""
        };
        let sections = service.sections();
        self.popup.update(cx, |popup, cx| {
            if pending {
                popup.set_results_pending(true, cx);
            } else {
                popup.service_results(sections, summary, reset, cx);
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
                let row = service.hits.get(id.checked_sub(service.first_id)? as usize)?;
                if service.attempted.contains(&id) {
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
        service.hits.get(id.checked_sub(service.first_id)? as usize)
    }

    pub(super) fn service_menu(&self, id: u64, cx: &Context<Self>) -> Option<(&'static str, Vec<MenuItem>)> {
        let service = self.current_service(cx)?;
        let item = service.hits.get(id.checked_sub(service.first_id)? as usize)?;
        let action = |label, command: Command, choice| {
            let hint = mouse::shortcut_hint(cx, KeyContext::Search, &command);
            let host = cx.weak_entity();
            MenuItem::new(tr(label), hint, move |window, cx| {
                let _ = host.update(cx, |popup, cx| {
                    if !popup.is_hiding() && popup.menu_result == Some(id) && popup.activate_service(id, choice, cx) {
                        popup.hide(window, cx);
                    }
                });
            })
        };
        let mut items = Vec::new();
        if plays_result(item, SearchChoice::Play) {
            let play = if item.kind == Kind::Artist { "app-play-artist" } else { "app-play-track" };
            items.extend([
                action(play, Command::Activate, SearchChoice::Play),
                action("app-play-next", Command::PlayNext, SearchChoice::PlayNext),
                action("app-enqueue", Command::QueueAdd, SearchChoice::Enqueue),
            ]);
        }
        if item.open || item.album_id.is_some() {
            let open = if item.kind == Kind::Artist { Command::PlayFromLine } else { Command::ShowInWindow(None) };
            items.push(action("app-window", open, SearchChoice::ShowInWindow));
        }
        Some((kind_label(item.kind), items))
    }

    pub(super) fn activate_service(&self, id: u64, choice: SearchChoice, cx: &mut App) -> bool {
        let Some(service) = self.current_service(cx) else { return false };
        let Some(item) = id.checked_sub(service.first_id).and_then(|i| service.hits.get(i as usize)) else {
            return false;
        };
        if plays_result(item, choice) {
            let placement = match choice {
                SearchChoice::PlayNext => Some(Placement::Next),
                SearchChoice::Enqueue => Some(Placement::End),
                _ => None,
            };
            api::play_service_hit(service.source.clone(), item.clone(), placement, cx);
        } else {
            if matches!(choice, SearchChoice::PlayNext | SearchChoice::Enqueue) {
                return false;
            }
            let id = if item.open {
                item.id.clone()
            } else if let Some(id) = &item.album_id {
                id.clone()
            } else {
                return false;
            };
            let source = service.source.clone();
            cx.defer(move |cx| {
                if api::active_library(cx).as_ref() == Some(&source) {
                    let _ = dispatch::open_target(Some(player::LinkTarget::Source(source, id, None)), cx);
                }
            });
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn track(id: &str) -> Item {
        serde_json::from_value(json!({
            "id": id, "kind": "track", "title": "Синий свет", "subtitle": "Night Sky", "play": true
        }))
        .unwrap()
    }

    #[test]
    fn enter_plays_an_artist_but_opens_an_album() {
        let mut item = track("one");
        assert!(plays_result(&item, SearchChoice::Play));
        item.open = true;
        item.play = false;
        item.kind = Kind::Artist;
        assert!(plays_result(&item, SearchChoice::Play));
        assert!(!plays_result(&item, SearchChoice::PlayFromLine));
        assert!(!plays_result(&item, SearchChoice::ShowInWindow));
        item.kind = Kind::Album;
        assert!(!plays_result(&item, SearchChoice::Play));
    }

    #[test]
    fn collection_matches_words_in_title_and_artist() {
        let row = Indexed::new(track("one"));
        assert!(row.matches("sky син"));
        assert!(row.matches("  свет  ni "));
        assert!(!row.matches("night sea"));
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
    fn collection_limit_leaves_room_for_catalog() {
        let mut hits = Vec::new();
        let favorites: Vec<_> = (0..100).map(|id| track(&id.to_string())).collect();
        include_personal(&mut hits, &mut Vec::new(), favorites.iter(), false);
        assert_eq!(hits.len(), COLLECTION_LIMIT);
        append_catalog(&mut hits, [track("catalog")]);
        assert_eq!(hits[COLLECTION_LIMIT].id, "catalog");
    }
}
