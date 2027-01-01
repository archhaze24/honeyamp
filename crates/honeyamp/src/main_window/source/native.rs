use super::*;
use honeyamp_core::net::playback::{QueueCollection, QueueContext as Launch, QueueList};
use honeyamp_ui::album_grid::{
    AlbumDetails, AlbumTrack, GridAlbum, GridEvent, GridMenuTarget, MetaPart, PanelLayout, TrackSource, fallback_colors,
};
use std::{collections::HashSet, ops::Range};

#[derive(Clone, Copy, PartialEq)]
pub(super) enum FocusTarget {
    Header(usize),
    Grid(usize),
    // Identical rows share a spring. A change in height also morphs the outline.
    Rows { section: usize, height: f32 },
    List,
}

impl FocusTarget {
    pub fn motion(self, next: Self) -> Option<Motion> {
        if self == next {
            return None;
        }
        Some(match (self, next) {
            (Self::Rows { section: a, .. }, Self::Rows { section: b, .. }) if a == b => {
                Motion { seconds: 0.16, ..Motion::REFLOW }
            }
            _ => Motion::REFLOW,
        })
    }
}

#[derive(Default)]
pub(super) struct View {
    pub playlist_changed: bool,
    pub playlist_tracks_changed: bool,
    pub navigation: Option<usize>,
    pub track_rows: bool,
    pub track_columns: usize,
    pub track_anchor: Option<super::columns::Anchor>,
    pub(super) filter: Option<Box<super::filter::Matches>>,
    pub header_mark: cursor::Mark,
    pub outline: cursor::Mark,
    pub focus_target: std::cell::Cell<Option<FocusTarget>>,
    pub row_ring: std::cell::Cell<Option<Spring>>,
    pub outline_offset: std::cell::Cell<Pixels>,
    pub transition: std::cell::Cell<Option<(cursor::Shape, Option<Pixels>, Tween)>>,
    column: Option<usize>,
    pub revision: u64,
    pub reveal: Option<Tween>,
    pub recent_count: usize,
    pub recent: Option<stream_likes::RecentReveal>,
    pub grid: Option<Entity<AlbumGrid>>,
    pub scroll: ScrollHandle,
    pub reveal_after_layout: std::cell::Cell<bool>,
    pub restore_offset: std::cell::Cell<Option<f32>>,
    pub glide: std::cell::Cell<Option<(ScrollMotion, Pixels)>>,
    pub appended: Option<(usize, Tween)>,
    pub form: Option<Box<super::form::Inputs>>,
    pub sections: Vec<(Range<usize>, Entity<AlbumGrid>)>,
    nearby_tracks: Vec<AlbumKey>,
    pub(super) visible: Range<usize>,
    seen: HashSet<String>,
    panel_seen: HashSet<String>,
    playlists: Option<Playlists>,
    pub(super) after_load: Option<(usize, Command)>,
    pub panel: Option<(AlbumKey, Page)>,
    pub(super) origin: Option<Kind>,
    artist: Option<Launch>,
}

fn subject_context(item: &Item, section: Option<&str>) -> Launch {
    let artist = item.kind == Kind::Artist;
    Launch {
        name: item.title.clone(),
        subtitle: artist.then(|| section.unwrap_or_else(|| tr("app-artist")).to_owned()),
        portrait: item.artwork.clone().filter(|_| artist),
    }
}

impl Browser {
    fn leave_page(&mut self, next: &Request) {
        let reloading = std::mem::take(&mut self.reloading);
        let Some(old) = self.current.take() else { return };
        // Keep the old grid under the dialog while the fresh one loads the
        // expanded playlist and follows its cursors. The preview cannot act.
        if reloading && old.native.playlist_changed && old.native.panel.is_some() && self.position.is_some() {
            self.preview = Some(old);
            return;
        }
        // Reopening the full history refreshes it. Back still restores a filtered list.
        if reloading || (old.is_history() && old.native.filter.is_none() && old.request == *next) {
            return;
        }
        self.push_history(old);
    }

    pub(super) fn list_context(&self, index: usize) -> Option<Launch> {
        let loc = self.current.as_ref()?;
        let section = loc.page.sections.iter().rev().find(|s| s.start <= index).map(|s| s.title.as_str());
        if let Some(subject) = loc.page.subject.as_deref() {
            if loc.track_album().is_some_and(|range| range.contains(&index)) {
                return None;
            }
            return (subject.kind != Kind::Album).then(|| subject_context(subject, section));
        }
        if let Some(artist) = &loc.native.artist {
            return Some(artist.clone());
        }
        let name = if let Some(title) = section {
            title.to_owned()
        } else if loc.is_history() {
            loc.page.heading.as_ref()?.title.clone()
        } else if let Request::Browse { tab, .. } = &loc.request {
            self.descriptor.as_ref()?.tabs.iter().find(|t| t.id == *tab)?.title.clone()
        } else {
            return None;
        };
        Some(Launch { name, subtitle: self.descriptor.as_ref().map(|d| d.name.clone()), portrait: None })
    }
}

fn entry_tile(len: usize, columns: usize, column: usize, from_below: bool) -> usize {
    let last = len.saturating_sub(1);
    let start = if from_below { last / columns * columns } else { 0 };
    (start + column.min(columns - 1)).min(last)
}

fn tiles(page: &Page, range: Range<usize>) -> Vec<GridAlbum> {
    page.items
        .iter()
        .enumerate()
        .take(range.end)
        .skip(range.start)
        .map(|(i, item)| GridAlbum {
            key: AlbumKey(i as u64),
            title: item.title.clone().into(),
            artist: item.subtitle.clone().unwrap_or_default().into(),
            missing_cover: item.artwork.is_none(),
            colors: fallback_colors(i),
            collage: vec![],
            notes: vec![],
        })
        .collect()
}

// Tile keys are zero-based. Reserve the upper half for playlist occurrences,
// so the same row number in two open or closing panels cannot share a cover.
fn track_key(panel: AlbumKey, row: usize) -> AlbumKey {
    AlbumKey((1_u64 << 63) | (panel.0 << 32) | row as u64)
}

fn panel_tracks(items: &[Item], start: usize, playlist: bool) -> Vec<AlbumTrack> {
    items
        .iter()
        .zip(start..)
        .map(|(track, i)| AlbumTrack {
            id: i as u128,
            disc: track.disc.filter(|_| !playlist).unwrap_or(1),
            number: track.number.filter(|_| !playlist).map_or_else(|| (i + 1).to_string(), |n| n.to_string()).into(),
            title: track.title.clone().into(),
            explicit: track.explicit,
            duration: track.duration_ms.map(|ms| duration(ms as f32 / 1000.0)).unwrap_or_default().into(),
            mark: Default::default(),
        })
        .collect()
}

fn playlist_sources(key: AlbumKey, items: &[Item], start: usize) -> Vec<TrackSource> {
    items
        .iter()
        .zip(start..)
        .map(|(track, index)| TrackSource {
            artist: track.subtitle.clone().unwrap_or_default().into(),
            album: "".into(),
            cover: track.artwork.as_ref().map(|_| track_key(key, index)),
        })
        .collect()
}

fn details(key: AlbumKey, item: &Item, page: &Page) -> AlbumDetails {
    let tracks = panel_tracks(&page.items, 0, item.kind == Kind::Playlist);
    let layout = if item.kind == Kind::Playlist {
        PanelLayout::Playlist(playlist_sources(key, &page.items, 0))
    } else {
        PanelLayout::Album
    };
    let meta = page
        .heading
        .as_ref()
        .and_then(|h| h.subtitle.as_ref())
        .or(item.subtitle.as_ref())
        .into_iter()
        .map(
            |name| {
                if item.artist_id.is_some() { MetaPart::link(name.clone(), 0) } else { MetaPart::text(name.clone()) }
            },
        )
        .collect();
    AlbumDetails { layout, tracks, meta, playing: None, reasons: vec![], notes: vec![] }
}

// Count playable occurrences, not IDs. Repeated tracks can have different event contexts.
pub(super) fn playable_rows(items: &[Item], index: usize) -> (Vec<(Item, usize)>, usize) {
    let playable = |i: &&Item| i.kind == Kind::Track && i.play;
    let start = items[..index].iter().filter(playable).count();
    let tracks = items.iter().filter(playable);
    let numbers = super::collection::occurrences(tracks.clone().map(|item| item.id.as_str()));
    let rows = tracks.cloned().zip(numbers).collect();
    (rows, start)
}

impl View {
    fn owns_track(&self, open: Option<AlbumKey>, album: AlbumKey, track: usize) -> bool {
        open == Some(album) && self.panel.as_ref().is_some_and(|(key, page)| *key == album && track < page.items.len())
    }

    pub(super) fn scroll_spring(&self) -> Spring {
        let y = self.scroll.offset().y;
        match self.glide.get() {
            Some((ScrollMotion::Spring(spring), last)) if last == y => spring,
            _ => Spring::rest(-f32::from(y)),
        }
    }

    pub(super) fn grid_for(&self, index: usize) -> Option<&Entity<AlbumGrid>> {
        if self.sections.is_empty() {
            self.grid.as_ref()
        } else {
            self.sections.iter().find(|(r, _)| r.contains(&index)).map(|(_, grid)| grid)
        }
    }

    pub(super) fn set_section(&mut self, index: usize, cx: &mut Context<MainWindow>) {
        let next = self.grid_for(index).cloned();
        if self.grid != next {
            if let Some(g) = self.grid.take() {
                g.update(cx, |g, cx| {
                    g.set_cursor_enabled(false, cx);
                    g.focus_tile(g.selected(), cx);
                });
            }
            if let Some(g) = &next {
                g.update(cx, |g, cx| g.set_cursor_enabled(true, cx));
            }
            self.after_load = None;
            self.grid = next;
        }
    }
}

/// The two playlist grids share one scroll view but have independent page cursors.
struct Playlists {
    owned: String,
    liked: honeyamp_plugins::source::Tab,
    reading_liked: bool,
}

#[derive(Debug, PartialEq, Eq)]
enum GridPlayback {
    PageTrack,
    PanelTrack(AlbumKey, usize),
    Album,
}

impl Location {
    fn grid_playback(&self, cmd: &Command, row: Option<(AlbumKey, usize)>) -> GridPlayback {
        match row {
            Some((album, index)) if *cmd != Command::PlayAlbum => GridPlayback::PanelTrack(album, index),
            None if self.page_track().is_some() => GridPlayback::PageTrack,
            _ => GridPlayback::Album,
        }
    }

