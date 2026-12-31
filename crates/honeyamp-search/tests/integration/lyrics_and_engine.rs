//! Lyric search and the engine's behaviour around a query: cancelling, snapshots, threads.

use crate::common;

use std::sync::Arc;

use common::*;
use honeyamp_search::{
    Cancel, Cancelled, Interpretation, Item, Kind, LyricSource, Query, QueryChannel, SearchEngine, SearchOptions,
    TrackLyrics,
};

// --- Lyrics -------------------------------------------------------------------------------

#[test]
fn a_hit_knows_its_track_time_and_matched_range() {
    let engine = engine();
    let found = lines(&engine, "copper lake");
    // The line is sung twice; it is reported once, at its first time.
    assert_eq!(found.total, 1);
    let hit = &found.hits[0];
    assert_eq!((hit.track, hit.time_ms), (0, 1_000));
    assert_eq!(hit.text, "Paper boats on a copper lake");
    assert_eq!(&hit.text[hit.range.clone()], "copper lake");
    assert_eq!(hit.interpretation, Interpretation::AsTyped);
}

#[test]
fn lyrics_are_folded_like_names() {
    let engine = engine();
    let found = lines(&engine, "DONT sleep");
    assert_eq!((found.hits[0].track, found.hits[0].time_ms), (0, 5_000));
    assert_eq!(&found.hits[0].text[found.hits[0].range.clone()], "don't sleep");
    // `ё` typed as `е`, and `&` typed as a word.
    let found = lines(&engine, "еще один");
    assert_eq!(found.hits[0].time_ms, 6_000);
    assert_eq!(&found.hits[0].text[found.hits[0].range.clone()], "Ещё один");
    let found = lines(&engine, "ecailles and ashes");
    assert_eq!(&found.hits[0].text[found.hits[0].range.clone()], "Écailles & ashes");
}

#[test]
fn a_match_stays_within_one_line() {
    let engine = engine();
    assert_eq!(lines(&engine, "lake we").total, 0);
    assert_eq!(lines(&engine, "drift paper").total, 0);
}

#[test]
fn whole_words_rank_above_parts_of_words() {
    let engine = engine();
    let found = lines(&engine, "paper");
    assert_eq!(found.total, 2);
    assert_eq!(found.hits.iter().map(|hit| hit.track).collect::<Vec<_>>(), [0, 4]);
    assert!(found.hits[0].score > found.hits[1].score);
    assert_eq!(&found.hits[1].text[found.hits[1].range.clone()], "paper");
    assert!(found.hits[1].text.starts_with("A newspaper"));
    // A whole line beats a line that only contains the words.
    let lyrics_a = [(0, "We drift"), (1, "We drift away")];
    let engine = engine_with_lyrics(1, &[TrackLyrics { track: 9, lines: &lyrics_a[..], popularity: 0.0 }]);
    let found = lines(&engine, "we drift");
    assert_eq!(found.hits.iter().map(|hit| hit.time_ms).collect::<Vec<_>>(), [0, 1]);
}

/// An engine with the lyrics of one track and nothing else.
fn engine_with_lines(lines: &[(u32, &str)]) -> SearchEngine {
    engine_with_lyrics(2, &[TrackLyrics { track: 3, lines, popularity: 0.0 }])
}

#[test]
fn every_occurrence_in_a_line_is_considered() {
    let engine = engine_with_lines(&[(0, "A newspaper, paper boats"), (1, "Newspapers")]);
    // Three letters must begin a word: the first "pap" of the line is inside a word, the
    // second one begins "paper".
    let found = lines(&engine, "pap");
    assert_eq!(found.total, 1);
    assert_eq!(found.hits[0].range, 13..16);
    // The whole word ranks the line, not the part of a word before it.
    let found = lines(&engine, "paper");
    assert_eq!(found.total, 2);
    assert_eq!(found.hits[0].time_ms, 0);
    assert_eq!(found.hits[0].range, 13..18);
    assert!(found.hits[0].score > found.hits[1].score);
}

