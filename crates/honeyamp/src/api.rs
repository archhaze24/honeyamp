//! Versioned local API. The socket client has the same authority as the CLI.
//! Plugins must be authorized before calling the shared query handlers.

mod playlists;
mod plugins;
pub(crate) use plugins::{
    SourceId, intercept_transport, load_directory, playlist_resolver, plugin_action, plugin_actions, selected_source,
    set_directory, source_job, stream_available,
};
mod queries;
pub(crate) use queries::record;

use std::{sync::mpsc::SyncSender, time::Duration};

use gpui::{App, AppContext, AsyncApp};
use honeyamp_core::{
    command, paths,
    store::{PlaylistTrack, UserStore},
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};

use crate::{
    app,
    dispatch::{self, Action, Origin},
    instance::Reply,
    player,
};

const VERSION: u32 = 1;
pub(crate) const METHODS: &[&str] = &[
    "api.info",
    "player.state",
    "queue.list",
    "library.albums",
    "library.tracks",
    "command.run",
    "events.read",
    "plugins.list",
    "plugins.call",
    "plugins.review",
    "source.describe",
    "source.browse",
    "source.search",
    "source.detail",
    "source.resolve",
    "playlists.list",
    "playlists.get",
    "playlists.create",
    "playlists.rename",
    "playlists.set_cover",
    "playlists.replace",
    "playlists.splice",
    "playlists.delete",
    "playlists.play",
];

#[derive(Debug, Serialize)]
struct ApiError {
    code: &'static str,
    message: String,
}

type Answer = Result<Value, ApiError>;

impl ApiError {
    fn new(code: &'static str, message: impl ToString) -> Self {
        Self { code, message: message.to_string() }
    }