    fn group_playlists(&mut self, descriptor: &Descriptor) {
        let page = &mut self.page;
        let Some(owned_id) = descriptor.roles.get("playlists") else { return };
        let owned = matches!(&self.request, Request::Browse {tab,..} if tab == owned_id)
            || matches!(&self.request,Request::Detail{id,..} if Some(id) == descriptor.playlists_detail.as_ref());
        if !owned
            || page.layout != Layout::Grid
            || !page.sections.is_empty()
            || !page.items.iter().all(|i| i.kind == Kind::Playlist)
        {
            return;
        }
        let Some(tab) = descriptor.tabs.iter().find(|t| &t.id == owned_id) else { return };
        let Some(index) = page.links.iter().position(|link| Some(&link.id) == descriptor.saved_playlists_link.as_ref())
        else {
            return;
        };
        self.native.playlists =
            Some(Playlists { owned: tab.title.clone(), liked: page.links.remove(index), reading_liked: false });
        self.start_playlist_section(0);
    }

    // A group can start with one or more empty pages. Wait until it has a tile.
    fn start_playlist_section(&mut self, start: usize) {
        let Some(group) = &self.native.playlists else { return };
        if start < self.page.items.len()
            && self.page.sections.last().is_none_or(|last| last.liked_collection != group.reading_liked)
        {
            self.page.sections.push(honeyamp_plugins::source::Section {
                title: if group.reading_liked { group.liked.title.clone() } else { group.owned.clone() },
                start,
                layout: Layout::Grid,
                liked_collection: group.reading_liked,
            });
        }
    }

    pub(super) fn waiting_for_playlists(&self) -> bool {
        self.page.items.is_empty() && self.grouped_playlists() && self.next().is_some()
    }

    pub(super) fn grouped_playlists(&self) -> bool {
        self.native.playlists.is_some()
    }

    pub(super) fn next_playlists(&self) -> Option<Request> {
        let group = self.native.playlists.as_ref()?;
        let cursor = self.page.next_cursor.clone();
        match (group.reading_liked, cursor) {
            (false, None) => Some(Request::Detail { id: group.liked.id.clone(), cursor: None }),
            (true, Some(token)) => Some(Request::Detail { id: group.liked.id.clone(), cursor: Some(token) }),
            _ => None,
        }
    }

    pub(super) fn is_history(&self) -> bool {
        matches!(&self.request, Request::Detail { id, .. } if id == super::history::ALL)
    }

    pub(super) fn queue_list(&self, session: Option<u64>, index: usize) -> Option<QueueList> {
        let (id, tab) = match &self.request {
            Request::Browse { tab, .. } => (tab, true),
            Request::Detail { id, .. } => (id, false),
            _ => return None,
        };
        use honeyamp_core::net::playback::CollectionArt;
        let current = self.page.sections.iter().rev().find(|s| s.start <= index);
        let section = current.map(|s| s.title.clone());
        let collection = if self.is_history() || (1..=self.native.recent_count).contains(&index) {
            Some(CollectionArt::History)
        } else if self.page.liked_collection || current.is_some_and(|s| s.liked_collection) {
            Some(CollectionArt::Likes)
        } else {
            None
        };
        if !tab && section.is_none() && collection.is_none() && self.page.next_cursor.is_none() {
            return Some(super::collection::playlist_list(id, session?, &self.page.items));
        }
        Some(QueueList { session: session?, id: id.clone(), tab, section, collection, tracks: None })
    }

    fn queue_rows(&self, range: Range<usize>, index: usize) -> (Vec<(Item, usize)>, usize) {
        let offset = index - range.start;
        let (mut rows, start) = playable_rows(&self.page.items[range], offset);
        if (self.is_history() || matches!(self.request, Request::Browse { .. }) && !self.page.sections.is_empty())
            && let Some(prefix) = rows.get_mut(..=start)
        {
            // History and Home put the requested song first.
            prefix.rotate_right(1);
            return (rows, 0);
        }
        (rows, start)
    }

    // Keep an open playlist through its refresh. Grid keys are page offsets,
    // so only reuse a grid whose tiles still identify the same records.
    pub(super) fn refresh_open_playlist(&mut self, old: Location, cx: &mut Context<MainWindow>) {
        let Some((key, prior)) = &old.native.panel else { return };
        let Some(grid) = old.native.grid.clone() else { return };
        let key = *key;
        let index = key.0 as usize;
        if old.request != self.request
            || old.cursor != index
            || self.cursor != index
            || self.native.grid.is_none()
            || grid.read(cx).open_album() != Some(key)
            || self.page.items.get(index).is_none_or(|item| item.kind != Kind::Playlist)
            || self.native.panel.as_ref().is_some_and(|(current, _)| *current != key)
        {
            return;
        }
        let range = |loc: &Location| {
            if loc.native.sections.is_empty() {
                Some(0..loc.page.items.len())
            } else {
                loc.native.sections.iter().find(|(r, _)| r.contains(&index)).map(|(r, _)| r.clone())
            }
        };
        let Some(new_range) = range(self) else { return };
        if range(&old) != Some(new_range.clone())
            || new_range.clone().any(|i| {
                let (a, b) = (&old.page.items[i], &self.page.items[i]);
                a.id != b.id || a.kind != b.kind || a.artwork != b.artwork
            })
        {
            return;
        }
        grid.update(cx, |g, cx| {
            g.set_albums(tiles(&self.page, new_range), cx);
            let Some((_, panel)) = &self.native.panel else {
                g.close(cx);
                return;
            };
            for (row, track) in prior.items.iter().enumerate() {
                if track.artwork.is_some()
                    && panel.items.get(row).and_then(|i| i.artwork.as_ref()) != track.artwork.as_ref()
                {
                    g.release_cover(track_key(key, row), cx);
                }
            }
            g.watch_panel_end(panel.next_cursor.is_some());
            g.refresh(key, details(key, &self.page.items[index], panel), cx);
        });
        if let Some((_, section)) = self.native.sections.iter_mut().find(|(r, _)| r.contains(&index)) {
            *section = grid.clone();
        }
        self.native.grid = Some(grid);
        self.native.nearby_tracks = old.native.nearby_tracks;
        self.sync_likes(cx);
    }

    pub(super) fn append_panel(&mut self, id: &str, cursor: &str, page: Page, cx: &mut Context<MainWindow>) -> bool {
        let Some((key, _)) = &self.native.panel else { return false };
        let Some(grid) = self.native.grid_for(key.0 as usize).cloned() else { return false };
        let Some((key, panel)) = &mut self.native.panel else { return false };
        if grid.read(cx).open_album() != Some(*key) || !page.items.iter().all(|i| i.kind == Kind::Track) {
            return false;
        }
        let item = &self.page.items[key.0 as usize];
        if item.id != id {
            return false;
        }
        if item.kind == Kind::Playlist {
            let start = panel.items.len();
            let tracks = panel_tracks(&page.items, start, true);
            let sources = playlist_sources(*key, &page.items, start);
            let likes =
                page.items.iter().zip(start..).filter_map(|(row, i)| likes::heart(row).map(|v| (i, v))).collect();
            if !grid.update(cx, |g, cx| g.append_playlist_tracks(*key, tracks, sources, likes, cx)) {
                return false;
            }
        }
        self.native.panel_seen.insert(cursor.to_owned());
        panel.items.extend(page.items);
        panel.action_labels.extend(page.action_labels);
        panel.next_cursor = page.next_cursor.filter(|c| !self.native.panel_seen.contains(c));
        grid.update(cx, |g, cx| {
            g.watch_panel_end(panel.next_cursor.is_some());
            if item.kind != Kind::Playlist {
                g.refresh(*key, details(*key, item, panel), cx);
            }
        });
        if item.kind != Kind::Playlist {
            self.sync_likes(cx);
        }
        true
    }

    fn track_album(&self) -> Option<Range<usize>> {
        let subject = self.page.subject.as_deref().filter(|s| s.kind == Kind::Track)?;
        let album = subject.album_id.as_deref()?;
        let sections = &self.page.sections;
        let i = (0..sections.len()).find(|&i| self.section_link(i) == Some(album))?;
        Some(sections[i].start..sections.get(i + 1).map_or(self.page.items.len(), |s| s.start))
    }

    pub(super) fn subject_row(&self) -> Option<usize> {
        let subject = self.page.subject.as_deref()?;
        self.track_album()?.find(|&i| {
            let row = &self.page.items[i];
            row.kind == Kind::Track
                && row.id == subject.id
                && (row.album_id.is_none() || row.album_id == subject.album_id)
        })
    }

    pub(super) fn track_list(&self, index: usize) -> Option<Range<usize>> {
        let page = &self.page;
        let item = page.items.get(index)?;
        if !item.play || item.kind != Kind::Track {
            return None;
        }
        if matches!(self.request, Request::Browse { .. } | Request::Detail { .. })
            && (page.liked_collection || self.native.artist.is_some() || self.is_history())
            && page.sections.is_empty()
        {
            return Some(0..page.items.len());
        }
        // A standalone album may have no heading. Its tracks still link back to its ID.
        if page.sections.is_empty() {
            let Request::Detail { id, .. } = &self.request else { return None };
            return (self.native.origin == Some(Kind::Playlist) && page.subject.is_none()
                || item.album_id.as_ref() == Some(id)
                || page
                    .subject
                    .as_ref()
                    .is_some_and(|s| matches!(s.kind, Kind::Album | Kind::Playlist | Kind::Artist)))
            .then_some(0..page.items.len());
        }
        let section = page.sections.partition_point(|s| s.start <= index).checked_sub(1)?;
        let rows = &page.sections[section];
        let recent = (1..=self.native.recent_count).contains(&index);
        if !(matches!(self.request, Request::Detail { .. })
            || matches!(self.request, Request::Browse { .. }) && (rows.liked_collection || recent))
        {
            return None;
        }
        Some(page.sections[section].start..page.sections.get(section + 1).map_or(page.items.len(), |s| s.start))
    }

    pub(super) fn more_tracks(&self) -> Option<Request> {
        let (key, panel) = self.native.panel.as_ref()?;
        let cursor = panel.next_cursor.clone()?;
        Some(Request::Detail { id: self.page.items.get(key.0 as usize)?.id.clone(), cursor: Some(cursor) })
    }

