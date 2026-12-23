//! Project the device state into the standard player views without starting a decoder.
use super::{LinkTags, MainWindow, NowPlaying, setup, source::artwork};
use crate::{
    api::{self, external},
    backend::{self, stream_art},
};
use gpui::{AppContext, Context, RenderImage};
use honeyamp_ui::{album_grid::AlbumKey, player_bar::TransportAvailability};
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    sync::Arc,
};

pub(super) struct Display {
    source: api::SourceId,
    state: external::Snapshot,
    cover: Option<Arc<RenderImage>>,
    hero: Option<stream_art::Hero>,
    changed: bool,
    token: Arc<()>,
}

impl Display {
    fn track(&self) -> NowPlaying {
        let s = &self.state;
        let link = |text: &str, id: &Option<String>| {
            id.iter()
                .map(|id| {
                    honeyamp_ui::album_grid::MetaPart::link(
                        text.to_owned(),
                        backend::PlaybackLink::Source(self.source.clone(), id.clone(), None).id(),
                    )
                })
                .collect()
        };
        let mut hash = DefaultHasher::new();
        (&self.source, &s.album_id, &s.album, &s.id).hash(&mut hash);
        NowPlaying {
            seekable: s.duration_ms.is_some(),
            album: AlbumKey(hash.finish()),
            track: 0,
            title: s.title.clone().into(),
            artist: s.artist.clone().into(),
            album_title: s.album.clone().into(),
            album_line: s.album.clone().into(),
            codec: "".into(),
            detail: "".into(),
            duration: s.duration_ms.unwrap_or_default() as f32 / 1000.,
            colors: self.hero.as_ref().and_then(|h| h.colors).unwrap_or_else(|| backend::colors(None, 0)),
            cover: self.cover.clone(),
            hero: self.hero.as_ref().map(|h| h.image.clone()),
            backdrop: self.hero.as_ref().and_then(|h| h.backdrop.clone()),
            pending_palette: false,
            no_gain: false,
            explicit: false,
            group: None,
            artists: link(&s.artist, &s.artist_id),
            album_parts: link(&s.album, &s.album_id),
            tags: LinkTags {
                artist: s.artist.clone(),
                album: s.album.clone(),
                title: s.title.clone(),
                ..Default::default()
            },
        }
    }
}

impl MainWindow {
    pub(crate) fn external_lyrics_key(&self) -> Option<honeyamp_core::library::TrackKey> {
        let display = self.external_playback.as_ref()?;
        Some(honeyamp_core::library::TrackKey::from_source(&display.source.0, display.state.id.as_deref()?))
    }

    pub(super) fn sync_external_playback(&mut self, cx: &mut Context<Self>) {
        let Some(state) = external::snapshot(cx) else {
            self.external_playback = None;
            self.external_time = None;
            return;
        };
        let Some((source, _)) = external::provider(cx) else { return };
        let previous = self.external_playback.as_ref();
        if previous.is_some_and(|p| !p.changed && p.source == *source && p.state == *state) {
            return;
        }
        let new_art = previous.is_none_or(|p| p.source != *source || p.state.artwork_url != state.artwork_url);
        let song_changed = previous.is_none_or(|p| {
            p.source != *source
                || p.state.id != state.id
                || p.state.title != state.title
                || p.state.artist != state.artist
                || p.state.album != state.album
                || p.state.duration_ms != state.duration_ms
        });
        let new_track = new_art || song_changed || previous.is_some_and(|p| p.changed);
        let queue_changed = new_track || previous.is_none_or(|p| p.state.upcoming != state.upcoming);
        let playing_changed = new_track || previous.is_none_or(|p| p.state.playing != state.playing);
        let (source, state) = (source.clone(), state.clone());
        if new_art {
            let token = Arc::new(());
            let cached = self.source.cached_art(&source, &state);
            self.external_playback = Some(Display {
                source: source.clone(),
                state: state.clone(),
                cover: cached.clone(),
                hero: None,
                changed: false,
                token: token.clone(),
            });
            let online = setup::plugin_network(cx);
            if online.allowed() && api::approved_source(&source, cx) {
                let url = state.artwork_url.clone();
                let provider = source.clone();
                let task = cx.background_spawn(async move {
                    let cover = url
                        .as_ref()
                        .and_then(|url| {
                            artwork::fetch_queue(&provider, url, || online.allowed(), online.server(&provider.0))
                                .ok()
                                .flatten()
                        })
                        .or(cached)?;
                    let hero = stream_art::faded_cover(&cover);
                    Some((cover, hero))
                });
                cx.spawn(async move |this, cx| {
                    let Some((cover, hero)) = task.await else { return };
                    let _ = this.update(cx, |this, cx| {
                        if let Some(display) = &mut this.external_playback
                            && Arc::ptr_eq(&display.token, &token)
                            && api::approved_source(&display.source, cx)
                            && setup::plugin_network(cx).allowed()
                        {
                            display.cover = Some(cover);
                            display.hero = hero;
                            display.changed = true;
                            cx.notify();
                        }
                    });
                })
                .detach();
            }
        }
        let display = self.external_playback.as_mut().unwrap();
        display.state = state.clone();
        display.changed = false;
        let cover = display.cover.clone();
        let position = state.position_ms as f32 / 1000.;
        if new_track {
            let now = display.track();
            self.set_transport(TransportAvailability { play: true, previous: true, next: true }, cx);
            self.set_now_playing(Some(now), cx);
            if song_changed {
                self.set_lyrics_fetching(false, cx);
                self.set_lyrics_credit(None, cx);
                self.set_lyrics(Vec::new(), position, false, false, cx);
                if let Some(track) = self.external_lyrics_key()
                    && api::approved_source(&source, cx)
                {
                    crate::player::with(cx, |player, _| {
                        player.source_request(honeyamp_core::player::Request::ExternalLyrics {
                            track,
                            artist: state.artist.clone(),
                            title: state.title.clone(),
                            album: state.album.clone(),
                            duration_ms: state.duration_ms.unwrap_or_default(),
                        })
                    });
                }
            }
            self.player_bar.update(cx, |bar, cx| bar.set_like(None, cx));
        }
        if queue_changed {
            self.set_external_queue(&state, &source, cover, cx);
        }
        if playing_changed {
            self.set_playing(state.playing, cx);
        }
        self.set_position(position, cx);
        if let Some(time) = &self.external_time {
            self.set_queue_remaining(time.remaining(std::time::Duration::from_millis(state.position_ms)), cx);
        }
    }
}
