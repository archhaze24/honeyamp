//! Share a track or a ZIP containing indexed source files.

mod collection;
mod track;
pub use collection::CollectionZip;
pub use track::TrackPlan;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::OsStr;
use std::fs::{File, Metadata};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;

use honeyamp_library::{AlbumId, AlbumKind, ArtistKey, FileStamp, Library, TrackId};
use tempfile::NamedTempFile;
use unicode_normalization::UnicodeNormalization;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use crate::catalog::Catalog;

const COPY_BUFFER_SIZE: usize = 128 * 1024;
const FOLDER_NAME_LIMIT: usize = 120;
const EXTENSION_LIMIT: usize = 32;
const STEM_LIMIT: usize = 255 - EXTENSION_LIMIT - 1;

#[derive(Debug, thiserror::Error)]
pub enum ArchiveError {
    #[error("the album is no longer in the library")]
    UnknownAlbum,
    #[error("the artist is no longer in the library")]
    UnknownArtist,
    #[error("the artist has no available albums to share")]
    NoArtistReleases,
    #[error("loose tracks cannot be shared as an album")]
    LooseTracks,
    #[error("the album has no indexed tracks")]
    EmptyAlbum,
    #[error("track {0:?} does not belong to the selected album")]
    InvalidTrack(TrackId),
    #[error("invalid archive source path {0:?}")]
    InvalidPath(PathBuf),
    #[error("cannot read archive source {path:?}: {source}")]
    Source {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("cannot write archive {path:?}: {source}")]
    Output {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("cannot build ZIP: {0}")]
    Zip(#[from] zip::result::ZipError),
    #[error("archive creation cancelled")]
    Cancelled,
}

#[derive(Debug, PartialEq, Eq)]
struct Entry {
    stamp: FileStamp,
    source: PathBuf,
    name: String,
}

/// An owned snapshot of one release's archive inputs. It can be moved to a worker.
#[derive(Debug, PartialEq, Eq)]
pub struct ArchivePlan {
    root: PathBuf,
    directory: PathBuf,
    folder_name: String,
    entries: Vec<Entry>,
}

impl ArchivePlan {
    /// Selects the release's original audio and indexed local sidecars without accessing the disk.
    pub fn new(library: &Library, album_id: AlbumId) -> Result<Self, ArchiveError> {
        let album = library.album(album_id).ok_or(ArchiveError::UnknownAlbum)?;
        if album.kind != AlbumKind::Album {
            return Err(ArchiveError::LooseTracks);
        }
        if album.track_count == 0 {
            return Err(ArchiveError::EmptyAlbum);
        }
        let directory = library.album_dir(album_id).ok_or(ArchiveError::UnknownAlbum)?;
        let root = library.roots.get(album.root as usize).ok_or(ArchiveError::UnknownAlbum)?.clone();
        if !directory.is_absolute()
            || directory.components().any(|component| component == Component::ParentDir)
            || (!album.dir.is_empty() && !album.dir.split('/').all(is_leaf_name))
        {
            return Err(ArchiveError::InvalidPath(directory));
        }
        let title = [album.artist.trim(), album.title.trim()]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" - ");
        let folder_name = portable_component(&title, FOLDER_NAME_LIMIT, "Album");
        let mut entries = Vec::new();
        let mut sources = HashSet::new();
        let mut names = ArchiveNames::default();
        let mut add = |source: PathBuf, file_name: &str, stamp: FileStamp| {
            if !is_leaf_name(file_name) || source.parent() != Some(directory.as_path()) {
                return Err(ArchiveError::InvalidPath(source));
            }
            if sources.insert(source.clone()) {
                entries.push(Entry { source, stamp, name: names.assign(file_name) });
            }
            Ok(())
        };
        // Check the range before calling track_ids(), which assumes a well-formed album.
        if album.first_track.checked_add(album.track_count).is_none()
            || library.album_tracks(album_id).len() != album.track_count as usize
        {
            return Err(ArchiveError::InvalidTrack(TrackId(album.first_track)));
        }
        for id in album.track_ids() {
            let track =
                library.track(id).filter(|track| track.album == album_id).ok_or(ArchiveError::InvalidTrack(id))?;
            let path = library.track_path(id).ok_or(ArchiveError::InvalidTrack(id))?;
            add(path, &track.file_name, track.stamp)?;
            if let Some(lyrics) = &track.lyrics {
                let path = library.lyrics_path(id).ok_or(ArchiveError::InvalidTrack(id))?;
                add(path, &lyrics.file_name, lyrics.stamp)?;
            }
        }
        if let Some(cover) = album.cover.as_ref().filter(|cover| !cover.embedded) {
            let path = library.cover_path(album_id).ok_or(ArchiveError::UnknownAlbum)?;
            add(path, &cover.file_name, cover.stamp)?;
        }
        Ok(Self { root, directory, folder_name, entries })
    }

    /// Suggested basename for the finished ZIP.
    pub fn file_name(&self) -> String {
        format!("{}.zip", self.folder_name)
    }

    /// Writes a new ZIP in an existing destination directory. Call on a worker thread.
    ///
    /// The destination becomes available once the ZIP is complete. Cancellation is polled
    /// between files, between copy chunks and before publishing the finished file.
    pub fn write(&self, destination: &Path, mut cancelled: impl FnMut() -> bool) -> Result<(), ArchiveError> {
        check_cancelled(&mut cancelled)?;
        write_zip(destination, &mut cancelled, |writer, cancelled| {
            writer.write_release(self, &self.folder_name, None, cancelled)
        })
    }

    fn open_directory(&self) -> Result<(PathBuf, SourceDirectory), ArchiveError> {
        // The configured library root can itself be a link. Open the indexed paths
        // below it without following any new redirects inside the release.
        let root =
            self.root.canonicalize().map_err(|source| ArchiveError::Source { path: self.root.clone(), source })?;
        let relative =
            self.directory.strip_prefix(&self.root).map_err(|_| ArchiveError::InvalidPath(self.directory.clone()))?;
        let resolved = root.join(relative);
        let directory = open_album_directory(&resolved)
            .map_err(|source| ArchiveError::Source { path: self.directory.clone(), source })?;
        Ok((resolved, directory))
    }

