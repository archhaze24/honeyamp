//! Loudness tags and the gain derived from them.
//!
//! This module is pure: it parses tag text and does arithmetic. Reading tags from files is the
//! caller's business, and so is passing the resulting linear gain to the engine.
//!
//! Two tag families exist:
//!
//! - ReplayGain 2.0 (`REPLAYGAIN_{TRACK,ALBUM}_{GAIN,PEAK}`), reference loudness -18 LUFS. Gains
//!   are text such as `-7.03 dB`, peaks are linear amplitudes such as `0.988553`.
//! - Opus R128 (`R128_TRACK_GAIN`, `R128_ALBUM_GAIN`, RFC 7845 section 5.2.1): integers in Q7.8
//!   fixed point, in dB, relative to -23 LUFS. They need [`R128_TO_REPLAYGAIN_DB`] added to
//!   line up with ReplayGain. Some taggers store values relative to -18 LUFS in the same tags
//!   (`rsgain` in Opus mode `r` does), and the tags do not say which convention was used, so the
//!   offset is a setting: [`LoudnessConfig::r128_offset_db`].
//!
//! The output gain in the Opus identification header is not handled here. It is part of the
//! stream, the decoder applies it in every mode, and the tags above are relative to audio that
//! already includes it.
//!
//! ```
//! use honeyamp_audio::loudness::{LoudnessConfig, LoudnessMode, LoudnessTags, resolve};
//!
//! let tags = LoudnessTags::from_text(Some("-7.03 dB"), Some("-6.10 dB"), Some("0.988553"), Some("1.0"), None, None);
//! let gain = resolve(&tags, &LoudnessConfig { mode: LoudnessMode::Album, ..LoudnessConfig::default() });
//! assert!((gain.db - -6.10).abs() < 1e-9);
//! assert!((f64::from(gain.linear) - 10f64.powf(-6.10 / 20.0)).abs() < 1e-6);
//! ```

/// What a spec-conforming `R128_*_GAIN` value needs added to match ReplayGain: the difference
/// between the ReplayGain reference (-18 LUFS) and the EBU R128 reference (-23 LUFS).
pub const R128_TO_REPLAYGAIN_DB: f64 = 5.0;

/// Which of a track's two loudness values to use.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LoudnessMode {
    /// No normalisation: the gain is always 1.
    Off,
    /// Every track is brought to the reference loudness on its own.
    Track,
    /// The album is brought to the reference loudness as a whole, keeping the level differences
    /// between its tracks.
    #[default]
    Album,
}

/// How tag values become a gain.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LoudnessConfig {
    /// Track or album values, or no normalisation at all.
    pub mode: LoudnessMode,
    /// Added to every tagged track, in dB. Untagged tracks are left alone.
    pub preamp_db: f64,
    /// Added to `R128_*_GAIN` values, in dB. [`R128_TO_REPLAYGAIN_DB`] for tags that follow
    /// RFC 7845, 0 for tags that already are relative to -18 LUFS.
    pub r128_offset_db: f64,
    /// Lower the gain where it would push the peak stated in the tags above full scale.
    pub prevent_clipping: bool,
    /// The largest gain, in dB, allowed for a track whose tags state no peak (Opus R128 tags
    /// never do). Only used with `prevent_clipping`. Negative gains pass unchanged.
    pub max_gain_without_peak_db: f64,
}

impl Default for LoudnessConfig {
    fn default() -> Self {
        Self {
            mode: LoudnessMode::Album,
            preamp_db: 0.0,
            r128_offset_db: R128_TO_REPLAYGAIN_DB,
            prevent_clipping: true,
            max_gain_without_peak_db: 0.0,
        }
    }
}

/// The loudness values found in one file, already parsed.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LoudnessTags {
    /// `REPLAYGAIN_TRACK_GAIN` in dB.
    pub replaygain_track_gain: Option<f64>,
    /// `REPLAYGAIN_ALBUM_GAIN` in dB.
    pub replaygain_album_gain: Option<f64>,
    /// `REPLAYGAIN_TRACK_PEAK`, linear.
    pub replaygain_track_peak: Option<f64>,
    /// `REPLAYGAIN_ALBUM_PEAK`, linear.
    pub replaygain_album_peak: Option<f64>,
    /// `R128_TRACK_GAIN`, raw Q7.8.
    pub r128_track_gain: Option<i16>,
    /// `R128_ALBUM_GAIN`, raw Q7.8.
    pub r128_album_gain: Option<i16>,
}

