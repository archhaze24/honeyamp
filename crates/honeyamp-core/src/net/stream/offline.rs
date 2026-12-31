//! Check complete recordings for service pins and user-requested MP3 exports.

use super::{Access, Allowed, Body, Framing, Response, StreamReader, Targets, buffered, framing, sequential};
use crate::net::{
    offline::{Error, MAX_BYTES, Restriction, Result},
    unix_now,
};
use std::{
    io::{self, ErrorKind, Read},
    sync::{Arc, atomic::AtomicBool},
};

pub(in crate::net) fn download(
    url: String,
    single: bool,
    allowed: Allowed,
    cancelled: Arc<AtomicBool>,
    targets: Targets,
) -> Result<(Vec<u8>, u64)> {
    if single {
        let access = Access { allowed, cancelled };
        #[cfg(test)]
        if url == crate::net::playback::tests::TONE {
            let bytes = super::playback_tests::tone(10);
            let response =
                Response::builder().header("content-length", bytes.len()).body(Body::builder().data(bytes)).unwrap();
            return whole(response, access);
        }
        let response = sequential::response(&url, &access, &targets)?;
        return whole(response, access);
    }
    #[cfg(test)]
    if url == crate::net::playback::tests::TONE {
        return ranges(StreamReader::tone(allowed, cancelled, None)?);
    }
    ranges(StreamReader::open_granted(url, allowed, cancelled, targets)?)
}

fn recording_deadline(expected: u64, expires: Option<u64>) -> Result<u64> {
    if expected > MAX_BYTES {
        return Err(Error::Restricted(Restriction::TooLarge));
    }
    if expected == 0 {
        return Err(Error::Restricted(Restriction::NotCacheable));
    }
    expires.ok_or(Error::Restricted(Restriction::NotCacheable))
}

fn recording_buffer(expected: u64) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(expected as usize).map_err(|_| io::Error::from(ErrorKind::OutOfMemory))?;
    Ok(bytes)
}

struct Recording {
    reader: sequential::Reader,
    size: u64,
    expires: u64,
}

impl Read for Recording {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.expires <= unix_now() {
            return Err(ErrorKind::PermissionDenied.into());
        }
        self.reader.read(buf)
    }
}

pub(in crate::net) fn open_export(
    url: &str,
    allowed: Allowed,
    cancelled: Arc<AtomicBool>,
    targets: &Targets,
) -> io::Result<impl Read + use<>> {
    let access = Access { allowed, cancelled };
    let response = sequential::response(url, &access, targets)?;
    recording(response, access).map_err(|error| match error {
        Error::Transfer(error) => error,
        _ => ErrorKind::PermissionDenied.into(),
    })
}

fn recording(response: Response<Body>, access: Access) -> Result<Recording> {
    // The sequential reader rejects zero or invalid lengths before it exposes remaining().
    if response.status() == 200 && matches!(framing::content_length(response.headers()), Err(Framing::FullLength)) {
        access.check()?;
        return Err(Error::Restricted(Restriction::NotCacheable));
    }
    let expires = buffered::expiry(response.headers(), unix_now(), true);
    let reader = sequential::Reader::from_response(response, access)?;
    let size = reader.remaining().ok_or(Restriction::NotCacheable)?;
    Ok(Recording { reader, size, expires: recording_deadline(size, expires)? })
}

fn whole(response: Response<Body>, access: Access) -> Result<(Vec<u8>, u64)> {
    let Recording { mut reader, size: expected, expires } = recording(response, access.clone())?;
    let mut bytes = recording_buffer(expected)?;
    reader.read_to_end(&mut bytes)?;
    access.check()?;
    if bytes.len() as u64 != expected || expires <= unix_now() {
        return Err(Error::Incomplete);
    }
    Ok((bytes, expires))
}

fn ranges(mut reader: StreamReader) -> Result<(Vec<u8>, u64)> {
    reader.access.check()?;
    let expected = reader.len_bytes();
    let mut expires = recording_deadline(expected, reader.chunk.expires)?;
    let mut bytes = recording_buffer(expected)?;
    loop {
        if expires <= unix_now() {
            return Err(Error::Incomplete);
        }
        bytes.extend_from_slice(&reader.chunk.data);
        if bytes.len() as u64 == expected {
            return Ok((bytes, expires));
        }
        reader.chunk = reader.range(bytes.len() as u64)?;
        reader.access.check()?;
        expires = expires.min(reader.chunk.expires.ok_or(Restriction::NotCacheable)?);
    }
}

