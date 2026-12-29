//! The user data store as the player thread uses it.
//!
//! Reads happen on the player thread: in WAL mode they never wait for a writer. Writes go to
//! a thread of their own, in order, so the player thread never waits for the disk or for
//! another program holding the database. While the database is busy the writer keeps
//! trying, holding on to what is still to be written; nothing is dropped because of a lock.
//! Only a file that cannot be used at all (somebody else's, a newer schema, a folder that
//! cannot be created) makes the player keep its data in memory for the run.

use std::collections::{HashMap, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use honeyamp_library::TrackKey;

use crate::command::LyricsChoice;
use crate::history::Play;
use crate::queue::{Cursor, QueueSnapshot};
use crate::store::{MergeReport, SearchPick, StoreError, StoredSession, UserStore, lyrics_source_setting};

use super::{Input, PlayerEvent, Publish, Update};

pub(crate) type MergeReply = Sender<Result<String, String>>;

/// How long opening the store at start may wait for another program.
const OPEN_AT_START: Duration = Duration::from_secs(2);

/// The longest pause between two tries of a busy database.
const MAX_RETRY_PAUSE: Duration = Duration::from_millis(500);

pub(super) const HISTORY_ROOT: &str = "history_sync.root";

// A locked database can outlive the shutdown deadline. Keep the old opt-in
// from coming back until the writer has committed the new preference. This
// marker contains no folder name or listening data.
fn history_guard(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".history-paused");
    PathBuf::from(name)
}

fn history_setting(write: &Write) -> bool {
    matches!(write, Write::Setting { key, .. } if key == HISTORY_ROOT)
}

/// A change to the user data.
#[derive(Debug)]
pub(crate) enum Write {
    Play(Play),
    /// The store was still locked when playback began. Resolve the saved
    /// opt-in in write order, before any subsequent change to that setting.
    PendingPlay {
        play: Play,
        folders: Vec<PathBuf>,
        input: Sender<Input>,
    },
    SyncedPlay {
        play: Play,
        root: String,
        wake: mpsc::SyncSender<()>,
    },
    LyricOffset {
        track: String,
        offset_ms: i64,
    },
    Session {
        library: String,
        queue: Arc<QueueSnapshot>,
        cursor: Cursor,
        position: Duration,
    },
    Setting {
        key: String,
        value: String,
    },
    SearchPick(SearchPick),
    OutputDelayCorrection {
        device: String,
        correction_ms: i32,
    },
    /// Follow confirmed retags, then stop redirecting any names in use again.
    MoveKeys(honeyamp_library::KeyMoves),
    ReclaimKeys(Arc<crate::catalog::Catalog>),
    RememberRecordings(Arc<crate::catalog::Catalog>),
    Merge {
        path: PathBuf,
        input: Sender<Input>,
        reply: Option<MergeReply>,
        revision: u64,
    },
}

enum Message {
    Write(Write),
    /// Write what is left, giving up at the deadline, and end.
    Shutdown(Instant),
}

/// Where the data goes.
enum Backend {
    /// The file: read here, written by the writer thread.
    File { reader: Option<UserStore>, last_try: Option<Instant>, writer: Writer },
    /// The file cannot be used: everything stays in memory for this run.
    Memory(UserStore),
}

struct Writer {
    sender: Sender<Message>,
    thread: Option<JoinHandle<()>>,
}

/// The user data of the player. See the [module documentation](self).
pub(crate) struct UserData {
    path: PathBuf,
    backend: Backend,
    /// Lyric offsets and settings written in this run, so that reads see them before the
    /// writer has stored them.
    offsets: HashMap<String, (i64, u64)>,
    settings: HashMap<String, (String, u64)>,
    corrections: HashMap<String, i32>,
    revision: u64,
}

