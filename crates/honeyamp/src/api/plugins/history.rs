//! Read counted plays on the plugin worker, without querying the UI or the live queue.

use std::time::{Duration, UNIX_EPOCH};

use honeyamp_core::{library::TrackKey, paths, store::UserStore};
use serde::Deserialize;
use serde_json::{Value, json};

const MAX_PAGE: usize = 500;
const UNAVAILABLE: &str = "Listening history is unavailable.";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Cursor {
    started_at_ms: i64,
    id: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Page {
    #[serde(default = "default_limit")]
    limit: usize,
    cursor: Option<Cursor>,
}

fn default_limit() -> usize {
    100
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Counts {
    track_ids: Vec<String>,
}

pub(super) fn call(method: &str, params: Value) -> Result<Value, String> {
    let path = paths::user_store_file().ok_or(UNAVAILABLE)?;
    let mut store = UserStore::open_with_patience(&path, Duration::from_millis(500)).map_err(|_| UNAVAILABLE)?;
    query(&mut store, method, params)
}

fn query(store: &mut UserStore, method: &str, params: Value) -> Result<Value, String> {
    if !params.is_object() {
        return Err("Expected a JSON object.".into());
    }
    match method {
        "history.read" => {
            if params.get("cursor").is_some_and(|c| !c.is_null() && !c.is_object()) {
                return Err("Invalid history cursor.".into());
            }
            let Page { limit, cursor } = serde_json::from_value(params).map_err(|_| "Invalid history request.")?;
            if !(1..=MAX_PAGE).contains(&limit) {
                return Err("Limit must be between 1 and 500.".into());
            }
            if cursor.as_ref().is_some_and(|c| c.started_at_ms < 0 || c.id <= 0) {
                return Err("Invalid history cursor.".into());
            }
            let before = cursor.map(|c| (c.started_at_ms, c.id));
            let rows = store.plays_before(before, limit + 1).map_err(|_| UNAVAILABLE)?;
            let more = rows.len() > limit;
            let mut next_cursor = Value::Null;
            let mut plays = Vec::with_capacity(rows.len().min(limit));
            for (id, play) in rows.into_iter().take(limit) {
                let started_at_ms = play.started_at.duration_since(UNIX_EPOCH).map_err(|_| UNAVAILABLE)?.as_millis();
                plays.push(json!({
                    "track_id": play.track_key,
                    "album_id": play.album_key,
                    "started_at_ms": started_at_ms,
                    "heard_ms": play.heard.as_millis(),
                }));
                if more && plays.len() == limit {
                    next_cursor = json!({"started_at_ms": started_at_ms, "id": id});
                }
            }
            Ok(json!({"plays": plays, "next_cursor": next_cursor}))
        }
        "history.counts" => {
            let Counts { track_ids } = serde_json::from_value(params).map_err(|_| "Invalid history request.")?;
            if !(1..=MAX_PAGE).contains(&track_ids.len()) {
                return Err("Provide between 1 and 500 track IDs.".into());
            }
            let keys = track_ids
                .iter()
                .map(|id| id.parse::<TrackKey>().map(|key| key.to_string()).map_err(|_| "Invalid track ID."))
                .collect::<Result<Vec<_>, _>>()?;
            let history = store.track_history(&keys).map_err(|_| UNAVAILABLE)?;
            let counts: Vec<_> = track_ids
                .into_iter()
                .zip(history)
                .map(|(track_id, (count, last_played_ms))| {
                    json!({"track_id": track_id, "count": count, "last_played_ms": last_played_ms})
                })
                .collect();
            Ok(json!({"counts": counts}))
        }
        _ => Err("Unknown history method.".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use honeyamp_core::history::Play;

    const FIRST: &str = "h:1234567890abcdef1234567890abcdef";
    const SECOND: &str = "h:0123456789abcdef0123456789abcdef";

    fn record(store: &UserStore, track: &str, start_ms: u64) {
        store
            .record_play(&Play {
                track_key: track.to_owned(),
                album_key: "album".into(),
                started_at: UNIX_EPOCH + Duration::from_millis(start_ms),
                heard: Duration::from_millis(1234),
            })
            .unwrap();
    }

    #[test]
    fn paging_keeps_timestamp_ties_and_skips_newer_plays_between_requests() {
        let mut store = UserStore::open(":memory:").unwrap();
        let method = "history.read";
        assert_eq!(query(&mut store, method, json!({})).unwrap(), json!({"plays":[], "next_cursor":null}));
        record(&store, FIRST, 10);
        record(&store, SECOND, 10);
        record(&store, FIRST, 20);
        let page = query(&mut store, method, json!({"limit":2})).unwrap();
        assert_eq!(page["plays"][0]["started_at_ms"], 20);
        assert_eq!(page["plays"][1]["track_id"], SECOND);
        record(&store, SECOND, 30);
        let tail = query(&mut store, method, json!({"cursor":page["next_cursor"], "limit":1})).unwrap();
        assert_eq!(
            tail,
            json!({
                "plays":[{"track_id":FIRST, "album_id":"album", "started_at_ms":10, "heard_ms":1234}],
                "next_cursor":null
            })
        );
    }

    #[test]
    fn counts_keep_requested_order_repeats_and_unheard_tracks() {
        let mut store = UserStore::open(":memory:").unwrap();
        record(&store, FIRST, 20);
        record(&store, FIRST, 10);
        let counts = query(&mut store, "history.counts", json!({"track_ids":[FIRST,SECOND,FIRST]})).unwrap();
        let first = json!({"track_id":FIRST,"count":2,"last_played_ms":20});
        assert_eq!(counts, json!({"counts":[first,{"track_id":SECOND,"count":0,"last_played_ms":null},first]}));
        let upper = "h:1234567890ABCDEF1234567890ABCDEF";
        let counts = query(&mut store, "history.counts", json!({"track_ids":[upper]})).unwrap();
        assert_eq!(counts["counts"][0], json!({"track_id":upper,"count":2,"last_played_ms":20}));
    }

    #[test]
    fn malformed_or_unbounded_requests_fail() {
        let mut store = UserStore::open(":memory:").unwrap();
        for bad in [
            json!([]),
            json!({"limit":0}),
            json!({"limit":501}),
            json!({"offset":10}),
            json!({"cursor":[12,1]}),
            json!({"cursor":{"id":1,"started_at_ms":-1}}),
            json!({"cursor":{"id":0,"started_at_ms":100}}),
        ] {
            assert!(query(&mut store, "history.read", bad).is_err());
        }
        for ids in [json!([]), json!([FIRST, "bad"]), json!(vec![FIRST; 501])] {
            assert!(query(&mut store, "history.counts", json!({"track_ids":ids})).is_err());
        }
    }
}