#[cfg(test)]
mod tests {
    use super::super::{CHUNK, Fetch};
    use super::*;

    fn access() -> Access {
        Access { allowed: Arc::new(|| true), cancelled: Arc::default() }
    }

    fn http_error(status: u16) -> Response<Body> {
        Response::builder().status(status).header("cache-control", "no-store").body(Body::builder().data(b"")).unwrap()
    }

    #[test]
    fn a_long_grant_can_outlast_the_ordinary_cache_but_never_override_http() {
        let now = unix_now();
        let mut headers = ureq::http::HeaderMap::new();
        assert_eq!(buffered::expiry(&headers, now, false), Some(now + 86_400));
        assert!(buffered::expiry(&headers, now, true).unwrap() > now + 604_800);
        headers.insert("cache-control", "max-age=172800".parse().unwrap());
        headers.insert("age", "45".parse().unwrap());
        assert_eq!(buffered::expiry(&headers, now, true), Some(now + 172_755));
        assert_eq!(buffered::expiry(&headers, now, false), Some(now + 86_355));
        headers.insert("cache-control", "no-store".parse().unwrap());
        assert_eq!(buffered::expiry(&headers, now, true), None);
    }

    #[test]
    fn a_single_get_can_be_tagged_without_a_range_or_etag_but_must_finish() {
        let audio = b"\xff\xfb\x90\x64synthetic test data";
        for len in [audio.len(), audio.len() + 1] {
            let reply = Response::builder().header("content-length", len).body(Body::builder().data(audio)).unwrap();
            let mut input = recording(reply, access()).unwrap();
            let mut file = vec![];
            let result = honeyamp_library::export::write_mp3(&mut input, &mut file, None, &[(b"TIT2", "Rain".into())]);
            if len == audio.len() {
                assert!(result.unwrap());
                assert!(file.starts_with(b"ID3"));
                assert!(file.ends_with(audio));
            } else {
                assert_eq!(result.unwrap_err().kind(), ErrorKind::ConnectionAborted);
            }
        }
    }

    #[test]
    fn an_open_export_stops_on_cancellation_revocation_or_expiry() {
        use std::sync::atomic::Ordering;
        for reason in ["cancel", "revoke", "expire"] {
            let reply = Response::builder().header("content-length", 3).body(Body::builder().data(b"abc")).unwrap();
            let grant = Arc::new(AtomicBool::new(true));
            let live = grant.clone();
            let check = Access { allowed: Arc::new(move || live.load(Ordering::Acquire)), ..access() };
            let mut file = recording(reply, check.clone()).unwrap();
            file.read_exact(&mut [0]).unwrap();
            match reason {
                "cancel" => check.cancelled.store(true, Ordering::Release),
                "revoke" => grant.store(false, Ordering::Release),
                _ => file.expires = unix_now(),
            }
            assert_eq!(file.read(&mut [0]).unwrap_err().kind(), ErrorKind::PermissionDenied);
        }
    }

    #[test]
    fn whole_distinguishes_the_size_limit_from_storage_restrictions() {
        let reply =
            Response::builder().header("content-length", MAX_BYTES + 1).body(Body::builder().data(b"")).unwrap();
        assert!(matches!(whole(reply, access()), Err(Error::Restricted(Restriction::TooLarge))));
        for directive in ["no-store", "no-cache", "must-revalidate", "max-age=0"] {
            let reply = Response::builder()
                .header("content-length", 3)
                .header("cache-control", directive)
                .body(Body::builder().data(b"abc"))
                .unwrap();
            assert!(matches!(whole(reply, access()), Err(Error::Restricted(Restriction::NotCacheable))));
        }
        for builder in [
            Response::builder(),
            Response::builder().header("transfer-encoding", "chunked"),
            Response::builder().header("content-length", 0),
            Response::builder().header("content-length", "unknown"),
        ] {
            let reply = builder.body(Body::builder().data(b"abc")).unwrap();
            assert!(matches!(whole(reply, access()), Err(Error::Restricted(Restriction::NotCacheable))));
        }
        let reply = Response::builder()
            .header("content-length", 3)
            .header("cache-control", "max-age=120")
            .body(Body::builder().data(b"abc"))
            .unwrap();
        let (bytes, expires) = whole(reply, access()).unwrap();
        assert_eq!(bytes, b"abc");
        assert!(expires > unix_now() && expires <= unix_now() + 120);
    }

