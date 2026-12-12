//! Which build of honeyamp this is: a release, or a development build made from a
//! checkout (the build script decides, see `build.rs`), and whether the interface marks
//! it as one that will still change.

/// The version as `honeyamp --version` prints it: `0.1.0` for a release,
/// `0.1.0-dev+a3b75ad` for a development build.
pub(crate) const VERSION: &str = env!("HONEYAMP_VERSION");

/// The version of the crate, without the mark of a development build.
pub(crate) const CRATE_VERSION: &str = env!("CARGO_PKG_VERSION");

/// The short hash of the commit a development build was made from, or `dev` when it
/// was made without a repository; empty for a release.
const DEV: &str = env!("HONEYAMP_DEV");

/// What the interface says about the build, when it says anything.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mark {
    /// Built from a checkout, not from a release tag: the commit, when it is known.
    Source(Option<&'static str>),
    /// A release from before 1.0: it works, but things will still change.
    EarlyRelease,
}

impl Mark {
    /// The mark of this build; `None` for a release from 1.0 on.
    pub(crate) fn current() -> Option<Self> {
        mark(DEV, env!("CARGO_PKG_VERSION_MAJOR"))
    }

    /// The short label in the title strip.
    pub(crate) fn badge_label(self) -> &'static str {
        match self {
            Mark::Source(_) => "dev",
            Mark::EarlyRelease => "early",
        }
    }

    /// How the mark is named next to the version: `dev build a3b75ad`, `dev build`
    /// or `development release`.
    pub(crate) fn label(self) -> String {
        match self {
            Mark::Source(Some(commit)) => format!("{} {commit}", honeyamp_i18n::tr("app-dev")),
            Mark::Source(None) => honeyamp_i18n::tr("app-dev").to_string(),
            Mark::EarlyRelease => honeyamp_i18n::tr("app-release").to_string(),
        }
    }

    /// The sentence that explains the mark, for a tooltip.
    pub(crate) fn explanation(self) -> String {
        match self {
            Mark::Source(Some(commit)) => honeyamp_i18n::format("app-commit", &[("commit", commit.into())]),
            Mark::Source(None) => honeyamp_i18n::tr("app-development").to_string(),
            Mark::EarlyRelease => honeyamp_i18n::tr("app-preview").to_string(),
        }
    }
}

/// The mark of a build given its `HONEYAMP_DEV` and the major part of its version.
fn mark(dev: &'static str, major: &str) -> Option<Mark> {
    match dev {
        "" if major == "0" => Some(Mark::EarlyRelease),
        "" => None,
        "dev" => Some(Mark::Source(None)),
        commit => Some(Mark::Source(Some(commit))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn releases_before_1_0_and_every_source_build_are_marked() {
        assert_eq!(mark("", "0"), Some(Mark::EarlyRelease));
        assert_eq!(mark("", "1"), None);
        assert_eq!(mark("a3b75ad", "1"), Some(Mark::Source(Some("a3b75ad"))));
        assert_eq!(mark("dev", "0"), Some(Mark::Source(None)));
        assert_eq!(Mark::EarlyRelease.badge_label(), "early");
        assert_eq!(Mark::Source(Some("a3b75ad")).badge_label(), "dev");
        assert_eq!(Mark::Source(Some("a3b75ad")).label(), "dev build a3b75ad");
    }
}
