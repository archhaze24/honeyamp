//! Loudness tags and the gain derived from them.
//!
//! Two tag families are read:
//!
//! - ReplayGain 2.0 (`REPLAYGAIN_{TRACK,ALBUM}_{GAIN,PEAK}`), reference loudness -18 LUFS. Gains
//!   are text such as `-7.03 dB`, peaks are linear amplitudes such as `0.988553`.
//! - Opus R128 (`R128_TRACK_GAIN`, `R128_ALBUM_GAIN`, RFC 7845 section 5.2.1): integers in Q7.8
//!   fixed point, in dB. The RFC defines them relative to -23 LUFS, which needs 5 dB added to
//!   line up with ReplayGain. Files tagged by `rsgain` in Opus mode `r` carry values relative
//!   to -18 LUFS instead and need nothing added, so the offset is a parameter.
//!
//! The Opus header's output gain is separate from both: it is part of the stream and is always
//! applied, whatever the loudness mode.

use std::fs::File;
use std::io::BufReader;
use std::path::Path;

use lofty::config::ParseOptions;
use lofty::file::{AudioFile, TaggedFileExt};
use lofty::flac::FlacFile;
use lofty::ogg::OpusFile;
use lofty::tag::ItemKey;

use crate::Result;

/// Difference between the ReplayGain (-18 LUFS) and EBU R128 (-23 LUFS) reference levels: what
/// a spec-conforming `R128_*_GAIN` tag needs added to line up with ReplayGain.
pub const R128_SPEC_OFFSET_DB: f64 = 5.0;

/// The offset for tags written by `rsgain` in Opus mode `r`. That mode stores the gain towards
/// rsgain's own target loudness (-18 LUFS by default) in the R128 tags, so the values already
/// are ReplayGain values in Q7.8 and need nothing added. Only mode `s` writes what RFC 7845
/// describes. The tags themselves do not say which convention was used.
pub const R128_RSGAIN_MODE_R_OFFSET_DB: f64 = 0.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GainMode {
    /// No loudness normalisation (the Opus header gain still applies).
    Off,
    Track,
    Album,
}

impl GainMode {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "off" | "none" => Some(Self::Off),
            "track" => Some(Self::Track),
            "album" => Some(Self::Album),
            _ => None,
        }
    }
}

/// Loudness information found in one file.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GainTags {
    /// `REPLAYGAIN_TRACK_GAIN` in dB.
    pub rg_track_gain: Option<f64>,
    /// `REPLAYGAIN_ALBUM_GAIN` in dB.
    pub rg_album_gain: Option<f64>,
    /// `REPLAYGAIN_TRACK_PEAK`, linear.
    pub rg_track_peak: Option<f64>,
    /// `REPLAYGAIN_ALBUM_PEAK`, linear.
    pub rg_album_peak: Option<f64>,
    /// `R128_TRACK_GAIN`, raw Q7.8.
    pub r128_track_gain: Option<i16>,
    /// `R128_ALBUM_GAIN`, raw Q7.8.
    pub r128_album_gain: Option<i16>,
    /// Output gain from the Opus identification header, raw Q7.8.
    pub opus_header_gain: Option<i16>,
}

/// Which tag a gain value came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GainSource {
    None,
    ReplayGainTrack,
    ReplayGainAlbum,
    R128Track,
    R128Album,
}

/// The gain to apply to one track.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AppliedGain {
    /// Loudness gain taken from the tags, in dB, already on the ReplayGain scale.
    pub tag_db: f64,
    /// Opus header output gain in dB (0 for other formats).
    pub header_db: f64,
    /// Total gain actually applied, in dB, after clipping prevention.
    pub total_db: f64,
    /// The same as a linear factor.
    pub linear: f32,
    pub source: GainSource,
    /// Peak used for clipping prevention, when a peak tag exists.
    pub peak: Option<f64>,
    /// True when the peak forced the gain down.
    pub limited: bool,
    /// True when the file should have loudness tags for this mode but has none.
    pub missing: bool,
}

/// Convert an R128 Q7.8 value to dB.
pub fn q8_to_db(raw: i16) -> f64 {
    f64::from(raw) / 256.0
}

/// Parse `R128_TRACK_GAIN` / `R128_ALBUM_GAIN`: a decimal integer in the `i16` range.
pub fn parse_r128(text: &str) -> Option<i16> {
    text.trim().parse::<i32>().ok().and_then(|v| i16::try_from(v).ok())
}

