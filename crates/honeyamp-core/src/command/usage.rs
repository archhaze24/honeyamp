//! How often and how lately each command was run from a command palette, for ranking
//! its suggestions: the palettes put what is used often and lately first.
//!
//! Each command line run (`next`, `volume 30`, `view Artists`) keeps a score that grows
//! by one with every run and halves every [`HALF_LIFE`] without one, so that a command
//! used every day ranks above one used a lot once, long ago. The player keeps the scores
//! in the user data ([`COMMAND_USAGE_SETTING`]) as text ([`CommandUsage::to_setting`]).

use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The key of the scores among the settings of the user data.
pub const COMMAND_USAGE_SETTING: &str = "command_usage";

/// How long a score takes to halve without a run.
pub const HALF_LIFE: Duration = Duration::from_secs(10 * 24 * 60 * 60);

/// The most command lines kept; the lowest scores go first.
const KEPT: usize = 100;

/// The first line of the stored text: the format, for a later version to recognise.
const HEADER: &str = "command-usage 1";

/// One command line run before.
#[derive(Clone, Debug, PartialEq)]
struct Entry {
    line: String,
    /// The score at `last`.
    score: f64,
    /// When it was last run, in milliseconds since the Unix epoch.
    last: u64,
}

/// The scores of the command lines run from the palettes. See the
/// [module documentation](self).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CommandUsage {
    entries: Vec<Entry>,
}

fn millis(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH).map_or(0, |since| since.as_millis() as u64)
}

/// `score`, last changed at `last`, as it is at `now`.
fn decayed(score: f64, last: u64, now: u64) -> f64 {
    let age = now.saturating_sub(last) as f64 / HALF_LIFE.as_millis() as f64;
    score * 0.5f64.powf(age)
}

impl CommandUsage {
    /// Keeps the stronger decayed score of each command line without adding shared history.
    pub(crate) fn merge_max(&mut self, other: Self, now: SystemTime) -> usize {
        let now = millis(now);
        let before = self.entries.clone();
        for incoming in other.entries {
            let score = |entry: &Entry| decayed(entry.score, entry.last, now);
            match self.entries.iter_mut().find(|entry| entry.line == incoming.line) {
                Some(local) if score(local) >= score(&incoming) => continue,
                Some(local) => *local = incoming,
                None => self.entries.push(incoming),
            }
        }
        if self.entries.len() > KEPT {
            self.entries.sort_by(|a, b| decayed(b.score, b.last, now).total_cmp(&decayed(a.score, a.last, now)));
            self.entries.truncate(KEPT);
        }
        self.entries.iter().filter(|entry| !before.contains(entry)).count()
    }

    /// Notes a run of `line` at `now`.
    pub fn record(&mut self, line: &str, now: SystemTime) {
        let now = millis(now);
        match self.entries.iter_mut().find(|entry| entry.line == line) {
            Some(entry) => {
                entry.score = decayed(entry.score, entry.last, now) + 1.0;
                entry.last = now;
            }
            None => self.entries.push(Entry { line: line.to_string(), score: 1.0, last: now }),
        }
        if self.entries.len() > KEPT {
            self.entries.sort_by(|a, b| decayed(b.score, b.last, now).total_cmp(&decayed(a.score, a.last, now)));
            self.entries.truncate(KEPT);
        }
    }

    /// The score of exactly `line` at `now`; 0 for a line never run.
    pub fn line_score(&self, line: &str, now: SystemTime) -> f64 {
        let now = millis(now);
        self.entries.iter().filter(|entry| entry.line == line).map(|entry| decayed(entry.score, entry.last, now)).sum()
    }

    /// The score of the command `name` with any arguments (`volume 30` and `volume +5`
    /// count for `volume`) at `now`.
    pub fn name_score(&self, name: &str, now: SystemTime) -> f64 {
        let now = millis(now);
        self.entries
            .iter()
            .filter(|entry| entry.line.split_whitespace().next() == Some(name))
            .map(|entry| decayed(entry.score, entry.last, now))
            .sum()
    }

    /// The command lines run before, the highest score at `now` first, at most `count`.
    pub fn top(&self, count: usize, now: SystemTime) -> Vec<&str> {
        let now = millis(now);
        let mut ranked: Vec<(f64, &str)> =
            self.entries.iter().map(|entry| (decayed(entry.score, entry.last, now), entry.line.as_str())).collect();
        ranked.sort_by(|a, b| b.0.total_cmp(&a.0));
        ranked.into_iter().take(count).map(|(_, line)| line).collect()
    }

