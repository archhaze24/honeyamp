//! HTTPS requests for plugin catalogs and plugin code. Each request gets a fresh
//! agent so no connection or cookie can carry over from another grant.

mod request;

use std::io::Read;
use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use super::HttpResponse;

use honeyamp_plugins::{catalog::Release, package::MAX_PACKAGE};
use ureq::config::Config;
use ureq::http::{Response, Uri};
use ureq::unversioned::resolver::{DefaultResolver, ResolvedSocketAddrs, Resolver};
use ureq::unversioned::transport::{DefaultConnector, NextTimeout};

/// Leave space for base64 or JSON escaping, the resume envelope and guest state.
pub const MAX_RESPONSE: usize = 512 * 1024;

const INVALID_URL: &str = "expected an HTTPS URL with a public DNS name on port 443";
const DENIED: &str = "network access denied";
const PACKAGE_TIMEOUT: Duration = Duration::from_secs(120);

/// A profile can pin one plugin's approved HTTPS host to one private DNS answer.
#[derive(Clone, PartialEq, Eq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PrivateServer {
    plugin: String,
    #[serde(deserialize_with = "server_host")]
    host: String,
    #[serde(deserialize_with = "private_address")]
    address: IpAddr,
}

impl std::fmt::Debug for PrivateServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PrivateServer").finish_non_exhaustive()
    }
}

impl PrivateServer {
    /// Match this against the caller's installed package ID before passing the grant to the client.
    pub fn plugin(&self) -> &str {
        &self.plugin
    }

    pub(super) fn matches(&self, host: &str) -> bool {
        self.host.eq_ignore_ascii_case(host)
    }
}

fn server_host<'de, D: serde::Deserializer<'de>>(input: D) -> Result<String, D::Error> {
    let host = <String as serde::Deserialize>::deserialize(input)?;
    domain(&format!("https://{host}"))
        .ok()
        .filter(|name| name.eq_ignore_ascii_case(&host))
        .ok_or_else(|| serde::de::Error::custom("expected a DNS name without a scheme, port or path"))
}

fn private_address<'de, D: serde::Deserializer<'de>>(input: D) -> Result<IpAddr, D::Error> {
    let ip = <IpAddr as serde::Deserialize>::deserialize(input)?;
    match ip {
        IpAddr::V4(v4) if v4.is_private() => Ok(ip),
        IpAddr::V6(v6) if v6.is_unique_local() => Ok(ip),
        _ => Err(serde::de::Error::custom("expected a private IPv4 or unique local IPv6 address")),
    }
}

