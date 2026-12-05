//! Library scanner: directory walk, parallel tag reading, model building, lyrics loading.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use lofty::config::ParseOptions;
use lofty::file::AudioFile;
use lofty::flac::FlacFile;
use lofty::id3::v2::Frame;
use lofty::mpeg::MpegFile;
use lofty::ogg::{OggPictureStorage, OpusFile};
use rayon::prelude::*;

use crate::lrc::{self, LrcFile, LrcStats};
use crate::model::{Album, Artist, Format, Gain, GainKind, Library, LyricsStore, Mbid, Track, TrackLyrics};

/// Marker written by korg while an album is still being processed.
pub const INCOMPLETE_MARKER: &str = ".korg-incomplete";

#[derive(Clone, Debug)]
pub struct FileEntry {
    pub name: String,
    pub format: Format,
    pub size: u64,
    pub mtime: i64,
}

/// One directory that holds at least one file we looked at.
#[derive(Clone, Debug, Default)]
pub struct DirScan {
    /// Path relative to the root, `/`-separated.
    pub rel: String,
    /// 0 for the root itself, 1 for an artist folder, 2 for an album folder.
    pub depth: usize,
    pub audio: Vec<FileEntry>,
    pub lrc: Vec<String>,
    pub images: Vec<String>,
    pub other: Vec<String>,
}

#[derive(Debug, Default)]
pub struct Walk {
    pub root: PathBuf,
    pub dirs: Vec<DirScan>,
    pub dir_count: usize,
    pub hidden_skipped: usize,
    pub incomplete_dirs: Vec<String>,
    pub sync_conflicts_skipped: usize,
    pub errors: Vec<String>,
}

impl Walk {
    pub fn audio_count(&self) -> usize {
        self.dirs.iter().map(|d| d.audio.len()).sum()
    }

    pub fn file_count(&self) -> usize {
        self.dirs.iter().map(|d| d.audio.len() + d.lrc.len() + d.images.len() + d.other.len()).sum()
    }

    pub fn count_by_extension(&self) -> BTreeMap<String, usize> {
        let mut map = BTreeMap::new();
        for d in &self.dirs {
            let names = d.audio.iter().map(|f| &f.name).chain(&d.lrc).chain(&d.images).chain(&d.other);
            for name in names {
                let ext = extension(name).unwrap_or("(none)").to_ascii_lowercase();
                *map.entry(ext).or_insert(0) += 1;
            }
        }
        map
    }
}

pub fn extension(name: &str) -> Option<&str> {
    let (stem, ext) = name.rsplit_once('.')?;
    (!stem.is_empty() && !ext.is_empty()).then_some(ext)
}

pub fn stem(name: &str) -> &str {
    match name.rsplit_once('.') {
        Some((stem, _)) if !stem.is_empty() => stem,
        _ => name,
    }
}

fn mtime_secs(meta: &std::fs::Metadata) -> i64 {
    meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs() as i64)
}

#[derive(Default)]
struct WalkPart {
    dirs: Vec<DirScan>,
    dir_count: usize,
    hidden_skipped: usize,
    incomplete_dirs: Vec<String>,
    sync_conflicts_skipped: usize,
    errors: Vec<String>,
}

impl WalkPart {
    fn merge(&mut self, other: WalkPart) {
        self.dirs.extend(other.dirs);
        self.dir_count += other.dir_count;
        self.hidden_skipped += other.hidden_skipped;
        self.incomplete_dirs.extend(other.incomplete_dirs);
        self.sync_conflicts_skipped += other.sync_conflicts_skipped;
        self.errors.extend(other.errors);
    }
}

