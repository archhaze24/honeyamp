//! Scalar settings in display order. Categories group controls independently of TOML tables.

use std::sync::LazyLock;
use std::time::Duration;

use honeyamp_i18n::Language;

use super::{Config, InactiveFps, MAX_SECONDS, OutputDelaySetting, SettingEdit, SettingValue};
use SettingValue::{Bool, Float, Integer, Text};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PreferenceKind {
    Toggle,
    Choice(&'static [&'static str]),
    Number { min: f64, max: f64, step: f64 },
    Text,
}

macro_rules! preferences {
    ($($name:ident: $category:ident, $section:ident.$key:ident;)+) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum Preference { $($name,)+ }

        impl Preference {
            pub const ALL: &'static [Self] = &[$(Self::$name,)+];

            pub fn category(self) -> &'static str {
                match self { $(Self::$name => stringify!($category),)+ }
            }

            pub fn section(self) -> &'static str {
                match self { $(Self::$name => stringify!($section),)+ }
            }

            pub fn key(self) -> &'static str {
                match self { $(Self::$name => stringify!($key),)+ }
            }
        }
    };
}

preferences! {
    Language: general, appearance.language;
    QuitOnClose: general, appearance.quit_on_close;
    MusicBrainzWarnings: library, library.musicbrainz_warnings;
    BuildCachesAutomatically: library, library.build_caches_automatically;
    FilterOrder: library, appearance.filter_order;
    CoverTint: appearance, appearance.cover_tint;
    UiScale: appearance, appearance.ui_scale;
    FontFamily: appearance, appearance.font_family;
    ReduceMotion: appearance, appearance.reduce_motion;
    Fullscreen: appearance, appearance.fullscreen;
    Waveform: appearance, appearance.waveform;
    Spectrum: appearance, appearance.spectrum;
    TrackpadSidebarSwipes: appearance, appearance.trackpad_sidebar_swipes;
    TrackpadViewSwipes: appearance, appearance.trackpad_view_swipes;
    TrackpadTrackSwipes: appearance, appearance.trackpad_track_swipes;
    PauseAtZeroVolume: playback, playback.pause_at_zero_volume;
    SyncedLyricsOnly: playback, playback.synced_lyrics_only;
    PreviousRestartsAfterSeconds: playback, playback.previous_restarts_after_seconds;
    PlayCountFraction: playback, playback.play_count_fraction;
    PlayCountAfterSeconds: playback, playback.play_count_after_seconds;
    Gain: audio, playback.gain;
    PreampDb: audio, playback.preamp_db;
    R128OffsetDb: audio, playback.r128_offset_db;
    PreventClipping: audio, playback.prevent_clipping;
    MaxGainWithoutPeakDb: audio, playback.max_gain_without_peak_db;
    OutputDelay: audio, playback.output_delay;
    QueueEnd: queue, playback.queue_end;
    Playlists: queue, library.playlists;
    Network: network, network.enabled;
    CheckForUpdates: network, network.check_for_updates;
    AudioCache: network, network.audio_cache_gib;
    StreamAnalysis: network, network.stream_analysis;
    DataSaver: network, network.data_saver;
    ArtistPictures: network, appearance.artist_pictures;
    Power: advanced, appearance.power;
    InactiveFps: advanced, appearance.inactive_fps;
}

