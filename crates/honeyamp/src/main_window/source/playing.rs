//! Playback identifies a track independently of the keyboard cursor.
use super::{App, Arc, Browser, Context, Kind, Location, MainWindow, Remote, Request, api, player};
use honeyamp_core::{net::playback::QueueList, player::Playback as Status};

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Marker {
    id: String,
    playing: bool,
    origin: Option<(Arc<QueueList>, usize)>,
}

impl Marker {
    pub(super) fn current(browser: &Browser, cx: &mut App) -> Option<Self> {
        let source = browser.selected.as_ref()?;
        let session = api::active_session(source, cx)?;
        // The device owns playback even if the local queue still has a paused track.
        if let Some(owner) = api::external::device_owner(cx) {
            return Self::device(source, session, owner, api::external::snapshot(cx)?);
        }
        let state = player::with(cx, |p, _| p.snapshot())?.state;
        let remote = state.now_playing.as_ref()?.remote.as_deref()?;
        Self::stream(source, session, remote, state.playback)
    }

    fn device(
        source: &api::SourceId,
        session: u64,
        owner: &api::external::DeviceOwner,
        state: &api::external::Snapshot,
    ) -> Option<Self> {
        if &owner.source != source || owner.session != session {
            return None;
        }
        Some(Self { id: state.id.clone()?, playing: state.playing, origin: None })
    }

    fn stream(source: &api::SourceId, session: u64, remote: &Remote, status: Status) -> Option<Self> {
        if status == Status::Stopped
            || remote.provider != source.0
            || remote.digest != source.1
            || remote.session != Some(session)
        {
            return None;
        }
        let origin = remote.queue_origin.clone().filter(|(list, _)| list.session == session);
        Some(Self { id: remote.id.clone(), playing: status == Status::Playing, origin })
    }

    fn row(&self, loc: &Location, history: &[Location]) -> Option<(usize, bool)> {
        // A filter can hide earlier copies of the song. Count in the original list.
        let filtered = loc.native.filter.is_some();
        let original = if filtered {
            history.last().filter(|old| old.request == loc.request && old.native.revision == loc.native.revision)?
        } else {
            loc
        };
        let panel = original.native.panel.as_ref().filter(|_| filtered);
        let (page, list) = if let Some((key, page)) = panel {
            (page, Some((&original.page.items.get(key.0 as usize)?.id, false)))
        } else {
            let list = match &original.request {
                Request::Browse { tab, .. } => Some((tab, true)),
                Request::Detail { id, .. } => Some((id, false)),
                _ => None,
            };
            (&original.page, list)
        };
        let origin = self.origin.as_ref().filter(|(from, _)| list == Some((&from.id, from.tab)));
        let mut matches =
            page.items.iter().enumerate().filter(|(_, row)| row.kind == Kind::Track && row.play && row.id == self.id);
        let index = if let Some((from, occurrence)) = origin {
            // A song can appear in both Recent and another section of the same page.
            if !page.sections.is_empty() {
                matches
                    .filter(|(i, _)| original.queue_list(Some(from.session), *i).as_ref() == Some(from.as_ref()))
                    .nth(*occurrence)?
                    .0
            } else {
                // A playlist edit can renumber the surviving copies.
                if let Some(ids) = &from.tracks
                    && (matches.clone().nth(1).is_some() || ids.iter().filter(|id| **id == self.id).nth(1).is_some())
                    && page.items.iter().filter(|r| r.play && r.kind == Kind::Track).map(|r| &r.id).ne(ids.iter())
                {
                    return None;
                }
                matches.nth(*occurrence)?.0
            }
        } else {
            // Show All and an artist profile have different list IDs. Only a
            // unique match identifies a row when the origin belongs elsewhere.
            let first = matches.next()?.0;
            if matches.next().is_some() {
                return None;
            }
            first
        };
        let row = if filtered { (0..loc.page.items.len()).find(|&i| loc.row_key(i).1 == Some(index))? } else { index };
        Some((row, self.playing))
    }
}

impl Browser {
    pub(super) fn playing_rows<'a>(&'a self, loc: &'a Location) -> impl Fn(usize) -> Option<bool> + 'a {
        // Scrolling renders only a window of a long list. Resolve duplicates
        // once, and only if a visible row has the right track ID.
        let current = std::cell::OnceCell::new();
        move |index| {
            let marker = self.marker.as_ref()?;
            if loc.page.items.get(index)?.id != marker.id {
                return None;
            }
            let (row, playing) = (*current.get_or_init(|| marker.row(loc, &self.history)))?;
            (row == index).then_some(playing)
        }
    }

    fn update_marker(&mut self, next: Option<Marker>) -> bool {
        if self.marker == next {
            return false;
        }
        let previous = std::mem::replace(&mut self.marker, next);
        let Some(loc) = self.preview.as_ref().or(self.current.as_ref()) else { return false };
        let row = |marker: &Marker| marker.row(loc, &self.history);
        previous.as_ref().and_then(row) != self.marker.as_ref().and_then(row)
    }
}