    fn invalid(message: impl ToString) -> Self {
        Self::new("invalid_params", message)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    api: u32,
    #[serde(default)]
    id: Value,
    method: String,
    #[serde(default = "empty")]
    params: Value,
}

fn empty() -> Value {
    json!({})
}

fn reply(id: &Value, answer: Answer) -> Reply {
    let body = match answer {
        Ok(result) => json!({"api": VERSION, "id": id, "result": result}),
        Err(error) => json!({"api": VERSION, "id": id, "error": error}),
    };
    let text = body.to_string();
    if text.len() > 1024 * 1024 - 16 {
        return Reply::Ok(Some(
            json!({"api":VERSION,"id":id,"error":{
            "code":"response_too_large","message":"Use a smaller page."}})
            .to_string(),
        ));
    }
    Reply::Ok(Some(text))
}

fn params<T: DeserializeOwned>(input: Value) -> Result<T, ApiError> {
    serde_json::from_value(input).map_err(ApiError::invalid)
}

fn no_params(value: Value) -> Result<(), ApiError> {
    if value == empty() { Ok(()) } else { Err(ApiError::invalid("Expected an empty object.")) }
}

fn parse(text: &str) -> Result<Envelope, Reply> {
    let request: Envelope = serde_json::from_str(text)
        .map_err(|error| reply(&Value::Null, Err(ApiError::new("invalid_request", error))))?;
    let id = &request.id;
    if !(id.is_null() || id.is_u64() || id.as_str().is_some_and(|s| s.len() <= 128)) {
        return Err(reply(&Value::Null, Err(ApiError::new("invalid_request", "Invalid request ID."))));
    }
    if request.api != VERSION {
        return Err(reply(id, Err(ApiError::new("unsupported_version", "Supported API version: 1."))));
    }
    if !METHODS.contains(&request.method.as_str()) {
        return Err(reply(id, Err(ApiError::new("method_not_found", "Unknown API method."))));
    }
    if !request.params.is_object() {
        return Err(reply(id, Err(ApiError::invalid("Expected a JSON object."))));
    }
    Ok(request)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Run {
    command: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Play {
    id: i64,
}

fn playlist_store() -> Result<UserStore, ApiError> {
    let path = paths::user_store_file().ok_or_else(|| ApiError::new("unavailable", "No user profile."))?;
    UserStore::open_with_patience(&path, Duration::from_millis(500))
        .map_err(|_| ApiError::new("storage_error", "Could not open the playlist database."))
}

pub(crate) fn search_playlist_store() -> Option<UserStore> {
    playlist_store().ok()
}

pub(crate) fn play_playlist_hit(
    id: i64,
    placement: Option<honeyamp_core::queue::Placement>,
    snapshot: player::Snapshot,
    cx: &mut App,
) {
    let task = play_playlist(Ok(Play { id }), placement, snapshot, cx);
    cx.spawn(async move |cx| {
        if let Err(error) = task.await {
            let message = honeyamp_i18n::tr(match error.code {
                "invalid_params" => "playlist-empty",
                "not_found" => "playlist-stale",
                "disabled" => "playlist-off",
                _ => "playlist-missing",
            });
            cx.update(|cx| dispatch::report(Err(dispatch::DispatchError::NotHere(message)), Origin::Window, cx));
        }
    })
    .detach();
}

fn play_playlist(
    request: Result<Play, ApiError>,
    placement: Option<honeyamp_core::queue::Placement>,
    snapshot: player::Snapshot,
    cx: &mut App,
) -> gpui::Task<Answer> {
    let enabled = app::state(cx).config.library.playlists;
    let prepare = playlist_resolver(cx);
    let job = cx.background_spawn(async move {
        let request = request?;
        let list = playlists::playback(&mut playlist_store()?, enabled, request.id)?;
        let (ids, tracks): (Vec<_>, Vec<_>) = list.entries.into_iter().map(|e| (e.id, e.track)).unzip();
        let tracks = prepare(tracks).ok_or_else(|| ApiError::new("unavailable", "A playlist track is unavailable."))?;
        let mut keys = Vec::with_capacity(tracks.len());
        for track in tracks {
            match track {
                PlaylistTrack::Local(key)
                    if snapshot
                        .catalog
                        .track(key)
                        .and_then(|id| snapshot.catalog.queue_track(id))
                        .is_some_and(|t| snapshot.catalog.is_reachable(&t.path)) =>
                {
                    keys.push(PlaylistTrack::Local(key))
                }
                PlaylistTrack::Stream(item) => keys.push(PlaylistTrack::Stream(item)),
                _ => return Err(ApiError::new("unavailable", "A playlist track is unavailable.")),
            }
        }
        if keys.is_empty() {
            return Err(ApiError::invalid("The playlist is empty."));
        }
        Ok((list.summary, ids, keys))
    });
    cx.spawn(async move |cx: &mut AsyncApp| {
        job.await.and_then(|(summary, ids, tracks)| {
            cx.update(|cx| {
                if !app::state(cx).config.library.playlists {
                    return Err(ApiError::new("disabled", "Playlists are turned off."));
                }
                let count = tracks.len();
                if tracks
                    .iter()
                    .any(|track| matches!(track, PlaylistTrack::Stream(item) if !stream_available(item, cx)))
                {
                    return Err(ApiError::new("unavailable", "A playlist track is unavailable."));
                }
                player::with(cx, |player, _| {
                    let rows = ids.into_iter().zip(tracks).collect();
                    player.source_request(honeyamp_core::player::Request::SavedPlaylist(
                        summary.id,
                        summary.name,
                        rows,
                        placement,
                    ))
                });
                Ok(json!({"accepted":true,"track_count":count}))
            })
        })
    })
}

pub(crate) fn answer(text: &str, sender: SyncSender<Reply>, cx: &mut App) {
    let Envelope { id, method, params: input, .. } = match parse(text) {
        Ok(request) => request,
        Err(error) => {
            let _ = sender.send(error);
            return;
        }
    };
    let result = match method.as_str() {
        "api.info" => no_params(input).map(|()| {
            json!({"methods":METHODS,"version":VERSION,
            "player_version":crate::build_info::VERSION,"max_page_size":500})
        }),
        "command.run" => params::<Run>(input).and_then(|run| {
            let command = command::parse(&run.command).map_err(ApiError::invalid)?;
            if matches!(
                command,
                command::Command::MergeData(_) | command::Command::CacheBuild(command::CacheBuildAction::Ask)
            ) {
                return Err(ApiError::invalid("Use honeyamp cmd for this command."));
            }
            dispatch::dispatch(Action::Command(command), Origin::Remote, cx)
                .map(|message| json!({"accepted":true,"message":message}))
                .map_err(|e| ApiError::new("command_failed", e))
        }),
        "events.read" => queries::events(input, cx),
        "plugins.review" => plugins::review(input, cx),
        "plugins.list" | "plugins.call" | "source.describe" | "source.browse" | "source.detail" | "source.search"
        | "source.resolve" => {
            plugins::answer(id, method, input, sender, cx);
            return;
        }
        _ => {
            let enabled = app::state(cx).config.library.playlists;
            let Some(snapshot) = player::with(cx, |player, _| player.snapshot()) else {
                let _ = sender.send(reply(&id, Err(ApiError::new("unavailable", "Player is not ready."))));
                return;
            };
            if method == "playlists.play" {
                let job = play_playlist(params(input), None, snapshot, cx);
                cx.spawn(async move |_| {
                    let result = job.await;
                    let _ = sender.send(reply(&id, result));
                })
                .detach();
                return;
            }
            let changed =
                method.starts_with("playlists.") && !matches!(method.as_str(), "playlists.get" | "playlists.list");
            let job = cx.background_spawn(async move {
                if method.starts_with("playlists.") {
                    playlist_store().and_then(|mut store| playlists::call(&mut store, enabled, &method, input))
                } else {
                    queries::query(&snapshot, &method, input)
                }
            });
            cx.spawn(async move |cx| {
                let result = job.await;
                if changed && result.is_ok() {
                    cx.update(|cx| {
                        player::with(cx, |p, _| p.playlists_changed());
                        if let Some(window) = app::main_window(cx) {
                            let _ = window.update(cx, |main, _, cx| main.refresh_playlists(cx));
                        }
                    });
                }
                let _ = sender.send(reply(&id, result));
            })
            .detach();
            return;
        }
    };
    let _ = sender.send(reply(&id, result));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn envelope_validation_precedes_dispatch() {
        for (request, code) in [
            ("{}", "invalid_request"),
            (r#"{"api":2,"method":"command.run","id":"test"}"#, "unsupported_version"),
            (r#"{"api":1,"method":"unknown"}"#, "method_not_found"),
            (r#"{"api":1,"method":"command.run","params":[]}"#, "invalid_params"),
            (r#"{"api":1,"method":"api.info","id":{}}"#, "invalid_request"),
        ] {
            let Err(Reply::Ok(Some(text))) = parse(request) else { panic!("{request}") };
            let value: Value = serde_json::from_str(&text).unwrap();
            assert_eq!(value["error"]["code"], code);
            assert!(value.get("result").is_none());
            if code == "unsupported_version" {
                assert_eq!(value["id"], "test");
            }
        }
    }
}