#[test]
fn a_line_that_two_readings_match_counts_once() {
    // "ghbdtn" is "привет" typed on the US layout; the line has both.
    let engine = engine_with_lines(&[(0, "ghbdtn means привет"), (1, "Привет")]);
    let found = lines(&engine, "ghbdtn");
    assert_eq!(found.total, 2);
    assert_eq!(found.hits.len(), 2);
    assert_eq!((found.hits[0].time_ms, found.hits[0].interpretation), (0, Interpretation::AsTyped));
    assert_eq!(&found.hits[0].text[found.hits[0].range.clone()], "ghbdtn");
    assert_eq!((found.hits[1].time_ms, found.hits[1].interpretation), (1, Interpretation::OtherLayout));
}

#[test]
fn lyrics_typed_on_the_wrong_layout() {
    let engine = engine();
    // "ещё один"
    let found = lines(&engine, "tot jlby");
    assert_eq!(found.hits[0].time_ms, 6_000);
    assert_eq!(found.hits[0].interpretation, Interpretation::OtherLayout);
    // "copper"
    let found = lines(&engine, "сщззук");
    assert_eq!(found.hits[0].time_ms, 1_000);
    assert_eq!(&found.hits[0].text[found.hits[0].range.clone()], "copper");
}

#[test]
fn decomposed_letters_on_the_wrong_layout() {
    let engine = engine_with_lines(&[(0, "Quiet water")]);
    let found = lines(&engine, "и\u{306}гшуе");
    assert_eq!(found.total, 1);
    assert_eq!(found.hits[0].interpretation, Interpretation::OtherLayout);
    assert_eq!(&found.hits[0].text[found.hits[0].range.clone()], "Quiet");
}

#[test]
fn latin_words_next_to_kana_have_word_boundaries() {
    let engine = engine_with_lines(&[(0, "daylight"), (1, "このdayは"), (2, "birthday")]);
    let found = lines(&engine, "day");
    assert_eq!(found.total, 2);
    assert_eq!(found.hits[0].time_ms, 1);
    assert_eq!(&found.hits[0].text[found.hits[0].range.clone()], "day");
}

#[test]
fn short_queries_are_kept_out_of_lyrics() {
    let engine = engine();
    assert_eq!(lines(&engine, "p").total, 0);
    assert_eq!(lines(&engine, "pa").total, 0);
    assert_eq!(lines(&engine, "pap").total, 1, "three letters begin a word");
    assert_eq!(lines(&engine, "ake").total, 0, "three letters inside a word are noise");
    assert_eq!(lines(&engine, "spap").total, 1, "four letters may sit inside a word");
    assert_eq!(lines(&engine, "").total, 0);
}

#[test]
fn popularity_orders_equal_lines() {
    let first = [(1_000, "Under the copper sky")];
    let second = [(2_000, "Under the copper moon")];
    let tracks = [
        TrackLyrics { track: 1, lines: &first[..], popularity: 0.1 },
        TrackLyrics { track: 2, lines: &second[..], popularity: 0.8 },
    ];
    let engine = engine_with_lyrics(2, &tracks);
    let found = lines(&engine, "copper");
    assert_eq!(found.hits.iter().map(|hit| hit.track).collect::<Vec<_>>(), [2, 1]);
}

/// Lyrics kept the way an application might keep them.
struct Song {
    id: u64,
    lines: Vec<(u32, String)>,
}

impl LyricSource for Song {
    fn track(&self) -> u64 {
        self.id
    }

    fn lines(&self) -> impl Iterator<Item = (u32, &str)> {
        self.lines.iter().map(|(time, text)| (*time, text.as_str()))
    }
}

