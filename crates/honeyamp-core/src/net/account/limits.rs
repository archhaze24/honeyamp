mod pages;

use crate::net::unix_now;
use pages::Pages;
use std::{
    collections::BTreeMap,
    sync::{Arc, Condvar, Mutex},
    time::{Duration, Instant},
};

#[derive(Default)]
struct State {
    reader: Option<ureq::Agent>,
    revision: u64,
    cooldown: Option<(Instant, Duration)>,
    reads: std::collections::VecDeque<(String, u64, serde_json::Value)>,
    pages: Option<Arc<Mutex<Pages>>>,
    busy: bool,
    last_start: Option<Instant>,
}

static ACCOUNTS: Mutex<BTreeMap<String, State>> = Mutex::new(BTreeMap::new());
static READY: Condvar = Condvar::new();

fn pages(key: &str) -> Option<Arc<Mutex<Pages>>> {
    let mut accounts = ACCOUNTS.lock().expect("account limits");
    let state = accounts.entry(key.into()).or_default();
    if state.pages.is_none() {
        state.pages = Pages::open(key).map(|p| Arc::new(Mutex::new(p)));
    }
    state.pages.clone()
}

pub(super) struct Permit<'a>(&'a str);

impl Drop for Permit<'_> {
    fn drop(&mut self) {
        ACCOUNTS.lock().expect("account limits").get_mut(self.0).unwrap().busy = false;
        READY.notify_all();
    }
}

// Only cacheable metadata waits here. Playback and mutations keep access to
// the credential lock while a reader waits for a slot or checks the disk.
pub(super) fn admit<'a>(
    key: &'a str,
    path: &str,
    cache_read: bool,
    cache_disk: bool,
    background: bool,
    allowed: &dyn Fn() -> bool,
) -> super::Result<Option<Permit<'a>>> {
    if !cache_read {
        return Ok(None);
    }
    let permit = loop {
        if !allowed() {
            return Err(super::DENIED.into());
        }
        let mut accounts = ACCOUNTS.lock().expect("account limits");
        let state = accounts.entry(key.into()).or_default();
        if !state.busy {
            state.busy = true;
            break Permit(key);
        }
        if background {
            return Err(super::DENIED.into());
        }
        drop(READY.wait_timeout(accounts, Duration::from_millis(50)).expect("account limits"));
    };
    if lookup(key, path).is_some() {
        return Ok(Some(permit));
    }
    if cache_disk && let Some(pages) = pages(key) {
        let mut pages = pages.lock().expect("account pages");
        let rev = revision(key);
        if let Some((reply, expires)) = pages.get(path, unix_now()) {
            cache(key, rev, path, &reply, expires);
            return Ok(Some(permit));
        }
    }
    let interval = Duration::from_millis(if background { 400 } else { 100 });
    while remaining(key).is_none() {
        if !allowed() {
            return Err(super::DENIED.into());
        }
        let wait = {
            let mut accounts = ACCOUNTS.lock().expect("account limits");
            let state = accounts.get_mut(key).unwrap();
            let wait = state.last_start.map_or(Duration::ZERO, |t| interval.saturating_sub(t.elapsed()));
            if wait.is_zero() {
                state.last_start = Some(Instant::now());
                break;
            }
            wait
        };
        if background {
            return Err(super::DENIED.into());
        }
        std::thread::sleep(wait.min(Duration::from_millis(20)));
    }
    Ok(Some(permit))
}

pub fn revision(key: &str) -> u64 {
    ACCOUNTS.lock().expect("account limits").get(key).map_or(0, |s| s.revision)
}

pub fn invalidate_reads(key: &str) {
    changed(key);
}

// Keep TLS connections local to the grant. Credentials and deadlines belong to
// each request, never to the pool.
pub(super) fn reader(key: &str) -> ureq::Agent {
    let mut accounts = ACCOUNTS.lock().expect("account limits");
    let state = accounts.entry(key.into()).or_default();
    state.reader.get_or_insert_with(|| super::plugin_http::agent(crate::net::REQUEST_TIMEOUT)).clone()
}

pub(super) fn changed(key: &str) {
    let pages = pages(key);
    let mut disk = pages.as_ref().map(|p| p.lock().expect("account pages"));
    let mut accounts = ACCOUNTS.lock().expect("account limits");
    let state = accounts.entry(key.into()).or_default();
    state.revision += 1;
    state.reader = None;
    state.reads.clear();
    drop(accounts);
    if let Some(pages) = disk.as_mut() {
        pages.invalidate();
    }
}

