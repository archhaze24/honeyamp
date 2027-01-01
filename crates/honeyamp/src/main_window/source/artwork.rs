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
const WORKERS: usize = 4;
pub(super) const ROW_HEIGHT: f32 = 48.;

// A 320 px grid cover takes at most 400 KiB. Keep up to 25 MiB beyond
// the active viewport. A small row thumbnail cannot replace a grid cover.
const RECENT: usize = 64;
const THUMBNAIL: u32 = 96;
const COVER: u32 = 320;

// A heading can reach 160 logical pixels (320 on Retina). Share the grid
// resolution across displays, even when a row also uses the heading URL.
fn decode_side(grid: bool, heading: Option<&ArtworkUrl>, url: &ArtworkUrl) -> u32 {
    if grid || heading == Some(url) { COVER } else { THUMBNAIL }
}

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
    ready: HashMap<ArtworkUrl, (u32, Option<Picture>)>,
    recent: VecDeque<(u32, ArtworkUrl, Picture)>,
    pending: HashMap<ArtworkUrl, (u32, Arc<AtomicBool>)>,
    // Keep the first failure until the URL leaves the viewport. Redraws
    // must not start another retry or shorten a server's delay.
    retries: HashMap<ArtworkUrl, Instant>,
    retry_after: Option<Instant>,
}

impl Drop for Artwork {
    fn drop(&mut self) {
        self.clear();
    }
}

fn nearby(offset: f32, height: f32, count: usize) -> Range<usize> {
    super::row_window(count, offset, height.max(ROW_HEIGHT), 2)
}

fn tile_order(rows: Range<usize>, visible: Range<usize>, panel: Option<usize>) -> impl Iterator<Item = usize> + Clone {
    let first = visible.start.clamp(rows.start, rows.end);
    let end = visible.end.clamp(first, rows.end);
    panel
        .filter(|i| rows.contains(i))
        .into_iter()
        .chain((first..end).chain(rows.start..first).chain(end..rows.end).filter(move |&i| Some(i) != panel))
}

impl Artwork {
    pub(super) fn clear(&mut self) {
        self.recent.clear();
        self.ready.clear();
        self.suspend();
    }

    fn retain(&mut self, keep: impl Fn(&ArtworkUrl, u32) -> bool) {
        for (url, (side, picture)) in self.ready.extract_if(|url, (side, _)| !keep(url, *side)) {
            if let Some(picture) = picture {
                self.recent.push_front((side, url, picture));
            }
        }
        self.recent.truncate(RECENT);
    }

    fn restore(&mut self, url: &ArtworkUrl, required: u32) {
        if let Some(index) = self.recent.iter().position(|(side, key, _)| *side >= required && key == url)
            && let Some((side, key, picture)) = self.recent.remove(index)
        {
            self.ready.insert(key, (side, Some(picture)));
        }
    }

    pub(super) fn invalidate_rows(&mut self) {
        self.viewport = None;
    }

