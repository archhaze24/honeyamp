//! What honeyamp fetches from the network and how access is controlled.
//!
//! Two kinds of background lookup:
//!
//! - [lyrics](lyrics) from [LRCLIB](https://lrclib.net) for tracks in automatic mode;
//! - [artist pictures](pictures) for the tiles of the artists view, found through
//!   MusicBrainz and Wikidata and loaded from Wikimedia Commons.
//!
//! Every request goes through a [`Gate`]: it refuses all of them while the network is
//! switched off (`network.enabled`, the `network` command), checks provider permissions
//! and spaces requests to each service according to its rules. Answers, also
//! "nothing found", are kept in the cache folder, so that the same thing is not asked for
//! again for a while; nothing is ever written into the music folders.
//!
//! The HTTP client is behind the [`Http`] trait, so that tests answer from fixtures and
//! never touch the network.

pub mod account;
pub(crate) mod lrclib;
pub(crate) mod lyrics;
pub mod offline;
pub(crate) mod pictures;
pub mod playback;
pub mod plugin_http;
mod providers;
pub mod releases;
pub mod stream;
pub use providers::{LookupIssue, compatible_lookup, lookup_issue};

/// Metadata from the same manifests as the built-in lookup handlers.
pub fn bundled_provider(pictures: bool) -> &'static honeyamp_plugins::Manifest {
    use std::sync::LazyLock;
    static LYRICS: LazyLock<honeyamp_plugins::Manifest> = LazyLock::new(|| {
        honeyamp_plugins::Manifest::parse(honeyamp_lrclib::MANIFEST).expect("bundled lyrics manifest")
    });
    static PICTURES: LazyLock<honeyamp_plugins::Manifest> = LazyLock::new(|| {
        honeyamp_plugins::Manifest::parse(honeyamp_artist_pictures::MANIFEST).expect("bundled artist pictures manifest")
    });
    if pictures { &PICTURES } else { &LYRICS }
}
pub(crate) mod wikimedia;

pub use pictures::{ArtistWish, Picture, cached_picture, load_picture, load_picture_thumbnail};

use std::collections::{HashMap, HashSet};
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

    /// Check consent again before following a redirect.
    /// # Errors
    /// Returns an error when permission expires or the request fails.
    fn get_checked(
        &self,
        url: &str,
        allowed: &dyn Fn() -> bool,
    ) -> Result<(HttpResponse, Option<Duration>), HttpError> {
        if !allowed() {
            return Err(HttpError::Offline);
        }
        self.get_with_retry_after(url)
    }
}

impl std::fmt::Debug for dyn Http {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Http")
    }
}

fn tls_config() -> ureq::tls::TlsConfig {
    // ring has no post-quantum key exchange, which rustls now marks; for public lyrics
    // and pictures that is fine, and ring builds far more easily than aws-lc.
    #[allow(deprecated)]
    let crypto = Arc::new(rustls::crypto::ring::default_provider());
    ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::Rustls)
        .unversioned_rustls_crypto_provider(crypto)
        .build()
}

/// The HTTP client of the player: HTTPS through rustls with the Mozilla roots, gzip,
/// redirects restricted to Commons image delivery, the player's [`USER_AGENT`], a timeout per request.
pub fn default_client() -> Arc<dyn Http> {
    Arc::new(UreqClient(https_agent()))
}

fn https_agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .tls_config(tls_config())
        .user_agent(USER_AGENT)
        .https_only(true)
        .max_redirects(0)
        .timeout_global(Some(REQUEST_TIMEOUT))
        .http_status_as_error(false)
        .build()
        .new_agent()
}

struct UreqClient(ureq::Agent);

fn image_redirect(url: &str, location: &str) -> bool {
    let commons =
        |s: &str| matches!(plugin_http::domain(s).as_deref(), Ok("commons.wikimedia.org" | "upload.wikimedia.org"));
    commons(url) && commons(location)
}

impl Http for UreqClient {
    fn get(&self, url: &str) -> Result<HttpResponse, HttpError> {
        self.get_with_retry_after(url).map(|(response, _)| response)
    }

    fn get_with_retry_after(&self, url: &str) -> Result<(HttpResponse, Option<Duration>), HttpError> {
        self.get_checked(url, &|| true)
    }

