//! Listening history exchange. A local play and its immutable export share a transaction.

use std::collections::HashSet;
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
    pub fn start(root: String, path: PathBuf, update: impl Fn(Report) + Send + 'static) -> io::Result<Self> {
        let (wake, requests) = mpsc::sync_channel(1);
        let cancelled = Arc::new(AtomicBool::new(false));
        let worker = Self { root: root.clone(), wake, cancelled: cancelled.clone() };
        thread::Builder::new().name("ha-history".into()).spawn(move || {
            let cancelled = || cancelled.load(Ordering::Acquire);
            let mut seen = HashSet::new();
            while !cancelled() {
                let mut imported = 0;
                let result = exchange(&path, &root, &mut seen, cancelled, &mut imported);
                let (status, wait, problem) = match result {
                    Ok(true) => ("Syncing…", Duration::from_millis(250), None),
                    Ok(false) => ("On", SCAN_INTERVAL, None),
                    Err(error) => {
                        let missing = matches!(error.kind(), io::ErrorKind::NotFound | io::ErrorKind::NotConnected);
                        let status = if missing { "Waiting for folder" } else { "Needs attention" };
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

/// Work in batches. A malformed record or a read-only folder need not block valid imports.
fn exchange(
    path: &Path,
    root: &str,
    seen: &mut HashSet<String>,
    cancelled: impl Fn() -> bool,
    imported: &mut usize,
) -> io::Result<bool> {
    let store = UserStore::open_with_patience(path, Duration::from_millis(250)).map_err(io::Error::other)?;
    let folder = Path::new(root);
    if cancelled() {
        return Ok(false);
    }
    let mut problem = journal::prepare(folder).err();
    let mut more = false;
    if problem.is_none() {
        let pending = store.pending_plays(root, journal::BATCH).map_err(io::Error::other)?;
        more = pending.len() == journal::BATCH;
        for event in pending {
            if cancelled() {
                return Ok(false);
            }
            match journal::publish(folder, &event) {
                Ok(()) => store.mark_published(&event.id).map_err(io::Error::other)?,
                Err(error) => {
                    problem.get_or_insert(error);
                }
            }
        }
    }
    let mut read = 0;
    let result = journal::read(folder, seen, cancelled, |event| {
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
