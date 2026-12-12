//! File and folder names: which ones the scanner skips, and what a name says about a
//! track or an album when the tags do not.
//!
//! The layout the library is written for is
//! `<album artist>/<YYYY> - <album>/<disc>-<NN>. [<artist> - ]<title>.<ext>`. Names are
//! only ever a fallback for missing tags, and the artist folder is never used at all: one
//! folder can hold albums credited under different spellings.

use std::borrow::Cow;

use unicode_normalization::{UnicodeNormalization, is_nfc};

/// Marker file written into an album folder while the album is still being prepared. A
/// folder that contains it is skipped together with everything below it.
pub const INCOMPLETE_MARKER: &str = ".korg-incomplete";

/// Files a desktop can leave behind even on a bare mount point.
const DESKTOP_METADATA: &[&str] = &[
    ".honeyamp",
    ".DS_Store",
    ".AppleDouble",
    ".AppleDB",
    ".AppleDesktop",
    ".Spotlight-V100",
    ".fseventsd",
    ".Trashes",
    ".Trash",
    ".TemporaryItems",
    ".DocumentRevisions-V100",
    ".VolumeIcon.icns",
    ".directory",
];

/// A journal and desktop metadata alone don't show that the music drive is
/// present. A Syncthing folder marker, in contrast, identifies a sync folder.
pub fn is_root_metadata(name: &str) -> bool {
    name.starts_with("._")
        || name.starts_with(".Trash-")
        || name.eq_ignore_ascii_case("Thumbs.db")
        || name.eq_ignore_ascii_case("desktop.ini")
        || DESKTOP_METADATA.contains(&name)
}

/// Whether the scanner skips a file or folder of this name silently, because a tool
/// created it: Syncthing's folder marker, version archive, ignore file and temporary
/// files (`.stfolder`, `.stversions`, `.stignore`, `.syncthing.*`, `~syncthing~*`), its
/// conflict copies (`*.sync-conflict-*`), the incomplete marker, and the leftovers of
/// macOS, Windows and desktop environments (`.DS_Store`, `._*`, `.Trash-1000`,
/// `.Spotlight-V100`, `Thumbs.db` and the like).
///
/// Any other name is scanned, a leading dot or not: a music library has no reason to
/// hide music, and real names such as `.38 Special` start with a dot.
pub fn is_ignored(name: &str) -> bool {
    name.starts_with(".syncthing.")
        || name.starts_with("~syncthing~")
        || name.contains(".sync-conflict-")
        || name == INCOMPLETE_MARKER
        || matches!(name, ".stfolder" | ".stversions" | ".stignore")
        || is_root_metadata(name)
}

/// Splits a file name into stem and extension. A name without a dot, or with nothing but
/// a leading dot, has no extension.
pub fn split_extension(name: &str) -> (&str, Option<&str>) {
    match name.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() && !extension.is_empty() => (stem, Some(extension)),
        _ => (name, None),
    }
}

/// The name in Unicode normalization form C. File systems disagree on the form they
/// store (macOS prefers decomposed names), so names are composed before they are shown or
/// compared with each other.
pub fn nfc(name: &str) -> Cow<'_, str> {
    if is_nfc(name) { Cow::Borrowed(name) } else { Cow::Owned(name.nfc().collect()) }
}

/// What a track's file name says, for `<disc>-<NN>. <rest>` and `<NN>. <rest>` names.
#[derive(Debug, PartialEq, Eq)]
pub struct TrackFileName<'a> {
    /// The disc number, when the name starts with `<disc>-`.
    pub disc: Option<u16>,
    /// The track number.
    pub number: Option<u16>,
    /// What follows the numbers, without the extension: the title, on multi-artist albums
    /// preceded by `<artist> - `. The whole stem when the name has no numbers.
    pub rest: &'a str,
}

