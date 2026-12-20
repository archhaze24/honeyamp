use super::*;
use honeyamp_core::{paths, store::UserStore};
use serde::{Deserialize, Serialize};

#[derive(Default, Serialize, Deserialize)]
pub(super) struct Position {
    // Only a live refresh can reuse the query still in the title bar.
    #[serde(skip)]
    pub refilter: bool,
    pub session: u64,
    pub detail: Option<String>,
    pub focus: Option<String>,
    pub expanded: Option<String>,
    pub track: Option<usize>,
    pub source: api::SourceId,
    pub tab: String,
    pub start: String,
    pub local: bool,
    pub cursor: usize,
    pub scroll: f32,
}

impl Position {
    fn index(&self, items: &[Item]) -> usize {
        self.focus
            .as_ref()
            .and_then(|id| {
                items
                    .iter()
                    .enumerate()
                    .filter(|(_, item)| item.id == *id)
                    .map(|(i, _)| i)
                    .min_by_key(|i| i.abs_diff(self.cursor))
            })
            .unwrap_or_else(|| self.cursor.min(items.len().saturating_sub(1)))
    }

    pub fn capture(loc: &Location, cx: &App) -> Self {
        let grid = loc.native.grid.as_ref().map(|g| g.read(cx));
        let expanded = grid
            .and_then(AlbumGrid::open_album)
            .and_then(|key| loc.page.items.get(key.0 as usize))
            .filter(|item| matches!(item.kind, Kind::Album | Kind::Playlist) && !item.id.contains("://"))
            .map(|item| item.id.clone());
        Self {
            cursor: loc.cursor,
            scroll: loc.native.restore_offset.get().unwrap_or_else(|| loc.scroll_offset(cx)),
            focus: loc.page.items.get(loc.cursor).filter(|i| !i.id.contains("://")).map(|i| i.id.clone()),
            expanded,
            track: grid.filter(|g| g.in_tracks()).and_then(|g| g.track_cursor()).map(|(_, row)| row),
            ..Default::default()
        }
    }

    pub(super) fn matches(&self, id: &api::SourceId, descriptor: &Descriptor) -> bool {
        &self.source == id
            && descriptor.tabs.first().is_some_and(|t| t.id == self.start)
            && descriptor.tabs.iter().any(|t| t.id == self.tab)
    }

    pub fn load() -> Option<Self> {
        let db =
            UserStore::open_with_patience(&paths::user_store_file()?, std::time::Duration::from_millis(250)).ok()?;
        serde_json::from_str(&db.setting("ui.source_place").ok()??).ok()
    }
}

impl Location {
    pub(super) fn scroll_offset(&self, cx: &App) -> f32 {
        if self.page.sections.is_empty()
            && let Some(grid) = &self.native.grid
        {
            grid.read(cx).scroll_offset()
        } else {
            -f32::from(self.native.scroll.offset().y)
        }
    }
}

impl Browser {
    pub(in crate::main_window) fn in_tracks(&self, cx: &App) -> bool {
        self.current.as_ref().is_some_and(|loc| loc.track_context(cx))
    }

    pub(in crate::main_window) fn save_position(&self, cx: &mut App) {
        if self.position.is_some() {
            return;
        }
        let Some(session) = self.listened.session else { return };
        let Some(source) = self.selected.clone() else { return };
        let Some(d) = &self.descriptor else { return };
        let local = !self.showing();
        let (current, history, tab) = if local {
            let Some(saved) = self.saved.get(&source.0) else { return };
            (&saved.current, &saved.history, &saved.tab)
        } else {
            let Some(tab) = d.tabs.get(self.tab) else { return };
            (&self.current, &self.history, &tab.id)
        };
        let Some(loc) = current.iter().chain(history.iter().rev()).find(|loc| {
            loc.native.filter.is_none()
                && loc.page.form.is_none()
                && match &loc.request {
                    Request::Browse { .. } => true,
                    Request::Detail { id, .. } => !id.contains("://"),
                    _ => false,
                }
        }) else {
            return;
        };
        let detail = match &loc.request {
            Request::Detail { id, .. } => Some(id.clone()),
            _ => None,
        };
        let Some(first) = d.tabs.first() else { return };
        let position = Position {
            source,
            session,
            start: first.id.clone(),
            tab: tab.clone(),
            local,
            detail,
            ..Position::capture(loc, cx)
        };
        if let Ok(value) = serde_json::to_string(&position) {
            player::with(cx, |p, _| p.source_request(PlayerRequest::SaveSourcePlace(value)));
        }
    }

