use std::fmt::{self, Write};

use honeyamp_search::{Cancel, Item, Kind, Query, SearchEngine, SearchOptions, TrackLyrics};

struct Fingerprint(u64);

impl Write for Fingerprint {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        for byte in text.bytes() {
            self.0 = (self.0 ^ u64::from(byte)).wrapping_mul(0x100000001b3);
        }
        Ok(())
    }
}

#[test]
fn ranked_results_match_the_reference_corpus() {
    let words = [
        "the",
        "theremin",
        "in",
        "into",
        "night",
        "lights",
        "love",
        "river",
        "тихий",
        "свет",
        "ночь",
        "тише",
        "東京",
        "散歩",
        "café",
        "papier",
        "boîte",
        "moon",
        "water",
        "glass",
        "train",
        "treat",
        "tree",
        "white",
    ];
    let mut random = 20135u32;
    let mut phrase = |length| {
        (0..length)
            .map(|_| {
                random = random.wrapping_mul(1664525).wrapping_add(1013904223);
                words[((random >> 8) as usize) % words.len()]
            })
            .collect::<Vec<_>>()
            .join(" ")
    };
    let artists: Vec<_> = (0..127).map(|_| phrase(2)).collect();
    let albums: Vec<_> = (0..311).map(|_| phrase(3)).collect();
    let titles: Vec<_> = (0..4096).map(|_| phrase(3)).collect();
    let verses: Vec<Vec<_>> =
        (0..titles.len()).map(|_| (0..24).map(|line| (line * 2700, phrase(8))).collect()).collect();
    let mut items: Vec<_> =
        artists.iter().enumerate().map(|(id, name)| Item::new(Kind::Artist, id as u64, name)).collect();
    items.extend(albums.iter().enumerate().map(|(id, title)| Item {
        artist: Some(&artists[id % artists.len()]),
        year: Some(1990 + (id % 35) as u16),
        genres: if id % 3 == 0 { &["rock"] } else { &["pop"] },
        ..Item::new(Kind::Album, id as u64, title)
    }));
    items.extend(
        titles
            .iter()
            .enumerate()
            .map(|(id, title)| {
                let album = &items[id % albums.len() + artists.len()];
                Item {
                    artist: album.artist,
                    album: Some(album.name),
                    year: album.year,
                    genres: album.genres,
                    artist_differs: id % 7 == 0,
                    popularity: (id % 13) as f32 / 13.0,
                    ..Item::new(Kind::Track, id as u64, title)
                }
            })
            .collect::<Vec<_>>(),
    );
    let lyrics: Vec<_> = verses
        .iter()
        .enumerate()
        .map(|(id, lines)| TrackLyrics { track: id as u64, lines, popularity: (id % 13) as f32 / 13.0 })
        .collect();
    let engine = SearchEngine::new(4).unwrap();
    engine.set_snapshot(engine.build_names(&items).unwrap(), engine.build_lyrics(&lyrics).unwrap());

    // Fingerprint the original ranked lists, including totals, highlights and interpretations.
    let mut actual = Fingerprint(0xcbf29ce484222325);
    for text in [
        "the night",
        "еру тшпре",
        "тихий свет",
        "nb[bbq cdtn",
        "tikhiy svet",
        "東京 散",
        "love in",
        "trer",
        "ligths",
        "café",
        "wat",
        "hite",
        "thn",
        "year:1997",
        "genre:rock love",
        "night year:2001",
        "artist:night lights",
        "in the",
        "the the",
        "и",
        "zqw",
    ] {
        for (byte, ch) in text.char_indices() {
            let query = Query::parse(&text[..byte + ch.len_utf8()]);
            let found = engine.search(&query, &SearchOptions::default(), &Cancel::new()).unwrap();
            writeln!(actual, "{found:?}").unwrap();
        }
    }
    // Includes guest tracks whose title or artist begins with "the" or "in"
    // even when that word occurs in full in the album title.
    assert_eq!(actual.0, 103251875912347439);
}