/// Lists one directory. Returns its sub-directories for the caller to descend into.
fn list_dir(abs: &Path, rel: &str, depth: usize, part: &mut WalkPart) -> Vec<(PathBuf, String)> {
    part.dir_count += 1;
    let entries = match std::fs::read_dir(abs) {
        Ok(e) => e,
        Err(e) => {
            part.errors.push(format!("{rel}: {e}"));
            return Vec::new();
        }
    };
    let mut scan = DirScan { rel: rel.to_string(), depth, ..DirScan::default() };
    let mut subdirs = Vec::new();
    let mut hidden = 0;
    let mut conflicts = 0;
    let mut incomplete = false;
    for entry in entries {
        let entry = match entry {
            Ok(e) => e,
            Err(e) => {
                part.errors.push(format!("{rel}: {e}"));
                continue;
            }
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        if name == INCOMPLETE_MARKER {
            incomplete = true;
            continue;
        }
        if name.starts_with('.') {
            hidden += 1;
            continue;
        }
        let Ok(file_type) = entry.file_type() else {
            part.errors.push(format!("{rel}/{name}: no file type"));
            continue;
        };
        if file_type.is_dir() {
            let child_rel = if rel.is_empty() { name } else { format!("{rel}/{name}") };
            subdirs.push((entry.path(), child_rel));
            continue;
        }
        if name.contains(".sync-conflict-") || name.starts_with("~syncthing~") {
            conflicts += 1;
            continue;
        }
        let ext = extension(&name).unwrap_or("").to_ascii_lowercase();
        if let Some(format) = Format::from_ext(&ext) {
            match entry.metadata() {
                Ok(meta) => scan.audio.push(FileEntry { name, format, size: meta.len(), mtime: mtime_secs(&meta) }),
                Err(e) => part.errors.push(format!("{rel}/{name}: {e}")),
            }
        } else if ext == "lrc" {
            scan.lrc.push(name);
        } else if matches!(ext.as_str(), "jpg" | "jpeg" | "png" | "webp") {
            scan.images.push(name);
        } else {
            scan.other.push(name);
        }
    }
    part.hidden_skipped += hidden;
    part.sync_conflicts_skipped += conflicts;
    if incomplete {
        // The whole album is skipped, including anything below it.
        part.incomplete_dirs.push(rel.to_string());
        return Vec::new();
    }
    if !(scan.audio.is_empty() && scan.lrc.is_empty() && scan.images.is_empty() && scan.other.is_empty()) {
        scan.audio.sort_by(|a, b| a.name.cmp(&b.name));
        part.dirs.push(scan);
    }
    subdirs
}

fn walk_tree(abs: &Path, rel: &str, depth: usize, part: &mut WalkPart) {
    for (child_abs, child_rel) in list_dir(abs, rel, depth, part) {
        walk_tree(&child_abs, &child_rel, depth + 1, part);
    }
}

/// Walks the tree below `root`. Top-level folders are walked in parallel.
pub fn walk(root: &Path) -> Walk {
    let mut top = WalkPart::default();
    let subdirs = list_dir(root, "", 0, &mut top);
    let parts: Vec<WalkPart> = subdirs
        .par_iter()
        .map(|(abs, rel)| {
            let mut part = WalkPart::default();
            walk_tree(abs, rel, 1, &mut part);
            part
        })
        .collect();
    for part in parts {
        top.merge(part);
    }
    top.dirs.sort_by(|a, b| a.rel.cmp(&b.rel));
    top.incomplete_dirs.sort();
    Walk {
        root: root.to_path_buf(),
        dirs: top.dirs,
        dir_count: top.dir_count,
        hidden_skipped: top.hidden_skipped,
        incomplete_dirs: top.incomplete_dirs,
        sync_conflicts_skipped: top.sync_conflicts_skipped,
        errors: top.errors,
    }
}

/// Everything read from one audio file.
#[derive(Clone, Debug, Default)]
pub struct RawFile {
    /// Tag items in file order. Vorbis comment keys are upper-cased; ID3v2 frames are named
    /// by frame ID (`TIT2`, `TXXX:description`, `UFID:owner`).
    pub tags: Vec<(String, String)>,
    pub duration_ms: u32,
    pub header_gain_q8: i16,
    pub sample_rate: u32,
    pub channels: u8,
    pub bit_depth: u8,
    /// Embedded pictures (only counted when cover art reading is on).
    pub pictures: u32,
    /// Tag containers found besides the expected one (`ID3v2 in FLAC`, `ID3v1`, `APE`).
    pub extra_tags: Vec<&'static str>,
}

#[derive(Clone, Copy, Debug)]
pub struct ReadOptions {
    /// Read audio properties (duration). For Opus this needs the last page of the file.
    pub properties: bool,
    /// Decode embedded pictures (slow; only for the tag report).
    pub pictures: bool,
}

impl Default for ReadOptions {
    fn default() -> Self {
        ReadOptions { properties: true, pictures: false }
    }
}

fn millis(d: Duration) -> u32 {
    d.as_millis().min(u128::from(u32::MAX)) as u32
}

/// Reads tags and properties of one file with lofty's format-specific readers, so that the
/// raw keys and repeated values are seen exactly as stored.
pub fn read_file(path: &Path, format: Format, opts: ReadOptions) -> Result<RawFile, String> {
    let file = File::open(path).map_err(|e| e.to_string())?;
    let mut reader = BufReader::new(file);
    let parse = ParseOptions::new().read_properties(opts.properties).read_cover_art(opts.pictures);
    let mut raw = RawFile::default();
    match format {
        Format::Opus => {
            let f = OpusFile::read_from(&mut reader, parse).map_err(|e| e.to_string())?;
            let vc = f.vorbis_comments();
            raw.tags = vc.items().map(|(k, v)| (k.to_ascii_uppercase(), v.to_string())).collect();
            raw.pictures = vc.pictures().len() as u32;
            let p = f.properties();
            raw.duration_ms = millis(p.duration());
            raw.header_gain_q8 = (p.output_gain_db() * 256.0).round() as i16;
            raw.sample_rate = p.input_sample_rate();
            raw.channels = p.channels();
        }
        Format::Flac => {
            let f = FlacFile::read_from(&mut reader, parse).map_err(|e| e.to_string())?;
            if let Some(vc) = f.vorbis_comments() {
                raw.tags = vc.items().map(|(k, v)| (k.to_ascii_uppercase(), v.to_string())).collect();
                raw.pictures = vc.pictures().len() as u32;
            }
            raw.pictures += f.pictures().len() as u32;
            if f.id3v2().is_some() {
                raw.extra_tags.push("ID3v2 in FLAC");
            }
            let p = f.properties();
            raw.duration_ms = millis(p.duration());
            raw.sample_rate = p.sample_rate();
            raw.channels = p.channels();
            raw.bit_depth = p.bit_depth();
        }
        Format::Mp3 => {
            let f = MpegFile::read_from(&mut reader, parse).map_err(|e| e.to_string())?;
            if let Some(tag) = f.id3v2() {
                for frame in tag {
                    push_id3_frame(frame, &mut raw);
                }
            }
            if f.id3v1().is_some() {
                raw.extra_tags.push("ID3v1");
            }
            if f.ape().is_some() {
                raw.extra_tags.push("APE");
            }
            let p = f.properties();
            raw.duration_ms = millis(p.duration());
            raw.sample_rate = p.sample_rate();
            raw.channels = p.channels();
        }
    }
    Ok(raw)
}

fn push_id3_frame(frame: &Frame<'_>, raw: &mut RawFile) {
    let id = frame.id_str();
    let mut push_values = |key: String, text: &str| {
        // ID3v2.4 separates multiple values with NUL.
        for value in text.split('\0').filter(|v| !v.is_empty()) {
            raw.tags.push((key.clone(), value.to_string()));
        }
    };
    match frame {
        Frame::Text(f) => push_values(id.to_string(), &f.value),
        Frame::UserText(f) => push_values(format!("TXXX:{}", f.description), &f.content),
        Frame::Timestamp(f) => push_values(id.to_string(), &f.timestamp.to_string()),
        Frame::UniqueFileIdentifier(f) => {
            push_values(format!("UFID:{}", f.owner), &String::from_utf8_lossy(&f.identifier))
        }
        Frame::Comment(f) => push_values(format!("COMM:{}", f.description), &f.content),
        Frame::Picture(_) => raw.pictures += 1,
        _ => raw.tags.push((id.to_string(), String::new())),
    }
}

/// Maps a raw key to the Vorbis-comment name the model builder understands.
fn canonical_key(format: Format, key: &str) -> Option<&str> {
    if format != Format::Mp3 {
        return Some(key);
    }
    Some(match key {
        "TIT2" => "TITLE",
        "TPE1" => "ARTIST",
        "TPE2" => "ALBUMARTIST",
        "TALB" => "ALBUM",
        "TRCK" => "TRACKNUMBER",
        "TPOS" => "DISCNUMBER",
        "TDRC" | "TYER" => "DATE",
        "TDOR" | "TORY" => "ORIGINALDATE",
        "TCON" => "GENRE",
        "TSOP" => "ARTISTSORT",
        "TSO2" => "ALBUMARTISTSORT",
        "UFID:http://musicbrainz.org" => "MUSICBRAINZ_TRACKID",
        _ => {
            let desc = key.strip_prefix("TXXX:")?;
            if desc.eq_ignore_ascii_case("ARTISTS") {
                "ARTISTS"
            } else if desc.eq_ignore_ascii_case("ALBUMARTISTSORT") {
                "ALBUMARTISTSORT"
            } else if desc.eq_ignore_ascii_case("originalyear") {
                "ORIGINALYEAR"
            } else if desc.eq_ignore_ascii_case("MusicBrainz Album Id") {
                "MUSICBRAINZ_ALBUMID"
            } else if desc.eq_ignore_ascii_case("MusicBrainz Release Group Id") {
                "MUSICBRAINZ_RELEASEGROUPID"
            } else if desc.eq_ignore_ascii_case("MusicBrainz Release Track Id") {
                "MUSICBRAINZ_RELEASETRACKID"
            } else if desc.eq_ignore_ascii_case("MusicBrainz Artist Id") {
                "MUSICBRAINZ_ARTISTID"
            } else if desc.eq_ignore_ascii_case("MusicBrainz Album Artist Id") {
                "MUSICBRAINZ_ALBUMARTISTID"
            } else if desc.eq_ignore_ascii_case("REPLAYGAIN_TRACK_GAIN") {
                "REPLAYGAIN_TRACK_GAIN"
            } else if desc.eq_ignore_ascii_case("REPLAYGAIN_ALBUM_GAIN") {
                "REPLAYGAIN_ALBUM_GAIN"
            } else if desc.eq_ignore_ascii_case("REPLAYGAIN_TRACK_PEAK") {
                "REPLAYGAIN_TRACK_PEAK"
            } else if desc.eq_ignore_ascii_case("REPLAYGAIN_ALBUM_PEAK") {
                "REPLAYGAIN_ALBUM_PEAK"
            } else {
                return None;
            }
        }
    })
}

/// Tag values of one file, grouped by canonical key.
pub struct TagView<'a> {
    map: HashMap<&'a str, Vec<&'a str>>,
}

