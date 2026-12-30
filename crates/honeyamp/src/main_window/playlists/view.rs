//! Translate playlist snapshots into the same tiles, panels and events as albums.
use super::*;
use crate::backend::keys::grid_key;
use honeyamp_core::library::{Album, Track};
use honeyamp_ui::{
    album_grid::{
        AlbumDetails, AlbumTrack, CoverChange, GridAlbum, GridEvent, GridMenuTarget, MetaPart, PanelLayout,
        PlaylistEvent, TrackSource, VisualChanged, fallback_colors,
    },
    format::duration,
    motion::{Clock, Spring},
    tint::{CoverColors, Rgb},
};

pub(super) const NEW: AlbumKey = AlbumKey(u64::MAX);

/// Keep display lookups separate from the editor. Reordering and copying a
/// provider reference must preserve its identity, even if it plays a local file.
#[derive(Default)]
pub(super) struct Metadata {
    rows: HashMap<PlaylistTrack, PlaylistTrack>,
    requested: Option<(i64, i64)>,
    task: Option<Task<()>>,
}

impl Metadata {
    pub(super) fn cancel(&mut self) {
        self.task = None;
        self.requested = None;
    }

    pub(super) fn display<'a>(&'a self, original: &'a PlaylistTrack) -> &'a PlaylistTrack {
        self.rows.get(original).unwrap_or(original)
    }
}

fn count(n: usize) -> String {
    honeyamp_i18n::format("ui-tracks", &[("count", n.into())])
}

fn label(name: &str) -> String {
    name.replace(['\n', '\r', '\u{85}', '\u{2028}', '\u{2029}'], " ")
}

pub(in crate::main_window) fn glide(id: ElementId, target: f32, window: &mut Window, cx: &mut App) -> f32 {
    let spring = window.use_keyed_state(id, cx, |_, _| Spring::rest(target));
    spring.update(cx, |spring, cx| {
        let clock = Clock::global(cx);
        let now = clock.now();
        if spring.target() != target {
            clock.spring_to_at(now, spring, target, Spring::RING);
        }
        if spring.settle(now) {
            honeyamp_ui::debug::animate(window, cx, "list movement");
        }
        spring.value(now)
    })
}

// Sample the same BGRA thumbnails the collage shows. A small, vivid detail
// should not tint the entire panel, even if it won the album's colour vote.
fn collage_colors(art: &[AlbumKey], images: &HashMap<AlbumKey, Arc<RenderImage>>) -> CoverColors {
    let mut sum = [0_u32; 3];
    let mut area = 0;
    for (i, key) in art.iter().enumerate() {
        let Some(bytes) = images.get(key).and_then(|image| image.as_bytes(0)) else { continue };
        let weight = if art.len() == 3 && i == 0 { 2 } else { 1 };
        let pixels = bytes.len() / 4;
        if pixels == 0 {
            continue;
        }
        // Give each tile the same sample count regardless of thumbnail size.
        for i in 0..1024 {
            let start = (i * pixels / 1024) * 4;
            for (channel, &value) in sum.iter_mut().zip(&bytes[start..]) {
                *channel += u32::from(value) * weight;
            }
            area += weight;
        }
    }
    if area == 0 {
        return fallback_colors(0);
    }
    let [b, g, r] = sum.map(|v| (v / area) as u8);
    let primary = Rgb::new(r, g, b);
    let [b, g, r] = sum.map(|v| (v * 4 / (area * 5)) as u8);
    let secondary = Rgb::new(r, g, b);
    CoverColors { primary, secondary }
}

impl Board {
    pub(super) fn title(&self, source: &PlaylistTrack) -> String {
        match self.metadata.display(source) {
            PlaylistTrack::Stream(remote) => label(&remote.title),
            PlaylistTrack::Provider { .. } => tr("playlist-unavailable").to_owned(),
            PlaylistTrack::Local(_) => {
                self.metadata(source).map_or_else(|| tr("playlist-unavailable").to_string(), |(t, _)| label(&t.title))
            }
        }
    }

