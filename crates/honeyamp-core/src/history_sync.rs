//! Listening history exchange. A local play and its immutable export share a transaction.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, SyncSender};
use std::thread;
use std::time::Duration;

use crate::store::UserStore;

mod journal;

const SCAN_INTERVAL: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Event {
    pub id: String,
    pub track_key: String,
    pub album_key: String,
    pub started_at_ms: i64,
    pub heard_ms: i64,
}

pub(crate) struct Report {
    pub status: &'static str,
    pub imported: usize,
    pub problem: Option<String>,
}

/// One confirmed folder per worker. Replacing the worker cancels its next operation.
/// Never join it on the player thread, since a disconnected share can stall a file call.
pub(crate) struct Worker {
    pub root: String,
    pub wake: SyncSender<()>,
    cancelled: Arc<AtomicBool>,
}

impl Worker {
    pub fn start(
        root: String,
        path: PathBuf,
        mut allow_empty: bool,
        update: impl Fn(Report) + Send + 'static,
    ) -> io::Result<Self> {
        let (wake, requests) = mpsc::sync_channel(1);
        let cancelled = Arc::new(AtomicBool::new(false));
        let worker = Self { root: root.clone(), wake, cancelled: cancelled.clone() };
        thread::Builder::new().name("ha-history".into()).spawn(move || {
            let cancelled = || cancelled.load(Ordering::Acquire);
            let mut seen = Progress::default();
            while !cancelled() {
                let mut imported = 0;
                let result = exchange(&path, &root, &mut allow_empty, &mut seen, cancelled, &mut imported);
                let (status, wait, problem) = match result {
                    Ok(true) => ("card-syncing", Duration::from_millis(250), None),
                    Ok(false) => ("card-enabled", SCAN_INTERVAL, None),
                    Err(error) => {
                        let missing = matches!(error.kind(), io::ErrorKind::NotFound | io::ErrorKind::NotConnected);
                        let status = if missing { "card-waiting" } else { "card-attention" };
                        (status, SCAN_INTERVAL, Some(error.to_string()))
                    }
                };
                update(Report { status, imported, problem });
                if cancelled() || matches!(requests.recv_timeout(wait), Err(RecvTimeoutError::Disconnected)) {
                    break;
                }
            }
        })?;
        Ok(worker)
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
        let _ = self.wake.try_send(());
    }
}

/// An explicitly chosen new root can be empty. A root that used to hold
/// music might instead be the bare mount point of a disconnected drive.
pub(crate) fn can_initialize_empty(library: &honeyamp_library::Library, root: &Path) -> bool {
    !library
        .albums
        .iter()
        .map(|album| album.root)
        .chain(library.unreadable.iter().map(|file| file.root))
        .any(|index| library.roots.get(index as usize).is_some_and(|path| path == root))
}

/// Work in batches. A malformed record or a read-only folder need not block valid imports.
#[derive(Default)]
struct Progress {
    incoming: journal::Scan,
    /// Last attempted local row, including errors. Failed rows remain durable
    /// and are retried from the beginning after reaching the end of the list.
    after: i64,
}

fn exchange(
    path: &Path,
    root: &str,
    allow_empty: &mut bool,
    seen: &mut Progress,
    cancelled: impl Fn() -> bool,
    imported: &mut usize,
) -> io::Result<bool> {
    let store = UserStore::open_with_patience(path, Duration::from_millis(250)).map_err(io::Error::other)?;
    let folder = Path::new(root);
    if cancelled() {
        return Ok(false);
    }
    let mut problem = journal::prepare(folder, *allow_empty).err();
    let mut more = false;
    if problem.is_none() {
        *allow_empty = false;
        let pending = store.pending_after(root, seen.after, journal::BATCH).map_err(io::Error::other)?;
        more = pending.len() == journal::BATCH;
        let retry = seen.after != 0;
        for (row, event) in pending {
            if cancelled() {
                return Ok(false);
            }
            seen.after = row;
            match journal::publish(folder, &event) {
                Ok(()) => store.mark_published(&event.id).map_err(io::Error::other)?,
                Err(error) => {
                    problem.get_or_insert(error);
                }
            }
        }
        if !more {
            seen.after = 0;
            // Recheck earlier failures before reporting an empty outbox.
            more = retry && problem.is_none();
        }
    }
    let mut read = 0;
    let result = journal::read(folder, &mut seen.incoming, cancelled, |event| {
        read += 1;
        if store.import_play(event).map_err(io::Error::other)? {
            *imported += 1;
        }
        Ok(())
    });
    if let Some(error) = problem {
        return Err(error);
    }
    result?;
    Ok(more || read == journal::BATCH)
}

