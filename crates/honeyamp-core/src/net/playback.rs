//! Remote queue entries persist provider IDs and metadata. Resolve fresh URLs
//! on decoder workers, outside the UI, player loop and audio callback.
use super::{Gate, plugin_http, stream::StreamReader};
use crate::queue::Track;
use honeyamp_audio::{MediaSource, StreamSource};
use honeyamp_library::{AlbumKey, TrackKey};
use honeyamp_plugins::{
    Host, Registry,
    source::{Playback, Stream, StreamMetadata},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    io,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

/// A provider item pinned to the package whose grants the user approved.
#[derive(Clone, Debug, Eq, PartialEq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Remote {
    /// Stable plugin ID.
    pub provider: String,
    /// Digest of the approved package.
    pub digest: [u8; 32],
    /// Opaque provider track ID.
    pub id: String,
    /// Display title.
    pub title: String,
    /// Display artist.
    pub artist: String,
    /// Display album.
    pub album: String,
    /// Duration in milliseconds.
    pub duration_ms: u64,
    pub(crate) extension: String,
}

impl Remote {
    /// Capture display fields only. URLs may expire or contain credentials.
    pub fn new(provider: String, digest: [u8; 32], id: String, stream: &Stream) -> Self {
        Self::from_metadata(provider, digest, id, stream.into())
    }

    /// The decoder resolves the URL and checks its host when opening this entry.
    pub fn from_metadata(provider: String, digest: [u8; 32], id: String, stream: StreamMetadata) -> Self {
        Self {
            provider,
            digest,
            id,
            title: stream.title,
            artist: stream.artist,
            album: stream.album,
            duration_ms: stream.duration_ms,
            extension: stream.extension,
        }
    }

    pub(crate) fn key(&self) -> TrackKey {
        TrackKey::from_source(&self.provider, &self.id)
    }

    pub(crate) fn album_key(&self) -> AlbumKey {
        AlbumKey::from_source(&self.provider, &self.artist, &self.album)
    }

    /// Build a session-safe queue entry without an audio file path.
    pub fn queued(self: Arc<Self>) -> Track {
        Track {
            key: self.key().to_string(),
            album_key: self.album_key().to_string(),
            path: Default::default(),
            remote: Some(self),
        }
    }

    pub(crate) fn source(self: &Arc<Self>, gate: Option<Gate>) -> Arc<dyn StreamSource> {
        Arc::new(Source { item: self.clone(), gate })
    }
}

struct Source {
    item: Arc<Remote>,
    gate: Option<Gate>,
}

impl std::fmt::Debug for Source {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Stream").field("provider", &self.item.provider).finish_non_exhaustive()
    }
}

struct Resolver<'a> {
    allowed: &'a dyn Fn() -> bool,
    end: Instant,
}
impl Host for Resolver<'_> {
    fn deadline(&self) -> Option<Instant> {
        Some(self.end)
    }
    fn call(&mut self, method: &str, input: Value) -> Result<Value, String> {
        if method != "http.get" {
            return Err("only HTTPS lookups are available during stream resolution".into());
        }
        let host = input["host"].as_str().ok_or("missing host")?;
        let path = input["path"].as_str().ok_or("missing path")?;
        if !path.starts_with('/') || path.starts_with("//") || path.len() > 8192 {
            return Err("invalid path".into());
        }
        let body = plugin_http::fetch_for(
            &format!("https://{host}{path}"),
            host,
            256 * 1024,
            self.end.saturating_duration_since(Instant::now()),
            || (self.allowed)() && Instant::now() < self.end,
        )?;
        Ok(json!({"text":String::from_utf8(body).map_err(|_|"invalid UTF-8")?}))
    }
}

impl StreamSource for Source {
    fn check_access(&self) -> io::Result<()> {
        if self.gate.as_ref().is_some_and(Gate::is_on) { Ok(()) } else { Err(io::ErrorKind::PermissionDenied.into()) }
    }

    fn extension(&self) -> &str {
        &self.item.extension
    }
    fn open(&self) -> io::Result<Box<dyn MediaSource>> {
        self.open_cancellable(Arc::default())
    }
    fn open_cancellable(&self, cancelled: Arc<AtomicBool>) -> io::Result<Box<dyn MediaSource>> {
        let (url, allowed) = self.resolve(&cancelled)?;
        Ok(Box::new(StreamReader::open_cancellable(url, allowed, cancelled)?))
    }
}

