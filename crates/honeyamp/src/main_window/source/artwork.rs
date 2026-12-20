//! Fetch thumbnails only for rows near the viewport. The player never persists source URLs.
use super::{MainWindow, Page, api};
use crate::main_window::setup;
use gpui::{App, AppContext, Context, RenderImage, ScrollHandle, Window};
use honeyamp_core::net::plugin_http;
use honeyamp_plugins::{Registry, source::ArtworkUrl};
use honeyamp_ui::{
    images::ImageStore,
    motion::{Clock, Motion, Tween},
};
use std::{
    collections::HashMap,
    ops::Range,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

const MAX_BYTES: usize = 2 * 1024 * 1024;
const WORKERS: usize = 2;
pub(super) const ROW_HEIGHT: f32 = 48.;

#[derive(Default)]
pub(super) struct Artwork {
    grid: bool,
    // At most one page, including failed lookups so redraws do not retry them.
    ready: HashMap<ArtworkUrl, Option<(Arc<RenderImage>, Tween)>>,
    pending: HashMap<ArtworkUrl, Arc<AtomicBool>>,
    retry_after: Option<Instant>,
}

impl Drop for Artwork {
    fn drop(&mut self) {
        self.clear();
    }
}

fn nearby(offset: f32, height: f32, count: usize) -> Range<usize> {
    let first = (offset / ROW_HEIGHT).floor() as usize;
    let last = ((offset + height.max(ROW_HEIGHT)) / ROW_HEIGHT).ceil() as usize;
    first.saturating_sub(2).min(count)..last.saturating_add(2).min(count)
}

impl Artwork {
    pub(super) fn clear(&mut self) {
        self.ready.clear();
        // Keep cancelled jobs in the limit until the workers actually return.
        for cancel in self.pending.values() {
            cancel.store(true, Ordering::Release);
        }
    }

    pub(super) fn update(
        &mut self,
        source: Option<&api::SourceId>,
        page: Option<&Page>,
        grid: Option<Range<usize>>,
        scroll: &ScrollHandle,
        tracks: &[(super::AlbumKey, &ArtworkUrl)],
        cx: &mut Context<MainWindow>,
    ) {
        let online = setup::plugin_network(cx);
        let (Some(source), Some(page)) = (source, page) else { return self.clear() };
        if !online.allowed() || api::selected_source(cx).as_ref() != Some(source) {
            return self.clear();
        }
        if self.grid != grid.is_some() {
            self.clear();
            self.grid = grid.is_some();
        }
        let offset = -f32::from(scroll.offset().y);
        let rows = grid.unwrap_or_else(|| nearby(offset, f32::from(scroll.bounds().size.height), page.items.len()));
        let wanted = page
            .heading
            .iter()
            .filter_map(|h| h.artwork.as_ref())
            .chain(tracks.iter().map(|(_, url)| *url))
            .chain(page.items[rows].iter().filter_map(|row| row.artwork.as_ref()));
        for (url, cancel) in &self.pending {
            if !wanted.clone().any(|u| u == url) {
                cancel.store(true, Ordering::Release);
            }
        }
        self.ready.retain(|url, _| wanted.clone().any(|item| item == url));
        if self.retry_after.is_some_and(|until| Instant::now() < until) {
            return;
        }
        for url in wanted {
            if self.pending.len() >= WORKERS {
                break;
            }
            if self.ready.contains_key(url) || self.pending.contains_key(url) {
                continue;
            }
            let cancel = Arc::new(AtomicBool::new(false));
            self.pending.insert(url.clone(), cancel.clone());
            let source = source.clone();
            let url = url.clone();
            let online = online.clone();
            let side = if self.grid { 320 } else { 96 };
            let job = cx.background_spawn(async move {
                let active = || online.allowed() && !cancel.load(Ordering::Acquire);
                let result = fetch(&source, &url, side, active, online.server(&source.0));
                (source, url, online, result)
            });
            cx.spawn(async move |this, cx| {
                let (source, url, online, result) = job.await;
                let _ = this.update(cx, |main, cx| {
                    let art = &mut main.source.artwork;
                    let Some(cancel) = art.pending.remove(&url) else { return };
                    if !cancel.load(Ordering::Acquire) && online.allowed() && api::selected_source(cx) == Some(source) {
                        match result {
                            Err(delay) => art.retry_after = Instant::now().checked_add(delay),
                            Ok(image) => {
                                let clock = Clock::global(cx);
                                let fade = clock.tween_at(clock.now(), 0., 1., Motion::COVER);
                                art.ready.insert(url, image.map(|image| (image, fade)));
                            }
                        }
                    }
                    main.center.update(cx, |_, cx| cx.notify());
                });
            })
            .detach();
        }
    }

    pub(super) fn cover(&self, url: &ArtworkUrl) -> Option<Arc<RenderImage>> {
        Some(self.ready.get(url)?.as_ref()?.0.clone())
    }

    pub(super) fn image(&self, url: &ArtworkUrl, window: &Window, cx: &App) -> Option<(Arc<RenderImage>, f32)> {
        let (image, fade) = self.ready.get(url)?.as_ref()?;
        ImageStore::track(cx, image);
        let now = Clock::global(cx).now();
        if !fade.done(now) {
            honeyamp_ui::debug::animate(window, cx, "source artwork");
        }
        Some((image.clone(), fade.value(now)))
    }
}

pub(crate) fn fetch(
    source: &api::SourceId,
    url: &ArtworkUrl,
    side: u32,
    active: impl Fn() -> bool,
    server: Option<&plugin_http::PrivateServer>,
) -> Result<Option<Arc<RenderImage>>, Duration> {
    let Some(dir) = honeyamp_core::paths::data_dir().filter(|_| active()) else { return Ok(None) };
    let Ok(registry) = Registry::open(&dir.join("plugins.sqlite")) else { return Ok(None) };
    let Ok(host) = plugin_http::domain(url.as_str()) else { return Ok(None) };
    let cache = server
        .is_none()
        .then(|| honeyamp_core::media_cache::SourceCache::for_profile(&registry, &source.0, source.1))
        .flatten();
    let allowed =
        || active() && url.allowed(&registry, &source.0, source.1) && cache.as_ref().is_none_or(|c| c.current());
    if allowed()
        && let Some(bytes) = cache.as_ref().and_then(|c| c.cover(url, MAX_BYTES))
        && let Some(image) = crate::backend::playlist_image(&bytes, side)
    {
        return Ok(allowed().then_some(image));
    }
    let Ok((response, retry, lifetime)) =
        plugin_http::fetch_media(url.as_str(), &host, MAX_BYTES, Duration::from_secs(5), allowed, server)
    else {
        return Ok(None);
    };
    let image = decode(&response, retry, side, allowed)?;
    if image.is_some()
        && let (Some(cache), Some(ttl)) = (&cache, lifetime)
        && allowed()
    {
        cache.save_cover(url, &response.body, ttl);
    }
    Ok(image.filter(|_| allowed()))
}

fn decode(
    response: &honeyamp_core::net::HttpResponse,
    retry: Option<Duration>,
    side: u32,
    allowed: impl Fn() -> bool,
) -> Result<Option<Arc<RenderImage>>, Duration> {
    if response.status == 429 {
        return Err(retry.unwrap_or(Duration::from_secs(60)).max(Duration::from_secs(1)));
    }
    if response.status != 200 || response.body.len() > MAX_BYTES || !allowed() {
        return Ok(None);
    }
    // The cover decoder bounds dimensions and accepts only JPEG and PNG.
    Ok(crate::backend::playlist_image(&response.body, side).filter(|_| allowed()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_complete_bounded_images_survive_while_consent_is_live() {
        use honeyamp_core::net::HttpResponse;
        let png = include_bytes!("../../../../../assets/icon/menu-bar-template.png");
        let response = |status| HttpResponse { status, body: png.to_vec() };
        assert!(decode(&response(200), None, 320, || true).unwrap().is_some());
        assert!(decode(&response(206), None, 96, || true).unwrap().is_none());
        let revoked = AtomicBool::new(false);
        assert!(decode(&response(200), None, 96, || !revoked.swap(true, Ordering::Relaxed)).unwrap().is_none());
        let mut oversized = response(200);
        oversized.body.resize(MAX_BYTES + 1, 0);
        assert!(decode(&oversized, None, 96, || true).unwrap().is_none());
        let svg = HttpResponse { status: 200, body: b"<svg/>".to_vec() };
        assert!(decode(&svg, None, 96, || true).unwrap().is_none());
        let delay = Duration::from_secs(100);
        assert_eq!(decode(&response(429), Some(delay), 96, || true).err(), Some(delay));
    }

    #[test]
    fn viewport_is_bounded_even_before_layout_and_after_a_shorter_page() {
        assert_eq!(nearby(0., 0., 100), 0..3);
        assert_eq!(nearby(480., 480., 100), 8..22);
        assert_eq!(nearby(482., 480., 100), 8..23);
        assert_eq!(nearby(480., 480., 3), 3..3);
        assert_eq!(nearby(0., 0., 0), 0..0);
    }

    #[test]
    fn hiding_the_browser_cancels_workers_without_reusing_their_slots() {
        let mut art = Artwork::default();
        let url: ArtworkUrl = serde_json::from_str(r#""https://art.example.org/a""#).unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        art.pending.insert(url.clone(), cancel.clone());
        art.ready.insert(url, None);
        art.clear();
        assert!(art.ready.is_empty());
        assert!(cancel.load(Ordering::Acquire));
        assert_eq!(art.pending.len(), 1);
    }
}
