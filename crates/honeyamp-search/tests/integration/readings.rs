//! Other readings of a query: wrong keyboard layout, typos, transliteration.

use crate::common;

use common::*;
use honeyamp_search::{Cancel, Interpretation, Item, Kind, Query, SearchOptions};

// --- Keyboard layout ----------------------------------------------------------------------

#[test]
fn latin_typed_on_the_russian_layout() {
    let engine = engine();
    // "quiet water"
    let found = names(&engine, "йгшуе цфеук");
    assert_eq!(titles(&found.albums)[0], "Quiet Water");
    assert_eq!(found.albums.hits[0].interpretation, Interpretation::OtherLayout);
    // "lantern", "tin foxes"
    assert_eq!(artists(&engine, "дфтеукт"), ["Lantern"]);
    assert_eq!(artists(&engine, "ешт ащчуы"), ["The Tin Foxes"]);
}

#[test]
fn russian_typed_on_the_us_layout() {
    let engine = engine();
    // "тихий свет"; `[` is `х`.
    assert_eq!(artists(&engine, "nb[bq cdtn"), ["Тихий Свет"]);
    // "белый"; `,` is `б`, which folding alone would have thrown away.
    assert_eq!(tracks(&engine, ",tksq"), ["Белый шум"]);
    // "привет"
    let found = names(&engine, "ghbdtn");
    assert_eq!(titles(&found.tracks), ["Привет"]);
    assert_eq!(found.tracks.hits[0].interpretation, Interpretation::OtherLayout);
}

#[test]
fn both_russian_layouts_of_macos_and_the_one_of_windows_and_linux() {
    let engine = engine();
    // "ёлка": `ё` is the backtick key on one layout and the backslash key on the other.
    assert_eq!(albums(&engine, "`krf"), ["Ёлка и йод"]);
    assert_eq!(albums(&engine, "\\krf"), ["Ёлка и йод"]);
    // "salt & honey" on a Russian layout: Shift+7 types `?` on one and `.` on the other.
    assert_eq!(albums(&engine, "ыфде ? рщтун"), ["Salt & Honey"]);
    assert_eq!(albums(&engine, "ыфде . рщтун"), ["Salt & Honey"]);
    // "winter's end": the apostrophe key is `э`.
    assert_eq!(tracks(&engine, "цштеукэы утв"), ["Winter's End"]);
}

#[test]
fn what_was_typed_wins_over_its_other_layout_reading() {
    let engine = engine();
    // "djr" is the artist's initials as typed and "вок", the beginning of "Вокзал", on the
    // other layout.
    let found = names(&engine, "djr");
    assert_eq!(titles(&found.artists), ["DJ Rust"]);
    let list = titles(&found.albums);
    assert_eq!(list, ["DJ Rust Live", "Night Shift", "Вокзал"]);
    assert_eq!(found.albums.hits[0].interpretation, Interpretation::AsTyped);
    assert_eq!(found.albums.hits[2].interpretation, Interpretation::OtherLayout);
    // Typed in Russian it is the other way round, and the weakest guess is not shown.
    let found = names(&engine, "вок");
    assert_eq!(titles(&found.albums), ["Вокзал", "DJ Rust Live"]);
}

fn ids(hits: &[honeyamp_search::NameHit]) -> Vec<u64> {
    hits.iter().map(|hit| hit.id).collect()
}

#[test]
fn what_was_typed_wins_even_with_the_lower_score() {
    let engine = engine_of(&[
        Item::new(Kind::Album, 0, "Вок"),
        Item { artist: Some("DJ Rust and the Night Lanterns"), ..Item::new(Kind::Album, 1, "Night Shift") },
    ]);
    // The exact title through the other layout scores higher than initials through the
    // artist as typed, and still comes second.
    let hits = names(&engine, "djr").albums.hits;
    assert_eq!(ids(&hits), [1, 0]);
    assert!(hits[1].score > hits[0].score);
}
#[test]
fn a_layout_guess_must_begin_a_word() {
    let library = [Item::new(Kind::Album, 0, "Привокзальная"), Item::new(Kind::Album, 1, "Вокзал")];
    let engine = engine_of(&library);
    // "вок" as typed may sit inside a word; "djr" read as "вок" may not.
    assert_eq!(names(&engine, "вок").albums.hits.iter().map(|hit| hit.id).collect::<Vec<_>>(), [1, 0]);
    assert_eq!(names(&engine, "djr").albums.hits.iter().map(|hit| hit.id).collect::<Vec<_>>(), [1]);
}

