//! The in-memory model: artists, albums and tracks, with everything the tags say.
//!
//! A [`Library`] is plain data. It is built by a scan, saved as a snapshot and loaded back
//! whole; the user interface and the search read it without touching the disk. Indices
//! ([`ArtistId`], [`AlbumId`], [`TrackId`], [`GenreId`]) are positions in the library's
//! vectors and are valid only for the `Library` value they came from; use the stable keys
//! ([`TrackKey`], [`AlbumKey`], [`ArtistKey`]) for anything that outlives it.

use std::collections::HashMap;
use std::fmt;
use std::ops::Range;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

use crate::ids::{AlbumKey, ArtistKey, Mbid, TrackKey};
use crate::notes::{AlbumNotes, TagNote};
use crate::versions::SavedRecording;

macro_rules! index_type {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub struct $name(pub u32);

        impl $name {
            /// The position as a `usize`, for indexing.
            pub fn index(self) -> usize {
                self.0 as usize
            }
        }
    };
}

index_type! {
    /// Position of an artist in [`Library::artists`].
    ArtistId
}
index_type! {
    /// Position of an album in [`Library::albums`].
    AlbumId
}
index_type! {
    /// Position of a track in [`Library::tracks`].
    TrackId
}
index_type! {
    /// Position of a genre name in [`Library::genres`].
    GenreId
}

/// Converts a vector position to the `u32` the index types hold. A library never holds
/// four billion items; if it did, the position saturates instead of wrapping.
pub(crate) fn index_u32(position: usize) -> u32 {
    u32::try_from(position).unwrap_or(u32::MAX)
}

/// Audio formats the library reads.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Codec {
    /// Opus in an Ogg container.
    Opus,
    /// FLAC (`.flac`).
    Flac,
    /// MPEG audio layer III (`.mp3`).
    Mp3,
    /// AAC-LC in MP4 or CAF.
    Aac,
    /// Apple Lossless in MP4 or CAF.
    Alac,
    /// WAVE audio.
    Wav,
    /// AIFF or AIFF-C audio.
    Aiff,
    /// Vorbis in an Ogg container.
    Vorbis,
    /// WavPack PCM (`.wv`).
    WavPack,
    /// Monkey's Audio (`.ape`).
    Ape,
    /// Linear PCM in Core Audio Format (`.caf`).
    Caf,
    /// Musepack SV7 or SV8 (`.mpc`).
    Musepack,
}

impl Codec {
    /// The codec implied by an extension (case-insensitive, without the dot).
    /// MP4, CAF and generic Ogg extensions require inspecting the file.
    pub fn from_extension(extension: &str) -> Option<Self> {
        match FileFormat::from_extension(extension)? {
            FileFormat::Opus => Some(Self::Opus),
            FileFormat::Flac => Some(Self::Flac),
            FileFormat::Mp3 => Some(Self::Mp3),
            FileFormat::Wav => Some(Self::Wav),
            FileFormat::Aiff => Some(Self::Aiff),
            FileFormat::WavPack => Some(Self::WavPack),
            FileFormat::Ape => Some(Self::Ape),
            FileFormat::Musepack => Some(Self::Musepack),
            FileFormat::Mp4 | FileFormat::Ogg | FileFormat::Caf => None,
        }
    }

    /// The name shown to the user.
    pub fn name(self) -> &'static str {
        match self {
            Codec::Opus => "Opus",
            Codec::Flac => "FLAC",
            Codec::Mp3 => "MP3",
            Codec::Aac => "AAC",
            Codec::Alac => "ALAC",
            Codec::Wav => "WAV",
            Codec::Aiff => "AIFF",
            Codec::Vorbis => "Vorbis",
            Codec::WavPack => "WavPack",
            Codec::Ape => "Monkey's Audio",
            Codec::Caf => "CAF",
            Codec::Musepack => "Musepack",
        }
    }
}

/// Readers the scanner selects from the extension.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FileFormat {
    Opus,
    Flac,
    Mp3,
    Mp4,
    Wav,
    Aiff,
    Ogg,
    WavPack,
    Ape,
    Caf,
    Musepack,
}

