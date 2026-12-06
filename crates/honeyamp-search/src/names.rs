//! The name index: albums, artists and tracks, matched word by word.
//!
//! Every query word must match the item: in its name, or in one of its contexts (an
//! album's artist; a track's artist and album). How well it matches is decided by
//! [`matching`](crate::matching); this module adds up the words, applies the filters and
//! ranks the items.

use std::collections::HashMap;
use std::ops::Range;

use rayon::prelude::*;

use crate::engine::{Cancel, SearchOptions};
use crate::error::{Cancelled, Error};
use crate::fold::{Mapped, fold, fold_to};
use crate::hays::Hays;
use crate::matching::{AtomHit, CHAIN_MIN, Form, PREFIX, Scratch, WORD, match_atom, match_piece, with_scratch};
use crate::query::{FilterText, Filters, Interpretation, MAX_WORDS, Query, Variant};
use crate::text::{Hay, MAX_REGION_CHARS, is_cyrillic};
use crate::translit::{KeyMapped, key_to};
use crate::typo;
use crate::vocab::{Vocabulary, VocabularyPart};

/// What an indexed item is. The order is the order of the result sections.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Kind {
    /// An album.
    Album,
    /// An artist.
    Artist,
    /// A track.
    Track,
}

impl Kind {
    /// All kinds, in the order of the result sections.
    pub const ALL: [Kind; 3] = [Kind::Album, Kind::Artist, Kind::Track];

    fn index(self) -> usize {
        self as usize
    }
}

/// One item to index.
///
/// `G` is the type of a genre string: `&str` by default, or anything else that reads as a
/// string (`String`, `Box<str>`, `Arc<str>`), so that `genres` can borrow the caller's own
/// list.
#[derive(Clone, Copy, Debug)]
pub struct Item<'a, G = &'a str> {
    /// The caller's identifier, returned in results, for example an index into the
    /// caller's own list of albums, artists or tracks. It only has to be unique within its
    /// kind and within one snapshot; identifiers may change from one snapshot to the next,
    /// which is what [`NameResults::generation`] tells apart. The index keeps every item
    /// it is given: two items with one identifier (two copies of an album) are two
    /// results. A track's identifier is also how its lyrics are filtered, see
    /// [`LyricSource::track`](crate::LyricSource::track).
    pub id: u64,
    /// Album, artist or track.
    pub kind: Kind,
    /// The name that is searched and ranked first: album title, artist name, track title.
    pub name: &'a str,
    /// For an album and a track: its artist. For an artist: optionally another spelling of
    /// the name (a sort name, a romanization).
    pub artist: Option<&'a str>,
    /// For a track: its album.
    pub album: Option<&'a str>,
    /// Release year, for the `year:` filter.
    pub year: Option<u16>,
    /// Genres, for the `genre:` filter.
    pub genres: &'a [G],
    /// How much the listener cares about this item, from 0 to 1 (for example a normalized
    /// play count). It breaks ties and lifts an item slightly within its class of match;
    /// it never beats a better match. Values outside the range are clamped.
    pub popularity: f32,
}

impl<'a> Item<'a> {
    /// An item with only a name; set the other fields with struct update syntax.
    ///
    /// ```
    /// use honeyamp_search::{Item, Kind};
    ///
    /// let album = Item { artist: Some("The Tin Foxes"), year: Some(1997), ..Item::new(Kind::Album, 1, "Quiet Water") };
    /// assert_eq!(album.name, "Quiet Water");
    /// ```
    pub fn new(kind: Kind, id: u64, name: &'a str) -> Item<'a> {
        Item { id, kind, name, artist: None, album: None, year: None, genres: &[], popularity: 0.0 }
    }
}

/// One result of the name search.
#[derive(Clone, Debug, PartialEq)]
pub struct NameHit {
    /// The identifier the item was indexed with.
    pub id: u64,
    /// Album, artist or track.
    pub kind: Kind,
    /// Match quality; higher is better. Comparable between sections of one search, not
    /// between searches.
    pub score: u32,
    /// How the query had to be read to match this item.
    pub interpretation: Interpretation,
    /// When a word of the query matched only after a typo was corrected: the free text of
    /// the query as it was corrected for this item, folded, each corrected word replaced by
    /// the whole word of the item it matched (`watre` for "Water Lilies" gives `water`).
    /// Words read from another layout appear as read. `None` for an uncorrected match.
    pub correction: Option<String>,
    /// Matched parts of the item's name, as byte ranges of the string that was indexed,
    /// in ascending order and never overlapping.
    pub name_ranges: Vec<Range<usize>>,
    /// Matched parts of the item's `artist` string.
    pub artist_ranges: Vec<Range<usize>>,
    /// Matched parts of the item's `album` string.
    pub album_ranges: Vec<Range<usize>>,
}

/// The results of one kind.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SectionResults {
    /// How many items matched, including those beyond the requested limit.
    pub total: usize,
    /// The best matches, best first.
    pub hits: Vec<NameHit>,
}

/// The results of a name search, one section per kind.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NameResults {
    /// The generation of the snapshot searched, see [`SearchEngine::set_snapshot`]:
    /// results of an older generation than the engine's are stale.
    ///
    /// [`SearchEngine::set_snapshot`]: crate::SearchEngine::set_snapshot
    pub generation: u64,
    /// Matching albums.
    pub albums: SectionResults,
    /// Matching artists.
    pub artists: SectionResults,
    /// Matching tracks.
    pub tracks: SectionResults,
}

impl NameResults {
    /// The sections in display order: albums, artists, tracks.
    pub fn sections(&self) -> [(Kind, &SectionResults); 3] {
        [(Kind::Album, &self.albums), (Kind::Artist, &self.artists), (Kind::Track, &self.tracks)]
    }

    /// How many items matched in all sections together.
    pub fn total(&self) -> usize {
        self.albums.total + self.artists.total + self.tracks.total
    }
}

/// Every item that matches a query, without ranking or highlights: what a filter over a
/// whole list needs. See [`SearchEngine::match_names`](crate::SearchEngine::match_names).
///
/// The items are the ones a [`NameResults`] would count, all of them: the same readings,
/// corrections, filters and cut-off below the best match apply.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NameMatches {
    /// The generation of the snapshot searched.
    pub generation: u64,
    /// The identifiers of the matching albums, ascending, each once.
    pub albums: Vec<u64>,
    /// The identifiers of the matching artists, ascending, each once.
    pub artists: Vec<u64>,
    /// The identifiers of the matching tracks, ascending, each once.
    pub tracks: Vec<u64>,
    /// When the best match needed a corrected spelling: the free text of the query as
    /// corrected for it, as in [`NameHit::correction`].
    pub correction: Option<String>,
}

impl NameMatches {
    /// Whether nothing matched.
    pub fn is_empty(&self) -> bool {
        self.albums.is_empty() && self.artists.is_empty() && self.tracks.is_empty()
    }
}

/// Items folded per parallel unit when building.
const BUILD_CHUNK: usize = 1024;
/// Items scanned per parallel unit when searching.
const SCAN_CHUNK: usize = 2048;
/// A record without a transliteration key.
const NO_KEY: u32 = u32::MAX;