    fn eager_rows(&self, data_saver: bool) -> bool {
        !data_saver
            && self.native.filter.is_none()
            && self.page.sections.is_empty()
            && self.page.layout == Layout::Rows
            && self.page.items.first().is_some_and(|row| row.kind == Kind::Track)
            && (self.page.liked_collection
                || self.native.origin == Some(Kind::Playlist)
                || self.page.subject.as_ref().is_some_and(|item| item.kind == Kind::Playlist))
    }

    fn panel_page(&self, data_saver: bool, cx: &App) -> Option<Request> {
        let (key, panel) = self.native.panel.as_ref()?;
        panel.next_cursor.as_ref()?;
        let grid = self.native.grid_for(key.0 as usize)?.read(cx);
        let playlist = self.page.items.get(key.0 as usize)?.kind == Kind::Playlist;
        if grid.open_album() == Some(*key) && ((!data_saver && playlist) || grid.near_panel_end()) {
            return self.more_tracks();
        }
        None
    }

    pub(super) fn sync_grids(
        &mut self,
        library: &Entity<AlbumGrid>,
        window: &mut Window,
        cx: &mut Context<MainWindow>,
    ) {
        let page = &self.page;
        let native = &mut self.native;
        if native.filter.is_none() {
            native.track_rows = super::columns::standalone(page, &self.request, native.origin);
        }
        let metrics = source_metrics(library.read(cx).metrics(), page);
        let make_grid = |range: Range<usize>, cx: &mut Context<MainWindow>| {
            let grid = cx.new(|cx| {
                let mut g = AlbumGrid::new(tiles(page, range.clone()), cx);
                if !range.is_empty() && page.items[range.clone()].iter().all(|item| item.kind == Kind::Artist) {
                    g.use_portraits();
                }
                g.share_library_view(library.read(cx));
                g.set_cursor_enabled(range.start == 0, cx);
                g.set_metrics(metrics, cx);
                g
            });
            cx.subscribe_in(&grid, window, MainWindow::source_grid_event).detach();
            cx.subscribe(&grid, MainWindow::source_like_event).detach();
            grid
        };
        if !page.sections.is_empty() {
            for (i, section) in page.sections.iter().enumerate() {
                if section.layout == Layout::Grid {
                    let end = page.sections.get(i + 1).map_or(page.items.len(), |s| s.start);
                    let range = section.start..end;
                    if let Some((old, grid)) = native.sections.iter_mut().find(|(r, _)| r.start == range.start) {
                        if *old != range {
                            grid.update(cx, |g, cx| g.extend_page(tiles(page, old.end..range.end), cx));
                            *old = range;
                        }
                        continue;
                    }
                    let grid = make_grid(range.clone(), cx);
                    if section.start == 0 {
                        native.grid = Some(grid.clone());
                    }
                    native.sections.push((range, grid));
                }
            }
        } else if page.layout == Layout::Grid && !page.items.is_empty() {
            if let Some(grid) = &native.grid {
                grid.update(cx, |g, cx| g.extend_page(tiles(page, g.len()..page.items.len()), cx));
            } else {
                native.grid = Some(make_grid(0..page.items.len(), cx));
            }
        }
        self.sync_likes(cx);
    }

    fn reveal_playlist_group(&mut self, first: usize, clock: &Clock) {
        if !self.grouped_playlists() || self.waiting_for_playlists() {
            return;
        }
        let fade = || clock.tween(0., 1., Motion { seconds: 0.20, ..Motion::REFLOW });
        if first == 0 {
            self.native.reveal = Some(fade());
        } else if self.page.sections.last().is_some_and(|s| s.start == first) {
            self.native.appended = Some((first, fade()));
        }
    }

    pub(super) fn fade_appended_rows(&mut self, first: usize, clock: &Clock) {
        if self.page.sections.is_empty() && self.page.layout == Layout::Rows && first < self.page.items.len() {
            self.native.appended = Some((first, clock.tween(0., 1., Motion::FADE)));
        }
    }

    pub(super) fn append(&mut self, mut page: Page) {
        let offset = self.page.items.len();
        if let Some(subject) = self.page.subject.as_deref_mut() {
            likes::reconcile_subject(subject, &mut page.items, &[]);
        }
        if let Some(group) = &mut self.native.playlists {
            page.sections.clear();
            if !group.reading_liked && self.page.next_cursor.is_none() {
                group.reading_liked = true;
                self.native.seen.clear();
            }
        }
        if let Some(cursor) = self.page.next_cursor.take() {
            self.native.seen.insert(cursor);
        }
        self.page.next_cursor = page.next_cursor.filter(|c| !self.native.seen.contains(c));
        if self.page.sections.is_empty() {
            page.sections.clear();
        }
        for section in &mut page.sections {
            section.start += offset;
        }
        self.page.sections.extend(page.sections);
        for link in page.links {
            if self.page.links.len() < 8 && !self.page.links.iter().any(|old| old.id == link.id) {
                self.page.links.push(link);
            }
        }
        self.page.action_labels.extend(page.action_labels);
        self.page.items.extend(page.items);
        self.start_playlist_section(offset);
    }
}

impl MainWindow {
    pub(super) fn retry_source(&mut self, cx: &mut Context<Self>) {
        if self.source.offline_retry() {
            self.retry_offline(cx);
            return;
        }
        if self.source.failure == PageFailure::SignIn
            && let Some(source) = self.source.selected.clone()
            && let Some((action, _)) = api::source_login(&source, cx)
        {
            use crate::dispatch::{self, Action, Origin};
            dispatch::post(Action::Command(Command::Plugin { id: source.0, action }), Origin::Window, cx);
            return;
        }
        if let Some((req, action)) = self.source.retry.take() {
            self.fetch_source_request(req, action, cx);
        }
    }

    pub(super) fn accept_source_page(
        &mut self,
        req: Request,
        mut page: Page,
        recent_count: usize,
        action: Option<Command>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let s = &mut self.source;
        if let Some(subject) = page.subject.as_deref_mut() {
            let previous = s.current.as_ref().map_or(&[][..], |loc| &loc.page.items[..]);
            likes::reconcile_subject(subject, &mut page.items, previous);
        }
        if let Some(loc) = &mut s.current {
            if loc.next().as_ref() == Some(&req) {
                let first = loc.page.items.len();
                loc.append(page);
                loc.fade_appended_rows(first, Clock::global(cx));
                loc.reveal_playlist_group(first, Clock::global(cx));
                loc.sync_grids(&self.grid, window, cx);
                if let Some((index, Command::Activate)) = loc.native.after_load.take()
                    && let Some(range) = loc.track_list(index)
                {
                    let choice = s.playback.take();
                    self.resolve_source_list(range, index, choice, cx);
                }
                return;
            }
            if let Request::Detail { id, cursor: Some(cursor) } = &req {
                if loc.more_tracks().as_ref() != Some(&req) {
                    return;
                }
                if !loc.append_panel(id, cursor, page, cx) {
                    if let Some((_, panel)) = &mut loc.native.panel {
                        panel.next_cursor = None;
                    }
                    loc.native.after_load = None;
                    return;
                }
                if let Some((index, cmd)) = loc.native.after_load.take() {
                    let choice = s.playback.take();
                    self.resolve_source_row(index, cmd, choice, cx);
                }
                return;
            }
            if let Request::Detail { id, .. } = &req
                && let Some(grid) = &loc.native.grid
                && let Some((i, item)) = loc
                    .page
                    .items
                    .iter()
                    .enumerate()
                    .filter(|(_, item)| item.id == *id)
                    .min_by_key(|(i, _)| i.abs_diff(loc.cursor))
                && matches!(item.kind, Kind::Album | Kind::Playlist)
                && page.items.iter().all(|t| t.kind == Kind::Track)
                && (!page.items.is_empty()
                    || (item.kind == Kind::Playlist
                        && action.is_none()
                        && s.position.as_ref().is_some_and(|p| p.restoring_panel)
                        && page.form.is_none()
                        && page.next_cursor.is_none()))
            {
                // Restoring an expanded playlist after its last track was
                // removed leaves the cursor on the cover. Enter can still
                // open the empty playlist as a separate page.
                if page.items.is_empty() {
                    return;
                }
                let key = AlbumKey(i as u64);
                // Only opening a different panel replaces the previous section's album.
                if let Some((old, _)) = &loc.native.panel
                    && let Some(previous) = loc.native.grid_for(old.0 as usize)
                    && previous != grid
                {
                    previous.update(cx, |g, cx| g.close(cx));
                }
                loc.native.panel_seen.clear();
                loc.native.after_load = None;
                grid.update(cx, |g, cx| {
                    g.watch_panel_end(page.next_cursor.is_some());
                    g.open(key, details(key, item, &page), cx);
                });
                loc.native.panel = Some((key, page));
                loc.native.reveal_after_layout.set(!loc.page.sections.is_empty());
                loc.sync_likes(cx);
                if let Some(cmd) = action {
                    let choice = s.playback.take();
                    self.resolve_source_row(0, cmd, choice, cx);
                }
                return;
            }
        }
        // A detail page can omit its subject and album IDs. Keep the kind of
        // the item that opened it, including across a refresh of the same page.
        let origin = s.current.as_ref().and_then(|loc| {
            let Request::Detail { id, .. } = &req else { return None };
            if loc.request == req {
                return loc.native.origin;
            }
            loc.page.items.iter().find(|item| item.id == *id).map(|item| item.kind)
        });
        // A playlist reached from a row can return only tracks. Keep its header
        // and actions available even when the provider omits the heading.
        if page.heading.is_none()
            && matches!(origin, Some(Kind::Album | Kind::Playlist))
            && let Request::Detail { id, .. } = &req
            && let Some(loc) = &s.current
            && s.offline.can_pin()
        {
            page.heading = if loc.request == req {
                loc.page.heading.clone()
            } else {
                loc.page.items.iter().find(|row| row.id == *id).map(|row| honeyamp_plugins::source::Heading {
                    title: row.title.clone(),
                    subtitle: row.subtitle.clone(),
                    artwork: row.artwork.clone(),
                })
            };
        }
        // A provider can link to a paged list without repeating the artist heading.
        let artist = s.current.as_ref().and_then(|loc| {
            let Request::Detail { id, .. } = &req else { return None };
            if loc.request == req {
                return loc.native.artist.clone();
            }
            let subject = loc.page.subject.as_deref().filter(|s| s.kind == Kind::Artist)?;
            let link = loc.page.links.iter().find(|link| link.id == *id)?;
            Some(subject_context(subject, Some(&link.title)))
        });
        // A refresh or a restored tab is already visible. Only animate a new destination once.
        let entering = !s.reloading && s.current.as_ref().is_none_or(|old| old.request != req);
        let reveal = if entering { components::entrance(&page, &req, Clock::global(cx)) } else { None };
        let recent = if recent_count > 0 {
            let old = s.current.as_ref().filter(|loc| loc.request == req);
            let previous = old.map_or(&[][..], Location::recent_tracks);
            stream_likes::RecentReveal::between(previous, &page.items[1..=recent_count])
        } else {
            None
        };
        s.leave_page(&req);
        let mut native =
            View { revision: s.generation, artist, origin, reveal, recent_count, recent, ..Default::default() };
        if let Some(form) = &page.form {
            native.form = Some(Box::new(super::form::inputs(form, window, cx)));
        }
        let mut loc = Location { request: req, page, cursor: 0, native };
        if let Some(descriptor) = &s.descriptor {
            loc.group_playlists(descriptor);
        }
        if entering {
            loc.reveal_playlist_group(0, Clock::global(cx));
        }
        loc.sync_grids(&self.grid, window, cx);
        if let Some(index) = loc.subject_row() {
            loc.land_on_release(index, cx);
        } else if loc.scrolling_intro() {
            loc.native.reveal_after_layout.set(true);
        }
        s.current = Some(loc);
    }

