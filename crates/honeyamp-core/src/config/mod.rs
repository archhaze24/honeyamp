//! The config file: `config.toml`, written by the user.
//!
//! A missing file means the defaults, and every setting left out has its default. Keys the
//! player does not know are reported as [warnings](ConfigWarning) and ignored, so a typo
//! never stops the player; values it cannot use are [errors](ConfigError) that say where in
//! the file they are. [`default_config_text`] is the documented default file for the user
//! to start from.
//!
//! Where the file lives is decided by [`paths::config_file`](crate::paths::config_file).

mod advanced;
mod edit;
mod hotkeys;
mod links;
mod locate;
mod preferences;
mod roots;
mod template;
mod views;

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::de::Error as _;
use serde::{Deserialize, Deserializer};
use toml::de::DeTable;

use crate::gain::GainSetting;
use crate::history::PlayCountRule;
use crate::keymap::{Keymap, KeymapError, RawKeymap};
use crate::paths::expand_home;
use crate::queue::QueueEndPolicy;

pub use advanced::{AdvancedSetting, advanced_settings, edit_advanced, edit_advanced_checked};
pub use edit::{SettingEdit, SettingValue, edit_settings, edit_settings_and_roots, ensure_config_file};
pub use hotkeys::{HOTKEY_EXAMPLES, HotkeyError, Hotkeys, default_popup_hotkey};
pub use links::{LinkTemplate, Tag, TemplateError, UrlTemplate};
pub use locate::Location;
pub use preferences::{Preference, PreferenceKind};
pub use roots::{RootChange, RootsChanged, change_library_roots, replace_library_roots};
pub use template::default_config_text;
pub use views::{GroupBy, SortKey, SortOrder, View, default_views, find_view, resolve_view};

use locate::{Segment, Target};

/// `[library]`: where the music is.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct LibraryConfig {
    /// The library folders, as written; see [`LibraryConfig::resolved_roots`].
    pub roots: Vec<PathBuf>,
    /// Allow access to playlists without deleting them when disabled.
    pub playlists: bool,
    /// One-based position of the playlist tab, clamped to the available slots.
    pub playlist_position: std::num::NonZeroUsize,
    /// Show the tag notes about missing MusicBrainz IDs (no release ID, artists without
    /// an ID), until `musicbrainz-warnings` changes it.
    pub musicbrainz_warnings: bool,
    /// None until a new setup or an existing listener makes a choice.
    pub build_caches_automatically: Option<bool>,
}

impl Default for LibraryConfig {
    fn default() -> Self {
        LibraryConfig {
            roots: Vec::new(),
            playlists: true,
            playlist_position: std::num::NonZeroUsize::new(5).unwrap(),
            musicbrainz_warnings: false,
            build_caches_automatically: None,
        }
    }
}

/// `[network]`: whether honeyamp may use the network at all.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct NetworkConfig {
    /// Disk budget for authorized audio ranges. Zero disables storage.
    pub audio_cache_gib: u16,
    /// Read ahead through the music cache to analyse the playing stream.
    pub stream_analysis: bool,
    /// Limit speculative requests while preserving normal playback.
    pub data_saver: bool,
    /// Allow network requests from honeyamp and sandboxed plugins after setup.
    /// External plugins can make their own connections regardless of this switch.
    pub enabled: bool,
    /// Check for honeyamp updates daily. None until the user makes a choice.
    pub check_for_updates: Option<bool>,
    /// One music plugin may use its approved HTTPS domain at this private address.
    pub private_server: Option<crate::net::plugin_http::PrivateServer>,
}

impl Default for NetworkConfig {
    fn default() -> Self {
        NetworkConfig {
            audio_cache_gib: 5,
            stream_analysis: true,
            data_saver: false,
            enabled: true,
            check_for_updates: None,
            private_server: None,
        }
    }
}

impl LibraryConfig {
    /// The library folders with a leading `~` expanded to the home folder.
    pub fn resolved_roots(&self) -> Vec<PathBuf> {
        self.roots.iter().map(|root| expand_home(root)).collect()
    }
}

/// `[playback]`: loudness, the queue and play counting.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default)]
pub struct PlaybackConfig {
    /// Which loudness value to apply.
    pub gain: GainSetting,
    /// Added to every tagged track, in dB.
    #[serde(deserialize_with = "decibels")]
    pub preamp_db: f64,
    /// Added to Opus R128 gain tags, in dB: 5 for tags that follow RFC 7845 (-23 LUFS), 0
    /// for tags written relative to -18 LUFS.
    #[serde(deserialize_with = "decibels")]
    pub r128_offset_db: f64,
    /// Lower the gain where the peak would clip: the peak in the tags, or the one measured
    /// when the waveform was computed.
    pub prevent_clipping: bool,
    /// With `prevent_clipping`, the largest positive gain, in dB, while a track's peak is
    /// unknown (no peak tag, not measured yet).
    #[serde(deserialize_with = "positive_decibels")]
    pub max_gain_without_peak_db: f64,
    /// How far the sound is behind what the player renders, for lyrics and visuals:
    /// what the system reports for the output device (with the correction kept per device),
    /// or a fixed delay.
    pub output_delay: OutputDelaySetting,
    /// Pause when the volume is turned down to 0 while a track plays, instead of playing
    /// on unheard. Raising the volume again does not resume: playing is always asked for.
    pub pause_at_zero_volume: bool,
    /// Hide lyrics without timing from playback and library searches.
    pub synced_lyrics_only: bool,
    /// What happens when the queue ends.
    pub queue_end: QueueEndPolicy,
    /// "Previous" restarts the current track once more than this was played.
    #[serde(rename = "previous_restarts_after_seconds", deserialize_with = "seconds")]
    pub previous_restarts_after: Duration,
    /// The share of a track that makes a play.
    #[serde(deserialize_with = "fraction")]
    pub play_count_fraction: f64,
    /// The time heard that makes a play, whatever the track's length.
    #[serde(rename = "play_count_after_seconds", deserialize_with = "positive_seconds")]
    pub play_count_after: Duration,
}

