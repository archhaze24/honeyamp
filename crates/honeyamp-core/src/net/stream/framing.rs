//! Playback and the one-byte probe validate the same response headers.
//! Only the probe reports which check failed. It never includes a header value.

use super::{Body, HeaderError, HeaderMap, Response, header, invalid};
use std::io;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::net) enum Framing {
    Status,
    FullRange,
    FullEncoding,
    FullTransfer,
    FullConflict,
    FullLength,
    RangeEncoding,
    RangeTransfer,
    MissingRange,
    InvalidTotal,
    Bounds,
    MissingLength,
    RangeLength,
    Etag,
    ShortBody,
    LongBody,
    DuplicateLength,
    DuplicateRange,
    DuplicateEncoding,
    DuplicateTransfer,
    DuplicateEtag,
}

impl Framing {
    pub(in crate::net) fn code(self) -> &'static str {
        match self {
            Self::Status => "audio_range_status",
            Self::FullRange => "audio_200_content_range",
            Self::FullEncoding => "audio_200_encoding",
            Self::FullTransfer => "audio_200_transfer",
            Self::FullConflict => "audio_200_transfer_length",
            Self::FullLength => "audio_200_length",
            Self::RangeEncoding => "audio_206_encoding",
            Self::RangeTransfer => "audio_206_transfer",
            Self::MissingRange => "audio_206_no_range",
            Self::InvalidTotal => "audio_206_total",
            Self::Bounds => "audio_206_bounds",
            Self::MissingLength => "audio_206_no_length",
            Self::RangeLength => "audio_206_length",
            Self::Etag => "audio_206_etag",
            Self::ShortBody => "audio_206_short_body",
            Self::LongBody => "audio_206_long_body",
            Self::DuplicateLength => "audio_duplicate_length",
            Self::DuplicateRange => "audio_duplicate_range",
            Self::DuplicateEncoding => "audio_duplicate_encoding",
            Self::DuplicateTransfer => "audio_duplicate_transfer",
            Self::DuplicateEtag => "audio_duplicate_etag",
        }
    }
}

impl From<Framing> for io::Error {
    fn from(_: Framing) -> Self {
        invalid()
    }
}

fn field<'a>(
    headers: &'a HeaderMap,
    name: &str,
    repeated: Framing,
    malformed: Framing,
) -> Result<Option<&'a str>, Framing> {
    header(headers, name).map_err(|error| match error {
        HeaderError::Repeated => repeated,
        HeaderError::Invalid => malformed,
    })
}

fn identity(headers: &HeaderMap, malformed: Framing) -> Result<(), Framing> {
    match field(headers, "content-encoding", Framing::DuplicateEncoding, malformed)? {
        None | Some("identity") => Ok(()),
        _ => Err(malformed),
    }
}

pub(super) fn content_length(headers: &HeaderMap) -> Result<Option<u64>, Framing> {
    if headers.contains_key("content-range") {
        return Err(Framing::FullRange);
    }
    identity(headers, Framing::FullEncoding)?;
    if let Some(transfer) = field(headers, "transfer-encoding", Framing::DuplicateTransfer, Framing::FullTransfer)? {
        if headers.contains_key("content-length") {
            return Err(Framing::FullConflict);
        }
        if !transfer.eq_ignore_ascii_case("chunked") {
            return Err(Framing::FullTransfer);
        }
    }
    let Some(value) = field(headers, "content-length", Framing::DuplicateLength, Framing::FullLength)? else {
        return Ok(None);
    };
    if !value.bytes().all(|b| b.is_ascii_digit()) {
        return Err(Framing::FullLength);
    }
    value.parse::<u64>().ok().filter(|n| *n > 0).map(Some).ok_or(Framing::FullLength)
}

pub(super) fn range_size(response: &Response<Body>, start: u64, last: u64) -> Result<(u64, usize), Framing> {
    let headers = response.headers();
    if response.status() != 206 {
        return Err(Framing::Status);
    }
    if headers.contains_key("transfer-encoding") {
        return Err(Framing::RangeTransfer);
    }
    identity(headers, Framing::RangeEncoding)?;
    let range =
        field(headers, "content-range", Framing::DuplicateRange, Framing::Bounds)?.ok_or(Framing::MissingRange)?;
    let total = range.rsplit_once('/').and_then(|(_, n)| n.parse::<u64>().ok()).ok_or(Framing::InvalidTotal)?;
    if total <= start {
        return Err(Framing::InvalidTotal);
    }
    let end = last.min(total - 1);
    if end < start || range != format!("bytes {start}-{end}/{total}") {
        return Err(Framing::Bounds);
    }
    let count = usize::try_from(end - start + 1).map_err(|_| Framing::RangeLength)?;
    // The client also strips Content-Length on automatic decompression.
    let length = field(headers, "content-length", Framing::DuplicateLength, Framing::RangeLength)?
        .ok_or(Framing::MissingLength)?;
    if length != count.to_string() {
        return Err(Framing::RangeLength);
    }
    Ok((total, count))
}

pub(super) fn strong_etag(headers: &HeaderMap) -> Result<Option<&str>, Framing> {
    let Some(tag) = field(headers, "etag", Framing::DuplicateEtag, Framing::Etag)? else {
        return Ok(None);
    };
    let weak = tag.strip_prefix("W/");
    let opaque = weak.unwrap_or(tag).strip_prefix('"').and_then(|s| s.strip_suffix('"')).ok_or(Framing::Etag)?;
    if opaque.bytes().any(|b| b <= b' ' || b == b'"') {
        return Err(Framing::Etag);
    }
    Ok(weak.is_none().then_some(tag))
}
