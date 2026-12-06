//! Tag notes: short warnings about an album's tags, for a user who wants to fix them in a
//! tagger.
//!
//! A note never changes what the library does with the files; it only says that the tags
//! are incomplete or contradict each other. Notes are worked out while the model is built,
//! from what the scan read anyway: no file is opened for them. An album whose tags look
//! fine has no notes, and only albums with notes are stored
//! ([`Library::tag_notes`](crate::Library::tag_notes)), so a well-tagged library pays
//! next to nothing for them.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::model::AlbumId;

/// The place of a track on its album: disc and track number. Shown as `1-04`, the way
/// track files are commonly named.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TrackPosition {
    /// Disc number, from 1.
    pub disc: u16,
    /// Track number on the disc.
    pub number: u16,
}

impl fmt::Display for TrackPosition {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}-{:02}", self.disc, self.number)
    }
}

/// One thing that looks wrong in an album's tags.
///
/// The `Display` form is one plain English line that says what is wrong, and how many
/// tracks are affected when it is not all of them: `2 of 12 tracks have no loudness tags`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum TagNote {
    /// An artist credited without a MusicBrainz ID was taken to be the one artist with an
    /// ID that carries the same name, in the same folder or elsewhere in the library. The
    /// album is listed under that artist; the guess is worth a look.
    ArtistMergedByName {
        /// The name as credited.
        name: String,
    },
    /// An artist credited without a MusicBrainz ID shares its name with several artists
    /// that have IDs, so nobody can say which one it is: it is kept as an artist of its
    /// own.
    AmbiguousArtistName {
        /// The name as credited.
        name: String,
    },
    /// Artists credited without a MusicBrainz ID whose names no artist with an ID
    /// carries. One note lists them all: a compilation that is not on MusicBrainz credits
    /// dozens, and a line for each would bury the other notes.
    NoArtistMbid {
        /// The names as credited, ordered by folded name.
        names: Vec<String>,
    },
    /// The album has no MusicBrainz release ID.
    NoAlbumMbid,
    /// No track has a date tag (`DATE`, `ORIGINALDATE`, `ORIGINALYEAR`).
    MissingYear {
        /// The year the folder name gives instead (`YYYY - title`), which is the year
        /// shown.
        folder_year: Option<u16>,
    },
    /// The album has neither a cover file nor a track with an embedded picture.
    MissingCover,
    /// Tracks without any ReplayGain or R128 gain tag: they play without loudness
    /// normalisation.
    MissingLoudness {
        /// Tracks without gain tags.
        tracks: u32,
        /// Tracks of the album.
        total: u32,
    },
    /// The tracks disagree on the album artist (`ALBUMARTIST`), or some of them lack it.
    MixedAlbumArtists {
        /// The different album artists, most frequent first.
        artists: Vec<String>,
        /// Tracks without an album artist tag.
        untagged: u32,
        /// Tracks of the album.
        total: u32,
    },
    /// Track or disc numbers that do not add up.
    InconsistentTrackNumbers {
        /// Positions taken by more than one track.
        duplicates: Vec<TrackPosition>,
        /// Gaps in the numbering of a disc: positions below the disc's highest number
        /// that no track takes. Not listed when a disc's numbers are too sparse to be a
        /// sequence at all.
        missing: Vec<TrackPosition>,
        /// Discs below the highest disc number or the declared disc total that have no
        /// track.
        missing_discs: Vec<u16>,
        /// Tracks without a track number tag (their number may still come from the file
        /// name).
        unnumbered: u32,
        /// Tracks of the album.
        total: u32,
    },
}

/// The notes of one album. [`Library::tag_notes`](crate::Library::tag_notes) holds one
/// for each album that has any.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct AlbumNotes {
    /// The album.
    pub album: AlbumId,
    /// Its notes, never empty.
    pub notes: Vec<TagNote>,
}

/// Lists are cut after this many items in the text of a note.
const LIST_LIMIT: usize = 5;

