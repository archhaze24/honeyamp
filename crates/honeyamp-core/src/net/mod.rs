//! What honeyamp fetches from the network, and the one switch over all of it.
//!
//! Two things are fetched, both in the background and only for what the library lacks:
//!
//! - [synced lyrics](lyrics) from [LRCLIB](https://lrclib.net) for tracks without an `.lrc`
//!   file of their own;
//! - [artist pictures](pictures) for the tiles of the artists view, found through
//!   MusicBrainz and Wikidata and loaded from Wikimedia Commons.
//!
//! Every request goes through a [`Gate`]: it refuses all of them while the network is
//! switched off (`network.enabled`, the `network` command), and spaces the requests to
//! each service so that none is asked more often than its rules allow. Answers, also
//! "nothing found", are kept in the cache folder, so that the same thing is not asked for
//! again for a while; nothing is ever written into the music folders.
//!
//! The HTTP client is behind the [`Http`] trait, so that tests answer from fixtures and
//! never touch the network.

pub(crate) mod lrclib;
pub(crate) mod lyrics;
pub(crate) mod pictures;
pub(crate) mod wikimedia;

pub use pictures::{ArtistWish, Picture, cached_picture, load_picture, load_picture_thumbnail};

use std::collections::HashMap;
use std::io::Read as _;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// The `User-Agent` of every request: the name and version of the player and where it is
/// made, as LRCLIB, MusicBrainz and Wikimedia ask of clients.
pub const USER_AGENT: &str =
    concat!("honeyamp/", env!("CARGO_PKG_VERSION"), " (+https://github.com/archhaze24/honeyamp)");

/// The largest answer read: a picture at the size asked for is well below it.
const MAX_BODY: u64 = 8 * 1024 * 1024;

/// How long one request may take, from looking up the name to the last byte.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);

/// An answer to a request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HttpResponse {
    /// The HTTP status code.
    pub status: u16,
    /// The body, at most a few megabytes.
    pub body: Vec<u8>,
}

/// Why a request got no answer.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum HttpError {
    /// The network is switched off.
    #[error("the network is switched off")]
    Offline,
    /// No answer came: no connection, a name that does not resolve, a timeout, TLS.
    #[error("{0}")]
    Transport(String),
}

/// Makes GET requests. The player's is [`default_client`]; tests give one that answers
/// from fixtures.
pub trait Http: Send + Sync {
    /// Fetches `url` and returns the answer, whatever its status.
    ///
    /// # Errors
    ///
    /// When no answer came.
    fn get(&self, url: &str) -> Result<HttpResponse, HttpError>;

    /// Fetches the response together with any wait requested by the server.
    /// # Errors
    /// When no answer came.
    fn get_with_retry_after(&self, url: &str) -> Result<(HttpResponse, Option<Duration>), HttpError> {
        self.get(url).map(|response| (response, None))
    }
}

impl std::fmt::Debug for dyn Http {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Http")
    }
}

/// The HTTP client of the player: HTTPS through rustls with the Mozilla roots, gzip,
/// redirects followed, the player's [`USER_AGENT`], a timeout per request.
pub fn default_client() -> Arc<dyn Http> {
    // ring has no post-quantum key exchange, which rustls now marks; for public lyrics
    // and pictures that is fine, and ring builds far more easily than aws-lc.
    #[allow(deprecated)]
    let crypto = Arc::new(rustls::crypto::ring::default_provider());
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::Rustls)
        .unversioned_rustls_crypto_provider(crypto)
        .build();
    let agent = ureq::Agent::config_builder()
        .tls_config(tls)
        .user_agent(USER_AGENT)
        .timeout_global(Some(REQUEST_TIMEOUT))
        .http_status_as_error(false)
        .build()
        .new_agent();
    Arc::new(UreqClient(agent))
}

struct UreqClient(ureq::Agent);

impl Http for UreqClient {
    fn get(&self, url: &str) -> Result<HttpResponse, HttpError> {
        self.get_with_retry_after(url).map(|(response, _)| response)
    }