impl Preference {
    pub fn kind(self) -> PreferenceKind {
        use PreferenceKind::{Choice, Number, Toggle};
        static LANGUAGES: LazyLock<Vec<&str>> = LazyLock::new(|| Language::choices().map(Language::code).collect());
        match self {
            Self::Language => Choice(&LANGUAGES),
            Self::AudioCache => Number { min: 0., max: f64::from(u16::MAX), step: 1. },
            Self::FilterOrder => Choice(&["relevance", "view"]),
            Self::UiScale => Choice(&["75", "85", "90", "100", "110", "125", "150"]),
            Self::Fullscreen => Choice(&["auto", "native", "borderless"]),
            Self::Gain => Choice(&["auto", "album", "track", "off"]),
            Self::QueueEnd => Choice(&["stop", "next-album", "random-album"]),
            Self::Power => Choice(&["auto", "full", "saver"]),
            Self::PreviousRestartsAfterSeconds => Number { min: 0.0, max: MAX_SECONDS, step: 1.0 },
            Self::PlayCountAfterSeconds => Number { min: 1e-9, max: MAX_SECONDS, step: 1.0 },
            Self::PlayCountFraction => Number { min: f64::MIN_POSITIVE, max: 1.0, step: 0.05 },
            Self::PreampDb | Self::R128OffsetDb => Number { min: -30.0, max: 30.0, step: 0.5 },
            Self::MaxGainWithoutPeakDb => Number { min: 0.0, max: 30.0, step: 0.5 },
            Self::FontFamily | Self::OutputDelay | Self::InactiveFps => PreferenceKind::Text,
            _ => Toggle,
        }
    }

    pub fn value(self, config: &Config) -> SettingValue {
        let appearance = &config.appearance;
        let playback = &config.playback;
        match self {
            Self::Language => Text(appearance.language.code().into()),
            Self::QuitOnClose => Bool(appearance.quit_on_close),
            Self::MusicBrainzWarnings => Bool(config.library.musicbrainz_warnings),
            Self::BuildCachesAutomatically => Bool(config.library.build_caches_automatically.unwrap_or(false)),
            Self::FilterOrder => Text(appearance.filter_order.name().into()),
            Self::CoverTint => Bool(appearance.cover_tint),
            Self::UiScale => Integer(appearance.ui_scale.into()),
            Self::FontFamily => Text(appearance.font_family.clone()),
            Self::ReduceMotion => Bool(appearance.reduce_motion),
            Self::Fullscreen => Text(appearance.fullscreen.name().into()),
            Self::Waveform => Bool(appearance.waveform),
            Self::Spectrum => Bool(appearance.spectrum),
            Self::TrackpadSidebarSwipes => Bool(appearance.trackpad_sidebar_swipes),
            Self::TrackpadViewSwipes => Bool(appearance.trackpad_view_swipes),
            Self::TrackpadTrackSwipes => Bool(appearance.trackpad_track_swipes),
            Self::PauseAtZeroVolume => Bool(playback.pause_at_zero_volume),
            Self::SyncedLyricsOnly => Bool(playback.synced_lyrics_only),
            Self::PreviousRestartsAfterSeconds => Float(playback.previous_restarts_after.as_secs_f64()),
            Self::PlayCountFraction => Float(playback.play_count_fraction),
            Self::PlayCountAfterSeconds => Float(playback.play_count_after.as_secs_f64()),
            Self::Gain => Text(playback.gain.name().into()),
            Self::PreampDb => Float(playback.preamp_db),
            Self::R128OffsetDb => Float(playback.r128_offset_db),
            Self::PreventClipping => Bool(playback.prevent_clipping),
            Self::MaxGainWithoutPeakDb => Float(playback.max_gain_without_peak_db),
            Self::OutputDelay => match playback.output_delay {
                OutputDelaySetting::Auto => Text("auto".into()),
                OutputDelaySetting::Fixed(ms) => Integer(ms.into()),
            },
            Self::QueueEnd => Text(playback.queue_end.name().into()),
            Self::Playlists => Bool(config.library.playlists),
            Self::Network => Bool(config.network.enabled),
            Self::CheckForUpdates => Bool(config.network.check_for_updates.unwrap_or(false)),
            Self::AudioCache => Integer(config.network.audio_cache_gib.into()),
            Self::StreamAnalysis => Bool(config.network.stream_analysis),
            Self::DataSaver => Bool(config.network.data_saver),
            Self::ArtistPictures => Bool(appearance.artist_pictures),
            Self::Power => Text(appearance.power.name().into()),
            Self::InactiveFps => match appearance.inactive_fps {
                InactiveFps::Auto => Text("auto".into()),
                InactiveFps::Fps(fps) => Integer(fps.into()),
            },
        }
    }

