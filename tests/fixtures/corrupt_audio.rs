use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};

pub const FORMATS: [(&str, &str); 6] =
    [("flac", "flac"), ("opus", "opusenc"), ("mp3", "lame"), ("wv", "wavpack"), ("ape", "mac"), ("caf", "ffmpeg")];

/// One short mono tone, encoded with the same tools as the playback and tag tests.
pub fn encoded(dir: &Path, extension: &str, tool: &str) -> Option<Vec<u8>> {
    if Command::new(tool).arg("--version").stdout(Stdio::null()).stderr(Stdio::null()).status().is_err() {
        eprintln!("SKIPPED corruption cases for {extension}: {tool} is missing");
        return None;
    }

    let rate = 48_000u32;
    let frames = rate / 4;
    let bytes = frames * 2;
    let mut wav = b"RIFF".to_vec();
    wav.extend_from_slice(&(bytes + 36).to_le_bytes());
    wav.extend_from_slice(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    wav.extend_from_slice(&rate.to_le_bytes());
    wav.extend_from_slice(&(rate * 2).to_le_bytes());
    wav.extend_from_slice(b"\x02\0\x10\0data");
    wav.extend_from_slice(&bytes.to_le_bytes());
    for frame in 0..frames {
        let phase = f64::from(frame) * 440.0 * std::f64::consts::TAU / f64::from(rate);
        wav.extend_from_slice(&((3000.0 * phase.sin()) as i16).to_le_bytes());
    }
    let input = dir.join("source.wav");
    let output = dir.join(format!("source.{extension}"));
    fs::write(&input, wav).unwrap();
    let mut command = Command::new(tool);
    match extension {
        "flac" => {
            command.args(["--silent", "--force", "--no-padding", "--tag=TITLE=Tone", "-o"]).arg(&output).arg(&input)
        }
        "opus" => command.args(["--quiet", "--serial", "1", "--comment", "TITLE=Tone"]).arg(&input).arg(&output),
        "mp3" => command.args(["--quiet", "--tt", "Tone"]).arg(&input).arg(&output),
        "wv" => command.args(["-q", "-y", "-w", "TITLE=Tone", "-o"]).arg(&output).arg(&input),
        "ape" => command.arg(&input).arg(&output).arg("-c2000"),
        "caf" => command
            .args(["-v", "error", "-y", "-i"])
            .arg(&input)
            .args(["-c:a", "alac", "-metadata", "title=Tone", "-f", "caf"])
            .arg(&output),
        _ => unreachable!("fixture format"),
    };
    let status = command.stdin(Stdio::null()).output().unwrap();
    assert!(status.status.success(), "{command:?}: {}", String::from_utf8_lossy(&status.stderr));
    Some(fs::read(output).unwrap())
}

pub fn each_mutation(bytes: &[u8], mut check: impl FnMut(&str, &[u8])) {
    assert!(bytes.len() > 64);
    for end in (0..48).chain((1..32).map(|part| bytes.len() * part / 32)).chain([bytes.len() - 1]) {
        check(&format!("truncated at {end}"), &bytes[..end]);
    }

    let mut mutated = bytes.to_vec();
    let mut random = 0x9f4b_adb3u32;
    for case in 0..96 {
        random ^= random << 13;
        random ^= random >> 17;
        random ^= random << 5;
        let at = if case < 48 { case } else { random as usize % bytes.len() };
        let end = (at + if case % 4 == 0 { 4 } else { 1 }).min(bytes.len());
        for byte in &mut mutated[at..end] {
            *byte ^= if end - at == 1 { 1 << (case % 8) } else { 0xff };
        }
        check(&format!("flipped bytes {at}..{end} (case {case})"), &mutated);
        mutated[at..end].copy_from_slice(&bytes[at..end]);
    }
}
