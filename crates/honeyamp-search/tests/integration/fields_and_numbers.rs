//! Numbers that match as numbers, and the fields a query matches without a prefix: the
//! year and genres of an album, the artist of a track that is not its album's.

use crate::common;

use common::*;
use honeyamp_search::{Cancel, Item, Kind, MatchedIn, NameHit, Place, Query, Tier, TrackLyrics};

fn ids(hits: &[NameHit]) -> Vec<u64> {
    hits.iter().map(|hit| hit.id).collect()
}

fn numbers_library() -> Vec<Item<'static>> {
    vec![
        Item { year: Some(2016), ..Item::new(Kind::Album, 0, "Misplaced Misanthropy (2016/2026)") },
        Item { year: Some(1999), ..Item::new(Kind::Album, 1, "2020") },
        Item { year: Some(1999), ..Item::new(Kind::Album, 2, "Songs of the 2020s") },
        Item { year: Some(1999), ..Item::new(Kind::Album, 3, "2024") },
        Item { year: Some(1999), ..Item::new(Kind::Album, 4, "Blink-182 Live") },
        Item { year: Some(1999), ..Item::new(Kind::Album, 5, "OK2 Sessions") },
        Item { album: Some("2020"), ..Item::new(Kind::Track, 0, "Misplaced Misanthropy (2016/2026)") },
    ]
}

#[test]
fn numbers_match_the_beginning_of_a_number() {
    let library = numbers_library();
    let engine = engine_of(&library);
    let found = names(&engine, "2020");
    // Never the digits of two other numbers, one after the other.
    assert_eq!(ids(&found.albums.hits), [1, 2]);
    assert!(found.tracks.hits.is_empty(), "a track needs its title");
    // A number being typed is the beginning of a number.
    assert_eq!(ids(&names(&engine, "202").albums.hits), [1, 3, 2, 0]);
    assert_eq!(ids(&names(&engine, "2026").albums.hits), [0]);
    assert_eq!(ids(&names(&engine, "201").albums.hits), [0]);
    // No typo correction for a number: `2021` is not `2020` or `2024` misspelled.
    let none = names(&engine, "2021");
    assert_eq!(none.total(), 0);
    // Words with letters and digits keep the rules of words.
    assert_eq!(ids(&names(&engine, "blink 182").albums.hits), [4]);
    assert_eq!(ids(&names(&engine, "blink182").albums.hits), [4]);
    assert_eq!(ids(&names(&engine, "ok2").albums.hits), [5]);
    // The live filter agrees.
    let all = engine.match_names(&Query::parse("2020"), &Cancel::new()).expect("not cancelled");
    assert_eq!(all.albums, [1, 2]);
}

#[test]
fn a_year_matches_albums_of_that_year_below_names() {
    let engine = engine();
    let found = names(&engine, "1997");
    // Equal matches by field: by popularity, then in the order indexed.
    assert_eq!(titles(&found.albums), ["Paper Lanterns Over Quiet Water", "Lantern"]);
    assert!(found.albums.hits.iter().all(|hit| hit.matched_in == MatchedIn { year: true, ..MatchedIn::default() }));
    assert!(found.albums.hits.iter().all(|hit| hit.name_ranges.is_empty()));
    // A lone year brings no tracks: they come with their albums.
    assert!(found.tracks.hits.is_empty());
    // Three digits are the decade they begin; a decade can be written out.
    let nineties = |text: &str| {
        let mut found = titles(&names(&engine, text).albums);
        found.sort_unstable();
        found
    };
    assert_eq!(nineties("199").len(), 8, "{:?}", nineties("199"));
    assert_eq!(nineties("1990s"), nineties("199"));
    // Two digits match no year.
    assert!(names(&engine, "19").albums.hits.is_empty());
    // With other words: every word must match somewhere.
    assert_eq!(albums(&engine, "lantern 1998"), ["Lanterns"]);
    let mixed = names(&engine, "lanterns 1998").albums.hits;
    assert_eq!(mixed[0].matched_in, MatchedIn { name: true, year: true, ..MatchedIn::default() });
    assert_eq!(albums(&engine, "foxes 1994"), ["Quiet Water"]);
    // A track whose title another word matches.
    let harbor = names(&engine, "harbor 1997");
    assert_eq!(titles(&harbor.tracks), ["Harbor Lights"]);
    assert!(harbor.tracks.hits[0].matched_in.year && harbor.tracks.hits[0].matched_in.name);
    assert!(titles(&names(&engine, "harbor 1998").tracks).is_empty());
}

