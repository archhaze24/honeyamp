//! Serialize listens and reads so a fast source switch cannot lose the last play.
use super::{Browser, Item, Kind, Location, Page, Remote, Reply, Request, api};
use honeyamp_core::{paths, queue::EntryId, store::UserStore};
use honeyamp_plugins::{
    Registry,
    source::{Heading, ItemState},
};
use std::sync::{
    OnceLock,
    mpsc::{self, Receiver, Sender},
};

pub(super) const ALL: &str = "\0recent";
const LIMIT: usize = 100;

#[derive(Default)]
pub(super) struct History {
    worker: Option<Sender<Job>>,
    last: Option<(api::SourceId, u64, EntryId, String)>,
    pub session: Option<u64>,
    pub items: Vec<Item>,
}

type Snapshot = (u64, Vec<Item>);
enum Job {
    Read(api::SourceId, Sender<Snapshot>),
    Play(api::SourceId, u64, Box<Item>),
    Update(api::SourceId, u64, String, ItemState),
}

impl Job {
    fn source(&self) -> &api::SourceId {
        match self {
            Self::Read(id, _) | Self::Play(id, ..) | Self::Update(id, ..) => id,
        }
    }
}

fn run(job: Job) -> Option<()> {
    let (source, digest) = job.source();
    let registry = Registry::open(&paths::data_dir()?.join("plugins.sqlite")).ok()?;
    let session = registry.session_epoch(source, *digest).ok()?;
    let db = UserStore::open_with_patience(&paths::user_store_file()?, std::time::Duration::from_millis(250)).ok()?;
    process(&db, job, session)
}

fn process(db: &UserStore, job: Job, session: u64) -> Option<()> {
    let key = format!("ui.listened.{}.{session}", job.source().0);
    let mut items: Vec<Item> = db.setting(&key).ok()?.and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_default();
    match job {
        Job::Read(_, tx) => return tx.send((session, items)).ok(),
        Job::Play(_, expected, item) => {
            if expected != session || !safe(&item) {
                return None;
            }
            insert(&mut items, *item);
        }
        Job::Update(_, expected, id, state) => {
            if expected != session {
                return None;
            }
            items.iter_mut().find(|item| item.id == id)?.apply_state(&state);
        }
    }
    db.set_setting(&key, &serde_json::to_string(&items).ok()?).ok()
}

fn safe(item: &Item) -> bool {
    item.kind == Kind::Track
        && item.radio_cursor.is_none()
        && [Some(&item.id), Some(&item.title), item.subtitle.as_ref(), item.album_id.as_ref(), item.artist_id.as_ref()]
            .into_iter()
            .flatten()
            .all(|v| !v.contains("://"))
}

fn insert(items: &mut Vec<Item>, item: Item) {
    items.retain(|i| i.id != item.id);
    items.insert(0, item);
    items.truncate(LIMIT);
}

impl Location {
    // History retains track identities, never a service grant or a playlist occurrence.
    // The same song can also appear in a different section on the very same page.
    pub(super) fn playlist_item<'a>(&self, item: &'a Item, allow_recent: bool) -> Option<std::borrow::Cow<'a, Item>> {
        use honeyamp_plugins::source::playlist::Edits;
        use std::borrow::Cow;

        if !self.is_history() && !self.recent_tracks().iter().any(|row| std::ptr::eq(row, item)) {
            return item.playlist_edit.as_ref().map(|_| Cow::Borrowed(item));
        }
        if !allow_recent || !item.play || !safe(item) {
            return None;
        }
        let mut row = item.clone();
        row.playlist_edit = Some(Box::new(Edits { add: true, remove: None }));
        Some(Cow::Owned(row))
    }

    fn replace_history_rows(&mut self, items: Vec<Item>) {
        let selected = self.page.items.get(self.cursor);
        let cursor = selected
            .and_then(|row| items.iter().position(|item| item.id == row.id))
            .unwrap_or_else(|| self.cursor.min(items.len().saturating_sub(1)));
        if cursor != self.cursor {
            self.native.reveal_after_layout.set(true);
        }
        self.cursor = cursor;
        self.page.items = items;
    }
}

