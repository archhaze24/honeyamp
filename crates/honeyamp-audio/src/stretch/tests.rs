use std::f64::consts::TAU;

use super::*;

fn speed(tempo: f32, pitch_semitones: f32) -> PlaybackSpeed {
    PlaybackSpeed { tempo, pitch_semitones }
}

fn tone(rate: u32, frames: usize, frequency: f64, level: f32) -> Vec<f32> {
    (0..frames)
        .flat_map(|i| {
            let value = (TAU * frequency * i as f64 / rate as f64).sin() as f32 * level;
            [value, -value]
        })
        .collect()
}

#[test]
fn tempo_history_follows_the_pitch_resampler_across_packets_and_its_final_tail() {
    let input = tone(48_000, 16_383, 61., 0.5);
    for pitch in [-12., 0., 12.] {
        let mut stretch = Stretch::new(48_000, speed(1.25, pitch));
        let mut played = Vec::new();
        let mut history = Vec::new();
        let mut remember = |at, samples: &[f32]| {
            assert_eq!(at * 2, history.len() as u64);
            history.extend_from_slice(samples);
        };
        for packet in input.chunks(701) {
            stretch.process(packet, &mut played, &mut remember);
        }
        stretch.finish(&mut played, remember);
        assert_eq!(history, render(48_000, PlaybackSpeed::linked((pitch / 12.).exp2()), &input));
        assert_eq!(played.len(), 2 * speed(1.25, pitch).output_frames(16_383) as usize);
    }
}

fn render(rate: u32, speed: PlaybackSpeed, input: &[f32]) -> Vec<f32> {
    let mut stretch = Stretch::new(rate, speed);
    let mut output = Vec::new();
    stretch.process(input, &mut output, |_, _| {});
    stretch.finish(&mut output, |_, _| {});
    assert_eq!(output.len() as u64, speed.output_frames((input.len() / 2) as u64) * 2);
    output
}

#[test]
fn identity_appends_the_original_samples() {
    let mut stretch = Stretch::new(44_100, PlaybackSpeed::default());
    let input = tone(44_100, 8_107, 222.0, 0.8);
    let mut output = vec![1.0, -0.5];
    for block in input.chunks(177) {
        stretch.process(block, &mut output, |_, _| {});
        stretch.process(&[], &mut output, |_, _| {});
    }
    stretch.finish(&mut output, |_, _| {});
    assert_eq!(&output[..2], &[1.0, -0.5]);
    assert_eq!(&output[2..], &input);
}

#[test]
fn short_sessions_are_exact_and_neither_edge_is_silent() {
    for settings in [
        PlaybackSpeed::linked(0.5),
        PlaybackSpeed::linked(1.3),
        PlaybackSpeed::linked(2.0),
        speed(0.5, 12.0),
        speed(2.0, -12.0),
        speed(1.6, 0.0),
        speed(0.82, -4.7),
    ] {
        let mut stretch = Stretch::new(8_000, settings);
        for frames in [0, 1, 2, 3, 5, 17, 100, 159, 160, 161, 239, 240, 241, 507, 1_103, 4_097] {
            let mut out = Vec::new();
            stretch.process(&[0.375, -0.125].repeat(frames), &mut out, |_, _| {});
            stretch.finish(&mut out, |_, _| {});
            stretch.finish(&mut out, |_, _| {});
            assert_eq!(out.len() as u64, 2 * settings.output_frames(frames as u64), "{settings:?}, {frames}");
            for &[l, r] in out.as_chunks::<2>().0 {
                assert!((l - 0.375).abs() < 1e-6 && (r + 0.125).abs() < 1e-6, "{settings:?}, {frames}: {l}, {r}");
            }
        }
    }
}

#[test]
fn block_sizes_and_checkpoint_rewind_are_inaudible() {
    let mut input = tone(22_050, 18_587, 321.0, 0.8);
    for (i, frame) in input.as_chunks_mut::<2>().0.iter_mut().enumerate() {
        frame[1] = (i as f32 * 0.199).sin() * 0.3;
    }
    for settings in [PlaybackSpeed::linked(1.3), speed(0.82, 0.0), speed(1.0, 7.0), speed(2.0, -12.0)] {
        let expected = render(22_050, settings, &input);
        let mut output = Vec::new();
        let mut stretch = Stretch::new(22_050, settings);
        let (first, next) = input.split_at(19_511);
        stretch.process(first, &mut output, |_, _| {});
        let mut checkpoint = stretch.clone();
        let mut discarded = Vec::new();
        stretch.process(&input[..3_013], &mut discarded, |_, _| {});
        stretch.finish(&mut discarded, |_, _| {});
        for block in next.chunks(137) {
            checkpoint.process(block, &mut output, |_, _| {});
        }
        checkpoint.finish(&mut output, |_, _| {});
        assert!(output == expected, "{settings:?}");
    }
}