impl UserData {
    /// Opens the store at `path`. Fails only when not even a store in memory works.
    pub(crate) fn open(path: &Path, publish: &Publish) -> Result<UserData, StoreError> {
        let error = |text: String| publish(Update::Event(PlayerEvent::Error(text)));
        let backend = match UserStore::open_with_patience(path, OPEN_AT_START) {
            Ok(reader) => Backend::File { reader: Some(reader), last_try: None, writer: Writer::start(path, publish)? },
            Err(busy) if busy.is_busy() => {
                error(format!(
                    "the user data is in use by another program ({busy}); plays, lyric offsets and the session are \
                     written as soon as it is free"
                ));
                Backend::File { reader: None, last_try: Some(Instant::now()), writer: Writer::start(path, publish)? }
            }
            Err(unusable) => {
                error(format!(
                    "{unusable}; plays, lyric offsets and the session are kept in memory until the player quits"
                ));
                Backend::Memory(UserStore::open(":memory:")?)
            }
        };
        Ok(UserData {
            path: path.to_path_buf(),
            backend,
            offsets: HashMap::new(),
            settings: HashMap::new(),
            corrections: HashMap::new(),
            revision: 0,
        })
    }

    /// Only a persistent store can share an outbox with the history worker.
    pub(crate) fn file(&self) -> Option<&Path> {
        (matches!(self.backend, Backend::File { .. }) && self.path != Path::new(":memory:")).then_some(&self.path)
    }

    pub(super) fn history_paused(&self) -> bool {
        self.file().is_some_and(|path| {
            let marker = fs::symlink_metadata(history_guard(path));
            !matches!(marker, Err(error) if error.kind() == std::io::ErrorKind::NotFound)
        })
    }

    /// The store to read from, opening it again now and then while it was busy.
    fn reader(&mut self) -> Option<&mut UserStore> {
        match &mut self.backend {
            Backend::Memory(store) => Some(store),
            Backend::File { reader, last_try, .. } => {
                if reader.is_none() && last_try.is_none_or(|at| at.elapsed() >= Duration::from_secs(1)) {
                    *last_try = Some(Instant::now());
                    *reader = UserStore::open_with_patience(&self.path, Duration::from_millis(50)).ok();
                }
                reader.as_mut()
            }
        }
    }

    pub(crate) fn lyric_offset(&mut self, track: &str) -> i64 {
        if let Some(&(offset, _)) = self.offsets.get(track) {
            return offset;
        }
        self.reader().and_then(|store| store.lyric_offset(track).ok()).unwrap_or(0)
    }

    pub(crate) fn restore_instrumentals(&mut self, gate: Option<&crate::net::Gate>) {
        let Some(gate) = gate else { return };
        let preferences = self.lyrics_preferences();
        let mut keys = gate.instrumental.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        keys.clear();
        keys.extend(preferences.into_iter().filter_map(|(key, (_, forced))| forced.then_some(key)));
    }

    /// Read all source choices in one query, including edits still waiting for the writer.
    pub(crate) fn lyrics_preferences(&mut self) -> HashMap<TrackKey, (bool, bool)> {
        let mut preferences: HashMap<_, _> = self
            .reader()
            .and_then(|store| store.lyrics_sources().ok())
            .unwrap_or_default()
            .into_iter()
            .map(|(key, value)| (key, Self::source_choice(&value)))
            .collect();
        for (setting, (value, _)) in &self.settings {
            if let Some(key) = setting.strip_prefix("lyrics_source:").and_then(|key| key.parse().ok()) {
                preferences.insert(key, Self::source_choice(value));
            }
        }
        preferences
    }

    pub(crate) fn lyrics_preference(&mut self, track: &str) -> (bool, bool) {
        self.setting(&lyrics_source_setting(track)).as_deref().map(Self::source_choice).unwrap_or_default()
    }

    fn source_choice(value: &str) -> (bool, bool) {
        match value {
            "instrumental" => (false, true),
            "instrumental-local" => (true, true),
            _ => (value == LyricsChoice::Local.name(), false),
        }
    }

