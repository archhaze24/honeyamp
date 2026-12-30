use std::{cell::Cell, rc::Rc};

use honeyamp_core::audio::dsp::{Band, DspPlan, DspSettings};
use honeyamp_ui::motion::{Clock, Motion, Spring, Time, Tween, lerp};

use super::{frequency, position};

/// Logarithmic frequency as a fraction of the plot width, then gain in dB.
pub(super) type Line = Vec<(f32, f32)>;

pub(super) fn level(line: &Line, x: f32) -> f32 {
    let split = line.partition_point(|(u, _)| *u < x);
    match (line[..split].last(), line.get(split)) {
        (_, Some(&(b, db))) if b == x => db,
        (Some(&(a, low)), Some(&(b, high))) => lerp(low, high, (x - a) / (b - a)),
        _ => 0.,
    }
}

fn sample(plan: &DspPlan, bands: &[Band], resolution: usize) -> Line {
    let end = (plan.sample_rate() as f32 * 0.5).min(20_000.);
    if end <= 20. {
        return vec![];
    }
    let mut hz: Vec<_> = (0..=resolution).map(|i| frequency(i as f32 / resolution as f32 * position(end))).collect();
    // At high Q, especially near Nyquist, a uniform grid can miss the notch entirely.
    hz.extend(bands.iter().map(|b| b.frequency_hz).filter(|f| *f < end));
    hz.sort_unstable_by(f32::total_cmp);
    hz.dedup();
    hz.into_iter().map(|f| (position(f), plan.response_db(f).clamp(-12., 12.))).collect()
}

#[derive(Clone, Default)]
pub(super) struct Curves {
    pub total: Rc<Line>,
    pub bands: Rc<Vec<Rc<Line>>>,
    pub selected_target: Option<Band>,
    pub label_below: Rc<Cell<Option<usize>>>,
}

/// Only interpolate the graph. Every keystroke reaches the audio engine and
/// numeric controls immediately, including repeats between rendered frames.
struct BandMotion {
    index: usize,
    axes: [Spring; 3],
}

impl BandMotion {
    // Scale each axis so settling within a fraction of a unit is imperceptible.
    fn axes(band: Band) -> [f32; 3] {
        [position(band.frequency_hz) * 2048., band.gain_db * 64., band.q * 100.]
    }

    fn follow(&mut self, band: &mut Band, now: Time) -> bool {
        let [hz, gain, q] = Self::axes(*band);
        let mut moving = false;
        for (axis, target) in self.axes.iter_mut().zip([hz, gain, q]) {
            if axis.target() != target {
                axis.retarget(now, target, 92.);
            }
            moving |= axis.settle(now);
        }
        let [x, y, width] = self.axes.map(|s| s.value(now));
        if x != hz {
            band.frequency_hz = frequency(x / 2048.).clamp(20., 20000.);
        }
        if y != gain {
            band.gain_db = (y / 64.).clamp(-12., 12.);
        }
        if width != q {
            band.q = (width / 100.).clamp(0.1, 12.);
        }
        moving
    }
}

#[derive(Default)]
pub(super) struct Response {
    motion: Option<BandMotion>,
    rate: u32,
    bands: Vec<Band>,
    parametric: bool,
    target: Curves,
    start: Line,
    progress: Option<Tween>,
}

impl Response {
    /// A handle must ride the very same response that is being drawn. Sampling a
    /// fading curve at the destination frequency makes the peak dip on each key.
    pub fn glide(&mut self, bands: &mut [Band], editing: Option<usize>, now: Time) -> bool {
        let Some(index) = editing.filter(|&index| index < bands.len()) else {
            self.motion = None;
            return false;
        };
        let band = &mut bands[index];
        if self.motion.as_ref().is_none_or(|m| m.index != index) {
            self.motion = Some(BandMotion { index, axes: BandMotion::axes(*band).map(Spring::rest) });
        }
        self.motion.as_mut().unwrap().follow(band, now)
    }

    fn current(&self, now: Time) -> Curves {
        let Some(tween) = self.progress.filter(|t| !t.done(now)) else { return self.target.clone() };
        let t = tween.value(now);
        let total = self.target.total.iter().map(|&(x, db)| (x, lerp(level(&self.start, x), db, t))).collect();
        Curves { total: Rc::new(total), ..self.target.clone() }
    }

    pub fn moving(&self, now: Time) -> bool {
        self.progress.is_some_and(|t| !t.done(now))
    }