#[test]
fn a_genre_matches_albums_of_that_genre() {
    let engine = engine();
    let found = names(&engine, "shoegaze");
    assert_eq!(titles(&found.albums), ["Paper Lanterns Over Quiet Water", "Quiet Water"]);
    assert!(found.albums.hits.iter().all(|hit| hit.matched_in.genre && !hit.matched_in.name));
    // A word inside a genre, from four letters; the beginning of a word from three.
    let mut rock = titles(&names(&engine, "rock").albums);
    rock.sort_unstable();
    assert_eq!(rock, ["Half-Light", "Lantern", "Lantern Light Parade", "Lanterns", "Écailles of Winter"]);
    assert_eq!(albums(&engine, "pop"), ["Paper Lanterns Over Quiet Water", "Salt & Honey"]);
    assert!(albums(&engine, "op").is_empty());
    // Several words in one genre, or in two.
    assert_eq!(albums(&engine, "dream pop"), ["Paper Lanterns Over Quiet Water", "Salt & Honey"]);
    assert_eq!(albums(&engine, "shoegaze 1994"), ["Quiet Water"]);
    // Cyrillic genres, as typed.
    assert_eq!(albums(&engine, "шугейз"), ["Ёлка и йод"]);
    // A track needs its title: genres alone bring none.
    assert!(names(&engine, "krautrock").tracks.hits.is_empty());
}

#[test]
fn precision_comes_before_the_field() {
    let library = [
        Item { genres: &["Lantern Folk"], year: Some(1990), ..Item::new(Kind::Album, 0, "Rivers") },
        Item { year: Some(1990), ..Item::new(Kind::Album, 1, "Inner Lanterns") },
        Item { year: Some(2001), ..Item::new(Kind::Album, 2, "Lanternfish") },
        Item { artist: Some("Lantern"), ..Item::new(Kind::Album, 3, "Quiet") },
    ];
    let engine = engine_of(&library);
    let found = names(&engine, "lantern");
    // The whole artist, a whole word of a genre, then beginnings of words in titles.
    assert_eq!(ids(&found.albums.hits), [3, 0, 2, 1]);
    let tiers: Vec<Tier> = found.albums.hits.iter().map(|hit| hit.relevance.tier).collect();
    assert_eq!(tiers, [Tier::Exact, Tier::Word, Tier::Prefix, Tier::Prefix]);
    assert!(found.albums.hits[0].matched_in.artist && found.albums.hits[0].relevance.place == Place::Field);
    assert!(found.albums.hits[1].matched_in.genre);
    // Within a tier, the name first: a title made of the number, then the year.
    let library = [
        Item { year: Some(1990), ..Item::new(Kind::Album, 0, "Rivers") },
        Item { year: Some(2001), ..Item::new(Kind::Album, 1, "1990") },
    ];
    let engine = engine_of(&library);
    let found = names(&engine, "1990");
    assert_eq!(ids(&found.albums.hits), [1, 0]);
    assert!(found.albums.hits.iter().all(|hit| hit.relevance.tier == Tier::Exact));
}