/// Enough generated lines to spread over many scan chunks.
fn many_songs() -> Vec<Song> {
    let words = ["copper", "lake", "paper", "boats", "drift", "тихий", "свет", "winter", "stone", "ash", "glass"];
    let mut state = 7u64;
    let mut next = move || {
        state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (state >> 33) as usize
    };
    (0..600)
        .map(|id| Song {
            id,
            lines: (0..50)
                .map(|line| {
                    let text: Vec<&str> = (0..3 + next() % 5).map(|_| words[next() % words.len()]).collect();
                    (line * 1_000, format!("{} {id} {line}", text.join(" ")))
                })
                .collect(),
        })
        .collect()
}

#[test]
fn chunks_and_threads_do_not_change_the_results() {
    let songs = many_songs();
    let reference = engine_with_lyrics(1, &songs);
    let index = reference.lyrics();
    assert_eq!(index.line_count(), 30_000);
    assert_eq!(index.track_count(), 600);
    assert!(index.heap_bytes() > 30_000 * 20);

    // Count by hand what the scan must find.
    let expected = songs.iter().flat_map(|song| &song.lines).filter(|line| line.1.contains("copper lake")).count();
    let found = lines(&reference, "copper lake");
    assert!(expected > 100);
    assert_eq!(found.total, expected);
    for hit in &found.hits {
        assert_eq!(&hit.text[hit.range.clone()], "copper lake");
        let song = &songs[hit.track as usize];
        assert!(song.lines.iter().any(|line| line.0 == hit.time_ms && line.1 == hit.text));
    }
    for threads in [2, 5] {
        let engine = engine_with_lyrics(threads, &songs);
        for text in ["copper lake", "тихий свет", "ash 599 49", "stone", "njn", "ыещту"] {
            assert_eq!(lines(&engine, text), lines(&reference, text), "{text} on {threads} threads");
        }
    }
    // The very first and the very last line are reachable.
    let first = lines(&reference, &songs[0].lines[0].1);
    assert_eq!((first.total, first.hits[0].track, first.hits[0].time_ms), (1, 0, 0));
    let last = lines(&reference, &songs[599].lines[49].1);
    assert_eq!((last.total, last.hits[0].track, last.hits[0].time_ms), (1, 599, 49_000));
}

#[test]
fn scheduling_samples_never_exclude_an_unsampled_block() {
    // The last partial block is outside the eight chunks sampled for scheduling.
    let last = 25 * 128 + 11;
    let ordinary = [(500, "common phrase")];
    let rare = [(700, "common phrase"), (950, "quartz lantern")];
    let songs: Vec<_> = (0..=last)
        .map(|track| TrackLyrics {
            track,
            lines: if track == last { &rare[..] } else { &ordinary[..] },
            popularity: 0.0,
        })
        .collect();
    for threads in [1, 4] {
        let engine = engine_with_lyrics(threads, &songs);
        let cancel = Cancel::new();
        let query = Query::parse("quartz lantern");
        let found = engine.search(&query, &SearchOptions::default(), &cancel).unwrap();
        assert_eq!(found.names.generation, found.lyrics.generation);
        assert_eq!(found.lyrics.total, 1);
        assert_eq!(found.lyrics.hits[0].track, last);
        let matches = engine.match_lyric_tracks(&query, &cancel).unwrap();
        assert_eq!(matches.tracks, [last]);
        assert_eq!(matches.first_line_ms, [950]);
        assert_eq!(lines(&engine, "common").total, songs.len());
    }
}

// --- Engine -------------------------------------------------------------------------------

#[test]
fn a_cancelled_query_returns_nothing() {
    let engine = engine();
    let cancel = Cancel::new();
    cancel.cancel();
    let query = Query::parse("lantern");
    assert_eq!(engine.search_names(&query, &options(), &cancel), Err(Cancelled));
    assert_eq!(engine.search_lyrics(&query, &options(), &cancel), Err(Cancelled));
    assert_eq!(engine.search(&query, &options(), &cancel), Err(Cancelled));
    // A clone shares the flag; a fresh handle does not.
    let cancel = Cancel::new();
    let handle = cancel.clone();
    assert!(engine.search_names(&query, &options(), &cancel).is_ok());
    handle.cancel();
    assert!(cancel.is_cancelled());
    assert_eq!(engine.search_names(&query, &options(), &cancel), Err(Cancelled));
    assert!(engine.search_names(&query, &options(), &Cancel::new()).is_ok());
}

