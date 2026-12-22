//! Single-track clipboard copies. All source files are read through the
//! release directory, with the same protection against redirects as ZIPs.
use std::fs::File;
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::{Component, Path, PathBuf};

use honeyamp_library::{
    Codec, EmbeddedLyrics, EmbeddedPicture, FileStamp, Library, TrackId, covers::CoverSource, export,
};

use super::{SourceVersion, is_leaf_name, open_album_directory};

/// A snapshot of local artwork and words for this exact copy of a track.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrackPlan {
    path: PathBuf,
    root: PathBuf,
    codec: Codec,
    stamp: FileStamp,
    cover: Option<(CoverSource, FileStamp)>,
    lyrics: Option<(PathBuf, FileStamp)>,
}

impl TrackPlan {
    /// Resolve paths without opening media on the UI thread.
    pub fn new(library: &Library, id: TrackId) -> Option<Self> {
        let track = library.track(id)?;
        let album = library.album(track.album)?;
        let path = library.track_path(id)?;
        let cover = CoverSource::of_album(library, track.album)
            .filter(|cover| track.picture != EmbeddedPicture::Present && cover.path != path)
            .zip(album.cover.as_ref().map(|cover| cover.stamp));
        Some(Self {
            path,
            root: library.roots.get(album.root as usize)?.clone(),
            codec: track.audio.codec,
            stamp: track.stamp,
            cover,
            lyrics: library
                .lyrics_path(id)
                .filter(|_| track.embedded_lyrics == EmbeddedLyrics::None)
                .zip(track.lyrics.as_ref().map(|lyrics| lyrics.stamp)),
        })
    }

    /// The original file is always available as a separate clipboard action.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// A failed export must never put a replacement or redirected file on the clipboard.
    pub fn original_unchanged(&self) -> bool {
        self.path.symlink_metadata().is_ok_and(|metadata| {
            metadata.is_file() && honeyamp_library::FileStamp::from_metadata(&metadata) == self.stamp
        })
    }

    /// No worker or temporary file is needed without a local source to add.
    pub fn has_additions(&self) -> bool {
        self.cover.is_some() || self.lyrics.is_some()
    }

    /// Writes only to a new file in the caller's private temporary directory.
    /// Discard the directory unless this returns Ok(true).
    pub fn write(&self, destination: &Path, cancelled: impl Fn() -> bool) -> io::Result<bool> {
        self.write_to(|| File::create_new(destination).map(BufWriter::new), cancelled, false)
    }

    /// Stream an indexed original directly into a playlist archive.
    pub fn archive(&self, output: &mut impl Write, cancelled: impl Fn() -> bool) -> io::Result<()> {
        self.write_to(|| Ok(output), cancelled, true).map(|_| ())
    }

    fn write_to<W: Write>(
        &self,
        output: impl FnOnce() -> io::Result<W>,
        cancelled: impl Fn() -> bool,
        original: bool,
    ) -> io::Result<bool> {
        let check = || if cancelled() { Err(io::Error::other("copy cancelled")) } else { Ok(()) };
        check()?;
        let invalid = || io::Error::other("invalid track path");
        let parent = self.path.parent().ok_or_else(invalid)?;
        let relative = parent.strip_prefix(&self.root).map_err(|_| invalid())?;
        if relative.components().any(|c| !matches!(c, Component::Normal(_))) {
            return Err(invalid());
        }
        let resolved = self.root.canonicalize()?.join(relative);
        let directory = open_album_directory(&resolved)?;
        let open = |path: &Path, stamp: FileStamp| {
            let name = path.file_name().and_then(|n| n.to_str()).filter(|n| is_leaf_name(n)).ok_or_else(invalid)?;
            if path.parent() != Some(parent) {
                return Err(invalid());
            }
            let file = directory.open_file(&resolved.join(name))?;
            let metadata = file.metadata()?;
            if !metadata.is_file() || FileStamp::from_metadata(&metadata) != stamp {
                return Err(invalid());
            }
            Ok(file)
        };
        let file = open(&self.path, self.stamp)?;
        let version = SourceVersion::read(&file, &file.metadata()?)?;
        if original {
            io::copy(&mut Cancellable { file: &file, check: &check }, &mut output()?)?;
            let current = open(&self.path, self.stamp)?;
            version.check(&current, &current.metadata()?)?;
            check()?;
            return Ok(false);
        }
        let lyrics =
            self.lyrics.as_ref().map(|(path, stamp)| read_limited(open(path, *stamp)?, 4 << 20)).transpose()?;
        check()?;
        let cover = self
            .cover
            .as_ref()
            .map(|(source, stamp)| {
                let file = open(&source.path, *stamp)?;
                if source.embedded {
                    let ext = source.path.extension().and_then(|s| s.to_str()).ok_or_else(invalid)?;
                    export::embedded_cover(file, ext)
                } else {
                    read_limited(file, 16 << 20)
                }
            })
            .transpose()?;
        check()?;
        let mut output = output()?;
        let mut input = BufReader::new(Cancellable { file: &file, check: &check });
        let changed = export::write(self.codec, &mut input, &mut output, lyrics.as_deref(), cover.as_deref())?;
        output.flush()?;
        check()?;
        let current = open(&self.path, self.stamp)?;
        version.check(&current, &current.metadata()?)?;
        // The metadata files can change while streaming a long song. A failed
        // check still lets the caller offer the unchanged original.
        if changed {
            if let Some((path, stamp)) = &self.lyrics {
                open(path, *stamp)?;
            }
            if let Some((cover, stamp)) = &self.cover {
                open(&cover.path, *stamp)?;
            }
        }
        Ok(changed)
    }
}

