//! Query parsing: field filters, and the readings of the free text that are searched.

use crate::fold::fold;
use crate::layout::{RussianLayout, to_russian, to_us};
use crate::matching::Form;
use crate::names::Kind;
use crate::rank::{PER_MILLE, Tier};
use crate::text::is_solo;
use crate::translit::{keeps_every_sound, key, romanize};

fn other_layouts(text: &str) -> [Option<String>; 3] {
    [to_us(text, RussianLayout::Pc), to_us(text, RussianLayout::Mac), to_russian(text)]
}

/// Folded alternatives for a plain list filter, without interpreting field syntax.
/// Avoid guessing the layout from a single letter or a punctuation key.
pub fn list_readings(text: &str) -> Vec<String> {
    let mut readings = vec![fold(text)];
    if text.chars().filter(|c| c.is_alphabetic()).nth(1).is_some() {
        for alternate in other_layouts(text).into_iter().flatten() {
            let folded = fold(&alternate);
            if !folded.is_empty() && !readings.contains(&folded) {
                readings.push(folded);
            }
        }
    }
    readings
}

/// Longest query that is looked at, in characters; the rest is ignored.
pub const MAX_QUERY_CHARS: usize = 256;
/// Words of a query that take part in name matching.
pub(crate) const MAX_WORDS: usize = 8;
/// Characters of one query word that take part in name matching.
const MAX_WORD_CHARS: usize = 48;

/// Weight of each reading, in thousandths of the score of the same match typed directly.
const AS_TYPED: u32 = 1000;
/// A Latin query matched against the transliteration key of a Cyrillic name.
const TRANSLITERATED: u32 = 900;
/// A Cyrillic query read as Latin letters.
const ROMANIZED: u32 = 800;
/// The query converted to the other keyboard layout. Low enough that any structural match
/// of the query as typed outranks every match of its converted form.
const OTHER_LAYOUT: u32 = 500;

/// How the query was read to produce a result.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Interpretation {
    /// As typed.
    AsTyped,
    /// Converted to the other keyboard layout (US QWERTY and Russian ЙЦУКЕН).
    OtherLayout,
    /// Through transliteration between Latin and Cyrillic.
    Transliterated,
}

/// A field filter found in the query, such as `year:1997`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Filter {
    /// `year:1997`, `year:1990-1999`, `year:1990s`, `year:1990-`, `year:-1999`. An
    /// incomplete year stands for the years that start with it, so results stay in place
    /// while the year is being typed.
    Year {
        /// First year of the range.
        from: u16,
        /// Last year of the range.
        to: u16,
    },
    /// `genre:shoegaze`: the item has a genre in which every word of the value begins a
    /// word, or, for a word of four letters and more, appears anywhere: `genre:rock` finds
    /// "Post-Rock" and "Krautrock", `genre:op` finds neither "Dream Pop" nor "Post-Rock".
    Genre(String),
    /// `artist:name`: every word must begin a word of the artist of an album or track, of
    /// the name of an artist, or of an artist's other spelling ([`Item::artist`]).
    ///
    /// [`Item::artist`]: crate::Item::artist
    Artist(String),
    /// `album:title`: every word must begin a word of the album of a track or of the title
    /// of an album.
    Album(String),
}

impl Filter {
    /// The field the filter applies to.
    pub fn field(&self) -> FilterField {
        match self {
            Filter::Year { .. } => FilterField::Year,
            Filter::Genre(_) => FilterField::Genre,
            Filter::Artist(_) => FilterField::Artist,
            Filter::Album(_) => FilterField::Album,
        }
    }
}

/// One word of a query with its alternative spellings; the first is the one that typo
/// corrections are derived from.
#[derive(Clone, Debug)]
pub(crate) struct Atom {
    pub(crate) forms: Vec<Form>,
    /// Which word of the query this is, counting from zero.
    pub(crate) position: u8,
    /// The word as this reading has it, folded: what a correction is shown against.
    pub(crate) text: String,
    /// The release years the word stands for when it matches an item's year, see
    /// [`field_years`].
    pub(crate) years: Option<(u16, u16)>,
}

/// Shortest word that matches a genre without `genre:`.
const MIN_GENRE_WORD: usize = 3;

/// The release years a folded word of the free text stands for: four digits for one year,
/// three for the decade they begin (`199` for the 1990s, as while `1997` is typed), four
/// digits and `s` for a decade (`1990s`). `None` for any other word, a lone or a pair of
/// digits included: they would match nearly every year.
pub(crate) fn field_years(word: &str) -> Option<(u16, u16)> {
    let digits = word.strip_suffix('s').filter(|decade| decade.len() == 4).unwrap_or(word);
    if !(3..=4).contains(&digits.len()) || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if digits.len() < word.len() {
        let year = year_bound(digits, false)?;
        return Some((year - year % 10, year - year % 10 + 9));
    }
    Some((year_bound(digits, false)?, year_bound(digits, true)?))
}

