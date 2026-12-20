//! Bound artwork work to the playing track and visible queue rows.
use super::{Shared, show_art, with_window};
use crate::{
    api,
    covers::QueueCover,
    main_window::{setup, source::artwork},
};
use gpui::{App, AppContext, RenderImage};
use honeyamp_core::{net::playback::Remote, player::QueueView};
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
struct Key(api::SourceId, ArtworkUrl);

impl Key {
    fn new(remote: &Remote) -> Option<Self> {
        Some(Self((remote.provider.clone(), remote.digest), remote.artwork.clone()?))
    }
}

pub(super) struct Hero {
    pub(super) image: Arc<RenderImage>,
    pub(super) colors: Option<CoverColors>,
    pub(super) backdrop: Option<Arc<RenderImage>>,
}

struct Row {
    index: usize,
    entry: u64,
    key: Key,
    portrait: bool,
}

#[derive(Default)]
pub(super) struct Covers {
    rows: Vec<Row>,
    ready: HashMap<Key, Option<Arc<RenderImage>>>,
    pending: HashSet<Key>,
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
                    && let Some(url) = remote.queue_context.as_ref().and_then(|c| c.portrait.clone())
                {
                    let key = Key((remote.provider.clone(), remote.digest), url);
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
        covers.hero = None;
        return;
    }
    let online = setup::plugin_network(cx);
    let selected = api::selected_source(cx);
    let wanted = playing
        .iter()
        .chain(covers.rows.iter().map(|row| &row.key))
        .filter(|key| Some(&key.0) == selected.as_ref() && online.allowed());
    covers.ready.retain(|key, _| wanted.clone().any(|k| k == key));
    if let Some(key) = playing.as_ref().filter(|key| covers.ready.contains_key(*key)) {
        if covers.hero.as_ref().is_none_or(|(current, _)| current != key)
            && let Some(Some(image)) = covers.ready.get(key)
        {
            covers.hero = Some((key.clone(), None));
            prepare_hero(shared, key.clone(), image.clone(), cx);
        }
    } else {
        covers.hero = None;
    }
    if covers.retry.is_some_and(|until| until > Instant::now()) {
        return;
    }
    for key in wanted {
        if covers.pending.len() >= 2 {
            break;
        }
        if covers.ready.contains_key(key) || !covers.pending.insert(key.clone()) {
            continue;
        }
        let key = key.clone();
        let online = online.clone();
        let task = cx.background_spawn(async move {
            let Key(provider, url) = &key;
            let result = artwork::fetch(provider, url, 320, || online.allowed(), online.server(&provider.0));
            (key, online, result)
        });
        let weak = Rc::downgrade(shared);
        cx.spawn(async move |cx| {
            let (key, online, result) = task.await;
            let Some(shared) = weak.upgrade() else { return };
            cx.update(|cx| {
                shared.borrow_mut().stream_art.pending.remove(&key);
                if online.allowed() && api::selected_source(cx).as_ref() == Some(&key.0) {
                    match result {
                        Err(delay) => shared.borrow_mut().stream_art.retry = Instant::now().checked_add(delay),
                        Ok(image) => deliver(&shared, key, image, cx),
                    }
                }
                request(&shared, cx);
            });
        })
        .detach();
    }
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
                || api::selected_source(cx).as_ref() != Some(&key.0)
                || !setup::plugin_network(cx).allowed()
            {
                return;
            }
            let album = now.album;
            state.stream_art.hero = Some((key, Some(hero)));
            drop(state);
            show_art(&shared, album, None, cx);
        });
    })
    .detach();
}

fn faded_cover(image: &RenderImage) -> Option<Hero> {
    let size = image.size(0);
    let mut rgba = image.as_bytes(0)?.to_vec();
    for pixel in rgba.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    let (width, height) = (i32::from(size.width) as u32, i32::from(size.height) as u32);
    let colors = honeyamp_ui::images::cover_colors(width, height, &rgba);
    let image = honeyamp_ui::images::hero(width, height, &rgba)?;
    let backdrop = colors.and_then(|colors| super::art::backdrop(width, height, &rgba, colors));
    Some(Hero { image, colors, backdrop })
}

#[test]
fn the_panel_fades_only_the_stream_copy_and_keeps_its_colors() {
    let image = honeyamp_ui::images::render_image(4, 4, [20, 50, 180, 255].repeat(16)).unwrap();
    let hero = faded_cover(&image).unwrap();
    assert!(hero.backdrop.is_some());
    let primary = hero.colors.unwrap().primary;
    assert!(primary.b > primary.r);
    let bytes = hero.image.as_bytes(0).unwrap();
    assert_eq!(&bytes[..4], &[180, 50, 20, 255]);
    assert!((1..255).contains(&bytes[35]));
    assert_eq!(bytes.last(), Some(&0));
    assert_eq!(image.as_bytes(0).unwrap().last(), Some(&255));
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