    /// The output delay correction of a device, in milliseconds; 0 when none was set or the
    /// store cannot be read.
    pub(crate) fn output_delay_correction(&mut self, device: &str) -> i32 {
        if let Some(&correction) = self.corrections.get(device) {
            return correction;
        }
        self.reader().and_then(|store| store.output_delay_correction(device).ok()).unwrap_or(0)
    }

    /// Retry a database that was busy when the player started. An unusable
    /// database stays in memory for this run and cannot be recovered here.
    pub(super) fn waiting_for_store(&mut self) -> bool {
        self.reader().is_none()
    }

    /// One-time preference migration needs a durable marker and must distinguish
    /// missing keys from a database that could not be read.
    pub(super) fn persistent_reader(&mut self) -> Option<&UserStore> {
        self.file()?;
        self.reader().map(|store| &*store)
    }

    /// Missing settings may use defaults. An unavailable database must not
    /// silently permit network requests or unmute playback.
    pub(super) fn protected_flag(&mut self, key: &str, default: bool, unavailable: bool) -> bool {
        if let Some((value, _)) = self.settings.get(key) {
            return value == "true";
        }
        if matches!(self.backend, Backend::Memory(_)) {
            return unavailable;
        }
        match self.reader().and_then(|store| store.setting(key).ok()) {
            Some(value) => value.map_or(default, |value| value == "true"),
            None => unavailable,
        }
    }

    pub(crate) fn setting(&mut self, key: &str) -> Option<String> {
        if let Some((value, _)) = self.settings.get(key) {
            return Some(value.clone());
        }
        self.reader().and_then(|store| store.setting(key).ok().flatten())
    }

    pub(crate) fn track_play_counts(&mut self) -> HashMap<String, u64> {
        self.reader().and_then(|store| store.track_play_counts().ok()).unwrap_or_default()
    }

    pub(crate) fn album_play_counts(&mut self) -> HashMap<String, u64> {
        self.reader().and_then(|store| store.album_play_counts().ok()).unwrap_or_default()
    }

    pub(crate) fn albums_last_played(&mut self) -> Result<HashMap<String, std::time::SystemTime>, StoreError> {
        match self.reader() {
            Some(store) => store.albums_last_played(),
            None => Ok(HashMap::new()),
        }
    }

    /// Every pick from search results; none while the store cannot be read.
    pub(crate) fn search_picks(&mut self) -> Vec<SearchPick> {
        self.reader().and_then(|store| store.search_picks().ok()).unwrap_or_default()
    }

    /// The saved session; `None` while the store cannot be read.
    pub(crate) fn load_session(&mut self, library: Option<&str>) -> Option<Result<Option<StoredSession>, StoreError>> {
        self.reader().map(|store| store.load_session_for(library))
    }

    /// Stores a change. Returns at once; the writer reports failures other than a busy
    /// database itself.
    pub(crate) fn write(&mut self, write: Write) -> Result<(), StoreError> {
        self.revision += 1;
        match &write {
            Write::LyricOffset { track, offset_ms } => {
                self.offsets.insert(track.clone(), (*offset_ms, self.revision));
            }
            Write::Setting { key, value } => {
                self.settings.insert(key.clone(), (value.clone(), self.revision));
            }
            Write::OutputDelayCorrection { device, correction_ms } => {
                self.corrections.insert(device.clone(), *correction_ms);
            }
            Write::MoveKeys(moves) => {
                for (old, new) in &moves.tracks {
                    if let Some(source) = self.settings.remove(&lyrics_source_setting(&old.to_string())) {
                        self.settings.entry(lyrics_source_setting(&new.to_string())).or_insert(source);
                    }
                    if let Some(offset) = self.offsets.remove(&old.to_string()) {
                        self.offsets.entry(new.to_string()).or_insert(offset);
                    }
                }
            }
            Write::Play(_)
            | Write::PendingPlay { .. }
            | Write::SyncedPlay { .. }
            | Write::Session { .. }
            | Write::SearchPick(_)
            | Write::ReclaimKeys(_)
            | Write::RememberRecordings(_)
            | Write::Merge { .. } => {}
        }
        match &mut self.backend {
            Backend::Memory(store) => apply(store, &write).map(|_| ()),
            Backend::File { writer, .. } => {
                // The writer only ends after a shutdown.
                let _ = writer.sender.send(Message::Write(write));
                Ok(())
            }
        }
    }

