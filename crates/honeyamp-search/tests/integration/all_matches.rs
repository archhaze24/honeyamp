//! Every match of a query, for filtering a whole list: the same items as the ranked
//! search, all of them.

use crate::common;

use common::*;
use honeyamp_search::{Cancel, Cancelled, Query, SearchOptions, TrackLyrics};

fn unlimited() -> SearchOptions {
    SearchOptions { limit: usize::MAX, ..SearchOptions::default() }
}

#[test]
fn all_matches_are_the_ranked_hits_without_a_limit() {
    let engine = engine();
    for text in ["paper", "lake", "the", "qw", "watre", "year:1990-1999", "kino", "ыгт", "zzzz", "a"] {
        let query = Query::parse(text);
        let ranked = engine.search_names(&query, &unlimited(), &Cancel::new()).expect("not cancelled");
        let all = engine.match_names(&query, &Cancel::new()).expect("not cancelled");
        let ids = |hits: &[honeyamp_search::NameHit]| {
            let mut ids: Vec<u64> = hits.iter().map(|hit| hit.id).collect();
            ids.sort_unstable();
            ids.dedup();
            ids
        };
        assert_eq!(all.albums, ids(&ranked.albums.hits), "{text}: albums");
        assert_eq!(all.artists, ids(&ranked.artists.hits), "{text}: artists");
        assert_eq!(all.tracks, ids(&ranked.tracks.hits), "{text}: tracks");
        let corrected = [&ranked.albums, &ranked.artists, &ranked.tracks]
            .iter()
            .flat_map(|section| section.hits.iter())
            .filter(|hit| hit.correction.is_some())
            .max_by_key(|hit| hit.score)
            .and_then(|hit| hit.correction.clone());
        assert_eq!(all.correction.is_some(), corrected.is_some(), "{text}: correction");
        assert_eq!(all.generation, ranked.generation);
        assert_eq!(all.is_empty(), ranked.total() == 0, "{text}");
    }
}

#[test]
fn lyric_matches_name_each_track_once() {
    let engine = engine();
    let all = engine.match_lyric_tracks(&Query::parse("paper"), &Cancel::new()).expect("not cancelled");
    assert_eq!(all.tracks, [0, 4], "a line sung twice and a part of a word");
    let all = engine.match_lyric_tracks(&Query::parse("lake"), &Cancel::new()).expect("not cancelled");
    assert_eq!(all.tracks, [0, 4]);
    assert!(engine.match_lyric_tracks(&Query::parse("year:1990"), &Cancel::new()).expect("ok").tracks.is_empty());
    assert!(engine.match_lyric_tracks(&Query::parse("nothing like it"), &Cancel::new()).expect("ok").tracks.is_empty());
}

#[test]
fn lyric_matches_agree_with_the_lines_of_many_tracks() {
    // Many tracks with several matching lines each, over several chunks.
    let texts: Vec<Vec<(u32, String)>> = (0..3_000)
        .map(|track| {
            (0..40)
                .map(|line| {
                    let text = match (track % 7, line % 5) {
                        (0, 0) => format!("the lantern song number {track} {line}"),
                        (3, 2) => format!("a lanternfish swims by {line}"),
                        _ => format!("plain words of line {line} in track {track}"),
                    };
                    (line * 1000, text)
                })
                .collect()
        })
        .collect();
    let tracks: Vec<TrackLyrics<'_, String>> = texts
        .iter()
        .enumerate()
        .map(|(track, lines)| TrackLyrics { track: track as u64, lines, popularity: 0.0 })
        .collect();
    let engine = engine_with_lyrics(3, &tracks);
    for text in ["lantern", "lanternfish", "plain words", "number 7"] {
        let query = Query::parse(text);
        let lines = engine.search_lyrics(&query, &unlimited(), &Cancel::new()).expect("not cancelled");
        let mut expected: Vec<u64> = lines.hits.iter().map(|hit| hit.track).collect();
        expected.sort_unstable();
        expected.dedup();
        let all = engine.match_lyric_tracks(&query, &Cancel::new()).expect("not cancelled");
        assert_eq!(all.tracks, expected, "{text}");
    }
}

#[test]
fn a_cancelled_match_says_so() {
    let engine = engine();
    let cancel = Cancel::new();
    cancel.cancel();
    assert_eq!(engine.match_names(&Query::parse("paper"), &cancel), Err(Cancelled));
    assert_eq!(engine.match_lyric_tracks(&Query::parse("paper"), &cancel), Err(Cancelled));
}
