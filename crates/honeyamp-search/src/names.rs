//! The name index: albums, artists and tracks, matched word by word.
//!
//! Every query word must match the item: in its name, or in one of its contexts (an
//! album's artist; a track's artist and album). How well it matches is decided by
//! [`matching`](crate::matching); this module adds up the words, applies the filters and
//! ranks the items.

mod groups;

use std::collections::HashMap;
use std::ops::Range;

use rayon::prelude::*;

use crate::engine::{Cancel, SearchOptions};
use crate::error::{Cancelled, Error};
use crate::fold::{Mapped, fold, fold_to};
use crate::hays::Hays;
use crate::matching::{AtomHit, CHAIN_MIN, Form, PREFIX, Scratch, WORD, match_atom, match_piece, with_scratch};
use crate::query::{FilterText, Filters, Interpretation, MAX_WORDS, Query, Variant, field_genre_tier, field_year_tier};
use crate::rank::{PER_MILLE, Place, Relevance, Tier};
use crate::text::{Hay, MAX_REGION_CHARS, is_cyrillic};
use crate::translit::{KeyMapped, key_to};
use crate::typo;
use crate::vocab::{Vocabulary, VocabularyPart};
use groups::Groups;

/// What an indexed item is. The order is the fixed order of the result sections, see
/// [`NameResults::sections`].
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

    fn title_or_guest_only(self, variant: &Variant) -> bool {
        self == Kind::Track && variant.atoms.len() == 1
    }

    fn allows_fields(self, variant: &Variant) -> bool {
        self != Kind::Artist && !self.title_or_guest_only(variant)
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
    /// Release year, for the `year:` filter and, for albums, matched by the free text too
    /// ([`MatchedIn::year`]).
    pub year: Option<u16>,
    /// Genres, for the `genre:` filter and, for albums, matched by the free text too
    /// ([`MatchedIn::genre`]).
    pub genres: &'a [G],
    /// How much the listener cares about this item, from 0 to 1 (for example a normalized
    /// play count). It breaks ties and lifts an item slightly within its class of match;
    /// it never beats a better match. Values outside the range are clamped.
    pub popularity: f32,
    /// For a track: whether its artist is not its album's artist (a guest, a track of a
    /// compilation). Such a track also matches by its artist alone, below the matches of
    /// titles; the other tracks of an artist are found through their albums. Ignored for
    /// albums and artists.
    pub artist_differs: bool,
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
        Item {
            id,
            kind,
            name,
            artist: None,
            album: None,
            year: None,
            genres: &[],
            popularity: 0.0,
            artist_differs: false,
        }
    }
}

/// Where the words of a query matched an item.
///
/// A word matches where it matches best: in the name, then in the artist or the album,
/// and only when the text has it nowhere, in the year or a genre of an album (or of a
/// track whose title another word matched). A track whose artist differs from its album's
/// ([`Item::artist_differs`]) may match by its artist alone.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct MatchedIn {
    /// The name: the album or track title, the artist's name or its other spelling.
    pub name: bool,
    /// The artist of an album or a track.
    pub artist: bool,
    /// The album of a track.
    pub album: bool,
    /// The release year: four digits that are the year, three that begin it (`199` for
    /// the 1990s) or a decade (`1990s`); see [`Query::matches_year`].
    pub year: bool,
    /// A genre: see [`Query::matches_genre`].
    pub genre: bool,
    /// The query has no free text, and its filters (`year:`, `genre:`, `artist:`,
    /// `album:`) selected the item.
    pub filters: bool,
}

const IN_NAME: u8 = 1;
const IN_ARTIST: u8 = 2;
const IN_ALBUM: u8 = 4;
const IN_YEAR: u8 = 8;
const IN_GENRE: u8 = 16;
const IN_FILTERS: u8 = 32;

impl MatchedIn {
    fn from_bits(bits: u8) -> MatchedIn {
        MatchedIn {
            name: bits & IN_NAME != 0,
            artist: bits & IN_ARTIST != 0,
            album: bits & IN_ALBUM != 0,
            year: bits & IN_YEAR != 0,
            genre: bits & IN_GENRE != 0,
            filters: bits & IN_FILTERS != 0,
        }
    }
}

