use super::*;
use crate::file_share::collection;
use honeyamp_core::library::TrackKey;
use honeyamp_ui::album_grid::GridStep;
use honeyamp_ui::keyboard_cursor;

// A playlist can include a track missing from the release displayed in the grid.
// Look it up by the same key as playback and the playlist ZIP.
pub(super) fn playlist_file(key: TrackKey, cx: &mut App) -> Option<player::ShareItem> {
    let catalog = player::with(cx, |p, _| p.snapshot())?.catalog;
    player::ShareItem::library_track(catalog.library(), catalog.playlist_track(key)?)
}

pub(in crate::main_window) fn f2_renames(keymap: &honeyamp_core::keymap::Keymap, tracks: bool) -> bool {
    use honeyamp_core::keymap::Context;
    let context = if tracks { Context::Album } else { Context::Grid };
    keymap.allows_fallback(context, KeyStroke::plain(Key::F(2)))
}

fn targets_cursor(action: &Action, marked: bool) -> bool {
    match action {
        Action::Rename | Action::Delete => true,
        Action::Move(_) | Action::Remove => !marked,
        _ => false,
    }
}

fn command_targets_cursor(cmd: &Command, marked: bool) -> bool {
    match cmd {
        Command::Open
        | Command::Activate
        | Command::ContextMenu
        | Command::Visual
        | Command::VisualRange
        | Command::CopySelection
        | Command::OpenFolder
        | Command::CopyOriginal
        | Command::CopyFile
        | Command::TrackWave
        | Command::Download => true,
        Command::PlayNext | Command::QueueAdd | Command::AddToPlaylist => !marked,
        _ => false,
    }
}

impl Board {
    pub(super) fn has_marks(&self) -> bool {
        self.editor.as_ref().is_some_and(|editor| !editor.marks().is_empty())
    }

    pub(in crate::main_window) fn focused_cover(&self, cx: &App) -> Option<&Playlist> {
        let grid = self.grid.as_ref()?.read(cx);
        if grid.in_tracks() || self.has_marks() {
            return None;
        }
        let list = match &self.editor {
            Some(editor) => &editor.playlist,
            None => self.tile(grid.selected())?,
        };
        (grid.selected_key() == Some(AlbumKey(list.summary.id as u64))).then_some(list)
    }

    fn focused_row(&self, cx: &App) -> Option<usize> {
        let grid = self.grid.as_ref()?.read(cx);
        grid.track_cursor().filter(|_| grid.in_tracks()).map(|(_, row)| row)
    }

    pub(super) fn row_track(&self, row: usize) -> Option<&PlaylistTrack> {
        Some(&self.editor.as_ref()?.playlist.entries.get(row)?.track)
    }

    pub(in crate::main_window) fn track_station(
        &self,
        row: Option<usize>,
        cx: &App,
    ) -> Option<crate::api::TrackStation> {
        let row = row.or_else(|| self.focused_row(cx))?;
        if self.editor.as_ref()?.group_at(row) {
            return None;
        }
        let PlaylistTrack::Stream(track) = self.metadata.display(self.row_track(row)?) else { return None };
        crate::api::TrackStation::for_stream(track, cx)
    }