/// Whether a folded word of the free text matches the folded `genre`: a word of three
/// characters and more that begins a word of the genre, or, of four and more, appears in
/// it anywhere (`rock` in "krautrock").
pub(crate) fn field_genre(genre: &str, word: &str) -> bool {
    field_genre_tier(genre, word).is_some()
}

/// How precisely a folded word of the free text matches the folded `genre`, see
/// [`field_genre`]: a whole word of it, the beginning of one, or inside one.
pub(crate) fn field_genre_tier(genre: &str, word: &str) -> Option<Tier> {
    let len = word.chars().count();
    if len < MIN_GENRE_WORD {
        return None;
    }
    let mut best = None;
    for part in genre.split(' ') {
        if part == word {
            return Some(Tier::Word);
        }
        if part.starts_with(word) {
            best = Some(Tier::Prefix);
        }
    }
    best.or_else(|| (len > MIN_GENRE_WORD && genre.contains(word)).then_some(Tier::Inside))
}

/// The tier at which a word standing for `years` matches a release year inside them: the
/// year itself is a whole word, a decade or the beginning of a year a prefix.
pub(crate) fn field_year_tier((from, to): (u16, u16)) -> Tier {
    if from == to { Tier::Word } else { Tier::Prefix }
}

/// One reading of the free text, split into words.
#[derive(Clone, Debug)]
pub(crate) struct Variant {
    pub(crate) interpretation: Interpretation,
    pub(crate) weight: u32,
    pub(crate) atoms: Vec<Atom>,
    /// Mask of the characters an item must contain to match this reading.
    pub(crate) need: u64,
    /// For a transliteration key: whether it kept the sound of every letter typed, see
    /// [`keeps_every_sound`]. True for every other reading.
    pub(crate) lossless: bool,
}

impl Variant {
    fn new(folded: &str, interpretation: Interpretation, weight: u32) -> Option<Variant> {
        let mut words: Vec<&str> = Vec::new();
        for word in folded.split(' ').filter(|word| !word.is_empty()) {
            if !words.contains(&word) && words.len() < MAX_WORDS {
                words.push(word);
            }
        }
        if words.is_empty() {
            return None;
        }
        let atoms = words
            .iter()
            .enumerate()
            .map(|(position, word)| Atom {
                forms: vec![form_of(word)],
                position: position as u8,
                text: (*word).to_string(),
                years: field_years(word),
            })
            .collect();
        Some(Variant::of(interpretation, weight, atoms))
    }

    fn of(interpretation: Interpretation, weight: u32, mut atoms: Vec<Atom>) -> Variant {
        // Longest word first: it is the one most items fail on, and failing early is what
        // keeps a scan fast.
        atoms.sort_by_key(|atom| std::cmp::Reverse(atom.forms[0].len()));
        let mut variant = Variant { interpretation, weight, atoms, need: 0, lossless: true };
        variant.update_need();
        variant
    }

    /// The reading of a query with Latin letters that is matched against transliteration
    /// keys. Each word is searched as its key, for the Cyrillic text of an item, and as
    /// typed, for the Latin text of the same item, which is stored as it is.
    fn keyed(typed: &str) -> Option<Variant> {
        if !typed.chars().any(|c| c.is_ascii_alphabetic()) {
            return None;
        }
        let mut atoms: Vec<Atom> = Vec::new();
        let mut seen: Vec<&str> = Vec::new();
        let words: Vec<&str> = typed.split(' ').filter(|word| !word.is_empty()).collect();
        for (at, &word) in words.iter().enumerate() {
            let as_key = key(word);
            if as_key.is_empty() || seen.contains(&word) || atoms.len() >= MAX_WORDS {
                continue;
            }
            seen.push(word);
            let mut forms = vec![form_of(&as_key)];
            if as_key != word {
                forms.push(form_of(word));
            }
            for spelling in other_spellings(word, at + 1 == words.len()) {
                let other = form_of(&key(&spelling));
                if forms.iter().all(|form| form.wide != other.wide) {
                    forms.push(other);
                }
            }
            // The fields are matched by the readings of the folded text.
            atoms.push(Atom { forms, position: atoms.len() as u8, text: word.to_string(), years: None });
        }
        if atoms.is_empty() {
            return None;
        }
        let mut variant = Variant::of(Interpretation::Transliterated, TRANSLITERATED, atoms);
        variant.lossless = words.iter().all(|word| keeps_every_sound(word));
        Some(variant)
    }

    /// Recomputes [`Variant::need`] after spellings were added.
    pub(crate) fn update_need(&mut self) {
        self.need = self
            .atoms
            .iter()
            .map(|atom| atom.forms.iter().fold(!0, |mask, form| mask & form.mask))
            .fold(0, |need, mask| need | mask);
    }
}