/// The [`MatchedIn`] bit of a word matched in region `region` of an item of `kind`: an
/// artist's second region is another spelling of its name.
fn region_bit(kind: Kind, region: usize) -> u8 {
    match region {
        0 => IN_NAME,
        1 if kind == Kind::Artist => IN_NAME,
        1 => IN_ARTIST,
        _ => IN_ALBUM,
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
    /// Where the query matched: a match by the year or a genre alone has no ranges.
    pub matched_in: MatchedIn,
    /// How relevant the hit is: hits come in the order of their relevance, the greatest
    /// first.
    pub relevance: Relevance,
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

/// The boost from which a pick puts its section first, see [`NameResults::ranked_sections`]:
/// more than half the largest, so that one pick alone does not reorder the sections.
const LEADING_PICK: u16 = 600;

impl NameResults {
    /// The sections in their fixed order: albums, artists, tracks. See
    /// [`NameResults::ranked_sections`] for the order to show them in.
    pub fn sections(&self) -> [(Kind, &SectionResults); 3] {
        [(Kind::Album, &self.albums), (Kind::Artist, &self.artists), (Kind::Track, &self.tracks)]
    }

    /// The sections in the order to show them: the fixed order of
    /// [`NameResults::sections`], except that one section comes first when its best hit is
    ///
    /// - an item the listener picked often for queries like this one (a boost of 0.6 or
    ///   more, see [`Query::with_boosts`]) that is not a guess; the greatest boost wins;
    /// - otherwise an item whose own name equals the query: [`Tier::Exact`] in its name,
    ///   also through transliteration, or the other keyboard layout's reading of it when
    ///   nothing matched more precisely. An artist goes before an album and an album
    ///   before a track of the same name, as the one holds the other (the artist "Weezer"
    ///   before the album "Weezer").
    ///
    /// The other sections keep their order. A match through another field never moves its
    /// section: albums found by their artist's whole name stay below that artist.
    pub fn ranked_sections(&self) -> [(Kind, &SectionResults); 3] {
        let mut sections = self.sections();
        if let Some(lead) = self.lead() {
            sections[..=lead.index()].rotate_right(1);
        }
        sections
    }

    /// The kind whose section [`NameResults::ranked_sections`] puts first, when it is not
    /// the first already by the fixed order.
    fn lead(&self) -> Option<Kind> {
        let tops: Vec<(Kind, &NameHit)> =
            self.sections().into_iter().filter_map(|(kind, section)| Some((kind, section.hits.first()?))).collect();
        let most_precise = tops.iter().map(|(_, hit)| hit.relevance.tier).min()?;
        let key = |kind: Kind, hit: &NameHit| {
            let relevance = &hit.relevance;
            let picked = match relevance.boost >= LEADING_PICK && relevance.tier < Tier::Loose {
                true => relevance.boost,
                false => 0,
            };
            // A guess at the reading names the item only when nothing was more precise:
            // what was typed is the better guess.
            let named = match names_itself(hit) && relevance.tier == most_precise {
                true => match kind {
                    Kind::Artist => 3,
                    Kind::Album => 2,
                    Kind::Track => 1,
                },
                false => 0,
            };
            (picked, named)
        };
        tops.iter()
            .map(|&(kind, hit)| (key(kind, hit), std::cmp::Reverse(kind.index()), kind))
            .max()
            .filter(|(key, _, _)| *key != (0, 0))
            .map(|(_, _, kind)| kind)
    }

    /// How many items matched in all sections together.
    pub fn total(&self) -> usize {
        self.albums.total + self.artists.total + self.tracks.total
    }
}

/// Whether the query equals the hit's own name rather than another of its fields: as
/// typed or transliterated ([`Tier::Exact`]), or read from the other keyboard layout,
/// uncorrected, which is a guess and so [`Tier::Loose`] with an exact [`Relevance::detail`].
fn names_itself(hit: &NameHit) -> bool {
    let relevance = &hit.relevance;
    let other_layout = hit.interpretation == Interpretation::OtherLayout
        && relevance.detail == Tier::Exact
        && hit.correction.is_none();
    relevance.place == Place::Name && (relevance.tier == Tier::Exact || other_layout)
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
    /// Where each album of `albums` matched, at the same position. Two items with one
    /// identifier report everything either matched in.
    pub albums_in: Vec<MatchedIn>,
    /// Where each artist of `artists` matched, at the same position.
    pub artists_in: Vec<MatchedIn>,
    /// Where each track of `tracks` matched, at the same position.
    pub tracks_in: Vec<MatchedIn>,
    /// How relevant each album of `albums` is, at the same position; of two items with one
    /// identifier the more relevant.
    pub albums_relevance: Vec<Relevance>,
    /// How relevant each artist of `artists` is, at the same position.
    pub artists_relevance: Vec<Relevance>,
    /// How relevant each track of `tracks` is, at the same position.
    pub tracks_relevance: Vec<Relevance>,
}

impl NameMatches {
    /// Whether nothing matched.
    pub fn is_empty(&self) -> bool {
        self.albums.is_empty() && self.artists.is_empty() && self.tracks.is_empty()
    }

    /// Where the item of `kind` with identifier `id` matched; `None` when it did not.
    pub fn matched_in(&self, kind: Kind, id: u64) -> Option<MatchedIn> {
        let (ids, matched) = match kind {
            Kind::Album => (&self.albums, &self.albums_in),
            Kind::Artist => (&self.artists, &self.artists_in),
            Kind::Track => (&self.tracks, &self.tracks_in),
        };
        ids.binary_search(&id).ok().and_then(|at| matched.get(at).copied())
    }

    /// How relevant the item of `kind` with identifier `id` is; `None` when it did not
    /// match.
    pub fn relevance(&self, kind: Kind, id: u64) -> Option<Relevance> {
        let (ids, relevance) = match kind {
            Kind::Album => (&self.albums, &self.albums_relevance),
            Kind::Artist => (&self.artists, &self.artists_relevance),
            Kind::Track => (&self.tracks, &self.tracks_relevance),
        };
        ids.binary_search(&id).ok().and_then(|at| relevance.get(at).copied())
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
/// Points of a word matched by the year or a genre of an item rather than by its text:
/// high enough that an album matched by its year or genres alone stays above the cut-off
/// below the best match by name (a third of at most 1100). The tier decides the order;
/// points only order matches of one tier, place and popularity.
const FIELD: u32 = 480;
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

/// The tier of a word matched in text, see [`Tier`]: a corrected spelling and scattered
/// letters are guesses; a piece at a word beginning is a whole word or a prefix; a chain
/// of initials and whole words is typed on purpose like a prefix, any other chain and a
/// match inside a word sit inside.
fn hit_tier(hit: &AtomHit, edits: u8) -> Tier {
    if edits > 0 || hit.scattered {
        Tier::Loose
    } else if hit.piece > 0 && hit.points >= WORD {
        if hit.whole_word() { Tier::Word } else { Tier::Prefix }
    } else if hit.piece == 0 && hit.clean {
        Tier::Prefix
    } else {
        Tier::Inside
    }
}

/// The items of one kind.
#[derive(Default)]
struct Section {
    groups: Groups,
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
    /// For each item: a track whose artist is not its album's, see [`Item::artist_differs`].
    artist_differs: Vec<bool>,
    /// Where each item's genres end in `genre_ids`; they start where the previous end.
    genre_end: Vec<u32>,
    genre_ids: Vec<u16>,
    /// Unfolded text for highlight ranges. Consecutive tracks can share the
    /// same artist and album without duplicating both strings for every title.
    names: String,
    contexts: String,
    /// End of name in `names`, then artist start, album start and end in `contexts`.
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
    let mut context = [0; 3];
    let mut genre_ids: HashMap<&str, u16> = HashMap::new();
    for &pick in picks {
        let item = &items[pick as usize];
        fold_region(item.name, &mut folded[0]);
        let mut context_changed = false;
        for (slot, context) in [item.artist, item.album].into_iter().enumerate() {
            if last[slot] != Some(context) {
                context_changed = true;
                folded[slot + 1].clear();
                if let Some(text) = context {
                    fold_region(text, &mut folded[slot + 1]);
                }
                last[slot] = Some(context);
            }
        }
        if context_changed {
            context[0] = part.contexts.len() as u32;
            part.contexts.push_str(item.artist.unwrap_or(""));
            context[1] = part.contexts.len() as u32;
            part.contexts.push_str(item.album.unwrap_or(""));
            context[2] = part.contexts.len() as u32;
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
        part.artist_differs.push(item.kind == Kind::Track && item.artist_differs);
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
        part.names.push_str(item.name);
        part.original_at.push([part.names.len() as u32, context[0], context[1], context[2]]);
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

    /// The workers already know the final sizes. Doubling these buffers as
    /// parts arrive would retain spare capacity for the life of the index.
    fn merge(parts: Vec<Section>, genres: &mut GenreTable) -> Result<Self, Error> {
        let too_large = || Error::TooLarge { what: "names" };
        let sum = |len: fn(&Section) -> usize| {
            parts
                .iter()
                .map(len)
                .try_fold(0usize, usize::checked_add)
                .filter(|&n| n < u32::MAX as usize)
                .ok_or_else(too_large)
        };
        let count = sum(Section::len)?;
        let mut section = Self {
            main: Hays::for_parts(parts.iter().map(|p| &p.main)).ok_or_else(too_large)?,
            key: Hays::for_parts(parts.iter().map(|p| &p.key)).ok_or_else(too_large)?,
            key_of: Vec::with_capacity(count),
            ids: Vec::with_capacity(count),
            popularity: Vec::with_capacity(count),
            year: Vec::with_capacity(count),
            artist_differs: Vec::with_capacity(count),
            genre_end: Vec::with_capacity(count),
            genre_ids: Vec::with_capacity(sum(|p| p.genre_ids.len())?),
            names: String::with_capacity(sum(|p| p.names.len())?),
            contexts: String::with_capacity(sum(|p| p.contexts.len())?),
            original_at: Vec::with_capacity(count),
            ..Self::default()
        };
        for part in parts {
            section.append(part, genres)?;
        }
        section.groups = Groups::build(&section);
        Ok(section)
    }

    fn append(&mut self, part: Section, genres: &mut GenreTable) -> Result<(), Error> {
        if part.genres.len() > u16::MAX as usize {
            return Err(Error::TooLarge { what: "names" });
        }
        let remap = part.genres.iter().map(|genre| genres.intern(genre)).collect::<Result<Vec<u16>, Error>>()?;
        let key_base = self.key.len() as u32;
        let genre_base = self.genre_ids.len() as u32;
        let name_base = self.names.len() as u32;
        let context_base = self.contexts.len() as u32;
        self.key_of.extend(part.key_of.iter().map(|key| if *key == NO_KEY { NO_KEY } else { key + key_base }));
        self.main.append(part.main);
        self.key.append(part.key);
        self.ids.extend_from_slice(&part.ids);
        self.popularity.extend_from_slice(&part.popularity);
        self.year.extend_from_slice(&part.year);
        self.artist_differs.extend_from_slice(&part.artist_differs);
        self.genre_end.extend(part.genre_end.iter().map(|end| end + genre_base));
        self.genre_ids.extend(part.genre_ids.iter().map(|id| remap[*id as usize]));
        self.names.push_str(&part.names);
        self.contexts.push_str(&part.contexts);
        self.original_at.extend(part.original_at.into_iter().map(|[name, artist, album, end]| {
            [name + name_base, artist + context_base, album + context_base, end + context_base]
        }));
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
        if region == 0 {
            let start = if item == 0 { 0 } else { self.original_at[item - 1][0] };
            &self.names[start as usize..at[0] as usize]
        } else {
            &self.contexts[at[region] as usize..at[region + 1] as usize]
        }
    }

    fn heap_bytes(&self) -> usize {
        self.groups.heap_bytes()
            + self.main.heap_bytes()
            + self.key.heap_bytes()
            + self.key_of.capacity() * 4
            + self.ids.capacity() * 8
            + (self.popularity.capacity() + self.year.capacity() + self.genre_ids.capacity()) * 2
            + self.artist_differs.capacity()
            + self.genre_end.capacity() * 4
            + self.names.capacity()
            + self.contexts.capacity()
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
    /// Where the words matched, as [`MatchedIn`] bits.
    matched: u8,
    /// How precisely, before what the reading of the query adds, see [`Pass::tier`].
    tier: Tier,
    /// How precisely as if corrected spellings had been typed, see [`Relevance::detail`].
    detail: Tier,
    place: Place,
}

/// How the words of one reading can match the year and genres of items, worked out once
/// per scan. Words are counted in the reading's order ([`Variant::atoms`]).
#[derive(Default)]
struct FieldWords {
    /// The years each word stands for.
    years: [Option<(u16, u16)>; MAX_WORDS],
    /// For each word, the tier at which it matches each genre of the index (0 for none);
    /// empty for a word that matches no genre.
    genres: [Vec<u8>; MAX_WORDS],
    /// Which genres of the index the words together spell exactly; empty for none.
    exact_genres: Vec<bool>,
    /// The characters an item must have to match each word by its text.
    needs: [u64; MAX_WORDS],
    /// The words that match a field of some item, as bits.
    fieldable: u8,
}

/// What the year and genres of one item match of one reading, see [`NameIndex::fields`].
#[derive(Clone, Copy)]
struct Fields {
    /// The words the item's year matches, as bits.
    year: u8,
    /// The words one of the item's genres matches, as bits.
    genre: u8,
    /// For each word that a field matches, the most precise tier it matches at.
    tiers: [u8; MAX_WORDS],
    /// The words together equal the item's year or one of its genres.
    exact: bool,
    /// The characters the item must have for the words its fields do not match.
    need: u64,
    /// A track that may match by its artist alone.
    artist_differs: bool,
}

impl Fields {
    /// No word matches a field: every word must be found in the text.
    fn none(variant: &Variant, artist_differs: bool) -> Fields {
        Fields { year: 0, genre: 0, tiers: [0; MAX_WORDS], exact: false, need: variant.need, artist_differs }
    }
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
    tier: Tier,
}

impl Placed {
    /// Whether this place is better than `other`: more precise, then in the name rather
    /// than a context, then more points.
    fn beats(&self, other: &Placed) -> bool {
        let key = |placed: &Placed| (std::cmp::Reverse(placed.tier), std::cmp::Reverse(placed.region), placed.points);
        key(self) > key(other)
    }
}

/// Whether every word of `variant`, as typed, is a whole word of region `region` of record
/// `rec` and together they are the whole region: the region equals the query.
fn exact_in(hays: &Hays, rec: usize, region: usize, variant: &Variant, scratch: &mut Scratch) -> bool {
    let total: usize = variant.atoms.iter().map(|atom| atom.forms[0].len()).sum();
    if total == 0 || hays.letters(rec, region) != total {
        return false;
    }
    let hay = hays.region(rec, region);
    let mut taken = [(0u16, 0u16); MAX_WORDS];
    for (count, atom) in variant.atoms.iter().take(MAX_WORDS).enumerate() {
        let form = &atom.forms[0];
        if form.edits > 0 {
            return false;
        }
        match match_piece(hay, hays.inits[rec][region], form, &taken[..count], scratch, None) {
            Some(hit) if hit.whole_word() => taken[count] = (hit.start, hit.start + hit.piece),
            _ => return false,
        }
    }
    true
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

/// Scores record `rec` of `hays` for one reading of the query. Every word must match, each
/// where it matches most precisely (the name on a tie, then a context, then the item's
/// `fields`); a word found in a context counts [`CONTEXT`] of the points it would have in
/// the name, one found in a field counts [`FIELD`]. A track must be matched in its title
/// by at least one word (or in its artist, when that differs from its album's), or every
/// track of an artist would follow the artist's name.
#[allow(clippy::too_many_arguments)]
fn score_variant(
    kind: Kind,
    hays: &Hays,
    rec: usize,
    variant: &Variant,
    fields: &Fields,
    scratch: &mut Scratch,
    mut capture: Option<&mut Capture>,
) -> Option<Scored> {
    if fields.need & !hays.any[rec] != 0 {
        return None;
    }
    let masks = hays.masks[rec];
    let count = variant.atoms.len() as u32;
    // A lone word must match a track in its title or its own distinct artist.
    // An album match must not displace a valid prefix in either one.
    let regions = if kind.title_or_guest_only(variant) { 1 + usize::from(fields.artist_differs) } else { 3 };
    let by_field = fields.year | fields.genre;
    // A word matches within one region: every word needs a region that has all its letters,
    // or a field that matches it. This is what rejects most items, before anything is
    // compared.
    let inits = hays.inits[rec];
    let layout = variant.interpretation == Interpretation::OtherLayout;
    let fits = |form: &Form, region: usize| form.mask & !masks[region] == 0;
    let may_match = |form: &Form, region: usize| {
        fits(form, region) && (!(layout || form.needs_initial()) || form.first & inits[region] != 0)
    };
    let somewhere =
        |form: &Form| may_match(form, 0) || (form.len() >= 2 && (1..regions).any(|region| may_match(form, region)));
    if !variant.atoms.iter().enumerate().all(|(at, atom)| by_field & (1 << at) != 0 || atom.forms.iter().any(somewhere))
    {
        return None;
    }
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
    let mut matched = 0u8;
    let mut in_artist = 0u32;
    // The least precise word so far, and the same if corrected spellings were typed.
    let mut worst = Tier::Exact;
    let mut worst_detail = Tier::Exact;
    for (at, atom) in variant.atoms.iter().enumerate() {
        let mut best: Option<Placed> = None;
        for form in &atom.forms {
            let weight = match form.edits {
                0 => 1000,
                edits => CORRECTED.saturating_sub(NEXT_EDIT * (edits as u32 - 1)),
            };
            let mut consider = |region: usize, points: u32, hit: AtomHit, capture: &mut Option<&mut Capture>| {
                let points = points * weight / 1000;
                let placed = Placed {
                    points,
                    region,
                    hit,
                    len: form.len(),
                    edits: form.edits,
                    tier: hit_tier(&hit, form.edits),
                };
                if best.is_none_or(|known| placed.beats(&known)) {
                    best = Some(placed);
                    if let Some(capture) = capture {
                        capture.chosen.clear();
                        capture.chosen.extend_from_slice(&capture.attempt);
                    }
                }
            };
            let mut in_name_tier = Tier::Lyrics;
            if fits(form, 0) {
                let out = capture.as_deref_mut().map(|capture| {
                    capture.attempt.clear();
                    &mut capture.attempt
                });
                if let Some(hit) =
                    matcher(form)(name, inits[0], form, scatter, &taken[0][..taken_count[0]], scratch, out)
                {
                    in_name_tier = hit_tier(&hit, form.edits);
                    consider(0, hit.points as u32, hit, &mut capture);
                }
            }
            // A context can only win over a match in the name that is less than a whole
            // word: on a tie the name wins.
            if in_name_tier > Tier::Word && form.len() >= 2 {
                for region in 1..regions {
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
        // The year or a genre may have the word more precisely than the text, or have it
        // where the text does not. It begins nothing in the text: no strong match.
        let bit = 1 << at;
        let field_tier = (by_field & bit != 0).then(|| Tier::from_number(u64::from(fields.tiers[at])));
        let text_wins = match (&best, field_tier) {
            (Some(placed), Some(field)) => placed.tier <= field,
            (Some(_), None) => true,
            (None, Some(_)) => false,
            (None, None) => return None,
        };
        let Some(Placed { points, region, hit, len, edits, tier }) = best.filter(|_| text_wins) else {
            sum += FIELD;
            worst = worst.max(field_tier.unwrap_or(Tier::Loose));
            worst_detail = worst_detail.max(field_tier.unwrap_or(Tier::Loose));
            if fields.year & bit != 0 {
                matched |= IN_YEAR;
            }
            if fields.genre & bit != 0 {
                matched |= IN_GENRE;
            }
            flags &= !(STRONG | PIECES);
            continue;
        };
        worst = worst.max(tier);
        worst_detail = worst_detail.max(hit_tier(&hit, 0));
        sum += points;
        matched |= region_bit(kind, region);
        if region == 1 {
            in_artist += 1;
        }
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
    if kind == Kind::Track && in_name == 0 && !(fields.artist_differs && in_artist > 0) {
        return None;
    }
    let mut score = sum / count;
    let mut name_len = 0;
    let mut exact = false;
    let share = |region: usize| {
        let letters = (hays.letters(rec, region) as u32).max(1);
        COVERAGE * covered[region].min(letters) / letters
    };
    if in_name > 0 {
        score += share(0);
        if in_name == count {
            if covered[0] as usize == hays.letters(rec, 0) {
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
    // The whole of a field equals the query: the name, a context, the year, a genre.
    let typed = flags & (WAS_CORRECTED | STRUCTURAL) == STRUCTURAL;
    let mut exact_context = || {
        let allowed = kind != Kind::Track || fields.artist_differs;
        (1..regions).find(|&region| allowed && exact_in(hays, rec, region, variant, scratch))
    };
    let exact_place = if !typed {
        None
    } else if exact {
        Some(Place::Name)
    } else if let Some(region) = exact_context() {
        // Said where, also when the words were placed in the name on a tie.
        matched |= region_bit(kind, region);
        Some(if kind == Kind::Artist { Place::Name } else { Place::Field })
    } else if fields.exact {
        Some(Place::Field)
    } else {
        None
    };
    let (tier, place) = match exact_place {
        Some(place) => (Tier::Exact, place),
        None => (worst, place_of(matched)),
    };
    // A corrected spelling is a guess; how precisely the guess matches still orders guesses.
    let detail = match (exact_place, exact && flags & STRUCTURAL != 0) {
        (Some(_), _) | (None, true) => Tier::Exact,
        (None, false) => worst_detail,
    };
    Some(Scored { score, flags, name_len, matched, tier, detail, place })
}

/// Where words matched, from [`MatchedIn`] bits: all in the name, all in one other field,
/// or spread.
fn place_of(matched: u8) -> Place {
    match matched {
        IN_NAME => Place::Name,
        bits if bits.count_ones() == 1 => Place::Field,
        _ => Place::Spread,
    }
}

/// A result candidate. `rank` packs its [`Relevance`] and name length so that the better
/// candidate compares greater; the item index breaks the remaining ties, which makes the
/// order independent of how the work was split between threads.
#[derive(Clone, Copy)]
struct Hit {
    rank: u64,
    /// The score of the match, for the cut-off.
    score: u32,
    item: u32,
    variant: u8,
    flags: u8,
    /// Where the words matched, as [`MatchedIn`] bits.
    matched: u8,
}

impl Hit {
    fn new(relevance: Relevance, name_len: u16, item: usize, variant: usize, flags: u8) -> Hit {
        Hit {
            rank: relevance.pack() | (u16::MAX - name_len) as u64,
            score: relevance.score,
            item: item as u32,
            variant: variant.min(u8::MAX as usize) as u8,
            flags,
            matched: 0,
        }
    }

    fn matched_in(mut self, matched: u8) -> Hit {
        self.matched = matched;
        self
    }

    fn score(&self) -> u32 {
        self.score
    }

    fn relevance(&self) -> Relevance {
        Relevance::unpack(self.rank, self.score)
    }

    fn bucket(&self) -> usize {
        ((self.score() / BUCKET) as usize).min(BUCKETS - 1)
    }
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
    /// The best score among candidates matched by structure and among the scattered ones.
    /// Kept apart from `hits`, which a limit of zero empties.
    top: u32,
    top_loose: u32,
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
            self.top = self.top.max(hit.score);
        } else {
            self.loose[hit.bucket()] += 1;
            self.top_loose = self.top_loose.max(hit.score);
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
        if self.hits.is_empty() {
            self.hits = other.hits;
        } else {
            self.hits.extend(other.hits);
        }
        self.keep_best(limit);
    }

    /// The first score bucket above the cut-off, which is relative to the best score;
    /// `loose` says whether scattered matches count. Every match typed in one of the three
    /// most precise tiers scores above it.
    fn first_bucket(&self, cut_off: bool, loose: bool) -> usize {
        let best = if loose { self.top.max(self.top_loose) } else { self.top };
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
    /// How each reading of `main` can match the fields of items, at the same position.
    main_fields: &'q [FieldWords],
    filters: &'q Filters,
    /// For each `genre:` filter, which genres of the index satisfy it.
    genre_ok: &'q [Vec<bool>],
    limit: usize,
    /// The scan with corrected spellings: what matches cleanly goes before what does not,
    /// so that a corrected word outranks letters that happen to line up as typed.
    correcting: bool,
    /// The listener's picks for this query, sorted, see [`Query::with_boosts`].
    boosts: &'q [(Kind, u64, u16)],
}

impl Pass<'_> {
    fn has_text(&self) -> bool {
        !self.main.is_empty() || !self.key.is_empty()
    }

    /// The reading at position `at`, counting `main` first and then `key`.
    fn variant(&self, at: usize) -> Option<&Variant> {
        self.main.get(at).or_else(|| self.key.get(at.checked_sub(self.main.len())?))
    }

    /// Whether `new`, found by the reading at `new_at`, is a better reading of an item than
    /// `old`, found by the one at `old_at`.
    fn prefers(&self, new: &Scored, new_at: usize, old: &Scored, old_at: usize) -> bool {
        let key = |scored: &Scored, at: usize| {
            let solid = self.correcting && scored.flags & SOLID != 0;
            let tier = std::cmp::Reverse(self.tier(at, scored));
            (solid, tier, std::cmp::Reverse(scored.detail), std::cmp::Reverse(scored.place), scored.score)
        };
        key(new, new_at) > key(old, old_at)
    }

    /// The tier of a match found by the reading at `at`. A guess at the reading makes a
    /// guess of the match: the other keyboard layout always (both readings of a short
    /// query often match something, and what was typed is the better guess), and a
    /// transliteration that matches only the beginnings of later words: the key is lossy,
    /// and a short Latin query finds the beginning of some Cyrillic word by accident (`pie`
    /// reads `пе`). One that matches whole words, or begins the name itself (`kr` for
    /// "Кровосток"), is as good as typed. In the scan with corrections, a match that is
    /// not clean is a guess too: a corrected word outranks letters that happen to line up.
    fn tier(&self, at: usize, scored: &Scored) -> Tier {
        let flags = scored.flags;
        let guess = match self.variant(at) {
            Some(reading) if reading.interpretation == Interpretation::OtherLayout => true,
            Some(reading) if reading.interpretation == Interpretation::Transliterated => {
                let begins_the_name = flags & PIECES != 0 && flags & AT_START != 0 && reading.lossless;
                flags & WHOLE_WORDS == 0 && !begins_the_name
            }
            _ => false,
        };
        if guess || flags & STRUCTURAL == 0 || (self.correcting && flags & SOLID == 0) {
            scored.tier.max(Tier::Loose)
        } else {
            scored.tier
        }
    }

    /// How often the listener picked an item for queries like this one.
    fn boost(&self, kind: Kind, id: u64) -> u16 {
        if self.boosts.is_empty() {
            return 0;
        }
        self.boosts.binary_search_by(|probe| (probe.0, probe.1).cmp(&(kind, id))).map_or(0, |at| self.boosts[at].2)
    }
}

/// Whether every word of a folded `genre:` value begins a word of the folded `genre`, or,
/// for a word of four letters and more, appears in it anywhere.
pub(crate) fn genre_matches(genre: &str, wanted: &str) -> bool {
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
            *section = Section::merge(parts, &mut genres)?;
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

    /// How the words of each reading can match the years and genres of items. A reading
    /// in the other keyboard layout is a guess at the text and gets no fields.
    fn field_words(&self, variants: &[Variant]) -> Vec<FieldWords> {
        variants
            .iter()
            .map(|variant| {
                let mut words = FieldWords::default();
                if variant.interpretation == Interpretation::OtherLayout {
                    return words;
                }
                for (at, atom) in variant.atoms.iter().enumerate().take(MAX_WORDS) {
                    words.needs[at] = atom.forms.iter().fold(!0, |mask, form| mask & form.mask);
                    words.years[at] = atom.years;
                    let genres: Vec<u8> = self
                        .genres
                        .iter()
                        .map(|genre| field_genre_tier(genre, &atom.text).map_or(0, |tier| tier as u8))
                        .collect();
                    if genres.iter().any(|&tier| tier > 0) {
                        words.genres[at] = genres;
                    }
                    if atom.years.is_some() || !words.genres[at].is_empty() {
                        words.fieldable |= 1 << at;
                    }
                }
                // A genre the words spell exactly, in any order.
                if words.fieldable != 0 {
                    let mut typed: Vec<&str> = variant.atoms.iter().map(|atom| atom.text.as_str()).collect();
                    typed.sort_unstable();
                    let exact: Vec<bool> = self
                        .genres
                        .iter()
                        .map(|genre| {
                            let mut parts: Vec<&str> = genre.split(' ').collect();
                            parts.sort_unstable();
                            parts == typed
                        })
                        .collect();
                    if exact.contains(&true) {
                        words.exact_genres = exact;
                    }
                }
                words
            })
            .collect()
    }

    /// Which words of `variant` the year and genres of `item` match, and what the item
    /// must have for the others. Only albums and tracks have fields, and a track only when
    /// another word may match its text: a lone word must be in a track's title.
    fn fields(&self, kind: Kind, item: usize, variant: &Variant, words: Option<&FieldWords>) -> Fields {
        let section = &self.sections[kind.index()];
        let artist_differs = section.artist_differs[item];
        let words = match words {
            Some(words) if words.fieldable != 0 && kind.allows_fields(variant) => words,
            _ => return Fields::none(variant, artist_differs),
        };
        let (mut year, mut genre) = (0u8, 0u8);
        let mut tiers = [0u8; MAX_WORDS];
        let item_year = section.year[item];
        let genres = section.genres_of(item);
        let count = variant.atoms.len().min(MAX_WORDS);
        for (at, tier) in tiers.iter_mut().enumerate().take(count) {
            let bit = 1 << at;
            if words.fieldable & bit == 0 {
                continue;
            }
            let mut best = u8::MAX;
            if let Some(years) =
                words.years[at].filter(|(from, to)| item_year != 0 && (*from..=*to).contains(&item_year))
            {
                year |= bit;
                best = field_year_tier(years) as u8;
            }
            let matches = &words.genres[at];
            for &id in genres {
                match matches.get(id as usize).copied().unwrap_or(0) {
                    0 => {}
                    found => {
                        genre |= bit;
                        best = best.min(found);
                    }
                }
            }
            if best != u8::MAX {
                *tier = best;
            }
        }
        let by_field = year | genre;
        let need = (0..count).filter(|at| by_field & (1 << at) == 0).fold(0, |need, at| need | words.needs[at]);
        // The words together are the year, or one of the genres. Only an album shows
        // either: a track needs a word in its title.
        let exact = kind == Kind::Album
            && ((count == 1 && item_year != 0 && words.years[0] == Some((item_year, item_year)))
                || (!words.exact_genres.is_empty()
                    && genres.iter().any(|&id| words.exact_genres.get(id as usize).copied().unwrap_or(false))));
        Fields { year, genre, tiers, exact, need, artist_differs }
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
        for item in section.groups.candidates(kind, range, pass) {
            let mut best: Option<(Scored, usize)> = None;
            if pass.has_text() {
                let letters = section.main.any[item];
                for (at, variant) in pass.main.iter().enumerate() {
                    // A different reading may have admitted this item.
                    if variant.need & !letters != 0 && pass.main_fields.get(at).is_none_or(|w| w.fieldable == 0) {
                        continue;
                    }
                    let fields = self.fields(kind, item, variant, pass.main_fields.get(at));
                    if fields.need & !letters != 0 {
                        continue;
                    }
                    if let Some(scored) = score_variant(kind, &section.main, item, variant, &fields, scratch, None)
                        // A guess at the layout has to match at word beginnings: inside
                        // words and as scattered letters it matches by accident.
                        && (variant.interpretation != Interpretation::OtherLayout || scored.flags & STRONG != 0)
                        && best.is_none_or(|b| pass.prefers(&scored, at, &b.0, b.1))
                    {
                        best = Some((scored, at));
                    }
                }
                let key = section.key_of[item];
                if key != NO_KEY {
                    for (at, variant) in pass.key.iter().enumerate() {
                        let fields = Fields::none(variant, section.artist_differs[item]);
                        if let Some(scored) =
                            score_variant(kind, &section.key, key as usize, variant, &fields, scratch, None)
                            && best.is_none_or(|b| pass.prefers(&scored, pass.main.len() + at, &b.0, b.1))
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
            let selected = Scored {
                score: filter_score,
                flags: SELECTED,
                name_len: 0,
                matched: IN_FILTERS,
                tier: Tier::Exact,
                detail: Tier::Exact,
                place: Place::Field,
            };
            let (scored, variant) = best.unwrap_or((selected, 0));
            let tier = if pass.has_text() { pass.tier(variant, &scored) } else { scored.tier };
            let relevance = Relevance {
                tier,
                detail: if tier == Tier::Loose { scored.detail.min(Tier::Loose) } else { tier },
                place: scored.place,
                boost: pass.boost(kind, section.ids[item]),
                popularity: section.popularity[item].min(PER_MILLE),
                score: scored.score,
            };
            let hit = Hit::new(relevance, scored.name_len, item, variant, scored.flags);
            acc.add(hit.matched_in(scored.matched), pass.limit);
        }
    }

    /// Scans every section in parallel. `None` when cancelled.
    fn scan(&self, pass: &Pass<'_>, cancel: &Cancel) -> Option<Acc> {
        let chunks = self.sections.each_ref().map(|section| section.len().div_ceil(SCAN_CHUNK));
        let total: usize = chunks.iter().sum();
        // Waking the whole pool to scan a few thousand names costs more than matching
        // them. Aim for four jobs, keeping each large enough to amortize a wakeup and
        // allowing more parallelism for very large libraries. Still cancel every chunk.
        let min_chunks = (total / 4).clamp(6, 12);
        let acc = (0..total)
            .into_par_iter()
            .with_min_len(min_chunks)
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
                let mut hits = section.kept(cut_off, loose);
                for hit in hits.iter().filter(|hit| hit.flags & WAS_CORRECTED != 0) {
                    if corrected.is_none_or(|(_, best)| better_first(hit, &best).is_lt()) {
                        corrected = Some((kind, *hit));
                    }
                }
                let ids = &self.sections[kind.index()].ids;
                // A broad filter can match the entire library. Reuse the scan
                // buffer instead of materializing a second list of all matches.
                let id = |hit: &Hit| ids[hit.item as usize];
                hits.sort_unstable_by_key(id);
                let mut ids_found = Vec::with_capacity(hits.len());
                let mut matched = Vec::with_capacity(hits.len());
                let mut relevance = Vec::with_capacity(hits.len());
                for copies in hits.chunk_by(|a, b| id(a) == id(b)) {
                    let first = &copies[0];
                    let mut bits = first.matched;
                    let mut rel = first.relevance();
                    for copy in &copies[1..] {
                        bits |= copy.matched;
                        rel = rel.max(copy.relevance());
                    }
                    ids_found.push(id(first));
                    matched.push(MatchedIn::from_bits(bits));
                    relevance.push(rel);
                }
                match kind {
                    Kind::Album => {
                        (matches.albums, matches.albums_in, matches.albums_relevance) = (ids_found, matched, relevance);
                    }
                    Kind::Artist => {
                        (matches.artists, matches.artists_in, matches.artists_relevance) =
                            (ids_found, matched, relevance);
                    }
                    Kind::Track => {
                        (matches.tracks, matches.tracks_in, matches.tracks_relevance) = (ids_found, matched, relevance);
                    }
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
        let main_fields = self.field_words(&query.main);
        let mut pass = Pass {
            main: &query.main,
            key: &query.key,
            main_fields: &main_fields,
            filters: &query.prepared,
            genre_ok: &genre_ok,
            limit,
            correcting: false,
            boosts: &query.boosts,
        };
        let mut acc = self.scan(&pass, cancel).ok_or(Cancelled)?;

        // Nothing matched cleanly: maybe a word is misspelled. In a large library a typo
        // nearly always lines up with something by accident (`watre` as `wa` + `tre`), so
        // a match by structure is not enough to rule a correction out. The second scan
        // reads the corrected spellings (and a typed word next to its corrections when the
        // library has it), puts clean matches first, and replaces the first scan when it
        // matches cleanly, or matches at all where the first scan did not.
        let readings;
        let corrected_fields;
        let structural = |acc: &Acc| acc.iter().map(|section| section.structural).sum::<u32>();
        let solid = |acc: &Acc| acc.iter().map(|section| section.solid).sum::<u32>();
        if solid(&acc) == 0 && typo_tolerance && query.has_text() {
            readings = self.corrected(query);
            if let Some((main, key)) = &readings {
                corrected_fields = self.field_words(main);
                let second = Pass { main, key, main_fields: &corrected_fields, correcting: true, ..pass };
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
        let pass = Pass {
            main: &[],
            key: &[],
            main_fields: &[],
            filters: &query.prepared,
            genre_ok: &genre_ok,
            limit: 0,
            correcting: false,
            boosts: &[],
        };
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
            Some(variant) => {
                let fields = self.fields(kind, item, variant, pass.main_fields.get(at));
                Some((variant, &section.main, item, false, fields))
            }
            None => pass.key.get(at.wrapping_sub(pass.main.len())).filter(|_| section.key_of[item] != NO_KEY).map(
                |variant| {
                    let fields = Fields::none(variant, section.artist_differs[item]);
                    (variant, &section.key, section.key_of[item] as usize, true, fields)
                },
            ),
        };
        if let Some((variant, hays, rec, keyed, fields)) = reading {
            interpretation = variant.interpretation;
            capture.regions.iter_mut().for_each(Vec::clear);
            capture.corrected.clear();
            with_scratch(|scratch| score_variant(kind, hays, rec, variant, &fields, scratch, Some(&mut *capture)));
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
            matched_in: MatchedIn::from_bits(hit.matched),
            relevance: hit.relevance(),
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
    fn a_filter_combines_fields_and_keeps_the_best_rank_for_duplicate_ids() {
        let items = [
            Item::new(Kind::Track, 7, "Night"),
            Item::new(Kind::Track, 2, "Night Drive"),
            Item { artist: Some("Night"), artist_differs: true, ..Item::new(Kind::Track, 7, "Sun") },
        ];
        let query = Query::parse("night");
        let run = |items: &[Item<'_>]| NameIndex::build(items).unwrap().matching(&query, &Cancel::new()).unwrap();
        let found = run(&items);
        assert_eq!(found.tracks, [2, 7]);
        assert!(found.tracks_in[1].name && found.tracks_in[1].artist);
        assert_eq!(found.tracks_relevance[1], run(&items[..1]).tracks_relevance[0]);
    }

    #[test]
    fn original_regions_survive_shared_contexts_and_chunk_boundaries() {
        let mut items: Vec<_> = (0..BUILD_CHUNK + 3)
            .map(|id| Item {
                artist: Some("Свет"),
                album: Some("Café"),
                ..Item::new(Kind::Track, id as u64, if id % 2 == 0 { "一" } else { "Two" })
            })
            .collect();
        items[1].artist = None;
        items[2].album = None;
        items[3].artist = Some("свет");
        let index = NameIndex::build(&items).unwrap();
        let tracks = &index.sections[Kind::Track.index()];
        assert!(tracks.contexts.len() < 100);
        for (i, item) in items.iter().enumerate() {
            assert_eq!(tracks.original(i, 0), item.name);
            assert_eq!(tracks.original(i, 1), item.artist.unwrap_or_default());
            assert_eq!(tracks.original(i, 2), item.album.unwrap_or_default());
        }
    }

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

    fn candidate(tier: Tier, score: u32, item: usize, variant: usize, flags: u8) -> Hit {
        let relevance = Relevance { tier, detail: tier, place: Place::Name, boost: 0, popularity: 0, score };
        Hit::new(relevance, 0, item, variant, flags)
    }

    #[test]
    fn candidates_keep_the_best_whatever_the_order() {
        let hit = |score: u32, item: u32| candidate(Tier::Word, score, item as usize, 0, STRUCTURAL | STRONG);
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
                acc.add(candidate(Tier::Word, 1100, 0, 0, STRUCTURAL | STRONG), limit);
                for item in 1..200 {
                    acc.add(candidate(Tier::Inside, 300 + item as u32, item, 1, STRUCTURAL | STRONG), limit);
                }
                for item in 200..210 {
                    acc.add(candidate(Tier::Inside, 900, item, 1, STRUCTURAL | STRONG), limit);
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
        acc.add(candidate(Tier::Inside, 550, 0, 0, STRUCTURAL | STRONG), 10);
        acc.add(candidate(Tier::Word, 400, 1, 0, STRUCTURAL | STRONG), 10);
        acc.add(candidate(Tier::Loose, 300, 2, 0, 0), 10);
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
