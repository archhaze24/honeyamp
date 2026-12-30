//! A track selected before opening a menu or starting an asynchronous radio call.
use super::super::Directory;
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

impl Directory {
    // Offline storage is an independent capability. The views exclude offline rows,
    // but Local can still show an online queue entry from the selected service.
    fn supports_track_radio(&self, source: &SourceId) -> bool {
        self.source.as_ref() == Some(source)
            && self.resolver
            && self.session(&source.0, source.1).is_some()
            && self.external_service.get().is_some_and(Option::is_none)
            && self.track_radio.get() == Some(&true)
    }
}

#[test]
fn online_radio_works_with_or_without_offline_storage() {
    let source = ("music".to_owned(), [1; 32]);
    let mut directory = Directory { source: Some(source.clone()), resolver: true, ..Default::default() };
    directory.approved.insert(source.0.clone(), (source.1, 7));
    assert!(!directory.supports_track_radio(&source));
    directory.external_service.set(None).unwrap();
    assert!(!directory.supports_track_radio(&source));
    directory.track_radio.set(true).unwrap();
    assert!(directory.supports_track_radio(&source));
    directory.offline_provider = true;
    assert!(directory.supports_track_radio(&source));
    directory.local = true;
    assert!(directory.supports_track_radio(&source));
    assert!(!directory.supports_track_radio(&("other".to_owned(), source.1)));
    assert!(!directory.supports_track_radio(&(source.0.clone(), [2; 32])));
    directory.resolver = false;
    assert!(!directory.supports_track_radio(&source));
    directory.resolver = true;
    directory.external_service = Default::default();
    directory.external_service.set(Some("device".into())).unwrap();
    assert!(!directory.supports_track_radio(&source));
    directory.external_service = Default::default();
    directory.external_service.set(None).unwrap();
    directory.approved.clear();
    assert!(!directory.supports_track_radio(&source));
}

impl TrackStation {
    pub(crate) fn available(source: &SourceId, cx: &App) -> bool {
        cx.try_global::<Directory>().is_some_and(|directory| directory.supports_track_radio(source))
            && api::external::requested_owner(cx).is_none()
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
