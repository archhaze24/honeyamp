//! Saved artwork is independent of the tracks and the queue's first album.
use super::*;
use honeyamp_core::store::{CoverLayer, MAX_PLAYLIST_COVER_BYTES};
use std::{collections::HashSet, io::Read, path::Path};

#[derive(Default)]
pub(super) struct Pictures {
    pub(super) layers: HashMap<i64, CoverLayer>,
    pub(super) loaded: HashMap<AlbumKey, Arc<RenderImage>>,
    loading: HashSet<AlbumKey>,
    generation: u64,
    blocks: Vec<(u64, i64)>,
    stations: Vec<(u64, Option<String>)>,
    provider_station: Option<(String, Arc<RenderImage>)>,
    station_image: Option<Arc<RenderImage>>,
    queue_generation: u64,
}

impl Pictures {
    pub(super) fn user_cover(&self, id: i64) -> bool {
        self.layers.get(&id) == Some(&CoverLayer::User)
    }

    pub(super) fn invalidate(&mut self, id: i64) {
        self.generation += 1;
        self.loading.clear();
        self.loaded.remove(&AlbumKey(id as u64));
        self.layers.remove(&id);
    }
}

pub(super) fn read_file(path: &Path) -> Result<Vec<u8>, String> {
    let error = || tr("playlist-cover-error").to_owned();
    if !path.is_file() {
        return Err(error());
    }
    let file = std::fs::File::open(path).map_err(|_| error())?;
    let mut bytes = Vec::new();
    file.take(MAX_PLAYLIST_COVER_BYTES as u64 + 1).read_to_end(&mut bytes).map_err(|_| error())?;
    if bytes.len() > MAX_PLAYLIST_COVER_BYTES {
        return Err(error());
    }
    Ok(bytes)
}

impl Board {
    pub(super) fn install_layers(&mut self, layers: Vec<(i64, CoverLayer)>, lists: &[Playlist], cx: &mut App) {
        let art = &mut self.art;
        art.generation += 1;
        art.loading.clear();
        let layers: HashMap<_, _> = layers.into_iter().collect();
        let revisions: HashMap<_, _> = self.lists.iter().map(|list| (list.summary.id, list.summary.revision)).collect();
        let unchanged: HashSet<_> = lists
            .iter()
            .filter_map(|list| {
                let id = list.summary.id;
                (layers.contains_key(&id)
                    && layers.get(&id) == art.layers.get(&id)
                    && revisions.get(&id) == Some(&list.summary.revision))
                .then_some(AlbumKey(id as u64))
            })
            .collect();
        art.loaded.retain(|key, _| unchanged.contains(key));
        if let Some(grid) = &self.grid {
            grid.update(cx, |grid, cx| {
                for &id in art.layers.keys().chain(layers.keys()) {
                    let key = AlbumKey(id as u64);
                    if !unchanged.contains(&key) {
                        grid.release_cover(key, cx);
                    }
                }
            });
        }
        art.layers = layers;
    }
}