impl FileFormat {
    pub(crate) fn from_extension(extension: &str) -> Option<Self> {
        const FORMATS: &[(&str, FileFormat)] = &[
            ("opus", FileFormat::Opus),
            ("flac", FileFormat::Flac),
            ("mp3", FileFormat::Mp3),
            ("m4a", FileFormat::Mp4),
            ("mp4", FileFormat::Mp4),
            ("wav", FileFormat::Wav),
            ("aif", FileFormat::Aiff),
            ("aiff", FileFormat::Aiff),
            ("aifc", FileFormat::Aiff),
            ("ogg", FileFormat::Ogg),
            ("oga", FileFormat::Ogg),
            ("wv", FileFormat::WavPack),
            ("ape", FileFormat::Ape),
            ("caf", FileFormat::Caf),
            ("mpc", FileFormat::Musepack),
        ];
        FORMATS.iter().find(|(ext, _)| extension.eq_ignore_ascii_case(ext)).map(|&(_, format)| format)
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Opus => Codec::Opus.name(),
            Self::Flac => Codec::Flac.name(),
            Self::Mp3 => Codec::Mp3.name(),
            Self::Mp4 => "MP4",
            Self::Wav => Codec::Wav.name(),
            Self::Aiff => Codec::Aiff.name(),
            Self::Ogg => "Ogg",
            Self::WavPack => Codec::WavPack.name(),
            Self::Ape => Codec::Ape.name(),
            Self::Caf => Codec::Caf.name(),
            Self::Musepack => Codec::Musepack.name(),
        }
    }
}

/// Technical properties of a track's audio stream.
///
/// The `Display` form is the line a player shows next to a track: `Opus 48 kHz 156 kbps`,
/// `FLAC 44.1 kHz 16 bit 912 kbps`.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub struct AudioInfo {
    /// The codec.
    pub codec: Codec,
    /// Sample rate of the decoded audio in Hz. Opus always decodes to 48 000 Hz.
    pub sample_rate: u32,
    /// Bits per sample; `None` for lossy codecs, which have no fixed depth.
    pub bit_depth: Option<u8>,
    /// Average bitrate of the audio in kbit/s.
    pub bitrate_kbps: u32,
    /// Number of channels.
    pub channels: u8,
}

impl fmt::Display for AudioInfo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.codec.name())?;
        if self.sample_rate > 0 {
            let khz = f64::from(self.sample_rate) / 1000.0;
            if self.sample_rate.is_multiple_of(1000) {
                write!(f, " {khz:.0} kHz")?
            } else {
                write!(f, " {khz:.1} kHz")?
            }
        }
        if let Some(bits) = self.bit_depth {
            write!(f, " {bits} bit")?;
        }
        if self.bitrate_kbps > 0 {
            write!(f, " {} kbps", self.bitrate_kbps)?;
        }
        Ok(())
    }
}

/// A date from a tag, as precise as the tag was: a year, a year and month, or a full date.
///
/// Dates order chronologically; a less precise date sorts before the more precise ones of
/// the same year or month.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PartialDate {
    /// The year, 1 to 9999.
    pub year: u16,
    /// The month, 1 to 12, when the tag has one.
    pub month: Option<u8>,
    /// The day of the month, 1 to 31, when the tag has one.
    pub day: Option<u8>,
}

impl PartialDate {
    /// Parses `YYYY`, `YYYY-MM` or `YYYY-MM-DD`. `/` and `.` are accepted as separators,
    /// and anything after the date (a time of day) is ignored. A month or day out of range
    /// cuts the date short there instead of rejecting it.
    pub fn parse(text: &str) -> Option<PartialDate> {
        let text = text.trim();
        let mut parts = text.splitn(3, ['-', '/', '.']);
        let year_text = parts.next()?;
        if year_text.len() != 4 || !year_text.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let year: u16 = year_text.parse().ok().filter(|&y| y > 0)?;
        let month = parts.next().and_then(leading_number).filter(|m| (1..=12).contains(m));
        let day = match month {
            Some(_) => parts.next().and_then(leading_number).filter(|d| (1..=31).contains(d)),
            None => None,
        };
        Some(PartialDate { year, month, day })
    }
}

/// Reads the one or two digits a date field starts with.
fn leading_number(text: &str) -> Option<u8> {
    let digits = text.bytes().take_while(u8::is_ascii_digit).count();
    if digits == 0 || digits > 2 {
        return None;
    }
    text[..digits].parse().ok()
}

impl fmt::Display for PartialDate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:04}", self.year)?;
        if let Some(month) = self.month {
            write!(f, "-{month:02}")?;
            if let Some(day) = self.day {
                write!(f, "-{day:02}")?;
            }
        }
        Ok(())
    }
}

