//! Music source and playback interfaces, version 1. IDs and cursors
//! belong to the selected provider. Discard both when the selection changes.

use std::{collections::BTreeSet, fmt};

pub use honeyamp_plugin_sdk::{offline, page, page::Kind, search_actions};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::settings::valid_text;

pub mod playlist;
#[cfg(test)]
mod presentation_tests;

pub const SOURCE: &str = "honeyamp.music-source";
pub const PLAYBACK: &str = "honeyamp.playback";
pub const OFFLINE: &str = "honeyamp.offline";
pub const PLAYBACK_EVENTS: &str = "honeyamp.playback-events";
pub const RADIO: &str = "honeyamp.radio";
pub const MAX_ITEMS: usize = 100;

/// These calls go to the plugin that owns the track or station, even after
/// the listener switches music sources. There is no separate provider choice.
pub fn follows_stream(interface: &str) -> bool {
    matches!(interface, PLAYBACK | PLAYBACK_EVENTS | RADIO | OFFLINE)
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize)]
#[serde(rename_all = "lowercase", deny_unknown_fields)]
pub enum Request {
    Describe,
    Browse { tab: String, cursor: Option<String> },
    Detail { id: String, cursor: Option<String> },
    Search { query: String, cursor: Option<String> },
    Submit { id: String, fields: std::collections::BTreeMap<String, String>, cursor: Option<String> },
    Resolve { id: String },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(untagged)]
pub enum Reply {
    Descriptor(Descriptor),
    Page(Box<Page>),
    Playback(Playback),
}