    pub(super) fn metadata(&self, source: &PlaylistTrack) -> Option<(&Track, &Album)> {
        let PlaylistTrack::Local(key) = self.metadata.display(source) else { return None };
        let catalog = self.catalog.as_ref()?;
        let track = catalog.library().track(catalog.playlist_track(*key)?)?;
        Some((track, catalog.library().album(track.album)?))
    }

    // Only the copy shown in the grid defines a row in its album panel.
    pub(super) fn album_position(&self, source: &PlaylistTrack) -> Option<(AlbumKey, usize)> {
        let PlaylistTrack::Local(key) = self.metadata.display(source) else { return None };
        let catalog = self.catalog.as_ref()?;
        let (at, track) = catalog.track_in_album(*key)?;
        Some((grid_key(&catalog.library().album(track.album)?.key), at))
    }

    fn key(&self, source: &PlaylistTrack) -> Option<AlbumKey> {
        self.metadata(source).map(|(_, album)| grid_key(&album.key))
    }

    fn artwork(&self, playlist: &Playlist) -> Vec<AlbumKey> {
        let Some(catalog) = &self.catalog else { return Vec::new() };
        let tracks = playlist.entries.iter().map(|e| self.metadata.display(&e.track));
        crate::backend::playlist_artwork(catalog, tracks).iter().map(grid_key).collect()
    }

    pub(in crate::main_window) fn new(window: &mut Window, focus: FocusHandle, cx: &mut Context<MainWindow>) -> Self {
        let grid = cx.new(|cx| {
            let mut grid = AlbumGrid::new(vec![], cx);
            grid.enable_playlist_editing(focus);
            grid
        });
        cx.subscribe_in(&grid, window, MainWindow::playlist_grid_event).detach();
        cx.subscribe_in(&grid, window, |this, _, event: &PlaylistEvent, window, cx| {
            let action = match *event {
                PlaylistEvent::Focus(i) => Action::Focus(i),
                PlaylistEvent::Drag { from, gap } => Action::Drag(from, gap),
            };
            this.playlist_action(action, window, cx);
        })
        .detach();
        cx.subscribe(&grid, |this, grid, _: &VisualChanged, cx| {
            if !this.playlists.active {
                return;
            }
            let model = grid.read(cx);
            if let Some(editor) = &mut this.playlists.editor {
                let key = AlbumKey(editor.playlist.summary.id as u64);
                editor.set_marks(model.visual_items().into_iter().filter_map(|(album, i)| i.filter(|_| album == key)));
                if model.in_tracks()
                    && let Some((_, i)) = model.track_cursor()
                {
                    editor.focus(i);
                }
            }
            this.center.update(cx, |center, cx| {
                center.cancel_order_drag(cx);
                cx.notify();
            });
        })
        .detach();
        Self { grid: Some(grid), library: crate::api::active_library(cx).map(|s| s.0), ..Self::default() }
    }

    pub(in crate::main_window) fn track_art(&self, index: usize) -> Option<AlbumKey> {
        self.key(&self.editor.as_ref()?.playlist.entries.get(index)?.track)
    }

    /// A playlist collage can still show an album the library grid evicted.
    /// Custom covers belong to the playlist and follow its own revision.
    pub(in crate::main_window) fn retain_album_covers(&self, change: impl Fn(AlbumKey) -> CoverChange, cx: &mut App) {
        let Some(grid) = &self.grid else { return };
        let refresh = |key: AlbumKey| {
            if self.art.layers.contains_key(&(key.0 as i64)) || change(key) == CoverChange::Keep {
                CoverChange::Keep
            } else {
                // A failed load never reaches a collage, so don't leave an
                // obsolete image waiting indefinitely for a replacement.
                CoverChange::Remove
            }
        };
        self.images.borrow_mut().retain(|&key, _| refresh(key) == CoverChange::Keep);
        grid.update(cx, |grid, cx| grid.retain_covers(refresh, cx));
    }

