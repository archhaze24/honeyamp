//! Start a station on explicit playback and continue its queue.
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
    refill: Refill,
    cancelled: Arc<AtomicBool>,
}
impl Global for Radio {}

/// One speculative request on the penultimate track. If it fails, reaching the
/// last track can consume a single retry, including when playback advanced first.
#[derive(Default)]
enum Refill {
    Prefetching,
    ReachedEnd,
    WaitingForEnd,
    #[default]
    NoRetry,
}

impl Refill {
    fn observe(&mut self, new_tail: bool, at_end: bool) -> bool {
        if new_tail {
            *self = if at_end { Self::NoRetry } else { Self::Prefetching };
            return true;
        }
        if at_end {
            match self {
                Self::Prefetching => *self = Self::ReachedEnd,
                Self::WaitingForEnd => {
                    *self = Self::NoRetry;
                    return true;
                }
                _ => {}
            }
        }
        false
    }

    fn complete(&mut self, retryable_failure: bool) -> bool {
        let previous = std::mem::take(self);
        if retryable_failure {
            match previous {
                Self::Prefetching => *self = Self::WaitingForEnd,
                Self::ReachedEnd => return true,
                _ => {}
            }
        }
        false
    }
}

struct RadioHost {
    blocked: bool,
    browse: BrowseHost,
    cancelled: Arc<AtomicBool>,
}

fn blocks_retry(result: &Result<Value, String>) -> bool {
    match result {
        Ok(value) => {
            matches!(value["status"].as_u64(), Some(401 | 403 | 429)) || value.get("retry_after_seconds").is_some()
        }
        Err(error) => matches!(error.as_str(), "HTTP status 401" | "HTTP status 403" | "HTTP status 429"),
    }
}

impl Host for RadioHost {
    fn http_get(&mut self, plugin: &str, params: Value) -> Result<Value, String> {
        let result = self.browse.0.get_for(plugin, params, || !self.cancelled());
        self.blocked |= blocks_retry(&result);
        result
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
        let result = honeyamp_core::net::account::request(
            account,
            key,
            params,
            !post,
            player.started + Duration::from_secs(6),
            || !self.cancelled() && player.online.allowed() && current(),
        );
        // Account access can fail before the server returns a status (revoked grant).
        self.blocked |= result.is_err() || blocks_retry(&result);
        result
    }
}

pub(crate) fn start_radio_job(
    (provider, digest): super::SourceId,
    station: String,
    cursor: String,
    cx: &App,
) -> impl FnOnce() -> Result<Arc<Remote>, String> + Send + 'static {
    let mut host = RadioHost { blocked: false, browse: BrowseHost(PlayerHost::new(cx)), cancelled: Arc::default() };
    move || {
        let page = open_registry()?.radio_next(&provider, digest, &cursor, &mut host)?;
        first_track(&provider, digest, &station, page)
    }
}

fn first_track(provider: &str, digest: [u8; 32], station: &str, page: RadioPage) -> Result<Arc<Remote>, String> {
    if page.items.len() != 1 {
        return Err("Expected one track to start the station.".into());
    }
    Ok(tracks(provider, digest, Some(station), page).pop().expect("one radio track"))
}