#[test]
fn a_newer_keystroke_stops_an_older_query() {
    let engine = engine();
    let (field, other_field) = (QueryChannel::new(), QueryChannel::new());
    let older = field.next_query();
    let elsewhere = other_field.next_query();
    let newer = field.next_query();
    let query = Query::parse("quiet");
    assert_eq!(engine.search_names(&query, &options(), &older), Err(Cancelled));
    assert!(engine.search_names(&query, &options(), &newer).is_ok());
    assert!(engine.search_names(&query, &options(), &elsewhere).is_ok(), "another field is not cancelled");
}

#[test]
fn a_query_can_be_cancelled_while_it_runs() {
    let songs = many_songs();
    let engine = Arc::new(engine_with_lyrics(2, &songs));
    // Keep searching from another thread until one search is caught in flight or the
    // attempts run out; a search that finished before the cancel is fine too.
    let query = Query::parse("copper");
    for _ in 0..200 {
        let cancel = Cancel::new();
        let handle = cancel.clone();
        let searching = Arc::clone(&engine);
        let worker = std::thread::scope(|scope| {
            let worker = scope.spawn(|| searching.search_lyrics(&query, &SearchOptions::default(), &cancel));
            handle.cancel();
            worker.join()
        });
        match worker.expect("the search does not panic") {
            Err(Cancelled) => return,
            Ok(found) => assert!(found.total > 0),
        }
    }
}

#[test]
fn names_and_lyrics_are_asked_separately() {
    let engine = engine();
    let query = Query::parse("paper");
    let names = engine.search_names(&query, &options(), &Cancel::new()).unwrap();
    let lyrics = engine.search_lyrics(&query, &options(), &Cancel::new()).unwrap();
    assert_eq!(titles(&names.tracks), ["Paper"]);
    assert_eq!(lyrics.total, 2);
    let both = engine.search(&query, &options(), &Cancel::new()).unwrap();
    assert_eq!((both.names, both.lyrics), (names, lyrics));
}

#[test]
fn an_empty_engine_and_an_empty_query_find_nothing() {
    let engine = SearchEngine::new(1).unwrap();
    assert!(engine.names().is_empty() && engine.lyrics().is_empty());
    assert_eq!(names(&engine, "quiet").total(), 0);
    assert_eq!(lines(&engine, "quiet").total, 0);
    let engine = common::engine();
    for text in ["", "   ", "\t"] {
        assert_eq!(names(&engine, text).total(), 0);
        assert_eq!(lines(&engine, text).total, 0);
    }
}