    pub(in crate::main_window) fn file_commands(&self, cx: &App) -> &'static [Command] {
        let Some(row) = self.focused_row(cx) else {
            return self.focused_cover(cx).map_or(&[], |list| collection::playlist_commands(list, cx));
        };
        if self.editor.as_ref().is_some_and(|editor| editor.group_at(row)) {
            return &[];
        }
        if self.row_file_key(row).is_some() {
            &[Command::OpenFolder, Command::CopyFile, Command::CopyOriginal]
        } else if self.row_track(row).and_then(|track| collection::playlist_row(track, cx)).is_some() {
            &[Command::CopyFile, Command::Download]
        } else {
            &[]
        }
    }

    pub(super) fn row_file_key(&self, row: usize) -> Option<TrackKey> {
        let PlaylistTrack::Local(key) = self.row_track(row)? else { return None };
        self.catalog.as_ref()?.playlist_track(*key)?;
        Some(*key)
    }

    pub(in crate::main_window) fn navigation_pick(&self, cx: &App) -> Option<Pick> {
        let (album, track) = self.album_position(self.row_track(self.focused_row(cx)?)?)?;
        Some(Pick::AlbumTrack { album, track })
    }

    pub(super) fn row_text(&self, row: usize) -> Option<String> {
        match self.metadata.display(self.row_track(row)?) {
            PlaylistTrack::Stream(t) => Some(player::named(&t.title, &t.artist, " - ")),
            track @ PlaylistTrack::Local(_) => {
                let (t, _) = self.metadata(track)?;
                Some(player::named(&t.title, &t.artist, " - "))
            }
            PlaylistTrack::Provider { .. } => None,
        }
    }

    pub(in crate::main_window) fn selection_text(&self, cx: &App) -> Option<String> {
        match self.focused_row(cx) {
            Some(row) => self.row_text(row),
            None => Some(self.focused_cover(cx)?.summary.name.clone()),
        }
    }

    pub(in crate::main_window) fn in_tracks(&self, cx: &App) -> bool {
        self.grid.as_ref().is_some_and(|grid| grid.read(cx).in_tracks())
    }
    pub(in crate::main_window) fn clear_marks(&mut self, cx: &mut App) {
        if let Some(editor) = &mut self.editor {
            editor.clear();
        }
        if let Some(grid) = &self.grid {
            grid.update(cx, |g, cx| g.clear_visual(cx));
        }
    }
    pub(in crate::main_window) fn key_focus(&mut self, cx: &App) -> super::super::grid_keys::PlaylistFocus {
        self.sync_cursor(cx);
        super::super::grid_keys::PlaylistFocus {
            target: self.current().map(|list| (list.summary.id, list.summary.revision)),
            row: self.editor.as_ref().filter(|_| self.in_tracks(cx)).map(|e| e.cursor),
            open: self.editor.is_some(),
            can_undo: self.editor.as_ref().is_some_and(Editor::can_undo),
        }
    }

    fn sync_cursor(&mut self, cx: &App) {
        let Some(grid) = &self.grid else { return };
        let g = grid.read(cx);
        self.cursor = g.selected();
        if g.in_tracks()
            && let Some((_, row)) = g.track_cursor()
            && let Some(editor) = &mut self.editor
        {
            editor.focus(row);
        }
    }
}

impl MainWindow {
    fn missing_playlist_file(&mut self, row: usize, cx: &mut Context<Self>) {
        self.notify_error(honeyamp_i18n::format("playlist-file-missing", &[("number", (row + 1).into())]), cx);
    }

    pub(super) fn open_playlist_folder(&mut self, row: usize, cx: &mut Context<Self>) {
        let file = self.playlists.row_file_key(row).and_then(|key| playlist_file(key, cx));
        if let Some(player::ShareItem::Track { path, .. }) = file
            && let Some(parent) = path.parent()
        {
            cx.open_with_system(parent);
        } else {
            self.missing_playlist_file(row, cx);
        }
    }

    pub(in crate::main_window) fn run_playlist_key(
        &mut self,
        action: Action,
        key: Option<&str>,
        held: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A held key that reveals the target must not edit it on auto-repeat.
        if targets_cursor(&action, self.playlists.has_marks())
            && let Some(grid) = &self.playlists.grid
            && grid.update(cx, |g, cx| g.reveal_hidden_cursor(cx))
        {
            keyboard_cursor::show(window, cx);
            self.awaiting_key_up = key.map(str::to_owned);
            return;
        }
        if !held || matches!(action, Action::Move(_)) {
            if matches!(action, Action::Remove | Action::Delete) {
                self.awaiting_key_up = key.map(str::to_owned);
            }
            self.playlist_action(action, window, cx);
        }
    }