    pub(super) fn prepare_source(&mut self, cx: &mut Context<Self>) {
        let s = &mut self.source;
        if s.in_flight.is_none() && !s.resolving() {
            s.show_loading(None, false, cx);
        }
        let Some(loc) = &s.current else { return };
        let count = loc.page.items.len();
        let metrics = source_metrics(self.grid.read(cx).metrics(), &loc.page);
        let playback = s.playback_options(cx);
        let playable = loc
            .native
            .panel
            .as_ref()
            .is_some_and(|(_, page)| page.items.iter().any(|row| playback.supports(row, &Command::PlayAlbum)));
        let active = crate::api::external::provider(cx)
            .filter(|(id, _)| Some(*id) == s.selected.as_ref())
            .and_then(|_| crate::api::external::snapshot(cx));
        let playing = active.and_then(|state| {
            let id = state.album_id.as_ref()?;
            loc.page.items.iter().position(|item| item.id == *id).map(|i| AlbumKey(i as u64))
        });
        let panel_track = loc.native.panel.as_ref().map(|(key, panel)| {
            (*key, active.and_then(|state| panel.items.iter().position(|row| Some(&row.id) == state.id.as_ref())))
        });
        for grid in loc.native.grid.iter().chain(loc.native.sections.iter().map(|(_, grid)| grid)) {
            grid.update(cx, |g, cx| {
                g.set_loading(&s.loading, cx);
                g.set_album_actions(playable, playable && !playback.external, cx);
                if playback.external {
                    g.set_playing(playing, None, cx);
                    if let Some((key, index)) = panel_track {
                        g.set_playing_track(key, index, cx);
                    }
                }
            });
            if loc.native.sections.is_empty() && grid.read(cx).metrics() != metrics {
                grid.update(cx, |g, cx| g.set_metrics(metrics, cx));
            }
        }
        let range = if !loc.native.sections.is_empty() {
            Some(0..count)
        } else {
            loc.native
                .grid
                .as_ref()
                .map(|_| loc.native.visible.start.saturating_sub(4).min(count)..(loc.native.visible.end + 4).min(count))
        };
        let tracks: Vec<_> = loc
            .native
            .nearby_tracks
            .iter()
            .filter_map(|&key| {
                let (panel, page) = loc.native.panel.as_ref()?;
                let index = key.0 as u32 as usize;
                if key != track_key(*panel, index) {
                    return None;
                }
                Some((key, page.items.get(index)?.artwork.as_ref()?))
            })
            .collect();
        if super::offline::local(&loc.request) {
            s.artwork.suspend();
            s.offline.load_images(s.selected.as_ref(), loc, cx);
            return;
        }
        s.artwork.update(s.selected.as_ref(), loc, range.clone(), &tracks, cx);
        if let Some(grid) = &loc.native.grid {
            for (key, url) in tracks {
                if !grid.read(cx).has_cover(key)
                    && let Some(picture) = s.artwork.cover(url)
                {
                    grid.update(cx, |g, cx| g.set_cover(key, picture.image.clone(), cx));
                }
            }
        }
        if let Some(range) = range {
            for i in range {
                let Some(grid) = loc.native.grid_for(i) else { continue };
                let key = AlbumKey(i as u64);
                let Some(picture) = loc.page.items[i].artwork.as_ref().and_then(|u| s.artwork.cover(u)) else {
                    continue;
                };
                let missing = !grid.read(cx).has_cover(key);
                let colors = picture.colors.filter(|&colors| grid.read(cx).tile_colors(key) != Some(colors));
                if missing || colors.is_some() {
                    grid.update(cx, |g, cx| {
                        if let Some(colors) = colors {
                            g.set_colors(key, colors, cx);
                        }
                        if missing {
                            if picture.fade.done(Clock::global(cx).now()) {
                                g.set_cached_cover(key, picture.image.clone(), cx);
                            } else {
                                g.set_cover(key, picture.image.clone(), cx);
                            }
                        }
                    });
                }
            }
        }
        let near_end = if !loc.native.sections.is_empty() || loc.page.components.is_some() {
            loc.cursor + 5 >= count
                || (loc.native.scroll.bounds().size.height > px(0.)
                    && loc.native.scroll.max_offset().y + loc.native.scroll.offset().y < px(160.))
        } else if loc.native.grid.is_some() {
            loc.native.visible.end + 4 >= count
        } else {
            let bottom = f32::from(loc.native.scroll.bounds().size.height) - f32::from(loc.native.scroll.offset().y);
            loc.row(loc.cursor) + 5 >= loc.rows() || bottom >= loc.rows().saturating_sub(5) as f32 * artwork::ROW_HEIGHT
        };
        let data_saver = app::state(cx).config.network.data_saver;
        let more_shelves = !data_saver
            && !loc.page.sections.is_empty()
            && loc.page.sections.len() < 8
            && matches!(&loc.request, Request::Browse {tab,..} if s.descriptor.as_ref().and_then(|d| d.roles.get("home")) == Some(tab));
        if s.in_flight.is_none()
            && !s.resolving()
            && s.retry.is_none()
            && let Some(next) = loc.panel_page(data_saver, cx).or_else(|| {
                (near_end || more_shelves || s.position.is_some() || loc.eager_rows(data_saver))
                    .then(|| loc.next())
                    .flatten()
            })
        {
            let generation = s.generation;
            let owner = cx.weak_entity();
            cx.defer(move |cx| {
                let _ = owner.update(cx, |this, cx| {
                    let s = &this.source;
                    if s.active
                        && s.generation == generation
                        && app::state(cx).config.network.data_saver == data_saver
                        && s.in_flight.is_none()
                        && !s.resolving()
                        && s.retry.is_none()
                        && s.current.as_ref().is_some_and(|l| {
                            l.next().as_ref() == Some(&next) || l.panel_page(data_saver, cx).as_ref() == Some(&next)
                        })
                    {
                        this.fetch_source(next, cx);
                    }
                });
            });
        }
    }

    fn source_grid_event(
        &mut self,
        grid: &Entity<AlbumGrid>,
        event: &GridEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.schedule_save(cx);
        let Some(loc) = self.source.current.as_mut().filter(|_| self.source.active) else { return };
        // Validate the sending panel before a late click can switch sections.
        if let GridEvent::TrackActivated { album, track }
        | GridEvent::TrackPlayNext { album, track }
        | GridEvent::TrackEnqueue { album, track }
        | GridEvent::ContextMenu { target: GridMenuTarget::Track { album, track }, .. } = event
            && (loc.native.grid_for(album.0 as usize) != Some(grid)
                || !loc.native.owns_track(grid.read(cx).open_album(), *album, *track))
        {
            return;
        }
        if loc.native.grid.as_ref() != Some(grid) {
            let Some((range, _)) = loc.native.sections.iter().find(|(_, g)| g == grid) else { return };
            if matches!(event, GridEvent::RangeChanged { .. } | GridEvent::Closed(_)) {
                return;
            }
            loc.cursor = range.start + grid.read(cx).selected();
            loc.native.set_section(loc.cursor, cx);
        }
        match event {
            GridEvent::Selected(key) => {
                loc.cursor = key.0 as usize;
                loc.focus_navigation(None, cx);
                self.center.update(cx, |_, cx| cx.notify());
            }
            GridEvent::RangeChanged { visible, nearby, .. } => {
                loc.native.nearby_tracks = nearby.iter().copied().filter(|key| key.0 >> 63 == 1).collect();
                if loc.native.sections.is_empty() {
                    loc.native.visible = visible.clone();
                }
                grid.update(cx, |g, cx| g.trim_covers(nearby, None, cx));
                self.center.update(cx, |_, cx| cx.notify());
            }
            GridEvent::OpenRequested(key) => self.source_pick(key.0 as usize, window, cx),
            GridEvent::Closed(key) => {
                if loc.native.panel.as_ref().is_some_and(|(k, _)| k == key) {
                    loc.native.panel = None;
                    loc.native.after_load = None;
                    self.center.update(cx, |_, cx| cx.notify());
                }
            }
            GridEvent::TrackActivated { track, .. } => self.play_source_row(*track, Command::Activate, cx),
            GridEvent::TrackPlayNext { track, .. } => self.play_source_row(*track, Command::PlayNext, cx),
            GridEvent::TrackEnqueue { track, .. } => self.play_source_row(*track, Command::QueueAdd, cx),
            GridEvent::Play(key) | GridEvent::PlayNext(key) | GridEvent::Enqueue(key) => {
                loc.cursor = key.0 as usize;
                let cmd = match event {
                    GridEvent::PlayNext(_) => Command::PlayNext,
                    GridEvent::Enqueue(_) => Command::QueueAdd,
                    _ => Command::PlayAlbum,
                };
                if matches!(event, GridEvent::Play(_))
                    && loc.page.items.get(loc.cursor).is_some_and(|i| i.kind == Kind::Station)
                {
                    self.source_pick(key.0 as usize, window, cx);
                } else {
                    self.source_album_action(cmd, cx);
                }
            }
            GridEvent::LinkActivated { album, .. } => {
                if let Some(id) = loc.page.items.get(album.0 as usize).and_then(|item| item.artist_id.clone()) {
                    self.fetch_source(Request::Detail { id, cursor: None }, cx);
                }
            }
            GridEvent::ContextMenu { target, position } => {
                let key = match target {
                    GridMenuTarget::Tile(k) | GridMenuTarget::Album(k) | GridMenuTarget::AlbumStrip(k) => {
                        let Some(index) = grid.read(cx).index_of(*k) else { return };
                        grid.update(cx, |g, cx| g.focus_tile(index, cx));
                        k
                    }
                    GridMenuTarget::Track { album, track } => {
                        grid.update(cx, |g, cx| g.put_track_cursor(*track, cx));
                        album
                    }
                };
                self.source_menu(key.0 as usize, *position, window, cx);
            }
            _ => {}
        }
    }

