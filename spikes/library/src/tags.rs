//! Tag and layout report: what the files in the library really contain.
//!
//! Everything here is printed to stdout only. It shows names from the scanned library, so
//! its output must not be saved inside the repository.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use unicode_normalization::is_nfc;

use crate::fold::fold;
use crate::model::Format;
use crate::scan::{
    ScanResult, ScannedFile, TagView, parse_album_dir, parse_file_name, parse_number, parse_r128_db,
    parse_replaygain_db, stem,
};

fn pct(n: usize, total: usize) -> String {
    if total == 0 {
        return "-".to_string();
    }
    format!("{:.1}%", n as f64 * 100.0 / total as f64)
}

fn clip(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let cut: String = s.chars().take(max).collect();
        format!("{cut}…")
    }
}

/// Collects up to `limit` examples and counts the rest.
struct Examples {
    limit: usize,
    count: usize,
    items: Vec<String>,
}

impl Examples {
    fn new(limit: usize) -> Examples {
        Examples { limit, count: 0, items: Vec::new() }
    }

    /// Counts an occurrence; keeps its description unless the same one is already kept.
    fn add(&mut self, make: impl FnOnce() -> String) {
        self.count += 1;
        if self.items.len() < self.limit {
            let item = make();
            if !self.items.contains(&item) {
                self.items.push(item);
            }
        }
    }

    fn print(&self, label: &str) {
        println!("{label}: {}", self.count);
        for item in &self.items {
            println!("    {item}");
        }
        if self.items.len() >= self.limit && self.count > self.items.len() {
            println!("    ... (first {} distinct shown)", self.items.len());
        }
    }
}

#[derive(Default)]
struct KeyStat {
    files: usize,
    values: usize,
    max_per_file: usize,
    empty_values: usize,
    examples: Vec<String>,
}

fn script_of(s: &str) -> &'static str {
    let mut latin_ext = false;
    for c in s.chars() {
        match c {
            '\u{0400}'..='\u{052f}' => return "Cyrillic",
            '\u{3040}'..='\u{30ff}' | '\u{4e00}'..='\u{9fff}' | '\u{ff66}'..='\u{ff9f}' => {
                return "Japanese/CJK";
            }
            '\u{ac00}'..='\u{d7af}' => return "Hangul",
            '\u{0370}'..='\u{03ff}' => return "Greek",
            c if c.is_alphabetic() && !c.is_ascii() => latin_ext = true,
            _ => {}
        }
    }
    if latin_ext {
        "Latin with diacritics"
    } else if s.chars().any(|c| c.is_ascii_alphanumeric()) {
        "ASCII"
    } else {
        "no letters or digits"
    }
}

const SEPARATORS: [&str; 8] = ["; ", " / ", ", ", " & ", " feat", " with ", " x ", " and "];

/// What the naming script does to a tag value before it becomes a file or folder name, as
/// far as the library shows: characters a file system may reject become `_`, and so does a
/// trailing full stop.
fn sanitized(name: &str) -> String {
    let mut out: String = name.chars().map(|c| if "\\/:*?\"<>|".contains(c) { '_' } else { c }).collect();
    if out.ends_with('.') {
        out.pop();
        out.push('_');
    }
    out
}