/// Parse a ReplayGain gain such as `-7.03 dB`, `+1.5dB` or `-7.03`.
pub fn parse_rg_gain(text: &str) -> Option<f64> {
    let t = text.trim();
    let t = match t.len().checked_sub(2) {
        Some(cut) if t.is_char_boundary(cut) && t[cut..].eq_ignore_ascii_case("db") => &t[..cut],
        _ => t,
    };
    let v = t.trim().parse::<f64>().ok()?;
    v.is_finite().then_some(v)
}

/// Parse a ReplayGain peak: a non-negative linear amplitude.
pub fn parse_rg_peak(text: &str) -> Option<f64> {
    let v = text.trim().parse::<f64>().ok()?;
    (v.is_finite() && v >= 0.0).then_some(v)
}

pub fn db_to_linear(db: f64) -> f64 {
    10f64.powf(db / 20.0)
}

pub fn linear_to_db(linear: f64) -> f64 {
    20.0 * linear.log10()
}

/// Decide the gain for one track.
///
/// - `Album` uses album values and falls back to track values; `Track` is the reverse.
/// - R128 tags win over ReplayGain tags when a file carries both (they are the native Opus form).
/// - With a peak tag, the gain is reduced so that `peak * gain <= 1.0`.
/// - The Opus header gain is added in every mode and is not subject to the peak limit, because
///   the tagger measured the peak on audio that already includes it.
pub fn resolve(tags: &GainTags, mode: GainMode) -> AppliedGain {
    resolve_with(tags, mode, R128_SPEC_OFFSET_DB)
}

/// [`resolve`] with an explicit offset added to R128 tag values (see [`R128_SPEC_OFFSET_DB`]
/// and [`R128_RSGAIN_MODE_R_OFFSET_DB`]).
pub fn resolve_with(tags: &GainTags, mode: GainMode, r128_offset_db: f64) -> AppliedGain {
    let header_db = tags.opus_header_gain.map(q8_to_db).unwrap_or(0.0);

    let r128 = |raw: Option<i16>| raw.map(|r| q8_to_db(r) + r128_offset_db);
    let track = r128(tags.r128_track_gain)
        .map(|db| (db, GainSource::R128Track, None))
        .or(tags.rg_track_gain.map(|db| (db, GainSource::ReplayGainTrack, tags.rg_track_peak)));
    let album = r128(tags.r128_album_gain)
        .map(|db| (db, GainSource::R128Album, None))
        .or(tags.rg_album_gain.map(|db| (db, GainSource::ReplayGainAlbum, tags.rg_album_peak)));

    let chosen = match mode {
        GainMode::Off => None,
        GainMode::Track => track.or(album),
        GainMode::Album => album.or(track),
    };

    let (tag_db, source, peak) = chosen.unwrap_or((0.0, GainSource::None, None));
    let mut applied_tag_db = tag_db;
    let mut limited = false;
    if let Some(peak) = peak {
        if peak > 0.0 && db_to_linear(tag_db) * peak > 1.0 {
            applied_tag_db = linear_to_db(1.0 / peak);
            limited = true;
        }
    }
    let total_db = applied_tag_db + header_db;
    AppliedGain {
        tag_db,
        header_db,
        total_db,
        linear: db_to_linear(total_db) as f32,
        source,
        peak,
        limited,
        missing: mode != GainMode::Off && chosen.is_none(),
    }
}

/// Read the loudness tags of a file with lofty. The Opus header gain is not available from
/// lofty: fill `opus_header_gain` from [`crate::decode::OpusHead`].
pub fn read_tags(path: &Path) -> Result<GainTags> {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    let mut tags = GainTags::default();
    match ext.as_str() {
        "opus" => {
            let mut reader = BufReader::new(File::open(path)?);
            let file = OpusFile::read_from(&mut reader, ParseOptions::new())?;
            let vc = file.vorbis_comments();
            fill_from_lookup(&mut tags, |key| vc.get(key).map(str::to_owned));
        }
        "flac" => {
            let mut reader = BufReader::new(File::open(path)?);
            let file = FlacFile::read_from(&mut reader, ParseOptions::new())?;
            if let Some(vc) = file.vorbis_comments() {
                fill_from_lookup(&mut tags, |key| vc.get(key).map(str::to_owned));
            }
        }
        _ => {
            // MP3 and anything else: go through lofty's format-independent tag view. ID3v2
            // stores ReplayGain as TXXX frames, which lofty maps to these keys.
            let file = lofty::read_from_path(path)?;
            for tag in file.tags() {
                let get = |key: ItemKey| tag.get_string(key).map(str::to_owned);
                tags.rg_track_gain =
                    tags.rg_track_gain.or(get(ItemKey::ReplayGainTrackGain).as_deref().and_then(parse_rg_gain));
                tags.rg_album_gain =
                    tags.rg_album_gain.or(get(ItemKey::ReplayGainAlbumGain).as_deref().and_then(parse_rg_gain));
                tags.rg_track_peak =
                    tags.rg_track_peak.or(get(ItemKey::ReplayGainTrackPeak).as_deref().and_then(parse_rg_peak));
                tags.rg_album_peak =
                    tags.rg_album_peak.or(get(ItemKey::ReplayGainAlbumPeak).as_deref().and_then(parse_rg_peak));
            }
        }
    }
    Ok(tags)
}