    pub(crate) fn merge_from(&self, path: PathBuf, input: Sender<Input>, reply: Option<MergeReply>) {
        let revision = self.revision;
        if let Backend::File { writer, .. } = &self.backend {
            let write = Write::Merge { path, input: input.clone(), reply: reply.clone(), revision };
            if writer.sender.send(Message::Write(write)).is_ok() {
                return;
            }
        }
        let _ = input.send(Input::DataMerged { report: Err(StoreError::NoWritableStore), reply, revision });
    }

    /// Old staged values are on disk before the merge. Keep any edits made meanwhile.
    pub(crate) fn take_merged_data(&mut self, revision: u64) {
        self.offsets.retain(|_, (_, at)| *at > revision);
        self.settings.retain(|_, (_, at)| *at > revision);
    }

    /// Writes what is left and stops the writer, waiting at most `patience`.
    pub(crate) fn shutdown(&mut self, patience: Duration) {
        if let Backend::File { writer, .. } = &mut self.backend {
            let _ = writer.sender.send(Message::Shutdown(Instant::now() + patience));
            if let Some(thread) = writer.thread.take() {
                let _ = thread.join();
            }
        }
    }
}

impl Drop for UserData {
    fn drop(&mut self) {
        self.shutdown(Duration::from_secs(2));
    }
}

fn apply(store: &mut UserStore, write: &Write) -> Result<Option<MergeReport>, StoreError> {
    match write {
        Write::Play(play) => store.record_play(play),
        Write::PendingPlay { play, folders, input } => {
            if let Some(folder) = store.setting(HISTORY_ROOT)?
                && folders.iter().any(|path| path == Path::new(&folder))
            {
                store.record_synced_play(play, &folder)?;
                let _ = input.send(Input::PendingPlaySaved(folder));
                Ok(())
            } else {
                store.record_play(play)
            }
        }
        Write::SyncedPlay { play, root, wake } => {
            store.record_synced_play(play, root)?;
            // A wake already queued covers every play committed before the next scan.
            let _ = wake.try_send(());
            Ok(())
        }
        Write::LyricOffset { track, offset_ms } => store.set_lyric_offset(track, *offset_ms),
        Write::Session { library, queue, cursor, position } => store.save_playback(library, queue, *cursor, *position),
        Write::Setting { key, value } => store.set_setting(key, value),
        Write::SearchPick(pick) => store.save_search_pick(pick),
        Write::OutputDelayCorrection { device, correction_ms } => {
            store.set_output_delay_correction(device, *correction_ms)
        }
        Write::MoveKeys(moves) => store.move_keys(moves),
        Write::ReclaimKeys(catalog) => store.reclaim_keys(catalog),
        Write::RememberRecordings(catalog) => store.remember_recordings(catalog),
        Write::Merge { path, .. } => return store.merge_from(path).map(Some),
    }
    .map(|()| None)
}

impl Writer {
    fn start(path: &Path, publish: &Publish) -> Result<Writer, StoreError> {
        let (sender, receiver) = mpsc::channel();
        let owned = path.to_path_buf();
        let publish = publish.clone();
        let thread = thread::Builder::new()
            .name("ha-userdata".into())
            .spawn(move || write_loop(&owned, &receiver, &publish))
            .map_err(|source| StoreError::Writer { path: path.to_path_buf(), source })?;
        Ok(Writer { sender, thread: Some(thread) })
    }
}

/// What the writer has still to write: in order, with the newest session per library and the
/// newest value of each setting kept.
#[derive(Default)]
struct Backlog(VecDeque<Write>);