impl<'a> TagView<'a> {
    pub fn new(format: Format, raw: &'a RawFile) -> TagView<'a> {
        let mut map: HashMap<&str, Vec<&str>> = HashMap::new();
        for (key, value) in &raw.tags {
            if let Some(canon) = canonical_key(format, key) {
                map.entry(canon).or_default().push(value.as_str());
            }
        }
        TagView { map }
    }

    pub fn all(&self, key: &str) -> &[&'a str] {
        self.map.get(key).map_or(&[], |v| v.as_slice())
    }

    pub fn first(&self, key: &str) -> Option<&'a str> {
        self.all(key).iter().copied().find(|v| !v.trim().is_empty())
    }

    fn owned(&self, key: &str) -> Option<String> {
        self.first(key).map(|v| v.trim().to_string())
    }
}

/// Parses `7` or `7/12` into the number before the slash.
pub fn parse_number(value: &str) -> Option<u16> {
    value.split('/').next()?.trim().parse().ok()
}

/// Parses a `REPLAYGAIN_*_GAIN` value such as `-6.92 dB`.
pub fn parse_replaygain_db(value: &str) -> Option<f32> {
    let v = value.trim();
    let v = v.strip_suffix("dB").or_else(|| v.strip_suffix("db")).or_else(|| v.strip_suffix("DB")).unwrap_or(v);
    v.trim().parse().ok()
}

