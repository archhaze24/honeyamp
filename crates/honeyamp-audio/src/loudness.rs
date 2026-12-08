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
//! A positive gain may push the peaks of a quiet track over full scale. ReplayGain peak tags
//! say how far it can go; R128 tags carry no peak, so [`resolve_with_peaks`] also takes peaks
//! the caller measured itself ([`MeasuredPeaks`]), and caps the gain while no peak is known.
//! What still goes over is turned down by the device output's limiter instead of clipping.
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
    /// Lower the gain where it would push the peak above full scale: the peak stated in the
    /// tags, or the one measured ([`MeasuredPeaks`]) when the tags state none.
    pub prevent_clipping: bool,
    /// The largest gain, in dB, allowed while the peak is unknown: the tags state none (Opus
    /// R128 tags never do) and it was not measured either. Only used with
    /// `prevent_clipping`; a known peak replaces it. Negative gains pass unchanged.
    pub max_gain_without_peak_db: f64,
}

/// The default of [`LoudnessConfig::max_gain_without_peak_db`]: enough to bring most quiet
/// recordings to the reference level, little enough that the peaks it may push over full
/// scale are a short, light job for the output's limiter until the real peak is known.
pub const DEFAULT_MAX_GAIN_WITHOUT_PEAK_DB: f64 = 6.0;

impl Default for LoudnessConfig {
    fn default() -> Self {
        Self {
            mode: LoudnessMode::Album,
            preamp_db: 0.0,
            r128_offset_db: R128_TO_REPLAYGAIN_DB,
            prevent_clipping: true,
            max_gain_without_peak_db: DEFAULT_MAX_GAIN_WITHOUT_PEAK_DB,
        }
    }
}

/// Sample peaks that the player measured itself, for files whose tags state none.
///
/// A player that decodes whole tracks anyway (for a waveform, say) knows each track's sample
/// peak. Measure it after the decoder applies any Opus header gain, before normalisation.
/// The album peak is the highest peak of the album's tracks, which is only certain
/// once every track was measured: until then it is a lower bound.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MeasuredPeaks {
    /// The sample peak of the track, linear, 1.0 is full scale.
    pub track: Option<f64>,
    /// The highest sample peak among the album's tracks that were measured, linear.
    pub album: Option<f64>,
    /// Whether every track of the album was measured, which makes `album` the album's peak.
    pub album_complete: bool,
}

/// Where the peak that bounds a gain came from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PeakOrigin {
    /// No peak is known: with clipping prevention the gain is capped at
    /// [`LoudnessConfig::max_gain_without_peak_db`].
    #[default]
    None,
    /// A ReplayGain peak tag of the scope of the gain.
    Tags,
    /// Measured: the track's own peak, or the album's with every track measured.
    Measured,
    /// The album peak of the tracks measured so far, while others were not: the gain is
    /// bounded by it and also capped as if no peak were known.
    PartlyMeasured,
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
    /// The peak of the chosen scope that bounds the gain: from the tags, or measured.
    pub peak: Option<f64>,
    /// Where [`peak`](Self::peak) came from.
    pub peak_origin: PeakOrigin,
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
        peak_origin: PeakOrigin::None,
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
///
/// This is [`resolve_with_peaks`] without any measured peak.
pub fn resolve(tags: &LoudnessTags, config: &LoudnessConfig) -> Loudness {
    resolve_with_peaks(tags, &MeasuredPeaks::default(), config)
}