    pub fn reset(self) -> SettingEdit {
        SettingEdit { section: self.section(), key: self.key(), value: None }
    }

    /// Converts the text entered in a field or the identifier of a menu item.
    pub fn parse(self, text: &str) -> Result<SettingEdit, String> {
        let text = text.trim();
        let value = match self.kind() {
            PreferenceKind::Toggle => Bool(text.parse().map_err(|_| self.invalid())?),
            PreferenceKind::Number { .. } => Float(text.parse().map_err(|_| self.invalid())?),
            _ => Text(text.into()),
        };
        self.edit(value)
    }

    pub fn edit(self, value: SettingValue) -> Result<SettingEdit, String> {
        use PreferenceKind::{Choice, Number, Toggle};
        let value = match (self, value) {
            (Self::OutputDelay | Self::InactiveFps, Text(s)) if s.eq_ignore_ascii_case("auto") => Text("auto".into()),
            (Self::UiScale | Self::OutputDelay | Self::InactiveFps, Text(s)) => {
                Integer(s.parse().map_err(|_| self.invalid())?)
            }
            (_, Integer(n)) if matches!(self.kind(), Number { .. }) => Float(n as f64),
            (_, value) => value,
        };
        let value = match (self.kind(), value) {
            (Toggle, value @ Bool(_)) => value,
            (Number { min, max, .. }, Float(n)) if (min..=max).contains(&n) => {
                if self == Self::AudioCache {
                    if n.fract() != 0. {
                        return Err(self.invalid());
                    }
                    Integer(n as i64)
                } else if matches!(self, Self::PreviousRestartsAfterSeconds | Self::PlayCountAfterSeconds) {
                    Float(Duration::from_secs_f64(n).as_secs_f64())
                } else {
                    Float(n)
                }
            }
            (Choice(_), Integer(n)) if self == Self::UiScale && (75..=150).contains(&n) => Integer(n),
            (Choice(items), Text(s)) if items.contains(&s.as_str()) => Text(s),
            (PreferenceKind::Text, Text(s)) if !s.trim().is_empty() => Text(s),
            (PreferenceKind::Text, Integer(n)) => match self {
                Self::OutputDelay if (0..=i64::from(OutputDelaySetting::MAX_MS)).contains(&n) => Integer(n),
                Self::InactiveFps if (1..=i64::from(InactiveFps::MAX)).contains(&n) => Integer(n),
                _ => return Err(self.invalid()),
            },
            _ => return Err(self.invalid()),
        };
        Ok(SettingEdit { value: Some(value), ..self.reset() })
    }

