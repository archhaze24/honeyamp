//! A test of the real output device. It needs one, so it only runs when the environment
//! variable `HONEYAMP_TEST_DEVICE` is set:
//!
//! ```sh
//! HONEYAMP_TEST_DEVICE=1 cargo nextest run -p honeyamp-audio --test integration device:: --no-capture
//! ```
//!
//! It plays a few seconds of a quiet sweep on the default output device.

use crate::common;

use std::time::Duration;

use common::harness::{drain, events_until, started, tracks};
use common::{Encoder, encode_tracks, signal_pcm};
use honeyamp_audio::output::DeviceOutput;
use honeyamp_audio::{Engine, EngineConfig, Event, PlaybackState, TrackId};

#[test]
fn the_default_device_plays_pauses_seeks_and_skips() {
    if std::env::var_os("HONEYAMP_TEST_DEVICE").is_none() {
        eprintln!("SKIPPED: set HONEYAMP_TEST_DEVICE=1 to play on the default output device");
        return;
    }
    require_tools!("flac");
    let dir = common::test_dir("device");
    let rate = 44_100;
    let files = encode_tracks(&dir, rate, 16, &signal_pcm(rate, 16), Encoder::Flac);

    let config = EngineConfig { volume: 0.05, ..EngineConfig::default() };
    let (engine, events) = Engine::with_channel(config, DeviceOutput::new()).unwrap();
    engine.play(tracks(&files, None));
    let seen = events_until(&events, |event| matches!(event, Event::TrackStarted { .. }));
    match &seen[0] {
        Event::OutputOpened { info } => {
            eprintln!("device: {}, {} Hz, {} channels", info.name, info.sample_rate, info.channels);
            assert!(info.sample_rate > 0 && info.channels > 0);
        }
        other => panic!("the output did not open: {other:?}"),
    }
    assert_eq!(engine.state(), PlaybackState::Playing);

    // The position moves while playing ...
    std::thread::sleep(Duration::from_millis(400));
    let playing = engine.position().unwrap();
    assert!(playing.frame > 0, "nothing was played in 400 ms");
    // ... and stands still while paused.
    engine.pause();
    engine.sync();
    std::thread::sleep(Duration::from_millis(100));
    let paused = engine.position().unwrap();
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(engine.position().unwrap(), paused);
    assert!(paused.frame >= playing.frame);

    // A seek while paused shows at once, and playback continues from there.
    engine.seek(Duration::from_secs(5));
    engine.sync();
    assert_eq!(engine.position().unwrap().frame, 5 * 44_100);
    engine.resume();
    engine.sync();
    std::thread::sleep(Duration::from_millis(100));
    // A device without a clock (a null device) may be tracks ahead by now: only the direction
    // is checked.
    let after = engine.position().unwrap();
    assert!(after.id > TrackId(1) || after.frame > 5 * 44_100, "{after:?}");

    engine.next();
    engine.set_volume(0.02);
    engine.sync();
    std::thread::sleep(Duration::from_millis(100));
    assert!(engine.position().is_none_or(|position| position.id > after.id));
    engine.stop();
    engine.sync();
    let seen = drain(&events);
    assert!(started(&seen).iter().all(|id| *id > 1), "{seen:?}");
    assert!(matches!(seen.last(), Some(Event::Stopped | Event::QueueEnded)), "{seen:?}");
    assert!(!seen.iter().any(|event| matches!(event, Event::DeviceLost { .. } | Event::TrackError { .. })));
    eprintln!("underruns: {}", engine.underruns());
}
