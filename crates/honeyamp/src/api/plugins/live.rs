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
    account: Option<(String, u64)>,
}

impl Scope {
    pub(super) fn new(registry: &Registry, source: SourceId, locale: &'static str) -> Option<Self> {
        let (id, digest) = &source;
        let epoch = registry.cache_epoch(id, *digest).ok()?;
        let account = if registry.get(id).ok()?.manifest.account.is_some() {
            let key = registry.account_key(id, *digest).ok()?;
            Some((key.clone(), account::revision(&key)))
        } else {
            None
        };
        Some(Self { source, locale, epoch, account })
    }

    pub(super) fn current(&self, registry: &Registry) -> bool {
        let (id, digest) = &self.source;
        self.locale == honeyamp_i18n::locale()
            && registry.cache_epoch(id, *digest).ok() == Some(self.epoch)
            && registry.selections().is_ok_and(|s| s.get(source::SOURCE) == Some(id))
            && self.account.as_ref().is_none_or(|(key, revision)| account::revision(key) == *revision)
    }
}

#[derive(Default)]
pub(super) struct Pages {
    pub(super) cache: cache::Cache<(Scope, Request), Reply>,
    pub(super) retired: AtomicBool,
}

impl Directory {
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
    fn warm(&self, scope: Scope, id: String, mut host: BrowseHost) -> Result<(), String> {
        let registry = open_registry()?;
        let (plugin, digest) = &scope.source;
        if self.retired.load(Ordering::Acquire)
            || !host.0.online.allowed()
            || host.0.online.server(plugin).is_some()
            || !scope.current(&registry)
        {
            return Err("Source changed.".into());
        }
        let req = Request::Detail { id, cursor: None };
        self.cache.warm((scope.clone(), req.clone()), || registry.invoke_source(plugin, *digest, &req, &mut host))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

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
