//! Check the same byte ranges used by the decoder without opening a track or filling its cache.

use super::{CHUNK, RANGE_TIMEOUT, Targets, check_status, follow, plugin_http, range_size, sequential, strong_etag};
use std::io::{self, ErrorKind, Read};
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
) -> io::Result<bool> {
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
            .map_err(|_| io::Error::other(honeyamp_i18n::tr("plugins-stream-network").to_string()))
    })
}

fn probe(
    url: &str,
    targets: &Targets,
    deadline: Instant,
    allowed: impl Fn() -> bool,
    mut send: impl FnMut(&Uri, Duration) -> io::Result<Response<Body>>,
) -> io::Result<bool> {
    let (origin, _) = plugin_http::target(url).map_err(|e| io::Error::new(ErrorKind::InvalidInput, e))?;
    let end = deadline.min(Instant::now() + RANGE_TIMEOUT);
    let remaining = || -> io::Result<Duration> {
        if !allowed() {
            return Err(ErrorKind::PermissionDenied.into());
        }
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() { Err(ErrorKind::TimedOut.into()) } else { Ok(left) }
    };
    let response = follow(&origin, targets, |target| send(target, remaining()?))?;
    remaining()?;
    check_status(&response, crate::net::playback::rate_limited)?;
    if response.status() == 200 {
        // The server ignored Range. Validate the framing and drop the full body unread.
        sequential::content_length(response.headers())?;
        remaining()?;
        return Ok(false);
    }
    let (total, _) = range_size(&response, 0, 0)?;
    let seekable = total <= CHUNK || strong_etag(response.headers())?.is_some();
    // A second byte is enough to detect an oversized response.
    let body = response.into_body().into_reader().take(2);
    let data = plugin_http::read_body(body, 1, || remaining().is_ok());
    remaining()?;
    if data.map_err(io::Error::other)?.len() != 1 {
        return Err(ErrorKind::UnexpectedEof.into());
    }
    Ok(seekable)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    const URL: &str = "https://music.example.org/song";

    fn partial(range: &str, data: &'static [u8]) -> Response<Body> {
        Response::builder()
            .status(206)
            .header("content-range", range)
            .header("content-length", "1")
            .body(Body::builder().data(data))
            .unwrap()
    }

    fn classify(response: Response<Body>) -> io::Result<bool> {
        let mut reply = Some(response);
        probe(URL, &Targets::default(), Instant::now() + RANGE_TIMEOUT, || true, |_, _| Ok(reply.take().unwrap()))
    }

    #[test]
    fn invalid_origins_fail_before_the_first_request() {
        let end = Instant::now() + RANGE_TIMEOUT;
        for url in ["http://music.example.org", "https://user@music.example.org", "https://127.0.0.1"] {
            let result = crate::net::stream::probe_seekable(url, &Targets::default(), end, || panic!());
            assert_eq!(result.unwrap_err().kind(), ErrorKind::InvalidInput);
        }
    }

    #[test]
    fn only_a_track_spanning_multiple_chunks_needs_a_strong_tag() {
        for (total, tag, seekable) in [
            (1, None, true),
            (CHUNK, None, true),
            (CHUNK + 1, None, false),
            (CHUNK + 1, Some("W/\"weak\""), false),
            (CHUNK + 1, Some("\"version-1\""), true),
        ] {
            let mut response = partial(&format!("bytes 0-0/{total}"), b"a");
            if let Some(tag) = tag {
                response.headers_mut().insert("etag", tag.parse().unwrap());
            }
            assert_eq!(classify(response).unwrap(), seekable);
        }
    }

    #[test]
    fn a_full_response_is_sequential_only_if_well_framed() {
        let full = Response::builder().header("content-length", "3").body(Body::builder().data(b"abc")).unwrap();
        assert!(!classify(full).unwrap());
        let chunked = Response::builder().header("transfer-encoding", "chunked").body(Body::builder().data(b"abc"));
        assert!(!classify(chunked.unwrap()).unwrap());
        for builder in [
            Response::builder().header("content-length", "0"),
            Response::builder().header("content-encoding", "gzip"),
            Response::builder().header("content-range", "bytes 0-0/2"),
        ] {
            assert!(classify(builder.body(Body::builder().data(b"a")).unwrap()).is_err());
        }
    }

    #[test]
    fn ambiguous_truncated_or_oversized_ranges_are_errors() {
        let mut missing = partial("bytes 0-0/2", b"a");
        missing.headers_mut().remove("content-length");
        let mut duplicate = partial("bytes 0-0/900000", b"a");
        for tag in ["\"one\"", "\"two\""] {
            duplicate.headers_mut().append("etag", tag.parse().unwrap());
        }
        for response in [
            missing,
            duplicate,
            partial("bytes 0-0/0", b"a"),
            partial("bytes 0-0/*", b"a"),
            partial("bytes 1-1/2", b"a"),
            partial("bytes 0-1/2", b"a"),
            partial("bytes 0-0/2", b""),
            partial("bytes 0-0/2", b"ab"),
        ] {
            assert!(classify(response).is_err());
        }
    }

    #[test]
    fn network_and_http_errors_cannot_select_sequential_playback() {
        for status in [401, 403, 416, 503] {
            let reply = Response::builder().status(status).body(Body::builder().data(b"private details")).unwrap();
            let error = classify(reply).unwrap_err().to_string();
            assert!(error.contains(&status.to_string()));
            assert!(!error.contains("private details"));
        }
        let failure = probe(
            URL,
            &Targets::default(),
            Instant::now() + RANGE_TIMEOUT,
            || true,
            |_, _| Err(ErrorKind::ConnectionReset.into()),
        );
        assert_eq!(failure.unwrap_err().kind(), ErrorKind::ConnectionReset);
    }

    #[test]
    fn every_hop_and_the_result_require_a_live_grant_and_deadline() {
        let targets = Targets::new("music.example.org", vec!["cdn.example.org".into()], vec![], None);
        let end = Instant::now() + RANGE_TIMEOUT;
        let denied = probe(URL, &targets, end, || false, |_, _| panic!());
        assert_eq!(denied.unwrap_err().kind(), ErrorKind::PermissionDenied);
        let late = probe(URL, &targets, Instant::now(), || true, |_, _| panic!());
        assert_eq!(late.unwrap_err().kind(), ErrorKind::TimedOut);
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
                assert!(result.unwrap());
            } else {
                assert_eq!(result.unwrap_err().kind(), ErrorKind::PermissionDenied);
            }
        }
    }
}
