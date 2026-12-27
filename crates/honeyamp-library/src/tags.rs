//! Reading one audio file: its tags, in one shape for every format, and its audio
//! properties.
//!
//! Vorbis comments, ID3v2 frames and MP4 atoms are read through the
//! format-specific readers of `lofty`, which show raw keys and repeated values exactly as
//! stored. Multi-valued tags are repeated keys in Vorbis comments and NUL-separated values
//! in ID3v2.4; names are never split on punctuation.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::time::Duration;

use lofty::ape::{APE_PICTURE_TYPES, ApeFile, ApeTag};
use lofty::config::ParseOptions;
use lofty::file::AudioFile;
use lofty::flac::FlacFile;
use lofty::id3::v1::{GENRES, Id3v1Tag};
use lofty::id3::v2::{Frame, Id3v2Tag};
use lofty::iff::aiff::AiffFile;
use lofty::iff::wav::WavFile;
use lofty::mp4::{AtomData, AtomIdent, AudioObjectType, Ilst, Mp4Codec, Mp4File};
use lofty::mpeg::MpegFile;
use lofty::ogg::tag::VorbisComments;
use lofty::ogg::{OggPictureStorage, OpusFile, VorbisFile};
use lofty::picture::{Picture, PictureType};
use lofty::tag::Accessor;
use lofty::wavpack::WavPackFile;

use crate::ids::Mbid;
use crate::model::{AudioInfo, Codec, EmbeddedLyrics, EmbeddedPicture, FileFormat, Loudness, PartialDate};
use crate::tag_reader::TagReader;

mod musepack;
mod wavpack;

/// Version of what is read from a file. Raise it whenever reading gives other results for
/// the same file (a tag that is read now and was not before, a value parsed differently):
/// the next scan rereads reachable files and keeps offline tracks until they return.
pub(crate) const READER_VERSION: u32 = 6;

/// Sample rate every Opus stream decodes to, whatever the rate of the encoder's input.
const OPUS_SAMPLE_RATE: u32 = 48_000;

/// Why an audio file could not be read.
#[derive(Debug, thiserror::Error)]
pub(crate) enum ReadError {
    /// The file could not be opened.
    #[error("cannot open the file: {0}")]
    Open(#[source] std::io::Error),
    /// The file is not what its extension says, is damaged, or is only half written.
    #[error("not a readable {codec} file: {message}")]
    Parse { codec: &'static str, message: String },
    /// The tag reader gave up in an unexpected way.
    #[error("the tag reader failed on this file")]
    Panic,
}

/// Everything read from one audio file, independent of its format.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct FileTags {
    pub title: Option<String>,
    /// `ARTIST`: one display string.
    pub artist: Option<String>,
    /// `ARTISTS`: the individual artists.
    pub artists: Vec<String>,
    pub artist_mbids: Vec<Mbid>,
    pub artist_sort: Option<String>,
    pub album: Option<String>,
    pub album_artist: Option<String>,
    pub album_artist_mbids: Vec<Mbid>,
    pub album_artist_sort: Option<String>,
    /// `MUSICBRAINZ_ALBUMID`: the release.
    pub album_mbid: Option<Mbid>,
    pub release_group_mbid: Option<Mbid>,
    /// `MUSICBRAINZ_TRACKID`: the recording.
    pub recording_mbid: Option<Mbid>,
    pub release_track_mbid: Option<Mbid>,
    pub track_number: Option<u16>,
    pub disc_number: Option<u16>,
    pub disc_total: Option<u16>,
    pub date: Option<PartialDate>,
    pub original_date: Option<PartialDate>,
    pub genres: Vec<String>,
    pub loudness: Loudness,
    pub audio: AudioInfo,
    pub flac_signature: Option<[u8; 16]>,
    pub duration_ms: u32,
    pub picture: EmbeddedPicture,
    pub embedded_lyrics: EmbeddedLyrics,
}

impl FileTags {
    /// Tags of a file that has none, with the given audio properties.
    pub(crate) fn empty(audio: AudioInfo) -> FileTags {
        FileTags {
            title: None,
            artist: None,
            artists: Vec::new(),
            artist_mbids: Vec::new(),
            artist_sort: None,
            album: None,
            album_artist: None,
            album_artist_mbids: Vec::new(),
            album_artist_sort: None,
            album_mbid: None,
            release_group_mbid: None,
            recording_mbid: None,
            release_track_mbid: None,
            track_number: None,
            disc_number: None,
            disc_total: None,
            date: None,
            original_date: None,
            genres: Vec::new(),
            loudness: Loudness::default(),
            audio,
            flac_signature: None,
            duration_ms: 0,
            picture: EmbeddedPicture::Unknown,
            embedded_lyrics: EmbeddedLyrics::None,
        }
    }
}

/// A tag the library uses, whatever it is called in a particular format.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Field {
    Lyrics,
    Title,
    Artist,
    Artists,
    ArtistSort,
    Album,
    AlbumArtist,
    AlbumArtistSort,
    TrackNumber,
    DiscNumber,
    DiscTotal,
    Date,
    OriginalDate,
    OriginalYear,
    Genre,
    ArtistIds,
    AlbumArtistIds,
    AlbumId,
    ReleaseGroupId,
    RecordingId,
    ReleaseTrackId,
    ReplayGainTrackGain,
    ReplayGainTrackPeak,
    ReplayGainAlbumGain,
    ReplayGainAlbumPeak,
    R128TrackGain,
    R128AlbumGain,
}