    pub(in crate::main_window) fn sync_covers(&self, rows: std::ops::Range<usize>, cx: &mut App) {
        let Some(grid) = &self.grid else { return };
        let mut keys = self.nearby.clone();
        // The collapsed preview and the scrolled order list can show different tracks.
        for range in [0..6, rows] {
            keys.extend(
                grid.read(cx).visual_preview(range).iter().filter_map(|(_, index, _)| self.track_art((*index)?)),
            );
        }
        let mut images = crate::covers::with(cx, |provider, _| provider.visual_covers(&keys));
        images.extend(self.art.loaded.iter().map(|(&key, image)| (key, image.clone())));
        grid.update(cx, |grid, cx| {
            for &key in &self.nearby {
                if !grid.has_cover(key)
                    && let Some(image) = images.get(&key)
                {
                    grid.set_cover(key, image.clone(), cx);
                }
            }
            grid.trim_covers(&self.nearby, None, cx);
            if let Some(editor) = &self.editor {
                let key = AlbumKey(editor.playlist.summary.id as u64);
                let art = if self.art.loaded.contains_key(&key) { vec![key] } else { self.artwork(&editor.playlist) };
                grid.set_colors(key, collage_colors(&art, &images), cx);
            }
        });
        *self.images.borrow_mut() = images;
    }

    fn tile_data(&self, list: &Playlist) -> GridAlbum {
        let art = self.artwork(list);
        GridAlbum {
            key: AlbumKey(list.summary.id as u64),
            title: label(&list.summary.name).into(),
            artist: count(list.entries.len()).into(),
            missing_cover: art.is_empty() && !self.art.layers.contains_key(&list.summary.id),
            colors: collage_colors(&art, &self.images.borrow()),
            collage: art,
            notes: vec![],
        }
    }

    pub(super) fn details(&self, list: &Playlist) -> AlbumDetails {
        let mut total = Some(0_u64);
        let mut sources = Vec::with_capacity(list.entries.len());
        let tracks = list
            .entries
            .iter()
            .enumerate()
            .map(|(i, entry)| {
                let info = match self.metadata.display(&entry.track) {
                    PlaylistTrack::Stream(t) => Some((t.artist.as_str(), t.album.as_str(), t.duration_ms)),
                    _ => self
                        .metadata(&entry.track)
                        .map(|(t, album)| (t.artist.as_str(), album.title.as_str(), u64::from(t.duration_ms))),
                };
                total = total.and_then(|sum| sum.checked_add(info?.2));
                sources.push(TrackSource {
                    artist: label(info.map_or("", |t| t.0)).into(),
                    album: label(info.map_or("", |t| t.1)).into(),
                    cover: self.key(&entry.track),
                });
                AlbumTrack {
                    explicit: false,
                    id: entry.id as u128,
                    disc: 1,
                    number: (i + 1).to_string().into(),
                    title: self.title(&entry.track).into(),
                    duration: info.map_or_else(String::new, |(_, _, ms)| duration(ms as f32 / 1000.)).into(),
                    mark: Default::default(),
                }
            })
            .collect();
        let mut meta = vec![MetaPart::text(count(list.entries.len()))];
        if list.entries.is_empty() {
            meta = vec![MetaPart::text(tr("playlist-empty")), MetaPart::text(tr("playlist-empty-hint"))];
        } else if let Some(ms) = total {
            meta.push(MetaPart::text(duration(ms as f32 / 1000.)));
        }
        AlbumDetails {
            layout: PanelLayout::Playlist(sources),
            meta,
            tracks,
            playing: None,
            reasons: vec![],
            notes: vec![],
        }
    }

