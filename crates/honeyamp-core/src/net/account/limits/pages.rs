use crate::media_cache::{Store, key};
use serde_json::{Value, json};

const TTL: u64 = 300;

// The generation lives in the same bounded store as its pages. If it is evicted,
// a new generation makes every orphaned page unreachable.
pub(super) struct Pages {
    store: Store,
    marker: [u8; 32],
    generation: Option<[u8; 16]>,
}

impl Pages {
    pub(super) fn open(account: &str) -> Option<Self> {
        if cfg!(test) {
            return None;
        }
        Some(Self::new(Store::metadata(&crate::paths::cache_dir()?), account))
    }

    fn new(store: Store, account: &str) -> Self {
        Self { store, marker: key(&[b"account-pages-v1", account.as_bytes()]), generation: None }
    }

    pub(super) fn invalidate(&mut self) {
        let next = fastrand::u128(..).to_le_bytes();
        self.generation = Some(next);
        self.store.put(&self.marker, &next);
    }

    fn id(&mut self, path: &str) -> [u8; 32] {
        if self.generation.is_none() {
            self.generation = self.store.get(&self.marker, 16).and_then(|b| b.try_into().ok());
            if self.generation.is_none() {
                self.invalidate();
            }
        }
        key(&[&self.marker, &self.generation.unwrap(), path.as_bytes()])
    }

    pub(super) fn get(&mut self, path: &str, now: u64) -> Option<(Value, u64)> {
        let id = self.id(path);
        let data = self.store.get(&id, 8 + crate::net::plugin_http::MAX_RESPONSE)?;
        let saved = u64::from_le_bytes(data.get(..8)?.try_into().ok()?);
        if now.checked_sub(saved)? >= TTL {
            return None;
        }
        let text = std::str::from_utf8(&data[8..]).ok()?;
        Some((json!({"status":200, "text":text}), saved + TTL))
    }

    pub(super) fn put(&mut self, path: &str, reply: &Value, now: u64) {
        let Some(text) = reply["text"].as_str() else { return };
        if reply["status"] != 200 {
            return;
        }
        let id = self.id(path);
        self.store.put(&id, &[&now.to_le_bytes()[..], text.as_bytes()].concat());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disk_reads_and_writes_are_opt_in_for_each_request() {
        use super::super::{ACCOUNTS, admit, lookup, remember};
        use std::sync::{Arc, Mutex};

        let root = tempfile::tempdir().unwrap();
        let key = "metadata-opt-in";
        let path = "/catalog/records";
        let reply = json!({"status":200,"text":"records"});
        let pages = Arc::new(Mutex::new(Pages::new(Store::metadata(root.path()), key)));
        ACCOUNTS.lock().unwrap().entry(key.into()).or_default().pages = Some(pages.clone());
        remember(key, 0, path, &reply, false);
        assert!(pages.lock().unwrap().get(path, crate::net::unix_now()).is_none());
        remember(key, 0, path, &reply, true);
        ACCOUNTS.lock().unwrap().get_mut(key).unwrap().reads.clear();
        drop(admit(key, path, true, false, false, &|| true).unwrap());
        assert_eq!(lookup(key, path), None);
        drop(admit(key, path, true, true, false, &|| true).unwrap());
        assert_eq!(lookup(key, path), Some(reply));
        ACCOUNTS.lock().unwrap().remove(key);
    }

    #[test]
    fn pages_survive_reopen_until_expiry_or_account_change() {
        let root = tempfile::tempdir().unwrap();
        let open = |account| Pages::new(Store::metadata(root.path()), account);
        let reply = json!({"status":200,"text":"tracks"});
        let path = "/catalog/records?page=1";
        open("a").put(path, &reply, 100);
        assert_eq!(open("a").get(path, 399), Some((reply, 400)));
        assert_eq!(open("b").get(path, 101), None);
        assert_eq!(open("a").get("/catalog/records?page=2", 101), None);
        assert_eq!(open("a").get(path, 400), None);
        assert_eq!(open("a").get(path, 99), None);
        open("a").invalidate();
        assert_eq!(open("a").get(path, 101), None);
    }
}
