use super::*;
use honeyamp_ui::album_grid::LikeEvent;

pub(super) fn action(item: &Item) -> Option<&'static str> {
    let action = if item.liked == Some(true) { "unlike" } else { "like" };
    item.actions.as_ref()?.iter().any(|id| id == action).then_some(action)
}

pub(super) fn heart(item: &Item) -> Option<bool> {
    action(item)?;
    Some(item.liked == Some(true))
}

/// A provider may know a song's membership on the way in, but miss a
/// follow-up lookup. Keep the header and its rows on the same action.
pub(super) fn reconcile_subject(subject: &mut Item, rows: &mut [Item], previous: &[Item]) {
    let matches = |item: &Item| item.kind == subject.kind && item.id == subject.id;
    let known = |item: &Item| Some((item.liked?, action(item)));
    let Some((liked, heart)) =
        known(subject).or_else(|| rows.iter().chain(previous).filter(|row| matches(row)).find_map(known))
    else {
        return;
    };
    let update = |item: &mut Item| {
        if item.liked == Some(liked) {
            return;
        }
        item.liked = Some(liked);
        // Keep the row's own menu and never add controls to a read-only item.
        if let Some(actions) = &mut item.actions {
            let mut replace = heart;
            actions.retain_mut(|id| {
                if !matches!(id.as_str(), "like" | "unlike") {
                    return true;
                }
                let Some(next) = replace.take() else { return false };
                *id = next.to_owned();
                true
            });
        }
    };
    for row in rows.iter_mut().filter(|row| matches(row)) {
        update(row);
    }
    update(subject);
}

impl Location {
    pub(super) fn sync_likes(&self, cx: &mut Context<MainWindow>) {
        let update = |grid: &Entity<AlbumGrid>, range: std::ops::Range<usize>, cx: &mut Context<MainWindow>| {
            let mut likes = HashMap::new();
            for i in range.clone() {
                if let Some(heart) = heart(&self.page.items[i]) {
                    likes.insert((AlbumKey(i as u64), None), heart);
                }
            }
            if let Some((key, panel)) = &self.native.panel
                && self.native.grid_for(key.0 as usize) == Some(grid)
            {
                for (i, item) in panel.items.iter().enumerate() {
                    if let Some(heart) = heart(item) {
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
        if !self.source.active || (self.source.busy && !self.source.prefetch) {
            return false;
        }
        self.toggle_like(self.source.action_item(cx).cloned(), cx)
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

    fn song() -> Item {
        serde_json::from_value(json!({"id":"song","kind":"track","title":"Rain","actions":["like","radio"]})).unwrap()
    }

    #[test]
    fn missing_membership_uses_the_previous_heart_without_copying_its_menu() {
        let mut previous = song();
        previous.liked = Some(true);
        previous.actions = Some(vec!["save".into(), "unlike".into()]);
        let mut subject = song();
        let mut rows = vec![song(); 6];
        rows[1].id = "elsewhere".into();
        rows[2].kind = super::Kind::Album;
        rows[3].actions = Some(vec![]);
        rows[4].actions = None;
        let old = rows.clone();
        super::reconcile_subject(&mut subject, &mut rows, &[previous]);
        assert_eq!(action(&subject), Some("unlike"));
        assert_eq!(subject.actions.as_deref().unwrap(), ["unlike", "radio"]);
        assert_eq!(rows[0], subject);
        assert_eq!(rows[5], subject);
        assert_eq!(rows[1..3], old[1..3]);
        assert_eq!(rows[3].actions, Some(vec![]));
        assert_eq!(rows[4].actions, None);
    }

    #[test]
    fn a_new_answer_wins_over_the_previous_page() {
        let mut stale = song();
        stale.liked = Some(true);
        stale.actions = Some(vec!["unlike".into()]);
        let mut row = song();
        row.liked = Some(false);
        let mut subject = song();
        super::reconcile_subject(&mut subject, std::slice::from_mut(&mut row), &[stale.clone()]);
        assert_eq!(subject.liked, Some(false));
        assert_eq!(action(&subject), Some("like"));
        super::reconcile_subject(&mut subject, std::slice::from_mut(&mut stale), &[]);
        assert_eq!(stale.liked, Some(false));
        assert_eq!(action(&stale), Some("like"));
    }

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
