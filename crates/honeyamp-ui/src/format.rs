//! Single-line labels, durations and positions.

use gpui::SharedString;

pub(crate) fn tracks(count: usize) -> String {
    honeyamp_i18n::format("ui-tracks", &[("count", count.into())])
}

pub(crate) fn albums(count: usize) -> String {
    honeyamp_i18n::format("ui-albums", &[("count", count.into())])
}

/// Tags, file names and custom labels can contain line breaks. GPUI requires
/// a single line for shaping. Keep byte offsets valid for match highlighting.
pub(crate) fn label(text: SharedString) -> SharedString {
    if !text.contains(['\r', '\n', '\u{85}', '\u{2028}', '\u{2029}']) {
        return text;
    }
    text.replace(['\r', '\n'], " ").replace('\u{85}', "\u{a0}").replace(['\u{2028}', '\u{2029}'], "\u{2002}").into()
}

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
    duration_seconds(total)
}

/// A track length of zero means the source hasn't reported a duration.
/// Elapsed time still starts at 0:00, even on an unseekable stream.
pub fn track_duration(seconds: f32) -> String {
    if seconds.is_finite() && seconds > 0.0 { duration(seconds) } else { "--:--".to_owned() }
}

/// Format whole seconds without losing precision on very long queues.
pub fn duration_seconds(total: u64) -> String {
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
    fn metadata_line_breaks_keep_search_offsets() {
        let title = "A\r\nB\nC\u{85}D\u{2028}E\u{2029}東京";
        let flat = label(title.into());
        assert_eq!(flat.split_whitespace().collect::<Vec<_>>(), ["A", "B", "C", "D", "E", "東京"]);
        assert_eq!(&flat[title.find('東').unwrap()..], "東京");
        assert!(!flat.contains(['\r', '\n', '\u{85}', '\u{2028}', '\u{2029}']));
    }

    #[test]
    fn durations() {
        assert_eq!(track_duration(0.0), "--:--");
        assert_eq!(track_duration(f32::NAN), "--:--");
        assert_eq!(track_duration(60.0), "1:00");
        assert_eq!(position(0.0), "0:00");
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
