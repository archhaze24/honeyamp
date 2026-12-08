//! The gain a track plays with: the library's raw loudness tags, the gain mode the queue
//! calls for, the playback settings and the peaks measured from waveforms, resolved by the
//! audio crate.

use honeyamp_audio::loudness::{self, LoudnessConfig, LoudnessMode, LoudnessSource, LoudnessTags, MeasuredPeaks};
use honeyamp_library::Loudness;

use crate::config::PlaybackConfig;
use crate::gain::GainMode;

/// Which peak a gain needs: the track's own, or the album's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PeakScope {
    Track,
    Album,
}

/// Resolves the gain of a track with `tags` (none when the track is not in the library).
///
/// `measured` is asked for the measured peaks only when they can matter: a positive gain,
/// with clipping prevention on, whose tags state no peak of its scope. Finding them may
/// read the waveform cache, so a track that does not need them costs nothing.
pub(crate) fn resolve(
    tags: Option<&Loudness>,
    mode: GainMode,
    playback: &PlaybackConfig,
    measured: impl FnOnce(PeakScope) -> MeasuredPeaks,
) -> loudness::Loudness {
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
    let tags = tags
        .map(|tags| LoudnessTags {
            replaygain_track_gain: tags.replaygain_track_gain_db.map(f64::from),
            replaygain_album_gain: tags.replaygain_album_gain_db.map(f64::from),
            replaygain_track_peak: tags.replaygain_track_peak.map(f64::from),
            replaygain_album_peak: tags.replaygain_album_peak.map(f64::from),
            r128_track_gain: tags.r128_track_gain_q8,
            r128_album_gain: tags.r128_album_gain_q8,
        })
        .unwrap_or_default();
    let by_tags = loudness::resolve(&tags, &config);
    let needs_peak = config.prevent_clipping && by_tags.peak.is_none() && by_tags.requested_db > 0.0;
    if !needs_peak {
        return by_tags;
    }
    let scope = match by_tags.source {
        LoudnessSource::R128Album | LoudnessSource::ReplayGainAlbum => PeakScope::Album,
        _ => PeakScope::Track,
    };
    loudness::resolve_with_peaks(&tags, &measured(scope), &config)
}

#[cfg(test)]
mod tests {
    use honeyamp_audio::loudness::PeakOrigin;

    use super::*;