    fn preflight(&self, cancelled: &mut impl FnMut() -> bool) -> Result<Vec<SourceVersion>, ArchiveError> {
        let (resolved, directory) = self.open_directory()?;
        self.entries
            .iter()
            .map(|entry| {
                check_cancelled(cancelled)?;
                let (file, metadata) = entry.open(&resolved, &directory)?;
                SourceVersion::read(&file, &metadata).map_err(|error| entry.source_error(error))
            })
            .collect()
    }
}

/// An owned snapshot of the indexed releases credited to an artist and their physical copies.
#[derive(Debug, PartialEq, Eq)]
pub struct ArtistArchivePlan {
    name: String,
    releases: Vec<(String, Vec<ArchivePlan>)>,
}

/// The result of writing an artist ZIP.
#[derive(Debug, PartialEq, Eq)]
pub struct ArtistArchiveReport {
    /// Full releases for which no complete physical copy could be opened.
    pub skipped_releases: usize,
    /// Album titles in release order, including releases with no usable path.
    pub skipped_titles: Vec<String>,
}

impl ArtistArchivePlan {
    /// Records album credits and indexed file paths without accessing the disk.
    pub fn new(catalog: &Catalog, artist: ArtistKey) -> Result<Self, ArchiveError> {
        let library = catalog.library();
        let artist =
            library.artist_by_key(artist).and_then(|id| library.artist(id)).ok_or(ArchiveError::UnknownArtist)?;
        let mut copies: BTreeMap<_, Vec<_>> = artist
            .albums
            .iter()
            .filter_map(|&id| library.album(id))
            .filter(|album| album.kind == AlbumKind::Album)
            .map(|album| (album.key, Vec::new()))
            .collect();
        if copies.is_empty() {
            return Err(ArchiveError::NoArtistReleases);
        }
        // Credits determine membership by release key. Physical copies of that release can
        // have different tags, but still compete for selection in Catalog's order.
        for (index, album) in library.albums.iter().enumerate().filter(|(_, album)| album.kind == AlbumKind::Album) {
            if let Some(candidates) = copies.get_mut(&album.key) {
                let id = AlbumId(u32::try_from(index).expect("album index fits in AlbumId"));
                let available = catalog.available_roots().get(album.root as usize).copied().unwrap_or(true);
                candidates.push((!available, album.root, album.dir.as_str(), id));
            }
        }
        let releases = copies
            .into_values()
            .map(|mut copies| {
                // Match Catalog's preference, and retain fallback copies for worker-side preflight.
                copies.sort_unstable();
                let title = copies
                    .first()
                    .and_then(|entry| library.album(entry.3))
                    .map(|album| album.title.clone())
                    .unwrap_or_default();
                let plans = copies.into_iter().filter_map(|(_, _, _, id)| ArchivePlan::new(library, id).ok()).collect();
                (title, plans)
            })
            .collect();
        Ok(Self { name: portable_component(artist.name.trim(), FOLDER_NAME_LIMIT, "Artist"), releases })
    }

    /// Suggested basename for the finished ZIP.
    pub fn file_name(&self) -> String {
        format!("{}.zip", self.name)
    }

    /// Selects the first complete copy of each release and writes a new ZIP on a worker thread.
    ///
    /// Unavailable releases are counted once. A source change while writing aborts the ZIP.
    pub fn write(
        &self,
        destination: &Path,
        mut cancelled: impl FnMut() -> bool,
    ) -> Result<ArtistArchiveReport, ArchiveError> {
        let mut prepared = Vec::new();
        let mut used_folders = HashSet::new();
        let mut skipped_titles = Vec::new();
        'release: for (title, copies) in &self.releases {
            check_cancelled(&mut cancelled)?;
            for release in copies {
                check_cancelled(&mut cancelled)?;
                match release.preflight(&mut cancelled) {
                    Ok(sources) => {
                        let folder =
                            available_component(&release.folder_name, FOLDER_NAME_LIMIT, "Album", &mut used_folders);
                        prepared.push((release, folder, sources));
                        continue 'release;
                    }
                    Err(ArchiveError::Cancelled) => return Err(ArchiveError::Cancelled),
                    Err(_) => {}
                }
            }
            skipped_titles.push(title.clone());
        }
        check_cancelled(&mut cancelled)?;
        if prepared.is_empty() {
            return Err(ArchiveError::NoArtistReleases);
        }
        write_zip(destination, &mut cancelled, |writer, cancelled| {
            for (release, folder, sources) in &prepared {
                check_cancelled(cancelled)?;
                writer.write_release(release, folder, Some(sources), cancelled)?;
            }
            Ok(())
        })?;
        Ok(ArtistArchiveReport { skipped_releases: skipped_titles.len(), skipped_titles })
    }
}

impl Entry {
    fn source_error(&self, source: io::Error) -> ArchiveError {
        ArchiveError::Source { path: self.source.clone(), source }
    }

    fn open(&self, resolved: &Path, directory: &SourceDirectory) -> Result<(File, Metadata), ArchiveError> {
        let name = self.source.file_name().ok_or_else(|| ArchiveError::InvalidPath(self.source.clone()))?;
        let file = directory.open_file(&resolved.join(name)).map_err(|error| self.source_error(error))?;
        let metadata = file.metadata().map_err(|error| self.source_error(error))?;
        if !metadata.is_file() {
            return Err(self.source_error(io::Error::other("expected a regular file")));
        }
        if FileStamp::from_metadata(&metadata) != self.stamp {
            return Err(self.source_error(io::Error::other("file changed since the library scan")));
        }
        Ok((file, metadata))
    }
}

#[derive(PartialEq, Eq)]
struct SourceVersion {
    len: u64,
    modified: Option<SystemTime>,
    identity: (u64, u64),
    #[cfg(unix)]
    changed: (i64, i64),
}