/// Parses an `R128_*_GAIN` value: a Q7.8 integer, so `-1766` is -6.9 dB.
pub fn parse_r128_db(value: &str) -> Option<f32> {
    let q: i32 = value.trim().parse().ok()?;
    (i32::from(i16::MIN)..=i32::from(i16::MAX)).contains(&q).then_some(q as f32 / 256.0)
}

pub fn gain_from_tags(tags: &TagView<'_>, header_gain_q8: i16) -> Gain {
    let mut gain = Gain { header_gain_q8, ..Gain::default() };
    let r128_track = tags.first("R128_TRACK_GAIN").and_then(parse_r128_db);
    let r128_album = tags.first("R128_ALBUM_GAIN").and_then(parse_r128_db);
    if r128_track.is_some() || r128_album.is_some() {
        gain.kind = GainKind::R128;
        gain.track_gain_db = r128_track;
        gain.album_gain_db = r128_album;
        return gain;
    }
    let rg_track = tags.first("REPLAYGAIN_TRACK_GAIN").and_then(parse_replaygain_db);
    let rg_album = tags.first("REPLAYGAIN_ALBUM_GAIN").and_then(parse_replaygain_db);
    if rg_track.is_some() || rg_album.is_some() {
        gain.kind = GainKind::ReplayGain;
        gain.track_gain_db = rg_track;
        gain.album_gain_db = rg_album;
        gain.track_peak = tags.first("REPLAYGAIN_TRACK_PEAK").and_then(|v| v.trim().parse().ok());
        gain.album_peak = tags.first("REPLAYGAIN_ALBUM_PEAK").and_then(|v| v.trim().parse().ok());
    }
    gain
}

/// Parts of a file name following `<disc>-<NN>. [<artist> - ]<title>.<ext>`.
#[derive(Debug, PartialEq, Eq)]
pub struct FileNameParts<'a> {
    pub disc: u16,
    pub track: u16,
    /// Everything after `. `, without the extension.
    pub rest: &'a str,
}

pub fn parse_file_name(name: &str) -> Option<FileNameParts<'_>> {
    let stem = stem(name);
    let (numbers, rest) = stem.split_once(". ")?;
    let (disc, track) = numbers.split_once('-')?;
    let all_digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if !all_digits(disc) || !all_digits(track) {
        return None;
    }
    Some(FileNameParts { disc: disc.parse().ok()?, track: track.parse().ok()?, rest })
}

/// Parts of an album folder name following `<YYYY> - <album>`.
pub fn parse_album_dir(name: &str) -> Option<(u16, &str)> {
    let (year, title) = name.split_once(" - ")?;
    if year.len() != 4 || !year.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some((year.parse().ok()?, title))
}

/// A scanned audio file: where it is and what was read from it.
#[derive(Clone, Debug)]
pub struct ScannedFile {
    /// Index into `Walk::dirs`.
    pub dir: usize,
    pub entry: FileEntry,
    pub raw: Result<RawFile, String>,
}

/// Reads the tags of every audio file found by the walk, in parallel.
pub fn read_all(walk: &Walk, opts: ReadOptions) -> Vec<ScannedFile> {
    let jobs: Vec<(usize, &FileEntry)> =
        walk.dirs.iter().enumerate().flat_map(|(i, d)| d.audio.iter().map(move |f| (i, f))).collect();
    jobs.par_iter()
        .map(|&(dir, entry)| {
            let path = walk.root.join(&walk.dirs[dir].rel).join(&entry.name);
            ScannedFile { dir, entry: entry.clone(), raw: read_file(&path, entry.format, opts) }
        })
        .collect()
}