/// Latin spellings of a folded query word that the transliteration key cannot tell by
/// itself, to be keyed too.
///
/// - `ё` folds to `е` on the Cyrillic side, but is romanized `yo` or `jo` after a
///   consonant: `fyodor`, `pyotr`, `alyona` also read `fedor`, `petr`, `alena`.
/// - While the last word is typed, it may end in the first letters of a letter group:
///   `shc` and `sc` on the way to `shch` and `sch`, `tc` on the way to `tch`.
fn other_spellings(word: &str, last: bool) -> Vec<String> {
    let mut spellings = Vec::new();
    let bytes = word.as_bytes();
    let mut yo = String::with_capacity(word.len());
    let mut changed = false;
    let mut i = 0;
    while i < bytes.len() {
        let consonant_before = i > 0 && bytes[i - 1].is_ascii_alphabetic() && !b"aeiouy".contains(&bytes[i - 1]);
        if consonant_before && bytes.get(i + 1) == Some(&b'o') && matches!(bytes[i], b'y' | b'j') {
            yo.push('e');
            changed = true;
            i += 2;
            continue;
        }
        // Byte by byte is safe: only ASCII bytes are ever replaced.
        let len = word[i..].chars().next().map_or(1, char::len_utf8);
        yo.push_str(&word[i..i + len]);
        i += len;
    }
    if changed {
        spellings.push(yo);
    }
    if last && ["shc", "sc", "tc"].iter().any(|partial| word.ends_with(partial)) {
        spellings.push(format!("{word}h"));
    }
    spellings
}

fn form_of(word: &str) -> Form {
    let chars: Vec<char> = word.chars().take(MAX_WORD_CHARS).collect();
    Form::new(&chars, 0)
}

fn forms_of(folded: &str) -> Vec<Form> {
    let mut forms: Vec<_> = folded.split(' ').filter(|word| !word.is_empty()).take(MAX_WORDS).map(form_of).collect();
    // Reserve the most specific prefixes first so that a shorter prefix cannot
    // take the only word that a longer one matches.
    forms.sort_by_key(|form| std::cmp::Reverse(form.len()));
    forms
}

/// The text of an `artist:` or `album:` filter, ready to match.
#[derive(Clone, Debug)]
pub(crate) struct FilterText {
    pub(crate) main: Vec<Form>,
    /// The same words as a transliteration key; empty when the text has no Latin letter.
    pub(crate) key: Vec<Form>,
}

impl FilterText {
    fn new(folded: &str) -> FilterText {
        let latin = folded.chars().any(|c| c.is_ascii_alphabetic());
        FilterText { main: forms_of(folded), key: if latin { forms_of(&key(folded)) } else { Vec::new() } }
    }
}

/// The filters of a query, ready to apply.
#[derive(Clone, Debug, Default)]
pub(crate) struct Filters {
    pub(crate) years: Vec<(u16, u16)>,
    /// Folded genre texts.
    pub(crate) genres: Vec<String>,
    pub(crate) artist: Vec<FilterText>,
    pub(crate) album: Vec<FilterText>,
}

impl Filters {
    pub(crate) fn is_empty(&self) -> bool {
        self.years.is_empty() && self.genres.is_empty() && self.artist.is_empty() && self.album.is_empty()
    }
}

/// Two characters suffice for scripts written without spaces.
/// Shorter readings in other scripts match nearly every song.
fn lyric_reading(text: &str) -> bool {
    let count = text.chars().take(3).count();
    (count == 3 || (count == 2 && text.chars().any(is_solo))) && !text.contains('\n')
}

/// A reading of the free text as one string, for the substring search over lyrics.
#[derive(Clone, Debug)]
pub(crate) struct Needle {
    pub(crate) text: String,
    pub(crate) interpretation: Interpretation,
    pub(crate) weight: u32,
}

/// A parsed query: what the user typed, prepared once and usable for both the name search
/// and the lyric search.
///
/// Words of the form `year:…`, `genre:…`, `artist:…` and `album:…` are [filters](Filter);
/// a value with spaces goes in double quotes (`artist:"tin foxes"`). Everything else,
/// including unknown prefixes, is free text. A filter name with no value yet (`genre:`) is
/// neither: it is reported by [`Query::pending_filters`] so that an interface can show it.
///
/// ```
/// use honeyamp_search::{Filter, FilterField, Query};
///
/// let query = Query::parse("year:1990-1999 quiet water note:x genre:");
/// assert_eq!(query.text(), "quiet water note:x");
/// assert_eq!(query.filters(), [Filter::Year { from: 1990, to: 1999 }]);
/// assert_eq!(query.pending_filters(), [FilterField::Genre]);
/// ```
#[derive(Clone, Debug)]
pub struct Query {
    text: String,
    filters: Vec<Filter>,
    pending: Vec<FilterField>,
    pub(crate) prepared: Filters,
    /// Readings matched against the folded names.
    pub(crate) main: Vec<Variant>,
    /// Readings matched against the transliteration keys of names.
    pub(crate) key: Vec<Variant>,
    pub(crate) needles: Vec<Needle>,
    pub(crate) synced_lyrics_only: bool,
    /// The listener's picks, see [`Query::with_boosts`]: sorted by kind and identifier,
    /// each once, in thousandths.
    pub(crate) boosts: Vec<(Kind, u64, u16)>,
}

