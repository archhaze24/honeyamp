//! A track selected before opening a menu or starting an asynchronous radio call.
use super::{Playback, PlaybackChoice, RadioStart, Request, start_radio_job};
use crate::api::{self, SourceId};
use gpui::{App, AppContext};
use honeyamp_core::{net::playback::Remote, queue::EntryId, store::PlaylistTrack};
use honeyamp_plugins::source::{Item, Kind};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TrackStation {
    source: SourceId,
    session: u64,
    revision: u64,
    id: String,
    title: String,
}

impl TrackStation {
    pub(crate) fn available(source: &SourceId, cx: &App) -> bool {
        let Some(directory) = cx.try_global::<super::super::Directory>() else { return false };
        // Local browsing can still show a queued track from the selected service.
        directory.source.as_ref() == Some(source)
            && directory.resolver
            && directory.session(&source.0, source.1).is_some()
            && directory.external_service.get().is_some_and(Option::is_none)
            && api::external::requested_owner(cx).is_none()
            && !directory.offline
            && directory.track_radio.get() == Some(&true)
            && crate::main_window::setup::plugin_network(cx).allowed()
    }

    pub(crate) fn for_item(source: &SourceId, item: &Item, cx: &App) -> Option<Self> {
        if item.kind != Kind::Track || !item.play || item.radio_cursor.is_some() {
            return None;
        }
        Self::for_id(source, &item.id, &item.title, cx)
    }

    pub(crate) fn for_id(source: &SourceId, id: &str, title: &str, cx: &App) -> Option<Self> {
        if id.trim().is_empty() || !Self::available(source, cx) {
            return None;
        }
        Some(Self {
            source: source.clone(),
            session: api::active_session(source, cx)?,
            revision: api::search_revision(cx),
            id: id.into(),
            title: title.into(),
        })
    }

    pub(crate) fn for_stream(track: &Remote, cx: &App) -> Option<Self> {
        if track.offline_only() || !api::current_stream(track, cx) {
            return None;
        }
        Self::for_id(&(track.provider.clone(), track.digest), &track.id, &track.title, cx)
    }

    pub(crate) fn playing(cx: &mut App) -> Option<Self> {
        crate::player::with(cx, |p, cx| {
            let state = p.snapshot()?.state;
            Self::for_stream(state.now_playing.as_ref()?.remote.as_ref()?, cx)
        })
    }

    fn current(&self, cx: &App) -> bool {
        self.revision == api::search_revision(cx)
            && api::active_session(&self.source, cx) == Some(self.session)
            && Self::available(&self.source, cx)
    }

    fn anchor(&self, cx: &mut App) -> Option<EntryId> {
        crate::player::with(cx, |p, _| {
            let state = p.snapshot()?.state;
            let now = state.now_playing.as_ref()?;
            let track = now.remote.as_ref()?;
            (matches!(state.playback, Playback::Playing | Playback::Paused)
                && state.playing_library.as_ref() == Some(&self.source.0)
                && track.provider == self.source.0
                && track.digest == self.source.1
                && track.session == Some(self.session)
                && track.id == self.id
                && !track.offline_only())
            .then_some(now.entry)
        })
    }

    pub(crate) fn start(self, cx: &mut App) -> bool {
        if !self.current(cx) {
            return false;
        }
        let anchor = self.anchor(cx);
        let choice = PlaybackChoice::begin(None, cx);
        self.attempt(choice, anchor, 0, cx);
        true
    }

    fn attempt(self, choice: PlaybackChoice, anchor: Option<EntryId>, attempt: usize, cx: &mut App) {
        let start = RadioStart::Track { id: self.id.clone(), skip_seed: anchor.is_some() };
        let job = start_radio_job(self.source.clone(), self.session, start, choice.clone(), attempt, cx);
        cx.spawn(async move |cx| {
            let result = cx.background_spawn(async move { job() }).await;
            if let Err((_, Some(delay))) = &result {
                cx.background_executor().timer(*delay).await;
            }
            cx.update(|cx| {
                if choice.superseded() || !self.current(cx) || self.anchor(cx) != anchor {
                    return;
                }
                match result {
                    Ok(first) => {
                        let name = format!("{} · {}", honeyamp_i18n::tr("plugins-radio-title"), self.title);
                        let request = match anchor {
                            Some(anchor) => Request::TrackRadio { anchor, name, first },
                            None => Request::SourceTracks(
                                self.source.0,
                                Some(name),
                                vec![PlaylistTrack::Stream(first)],
                                0,
                                None,
                            ),
                        };
                        choice.accepted();
                        crate::player::with(cx, |p, _| p.source_request(request));
                    }
                    Err((_, Some(_))) => self.attempt(choice, anchor, attempt + 1, cx),
                    Err((_, None)) => crate::app::notify_main_window(honeyamp_i18n::tr("track-wave-failed").into(), cx),
                }
            });
        })
        .detach();
    }
}
