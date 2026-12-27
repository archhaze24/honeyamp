//! Check the same byte ranges used by the decoder without opening a track or filling its cache.

use super::{
    CHUNK, Framing, RANGE_TIMEOUT, RedirectError, Targets, check_status, follow_checked, framing::content_length,
    plugin_http, range_size, strong_etag,
};
use plugin_http::{AudioProbe, ProbeError};
use std::io::{ErrorKind, Read};
use std::time::{Duration, Instant};
use ureq::{
    Body,
    http::{Response, Uri},
};

/// The caller checks the exact origin and supplies a live grant and cancellation check.
pub(in crate::net) fn probe_seekable(
    url: &str,
    targets: &Targets,
    deadline: Instant,
    allowed: impl Fn() -> bool,
) -> Result<AudioProbe, ProbeError> {
    let agent = plugin_http::agent_for(RANGE_TIMEOUT, targets.server.as_ref());
    probe(url, targets, deadline, allowed, |target, remaining| {
        agent
            .get(target.clone())
            .config()
            .timeout_global(Some(remaining))
            .build()
            .header("Accept-Encoding", "identity")
            .header("Range", "bytes=0-0")
            .call()
    })
}

fn transport_error(error: ureq::Error) -> ProbeError {
    match error {
        ureq::Error::Timeout(_) => ProbeError::Timeout,
        ureq::Error::Io(error) if error.kind() == ErrorKind::TimedOut => ProbeError::Timeout,
        ureq::Error::Io(_)
        | ureq::Error::HostNotFound
        | ureq::Error::ConnectionFailed
        | ureq::Error::Tls(_)
        | ureq::Error::Rustls(_) => ProbeError::Network,
        _ => ProbeError::Other,
    }
}