impl LoudnessTags {
    /// Parse the six tag values as they are stored in a file. A missing or unparseable value
    /// becomes `None`.
    pub fn from_text(
        replaygain_track_gain: Option<&str>,
        replaygain_album_gain: Option<&str>,
        replaygain_track_peak: Option<&str>,
        replaygain_album_peak: Option<&str>,
        r128_track_gain: Option<&str>,
        r128_album_gain: Option<&str>,
    ) -> Self {
        Self {
            replaygain_track_gain: replaygain_track_gain.and_then(parse_replaygain_gain),
            replaygain_album_gain: replaygain_album_gain.and_then(parse_replaygain_gain),
            replaygain_track_peak: replaygain_track_peak.and_then(parse_replaygain_peak),
            replaygain_album_peak: replaygain_album_peak.and_then(parse_replaygain_peak),
            r128_track_gain: r128_track_gain.and_then(parse_r128_gain),
            r128_album_gain: r128_album_gain.and_then(parse_r128_gain),
        }
    }

    /// True when the file carries no gain value at all.
    pub fn is_empty(&self) -> bool {
        self.replaygain_track_gain.is_none()
            && self.replaygain_album_gain.is_none()
            && self.r128_track_gain.is_none()
            && self.r128_album_gain.is_none()
    }
}

/// Which tag a gain came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoudnessSource {
    /// No tag was used.
    None,
    /// `REPLAYGAIN_TRACK_GAIN`.
    ReplayGainTrack,
    /// `REPLAYGAIN_ALBUM_GAIN`.
    ReplayGainAlbum,
    /// `R128_TRACK_GAIN`.
    R128Track,
    /// `R128_ALBUM_GAIN`.
    R128Album,
}

/// The gain to play one track with.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Loudness {
    /// The factor to multiply samples with. Exactly 1.0 when nothing is to be changed.
    pub linear: f32,
    /// The same in dB.
    pub db: f64,
    /// The tag value plus the R128 offset and the preamp, in dB, before clipping prevention.
    pub requested_db: f64,
    /// The tag the value came from.
    pub source: LoudnessSource,
    /// The peak that bounded the gain, when the tags state one for the chosen scope.
    pub peak: Option<f64>,
    /// True when clipping prevention lowered the gain.
    pub limited: bool,
    /// True when normalisation is on but the file has no usable gain tag: it plays unchanged.
    pub missing: bool,
}

impl Loudness {
    /// Unity gain.
    pub const UNITY: Self = Self {
        linear: 1.0,
        db: 0.0,
        requested_db: 0.0,
        source: LoudnessSource::None,
        peak: None,
        limited: false,
        missing: false,
    };
}

/// Convert an R128 Q7.8 value to dB.
pub fn q8_to_db(raw: i16) -> f64 {
    f64::from(raw) / 256.0
}

/// Convert dB to a linear amplitude factor.
pub fn db_to_linear(db: f64) -> f64 {
    10f64.powf(db / 20.0)
}

/// Convert a linear amplitude factor to dB.
pub fn linear_to_db(linear: f64) -> f64 {
    20.0 * linear.log10()
}

/// Parse `R128_TRACK_GAIN` or `R128_ALBUM_GAIN`: a decimal integer in the `i16` range.
pub fn parse_r128_gain(text: &str) -> Option<i16> {
    text.trim().parse::<i32>().ok().and_then(|v| i16::try_from(v).ok())
}

/// Parse a ReplayGain gain such as `-7.03 dB`, `+1.5dB` or `-7.03`.
pub fn parse_replaygain_gain(text: &str) -> Option<f64> {
    let t = text.trim();
    let t = match t.len().checked_sub(2) {
        Some(cut) if t.is_char_boundary(cut) && t[cut..].eq_ignore_ascii_case("db") => &t[..cut],
        _ => t,
    };
    let v = t.trim().parse::<f64>().ok()?;
    v.is_finite().then_some(v)
}

/// Parse a ReplayGain peak: a non-negative linear amplitude.
pub fn parse_replaygain_peak(text: &str) -> Option<f64> {
    let v = text.trim().parse::<f64>().ok()?;
    (v.is_finite() && v >= 0.0).then_some(v)
}