impl Default for PlaybackConfig {
    fn default() -> Self {
        let rule = PlayCountRule::default();
        PlaybackConfig {
            gain: GainSetting::Auto,
            preamp_db: 0.0,
            r128_offset_db: 5.0,
            prevent_clipping: true,
            max_gain_without_peak_db: honeyamp_audio::loudness::DEFAULT_MAX_GAIN_WITHOUT_PEAK_DB,
            output_delay: OutputDelaySetting::Auto,
            pause_at_zero_volume: false,
            synced_lyrics_only: false,
            queue_end: QueueEndPolicy::Stop,
            previous_restarts_after: Duration::from_secs(3),
            play_count_fraction: rule.fraction,
            play_count_after: rule.after,
        }
    }
}

impl PlaybackConfig {
    /// The rule for counting plays.
    pub fn play_count_rule(&self) -> PlayCountRule {
        PlayCountRule { fraction: self.play_count_fraction, after: self.play_count_after }
    }
}

/// `playback.output_delay`: how far the sound reaching the listener is behind what the
/// player renders. Lyrics, the waveform's playhead, the playing track and the spectrum are
/// shown that much later, so that they match what is heard.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OutputDelaySetting {
    /// `"auto"`: what the system reports for the output device, plus the correction kept
    /// for that device ([`Player::set_output_delay_correction`](crate::player::Player::set_output_delay_correction)).
    #[default]
    Auto,
    /// A number of milliseconds, whatever the system reports; device corrections are not
    /// applied.
    Fixed(u32),
}

impl OutputDelaySetting {
    /// The longest fixed delay, and the largest correction either way, in milliseconds.
    pub const MAX_MS: u32 = honeyamp_audio::OutputDelay::MAX_MS;

    /// The value as the config file writes it: `"auto"` or the milliseconds.
    pub fn to_toml(self) -> String {
        match self {
            OutputDelaySetting::Auto => "\"auto\"".to_string(),
            OutputDelaySetting::Fixed(ms) => ms.to_string(),
        }
    }
}

impl<'de> Deserialize<'de> for OutputDelaySetting {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visitor;

        impl serde::de::Visitor<'_> for Visitor {
            type Value = OutputDelaySetting;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                write!(formatter, "\"auto\" or a number of milliseconds from 0 to {}", OutputDelaySetting::MAX_MS)
            }

            fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<OutputDelaySetting, E> {
                if value == "auto" {
                    Ok(OutputDelaySetting::Auto)
                } else {
                    Err(E::custom(format!("an output delay is \"auto\" or a number of milliseconds, not {value:?}")))
                }
            }

            fn visit_i64<E: serde::de::Error>(self, value: i64) -> Result<OutputDelaySetting, E> {
                match u32::try_from(value) {
                    Ok(ms) if ms <= OutputDelaySetting::MAX_MS => Ok(OutputDelaySetting::Fixed(ms)),
                    _ => Err(E::custom(format!(
                        "an output delay must be between 0 and {} milliseconds, not {value}",
                        OutputDelaySetting::MAX_MS
                    ))),
                }
            }

            fn visit_u64<E: serde::de::Error>(self, value: u64) -> Result<OutputDelaySetting, E> {
                self.visit_i64(i64::try_from(value).unwrap_or(i64::MAX))
            }

            fn visit_f64<E: serde::de::Error>(self, value: f64) -> Result<OutputDelaySetting, E> {
                if value.is_finite() && (0.0..=f64::from(OutputDelaySetting::MAX_MS)).contains(&value) {
                    Ok(OutputDelaySetting::Fixed(value.round() as u32))
                } else {
                    Err(E::custom(format!(
                        "an output delay must be between 0 and {} milliseconds, not {value}",
                        OutputDelaySetting::MAX_MS
                    )))
                }
            }
        }

        deserializer.deserialize_any(Visitor)
    }
}

/// `[appearance]`: how the window looks.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct AppearanceConfig {
    /// The font family of the interface.
    #[serde(deserialize_with = "non_empty")]
    pub font_family: String,
    /// Tint the window with the colours of the playing album's cover.
    pub cover_tint: bool,
    /// Replace animations with instant changes.
    pub reduce_motion: bool,
    /// Quit instead of running in the background when the main window closes.
    pub quit_on_close: bool,
    /// Full-screen mode for honeyamp's window controls on macOS.
    pub fullscreen: FullscreenMode,
    /// Two-finger swipes at the window edges show and hide the side panels.
    pub trackpad_sidebar_swipes: bool,
    /// Two-finger swipes over the library grid switch views.
    pub trackpad_view_swipes: bool,
    /// Two-finger swipes over playing details or full-screen lyrics switch tracks.
    pub trackpad_track_swipes: bool,
    /// Show the waveform in the seek bar.
    pub waveform: bool,
    /// Show the spectrum visualiser.
    pub spectrum: bool,
    /// Preferred interface language.
    pub language: honeyamp_i18n::Language,
    /// Interface size in percent.
    pub ui_scale: u16,
    /// The order of what the live filter keeps, until `filter-order` changes it.
    pub filter_order: crate::command::FilterOrder,
    /// How often what moves with the music draws, until `power` changes it.
    pub power: crate::command::PowerSetting,
    /// Show artist pictures and look them up, until `artist-pictures` changes it.
    pub artist_pictures: bool,
    /// The frame rate of a window in the background.
    pub inactive_fps: InactiveFps,
}

