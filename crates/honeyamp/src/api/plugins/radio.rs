//! Continue only a queue that the listener started from a radio item.
//! Browsing another library has no effect on the playing provider.
use super::{BrowseHost, PlayerHost, open_registry, stream_available};
use gpui::{App, AppContext, Global};
use honeyamp_core::{
    net::playback::Remote,
    player::{Playback, PlayerState, Request},
};
use honeyamp_plugins::source::RadioPage;
use std::sync::Arc;

#[derive(Default)]
struct Radio {
    last: Option<(u64, Arc<Remote>)>,
}
impl Global for Radio {}

fn tracks(seed: &Remote, page: RadioPage) -> Vec<Arc<Remote>> {
    let mut items: Vec<_> = page
        .items
        .into_iter()
        .map(|row| Remote::from_metadata(seed.provider.clone(), seed.digest, row.id, row.stream))
        .collect();
    if let Some(tail) = items.last_mut() {
        tail.radio_cursor = page.next_cursor;
    }
    items.into_iter().map(Arc::new).collect()
}

pub(in crate::api) fn observe(state: &PlayerState, cx: &mut App) {
    if state.playback != Playback::Playing {
        if let Some(radio) = cx.try_global::<Radio>()
            && radio.last.is_some()
        {
            cx.default_global::<Radio>().last = None;
        }
        return;
    }
    let Some(now) = &state.now_playing else { return };
    let mut rows = state.queue.albums.iter().rev().flat_map(|album| album.tracks.iter().rev());
    let Some(end) = rows.next() else { return };
    let Some(seed) = &end.remote else { return };
    let Some(cursor) = seed.radio_cursor.clone() else { return };
    if state.playing_library.as_ref() != Some(&seed.provider)
        || (now.entry != end.entry && rows.next().is_none_or(|t| t.entry != now.entry))
        || !stream_available(seed, cx)
    {
        return;
    }
    let tail = end.entry.0;
    let radio = cx.default_global::<Radio>();
    let key = (tail, seed.clone());
    if radio.last.as_ref() == Some(&key) {
        return;
    }
    radio.last = Some(key.clone());
    let seed = seed.clone();
    let mut host = BrowseHost(PlayerHost::new(cx));
    cx.spawn(async move |cx| {
        let result = cx
            .background_spawn(async move {
                let page = open_registry()?.radio_next(&seed.provider, seed.digest, &cursor, &mut host)?;
                Ok::<_, String>(tracks(&seed, page))
            })
            .await;
        cx.update(|cx| {
            if cx.default_global::<Radio>().last.as_ref() != Some(&key) || !stream_available(&key.1, cx) {
                return;
            }
            match result {
                Ok(tracks) if !tracks.is_empty() => crate::player::with(cx, |p, _| {
                    p.source_request(Request::ContinueLibrary {
                        provider: key.1.provider.clone(),
                        digest: key.1.digest,
                        tail,
                        tracks,
                    })
                }),
                Err(_) => {
                    if let Some(window) = crate::app::main_window(cx) {
                        let _ = window.update(cx, |main, _, cx| {
                            main.notify_error(honeyamp_i18n::tr("playlist-missing").to_owned(), cx)
                        });
                    }
                }
                Ok(_) => {}
            }
        });
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;
    use honeyamp_plugins::source::{RadioTrack, StreamMetadata};

    #[test]
    fn only_the_last_entry_continues_the_same_station() {
        let metadata = StreamMetadata {
            title: "Rain".into(),
            artist: "Sky".into(),
            album: "Blue".into(),
            extension: "wav".into(),
            duration_ms: 9000,
        };
        let seed = Remote::from_metadata("station".into(), [9; 32], "one".into(), metadata.clone());
        let items =
            ["two", "three"].into_iter().map(|id| RadioTrack { id: id.into(), stream: metadata.clone() }).collect();
        let rows = tracks(&seed, RadioPage { items, next_cursor: Some("four".into()) });
        assert_eq!(rows.len(), 2);
        assert!(rows[0].radio_cursor.is_none());
        assert_eq!(rows[1].radio_cursor.as_deref(), Some("four"));
        assert!(rows.iter().all(|row| row.digest == seed.digest && row.provider == seed.provider));
    }
}
