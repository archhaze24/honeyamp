//! Building the caches of the whole library, and the copy of an album that plays while
//! the library folder holding the preferred copy comes and goes.

use crate::common;

use std::fs;
use std::time::Duration;

use common::{Fixture, Harness};
use honeyamp_core::command::{CacheBuildAction, Command};
use honeyamp_core::player::{Playback, PlayerEvent, Request, Target};
use honeyamp_core::task::TaskKind;

fn notices(h: &Harness) -> Vec<&str> {
    h.events
        .iter()
        .filter_map(|event| match event {
            PlayerEvent::Notice(text) => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

#[test]
fn the_caches_are_estimated_built_once_and_then_complete() {
    require_encoders!();
    let fixture = Fixture::new(1_000);
    let mut h = Harness::start(fixture.options(fixture.config()));
    h.wait_ready();

    h.player.send(Request::EstimateCaches);
    h.wait("the estimate", |h| h.estimate.is_some());
    let estimate = h.estimate.take().expect("an estimate");
    // The copies that play: album A from the FLAC root, B and C.
    assert_eq!((estimate.tracks, estimate.tracks_missing), (7, 7), "{estimate:?}");
    assert!(estimate.bytes >= 7 * 12, "{estimate:?}");
    assert_eq!(estimate.dir, fixture.cache);
    assert!(!estimate.is_complete());
    assert!(estimate.describe().contains("waveforms of 7 tracks"), "{}", estimate.describe());

    h.player.command(Command::CacheBuild(CacheBuildAction::Start)).expect("a player command");
    h.wait("the build to end", |h| h.tasks.iter().any(|task| task.kind == TaskKind::CacheBuild && task.finished));
    h.wait("its report", |h| notices(h).iter().any(|text| text.starts_with("caches built")));
    // The estimate made the first waveform to time it; the build made the others.
    let report = notices(&h).into_iter().find(|text| text.starts_with("caches built")).expect("a report");
    assert!(report.contains("6 waveforms"), "{report}");
    let waveforms = fs::read_dir(fixture.cache.join("waveforms")).expect("the waveforms").count();
    assert_eq!(waveforms, 7);

    h.player.send(Request::EstimateCaches);
    h.wait("the second estimate", |h| h.estimate.is_some());
    assert!(h.estimate.as_ref().is_some_and(|estimate| estimate.is_complete()), "{:?}", h.estimate);
    h.player.command(Command::CacheBuild(CacheBuildAction::Start)).expect("a player command");
    h.wait("nothing to do", |h| notices(h).contains(&"every cache is built already"));
    h.player.command(Command::CacheBuild(CacheBuildAction::Stop)).expect("a player command");
    h.wait("nothing to stop", |h| notices(h).contains(&"no cache build is running"));
}

#[test]
fn the_first_reachable_copy_plays_and_a_queued_track_keeps_its_copy() {
    require_encoders!();
    let fixture = Fixture::new(4_000);
    let mut h = Harness::start(fixture.paced_options(fixture.config()));
    h.wait_ready();
    let amber = h.album("Amber Fields");
    let path = |h: &Harness| h.state.now_playing.as_ref().map(|now| now.path.clone()).expect("playing");

    h.player.send(Request::Play(Target::Album(amber)));
    h.wait("Alpha 1", |h| h.now() == Some("Alpha 1") && h.state.playback == Playback::Playing);
    assert!(path(&h).starts_with(&fixture.flac_root), "the first root's copy: {:?}", path(&h));
    assert!(h.state.now_playing.as_ref().is_some_and(|now| now.format.contains("FLAC")));
    // Heard for a while: the engine has the file open.
    h.wait("a second played", |h| h.position.is_some_and(|(_, position)| position >= Duration::from_secs(1)));

    // The drive with the FLAC copy goes away: the playing track goes on in the Opus copy.
    let away = fixture.path().join("unplugged");
    fs::rename(&fixture.flac_root, &away).expect("unplug");
    h.player.send(Request::Rescan);
    h.wait("the Opus copy", |h| {
        h.state.now_playing.as_ref().is_some_and(|now| now.path.starts_with(&fixture.opus_root))
    });
    assert_eq!(h.now(), Some("Alpha 1"));
    h.wait("playing on", |h| h.state.playback == Playback::Playing);
    let view = h.view.clone().expect("a view");
    let chosen = view.catalog.album(amber).and_then(|id| view.catalog.library().album_dir(id)).expect("album A");
    assert!(chosen.starts_with(&fixture.opus_root), "{chosen:?}");
    assert!(h.state.now_playing.as_ref().is_some_and(|now| now.format.contains("Opus")));

    // It comes back: the FLAC copy is the one to play again, but what is queued keeps
    // playing the copy it plays.
    fs::rename(&away, &fixture.flac_root).expect("plug in again");
    h.player.send(Request::Rescan);
    h.wait("the FLAC copy chosen again", |h| {
        h.view.as_ref().is_some_and(|view| {
            view.catalog
                .album(amber)
                .and_then(|id| view.catalog.library().album_dir(id))
                .is_some_and(|dir| dir.starts_with(&fixture.flac_root))
        })
    });
    h.settle(Duration::from_millis(300));
    assert!(path(&h).starts_with(&fixture.opus_root), "the queued track keeps its copy: {:?}", path(&h));
    assert!(h.state.now_playing.as_ref().is_some_and(|now| now.format.contains("Opus")), "described by its copy");

    // Played anew, the album plays from the FLAC copy.
    h.player.send(Request::Play(Target::Album(amber)));
    h.wait("the FLAC copy", |h| {
        h.state.now_playing.as_ref().is_some_and(|now| now.path.starts_with(&fixture.flac_root))
    });
    assert!(h.events.iter().all(|e| !matches!(e, PlayerEvent::TrackFailed { .. })), "{:?}", h.events);
}
