//! A single response for servers that cannot guarantee stable random access.
use super::{Access, Allowed, RANGE_TIMEOUT, follow, framing::content_length, invalid, plugin_http};
use honeyamp_audio::MediaSource;
use std::{
    io::{self, ErrorKind, Read, Seek, SeekFrom},
    sync::{Arc, Mutex, atomic::AtomicBool},
    time::Instant,
};
use ureq::{Body, http::Response};

pub(in crate::net) fn open(
    url: &str,
    allowed: Allowed,
    cancelled: Arc<AtomicBool>,
    targets: &super::Targets,
) -> io::Result<Box<dyn MediaSource>> {
    let access = Access { allowed, cancelled };
    let response = response(url, &access, targets)?;
    Reader::from_response(response, access).map(|r| Box::new(r) as Box<dyn MediaSource>)
}

pub(super) fn response(url: &str, access: &Access, targets: &super::Targets) -> io::Result<Response<Body>> {
    let (origin, _) = plugin_http::target(url).map_err(|_| invalid())?;
    let agent = plugin_http::agent_for(RANGE_TIMEOUT, targets.server.as_ref());
    let deadline = Instant::now() + RANGE_TIMEOUT;
    follow(&origin, targets, |target| {
        access.check()?;
        let left = deadline.checked_duration_since(Instant::now()).ok_or(ErrorKind::TimedOut)?;
        // Do not charge time spent playing or paused to the network timeout.
        agent
            .get(target.clone())
            .config()
            .timeout_global(None)
            .timeout_resolve(Some(left))
            .timeout_connect(Some(left))
            .timeout_send_request(Some(left))
            .timeout_recv_response(Some(left))
            .timeout_per_read(Some(RANGE_TIMEOUT))
            .build()
            .header("Accept-Encoding", "identity")
            .call()
            .map_err(|_| io::Error::other("audio request failed"))
    })
}

pub(super) struct Reader {
    access: Access,
    // MediaSource requires Sync even though reads use an exclusive reference.
    body: Mutex<Box<dyn Read + Send>>,
    remaining: Option<u64>,
}

impl Reader {
    pub(super) fn remaining(&self) -> Option<u64> {
        self.remaining
    }

    pub(super) fn from_response(response: Response<Body>, access: Access) -> io::Result<Self> {
        access.check()?;
        super::check_status(&response, super::super::playback::rate_limited)?;
        if response.status() != 200 {
            return Err(invalid());
        }
        let remaining = content_length(response.headers())?;
        Ok(Self { access, body: Mutex::new(Box::new(response.into_body().into_reader())), remaining })
    }
}

impl Read for Reader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.access.check()?;
        if buf.is_empty() || self.remaining == Some(0) {
            return Ok(0);
        }
        let limit = self.remaining.unwrap_or(u64::MAX).min(buf.len() as u64).min(64 * 1024) as usize;
        let result = self.body.get_mut().map_err(|_| invalid())?.read(&mut buf[..limit]);
        self.access.check()?;
        // The decoder treats UnexpectedEof as the end of the last audio packet.
        // A broken HTTP transfer must report a failed track instead.
        let truncated =
            || io::Error::new(ErrorKind::ConnectionAborted, honeyamp_i18n::tr("plugins-stream-network").to_string());
        let n = match result {
            Ok(0) if self.remaining.is_some() => return Err(truncated()),
            Err(error) if error.kind() == ErrorKind::UnexpectedEof => return Err(truncated()),
            result => result?,
        };
        if let Some(left) = &mut self.remaining {
            *left -= n as u64;
        }
        Ok(n)
    }
}

impl Seek for Reader {
    fn seek(&mut self, _: SeekFrom) -> io::Result<u64> {
        Err(ErrorKind::Unsupported.into())
    }
}

impl MediaSource for Reader {
    fn is_seekable(&self) -> bool {
        false
    }

