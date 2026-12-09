//! No query and no library content may panic, and every range must be usable.

use crate::common;

use common::*;
use honeyamp_search::{
    Cancel, Item, Kind, LyricResults, NameResults, Query, SearchEngine, SearchOptions, TrackLyrics, fold,
};

/// A small generator with a fixed seed: the same strings on every run.
struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((self.0 >> 33) as usize) % n.max(1)
    }
}

/// Characters that exercise the folding paths: scripts, marks, symbols, controls, quotes,
/// filter syntax, layout keys.
const POOL: &[&str] = &[
    "a",
    "e",
    "q",
    "w",
    "Z",
    "0",
    "9",
    " ",
    " ",
    "  ",
    "\t",
    "\n",
    "\0",
    "'",
    "’",
    "`",
    ".",
    "..",
    ",",
    ";",
    "[",
    "]",
    "\\",
    "/",
    "&",
    "+",
    "$",
    "!",
    "?",
    ":",
    "\"",
    "-",
    "–",
    "_",
    "(",
    ")",
    "é",
    "É",
    "ö",
    "ß",
    "ø",
    "ı",
    "İ",
    "ǅ",
    "ﬁ",
    "é",
    "\u{301}",
    "\u{306}",
    "\u{308}",
    "\u{200b}",
    "\u{200d}",
    "\u{feff}",
    "\u{202e}",
    "й",
    "и",
    "ё",
    "Ё",
    "я",
    "ж",
    "щ",
    "ъ",
    "ь",
    "є",
    "ї",
    "№",
    "か",
    "が",
    "ｶ",
    "ﾞ",
    "静",
    "光",
    "한",
    "ᄒ",
    "ᅡ",
    "ไ",
    "ع",
    "ב",
    "🎵",
    "👩‍👩‍👧",
    "🇯🇵",
    "∞",
    "♯",
    "½",
    "²",
    "year:",
    "genre:",
    "artist:",
    "album:",
    "year:19",
    "year:1990-",
    "genre:\"",
    "artist:\"x y\"",
    "\u{10ffff}",
];

fn random_text(rng: &mut Rng, pieces: usize) -> String {
    (0..pieces).map(|_| POOL[rng.below(POOL.len())]).collect()
}

fn check_ranges(text: &str, ranges: &[std::ops::Range<usize>], what: &str) {
    let mut end = 0;
    for range in ranges {
        assert!(range.start < range.end && range.end <= text.len(), "{what}: {range:?} in {text:?}");
        assert!(
            text.is_char_boundary(range.start) && text.is_char_boundary(range.end),
            "{what}: {range:?} in {text:?}"
        );
        assert!(range.start >= end, "{what}: ranges out of order");
        end = range.end;
    }
}

