//! Field filters, and the matched ranges that results carry for highlighting.

use crate::common;

use common::*;
use honeyamp_search::{Filter, FilterField, Interpretation, Item, Kind, NameHit, Query};

// --- Filters ------------------------------------------------------------------------------

#[test]
fn year_alone_lists_what_it_selects() {
    let engine = engine();
    let found = names(&engine, "year:1997");
    assert_eq!(titles(&found.albums), ["Paper Lanterns Over Quiet Water", "Lantern"]);
    assert_eq!(titles(&found.tracks), ["Harbor Lights", "Lanterns", "Headlights", "The Lantern Keeper"]);
    assert_eq!(found.artists.total, 0, "an artist has no year");
    assert_eq!((found.albums.total, found.tracks.total), (2, 4));
}

#[test]
fn year_ranges_and_years_being_typed() {
    let engine = engine();
    assert_eq!(
        albums(&engine, "year:1990-1999 lantern"),
        ["Lantern", "Lantern Light Parade", "Lanterns", "Paper Lanterns Over Quiet Water"]
    );
    assert_eq!(albums(&engine, "year:1998-1999 lantern"), ["Lantern Light Parade", "Lanterns"]);
    assert_eq!(albums(&engine, "lantern year:1998"), ["Lanterns"]);
    assert_eq!(names(&engine, "year:2010-").albums.total, 3);
    assert_eq!(names(&engine, "year:-1994").albums.total, 2);
    assert_eq!(names(&engine, "year:1990s").albums.total, 8);
    // Half-typed: everything the year can still become.
    assert_eq!(names(&engine, "year:199").albums.total, 8);
    assert_eq!(names(&engine, "year:20").albums.total, 8);
    assert_eq!(names(&engine, "year:2").albums.total, 8);
    assert_eq!(names(&engine, "year:1800").total(), 0);
}

#[test]
fn genre_matches_part_of_a_genre_name() {
    let engine = engine();
    assert_eq!(albums(&engine, "genre:shoegaze"), ["Paper Lanterns Over Quiet Water", "Quiet Water"]);
    assert_eq!(albums(&engine, "genre:SHOEGAZE water"), ["Quiet Water", "Paper Lanterns Over Quiet Water"]);
    assert_eq!(albums(&engine, "genre:dream"), ["Paper Lanterns Over Quiet Water", "Salt & Honey"]);
    assert_eq!(albums(&engine, "genre:\"dream pop\" salt"), ["Salt & Honey"]);
    assert_eq!(albums(&engine, "genre:dream-pop salt"), ["Salt & Honey"]);
    // "Post-Rock" and "Krautrock".
    assert_eq!(names(&engine, "genre:rock").albums.total, 5);
    assert_eq!(albums(&engine, "genre:пост-панк"), ["Долгая зима", "Вокзал"]);
    // Tracks carry the genres they were indexed with.
    assert_eq!(tracks(&engine, "genre:ambient"), ["Hello"]);
    assert_eq!(names(&engine, "genre:polka").total(), 0);
}

#[test]
fn artist_and_album_filters() {
    let engine = engine();
    assert_eq!(albums(&engine, "artist:foxes quiet"), ["Quiet Water", "Paper Lanterns Over Quiet Water"]);
    assert_eq!(albums(&engine, "quiet artist:\"tin foxes\""), ["Quiet Water", "Paper Lanterns Over Quiet Water"]);
    assert_eq!(albums(&engine, "quiet artist:\"glass harbor\""), ["Quiet"]);
    // For an artist the filter looks at the artist's own name.
    assert_eq!(artists(&engine, "artist:lantern"), ["Lantern"]);
    assert_eq!(tracks(&engine, "album:quiet paper"), ["Paper"]);
    assert_eq!(names(&engine, "album:\"quiet water\"").tracks.total, 5);
    assert_eq!(albums(&engine, "album:winterreise"), ["Winterreise"]);
    assert_eq!(names(&engine, "album:quiet").artists.total, 0, "an artist has no album");
    // Filter values are folded, and Cyrillic is reachable by transliteration.
    assert_eq!(artists(&engine, "artist:MARA"), ["Mará Vale"]);
    assert_eq!(albums(&engine, "artist:tihiy"), ["Долгая зима", "Вокзал"]);
    assert_eq!(albums(&engine, "artist:тихий зима"), ["Долгая зима"]);
}