impl Backlog {
    fn push(&mut self, write: Write) {
        // A merge must see all writes that preceded it, including any queued here.
        if self.0.iter().any(|write| matches!(write, Write::Merge { .. })) {
            self.0.push_back(write);
            return;
        }
        match &write {
            Write::Session { library, .. } => {
                self.0.retain(|queued| !matches!(queued, Write::Session { library: old, .. } if old == library));
            }
            Write::Setting { key, .. } => {
                self.0.retain(|queued| !matches!(queued, Write::Setting { key: queued_key, .. } if queued_key == key));
            }
            Write::SearchPick(pick) => self.0.retain(|queued| {
                !matches!(queued, Write::SearchPick(old) if old.query == pick.query && old.target == pick.target)
            }),
            Write::ReclaimKeys(_) => self.0.retain(|queued| !matches!(queued, Write::ReclaimKeys(_))),
            Write::OutputDelayCorrection { device, .. } => self.0.retain(|queued| {
                !matches!(queued, Write::OutputDelayCorrection { device: old, .. } if old == device)
            }),
            Write::Play(_) | Write::PendingPlay { .. } | Write::SyncedPlay { .. } | Write::LyricOffset { .. } | Write::MoveKeys(_) | Write::RememberRecordings(_) | Write::Merge { .. } => {}
        }
        self.0.push_back(write);
    }
}

fn write_loop(path: &Path, messages: &Receiver<Message>, publish: &Publish) {
    let error = |text: String| publish(Update::Event(PlayerEvent::Error(text)));
    let mut store: Option<UserStore> = None;
    let mut backlog = Backlog::default();
    let mut deadline: Option<Instant> = None;
    let mut pause = Duration::from_millis(20);
    loop {
        // Take in what arrived; wait for more only when there is nothing to do.
        let next = if backlog.0.is_empty() && deadline.is_none() {
            messages.recv().map_err(|_| RecvTimeoutError::Disconnected)
        } else {
            messages.try_recv().map_err(|error| match error {
                mpsc::TryRecvError::Empty => RecvTimeoutError::Timeout,
                mpsc::TryRecvError::Disconnected => RecvTimeoutError::Disconnected,
            })
        };
        match next {
            Ok(Message::Write(write)) => {
                if history_setting(&write)
                    && let Err(failure) = fs::create_dir(history_guard(path))
                    && failure.kind() != std::io::ErrorKind::AlreadyExists
                {
                    error(format!(
                        "History sync may resume after restart. Before playing, type :history-sync in the main window and choose Pause sync if needed ({failure})"
                    ));
                }
                backlog.push(write);
                continue;
            }
            Ok(Message::Shutdown(at)) => {
                deadline = Some(at);
                continue;
            }
            Err(RecvTimeoutError::Disconnected) if deadline.is_none() => {
                deadline = Some(Instant::now() + Duration::from_secs(2));
            }
            Err(_) => {}
        }
        if backlog.0.is_empty() {
            if deadline.is_some() {
                return;
            }
            continue;
        }
        if deadline.is_some_and(|at| Instant::now() >= at) {
            error(format!("{} changes to the user data could not be written before quitting", backlog.0.len()));
            return;
        }
        let Some(opened) = store.as_mut() else {
            // A short wait per try keeps the shutdown deadline; the loop does the waiting.
            match UserStore::open_with_patience(path, Duration::from_millis(250)) {
                Ok(opened) => store = Some(opened),
                Err(failure) if failure.is_busy() => {
                    thread::sleep(pause);
                    pause = (pause * 2).min(MAX_RETRY_PAUSE);
                }
                Err(failure) => {
                    error(format!("the user data cannot be written: {failure}; {} changes are lost", backlog.0.len()));
                    for write in backlog.0.drain(..) {
                        if let Write::Merge { input, reply, revision, .. } = write {
                            let _ = input.send(Input::DataMerged {
                                report: Err(StoreError::NoWritableStore),
                                reply,
                                revision,
                            });
                        }
                    }
                }
            }
            continue;
        };
        let write = backlog.0.front().expect("not empty");
        match apply(opened, write) {
            Ok(report) => {
                if history_setting(write)
                    && !backlog.0.iter().skip(1).any(history_setting)
                    && let Err(failure) = fs::remove_dir(history_guard(path))
                    && failure.kind() != std::io::ErrorKind::NotFound
                {
                    error(format!(
                        "History sync may stay off after restart. Type :history-sync in the main window and choose Enable sync to resume ({failure})"
                    ));
                }
                if let Some(Write::Merge { input, reply, revision, .. }) = backlog.0.pop_front() {
                    let _ =
                        input.send(Input::DataMerged { report: Ok(report.expect("merge report")), reply, revision });
                }
                pause = Duration::from_millis(20);
            }
            // Kept at the front and tried again: a lock never costs data.
            Err(failure) if failure.is_busy() => {
                thread::sleep(pause);
                pause = (pause * 2).min(MAX_RETRY_PAUSE);
            }
            Err(failure) => {
                if let Some(write) = backlog.0.pop_front() {
                    if let Write::Merge { input, reply, revision, .. } = write {
                        let _ = input.send(Input::DataMerged { report: Err(failure), reply, revision });
                    } else {
                        error(format!("{} was not saved: {failure}", describe(&write)));
                    }
                }
            }
        }
    }
}