    fn byte_len(&self) -> Option<u64> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::Ordering;

    fn access() -> Access {
        Access { allowed: Arc::new(|| true), cancelled: Arc::default() }
    }

    #[test]
    fn one_body_without_length_or_etag_never_seeks() {
        let response =
            Response::builder().header("transfer-encoding", "chunked").body(Body::builder().data(b"abc")).unwrap();
        let mut reader = Reader::from_response(response, access()).unwrap();
        assert!(!reader.is_seekable());
        assert_eq!(reader.byte_len(), None);
        assert_eq!(reader.seek(SeekFrom::Start(0)).unwrap_err().kind(), ErrorKind::Unsupported);
        let mut bytes = vec![];
        reader.read_to_end(&mut bytes).unwrap();
        assert_eq!(bytes, b"abc");
    }

    #[test]
    fn a_complete_body_ends_at_its_declared_length() {
        let response = Response::builder().header("content-length", 3).body(Body::builder().data(b"abc")).unwrap();
        let mut reader = Reader::from_response(response, access()).unwrap();
        assert_eq!(reader.read(&mut []).unwrap(), 0);
        assert_eq!(reader.remaining(), Some(3));
        let mut bytes = vec![];
        reader.read_to_end(&mut bytes).unwrap();
        assert_eq!(bytes, b"abc");
        assert_eq!(reader.remaining(), Some(0));
        assert_eq!(reader.read(&mut [0]).unwrap(), 0);
    }

    #[test]
    fn a_body_read_error_never_looks_like_the_end_of_the_track() {
        struct Broken(ErrorKind);

        impl Read for Broken {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                Err(self.0.into())
            }
        }

        for (error, expected) in
            [(ErrorKind::UnexpectedEof, ErrorKind::ConnectionAborted), (ErrorKind::TimedOut, ErrorKind::TimedOut)]
        {
            for builder in [
                Response::builder().header("content-length", 9),
                Response::builder().header("transfer-encoding", "chunked"),
            ] {
                let response = builder.body(Body::builder().reader(Broken(error))).unwrap();
                let mut reader = Reader::from_response(response, access()).unwrap();
                assert_eq!(reader.read(&mut [0]).unwrap_err().kind(), expected);
            }
        }
    }

    #[test]
    fn cancellation_and_revocation_stop_buffered_reads() {
        for cancel in [false, true] {
            let grant = Arc::new(AtomicBool::new(true));
            let live = grant.clone();
            let access = Access { allowed: Arc::new(move || live.load(Ordering::Acquire)), cancelled: Arc::default() };
            let mut reader = Reader::from_response(Response::new(Body::builder().data(b"abc")), access).unwrap();
            reader.read_exact(&mut [0]).unwrap();
            if cancel {
                reader.access.cancelled.store(true, Ordering::Release);
            } else {
                grant.store(false, Ordering::Release);
            }
            assert_eq!(reader.read(&mut [0]).unwrap_err().kind(), ErrorKind::PermissionDenied);
        }
    }

    #[test]
    fn rejects_partial_compressed_ambiguous_and_truncated_bodies() {
        for builder in [
            Response::builder().status(206),
            Response::builder().status(403),
            Response::builder().header("content-range", "bytes 0-2/9"),
            Response::builder().header("content-encoding", "gzip"),
            Response::builder().header("content-length", "3").header("transfer-encoding", "chunked"),
            Response::builder().header("content-length", "3").header("content-length", "3"),
        ] {
            assert!(Reader::from_response(builder.body(Body::builder().data(b"abc")).unwrap(), access()).is_err());
        }
        let response = Response::builder().header("content-length", "9").body(Body::builder().data(b"abc")).unwrap();
        let mut reader = Reader::from_response(response, access()).unwrap();
        assert_eq!(reader.read_to_end(&mut vec![]).unwrap_err().kind(), ErrorKind::ConnectionAborted);
    }
}