#[test]
fn longer_filter_words_keep_their_only_matching_prefix() {
    let engine =
        engine_of(&[Item::new(Kind::Artist, 0, "Moonlight Moonrise"), Item::new(Kind::Artist, 1, "Moonlight")]);
    for query in ["artist:\"moon moonlight\"", "artist:\"moonlight moon\""] {
        let hits = names(&engine, query).artists.hits;
        assert_eq!(hits.len(), 1, "{query}");
        assert_eq!(hits[0].id, 0);
    }
}

#[test]
fn filters_combine() {
    let engine = engine();
    assert_eq!(albums(&engine, "year:1997 genre:shoegaze artist:foxes"), ["Paper Lanterns Over Quiet Water"]);
    assert_eq!(
        albums(&engine, "year:1990s genre:rock genre:kraut lantern"),
        ["Lantern", "Lantern Light Parade", "Lanterns"]
    );
    // A second word: in the title, or the title next to the artist "Lantern".
    assert_eq!(albums(&engine, "year:1990s genre:rock genre:kraut lantern l"), ["Lantern Light Parade", "Lanterns"]);
    assert_eq!(names(&engine, "year:1997 genre:ambient").total(), 0);
}

#[test]
fn unknown_prefixes_and_bad_values_are_text() {
    let engine = engine();
    let query = Query::parse("of:winter");
    assert!(query.filters().is_empty());
    assert_eq!(query.text(), "of:winter");
    assert_eq!(albums(&engine, "of:winter"), ["Écailles of Winter"]);
    // "year:soon" is two words of text; nothing has them.
    assert!(Query::parse("year:soon").filters().is_empty());
    assert_eq!(names(&engine, "year:soon").total(), 0);
    assert_eq!(
        Query::parse("YEAR:1997 Genre:\"Dream Pop\"").filters(),
        [Filter::Year { from: 1997, to: 1997 }, Filter::Genre("Dream Pop".into())]
    );
}

#[test]
fn filters_apply_to_lyrics_too() {
    let engine = engine();
    assert_eq!(lines(&engine, "lake").total, 2);
    let found = lines(&engine, "year:1997 lake");
    assert_eq!(found.total, 1);
    assert_eq!(found.hits[0].track, 0);
    assert_eq!(lines(&engine, "lake artist:foxes album:quiet").total, 2);
    assert_eq!(lines(&engine, "lake genre:ambient").total, 0);
    // A filter alone does not list lyrics.
    assert_eq!(lines(&engine, "year:1997").total, 0);
}

// --- Matched ranges -----------------------------------------------------------------------

fn first(hits: &[NameHit]) -> &NameHit {
    hits.first().expect("a result")
}

#[test]
fn ranges_mark_the_original_string() {
    let engine = engine();
    let found = names(&engine, "quiet wat");
    let hit = first(&found.albums.hits);
    assert_eq!(marked("Quiet Water", &hit.name_ranges), ["Quiet", "Wat"]);
    assert!(hit.artist_ranges.is_empty() && hit.album_ranges.is_empty());

    let found = names(&engine, "ploqw");
    assert_eq!(
        marked("Paper Lanterns Over Quiet Water", &first(&found.albums.hits).name_ranges),
        ["P", "L", "O", "Q", "W"]
    );

    let found = names(&engine, "light");
    assert_eq!(marked("Headlights", &found.tracks.hits[1].name_ranges), ["light"]);
}