    fn get_with_retry_after(&self, url: &str) -> Result<(HttpResponse, Option<Duration>), HttpError> {
        let response = self.0.get(url).call().map_err(|error| HttpError::Transport(error.to_string()))?;
        let status = response.status().as_u16();
        let retry_after = response
            .headers()
            .get("retry-after")
            .and_then(|value| value.to_str().ok())
            .and_then(|value| retry_delay(value, unix_now()));
        let mut body = Vec::new();
        response
            .into_body()
            .into_reader()
            .take(MAX_BODY)
            .read_to_end(&mut body)
            .map_err(|error| HttpError::Transport(error.to_string()))?;
        Ok((HttpResponse { status, body }, retry_after))
    }
}

fn retry_delay(value: &str, now: u64) -> Option<Duration> {
    let value = value.trim();
    let seconds = value.parse().ok().or_else(|| {
        let then = chrono::DateTime::parse_from_rfc2822(value).ok()?.timestamp().max(0) as u64;
        Some(then.saturating_sub(now))
    })?;
    Some(Duration::from_secs(seconds))
}

/// Whether the network may be used: one flag shared by everything that fetches, set by
/// the player from `network.enabled` and the `network` command.
#[derive(Clone, Debug)]
pub(crate) struct NetworkSwitch(Arc<AtomicU64>);

impl NetworkSwitch {
    pub(crate) fn new(on: bool) -> NetworkSwitch {
        NetworkSwitch(Arc::new(AtomicU64::new(u64::from(on))))
    }

    pub(crate) fn set(&self, on: bool) {
        let _ = self.0.try_update(Ordering::AcqRel, Ordering::Acquire, |state| {
            (state % 2 != u64::from(on)).then(|| state.wrapping_add(1))
        });
    }

    pub(crate) fn is_on(&self) -> bool {
        self.0.load(Ordering::Acquire) % 2 == 1
    }
}

/// The services asked, each with its own pace.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Service {
    /// LRCLIB: no stated limit; one request a second at most is kind.
    Lrclib,
    /// MusicBrainz: one request a second at most, by its rules.
    MusicBrainz,
    /// Wikidata's API.
    Wikidata,
    /// Wikimedia Commons, for the pictures themselves.
    Commons,
}

impl Service {
    /// The least time between two requests to the service.
    fn spacing(self) -> Duration {
        match self {
            Service::Lrclib => Duration::from_millis(1000),
            Service::MusicBrainz => Duration::from_millis(1100),
            Service::Wikidata | Service::Commons => Duration::from_millis(500),
        }
    }
}

/// Minimum time between LRCLIB requests during a cache build.
pub(crate) const BULK_LYRICS_SPACING: Duration = Duration::from_secs(2);
const SWITCH_CHECK: Duration = Duration::from_millis(50);

#[derive(Default)]
struct ServiceTiming {
    last_request: Option<Instant>,
    retry_at: Option<Instant>,
}

/// The way every request goes: refused while the network is off, spaced per service.
#[derive(Clone)]
pub(crate) struct Gate {
    http: Arc<dyn Http>,
    switch: NetworkSwitch,
    timing: Arc<Mutex<HashMap<Service, ServiceTiming>>>,
    /// A build stays stopped after any network switch, even if it is switched back on.
    build: Option<(u64, Arc<AtomicBool>)>,
    /// An artist lookup belongs to one generation of the artist pictures setting.
    pictures: Option<(NetworkSwitch, u64)>,
    /// Requests are not spaced in tests.
    spaced: bool,
}

impl Gate {
    pub(crate) fn new(http: Arc<dyn Http>, switch: NetworkSwitch) -> Gate {
        Gate { http, switch, timing: Arc::default(), build: None, pictures: None, spaced: true }
    }

    #[cfg(test)]
    pub(crate) fn unspaced(http: Arc<dyn Http>, switch: NetworkSwitch) -> Gate {
        Gate { spaced: false, ..Gate::new(http, switch) }
    }