/// Added in proportion to the share of the name that the query covers, which puts shorter
/// names first among equal matches.
const COVERAGE: u32 = 100;
/// Added when the query covers the whole name.
const EXACT: u32 = 60;
/// Added when the words of the query appear in the name in the order typed.
const IN_ORDER: u32 = 20;
/// Weight of a word matched in a context rather than in the name, as a fraction. A whole
/// word of the artist stays below the beginning of a word in the name, and above a chain
/// of initials that happens to spell the query (albums of the artist "Low" above "Love
/// Will Tear Us Apart" for `low`).
const CONTEXT: (u32, u32) = (3, 4);
/// The most that popularity adds to a score.
const POPULARITY: u32 = 40;
/// Weight of a word matched only after correcting one typo, in thousandths; each further
/// edit costs [`NEXT_EDIT`] more.
const CORRECTED: u32 = 550;
const NEXT_EDIT: u32 = 100;
/// Results scoring below this share of the section's best result are dropped, as a
/// fraction: loose matches do not trail behind good ones.
const CUT_OFF: (u32, u32) = (1, 3);
/// Width of a score bucket of the histogram that counts results above the cut-off.
const BUCKET: u32 = 8;
const BUCKETS: usize = 256;

/// No word of the query was matched as scattered letters.
const STRUCTURAL: u8 = 1;
const WAS_CORRECTED: u8 = 2;
/// Every word of the query was matched at the beginning of a word.
const STRONG: u8 = 4;
/// Every word of the query was matched as a whole word.
const WHOLE_WORDS: u8 = 8;
/// Every word of the query was matched cleanly, see [`AtomHit::clean`]: what a person
/// typed on purpose rather than letters that happen to line up.
const SOLID: u8 = 16;
/// Every word of the query was matched in one piece at the beginning of a word.
const PIECES: u8 = 32;
/// A word of the query was matched at the very beginning of the name or a context.
const AT_START: u8 = 64;
/// What a query without text gives every item it selects.
const SELECTED: u8 = STRUCTURAL | STRONG | WHOLE_WORDS | SOLID | PIECES;

/// Ranking tiers, compared before the score. A query that matches as typed, at word
/// beginnings, outranks every match of its other-layout reading: both readings of a short
/// query often match something, and what was typed is the better guess. The same holds for
/// a transliteration that matches only the beginnings of later words: the key is lossy, and
/// a short Latin query finds the beginning of some Cyrillic word by accident (`pie` reads
/// `пе`). One that matches whole words, or begins the name itself (`kr` for "Кровосток"),
/// is as good as typed.
const TIER_AS_TYPED: u64 = 2;
/// Matches inside words, of the other-layout reading and of partial transliterations,
/// ordered by score.
const TIER_OTHER: u64 = 1;
/// Scattered letters; shown only when nothing matched by structure anywhere.
const TIER_LOOSE: u64 = 0;
const TIER_SHIFT: u32 = 60;

/// The items of one kind.
#[derive(Default)]
struct Section {
    main: Hays,
    /// Transliteration keys of the items that contain Cyrillic.
    key: Hays,
    /// For each item its record in `key`, or [`NO_KEY`].
    key_of: Vec<u32>,
    ids: Vec<u64>,
    /// Popularity in thousandths.
    popularity: Vec<u16>,
    /// Release year, 0 when unknown.
    year: Vec<u16>,
    /// Where each item's genres end in `genre_ids`; they start where the previous end.
    genre_end: Vec<u32>,
    genre_ids: Vec<u16>,
    /// The original strings, back to back, for mapping matches to highlight ranges.
    original: String,
    /// Starts of name, artist and album in `original`, and the end.
    original_at: Vec<[u32; 4]>,
    /// While building: the folded genres that this part's `genre_ids` refer to.
    genres: Vec<String>,
    /// While building: the words of the names and of their keys, one entry per worker.
    words: Vec<VocabularyPart>,
    key_words: Vec<VocabularyPart>,
}

fn has_cyrillic(folded: &str) -> bool {
    !folded.is_ascii() && folded.chars().any(is_cyrillic)
}

/// Folds `text` and cuts it to the longest length the index keeps.
fn fold_region(text: &str, out: &mut String) {
    out.clear();
    fold_to(text, out);
    if let Some((cut, _)) = out.char_indices().nth(MAX_REGION_CHARS) {
        out.truncate(cut);
        if out.ends_with(' ') {
            out.pop();
        }
    }
}