    #[test]
    fn whole_keeps_http_errors_revocation_and_short_reads_as_transfer_failures() {
        assert!(matches!(whole(http_error(503), access()), Err(Error::Transfer(_))));
        let denied = Access { allowed: Arc::new(|| false), ..access() };
        let reply = Response::new(Body::builder().data(b"abc"));
        assert!(matches!(whole(reply, denied), Err(Error::Transfer(e)) if e.kind() == ErrorKind::PermissionDenied));
        let reply = Response::builder().header("content-length", 4).body(Body::builder().data(b"abc")).unwrap();
        assert!(matches!(whole(reply, access()), Err(Error::Transfer(e)) if e.kind() == ErrorKind::ConnectionAborted));
    }

    fn partial(start: u64, total: u64, directive: &str) -> Response<Body> {
        let count = CHUNK.min(total - start);
        let end = start + count - 1;
        Response::builder()
            .status(206)
            .header("content-range", format!("bytes {start}-{end}/{total}"))
            .header("content-length", count)
            .header("cache-control", directive)
            .header("etag", "\"one\"")
            .body(Body::builder().data(vec![3; count as usize]))
            .unwrap()
    }

    fn reader(fetch: Fetch) -> StreamReader {
        StreamReader::new(fetch, Arc::new(|| true), Arc::default(), None).unwrap()
    }

    #[test]
    fn ranges_reject_oversized_or_uncacheable_recordings_after_the_first_chunk() {
        let first = |total, directive: &'static str| {
            reader(Arc::new(move |start, _, _| {
                assert_eq!(start, 0);
                Ok(partial(start, total, directive))
            }))
        };
        assert!(matches!(ranges(first(MAX_BYTES + 1, "private")), Err(Error::Restricted(Restriction::TooLarge))));
        assert!(matches!(ranges(first(MAX_BYTES, "no-store")), Err(Error::Restricted(Restriction::NotCacheable))));
    }

    #[test]
    fn every_range_must_allow_storage_until_the_earliest_expiration() {
        for directive in ["no-store", "no-cache", "must-revalidate", "max-age=20"] {
            let response = ranges(reader(Arc::new(move |start, _, _| {
                Ok(partial(start, CHUNK + 1, if start == 0 { "max-age=3600" } else { directive }))
            })));
            if directive == "max-age=20" {
                let (data, expires) = response.unwrap();
                assert_eq!(data.len() as u64, CHUNK + 1);
                assert!(expires > unix_now() && expires <= unix_now() + 20);
            } else {
                assert!(matches!(response, Err(Error::Restricted(Restriction::NotCacheable))));
            }
        }
    }

    #[test]
    fn ranges_keep_interrupted_transfers_and_http_errors_distinct_from_storage_policy() {
        let dropped = reader(Arc::new(|start, _, _| {
            if start != 0 {
                return Err(ErrorKind::ConnectionReset.into());
            }
            Ok(partial(start, CHUNK + 1, "private"))
        }));
        assert!(matches!(ranges(dropped), Err(Error::Transfer(e)) if e.kind() == ErrorKind::ConnectionReset));
        let failed = reader(Arc::new(|start, _, _| {
            if start == 0 {
                return Ok(partial(start, CHUNK + 1, "private"));
            }
            Ok(http_error(403))
        }));
        assert!(matches!(ranges(failed), Err(Error::Transfer(_))));
    }

    #[test]
    fn ranges_recheck_access_and_expiration_after_receiving_a_chunk() {
        let mut revoked = reader(Arc::new(|_, _, _| Ok(partial(0, 3, "no-store"))));
        revoked.access.allowed = Arc::new(|| false);
        assert!(matches!(ranges(revoked), Err(Error::Transfer(e)) if e.kind() == ErrorKind::PermissionDenied));
        let mut elapsed = reader(Arc::new(|_, _, _| Ok(partial(0, 3, "private"))));
        elapsed.chunk.expires = Some(unix_now());
        assert!(matches!(ranges(elapsed), Err(Error::Incomplete)));
    }
}
