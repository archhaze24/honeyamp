//! Instant search over names and lyrics for honeyamp.
//!
//! The crate searches a music library that lives in memory: albums, artists and tracks by
//! name, lyric lines by content. It is made to be called on every keystroke.
//!
//! # Feeding it
//!
//! The caller owns the library and hands over plain data: [`Item`]s for the names and
//! [`LyricSource`]s for the lyrics, identified by the caller's own numbers.
//! [`SearchEngine::build_names`] and [`SearchEngine::build_lyrics`] turn them into
//! immutable indexes, which [`SearchEngine::set_snapshot`] puts to use together under a
//! new generation number. When the library changes, build new indexes and set them; with
//! four threads, building takes a few tens of milliseconds for the names of 100 000 tracks
//! and a few hundred for their lyrics, on threads of its own while searches go on.
//!
//! # Asking it
//!
//! [`Query::parse`] prepares what the user typed, once. [`SearchEngine::search_names`]
//! returns albums, artists and tracks, [`SearchEngine::search_lyrics`] returns lyric
//! lines; both take a [`Cancel`] handle, which a [`QueryChannel`] per search field hands
//! out so that a newer keystroke stops an older query. Results come in sections (albums,
//! artists, tracks) with a total per section, carry the generation of the snapshot they
//! came from, and say which parts of the original strings matched.
//!
//! A filter over a whole list needs every match rather than the best ones:
//! [`SearchEngine::match_names`] and [`SearchEngine::match_lyric_tracks`] return the
//! identifiers of all matching items and tracks, by the same rules, without ranking them.
//!
//! # What matches
//!
//! Both sides are [folded](fold): case, diacritics and punctuation do not matter. Names
//! match word by word, in any order: by beginnings of words, by initials (`fcbjag` finds
//! "Fake Can Be Just as Good"), inside words, and loosely as scattered letters. A query is
//! also read as if typed on the other keyboard layout (US and Russian), a Latin query finds
//! Cyrillic names by transliteration, and the words of a query that matches nothing are
//! corrected against the library's own vocabulary ([`NameHit::correction`] says to what).
//! A word of digits is a number and matches only the beginning of a number (`202` finds
//! "2020", `2020` never finds "2016/2026"). Without any prefix, a word also matches the
//! year and genres of an album, below the matches of names, and a track whose artist is
//! not its album's matches by that artist; [`MatchedIn`] says where a result matched.
//!
//! # In what order
//!
//! Results come by [`Relevance`]: how precisely they match ([`Tier`]: a whole field, a
//! whole word, a prefix, inside a word, a guess), the same for every field; within a tier
//! the name first ([`Place`]), then the listener's picks ([`Query::with_boosts`]), then
//! popularity, then the finer score of the match. The sections keep a fixed order, except
//! that [`NameResults::ranked_sections`] puts first the section of an item whose own name
//! equals the query (the artist for the artist's whole name, not the albums found through
//! it), or of an item the listener picked often for queries like this one.
//! `year:`, `genre:`, `artist:` and `album:` filter the results, see [`Filter`]. Lyrics
//! match the query's text as a substring of a line.

mod engine;
mod error;
mod fold;
mod hays;
mod layout;
mod lyrics;
mod matching;
mod names;
mod query;
mod rank;
mod text;
mod translit;
mod typo;
mod vocab;

pub use engine::{Cancel, QueryChannel, SearchEngine, SearchOptions, SearchResults};
pub use error::{Cancelled, Error};
pub use fold::fold;
pub use layout::{RussianLayout, us_key};
pub use lyrics::{LyricHit, LyricIndex, LyricMatches, LyricResults, LyricSource, TrackLyrics};
pub use names::{Item, Kind, MatchedIn, NameHit, NameIndex, NameMatches, NameResults, SectionResults};
pub use query::{Filter, FilterField, Interpretation, MAX_QUERY_CHARS, Query, list_readings};
pub use rank::{Place, Relevance, Tier};