/// Runs a query both ways and checks that every result is well-formed.
fn search(engine: &SearchEngine, library: &[Item<'_>], text: &str) -> (NameResults, LyricResults) {
    let query = Query::parse(text);
    let options = SearchOptions { limit: 50, ..SearchOptions::default() };
    let names = engine.search_names(&query, &options, &Cancel::new()).expect("not cancelled");
    let lyrics = engine.search_lyrics(&query, &options, &Cancel::new()).expect("not cancelled");
    for (kind, section) in names.sections() {
        assert!(section.hits.len() <= section.total, "{text:?}");
        assert!(section.hits.windows(2).all(|pair| pair[0] != pair[1]), "{text:?}: a result twice");
        for hit in &section.hits {
            assert_eq!(hit.kind, kind);
            let item = library
                .iter()
                .find(|item| item.kind == kind && item.id == hit.id)
                .unwrap_or_else(|| panic!("{text:?}: unknown id {}", hit.id));
            check_ranges(item.name, &hit.name_ranges, text);
            check_ranges(item.artist.unwrap_or(""), &hit.artist_ranges, text);
            check_ranges(item.album.unwrap_or(""), &hit.album_ranges, text);
        }
    }
    assert!(lyrics.hits.len() <= lyrics.total, "{text:?}");
    for hit in &lyrics.hits {
        check_ranges(&hit.text, std::slice::from_ref(&hit.range), text);
    }
    (names, lyrics)
}

#[test]
fn odd_queries_on_an_ordinary_library() {
    let engine = engine();
    let library = items();
    let long = "quiet water     ".repeat(5_000);
    let handpicked = [
        "",
        " ",
        "\0",
        "\n\n",
        "\u{301}",
        "\u{200b}\u{200b}",
        "\u{202e}retaw teiuq",
        "((((((((",
        "\"",
        "\"\"\"",
        ":",
        "::::",
        "year:",
        "year:-",
        "year:99999999999999999999",
        "year:1997-1990",
        "genre:\"",
        "genre:\"\"",
        "artist:\"unfinished",
        "album:\" \"",
        "artist:artist:artist:",
        "a:b:c:d",
        "🎵",
        "🎵🎵🎵 quiet",
        "ｑｕｉｅｔ",
        "QUIET\u{301}\u{301}\u{301}",
        "q\tu\ni\re t",
        "é".repeat(300).as_str(),
        "ъ".repeat(300).as_str(),
        "a ".repeat(300).as_str(),
        "x".repeat(100_000).as_str(),
        long.as_str(),
    ]
    .map(str::to_string);
    for text in &handpicked {
        search(&engine, &library, text);
    }
    assert_eq!(search(&engine, &library, "ｑｕｉｅｔ").0.albums.hits[0].id, 12, "full-width letters fold");
    assert!(search(&engine, &library, &long).0.albums.total >= 2, "a long query is cut, not refused");

    let mut rng = Rng(0x5eed);
    for round in 0..3_000 {
        let pieces = 1 + rng.below(if round % 10 == 0 { 60 } else { 8 });
        let text = random_text(&mut rng, pieces);
        search(&engine, &library, &text);
    }
}

#[test]
fn odd_names_and_lyrics_in_the_library() {
    let mut rng = Rng(0xfeed);
    let huge = "word ".repeat(20_000);
    let mut texts: Vec<String> = vec![
        String::new(),
        " ".to_string(),
        "\0".to_string(),
        "\u{301}\u{301}".to_string(),
        "🎵".to_string(),
        "( )".to_string(),
        "a".to_string(),
        "й".repeat(2_000),
        "é ".repeat(2_000),
        huge.clone(),
    ];
    for _ in 0..400 {
        let pieces = rng.below(12);
        texts.push(random_text(&mut rng, pieces));
    }
    let mut library: Vec<Item<'_>> = Vec::new();
    for (id, text) in texts.iter().enumerate() {
        let other = &texts[(id * 7 + 3) % texts.len()];
        let kind = Kind::ALL[id % 3];
        library.push(Item {
            artist: (id % 2 == 0).then_some(other.as_str()),
            album: (id % 5 == 0).then_some(text.as_str()),
            year: (id % 4 == 0).then_some(id as u16),
            popularity: [0.0, 1.0, -3.0, f32::NAN, f32::INFINITY][id % 5],
            ..Item::new(kind, id as u64, text)
        });
    }
    let line_sets: Vec<Vec<(u32, &str)>> = (0..40)
        .map(|set| {
            (0..30).map(|line| (line * 500, texts[(set * 31 + line as usize * 3) % texts.len()].as_str())).collect()
        })
        .collect();
    let lyrics: Vec<TrackLyrics<'_>> = line_sets
        .iter()
        .enumerate()
        .map(|(track, lines)| TrackLyrics { track: (track * 3 + 2) as u64, lines, popularity: 0.5 })
        .collect();

    let engine = SearchEngine::new(3).unwrap();
    engine.set_snapshot(engine.build_names(&library).unwrap(), engine.build_lyrics(&lyrics).unwrap());

    // Everything that folds to something can be found by its own text.
    for (id, text) in texts.iter().enumerate().take(7) {
        let (names, _) = search(&engine, &library, text);
        if !fold(text).is_empty() && text.chars().count() < 200 {
            let kind = Kind::ALL[id % 3];
            let section = names.sections()[id % 3].1;
            assert!(section.total > 0, "{kind:?} {text:?} is not found by its own name");
        }
    }
    assert!(search(&engine, &library, "word word").0.total() > 0);
    for _ in 0..1_500 {
        let pieces = 1 + rng.below(6);
        let text = random_text(&mut rng, pieces);
        search(&engine, &library, &text);
    }
}

#[test]
fn folding_never_panics_and_is_stable() {
    let mut rng = Rng(0xf01d);
    for _ in 0..5_000 {
        let pieces = rng.below(20);
        let text = random_text(&mut rng, pieces);
        let folded = fold(&text);
        assert!(!folded.starts_with(' ') && !folded.ends_with(' '), "{text:?} -> {folded:?}");
        assert!(!folded.contains("  "), "{text:?} -> {folded:?}");
        // Folded text does not change when folded again, unless it was kept only because
        // nothing searchable was in it.
        if folded.chars().any(char::is_alphanumeric) {
            assert_eq!(fold(&folded), folded, "{text:?}");
        }
    }
}