impl Query {
    /// Restrict lyric matches to tracks that have timestamps. Name matches are unaffected.
    pub fn with_synced_lyrics_only(mut self, enabled: bool) -> Self {
        self.synced_lyrics_only = enabled;
        self
    }

    /// The query with the listener's picks for it: items they chose from the results of
    /// queries like this one, with a weight from 0 to 1 (values outside are clamped, a
    /// NaN is 0). A pick orders an item within its [`Tier`] and [`Place`], before
    /// popularity; it never lifts an item above a more precise match. An item given twice
    /// keeps the larger weight.
    ///
    /// [`Place`]: crate::Place
    ///
    /// ```
    /// use honeyamp_search::{Kind, Query};
    ///
    /// let query = Query::parse("low").with_boosts([(Kind::Album, 7, 0.5)]);
    /// assert_eq!(query.boost(Kind::Album, 7), 500);
    /// assert_eq!(query.boost(Kind::Album, 8), 0);
    /// ```
    pub fn with_boosts(mut self, boosts: impl IntoIterator<Item = (Kind, u64, f32)>) -> Query {
        self.boosts.extend(boosts.into_iter().map(|(kind, id, weight)| {
            let weight = (weight.clamp(0.0, 1.0) * f32::from(PER_MILLE)) as u16;
            (kind, id, weight)
        }));
        self.boosts.sort_unstable_by(|a, b| (a.0, a.1).cmp(&(b.0, b.1)).then(b.2.cmp(&a.2)));
        self.boosts.dedup_by_key(|(kind, id, _)| (*kind, *id));
        self
    }

    /// The weight of the listener's picks for an item, from 0 to 1000, as
    /// [`Relevance::boost`](crate::Relevance::boost) has it.
    pub fn boost(&self, kind: Kind, id: u64) -> u16 {
        self.boosts.binary_search_by(|probe| (probe.0, probe.1).cmp(&(kind, id))).map_or(0, |at| self.boosts[at].2)
    }

    /// Parses what the user typed. Never fails: text that is not a valid filter is searched
    /// as text, and only the first [`MAX_QUERY_CHARS`] characters are looked at.
    pub fn parse(raw: &str) -> Query {
        Self::parse_inner(raw, false)
    }

    /// Like [Self::parse], with bare years and decades as release filters.
    /// `90s` and `1990s` both require a release between 1990 and 1999.
    /// A number inside a title filter such as `album:"Summer 1997"` stays literal.
    pub fn parse_releases(raw: &str) -> Query {
        Self::parse_inner(raw, true)
    }

    fn parse_inner(raw: &str, release_dates: bool) -> Query {
        let raw = match raw.char_indices().nth(MAX_QUERY_CHARS) {
            Some((end, _)) => &raw[..end],
            None => raw,
        };
        let (text, filters, pending) = split(raw, release_dates);

        let mut prepared = Filters::default();
        for filter in &filters {
            match filter {
                Filter::Year { from, to } => prepared.years.push((*from, *to)),
                Filter::Genre(value) => prepared.genres.push(fold(value)),
                Filter::Artist(value) => prepared.artist.push(FilterText::new(&fold(value))),
                Filter::Album(value) => prepared.album.push(FilterText::new(&fold(value))),
            }
        }

        let typed = fold(&text);
        let mut readings: Vec<(String, Interpretation, u32)> = Vec::new();
        if !typed.is_empty() {
            readings.push((typed.clone(), Interpretation::AsTyped, AS_TYPED));
        }
        // The other layout is read from the raw text: its punctuation keys are letters.
        let converted = other_layouts(&text);
        for reading in converted.into_iter().flatten() {
            let folded = fold(&reading);
            if !folded.is_empty() && readings.iter().all(|known| known.0 != folded) {
                readings.push((folded, Interpretation::OtherLayout, OTHER_LAYOUT));
            }
        }
        let needles = readings
            .iter()
            .filter(|(text, _, _)| lyric_reading(text))
            .map(|(text, interpretation, weight)| Needle {
                text: text.clone(),
                interpretation: *interpretation,
                weight: *weight,
            })
            .collect();
        if let Some(latin) = romanize(&typed)
            && readings.iter().all(|known| known.0 != latin)
        {
            readings.push((latin, Interpretation::Transliterated, ROMANIZED));
        }
        let main = readings
            .iter()
            .filter_map(|(folded, interpretation, weight)| Variant::new(folded, *interpretation, *weight))
            .collect();
        let key = Variant::keyed(&typed).into_iter().collect();
        Query { text, filters, pending, prepared, main, key, needles, synced_lyrics_only: false, boosts: Vec::new() }
    }

