//! Immutable plays in a shared music folder. Only the local database decides
//! whether a play has been counted. A filename cache saves reads between polls.

use std::{
    collections::{BinaryHeap, HashMap, HashSet, VecDeque},
    fs::File,
    io::{self, ErrorKind, Read, Write},
    path::{Component, Path},
};

use honeyamp_i18n::tr;
use honeyamp_library::{AlbumKey, TrackKey};
use serde::{Deserialize, Serialize};

use super::Event;

const MAX_BYTES: u64 = 4096;
pub(super) const BATCH: usize = 256;
const VERSION: u32 = 1;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    version: u32,
    event: Event,
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, message)
}

fn hex(text: &str, len: usize) -> bool {
    text.len() == len && text.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
}

fn validate(event: &Event) -> io::Result<()> {
    // Keep clock skew between devices. Require a representable calendar date
    // and a positive duration, with the end before year 10000.
    const LIMIT_MS: i64 = 253_402_300_800_000;
    if !hex(&event.id, 32)
        || !event.track_key.parse::<TrackKey>().is_ok_and(|key| key.to_string() == event.track_key)
        || !event.album_key.parse::<AlbumKey>().is_ok_and(|key| key.to_string() == event.album_key)
        || !(0..LIMIT_MS).contains(&event.started_at_ms)
        || !(1..LIMIT_MS - event.started_at_ms).contains(&event.heard_ms)
    {
        return Err(invalid(tr("card-event-invalid")));
    }
    Ok(())
}

fn load(shard: &Directory, name: &str) -> io::Result<Event> {
    let file = shard.file(name)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.len() > MAX_BYTES {
        return Err(invalid(tr("card-file-size")));
    }
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 != metadata.len() {
        return Err(invalid(tr("card-file-changed")));
    }
    let record: Record = serde_json::from_slice(&bytes).map_err(|_| invalid(tr("card-file-invalid")))?;
    if record.version != VERSION {
        return Err(invalid(tr("card-unsupported")));
    }
    validate(&record.event)?;
    if !name.starts_with(&record.event.id) {
        return Err(invalid(tr("card-mismatch")));
    }
    Ok(record.event)
}

enum Open {
    Existing,
    Initialize { allow_empty: bool },
}

// Keep all three handles open until the operation finishes. On Windows this
// prevents directories being renamed while their children are opened by path.
fn journal(root: &Path, mode: Open) -> io::Result<(Directory, Directory, Directory)> {
    if root.components().any(|c| c == Component::ParentDir) {
        return Err(invalid(tr("card-resolved")));
    }
    let root = Directory::root(root)?;
    // Check the same pinned directory that would receive the journal. An empty
    // mount point can still be writable while the music drive is unplugged.
    let create = match mode {
        Open::Existing => false,
        Open::Initialize { allow_empty: true } => true,
        Open::Initialize { allow_empty: false } => {
            let mut names = root.names()?;
            names
                .find(|entry| match entry {
                    Ok(name) => {
                        !matches!(name.as_str(), "." | "..") && !honeyamp_library::names::is_root_metadata(name)
                    }
                    Err(_) => true,
                })
                .transpose()?
                .is_some()
        }
    };
    let app = root.child(".honeyamp", create)?;
    let history = app.child("history", create)?;
    Ok((root, app, history))
}

pub(super) fn prepare(root: &Path, allow_empty: bool) -> io::Result<()> {
    let (_root, _app, history) = journal(root, Open::Initialize { allow_empty })?;
    history.check_writable()
}

pub(super) fn publish(root: &Path, event: &Event) -> io::Result<()> {
    validate(event)?;
    // Only prepare may initialize a journal. The drive can disappear between
    // that check and any individual publication in the batch.
    let (_root, _app, history) = journal(root, Open::Existing)?;
    let shard = history.child(&event.id[..2], true)?;
    let name = format!("{}.json", event.id);
    let bytes = serde_json::to_vec(&Record { version: VERSION, event: event.clone() })?;
    match shard.publish(&name, &bytes) {
        // A crash between publication and the outbox commit leaves this file.
        Err(error) if error.kind() == ErrorKind::AlreadyExists => {
            if load(&shard, &name)? == *event {
                Ok(())
            } else {
                Err(invalid(tr("card-conflict")))
            }
        }
        result => result,
    }
}