impl Default for AppearanceConfig {
    fn default() -> Self {
        AppearanceConfig {
            font_family: "Inter".to_string(),
            cover_tint: true,
            reduce_motion: false,
            quit_on_close: false,
            fullscreen: FullscreenMode::default(),
            trackpad_sidebar_swipes: cfg!(any(target_os = "macos", windows)),
            trackpad_view_swipes: cfg!(any(target_os = "macos", windows)),
            trackpad_track_swipes: cfg!(any(target_os = "macos", windows)),
            waveform: true,
            spectrum: true,
            language: Default::default(),
            ui_scale: 100,
            filter_order: crate::command::FilterOrder::Relevance,
            power: crate::command::PowerSetting::Auto,
            artist_pictures: true,
            inactive_fps: InactiveFps::Auto,
        }
    }
}

/// `appearance.fullscreen` controls how honeyamp enters full screen on macOS.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FullscreenMode {
    /// Use borderless full screen on a display with a notch and native full screen elsewhere.
    #[default]
    Auto,
    /// Enter borderless full screen in the current Space.
    Borderless,
    /// Enter the system's full-screen Space.
    Native,
}

impl FullscreenMode {
    /// The spelling in the TOML file.
    fn name(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Borderless => "borderless",
            Self::Native => "native",
        }
    }
}

/// `appearance.inactive_fps`: the most frames a second a window draws while another
/// application, or another window, is in front.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum InactiveFps {
    /// `"auto"`: as many as in front on mains power, 30 on battery, in Low Power Mode and
    /// with `power = "saver"`.
    #[default]
    Auto,
    /// A number of frames a second, from 1 to [`InactiveFps::MAX`], whatever the power.
    Fps(u32),
}

impl InactiveFps {
    /// The highest rate that can be set.
    pub const MAX: u32 = 240;

    /// The value as the config file writes it: `"auto"` or the number.
    pub fn to_toml(self) -> String {
        match self {
            InactiveFps::Auto => "\"auto\"".to_string(),
            InactiveFps::Fps(fps) => fps.to_string(),
        }
    }
}

impl<'de> Deserialize<'de> for InactiveFps {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visitor;

        impl serde::de::Visitor<'_> for Visitor {
            type Value = InactiveFps;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                write!(formatter, "\"auto\" or a number of frames a second from 1 to {}", InactiveFps::MAX)
            }

            fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<InactiveFps, E> {
                if value == "auto" {
                    Ok(InactiveFps::Auto)
                } else {
                    Err(E::custom(format!("a frame rate is \"auto\" or a number of frames a second, not {value:?}")))
                }
            }

            fn visit_i64<E: serde::de::Error>(self, value: i64) -> Result<InactiveFps, E> {
                match u32::try_from(value) {
                    Ok(fps) if (1..=InactiveFps::MAX).contains(&fps) => Ok(InactiveFps::Fps(fps)),
                    _ => Err(E::custom(format!(
                        "a frame rate must be between 1 and {} frames a second, not {value}",
                        InactiveFps::MAX
                    ))),
                }
            }

            fn visit_u64<E: serde::de::Error>(self, value: u64) -> Result<InactiveFps, E> {
                self.visit_i64(i64::try_from(value).unwrap_or(i64::MAX))
            }
        }

        deserializer.deserialize_any(Visitor)
    }
}

/// The whole config.
#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    /// Startup could not read the user's settings. Missing roots do not revoke consent.
    pub startup_fallback: bool,
    /// `[library]`.
    pub library: LibraryConfig,
    /// `[playback]`.
    pub playback: PlaybackConfig,
    /// `[appearance]`.
    pub appearance: AppearanceConfig,
    /// `[network]`.
    pub network: NetworkConfig,
    /// `[[links]]`, in file order. None by default.
    pub links: Vec<LinkTemplate>,
    /// `[[views]]`, in file order; the first is the main view. Never empty.
    pub views: Vec<View>,
    /// `[keymap]`: the default bindings changed by the file's.
    pub keymap: Keymap,
    /// `[hotkeys]`: the default hotkeys changed by the file's.
    pub hotkeys: Hotkeys,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            startup_fallback: false,
            library: LibraryConfig::default(),
            playback: PlaybackConfig::default(),
            appearance: AppearanceConfig::default(),
            network: NetworkConfig::default(),
            links: Vec::new(),
            views: default_views(),
            keymap: Keymap::default(),
            hotkeys: Hotkeys::default(),
        }
    }
}

/// The file as serde reads it, before the checks that span several values.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct RawConfig {
    library: LibraryConfig,
    playback: PlaybackConfig,
    appearance: AppearanceConfig,
    network: NetworkConfig,
    links: Vec<LinkTemplate>,
    views: Option<Vec<View>>,
    keymap: RawKeymap,
    hotkeys: std::collections::BTreeMap<String, String>,
}

/// A config and what was noticed while reading it.
#[derive(Clone, Debug, PartialEq)]
pub struct LoadedConfig {
    /// The config.
    pub config: Config,
    /// Things in the file that were ignored.
    pub warnings: Vec<ConfigWarning>,
}