fn build_part<G: AsRef<str> + Sync>(items: &[Item<'_, G>], picks: &[u32]) -> Section {
    let mut part = Section::default();
    let mut words = VocabularyPart::default();
    let mut key_words = VocabularyPart::default();
    let mut folded = [String::new(), String::new(), String::new()];
    let mut keys = [String::new(), String::new(), String::new()];
    // Tracks of one album repeat their contexts: fold each run once.
    let mut last: [Option<Option<&str>>; 2] = [None, None];
    let mut genre_ids: HashMap<&str, u16> = HashMap::new();
    for &pick in picks {
        let item = &items[pick as usize];
        fold_region(item.name, &mut folded[0]);
        for (slot, context) in [item.artist, item.album].into_iter().enumerate() {
            if last[slot] != Some(context) {
                folded[slot + 1].clear();
                if let Some(text) = context {
                    fold_region(text, &mut folded[slot + 1]);
                }
                last[slot] = Some(context);
            }
        }
        part.main.push([&folded[0], &folded[1], &folded[2]]);
        words.add(&folded[0]);
        if folded.iter().any(|region| has_cyrillic(region)) {
            // Only text with Cyrillic is replaced by its key: the key is lossy, and Latin
            // text read through it would match what it should not.
            for (key, region) in keys.iter_mut().zip(&folded) {
                key.clear();
                if has_cyrillic(region) {
                    key_to(region.chars(), key);
                } else {
                    key.push_str(region);
                }
            }
            part.key_of.push(part.key.len() as u32);
            part.key.push([&keys[0], &keys[1], &keys[2]]);
            key_words.add(&keys[0]);
        } else {
            part.key_of.push(NO_KEY);
        }
        part.ids.push(item.id);
        // A NaN becomes 0.
        part.popularity.push((item.popularity.clamp(0.0, 1.0) * 1000.0) as u16);
        part.year.push(item.year.unwrap_or(0));
        for genre in item.genres {
            let genre = genre.as_ref();
            let id = match genre_ids.get(genre) {
                Some(id) => *id,
                None => {
                    let id = part.genres.len().min(u16::MAX as usize) as u16;
                    part.genres.push(crate::fold::fold(genre));
                    genre_ids.insert(genre, id);
                    id
                }
            };
            part.genre_ids.push(id);
        }
        part.genre_end.push(part.genre_ids.len() as u32);
        let start = part.original.len() as u32;
        part.original.push_str(item.name);
        let artist = part.original.len() as u32;
        part.original.push_str(item.artist.unwrap_or(""));
        let album = part.original.len() as u32;
        part.original.push_str(item.album.unwrap_or(""));
        part.original_at.push([start, artist, album, part.original.len() as u32]);
    }
    part.words.push(words);
    part.key_words.push(key_words);
    part
}

/// The distinct folded genres of the whole index.
#[derive(Default)]
struct GenreTable {
    names: Vec<String>,
    ids: HashMap<String, u16>,
}

impl GenreTable {
    fn intern(&mut self, folded: &str) -> Result<u16, Error> {
        if let Some(id) = self.ids.get(folded) {
            return Ok(*id);
        }
        let id = u16::try_from(self.names.len()).map_err(|_| Error::TooLarge { what: "distinct genres" })?;
        self.names.push(folded.to_string());
        self.ids.insert(folded.to_string(), id);
        Ok(id)
    }
}

impl Section {
    fn len(&self) -> usize {
        self.ids.len()
    }

    /// Appends a part built by [`build_part`].
    fn append(&mut self, part: Section, genres: &mut GenreTable) -> Result<(), Error> {
        let fits_u32 = |a: usize, b: usize| a.checked_add(b).is_some_and(|sum| sum < u32::MAX as usize);
        if !self.main.fits(&part.main) || !self.key.fits(&part.key) {
            return Err(Error::TooLarge { what: "names" });
        }
        if !fits_u32(self.original.len(), part.original.len())
            || !fits_u32(self.genre_ids.len(), part.genre_ids.len())
            || part.genres.len() > u16::MAX as usize
        {
            return Err(Error::TooLarge { what: "names" });
        }
        let remap = part.genres.iter().map(|genre| genres.intern(genre)).collect::<Result<Vec<u16>, Error>>()?;
        let key_base = self.key.len() as u32;
        let genre_base = self.genre_ids.len() as u32;
        let original_base = self.original.len() as u32;
        self.key_of.extend(part.key_of.iter().map(|key| if *key == NO_KEY { NO_KEY } else { key + key_base }));
        self.main.append(part.main);
        self.key.append(part.key);
        self.ids.extend_from_slice(&part.ids);
        self.popularity.extend_from_slice(&part.popularity);
        self.year.extend_from_slice(&part.year);
        self.genre_end.extend(part.genre_end.iter().map(|end| end + genre_base));
        self.genre_ids.extend(part.genre_ids.iter().map(|id| remap[*id as usize]));
        self.original.push_str(&part.original);
        self.original_at.extend(part.original_at.iter().map(|at| at.map(|offset| offset + original_base)));
        self.words.extend(part.words);
        self.key_words.extend(part.key_words);
        Ok(())
    }

    fn genres_of(&self, item: usize) -> &[u16] {
        let start = if item == 0 { 0 } else { self.genre_end[item - 1] as usize };
        &self.genre_ids[start..self.genre_end[item] as usize]
    }

    /// The string region `region` of `item` was indexed from.
    fn original(&self, item: usize, region: usize) -> &str {
        let at = self.original_at[item];
        &self.original[at[region] as usize..at[region + 1] as usize]
    }

    fn heap_bytes(&self) -> usize {
        self.main.heap_bytes()
            + self.key.heap_bytes()
            + self.key_of.capacity() * 4
            + self.ids.capacity() * 8
            + (self.popularity.capacity() + self.year.capacity() + self.genre_ids.capacity()) * 2
            + self.genre_end.capacity() * 4
            + self.original.capacity()
            + self.original_at.capacity() * 16
    }
}

/// Matched positions collected while explaining a hit.
#[derive(Default)]
struct Capture {
    /// Positions matched in each region, in characters of the folded (or key) text.
    regions: [Vec<u32>; 3],
    attempt: Vec<u32>,
    chosen: Vec<u32>,
    /// Where each corrected word of the query matched.
    corrected: Vec<CorrectedWord>,
}

/// A word of the query that matched only after a correction, and where.
#[derive(Clone, Copy)]
struct CorrectedWord {
    /// Position of the word in the query.
    position: u8,
    region: usize,
    /// First and last matched position in the region's folded (or key) text.
    first: u32,
    last: u32,
}

/// Working memory for explaining hits, reused from one hit to the next.
#[derive(Default)]
struct ExplainWork {
    capture: Capture,
    mapped: Mapped,
    keys: KeyMapped,
}

/// How one item scored for one reading of the query.
#[derive(Clone, Copy)]
struct Scored {
    score: u32,
    flags: u8,
    /// Length of the name, the tie-breaker; 0 when the name itself was not matched.
    name_len: u16,
}

/// Where one word of the query matched best.
#[derive(Clone, Copy)]
struct Placed {
    /// Points after the weights for context and corrections.
    points: u32,
    region: usize,
    hit: AtomHit,
    /// Length of the spelling that matched.
    len: usize,
    edits: u8,
}

/// The signature of [`match_atom`].
type Matcher = fn(Hay<'_>, u64, &Form, bool, &[(u16, u16)], &mut Scratch, Option<&mut Vec<u32>>) -> Option<AtomHit>;

/// How `form` is matched. A corrected spelling is a guess already, and the beginning of a
/// word of the library: it matches there, in one piece, and nowhere else. That keeps
/// chains and scattered letters of guesses out, and the scan with corrections cheap.
fn matcher(form: &Form) -> Matcher {
    match form.edits {
        0 => match_atom,
        _ => |hay, initials, form, _, taken, scratch, out| match_piece(hay, initials, form, taken, scratch, out),
    }
}

/// Scores record `rec` of `hays` for one reading of the query. Every word must match; a
/// word found in a context counts [`CONTEXT`] of what it would in the name, and a track
/// must be matched in its title by at least one word, or every track of an artist would
/// follow the artist's name.
fn score_variant(
    kind: Kind,
    hays: &Hays,
    rec: usize,
    variant: &Variant,
    scratch: &mut Scratch,
    mut capture: Option<&mut Capture>,
) -> Option<Scored> {
    if variant.need & !hays.any[rec] != 0 {
        return None;
    }
    let masks = hays.masks[rec];
    let count = variant.atoms.len() as u32;
    // A lone word must match a track in its title, so its contexts need no look.
    let contexts = kind != Kind::Track || count > 1;
    // A word matches within one region: every word needs a region that has all its letters.
    // This is what rejects most items, before anything is compared.
    let fits = |form: &Form, region: usize| form.mask & !masks[region] == 0;
    let somewhere = |form: &Form| fits(form, 0) || (contexts && form.len() >= 2 && (fits(form, 1) || fits(form, 2)));
    if !variant.atoms.iter().all(|atom| atom.forms.iter().any(somewhere)) {
        return None;
    }
    let inits = hays.inits[rec];
    let name = hays.region(rec, 0);
    let (mut sum, mut in_name) = (0u32, 0u32);
    // Characters of the query matched in each region.
    let mut covered = [0u32; 3];
    let mut flags = STRUCTURAL | STRONG | WHOLE_WORDS | SOLID | PIECES;
    // Another reading of the query and a corrected spelling are guesses already: no
    // scattered letters on top of them.
    let scatter = variant.interpretation == Interpretation::AsTyped;
    // Where each word of the query starts in the name, by its position in the query.
    let mut starts = [None::<u16>; MAX_WORDS];
    // The stretches of each region that words of the query have matched so far.
    let mut taken = [[(0u16, 0u16); MAX_WORDS]; 3];
    let mut taken_count = [0usize; 3];
    for atom in &variant.atoms {
        let mut best: Option<Placed> = None;
        for form in &atom.forms {
            let weight = match form.edits {
                0 => 1000,
                edits => CORRECTED.saturating_sub(NEXT_EDIT * (edits as u32 - 1)),
            };
            let mut consider = |region: usize, points: u32, hit: AtomHit, capture: &mut Option<&mut Capture>| {
                let points = points * weight / 1000;
                if best.is_none_or(|placed| points > placed.points) {
                    best = Some(Placed { points, region, hit, len: form.len(), edits: form.edits });
                    if let Some(capture) = capture {
                        capture.chosen.clear();
                        capture.chosen.extend_from_slice(&capture.attempt);
                    }
                }
            };
            let mut in_name_points = 0;
            if fits(form, 0) {
                let out = capture.as_deref_mut().map(|capture| {
                    capture.attempt.clear();
                    &mut capture.attempt
                });
                if let Some(hit) =
                    matcher(form)(name, inits[0], form, scatter, &taken[0][..taken_count[0]], scratch, out)
                {
                    in_name_points = hit.points;
                    consider(0, hit.points as u32, hit, &mut capture);
                }
            }
            // A context can only win over a weak match in the name.
            if contexts && in_name_points < CHAIN_MIN && form.len() >= 2 {
                for region in 1..3 {
                    if !fits(form, region) {
                        continue;
                    }
                    let out = capture.as_deref_mut().map(|capture| {
                        capture.attempt.clear();
                        &mut capture.attempt
                    });
                    let taken = &taken[region][..taken_count[region]];
                    if let Some(hit) =
                        matcher(form)(hays.region(rec, region), inits[region], form, false, taken, scratch, out)
                    {
                        consider(region, hit.points as u32 * CONTEXT.0 / CONTEXT.1, hit, &mut capture);
                    }
                }
            }
        }
        let Placed { points, region, hit, len, edits } = best?;
        sum += points;
        if hit.piece > 0 && taken_count[region] < MAX_WORDS {
            taken[region][taken_count[region]] = (hit.start, hit.start + hit.piece);
            taken_count[region] += 1;
        }
        if hit.scattered {
            flags &= !STRUCTURAL;
        }
        // Chains and better begin at a word; what scores less sits inside one.
        if hit.points < CHAIN_MIN {
            flags &= !STRONG;
        }
        if !hit.whole_word() {
            flags &= !WHOLE_WORDS;
        }
        if !hit.clean {
            flags &= !SOLID;
        }
        if hit.piece == 0 || hit.points < WORD {
            flags &= !PIECES;
        } else if hit.start == 0 && hit.points >= PREFIX {
            flags |= AT_START;
        }
        if edits > 0 {
            flags |= WAS_CORRECTED;
            if let Some(capture) = capture.as_deref_mut()
                && let (Some(&first), Some(&last)) = (capture.chosen.iter().min(), capture.chosen.iter().max())
            {
                capture.corrected.push(CorrectedWord { position: atom.position, region, first, last });
            }
        }
        covered[region] += len as u32;
        if region == 0 {
            in_name += 1;
            if let Some(slot) = starts.get_mut(atom.position as usize) {
                *slot = Some(hit.start);
            }
        }
        if let Some(capture) = capture.as_deref_mut() {
            let Capture { regions, chosen, .. } = capture;
            regions[region].extend_from_slice(chosen);
        }
    }
    if kind == Kind::Track && in_name == 0 {
        return None;
    }
    let mut score = sum / count;
    let mut name_len = 0;
    let mut exact = false;
    let share = |region: usize| {
        let letters = (hays.region(rec, region).letters() as u32).max(1);
        COVERAGE * covered[region].min(letters) / letters
    };
    if in_name > 0 {
        score += share(0);
        if in_name == count {
            if covered[0] as usize == name.letters() {
                score += EXACT;
                exact = true;
            }
            if count >= 2 && starts.iter().flatten().is_sorted_by(|a, b| a < b) {
                score += IN_ORDER;
            }
        }
        name_len = name.len().min(u16::MAX as usize) as u16;
    } else {
        // Matched through its contexts alone: the more of a context the query covers, the
        // better, as for a name (the albums of "Low" before those of "Lower Dens").
        let best = (1..3).filter(|&region| covered[region] > 0).map(share).max().unwrap_or(0);
        score += best * CONTEXT.0 / CONTEXT.1;
    }
    // A transliteration that spells out the whole name, uncorrected, is no guess: it ranks
    // with exact matches as typed, just below one (`kino` finds "Кино" above "Kino Kid").
    let score = if exact && variant.interpretation == Interpretation::Transliterated && flags & WAS_CORRECTED == 0 {
        score.saturating_sub(1)
    } else {
        score * variant.weight / 1000
    };
    Some(Scored { score, flags, name_len })
}

/// A result candidate. `rank` packs tier, score, popularity and name length so that the
/// better candidate compares greater; the item index breaks the remaining ties, which makes
/// the order independent of how the work was split between threads.
#[derive(Clone, Copy)]
struct Hit {
    rank: u64,
    item: u32,
    variant: u8,
    flags: u8,
}

impl Hit {
    fn new(tier: u64, score: u32, popularity: u32, name_len: u16, item: usize, variant: usize, flags: u8) -> Hit {
        let rank = tier << TIER_SHIFT
            | (score.min(MAX_SCORE) as u64) << 32
            | (popularity.min(u16::MAX as u32) as u64) << 16
            | (u16::MAX - name_len) as u64;
        Hit { rank, item: item as u32, variant: variant.min(u8::MAX as usize) as u8, flags }
    }

    fn score(&self) -> u32 {
        rank_score(self.rank)
    }

    fn bucket(&self) -> usize {
        ((self.score() / BUCKET) as usize).min(BUCKETS - 1)
    }
}

/// Scores are kept below this so that the tier fits above them.
const MAX_SCORE: u32 = (1 << (TIER_SHIFT - 32)) - 1;

/// The score packed in a rank, see [`Hit::new`].
fn rank_score(rank: u64) -> u32 {
    (rank >> 32) as u32 & MAX_SCORE
}

fn better_first(a: &Hit, b: &Hit) -> std::cmp::Ordering {
    b.rank.cmp(&a.rank).then(a.item.cmp(&b.item))
}

/// Candidates of one section collected by one worker.
struct SectionAcc {
    hits: Vec<Hit>,
    /// How many candidates matched by structure fell into each score bucket.
    histogram: [u32; BUCKETS],
    /// The same for candidates matched as scattered letters.
    loose: [u32; BUCKETS],
    structural: u32,
    /// Candidates matched cleanly, see [`SOLID`].
    solid: u32,
    /// The best rank among candidates matched by structure and among the scattered ones.
    /// Kept apart from `hits`, which a limit of zero empties.
    top: u64,
    top_loose: u64,
}

impl SectionAcc {
    fn new() -> SectionAcc {
        SectionAcc {
            hits: Vec::new(),
            histogram: [0; BUCKETS],
            loose: [0; BUCKETS],
            structural: 0,
            solid: 0,
            top: 0,
            top_loose: 0,
        }
    }

    fn keep_best(&mut self, limit: usize) {
        if self.hits.len() > limit {
            if limit > 0 {
                self.hits.select_nth_unstable_by(limit - 1, better_first);
            }
            self.hits.truncate(limit);
        }
    }

    fn add(&mut self, hit: Hit, limit: usize) {
        if hit.flags & STRUCTURAL != 0 {
            self.histogram[hit.bucket()] += 1;
            self.structural += 1;
            self.solid += u32::from(hit.flags & SOLID != 0);
            self.top = self.top.max(hit.rank);
        } else {
            self.loose[hit.bucket()] += 1;
            self.top_loose = self.top_loose.max(hit.rank);
        }
        if self.hits.capacity() == 0 {
            // One allocation instead of a series of growing ones; a huge limit grows as needed.
            self.hits.reserve(limit.saturating_mul(2).saturating_add(64).min(4096));
        }
        self.hits.push(hit);
        if self.hits.len() >= limit.saturating_mul(2).saturating_add(64) {
            self.keep_best(limit);
        }
    }

    fn merge(&mut self, other: SectionAcc, limit: usize) {
        for (mine, theirs) in self.histogram.iter_mut().zip(&other.histogram) {
            *mine += theirs;
        }
        for (mine, theirs) in self.loose.iter_mut().zip(&other.loose) {
            *mine += theirs;
        }
        self.structural += other.structural;
        self.solid += other.solid;
        self.top = self.top.max(other.top);
        self.top_loose = self.top_loose.max(other.top_loose);
        self.hits.extend(other.hits);
        self.keep_best(limit);
    }

    /// The first score bucket above the cut-off, which is relative to the score of the
    /// best-ranked hit; `loose` says whether scattered matches count.
    fn first_bucket(&self, cut_off: bool, loose: bool) -> usize {
        let top = if loose { self.top.max(self.top_loose) } else { self.top };
        let best = rank_score(top);
        let first_bucket = if cut_off { (best * CUT_OFF.0 / CUT_OFF.1 / BUCKET) as usize } else { 0 };
        first_bucket.min(BUCKETS - 1)
    }

    /// The hits above the cut-off, in no particular order.
    fn kept(mut self, cut_off: bool, loose: bool) -> Vec<Hit> {
        let first_bucket = self.first_bucket(cut_off, loose);
        self.hits.retain(|hit| (loose || hit.flags & STRUCTURAL != 0) && hit.bucket() >= first_bucket);
        self.hits
    }

    /// The total above the cut-off and the best hits, best first.
    fn finish(self, limit: usize, cut_off: bool, loose: bool) -> (usize, Vec<Hit>) {
        let first_bucket = self.first_bucket(cut_off, loose);
        let count =
            |histogram: &[u32; BUCKETS]| histogram[first_bucket..].iter().map(|count| *count as usize).sum::<usize>();
        let total = count(&self.histogram) + if loose { count(&self.loose) } else { 0 };
        let mut hits = self.kept(cut_off, loose);
        hits.sort_unstable_by(better_first);
        hits.truncate(limit);
        (total, hits)
    }
}

type Acc = [SectionAcc; 3];

fn new_acc() -> Acc {
    [SectionAcc::new(), SectionAcc::new(), SectionAcc::new()]
}

/// What one scan looks for.
struct Pass<'q> {
    main: &'q [Variant],
    key: &'q [Variant],
    filters: &'q Filters,
    /// For each `genre:` filter, which genres of the index satisfy it.
    genre_ok: &'q [Vec<bool>],
    limit: usize,
    /// The scan with corrected spellings: what matches cleanly goes before what does not,
    /// so that a corrected word outranks letters that happen to line up as typed.
    correcting: bool,
}

impl Pass<'_> {
    fn has_text(&self) -> bool {
        !self.main.is_empty() || !self.key.is_empty()
    }

    /// The reading at position `at`, counting `main` first and then `key`.
    fn variant(&self, at: usize) -> Option<&Variant> {
        self.main.get(at).or_else(|| self.key.get(at.checked_sub(self.main.len())?))
    }

    /// Whether `new` is a better reading of an item than `old`.
    fn prefers(&self, new: &Scored, old: &Scored) -> bool {
        let solid = |scored: &Scored| self.correcting && scored.flags & SOLID != 0;
        (solid(new), new.score) > (solid(old), old.score)
    }
}