impl Browser {
    // Keep playback from reordering the list under the pointer. Refresh on return.
    pub(super) fn refresh_history(&mut self) {
        let Some(loc) = self.current.as_mut().filter(|loc| loc.is_history()) else { return };
        let items = &self.listened.items;
        if let Some(hit) = loc.native.filter.as_mut() {
            let Some(original) = self.history.last_mut().filter(|loc| loc.is_history()) else { return };
            if original.page.items == *items {
                return;
            }
            original.replace_history_rows(items.clone());
            let results = hit.rebuild(&original.page);
            loc.replace_history_rows(results);
        } else if loc.page.items != *items {
            loc.replace_history_rows(items.clone());
        } else {
            return;
        }
        self.artwork.invalidate_rows();
    }
}

impl History {
    fn send(&mut self, job: Job) -> Option<()> {
        // A track can start while the window is closed. Queue the next window's
        // read behind that write, just like a source switch in the same window.
        static WORKER: OnceLock<Sender<Job>> = OnceLock::new();
        if self.worker.is_none() && WORKER.get().is_none() {
            let (tx, rx) = mpsc::channel();
            std::thread::Builder::new()
                .name("music-history".into())
                .spawn(move || {
                    for job in rx {
                        run(job);
                    }
                })
                .ok()?;
            let _ = WORKER.set(tx);
        }
        self.worker.as_ref().or_else(|| WORKER.get())?.send(job).ok()
    }

    pub fn clear(&mut self) {
        self.session = None;
        self.items.clear();
    }

    pub fn read(&mut self, id: api::SourceId) -> Option<Receiver<Snapshot>> {
        let (tx, rx) = mpsc::channel();
        self.send(Job::Read(id, tx))?;
        Some(rx)
    }

    pub fn restore(&mut self, snapshot: Snapshot, active: Option<u64>) {
        let (session, mut items) = snapshot;
        if self.session != active {
            self.clear();
        }
        if Some(session) != active {
            return;
        }
        for item in self.items.drain(..).rev() {
            insert(&mut items, item);
        }
        self.session = Some(session);
        self.items = items;
    }

    pub fn heard(&self, remote: &Remote, entry: EntryId) -> bool {
        self.last.as_ref().is_some_and(|((id, digest), epoch, old, track)| {
            *old == entry
                && Some(*epoch) == remote.session
                && id == &remote.provider
                && *digest == remote.digest
                && track == &remote.id
        })
    }

    /// Return whether the selected source's recent tracks changed.
    pub fn play(&mut self, remote: &Remote, entry: EntryId, selected: bool) -> bool {
        let Some(session) = remote.session else { return false };
        // Radio artwork can arrive after playback has already started.
        if self.heard(remote, entry)
            && (!selected
                || remote.artwork.is_none()
                || !self.items.first().is_some_and(|row| row.id == remote.id && row.artwork.is_none()))
        {
            return false;
        }
        let id = (remote.provider.clone(), remote.digest);
        let mut item = super::stream_likes::subject(remote);
        item.open = true;
        item.artwork = remote.artwork.clone();
        self.last = Some((id.clone(), session, entry, item.id.clone()));
        if selected {
            if self.session != Some(session) {
                self.items.clear();
                self.session = Some(session);
            }
            insert(&mut self.items, item.clone());
        }
        self.send(Job::Play(id, session, Box::new(item)));
        selected
    }

    pub fn update(&mut self, source: &api::SourceId, id: &str, state: &ItemState) {
        let Some(item) = self.items.iter_mut().find(|item| item.id == id) else { return };
        item.apply_state(state);
        if let Some(session) = self.session {
            self.send(Job::Update(source.clone(), session, id.to_owned(), state.clone()));
        }
    }