impl MainWindow {
    pub(super) fn choose_playlist_cover(&mut self, summary: PlaylistSummary, cx: &mut Context<Self>) {
        let generation = self.playlists.library_generation;
        let pick = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(tr("playlist-cover-choose").into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(result) = pick.await else { return };
            let _ = this.update(cx, |this, cx| match result {
                Ok(Some(mut paths)) if generation == this.playlists.library_generation => {
                    if let Some(path) = paths.pop() {
                        this.save_playlist(Change::Cover(summary, Some(path)), cx);
                    }
                }
                Ok(_) => {}
                Err(_) => this.notify_error(tr("playlist-cover-error").to_owned(), cx),
            });
        })
        .detach();
    }

    pub(super) fn request_playlist_art(&mut self, cx: &mut Context<Self>) {
        let board = &mut self.playlists;
        let art = &mut board.art;
        let nearby: HashSet<_> = board
            .nearby
            .iter()
            .copied()
            .chain(board.editor.as_ref().map(|ed| AlbumKey(ed.playlist.summary.id as u64)))
            .collect();
        art.loaded.retain(|key, _| nearby.contains(key));
        let wanted: Vec<_> = nearby
            .into_iter()
            .filter(|key| {
                art.layers.contains_key(&(key.0 as i64)) && !art.loaded.contains_key(key) && art.loading.insert(*key)
            })
            .collect();
        if wanted.is_empty() {
            return;
        }
        let generation = art.generation;
        let library = board.library.clone();
        let job = cx.background_spawn(async move {
            let mut db = store().ok();
            wanted
                .into_iter()
                .map(|key| {
                    let image = db.as_mut().and_then(|db| {
                        let (_, bytes) = db.playlists_for(true, library.as_deref()).cover(key.0 as i64).ok()??;
                        crate::backend::playlist_image(&bytes, 384)
                    });
                    (key, image)
                })
                .collect::<Vec<_>>()
        });
        cx.spawn(async move |this, cx| {
            let images = job.await;
            let _ = this.update(cx, |this, cx| {
                let board = &mut this.playlists;
                if board.art.generation != generation {
                    return;
                }
                for (key, image) in images {
                    board.art.loading.remove(&key);
                    if let Some(image) = image
                        && (board.nearby.contains(&key)
                            || board.editor.as_ref().is_some_and(|ed| ed.playlist.summary.id == key.0 as i64))
                    {
                        board.art.loaded.insert(key, image);
                    }
                }
                this.visual_cover_ready(cx);
            });
        })
        .detach();
    }

    pub(crate) fn forget_station_image(&mut self, cx: &mut Context<Self>) {
        if self.playlists.art.provider_station.take().is_some() {
            self.refresh_queue_art(cx);
        }
    }

    pub(crate) fn set_station_image(&mut self, id: String, image: Arc<RenderImage>, cx: &mut Context<Self>) {
        self.playlists.art.provider_station = Some((id, image));
        if !self.playlists.art.stations.is_empty() {
            self.refresh_queue_art(cx);
        }
    }

    pub(crate) fn set_playlist_blocks(&mut self, queue: &honeyamp_core::player::QueueView, cx: &mut Context<Self>) {
        let blocks: Vec<_> = queue
            .albums
            .iter()
            .filter_map(|block| {
                let (id, _) = block.tracks.first()?.origin?;
                Some((block.id.0, id))
            })
            .collect();
        let stations: Vec<_> = queue
            .albums
            .iter()
            .filter(|block| {
                block.playlist
                    && block.tracks.iter().any(|row| {
                        row.remote.as_ref().is_some_and(|r| r.station_id.is_some() || r.radio_cursor.is_some())
                    })
            })
            .map(|block| (block.id.0, block.tracks.iter().find_map(|row| row.remote.as_ref()?.station_id.clone())))
            .collect();
        if self.playlists.art.stations != stations {
            let ids = stations.iter().map(|(id, _)| *id).collect();
            let view = (!stations.is_empty()).then(|| self.source.station_view(cx));
            self.queue.update(cx, |queue, cx| queue.set_stations(ids, view, cx));
        }
        if self.playlists.art.blocks != blocks || self.playlists.art.stations != stations {
            self.playlists.art.stations = stations;
            self.playlists.art.blocks = blocks;
            self.refresh_queue_art(cx);
        }
    }

    pub(super) fn refresh_queue_art(&mut self, cx: &mut Context<Self>) {
        let art = &mut self.playlists.art;
        art.queue_generation += 1;
        if !art.stations.is_empty() && art.station_image.is_none() {
            art.station_image = crate::main_window::source::station_thumbnail();
        }
        let stations: HashMap<_, _> = art
            .stations
            .iter()
            .filter_map(|(id, station)| {
                let image = art
                    .provider_station
                    .as_ref()
                    .filter(|(key, _)| Some(key) == station.as_ref())
                    .map(|(_, image)| image)
                    .or(art.station_image.as_ref())?;
                Some((*id, image.clone()))
            })
            .collect();
        if art.blocks.is_empty() || !app::state(cx).config.library.playlists {
            self.queue.update(cx, |q, cx| q.set_playlist_headers(stations, cx));
            return;
        }
        let generation = art.queue_generation;
        let library = self.playlists.library.clone();
        let blocks = art.blocks.clone();
        let job = cx.background_spawn(async move {
            let mut headers = HashMap::new();
            if let Ok(mut db) = store() {
                let lists = db.playlists_for(true, library.as_deref());
                let mut cache = HashMap::new();
                for (block, id) in blocks {
                    let image = cache.entry(id).or_insert_with(|| {
                        let (_, bytes) = lists.cover(id).ok()??;
                        crate::backend::playlist_image(&bytes, 96)
                    });
                    if let Some(image) = image {
                        headers.insert(block, image.clone());
                    }
                }
            }
            headers
        });
        cx.spawn(async move |this, cx| {
            let mut headers = job.await;
            let _ = this.update(cx, |this, cx| {
                if this.playlists.art.queue_generation == generation {
                    headers.extend(stations);
                    this.queue.update(cx, |queue, cx| queue.set_playlist_headers(headers, cx));
                }
            });
        })
        .detach();
    }
}
