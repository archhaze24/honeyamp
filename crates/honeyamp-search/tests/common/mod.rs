//! A small made-up library shared by the integration tests.

#![allow(dead_code)]

use std::ops::Range;

use honeyamp_search::{
    Cancel, Item, Kind, LyricIndex, LyricResults, LyricSource, NameIndex, NameResults, Query, SearchEngine,
    SearchOptions, SectionResults, TrackLyrics,
};

pub const ARTISTS: &[&str] = &[
    "The Tin Foxes",
    "Mará Vale",
    "Тихий Свет",
    "Glass Harbor",
    "Lantern",
    "Молчат Берега",
    "DJ Rust",
    "!!!",
    "Winter",
    "Radio Constellation",
];

/// Title, artist, year, genres, popularity.
pub const ALBUMS: &[(&str, usize, u16, &[&str], f32)] = &[
    ("Paper Lanterns Over Quiet Water", 0, 1997, &["Shoegaze", "Dream Pop"], 0.0),
    ("Quiet Water", 0, 1994, &["Shoegaze"], 0.0),
    ("Écailles of Winter", 1, 2003, &["Post-Rock"], 0.0),
    ("Долгая зима", 2, 2011, &["Пост-панк"], 0.0),
    ("( )", 3, 2002, &["Ambient"], 0.0),
    ("Salt & Honey", 3, 1999, &["Dream Pop"], 0.0),
    ("Вокзал", 2, 2014, &["Пост-панк"], 0.0),
    ("DJ Rust Live", 6, 2001, &["Electronic"], 0.0),
    ("Lantern", 4, 1997, &["Krautrock"], 0.0),
    ("Lanterns", 4, 1998, &["Krautrock"], 0.3),
    ("Lantern Light Parade", 4, 1999, &["Krautrock"], 0.9),
    ("Winterreise", 8, 1990, &[], 0.0),
    ("Quiet", 3, 1995, &["Ambient"], 0.0),
    ("Half-Light", 1, 2005, &["Post-Rock"], 0.0),
    ("Ёлка и йод", 5, 2019, &["Шугейз"], 0.0),
    ("Night Shift", 6, 2004, &["Electronic"], 0.0),
];

/// Title and album.
pub const TRACKS: &[(&str, usize)] = &[
    ("Harbor Lights", 0),
    ("Winter's End", 2),
    ("Белый шум", 3),
    ("Lanterns", 0),
    ("Paper", 1),
    ("Quiet Water", 1),
    ("Привет", 6),
    ("Hello", 4),
    ("Constellation", 9),
    ("Don't Sleep", 1),
    ("Headlights", 8),
    ("The Lantern Keeper", 8),
];

/// Track, then its lines as time and text.
pub const LYRICS: &[(u64, &[(u32, &str)])] = &[
    (
        0,
        &[
            (1_000, "Paper boats on a copper lake"),
            (5_000, "We don't sleep, we drift"),
            (9_000, "Paper boats on a copper lake"),
            (12_000, ""),
        ],
    ),
    (2, &[(2_000, "Тихий свет над рекой"), (6_000, "Ещё один день")]),
    (4, &[(3_000, "A newspaper, a lake house"), (7_000, "Écailles & ashes")]),
];

pub fn items() -> Vec<Item<'static>> {
    let mut items = Vec::new();
    for (id, name) in ARTISTS.iter().enumerate() {
        items.push(Item::new(Kind::Artist, id as u64, name));
    }
    for (id, (title, artist, year, genres, popularity)) in ALBUMS.iter().enumerate() {
        items.push(Item {
            artist: Some(ARTISTS[*artist]),
            year: Some(*year),
            genres,
            popularity: *popularity,
            ..Item::new(Kind::Album, id as u64, title)
        });
    }
    for (id, (title, album)) in TRACKS.iter().enumerate() {
        let (album_title, artist, year, genres, _) = ALBUMS[*album];
        items.push(Item {
            artist: Some(ARTISTS[artist]),
            album: Some(album_title),
            year: Some(year),
            genres,
            ..Item::new(Kind::Track, id as u64, title)
        });
    }
    items
}

pub fn lyrics() -> Vec<TrackLyrics<'static>> {
    LYRICS.iter().map(|(track, lines)| TrackLyrics { track: *track, lines, popularity: 0.0 }).collect()
}

/// An engine over the made-up library.
pub fn engine_with(threads: usize) -> SearchEngine {
    let engine = SearchEngine::new(threads).expect("threads start");
    engine.set_snapshot(
        engine.build_names(&items()).expect("names fit"),
        engine.build_lyrics(&lyrics()).expect("lyrics fit"),
    );
    engine
}

/// An engine over `library`, without lyrics.
pub fn engine_of<G: AsRef<str> + Sync>(library: &[Item<'_, G>]) -> SearchEngine {
    let engine = SearchEngine::new(2).expect("threads start");
    engine.set_snapshot(engine.build_names(library).expect("names fit"), LyricIndex::default());
    engine
}

/// An engine over the lyrics of `tracks`, without names.
pub fn engine_with_lyrics<T: LyricSource>(threads: usize, tracks: &[T]) -> SearchEngine {
    let engine = SearchEngine::new(threads).expect("threads start");
    engine.set_snapshot(NameIndex::default(), engine.build_lyrics(tracks).expect("lyrics fit"));
    engine
}

pub fn engine() -> SearchEngine {
    engine_with(2)
}

pub fn options() -> SearchOptions {
    SearchOptions::default()
}

pub fn names(engine: &SearchEngine, text: &str) -> NameResults {
    engine.search_names(&Query::parse(text), &options(), &Cancel::new()).expect("not cancelled")
}

pub fn lines(engine: &SearchEngine, text: &str) -> LyricResults {
    engine.search_lyrics(&Query::parse(text), &options(), &Cancel::new()).expect("not cancelled")
}

/// The names of a section's hits, best first.
pub fn titles(section: &SectionResults) -> Vec<&'static str> {
    section
        .hits
        .iter()
        .map(|hit| match hit.kind {
            Kind::Album => ALBUMS[hit.id as usize].0,
            Kind::Artist => ARTISTS[hit.id as usize],
            Kind::Track => TRACKS[hit.id as usize].0,
        })
        .collect()
}

pub fn albums(engine: &SearchEngine, text: &str) -> Vec<&'static str> {
    titles(&names(engine, text).albums)
}

pub fn artists(engine: &SearchEngine, text: &str) -> Vec<&'static str> {
    titles(&names(engine, text).artists)
}

pub fn tracks(engine: &SearchEngine, text: &str) -> Vec<&'static str> {
    titles(&names(engine, text).tracks)
}

/// The parts of `text` that the ranges cover.
pub fn marked<'a>(text: &'a str, ranges: &[Range<usize>]) -> Vec<&'a str> {
    ranges.iter().map(|range| &text[range.clone()]).collect()
}

/// Position of `name` in `list`, for order assertions.
pub fn position(list: &[&str], name: &str) -> usize {
    list.iter().position(|entry| *entry == name).unwrap_or_else(|| panic!("{name:?} is missing from {list:?}"))
}