    pub fn frame(
        &mut self,
        bands: &[Band],
        parametric: bool,
        rate: u32,
        direct: bool,
        clock: &Clock,
        now: Time,
    ) -> Curves {
        if self.rate != rate || self.bands != bands || self.parametric != parametric {
            // A single graphic slider follows the pointer immediately. Presets and changes
            // of bank start at the visible curve, including when undo reverses a transition.
            let fader = !parametric
                && !self.parametric
                && self.bands.len() == bands.len()
                && self.bands.iter().zip(bands).filter(|(a, b)| a != b).count() == 1;
            if self.target.total.is_empty() || fader || direct || clock.reduce_motion() {
                self.progress = None;
            } else {
                self.start = (*self.current(now).total).clone();
                self.progress = Some(clock.tween_at(now, 0., 1., Motion { seconds: 0.21, ..Motion::REFLOW }));
            }
            // This preview stays editable in bypass. The preamp follows the filters.
            let preview = |filters: &[Band], resolution| {
                let dsp = DspSettings { eq_enabled: true, bands: filters.to_vec(), ..Default::default() };
                dsp.prepare(rate).map_or_else(|_| vec![], |plan| sample(&plan, filters, resolution))
            };
            self.target.total = Rc::new(preview(bands, 384));
            self.target.bands = Rc::new(if parametric {
                bands
                    .iter()
                    .enumerate()
                    .map(|(i, band)| {
                        if let Some(line) = self.target.bands.get(i)
                            && self.rate == rate
                            && self.bands.get(i) == Some(band)
                        {
                            return line.clone();
                        }
                        Rc::new(
                            if band.enabled
                                && (!band.kind.uses_gain() || band.gain_db != 0.)
                                && band.frequency_hz < rate as f32 * 0.5
                            {
                                preview(std::slice::from_ref(band), 144)
                            } else {
                                Vec::new()
                            },
                        )
                    })
                    .collect()
            } else {
                Vec::new()
            });
            bands.clone_into(&mut self.bands);
            self.rate = rate;
            self.parametric = parametric;
        }
        if direct || clock.reduce_motion() || !self.moving(now) {
            self.progress = None;
        }
        self.current(now)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_response_captures_narrow_notches_and_stops_at_nyquist() {
        use honeyamp_core::audio::dsp::FilterKind;

        let clock = Clock::new();
        let mut response = Response::default();
        let notch = Band { frequency_hz: 19871., kind: FilterKind::Notch, q: 12., ..Default::default() };
        let high = response.frame(&[notch], true, 44_100, false, &clock, Time(0.));
        assert_eq!(level(&high.total, position(notch.frequency_hz)), -12.);
        let low = response.frame(&[notch], true, 32_000, true, &clock, Time(0.));
        assert!(low.total.iter().all(|(x, db)| *db == 0. && *x <= position(16_000.) + 1e-6));
        assert!(low.bands[0].is_empty());
    }

    #[test]
    fn held_frequency_keys_keep_the_peak_handle_and_filter_on_the_same_curve() {
        let clock = Clock::new();
        let mut response = Response::default();
        let start = Band { frequency_hz: 768., gain_db: 7.7, q: 1.1, ..Band::default() };
        let spare = Band { frequency_hz: 180., ..Band::default() };
        let mut render = |hz: f32, t, editing| {
            let mut bands = [Band { frequency_hz: hz, ..start }, spare];
            let now = Time(t);
            let moving = response.glide(&mut bands, editing, now);
            let plot = response.frame(&bands, true, 48_000, true, &clock, now);
            let x = position(bands[0].frequency_hz);
            assert!((level(&plot.total, x) - start.gain_db).abs() < 0.001);
            assert!((level(&plot.bands[0], x) - start.gain_db).abs() < 0.001);
            assert_eq!(bands[0].q, start.q);
            assert_eq!(bands[1], spare);
            (bands[0].frequency_hz, moving, plot.bands[1].clone())
        };

        let (first, moving, spare) = render(768., 0., Some(0));
        assert!(!moving);
        assert!((render(920., 0.02, Some(0)).0 - first).abs() < 0.001);
        let (middle, moving, unchanged) = render(920., 0.039, Some(0));
        assert!(moving && (768.01..919.99).contains(&middle));
        assert!(Rc::ptr_eq(&spare, &unchanged));
        assert!((render(1110., 0.039, Some(0)).0 - middle).abs() < 0.001);
        let next = render(1110., 0.064, Some(0)).0;
        assert!(next > middle);
        assert!((render(830., 0.064, Some(0)).0 - next).abs() < 0.001);
        let (end, moving, _) = render(830., 0.42, Some(0));
        assert!(!moving);
        assert_eq!(end, 830.);
        assert!(render(1110., 0.43, Some(0)).1);
        // A mouse drag or reduced motion takes over at the exact requested value.
        let (direct, moving, _) = render(1500., 0.44, None);
        assert_eq!(direct, 1500.);
        assert!(!moving);
        assert!(!render(1500., 0.46, Some(0)).1);
    }

    #[test]
    fn edits_reverse_at_the_visible_level_and_reduced_motion_settles_immediately() {
        let mut clock = Clock::new();
        let mut response = Response::default();
        let flat = Band::default();
        let boost = Band { gain_db: 6., ..flat };
        let center = position(flat.frequency_hz);
        response.frame(&[flat], true, 48_000, false, &clock, Time(0.));
        response.frame(&[boost], true, 48_000, false, &clock, Time(0.));
        let before = response.frame(&[boost], true, 48_000, false, &clock, Time(0.05));
        assert!((0.1..5.9).contains(&level(&before.total, center)));
        let after = response.frame(&[flat], true, 48_000, false, &clock, Time(0.05));
        assert_eq!(level(&after.total, center), level(&before.total, center));
        clock.set_reduce_motion(true);
        let still = response.frame(&[flat], true, 48_000, false, &clock, Time(0.06));
        assert_eq!(level(&still.total, center), 0.);
        assert!(!response.moving(Time(0.06)));
    }
}
