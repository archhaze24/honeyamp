//! Run guest code on a dedicated worker. Host calls return to the existing
//! event pump, which can still handle playback and UI while a guest waits.

pub(super) mod notifications;

use std::{
    sync::mpsc::SyncSender,
    time::{Duration, Instant},
};

use gpui::{App, AppContext};
use honeyamp_core::command::Command;
use honeyamp_plugins::registry::Installed;
use honeyamp_plugins::{Host, Registry, source};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;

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
                #[serde(default)]
                base64: bool,
            }
            let Get { host, path, base64 } = serde_json::from_value(params).map_err(|_| "invalid HTTPS request")?;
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
            if base64 {
                use base64::{Engine, engine::general_purpose::STANDARD};
                return Ok(json!({"base64": STANDARD.encode(bytes)}));
            }
            let text = String::from_utf8(bytes).map_err(|_| "expected a UTF-8 response")?;
            return Ok(json!({"text":text}));
        }
        let (method, params) = match method {
            "player.state"
            | "events.read"
            | "queue.list"
            | "library.albums"
            | "library.tracks"
            | "playlists.list"
            | "playlists.get"
            | "playlists.create"
            | "playlists.rename"
            | "playlists.replace"
            | "playlists.splice"
            | "playlists.set_cover"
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

fn open_registry() -> Result<Registry, String> {
    let dir = honeyamp_core::paths::data_dir().ok_or("No user profile.")?;
    Registry::open(&dir.join("plugins.sqlite")).map_err(|e| e.to_string())
}

/// Browsing a source must never mutate playback or the user's library, even
/// when the plugin has broader permissions for explicit actions.
struct BrowseHost(PlayerHost);

impl Host for BrowseHost {
    fn deadline(&self) -> Option<Instant> {
        self.0.deadline()
    }
    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        match method {
            "library.tracks" | "library.albums" | "playlists.list" | "playlists.get" | "http.get" => {
                self.0.call(method, params)
            }
            _ => Err("operation unavailable during source browsing".into()),
        }
    }
}

fn source_call(registry: &Registry, method: &str, input: Value, host: PlayerHost) -> Answer {
    let invalid = |e| ApiError::new("source_unavailable", e);
    let id = registry
        .selections()
        .map_err(|e| invalid(e.to_string()))?
        .remove(source::SOURCE)
        .ok_or_else(|| invalid("No music source selected.".to_owned()))?;
    let item = registry.get(&id).map_err(|e| invalid(e.to_string()))?;
    let token = item.digest.iter().map(|b| format!("{b:02x}")).collect::<String>();
    let req = if method == "describe" {
        super::no_params(input)?;
        source::Request::Describe
    } else {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Input {
            source: String,
            params: Value,
        }
        let input: Input = params(input)?;
        if input.source != token {
            return Err(invalid("Music source changed.".to_owned()));
        }
        let interface = if method == "resolve" { source::PLAYBACK } else { source::SOURCE };
        source::Request::parse(interface, method, input.params).map_err(ApiError::invalid)?
    };
    let reply = registry.invoke_source(&id, item.digest, &req, &mut BrowseHost(host)).map_err(invalid)?;
    Ok(json!({"source":token,"plugin":id,"result":reply}))
}

fn run(method: &str, input: Value, host: PlayerHost) -> Answer {
    let path = honeyamp_core::paths::data_dir()
        .ok_or_else(|| ApiError::new("unavailable", "No user profile."))?
        .join("plugins.sqlite");
    let registry = Registry::open(&path).map_err(|e| ApiError::new("plugin_error", e))?;
    dispatch(&registry, method, input, host)
}

