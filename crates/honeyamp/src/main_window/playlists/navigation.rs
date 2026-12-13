use super::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Control {
    New,
    Play,
    Add,
    Menu,
}

impl Board {
    // An empty grid or panel always has an actionable cursor, including
    // immediately after a refresh or deletion of the last track.
    pub(super) fn control(&self) -> Option<Control> {
        if self.visible.is_empty() {
            Some(Control::New)
        } else if self.editor.as_ref().is_some_and(|e| e.playlist.entries.is_empty()) {
            Some(self.control.unwrap_or(Control::Add))
        } else {
            self.control
        }
    }

    pub(super) fn activate(&self, menu: Point<Pixels>) -> Action {
        match self.control() {
            Some(Control::New) => Action::New,
            Some(Control::Play) => Action::PlayAll,
            Some(Control::Add) => Action::AddTracks,
            Some(Control::Menu) => Action::Menu(None, menu),
            None => self.editor.as_ref().map_or(Action::Open(self.cursor), |e| Action::Play(e.cursor)),
        }
    }

    pub(super) fn navigate(&mut self, cmd: &Command) {
        use Direction::*;
        let cols = self.columns.get().max(1);
        let step = if self.editor.is_some() { 1 } else { cols as isize };
        let delta = match cmd {
            Command::Move(Left) => -1,
            Command::Move(Right) => 1,
            Command::Move(Up) => -step,
            Command::Move(Down) => step,
            Command::Top => -isize::MAX,
            Command::Bottom => isize::MAX,
            Command::Page(Vertical::Up) | Command::HalfPage(Vertical::Up) => -step * 5,
            _ => step * 5,
        };
        let control = self.control();
        if let Some(editor) = &mut self.editor {
            if let Some(i) = self.order {
                self.order = Some(i.saturating_add_signed(delta).min(editor.marks().len().saturating_sub(1)));
                return;
            }
            if let (Some(button), Command::Move(direction)) = (control, cmd) {
                match (button, direction) {
                    (_, Up) => self.select(self.cursor),
                    (_, Down) => self.control = None,
                    (Control::Play, Right) | (Control::Menu, Left) => self.control = Some(Control::Add),
                    (Control::Add, Right) => self.control = Some(Control::Menu),
                    (Control::Add, Left) if !editor.playlist.entries.is_empty() => self.control = Some(Control::Play),
                    _ => {}
                }
            } else if matches!(cmd, Command::Move(Up))
                && editor.cursor == 0
                && editor.marks().is_empty()
                && !editor.ranging()
            {
                self.control = Some(Control::Play);
            } else {
                self.control = None;
                editor.step(delta);
            }
        } else if control == Some(Control::New) && matches!(cmd, Command::Move(_)) {
            if matches!(cmd, Command::Move(Down)) {
                self.control = None;
            }
        } else if matches!(cmd, Command::Move(Up)) && self.cursor < cols {
            self.control = Some(Control::New);
        } else {
            self.select(self.cursor.saturating_add_signed(delta));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Action, Board, Command, Direction, Editor, Playlist, PlaylistSummary, PlaylistTrack, Point};
    use Direction::*;
    use honeyamp_core::store::PlaylistEntry;

    fn board(n: usize) -> Board {
        let list = Playlist {
            summary: PlaylistSummary { id: 1, name: "Mix".into(), revision: 1, entry_count: n },
            entries: (0..n)
                .map(|i| PlaylistEntry {
                    id: i as i64,
                    track: PlaylistTrack::Provider { provider: "source".into(), id: i.to_string() },
                })
                .collect(),
        };
        Board { visible: vec![0], editor: Some(Editor::new(list.clone())), lists: vec![list], ..Board::default() }
    }

    #[test]
    fn empty_editor_reaches_both_buttons_tile_and_creation() {
        let mut b = board(0);
        assert!(matches!(b.activate(Point::default()), Action::AddTracks));
        b.navigate(&Command::Move(Right));
        assert!(matches!(b.activate(Point::default()), Action::Menu(None, _)));
        b.navigate(&Command::Move(Left));
        assert!(matches!(b.activate(Point::default()), Action::AddTracks));
        b.navigate(&Command::Move(Up));
        assert!(matches!(b.activate(Point::default()), Action::Open(0)));
        b.navigate(&Command::Move(Up));
        assert!(matches!(b.activate(Point::default()), Action::New));
        b.navigate(&Command::Move(Up));
        assert!(b.current().is_none());
        b.navigate(&Command::Move(Down));
        assert!(b.current().is_some());
        assert!(matches!(b.activate(Point::default()), Action::Open(0)));
    }

    #[test]
    fn header_returns_to_first_track_and_does_not_interrupt_selection() {
        let mut b = board(3);
        b.navigate(&Command::Move(Up));
        assert!(matches!(b.activate(Point::default()), Action::PlayAll));
        b.navigate(&Command::Move(Right));
        assert!(matches!(b.activate(Point::default()), Action::AddTracks));
        b.navigate(&Command::Move(Down));
        assert!(matches!(b.activate(Point::default()), Action::Play(0)));
        b.editor.as_mut().unwrap().range();
        b.navigate(&Command::Move(Up));
        b.navigate(&Command::Move(Down));
        assert_eq!(b.editor.as_ref().unwrap().marks(), [0, 1]);
        b.order = Some(0);
        b.navigate(&Command::Move(Down));
        assert_eq!(b.order, Some(1));
        assert_eq!(b.control(), None);
    }
}