/// Decide the gain for one track.
///
/// - [`LoudnessMode::Album`] uses the album values and falls back to the track values;
///   [`LoudnessMode::Track`] is the reverse.
/// - R128 tags win over ReplayGain tags when a file carries both.
/// - The preamp is added to tagged tracks only: a track without gain tags plays unchanged and
///   is reported as [`Loudness::missing`].
/// - With [`LoudnessConfig::prevent_clipping`], a peak tag of the same scope limits the gain to
///   `1 / peak`; without such a tag the gain is capped at
///   [`LoudnessConfig::max_gain_without_peak_db`].
pub fn resolve(tags: &LoudnessTags, config: &LoudnessConfig) -> Loudness {
    #[derive(Clone, Copy)]
    struct Candidate {
        db: f64,
        source: LoudnessSource,
        peak: Option<f64>,
    }

    let r128 = |raw: Option<i16>, source, peak| {
        raw.map(|raw| Candidate { db: q8_to_db(raw) + config.r128_offset_db, source, peak })
    };
    let replaygain = |db: Option<f64>, source, peak| db.map(|db| Candidate { db, source, peak });

    let track = r128(tags.r128_track_gain, LoudnessSource::R128Track, tags.replaygain_track_peak).or(replaygain(
        tags.replaygain_track_gain,
        LoudnessSource::ReplayGainTrack,
        tags.replaygain_track_peak,
    ));
    let album = r128(tags.r128_album_gain, LoudnessSource::R128Album, tags.replaygain_album_peak).or(replaygain(
        tags.replaygain_album_gain,
        LoudnessSource::ReplayGainAlbum,
        tags.replaygain_album_peak,
    ));

    let chosen = match config.mode {
        LoudnessMode::Off => return Loudness::UNITY,
        LoudnessMode::Track => track.or(album),
        LoudnessMode::Album => album.or(track),
    };
    let Some(chosen) = chosen else {
        return Loudness { missing: true, ..Loudness::UNITY };
    };

    let requested_db = chosen.db + config.preamp_db;
    let peak = chosen.peak.filter(|p| *p > 0.0);
    let mut db = requested_db;
    if config.prevent_clipping {
        let ceiling_db = match peak {
            Some(peak) => linear_to_db(1.0 / peak),
            None => config.max_gain_without_peak_db,
        };
        db = db.min(ceiling_db);
    }
    let limited = db < requested_db;
    // Unity must stay exactly 1.0 so that an untouched track remains bit-exact.
    let linear = if db == 0.0 { 1.0 } else { db_to_linear(db) as f32 };
    Loudness { linear, db, requested_db, source: chosen.source, peak, limited, missing: false }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    fn config(mode: LoudnessMode) -> LoudnessConfig {
        LoudnessConfig { mode, ..LoudnessConfig::default() }
    }

    #[test]
    fn r128_parsing_is_q7_8() {
        assert_eq!(parse_r128_gain("-1844"), Some(-1844));
        assert_eq!(parse_r128_gain(" 256 "), Some(256));
        assert_eq!(parse_r128_gain("0"), Some(0));
        assert_eq!(parse_r128_gain("32767"), Some(32767));
        assert_eq!(parse_r128_gain("-32768"), Some(-32768));
        assert_eq!(parse_r128_gain("32768"), None);
        assert_eq!(parse_r128_gain("-7.2"), None);
        assert_eq!(parse_r128_gain("-7 dB"), None);
        assert_eq!(parse_r128_gain(""), None);
        assert!(close(q8_to_db(256), 1.0));
        assert!(close(q8_to_db(-1844), -7.203125));
        assert!(close(q8_to_db(-128), -0.5));
    }

    #[test]
    fn replaygain_text_parsing() {
        assert_eq!(parse_replaygain_gain("-7.03 dB"), Some(-7.03));
        assert_eq!(parse_replaygain_gain("-7.03dB"), Some(-7.03));
        assert_eq!(parse_replaygain_gain("+1.50 dB"), Some(1.5));
        assert_eq!(parse_replaygain_gain("  -0.2 DB "), Some(-0.2));
        assert_eq!(parse_replaygain_gain("3"), Some(3.0));
        assert_eq!(parse_replaygain_gain("dB"), None);
        assert_eq!(parse_replaygain_gain("loud"), None);
        assert_eq!(parse_replaygain_gain("NaN dB"), None);
        assert_eq!(parse_replaygain_gain("я"), None);
        assert_eq!(parse_replaygain_peak("0.988553"), Some(0.988553));
        assert_eq!(parse_replaygain_peak("1.000000"), Some(1.0));
        assert_eq!(parse_replaygain_peak("-0.5"), None);
        assert_eq!(parse_replaygain_peak("peak"), None);
    }

    #[test]
    fn tags_are_parsed_from_text() {
        let tags =
            LoudnessTags::from_text(Some("-7.03 dB"), Some("oops"), Some("0.5"), None, Some("-1914"), Some("-1844"));
        assert_eq!(tags.replaygain_track_gain, Some(-7.03));
        assert_eq!(tags.replaygain_album_gain, None);
        assert_eq!(tags.replaygain_track_peak, Some(0.5));
        assert_eq!(tags.r128_track_gain, Some(-1914));
        assert_eq!(tags.r128_album_gain, Some(-1844));
        assert!(!tags.is_empty());
        assert!(LoudnessTags::default().is_empty());
        // A peak alone is not a gain.
        assert!(LoudnessTags { replaygain_track_peak: Some(1.0), ..Default::default() }.is_empty());
    }

    #[test]
    fn r128_gets_five_db_to_match_replaygain() {
        let tags = LoudnessTags { r128_track_gain: Some(-1844), ..Default::default() };
        let g = resolve(&tags, &config(LoudnessMode::Track));
        assert_eq!(g.source, LoudnessSource::R128Track);
        assert!(close(g.requested_db, -7.203125 + 5.0));
        assert!(close(g.db, -2.203125));
        assert!((f64::from(g.linear) - 10f64.powf(-2.203125 / 20.0)).abs() < 1e-7);
        assert!(!g.missing && !g.limited);
    }

    #[test]
    fn r128_offset_is_a_setting() {
        // A tagger that stores values relative to -18 LUFS: the tag is a ReplayGain value.
        let tags = LoudnessTags { r128_album_gain: Some(-2104), ..Default::default() };
        let as_tagged = resolve(&tags, &LoudnessConfig { r128_offset_db: 0.0, ..config(LoudnessMode::Album) });
        assert_eq!(as_tagged.source, LoudnessSource::R128Album);
        assert!(close(as_tagged.db, -2104.0 / 256.0));
        // The reading of the same tag by the RFC is 5 dB louder.
        let by_the_rfc = resolve(&tags, &config(LoudnessMode::Album));
        assert!(close(by_the_rfc.db - as_tagged.db, 5.0));
        // The offset never applies to ReplayGain tags.
        let tags = LoudnessTags { replaygain_album_gain: Some(-8.0), ..Default::default() };
        assert!(close(resolve(&tags, &config(LoudnessMode::Album)).db, -8.0));
    }

    #[test]
    fn album_and_track_selection() {
        let tags = LoudnessTags {
            replaygain_track_gain: Some(-9.0),
            replaygain_album_gain: Some(-7.0),
            replaygain_track_peak: Some(0.9),
            replaygain_album_peak: Some(0.95),
            ..Default::default()
        };
        let album = resolve(&tags, &config(LoudnessMode::Album));
        assert_eq!(album.source, LoudnessSource::ReplayGainAlbum);
        assert!(close(album.db, -7.0));
        assert_eq!(album.peak, Some(0.95));

        let track = resolve(&tags, &config(LoudnessMode::Track));
        assert_eq!(track.source, LoudnessSource::ReplayGainTrack);
        assert!(close(track.db, -9.0));
        assert_eq!(track.peak, Some(0.9));

        let off = resolve(&tags, &config(LoudnessMode::Off));
        assert_eq!(off, Loudness::UNITY);
        assert_eq!(off.linear, 1.0);
    }

    #[test]
    fn falls_back_to_the_other_scope() {
        let only_track = LoudnessTags { replaygain_track_gain: Some(-4.0), ..Default::default() };
        let g = resolve(&only_track, &config(LoudnessMode::Album));
        assert_eq!(g.source, LoudnessSource::ReplayGainTrack);
        assert!(close(g.db, -4.0));

        let only_album = LoudnessTags { r128_album_gain: Some(-2048), ..Default::default() };
        let g = resolve(&only_album, &config(LoudnessMode::Track));
        assert_eq!(g.source, LoudnessSource::R128Album);
        assert!(close(g.db, -3.0));
    }

    #[test]
    fn untagged_file_plays_unchanged_and_is_flagged() {
        let g = resolve(&LoudnessTags::default(), &LoudnessConfig { preamp_db: 3.0, ..config(LoudnessMode::Album) });
        assert_eq!(g.source, LoudnessSource::None);
        assert_eq!(g.linear, 1.0);
        assert!(g.missing);
        // With normalisation off nothing is missing.
        assert!(!resolve(&LoudnessTags::default(), &config(LoudnessMode::Off)).missing);
    }

    #[test]
    fn r128_wins_over_replaygain_when_both_exist() {
        let tags =
            LoudnessTags { replaygain_album_gain: Some(-1.0), r128_album_gain: Some(-2560), ..Default::default() };
        let g = resolve(&tags, &config(LoudnessMode::Album));
        assert_eq!(g.source, LoudnessSource::R128Album);
        assert!(close(g.db, -5.0));
    }

    #[test]
    fn peak_prevents_clipping_of_positive_gain() {
        let tags =
            LoudnessTags { replaygain_track_gain: Some(6.0), replaygain_track_peak: Some(0.8), ..Default::default() };
        let g = resolve(&tags, &config(LoudnessMode::Track));
        assert!(g.limited);
        assert!(close(g.requested_db, 6.0));
        // 0.8 * gain must land exactly on full scale.
        assert!((f64::from(g.linear) * 0.8 - 1.0).abs() < 1e-6);
        assert!(close(g.db, linear_to_db(1.0 / 0.8)));

        // Switched off, the tag value is used as it is.
        let g = resolve(&tags, &LoudnessConfig { prevent_clipping: false, ..config(LoudnessMode::Track) });
        assert!(!g.limited);
        assert!(close(g.db, 6.0));
    }

    #[test]
    fn peak_does_not_touch_gain_that_cannot_clip() {
        let tags =
            LoudnessTags { replaygain_album_gain: Some(-7.03), replaygain_album_peak: Some(1.0), ..Default::default() };
        let g = resolve(&tags, &config(LoudnessMode::Album));
        assert!(!g.limited);
        assert!(close(g.db, -7.03));

        // A peak above full scale with a gain that already brings it below: untouched.
        let tags =
            LoudnessTags { replaygain_album_gain: Some(-3.0), replaygain_album_peak: Some(1.2), ..Default::default() };
        assert!(!resolve(&tags, &config(LoudnessMode::Album)).limited);

        // The same peak with a smaller cut still clips: limited to 1 / peak.
        let tags =
            LoudnessTags { replaygain_album_gain: Some(-1.0), replaygain_album_peak: Some(1.2), ..Default::default() };
        let g = resolve(&tags, &config(LoudnessMode::Album));
        assert!(g.limited);
        assert!((f64::from(g.linear) * 1.2 - 1.0).abs() < 1e-6);
    }

    #[test]
    fn positive_gain_without_a_peak_is_capped() {
        // A near-silent track tagged +46.5 dB must not be amplified into noise.
        let tags = LoudnessTags { r128_track_gain: Some(10_624), ..Default::default() };
        let g = resolve(&tags, &config(LoudnessMode::Track));
        assert!(close(g.requested_db, 46.5));
        assert!(g.limited);
        assert_eq!(g.peak, None);
        assert!(close(g.db, 0.0));
        assert_eq!(g.linear, 1.0);

        // The cap is a setting, and it only bounds the gain from above.
        let lenient = LoudnessConfig { max_gain_without_peak_db: 6.0, ..config(LoudnessMode::Track) };
        assert!(close(resolve(&tags, &lenient).db, 6.0));
        let quiet = LoudnessTags { r128_track_gain: Some(-256), ..Default::default() };
        let g = resolve(&quiet, &lenient);
        assert!(close(g.db, 4.0));
        assert!(!g.limited);
        let loud = LoudnessTags { r128_track_gain: Some(-3072), ..Default::default() };
        assert!(close(resolve(&loud, &lenient).db, -7.0));
    }

    #[test]
    fn r128_gain_uses_a_peak_tag_of_the_same_scope_when_there_is_one() {
        let tags = LoudnessTags { r128_album_gain: Some(-256), replaygain_album_peak: Some(0.5), ..Default::default() };
        let g = resolve(&tags, &config(LoudnessMode::Album));
        // -1 dB + 5 dB = +4 dB, and a peak of 0.5 leaves 6 dB of headroom.
        assert!(close(g.db, 4.0));
        assert!(!g.limited);
        assert_eq!(g.peak, Some(0.5));
    }

    #[test]
    fn preamp_is_added_before_clipping_prevention() {
        let tags =
            LoudnessTags { replaygain_track_gain: Some(-6.0), replaygain_track_peak: Some(1.0), ..Default::default() };
        let g = resolve(&tags, &LoudnessConfig { preamp_db: 4.0, ..config(LoudnessMode::Track) });
        assert!(close(g.db, -2.0));
        assert!(!g.limited);
        let g = resolve(&tags, &LoudnessConfig { preamp_db: 9.0, ..config(LoudnessMode::Track) });
        assert!(close(g.requested_db, 3.0));
        assert!(close(g.db, 0.0));
        assert!(g.limited);
        assert_eq!(g.linear, 1.0);
    }

    #[test]
    fn zero_peak_is_ignored() {
        let tags =
            LoudnessTags { replaygain_track_gain: Some(-3.0), replaygain_track_peak: Some(0.0), ..Default::default() };
        let g = resolve(&tags, &config(LoudnessMode::Track));
        assert_eq!(g.peak, None);
        assert!(close(g.db, -3.0));
    }
}
