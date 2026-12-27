//! Helpers for what a player draws: waveform peaks of a file and a tap on the output.

mod tap;
mod waveform;

pub use self::tap::SpectrumTap;
pub use self::waveform::{Peaks, stream_peaks, stream_peaks_with_progress, waveform_peaks};
