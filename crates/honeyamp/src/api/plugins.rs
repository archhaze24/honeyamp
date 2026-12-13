//! Run guest code on a dedicated worker. Host calls return to the existing
//! event pump, which can still handle playback and UI while a guest waits.

use std::{
    sync::mpsc::SyncSender,
    time::{Duration, Instant},
};

use gpui::App;
use honeyamp_plugins::{Host, Registry};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{Answer, ApiError, params, reply};
use crate::{
    app::{self, AppEvent},
    instance::{Reply, Request},
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Call {
    id: String,
    method: String,
    #[serde(default = "super::empty")]
    params: Value,
}

struct PlayerHost {
    events: async_channel::Sender<AppEvent>,
    started: Instant,
    online: crate::main_window::setup::Online,
}

impl Host for PlayerHost {
    fn deadline(&self) -> Option<Instant> {
        Some(self.started + Duration::from_secs(7))
    }

    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        if self.started.elapsed() >= Duration::from_secs(6) {
            return Err("plugin deadline exceeded".into());
        }
        if method == "http.get" {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Get {
                host: String,
                path: String,
            }
            let Get { host, path } = serde_json::from_value(params).map_err(|_| "invalid HTTPS request")?;
            if !path.starts_with('/') || path.starts_with("//") || path.len() > 8192 {
                return Err("invalid request path".into());
            }
            let end = self.started + Duration::from_secs(6);
            let bytes = honeyamp_core::net::plugin_http::fetch_for(
                &format!("https://{host}{path}"),
                &host,
                256 * 1024,
                end.saturating_duration_since(Instant::now()),
                || self.online.allowed() && Instant::now() < end,
            )?;
            let text = String::from_utf8(bytes).map_err(|_| "expected a UTF-8 response")?;
            return Ok(json!({"text":text}));
        }
        let (method, params) = match method {
            "player.state" | "events.read" | "queue.list" | "library.albums" | "library.tracks" | "playlists.list"
            | "playlists.get" | "playlists.create" | "playlists.rename" | "playlists.replace" | "playlists.splice"
            | "playlists.delete" => (method, params),
            "playback.pause" | "playback.play" | "playback.next" | "playback.previous" | "playback.toggle" => {
                let command = match method {
                    "playback.pause" => "pause",
                    "playback.play" => "play",
                    "playback.next" => "next",
                    "playback.previous" => "previous",
                    _ => "play-pause",
                };
                ("command.run", json!({"command":command}))
            }
            _ => return Err("unsupported host method".into()),
        };
        let request = Request::Api(json!({"api":1,"method":method,"params":params}).to_string());
        match app::ask_app(&self.events, request) {
            Reply::Ok(Some(text)) => {
                let mut value: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
                if let Some(result) = value.get_mut("result") {
                    Ok(result.take())
                } else {
                    Err(value["error"]["message"].as_str().unwrap_or("host call failed").to_owned())
                }
            }
            _ => Err("player unavailable".into()),
        }
    }
}

pub(super) fn review(input: Value, cx: &mut App) -> Answer {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct File {
        path: std::path::PathBuf,
    }
    let file: File = params(input)?;
    if !file.path.is_absolute() || file.path.extension().is_none_or(|ext| ext != "hamp") {
        return Err(ApiError::invalid("Expected an absolute path to a .hamp file."));
    }
    app::show_main_window(cx).map_err(|e| ApiError::new("unavailable", e))?;
    let opened = app::main_window(cx).is_some_and(|handle| {
        handle.update(cx, |view, window, cx| view.review_local_file(file.path, window, cx)).unwrap_or(false)
    });
    if opened { Ok(json!({"accepted":true})) } else { Err(ApiError::new("busy", "Close settings or setup first.")) }
}

fn run(method: &str, input: Value, mut host: PlayerHost) -> Answer {
    let path = honeyamp_core::paths::data_dir()
        .ok_or_else(|| ApiError::new("unavailable", "No user profile."))?
        .join("plugins.sqlite");
    let error = |e| ApiError::new("plugin_error", e);
    let registry = Registry::open(&path).map_err(error)?;
    if method == "plugins.list" {
        return super::queries::page(
            registry.list().map_err(error)?.into_iter(),
            input,
            |p, q| p.manifest.id.to_lowercase().contains(q) || p.manifest.name.to_lowercase().contains(q),
            |p| json!({"manifest":p.manifest,"enabled":p.enabled,"source":p.source,"rollback":p.rollback}),
        );
    }
    let call: Call = params(input)?;
    registry.invoke(&call.id, &call.method, call.params, &mut host).map_err(|e| ApiError::new("plugin_error", e))
}

pub(super) fn answer(id: Value, method: String, input: Value, sender: SyncSender<Reply>, cx: &App) {
    let host = PlayerHost {
        online: crate::main_window::setup::plugin_network(cx),
        events: app::state(cx).events.clone(),
        started: Instant::now(),
    };
    let worker = sender.clone();
    let request_id = id.clone();
    if let Err(error) = std::thread::Builder::new().name("ha-plugin".into()).spawn(move || {
        let _ = worker.send(reply(&request_id, run(&method, input, host)));
    }) {
        let _ = sender.send(reply(&id, Err(ApiError::new("unavailable", error))));
    }
}
