//! Snapshot files: one value serialized flat, behind a header that makes a wrong, old or
//! damaged file recognizable before any of it is trusted.
//!
//! Layout: 8 bytes of magic, the format version (`u32`), the payload length (`u64`), the
//! XXH3-64 checksum of the payload (`u64`), all little-endian, then the payload in
//! `postcard` encoding. Files are replaced atomically: written next to the target under a
//! temporary name and renamed over it.

use std::fs;
use std::io::{self, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::Serialize;
use serde::de::DeserializeOwned;
use xxhash_rust::xxh3::xxh3_64;

const HEADER_LEN: usize = 8 + 4 + 8 + 8;

/// What kind of snapshot a file is, and which version of its layout the code reads.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Format {
    pub magic: [u8; 8],
    pub version: u32,
}

/// Why a snapshot could not be used. None of these is fatal: the data is rebuilt.
#[derive(Debug, thiserror::Error)]
pub(crate) enum SnapshotError {
    #[error("no snapshot yet")]
    Missing,
    #[error("cannot read the snapshot: {0}")]
    Io(#[source] io::Error),
    #[error("the file is not a snapshot of this kind")]
    NotASnapshot,
    #[error("the snapshot has format version {found}, this build reads version {expected}")]
    Version { found: u32, expected: u32 },
    #[error("the snapshot is cut short")]
    Truncated,
    #[error("the snapshot is damaged (checksum mismatch)")]
    Checksum,
    #[error("the snapshot does not decode: {0}")]
    Decode(#[source] postcard::Error),
}

/// Reads and verifies a snapshot.
pub(crate) fn read<T: DeserializeOwned>(path: &Path, format: Format) -> Result<T, SnapshotError> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Err(SnapshotError::Missing),
        Err(error) => return Err(SnapshotError::Io(error)),
    };
    decode(&bytes, format)
}

fn decode<T: DeserializeOwned>(bytes: &[u8], format: Format) -> Result<T, SnapshotError> {
    let (header, payload) = bytes.split_at_checked(HEADER_LEN).ok_or(SnapshotError::Truncated)?;
    let field = |from: usize, len: usize| header.get(from..from + len).ok_or(SnapshotError::Truncated);
    if field(0, 8)? != format.magic {
        return Err(SnapshotError::NotASnapshot);
    }
    let found = u32::from_le_bytes(field(8, 4)?.try_into().map_err(|_| SnapshotError::Truncated)?);
    if found != format.version {
        return Err(SnapshotError::Version { found, expected: format.version });
    }
    let length = u64::from_le_bytes(field(12, 8)?.try_into().map_err(|_| SnapshotError::Truncated)?);
    let checksum = u64::from_le_bytes(field(20, 8)?.try_into().map_err(|_| SnapshotError::Truncated)?);
    if u64::try_from(payload.len()).ok() != Some(length) {
        return Err(SnapshotError::Truncated);
    }
    if xxh3_64(payload) != checksum {
        return Err(SnapshotError::Checksum);
    }
    postcard::from_bytes(payload).map_err(SnapshotError::Decode)
}

fn encode<T: Serialize>(value: &T, format: Format) -> Result<Vec<u8>, postcard::Error> {
    let mut bytes = postcard::to_extend(value, vec![0u8; HEADER_LEN])?;
    let (header, payload) = bytes.split_at_mut(HEADER_LEN);
    let length = payload.len() as u64;
    let checksum = xxh3_64(payload);
    header[..8].copy_from_slice(&format.magic);
    header[8..12].copy_from_slice(&format.version.to_le_bytes());
    header[12..20].copy_from_slice(&length.to_le_bytes());
    header[20..28].copy_from_slice(&checksum.to_le_bytes());
    Ok(bytes)
}

/// Writes a snapshot, replacing the file atomically. Returns the size of the file.
pub(crate) fn write<T: Serialize>(path: &Path, format: Format, value: &T) -> io::Result<u64> {
    let bytes = encode(value, format).map_err(io::Error::other)?;
    write_atomic(path, &bytes)?;
    Ok(bytes.len() as u64)
}

