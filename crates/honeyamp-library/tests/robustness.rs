//! The store against awkward file systems, on generated files that need no encoders:
//! folders that cannot be listed, entries that are not files, rewrites that keep size and
//! modification time, names with a leading dot and links.

use std::fs;
#[cfg(unix)]
use std::path::Path;
use std::path::PathBuf;
#[cfg(unix)]
use std::sync::mpsc;
use std::time::Duration;

use honeyamp_library::{LibraryStore, ProblemKind, ScanOptions, ScanOutcome};

/// A library root and a cache folder in a temporary folder.
struct Setup {
    _temp: tempfile::TempDir,
    /// The temporary folder, for what lies next to the library.
    #[cfg_attr(not(unix), expect(dead_code, reason = "only the Unix tests put things next to the library"))]
    base: PathBuf,
    root: PathBuf,
    cache: PathBuf,
}

impl Setup {
    fn new() -> Setup {
        let temp = tempfile::tempdir().expect("create a temporary folder");
        let base = fs::canonicalize(temp.path()).expect("resolve the temporary folder");
        let (root, cache) = (base.join("music"), base.join("cache"));
        fs::create_dir_all(&root).expect("create the root");
        Setup { _temp: temp, base, root, cache }
    }

    /// Writes a file that has an audio file's name but is not audio: the store keeps it
    /// as an unreadable file, which is enough to follow what it knows.
    fn file(&self, relative: &str) -> PathBuf {
        let path = self.root.join(relative);
        fs::create_dir_all(path.parent().expect("a parent")).expect("create the folder");
        fs::write(&path, b"not really audio, but a file the store has to remember").expect("write");
        path
    }

    fn store(&self) -> LibraryStore {
        let (mut store, _) = LibraryStore::open(&self.cache).expect("open the store");
        store.set_roots([self.root.clone()]).expect("set the root");
        store
    }
}

fn options() -> ScanOptions {
    ScanOptions { settle_window: Duration::ZERO, ..ScanOptions::default() }
}

fn rescan(store: &mut LibraryStore) -> ScanOutcome {
    store.rescan(&options(), &|_| {})
}

fn known_files(outcome: &ScanOutcome) -> Vec<String> {
    let mut files: Vec<String> =
        outcome.library.unreadable.iter().map(|file| format!("{}/{}", file.dir, file.file_name)).collect();
    files.sort();
    files
}

#[cfg(unix)]
#[test]
fn a_folder_that_cannot_be_listed_keeps_what_was_known() {
    use std::os::unix::fs::PermissionsExt;
    let setup = Setup::new();
    setup.file("A/2001 - Locked/1-01. One.opus");
    setup.file("A/2001 - Locked/CD2/2-01. Two.opus");
    setup.file("A/2002 - Open/1-01. One.opus");
    let mut store = setup.store();
    let before = known_files(&rescan(&mut store));
    assert_eq!(before.len(), 3);

    let locked = setup.root.join("A/2001 - Locked");
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).expect("lock");
    if fs::read_dir(&locked).is_ok() {
        // Privileges that ignore permissions: there is nothing to test.
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).expect("unlock");
        return;
    }
    // Something else changes at the same time, so that the rescan has to plan.
    fs::remove_file(setup.root.join("A/2002 - Open/1-01. One.opus")).expect("remove");
    let outcome = rescan(&mut store);
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).expect("unlock");
    assert!(
        outcome
            .problems
            .iter()
            .any(|problem| problem.path == locked && matches!(problem.kind, ProblemKind::UnreadableDir(_)))
    );
    assert_eq!(known_files(&outcome), ["A/2001 - Locked/1-01. One.opus", "A/2001 - Locked/CD2/2-01. Two.opus"]);
    assert_eq!(outcome.stats.files_removed, 1, "only the file that is really gone");

    // Readable again: nothing to read, nothing changed.
    let outcome = rescan(&mut store);
    assert!(outcome.stats.unchanged, "{:?}", outcome.stats);
    drop(store);
    let fresh_cache = setup.base.join("fresh");
    let (mut fresh, _) = LibraryStore::open(&fresh_cache).expect("open");
    fresh.set_roots([setup.root.clone()]).expect("set roots");
    assert_eq!(known_files(&rescan(&mut fresh)), known_files(&outcome));
}