/// Loudness data of one track, exactly as stored in the file. Nothing is converted or
/// combined here: how the values turn into a playback gain is the player's decision.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Default)]
pub struct Loudness {
    /// `REPLAYGAIN_TRACK_GAIN` in dB.
    pub replaygain_track_gain_db: Option<f32>,
    /// `REPLAYGAIN_TRACK_PEAK`, linear, 1.0 is full scale.
    pub replaygain_track_peak: Option<f32>,
    /// `REPLAYGAIN_ALBUM_GAIN` in dB.
    pub replaygain_album_gain_db: Option<f32>,
    /// `REPLAYGAIN_ALBUM_PEAK`, linear, 1.0 is full scale.
    pub replaygain_album_peak: Option<f32>,
    /// `R128_TRACK_GAIN`: a Q7.8 fixed-point number of dB (the value divided by 256).
    pub r128_track_gain_q8: Option<i16>,
    /// `R128_ALBUM_GAIN`, Q7.8 dB.
    pub r128_album_gain_q8: Option<i16>,
    /// The output gain field of the Opus header, Q7.8 dB. `None` for other codecs. A
    /// decoder has to apply it; the R128 gains are meant to be added on top of it.
    pub opus_header_gain_q8: Option<i16>,
}

impl Loudness {
    /// Whether the file carries any track or album gain (the header gain does not count).
    pub fn has_gain(&self) -> bool {
        self.replaygain_track_gain_db.is_some()
            || self.replaygain_album_gain_db.is_some()
            || self.r128_track_gain_q8.is_some()
            || self.r128_album_gain_q8.is_some()
    }

    /// `R128_TRACK_GAIN` in dB.
    pub fn r128_track_gain_db(&self) -> Option<f32> {
        self.r128_track_gain_q8.map(q8_to_db)
    }

    /// `R128_ALBUM_GAIN` in dB.
    pub fn r128_album_gain_db(&self) -> Option<f32> {
        self.r128_album_gain_q8.map(q8_to_db)
    }

    /// The Opus header output gain in dB.
    pub fn opus_header_gain_db(&self) -> Option<f32> {
        self.opus_header_gain_q8.map(q8_to_db)
    }
}

/// Converts a Q7.8 fixed-point gain to dB.
pub fn q8_to_db(value: i16) -> f32 {
    f32::from(value) / 256.0
}

/// The album-level loudness values of an album, taken from its tracks' album gain tags.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Default)]
pub struct AlbumLoudness {
    /// `REPLAYGAIN_ALBUM_GAIN` in dB.
    pub replaygain_gain_db: Option<f32>,
    /// `REPLAYGAIN_ALBUM_PEAK`, linear.
    pub replaygain_peak: Option<f32>,
    /// `R128_ALBUM_GAIN`, Q7.8 dB.
    pub r128_gain_q8: Option<i16>,
}

/// Size, modification time and change time of a file: what tells a changed file from an
/// unchanged one.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub struct FileStamp {
    /// Size in bytes.
    pub size: u64,
    /// Modification time in nanoseconds since the Unix epoch (negative before 1970).
    pub mtime_ns: i64,
    /// Status change time (`ctime`) in nanoseconds since the Unix epoch, on Unix; 0
    /// elsewhere. Every write sets it to the current time, and so does setting the
    /// modification time back, which no tool can undo: it reveals a change that keeps
    /// size and modification time, such as a retag into the padding with the timestamp
    /// preserved. Changing permissions or adding a hard link sets it as well, which only
    /// costs reading the file once more.
    ///
    /// The inode and device numbers are deliberately not part of the stamp: they change
    /// when a removable or network drive is mounted again, which would make every file
    /// on it look new.
    pub changed_ns: i64,
}

/// A file that accompanies a track or an album: an `.lrc` or a cover image.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, Hash)]
pub struct Sidecar {
    /// File name inside the album folder.
    pub file_name: String,
    /// Size and modification time when it was last seen.
    pub stamp: FileStamp,
}

/// Whether an audio file carries an embedded picture.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub enum EmbeddedPicture {
    /// Nobody looked: the folder has a cover file, so pictures were skipped while reading.
    #[default]
    Unknown,
    /// The file has no picture.
    Absent,
    /// The file has at least one picture.
    Present,
}

impl FileStamp {
    /// Compare an opened source with its indexed version before sharing it.
    pub fn from_metadata(metadata: &std::fs::Metadata) -> Self {
        crate::walk::stamp_of(metadata)
    }
}

/// An sRGB colour.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Rgb {
    /// Red.
    pub r: u8,
    /// Green.
    pub g: u8,
    /// Blue.
    pub b: u8,
}

impl Rgb {
    /// The colour as `0xRRGGBB`.
    pub fn to_u32(self) -> u32 {
        (u32::from(self.r) << 16) | (u32::from(self.g) << 8) | u32::from(self.b)
    }

    /// The colour from `0xRRGGBB`.
    pub fn from_u32(value: u32) -> Rgb {
        let [_, r, g, b] = value.to_be_bytes();
        Rgb { r, g, b }
    }
}

/// Identifies one version of a cover image: a hash of its path, size and modification
/// time. Thumbnails on disk and stored colours are filed under it, so a replaced cover
/// gets new ones.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CoverKey(pub [u8; 16]);

