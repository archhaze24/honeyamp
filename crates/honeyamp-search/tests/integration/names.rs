//! Name matching, folding and ranking.

use crate::common;

use common::*;
use honeyamp_search::{Cancel, Item, Kind, NameResults, Place, Query, SearchOptions, Tier};

// --- Matching -----------------------------------------------------------------------------

#[test]
fn initials_find_a_long_title() {
    let engine = engine();
    assert_eq!(albums(&engine, "ploqw"), ["Paper Lanterns Over Quiet Water"]);
    assert_eq!(artists(&engine, "ttf"), ["The Tin Foxes"]);
    // Initials of some of the words, in order.
    assert_eq!(albums(&engine, "plq").first(), Some(&"Paper Lanterns Over Quiet Water"));
}

#[test]
fn beginnings_of_words_match() {
    let engine = engine();
    assert_eq!(albums(&engine, "pap lan"), ["Paper Lanterns Over Quiet Water"]);
    assert_eq!(albums(&engine, "eca")[0], "Écailles of Winter");
    assert_eq!(tracks(&engine, "harb li"), ["Harbor Lights"]);
    // Two words typed as one.
    assert_eq!(albums(&engine, "halfli"), ["Half-Light"]);
    assert_eq!(albums(&engine, "quietwater")[0], "Quiet Water");
}

#[test]
fn words_match_in_any_order() {
    let engine = engine();
    let typed_in_order = albums(&engine, "quiet water");
    let reversed = albums(&engine, "water quiet");
    assert_eq!(typed_in_order, ["Quiet Water", "Paper Lanterns Over Quiet Water"]);
    assert_eq!(reversed, typed_in_order);
    // The order typed still counts for something.
    let score = |text: &str| names(&engine, text).albums.hits[0].score;
    assert!(score("quiet water") > score("water quiet"));
}

#[test]
fn every_word_must_match() {
    let engine = engine();
    assert!(albums(&engine, "quiet fire").is_empty());
    assert!(names(&engine, "quiet zzz").total() == 0);
}

#[test]
fn an_album_is_found_by_its_artist_and_a_track_needs_its_title() {
    let engine = engine();
    // The artist's name brings the artist's albums.
    let found = albums(&engine, "tin foxes");
    assert_eq!(found, ["Paper Lanterns Over Quiet Water", "Quiet Water"]);
    // Artist and title words together.
    assert_eq!(albums(&engine, "vale winter"), ["Écailles of Winter"]);
    assert_eq!(albums(&engine, "foxes quiet")[0], "Quiet Water");
    // Tracks do not follow their artist's name alone.
    assert!(tracks(&engine, "tin foxes").is_empty());
    assert_eq!(tracks(&engine, "foxes harbor"), ["Harbor Lights"]);
    assert_eq!(tracks(&engine, "quiet water paper"), ["Paper"]);
}

// --- Folding ------------------------------------------------------------------------------

#[test]
fn case_diacritics_and_punctuation_do_not_matter() {
    let engine = engine();
    assert_eq!(artists(&engine, "mara vale"), ["Mará Vale"]);
    assert_eq!(artists(&engine, "MARÁ VALE"), ["Mará Vale"]);
    assert_eq!(albums(&engine, "ECAILLES"), ["Écailles of Winter"]);
    assert_eq!(albums(&engine, "e\u{301}cailles"), ["Écailles of Winter"]);
    assert_eq!(tracks(&engine, "winters end"), ["Winter's End"]);
    assert_eq!(tracks(&engine, "winter's end"), ["Winter's End"]);
    assert_eq!(tracks(&engine, "dont sleep"), ["Don't Sleep"]);
    assert_eq!(albums(&engine, "half light"), ["Half-Light"]);
    assert_eq!(albums(&engine, "half-light"), ["Half-Light"]);
    assert_eq!(albums(&engine, "Half–Light!"), ["Half-Light"]);
}

