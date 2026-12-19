use super::*;
use honeyamp_core::{paths, store::UserStore};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
pub(super) struct Position {
    pub source: api::SourceId,
    pub tab: String,
    pub start: String,
    pub local: bool,
    pub cursor: usize,
    pub scroll: f32,
}

impl Position {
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
        let Some(source) = self.selected.clone() else { return };
        let Some(d) = &self.descriptor else { return };
        let local = !self.showing();
        let (current, history) = if local {
            let Some(saved) = self.saved.get(&source.0) else { return };
            (&saved.current, &saved.history)
        } else {
            (&self.current, &self.history)
        };
        let Some(loc) =
            current.iter().chain(history.iter().rev()).find(|loc| matches!(loc.request, Request::Browse { .. }))
        else {
            return;
        };
        let Request::Browse { tab, .. } = &loc.request else { return };
        if !d.tabs.iter().any(|t| t.id == *tab) {
            return;
        }
        let scroll = loc.scroll_offset(cx);
        let Some(first) = d.tabs.first() else { return };
        let position =
            Position { source, start: first.id.clone(), tab: tab.clone(), local, cursor: loc.cursor, scroll };
        if let Ok(value) = serde_json::to_string(&position) {
            player::with(cx, |p, _| p.source_request(PlayerRequest::SaveSourcePlace(value)));
        }
    }

    pub(super) fn restore_position(&mut self, cx: &mut Context<MainWindow>) {
        let Some(loc) = &mut self.current else { return };
        let Some(pos) = self.position.as_ref() else { return };
        if matches!(&loc.request,Request::Browse{tab,..} if tab!=&pos.tab) {
            self.position = None;
            return;
        }
        let scroll = pos.scroll;
        if pos.cursor >= loc.page.items.len() && loc.page.next_cursor.is_some() && pos.cursor < 10000 {
            loc.cursor = loc.page.items.len().saturating_sub(1);
        } else {
            loc.cursor = pos.cursor.min(loc.page.items.len().saturating_sub(1));
            self.position = None;
        }
        loc.native.set_section(loc.cursor, cx);
        if let Some(grid) = &loc.native.grid {
            grid.update(cx, |g, cx| {
                g.select_key(AlbumKey(loc.cursor as u64), cx);
                if loc.page.sections.is_empty() {
                    g.restore_scroll(scroll.max(0.), cx);
                }
            });
        }
        if !loc.page.sections.is_empty() || loc.native.grid.is_none() {
            loc.native.scroll.set_offset(point(px(0.), px(-scroll.max(0.))));
        }
    }
}
