//! Project the device state into the standard player views without starting a decoder.
use super::{LinkTags, MainWindow, NowPlaying};
use crate::{
    api::{self, external},
    backend,
    platform::media,
};
use gpui::{Context, RenderImage};
use honeyamp_ui::{album_grid::AlbumKey, player_bar::TransportAvailability};
use std::{
    hash::{DefaultHasher, Hash, Hasher},
    rc::Rc,
    sync::Arc,
};

pub(super) struct Display {
    source: api::SourceId,
    state: external::Snapshot,
    art: Rc<media::DeviceArt>,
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
            colors: self.art.hero.as_ref().and_then(|h| h.colors).unwrap_or_else(|| backend::colors(None, 0)),
            cover: self.art.cover.clone(),
            hero: self.art.hero.as_ref().map(|h| h.image.clone()),
            backdrop: self.art.hero.as_ref().and_then(|h| h.backdrop.clone()),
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
    pub(crate) fn cached_device_art(
        &self,
        source: &api::SourceId,
        state: &external::Snapshot,
    ) -> Option<Arc<RenderImage>> {
        self.source.cached_art(source, state)
    }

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
        let Some(art) = media::device_art(cx) else { return };
        let previous = self.external_playback.as_ref();
        let new_art = previous.is_none_or(|p| !Rc::ptr_eq(&p.art, &art));
        if !new_art && previous.is_some_and(|p| p.state == *state) {
            return;
        }
        let song_changed = previous.is_none_or(|p| {
            p.source != *source
                || p.state.id != state.id
                || p.state.title != state.title
                || p.state.artist != state.artist
                || p.state.album != state.album
                || p.state.duration_ms != state.duration_ms
        });
        let new_track = new_art || song_changed;
        let queue_changed = new_track
            || previous.is_none_or(|p| {
                p.state.upcoming != state.upcoming
                    || p.state.number != state.number
                    || p.state.disc != state.disc
                    || p.state.year != state.year
            });
        let playing_changed = new_track || previous.is_none_or(|p| p.state.playing != state.playing);
        let (source, state) = (source.clone(), state.clone());
        if previous.is_none_or(|p| {
            p.state.volume != state.volume || p.state.shuffle != state.shuffle || p.state.repeat != state.repeat
        }) {
            self.set_device_controls(&state, cx);
        }
        let cover = art.cover.clone();
        let display = self.external_playback.insert(Display { source: source.clone(), state: state.clone(), art });
        let position = state.position_ms as f32 / 1000.;
        if new_track {
            let now = display.track();
            self.set_transport(TransportAvailability { play: true, previous: true, next: true }, cx);
            self.show_queue_track(Some(now), song_changed, cx);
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