#[test]
fn rock_ranks_the_same_way_in_every_field() {
    let library = [
        Item { genres: &["Krautrock"], ..Item::new(Kind::Album, 0, "Motorik") },
        Item { genres: &["Indie Rock"], ..Item::new(Kind::Album, 1, "Bright Days") },
        Item { popularity: 1.0, ..Item::new(Kind::Album, 2, "Rock Bottom") },
        Item { genres: &["Rock"], ..Item::new(Kind::Album, 3, "Quiet Nights") },
        Item { genres: &["Rock"], ..Item::new(Kind::Album, 4, "Rock") },
        Item { genres: &["Rocksteady"], ..Item::new(Kind::Album, 5, "Islands") },
        Item { artist: Some("Rock"), ..Item::new(Kind::Album, 6, "Stones") },
    ];
    let engine = engine_of(&library);
    let found = names(&engine, "rock").albums.hits;
    // Exact (the title, then the artist "Rock" and the genre "Rock", by the score of the
    // match), whole words (the popular title first only by popularity, a name and a genre
    // in one tier), a prefix, inside a word.
    let order: Vec<(u64, Tier)> = found.iter().map(|hit| (hit.id, hit.relevance.tier)).collect();
    assert_eq!(
        order,
        [
            (4, Tier::Exact),
            (6, Tier::Exact),
            (3, Tier::Exact),
            (2, Tier::Word),
            (1, Tier::Word),
            (5, Tier::Prefix),
            (0, Tier::Inside),
        ]
    );
    // Several words: the whole genre equals the query.
    let library = [
        Item { genres: &["Dream Pop"], ..Item::new(Kind::Album, 0, "Blue") },
        Item { genres: &["Pop"], ..Item::new(Kind::Album, 1, "Dream Sequence") },
        Item { genres: &["Dream Pop Revival"], ..Item::new(Kind::Album, 2, "Green") },
    ];
    let engine = engine_of(&library);
    let found = names(&engine, "pop dream").albums.hits;
    let order: Vec<(u64, Tier, Place)> = found.iter().map(|h| (h.id, h.relevance.tier, h.relevance.place)).collect();
    assert_eq!(order, [(0, Tier::Exact, Place::Field), (2, Tier::Word, Place::Field), (1, Tier::Word, Place::Spread)]);
}

#[test]
fn picks_reorder_within_a_tier_and_never_across() {
    let library = [
        Item { popularity: 0.5, ..Item::new(Kind::Album, 0, "Lantern") },
        Item { popularity: 0.9, ..Item::new(Kind::Album, 1, "Lantern Light") },
        Item::new(Kind::Album, 2, "Lantern Song"),
        Item::new(Kind::Album, 3, "Lanterns"),
    ];
    let engine = engine_of(&library);
    let search = |query: Query| {
        let found = engine.search_names(&query, &options(), &Cancel::new()).expect("not cancelled");
        ids(&found.albums.hits)
    };
    assert_eq!(search(Query::parse("lantern")), [0, 1, 2, 3], "popularity within the whole words");
    // A pick lifts "Lantern Song" over the more popular "Lantern Light", in its tier only.
    let picked = Query::parse("lantern").with_boosts([(Kind::Album, 2, 0.2), (Kind::Album, 3, 1.0)]);
    assert_eq!(search(picked.clone()), [0, 2, 1, 3]);
    let found = engine.search_names(&picked, &options(), &Cancel::new()).expect("not cancelled");
    assert_eq!(found.albums.hits[1].relevance.boost, 200);
    // The live filter orders the same way.
    let all = engine.match_names(&picked, &Cancel::new()).expect("not cancelled");
    assert!(all.relevance(Kind::Album, 2) > all.relevance(Kind::Album, 1));
    assert!(all.relevance(Kind::Album, 3) < all.relevance(Kind::Album, 1), "a prefix stays below whole words");
}

#[test]
fn a_guest_artist_finds_the_track() {
    let genres: &[&str] = &[];
    let library = [
        Item { artist: Some("Mará Vale"), ..Item::new(Kind::Album, 0, "Half-Light") },
        Item { artist: Some("Mará Vale"), album: Some("Half-Light"), ..Item::new(Kind::Track, 0, "Morning") },
        Item {
            artist: Some("Mará Vale feat. Glass Harbor"),
            album: Some("Half-Light"),
            artist_differs: true,
            genres,
            ..Item::new(Kind::Track, 1, "Evening")
        },
    ];
    let engine = engine_of(&library);
    let found = names(&engine, "glass harbor");
    assert_eq!(ids(&found.tracks.hits), [1]);
    assert_eq!(found.tracks.hits[0].matched_in, MatchedIn { artist: true, ..MatchedIn::default() });
    assert_eq!(marked("Mará Vale feat. Glass Harbor", &found.tracks.hits[0].artist_ranges), ["Glass", "Harbor"]);
    assert_eq!(ids(&names(&engine, "glass").tracks.hits), [1], "a lone word too");
    // The tracks of the album's own artist come with the album, not one by one.
    assert_eq!(ids(&names(&engine, "vale").tracks.hits), [1]);
    assert_eq!(ids(&names(&engine, "vale").albums.hits), [0]);
    let all = engine.match_names(&Query::parse("glass"), &Cancel::new()).expect("not cancelled");
    assert_eq!(all.tracks, [1]);
    assert_eq!(all.matched_in(Kind::Track, 1).map(|matched| matched.artist), Some(true));
    assert_eq!(all.matched_in(Kind::Track, 0), None);
}

