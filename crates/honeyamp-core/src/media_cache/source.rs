//! Short-lived display snapshots. The live reply supplies actions, IDs and signed URLs.
mod liked;

use super::{MediaCache, Store, key};
use crate::net::unix_now;
use honeyamp_plugins::{
    Registry,
    source::{ArtworkUrl, Kind, Page, Reply, Request, SOURCE},
};
use std::time::Duration;

pub struct SourceCache<'a> {
    registry: &'a Registry,
    id: &'a str,
    digest: [u8; 32],
    epoch: u64,
    scope: [u8; 32],
    store: Store,
    locale: &'static str,
}

impl<'a> SourceCache<'a> {
    pub fn new(
        registry: &'a Registry,
        id: &'a str,
        digest: [u8; 32],
        cache: &MediaCache,
        locale: &'static str,
    ) -> Option<Self> {
        Self::with_store(registry, id, digest, cache.metadata.clone(), locale)
    }

    pub fn for_profile(registry: &'a Registry, id: &'a str, digest: [u8; 32]) -> Option<Self> {
        let store = Store::new(&crate::paths::cache_dir()?, "metadata-v1.sqlite", super::METADATA);
        Self::with_store(registry, id, digest, store, honeyamp_i18n::locale())
    }

    fn with_store(
        registry: &'a Registry,
        id: &'a str,
        digest: [u8; 32],
        store: Store,
        locale: &'static str,
    ) -> Option<Self> {
        let epoch = registry.cache_epoch(id, digest).ok()?;
        let plugin = registry.get(id).ok()?;
        let account =
            if plugin.manifest.has_account() { registry.account_key(id, digest).ok()? } else { String::new() };
        let scope = key(&[id.as_bytes(), &digest, &epoch.to_le_bytes(), account.as_bytes()]);
        Some(Self { registry, id, digest, epoch, scope, store, locale })
    }

    pub fn current(&self) -> bool {
        self.registry.cache_epoch(self.id, self.digest).ok() == Some(self.epoch)
            && self.registry.selections().is_ok_and(|s| s.get(SOURCE).is_some_and(|id| id == self.id))
    }

    fn get(&self, id: &[u8; 32], max: usize) -> Option<Vec<u8>> {
        self.get_with_expiry(id, max).map(|(bytes, _)| bytes)
    }

    fn get_with_expiry(&self, id: &[u8; 32], max: usize) -> Option<(Vec<u8>, u64)> {
        let mut bytes = self.store.get(id, max.checked_add(8)?)?;
        let expires = u64::from_le_bytes(bytes.get(..8)?.try_into().ok()?);
        if unix_now() >= expires || !self.current() {
            return None;
        }
        bytes.drain(..8);
        Some((bytes, expires))
    }

    fn put(&self, id: &[u8; 32], bytes: &[u8], lifetime: Duration) {
        if self.current() {
            let expires = unix_now().saturating_add(lifetime.as_secs());
            self.store.put(id, &[expires.to_le_bytes().as_slice(), bytes].concat());
        }
    }

    fn cover_key(&self, url: &ArtworkUrl) -> [u8; 32] {
        key(&[&self.scope, b"art", url.as_str().as_bytes()])
    }

    /// Keep a reference to the normal thumbnail cache with an audio cache entry.
    /// The two requests may finish in either order. Never store a signed URL.
    pub(crate) fn cover_reference(&self, url: &ArtworkUrl) -> Option<([u8; 32], [u8; 32])> {
        url.allowed(self.registry, self.id, self.digest).then(|| (self.scope, self.cover_key(url)))
    }

    pub(crate) fn cover_scope(&self) -> &[u8; 32] {
        &self.scope
    }

    pub(crate) fn referenced_cover(&self, id: &[u8; 32], max: usize) -> Option<(Vec<u8>, u64)> {
        self.get_with_expiry(id, max)
    }