#[test]
fn diacritics_are_stripped_from_latin_only() {
    let engine = engine();
    assert_eq!(albums(&engine, "йод"), ["Ёлка и йод"]);
    // й is a letter of its own: и must not find it.
    assert!(albums(&engine, "иод").is_empty());
    // ё and е are the same letter.
    assert_eq!(albums(&engine, "елка"), ["Ёлка и йод"]);
    assert_eq!(albums(&engine, "ёлка"), ["Ёлка и йод"]);
    assert_eq!(albums(&engine, "ЁЛКА И ЙОД"), ["Ёлка и йод"]);
}

#[test]
fn ampersand_reads_and() {
    let engine = engine();
    for text in ["salt and honey", "salt & honey", "salt&honey", "salt honey", "honey salt"] {
        assert_eq!(albums(&engine, text), ["Salt & Honey"], "{text}");
    }
    let exact = names(&engine, "salt and honey").albums.hits[0].score;
    let partial = names(&engine, "salt honey").albums.hits[0].score;
    assert!(exact > partial);
}

#[test]
fn names_made_of_symbols_are_findable() {
    let engine = engine();
    assert_eq!(albums(&engine, "( )"), ["( )"]);
    assert_eq!(albums(&engine, "()"), ["( )"]);
    assert_eq!(artists(&engine, "!!!"), ["!!!"]);
    assert_eq!(artists(&engine, "!!"), ["!!!"]);
}

// --- Ranking ------------------------------------------------------------------------------

#[test]
fn exact_then_beginning_then_later_word() {
    let engine = engine();
    let found = albums(&engine, "lantern");
    assert_eq!(found, ["Lantern", "Lantern Light Parade", "Lanterns", "Paper Lanterns Over Quiet Water"]);
    // The most popular album does not overtake the exact title; the albums of the artist
    // "Lantern" equal the query in their artist, the long title has it at a word's start.
    let hits = &names(&engine, "lantern").albums.hits;
    assert!(hits.windows(2).all(|pair| pair[0].relevance > pair[1].relevance));
    let tiers: Vec<(Tier, Place)> = hits.iter().map(|hit| (hit.relevance.tier, hit.relevance.place)).collect();
    assert_eq!(
        tiers,
        [
            (Tier::Exact, Place::Name),
            (Tier::Exact, Place::Field),
            (Tier::Exact, Place::Field),
            (Tier::Prefix, Place::Name)
        ]
    );
}

#[test]
fn a_word_beginning_beats_initials_which_beat_the_inside_of_a_word() {
    let engine = engine();
    // "Harbor Lights" has the word, "Headlights" only contains it.
    assert_eq!(tracks(&engine, "light"), ["Harbor Lights", "Headlights"]);
    // "Quiet Water" by both initials; the long title by two initials in its middle.
    assert_eq!(albums(&engine, "qw"), ["Quiet Water", "Paper Lanterns Over Quiet Water"]);

    let library = [
        Item::new(Kind::Album, 0, "Low Winter"),
        Item::new(Kind::Album, 1, "Left of Winter"),
        Item::new(Kind::Album, 2, "Slow"),
        Item::new(Kind::Album, 3, "Lowlands"),
        Item::new(Kind::Album, 4, "Low"),
        Item::new(Kind::Album, 5, "The Low End"),
    ];
    let engine = engine_of(&library);
    let found: Vec<u64> = names(&engine, "low").albums.hits.iter().map(|hit| hit.id).collect();
    // Exact; whole words (the one that begins the name first); the beginning of the name;
    // initials; inside a word.
    assert_eq!(found, [4, 0, 5, 3, 1, 2]);
}