    fn unmeasured(_: PeakScope) -> MeasuredPeaks {
        MeasuredPeaks::default()
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn modes_offsets_and_missing_tags() {
        let playback = PlaybackConfig::default();
        let tags = Loudness { r128_track_gain_q8: Some(-2560), r128_album_gain_q8: Some(-1280), ..Loudness::default() };
        let track = resolve(Some(&tags), GainMode::Track, &playback, unmeasured);
        assert!(close(track.db, -5.0), "-10 dB plus the +5 dB R128 offset: {}", track.db);
        let album = resolve(Some(&tags), GainMode::Album, &playback, unmeasured);
        assert!(close(album.db, 0.0));
        assert_eq!(album.linear, 1.0);
        let relative = PlaybackConfig { r128_offset_db: 0.0, ..PlaybackConfig::default() };
        assert!(close(resolve(Some(&tags), GainMode::Track, &relative, unmeasured).db, -10.0));
        let off = resolve(Some(&tags), GainMode::Off, &playback, unmeasured);
        assert!(!off.missing && off.linear == 1.0);
        let untagged = resolve(Some(&Loudness::default()), GainMode::Album, &playback, unmeasured);
        assert!(untagged.missing && untagged.linear == 1.0);
        assert!(resolve(None, GainMode::Track, &playback, unmeasured).missing);
    }

    /// A quiet Opus album as rsgain tags it relative to -18 LUFS: +9 dB for the track, +7 dB
    /// for the album, no peak tags.
    fn quiet_opus() -> (Loudness, PlaybackConfig) {
        let tags =
            Loudness { r128_track_gain_q8: Some(9 * 256), r128_album_gain_q8: Some(7 * 256), ..Loudness::default() };
        (tags, PlaybackConfig { r128_offset_db: 0.0, ..PlaybackConfig::default() })
    }

    #[test]
    fn a_quiet_track_without_a_known_peak_is_raised_up_to_the_cap() {
        let (tags, playback) = quiet_opus();
        let gain = resolve(Some(&tags), GainMode::Track, &playback, unmeasured);
        assert!(close(gain.db, 6.0) && gain.limited, "{gain:?}");
        assert_eq!(gain.peak_origin, PeakOrigin::None);
        // The old behaviour, for whoever wants it back.
        let strict = PlaybackConfig { max_gain_without_peak_db: 0.0, ..playback.clone() };
        assert!(close(resolve(Some(&tags), GainMode::Track, &strict, unmeasured).db, 0.0));
        // Without clipping prevention the tags are followed as they are.
        let free = PlaybackConfig { prevent_clipping: false, ..playback };
        assert!(close(resolve(Some(&tags), GainMode::Track, &free, unmeasured).db, 9.0));
    }

    #[test]
    fn a_measured_peak_bounds_the_gain_of_its_scope() {
        let (tags, playback) = quiet_opus();
        let playback = PlaybackConfig { max_gain_without_peak_db: 0.0, ..playback };
        let peaks = |scope: PeakScope| match scope {
            PeakScope::Track => MeasuredPeaks { track: Some(0.25), ..MeasuredPeaks::default() },
            PeakScope::Album => MeasuredPeaks { track: Some(0.25), album: Some(0.5), album_complete: true },
        };
        let track = resolve(Some(&tags), GainMode::Track, &playback, peaks);
        assert!(close(track.db, 9.0) && !track.limited, "a quarter of full scale leaves 12 dB: {track:?}");
        assert_eq!(track.peak_origin, PeakOrigin::Measured);
        let album = resolve(Some(&tags), GainMode::Album, &playback, peaks);
        assert!(close(album.db, 20.0 * 2f64.log10()), "the album's loudest track bounds it: {album:?}");
        assert_eq!(album.peak, Some(0.5));
        let rfc = PlaybackConfig { r128_offset_db: 5.0, ..playback.clone() };
        let track = resolve(Some(&tags), GainMode::Track, &rfc, peaks);
        assert!(close(track.requested_db, 14.0));
        assert!(close(track.db, 20.0 * 4f64.log10()), "the offset is applied before the peak limit: {track:?}");
        // Some tracks of the album measured: bounded by them and capped.
        let partly = |_: PeakScope| MeasuredPeaks { track: Some(0.25), album: Some(0.25), album_complete: false };
        let album = resolve(Some(&tags), GainMode::Album, &playback, partly);
        assert_eq!(album.peak_origin, PeakOrigin::PartlyMeasured);
        assert!(close(album.db, 0.0), "{album:?}");
    }

    #[test]
    fn peaks_are_only_looked_for_where_they_matter() {
        let (tags, playback) = quiet_opus();
        let never = |_: PeakScope| -> MeasuredPeaks { panic!("no peak is needed") };
        // A negative gain, a tagged peak, no clipping prevention, no normalisation.
        let loud = Loudness { r128_track_gain_q8: Some(-256), ..Loudness::default() };
        resolve(Some(&loud), GainMode::Track, &playback, never);
        let tagged =
            Loudness { replaygain_track_gain_db: Some(4.0), replaygain_track_peak: Some(0.5), ..Loudness::default() };
        assert_eq!(resolve(Some(&tagged), GainMode::Track, &playback, never).peak_origin, PeakOrigin::Tags);
        let free = PlaybackConfig { prevent_clipping: false, ..playback.clone() };
        resolve(Some(&tags), GainMode::Track, &free, never);
        resolve(Some(&tags), GainMode::Off, &playback, never);
        // The scope asked for follows the gain chosen.
        let asked = std::cell::Cell::new(None);
        resolve(Some(&tags), GainMode::Album, &playback, |scope| {
            asked.set(Some(scope));
            MeasuredPeaks::default()
        });
        assert_eq!(asked.get(), Some(PeakScope::Album));
        let only_track = Loudness { r128_track_gain_q8: Some(256), ..Loudness::default() };
        resolve(Some(&only_track), GainMode::Album, &playback, |scope| {
            asked.set(Some(scope));
            MeasuredPeaks::default()
        });
        assert_eq!(asked.get(), Some(PeakScope::Track), "an album gain that falls back to the track gain");
    }
}