#[cfg(unix)]
#[test]
fn a_named_pipe_does_not_stop_the_scan() {
    let setup = Setup::new();
    setup.file("A/2001 - B/1-01. One.opus");
    let pipe = setup.root.join("A/2001 - B/1-02. Pipe.opus");
    let status = std::process::Command::new("mkfifo").arg(&pipe).status();
    assert!(status.is_ok_and(|status| status.success()), "mkfifo must work on this system");
    let lyrics_pipe = setup.root.join("A/2001 - B/1-01. One.lrc");
    let status = std::process::Command::new("mkfifo").arg(&lyrics_pipe).status();
    assert!(status.is_ok_and(|status| status.success()), "mkfifo must work on this system");

    let (sender, receiver) = mpsc::channel();
    let mut store = setup.store();
    let cache = setup.cache.clone();
    std::thread::spawn(move || {
        let outcome = rescan(&mut store);
        let (_, lyrics) = honeyamp_library::LyricsStore::load(&outcome.library, &cache);
        let _ = sender.send((outcome, lyrics.problems.len()));
    });
    // Opening a pipe would block for ever: the scan has to finish without it.
    let (outcome, lyrics_problems) = receiver.recv_timeout(Duration::from_secs(60)).expect("the scan finishes");
    assert_eq!(known_files(&outcome), ["A/2001 - B/1-01. One.opus"]);
    let not_files: Vec<&Path> = outcome
        .problems
        .iter()
        .filter(|problem| problem.kind == ProblemKind::NotAFile)
        .map(|problem| problem.path.as_path())
        .collect();
    assert_eq!(not_files.len(), 2, "{not_files:?}");
    assert_eq!(lyrics_problems, 0, "the pipe is not taken for lyrics");
}

#[cfg(unix)]
#[test]
fn a_rewrite_that_keeps_size_and_time_is_read_again() {
    let setup = Setup::new();
    let path = setup.file("A/2001 - B/1-01. One.flac");
    let mut store = setup.store();
    rescan(&mut store);
    assert!(rescan(&mut store).stats.unchanged);

    // A retag into the padding with the timestamp preserved: same size, same time.
    let modified = fs::metadata(&path).and_then(|metadata| metadata.modified()).expect("mtime");
    let original = fs::read(&path).expect("read");
    let mut rewritten = original.clone();
    rewritten.reverse();
    std::thread::sleep(Duration::from_millis(20));
    fs::write(&path, &rewritten).expect("rewrite");
    fs::File::options().write(true).open(&path).and_then(|file| file.set_modified(modified)).expect("restore");
    assert_eq!(fs::metadata(&path).expect("metadata").len(), original.len() as u64);

    let outcome = rescan(&mut store);
    assert!(!outcome.stats.unchanged);
    assert_eq!(outcome.stats.files_read, 1);
    assert!(rescan(&mut store).stats.unchanged);
}

#[test]
fn dotted_names_are_scanned_and_tool_leftovers_are_not() {
    let setup = Setup::new();
    setup.file("...And the Tin Foxes/2002 - Source/1-01. One.opus");
    setup.file(".38 Calibre/2001 - Ready/1-01. One.opus");
    setup.file("Mara Vale/2001 - Copper/1-01. One.opus");
    setup.file(".stversions/Mara Vale/2001 - Copper/1-01. One.opus");
    setup.file(".Trash-1000/files/1-01. One.opus");
    setup.file("Mara Vale/2001 - Copper/._1-01. One.opus");
    let mut store = setup.store();
    let outcome = rescan(&mut store);
    assert_eq!(
        known_files(&outcome),
        [
            "...And the Tin Foxes/2002 - Source/1-01. One.opus",
            ".38 Calibre/2001 - Ready/1-01. One.opus",
            "Mara Vale/2001 - Copper/1-01. One.opus"
        ]
    );
    assert!(outcome.problems.iter().all(|problem| matches!(problem.kind, ProblemKind::UnreadableAudio(_))));
    assert!(rescan(&mut store).stats.unchanged);
    // A rescan of the dotted folder alone agrees.
    let scoped = store.rescan_dirs(&[setup.root.join("...And the Tin Foxes")], &options(), &|_| {});
    assert!(scoped.stats.unchanged && scoped.stats.dirs_walked == 2, "{:?}", scoped.stats);
}

#[cfg(unix)]
#[test]
fn links_neither_duplicate_nor_flip_albums() {
    let setup = Setup::new();
    setup.file("A/2001 - B/1-01. One.opus");
    // A link back into the library, and a loop.
    std::os::unix::fs::symlink(setup.root.join("A"), setup.root.join("again")).expect("symlink");
    std::os::unix::fs::symlink(&setup.root, setup.root.join("A/2001 - B/loop")).expect("symlink");
    // Two links to one folder outside the library, among many folders listed in parallel.
    let outside = setup.base.join("outside");
    fs::create_dir_all(outside.join("2007 - X")).expect("create");
    fs::write(outside.join("2007 - X/1-01. One.opus"), b"x").expect("write");
    for artist in ["C", "D"] {
        for pad in 0..30 {
            fs::create_dir_all(setup.root.join(artist).join(format!("pad {pad}"))).expect("create");
        }
        std::os::unix::fs::symlink(&outside, setup.root.join(artist).join("link")).expect("symlink");
    }

    let mut store = setup.store();
    let outcome = rescan(&mut store);
    assert_eq!(
        known_files(&outcome),
        ["A/2001 - B/1-01. One.opus", "C/link/2007 - X/1-01. One.opus", "D/link/2007 - X/1-01. One.opus"]
    );
    for _ in 0..10 {
        let again = rescan(&mut store);
        assert!(again.stats.unchanged, "the same folders every time: {:?}", again.stats);
    }
    // A rescan of one linked folder agrees with the whole walk.
    let scoped = store.rescan_dirs(&[setup.root.join("D/link")], &options(), &|_| {});
    assert!(scoped.stats.unchanged, "{:?}", scoped.stats);
}