    fn get_checked(
        &self,
        url: &str,
        allowed: &dyn Fn() -> bool,
    ) -> Result<(HttpResponse, Option<Duration>), HttpError> {
        let mut next = url.to_owned();
        let mut redirects = 0;
        let response = loop {
            if !allowed() {
                return Err(HttpError::Offline);
            }
            let response = self.0.get(&next).call().map_err(|_| HttpError::Transport("HTTPS request failed".into()))?;
            if !matches!(response.status().as_u16(), 301 | 302 | 303 | 307 | 308) {
                break response;
            }
            let location = response
                .headers()
                .get("location")
                .and_then(|v| v.to_str().ok())
                .filter(|to| redirects < 4 && image_redirect(&next, to))
                .ok_or_else(|| HttpError::Transport("unexpected redirect".into()))?;
            next = location.to_owned();
            redirects += 1;
        };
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
            .take(MAX_BODY + 1)
            .read_to_end(&mut body)
            .map_err(|error| HttpError::Transport(error.to_string()))?;
        if body.len() as u64 > MAX_BODY {
            return Err(HttpError::Transport("response too large".into()));
        }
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

/// Live grants shared by all workers, independent of the global network switch.
#[derive(Clone, Debug)]
pub struct NetworkPermissions {
    lyrics: NetworkSwitch,
    pictures: NetworkSwitch,
}

impl NetworkPermissions {
    /// Set the initial grants for LRCLIB and artist pictures.
    pub fn new(lyrics: bool, pictures: bool) -> Self {
        Self { lyrics: NetworkSwitch::new(lyrics), pictures: NetworkSwitch::new(pictures) }
    }

    /// Revoking a grant also cancels requests waiting for their turn.
    pub fn set(&self, lyrics: bool, pictures: bool) {
        self.lyrics.set(lyrics);
        self.pictures.set(pictures);
    }

    /// Whether LRCLIB may be contacted.
    pub fn lyrics(&self) -> bool {
        self.lyrics.is_on()
    }

    /// Whether artist picture providers may be contacted.
    pub fn pictures(&self) -> bool {
        self.pictures.is_on()
    }

    fn for_service(&self, service: Service) -> &NetworkSwitch {
        match service {
            Service::Lrclib => &self.lyrics,
            Service::MusicBrainz | Service::Wikidata | Service::Commons => &self.pictures,
        }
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

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum LookupKey {
    Lyrics(honeyamp_library::TrackKey),
    Picture(honeyamp_library::ArtistKey),
}

/// Keep the key until the provider has finished all its requests and the answer is on disk.
pub(crate) struct LookupPermit<'a> {
    active: &'a Mutex<HashSet<LookupKey>>,
    key: LookupKey,
}

impl Drop for LookupPermit<'_> {
    fn drop(&mut self) {
        self.active.lock().unwrap_or_else(PoisonError::into_inner).remove(&self.key);
    }
}

pub(crate) type LyricChoices = Arc<Mutex<HashMap<honeyamp_library::TrackKey, (bool, bool)>>>;

/// The way every request goes: refused while the network is off, spaced per service.
#[derive(Clone)]
pub(crate) struct Gate {
    pub(crate) media_cache: Option<crate::media_cache::MediaCache>,
    http: Arc<dyn Http>,
    registry: Option<std::path::PathBuf>,
    switch: NetworkSwitch,
    permissions: NetworkPermissions,
    // Decoder jobs keep a snapshot. Replacing it invalidates every copy of the old one.
    server: Option<plugin_http::PrivateServer>,
    server_revoked: Arc<AtomicBool>,
    timing: Arc<Mutex<HashMap<Service, ServiceTiming>>>,
    active: Arc<Mutex<HashSet<LookupKey>>>,
    // Shared with lookups already waiting on service pacing or playback.
    pub(crate) lyric_choices: LyricChoices,
    /// A build stays stopped after any network switch, even if it is switched back on.
    build: Option<(u64, Arc<AtomicBool>)>,
    /// An artist lookup belongs to one generation of the artist pictures setting.
    pictures: Option<(NetworkSwitch, u64)>,
    /// A queued audio download belongs to the cache that scheduled it.
    preload: Option<u64>,
    /// Requests are not spaced in tests.
    spaced: bool,
    #[cfg(test)]
    on_wait: Option<Arc<dyn Fn() + Send + Sync>>,
}

impl Gate {
    pub(crate) fn new(http: Arc<dyn Http>, switch: NetworkSwitch) -> Gate {
        Gate {
            media_cache: None,
            http,
            registry: None,
            switch,
            permissions: NetworkPermissions::new(true, true),
            server: None,
            server_revoked: Arc::default(),
            timing: Arc::default(),
            active: Arc::default(),
            lyric_choices: Arc::default(),
            build: None,
            pictures: None,
            preload: None,
            spaced: true,
            #[cfg(test)]
            on_wait: None,
        }
    }

    pub(crate) fn with_registry(self, registry: Option<std::path::PathBuf>) -> Self {
        Self { registry, ..self }
    }

    pub(crate) fn set_server(&mut self, server: Option<plugin_http::PrivateServer>) {
        self.server_revoked.store(true, Ordering::Release);
        self.server_revoked = Arc::default();
        self.server = server;
    }

    pub(crate) fn with_permissions(self, permissions: NetworkPermissions) -> Self {
        Self { permissions, ..self }
    }

    pub(crate) fn lyrics_allowed(&self) -> bool {
        self.is_on() && self.permissions.lyrics()
    }

    pub(crate) fn instrumental(&self, key: &honeyamp_library::TrackKey) -> bool {
        self.lyric_choices.lock().unwrap_or_else(PoisonError::into_inner).get(key).is_some_and(|&(_, forced)| forced)
    }

    pub(crate) fn allow_saved_lyrics(&self, key: &honeyamp_library::TrackKey) -> bool {
        !self
            .lyric_choices
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(key)
            .is_some_and(|&(local, forced)| local || forced)
    }

    pub(crate) fn pictures_allowed(&self) -> bool {
        self.is_on() && self.permissions.pictures()
    }

    #[cfg(test)]
    pub(crate) fn unspaced(http: Arc<dyn Http>, switch: NetworkSwitch) -> Gate {
        Gate { spaced: false, ..Gate::new(http, switch) }
    }

    pub(crate) fn is_on(&self) -> bool {
        let state = self.switch.0.load(Ordering::Acquire);
        state % 2 == 1
            && self.build.as_ref().is_none_or(|(started, cancel)| state == *started && !cancel.load(Ordering::Relaxed))
            && self.preload.is_none_or(|started| {
                self.media_cache
                    .as_ref()
                    .is_some_and(|cache| cache.audio.generation() == started && cache.audio.fits(1))
            })
            && self
                .pictures
                .as_ref()
                .is_none_or(|(enabled, started)| started % 2 == 1 && enabled.0.load(Ordering::Acquire) == *started)
    }

    pub(crate) fn for_build(&self, cancel: Arc<AtomicBool>) -> Gate {
        Gate { build: Some((self.switch.0.load(Ordering::Acquire), cancel)), ..self.clone() }
    }

    pub(crate) fn for_preload(mut self) -> Option<Gate> {
        self.preload = Some(self.media_cache.as_ref()?.audio.generation());
        self.is_on().then_some(self)
    }

    pub(crate) fn for_picture(&self, enabled: &NetworkSwitch) -> Gate {
        Gate { pictures: Some((enabled.clone(), enabled.0.load(Ordering::Acquire))), ..self.clone() }
    }

    pub(crate) fn wait(&self, duration: Duration) {
        self.wait_while(duration, || self.is_on());
    }

    fn wait_while(&self, duration: Duration, active: impl Fn() -> bool) {
        #[cfg(test)]
        if !duration.is_zero()
            && let Some(on_wait) = &self.on_wait
        {
            return on_wait();
        }
        let started = Instant::now();
        while active() {
            let left = duration.saturating_sub(started.elapsed());
            if left.is_zero() {
                break;
            }
            std::thread::sleep(left.min(SWITCH_CHECK));
        }
    }

    /// Asks `service` for `url`, after waiting out its spacing.
    #[cfg(test)]
    pub(crate) fn get(&self, service: Service, url: &str) -> Result<HttpResponse, HttpError> {
        self.get_while(service, url, &|| true)
    }

    fn request_allowed(&self, service: Service) -> impl Fn() -> bool + '_ {
        // A later grant never revives a request from before revocation.
        let grant = &self.permissions.for_service(service).0;
        let generation = grant.load(Ordering::Acquire);
        let epoch = self.switch.0.load(Ordering::Acquire);
        move || {
            epoch == self.switch.0.load(Ordering::Acquire)
                && generation % 2 == 1
                && grant.load(Ordering::Acquire) == generation
                && self.is_on()
        }
    }

    fn request_wait(&self, service: Service, reserve: bool) -> Duration {
        let spacing =
            if service == Service::Lrclib && self.build.is_some() { BULK_LYRICS_SPACING } else { service.spacing() };
        let mut timings = self.timing.lock().unwrap_or_else(PoisonError::into_inner);
        let timing = timings.entry(service).or_default();
        let now = Instant::now();
        let paced = timing.last_request.filter(|_| self.spaced).map_or(now, |at| at + spacing);
        let wait = paced.max(timing.retry_at.unwrap_or(now)).saturating_duration_since(now);
        if reserve && wait.is_zero() {
            timing.last_request = Some(now);
        }
        wait
    }

    /// Only one worker may check and fill a cache entry at a time.
    fn claim(&self, key: LookupKey) -> Result<LookupPermit<'_>, HttpError> {
        let service = match key {
            LookupKey::Lyrics(_) => Service::Lrclib,
            LookupKey::Picture(_) => Service::Commons,
        };
        let allowed = self.request_allowed(service);
        while allowed() {
            if self.active.lock().unwrap_or_else(PoisonError::into_inner).insert(key) {
                return Ok(LookupPermit { active: &self.active, key });
            }
            self.wait_while(SWITCH_CHECK, &allowed);
        }
        Err(HttpError::Offline)
    }

