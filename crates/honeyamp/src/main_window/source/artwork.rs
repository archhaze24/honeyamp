//! Fetch thumbnails only for rows near the viewport. The player never persists source URLs.
use super::{Location, MainWindow, api};
use crate::main_window::setup;
use gpui::{App, AppContext, Context, RenderImage, Window};
use honeyamp_core::net::plugin_http;
use honeyamp_plugins::{Registry, source::ArtworkUrl};
use honeyamp_ui::{
    images::ImageStore,
    motion::{Clock, Motion, Tween},
    tint::CoverColors,
};
use std::{
    collections::{HashMap, HashSet, VecDeque},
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

// A 320 px grid cover takes at most 400 KiB. Keep up to 25 MiB beyond
// the active viewport. A small row thumbnail cannot replace a grid cover.
const RECENT: usize = 64;

pub(super) struct Picture {
    pub image: Arc<RenderImage>,
    pub colors: Option<CoverColors>,
    pub fade: Tween,
}

fn measure(image: &RenderImage) -> Option<CoverColors> {
    let size = image.size(0);
    honeyamp_ui::images::cover_colors_bgra(
        i32::from(size.width) as u32,
        i32::from(size.height) as u32,
        image.as_bytes(0)?,
    )
}

#[derive(Default)]
pub(super) struct Artwork {
    history_lookup: Option<Arc<()>>,
    history_attempted: HashSet<String>,
    grid: bool,
    // Source pages are append-only within a revision. Reconcile the visible
    // URLs once, even when it takes many worker completions to fill the page.
    viewport: Option<(u64, Range<usize>)>,
    settled: bool,
    // At most one page, including failed lookups so redraws do not retry them.
    ready: HashMap<ArtworkUrl, Option<Picture>>,
    recent: VecDeque<(bool, ArtworkUrl, Picture)>,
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
        self.recent.clear();
        self.ready.clear();
        self.suspend();
    }

    fn retain(&mut self, keep: impl Fn(&ArtworkUrl) -> bool) {
        for (url, picture) in self.ready.extract_if(|url, _| !keep(url)) {
            if let Some(picture) = picture {
                self.recent.push_front((self.grid, url, picture));
            }
        }
        self.recent.truncate(RECENT);
    }

    fn restore(&mut self, url: &ArtworkUrl) {
        if let Some(index) = self.recent.iter().position(|(grid, key, _)| *grid == self.grid && key == url)
            && let Some((_, key, picture)) = self.recent.remove(index)
        {
            self.ready.insert(key, Some(picture));
        }
    }

    pub(super) fn invalidate_rows(&mut self) {
        self.viewport = None;
    }

    pub(super) fn suspend(&mut self) {
        self.history_lookup = None;
        self.history_attempted.clear();
        self.viewport = None;
        self.settled = false;
        self.retain(|_| false);
        // Keep cancelled jobs in the limit until the workers actually return.
        for cancel in self.pending.values() {
            cancel.store(true, Ordering::Release);
        }
    }

    // History persists IDs, never provider URLs. Rehydrate visible rows in
    // one batch and keep the result for subsequent visits in this session.
    fn restore_history(
        &mut self,
        source: &api::SourceId,
        loc: &Location,
        rows: Range<usize>,
        cx: &mut Context<MainWindow>,
    ) {
        use honeyamp_core::store::PlaylistTrack;
        let history = if loc.page.recent_title.is_some()
            && loc.page.sections.get(1).is_some_and(|s| Some(&s.title) == loc.page.recent_title.as_ref())
        {
            1..loc.page.sections.get(2).map_or(loc.page.items.len(), |s| s.start)
        } else if matches!(&loc.request, super::Request::Detail { id, .. } if id == super::history::ALL) {
            0..loc.page.items.len()
        } else {
            return;
        };
        if self.history_lookup.is_some() {
            return;
        }
        let tracks: Vec<_> = rows
            .filter(|i| history.contains(i))
            .map(|i| &loc.page.items[i])
            .filter(|item| item.artwork.is_none() && item.kind == super::Kind::Track)
            .filter(|item| self.history_attempted.insert(item.id.clone()))
            .map(|item| PlaylistTrack::Provider { provider: source.0.clone(), id: item.id.clone() })
            .collect();
        if tracks.is_empty() {
            return;
        }
        let token = Arc::new(());
        let weak = Arc::downgrade(&token);
        self.history_lookup = Some(token);
        let lookup = api::playlist_preview(cx, weak.clone());
        let source = source.clone();
        let task = cx.background_spawn(async move { lookup(tracks) });
        cx.spawn(async move |this, cx| {
            let tracks = task.await;
            let _ = this.update(cx, |main, cx| {
                if weak.strong_count() == 0
                    || !setup::plugin_network(cx).allowed()
                    || api::selected_source(cx).as_ref() != Some(&source)
                {
                    return;
                }
                let browser = &mut main.source;
                browser.artwork.history_lookup = None;
                browser.artwork.invalidate_rows();
                main.center.update(cx, |_, cx| cx.notify());
                let Some(loc) = browser.current.as_mut() else { return };
                for track in tracks {
                    let PlaylistTrack::Stream(remote) = track else { continue };
                    if remote.provider != source.0 || remote.digest != source.1 || remote.artwork.is_none() {
                        continue;
                    }
                    for row in browser.listened.items.iter_mut().chain(&mut loc.page.items) {
                        if row.kind == super::Kind::Track && row.id == remote.id && row.artwork.is_none() {
                            row.artwork.clone_from(&remote.artwork);
                        }
                    }
                }
            });
        })
        .detach();
    }

    pub(super) fn update(
        &mut self,
        source: Option<&api::SourceId>,
        loc: &Location,
        grid: Option<Range<usize>>,
        tracks: &[(super::AlbumKey, &ArtworkUrl)],
        cx: &mut Context<MainWindow>,
    ) {
        let online = setup::plugin_network(cx);
        let Some(source) = source else { return self.clear() };
        if !online.allowed() || api::selected_source(cx).as_ref() != Some(source) {
            return self.clear();
        }
        if self.grid != grid.is_some() {
            self.suspend();
            self.grid = grid.is_some();
        }
        let page = &loc.page;
        let scroll = &loc.native.scroll;
        let offset = -f32::from(scroll.offset().y);
        let rows = grid.unwrap_or_else(|| nearby(offset, f32::from(scroll.bounds().size.height), page.items.len()));
        // Expanded playlists can change track artwork without moving the grid.
        let viewport = tracks.is_empty().then(|| (loc.native.revision, rows.clone()));
        let unchanged = viewport.is_some() && self.viewport == viewport;
        if !unchanged && viewport.is_some() {
            if self.viewport.as_ref().is_some_and(|(revision, _)| *revision != loc.native.revision) {
                self.history_attempted.clear();
                self.history_lookup = None;
            }
            self.restore_history(source, loc, rows.clone(), cx);
        }
        if unchanged && (self.settled || self.pending.len() >= WORKERS) {
            return;
        }
        let wanted = page
            .heading
            .iter()
            .filter_map(|h| h.artwork.as_ref())
            .chain(tracks.iter().map(|(_, url)| *url))
            .chain(page.items[rows].iter().filter_map(|row| row.artwork.as_ref()));
        if !unchanged {
            self.viewport = viewport;
            self.settled = false;
            self.reconcile(wanted.clone());
        }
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
                let result = fetch(&source, &url, side, active, online.server(&source.0)).map(|image| {
                    image.map(|image| {
                        let colors = if side == 320 { measure(&image) } else { None };
                        (image, colors)
                    })
                });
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
                                let station = main.source.current.as_ref().and_then(|loc| {
                                    loc.page.items.iter().find(|item| {
                                        item.kind == super::Kind::Station && item.artwork.as_ref() == Some(&url)
                                    })
                                });
                                if let (Some(station), Some((cover, _))) = (station, &image) {
                                    main.set_station_image(station.id.clone(), cover.clone(), cx);
                                }
                                main.source
                                    .artwork
                                    .ready
                                    .insert(url, image.map(|(image, colors)| Picture { image, colors, fade }));
                            }
                        }
                    }
                    main.center.update(cx, |_, cx| cx.notify());
                });
            })
            .detach();
        }
        self.settled = self.pending.is_empty();
    }

    fn reconcile<'a>(&mut self, wanted: impl Iterator<Item = &'a ArtworkUrl> + Clone) {
        let urls: HashSet<_> = wanted.clone().collect();
        for (url, cancel) in &self.pending {
            if !urls.contains(url) {
                cancel.store(true, Ordering::Release);
            }
        }
        self.retain(|url| urls.contains(url));
        // Keep request priority even while downloads are throttled.
        for url in wanted {
            if !self.ready.contains_key(url) {
                self.restore(url);
            }
        }
    }

    pub(super) fn cover(&self, url: &ArtworkUrl) -> Option<&Picture> {
        self.ready.get(url)?.as_ref()
    }

    pub(super) fn image(&self, url: &ArtworkUrl, window: &Window, cx: &App) -> Option<(Arc<RenderImage>, f32)> {
        let Picture { image, fade, .. } = self.cover(url)?;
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
    fetch_image(source, url, side, active, server, false)
}