// --- Typos --------------------------------------------------------------------------------

#[test]
fn swapped_missing_and_doubled_letters() {
    let engine = engine();
    for typo in ["lantenr", "lanern", "lanttern", "lsntern"] {
        let found = names(&engine, typo);
        assert_eq!(titles(&found.artists), ["Lantern"], "{typo}");
        assert_eq!(found.artists.hits[0].correction.as_deref(), Some("lantern"), "{typo}");
        assert_eq!(titles(&found.albums)[0], "Lantern", "{typo}");
    }
    assert_eq!(tracks(&engine, "consetllation"), ["Constellation"]);
    assert_eq!(tracks(&engine, "constelation"), ["Constellation"]);
    assert_eq!(tracks(&engine, "constellaton"), ["Constellation"]);
    // Two typos in a long word.
    assert_eq!(tracks(&engine, "consetlation"), ["Constellation"]);
    // In Cyrillic, in one word of several, and through the wrong layout.
    assert_eq!(artists(&engine, "тихий свте"), ["Тихий Свет"]);
    assert_eq!(albums(&engine, "quiet watre")[0], "Quiet Water");
    assert_eq!(artists(&engine, "дфтеукт"), ["Lantern"]);
    assert_eq!(artists(&engine, "дфтеутк"), ["Lantern"], "a typo typed on the wrong layout");
}

#[test]
fn a_typo_is_found_while_the_word_is_still_being_typed() {
    let engine = engine();
    // On the way to "constellation" with the typo "consetl…".
    for typed in ["conset", "consetl", "consetll", "consetlla", "consetllat", "consetllati", "consetllatio"] {
        assert_eq!(tracks(&engine, typed), ["Constellation"], "{typed}");
    }
}

#[test]
fn no_correction_when_the_query_matches_as_typed() {
    let engine = engine();
    for text in ["lanter", "lantern", "winter", "quiet", "light", "paper lan"] {
        let found = names(&engine, text);
        assert!(found.total() > 0, "{text}");
        for (_, section) in found.sections() {
            assert!(section.hits.iter().all(|hit| hit.correction.is_none()), "{text}");
        }
    }
    // "winter" is a word of the library: its neighbour "winder" would not be offered, and
    // neither is anything for "lanterns" although "lantern" is one edit away.
    assert_eq!(artists(&engine, "lanterns"), Vec::<&str>::new());
    assert_eq!(albums(&engine, "lanterns"), ["Lanterns", "Paper Lanterns Over Quiet Water"]);
}

#[test]
fn corrections_do_not_flood_the_results() {
    let engine = engine();
    // Nothing is close to these.
    for text in ["zzqxjk", "qwrtp", "xxxxxxxx", "lzzzern"] {
        assert_eq!(names(&engine, text).total(), 0, "{text}");
    }
    // Short words are not corrected: one edit changes too much of them.
    assert_eq!(names(&engine, "qit").total(), 0);
    // A corrected query only brings what has the corrected word.
    let found = names(&engine, "lantenr");
    for (_, section) in found.sections() {
        for (title, hit) in titles(section).iter().zip(&section.hits) {
            let artist = match hit.kind {
                Kind::Album => ARTISTS[ALBUMS[hit.id as usize].1],
                _ => "",
            };
            assert!(title.contains("Lantern") || artist == "Lantern", "{title}");
        }
    }
    assert_eq!(found.total(), 7);
}

