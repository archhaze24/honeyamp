//! Bound work independently from interactive actions. Each subscriber has at
//! most one call in flight and keeps the newest changes if it falls behind.
use super::{Installed, PlayerHost, open_registry};
use crate::app;
use gpui::{App, Global};
use honeyamp_plugins::{Host, Permission};
use serde_json::Value;
use std::{
    collections::{BTreeMap, VecDeque},
    time::Instant,
};

const MAX_WORKERS: usize = 4;
const CAPACITY: usize = 32;
type Subscriber = (String, [u8; 32]);

#[derive(Default)]
struct Delivery {
    queues: BTreeMap<Subscriber, VecDeque<Value>>,
    busy: std::collections::BTreeSet<Subscriber>,
    ready: VecDeque<Subscriber>,
}
impl Global for Delivery {}

impl Delivery {
    fn enqueue(&mut self, event: &Value) {
        for (key, queue) in &mut self.queues {
            if queue.is_empty() && !self.busy.contains(key) {
                self.ready.push_back(key.clone())
            }
            if queue.len() == CAPACITY
                && let Some(lost) = queue.pop_front()
                && let Some(next) = queue.front_mut()
                && let Some(after) = lost["missed_after"].as_u64().or_else(|| lost["seq"].as_u64()?.checked_sub(1))
            {
                next["missed_after"] = after.into();
            }
            queue.push_back(event.clone());
        }
    }
    fn take(&mut self) -> Option<(Subscriber, Value)> {
        if self.busy.len() >= MAX_WORKERS {
            return None;
        }
        let key = self.ready.pop_front()?;
        let event = self.queues.get_mut(&key)?.pop_front()?;
        self.busy.insert(key.clone());
        Some((key, event))
    }
    fn finish(&mut self, key: Subscriber) {
        self.busy.remove(&key);
        if self.queues.get(&key).is_some_and(|q| !q.is_empty()) {
            self.ready.push_back(key)
        }
    }
}

pub(super) fn sync(list: &[Installed], cx: &mut App) {
    let state = cx.default_global::<Delivery>();
    let mut queues = BTreeMap::new();
    for plugin in list.iter().filter(|p| p.enabled && p.manifest.permissions.contains(&Permission::PlayerEvents)) {
        let key = (plugin.manifest.id.clone(), plugin.digest);
        let queue = state.queues.remove(&key).unwrap_or_default();
        queues.insert(key, queue);
    }
    state.ready.retain(|key| queues.contains_key(key));
    state.queues = queues;
}

pub(in crate::api) fn send(event: Value, cx: &mut App) {
    let state = cx.default_global::<Delivery>();
    if state.queues.is_empty() {
        return;
    }
    state.enqueue(&event);
    pump(cx);
}

// Background calls cannot feed playback changes back into their own subscription.
struct Reader(PlayerHost);
impl Host for Reader {
    fn deadline(&self) -> Option<Instant> {
        self.0.deadline()
    }
    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        match method {
            "player.state" | "events.read" | "queue.list" | "library.albums" | "library.tracks" | "playlists.list"
            | "playlists.get" | "http.get" => self.0.call(method, params),
            _ => Err("operation unavailable during notification".into()),
        }
    }
}

fn pump(cx: &mut App) {
    while let Some((key, event)) = cx.default_global::<Delivery>().take() {
        let mut host = Reader(PlayerHost {
            online: crate::main_window::setup::plugin_network(cx),
            events: app::state(cx).events.clone(),
            started: Instant::now(),
        });
        let (tx, rx) = async_channel::bounded(1);
        let (id, digest) = key.clone();
        if std::thread::Builder::new()
            .name("ha-event".into())
            .spawn(move || {
                let result = open_registry().and_then(|registry| registry.notify_player(&id, digest, event, &mut host));
                let _ = tx.try_send(result.is_ok());
            })
            .is_err()
        {
            cx.default_global::<Delivery>().finish(key);
            continue;
        }
        cx.spawn(async move |cx| {
            if rx.recv().await != Ok(true) {
                eprintln!("honeyamp: player event delivery failed for {}", key.0);
            }
            cx.update(|cx| {
                cx.default_global::<Delivery>().finish(key);
                pump(cx);
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn slow_subscribers_keep_recent_changes_in_order_without_blocking_others() {
        let mut d = Delivery::default();
        for i in 0..MAX_WORKERS + 1 {
            d.queues.insert((i.to_string(), [0; 32]), VecDeque::new());
        }
        d.enqueue(&serde_json::json!({"seq":1}));
        let (first, event) = d.take().unwrap();
        assert_eq!(event["seq"], 1);
        for _ in 1..MAX_WORKERS {
            d.take().unwrap();
        }
        for n in 2..=100 {
            d.enqueue(&serde_json::json!({"seq":n}));
        }
        assert!(d.take().is_none());
        d.finish(first.clone());
        let (other, event) = d.take().unwrap();
        assert_ne!(other, first);
        assert_eq!(event, serde_json::json!({"seq":69,"missed_after":0}));
        d.finish(other);
        assert_eq!(d.take(), Some((first, serde_json::json!({"seq":69,"missed_after":1}))));
    }
}