/// Writes `items` separated by commas, with "and N more" after the first few.
fn write_list<T: fmt::Display>(f: &mut fmt::Formatter<'_>, items: &[T]) -> fmt::Result {
    for (i, item) in items.iter().take(LIST_LIMIT).enumerate() {
        if i > 0 {
            f.write_str(", ")?;
        }
        write!(f, "{item}")?;
    }
    if items.len() > LIST_LIMIT {
        write!(f, " and {} more", items.len() - LIST_LIMIT)?;
    }
    Ok(())
}

/// "N of M tracks have <what>", or a shorter form when all of them do.
fn write_track_count(f: &mut fmt::Formatter<'_>, tracks: u32, total: u32, what: &str) -> fmt::Result {
    match (tracks, total) {
        (1, 1) => write!(f, "The track has {what}"),
        (tracks, total) if tracks == total => write!(f, "All {total} tracks have {what}"),
        (1, total) => write!(f, "1 of {total} tracks has {what}"),
        (tracks, total) => write!(f, "{tracks} of {total} tracks have {what}"),
    }
}

/// Puts the parts of a line together, starting it with a capital letter.
struct Sentence<'a, 'b> {
    f: &'a mut fmt::Formatter<'b>,
    first: bool,
}

impl Sentence<'_, '_> {
    fn part(&mut self, text: fmt::Arguments<'_>) -> fmt::Result {
        let text = text.to_string();
        if self.first {
            self.first = false;
            let mut chars = text.chars();
            if let Some(initial) = chars.next() {
                write!(self.f, "{}{}", initial.to_uppercase(), chars.as_str())?;
            }
            Ok(())
        } else {
            write!(self.f, "; {text}")
        }
    }
}

/// The items of a list as text, for [`Sentence::part`].
struct List<'a, T>(&'a [T]);

impl<T: fmt::Display> fmt::Display for List<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write_list(f, self.0)
    }
}

/// A name in quotes.
struct Quoted<'a>(&'a str);

impl fmt::Display for Quoted<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "\u{201c}{}\u{201d}", self.0)
    }
}

impl fmt::Display for TagNote {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TagNote::ArtistMergedByName { name } => {
                write!(f, "Artist {} has no MusicBrainz ID and was matched to the artist of that name", Quoted(name))
            }
            TagNote::AmbiguousArtistName { name } => write!(
                f,
                "Artist {} has no MusicBrainz ID, and several artists have that name, so it was not matched",
                Quoted(name)
            ),
            TagNote::NoArtistMbid { names } => {
                let quoted: Vec<Quoted<'_>> = names.iter().map(|name| Quoted(name)).collect();
                match quoted.as_slice() {
                    [one] => write!(f, "Artist {one} has no MusicBrainz ID"),
                    more => write!(f, "Artists {} have no MusicBrainz ID", List(more)),
                }
            }
            TagNote::NoAlbumMbid => f.write_str("No MusicBrainz release ID"),
            TagNote::MissingYear { folder_year: Some(year) } => {
                write!(f, "No date tags; the year {year} comes from the folder name")
            }
            TagNote::MissingYear { folder_year: None } => f.write_str("No year in the tags or the folder name"),
            TagNote::MissingCover => f.write_str("No cover: no cover file and no embedded picture"),
            TagNote::MissingLoudness { tracks, total } => write_track_count(f, *tracks, *total, "no loudness tags"),
            TagNote::MixedAlbumArtists { artists, untagged, total } => {
                if artists.len() < 2 {
                    return write_track_count(f, *untagged, *total, "no album artist tag");
                }
                let quoted: Vec<Quoted<'_>> = artists.iter().map(|artist| Quoted(artist)).collect();
                write!(f, "Tracks disagree on the album artist: {}", List(&quoted))?;
                match *untagged {
                    0 => Ok(()),
                    1 => f.write_str("; 1 track has none"),
                    untagged => write!(f, "; {untagged} tracks have none"),
                }
            }
            TagNote::InconsistentTrackNumbers { duplicates, missing, missing_discs, unnumbered, total } => {
                let mut sentence = Sentence { f, first: true };
                match duplicates.as_slice() {
                    [] => {}
                    [one] => sentence.part(format_args!("track {one} appears more than once"))?,
                    more => sentence.part(format_args!("tracks {} appear more than once", List(more)))?,
                }
                match missing.as_slice() {
                    [] => {}
                    [one] => sentence.part(format_args!("track {one} is missing"))?,
                    more => sentence.part(format_args!("tracks {} are missing", List(more)))?,
                }
                match missing_discs.as_slice() {
                    [] => {}
                    [one] => sentence.part(format_args!("disc {one} is missing"))?,
                    more => sentence.part(format_args!("discs {} are missing", List(more)))?,
                }
                match (*unnumbered, *total) {
                    (0, _) => {}
                    (1, 1) => sentence.part(format_args!("the track has no track number tag"))?,
                    (unnumbered, total) if unnumbered == total => {
                        sentence.part(format_args!("no track has a track number tag"))?
                    }
                    (1, total) => sentence.part(format_args!("1 of {total} tracks has no track number tag"))?,
                    (unnumbered, total) => {
                        sentence.part(format_args!("{unnumbered} of {total} tracks have no track number tag"))?
                    }
                }
                Ok(())
            }
        }
    }
}