/// Whether every word of a folded `genre:` value begins a word of the folded `genre`, or,
/// for a word of four letters and more, appears in it anywhere.
fn genre_matches(genre: &str, wanted: &str) -> bool {
    wanted.split(' ').filter(|word| !word.is_empty()).all(|word| {
        genre.split(' ').any(|part| part.starts_with(word)) || (word.chars().count() >= 4 && genre.contains(word))
    })
}

/// How well the words of an `artist:` or `album:` filter match region `region` of record
/// `rec`: every word must begin a word of the region, each at its own place. `None` when
/// they do not.
fn filter_score(hays: &Hays, rec: usize, region: usize, forms: &[Form], scratch: &mut Scratch) -> Option<u32> {
    if forms.is_empty() {
        return None;
    }
    let hay = hays.region(rec, region);
    let initials = hays.inits[rec][region];
    let mut taken = [(0u16, 0u16); MAX_WORDS];
    let mut taken_count = 0;
    let (mut points, mut covered) = (0u32, 0u32);
    for form in forms {
        let hit = match_piece(hay, initials, form, &taken[..taken_count], scratch, None)?;
        if taken_count < MAX_WORDS {
            taken[taken_count] = (hit.start, hit.start + hit.piece);
            taken_count += 1;
        }
        points += hit.points as u32;
        covered += form.len() as u32;
    }
    let letters = hay.letters() as u32;
    let mut score = points / forms.len() as u32 + COVERAGE * covered.min(letters) / letters.max(1);
    if covered >= letters {
        score += EXACT;
    }
    Some(score)
}