#[test]
fn an_album_of_the_artist_typed_beats_initials_that_spell_it() {
    let library = [
        Item { artist: Some("Fen"), ..Item::new(Kind::Album, 0, "Grey Rooms") },
        Item { artist: Some("Glass Harbor"), ..Item::new(Kind::Album, 1, "Feather Nights") },
        Item { artist: Some("Glass Harbor"), ..Item::new(Kind::Album, 2, "Fen") },
        Item { artist: Some("Glass Harbor"), ..Item::new(Kind::Album, 3, "Fender Days") },
    ];
    let engine = engine_of(&library);
    let found: Vec<u64> = names(&engine, "fen").albums.hits.iter().map(|hit| hit.id).collect();
    // The title itself; the album of the artist that is the query; a title that begins
    // with it; letters that run over two words.
    assert_eq!(found, [2, 0, 3, 1]);
}

#[test]
fn shorter_names_first_among_equal_matches() {
    let engine = engine();
    let found = albums(&engine, "qui");
    assert_eq!(found, ["Quiet", "Quiet Water", "Paper Lanterns Over Quiet Water"]);
}

#[test]
fn popularity_breaks_ties_and_never_beats_a_better_match() {
    let library = [
        Item::new(Kind::Track, 0, "Echo"),
        Item { popularity: 0.2, ..Item::new(Kind::Track, 1, "Echo") },
        Item { popularity: 0.9, ..Item::new(Kind::Track, 2, "Echo") },
        Item { popularity: 1.0, ..Item::new(Kind::Track, 3, "Echoes of Echo") },
        Item { popularity: f32::NAN, ..Item::new(Kind::Track, 4, "Echo") },
        Item { popularity: 7.5, ..Item::new(Kind::Track, 5, "Echo Park") },
    ];
    let engine = engine_of(&library);
    let found: Vec<u64> = names(&engine, "echo").tracks.hits.iter().map(|hit| hit.id).collect();
    // Exact titles by popularity, equal ones in the order they were indexed; then the rest.
    assert_eq!(found, [2, 1, 0, 4, 5, 3]);
}

#[test]
fn scattered_letters_only_when_nothing_matches_properly() {
    let library = [Item::new(Kind::Album, 0, "Winter"), Item::new(Kind::Album, 1, "Wiinter Garden")];
    let engine = engine_of(&library);
    // "wint" begins "Winter"; in "Wiinter" its letters are only in order.
    let found = names(&engine, "wint");
    assert_eq!(found.albums.hits.iter().map(|hit| hit.id).collect::<Vec<_>>(), [0]);
    assert_eq!(found.albums.total, 1);

    // Without a proper match and without a correction, the loose match is all there is.
    let engine = common::engine();
    let found = names(&engine, "lntrn");
    assert!(titles(&found.albums).contains(&"Lantern"), "{:?}", titles(&found.albums));
    assert!(found.albums.hits.iter().all(|hit| hit.correction.is_none()));
    // Letters spread over the whole title are not a match at all.
    assert_eq!(names(&engine, "pansuit").total(), 0);
}

#[test]
fn one_to_three_characters() {
    let engine = engine();
    // One letter: names that begin with it, then names with a word that begins with it,
    // then the same for the letter on that key in the other layout (`q` is `й`).
    assert_eq!(albums(&engine, "q"), ["Quiet", "Quiet Water", "Paper Lanterns Over Quiet Water", "Ёлка и йод"]);
    // Never a letter from the middle of a word.
    assert!(albums(&engine, "u").is_empty());
    assert!(tracks(&engine, "x").is_empty());
    // Two letters: the beginning of a word, or two initials next to each other.
    assert_eq!(albums(&engine, "qu"), ["Quiet", "Quiet Water", "Paper Lanterns Over Quiet Water"]);
    assert!(albums(&engine, "ui").is_empty());
    assert_eq!(artists(&engine, "gh"), ["Glass Harbor"]);
    assert!(albums(&engine, "pq").is_empty(), "initials three words apart");
    // Three letters may sit inside a word, below everything else.
    let found = tracks(&engine, "ant");
    assert_eq!(found, ["Lanterns", "The Lantern Keeper"]);
    let found = albums(&engine, "win");
    assert!(position(&found, "Winterreise") < position(&found, "Écailles of Winter"));
}

