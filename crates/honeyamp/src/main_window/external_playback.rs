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
    lyrics: Option<Arc<honeyamp_core::player::ExternalLyrics>>,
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
            seek_mode: honeyamp_ui::waveform::SeekMode::for_track(s.duration_ms.is_some(), false),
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
        let lyrics = external::lyrics(cx);
        let new_lyrics = match (previous.and_then(|p| p.lyrics.as_ref()), lyrics) {
            (Some(old), Some(new)) => !Arc::ptr_eq(old, new),
            (None, None) => false,
            _ => true,
        };
        if !new_art && !new_lyrics && previous.is_some_and(|p| p.state == *state) {
            return;
        }
        let song_changed = previous.is_none_or(|p| p.source != *source || !p.state.same_song(state));
        let new_track = new_art || song_changed;
        let queue_changed = new_track
            || previous.is_none_or(|p| {
                p.state.upcoming != state.upcoming
                    || p.state.number != state.number
                    || p.state.disc != state.disc
                    || p.state.year != state.year
            });
        let playing_changed = new_track || previous.is_none_or(|p| p.state.playing != state.playing);
        let (source, state, lyrics) = (source.clone(), state.clone(), lyrics.cloned());
        if song_changed
            || new_lyrics
            || previous.is_none_or(|p| {
                p.state.volume != state.volume || p.state.shuffle != state.shuffle || p.state.repeat != state.repeat
            })
        {
            self.set_device_controls(&state, cx);
        }
        let cover = art.cover.clone();
        let display = self.external_playback.insert(Display {
            source: source.clone(),
            state: state.clone(),
            art,
            lyrics: lyrics.clone(),
        });
        let position = state.position_ms as f32 / 1000.;
        if new_track {
            let now = display.track();
            self.set_transport(TransportAvailability { play: true, previous: true, next: true }, cx);
            self.show_queue_track(Some(now), song_changed, cx);
            self.player_bar.update(cx, |bar, cx| bar.set_like(None, cx));
        }
        if song_changed || new_lyrics {
            let text = lyrics.as_ref().and_then(|song| song.lyrics.as_deref());
            self.set_lyrics_fetching(
                lyrics.as_ref().map_or(state.id.is_some() && api::approved_source(&source, cx), |s| s.fetching),
                cx,
            );
            self.set_lyrics_credit(backend::lyrics_credit(text), cx);
            self.set_lyrics(
                text.map(backend::lyrics).unwrap_or_default(),
                position,
                text.is_some_and(|l| !l.is_synced()),
                text.is_some_and(|l| l.instrumental),
                cx,
            );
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
