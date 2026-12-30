//! Stereo peak control for conversion to the mix and device formats.

/// Time constant for releasing a reduction once the peak hold expires.
const RELEASE_SECONDS: f64 = 0.1;

/// Lower the gain immediately on overload and hold it between bass peaks. Both channels
/// share the same gain. A full-scale input with no prior overload passes unchanged.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PeakEnvelope {
    // Even the reciprocal of f32::MAX fits within the normal range of f64.
    gain: f64,
    release: f64,
    hold_frames: u32,
    remaining: u32,
}

impl PeakEnvelope {
    pub(crate) fn new(rate: f64) -> Self {
        let rate = rate.max(1.0);
        let release = 1.0 - (-1.0 / (RELEASE_SECONDS * rate)).exp();
        // Adjacent peaks of a 20 Hz sine are 25 ms apart when measured by magnitude.
        let hold_frames = (0.025 * rate).ceil() as u32;
        Self { gain: 1.0, release, hold_frames, remaining: 0 }
    }

    pub(crate) fn at_unity(&self) -> bool {
        self.gain == 1.0
    }

    pub(crate) fn apply(&mut self, frame: [f64; 2], ceiling: f64) -> [f32; 2] {
        let peak = frame[0].abs().max(frame[1].abs());
        if self.at_unity() && peak <= ceiling {
            return frame.map(|x| x as f32);
        }

        // At some rates the sampled peak of every other half-cycle is a little lower.
        // Renew the hold without relaxing the gain on those near misses.
        if peak > ceiling && peak * self.gain >= ceiling * (1.0 - 1e-4) {
            self.gain = self.gain.min(ceiling / peak);
            self.remaining = self.hold_frames;
        }
        let gain = self.gain;
        if self.remaining > 0 {
            self.remaining -= 1;
        } else if gain < 1.0 {
            // Bound the relative change even when many filters boost the same frequency.
            self.gain += self.release * (1.0 - gain).min(4.0 * gain);
            if self.gain > 1.0 - 1e-4 {
                self.gain = 1.0;
            }
        }
        frame.map(|x| (x * gain) as f32)
    }
}
