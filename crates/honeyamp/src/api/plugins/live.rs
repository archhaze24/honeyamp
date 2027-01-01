//! Live pages retain provider handles and signed artwork only in memory.
mod cache;

use super::{App, AppContext, BrowseHost, Directory, PlayerHost, Registry, SourceId, app, open_registry, source};
use honeyamp_core::net::account;
use source::{Kind, Page, Reply, Request};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Scope {
    source: SourceId,
    locale: &'static str,
    epoch: u64,
    session: u64,
    account: Option<(String, u64)>,
}

impl Scope {
    pub(super) fn new(registry: &Registry, source: SourceId, session: u64, locale: &'static str) -> Option<Self> {
        let (id, digest) = &source;
        let epoch = registry.cache_epoch(id, *digest).ok()?;
        let account = if registry.get(id).ok()?.manifest.has_account() {
            let key = registry.account_key(id, *digest).ok()?;
            Some((key.clone(), account::revision(&key)))
        } else {
            None
        };
        Some(Self { source, locale, epoch, session, account })
    }

    pub(super) fn current(&self, registry: &Registry) -> bool {
        let (id, digest) = &self.source;
        self.locale == honeyamp_i18n::locale()
            && registry.session_epoch(id, *digest).ok() == Some(self.session)
            && registry.cache_epoch(id, *digest).ok() == Some(self.epoch)
            && registry.selections().is_ok_and(|s| s.get(source::SOURCE) == Some(id))
            && self.account.as_ref().is_none_or(|(key, revision)| account::revision(key) == *revision)
    }
}

#[derive(Default)]
pub(super) struct Pages {
    pub(super) modules: honeyamp_plugins::wasm::ModuleCache,
    pub(super) cache: cache::Cache<(Scope, Request), Reply>,
    pub(super) retired: AtomicBool,
}

impl Directory {
    pub(super) fn invalidate_tabs(&self, tabs: &[&str]) {
        self.pages.cache.invalidate(|(_, req)| matches!(req, Request::Browse {tab,..} if tabs.contains(&tab.as_str())));
    }

    pub(super) fn invalidate_pages(&mut self) {
        self.pages.retired.store(true, Ordering::Release);
        self.pages = Arc::default();
        self.warmer = None;
    }
}

pub(super) fn eligible(req: &Request) -> bool {
    matches!(req, Request::Browse { .. } | Request::Search { .. } | Request::Detail { .. })
}

fn albums(page: &Page) -> Vec<String> {
    let mut ids = Vec::new();
    if page.prefetch_albums {
        for item in &page.items {
            if item.kind == Kind::Album && item.open && !ids.contains(&item.id) {
                ids.push(item.id.clone());
                if ids.len() == 20 {
                    break;
                }
            }
        }
    }
    ids
}

pub(super) type Warmer = async_channel::Sender<(Scope, Vec<String>)>;

pub(super) fn warmer(cx: &mut App) -> impl FnOnce(Scope, &Page) + Send + use<> {
    let tx = if app::state(cx).config.network.data_saver {
        None
    } else if let Some(tx) = &cx.default_global::<Directory>().warmer {
        Some(tx.clone())
    } else {
        // One active batch and at most one waiting page per selection.
        let (tx, rx) = async_channel::bounded::<(Scope, Vec<String>)>(1);
        let directory = cx.default_global::<Directory>();
        directory.warmer = Some(tx.clone());
        let pages = directory.pages.clone();
        cx.spawn(async move |cx| {
            while let Ok((scope, ids)) = rx.recv().await {
                for id in ids {
                    cx.background_executor().timer(Duration::from_secs(2)).await;
                    let Some(host) = cx.update(|cx| {
                        if pages.retired.load(Ordering::Acquire)
                            || app::state(cx).config.network.data_saver
                            || super::active_library(cx).as_ref() != Some(&scope.source)
                        {
                            return None;
                        }
                        let mut host = PlayerHost::new(cx);
                        host.prefetch = true;
                        Some(BrowseHost(host))
                    }) else {
                        break;
                    };
                    let batch = pages.clone();
                    let scope = scope.clone();
                    if cx.background_spawn(async move { batch.warm(scope, id, host) }).await.is_err() {
                        break;
                    }
                }
            }
        })
        .detach();
        Some(tx)
    };
    move |scope, page| {
        let Some(tx) = tx else { return };
        let ids = albums(page);
        if !ids.is_empty() {
            let _ = tx.try_send((scope, ids));
        }
    }
}

