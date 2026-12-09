//! Tests of the waveform peaks.

use crate::common;

use std::sync::atomic::AtomicBool;
use std::time::Instant;

use common::Encoder;
use honeyamp_audio::{AnalysisError, DecodeError, waveform_peaks};

/// A stereo signal whose level steps up every second: 0.1, 0.2, ... on the left channel, with
/// the right channel at minus half of that.
fn staircase(rate: u32, seconds: usize) -> Vec<i32> {
    (0..rate as usize * seconds)
        .flat_map(|n| {
            let level = 0.1 * (n / rate as usize + 1) as f64;
            let wave = (n as f64 * 0.37).sin();
            [(level * wave * 32767.0) as i32, (-0.5 * level * wave * 32767.0) as i32]
        })
        .collect()
}

#[test]
fn peaks_cover_the_whole_track_evenly() {
    let no_cancel = AtomicBool::new(false);
    for encoder in [Encoder::Flac, Encoder::Opus, Encoder::Mp3] {
        if !encoder.available() {
            eprintln!("SKIPPED for {encoder:?}: its encoder is not installed");
            continue;
        }
        let dir = common::test_dir(&format!("peaks_{encoder:?}"));
        let rate = if encoder == Encoder::Opus { 48_000 } else { 44_100 };
        let seconds = 8;
        let file = common::encode(&dir, "stairs", rate, 16, &staircase(rate, seconds), encoder);

        let begun = Instant::now();
        let peaks = waveform_peaks(&file, 80, &no_cancel).unwrap();
        eprintln!("{encoder:?}: 80 buckets of {seconds} s in {:.1?}", begun.elapsed());
        assert_eq!(peaks.frames, (rate as usize * seconds) as u64);
        assert_eq!(peaks.sample_rate, rate);
        assert_eq!((peaks.min.len(), peaks.max.len(), peaks.rms.len()), (80, 80, 80));
        // Ten buckets per second: away from the steps, each shows the level of its second.
        let tolerance = if encoder == Encoder::Flac { 0.005 } else { 0.03 };
        for second in 0..seconds {
            let level = 0.1 * (second + 1) as f32;
            for bucket in second * 10 + 1..second * 10 + 9 {
                assert!(
                    (peaks.max[bucket] - level).abs() < tolerance,
                    "{encoder:?} bucket {bucket}: {}",
                    peaks.max[bucket]
                );
                assert!(
                    (peaks.min[bucket] + level).abs() < tolerance,
                    "{encoder:?} bucket {bucket}: {}",
                    peaks.min[bucket]
                );
                // A sine of the level on the left, half of it on the right: the mean square
                // is (1/2 + 1/8) / 2 of the level squared.
                let rms = level * (5.0_f32 / 16.0).sqrt();
                assert!(
                    (peaks.rms[bucket] - rms).abs() < tolerance,
                    "{encoder:?} bucket {bucket}: rms {} instead of {rms}",
                    peaks.rms[bucket]
                );
            }
        }
    }
}

#[test]
fn peaks_of_odd_bucket_counts_and_short_files() {
    require_tools!("flac");
    let dir = common::test_dir("peaks_odd");
    let no_cancel = AtomicBool::new(false);
    let pcm: Vec<i32> = (0..1000).flat_map(|n| [if n == 500 { 20_000 } else { 100 }, -100]).collect();
    let file = common::encode(&dir, "short", 44_100, 16, &pcm, Encoder::Flac);

    // More buckets than the file has frames: every bucket still has a value.
    let peaks = waveform_peaks(&file, 5000, &no_cancel).unwrap();
    assert_eq!(peaks.frames, 1000);
    assert_eq!(peaks.max.len(), 5000);
    assert!(peaks.max.iter().all(|v| v.is_finite()) && peaks.min.iter().all(|v| v.is_finite()));
    assert!(peaks.rms.iter().all(|v| v.is_finite() && *v >= 0.0) && peaks.rms.len() == 5000);
    assert!(peaks.max.iter().any(|v| (*v - 20_000.0 / 32_768.0).abs() < 1e-6), "the single peak was lost");

    let one = waveform_peaks(&file, 1, &no_cancel).unwrap();
    assert!((one.max[0] - 20_000.0 / 32_768.0).abs() < 1e-6);
    assert!((one.min[0] + 100.0 / 32_768.0).abs() < 1e-6);
    let none = waveform_peaks(&file, 0, &no_cancel).unwrap();
    assert!(none.max.is_empty() && none.rms.is_empty() && none.frames == 1000);
}

#[test]
fn peaks_can_be_cancelled_and_report_bad_files() {
    require_tools!("flac");
    let dir = common::test_dir("peaks_cancel");
    let file = common::encode(&dir, "stairs", 44_100, 16, &staircase(44_100, 4), Encoder::Flac);
    let cancelled = AtomicBool::new(true);
    assert_eq!(waveform_peaks(&file, 100, &cancelled), Err(AnalysisError::Cancelled));

    let missing = dir.join("missing.flac");
    let error = waveform_peaks(&missing, 100, &AtomicBool::new(false)).unwrap_err();
    assert!(matches!(error, AnalysisError::Decode(DecodeError::Io { .. })), "{error:?}");
}
