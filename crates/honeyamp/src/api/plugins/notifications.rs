//! Bound work independently from interactive actions. Each subscriber has at
//! most one call in flight and keeps the newest changes if it falls behind.
use super::{Installed, PlayerHost, open_registry};
use gpui::{App, Global};
use honeyamp_plugins::{Host, manifest::EventTopic};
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
    Change(EventTopic, Value),
    Stream(u64, Value),
}

#[derive(Default)]
struct Subscription {
    topics: VecDeque<(EventTopic, VecDeque<Value>)>,
    session: Option<u64>,
    streams: VecDeque<Value>,
}

impl Subscription {
    fn pending(&self) -> bool {
        !self.streams.is_empty() || self.topics.iter().any(|(_, queue)| !queue.is_empty())
    }

    fn take(&mut self) -> Option<Notification> {
        if let Some(payload) = self.streams.pop_front() {
            return Some(Notification::Stream(self.session?, payload));
        }
        // Give each topic a turn even when another keeps overflowing.
        let next = self.topics.iter().position(|(_, queue)| !queue.is_empty())?;
        let (topic, queue) = &mut self.topics[next];
        let event = Notification::Change(*topic, queue.pop_front()?);
        self.topics.rotate_left(next + 1);
        Some(event)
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
    fn sync(&mut self, subscribers: impl IntoIterator<Item = (Subscriber, Option<u64>, Vec<EventTopic>)>) {
        let mut queues = BTreeMap::new();
        for (key, session, topics) in subscribers {
            let mut queue = self.queues.remove(&key).unwrap_or_default();
            queue.topics.retain(|(topic, _)| topics.contains(topic));
            for topic in topics {
                if !queue.topics.iter().any(|(old, _)| *old == topic) {
                    queue.topics.push_back((topic, VecDeque::new()));
                }
            }
            if queue.session != session {
                queue.streams.clear();
                queue.session = session;
            }
            queues.insert(key, queue);
        }
        self.ready.retain(|key| queues.get(key).is_some_and(Subscription::pending));
        self.queues = queues;
    }

    fn enqueue(&mut self, topic: EventTopic, event: &Value) {
        for (key, subscription) in &mut self.queues {
            let Some((_, queue)) = subscription.topics.iter_mut().find(|(t, _)| *t == topic) else { continue };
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
        let event = self.queues.get_mut(&key)?.take()?;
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
    let subscribers = list.iter().filter(|p| p.enabled && p.manifest.subscribes(EventTopic::Player));
    cx.default_global::<Delivery>().sync(subscribers.map(|plugin| {
        let key = (plugin.manifest.id.clone(), plugin.digest);
        let session =
            plugin.session.filter(|_| plugin.manifest.provides.contains_key(honeyamp_plugins::source::PLAYBACK_EVENTS));
        let topics = EventTopic::ALL.into_iter().filter(|&t| plugin.manifest.subscribes(t)).collect();
        (key, session, topics)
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

pub(in crate::api) fn send(topic: EventTopic, event: Value, cx: &mut App) {
    if topic == EventTopic::Player
        && let Some(directory) = cx.try_global::<super::Directory>()
    {
        directory.changes.revisions.player.fetch_add(1, std::sync::atomic::Ordering::Release);
    }
    let state = cx.default_global::<Delivery>();
    if state.queues.is_empty() {
        return;
    }
    state.enqueue(topic, &event);
    pump(cx);
}

// Notifications may read state, but cannot trigger another change through a host command.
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
        let scope = cx.default_global::<super::Directory>().listener_scope.clone();
        let mut host = Reader { player: PlayerHost::with_scope(cx, scope), stream_feedback: false };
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
                    Notification::Change(topic, payload) => {
                        registry.notify_event(&id, digest, topic, payload, &mut host)
                    }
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
    use EventTopic::{Library, Player, Playlists};
    use serde_json::json;

    fn player(key: &Subscriber, session: Option<u64>) -> (Subscriber, Option<u64>, Vec<EventTopic>) {
        (key.clone(), session, vec![Player])
    }

    #[test]
    fn notification_handlers_cannot_write_back_to_the_subscription() {
        let mut host = Reader { player: super::super::tests::host(), stream_feedback: false };
        for method in [
            "playback.command",
            "playback.play",
            "playlists.create",
            "playlists.replace",
            "playlists.stage",
            "input.key",
            "command.run",
            "plugins.call",
        ] {
            assert_eq!(host.call(method, json!({})).unwrap_err(), "operation unavailable during notification");
        }
    }

    #[test]
    fn explicitly_requested_topics_have_separate_backlogs_and_loss_markers() {
        let mut d = Delivery::default();
        let key = ("one".into(), [1; 32]);
        let other = ("two".into(), [2; 32]);
        d.sync([(key.clone(), None, vec![Player, Library, Playlists]), player(&other, None)]);
        for n in 1..=CAPACITY + 2 {
            d.enqueue(Library, &json!({"seq":n}));
        }
        d.enqueue(Playlists, &json!({"seq":5}));
        assert_eq!(d.take(), Some((key.clone(), Notification::Change(Library, json!({"seq":3,"missed_after":0})))));
        assert!(d.take().is_none());
        d.enqueue(Player, &json!({"seq":9}));
        d.finish(key.clone());
        assert_eq!(d.take(), Some((other, Notification::Change(Player, json!({"seq":9})))));
        assert_eq!(d.take(), Some((key.clone(), Notification::Change(Playlists, json!({"seq":5})))));
        d.finish(key.clone());
        assert_eq!(d.take(), Some((key.clone(), Notification::Change(Player, json!({"seq":9})))));
        d.finish(key.clone());
        d.sync([player(&key, None)]);
        assert!(d.take().is_none());
        d.enqueue(Library, &json!({"seq":70}));
        assert!(d.take().is_none());
    }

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
        d.sync([player(&key, Some(7))]);
        for stale in [("other".into(), [1; 32]), ("source".into(), [2; 32])] {
            d.stream(stale, Some(7), Value::Null);
        }
        assert!(d.take().is_none());
        d.enqueue(Player, &json!({"seq":7}));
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
        assert_eq!(d.take().unwrap().1, Notification::Change(Player, json!({"seq":7})));
    }

    #[test]
    fn replacing_a_session_keeps_player_events_and_waits_for_the_previous_call() {
        let mut d = Delivery::default();
        let key = ("music".into(), [1; 32]);
        d.sync([player(&key, Some(7))]);
        d.stream(key.clone(), Some(7), json!("started"));
        let (busy, event) = d.take().unwrap();
        assert_eq!(event, Notification::Stream(7, json!("started")));
        d.stream(key.clone(), Some(7), json!("paused"));
        d.enqueue(Player, &json!({"seq":2}));
        d.sync([player(&key, Some(8))]);
        d.stream(key.clone(), Some(7), json!("stopped"));
        d.stream(key.clone(), None, json!("unmarked"));
        d.stream(key.clone(), Some(8), json!("started"));
        assert!(d.take().is_none());
        d.finish(busy);
        assert_eq!(d.take(), Some((key.clone(), Notification::Stream(8, json!("started")))));
        d.finish(key.clone());
        assert_eq!(d.take(), Some((key, Notification::Change(Player, json!({"seq":2})))));
    }

    #[test]
    fn removing_a_stream_subscription_does_not_block_the_next_ready_subscriber() {
        let mut d = Delivery::default();
        let first = ("a".into(), [1; 32]);
        let next = ("b".into(), [2; 32]);
        d.sync([player(&first, Some(1)), player(&next, Some(2))]);
        d.stream(first.clone(), Some(1), json!("stale"));
        d.stream(next.clone(), Some(2), json!("current"));
        d.sync([player(&first, None), player(&next, Some(2))]);
        d.stream(first, None, json!("unmarked"));
        assert_eq!(d.take(), Some((next, Notification::Stream(2, json!("current")))));
        assert!(d.take().is_none());
    }

    #[test]
    fn slow_subscribers_keep_recent_changes_in_order_without_blocking_others() {
        let mut d = Delivery::default();
        d.sync((0..=MAX_WORKERS).map(|i| player(&(i.to_string(), [0; 32]), None)));
        d.enqueue(Player, &json!({"seq":1}));
        let (first, event) = d.take().unwrap();
        assert_eq!(event, Notification::Change(Player, json!({"seq":1})));
        for _ in 1..MAX_WORKERS {
            d.take().unwrap();
        }
        for n in 2..=100 {
            d.enqueue(Player, &json!({"seq":n}));
        }
        assert!(d.take().is_none());
        d.finish(first.clone());
        let (other, event) = d.take().unwrap();
        assert_ne!(other, first);
        assert_eq!(event, Notification::Change(Player, json!({"seq":69,"missed_after":0})));
        d.finish(other);
        assert_eq!(d.take(), Some((first, Notification::Change(Player, json!({"seq":69,"missed_after":1})))));
    }
}
