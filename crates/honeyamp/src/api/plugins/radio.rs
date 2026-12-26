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
    cancelled: Arc<AtomicBool>,
}
impl Global for Radio {}

#[derive(Default)]
struct Retry {
    permanent: bool,
    delay: Option<Duration>,
}

impl Retry {
    fn observe(&mut self, result: &Result<Value, String>) {
        let status = match result {
            Ok(reply) => reply["status"].as_u64(),
            Err(error) => match error.as_str() {
                "Account service unavailable." | "Account request failed." | "HTTPS request failed" => Some(503),
                _ => error.strip_prefix("HTTP status ").and_then(|code| code.parse().ok()).or(Some(400)),
            },
        };
        match status {
            Some(408 | 429 | 500..=599) => {
                let seconds = result.as_ref().ok().and_then(|v| v["retry_after_seconds"].as_u64()).unwrap_or(0);
                self.delay = self.delay.max(Some(Duration::from_secs(seconds)));
            }
            Some(400..=499) => self.permanent = true,
            _ => {}
        }
    }

    fn after(&self, attempt: usize) -> Option<Duration> {
        let backoff = [2, 5, 15].get(attempt)?;
        let delay = self.delay?.max(Duration::from_secs(*backoff));
        (!self.permanent && delay <= Duration::from_secs(300)).then_some(delay)
    }
}

struct RadioHost {
    retry: Retry,
    browse: BrowseHost,
    cancelled: Arc<AtomicBool>,
}

impl Host for RadioHost {
    fn web_request(&mut self, access: &super::WebAccess<'_>, operation: super::WebOperation) -> Result<Value, String> {
        // A station retry replays the whole guest call, including earlier requests.
        if matches!(&operation,super::WebOperation::Request {params,..} if params["method"] == "POST") {
            self.retry.permanent = true;
        }
        let result = self.browse.0.web_for(access, operation, || !self.cancelled());
        self.retry.observe(&result);
        result
    }

    fn http_get(&mut self, plugin: &str, params: Value) -> Result<Value, String> {
        let result = self.browse.0.get_for(plugin, params, || !self.cancelled());
        self.retry.observe(&result);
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
        self.retry.observe(&result);
        result
    }
}

pub(crate) fn start_radio_job(
    (provider, digest): super::SourceId,
    station: String,
    cursor: String,
    attempt: usize,
    cx: &App,
) -> impl FnOnce() -> Result<Arc<Remote>, (String, Option<Duration>)> + Send + 'static {
    let mut host =
        RadioHost { retry: Retry::default(), browse: BrowseHost(PlayerHost::new(cx)), cancelled: Arc::default() };
    move || {
        open_registry()
            .and_then(|registry| registry.radio_next(&provider, digest, &cursor, &mut host))
            .and_then(|page| first_track(&provider, digest, &station, page))
            .map_err(|error| (error, host.retry.after(attempt)))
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
    if radio.last.as_ref() == Some(&key) {
        return;
    }
    radio.last = Some(key.clone());
    radio.cancelled.store(true, Ordering::Release);
    radio.cancelled = Arc::default();
    let cancelled = radio.cancelled.clone();
    fetch(key, cancelled, 0, cx);
}

pub(crate) fn retry_radio(cancelled: Arc<AtomicBool>, cx: &mut App) {
    if !cancelled.load(Ordering::Acquire)
        && let Some(key) = cx.default_global::<Radio>().last.clone()
        && stream_available(&key.1, cx)
    {
        fetch(key, cancelled, 0, cx);
    }
}

fn fetch(key: (u64, Arc<Remote>), cancelled: Arc<AtomicBool>, attempt: usize, cx: &mut App) {
    let (tail, seed) = key.clone();
    let cursor = seed.radio_cursor.clone().expect("checked radio cursor");
    let mut host =
        RadioHost { retry: Retry::default(), browse: BrowseHost(PlayerHost::new(cx)), cancelled: cancelled.clone() };
    cx.spawn(async move |cx| {
        let (result, delay) = cx
            .background_spawn(async move {
                let result = open_registry()
                    .and_then(|registry| registry.radio_next(&seed.provider, seed.digest, &cursor, &mut host))
                    .map(|page| tracks(&seed.provider, seed.digest, seed.station_id.as_deref(), page));
                (result, host.retry.after(attempt))
            })
            .await;
        let retry = delay.filter(|_| result.is_err());
        if let Some(wait) = retry {
            cx.background_executor().timer(wait).await;
        }
        cx.update(|cx| {
            if cancelled.load(Ordering::Acquire)
                || cx.default_global::<Radio>().last.as_ref() != Some(&key)
                || !stream_available(&key.1, cx)
            {
                return;
            }
            if retry.is_some() {
                fetch(key, cancelled, attempt + 1, cx);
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
                        let _ = window.update(cx, |main, _, cx| main.radio_failed(cancelled.clone(), cx));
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
    fn radio_backoff_respects_server_delay_and_stops() {
        let mut retry = Retry::default();
        assert_eq!(retry.after(0), None);
        retry.observe(&Err("Account request failed.".into()));
        assert_eq!([0, 1, 2, 3].map(|i| retry.after(i).map(|d| d.as_secs())), [Some(2), Some(5), Some(15), None]);
        retry.observe(&Ok(json!({"status":429,"retry_after_seconds":30})));
        assert_eq!(retry.after(2), Some(Duration::from_secs(30)));
        retry.observe(&Ok(json!({"status":503,"retry_after_seconds":301})));
        assert_eq!(retry.after(0), None);
    }

    #[test]
    fn authorization_failure_blocks_retries_even_after_a_transient_error() {
        for failure in
            [Ok(json!({"status":401})), Err("HTTP status 403".into()), Err("Account access cancelled.".into())]
        {
            let mut retry = Retry::default();
            retry.observe(&Ok(json!({"status":502})));
            assert!(retry.after(0).is_some());
            retry.observe(&failure);
            assert!(retry.after(0).is_none());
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
            retry: Retry::default(),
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
            album_artist: None,
            genre: None,
            liked: None,
            actions: None,
            artwork: None,
            artist_id: None,
            album_id: None,
            year: None,
            disc: None,
            number: None,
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