#[test]
fn ranges_survive_folding() {
    let engine = engine();
    // Bytes of the original, whatever folding did to it.
    let found = names(&engine, "ecailles");
    assert_eq!(marked("Écailles of Winter", &first(&found.albums.hits).name_ranges), ["Écailles"]);
    let found = names(&engine, "winters end");
    assert_eq!(marked("Winter's End", &first(&found.tracks.hits).name_ranges), ["Winter's", "End"]);
    let found = names(&engine, "halflight");
    assert_eq!(marked("Half-Light", &first(&found.albums.hits).name_ranges), ["Half", "Light"]);
    let found = names(&engine, "salt and honey");
    assert_eq!(marked("Salt & Honey", &first(&found.albums.hits).name_ranges), ["Salt", "&", "Honey"]);
    let found = names(&engine, "елка йод");
    assert_eq!(marked("Ёлка и йод", &first(&found.albums.hits).name_ranges), ["Ёлка", "йод"]);
    let found = names(&engine, "()");
    assert_eq!(marked("( )", &first(&found.albums.hits).name_ranges), ["(", ")"]);
}

#[test]
fn ranges_in_the_contexts() {
    let engine = engine();
    let found = names(&engine, "tin foxes quiet");
    let hit = first(&found.albums.hits);
    assert_eq!(hit.id, 1);
    assert_eq!(marked("Quiet Water", &hit.name_ranges), ["Quiet"]);
    assert_eq!(marked("The Tin Foxes", &hit.artist_ranges), ["Tin", "Foxes"]);

    let found = names(&engine, "harbor paper lanterns foxes");
    let hit = first(&found.tracks.hits);
    assert_eq!((hit.kind, hit.id), (Kind::Track, 0));
    assert_eq!(marked("Harbor Lights", &hit.name_ranges), ["Harbor"]);
    assert_eq!(marked("The Tin Foxes", &hit.artist_ranges), ["Foxes"]);
    assert_eq!(marked("Paper Lanterns Over Quiet Water", &hit.album_ranges), ["Paper", "Lanterns"]);
}

#[test]
fn ranges_through_the_other_layout_transliteration_and_typos() {
    let engine = engine();
    // "quiet" on the Russian layout.
    let found = names(&engine, "йгшуе");
    let hit = first(&found.albums.hits);
    assert_eq!(hit.interpretation, Interpretation::OtherLayout);
    assert_eq!(marked("Quiet", &hit.name_ranges), ["Quiet"]);
    // "тихий" on the US layout.
    let found = names(&engine, "nb[bq");
    assert_eq!(marked("Тихий Свет", &first(&found.artists.hits).name_ranges), ["Тихий"]);

    // Transliteration: letters of the query and of the name do not line up one to one.
    let found = names(&engine, "molchat ber");
    let hit = first(&found.artists.hits);
    assert_eq!(hit.interpretation, Interpretation::Transliterated);
    assert_eq!(marked("Молчат Берега", &hit.name_ranges), ["Молчат", "Бер"]);
    let found = names(&engine, "tikhiy sv");
    assert_eq!(marked("Тихий Свет", &first(&found.artists.hits).name_ranges), ["Тихий", "Св"]);
    let found = names(&engine, "dolgaya");
    assert_eq!(marked("Долгая зима", &first(&found.albums.hits).name_ranges), ["Долгая"]);
    let found = names(&engine, "лантерн");
    assert_eq!(marked("Lantern", &first(&found.artists.hits).name_ranges), ["Lantern"]);

    // A typo: the range covers the word it was corrected to.
    let found = names(&engine, "lantenr");
    let hit = first(&found.artists.hits);
    assert_eq!(hit.correction.as_deref(), Some("lantern"));
    assert_eq!(marked("Lantern", &hit.name_ranges), ["Lantern"]);
    let found = names(&engine, "conset");
    let hit = first(&found.tracks.hits);
    assert_eq!(marked("Constellation", &hit.name_ranges), ["Conste"]);
    assert_eq!(hit.correction.as_deref(), Some("constellation"), "the whole word, while it is typed");
    // In a query of several words, only the corrected one changes.
    let found = names(&engine, "тихий свте");
    assert_eq!(first(&found.artists.hits).correction.as_deref(), Some("тихий свет"));
}