impl SourceVersion {
    #[cfg(unix)]
    fn read(_file: &File, metadata: &Metadata) -> io::Result<Self> {
        use std::os::unix::fs::MetadataExt;

        Ok(Self {
            len: metadata.len(),
            modified: metadata.modified().ok(),
            identity: (metadata.dev(), metadata.ino()),
            changed: (metadata.ctime(), metadata.ctime_nsec()),
        })
    }

    #[cfg(windows)]
    fn read(file: &File, metadata: &Metadata) -> io::Result<Self> {
        use std::os::windows::io::AsRawHandle;

        use windows_sys::Win32::Storage::FileSystem::{BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle};

        // SAFETY: the all-zero struct is valid and file keeps the handle open for the call.
        let mut info: BY_HANDLE_FILE_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: the handle and writable output struct are live.
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let index = (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow);
        Ok(Self {
            len: metadata.len(),
            modified: metadata.modified().ok(),
            identity: (u64::from(info.dwVolumeSerialNumber), index),
        })
    }

    fn check(&self, file: &File, metadata: &Metadata) -> io::Result<()> {
        if *self == Self::read(file, metadata)? {
            Ok(())
        } else {
            Err(io::Error::other("file changed while preparing the copy"))
        }
    }
}

fn write_zip<C: FnMut() -> bool>(
    destination: &Path,
    cancelled: &mut C,
    write: impl FnOnce(&mut ArchiveWriter<'_>, &mut C) -> Result<(), ArchiveError>,
) -> Result<(), ArchiveError> {
    let output_error = |source| ArchiveError::Output { path: destination.to_owned(), source };
    let parent = destination.parent().filter(|path| !path.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let mut temporary = NamedTempFile::new_in(parent).map_err(output_error)?;
    {
        let mut writer = ArchiveWriter {
            zip: ZipWriter::new(temporary.as_file_mut()),
            buffer: vec![0; COPY_BUFFER_SIZE],
            destination,
        };
        write(&mut writer, cancelled)?;
        check_cancelled(cancelled)?;
        writer.zip.finish()?;
    }
    check_cancelled(cancelled)?;
    temporary.persist_noclobber(destination).map_err(|error| output_error(error.error))?;
    Ok(())
}

struct ArchiveWriter<'a> {
    zip: ZipWriter<&'a mut File>,
    buffer: Vec<u8>,
    destination: &'a Path,
}

impl ArchiveWriter<'_> {
    fn write_release(
        &mut self,
        release: &ArchivePlan,
        folder: &str,
        versions: Option<&[SourceVersion]>,
        cancelled: &mut impl FnMut() -> bool,
    ) -> Result<(), ArchiveError> {
        let (resolved, directory) = release.open_directory()?;
        for (index, entry) in release.entries.iter().enumerate() {
            check_cancelled(cancelled)?;
            let source_error = |source| entry.source_error(source);
            let (mut file, metadata) = entry.open(&resolved, &directory)?;
            let version = versions.map(|versions| &versions[index]);
            if let Some(version) = version {
                version.check(&file, &metadata).map_err(source_error)?;
            }
            let options = SimpleFileOptions::default()
                .compression_method(CompressionMethod::Stored)
                .large_file(metadata.len() >= u64::from(u32::MAX));
            self.zip.start_file(format!("{folder}/{}", entry.name), options)?;
            let mut remaining = metadata.len();
            loop {
                check_cancelled(cancelled)?;
                let count = match file.read(&mut self.buffer) {
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                    result => result.map_err(source_error)?,
                };
                if count == 0 {
                    break;
                }
                remaining = remaining
                    .checked_sub(count as u64)
                    .ok_or_else(|| source_error(io::Error::other("file changed while reading it")))?;
                self.zip
                    .write_all(&self.buffer[..count])
                    .map_err(|source| ArchiveError::Output { path: self.destination.to_owned(), source })?;
            }
            let after = file.metadata().map_err(source_error)?;
            // Tag editors can overwrite padding and restore the file's modification time.
            if remaining != 0 || FileStamp::from_metadata(&after) != entry.stamp {
                return Err(source_error(io::Error::other("file changed while reading it")));
            }
            if let Some(version) = version {
                version.check(&file, &after).map_err(source_error)?;
            }
        }
        Ok(())
    }
}

fn check_cancelled(cancelled: &mut impl FnMut() -> bool) -> Result<(), ArchiveError> {
    if cancelled() { Err(ArchiveError::Cancelled) } else { Ok(()) }
}

fn is_leaf_name(name: &str) -> bool {
    if name.contains('\0')
        || (cfg!(windows)
            && (name.contains([':', '/', '\\', '<', '>', '"', '|', '?', '*'])
                || name.ends_with(['.', ' '])
                || is_device_name(name)))
    {
        return false;
    }
    matches!(Path::new(name).components().next(), Some(Component::Normal(part)) if part == OsStr::new(name))
}

fn is_device_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or_default().trim_end_matches(' ').to_ascii_uppercase();
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
        || stem.strip_prefix("COM").or_else(|| stem.strip_prefix("LPT")).is_some_and(|number| {
            matches!(number, "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³")
        })
}

/// Make a portable filename component from a display label.
pub fn portable_component(name: &str, limit: usize, fallback: &str) -> String {
    let cleaned: String =
        name.nfc().map(|c| if c.is_control() || "<>:\"/\\|?*".contains(c) { '_' } else { c }).collect();
    let shortened = &cleaned[..cleaned.floor_char_boundary(limit)];
    let shortened = shortened.trim_end_matches(['.', ' ']);
    if shortened.is_empty() {
        fallback.to_owned()
    } else if is_device_name(shortened) {
        format!("_{}", &shortened[..shortened.floor_char_boundary(limit - 1)])
    } else {
        shortened.to_owned()
    }
}

#[derive(Default)]
struct ArchiveNames {
    stems: HashMap<String, String>,
    used_stems: HashSet<String>,
    used_names: HashSet<String>,
}

