//! Playlist edits are proposals until the store accepts the displayed revision.
use honeyamp_core::store::{Playlist, PlaylistItem, PlaylistTrack};
use std::collections::HashSet;
use std::ops::Range;

#[derive(Clone, Debug)]
pub(crate) struct Editor {
    pub(crate) playlist: Playlist,
    pub(crate) cursor: usize,
    marks: Vec<i64>,
    range: Option<LiveRange>,
    history: Vec<(usize, Undo)>,
}

#[derive(Clone, Debug)]
struct LiveRange {
    anchor: usize,
    // Earlier picks stay at the front of the play order as the range shrinks.
    earlier: HashSet<i64>,
}

#[derive(Clone, Debug)]
pub(crate) struct Edit {
    pub(crate) items: Vec<PlaylistItem>,
    cursor: usize,
    // None consumes the latest undo record after a successful write.
    inverse: Option<Undo>,
}

// Inverse edits refer to positions in the immediately following revision.
// Undoing a deletion gives each restored occurrence a fresh store ID, which
// all older inverses will pick up from the resulting playlist.
#[derive(Clone, Debug)]
enum Undo {
    Rotate { rows: Range<usize>, left: usize },
    Restore(Vec<(usize, PlaylistTrack)>),
}

/// Insertion lines are numbered before lifting the source row.
fn destination(from: usize, insertion: usize, len: usize) -> Option<usize> {
    if from >= len || insertion > len {
        return None;
    }
    let to = if insertion > from { insertion - 1 } else { insertion };
    (to != from).then_some(to)
}

impl Editor {
    pub(crate) fn new(playlist: Playlist) -> Self {
        Self { playlist, cursor: 0, marks: Vec::new(), range: None, history: Vec::new() }
    }

    pub(crate) fn entry_index(&self, id: i64) -> Option<usize> {
        self.playlist.entries.iter().position(|entry| entry.id == id)
    }

    pub(crate) fn focus(&mut self, row: usize) {
        let entries = &self.playlist.entries;
        self.cursor = row.min(entries.len().saturating_sub(1));
        if let Some(range) = &self.range {
            self.marks.truncate(range.earlier.len());
            let rows = range.anchor.min(self.cursor)..=range.anchor.max(self.cursor);
            self.marks.extend(entries[rows].iter().map(|entry| entry.id).filter(|id| !range.earlier.contains(id)));
        }
    }

    pub(crate) fn step(&mut self, delta: isize) {
        self.focus(self.cursor.saturating_add_signed(delta));
    }

    pub(crate) fn marks(&self) -> &[i64] {
        &self.marks
    }

    pub(crate) fn marked(&self, row: usize) -> Option<usize> {
        let entry = self.playlist.entries.get(row)?;
        self.marks.iter().position(|&id| id == entry.id)
    }

    pub(crate) fn toggle(&mut self) {
        self.range = None;
        if let Some(index) = self.marked(self.cursor) {
            self.marks.remove(index);
        } else if let Some(entry) = self.playlist.entries.get(self.cursor) {
            self.marks.push(entry.id);
        }
    }

    pub(crate) fn ranging(&self) -> bool {
        self.range.is_some()
    }

    pub(crate) fn range(&mut self) {
        if self.range.take().is_none() && !self.playlist.entries.is_empty() {
            self.range = Some(LiveRange { anchor: self.cursor, earlier: self.marks.iter().copied().collect() });
            self.focus(self.cursor);
        }
    }

    pub(crate) fn clear(&mut self) {
        self.range = None;
        self.marks.clear();
    }

    pub(crate) fn move_mark(&mut self, from: usize, insertion: usize) {
        if let Some(to) = destination(from, insertion, self.marks.len()) {
            self.range = None;
            let id = self.marks.remove(from);
            self.marks.insert(to, id);
        }
    }

    pub(crate) fn remove_mark(&mut self, index: usize) {
        if index < self.marks.len() {
            self.range = None;
            self.marks.remove(index);
        }
    }

    fn items(&self) -> Vec<PlaylistItem> {
        self.playlist.entries.iter().map(|entry| PlaylistItem::Existing(entry.id)).collect()
    }

