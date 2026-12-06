//! The gain a track plays with: the library's raw loudness tags, the gain mode the queue
//! calls for and the playback settings, resolved by the audio crate.

use honeyamp_audio::loudness::{self, LoudnessConfig, LoudnessMode, LoudnessTags};
use honeyamp_library::Loudness;

use crate::config::PlaybackConfig;
use crate::gain::GainMode;

/// Resolves the gain of a track with `tags` (none when the track is not in the library).
pub(crate) fn resolve(tags: Option<&Loudness>, mode: GainMode, playback: &PlaybackConfig) -> loudness::Loudness {
    let config = LoudnessConfig {
        mode: match mode {
            GainMode::Off => LoudnessMode::Off,
            GainMode::Album => LoudnessMode::Album,
            GainMode::Track => LoudnessMode::Track,
        },
        preamp_db: playback.preamp_db,
        r128_offset_db: playback.r128_offset_db,
        prevent_clipping: playback.prevent_clipping,
        max_gain_without_peak_db: playback.max_gain_without_peak_db,
    };
    let tags = tags.map(|tags| LoudnessTags {
        replaygain_track_gain: tags.replaygain_track_gain_db.map(f64::from),
        replaygain_album_gain: tags.replaygain_album_gain_db.map(f64::from),
        replaygain_track_peak: tags.replaygain_track_peak.map(f64::from),
        replaygain_album_peak: tags.replaygain_album_peak.map(f64::from),
        r128_track_gain: tags.r128_track_gain_q8,
        r128_album_gain: tags.r128_album_gain_q8,
    });
    loudness::resolve(&tags.unwrap_or_default(), &config)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modes_offsets_and_missing_tags() {
        let playback = PlaybackConfig::default();
        let tags = Loudness { r128_track_gain_q8: Some(-2560), r128_album_gain_q8: Some(-1280), ..Loudness::default() };
        let track = resolve(Some(&tags), GainMode::Track, &playback);
        assert!((track.db - -5.0).abs() < 1e-9, "-10 dB plus the +5 dB R128 offset: {}", track.db);
        let album = resolve(Some(&tags), GainMode::Album, &playback);
        assert!((album.db - 0.0).abs() < 1e-9);
        assert_eq!(album.linear, 1.0);
        let relative = PlaybackConfig { r128_offset_db: 0.0, ..PlaybackConfig::default() };
        assert!((resolve(Some(&tags), GainMode::Track, &relative).db - -10.0).abs() < 1e-9);
        let off = resolve(Some(&tags), GainMode::Off, &playback);
        assert!(!off.missing && off.linear == 1.0);
        let untagged = resolve(Some(&Loudness::default()), GainMode::Album, &playback);
        assert!(untagged.missing && untagged.linear == 1.0);
        assert!(resolve(None, GainMode::Track, &playback).missing);
    }
}
