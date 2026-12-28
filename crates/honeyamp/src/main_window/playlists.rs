//! The playlist grid owns its cursor and edits independently of album browsing.
mod artwork;
mod dialog;
mod editor;
mod navigation;
mod view;
pub(super) use navigation::f2_renames;
pub(super) use view::glide;

use super::MainWindow;
use crate::{
    app,
    player::{self, Pick},
};
use dialog::{Dialog, Kind};
use editor::{Edit, Editor};
use gpui::{prelude::*, *};
use honeyamp_core::{
    catalog::Catalog,
    command::{Command, Direction, FilterOrder, Vertical},
    keys::{Key, KeyStroke},
    paths,
    queue::Placement,
    store::{Playlist, PlaylistSummary, PlaylistTrack, UserStore},
};
use honeyamp_i18n::tr;
use honeyamp_ui::album_grid::{AlbumGrid, AlbumKey};
use honeyamp_ui::{
    context_menu::{ContextMenu, MenuItem},
    toast::ToastText,
};
use std::collections::HashMap;
use std::{cell::RefCell, sync::Arc, time::Duration};

#[derive(Default)]
pub(super) struct Board {
    library: Option<String>,
    library_generation: usize,
    pub(super) active: bool,
    pub(super) dialog: Option<Dialog>,
    fading_picker: Option<Box<Dialog>>,
    pending_picker: Option<Arc<()>>,
    service_saving: bool,
    pub(super) filter: String,
    art: artwork::Pictures,
    metadata: view::Metadata,
    lists: Vec<Playlist>,
    visible: Vec<usize>,
    cursor: usize,
    pub(super) grid: Option<Entity<AlbumGrid>>,
    pub(super) images: RefCell<HashMap<AlbumKey, Arc<RenderImage>>>,
    nearby: Vec<AlbumKey>,
    editor: Option<Editor>,
    catalog: Option<Arc<Catalog>>,
    generation: usize,
    saving: bool,
    pending_refresh: bool,
    pending_open: Option<(i64, Landing)>,
}

#[derive(Clone)]
pub(super) enum Action {
    New,
    Rules,
    Open(usize),
    Close,
    Rename,
    ChooseCover,
    RemoveCover,
    Delete,
    Focus(usize),
    Play(usize),
    OpenFolder(usize),
    PlayAll,
    Whole(Option<Placement>),
    Remove,
    Mark(usize),
    Drag(usize, usize),
    Move(bool),
    AddTo,
    Undo,
    Menu(Option<usize>, Point<Pixels>),
    TileMenu(usize, Point<Pixels>),
    PlayTile(usize),
}

enum Change {
    Create(String, Vec<PlaylistTrack>),
    Append(PlaylistSummary, Vec<PlaylistTrack>),
    Rename(PlaylistSummary, String),
    Delete(PlaylistSummary),
    Cover(PlaylistSummary, Option<std::path::PathBuf>),
    Edit(PlaylistSummary, Edit),
}

fn store() -> Result<UserStore, String> {
    let path = paths::user_store_file().ok_or_else(|| tr("app-missing"))?;
    UserStore::open_with_patience(&path, Duration::from_millis(500)).map_err(|e| e.to_string())
}

impl Change {
    fn write(&self, library: Option<&str>) -> Result<Option<Playlist>, String> {
        let mut db = store()?;
        let mut lists = db.playlists_for(true, library);
        match self {
            Self::Create(name, tracks) => lists.create_with_tracks(name, tracks).map(Some),
            Self::Append(s, tracks) => lists.append(s.id, s.revision, tracks).map(Some),
            Self::Rename(s, name) => lists.rename(s.id, s.revision, name).map(Some),
            Self::Cover(s, path) => {
                let bytes = path.as_deref().map(artwork::read_file).transpose()?;
                lists.set_cover(s.id, s.revision, honeyamp_core::store::CoverLayer::User, bytes.as_deref()).map(Some)
            }
            Self::Delete(s) => lists.delete(s.id, s.revision).map(|_| None),
            Self::Edit(s, edit) => lists.replace_entries(s.id, s.revision, &edit.items).map(Some),
        }
        .map_err(|e| match e {
            honeyamp_core::store::PlaylistError::InvalidCover => tr("playlist-cover-error").to_owned(),
            honeyamp_core::store::PlaylistError::Stale | honeyamp_core::store::PlaylistError::NotFound => {
                tr("playlist-stale").to_owned()
            }
            _ => e.to_string(),
        })
    }
}

#[derive(Clone, Copy)]
pub(super) enum Landing {
    Cover,
    Open,
    Track(i64),
}