    pub(super) fn reload(&self, cx: &mut App) {
        let Some(grid) = &self.grid else { return };
        let mut tiles: Vec<_> = self.visible.iter().map(|&i| self.tile_data(&self.lists[i])).collect();
        tiles.push(GridAlbum {
            key: NEW,
            title: tr("playlist-new").into(),
            artist: if self.visible.is_empty() && !self.filter.is_empty() {
                tr("playlist-nothing").into()
            } else {
                "".into()
            },
            missing_cover: true,
            colors: fallback_colors(0),
            collage: vec![],
            notes: vec![],
        });
        grid.update(cx, |g, cx| {
            let was_empty = g.len() <= 1 && g.selected_key() == Some(NEW);
            let target = self.editor.as_ref().map(|ed| AlbumKey(ed.playlist.summary.id as u64));
            g.set_albums_with_selection(tiles, target, cx);
            if target.is_none() && was_empty && g.len() > 1 {
                g.focus_tile(0, cx);
            }
            if let Some(ed) = &self.editor {
                let key = AlbumKey(ed.playlist.summary.id as u64);
                let details = self.details(&ed.playlist);
                if g.open_album() == Some(key) {
                    let tracks = g.in_tracks();
                    g.refresh(key, details, cx);
                    if tracks && !ed.playlist.entries.is_empty() && g.track_cursor() != Some((key, ed.cursor)) {
                        g.put_track_cursor(ed.cursor, cx);
                    }
                } else {
                    g.select_key(key, cx);
                    g.open(key, details, cx);
                }
            } else if g.open_album().is_some() {
                g.close(cx);
            }
        });
    }
}

impl MainWindow {
    pub(crate) fn reset_playlist_metadata(&mut self, cx: &mut Context<Self>) {
        self.playlists.metadata = Metadata::default();
        if self.playlists.active {
            self.filter_playlists(cx);
        }
    }

    pub(super) fn load_playlist_metadata(&mut self, cx: &mut Context<Self>) {
        let board = &mut self.playlists;
        let Some(editor) = &board.editor else {
            board.metadata.cancel();
            return;
        };
        let summary = &editor.playlist.summary;
        let request = (summary.id, summary.revision);
        if board.metadata.requested == Some(request) {
            return;
        }
        board.metadata.requested = Some(request);
        board.metadata.task = None;
        let mut seen = std::collections::HashSet::new();
        let tracks: Vec<_> = editor
            .playlist
            .entries
            .iter()
            .map(|e| &e.track)
            .filter(|t| {
                !matches!(t, PlaylistTrack::Local(_)) && !board.metadata.rows.contains_key(*t) && seen.insert(*t)
            })
            .cloned()
            .collect();
        if tracks.is_empty() {
            return;
        }
        board.metadata.task = Some(cx.spawn(async move |this, cx| {
            let task = std::sync::Arc::new(());
            let pages = tracks.chunks(honeyamp_plugins::source::MAX_ITEMS);
            let total = pages.len();
            let mut dirty = false;
            let mut last_update = std::time::Instant::now();
            for (index, page) in pages.enumerate() {
                let preview = cx.update(|cx| crate::api::playlist_preview(cx, std::sync::Arc::downgrade(&task)));
                let input = page.to_vec();
                let result = cx.background_spawn(async move { preview(input) }).await;
                let keep = this.update(cx, |this, cx| {
                    let board = &mut this.playlists;
                    if !board.active
                        || !app::state(cx).config.library.playlists
                        || board.editor.as_ref().is_none_or(|e| {
                            let s = &e.playlist.summary;
                            (s.id, s.revision) != request
                        })
                    {
                        board.metadata.requested = None;
                        return false;
                    }
                    for (original, resolved) in page.iter().zip(result) {
                        if original != &resolved {
                            board.metadata.rows.insert(original.clone(), resolved);
                            dirty = true;
                        }
                    }
                    if dirty
                        && (index == 0 || index + 1 == total || last_update.elapsed() >= Duration::from_millis(250))
                    {
                        dirty = false;
                        last_update = std::time::Instant::now();
                        this.filter_playlists(cx);
                        player::with(cx, |p, _| p.playlists_changed());
                    }
                    true
                });
                if !matches!(keep, Ok(true)) {
                    break;
                }
            }
        }));
    }