/// Vorbis comment keys, which APE tags share. Compared without regard to ASCII case.
const VORBIS_FIELDS: &[(&str, Field)] = &[
    ("LYRICS", Field::Lyrics),
    ("UNSYNCEDLYRICS", Field::Lyrics),
    ("SYNCEDLYRICS", Field::Lyrics),
    ("UNSYNCED LYRICS", Field::Lyrics),
    ("SYNCED LYRICS", Field::Lyrics),
    ("TITLE", Field::Title),
    ("ARTIST", Field::Artist),
    ("ARTISTS", Field::Artists),
    ("ARTISTSORT", Field::ArtistSort),
    ("ALBUM", Field::Album),
    ("ALBUMARTIST", Field::AlbumArtist),
    ("ALBUM ARTIST", Field::AlbumArtist),
    ("ALBUM_ARTIST", Field::AlbumArtist),
    ("ALBUMARTISTSORT", Field::AlbumArtistSort),
    ("TRACKNUMBER", Field::TrackNumber),
    ("TRACK", Field::TrackNumber),
    ("DISCNUMBER", Field::DiscNumber),
    ("DISC", Field::DiscNumber),
    ("DISCTOTAL", Field::DiscTotal),
    ("TOTALDISCS", Field::DiscTotal),
    ("DATE", Field::Date),
    ("YEAR", Field::Date),
    ("ORIGINALDATE", Field::OriginalDate),
    ("ORIGINALYEAR", Field::OriginalYear),
    ("GENRE", Field::Genre),
    ("MUSICBRAINZ_ARTISTID", Field::ArtistIds),
    ("MUSICBRAINZ_ALBUMARTISTID", Field::AlbumArtistIds),
    ("MUSICBRAINZ_ALBUMID", Field::AlbumId),
    ("MUSICBRAINZ_RELEASEGROUPID", Field::ReleaseGroupId),
    ("MUSICBRAINZ_TRACKID", Field::RecordingId),
    ("MUSICBRAINZ_RELEASETRACKID", Field::ReleaseTrackId),
    ("REPLAYGAIN_TRACK_GAIN", Field::ReplayGainTrackGain),
    ("REPLAYGAIN_TRACK_PEAK", Field::ReplayGainTrackPeak),
    ("REPLAYGAIN_ALBUM_GAIN", Field::ReplayGainAlbumGain),
    ("REPLAYGAIN_ALBUM_PEAK", Field::ReplayGainAlbumPeak),
    ("R128_TRACK_GAIN", Field::R128TrackGain),
    ("R128_ALBUM_GAIN", Field::R128AlbumGain),
];

/// ID3v2 text frames.
const ID3_TEXT_FIELDS: &[(&str, Field)] = &[
    ("TIT2", Field::Title),
    ("TPE1", Field::Artist),
    ("TPE2", Field::AlbumArtist),
    ("TALB", Field::Album),
    ("TRCK", Field::TrackNumber),
    ("TPOS", Field::DiscNumber),
    ("TCON", Field::Genre),
    ("TSOP", Field::ArtistSort),
    ("TSO2", Field::AlbumArtistSort),
    ("TDRC", Field::Date),
    ("TYER", Field::Date),
    ("TDOR", Field::OriginalDate),
    ("TORY", Field::OriginalYear),
];

/// Descriptions of ID3v2 `TXXX` frames, as Picard writes them. Compared without regard to
/// ASCII case.
const ID3_USER_FIELDS: &[(&str, Field)] = &[
    ("LYRICS", Field::Lyrics),
    ("UNSYNCEDLYRICS", Field::Lyrics),
    ("SYNCEDLYRICS", Field::Lyrics),
    ("UNSYNCED LYRICS", Field::Lyrics),
    ("SYNCED LYRICS", Field::Lyrics),
    ("ARTISTS", Field::Artists),
    ("ALBUMARTISTSORT", Field::AlbumArtistSort),
    ("originalyear", Field::OriginalYear),
    ("MusicBrainz Artist Id", Field::ArtistIds),
    ("MusicBrainz Album Artist Id", Field::AlbumArtistIds),
    ("MusicBrainz Album Id", Field::AlbumId),
    ("MusicBrainz Release Group Id", Field::ReleaseGroupId),
    ("MusicBrainz Release Track Id", Field::ReleaseTrackId),
    ("REPLAYGAIN_TRACK_GAIN", Field::ReplayGainTrackGain),
    ("REPLAYGAIN_TRACK_PEAK", Field::ReplayGainTrackPeak),
    ("REPLAYGAIN_ALBUM_GAIN", Field::ReplayGainAlbumGain),
    ("REPLAYGAIN_ALBUM_PEAK", Field::ReplayGainAlbumPeak),
];

const MP4_TEXT_FIELDS: &[(&[u8; 4], Field)] = &[
    (b"\xa9lyr", Field::Lyrics),
    (b"\xa9nam", Field::Title),
    (b"\xa9ART", Field::Artist),
    (b"aART", Field::AlbumArtist),
    (b"\xa9alb", Field::Album),
    (b"soar", Field::ArtistSort),
    (b"soaa", Field::AlbumArtistSort),
    (b"\xa9day", Field::Date),
    (b"\xa9gen", Field::Genre),
];

const RIFF_INFO_FIELDS: &[(&str, Field)] = &[
    ("INAM", Field::Title),
    ("IART", Field::Artist),
    ("IPRD", Field::Album),
    ("ICRD", Field::Date),
    ("IGNR", Field::Genre),
    ("ITRK", Field::TrackNumber),
    ("IPRT", Field::TrackNumber),
];

/// Owner of the ID3v2 `UFID` frame that holds the MusicBrainz recording ID.
const MUSICBRAINZ_UFID_OWNER: &str = "http://musicbrainz.org";

fn lookup(table: &[(&str, Field)], key: &str) -> Option<Field> {
    table.iter().find(|(name, _)| name.eq_ignore_ascii_case(key)).map(|&(_, field)| field)
}

/// Parses `7` or `7/12` into the number and the total after the slash.
pub(crate) fn parse_number_pair(value: &str) -> (Option<u16>, Option<u16>) {
    let mut parts = value.splitn(2, '/');
    let number = parts.next().and_then(|n| n.trim().parse().ok());
    let total = parts.next().and_then(|n| n.trim().parse().ok());
    (number, total)
}

/// Parses a `REPLAYGAIN_*_GAIN` value such as `-6.92 dB`.
pub(crate) fn parse_replaygain_db(value: &str) -> Option<f32> {
    let value = value.trim();
    let number = match value.len().checked_sub(2).and_then(|at| value.split_at_checked(at)) {
        Some((number, unit)) if unit.eq_ignore_ascii_case("db") => number.trim_end(),
        _ => value,
    };
    number.parse::<f32>().ok().filter(|gain| gain.is_finite())
}

/// Parses a `REPLAYGAIN_*_PEAK` value: a non-negative linear amplitude.
pub(crate) fn parse_peak(value: &str) -> Option<f32> {
    value.trim().parse::<f32>().ok().filter(|peak| peak.is_finite() && *peak >= 0.0)
}

/// Parses an `R128_*_GAIN` value: a Q7.8 integer, so `-1766` is -6.9 dB.
pub(crate) fn parse_r128(value: &str) -> Option<i16> {
    value.trim().parse::<i32>().ok().and_then(|gain| i16::try_from(gain).ok())
}

/// Resolves the numeric genre references of ID3 (`17`, `(17)`, `(RX)`, `(CR)`) to names.
fn id3_genre(value: &str) -> &str {
    let inner = value.strip_prefix('(').and_then(|v| v.strip_suffix(')')).unwrap_or(value);
    match inner {
        "RX" => "Remix",
        "CR" => "Cover",
        _ if !inner.is_empty() && inner.bytes().all(|b| b.is_ascii_digit()) => {
            inner.parse::<usize>().ok().and_then(|index| GENRES.get(index)).copied().unwrap_or(value)
        }
        _ => value,
    }
}