type Access = Arc<dyn Fn() -> bool + Send + Sync>;

impl Source {
    fn resolve(&self, cancelled: &AtomicBool) -> io::Result<(String, Access)> {
        let denied = || io::Error::from(io::ErrorKind::PermissionDenied);
        let gate = self.gate.clone().ok_or_else(denied)?;
        let path = gate.registry.clone().ok_or_else(denied)?;
        let epoch = gate.switch.0.load(Ordering::Acquire);
        let online = move || gate.is_on() && gate.switch.0.load(Ordering::Acquire) == epoch;
        if !online() || cancelled.load(Ordering::Acquire) {
            return Err(denied());
        }
        let db = Registry::open(&path).map_err(|_| denied())?;
        let item = self.item.clone();
        let mut host = Resolver {
            allowed: &|| online() && !cancelled.load(Ordering::Acquire),
            end: Instant::now() + Duration::from_secs(6),
        };
        let Playback::Remote { stream } = db
            .resolve_queued(&item.provider, item.digest, &item.id, &mut host)
            .map_err(|_| io::Error::other("stream unavailable"))?
        else {
            return Err(denied());
        };
        if stream.extension != item.extension {
            return Err(io::Error::other("stream format changed"));
        }
        let domain = plugin_http::domain(&stream.url).map_err(|_| denied())?;
        let db = std::sync::Mutex::new(db);
        let allowed = Arc::new(move || {
            online() && db.lock().is_ok_and(|registry| registry.stream_allowed(&item.provider, item.digest, &domain))
        });
        Ok((stream.url, allowed))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::{NetworkSwitch, fixture::Fixtures};
    use honeyamp_plugins::{Manifest, Package};

    #[test]
    fn queued_item_resolves_a_new_url_and_loses_access_on_revocation() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("plugins.sqlite");
        let mut registry = Registry::open(&path).unwrap();
        let reply=json!({"result":{"stream":{"url":"https://audio.example.org/new.wav","artist":"Sky","album":"Blue","title":"Day","extension":"wav","duration_ms":1000}}}).to_string();
        let module = wat::parse_str(format!(
            r#"(module
            (memory (export "memory") 1)
            (data (i32.const 0) {reply:?})
            (func (export "honeyamp_alloc") (param i32) (result i32) i32.const 1024)
            (func (export "honeyamp_call") (param i32 i32) (result i64) i64.const {}))"#,
            reply.len()
        ))
        .unwrap();
        let manifest=Manifest::parse(br#"{"api":1,"id":"music","name":"Music","version":"1.0.0","runtime":"wasm","provides":{"honeyamp.music-source":"1.0.0","honeyamp.playback":"1.0.0"},"permissions":[{"network":"audio.example.org"}]}"#).unwrap();
        let package = Package::build(&manifest, &module).unwrap();
        registry.install(&package, "local").unwrap();
        registry.approve("music", package.digest()).unwrap();
        let switch = NetworkSwitch::new(true);
        let gate = Gate::unspaced(Arc::new(Fixtures::default()), switch.clone()).with_registry(Some(path));
        let item = Remote::new(
            "music".into(),
            package.digest(),
            "track".into(),
            &Stream {
                url: "https://audio.example.org/old.wav".into(),
                artist: "Sky".into(),
                title: "Day".into(),
                album: "Blue".into(),
                duration_ms: 1000,
                extension: "wav".into(),
            },
        );
        let source = Source { item: Arc::new(item), gate: Some(gate) };
        let (url, allowed) = source.resolve(&AtomicBool::new(false)).unwrap();
        assert_eq!(url, "https://audio.example.org/new.wav");
        assert!(allowed());
        switch.set(false);
        switch.set(true);
        assert!(!allowed());
        let (_, allowed) = source.resolve(&AtomicBool::new(false)).unwrap();
        registry.revoke("music").unwrap();
        assert!(!allowed());
        assert!(source.resolve(&AtomicBool::new(false)).is_err());
    }
}