    pub(crate) fn is_on(&self) -> bool {
        let state = self.switch.0.load(Ordering::Acquire);
        state % 2 == 1
            && self.build.as_ref().is_none_or(|(started, cancel)| state == *started && !cancel.load(Ordering::Relaxed))
            && self
                .pictures
                .as_ref()
                .is_none_or(|(enabled, started)| started % 2 == 1 && enabled.0.load(Ordering::Acquire) == *started)
    }

    pub(crate) fn for_build(&self, cancel: Arc<AtomicBool>) -> Gate {
        Gate { build: Some((self.switch.0.load(Ordering::Acquire), cancel)), ..self.clone() }
    }

    pub(crate) fn for_picture(&self, enabled: &NetworkSwitch) -> Gate {
        Gate { pictures: Some((enabled.clone(), enabled.0.load(Ordering::Acquire))), ..self.clone() }
    }

    pub(crate) fn wait(&self, duration: Duration) {
        let started = Instant::now();
        while self.is_on() {
            let left = duration.saturating_sub(started.elapsed());
            if left.is_zero() {
                break;
            }
            std::thread::sleep(left.min(SWITCH_CHECK));
        }
    }

    /// Asks `service` for `url`, after waiting out its spacing.
    pub(crate) fn get(&self, service: Service, url: &str) -> Result<HttpResponse, HttpError> {
        let spacing =
            if service == Service::Lrclib && self.build.is_some() { BULK_LYRICS_SPACING } else { service.spacing() };
        loop {
            if !self.is_on() {
                return Err(HttpError::Offline);
            }
            let wait = {
                let mut timings = self.timing.lock().unwrap_or_else(PoisonError::into_inner);
                let timing = timings.entry(service).or_default();
                let now = Instant::now();
                let paced = timing.last_request.filter(|_| self.spaced).map_or(now, |at| at + spacing);
                let wait = paced.max(timing.retry_at.unwrap_or(now)).saturating_duration_since(now);
                if wait.is_zero() {
                    timing.last_request = Some(now);
                }
                wait
            };
            if wait.is_zero() {
                break;
            }
            self.wait(wait);
        }
        if !self.is_on() {
            return Err(HttpError::Offline);
        }
        let (response, retry_after) = self.http.get_with_retry_after(url)?;
        if let Some(retry_at) = retry_after.and_then(|delay| Instant::now().checked_add(delay)) {
            let mut timings = self.timing.lock().unwrap_or_else(PoisonError::into_inner);
            let timing = timings.entry(service).or_default();
            timing.retry_at = timing.retry_at.max(Some(retry_at));
        }
        if (self.build.is_some() || self.pictures.is_some()) && !self.is_on() {
            return Err(HttpError::Offline);
        }
        Ok(response)
    }
}

/// Seconds since the Unix epoch, for the times kept in the cache.
pub(crate) fn unix_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs())
}

/// A stable key as a file name: `mb-<uuid>` or `h-<hex>`, without the colon that some
/// file systems do not take.
pub(crate) fn file_stem(key: &honeyamp_library::StableKey) -> String {
    key.to_string().replacen(':', "-", 1)
}

/// Writes `bytes` to `path` through a temporary file next to it, so that a reader never
/// sees half a file.
pub(crate) fn write_atomically(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);
    let serial = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
    let temporary = path.with_extension(format!("tmp{}-{serial}", std::process::id()));
    std::fs::write(&temporary, bytes).and_then(|()| std::fs::rename(&temporary, path)).inspect_err(|_| {
        let _ = std::fs::remove_file(&temporary);
    })
}

/// What [`encode`] leaves as it is: letters, digits and the unreserved `-._~`.
const UNRESERVED: &percent_encoding::AsciiSet =
    &percent_encoding::NON_ALPHANUMERIC.remove(b'-').remove(b'.').remove(b'_').remove(b'~');

/// Percent-encodes a query value or a part of a path.
pub(crate) fn encode(value: &str) -> String {
    percent_encoding::utf8_percent_encode(value, UNRESERVED).to_string()
}

/// Answers from fixtures, for tests: never the network.
#[cfg(test)]
pub(crate) mod fixture {
    use super::*;

