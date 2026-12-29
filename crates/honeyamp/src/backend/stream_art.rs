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
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    ops::Range,
    rc::Rc,
    sync::Arc,
    time::Instant,
};

#[derive(Clone, PartialEq, Eq, Hash)]
struct Key {
    source: api::SourceId,
    session: u64,
    image: Picture,
}

#[derive(Clone, PartialEq, Eq, Hash)]
enum Picture {
    Url(ArtworkUrl),
    Restored { id: String, album: Option<String>, sequential: bool },
}

impl Key {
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
        // A restored offline queue has no URLs. Reconnecting must not send its
        // track IDs to the service to recover a missing picture.
        if remote.offline_only() {
            return None;
        }
        let picture = match &remote.artwork {
            Some(url) => Picture::Url(url.clone()),
            None => Picture::Restored {
                id: remote.id.clone(),
                album: remote.album_id.clone(),
                sequential: remote.sequential,
            },
        };
        Some(Self { source: (remote.provider.clone(), remote.digest), session: remote.session?, image: picture })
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

#[derive(Default)]
pub(super) struct Covers {
    checked_directory: bool,
    rows: Vec<Row>,
    ready: HashMap<Key, Option<Arc<RenderImage>>>,
    pending: HashSet<Key>,
    restored: HashMap<Key, ArtworkUrl>,
    resolving: Option<Arc<()>>,
    hero: Option<(Key, Option<Hero>)>,
    retry: Option<Instant>,
}

impl Covers {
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
    let covers = &mut state.stream_art;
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
        .filter(|key| online.allowed() && key.current(cx))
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
    if covers.retry.is_some_and(|until| until > Instant::now()) {
        return;
    }
    if covers.resolving.is_none() {
        let missing: Vec<_> = wanted
            .iter()
            .copied()
            .filter(|key| {
                matches!(key.image, Picture::Restored { .. })
                    && !covers.ready.contains_key(*key)
                    && !covers.restored.contains_key(*key)
            })
            .cloned()
            .collect();
        if !missing.is_empty() {
            let token = Arc::new(());
            resolve(shared, missing, Arc::downgrade(&token), cx);
            covers.resolving = Some(token);
        }
    }
    for key in wanted {
        if covers.pending.len() >= 2 {
            break;
        }
        if covers.ready.contains_key(key) || covers.pending.contains(key) {
            continue;
        }
        let url = match &key.image {
            Picture::Url(url) => url.clone(),
            Picture::Restored { .. } => match covers.restored.get(key) {
                Some(url) => url.clone(),
                None => continue,
            },
        };
        covers.pending.insert(key.clone());
        let key = key.clone();
        let online = online.clone();
        let task = cx.background_spawn(async move {
            let provider = &key.source;
            let result =
                artwork::fetch_queue(provider, key.session, &url, || online.allowed(), online.server(&provider.0));
            (key, online, result)
        });
        let weak = Rc::downgrade(shared);
        cx.spawn(async move |cx| {
            let (key, online, result) = task.await;
            let Some(shared) = weak.upgrade() else { return };
            cx.update(|cx| {
                shared.borrow_mut().stream_art.pending.remove(&key);
                if online.allowed() && key.current(cx) {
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
    let task = cx.background_spawn(async move { faded_cover(&image) });
    let weak = Rc::downgrade(shared);
    cx.spawn(async move |cx| {
        let Some(hero) = task.await else { return };
        let Some(shared) = weak.upgrade() else { return };
        cx.update(|cx| {
            let mut state = shared.borrow_mut();
            let Some(now) = state.state.as_ref().and_then(|s| s.now_playing.as_ref()) else { return };
            if now.remote.as_deref().and_then(Key::new).as_ref() != Some(&key)
                || !key.current(cx)
                || !setup::plugin_network(cx).allowed()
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

#[test]
fn restored_cover_matches_the_approved_package_and_edition() {
    let metadata = serde_json::from_value(serde_json::json!({
        "title":"Title","artist":"Artist","album":"Album","album_id":"deluxe",
        "duration_ms":1000,"extension":"mp3"
    }))
    .unwrap();
    let mut remote = Remote::from_metadata("source".into(), [1; 32], "track".into(), metadata);
    assert!(Key::new(&remote).is_none());
    remote.session = Some(2);
    remote.sequential = true;
    let key = Key::new(&remote).unwrap();
    assert!(matches!(key.image, Picture::Restored { sequential: true, .. }));
    let offline = remote.clone().for_offline();
    assert!(Key::new(&offline).is_none());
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