fn set_first(slot: &mut Option<String>, value: &str) {
    if slot.is_none() {
        *slot = Some(value.to_string());
    }
}

fn set_first_parsed<T>(slot: &mut Option<T>, parsed: Option<T>) {
    if slot.is_none() {
        *slot = parsed;
    }
}

/// Collects the tags of one container (Vorbis comments, ID3v2, APE or ID3v1).
struct TagSet {
    tags: FileTags,
    original_year: Option<PartialDate>,
    has_picture: bool,
    lyrics: crate::lrc::LocalLyrics,
}

impl TagSet {
    fn new(audio: AudioInfo) -> TagSet {
        TagSet { tags: FileTags::empty(audio), original_year: None, has_picture: false, lyrics: Default::default() }
    }

    fn consider_lyrics(&mut self, value: crate::lrc::LocalLyrics) {
        let kind = if value.timed {
            EmbeddedLyrics::Synced
        } else if !value.lyrics.lines.is_empty() {
            EmbeddedLyrics::Plain
        } else {
            EmbeddedLyrics::None
        };
        if kind > self.tags.embedded_lyrics {
            self.tags.embedded_lyrics = kind;
            self.lyrics = value;
        }
    }

    /// Adds one value. Single-valued fields keep the first usable value; multi-valued ones
    /// collect every value in file order.
    fn push(&mut self, field: Field, value: &str) {
        let value = value.trim();
        if value.is_empty() {
            return;
        }
        let tags = &mut self.tags;
        match field {
            Field::Lyrics => self.consider_lyrics(crate::lrc::LocalLyrics::parse(value)),
            Field::Title => set_first(&mut tags.title, value),
            Field::Artist => set_first(&mut tags.artist, value),
            Field::Artists => tags.artists.push(value.to_string()),
            Field::ArtistSort => set_first(&mut tags.artist_sort, value),
            Field::Album => set_first(&mut tags.album, value),
            Field::AlbumArtist => set_first(&mut tags.album_artist, value),
            Field::AlbumArtistSort => set_first(&mut tags.album_artist_sort, value),
            Field::TrackNumber => set_first_parsed(&mut tags.track_number, parse_number_pair(value).0),
            Field::DiscNumber => {
                let (number, total) = parse_number_pair(value);
                set_first_parsed(&mut tags.disc_number, number);
                set_first_parsed(&mut tags.disc_total, total);
            }
            Field::DiscTotal => {
                if let Some(total) = parse_number_pair(value).0 {
                    tags.disc_total = Some(total);
                }
            }
            Field::Date => set_first_parsed(&mut tags.date, PartialDate::parse(value)),
            Field::OriginalDate => set_first_parsed(&mut tags.original_date, PartialDate::parse(value)),
            Field::OriginalYear => set_first_parsed(&mut self.original_year, PartialDate::parse(value)),
            Field::Genre => {
                if !tags.genres.iter().any(|genre| genre == value) {
                    tags.genres.push(value.to_string());
                }
            }
            Field::ArtistIds => tags.artist_mbids.extend(Mbid::parse_all(value)),
            Field::AlbumArtistIds => tags.album_artist_mbids.extend(Mbid::parse_all(value)),
            Field::AlbumId => set_first_parsed(&mut tags.album_mbid, Mbid::parse(value)),
            Field::ReleaseGroupId => set_first_parsed(&mut tags.release_group_mbid, Mbid::parse(value)),
            Field::RecordingId => set_first_parsed(&mut tags.recording_mbid, Mbid::parse(value)),
            Field::ReleaseTrackId => set_first_parsed(&mut tags.release_track_mbid, Mbid::parse(value)),
            Field::ReplayGainTrackGain => {
                set_first_parsed(&mut tags.loudness.replaygain_track_gain_db, parse_replaygain_db(value));
            }
            Field::ReplayGainTrackPeak => set_first_parsed(&mut tags.loudness.replaygain_track_peak, parse_peak(value)),
            Field::ReplayGainAlbumGain => {
                set_first_parsed(&mut tags.loudness.replaygain_album_gain_db, parse_replaygain_db(value));
            }
            Field::ReplayGainAlbumPeak => set_first_parsed(&mut tags.loudness.replaygain_album_peak, parse_peak(value)),
            Field::R128TrackGain => set_first_parsed(&mut tags.loudness.r128_track_gain_q8, parse_r128(value)),
            Field::R128AlbumGain => set_first_parsed(&mut tags.loudness.r128_album_gain_q8, parse_r128(value)),
        }
    }

    fn push_vorbis(&mut self, comments: &VorbisComments) {
        for (key, value) in comments.items() {
            if let Some(field) = lookup(VORBIS_FIELDS, key) {
                self.push(field, value);
            }
        }
        self.has_picture |= !comments.pictures().is_empty();
    }

    fn push_id3v2(&mut self, tag: &Id3v2Tag) {
        for frame in tag {
            match frame {
                Frame::UnsynchronizedText(text) => self.push(Field::Lyrics, &text.content),
                Frame::Binary(binary) if frame.id_str() == "SYLT" => {
                    use lofty::id3::v2::{SyncTextContentType, SynchronizedTextFrame, TimestampFormat};
                    if let Ok(sync) = SynchronizedTextFrame::parse(&binary.data, frame.flags())
                        && sync.content_type == SyncTextContentType::Lyrics
                        && sync.timestamp_format == TimestampFormat::MS
                        && !sync.content.is_empty()
                    {
                        let mut lines: Vec<_> = sync
                            .content
                            .into_iter()
                            .map(|(time_ms, text)| crate::lrc::LrcLine { time_ms, text: text.trim().to_owned() })
                            .collect();
                        lines.sort_by_key(|line| line.time_ms);
                        self.consider_lyrics(crate::lrc::LocalLyrics {
                            timed: true,
                            lyrics: crate::lrc::Lrc { lines, ..Default::default() },
                        });
                    }
                }
                Frame::Text(text) => {
                    let Some(field) = lookup(ID3_TEXT_FIELDS, frame.id_str()) else { continue };
                    for value in text.value.split('\0') {
                        self.push(field, if field == Field::Genre { id3_genre(value.trim()) } else { value });
                    }
                }
                Frame::UserText(text) => {
                    let Some(field) = lookup(ID3_USER_FIELDS, &text.description) else { continue };
                    text.content.split('\0').for_each(|value| self.push(field, value));
                }
                Frame::Timestamp(stamp) => {
                    let field = match frame.id_str() {
                        "TDRC" => Field::Date,
                        "TDOR" => Field::OriginalDate,
                        _ => continue,
                    };
                    self.push(field, &stamp.timestamp.to_string());
                }
                Frame::UniqueFileIdentifier(ufid) if ufid.owner == MUSICBRAINZ_UFID_OWNER => {
                    self.push(Field::RecordingId, &String::from_utf8_lossy(&ufid.identifier));
                }
                Frame::Picture(_) => self.has_picture = true,
                _ => {}
            }
        }
    }

