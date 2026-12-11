//! A small music library built in a temporary folder: tiny audio files made with the
//! `flac`, `opusenc` and `lame` command line encoders, with made-up tags.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, SystemTime};

use honeyamp_library::{LibraryStore, ScanOptions, ScanOutcome};
use lofty::TextEncoding;
use lofty::config::WriteOptions;
use lofty::id3::v2::{ExtendedTextFrame, Frame, FrameId, Id3v2Tag, TextInformationFrame, UniqueFileIdentifierFrame};
use lofty::tag::TagExt;

/// Whether a command line tool can be run.
fn tool_works(name: &str) -> bool {
    Command::new(name).arg("--version").stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok()
}

/// Whether all the named encoders are installed. Prints which test is skipped otherwise.
pub fn have_tools(tools: &[&'static str]) -> bool {
    static FOUND: OnceLock<Vec<&'static str>> = OnceLock::new();
    let found = FOUND.get_or_init(|| {
        ["flac", "opusenc", "lame", "ffmpeg", "wavpack", "mac", "mpcenc"]
            .into_iter()
            .filter(|tool| tool_works(tool))
            .collect()
    });
    let missing: Vec<&str> = tools.iter().filter(|tool| !found.contains(tool)).copied().collect();
    if !missing.is_empty() {
        // The test harness names each test's thread after the test.
        let thread = std::thread::current();
        eprintln!("SKIPPED {}: needs {} on PATH", thread.name().unwrap_or("a test"), missing.join(", "));
    }
    missing.is_empty()
}

/// Returns from the test when an encoder it needs is missing.
#[macro_export]
macro_rules! require_tools {
    ($($tool:literal),+) => {
        if !$crate::common::have_tools(&[$($tool),+]) {
            return;
        }
    };
}

pub const ARTIST_A: &str = "aaaaaaaa-0000-4000-8000-000000000001";
pub const ARTIST_B: &str = "bbbbbbbb-0000-4000-8000-000000000002";
pub const RELEASE_1: &str = "11111111-0000-4000-8000-000000000001";
pub const RELEASE_2: &str = "22222222-0000-4000-8000-000000000002";
pub const RELEASE_3: &str = "33333333-0000-4000-8000-000000000003";

/// Length of every generated track.
pub const TRACK_MS: u32 = 500;

/// A temporary folder with a library root, a second root and a cache folder.
pub struct Fixture {
    _temp: tempfile::TempDir,
    pub root: PathBuf,
    pub other_root: PathBuf,
    pub cache: PathBuf,
    wav_48k: PathBuf,
    wav_44k: PathBuf,
}

/// Writes a short stereo 16-bit WAV file with a quiet tone.
pub fn write_wav(path: &Path, sample_rate: u32) {
    let frames = sample_rate * TRACK_MS / 1000;
    let data_len = frames * 4;
    let mut bytes = Vec::with_capacity(44 + data_len as usize);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + data_len).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16u32.to_le_bytes());
    bytes.extend_from_slice(&1u16.to_le_bytes());
    bytes.extend_from_slice(&2u16.to_le_bytes());
    bytes.extend_from_slice(&sample_rate.to_le_bytes());
    bytes.extend_from_slice(&(sample_rate * 4).to_le_bytes());
    bytes.extend_from_slice(&4u16.to_le_bytes());
    bytes.extend_from_slice(&16u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&data_len.to_le_bytes());
    for frame in 0..frames {
        let phase = f64::from(frame) * 440.0 * std::f64::consts::TAU / f64::from(sample_rate);
        let sample = (phase.sin() * 3000.0) as i16;
        bytes.extend_from_slice(&sample.to_le_bytes());
        bytes.extend_from_slice(&sample.to_le_bytes());
    }
    fs::write(path, bytes).expect("write the WAV file");
}

fn run(command: &mut Command) {
    let output = command.stdin(Stdio::null()).output().expect("start the encoder");
    assert!(output.status.success(), "{command:?} failed: {}", String::from_utf8_lossy(&output.stderr));
}

/// Sets a file's modification time to `seconds_ago` before now.
pub fn set_age(path: &Path, seconds_ago: u64) {
    let file = fs::File::options().write(true).open(path).expect("open the file to age it");
    file.set_modified(SystemTime::now() - Duration::from_secs(seconds_ago)).expect("set the modification time");
}