struct Interner {
    names: Vec<String>,
    index: HashMap<String, u16>,
}

impl Interner {
    fn new() -> Interner {
        Interner { names: Vec::new(), index: HashMap::new() }
    }

    fn intern(&mut self, name: &str) -> u16 {
        if let Some(&i) = self.index.get(name) {
            return i;
        }
        let i = self.names.len().min(usize::from(u16::MAX)) as u16;
        self.names.push(name.to_string());
        self.index.insert(name.to_string(), i);
        i
    }
}

fn mbids(values: &[&str]) -> Vec<Mbid> {
    values.iter().filter_map(|v| Mbid::parse(v)).collect()
}

/// Builds the model. A folder is an album; a folder whose tracks carry different
/// `MUSICBRAINZ_ALBUMID` values is split into one album per release.
pub fn build_library(walk: &Walk, files: &[ScannedFile]) -> Library {
    struct Pending {
        dir: usize,
        album_key: Option<Mbid>,
        track: Track,
        album_title: String,
        album_artist: String,
        album_artist_sort: Option<String>,
        mb_release_group: Option<Mbid>,
        mb_album_artists: Vec<Mbid>,
    }

    let mut genres = Interner::new();
    let mut pending: Vec<Pending> = Vec::with_capacity(files.len());

    for file in files {
        let Ok(raw) = &file.raw else { continue };
        let dir = &walk.dirs[file.dir];
        let tags = TagView::new(file.entry.format, raw);
        let from_name = parse_file_name(&file.entry.name);
        let title = tags.owned("TITLE").unwrap_or_else(|| match &from_name {
            Some(p) => p.rest.to_string(),
            None => stem(&file.entry.name).to_string(),
        });
        let artist = tags.owned("ARTIST").unwrap_or_default();
        let mut artists: Vec<String> =
            tags.all("ARTISTS").iter().map(|v| v.trim().to_string()).filter(|v| !v.is_empty()).collect();
        if artists.len() == 1 && artists[0] == artist {
            artists.clear();
        }
        let album_artist = tags.owned("ALBUMARTIST").unwrap_or_else(|| artist.clone());
        let lrc_name = format!("{}.lrc", stem(&file.entry.name));
        let track = Track {
            album: 0,
            file_name: file.entry.name.clone(),
            format: file.entry.format,
            size: file.entry.size,
            mtime: file.entry.mtime,
            title,
            artist,
            artists,
            artist_sort: tags.owned("ARTISTSORT"),
            disc: tags.first("DISCNUMBER").and_then(parse_number).or(from_name.as_ref().map(|p| p.disc)).unwrap_or(0),
            track: tags
                .first("TRACKNUMBER")
                .and_then(parse_number)
                .or(from_name.as_ref().map(|p| p.track))
                .unwrap_or(0),
            duration_ms: raw.duration_ms,
            mb_recording: tags.first("MUSICBRAINZ_TRACKID").and_then(Mbid::parse),
            mb_track: tags.first("MUSICBRAINZ_RELEASETRACKID").and_then(Mbid::parse),
            mb_artists: mbids(tags.all("MUSICBRAINZ_ARTISTID")),
            genres: tags
                .all("GENRE")
                .iter()
                .filter(|g| !g.trim().is_empty())
                .map(|g| genres.intern(g.trim()))
                .collect(),
            date: tags.owned("DATE"),
            original_date: tags.owned("ORIGINALDATE").or_else(|| tags.owned("ORIGINALYEAR")),
            gain: gain_from_tags(&tags, raw.header_gain_q8),
            has_lrc: dir.lrc.iter().any(|l| *l == lrc_name),
        };
        let dir_name = dir.rel.rsplit('/').next().unwrap_or(&dir.rel);
        pending.push(Pending {
            dir: file.dir,
            album_key: tags.first("MUSICBRAINZ_ALBUMID").and_then(Mbid::parse),
            track,
            album_title: tags
                .owned("ALBUM")
                .unwrap_or_else(|| parse_album_dir(dir_name).map_or(dir_name, |(_, t)| t).to_string()),
            album_artist,
            album_artist_sort: tags.owned("ALBUMARTISTSORT"),
            mb_release_group: tags.first("MUSICBRAINZ_RELEASEGROUPID").and_then(Mbid::parse),
            mb_album_artists: mbids(tags.all("MUSICBRAINZ_ALBUMARTISTID")),
        });
    }

    pending.sort_by(|a, b| {
        (a.dir, a.album_key, a.track.disc, a.track.track, &a.track.file_name).cmp(&(
            b.dir,
            b.album_key,
            b.track.disc,
            b.track.track,
            &b.track.file_name,
        ))
    });

    let mut lib = Library { root: walk.root.to_string_lossy().into_owned(), ..Library::default() };
    let mut artist_index: HashMap<String, u32> = HashMap::new();
    let mut artist_of = |lib: &mut Library, name: &str| -> u32 {
        if let Some(&i) = artist_index.get(name) {
            return i;
        }
        let i = lib.artists.len() as u32;
        lib.artists.push(Artist { name: name.to_string(), ..Artist::default() });
        artist_index.insert(name.to_string(), i);
        i
    };

    let mut current: Option<(usize, Option<Mbid>)> = None;
    for p in pending {
        let key = (p.dir, p.album_key);
        if current != Some(key) {
            current = Some(key);
            let dir = &walk.dirs[p.dir];
            let dir_name = dir.rel.rsplit('/').next().unwrap_or(&dir.rel);
            let artist = artist_of(&mut lib, &p.album_artist);
            let a = &mut lib.artists[artist as usize];
            a.album_count += 1;
            if a.sort_name.is_none() {
                a.sort_name = p.album_artist_sort.clone();
            }
            if a.mbid.is_none() && p.mb_album_artists.len() == 1 {
                a.mbid = Some(p.mb_album_artists[0]);
            }
            lib.albums.push(Album {
                dir: dir.rel.clone(),
                title: p.album_title,
                album_artist: p.album_artist,
                album_artist_sort: p.album_artist_sort,
                artist,
                date: p.track.date.clone(),
                original_date: p.track.original_date.clone(),
                folder_year: parse_album_dir(dir_name).map(|(y, _)| y),
                mb_album: p.album_key,
                mb_release_group: p.mb_release_group,
                mb_album_artists: p.mb_album_artists,
                genres: Vec::new(),
                has_cover: dir.images.iter().any(|i| i == "cover.jpg"),
                first_track: lib.tracks.len() as u32,
                track_count: 0,
                disc_count: 0,
            });
        }
        let album_idx = lib.albums.len() - 1;
        let mut track = p.track;
        track.album = album_idx as u32;

        let names: Vec<&str> = if track.artists.is_empty() {
            vec![track.artist.as_str()]
        } else {
            track.artists.iter().map(String::as_str).collect()
        };
        for (i, name) in names.iter().enumerate() {
            if name.is_empty() {
                continue;
            }
            let idx = artist_of(&mut lib, name);
            let a = &mut lib.artists[idx as usize];
            a.track_count += 1;
            if a.mbid.is_none() && track.mb_artists.len() == names.len() {
                a.mbid = Some(track.mb_artists[i]);
            }
            if a.sort_name.is_none() && names.len() == 1 {
                a.sort_name = track.artist_sort.clone();
            }
        }

        let album = &mut lib.albums[album_idx];
        album.track_count += 1;
        album.disc_count = album.disc_count.max(track.disc);
        for &g in &track.genres {
            if !album.genres.contains(&g) {
                album.genres.push(g);
            }
        }
        lib.tracks.push(track);
    }
    lib.genres = genres.names;
    lib
}

