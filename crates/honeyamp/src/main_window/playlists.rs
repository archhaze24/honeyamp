//! The playlist grid owns its cursor and edits independently of album browsing.
mod dialog;
mod editor;
mod view;
pub(super) use view::glide;

use super::{CenterView, MainWindow};
use crate::{
    app,
    player::{self, Pick},
};
use dialog::{Dialog, Kind};
use editor::{Edit, Editor};
use gpui::{prelude::*, *};
use honeyamp_core::{
    catalog::Catalog,
    command::{Command, Direction, Vertical},
    keys::{Key, KeyStroke, Modifiers},
    paths,
    queue::Placement,
    store::{Playlist, PlaylistSummary, PlaylistTrack, UserStore},
};
use honeyamp_i18n::tr;
use honeyamp_ui::{
    context_menu::{ContextMenu, MenuItem},
    toast::ToastText,
};
use std::{
    cell::{Cell, RefCell},
    sync::Arc,
    time::Duration,
};

#[derive(Default)]
pub(super) struct Board {
    pub(super) active: bool,
    pub(super) dialog: Option<Dialog>,
    pub(super) filter: String,
    lists: Vec<Playlist>,
    visible: Vec<usize>,
    cursor: usize,
    editor: Option<Editor>,
    columns: Cell<usize>,
    scroll: ScrollHandle,
    layout: RefCell<view::Layout>,
    catalog: Option<Arc<Catalog>>,
    order: Option<usize>,
    generation: usize,
    saving: bool,
    pending_refresh: bool,
    playback_request: u64,
}

#[derive(Clone)]
pub(super) enum Action {
    New,
    Open(usize),
    Close,
    Rename,
    Delete,
    AddTracks,
    Focus(usize),
    Play(usize),
    PlayAll,
    Remove,
    Mark(usize),
    Range(usize),
    Drag(usize, usize),
    Move(bool),
    Order,
    AddTo,
    Clear,
    MoveMark(usize, usize),
    RemoveMark(usize),
    FocusMark(usize),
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
    Edit(PlaylistSummary, Edit),
}

fn store() -> Result<UserStore, String> {
    let path = paths::user_store_file().ok_or_else(|| tr("app-missing"))?;
    UserStore::open_with_patience(&path, Duration::from_millis(500)).map_err(|e| e.to_string())
}

impl Change {
    fn write(&self) -> Result<Option<Playlist>, String> {
        let mut db = store()?;
        let mut lists = db.playlists(true);
        match self {
            Self::Create(name, tracks) => lists.create_with_tracks(name, tracks).map(Some),
            Self::Append(s, tracks) => lists.append(s.id, s.revision, tracks).map(Some),
            Self::Rename(s, name) => lists.rename(s.id, s.revision, name).map(Some),
            Self::Delete(s) => lists.delete(s.id, s.revision).map(|_| None),
            Self::Edit(s, edit) => lists.replace_entries(s.id, s.revision, &edit.items).map(Some),
        }
        .map_err(|e| match e {
            honeyamp_core::store::PlaylistError::Stale | honeyamp_core::store::PlaylistError::NotFound => {
                tr("playlist-stale").to_owned()
            }
            _ => e.to_string(),
        })
    }
}

