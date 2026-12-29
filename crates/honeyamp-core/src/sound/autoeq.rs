//! Search the AutoEq index locally. Only loading a particular measurement
//! requests its filters. Device names and search terms stay on this machine.

use super::{MAX_PRESET_BYTES, Preset};
use crate::net::{Http, write_atomically};
use honeyamp_search::fold;
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::time::Duration;

const RESULTS: &str = "https://raw.githubusercontent.com/jaakkopasanen/AutoEq/master/results";
const INDEX: &str = "INDEX.md";
const MAX_INDEX_BYTES: usize = 4 * 1024 * 1024;
const MAX_MODELS: usize = 25_000;
const REFRESH_AFTER: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// Different sources can measure the same model. Keep the upstream order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Model {
    pub name: String,
    pub source: String,
    path: String,
    model_key: String,
    source_key: String,
}

/// Read the cached index, refreshing it on demand when downloads are allowed.
pub fn catalogue(dir: &Path, http: &dyn Http, allowed: &dyn Fn() -> bool) -> Result<Vec<Model>, String> {
    load(&dir.join(INDEX), &format!("{RESULTS}/{INDEX}"), MAX_INDEX_BYTES, http, allowed, parse_index)
}

impl Model {
    /// Search the model and source in any word order, regardless of spacing in model numbers.
    pub fn matches(&self, query: &str) -> bool {
        model_words(query)
            .split_whitespace()
            .all(|word| self.model_key.contains(word) || self.source_key.contains(word))
    }

    /// Accept a missing manufacturer and common audio endpoint labels, but
    /// require the entire model designation, including any variant.
    pub fn recognizes(&self, device: &str) -> bool {
        let device = model_words(device);
        let mut label = device.as_str();
        for prefix in ["headphones ", "headset ", "speakers ", "earphones ", "bluetooth "] {
            label = label.strip_prefix(prefix).unwrap_or(label);
        }
        for suffix in [
            " hands free ag audio",
            " hands free",
            " analog stereo",
            " stereo",
            " headphones",
            " headset",
            " a2dp sink",
            " a2dp",
            " bluetooth",
            " audio",
        ] {
            label = label.strip_suffix(suffix).unwrap_or(label);
        }
        if !label.split_whitespace().any(distinctive) {
            return false;
        }
        let key = label.replace(' ', "");
        if key.len() < 4 || !self.model_key.ends_with(&key) {
            return false;
        }
        self.model_key == key
            || self.name.split_once(' ').is_some_and(|(_, model)| model_words(model).replace(' ', "") == key)
    }

    /// Each source has its own cache entry, even when the display names agree.
    pub fn load(&self, dir: &Path, http: &dyn Http, allowed: &dyn Fn() -> bool) -> Result<Preset, String> {
        let path = &self.path;
        let last = path.rsplit('/').next().unwrap_or_default();
        let url = format!("{RESULTS}/{path}/{last}%20ParametricEQ.txt");
        let file = dir.join(format!("{:x}.txt", Sha256::digest(path.as_bytes())));
        load(&file, &url, MAX_PRESET_BYTES, http, allowed, |text| Preset::from_apo(&self.name, text))
    }
}

fn model_words(text: &str) -> String {
    // A trailing plus can distinguish a different model.
    if text.contains('+') { fold(&text.replace('+', " plus ")) } else { fold(text) }
}

fn distinctive(word: &str) -> bool {
    const DEVICES: &[&str] = &["device", "dac", "codec", "headphones", "earphones", "headset", "speakers"];
    const AUDIO: &[&str] = &["audio", "output", "input", "stereo", "digital", "analog", "high", "definition", "usb"];
    const LABELS: &[&str] = &["generic", "unknown", "default", "system", "built", "in", "external", "internal"];
    const VARIANTS: &[&str] = &["bluetooth", "wireless", "pro", "max", "plus"];
    word.chars().any(char::is_alphabetic)
        && !DEVICES.contains(&word)
        && !AUDIO.contains(&word)
        && !LABELS.contains(&word)
        && !VARIANTS.contains(&word)
}

fn parse_index(text: &str) -> Result<Vec<Model>, String> {
    let models: Vec<_> = text.lines().filter_map(parse_row).take(MAX_MODELS + 1).collect();
    if models.is_empty() || models.len() > MAX_MODELS {
        return Err("Invalid AutoEq catalogue".into());
    }
    Ok(models)
}

fn parse_row(line: &str) -> Option<Model> {
    let (name, link) = line.trim().strip_prefix("- [")?.split_once("](./")?;
    // Both the label and the folder can contain parentheses.
    let (path, source) = link.rsplit_once(") by ")?;
    if [name, source].iter().any(|s| s.trim().is_empty() || s.chars().count() > 128 || s.chars().any(char::is_control))
        || path.len() > 1024
        || path.split('/').count() != 3
    {
        return None;
    }
    // Decode each component separately. Reject nested escapes and separators
    // before encoding the URL, even when the index came from the local cache.
    let mut parts = Vec::new();
    for part in path.split('/') {
        let part = percent_decode_str(part).decode_utf8().ok()?;
        if matches!(part.trim(), "" | "." | "..")
            || part.contains(['/', '\\', '%', ':', '?', '#'])
            || part.chars().any(char::is_control)
        {
            return None;
        }
        const ESCAPE: &AsciiSet = &NON_ALPHANUMERIC
            .remove(b'-')
            .remove(b'.')
            .remove(b'_')
            .remove(b'~')
            .remove(b'(')
            .remove(b')')
            .remove(b',')
            .remove(b'&')
            .remove(b'+');
        parts.push(utf8_percent_encode(&part, ESCAPE).to_string());
    }
    Some(Model {
        name: name.into(),
        source: source.into(),
        path: parts.join("/"),
        model_key: model_words(name).replace(' ', ""),
        source_key: model_words(source).replace(' ', ""),
    })
}

fn cached(path: &Path, limit: usize) -> Option<(String, bool)> {
    let file = File::open(path).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > limit as u64 {
        return None;
    }
    let fresh = meta.modified().ok().and_then(|time| time.elapsed().ok()).is_some_and(|age| age < REFRESH_AFTER);
    let mut text = String::new();
    file.take(limit as u64 + 1).read_to_string(&mut text).ok()?;
    (text.len() <= limit).then_some((text, fresh))
}

fn load<T>(
    path: &Path,
    url: &str,
    limit: usize,
    http: &dyn Http,
    allowed: &dyn Fn() -> bool,
    parse: impl Fn(&str) -> Result<T, String>,
) -> Result<T, String> {
    let stale = match cached(path, limit).and_then(|(text, fresh)| parse(&text).ok().map(|value| (value, fresh))) {
        Some((value, true)) => return Ok(value),
        Some((value, false)) => Some(value),
        None => None,
    };
    let refresh = || {
        if !allowed() {
            return Err("AutoEq downloads are off".into());
        }
        let (response, _) = http.get_checked(url, allowed).map_err(|e| format!("AutoEq request failed: {e}"))?;
        if response.status != 200 {
            return Err(format!("AutoEq returned HTTP {}", response.status));
        }
        if response.body.len() > limit {
            return Err("AutoEq file exceeds the size limit".into());
        }
        let text = std::str::from_utf8(&response.body).map_err(|_| "Invalid AutoEq text")?;
        let value = parse(text)?;
        if !allowed() {
            return Err("AutoEq downloads are off".into());
        }
        // A read-only cache must not prevent use of a valid download.
        let _ = write_atomically(path, &response.body);
        Ok(value)
    };
    refresh().or_else(|error| stale.ok_or(error))
}

#[cfg(test)]
mod tests;
