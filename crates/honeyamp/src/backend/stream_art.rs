//! Bound artwork work to the playing track and visible queue rows.
use super::{Shared, show_art, with_window};
use crate::{
    api,
    covers::QueueCover,
    main_window::{setup, source::artwork},
};
use gpui::{App, AppContext, RenderImage};
use honeyamp_core::{net::playback::Remote, player::QueueView, store::PlaylistTrack};
use honeyamp_plugins::source::ArtworkUrl;
use honeyamp_ui::tint::CoverColors;
use std::{cell::RefCell, collections::HashMap, ops::Range, rc::Rc, sync::Arc, time::Instant};

// Match the queue and Now Playing image returned by artwork::fetch_queue.
const COVER_SIDE: u32 = 320;

#[derive(Clone, PartialEq, Eq, Hash)]
struct Key {
    source: api::SourceId,
    session: u64,
    image: Picture,
}

#[derive(Clone, PartialEq, Eq, Hash)]
enum Picture {
    Offline { id: String },
    Url(ArtworkUrl),
    Restored { id: String, album: Option<String>, sequential: bool },
}

impl Key {
    fn allowed(&self, online: &setup::Online) -> bool {
        match self.image {
            Picture::Offline { .. } => online.server(&self.source.0).is_none(),
            _ => online.allowed(),
        }
    }

    fn current(&self, cx: &App) -> bool {
        api::active_session(&self.source, cx) == Some(self.session)
    }

    fn matches(&self, remote: &Remote) -> bool {
        let Picture::Restored { id, album, .. } = &self.image else { return false };
        !remote.offline_only()
            && self.source.0 == remote.provider
            && self.source.1 == remote.digest
            && remote.session == Some(self.session)
            && id == &remote.id
            && album.as_ref().is_none_or(|album| remote.album_id.as_ref() == Some(album))
    }

    fn new(remote: &Remote) -> Option<Self> {
        let session = remote.session?;
        // Even after reconnecting, an offline entry must never send an ID or URL to the service.
        let picture = match (remote.offline_only(), &remote.artwork) {
            (true, _) => Picture::Offline { id: remote.id.clone() },
            (false, Some(url)) => Picture::Url(url.clone()),
            (false, None) => Picture::Restored {
                id: remote.id.clone(),
                album: remote.album_id.clone(),
                sequential: remote.sequential,
            },
        };
        Some(Self { source: (remote.provider.clone(), remote.digest), session, image: picture })
    }
}

pub(crate) struct Hero {
    pub(crate) file: Option<tempfile::NamedTempFile>,
    pub(crate) image: Arc<RenderImage>,
    pub(crate) colors: Option<CoverColors>,
    pub(crate) backdrop: Option<Arc<RenderImage>>,
}

struct Row {
    index: usize,
    entry: u64,
    key: Key,
    portrait: bool,
}