    fn push_ilst(&mut self, tag: &Ilst) {
        let number = |value: Option<u32>| value.and_then(|n| u16::try_from(n).ok()).filter(|&n| n != 0);
        self.tags.track_number = number(tag.track());
        self.tags.disc_number = number(tag.disk());
        self.tags.disc_total = number(tag.disk_total());
        let mut atom_artists = Vec::new();
        for atom in tag {
            let field = match atom.ident() {
                AtomIdent::Fourcc(code) => {
                    MP4_TEXT_FIELDS.iter().find(|(key, _)| **key == *code).map(|&(_, field)| field)
                }
                AtomIdent::Freeform { mean, name } if mean.eq_ignore_ascii_case("com.apple.iTunes") => {
                    match name.as_ref() {
                        name if name.eq_ignore_ascii_case("MusicBrainz Track Id") => Some(Field::RecordingId),
                        name if name.eq_ignore_ascii_case("originaldate") => Some(Field::OriginalDate),
                        name => lookup(ID3_USER_FIELDS, name),
                    }
                }
                _ => None,
            };
            let Some(field) = field else { continue };
            for data in atom.data() {
                if let AtomData::UTF8(value) | AtomData::UTF16(value) = data {
                    for value in value.split('\0') {
                        self.push(field, value);
                        if field == Field::Artist && !value.trim().is_empty() {
                            atom_artists.push(value.trim().to_owned());
                        }
                    }
                }
            }
        }
        if self.tags.artists.is_empty() && atom_artists.len() > 1 {
            self.tags.artists = atom_artists;
        }
    }

    fn read_id3v2(&mut self, tag: Option<&Id3v2Tag>, read_pictures: bool) -> Vec<Picture> {
        let Some(tag) = tag else { return Vec::new() };
        self.push_id3v2(tag);
        if !read_pictures {
            return Vec::new();
        }
        tag.into_iter()
            .filter_map(|frame| match frame {
                Frame::Picture(picture) => Some(picture.picture.clone().into_owned()),
                _ => None,
            })
            .collect()
    }

    fn push_ape(&mut self, tag: &ApeTag) {
        for item in tag {
            let Some(field) = lookup(VORBIS_FIELDS, item.key()) else { continue };
            if let Some(values) = item.text_values() {
                values.for_each(|value| self.push(field, value));
            }
        }
    }

    fn push_id3v1(&mut self, tag: &Id3v1Tag) {
        let mut text = |field, value: &Option<String>| {
            if let Some(value) = value {
                self.push(field, value);
            }
        };
        text(Field::Title, &tag.title);
        text(Field::Artist, &tag.artist);
        text(Field::Album, &tag.album);
        if let Some(year) = tag.year {
            self.push(Field::Date, &format!("{year:04}"));
        }
        if let Some(number) = tag.track_number {
            self.push(Field::TrackNumber, &number.to_string());
        }
        if let Some(genre) = tag.genre.and_then(|index| GENRES.get(usize::from(index))) {
            self.push(Field::Genre, genre);
        }
    }

    /// Takes from `other` every field this set has no value for. Used when a file carries
    /// several tag containers: the preferred one wins field by field.
    fn fill_missing_from(&mut self, other: TagSet) {
        fn fill<T>(slot: &mut Option<T>, other: Option<T>) {
            if slot.is_none() {
                *slot = other;
            }
        }
        fn fill_list<T>(list: &mut Vec<T>, other: Vec<T>) {
            if list.is_empty() {
                *list = other;
            }
        }
        self.consider_lyrics(other.lyrics);
        let (tags, from) = (&mut self.tags, other.tags);
        fill(&mut tags.title, from.title);
        fill(&mut tags.artist, from.artist);
        fill_list(&mut tags.artists, from.artists);
        fill_list(&mut tags.artist_mbids, from.artist_mbids);
        fill(&mut tags.artist_sort, from.artist_sort);
        fill(&mut tags.album, from.album);
        fill(&mut tags.album_artist, from.album_artist);
        fill_list(&mut tags.album_artist_mbids, from.album_artist_mbids);
        fill(&mut tags.album_artist_sort, from.album_artist_sort);
        fill(&mut tags.album_mbid, from.album_mbid);
        fill(&mut tags.release_group_mbid, from.release_group_mbid);
        fill(&mut tags.recording_mbid, from.recording_mbid);
        fill(&mut tags.release_track_mbid, from.release_track_mbid);
        fill(&mut tags.track_number, from.track_number);
        fill(&mut tags.disc_number, from.disc_number);
        fill(&mut tags.disc_total, from.disc_total);
        fill(&mut tags.date, from.date);
        fill(&mut tags.original_date, from.original_date);
        fill_list(&mut tags.genres, from.genres);
        let (loudness, other_loudness) = (&mut tags.loudness, from.loudness);
        fill(&mut loudness.replaygain_track_gain_db, other_loudness.replaygain_track_gain_db);
        fill(&mut loudness.replaygain_track_peak, other_loudness.replaygain_track_peak);
        fill(&mut loudness.replaygain_album_gain_db, other_loudness.replaygain_album_gain_db);
        fill(&mut loudness.replaygain_album_peak, other_loudness.replaygain_album_peak);
        fill(&mut loudness.r128_track_gain_q8, other_loudness.r128_track_gain_q8);
        fill(&mut loudness.r128_album_gain_q8, other_loudness.r128_album_gain_q8);
        fill(&mut self.original_year, other.original_year);
        self.has_picture |= other.has_picture;
    }

    fn finish(mut self, duration: Duration, pictures_were_read: bool) -> FileTags {
        if self.tags.original_date.is_none() {
            self.tags.original_date = self.original_year;
        }
        self.tags.duration_ms = u32::try_from(duration.as_millis()).unwrap_or(u32::MAX);
        self.tags.picture = match (pictures_were_read, self.has_picture) {
            (false, _) => EmbeddedPicture::Unknown,
            (true, false) => EmbeddedPicture::Absent,
            (true, true) => EmbeddedPicture::Present,
        };
        self.tags
    }
}

