//! When listening to a track counts as a play.

use std::time::{Duration, SystemTime};

/// The rule that decides whether a listen counts as a play: enough of the track was heard,
/// either a share of its length or a fixed time, whichever comes first.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PlayCountRule {
    /// The share of the track's length that counts, between 0 and 1.
    pub fraction: f64,
    /// The time heard that counts regardless of the track's length.
    pub after: Duration,
}

impl Default for PlayCountRule {
    /// Half the track or four minutes.
    fn default() -> Self {
        PlayCountRule { fraction: 0.5, after: Duration::from_secs(240) }
    }
}

impl PlayCountRule {
    /// How much of a track must be heard to count. Without a known length only the fixed
    /// time applies.
    pub fn needed(&self, length: Option<Duration>) -> Duration {
        let share = length.and_then(|length| Duration::try_from_secs_f64(length.as_secs_f64() * self.fraction).ok());
        share.map_or(self.after, |share| share.min(self.after))
    }

    /// Whether hearing `heard` of a track of `length` counts as a play. Seeking does not
    /// count as hearing: `heard` is the time actually played. Nothing heard is never a
    /// play.
    pub fn counts(&self, heard: Duration, length: Option<Duration>) -> bool {
        heard > Duration::ZERO && heard >= self.needed(length)
    }
}

/// One play of a track, as the history stores it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Play {
    /// The track's stable key in its text form.
    pub track_key: String,
    /// The stable key of the track's album, in its text form.
    pub album_key: String,
    /// When the track started playing. Stored with millisecond precision.
    pub started_at: SystemTime,
    /// How long it was heard. Stored with millisecond precision.
    pub heard: Duration,
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn secs(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    #[test]
    fn half_the_track_or_four_minutes() {
        let rule = PlayCountRule::default();
        assert!(rule.counts(secs(90), Some(secs(180))));
        assert!(!rule.counts(secs(89), Some(secs(180))));
        // A long track counts after four minutes.
        assert!(rule.counts(secs(240), Some(secs(1200))));
        assert!(!rule.counts(secs(239), Some(secs(1200))));
        // Unknown length: only the fixed time.
        assert!(rule.counts(secs(240), None));
        assert!(!rule.counts(secs(200), None));
    }

    #[test]
    fn edges() {
        let rule = PlayCountRule::default();
        assert!(!rule.counts(Duration::ZERO, Some(Duration::ZERO)));
        assert!(rule.counts(Duration::from_millis(1), Some(Duration::ZERO)));
        let odd = PlayCountRule { fraction: f64::NAN, after: secs(10) };
        assert_eq!(odd.needed(Some(secs(100))), secs(10));
        let negative = PlayCountRule { fraction: -1.0, after: secs(10) };
        assert_eq!(negative.needed(Some(secs(100))), secs(10));
        let custom = PlayCountRule { fraction: 1.0, after: secs(30) };
        assert!(!custom.counts(secs(29), Some(secs(60))));
        assert!(custom.counts(secs(20), Some(secs(20))));
    }
}
