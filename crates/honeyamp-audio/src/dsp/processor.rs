use super::{Compressor, DspPlan, MAX_BANDS, biquad::Delays};
use crate::limiter::PeakEnvelope;
use crate::loudness::db_to_linear;

fn input_frame(frame: [f32; 2]) -> [f64; 2] {
    // A bad source sample must not poison the feedback path for the rest of the track.
    frame.map(|sample| if sample.is_finite() { f64::from(sample) } else { 0.0 })
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Dynamics {
    threshold: f64,
    exponent: f64,
    attack: f64,
    release: f64,
    makeup: f64,
}

impl Dynamics {
    pub(super) fn new(compressor: Compressor, rate: u32) -> Self {
        let step = |ms: f32| 1.0 - (-1000.0 / (f64::from(ms) * f64::from(rate))).exp();
        Self {
            threshold: db_to_linear(f64::from(compressor.threshold_db)),
            exponent: f64::from(compressor.ratio).recip() - 1.0,
            attack: step(compressor.attack_ms),
            release: step(compressor.release_ms),
            makeup: db_to_linear(f64::from(compressor.makeup_db)),
        }
    }

    fn apply(&self, frame: &mut [f64; 2], gain: &mut f64) {
        let peak = frame[0].abs().max(frame[1].abs());
        // Above threshold only 1/ratio of the excess in dB remains. Smooth the resulting
        // linear gain with the same envelope on both channels to keep the stereo image.
        let target = if peak > self.threshold { (peak / self.threshold).powf(self.exponent) } else { 1.0 };
        let step = if target < *gain { self.attack } else { self.release };
        *gain += step * (target - *gain);
        let scale = *gain * self.makeup;
        frame[0] *= scale;
        frame[1] *= scale;
    }
}

/// Filter delays at a particular media frame. The decoder prepares them
/// ahead of a change in tempo, leaving the compressor on the playback clock.
#[derive(Clone)]
pub(crate) struct FilterHistory {
    plan: DspPlan,
    delays: [Delays; MAX_BANDS],
}

impl FilterHistory {
    pub(crate) fn prepare(plan: DspPlan, input: &[f32]) -> Option<Self> {
        if plan.filters().is_empty() {
            return None;
        }
        let mut history = Self { plan, delays: [Delays::default(); MAX_BANDS] };
        history.advance(input);
        Some(history)
    }

    /// For a linear filter, interpolating two adjacent states also
    /// interpolates their response to every sample that follows.
    pub(crate) fn advance_fraction(&mut self, next: &[f32; 2], fraction: f64) {
        let earlier = self.delays;
        self.advance(next);
        for (state, previous) in self.delays.iter_mut().zip(earlier) {
            state.interpolate(previous, fraction);
        }
    }

    pub(crate) fn advance(&mut self, input: &[f32]) {
        for frame in input.as_chunks::<2>().0 {
            let mut frame = input_frame(*frame);
            for (filter, state) in self.plan.filters().iter().zip(&mut self.delays) {
                filter.apply(&mut frame, state);
            }
        }
    }
}

struct Chain {
    plan: DspPlan,
    delays: [Delays; MAX_BANDS],
    gain: f64,
}

impl Chain {
    fn new(plan: DspPlan) -> Self {
        Self { plan, delays: [Delays::default(); MAX_BANDS], gain: 1.0 }
    }

    fn changed(&self, plan: DspPlan) -> Self {
        let mut next = Self::new(plan);
        if plan.dynamics.is_some_and(|dynamics| dynamics.exponent != 0.0) {
            next.gain = self.gain;
        }
        let old = self.plan.filters();
        let new = plan.filters();
        let prefix = old.iter().zip(new).take_while(|(a, b)| a == b).count();
        next.delays[..prefix].copy_from_slice(&self.delays[..prefix]);

        // A slider drops out of the plan at zero gain. Align the remaining bands
        // from the end so the filters after that slider keep their history.
        let remaining = old.len().min(new.len()) - prefix;
        if remaining == 0 {
            return next;
        }
        let from = old.len() - remaining;
        let to = new.len() - remaining;
        let skipped = old[prefix..from].iter().chain(&new[prefix..to]);
        if skipped.clone().any(|band| !band.kind.uses_gain()) {
            return next;
        }

        // A large profile change can leave a substantial boost in later filters.
        // Treat a combined change above 6 dB, weighted for shelf resonance, as a new profile.
        let pairs = old[from..].iter().zip(&new[to..]);
        let change = skipped.map(|band| band.weighted_gain.abs()).sum::<f32>()
            + pairs.clone().map(|(a, b)| (a.weighted_gain - b.weighted_gain).abs()).sum::<f32>();
        if change > 6.0 {
            return next;
        }
        for (i, (a, b)) in pairs.enumerate() {
            let Some(delays) = a.retune(b, self.delays[from + i]) else { break };
            next.delays[to + i] = delays;
        }
        next
    }

    fn process(&mut self, mut frame: [f64; 2]) -> [f64; 2] {
        for (filter, delays) in self.plan.filters().iter().zip(&mut self.delays) {
            filter.apply(&mut frame, delays);
        }
        self.after_eq(frame)
    }

    fn after_eq(&mut self, mut frame: [f64; 2]) -> [f64; 2] {
        frame[0] *= self.plan.preamp;
        frame[1] *= self.plan.preamp;
        if let Some(dynamics) = &self.plan.dynamics {
            dynamics.apply(&mut frame, &mut self.gain);
        }
        if self.plan.mono {
            frame = [frame[0] * 0.5 + frame[1] * 0.5; 2];
        }
        frame
    }
}

/// Stateful stereo processing. The processor keeps its buffers inline and needs no locks or
/// allocations in the callback. Keep it across consecutive blocks and gapless track boundaries.
pub struct Processor {
    active: Chain,
    overflow: PeakEnvelope,
    previous: Option<Chain>,
    pending: Option<DspPlan>,
    elapsed: u32,
    started: bool,
}

impl Processor {
    /// Start with the requested response and no filter history.
    pub fn new(plan: DspPlan) -> Self {
        let overflow = PeakEnvelope::new(f64::from(plan.sample_rate));
        Self { active: Chain::new(plan), overflow, previous: None, pending: None, elapsed: 0, started: false }
    }

    /// Crossfade over 10 ms. During a fade only the newest subsequent edit is kept. A new
    /// output rate starts a new stream and discards all history at the old rate.
    pub fn set_plan(&mut self, plan: DspPlan) {
        self.change_plan(plan, true);
    }

    /// When resuming from silence the output already has its own fade. Apply the
    /// latest edit on its first frame, keeping the state of unchanged effects.
    pub(crate) fn change_plan(&mut self, plan: DspPlan, audible: bool) {
        if !self.started || plan.sample_rate != self.active.plan.sample_rate || (!audible && plan.is_bypassed()) {
            *self = Self::new(plan);
            return;
        }
        if audible && self.previous.is_some() && self.elapsed > 0 {
            self.pending = (plan != self.active.plan).then_some(plan);
            return;
        }
        // Several edits can arrive before the first frame of the fade. Only the last one
        // should be audible, even if it puts the controls back where they started.
        if let Some(previous) = self.previous.take()
            && (self.elapsed == 0 || previous.plan == plan)
        {
            self.active = previous;
        }
        self.pending = None;
        self.elapsed = 0;
        if plan != self.active.plan {
            let next = self.active.changed(plan);
            let old = std::mem::replace(&mut self.active, next);
            self.previous = audible.then_some(old);
        }
    }

    /// A newer EQ edit can overtake preparation on the decoder thread.
    pub(crate) fn align_filters(&mut self, history: &FilterHistory) {
        if self.active.plan.filters() == history.plan.filters() {
            self.active.delays = history.delays;
        }
    }

    /// Discard filter tails and gain reduction after a discontinuity such as a seek. Keep the
    /// latest requested plan, even when called in the middle of a transition.
    pub fn reset(&mut self) {
        *self = Self::new(self.pending.unwrap_or(self.active.plan));
    }

    /// Process complete interleaved stereo frames in place. A trailing unpaired sample stays
    /// untouched. With all effects off and no fade in progress the buffer passes bit for bit.
    pub fn process(&mut self, stereo: &mut [f32]) {
        if stereo.len() < 2 {
            return;
        }
        self.started = true;
        if self.previous.is_none() && self.active.plan.is_bypassed() {
            return;
        }
        let mut frames = stereo.as_chunks_mut::<2>().0;
        if self.previous.is_none() && !self.active.plan.filters().is_empty() {
            // Reuse each band's coefficients and stereo delays across a short block.
            // Keep the entire cascade in f64 and finish leftover frames immediately.
            let (blocks, tail) = frames.as_chunks_mut::<4>();
            for block in blocks {
                let mut samples = block.map(input_frame);
                for (filter, delays) in self.active.plan.filters().iter().zip(&mut self.active.delays) {
                    filter.apply_block(&mut samples, delays);
                }
                for (frame, filtered) in block.iter_mut().zip(samples) {
                    let output = self.active.after_eq(filtered);
                    *frame = self.output_frame(output);
                }
            }
            frames = tail;
        }
        let fade_frames = self.active.plan.sample_rate.div_ceil(100);
        for frame in frames {
            let input = input_frame(*frame);
            let mut output = self.active.process(input);
            if let Some(previous) = &mut self.previous {
                self.elapsed += 1;
                let t = f64::from(self.elapsed) / f64::from(fade_frames);
                let mix = t * t * (3.0 - 2.0 * t);
                let old = previous.process(input);
                for (value, before) in output.iter_mut().zip(old) {
                    *value = before * (1.0 - mix) + *value * mix;
                }
                if self.elapsed == fade_frames {
                    self.previous = None;
                    if let Some(plan) = self.pending.take() {
                        self.set_plan(plan);
                    } else if self.active.plan.is_bypassed() {
                        // The mix is fully dry. Leave this frame and the rest of the block untouched.
                        self.overflow = PeakEnvelope::new(f64::from(self.active.plan.sample_rate));
                        return;
                    }
                }
            }
            *frame = self.output_frame(output);
        }
    }

    fn output_frame(&mut self, output: [f64; 2]) -> [f32; 2] {
        // Extreme stacks can exceed even the float range. Keep the ratio between
        // channels, leaving ordinary peaks above full scale for the output limiter.
        self.overflow.apply(output, f64::from(f32::MAX)).map(|sample| if sample.is_subnormal() { 0.0 } else { sample })
    }
}
