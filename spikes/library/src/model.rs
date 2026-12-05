//! In-memory library model: artists, albums (one per folder and release) and tracks.

use serde::{Deserialize, Serialize};

/// A MusicBrainz identifier, stored as the 16 raw bytes of the UUID.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Mbid(pub [u8; 16]);

impl Mbid {
    /// Parses the canonical `8-4-4-4-12` hex form (case-insensitive).
    pub fn parse(s: &str) -> Option<Mbid> {
        let s = s.trim();
        if s.len() != 36 {
            return None;
        }
        let mut out = [0u8; 16];
        let mut n = 0;
        let mut high: Option<u8> = None;
        for (i, b) in s.bytes().enumerate() {
            if matches!(i, 8 | 13 | 18 | 23) {
                if b != b'-' {
                    return None;
                }
                continue;
            }
            let v = match b {
                b'0'..=b'9' => b - b'0',
                b'a'..=b'f' => b - b'a' + 10,
                b'A'..=b'F' => b - b'A' + 10,
                _ => return None,
            };
            match high.take() {
                None => high = Some(v),
                Some(h) => {
                    out[n] = (h << 4) | v;
                    n += 1;
                }
            }
        }
        (n == 16).then_some(Mbid(out))
    }
}

impl std::fmt::Display for Mbid {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for (i, b) in self.0.iter().enumerate() {
            if matches!(i, 4 | 6 | 8 | 10) {
                f.write_str("-")?;
            }
            write!(f, "{b:02x}")?;
        }
        Ok(())
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
#[repr(u8)]
pub enum Format {
    #[default]
    Opus = 0,
    Flac = 1,
    Mp3 = 2,
}

impl Format {
    pub fn from_ext(ext: &str) -> Option<Format> {
        match ext.to_ascii_lowercase().as_str() {
            "opus" => Some(Format::Opus),
            "flac" => Some(Format::Flac),
            "mp3" => Some(Format::Mp3),
            _ => None,
        }
    }