#[test]
fn a_new_snapshot_replaces_the_old_one() {
    let engine = engine();
    let before = engine.names();
    assert_eq!(before.len(Kind::Album), ALBUMS.len());
    assert_eq!(before.len(Kind::Artist), ARTISTS.len());
    assert_eq!(before.len(Kind::Track), TRACKS.len());
    assert!(before.heap_bytes() > 0 && before.word_count() > 20);

    let mut library = items();
    library.push(Item { artist: Some("Glass Harbor"), ..Item::new(Kind::Album, 99, "Quiet Engines") });
    let generation = engine.generation();
    assert_eq!(engine.set_snapshot(engine.build_names(&library).unwrap(), engine.lyrics()), generation + 1);
    let found = names(&engine, "quiet eng");
    assert_eq!(found.albums.hits[0].id, 99);
    assert_eq!(found.generation, generation + 1);
    // Whoever still holds the old snapshot is not disturbed.
    assert_eq!(before.len(Kind::Album), ALBUMS.len());

    engine.set_snapshot(engine.names(), engine.build_lyrics(&[] as &[TrackLyrics<'_>]).unwrap());
    let found = lines(&engine, "copper");
    assert_eq!((found.total, found.generation), (0, generation + 2));
}

#[test]
fn results_tell_the_snapshot_they_come_from() {
    let engine = engine();
    let query = Query::parse("paper");
    let old = engine.search(&query, &options(), &Cancel::new()).unwrap();
    assert_eq!((old.names.generation, old.lyrics.generation), (1, 1));
    // A rescan renumbers the tracks: the old results are recognisably stale.
    let mut library = items();
    for item in &mut library {
        item.id += 100;
    }
    let renumbered: Vec<TrackLyrics<'_>> =
        lyrics().into_iter().map(|track| TrackLyrics { track: track.track + 100, ..track }).collect();
    let generation =
        engine.set_snapshot(engine.build_names(&library).unwrap(), engine.build_lyrics(&renumbered).unwrap());
    assert_eq!(generation, 2);
    let new = engine.search(&query, &options(), &Cancel::new()).unwrap();
    assert_eq!((new.names.generation, new.lyrics.generation), (2, 2));
    assert_eq!(new.names.tracks.hits[0].id, old.names.tracks.hits[0].id + 100);
    // Lyrics are filtered through the names they were set with: the new identifiers.
    let filtered = engine.search_lyrics(&Query::parse("paper album:paper"), &options(), &Cancel::new()).unwrap();
    assert_eq!(filtered.hits.iter().map(|hit| hit.track).collect::<Vec<_>>(), [100]);
}

/// Lyrics whose reading blocks until it is let go, to hold a build in progress.
struct Held {
    release: std::sync::Mutex<std::sync::mpsc::Receiver<()>>,
    timed_out: std::sync::atomic::AtomicBool,
}

impl LyricSource for Held {
    fn track(&self) -> u64 {
        0
    }

    fn lines(&self) -> impl Iterator<Item = (u32, &str)> {
        let release = self.release.lock().unwrap();
        if release.recv_timeout(std::time::Duration::from_secs(10)).is_err() {
            self.timed_out.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        [(0, "held line")].into_iter()
    }
}

#[test]
fn searches_do_not_wait_for_a_build() {
    // One search thread: were the build on it, the search would wait for the build, and
    // the build waits for the search.
    let engine = SearchEngine::new(1).unwrap();
    engine.set_snapshot(engine.build_names(&items()).unwrap(), engine.build_lyrics(&lyrics()).unwrap());
    let (release, held) = std::sync::mpsc::channel();
    let source = Held { release: std::sync::Mutex::new(held), timed_out: false.into() };
    std::thread::scope(|scope| {
        let build = scope.spawn(|| engine.build_lyrics(std::slice::from_ref(&source)).unwrap());
        // Let the build start and block.
        std::thread::sleep(std::time::Duration::from_millis(50));
        assert_eq!(titles(&names(&engine, "quiet water").albums)[0], "Quiet Water");
        assert_eq!(lines(&engine, "copper").total, 1);
        release.send(()).unwrap();
        assert_eq!(build.join().unwrap().line_count(), 1);
    });
    assert!(!source.timed_out.load(std::sync::atomic::Ordering::Relaxed), "the search waited for the build");
}

#[test]
fn items_can_borrow_owned_genres() {
    let genres: Vec<String> = ["Shoegaze", "Dream Pop"].into_iter().map(String::from).collect();
    let library = [Item {
        id: 1,
        kind: Kind::Album,
        name: "Quiet Water",
        artist: None,
        album: None,
        year: None,
        genres: &genres[..],
        popularity: 0.0,
        artist_differs: false,
    }];
    let engine = engine_of(&library);
    assert_eq!(names(&engine, "genre:dream").albums.total, 1);
}