/// [`TagNote::MissingLoudness`], if any track lacks gain tags.
pub(crate) fn loudness_note(tracks: usize, total: usize) -> Option<TagNote> {
    (tracks > 0).then(|| TagNote::MissingLoudness { tracks: count(tracks), total: count(total) })
}

/// [`TagNote::MixedAlbumArtists`] from each track's `ALBUMARTIST` tag, if they disagree.
/// An album where no track has the tag is not mixed: its artist comes from the track
/// artists.
pub(crate) fn album_artist_note<'a>(tagged: impl Iterator<Item = Option<&'a str>>) -> Option<TagNote> {
    let mut seen: Vec<(&str, u32)> = Vec::new();
    let (mut untagged, mut total) = (0u32, 0u32);
    for value in tagged {
        total += 1;
        match value {
            None => untagged += 1,
            Some(artist) => match seen.iter_mut().find(|(known, _)| *known == artist) {
                Some((_, count)) => *count += 1,
                None => seen.push((artist, 1)),
            },
        }
    }
    if seen.is_empty() || (seen.len() == 1 && untagged == 0) {
        return None;
    }
    seen.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(b.0)));
    let artists = seen.into_iter().map(|(artist, _)| artist.to_string()).collect();
    Some(TagNote::MixedAlbumArtists { artists, untagged, total })
}

/// More missing discs than this means the disc total is not a real count.
const MAX_DISCS: u16 = 50;

/// One track for [`numbering_note`]: its disc, its track number (from the tags or the file
/// name), and whether the tags gave the number.
pub(crate) struct Numbered {
    pub disc: u16,
    pub number: Option<u16>,
    pub tagged: bool,
}