    pub fn page(&self, req: &Request, home: Option<&Page>) -> Option<Reply> {
        if !matches!(req, Request::Detail { id, cursor: None } if id == ALL) {
            return None;
        }
        let title =
            home.and_then(|page| page.recent_title.clone()).unwrap_or_else(|| honeyamp_i18n::tr("app-played").into());
        Some(Reply::Page(Box::new(Page {
            queue_ids: Vec::new(),
            playlist_add_for_queue_ids: false,
            items: self.items.clone(),
            heading: Some(Heading { title, subtitle: None, artwork: None }),
            recent_title: None,
            next_cursor: None,
            subject: None,
            layout: Default::default(),
            sections: Vec::new(),
            components: None,
            links: Vec::new(),
            action_labels: Default::default(),
            liked_collection: false,
            track_columns: false,
            prefetch_albums: false,
            categories: Vec::new(),
            selected_category: None,
            form: None,
        })))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use honeyamp_plugins::source::{Layout, Section};
    use serde_json::json;

    fn remote(id: usize, session: u64) -> Remote {
        let metadata = serde_json::from_value(json!({
            "artist": "Artist", "title": "Night", "album": "Album", "duration_ms": 1000, "extension": "mp3",
            "artwork": "https://example.org/temporary"
        }))
        .unwrap();
        Remote::from_metadata("music".into(), [1; 32], format!("track:{id}"), metadata).in_session(session)
    }

    fn track(id: usize) -> Item {
        serde_json::from_value(json!({"id":format!("track:{id}"),"kind":"track","title":"Night","play":true,
            "artwork":"https://example.org/temporary","event_context":"transient"}))
        .unwrap()
    }

    #[test]
    fn restart_is_scoped_to_the_session_and_rejects_late_plays() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("user.sqlite");
        let db = UserStore::open(&path).unwrap();
        let source = ("music".to_owned(), [1; 32]);
        let play = |id| Job::Play(source.clone(), 7, Box::new(track(id)));
        process(&db, play(1), 7).unwrap();
        process(&db, play(2), 7).unwrap();
        process(&db, play(1), 7).unwrap();
        assert!(process(&db, play(3), 8).is_none());
        drop(db);
        let db = UserStore::open(&path).unwrap();
        let read = |session| {
            let (tx, rx) = mpsc::channel();
            process(&db, Job::Read(source.clone(), tx), session).unwrap();
            rx.recv().unwrap().1
        };
        assert!(read(8).is_empty());
        let items = read(7);
        assert_eq!(items.iter().map(|i| i.id.as_str()).collect::<Vec<_>>(), ["track:1", "track:2"]);
        assert!(items.iter().all(|i| i.artwork.is_none() && i.event_context.is_none()));
        let mut bad = track(5);
        bad.album_id = Some("https://example.org/temporary".into());
        assert!(!safe(&bad));
    }

    #[test]
    fn inactive_plays_survive_switching_sources_but_cannot_follow_a_new_sign_in() {
        let db = UserStore::open(":memory:").unwrap();
        let source = ("music".to_owned(), [1; 32]);
        let (tx, rx) = mpsc::channel();
        let mut history = History { worker: Some(tx), ..Default::default() };
        history.restore((3, vec![track(3)]), Some(3));
        assert!(!history.play(&remote(1, 7), EntryId(1), false));
        assert_eq!(history.items, [track(3)]);
        process(&db, rx.try_recv().unwrap(), 7).unwrap();
        history.clear();
        let snapshot = history.read(source.clone()).unwrap();
        process(&db, rx.try_recv().unwrap(), 7).unwrap();
        history.restore(snapshot.try_recv().unwrap(), Some(7));
        assert_eq!(history.items[0].id, "track:1");

        history.clear();
        assert!(!history.play(&remote(2, 7), EntryId(2), false));
        assert!(process(&db, rx.try_recv().unwrap(), 8).is_none());
        let snapshot = history.read(source).unwrap();
        process(&db, rx.try_recv().unwrap(), 8).unwrap();
        history.restore(snapshot.try_recv().unwrap(), Some(8));
        assert!(history.items.is_empty());
    }

    #[test]
    fn only_a_heard_occurrence_can_add_late_radio_artwork() {
        let (tx, rx) = mpsc::channel();
        let mut history = History { worker: Some(tx), ..Default::default() };
        let entry = EntryId(9);
        let mut first = remote(1, 7);
        first.artwork = None;
        assert!(!history.heard(&first, entry));
        assert!(history.play(&first, entry, true));
        assert!(history.heard(&remote(1, 7), entry));
        assert!(!history.heard(&remote(1, 8), entry));
        assert!(!history.heard(&remote(1, 7), EntryId(10)));
        assert!(!history.heard(&remote(2, 7), entry));
        let mut different_build = remote(1, 7);
        different_build.digest = [2; 32];
        assert!(!history.heard(&different_build, entry));
        assert!(history.play(&remote(1, 7), entry, true));
        assert!(!history.play(&remote(1, 7), entry, true));
        assert_eq!(history.items.len(), 1);
        assert!(history.items[0].artwork.is_some());
        assert_eq!(rx.try_iter().count(), 2);
    }