/// Reads disc and track number from a file name.
///
/// Understood: `1-04. Title.ext` (disc and track), `04. Title.ext`, `04 - Title.ext` and
/// `04 Title.ext` (track only). Anything else yields no numbers and the stem as `rest`.
pub fn parse_track_file_name(name: &str) -> TrackFileName<'_> {
    let (stem, _) = split_extension(name);
    let plain = TrackFileName { disc: None, number: None, rest: stem };

    // More than three digits is a year or a title, not a disc or track number.
    let first_len = stem.bytes().take_while(u8::is_ascii_digit).count();
    if first_len == 0 || first_len > 3 {
        return plain;
    }
    let (first, after_first) = stem.split_at(first_len);
    let Ok(first) = first.parse::<u16>() else { return plain };

    // `<disc>-<NN>. rest`
    if let Some(after_dash) = after_first.strip_prefix('-') {
        let second_len = after_dash.bytes().take_while(u8::is_ascii_digit).count();
        if (1..=4).contains(&second_len) {
            let (second, after_second) = after_dash.split_at(second_len);
            if let (Ok(number), Some(rest)) = (second.parse::<u16>(), after_second.strip_prefix(". ")) {
                return TrackFileName { disc: Some(first), number: Some(number), rest };
            }
        }
    }
    // `<NN>. rest`, `<NN> - rest`, `<NN> rest`
    let rest = after_first
        .strip_prefix(". ")
        .or_else(|| after_first.strip_prefix(" - "))
        .or_else(|| after_first.strip_prefix(' '));
    match rest {
        Some(rest) if !rest.trim().is_empty() => TrackFileName { disc: None, number: Some(first), rest: rest.trim() },
        _ => plain,
    }
}

/// Splits an album folder name of the form `<YYYY> - <album>` into year and title.
pub fn parse_album_dir_name(name: &str) -> Option<(u16, &str)> {
    let (year, title) = name.split_once(" - ")?;
    if year.len() != 4 || !year.bytes().all(|b| b.is_ascii_digit()) || title.trim().is_empty() {
        return None;
    }
    let year: u16 = year.parse().ok().filter(|&year| year > 0)?;
    Some((year, title.trim()))
}

/// The last component of a `/`-separated relative path.
pub fn last_component(dir: &str) -> &str {
    dir.rsplit('/').next().unwrap_or(dir)
}

/// How deep a relative folder lies below its root: 0 for the root itself, 1 for an artist
/// folder, 2 for an album folder.
pub fn depth(dir: &str) -> usize {
    if dir.is_empty() { 0 } else { dir.split('/').count() }
}

/// Whether `dir` is `ancestor` or lies below it. The empty path is the root and contains
/// everything.
pub fn is_within(dir: &str, ancestor: &str) -> bool {
    ancestor.is_empty()
        || dir == ancestor
        || (dir.len() > ancestor.len() && dir.starts_with(ancestor) && dir.as_bytes()[ancestor.len()] == b'/')
}

/// Rank of an image file as an album cover: lower is better, `None` is not a cover.
/// `cover.jpg` is the expected name; a few other common names are accepted after it.
pub fn cover_rank(name: &str) -> Option<u8> {
    let (stem, extension) = split_extension(name);
    let extension = extension?;
    let base = ["cover", "folder", "front"].iter().position(|b| stem.eq_ignore_ascii_case(b))?;
    let kind = ["jpg", "jpeg", "png"].iter().position(|e| extension.eq_ignore_ascii_case(e))?;
    u8::try_from(base * 3 + kind).ok()
}