    /// Check only the expiry header, once per distinct cover. Decoding and
    /// recency updates wait until the listener scrolls the image into view.
    pub(crate) fn fresh_covers(&self, references: &mut std::collections::HashMap<String, [u8; 32]>) -> Option<()> {
        if references.is_empty() {
            return Some(());
        }
        let generation = self.store.generation();
        if !self.store.readable() {
            return None;
        }
        let db = self.store.existing_cache(super::PLAYBACK_WAIT).ok()??;
        let mut query = db.prepare("SELECT substr(data,1,8) FROM entries WHERE id=?1").ok()?;
        let now = unix_now();
        let mut seen = std::collections::HashMap::new();
        references.retain(|_, id| {
            *seen.entry(*id).or_insert_with(|| {
                query.query_row([*id], |r| r.get::<_, [u8; 8]>(0)).is_ok_and(|bytes| u64::from_le_bytes(bytes) > now)
            })
        });
        (self.current() && self.store.generation() == generation).then_some(())
    }

    pub fn cover(&self, url: &ArtworkUrl, max: usize) -> Option<Vec<u8>> {
        self.cover_with_expiry(url, max).map(|(bytes, _)| bytes)
    }

    /// Copying a thumbnail into the offline library must not restart its HTTP lifetime.
    pub fn cover_with_expiry(&self, url: &ArtworkUrl, max: usize) -> Option<(Vec<u8>, u64)> {
        if !url.allowed(self.registry, self.id, self.digest) {
            return None;
        }
        self.get_with_expiry(&self.cover_key(url), max)
    }

    pub fn save_cover(&self, url: &ArtworkUrl, bytes: &[u8], lifetime: Duration) {
        if url.allowed(self.registry, self.id, self.digest) {
            self.put(&self.cover_key(url), bytes, lifetime);
        }
    }

    fn page_key(&self, req: &Request) -> Option<[u8; 32]> {
        if !matches!(
            req,
            Request::Browse { cursor: None, .. }
                | Request::Search { cursor: None, .. }
                | Request::Detail { cursor: None, .. }
        ) {
            return None;
        }
        let params = serde_json::to_vec(&req.params().ok()?).ok()?;
        Some(key(&[&self.scope, b"page", self.locale.as_bytes(), req.method().as_bytes(), &params]))
    }

    pub fn preview(&self, req: &Request) -> Option<Page> {
        let bytes = self.get(&self.page_key(req)?, 2 << 20)?;
        let Reply::Page(page) = req.reply(serde_json::from_slice(&bytes).ok()?).ok()? else { return None };
        Some(*page)
    }

    pub fn save_preview(&self, req: &Request, page: &Page) {
        if let Some(id) = self.page_key(req)
            && let Some(data) = snapshot(page)
        {
            self.put(&id, &data, Duration::from_secs(3600));
        }
    }
}

fn snapshot(page: &Page) -> Option<Vec<u8>> {
    if page.form.is_some() || page.items.is_empty() {
        return None;
    }
    let mut page = page.clone();
    page.next_cursor = None;
    page.links.clear();
    page.subject = None;
    page.action_labels.clear();
    page.categories.clear();
    page.selected_category = None;
    for (index, item) in page.items.iter_mut().enumerate() {
        item.id = index.to_string();
        item.artist_id = None;
        item.album_id = None;
        item.actions = None;
        item.radio_cursor = (item.kind == Kind::Station).then(|| "preview".into());
        item.open = false;
        item.play = item.kind == Kind::Station;
    }
    serde_json::to_vec(&page).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn previews_drop_provider_handles_and_signed_links() {
        let request = Request::Detail { id: "private-detail".into(), cursor: None };
        let Reply::Page(page) = request
            .reply(json!({
                "items":[{"kind":"station", "id":"private-id", "title":"Radio", "play":true,
                    "radio_cursor":"private-state", "artwork":"https://art.example.org/private-url"}],
                "links":[{"id":"private-detail","title":"More"}],
                "heading":{"title":"Artist","artwork":"https://art.example.org/private-artist"},
                "subject":{"kind":"artist","id":"private-detail","title":"Artist"},
                "next_cursor":"private-next"
            }))
            .unwrap()
        else {
            panic!()
        };
        let data = snapshot(&page).unwrap();
        assert!(!String::from_utf8_lossy(&data).contains("private"));
        assert!(request.reply(serde_json::from_slice(&data).unwrap()).is_ok());
    }
}
