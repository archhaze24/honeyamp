use super::{Band, FilterKind};

/// Normalized biquad coefficients shared by the graph and both audio channels. Use f64
/// throughout the cascade to keep low frequencies accurate at high output rates.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Biquad {
    pub(super) frequency_hz: f32,
    pub(super) kind: FilterKind,
    pub(super) weighted_gain: f32,
    q: f32,
    history_gain: f64,
    b: [f64; 3],
    a: [f64; 2],
}

/// Transposed direct form II. Each delay holds a stereo pair.
#[derive(Clone, Copy, Default)]
pub(super) struct Delays([[f64; 2]; 2]);

impl Delays {
    pub(super) fn interpolate(&mut self, earlier: Self, fraction: f64) {
        for (next, prev) in self.0.as_flattened_mut().iter_mut().zip(earlier.0.as_flattened()) {
            *next = prev + (*next - prev) * fraction;
        }
    }
}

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
        Self {
            frequency_hz: band.frequency_hz,
            kind: band.kind,
            // Near a shelf's resonance, Q magnifies even a small change in gain.
            weighted_gain: match band.kind {
                FilterKind::Peak => band.gain_db,
                FilterKind::LowShelf | FilterKind::HighShelf => band.gain_db * band.q.max(1.0),
                _ => 0.0,
            },
            q: band.q,
            // For a tone at the center, the delays scale with (G - 1) / a0, where G
            // is the linear gain there. Retuning already accounts for 1 / sqrt(a0).
            history_gain: match band.kind {
                FilterKind::Peak => (gain * gain - 1.0) / a0.sqrt(),
                FilterKind::Notch => -1.0 / a0.sqrt(),
                _ => 1.0,
            },
            b: b.map(|value| value / a0),
            a: [a1 / a0, a2 / a0],
        }
    }

    pub(super) fn retune(&self, next: &Self, mut delays: Delays) -> Option<Delays> {
        if self == next {
            return Some(delays);
        }
        if self.kind != next.kind {
            return None;
        }
        // With zero input, (z1 + z2)^2 / (1 + a1 + a2) + (z1 - z2)^2 / (1 - a1 + a2)
        // cannot grow. Preserve it across tuning changes before applying the new gain.
        let [a1, a2] = self.a;
        let [next_a1, next_a2] = next.a;
        let sum = ((1.0 + next_a1 + next_a2) / (1.0 + a1 + a2)).sqrt();
        let difference = ((1.0 - next_a1 + next_a2) / (1.0 - a1 + a2)).sqrt();
        if !(0.5..=2.0).contains(&sum) || !(0.5..=2.0).contains(&difference) {
            return None;
        }
        // A shelf or cut can ring far above the nominal gain. Start fresh if the
        // resonance moves by more than its bandwidth or Q changes by over 2x.
        if !matches!(self.kind, FilterKind::Peak | FilterKind::Notch) {
            let shift = (sum - difference).abs() / sum.min(difference);
            if !(0.5..=2.0).contains(&(next.q / self.q)) || shift * f64::from(self.q.max(next.q)) > 1.0 {
                return None;
            }
        }
        // Avoid magnifying roundoff when a peak starts at almost zero dB.
        if self.history_gain.abs() < f64::from(f32::EPSILON) {
            return Some(Delays::default());
        }
        let scale = (next.history_gain / self.history_gain).clamp(-2.0, 2.0) * 0.5;
        let [first, second] = &mut delays.0;
        for (z1, z2) in first.iter_mut().zip(second) {
            let half_sum = (*z1 + *z2) * sum * scale;
            let half_difference = (*z1 - *z2) * difference * scale;
            *z1 = half_sum + half_difference;
            *z2 = half_sum - half_difference;
        }
        Some(delays)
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
        self.apply_block(std::array::from_mut(frame), delays);
    }

    pub(super) fn apply_block<const N: usize>(&self, frames: &mut [[f64; 2]; N], delays: &mut Delays) {
        let [b0, b1, b2] = self.b;
        let [a1, a2] = self.a;
        let [mut z1, mut z2] = delays.0;
        for frame in frames {
            for (i, sample) in frame.iter_mut().enumerate() {
                let input = *sample;
                let output = b0 * input + z1[i];
                let first = b1 * input - a1 * output + z2[i];
                let second = b2 * input - a2 * output;
                // Drop both delays together before a decaying tail reaches f64 subnormals.
                let keep = (1e-100..f64::INFINITY).contains(&(first.abs() + second.abs()));
                z1[i] = if keep { first } else { 0.0 };
                z2[i] = if keep { second } else { 0.0 };
                *sample = output;
            }
        }
        delays.0 = [z1, z2];
    }
}

#[test]
fn stereo_blocks_match_the_scalar_filter_and_both_delays_bit_for_bit() {
    let filter = Biquad::new(Band { gain_db: 6.0, ..Band::default() }, 48_000);
    let [b0, b1, b2] = filter.b;
    let [a1, a2] = filter.a;
    let mut delays = Delays::default();
    let mut scalar = [[0.0; 2]; 2];
    for mut block in [
        [[1e-102, -1e-98], [0.0, 0.0], [1.0, -0.5], [-0.75, 0.25]],
        [[0.0; 2]; 4],
        [[f64::MAX, 0.125], [0.0, 0.25], [-0.0, -f64::MAX], [0.0, 0.0]],
        [[0.125, -0.25]; 4],
    ] {
        // Keep the original channel-major calculation independent of the block implementation.
        let mut expected = block;
        for frame in &mut expected {
            for (sample, [z1, z2]) in frame.iter_mut().zip(&mut scalar) {
                let input = *sample;
                let output = b0 * input + *z1;
                *z1 = b1 * input - a1 * output + *z2;
                *z2 = b2 * input - a2 * output;
                if !(1e-100..f64::INFINITY).contains(&(z1.abs() + z2.abs())) {
                    *z1 = 0.0;
                    *z2 = 0.0;
                }
                *sample = output;
            }
        }
        filter.apply_block(&mut block, &mut delays);
        assert_eq!(block.map(|f| f.map(f64::to_bits)), expected.map(|f| f.map(f64::to_bits)));
        let [[l1, l2], [r1, r2]] = scalar;
        assert_eq!(delays.0.map(|z| z.map(f64::to_bits)), [[l1, r1], [l2, r2]].map(|z| z.map(f64::to_bits)));
    }
}