impl ArchiveNames {
    fn assign(&mut self, original: &str) -> String {
        let path = Path::new(original);
        let stem: String = path.file_stem().and_then(OsStr::to_str).unwrap_or(original).nfc().collect();
        let extension = path
            .extension()
            .and_then(OsStr::to_str)
            .filter(|extension| !extension.is_empty())
            .map_or_else(String::new, |extension| format!(".{}", portable_component(extension, EXTENSION_LIMIT, "_")));
        // Audio in different formats and its matched lyrics should keep a common stem.
        let common_stem = self
            .stems
            .entry(stem.clone())
            .or_insert_with(|| available_component(&stem, STEM_LIMIT, "File", &mut self.used_stems));
        let mut name = format!("{common_stem}{extension}");
        // Two files with equivalent Unicode names or extension spellings still need distinct entries.
        while !self.used_names.insert(extraction_key(&name)) {
            let alternate = available_component(&stem, STEM_LIMIT, "File", &mut self.used_stems);
            name = format!("{alternate}{extension}");
        }
        name
    }
}

fn available_component(original: &str, limit: usize, fallback: &str, used: &mut HashSet<String>) -> String {
    for number in 1.. {
        let suffix = if number == 1 { String::new() } else { format!(" ({number})") };
        let stem = portable_component(original, limit - suffix.len(), fallback);
        let name = format!("{stem}{suffix}");
        if used.insert(extraction_key(&name)) {
            return name;
        }
    }
    unreachable!()
}

fn extraction_key(name: &str) -> String {
    name.to_uppercase().nfc().collect()
}

#[cfg(unix)]
struct SourceDirectory(File);

#[cfg(unix)]
fn open_album_directory(path: &Path) -> io::Result<SourceDirectory> {
    use rustix::fs::{Mode, OFlags, open, openat};

    let flags = OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    // O_PATH also works for an ancestor that grants search permission only.
    #[cfg(target_os = "linux")]
    let flags = flags | OFlags::PATH;
    #[cfg(not(target_os = "linux"))]
    let flags = flags | OFlags::RDONLY;
    let mut directory = open("/", flags, Mode::empty())?;
    // Walk by descriptor so replacing an ancestor with a symlink cannot redirect a read.
    for component in path.components() {
        if let Component::Normal(name) = component {
            directory = openat(&directory, name, flags, Mode::empty())?;
        }
    }
    Ok(SourceDirectory(directory.into()))
}

#[cfg(unix)]
impl SourceDirectory {
    fn open_file(&self, path: &Path) -> io::Result<File> {
        use rustix::fs::{Mode, OFlags, openat};

        let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::NOCTTY | OFlags::CLOEXEC;
        let name = path.file_name().ok_or_else(|| io::Error::other("missing file name"))?;
        Ok(openat(&self.0, name, flags, Mode::empty())?.into())
    }
}

#[cfg(windows)]
struct SourceDirectory {
    _handles: Vec<File>,
}

#[cfg(windows)]
fn open_album_directory(path: &Path) -> io::Result<SourceDirectory> {
    use std::path::Prefix;

    let mut components = path.components();
    let Some(Component::Prefix(prefix)) = components.next() else {
        return Err(io::Error::other("missing Windows path prefix"));
    };
    if !matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_) | Prefix::UNC(..) | Prefix::VerbatimUNC(..))
        || components.next() != Some(Component::RootDir)
    {
        return Err(io::Error::other("expected an absolute disk or network path"));
    }
    let mut ancestor = PathBuf::from(prefix.as_os_str());
    ancestor.push("\\");
    // Keep each directory open without write or delete sharing while resolving its children.
    let mut handles = vec![open_without_reparse(&ancestor, true)?];
    for component in components {
        let Component::Normal(name) = component else {
            return Err(io::Error::other("invalid directory component"));
        };
        if !name.to_str().is_some_and(is_leaf_name) {
            return Err(io::Error::other("invalid directory name"));
        }
        ancestor.push(name);
        handles.push(open_without_reparse(&ancestor, true)?);
    }
    Ok(SourceDirectory { _handles: handles })
}

#[cfg(windows)]
impl SourceDirectory {
    fn open_file(&self, path: &Path) -> io::Result<File> {
        open_without_reparse(path, false)
    }
}

