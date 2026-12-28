//! Playlist edits are proposals until the store accepts the displayed revision.
use honeyamp_core::store::{Playlist, PlaylistItem, PlaylistTrack};
use std::collections::HashSet;
use std::ops::Range;

#[derive(Clone, Debug)]
pub(crate) struct Editor {
    pub(crate) playlist: Playlist,
    pub(crate) cursor: usize,
    marks: Vec<i64>,
    history: Vec<(usize, Undo)>,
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
        Self { playlist, cursor: 0, marks: Vec::new(), history: Vec::new() }
    }

    pub(super) fn refresh(&mut self, list: &Playlist) {
        if self.playlist.summary == list.summary {
            return;
        }
        // A rename or cover change leaves the same rows on screen. The grid
        // won't emit VisualChanged, and the undo positions are still valid.
        if self.playlist.entries == list.entries {
            self.playlist.summary.clone_from(&list.summary);
            return;
        }
        // An external edit invalidates positional undo. Keep marked copies by ID.
        self.history.clear();
        if !self.marks.is_empty() {
            let remaining: HashSet<_> = list.entries.iter().map(|e| e.id).collect();
            self.marks.retain(|id| remaining.contains(id));
        }
        self.playlist.clone_from(list);
        self.focus(self.cursor);
    }

    pub(crate) fn focus(&mut self, row: usize) {
        self.cursor = row.min(self.playlist.entries.len().saturating_sub(1));
    }

    pub(crate) fn set_marks(&mut self, indices: impl IntoIterator<Item = usize>) {
        let entries = &self.playlist.entries;
        self.marks.clear();
        self.marks.extend(indices.into_iter().filter_map(|row| entries.get(row).map(|entry| entry.id)));
    }

    pub(crate) fn marks(&self) -> &[i64] {
        &self.marks
    }

    pub(super) fn group_at(&self, row: usize) -> bool {
        self.marks.len() > 1 && self.playlist.entries.get(row).is_some_and(|entry| self.marks.contains(&entry.id))
    }

    pub(crate) fn clear(&mut self) {
        self.marks.clear();
    }

    pub(super) fn focus_menu_row(&mut self, row: usize, toggle_mark: bool) -> bool {
        let Some(entry) = self.playlist.entries.get(row) else { return false };
        if !toggle_mark && !self.marks.contains(&entry.id) {
            self.clear();
        }
        self.cursor = row;
        true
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

    pub(super) fn move_block(&self) -> Option<Range<usize>> {
        let entries = &self.playlist.entries;
        if self.marks.is_empty() {
            return Some(self.cursor..self.cursor + 1);
        }
        let marked: HashSet<_> = self.marks.iter().copied().collect();
        let first = entries.iter().position(|entry| marked.contains(&entry.id))?;
        let rows = first..first + marked.len();
        entries.get(rows.clone())?.iter().all(|entry| marked.contains(&entry.id)).then_some(rows)
    }

    /// A right-click outside the marks acts on the clicked copy alone.
    pub(super) fn menu_move_available(&self, row: usize, down: bool) -> bool {
        let Some(entry) = self.playlist.entries.get(row) else { return false };
        let block = if self.marks.contains(&entry.id) {
            // Keep the action that explains why separate marks cannot move together.
            let Some(block) = self.move_block() else { return true };
            block
        } else {
            row..row + 1
        };
        if down { block.end < self.playlist.entries.len() } else { block.start > 0 }
    }

    pub(crate) fn move_rows(&self, down: bool) -> Option<Edit> {
        let block = self.move_block()?;
        let cursor = if block.contains(&self.cursor) { self.cursor } else { block.start };
        if down {
            (block.end < self.playlist.entries.len())
                .then(|| self.rotate(block.start..block.end + 1, block.len(), cursor + 1))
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

    pub(super) fn can_undo(&self) -> bool {
        !self.history.is_empty()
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

    fn radio_mix() -> Playlist {
        use honeyamp_core::net::playback::Remote;
        use honeyamp_plugins::source::StreamMetadata;

        let mut mix = playlist(&[1]);
        let metadata = StreamMetadata {
            liked: None,
            actions: None,
            artwork: None,
            artist_id: None,
            album_id: None,
            year: None,
            disc: None,
            number: None,
            bitrate_kbps: None,
            title: "Radio".into(),
            artist: "Band".into(),
            album: String::new(),
            album_artist: None,
            genre: None,
            extension: "opus".into(),
            duration_ms: 1000,
            sequential: false,
            buffered: false,
        };
        mix.entries[0].track =
            PlaylistTrack::Stream(Remote::from_metadata("source".into(), [0; 32], "1".into(), metadata).into());
        mix
    }

    #[test]
    fn deleting_the_only_match_keeps_undo_without_clearing_a_new_query() {
        use super::super::{Board, FilterOrder};
        for (filter, input, clear) in [("radio", "radio", true), ("mix", "mix", false), ("radio", "band", false)] {
            let mix = radio_mix();
            let mut board = Board {
                active: true,
                lists: vec![mix.clone()],
                filter: filter.into(),
                editor: Some(Editor::new(mix.clone())),
                ..Default::default()
            };
            let edit = board.editor.as_ref().unwrap().delete().unwrap();
            let mut updated = playlist(&[]);
            updated.summary.revision += 1;
            board.editor.as_mut().unwrap().apply(edit, updated.clone());
            assert_eq!(board.reveal_saved(&updated, filter, input), clear);
            assert_eq!(board.filter, if clear { "" } else { filter });
            if filter == input {
                board.lists[0] = updated;
                board.refilter(FilterOrder::Relevance);
                assert_eq!(board.editor.unwrap().undo().unwrap().items, [New(mix.entries[0].track.clone())]);
            }
        }
    }

    #[test]
    fn a_new_playlist_only_clears_the_filter_that_would_hide_it() {
        use super::super::Board;
        let mut board = Board { active: true, filter: "radio".into(), ..Default::default() };
        assert!(!board.reveal_saved(&radio_mix(), "radio", "radio"));
        assert!(!board.reveal_saved(&playlist(&[]), "older", "radio"));
        assert!(board.reveal_saved(&playlist(&[]), "radio", "radio"));
        assert!(board.filter.is_empty());
    }

    #[test]
    fn closing_playlist_controls_cannot_act_on_a_new_editor_or_a_missing_row() {
        use super::super::{AlbumKey, Board};
        let mut board = Board { lists: vec![playlist(&[10, 20])], ..Default::default() };
        assert!(!board.accepts_panel(AlbumKey(1), None));
        assert!(board.open_by_id(1));
        assert!(board.accepts_panel(AlbumKey(1), None));
        assert!(board.accepts_panel(AlbumKey(1), Some(1)));
        assert!(!board.accepts_panel(AlbumKey(1), Some(2)));
        assert!(!board.accepts_panel(AlbumKey(2), Some(1)));
        assert!(!board.accepts_panel(AlbumKey(2), None));
        board.select(0);
        assert!(!board.accepts_panel(AlbumKey(1), Some(0)));
    }

    #[test]
    fn playlist_filter_reuses_storage_and_keeps_contextual_lowercase() {
        use super::super::PlaylistFilter;
        let mut filter = PlaylistFilter::new("  rAdIo ");
        assert!(filter.matches("Midnight RADIO"));
        let capacity = filter.scratch.capacity();
        assert!(!filter.matches("AM"));
        assert!(filter.matches("Radio"));
        assert_eq!(filter.scratch.capacity(), capacity);
        assert!(PlaylistFilter::new("ος").matches("ΟΣ"));
        assert!(PlaylistFilter::new("ёж").matches("ЁЖИК"));
        assert!(PlaylistFilter::new(" ").matches(""));
    }

    #[test]
    fn playlist_names_lead_track_hits_only_in_relevance_order() {
        use super::super::{Board, FilterOrder};
        let mix = radio_mix();
        let mut radio = playlist(&[]);
        radio.summary.name = "Radio favourites".into();
        radio.summary.id = 2;
        let mut board = Board { lists: vec![mix, radio], filter: "radio".into(), ..Default::default() };
        board.refilter(FilterOrder::Relevance);
        assert_eq!(board.visible, [1, 0]);
        board.refilter(FilterOrder::View);
        assert_eq!(board.visible, [0, 1]);
        board.filter.clear();
        board.refilter(FilterOrder::Relevance);
        assert_eq!(board.visible, [0, 1]);
    }

    #[test]
    fn playing_cover_uses_the_new_order_even_when_the_old_filter_hid_it() {
        use super::super::{Board, FilterOrder, Landing};
        let mut first = playlist(&[17]);
        first.summary.name = "Autumn".into();
        let mut second = playlist(&[21]);
        second.summary.name = "Breeze".into();
        second.summary.id = 2;
        for filter in ["autumn", "missing"] {
            let mut board =
                Board { lists: vec![first.clone(), second.clone()], filter: filter.into(), ..Default::default() };
            board.refilter(FilterOrder::View);
            assert!(board.visible.len() < 2);
            board.filter.clear();
            assert!(board.land_on(2, Landing::Cover));
            board.refilter(FilterOrder::View);
            assert_eq!(board.current().unwrap().summary.id, 2);
            assert!(board.editor.is_none());
        }
    }

    #[test]
    fn playing_track_lands_on_the_saved_occurrence_after_reordering() {
        use super::super::{Board, Landing};
        let mut board = Board { lists: vec![playlist(&[8, 17, 42])], ..Default::default() };
        assert!(board.land_on(1, Landing::Track(42)));
        assert_eq!(board.editor.as_ref().unwrap().cursor, 2);
        assert!(!board.land_on(1, Landing::Track(99)));
        assert!(board.land_on(1, Landing::Cover));
        assert_eq!(board.editor.as_ref().unwrap().cursor, 2, "gp keeps the playing list open");
        board.editor = None;
        assert!(board.land_on(1, Landing::Cover));
        assert!(board.editor.is_none(), "gp leaves a closed list closed");
    }

    #[test]
    fn playback_uses_the_suffix_or_the_ordered_selection() {
        let mut list = playlist(&[17, 42, 8]);
        let other = PlaylistTrack::Provider { provider: "source".into(), id: "other".into() };
        list.entries[1].track = other;
        let mut board = super::super::Board { editor: Some(Editor::new(list)), ..Default::default() };
        assert_eq!(board.selected(Some(1)).iter().map(|e| e.id).collect::<Vec<_>>(), [42, 8]);
        board.editor.as_mut().unwrap().set_marks([2, 0, 1]);
        assert_eq!(board.selected(None).iter().map(|e| e.id).collect::<Vec<_>>(), [8, 17, 42]);
    }

    #[test]
    fn a_single_file_command_does_not_target_a_marked_group_or_another_copy() {
        let mut editor = Editor::new(playlist(&[17, 42, 8]));
        editor.set_marks([1]);
        assert!(!editor.group_at(1));
        editor.set_marks([2, 1]);
        assert!(editor.group_at(1));
        assert!(editor.group_at(2));
        assert!(!editor.group_at(0));
        assert!(!editor.group_at(3));
        assert_eq!(editor.marks(), [8, 42]);
    }

    #[test]
    fn clipboard_text_uses_track_metadata_without_the_menu_number_or_playlist_name() {
        let mut mix = radio_mix();
        mix.entries.push(PlaylistEntry { id: 2, track: track() });
        mix.summary.entry_count = mix.entries.len();
        let board = super::super::Board { editor: Some(Editor::new(mix)), ..Default::default() };
        assert_eq!(board.row_text(0).as_deref(), Some("Radio - Band"));
        assert!(board.row_text(1).is_none());
        assert!(board.row_text(2).is_none());
        assert!(board.row_file_key(0).is_none());
    }

    #[test]
    fn menu_targets_the_clicked_occurrence_or_its_marked_group() {
        let mut editor = Editor::new(playlist(&[17, 42, 8]));
        editor.set_marks([0, 1]);
        assert!(!editor.focus_menu_row(3, false));
        assert!(editor.focus_menu_row(2, true));
        assert_eq!(editor.marks(), [17, 42]);
        assert!(editor.focus_menu_row(1, false));
        assert_eq!(editor.delete().unwrap().items, [Existing(8)]);
        assert!(editor.focus_menu_row(2, false));
        assert_eq!(editor.delete().unwrap().items, [Existing(17), Existing(42)]);
        assert_eq!(editor.move_rows(false).unwrap().items, [Existing(17), Existing(8), Existing(42)]);
    }

    #[test]
    fn marks_distinguish_duplicate_tracks_in_grid_selection_order() {
        let mut editor = Editor::new(playlist(&[17, 42, 8]));
        editor.set_marks([2, 0]);
        assert_eq!(editor.marks(), [8, 17]);
        editor.set_marks([1]);
        assert_eq!(editor.marks(), [42]);
        editor.clear();
        assert!(editor.marks().is_empty());
    }

    #[test]
    fn renaming_an_open_list_keeps_marked_copies_and_position_based_undo() {
        use super::super::{Board, FilterOrder};
        let mut editor = Editor::new(playlist(&[17, 42, 8]));
        editor.apply(editor.move_rows(true).unwrap(), playlist(&[42, 17, 8]));
        editor.set_marks([1, 0]);
        editor.focus(2);
        let mut renamed = editor.playlist.clone();
        renamed.summary.name = "Autumn".into();
        renamed.summary.revision += 1;
        let mut board = Board { lists: vec![renamed.clone()], editor: Some(editor), ..Default::default() };
        board.refilter(FilterOrder::View);
        let editor = board.editor.unwrap();
        assert_eq!(editor.playlist, renamed);
        assert_eq!(editor.cursor, 2);
        assert_eq!(editor.marks(), [17, 42]);
        assert_eq!(editor.delete().unwrap().items, [Existing(8)]);
        assert_eq!(editor.undo().unwrap().items, [Existing(17), Existing(42), Existing(8)]);
    }

    #[test]
    fn external_edits_keep_only_surviving_marks_and_drop_stale_undo_positions() {
        let mut editor = Editor::new(playlist(&[17, 42, 8]));
        editor.apply(editor.move_rows(true).unwrap(), playlist(&[42, 17, 8]));
        editor.set_marks([0, 1]);
        editor.focus(2);
        let mut refreshed = playlist(&[17, 8]);
        refreshed.summary.revision += 1;
        editor.refresh(&refreshed);
        assert_eq!(editor.cursor, 1);
        assert_eq!(editor.marks(), [17]);
        assert_eq!(editor.delete().unwrap().items, [Existing(8)]);
        assert!(editor.undo().is_none());
    }

    #[test]
    fn move_hints_use_the_clicked_rows_instead_of_the_keyboard_cursor() {
        let mut editor = Editor::new(playlist(&[17, 42, 8, 24]));
        editor.set_marks([0, 1]);
        editor.focus(2);
        assert!(!editor.menu_move_available(1, false));
        assert!(editor.menu_move_available(1, true));
        assert!(editor.menu_move_available(3, false));
        assert!(!editor.menu_move_available(3, true));
        editor.set_marks([2, 3]);
        assert!(!editor.menu_move_available(2, true));
        assert!(!editor.menu_move_available(0, false));
        editor.set_marks([0, 2]);
        assert!(editor.menu_move_available(0, false), "show the reason for disjoint marks");
    }

    #[test]
    fn only_a_contiguous_block_moves_and_it_keeps_both_orders() {
        let mut editor = Editor::new(playlist(&[1, 2, 3, 4]));
        editor.set_marks([2, 0]);
        assert_eq!(editor.move_block(), None);
        assert!(editor.move_rows(true).is_none());
        assert!(editor.drag(0, 3).is_none());
        editor.set_marks([2, 0, 1]);
        editor.focus(3);
        assert_eq!(editor.move_block(), Some(0..3));
        assert!(editor.move_rows(false).is_none());
        let edit = editor.move_rows(true).unwrap();
        assert_eq!(edit.items, [Existing(4), Existing(1), Existing(2), Existing(3)]);
        editor.apply(edit, playlist(&[4, 1, 2, 3]));
        assert_eq!(editor.cursor, 1);
        assert_eq!(editor.marks(), [3, 1, 2]);
        assert_eq!(editor.move_block(), Some(1..4));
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
        assert_eq!(editor.playlist.entries[editor.cursor].id, 9);
        assert_eq!(editor.undo().unwrap().items, [Existing(9), Existing(2), Existing(3)]);
    }

    #[test]
    fn scattered_deletions_land_on_the_next_survivor_and_restore_in_place() {
        let mut editor = Editor::new(playlist(&[1, 2, 3, 4, 5]));
        editor.set_marks([4, 0, 2]);
        editor.focus(2);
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
        editor.set_marks([0]);
        editor.focus(1);
        assert_eq!(editor.cursor, 0);
        assert!(editor.marks().is_empty());
        assert!(editor.delete().is_none());
        assert!(editor.move_rows(true).is_none());
        assert_eq!(editor.undo().unwrap().items, [New(track())]);
    }
}