impl Pages {
    fn consecutive(&self, scope: &Scope, mut request: Request) -> Vec<(Request, Box<Page>)> {
        let mut pages = Vec::new();
        let mut count = 0;
        while pages.len() < 128 && count < 4096 {
            let Some(Reply::Page(page)) = self.cache.ready(&(scope.clone(), request.clone())) else { break };
            count += page.items.len();
            let next = page.next_cursor.clone();
            pages.push((request.clone(), page));
            let (Request::Browse { cursor, .. } | Request::Search { cursor, .. }) = &mut request else { break };
            *cursor = next;
            if cursor.is_none() || pages.iter().any(|(old, _)| old == &request) {
                break;
            }
        }
        pages
    }

    fn warm(&self, scope: Scope, id: String, mut host: BrowseHost) -> Result<(), String> {
        let registry = open_registry()?.with_module_cache(&self.modules);
        let (plugin, digest) = &scope.source;
        if self.retired.load(Ordering::Acquire)
            || !host.0.online.allowed()
            || host.0.online.server(plugin).is_some()
            || !scope.current(&registry)
        {
            return Err("Source changed.".into());
        }
        let req = Request::Detail { id, cursor: None };
        self.cache.warm((scope.clone(), req.clone()), || {
            registry.invoke_source_at(plugin, *digest, scope.session, &req, &mut host)
        })
    }
}

// Read the whole warm prefix under one grant check. Never start a network
// request here: the caller owns pacing and failure recovery.
type SaveIndex = Box<dyn FnOnce(Page) + Send>;

// A disk index supplies descriptions only. The first page in the current
// account must explicitly cover every playable ID before we can offer Add.
fn liked_actions(page: &mut Page, add: bool) {
    for row in &mut page.items {
        row.playlist_edit = (add && row.play && row.kind == Kind::Track)
            .then(|| Box::new(source::playlist::Edits { add: true, remove: None }));
    }
}

