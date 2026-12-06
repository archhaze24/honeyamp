//! Which loudness value a track is played with.
//!
//! Albums are mastered with intended level differences between their tracks, so the album
//! gain is the normal choice. It only makes sense while the album is heard as a whole: when
//! tracks are shuffled, or a track was queued on its own or what remains of its album in
//! the queue is incomplete, each track is brought to the reference level by its own gain.

use serde::Deserialize;

use crate::queue::Shuffle;

/// The loudness setting of the config file.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum GainSetting {
    /// Play files as they are.
    Off,
    /// Always the album gain.
    Album,
    /// Always the track gain.
    Track,
    /// The album gain while whole albums play in order, the track gain otherwise.
    #[default]
    Auto,
}

impl GainSetting {
    /// The name used in the config file.
    pub fn name(self) -> &'static str {
        match self {
            GainSetting::Off => "off",
            GainSetting::Album => "album",
            GainSetting::Track => "track",
            GainSetting::Auto => "auto",
        }
    }
}

/// The loudness value to apply to one track.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GainMode {
    /// No normalisation.
    Off,
    /// The album gain, falling back to the track gain when the album has none.
    Album,
    /// The track gain.
    Track,
}

/// Chooses the gain for a track.
///
/// `from_whole_album` says whether the track was queued as part of an album that is still
/// complete in the queue ([`Queue::is_from_whole_album`](crate::queue::Queue::is_from_whole_album)).
pub fn choose_gain_mode(setting: GainSetting, shuffle: Shuffle, from_whole_album: bool) -> GainMode {
    match setting {
        GainSetting::Off => GainMode::Off,
        GainSetting::Album => GainMode::Album,
        GainSetting::Track => GainMode::Track,
        GainSetting::Auto if shuffle == Shuffle::Tracks || !from_whole_album => GainMode::Track,
        GainSetting::Auto => GainMode::Album,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_follows_what_the_queue_holds() {
        use GainSetting::Auto;
        assert_eq!(choose_gain_mode(Auto, Shuffle::Off, true), GainMode::Album);
        assert_eq!(choose_gain_mode(Auto, Shuffle::Albums, true), GainMode::Album);
        assert_eq!(choose_gain_mode(Auto, Shuffle::Tracks, true), GainMode::Track);
        assert_eq!(choose_gain_mode(Auto, Shuffle::Off, false), GainMode::Track);
        assert_eq!(choose_gain_mode(Auto, Shuffle::Albums, false), GainMode::Track);
    }

    #[test]
    fn fixed_settings_win() {
        for shuffle in [Shuffle::Off, Shuffle::Tracks, Shuffle::Albums] {
            for whole in [true, false] {
                assert_eq!(choose_gain_mode(GainSetting::Album, shuffle, whole), GainMode::Album);
                assert_eq!(choose_gain_mode(GainSetting::Track, shuffle, whole), GainMode::Track);
                assert_eq!(choose_gain_mode(GainSetting::Off, shuffle, whole), GainMode::Off);
            }
        }
    }
}