    fn source_album_action(&mut self, cmd: Command, cx: &mut Context<Self>) {
        let Some(loc) = &self.source.current else { return };
        let Some(item) = loc.page.items.get(loc.cursor) else { return };
        if !matches!(item.kind, Kind::Album | Kind::Playlist) || !self.source.playback_options(cx).supports(item, &cmd)
        {
            return;
        }
        if loc.native.panel.as_ref().is_some_and(|(key, _)| key.0 as usize == loc.cursor) {
            self.resolve_source_row(0, cmd, None, cx);
        } else if cmd == Command::PlayAlbum {
            let Some(source) = self.source.selected.clone() else { return };
            let item = item.clone();
            self.source.cancel_requests();
            api::play_service_hit(source, item, None, cx);
        } else {
            self.fetch_source_at(Request::Detail { id: item.id.clone(), cursor: None }, Some(cmd), cx);
        }
    }

    pub(super) fn play_source_list(&mut self, range: Range<usize>, index: usize, cx: &mut Context<Self>) {
        self.resolve_source_list(range, index, None, cx);
    }

    pub(super) fn resolve_source_list(
        &mut self,
        range: Range<usize>,
        index: usize,
        choice: Option<api::PlaybackChoice>,
        cx: &mut Context<Self>,
    ) {
        let playback = self.source.playback_options(cx);
        let Some(loc) = &mut self.source.current else { return };
        if !loc.page.items.get(index).is_some_and(|row| playback.supports(row, &Command::Activate)) {
            return;
        }
        let list = loc.queue_list(self.source.listened.session, index);
        if !playback.external
            && let (Some(list), Some(source)) = (&list, &self.source.selected)
            && let Some(entry) =
                super::collection::queued_entry(source, list, &loc.page.items[range.clone()], index - range.start, cx)
        {
            self.source.cancel_requests();
            api::jump_playlist(entry, cx);
            return;
        }
        if !playback.external
            && loc.page.sections.is_empty()
            && loc.page.queue_ids.is_empty()
            && let Some(next) = loc.next()
        {
            loc.native.after_load = Some((index, Command::Activate));
            self.source.playback = Some(choice.unwrap_or_else(|| api::PlaybackChoice::begin(None, cx)));
            self.fetch_source_request(next, Some(Command::Activate), cx);
            return;
        }
        let (rows, start) = loc.queue_rows(range, index);
        let context = self.source.list_context(index);
        self.resolve_source_tracks(rows, start, Command::Activate, (None, choice), (context, list), cx);
        self.source.show_loading(Some((AlbumKey(index as u64), None)), false, cx);
    }

    pub(super) fn play_source_row(&mut self, index: usize, cmd: Command, cx: &mut Context<Self>) {
        let Some((_, page)) = self.source.current.as_ref().and_then(|l| l.native.panel.as_ref()) else { return };
        let Some(item) = page.items.get(index) else { return };
        if !self.source.playback_options(cx).supports(item, &cmd) {
            return;
        }
        if cmd == Command::Activate {
            self.resolve_source_row(index, cmd, None, cx);
        } else {
            self.fetch_source_at(Request::Resolve { id: item.id.clone() }, Some(cmd), cx);
        }
    }

    fn resolve_source_row(
        &mut self,
        index: usize,
        cmd: Command,
        choice: Option<api::PlaybackChoice>,
        cx: &mut Context<Self>,
    ) {
        let Some((key, page)) = self.source.current.as_ref().and_then(|l| l.native.panel.as_ref()) else { return };
        let playback = self.source.playback_options(cx);
        // Only Activate identifies a specific row. Album commands start at the
        // first playable track, even when the first row is unavailable.
        if cmd == Command::Activate && !page.items.get(index).is_some_and(|item| playback.supports(item, &cmd)) {
            return;
        }
        let placement = match cmd {
            Command::QueueAdd => Some(Placement::End),
            Command::PlayNext => Some(Placement::Next),
            _ => None,
        };
        let list = self.source.current.as_ref().and_then(|loc| {
            let item = loc.page.items.get(key.0 as usize)?;
            let session = self.source.listened.session?;
            Some(if page.next_cursor.is_none() {
                super::collection::playlist_list(&item.id, session, &page.items)
            } else {
                super::collection::detail_list(&item.id, session)
            })
        });
        if cmd == Command::Activate
            && !playback.external
            && let (Some(list), Some(source)) = (&list, &self.source.selected)
            && let Some(entry) = super::collection::queued_entry(source, list, &page.items, index, cx)
        {
            self.source.cancel_requests();
            api::jump_playlist(entry, cx);
            return;
        }
        if let Some(next) = self.source.current.as_ref().and_then(Location::more_tracks) {
            self.source.playback = Some(choice.unwrap_or_else(|| api::PlaybackChoice::begin(placement, cx)));
            if let Some(loc) = &mut self.source.current {
                loc.native.after_load = Some((index, cmd));
            }
            self.fetch_source_request(next, None, cx);
            return;
        }
        let (rows, start) = playable_rows(&page.items, index);
        let target = (*key, Some(index));
        let context = self.source.current.as_ref().and_then(|loc| {
            let item = loc.page.items.get(key.0 as usize)?;
            (item.kind == Kind::Playlist).then(|| subject_context(item, None))
        });
        self.resolve_source_tracks(rows, start, cmd, (placement, choice), (context, list), cx);
        self.source.show_loading(Some(target), false, cx);
    }

    pub(super) fn play_source_tracks(
        &mut self,
        rows: Vec<(Item, usize)>,
        start: usize,
        cmd: Command,
        placement: Option<Placement>,
        origin: (Option<Launch>, Option<QueueList>),
        cx: &mut Context<Self>,
    ) {
        self.resolve_source_tracks(rows, start, cmd, (placement, None), origin, cx);
    }

    fn resolve_source_tracks(
        &mut self,
        rows: Vec<(Item, usize)>,
        start: usize,
        cmd: Command,
        (placement, choice): (Option<Placement>, Option<api::PlaybackChoice>),
        (context, list): (Option<Launch>, Option<QueueList>),
        cx: &mut Context<Self>,
    ) {
        use honeyamp_core::store::PlaylistTrack;
        let Some(id) = self.source.selected.clone() else { return };
        let playback = self.source.playback_options(cx);
        let Some((item, _)) = rows.get(start).filter(|(row, _)| playback.supports(row, &cmd)) else { return };
        if playback.external {
            if placement.is_some() {
                if rows.len() == 1 {
                    api::external_item(&id, item, placement, cx);
                }
                self.source.show_loading(None, false, cx);
                return;
            }
            let item = item.clone();
            let header = self.source.current.as_ref().and_then(|loc| {
                let (key, _) = loc.native.panel.as_ref()?;
                let parent = loc.page.items.get(key.0 as usize)?;
                if parent.kind != Kind::Playlist || context.as_ref()?.name != parent.title {
                    return None;
                }
                Some(self.source.artwork.cover(parent.artwork.as_ref()?)?.image.clone())
            });
            let selection = api::external::Selection {
                header,
                source: id.clone(),
                rows: rows.into_iter().map(|(row, _)| row).collect(),
                index: start,
                context,
                collection: list.and_then(|l| l.collection),
            };
            api::external_selection(&id, item.kind, &item.id, item.event_context.as_deref(), None, Some(selection), cx);
            self.source.show_loading(None, false, cx);
            return;
        }
        let (mut rows, occurrences): (Vec<_>, Vec<_>) = rows.into_iter().unzip();
        let list = list.filter(|_| placement.is_none()).map(Arc::new);
        let Some(session) = api::active_session(&id, cx) else { return };
        let remaining = self
            .source
            .current
            .as_ref()
            .filter(|loc| {
                placement.is_none()
                    && matches!(cmd, Command::Activate)
                    && loc.page.liked_collection
                    && loc.page.sections.is_empty()
                    && loc.page.items.get(loc.cursor).map(|row| &row.id) == rows.get(start).map(|row| &row.id)
            })
            .map(|loc| super::collection::remaining(&loc.page.queue_ids, &rows));
        let tracks = rows
            .iter_mut()
            .map(|row| match row.queue_metadata.take() {
                Some(metadata) => PlaylistTrack::Stream(
                    Remote::from_metadata(id.0.clone(), id.1, row.id.clone(), *metadata).in_session(session).into(),
                ),
                None => PlaylistTrack::Provider { provider: id.0.clone(), id: row.id.clone() },
            })
            .collect();

        self.source.cancel_requests();
        let generation = self.source.generation;
        self.source.playback = Some(choice.unwrap_or_else(|| api::PlaybackChoice::begin(placement, cx)));
        self.source.resolving = true;
        self.center.update(cx, |_, cx| cx.notify());
        let worker = self.source.playback.clone();
        let resolve = api::playlist_resolver(cx, crate::dispatch::Origin::Window, move || {
            worker.as_ref().is_some_and(api::PlaybackChoice::superseded)
        });
        let session = list.as_ref().map(|list| (id.clone(), list.session));
        cx.spawn(async move |this, cx| {
            let resolved = cx
                .background_spawn(async move {
                    resolve(tracks)
                        .filter(|_| session.is_none_or(|(source, epoch)| api::source_session(&source) == Some(epoch)))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.source.generation != generation {
                    return;
                }
                let choice = this.source.finish_resolution();
                if api::active_library(cx).as_ref() != Some(&id) {
                    return;
                }
                this.reload_changed_tab(cx);
                this.center.update(cx, |_, cx| cx.notify());
                if choice.as_ref().is_some_and(api::PlaybackChoice::superseded) {
                    return;
                }
                let Some((mut tracks, grants)) = resolved else {
                    this.notify_error(tr("playlist-missing").to_owned(), cx);
                    return;
                };
                if !grants.valid(cx) {
                    return;
                }
                let context = context.map(std::sync::Arc::new);
                for ((track, mut row), occurrence) in tracks.iter_mut().zip(rows).zip(occurrences) {
                    if let PlaylistTrack::Stream(remote) = track {
                        let remote = std::sync::Arc::make_mut(remote);
                        remote.event_context = row.event_context.take();
                        remote.queue_context.clone_from(&context);
                        remote.queue_origin = list.as_ref().map(|list| (list.clone(), occurrence));
                        remote.collection = list.as_ref().and_then(|list| list.collection);
                        super::apply_row(remote, row);
                    }
                }
                let Some(choice) = choice else { return };
                choice.accepted();
                let request = match (context, list, remaining) {
                    (Some(context), Some(list), Some(ids)) if !ids.is_empty() => {
                        let collection = Arc::new(QueueCollection { source: id, list, context });
                        super::collection::schedule(collection.clone(), ids, cx);
                        PlayerRequest::PlayCollection { collection, tracks, start }
                    }
                    (context, _, _) => {
                        let name = context.map(|c| c.name.clone());
                        PlayerRequest::SourceTracks(id.0, name, tracks, start, placement)
                    }
                };
                player::with(cx, |p, _| p.source_request(request));
                if let Some(place) = placement {
                    this.show_feedback(super::super::feedback::queued(place, None), cx);
                }
            });
        })
        .detach();
    }