#[test]
fn typo_tolerance_can_be_switched_off() {
    let engine = engine();
    let strict = SearchOptions { typo_tolerance: false, ..SearchOptions::default() };
    let found = engine.search_names(&Query::parse("lantenr"), &strict, &Cancel::new()).unwrap();
    assert_eq!(found.artists.total, 0);
    for (_, section) in found.sections() {
        assert!(section.hits.iter().all(|hit| hit.correction.is_none()));
    }
    // Swapped letters are not even in order, so nothing but a correction finds them.
    let found = engine.search_names(&Query::parse("consetllation"), &strict, &Cancel::new()).unwrap();
    assert_eq!(found.total(), 0);
}

// --- Transliteration ----------------------------------------------------------------------

#[test]
fn cyrillic_names_are_found_by_their_latin_spelling() {
    let engine = engine();
    let found = names(&engine, "molchat berega");
    assert_eq!(titles(&found.artists), ["Молчат Берега"]);
    assert_eq!(found.artists.hits[0].interpretation, Interpretation::Transliterated);
    assert_eq!(titles(&found.albums), ["Ёлка и йод"], "the artist's album");
    assert_eq!(albums(&engine, "vokzal"), ["Вокзал"]);
    assert_eq!(tracks(&engine, "privet"), ["Привет"]);
    assert_eq!(albums(&engine, "dolgaya zima"), ["Долгая зима"]);
    // Beginnings of words and initials work as in any other name.
    assert_eq!(artists(&engine, "mol ber"), ["Молчат Берега"]);
    assert_eq!(artists(&engine, "tikh sv"), ["Тихий Свет"]);
}

#[test]
fn romanization_variants_find_the_same_name() {
    let engine = engine();
    for spelling in
        ["tihiy svet", "tikhiy svet", "tikhii svet", "tihij svet", "tikhij svet", "tihii svet", "tikhy svet"]
    {
        assert_eq!(artists(&engine, spelling), ["Тихий Свет"], "{spelling}");
    }
    for spelling in ["dolgaya zima", "dolgaja zima", "dolgaia zima"] {
        assert_eq!(albums(&engine, spelling), ["Долгая зима"], "{spelling}");
    }
    for spelling in ["belyy shum", "beliy shum", "belyi shum", "bely shum", "belyj shum"] {
        assert_eq!(tracks(&engine, spelling), ["Белый шум"], "{spelling}");
    }
    for spelling in ["yolka i yod", "elka i yod", "elka i jod", "elka i iod"] {
        let expected: &[&str] = if spelling.starts_with("yo") { &[] } else { &["Ёлка и йод"] };
        // `ё` is indexed as `е`, so the spelling with `yo` is the one that is not found.
        assert_eq!(albums(&engine, spelling), expected, "{spelling}");
    }
}

#[test]
fn a_latin_name_spelled_like_a_cyrillic_one_comes_first() {
    let library = [
        Item::new(Kind::Artist, 0, "Вокзал"),
        Item::new(Kind::Artist, 1, "Vokzal"),
        Item::new(Kind::Artist, 2, "Vokzal Station"),
    ];
    let engine = engine_of(&library);
    let found = names(&engine, "vokzal");
    assert_eq!(found.artists.hits.iter().map(|hit| hit.id).collect::<Vec<_>>(), [1, 0, 2]);
    assert_eq!(found.artists.hits[1].interpretation, Interpretation::Transliterated);
}

#[test]
fn a_partial_transliteration_does_not_outrank_what_was_typed() {
    let engine = engine_of(&[
        Item::new(Kind::Artist, 0, "Pie"),
        Item { artist: Some("Pie"), ..Item::new(Kind::Album, 0, "Morning Tide") },
        // "pie" has the key "pe", the beginning of this title.
        Item { artist: Some("Тихий Свет"), ..Item::new(Kind::Album, 1, "Первый снег") },
        Item::new(Kind::Artist, 1, "Молчаливый Сад"),
        Item { artist: Some("Молчаливый Сад"), ..Item::new(Kind::Album, 2, "Тёплый дом") },
        // "мол" reads "mol", the initials of this title.
        Item { artist: Some("Glass Harbor"), ..Item::new(Kind::Album, 3, "One More Lake") },
    ]);
    let found = names(&engine, "pie");
    assert_eq!(ids(&found.albums.hits), [0, 1]);
    assert_eq!(found.albums.hits[1].interpretation, Interpretation::Transliterated);
    let found = names(&engine, "мол");
    assert_eq!(ids(&found.albums.hits), [2, 3]);
    assert_eq!(found.albums.hits[1].interpretation, Interpretation::Transliterated);
}