fn report_keys(format: Format, files: &[&ScannedFile], examples: usize) {
    let total = files.len();
    let mut stats: BTreeMap<&str, KeyStat> = BTreeMap::new();
    let mut per_file: HashMap<&str, usize> = HashMap::new();
    let mut extra: BTreeMap<&str, usize> = BTreeMap::new();
    let mut pictures: BTreeMap<u32, usize> = BTreeMap::new();
    let mut rates: BTreeMap<(u32, u8, u8), usize> = BTreeMap::new();
    let mut zero_duration = 0;
    let mut header_gain: BTreeMap<i16, usize> = BTreeMap::new();

    for file in files {
        let Ok(raw) = &file.raw else { continue };
        per_file.clear();
        for (key, value) in &raw.tags {
            let s = stats.entry(key.as_str()).or_default();
            s.values += 1;
            if value.trim().is_empty() {
                s.empty_values += 1;
            }
            if s.examples.len() < 2 && !value.is_empty() && !s.examples.iter().any(|e| e == value) {
                s.examples.push(clip(value, 44));
            }
            *per_file.entry(key.as_str()).or_insert(0) += 1;
        }
        for (key, n) in &per_file {
            let s = stats.entry(key).or_default();
            s.files += 1;
            s.max_per_file = s.max_per_file.max(*n);
        }
        for e in &raw.extra_tags {
            *extra.entry(e).or_insert(0) += 1;
        }
        *pictures.entry(raw.pictures).or_insert(0) += 1;
        *rates.entry((raw.sample_rate, raw.channels, raw.bit_depth)).or_insert(0) += 1;
        if raw.duration_ms == 0 {
            zero_duration += 1;
        }
        *header_gain.entry(raw.header_gain_q8).or_insert(0) += 1;
    }

    let readable = files.iter().filter(|f| f.raw.is_ok()).count();
    println!();
    println!("== {} tags: {} files, {} readable ==", format.name(), total, readable);
    println!("{:<34} {:>7} {:>7} {:>7} {:>4}  examples", "key", "files", "share", "values", "max");
    for (key, s) in &stats {
        let shown = if examples == 0 { String::new() } else { s.examples.join(" | ") };
        println!(
            "{:<34} {:>7} {:>7} {:>7} {:>4}  {}{}",
            clip(key, 34),
            s.files,
            pct(s.files, readable),
            s.values,
            s.max_per_file,
            shown,
            if s.empty_values > 0 { format!("  [{} empty]", s.empty_values) } else { String::new() }
        );
    }
    println!("sample rate / channels / bit depth: {rates:?}");
    println!("files with zero duration: {zero_duration}");
    println!("embedded pictures per file (count -> files): {pictures:?}");
    if format == Format::Opus {
        println!("Opus header output gain, Q7.8 (value -> files): {header_gain:?}");
    }
    if !extra.is_empty() {
        println!("extra tag containers: {extra:?}");
    }

    // How values repeat, per key that repeats anywhere.
    println!("-- multi-valued keys (values per file -> files) --");
    for (key, s) in &stats {
        if s.max_per_file < 2 {
            continue;
        }
        let mut hist: BTreeMap<usize, usize> = BTreeMap::new();
        for file in files {
            let Ok(raw) = &file.raw else { continue };
            let n = raw.tags.iter().filter(|(k, _)| k == key).count();
            if n > 0 {
                *hist.entry(n).or_insert(0) += 1;
            }
        }
        println!("{key}: {hist:?}");
    }

    // Separators hiding inside single values.
    println!("-- separators inside single values (key: separator -> values) --");
    for key in ["ARTIST", "ARTISTS", "ALBUMARTIST", "GENRE", "TPE1", "TPE2", "TCON"] {
        let mut hist: BTreeMap<&str, usize> = BTreeMap::new();
        for file in files {
            let Ok(raw) = &file.raw else { continue };
            for (_, value) in raw.tags.iter().filter(|(k, _)| k == key) {
                let lower = value.to_lowercase();
                for sep in SEPARATORS {
                    if lower.contains(sep) {
                        *hist.entry(sep).or_insert(0) += 1;
                    }
                }
            }
        }
        if !hist.is_empty() {
            println!("{key}: {hist:?}");
        }
    }

    // ARTIST against ARTISTS.
    let mut multi_artist = Examples::new(examples);
    let mut single_differs = Examples::new(examples);
    let mut id_count_mismatch = Examples::new(examples);
    let mut no_artists_tag = 0;
    for file in files {
        let Ok(raw) = &file.raw else { continue };
        let tags = TagView::new(format, raw);
        let artist = tags.first("ARTIST").unwrap_or("");
        let artists = tags.all("ARTISTS");
        let ids = tags.all("MUSICBRAINZ_ARTISTID");
        if artists.is_empty() {
            no_artists_tag += 1;
        } else if artists.len() > 1 {
            multi_artist.add(|| format!("ARTIST={artist:?} ARTISTS={artists:?}"));
        } else if artists[0] != artist {
            single_differs.add(|| format!("ARTIST={artist:?} ARTISTS={artists:?}"));
        }
        if !artists.is_empty() && !ids.is_empty() && ids.len() != artists.len() {
            id_count_mismatch.add(|| format!("ARTISTS={artists:?} has {} MUSICBRAINZ_ARTISTID", ids.len()));
        }
    }
    println!("-- ARTIST against ARTISTS --");
    println!("files without ARTISTS: {no_artists_tag}");
    multi_artist.print("files with several ARTISTS values");
    single_differs.print("files with one ARTISTS value that differs from ARTIST");
    id_count_mismatch.print("files where MUSICBRAINZ_ARTISTID count differs from ARTISTS count");

    // Coverage of the fields the player depends on.
    println!("-- coverage (canonical field -> files) --");
    let fields = [
        "TITLE",
        "ARTIST",
        "ARTISTS",
        "ALBUM",
        "ALBUMARTIST",
        "TRACKNUMBER",
        "DISCNUMBER",
        "DATE",
        "ORIGINALDATE",
        "ORIGINALYEAR",
        "GENRE",
        "ARTISTSORT",
        "ALBUMARTISTSORT",
        "MUSICBRAINZ_ALBUMID",
        "MUSICBRAINZ_TRACKID",
        "MUSICBRAINZ_RELEASETRACKID",
        "MUSICBRAINZ_RELEASEGROUPID",
        "MUSICBRAINZ_ARTISTID",
        "MUSICBRAINZ_ALBUMARTISTID",
        "R128_TRACK_GAIN",
        "R128_ALBUM_GAIN",
        "REPLAYGAIN_TRACK_GAIN",
        "REPLAYGAIN_ALBUM_GAIN",
        "REPLAYGAIN_TRACK_PEAK",
        "REPLAYGAIN_ALBUM_PEAK",
    ];
    let mut coverage: Vec<usize> = vec![0; fields.len()];
    let mut date_shapes: BTreeMap<String, usize> = BTreeMap::new();
    let mut number_shapes: BTreeMap<&str, usize> = BTreeMap::new();
    let mut bad_gain = Examples::new(examples);
    let mut extreme_gain = Examples::new(examples);
    let mut bad_mbid = Examples::new(examples);
    let mut gains: Vec<f32> = Vec::new();
    let mut no_loudness = Examples::new(examples);
    for file in files {
        let Ok(raw) = &file.raw else { continue };
        let tags = TagView::new(format, raw);
        for (i, field) in fields.iter().enumerate() {
            if tags.first(field).is_some() {
                coverage[i] += 1;
            }
        }
        for key in ["DATE", "ORIGINALDATE"] {
            if let Some(v) = tags.first(key) {
                let shape: String = v.trim().chars().map(|c| if c.is_ascii_digit() { 'N' } else { c }).collect();
                *date_shapes.entry(format!("{key} {shape}")).or_insert(0) += 1;
            }
        }
        for key in ["TRACKNUMBER", "DISCNUMBER"] {
            if let Some(v) = tags.first(key) {
                let shape = if v.contains('/') {
                    "n/total"
                } else if parse_number(v).is_some() {
                    "n"
                } else {
                    "other"
                };
                *number_shapes.entry(shape).or_insert(0) += 1;
            }
        }
        for key in ["R128_TRACK_GAIN", "R128_ALBUM_GAIN"] {
            if let Some(v) = tags.first(key) {
                match parse_r128_db(v) {
                    Some(db) if key == "R128_TRACK_GAIN" => {
                        gains.push(db);
                        if db > 20.0 {
                            extreme_gain.add(|| {
                                format!("{} {key}={v} ({db:.1} dB, {} ms long)", file.entry.name, raw.duration_ms)
                            });
                        }
                    }
                    Some(_) => {}
                    None => bad_gain.add(|| format!("{key}={v:?}")),
                }
            }
        }
        for key in ["REPLAYGAIN_TRACK_GAIN", "REPLAYGAIN_ALBUM_GAIN"] {
            if let Some(v) = tags.first(key) {
                match parse_replaygain_db(v) {
                    Some(db) if key == "REPLAYGAIN_TRACK_GAIN" => gains.push(db),
                    Some(_) => {}
                    None => bad_gain.add(|| format!("{key}={v:?}")),
                }
            }
        }
        if tags.first("R128_TRACK_GAIN").is_none() && tags.first("REPLAYGAIN_TRACK_GAIN").is_none() {
            no_loudness.add(|| file.entry.name.clone());
        }
        for key in
            ["MUSICBRAINZ_ALBUMID", "MUSICBRAINZ_TRACKID", "MUSICBRAINZ_RELEASEGROUPID", "MUSICBRAINZ_RELEASETRACKID"]
        {
            for v in tags.all(key) {
                if crate::model::Mbid::parse(v).is_none() {
                    bad_mbid.add(|| format!("{key}={v:?}"));
                }
            }
        }
    }
    for (i, field) in fields.iter().enumerate() {
        println!("{:<28} {:>7} {:>7}", field, coverage[i], pct(coverage[i], readable));
    }
    println!("date shapes: {date_shapes:?}");
    println!("track/disc number shapes: {number_shapes:?}");
    if !gains.is_empty() {
        let min = gains.iter().copied().fold(f32::INFINITY, f32::min);
        let max = gains.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        let mean = gains.iter().sum::<f32>() / gains.len() as f32;
        println!("track gain dB (as tagged): min {min:.2}, mean {mean:.2}, max {max:.2}");
    }
    extreme_gain.print("R128 track gains above +20 dB");
    bad_gain.print("gain values that do not parse");
    no_loudness.print("files without a track gain tag");
    bad_mbid.print("MusicBrainz IDs that are not UUIDs");
}