fn read_limited(file: File, max: u64) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    file.take(max + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max {
        return Err(io::Error::other("metadata too large"));
    }
    Ok(bytes)
}

struct Cancellable<'a> {
    file: &'a File,
    check: &'a dyn Fn() -> io::Result<()>,
}

impl Read for Cancellable<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        (self.check)()?;
        self.file.read(buf)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::Cell, fs};

    fn plan(dir: &Path) -> TrackPlan {
        let path = dir.join("song.mp3");
        let lyrics = dir.join("song.lrc");
        fs::write(&path, [0xff, 0xfb, 0x90, 0, 0, 0, 0, 0, 0, 0]).unwrap();
        fs::write(&lyrics, "local text").unwrap();
        let stamp = honeyamp_library::FileStamp::from_metadata(&path.metadata().unwrap());
        TrackPlan {
            path,
            stamp,
            root: dir.to_owned(),
            codec: Codec::Mp3,
            cover: None,
            lyrics: Some((lyrics.clone(), FileStamp::from_metadata(&lyrics.metadata().unwrap()))),
        }
    }

    #[test]
    fn a_replaced_sidecar_is_not_embedded_in_a_copy() {
        let root = tempfile::tempdir().unwrap();
        let plan = plan(root.path());
        fs::write(root.path().join("song.lrc"), "unrelated words").unwrap();
        let out = root.path().join("copy.mp3");
        assert!(plan.write(&out, || false).is_err());
        assert!(!out.exists());
        assert!(plan.original_unchanged());
    }

    #[test]
    fn losing_the_lyrics_while_exporting_does_not_publish_a_stale_copy() {
        let root = tempfile::tempdir().unwrap();
        let plan = plan(root.path());
        let out = root.path().join("copy.mp3");
        let removed = Cell::new(false);
        let result = plan.write(&out, || {
            if out.exists() && !removed.replace(true) {
                fs::remove_file(root.path().join("song.lrc")).unwrap();
            }
            false
        });
        assert!(removed.get());
        assert!(result.is_err(), "{result:?}");
        assert!(plan.original_unchanged());
    }

    #[test]
    fn copying_never_replaces_the_source_and_respects_cancellation() {
        let root = tempfile::tempdir().unwrap();
        let plan = plan(root.path());
        let original = fs::read(&plan.path).unwrap();
        assert!(plan.write(&plan.path, || false).is_err());
        let out = root.path().join("copy.mp3");
        assert!(plan.write(&out, || true).is_err());
        assert!(!out.exists());
        assert_eq!(fs::read(&plan.path).unwrap(), original);
        let stopped = Cell::new(false);
        assert!(
            plan.write(&out, || {
                if out.exists() {
                    stopped.set(true);
                    return true;
                }
                false
            })
            .is_err()
        );
        assert!(stopped.get());
        assert_eq!(fs::read(&plan.path).unwrap(), original);
    }

    #[cfg(unix)]
    #[test]
    fn rejects_redirects_and_replacements_while_copying() {
        let root = tempfile::tempdir().unwrap();
        let mut plan = plan(root.path());
        let link = root.path().join("other.lrc");
        let (original, stamp) = plan.lyrics.as_ref().unwrap();
        std::os::unix::fs::symlink(original, &link).unwrap();
        let sidecar = plan.lyrics.replace((link, *stamp));
        let out = root.path().join("copy.mp3");
        assert!(plan.write(&out, || false).is_err());
        assert!(!out.exists());
        plan.lyrics = sidecar;
        let replaced = Cell::new(false);
        let result = plan.write(&out, || {
            if out.exists() && !replaced.replace(true) {
                fs::rename(&plan.path, root.path().join("old.mp3")).unwrap();
                fs::write(&plan.path, "new file").unwrap();
            }
            false
        });
        assert!(replaced.get());
        assert!(!plan.original_unchanged());
        assert!(result.is_err());
    }
}