pub(super) fn playing_origin(cx: &mut App) -> Option<(i64, i64)> {
    let snapshot = player::with(cx, |p, _| p.snapshot())?;
    snapshot.state.queue.albums.iter().flat_map(|block| &block.tracks).find(|row| row.current)?.origin
}

struct PlaylistFilter {
    query: String,
    scratch: String,
}

impl PlaylistFilter {
    fn new(input: &str) -> Self {
        Self { query: input.trim().to_lowercase(), scratch: String::new() }
    }

    fn matches(&mut self, field: &str) -> bool {
        if self.query.is_empty() {
            return true;
        }
        // Reuse storage across titles and artists. Unicode lowercasing can
        // depend on neighbouring letters, so keep the full string conversion.
        if !field.is_ascii() {
            return field.to_lowercase().contains(&self.query);
        }
        self.scratch.clear();
        self.scratch.push_str(field);
        self.scratch.make_ascii_lowercase();
        self.scratch.contains(&self.query)
    }
}

impl Board {
    fn open_by_id(&mut self, id: i64) -> bool {
        let Some(list) = self.lists.iter().find(|list| list.summary.id == id) else { return false };
        if let Some(editor) = self.editor.as_mut().filter(|editor| editor.playlist.summary.id == id) {
            editor.refresh(list);
        } else {
            self.editor = Some(Editor::new(list.clone()));
        }
        true
    }

    // The filter is cleared before a jump, so tile order matches the loaded lists.
    fn land_on(&mut self, id: i64, landing: Landing) -> bool {
        if matches!(landing, Landing::Cover) {
            let Some(index) = self.lists.iter().position(|list| list.summary.id == id) else { return false };
            if self.editor.as_ref().is_some_and(|editor| editor.playlist.summary.id == id) {
                self.cursor = index;
            } else {
                // The old filter can still be on screen until the reload finishes.
                self.select_cover(index);
            }
            return true;
        }
        if !self.open_by_id(id) {
            return false;
        }
        if let Landing::Track(entry) = landing {
            let Some(editor) = &mut self.editor else { return false };
            let Some(row) = editor.playlist.entries.iter().position(|e| e.id == entry) else { return false };
            editor.focus(row);
        }
        true
    }

    fn tile(&self, index: usize) -> Option<&Playlist> {
        self.lists.get(*self.visible.get(index)?)
    }
    fn filter_match(&self, query: &str, index: usize, key: AlbumKey) -> Option<i64> {
        let list = self.tile(index)?;
        (self.filter == query && AlbumKey(list.summary.id as u64) == key).then_some(list.summary.id)
    }
    fn current(&self) -> Option<&Playlist> {
        self.editor.as_ref().map(|e| &e.playlist).or_else(|| self.tile(self.cursor))
    }
    fn select(&mut self, index: usize) {
        self.select_cover(index.min(self.visible.len().saturating_sub(1)));
    }
    fn select_cover(&mut self, index: usize) {
        self.cursor = index;
        self.metadata.cancel();
        self.editor = None;
    }
    fn selected(&self, from: Option<usize>) -> Vec<&honeyamp_core::store::PlaylistEntry> {
        if let Some(editor) = &self.editor
            && !editor.marks().is_empty()
        {
            let entries: HashMap<_, _> = editor.playlist.entries.iter().map(|e| (e.id, e)).collect();
            return editor.marks().iter().filter_map(|id| entries.get(id).copied()).collect();
        }
        let Some(list) = self.current() else { return vec![] };
        list.entries.iter().skip(from.unwrap_or(0)).collect()
    }
    fn accepts_panel(&self, key: AlbumKey, row: Option<usize>) -> bool {
        self.editor.as_ref().is_some_and(|editor| {
            editor.playlist.summary.id as u64 == key.0 && row.is_none_or(|i| i < editor.playlist.entries.len())
        })
    }

    fn track_match(&self, list: &Playlist, filter: &mut PlaylistFilter) -> bool {
        list.entries.iter().any(|entry| {
            let track = self.metadata.display(&entry.track);
            if let PlaylistTrack::Stream(item) = track {
                return filter.matches(&item.title) || filter.matches(&item.artist);
            }
            self.metadata(&entry.track)
                .is_some_and(|(track, _)| filter.matches(&track.title) || filter.matches(&track.artist))
        })
    }