impl fmt::Display for CoverKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.iter().try_for_each(|byte| write!(f, "{byte:02x}"))
    }
}

impl fmt::Debug for CoverKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "CoverKey({self})")
    }
}

/// Where an album's cover comes from.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct Cover {
    /// Key of this version of the image.
    pub key: CoverKey,
    /// `false`: `file_name` is an image file in the album folder. `true`: the folder has no
    /// cover file and `file_name` is the audio file whose embedded picture is used.
    pub embedded: bool,
    /// The file that holds the image, inside the album folder.
    pub file_name: String,
    /// Size and modification time of that file.
    pub stamp: FileStamp,
    /// The dominant colour, once a thumbnail has been made and the colour stored.
    pub colour: Option<Rgb>,
}

/// What kind of group an [`Album`] is.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum AlbumKind {
    /// A release.
    Album,
    /// The tracks of one artist that lie directly in an artist folder and name no album.
    /// Such a group has an empty title; the user interface chooses the label.
    NonAlbumTracks,
}

/// An artist: one MusicBrainz artist ID with all the spellings it is credited under, or,
/// without an ID, one folded name.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Artist {
    /// Stable key.
    pub key: ArtistKey,
    /// The spelling used most often.
    pub name: String,
    /// The other spellings found for the same artist, most frequent first.
    pub other_names: Vec<String>,
    /// Sort name (`ARTISTSORT` / `ALBUMARTISTSORT`), where a file gave one.
    pub sort_name: Option<String>,
    /// MusicBrainz artist ID.
    pub mbid: Option<Mbid>,
    /// Albums credited to this artist as an album artist.
    pub albums: Vec<AlbumId>,
    /// Albums of other artists on which this artist has at least one track.
    pub appears_on: Vec<AlbumId>,
    /// Number of tracks this artist is credited on.
    pub track_count: u32,
}

/// An album: the tracks of one release in one folder.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Album {
    /// Stable key. Two copies of an album (FLAC and Opus) have the same key.
    pub key: AlbumKey,
    /// Release or group of loose tracks.
    pub kind: AlbumKind,
    /// Title (`ALBUM`, or the folder name without its year). Empty for
    /// [`AlbumKind::NonAlbumTracks`].
    pub title: String,
    /// Album artist as one display string (`ALBUMARTIST`).
    pub artist: String,
    /// Sort name of the album artist (`ALBUMARTISTSORT`), where the files give one.
    pub artist_sort: Option<String>,
    /// The individual album artists.
    pub artists: Vec<ArtistId>,
    /// Release date of this release (`DATE`).
    pub date: Option<PartialDate>,
    /// Date of the original release (`ORIGINALDATE` or `ORIGINALYEAR`).
    pub original_date: Option<PartialDate>,
    /// The year to show and sort by: the original release year where known, then the year
    /// in the folder name (`YYYY - title`), then the year of `date`.
    pub year: Option<u16>,
    /// Genres of the album's tracks, in order of first appearance.
    pub genres: Vec<GenreId>,
    /// Number of discs: the highest disc number or declared disc total.
    pub disc_count: u16,
    /// Total playing time in milliseconds.
    pub duration_ms: u64,
    /// Album gain and peak.
    pub loudness: AlbumLoudness,
    /// The cover, if the folder has a cover file or a track has an embedded picture.
    pub cover: Option<Cover>,
    /// MusicBrainz release ID (`MUSICBRAINZ_ALBUMID`).
    pub mbid: Option<Mbid>,
    /// MusicBrainz release group ID.
    pub release_group_mbid: Option<Mbid>,
    /// MusicBrainz IDs of the album artists, as tagged.
    pub artist_mbids: Vec<Mbid>,
    /// Latest modification time among the album's audio files, in nanoseconds since the
    /// Unix epoch.
    pub modified_ns: i64,
    /// Index of the library root the folder is in ([`Library::roots`]).
    pub root: u32,
    /// The folder, relative to the root, with `/` between components. Empty for the root.
    pub dir: String,
    /// Position of the album's first track in [`Library::tracks`].
    pub first_track: u32,
    /// Number of tracks; they are contiguous and ordered by disc, number and file name.
    pub track_count: u32,
}

impl Album {
    /// The album's tracks as a range of positions in [`Library::tracks`].
    pub fn track_range(&self) -> Range<usize> {
        let first = self.first_track as usize;
        first..first + self.track_count as usize
    }

    /// The album's track IDs in playing order.
    pub fn track_ids(&self) -> impl ExactSizeIterator<Item = TrackId> + use<> {
        (self.first_track..self.first_track + self.track_count).map(TrackId)
    }
}