#[cfg(test)]
mod tests {
    use std::{fs, time::UNIX_EPOCH};

    use super::*;
    use crate::history::Play;

    #[test]
    fn blocked_exports_do_not_starve_newer_plays() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("data.sqlite");
        let store = UserStore::open(&path).unwrap();
        let folder = temp.path().join("music");
        fs::create_dir(&folder).unwrap();
        let root = folder.to_str().unwrap();
        let play = Play {
            track_key: "h:12345678901234567890123456789012".into(),
            album_key: "mb:0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0".into(),
            started_at: UNIX_EPOCH + Duration::from_secs(123),
            heard: Duration::from_secs(35),
        };
        for _ in 0..journal::BATCH {
            store.record_synced_play(&Play { heard: Duration::ZERO, ..play.clone() }, root).unwrap();
        }
        store.record_synced_play(&play, root).unwrap();
        let mut seen = Progress::default();
        let mut allow_empty = true;
        for _ in 0..2 {
            let _ = exchange(&path, root, &mut allow_empty, &mut seen, || false, &mut 0);
        }
        let pending = store.pending_plays(root, journal::BATCH + 1).unwrap();
        assert_eq!(pending.len(), journal::BATCH);
        assert!(pending.iter().all(|event| event.heard_ms == 0));
    }

    #[test]
    fn a_writable_mount_point_never_consumes_pending_plays() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("data.sqlite");
        let store = UserStore::open(&path).unwrap();
        let folder = temp.path().join("music");
        let drive = temp.path().join("drive");
        let root = folder.to_str().unwrap();
        let sync =
            |allow_empty: &mut bool| exchange(&path, root, allow_empty, &mut Progress::default(), || false, &mut 0);

        fs::create_dir(&folder).unwrap();
        let mut allow_empty = true;
        sync(&mut allow_empty).unwrap();
        assert!(!allow_empty);
        fs::rename(&folder, &drive).unwrap();
        fs::create_dir(&folder).unwrap();
        let play = Play {
            track_key: "h:12345678901234567890123456789012".into(),
            album_key: "mb:0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0".into(),
            started_at: UNIX_EPOCH + Duration::from_secs(123),
            heard: Duration::from_secs(35),
        };
        store.record_synced_play(&play, root).unwrap();
        let pending = store.pending_plays(root, 1).unwrap();
        assert_eq!(sync(&mut allow_empty).unwrap_err().kind(), io::ErrorKind::NotFound);
        assert!(journal::publish(&folder, &pending[0]).is_err());
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 0);
        assert_eq!(store.pending_plays(root, 1).unwrap(), pending);

        fs::write(folder.join("desktop.ini"), b"").unwrap();
        assert_eq!(sync(&mut allow_empty).unwrap_err().kind(), io::ErrorKind::NotFound);
        assert!(!folder.join(".honeyamp").exists());
        assert_eq!(store.pending_plays(root, 1).unwrap(), pending);

        fs::rename(&folder, temp.path().join("unmounted")).unwrap();
        fs::rename(&drive, &folder).unwrap();
        sync(&mut allow_empty).unwrap();
        assert!(store.pending_plays(root, 1).unwrap().is_empty());
        let id = &pending[0].id;
        assert!(folder.join(".honeyamp/history").join(&id[..2]).join(format!("{id}.json")).is_file());
    }
}