fn dispatch(registry: &Registry, method: &str, input: Value, mut host: PlayerHost) -> Answer {
    if let Some(method) = method.strip_prefix("source.") {
        return source_call(registry, method, input, host);
    }
    if method == "plugins.list" {
        return super::queries::page(
            registry.list().map_err(|e| ApiError::new("plugin_error", e))?.into_iter(),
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

/// Cache discovery metadata only. Every invocation checks live grants in the registry.
#[derive(Default)]
struct Directory {
    actions: Vec<(String, String, String)>,
    transport: Option<String>,
    source: Option<SourceId>,
    approved: BTreeMap<String, [u8; 32]>,
    running: usize,
    pending: std::collections::VecDeque<(Command, Instant)>,
}
impl gpui::Global for Directory {}

const TRANSPORT: &str = "honeyamp.transport";

pub(crate) fn set_directory(list: &[Installed], selected: &BTreeMap<String, String>, cx: &mut App) {
    notifications::sync(list, cx);
    let grants = list.iter().filter(|e| e.enabled).map(|e| (e.manifest.id.clone(), e.digest)).collect();
    crate::player::with(cx, |p, _| p.source_request(honeyamp_core::player::Request::StreamGrants(grants)));
    let directory = cx.default_global::<Directory>();
    directory.approved = list.iter().filter(|e| e.enabled).map(|e| (e.manifest.id.clone(), e.digest)).collect();
    directory.actions.clear();
    directory.transport = None;
    let previous = directory.source.take();
    for entry in list.iter().filter(|e| e.enabled) {
        let manifest = &entry.manifest;
        if selected.get(source::SOURCE) == Some(&manifest.id)
            && manifest.provides.get(source::SOURCE).is_some_and(|v| v.major == 1 && v.pre.is_empty())
        {
            directory.source = Some((manifest.id.clone(), entry.digest));
        }
        if selected.get(TRANSPORT) == Some(&manifest.id)
            && manifest.provides.get(TRANSPORT).is_some_and(|v| v.major == 1 && v.pre.is_empty())
        {
            directory.transport = Some(manifest.id.clone());
        }
        directory.actions.extend(manifest.actions.iter().map(|(id, action)| {
            (format!("plugin {} {id}", manifest.id), action.label.clone(), action.description.clone())
        }));
    }
    if directory.source != previous {
        cx.defer(|cx| {
            if let Some(window) = app::main_window(cx) {
                let _ = window.update(cx, |main, window, cx| main.sync_source(window, cx));
            }
        });
    }
}

pub(crate) type SourceId = (String, [u8; 32]);

pub(crate) fn stream_available(item: &honeyamp_core::net::playback::Remote, cx: &App) -> bool {
    crate::main_window::setup::plugin_network(cx).allowed()
        && cx.try_global::<Directory>().is_some_and(|d| d.approved.get(&item.provider) == Some(&item.digest))
}

/// Resolve only bare IDs and entries from an earlier package. Normal playlist
/// playback leaves URLs to the decoder and does no work per track over the network.
pub(crate) fn playlist_resolver(
    cx: &App,
) -> impl FnOnce(Vec<honeyamp_core::store::PlaylistTrack>) -> Option<Vec<honeyamp_core::store::PlaylistTrack>> + Send + 'static
{
    use honeyamp_core::{net::playback::Remote, store::PlaylistTrack};
    let mut host = BrowseHost(PlayerHost {
        online: crate::main_window::setup::plugin_network(cx),
        events: app::state(cx).events.clone(),
        started: Instant::now(),
    });
    let enabled = cx.try_global::<Directory>().map(|dir| dir.approved.clone()).unwrap_or_default();
    move |mut tracks| {
        let mut registry = None;
        let mut resolved = BTreeMap::new();
        for entry in &mut tracks {
            let (provider, id) = match entry {
                PlaylistTrack::Local(_) => continue,
                PlaylistTrack::Stream(item) if enabled.get(&item.provider) == Some(&item.digest) => continue,
                PlaylistTrack::Stream(item) => (item.provider.clone(), item.id.clone()),
                PlaylistTrack::Provider { provider, id } => (provider.clone(), id.clone()),
            };
            let digest = *enabled.get(&provider)?;
            let key = (provider.clone(), id.clone());
            if let Some(item) = resolved.get(&key) {
                *entry = Clone::clone(item);
                continue;
            }
            if host.0.started.elapsed() >= Duration::from_secs(6) {
                return None;
            }
            if registry.is_none() {
                registry = Some(open_registry().ok()?);
            }
            *entry = match registry.as_ref()?.resolve_queued(&provider, digest, &id, &mut host).ok()? {
                source::Playback::Local { track_key } => PlaylistTrack::Local(track_key.parse().ok()?),
                source::Playback::Remote { stream } => {
                    PlaylistTrack::Stream(Remote::new(provider, digest, id, &stream).into())
                }
            };
            resolved.insert(key, entry.clone());
        }
        Some(tracks)
    }
}

pub(crate) fn selected_source(cx: &App) -> Option<SourceId> {
    cx.try_global::<Directory>()?.source.clone()
}

pub(crate) fn source_job(
    (id, digest): SourceId,
    req: source::Request,
    cx: &App,
) -> impl FnOnce() -> Result<source::Reply, String> + Send + 'static {
    let mut host = BrowseHost(PlayerHost {
        online: crate::main_window::setup::plugin_network(cx),
        events: app::state(cx).events.clone(),
        started: Instant::now(),
    });
    move || open_registry()?.invoke_source(&id, digest, &req, &mut host)
}

pub(crate) fn load_directory(cx: &mut App) {
    let job = cx.background_spawn(async move {
        let registry = open_registry().ok()?;
        Some((registry.list().ok()?, registry.selections().ok()?))
    });
    cx.spawn(async move |cx| {
        if let Some((list, selections)) = job.await {
            cx.update(|cx| {
                if cx.try_global::<Directory>().is_none() {
                    set_directory(&list, &selections, cx)
                }
            });
        }
    })
    .detach();
}

pub(crate) fn plugin_actions(cx: &App) -> Vec<(String, String, String)> {
    cx.try_global::<Directory>().map(|d| d.actions.clone()).unwrap_or_default()
}

pub(crate) fn plugin_action(id: &str, action: &str, cx: &mut App) -> Result<(), String> {
    let mut host = PlayerHost {
        online: crate::main_window::setup::plugin_network(cx),
        events: app::state(cx).events.clone(),
        started: Instant::now(),
    };
    let directory = cx.default_global::<Directory>();
    if directory.running >= 8 {
        return Err("Too many plugin actions in progress.".into());
    }
    directory.running += 1;
    let (id, action) = (id.to_owned(), action.to_owned());
    let label = id.clone();
    let (tx, rx) = async_channel::bounded(1);
    if let Err(e) = std::thread::Builder::new().name("ha-action".into()).spawn(move || {
        let result = open_registry().and_then(|registry| registry.invoke_action(&id, &action, &mut host));
        let _ = tx.try_send(result);
    }) {
        directory.running -= 1;
        return Err(e.to_string());
    }
    cx.spawn(async move |cx| {
        let result = rx.recv().await.unwrap_or_else(|_| Err("Plugin stopped.".into()));
        cx.update(|cx| {
            cx.default_global::<Directory>().running -= 1;
            if let Some(window) = app::main_window(cx) {
                let _ = window.update(cx, |main, w, cx| {
                    let message = match &result {
                        Ok(v) => v["message"].as_str(),
                        Err(e) => Some(e.as_str()),
                    };
                    if let Some(message) = message {
                        let text = message.chars().filter(|c| !c.is_control()).take(180).collect::<String>();
                        let text = format!("{label} · {text}");
                        if result.is_err() { main.notify_error(text, cx) } else { main.notify_user(text, w, cx) }
                    }
                });
            }
        });
    })
    .detach();
    Ok(())
}

// The guest proposes one replacement. It cannot change playback itself here,
// so failures (including timeouts) cannot cause a second skip.
struct Transport(Instant);
impl Host for Transport {
    fn deadline(&self) -> Option<Instant> {
        Some(self.0)
    }
    fn call(&mut self, _: &str, _: Value) -> Result<Value, String> {
        Err("Transport decisions cannot call the player.".into())
    }
}

fn replacement(value: &Value) -> Option<Command> {
    Some(match value.get("command")?.as_str()? {
        "next" => Command::Next,
        "previous" => Command::Previous,
        "next-album" => Command::NextAlbum,
        "previous-album" => Command::PreviousAlbum,
        _ => return None,
    })
}

pub(crate) fn intercept_transport(command: &Command, origin: crate::dispatch::Origin, cx: &mut App) -> bool {
    if origin == crate::dispatch::Origin::Remote
        || !matches!(command, Command::Next | Command::Previous)
        || cx.try_global::<Directory>().is_none_or(|d| d.transport.is_none())
    {
        return false;
    }
    let directory = cx.default_global::<Directory>();
    directory.pending.push_back((command.clone(), Instant::now() + Duration::from_millis(350)));
    if directory.pending.len() > 1 {
        return true;
    }
    decide_transport(cx);
    true
}

fn decide_transport(cx: &mut App) {
    let dir = cx.global::<Directory>();
    let Some((command, until)) = dir.pending.front() else { return };
    let name = command.name();
    let selected = dir.transport.clone();
    let until = *until;
    let timer = cx.background_executor().timer(until.saturating_duration_since(Instant::now()));
    let job = cx.background_spawn(async move {
        if Instant::now() >= until {
            return None;
        }
        let registry = open_registry().ok()?;
        let reply =
            registry.invoke_selected(TRANSPORT, "resolve", json!({"command":name}), &mut Transport(until)).ok()??;
        replacement(&reply)
    });
    cx.spawn(async move |cx| {
        let proposed = match futures_util::future::select(job, timer).await {
            futures_util::future::Either::Left((result, _)) => result,
            _ => None,
        };
        cx.update(|cx| {
            let directory = cx.default_global::<Directory>();
            let Some((original, _)) = directory.pending.pop_front() else { return };
            let chosen = proposed
                .filter(|_| selected.is_some() && selected == directory.transport && Instant::now() < until)
                .unwrap_or(original);
            if let Ok(command) = crate::player::PlayerCommand::new(chosen) {
                let result = crate::player::with(cx, |p, cx| p.run(command, cx));
                if let Err(e) = result
                    && let Some(window) = app::main_window(cx)
                {
                    let _ = window.update(cx, |main, _, cx| main.notify_error(e.to_string(), cx));
                }
            }
            decide_transport(cx);
        })
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::*;
    fn host() -> PlayerHost {
        PlayerHost { events: async_channel::bounded(1).0, started: Instant::now(), online: Default::default() }
    }

    #[test]
    fn browsing_cannot_change_playback_or_playlists_even_with_a_live_player() {
        let (events, rx) = async_channel::bounded(1);
        let mut browse = BrowseHost(PlayerHost { events, ..host() });
        for method in ["playback.next", "playlists.delete", "playlists.set_cover", "command.run", "plugins.call"] {
            assert_eq!(browse.call(method, json!({})).unwrap_err(), "operation unavailable during source browsing");
        }
        assert!(rx.is_empty());
        assert!(browse.call("http.get", json!({"host":"example.org","path":"//other"})).is_err());
        assert!(browse.call("http.get", json!({"host":"example.org","path":"/"})).is_err());
        browse.0.started -= Duration::from_secs(8);
        assert!(browse.deadline().unwrap() < Instant::now());
        assert_eq!(browse.call("library.tracks", json!({})).unwrap_err(), "plugin deadline exceeded");
    }

    #[test]
    fn transport_calls_use_fixed_commands_and_forward_player_errors() {
        let (events, rx) = async_channel::bounded(1);
        let mut player = PlayerHost { events, ..host() };
        let worker = std::thread::spawn(move || {
            for command in ["pause", "play", "next", "previous", "play-pause"] {
                let AppEvent::Remote { request: Request::Api(text), reply } = rx.recv_blocking().unwrap() else {
                    panic!()
                };
                assert_eq!(
                    serde_json::from_str::<Value>(&text).unwrap(),
                    json!({"api":1,"method":"command.run","params":{"command":command}})
                );
                let response =
                    if command == "next" { json!({"error":{"message":"empty queue"}}) } else { json!({"result":true}) };
                reply.send(Reply::Ok(Some(response.to_string()))).unwrap();
            }
        });
        assert!(player.call("command.run", json!({})).is_err());
        for method in ["pause", "play", "next", "previous", "toggle"] {
            let result = player.call(&format!("playback.{method}"), json!({"command":"quit"}));
            if method == "next" {
                assert_eq!(result.unwrap_err(), "empty queue")
            } else {
                assert_eq!(result.unwrap(), true)
            }
        }
        worker.join().unwrap();
        assert_eq!(player.call("player.state", json!({})).unwrap_err(), "player unavailable");
    }

    #[test]
    fn music_api_checks_selection_and_digest_and_omits_temporary_urls() {
        use honeyamp_plugins::{Manifest, Package};
        let mut db = Registry::open(":memory:".as_ref()).unwrap();
        let reply=json!({"result":{"stream":{"url":"https://audio.example.org/song.wav?temporary=1","title":"Day","artist":"Sky","album":"Blue","duration_ms":1000,"extension":"wav"}}}).to_string();
        let wasm = wat::parse_str(format!(
            r#"(module (memory (export "memory") 1)
            (data (i32.const 0) {reply:?})
            (func (export "honeyamp_alloc") (param i32) (result i32) i32.const 1024)
            (func (export "honeyamp_call") (param i32 i32) (result i64) i64.const {}))"#,
            reply.len()
        ))
        .unwrap();
        let manifest = json!({"api":1,"id":"music","name":"Music","version":"1.0.0","runtime":"wasm",
            "provides":{"honeyamp.music-source":"1.0.0","honeyamp.playback":"1.0.0"},
            "permissions":[{"network":"audio.example.org"}]});
        let package = Package::build(&Manifest::parse(manifest.to_string().as_bytes()).unwrap(), &wasm).unwrap();
        db.install(&package, "local").unwrap();
        let list = dispatch(&db, "plugins.list", json!({"query":"MUS"}), host()).unwrap();
        assert_eq!(list["items"][0]["enabled"], false);
        assert!(dispatch(&db, "plugins.call", json!({"id":"music","method":"test"}), host()).is_err());
        assert!(dispatch(&db, "source.describe", json!({}), host()).is_err());
        db.approve("music", package.digest()).unwrap();
        db.select(source::SOURCE, Some("music")).unwrap();
        let digest = package.digest().iter().map(|b| format!("{b:02x}")).collect::<String>();
        let mut input = json!({"source":"stale","params":{"id":"song"}});
        assert_eq!(dispatch(&db, "source.resolve", input.clone(), host()).unwrap_err().code, "source_unavailable");
        input["source"] = json!(digest);
        let result = dispatch(&db, "source.resolve", input.clone(), host()).unwrap();
        assert_eq!(result["result"]["stream"]["title"], "Day");
        assert!(result["result"]["stream"].get("url").is_none());
        assert!(!result.to_string().contains("temporary"));
        db.revoke("music").unwrap();
        assert!(dispatch(&db, "source.resolve", input, host()).is_err());
    }

    #[test]
    fn overrides_are_limited_to_track_and_album_navigation() {
        assert_eq!(replacement(&json!({"command":"next-album"})), Some(Command::NextAlbum));
        for other in ["quit", "plugin test run", "delete", "network on", "pause"] {
            assert!(replacement(&json!({"command":other})).is_none());
        }
    }
}