    pub(in crate::main_window) fn refresh_playlist_playing(&self, cx: &mut App) {
        let b = &self.playlists;
        let (Some(grid), Some(ed)) = (&b.grid, &b.editor) else { return };
        let track = if let Some((id, row)) = playing_origin(cx)
            && id == ed.playlist.summary.id
        {
            ed.playlist.entries.iter().position(|entry| entry.id == row)
        } else {
            self.shown_track.as_ref().and_then(|(key, index, _)| {
                ed.playlist.entries.iter().position(|entry| b.album_position(&entry.track) == Some((*key, *index)))
            })
        };
        grid.update(cx, |g, cx| g.set_playing_track(AlbumKey(ed.playlist.summary.id as u64), track, cx));
    }

    fn playlist_grid_event(
        &mut self,
        grid: &Entity<AlbumGrid>,
        event: &GridEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.playlists.active {
            return;
        }
        let board = &mut self.playlists;
        let action = match *event {
            GridEvent::RangeChanged { ref nearby, .. } => {
                board.nearby = nearby.clone();
                self.request_playlist_art(cx);
                self.visual_cover_ready(cx);
                return;
            }
            GridEvent::Selected(key) => {
                let g = grid.read(cx);
                if g.selected_key() != Some(key) {
                    return;
                }
                board.cursor = g.selected();
                if g.focus() == honeyamp_ui::album_grid::GridFocus::Tiles
                    && g.open_album().is_some_and(|open| open != key)
                {
                    board.clear_marks(cx);
                    board.metadata.cancel();
                    board.editor = None;
                    grid.update(cx, |g, cx| g.close(cx));
                }
                return;
            }
            GridEvent::OpenRequested(NEW) | GridEvent::Play(NEW) => Action::New,
            GridEvent::OpenRequested(key) => {
                let Some(i) = grid.read(cx).index_of(key) else { return };
                Action::Open(i)
            }
            GridEvent::Closed(key) => {
                if board.editor.as_ref().is_some_and(|ed| ed.playlist.summary.id as u64 == key.0) {
                    board.metadata.cancel();
                    board.editor = None;
                    board.clear_marks(cx);
                }
                return;
            }
            GridEvent::Play(key) => {
                let Some(i) = grid.read(cx).index_of(key) else { return };
                if grid.read(cx).open_album() == Some(key) { Action::Whole(None) } else { Action::PlayTile(i) }
            }
            GridEvent::TrackActivated { album, track } => {
                if !board.accepts_panel(album, Some(track)) {
                    return;
                }
                Action::Play(track)
            }
            GridEvent::PlayNext(key) | GridEvent::Enqueue(key) => {
                if !board.accepts_panel(key, None) {
                    return;
                }
                self.send_playlist(
                    None,
                    true,
                    Some(if matches!(event, GridEvent::PlayNext(_)) { Placement::Next } else { Placement::End }),
                    cx,
                );
                return;
            }
            GridEvent::ContextMenu { target, position } => match target {
                GridMenuTarget::Tile(NEW) => Action::New,
                GridMenuTarget::Tile(key) => {
                    let Some(i) = grid.read(cx).index_of(key) else { return };
                    Action::TileMenu(i, position)
                }
                GridMenuTarget::Track { album, track } => {
                    if !board.accepts_panel(album, Some(track)) {
                        return;
                    }
                    Action::Menu(Some(track), position)
                }
                GridMenuTarget::Album(key) if board.accepts_panel(key, None) => Action::Menu(None, position),
                _ => return,
            },
            _ => return,
        };
        self.playlist_action(action, window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::{AlbumKey, Rgb, collage_colors};
    #[test]
    fn three_covers_give_half_the_area_to_the_first_image() {
        let keys = [AlbumKey(1), AlbumKey(2), AlbumKey(3)];
        let images = keys
            .into_iter()
            .zip([[240, 0, 0], [0, 200, 0], [0, 0, 160]])
            .map(|(key, [r, g, b])| (key, honeyamp_ui::images::render_image(1, 1, vec![r, g, b, 255]).unwrap()))
            .collect();
        assert_eq!(collage_colors(&keys, &images).primary, Rgb::new(120, 50, 40));
    }
}
