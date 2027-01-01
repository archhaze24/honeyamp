//! A failed automatic lookup must not replace an older answer or become a cached miss.
//! Keep only its time and stable key in the corresponding service's cache directory.

use std::collections::HashMap;
use std::path::PathBuf;

use honeyamp_library::StableKey;

use super::CacheSetup;
use crate::net::{HttpError, unix_now, write_atomically};

const DAY: u64 = 24 * 60 * 60;
const MAX_FAILURES: usize = 4096;

#[derive(Default)]
pub(in crate::player) struct Failures {
    path: Option<PathBuf>,
    recent: HashMap<StableKey, u64>,
}

impl Failures {
    pub(super) fn for_build(setup: &CacheSetup, folder: &str, now: u64) -> Self {
        if setup.automatic.is_none() {
            return Self::default();
        }
        Self::load(setup.cache_dir.join(folder).join("automatic-retries-v1"), now)
    }

    pub(in crate::player) fn load(path: PathBuf, now: u64) -> Self {
        let recent = std::fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Vec<(StableKey, u64)>>(&bytes).ok())
            .unwrap_or_default()
            .into_iter()
            .filter(|&(_, time)| time <= now && now - time < DAY)
            .take(MAX_FAILURES)
            .collect();
        Self { path: Some(path), recent }
    }

    pub(in crate::player) fn ready(&self, key: StableKey) -> bool {
        !self.recent.contains_key(&key)
    }

    pub(in crate::player) fn record(&mut self, key: StableKey, error: &HttpError) {
        if matches!(error, HttpError::Transport(_)) {
            self.defer(key, unix_now());
        }
    }

    fn defer(&mut self, key: StableKey, now: u64) {
        let Some(path) = &self.path else { return };
        self.recent.retain(|_, time| *time <= now && now - *time < DAY);
        if self.recent.len() >= MAX_FAILURES
            && let Some((&oldest, _)) = self.recent.iter().min_by_key(|(_, time)| **time)
        {
            self.recent.remove(&oldest);
        }
        self.recent.insert(key, now);
        // Save before the worker backs off. Closing the player can interrupt a long build.
        if let Ok(bytes) = serde_json::to_vec(&self.recent.iter().collect::<Vec<_>>()) {
            let _ = write_atomically(path, &bytes);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_recent_failures_delay_automatic_work() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test");
        let a = StableKey::Hash([1; 16]);
        let b = StableKey::Hash([2; 16]);
        let mut retries = Failures::load(path.clone(), DAY);
        retries.record(a, &HttpError::Offline);
        assert!(!path.exists());
        retries.defer(a, DAY);
        retries.defer(b, DAY + 1);
        assert!(!Failures::load(path.clone(), 2 * DAY - 1).ready(a));
        let next = Failures::load(path.clone(), 2 * DAY);
        assert!(next.ready(a));
        assert!(!next.ready(b));
        assert!(Failures::load(path.clone(), 1).ready(a));
        std::fs::write(&path, b"incomplete").unwrap();
        assert!(Failures::load(path, DAY + 2).ready(a));
    }
}