    // Keep a new playlist or the editor's undo history visible after saving.
    // A query typed while the save was in flight takes precedence.
    fn reveal_saved(&mut self, updated: &Playlist, submitted: &str, input: &str) -> bool {
        if !self.active || input != submitted || self.filter != submitted {
            return false;
        }
        let mut filter = PlaylistFilter::new(&self.filter);
        if filter.matches(&updated.summary.name) || self.track_match(updated, &mut filter) {
            return false;
        }
        self.filter.clear();
        true
    }

    fn refilter(&mut self, order: FilterOrder) {
        let mut filter = PlaylistFilter::new(&self.filter);
        self.visible.clear();
        let mut nested = Vec::new();
        for (index, list) in self.lists.iter().enumerate() {
            if filter.matches(&list.summary.name) {
                self.visible.push(index);
            } else if self.track_match(list, &mut filter) {
                match order {
                    FilterOrder::View => self.visible.push(index),
                    FilterOrder::Relevance => nested.push(index),
                }
            }
        }
        self.visible.extend(nested);
        if let Some(editor) = &mut self.editor {
            let id = editor.playlist.summary.id;
            if let Some((index, list)) =
                self.visible.iter().enumerate().map(|(i, &n)| (i, &self.lists[n])).find(|(_, l)| l.summary.id == id)
            {
                self.cursor = index;
                editor.refresh(list);
                return;
            }
        }
        self.select(self.cursor);
    }
}

impl MainWindow {
    pub(crate) fn switch_playlist_library(&mut self, cx: &mut Context<Self>) {
        let board = &mut self.playlists;
        let library = crate::api::active_library(cx).map(|s| s.0);
        if board.library == library {
            return;
        }
        board.library = library;
        board.library_generation += 1;
        board.generation += 1;
        board.saving = false;
        board.pending_open = None;
        board.pending_refresh = false;
        board.pending_picker = None;
        board.fading_picker = None;
        if let Some(dialog) = &mut board.dialog {
            dialog.close(cx);
        }
        board.clear_marks(cx);
        board.install_layers(vec![], &[], cx);
        board.images.borrow_mut().clear();
        board.nearby.clear();
        board.metadata = view::Metadata::default();
        board.lists.clear();
        board.visible.clear();
        board.select(0);
        board.reload(cx);
        if let Some(snapshot) = player::with(cx, |p, _| p.snapshot()) {
            self.set_stream_likes(&snapshot.state, cx);
        }
        player::with(cx, |p, _| p.playlists_changed());
        self.refresh_playlists(cx);
        cx.notify();
    }

    pub(super) fn show_playlist(&mut self, id: i64, landing: Landing, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = app::state(cx).config.playlist_tab() else { return };
        self.playlists.pending_open = Some((id, landing));
        self.playlists.filter.clear();
        let active = self.playlists.active;
        self.go_to(super::Place::reveal(view, AlbumKey(id as u64)), window, cx);
        // Entering the tab already starts a reload. On the same tab, request it here.
        if active {
            self.refresh_playlists(cx);
        }
    }

    pub(super) fn filter_playlists(&mut self, cx: &mut Context<Self>) {
        let snapshot = player::with(cx, |p, _| p.snapshot());
        let order = snapshot.as_ref().map(|s| s.state.ui.filter_order).unwrap_or_default();
        self.playlists.catalog = snapshot.map(|s| s.catalog);
        self.playlists.refilter(order);
        self.playlists.reload(cx);
        self.refresh_playlist_playing(cx);
        let count = (!self.playlists.filter.is_empty()).then_some(self.playlists.visible.len());
        self.title.update(cx, |t, cx| t.set_filter_info(count, None, cx));
        self.visual_cover_ready(cx);
        self.load_playlist_metadata(cx);
    }

    pub(crate) fn refresh_playlists(&mut self, cx: &mut Context<Self>) {
        self.refresh_queue_art(cx);
        if !self.playlists.active || !app::state(cx).config.library.playlists {
            return;
        }
        if self.playlists.saving {
            self.playlists.pending_refresh = true;
            return;
        }
        self.load_playlists(cx);
    }