/// Result of reading every `.lrc` file below the root.
#[derive(Default)]
pub struct LyricsScan {
    pub store: LyricsStore,
    /// Per parsed file: path relative to the root and what it contained.
    pub parsed: Vec<(String, LrcStats, Vec<(String, String)>, usize)>,
    /// Files that could not be used: path and reason.
    pub failed: Vec<(String, String)>,
    /// `.lrc` files without a track of the same name.
    pub orphans: Vec<String>,
    pub bytes_read: u64,
}

/// Reads and parses every `.lrc` file. Lyrics are attached to the track with the same
/// file stem in the same folder.
pub fn read_lyrics(walk: &Walk, lib: &Library) -> LyricsScan {
    let mut track_by_path: HashMap<(&str, &str), u32> = HashMap::with_capacity(lib.tracks.len());
    for (i, t) in lib.tracks.iter().enumerate() {
        let dir = lib.albums[t.album as usize].dir.as_str();
        track_by_path.insert((dir, stem(&t.file_name)), i as u32);
    }
    let jobs: Vec<(&DirScan, &String)> = walk.dirs.iter().flat_map(|d| d.lrc.iter().map(move |l| (d, l))).collect();

    enum Outcome {
        Parsed(Option<u32>, lrc::Lrc, u64),
        Failed(String),
    }
    let results: Vec<(String, Outcome)> = jobs
        .par_iter()
        .map(|&(dir, name)| {
            let rel = format!("{}/{}", dir.rel, name);
            let path = walk.root.join(&dir.rel).join(name);
            let size = std::fs::metadata(&path).map_or(0, |m| m.len());
            let outcome = match lrc::read_file(&path) {
                LrcFile::Parsed(parsed) => {
                    let track = track_by_path.get(&(dir.rel.as_str(), stem(name))).copied();
                    Outcome::Parsed(track, parsed, size)
                }
                LrcFile::BadEncoding(why) => Outcome::Failed(why.to_string()),
                LrcFile::Unreadable(why) => Outcome::Failed(format!("unreadable: {why}")),
            };
            (rel, outcome)
        })
        .collect();

    let mut scan = LyricsScan::default();
    let mut seen: HashSet<u32> = HashSet::new();
    for (rel, outcome) in results {
        match outcome {
            Outcome::Failed(why) => scan.failed.push((rel, why)),
            Outcome::Parsed(track, parsed, size) => {
                scan.bytes_read += size;
                let line_count = parsed.lines.len();
                if line_count == 0 {
                    scan.failed.push((rel.clone(), "no timed lines".to_string()));
                }
                match track {
                    Some(track) if line_count > 0 && seen.insert(track) => {
                        scan.store.tracks.push(TrackLyrics { track, offset_ms: parsed.offset_ms, lines: parsed.lines });
                    }
                    Some(_) => {}
                    None => scan.orphans.push(rel.clone()),
                }
                scan.parsed.push((rel, parsed.stats, parsed.meta, line_count));
            }
        }
    }
    scan.store.tracks.sort_by_key(|t| t.track);
    scan
}