/// Something in the config file that was ignored.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("{}unknown key `{key}` ignored", location_prefix(.location))]
pub struct ConfigWarning {
    /// Where the key is written, when it could be found.
    pub location: Option<Location>,
    /// The key as a dotted path: `playback.gian`, `views.1.colour`.
    pub key: String,
}

/// Why a config cannot be used.
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    /// The file exists but cannot be read.
    #[error("cannot read the config file {path}: {source}")]
    Read {
        /// The file.
        path: PathBuf,
        /// The underlying error.
        #[source]
        source: std::io::Error,
    },
    /// The edited file could not be saved.
    #[error("cannot save the config file {path}: {source}")]
    Write {
        /// The file.
        path: PathBuf,
        /// The underlying error.
        #[source]
        source: std::io::Error,
    },
    /// The file can be read but holds something unusable.
    #[error("{}{problem}", location_prefix(.location))]
    Invalid {
        /// Where the problem is, when it could be found.
        location: Option<Location>,
        /// What the problem is.
        problem: ConfigProblem,
    },
}

/// What is wrong in a config file.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ConfigProblem {
    /// Not valid TOML, or a value of the wrong type or out of range.
    #[error("{0}")]
    Value(String),
    /// A key binding that cannot be used.
    #[error(transparent)]
    Keymap(Box<KeymapError>),
    /// A hotkey that cannot be used.
    #[error(transparent)]
    Hotkey(Box<HotkeyError>),
    /// Two views with the same name.
    #[error("there is already a view named {0:?}")]
    DuplicateView(String),
    /// `views = []`.
    #[error("at least one view is needed")]
    NoViews,
}

fn location_prefix(location: &Option<Location>) -> String {
    location.as_ref().map(|location| format!("{location}: ")).unwrap_or_default()
}

impl Config {
    /// Use conservative defaults while the user's network and library settings are unknown.
    pub fn after_load_error() -> Self {
        Self {
            startup_fallback: true,
            network: NetworkConfig { enabled: false, ..NetworkConfig::default() },
            ..Self::default()
        }
    }

    /// Reads the config file at `path`. A missing file gives the defaults.
    pub fn load(path: &Path) -> Result<LoadedConfig, ConfigError> {
        match std::fs::read_to_string(path) {
            Ok(text) => parse(&text, Some(path)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                Ok(LoadedConfig { config: Config::default(), warnings: Vec::new() })
            }
            Err(source) => Err(ConfigError::Read { path: path.to_path_buf(), source }),
        }
    }

    /// Reads a config from TOML text. Locations in errors and warnings have no file.
    pub fn from_toml(text: &str) -> Result<LoadedConfig, ConfigError> {
        parse(text, None)
    }
}

fn parse(text: &str, file: Option<&Path>) -> Result<LoadedConfig, ConfigError> {
    let file = file.map(Path::to_path_buf);
    let at =
        |range: Option<std::ops::Range<usize>>| range.map(|range| Location::of_offset(text, range.start, file.clone()));
    let document = DeTable::parse(text).map_err(|error| ConfigError::Invalid {
        location: at(error.span()),
        problem: ConfigProblem::Value(error.message().to_string()),
    })?;

    let mut ignored: Vec<Vec<Segment>> = Vec::new();
    let deserializer = toml::de::Deserializer::from(document.clone());
    let raw: RawConfig =
        serde_ignored::deserialize(deserializer, |path| ignored.push(segments(&path))).map_err(|error| {
            ConfigError::Invalid {
                location: at(error.span()),
                problem: ConfigProblem::Value(error.message().to_string()),
            }
        })?;

    let locate = |path: &[Segment], target: Target| at(locate::span(document.get_ref(), path, target));
    let invalid = |path: &[Segment], target: Target, problem: ConfigProblem| ConfigError::Invalid {
        location: locate(path, target),
        problem,
    };

    let views = match raw.views {
        None => default_views(),
        Some(views) if views.is_empty() => {
            return Err(invalid(&[Segment::key("views")], Target::Key, ConfigProblem::NoViews));
        }
        Some(views) => views,
    };
    for (index, view) in views.iter().enumerate() {
        let lowered = view.name.to_lowercase();
        if views[..index].iter().any(|earlier| earlier.name.to_lowercase() == lowered) {
            let path = [Segment::key("views"), Segment::Index(index), Segment::key("name")];
            return Err(invalid(&path, Target::Value, ConfigProblem::DuplicateView(view.name.clone())));
        }
    }

    let keymap = Keymap::from_raw(&raw.keymap).map_err(|error| {
        let (path, target) = match &error {
            KeymapError::Leader { .. } => (vec![Segment::key("keymap"), Segment::key("leader")], Target::Value),
            KeymapError::Keys { context, keys, .. } => {
                (vec![Segment::key("keymap"), Segment::key(context.name()), Segment::key(keys)], Target::Key)
            }
            KeymapError::Command { context, keys, .. } => {
                (vec![Segment::key("keymap"), Segment::key(context.name()), Segment::key(keys)], Target::Value)
            }
        };
        invalid(&path, target, ConfigProblem::Keymap(Box::new(error)))
    })?;

    let hotkeys = Hotkeys::from_raw(&raw.hotkeys).map_err(|error| {
        let (keys, target) = match &error {
            HotkeyError::Keys { keys, .. } => (keys.clone(), Target::Key),
            HotkeyError::Command { keys, .. } => (keys.clone(), Target::Value),
        };
        let path = [Segment::key("hotkeys"), Segment::Key(keys)];
        invalid(&path, target, ConfigProblem::Hotkey(Box::new(error)))
    })?;

    let mut warnings: Vec<ConfigWarning> = ignored
        .iter()
        .map(|path| ConfigWarning { location: locate(path, Target::Key), key: locate::dotted(path) })
        .collect();
    // Serde visits keys in sorted order; the file order reads better.
    warnings.sort_by_key(|warning| warning.location.as_ref().map_or((usize::MAX, 0), |l| (l.line, l.column)));
    let config = Config {
        startup_fallback: false,
        library: raw.library,
        playback: raw.playback,
        appearance: raw.appearance,
        network: raw.network,
        links: raw.links,
        views,
        keymap,
        hotkeys,
    };
    Ok(LoadedConfig { config, warnings })
}