#[test]
fn decomposed_accents_stay_with_their_letter() {
    // Names read from decomposed file names put the accent after its letter.
    let engine =
        engine_of(&[Item::new(Kind::Artist, 0, "Bjo\u{308}rk"), Item::new(Kind::Artist, 1, "Cafe\u{301} Noir")]);
    let found = names(&engine, "bjo");
    assert_eq!(marked("Bjo\u{308}rk", &first(&found.artists.hits).name_ranges), ["Bjo\u{308}"]);
    let found = names(&engine, "café");
    assert_eq!(marked("Cafe\u{301} Noir", &first(&found.artists.hits).name_ranges), ["Cafe\u{301}"]);
}

#[test]
fn artist_and_album_filters_match_beginnings_of_words_and_order_a_listing() {
    let library = [
        Item::new(Kind::Artist, 0, "Asian Glow"),
        Item::new(Kind::Artist, 1, "Lower Dens"),
        Item::new(Kind::Artist, 2, "Low"),
        Item::new(Kind::Artist, 3, "April Rain"),
        // An artist's other spelling is searched by the filter too.
        Item { artist: Some("Low Tide Choir"), ..Item::new(Kind::Artist, 4, "Хор Отлива") },
        Item { artist: Some("Asian Glow"), ..Item::new(Kind::Album, 0, "Cull") },
        Item { artist: Some("Lower Dens"), ..Item::new(Kind::Album, 1, "Nootropics") },
        Item { artist: Some("Low"), ..Item::new(Kind::Album, 2, "Things We Lost") },
        Item { artist: Some("Low"), ..Item::new(Kind::Album, 3, "Double Negative") },
    ];
    let engine = engine_of(&library);
    let ids = |hits: &[NameHit]| hits.iter().map(|hit| hit.id).collect::<Vec<_>>();
    let found = names(&engine, "artist:low");
    // "Asian Glow" has "low" inside a word only. The artist that is exactly the filter
    // comes first, then in the order the items were given.
    assert_eq!(ids(&found.artists.hits), [2, 4, 1]);
    assert_eq!(ids(&found.albums.hits), [2, 3, 1]);
    // "ar" are the initials of "April Rain", not the beginning of a word.
    assert_eq!(names(&engine, "artist:ar").total(), 0);
    assert_eq!(ids(&names(&engine, "artist:\"tide choir\"").artists.hits), [4]);
}

#[test]
fn short_genre_values_must_begin_a_word() {
    let engine = engine();
    assert_eq!(names(&engine, "genre:o").total(), 0, "no genre has a word that begins with o");
    assert_eq!(names(&engine, "genre:op").total(), 0, "two letters inside a word are noise");
    assert_eq!(
        albums(&engine, "genre:po"),
        ["Paper Lanterns Over Quiet Water", "Écailles of Winter", "Salt & Honey", "Half-Light"],
        "Dream Pop and Post-Rock"
    );
    assert_eq!(names(&engine, "genre:rock").albums.total, 5, "four letters may sit inside a word");
}

#[test]
fn filters_being_typed_are_reported() {
    let query = Query::parse("water genre: artist:\"");
    assert_eq!(query.text(), "water");
    assert_eq!(query.pending_filters(), [FilterField::Genre, FilterField::Artist]);
    assert!(query.filters().is_empty());
    let query = Query::parse("genre:dream");
    assert!(query.pending_filters().is_empty());
    assert_eq!(query.filters()[0].field(), FilterField::Genre);
}

#[test]
fn ranges_are_ordered_and_apart() {
    let engine = engine();
    for text in ["q", "the", "water quiet", "ploqw", "tin foxes quiet", "lantern l p", "a", "о", "light light"] {
        let found = names(&engine, text);
        for (_, section) in found.sections() {
            for hit in &section.hits {
                for ranges in [&hit.name_ranges, &hit.artist_ranges, &hit.album_ranges] {
                    assert!(ranges.iter().all(|range| range.start < range.end), "{text}: {ranges:?}");
                    assert!(ranges.windows(2).all(|pair| pair[0].end < pair[1].start), "{text}: {ranges:?}");
                }
                assert!(
                    !(hit.name_ranges.is_empty() && hit.artist_ranges.is_empty() && hit.album_ranges.is_empty()),
                    "{text}: a result without a marked match"
                );
            }
        }
    }
}
