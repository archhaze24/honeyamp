//! Validate the complete HTTP representation before a service pin is committed.

use super::{Access, Allowed, Body, Response, StreamReader, Targets, buffered, invalid, sequential};
use crate::net::{offline::MAX_BYTES, unix_now};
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
) -> io::Result<(Vec<u8>, u64)> {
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

fn whole(response: Response<Body>, access: Access) -> io::Result<(Vec<u8>, u64)> {
    let expires = buffered::expiry(response.headers(), unix_now(), true);
    let mut reader = sequential::Reader::from_response(response, access.clone())?;
    let expires = expires.ok_or_else(invalid)?;
    let expected = reader.remaining().filter(|n| *n <= MAX_BYTES).ok_or_else(invalid)?;
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(expected as usize).map_err(|_| ErrorKind::OutOfMemory)?;
    reader.read_to_end(&mut bytes)?;
    access.check()?;
    if bytes.len() as u64 != expected || expires <= unix_now() {
        return Err(invalid());
    }
    Ok((bytes, expires))
}

fn ranges(mut reader: StreamReader) -> io::Result<(Vec<u8>, u64)> {
    let expected = reader.len_bytes();
    if expected == 0 || expected > MAX_BYTES {
        return Err(invalid());
    }
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(expected as usize).map_err(|_| ErrorKind::OutOfMemory)?;
    let mut expires = u64::MAX;
    loop {
        reader.access.check()?;
        expires = expires.min(reader.chunk.expires.ok_or_else(invalid)?);
        if expires <= unix_now() {
            return Err(invalid());
        }
        bytes.extend_from_slice(&reader.chunk.data);
        if bytes.len() as u64 == expected {
            return Ok((bytes, expires));
        }
        reader.chunk = reader.range(bytes.len() as u64)?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn access() -> Access {
        Access { allowed: Arc::new(|| true), cancelled: Arc::default() }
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
    fn one_response_needs_a_complete_finite_body_and_live_storage_permission() {
        for (size, directive) in
            [(Some(3), "no-store"), (Some(3), "max-age=0"), (Some(4), "private"), (None, "private")]
        {
            let mut builder = Response::builder().header("cache-control", directive);
            if let Some(size) = size {
                builder = builder.header("content-length", size);
            }
            assert!(whole(builder.body(Body::builder().data(b"abc")).unwrap(), access()).is_err());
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
    fn every_range_must_allow_storage_until_the_earliest_expiration() {
        use super::super::{CHUNK, Fetch};
        for directive in ["no-store", "no-cache", "max-age=20"] {
            let fetch: Fetch = Arc::new(move |start, last, _| {
                let end = last.min(CHUNK);
                let count = end + 1 - start;
                Ok(Response::builder()
                    .status(206)
                    .header("content-range", format!("bytes {start}-{end}/{}", CHUNK + 1))
                    .header("content-length", count)
                    .header("cache-control", if start == 0 { "max-age=3600" } else { directive })
                    .header("etag", "\"one\"")
                    .body(Body::builder().data(vec![3; count as usize]))
                    .unwrap())
            });
            let reader = StreamReader::new(fetch, Arc::new(|| true), Arc::default(), None).unwrap();
            let response = ranges(reader);
            if directive == "max-age=20" {
                let (data, expires) = response.unwrap();
                assert_eq!(data.len() as u64, CHUNK + 1);
                assert!(expires > unix_now() && expires <= unix_now() + 20);
            } else {
                assert!(response.is_err());
            }
        }
    }
}
