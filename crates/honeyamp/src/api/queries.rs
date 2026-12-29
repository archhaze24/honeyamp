use std::{collections::VecDeque, sync::Arc};

use gpui::{App, Global};
use honeyamp_core::audio::PlaybackSpeed;
use honeyamp_core::player::{Playback, PlayerState, QueueView};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{Answer, ApiError, no_params, params};
use crate::player::Snapshot;

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Page {
    offset: usize,
    limit: Option<usize>,
    query: Option<String>,
}

pub(super) fn page<T>(
    items: impl Iterator<Item = T>,
    input: Value,
    matches: impl Fn(&T, &str) -> bool,
    serialize: impl Fn(T) -> Value,
) -> Answer {
    let Page { offset, limit, query } = params(input)?;
    let limit = limit.unwrap_or(100);
    if !(1..=500).contains(&limit) {
        return Err(ApiError::invalid("limit must be between 1 and 500"));
    }
    let query = query.unwrap_or_default().trim().to_lowercase();
    let mut total = 0usize;
    let mut rows = Vec::new();
    for item in items {
        if !query.is_empty() && !matches(&item, &query) {
            continue;
        }
        if total >= offset && rows.len() < limit {
            rows.push(serialize(item));
        }
        total += 1;
    }
    Ok(json!({"offset":offset,"limit":limit,"total":total,"items":rows}))
}

fn contains(text: &str, query: &str) -> bool {
    text.to_lowercase().contains(query)
}

fn playback(value: Playback) -> &'static str {
    match value {
        Playback::Playing => "playing",
        Playback::Paused => "paused",
        Playback::Stopped => "stopped",
    }
}

fn track_identity(remote: Option<&honeyamp_core::net::playback::Remote>, mut value: Value) -> Value {
    if let Some(item) = remote {
        value["source"] = json!("provider");
        value["provider"] = json!(item.provider);
        value["id"] = json!(item.id);
    }
    value
}

pub(super) fn query(snapshot: &Snapshot, method: &str, input: Value) -> Answer {
    let state = &snapshot.state;
    let library = snapshot.catalog.library();
    let albums = snapshot.catalog.albums().iter().copied();
    match method {
        "player.state" => {
            no_params(input)?;
            let current = state.now_playing.as_ref().map(|now| {
                track_identity(
                    now.remote.as_deref(),
                    json!({
                        "source":"local", "id":now.track.to_string(), "entry_id":now.entry.0,
                        "album_id":now.album.to_string(), "album":now.album_title,"album_artist":now.album_artist,
                        "title":now.title,"artist":now.artist,"disc":now.disc,"number":now.number,
                        "seekable":now.seekable(),"format":now.format,
                        "duration_ms":now.duration.map(|d| d.as_millis() as u64),"year":now.year,
                    }),
                )
            });
            Ok(json!({"playback":playback(state.playback),"current":current,"volume":state.volume,
                "playing_library":state.playing_library,
                "tempo":state.speed.tempo_factor(),"pitch_semitones":state.speed.pitch_semitones,
                "play_id":snapshot.listen.map(|(id,_)|id),
                "played_ms":snapshot.listen.map(|(_,heard)|heard.as_millis() as u64),
                "muted":state.muted,"shuffle":state.shuffle.name(),"repeat":state.repeat.name(),
                "position_ms":snapshot.position.as_millis() as u64,
                "queue_size":state.queue.track_count}))
        }
        "queue.list" => page(
            state.queue.albums.iter().flat_map(|album| album.tracks.iter().map(move |track| (album, track))),
            input,
            |(album, t), q| {
                contains(&t.title, q)
                    || contains(&t.artist, q)
                    || contains(&album.title, q)
                    || t.album_title.as_ref().is_some_and(|title| contains(title, q))
            },
            |(album, t)| {
                track_identity(
                    t.remote.as_deref(),
                    json!({"entry_id":t.entry.0,"source":"local","id":t.key,"album":t.album_title.as_ref().unwrap_or(&album.title),
                "artist":t.artist,"title":t.title,"duration_ms":t.duration.as_millis() as u64,"current":t.current}),
                )
            },
        ),
        "library.albums" => page(
            albums.filter_map(|album| library.album(album)),
            input,
            |a, q| contains(&a.title, q) || contains(&a.artist, q),
            |a| {
                json!({
                    "source":"local","id":a.key.to_string(),"title":a.title,"artist":a.artist,"year":a.year,
                    "track_count":a.track_range().len(),"duration_ms":a.duration_ms
                })
            },
        ),
        "library.tracks" => {
            let mut input = input;
            let selected;
            let ids = if let Some(id) = input.as_object_mut().and_then(|params| params.remove("album_id")) {
                let key =
                    id.as_str().and_then(|s| s.parse().ok()).ok_or_else(|| ApiError::invalid("invalid album_id"))?;
                selected = snapshot.catalog.album(key);
                selected.as_slice()
            } else {
                snapshot.catalog.albums()
            };
            page(
                ids.iter().copied().flat_map(|album| library.album_tracks(album)),
                input,
                |t, q| {
                    contains(&t.title, q)
                        || contains(&t.artist, q)
                        || library.album(t.album).is_some_and(|a| contains(&a.title, q))
                },
                |t| {
                    let album = library.album(t.album);
                    json!({"source":"local","id":t.key.to_string(),"title":t.title,"artist":t.artist,
                    "album":album.map(|a|&a.title),"album_id":album.map(|a|a.key.to_string()),
                    "album_artist":album.map(|a|&a.artist),"year":album.and_then(|a|a.year),
                    "genres":t.genres.iter().filter_map(|g|library.genre(*g)).collect::<Vec<_>>(),
                    "disc":t.disc,"number":t.number,"duration_ms":t.duration_ms})
                },
            )
        }
        _ => Err(ApiError::new("method_not_found", "Unknown query.")),
    }
}