/// A complete scan with the time each phase took.
pub struct ScanResult {
    pub walk: Walk,
    pub files: Vec<ScannedFile>,
    pub library: Library,
    pub lyrics: LyricsScan,
    pub walk_time: Duration,
    pub tags_time: Duration,
    pub build_time: Duration,
    pub lyrics_time: Duration,
}

impl ScanResult {
    pub fn unreadable(&self) -> impl Iterator<Item = (String, &str)> + '_ {
        self.files.iter().filter_map(|f| {
            let err = f.raw.as_ref().err()?;
            Some((format!("{}/{}", self.walk.dirs[f.dir].rel, f.entry.name), err.as_str()))
        })
    }
}

pub fn scan(root: &Path, opts: ReadOptions, with_lyrics: bool) -> ScanResult {
    let t = Instant::now();
    let walk = walk(root);
    let walk_time = t.elapsed();

    let t = Instant::now();
    let files = read_all(&walk, opts);
    let tags_time = t.elapsed();

    let t = Instant::now();
    let library = build_library(&walk, &files);
    let build_time = t.elapsed();

    let t = Instant::now();
    let lyrics = if with_lyrics { read_lyrics(&walk, &library) } else { LyricsScan::default() };
    let lyrics_time = t.elapsed();

    ScanResult { walk, files, library, lyrics, walk_time, tags_time, build_time, lyrics_time }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_names() {
        assert_eq!(parse_file_name("1-04. Lanterns.opus"), Some(FileNameParts { disc: 1, track: 4, rest: "Lanterns" }));
        assert_eq!(
            parse_file_name("2-11. The Tin Foxes - Quiet Water.flac"),
            Some(FileNameParts { disc: 2, track: 11, rest: "The Tin Foxes - Quiet Water" })
        );
        assert_eq!(parse_file_name("1-104. Vol. 2 ends.opus").map(|p| (p.track, p.rest)), Some((104, "Vol. 2 ends")));
        assert_eq!(parse_file_name("04. Lanterns.opus"), None);
        assert_eq!(parse_file_name("Lanterns.opus"), None);
        assert_eq!(parse_file_name("a-04. Lanterns.opus"), None);
    }

    #[test]
    fn album_dirs() {
        assert_eq!(parse_album_dir("1997 - Quiet Water"), Some((1997, "Quiet Water")));
        assert_eq!(parse_album_dir("2001 - A - B"), Some((2001, "A - B")));
        assert_eq!(parse_album_dir("Quiet Water"), None);
        assert_eq!(parse_album_dir("97 - Quiet Water"), None);
    }

    #[test]
    fn extensions_and_stems() {
        assert_eq!(extension("1-01. A.B.opus"), Some("opus"));
        assert_eq!(extension(".hidden"), None);
        assert_eq!(extension("noext"), None);
        assert_eq!(stem("1-01. A.B.opus"), "1-01. A.B");
        assert_eq!(stem("noext"), "noext");
    }

    #[test]
    fn numbers_and_gain() {
        assert_eq!(parse_number("7"), Some(7));
        assert_eq!(parse_number("7/12"), Some(7));
        assert_eq!(parse_number(" 03 "), Some(3));
        assert_eq!(parse_number("x"), None);
        assert_eq!(parse_replaygain_db("-6.92 dB"), Some(-6.92));
        assert_eq!(parse_replaygain_db("+1.5"), Some(1.5));
        assert_eq!(parse_r128_db("-1766"), Some(-1766.0 / 256.0));
        assert_eq!(parse_r128_db("99999"), None);
        assert_eq!(parse_r128_db("-6.9 dB"), None);
    }

    fn raw(tags: &[(&str, &str)]) -> RawFile {
        RawFile { tags: tags.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(), ..RawFile::default() }
    }

    #[test]
    fn gain_prefers_r128_and_reads_replaygain() {
        let r = raw(&[("R128_TRACK_GAIN", "-512"), ("R128_ALBUM_GAIN", "256")]);
        let g = gain_from_tags(&TagView::new(Format::Opus, &r), 0);
        assert_eq!(g.kind, GainKind::R128);
        assert_eq!(g.track_gain_db, Some(-2.0));
        assert_eq!(g.album_gain_db, Some(1.0));

        let r = raw(&[
            ("REPLAYGAIN_TRACK_GAIN", "-6.27 dB"),
            ("REPLAYGAIN_ALBUM_GAIN", "-6.92 dB"),
            ("REPLAYGAIN_TRACK_PEAK", "0.999023"),
        ]);
        let g = gain_from_tags(&TagView::new(Format::Flac, &r), 0);
        assert_eq!(g.kind, GainKind::ReplayGain);
        assert_eq!(g.track_gain_db, Some(-6.27));
        assert_eq!(g.track_peak, Some(0.999023));
        assert_eq!(g.album_peak, None);

        let g = gain_from_tags(&TagView::new(Format::Opus, &raw(&[])), 0);
        assert_eq!(g.kind, GainKind::None);
    }

    fn entry(name: &str) -> FileEntry {
        FileEntry { name: name.to_string(), format: Format::Opus, size: 1, mtime: 1 }
    }

    #[test]
    fn model_groups_by_folder_and_release() {
        let walk = Walk {
            root: PathBuf::from("/music"),
            dirs: vec![DirScan {
                rel: "The Tin Foxes/1997 - Quiet Water".to_string(),
                depth: 2,
                audio: vec![entry("1-02. Lanterns.opus"), entry("1-01. Harbor.opus"), entry("x.opus")],
                lrc: vec!["1-01. Harbor.lrc".to_string()],
                images: vec!["cover.jpg".to_string()],
                other: vec![],
            }],
            ..Walk::default()
        };
        let id_a = "0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0";
        let id_b = "1f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0";
        let common = [
            ("ALBUM", "Quiet Water"),
            ("ALBUMARTIST", "The Tin Foxes"),
            ("ARTIST", "The Tin Foxes & Mara Vale"),
            ("ARTISTS", "The Tin Foxes"),
            ("ARTISTS", "Mara Vale"),
            ("GENRE", "Dream Pop"),
            ("GENRE", "Slowcore"),
            ("DATE", "1997-03-11"),
        ];
        let mut tags_1 = common.to_vec();
        tags_1.extend([("TITLE", "Harbor"), ("TRACKNUMBER", "1"), ("DISCNUMBER", "1"), ("MUSICBRAINZ_ALBUMID", id_a)]);
        let mut tags_2 = common.to_vec();
        tags_2.extend([
            ("TITLE", "Lanterns"),
            ("TRACKNUMBER", "2/9"),
            ("DISCNUMBER", "1/1"),
            ("MUSICBRAINZ_ALBUMID", id_a),
        ]);
        let mut tags_3 = common.to_vec();
        tags_3.extend([("TITLE", "Stray"), ("MUSICBRAINZ_ALBUMID", id_b)]);
        let files = vec![
            ScannedFile { dir: 0, entry: entry("1-02. Lanterns.opus"), raw: Ok(raw(&tags_2)) },
            ScannedFile { dir: 0, entry: entry("1-01. Harbor.opus"), raw: Ok(raw(&tags_1)) },
            ScannedFile { dir: 0, entry: entry("x.opus"), raw: Ok(raw(&tags_3)) },
            ScannedFile { dir: 0, entry: entry("broken.opus"), raw: Err("truncated".to_string()) },
        ];
        let lib = build_library(&walk, &files);

        assert_eq!(lib.albums.len(), 2, "two releases in one folder are two albums");
        assert_eq!(lib.tracks.len(), 3);
        let album = &lib.albums[0];
        assert_eq!(album.title, "Quiet Water");
        assert_eq!(album.folder_year, Some(1997));
        assert!(album.has_cover);
        assert_eq!((album.first_track, album.track_count), (0, 2));
        assert_eq!(lib.tracks[0].title, "Harbor");
        assert!(lib.tracks[0].has_lrc);
        assert_eq!(lib.tracks[1].title, "Lanterns");
        assert_eq!((lib.tracks[1].disc, lib.tracks[1].track), (1, 2));
        assert!(!lib.tracks[1].has_lrc);
        assert_eq!(lib.tracks[1].artists, vec!["The Tin Foxes", "Mara Vale"]);
        assert_eq!(lib.genres, vec!["Dream Pop", "Slowcore"]);
        assert_eq!(album.genres, vec![0, 1]);

        let names: Vec<&str> = lib.artists.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, vec!["The Tin Foxes", "Mara Vale"]);
        assert_eq!(lib.artists[0].album_count, 2);
        assert_eq!(lib.artists[1].track_count, 3);
    }
}