    fn invalid(self) -> String {
        format!("invalid value for {}.{}", self.section(), self.key())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::edit_settings;

    #[test]
    fn defaults_use_distinct_recognized_keys() {
        let defaults = Config::default();
        let mut keys = std::collections::HashSet::new();
        let edits: Vec<_> = Preference::ALL
            .iter()
            .map(|&pref| {
                assert!(keys.insert((pref.section(), pref.key())));
                pref.edit(pref.value(&defaults)).unwrap()
            })
            .collect();
        let dir = tempfile::tempdir().unwrap();
        let loaded = edit_settings(&dir.path().join("config.toml"), &edits).unwrap();
        assert!(loaded.warnings.is_empty(), "{:?}", loaded.warnings);
        // Saving these switches as off records explicit choices.
        assert_eq!(defaults.library.build_caches_automatically, None);
        assert_eq!(defaults.network.check_for_updates, None);
        let mut explicit = defaults;
        explicit.library.build_caches_automatically = Some(false);
        explicit.network.check_for_updates = Some(false);
        assert_eq!(loaded.config, explicit);
    }

    #[test]
    fn network_access_and_update_checks_keep_separate_choices() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let offline = [Preference::Network.edit(Bool(false)).unwrap()];
        let loaded = edit_settings(&path, &offline).unwrap();
        assert_eq!(loaded.config.network.check_for_updates, None);
        assert_eq!(loaded, Config::load(&path).unwrap());

        let text = |network, checks| {
            format!("[network]\nenabled = {network}\n# Daily checks\ncheck_for_updates = {checks} # keep\n")
        };
        for checks in [false, true] {
            std::fs::write(&path, text(true, checks)).unwrap();
            let loaded = edit_settings(&path, &offline).unwrap();
            assert_eq!(loaded.config.network.check_for_updates, Some(checks));
            assert_eq!(std::fs::read_to_string(&path).unwrap(), text(false, checks));
            assert_eq!(loaded, Config::load(&path).unwrap());

            let edit = Preference::CheckForUpdates.edit(Bool(!checks)).unwrap();
            let loaded = edit_settings(&path, &[edit]).unwrap();
            assert!(!loaded.config.network.enabled);
            assert_eq!(loaded.config.network.check_for_updates, Some(!checks));
            assert_eq!(std::fs::read_to_string(&path).unwrap(), text(false, !checks));
            assert_eq!(loaded, Config::load(&path).unwrap());
        }
    }

    #[test]
    fn each_control_round_trips_and_resets_without_touching_unknown_keys() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(&path, "[appearance]\nfuture_key = 1\n").unwrap();
        let defaults = Config::default();
        for &pref in Preference::ALL {
            let edits: Vec<_> = match pref.kind() {
                PreferenceKind::Choice(items) => items.iter().map(|item| pref.parse(item).unwrap()).collect(),
                PreferenceKind::Toggle => vec![pref.parse("true").unwrap(), pref.parse("false").unwrap()],
                PreferenceKind::Number { .. } if pref == Preference::AudioCache => {
                    [0, 5, 65535].map(|n| pref.edit(Integer(n)).unwrap()).into()
                }
                PreferenceKind::Number { min, max, .. } => {
                    [min, max, (min + max) / 2.0].map(|n| pref.edit(Float(n)).unwrap()).into()
                }
                PreferenceKind::Text if pref == Preference::FontFamily => vec![pref.parse("Test Font").unwrap()],
                PreferenceKind::Text => vec![pref.parse("42").unwrap(), pref.parse("Auto").unwrap()],
            };
            for edit in edits {
                let expected = edit.value.clone().unwrap();
                let loaded = edit_settings(&path, &[edit]).unwrap();
                assert_eq!(pref.value(&loaded.config), expected, "{pref:?}");
                assert_eq!(loaded.warnings.len(), 1);
                assert_eq!(loaded.warnings[0].key, "appearance.future_key");
            }
            assert_eq!(edit_settings(&path, &[pref.reset()]).unwrap().config, defaults);
        }
    }

    #[test]
    fn rejects_unknown_choices_invalid_numbers_and_wrong_types() {
        use Preference::*;
        for (pref, input) in [
            (AudioCache, "1.5"),
            (AudioCache, "-1"),
            (AudioCache, "65536"),
            (Language, "unknown"),
            (Gain, "loud"),
            (QueueEnd, "next"),
            (PlayCountFraction, "0"),
            (PlayCountAfterSeconds, "0"),
            (PreampDb, "NaN"),
            (R128OffsetDb, "-31"),
            (OutputDelay, "2001"),
            (InactiveFps, "0"),
            (FontFamily, "  "),
            (UiScale, "151"),
        ] {
            assert!(pref.parse(input).is_err(), "{pref:?}");
        }
        assert!(Waveform.edit(Integer(1)).is_err());
        assert!(OutputDelay.edit(Bool(false)).is_err());
    }
}