#[test]
fn a_real_word_is_corrected_when_the_query_matches_nothing() {
    let engine = engine_of(&[
        Item::new(Kind::Artist, 0, "Noize Parade"),
        Item { artist: Some("Glass Harbor"), ..Item::new(Kind::Album, 0, "White Noise") },
    ]);
    // "noise" is a word of the library, but no name has it next to "parade".
    let found = names(&engine, "noise parade");
    assert_eq!(ids(&found.artists.hits), [0]);
    assert_eq!(found.artists.hits[0].correction.as_deref(), Some("noize parade"));
    assert!(found.albums.hits.is_empty());
    // As long as the query matches as typed, nothing is corrected.
    let found = names(&engine, "noise");
    assert_eq!(ids(&found.albums.hits), [0]);
    assert!(found.artists.hits.is_empty());
}

#[test]
fn latin_names_are_found_by_a_cyrillic_spelling() {
    let engine = engine();
    let found = names(&engine, "лантерн");
    assert_eq!(titles(&found.artists), ["Lantern"]);
    assert_eq!(found.artists.hits[0].interpretation, Interpretation::Transliterated);
    assert_eq!(artists(&engine, "глас харбор"), ["Glass Harbor"], "one letter off, corrected");
    assert_eq!(tracks(&engine, "хелло"), ["Hello"]);
}

#[test]
fn latin_text_of_a_cyrillic_item_is_not_read_through_the_lossy_key() {
    let library = [
        Item { artist: Some("Oxxxide"), ..Item::new(Kind::Album, 0, "Город") },
        Item { artist: Some("Walls"), ..Item::new(Kind::Album, 1, "Вал") },
    ];
    let engine = engine_of(&library);
    // Latin and Cyrillic words of one item in one query.
    assert_eq!(names(&engine, "oxxxide gorod").albums.hits.len(), 1);
    assert_eq!(names(&engine, "walls val").albums.hits.len(), 1);
    // "ok" is not "ox", and "wall" is not "вал".
    assert_eq!(names(&engine, "ok").total(), 0);
    let found = names(&engine, "wall");
    assert_eq!(found.albums.hits.len(), 1);
    assert_eq!(found.albums.hits[0].id, 1);
    assert!(found.albums.hits[0].name_ranges.is_empty(), "matched through the artist, not the title");
}

/// Track titles made of common words, as many as a large library has.
fn generated_titles(count: usize) -> Vec<String> {
    let words = [
        "water", "walk", "wave", "wander", "tre", "trees", "tremor", "trail", "night", "rain", "red", "lake", "stone",
        "glass", "era", "ember", "river", "light", "dawn", "song", "of", "the", "a", "in",
    ];
    let mut state = 0x5eed_u64;
    let mut next = move || {
        state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (state >> 33) as usize
    };
    (0..count).map(|_| (0..1 + next() % 5).map(|_| words[next() % words.len()]).collect::<Vec<_>>().join(" ")).collect()
}

#[test]
fn a_typo_is_corrected_although_its_letters_line_up_by_accident() {
    let titles = generated_titles(20_000);
    let library: Vec<Item<'_>> =
        titles.iter().enumerate().map(|(id, title)| Item::new(Kind::Track, id as u64, title)).collect();
    let engine = engine_of(&library);
    let query = Query::parse("watre");
    // As typed, "watre" spells chains such as `wa` + `tre` over "walk trees"…
    let strict = SearchOptions { typo_tolerance: false, ..SearchOptions::default() };
    let typed = engine.search_names(&query, &strict, &Cancel::new()).unwrap();
    assert!(typed.tracks.total > 100, "the library is large enough to line the letters up");
    // …but what was meant is "water".
    let found = engine.search_names(&query, &SearchOptions::default(), &Cancel::new()).unwrap();
    for hit in &found.tracks.hits[..10] {
        let title = &titles[hit.id as usize];
        assert!(title.split(' ').any(|word| word == "water"), "{title}");
        assert_eq!(hit.correction.as_deref(), Some("water"));
        assert_eq!(&title[hit.name_ranges[0].clone()], "water");
    }
    // A word typed right is left alone, and so are clean initials.
    assert!(names(&engine, "water").tracks.hits.iter().all(|hit| hit.correction.is_none()));
    let initials = names(&engine, "wtr");
    assert!(initials.tracks.total > 0 && initials.tracks.hits.iter().all(|hit| hit.correction.is_none()));
}