/// What a format-specific reader yields: the tags, the stream's duration and the embedded
/// pictures (empty unless they were asked for).
struct Parsed {
    set: TagSet,
    duration: Duration,
    pictures: Vec<Picture>,
}

fn parse_ape_tags(
    audio: AudioInfo,
    duration: Duration,
    ape: Option<&ApeTag>,
    id3v2: Option<&Id3v2Tag>,
    id3v1: Option<&Id3v1Tag>,
) -> Parsed {
    let mut set = TagSet::new(audio);
    let mut pictures = Vec::new();
    if let Some(tag) = ape {
        set.push_ape(tag);
        // APEv2 stores cover art as binary items. Converting to a generic Tag leaves those behind.
        pictures.extend(tag.into_iter().filter_map(|item| {
            let key = APE_PICTURE_TYPES.iter().find(|key| key.eq_ignore_ascii_case(item.key()))?;
            Picture::from_ape_bytes(key, item.value().binary()?).ok()
        }));
        set.has_picture = !pictures.is_empty();
    }
    if let Some(tag) = id3v2 {
        let mut fallback = TagSet::new(audio);
        pictures.extend(fallback.read_id3v2(Some(tag), true));
        set.fill_missing_from(fallback);
    }
    if let Some(tag) = id3v1 {
        let mut fallback = TagSet::new(audio);
        fallback.push_id3v1(tag);
        set.fill_missing_from(fallback);
    }
    Parsed { set, duration, pictures }
}

fn parse_opus(reader: &mut TagReader<File>, options: ParseOptions) -> Result<Parsed, lofty::error::FileParseError> {
    let file = OpusFile::read_from(reader, options)?;
    let properties = file.properties();
    let audio = AudioInfo {
        codec: Codec::Opus,
        sample_rate: OPUS_SAMPLE_RATE,
        bit_depth: None,
        bitrate_kbps: properties.audio_bitrate(),
        channels: properties.channels(),
    };
    let mut set = TagSet::new(audio);
    // The header stores the gain as Q7.8; the reader hands it out divided by 256.
    let header_gain = (properties.output_gain_db() * 256.0).round();
    set.tags.loudness.opus_header_gain_q8 = Some(header_gain.clamp(f32::from(i16::MIN), f32::from(i16::MAX)) as i16);
    let comments = file.vorbis_comments();
    set.push_vorbis(comments);
    let pictures = comments.pictures().iter().map(|(picture, _)| picture.clone()).collect();
    Ok(Parsed { set, duration: properties.duration(), pictures })
}

fn ogg_codec(reader: &mut TagReader<File>) -> Result<Codec, ReadError> {
    let error = |message| ReadError::Parse { codec: FileFormat::Ogg.name(), message };
    let mut header = [0; 27];
    reader.read_exact(&mut header).map_err(|e| error(e.to_string()))?;
    let segments = usize::from(header[26]);
    if &header[..5] != b"OggS\0" || header[5] & 0x03 != 0x02 || segments == 0 {
        return Err(error("expected an Ogg beginning-of-stream page".into()));
    }

    // The first packet starts after the page's lacing table.
    let mut lacing = [0; 255];
    reader.read_exact(&mut lacing[..segments]).map_err(|e| error(e.to_string()))?;
    let mut packet = [0; 8];
    let prefix = &mut packet[..usize::from(lacing[0]).min(8)];
    reader.read_exact(prefix).map_err(|e| error(e.to_string()))?;
    reader.seek(SeekFrom::Start(0)).map_err(|e| error(e.to_string()))?;
    if prefix == b"OpusHead" {
        Ok(Codec::Opus)
    } else if prefix.starts_with(b"\x01vorbis") {
        Ok(Codec::Vorbis)
    } else {
        Err(error("expected Opus or Vorbis audio".into()))
    }
}

fn parse(path: &Path, format: FileFormat, read_pictures: bool) -> Result<Parsed, ReadError> {
    let file = File::open(path).map_err(ReadError::Open)?;
    parse_open(file, format, read_pictures)
}