impl MainWindow {
    pub(in crate::main_window) fn refresh_source_track(&mut self, cx: &mut Context<Self>) {
        if self.source.active && self.source.update_marker(Marker::current(&self.source, cx)) {
            self.center.update(cx, |_, cx| cx.notify());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{
        Item, filter,
        tests::{browser, location},
    };
    use super::{Arc, Kind, Marker, Remote, Request, Status, api};
    use serde_json::json;

    fn track(id: &str) -> Item {
        serde_json::from_value(json!({"id":id,"kind":"track","title":"Night","play":true})).unwrap()
    }

    fn remote(id: &str) -> Remote {
        let metadata = serde_json::from_value(json!({
            "artist":"Sky","album":"Light","title":"Night","duration_ms":1000,"extension":"mp3"
        }))
        .unwrap();
        Remote::from_metadata("one".into(), [1; 32], id.into(), metadata).in_session(1)
    }

    #[test]
    fn the_marker_follows_playback_while_the_cursor_and_like_target_stay_put() {
        let mut b = browser();
        let source = b.selected.clone().unwrap();
        let mut loc = location(1);
        loc.request = Request::Detail { id: "artist".into(), cursor: None };
        loc.page.items = vec![track("a"), track("b"), track("c")];
        loc.page.sections = serde_json::from_value(json!([{"title":"Popular","start":0,"layout":"rows"}])).unwrap();
        let marker = |item: &Remote, status| Marker::stream(&source, 1, item, status);
        b.current = Some(loc);
        assert!(b.update_marker(marker(&remote("b"), Status::Playing)));
        let mut next = remote("c");
        assert!(b.update_marker(marker(&next, Status::Playing)));
        let loc = b.current.as_ref().unwrap();
        assert_eq!(loc.cursor, 1);
        assert_eq!(loc.action_target(loc.page_track()).unwrap().id, "b");
        assert_eq!(b.playing_rows(loc)(1), None);
        assert_eq!(b.playing_rows(loc)(2), Some(true));
        next.liked = Some(true);
        assert!(!b.update_marker(marker(&next, Status::Playing)));
        assert!(b.update_marker(marker(&next, Status::Paused)));
        assert_eq!(b.playing_rows(b.current.as_ref().unwrap())(2), Some(false));
        assert!(b.update_marker(marker(&next, Status::Stopped)));
        assert_eq!(b.playing_rows(b.current.as_ref().unwrap())(2), None);
        assert!(!b.update_marker(marker(&remote("elsewhere"), Status::Playing)));
    }

    #[test]
    fn the_origin_counts_only_playable_copies_in_its_section() {
        let mut loc = location(1);
        loc.request = Request::Detail { id: "artist".into(), cursor: None };
        loc.page.items = vec![track("a"), track("a"), track("a"), track("a"), track("a")];
        loc.page.items[2].play = false;
        loc.page.items[3].kind = Kind::Album;
        loc.page.sections = serde_json::from_value(json!([
            {"title":"Recent","start":0,"layout":"rows"}, {"title":"Popular","start":1,"layout":"rows"}
        ]))
        .unwrap();
        let origin = loc.queue_list(Some(1), 1).unwrap();
        let mut marker = Marker { id: "a".into(), playing: true, origin: Some((Arc::new(origin), 1)) };
        assert_eq!(marker.row(&loc, &[]), Some((4, true)));
        let mut all = location(0);
        all.request = Request::Detail { id: "all".into(), cursor: None };
        all.page.items = vec![track("b"), track("a")];
        assert_eq!(marker.row(&all, &[]), Some((1, true)));
        all.page.items.push(track("a"));
        assert_eq!(marker.row(&all, &[]), None);
        marker.origin = Some((Arc::new(all.queue_list(Some(1), 2).unwrap()), 1));
        all.page.items[2].title = "Dawn".into();
        let mut filtered = location(0);
        filtered.request = all.request.clone();
        let mut hit = Box::<filter::Matches>::default();
        hit.query = "dawn".into();
        filtered.page.items = hit.rebuild(&all.page);
        filtered.native.filter = Some(hit);
        assert_eq!(marker.row(&filtered, &[all]), Some((0, true)));
    }

    #[test]
    fn consecutive_copies_change_the_marker_and_an_edit_cannot_reassign_it() {
        let mut b = browser();
        let mut loc = location(1);
        loc.request = Request::Detail { id: "list".into(), cursor: None };
        loc.page.items = vec![track("a"), track("a")];
        let mut list = loc.queue_list(Some(1), 0).unwrap();
        list.tracks = Some(Arc::from(["a".into(), "a".into()]));
        let list = Arc::new(list);
        let marker = |n| Some(Marker { id: "a".into(), playing: true, origin: Some((list.clone(), n)) });
        b.current = Some(loc);
        assert!(b.update_marker(marker(1)));
        assert!(b.update_marker(marker(0)));
        let mut loc = b.current.take().unwrap();
        assert_eq!(b.playing_rows(&loc)(0), Some(true));
        loc.page.items.remove(0);
        assert_eq!(b.playing_rows(&loc)(0), None);
    }

    #[test]
    fn a_matching_id_requires_the_same_provider_package_and_session_on_both_players() {
        let item = remote("a");
        let owner = api::external::DeviceOwner { source: ("one".into(), [1; 32]), session: 1, chip: 2 };
        let mut state = serde_json::from_value(json!({"id":"a","playing":false,"title":"Night"})).unwrap();
        let other = [(("two".into(), [1; 32]), 1), (("one".into(), [2; 32]), 1), (owner.source.clone(), 2)];
        for (source, session) in other {
            assert!(Marker::stream(&source, session, &item, Status::Playing).is_none());
            assert!(Marker::device(&source, session, &owner, &state).is_none());
        }
        assert_eq!(
            Marker::device(&owner.source, 1, &owner, &state),
            Marker::stream(&owner.source, 1, &item, Status::Paused)
        );
        state.id = None;
        assert!(Marker::device(&owner.source, 1, &owner, &state).is_none());
    }
}
