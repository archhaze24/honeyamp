//! Public metadata for the latest stable honeyamp release on GitHub.

use std::time::Duration;

const LATEST: &str = "https://github.com/archhaze24/honeyamp/releases/latest";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Release {
    numbers: [u64; 3],
}

impl Release {
    /// Accept only canonical stable tags such as `v0.6.0`.
    pub fn from_tag(tag: &str) -> Option<Self> {
        Some(Self { numbers: parse_version(tag.strip_prefix('v')?)? })
    }

    pub fn version(&self) -> String {
        let [major, minor, patch] = self.numbers;
        format!("{major}.{minor}.{patch}")
    }

    /// The release page never comes from a link in the response.
    pub fn url(&self) -> String {
        format!("https://github.com/archhaze24/honeyamp/releases/tag/v{}", self.version())
    }

    /// Compare against the plain Cargo package version.
    pub fn newer_than(&self, current: &str) -> bool {
        parse_version(current).is_some_and(|current| self.numbers > current)
    }
}

fn parse_version(version: &str) -> Option<[u64; 3]> {
    // At most 20 decimal digits per u64 and two dots.
    if version.len() > 3 * 20 + 2 {
        return None;
    }
    let mut parts = version.split('.');
    let mut numbers = [0; 3];
    for number in &mut numbers {
        let part = parts.next()?;
        if (part.len() > 1 && part.starts_with('0')) || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        *number = part.parse().ok()?;
    }
    parts.next().is_none().then_some(numbers)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
pub enum Error {
    #[error("release check disabled")]
    Offline { retry_after: Option<Duration> },
    #[error("no valid stable release response")]
    Unavailable { retry_after: Option<Duration> },
}

/// GitHub resolves the public latest release link to a tag. Ask for headers only,
/// so no release notes, asset list, API token or redirect target is needed.
fn latest(allowed: &dyn Fn() -> bool) -> Result<(Release, Option<Duration>), Error> {
    let agent = super::https_agent();
    if !allowed() {
        return Err(Error::Offline { retry_after: None });
    }
    let response = agent.head(LATEST).call().map_err(|_| Error::Unavailable { retry_after: None })?;
    let header = |name| response.headers().get(name).and_then(|value| value.to_str().ok());
    let retry_after = header("retry-after").and_then(|s| super::retry_delay(s, super::unix_now()));
    if !allowed() {
        return Err(Error::Offline { retry_after });
    }
    let release = redirected_release(response.status().as_u16(), header("location").unwrap_or_default())
        .ok_or(Error::Unavailable { retry_after })?;
    Ok((release, retry_after))
}

fn redirected_release(status: u16, location: &str) -> Option<Release> {
    if !matches!(status, 301 | 302 | 303 | 307 | 308) {
        return None;
    }
    let path = location.strip_prefix("https://github.com").unwrap_or(location);
    Release::from_tag(path.strip_prefix("/archhaze24/honeyamp/releases/tag/")?)
}

/// Per-profile history. It contains only request times and a validated tag.
/// Automatic checks count failed attempts too, including a quit during a request.
#[derive(Clone, Debug, Default, serde::Deserialize, serde::Serialize)]
pub struct History {
    attempted: Option<u64>,
    retry_at: u64,
    tag: Option<String>,
}

const DAY: u64 = 24 * 60 * 60;

impl History {
    pub fn load(path: &std::path::Path) -> Self {
        use std::io::Read;
        let mut history: Self = std::fs::File::open(path)
            .ok()
            .and_then(|file| serde_json::from_reader(file.take(1024)).ok())
            .unwrap_or_default();
        history.correct_clock(super::unix_now());
        history
    }

    fn correct_clock(&mut self, now: u64) {
        // A clock correction must neither trigger a burst nor block all future checks.
        if let Some(attempted) = self.attempted
            && attempted > now
        {
            self.retry_at = now.saturating_add(self.retry_at.saturating_sub(attempted));
            self.attempted = Some(now);
        }
    }

    fn save(&self, path: &std::path::Path) {
        // A read-only cache still leaves the in-memory cooldown in effect.
        if let Ok(bytes) = serde_json::to_vec(self) {
            let _ = super::write_atomically(path, &bytes);
        }
    }

    pub fn release(&self) -> Option<Release> {
        Release::from_tag(self.tag.as_deref()?)
    }

    fn delay_at(&self, now: u64, manual: bool) -> Duration {
        let next = match self.attempted {
            Some(last) if !manual => self.retry_at.max(last.min(now).saturating_add(DAY)),
            _ => self.retry_at,
        };
        Duration::from_secs(next.saturating_sub(now))
    }

    pub fn delay(&self, manual: bool) -> Duration {
        self.delay_at(super::unix_now(), manual)
    }

    /// Check once on a worker thread. A pending cooldown leaves the cached result intact.
    ///
    /// # Errors
    /// Returns the request error if a check was due and failed.
    pub fn check(
        &mut self,
        path: &std::path::Path,
        manual: bool,
        allowed: &dyn Fn() -> bool,
    ) -> Result<Option<Release>, Error> {
        self.check_using(path, manual, allowed, latest)
    }

    fn check_using(
        &mut self,
        path: &std::path::Path,
        manual: bool,
        allowed: &dyn Fn() -> bool,
        fetch: impl FnOnce(&dyn Fn() -> bool) -> Result<(Release, Option<Duration>), Error>,
    ) -> Result<Option<Release>, Error> {
        let now = super::unix_now();
        self.correct_clock(now);
        if !self.delay_at(now, manual).is_zero() {
            return Ok(None);
        }
        if !allowed() {
            return Err(Error::Offline { retry_after: None });
        }
        self.attempted = Some(now);
        self.save(path);
        let reply = fetch(allowed);
        let retry_after = match reply {
            Ok((_, delay)) => delay,
            Err(Error::Offline { retry_after } | Error::Unavailable { retry_after }) => retry_after,
        };
        self.retry_at = super::unix_now().saturating_add(retry_after.unwrap_or_default().as_secs());
        let reply = if !allowed() { Err(Error::Offline { retry_after }) } else { reply };
        if let Ok((release, _)) = reply {
            self.tag = Some(format!("v{}", release.version()));
        }
        self.save(path);
        reply.map(|(release, _)| Some(release))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    const LINK: &str = "https://github.com/archhaze24/honeyamp/releases/tag/v0.6.0";

    #[test]
    fn only_a_redirect_to_this_projects_stable_release_counts() {
        let release = redirected_release(302, LINK).unwrap();
        assert_eq!(release.url(), LINK);
        assert!(redirected_release(307, "/archhaze24/honeyamp/releases/tag/v0.6.0").is_some());
        for status in [200, 304, 403, 429, 500] {
            assert!(redirected_release(status, LINK).is_none());
        }
        for link in [
            "https://github.com.example.com/archhaze24/honeyamp/releases/tag/v0.6.0",
            "https://github.com/other/honeyamp/releases/tag/v0.6.0",
            "http://github.com/archhaze24/honeyamp/releases/tag/v0.6.0",
            "//github.com/archhaze24/honeyamp/releases/tag/v0.6.0",
            "/archhaze24/honeyamp/releases/tag/v0.6.0?next=anything",
            "/archhaze24/honeyamp/releases/tag/v0.6.0-beta.1",
            "/archhaze24/honeyamp/releases/latest",
            "/login",
            "",
        ] {
            assert!(redirected_release(302, link).is_none(), "{link}");
        }
    }

    fn unused(_: &dyn Fn() -> bool) -> Result<(Release, Option<Duration>), Error> {
        panic!("unexpected request")
    }

    #[test]
    fn one_automatic_attempt_per_day_even_across_restarts_and_transient_failures() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("updates.json");
        let mut history = History::load(&path);
        let release = Release::from_tag("v0.6.0").unwrap();
        let fetched = history.check_using(&path, false, &|| true, |_| Ok((release, None))).unwrap();
        assert_eq!(fetched, Some(release));
        let mut restored = History::load(&path);
        assert_eq!(restored.release(), Some(release));
        assert_eq!(restored.check_using(&path, false, &|| true, unused), Ok(None));
        let last = restored.attempted.unwrap();
        assert_eq!(restored.delay_at(last + DAY - 1, false), Duration::from_secs(1));
        assert!(restored.delay_at(last + DAY, false).is_zero());
        let failure = Error::Unavailable { retry_after: None };
        assert_eq!(restored.check_using(&path, true, &|| true, |_| Err(failure)), Err(failure));
        let mut after_error = History::load(&path);
        assert_eq!(after_error.release(), Some(release));
        assert_eq!(after_error.check_using(&path, false, &|| true, unused), Ok(None));
    }

    #[test]
    fn manual_checks_respect_server_backoff_and_clock_changes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("updates.json");
        let mut history = History::default();
        let error = Error::Unavailable { retry_after: Some(Duration::from_secs(123)) };
        assert_eq!(history.check_using(&path, true, &|| true, |_| Err(error)), Err(error));
        let mut restored = History::load(&path);
        assert_eq!(restored.check_using(&path, true, &|| true, unused), Ok(None));
        let next = restored.retry_at;
        assert!(restored.delay_at(next, true).is_zero());
        assert!(!restored.delay_at(next, false).is_zero());
        restored.correct_clock(15);
        assert!(restored.delay_at(15, true) >= Duration::from_secs(123));
        assert_eq!(restored.delay_at(15, false), Duration::from_secs(DAY));
    }

    #[test]
    fn permission_revocation_discards_the_reply_and_preserves_a_server_delay() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("updates.json");
        let mut h = History::default();
        assert!(h.check_using(&path, false, &|| false, unused).is_err());
        assert!(!path.exists());
        let permission = Cell::new(true);
        let delay = Some(Duration::from_secs(123));
        let result = h.check_using(&path, false, &|| permission.get(), |_| {
            permission.set(false);
            Ok((Release::from_tag("v0.6.0").unwrap(), delay))
        });
        assert_eq!(result, Err(Error::Offline { retry_after: delay }));
        let saved = History::load(&path);
        assert_eq!(saved.release(), None);
        assert!(!saved.delay(true).is_zero());
    }

    #[test]
    fn compares_all_three_numbers_in_order() {
        let release = Release::from_tag("v1.10.12").unwrap();
        for older in ["0.99.99", "1.9.99", "1.10.9"] {
            assert!(release.newer_than(older));
        }
        for other in ["1.10.12", "1.10.13", "1.11.0", "2.0.0", "v0.1.0", "0.1.0-dev+abc", "0.01.0", ""] {
            assert!(!release.newer_than(other));
        }
        assert!(Release::from_tag("v18446744073709551615.0.0").unwrap().newer_than("9.0.0"));
    }

    #[test]
    fn rejects_noncanonical_or_unsafe_tags() {
        for tag in [
            "",
            "0.6.0",
            "V0.6.0",
            "v1",
            "v1.2",
            "v1.2.3.4",
            "v1..3",
            "v1.2.",
            "v01.2.3",
            "v1.02.3",
            "v1.2.03",
            "v+1.2.3",
            "v1.-2.3",
            "v1.2.３",
            "v1.2.3-beta",
            "v1.2.3+build",
            "v1.2.3\n",
            "v1.2.18446744073709551616",
            "https://example.org/v1.2.3",
            "v1.2.3/../other",
            "v1.2.3?link",
        ] {
            assert!(Release::from_tag(tag).is_none(), "{tag:?}");
        }
        assert!(Release::from_tag(&format!("v1.2.{}", "9".repeat(1000))).is_none());
    }
}