fn parse_open(file: File, format: FileFormat, read_pictures: bool) -> Result<Parsed, ReadError> {
    let mut reader = TagReader::new(file);
    let options = ParseOptions::new().read_properties(true).read_cover_art(read_pictures);
    let parse_file_error =
        |error: lofty::error::FileParseError| ReadError::Parse { codec: format.name(), message: error.to_string() };

    match format {
        FileFormat::Opus => parse_opus(&mut reader, options).map_err(parse_file_error),
        FileFormat::Caf => {
            let parse_caf_error = |message| ReadError::Parse { codec: format.name(), message };
            let caf = crate::caf::read(&mut reader).map_err(parse_caf_error)?;
            let codec = match &caf.format {
                b"lpcm" => Codec::Caf,
                b"alac" => Codec::Alac,
                b"aac " => Codec::Aac,
                _ => return Err(parse_caf_error("expected linear PCM, AAC or Apple Lossless audio".into())),
            };
            if caf.channels > 2 {
                return Err(parse_caf_error("only mono and stereo CAF audio are supported".into()));
            }
            let audio = AudioInfo {
                codec,
                sample_rate: caf.sample_rate,
                bit_depth: caf.bit_depth(),
                bitrate_kbps: caf.bitrate_kbps(),
                channels: caf.channels as u8,
            };
            let duration = caf.duration();
            let mut set = TagSet::new(audio);
            for (key, value) in caf.info {
                let field = if key.eq_ignore_ascii_case("track number") {
                    Some(Field::TrackNumber)
                } else {
                    lookup(VORBIS_FIELDS, &key)
                };
                if let Some(field) = field {
                    set.push(field, &value);
                }
            }
            Ok(Parsed { set, duration, pictures: Vec::new() })
        }
        FileFormat::Musepack => musepack::parse(&mut reader, options),
        FileFormat::WavPack => {
            let file = WavPackFile::read_from(&mut reader, options).map_err(parse_file_error)?;
            let properties = file.properties();
            let audio = AudioInfo {
                codec: Codec::WavPack,
                sample_rate: properties.sample_rate(),
                bit_depth: Some(properties.bit_depth()).filter(|&bits| bits > 0),
                bitrate_kbps: properties.audio_bitrate(),
                channels: match properties.channels() {
                    0 => wavpack::channels(&mut reader).unwrap_or_default(),
                    count => u8::try_from(count).unwrap_or_default(),
                },
            };
            Ok(parse_ape_tags(audio, properties.duration(), file.ape(), None, file.id3v1()))
        }
        FileFormat::Ape => {
            let file = ApeFile::read_from(&mut reader, options).map_err(parse_file_error)?;
            let properties = file.properties();
            let audio = AudioInfo {
                codec: Codec::Ape,
                sample_rate: properties.sample_rate(),
                bit_depth: Some(properties.bit_depth()).filter(|&bits| bits > 0),
                bitrate_kbps: properties.bitrate(),
                channels: properties.channels(),
            };
            Ok(parse_ape_tags(audio, properties.duration(), file.ape(), None, file.id3v1()))
        }
        FileFormat::Flac => {
            let file = FlacFile::read_from(&mut reader, options).map_err(parse_file_error)?;
            let properties = file.properties();
            let audio = AudioInfo {
                codec: Codec::Flac,
                sample_rate: properties.sample_rate(),
                bit_depth: Some(properties.bit_depth()).filter(|&bits| bits > 0),
                bitrate_kbps: properties.audio_bitrate(),
                channels: properties.channels(),
            };
            let mut set = TagSet::new(audio);
            let signature = properties.signature();
            set.tags.flac_signature = (signature != 0).then(|| signature.to_be_bytes());
            let mut pictures: Vec<Picture> = file.pictures().iter().map(|(picture, _)| picture.clone()).collect();
            if let Some(comments) = file.vorbis_comments() {
                set.push_vorbis(comments);
                pictures.extend(comments.pictures().iter().map(|(picture, _)| picture.clone()));
            }
            set.has_picture |= !pictures.is_empty();
            Ok(Parsed { set, duration: properties.duration(), pictures })
        }
        FileFormat::Mp3 => {
            let file = MpegFile::read_from(&mut reader, options).map_err(parse_file_error)?;
            let properties = file.properties();
            let audio = AudioInfo {
                codec: Codec::Mp3,
                sample_rate: properties.sample_rate(),
                bit_depth: None,
                bitrate_kbps: properties.audio_bitrate(),
                channels: properties.channels(),
            };
            let mut set = TagSet::new(audio);
            let pictures = set.read_id3v2(file.id3v2(), read_pictures);
            if let Some(tag) = file.ape() {
                let mut ape = TagSet::new(audio);
                ape.push_ape(tag);
                set.fill_missing_from(ape);
            }
            if let Some(tag) = file.id3v1() {
                let mut v1 = TagSet::new(audio);
                v1.push_id3v1(tag);
                set.fill_missing_from(v1);
            }
            Ok(Parsed { set, duration: properties.duration(), pictures })
        }
        FileFormat::Mp4 => {
            let file = Mp4File::read_from(&mut reader, options).map_err(parse_file_error)?;
            let properties = file.properties();
            let codec = match properties.codec() {
                Some(Mp4Codec::AAC) if properties.audio_object_type() == Some(AudioObjectType::AacLowComplexity) => {
                    Codec::Aac
                }
                Some(Mp4Codec::ALAC) => Codec::Alac,
                _ => {
                    return Err(ReadError::Parse {
                        codec: format.name(),
                        message: "expected AAC-LC or ALAC audio".into(),
                    });
                }
            };
            let audio = AudioInfo {
                codec,
                sample_rate: properties.sample_rate().unwrap_or_default(),
                bit_depth: properties.bit_depth().filter(|&bits| codec == Codec::Alac && bits > 0),
                bitrate_kbps: properties.audio_bitrate().unwrap_or_default(),
                channels: properties.channels().unwrap_or_default(),
            };
            let mut set = TagSet::new(audio);
            let mut pictures = Vec::new();
            if let Some(tag) = file.ilst() {
                set.push_ilst(tag);
                pictures.extend(tag.pictures().into_iter().flatten().cloned());
            }
            set.has_picture = !pictures.is_empty();
            Ok(Parsed { set, duration: properties.duration(), pictures })
        }
        FileFormat::Wav => {
            let file = WavFile::read_from(&mut reader, options).map_err(parse_file_error)?;
            let properties = file.properties();
            let audio = AudioInfo {
                codec: Codec::Wav,
                sample_rate: properties.sample_rate(),
                bit_depth: Some(properties.bit_depth()).filter(|&bits| bits > 0),
                bitrate_kbps: properties.bitrate(),
                channels: properties.channels(),
            };
            let mut set = TagSet::new(audio);
            let pictures = set.read_id3v2(file.id3v2(), read_pictures);
            if let Some(tag) = file.riff_info() {
                let mut info = TagSet::new(audio);
                for &(key, field) in RIFF_INFO_FIELDS {
                    if let Some(value) = tag.get(key) {
                        info.push(field, value);
                    }
                }
                set.fill_missing_from(info);
            }
            Ok(Parsed { set, duration: properties.duration(), pictures })
        }
        FileFormat::Aiff => {
            let file = AiffFile::read_from(&mut reader, options).map_err(parse_file_error)?;
            let properties = file.properties();
            let audio = AudioInfo {
                codec: Codec::Aiff,
                sample_rate: properties.sample_rate(),
                bit_depth: u8::try_from(properties.sample_size()).ok().filter(|&bits| bits > 0),
                bitrate_kbps: properties.audio_bitrate(),
                channels: u8::try_from(properties.channels()).unwrap_or_default(),
            };
            let mut set = TagSet::new(audio);
            let pictures = set.read_id3v2(file.id3v2(), read_pictures);
            Ok(Parsed { set, duration: properties.duration(), pictures })
        }
        FileFormat::Ogg => {
            if ogg_codec(&mut reader)? == Codec::Opus {
                return parse_opus(&mut reader, options).map_err(parse_file_error);
            }
            let file = VorbisFile::read_from(&mut reader, options).map_err(parse_file_error)?;
            let properties = file.properties();
            let audio = AudioInfo {
                codec: Codec::Vorbis,
                sample_rate: properties.sample_rate(),
                bit_depth: None,
                bitrate_kbps: properties.audio_bitrate(),
                channels: properties.channels(),
            };
            let mut set = TagSet::new(audio);
            let comments = file.vorbis_comments();
            set.push_vorbis(comments);
            set.tags.loudness.r128_track_gain_q8 = None;
            set.tags.loudness.r128_album_gain_q8 = None;
            let pictures = comments.pictures().iter().map(|(picture, _)| picture.clone()).collect();
            Ok(Parsed { set, duration: properties.duration(), pictures })
        }
    }
}

/// Runs a reader, turning a panic inside the tag library into an error: one malformed file
/// must not take a scan of a hundred thousand files down.
fn guarded<T>(read: impl FnOnce() -> Result<T, ReadError>) -> Result<T, ReadError> {
    catch_unwind(AssertUnwindSafe(read)).unwrap_or(Err(ReadError::Panic))
}

