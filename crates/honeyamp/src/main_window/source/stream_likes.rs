//! A queue click names the displayed occurrence. Never use the browser cursor
//! to choose a track for a provider action.
use super::{Item, Kind, MainWindow, PlayerRequest, Remote, api, player};
use gpui::Context;
use honeyamp_core::player::PlayerState;
use honeyamp_plugins::source::ItemState;

fn subject(remote: &Remote) -> Item {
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

/// Insert session history only on an opted-in station landing page. Keep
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
    let count = recent.len().min(honeyamp_plugins::source::MAX_ITEMS.saturating_sub(page.items.len()));
    if count == 0 {
        return;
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

impl MainWindow {
    pub(crate) fn remember_stream(&mut self, state: &PlayerState, cx: &mut Context<Self>) {
        if state.playback == honeyamp_core::player::Playback::Playing
            && let Some(remote) = state.now_playing.as_ref().and_then(|now| now.remote.as_deref())
            && self.source.listened.first().is_none_or(|i| i.id != remote.id)
            && api::active_library(cx).is_some_and(|(id, digest)| id == remote.provider && digest == remote.digest)
        {
            let mut item = subject(remote);
            item.open = true;
            item.artwork = remote.artwork.clone();
            self.source.listened.retain(|i| i.id != item.id);
            self.source.listened.insert(0, item);
            self.source.listened.truncate(5);
        }
    }

    pub(crate) fn set_stream_likes(&mut self, state: &PlayerState, cx: &mut Context<Self>) {
        self.remember_stream(state, cx);
        let source = api::active_library(cx);
        let actions = source.as_ref().map(|s| api::item_actions(s, cx)).unwrap_or_default();
        let button = |remote: &Remote| {
            let (id, digest) = source.as_ref()?;
            if remote.provider != *id || remote.digest != *digest {
                return None;
            }
            let action = remote.like_action()?;
            actions.iter().any(|(name, _)| name == action).then_some(remote.liked.unwrap_or(false))
        };
        let playing = state.now_playing.as_ref().and_then(|now| now.remote.as_deref()).and_then(button);
        let likes = if actions.is_empty() {
            Default::default()
        } else {
            state
                .queue
                .albums
                .iter()
                .flat_map(|b| &b.tracks)
                .filter_map(|row| Some((row.entry.0, button(row.remote.as_deref()?)?)))
                .collect()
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
        let Some(remote) = remote else { return false };
        let Some(action) = remote.like_action() else { return false };
        let source = (remote.provider.clone(), remote.digest);
        if api::active_library(cx).as_ref() != Some(&source) {
            return false;
        }
        if let Err(message) = api::subject_action(&source, subject(remote), action, cx) {
            self.notify_error(message, cx);
        }
        true
    }

    pub(crate) fn update_stream_like(
        &mut self,
        source: &api::SourceId,
        id: &str,
        state: &ItemState,
        cx: &mut Context<Self>,
    ) {
        let patch = PlayerRequest::StreamLike(source.clone(), id.to_owned(), state.clone());
        player::with(cx, |p, _| p.source_request(patch));
    }
}
