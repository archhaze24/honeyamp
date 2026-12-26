//! Long-running work in the background, as an interface shows it: what runs, how far it
//! is and how long it still takes.
//!
//! Every such job (a rescan of the library, building the caches, later others) reports a
//! [`TaskProgress`] now and then, the last one with [`TaskProgress::finished`] set. An
//! interface keeps the latest progress of each [`TaskKind`] and shows it in a status
//! indicator; [`Eta`] works out the time left from how fast the work went so far.

use std::time::{Duration, Instant};

use honeyamp_i18n::tr;

use crate::command::{CacheBuildAction, Command};

/// What runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum TaskKind {
    /// The first music folders are being indexed.
    Scan,
    /// The library folders are scanned for changes.
    Rescan,
    /// The caches of the whole library are built (`cache-build`).
    CacheBuild,
}

impl TaskKind {
    /// Whether this task scans music folders.
    pub fn is_scan(self) -> bool {
        matches!(self, Self::Scan | Self::Rescan)
    }

    /// What the task does, for a status indicator: `Rescanning`, `Building caches`.
    pub fn label(self) -> &'static str {
        match self {
            TaskKind::Scan => tr("card-scan"),
            TaskKind::Rescan => tr("card-rescanning"),
            TaskKind::CacheBuild => tr("card-building"),
        }
    }

    /// What its count counts, plural: `files`, `items`.
    pub fn unit(self) -> &'static str {
        match self {
            TaskKind::Scan | TaskKind::Rescan => tr("card-files"),
            TaskKind::CacheBuild => tr("card-items"),
        }
    }

    /// The command that stops the task, for one that can be stopped.
    pub fn stop_command(self) -> Option<Command> {
        match self {
            TaskKind::Scan | TaskKind::Rescan => None,
            TaskKind::CacheBuild => Some(Command::CacheBuild(CacheBuildAction::Stop)),
        }
    }
}

/// How far the network work of a cache build is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CacheNetworkProgress {
    /// Artist lookups completed.
    pub pictures_done: usize,
    /// Artist lookups scheduled.
    pub pictures_total: usize,
    /// Track lookups completed.
    pub lyrics_done: usize,
    /// Track lookups scheduled.
    pub lyrics_total: usize,
    /// The network work was interrupted.
    pub stopped: bool,
}

/// How far a task is.
#[derive(Clone, Debug, PartialEq)]
pub struct TaskProgress {
    /// What runs.
    pub kind: TaskKind,
    /// How many items are done (files read, waveforms and covers made).
    pub done: u64,
    /// How many items there are; `None` while that is not known yet.
    pub total: Option<u64>,
    /// How much of the work is done, 0 to 1, weighted by how long each item takes;
    /// `None` while that is not known yet.
    pub fraction: Option<f32>,
    /// About how long the rest takes; `None` while there is no good guess.
    pub eta: Option<Duration>,
    /// The pictures and lyrics being looked up alongside the local work.
    pub network: Option<CacheNetworkProgress>,
    /// Whether the task is over (done, stopped or failed): the last report of a run.
    pub finished: bool,
}

impl TaskProgress {
    /// A task that has just started and knows nothing yet.
    pub fn started(kind: TaskKind) -> TaskProgress {
        TaskProgress { kind, done: 0, total: None, fraction: None, eta: None, network: None, finished: false }
    }

    /// The last report of a run.
    pub fn finished(kind: TaskKind) -> TaskProgress {
        TaskProgress { finished: true, ..TaskProgress::started(kind) }
    }

    /// The share of the work done as a whole percentage, when known: never 100 before the
    /// task is over.
    ///
    /// ```
    /// use honeyamp_core::task::{TaskKind, TaskProgress};
    ///
    /// let mut progress = TaskProgress::started(TaskKind::CacheBuild);
    /// assert_eq!(progress.percent(), None);
    /// progress.fraction = Some(0.996);
    /// assert_eq!(progress.percent(), Some(99));
    /// ```
    pub fn percent(&self) -> Option<u8> {
        let fraction = self.fraction.filter(|fraction| fraction.is_finite())?.clamp(0.0, 1.0);
        let percent = (fraction * 100.0).floor() as u8;
        Some(if self.finished { percent } else { percent.min(99) })
    }
}

