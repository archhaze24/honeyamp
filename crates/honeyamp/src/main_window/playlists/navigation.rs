use super::*;
use honeyamp_ui::album_grid::GridStep;

pub(super) fn f2_renames(keymap: &honeyamp_core::keymap::Keymap, tracks: bool) -> bool {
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
        | Command::CopyFile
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

    pub(in crate::main_window) fn navigation_pick(&self, cx: &App) -> Option<Pick> {
        let grid = self.grid.as_ref()?.read(cx);
        let (_, row) = grid.track_cursor().filter(|_| grid.in_tracks())?;
        let entry = self.editor.as_ref()?.playlist.entries.get(row)?;
        let (album, track) = self.album_position(&entry.track)?;
        Some(Pick::AlbumTrack { album, track })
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
    pub(in crate::main_window) fn playlist_key(
        &mut self,
        stroke: KeyStroke,
        key: &str,
        held: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let shift = Modifiers { shift: true, ..Modifiers::NONE };
        self.playlists.sync_cursor(cx);
        let tracks = self.playlists.in_tracks(cx);
        let order = self.center.read(cx).order_open();
        let action = match (stroke.modifiers, stroke.key) {
            (Modifiers::NONE, Key::Char('n')) => Action::New,
            (Modifiers::NONE, Key::Char('r')) => Action::Rename,
            (Modifiers::NONE, Key::F(2)) if f2_renames(&app::state(cx).config.keymap, tracks) => Action::Rename,
            (Modifiers::NONE, Key::Char('x') | Key::Delete | Key::Backspace) if order => {
                if !held {
                    self.awaiting_key_up = Some(key.to_owned());
                    self.center.update(cx, |c, cx| c.edit_selection_order(None, cx));
                }
                return true;
            }
            (Modifiers::NONE, Key::Char('x') | Key::Delete | Key::Backspace) if tracks => Action::Remove,
            (Modifiers::NONE, Key::Char('x') | Key::Delete | Key::Backspace) => {
                if self.playlists.editor.is_some() {
                    return true;
                }
                Action::Delete
            }
            (m, Key::Char('d')) if m == shift => Action::Delete,
            (m, Key::Char('z')) if (m.cmd || m.ctrl) && !m.alt && !m.shift => Action::Undo,
            (m, Key::Up | Key::Down) if m == shift => {
                if order {
                    return false;
                }
                if !tracks {
                    return true;
                }
                Action::Move(stroke.key == Key::Down)
            }
            _ => return false,
        };
        // A held key that reveals the target must not edit it on auto-repeat.
        if targets_cursor(&action, self.playlists.has_marks())
            && let Some(grid) = &self.playlists.grid
            && grid.update(cx, |g, cx| g.reveal_hidden_cursor(cx))
        {
            self.awaiting_key_up = Some(key.to_owned());
            return true;
        }
        if !held || matches!(action, Action::Move(_)) {
            if matches!(action, Action::Remove | Action::Delete) {
                self.awaiting_key_up = Some(key.to_owned());
            }
            self.playlist_action(action, window, cx);
        }
        true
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
            Command::CopyFile | Command::Download => {
                if let Some(list) = self.playlists.focused_cover(cx)
                    && !crate::file_share::collection::playlist_shortcut(list, *cmd == Command::Download, window, cx)
                {
                    self.playlist_menu(None, menu, cx);
                }
            }
            Command::CopySelection | Command::OpenFolder | Command::CopyOriginal | Command::TagNotes => {}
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
