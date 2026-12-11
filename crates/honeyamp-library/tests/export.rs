#[allow(dead_code)]
#[path = "integration/common/mod.rs"]
mod common;

use std::fs;
use std::path::Path;
use std::process::Command;

use common::Fixture;
use honeyamp_library::{Codec, export};
use lofty::file::TaggedFileExt;
use lofty::tag::{Accessor, ItemKey};

fn pcm(path: &Path) -> Vec<u8> {
    let output = Command::new("ffmpeg")
        .args(["-v", "error", "-xerror", "-i"])
        .arg(path)
        .args(["-map", "0:a:0", "-f", "s16le", "pipe:1"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{path:?}: {}", String::from_utf8_lossy(&output.stderr));
    assert!(!output.stdout.is_empty());
    output.stdout
}

#[test]
fn export_fills_only_missing_tags_and_preserves_audio() {
    require_tools!("ffmpeg");
    let output = Command::new("ffmpeg").args(["-hide_banner", "-encoders"]).output().unwrap();
    let encoders = String::from_utf8_lossy(&output.stdout);
    let available = |encoder| encoders.lines().any(|line| line.split_whitespace().nth(1) == Some(encoder));
    let fixture = Fixture::new();
    let png = fs::read(fixture.cover("cover.png", [20, 40, 80])).unwrap();
    let jpg = fs::read(fixture.cover("cover.jpg", [80, 40, 20])).unwrap();
    let text = "[offset:-25]\n[00:00.10]Été 🎵\n[00:00.30]Encore";
    let lrc: Vec<_> = format!("\u{feff}{text}").encode_utf16().flat_map(u16::to_le_bytes).collect();
    let vorbis = if available("libvorbis") { "libvorbis" } else { "vorbis" };
    for (codec, encoder, format, name) in [
        (Codec::Opus, "libopus", "ogg", "tone.opus"),
        (Codec::Vorbis, vorbis, "ogg", "tone.ogg"),
        (Codec::Mp3, "libmp3lame", "mp3", "tone.mp3"),
        (Codec::Flac, "flac", "flac", "tone.flac"),
    ] {
        if !available(encoder) || !available("pcm_s16le") {
            eprintln!("SKIPPED: {codec:?} needs ffmpeg encoders {encoder} and pcm_s16le");
            continue;
        }
        let source = fixture.ffmpeg(name, encoder, format, &[("title", "Tone"), ("artist", "Test")]);
        let original = fs::read(&source).unwrap();
        let audio = pcm(&source);
        let copy = fixture.other_root.join(name);
        for cover_first in [true, false] {
            let mut partial = Vec::new();
            let (words, art) = if cover_first { (None, Some(png.as_slice())) } else { (Some(lrc.as_slice()), None) };
            assert!(export::write(codec, &mut fs::File::open(&source).unwrap(), &mut partial, words, art).unwrap());

            let words = if cover_first { lrc.as_slice() } else { b"replacement" };
            let mut complete = Vec::new();
            assert!(export::write(codec, &mut partial.as_slice(), &mut complete, Some(words), Some(&jpg)).unwrap());
            fs::write(&copy, &complete).unwrap();
            let file = lofty::read_from_path(&copy).unwrap();
            let tag = file.primary_tag().unwrap();
            assert_eq!(tag.title().as_deref(), Some("Tone"));
            assert_eq!(tag.artist().as_deref(), Some("Test"));
            let key = if codec == Codec::Mp3 { ItemKey::UnsyncLyrics } else { ItemKey::Lyrics };
            assert_eq!(tag.get_strings(key).collect::<Vec<_>>(), [text]);
            assert_eq!(tag.pictures().len(), 1);
            assert_eq!(tag.pictures()[0].data(), if cover_first { &png } else { &jpg });
            assert!(pcm(&copy) == audio, "{codec:?} audio changed");
            let mut unused = Vec::new();
            assert!(!export::write(codec, &mut complete.as_slice(), &mut unused, Some(&lrc), Some(&png)).unwrap());
        }
        assert!(fs::read(&source).unwrap() == original, "{codec:?} source changed");
    }
}