#[test]
fn yo_and_jo_after_a_consonant_spell_yo() {
    let engine = engine_of(&[
        Item::new(Kind::Artist, 0, "Фёдор Чистяков"),
        Item::new(Kind::Artist, 1, "Пётр Мамонов"),
        Item::new(Kind::Artist, 2, "Алёна Швец"),
        Item::new(Kind::Artist, 3, "Йоко"),
    ]);
    for (text, id) in [("fyodor", 0), ("fjodor", 0), ("fedor", 0), ("pyotr", 1), ("pyo", 1), ("alyona", 2), ("yoko", 3)]
    {
        let found = names(&engine, text);
        assert_eq!(ids(&found.artists.hits), [id], "{text}");
        assert_eq!(found.artists.hits[0].correction, None, "{text}");
        assert_eq!(found.artists.hits[0].interpretation, Interpretation::Transliterated, "{text}");
    }
    let found = names(&engine, "fyodor chistyakov");
    assert_eq!(marked("Фёдор Чистяков", &found.artists.hits[0].name_ranges), ["Фёдор", "Чистяков"]);
}

#[test]
fn letter_groups_match_while_they_are_typed() {
    let engine = engine_of(&[Item::new(Kind::Artist, 0, "Щедрин"), Item::new(Kind::Artist, 1, "Чайковский")]);
    for text in ["sh", "shc", "shch", "shched", "sch", "sc"] {
        assert_eq!(ids(&names(&engine, text).artists.hits), [0], "{text}");
    }
    for text in ["ch", "tc", "tch", "chai"] {
        assert_eq!(ids(&names(&engine, text).artists.hits), [1], "{text}");
    }
}

#[test]
fn an_exact_name_through_transliteration_beats_a_longer_name_as_typed() {
    let engine = engine_of(&[
        Item::new(Kind::Artist, 0, "Kino Kid"),
        Item::new(Kind::Artist, 1, "Кино"),
        Item::new(Kind::Artist, 2, "Nirvana"),
        Item::new(Kind::Artist, 3, "Нирвана"),
    ]);
    assert_eq!(ids(&names(&engine, "kino").artists.hits), [1, 0]);
    // Exact both ways: what was typed stays first.
    assert_eq!(ids(&names(&engine, "nirvana").artists.hits), [2, 3]);
    assert_eq!(ids(&names(&engine, "нирвана").artists.hits), [3, 2]);
}

#[test]
fn a_transliteration_that_begins_the_name_ranks_with_what_was_typed() {
    let engine = engine_of(&[
        Item::new(Kind::Artist, 0, "Thousand Foot Krutch"),
        Item::new(Kind::Artist, 1, "Кровосток"),
        Item::new(Kind::Artist, 2, "Kraftwerk"),
    ]);
    // The beginning of a name, typed or transliterated, before the beginning of a later word.
    assert_eq!(ids(&names(&engine, "kr").artists.hits), [2, 1, 0]);
    assert_eq!(ids(&names(&engine, "kro").artists.hits), [1]);
}

#[test]
fn a_lone_plus_reads_like_the_plus_of_a_name() {
    let engine = engine_of(&[Item::new(Kind::Album, 0, "Salt and Honey"), Item::new(Kind::Album, 1, " + ")]);
    assert_eq!(ids(&names(&engine, "+").albums.hits), [1, 0]);
}