impl Board {
    fn tile(&self, index: usize) -> Option<&Playlist> {
        self.lists.get(*self.visible.get(index)?)
    }
    fn current(&self) -> Option<&Playlist> {
        self.editor.as_ref().map(|e| &e.playlist).or_else(|| self.tile(self.cursor))
    }
    fn select(&mut self, index: usize) {
        self.cursor = index.min(self.visible.len().saturating_sub(1));
        self.editor = None;
        self.order = None;
    }
    fn selected(&self, from: Option<usize>) -> Vec<PlaylistTrack> {
        if let Some(editor) = &self.editor
            && !editor.marks().is_empty()
        {
            return editor
                .marks()
                .iter()
                .filter_map(|&id| editor.entry_index(id))
                .map(|i| editor.playlist.entries[i].track.clone())
                .collect();
        }
        let Some(list) = self.current() else { return vec![] };
        list.entries.iter().skip(from.unwrap_or(0)).map(|entry| entry.track.clone()).collect()
    }
    fn refilter(&mut self) {
        let query = self.filter.trim().to_lowercase();
        self.visible = self
            .lists
            .iter()
            .enumerate()
            .filter(|(_, list)| {
                query.is_empty()
                    || list.summary.name.to_lowercase().contains(&query)
                    || list.entries.iter().any(|entry| {
                        if let PlaylistTrack::Stream(item) = &entry.track {
                            return item.title.to_lowercase().contains(&query)
                                || item.artist.to_lowercase().contains(&query);
                        }
                        let PlaylistTrack::Local(key) = entry.track else { return false };
                        self.catalog.as_ref().and_then(|cat| cat.track_in_album(key)).is_some_and(|(_, track)| {
                            track.title.to_lowercase().contains(&query) || track.artist.to_lowercase().contains(&query)
                        })
                    })
            })
            .map(|(index, _)| index)
            .collect();
        if let Some(editor) = &self.editor {
            let id = editor.playlist.summary.id;
            if let Some((index, list)) =
                self.visible.iter().enumerate().map(|(i, &n)| (i, &self.lists[n])).find(|(_, l)| l.summary.id == id)
            {
                self.cursor = index;
                if editor.playlist.summary.revision != list.summary.revision {
                    let row = editor.cursor;
                    let mut next = Editor::new(list.clone());
                    next.focus(row);
                    self.editor = Some(next);
                    self.order = None;
                }
                return;
            }
        }
        self.select(self.cursor);
    }
}

impl MainWindow {
    pub(super) fn filter_playlists(&mut self, cx: &mut Context<Self>) {
        self.playlists.catalog = player::with(cx, |p, _| p.snapshot()).map(|s| s.catalog);
        self.playlists.refilter();
        let count = (!self.playlists.filter.is_empty()).then_some(self.playlists.visible.len());
        self.title.update(cx, |t, cx| t.set_filter_info(count, None, cx));
        self.visual_cover_ready(cx);
    }

    pub(crate) fn refresh_playlists(&mut self, cx: &mut Context<Self>) {
        if !self.playlists.active || !app::state(cx).config.library.playlists {
            return;
        }
        if self.playlists.saving {
            self.playlists.pending_refresh = true;
            return;
        }
        self.load_playlists(None, cx);
    }