    /// Leave the key free for playback while the builder waits for its slower LRCLIB slot.
    /// Check the cache before waiting again and after acquiring the key. Only an actual
    /// request consumes the slot.
    pub(crate) fn claim_bulk_lyrics(
        &self,
        track: honeyamp_library::TrackKey,
        playing: &AtomicBool,
        needed: impl Fn() -> bool,
    ) -> Result<Option<LookupPermit<'_>>, HttpError> {
        let allowed = self.request_allowed(Service::Lrclib);
        while allowed() {
            if playing.load(Ordering::Acquire) {
                self.wait_while(SWITCH_CHECK, &allowed);
                continue;
            }
            let wait = self.request_wait(Service::Lrclib, false);
            if wait.is_zero() {
                let permit = self.claim(LookupKey::Lyrics(track))?;
                return Ok(needed().then_some(permit));
            }
            if !needed() {
                return Ok(None);
            }
            self.wait_while(wait, &allowed);
        }
        Err(HttpError::Offline)
    }

    fn get_while(&self, service: Service, url: &str, current: &dyn Fn() -> bool) -> Result<HttpResponse, HttpError> {
        let allowed = self.request_allowed(service);
        loop {
            if !allowed() {
                return Err(HttpError::Offline);
            }
            let wait = self.request_wait(service, true);
            if wait.is_zero() {
                break;
            }
            self.wait_while(wait, &allowed);
        }
        if !allowed() {
            return Err(HttpError::Offline);
        }
        let (response, retry_after) = self.http.get_checked(url, &|| allowed() && current())?;
        if let Some(retry_at) = retry_after.and_then(|delay| Instant::now().checked_add(delay)) {
            let mut timings = self.timing.lock().unwrap_or_else(PoisonError::into_inner);
            let timing = timings.entry(service).or_default();
            timing.retry_at = timing.retry_at.max(Some(retry_at));
        }
        if !allowed() {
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
    use std::io::Write;
    let parent = path.parent().filter(|dir| !dir.as_os_str().is_empty()).unwrap_or(std::path::Path::new("."));
    std::fs::create_dir_all(parent)?;
    let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
    temporary.write_all(bytes)?;
    temporary.persist(path).map_err(|error| error.error)?;
    Ok(())
}

/// Answers from fixtures, for tests: never the network.
#[cfg(test)]
pub(crate) mod fixture {
    use super::*;
    use std::sync::mpsc;

    /// Hold a worker at its next wait. Other unspaced gate clones can run to completion.
    pub(crate) fn pause(gate: &mut Gate, service: Service) -> mpsc::Receiver<mpsc::Sender<()>> {
        gate.spaced = true;
        let timing = gate.timing.clone();
        timing.lock().unwrap().entry(service).or_default().last_request =
            Some(Instant::now() + Duration::from_secs(60));
        let (entered, waiting) = mpsc::channel();
        gate.on_wait = Some(Arc::new(move || {
            let (resume, next) = mpsc::channel();
            entered.send(resume).unwrap();
            next.recv_timeout(Duration::from_secs(5)).unwrap();
            timing.lock().unwrap().remove(&service);
        }));
        waiting
    }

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
    fn provider_grants_apply_to_live_and_bulk_requests_independently() {
        let fixtures = Arc::new(fixture::Fixtures::default());
        let grants = NetworkPermissions::new(false, false);
        let gate = Gate::unspaced(fixtures.clone(), NetworkSwitch::new(true)).with_permissions(grants.clone());
        let build = gate.for_build(Arc::default());
        for (lyrics, pictures) in [(false, false), (true, false), (false, true), (true, true)] {
            grants.set(lyrics, pictures);
            for worker in [&gate, &build] {
                assert_eq!(worker.lyrics_allowed(), lyrics);
                assert_eq!(worker.pictures_allowed(), pictures);
                for (service, allowed) in [
                    (Service::Lrclib, lyrics),
                    (Service::MusicBrainz, pictures),
                    (Service::Wikidata, pictures),
                    (Service::Commons, pictures),
                ] {
                    let before = fixtures.asked().len();
                    let result = worker.get(service, "fixture");
                    assert_eq!(result.is_ok(), allowed);
                    assert_eq!(fixtures.asked().len(), before + usize::from(allowed));
                }
            }
        }
    }

    #[test]
    fn a_revoked_request_cannot_supply_a_cache_entry_after_reauthorization() {
        struct Revoke(NetworkPermissions);

        impl Http for Revoke {
            fn get(&self, _: &str) -> Result<HttpResponse, HttpError> {
                self.0.set(false, true);
                self.0.set(true, true);
                Ok(HttpResponse { status: 404, body: Vec::new() })
            }
        }

        let grants = NetworkPermissions::new(true, true);
        let gate = Gate::unspaced(Arc::new(Revoke(grants.clone())), NetworkSwitch::new(true)).with_permissions(grants);
        assert_eq!(gate.get(Service::Lrclib, "lyrics"), Err(HttpError::Offline));
        assert!(gate.get(Service::Commons, "picture").is_ok());
    }

    #[test]
    fn a_waiter_drops_a_cancelled_lookup_even_if_access_returns() {
        let switch = NetworkSwitch::new(true);
        let gate = Gate::unspaced(Arc::new(fixture::Fixtures::default()), switch.clone());
        let enabled = NetworkSwitch::new(true);
        let key = LookupKey::Picture(honeyamp_library::ArtistKey::from_name("One"));
        let _owner = gate.claim(key).unwrap();
        for setting in [&switch, &gate.permissions.pictures, &enabled] {
            let mut waiter = gate.for_picture(&enabled);
            let waiting = fixture::pause(&mut waiter, Service::MusicBrainz);
            let worker = std::thread::spawn(move || waiter.claim(key).err());
            let resume = waiting.recv_timeout(Duration::from_secs(5)).unwrap();
            setting.set(false);
            setting.set(true);
            resume.send(()).unwrap();
            assert_eq!(worker.join().unwrap(), Some(HttpError::Offline));
        }
    }

    #[test]
    fn a_filled_gap_neither_consumes_a_slot_nor_waits_out_retry_after() {
        let mut build =
            Gate::new(Arc::new(fixture::Fixtures::default()), NetworkSwitch::new(true)).for_build(Arc::default());
        build.on_wait = Some(Arc::new(|| panic!("no request needed")));
        let track = honeyamp_library::TrackKey::from_names("Artist", "Album", 1, Some(1), "Song");
        let playing = AtomicBool::new(false);
        for retry_at in [None, Some(Instant::now() + Duration::from_secs(60))] {
            build.timing.lock().unwrap().entry(Service::Lrclib).or_default().retry_at = retry_at;
            assert!(build.claim_bulk_lyrics(track, &playing, || false).unwrap().is_none());
            let timings = build.timing.lock().unwrap();
            let timing = &timings[&Service::Lrclib];
            assert_eq!(timing.last_request, None);
            assert_eq!(timing.retry_at, retry_at);
        }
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
    fn image_delivery_stays_inside_the_grant() {
        let src = "https://commons.wikimedia.org/wiki/Special:FilePath/Photo.jpg";
        let dst = "https://upload.wikimedia.org/Photo.jpg";
        assert!(image_redirect(src, dst));
        assert!(!image_redirect("https://lrclib.net/api/get", dst));
        for other in [
            "http://upload.wikimedia.org/a",
            "https://upload.wikimedia.org.example.org/a",
            "https://other.example@commons.wikimedia.org/a",
            "https://musicbrainz.org/a",
        ] {
            assert!(!image_redirect(src, other));
        }
    }

    #[test]
    fn keys_make_portable_file_names() {
        let key: honeyamp_library::StableKey = "mb:0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0".parse().expect("key");
        assert_eq!(file_stem(&key), "mb-0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0");
    }
}