/// A time as a person estimates it: `under a minute`, `12 min`, `1 h 5 min`, `3 h`.
/// Minutes are rounded up: a task never takes longer than it said by rounding.
///
/// ```
/// use std::time::Duration;
/// use honeyamp_core::task::rough_duration;
///
/// assert_eq!(rough_duration(Duration::from_secs(40)), "under a minute");
/// assert_eq!(rough_duration(Duration::from_secs(61)), "2 min");
/// assert_eq!(rough_duration(Duration::from_secs(3600 + 4 * 60 + 1)), "1 h 5 min");
/// assert_eq!(rough_duration(Duration::from_secs(3 * 3600)), "3 h");
/// ```
pub fn rough_duration(duration: Duration) -> String {
    let seconds = duration.as_secs();
    if seconds < 60 {
        return tr("card-under-minute").to_string();
    }
    let minutes = seconds.div_ceil(60);
    match (minutes / 60, minutes % 60) {
        (0, minutes) => honeyamp_i18n::format("card-minutes", &[("minutes", minutes.into())]),
        (hours, 0) => honeyamp_i18n::format("card-hours", &[("hours", hours.into())]),
        (hours, minutes) => {
            honeyamp_i18n::format("card-hours-minutes", &[("hours", hours.into()), ("minutes", minutes.into())])
        }
    }
}

/// A count with thousands separated by commas, as the interface writes counts:
/// `11,234`.
///
/// ```
/// assert_eq!(honeyamp_core::task::count(1_234_567), "1,234,567");
/// assert_eq!(honeyamp_core::task::count(999), "999");
/// ```
pub fn count(value: u64) -> String {
    let digits = value.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (at, digit) in digits.chars().enumerate() {
        if at > 0 && (digits.len() - at).is_multiple_of(3) {
            out.push_str(tr("card-group"));
        }
        out.push(digit);
    }
    out
}

/// A size on disk in the units people read: `840 KB`, `130 MB`, `1.2 GB` (powers of
/// 1000, as the systems' file browsers show them).
///
/// ```
/// assert_eq!(honeyamp_core::task::size(12_300 * 1000), "12 MB");
/// assert_eq!(honeyamp_core::task::size(1_260_000_000), "1.3 GB");
/// assert_eq!(honeyamp_core::task::size(900), "1 KB");
/// ```
pub fn size(bytes: u64) -> String {
    let bytes = bytes as f64;
    if bytes >= 1e9 {
        honeyamp_i18n::format(
            "card-gb",
            &[("size", format!("{:.1}", bytes / 1e9).replace('.', tr("card-decimal")).into())],
        )
    } else if bytes >= 1e6 {
        honeyamp_i18n::format("card-mb", &[("size", format!("{:.0}", bytes / 1e6).into())])
    } else {
        honeyamp_i18n::format("card-kb", &[("size", format!("{:.0}", (bytes / 1e3).max(1.0)).into())])
    }
}

/// Works out how long the rest of a task takes from how fast it went so far.
///
/// Until it has run for [`Eta::SETTLE`] with some of the work done, it counts down from a
/// first guess, if there is one. After that, the time left follows the
/// average speed since the start, smoothed so that it does not jump about with each
/// report.
#[derive(Clone, Debug)]
pub struct Eta {
    started: Instant,
    guess: Option<Duration>,
    shown: Option<(Instant, f64)>,
}

impl Eta {
    /// How long a task runs before its own speed is trusted.
    pub const SETTLE: Duration = Duration::from_secs(4);
    /// How much of a new estimate goes into the time shown per second.
    const SMOOTHING: f64 = 0.25;