/// Returns the lowercase DNS name to show when requesting permission.
///
/// # Errors
/// Rejects IP literals, credentials, fragments and nonstandard ports.
pub fn domain(url: &str) -> Result<String, String> {
    target(url).map(|(_, host)| host)
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum AudioProbe {
    Seekable,
    RangeIgnored,
    NoStrongEtag,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum ProbeError {
    Denied,
    Http(u16),
    Framing(super::stream::Framing),
    RedirectDenied,
    InvalidRedirect,
    Timeout,
    Network,
    Other,
}

/// Check a single approved audio resource. The probe never forwards account
/// headers, including to a permitted redirect destination.
pub(super) fn probe_audio(
    manifest: &honeyamp_plugins::Manifest,
    url: &str,
    end: std::time::Instant,
    allowed: impl Fn() -> bool,
    server: Option<&PrivateServer>,
) -> Result<AudioProbe, ProbeError> {
    use honeyamp_plugins::{Permission, source::PLAYBACK};
    let host = domain(url).map_err(|_| ProbeError::Denied)?;
    if !manifest.provides.get(PLAYBACK).is_some_and(|v| v.major == 1 && v.pre.is_empty())
        || !manifest.permissions.contains(&Permission::Network(host.clone()))
        || server.is_some_and(|p| p.plugin() != manifest.id)
    {
        return Err(ProbeError::Denied);
    }
    let targets = super::stream::Targets::from_manifest(&host, manifest, server.cloned());
    super::stream::probe_seekable(url, &targets, end, allowed)
}

/// Send one request to the exact host granted by the broker. Anonymous
/// requests never need to open the system credential store.
///
/// # Errors
/// Returns an error on revocation, invalid input or a failed HTTPS request.
pub(super) fn send_web(
    host: &str,
    params: serde_json::Value,
    secrets: impl FnOnce() -> Result<std::collections::BTreeMap<String, String>, String>,
    end: std::time::Instant,
    allowed: impl Fn() -> bool,
    server: Option<&PrivateServer>,
) -> Result<serde_json::Value, String> {
    if !allowed() || std::time::Instant::now() >= end {
        return Err(DENIED.into());
    }
    let values = if request::uses_secrets(&params) { secrets()? } else { Default::default() };
    request::send(host, params, &values, end, allowed, server)
}

pub(super) fn target(url: &str) -> Result<(Uri, String), String> {
    let uri = url.parse::<Uri>().map_err(|_| INVALID_URL)?;
    let authority = uri.authority().ok_or(INVALID_URL)?.as_str();
    let host = authority.strip_suffix(":443").unwrap_or(authority).to_ascii_lowercase();
    let valid_label = |label: &str| {
        (1..=63).contains(&label.len())
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    };
    // Validate the entire authority so even empty userinfo or a malformed
    // port cannot disappear when extracting the hostname.
    if uri.scheme_str() != Some("https")
        || url.contains(['#', '\\'])
        || host.len() > 253
        || !host.split('.').all(valid_label)
        || !host.rsplit_once('.').is_some_and(|(_, tld)| tld.bytes().all(|b| b.is_ascii_alphabetic()))
        || [".localhost", ".local", ".internal", ".home.arpa"].iter().any(|suffix| host.ends_with(suffix))
        || host == "home.arpa"
    {
        return Err(INVALID_URL.into());
    }
    Ok((uri, host))
}

fn public_address(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            !v4.is_private()
                && !v4.is_loopback()
                && !v4.is_link_local()
                && !v4.is_documentation()
                && !matches!(
                    v4.octets(),
                    [0 | 224..=255, ..] | [100, 64..=127, ..] | [192, 0, 0, _] | [192, 88, 99, _] | [198, 18..=19, ..]
                )
        }
        IpAddr::V6(v6) => {
            // Only ordinary global unicast. Exclude protocol assignments,
            // documentation and 6to4 tunnels within 2000::/3.
            matches!(v6.segments(), [0x2000..=0x3fff, ..])
                && !matches!(v6.segments(), [0x2001, 0..=0x1ff | 0xdb8, ..] | [0x2002, ..] | [0x3fff, 0..=0xfff, ..])
        }
    }
}

#[derive(Debug)]
struct PluginResolver(Option<PrivateServer>);

impl PluginResolver {
    fn permits(&self, host: &str, addresses: &[SocketAddr]) -> bool {
        let server = self.0.as_ref().filter(|s| s.matches(host));
        !addresses.is_empty()
            && addresses.iter().all(|addr| {
                addr.port() == 443 && server.map_or_else(|| public_address(addr.ip()), |s| s.address == addr.ip())
            })
    }
}