    /// Filters whose name was typed without a value yet (`genre:`, `artist:"`), in the
    /// order they were typed. They select nothing until the value comes.
    pub fn pending_filters(&self) -> &[FilterField] {
        &self.pending
    }

    /// The free text of the query as typed, without the filters.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// The filters found in the query, in the order they were typed.
    pub fn filters(&self) -> &[Filter] {
        &self.filters
    }

    /// True when there is nothing to search for: no text and no filter.
    pub fn is_empty(&self) -> bool {
        self.main.is_empty() && self.filters.is_empty()
    }

    /// True when the query has free text; a query of filters alone lists what they select.
    pub fn has_text(&self) -> bool {
        !self.main.is_empty()
    }

    /// Whether any reading is long enough to search for in a lyric line.
    pub fn can_match_lyrics(&self) -> bool {
        self.has_text() && !self.needles.is_empty()
    }

    /// The readings whose words may match the fields of an item. A reading in the other
    /// keyboard layout is a guess at the text and matches by text only.
    fn field_readings(&self) -> impl Iterator<Item = &Atom> {
        self.main.iter().filter(|variant| variant.interpretation != Interpretation::OtherLayout).flat_map(|v| &v.atoms)
    }

    /// Whether a word of the free text matches the release year `year`, as an album
    /// matches by its year without `year:`: `1997` matches 1997, `199` and `1990s` every
    /// year of the 1990s. For showing why a result matched, see
    /// [`MatchedIn::year`](crate::MatchedIn::year).
    ///
    /// ```
    /// use honeyamp_search::Query;
    ///
    /// assert!(Query::parse("quiet 199").matches_year(1994));
    /// assert!(!Query::parse("quiet 19").matches_year(1994));
    /// ```
    pub fn matches_year(&self, year: u16) -> bool {
        self.field_readings().any(|atom| atom.years.is_some_and(|(from, to)| (from..=to).contains(&year)))
    }

    /// Whether a word of the free text matches the genre `genre`, as an album matches by
    /// its genres without `genre:`: a word of three characters and more that begins a word
    /// of the genre, or, of four and more, appears in it. For showing why a result
    /// matched, see [`MatchedIn::genre`](crate::MatchedIn::genre).
    ///
    /// ```
    /// use honeyamp_search::Query;
    ///
    /// assert!(Query::parse("rock").matches_genre("Krautrock"));
    /// assert!(Query::parse("dream").matches_genre("Dream Pop"));
    /// assert!(!Query::parse("op").matches_genre("Dream Pop"));
    /// ```
    pub fn matches_genre(&self, genre: &str) -> bool {
        let genre = fold(genre);
        self.field_readings().any(|atom| field_genre(&genre, &atom.text))
    }

    /// Whether this tag satisfies any explicit `genre:` filter.
    pub fn matches_genre_filter(&self, genre: &str) -> bool {
        let genre = fold(genre);
        self.prepared.genres.iter().any(|wanted| crate::names::genre_matches(&genre, wanted))
    }
}

/// Returns the decoded value and the byte count up to and including the closing quote, if present.
fn quoted_value(input: &str) -> (String, usize) {
    let mut chars = input.char_indices().peekable();
    let mut value = String::new();
    while let Some((at, ch)) = chars.next() {
        if ch == '"' {
            return (value, at + 1);
        }
        if ch == '\\'
            && let Some((_, escaped)) = chars.next_if(|&(_, c)| matches!(c, '\\' | '"'))
        {
            value.push(escaped);
        } else {
            value.push(ch);
        }
    }
    (value, input.len())
}

fn release_date(token: &str) -> Option<Filter> {
    let digits = token.strip_suffix(['s', 'S']).unwrap_or(token);
    if digits.len() == 4 && digits.bytes().all(|b| b.is_ascii_digit()) {
        return FilterField::Year.filter(token);
    }
    let [digit @ b'0'..=b'9', b'0', b's' | b'S'] = token.as_bytes() else { return None };
    let century = if *digit <= b'2' { 2000 } else { 1900 };
    let from = century + u16::from(digit - b'0') * 10;
    Some(Filter::Year { from, to: from + 9 })
}

