use super::columns::{Anchor, TrackView};
use super::*;
use honeyamp_core::{paths, store::UserStore};
use serde::{Deserialize, Serialize};

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct ComponentPosition {
    id: String,
    kind: Kind,
    offset: usize,
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub(super) struct Position {
    // Only a live refresh can reuse the query still in the title bar.
    #[serde(skip)]
    pub refilter: Option<filter::SavedFilter>,
    #[serde(skip)]
    pub restoring_panel: bool,
    pub session: u64,
    pub detail: Option<String>,
    pub focus: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub component: Option<ComponentPosition>,
    pub expanded: Option<String>,
    pub track: Option<usize>,
    pub source: api::SourceId,
    pub tab: String,
    pub start: String,
    pub local: bool,
    pub cursor: usize,
    pub scroll: f32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub track_anchor: Option<Anchor>,
}

impl Position {
    // Load through the selected match before reapplying a live filter.
    fn through(&self, panel: bool) -> Option<usize> {
        let row = if panel { self.track } else { Some(self.cursor) };
        row.max(self.refilter.as_ref().filter(|f| f.panel == panel).map(|f| f.row))
    }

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

    // History and other sections can move a duplicate closer to the saved
    // page index than the occurrence the listener actually selected.
    fn component_index(&self, loc: &Location) -> Option<usize> {
        let target = self.component.as_ref()?;
        let focus = self.focus.as_ref()?;
        let sections = &loc.page.sections;
        let index = (0..sections.len()).find(|&i| loc.component(i).is_some_and(|c| c.id() == target.id))?;
        let start = sections[index].start;
        let end = sections.get(index + 1).map_or(loc.page.items.len(), |section| section.start);
        (start..end)
            .filter(|&i| loc.page.items[i].kind == target.kind && &loc.page.items[i].id == focus)
            .min_by_key(|i| (i - start).abs_diff(target.offset))
    }

    pub fn capture(loc: &Location, cx: &App) -> Self {
        let grid = loc.native.grid.as_ref().map(|g| g.read(cx));
        let expanded = grid
            .and_then(AlbumGrid::open_album)
            .and_then(|key| loc.page.items.get(key.0 as usize))
            .filter(|item| matches!(item.kind, Kind::Album | Kind::Playlist) && !item.id.contains("://"))
            .map(|item| item.id.clone());
        let scroll = loc.native.restore_offset.get().unwrap_or_else(|| loc.scroll_offset(cx));
        let track_anchor = loc.native.track_rows.then(|| {
            Anchor::capture(scroll, f32::from(loc.native.scroll.bounds().size.height), loc.cursor, loc.columns())
        });
        let section = loc.scroll_index();
        let focus = loc.page.items.get(loc.cursor).filter(|i| !i.id.contains("://"));
        Self {
            cursor: loc.cursor,
            scroll,
            track_anchor,
            component: focus.zip(loc.component(section)).map(|(item, component)| ComponentPosition {
                id: component.id().into(),
                kind: item.kind,
                offset: loc.cursor - loc.page.sections[section].start,
            }),
            focus: focus.map(|i| i.id.clone()),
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

    pub(super) fn load(provider: &str) -> (Option<Self>, Option<TrackView>) {
        let Some(db) = paths::user_store_file()
            .and_then(|path| UserStore::open_with_patience(&path, std::time::Duration::from_millis(250)).ok())
        else {
            return (None, None);
        };
        let view = db.setting(&format!("ui.track_view.{provider}")).ok().flatten();
        let position = db.setting("ui.source_place").ok().flatten().and_then(|s| serde_json::from_str(&s).ok());
        (position, view.as_deref().map(TrackView::parse))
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
        if pos.through(false).is_some_and(|row| row >= loc.page.items.len() && row < 10000)
            && let Some(next) = loc.next()
        {
            self.position = Some(pos);
            return Some(next);
        }
        loc.cursor = pos.component_index(loc).unwrap_or_else(|| pos.index(&loc.page.items));
        if loc.native.track_rows {
            loc.native.track_anchor = pos.track_anchor;
        }
        loc.native.set_section(loc.cursor, cx);
        if let Some(grid) = &loc.native.grid {
            if let Some(id) = pos.expanded.take()
                && loc.page.items.get(loc.cursor).is_some_and(|item| item.open && item.id == id)
            {
                grid.update(cx, |g, cx| g.select_key(AlbumKey(loc.cursor as u64), cx));
                pos.restoring_panel = true;
                self.position = Some(pos);
                return Some(Request::Detail { id, cursor: None });
            }
            if let Some(row) = pos.through(true)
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
    use super::{ComponentPosition, Item, Kind, Location, Position, Reply, Request};
    use serde_json::json;

    #[test]
    fn a_reordered_home_keeps_the_same_occurrence_within_its_component() {
        let request = Request::Browse { tab: "home".into(), cursor: None };
        let song = json!({"kind":"track","id":"t","title":"Echo","play":true});
        let item = json!({"kind":"track","id":"t"});
        let Reply::Page(page) = request
            .reply(json!({
                "items":vec![song;4],
                "sections":[
                    {"start":0,"title":"Mix","layout":"rows"},
                    {"start":2,"title":"Popular","layout":"rows"}
                ],
                "components":[
                    {"type":"rows","id":"mix","items":vec![item.clone();2]},
                    {"type":"rows","id":"popular","items":vec![item;2]}
                ]
            }))
            .unwrap()
        else {
            unreachable!()
        };
        let mut loc = Location { request, page: *page, cursor: 0, native: Default::default() };
        let pos = Position {
            focus: Some("t".into()),
            component: Some(ComponentPosition { id: "popular".into(), offset: 1, kind: Kind::Track }),
            cursor: 1,
            ..Default::default()
        };
        let saved = serde_json::to_string(&pos).unwrap();
        let restored: Position = serde_json::from_str(&saved).unwrap();
        assert_eq!(restored.component_index(&loc), Some(3));
        assert_eq!(restored.index(&loc.page.items), 1);
        loc.page.items[3].kind = Kind::Album;
        assert_eq!(restored.component_index(&loc), Some(2));
        assert!(Position { component: None, ..restored }.component_index(&loc).is_none());
    }

    #[test]
    fn restart_follows_the_nearest_occurrence_after_the_collection_changes() {
        let pos = Position {
            restoring_panel: true,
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
        assert!(!saved.contains("\"component\""));
        let restored: Position = serde_json::from_str(&saved).unwrap();
        assert!(restored.refilter.is_none());
        assert!(!restored.restoring_panel);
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