fn report_folders(scan: &ScanResult, examples: usize) {
    println!();
    println!("== folders and layout ==");
    let walk = &scan.walk;
    let mut by_dir: HashMap<usize, Vec<&ScannedFile>> = HashMap::new();
    for f in &scan.files {
        by_dir.entry(f.dir).or_default().push(f);
    }

    let mut depth_hist: BTreeMap<usize, usize> = BTreeMap::new();
    let mut no_cover = Examples::new(examples);
    let mut image_names: BTreeMap<String, usize> = BTreeMap::new();
    let mut other_files: BTreeMap<String, usize> = BTreeMap::new();
    let mut bad_dir_name = Examples::new(examples);
    let mut bad_file_name = Examples::new(examples);
    let mut id_disagree = Examples::new(examples);
    let mut album_disagree = Examples::new(examples);
    let mut album_artist_disagree = Examples::new(examples);
    let mut album_gain_disagree = Examples::new(examples);
    let mut date_disagree = Examples::new(examples);
    let mut year_vs_date = Examples::new(examples);
    let mut year_vs_original = Examples::new(examples);
    let mut number_mismatch = Examples::new(examples);
    let mut artist_dir_mismatch = Examples::new(examples);
    let mut album_dir_mismatch = Examples::new(examples);
    let mut title_mismatch = Examples::new(examples);
    let mut duplicates = Examples::new(examples);
    let mut gaps = Examples::new(examples);
    let mut mixed_formats = Examples::new(examples);
    let mut artist_dir_case = Examples::new(examples);
    let mut title_sanitized = 0;
    let mut artist_dir_sanitized = 0;
    let mut album_dir_sanitized = 0;
    let mut artist_in_name_albums = 0;
    let mut multi_disc = 0;
    let mut lrc_all = 0;
    let mut lrc_none = 0;
    let mut lrc_some = 0;
    let mut tracks_with_lrc = 0;
    let mut tracks_total = 0;
    let mut album_dirs = 0;
    let mut non_nfc_paths = Examples::new(examples);
    let mut non_nfc_tags = Examples::new(examples);
    let mut loose_dirs = Examples::new(examples);

    for (i, dir) in walk.dirs.iter().enumerate() {
        for name in &dir.other {
            let ext = crate::scan::extension(name).unwrap_or("(none)").to_ascii_lowercase();
            *other_files.entry(ext).or_insert(0) += 1;
        }
        if !is_nfc(&dir.rel) {
            non_nfc_paths.add(|| dir.rel.clone());
        }
        let Some(files) = by_dir.get(&i) else {
            if !dir.lrc.is_empty() || !dir.images.is_empty() {
                loose_dirs
                    .add(|| format!("{} ({} lrc, {} images, no audio)", dir.rel, dir.lrc.len(), dir.images.len()));
            }
            continue;
        };
        album_dirs += 1;
        *depth_hist.entry(dir.depth).or_insert(0) += 1;
        for name in &dir.images {
            *image_names.entry(name.to_lowercase()).or_insert(0) += 1;
        }
        if !dir.images.iter().any(|n| n == "cover.jpg") {
            no_cover.add(|| format!("{} (images: {:?})", dir.rel, dir.images));
        }
        let mut parts = dir.rel.rsplitn(2, '/');
        let dir_name = parts.next().unwrap_or("");
        let artist_dir = parts.next().unwrap_or("");
        let parsed_dir = parse_album_dir(dir_name);
        if parsed_dir.is_none() {
            bad_dir_name.add(|| dir.rel.clone());
        }

        let mut ids: BTreeSet<&str> = BTreeSet::new();
        let mut albums: BTreeSet<&str> = BTreeSet::new();
        let mut album_artists: BTreeSet<&str> = BTreeSet::new();
        let mut album_gains: BTreeSet<&str> = BTreeSet::new();
        let mut dates: BTreeSet<&str> = BTreeSet::new();
        let mut formats: BTreeSet<&str> = BTreeSet::new();
        let mut numbers: BTreeMap<(u16, u16), usize> = BTreeMap::new();
        let mut with_lrc = 0;
        let mut artist_in_name = false;

        for file in files {
            tracks_total += 1;
            formats.insert(file.entry.format.name());
            let has_lrc = dir.lrc.iter().any(|l| stem(l) == stem(&file.entry.name));
            if has_lrc {
                with_lrc += 1;
                tracks_with_lrc += 1;
            }
            if !is_nfc(&file.entry.name) {
                non_nfc_paths.add(|| format!("{}/{}", dir.rel, file.entry.name));
            }
            let name_parts = parse_file_name(&file.entry.name);
            if name_parts.is_none() {
                bad_file_name.add(|| format!("{}/{}", dir.rel, file.entry.name));
            }
            let Ok(raw) = &file.raw else { continue };
            let tags = TagView::new(file.entry.format, raw);
            for (key, value) in &raw.tags {
                if !is_nfc(value) {
                    non_nfc_tags.add(|| format!("{key}={}", clip(value, 60)));
                }
            }
            ids.insert(tags.first("MUSICBRAINZ_ALBUMID").unwrap_or("(none)"));
            albums.insert(tags.first("ALBUM").unwrap_or("(none)"));
            album_artists.insert(tags.first("ALBUMARTIST").unwrap_or("(none)"));
            if let Some(g) = tags.first("R128_ALBUM_GAIN").or(tags.first("REPLAYGAIN_ALBUM_GAIN")) {
                album_gains.insert(g);
            }
            dates.insert(tags.first("DATE").unwrap_or("(none)"));

            let disc = tags.first("DISCNUMBER").and_then(parse_number);
            let track = tags.first("TRACKNUMBER").and_then(parse_number);
            if let (Some(d), Some(t)) = (disc, track) {
                *numbers.entry((d, t)).or_insert(0) += 1;
            }
            let title = tags.first("TITLE").unwrap_or("");
            let artist = tags.first("ARTIST").unwrap_or("");
            if let Some(p) = &name_parts {
                if disc != Some(p.disc) || track != Some(p.track) {
                    number_mismatch
                        .add(|| format!("{}/{}: tags disc {:?} track {:?}", dir.rel, file.entry.name, disc, track));
                }
                if p.rest != title {
                    let with_artist = format!("{artist} - {title}");
                    if p.rest == with_artist {
                        artist_in_name = true;
                    } else if p.rest == sanitized(title) {
                        title_sanitized += 1;
                    } else if p.rest == sanitized(&with_artist) {
                        artist_in_name = true;
                        title_sanitized += 1;
                    } else {
                        if p.rest.contains(" - ") && fold(p.rest).ends_with(&fold(title)) {
                            artist_in_name = true;
                        }
                        title_mismatch.add(|| format!("file {:?} vs TITLE {:?}", p.rest, title));
                    }
                }
            }
            if let Some(album_artist) = tags.first("ALBUMARTIST") {
                if dir.depth == 2 && album_artist != artist_dir {
                    if sanitized(album_artist) == artist_dir {
                        artist_dir_sanitized += 1;
                    } else if album_artist.to_lowercase() == artist_dir.to_lowercase() {
                        artist_dir_case.add(|| format!("folder {artist_dir:?} vs ALBUMARTIST {album_artist:?}"));
                    } else {
                        artist_dir_mismatch.add(|| format!("folder {artist_dir:?} vs ALBUMARTIST {album_artist:?}"));
                    }
                }
            }
        }

        if with_lrc == files.len() {
            lrc_all += 1;
        } else if with_lrc == 0 {
            lrc_none += 1;
        } else {
            lrc_some += 1;
        }
        if artist_in_name {
            artist_in_name_albums += 1;
        }
        if formats.len() > 1 {
            mixed_formats.add(|| format!("{}: {:?}", dir.rel, formats));
        }
        if ids.len() > 1 {
            id_disagree.add(|| format!("{}: {} album IDs", dir.rel, ids.len()));
        }
        if albums.len() > 1 {
            album_disagree.add(|| format!("{}: {:?}", dir.rel, albums));
        }
        if album_artists.len() > 1 {
            album_artist_disagree.add(|| format!("{}: {:?}", dir.rel, album_artists));
        }
        if album_gains.len() > 1 {
            album_gain_disagree.add(|| format!("{}: {:?}", dir.rel, album_gains));
        }
        if dates.len() > 1 {
            date_disagree.add(|| format!("{}: {:?}", dir.rel, dates));
        }
        if let Some((year, title)) = parsed_dir {
            let first = files.iter().find_map(|f| f.raw.as_ref().ok().map(|r| (f, r)));
            if let Some((file, raw)) = first {
                let tags = TagView::new(file.entry.format, raw);
                let year_of = |key: &str| -> Option<u16> { tags.first(key).and_then(|v| v.get(..4)?.parse().ok()) };
                if let Some(date_year) = year_of("DATE") {
                    if date_year != year {
                        year_vs_date.add(|| format!("{}: DATE {:?}", dir.rel, tags.first("DATE")));
                    }
                }
                if let Some(original) = year_of("ORIGINALDATE").or(year_of("ORIGINALYEAR")) {
                    if original != year {
                        year_vs_original.add(|| format!("{}: original {original}", dir.rel));
                    }
                }
                if let Some(album) = tags.first("ALBUM") {
                    if sanitized(album) == title && album != title {
                        album_dir_sanitized += 1;
                    } else if album != title {
                        album_dir_mismatch.add(|| format!("folder {title:?} vs ALBUM {album:?}"));
                    }
                }
            }
        }
        let discs: BTreeSet<u16> = numbers.keys().map(|k| k.0).collect();
        if discs.len() > 1 {
            multi_disc += 1;
        }
        if numbers.values().any(|&n| n > 1) {
            duplicates.add(|| dir.rel.clone());
        }
        for &disc in &discs {
            let tracks: Vec<u16> = numbers.keys().filter(|k| k.0 == disc).map(|k| k.1).collect();
            let max = tracks.iter().copied().max().unwrap_or(0);
            if usize::from(max) != tracks.len() {
                gaps.add(|| format!("{} disc {disc}: {} tracks, highest number {max}", dir.rel, tracks.len()));
            }
        }
    }

    println!("folders with audio: {album_dirs}; depth below root (depth -> folders): {depth_hist:?}");
    println!("folders skipped for {}: {:?}", crate::scan::INCOMPLETE_MARKER, walk.incomplete_dirs);
    println!(
        "hidden entries skipped: {}; sync-conflict/temporary files skipped: {}",
        walk.hidden_skipped, walk.sync_conflicts_skipped
    );
    println!("walk errors: {:?}", walk.errors);
    println!("image file names (name -> folders): {image_names:?}");
    println!("other files by extension: {other_files:?}");
    no_cover.print("folders with audio but no cover.jpg");
    loose_dirs.print("folders with lyrics or images but no audio");
    println!(
        "tracks with a .lrc: {tracks_with_lrc} of {tracks_total} ({}); folders: all tracks {lrc_all}, some {lrc_some}, none {lrc_none}",
        pct(tracks_with_lrc, tracks_total)
    );
    Examples {
        limit: examples,
        count: scan.lyrics.orphans.len(),
        items: scan.lyrics.orphans.iter().take(examples).cloned().collect(),
    }
    .print(".lrc files without a track of the same name");
    println!("multi-disc folders: {multi_disc}");
    println!("folders whose file names carry the track artist: {artist_in_name_albums}");
    bad_dir_name.print("album folders not named `YYYY - title`");
    bad_file_name.print("audio files not named `disc-NN. title`");
    mixed_formats.print("folders mixing audio formats");
    id_disagree.print("folders whose tracks disagree on MUSICBRAINZ_ALBUMID");
    album_disagree.print("folders whose tracks disagree on ALBUM");
    album_artist_disagree.print("folders whose tracks disagree on ALBUMARTIST");
    album_gain_disagree.print("folders whose tracks disagree on the album gain");
    date_disagree.print("folders whose tracks disagree on DATE");
    year_vs_date.print("folder year differs from the DATE year");
    year_vs_original.print("folder year differs from the original date year");
    println!(
        "names that differ from their tag only by `_` replacing \\/:*?\"<>| or a trailing full stop: {album_dir_sanitized} album folders, {artist_dir_sanitized} tracks by artist folder, {title_sanitized} file names"
    );
    album_dir_mismatch.print("folder title differs from ALBUM otherwise (first track)");
    artist_dir_case.print("artist folder differs from ALBUMARTIST only by letter case (per track)");
    artist_dir_mismatch.print("artist folder differs from ALBUMARTIST otherwise (per track)");
    number_mismatch.print("disc/track in the file name differ from the tags");
    title_mismatch.print("title in the file name differs from TITLE otherwise");
    duplicates.print("folders with a repeated disc/track number");
    gaps.print("discs with gaps in track numbers (also albums still being copied)");
    non_nfc_paths.print("paths that are not NFC-normalized");
    non_nfc_tags.print("tag values that are not NFC-normalized");
}