    pub(super) fn suspend(&mut self) {
        self.history_lookup = None;
        self.history_attempted.clear();
        self.retries.clear();
        self.viewport = None;
        self.settled = false;
        self.retain(|_, _| false);
        // Keep cancelled jobs in the limit until the workers actually return.
        for (_, cancel) in self.pending.values() {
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
        let history = if loc.native.recent_count > 0 {
            1..1 + loc.native.recent_count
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
        let height = f32::from(scroll.bounds().size.height);
        let rows = grid
            .or_else(|| loc.component_rows(offset, height))
            .unwrap_or_else(|| loc.row_items(nearby(offset, height, loc.rows())));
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
        let heading = page.heading.as_ref().and_then(|h| h.artwork.as_ref());
        let panel = loc.native.panel.as_ref().map(|(key, _)| key.0 as usize);
        let order = tile_order(rows, loc.native.visible.clone(), panel);
        let wanted = heading
            .into_iter()
            .chain(tracks.iter().map(|(_, url)| *url))
            .chain(order.filter_map(|index| page.items[index].artwork.as_ref()));
        if !unchanged {
            self.viewport = viewport;
            self.settled = false;
            self.reconcile(wanted.clone(), heading);
            // The first filter frame paints more rows than we request before
            // layout. Reuse decoded covers there without widening the fetch.
            if !self.grid && height <= 0. && !self.recent.is_empty() {
                let painted = loc.row_items(super::visible_rows(loc.rows(), offset, height));
                self.restore_available(page.items[painted].iter().filter_map(|row| row.artwork.as_ref()), heading);
            }
        }
        let now = Instant::now();
        if self.retry_after.is_some_and(|until| now < until) {
            return;
        }
        for url in wanted {
            if self.pending.len() >= WORKERS {
                break;
            }
            if self.ready.contains_key(url)
                || self.pending.contains_key(url)
                || self.retries.get(url).is_some_and(|until| now < *until)
            {
                continue;
            }
            let cancel = Arc::new(AtomicBool::new(false));
            let side = decode_side(self.grid, heading, url);
            self.pending.insert(url.clone(), (side, cancel.clone()));
            let source = source.clone();
            let url = url.clone();
            let online = online.clone();
            let job = cx.background_spawn(async move {
                let active = || online.allowed() && !cancel.load(Ordering::Acquire);
                let result = fetch_image(&source, &url, side, active, online.server(&source.0), None).map(|image| {
                    image.map(|image| {
                        let colors = if side == COVER { measure(&image) } else { None };
                        (image, colors)
                    })
                });
                (source, url, online, result)
            });
            cx.spawn(async move |this, cx| {
                let (source, url, online, result) = job.await;
                let _ = this.update(cx, |main, cx| {
                    let art = &mut main.source.artwork;
                    let Some((required, cancel)) = art.pending.remove(&url) else { return };
                    if !cancel.load(Ordering::Acquire) && online.allowed() && api::selected_source(cx) == Some(source) {
                        match result {
                            Err(failure) => {
                                if let Some(delay) = art.retry(&url, side, failure, Instant::now()) {
                                    cx.spawn(async move |this, cx| {
                                        cx.background_executor().timer(delay).await;
                                        let _ = this.update(cx, |main, cx| {
                                            main.source.artwork.settled = false;
                                            if main.source.active {
                                                main.center.update(cx, |_, cx| cx.notify());
                                            }
                                        });
                                    })
                                    .detach();
                                }
                            }
                            // A row became a heading during the download. Decode
                            // the cached original at the new size on the next pass.
                            Ok(Some(_)) if side < required => {}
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
                                    .insert(url, (side, image.map(|(image, colors)| Picture { image, colors, fade })));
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

    fn retry(&mut self, url: &ArtworkUrl, side: u32, failure: Failure, now: Instant) -> Option<Duration> {
        let delay = match failure {
            Failure::Transient => Duration::from_secs(2),
            Failure::Throttled(delay) => delay,
        };
        let Some(until) = now.checked_add(delay) else {
            self.ready.insert(url.clone(), (side, None));
            return None;
        };
        if matches!(failure, Failure::Throttled(_)) {
            self.retry_after = self.retry_after.max(Some(until));
        }
        if self.retries.insert(url.clone(), until).is_some() {
            self.ready.insert(url.clone(), (side, None));
            // A second 429 still pauses requests for other covers.
            if matches!(failure, Failure::Transient) {
                return None;
            }
        }
        Some(delay)
    }

    fn reconcile<'a>(&mut self, wanted: impl Iterator<Item = &'a ArtworkUrl> + Clone, heading: Option<&ArtworkUrl>) {
        let urls: HashSet<_> = wanted.clone().collect();
        self.retries.retain(|url, _| urls.contains(url));
        let grid = self.grid;
        for (url, (required, cancel)) in &mut self.pending {
            if urls.contains(url) {
                *required = decode_side(grid, heading, url);
            } else {
                cancel.store(true, Ordering::Release);
            }
        }
        self.retain(|url, side| urls.contains(url) && side >= decode_side(grid, heading, url));
        // Keep request priority even while downloads are throttled.
        self.restore_available(wanted, heading);
    }

    fn restore_available<'a>(&mut self, urls: impl Iterator<Item = &'a ArtworkUrl>, heading: Option<&ArtworkUrl>) {
        for url in urls {
            if self.recent.is_empty() {
                break;
            }
            if !self.ready.contains_key(url) {
                self.restore(url, decode_side(self.grid, heading, url));
            }
        }
    }

    pub(super) fn cover(&self, url: &ArtworkUrl) -> Option<&Picture> {
        self.ready.get(url)?.1.as_ref()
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

#[derive(Debug)]
enum Failure {
    Transient,
    Throttled(Duration),
}

// Popup and queue callers make a single attempt and handle server delays.
fn single_attempt(result: Result<Option<Arc<RenderImage>>, Failure>) -> Result<Option<Arc<RenderImage>>, Duration> {
    match result {
        Ok(image) => Ok(image),
        Err(Failure::Transient) => Ok(None),
        Err(Failure::Throttled(delay)) => Err(delay),
    }
}

pub(crate) fn fetch(
    source: &api::SourceId,
    url: &ArtworkUrl,
    side: u32,
    active: impl Fn() -> bool,
    server: Option<&plugin_http::PrivateServer>,
) -> Result<Option<Arc<RenderImage>>, Duration> {
    single_attempt(fetch_image(source, url, side, active, server, None))
}

pub(crate) fn fetch_queue(
    source: &api::SourceId,
    session: u64,
    url: &ArtworkUrl,
    active: impl Fn() -> bool,
    server: Option<&plugin_http::PrivateServer>,
) -> Result<Option<Arc<RenderImage>>, Duration> {
    let result = fetch_image(source, url, COVER, &active, server, Some(session));
    if matches!(result, Err(Failure::Transient)) && active() {
        return single_attempt(fetch_image(source, url, COVER, active, server, Some(session)));
    }
    single_attempt(result)
}

fn queue_allowed(registry: &Registry, source: &api::SourceId, host: &str, session: u64) -> bool {
    registry.session_epoch(&source.0, source.1).ok() == Some(session)
        && registry.get(&source.0).is_ok_and(|item| {
            item.enabled
                && item.digest == source.1
                && item.manifest.permissions.contains(&honeyamp_plugins::Permission::Network(host.to_owned()))
        })
}

/// The decoded image is for display. Only cacheable responses can also supply
/// the original encoded bytes for a local copy.
struct Decoded {
    image: Arc<RenderImage>,
    storable: Option<(Vec<u8>, u64)>,
}

pub(crate) fn for_offline(
    source: &api::SourceId,
    url: &ArtworkUrl,
    active: impl Fn() -> bool,
) -> Result<Option<(Vec<u8>, u64)>, Duration> {
    match load_image(source, url, THUMBNAIL, active, None, None) {
        Ok(image) => Ok(image.and_then(|image| image.storable)),
        Err(Failure::Transient) => Ok(None),
        Err(Failure::Throttled(delay)) => Err(delay),
    }
}

fn fetch_image(
    source: &api::SourceId,
    url: &ArtworkUrl,
    side: u32,
    active: impl Fn() -> bool,
    server: Option<&plugin_http::PrivateServer>,
    queue_session: Option<u64>,
) -> Result<Option<Arc<RenderImage>>, Failure> {
    Ok(load_image(source, url, side, active, server, queue_session)?.map(|decoded| decoded.image))
}

fn load_image(
    source: &api::SourceId,
    url: &ArtworkUrl,
    side: u32,
    active: impl Fn() -> bool,
    server: Option<&plugin_http::PrivateServer>,
    queue_session: Option<u64>,
) -> Result<Option<Decoded>, Failure> {
    let Some(dir) = honeyamp_core::paths::data_dir().filter(|_| active()) else { return Ok(None) };
    let registry = Registry::open(&dir.join("plugins.sqlite")).map_err(|_| Failure::Transient)?;
    let Ok(host) = plugin_http::domain(url.as_str()) else { return Ok(None) };
    let cache = server
        .is_none()
        .then(|| honeyamp_core::media_cache::SourceCache::for_profile(&registry, &source.0, source.1))
        .flatten();
    // Queue entries outlive the browser selection. Keep the provider, package,
    // account session and network permission pinned throughout the request.
    let allowed = || {
        active()
            && if let Some(session) = queue_session {
                queue_allowed(&registry, source, &host, session)
            } else {
                url.allowed(&registry, &source.0, source.1) && cache.as_ref().is_none_or(|c| c.current())
            }
    };
    if allowed()
        && let Some((bytes, expires)) = cache.as_ref().and_then(|c| c.cover_with_expiry(url, MAX_BYTES))
        && let Some(image) = crate::backend::playlist_image(&bytes, side)
    {
        return Ok(allowed().then_some(Decoded { image, storable: Some((bytes, expires)) }));
    }
    let (response, retry, lifetime) =
        match plugin_http::fetch_media(url.as_str(), &host, MAX_BYTES, Duration::from_secs(5), allowed, server) {
            Ok(response) => response,
            Err(_) if !allowed() => return Ok(None),
            Err(_) => return Err(Failure::Transient),
        };
    let Some(image) = decode(&response, retry, side, allowed)? else { return Ok(None) };
    let storable = lifetime.filter(|_| allowed()).map(|ttl| {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
        if let Some(cache) = &cache {
            cache.save_cover(url, &response.body, ttl);
        }
        (response.body, now.saturating_add(ttl).as_secs())
    });
    Ok(allowed().then_some(Decoded { image, storable }))
}

fn decode(
    response: &honeyamp_core::net::HttpResponse,
    retry: Option<Duration>,
    side: u32,
    allowed: impl Fn() -> bool,
) -> Result<Option<Arc<RenderImage>>, Failure> {
    if response.status == 429 {
        return Err(Failure::Throttled(retry.unwrap_or(Duration::from_secs(60)).max(Duration::from_secs(1))));
    }
    if matches!(response.status, 408 | 500 | 502..=504) {
        return Err(Failure::Transient);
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
    fn expanded_album_and_visible_tiles_lead_after_paging() {
        let order: Vec<_> = tile_order(36..68, 40..64, Some(59)).collect();
        assert_eq!(order[0], 59);
        assert!(order[..24].iter().all(|i| (40..64).contains(i)));
        assert_eq!(&order[24..], &[36, 37, 38, 39, 64, 65, 66, 67]);
        assert_eq!(order.into_iter().collect::<HashSet<_>>().len(), 32);
        assert!(tile_order(0..4, 0..0, None).eq(0..4));
        assert!(tile_order(6..8, 8..24, Some(9)).eq(6..8));
    }

    #[test]
    fn artwork_retries_once_per_view_and_honors_the_longest_server_delay() {
        let mut art = Artwork::default();
        let url: ArtworkUrl = serde_json::from_str(r#""https://art.example.org/a""#).unwrap();
        let now = Instant::now();
        let wait = art.retry(&url, COVER, Failure::Transient, now).unwrap();
        assert_eq!(art.retries[&url], now + wait);
        assert!(art.retry_after.is_none() && art.ready.is_empty());
        art.reconcile([&url].into_iter(), None);
        assert!(art.retry(&url, COVER, Failure::Transient, now + wait).is_none());
        assert!(art.ready.contains_key(&url));
        art.reconcile(std::iter::empty(), None);
        assert!(art.retries.is_empty() && art.ready.is_empty());

        let delay = Duration::from_secs(60);
        assert_eq!(art.retry(&url, COVER, Failure::Throttled(delay), now), Some(delay));
        let other: ArtworkUrl = serde_json::from_str(r#""https://art.example.org/b""#).unwrap();
        art.retry(&other, COVER, Failure::Throttled(wait), now);
        assert_eq!(art.retry_after, Some(now + delay));
    }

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
        assert!(decode(&response(404), None, 96, || true).unwrap().is_none());
        assert!(matches!(decode(&response(503), None, 96, || true), Err(Failure::Transient)));
        assert_eq!(single_attempt(decode(&response(429), Some(delay), 96, || true)).err(), Some(delay));
    }

    #[test]
    fn viewport_is_bounded_even_before_layout_and_after_a_shorter_page() {
        assert_eq!(nearby(0., 0., 100), 0..3);
        assert_eq!(nearby(480., 480., 100), 8..22);
        assert_eq!(nearby(482., 480., 100), 8..23);
        assert_eq!(nearby(480., 480., 3), 0..3);
        assert_eq!(nearby(5400., 560., 96), 82..96);
        assert_eq!(nearby(-5400., 560., 96), 0..14);
        assert_eq!(nearby(0., 0., 0), 0..0);
    }

    #[test]
    fn first_filter_frame_keeps_decoded_rows_outside_the_initial_request_window() {
        let mut art = Artwork::default();
        let urls: Vec<ArtworkUrl> =
            (0..12).map(|i| serde_json::from_str(&format!(r#""https://art.example.org/{i}""#)).unwrap()).collect();
        let image = honeyamp_ui::images::render_image(4, 4, [20, 50, 180, 255].repeat(16)).unwrap();
        for url in &urls[0..10] {
            let picture = Picture { image: image.clone(), colors: None, fade: Tween::fixed(1.) };
            art.ready.insert(url.clone(), (THUMBNAIL, Some(picture)));
        }
        let requested = nearby(0., 0., urls.len());
        art.reconcile(urls[requested].iter(), None);
        assert!(art.cover(&urls[3]).is_none());
        let painted = super::super::visible_rows(urls.len(), 0., 0.);
        art.restore_available(urls[painted].iter(), Some(&urls[9]));
        for url in &urls[..9] {
            assert!(Arc::ptr_eq(&art.cover(url).unwrap().image, &image));
        }
        // Keep the larger heading and all unseen URLs eligible for a real fetch.
        assert!(urls[9..].iter().all(|url| !art.ready.contains_key(url)));
        assert!(art.pending.is_empty());
    }

    #[test]
    fn recent_covers_are_bounded_and_do_not_cross_sizes_or_accounts() {
        let mut art = Artwork::default();
        let image = honeyamp_ui::images::render_image(4, 4, [20, 50, 180, 255].repeat(16)).unwrap();
        let colors = measure(&image);
        assert!(colors.unwrap().primary.b > 150);
        let url = |i| serde_json::from_str::<ArtworkUrl>(&format!(r#""https://art.example.org/{i}""#)).unwrap();
        for i in 0..=RECENT {
            let picture = Picture { image: image.clone(), colors, fade: Tween::fixed(1.) };
            art.ready.insert(url(i), (THUMBNAIL, Some(picture)));
            art.suspend();
        }
        assert_eq!(art.recent.len(), RECENT);
        art.restore(&url(0), THUMBNAIL);
        assert!(art.ready.is_empty());
        art.restore(&url(RECENT), COVER);
        assert!(art.ready.is_empty());
        art.restore(&url(RECENT), THUMBNAIL);
        assert!(Arc::ptr_eq(&art.cover(&url(RECENT)).unwrap().image, &image));
        art.viewport = Some((1, 0..1));
        art.settled = true;
        art.clear();
        assert!(art.viewport.is_none() && !art.settled);
        assert!(art.ready.is_empty() && art.recent.is_empty());
    }

    #[test]
    fn heading_upgrades_a_shared_row_and_reuses_the_cover_on_return() {
        let mut art = Artwork::default();
        let url: ArtworkUrl = serde_json::from_str(r#""https://art.example.org/song""#).unwrap();
        let other: ArtworkUrl = serde_json::from_str(r#""https://art.example.org/other""#).unwrap();
        let heading = Some(&url);
        assert!(decode_side(false, heading, &url) >= 144 * 2);
        assert_eq!(decode_side(false, heading, &other), 96);
        let picture = || Picture {
            image: honeyamp_ui::images::render_image(4, 4, [20, 50, 180, 255].repeat(16)).unwrap(),
            colors: None,
            fade: Tween::fixed(1.),
        };
        let wanted = [&url, &url, &other];
        art.ready.insert(url.clone(), (THUMBNAIL, Some(picture())));
        art.reconcile(wanted.into_iter(), heading);
        assert!(!art.ready.contains_key(&url));
        let image = picture();
        let cover = image.image.clone();
        art.ready.insert(url.clone(), (COVER, Some(image)));
        art.reconcile([&url].into_iter(), None);
        assert!(Arc::ptr_eq(&art.cover(&url).unwrap().image, &cover));
        art.suspend();
        art.reconcile(wanted.into_iter(), heading);
        assert!(Arc::ptr_eq(&art.cover(&url).unwrap().image, &cover));

        art.clear();
        let cancel = Arc::new(AtomicBool::new(false));
        art.pending.insert(url.clone(), (THUMBNAIL, cancel.clone()));
        art.reconcile(wanted.into_iter(), heading);
        assert_eq!(art.pending[&url].0, COVER);
        assert!(!cancel.load(Ordering::Acquire));
    }

    #[test]
    fn changing_rows_preserves_shared_artwork_and_cancels_only_obsolete_work() {
        let mut art = Artwork::default();
        let url = |i| serde_json::from_str::<ArtworkUrl>(&format!(r#""https://art.example.org/{i}""#)).unwrap();
        let keep = Arc::new(AtomicBool::new(false));
        let cancel = Arc::new(AtomicBool::new(false));
        art.pending.insert(url(1), (THUMBNAIL, keep.clone()));
        art.pending.insert(url(2), (THUMBNAIL, cancel.clone()));
        for i in 2..WORKERS {
            art.pending.insert(url(i + 10), (THUMBNAIL, Arc::new(AtomicBool::new(false))));
        }
        art.ready.insert(url(3), (THUMBNAIL, None));
        art.ready.insert(url(4), (THUMBNAIL, None));
        art.reconcile([url(1), url(3), url(1)].iter(), None);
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
        art.pending.insert(url.clone(), (THUMBNAIL, cancel.clone()));
        art.ready.insert(url, (THUMBNAIL, None));
        art.clear();
        assert!(art.ready.is_empty());
        assert!(cancel.load(Ordering::Acquire));
        assert_eq!(art.pending.len(), 1);
    }
}
