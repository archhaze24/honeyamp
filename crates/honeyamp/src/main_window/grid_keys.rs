//! Single keys handled by the local grid before it consults the keymap.
//! The shortcut guide must reserve the same keys, even when an edit is unavailable.
use super::{MainWindow, playlists};
use gpui::{App, Context, Window};
use honeyamp_core::keymap::Keymap;
use honeyamp_core::keys::{Key, KeyStroke, Modifiers};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GridShortcut {
    New,
    Rename,
    Delete,
    Remove,
    Undo,
    Move(bool),
    Unmark,
    Reorder(bool),
}

impl GridShortcut {
    pub(super) fn label(self) -> &'static str {
        honeyamp_i18n::tr(match self {
            Self::New => "playlist-new",
            Self::Rename => "playlist-rename",
            Self::Delete => "playlist-delete",
            Self::Remove => "playlist-remove",
            Self::Undo => "playlist-undo",
            Self::Move(false) | Self::Reorder(false) => "playlist-up",
            Self::Move(true) | Self::Reorder(true) => "playlist-down",
            Self::Unmark => "playlist-clear-mark",
        })
    }

    pub(crate) fn scope(self) -> &'static str {
        honeyamp_i18n::tr(match self {
            Self::Unmark | Self::Reorder(_) => "playlist-order",
            _ => "app-playlists",
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct GridKeys {
    pub(super) playlist: Option<PlaylistFocus>,
    pub(super) order: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct PlaylistFocus {
    /// A refresh while help is open must not redirect an edit to another list or row.
    pub target: Option<(i64, i64)>,
    pub row: Option<usize>,
    pub open: bool,
    pub can_undo: bool,
}

impl GridKeys {
    pub(crate) fn enabled(self, shortcut: GridShortcut) -> bool {
        use GridShortcut::*;
        match shortcut {
            Unmark | Reorder(_) => self.order,
            New => self.playlist.is_some(),
            Undo => self.playlist.is_some_and(|p| p.can_undo),
            Rename | Delete => self.playlist.is_some_and(|p| p.target.is_some()),
            Remove | Move(_) => self.playlist.is_some_and(|p| p.row.is_some()),
        }
    }

    pub(super) fn action(self, stroke: KeyStroke, map: &Keymap) -> Option<GridShortcut> {
        use GridShortcut::*;
        let shift = Modifiers { shift: true, ..Modifiers::NONE };
        let down = stroke.key == Key::Down;
        if self.order {
            match (stroke.modifiers, stroke.key) {
                (Modifiers::NONE, Key::Char('x')) => return Some(Unmark),
                (Modifiers::NONE, Key::Delete | Key::Backspace) if self.playlist.is_some() => return Some(Unmark),
                (m, Key::Up | Key::Down) if m == shift => return Some(Reorder(down)),
                _ => {}
            }
        }
        let focus = self.playlist?;
        Some(match (stroke.modifiers, stroke.key) {
            (Modifiers::NONE, Key::Char('n')) => New,
            (Modifiers::NONE, Key::Char('r')) => Rename,
            (Modifiers::NONE, Key::F(2)) if playlists::f2_renames(map, focus.row.is_some()) => Rename,
            (Modifiers::NONE, Key::Char('x') | Key::Delete | Key::Backspace) => {
                if focus.open {
                    Remove
                } else {
                    Delete
                }
            }
            (m, Key::Char('d')) if m == shift => Delete,
            (m, Key::Char('z')) if (m.cmd || m.ctrl) && !m.alt && !m.shift => Undo,
            (m, Key::Up | Key::Down) if m == shift => Move(down),
            _ => return None,
        })
    }

    /// The same action can have several keys. Resolve each in the current grid.
    pub(super) fn bindings(self, map: &Keymap) -> impl Iterator<Item = (KeyStroke, GridShortcut)> {
        let shift = Modifiers { shift: true, ..Modifiers::NONE };
        let ctrl = Modifiers { ctrl: true, ..Modifiers::NONE };
        let cmd = Modifiers { cmd: true, ..Modifiers::NONE };
        use Key::*;
        [
            KeyStroke::plain(Char('n')),
            KeyStroke::plain(Char('r')),
            KeyStroke::plain(F(2)),
            KeyStroke::plain(Char('x')),
            KeyStroke::plain(Delete),
            KeyStroke::plain(Backspace),
            KeyStroke::new(shift, Char('d')),
            KeyStroke::new(if cfg!(target_os = "macos") { cmd } else { ctrl }, Char('z')),
            KeyStroke::new(shift, Up),
            KeyStroke::new(shift, Down),
        ]
        .into_iter()
        .chain(cfg!(target_os = "macos").then_some(KeyStroke::new(ctrl, Char('z'))))
        .filter_map(move |key| Some((key, self.action(key, map)?)))
    }
}

impl MainWindow {
    pub(super) fn grid_keys(&mut self, cx: &App) -> Option<GridKeys> {
        if self.screen_shown || self.welcome.is_some() {
            return None;
        }
        let order = self.center.read(cx).order_open();
        let playlist = match self.browse_screen() {
            super::BrowseScreen::Playlists => Some(self.playlists.key_focus(cx)),
            super::BrowseScreen::Library if order => None,
            _ => return None,
        };
        Some(GridKeys { playlist, order })
    }

    pub(super) fn run_grid_key(
        &mut self,
        shortcut: GridShortcut,
        key: Option<&str>,
        held: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use GridShortcut::*;
        let action = match shortcut {
            Unmark | Reorder(_) => {
                let delta = match shortcut {
                    Reorder(down) => Some(if down { 1 } else { -1 }),
                    _ if held => return,
                    _ => {
                        self.awaiting_key_up = key.map(str::to_owned);
                        None
                    }
                };
                self.center.update(cx, |center, cx| center.edit_selection_order(delta, cx));
                return;
            }
            New => playlists::Action::New,
            Rename => playlists::Action::Rename,
            Delete => playlists::Action::Delete,
            Remove => playlists::Action::Remove,
            Undo => playlists::Action::Undo,
            Move(down) => playlists::Action::Move(down),
        };
        self.run_playlist_key(action, key, held, window, cx);
    }
}