    fn rotate(&self, rows: Range<usize>, left: usize, cursor: usize) -> Edit {
        let mut items = self.items();
        items[rows.clone()].rotate_left(left);
        let inverse = Undo::Rotate { left: rows.len() - left, rows };
        Edit { items, cursor, inverse: Some(inverse) }
    }

    pub(crate) fn move_rows(&self, down: bool) -> Option<Edit> {
        let entries = &self.playlist.entries;
        let block = if self.marks.is_empty() {
            self.cursor..self.cursor + 1
        } else {
            let marked: HashSet<_> = self.marks.iter().copied().collect();
            let first = entries.iter().position(|entry| marked.contains(&entry.id))?;
            let rows = first..first + marked.len();
            if !entries.get(rows.clone())?.iter().all(|entry| marked.contains(&entry.id)) {
                return None;
            }
            rows
        };
        let cursor = if block.contains(&self.cursor) { self.cursor } else { block.start };
        if down {
            (block.end < entries.len()).then(|| self.rotate(block.start..block.end + 1, block.len(), cursor + 1))
        } else {
            (block.start > 0).then(|| self.rotate(block.start - 1..block.end, 1, cursor - 1))
        }
    }

    pub(crate) fn drag(&self, from: usize, insertion: usize) -> Option<Edit> {
        if !self.marks.is_empty() {
            return None;
        }
        let to = destination(from, insertion, self.playlist.entries.len())?;
        Some(if to < from { self.rotate(to..from + 1, from - to, to) } else { self.rotate(from..to + 1, 1, to) })
    }

    pub(crate) fn delete(&self) -> Option<Edit> {
        let mut marked: HashSet<_> = self.marks.iter().copied().collect();
        if marked.is_empty() {
            marked.insert(self.playlist.entries.get(self.cursor)?.id);
        }
        let mut removed = Vec::new();
        let mut items = Vec::new();
        let mut cursor = 0;
        for (row, entry) in self.playlist.entries.iter().enumerate() {
            if marked.contains(&entry.id) {
                removed.push((row, entry.track.clone()));
            } else {
                items.push(PlaylistItem::Existing(entry.id));
                cursor += usize::from(row < self.cursor);
            }
        }
        // The number of earlier survivors points at the same occurrence or
        // its successor. At the end, fall back to the last surviving row.
        cursor = cursor.min(items.len().saturating_sub(1));
        Some(Edit { items, cursor, inverse: Some(Undo::Restore(removed)) })
    }

    pub(crate) fn undo(&self) -> Option<Edit> {
        let (cursor, inverse) = self.history.last()?;
        let mut items = self.items();
        match inverse {
            Undo::Rotate { rows, left } => items[rows.clone()].rotate_left(*left),
            Undo::Restore(removed) => {
                let mut restored = Vec::with_capacity(items.len() + removed.len());
                let mut survivors = items.into_iter();
                for (row, track) in removed {
                    restored.extend(survivors.by_ref().take(row - restored.len()));
                    restored.push(PlaylistItem::New(track.clone()));
                }
                restored.extend(survivors);
                items = restored;
            }
        }
        Some(Edit { items, cursor: *cursor, inverse: None })
    }