    /// Starts timing a task now, with a first guess of how long all of it takes.
    pub fn new(started: Instant, guess: Option<Duration>) -> Eta {
        Eta { started, guess, shown: None }
    }

    /// The time left at `now` with `fraction` of the work done, if there is a good guess.
    ///
    /// ```
    /// use std::time::{Duration, Instant};
    /// use honeyamp_core::task::Eta;
    ///
    /// let start = Instant::now();
    /// let mut eta = Eta::new(start, None);
    /// assert_eq!(eta.update(0.0, start + Duration::from_secs(1)), None, "too early to tell");
    /// let left = eta.update(0.25, start + Duration::from_secs(10)).expect("a guess");
    /// assert_eq!(left.as_secs(), 30, "a quarter in ten seconds");
    /// ```
    pub fn update(&mut self, fraction: f32, now: Instant) -> Option<Duration> {
        let elapsed = now.saturating_duration_since(self.started);
        let fraction = f64::from(if fraction.is_finite() { fraction.clamp(0.0, 1.0) } else { 0.0 });
        if fraction >= 1.0 {
            return Some(Duration::ZERO);
        }
        if elapsed < Eta::SETTLE || fraction == 0.0 {
            return self.guess.map(|guess| guess.saturating_sub(elapsed));
        }
        let measured = elapsed.as_secs_f64() * (1.0 - fraction) / fraction;
        let left = match self.shown {
            None => measured,
            Some((then, shown)) => {
                // What was shown counts down by itself; the new estimate pulls it over.
                let since = now.saturating_duration_since(then).as_secs_f64();
                let counted = (shown - since).max(0.0);
                let weight = (Eta::SMOOTHING * since).min(1.0);
                counted + (measured - counted) * weight
            }
        };
        let remaining = Duration::try_from_secs_f64(left.max(0.0)).ok()?;
        self.shown = Some((now, left));
        Some(remaining)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_guess_counts_down_until_the_speed_is_known() {
        let start = Instant::now();
        let mut eta = Eta::new(start, Some(Duration::from_secs(100)));
        assert_eq!(eta.update(0.0, start + Duration::from_secs(1)), Some(Duration::from_secs(99)));
        assert_eq!(eta.update(0.5, start + Duration::from_secs(2)), Some(Duration::from_secs(98)), "too early");
        assert_eq!(eta.update(1.0, start + Duration::from_secs(3)), Some(Duration::ZERO));
    }

    #[test]
    fn invalid_or_negligible_progress_does_not_poison_later_estimates() {
        let start = Instant::now();
        let mut eta = Eta::new(start, None);
        for fraction in [0.0, -0.5, f32::NAN, f32::INFINITY, f32::MIN_POSITIVE] {
            assert_eq!(eta.update(fraction, start + Eta::SETTLE), None);
        }
        assert_eq!(eta.update(0.5, start + Eta::SETTLE), Some(Eta::SETTLE));
    }

    #[test]
    fn the_time_left_moves_smoothly() {
        let start = Instant::now();
        let mut eta = Eta::new(start, None);
        let first = eta.update(0.1, start + Duration::from_secs(10)).expect("a guess");
        assert!((first.as_secs_f64() - 90.0).abs() < 0.01, "{first:?}");
        // Suddenly twice as fast: the time shown comes down gradually, not at once.
        let second = eta.update(0.3, start + Duration::from_secs(11)).expect("a guess");
        let measured = 11.0 * 0.7 / 0.3;
        assert!(second.as_secs_f64() < 89.0 && second.as_secs_f64() > measured, "{second:?}");
    }

    #[test]
    fn percent_stays_below_100_until_finished() {
        let mut progress = TaskProgress::started(TaskKind::Rescan);
        progress.fraction = Some(1.0);
        assert_eq!(progress.percent(), Some(99));
        progress.finished = true;
        assert_eq!(progress.percent(), Some(100));
        progress.fraction = Some(f32::NAN);
        assert_eq!(progress.percent(), None);
    }
}