/// Reads the tags and audio properties of one file.
///
/// Embedded pictures are skipped unless `look_for_pictures` is set: decoding them costs
/// time, and they only matter for an album folder without a cover file.
pub(crate) fn read_file(path: &Path, format: FileFormat, look_for_pictures: bool) -> Result<FileTags, ReadError> {
    guarded(|| {
        let parsed = parse(path, format, look_for_pictures)?;
        Ok(parsed.set.finish(parsed.duration, look_for_pictures))
    })
}

pub(crate) fn read_embedded_lyrics(path: &Path) -> Result<crate::lrc::LocalLyrics, ReadError> {
    let format = path
        .extension()
        .and_then(|ext| ext.to_str())
        .and_then(FileFormat::from_extension)
        .ok_or_else(|| ReadError::Parse { codec: "audio", message: "unknown extension".into() })?;
    guarded(|| Ok(parse(path, format, false)?.set.lyrics))
}

/// Reads the bytes of a file's embedded cover: the picture marked as front cover, or the
/// first one. `Ok(None)` when the file has no picture.
pub(crate) fn read_embedded_picture(path: &Path, format: FileFormat) -> Result<Option<Vec<u8>>, ReadError> {
    picture_from_file(File::open(path).map_err(ReadError::Open)?, format)
}

pub(crate) fn picture_from_file(file: File, format: FileFormat) -> Result<Option<Vec<u8>>, ReadError> {
    guarded(|| {
        let mut pictures = parse_open(file, format, true)?.pictures;
        let front = pictures.iter().position(|picture| picture.pic_type() == PictureType::CoverFront).unwrap_or(0);
        Ok((front < pictures.len()).then(|| pictures.swap_remove(front).into_data()))
    })
}

#[cfg(test)]
#[path = "../../../tests/fixtures/corrupt_audio.rs"]
mod corrupt_audio;

#[cfg(test)]
mod tests {
    use super::*;

    const ID_A: &str = "0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0";
    const ID_B: &str = "1f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0";

    fn audio() -> AudioInfo {
        AudioInfo { codec: Codec::Opus, sample_rate: 48_000, bit_depth: None, bitrate_kbps: 128, channels: 2 }
    }

    #[test]
    fn only_millisecond_sylt_lyrics_supersede_plain_words() {
        use lofty::id3::v2::{BinaryFrame, FrameId};
        let mut set = TagSet::new(audio());
        set.push(Field::Lyrics, "plain");
        for (format, kind) in [(1, 1), (2, 2), (2, 1)] {
            let mut data = vec![3, b'e', b'n', b'g', format, kind, 0];
            data.extend_from_slice(b"Later\0\0\0\x07\xd0First\0\0\0\x03\xe8");
            let mut tag = Id3v2Tag::new();
            tag.insert(Frame::Binary(BinaryFrame::new(FrameId::new("SYLT").unwrap(), data)));
            set.push_id3v2(&tag);
            if (format, kind) != (2, 1) {
                assert_eq!(set.tags.embedded_lyrics, EmbeddedLyrics::Plain);
            }
        }
        set.push(Field::Lyrics, "plain again");
        assert_eq!(set.tags.embedded_lyrics, EmbeddedLyrics::Synced);
        let lines = &set.lyrics.lyrics.lines;
        assert_eq!((lines[0].time_ms, lines[0].text.as_str()), (1000, "First"));
        assert_eq!((lines[1].time_ms, lines[1].text.as_str()), (2000, "Later"));
    }

    fn vorbis(items: &[(&str, &str)]) -> FileTags {
        let mut set = TagSet::new(audio());
        for (key, value) in items {
            if let Some(field) = lookup(VORBIS_FIELDS, key) {
                set.push(field, value);
            }
        }
        set.finish(Duration::from_millis(215_500), false)
    }

    #[test]
    fn numbers() {
        assert_eq!(parse_number_pair("7"), (Some(7), None));
        assert_eq!(parse_number_pair("7/12"), (Some(7), Some(12)));
        assert_eq!(parse_number_pair(" 03 / 10 "), (Some(3), Some(10)));
        assert_eq!(parse_number_pair("x"), (None, None));
        assert_eq!(parse_number_pair("/5"), (None, Some(5)));
        assert_eq!(parse_number_pair("70000"), (None, None));
    }

    #[test]
    fn gains() {
        assert_eq!(parse_replaygain_db("-6.92 dB"), Some(-6.92));
        assert_eq!(parse_replaygain_db("+1.5"), Some(1.5));
        assert_eq!(parse_replaygain_db("0.25db"), Some(0.25));
        assert_eq!(parse_replaygain_db("-3 DB"), Some(-3.0));
        assert_eq!(parse_replaygain_db("loud"), None);
        assert_eq!(parse_replaygain_db("NaN dB"), None);
        assert_eq!(parse_replaygain_db("дБ"), None);
        assert_eq!(parse_peak("0.999023"), Some(0.999023));
        assert_eq!(parse_peak("-1"), None);
        assert_eq!(parse_peak("inf"), None);
        assert_eq!(parse_r128("-1766"), Some(-1766));
        assert_eq!(parse_r128("+256"), Some(256));
        assert_eq!(parse_r128("99999"), None);
        assert_eq!(parse_r128("-6.9 dB"), None);
    }

    #[test]
    fn repeated_keys_are_several_values() {
        let tags = vorbis(&[
            ("title", "Harbor"),
            ("ARTIST", "The Tin Foxes feat. Mara Vale"),
            ("ARTISTS", "The Tin Foxes"),
            ("ARTISTS", "Mara Vale"),
            ("MUSICBRAINZ_ARTISTID", ID_A),
            ("MUSICBRAINZ_ARTISTID", ID_B),
            ("GENRE", "Dream Pop"),
            ("GENRE", "Slowcore"),
            ("GENRE", "Dream Pop"),
            ("ALBUM", "Quiet Water"),
            ("ALBUMARTIST", "The Tin Foxes"),
            ("TRACKNUMBER", "4"),
            ("DATE", "1997-03-11"),
            ("ORIGINALYEAR", "1996"),
            ("UNKNOWN_KEY", "ignored"),
        ]);
        assert_eq!(tags.title.as_deref(), Some("Harbor"));
        assert_eq!(tags.artist.as_deref(), Some("The Tin Foxes feat. Mara Vale"));
        assert_eq!(tags.artists, ["The Tin Foxes", "Mara Vale"]);
        assert_eq!(tags.artist_mbids, [Mbid::parse(ID_A).expect("valid"), Mbid::parse(ID_B).expect("valid")]);
        assert_eq!(tags.genres, ["Dream Pop", "Slowcore"]);
        assert_eq!(tags.track_number, Some(4));
        assert_eq!(tags.disc_number, None);
        assert_eq!(tags.date, PartialDate::parse("1997-03-11"));
        assert_eq!(tags.original_date, PartialDate::parse("1996"));
        assert_eq!(tags.duration_ms, 215_500);
        assert_eq!(tags.picture, EmbeddedPicture::Unknown);
    }

