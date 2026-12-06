//! Text for durations and positions.

/// A duration as `m:ss`, or `h:mm:ss` from one hour on. Negative and non-finite
/// values read as zero.
///
/// ```
/// use honeyamp_ui::format::duration;
///
/// assert_eq!(duration(199.0), "3:19");
/// assert_eq!(duration(3723.0), "1:02:03");
/// ```
pub fn duration(seconds: f32) -> String {
    let total = if seconds.is_finite() { seconds.max(0.0).round() as u64 } else { 0 };
    let (hours, minutes, seconds) = (total / 3600, total % 3600 / 60, total % 60);
    if hours > 0 { format!("{hours}:{minutes:02}:{seconds:02}") } else { format!("{minutes}:{seconds:02}") }
}

/// A playback position as `m:ss`: like [`duration`], but rounded down, so the display
/// never runs ahead of the sound.
pub fn position(seconds: f32) -> String {
    duration(if seconds.is_finite() { seconds.max(0.0).floor() } else { 0.0 })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations() {
        assert_eq!(duration(0.0), "0:00");
        assert_eq!(duration(199.4), "3:19");
        assert_eq!(duration(59.6), "1:00");
        assert_eq!(duration(3559.0), "59:19");
        assert_eq!(duration(3723.0), "1:02:03");
        assert_eq!(duration(-5.0), "0:00");
        assert_eq!(duration(f32::NAN), "0:00");
    }

    #[test]
    fn positions_round_down() {
        assert_eq!(position(122.9), "2:02");
        assert_eq!(position(59.99), "0:59");
        assert_eq!(position(f32::INFINITY), "0:00");
    }
}