fn report_names(scan: &ScanResult, examples: usize) {
    println!();
    println!("== names ==");
    let lib = &scan.library;
    let groups: [(&str, Vec<&str>); 3] = [
        ("artists", lib.artists.iter().map(|a| a.name.as_str()).collect()),
        ("albums", lib.albums.iter().map(|a| a.title.as_str()).collect()),
        ("tracks", lib.tracks.iter().map(|t| t.title.as_str()).collect()),
    ];
    for (label, names) in &groups {
        let mut scripts: BTreeMap<&str, usize> = BTreeMap::new();
        let mut unfoldable = Examples::new(examples);
        let mut lengths: Vec<usize> = Vec::with_capacity(names.len());
        for name in names {
            *scripts.entry(script_of(name)).or_insert(0) += 1;
            lengths.push(name.chars().count());
            if !fold(name).chars().any(char::is_alphanumeric) {
                unfoldable.add(|| format!("{name:?}"));
            }
        }
        lengths.sort_unstable();
        let median = lengths.get(lengths.len() / 2).copied().unwrap_or(0);
        let longest = lengths.last().copied().unwrap_or(0);
        println!("{label}: {} names; by script {scripts:?}; length median {median}, max {longest}", names.len());
        unfoldable.print("  names without any letter or digit");
    }
    let sorted = lib.artists.iter().filter(|a| a.sort_name.is_some()).count();
    let with_id = lib.artists.iter().filter(|a| a.mbid.is_some()).count();
    println!("artists with a sort name: {sorted} of {}; with a MusicBrainz ID: {with_id}", lib.artists.len());
    // One artist under several spellings: by MusicBrainz ID and by folded name.
    let mut by_id: BTreeMap<crate::model::Mbid, BTreeSet<&str>> = BTreeMap::new();
    let mut by_fold: BTreeMap<String, BTreeSet<&str>> = BTreeMap::new();
    for a in &lib.artists {
        if let Some(id) = a.mbid {
            by_id.entry(id).or_default().insert(&a.name);
        }
        by_fold.entry(fold(&a.name)).or_default().insert(&a.name);
    }
    let mut same_id = Examples::new(examples);
    for names in by_id.values().filter(|n| n.len() > 1) {
        same_id.add(|| format!("{names:?}"));
    }
    same_id.print("MusicBrainz artist IDs credited under several names");
    let mut same_fold = Examples::new(examples);
    for names in by_fold.values().filter(|n| n.len() > 1) {
        same_fold.add(|| format!("{names:?}"));
    }
    same_fold.print("artist names that differ only by case, accents or punctuation");
    let no_id_albums = lib.albums.iter().filter(|a| a.mb_album.is_none()).count();
    println!("albums without MUSICBRAINZ_ALBUMID: {no_id_albums} of {}", lib.albums.len());
    let mut releases: BTreeMap<crate::model::Mbid, usize> = BTreeMap::new();
    for a in &lib.albums {
        if let Some(id) = a.mb_release_group {
            *releases.entry(id).or_insert(0) += 1;
        }
    }
    println!("release groups present as more than one album: {}", releases.values().filter(|&&n| n > 1).count());
    println!("distinct genres: {}", lib.genres.len());
    let mut genre_use: Vec<(usize, &str)> = lib
        .genres
        .iter()
        .enumerate()
        .map(|(i, g)| {
            let n = lib.albums.iter().filter(|a| a.genres.contains(&(i as u16))).count();
            (n, g.as_str())
        })
        .collect();
    genre_use.sort_by(|a, b| b.cmp(a));
    let top: Vec<String> = genre_use.iter().take(examples.max(1) * 2).map(|(n, g)| format!("{g} ({n})")).collect();
    println!("most used genres (albums): {}", top.join(", "));
}

/// Prints the whole report.
pub fn report(scan: &ScanResult, examples: usize) {
    let unreadable: Vec<(String, &str)> = scan.unreadable().collect();
    println!("== unreadable audio files: {} ==", unreadable.len());
    for (path, err) in unreadable.iter().take(examples.max(5)) {
        println!("    {path}: {err}");
    }
    for format in [Format::Opus, Format::Flac, Format::Mp3] {
        let files: Vec<&ScannedFile> = scan.files.iter().filter(|f| f.entry.format == format).collect();
        if !files.is_empty() {
            report_keys(format, &files, examples);
        }
    }
    report_folders(scan, examples);
    report_names(scan, examples);
}
