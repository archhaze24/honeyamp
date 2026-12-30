use std::sync::mpsc;

use super::waveform_tests::Player;
use super::*;
use honeyamp_audio::{PlaybackSpeed, output::NullSink};

fn paused_track() -> (Player, mpsc::Receiver<Event>) {
    let mut player = Player::new();
    let core = &mut player.core;
    let (engine, events) = Engine::with_channel(Default::default(), NullSink::new(48000)).unwrap();
    core.engine = engine;
    let track = core.engine_track(0).unwrap();
    core.engine.play_from(vec![track], Duration::ZERO, true);
    core.engine.sync();
    for event in events.try_iter() {
        core.engine_event(event);
    }
    assert!(core.is_paused());
    (player, events)
}

#[test]
fn an_older_seek_cannot_credit_skipped_audio_while_paused() {
    let (mut player, events) = paused_track();
    let core = &mut player.core;
    let listen = core.current_progress().unwrap().listen.unwrap();
    assert_eq!(listen.1, Duration::ZERO);

    // Both positions have reached the engine. A pitch change gets handled
    // between their replies, so the position already shows the second seek.
    core.seek(Change::To(10));
    core.seek(Change::By(70));
    core.engine.sync();
    let mut replies = events.try_iter().filter(|event| matches!(event, Event::Seeked { .. }));
    let first = replies.next().unwrap();
    let second = replies.next().unwrap();
    assert_eq!(core.position().unwrap(), Duration::from_millis(80));
    core.engine_event(first);
    core.request(Request::Sound {
        profiles: Default::default(),
        speed: PlaybackSpeed { tempo: 1.0, pitch_semitones: 4.0 },
    });
    assert_eq!(core.current_progress().unwrap().listen, Some(listen));
    core.engine_event(second);
    core.follow_position();
    assert_eq!(core.current_progress().unwrap().listen, Some(listen));

    // The final reply still opens a fresh stretch at the real destination.
    let listening = &mut core.listening.as_mut().unwrap().listen;
    listening.reached(Duration::from_millis(95));
    assert_eq!(listening.heard(), Duration::from_millis(15));
}

#[test]
fn only_the_latest_failed_seek_can_resume_counting() {
    let (mut player, _events) = paused_track();
    let core = &mut player.core;
    core.seek(Change::To(40));
    let first = core.pending_seek;
    core.seek(Change::To(40));
    let second = core.pending_seek;
    assert_ne!(first, second);
    core.engine.sync();
    let id = core.current_engine_id().unwrap();
    // Model a failed seek while the player is still at 40 ms. A late
    // failure or an unrelated change of speed cannot end the open seek.
    for request in [first, None, second] {
        core.engine_event(Event::SeekFailed { id, request, error: honeyamp_audio::DecodeError::NotBuffered });
        let listening = &mut core.listening.as_mut().unwrap().listen;
        listening.reached(Duration::from_millis(55));
        assert_eq!(listening.heard().as_millis(), if request == second { 15 } else { 0 });
    }
}

#[test]
fn a_seek_during_startup_cannot_credit_the_saved_position() {
    let mut player = Player::new();
    let core = &mut player.core;
    let (events, rx) = mpsc::channel();
    let (release, wait) = mpsc::channel();
    let timeout = Duration::from_secs(5);
    // Pause the decoder after announcing the saved position. A user action
    // can reach the player before that notification does.
    let engine = Engine::start(Default::default(), NullSink::new(48000), move |event| {
        let started = matches!(event, Event::TrackStarted { .. });
        let _ = events.send(event);
        if started {
            let _ = wait.recv_timeout(timeout);
        }
    })
    .unwrap();
    core.engine = engine;
    let track = core.engine_track(0).unwrap();
    let entry = entry_of(&track.id);
    let at = Duration::from_millis(80);
    core.awaiting_start = Some(entry);
    core.start_position = Some((entry, at));
    core.engine.play_from(vec![track], at, true);
    let started = loop {
        let event = rx.recv_timeout(timeout).unwrap();
        if matches!(event, Event::TrackStarted { .. }) {
            break event;
        }
        core.engine_event(event);
    };
    core.seek(Change::To(10));
    core.engine_event(started);
    core.follow_position();
    let before = core.current_progress().unwrap().listen.unwrap();
    release.send(()).unwrap();
    core.engine.sync();
    for event in rx.try_iter() {
        core.engine_event(event);
    }
    core.follow_position();
    assert_eq!(core.position().unwrap(), Duration::from_millis(10));
    assert_eq!(before.1, Duration::ZERO);
    assert_eq!(core.current_progress().unwrap().listen, Some(before));
}