/// Whether a track has lyrics in its tags. The text lives in the lyrics store.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum EmbeddedLyrics {
    /// No usable lyrics.
    #[default]
    None,
    /// Words without timestamps.
    Plain,
    /// Timed lines.
    Synced,
}

/// A track: one audio file.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Track {
    /// Stable key. The FLAC and the Opus copy of a track have the same key.
    pub key: TrackKey,
    /// The album the track belongs to.
    pub album: AlbumId,
    /// Title (`TITLE`, or the file name without numbers and extension).
    pub title: String,
    /// Artist as one display string (`ARTIST`), e.g. `A feat. B`.
    pub artist: String,
    /// Sort name of the artist (`ARTISTSORT`), where the file gives one.
    pub artist_sort: Option<String>,
    /// The individual artists (`ARTISTS` with `MUSICBRAINZ_ARTISTID`).
    pub artists: Vec<ArtistId>,
    /// Disc number, 1 when neither the tags nor the file name say otherwise.
    pub disc: u16,
    /// Track number from the tags, or from the file name.
    pub number: Option<u16>,
    /// Playing time in milliseconds.
    pub duration_ms: u32,
    /// Codec, sample rate, bit depth, bitrate, channels.
    pub audio: AudioInfo,
    /// FLAC's checksum of the uncompressed samples, when the encoder provided one.
    pub flac_signature: Option<[u8; 16]>,
    /// Genres (`GENRE`, possibly several).
    pub genres: Vec<GenreId>,
    /// MusicBrainz recording ID (`MUSICBRAINZ_TRACKID`).
    pub recording_mbid: Option<Mbid>,
    /// MusicBrainz release-track ID (`MUSICBRAINZ_RELEASETRACKID`).
    pub release_track_mbid: Option<Mbid>,
    /// Loudness tags as stored.
    pub loudness: Loudness,
    /// File name inside the album folder.
    pub file_name: String,
    /// Size and modification time of the file.
    pub stamp: FileStamp,
    /// The `.lrc` file next to the track, if there is one.
    pub lyrics: Option<Sidecar>,
    /// Lyrics in the audio file, independent of any sidecar.
    pub embedded_lyrics: EmbeddedLyrics,
    /// Whether the file has an embedded picture.
    pub picture: EmbeddedPicture,
    /// The file was modified so shortly before it was read that a later change could go
    /// unnoticed; the next rescan reads it again.
    pub unsettled: bool,
}

/// An audio file that could not be read. It is remembered with its size and modification
/// time, so that it is tried again only after it changes.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct UnreadableFile {
    /// Index of the library root ([`Library::roots`]).
    pub root: u32,
    /// Folder relative to the root, `/`-separated.
    pub dir: String,
    /// File name.
    pub file_name: String,
    /// Size and modification time when reading failed.
    pub stamp: FileStamp,
    /// Why it could not be read.
    pub reason: String,
}

/// Identifies one [`Library`] value: every library that is built, loaded or defaulted
/// gets a generation of its own (a clone keeps it). Data derived from a library, such as
/// a [`LyricsStore`](crate::LyricsStore), remembers the generation it was made for and
/// refuses to answer for another one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct LibraryGeneration(u64);