fn tracks(provider: &str, digest: [u8; 32], station: Option<&str>, page: RadioPage) -> Vec<Arc<Remote>> {
    let mut items: Vec<_> = page
        .items
        .into_iter()
        .map(|row| {
            let mut item = Remote::from_metadata(provider.to_owned(), digest, row.id, row.stream);
            item.event_context = row.event_context;
            item.station_id = station.map(str::to_owned);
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
    let at_end = state.now_playing.as_ref().is_some_and(|now| now.entry.0 == tail);
    if !radio.refill.observe(radio.last.as_ref() != Some(&key), at_end) {
        return;
    }
    radio.last = Some(key.clone());
    radio.cancelled.store(true, Ordering::Release);
    radio.cancelled = Arc::default();
    let cancelled = radio.cancelled.clone();
    fetch(key, cancelled, cx);
}

fn fetch(key: (u64, Arc<Remote>), cancelled: Arc<AtomicBool>, cx: &mut App) {
    let (tail, seed) = key.clone();
    let cursor = seed.radio_cursor.clone().expect("checked radio cursor");
    let mut host = RadioHost { blocked: false, browse: BrowseHost(PlayerHost::new(cx)), cancelled: cancelled.clone() };
    cx.spawn(async move |cx| {
        let (result, blocked) = cx
            .background_spawn(async move {
                let result = open_registry()
                    .and_then(|registry| registry.radio_next(&seed.provider, seed.digest, &cursor, &mut host))
                    .map(|page| tracks(&seed.provider, seed.digest, seed.station_id.as_deref(), page));
                (result, host.blocked)
            })
            .await;
        cx.update(|cx| {
            if cancelled.load(Ordering::Acquire)
                || cx.default_global::<Radio>().last.as_ref() != Some(&key)
                || !stream_available(&key.1, cx)
            {
                return;
            }
            if cx.default_global::<Radio>().refill.complete(result.is_err() && !blocked) {
                fetch(key, cancelled, cx);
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
    fn retry_is_consumed_only_on_the_last_track_even_when_the_request_is_slow() {
        for advance_first in [false, true] {
            let mut refill = Refill::default();
            assert!(refill.observe(true, false));
            assert!(!refill.observe(false, false));
            if advance_first {
                assert!(!refill.observe(false, true));
                assert!(!refill.observe(false, true));
                assert!(refill.complete(true));
            } else {
                assert!(!refill.complete(true));
                assert!(!refill.observe(false, false));
                assert!(refill.observe(false, true));
            }
            assert!(!refill.observe(false, true));
            assert!(!refill.complete(true));
            assert!(!refill.observe(false, true));
            assert!(refill.observe(true, true));
            assert!(!refill.complete(true));
            assert!(!refill.observe(false, true));
        }
    }

    #[test]
    fn success_authorization_and_rate_limits_never_trigger_a_tail_retry() {
        for status in [401, 403, 429] {
            assert!(blocks_retry(&Ok(json!({"status":status}))));
            assert!(blocks_retry(&Err(format!("HTTP status {status}"))));
        }
        assert!(blocks_retry(&Ok(json!({"status":503,"retry_after_seconds":30}))));
        assert!(!blocks_retry(&Ok(json!({"status":502}))));
        for at_end in [false, true] {
            let mut refill = Refill::default();
            assert!(refill.observe(true, false));
            assert!(!refill.observe(false, at_end));
            assert!(!refill.complete(false));
            assert!(!refill.observe(false, true));
        }
    }

    #[test]
    fn only_a_live_radio_call_can_post_to_its_declared_endpoint() {
        let account: Account = serde_json::from_value(json!({
            "client_id":"test", "scope":"read", "authorization":"https://radio.example.org/login",
            "token_url":"https://radio.example.org/exchange", "api_host":"radio.example.org",
            "radio_post":["/radio/{session}/tracks"]
        }))
        .unwrap();
        let mut radio = RadioHost {
            blocked: false,
            browse: BrowseHost(super::super::tests::host()),
            cancelled: Arc::new(AtomicBool::new(true)),
        };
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
            liked: None,
            actions: None,
            artwork: None,
            artist_id: None,
            album_id: None,
            bitrate_kbps: None,
            extension: "wav".into(),
            duration_ms: 9000,
        };
        let initial = RadioPage {
            items: vec![RadioTrack { id: "one".into(), stream: metadata.clone(), event_context: Some("first".into()) }],
            next_cursor: Some("two".into()),
        };
        let seed = first_track("station", [9; 32], "mix", initial).unwrap();
        assert_eq!(seed.station_id.as_deref(), Some("mix"));
        assert_eq!(seed.radio_cursor.as_deref(), Some("two"));
        assert_eq!(seed.event_context.as_deref(), Some("first"));
        assert!(first_track("station", [9; 32], "mix", RadioPage { items: vec![], next_cursor: None }).is_err());
        let items = ["two", "three"]
            .into_iter()
            .map(|id| RadioTrack { id: id.into(), stream: metadata.clone(), event_context: Some(id.into()) })
            .collect();
        let rows = tracks(
            &seed.provider,
            seed.digest,
            seed.station_id.as_deref(),
            RadioPage { items, next_cursor: Some("four".into()) },
        );
        assert!(rows.iter().all(|row| row.station_id.as_deref() == Some("mix")));
        assert_eq!(rows.len(), 2);
        assert!(rows[0].radio_cursor.is_none());
        assert_eq!(rows[0].event_context.as_deref(), Some("two"));
        assert_eq!(rows[1].event_context.as_deref(), Some("three"));
        assert_eq!(rows[1].radio_cursor.as_deref(), Some("four"));
        assert!(rows.iter().all(|row| row.digest == seed.digest && row.provider == seed.provider));
    }
}