const HISTORY: usize = 256;
type PlaybackStamp = (Playback, Option<u64>, u8, bool, [&'static str; 2], PlaybackSpeed);

#[derive(Default)]
struct Events {
    sequence: u64,
    last: Option<PlaybackStamp>,
    queue: Option<Arc<QueueView>>,
    items: VecDeque<Value>,
}
impl Global for Events {}

pub(crate) fn record(state: &PlayerState, cx: &mut App) {
    let events = cx.default_global::<Events>();
    let before = events.sequence;
    events.record(state);
    if events.sequence != before
        && let Some(event) = events.items.back().cloned()
    {
        super::plugins::notifications::send(event, cx);
        super::plugins::radio::observe(state, cx);
        crate::main_window::source::collection::observe(state, cx);
    }
}

impl Events {
    fn record(&mut self, state: &PlayerState) {
        let entry = state.now_playing.as_ref().map(|now| now.entry.0);
        let stamp = (
            state.playback,
            entry,
            state.volume,
            state.muted,
            [state.shuffle.name(), state.repeat.name()],
            state.speed,
        );
        let queue_changed =
            self.queue.as_ref().is_none_or(|old| !Arc::ptr_eq(old, &state.queue) && old != &state.queue);
        self.queue = Some(state.queue.clone());
        if !queue_changed && self.last == Some(stamp) {
            return;
        }
        self.last = Some(stamp);
        self.sequence += 1;
        if self.items.len() == HISTORY {
            self.items.pop_front();
        }
        self.items.push_back(json!({"seq":self.sequence,"event":"player.changed",
            "playback":playback(state.playback),"entry_id":entry,"volume":state.volume,
            "tempo":state.speed.tempo_factor(),"pitch_semitones":state.speed.pitch_semitones,
            "muted":state.muted,"shuffle":state.shuffle.name(),"repeat":state.repeat.name(),
            "queue_changed":queue_changed,"queue_size":state.queue.track_count}));
    }

    fn read(&self, after: u64) -> Value {
        let first = self.sequence - self.items.len() as u64;
        let gap = after < first || after > self.sequence;
        let skip = if gap { 0 } else { (after - first) as usize };
        static SESSION: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
            let start = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
            format!("{}-{}", std::process::id(), start.as_nanos())
        });
        json!({"session":SESSION.as_str(),"cursor":self.sequence,"gap":gap,"events":self.items.iter().skip(skip).collect::<Vec<_>>()})
    }
}

