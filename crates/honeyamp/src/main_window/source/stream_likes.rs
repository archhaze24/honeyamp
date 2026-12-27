//! A queue click names the displayed occurrence. Never use the browser cursor
//! to choose a track for a provider action.
use super::{Item, Kind, MainWindow, PlayerRequest, Remote, api, player};
use gpui::Context;
use honeyamp_core::{
    player::{PlayerState, StreamEvent, StreamPhase},
    queue::EntryId,
};
use honeyamp_plugins::source::ItemState;

pub(super) fn subject(remote: &Remote) -> Item {
    Item {
        kind: Kind::Track,
        id: remote.id.clone(),
        title: remote.title.clone(),
        subtitle: Some(remote.artist.clone()),
        artist_id: remote.artist_id.clone(),
        album_id: remote.album_id.clone(),
        duration_ms: Some(remote.duration_ms),
        disc: remote.disc.map(u32::from),
        number: remote.number.map(u32::from),
        rank: None,
        liked: remote.liked,
        actions: remote.actions.clone(),
        artwork: None,
        open: false,
        play: true,
        radio_cursor: None,
        explicit: remote.explicit,
        queue_metadata: None,
        event_context: None,
    }
}

/// Insert history only on an opted-in station landing page. Keep
/// cached previews and the provider's pagination offsets unchanged.
pub(super) fn add_recent(page: &mut super::Page, recent: &[Item]) {
    let Some(title) = page.recent_title.clone() else { return };
    if page.items.first().is_none_or(|i| i.kind != Kind::Station)
        || page.sections.first().is_none_or(|s| s.start != 0)
        || page.sections.get(1).is_some_and(|s| s.start != 1)
        || page.next_cursor.is_some()
    {
        return;
    }
    let count = recent.len().min(5);
    if count == 0 {
        return;
    }
    if recent.len() > count {
        page.links.push(honeyamp_plugins::source::Tab { id: super::history::ALL.into(), title: title.clone() });
    }
    for section in page.sections.iter_mut().skip(1) {
        section.start += count;
    }
    page.sections.insert(
        1,
        honeyamp_plugins::source::Section { title, start: 1, layout: super::Layout::Rows, liked_collection: false },
    );
    page.items.splice(1..1, recent[..count].iter().cloned());
}

// A song can occur both in history and in a later section. Preserve the occurrence.
fn history_cursor(cursor: usize, old_end: usize, new_end: usize) -> usize {
    if cursor >= old_end { cursor - old_end + new_end } else { cursor.min(new_end - 1) }
}

#[test]
fn history_changes_keep_the_cursor_in_the_original_section() {
    assert_eq!(history_cursor(42, 6, 6), 42);
    assert_eq!(history_cursor(42, 1, 2), 43);
    assert_eq!(history_cursor(42, 6, 3), 39);
    assert_eq!(history_cursor(0, 1, 2), 0);
    assert_eq!(history_cursor(3, 6, 6), 3);
}

// Playing state is optimistic while the provider resolves a URL. Only the
// first advance of audio output confirms that the listener heard the track.
pub(crate) fn stream_started(event: &StreamEvent, cx: &mut gpui::App) {
    if event.kind != StreamPhase::Started || !api::current_stream(&event.item, cx) {
        return;
    }
    if let Some(window) = crate::app::main_window(cx)
        && window.update(cx, |main, _, cx| main.remember_stream(&event.item, event.entry, cx)).is_ok()
    {
        return;
    }
    super::history::History::default().play(&event.item, event.entry, false);
}