/// Fill the tag set from a case-insensitive Vorbis comment lookup.
fn fill_from_lookup(tags: &mut GainTags, get: impl Fn(&str) -> Option<String>) {
    tags.rg_track_gain = get("REPLAYGAIN_TRACK_GAIN").as_deref().and_then(parse_rg_gain);
    tags.rg_album_gain = get("REPLAYGAIN_ALBUM_GAIN").as_deref().and_then(parse_rg_gain);
    tags.rg_track_peak = get("REPLAYGAIN_TRACK_PEAK").as_deref().and_then(parse_rg_peak);
    tags.rg_album_peak = get("REPLAYGAIN_ALBUM_PEAK").as_deref().and_then(parse_rg_peak);
    tags.r128_track_gain = get("R128_TRACK_GAIN").as_deref().and_then(parse_r128);
    tags.r128_album_gain = get("R128_ALBUM_GAIN").as_deref().and_then(parse_r128);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn r128_parsing_is_q7_8() {
        assert_eq!(parse_r128("-1844"), Some(-1844));
        assert_eq!(parse_r128(" 256 "), Some(256));
        assert_eq!(parse_r128("0"), Some(0));
        assert_eq!(parse_r128("32767"), Some(32767));
        assert_eq!(parse_r128("-32768"), Some(-32768));
        assert_eq!(parse_r128("32768"), None);
        assert_eq!(parse_r128("-7.2"), None);
        assert_eq!(parse_r128("-7 dB"), None);
        assert_eq!(parse_r128(""), None);
        assert!(close(q8_to_db(256), 1.0));
        assert!(close(q8_to_db(-1844), -7.203125));
        assert!(close(q8_to_db(-128), -0.5));
    }

    #[test]
    fn r128_gets_five_db_to_match_replaygain() {
        let tags = GainTags { r128_track_gain: Some(-1844), ..Default::default() };
        let g = resolve(&tags, GainMode::Track);
        assert_eq!(g.source, GainSource::R128Track);
        assert!(close(g.tag_db, -7.203125 + 5.0));
        assert!(close(g.total_db, -2.203125));
        assert!((f64::from(g.linear) - 10f64.powf(-2.203125 / 20.0)).abs() < 1e-7);
        assert!(!g.missing && !g.limited);
    }

    #[test]
    fn r128_offset_is_zero_for_rsgain_mode_r_tags() {
        // rsgain `-o r` at its default -18 LUFS target: the tag is a ReplayGain value in Q7.8.
        let tags = GainTags { r128_album_gain: Some(-2104), ..Default::default() };
        let g = resolve_with(&tags, GainMode::Album, R128_RSGAIN_MODE_R_OFFSET_DB);
        assert_eq!(g.source, GainSource::R128Album);
        assert!(close(g.total_db, -2104.0 / 256.0));
        // The spec reading of the same tag is 5 dB louder.
        assert!(close(resolve(&tags, GainMode::Album).total_db - g.total_db, 5.0));
    }

    #[test]
    fn replaygain_text_parsing() {
        assert_eq!(parse_rg_gain("-7.03 dB"), Some(-7.03));
        assert_eq!(parse_rg_gain("-7.03dB"), Some(-7.03));
        assert_eq!(parse_rg_gain("+1.50 dB"), Some(1.5));
        assert_eq!(parse_rg_gain("  -0.2 DB "), Some(-0.2));
        assert_eq!(parse_rg_gain("3"), Some(3.0));
        assert_eq!(parse_rg_gain("dB"), None);
        assert_eq!(parse_rg_gain("loud"), None);
        assert_eq!(parse_rg_gain("NaN dB"), None);
        assert_eq!(parse_rg_gain("я"), None);
        assert_eq!(parse_rg_peak("0.988553"), Some(0.988553));
        assert_eq!(parse_rg_peak("1.000000"), Some(1.0));
        assert_eq!(parse_rg_peak("-0.5"), None);
        assert_eq!(parse_rg_peak("peak"), None);
    }

    #[test]
    fn album_and_track_selection() {
        let tags = GainTags {
            rg_track_gain: Some(-9.0),
            rg_album_gain: Some(-7.0),
            rg_track_peak: Some(0.9),
            rg_album_peak: Some(0.95),
            ..Default::default()
        };
        let album = resolve(&tags, GainMode::Album);
        assert_eq!(album.source, GainSource::ReplayGainAlbum);
        assert!(close(album.total_db, -7.0));
        assert_eq!(album.peak, Some(0.95));

        let track = resolve(&tags, GainMode::Track);
        assert_eq!(track.source, GainSource::ReplayGainTrack);
        assert!(close(track.total_db, -9.0));
        assert_eq!(track.peak, Some(0.9));

        let off = resolve(&tags, GainMode::Off);
        assert_eq!(off.source, GainSource::None);
        assert!(close(off.total_db, 0.0));
        assert_eq!(off.linear, 1.0);
        assert!(!off.missing);
    }

    #[test]
    fn falls_back_to_the_other_scope() {
        let only_track = GainTags { rg_track_gain: Some(-4.0), ..Default::default() };
        let g = resolve(&only_track, GainMode::Album);
        assert_eq!(g.source, GainSource::ReplayGainTrack);
        assert!(close(g.total_db, -4.0));

        let only_album = GainTags { r128_album_gain: Some(-512), ..Default::default() };
        let g = resolve(&only_album, GainMode::Track);
        assert_eq!(g.source, GainSource::R128Album);
        assert!(close(g.total_db, 3.0));
    }

    #[test]
    fn untagged_file_plays_unchanged_and_is_flagged() {
        let g = resolve(&GainTags::default(), GainMode::Album);
        assert_eq!(g.source, GainSource::None);
        assert_eq!(g.linear, 1.0);
        assert!(g.missing);
    }

    #[test]
    fn r128_wins_over_replaygain_when_both_exist() {
        let tags = GainTags { rg_album_gain: Some(-1.0), r128_album_gain: Some(-2560), ..Default::default() };
        let g = resolve(&tags, GainMode::Album);
        assert_eq!(g.source, GainSource::R128Album);
        assert!(close(g.total_db, -5.0));
    }

    #[test]
    fn peak_prevents_clipping_of_positive_gain() {
        let tags = GainTags { rg_track_gain: Some(6.0), rg_track_peak: Some(0.8), ..Default::default() };
        let g = resolve(&tags, GainMode::Track);
        assert!(g.limited);
        assert!(close(g.tag_db, 6.0));
        // 0.8 * gain must land exactly on full scale.
        assert!((f64::from(g.linear) * 0.8 - 1.0).abs() < 1e-6);
        assert!(close(g.total_db, linear_to_db(1.0 / 0.8)));
    }

    #[test]
    fn peak_does_not_touch_gain_that_cannot_clip() {
        let tags = GainTags { rg_album_gain: Some(-7.03), rg_album_peak: Some(1.0), ..Default::default() };
        let g = resolve(&tags, GainMode::Album);
        assert!(!g.limited);
        assert!(close(g.total_db, -7.03));

        // A peak above full scale with a gain that already brings it below: untouched.
        let tags = GainTags { rg_album_gain: Some(-3.0), rg_album_peak: Some(1.2), ..Default::default() };
        assert!(!resolve(&tags, GainMode::Album).limited);

        // The same peak with a smaller cut still clips: limited to 1 / peak.
        let tags = GainTags { rg_album_gain: Some(-1.0), rg_album_peak: Some(1.2), ..Default::default() };
        let g = resolve(&tags, GainMode::Album);
        assert!(g.limited);
        assert!((f64::from(g.linear) * 1.2 - 1.0).abs() < 1e-6);
    }

    #[test]
    fn positive_r128_gain_has_no_peak_to_limit_it() {
        let tags = GainTags { r128_track_gain: Some(768), ..Default::default() };
        let g = resolve(&tags, GainMode::Track);
        assert!(!g.limited);
        assert_eq!(g.peak, None);
        assert!(close(g.total_db, 8.0));
    }

    #[test]
    fn opus_header_gain_applies_in_every_mode() {
        let tags = GainTags { r128_album_gain: Some(-1280), opus_header_gain: Some(-768), ..Default::default() };
        let off = resolve(&tags, GainMode::Off);
        assert!(close(off.header_db, -3.0));
        assert!(close(off.total_db, -3.0));
        assert!(!off.missing);

        let album = resolve(&tags, GainMode::Album);
        assert!(close(album.tag_db, 0.0));
        assert!(close(album.total_db, -3.0));

        let untagged = GainTags { opus_header_gain: Some(512), ..Default::default() };
        let g = resolve(&untagged, GainMode::Album);
        assert!(g.missing);
        assert!(close(g.total_db, 2.0));
    }
}
