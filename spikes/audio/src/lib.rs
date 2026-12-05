//! Audio stack spike for honeyamp: Symphonia + libopus decoding, loudness gain, rubato
//! resampling and a gapless engine feeding a file or a cpal device through a lock-free ring
//! buffer. Throwaway code: it exists to prove the stack and to find its pitfalls.

pub mod cpal_sink;
pub mod decode;
pub mod engine;
pub mod file_sink;
pub mod gain;
pub mod measure;
pub mod resample;
pub mod verify;
pub mod wav;

use std::path::{Path, PathBuf};

pub type Error = Box<dyn std::error::Error + Send + Sync + 'static>;
pub type Result<T> = std::result::Result<T, Error>;

/// File extensions the spike plays.
pub const AUDIO_EXTENSIONS: [&str; 3] = ["flac", "opus", "mp3"];

fn is_audio(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| AUDIO_EXTENSIONS.iter().any(|a| e.eq_ignore_ascii_case(a)))
}

/// Expand files and directories into a list of audio files. Directories are walked recursively
/// and their entries sorted by name, which is play order for `<disc>-<NN>. <title>` names.
/// Hidden entries are skipped.
pub fn collect_audio_files(inputs: &[PathBuf]) -> Result<Vec<PathBuf>> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) -> Result<()> {
        let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)?.filter_map(|e| e.ok().map(|e| e.path())).collect();
        entries.sort();
        for path in entries {
            let hidden = path.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with('.'));
            if hidden {
                continue;
            }
            if path.is_dir() {
                walk(&path, out)?;
            } else if is_audio(&path) {
                out.push(path);
            }
        }
        Ok(())
    }

    let mut out = Vec::new();
    for input in inputs {
        if input.is_dir() {
            walk(input, &mut out)?;
        } else if input.is_file() {
            out.push(input.clone());
        } else {
            return Err(format!("{}: no such file or directory", input.display()).into());
        }
    }
    Ok(out)
}