/// Separates filters from free text, and finds the filters that have no value yet.
fn split(raw: &str, release_dates: bool) -> (String, Vec<Filter>, Vec<FilterField>) {
    let mut text = String::new();
    let mut filters = Vec::new();
    let mut pending = Vec::new();
    let mut rest = raw;
    loop {
        rest = rest.trim_start();
        if rest.is_empty() {
            break;
        }
        let token_end = rest.find(char::is_whitespace).unwrap_or(rest.len());
        let token = &rest[..token_end];
        if release_dates && let Some(filter) = release_date(token) {
            filters.push(filter);
            rest = &rest[token_end..];
            continue;
        }
        let mut consumed = token_end;
        let mut plain = true;
        if let Some((name, value)) = token.split_once(':')
            && let Some(field) = FilterField::parse(name)
        {
            let quoted;
            let value = if value.starts_with('"') {
                let start = name.len() + 2;
                quoted = quoted_value(&rest[start..]);
                consumed = start + quoted.1;
                quoted.0.as_str()
            } else {
                value
            };
            if value.trim().is_empty() {
                // A filter that is still being typed: neither a filter nor text yet.
                plain = false;
                pending.push(field);
            } else if let Some(filter) = field.filter(value) {
                filters.push(filter);
                plain = false;
            } else {
                consumed = token_end;
            }
        }
        if plain {
            if !text.is_empty() {
                text.push(' ');
            }
            text.push_str(&rest[..consumed]);
        }
        rest = &rest[consumed..];
    }
    (text, filters, pending)
}

/// The field a [`Filter`] applies to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FilterField {
    /// `year:`
    Year,
    /// `genre:`
    Genre,
    /// `artist:`
    Artist,
    /// `album:`
    Album,
}

impl FilterField {
    fn parse(name: &str) -> Option<FilterField> {
        [
            ("year", FilterField::Year),
            ("genre", FilterField::Genre),
            ("artist", FilterField::Artist),
            ("album", FilterField::Album),
        ]
        .into_iter()
        .find(|(known, _)| name.eq_ignore_ascii_case(known))
        .map(|(_, field)| field)
    }

    fn filter(self, value: &str) -> Option<Filter> {
        let value = value.trim();
        match self {
            FilterField::Year => parse_years(value).map(|(from, to)| Filter::Year { from, to }),
            _ if fold(value).is_empty() => None,
            FilterField::Genre => Some(Filter::Genre(value.to_string())),
            FilterField::Artist => Some(Filter::Artist(value.to_string())),
            FilterField::Album => Some(Filter::Album(value.to_string())),
        }
    }
}

/// One to four digits as the first or the last year that starts with them: `199` is 1990
/// or 1999.
fn year_bound(digits: &str, last: bool) -> Option<u16> {
    if !(1..=4).contains(&digits.len()) || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let scale = 10u16.pow(4 - digits.len() as u32);
    let first = digits.parse::<u16>().ok()? * scale;
    Some(if last { first + scale - 1 } else { first })
}