    #[test]
    fn the_first_play_in_a_new_session_survives_old_and_pending_history_reads() {
        let (tx, _rx) = mpsc::channel();
        let mut history = History { worker: Some(tx), ..Default::default() };
        assert!(history.play(&remote(1, 7), EntryId(1), true));
        assert!(!history.play(&remote(1, 7), EntryId(1), true));
        history.clear();
        history.restore((7, vec![track(2)]), Some(8));
        assert!(history.items.is_empty());
        assert!(history.play(&remote(1, 8), EntryId(1), true));
        history.restore((7, vec![track(2)]), Some(8));
        assert_eq!(history.items.len(), 1);
        assert_eq!(history.items[0].id, "track:1");
        history.restore((8, vec![track(3)]), Some(8));
        assert_eq!(history.items.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), ["track:1", "track:3"]);
    }

    #[test]
    fn a_like_survives_restart_without_moving_the_song_or_crossing_sessions() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("user.sqlite");
        let db = UserStore::open(&path).unwrap();
        let source = ("music".to_owned(), [1; 32]);
        let (tx, rx) = mpsc::channel();
        let mut history = History { worker: Some(tx), session: Some(7), ..Default::default() };
        for id in [1, 2] {
            history.play(&remote(id, 7), EntryId(id as u64), true);
            process(&db, rx.try_recv().unwrap(), 7).unwrap();
        }
        let state = ItemState { liked: true, actions: vec!["unlike".into()] };
        history.update(&source, "track:1", &state);
        assert_eq!(history.items[1].liked, Some(true));
        process(&db, rx.try_recv().unwrap(), 7).unwrap();
        history.session = Some(8);
        history.update(&source, "track:1", &ItemState { liked: false, actions: vec!["like".into()] });
        assert!(process(&db, rx.try_recv().unwrap(), 7).is_none());
        drop(db);
        let db = UserStore::open(&path).unwrap();
        let read = history.read(source).unwrap();
        process(&db, rx.try_recv().unwrap(), 7).unwrap();
        let (_, items) = read.try_recv().unwrap();
        assert_eq!(items[0].id, "track:2");
        assert_eq!(items[1].id, "track:1");
        assert_eq!(super::super::likes::action(&items[1]), Some("unlike"));
    }

    #[test]
    fn returning_to_history_follows_the_selected_track_and_updates_filtered_indices() {
        let mut browser = super::super::tests::browser();
        let request = Request::Detail { id: ALL.into(), cursor: None };
        browser.listened.items = vec![track(1), track(2)];
        let Some(Reply::Page(page)) = browser.listened.page(&request, None) else { panic!() };
        browser.current = Some(Location { request, page: *page, cursor: 1, native: Default::default() });
        browser.swap_tab(0);
        insert(&mut browser.listened.items, track(3));
        browser.swap_tab(1);
        browser.refresh_history();
        let original = browser.current.take().unwrap();
        assert_eq!(original.page.items[0].id, "track:3");
        assert_eq!(original.cursor, 2);

        let mut hit = Box::<super::super::filter::Matches>::default();
        hit.query = "night".into();
        let mut page = original.page.clone();
        page.items = hit.rebuild(&original.page);
        let mut filtered = Location { request: original.request.clone(), page, cursor: 2, native: Default::default() };
        filtered.native.filter = Some(hit);
        browser.push_history(original);
        browser.current = Some(filtered);
        let mut other = track(4);
        other.title = "Morning".into();
        insert(&mut browser.listened.items, other);
        insert(&mut browser.listened.items, track(5));
        browser.refresh_history();
        let loc = browser.current.as_ref().unwrap();
        assert_eq!(loc.page.items[0].id, "track:5");
        assert_eq!(loc.cursor, 3);
        assert_eq!(loc.row_key(loc.cursor).1, Some(4));
        assert_eq!(browser.history[0].page.items[4].id, "track:2");
    }

    #[test]
    fn recent_tracks_start_on_first_paint_and_skip_unchanged_rows() {
        use super::super::stream_likes::RecentReveal;
        use honeyamp_ui::motion::{Clock, Time};

        let mut clock = Clock::new();
        let tracks = [track(1), track(2), track(3)];
        let reveal = RecentReveal::between(&[], &tracks).unwrap();
        assert!(reveal.header);
        assert!(!reveal.includes(0));
        assert!(reveal.includes(1) && reveal.includes(3));
        assert!(!reveal.includes(4));
        assert_eq!(reveal.amount(&clock, Time(5.)), Some(0.));
        let mid = reveal.amount(&clock, Time(5.12)).unwrap();
        assert!((mid - 0.5).abs() < 0.01);
        assert_eq!(reveal.amount(&clock, Time(5.25)), None);

        let mut next = tracks.clone();
        next[1].artwork = None;
        assert!(RecentReveal::between(&tracks, &next).is_none());
        next.swap(0, 1);
        let moved = RecentReveal::between(&tracks, &next).unwrap();
        assert!(!moved.header);
        assert!(moved.includes(1) && moved.includes(2));
        assert!(!moved.includes(3));
        clock.set_reduce_motion(true);
        assert_eq!(moved.amount(&clock, Time(9.)), None);
    }

    #[test]
    fn provider_rows_can_share_the_name_and_tracks_of_the_history_section() {
        let mut page: Page = serde_json::from_value(json!({"recent_title":"Recent","items":[]})).unwrap();
        let mut station = track(0);
        station.kind = Kind::Station;
        page.items = vec![station, track(2)];
        for (start, title) in ["Radio", "Recent"].into_iter().enumerate() {
            page.sections.push(Section { title: title.into(), start, layout: Layout::Rows, liked_collection: false });
        }
        let mut loc = super::super::Location {
            request: Request::Browse { tab: "home".into(), cursor: None },
            page,
            cursor: 1,
            native: Default::default(),
        };
        assert!(loc.recent_tracks().is_empty());
        assert!(loc.track_list(1).is_none());
        let recent = [track(1), track(2)];
        loc.native.recent_count = super::super::stream_likes::add_recent(&mut loc.page, &recent);
        assert_eq!(loc.recent_tracks(), &recent);
        assert_eq!(loc.track_list(2), Some(1..3));
        assert!(loc.track_list(3).is_none());
        assert!(loc.queue_list(Some(1), 2).unwrap().collection.is_some());
        assert!(loc.queue_list(Some(1), 3).unwrap().collection.is_none());
    }

    #[test]
    fn home_shows_five_and_all_opens_the_bounded_list() {
        let mut history = History::default();
        for i in 0..110 {
            insert(&mut history.items, track(i));
        }
        let mut home: Page = serde_json::from_value(json!({"recent_title":"Recent","items":[]})).unwrap();
        let mut station = track(0);
        station.kind = Kind::Station;
        home.items = vec![station, track(0)];
        for (start, title) in ["Radio", "Albums"].into_iter().enumerate() {
            home.sections.push(Section { title: title.into(), start, layout: Layout::Rows, liked_collection: false });
        }
        let count = super::super::stream_likes::add_recent(&mut home, &history.items);
        assert_eq!(count, 5);
        assert_eq!(home.sections[2].start, 6);
        assert_eq!(home.items[1].id, "track:109");
        let req = Request::Detail { id: home.links[0].id.clone(), cursor: None };
        let Some(Reply::Page(all)) = history.page(&req, Some(&home)) else { panic!() };
        assert_eq!(all.items.len(), LIMIT);
        assert_eq!(all.items.last().unwrap().id, "track:10");
        let mut loc = super::super::Location {
            request: Request::Browse { tab: "home".into(), cursor: None },
            page: home,
            cursor: 3,
            native: Default::default(),
        };
        loc.native.recent_count = count;
        assert_eq!(loc.recent_tracks(), &history.items[..5]);
        assert_eq!(loc.track_list(3), Some(1..6));
        let full = super::super::Location { request: req, page: *all, cursor: 3, native: Default::default() };
        assert_eq!(full.track_list(3), Some(0..LIMIT));
        for page in [&loc, &full] {
            let item = &page.page.items[3];
            assert!(page.playlist_item(item, false).is_none());
            let row = page.playlist_item(item, true).unwrap();
            let edits = row.playlist_edit.as_ref().unwrap();
            assert!(edits.add && edits.remove.is_none());
            assert!(item.playlist_edit.is_none());
        }
        loc.page.items[6] = loc.page.items[3].clone();
        assert!(loc.playlist_item(&loc.page.items[6], true).is_none());
        loc.page.items[3].play = false;
        assert!(loc.playlist_item(&loc.page.items[3], true).is_none());
    }
}