    pub fn from_u8(v: u8) -> Format {
        match v {
            1 => Format::Flac,
            2 => Format::Mp3,
            _ => Format::Opus,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Format::Opus => "opus",
            Format::Flac => "flac",
            Format::Mp3 => "mp3",
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum GainKind {
    /// No loudness tags at all.
    #[default]
    None = 0,
    /// `R128_TRACK_GAIN` / `R128_ALBUM_GAIN` (Q7.8 integers, reference -23 LUFS).
    R128 = 1,
    /// `REPLAYGAIN_*` (decibel strings, reference -18 LUFS).
    ReplayGain = 2,
}

impl GainKind {
    pub fn from_u8(v: u8) -> GainKind {
        match v {
            1 => GainKind::R128,
            2 => GainKind::ReplayGain,
            _ => GainKind::None,
        }
    }
}

/// Loudness information exactly as tagged, in decibels relative to the tag's own reference.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Default)]
pub struct Gain {
    pub kind: GainKind,
    pub track_gain_db: Option<f32>,
    pub album_gain_db: Option<f32>,
    pub track_peak: Option<f32>,
    pub album_peak: Option<f32>,
    /// Output gain from the Opus header, Q7.8 (0 for other formats).
    pub header_gain_q8: i16,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Artist {
    pub name: String,
    pub sort_name: Option<String>,
    pub mbid: Option<Mbid>,
    /// Albums where this is the album artist.
    pub album_count: u32,
    /// Tracks where this is one of the track artists.
    pub track_count: u32,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Album {
    /// Folder relative to the library root.
    pub dir: String,
    pub title: String,
    pub album_artist: String,
    pub album_artist_sort: Option<String>,
    /// Index into `Library::artists`.
    pub artist: u32,
    pub date: Option<String>,
    pub original_date: Option<String>,
    /// Year from the folder name (`YYYY - title`).
    pub folder_year: Option<u16>,
    pub mb_album: Option<Mbid>,
    pub mb_release_group: Option<Mbid>,
    pub mb_album_artists: Vec<Mbid>,
    /// Indices into `Library::genres`, union over the tracks.
    pub genres: Vec<u16>,
    pub has_cover: bool,
    pub first_track: u32,
    pub track_count: u32,
    pub disc_count: u16,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Track {
    /// Index into `Library::albums`.
    pub album: u32,
    /// File name inside the album folder.
    pub file_name: String,
    pub format: Format,
    pub size: u64,
    pub mtime: i64,
    pub title: String,
    /// Display artist (`ARTIST`).
    pub artist: String,
    /// Individual artists (`ARTISTS`); empty when it would equal `[artist]`.
    pub artists: Vec<String>,
    pub artist_sort: Option<String>,
    pub disc: u16,
    pub track: u16,
    pub duration_ms: u32,
    pub mb_recording: Option<Mbid>,
    pub mb_track: Option<Mbid>,
    pub mb_artists: Vec<Mbid>,
    /// Indices into `Library::genres`.
    pub genres: Vec<u16>,
    pub date: Option<String>,
    pub original_date: Option<String>,
    pub gain: Gain,
    pub has_lrc: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Library {
    pub root: String,
    pub genres: Vec<String>,
    pub artists: Vec<Artist>,
    pub albums: Vec<Album>,
    /// Sorted by album, disc, track: every album owns a contiguous range.
    pub tracks: Vec<Track>,
}

fn opt_heap(s: &Option<String>) -> usize {
    s.as_ref().map_or(0, |s| s.capacity())
}

impl Library {
    /// Approximate memory held by the model: struct sizes plus heap capacities.
    pub fn approx_bytes(&self) -> usize {
        use std::mem::size_of;
        let mut n = size_of::<Library>() + self.root.capacity();
        n += self.genres.capacity() * size_of::<String>();
        n += self.genres.iter().map(|g| g.capacity()).sum::<usize>();
        n += self.artists.capacity() * size_of::<Artist>();
        for a in &self.artists {
            n += a.name.capacity() + opt_heap(&a.sort_name);
        }
        n += self.albums.capacity() * size_of::<Album>();
        for a in &self.albums {
            n += a.dir.capacity() + a.title.capacity() + a.album_artist.capacity();
            n += opt_heap(&a.album_artist_sort) + opt_heap(&a.date) + opt_heap(&a.original_date);
            n += a.mb_album_artists.capacity() * size_of::<Mbid>();
            n += a.genres.capacity() * size_of::<u16>();
        }
        n += self.tracks.capacity() * size_of::<Track>();
        for t in &self.tracks {
            n += t.file_name.capacity() + t.title.capacity() + t.artist.capacity();
            n += t.artists.capacity() * size_of::<String>();
            n += t.artists.iter().map(|s| s.capacity()).sum::<usize>();
            n += opt_heap(&t.artist_sort) + opt_heap(&t.date) + opt_heap(&t.original_date);
            n += t.mb_artists.capacity() * size_of::<Mbid>();
            n += t.genres.capacity() * size_of::<u16>();
        }
        n
    }
}

/// One timed lyric line.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct LyricLine {
    pub time_ms: u32,
    pub text: String,
}

/// Parsed lyrics of one track.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct TrackLyrics {
    /// Index into `Library::tracks`.
    pub track: u32,
    /// `[offset:]` in milliseconds; a positive value makes the lyrics appear earlier.
    pub offset_ms: i32,
    pub lines: Vec<LyricLine>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct LyricsStore {
    pub tracks: Vec<TrackLyrics>,
}

impl LyricsStore {
    pub fn line_count(&self) -> usize {
        self.tracks.iter().map(|t| t.lines.len()).sum()
    }

    pub fn text_bytes(&self) -> usize {
        self.tracks.iter().flat_map(|t| t.lines.iter()).map(|l| l.text.len()).sum()
    }

    pub fn approx_bytes(&self) -> usize {
        use std::mem::size_of;
        let mut n = self.tracks.capacity() * size_of::<TrackLyrics>();
        for t in &self.tracks {
            n += t.lines.capacity() * size_of::<LyricLine>();
            n += t.lines.iter().map(|l| l.text.capacity()).sum::<usize>();
        }
        n
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mbid_round_trip() {
        let text = "0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0";
        let id = Mbid::parse(text).unwrap();
        assert_eq!(id.to_string(), text);
        assert_eq!(Mbid::parse(&text.to_uppercase()), Some(id));
    }

    #[test]
    fn mbid_rejects_garbage() {
        assert_eq!(Mbid::parse(""), None);
        assert_eq!(Mbid::parse("not-a-uuid"), None);
        assert_eq!(Mbid::parse("0f1e2d3c4b5a69788796a5b4c3d2e1f0aaaa"), None);
        assert_eq!(Mbid::parse("0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1fz"), None);
    }
}