/// The tags Picard writes for a track of an album by one artist.
pub fn picard(
    artist: &str,
    artist_id: &str,
    album: &str,
    release: &str,
    disc: u16,
    number: u16,
    title: &str,
) -> Vec<(String, String)> {
    [
        ("TITLE", title.to_string()),
        ("ARTIST", artist.to_string()),
        ("ARTISTS", artist.to_string()),
        ("MUSICBRAINZ_ARTISTID", artist_id.to_string()),
        ("ALBUM", album.to_string()),
        ("ALBUMARTIST", artist.to_string()),
        ("MUSICBRAINZ_ALBUMARTISTID", artist_id.to_string()),
        ("MUSICBRAINZ_ALBUMID", release.to_string()),
        ("DISCNUMBER", disc.to_string()),
        ("TRACKNUMBER", number.to_string()),
        ("DATE", "2001-02-03".to_string()),
        ("GENRE", "Dream Pop".to_string()),
    ]
    .into_iter()
    .map(|(key, value)| (key.to_string(), value))
    .collect()
}

/// `tags` with the given pairs added.
pub fn with(mut tags: Vec<(String, String)>, extra: &[(&str, &str)]) -> Vec<(String, String)> {
    tags.extend(extra.iter().map(|(key, value)| (key.to_string(), value.to_string())));
    tags
}

impl Fixture {
    pub fn ape_tagged_format(&self, relative: &str, tool: &str) -> PathBuf {
        let path = self.root.join(relative);
        Self::prepare(&path);
        let mut command = Command::new(tool);
        match tool {
            "wavpack" => command.args(["-q", "-o"]).arg(&path).arg(&self.wav_44k),
            "mac" => command.arg(&self.wav_44k).arg(&path).arg("-c2000"),
            "mpcenc" => command.arg("--silent").arg(&self.wav_44k).arg(&path),
            "ffmpeg" => {
                command.args(["-v", "error", "-i"]).arg(&self.wav_44k).args(["-ac", "6", "-c:a", "wavpack"]).arg(&path)
            }
            _ => unreachable!("fixture encoder"),
        };
        run(&mut command);
        path
    }

    pub fn ffmpeg(&self, relative: &str, encoder: &str, format: &str, metadata: &[(&str, &str)]) -> PathBuf {
        let path = self.root.join(relative);
        Self::prepare(&path);
        let mut command = Command::new("ffmpeg");
        command.args(["-v", "error", "-y", "-i"]).arg(&self.wav_44k);
        command.args(["-strict", "experimental", "-c:a", encoder, "-f", format]);
        for (key, value) in metadata {
            command.arg("-metadata").arg(format!("{key}={value}"));
        }
        run(command.arg(&path));
        path
    }

    pub fn new() -> Fixture {
        let temp = tempfile::tempdir().expect("create a temporary folder");
        // The watcher of the operating system reports real paths.
        let base = fs::canonicalize(temp.path()).expect("resolve the temporary folder");
        let (root, other_root, cache) = (base.join("music"), base.join("more music"), base.join("cache"));
        fs::create_dir_all(&root).expect("create the root");
        fs::create_dir_all(&other_root).expect("create the second root");
        let (wav_48k, wav_44k) = (base.join("tone-48.wav"), base.join("tone-44.wav"));
        write_wav(&wav_48k, 48_000);
        write_wav(&wav_44k, 44_100);
        Fixture { _temp: temp, root, other_root, cache, wav_48k, wav_44k }
    }

    fn prepare(path: &Path) {
        fs::create_dir_all(path.parent().expect("a file path has a parent")).expect("create the folder");
    }

    /// Encodes an Opus file at `path` with the given Vorbis comments.
    pub fn opus_at(&self, path: &Path, tags: &[(String, String)]) {
        Self::prepare(path);
        let mut command = Command::new("opusenc");
        command.args(["--quiet", "--bitrate", "64"]);
        for (key, value) in tags {
            command.arg("--comment").arg(format!("{key}={value}"));
        }
        run(command.arg(&self.wav_48k).arg(path));
    }

    /// Encodes an Opus file in the main root.
    pub fn opus(&self, relative: &str, tags: &[(String, String)]) -> PathBuf {
        let path = self.root.join(relative);
        self.opus_at(&path, tags);
        path
    }