enum Lookup<'a> {
    Offline(&'a str),
    Fetch(&'a ArtworkUrl),
    Resolve,
}

#[derive(PartialEq, Eq)]
enum Pending {
    Current,
    Stale,
}

#[derive(Default)]
pub(super) struct Covers {
    checked_directory: bool,
    rows: Vec<Row>,
    ready: HashMap<Key, Option<Arc<RenderImage>>>,
    pending: HashMap<Key, Pending>,
    restored: HashMap<Key, ArtworkUrl>,
    resolving: Option<Arc<()>>,
    hero: Option<(Key, Option<Hero>)>,
    retry: Option<Instant>,
}

impl Covers {
    fn lookup<'a>(&'a self, key: &'a Key, throttled: bool) -> Option<Lookup<'a>> {
        if self.ready.contains_key(key) || self.pending.contains_key(key) {
            return None;
        }
        let read = match &key.image {
            Picture::Offline { id } => Lookup::Offline(id),
            _ if throttled => return None,
            Picture::Url(url) => Lookup::Fetch(url),
            Picture::Restored { .. } => match self.restored.get(key) {
                Some(url) => Lookup::Fetch(url),
                None => return self.resolving.is_none().then_some(Lookup::Resolve),
            },
        };
        (self.pending.len() < 2).then_some(read)
    }

    fn offline_changed(&mut self, source: &api::SourceId) {
        let affected = |key: &Key| &key.source == source && matches!(key.image, Picture::Offline { .. });
        self.ready.retain(|key, _| !affected(key));
        // A read started before backfill or revocation still occupies a worker slot.
        for (key, pending) in &mut self.pending {
            if affected(key) {
                *pending = Pending::Stale;
            }
        }
    }

    pub(super) fn cover(&self, remote: &Remote) -> Option<Arc<RenderImage>> {
        self.ready.get(&Key::new(remote)?)?.clone()
    }

    pub(super) fn pending_palette(&self, remote: &Remote) -> bool {
        Key::new(remote).is_some_and(|key| !matches!(self.ready.get(&key), Some(None)) && self.hero(remote).is_none())
    }

    pub(super) fn hero(&self, remote: &Remote) -> Option<&Hero> {
        let (key, hero) = self.hero.as_ref()?;
        if *key != Key::new(remote)? {
            return None;
        }
        hero.as_ref()
    }

    pub(super) fn set_rows(&mut self, queue: &QueueView, range: Range<usize>, rows: &[(usize, usize, u64)]) {
        self.rows.clear();
        let headers = range.filter_map(|index| Some((index, 0, queue.albums.get(index)?.id.0)));
        for (index, row, entry) in headers.chain(rows.iter().copied()) {
            if let Some(track) = queue.albums.get(index).and_then(|b| b.tracks.get(row))
                && track.entry.0 == entry
                && let Some(remote) = track.remote.as_deref()
            {
                if row == 0
                    && !remote.offline_only()
                    && let Some(session) = remote.session
                    && let Some(url) = remote.queue_context.as_ref().and_then(|c| c.portrait.clone())
                {
                    let key =
                        Key { source: (remote.provider.clone(), remote.digest), session, image: Picture::Url(url) };
                    self.rows.push(Row { index, entry, key, portrait: true });
                }
                if let Some(key) = Key::new(remote) {
                    self.rows.push(Row { index, entry, key, portrait: false });
                }
            }
        }
    }

    pub(super) fn ready_rows(&self) -> Vec<QueueCover> {
        self.rows
            .iter()
            .filter_map(|row| {
                Some(QueueCover {
                    index: row.index,
                    entry: row.entry,
                    portrait: row.portrait,
                    image: self.ready.get(&row.key)?.clone()?,
                })
            })
            .collect()
    }
}

pub(super) fn observe_offline(shared: &Rc<RefCell<Shared>>, cx: &mut App) {
    let weak = Rc::downgrade(shared);
    cx.observe_global::<api::offline::Changed>(move |cx| {
        let Some(shared) = weak.upgrade() else { return };
        shared.borrow_mut().stream_art.offline_changed(&cx.global::<api::offline::Changed>().0);
        request(&shared, cx);
    })
    .detach();
}

fn request_after(shared: &Rc<RefCell<Shared>>, wait: impl Future + 'static, cx: &mut App) {
    let weak = Rc::downgrade(shared);
    cx.spawn(async move |cx| {
        drop(wait.await);
        if let Some(shared) = weak.upgrade() {
            cx.update(|cx| request(&shared, cx));
        }
    })
    .detach();
}

pub(super) fn request(shared: &Rc<RefCell<Shared>>, cx: &mut App) {
    let mut state = shared.borrow_mut();
    let playing = state
        .state
        .as_ref()
        .and_then(|s| s.now_playing.as_ref())
        .and_then(|now| now.remote.as_deref())
        .and_then(Key::new);
    let Shared { stream_art: covers, core, .. } = &mut *state;
    if playing.is_none() && covers.rows.is_empty() {
        covers.ready.clear();
        covers.restored.clear();
        covers.resolving = None;
        covers.hero = None;
        return;
    }
    let online = setup::plugin_network(cx);
    // Startup can publish a paused queue before load_directory has returned.
    // Recheck once after the initial registry read, even without playback events.
    if !covers.checked_directory {
        covers.checked_directory = true;
        let turn = api::directory_update(cx);
        request_after(shared, turn, cx);
    }
    let wanted = playing
        .iter()
        .chain(covers.rows.iter().map(|row| &row.key))
        .filter(|key| key.allowed(&online) && key.current(cx))
        .collect::<Vec<_>>();
    covers.ready.retain(|key, _| wanted.contains(&key));
    covers.restored.retain(|key, _| wanted.contains(&key));
    if let Some(key) = &playing
        && let Some(Some(image)) = covers.ready.get(key)
    {
        if covers.hero.as_ref().is_none_or(|(current, _)| current != key) {
            covers.hero = Some((key.clone(), None));
            prepare_hero(shared, key.clone(), image.clone(), cx);
        }
    } else {
        covers.hero = None;
    }
    let throttled = covers.retry.is_some_and(|until| until > Instant::now());
    let mut missing = Vec::new();
    for key in wanted {
        let Some(lookup) = covers.lookup(key, throttled) else { continue };
        let session = key.session;
        let task = match lookup {
            Lookup::Resolve => {
                missing.push(key.clone());
                continue;
            }
            Lookup::Offline(id) => {
                let Some(core) = core.as_ref() else { continue };
                let media = core.media_cache();
                let source = key.source.clone();
                let id = id.to_owned();
                cx.background_spawn(async move {
                    let image = api::offline::cover(&media, &source, session, &id)
                        .and_then(|bytes| super::playlist_image(&bytes, COVER_SIDE));
                    (None, Ok(image))
                })
            }
            Lookup::Fetch(url) => {
                let source = key.source.clone();
                let url = url.clone();
                let online = online.clone();
                cx.background_spawn(async move {
                    let result =
                        artwork::fetch_queue(&source, session, &url, || online.allowed(), online.server(&source.0));
                    (Some(online), result)
                })
            }
        };
        covers.pending.insert(key.clone(), Pending::Current);
        let key = key.clone();
        let weak = Rc::downgrade(shared);
        cx.spawn(async move |cx| {
            let (consent, result) = task.await;
            let Some(shared) = weak.upgrade() else { return };
            cx.update(|cx| {
                let pending = shared.borrow_mut().stream_art.pending.remove(&key);
                // Downloads require continuous consent. Local reads only need the current server setting.
                let online = consent.unwrap_or_else(|| setup::plugin_network(cx));
                if pending == Some(Pending::Current) && key.allowed(&online) && key.current(cx) {
                    match result {
                        Err(delay) => {
                            shared.borrow_mut().stream_art.retry = Instant::now().checked_add(delay);
                            let timer = cx.background_executor().timer(delay);
                            request_after(&shared, timer, cx);
                        }
                        Ok(image) => deliver(&shared, key, image, cx),
                    }
                }
                request(&shared, cx);
            });
        })
        .detach();
    }
    if !missing.is_empty() {
        let token = Arc::new(());
        resolve(shared, missing, Arc::downgrade(&token), cx);
        covers.resolving = Some(token);
    }
}

// The queue stores IDs only. Resolve visible entries in a batch without
// changing the queue or persisting expiring provider URLs.
fn resolve(shared: &Rc<RefCell<Shared>>, keys: Vec<Key>, token: std::sync::Weak<()>, cx: &mut App) {
    // A legacy provider would have to open a live stream just to show a
    // cover. A batched metadata lookup never starts playback.
    let (keys, skipped): (Vec<_>, Vec<_>) = keys.into_iter().partition(|key| {
        !matches!(key.image, Picture::Restored { sequential: true, .. }) || api::batch_metadata(&key.source, cx)
    });
    let lookup = api::playlist_preview(cx, token.clone());
    let tracks = keys
        .iter()
        .filter_map(|Key { source: (provider, _), image: picture, .. }| {
            let Picture::Restored { id, .. } = picture else { return None };
            Some(PlaylistTrack::Provider { provider: provider.clone(), id: id.clone() })
        })
        .collect();
    let task = cx.background_spawn(async move { lookup(tracks) });
    let weak = Rc::downgrade(shared);
    cx.spawn(async move |cx| {
        let tracks = task.await;
        let Some(shared) = weak.upgrade() else { return };
        cx.update(|cx| {
            if token.strong_count() == 0 {
                return;
            }
            shared.borrow_mut().stream_art.resolving = None;
            for key in skipped {
                if key.current(cx) {
                    deliver(&shared, key, None, cx);
                }
            }
            for (key, track) in keys.into_iter().zip(tracks) {
                if !key.current(cx) || !setup::plugin_network(cx).allowed() {
                    continue;
                }
                let url = match track {
                    PlaylistTrack::Stream(remote) if key.matches(&remote) => remote.artwork.clone(),
                    _ => None,
                };
                if let Some(url) = url {
                    shared.borrow_mut().stream_art.restored.insert(key, url);
                } else {
                    deliver(&shared, key, None, cx);
                }
            }
            request(&shared, cx);
        });
    })
    .detach();
}

// Only the playing track needs a second image with the panel's fade.
fn prepare_hero(shared: &Rc<RefCell<Shared>>, key: Key, image: Arc<RenderImage>, cx: &mut App) {
    let task = cx.background_spawn(async move { faded_cover(&image).map(|hero| (image, hero)) });
    let weak = Rc::downgrade(shared);
    cx.spawn(async move |cx| {
        let Some((image, hero)) = task.await else { return };
        let Some(shared) = weak.upgrade() else { return };
        cx.update(|cx| {
            let mut state = shared.borrow_mut();
            let Some(now) = state.state.as_ref().and_then(|s| s.now_playing.as_ref()) else { return };
            if now.remote.as_deref().and_then(Key::new).as_ref() != Some(&key)
                || !key.current(cx)
                || !key.allowed(&setup::plugin_network(cx))
                || !matches!(state.stream_art.ready.get(&key), Some(Some(current)) if Arc::ptr_eq(current, &image))
            {
                return;
            }
            let album = now.album;
            let file = hero.file.as_ref().map(|file| file.path().to_owned());
            state.stream_art.hero = Some((key, Some(hero)));
            drop(state);
            show_art(&shared, album, file, cx);
        });
    })
    .detach();
}

pub(crate) fn faded_cover(image: &RenderImage) -> Option<Hero> {
    let size = image.size(0);
    let mut rgba = image.as_bytes(0)?.to_vec();
    for pixel in rgba.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    let (width, height) = (i32::from(size.width) as u32, i32::from(size.height) as u32);
    let colors = honeyamp_ui::images::cover_colors(width, height, &rgba);
    let image = honeyamp_ui::images::hero(width, height, &rgba)?;
    let backdrop = colors.and_then(|colors| super::art::backdrop(width, height, &rgba, colors));
    let file = media_file(width, height, &rgba);
    Some(Hero { image, colors, backdrop, file })
}

fn media_file(width: u32, height: u32, rgba: &[u8]) -> Option<tempfile::NamedTempFile> {
    let mut file = tempfile::Builder::new().suffix(".png").tempfile().ok()?;
    let mut encoder = png::Encoder::new(&mut file, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().ok()?;
    writer.write_image_data(rgba).ok()?;
    writer.finish().ok()?;
    Some(file)
}

#[cfg(test)]
fn track() -> Remote {
    let metadata = serde_json::from_value(serde_json::json!({
        "title":"Title","artist":"Artist","album":"Album","album_id":"deluxe",
        "duration_ms":1000,"extension":"mp3"
    }))
    .unwrap();
    Remote::from_metadata("source".into(), [1; 32], "track".into(), metadata)
}

#[test]
fn restored_cover_matches_the_approved_package_and_edition() {
    let mut remote = track();
    assert!(Key::new(&remote).is_none());
    remote.session = Some(2);
    remote.sequential = true;
    let key = Key::new(&remote).unwrap();
    assert!(matches!(key.image, Picture::Restored { sequential: true, .. }));
    let offline = remote.clone().for_offline();
    assert!(matches!(Key::new(&offline).unwrap().image, Picture::Offline { .. }));
    assert!(!key.matches(&offline));
    remote.artwork = Some(serde_json::from_str(r#""https://example.org/cover""#).unwrap());
    assert!(key.matches(&remote));
    remote.session = Some(3);
    assert!(!key.matches(&remote));
    remote.session = Some(2);
    remote.album_id = Some("original".into());
    assert!(!key.matches(&remote));
    remote.album_id = Some("deluxe".into());
    remote.digest = [2; 32];
    assert!(!key.matches(&remote));
}

#[test]
fn offline_cover_belongs_to_one_package_session_and_track() {
    assert!(Key::new(&track().for_offline()).is_none());
    let offline = track().in_session(2).for_offline();
    let key = Key::new(&offline).unwrap();
    let mut covers = Covers::default();
    let image = honeyamp_ui::images::render_image(1, 1, vec![1, 2, 3, 255]).unwrap();
    covers.ready.insert(key, Some(image.clone()));
    assert!(Arc::ptr_eq(&covers.cover(&offline).unwrap(), &image));
    assert!(covers.cover(&track().in_session(2)).is_none());
    let check = |edit: fn(&mut Remote)| {
        let mut other = offline.clone();
        edit(&mut other);
        assert!(covers.cover(&other).is_none());
    };
    check(|other| other.provider = "different".into());
    check(|other| other.digest = [2; 32]);
    check(|other| other.session = Some(3));
    check(|other| other.id = "different".into());
    covers.offline_changed(&(offline.provider.clone(), offline.digest));
    assert!(covers.cover(&offline).is_none());
}

#[test]
fn offline_rows_share_one_local_read_even_with_a_url_and_portrait() {
    use honeyamp_core::net::playback::QueueContext;

    let mut remote = track().in_session(2).for_offline();
    remote.artwork = Some(serde_json::from_str(r#""https://example.org/cover""#).unwrap());
    remote.queue_context =
        Some(Arc::new(QueueContext { name: "Artist".into(), subtitle: None, portrait: remote.artwork.clone() }));
    let key = Key::new(&remote).unwrap();
    let remote = Arc::new(remote);
    let queue = QueueView::for_device(vec![remote; 2], 0, Some("Saved".into()));
    let second = queue.albums[0].tracks[1].entry.0;
    let mut covers = Covers::default();
    covers.set_rows(&queue, 0..1, &[(0, 1, second)]);
    assert_eq!(covers.rows.len(), 2);
    assert!(covers.rows.iter().all(|row| row.key == key && !row.portrait));
    assert!(matches!(covers.lookup(&key, false), Some(Lookup::Offline("track"))));
    covers.pending.insert(key.clone(), Pending::Current);
    assert!(covers.lookup(&key, false).is_none());
    covers.pending.remove(&key);
    let image = honeyamp_ui::images::render_image(1, 1, vec![1, 2, 3, 255]).unwrap();
    covers.ready.insert(key, Some(image.clone()));
    let rows = covers.ready_rows();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[1].entry, second);
    assert!(rows.iter().all(|row| Arc::ptr_eq(&row.image, &image)));
}

#[test]
fn network_delays_do_not_block_offline_reads_and_only_library_changes_retry_misses() {
    let remote = track().in_session(2);
    let restored = Key::new(&remote).unwrap();
    let offline = remote.for_offline();
    let local = Key::new(&offline).unwrap();
    let disabled = setup::Online::default();
    let mut covers = Covers::default();
    assert!(!restored.allowed(&disabled));
    assert!(local.allowed(&disabled));
    assert!(matches!(covers.lookup(&local, true), Some(Lookup::Offline("track"))));
    covers.ready.insert(local.clone(), None);
    covers.ready.insert(restored.clone(), None);
    assert!(!covers.pending_palette(&offline));
    assert!(covers.lookup(&local, false).is_none());
    covers.offline_changed(&(local.source.0.clone(), [2; 32]));
    assert!(covers.lookup(&local, false).is_none());
    covers.offline_changed(&local.source);
    assert!(covers.pending_palette(&offline));
    assert!(matches!(covers.lookup(&local, false), Some(Lookup::Offline("track"))));
    assert!(covers.lookup(&restored, false).is_none());
}

#[test]
fn restored_network_covers_resolve_once_and_honor_server_delays() {
    let mut remote = track().in_session(2);
    let restored = Key::new(&remote).unwrap();
    let mut covers = Covers::default();
    assert!(covers.lookup(&restored, true).is_none());
    assert!(matches!(covers.lookup(&restored, false), Some(Lookup::Resolve)));
    covers.resolving = Some(Arc::new(()));
    assert!(covers.lookup(&restored, false).is_none());
    covers.resolving = None;
    let url: ArtworkUrl = serde_json::from_str(r#""https://example.org/cover""#).unwrap();
    covers.restored.insert(restored.clone(), url.clone());
    remote.artwork = Some(url.clone());
    for key in [restored, Key::new(&remote).unwrap()] {
        assert!(covers.lookup(&key, true).is_none());
        assert!(matches!(covers.lookup(&key, false), Some(Lookup::Fetch(image)) if image == &url));
    }
}

#[test]
fn backfill_discards_an_older_read_without_freeing_its_worker_early() {
    let local = Key::new(&track().in_session(2).for_offline()).unwrap();
    let mut other = local.clone();
    other.source.0 = "other".into();
    let mut next = local.clone();
    next.image = Picture::Offline { id: "next".into() };
    let mut covers = Covers::default();
    covers.pending.insert(local.clone(), Pending::Current);
    covers.pending.insert(other.clone(), Pending::Current);
    covers.offline_changed(&local.source);
    assert!(covers.lookup(&local, false).is_none());
    assert!(covers.lookup(&next, false).is_none());
    assert!(covers.pending.remove(&local) == Some(Pending::Stale));
    assert!(matches!(covers.lookup(&local, false), Some(Lookup::Offline("track"))));
    assert!(covers.pending.remove(&other) == Some(Pending::Current));
}

#[test]
fn the_panel_fades_only_the_stream_copy_and_keeps_its_colors() {
    let image = honeyamp_ui::images::render_image(4, 4, [20, 50, 180, 255].repeat(16)).unwrap();
    let hero = faded_cover(&image).unwrap();
    let path = hero.file.as_ref().unwrap().path().to_owned();
    let file = std::fs::read(&path).unwrap();
    let decoded = super::art::playlist_image(&file, 4).unwrap();
    assert_eq!(decoded.as_bytes(0), image.as_bytes(0));
    assert!(hero.backdrop.is_some());
    let primary = hero.colors.unwrap().primary;
    assert!(primary.b > primary.r);
    let bytes = hero.image.as_bytes(0).unwrap();
    assert_eq!(&bytes[..4], &[180, 50, 20, 255]);
    assert!((1..255).contains(&bytes[35]));
    assert_eq!(bytes.last(), Some(&0));
    assert_eq!(image.as_bytes(0).unwrap().last(), Some(&255));
    drop(hero);
    assert!(!path.exists());
}

fn deliver(shared: &Rc<RefCell<Shared>>, key: Key, image: Option<Arc<RenderImage>>, cx: &mut App) {
    let mut state = shared.borrow_mut();
    let album = state
        .state
        .as_ref()
        .and_then(|s| s.now_playing.as_ref())
        .filter(|now| now.remote.as_deref().and_then(Key::new).as_ref() == Some(&key))
        .map(|now| now.album);
    let entries: Vec<_> =
        state.stream_art.rows.iter().filter(|row| row.key == key).map(|row| (row.entry, row.portrait)).collect();
    if album.is_none() && entries.is_empty() {
        return;
    }
    state.stream_art.ready.insert(key, image.clone());
    drop(state);
    if let Some(image) = image {
        with_window(shared, cx, |window, cx| {
            for (entry, portrait) in entries {
                if portrait {
                    window.set_queue_portrait(entry, image.clone(), cx);
                } else {
                    window.set_queue_cover(entry, image.clone(), cx);
                }
            }
        });
    }
    if let Some(album) = album {
        show_art(shared, album, None, cx);
    }
}