/// Decide the gain for one track, as [`resolve`] does, using the peaks the player measured
/// where the tags state none for the scope of the chosen gain.
///
/// With [`LoudnessConfig::prevent_clipping`], the peak bounds the gain to `1 / peak`. A tag
/// wins over a measurement. A measured track peak, or an album peak with every track of the
/// album measured, is as good as a tag. An album peak of only some tracks bounds the gain as
/// well, and the cap for an unknown peak still applies on top, since the tracks not measured
/// may be louder. Without any peak the gain is capped at
/// [`LoudnessConfig::max_gain_without_peak_db`].
///
/// ```
/// use honeyamp_audio::loudness::{LoudnessConfig, LoudnessMode, LoudnessTags, MeasuredPeaks, PeakOrigin, resolve_with_peaks};
///
/// // A quiet Opus track: +9 dB by its R128 tag (with the RFC's +5 dB), no peak tag.
/// let tags = LoudnessTags { r128_track_gain: Some(4 * 256), ..LoudnessTags::default() };
/// let config = LoudnessConfig { mode: LoudnessMode::Track, ..LoudnessConfig::default() };
/// // Unknown peak: capped at 6 dB.
/// assert_eq!(resolve_with_peaks(&tags, &MeasuredPeaks::default(), &config).db, 6.0);
/// // Measured at a quarter of full scale: the whole 9 dB fit.
/// let measured = MeasuredPeaks { track: Some(0.25), ..MeasuredPeaks::default() };
/// let gain = resolve_with_peaks(&tags, &measured, &config);
/// assert_eq!((gain.db, gain.peak_origin), (9.0, PeakOrigin::Measured));
/// ```
pub fn resolve_with_peaks(tags: &LoudnessTags, measured: &MeasuredPeaks, config: &LoudnessConfig) -> Loudness {
    #[derive(Clone, Copy)]
    enum Scope {
        Track,
        Album,
    }

    #[derive(Clone, Copy)]
    struct Candidate {
        db: f64,
        source: LoudnessSource,
        scope: Scope,
    }

    let r128 = |raw: Option<i16>, source, scope| {
        raw.map(|raw| Candidate { db: q8_to_db(raw) + config.r128_offset_db, source, scope })
    };
    let replaygain = |db: Option<f64>, source, scope| db.map(|db| Candidate { db, source, scope });

    let track = r128(tags.r128_track_gain, LoudnessSource::R128Track, Scope::Track).or(replaygain(
        tags.replaygain_track_gain,
        LoudnessSource::ReplayGainTrack,
        Scope::Track,
    ));
    let album = r128(tags.r128_album_gain, LoudnessSource::R128Album, Scope::Album).or(replaygain(
        tags.replaygain_album_gain,
        LoudnessSource::ReplayGainAlbum,
        Scope::Album,
    ));

    let chosen = match config.mode {
        LoudnessMode::Off => return Loudness::UNITY,
        LoudnessMode::Track => track.or(album),
        LoudnessMode::Album => album.or(track),
    };
    let Some(chosen) = chosen else {
        return Loudness { missing: true, ..Loudness::UNITY };
    };

    let usable = |peak: Option<f64>| peak.filter(|p| p.is_finite() && *p > 0.0);
    let (tagged, measured_peak, complete) = match chosen.scope {
        Scope::Track => (tags.replaygain_track_peak, measured.track, true),
        Scope::Album => (tags.replaygain_album_peak, measured.album, measured.album_complete),
    };
    let (peak, peak_origin) = match (usable(tagged), usable(measured_peak)) {
        (Some(peak), _) => (Some(peak), PeakOrigin::Tags),
        (None, Some(peak)) if complete => (Some(peak), PeakOrigin::Measured),
        (None, Some(peak)) => (Some(peak), PeakOrigin::PartlyMeasured),
        (None, None) => (None, PeakOrigin::None),
    };

    let requested_db = chosen.db + config.preamp_db;
    let mut db = requested_db;
    if config.prevent_clipping {
        let cap = config.max_gain_without_peak_db;
        let ceiling_db = match (peak, peak_origin) {
            (Some(peak), PeakOrigin::Tags | PeakOrigin::Measured) => linear_to_db(1.0 / peak),
            (Some(peak), PeakOrigin::PartlyMeasured) => linear_to_db(1.0 / peak).min(cap),
            _ => cap,
        };
        db = db.min(ceiling_db);
    }
    let limited = db < requested_db;
    // Unity must stay exactly 1.0 so that an untouched track remains bit-exact.
    let linear = if db == 0.0 { 1.0 } else { db_to_linear(db) as f32 };
    Loudness { linear, db, requested_db, source: chosen.source, peak, peak_origin, limited, missing: false }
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
        assert_eq!((g.peak, g.peak_origin), (None, PeakOrigin::None));
        assert!(close(g.db, DEFAULT_MAX_GAIN_WITHOUT_PEAK_DB));

        // The cap is a setting, and it only bounds the gain from above.
        let strict = LoudnessConfig { max_gain_without_peak_db: 0.0, ..config(LoudnessMode::Track) };
        let g = resolve(&tags, &strict);
        assert!(close(g.db, 0.0));
        assert_eq!(g.linear, 1.0);
        let quiet = LoudnessTags { r128_track_gain: Some(-256), ..Default::default() };
        let g = resolve(&quiet, &config(LoudnessMode::Track));
        assert!(close(g.db, 4.0));
        assert!(!g.limited);
        let loud = LoudnessTags { r128_track_gain: Some(-3072), ..Default::default() };
        assert!(close(resolve(&loud, &strict).db, -7.0));
        // Without clipping prevention there is no cap.
        let free = LoudnessConfig { prevent_clipping: false, ..config(LoudnessMode::Track) };
        assert!(close(resolve(&tags, &free).db, 46.5));
    }

    #[test]
    fn a_measured_track_peak_replaces_the_cap() {
        // +9 dB requested: R128 +4 dB plus the 5 dB offset.
        let tags = LoudnessTags { r128_track_gain: Some(1024), r128_album_gain: Some(1024), ..Default::default() };
        let quiet = MeasuredPeaks { track: Some(0.25), ..MeasuredPeaks::default() };
        let g = resolve_with_peaks(&tags, &quiet, &config(LoudnessMode::Track));
        assert!(close(g.db, 9.0) && !g.limited, "{g:?}");
        assert_eq!((g.peak, g.peak_origin), (Some(0.25), PeakOrigin::Measured));

        // A loud peak bounds it, above the cap or below.
        let loud = MeasuredPeaks { track: Some(0.5), ..MeasuredPeaks::default() };
        let g = resolve_with_peaks(&tags, &loud, &config(LoudnessMode::Track));
        assert!(g.limited);
        assert!((f64::from(g.linear) * 0.5 - 1.0).abs() < 1e-6, "{g:?}");
        let hot = MeasuredPeaks { track: Some(0.99), ..MeasuredPeaks::default() };
        assert!(close(resolve_with_peaks(&tags, &hot, &config(LoudnessMode::Track)).db, linear_to_db(1.0 / 0.99)));

        // A track peak says nothing about the album: album gain stays capped.
        let g = resolve_with_peaks(&tags, &quiet, &config(LoudnessMode::Album));
        assert_eq!(g.peak_origin, PeakOrigin::None);
        assert!(close(g.db, DEFAULT_MAX_GAIN_WITHOUT_PEAK_DB));

        // Useless measurements count as none.
        for nothing in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            let measured = MeasuredPeaks { track: Some(nothing), ..MeasuredPeaks::default() };
            let g = resolve_with_peaks(&tags, &measured, &config(LoudnessMode::Track));
            assert_eq!(g.peak_origin, PeakOrigin::None, "{nothing}");
        }
    }

    #[test]
    fn a_peak_tag_wins_over_a_measurement() {
        let tags =
            LoudnessTags { replaygain_track_gain: Some(5.0), replaygain_track_peak: Some(0.5), ..Default::default() };
        let measured = MeasuredPeaks { track: Some(0.1), ..MeasuredPeaks::default() };
        let g = resolve_with_peaks(&tags, &measured, &config(LoudnessMode::Track));
        assert_eq!((g.peak, g.peak_origin), (Some(0.5), PeakOrigin::Tags));
        assert!(close(g.db, 5.0));
    }

    #[test]
    fn album_gain_uses_the_album_peak_once_every_track_was_measured() {
        let tags = LoudnessTags { r128_album_gain: Some(1024), ..Default::default() };
        // Every track measured: the album peak is as good as a tag.
        let all = MeasuredPeaks { track: Some(0.1), album: Some(0.3), album_complete: true };
        let g = resolve_with_peaks(&tags, &all, &config(LoudnessMode::Album));
        assert_eq!(g.peak_origin, PeakOrigin::Measured);
        assert!(close(g.db, 9.0) && !g.limited, "0.3 leaves 10.5 dB: {g:?}");
        let hot = MeasuredPeaks { album: Some(0.6), album_complete: true, ..all };
        let g = resolve_with_peaks(&tags, &hot, &config(LoudnessMode::Album));
        assert!(close(g.db, linear_to_db(1.0 / 0.6)), "{g:?}");

        // Some tracks measured: bounded by what is known, and still capped.
        let some = MeasuredPeaks { album_complete: false, ..all };
        let g = resolve_with_peaks(&tags, &some, &config(LoudnessMode::Album));
        assert_eq!(g.peak_origin, PeakOrigin::PartlyMeasured);
        assert!(close(g.db, DEFAULT_MAX_GAIN_WITHOUT_PEAK_DB), "{g:?}");
        let some_hot = MeasuredPeaks { album: Some(0.8), album_complete: false, ..all };
        let g = resolve_with_peaks(&tags, &some_hot, &config(LoudnessMode::Album));
        assert!(close(g.db, linear_to_db(1.0 / 0.8)), "a known loud track bounds the album: {g:?}");

        // A file with track values only, played in album mode, uses the track peak.
        let only_track = LoudnessTags { r128_track_gain: Some(1024), ..Default::default() };
        let g = resolve_with_peaks(&only_track, &some, &config(LoudnessMode::Album));
        assert_eq!((g.source, g.peak_origin), (LoudnessSource::R128Track, PeakOrigin::Measured));
        assert!(close(g.db, 9.0));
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