fn probe(
    url: &str,
    targets: &Targets,
    deadline: Instant,
    allowed: impl Fn() -> bool,
    mut send: impl FnMut(&Uri, Duration) -> Result<Response<Body>, ureq::Error>,
) -> Result<AudioProbe, ProbeError> {
    let (origin, _) = plugin_http::target(url).map_err(|_| ProbeError::Denied)?;
    let end = deadline.min(Instant::now() + RANGE_TIMEOUT);
    let remaining = || {
        if !allowed() {
            return Err(ProbeError::Denied);
        }
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() { Err(ProbeError::Timeout) } else { Ok(left) }
    };
    let response = follow_checked(
        &origin,
        targets,
        |target| send(target, remaining()?).map_err(transport_error),
        |error| match error {
            RedirectError::Denied => ProbeError::RedirectDenied,
            RedirectError::Invalid => ProbeError::InvalidRedirect,
        },
    );
    remaining()?;
    let response = response?;
    check_status(&response, crate::net::playback::rate_limited)
        .map_err(|_| ProbeError::Http(response.status().as_u16()))?;
    if response.status() == 200 {
        // The server ignored Range. Validate the framing and drop the full body unread.
        content_length(response.headers()).map_err(ProbeError::Framing)?;
        remaining()?;
        return Ok(AudioProbe::RangeIgnored);
    }
    let (total, _) = range_size(&response, 0, 0).map_err(ProbeError::Framing)?;
    let seekable = total <= CHUNK || strong_etag(response.headers()).map_err(ProbeError::Framing)?.is_some();
    // A second byte is enough to detect an oversized response.
    let mut body = response.into_body().into_reader().take(2);
    let mut read = || {
        let count = body.read(&mut [0; 2]);
        remaining()?;
        count.map_err(|error| match error.kind() {
            ErrorKind::UnexpectedEof => ProbeError::Framing(Framing::ShortBody),
            _ => transport_error(error.into()),
        })
    };
    remaining()?;
    match read()? {
        0 => return Err(ProbeError::Framing(Framing::ShortBody)),
        1 if read()? == 0 => {}
        _ => return Err(ProbeError::Framing(Framing::LongBody)),
    }
    Ok(if seekable { AudioProbe::Seekable } else { AudioProbe::NoStrongEtag })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    const URL: &str = "https://music.example.org/song";

    fn partial(range: &str, data: &'static [u8]) -> Response<Body> {
        partial_body(range, Body::builder().data(data))
    }

    fn partial_body(range: &str, body: Body) -> Response<Body> {
        Response::builder().status(206).header("content-range", range).header("content-length", "1").body(body).unwrap()
    }

    fn classify(response: Response<Body>) -> Result<AudioProbe, ProbeError> {
        let mut reply = Some(response);
        probe(URL, &Targets::default(), Instant::now() + RANGE_TIMEOUT, || true, |_, _| Ok(reply.take().unwrap()))
    }

    #[test]
    fn invalid_origins_fail_before_the_first_request() {
        let end = Instant::now() + RANGE_TIMEOUT;
        for url in ["http://music.example.org", "https://user@music.example.org", "https://127.0.0.1"] {
            let result = crate::net::stream::probe_seekable(url, &Targets::default(), end, || panic!());
            assert_eq!(result, Err(ProbeError::Denied));
        }
    }

    #[test]
    fn only_a_track_spanning_multiple_chunks_needs_a_strong_tag() {
        for (total, tag, outcome) in [
            (1, None, AudioProbe::Seekable),
            (CHUNK, None, AudioProbe::Seekable),
            (CHUNK + 1, None, AudioProbe::NoStrongEtag),
            (CHUNK + 1, Some("W/\"weak\""), AudioProbe::NoStrongEtag),
            (CHUNK + 1, Some("\"version-1\""), AudioProbe::Seekable),
        ] {
            let mut response = partial(&format!("bytes 0-0/{total}"), b"a");
            if let Some(tag) = tag {
                response.headers_mut().insert("etag", tag.parse().unwrap());
            }
            assert_eq!(classify(response), Ok(outcome));
        }
    }

    #[test]
    fn a_full_response_is_sequential_only_if_well_framed() {
        let full = Response::builder().header("content-length", "3").body(Body::builder().data(b"abc")).unwrap();
        assert_eq!(classify(full), Ok(AudioProbe::RangeIgnored));
        let chunked = Response::builder().header("transfer-encoding", "chunked").body(Body::builder().data(b"abc"));
        assert_eq!(classify(chunked.unwrap()), Ok(AudioProbe::RangeIgnored));
        let full = Response::builder;
        for (builder, reason) in [
            (full().header("content-length", "0"), Framing::FullLength),
            (full().header("content-length", "+2"), Framing::FullLength),
            (full().header("content-encoding", "gzip"), Framing::FullEncoding),
            (full().header("content-range", "bytes 0-0/2"), Framing::FullRange),
            (full().header("transfer-encoding", "gzip"), Framing::FullTransfer),
            (full().header("content-length", "5").header("transfer-encoding", "chunked"), Framing::FullConflict),
            (full().header("content-length", "5").header("content-length", "5"), Framing::DuplicateLength),
            (
                full().header("transfer-encoding", "chunked").header("transfer-encoding", "chunked"),
                Framing::DuplicateTransfer,
            ),
            (
                full().header("content-encoding", "identity").header("content-encoding", "identity"),
                Framing::DuplicateEncoding,
            ),
        ] {
            assert_eq!(classify(builder.body(Body::builder().data(b"a")).unwrap()), Err(ProbeError::Framing(reason)));
        }
    }

    #[test]
    fn ambiguous_truncated_or_oversized_ranges_report_the_failed_check() {
        let response = || partial("bytes 0-0/900000", b"a");
        let mut no_length = response();
        no_length.headers_mut().remove("content-length");
        let mut no_range = response();
        no_range.headers_mut().remove("content-range");
        let mut wrong_length = response();
        wrong_length.headers_mut().insert("content-length", "2".parse().unwrap());
        let mut duplicate = response();
        for tag in ["\"one\"", "\"two\""] {
            duplicate.headers_mut().append("etag", tag.parse().unwrap());
        }
        let mut unexpected = response();
        *unexpected.status_mut() = ureq::http::StatusCode::NO_CONTENT;
        for (reply, reason) in [
            (unexpected, Framing::Status),
            (no_length, Framing::MissingLength),
            (no_range, Framing::MissingRange),
            (wrong_length, Framing::RangeLength),
            (duplicate, Framing::DuplicateEtag),
            (partial("bytes 0-0/0", b"a"), Framing::InvalidTotal),
            (partial("bytes 0-0/*", b"a"), Framing::InvalidTotal),
            (partial("bytes 1-1/2", b"a"), Framing::Bounds),
            (partial("bytes 0-1/2", b"a"), Framing::Bounds),
            (partial("bytes 0-0/2", b""), Framing::ShortBody),
            (partial("bytes 0-0/2", b"ab"), Framing::LongBody),
        ] {
            assert_eq!(classify(reply), Err(ProbeError::Framing(reason)));
        }
        for (name, value, reason) in [
            ("content-length", "1", Framing::DuplicateLength),
            ("content-range", "bytes 0-0/900000", Framing::DuplicateRange),
            ("content-encoding", "gzip", Framing::RangeEncoding),
            ("transfer-encoding", "chunked", Framing::RangeTransfer),
            ("etag", "unquoted", Framing::Etag),
        ] {
            let mut reply = response();
            reply.headers_mut().append(name, value.parse().unwrap());
            assert_eq!(classify(reply), Err(ProbeError::Framing(reason)));
        }
    }

    #[test]
    fn network_and_http_errors_cannot_select_sequential_playback() {
        for status in [401, 403, 416, 503] {
            let reply = Response::builder().status(status).body(Body::builder().data(b"private details")).unwrap();
            assert_eq!(classify(reply), Err(ProbeError::Http(status)));
        }
        for (error, expected) in [
            (ureq::Error::Io(ErrorKind::ConnectionReset.into()), ProbeError::Network),
            (ureq::Error::Io(ErrorKind::PermissionDenied.into()), ProbeError::Network),
            (ureq::Error::Timeout(ureq::Timeout::Global), ProbeError::Timeout),
            (ureq::Error::Io(ErrorKind::TimedOut.into()), ProbeError::Timeout),
            (ureq::Error::BadUri("private details".into()), ProbeError::Other),
        ] {
            let mut error = Some(error);
            let end = Instant::now() + RANGE_TIMEOUT;
            let result = probe(URL, &Targets::default(), end, || true, |_, _| Err(error.take().unwrap()));
            assert_eq!(result, Err(expected));
        }
    }

    #[test]
    fn redirect_failures_never_include_the_destination() {
        for (location, cause) in [
            ("https://denied.example.org/song?query=private", ProbeError::RedirectDenied),
            ("http://denied.example.org/song?query=private", ProbeError::InvalidRedirect),
        ] {
            let reply = Response::builder()
                .status(302)
                .header("location", location)
                .body(Body::builder().data(b"private details"))
                .unwrap();
            assert_eq!(classify(reply), Err(cause));
        }
    }

    #[test]
    fn a_body_timeout_cannot_override_revocation_or_select_sequential_playback() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};

        struct Stalled(Arc<AtomicBool>);
        impl Read for Stalled {
            fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
                self.0.store(false, Ordering::Relaxed);
                Err(ErrorKind::TimedOut.into())
            }
        }

        let granted = Arc::new(AtomicBool::new(true));
        let reply = || partial_body("bytes 0-0/900000", Body::builder().reader(Stalled(granted.clone())));
        let result = probe(
            URL,
            &Targets::default(),
            Instant::now() + RANGE_TIMEOUT,
            || granted.load(Ordering::Relaxed),
            |_, _| Ok(reply()),
        );
        assert_eq!(result, Err(ProbeError::Denied));
        assert_eq!(classify(reply()), Err(ProbeError::Timeout));
    }

    #[test]
    fn every_hop_and_the_result_require_a_live_grant_and_deadline() {
        let targets = Targets::new("music.example.org", vec!["cdn.example.org".into()], vec![], None);
        let end = Instant::now() + RANGE_TIMEOUT;
        let denied = probe(URL, &targets, end, || false, |_, _| panic!());
        assert_eq!(denied, Err(ProbeError::Denied));
        let late = probe(URL, &targets, Instant::now(), || true, |_, _| panic!());
        assert_eq!(late, Err(ProbeError::Timeout));
        for revoke_on in [1, 2, 3] {
            let calls = Cell::new(0);
            let send = |target: &Uri, left: Duration| {
                assert!(left > Duration::ZERO && left <= RANGE_TIMEOUT);
                calls.set(calls.get() + 1);
                if target.host() == Some("music.example.org") {
                    Ok(Response::builder()
                        .status(307)
                        .header("location", "https://cdn.example.org/file")
                        .body(Body::builder().data(b""))
                        .unwrap())
                } else {
                    assert_eq!(target.host(), Some("cdn.example.org"));
                    Ok(partial("bytes 0-0/2", b"a"))
                }
            };
            let result = probe(URL, &targets, end, || calls.get() < revoke_on, send);
            assert_eq!(calls.get(), revoke_on.min(2));
            if revoke_on == 3 {
                assert_eq!(result, Ok(AudioProbe::Seekable));
            } else {
                assert_eq!(result, Err(ProbeError::Denied));
            }
        }
    }
}
