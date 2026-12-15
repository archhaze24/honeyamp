//! Continue only a queue that the listener started from a radio item.
//! Browsing another library has no effect on the playing provider.
use super::{BrowseHost, PlayerHost, open_registry, stream_available};
use gpui::{App, AppContext, Global};
use honeyamp_core::{
    net::playback::Remote,
    player::{Playback, PlayerState, Request},
};
use honeyamp_plugins::source::RadioPage;
use honeyamp_plugins::{Host, manifest::Account};
use serde_json::Value;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

#[derive(Default)]
struct Radio {
    last: Option<(u64, Arc<Remote>)>,
    cancelled: Arc<AtomicBool>,
}
impl Global for Radio {}

struct RadioHost {
    browse: BrowseHost,
    cancelled: Arc<AtomicBool>,
}

impl Host for RadioHost {
    fn http_get(&mut self, plugin: &str, params: Value) -> Result<Value, String> {
        self.browse.0.get_for(plugin, params, || !self.cancelled())
    }

    fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    fn deadline(&self) -> Option<Instant> {
        self.browse.deadline()
    }

    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.browse.call(method, params)
    }

    fn account_request(
        &mut self,
        account: &Account,
        key: &str,
        params: Value,
        current: &dyn Fn() -> bool,
    ) -> Result<Value, String> {
        let post =
            params["method"] == "POST" && params["path"].as_str().is_some_and(|path| account.allows_radio_post(path));
        let player = &self.browse.0;
        honeyamp_core::net::account::request(
            account,
            key,
            params,
            !post,
            player.started + Duration::from_secs(6),
            || !self.cancelled() && player.online.allowed() && current(),
        )
    }
}

fn tracks(seed: &Remote, page: RadioPage) -> Vec<Arc<Remote>> {
    let mut items: Vec<_> = page
        .items
        .into_iter()
        .map(|row| {
            let mut item = Remote::from_metadata(seed.provider.clone(), seed.digest, row.id, row.stream);
            item.event_context = row.event_context;
            item
        })
        .collect();
    if let Some(tail) = items.last_mut() {
        tail.radio_cursor = page.next_cursor;
    }
    items.into_iter().map(Arc::new).collect()
}

fn next_seed<'a>(state: &'a PlayerState, cx: &App) -> Option<(u64, &'a Arc<Remote>)> {
    if state.playback != Playback::Playing {
        return None;
    }
    let now = state.now_playing.as_ref()?;
    let mut rows = state.queue.albums.iter().rev().flat_map(|album| album.tracks.iter().rev());
    let end = rows.next()?;
    let seed = end.remote.as_ref()?;
    seed.radio_cursor.as_ref()?;
    if state.playing_library.as_ref() != Some(&seed.provider)
        || (now.entry != end.entry && rows.next().is_none_or(|t| t.entry != now.entry))
        || !stream_available(seed, cx)
    {
        return None;
    }
    Some((end.entry.0, seed))
}

pub(in crate::api) fn observe(state: &PlayerState, cx: &mut App) {
    let Some((tail, seed)) = next_seed(state, cx) else {
        if cx.try_global::<Radio>().is_some_and(|radio| radio.last.is_some()) {
            let radio = cx.default_global::<Radio>();
            radio.cancelled.store(true, Ordering::Release);
            radio.last = None;
        }
        return;
    };
    let radio = cx.default_global::<Radio>();
    let key = (tail, seed.clone());
    if radio.last.as_ref() == Some(&key) {
        return;
    }
    radio.last = Some(key.clone());
    radio.cancelled.store(true, Ordering::Release);
    radio.cancelled = Arc::default();
    let cancelled = radio.cancelled.clone();
    let cursor = seed.radio_cursor.clone().expect("checked radio cursor");
    let seed = seed.clone();
    let mut host = RadioHost { browse: BrowseHost(PlayerHost::new(cx)), cancelled: cancelled.clone() };
    cx.spawn(async move |cx| {
        let result = cx
            .background_spawn(async move {
                let page = open_registry()?.radio_next(&seed.provider, seed.digest, &cursor, &mut host)?;
                Ok::<_, String>(tracks(&seed, page))
            })
            .await;
        cx.update(|cx| {
            if cancelled.load(Ordering::Acquire)
                || cx.default_global::<Radio>().last.as_ref() != Some(&key)
                || !stream_available(&key.1, cx)
            {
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
                            main.notify_error(honeyamp_i18n::tr("plugins-radio-failed").to_owned(), cx)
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
    use serde_json::json;

    #[test]
    fn only_a_live_radio_call_can_post_to_its_declared_endpoint() {
        let account: Account = serde_json::from_value(json!({
            "client_id":"test", "scope":"read", "authorization":"https://radio.example.org/login",
            "token_url":"https://radio.example.org/exchange", "api_host":"radio.example.org",
            "radio_post":["/radio/{session}/tracks"]
        }))
        .unwrap();
        let mut radio =
            RadioHost { browse: BrowseHost(super::super::tests::host()), cancelled: Arc::new(AtomicBool::new(true)) };
        let next = json!({"method":"POST","path":"/radio/one/tracks"});
        let denied = "Invalid account request.";
        assert_eq!(radio.browse.account_request(&account, "", next.clone(), &|| true).unwrap_err(), denied);
        assert_eq!(radio.account_request(&account, "", next, &|| true).unwrap_err(), "Account access cancelled.");
        for params in [json!({"method":"PUT","path":"/radio/one/tracks"}), json!({"method":"POST","path":"/other"})] {
            assert_eq!(radio.account_request(&account, "", params, &|| true).unwrap_err(), denied);
        }
    }
    use honeyamp_plugins::source::{RadioTrack, StreamMetadata};

    #[test]
    fn only_the_last_entry_continues_the_same_station() {
        let metadata = StreamMetadata {
            sequential: false,
            title: "Rain".into(),
            artist: "Sky".into(),
            album: "Blue".into(),
            extension: "wav".into(),
            duration_ms: 9000,
        };
        let seed = Remote::from_metadata("station".into(), [9; 32], "one".into(), metadata.clone());
        let items = ["two", "three"]
            .into_iter()
            .map(|id| RadioTrack { id: id.into(), stream: metadata.clone(), event_context: Some(id.into()) })
            .collect();
        let rows = tracks(&seed, RadioPage { items, next_cursor: Some("four".into()) });
        assert_eq!(rows.len(), 2);
        assert!(rows[0].radio_cursor.is_none());
        assert_eq!(rows[0].event_context.as_deref(), Some("two"));
        assert_eq!(rows[1].event_context.as_deref(), Some("three"));
        assert_eq!(rows[1].radio_cursor.as_deref(), Some("four"));
        assert!(rows.iter().all(|row| row.digest == seed.digest && row.provider == seed.provider));
    }
}