    pub(super) fn native_command(&mut self, cmd: &Command, window: &mut Window, cx: &mut Context<Self>) -> bool {
        // A playlist grows in place. Holding down at a page boundary must not
        // move to the next grid row or leave the section.
        if matches!(cmd, Command::Move(Direction::Down))
            && let Some(loc) = &self.source.current
            && let Some(grid) = &loc.native.grid
            && grid.read(cx).in_tracks()
            && let Some(key) = grid.read(cx).open_album()
            && loc.page.items.get(key.0 as usize).is_some_and(|item| item.kind == Kind::Playlist)
        {
            grid.update(cx, |g, cx| g.move_track(1, cx));
            if !loc.page.sections.is_empty() {
                loc.reveal_selection(cx);
                self.center.update(cx, |_, cx| cx.notify());
            }
            return true;
        }
        if let Some(loc) = &mut self.source.current
            && !loc.page.sections.is_empty()
        {
            if matches!(cmd, Command::Back | Command::Close)
                && let Some((key, _)) = &loc.native.panel
                && let Some(panel_grid) = loc.native.grid_for(key.0 as usize)
                && loc.native.grid.as_ref() != Some(panel_grid)
            {
                panel_grid.update(cx, |g, cx| g.close(cx));
                loc.native.panel = None;
                loc.native.reveal_after_layout.set(true);
                self.center.update(cx, |_, cx| cx.notify());
                return true;
            }
            let index = loc.scroll_index();
            if !matches!(cmd, Command::Move(Direction::Up | Direction::Down)) {
                loc.native.column = None;
            }
            if matches!(cmd, Command::RevealCursor) {
                loc.reveal_selection(cx);
                self.center.update(cx, |_, cx| cx.notify());
                if let Some(grid) = &loc.native.grid {
                    grid.update(cx, |g, cx| g.reveal_cursor(cx));
                }
                return true;
            }
            if let Some(grid) = loc.native.grid.clone()
                && let Command::Move(d) = cmd
            {
                let g = grid.read(cx);
                let column = g.selected() % g.columns();
                if grid.update(cx, |g, cx| g.step(super::super::grid_step(*d), cx)) {
                    loc.native.column = None;
                    loc.reveal_selection(cx);
                    self.center.update(cx, |_, cx| cx.notify());
                    return true;
                }
                loc.native.column.get_or_insert(column);
            }
            let at_top = loc.native.grid.is_some() || loc.page.sections[index].start == loc.cursor;
            let at_end = loc.native.grid.is_some()
                || loc.page.sections.get(index + 1).is_some_and(|s| s.start == loc.cursor + 1);
            let next = match cmd {
                Command::Page(direction) | Command::HalfPage(direction)
                    if !loc.native.grid.as_ref().is_some_and(|g| g.read(cx).in_tracks()) =>
                {
                    loc.adjacent_section(*direction)
                }
                Command::Top if !loc.native.grid.as_ref().is_some_and(|g| g.read(cx).in_tracks()) => Some(0),
                Command::Bottom if !loc.native.grid.as_ref().is_some_and(|g| g.read(cx).in_tracks()) => {
                    loc.page.items.len().checked_sub(1)
                }
                Command::Move(Direction::Up) if at_top && index > 0 => Some(loc.page.sections[index].start - 1),
                Command::Move(Direction::Down) if at_end => loc.page.sections.get(index + 1).map(|s| s.start),
                _ => None,
            };
            if let Some(mut i) = next {
                if let Command::Move(direction) = cmd
                    && let Some((range, grid)) = loc.native.sections.iter().find(|(r, _)| r.contains(&i))
                {
                    i = range.start
                        + entry_tile(
                            range.len(),
                            grid.read(cx).columns(),
                            loc.native.column.unwrap_or(0),
                            *direction == Direction::Up,
                        );
                }
                loc.select_item(i, cx);
                if matches!(cmd, Command::Move(Direction::Up))
                    && let Some(grid) = &loc.native.grid
                {
                    grid.update(cx, |g, cx| g.enter_section_from_below(cx));
                }
                loc.reveal_selection(cx);
                self.center.update(cx, |_, cx| cx.notify());
                return true;
            }
        }
        let Some(loc) = self.source.current.as_ref() else { return false };
        let Some(grid) = loc.native.grid.clone() else { return false };
        if matches!(cmd, Command::Open)
            && let Some(item) = loc.focused_item(cx).filter(|item| item.open && item.kind == Kind::Track)
        {
            self.fetch_source(Request::Detail { id: item.id.clone(), cursor: None }, cx);
            return true;
        }
        let row = grid.read(cx).track_cursor().filter(|_| grid.read(cx).in_tracks());
        match cmd {
            Command::Move(d) => {
                grid.update(cx, |g, cx| g.step(super::super::grid_step(*d), cx));
            }
            Command::Open | Command::Activate => grid.update(cx, |g, cx| g.activate(cx)),
            Command::Back | Command::Close => {
                if !grid.update(cx, |g, cx| g.close_innermost(cx)) {
                    self.source_back(window, cx);
                    return true;
                }
            }
            Command::PlayAlbum | Command::PlayNext | Command::QueueAdd => {
                match loc.grid_playback(cmd, row) {
                    // Track tiles use the same commands and list context as track rows.
                    GridPlayback::PageTrack => return false,
                    GridPlayback::PanelTrack(album, i) => {
                        if loc.native.owns_track(grid.read(cx).open_album(), album, i) {
                            self.play_source_row(i, cmd.clone(), cx)
                        }
                    }
                    GridPlayback::Album => self.source_album_action(cmd.clone(), cx),
                }
            }
            Command::Top | Command::Bottom | Command::Page(_) | Command::HalfPage(_) if row.is_some() => {
                grid.update(cx, |g, cx| {
                    let n = g.half_track_page();
                    g.move_track(
                        match cmd {
                            Command::Top => isize::MIN,
                            Command::Bottom => isize::MAX,
                            Command::Page(Vertical::Up) => -2 * n,
                            Command::Page(_) => 2 * n,
                            Command::HalfPage(Vertical::Up) => -n,
                            _ => n,
                        },
                        cx,
                    );
                })
            }
            Command::Top | Command::Bottom | Command::Page(_) | Command::HalfPage(_) => {
                use honeyamp_ui::album_grid as ag;
                let action: &dyn gpui::Action = match cmd {
                    Command::Top => &ag::JumpToStart,
                    Command::Bottom => &ag::JumpToEnd,
                    Command::Page(Vertical::Up) => &ag::PageUp,
                    Command::Page(_) => &ag::PageDown,
                    Command::HalfPage(Vertical::Up) => &ag::HalfPageUp,
                    _ => &ag::HalfPageDown,
                };
                grid.read(cx).focus_handle(cx).dispatch_action(action, window, cx);
            }
            Command::RevealCursor => grid.update(cx, |g, cx| g.reveal_cursor(cx)),
            Command::ContextMenu => {
                if let Some(p) = grid.read(cx).menu_anchor()
                    && let Some(key) = grid.read(cx).selected_key()
                {
                    self.source_menu(key.0 as usize, p, window, cx);
                }
            }
            _ => return false,
        }
        if let Some(loc) = self.source.current.as_ref()
            && !loc.page.sections.is_empty()
            && matches!(
                cmd,
                Command::Top
                    | Command::Bottom
                    | Command::Page(_)
                    | Command::HalfPage(_)
                    | Command::Back
                    | Command::Close
            )
        {
            loc.reveal_selection(cx);
            // Fold the page and the panel together. A spring would lag behind
            // the collapsing rows and briefly expose the following section.
            if matches!(cmd, Command::Back | Command::Close)
                && let Some((motion, y)) = loc.native.glide.get()
            {
                let fold = Clock::global(cx).tween(-f32::from(y), motion.target(), Motion::PANEL);
                loc.native.glide.set(Some((ScrollMotion::Tween(fold), y)));
            }
            self.center.update(cx, |_, cx| cx.notify());
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::{AlbumKey, Location, Reply, Request, View, tiles};
    use serde_json::json;

    #[test]
    fn track_tiles_accept_the_same_commands_in_grids_and_later_sections() {
        use super::{GridPlayback, api::ServicePlayback};
        use honeyamp_core::{
            keymap::{Context, KeyMatch, Keymap},
            keys::{Key, KeyStroke},
        };
        let keys = Keymap::default();
        let local = ServicePlayback { resolver: true, ..Default::default() };
        let external = ServicePlayback { external: true, ..Default::default() };
        let other = ServicePlayback { other_device: true, ..local };
        for sections in [
            json!([]),
            json!([
                {"title":"Albums","layout":"grid","start":0},
                {"title":"Tracks","layout":"grid","start":1}
            ]),
        ] {
            let request = Request::Browse { tab: "picks".into(), cursor: None };
            let Reply::Page(page) = request
                .reply(json!({
                    "layout":"grid", "sections":sections,
                    "items":[{"kind":"album","id":"release","title":"Album","open":true},
                             {"kind":"track","id":"song","title":"Song","play":true},
                             {"kind":"track","id":"missing","title":"Unavailable","open":true}]
                }))
                .unwrap()
            else {
                unreachable!()
            };
            let mut loc = Location { request, page: *page, cursor: 0, native: View::default() };
            for key in ['p', 'i', 'a'] {
                let stroke = KeyStroke::plain(Key::Char(key));
                let KeyMatch::Command(cmd) = keys.lookup(Context::Grid, &[stroke]) else { panic!() };
                loc.cursor = 1;
                assert_eq!(loc.grid_playback(cmd, None), GridPlayback::PageTrack);
                let track = loc.page_track().unwrap();
                assert_eq!(track.id, "song");
                assert!(local.supports(track, cmd), "{key}");
                assert_eq!(external.supports(track, cmd), matches!(key, 'p' | 'a'));
                assert!(!other.supports(track, cmd));
                assert!(!ServicePlayback::default().supports(track, cmd));
                loc.cursor = 0;
                assert_eq!(loc.grid_playback(cmd, None), GridPlayback::Album);
                let panel = loc.grid_playback(cmd, Some((AlbumKey(0), 2)));
                assert_eq!(
                    panel,
                    if key == 'p' { GridPlayback::Album } else { GridPlayback::PanelTrack(AlbumKey(0), 2) }
                );
            }
            loc.cursor = 2;
            assert!(loc.page_track().is_none());
        }
    }

    #[test]
    fn reopening_history_does_not_add_a_back_step_unless_leaving_a_filter() {
        let mut browser = super::super::tests::browser();
        let request = Request::Detail { id: super::super::history::ALL.into(), cursor: None };
        let location = || Location {
            request: request.clone(),
            page: serde_json::from_value(json!({"items":[]})).unwrap(),
            cursor: 0,
            native: View::default(),
        };
        browser.current = Some(location());
        browser.leave_page(&request);
        assert!(browser.history.is_empty());
        let mut filtered = location();
        filtered.native.filter = Some(Default::default());
        browser.current = Some(filtered);
        browser.leave_page(&request);
        assert_eq!(browser.history.len(), 1);
        browser.current = Some(location());
        browser.leave_page(&Request::Detail { id: "album".into(), cursor: None });
        assert_eq!(browser.history.len(), 2);
    }

    #[test]
    fn a_track_action_belongs_to_the_open_panel_even_in_later_sections() {
        let mut view = View::default();
        let album = AlbumKey(42);
        let old = AlbumKey(3);
        let page = serde_json::from_value(json!({
            "items":[{"kind":"track","id":"one","title":"Song","play":true}]
        }))
        .unwrap();
        view.panel = Some((album, page));
        assert!(view.owns_track(Some(album), album, 0));
        assert!(!view.owns_track(Some(old), old, 0));
        assert!(!view.owns_track(Some(album), old, 0));
        assert!(!view.owns_track(None, album, 0));
        assert!(!view.owns_track(Some(album), album, 1));
    }

    #[test]
    fn playlist_pages_number_occurrences_across_releases() {
        let rows: Vec<super::Item> = serde_json::from_value(json!([
            {"kind":"track","id":"one","title":"Song","number":4,"disc":2},
            {"kind":"track","id":"two","title":"Song","number":1}
        ]))
        .unwrap();
        let page = super::panel_tracks(&rows, 10, true);
        assert_eq!(page[0].number.as_ref(), "11");
        assert_eq!(page[1].number.as_ref(), "12");
        assert_eq!(page[0].disc, 1);
        let album = super::panel_tracks(&rows, 0, false);
        assert_eq!(album[0].number.as_ref(), "4");
        assert_eq!(album[0].disc, 2);
    }

    #[test]
    fn panel_keeps_explicit_rating_separate_from_the_title() {
        let request = Request::Detail { id: "album".into(), cursor: None };
        let Reply::Page(page) = request
            .reply(json!({
                "heading":{"title":"Album"},
                "subject":{"kind":"album","id":"album","title":"Album","open":true},
                "items":[{"kind":"track","id":"one","title":"Song","play":true,"explicit":true},
                         {"kind":"track","id":"two","title":"Song","play":true}]
            }))
            .unwrap()
        else {
            unreachable!()
        };
        let panel = super::details(AlbumKey(1), page.subject.as_ref().unwrap(), &page);
        assert!(panel.tracks[0].explicit);
        assert!(!panel.tracks[1].explicit);
        assert_eq!(panel.tracks[0].title.as_ref(), "Song");
        assert_eq!(panel.tracks[0].title, panel.tracks[1].title);
    }

    #[test]
    fn track_detail_starts_in_the_linked_release_and_excludes_similar_tracks() {
        let request = Request::Detail { id: "song".into(), cursor: None };
        let Reply::Page(page) = request
            .reply(json!({
                "heading":{"title":"Song","subtitle":"Sky"},
                "subject":{"kind":"track","id":"song","title":"Song","artist_id":"sky","album_id":"deluxe","play":true},
                "links":[{"id":"deluxe","title":"Deluxe"}],
                "sections":[{"title":"Deluxe","start":0,"layout":"rows"},
                            {"title":"Similar","start":2,"layout":"rows"}],
                "items":[{"kind":"track","id":"intro","title":"Intro","album_id":"deluxe","play":true},
                         {"kind":"track","id":"song","title":"Song","album_id":"deluxe","play":true},
                         {"kind":"track","id":"song","title":"Song","album_id":"standard","play":true}]
            }))
            .unwrap()
        else {
            unreachable!()
        };
        let loc = Location { request, page: *page, cursor: 0, native: View::default() };
        let index = loc.subject_row().unwrap();
        assert_eq!(index, 1);
        assert_eq!(loc.track_list(index), Some(0..2));
        let browser = super::Browser { current: Some(loc), ..Default::default() };
        assert!(browser.list_context(index).is_none());
        assert!(browser.list_context(2).is_some());
    }

    #[test]
    fn playlist_groups_wait_for_visible_items_or_the_last_empty_page() {
        let mut b = super::super::tests::browser();
        let descriptor = b.descriptor.as_mut().unwrap();
        descriptor.roles.insert("playlists".into(), "mine".into());
        descriptor.saved_playlists_link = Some("bookmarks".into());
        descriptor.tabs.push(honeyamp_plugins::source::Tab { id: "mine".into(), title: "Mine".into() });
        let page = |id: Option<&str>, cursor: Option<&str>| {
            let items = id.map(|id| json!({"kind":"playlist","id":id,"title":"Mix","open":true}));
            serde_json::from_value(json!({
                "items":items.into_iter().collect::<Vec<_>>(), "layout":"grid", "next_cursor":cursor,
                "links":[{"id":"bookmarks","title":"Saved"}]
            }))
            .unwrap()
        };
        let request = Request::Browse { tab: "mine".into(), cursor: None };
        let mut loc = Location { request, page: page(None, Some("2")), cursor: 0, native: View::default() };
        loc.group_playlists(descriptor);
        assert!(loc.waiting_for_playlists());
        loc.append(page(None, None));
        assert!(loc.waiting_for_playlists());
        loc.append(page(None, Some("2")));
        assert!(loc.waiting_for_playlists());
        let next = loc.next().unwrap();
        b.current = Some(loc);
        b.retry = Some((next.clone(), None));
        assert!(b.needs_first_page() && b.resume_first_page());
        b.retry = Some((next, Some(super::Command::PlayAlbum)));
        assert!(!b.resume_first_page());
        b.retry = None;
        let mut loc = b.current.take().unwrap();
        loc.append(page(Some("saved"), None));
        assert!(!loc.waiting_for_playlists());
        assert_eq!(loc.page.sections.len(), 1);
        assert_eq!(loc.page.sections[0].title, "Saved");
        assert!(loc.page.sections[0].liked_collection);
        let mut empty = Location { request: loc.request, page: page(None, None), cursor: 0, native: View::default() };
        empty.group_playlists(b.descriptor.as_ref().unwrap());
        assert!(empty.waiting_for_playlists());
        empty.append(page(None, None));
        assert!(!empty.waiting_for_playlists() && empty.page.sections.is_empty());
    }

    #[test]
    fn owned_and_liked_playlists_share_a_grid_page_but_not_pagination_tokens() {
        let mut descriptor = super::super::tests::browser().descriptor.unwrap();
        descriptor.roles.insert("playlists".into(), "mine".into());
        descriptor.saved_playlists_link = Some("bookmarks".into());
        descriptor.tabs.push(honeyamp_plugins::source::Tab { id: "mine".into(), title: "Мои".into() });
        let row = |id| json!({"kind":"playlist","id":id,"title":"Mix","open":true});
        let page = |id, cursor: Option<&str>| {
            serde_json::from_value(json!({
                "items":[row(id)],"layout":"grid","next_cursor":cursor,
                "links":[{"id":"bookmarks","title":"Любимые"}]
            }))
            .unwrap()
        };
        let request = Request::Browse { tab: "mine".into(), cursor: None };
        let mut loc = Location { request, page: page("one", Some("2")), cursor: 0, native: View::default() };
        loc.group_playlists(&descriptor);
        let clock = super::Clock::new();
        loc.reveal_playlist_group(0, &clock);
        assert!(loc.native.reveal.is_some());
        assert!(loc.page.links.is_empty());
        assert!(matches!(loc.next(), Some(Request::Browse { cursor: Some(_), .. })));
        loc.append(page("two", None));
        loc.reveal_playlist_group(1, &clock);
        assert!(loc.native.appended.is_none());
        assert!(matches!(loc.next(), Some(Request::Detail { cursor: None, .. })));
        loc.native.reveal = None;
        loc.append(page("three", Some("2")));
        loc.reveal_playlist_group(2, &clock);
        assert!(loc.native.reveal.is_none());
        assert_eq!(loc.native.appended.unwrap().0, 2);
        assert!(matches!(loc.next(), Some(Request::Detail { cursor: Some(_), .. })));
        loc.append(page("four", None));
        assert_eq!(loc.next(), None);
        assert_eq!(
            loc.page.sections.iter().map(|s| (s.title.as_str(), s.start)).collect::<Vec<_>>(),
            [("Мои", 0), ("Любимые", 2)]
        );
        assert!(loc.page.sections[1].liked_collection);
    }

    #[test]
    fn eager_pages_are_limited_to_playlist_tracks_outside_data_saver() {
        let mut loc = Location {
            request: Request::Detail { id: "list".into(), cursor: None },
            page: serde_json::from_value(json!({
                "items":[{"kind":"track","id":"one","title":"Song","play":true}],
                "subject":{"kind":"playlist","id":"list","title":"Mix"},
                "next_cursor":"page2"
            }))
            .unwrap(),
            cursor: 0,
            native: View::default(),
        };
        assert!(loc.eager_rows(false));
        assert!(!loc.eager_rows(true));
        loc.page.subject = None;
        assert!(!loc.eager_rows(false));
        assert_eq!(loc.track_list(0), None);
        loc.native.origin = Some(super::Kind::Playlist);
        assert!(loc.eager_rows(false));
        assert_eq!(loc.track_list(0), Some(0..1));
        let Reply::Page(next) = loc
            .next()
            .unwrap()
            .reply(json!({
                "items":[{"kind":"track","id":"missing","title":"Unavailable","open":true},
                         {"kind":"track","id":"one","title":"Song","play":true}]
            }))
            .unwrap()
        else {
            unreachable!()
        };
        loc.append(*next);
        assert_eq!(loc.track_list(1), None);
        assert_eq!(loc.track_list(0), Some(0..3));
        let (rows, start) = loc.queue_rows(loc.track_list(2).unwrap(), 2);
        assert_eq!(start, 1);
        assert_eq!(rows.iter().map(|(_, n)| *n).collect::<Vec<_>>(), [0, 1]);
        loc.native.filter = Some(Default::default());
        assert!(!loc.eager_rows(false));
    }

    #[test]
    fn liked_tracks_keep_the_selected_occurrence_between_pages() {
        let request = Request::Browse { tab: "likes".into(), cursor: None };
        let row = |id| json!({"kind":"track","id":id,"title":"Song","play":true});
        let page = |items, next: Option<&str>| {
            let Reply::Page(page) =
                request.reply(json!({"items":items,"next_cursor":next,"liked_collection":true})).unwrap()
            else {
                unreachable!()
            };
            *page
        };
        let first = page(vec![row("first"), row("same")], Some("second"));
        let mut loc = Location { request: request.clone(), page: first, cursor: 0, native: View::default() };
        assert!(loc.eager_rows(false));
        assert!(!loc.eager_rows(true));
        assert_eq!(loc.track_list(1), Some(0..2));
        loc.append(page(vec![json!({"kind":"track","id":"missing","title":"Unavailable"}), row("same")], Some("last")));
        loc.cursor = 3;
        assert!(loc.next().is_some());
        loc.append(page(vec![row("last")], None));
        assert!(loc.next().is_none());
        let range = loc.track_list(loc.cursor).unwrap();
        let (rows, start) = super::playable_rows(&loc.page.items[range], loc.cursor);
        assert_eq!(start, 2);
        assert_eq!(rows.iter().map(|(i, _)| i.id.as_str()).collect::<Vec<_>>(), ["first", "same", "same", "last"]);
    }

    #[test]
    fn header_focus_moves_between_actions_and_back_into_the_list() {
        use super::{FocusTarget::*, Motion};
        let rows = |height| Rows { section: 0, height };
        for from in [Grid(0), rows(48.), List, Header(1)] {
            assert_eq!(from.motion(Header(0)), Some(Motion::REFLOW));
            assert_eq!(Header(0).motion(from), Some(Motion::REFLOW));
            assert_eq!(from.motion(from), None);
        }
        assert_eq!(rows(48.).motion(rows(128.)).unwrap().seconds, 0.16);
        assert_eq!(rows(48.).motion(rows(48.)), None);
    }

    #[test]
    fn home_plays_only_the_liked_section_starting_with_the_selection() {
        let request = Request::Browse { tab: "home".into(), cursor: None };
        let row = |id| json!({"kind":"track","id":id,"title":"Song","play":true});
        let Reply::Page(page) = request
            .reply(json!({
                "sections":[{"title":"History","start":0,"layout":"rows"},
                            {"title":"Recently liked","start":1,"layout":"rows","liked_collection":true},
                            {"title":"More","start":4,"layout":"rows"}],
                "items":[row("before"),row("a"),row("b"),row("c"),row("after")]
            }))
            .unwrap()
        else {
            unreachable!()
        };
        let loc = Location { request, page: *page, cursor: 2, native: View::default() };
        assert_eq!(loc.track_list(0), None);
        assert_eq!(loc.track_list(4), None);
        assert_eq!(
            loc.queue_list(Some(8), 2).unwrap().collection,
            Some(honeyamp_core::net::playback::CollectionArt::Likes)
        );
        let (rows, start) = loc.queue_rows(loc.track_list(2).unwrap(), 2);
        assert_eq!(start, 0);
        assert_eq!(rows.iter().map(|(i, _)| i.id.as_str()).collect::<Vec<_>>(), ["b", "a", "c"]);
        let browser = super::Browser { current: Some(loc), ..Default::default() };
        assert_eq!(browser.list_context(2).unwrap().name, "Recently liked");
    }

    #[test]
    fn artist_section_starts_at_the_selected_occurrence_in_provider_order() {
        let request = Request::Detail { id: "artist".into(), cursor: None };
        let row = |id| json!({"kind":"track","id":id,"title":"Song","open":true,"play":true});
        let Reply::Page(page) = request
            .reply(json!({
                "sections":[{"title":"Earlier","start":0,"layout":"rows"},
                            {"title":"Popular","start":1,"layout":"rows"},
                            {"title":"Later","start":5,"layout":"rows"}],
                "heading":{"title":"Sky"},
                "subject":{"kind":"artist","id":"artist","title":"Sky","artwork":"https://example.com/sky.jpg"},
                "items":[row("outside"),row("same"),{"id":"info","kind":"track","title":"Info","open":true},
                         row("same"),row("last"),row("outside")]
            }))
            .unwrap()
        else {
            unreachable!()
        };
        let loc = Location { request, page: *page, cursor: 3, native: View::default() };
        assert_eq!(loc.track_list(2), None);
        for (index, expected) in [(3, 1), (4, 2)] {
            let (rows, start) = loc.queue_rows(loc.track_list(index).unwrap(), index);
            assert_eq!(start, expected);
            assert_eq!(
                rows.iter().map(|(item, n)| (item.id.as_str(), *n)).collect::<Vec<_>>(),
                [("same", 0), ("same", 1), ("last", 0)]
            );
        }
        let browser = super::Browser { current: Some(loc), ..Default::default() };
        let launch = browser.list_context(3).unwrap();
        assert_eq!(launch.name, "Sky");
        assert_eq!(launch.subtitle.as_deref(), Some("Popular"));
        assert_eq!(launch.portrait.unwrap().as_str(), "https://example.com/sky.jpg");
    }

    #[test]
    fn artist_show_all_keeps_the_selected_track_in_place_across_pages() {
        let request = Request::Detail { id: "songs".into(), cursor: None };
        let row = |id| json!({"kind":"track","id":id,"title":"Song","play":true});
        let Reply::Page(page) = request.reply(json!({"items":[row("a"),row("b")],"next_cursor":"more"})).unwrap()
        else {
            unreachable!()
        };
        let artist = super::Launch { name: "Sky".into(), subtitle: Some("Popular".into()), portrait: None };
        let native = View { artist: Some(artist), ..Default::default() };
        let mut loc = Location { request, page: *page, cursor: 1, native };
        let Reply::Page(next) = loc
            .next()
            .unwrap()
            .reply(json!({
                "items":[{"kind":"track","id":"missing","title":"Unavailable","open":true},row("c"),row("b")]
            }))
            .unwrap()
        else {
            unreachable!()
        };
        loc.append(*next);
        let (rows, start) = loc.queue_rows(loc.track_list(loc.cursor).unwrap(), loc.cursor);
        assert_eq!(start, 1);
        assert_eq!(
            rows.iter().map(|(item, n)| (item.id.as_str(), *n)).collect::<Vec<_>>(),
            [("a", 0), ("b", 0), ("c", 0), ("b", 1)]
        );
    }

    #[test]
    fn section_entry_preserves_the_column_and_clamps_only_on_short_rows() {
        use super::entry_tile;
        assert_eq!(entry_tile(8, 8, 0, true), 0);
        assert_eq!(entry_tile(11, 8, 1, true), 9);
        assert_eq!(entry_tile(11, 8, 6, true), 10);
        assert_eq!(entry_tile(11, 8, 6, false), 6);
        assert_eq!(entry_tile(2, 8, 6, false), 1);
    }

    #[test]
    fn standalone_album_keeps_its_start_across_pages_but_search_does_not_expand() {
        let request = Request::Detail { id: "album".into(), cursor: None };
        let page = |id| {
            let Reply::Page(page) = request
                .reply(json!({
                    "items":[{"kind":"track","id":id,"album_id":"album","title":"Song","play":true}]
                }))
                .unwrap()
            else {
                unreachable!()
            };
            *page
        };
        let mut loc = Location { request: request.clone(), page: page("a"), cursor: 0, native: View::default() };
        loc.append(page("b"));
        assert_eq!(loc.track_list(1), Some(0..2));
        loc.request = Request::Search { query: "Song".into(), cursor: None };
        assert_eq!(loc.track_list(1), None);
    }

    #[test]
    fn subsequent_sections_keep_occurrences_and_stop_on_a_cursor_cycle() {
        let request = Request::Browse { tab: "home".into(), cursor: None };
        let page = |cursor: &str| {
            let Reply::Page(page) = request
                .reply(json!({
                    "sections":[{"title":"Albums","layout":"grid","start":0}],
                    "items":[{"kind":"album","title":"Rain","id":"a","open":true}],
                    "next_cursor":cursor
                }))
                .unwrap()
            else {
                unreachable!()
            };
            *page
        };
        let mut loc = Location { request: request.clone(), page: page("one"), cursor: 0, native: View::default() };
        loc.append(page("two"));
        loc.append(page("one"));
        assert_eq!(loc.page.sections.iter().map(|s| s.start).collect::<Vec<_>>(), [0, 1, 2]);
        assert_eq!(tiles(&loc.page, 2..3)[0].key, AlbumKey(2));
        assert!(loc.next().is_none());
    }
}
