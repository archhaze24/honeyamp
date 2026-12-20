use super::*;
use honeyamp_ui::album_grid::LikeEvent;

fn action(item: &Item) -> Option<&'static str> {
    let action = if item.liked == Some(true) { "unlike" } else { "like" };
    item.actions.as_ref()?.iter().any(|id| id == action).then_some(action)
}

pub(super) fn heart(item: &Item, page: &Page) -> Option<(bool, SharedString)> {
    let action = action(item)?;
    let label = page.action_labels.get(action).map(String::as_str).unwrap_or(action);
    Some((item.liked == Some(true), label.to_owned().into()))
}

impl Location {
    pub(super) fn sync_likes(&self, cx: &mut Context<MainWindow>) {
        let update = |grid: &Entity<AlbumGrid>, range: std::ops::Range<usize>, cx: &mut Context<MainWindow>| {
            let mut likes = HashMap::new();
            for i in range.clone() {
                if let Some(heart) = heart(&self.page.items[i], &self.page) {
                    likes.insert((AlbumKey(i as u64), None), heart);
                }
            }
            if let Some((key, panel)) = &self.native.panel
                && self.native.grid.as_ref() == Some(grid)
            {
                for (i, item) in panel.items.iter().enumerate() {
                    if let Some(heart) = heart(item, panel) {
                        likes.insert((*key, Some(i)), heart);
                    }
                }
            }
            let favorites = self.page.liked_collection
                || self.page.sections.iter().any(|s| s.start == range.start && s.liked_collection);
            grid.update(cx, |g, cx| g.set_track_likes(likes, favorites, cx));
        };
        if self.native.sections.is_empty() {
            if let Some(grid) = &self.native.grid {
                update(grid, 0..self.page.items.len(), cx);
            }
        } else {
            for (range, grid) in &self.native.sections {
                update(grid, range.clone(), cx);
            }
        }
    }
}

impl MainWindow {
    pub(super) fn source_like_event(&mut self, grid: Entity<AlbumGrid>, event: &LikeEvent, cx: &mut Context<Self>) {
        let Some(loc) = &self.source.current else { return };
        let LikeEvent(key, row) = *event;
        if loc.native.grid_for(key.0 as usize) != Some(&grid) {
            return;
        }
        let item = match row {
            Some(i) => loc.native.panel.as_ref().filter(|(k, _)| *k == key).and_then(|(_, p)| p.items.get(i)),
            None => loc.page.items.get(key.0 as usize),
        };
        self.toggle_like(item.cloned(), cx);
    }

    pub(crate) fn like_source_item(&mut self, cx: &mut Context<Self>) -> bool {
        if self.source.lists || (self.source.busy && !self.source.prefetch) {
            return false;
        }
        let item =
            self.source
                .current
                .as_ref()
                .and_then(|loc| {
                    if loc.native.navigation.is_some() { loc.page.subject.as_deref() } else { loc.focused_item(cx) }
                })
                .cloned();
        self.toggle_like(item, cx)
    }

    fn toggle_like(&mut self, item: Option<Item>, cx: &mut Context<Self>) -> bool {
        if !self.source.active {
            return false;
        }
        let (Some(item), Some(source)) = (item, &self.source.selected) else { return false };
        let Some(action) = action(&item) else { return false };
        if let Err(error) = api::subject_action(source, item, action, cx) {
            self.notify_error(error, cx);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::{Item, action};
    use serde_json::json;

    #[test]
    fn heart_only_runs_the_explicit_action_for_this_state() {
        let mut item: Item = serde_json::from_value(json!({"id":"song","kind":"track","title":"Rain"})).unwrap();
        assert_eq!(action(&item), None);
        item.actions = Some(vec!["like".into(), "unlike".into()]);
        assert_eq!(action(&item), Some("like"));
        item.liked = Some(true);
        assert_eq!(action(&item), Some("unlike"));
        item.actions = Some(vec!["like".into()]);
        assert_eq!(action(&item), None);
    }
}