/// Whether a file name has the `.lrc` extension.
pub fn is_lrc(name: &str) -> bool {
    split_extension(name).1.is_some_and(|extension| extension.eq_ignore_ascii_case("lrc"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ignore_rules() {
        for name in [
            ".stfolder",
            ".stversions",
            ".stignore",
            ".syncthing.1-01. Harbor.opus.tmp",
            "~syncthing~1-01. Harbor.opus.tmp",
            "1-01. Harbor.sync-conflict-20260101-120000-ABCDEFG.opus",
            "Quiet Water.sync-conflict-20260101-120000-ABCDEFG",
            ".DS_Store",
            "._1-01. Harbor.opus",
            ".Trash-1000",
            ".Spotlight-V100",
            "Thumbs.db",
            INCOMPLETE_MARKER,
        ] {
            assert!(is_ignored(name), "{name} must be ignored");
        }
        // Real names can start with a dot: they are scanned like any other.
        for name in [
            "1-01. Harbor.opus",
            "cover.jpg",
            "1997 - Quiet Water",
            "sync-conflict.opus",
            "a.tmp",
            ".hidden",
            "...And the Tin Foxes",
            ".38 Calibre",
            ".1-01. Harbor.opus",
        ] {
            assert!(!is_ignored(name), "{name} must be scanned");
        }
    }

    #[test]
    fn extensions() {
        assert_eq!(split_extension("1-01. A.B.opus"), ("1-01. A.B", Some("opus")));
        assert_eq!(split_extension(".hidden"), (".hidden", None));
        assert_eq!(split_extension("noext"), ("noext", None));
        assert_eq!(split_extension("dot."), ("dot.", None));
    }

    #[test]
    fn track_file_names() {
        let parsed = |name| {
            let p = parse_track_file_name(name);
            (p.disc, p.number, p.rest)
        };
        assert_eq!(parsed("1-04. Lanterns.opus"), (Some(1), Some(4), "Lanterns"));
        assert_eq!(
            parsed("2-11. The Tin Foxes - Quiet Water.flac"),
            (Some(2), Some(11), "The Tin Foxes - Quiet Water")
        );
        assert_eq!(parsed("1-104. Vol. 2 ends.opus"), (Some(1), Some(104), "Vol. 2 ends"));
        assert_eq!(parsed("04. Lanterns.opus"), (None, Some(4), "Lanterns"));
        assert_eq!(parsed("04 - Lanterns.mp3"), (None, Some(4), "Lanterns"));
        assert_eq!(parsed("04 Lanterns.mp3"), (None, Some(4), "Lanterns"));
        assert_eq!(parsed("Lanterns.opus"), (None, None, "Lanterns"));
        assert_eq!(parsed("a-04. Lanterns.opus"), (None, None, "a-04. Lanterns"));
        assert_eq!(parsed("1-. Lanterns.opus"), (None, None, "1-. Lanterns"));
        assert_eq!(parsed("1979.opus"), (None, None, "1979"));
        assert_eq!(parsed("1979 - Lanterns.opus"), (None, None, "1979 - Lanterns"));
        assert_eq!(parsed("7.opus"), (None, None, "7"));
        assert_eq!(parsed("1-02. Тихий свет.flac"), (Some(1), Some(2), "Тихий свет"));
    }

    #[test]
    fn album_dir_names() {
        assert_eq!(parse_album_dir_name("1997 - Quiet Water"), Some((1997, "Quiet Water")));
        assert_eq!(parse_album_dir_name("2001 - A - B"), Some((2001, "A - B")));
        assert_eq!(parse_album_dir_name("Quiet Water"), None);
        assert_eq!(parse_album_dir_name("97 - Quiet Water"), None);
        assert_eq!(parse_album_dir_name("0000 - Quiet Water"), None);
        assert_eq!(parse_album_dir_name("1997 -  "), None);
    }

    #[test]
    fn paths() {
        assert_eq!(last_component("The Tin Foxes/1997 - Quiet Water"), "1997 - Quiet Water");
        assert_eq!(last_component("solo"), "solo");
        assert_eq!(depth(""), 0);
        assert_eq!(depth("The Tin Foxes"), 1);
        assert_eq!(depth("The Tin Foxes/1997 - Quiet Water"), 2);
        assert!(is_within("a/b", "a"));
        assert!(is_within("a", "a"));
        assert!(is_within("a/b", ""));
        assert!(!is_within("ab", "a"));
        assert!(!is_within("a", "a/b"));
    }

    #[test]
    fn covers_and_lyrics() {
        assert_eq!(cover_rank("cover.jpg"), Some(0));
        assert_eq!(cover_rank("Cover.JPG"), Some(0));
        assert!(cover_rank("cover.png") > cover_rank("cover.jpg"));
        assert!(cover_rank("folder.jpg") > cover_rank("cover.png"));
        assert_eq!(cover_rank("back.jpg"), None);
        assert_eq!(cover_rank("cover.webp"), None);
        assert_eq!(cover_rank("cover"), None);
        assert!(is_lrc("1-01. Harbor.lrc"));
        assert!(is_lrc("1-01. Harbor.LRC"));
        assert!(!is_lrc("lrc"));
    }

    #[test]
    fn composed_form() {
        assert_eq!(nfc("Cafe\u{301}"), "Caf\u{e9}");
        assert!(matches!(nfc("plain"), Cow::Borrowed(_)));
    }
}