impl Reply {
    pub fn into_value(self) -> Value {
        json!(self)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Descriptor {
    pub name: String,
    pub icon: Option<Icon>,
    pub tabs: Vec<Tab>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub roles: std::collections::BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub playlists_detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub saved_playlists_link: Option<String>,
    /// The current service session can add a track from player-owned listening history.
    #[serde(default, skip_serializing)]
    pub playlist_add_for_recent: bool,
    /// The listener can explicitly open a station from a track, independent of Play.
    #[serde(default, skip_serializing)]
    pub track_radio: bool,
    pub search: bool,
    #[serde(default, skip_serializing_if = "search_actions::Overrides::is_empty")]
    pub search_actions: search_actions::Overrides,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collection_query: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release_separator: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub external_service: Option<String>,
}

impl Descriptor {
    /// An action removed from a package must not disable browsing or the other
    /// shortcut. Recheck the selected item's own filter at activation time.
    pub(crate) fn retain_item_actions(&mut self, declared: impl Fn(&str) -> bool) {
        self.search_actions.0.retain_mut(|rule| {
            for slot in [&mut rule.primary, &mut rule.secondary] {
                if matches!(slot, Some(search_actions::Action::Item(id)) if !declared(id)) {
                    *slot = None;
                }
            }
            rule.primary.is_some() || rule.secondary.is_some()
        });
    }

    pub fn release_id(&self, artist: &str, album: &str) -> Option<String> {
        let separator = self.release_separator.as_deref()?;
        let id = format!("{artist}{separator}{album}");
        valid_text(&id, 256).then_some(id)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Icon {
    Music,
    Disc,
    Radio,
    Cloud,
    Folder,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tab {
    pub id: String,
    pub title: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Category {
    pub prefix: String,
    pub title: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Heading {
    pub title: String,
    pub subtitle: Option<String>,
    #[serde(skip_serializing)]
    pub artwork: Option<ArtworkUrl>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Page {
    /// Optional presentation for the same ordered set of items and actions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub components: Option<page::Composition>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub prefetch_albums: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recent_title: Option<String>,
    /// Ordered occurrences. A playlist may contain the same track more than once.
    pub items: Vec<Item>,
    pub next_cursor: Option<String>,
    /// Omit this on existing pages to keep the original list presentation.
    #[serde(default, skip_serializing_if = "Layout::is_rows")]
    pub layout: Layout,
    /// Suggest compact columns for a standalone track list. The listener can override this.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub track_columns: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sections: Vec<Section>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<Tab>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub heading: Option<Heading>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subject: Option<Box<Item>>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub action_labels: std::collections::BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub liked_collection: bool,
    /// Ordered collection IDs. Metadata can be fetched in batches after playback starts.
    #[serde(default, skip_serializing)]
    pub queue_ids: Vec<String>,
    /// The provider allows adding any playable track in this live list to a service playlist.
    #[serde(default, skip_serializing)]
    pub playlist_add_for_queue_ids: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub categories: Vec<Category>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selected_category: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub form: Option<Form>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Form {
    pub id: String,
    pub title: String,
    pub fields: Vec<Field>,
    pub submit: String,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Field {
    pub id: String,
    pub label: String,
}

impl Form {
    fn valid(&self) -> bool {
        let mut ids = BTreeSet::new();
        valid_context(&self.id)
            && valid_text(&self.title, 128)
            && valid_text(&self.submit, 64)
            && (1..=6).contains(&self.fields.len())
            && self.fields.iter().all(|f| valid_context(&f.id) && valid_text(&f.label, 128) && ids.insert(&f.id))
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Section {
    pub title: String,
    pub start: usize,
    pub layout: Layout,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub liked_collection: bool,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Layout {
    #[default]
    Rows,
    Grid,
}

impl Layout {
    fn is_rows(&self) -> bool {
        *self == Self::Rows
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Item {
    /// Optional queue metadata, never included in disk previews or action payloads.
    #[serde(skip_serializing)]
    pub queue_metadata: Option<Box<StreamMetadata>>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub explicit: bool,
    pub id: String,
    pub kind: Kind,
    pub title: String,
    pub subtitle: Option<String>,
    pub duration_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disc: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub number: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rank: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub artist_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub album_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub liked: Option<bool>,
    /// An omitted filter keeps all declared item actions. An empty one hides them all.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub actions: Option<Vec<String>>,
    /// Optional thumbnail for display in the player. Keep signed URLs out of API replies.
    #[serde(skip_serializing)]
    pub artwork: Option<ArtworkUrl>,
    #[serde(default)]
    pub open: bool,
    #[serde(default)]
    pub play: bool,
    /// Start a radio queue only when the listener plays this track directly.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub radio_cursor: Option<String>,
    /// Page-scoped service permissions. Never persist them or forward them to unrelated actions.
    #[serde(skip_serializing)]
    pub playlist_edit: Option<Box<playlist::Edits>>,
    /// Opaque, non-secret reference to this occurrence, never saved in a playlist.
    #[serde(skip_serializing)]
    pub event_context: Option<String>,
}

fn valid_actions(actions: &[String]) -> bool {
    actions.len() <= 64 && actions.iter().all(|id| crate::manifest::identifier(id))
}

impl Item {
    /// This filter can only narrow the actions declared in the manifest.
    pub fn allows_action(&self, action: &str) -> bool {
        self.actions.as_ref().is_none_or(|ids| ids.iter().any(|id| id == action))
    }

    pub fn apply_state(&mut self, state: &ItemState) {
        self.liked = Some(state.liked);
        self.actions = Some(state.actions.clone());
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ItemState {
    pub liked: bool,
    pub actions: Vec<String>,
}

impl ItemState {
    pub fn parse(value: &Value) -> Option<Self> {
        if !value.is_object() {
            return None;
        }
        let state: Self = serde_json::from_value(value.clone()).ok()?;
        valid_actions(&state.actions).then_some(state)
    }
}

/// An item action can name the tabs whose first page or continuations changed.
/// This is a hint, never a request to navigate to a guest-supplied ID.
pub fn refresh_tabs(value: &Value) -> Option<Vec<&str>> {
    let ids = value.as_array().filter(|v| (1..=12).contains(&v.len()))?;
    ids.iter().map(|id| id.as_str().filter(|s| valid_text(s, 64))).collect()
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RadioPage {
    pub items: Vec<RadioTrack>,
    pub next_cursor: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RadioTrack {
    pub id: String,
    pub stream: StreamMetadata,
    pub event_context: Option<String>,
}

fn valid_context(value: &str) -> bool {
    (1..=128).contains(&value.len()) && value.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

pub(crate) fn radio_reply(value: Value, cursor: &str) -> Result<RadioPage, String> {
    let error = "invalid radio page";
    if value["items"].as_array().is_none_or(|rows| rows.len() > 20) {
        return Err(error.into());
    }
    let page: RadioPage = serde_json::from_value(value).map_err(|_| error)?;
    if page.items.iter().any(|row| {
        !valid_text(&row.id, 256)
            || !row.stream.valid()
            || row.event_context.as_deref().is_some_and(|s| !valid_context(s))
    }) || page.next_cursor.as_deref().is_some_and(|s| s == cursor || page.items.is_empty() || !valid_text(s, 1024))
    {
        return Err(error.into());
    }
    Ok(page)
}

#[derive(Clone, Eq, PartialEq, Hash, Deserialize)]
#[serde(transparent)]
pub struct ArtworkUrl(String);

impl fmt::Debug for ArtworkUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ArtworkUrl(..)")
    }
}

impl ArtworkUrl {
    fn valid(&self) -> bool {
        self.0.len() <= 8192 && crate::catalog::download_url(&self.0)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Only the selected, approved source may initiate automatic thumbnail requests.
    pub fn allowed(&self, registry: &crate::Registry, id: &str, digest: [u8; 32]) -> bool {
        if !self.valid() {
            return false;
        }
        let host = self.0["https://".len()..].split('/').next().unwrap_or_default();
        registry.selections().is_ok_and(|selected| selected.get(SOURCE).is_some_and(|s| s == id))
            && registry.get(id).is_ok_and(|item| {
                item.enabled
                    && item.digest == digest
                    && item.manifest.permissions.contains(&crate::Permission::Network(host.to_owned()))
            })
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum Playback {
    /// The provider has no playable copy of this entry.
    Unavailable {
        unavailable: bool,
    },
    /// The host must look up this key in its current library before playing.
    Local {
        track_key: String,
    },
    Remote {
        stream: Box<Stream>,
    },
}

/// Playlist lookups return display data without creating temporary stream URLs.
#[derive(Clone, Debug, Eq, PartialEq, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum TrackMetadata {
    Local { track_key: String },
    Remote { stream: Box<StreamMetadata> },
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StreamMetadata {
    pub liked: Option<bool>,
    pub actions: Option<Vec<String>>,
    #[serde(skip_serializing)]
    pub artwork: Option<ArtworkUrl>,
    pub artist_id: Option<String>,
    pub album_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub album_artist: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub genre: Option<String>,
    pub bitrate_kbps: Option<u32>,
    pub year: Option<u16>,
    pub disc: Option<u16>,
    pub number: Option<u16>,
    /// Fetch one continuous response and disable seeking for this entry.
    #[serde(default)]
    pub sequential: bool,
    /// Fetch one complete response and allow seeking within the buffered audio.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub buffered: bool,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_ms: u64,
    pub extension: String,
}

impl From<&Stream> for StreamMetadata {
    fn from(stream: &Stream) -> Self {
        Self {
            liked: stream.liked,
            actions: stream.actions.clone(),
            artwork: stream.artwork.clone(),
            artist_id: stream.artist_id.clone(),
            album_id: stream.album_id.clone(),
            album_artist: stream.album_artist.clone(),
            genre: stream.genre.clone(),
            year: stream.year,
            disc: stream.disc,
            number: stream.number,
            bitrate_kbps: stream.bitrate_kbps,
            sequential: stream.sequential,
            buffered: stream.buffered,
            title: stream.title.clone(),
            artist: stream.artist.clone(),
            album: stream.album.clone(),
            duration_ms: stream.duration_ms,
            extension: stream.extension.clone(),
        }
    }
}

impl StreamMetadata {
    fn valid(&self) -> bool {
        !(self.sequential && self.buffered)
            && self.actions.as_deref().is_none_or(valid_actions)
            && self.artwork.as_ref().is_none_or(ArtworkUrl::valid)
            && self.artist_id.iter().chain(&self.album_id).all(|id| valid_text(id, 256) && !id.contains("://"))
            && self.bitrate_kbps != Some(0)
            && self.year != Some(0)
            && self.disc != Some(0)
            && self.number != Some(0)
            && valid_text(&self.title, 512)
            && valid_text(&self.artist, 512)
            && valid_text(&self.album, 512)
            && self.album_artist.iter().chain(&self.genre).all(|value| valid_text(value, 512))
            && (1..=u64::from(u32::MAX)).contains(&self.duration_ms)
            && matches!(self.extension.as_str(), "mp3" | "flac" | "ogg" | "opus" | "wav" | "m4a" | "aac")
    }
}

pub(crate) fn metadata_reply(value: Value, count: usize) -> Result<Vec<Option<TrackMetadata>>, String> {
    let error = "invalid playlist metadata";
    let rows = value.as_array().filter(|rows| rows.len() == count).ok_or(error)?;
    if rows.iter().any(|row| !row.is_null() && (!row.is_object() || row.get("stream").is_some_and(|s| !s.is_object())))
    {
        return Err(error.into());
    }
    let items: Vec<Option<TrackMetadata>> = serde_json::from_value(value).map_err(|_| error)?;
    if !items.iter().flatten().all(|item| match item {
        TrackMetadata::Local { track_key } => valid_key(track_key),
        TrackMetadata::Remote { stream } => stream.valid(),
    }) {
        return Err(error.into());
    }
    Ok(items)
}

#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stream {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub liked: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub actions: Option<Vec<String>>,
    #[serde(skip_serializing)]
    pub artwork: Option<ArtworkUrl>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub artist_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub album_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub album_artist: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub genre: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub year: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disc: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub number: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bitrate_kbps: Option<u32>,
    /// Explicit transport selection. A failed range check never enables it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub sequential: bool,
    /// Fetch one complete response and allow seeking within the buffered audio.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub buffered: bool,
    #[serde(skip_serializing)]
    pub url: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub duration_ms: u64,
    pub extension: String,
}

impl fmt::Debug for Stream {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // Signed URLs can contain credentials.
        f.debug_struct("Stream")
            .field("duration_ms", &self.duration_ms)
            .field("extension", &self.extension)
            .finish_non_exhaustive()
    }
}

impl Stream {
    pub fn host(&self) -> Result<&str, String> {
        if self.url.len() > 8192 || !crate::catalog::download_url(&self.url) {
            return Err("invalid stream URL".into());
        }
        Ok(self.url["https://".len()..].split('/').next().unwrap_or_default())
    }
}

impl Request {
    pub fn interface(&self) -> &'static str {
        match self {
            Self::Resolve { .. } => PLAYBACK,
            _ => SOURCE,
        }
    }

    pub fn method(&self) -> &'static str {
        match self {
            Self::Describe => "describe",
            Self::Browse { .. } => "browse",
            Self::Detail { .. } => "detail",
            Self::Search { .. } => "search",
            Self::Submit { .. } => "submit",
            Self::Resolve { .. } => "resolve",
        }
    }

    pub fn parse(interface: &str, method: &str, params: Value) -> Result<Self, String> {
        if !params.is_object() {
            return Err("expected source parameters object".into());
        }
        let request = if method == "describe" && params == json!({}) {
            Self::Describe
        } else {
            serde_json::from_value(json!({(method): params})).map_err(|_| "invalid source method or parameters")?
        };
        if interface != request.interface() {
            return Err("wrong source interface".into());
        }
        request.validate()?;
        Ok(request)
    }

    fn cursor(&self) -> Option<&str> {
        match self {
            Self::Submit { cursor, .. }
            | Self::Browse { cursor, .. }
            | Self::Detail { cursor, .. }
            | Self::Search { cursor, .. } => cursor.as_deref(),
            _ => None,
        }
    }

    fn validate(&self) -> Result<(), String> {
        let valid = match self {
            Self::Describe => true,
            Self::Browse { tab, .. } => valid_text(tab, 64),
            Self::Detail { id, .. } | Self::Resolve { id } => valid_text(id, 256),
            Self::Search { query, .. } => valid_text(query, 512),
            Self::Submit { id, fields, .. } => {
                valid_context(id)
                    && (1..=6).contains(&fields.len())
                    && fields.iter().all(|(k, v)| valid_context(k) && (v.is_empty() || valid_text(v, 512)))
            }
        };
        if !valid || self.cursor().is_some_and(|s| !valid_text(s, 1024)) {
            return Err("invalid source parameters".into());
        }
        Ok(())
    }

    pub fn params(&self) -> Result<Value, String> {
        self.validate()?;
        let mut params = match self {
            Self::Describe => json!({}),
            Self::Browse { tab, .. } => json!({"tab":tab}),
            Self::Detail { id, .. } | Self::Resolve { id } => json!({"id":id}),
            Self::Search { query, .. } => json!({"query":query}),
            Self::Submit { id, fields, .. } => json!({"id":id,"fields":fields}),
        };
        if let Some(cursor) = self.cursor() {
            params["cursor"] = json!(cursor);
        }
        Ok(params)
    }

    pub(crate) fn localized_params(&self, minor: u64, locale: Option<&str>) -> Result<Value, String> {
        let mut params = self.params()?;
        if self.interface() == SOURCE
            && minor >= 1
            && let Some(locale) = locale
        {
            params["locale"] = json!(locale);
        }
        if self.interface() == SOURCE && minor >= 2 {
            params["item_actions"] = json!(true);
        }
        if minor >= 3 && self.interface() == SOURCE {
            params["external_service"] = json!(true);
        }
        if minor >= 3 && matches!(self, Self::Describe) {
            params["search_actions"] = json!(true);
            params["links"] = json!(true);
            params["playlist_add_for_recent"] = json!(true);
            params["collection_query"] = json!(true);
            params["collection_tracks"] = json!(true);
            params["roles"] = json!(true);
            params["release_separator"] = json!(true);
        }
        if minor >= 3 && matches!(self, Self::Detail { .. }) {
            params["subject"] = json!(true);
        }
        if minor >= 3 && matches!(self, Self::Browse { cursor: None, .. } | Self::Detail { cursor: None, .. }) {
            params["components"] = json!(true);
        }
        if minor >= 3 && matches!(self, Self::Search { .. } | Self::Browse { .. } | Self::Detail { .. }) {
            if self.cursor().is_none() {
                params["track_columns"] = json!(true);
            }
            params["rank"] = json!(true);
            params["explicit"] = json!(true);
            params["cache_reads"] = json!(true);
            params["queue_metadata"] = json!(true);
            if matches!(self, Self::Browse { cursor: None, .. }) {
                params["queue_ids"] = json!(true);
                params["playlist_add_for_queue_ids"] = json!(true);
            }
            params["release_metadata"] = json!(true);
            params["download_metadata"] = json!(true);
            params["action_labels"] = json!(true);
            params["playlist_edits"] = json!(true);
            if !matches!(self, Self::Search { .. }) {
                params["liked_collection"] = json!(true);
                params["liked_sections"] = json!(true);
            }
            params["links"] = json!(true);
            if matches!(self, Self::Search { .. }) {
                params["categories"] = json!(true);
            }
        }
        if self.interface() == PLAYBACK && minor >= 2 {
            params["stream_details"] = json!(true);
            params["buffered_audio"] = json!(true);
            params["release_metadata"] = json!(true);
            params["download_metadata"] = json!(true);
            params["item_actions"] = json!(true);
        }
        Ok(params)
    }

    /// Decode only the reply shape allowed for this method.
    pub fn reply(&self, value: Value) -> Result<Reply, String> {
        self.validate()?;
        if !value.is_object() {
            return Err("expected source reply object".into());
        }
        match self {
            Self::Describe => {
                let error = "invalid source descriptor";
                let tabs = value["tabs"].as_array().ok_or(error)?;
                if !(1..=12).contains(&tabs.len()) || !tabs.iter().all(Value::is_object) || value["icon"].is_object() {
                    return Err(error.into());
                }
                let descriptor: Descriptor = serde_json::from_value(value).map_err(|_| error)?;
                let mut ids = BTreeSet::new();
                if !valid_text(&descriptor.name, 128)
                    || (!descriptor.search && !descriptor.search_actions.is_empty())
                    || descriptor.external_service.as_deref().is_some_and(|s| !crate::manifest::identifier(s))
                    || descriptor.release_separator.as_ref().is_some_and(|s| !valid_text(s, 16))
                    || descriptor.collection_query.as_ref().is_some_and(|q| !descriptor.search || !valid_text(q, 512))
                    || descriptor.roles.iter().any(|(role, id)| {
                        !matches!(
                            role.as_str(),
                            "home"
                                | "albums"
                                | "artists"
                                | "playlists"
                                | "favorites"
                                | "discover"
                                | "collection_tracks"
                        ) || (role == "collection_tracks" && descriptor.collection_query.is_none())
                            || !descriptor.tabs.iter().any(|t| t.id == *id)
                    })
                    || [descriptor.playlists_detail.as_ref(), descriptor.saved_playlists_link.as_ref()]
                        .into_iter()
                        .flatten()
                        .any(|id| !descriptor.roles.contains_key("playlists") || !valid_text(id, 256))
                    || descriptor
                        .tabs
                        .iter()
                        .any(|tab| !valid_text(&tab.id, 64) || !valid_text(&tab.title, 128) || !ids.insert(&tab.id))
                {
                    return Err(error.into());
                }
                Ok(Reply::Descriptor(descriptor))
            }
            Self::Resolve { .. } => {
                let error = "invalid playback reply";
                if value.get("stream").is_some_and(|stream| !stream.is_object()) {
                    return Err(error.into());
                }
                let playback: Playback = serde_json::from_value(value).map_err(|_| error)?;
                match &playback {
                    Playback::Local { track_key } if !valid_key(track_key) => {
                        return Err("invalid local playback key".into());
                    }
                    Playback::Remote { stream } => {
                        stream.host()?;
                        if !StreamMetadata::from(stream.as_ref()).valid() {
                            return Err(error.into());
                        }
                    }
                    Playback::Unavailable { unavailable: false } => return Err(error.into()),
                    Playback::Unavailable { unavailable: true } | Playback::Local { .. } => {}
                }
                Ok(Reply::Playback(playback))
            }
            _ => {
                let error = "invalid source page";
                let items = value["items"].as_array().ok_or(error)?;
                if items.len() > MAX_ITEMS
                    || value.get("components").is_some_and(|v| !v.is_array())
                    || !items.iter().all(|item| item["kind"].is_string())
                    || !items.iter().chain(value.get("subject")).all(playlist::valid_shape)
                    || value.get("form").is_some_and(|form| {
                        !form.is_object()
                            || form["fields"]
                                .as_array()
                                .is_none_or(|fields| fields.len() > 6 || !fields.iter().all(Value::is_object))
                    })
                    || value.get("sections").is_some_and(|sections| {
                        sections.as_array().is_none_or(|v| v.len() > 12 || v.iter().any(|s| !s["layout"].is_string()))
                    })
                    || value.get("layout").is_some_and(|layout| !layout.is_string())
                {
                    return Err(error.into());
                }
                let page: Page = serde_json::from_value(value).map_err(|_| error)?;
                let mut ids = BTreeSet::new();
                if page.links.len() > 8
                    || (page.track_columns && matches!(self, Self::Submit { .. }))
                    || (page.prefetch_albums && !matches!(self, Self::Browse { .. } | Self::Detail { .. }))
                    || page
                        .recent_title
                        .as_ref()
                        .is_some_and(|s| !matches!(self, Self::Browse { cursor: None, .. }) || !valid_text(s, 128))
                    || (page.liked_collection && !matches!(self, Self::Browse { .. } | Self::Detail { .. }))
                    || (page.playlist_add_for_queue_ids && page.queue_ids.is_empty())
                    || (!page.queue_ids.is_empty()
                        && (!page.liked_collection
                            || !matches!(self, Self::Browse { cursor: None, .. })
                            || page.queue_ids.len() > 10_000
                            || page.queue_ids.iter().any(|id| !valid_text(id, 256))))
                    || page.action_labels.len() > 32
                    || page
                        .action_labels
                        .iter()
                        .any(|(key, label)| !crate::manifest::identifier(key) || !valid_text(label, 128))
                    || page.subject.as_ref().is_some_and(|item| {
                        !matches!(self, Self::Detail { id, .. } if id == &item.id)
                            || page.heading.is_none()
                            || (item.play && item.kind != Kind::Track)
                            || page.form.is_some()
                    })
                    || page.categories.len() > 8
                    || page.heading.as_ref().is_some_and(|h| {
                        !matches!(self, Self::Browse { .. } | Self::Detail { .. })
                            || !valid_text(&h.title, 512)
                            || h.subtitle.as_ref().is_some_and(|s| !valid_text(s, 512))
                            || h.artwork.as_ref().is_some_and(|url| !url.valid())
                    })
                    || (!page.links.is_empty() && (matches!(self, Self::Submit { .. }) || !page.categories.is_empty()))
                    || (!page.categories.is_empty() && !matches!(self, Self::Search { .. }))
                    || page
                        .links
                        .iter()
                        .any(|l| !valid_text(&l.id, 256) || !valid_text(&l.title, 64) || !ids.insert(&l.id))
                    || page
                        .categories
                        .iter()
                        .any(|c| !valid_text(&c.prefix, 32) || !valid_text(&c.title, 64) || !ids.insert(&c.prefix))
                    || match &page.selected_category {
                        Some(prefix) => !page.categories.iter().any(|c| &c.prefix == prefix),
                        None => !page.categories.is_empty(),
                    }
                    || (page.form.is_some() && !ids.is_empty())
                {
                    return Err(error.into());
                }
                if page
                    .next_cursor
                    .as_deref()
                    .is_some_and(|s| !valid_text(s, 1024) || page.items.is_empty() || Some(s) == self.cursor())
                    || page
                        .form
                        .as_ref()
                        .is_some_and(|form| !form.valid() || !page.items.is_empty() || self.cursor().is_some())
                    || page.sections.first().is_some_and(|s| s.start != 0)
                    || page.sections.windows(2).any(|pair| pair[0].start >= pair[1].start)
                    || page.sections.iter().any(|s| s.start >= page.items.len() || !valid_text(&s.title, 128))
                    || page.items.iter().chain(page.subject.as_deref()).any(|item| {
                        item.actions.as_deref().is_some_and(|ids| !valid_actions(ids))
                            || item.playlist_edit.as_deref().is_some_and(|edits| !edits.valid(item, self))
                            || item
                                .queue_metadata
                                .as_ref()
                                .is_some_and(|meta| item.kind != Kind::Track || !item.play || !meta.valid())
                            || item.disc == Some(0)
                            || item.number == Some(0)
                            || item.rank == Some(0)
                            || item
                                .artist_id
                                .iter()
                                .chain(&item.album_id)
                                .any(|id| !valid_text(id, 256) || id.contains("://"))
                            || !valid_text(&item.id, 256)
                            || !valid_text(&item.title, 512)
                            || item.subtitle.as_ref().is_some_and(|s| !valid_text(s, 512))
                            || item.artwork.as_ref().is_some_and(|a| !a.valid())
                            || item.event_context.as_deref().is_some_and(|s| !item.play || !valid_context(s))
                            || item
                                .radio_cursor
                                .as_ref()
                                .is_some_and(|s| !item.play || item.open || !valid_text(s, 1024))
                            || match item.kind {
                                Kind::Station => {
                                    !item.play
                                        || item.open
                                        || item.radio_cursor.is_none()
                                        || item.event_context.is_some()
                                }
                                Kind::Track => false,
                                _ => item.play,
                            }
                    })
                {
                    return Err(error.into());
                }
                if let Some(components) = &page.components {
                    let supported = match self {
                        Self::Browse { cursor: None, .. } => true,
                        Self::Detail { cursor: None, .. } => {
                            page.subject.as_ref().is_some_and(|s| s.kind == Kind::Artist)
                        }
                        _ => false,
                    };
                    if !supported
                        || page.form.is_some()
                        || !components.valid(
                            page.heading.is_some(),
                            page.sections.iter().map(|section| (section.start, section.layout == Layout::Grid)),
                            page.items.iter().map(|item| (item.kind, item.id.as_str())),
                        )
                    {
                        return Err(error.into());
                    }
                }
                Ok(Reply::Page(Box::new(page)))
            }
        }
    }
}

// Keep the wire format independent of the library crate.
fn valid_key(key: &str) -> bool {
    if let Some(hash) = key.strip_prefix("h:") {
        return hash.len() == 32 && hash.bytes().all(|b| b.is_ascii_hexdigit());
    }
    key.strip_prefix("mb:").is_some_and(|uuid| {
        uuid.len() == 36
            && uuid != "00000000-0000-0000-0000-000000000000"
            && uuid.bytes().enumerate().all(|(i, b)| match i {
                8 | 13 | 18 | 23 => b == b'-',
                _ => b.is_ascii_hexdigit(),
            })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tab_refresh_accepts_a_bounded_list_of_ids() {
        assert_eq!(refresh_tabs(&json!(["saved", "recent"])), Some(vec!["saved", "recent"]));
        for value in [
            Value::Null,
            json!("saved"),
            json!([]),
            json!(["saved", false]),
            json!([" "]),
            json!(["a\nb"]),
            json!(["a".repeat(65)]),
            json!(vec!["saved"; 13]),
        ] {
            assert_eq!(refresh_tabs(&value), None);
        }
    }

    #[test]
    fn recent_playlist_support_is_negotiated_per_session_and_never_exported() {
        let req = Request::Describe;
        assert!(req.localized_params(2, None).unwrap().get("playlist_add_for_recent").is_none());
        assert_eq!(req.localized_params(3, None).unwrap()["playlist_add_for_recent"], true);
        let descriptor = json!({"name":"Service","search":true,"tabs":[{"title":"Home","id":"home"}],
            "playlist_add_for_recent":true});
        let reply = req.reply(descriptor).unwrap();
        assert!(matches!(&reply, Reply::Descriptor(d) if d.playlist_add_for_recent));
        let public = reply.into_value();
        assert!(public.get("playlist_add_for_recent").is_none());
        assert!(matches!(req.reply(public).unwrap(), Reply::Descriptor(d) if !d.playlist_add_for_recent));
    }

    #[test]
    fn round_trips_methods_and_rejects_mismatched_interfaces() {
        for (interface, method, params) in [
            (SOURCE, "describe", json!({})),
            (SOURCE, "browse", json!({"tab":"artists"})),
            (SOURCE, "detail", json!({"id":"a:1","cursor":"next"})),
            (SOURCE, "search", json!({"query":"夜"})),
            (PLAYBACK, "resolve", json!({"id":"t:2"})),
        ] {
            let request = Request::parse(interface, method, params.clone()).unwrap();
            assert_eq!(request.interface(), interface);
            assert_eq!(request.method(), method);
            assert_eq!(request.params().unwrap(), params);
            let other = if interface == SOURCE { PLAYBACK } else { SOURCE };
            assert!(Request::parse(other, method, params).is_err());
        }
        for (method, params) in [
            ("play", json!({"id":"1"})),
            ("describe", json!({"tab":"x"})),
            ("browse", json!(["artists", null])),
            ("browse", json!({"tab":"x","cursor":" ".repeat(1025)})),
            ("detail", json!({"id":"x","query":"x"})),
            ("search", json!({"query":"\n"})),
        ] {
            assert!(Request::parse(SOURCE, method, params).is_err());
        }
        assert!(Request::Resolve { id: "x".repeat(257) }.params().is_err());
    }

    #[test]
    fn unavailable_is_an_explicit_resolve_result() {
        let request = Request::Resolve { id: "song".into() };
        let result = json!({"unavailable":true});
        assert_eq!(request.reply(result.clone()).unwrap().into_value(), result);
        for bad in
            [json!({"unavailable":false}), json!({"unavailable":"true"}), json!({"unavailable":true,"stream":{}})]
        {
            assert!(request.reply(bad).is_err());
        }
    }

    #[test]
    fn collection_tracks_extend_only_a_negotiated_collection_query() {
        assert_eq!(Request::Describe.localized_params(3, None).unwrap()["collection_tracks"], true);
        assert!(Request::Describe.localized_params(2, None).unwrap().get("collection_tracks").is_none());
        let mut d = json!({"name":"Orbit","tabs":[{"title":"Orbit","id":"a"}],"search":true,
            "roles":{"collection_tracks":"a"}});
        assert!(Request::Describe.reply(d.clone()).is_err());
        d["collection_query"] = json!("shelves");
        assert!(Request::Describe.reply(d.clone()).is_ok());
        d["roles"]["collection_tracks"] = json!("b");
        assert!(Request::Describe.reply(d).is_err());
    }

    #[test]
    fn navigation_belongs_to_the_source() {
        let mut d = json!({"name":"Orbit","tabs":[{"title":"Orbit","id":"a"}],"search":true,
            "roles":{"home":"a"},"collection_query":"saved","release_separator":"@"});
        let Reply::Descriptor(parsed) = Request::Describe.reply(d.clone()).unwrap() else { panic!() };
        assert_eq!(parsed.release_id("42", "123").as_deref(), Some("42@123"));
        assert_eq!(parsed.release_id(&"a".repeat(256), "123"), None);
        for (k, v) in [
            ("search", json!(false)),
            ("collection_query", json!("")),
            ("roles", json!({"artists":"missing"})),
            ("saved_playlists_link", json!("mine")),
            ("release_separator", json!("\n")),
            ("external_service", json!("bad service")),
        ] {
            let prev = d[k].take();
            d[k] = v;
            assert!(Request::Describe.reply(d.clone()).is_err());
            d[k] = prev;
        }
    }

    #[test]
    fn keeps_tab_order_but_requires_unique_ids_and_symbolic_icons() {
        let tab = json!({"id":"z","title":"Latest"});
        let descriptor = json!({
            "name":"Source", "icon":"radio", "search":true,
            "tabs":[tab,{"id":"a","title":"Artists"}]
        });
        let reply = Request::Describe.reply(descriptor.clone()).unwrap();
        assert_eq!(reply.into_value(), descriptor);
        for (key, value) in [
            ("icon", json!("/tmp/icon.svg")),
            ("icon", json!({"radio":null})),
            ("name", json!("  ")),
            ("tabs", json!([])),
            ("tabs", json!([tab, tab])),
            ("tabs", json!([["x", "X"]])),
            ("tabs", json!([{"id":"a","title":"x".repeat(129)}])),
        ] {
            let mut bad = descriptor.clone();
            bad[key] = value;
            assert!(Request::Describe.reply(bad).is_err());
        }
    }

    #[test]
    fn locale_is_opt_in_and_never_sent_to_playback() {
        for request in [
            Request::Describe,
            Request::Browse { tab: "albums".into(), cursor: None },
            Request::Detail { id: "id".into(), cursor: None },
            Request::Search { query: "piano".into(), cursor: None },
            Request::Submit { id: "find".into(), fields: [("q".into(), "song".into())].into(), cursor: None },
        ] {
            assert_eq!(request.localized_params(0, Some("ru")), request.params());
            assert_eq!(request.localized_params(1, None), request.params());
            let v1 = request.localized_params(1, Some("ru")).unwrap();
            assert_eq!(v1["locale"], "ru");
            assert!(v1.get("item_actions").is_none());
            let v2 = request.localized_params(2, Some("ru")).unwrap();
            assert_eq!(v2["locale"], "ru");
            assert_eq!(v2["item_actions"], true);
        }
        let play = Request::Resolve { id: "song".into() };
        assert_eq!(play.localized_params(1, Some("ru")), play.params());
        assert_eq!(
            play.localized_params(2, Some("ru")).unwrap(),
            json!({"id":"song","stream_details":true,"item_actions":true,"release_metadata":true,
                "download_metadata":true,"buffered_audio":true})
        );
    }

    #[test]
    fn collection_index_is_private_and_only_valid_on_the_first_liked_page() {
        let req = Request::Browse { tab: "liked".into(), cursor: None };
        let mut page = json!({"items":[], "liked_collection":true, "queue_ids":["one","two"]});
        assert!(req.localized_params(2, None).unwrap().get("playlist_add_for_queue_ids").is_none());
        assert_eq!(req.localized_params(3, None).unwrap()["playlist_add_for_queue_ids"], true);
        assert!(req.reply(page.clone()).is_ok());
        page["playlist_add_for_queue_ids"] = json!(true);
        let public = req.reply(page.clone()).unwrap().into_value();
        assert!(public.get("queue_ids").is_none());
        assert!(public.get("playlist_add_for_queue_ids").is_none());
        let next = Request::Browse { tab: "liked".into(), cursor: Some("two".into()) };
        assert!(next.localized_params(3, None).unwrap().get("playlist_add_for_queue_ids").is_none());
        assert!(next.reply(page.clone()).is_err());
        page["liked_collection"] = json!(false);
        assert!(req.reply(page.clone()).is_err());
        page["liked_collection"] = json!(true);
        page["queue_ids"] = json!([]);
        assert!(req.reply(page.clone()).is_err());
        page["queue_ids"] = json!([""]);
        assert!(req.reply(page).is_err());
    }

    #[test]
    fn queue_metadata_stays_out_of_previews_and_cannot_supply_a_url() {
        let req = Request::Browse { tab: "tracks".into(), cursor: None };
        let mut page = json!({"items":[{"kind":"track","id":"one","title":"Rain","play":true,
            "queue_metadata":{"title":"Rain","artist":"Sky","album":"Sea","extension":"mp3","duration_ms":1000}}]});
        let reply = req.reply(page.clone()).unwrap();
        assert!(reply.into_value()["items"][0].get("queue_metadata").is_none());
        page["items"][0]["queue_metadata"]["url"] = json!("https://example.org/song");
        assert!(req.reply(page).is_err());
    }

    #[test]
    fn navigation_fields_are_opt_in_and_scoped_to_the_request() {
        let search = Request::Search { query: "artist:Sky".into(), cursor: None };
        let detail = Request::Detail { id: "sky".into(), cursor: None };
        let params = search.localized_params(3, None).unwrap();
        assert_eq!(Request::Describe.localized_params(3, None).unwrap()["links"], true);
        assert_eq!(Request::Describe.localized_params(3, None).unwrap()["release_separator"], true);
        assert!(Request::Describe.localized_params(2, None).unwrap().get("release_separator").is_none());
        assert_eq!(params["categories"], true);
        assert_eq!(params["release_metadata"], true);
        assert_eq!(params["download_metadata"], true);
        assert_eq!(params["rank"], true);
        assert_eq!(params["action_labels"], true);
        assert!(params.get("liked_collection").is_none());
        assert_eq!(detail.localized_params(3, None).unwrap()["liked_collection"], true);
        let favorites = json!({"items":[], "liked_collection":true});
        assert!(search.reply(favorites.clone()).is_err());
        assert!(detail.reply(favorites).is_ok());
        assert!(detail.reply(json!({"items":[], "action_labels":{"not an id":"Like"}})).is_err());
        assert!(detail.reply(json!({"items":[], "subject":{"kind":"artist","id":"sky","title":"Sky"}})).is_err());
        assert_eq!(params["links"], true);
        assert_eq!(Request::Describe.localized_params(3, None).unwrap()["collection_query"], true);
        assert!(Request::Describe.localized_params(2, None).unwrap().get("collection_query").is_none());
        assert!(search.reply(json!({"items":[], "links":[{"id":"all","title":"Artists"}]})).is_ok());
        assert!(search.localized_params(2, None).unwrap().get("categories").is_none());
        assert_eq!(detail.localized_params(3, None).unwrap()["links"], true);
        let mut page =
            json!({"items":[], "categories":[{"prefix":"artist:","title":"Artists"}],"selected_category":"artist:"});
        assert!(search.reply(page.clone()).is_ok());
        assert!(detail.reply(page.clone()).is_err());
        page["selected_category"] = json!("album:");
        assert!(search.reply(page.clone()).is_err());
        page["selected_category"] = json!("artist:");
        let duplicate = page["categories"][0].clone();
        page["categories"].as_array_mut().unwrap().push(duplicate);
        assert!(search.reply(page).is_err());
        let mut page = json!({
            "items":[{"kind":"track","id":"song","title":"Song","rank":1}],
            "heading":{"title":"Sky","artwork":"https://art.example.org/sky"},
            "links":[{"id":"all","title":"All tracks"}]
        });
        let value = detail.reply(page.clone()).unwrap().into_value();
        let mut profile = page.clone();
        profile["subject"] = json!({"kind":"artist","id":"sky","title":"Sky","actions":["like"]});
        assert!(detail.reply(profile.clone()).is_ok());
        profile["subject"]["id"] = json!("other");
        assert!(detail.reply(profile).is_err());
        assert!(value["heading"].get("artwork").is_none());
        assert_eq!(value["items"][0]["rank"], 1);
        assert!(search.reply(page.clone()).is_err());
        page["items"][0]["rank"] = json!(0);
        assert!(detail.reply(page.clone()).is_err());
        page["items"][0]["rank"] = json!(1);
        page["heading"]["artwork"] = json!("file:///private");
        assert!(detail.reply(page).is_err());
    }

    #[test]
    fn successful_actions_replace_only_the_item_state() {
        let mut row: Item = serde_json::from_value(json!({"id":"song","kind":"track","title":"Rain"})).unwrap();
        assert!(row.allows_action("like"));
        assert!(json!(row).get("actions").is_none());
        row.actions = Some(vec![]);
        assert!(!row.allows_action("like"));
        for (liked, action, hidden) in [(true, "unlike", "like"), (false, "like", "unlike")] {
            row.apply_state(&ItemState::parse(&json!({"liked":liked,"actions":[action]})).unwrap());
            assert_eq!(row.liked, Some(liked));
            assert!(row.allows_action(action));
            assert!(!row.allows_action(hidden));
            assert_eq!(json!(row)["actions"], json!([action]));
        }
        assert!(ItemState::parse(&json!({"liked":true,"actions":["bad id"]})).is_none());
        assert!(ItemState::parse(&json!({"liked":true,"actions":[],"id":"other"})).is_none());
    }

    #[test]
    fn pages_keep_repeated_tracks_and_require_cursor_progress() {
        let detail = Request::Detail { id: "playlist".into(), cursor: Some("two".into()) };
        let track = json!({"id":"t","kind":"track","title":"Song","duration_ms":9000,"play":true});
        let Reply::Page(page) = detail.reply(json!({"items":[track,track],"next_cursor":"three"})).unwrap() else {
            panic!("expected page");
        };
        assert_eq!(page.items.len(), 2);
        assert_eq!(page.items[0], page.items[1]);
        assert!(!page.items[0].open);
        assert!(detail.reply(json!({"items":[]})).is_ok());
        for invalid in [
            json!({"items":[track],"next_cursor":"two"}),
            json!({"items":[],"next_cursor":"three"}),
            json!({"items":[track],"next_cursor":"x".repeat(1025)}),
            json!({"items":vec![track.clone();MAX_ITEMS+1]}),
            json!({"items":[{"kind":"artist","id":"a","title":"A","play":true}]}),
            json!({"items":[{"kind":"album","id":"a","title":"A","path":"file"}]}),
            json!({"items":[{"kind":"track","id":"a","title":"A","duration_ms":-1}]}),
        ] {
            assert!(detail.reply(invalid).is_err());
        }
    }

    #[test]
    fn forms_reject_ambiguous_fields_and_mixed_pages() {
        let request = Request::Browse { tab: "find".into(), cursor: None };
        let field = json!({"id":"city","label":"City"});
        let mut page = json!({"items":[],"form":{"id":"find","title":"Find shows","submit":"Find","fields":[field]}});
        assert!(request.reply(page.clone()).is_ok());
        page["form"]["fields"] = json!([field, field]);
        assert!(request.reply(page.clone()).is_err());
        page["form"]["fields"] = json!([field]);
        page["items"] = json!([{"id":"a","title":"A","kind":"album"}]);
        assert!(request.reply(page).is_err());
    }

    #[test]
    fn stations_only_start_with_an_explicit_radio_cursor() {
        let request = Request::Browse { tab: "home".into(), cursor: None };
        let station = json!({"kind":"station","id":"s","title":"Radio","play":true,"radio_cursor":"start:s"});
        assert!(request.reply(json!({"items":[station]})).is_ok());
        for (field, value) in [("radio_cursor", json!(null)), ("open", json!(true)), ("play", json!(false))] {
            let mut invalid = station.clone();
            invalid[field] = value;
            assert!(request.reply(json!({"items":[invalid]})).is_err());
        }
    }

    #[test]
    fn sections_use_ordered_offsets_into_this_page() {
        let request = Request::Browse { tab: "home".into(), cursor: None };
        let item = json!({"kind":"track","id":"a","title":"A","disc":1,"number":2,"liked":false,"artist_id":"b"});
        let section = json!({"title":"Tracks","start":0,"layout":"rows"});
        let mut page = json!({"items":[item],"sections":[section]});
        assert!(request.reply(page.clone()).is_ok());
        assert_eq!(request.localized_params(3, None).unwrap()["liked_sections"], true);
        page["sections"][0]["liked_collection"] = json!(true);
        let Reply::Page(parsed) = request.reply(page.clone()).unwrap() else { panic!() };
        assert!(parsed.sections[0].liked_collection);
        for invalid in [
            json!([section, section]),
            json!([["Tracks", 0, "rows"]]),
            json!([{"title":"A","start":1,"layout":"grid"}]),
        ] {
            page["sections"] = invalid;
            assert!(request.reply(page.clone()).is_err());
        }
    }

    #[test]
    fn track_columns_are_offered_only_on_the_first_page_since_1_3() {
        for request in [
            Request::Browse { tab: "tracks".into(), cursor: None },
            Request::Detail { id: "list".into(), cursor: None },
            Request::Search { query: "piano".into(), cursor: None },
        ] {
            assert!(request.localized_params(2, None).unwrap().get("track_columns").is_none());
            assert_eq!(request.localized_params(3, None).unwrap()["track_columns"], true);
        }
        for request in [
            Request::Browse { tab: "tracks".into(), cursor: Some("next".into()) },
            Request::Detail { id: "list".into(), cursor: Some("next".into()) },
            Request::Search { query: "piano".into(), cursor: Some("next".into()) },
            Request::Describe,
            Request::Submit { id: "find".into(), fields: [("q".into(), "song".into())].into(), cursor: None },
            Request::Resolve { id: "song".into() },
        ] {
            assert!(request.localized_params(3, None).unwrap().get("track_columns").is_none());
        }
    }

    #[test]
    fn track_columns_are_an_optional_boolean_on_the_page_only() {
        let request = Request::Browse { tab: "tracks".into(), cursor: None };
        let track = json!({"kind":"track","id":"a","title":"A"});
        let mut page = json!({"items":[track,track],"next_cursor":"next"});
        let mut expected = request.reply(page.clone()).unwrap().into_value();
        assert!(expected.get("track_columns").is_none());
        page["track_columns"] = json!(false);
        assert_eq!(request.reply(page.clone()).unwrap().into_value(), expected);
        page["track_columns"] = json!(true);
        expected["track_columns"] = json!(true);
        assert_eq!(request.reply(page.clone()).unwrap().into_value(), expected);
        let submit = Request::Submit { id: "find".into(), fields: [("q".into(), "song".into())].into(), cursor: None };
        assert!(submit.reply(page.clone()).is_err());
        page["track_columns"] = json!(3);
        assert!(request.reply(page).is_err());
        let section = json!({"title":"Tracks","start":0,"layout":"rows","track_columns":true});
        assert!(request.reply(json!({"items":[track],"sections":[section]})).is_err());
    }

    #[test]
    fn the_grid_is_opt_in_and_old_pages_keep_their_shape() {
        let request = Request::Browse { tab: "albums".into(), cursor: None };
        let rows = json!({"items":[], "next_cursor":null});
        assert_eq!(request.reply(rows.clone()).unwrap().into_value(), rows);
        assert_eq!(request.reply(json!({"items":[],"layout":"rows"})).unwrap().into_value(), rows);
        let grid = json!({"items":[], "next_cursor":null, "layout":"grid"});
        assert_eq!(request.reply(grid.clone()).unwrap().into_value(), grid);
        for invalid in [json!("tiles"), json!(null), json!({"grid":null}), json!(false)] {
            assert!(request.reply(json!({"items":[],"layout":invalid})).is_err());
        }
    }

    #[test]
    fn artwork_is_private_and_requires_the_selected_sources_exact_host() {
        let parse = |url: &str| {
            Request::Browse { tab: "albums".into(), cursor: None }
                .reply(json!({"items":[{"kind":"album","id":"a","title":"A","artwork":url}]}))
        };
        for bad in ["http://art.example.org/a", "https://127.0.0.1/a", "file:///a", "https://art.example.org/a#b"] {
            assert!(parse(bad).is_err());
        }
        let reply = parse("https://art.example.org/a?signature=private").unwrap();
        assert!(!format!("{reply:?}").contains("private"));
        assert!(reply.clone().into_value()["items"][0].get("artwork").is_none());
        let Reply::Page(page) = reply else { panic!("expected page") };
        let art = page.items[0].artwork.as_ref().unwrap();
        let manifest = crate::Manifest::parse(
            br#"{"api":1,"id":"music","name":"Music","version":"1.0.0","runtime":"wasm",
                 "provides":{"honeyamp.music-source":"1.0.0"},"permissions":[{"network":"art.example.org"}]}"#,
        )
        .unwrap();
        let package = crate::Package::build(&manifest, &wat::parse_str("(module)").unwrap()).unwrap();
        let digest = package.digest();
        let mut registry = crate::Registry::open(":memory:".as_ref()).unwrap();
        registry.install(&package, "local").unwrap();
        registry.approve("music", digest).unwrap();
        assert!(!art.allowed(&registry, "music", digest));
        registry.select(SOURCE, Some("music")).unwrap();
        assert!(art.allowed(&registry, "music", digest));
        assert!(!art.allowed(&registry, "music", [0; 32]));
        assert!(!ArtworkUrl("https://other.example.org/a".into()).allowed(&registry, "music", digest));
        registry.revoke("music").unwrap();
        assert!(!art.allowed(&registry, "music", digest));
    }

    #[test]
    fn streams_require_secure_urls_and_bounded_metadata_and_keep_urls_private() {
        let resolve = Request::Resolve { id: "t".into() };
        let stream = json!({
            "url":"https://audio.example.org/song?signature=private",
            "artwork":"https://img.example.org/cover?signature=private",
            "artist_id":"artist:a","album_id":"album:b","bitrate_kbps":192,"year":2021,"disc":2,"number":12,
            "album_artist":"Cloud & Friends","genre":"Ambient",
            "title":"Rain", "artist":"Cloud", "album":"Sky", "duration_ms":1234, "extension":"mp3"
        });
        let reply = resolve.reply(json!({"stream":stream})).unwrap();
        assert!(!format!("{reply:?}").contains("private"));
        let value = reply.into_value();
        assert_eq!(value["stream"]["title"], "Rain");
        assert!(value["stream"].get("url").is_none());
        assert!(value["stream"].get("artwork").is_none());
        assert!(value["stream"].get("buffered").is_none());
        assert_eq!(value["stream"]["bitrate_kbps"], 192);
        assert_eq!(value["stream"]["album_artist"], "Cloud & Friends");
        assert_eq!(value["stream"]["genre"], "Ambient");
        for field in ["year", "disc", "number"] {
            assert_eq!(value["stream"][field], stream[field]);
            let mut bad = stream.clone();
            bad[field] = json!(0);
            assert!(resolve.reply(json!({"stream":bad})).is_err());
        }
        for (field, invalid) in [
            ("actions", json!(["bad id"])),
            ("buffered", json!(1)),
            ("bitrate_kbps", json!(0)),
            ("artwork", json!("http://img.example.org/a")),
            ("artist_id", json!("https://example.org/a")),
            ("album_id", json!("")),
            ("album_artist", json!(" ")),
            ("genre", json!("ambient\nrock")),
            ("genre", json!("x".repeat(513))),
        ] {
            let mut bad = stream.clone();
            bad[field] = invalid;
            assert!(resolve.reply(json!({"stream":bad})).is_err());
        }
        for url in [
            "http://audio.example.org/song",
            "https://user@audio.example.org/song",
            "https://audio.example.org:443/song",
            "https://127.0.0.1/song",
            "https://[::1]/song",
            "https://audio.example.org/song#fragment",
            "https://audio.example.org/song\\path",
            "https://audio.example.org/song\n",
            &format!("https://audio.example.org/{}", "a".repeat(8192)),
        ] {
            let mut bad = stream.clone();
            bad["url"] = json!(url);
            assert!(resolve.reply(json!({"stream":bad})).is_err());
        }
        for (field, invalid) in [
            ("title", json!(" ")),
            ("artist", json!("a".repeat(513))),
            ("album", json!("a\nb")),
            ("duration_ms", json!(0)),
            ("extension", json!("exe")),
            ("headers", json!({})),
        ] {
            let mut bad = stream.clone();
            bad[field] = invalid;
            assert!(resolve.reply(json!({"stream":bad})).is_err());
        }
        assert!(resolve.reply(json!({"stream":stream,"track_key":"h:abcdef1234567890abcdef1234567890"})).is_err());
        assert!(resolve.reply(json!({"stream":[stream["url"],"Rain","Cloud","Sky",1234,"mp3"]})).is_err());
    }

    #[test]
    fn queue_metadata_batch_radio_and_resolve_accept_only_one_stream_mode() {
        let browse = Request::Browse { tab: "tracks".into(), cursor: None };
        let resolve = Request::Resolve { id: "song".into() };
        for (sequential, buffered) in [(false, false), (true, false), (false, true), (true, true)] {
            let mut stream = json!({"title":"Rain","artist":"Sky","album":"Air","duration_ms":9000,"extension":"flac",
                "sequential":sequential,"buffered":buffered});
            let page = browse.reply(json!({"items":[{"kind":"track","id":"song","title":"Rain","play":true,
                "queue_metadata":stream}]}));
            let batch = metadata_reply(json!([{"stream":stream}]), 1);
            let radio = radio_reply(json!({"items":[{"id":"song","stream":stream}]}), "one");
            stream["url"] = json!("https://audio.example.org/song");
            let playback = resolve.reply(json!({"stream":stream}));
            if sequential && buffered {
                assert!(page.is_err());
                assert!(batch.is_err());
                assert!(radio.is_err());
                assert!(playback.is_err());
                continue;
            }
            let Reply::Playback(Playback::Remote { stream }) = playback.unwrap() else { panic!() };
            let metadata = StreamMetadata::from(stream.as_ref());
            assert_eq!((metadata.sequential, metadata.buffered), (sequential, buffered));
            assert_eq!(json!(stream).get("buffered"), buffered.then_some(&Value::Bool(true)));
            assert_eq!(json!(metadata).get("buffered"), buffered.then_some(&Value::Bool(true)));
            let Reply::Page(page) = page.unwrap() else { panic!() };
            assert_eq!(page.items[0].queue_metadata.as_deref(), Some(&metadata));
            assert_eq!(radio.unwrap().items[0].stream, metadata);
            assert_eq!(batch.unwrap(), [Some(TrackMetadata::Remote { stream: Box::new(metadata) })]);
        }
    }

    #[test]
    fn metadata_keeps_positions_and_rejects_urls_and_invalid_fields() {
        let local = json!({"track_key":"h:abcdef1234567890abcdef1234567890"});
        let mut stream = json!({"title":"Rain","artist":"Sky","album":"Air","duration_ms":9000,"extension":"flac"});
        let page = json!([local,null,{"stream":stream}]);
        let entries = metadata_reply(page.clone(), 3).unwrap();
        assert!(entries[1].is_none());
        assert!(metadata_reply(page, 2).is_err());
        for bad in [json!({"track_key":"invalid"}), json!({"stream":[]}), json!([local]), json!({})] {
            assert!(metadata_reply(json!([bad]), 1).is_err());
        }
        for (field, value) in [("extension", json!("exe")), ("duration_ms", json!(0)), ("title", json!(""))] {
            let mut invalid = stream.clone();
            invalid[field] = value;
            assert!(metadata_reply(json!([{"stream":invalid}]), 1).is_err());
        }
        stream["url"] = json!("https://audio.example.org/temporary");
        assert!(metadata_reply(json!([{"stream":stream}]), 1).is_err());
    }

    #[test]
    fn playback_accepts_only_stable_keys() {
        let resolve = Request::Resolve { id: "t".into() };
        for key in ["h:abcdef1234567890abcdef1234567890", "mb:12345678-1234-1234-1234-123456789abc"] {
            let reply = json!({"track_key":key});
            assert!(resolve.reply(reply.clone()).is_ok());
            assert!(Request::Describe.reply(reply).is_err());
            assert!(resolve.reply(json!({"track_key":key,"path":"/tmp/song"})).is_err());
        }
        for key in ["/tmp/song", "https://example.com/song", "h:123", "mb:00000000-0000-0000-0000-000000000000"] {
            assert!(resolve.reply(json!({"track_key":key})).is_err());
        }
    }
}