fn describe(write: &Write) -> &'static str {
    match write {
        Write::Play(_) | Write::PendingPlay { .. } | Write::SyncedPlay { .. } => "a play",
        Write::LyricOffset { .. } => "the lyric offset",
        Write::Session { .. } => "the session",
        Write::Setting { .. } => "a setting",
        Write::SearchPick(_) => "a pick from the search results",
        Write::OutputDelayCorrection { .. } => "the output delay correction",
        Write::MoveKeys(_) => "the move of retagged tracks' data to their new keys",
        Write::ReclaimKeys(_) => "the removal of old track and album names",
        Write::RememberRecordings(_) => "the saved FLAC recordings",
        Write::Merge { .. } => "the user data merge",
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};
    use std::time::SystemTime;

    use super::*;

    fn errors() -> (Publish, Arc<Mutex<Vec<String>>>) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let sink = seen.clone();
        let publish: Publish = Arc::new(move |update| {
            if let Update::Event(PlayerEvent::Error(text)) = update {
                sink.lock().expect("lock").push(text);
            }
        });
        (publish, seen)
    }

    fn play(track: &str) -> Play {
        Play {
            track_key: track.into(),
            album_key: "a".into(),
            started_at: SystemTime::UNIX_EPOCH + Duration::from_secs(1_000),
            heard: Duration::from_secs(60),
        }
    }

    #[test]
    fn writes_wait_for_another_writer_instead_of_being_lost() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("user-data.sqlite");
        drop(UserStore::open(&path).expect("created"));
        let other = rusqlite::Connection::open(&path).expect("another program");
        other
            .execute_batch("BEGIN IMMEDIATE; INSERT INTO lyric_offsets(track_key, offset_ms) VALUES ('x', 1);")
            .expect("holds the lock");

        let (publish, errors) = errors();
        let started = Instant::now();
        let mut data = UserData::open(&path, &publish).expect("opens while the other one writes");
        assert!(started.elapsed() < Duration::from_secs(1), "opening does not wait for the writer");
        data.write(Write::Play(play("t1"))).expect("queued");
        data.write(Write::LyricOffset { track: "t1".into(), offset_ms: 300 }).expect("queued");
        data.write(Write::Setting { key: "volume".into(), value: "40".into() }).expect("queued");
        // Reads see what this run wrote at once.
        assert_eq!(data.lyric_offset("t1"), 300);
        assert_eq!(data.setting("volume").as_deref(), Some("40"));

        std::thread::sleep(Duration::from_millis(600));
        other.execute_batch("COMMIT").expect("released");
        data.shutdown(Duration::from_secs(10));
        assert!(errors.lock().expect("lock").is_empty(), "{:?}", errors.lock());

        let store = UserStore::open(&path).expect("reopens");
        assert_eq!(store.track_play_count("t1").expect("count"), 1);
        assert_eq!(store.lyric_offset("t1").expect("offset"), 300);
        assert_eq!(store.setting("volume").expect("setting").as_deref(), Some("40"));
    }

    #[test]
    fn an_unusable_file_keeps_the_data_in_memory_and_untouched() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("user-data.sqlite");
        std::fs::write(&path, b"not a database, and it must stay so".repeat(50)).expect("written");
        let (publish, errors) = errors();
        let mut data = UserData::open(&path, &publish).expect("in memory");
        assert!(!data.protected_flag("network", true, false));
        assert!(data.protected_flag("muted", false, true));
        data.write(Write::Setting { key: "network".into(), value: "true".into() }).unwrap();
        assert!(data.protected_flag("network", false, false));
        data.write(Write::Play(play("t1"))).expect("written");
        assert_eq!(data.track_play_counts().get("t1"), Some(&1));
        assert_eq!(errors.lock().expect("lock").len(), 1);
        assert!(std::fs::read(&path).expect("read").starts_with(b"not a database"));
    }

    #[test]
    fn pending_plays_do_not_inherit_a_later_opt_in_or_follow_a_removed_folder() {
        let temp = tempfile::tempdir().unwrap();
        let mut store = UserStore::open(":memory:").unwrap();
        let root = temp.path().to_str().unwrap();
        let (input, saved) = mpsc::channel();
        let pending = |folders| Write::PendingPlay { play: play("local"), folders, input: input.clone() };
        let mut backlog = Backlog::default();
        backlog.push(pending(vec![temp.path().to_path_buf()]));
        backlog.push(Write::Setting { key: HISTORY_ROOT.into(), value: root.into() });
        backlog.push(pending(vec![]));
        for write in backlog.0 {
            apply(&mut store, &write).unwrap();
        }
        assert_eq!(store.track_play_count("local").unwrap(), 2);
        assert!(store.pending_plays(root, 1).unwrap().is_empty());
        assert!(saved.try_recv().is_err());
    }

    #[test]
    fn the_backlog_keeps_only_the_newest_session_and_setting() {
        let mut backlog = Backlog::default();
        let mut pending = crate::queue::Queue::new();
        pending.insert_track(
            crate::queue::Track { remote: None, key: "t1".into(), album_key: "a1".into(), path: "t1.opus".into() },
            crate::queue::Placement::End,
        );
        let queue = Arc::new(pending.snapshot());
        let session = |library: &str, position| Write::Session {
            library: library.to_owned(),
            queue: queue.clone(),
            cursor: Cursor::Gap(0),
            position,
        };
        backlog.push(session("", Duration::ZERO));
        backlog.push(session("example.music", Duration::from_secs(3)));
        backlog.push(Write::Play(play("t1")));
        backlog.push(Write::Setting { key: "volume".into(), value: "1".into() });
        backlog.push(session("", Duration::from_secs(2)));
        backlog.push(Write::Setting { key: "volume".into(), value: "2".into() });
        backlog.push(Write::Play(play("t1")));
        let kinds: Vec<&str> = backlog.0.iter().map(describe).collect();
        assert_eq!(kinds, ["the session", "a play", "the session", "a setting", "a play"]);
        let mut store = UserStore::open(":memory:").unwrap();
        apply(&mut store, &backlog.0[0]).unwrap();
        apply(&mut store, &backlog.0[2]).unwrap();
        let other = store.load_session_for(Some("example.music")).unwrap().unwrap().session;
        assert_eq!(other.position, Duration::from_secs(3));
        let saved = store.load_session().unwrap().unwrap();
        assert_eq!(saved.queue, *queue);
        assert_eq!(saved.position, Duration::from_secs(2));
    }
}
