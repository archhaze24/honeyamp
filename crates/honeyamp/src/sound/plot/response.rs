use std::rc::Rc;

use honeyamp_core::audio::dsp::{Band, DspPlan, DspSettings};
use honeyamp_ui::motion::{Clock, Motion, Time, Tween, lerp};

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
    pub bands: Rc<Vec<Line>>,
}

#[derive(Default)]
pub(super) struct Response {
    rate: u32,
    bands: Vec<Band>,
    parametric: bool,
    target: Curves,
    start: Line,
    progress: Option<Tween>,
}

impl Response {
    fn current(&self, now: Time) -> Curves {
        let Some(tween) = self.progress.filter(|t| !t.done(now)) else { return self.target.clone() };
        let t = tween.value(now);
        let total = self.target.total.iter().map(|&(x, db)| (x, lerp(level(&self.start, x), db, t))).collect();
        Curves { total: Rc::new(total), bands: self.target.bands.clone() }
    }

    pub fn moving(&self, now: Time) -> bool {
        self.progress.is_some_and(|t| !t.done(now))
    }

    pub fn frame(
        &mut self,
        bands: &[Band],
        parametric: bool,
        rate: u32,
        dragging: bool,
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
            if self.target.total.is_empty() || fader || dragging || clock.reduce_motion() {
                self.progress = None;
            } else {
                self.start = (*self.current(now).total).clone();
                self.progress = Some(clock.tween_at(now, 0., 1., Motion { seconds: 0.21, ..Motion::REFLOW }));
            }
            self.rate = rate;
            self.bands = bands.to_vec();
            self.parametric = parametric;
            // This preview stays editable in bypass. The preamp follows the filters.
            let preview = |filters: &[Band], resolution| {
                let dsp = DspSettings { eq_enabled: true, bands: filters.to_vec(), ..Default::default() };
                dsp.prepare(rate).map_or_else(|_| vec![], |plan| sample(&plan, filters, resolution))
            };
            self.target.total = Rc::new(preview(bands, 384));
            self.target.bands = Rc::new(if parametric {
                bands
                    .iter()
                    .map(|band| {
                        if band.enabled
                            && (!band.kind.uses_gain() || band.gain_db != 0.)
                            && band.frequency_hz < rate as f32 * 0.5
                        {
                            preview(std::slice::from_ref(band), 144)
                        } else {
                            Vec::new()
                        }
                    })
                    .collect()
            } else {
                Vec::new()
            });
        }
        if dragging || clock.reduce_motion() || !self.moving(now) {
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