    pub(crate) fn apply(&mut self, edit: Edit, updated: Playlist) {
        self.range = None;
        if let Some(inverse) = edit.inverse {
            if matches!(inverse, Undo::Restore(_)) {
                self.marks.clear();
            }
            self.history.push((self.cursor, inverse));
        } else {
            self.history.pop();
            self.marks.clear();
        }
        self.cursor = edit.cursor;
        self.playlist = updated;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use PlaylistItem::{Existing, New};
    use honeyamp_core::store::{PlaylistEntry, PlaylistSummary};

    fn track() -> PlaylistTrack {
        PlaylistTrack::Provider { provider: "source".into(), id: "duplicate".into() }
    }

    fn playlist(ids: &[i64]) -> Playlist {
        Playlist {
            summary: PlaylistSummary { id: 1, name: "Mix".into(), revision: 1, entry_count: ids.len() },
            entries: ids.iter().map(|&id| PlaylistEntry { id, track: track() }).collect(),
        }
    }

    #[test]
    fn reversing_a_range_preserves_earlier_picks_and_play_order() {
        let mut editor = Editor::new(playlist(&[1, 2, 3, 4, 5]));
        editor.focus(4);
        editor.toggle();
        editor.focus(1);
        editor.toggle();
        editor.focus(2);
        editor.range();
        editor.step(-3);
        assert_eq!(editor.marks(), [5, 2, 1, 3]);
        editor.step(4);
        assert_eq!(editor.marks(), [5, 2, 3, 4]);
        editor.range();
        editor.step(-1);
        assert!(!editor.ranging());
        editor.toggle();
        assert_eq!(editor.marks(), [5, 2, 3]);
        editor.move_mark(0, 3);
        editor.remove_mark(1);
        assert_eq!(editor.marks(), [2, 5]);
        assert_eq!(editor.marked(4), Some(1));
        assert_eq!(editor.playlist, playlist(&[1, 2, 3, 4, 5]));
        editor.range();
        editor.clear();
        editor.step(1);
        assert!(editor.marks().is_empty());
        assert!(!editor.ranging());
    }

    #[test]
    fn only_a_contiguous_block_moves_and_it_keeps_both_orders() {
        let mut editor = Editor::new(playlist(&[1, 2, 3, 4]));
        editor.focus(2);
        editor.toggle();
        editor.focus(0);
        editor.toggle();
        assert!(editor.move_rows(true).is_none());
        assert!(editor.drag(0, 3).is_none());
        editor.focus(1);
        editor.toggle();
        editor.focus(3);
        assert!(editor.move_rows(false).is_none());
        let edit = editor.move_rows(true).unwrap();
        assert_eq!(edit.items, [Existing(4), Existing(1), Existing(2), Existing(3)]);
        editor.apply(edit, playlist(&[4, 1, 2, 3]));
        assert_eq!(editor.cursor, 1);
        assert_eq!(editor.marks(), [3, 1, 2]);
        assert!(editor.move_rows(true).is_none());
        assert_eq!(editor.move_rows(false).unwrap().items, editor.undo().unwrap().items);
    }

    #[test]
    fn drag_uses_original_insertion_lines_and_a_failed_write_leaves_no_history() {
        let mut editor = Editor::new(playlist(&[1, 2, 3]));
        assert!(editor.drag(1, 1).is_none());
        assert!(editor.drag(1, 2).is_none());
        assert!(editor.drag(0, 4).is_none());
        assert_eq!(editor.drag(2, 0).unwrap().items, [Existing(3), Existing(1), Existing(2)]);
        assert!(editor.undo().is_none());
        let edit = editor.drag(0, 3).unwrap();
        assert_eq!(edit.items, [Existing(2), Existing(3), Existing(1)]);
        editor.apply(edit, playlist(&[2, 3, 1]));
        assert_eq!(editor.cursor, 2);
        let edit = editor.delete().unwrap();
        editor.apply(edit, playlist(&[2, 3]));
        assert_eq!(editor.cursor, 1);
        let edit = editor.undo().unwrap();
        assert_eq!(edit.items, [Existing(2), Existing(3), New(track())]);
        editor.apply(edit, playlist(&[2, 3, 9]));
        assert_eq!(editor.entry_index(9), Some(editor.cursor));
        assert_eq!(editor.undo().unwrap().items, [Existing(9), Existing(2), Existing(3)]);
    }

    #[test]
    fn scattered_deletions_land_on_the_next_survivor_and_restore_in_place() {
        let mut editor = Editor::new(playlist(&[1, 2, 3, 4, 5]));
        for row in [4, 0, 2] {
            editor.focus(row);
            editor.toggle();
        }
        let edit = editor.delete().unwrap();
        assert_eq!(edit.items, [Existing(2), Existing(4)]);
        editor.apply(edit, playlist(&[2, 4]));
        assert_eq!(editor.cursor, 1);
        assert!(editor.marks().is_empty());
        assert_eq!(editor.undo().unwrap().items, [New(track()), Existing(2), New(track()), Existing(4), New(track())]);
    }

    #[test]
    fn empty_playlist_accepts_only_undo() {
        let mut editor = Editor::new(playlist(&[1]));
        editor.apply(editor.delete().unwrap(), playlist(&[]));
        editor.range();
        editor.toggle();
        editor.step(1);
        assert_eq!(editor.cursor, 0);
        assert!(editor.marks().is_empty());
        assert!(editor.delete().is_none());
        assert!(editor.move_rows(true).is_none());
        assert_eq!(editor.undo().unwrap().items, [New(track())]);
    }
}