#[test]
fn linked_speed_preserves_passband_phase_and_rejects_aliases() {
    let rate = 48_000;
    let sine = |frame: f64, hz: f64| (TAU * hz * frame / rate as f64).sin() as f32;
    let input: Vec<f32> = (0..12_345).flat_map(|i| [sine(i as f64, 6_000.0), sine(i as f64, 16_000.0)]).collect();
    for ratio in [0.5, 0.613579, 1.6, 1.613579, 2.0] {
        let linked = PlaybackSpeed::linked(ratio as f32);
        let output = render(rate, linked, &input);
        let frames = output.as_chunks::<2>().0;
        for (i, &[l, r]) in frames.iter().enumerate().take(frames.len() - 128).skip(128) {
            let position = i as f64 * ratio;
            let high = if ratio < 1.0 { sine(position, 16_000.0) } else { 0.0 };
            assert!((l - sine(position, 6_000.0)).abs() < 2e-5, "phase at {i}: {l}");
            assert!((r - high).abs() < 2e-5, "image or alias at {i}: {r}");
        }
    }
}

#[test]
fn overlap_preserves_the_power_of_uncorrelated_stereo() {
    let mut state = 0x7af72100_u32;
    let input: Vec<_> = (0..96_000)
        .map(|_| {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            state as f32 / u32::MAX as f32 - 0.5
        })
        .collect();
    let power = |pcm: &[f32]| pcm.iter().map(|&x| x * x).sum::<f32>() / pcm.len() as f32;
    let output = render(48_000, speed(2.0, 0.0), &input);
    let ratio = power(&output) / power(&input);
    assert!((0.95..=1.05).contains(&ratio), "power ratio {ratio}");
}

#[test]
fn independent_controls_keep_the_requested_pitch_even_in_quiet_antiphase_stereo() {
    let rate = 16_000;
    for (settings, hz) in [
        (speed(0.5, 0.0), 277.0),
        (speed(2.0, 0.0), 277.0),
        (speed(0.5, 12.0), 277.0),
        (speed(2.0, -12.0), 277.0),
        (speed(1.2, 5.5), 277.0),
        (speed(1.0, -12.0), 40.0),
    ] {
        let input = tone(rate, rate as usize, hz, 1e-8);
        let out = render(rate, settings, &input);
        let frames = out.as_chunks::<2>().0;
        assert!(frames.iter().all(|[l, r]| *l == -*r));
        let middle = &frames[1_000..frames.len() - 1_000];
        let crossings: Vec<f64> = middle
            .windows(2)
            .enumerate()
            .filter(|(_, pair)| pair[0][0] <= 0.0 && pair[1][0] > 0.0)
            .map(|(i, pair)| i as f64 + (pair[0][0] / (pair[0][0] - pair[1][0])) as f64)
            .collect();
        let actual = rate as f64 * (crossings.len() - 1) as f64 / (crossings.last().unwrap() - crossings[0]);
        let expected = hz * (f64::from(settings.pitch_semitones) / 12.0).exp2();
        assert!((actual / expected - 1.0).abs() < 0.002, "{settings:?}: {actual} Hz, expected {expected}");
    }
}

#[test]
fn isolated_attacks_stay_on_time_without_echoes_or_drops() {
    let short = render(8_000, speed(2.0, 0.0), &[0.0, 0.0, 0.0, 1.0]);
    assert_eq!(short, [0.0, 0.5]);
    let mut input = vec![0.0; 2 * 4_317];
    let hits = [0, 1_003, 2_104, 3_155, 4_316];
    for &i in &hits {
        input[2 * i + 1] = 1.0;
    }
    for settings in [speed(0.5, 0.0), speed(2.0, 0.0), speed(0.5, 12.0), speed(2.0, -12.0)] {
        let output = render(8_000, settings, &input);
        let mut heard = [false; 5];
        for (i, &[l, r]) in output.as_chunks::<2>().0.iter().enumerate() {
            assert_eq!(l, 0.0);
            if r.abs() > 0.15 {
                let hit = hits.iter().position(|&n| i.abs_diff(settings.output_frames(n as u64) as usize) <= 5);
                heard[hit.unwrap_or_else(|| panic!("echo at {i} for {settings:?}"))] = true;
            }
        }
        assert!(heard.iter().all(|&hit| hit), "missed attack for {settings:?}: {heard:?}");
    }
}

#[test]
fn silence_streams_with_bounded_lookahead() {
    let rate = 16_000;
    for settings in [speed(0.5, 12.0), speed(2.0, -12.0), speed(1.95, 0.0)] {
        let mut stretch = Stretch::new(rate, settings);
        let mut out = Vec::new();
        for i in 1..=97 {
            stretch.process(&[0.0; 734], &mut out, |_, _| {});
            let target = settings.output_frames(i * 367);
            assert!((out.len() / 2) as u64 <= target);
            assert!(target - (out.len() / 2) as u64 <= u64::from(rate) / 5, "{settings:?}, block {i}");
        }
        stretch.finish(&mut out, |_, _| {});
        assert_eq!(out.len() as u64, 2 * settings.output_frames(97 * 367));
        assert!(out.iter().all(|&sample| sample == 0.0));
    }
}
