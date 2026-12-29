//! Playback tempo and pitch.

/// Media time per second of playback and pitch relative to the original recording.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlaybackSpeed {
    /// Tempo multiplier, 0.5 to 2.0.
    pub tempo: f32,
    /// Pitch change in semitones, -12 to 12.
    pub pitch_semitones: f32,
}

impl Default for PlaybackSpeed {
    fn default() -> Self {
        Self { tempo: 1.0, pitch_semitones: 0.0 }
    }
}

impl PlaybackSpeed {
    /// Change tempo and pitch together, like changing a turntable's speed.
    pub fn linked(rate: f32) -> Self {
        Self { tempo: rate, pitch_semitones: 12.0 * rate.log2() }
    }

    // Decimal controls such as 1.3 are inexact as f32. Use the same fixed ratio for frame
    // counts and the playback clock so an exact second stays an exact second.
    fn ratio(self) -> u128 {
        (f64::from(self.tempo) * 1_000_000.0).round() as u128
    }

    /// Media seconds per playback second at the precision used by the playback clock.
    pub fn tempo_factor(self) -> f64 {
        self.ratio() as f64 / 1_000_000.0
    }

    /// Convert a count of played output frames back into the original track's clock.
    pub(crate) fn media_frames(self, played: u64, track_rate: u32, output_rate: u32) -> u64 {
        let numerator = u128::from(played) * u128::from(track_rate) * self.ratio();
        let frames = numerator / (u128::from(output_rate.max(1)) * 1_000_000);
        u64::try_from(frames).unwrap_or(u64::MAX)
    }

    /// Frames produced at the same sample rate, rounded up once for the whole session.
    pub fn output_frames(self, input_frames: u64) -> u64 {
        let frames = (u128::from(input_frames) * 1_000_000).div_ceil(self.ratio().max(1));
        u64::try_from(frames).unwrap_or(u64::MAX)
    }

    /// Check both controls before applying them.
    pub fn validate(&self) -> Result<(), &'static str> {
        if !(0.5..=2.0).contains(&self.tempo) {
            return Err("Tempo must be between 0.5 and 2");
        }
        if !(-12.0..=12.0).contains(&self.pitch_semitones) {
            return Err("Pitch must be between -12 and 12 semitones");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn linked_rates_cover_one_octave_each_way() {
        assert_eq!(PlaybackSpeed::linked(0.5).pitch_semitones, -12.0);
        assert_eq!(PlaybackSpeed::linked(1.0), PlaybackSpeed::default());
        assert_eq!(PlaybackSpeed::linked(2.0).pitch_semitones, 12.0);
        assert!((PlaybackSpeed::linked(1.25).pitch_semitones - 3.863137).abs() < 1e-6);
        for rate in [f32::NAN, f32::INFINITY, -1.0, 0.0, 0.49, 2.01] {
            assert!(PlaybackSpeed::linked(rate).validate().is_err());
        }
        for pitch_semitones in [f32::NAN, f32::NEG_INFINITY, -12.1, 13.0] {
            assert!(PlaybackSpeed { tempo: 1.0, pitch_semitones }.validate().is_err());
        }
    }

    #[test]
    fn a_decimal_rate_preserves_exact_frame_boundaries() {
        let speed = PlaybackSpeed::linked(1.3);
        assert_eq!(speed.output_frames(130_000), 100_000);
        assert_eq!(speed.output_frames(130_001), 100_001);
        assert_eq!(speed.media_frames(100_000, 48_000, 48_000), 130_000);
        assert_eq!(speed.media_frames(48_000, 44_100, 48_000), 57_330);
        assert_eq!(PlaybackSpeed::linked(0.5).output_frames(u64::MAX), u64::MAX);
    }
}