fn parse_years(value: &str) -> Option<(u16, u16)> {
    if let Some(decade) = value.strip_suffix(['s', 'S'])
        && decade.len() == 4
    {
        let year = year_bound(decade, false)?;
        return Some((year - year % 10, year - year % 10 + 9));
    }
    let Some((from, to)) = value.split_once('-') else {
        return Some((year_bound(value, false)?, year_bound(value, true)?));
    };
    if from.is_empty() && to.is_empty() {
        return None;
    }
    if from.is_empty() {
        return Some((0, year_bound(to, true)?));
    }
    if to.is_empty() {
        return Some((year_bound(from, false)?, u16::MAX));
    }
    // Either endpoint can still be a prefix, including in a reversed range.
    let first = year_bound(from, false)?.min(year_bound(to, false)?);
    let last = year_bound(from, true)?.max(year_bound(to, true)?);
    Some((first, last))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn readings(query: &Query) -> Vec<(String, Interpretation)> {
        query
            .main
            .iter()
            .map(|variant| {
                let mut atoms: Vec<&Atom> = variant.atoms.iter().collect();
                atoms.sort_by_key(|atom| atom.position);
                let words: Vec<String> =
                    atoms.iter().map(|atom| atom.forms[0].wide.iter().collect::<String>()).collect();
                (words.join(" "), variant.interpretation)
            })
            .collect()
    }

    #[test]
    fn short_lyric_queries_use_folded_characters() {
        for text in ["", "year:2021", "ab", "ау", "夜", "é ", "ab   "] {
            assert!(!Query::parse(text).can_match_lyrics(), "{text}");
        }
        for text in ["abc", "мир", "夜空", "album:autumn 夜空"] {
            assert!(Query::parse(text).can_match_lyrics(), "{text}");
        }
    }

    #[test]
    fn plain_text_has_one_reading_per_layout() {
        let query = Query::parse("Quiet Water");
        assert_eq!(
            readings(&query),
            [
                ("quiet water".to_string(), Interpretation::AsTyped),
                ("йгшуе цфеук".to_string(), Interpretation::OtherLayout)
            ]
        );
        assert_eq!(query.key.len(), 1);
        assert_eq!(query.needles.len(), 2);
        assert!(query.filters().is_empty());
    }

    #[test]
    fn cyrillic_text_is_also_read_as_latin() {
        let query = Query::parse("ыщтшс");
        assert_eq!(
            readings(&query),
            [
                ("ыщтшс".to_string(), Interpretation::AsTyped),
                ("sonic".to_string(), Interpretation::OtherLayout),
                ("yshchtshs".to_string(), Interpretation::Transliterated)
            ]
        );
        assert!(query.key.is_empty(), "a key reading needs Latin letters");
        // Lyrics are searched as typed and in the other layout only.
        assert_eq!(query.needles.len(), 2);
    }

    #[test]
    fn layout_is_converted_before_folding() {
        // `,` is `б` on the Russian layout; folding first would have dropped it.
        let query = Query::parse(",tksq");
        assert_eq!(readings(&query)[1], ("белый".to_string(), Interpretation::OtherLayout));
    }

    #[test]
    fn the_two_russian_layouts_give_two_readings_only_when_they_differ() {
        assert_eq!(Query::parse("ыщтшс нщгер").main.len(), 3);
        // Shift+7 is `?` on one layout and `.` on the other; here `.` reads `/` or `&`.
        let query = Query::parse("ыфде . рщтун");
        let texts: Vec<String> = readings(&query).into_iter().map(|reading| reading.0).collect();
        assert!(texts.contains(&"salt honey".to_string()), "{texts:?}");
        assert!(texts.contains(&"salt and honey".to_string()), "{texts:?}");
    }

    #[test]
    fn filters_are_taken_out_of_the_text() {
        let query = Query::parse("genre:shoegaze quiet YEAR:1997 water artist:\"tin foxes\" album:lanterns");
        assert_eq!(query.text(), "quiet water");
        assert_eq!(
            query.filters(),
            [
                Filter::Genre("shoegaze".into()),
                Filter::Year { from: 1997, to: 1997 },
                Filter::Artist("tin foxes".into()),
                Filter::Album("lanterns".into())
            ]
        );
        assert_eq!(query.prepared.artist[0].main.len(), 2);
        assert!(!query.is_empty() && query.has_text());
    }

    #[test]
    fn quoted_filters_keep_escaped_quotes_and_backslashes() {
        let query = Query::parse(r#"artist:"J \"Sky\" Jones" album:"A\\B\C" year:1997 song"#);
        assert_eq!(query.text(), "song");
        assert_eq!(
            query.filters(),
            [
                Filter::Artist(r#"J "Sky" Jones"#.into()),
                Filter::Album(r"A\B\C".into()),
                Filter::Year { from: 1997, to: 1997 },
            ]
        );
        let partial = Query::parse(r#"artist:"Sky \"North\" \"#);
        assert_eq!(partial.filters(), [Filter::Artist(r#"Sky "North" \"#.into())]);
        assert_eq!(partial.text(), "");
    }

    #[test]
    fn filters_alone_are_a_query() {
        let query = Query::parse("year:1997");
        assert!(!query.is_empty());
        assert!(!query.has_text());
        assert!(query.needles.is_empty());
    }

    #[test]
    fn unknown_or_invalid_filters_are_text() {
        assert_eq!(Query::parse("mood:calm").text(), "mood:calm");
        assert_eq!(Query::parse("year:soon").text(), "year:soon");
        assert_eq!(Query::parse("year:19975").text(), "year:19975");
        assert_eq!(Query::parse("12:30").text(), "12:30");
        assert_eq!(Query::parse(":").text(), ":");
        assert!(Query::parse("mood:calm").filters().is_empty());
    }

    #[test]
    fn a_filter_being_typed_is_not_searched_as_text() {
        let query = Query::parse("water genre:");
        assert_eq!(query.text(), "water");
        assert!(query.filters().is_empty());
        let query = Query::parse("artist:\"tin fo");
        assert_eq!(query.filters(), [Filter::Artist("tin fo".into())]);
        assert_eq!(query.text(), "");
    }

    #[test]
    fn release_dates_leave_quoted_fields_and_regular_search_alone() {
        let text = r#"artist:"The \"Band\" 1997 Live" genre:"dream pop" year:1990-1999 album:"The 90s Tour""#;
        let explicit = Query::parse(text);
        assert_eq!(Query::parse_releases(text).filters(), explicit.filters());
        assert_eq!(Query::parse_releases(r#"album:"1997 90s "#).filters(), [Filter::Album("1997 90s".into())]);
        assert_eq!(Query::parse("1997 90s").text(), "1997 90s");
        assert_eq!(Query::parse_releases("U2 199 4-17 42s 199k").text(), "U2 199 4-17 42s 199k");
        for (text, from) in [
            ("00s", 2000),
            ("10s", 2010),
            ("20S", 2020),
            ("30s", 1930),
            ("90s", 1990),
            ("1990s", 1990),
            ("1920s", 1920),
        ] {
            let query = Query::parse_releases(&format!("post-rock {text}"));
            assert_eq!(query.text(), "post-rock");
            assert_eq!(query.filters(), [Filter::Year { from, to: from + 9 }]);
        }
    }

    #[test]
    fn year_forms() {
        let years = |text: &str| parse_years(text);
        assert_eq!(years("1997"), Some((1997, 1997)));
        assert_eq!(years("1990-1999"), Some((1990, 1999)));
        assert_eq!(years("1999-1990"), Some((1990, 1999)));
        assert_eq!(years("1990s"), Some((1990, 1999)));
        assert_eq!(years("1994s"), Some((1990, 1999)));
        assert_eq!(years("1990-"), Some((1990, u16::MAX)));
        assert_eq!(years("-1999"), Some((0, 1999)));
        // Partly typed years select everything they can still become.
        assert_eq!(years("19"), Some((1900, 1999)));
        assert_eq!(years("199"), Some((1990, 1999)));
        assert_eq!(years("1990-2"), Some((1990, 2999)));
        assert_eq!(years("202-199"), Some((1990, 2029)));
        assert_eq!(years("2024-199"), Some((1990, 2024)));
        assert_eq!(years("199-1995"), Some((1990, 1999)));
        assert_eq!(years("-"), None);
        assert_eq!(years(""), None);
        assert_eq!(years("12345"), None);
        assert_eq!(years("19x7"), None);
        assert_eq!(years("１９９７"), None);
    }

    #[test]
    fn words_that_match_fields() {
        assert_eq!(field_years("1997"), Some((1997, 1997)));
        assert_eq!(field_years("199"), Some((1990, 1999)));
        assert_eq!(field_years("1990s"), Some((1990, 1999)));
        assert_eq!(field_years("2024s"), Some((2020, 2029)));
        for word in ["19", "1", "19975", "199s", "19x7", "ok", "", "s"] {
            assert_eq!(field_years(word), None, "{word}");
        }
        assert!(field_genre("post rock", "post") && field_genre("post rock", "roc"));
        assert!(field_genre("krautrock", "rock"), "inside a word from four letters");
        assert!(!field_genre("krautrock", "roc") && !field_genre("dream pop", "op"));
        assert!(!field_genre("dream pop", "po"), "too short to mean a genre");
        assert!(field_genre("шугейз", "шуг"));
        // The words of a reading carry their years; a key reading has none.
        let query = Query::parse("water 1997");
        let years: Vec<_> = query.main[0].atoms.iter().map(|atom| atom.years).collect();
        assert_eq!(years, [None, Some((1997, 1997))]);
        assert!(query.key[0].atoms.iter().all(|atom| atom.years.is_none()));
    }

    #[test]
    fn empty_and_blank_queries() {
        for raw in ["", "   ", "\t\n", "\u{a0}"] {
            let query = Query::parse(raw);
            assert!(query.is_empty(), "{raw:?}");
            assert!(query.needles.is_empty());
        }
    }

    #[test]
    fn long_queries_are_cut() {
        let query = Query::parse(&"word ".repeat(40));
        assert_eq!(query.main[0].atoms.len(), 1, "repeated words count once");
        // The cut may fall inside a word.
        let query = Query::parse(&"word ".repeat(1000));
        assert_eq!(query.main[0].atoms.len(), 2);
        assert_eq!(query.needles[0].text.chars().count(), MAX_QUERY_CHARS);
        let query = Query::parse(&"x".repeat(10_000));
        assert_eq!(query.main[0].atoms[0].forms[0].len(), MAX_WORD_CHARS);
        let many: String = (0..100).map(|n| format!("w{n} ")).collect();
        assert_eq!(Query::parse(&many).main[0].atoms.len(), MAX_WORDS);
    }

    #[test]
    fn spellings_the_key_cannot_tell() {
        assert_eq!(other_spellings("fyodor", false), ["fedor"]);
        assert_eq!(other_spellings("pjotr", false), ["petr"]);
        assert_eq!(other_spellings("yoko", false), Vec::<String>::new(), "no consonant before");
        assert_eq!(other_spellings("shc", true), ["shch"]);
        assert_eq!(other_spellings("sc", true), ["sch"]);
        assert_eq!(other_spellings("tc", false), Vec::<String>::new(), "only the word being typed");
        assert_eq!(other_spellings("пётр", true), Vec::<String>::new());
        // Both readings of the word are kept next to each other.
        let query = Query::parse("fyodor");
        assert_eq!(query.key[0].atoms[0].forms.len(), 3);
        assert!(query.clone().key[0].lossless == query.key[0].lossless);
    }

    #[test]
    fn need_is_the_union_of_the_words() {
        let query = Query::parse("ab cd");
        let mask = |text: &str| text.chars().fold(0, |mask, c| mask | crate::text::char_bit(c));
        assert_eq!(query.main[0].need, mask("abcd"));
    }
}
