//! Start a station on explicit playback and continue its queue.
//! Browsing another library has no effect on the playing provider.
mod track;
use super::{BrowseHost, PlayerHost, open_registry, stream_available};
use crate::api::PlaybackChoice;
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
pub(crate) use track::TrackStation;

#[derive(Default)]
struct Radio {
    last: Option<(u64, Arc<Remote>)>,
    cancelled: Arc<AtomicBool>,
}
impl Global for Radio {}

impl Radio {
    fn cancel(&mut self, provider: Option<&str>) {
        if self.last.as_ref().is_some_and(|(_, seed)| provider.is_none_or(|id| id == seed.provider)) {
            self.cancelled.store(true, Ordering::Release);
            self.last = None;
        }
    }

    fn start(&mut self, tail: u64, seed: &Arc<Remote>) -> Option<Arc<AtomicBool>> {
        // Resolving the last track can change its bitrate or like state while a refill
        // is waiting. Only a different queue entry or station request resets the retry delay.
        if let Some((entry, previous)) = &self.last
            && tail == *entry
            && previous.provider == seed.provider
            && previous.digest == seed.digest
            && previous.session == seed.session
            && previous.id == seed.id
            && previous.station_id == seed.station_id
            && previous.radio_cursor == seed.radio_cursor
        {
            return None;
        }
        self.cancel(None);
        self.last = Some((tail, seed.clone()));
        self.cancelled = Arc::default();
        Some(self.cancelled.clone())
    }

    // Resuming on the same entry still starts a new request.
    fn pending(&self, cancelled: &Arc<AtomicBool>) -> Option<&(u64, Arc<Remote>)> {
        self.last.as_ref().filter(|_| Arc::ptr_eq(cancelled, &self.cancelled) && !cancelled.load(Ordering::Acquire))
    }
}

pub(super) fn retire(id: &str, cx: &mut App) {
    if cx.has_global::<Radio>() {
        cx.global_mut::<Radio>().cancel(Some(id));
    }
}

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
    cancel: Cancellation,
}

enum Cancellation {
    Start(PlaybackChoice),
    Refill(Arc<AtomicBool>),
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
        match &self.cancel {
            Cancellation::Start(choice) => choice.superseded() || self.browse.0.scope.load(Ordering::Acquire),
            Cancellation::Refill(flag) => flag.load(Ordering::Acquire),
        }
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

pub(crate) enum RadioStart {
    Station { id: String, cursor: String },
    Track { id: String, skip_seed: bool },
}

pub(crate) fn start_radio_job(
    (provider, digest): super::SourceId,
    session: u64,
    start: RadioStart,
    choice: PlaybackChoice,
    attempt: usize,
    cx: &App,
) -> impl FnOnce() -> Result<Arc<Remote>, (String, Option<Duration>)> + Send + 'static {
    let mut host = RadioHost {
        retry: Retry::default(),
        browse: BrowseHost(PlayerHost::new(cx)),
        cancel: Cancellation::Start(choice),
    };
    move || {
        open_registry()
            .and_then(|registry| {
                let (station, page) = match start {
                    RadioStart::Station { id, cursor } => {
                        (id, registry.radio_next(&provider, digest, session, &cursor, &mut host)?)
                    }
                    RadioStart::Track { id, skip_seed } => {
                        let page = registry.start_track_radio(&provider, digest, session, &id, skip_seed, &mut host)?;
                        if skip_seed && page.items.first().is_some_and(|row| row.id == id) {
                            return Err("The station repeated the playing track.".into());
                        }
                        (format!("track-radio:{id}"), page)
                    }
                };
                first_track(&provider, digest, session, &station, page)
            })
            .map_err(|error| (error, host.retry.after(attempt)))
    }
}

fn first_track(
    provider: &str,
    digest: [u8; 32],
    session: u64,
    station: &str,
    page: RadioPage,
) -> Result<Arc<Remote>, String> {
    if page.items.len() != 1 {
        return Err("Expected one track to start the station.".into());
    }
    Ok(tracks(provider, digest, session, Some(station), page).pop().expect("one radio track"))
}

