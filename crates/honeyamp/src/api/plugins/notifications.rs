//! Bound work independently from interactive actions. Each subscriber has at
//! most one call in flight and keeps the newest changes if it falls behind.
use super::{Installed, PlayerHost, open_registry};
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
    streams: BTreeMap<Subscriber, VecDeque<Value>>,
    queues: BTreeMap<Subscriber, VecDeque<Value>>,
    busy: std::collections::BTreeSet<Subscriber>,
    ready: VecDeque<Subscriber>,
}
impl Global for Delivery {}

impl Delivery {
    fn enqueue(&mut self, event: &Value) {
        for (key, queue) in &mut self.queues {
            if queue.is_empty() && !self.busy.contains(key) && !self.ready.contains(key) {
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
    fn stream(&mut self, key: Subscriber, event: Value) {
        let Some(queue) = self.streams.get_mut(&key) else { return };
        if queue.len() == CAPACITY {
            queue.pop_front();
        }
        queue.push_back(event);
        if !self.busy.contains(&key) && !self.ready.contains(&key) {
            self.ready.push_back(key);
        }
    }
    fn take(&mut self) -> Option<(Subscriber, Value)> {
        if self.busy.len() >= MAX_WORKERS {
            return None;
        }
        let key = self.ready.pop_front()?;
        let event = self
            .streams
            .get_mut(&key)
            .and_then(VecDeque::pop_front)
            .map(|payload| serde_json::json!({"stream_event":payload}))
            .or_else(|| self.queues.get_mut(&key)?.pop_front())?;
        self.busy.insert(key.clone());
        Some((key, event))
    }
    fn finish(&mut self, key: Subscriber) {
        self.busy.remove(&key);
        if self.queues.get(&key).is_some_and(|q| !q.is_empty()) || self.streams.get(&key).is_some_and(|q| !q.is_empty())
        {
            self.ready.push_back(key)
        }
    }
}

pub(super) fn sync(list: &[Installed], cx: &mut App) {
    let state = cx.default_global::<Delivery>();
    let mut queues = BTreeMap::new();
    let mut streams = BTreeMap::new();
    for plugin in list.iter().filter(|p| p.enabled && p.manifest.permissions.contains(&Permission::PlayerEvents)) {
        let key = (plugin.manifest.id.clone(), plugin.digest);
        if plugin.manifest.provides.contains_key(honeyamp_plugins::source::PLAYBACK_EVENTS) {
            streams.insert(key.clone(), state.streams.remove(&key).unwrap_or_default());
        }
        let queue = state.queues.remove(&key).unwrap_or_default();
        queues.insert(key, queue);
    }
    state.ready.retain(|key| queues.contains_key(key));
    state.queues = queues;
    state.streams = streams;
}

pub(crate) fn stream_event(event: honeyamp_core::player::StreamEvent, cx: &mut App) {
    let key = (event.item.provider.clone(), event.item.digest);
    cx.default_global::<Delivery>().stream(
        key,
        serde_json::json!({
            "kind":event.kind,"id":event.item.id,"entry":event.entry.0,"play_id":event.play_id,
            "at_ms":event.at_ms,"played_ms":event.played_ms,"position_ms":event.position_ms,
            "event_context":event.item.event_context
        }),
    );
    pump(cx);
}

pub(in crate::api) fn send(event: Value, cx: &mut App) {
    if let Some(directory) = cx.try_global::<super::Directory>() {
        directory.changes.revisions.player.fetch_add(1, std::sync::atomic::Ordering::Release);
    }
    let state = cx.default_global::<Delivery>();
    if state.queues.is_empty() {
        return;
    }
    state.enqueue(&event);
    pump(cx);
}

// Background calls cannot feed playback changes back into their own subscription.
struct Reader {
    player: PlayerHost,
    stream_feedback: bool,
}
impl Host for Reader {
    fn http_get(&mut self, plugin: &str, params: Value) -> Result<Value, String> {
        self.player.http_get(plugin, params)
    }

    fn account_request(
        &mut self,
        account: &honeyamp_plugins::manifest::Account,
        key: &str,
        params: Value,
        current: &dyn Fn() -> bool,
    ) -> Result<Value, String> {
        if !self.stream_feedback
            || params["method"] != "POST"
            || !params["path"].as_str().is_some_and(|path| account.allows_radio_post(path))
        {
            return Err("operation unavailable during notification".into());
        }
        self.player.account_request(account, key, params, current)
    }

    fn deadline(&self) -> Option<Instant> {
        self.player.deadline()
    }
    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        match method {
            "player.state" | "events.read" | "queue.list" | "library.albums" | "library.tracks" | "playlists.list"
            | "playlists.get" | "http.get" => self.player.call(method, params),
            _ => Err("operation unavailable during notification".into()),
        }
    }
}

fn pump(cx: &mut App) {
    while let Some((key, event)) = cx.default_global::<Delivery>().take() {
        let mut host = Reader { player: PlayerHost::new(cx), stream_feedback: false };
        let (tx, rx) = async_channel::bounded(1);
        let (id, digest) = key.clone();
        if std::thread::Builder::new()
            .name("ha-event".into())
            .spawn(move || {
                let result = open_registry().and_then(|registry| match event.get("stream_event") {
                    Some(payload) => {
                        host.stream_feedback = payload["event_context"].as_str().is_some_and(|s| !s.is_empty());
                        registry.notify_stream(&id, digest, payload.clone(), &mut host)
                    }
                    None => registry.notify_player(&id, digest, event, &mut host),
                });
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
    use serde_json::json;

    #[test]
    fn feedback_needs_a_stream_context_and_an_approved_post_path() {
        let account = serde_json::from_value(json!({
            "client_id":"test", "scope":"read", "authorization":"https://radio.example.org/login",
            "token_url":"https://radio.example.org/exchange", "api_host":"radio.example.org",
            "radio_post":["/radio/{session}/feedback"]
        }))
        .unwrap();
        let mut host = Reader { player: super::super::tests::host(), stream_feedback: false };
        let post = json!({"method":"POST","path":"/radio/one/feedback"});
        let denied = "operation unavailable during notification";
        assert_eq!(host.account_request(&account, "", post.clone(), &|| false).unwrap_err(), denied);
        host.stream_feedback = true;
        for params in [json!({"path":"/radio/one/feedback"}), json!({"method":"POST","path":"/other"})] {
            assert_eq!(host.account_request(&account, "", params, &|| false).unwrap_err(), denied);
        }
        assert_eq!(host.account_request(&account, "", post, &|| false).unwrap_err(), "Account access cancelled.");
    }

    #[test]
    fn stream_events_only_reach_the_matching_build_and_keep_their_own_capacity() {
        let mut d = Delivery::default();
        let key = ("source".into(), [1; 32]);
        d.queues.insert(key.clone(), VecDeque::new());
        d.streams.insert(key.clone(), VecDeque::new());
        for stale in [("other".into(), [1; 32]), ("source".into(), [2; 32])] {
            d.stream(stale, Value::Null);
        }
        assert!(d.take().is_none());
        d.enqueue(&serde_json::json!({"seq":7}));
        for n in 0..=CAPACITY {
            d.stream(key.clone(), n.into());
        }
        for n in 1..=CAPACITY {
            let (target, event) = d.take().unwrap();
            assert_eq!(target, key);
            assert_eq!(event["stream_event"], n);
            assert!(d.take().is_none());
            d.finish(target);
        }
        assert_eq!(d.take().unwrap().1["seq"], 7);
    }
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