impl Resolver for PluginResolver {
    fn resolve(&self, uri: &Uri, config: &Config, timeout: NextTimeout) -> Result<ResolvedSocketAddrs, ureq::Error> {
        // Check the addresses handed to the connector. A separate DNS check
        // would let the host change its answer before the connection.
        let addresses = DefaultResolver::default().resolve(uri, config, timeout)?;
        if !self.permits(uri.host().ok_or(ureq::Error::HostNotFound)?, &addresses) {
            return Err(ureq::Error::HostNotFound);
        }
        Ok(addresses)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PackageFetchError {
    Denied,
    Retrieval,
    Size,
}

/// Fetch the exact URL and byte count from a signed catalog entry. The caller
/// still needs to verify the digest, manifest and current trust in the release.
///
/// # Errors
/// Distinguishes loss of network consent, a failed request and a size mismatch.
pub fn fetch_package(release: &Release, allowed: impl Fn() -> bool) -> Result<Vec<u8>, PackageFetchError> {
    let size = usize::try_from(release.size).map_err(|_| PackageFetchError::Size)?;
    if !(1..=MAX_PACKAGE).contains(&size) {
        return Err(PackageFetchError::Size);
    }
    let (uri, _) = target(&release.url).map_err(|_| PackageFetchError::Retrieval)?;
    let agent = package_agent();
    if !allowed() {
        return Err(PackageFetchError::Denied);
    }
    package_response(agent.get(uri).call(), size, allowed)
}

fn package_response(
    response: Result<Response<ureq::Body>, ureq::Error>,
    size: usize,
    allowed: impl Fn() -> bool,
) -> Result<Vec<u8>, PackageFetchError> {
    if !allowed() {
        return Err(PackageFetchError::Denied);
    }
    let response = response.map_err(|_| PackageFetchError::Retrieval)?;
    if response.status() != 200 {
        return Err(PackageFetchError::Retrieval);
    }
    let reader = response.into_body().into_reader().take(size as u64 + 1);
    let bytes = read_bounded(reader, size, &allowed)
        .map_err(|error| if allowed() { error } else { PackageFetchError::Denied })?;
    if bytes.len() != size {
        return Err(PackageFetchError::Size);
    }
    Ok(bytes)
}

/// Fetches one resource on the exact approved host without following redirects.
///
/// # Errors
/// Returns an error on permission loss, invalid URLs, failed requests, non-success
/// responses or bodies exceeding `max_bytes`. Errors never include the URL.
pub fn fetch(url: &str, host: &str, max_bytes: usize, allowed: impl Fn() -> bool) -> Result<Vec<u8>, String> {
    fetch_for(url, host, max_bytes, super::REQUEST_TIMEOUT, allowed)
}

/// Fetch within the caller's remaining execution budget.
///
/// # Errors
/// Returns the same errors as [`fetch`] or rejects an expired deadline.
pub fn fetch_for(
    url: &str,
    host: &str,
    max_bytes: usize,
    timeout: std::time::Duration,
    allowed: impl Fn() -> bool,
) -> Result<Vec<u8>, String> {
    let (response, _) = fetch_status_for(url, host, max_bytes, timeout, allowed)?;
    if !(200..300).contains(&response.status) {
        return Err(format!("HTTP status {}", response.status));
    }
    Ok(response.body)
}

/// Return the status and the optional retry delay for a rate limited request.
/// Only successful responses include a body.
///
/// # Errors
/// Rejects redirects, invalid targets, loss of access, transport failures and oversized bodies.
pub fn fetch_status_for(
    url: &str,
    host: &str,
    max_bytes: usize,
    timeout: Duration,
    allowed: impl Fn() -> bool,
) -> Result<(HttpResponse, Option<Duration>), String> {
    fetch_status_for_server(url, host, max_bytes, timeout, allowed, None)
}

/// Like [`fetch_status_for`], with the calling plugin's optional private DNS pin.
///
/// # Errors
/// Also rejects any other DNS answer for the pinned name.
pub fn fetch_status_for_server(
    url: &str,
    host: &str,
    max_bytes: usize,
    timeout: Duration,
    allowed: impl Fn() -> bool,
    server: Option<&PrivateServer>,
) -> Result<(HttpResponse, Option<Duration>), String> {
    fetch_media(url, host, max_bytes, timeout, allowed, server).map(|(response, retry, _)| (response, retry))
}

/// Return an optional storage lifetime alongside the response and retry delay.
pub fn fetch_media(
    url: &str,
    host: &str,
    max_bytes: usize,
    timeout: Duration,
    allowed: impl Fn() -> bool,
    server: Option<&PrivateServer>,
) -> Result<(HttpResponse, Option<Duration>, Option<Duration>), String> {
    if timeout.is_zero() {
        return Err(DENIED.into());
    }
    let (uri, name) = target(url)?;
    if !name.eq_ignore_ascii_case(host) {
        return Err("host does not match the approved domain".into());
    }
    let agent = agent_for(timeout, server);
    if !allowed() {
        return Err(DENIED.into());
    }
    let response = agent.get(uri).call().map_err(|_| "HTTPS request failed")?;
    let status = response.status().as_u16();
    let retry_after = response.headers().get("retry-after").and_then(|value| value.to_str().ok());
    let delay = retry_after.and_then(|value| super::retry_delay(value, super::unix_now()));
    let lifetime = storage_lifetime(response.headers());
    let (response, retry) = finish(status, delay, response.into_body().into_reader(), max_bytes, allowed)?;
    Ok((response, retry, lifetime))
}

pub(super) fn storage_lifetime(headers: &ureq::http::HeaderMap) -> Option<Duration> {
    limited_lifetime(headers, 86_400)
}

pub(super) fn limited_lifetime(headers: &ureq::http::HeaderMap, limit: u64) -> Option<Duration> {
    let mut seconds = limit;
    for header in headers.get_all("cache-control") {
        for directive in header.to_str().ok()?.split(',') {
            let mut parts = directive.trim().splitn(2, '=');
            match parts.next()?.trim().to_ascii_lowercase().as_str() {
                "no-store" | "no-cache" | "must-revalidate" => return None,
                "max-age" => seconds = seconds.min(parts.next()?.trim().trim_matches('"').parse::<u64>().ok()?),
                _ => {}
            }
        }
    }
    if let Some(age) = headers.get("age") {
        seconds = seconds.saturating_sub(age.to_str().ok()?.parse().ok()?);
    }
    (seconds > 0).then(|| Duration::from_secs(seconds))
}

fn finish(
    status: u16,
    delay: Option<Duration>,
    reader: impl Read,
    max_bytes: usize,
    allowed: impl Fn() -> bool,
) -> Result<(HttpResponse, Option<Duration>), String> {
    if !allowed() {
        return Err(DENIED.into());
    }
    let body = match status {
        200..=299 => read_body(reader, max_bytes, allowed)?,
        400..=599 => Vec::new(),
        _ => return Err(format!("HTTP status {status}")),
    };
    Ok((HttpResponse { status, body }, if status == 429 { delay } else { None }))
}

pub(super) fn agent(timeout: std::time::Duration) -> ureq::Agent {
    agent_for(timeout, None)
}

pub(super) fn agent_for(timeout: Duration, server: Option<&PrivateServer>) -> ureq::Agent {
    configured_agent(timeout.min(super::REQUEST_TIMEOUT), None, server)
}

fn package_agent() -> ureq::Agent {
    // Allow time to transfer a large package, while still bounding each stalled read.
    configured_agent(PACKAGE_TIMEOUT, Some(super::REQUEST_TIMEOUT), None)
}

fn configured_agent(timeout: Duration, phase: Option<Duration>, server: Option<&PrivateServer>) -> ureq::Agent {
    let config = ureq::Agent::config_builder()
        .tls_config(super::tls_config())
        .user_agent(super::USER_AGENT)
        .timeout_global(Some(timeout))
        .timeout_resolve(phase)
        .timeout_connect(phase)
        .timeout_send_request(phase)
        .timeout_recv_response(phase)
        .timeout_per_read(phase)
        .proxy(None)
        .https_only(true)
        .max_redirects(0)
        .accept_encoding("identity")
        .http_status_as_error(false)
        .build();
    ureq::Agent::with_parts(config, DefaultConnector::default(), PluginResolver(server.cloned()))
}

pub(super) fn read_body(reader: impl Read, max_bytes: usize, allowed: impl Fn() -> bool) -> Result<Vec<u8>, String> {
    read_bounded(reader, max_bytes, allowed).map_err(|error| {
        match error {
            PackageFetchError::Denied => DENIED,
            PackageFetchError::Retrieval => "failed to read HTTPS response",
            PackageFetchError::Size => honeyamp_plugins::broker::RESPONSE_TOO_LARGE,
        }
        .into()
    })
}

fn read_bounded(
    mut reader: impl Read,
    max_bytes: usize,
    allowed: impl Fn() -> bool,
) -> Result<Vec<u8>, PackageFetchError> {
    let mut body = Vec::new();
    let mut buffer = [0; 8192];
    loop {
        if !allowed() {
            return Err(PackageFetchError::Denied);
        }
        let count = reader.read(&mut buffer).map_err(|_| PackageFetchError::Retrieval)?;
        if count == 0 {
            return if allowed() { Ok(body) } else { Err(PackageFetchError::Denied) };
        }
        if count > max_bytes - body.len() {
            return Err(PackageFetchError::Size);
        }
        body.extend_from_slice(&buffer[..count]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn private_access_requires_one_explicit_pin() {
        use crate::config::Config;
        assert!(Config::default().network.private_server.is_none());
        assert!(Config::after_load_error().network.private_server.is_none());
        let parse = |host: &str, address: &str| {
            Config::from_toml(&format!(
                r#"[network.private_server]
plugin = "music"
host = "{host}"
address = "{address}"
"#
            ))
        };
        for invalid in ["localhost", "example.org/path", "example.org:443", "*.example.org", "10.1.1.1", "x.local"] {
            assert!(parse(invalid, "10.1.1.1").is_err());
        }
        let host = "music.example.org";
        for invalid in ["127.0.0.1", "169.254.169.254", "100.64.0.1", "8.8.8.8", "::1", "::ffff:a00:1", "fe80::1"] {
            assert!(parse(host, invalid).is_err());
        }
        for ip in ["10.1.1.1", "192.168.10.2", "172.20.2.3", "fd00::1"] {
            let server = parse(host, ip).unwrap().config.network.private_server.unwrap();
            assert_eq!(server.plugin(), "music");
            assert!(!format!("{server:?}").contains(ip));
            let private = SocketAddr::new(ip.parse().unwrap(), 443);
            let public = "8.8.8.8:443".parse().unwrap();
            let other = "10.1.2.3:443".parse().unwrap();
            assert!(!PluginResolver(None).permits(host, &[private]));
            let resolver = PluginResolver(Some(server));
            assert!(resolver.permits("MUSIC.example.org", &[private]));
            assert!(!resolver.permits(host, &[]));
            assert!(!resolver.permits(host, &[public]));
            assert!(!resolver.permits(host, &[private, public]));
            assert!(!resolver.permits(host, &[private, other]));
            assert!(!resolver.permits(host, &[SocketAddr::new(private.ip(), 80)]));
            assert!(!resolver.permits("cdn.music.example.org", &[private]));
            assert!(resolver.permits("cdn.music.example.org", &[public]));
        }
    }

    #[test]
    fn validates_the_whole_authority() {
        assert_eq!(domain("https://API.example.org:443/path?q=a%20b").unwrap(), "api.example.org");
        for url in [
            "http://example.org",
            "https://example.org:8443",
            "https://example.org:",
            "https://example.org:99999",
            "https://user:secret@example.org/",
            "https://@example.org",
            "https://example.org#fragment",
            "https://localhost",
            "https://service.local",
            "https://example.org.",
            "https://test..org",
            "https://127.1",
            "https://0x7f.0x1",
            "https://[::1]",
            "https://8.8.8.8",
        ] {
            assert_eq!(domain(url).unwrap_err(), INVALID_URL, "{url}");
        }
    }

    #[test]
    fn checks_host_and_consent_before_sending() {
        let url = "https://api.example.org/private";
        assert!(fetch(url, "example.org", 1, || panic!("wrong host")).is_err());
        assert_eq!(fetch(url, "api.example.org", 1, || false).unwrap_err(), DENIED);
        assert_eq!(fetch_status_for(url, "api.example.org", 1, Duration::ZERO, || true).unwrap_err(), DENIED);
    }

    #[test]
    fn only_package_transfers_get_a_longer_deadline() {
        let package = package_agent();
        let config = package.config();
        let limits = config.timeouts();
        let normal = crate::net::REQUEST_TIMEOUT;
        assert_eq!(limits.global, Some(Duration::from_secs(120)));
        assert_eq!(limits.resolve, Some(normal));
        assert_eq!(limits.connect, Some(normal));
        assert_eq!(limits.send_request, Some(normal));
        assert_eq!(limits.recv_response, Some(normal));
        assert_eq!(config.timeout_per_read(), Some(normal));
        assert_eq!(limits.recv_body, None);
        assert!(config.https_only() && config.proxy().is_none());
        assert_eq!(config.max_redirects(), 0);
        assert_eq!(agent(PACKAGE_TIMEOUT).config().timeouts().global, Some(normal));
        let short = Duration::from_secs(2);
        assert_eq!(agent_for(short, None).config().timeouts().global, Some(short));
    }

    #[test]
    fn package_preflight_checks_the_signed_url_size_and_consent() {
        let mut release = Release {
            id: "example.cloud".into(),
            version: "1.0.0".parse().unwrap(),
            url: "https://example.org/cloud.hamp".into(),
            size: 3,
            sha256: [0; 32],
        };
        assert_eq!(fetch_package(&release, || false), Err(PackageFetchError::Denied));
        for size in [0, MAX_PACKAGE as u64 + 1, u64::MAX] {
            release.size = size;
            assert_eq!(fetch_package(&release, || panic!()), Err(PackageFetchError::Size));
        }
        release.size = 3;
        release.url = "https://127.0.0.1/cloud.hamp".into();
        assert_eq!(fetch_package(&release, || panic!()), Err(PackageFetchError::Retrieval));
    }

    fn package_reply(status: u16, reader: impl Read + Send + Sync + 'static) -> Response<ureq::Body> {
        Response::builder().status(status).body(ureq::Body::builder().reader(reader)).unwrap()
    }

    #[test]
    fn packages_require_the_exact_byte_count_even_without_content_length() {
        let reply = |bytes: &'static [u8]| package_response(Ok(package_reply(200, bytes)), 3, || true);
        assert_eq!(reply(b"abc").unwrap(), b"abc");
        assert_eq!(reply(b"ab"), Err(PackageFetchError::Size));
        assert_eq!(reply(b"abcd"), Err(PackageFetchError::Size));
        let body = || Ok(package_reply(200, std::io::repeat(1).take(8193)));
        assert_eq!(package_response(body(), 8193, || true).unwrap().len(), 8193);
        assert_eq!(package_response(body(), 8192, || true), Err(PackageFetchError::Size));
        for status in [206, 302, 404, 503] {
            let result = package_response(Ok(package_reply(status, b"private".as_slice())), 3, || true);
            assert_eq!(result, Err(PackageFetchError::Retrieval));
        }
    }

    #[test]
    fn a_stalled_package_is_a_retrieval_error_unless_consent_was_revoked() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};

        struct Stalled(Arc<AtomicBool>);
        impl Read for Stalled {
            fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
                self.0.store(false, Ordering::Relaxed);
                Err(std::io::ErrorKind::TimedOut.into())
            }
        }
        let granted = Arc::new(AtomicBool::new(true));
        let stalled = || Ok(package_reply(200, b"abc".as_slice().chain(Stalled(granted.clone()))));
        let denied = package_response(stalled(), 3, || granted.load(Ordering::Relaxed));
        assert_eq!(denied, Err(PackageFetchError::Denied));
        assert_eq!(package_response(stalled(), 3, || true), Err(PackageFetchError::Retrieval));
        assert_eq!(package_response(Err(ureq::Error::HostNotFound), 3, || true), Err(PackageFetchError::Retrieval));
        assert_eq!(package_response(Err(ureq::Error::HostNotFound), 3, || false), Err(PackageFetchError::Denied));
    }

    #[test]
    fn media_lifetime_honors_revalidation_and_age() {
        let mut headers = ureq::http::HeaderMap::new();
        headers.insert("cache-control", "private, max-age=60".parse().unwrap());
        headers.insert("age", "10".parse().unwrap());
        assert_eq!(storage_lifetime(&headers), Some(Duration::from_secs(50)));
        headers.append("cache-control", "No-Store".parse().unwrap());
        assert_eq!(storage_lifetime(&headers), None);
        headers.insert("cache-control", "no-cache".parse().unwrap());
        assert_eq!(storage_lifetime(&headers), None);
    }

    #[test]
    fn error_statuses_never_expose_bodies_or_redirects() {
        let delay = Some(Duration::from_secs(30));
        let reply = |status, allowed| finish(status, delay, b"private".as_slice(), 1, || allowed);
        for status in [401, 403, 429, 503] {
            let (response, retry) = reply(status, true).unwrap();
            assert_eq!(response, HttpResponse { status, body: Vec::new() });
            assert_eq!(retry, if status == 429 { delay } else { None });
            assert_eq!(reply(status, false).unwrap_err(), DENIED);
        }
        for status in [301, 302, 307, 308] {
            assert!(reply(status, true).is_err());
        }
    }

    #[test]
    fn restricts_dns_answers_to_public_addresses() {
        for ip in [
            "0.1.2.3",
            "10.0.0.1",
            "100.64.0.1",
            "127.0.0.1",
            "169.254.169.254",
            "172.31.0.1",
            "192.0.0.1",
            "192.0.2.1",
            "192.168.1.1",
            "198.18.0.1",
            "224.0.0.1",
            "255.255.255.255",
            "::1",
            "::ffff:7f00:1",
            "64:ff9b::1",
            "2001::1",
            "2001:db8::1",
            "2002::1",
            "3fff::1",
            "fc00::1",
            "fe80::1",
            "ff02::1",
        ] {
            assert!(!public_address(ip.parse().unwrap()), "{ip}");
        }
        assert!(public_address("8.8.8.8".parse().unwrap()));
        assert!(public_address("2606:4700:4700::1111".parse().unwrap()));
    }

    #[test]
    fn rejects_truncation_and_revocation() {
        assert_eq!(read_body(&b"abc"[..], 3, || true).unwrap(), b"abc");
        assert!(read_body(&b"abcd"[..], 3, || true).is_err());
        let granted = Cell::new(true);
        assert_eq!(read_body(&b"abc"[..], 3, || granted.replace(false)).unwrap_err(), DENIED);
    }
}