#[test]
fn sections_come_in_a_fixed_order_with_totals() {
    let engine = engine();
    let found = names(&engine, "lantern");
    let kinds: Vec<Kind> = found.sections().iter().map(|section| section.0).collect();
    assert_eq!(kinds, [Kind::Album, Kind::Artist, Kind::Track]);
    assert_eq!((found.albums.total, found.artists.total, found.tracks.total), (4, 1, 2));
    assert_eq!(found.total(), 7);

    // The limit cuts the list, not the count.
    let limited = SearchOptions { limit: 1, ..SearchOptions::default() };
    let found = engine.search_names(&Query::parse("lantern"), &limited, &Cancel::new()).unwrap();
    assert_eq!(found.albums.hits.len(), 1);
    assert_eq!(found.albums.total, 4);
    assert_eq!(titles(&found.albums), ["Lantern"]);
    let none = SearchOptions { limit: 0, ..SearchOptions::default() };
    let found = engine.search_names(&Query::parse("lantern"), &none, &Cancel::new()).unwrap();
    assert!(found.albums.hits.is_empty());
    assert_eq!(found.albums.total, 4);
}

/// The kinds of the sections in the order to show them.
fn shown(found: &NameResults) -> Vec<Kind> {
    found.ranked_sections().iter().map(|section| section.0).collect()
}

const FIXED: [Kind; 3] = [Kind::Album, Kind::Artist, Kind::Track];

#[test]
fn an_artist_or_track_named_by_the_whole_query_comes_first() {
    let engine = engine();
    // The artist's whole name: the artist first, then the albums found by that name.
    let found = names(&engine, "the tin foxes");
    assert_eq!(shown(&found), [Kind::Artist, Kind::Album, Kind::Track]);
    assert_eq!(titles(&found.artists), ["The Tin Foxes"]);
    assert_eq!(titles(&found.albums), ["Paper Lanterns Over Quiet Water", "Quiet Water"]);
    // Case and diacritics do not matter, nor does the alphabet.
    assert_eq!(shown(&names(&engine, "MARA VALE")), [Kind::Artist, Kind::Album, Kind::Track]);
    assert_eq!(shown(&names(&engine, "molchat berega")), [Kind::Artist, Kind::Album, Kind::Track]);
    // Typed on the Russian layout.
    assert_eq!(shown(&names(&engine, "еру ешт ащчуы")), [Kind::Artist, Kind::Album, Kind::Track]);
    // A track's whole title; the other sections keep their order.
    let found = names(&engine, "harbor lights");
    assert_eq!(shown(&found), [Kind::Track, Kind::Album, Kind::Artist]);
    assert_eq!(titles(&found.tracks)[0], "Harbor Lights");
    assert_eq!(shown(&names(&engine, "Don't Sleep")), [Kind::Track, Kind::Album, Kind::Artist]);
    // Less than the whole name changes nothing.
    assert_eq!(shown(&names(&engine, "the tin fo")), FIXED);
    assert_eq!(shown(&names(&engine, "tin foxes")), FIXED);
    assert_eq!(shown(&names(&engine, "harbor")), FIXED);
    // Nor does a corrected spelling.
    let corrected = names(&engine, "the tin foxse");
    assert!(corrected.artists.hits[0].correction.is_some());
    assert_eq!(shown(&corrected), FIXED);
    // The fixed order stays what `sections` gives.
    let kinds: Vec<Kind> = names(&engine, "the tin foxes").sections().iter().map(|section| section.0).collect();
    assert_eq!(kinds, FIXED);
}