    fn load_playlists(&mut self, cx: &mut Context<Self>) {
        self.playlists.generation += 1;
        let generation = self.playlists.generation;
        let library = self.playlists.library.clone();
        let job = cx.background_spawn(async move {
            let mut db = store()?;
            let mut lists = db.playlists_for(true, library.as_deref());
            let all = lists.list().map_err(|e| e.to_string())?;
            let layers = lists.cover_layers().map_err(|e| e.to_string())?;
            let playlists = all
                .into_iter()
                .map(|s| lists.get(s.id).map_err(|e| e.to_string()))
                .collect::<Result<Vec<_>, String>>()?;
            Ok::<_, String>((playlists, layers))
        });
        let handle = self.window_handle;
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = handle.update(cx, |_, _, cx| {
                let _ = this.update(cx, |this, cx| {
                    if this.playlists.generation != generation || !app::state(cx).config.library.playlists {
                        return;
                    }
                    let pending = this.playlists.pending_open.take();
                    match result {
                        Ok((lists, layers)) => {
                            this.playlists.install_layers(layers, &lists, cx);
                            this.playlists.lists = lists;
                            if this.playlists.active {
                                let opened = pending.is_some_and(|(id, landing)| this.playlists.land_on(id, landing));
                                if opened {
                                    this.playlists.clear_marks(cx);
                                } else if pending.is_some() {
                                    this.notify_error(tr("playlist-stale").to_owned(), cx);
                                }
                                this.filter_playlists(cx);
                                this.request_playlist_art(cx);
                                if opened && let Some(grid) = &this.playlists.grid {
                                    grid.update(cx, |g, cx| {
                                        g.focus_tile(this.playlists.cursor, cx);
                                        if matches!(pending, Some((_, Landing::Track(_))))
                                            && let Some(editor) = &this.playlists.editor
                                        {
                                            g.put_track_cursor(editor.cursor, cx);
                                        }
                                        g.land(false, cx);
                                    });
                                }
                            }
                        }
                        Err(e) => this.notify_error(e, cx),
                    }
                });
            });
        })
        .detach();
    }

    fn save_playlist(&mut self, change: Change, cx: &mut Context<Self>) {
        if self.playlists.saving || !app::state(cx).config.library.playlists {
            return;
        }
        self.playlists.generation += 1;
        self.playlists.saving = true;
        let submitted = self.playlists.filter.clone();
        let generation = self.playlists.library_generation;
        let library = self.playlists.library.clone();
        let job = cx.background_spawn(async move { (change.write(library.as_deref()), change, library) });
        cx.spawn(async move |this, cx| {
            let (result, change, library) = job.await;
            let _ = this.update(cx, |this, cx| {
                if this.playlists.library_generation != generation {
                    if let Err(error) = result {
                        this.notify_error(error, cx);
                    } else if this.playlists.library == library {
                        crate::api::playlists_changed(cx);
                        player::with(cx, |p, _| p.playlists_changed());
                        this.refresh_playlists(cx);
                    }
                    return;
                }
                if result.is_ok() {
                    crate::api::playlists_changed(cx);
                }
                player::with(cx, |p, _| p.playlists_changed());
                this.playlists.saving = false;
                if !app::state(cx).config.library.playlists {
                    return;
                }
                match result {
                    Ok(Some(updated)) => {
                        let id = updated.summary.id;
                        if matches!(change, Change::Cover(..)) {
                            this.playlists.pending_refresh = true;
                            this.playlists.art.invalidate(id);
                            if let Some(grid) = &this.playlists.grid {
                                grid.update(cx, |g, cx| g.release_cover(AlbumKey(id as u64), cx));
                            }
                        }
                        let create = matches!(change, Change::Create(..));
                        let mut reveal = create;
                        if let Change::Edit(s, edit) = change {
                            if let Some(editor) = this.playlists.editor.as_mut().filter(|e| e.playlist.summary == s) {
                                editor.apply(edit, updated.clone());
                                reveal = true;
                            }
                        } else if matches!(change, Change::Append(..) | Change::Create(..))
                            && !updated.entries.is_empty()
                        {
                            this.grid.update(cx, |g, cx| g.clear_visual(cx));
                            if let Some(editor) = &mut this.playlists.editor {
                                editor.clear();
                            }
                            this.playlists.clear_marks(cx);
                            this.show_feedback(ToastText::Note(tr("playlist-added").into()), cx);
                        }
                        if reveal && this.playlists.reveal_saved(&updated, &submitted, this.filter.read(cx).text()) {
                            let _ = this.window_handle.update(cx, |_, window, cx| {
                                this.filter.update(cx, |input, cx| input.set_text("", window, cx));
                            });
                            player::with(cx, |player, cx| player.filter("", cx));
                        }
                        if let Some(old) = this.playlists.lists.iter_mut().find(|l| l.summary.id == id) {
                            *old = updated
                        } else {
                            this.playlists.lists.push(updated)
                        }
                        if this.playlists.active {
                            if create {
                                this.playlists.open_by_id(id);
                            }
                            this.filter_playlists(cx);
                        }
                    }
                    Ok(None) => this.playlists.pending_refresh = true,
                    Err(e) => {
                        this.notify_error(e, cx);
                        this.playlists.pending_refresh = true;
                    }
                }
                if std::mem::take(&mut this.playlists.pending_refresh) {
                    this.refresh_playlists(cx);
                }
                this.visual_cover_ready(cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn cancel_playlist_picker(&mut self, cx: &mut Context<Self>) -> bool {
        let pending = self.playlists.pending_picker.take().is_some();
        self.cancel_source_picker(cx) || pending
    }

    // The picker needs names, counts and revisions. It must not replace the
    // Playlists tab's lists or wait for every track and cover to load.
    fn request_playlist_picker(&mut self, tracks: Vec<PlaylistTrack>, cx: &mut Context<Self>) {
        use crate::api;
        let library = api::active_library(cx);
        let session = library.as_ref().and_then(|id| api::active_session(id, cx));
        let provider = library.as_ref().map(|id| id.0.clone());
        if self.playlists.library != provider || library.is_some() && session.is_none() {
            return;
        }
        let ticket = Arc::new(());
        self.playlists.pending_picker = Some(ticket.clone());
        let job = cx.background_spawn(async move {
            let mut db = store()?;
            db.playlists_for(true, provider.as_deref()).list().map_err(|e| e.to_string())
        });
        let handle = self.window_handle;
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = handle.update(cx, |_, window, cx| {
                let _ = this.update(cx, |this, cx| {
                    if !this.playlists.pending_picker.as_ref().is_some_and(|p| Arc::ptr_eq(p, &ticket)) {
                        return;
                    }
                    this.playlists.pending_picker = None;
                    if !this.panel_available()
                        || !app::state(cx).config.library.playlists
                        || library != api::active_library(cx)
                        || session != library.as_ref().and_then(|id| api::active_session(id, cx))
                    {
                        return;
                    }
                    match result {
                        Ok(destinations) => this.open_playlist_dialog(Kind::AddTo { tracks, destinations }, window, cx),
                        Err(error) => this.notify_error(error, cx),
                    }
                });
            });
        })
        .detach();
    }

    pub(super) fn add_source_to_playlist(&mut self, tracks: Vec<PlaylistTrack>, cx: &mut Context<Self>) {
        if app::state(cx).config.library.playlists {
            self.request_playlist_picker(tracks, cx);
        }
    }

    pub(super) fn add_picks_to_playlist(&mut self, picks: Vec<Pick>, window: &mut Window, cx: &mut Context<Self>) {
        if !app::state(cx).config.library.playlists {
            self.notify_user(tr("playlist-off").to_owned(), window, cx);
            return;
        }
        if let Some(tracks) = player::with(cx, |p, _| p.playlist_tracks(picks)) {
            self.request_playlist_picker(tracks, cx);
        } else {
            self.notify_error(tr("playlist-unavailable").to_owned(), cx);
        }
    }
}

impl MainWindow {
    fn playlist_menu(&mut self, row: Option<usize>, position: Point<Pixels>, cx: &mut Context<Self>) {
        use super::mouse::shortcut_hint;
        use honeyamp_core::keymap::Context as KeyContext;

        let Some(list) = self.playlists.current() else { return };
        let editor = self.playlists.editor.as_ref();
        let in_tracks = self.playlists.in_tracks(cx);
        let context = if in_tracks { KeyContext::Album } else { KeyContext::Grid };
        let fixed = |key: &'static str| (!crate::controller::active(cx)).then(|| SharedString::from(key));
        let mut items = Vec::new();
        let item = |label: &'static str, hint: Option<SharedString>, action: Action| {
            let destructive = matches!(action, Action::Remove | Action::Delete);
            let summary = list.summary.clone();
            let owner = cx.weak_entity();
            let disabled = matches!((&action, editor, row),
                (Action::Move(down), Some(e), Some(i)) if !e.menu_move_available(i, *down));
            let label: SharedString = match (label, row) {
                ("playlist-unmark", Some(i)) => honeyamp_i18n::format(label, &[("number", (i + 1).into())]).into(),
                _ => tr(label).into(),
            };
            let entry = MenuItem::new(label, hint, move |w, cx| {
                let _ = owner.update(cx, |this, cx| {
                    let board = &mut this.playlists;
                    if !board.active || board.current().is_none_or(|list| list.summary != summary) {
                        return;
                    }
                    if let Some(row) = row {
                        let (Some(editor), Some(grid)) = (&mut board.editor, &board.grid) else { return };
                        if !editor.focus_menu_row(row, matches!(action, Action::Mark(_))) {
                            return;
                        }
                        grid.update(cx, |g, cx| {
                            g.commit_visual_range(cx);
                            if editor.marks().is_empty() {
                                g.clear_visual(cx);
                            }
                            // An edit will position the cursor after the store replies.
                            // Scrolling to the old row first makes the panel jump twice.
                            if !matches!(action, Action::Move(_) | Action::Remove) {
                                g.put_track_cursor(row, cx);
                            }
                        });
                    }
                    this.playlist_action(action.clone(), w, cx);
                });
            })
            .disabled(disabled);
            if destructive { entry.destructive() } else { entry }
        };
        let (title, kind, copy) = if let Some(i) = row {
            let (Some(editor), Some(entry)) = (editor, list.entries.get(i)) else { return };
            let marked = editor.marks().contains(&entry.id);
            let focused = in_tracks && editor.cursor == i;
            // Right-clicking outside a selection leaves its marks intact until
            // an action is chosen. A key might still refer to the marked rows.
            let same_target = marked || (editor.marks().is_empty() && focused);
            let hint = |cmd| if same_target { shortcut_hint(cx, context, &cmd) } else { None };
            let key = |key| if same_target { fixed(key) } else { None };
            items.push(item(
                if marked { "app-selection" } else { "app-here" },
                hint(Command::Activate),
                Action::Play(i),
            ));
            let mark = if focused { shortcut_hint(cx, context, &Command::Visual) } else { None };
            items.push(item(if marked { "playlist-unmark" } else { "playlist-mark" }, mark, Action::Mark(i)));
            items.push(item("playlist-add", hint(Command::AddToPlaylist), Action::AddTo));
            items.push(item("playlist-up", key("⇧↑"), Action::Move(false)));
            items.push(item("playlist-down", key("⇧↓"), Action::Move(true)));
            let group = editor.group_at(i);
            let file = if group { None } else { self.playlists.row_file_key(i) };
            let target = focused.then_some(context);
            if file.is_some() {
                items.push(item(
                    "app-folder",
                    target.and_then(|ctx| shortcut_hint(cx, ctx, &Command::OpenFolder)),
                    Action::OpenFolder(i),
                ));
            }
            let remove = item("playlist-remove", key("x"), Action::Remove);
            if let Some(key) = file {
                items.extend(super::mouse::file_menu_items(move |cx| navigation::playlist_file(key, cx), target, cx));
            } else if !group {
                items.extend(crate::file_share::collection::row_actions(&entry.track, target, cx));
            }
            items.push(remove);
            if group {
                (
                    honeyamp_i18n::format("ui-tracks", &[("count", editor.marks().len().into())]),
                    tr("app-selected"),
                    None,
                )
            } else {
                (
                    format!("{}. {}", i + 1, self.playlists.title(&entry.track)),
                    tr("app-track"),
                    self.playlists.row_text(i),
                )
            }
        } else {
            if !list.entries.is_empty() {
                let whole = !self.playlists.has_marks();
                let play = if whole { shortcut_hint(cx, context, &Command::PlayAlbum) } else { None };
                let queue = |cmd| if whole && !in_tracks { shortcut_hint(cx, context, &cmd) } else { None };
                items.push(item("playlist-play", play, Action::Whole(None)));
                items.push(item("ui-play-next-short", queue(Command::PlayNext), Action::Whole(Some(Placement::Next))));
                items.push(item("ui-enqueue-short", queue(Command::QueueAdd), Action::Whole(Some(Placement::End))));
            }
            items.push(item("playlist-cover-choose", None, Action::ChooseCover));
            if self.playlists.art.user_cover(list.summary.id) {
                items.push(item("playlist-cover-remove", None, Action::RemoveCover));
            }
            let rename =
                if crate::controller::active(cx) && navigation::f2_renames(&app::state(cx).config.keymap, in_tracks) {
                    crate::controller::binding(cx, "f2")
                } else {
                    fixed("r")
                };
            items.push(item("playlist-rename", rename, Action::Rename));
            if crate::api::rule_provider(cx).is_some() {
                items.push(item("playlist-rules", None, Action::Rules));
            }
            items.push(item("playlist-delete", fixed("D"), Action::Delete));
            if !list.entries.is_empty() {
                items.extend(crate::file_share::collection::playlist(list, cx));
            }
            (list.summary.name.clone(), tr("queue-playlist"), Some(list.summary.name.clone()))
        };
        let menu = ContextMenu::new(position, items).with_title(title, kind);
        let menu = match copy {
            Some(text) => Self::copyable_menu(menu, text, cx),
            None => menu,
        };
        menu.present(&mut self.context_menu, cx);
        cx.notify();
    }

    // The filter targets a visible tile even if another playlist has marked tracks.
    pub(super) fn play_filtered_playlist(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !app::state(cx).config.library.playlists || self.dialog_open() {
            return;
        }
        let Some(grid) = &self.playlists.grid else { return };
        let Some(key) = grid.read(cx).selected_key() else { return };
        let index = grid.read(cx).selected();
        let Some(id) = self.playlists.filter_match(&self.filter_shown, index, key) else { return };
        let Some(snapshot) = player::with(cx, |p, _| p.snapshot()) else { return };
        grid.update(cx, |grid, cx| grid.focus_tile(index, cx));
        self.submit_filter(window, cx);
        crate::api::play_playlist_hit(id, None, snapshot, cx);
    }

    fn send_playlist(
        &mut self,
        from: Option<usize>,
        whole: bool,
        placement: Option<Placement>,
        cx: &mut Context<Self>,
    ) {
        let Some(list) = self.playlists.current() else { return };
        let Some(snapshot) = player::with(cx, |p, _| p.snapshot()) else { return };
        let marks = self.playlists.editor.as_ref().map(|e| e.marks()).unwrap_or_default();
        if placement.is_none()
            && let Some(index) = from
            && marks.is_empty()
            && let Some(entry) = list.entries.get(index)
            && let Some(target) = snapshot.state.queue.current_playlist_entry((list.summary.id, entry.id))
        {
            crate::api::jump_playlist(target, cx);
            return;
        }
        let entries = if whole {
            list.entries.clone()
        } else if placement.is_some()
            && self.playlists.in_tracks(cx)
            && let Some(e) = &self.playlists.editor
            && marks.is_empty()
        {
            e.playlist.entries.get(e.cursor).cloned().into_iter().collect()
        } else {
            self.playlists.selected(from).into_iter().cloned().collect()
        };
        if entries.is_empty() {
            self.notify_error(tr("playlist-empty").to_owned(), cx);
            return;
        }
        let selected = Playlist { summary: list.summary.clone(), entries };
        let summary = list.summary.clone();
        let marks = marks.to_vec();
        let owner = cx.weak_entity();
        crate::api::play_playlist_selection(selected, placement, snapshot, cx, move |accepted, cx| {
            let _ = owner.update(cx, |this, cx| {
                if !accepted {
                    this.notify_error(tr("playlist-missing").to_owned(), cx);
                    return;
                }
                if let Some(place) = placement {
                    this.show_feedback(super::feedback::queued(place, None), cx);
                }
                let board = &mut this.playlists;
                if board.active
                    && board.current().is_some_and(|list| list.summary == summary)
                    && board.editor.as_ref().map(|e| e.marks()).unwrap_or_default() == marks
                {
                    board.clear_marks(cx);
                    this.visual_cover_ready(cx);
                }
            });
        });
    }

    pub(super) fn playlist_action(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        if !app::state(cx).config.library.playlists {
            self.notify_user(tr("playlist-off").to_owned(), window, cx);
            return;
        }
        if self.dialog_open() {
            return;
        }
        if matches!(action, Action::New) {
            self.open_playlist_dialog(Kind::New(vec![]), window, cx);
            return;
        }
        if !self.playlists.active {
            return;
        }
        let board = &mut self.playlists;
        match action {
            Action::New => return,
            Action::OpenFolder(row) => self.open_playlist_folder(row, cx),
            Action::Rules => {
                if let Some(list) = board.current() {
                    let summary = list.summary.clone();
                    self.open_playlist_dialog(Kind::Rename(summary), window, cx);
                    self.start_rules(window, cx);
                }
            }
            Action::Open(i) => {
                let Some(list) = board.tile(i).cloned() else { return };
                board.select(i);
                board.editor = Some(Editor::new(list));
                board.clear_marks(cx);
                if let Some(grid) = &board.grid
                    && let Some(ed) = &board.editor
                {
                    let key = AlbumKey(ed.playlist.summary.id as u64);
                    grid.update(cx, |g, cx| {
                        g.select_key(key, cx);
                        g.open(key, board.details(&ed.playlist), cx);
                    });
                }
                self.refresh_playlist_playing(cx);
                self.load_playlist_metadata(cx);
            }
            Action::Close => {
                board.clear_marks(cx);
                board.select(board.cursor);
                if let Some(grid) = &board.grid {
                    grid.update(cx, |g, cx| g.close(cx));
                }
            }
            Action::TileMenu(i, position) => {
                board.clear_marks(cx);
                board.select(i);
                if let Some(grid) = &board.grid {
                    grid.update(cx, |g, cx| {
                        g.close(cx);
                        g.select(i, cx);
                    });
                }
                self.playlist_menu(None, position, cx);
            }
            Action::Menu(row, position) => {
                self.playlist_menu(row, position, cx);
            }
            Action::PlayTile(i) => {
                board.clear_marks(cx);
                board.select(i);
                if let Some(grid) = &board.grid {
                    grid.update(cx, |g, cx| {
                        g.close(cx);
                        g.select(i, cx);
                    });
                }
                self.send_playlist(None, false, None, cx);
            }
            Action::Play(i) => self.send_playlist(Some(i), false, None, cx),
            Action::Whole(placement) => self.send_playlist(None, true, placement, cx),
            Action::PlayAll => self.send_playlist(None, false, None, cx),
            Action::AddTo => {
                let mut tracks: Vec<_> = board.selected(None).into_iter().map(|e| e.track.clone()).collect();
                if board.in_tracks(cx)
                    && let Some(e) = &board.editor
                    && e.marks().is_empty()
                {
                    tracks = e.playlist.entries.get(e.cursor).map(|t| t.track.clone()).into_iter().collect();
                }
                if !tracks.is_empty() {
                    let destinations = board.lists.iter().map(|list| list.summary.clone()).collect();
                    self.open_playlist_dialog(Kind::AddTo { tracks, destinations }, window, cx);
                }
            }
            Action::ChooseCover | Action::RemoveCover => {
                let Some(summary) = board.current().map(|list| list.summary.clone()) else { return };
                if matches!(action, Action::ChooseCover) {
                    self.choose_playlist_cover(summary, cx);
                } else {
                    self.save_playlist(Change::Cover(summary, None), cx);
                }
            }
            Action::Rename | Action::Delete => {
                let Some(s) = board.current().map(|l| l.summary.clone()) else { return };
                let kind = if matches!(action, Action::Rename) { Kind::Rename(s) } else { Kind::Delete(s) };
                self.open_playlist_dialog(kind, window, cx);
            }
            other => {
                let Some(editor) = &mut board.editor else { return };
                let edit = match other {
                    Action::Move(down) => editor.move_rows(down),
                    Action::Drag(from, gap) => editor.drag(from, gap),
                    Action::Remove => editor.delete(),
                    Action::Undo => editor.undo(),
                    _ => None,
                };
                if let Some(edit) = edit {
                    let summary = editor.playlist.summary.clone();
                    self.save_playlist(Change::Edit(summary, edit), cx);
                    return;
                }
                match other {
                    Action::Move(_) if editor.move_block().is_none() => {
                        self.notify_error(tr("playlist-block").to_owned(), cx)
                    }
                    Action::Focus(i) => editor.focus(i),
                    Action::Mark(i) => {
                        if let Some(grid) = &board.grid {
                            grid.update(cx, |g, cx| {
                                g.put_track_cursor(i, cx);
                                g.toggle_visual(false, cx);
                            });
                        }
                    }
                    _ => {}
                }
            }
        }
        self.visual_cover_ready(cx);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::{AlbumKey, Board, Editor, Playlist, PlaylistSummary, PlaylistTrack, view};
    use honeyamp_core::store::PlaylistEntry;

    #[test]
    fn filter_playback_uses_the_highlighted_playlist_even_with_marks_in_another() {
        let playlist = |id| Playlist {
            summary: PlaylistSummary { id, name: "Mix".into(), revision: 1, entry_count: 1 },
            entries: vec![PlaylistEntry {
                id,
                track: PlaylistTrack::Provider { provider: "source".into(), id: id.to_string() },
            }],
        };
        let mut editor = Editor::new(playlist(1));
        editor.set_marks([0]);
        let board = Board {
            filter: "mix".into(),
            lists: vec![playlist(1), playlist(2)],
            visible: vec![1, 0],
            editor: Some(editor),
            ..Default::default()
        };
        assert_eq!(board.current().unwrap().summary.id, 1);
        assert_eq!(board.filter_match("mix", 0, AlbumKey(2)), Some(2));
        assert!(board.filter_match("mix", 0, AlbumKey(1)).is_none());
        assert!(board.filter_match("other", 0, AlbumKey(2)).is_none());
        assert!(board.filter_match("mix", 2, view::NEW).is_none());
        assert_eq!(board.editor.unwrap().marks(), &[1]);
    }
}