fn tracks(provider: &str, digest: [u8; 32], session: u64, station: Option<&str>, page: RadioPage) -> Vec<Arc<Remote>> {
    let mut items: Vec<_> = page
        .items
        .into_iter()
        .map(|row| {
            let mut item = Remote::from_metadata(provider.to_owned(), digest, row.id, row.stream).in_session(session);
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
        if cx.has_global::<Radio>() {
            cx.global_mut::<Radio>().cancel(None);
        }
        return;
    };
    if let Some(cancelled) = cx.default_global::<Radio>().start(tail, seed) {
        fetch(cancelled, 0, cx);
    }
}

pub(crate) fn retry_radio(cancelled: Arc<AtomicBool>, cx: &mut App) {
    fetch(cancelled, 0, cx);
}

fn current_request(cancelled: &Arc<AtomicBool>, cx: &App) -> Option<(u64, Arc<Remote>)> {
    cx.try_global::<Radio>()?.pending(cancelled).filter(|(_, seed)| stream_available(seed, cx)).cloned()
}

fn fetch(cancelled: Arc<AtomicBool>, attempt: usize, cx: &mut App) {
    let Some((_, seed)) = current_request(&cancelled, cx) else { return };
    let (Some(session), Some(cursor)) = (seed.session, seed.radio_cursor.clone()) else { return };
    let mut host = RadioHost {
        retry: Retry::default(),
        browse: BrowseHost(PlayerHost::new(cx)),
        cancel: Cancellation::Refill(cancelled.clone()),
    };
    cx.spawn(async move |cx| {
        let (result, delay) = cx
            .background_spawn(async move {
                let result = open_registry()
                    .and_then(|registry| registry.radio_next(&seed.provider, seed.digest, session, &cursor, &mut host))
                    .map(|page| tracks(&seed.provider, seed.digest, session, seed.station_id.as_deref(), page));
                (result, host.retry.after(attempt))
            })
            .await;
        let retry = delay.filter(|_| result.is_err());
        if let Some(wait) = retry {
            cx.background_executor().timer(wait).await;
        }
        cx.update(|cx| {
            if retry.is_some() {
                fetch(cancelled, attempt + 1, cx);
                return;
            }
            let Some((tail, seed)) = current_request(&cancelled, cx) else { return };
            match result {
                Ok(tracks) if !tracks.is_empty() => crate::player::with(cx, |p, _| {
                    p.source_request(Request::ContinueLibrary {
                        provider: seed.provider.clone(),
                        digest: seed.digest,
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
    use honeyamp_plugins::source::{RadioTrack, StreamMetadata};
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
            cancel: Cancellation::Refill(Arc::new(AtomicBool::new(true))),
        };
        let next = json!({"method":"POST","path":"/radio/one/tracks"});
        let denied = "Invalid account request.";
        assert_eq!(radio.browse.account_request(&account, "", next.clone(), &|| true).unwrap_err(), denied);
        assert_eq!(radio.account_request(&account, "", next, &|| true).unwrap_err(), "Account access cancelled.");
        for params in [json!({"method":"PUT","path":"/radio/one/tracks"}), json!({"method":"POST","path":"/other"})] {
            assert_eq!(radio.account_request(&account, "", params, &|| true).unwrap_err(), denied);
        }
    }

    fn metadata() -> StreamMetadata {
        StreamMetadata {
            sequential: false,
            buffered: false,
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
        }
    }

    fn start(session: u64) -> Arc<Remote> {
        let initial = RadioPage {
            items: vec![RadioTrack { id: "one".into(), stream: metadata(), event_context: Some("first".into()) }],
            next_cursor: Some("two".into()),
        };
        first_track("station", [9; 32], session, "mix", initial).unwrap()
    }

    #[test]
    fn retiring_a_provider_cancels_only_its_own_radio_retries() {
        let mut radio = Radio::default();
        let seed = start(7);
        let cancelled = radio.start(42, &seed).unwrap();
        radio.cancel(Some("other"));
        assert!(!cancelled.load(Ordering::Acquire));
        assert!(radio.pending(&cancelled).is_some());
        assert!(radio.start(42, &seed).is_none());
        radio.cancel(Some("station"));
        assert!(cancelled.load(Ordering::Acquire));
        assert!(radio.last.is_none());
        let next = radio.start(42, &start(8)).unwrap();
        assert!(radio.pending(&next).is_some());
        assert!(radio.pending(&cancelled).is_none());
    }

    #[test]
    fn the_same_tail_and_cursor_in_a_new_session_replace_the_pending_request() {
        let mut radio = Radio::default();
        let previous = radio.start(42, &start(7)).unwrap();
        let current = radio.start(42, &start(8)).unwrap();
        assert!(previous.load(Ordering::Acquire));
        assert!(radio.pending(&previous).is_none());
        assert!(radio.pending(&Arc::default()).is_none());
        assert_eq!(radio.pending(&current).unwrap().1.session, Some(8));
    }

    #[test]
    fn refreshing_metadata_on_the_last_track_preserves_its_radio_retry() {
        let mut radio = Radio::default();
        let mut seed = start(7);
        let pending = radio.start(42, &seed).unwrap();
        // Opening the last stream can fill in data missing from the radio page.
        Arc::make_mut(&mut seed).bitrate_kbps = Some(192);
        assert!(radio.start(42, &seed).is_none());
        Arc::make_mut(&mut seed).liked = Some(true);
        assert!(radio.start(42, &seed).is_none());
        assert!(radio.pending(&pending).is_some());

        Arc::make_mut(&mut seed).radio_cursor = Some("three".into());
        let next = radio.start(42, &seed).unwrap();
        assert!(radio.pending(&pending).is_none());
        assert!(radio.start(43, &seed).is_some());
        assert!(radio.pending(&next).is_none());
    }

    #[test]
    fn only_the_last_entry_continues_the_same_station() {
        let seed = start(7);
        assert_eq!(seed.session, Some(7));
        assert_eq!(seed.station_id.as_deref(), Some("mix"));
        assert_eq!(seed.radio_cursor.as_deref(), Some("two"));
        assert_eq!(seed.event_context.as_deref(), Some("first"));
        assert!(first_track("station", [9; 32], 7, "mix", RadioPage { items: vec![], next_cursor: None }).is_err());
        let items = ["two", "three"]
            .into_iter()
            .map(|id| RadioTrack { id: id.into(), stream: metadata(), event_context: Some(id.into()) })
            .collect();
        let rows = tracks(
            &seed.provider,
            seed.digest,
            seed.session.unwrap(),
            seed.station_id.as_deref(),
            RadioPage { items, next_cursor: Some("four".into()) },
        );
        assert!(rows.iter().all(|row| row.station_id.as_deref() == Some("mix")));
        assert!(rows.iter().all(|row| row.session == seed.session));
        assert_eq!(rows.len(), 2);
        assert!(rows[0].radio_cursor.is_none());
        assert_eq!(rows[0].event_context.as_deref(), Some("two"));
        assert_eq!(rows[1].event_context.as_deref(), Some("three"));
        assert_eq!(rows[1].radio_cursor.as_deref(), Some("four"));
        assert!(rows.iter().all(|row| row.digest == seed.digest && row.provider == seed.provider));
    }
}