#[test]
fn of_one_name_the_artist_comes_before_the_album_and_the_album_before_the_track() {
    let engine = engine();
    // "Lantern" by Lantern: the artist holds the album.
    let found = names(&engine, "lantern");
    assert_eq!(shown(&found), [Kind::Artist, Kind::Album, Kind::Track]);
    assert_eq!(titles(&found.albums)[0], "Lantern");
    // The album "Quiet Water" and a track of that title: the album holds the track.
    let found = names(&engine, "quiet water");
    assert_eq!((titles(&found.albums)[0], titles(&found.tracks)[0]), ("Quiet Water", "Quiet Water"));
    assert_eq!(shown(&found), FIXED);
    // On the other layout too.
    assert_eq!(shown(&names(&engine, "дфтеукт")), [Kind::Artist, Kind::Album, Kind::Track]);
}

#[test]
fn a_result_picked_often_puts_its_section_first() {
    let engine = engine();
    let shown_with = |text: &str, boosts: &[(Kind, u64, f32)]| {
        let query = Query::parse(text).with_boosts(boosts.iter().copied());
        shown(&engine.search_names(&query, &options(), &Cancel::new()).expect("not cancelled"))
    };
    // "Quiet Water" picked twice for the artist's name (2/3): the albums come first, with it.
    let twice = [(Kind::Album, 1, 2.0 / 3.0)];
    assert_eq!(shown_with("the tin foxes", &twice), FIXED);
    let query = Query::parse("the tin foxes").with_boosts(twice);
    let found = engine.search_names(&query, &options(), &Cancel::new()).unwrap();
    assert_eq!(titles(&found.albums)[0], "Quiet Water");
    // Picked once (1/2), it does not outweigh the artist's name.
    assert_eq!(shown_with("the tin foxes", &[(Kind::Album, 1, 0.5)]), [Kind::Artist, Kind::Album, Kind::Track]);
    // The artist picked more often still comes first.
    let both = [(Kind::Album, 1, 2.0 / 3.0), (Kind::Artist, 0, 0.75)];
    assert_eq!(shown_with("the tin foxes", &both), [Kind::Artist, Kind::Album, Kind::Track]);
    // While the name is being typed, a pick still leads.
    assert_eq!(shown_with("the tin fo", &[(Kind::Artist, 0, 2.0 / 3.0)]), [Kind::Artist, Kind::Album, Kind::Track]);
    // A pick that is not the best of its section moves nothing: "Lantern" stays above it.
    assert_eq!(shown_with("lantern", &[(Kind::Album, 9, 0.9)]), [Kind::Artist, Kind::Album, Kind::Track]);
}

#[test]
fn results_stay_in_place_while_typing() {
    let engine = engine();
    // Each keystroke may remove results; those that stay keep their order.
    for target in ["quiet water", "winter", "paper lanterns over"] {
        let mut before: Option<Vec<&str>> = None;
        for end in 1..=target.len() {
            let now = albums(&engine, &target[..end]);
            if let Some(before) = &before {
                let kept: Vec<&&str> = before.iter().filter(|title| now.contains(title)).collect();
                let still: Vec<&&str> = now.iter().filter(|title| before.contains(title)).collect();
                assert_eq!(kept, still, "typing {:?}", &target[..end]);
            }
            before = Some(now);
        }
    }
    // The top result changes only for a better match: the exact title while it is one, then
    // the longer title for good.
    let target = "lantern light parade";
    assert_eq!(albums(&engine, "lantern")[0], "Lantern");
    for end in "lantern l".len()..=target.len() {
        assert_eq!(albums(&engine, &target[..end])[0], "Lantern Light Parade", "typing {:?}", &target[..end]);
    }
}

#[test]
fn the_same_query_gives_the_same_results_on_any_number_of_threads() {
    let reference = engine_with(1);
    for threads in [2, 4, 7] {
        let engine = engine_with(threads);
        for text in ["lantern", "q", "the", "quiet water", "djr", "lantenr", "tihiy svet", "year:1997", "a", "е"] {
            assert_eq!(names(&engine, text), names(&reference, text), "{text} on {threads} threads");
            assert_eq!(lines(&engine, text), lines(&reference, text), "{text} on {threads} threads");
        }
    }
}