/// The steps of an ignored key's path, skipping the wrappers serde adds.
fn segments(path: &serde_ignored::Path<'_>) -> Vec<Segment> {
    let mut segments = Vec::new();
    let mut current = path;
    loop {
        current = match current {
            serde_ignored::Path::Root => break,
            serde_ignored::Path::Map { parent, key } => {
                segments.push(Segment::Key(key.clone()));
                parent
            }
            serde_ignored::Path::Seq { parent, index } => {
                segments.push(Segment::Index(*index));
                parent
            }
            serde_ignored::Path::Some { parent }
            | serde_ignored::Path::NewtypeStruct { parent }
            | serde_ignored::Path::NewtypeVariant { parent } => parent,
        };
    }
    segments.reverse();
    segments
}

/// A float within a range, for `deserialize_with`.
fn ranged<'de, D: Deserializer<'de>>(deserializer: D, min: f64, max: f64, what: &str) -> Result<f64, D::Error> {
    let value = f64::deserialize(deserializer)?;
    if value.is_finite() && (min..=max).contains(&value) {
        Ok(value)
    } else {
        Err(D::Error::custom(format!("{what} must be between {min} and {max}, not {value}")))
    }
}

fn decibels<'de, D: Deserializer<'de>>(deserializer: D) -> Result<f64, D::Error> {
    ranged(deserializer, -30.0, 30.0, "a gain in dB")
}

fn positive_decibels<'de, D: Deserializer<'de>>(deserializer: D) -> Result<f64, D::Error> {
    ranged(deserializer, 0.0, 30.0, "a gain cap in dB")
}

fn fraction<'de, D: Deserializer<'de>>(deserializer: D) -> Result<f64, D::Error> {
    let value = ranged(deserializer, 0.0, 1.0, "a fraction")?;
    if value == 0.0 {
        return Err(D::Error::custom("a fraction must be above 0"));
    }
    Ok(value)
}

/// The longest time any setting takes: a day.
const MAX_SECONDS: f64 = 86_400.0;

fn seconds<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Duration, D::Error> {
    ranged(deserializer, 0.0, MAX_SECONDS, "a time in seconds").map(Duration::from_secs_f64)
}

fn positive_seconds<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Duration, D::Error> {
    let duration = seconds(deserializer)?;
    if duration.is_zero() {
        return Err(D::Error::custom("a time in seconds must be above 0"));
    }
    Ok(duration)
}