pub(crate) fn cached_list(
    source: SourceId,
    request: Request,
    original: &Page,
    cx: &mut App,
) -> impl FnOnce() -> (Vec<(Request, Box<Page>)>, Option<SaveIndex>) + use<> {
    let pages = cx.try_global::<Directory>().and_then(|d| Some((d.pages.clone(), d.session(&source.0, source.1)?)));
    let host = PlayerHost::new(cx);
    let add = original.playlist_add_for_queue_ids;
    let index = (original.liked_collection
        && original.sections.is_empty()
        && original.queue_ids.len() > original.items.len()
        && original.items.iter().zip(&original.queue_ids).all(|(item, id)| &item.id == id))
    .then(|| crate::player::with(cx, |p, _| p.media_cache()))
    .flatten()
    .map(|media| (media, original.queue_ids[original.items.len()..].to_vec()));
    move || {
        let Some((pages, session)) = pages else { return Default::default() };
        let Ok(registry) = open_registry() else { return Default::default() };
        let Some(scope) = Scope::new(&registry, source, session, host.locale) else { return Default::default() };
        let mut rows = pages.consecutive(&scope, request.clone());
        let current = || {
            host.online.allowed()
                && host.online.server(&scope.source.0).is_none()
                && !host.scope.load(Ordering::Acquire)
                && !pages.retired.load(Ordering::Acquire)
                && scope.current(&registry)
        };
        if !current() {
            return Default::default();
        }
        let (Some((media, ids)), Request::Browse { tab, cursor }) = (index, request) else {
            return (rows, None);
        };
        let (id, digest) = &scope.source;
        let Some(cache) = honeyamp_core::media_cache::SourceCache::new(&registry, id, *digest, &media, scope.locale)
        else {
            return (rows, None);
        };
        let next = rows.last().map_or(cursor, |(_, p)| p.next_cursor.clone());
        let mut suffix = ids.as_slice();
        for row in rows.iter().flat_map(|(_, page)| &page.items) {
            let Some((head, tail)) = suffix.split_first() else { return (rows, None) };
            if head != &row.id {
                return (rows, None);
            }
            suffix = tail;
        }
        if next.is_some()
            && let Some(mut page) = cache.liked_suffix(&tab, suffix)
        {
            if !current() {
                return Default::default();
            }
            liked_actions(&mut page, add);
            rows.push((Request::Browse { tab, cursor: next }, Box::new(page)));
            return (rows, None);
        }
        let save: SaveIndex = Box::new(move |page| {
            let (id, digest) = &scope.source;
            if let Some(cache) =
                honeyamp_core::media_cache::SourceCache::new(&registry, id, *digest, &media, scope.locale)
                && !pages.retired.load(Ordering::Acquire)
                && scope.current(&registry)
            {
                cache.save_liked(&tab, &page);
            }
        });
        (rows, Some(save))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn indexed_likes_only_offer_add_for_playable_rows_with_live_permission() {
        let req = Request::Browse { tab: "likes".into(), cursor: None };
        let Reply::Page(mut page) = req
            .reply(json!({"items":[
                {"id":"a","kind":"track","title":"Rain","liked":true,"play":true},
                {"id":"b","kind":"track","title":"Unavailable","liked":true}
            ]}))
            .unwrap()
        else {
            panic!()
        };
        liked_actions(&mut page, true);
        let edits = page.items[0].playlist_edit.as_ref().unwrap();
        assert!(edits.add && edits.remove.is_none());
        assert!(page.items[1].playlist_edit.is_none());
        liked_actions(&mut page, false);
        assert!(page.items.iter().all(|row| row.playlist_edit.is_none()));
    }

    #[test]
    fn cached_collection_search_keeps_queries_and_scopes_separate() {
        let scope = Scope {
            source: ("music".into(), [1; 32]),
            locale: "en",
            epoch: 1,
            session: 8,
            account: Some(("a".into(), 1)),
        };
        let pages = Pages::default();
        let search = |q: &str, cursor: &str| Request::Search { query: q.into(), cursor: Some(cursor.into()) };
        for (q, cursor, next) in [("saved", "a", "b"), ("saved", "b", "c"), ("other", "c", "d")] {
            let req = search(q, cursor);
            pages
                .cache
                .load((scope.clone(), req.clone()), || {
                    req.reply(json!({"items":[{"kind":"track","id":"a","title":"Sky"}],"next_cursor":next}))
                })
                .unwrap();
        }
        assert_eq!(pages.consecutive(&scope, search("saved", "a")).len(), 2);
        let mut changed = scope.clone();
        changed.epoch += 1;
        assert!(pages.consecutive(&changed, search("saved", "a")).is_empty());
        changed = scope;
        changed.account = Some(("a".into(), 2));
        assert!(pages.consecutive(&changed, search("saved", "a")).is_empty());
    }

    #[test]
    fn cached_scan_follows_only_contiguous_pages_of_the_current_account() {
        let scope = Scope {
            source: ("music".into(), [1; 32]),
            locale: "en",
            epoch: 1,
            session: 8,
            account: Some(("a".into(), 1)),
        };
        let pages = Pages::default();
        let request = |n: usize| Request::Browse { tab: "likes".into(), cursor: Some(n.to_string()) };
        let save = |n: usize, next: usize| {
            let items = (0..24)
                .map(|i| json!({"id":format!("track:{}", n*24+i),"kind":"track","title":"Sky"}))
                .collect::<Vec<_>>();
            pages
                .cache
                .load((scope.clone(), request(n)), || {
                    request(n).reply(json!({"items":items,"next_cursor":next.to_string()}))
                })
                .unwrap();
        };
        for n in 1..95 {
            if n != 2 {
                save(n, n + 1);
            }
        }
        assert_eq!(pages.consecutive(&scope, request(1)).len(), 1);
        save(2, 3);
        save(95, 1);

        let rows = pages.consecutive(&scope, request(1));

        assert_eq!(rows.len(), 95);
        assert_eq!(rows[94].1.items[23].id, "track:2303");
        let mut changed = scope.clone();
        changed.account = Some(("a".into(), 2));
        assert!(pages.consecutive(&changed, request(1)).is_empty());
        changed.account = Some(("b".into(), 1));
        assert!(pages.consecutive(&changed, request(1)).is_empty());
    }

    #[test]
    fn only_opted_in_open_albums_are_warmed_once_in_page_order() {
        let request = Request::Browse { tab: "collection".into(), cursor: None };
        let mut items = vec![
            json!({"kind":"album","id":"closed","title":"Closed"}),
            json!({"kind":"artist","id":"artist","title":"Artist","open":true}),
        ];
        for id in 0..10 {
            let album = json!({"kind":"album","id":id.to_string(),"title":"Album","open":true});
            items.extend([album.clone(), album]);
        }
        let Reply::Page(mut page) = request.reply(json!({"items":items})).unwrap() else { panic!() };
        assert!(albums(&page).is_empty());
        page.prefetch_albums = true;
        assert_eq!(albums(&page), ["0", "1", "2", "3", "4", "5", "6", "7", "8", "9"]);
    }

    #[test]
    fn playback_and_form_data_bypass_the_cache() {
        assert!(!eligible(&Request::Resolve { id: "track".into() }));
        assert!(!eligible(&Request::Submit { id: "form".into(), fields: Default::default(), cursor: None }));
    }
}