    /// Answers URLs that start with a prefix it knows; 404 for others. Counts requests.
    #[derive(Default)]
    pub(crate) struct Fixtures {
        answers: Mutex<Vec<(String, HttpResponse)>>,
        pub(crate) asked: Mutex<Vec<String>>,
    }

    impl Fixtures {
        pub(crate) fn answer(&self, prefix: &str, status: u16, body: impl Into<Vec<u8>>) {
            self.answers
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push((prefix.to_string(), HttpResponse { status, body: body.into() }));
        }

        pub(crate) fn asked(&self) -> Vec<String> {
            self.asked.lock().unwrap_or_else(PoisonError::into_inner).clone()
        }
    }

    impl Http for Fixtures {
        fn get(&self, url: &str) -> Result<HttpResponse, HttpError> {
            self.asked.lock().unwrap_or_else(PoisonError::into_inner).push(url.to_string());
            let answers = self.answers.lock().unwrap_or_else(PoisonError::into_inner);
            Ok(answers
                .iter()
                .find(|(prefix, _)| url.starts_with(prefix.as_str()))
                .map(|(_, response)| response.clone())
                .unwrap_or(HttpResponse { status: 404, body: b"{}".to_vec() }))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_is_asked_while_the_network_is_off() {
        let fixtures = Arc::new(fixture::Fixtures::default());
        let switch = NetworkSwitch::new(false);
        let gate = Gate::unspaced(fixtures.clone(), switch.clone());
        assert_eq!(gate.get(Service::Lrclib, "https://lrclib.net/api/get"), Err(HttpError::Offline));
        assert!(fixtures.asked().is_empty());
        switch.set(true);
        assert_eq!(gate.get(Service::Lrclib, "https://lrclib.net/api/get").map(|r| r.status), Ok(404));
        assert_eq!(fixtures.asked().len(), 1);
    }

    #[test]
    fn requests_to_a_service_are_spaced() {
        let fixtures = Arc::new(fixture::Fixtures::default());
        let gate = Gate::new(fixtures, NetworkSwitch::new(true));
        let started = Instant::now();
        for _ in 0..3 {
            gate.get(Service::Wikidata, "https://www.wikidata.org/").expect("answered");
        }
        assert!(started.elapsed() >= Duration::from_millis(1000), "{:?}", started.elapsed());
    }

    #[test]
    fn retry_after_accepts_seconds_and_http_dates() {
        assert_eq!(retry_delay(" 12 ", 0), Some(Duration::from_secs(12)));
        assert_eq!(retry_delay("Thu, 01 Jan 1970 00:01:00 GMT", 40), Some(Duration::from_secs(20)));
        assert_eq!(retry_delay("Thu, 01 Jan 1970 00:01:00 GMT", 100), Some(Duration::ZERO));
        assert_eq!(retry_delay("later", 0), None);
    }

    #[test]
    fn a_build_cannot_send_another_request_after_network_off() {
        struct SwitchesOff(Arc<AtomicU64>, NetworkSwitch);

        impl Http for SwitchesOff {
            fn get(&self, _: &str) -> Result<HttpResponse, HttpError> {
                self.0.fetch_add(1, Ordering::Relaxed);
                self.1.set(false);
                self.1.set(true);
                Ok(HttpResponse { status: 404, body: Vec::new() })
            }
        }

        let asked = Arc::new(AtomicU64::new(0));
        let switch = NetworkSwitch::new(true);
        let http = Arc::new(SwitchesOff(asked.clone(), switch.clone()));
        let gate = Gate::unspaced(http, switch).for_build(Arc::default());
        assert_eq!(gate.get(Service::Lrclib, "https://lrclib.net/api/get"), Err(HttpError::Offline));
        assert_eq!(gate.get(Service::Lrclib, "https://lrclib.net/api/search"), Err(HttpError::Offline));
        assert_eq!(asked.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn keys_make_portable_file_names() {
        let key: honeyamp_library::StableKey = "mb:0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0".parse().expect("key");
        assert_eq!(file_stem(&key), "mb-0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0");
    }
}