    /// Whether nothing was run yet.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// The scores as text for the user data: a header line, then a line per command
    /// line run, `score<TAB>last run<TAB>command line`.
    pub fn to_setting(&self) -> String {
        let mut text = String::from(HEADER);
        for entry in &self.entries {
            text.push('\n');
            text.push_str(&format!("{:.4}\t{}\t{}", entry.score, entry.last, entry.line));
        }
        text
    }

    /// The scores from [`CommandUsage::to_setting`]. Lines that cannot be read are
    /// left out; text of another format gives no scores.
    pub fn from_setting(text: &str) -> CommandUsage {
        let mut lines = text.lines();
        if lines.next() != Some(HEADER) {
            return CommandUsage::default();
        }
        let entries = lines
            .filter_map(|line| {
                let mut parts = line.splitn(3, '\t');
                let score = parts.next()?.parse::<f64>().ok().filter(|score| score.is_finite() && *score > 0.0)?;
                let last = parts.next()?.parse::<u64>().ok()?;
                let line = parts.next()?.trim();
                if line.is_empty() {
                    return None;
                }
                let line = super::parse(line).map_or_else(|_| line.to_string(), |command| command.to_string());
                Some(Entry { line, score, last })
            })
            .take(KEPT);
        let mut usage = CommandUsage::default();
        for entry in entries {
            if let Some(prior) = usage.entries.iter_mut().find(|prior| prior.line == entry.line) {
                let last = prior.last.max(entry.last);
                prior.score =
                    (decayed(prior.score, prior.last, last) + decayed(entry.score, entry.last, last)).min(f64::MAX);
                prior.last = last;
            } else {
                usage.entries.push(entry);
            }
        }
        usage
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(days: f64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(1_700_000_000) + Duration::from_secs_f64(days * 86_400.0)
    }

    #[test]
    fn saved_aliases_keep_their_usage_under_the_current_command_name() {
        let now = at(0.0);
        let stored =
            format!("{HEADER}\n2\t{}\tcache-build lyrics\n1\t{}\tbuild-caches lyrics", millis(now), millis(now));
        let usage = CommandUsage::from_setting(&stored);
        assert_eq!(usage.top(3, now), ["build-caches lyrics"]);
        assert!((usage.line_score("build-caches lyrics", now) - 3.0).abs() < f64::EPSILON);
    }

    #[test]
    fn runs_add_up_and_fade_with_time() {
        let mut usage = CommandUsage::default();
        usage.record("next", at(0.0));
        usage.record("next", at(0.0));
        usage.record("volume 30", at(0.0));
        usage.record("volume +5", at(0.0));
        assert!((usage.line_score("next", at(0.0)) - 2.0).abs() < 1e-9);
        assert!((usage.name_score("volume", at(0.0)) - 2.0).abs() < 1e-9, "every volume counts");
        assert_eq!(usage.line_score("stop", at(0.0)), 0.0);
        // Ten days later half of it is left.
        assert!((usage.line_score("next", at(10.0)) - 1.0).abs() < 1e-9);
        // Used lately beats used a lot long ago.
        let mut usage = CommandUsage::default();
        for _ in 0..4 {
            usage.record("shuffle", at(0.0));
        }
        usage.record("mute", at(29.0));
        usage.record("mute", at(30.0));
        assert_eq!(usage.top(2, at(30.0)), ["mute", "shuffle"]);
    }

    #[test]
    fn the_scores_survive_the_user_data() {
        let mut usage = CommandUsage::default();
        usage.record("view Recently added", at(1.0));
        usage.record("next", at(2.0));
        usage.record("next", at(2.5));
        let stored = usage.to_setting();
        let read = CommandUsage::from_setting(&stored);
        assert_eq!(read.top(5, at(3.0)), usage.top(5, at(3.0)));
        assert!((read.line_score("next", at(3.0)) - usage.line_score("next", at(3.0))).abs() < 1e-3);
        // Something else entirely gives no scores, and broken lines are skipped.
        assert!(CommandUsage::from_setting("{\"next\": 3}").is_empty());
        let broken = format!("{HEADER}\nnonsense\n1.0\t5\tstop\n-1\t5\tmute");
        assert_eq!(CommandUsage::from_setting(&broken).top(5, at(0.0)), ["stop"]);
    }

    #[test]
    fn only_the_highest_scores_are_kept() {
        let mut usage = CommandUsage::default();
        usage.record("next", at(0.0));
        usage.record("next", at(0.0));
        for index in 0..KEPT {
            usage.record(&format!("volume {index}"), at(0.0));
        }
        assert_eq!(usage.entries.len(), KEPT);
        assert_eq!(usage.top(1, at(0.0)), ["next"]);
    }
}