impl MainWindow {
    pub(super) fn refresh_recent(&mut self, window: &mut gpui::Window, cx: &mut Context<Self>) {
        self.source.refresh_history();
        let Some(loc) = self.source.current.as_mut() else { return };
        let recent = &self.source.listened.items;
        if loc.page.recent_title.is_none()
            || loc.native.panel.is_some()
            || recent.is_empty()
            || loc.page.next_cursor.is_some()
            || loc.page.items.first().is_none_or(|i| i.kind != Kind::Station)
            || loc.page.items[1..]
                .iter()
                .take(5)
                .take_while(|row| row.kind == Kind::Track)
                .map(|row| (&row.id, &row.artwork))
                .eq(recent.iter().take(5).map(|row| (&row.id, &row.artwork)))
        {
            return;
        }
        let previous_count = loc.page.items.len();
        let mut old_end = 1;
        if loc.page.sections.get(1).is_some_and(|s| Some(&s.title) == loc.page.recent_title.as_ref() && s.start == 1) {
            let end = loc.page.sections.get(2).map_or(loc.page.items.len(), |s| s.start);
            old_end = end;
            loc.page.items.drain(1..end);
            loc.page.sections.remove(1);
            for section in loc.page.sections.iter_mut().skip(1) {
                section.start -= end - 1;
            }
            loc.page.links.retain(|l| l.id != super::history::ALL);
        }
        add_recent(&mut loc.page, recent);
        // A full history shifts covers without changing the visible range.
        self.source.artwork.invalidate_rows();
        loc.cursor = history_cursor(loc.cursor, old_end, 1 + recent.len().min(5));
        if loc.page.items.len() == previous_count {
            return;
        }
        loc.native.sections.clear();
        loc.native.grid = None;
        loc.sync_grids(&self.grid, window, cx);
        loc.native.set_section(loc.cursor, cx);
        if let Some(grid) = &loc.native.grid {
            grid.update(cx, |g, cx| g.select_key(super::AlbumKey(loc.cursor as u64), cx));
        }
    }

    fn remember_stream(&mut self, remote: &Remote, entry: EntryId, cx: &mut Context<Self>) {
        let selected = self
            .source
            .selected
            .as_ref()
            .is_some_and(|(id, digest)| id == &remote.provider && *digest == remote.digest);
        if self.source.listened.play(remote, entry, selected)
            && self.source.current.as_ref().is_some_and(|loc| loc.page.recent_title.is_some())
        {
            let handle = self.window_handle;
            let owner = cx.weak_entity();
            cx.defer(move |cx| {
                let _ = handle.update(cx, |_, window, cx| {
                    let _ = owner.update(cx, |main, cx| {
                        if !main.source.busy {
                            main.refresh_recent(window, cx);
                            main.center.update(cx, |_, cx| cx.notify());
                        }
                    });
                });
            });
        }
    }

    pub(crate) fn set_stream_likes(&mut self, state: &PlayerState, cx: &mut Context<Self>) {
        if let Some(now) = &state.now_playing
            && let Some(remote) = now.remote.as_deref()
            && remote.artwork.is_some()
            && self.source.listened.heard(remote, now.entry)
            && api::current_stream(remote, cx)
        {
            self.remember_stream(remote, now.entry, cx);
        }
        let (playing, likes) = if let Some(action) = api::stream_like_actions(cx) {
            let button = |remote: &Remote| action(remote).map(|_| remote.liked.unwrap_or(false));
            let playing = state.now_playing.as_ref().and_then(|now| now.remote.as_deref()).and_then(button);
            let likes = state
                .queue
                .albums
                .iter()
                .flat_map(|b| &b.tracks)
                .filter_map(|row| Some((row.entry.0, button(row.remote.as_deref()?)?)))
                .collect();
            (playing, likes)
        } else {
            Default::default()
        };
        self.queue.update(cx, |queue, cx| queue.set_likes(likes, cx));
        self.player_bar.update(cx, |bar, cx| bar.set_like(playing, cx));
    }

    pub(crate) fn toggle_stream_like(&mut self, entry: Option<(u64, usize)>, cx: &mut Context<Self>) -> bool {
        let Some(snapshot) = player::with(cx, |p, _| p.snapshot()) else { return false };
        let state = snapshot.state;
        let remote = match entry {
            Some((block, row)) => state
                .queue
                .albums
                .iter()
                .find(|b| b.id.0 == block)
                .and_then(|b| b.tracks.get(row))
                .and_then(|t| t.remote.as_deref()),
            None => state.now_playing.as_ref().and_then(|now| now.remote.as_deref()),
        };
        let Some(remote) = remote.filter(|remote| api::current_stream(remote, cx)) else { return false };
        match api::stream_like(remote, subject(remote), cx) {
            Ok(handled) => handled,
            Err(message) => {
                self.notify_error(message, cx);
                true
            }
        }
    }

    pub(crate) fn update_stream_like(
        &mut self,
        source: &api::SourceId,
        id: &str,
        state: &ItemState,
        cx: &mut Context<Self>,
    ) {
        let Some(session) = api::active_session(source, cx) else { return };
        let patch = PlayerRequest::StreamLike(source.clone(), session, id.to_owned(), state.clone());
        player::with(cx, |p, _| p.source_request(patch));
    }
}
