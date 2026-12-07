//! The sample peaks of tracks, as the waveforms measured them, for gains whose tags state
//! no peak.
//!
//! A peak is known once the track's waveform was computed: for the track playing it
//! arrives from the waveform worker, for any other track it is read from the waveform
//! cache the first time it is asked for. What was found, or not found, is remembered for the
//! run; a rescan forgets it, since files may have changed.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use honeyamp_audio::loudness::MeasuredPeaks;

use super::loudness::PeakScope;
use super::waveform::cached_peak;

/// The peaks known so far. See the [module documentation](self).
pub(crate) struct PeakBook {
    /// The waveform cache folder.
    dir: PathBuf,
    /// Peaks by audio file; `None` where the cache had none when asked.
    known: HashMap<PathBuf, Option<f32>>,
}

impl PeakBook {
    pub(crate) fn new(dir: PathBuf) -> PeakBook {
        PeakBook { dir, known: HashMap::new() }
    }

    /// The peak of the file at `path`, when its waveform was ever computed.
    pub(crate) fn peak(&mut self, path: &Path) -> Option<f32> {
        if let Some(&known) = self.known.get(path) {
            return known;
        }
        let found = cached_peak(&self.dir, path);
        self.known.insert(path.to_path_buf(), found);
        found
    }

    /// A peak the waveform worker measured just now.
    pub(crate) fn insert(&mut self, path: PathBuf, peak: f32) {
        self.known.insert(path, Some(peak));
    }

    /// Forgets everything: the files may have changed.
    pub(crate) fn clear(&mut self) {
        self.known.clear();
    }

    /// The peaks for a gain of `scope` on the track at `track`, whose album has its tracks
    /// at `album` (the track among them). The album peak is the highest of the album's
    /// tracks measured so far, complete when all of them are.
    pub(crate) fn measured<'a>(
        &mut self,
        scope: PeakScope,
        track: &Path,
        album: impl IntoIterator<Item = &'a Path>,
    ) -> MeasuredPeaks {
        let usable = |peak: Option<f32>| peak.filter(|peak| *peak > 0.0).map(f64::from);
        let track_peak = usable(self.peak(track));
        if scope == PeakScope::Track {
            return MeasuredPeaks { track: track_peak, ..MeasuredPeaks::default() };
        }
        let mut highest: Option<f64> = None;
        let mut complete = true;
        let mut any = false;
        for path in album {
            any = true;
            match self.peak(path) {
                // A silent track is measured too; it just bounds nothing.
                Some(peak) => {
                    if let Some(peak) = usable(Some(peak)) {
                        highest = Some(highest.map_or(peak, |high| high.max(peak)));
                    }
                }
                None => complete = false,
            }
        }
        MeasuredPeaks { track: track_peak, album: highest, album_complete: any && complete }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn album_peaks_are_complete_only_with_every_track_measured() {
        let dir = tempfile::tempdir().expect("temp dir");
        let mut book = PeakBook::new(dir.path().join("waveforms"));
        let (one, two, three) = (dir.path().join("1.opus"), dir.path().join("2.opus"), dir.path().join("3.opus"));
        for path in [&one, &two, &three] {
            fs::write(path, b"audio").expect("written");
        }
        let album = || [one.as_path(), two.as_path(), three.as_path()];
        let nothing = book.measured(PeakScope::Album, &one, album());
        assert_eq!(nothing, MeasuredPeaks::default());

        book.insert(one.clone(), 0.25);
        book.insert(two.clone(), 0.5);
        let some = book.measured(PeakScope::Album, &one, album());
        assert_eq!(some, MeasuredPeaks { track: Some(0.25), album: Some(0.5), album_complete: false });
        assert_eq!(book.measured(PeakScope::Track, &one, album()).album, None, "not looked at");

        book.insert(three.clone(), 0.125);
        let all = book.measured(PeakScope::Album, &three, album());
        assert_eq!(all, MeasuredPeaks { track: Some(0.125), album: Some(0.5), album_complete: true });

        // A silent track is measured and bounds nothing.
        book.insert(three.clone(), 0.0);
        let silent = book.measured(PeakScope::Album, &three, album());
        assert_eq!(silent, MeasuredPeaks { track: None, album: Some(0.5), album_complete: true });
        book.clear();
        assert_eq!(book.peak(&one), None, "forgotten, and nothing in the cache");
    }
}