/// Writes `bytes` to `path` so that a reader sees either the old file or the new one,
/// never a part of it: the bytes go to a temporary file in the same folder, which is then
/// renamed over the target.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let name = path.file_name().ok_or_else(|| io::Error::other("the target has no file name"))?;
    let mut temporary_name = std::ffi::OsString::from(".");
    temporary_name.push(name);
    temporary_name.push(format!(".tmp-{}-{}", std::process::id(), COUNTER.fetch_add(1, Ordering::Relaxed)));
    let temporary = path.with_file_name(temporary_name);

    let written = fs::File::create(&temporary).and_then(|mut file| file.write_all(bytes));
    let renamed = written.and_then(|()| fs::rename(&temporary, path));
    if renamed.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    renamed
}

#[cfg(test)]
mod tests {
    use super::*;

    const FORMAT: Format = Format { magic: *b"HNYTEST\0", version: 3 };

    fn sample() -> Vec<(u32, String)> {
        vec![(1, "Harbor".to_string()), (2, "Тихий свет".to_string())]
    }

    #[test]
    fn round_trip() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("test.snapshot");
        let size = write(&path, FORMAT, &sample()).expect("write");
        assert_eq!(size, fs::metadata(&path).expect("metadata").len());
        assert_eq!(read::<Vec<(u32, String)>>(&path, FORMAT).expect("read"), sample());
        // Nothing but the snapshot is left in the folder.
        assert_eq!(fs::read_dir(dir.path()).expect("list").count(), 1);
    }

    #[test]
    fn replaces_an_existing_file() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("test.snapshot");
        write(&path, FORMAT, &sample()).expect("write");
        write(&path, FORMAT, &vec![(9u32, "new".to_string())]).expect("write");
        assert_eq!(read::<Vec<(u32, String)>>(&path, FORMAT).expect("read"), [(9, "new".to_string())]);
    }

    #[test]
    fn every_kind_of_damage_is_recognized() {
        type Value = Vec<(u32, String)>;
        let good = encode(&sample(), FORMAT).expect("encode");
        assert!(decode::<Value>(&good, FORMAT).is_ok());

        assert!(matches!(decode::<Value>(&[], FORMAT), Err(SnapshotError::Truncated)));
        assert!(matches!(decode::<Value>(&good[..10], FORMAT), Err(SnapshotError::Truncated)));
        assert!(matches!(decode::<Value>(&good[..good.len() - 1], FORMAT), Err(SnapshotError::Truncated)));

        let mut longer = good.clone();
        longer.push(0);
        assert!(matches!(decode::<Value>(&longer, FORMAT), Err(SnapshotError::Truncated)));

        let mut flipped = good.clone();
        let last = flipped.len() - 1;
        flipped[last] ^= 0x40;
        assert!(matches!(decode::<Value>(&flipped, FORMAT), Err(SnapshotError::Checksum)));

        let other_kind = Format { magic: *b"HNYOTHER", version: 3 };
        assert!(matches!(decode::<Value>(&good, other_kind), Err(SnapshotError::NotASnapshot)));

        let newer = Format { magic: FORMAT.magic, version: 4 };
        assert!(matches!(decode::<Value>(&good, newer), Err(SnapshotError::Version { found: 3, expected: 4 })));

        // A payload that passes the checksum but is not the expected type.
        let wrong_type = encode(&"just a string", FORMAT).expect("encode");
        assert!(matches!(decode::<Vec<(u64, u64, u64)>>(&wrong_type, FORMAT), Err(SnapshotError::Decode(_))));
    }

    #[test]
    fn a_missing_file_is_not_an_io_error() {
        let dir = tempfile::tempdir().expect("temp dir");
        let result = read::<Vec<u8>>(&dir.path().join("none.snapshot"), FORMAT);
        assert!(matches!(result, Err(SnapshotError::Missing)));
    }
}