    pub(super) fn restore_position(&mut self, cx: &mut Context<MainWindow>) -> Option<Request> {
        let loc = self.current.as_mut()?;
        let mut pos = self.position.take()?;
        if matches!(&loc.request, Request::Browse { tab, .. } if tab != &pos.tab) {
            return None;
        }
        if let Some(id) = pos.detail.take() {
            if id == history::ALL && loc.page.recent_title.is_none() {
                return None;
            }
            self.position = Some(pos);
            return Some(Request::Detail { id, cursor: None });
        }
        let scroll = pos.scroll;
        if pos.cursor >= loc.page.items.len()
            && pos.cursor < 10000
            && let Some(next) = loc.next()
        {
            self.position = Some(pos);
            return Some(next);
        }
        loc.cursor = pos.index(&loc.page.items);
        loc.native.set_section(loc.cursor, cx);
        if let Some(grid) = &loc.native.grid {
            if let Some(id) = pos.expanded.take()
                && loc.page.items.get(loc.cursor).is_some_and(|item| item.open && item.id == id)
            {
                grid.update(cx, |g, cx| g.select_key(AlbumKey(loc.cursor as u64), cx));
                self.position = Some(pos);
                return Some(Request::Detail { id, cursor: None });
            }
            if let Some(row) = pos.track
                && row < 10000
                && loc.native.panel.as_ref().is_some_and(|(_, page)| row >= page.items.len())
                && let Some(next) = loc.more_tracks()
            {
                self.position = Some(pos);
                return Some(next);
            }
            grid.update(cx, |g, cx| {
                g.select_key(AlbumKey(loc.cursor as u64), cx);
                if let Some(row) = pos.track
                    && let Some((_, panel)) = &loc.native.panel
                {
                    g.put_track_cursor(row.min(panel.items.len().saturating_sub(1)), cx);
                }
                if loc.page.sections.is_empty() {
                    g.restore_scroll(scroll.max(0.), cx);
                }
            });
        }
        if !loc.page.sections.is_empty() || loc.native.grid.is_none() {
            loc.native.reveal_after_layout.set(false);
            loc.native.glide.set(None);
            if !loc.page.sections.is_empty() && loc.native.panel.is_some() {
                loc.native.restore_offset.set(Some(scroll.max(0.)));
            }
            loc.native.scroll.set_offset(point(px(0.), px(-scroll.max(0.))));
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::{Item, Position};

    #[test]
    fn restart_follows_the_nearest_occurrence_after_the_collection_changes() {
        let pos = Position {
            refilter: true,
            session: 31,
            detail: Some("artist:11".into()),
            focus: Some("album:42".into()),
            expanded: Some("album:42".into()),
            track: Some(5),
            cursor: 3,
            scroll: 50.,
            ..Default::default()
        };
        let saved = serde_json::to_string(&pos).unwrap();
        let restored: Position = serde_json::from_str(&saved).unwrap();
        assert!(!restored.refilter);
        let album: Item =
            serde_json::from_value(serde_json::json!({"id":"album:42","title":"Night","kind":"album"})).unwrap();
        let other = Item { id: "album:12".into(), ..album.clone() };
        assert_eq!(restored.index(&[album.clone(), other.clone(), album]), 2);
        assert_eq!(restored.index(&[other]), 0);
        assert_eq!(restored.detail, pos.detail);
        assert_eq!(restored.expanded, pos.expanded);
        assert_eq!(restored.track, pos.track);
        assert_eq!(restored.scroll, pos.scroll);
    }
}
