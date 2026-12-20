use std::{
    collections::BTreeMap,
    sync::Mutex,
    time::{Duration, Instant},
};

#[derive(Default)]
struct State {
    revision: u64,
    cooldown: Option<(Instant, Duration)>,
    reads: std::collections::VecDeque<(String, Instant, serde_json::Value)>,
}

static ACCOUNTS: Mutex<BTreeMap<String, State>> = Mutex::new(BTreeMap::new());

pub fn revision(key: &str) -> u64 {
    ACCOUNTS.lock().expect("account limits").get(key).map_or(0, |s| s.revision)
}

pub(super) fn changed(key: &str) {
    let mut accounts = ACCOUNTS.lock().expect("account limits");
    let state = accounts.entry(key.into()).or_default();
    state.revision += 1;
    state.reads.clear();
}

pub(super) fn lookup(key: &str, path: &str) -> Option<serde_json::Value> {
    let accounts = ACCOUNTS.lock().expect("account limits");
    let state = accounts.get(key)?;
    state
        .reads
        .iter()
        .rev()
        .find(|(p, t, _)| p == path && t.elapsed() < Duration::from_secs(60))
        .map(|(_, _, reply)| reply.clone())
}

pub(super) fn remember(key: &str, revision: u64, path: &str, reply: &serde_json::Value) {
    let mut accounts = ACCOUNTS.lock().expect("account limits");
    let state = accounts.entry(key.into()).or_default();
    if state.revision != revision {
        return;
    }
    state.reads.retain(|(p, t, _)| p != path && t.elapsed() < Duration::from_secs(60));
    if state.reads.len() >= 12 {
        state.reads.pop_front();
    }
    state.reads.push_back((path.to_owned(), Instant::now(), reply.clone()));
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
    fn account_changes_discard_late_reads_and_cached_membership() {
        let reply = serde_json::json!({"status":200,"text":"songs"});
        remember("music-test", 0, "/songs", &reply);
        assert_eq!(lookup("music-test", "/songs"), Some(reply.clone()));
        assert_eq!(lookup("other-test", "/songs"), None);
        changed("music-test");
        remember("music-test", 0, "/songs", &reply);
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