    pub(in crate::main_window) fn playlist_command(
        &mut self,
        cmd: &Command,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        use Direction::*;
        let Some(grid) = self.playlists.grid.clone() else { return false };
        self.playlists.sync_cursor(cx);
        if command_targets_cursor(cmd, self.playlists.has_marks())
            && grid.update(cx, |g, cx| g.reveal_hidden_cursor(cx))
        {
            keyboard_cursor::show(window, cx);
            return true;
        }
        let g = grid.read(cx);
        let row = g.track_cursor().filter(|_| g.in_tracks()).map(|(_, i)| i);
        let new = g.selected_key() == Some(view::NEW) && row.is_none();
        let order = self.center.read(cx).order_open();
        let menu = g
            .menu_anchor()
            .unwrap_or_else(|| point(window.viewport_size().width * 0.45, window.viewport_size().height * 0.4));
        match cmd {
            Command::Open | Command::Activate => grid.update(cx, |g, cx| g.activate(cx)),
            Command::PlayAlbum | Command::PlaySelection => self.playlist_action(Action::PlayAll, window, cx),
            Command::PlayNext | Command::QueueAdd => self.send_playlist(
                None,
                false,
                Some(if matches!(cmd, Command::PlayNext) { Placement::Next } else { Placement::End }),
                cx,
            ),
            Command::AddToPlaylist => self.playlist_action(Action::AddTo, window, cx),
            Command::Visual | Command::VisualRange => {
                if row.is_some() && !order {
                    grid.update(cx, |g, cx| g.toggle_visual(*cmd == Command::VisualRange, cx));
                }
            }
            Command::SelectionOrder => {
                self.center.update(cx, |c, cx| c.toggle_selection_order(cx));
            }
            Command::Close if order => {
                self.center.update(cx, |c, cx| c.collapse_selection(cx));
            }
            Command::Close if g.visual_count().is_some() => self.playlists.clear_marks(cx),
            Command::Close if g.open_album().is_some() => self.playlist_action(Action::Close, window, cx),
            Command::ContextMenu => {
                self.playlist_action(if new { Action::New } else { Action::Menu(row, menu) }, window, cx)
            }
            Command::Move(_) | Command::Top | Command::Bottom | Command::Page(_) | Command::HalfPage(_) => {
                let page = g.half_track_page().max(1);
                let delta = match cmd {
                    Command::Move(Up | Left) => -1,
                    Command::Move(_) => 1,
                    Command::Top => -isize::MAX,
                    Command::Bottom => isize::MAX,
                    Command::Page(Vertical::Up) => -2 * page,
                    Command::HalfPage(Vertical::Up) => -page,
                    Command::HalfPage(_) => page,
                    _ => 2 * page,
                };
                if order {
                    self.center.update(cx, |c, cx| c.move_selection_order(delta, cx));
                } else {
                    grid.update(cx, |g, cx| match cmd {
                        Command::Move(Down) if g.in_tracks() => g.move_track(1, cx),
                        Command::Move(Up) if row.is_some_and(|i| i > 0) => g.move_track(-1, cx),
                        Command::Move(Down) if g.open_album().is_some() && g.selected_key() == g.open_album() => {
                            if g.track_cursor().is_some() {
                                g.put_track_cursor(0, cx);
                            } else if g.focus() == honeyamp_ui::album_grid::GridFocus::Tiles {
                                g.step(GridStep::Down, cx);
                            }
                        }
                        Command::Move(direction) => {
                            g.step(
                                match direction {
                                    Up => GridStep::Up,
                                    Down => GridStep::Down,
                                    Left => GridStep::Left,
                                    Right => GridStep::Right,
                                },
                                cx,
                            );
                        }
                        _ if g.in_tracks() => g.move_track(delta, cx),
                        _ if !g.is_empty() => g.select(g.selected().saturating_add_signed(delta).min(g.len() - 1), cx),
                        _ => {}
                    });
                    self.playlists.sync_cursor(cx);
                }
            }
            Command::RevealCursor => grid.update(cx, |g, cx| g.reveal_cursor(cx)),
            Command::CopySelection
            | Command::OpenFolder
            | Command::CopyFile
            | Command::CopyOriginal
            | Command::Download
                if row.is_some_and(|i| self.playlists.editor.as_ref().is_some_and(|e| e.group_at(i))) =>
            {
                self.notify_user(tr("app-single-item").to_owned(), window, cx);
            }
            Command::OpenFolder => {
                if let Some(row) = row
                    && matches!(self.playlists.row_track(row), Some(PlaylistTrack::Local(_)))
                {
                    self.open_playlist_folder(row, cx);
                }
            }
            Command::CopyFile | Command::Download if row.is_none() => {
                if let Some(list) = self.playlists.focused_cover(cx)
                    && let Some(items) = collection::playlist_shortcut(list, *cmd == Command::Download, window, cx)
                {
                    self.choose_download_folder(menu, items, cx);
                }
            }
            Command::CopyFile | Command::CopyOriginal | Command::Download => {
                let Some(i) = row.filter(|_| self.can_copy_at_cursor(window, cx)) else { return true };
                let Some(track) = self.playlists.row_track(i) else { return true };
                match track {
                    PlaylistTrack::Local(key) if *cmd != Command::Download => {
                        if let Some(item) = playlist_file(*key, cx) {
                            crate::file_share::copy_item(Ok(item), *cmd == Command::CopyOriginal, window, cx);
                        } else {
                            self.missing_playlist_file(i, cx);
                        }
                    }
                    PlaylistTrack::Provider { .. } | PlaylistTrack::Stream(_) if *cmd != Command::CopyOriginal => {
                        if let Some((source, id)) = collection::playlist_row(track, cx) {
                            if let Some(items) =
                                collection::row_shortcut(&source, id, *cmd == Command::Download, window, cx)
                            {
                                self.choose_download_folder(menu, items, cx);
                            }
                        } else {
                            self.notify_error(collection::export_unavailable(cx).to_owned(), cx);
                        }
                    }
                    _ => {}
                }
            }
            Command::TagNotes => {}
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::{Action, Command, command_targets_cursor, targets_cursor};

    #[test]
    fn playlist_rename_leaves_custom_function_keys_alone() {
        use honeyamp_core::keymap::{Context, Keymap};
        let mut keys = Keymap::default();
        assert!(super::f2_renames(&keys, false));
        assert!(super::f2_renames(&keys, true));
        keys.fallback(Context::Grid, "<F2>", Command::ContextMenu);
        assert!(!super::f2_renames(&keys, false));
        assert!(super::f2_renames(&keys, true));
    }

    #[test]
    fn keyboard_menus_and_new_marks_must_reveal_their_target_even_with_other_rows_marked() {
        for cmd in [
            Command::ContextMenu,
            Command::Visual,
            Command::VisualRange,
            Command::Activate,
            Command::Open,
            Command::CopySelection,
            Command::CopyOriginal,
            Command::OpenFolder,
            Command::CopyFile,
            Command::Download,
        ] {
            assert!(command_targets_cursor(&cmd, false));
            assert!(command_targets_cursor(&cmd, true));
        }
        for cmd in [Command::PlayNext, Command::QueueAdd, Command::AddToPlaylist] {
            assert!(command_targets_cursor(&cmd, false));
            assert!(!command_targets_cursor(&cmd, true));
        }
        assert!(!command_targets_cursor(&Command::Close, false));
    }

    #[test]
    fn only_explicit_row_marks_let_edits_skip_revealing_the_cursor() {
        for action in [Action::Remove, Action::Move(true), Action::Move(false)] {
            assert!(targets_cursor(&action, false));
            assert!(!targets_cursor(&action, true));
        }
        for marked in [false, true] {
            assert!(targets_cursor(&Action::Delete, marked));
            assert!(!targets_cursor(&Action::Undo, marked));
        }
    }
}
