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

#[derive(Debug, PartialEq)]
enum Notification {
    Player(Value),
    Stream(u64, Value),
}

#[derive(Default)]
struct Subscription {
    player: VecDeque<Value>,
    session: Option<u64>,
    streams: VecDeque<Value>,
}

impl Subscription {
    fn pending(&self) -> bool {
        !self.player.is_empty() || !self.streams.is_empty()
    }
}

#[derive(Default)]
struct Delivery {
    queues: BTreeMap<Subscriber, Subscription>,
    busy: std::collections::BTreeSet<Subscriber>,
    ready: VecDeque<Subscriber>,
}
impl Global for Delivery {}

impl Delivery {
    fn sync(&mut self, subscribers: impl IntoIterator<Item = (Subscriber, Option<u64>)>) {
        let mut queues = BTreeMap::new();
        for (key, session) in subscribers {
            let mut queue = self.queues.remove(&key).unwrap_or_default();
            if queue.session != session {
                queue.streams.clear();
                queue.session = session;
            }
            queues.insert(key, queue);
        }
        self.ready.retain(|key| queues.get(key).is_some_and(Subscription::pending));
        self.queues = queues;
    }

    fn enqueue(&mut self, event: &Value) {
        for (key, subscription) in &mut self.queues {
            let queue = &mut subscription.player;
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
    fn stream(&mut self, key: Subscriber, session: Option<u64>, event: Value) {
        let Some(subscription) = self.queues.get_mut(&key) else { return };
        if session.is_none() || subscription.session != session {
            return;
        }
        let queue = &mut subscription.streams;
        if queue.len() == CAPACITY {
            queue.pop_front();
        }
        queue.push_back(event);
        if !self.busy.contains(&key) && !self.ready.contains(&key) {
            self.ready.push_back(key);
        }
    }
    fn take(&mut self) -> Option<(Subscriber, Notification)> {
        if self.busy.len() >= MAX_WORKERS {
            return None;
        }
        let key = self.ready.pop_front()?;
        let subscription = self.queues.get_mut(&key)?;
        let event = match subscription.streams.pop_front() {
            Some(payload) => Notification::Stream(subscription.session?, payload),
            None => Notification::Player(subscription.player.pop_front()?),
        };
        self.busy.insert(key.clone());
        Some((key, event))
    }
    fn finish(&mut self, key: Subscriber) {
        self.busy.remove(&key);
        if self.queues.get(&key).is_some_and(Subscription::pending) {
            self.ready.push_back(key)
        }
    }
}

pub(super) fn sync(list: &[Installed], cx: &mut App) {
    let subscribers = list.iter().filter(|p| p.enabled && p.manifest.permissions.contains(&Permission::PlayerEvents));
    cx.default_global::<Delivery>().sync(subscribers.map(|plugin| {
        let key = (plugin.manifest.id.clone(), plugin.digest);
        let session =
            plugin.session.filter(|_| plugin.manifest.provides.contains_key(honeyamp_plugins::source::PLAYBACK_EVENTS));
        (key, session)
    }));
}

pub(crate) fn stream_event(event: honeyamp_core::player::StreamEvent, cx: &mut App) {
    if !super::current_stream(&event.item, cx) {
        return;
    }
    let key = (event.item.provider.clone(), event.item.digest);
    cx.default_global::<Delivery>().stream(
        key,
        event.item.session,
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
                let result = open_registry().and_then(|registry| match event {
                    Notification::Stream(session, payload) => {
                        host.stream_feedback = payload["event_context"].as_str().is_some_and(|s| !s.is_empty());
                        registry.notify_stream(&id, digest, session, payload, &mut host)
                    }
                    Notification::Player(payload) => registry.notify_player(&id, digest, payload, &mut host),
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
        d.sync([(key.clone(), Some(7))]);
        for stale in [("other".into(), [1; 32]), ("source".into(), [2; 32])] {
            d.stream(stale, Some(7), Value::Null);
        }
        assert!(d.take().is_none());
        d.enqueue(&json!({"seq":7}));
        for n in 0..=CAPACITY {
            d.stream(key.clone(), Some(7), n.into());
        }
        for n in 1..=CAPACITY {
            let (target, event) = d.take().unwrap();
            assert_eq!(target, key);
            assert_eq!(event, Notification::Stream(7, n.into()));
            assert!(d.take().is_none());
            d.finish(target);
        }
        assert_eq!(d.take().unwrap().1, Notification::Player(json!({"seq":7})));
    }

    #[test]
    fn replacing_a_session_keeps_player_events_and_waits_for_the_previous_call() {
        let mut d = Delivery::default();
        let key = ("music".into(), [1; 32]);
        d.sync([(key.clone(), Some(7))]);
        d.stream(key.clone(), Some(7), json!("started"));
        let (busy, event) = d.take().unwrap();
        assert_eq!(event, Notification::Stream(7, json!("started")));
        d.stream(key.clone(), Some(7), json!("paused"));
        d.enqueue(&json!({"seq":2}));
        d.sync([(key.clone(), Some(8))]);
        d.stream(key.clone(), Some(7), json!("stopped"));
        d.stream(key.clone(), None, json!("unmarked"));
        d.stream(key.clone(), Some(8), json!("started"));
        assert!(d.take().is_none());
        d.finish(busy);
        assert_eq!(d.take(), Some((key.clone(), Notification::Stream(8, json!("started")))));
        d.finish(key.clone());
        assert_eq!(d.take(), Some((key, Notification::Player(json!({"seq":2})))));
    }

    #[test]
    fn removing_a_stream_subscription_does_not_block_the_next_ready_subscriber() {
        let mut d = Delivery::default();
        let first = ("a".into(), [1; 32]);
        let next = ("b".into(), [2; 32]);
        d.sync([(first.clone(), Some(1)), (next.clone(), Some(2))]);
        d.stream(first.clone(), Some(1), json!("stale"));
        d.stream(next.clone(), Some(2), json!("current"));
        d.sync([(first.clone(), None), (next.clone(), Some(2))]);
        d.stream(first, None, json!("unmarked"));
        assert_eq!(d.take(), Some((next, Notification::Stream(2, json!("current")))));
        assert!(d.take().is_none());
    }

    #[test]
    fn slow_subscribers_keep_recent_changes_in_order_without_blocking_others() {
        let mut d = Delivery::default();
        d.sync((0..=MAX_WORKERS).map(|i| ((i.to_string(), [0; 32]), None)));
        d.enqueue(&json!({"seq":1}));
        let (first, event) = d.take().unwrap();
        assert_eq!(event, Notification::Player(json!({"seq":1})));
        for _ in 1..MAX_WORKERS {
            d.take().unwrap();
        }
        for n in 2..=100 {
            d.enqueue(&json!({"seq":n}));
        }
        assert!(d.take().is_none());
        d.finish(first.clone());
        let (other, event) = d.take().unwrap();
        assert_ne!(other, first);
        assert_eq!(event, Notification::Player(json!({"seq":69,"missed_after":0})));
        d.finish(other);
        assert_eq!(d.take(), Some((first, Notification::Player(json!({"seq":69,"missed_after":1})))));
    }
}