pub(super) fn lookup(key: &str, path: &str) -> Option<serde_json::Value> {
    let accounts = ACCOUNTS.lock().expect("account limits");
    let state = accounts.get(key)?;
    state
        .reads
        .iter()
        .rev()
        .find(|(p, expires, _)| p == path && unix_now() < *expires)
        .map(|(_, _, reply)| reply.clone())
}

pub(super) fn remember(key: &str, rev: u64, path: &str, reply: &serde_json::Value, cache_disk: bool) {
    let now = unix_now();
    cache(key, rev, path, reply, now + 60);
    if cache_disk && let Some(pages) = pages(key) {
        let mut pages = pages.lock().expect("account pages");
        if revision(key) == rev {
            pages.put(path, reply, now);
        }
    }
}

fn cache(key: &str, revision: u64, path: &str, reply: &serde_json::Value, expires: u64) {
    let mut accounts = ACCOUNTS.lock().expect("account limits");
    let state = accounts.entry(key.into()).or_default();
    if state.revision != revision {
        return;
    }
    let now = unix_now();
    state.reads.retain(|(p, until, _)| p != path && now < *until);
    if state.reads.len() >= 12 {
        state.reads.pop_front();
    }
    state.reads.push_back((path.to_owned(), expires, reply.clone()));
}

pub(super) fn defer(key: &str, delay: Duration) {
    let mut accounts = ACCOUNTS.lock().expect("account limits");
    let state = accounts.entry(key.into()).or_default();
    if state.cooldown.is_none_or(|(start, old)| old.saturating_sub(start.elapsed()) < delay) {
        state.cooldown = Some((Instant::now(), delay));
    }
}

pub(super) fn remaining(key: &str) -> Option<u64> {
    let (start, delay) = ACCOUNTS.lock().expect("account limits").get(key)?.cooldown?;
    let left = delay.saturating_sub(start.elapsed());
    (!left.is_zero()).then(|| left.as_secs() + u64::from(left.subsec_nanos() != 0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn foreground_reuses_inflight_reply_and_playback_bypasses_the_queue() {
        let key = "inflight";
        let path = "/my/songs";
        let first = admit(key, path, true, false, true, &|| true).unwrap();
        assert!(admit(key, "/tracks", true, false, true, &|| true).is_err());
        assert!(admit(key, "/stream", false, false, false, &|| true).unwrap().is_none());
        let reply = serde_json::json!({"status":200,"text":"songs"});
        std::thread::scope(|scope| {
            let (started, ready) = std::sync::mpsc::channel();
            let next = scope.spawn(move || {
                let _permit = admit(key, path, true, false, false, &|| started.send(()).is_ok()).unwrap();
                lookup(key, path)
            });
            ready.recv_timeout(Duration::from_secs(2)).unwrap();
            remember(key, 0, path, &reply, false);
            drop(first);
            assert_eq!(next.join().unwrap(), Some(reply));
        });
        invalidate_reads(key);
        assert_eq!(lookup(key, path), None);
    }

    #[test]
    fn speculative_reads_yield_between_misses_but_can_use_cached_pages() {
        let key = "spacing";
        let path = "/albums";
        drop(admit(key, path, true, false, false, &|| true).unwrap());
        assert!(admit(key, path, true, false, true, &|| true).is_err());
        remember(key, 0, path, &serde_json::json!({"status":200,"text":"albums"}), false);
        assert!(admit(key, path, true, false, true, &|| true).is_ok());
        defer(key, Duration::from_secs(30));
        assert!(admit(key, "/tracks", true, false, false, &|| true).is_ok());
        assert_eq!(remaining(key), Some(30));
    }

    #[test]
    fn account_changes_discard_late_reads_and_cached_membership() {
        let reply = serde_json::json!({"status":200,"text":"songs"});
        remember("music-test", 0, "/songs", &reply, false);
        assert_eq!(lookup("music-test", "/songs"), Some(reply.clone()));
        assert_eq!(lookup("other-test", "/songs"), None);
        changed("music-test");
        remember("music-test", 0, "/songs", &reply, false);
        assert_eq!(lookup("music-test", "/songs"), None);
    }

    #[test]
    fn concurrent_limits_only_extend_the_same_accounts_wait() {
        defer("one", Duration::from_secs(60));
        defer("one", Duration::from_secs(1));
        changed("one");
        assert_eq!(remaining("one"), Some(60));
        assert_eq!(revision("one"), 1);
        defer("two", Duration::ZERO);
        assert_eq!(remaining("two"), None);
        assert_eq!(revision("two"), 0);
    }
}