    /// Encodes a FLAC file at `path`, optionally with an embedded picture.
    pub fn flac_at(&self, path: &Path, tags: &[(String, String)], picture: Option<&Path>) {
        Self::prepare(path);
        let mut command = Command::new("flac");
        command.args(["--silent", "--force", "-o"]).arg(path);
        for (key, value) in tags {
            command.arg(format!("--tag={key}={value}"));
        }
        if let Some(picture) = picture {
            command.arg(format!("--picture={}", picture.display()));
        }
        run(command.arg(&self.wav_44k));
    }

    /// Encodes a FLAC file in the main root.
    pub fn flac(&self, relative: &str, tags: &[(String, String)]) -> PathBuf {
        let path = self.root.join(relative);
        self.flac_at(&path, tags, None);
        path
    }

    /// Encodes an MP3 file in the main root and writes an ID3v2.4 tag: text frames by
    /// frame ID, `TXXX` frames by description, and the recording ID as a `UFID` frame.
    /// Several values of one frame are separated by NUL, as the format says.
    pub fn mp3(
        &self,
        relative: &str,
        text_frames: &[(&str, &str)],
        user_frames: &[(&str, &str)],
        recording: Option<&str>,
    ) -> PathBuf {
        let path = self.root.join(relative);
        Self::prepare(&path);
        run(Command::new("lame").args(["--quiet", "-b", "128"]).arg(&self.wav_44k).arg(&path));
        let mut tag = Id3v2Tag::new();
        for (id, value) in text_frames {
            let id = FrameId::new(id.to_string()).expect("a valid frame ID");
            tag.insert(Frame::Text(TextInformationFrame::new(id, TextEncoding::UTF8, value.to_string())));
        }
        for (description, value) in user_frames {
            let frame = ExtendedTextFrame::new(TextEncoding::UTF8, description.to_string(), value.to_string());
            tag.insert(Frame::UserText(frame));
        }
        if let Some(recording) = recording {
            let frame = UniqueFileIdentifierFrame::new("http://musicbrainz.org", recording.as_bytes().to_vec());
            tag.insert(Frame::UniqueFileIdentifier(frame));
        }
        tag.save_to_path(&path, WriteOptions::default()).expect("write the ID3v2 tag");
        path
    }

    /// Writes a text file (lyrics, markers) in the main root.
    pub fn text(&self, relative: &str, content: &str) -> PathBuf {
        let path = self.root.join(relative);
        Self::prepare(&path);
        fs::write(&path, content).expect("write the text file");
        path
    }

    /// Writes a cover image of one colour with a darker frame.
    pub fn cover_at(&self, path: &Path, colour: [u8; 3]) {
        Self::prepare(path);
        let image = image::RgbImage::from_fn(96, 96, |x, y| {
            let edge = x < 8 || y < 8 || x >= 88 || y >= 88;
            image::Rgb(if edge { [10, 10, 10] } else { colour })
        });
        image.save(path).expect("write the cover");
    }

    /// Writes a cover image in the main root.
    pub fn cover(&self, relative: &str, colour: [u8; 3]) -> PathBuf {
        let path = self.root.join(relative);
        self.cover_at(&path, colour);
        path
    }

    /// Opens the store on the fixture's cache with the main root configured.
    pub fn store(&self) -> LibraryStore {
        let (mut store, _) = LibraryStore::open(&self.cache).expect("open the store");
        store.set_roots([self.root.clone()]).expect("set the root");
        store
    }

    /// An album of `tracks` Opus tracks named `Track <n>` by artist A under the main root.
    pub fn opus_album(&self, folder: &str, album: &str, release: &str, tracks: u16) {
        for number in 1..=tracks {
            let title = format!("Track {number}");
            let tags = picard("The Tin Foxes", ARTIST_A, album, release, 1, number, &title);
            self.opus(&format!("{folder}/1-{number:02}. {title}.opus"), &tags);
        }
    }
}

/// Scan options for tests: freshly written files count as settled, so that a rescan
/// right after writing them reads nothing again.
pub fn options() -> ScanOptions {
    ScanOptions { settle_window: Duration::ZERO, ..ScanOptions::default() }
}

/// Rescans with the test options.
pub fn rescan(store: &mut LibraryStore) -> ScanOutcome {
    store.rescan(&options(), &|_| {})
}