#[test]
fn album_title_cannot_hide_a_guest_or_track_prefix() {
    let track = |id, title, artist| Item {
        artist: Some(artist),
        artist_differs: true,
        album: Some("Moon"),
        ..Item::new(Kind::Track, id, title)
    };
    let engine =
        engine_of(&[track(0, "Moonlight", "Amber"), track(1, "Daylight", "Moonrise"), track(2, "Sunrise", "Amber")]);
    let hits = names(&engine, "moon").tracks.hits;
    assert_eq!(ids(&hits), [0, 1]);
    assert_eq!(hits[0].matched_in, MatchedIn { name: true, ..MatchedIn::default() });
    assert_eq!(hits[1].matched_in, MatchedIn { artist: true, ..MatchedIn::default() });
    assert!(hits.iter().all(|hit| hit.relevance.tier == Tier::Prefix));
    assert_eq!(ids(&names(&engine, "moon sunrise").tracks.hits), [2]);
}

#[test]
fn all_matches_say_where_they_matched() {
    let engine = engine();
    let all = engine.match_names(&Query::parse("lantern"), &Cancel::new()).expect("not cancelled");
    assert_eq!(all.albums.len(), all.albums_in.len());
    assert_eq!(all.artists.len(), all.artists_in.len());
    assert_eq!(all.tracks.len(), all.tracks_in.len());
    let lantern = ALBUMS.iter().position(|album| album.0 == "Lantern").expect("an album") as u64;
    assert_eq!(all.matched_in(Kind::Album, lantern), Some(MatchedIn { name: true, ..MatchedIn::default() }));
    let years = engine.match_names(&Query::parse("1997"), &Cancel::new()).expect("not cancelled");
    assert!(years.albums_in.iter().all(|matched| matched.year && !matched.name));
    // Filters alone select: they say so.
    let filtered = engine.match_names(&Query::parse("year:1997"), &Cancel::new()).expect("not cancelled");
    assert!(!filtered.albums.is_empty());
    assert!(filtered.albums_in.iter().chain(&filtered.tracks_in).all(|matched| matched.filters));
}

#[test]
fn queries_say_which_years_and_genres_they_match() {
    let query = Query::parse("shoegaze 1997");
    assert!(query.matches_year(1997) && !query.matches_year(1998));
    assert!(query.matches_genre("Shoegaze") && !query.matches_genre("Dream Pop"));
    assert!(Query::parse("199").matches_year(1999));
    assert!(Query::parse("2020s").matches_year(2024));
    assert!(!Query::parse("year:1997").matches_year(1997), "a filter is no free text");
    // The other keyboard layout is a guess at the text, not at a genre.
    assert!(!Query::parse("ьуефд").matches_genre("Metal"));
}

#[test]
fn lyric_matches_give_the_first_matching_line() {
    let engine = engine();
    let all = engine.match_lyric_tracks(&Query::parse("paper"), &Cancel::new()).expect("not cancelled");
    assert_eq!(all.tracks, [0, 4]);
    // Track 0 sings it at 1 s and again at 9 s; track 4 has it inside "newspaper" at 3 s.
    assert_eq!(all.first_line_ms, [1_000, 3_000]);
    // The first in the order of the lines, by every reading of the query.
    let lines = [(1_000, "no match"), (2_000, "early lantern"), (5_000, "a lantern again")];
    let engine = common::engine_with_lyrics(2, &[TrackLyrics { track: 7, lines: &lines[..], popularity: 0.0 }]);
    let all = engine.match_lyric_tracks(&Query::parse("lantern"), &Cancel::new()).expect("not cancelled");
    assert_eq!((all.tracks, all.first_line_ms), (vec![7], vec![2_000]));
}