    fn load_playlists(&mut self, dialog: Option<Kind>, cx: &mut Context<Self>) {
        self.playlists.generation += 1;
        let generation = self.playlists.generation;
        let job = cx.background_spawn(async move {
            let mut db = store()?;
            let mut lists = db.playlists(true);
            let all = lists.list().map_err(|e| e.to_string())?;
            all.into_iter().map(|s| lists.get(s.id).map_err(|e| e.to_string())).collect::<Result<Vec<_>, String>>()
        });
        let handle = self.window_handle;
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = handle.update(cx, |_, window, cx| {
                let _ = this.update(cx, |this, cx| {
                    if this.playlists.generation != generation || !app::state(cx).config.library.playlists {
                        return;
                    }
                    match result {
                        Ok(lists) => {
                            this.playlists.lists = lists;
                            if this.playlists.active {
                                this.filter_playlists(cx);
                            }
                            if let Some(kind) = dialog
                                && this.settings.is_none()
                                && this.welcome.is_none()
                            {
                                this.open_playlist_dialog(kind, window, cx);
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
        let job = cx.background_spawn(async move { (change.write(), change) });
        cx.spawn(async move |this, cx| {
            let (result, change) = job.await;
            let _ = this.update(cx, |this, cx| {
                this.playlists.saving = false;
                if !app::state(cx).config.library.playlists {
                    return;
                }
                match result {
                    Ok(Some(updated)) => {
                        let id = updated.summary.id;
                        let create = matches!(change, Change::Create(..));
                        if let Change::Edit(s, edit) = change {
                            if let Some(editor) = &mut this.playlists.editor
                                && editor.playlist.summary == s
                            {
                                editor.apply(edit, updated.clone());
                            }
                        } else if matches!(change, Change::Append(..) | Change::Create(..))
                            && !updated.entries.is_empty()
                        {
                            this.grid.update(cx, |g, cx| g.clear_visual(cx));
                            if let Some(editor) = &mut this.playlists.editor {
                                editor.clear();
                            }
                            this.playlists.order = None;
                            this.show_feedback(ToastText::Note(tr("playlist-added").into()), cx);
                        }
                        if let Some(old) = this.playlists.lists.iter_mut().find(|l| l.summary.id == id) {
                            *old = updated
                        } else {
                            this.playlists.lists.push(updated)
                        }
                        if this.playlists.active {
                            if create {
                                this.playlists.select(0);
                            }
                            this.filter_playlists(cx);
                            if create
                                && let Some(index) = this
                                    .playlists
                                    .visible
                                    .iter()
                                    .position(|&i| this.playlists.lists[i].summary.id == id)
                            {
                                this.playlists.cursor = index;
                                this.playlists.editor = this.playlists.tile(index).cloned().map(Editor::new);
                            }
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

    pub(super) fn add_source_to_playlist(&mut self, track: PlaylistTrack, cx: &mut Context<Self>) {
        if app::state(cx).config.library.playlists {
            self.load_playlists(Some(Kind::AddTo(vec![track])), cx);
        }
    }

    pub(super) fn add_picks_to_playlist(&mut self, picks: Vec<Pick>, window: &mut Window, cx: &mut Context<Self>) {
        if !app::state(cx).config.library.playlists {
            self.notify_user(tr("playlist-off").to_owned(), window, cx);
            return;
        }
        if let Some(tracks) = player::with(cx, |p, _| p.playlist_tracks(picks)) {
            self.load_playlists(Some(Kind::AddTo(tracks)), cx);
        } else {
            self.notify_error(tr("playlist-unavailable").to_owned(), cx);
        }
    }
}

impl MainWindow {
    fn playlist_menu(&mut self, row: Option<usize>, position: Point<Pixels>, cx: &mut Context<Self>) {
        let mut items = Vec::new();
        let mut item = |label: &'static str, key: &str, action: Action| {
            let owner = cx.weak_entity();
            items.push(MenuItem::new(tr(label), Some(key.to_string().into()), move |w, cx| {
                let _ = owner.update(cx, |this, cx| this.playlist_action(action.clone(), w, cx));
            }));
        };
        if let Some(i) = row {
            item("playlist-play", "Enter", Action::Play(i));
            item("playlist-mark", "v", Action::Mark(i));
            item("playlist-add", "P", Action::AddTo);
            item("playlist-up", "⇧↑", Action::Move(false));
            item("playlist-down", "⇧↓", Action::Move(true));
            item("playlist-remove", "x", Action::Remove);
        } else {
            item("playlist-play", "p", Action::PlayAll);
            item("playlist-add-tracks", "+", Action::AddTracks);
            item("playlist-rename", "r", Action::Rename);
            item("playlist-delete", "⇧D", Action::Delete);
        }
        self.context_menu = Some(ContextMenu::new(position, items));
        cx.notify();
    }

    fn send_playlist(&mut self, from: Option<usize>, placement: Option<Placement>, cx: &mut Context<Self>) {
        let mut tracks = self.playlists.selected(from);
        if tracks.is_empty() {
            self.notify_error(tr("playlist-empty").to_owned(), cx);
            return;
        }
        if placement.is_some()
            && let Some(e) = &self.playlists.editor
            && e.marks().is_empty()
        {
            tracks = e.playlist.entries.get(e.cursor).map(|t| t.track.clone()).into_iter().collect();
        }
        let Some(catalog) = &self.playlists.catalog else { return };
        self.playlists.playback_request += 1;
        if tracks.iter().any(|t| !matches!(t, PlaylistTrack::Local(_))) {
            let request = self.playlists.playback_request;
            let selected = self.playlists.current().map(|list| list.summary.clone());
            let prepare = crate::api::playlist_resolver(cx);
            let task = cx.background_spawn(async move { prepare(tracks) });
            cx.spawn(async move |this, cx| {
                let result = task.await;
                let _ = this.update(cx, |this, cx| {
                    if this.playlists.playback_request != request
                        || !this.playlists.active
                        || !app::state(cx).config.library.playlists
                        || this.playlists.current().map(|list| &list.summary) != selected.as_ref()
                    {
                        return;
                    }
                    let Some(tracks) = result.filter(|tracks| {
                        tracks.iter().all(|t| match t {
                            PlaylistTrack::Local(key) => {
                                this.playlists.catalog.as_ref().is_some_and(|cat| cat.track(*key).is_some())
                            }
                            PlaylistTrack::Stream(item) => crate::api::stream_available(item, cx),
                            PlaylistTrack::Provider { .. } => false,
                        })
                    }) else {
                        this.notify_error(tr("playlist-missing").to_owned(), cx);
                        return;
                    };
                    player::with(cx, |p, _| {
                        p.source_request(honeyamp_core::player::Request::Playlist(tracks, placement))
                    });
                    if let Some(place) = placement {
                        this.show_feedback(super::feedback::queued(place, None), cx);
                    }
                    if let Some(e) = &mut this.playlists.editor {
                        e.clear();
                    }
                    this.playlists.order = None;
                    this.visual_cover_ready(cx);
                });
            })
            .detach();
            return;
        }
        let mut keys = vec![];
        let mut picks = vec![];
        for track in tracks {
            if let PlaylistTrack::Local(key) = track
                && let Some((index, t)) = catalog.track_in_album(key)
                && let Some(album) = catalog.library().album(t.album)
            {
                keys.push(key);
                picks.push(Pick::AlbumTrack { album: crate::backend::keys::grid_key(&album.key), track: index });
            } else {
                self.notify_error(tr("playlist-missing").to_owned(), cx);
                return;
            }
        }
        if let Some(where_to) = placement {
            if let Err(e) = player::with(cx, |p, cx| p.selection(picks, Some(where_to), cx)) {
                self.notify_error(e.to_string(), cx);
                return;
            }
            self.show_feedback(super::feedback::queued(where_to, None), cx);
        } else {
            player::with(cx, |p, _| p.play_tracks(keys));
        }
        if let Some(e) = &mut self.playlists.editor {
            e.clear();
        }
        self.playlists.order = None;
        self.visual_cover_ready(cx);
    }

    pub(super) fn playlist_action(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        if !app::state(cx).config.library.playlists {
            self.notify_user(tr("playlist-off").to_owned(), window, cx);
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
            Action::Open(i) => {
                let Some(list) = board.tile(i).cloned() else { return };
                board.select(i);
                board.editor = Some(Editor::new(list));
            }
            Action::Close => board.select(board.cursor),
            Action::TileMenu(i, position) => {
                board.select(i);
                self.playlist_menu(None, position, cx);
            }
            Action::Menu(row, position) => {
                if let (Some(row), Some(e)) = (row, &mut board.editor) {
                    e.focus(row);
                }
                self.playlist_menu(row, position, cx);
            }
            Action::PlayTile(i) => {
                board.select(i);
                self.send_playlist(None, None, cx);
            }
            Action::Play(i) => self.send_playlist(Some(i), None, cx),
            Action::PlayAll => self.send_playlist(None, None, cx),
            Action::AddTo => {
                let mut tracks = board.selected(None);
                if let Some(e) = &board.editor
                    && e.marks().is_empty()
                {
                    tracks = e.playlist.entries.get(e.cursor).map(|t| t.track.clone()).into_iter().collect();
                }
                if !tracks.is_empty() {
                    self.open_playlist_dialog(Kind::AddTo(tracks), window, cx);
                }
            }
            Action::Rename | Action::Delete | Action::AddTracks => {
                let Some(s) = board.current().map(|l| l.summary.clone()) else { return };
                let kind = match action {
                    Action::Rename => Kind::Rename(s),
                    Action::Delete => Kind::Delete(s),
                    _ => Kind::AddTracks(s),
                };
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
                    Action::Move(_) if editor.marks().len() > 1 => {
                        self.notify_error(tr("playlist-block").to_owned(), cx)
                    }
                    Action::Focus(i) => editor.focus(i),
                    Action::Mark(i) => {
                        editor.focus(i);
                        editor.toggle();
                    }
                    Action::Range(i) => {
                        editor.range();
                        editor.focus(i);
                    }
                    Action::Clear => {
                        editor.clear();
                        board.order = None;
                    }
                    Action::Order => board.order = (board.order.is_none() && !editor.marks().is_empty()).then_some(0),
                    Action::FocusMark(i) => board.order = Some(i),
                    Action::MoveMark(from, gap) => {
                        editor.move_mark(from, gap);
                        board.order =
                            Some(if gap > from { gap - 1 } else { gap }.min(editor.marks().len().saturating_sub(1)));
                    }
                    Action::RemoveMark(i) => {
                        editor.remove_mark(i);
                        board.order =
                            (!editor.marks().is_empty()).then_some(i.min(editor.marks().len().saturating_sub(1)));
                    }
                    _ => {}
                }
            }
        }
        self.visual_cover_ready(cx);
        cx.notify();
    }

    pub(super) fn playlist_key(
        &mut self,
        stroke: KeyStroke,
        held: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let shift = Modifiers { shift: true, ..Modifiers::NONE };
        let board = &self.playlists;
        let action = match (stroke.modifiers, stroke.key) {
            (Modifiers::NONE, Key::Char('n')) => Action::New,
            (Modifiers::NONE, Key::Char('r')) => Action::Rename,
            (Modifiers::NONE, Key::Char('x') | Key::Delete | Key::Backspace) => match board.order {
                Some(i) => Action::RemoveMark(i),
                None if board.editor.is_some() => Action::Remove,
                None => Action::Delete,
            },
            (m, Key::Char('d')) if m == shift => Action::Delete,
            (m, Key::Char('+')) if m == shift || m == Modifiers::NONE => Action::AddTracks,
            (m, Key::Char('=')) if m == shift => Action::AddTracks,
            (m, Key::Char('z')) if (m.cmd || m.ctrl) && !m.alt && !m.shift => Action::Undo,
            (m, Key::Up | Key::Down) if m == shift => {
                let down = stroke.key == Key::Down;
                if let Some(i) = board.order {
                    Action::MoveMark(i, if down { i + 2 } else { i.saturating_sub(1) })
                } else {
                    Action::Move(down)
                }
            }
            _ => return false,
        };
        if !held || matches!(action, Action::Move(_) | Action::MoveMark(..)) {
            self.playlist_action(action, window, cx);
        }
        true
    }

    pub(super) fn playlist_command(&mut self, cmd: &Command, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let board = &mut self.playlists;
        let row = board.editor.as_ref().map(|e| e.cursor);
        let action = match cmd {
            Command::Open | Command::Activate if board.visible.is_empty() => Action::New,
            Command::Open | Command::Activate
                if board.editor.as_ref().is_some_and(|e| e.playlist.entries.is_empty()) =>
            {
                Action::AddTracks
            }
            Command::Open | Command::Activate => row.map(Action::Play).unwrap_or(Action::Open(board.cursor)),
            Command::PlayAlbum | Command::PlaySelection => Action::PlayAll,
            Command::PlayNext | Command::QueueAdd => {
                self.send_playlist(
                    None,
                    Some(if matches!(cmd, Command::PlayNext) { Placement::Next } else { Placement::End }),
                    cx,
                );
                return true;
            }
            Command::AddToPlaylist => Action::AddTo,
            Command::Visual => Action::Mark(row.unwrap_or_default()),
            Command::VisualRange => Action::Range(row.unwrap_or_default()),
            Command::SelectionOrder => Action::Order,
            Command::Close if board.order.is_some() => Action::Order,
            Command::Close if board.editor.as_ref().is_some_and(|e| !e.marks().is_empty() || e.ranging()) => {
                Action::Clear
            }
            Command::Close if row.is_some() => Action::Close,
            Command::ContextMenu if board.visible.is_empty() => Action::New,
            Command::ContextMenu => {
                Action::Menu(row, point(window.viewport_size().width * 0.45, window.viewport_size().height * 0.4))
            }
            Command::Move(_) | Command::Top | Command::Bottom | Command::Page(_) | Command::HalfPage(_) => {
                let step = if row.is_some() { 1 } else { board.columns.get().max(1) as isize };
                let delta = match cmd {
                    Command::Move(Direction::Left) => -1,
                    Command::Move(Direction::Right) => 1,
                    Command::Move(Direction::Up) => -step,
                    Command::Move(Direction::Down) => step,
                    Command::Top => -isize::MAX,
                    Command::Bottom => isize::MAX,
                    Command::Page(Vertical::Up) | Command::HalfPage(Vertical::Up) => -step * 5,
                    _ => step * 5,
                };
                if let Some(editor) = &mut board.editor {
                    if let Some(i) = board.order {
                        board.order = Some(i.saturating_add_signed(delta).min(editor.marks().len().saturating_sub(1)));
                    } else {
                        editor.step(delta);
                    }
                } else {
                    board.select(board.cursor.saturating_add_signed(delta));
                }
                self.visual_cover_ready(cx);
                return true;
            }
            Command::CopySelection
            | Command::OpenFolder
            | Command::CopyFile
            | Command::CopyOriginal
            | Command::TagNotes
            | Command::GotoCursor(_)
            | Command::RevealCursor => return true,
            _ => return false,
        };
        self.playlist_action(action, window, cx);
        true
    }
}