/// [`TagNote::InconsistentTrackNumbers`], if the numbers of an album's tracks do not add
/// up. `disc_count` is the highest disc number or the declared disc total.
pub(crate) fn numbering_note(tracks: &[Numbered], disc_count: u16) -> Option<TagNote> {
    if tracks.is_empty() {
        return None;
    }
    let unnumbered = tracks.iter().filter(|track| !track.tagged).count();
    let mut positions: Vec<TrackPosition> = tracks
        .iter()
        .filter_map(|track| track.number.map(|number| TrackPosition { disc: track.disc, number }))
        .collect();
    positions.sort_unstable();

    let mut duplicates: Vec<TrackPosition> = Vec::new();
    for pair in positions.windows(2) {
        if pair[0] == pair[1] && duplicates.last() != Some(&pair[0]) {
            duplicates.push(pair[0]);
        }
    }
    positions.dedup();

    // Gaps, disc by disc. A disc whose numbers leave more holes than they fill is not
    // numbered as a sequence (or has a stray huge number): listing its holes would only
    // be noise.
    let mut missing: Vec<TrackPosition> = Vec::new();
    for disc_positions in positions.chunk_by(|a, b| a.disc == b.disc) {
        let (Some(first), Some(last)) = (disc_positions.first(), disc_positions.last()) else { continue };
        let present = disc_positions.iter().filter(|position| position.number > 0).count();
        let holes = usize::from(last.number).saturating_sub(present);
        if holes == 0 || holes > present {
            continue;
        }
        let mut taken = disc_positions.iter().map(|position| position.number).peekable();
        for number in 1..=last.number {
            while taken.next_if(|&taken| taken < number).is_some() {}
            if taken.peek() != Some(&number) {
                missing.push(TrackPosition { disc: first.disc, number });
            }
        }
    }

    let mut missing_discs: Vec<u16> = Vec::new();
    if disc_count <= MAX_DISCS {
        let mut discs: Vec<u16> = tracks.iter().map(|track| track.disc).collect();
        discs.sort_unstable();
        discs.dedup();
        missing_discs = (1..=disc_count).filter(|disc| discs.binary_search(disc).is_err()).collect();
    }

    if duplicates.is_empty() && missing.is_empty() && missing_discs.is_empty() && unnumbered == 0 {
        return None;
    }
    Some(TagNote::InconsistentTrackNumbers {
        duplicates,
        missing,
        missing_discs,
        unnumbered: count(unnumbered),
        total: count(tracks.len()),
    })
}