fn non_empty<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    let value = String::deserialize(deserializer)?;
    if value.trim().is_empty() {
        return Err(D::Error::custom("must not be empty"));
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::{Command, Direction};
    use crate::keymap::{Context, KeyMatch};
    use crate::keys::{KeyStroke, KeyTokens};

    fn load(text: &str) -> LoadedConfig {
        Config::from_toml(text).unwrap_or_else(|e| panic!("{e}"))
    }

    #[test]
    fn musicbrainz_notes_are_opt_in_and_keep_explicit_settings() {
        for text in ["", "[library]", &default_config_text()] {
            assert!(!load(text).config.library.musicbrainz_warnings);
        }
        for enabled in [true, false] {
            let config = load(&format!("[library]\nmusicbrainz_warnings = {enabled}"));
            assert!(config.warnings.is_empty());
            assert_eq!(config.config.library.musicbrainz_warnings, enabled);
        }
    }

    #[test]
    fn update_checks_are_off_until_the_user_chooses() {
        for text in ["", "[network]\nenabled = false", &default_config_text()] {
            let config = load(text).config;
            assert_eq!(config.network.check_for_updates, None);
            assert_eq!(Preference::CheckForUpdates.value(&config), SettingValue::Bool(false));
        }
        assert!(Config::from_toml("[network]\ncheck_for_updates = \"true\"").is_err());
    }

    #[test]
    fn stream_analysis_is_opt_out() {
        assert!(Config::default().network.stream_analysis);
        let loaded = load("[network]\nstream_analysis = false");
        assert!(loaded.warnings.is_empty());
        assert!(!loaded.config.network.stream_analysis);
    }

    #[test]
    fn audio_budget_accepts_whole_gibibytes_including_zero() {
        assert_eq!(Config::default().network.audio_cache_gib, 5);
        for value in [0, 1, 25, u16::MAX] {
            let loaded = load(&format!("[network]\naudio_cache_gib = {value}"));
            assert!(loaded.warnings.is_empty());
            assert_eq!(loaded.config.network.audio_cache_gib, value);
        }
        for invalid in ["-1", "1.5", "65536"] {
            assert!(Config::from_toml(&format!("[network]\naudio_cache_gib = {invalid}")).is_err());
        }
    }

    fn error(text: &str) -> (Option<(usize, usize)>, ConfigProblem) {
        match Config::from_toml(text) {
            Err(ConfigError::Invalid { location, problem }) => (location.map(|l| (l.line, l.column)), problem),
            other => panic!("expected an error, got {other:?}"),
        }
    }

    #[test]
    fn empty_text_and_missing_file_mean_defaults() {
        let loaded = load("");
        assert_eq!(loaded.config, Config::default());
        assert!(loaded.warnings.is_empty());
        let dir = tempfile::tempdir().expect("temp dir");
        let loaded = Config::load(&dir.path().join("config.toml")).expect("defaults");
        assert_eq!(loaded.config, Config::default());
        // A folder where the file should be cannot be read.
        assert!(matches!(Config::load(dir.path()), Err(ConfigError::Read { .. })));
    }

    #[test]
    fn defaults() {
        let config = Config::default();
        assert_eq!(config.playback.gain, GainSetting::Auto);
        assert_eq!(config.playback.r128_offset_db, 5.0);
        assert_eq!(config.playback.queue_end, QueueEndPolicy::Stop);
        assert_eq!(config.playback.previous_restarts_after, Duration::from_secs(3));
        assert_eq!(config.playback.play_count_rule(), PlayCountRule::default());
        assert!(config.playback.prevent_clipping);
        assert_eq!(config.playback.max_gain_without_peak_db, 6.0);
        assert_eq!(config.playback.output_delay, OutputDelaySetting::Auto);
        assert!(!config.playback.pause_at_zero_volume);
        assert!(!config.playback.synced_lyrics_only);
        assert_eq!(config.appearance.font_family, "Inter");
        assert_eq!(config.appearance.fullscreen, FullscreenMode::Auto);
        assert!(config.links.is_empty());
        assert_eq!(config.views[0].name, "Albums");
        assert_eq!(config.keymap.leader().to_string(), ",");
    }

    #[test]
    fn the_default_file_reads_back_as_the_defaults() {
        let text = default_config_text();
        let template: toml::Table = text.parse().unwrap();
        assert_eq!(template["appearance"]["fullscreen"].as_str(), Some("auto"));
        assert_eq!(template["library"]["playlist_position"].as_integer(), Some(5));
        assert_eq!(template["network"]["audio_cache_gib"].as_integer(), Some(5));
        assert_eq!(template["network"]["stream_analysis"].as_bool(), Some(true));
        assert_eq!(template["network"]["data_saver"].as_bool(), Some(false));
        let loaded = load(&text);
        assert_eq!(loaded.config, Config::default());
        assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
    }

    #[test]
    fn trackpad_swipes_default_on_for_macos_and_windows_and_can_be_turned_off() {
        let enabled = |appearance: AppearanceConfig| {
            [appearance.trackpad_sidebar_swipes, appearance.trackpad_view_swipes, appearance.trackpad_track_swipes]
        };
        assert_eq!(enabled(load("").config.appearance), [cfg!(any(target_os = "macos", windows)); 3]);
        let explicit = "[appearance]\ntrackpad_sidebar_swipes = false\ntrackpad_view_swipes = false\ntrackpad_track_swipes = false";
        assert_eq!(enabled(load(explicit).config.appearance), [false; 3]);
    }

    #[test]
    fn the_commented_examples_are_valid() {
        // Uncommenting the example links and bindings gives a valid file.
        let mut in_bindings = false;
        let text: String = default_config_text()
            .lines()
            .map(|line| {
                in_bindings |= line == "# The default bindings:";
                match line.strip_prefix("# ") {
                    Some(rest) if ["[[links]]", "label = ", "url = "].iter().any(|start| rest.starts_with(start)) => {
                        rest.to_string()
                    }
                    Some(rest) if in_bindings && (rest.starts_with("[keymap.") || rest.starts_with('"')) => {
                        rest.to_string()
                    }
                    _ => line.to_string(),
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        let loaded = load(&text);
        assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
        let labels: Vec<&str> = loaded.config.links.iter().map(|link| link.label.as_str()).collect();
        assert_eq!(labels, ["Artist on RateYourMusic", "Lyrics on Genius"]);
        assert_eq!(loaded.config.keymap, Keymap::default());
    }

    #[test]
    fn a_full_file() {
        let text = r#"
            [library]
            roots = ["~/Music", "/srv/music"]

            [playback]
            gain = "track"
            preamp_db = -2
            r128_offset_db = 0.0
            queue_end = "random-album"
            previous_restarts_after_seconds = 5
            play_count_fraction = 0.8
            play_count_after_seconds = 120.5

            [appearance]
            font_family = "IBM Plex Sans"
            cover_tint = false

            [[links]]
            label = "Lyrics on Genius"
            url = "https://genius.com/search?q={artist}%20{title}"

            [[views]]
            name = "By decade"
            group = "decade"
            sort = "year"
            order = "descending"

            [keymap]
            leader = ","

            [keymap.grid]
            "<leader> j" = "seek +30"
            "o" = ""
        "#;
        let config = load(text).config;
        assert_eq!(config.library.roots, [PathBuf::from("~/Music"), PathBuf::from("/srv/music")]);
        if let Some(home) = dirs::home_dir() {
            assert_eq!(config.library.resolved_roots()[0], home.join("Music"));
        }
        assert_eq!(config.playback.gain, GainSetting::Track);
        assert_eq!(config.playback.preamp_db, -2.0);
        assert_eq!(config.playback.r128_offset_db, 0.0);
        assert_eq!(config.playback.queue_end, QueueEndPolicy::RandomAlbum);
        assert_eq!(config.playback.previous_restarts_after, Duration::from_secs(5));
        assert_eq!(
            config.playback.play_count_rule(),
            PlayCountRule { fraction: 0.8, after: Duration::from_millis(120_500) }
        );
        assert!(config.playback.prevent_clipping, "left out, so default");
        assert_eq!(config.appearance.font_family, "IBM Plex Sans");
        assert!(!config.appearance.cover_tint);
        assert!(config.appearance.waveform);
        assert_eq!(config.links.len(), 1);
        assert_eq!(config.views.len(), 1);
        assert_eq!(config.views[0].group, GroupBy::Decade);
        assert_eq!(config.views[0].group_order, SortOrder::Ascending);
        let keys = |text: &str| text.parse::<KeyTokens>().expect("keys").resolve(config.keymap.leader()).0;
        assert_eq!(
            config.keymap.lookup(Context::Grid, &keys(", j")),
            KeyMatch::Command(&Command::Seek(crate::command::Change::By(30_000)))
        );
        assert_eq!(config.keymap.lookup(Context::Grid, &keys("o")), KeyMatch::None);
        assert_eq!(config.keymap.lookup(Context::Grid, &keys("j")), KeyMatch::Command(&Command::Move(Direction::Down)));
        assert_eq!(config.keymap.leader(), ",".parse::<KeyStroke>().expect("key"));
    }

    #[test]
    fn unknown_keys_are_warnings_with_locations() {
        let text = "[playback]\ngian = \"album\"\n\n[colours]\naccent = 1\n\n[[views]]\nname = \"A\"\ncolour = \"red\"\n\n[keymap.gird]\nj = \"next\"\n";
        let loaded = load(text);
        let found: Vec<(String, Option<usize>)> =
            loaded.warnings.iter().map(|w| (w.key.clone(), w.location.as_ref().map(|l| l.line))).collect();
        assert_eq!(
            found,
            [
                ("playback.gian".to_string(), Some(2)),
                ("colours".to_string(), Some(4)),
                ("views.0.colour".to_string(), Some(9)),
                ("keymap.gird".to_string(), Some(11)),
            ]
        );
        assert_eq!(loaded.warnings[0].to_string(), "line 2, column 1: unknown key `playback.gian` ignored");
        assert_eq!(loaded.config.playback, PlaybackConfig::default());
    }

    #[test]
    fn invalid_values_are_errors_with_locations() {
        let (location, problem) = error("[playback]\ngain = \"loud\"\n");
        assert_eq!(location, Some((2, 8)));
        assert!(matches!(&problem, ConfigProblem::Value(m) if m.contains("loud")), "{problem}");

        assert_eq!(error("[playback]\npreamp_db = 99\n").0, Some((2, 13)));
        assert_eq!(error("[playback]\npreamp_db = \"loud\"\n").0, Some((2, 13)));
        assert_eq!(error("[playback]\nplay_count_fraction = 0\n").0, Some((2, 23)));
        assert_eq!(error("[playback]\nplay_count_after_seconds = 0\n").0, Some((2, 28)));
        assert_eq!(error("[playback]\nprevious_restarts_after_seconds = -1\n").0, Some((2, 35)));
        assert_eq!(error("[playback]\nmax_gain_without_peak_db = -1\n").0, Some((2, 28)));
        assert_eq!(error("[appearance]\nfont_family = \" \"\n").0, Some((2, 15)));
        assert_eq!(error("[appearance]\nwaveform = \"yes\"\n").0, Some((2, 12)));
        assert_eq!(error("[library]\nroots = \"/music\"\n").0, Some((2, 9)));
        // Syntax errors.
        assert_eq!(error("[playback\n").0.map(|(line, _)| line), Some(1));
        assert_eq!(error("a = 1\na = 2\n").0.map(|(line, _)| line), Some(2));
    }

    #[test]
    fn the_output_delay_is_auto_or_milliseconds() {
        let delay = |text: &str| load(&format!("[playback]\noutput_delay = {text}\n")).config.playback.output_delay;
        assert_eq!(delay("\"auto\""), OutputDelaySetting::Auto);
        assert_eq!(delay("0"), OutputDelaySetting::Fixed(0));
        assert_eq!(delay("180"), OutputDelaySetting::Fixed(180));
        assert_eq!(delay("2000"), OutputDelaySetting::Fixed(2000));
        assert_eq!(delay("120.4"), OutputDelaySetting::Fixed(120));
        for value in [OutputDelaySetting::Auto, OutputDelaySetting::Fixed(250)] {
            assert_eq!(delay(&value.to_toml()), value, "written as the file has it");
        }
        for (text, problem) in [
            ("\"Auto\"", "\"Auto\""),
            ("\"180 ms\"", "\"180 ms\""),
            ("-1", "-1"),
            ("2001", "2001"),
            ("2000.6", "2000.6"),
            ("nan", "NaN"),
            ("true", "auto"),
        ] {
            let (location, found) = error(&format!("[playback]\noutput_delay = {text}\n"));
            assert_eq!(location, Some((2, 16)), "{text}");
            assert!(found.to_string().contains(problem), "{text}: {found}");
        }
    }

    #[test]
    fn fullscreen_mode() {
        assert_eq!(load("[appearance]\n").config.appearance.fullscreen, FullscreenMode::Auto);
        for (text, mode) in [
            ("auto", FullscreenMode::Auto),
            ("borderless", FullscreenMode::Borderless),
            ("native", FullscreenMode::Native),
        ] {
            let loaded = load(&format!("[appearance]\nfullscreen = \"{text}\"\n"));
            assert_eq!(loaded.config.appearance.fullscreen, mode);
            assert!(loaded.warnings.is_empty());
        }
        for text in ["\"windowed\"", "\"Auto\"", "true"] {
            let (location, _) = error(&format!("[appearance]\nfullscreen = {text}\n"));
            assert_eq!(location, Some((2, 14)), "{text}");
        }
    }

    #[test]
    fn power_and_background_frame_rate() {
        let appearance = |text: &str| load(&format!("[appearance]\n{text}\n")).config.appearance;
        assert_eq!(appearance("").power, crate::command::PowerSetting::Auto);
        assert_eq!(appearance("power = \"saver\"").power, crate::command::PowerSetting::Saver);
        assert_eq!(appearance("").inactive_fps, InactiveFps::Auto);
        assert_eq!(appearance("inactive_fps = 60").inactive_fps, InactiveFps::Fps(60));
        for value in [InactiveFps::Auto, InactiveFps::Fps(24)] {
            assert_eq!(appearance(&format!("inactive_fps = {}", value.to_toml())).inactive_fps, value);
        }
        for text in ["0", "241", "\"full\"", "-5"] {
            let (location, _) = error(&format!("[appearance]\ninactive_fps = {text}\n"));
            assert_eq!(location, Some((2, 16)), "{text}");
        }
        assert!(error("[appearance]\npower = \"turbo\"\n").0.is_some());
    }

    #[test]
    fn link_and_view_errors() {
        let (location, problem) = error("[[links]]\nlabel = \"x\"\nurl = \"https://x/{artst}\"\n");
        assert_eq!(location, Some((3, 7)));
        assert!(problem.to_string().contains("unknown placeholder `{artst}`"), "{problem}");
        let (location, problem) = error("[[links]]\nurl = \"https://x/\"\n");
        assert!(problem.to_string().contains("label"), "{problem}");
        assert_eq!(location.map(|(line, _)| line), Some(1));

        let (location, problem) = error("[[views]]\nname = \"A\"\n[[views]]\nname = \"a\"\n");
        assert_eq!(location, Some((4, 8)));
        assert_eq!(problem, ConfigProblem::DuplicateView("a".into()));
        assert_eq!(error("views = []\n"), (Some((1, 1)), ConfigProblem::NoViews));
        assert_eq!(error("[[views]]\nname = \"A\"\ngroup = \"mood\"\n").0, Some((3, 9)));
        assert_eq!(error("[[views]]\nname = \"A\"\nsort = \"rating\"\n").0, Some((3, 8)));
    }

    #[test]
    fn keymap_errors_point_at_the_binding() {
        let (location, problem) = error("[keymap.grid]\nj = \"move down\"\n\"<Nope>\" = \"next\"\n");
        assert_eq!(location, Some((3, 1)));
        assert!(matches!(problem, ConfigProblem::Keymap(ref error) if matches!(**error, KeymapError::Keys { .. })));
        let (location, problem) = error("[keymap.queue]\nx = \"remove-everything\"\n");
        assert_eq!(location, Some((2, 5)));
        assert!(problem.to_string().contains("unknown command `remove-everything`"), "{problem}");
        let (location, _) = error("[keymap]\nleader = \"<C-x> y\"\n");
        assert_eq!(location, Some((2, 10)));
        let (location, problem) = error("[keymap]\ncommand-modifier = \"shift\"\n");
        assert_eq!(location, Some((2, 20)));
        assert!(problem.to_string().contains("shift"));
        let error = Config::load(Path::new("/nonexistent/honeyamp/config.toml"));
        assert!(error.is_ok(), "a missing file is not an error");
    }

    #[test]
    fn keymap_command_modifier_sets_the_physical_shortcut() {
        for (setting, pc_key) in [("alt", "<A-x>"), ("ctrl", "<C-x>"), ("super", "<D-x>")] {
            let loaded =
                load(&format!("[keymap]\ncommand-modifier = \"{setting}\"\n[keymap.grid]\n\"<D-x>\" = \"stop\""));
            assert!(loaded.warnings.is_empty());
            let key = if cfg!(target_os = "macos") { "<D-x>" } else { pc_key };
            assert_eq!(
                loaded.config.keymap.lookup(Context::Grid, &[key.parse().unwrap()]),
                KeyMatch::Command(&Command::Stop)
            );
        }
    }

    #[test]
    fn hotkeys() {
        let config = load("[hotkeys]\n\"<A-Space>\" = \"\"\n\"<C-A-p>\" = \"play-pause\"\n").config;
        let key = |text: &str| text.parse::<KeyStroke>().expect("key");
        assert_eq!(config.hotkeys.get(&key("<A-Space>")), None);
        assert_eq!(config.hotkeys.get(&key("<C-A-p>")), Some(&Command::PlayPause));
        assert_eq!(Config::default().hotkeys.get(&key(default_popup_hotkey().0)), Some(&Command::ToggleSearchPopup));
        let (location, problem) = error("[hotkeys]\n\"g g\" = \"next\"\n");
        assert_eq!(location, Some((2, 1)));
        assert!(matches!(&problem, ConfigProblem::Hotkey(e) if matches!(**e, HotkeyError::Keys { .. })), "{problem}");
        let (location, _) = error("[hotkeys]\n\"<F8>\" = \"nxet\"\n");
        assert_eq!(location, Some((2, 10)));
    }

    #[test]
    fn errors_name_the_file() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "[playback]\ngain = 3\n").expect("written");
        let message = Config::load(&path).expect_err("invalid").to_string();
        assert!(message.starts_with(&format!("{}:2:8: ", path.display())), "{message}");
    }
}