impl LibraryGeneration {
    /// A generation no library had before in this process.
    fn next() -> LibraryGeneration {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        LibraryGeneration(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

/// The whole library.
///
/// The fields are public for reading. A library is meant to be built by the store and
/// then only read; to change one, change a clone, which starts with fresh lookup tables.
#[derive(Serialize, Deserialize)]
pub struct Library {
    /// The folders the library was scanned from.
    pub roots: Vec<PathBuf>,
    /// Genre names, sorted.
    pub genres: Vec<String>,
    /// Artists, sorted by sort name or name.
    pub artists: Vec<Artist>,
    /// Albums, ordered by root and folder.
    pub albums: Vec<Album>,
    /// Tracks; each album owns a contiguous run ordered by disc, number and file name.
    pub tracks: Vec<Track>,
    /// Audio files that could not be read.
    pub unreadable: Vec<UnreadableFile>,
    /// Warnings about the tags of albums: one entry per album that has any, ordered by
    /// album. Read them through [`Library::album_notes`] and
    /// [`Library::albums_with_notes`].
    pub tag_notes: Vec<AlbumNotes>,
    #[serde(skip, default = "LibraryGeneration::next")]
    generation: LibraryGeneration,
    #[serde(skip)]
    key_index: OnceLock<KeyIndex>,
    #[serde(skip)]
    pub(crate) missing_recordings: HashMap<TrackKey, SavedRecording>,
}

impl Default for Library {
    fn default() -> Library {
        Library::from_parts(Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new())
    }
}

impl Clone for Library {
    /// A copy with the same generation and lookup tables of its own, built on first use,
    /// so that changing the copy cannot leave stale tables behind.
    fn clone(&self) -> Library {
        Library {
            roots: self.roots.clone(),
            genres: self.genres.clone(),
            artists: self.artists.clone(),
            albums: self.albums.clone(),
            tracks: self.tracks.clone(),
            unreadable: self.unreadable.clone(),
            tag_notes: self.tag_notes.clone(),
            generation: self.generation,
            key_index: OnceLock::new(),
            missing_recordings: self.missing_recordings.clone(),
        }
    }
}

impl fmt::Debug for Library {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Library")
            .field("roots", &self.roots)
            .field("genres", &self.genres)
            .field("artists", &self.artists)
            .field("albums", &self.albums)
            .field("tracks", &self.tracks)
            .field("unreadable", &self.unreadable)
            .field("tag_notes", &self.tag_notes)
            .finish_non_exhaustive()
    }
}

impl PartialEq for Library {
    fn eq(&self, other: &Library) -> bool {
        self.roots == other.roots
            && self.genres == other.genres
            && self.artists == other.artists
            && self.albums == other.albums
            && self.tracks == other.tracks
            && self.unreadable == other.unreadable
            && self.tag_notes == other.tag_notes
    }
}

/// Lookup tables from stable keys to positions, built on first use, with the lengths of
/// the vectors they were built from.
#[derive(Clone, Debug, Default)]
struct KeyIndex {
    tracks: HashMap<TrackKey, u32>,
    albums: HashMap<AlbumKey, u32>,
    artists: HashMap<ArtistKey, u32>,
    lengths: (usize, usize, usize),
}

/// Looks a key up through a table that may be out of date: a hit is checked against the
/// item it points at, and a miss is trusted only while the vector has its old length.
/// Anything else falls back to a search.
fn checked_lookup<K: Eq + std::hash::Hash, T>(
    table: &HashMap<K, u32>,
    built_len: usize,
    items: &[T],
    key: &K,
    key_of: impl Fn(&T) -> &K,
) -> Option<u32> {
    match table.get(key) {
        Some(&position) if items.get(position as usize).is_some_and(|item| key_of(item) == key) => Some(position),
        None if items.len() == built_len => None,
        _ => items.iter().position(|item| key_of(item) == key).map(index_u32),
    }
}

impl Library {
    /// Creates a library from its parts.
    pub(crate) fn from_parts(
        roots: Vec<PathBuf>,
        genres: Vec<String>,
        artists: Vec<Artist>,
        albums: Vec<Album>,
        tracks: Vec<Track>,
        unreadable: Vec<UnreadableFile>,
        tag_notes: Vec<AlbumNotes>,
    ) -> Library {
        Library {
            roots,
            genres,
            artists,
            albums,
            tracks,
            unreadable,
            tag_notes,
            generation: LibraryGeneration::next(),
            key_index: OnceLock::new(),
            missing_recordings: HashMap::new(),
        }
    }

    /// The generation of this library value.
    pub fn generation(&self) -> LibraryGeneration {
        self.generation
    }

    /// FLACs missing since an earlier scan in this run. The profile can save
    /// the ones still in use when closing, even if the library is now empty.
    pub fn missing_recordings(&self) -> &HashMap<TrackKey, SavedRecording> {
        &self.missing_recordings
    }

    /// The tag notes of an album; empty when its tags look fine or the ID does not
    /// belong to this library.
    pub fn album_notes(&self, id: AlbumId) -> &[TagNote] {
        match self.tag_notes.binary_search_by_key(&id, |entry| entry.album) {
            Ok(position) => &self.tag_notes[position].notes,
            Err(_) => &[],
        }
    }

    /// Every album that has tag notes, in album order, with its notes: the list behind a
    /// "tag warnings" view.
    pub fn albums_with_notes(&self) -> impl Iterator<Item = (AlbumId, &[TagNote])> {
        self.tag_notes.iter().map(|entry| (entry.album, entry.notes.as_slice()))
    }

    /// Whether the library has no tracks.
    pub fn is_empty(&self) -> bool {
        self.tracks.is_empty()
    }

    /// The artist at `id`, if the ID belongs to this library.
    pub fn artist(&self, id: ArtistId) -> Option<&Artist> {
        self.artists.get(id.index())
    }

    /// The album at `id`, if the ID belongs to this library.
    pub fn album(&self, id: AlbumId) -> Option<&Album> {
        self.albums.get(id.index())
    }

    /// The track at `id`, if the ID belongs to this library.
    pub fn track(&self, id: TrackId) -> Option<&Track> {
        self.tracks.get(id.index())
    }

    /// The genre name at `id`, if the ID belongs to this library.
    pub fn genre(&self, id: GenreId) -> Option<&str> {
        self.genres.get(id.index()).map(String::as_str)
    }

    /// The tracks of an album in playing order.
    pub fn album_tracks(&self, id: AlbumId) -> &[Track] {
        self.album(id).and_then(|album| self.tracks.get(album.track_range())).unwrap_or(&[])
    }

    /// The album a track belongs to.
    pub fn album_of(&self, track: TrackId) -> Option<&Album> {
        self.album(self.track(track)?.album)
    }

    /// Absolute path of an album's folder.
    pub fn album_dir(&self, id: AlbumId) -> Option<PathBuf> {
        let album = self.album(id)?;
        self.dir_path(album.root, &album.dir)
    }

    /// Absolute path of a track's audio file.
    pub fn track_path(&self, id: TrackId) -> Option<PathBuf> {
        let track = self.track(id)?;
        Some(self.album_dir(track.album)?.join(&track.file_name))
    }

    /// Absolute path of a track's `.lrc` file, if it has one.
    pub fn lyrics_path(&self, id: TrackId) -> Option<PathBuf> {
        let track = self.track(id)?;
        let lyrics = track.lyrics.as_ref()?;
        Some(self.album_dir(track.album)?.join(&lyrics.file_name))
    }

    /// Absolute path of the file holding an album's cover: an image file, or an audio file
    /// with an embedded picture (see [`Cover::embedded`]).
    pub fn cover_path(&self, id: AlbumId) -> Option<PathBuf> {
        let cover = self.album(id)?.cover.as_ref()?;
        Some(self.album_dir(id)?.join(&cover.file_name))
    }

    /// Absolute path of a folder given by root index and relative path.
    pub(crate) fn dir_path(&self, root: u32, dir: &str) -> Option<PathBuf> {
        let root = self.roots.get(root as usize)?;
        Some(if dir.is_empty() { root.clone() } else { root.join(dir) })
    }

    /// A track with the given stable key: the first one, unless the library was changed
    /// after the first lookup. Keys are unique per release, but a library that holds two
    /// copies of an album (FLAC and Opus) has two tracks under one key.
    pub fn track_by_key(&self, key: TrackKey) -> Option<TrackId> {
        let index = self.key_index();
        checked_lookup(&index.tracks, index.lengths.0, &self.tracks, &key, |track| &track.key).map(TrackId)
    }

    /// An album with the given stable key; see [`Library::track_by_key`].
    pub fn album_by_key(&self, key: AlbumKey) -> Option<AlbumId> {
        let index = self.key_index();
        checked_lookup(&index.albums, index.lengths.1, &self.albums, &key, |album| &album.key).map(AlbumId)
    }

    /// The artist with the given stable key.
    pub fn artist_by_key(&self, key: ArtistKey) -> Option<ArtistId> {
        let index = self.key_index();
        checked_lookup(&index.artists, index.lengths.2, &self.artists, &key, |artist| &artist.key).map(ArtistId)
    }

    fn key_index(&self) -> &KeyIndex {
        self.key_index.get_or_init(|| {
            let mut index =
                KeyIndex { lengths: (self.tracks.len(), self.albums.len(), self.artists.len()), ..KeyIndex::default() };
            index.tracks.reserve(self.tracks.len());
            for (i, track) in self.tracks.iter().enumerate() {
                index.tracks.entry(track.key).or_insert(index_u32(i));
            }
            for (i, album) in self.albums.iter().enumerate() {
                index.albums.entry(album.key).or_insert(index_u32(i));
            }
            for (i, artist) in self.artists.iter().enumerate() {
                index.artists.entry(artist.key).or_insert(index_u32(i));
            }
            index
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date(year: u16, month: Option<u8>, day: Option<u8>) -> Option<PartialDate> {
        Some(PartialDate { year, month, day })
    }

    #[test]
    fn dates_of_every_precision() {
        assert_eq!(PartialDate::parse("1997"), date(1997, None, None));
        assert_eq!(PartialDate::parse("1997-03"), date(1997, Some(3), None));
        assert_eq!(PartialDate::parse("1997-03-11"), date(1997, Some(3), Some(11)));
        assert_eq!(PartialDate::parse(" 1997-03-11T10:20:30 "), date(1997, Some(3), Some(11)));
        assert_eq!(PartialDate::parse("1997/3/1"), date(1997, Some(3), Some(1)));
        assert_eq!(PartialDate::parse("1997.03.11"), date(1997, Some(3), Some(11)));
    }

    #[test]
    fn broken_dates_degrade() {
        assert_eq!(PartialDate::parse("1997-13-01"), date(1997, None, None));
        assert_eq!(PartialDate::parse("1997-00-00"), date(1997, None, None));
        assert_eq!(PartialDate::parse("1997-02-40"), date(1997, Some(2), None));
        assert_eq!(PartialDate::parse("1997-xx"), date(1997, None, None));
        for bad in ["", "97", "19970311", "abcd", "0000", "March 1997", "-1997"] {
            assert_eq!(PartialDate::parse(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn dates_order_and_print() {
        let year = PartialDate::parse("1997").expect("valid");
        let month = PartialDate::parse("1997-03").expect("valid");
        let day = PartialDate::parse("1997-03-11").expect("valid");
        let next = PartialDate::parse("1998").expect("valid");
        assert!(year < month && month < day && day < next);
        assert_eq!(day.to_string(), "1997-03-11");
        assert_eq!(month.to_string(), "1997-03");
        assert_eq!(year.to_string(), "1997");
    }

    #[test]
    fn codecs_from_extensions() {
        assert_eq!(Codec::from_extension("opus"), Some(Codec::Opus));
        assert_eq!(Codec::from_extension("FLAC"), Some(Codec::Flac));
        assert_eq!(Codec::from_extension("Mp3"), Some(Codec::Mp3));
        assert_eq!(Codec::from_extension("OGG"), None);
        assert_eq!(Codec::from_extension("M4A"), None);
        assert_eq!(Codec::from_extension(""), None);
    }

    #[test]
    fn audio_line() {
        let opus =
            AudioInfo { codec: Codec::Opus, sample_rate: 48_000, bit_depth: None, bitrate_kbps: 156, channels: 2 };
        assert_eq!(opus.to_string(), "Opus 48 kHz 156 kbps");
        let flac =
            AudioInfo { codec: Codec::Flac, sample_rate: 44_100, bit_depth: Some(16), bitrate_kbps: 912, channels: 2 };
        assert_eq!(flac.to_string(), "FLAC 44.1 kHz 16 bit 912 kbps");
        let unknown = AudioInfo { codec: Codec::Mp3, sample_rate: 0, bit_depth: None, bitrate_kbps: 0, channels: 0 };
        assert_eq!(unknown.to_string(), "MP3");
    }

    #[test]
    fn gains_in_decibels() {
        let loudness =
            Loudness { r128_track_gain_q8: Some(-1766), opus_header_gain_q8: Some(256), ..Loudness::default() };
        assert_eq!(loudness.r128_track_gain_db(), Some(-1766.0 / 256.0));
        assert_eq!(loudness.opus_header_gain_db(), Some(1.0));
        assert!(loudness.has_gain());
        assert!(!Loudness { opus_header_gain_q8: Some(0), ..Loudness::default() }.has_gain());
    }

    #[test]
    fn colours_pack_into_integers() {
        let colour = Rgb { r: 0x12, g: 0x34, b: 0x56 };
        assert_eq!(colour.to_u32(), 0x12_3456);
        assert_eq!(Rgb::from_u32(0x12_3456), colour);
    }

    #[test]
    fn key_lookups_stay_right_when_a_copy_changes() {
        use crate::assemble::tests::{build, record};
        let library = build(vec![
            record("x/2001 - One", "1-01. A.opus", |tags| tags.title = Some("A".to_string())),
            record("x/2001 - One", "1-02. B.opus", |tags| tags.title = Some("B".to_string())),
        ]);
        let (a, b) = (library.tracks[0].key, library.tracks[1].key);
        assert_eq!(library.track_by_key(b), Some(TrackId(1)));
        let album = library.albums[0].key;
        assert_eq!(library.album_by_key(album), Some(AlbumId(0)));

        // The tables were built; a copy starts afresh and sees its own changes.
        let mut copy = library.clone();
        copy.tracks.swap(0, 1);
        assert_eq!(copy.track_by_key(b), Some(TrackId(0)));
        assert_eq!(copy.generation(), library.generation(), "a copy is the same library");
        // Even changes made after the copy's own tables were built are seen.
        copy.tracks.remove(0);
        assert_eq!(copy.track_by_key(b), None);
        assert_eq!(copy.track_by_key(a), Some(TrackId(0)));
        copy.tracks[0].key = b;
        assert_eq!(copy.track_by_key(b), Some(TrackId(0)));
        assert_eq!(library.track_by_key(b), Some(TrackId(1)), "the original is untouched");
        assert_ne!(Library::default().generation(), library.generation());
    }

    #[test]
    fn lookups_outside_the_library_are_none() {
        let library = Library::default();
        assert!(library.track(TrackId(0)).is_none());
        assert!(library.album_tracks(AlbumId(3)).is_empty());
        assert!(library.track_path(TrackId(9)).is_none());
        assert!(library.is_empty());
    }
}
