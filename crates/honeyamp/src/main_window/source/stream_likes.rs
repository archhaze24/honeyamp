//! A queue click names the displayed occurrence. Never use the browser cursor
//! to choose a track for a provider action.
use super::{Item, Kind, MainWindow, PlayerRequest, Remote, api, player};
use gpui::{Context, SharedString};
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
        event_context: None,
    }
}

impl MainWindow {
    pub(crate) fn set_stream_likes(&mut self, state: &PlayerState, cx: &mut Context<Self>) {
        let source = api::active_library(cx);
        let actions = source.as_ref().map(|s| api::item_actions(s, cx)).unwrap_or_default();
        let button = |remote: &Remote| {
            let (id, digest) = source.as_ref()?;
            if remote.provider != *id || remote.digest != *digest {
                return None;
            }
            let action = remote.like_action()?;
            let (_, label) = actions.iter().find(|(name, _)| name == action)?;
            Some((remote.liked.unwrap_or(false), SharedString::from(label.clone())))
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