/// A searchable snapshot of the names of a library. Build one with
/// [`SearchEngine::build_names`](crate::SearchEngine::build_names).
#[derive(Default)]
pub struct NameIndex {
    sections: [Section; 3],
    /// Folded names of all genres; items refer to them by position.
    genres: Vec<String>,
    /// The words of all names, for correcting typos.
    vocabulary: Vocabulary,
    /// The words of the transliteration keys.
    key_vocabulary: Vocabulary,
}

impl std::fmt::Debug for NameIndex {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NameIndex")
            .field("albums", &self.len(Kind::Album))
            .field("artists", &self.len(Kind::Artist))
            .field("tracks", &self.len(Kind::Track))
            .finish_non_exhaustive()
    }
}

impl NameIndex {
    /// Folds every item, in parallel on the current thread pool.
    pub(crate) fn build<G: AsRef<str> + Sync>(items: &[Item<'_, G>]) -> Result<NameIndex, Error> {
        if items.len() >= u32::MAX as usize {
            return Err(Error::TooLarge { what: "items" });
        }
        let mut picks: [Vec<u32>; 3] = Default::default();
        for (at, item) in items.iter().enumerate() {
            picks[item.kind.index()].push(at as u32);
        }
        let parts: Vec<Vec<Section>> = picks
            .par_iter()
            .map(|picks| picks.par_chunks(BUILD_CHUNK).map(|chunk| build_part(items, chunk)).collect())
            .collect();
        let mut genres = GenreTable::default();
        let mut index = NameIndex::default();
        for (section, parts) in index.sections.iter_mut().zip(parts) {
            for part in parts {
                section.append(part, &mut genres)?;
            }
        }
        index.genres = genres.names;
        let mut words = Vec::new();
        let mut key_words = Vec::new();
        for section in &mut index.sections {
            words.append(&mut section.words);
            key_words.append(&mut section.key_words);
        }
        let (vocabulary, key_vocabulary) = rayon::join(|| Vocabulary::merge(&words), || Vocabulary::merge(&key_words));
        index.vocabulary = vocabulary;
        index.key_vocabulary = key_vocabulary;
        Ok(index)
    }

    /// Number of indexed items of `kind`.
    pub fn len(&self, kind: Kind) -> usize {
        self.sections[kind.index()].len()
    }

    /// True when nothing is indexed.
    pub fn is_empty(&self) -> bool {
        self.sections.iter().all(|section| section.len() == 0)
    }

    /// Heap memory held by the index, in bytes.
    pub fn heap_bytes(&self) -> usize {
        self.sections.iter().map(Section::heap_bytes).sum::<usize>()
            + self.genres.iter().map(|genre| genre.capacity() + size_of::<String>()).sum::<usize>()
            + self.vocabulary.heap_bytes()
            + self.key_vocabulary.heap_bytes()
    }

    /// Number of distinct words in the indexed names, the vocabulary typos are corrected
    /// against.
    pub fn word_count(&self) -> usize {
        self.vocabulary.len()
    }

    fn genre_ok(&self, filters: &Filters) -> Vec<Vec<bool>> {
        filters
            .genres
            .iter()
            .map(|wanted| self.genres.iter().map(|genre| genre_matches(genre, wanted)).collect())
            .collect()
    }

    /// Whether `item` satisfies every filter, and how well its `artist:` and `album:`
    /// filters match: the score that orders the results of a query without text.
    fn passes(&self, kind: Kind, item: usize, pass: &Pass<'_>, scratch: &mut Scratch) -> Option<u32> {
        let section = &self.sections[kind.index()];
        let filters = pass.filters;
        let year = section.year[item];
        if filters.years.iter().any(|(from, to)| year == 0 || year < *from || year > *to) {
            return None;
        }
        if !pass.genre_ok.is_empty() {
            let genres = section.genres_of(item);
            if pass.genre_ok.iter().any(|ok| !genres.iter().any(|genre| ok[*genre as usize])) {
                return None;
            }
        }
        let key = section.key_of[item];
        let matches = |regions: &[usize], text: &FilterText, scratch: &mut Scratch| {
            let mut best = None;
            for &region in regions {
                best = best.max(filter_score(&section.main, item, region, &text.main, scratch));
                if key != NO_KEY {
                    best = best.max(filter_score(&section.key, key as usize, region, &text.key, scratch));
                }
            }
            best
        };
        let mut score = 0;
        // An artist's other spelling is its second region.
        let artist_regions: &[usize] = if kind == Kind::Artist { &[0, 1] } else { &[1] };
        for text in &filters.artist {
            score += matches(artist_regions, text, scratch)?;
        }
        let album_regions: &[usize] = match kind {
            Kind::Album => &[0],
            Kind::Track => &[2],
            Kind::Artist if filters.album.is_empty() => &[],
            Kind::Artist => return None,
        };
        for text in &filters.album {
            score += matches(album_regions, text, scratch)?;
        }
        Some(score)
    }

    /// Scans items `range` of one section.
    fn scan_range(
        &self,
        kind: Kind,
        range: Range<usize>,
        pass: &Pass<'_>,
        acc: &mut SectionAcc,
        scratch: &mut Scratch,
    ) {
        let section = &self.sections[kind.index()];
        let filtered = !pass.filters.is_empty();
        for item in range {
            let mut best: Option<(Scored, usize)> = None;
            if pass.has_text() {
                let letters = section.main.any[item];
                for (at, variant) in pass.main.iter().enumerate() {
                    // Nearly every item ends here: it lacks a letter of the query.
                    if variant.need & !letters != 0 {
                        continue;
                    }
                    if let Some(scored) = score_variant(kind, &section.main, item, variant, scratch, None)
                        // A guess at the layout has to match at word beginnings: inside
                        // words and as scattered letters it matches by accident.
                        && (variant.interpretation != Interpretation::OtherLayout || scored.flags & STRONG != 0)
                        && best.is_none_or(|b| pass.prefers(&scored, &b.0))
                    {
                        best = Some((scored, at));
                    }
                }
                let key = section.key_of[item];
                if key != NO_KEY {
                    for (at, variant) in pass.key.iter().enumerate() {
                        if let Some(scored) = score_variant(kind, &section.key, key as usize, variant, scratch, None)
                            && best.is_none_or(|b| pass.prefers(&scored, &b.0))
                        {
                            best = Some((scored, pass.main.len() + at));
                        }
                    }
                }
                if best.is_none() {
                    continue;
                }
            }
            let filter_score = match filtered {
                true => match self.passes(kind, item, pass, scratch) {
                    Some(score) => score,
                    None => continue,
                },
                false => 0,
            };
            // Filters alone select items; how well they match orders them, then popularity.
            let (scored, variant) = best.unwrap_or((Scored { score: filter_score, flags: SELECTED, name_len: 0 }, 0));
            let flags = scored.flags;
            let guess = match pass.variant(variant) {
                Some(reading) if reading.interpretation == Interpretation::OtherLayout => true,
                Some(reading) if reading.interpretation == Interpretation::Transliterated => {
                    let begins_the_name = flags & PIECES != 0 && flags & AT_START != 0 && reading.lossless;
                    flags & WHOLE_WORDS == 0 && !begins_the_name
                }
                _ => false,
            };
            let tier = if flags & STRUCTURAL == 0 {
                TIER_LOOSE
            } else if guess || flags & STRONG == 0 || (pass.correcting && flags & SOLID == 0) {
                TIER_OTHER
            } else {
                TIER_AS_TYPED
            };
            let popularity = section.popularity[item] as u32;
            let score = scored.score + popularity * POPULARITY / 1000;
            acc.add(Hit::new(tier, score, popularity, scored.name_len, item, variant, scored.flags), pass.limit);
        }
    }

    /// Scans every section in parallel. `None` when cancelled.
    fn scan(&self, pass: &Pass<'_>, cancel: &Cancel) -> Option<Acc> {
        let chunks = self.sections.each_ref().map(|section| section.len().div_ceil(SCAN_CHUNK));
        let total: usize = chunks.iter().sum();
        let acc = (0..total)
            .into_par_iter()
            .fold(new_acc, |mut acc, mut chunk| {
                if cancel.is_cancelled() {
                    return acc;
                }
                let mut section = 0;
                while chunk >= chunks[section] {
                    chunk -= chunks[section];
                    section += 1;
                }
                let kind = Kind::ALL[section];
                let range = chunk * SCAN_CHUNK..((chunk + 1) * SCAN_CHUNK).min(self.sections[section].len());
                with_scratch(|scratch| self.scan_range(kind, range, pass, &mut acc[section], scratch));
                acc
            })
            .reduce(new_acc, |mut a, b| {
                for (mine, theirs) in a.iter_mut().zip(b) {
                    mine.merge(theirs, pass.limit);
                }
                a
            });
        (!cancel.is_cancelled()).then_some(acc)
    }

    /// The readings of the query in which a word can be corrected, with the corrections in
    /// place of what was typed. `None` when no word has a correction.
    fn corrected(&self, query: &Query) -> Option<(Vec<Variant>, Vec<Variant>)> {
        let correct = |variants: &[Variant], vocabulary: &Vocabulary| -> Vec<Variant> {
            let mut corrected = Vec::new();
            for variant in variants {
                let mut variant = variant.clone();
                let mut any = false;
                for atom in &mut variant.atoms {
                    let found = typo::corrections(vocabulary, &atom.forms[0]);
                    if !found.is_empty() {
                        atom.forms = found;
                        any = true;
                    }
                }
                if any {
                    variant.update_need();
                    corrected.push(variant);
                }
            }
            corrected
        };
        let main = correct(&query.main, &self.vocabulary);
        let key = correct(&query.key, &self.key_vocabulary);
        (!main.is_empty() || !key.is_empty()).then_some((main, key))
    }

    /// Searches the names. Runs on the current thread pool.
    pub(crate) fn search(
        &self,
        query: &Query,
        options: &SearchOptions,
        cancel: &Cancel,
    ) -> Result<NameResults, Cancelled> {
        let found = self.run(query, options.limit, options.typo_tolerance, cancel, |acc, pass, cut_off, loose| {
            let mut work = ExplainWork::default();
            let mut sections = acc.into_iter().zip(Kind::ALL).map(|(section, kind)| {
                let (total, hits) = section.finish(options.limit, cut_off, loose);
                let hits = hits.iter().map(|hit| self.explain(kind, hit, pass, &mut work)).collect();
                SectionResults { total, hits }
            });
            NameResults {
                generation: 0,
                albums: sections.next().unwrap_or_default(),
                artists: sections.next().unwrap_or_default(),
                tracks: sections.next().unwrap_or_default(),
            }
        })?;
        Ok(found.unwrap_or_default())
    }

    /// Every item that matches, without ranking them or finding what matched; only the
    /// correction of the best corrected match is worked out. Runs on the current thread
    /// pool.
    pub(crate) fn matching(&self, query: &Query, cancel: &Cancel) -> Result<NameMatches, Cancelled> {
        let found = self.run(query, usize::MAX, true, cancel, |acc, pass, cut_off, loose| {
            let mut matches = NameMatches::default();
            let mut corrected: Option<(Kind, Hit)> = None;
            for (section, kind) in acc.into_iter().zip(Kind::ALL) {
                let hits = section.kept(cut_off, loose);
                for hit in hits.iter().filter(|hit| hit.flags & WAS_CORRECTED != 0) {
                    if corrected.is_none_or(|(_, best)| better_first(hit, &best).is_lt()) {
                        corrected = Some((kind, *hit));
                    }
                }
                let ids = &self.sections[kind.index()].ids;
                let mut found: Vec<u64> = hits.iter().map(|hit| ids[hit.item as usize]).collect();
                found.sort_unstable();
                found.dedup();
                match kind {
                    Kind::Album => matches.albums = found,
                    Kind::Artist => matches.artists = found,
                    Kind::Track => matches.tracks = found,
                }
            }
            if let Some((kind, hit)) = corrected {
                matches.correction = self.explain(kind, &hit, pass, &mut ExplainWork::default()).correction;
            }
            matches
        })?;
        Ok(found.unwrap_or_default())
    }

    /// Scans for a query, with a second scan of corrected spellings when nothing matched
    /// cleanly, and hands the candidates to `finish` with the reading that found them,
    /// whether the cut-off applies and whether scattered matches count. `None` for an
    /// empty query or index.
    fn run<R>(
        &self,
        query: &Query,
        limit: usize,
        typo_tolerance: bool,
        cancel: &Cancel,
        finish: impl FnOnce(Acc, &Pass<'_>, bool, bool) -> R,
    ) -> Result<Option<R>, Cancelled> {
        if cancel.is_cancelled() {
            return Err(Cancelled);
        }
        if query.is_empty() || self.is_empty() {
            return Ok(None);
        }
        let genre_ok = self.genre_ok(&query.prepared);
        let mut pass = Pass {
            main: &query.main,
            key: &query.key,
            filters: &query.prepared,
            genre_ok: &genre_ok,
            limit,
            correcting: false,
        };
        let mut acc = self.scan(&pass, cancel).ok_or(Cancelled)?;

        // Nothing matched cleanly: maybe a word is misspelled. In a large library a typo
        // nearly always lines up with something by accident (`watre` as `wa` + `tre`), so
        // a match by structure is not enough to rule a correction out. The second scan
        // reads the corrected spellings (and a typed word next to its corrections when the
        // library has it), puts clean matches first, and replaces the first scan when it
        // matches cleanly, or matches at all where the first scan did not.
        let readings;
        let structural = |acc: &Acc| acc.iter().map(|section| section.structural).sum::<u32>();
        let solid = |acc: &Acc| acc.iter().map(|section| section.solid).sum::<u32>();
        if solid(&acc) == 0 && typo_tolerance && query.has_text() {
            readings = self.corrected(query);
            if let Some((main, key)) = &readings {
                let second = Pass { main, key, correcting: true, ..pass };
                let found = self.scan(&second, cancel).ok_or(Cancelled)?;
                if solid(&found) > 0 || (structural(&acc) == 0 && structural(&found) > 0) {
                    acc = found;
                    pass = second;
                }
            }
        }

        let cut_off = pass.has_text();
        // Scattered letters are a last resort: one proper match anywhere rules them out.
        let loose = acc.iter().all(|section| section.structural == 0);
        let results = finish(acc, &pass, cut_off, loose);
        if cancel.is_cancelled() { Err(Cancelled) } else { Ok(Some(results)) }
    }

    /// The identifiers of the tracks that satisfy the query's filters, sorted, for
    /// restricting the lyric search. `None` when the query has no filters.
    pub(crate) fn tracks_passing(&self, query: &Query) -> Option<Vec<u64>> {
        if query.prepared.is_empty() {
            return None;
        }
        let genre_ok = self.genre_ok(&query.prepared);
        let pass =
            Pass { main: &[], key: &[], filters: &query.prepared, genre_ok: &genre_ok, limit: 0, correcting: false };
        let tracks = &self.sections[Kind::Track.index()];
        let mut passing: Vec<u64> = (0..tracks.len())
            .into_par_iter()
            .with_min_len(SCAN_CHUNK)
            .filter(|item| with_scratch(|scratch| self.passes(Kind::Track, *item, &pass, scratch)).is_some())
            .map(|item| tracks.ids[item])
            .collect();
        passing.par_sort_unstable();
        Some(passing)
    }

    /// Turns a candidate into a result: finds what matched and maps it to the original text.
    fn explain(&self, kind: Kind, hit: &Hit, pass: &Pass<'_>, work: &mut ExplainWork) -> NameHit {
        let ExplainWork { capture, mapped, keys } = work;
        let section = &self.sections[kind.index()];
        let item = hit.item as usize;
        let mut ranges: [Vec<Range<usize>>; 3] = Default::default();
        let mut interpretation = Interpretation::AsTyped;
        let mut correction = None;
        let at = hit.variant as usize;
        let reading = match pass.main.get(at) {
            Some(variant) => Some((variant, &section.main, item, false)),
            None => pass
                .key
                .get(at.wrapping_sub(pass.main.len()))
                .filter(|_| section.key_of[item] != NO_KEY)
                .map(|variant| (variant, &section.key, section.key_of[item] as usize, true)),
        };
        if let Some((variant, hays, rec, keyed)) = reading {
            interpretation = variant.interpretation;
            capture.regions.iter_mut().for_each(Vec::clear);
            capture.corrected.clear();
            with_scratch(|scratch| score_variant(kind, hays, rec, variant, scratch, Some(&mut *capture)));
            // The original text each corrected word matched, by its position in the query.
            let mut replaced: Vec<(u8, String)> = Vec::new();
            for (region, positions) in capture.regions.iter_mut().enumerate() {
                if positions.is_empty() {
                    continue;
                }
                positions.sort_unstable();
                positions.dedup();
                mapped.clear();
                fold_to(section.original(item, region), mapped);
                // The key was made from the folded text as the index keeps it, and only
                // for text with Cyrillic.
                let mut kept = mapped.chars.len().min(MAX_REGION_CHARS);
                if kept < mapped.chars.len() && mapped.chars[kept - 1] == ' ' {
                    kept -= 1;
                }
                let keyed = keyed && mapped.chars[..kept].iter().any(|c| is_cyrillic(*c));
                if keyed {
                    keys.chars.clear();
                    keys.spans.clear();
                    key_to(mapped.chars[..kept].iter().copied(), keys);
                }
                // Positions `from..to` of the matched text, as positions of the folded text.
                let folded = |from: usize, to: usize| match keyed {
                    true => Some((keys.spans.get(from)?.0 as usize, keys.spans.get(to.checked_sub(1)?)?.1 as usize)),
                    false => Some((from, to)),
                };
                let original = |from: usize, to: usize| {
                    let (from, to) = folded(from, to)?;
                    mapped.original(from, to)
                };
                let mut first = 0;
                while first < positions.len() {
                    let mut last = first;
                    while last + 1 < positions.len() && positions[last + 1] == positions[last] + 1 {
                        last += 1;
                    }
                    let (from, to) = (positions[first] as usize, positions[last] as usize + 1);
                    first = last + 1;
                    if let Some(range) = original(from, to) {
                        ranges[region].push(range);
                    }
                }
                // A correction names the whole word it matched, also when only its
                // beginning was typed so far.
                for word in capture.corrected.iter().filter(|word| word.region == region) {
                    if let Some((from, mut to)) = folded(word.first as usize, word.last as usize + 1) {
                        while to < mapped.chars.len() && mapped.chars[to] != ' ' {
                            to += 1;
                        }
                        if let Some(range) = mapped.original(from, to) {
                            replaced.push((word.position, fold(&section.original(item, region)[range])));
                        }
                    }
                }
                merge_ranges(&mut ranges[region]);
            }
            if hit.flags & WAS_CORRECTED != 0 {
                let mut atoms: Vec<_> = variant.atoms.iter().collect();
                atoms.sort_by_key(|atom| atom.position);
                let words: Vec<&str> = atoms
                    .iter()
                    .map(|atom| {
                        replaced
                            .iter()
                            .find(|(position, _)| *position == atom.position)
                            .map_or(&*atom.text, |found| &found.1)
                    })
                    .collect();
                correction = Some(words.join(" "));
            }
        }
        let [name_ranges, artist_ranges, album_ranges] = ranges;
        NameHit {
            id: section.ids[item],
            kind,
            score: hit.score(),
            interpretation,
            correction,
            name_ranges,
            artist_ranges,
            album_ranges,
        }
    }
}

/// Sorts ranges and joins those that touch or overlap.
pub(crate) fn merge_ranges(ranges: &mut Vec<Range<usize>>) {
    ranges.retain(|range| range.start < range.end);
    ranges.sort_unstable_by_key(|range| (range.start, range.end));
    let mut kept = 0;
    for at in 1..ranges.len() {
        if ranges[at].start <= ranges[kept].end {
            ranges[kept].end = ranges[kept].end.max(ranges[at].end);
        } else {
            kept += 1;
            ranges[kept] = ranges[at].clone();
        }
    }
    ranges.truncate(kept + 1);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranges_merge() {
        let mut ranges = vec![5..7, 0..2, 2..3, 6..9, 4..4, 12..13];
        merge_ranges(&mut ranges);
        assert_eq!(ranges, vec![0..3, 5..9, 12..13]);
        let mut empty: Vec<Range<usize>> = Vec::new();
        merge_ranges(&mut empty);
        assert!(empty.is_empty());
    }

    #[test]
    fn long_names_are_cut_at_a_character() {
        let mut out = String::new();
        fold_region(&"день ".repeat(200), &mut out);
        assert_eq!(out.chars().count(), MAX_REGION_CHARS - 1, "the cut fell after a space");
        assert!(out.ends_with("день"));
        fold_region("short", &mut out);
        assert_eq!(out, "short");
    }

    #[test]
    fn candidates_keep_the_best_whatever_the_order() {
        let hit = |score: u32, item: u32| Hit::new(TIER_AS_TYPED, score, 0, 0, item as usize, 0, STRUCTURAL | STRONG);
        let mut forward = SectionAcc::new();
        let mut backward = SectionAcc::new();
        for n in 0..1000u32 {
            forward.add(hit(n % 97 * 8, n), 5);
            backward.add(hit((999 - n) % 97 * 8, 999 - n), 5);
        }
        let (total_a, a) = forward.finish(5, true, false);
        let (total_b, b) = backward.finish(5, true, false);
        assert_eq!(total_a, total_b);
        let key = |hits: &[Hit]| hits.iter().map(|hit| (hit.score(), hit.item)).collect::<Vec<_>>();
        assert_eq!(key(&a), key(&b));
        assert_eq!(key(&a)[0], (96 * 8, 96));
        // Scores below a third of the best are not counted.
        assert!(total_a < 1000 && total_a > 500);
    }

    #[test]
    fn totals_do_not_depend_on_the_limit() {
        // The best hit as typed, then matches of another reading far below it: the cut-off
        // drops those, whether or not any hit is kept.
        let totals: Vec<usize> = [0, 1, 5, 100]
            .into_iter()
            .map(|limit| {
                let mut acc = SectionAcc::new();
                acc.add(Hit::new(TIER_AS_TYPED, 1100, 0, 0, 0, 0, STRUCTURAL | STRONG), limit);
                for item in 1..200 {
                    acc.add(Hit::new(TIER_OTHER, 300 + item as u32, 0, 0, item, 1, STRUCTURAL | STRONG), limit);
                }
                for item in 200..210 {
                    acc.add(Hit::new(TIER_OTHER, 900, 0, 0, item, 1, STRUCTURAL | STRONG), limit);
                }
                let mut merged = SectionAcc::new();
                merged.merge(acc, limit);
                merged.finish(limit, true, false).0
            })
            .collect();
        assert!(totals.iter().all(|total| *total == totals[0]), "{totals:?}");
        assert!(totals[0] < 200 && totals[0] > 10, "{totals:?}");
    }

    #[test]
    fn tiers_come_before_scores_and_loose_matches_are_optional() {
        let mut acc = SectionAcc::new();
        acc.add(Hit::new(TIER_OTHER, 550, 0, 0, 0, 0, STRUCTURAL | STRONG), 10);
        acc.add(Hit::new(TIER_AS_TYPED, 400, 0, 0, 1, 0, STRUCTURAL | STRONG), 10);
        acc.add(Hit::new(TIER_LOOSE, 300, 0, 0, 2, 0, 0), 10);
        let mut with_loose = SectionAcc::new();
        with_loose.merge(
            SectionAcc { hits: acc.hits.clone(), histogram: acc.histogram, loose: acc.loose, ..SectionAcc::new() },
            10,
        );
        with_loose.top = acc.top;
        with_loose.top_loose = acc.top_loose;
        let (total, hits) = acc.finish(10, true, false);
        assert_eq!(total, 2);
        assert_eq!(hits.iter().map(|hit| hit.item).collect::<Vec<_>>(), [1, 0]);
        let (total, hits) = with_loose.finish(10, true, true);
        assert_eq!(total, 3);
        assert_eq!(hits.iter().map(|hit| (hit.item, hit.score())).collect::<Vec<_>>(), [(1, 400), (0, 550), (2, 300)]);
    }
}
