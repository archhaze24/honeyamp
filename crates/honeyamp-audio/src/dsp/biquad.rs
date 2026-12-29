use super::{Band, FilterKind};

/// Normalized biquad coefficients shared by the graph and both audio channels. Use f64
/// throughout the cascade to keep low frequencies accurate at high output rates.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Biquad {
    pub(super) frequency_hz: f32,
    b: [f64; 3],
    a: [f64; 2],
}

/// Two delays per channel in transposed direct form II.
#[derive(Clone, Copy, Default)]
pub(super) struct Delays([[f64; 2]; 2]);

impl Biquad {
    pub(super) fn new(band: Band, sample_rate: u32) -> Self {
        // Audio EQ Cookbook formulas with Q defining the bandwidth or shelf resonance.
        // https://www.w3.org/TR/audio-eq-cookbook/
        let angle = std::f64::consts::TAU * f64::from(band.frequency_hz) / f64::from(sample_rate);
        let (sin, cos) = angle.sin_cos();
        let alpha = sin / (2.0 * f64::from(band.q));
        let gain = 10.0_f64.powf(f64::from(band.gain_db) / 40.0);
        let denominator = [1.0 + alpha, -2.0 * cos, 1.0 - alpha];
        let (b, [a0, a1, a2]) = match band.kind {
            FilterKind::Peak => (
                [1.0 + alpha * gain, -2.0 * cos, 1.0 - alpha * gain],
                [1.0 + alpha / gain, -2.0 * cos, 1.0 - alpha / gain],
            ),
            FilterKind::LowShelf | FilterKind::HighShelf => {
                let sign = if band.kind == FilterKind::LowShelf { 1.0 } else { -1.0 };
                let c = sign * cos;
                let beta = 2.0 * gain.sqrt() * alpha;
                let plus = gain + 1.0;
                let minus = gain - 1.0;
                let top = plus - minus * c;
                let bottom = plus + minus * c;
                (
                    [gain * (top + beta), 2.0 * sign * gain * (minus - plus * c), gain * (top - beta)],
                    [bottom + beta, -2.0 * sign * (minus + plus * c), bottom - beta],
                )
            }
            FilterKind::LowCut => {
                let b0 = (1.0 + cos) * 0.5;
                ([b0, -2.0 * b0, b0], denominator)
            }
            FilterKind::HighCut => {
                let b0 = (1.0 - cos) * 0.5;
                ([b0, 2.0 * b0, b0], denominator)
            }
            FilterKind::Notch => ([1.0, -2.0 * cos, 1.0], denominator),
        };
        Self { frequency_hz: band.frequency_hz, b: b.map(|value| value / a0), a: [a1 / a0, a2 / a0] }
    }

    pub(super) fn response_db(&self, sin: f64, cos: f64) -> f64 {
        // Multiply numerator and denominator by exp(i*w) to evaluate each with a single angle.
        let power = |[x, y, z]: [f64; 3]| {
            let real = (x + z) * cos + y;
            let imaginary = (x - z) * sin;
            real * real + imaginary * imaginary
        };
        10.0 * (power(self.b) / power([1.0, self.a[0], self.a[1]])).log10()
    }

    pub(super) fn apply(&self, frame: &mut [f64; 2], delays: &mut Delays) {
        let [b0, b1, b2] = self.b;
        let [a1, a2] = self.a;
        for (sample, [z1, z2]) in frame.iter_mut().zip(&mut delays.0) {
            let input = *sample;
            let output = b0 * input + *z1;
            *z1 = b1 * input - a1 * output + *z2;
            *z2 = b2 * input - a2 * output;
            *sample = output;
        }
    }
}
