use std::{
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};

const CAPACITY: usize = 160;
const LIFETIME: Duration = Duration::from_secs(90);

type Flight<T> = Arc<OnceLock<(Instant, Result<T, String>, bool)>>;

pub(crate) struct Cache<K, T>(Mutex<Vec<(K, Flight<T>)>>);

impl<K, T> Default for Cache<K, T> {
    fn default() -> Self {
        Self(Mutex::default())
    }
}

impl<K: Eq, T: Clone> Cache<K, T> {
    // Detach matching flights, including unfinished ones. An older reader may
    // finish, but its result cannot repopulate the cache after a write.
    pub(super) fn invalidate(&self, matches: impl Fn(&K) -> bool) {
        self.0.lock().expect("live pages").retain(|(key, _)| !matches(key));
    }

    // A scan must never reserve a slot or wait for an in-flight network request.
    pub(super) fn ready(&self, key: &K) -> Option<T> {
        let entries = self.0.lock().expect("live pages");
        let (_, flight) = entries.iter().find(|(k, _)| k == key)?;
        let (at, result, _) = flight.get()?;
        (at.elapsed() < LIFETIME).then(|| result.as_ref().ok().cloned()).flatten()
    }

    fn flight(&self, key: K, now: Instant) -> Flight<T> {
        let mut entries = self.0.lock().expect("live pages");
        entries.retain(|(_, flight)| {
            flight.get().is_none_or(|(at, result, _)| result.is_ok() && now.duration_since(*at) < LIFETIME)
        });
        if let Some((_, flight)) = entries.iter().find(|(k, _)| k == &key) {
            return flight.clone();
        }
        if entries.len() == CAPACITY {
            let Some(index) = entries.iter().position(|(_, flight)| flight.get().is_some()) else {
                return Arc::default();
            };
            entries.remove(index);
        }
        let flight = Flight::default();
        entries.push((key, flight.clone()));
        flight
    }

    pub(crate) fn load(&self, key: K, fetch: impl FnOnce() -> Result<T, String>) -> Result<T, String>
    where
        K: Clone,
    {
        let flight = self.flight(key.clone(), Instant::now());
        let mut fetch = Some(fetch);
        let (_, result, speculative) = flight.get_or_init(|| {
            let result = fetch.take().unwrap()();
            (Instant::now(), result, false)
        });
        // A prefetch can yield to playback or skip a token refresh. A user
        // opening that album still needs a normal foreground attempt.
        if *speculative && result.is_err() {
            return self.load(key, fetch.unwrap());
        }
        result.clone()
    }

    pub(crate) fn warm(&self, key: K, fetch: impl FnOnce() -> Result<T, String>) -> Result<(), String> {
        let flight = self.flight(key, Instant::now());
        let (_, result, _) = flight.get_or_init(|| {
            let result = fetch();
            (Instant::now(), result, true)
        });
        result.as_ref().map(|_| ()).map_err(Clone::clone)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joins_pending_reads_and_expires_from_completion() {
        let cache = Cache::default();
        let now = Instant::now();
        let first = cache.flight(1, now);
        assert_eq!(cache.ready(&1), None);
        assert!(Arc::ptr_eq(&first, &cache.flight(1, now + LIFETIME)));
        first.set((now, Ok(42), false)).unwrap();
        assert_eq!(cache.ready(&1), Some(42));
        assert_eq!(cache.load(1, || panic!()), Ok(42));
        assert!(!Arc::ptr_eq(&first, &cache.flight(1, now + LIFETIME)));
    }

    #[test]
    fn failures_are_retried_and_pages_are_bounded() {
        let cache = Cache::default();
        assert!(cache.load(0, || Err("failed".into())).is_err());
        for key in 0..=CAPACITY {
            assert_eq!(cache.load(key, || Ok(key)), Ok(key));
        }
        assert_eq!(cache.load(0, || Ok(77)), Ok(77));
    }

    #[test]
    fn foreground_reads_reuse_warmed_pages() {
        let cache = Cache::default();
        cache.warm("album", || Ok(42)).unwrap();
        assert_eq!(cache.load("album", || panic!()), Ok(42));
        assert!(cache.warm("other", || Err("busy".into())).is_err());
        assert_eq!(cache.load("other", || Ok(43)), Ok(43));
    }

    #[test]
    fn a_late_read_cannot_replace_the_page_after_an_item_action() {
        let cache = Cache::default();
        cache.load("other", || Ok(1)).unwrap();
        let old = cache.load("bookmark", || {
            cache.invalidate(|key| *key == "bookmark");
            assert_eq!(cache.load("bookmark", || Ok(3)), Ok(3));
            Ok(2)
        });
        assert_eq!(old, Ok(2));
        assert_eq!(cache.ready(&"bookmark"), Some(3));
        assert_eq!(cache.ready(&"other"), Some(1));
    }

    #[test]
    fn a_slow_album_does_not_block_other_keys() {
        let cache = Cache::default();
        let ready = std::sync::Barrier::new(2);
        let release = std::sync::Barrier::new(2);
        std::thread::scope(|threads| {
            let worker = threads.spawn(|| {
                cache.warm(("first", "album"), || {
                    ready.wait();
                    release.wait();
                    Ok(1)
                })
            });
            ready.wait();
            assert_eq!(cache.load(("second", "album"), || Ok(2)), Ok(2));
            let reader = threads.spawn(|| cache.load(("first", "album"), || panic!()));
            release.wait();
            worker.join().unwrap().unwrap();
            assert_eq!(reader.join().unwrap(), Ok(1));
        });
    }
}
