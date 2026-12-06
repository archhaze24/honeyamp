//! The player over a real music library, with timings. Set `HONEYAMP_TEST_LIBRARY` to the
//! library folders (separated like `PATH`) to run it; it is skipped otherwise. Nothing is
//! written into the library: the cache and the user data go to a temporary folder.

mod common;

use std::time::{Duration, Instant};

use common::Harness;
use honeyamp_audio::output::NullSink;
use honeyamp_core::config::Config;
use honeyamp_core::player::{OutputChoice, Playback, PlayerEvent, PlayerOptions, Request, Target};

#[test]
fn a_real_library() {
    let Some(roots) = std::env::var_os("HONEYAMP_TEST_LIBRARY") else {
        eprintln!("SKIPPED: set HONEYAMP_TEST_LIBRARY to run");
        return;
    };
    let temp = tempfile::tempdir().expect("temporary folder");
    let mut config = Config::default();
    config.library.roots = std::env::split_paths(&roots).collect();
    let options = |paced: bool| {
        let mut options =
            PlayerOptions::with_paths(config.clone(), temp.path().join("cache"), temp.path().join("user-data.sqlite"));
        let sink = if paced { NullSink::paced(48_000, 1.0) } else { NullSink::new(48_000) };
        options.output = OutputChoice::Custom(Box::new(sink));
        options.watch = false;
        options
    };

    // A first start: nothing cached, everything is scanned.
    let started = Instant::now();
    let mut h = Harness::start(options(false));
    h.wait("the first scan", |h| h.events.iter().any(|e| matches!(e, PlayerEvent::LibraryScanned(_))));
    let albums = h.view.as_ref().map_or(0, |view| view.albums().count());
    eprintln!("cold start to a scanned library: {:?} ({albums} albums)", started.elapsed());
    h.wait("the lyrics index", |h| {
        h.events.iter().filter(|e| matches!(e, PlayerEvent::SearchReady { .. })).count() >= 2
    });
    eprintln!("cold start to search with lyrics: {:?}", started.elapsed());
    h.player.shutdown();

    // A warm start: the library comes from the cache.
    let started = Instant::now();
    let mut h = Harness::start(options(true));
    h.wait("the library", |h| h.view.as_ref().is_some_and(|view| view.albums().count() == albums));
    eprintln!("warm start to the first view: {:?}", started.elapsed());
    h.wait("the rescan", |h| h.events.iter().any(|e| matches!(e, PlayerEvent::LibraryScanned(_))));
    if let Some(PlayerEvent::LibraryScanned(summary)) =
        h.events.iter().find(|e| matches!(e, PlayerEvent::LibraryScanned(_)))
    {
        eprintln!("no-change rescan: {:?} ({summary:?})", summary.elapsed);
    }
    // The index waits for the lyrics, so the first one has them.
    h.wait("the index", |h| h.events.iter().any(|e| matches!(e, PlayerEvent::SearchReady { .. })));
    eprintln!("warm start to search: {:?}", started.elapsed());

    for query in ["a", "lov", "love", "the", "night sky", "radiohaed", "year:1997"] {
        let asked = Instant::now();
        h.player.search(query);
        h.wait("results", |h| h.search.as_ref().is_some_and(|r| r.query == query));
        let response = h.search.as_ref().expect("results");
        let hits: usize = response.sections.iter().map(|s| s.total).sum();
        eprintln!("search {query:?} through the player: {:?}, {hits} matches", asked.elapsed());
    }

    // Play the first album for a moment, skipping through it.
    let view = h.view.clone().expect("view");
    let first = view.albums().next().and_then(|id| view.catalog.library().album(id)).map(|a| a.key).expect("album");
    let asked = Instant::now();
    h.player.send(Request::Play(Target::Album(first)));
    h.wait("playback", |h| h.state.playback == Playback::Playing && h.position.is_some());
    eprintln!("play to the first position: {:?}", asked.elapsed());
    h.player.command(honeyamp_core::command::Command::Next).expect("player command");
    h.settle(Duration::from_millis(1_500));
    let failed = h.events.iter().filter(|e| matches!(e, PlayerEvent::TrackFailed { .. })).count();
    eprintln!("playing {:?} at {:?}, {failed} failures", h.now(), h.position);
    h.player.command(honeyamp_core::command::Command::Pause).expect("player command");
    h.wait("paused", |h| h.state.playback == Playback::Paused);
    let title = h.now().map(str::to_string);
    h.player.shutdown();

    let started = Instant::now();
    let mut h = Harness::start(options(true));
    h.wait("the restored session", |h| h.state.playback == Playback::Paused && h.now().is_some());
    eprintln!("session restored paused in {:?}: {:?} at {:?}", started.elapsed(), h.now(), h.state.position);
    assert_eq!(h.now().map(str::to_string), title);
}