#[cfg(windows)]
fn open_without_reparse(path: &Path, directory: bool) -> io::Result<File> {
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
        FILE_SHARE_READ, FILE_TRAVERSE, SYNCHRONIZE,
    };

    let mut flags = FILE_FLAG_OPEN_REPARSE_POINT;
    let mut options = File::options();
    options.read(true).share_mode(FILE_SHARE_READ);
    if directory {
        flags |= FILE_FLAG_BACKUP_SEMANTICS;
        options.access_mode(FILE_TRAVERSE | FILE_READ_ATTRIBUTES | SYNCHRONIZE);
    }
    let file = options.custom_flags(flags).open(path)?;
    let metadata = file.metadata()?;
    if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::Error::other("linked files and directories cannot be archived"));
    }
    if directory && !metadata.is_dir() {
        return Err(io::Error::other("expected a directory"));
    }
    Ok(file)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::fs;
    use std::sync::Arc;

    use honeyamp_library::{AlbumKey, EmbeddedPicture, LibraryStore, ScanOptions, Sidecar};
    use tempfile::TempDir;
    use zip::ZipArchive;

    use crate::testlib::{self, AlbumSpec};

    use super::*;

    struct Fixture {
        _temp: TempDir,
        root: PathBuf,
        output: PathBuf,
        library: Library,
        album: AlbumId,
    }

    fn record_stamps(library: &mut Library) {
        let stamp = |path: PathBuf| FileStamp::from_metadata(&fs::metadata(path).unwrap());
        for index in 0..library.tracks.len() {
            let id = TrackId(index as u32);
            library.tracks[index].stamp = stamp(library.track_path(id).unwrap());
            if let Some(path) = library.lyrics_path(id) {
                library.tracks[index].lyrics.as_mut().unwrap().stamp = stamp(path);
            }
        }
        for index in 0..library.albums.len() {
            if let Some(path) = library.cover_path(AlbumId(index as u32))
                && path.is_file()
            {
                library.albums[index].cover.as_mut().unwrap().stamp = stamp(path);
            }
        }
    }

    impl Fixture {
        fn new() -> Self {
            let temp = tempfile::tempdir().unwrap();
            let root = temp.path().canonicalize().unwrap();
            let output = root.join("output");
            fs::create_dir(&output).unwrap();
            // A plain model of a release, useful for making deliberately stale or invalid inputs.
            let catalog = testlib::library(&[AlbumSpec::new("Album", "Artist", 2024).tracks(&["One", "Two"])]);
            let mut library = (**catalog.library()).clone();
            library.roots[0] = root.join("music");
            let album = AlbumId(0);
            fs::create_dir_all(library.album_dir(album).unwrap()).unwrap();
            for id in library.album(album).unwrap().track_ids() {
                fs::write(library.track_path(id).unwrap(), [id.0 as u8; 8]).unwrap();
            }
            record_stamps(&mut library);
            Self { _temp: temp, root, output, library, album }
        }

        fn plan(&self) -> ArchivePlan {
            ArchivePlan::new(&self.library, self.album).unwrap()
        }

        fn destination(&self) -> PathBuf {
            self.output.join("release.zip")
        }

        fn assert_no_output(&self) {
            assert_eq!(fs::read_dir(&self.output).unwrap().count(), 0);
        }
    }

    fn wav() -> Vec<u8> {
        // 16-bit mono at 8 kHz, with 800 frames.
        let mut bytes =
            b"RIFF\x64\x06\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x40\x1f\0\0\x80\x3e\0\0\x02\0\x10\0data\x40\x06\0\0"
                .to_vec();
        bytes.resize(44 + 1600, 0);
        bytes
    }

    fn archived_files(destination: &Path) -> BTreeMap<String, Vec<u8>> {
        let mut zip = ZipArchive::new(File::open(destination).unwrap()).unwrap();
        let mut contents = BTreeMap::new();
        for index in 0..zip.len() {
            let mut entry = zip.by_index(index).unwrap();
            let name = entry.name().unwrap().into_owned();
            assert!(entry.enclosed_name().is_some(), "{name}");
            assert_eq!(entry.compression(), CompressionMethod::Stored);
            let mut bytes = Vec::new();
            entry.read_to_end(&mut bytes).unwrap();
            assert!(contents.insert(name, bytes).is_none());
        }
        contents
    }

    #[test]
    fn artist_archive_includes_joint_releases_and_excludes_loose_tracks_and_guests() {
        let fixture = Fixture::new();
        let catalog = testlib::library(&[
            AlbumSpec::new("Solo", "Artist", 2024).tracks(&["One"]),
            AlbumSpec::new("Joint", "Artist & Partner", 2024).artists(&["Artist", "Partner"]).tracks(&["One"]),
            AlbumSpec::new("Guest", "Other", 2024).guest(0, "Artist").guest(0, "Only Guest").tracks(&["One"]),
            AlbumSpec::new("", "Artist", 2024).tracks(&["One"]),
        ]);
        let mut library = (**catalog.library()).clone();
        library.roots[0] = fixture.root.join("artists");
        library.albums[3].kind = AlbumKind::NonAlbumTracks;
        let catalog = Catalog::new(Arc::new(library.clone()));
        let plan = ArtistArchivePlan::new(&catalog, ArtistKey::from_name("Artist")).unwrap();
        assert_eq!(plan.file_name(), "Artist.zip");
        assert!(matches!(
            ArtistArchivePlan::new(&catalog, ArtistKey::from_name("Only Guest")),
            Err(ArchiveError::NoArtistReleases)
        ));
        assert!(matches!(
            ArtistArchivePlan::new(&catalog, ArtistKey::from_name("Unknown")),
            Err(ArchiveError::UnknownArtist)
        ));
        // The metadata snapshot works before any album directories exist.
        for id in (0..4).map(TrackId) {
            let path = library.track_path(id).unwrap();
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, [id.0 as u8]).unwrap();
        }
        record_stamps(&mut library);
        let catalog = Catalog::new(Arc::new(library));
        let plan = ArtistArchivePlan::new(&catalog, ArtistKey::from_name("Artist")).unwrap();
        let destination = fixture.destination();
        assert_eq!(plan.write(&destination, || false).unwrap().skipped_releases, 0);
        assert_eq!(
            archived_files(&destination),
            BTreeMap::from([
                ("Artist - Solo/01.flac".into(), vec![0]),
                ("Artist & Partner - Joint/01.flac".into(), vec![1])
            ]),
        );
    }

    #[test]
    fn artist_archive_tries_complete_copies_in_catalog_order_and_skips_whole_releases() {
        let fixture = Fixture::new();
        let complete = AlbumSpec::new("Album", "Artist", 2024);
        let missing = AlbumSpec::new("Missing", "Artist", 2024);
        let catalog = testlib::library(&[complete.clone(), complete.clone(), complete, missing.clone(), missing]);
        let mut library = (**catalog.library()).clone();
        library.roots = vec![fixture.root.join("first"), fixture.root.join("second")];
        library.albums[1].root = 1;
        library.albums[3].root = 1;
        // Copies can differ in their tags while retaining the same stable release key.
        library.albums[1].artists.clear();
        library.artists[0].albums.retain(|&id| id != AlbumId(1));
        // Same-root copies are ordered by directory, independent of their album IDs.
        library.albums[0].dir = "z".into();
        library.albums[2].dir = "a".into();
        for id in (0..10).map(TrackId) {
            let path = library.track_path(id).unwrap();
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, [id.0 as u8]).unwrap();
        }
        record_stamps(&mut library);
        fs::remove_file(library.track_path(TrackId(9)).unwrap()).unwrap();
        fs::remove_file(library.track_path(TrackId(7)).unwrap()).unwrap();
        let library = Arc::new(library);
        let catalog = Catalog::new(library.clone());
        let plan = ArtistArchivePlan::new(&catalog, ArtistKey::from_name("Artist")).unwrap();
        let destination = fixture.destination();
        let report = plan.write(&destination, || false).unwrap();
        assert_eq!(report.skipped_releases, 1);
        assert_eq!(report.skipped_titles, ["Missing"]);
        assert_eq!(archived_files(&destination)["Artist - Album/01.flac"], [4]);

        fs::remove_file(&destination).unwrap();
        fs::remove_file(library.track_path(TrackId(5)).unwrap()).unwrap();
        assert_eq!(plan.write(&destination, || false).unwrap().skipped_releases, 1);
        assert_eq!(
            archived_files(&destination),
            BTreeMap::from([("Artist - Album/01.flac".into(), vec![0]), ("Artist - Album/02.flac".into(), vec![1])]),
        );

        fs::remove_file(&destination).unwrap();
        let catalog = Catalog::with_available_roots(library.clone(), Arc::from([false, true]));
        let plan = ArtistArchivePlan::new(&catalog, ArtistKey::from_name("Artist")).unwrap();
        assert_eq!(plan.write(&destination, || false).unwrap().skipped_releases, 1);
        assert_eq!(archived_files(&destination)["Artist - Album/01.flac"], [2]);

        fs::remove_file(&destination).unwrap();
        for id in [TrackId(1), TrackId(3)] {
            fs::remove_file(library.track_path(id).unwrap()).unwrap();
        }
        assert!(matches!(plan.write(&destination, || false), Err(ArchiveError::NoArtistReleases)));
        fixture.assert_no_output();
    }

    #[test]
    fn artist_archive_separates_same_named_releases_in_a_shared_directory() {
        let fixture = Fixture::new();
        let spec = AlbumSpec::new("Album", "Artist", 2024).tracks(&["One"]).cover();
        let catalog = testlib::library(&[spec.clone(), spec]);
        let mut library = (**catalog.library()).clone();
        library.roots[0] = fixture.root.join("shared");
        library.albums[1].key = AlbumKey::from_names("Artist", "Album Second Edition");
        library.albums[1].dir = library.albums[0].dir.clone();
        library.tracks[0].file_name = "one.flac".into();
        library.tracks[0].lyrics = Some(Sidecar { file_name: "one.lrc".into(), stamp: Default::default() });
        library.tracks[1].file_name = "two.opus".into();
        let directory = library.album_dir(AlbumId(0)).unwrap();
        fs::create_dir_all(&directory).unwrap();
        for (name, bytes) in [
            ("one.flac", b"first audio".as_slice()),
            ("one.lrc", b"\xef\xbb\xbf[00:00.01] First\r\n"),
            ("two.opus", b"second audio"),
            ("cover.jpg", b"local cover"),
            ("unmatched.lrc", b"unrelated"),
        ] {
            fs::write(directory.join(name), bytes).unwrap();
        }
        record_stamps(&mut library);
        let catalog = Catalog::new(Arc::new(library));
        let plan = ArtistArchivePlan::new(&catalog, ArtistKey::from_name("Artist")).unwrap();
        let destination = fixture.destination();
        assert_eq!(plan.write(&destination, || false).unwrap().skipped_releases, 0);
        let files = archived_files(&destination);
        assert_eq!(files.len(), 5);
        let folder_of =
            |name| files.keys().filter_map(|path| path.split_once('/')).find(|(_, file)| *file == name).unwrap().0;
        let first = folder_of("one.flac");
        let second = folder_of("two.opus");
        assert_eq!(HashSet::from([first, second]), HashSet::from(["Artist - Album", "Artist - Album (2)"]));
        assert_eq!(files[&format!("{first}/one.flac")], b"first audio");
        assert_eq!(files[&format!("{first}/one.lrc")], b"\xef\xbb\xbf[00:00.01] First\r\n");
        assert_eq!(files[&format!("{first}/cover.jpg")], b"local cover");
        assert_eq!(files[&format!("{second}/two.opus")], b"second audio");
        assert_eq!(files[&format!("{second}/cover.jpg")], b"local cover");
    }

    #[test]
    fn artist_archive_discards_partial_output_on_cancel_or_source_change_after_preflight() {
        let mut fixture = Fixture::new();
        let destination = fixture.destination();
        let first = fixture.library.track_path(TrackId(0)).unwrap();
        let second = fixture.library.track_path(TrackId(1)).unwrap();
        fs::write(first, vec![7; COPY_BUFFER_SIZE * 3]).unwrap();
        record_stamps(&mut fixture.library);
        let catalog = Catalog::new(Arc::new(fixture.library.clone()));
        let plan = ArtistArchivePlan::new(&catalog, ArtistKey::from_name("Artist")).unwrap();
        assert!(matches!(plan.write(&destination, || true), Err(ArchiveError::Cancelled)));
        fixture.assert_no_output();

        let mut polls = 0;
        let mut after_first_chunk = || {
            assert!(!destination.exists());
            if fs::read_dir(&fixture.output).unwrap().next().is_some() {
                // Once the temp file exists, the worker checks before the release, file and
                // first chunk. The fourth check happens after bytes have entered the ZIP.
                polls += 1;
            }
            polls == 4
        };
        assert!(matches!(plan.write(&destination, &mut after_first_chunk), Err(ArchiveError::Cancelled)));
        fixture.assert_no_output();

        polls = 0;
        let changed_after_preflight = || {
            assert!(!destination.exists());
            if fs::read_dir(&fixture.output).unwrap().next().is_some() {
                polls += 1;
                if polls == 4 {
                    fs::write(&second, b"changed after preflight").unwrap();
                }
            }
            false
        };
        assert!(matches!(
            plan.write(&destination, changed_after_preflight),
            Err(ArchiveError::Source { path, .. }) if path == second
        ));
        fixture.assert_no_output();
    }

    #[cfg(unix)]
    #[test]
    fn an_album_copy_stops_if_a_track_is_rewritten_with_its_timestamp_preserved() {
        let mut fixture = Fixture::new();
        let first = fixture.library.track_path(TrackId(0)).unwrap();
        let bytes = vec![7; COPY_BUFFER_SIZE * 3];
        fs::write(&first, &bytes).unwrap();
        let modified = first.metadata().unwrap().modified().unwrap();
        record_stamps(&mut fixture.library);
        let mut polls = 0;
        let result = fixture.plan().write(&fixture.destination(), || {
            if fs::read_dir(&fixture.output).unwrap().next().is_some() {
                polls += 1;
                // The worker has read the first chunk from the open file.
                if polls == 3 {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                    fs::write(&first, vec![8; bytes.len()]).unwrap();
                    File::options().write(true).open(&first).unwrap().set_modified(modified).unwrap();
                }
            }
            false
        });
        assert!(polls >= 3);
        assert!(matches!(result, Err(ArchiveError::Source { .. })), "{result:?}");
        fixture.assert_no_output();
    }

    #[test]
    fn shares_only_the_selected_release_and_its_indexed_sidecars() {
        let fixture = Fixture::new();
        let root = fixture.root.join("scan");
        let selected = root.join("Artist/2024 - 音楽");
        let sibling = root.join("Artist/2025 - Elsewhere");
        fs::create_dir_all(&selected).unwrap();
        fs::create_dir_all(&sibling).unwrap();
        let wav = wav();
        let expected = [
            ("01. Cafe\u{301}.wav", &wav[..]),
            ("01. Café.lrc", "[00:00.11] Café\r\n".as_bytes()),
            ("02. Луна.wav", &wav[..]),
            ("cover.jpg", b"cover bytes"),
        ];
        for (name, bytes) in expected {
            fs::write(selected.join(name), bytes).unwrap();
        }
        for (directory, name) in [
            (&selected, "cover.png"),
            (&selected, "unmatched.lrc"),
            (&selected, "booklet.pdf"),
            (&selected, ".DS_Store"),
            (&sibling, "01. Other.wav"),
        ] {
            fs::write(directory.join(name), &wav).unwrap();
        }
        let (mut store, _) = LibraryStore::open(fixture.root.join("cache")).unwrap();
        store.set_roots([root]).unwrap();
        let outcome = store.rescan(&ScanOptions::default(), &|_| {});
        let library = &outcome.library;
        // Files added after the scan are outside the plan even inside the same release directory.
        fs::write(selected.join("03. Added later.wav"), &wav).unwrap();
        let album = library.albums.iter().position(|album| album.title == "音楽").unwrap();
        assert_eq!(library.albums.len(), 2);
        let plan = ArchivePlan::new(library, AlbumId(album as u32)).unwrap();
        let destination = fixture.destination();
        plan.write(&destination, || false).unwrap();
        let contents = archived_files(&destination);
        let expected = expected
            .map(|(name, bytes)| (format!("{}/{}", plan.folder_name, name.nfc().collect::<String>()), bytes.to_vec()));
        assert_eq!(contents, BTreeMap::from(expected));
        assert_eq!(plan.file_name(), format!("{}.zip", plan.folder_name));
    }

    #[test]
    fn deduplicates_paths_and_keeps_embedded_content_in_audio() {
        let mut fixture = Fixture::new();
        fixture.library.albums[0].cover =
            testlib::library(&[AlbumSpec::new("Album", "Artist", 2024).cover()]).library().albums[0].cover.clone();
        let cover = fixture.library.albums[0].cover.as_mut().unwrap();
        cover.embedded = true;
        cover.file_name = "missing-embedded-source.flac".to_owned();
        fixture.library.tracks[0].picture = EmbeddedPicture::Present;
        let lyrics = Sidecar { file_name: "01.lrc".to_owned(), stamp: Default::default() };
        for track in &mut fixture.library.tracks {
            track.lyrics = Some(lyrics.clone());
        }
        let lyrics_path = fixture.library.lyrics_path(TrackId(0)).unwrap();
        fs::write(lyrics_path, "same sidecar").unwrap();
        record_stamps(&mut fixture.library);
        let destination = fixture.destination();
        fixture.plan().write(&destination, || false).unwrap();
        let contents = archived_files(&destination);
        assert_eq!(contents.len(), 3);
        assert_eq!(contents["Artist - Album/01.flac"], [0; 8]);
        assert_eq!(contents["Artist - Album/01.lrc"], b"same sidecar");
        assert_eq!(contents["Artist - Album/02.flac"], [1; 8]);
    }

    #[test]
    fn makes_portable_names_and_keeps_sanitized_lyrics_with_their_track() {
        assert_eq!(portable_component("CON... ", FOLDER_NAME_LIMIT, "Album"), "_CON");
        assert_eq!(portable_component("..", FOLDER_NAME_LIMIT, "Album"), "Album");
        assert_eq!(portable_component("a\\b/c:d\n", FOLDER_NAME_LIMIT, "Album"), "a_b_c_d_");
        assert_eq!(portable_component(&"音".repeat(80), FOLDER_NAME_LIMIT, "Album"), "音".repeat(40));

        let mut names = ArchiveNames::default();
        assert_eq!(names.assign("Cafe\u{301}.flac"), "Café.flac");
        assert_eq!(names.assign("Café.lrc"), "Café.lrc");
        assert_eq!(names.assign("CAFÉ.flac"), "CAFÉ (2).flac");
        assert_eq!(names.assign("CAFÉ.lrc"), "CAFÉ (2).lrc");
        assert_eq!(names.assign("Café.FLAC"), "Café (3).FLAC");
        let long = "音".repeat(100);
        assert_eq!(names.assign(&format!("{long}.flac")), format!("{}.flac", "音".repeat(STEM_LIMIT / 3)));
    }

    #[test]
    fn rejects_loose_groups_and_paths_that_leave_the_release() {
        let mut fixture = Fixture::new();
        assert!(matches!(ArchivePlan::new(&fixture.library, AlbumId(99)), Err(ArchiveError::UnknownAlbum)));
        fixture.library.albums[0].kind = AlbumKind::NonAlbumTracks;
        assert!(matches!(ArchivePlan::new(&fixture.library, fixture.album), Err(ArchiveError::LooseTracks)));
        fixture.library.albums[0].kind = AlbumKind::Album;
        let dir = fixture.library.albums[0].dir.clone();
        fixture.library.albums[0].dir = "elsewhere/../release".into();
        assert!(matches!(ArchivePlan::new(&fixture.library, fixture.album), Err(ArchiveError::InvalidPath(_))));
        fixture.library.albums[0].dir = dir;
        for invalid in ["../other.wav", "folder/other.wav", "/other.wav", "other.wav/"] {
            fixture.library.tracks[0].file_name = invalid.into();
            assert!(matches!(ArchivePlan::new(&fixture.library, fixture.album), Err(ArchiveError::InvalidPath(_))));
        }
        fixture.library.tracks[0].file_name = "01.flac".into();
        fixture.library.tracks[0].lyrics =
            Some(Sidecar { file_name: "../outside.lrc".into(), stamp: Default::default() });
        assert!(matches!(ArchivePlan::new(&fixture.library, fixture.album), Err(ArchiveError::InvalidPath(_))));
    }

    #[test]
    fn a_replacement_drive_cannot_supply_different_tracks_at_the_same_paths() {
        let fixture = Fixture::new();
        let plan = fixture.plan();
        let root = &fixture.library.roots[0];
        let parked = fixture.root.join("disconnected");
        fs::rename(root, &parked).unwrap();
        fs::create_dir_all(&plan.directory).unwrap();
        for entry in &plan.entries {
            fs::write(&entry.source, b"another album").unwrap();
        }
        let destination = fixture.destination();
        assert!(matches!(plan.write(&destination, || false), Err(ArchiveError::Source { .. })));
        fixture.assert_no_output();
        fs::rename(root, fixture.root.join("other")).unwrap();
        fs::rename(parked, root).unwrap();
        plan.write(&destination, || false).unwrap();
        assert_eq!(archived_files(&destination).len(), 2);
    }

    #[test]
    fn discards_temp_file_after_cancellation_or_a_missing_source() {
        let mut fixture = Fixture::new();
        fs::write(fixture.library.track_path(TrackId(0)).unwrap(), vec![7; COPY_BUFFER_SIZE * 3]).unwrap();
        record_stamps(&mut fixture.library);
        let plan = fixture.plan();
        let destination = fixture.destination();
        assert!(matches!(plan.write(&destination, || true), Err(ArchiveError::Cancelled)));
        fixture.assert_no_output();
        let mut polls = 0;
        assert!(matches!(
            plan.write(&destination, || {
                // Checks before setup, the first entry and the first read precede the
                // first chunk. Cancel at the next read, while the ZIP is still partial.
                assert!(!destination.exists());
                polls += 1;
                polls == 4
            }),
            Err(ArchiveError::Cancelled)
        ));
        fixture.assert_no_output();
        fs::remove_file(&plan.entries[1].source).unwrap();
        assert!(matches!(plan.write(&destination, || false), Err(ArchiveError::Source { .. })));
        fixture.assert_no_output();
    }

    #[test]
    fn preserves_an_existing_destination_after_finalize() {
        let fixture = Fixture::new();
        let destination = fixture.destination();
        fs::write(&destination, b"existing").unwrap();
        assert!(matches!(
            fixture.plan().write(&destination, || false),
            Err(ArchiveError::Output { source, .. }) if source.kind() == io::ErrorKind::AlreadyExists
        ));
        assert_eq!(fs::read(&destination).unwrap(), b"existing");
        assert_eq!(fs::read_dir(&fixture.output).unwrap().count(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlinks_in_sources_and_directory_ancestors() {
        use std::os::unix::fs::symlink;

        let fixture = Fixture::new();
        let plan = fixture.plan();
        let file = &plan.entries[1].source;
        fs::remove_file(file).unwrap();
        symlink(&plan.entries[0].source, file).unwrap();
        assert!(
            matches!(plan.write(&fixture.destination(), || false), Err(ArchiveError::Source { path, .. }) if path == *file)
        );
        fixture.assert_no_output();

        fs::remove_file(file).unwrap();
        fs::write(file, b"ordinary file").unwrap();
        let replacement = fixture.root.join("moved");
        fs::rename(&plan.directory, &replacement).unwrap();
        symlink(replacement, &plan.directory).unwrap();
        assert!(matches!(
            plan.write(&fixture.destination(), || false),
            Err(ArchiveError::Source { path, .. }) if path == plan.directory
        ));
        fixture.assert_no_output();
    }

    #[cfg(unix)]
    #[test]
    fn a_configured_library_root_can_be_a_symlink() {
        let mut fixture = Fixture::new();
        let alias = fixture.root.join("library-link");
        std::os::unix::fs::symlink(&fixture.library.roots[0], &alias).unwrap();
        fixture.library.roots[0] = alias;
        let destination = fixture.destination();
        fixture.plan().write(&destination, || false).unwrap();
        assert_eq!(archived_files(&destination).len(), 2);
    }

    #[test]
    #[ignore = "writes and reads a 4 GiB ZIP"]
    fn writes_zip64_for_a_large_source_and_the_following_entry_offset() {
        let mut fixture = Fixture::new();
        let size = u64::from(u32::MAX) + 32;
        File::options()
            .write(true)
            .open(fixture.library.track_path(TrackId(0)).unwrap())
            .unwrap()
            .set_len(size)
            .unwrap();
        record_stamps(&mut fixture.library);
        let plan = fixture.plan();
        let destination = fixture.destination();
        plan.write(&destination, || false).unwrap();
        let mut zip = ZipArchive::new(File::open(destination).unwrap()).unwrap();
        assert_eq!(zip.len(), 2);
        {
            let mut large = zip.by_index(0).unwrap();
            assert_eq!(large.size(), size);
            assert_eq!(large.compressed_size(), size);
            assert_eq!(io::copy(&mut large, &mut io::sink()).unwrap(), size);
        }
        let mut small = zip.by_index(1).unwrap();
        assert!(small.data_start().unwrap() > u64::from(u32::MAX));
        let mut bytes = Vec::new();
        small.read_to_end(&mut bytes).unwrap();
        assert_eq!(bytes, [1; 8]);
    }
}