pub(super) fn events(input: Value, cx: &mut App) -> Answer {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Read {
        #[serde(default)]
        after: u64,
    }
    let read: Read = params(input)?;
    Ok(cx.default_global::<Events>().read(read.after))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paging_filters_before_offset_and_never_uses_an_unbounded_limit() {
        let run = |input| page(["A", "B", "a2"].into_iter(), input, |t, q| contains(t, q), |t| json!({"title":t}));
        let result = run(json!({"query":"a","offset":1})).unwrap();
        assert_eq!(result["total"], 2);
        assert_eq!(result["items"][0]["title"], "a2");
        assert!(run(json!({"limit":501})).is_err());
        assert!(run(json!({"limit":0})).is_err());
        assert!(run(json!({"extra":true})).is_err());
    }

    #[test]
    fn only_track_pages_accept_a_stable_album_id() {
        let snapshot = Snapshot {
            listen: None,
            state: Arc::default(),
            catalog: Arc::new(honeyamp_core::catalog::Catalog::new(Arc::default())),
            position: Default::default(),
        };
        let key = honeyamp_core::library::AlbumKey::from_names("Sky", "Moon").to_string();
        let input = json!({"album_id":key,"offset":30,"query":"rain"});
        let empty = query(&snapshot, "library.tracks", input.clone()).unwrap();
        assert_eq!(empty["offset"], 30);
        assert_eq!(empty["total"], 0);
        assert!(query(&snapshot, "library.albums", input).is_err());
        for id in [json!("Moon"), json!(42), Value::Null] {
            assert!(query(&snapshot, "library.tracks", json!({"album_id":id})).is_err());
        }
    }

    #[test]
    fn speed_changes_report_the_local_queue_in_source_time() {
        let mut state = PlayerState::default();
        let mut events = Events::default();
        events.record(&state);
        state.speed.tempo = 1.3;
        events.record(&state);
        state.speed.pitch_semitones = -3.0;
        events.record(&state);
        events.record(&state);

        let changes = events.read(1);
        let changes = changes["events"].as_array().unwrap();
        assert_eq!(changes.len(), 2);
        assert_eq!(changes[0]["tempo"], 1.3);
        assert_eq!(changes[0]["pitch_semitones"], 0.0);
        assert_eq!(changes[1]["pitch_semitones"], -3.0);
        assert_eq!(changes[1]["queue_changed"], false);

        state.external_session = Some(42);
        let snapshot = Snapshot {
            listen: None,
            state: Arc::new(state),
            catalog: Arc::new(honeyamp_core::catalog::Catalog::new(Arc::default())),
            position: std::time::Duration::from_secs(30),
        };
        let result = query(&snapshot, "player.state", json!({})).unwrap();
        assert_eq!(result["tempo"], changes[1]["tempo"]);
        assert_eq!(result["pitch_semitones"], changes[1]["pitch_semitones"]);
        assert_eq!(result["position_ms"], 30_000);
    }

    #[test]
    fn cursors_detect_expired_history_and_repeated_states_are_quiet() {
        let mut events = Events::default();
        for i in 0..=HISTORY {
            let state = PlayerState { volume: (i % 101) as u8, ..Default::default() };
            events.record(&state);
            events.record(&state);
        }
        assert_eq!(events.read(0)["gap"], true);
        assert_eq!(events.read(1)["gap"], false);
        assert_eq!(events.read(HISTORY as u64)["events"].as_array().unwrap().len(), 1);
        assert_eq!(events.read(events.sequence)["events"], json!([]));
        assert_eq!(events.read(events.sequence + 1)["gap"], true);
    }
}