pub(crate) fn fetch_queue(
    source: &api::SourceId,
    url: &ArtworkUrl,
    active: impl Fn() -> bool,
    server: Option<&plugin_http::PrivateServer>,
) -> Result<Option<Arc<RenderImage>>, Duration> {
    fetch_image(source, url, 320, active, server, true)
}

fn queue_allowed(registry: &Registry, source: &api::SourceId, host: &str, session: u64) -> bool {
    registry.session_epoch(&source.0, source.1).ok() == Some(session)
        && registry.get(&source.0).is_ok_and(|item| {
            item.enabled
                && item.digest == source.1
                && item.manifest.permissions.contains(&honeyamp_plugins::Permission::Network(host.to_owned()))
        })
}

fn fetch_image(
    source: &api::SourceId,
    url: &ArtworkUrl,
    side: u32,
    active: impl Fn() -> bool,
    server: Option<&plugin_http::PrivateServer>,
    queued: bool,
) -> Result<Option<Arc<RenderImage>>, Duration> {
    let Some(dir) = honeyamp_core::paths::data_dir().filter(|_| active()) else { return Ok(None) };
    let Ok(registry) = Registry::open(&dir.join("plugins.sqlite")) else { return Ok(None) };
    let Ok(host) = plugin_http::domain(url.as_str()) else { return Ok(None) };
    let cache = server
        .is_none()
        .then(|| honeyamp_core::media_cache::SourceCache::for_profile(&registry, &source.0, source.1))
        .flatten();
    // Queue entries outlive the browser selection. Keep the provider, package,
    // account session and network permission pinned throughout the request.
    let session = if queued { registry.session_epoch(&source.0, source.1).ok() } else { None };
    let allowed = || {
        active()
            && if queued {
                session.is_some_and(|epoch| queue_allowed(&registry, source, &host, epoch))
            } else {
                url.allowed(&registry, &source.0, source.1) && cache.as_ref().is_none_or(|c| c.current())
            }
    };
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
    fn queued_art_requires_live_grants_even_when_the_browser_is_elsewhere() {
        let manifest = honeyamp_plugins::Manifest::parse(
            br#"{
            "api":1,"id":"music","name":"Music","version":"1.0.0","runtime":"wasm",
            "provides":{"honeyamp.music-source":"1.0.0","honeyamp.playback":"1.1.0"},
            "permissions":[{"network":"art.example.org"}]
        }"#,
        )
        .unwrap();
        let package = honeyamp_plugins::Package::build(&manifest, &wat::parse_str("(module)").unwrap()).unwrap();
        let mut registry = Registry::open(":memory:".as_ref()).unwrap();
        registry.install(&package, "local").unwrap();
        let source = ("music".to_owned(), package.digest());
        registry.approve(&source.0, source.1).unwrap();
        let epoch = registry.session_epoch(&source.0, source.1).unwrap();
        let url: ArtworkUrl = serde_json::from_str(r#""https://art.example.org/cover""#).unwrap();
        assert!(!url.allowed(&registry, &source.0, source.1));
        assert!(queue_allowed(&registry, &source, "art.example.org", epoch));
        assert!(!queue_allowed(&registry, &source, "other.example.org", epoch));
        assert!(!queue_allowed(&registry, &source, "art.example.org", epoch + 1));
        registry.revoke(&source.0).unwrap();
        assert!(!queue_allowed(&registry, &source, "art.example.org", epoch));
    }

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
    fn recent_covers_are_bounded_and_do_not_cross_sizes_or_accounts() {
        let mut art = Artwork::default();
        let image = honeyamp_ui::images::render_image(4, 4, [20, 50, 180, 255].repeat(16)).unwrap();
        let colors = measure(&image);
        assert!(colors.unwrap().primary.b > 150);
        let url = |i| serde_json::from_str::<ArtworkUrl>(&format!(r#""https://art.example.org/{i}""#)).unwrap();
        for i in 0..=RECENT {
            art.ready.insert(url(i), Some(Picture { image: image.clone(), colors, fade: Tween::fixed(1.) }));
            art.suspend();
        }
        assert_eq!(art.recent.len(), RECENT);
        art.restore(&url(0));
        assert!(art.ready.is_empty());
        art.grid = true;
        art.restore(&url(RECENT));
        assert!(art.ready.is_empty());
        art.grid = false;
        art.restore(&url(RECENT));
        assert!(Arc::ptr_eq(&art.cover(&url(RECENT)).unwrap().image, &image));
        art.viewport = Some((1, 0..1));
        art.settled = true;
        art.clear();
        assert!(art.viewport.is_none() && !art.settled);
        assert!(art.ready.is_empty() && art.recent.is_empty());
    }

    #[test]
    fn changing_rows_preserves_shared_artwork_and_cancels_only_obsolete_work() {
        let mut art = Artwork::default();
        let url = |i| serde_json::from_str::<ArtworkUrl>(&format!(r#""https://art.example.org/{i}""#)).unwrap();
        let keep = Arc::new(AtomicBool::new(false));
        let cancel = Arc::new(AtomicBool::new(false));
        art.pending.insert(url(1), keep.clone());
        art.pending.insert(url(2), cancel.clone());
        art.ready.insert(url(3), None);
        art.ready.insert(url(4), None);
        art.reconcile([url(1), url(3), url(1)].iter());
        assert!(cancel.load(Ordering::Acquire));
        assert!(!keep.load(Ordering::Acquire));
        assert!(art.ready.contains_key(&url(3)));
        assert!(!art.ready.contains_key(&url(4)));
        assert_eq!(art.pending.len(), WORKERS);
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