    #[test]
    fn first_usable_value_wins_and_empty_ones_are_skipped() {
        let tags = vorbis(&[
            ("TITLE", "  "),
            ("TITLE", "Harbor"),
            ("TITLE", "Other"),
            ("DATE", "soon"),
            ("DATE", "1997"),
            ("ORIGINALDATE", "1995-05"),
            ("ORIGINALYEAR", "1996"),
            ("DISCNUMBER", "2/3"),
            ("MUSICBRAINZ_ALBUMID", "garbage"),
            ("MUSICBRAINZ_ALBUMID", ID_A),
        ]);
        assert_eq!(tags.title.as_deref(), Some("Harbor"));
        assert_eq!(tags.date, PartialDate::parse("1997"));
        assert_eq!(tags.original_date, PartialDate::parse("1995-05"));
        assert_eq!((tags.disc_number, tags.disc_total), (Some(2), Some(3)));
        assert_eq!(tags.album_mbid, Mbid::parse(ID_A));
    }

    #[test]
    fn both_loudness_families_are_kept_raw() {
        let tags = vorbis(&[
            ("R128_TRACK_GAIN", "-512"),
            ("R128_ALBUM_GAIN", "256"),
            ("REPLAYGAIN_TRACK_GAIN", "-6.27 dB"),
            ("REPLAYGAIN_TRACK_PEAK", "0.999023"),
            ("REPLAYGAIN_ALBUM_GAIN", "-6.92 dB"),
        ]);
        let loudness = tags.loudness;
        assert_eq!(loudness.r128_track_gain_q8, Some(-512));
        assert_eq!(loudness.r128_album_gain_q8, Some(256));
        assert_eq!(loudness.replaygain_track_gain_db, Some(-6.27));
        assert_eq!(loudness.replaygain_track_peak, Some(0.999023));
        assert_eq!(loudness.replaygain_album_gain_db, Some(-6.92));
        assert_eq!(loudness.replaygain_album_peak, None);
    }

    #[test]
    fn id3_genres_resolve_references() {
        assert_eq!(id3_genre("17"), "Rock");
        assert_eq!(id3_genre("(17)"), "Rock");
        assert_eq!(id3_genre("(RX)"), "Remix");
        assert_eq!(id3_genre("Shoegaze"), "Shoegaze");
        assert_eq!(id3_genre("(Shoegaze)"), "(Shoegaze)");
        assert_eq!(id3_genre("999"), "999");
    }

    #[test]
    fn table_lookups_ignore_case() {
        assert_eq!(lookup(VORBIS_FIELDS, "musicbrainz_albumid"), Some(Field::AlbumId));
        assert_eq!(lookup(VORBIS_FIELDS, "Album Artist"), Some(Field::AlbumArtist));
        assert_eq!(lookup(ID3_USER_FIELDS, "MUSICBRAINZ ALBUM ID"), Some(Field::AlbumId));
        assert_eq!(lookup(ID3_USER_FIELDS, "replaygain_track_gain"), Some(Field::ReplayGainTrackGain));
        assert_eq!(lookup(ID3_TEXT_FIELDS, "TXXX"), None);
    }

    #[test]
    fn a_second_container_only_fills_gaps() {
        let mut first = TagSet::new(audio());
        first.push(Field::Title, "Harbor");
        first.push(Field::Genre, "Dream Pop");
        let mut second = TagSet::new(audio());
        second.push(Field::Title, "HARBOR");
        second.push(Field::Artist, "The Tin Foxes");
        second.push(Field::Genre, "Rock");
        second.push(Field::ReplayGainTrackGain, "-3.5 dB");
        first.fill_missing_from(second);
        let tags = first.finish(Duration::ZERO, true);
        assert_eq!(tags.title.as_deref(), Some("Harbor"));
        assert_eq!(tags.artist.as_deref(), Some("The Tin Foxes"));
        assert_eq!(tags.genres, ["Dream Pop"]);
        assert_eq!(tags.loudness.replaygain_track_gain_db, Some(-3.5));
        assert_eq!(tags.picture, EmbeddedPicture::Absent);
    }

    #[test]
    fn missing_and_broken_files_are_errors() {
        let dir = tempfile::tempdir().expect("temp dir");
        let missing = dir.path().join("missing.opus");
        assert!(matches!(read_file(&missing, FileFormat::Opus, false), Err(ReadError::Open(_))));

        let garbage = dir.path().join("garbage.flac");
        std::fs::write(&garbage, b"this is not audio at all").expect("write");
        for format in [FileFormat::Opus, FileFormat::Flac] {
            assert!(matches!(read_file(&garbage, format, false), Err(ReadError::Parse { .. })));
        }
        let empty = dir.path().join("empty.opus");
        std::fs::write(&empty, b"").expect("write");
        assert!(read_file(&empty, FileFormat::Opus, true).is_err());
        assert!(read_embedded_picture(&empty, FileFormat::Opus).is_err());
    }

    #[test]
    fn corrupted_audio_tags_are_read_or_rejected_without_panicking() {
        use std::{fs, sync::mpsc, thread, time::Duration};

        let (done, finished) = mpsc::channel();
        let reader = thread::spawn(move || {
            let dir = tempfile::tempdir().unwrap();
            for ((extension, tool), format) in
                corrupt_audio::FORMATS.into_iter().zip([FileFormat::Flac, FileFormat::Opus, FileFormat::Mp3])
            {
                let Some(valid) = corrupt_audio::encoded(dir.path(), extension, tool) else { continue };
                let sample = dir.path().join(format!("sample.{extension}"));
                fs::write(&sample, &valid).unwrap();
                assert_eq!(read_file(&sample, format, true).unwrap().title.as_deref(), Some("Tone"));
                corrupt_audio::each_mutation(&valid, |case, bytes| {
                    fs::write(&sample, bytes).unwrap();
                    let tags = read_file(&sample, format, true);
                    assert!(!matches!(tags, Err(ReadError::Panic)), "{extension}: {case}");
                    if bytes.is_empty() {
                        assert!(matches!(tags, Err(ReadError::Parse { .. })), "{extension}: {tags:?}");
                    }
                });
            }
            done.send(()).unwrap();
        });
        if finished.recv_timeout(Duration::from_secs(10)) == Err(mpsc::RecvTimeoutError::Timeout) {
            panic!("tag reader did not finish in 10 seconds");
        }
        reader.join().unwrap();
    }
}