// The common filename fits in 16 bytes. Keep conflict copies distinct
// from the original even though they describe the same listening event.
#[derive(Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Filename {
    Play([u8; 16]),
    Conflict(Box<str>),
}

fn candidate(shard: &str, name: &str) -> Option<Filename> {
    let stem = name.strip_suffix(".json")?;
    let (id, conflict) = stem.split_once(".sync-conflict-").map_or((stem, None), |(id, tag)| (id, Some(tag)));
    if !hex(id, 32) || !id.starts_with(shard) {
        return None;
    }
    if let Some(tag) = conflict {
        return (!tag.is_empty() && tag.len() <= 80 && tag.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
            .then(|| Filename::Conflict(name.into()));
    }
    Some(Filename::Play(u128::from_str_radix(id, 16).ok()?.to_be_bytes()))
}

/// Keep at most 256 directory names between batches. A cold import should
/// not walk every directory again after each 256 accepted files.
#[derive(Default)]
pub(super) struct Scan {
    remaining: VecDeque<(String, Option<String>)>,
    known: HashMap<String, HashSet<Filename>>,
}

impl Scan {
    #[cfg(test)]
    fn len(&self) -> usize {
        self.known.values().map(HashSet::len).sum()
    }
}

pub(super) fn read(
    root: &Path,
    seen: &mut Scan,
    cancelled: impl Fn() -> bool,
    mut accept: impl FnMut(&Event) -> io::Result<()>,
) -> io::Result<()> {
    if cancelled() {
        return Ok(());
    }
    let (_root, _app, history) = match journal(root, Open::Existing) {
        Err(error) if error.kind() == ErrorKind::NotFound && root.is_dir() => {
            *seen = Scan::default();
            return Ok(());
        }
        result => result?,
    };
    let mut problem = None;
    if seen.remaining.is_empty() {
        let mut prefixes = HashSet::new();
        for entry in history.names()? {
            if cancelled() {
                return Ok(());
            }
            let prefix = entry?;
            if hex(&prefix, 2) {
                prefixes.insert(prefix);
            }
        }
        seen.known.retain(|prefix, _| prefixes.contains(prefix));
        seen.remaining.extend(prefixes.into_iter().map(|prefix| (prefix, None)));
    }
    let mut left = BATCH;
    while left > 0
        && let Some((prefix, after)) = seen.remaining.pop_front()
    {
        if cancelled() {
            return Ok(());
        }
        let shard = match history.child(&prefix, false) {
            Ok(shard) => shard,
            Err(error) => {
                problem.get_or_insert(error);
                continue;
            }
        };
        let known = seen.known.entry(prefix.clone()).or_default();
        let mut present = HashSet::new();
        let mut batch = BinaryHeap::new();
        let mut more = false;
        for name in shard.names()? {
            if cancelled() {
                return Ok(());
            }
            let name = name?;
            let Some(key) = candidate(&prefix, &name) else {
                continue;
            };
            if known.contains(&key) {
                present.insert(key);
                continue;
            }
            // Visit each filename at most once per pass, including failures.
            // Keep the smallest remaining names regardless of directory order.
            if after.as_ref().is_some_and(|last| &name <= last) {
                continue;
            }
            batch.push((name, key));
            if batch.len() > left {
                batch.pop();
                more = true;
            }
        }
        *known = present;
        if more && let Some((last, _)) = batch.peek() {
            seen.remaining.push_back((prefix, Some(last.clone())));
        }
        left -= batch.len();
        for (name, key) in batch {
            if cancelled() {
                return Ok(());
            }
            match load(&shard, &name) {
                Ok(event) => {
                    if cancelled() {
                        return Ok(());
                    }
                    accept(&event)?;
                    known.insert(key);
                }
                Err(error) => {
                    problem.get_or_insert(error);
                }
            }
        }
    }
    problem.map_or(Ok(()), Err)
}

#[cfg(unix)]
use unix::Directory;
#[cfg(unix)]
mod unix {
    use rustix::fs::{Access, AtFlags, Dir, Mode, OFlags, accessat, mkdirat, open, openat, unlinkat};
    use rustix::io::Errno;

    use super::*;

    pub(super) struct Directory(File);

    impl Directory {
        const FLAGS: OFlags = OFlags::DIRECTORY.union(OFlags::NOFOLLOW).union(OFlags::CLOEXEC).union(OFlags::RDONLY);

        pub(super) fn root(path: &Path) -> io::Result<Self> {
            Ok(Self(open(path, Self::FLAGS, Mode::empty())?.into()))
        }

        pub(super) fn child(&self, name: &str, create: bool) -> io::Result<Self> {
            // Pin each directory by descriptor. Never follow a link swapped in
            // between checking a name and publishing or opening its children.
            let get = || openat(&self.0, name, Self::FLAGS, Mode::empty());
            let fd = match get() {
                Err(Errno::NOENT) if create => {
                    match mkdirat(&self.0, name, Mode::RWXU) {
                        Ok(()) => self.0.sync_all()?,
                        Err(Errno::EXIST) => {}
                        Err(error) => return Err(error.into()),
                    }
                    get()?
                }
                result => result?,
            };
            Ok(Self(fd.into()))
        }

        pub(super) fn check_writable(self) -> io::Result<()> {
            accessat(&self.0, ".", Access::WRITE_OK | Access::EXEC_OK, AtFlags::empty())?;
            Ok(())
        }

        pub(super) fn file(&self, name: &str) -> io::Result<File> {
            let flags = OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK | OFlags::NOCTTY;
            Ok(openat(&self.0, name, flags, Mode::empty())?.into())
        }

        pub(super) fn names(&self) -> io::Result<impl Iterator<Item = io::Result<String>>> {
            Ok(Dir::read_from(&self.0)?.map(|entry| Ok(entry?.file_name().to_str().unwrap_or_default().to_owned())))
        }

        pub(super) fn publish(&self, name: &str, bytes: &[u8]) -> io::Result<()> {
            let dir = &self.0;
            let temp = format!(".{:016x}.tmp", fastrand::u64(..));
            let flags = OFlags::CREATE | OFlags::EXCL | OFlags::WRONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
            let mut file = File::from(openat(dir, temp.as_str(), flags, Mode::RUSR | Mode::WUSR)?);
            let result = (|| -> io::Result<()> {
                file.write_all(bytes)?;
                file.sync_all()?;
                #[cfg(any(target_os = "linux", target_os = "macos"))]
                rustix::fs::renameat_with(dir, temp.as_str(), dir, name, rustix::fs::RenameFlags::NOREPLACE)?;
                #[cfg(not(any(target_os = "linux", target_os = "macos")))]
                rustix::fs::linkat(dir, temp.as_str(), dir, name, AtFlags::empty())?;
                Ok(())
            })();
            if result.is_err() || !cfg!(any(target_os = "linux", target_os = "macos")) {
                let _ = unlinkat(dir, temp.as_str(), AtFlags::empty());
            }
            result?;
            dir.sync_all()
        }
    }
}

#[cfg(windows)]
use windows::Directory;
#[cfg(windows)]
mod windows {
    use std::{
        fs,
        os::windows::fs::{MetadataExt, OpenOptionsExt},
        path::PathBuf,
    };

    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ADD_FILE, FILE_ADD_SUBDIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_LIST_DIRECTORY, FILE_READ_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE,
        FILE_TRAVERSE, SYNCHRONIZE,
    };

    use super::*;

    pub(super) struct Directory {
        path: PathBuf,
        handle: File,
    }

    fn open(path: &Path, directory: bool, write: bool) -> io::Result<File> {
        let mut flags = FILE_FLAG_OPEN_REPARSE_POINT;
        let mut options = File::options();
        options.read(true).share_mode(FILE_SHARE_READ);
        if directory {
            // A rename into a directory can open it with FILE_ADD_FILE. Permit
            // writes through concurrent directory handles, but keep denying
            // FILE_SHARE_DELETE so the pinned path cannot be renamed away.
            options.share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE);
            flags |= FILE_FLAG_BACKUP_SEMANTICS;
            let extra = if write { FILE_ADD_SUBDIRECTORY | FILE_ADD_FILE } else { 0 };
            options.access_mode(FILE_READ_ATTRIBUTES | FILE_LIST_DIRECTORY | FILE_TRAVERSE | SYNCHRONIZE | extra);
        }
        let file = options.custom_flags(flags).open(path)?;
        let meta = file.metadata()?;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 || meta.is_dir() != directory {
            return Err(invalid(tr("card-type")));
        }
        Ok(file)
    }

    impl Directory {
        pub(super) fn root(path: &Path) -> io::Result<Self> {
            Ok(Self { path: path.to_owned(), handle: open(path, true, false)? })
        }

        pub(super) fn child(&self, name: &str, create: bool) -> io::Result<Self> {
            let path = self.path.join(name);
            if create
                && let Err(error) = fs::create_dir(&path)
                && error.kind() != ErrorKind::AlreadyExists
            {
                return Err(error);
            }
            Self::root(&path)
        }

        pub(super) fn check_writable(self) -> io::Result<()> {
            drop(self.handle);
            open(&self.path, true, true)?;
            Ok(())
        }

        pub(super) fn file(&self, name: &str) -> io::Result<File> {
            open(&self.path.join(name), false, false)
        }

        pub(super) fn names(&self) -> io::Result<impl Iterator<Item = io::Result<String>>> {
            Ok(fs::read_dir(&self.path)?.map(|entry| Ok(entry?.file_name().into_string().unwrap_or_default())))
        }

        pub(super) fn publish(&self, name: &str, bytes: &[u8]) -> io::Result<()> {
            let mut temp = tempfile::NamedTempFile::new_in(&self.path).map_err(|error| {
                io::Error::new(
                    error.kind(),
                    honeyamp_i18n::format("card-creating", &[("error", error.to_string().into())]),
                )
            })?;
            temp.write_all(bytes)?;
            temp.as_file().sync_all()?;
            temp.into_temp_path().persist_noclobber(self.path.join(name)).map_err(|error| {
                io::Error::new(
                    error.error.kind(),
                    honeyamp_i18n::format("card-publishing", &[("error", error.error.to_string().into())]),
                )
            })?;
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{fs, path::PathBuf};

    use super::*;

    fn event(id: usize) -> Event {
        Event {
            id: format!("{id:032x}"),
            track_key: "h:12345678901234567890123456789012".into(),
            album_key: "mb:0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0".into(),
            started_at_ms: 1_700_000_000_000,
            heard_ms: 200_000,
        }
    }

    fn path(root: &Path, event: &Event) -> PathBuf {
        root.join(".honeyamp/history").join(&event.id[..2]).join(format!("{}.json", event.id))
    }

    #[test]
    fn publishing_twice_is_safe_but_never_replaces_a_different_record() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let first = event(1);
        prepare(root, true).unwrap();
        assert_eq!(fs::read_dir(root.join(".honeyamp/history")).unwrap().count(), 0);
        publish(root, &first).unwrap();
        publish(root, &first).unwrap();
        let changed = Event { heard_ms: 123, ..first.clone() };
        assert!(publish(root, &changed).is_err());
        let file = path(root, &first);
        assert_eq!(fs::read_dir(file.parent().unwrap()).unwrap().count(), 1);
        let conflict = file.with_extension("sync-conflict-20260101-000000-ABCDEFG.json");
        fs::rename(&file, &conflict).unwrap();
        let mut seen = Scan::default();
        read(
            root,
            &mut seen,
            || false,
            |play| {
                assert_eq!(play, &first);
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(seen.len(), 1);
        read(root, &mut seen, || false, |_| panic!("already accepted")).unwrap();
        fs::rename(conflict, file).unwrap();
        read(root, &mut seen, || false, |_| Ok(())).unwrap();
        assert_eq!(seen.known["00"], HashSet::from([Filename::Play(1_u128.to_be_bytes())]));
    }

    #[test]
    fn bad_records_and_failed_commits_are_retried_without_blocking_other_files() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let first = event(1);
        let mut seen = Scan::default();
        prepare(root, true).unwrap();
        publish(root, &first).unwrap();
        assert!(read(root, &mut seen, || false, |_| Err(io::Error::other("commit failed"))).is_err());
        assert_eq!(seen.len(), 0);
        let file = path(root, &first);
        let original = fs::read(&file).unwrap();
        publish(root, &event(2)).unwrap();
        let unsupported = Record { version: 2, event: first.clone() };
        let wrong_id = Record { version: VERSION, event: event(2) };
        for bad in [
            b"{".to_vec(),
            vec![0; MAX_BYTES as usize + 1],
            serde_json::to_vec(&unsupported).unwrap(),
            serde_json::to_vec(&wrong_id).unwrap(),
        ] {
            fs::write(&file, bad).unwrap();
            assert!(
                read(
                    root,
                    &mut seen,
                    || false,
                    |play| {
                        assert_eq!(play, &event(2));
                        Ok(())
                    }
                )
                .is_err()
            );
            assert_eq!(seen.len(), 1);
        }
        fs::write(&file, original).unwrap();
        read(
            root,
            &mut seen,
            || false,
            |play| {
                assert_eq!(play, &first);
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(seen.len(), 2);
    }

    #[test]
    fn broken_files_cannot_starve_later_files_or_new_shards() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        fs::create_dir_all(root.join(".honeyamp/history/00")).unwrap();
        for id in 0..=BATCH {
            fs::write(path(root, &event(id)), b"{").unwrap();
        }
        let mut seen = Scan::default();
        assert!(read(root, &mut seen, || false, |_| Ok(())).is_err());
        let late = event(BATCH + 1);
        let another = Event { id: format!("01{:030x}", 1), ..event(1) };
        publish(root, &late).unwrap();
        publish(root, &another).unwrap();
        let mut accepted = HashSet::new();
        for _ in 0..4 {
            let _ = read(
                root,
                &mut seen,
                || false,
                |play| {
                    assert!(accepted.insert(play.id.clone()));
                    Ok(())
                },
            );
        }
        assert_eq!(accepted, HashSet::from([late.id, another.id]));
        let repaired = event(0);
        let record = Record { version: VERSION, event: repaired.clone() };
        fs::write(path(root, &repaired), serde_json::to_vec(&record).unwrap()).unwrap();
        for _ in 0..4 {
            let _ = read(
                root,
                &mut seen,
                || false,
                |play| {
                    assert!(accepted.insert(play.id.clone()));
                    Ok(())
                },
            );
        }
        assert!(accepted.contains(&repaired.id));
    }

    #[test]
    fn catching_up_does_not_revisit_the_whole_archive_per_batch() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        const COUNT: usize = 4 * BATCH;
        for shard in 0..4 {
            fs::create_dir_all(root.join(format!(".honeyamp/history/{shard:02x}"))).unwrap();
        }
        for id in 0..COUNT {
            let mut play = event(id);
            play.id = format!("{:02x}{id:030x}", id % 4);
            let record = Record { version: VERSION, event: play };
            fs::write(path(root, &record.event), serde_json::to_vec(&record).unwrap()).unwrap();
        }

        let mut seen = Scan::default();
        let mut accepted = HashSet::new();
        for remaining in (0..4).rev() {
            read(
                root,
                &mut seen,
                || false,
                |play| {
                    assert!(accepted.insert(play.id.clone()));
                    Ok(())
                },
            )
            .unwrap();
            assert_eq!(seen.remaining.len(), remaining);
            assert_eq!(seen.known.len(), 4 - remaining);
            assert_eq!(accepted.len(), COUNT - remaining * BATCH);
        }
        // New arrivals in an already visited directory are found next pass.
        let late = event(COUNT);
        publish(root, &late).unwrap();
        read(
            root,
            &mut seen,
            || false,
            |play| {
                assert_eq!(play, &late);
                assert!(accepted.insert(play.id.clone()));
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(accepted.len(), COUNT + 1);
    }

    #[test]
    fn only_a_bounded_batch_is_opened_and_cancellation_stops_commits() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let mut seen = Scan::default();
        let stopped = std::cell::Cell::new(false);
        fs::create_dir_all(root.join(".honeyamp/history/00")).unwrap();
        for id in 0..BATCH + 3 {
            let file = path(root, &event(id));
            let record = Record { version: VERSION, event: event(id) };
            fs::write(file, serde_json::to_vec(&record).unwrap()).unwrap();
        }
        read(root, &mut seen, || false, |_| Ok(())).unwrap();
        assert_eq!(seen.len(), BATCH);
        read(
            root,
            &mut seen,
            || stopped.get(),
            |_| {
                stopped.set(true);
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(seen.len(), BATCH + 1);
        read(root, &mut seen, || false, |_| Ok(())).unwrap();
        assert_eq!(seen.len(), BATCH + 3);
    }

    #[test]
    fn missing_roots_and_invalid_events_create_nothing() {
        let temp = tempfile::tempdir().unwrap();
        let absent = temp.path().join("offline");
        assert!(prepare(&absent, true).is_err());
        assert!(publish(&absent, &event(1)).is_err());
        assert!(read(&absent, &mut Scan::default(), || false, |_| Ok(())).is_err());
        assert!(!absent.exists());
        for bad in [
            Event { id: "../escape".into(), ..event(1) },
            Event { album_key: "not a key".into(), ..event(1) },
            Event { track_key: String::new(), ..event(1) },
            Event { heard_ms: 0, ..event(1) },
            Event { started_at_ms: -1, ..event(1) },
            Event { started_at_ms: i64::MAX, ..event(1) },
        ] {
            assert!(publish(temp.path(), &bad).is_err());
        }
        assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 0);
    }

    #[cfg(unix)]
    #[test]
    fn prepare_detects_an_unwritable_journal_before_the_first_play() {
        use std::os::unix::fs::PermissionsExt;

        let temp = tempfile::tempdir().unwrap();
        let history = temp.path().join(".honeyamp/history");
        prepare(temp.path(), true).unwrap();
        fs::set_permissions(&history, fs::Permissions::from_mode(0o500)).unwrap();
        // A privileged process can still write in a read-only directory.
        let writable = fs::create_dir(history.join("probe")).is_ok();
        let result = prepare(temp.path(), false);
        fs::set_permissions(&history, fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(result.is_ok(), writable);
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_in_the_journal_are_never_followed() {
        use std::os::unix::fs::symlink;
        let temp = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let first = event(1);
        prepare(outside.path(), true).unwrap();
        publish(outside.path(), &first).unwrap();
        for relative in [
            ".honeyamp",
            ".honeyamp/history",
            ".honeyamp/history/00",
            ".honeyamp/history/00/00000000000000000000000000000001.json",
        ] {
            let root = temp.path().join(relative.len().to_string());
            let link = root.join(relative);
            fs::create_dir_all(link.parent().unwrap()).unwrap();
            symlink(outside.path().join(relative), link).unwrap();
            assert!(publish(&root, &first).is_err());
            assert!(read(&root, &mut Scan::default(), || false, |_| panic!("followed a link")).is_err());
        }
    }
}