fn count(value: usize) -> u32 {
    u32::try_from(value).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(disc: u16, number: u16) -> TrackPosition {
        TrackPosition { disc, number }
    }

    fn numbered(disc: u16, number: Option<u16>) -> Numbered {
        Numbered { disc, number, tagged: number.is_some() }
    }

    #[test]
    fn loudness_counts_tracks() {
        assert_eq!(loudness_note(0, 12), None);
        let note = loudness_note(2, 12).expect("a note");
        assert_eq!(note, TagNote::MissingLoudness { tracks: 2, total: 12 });
        assert_eq!(note.to_string(), "2 of 12 tracks have no loudness tags");
        assert_eq!(loudness_note(1, 12).expect("a note").to_string(), "1 of 12 tracks has no loudness tags");
        assert_eq!(loudness_note(12, 12).expect("a note").to_string(), "All 12 tracks have no loudness tags");
        assert_eq!(loudness_note(1, 1).expect("a note").to_string(), "The track has no loudness tags");
    }

    #[test]
    fn album_artists_disagree() {
        assert_eq!(album_artist_note([Some("Dusk"), Some("Dusk")].into_iter()), None);
        assert_eq!(album_artist_note([None, None].into_iter()), None, "no tag at all is not a disagreement");

        let note = album_artist_note([Some("Mara"), Some("Dusk"), Some("Dusk"), None].into_iter()).expect("a note");
        assert_eq!(
            note,
            TagNote::MixedAlbumArtists { artists: vec!["Dusk".into(), "Mara".into()], untagged: 1, total: 4 }
        );
        assert_eq!(
            note.to_string(),
            "Tracks disagree on the album artist: \u{201c}Dusk\u{201d}, \u{201c}Mara\u{201d}; 1 track has none"
        );

        let note = album_artist_note([Some("Dusk"), None, None].into_iter()).expect("a note");
        assert_eq!(note.to_string(), "2 of 3 tracks have no album artist tag");
        // Letter case counts: a tagger writes the same value into every track.
        assert!(album_artist_note([Some("Dusk"), Some("DUSK")].into_iter()).is_some());
    }

    #[test]
    fn numbers_that_add_up_give_no_note() {
        let tracks = [numbered(1, Some(1)), numbered(1, Some(2)), numbered(2, Some(1))];
        assert_eq!(numbering_note(&tracks, 2), None);
        assert_eq!(numbering_note(&[], 1), None);
    }

    #[test]
    fn duplicates_gaps_discs_and_untagged_numbers() {
        let mut from_name = numbered(1, Some(5));
        from_name.tagged = false;
        let tracks = [
            numbered(1, Some(1)),
            numbered(1, Some(1)),
            numbered(1, Some(1)),
            numbered(1, Some(3)),
            numbered(1, Some(4)),
            from_name,
            numbered(1, None),
            numbered(3, Some(1)),
        ];
        let note = numbering_note(&tracks, 4).expect("a note");
        assert_eq!(
            note,
            TagNote::InconsistentTrackNumbers {
                duplicates: vec![at(1, 1)],
                missing: vec![at(1, 2)],
                missing_discs: vec![2, 4],
                unnumbered: 2,
                total: 8,
            }
        );
        assert_eq!(
            note.to_string(),
            "Track 1-01 appears more than once; track 1-02 is missing; discs 2, 4 are missing; \
             2 of 8 tracks have no track number tag"
        );
    }

    #[test]
    fn sparse_numbers_are_not_gaps() {
        // A stray number far beyond the album's length is not a hundred missing tracks.
        let tracks = [numbered(1, Some(1)), numbered(1, Some(2)), numbered(1, Some(101))];
        assert_eq!(numbering_note(&tracks, 1), None);
        // A disc total nobody can mean is not a list of missing discs.
        assert_eq!(numbering_note(&[numbered(1, Some(1))], 99), None);
    }

    #[test]
    fn long_lists_are_cut() {
        let tracks: Vec<Numbered> = [1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7].map(|n| numbered(1, Some(n))).into();
        let text = numbering_note(&tracks, 1).expect("a note").to_string();
        assert_eq!(text, "Tracks 1-01, 1-02, 1-03, 1-04, 1-05 and 2 more appear more than once");
        assert_eq!(
            numbering_note(&[numbered(1, None)], 1).expect("a note").to_string(),
            "The track has no track number tag"
        );
        assert_eq!(
            numbering_note(&[numbered(1, None), numbered(1, None)], 1).expect("a note").to_string(),
            "No track has a track number tag"
        );
    }

    #[test]
    fn every_note_reads_as_a_line() {
        let notes = [
            (
                TagNote::ArtistMergedByName { name: "Dusk".into() },
                "Artist \u{201c}Dusk\u{201d} has no MusicBrainz ID and was matched to the artist of that name",
            ),
            (
                TagNote::AmbiguousArtistName { name: "Dusk".into() },
                "Artist \u{201c}Dusk\u{201d} has no MusicBrainz ID, and several artists have that name, so it was not matched",
            ),
            (TagNote::NoArtistMbid { names: vec!["Dusk".into()] }, "Artist \u{201c}Dusk\u{201d} has no MusicBrainz ID"),
            (
                TagNote::NoArtistMbid { names: ["A", "B", "C", "D", "E", "F", "G"].map(String::from).into() },
                "Artists \u{201c}A\u{201d}, \u{201c}B\u{201d}, \u{201c}C\u{201d}, \u{201c}D\u{201d}, \u{201c}E\u{201d} \
                 and 2 more have no MusicBrainz ID",
            ),
            (TagNote::NoAlbumMbid, "No MusicBrainz release ID"),
            (
                TagNote::MissingYear { folder_year: Some(1997) },
                "No date tags; the year 1997 comes from the folder name",
            ),
            (TagNote::MissingYear { folder_year: None }, "No year in the tags or the folder name"),
            (TagNote::MissingCover, "No cover: no cover file and no embedded picture"),
        ];
        for (note, text) in notes {
            assert_eq!(note.to_string(), text);
        }
    }
}
