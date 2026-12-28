//! Signed plugin catalogs. Connecting to a source and approving a specific
//! package are independent decisions. Network work never holds a DB transaction.

use std::sync::{Arc, Weak};
use std::time::{SystemTime, UNIX_EPOCH};

use gpui::{AppContext, Context};
use honeyamp_core::net::plugin_http::{PackageFetchError, domain, fetch, fetch_package};
use honeyamp_i18n::tr;
use honeyamp_plugins::{
    MAX_MESSAGE, Package,
    catalog::{Release, SourceTrust},
    registry::{AccountUpdate, Installed, Source},
};

use super::{MainWindow, Review, plugins::registry};
use crate::main_window::setup;

pub(super) fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

pub(in crate::main_window) enum Job {
    Connect(String, [u8; 32]),
    Refresh(String, String),
    Remove(String),
    Download(Selection),
}

impl Job {
    pub(super) fn official() -> Self {
        use honeyamp_plugins::registry::{OFFICIAL_KEY, OFFICIAL_URL};
        Self::Connect(OFFICIAL_URL.into(), OFFICIAL_KEY)
    }
}

pub(super) fn connect(url: &str, key: &str) -> Option<Job> {
    let host = domain(url).ok()?;
    if !url.starts_with(&format!("https://{host}/"))
        || !url.ends_with(".json")
        || url.contains('?')
        || url.len() > 2048
        || key.len() != 64
        || !key.is_ascii()
    {
        return None;
    }
    let mut bytes = [0; 32];
    for (n, b) in bytes.iter_mut().enumerate() {
        *b = u8::from_str_radix(&key[n * 2..n * 2 + 2], 16).ok()?
    }
    SourceTrust::new("source".into(), bytes).ok()?;
    Some(Job::Connect(url.to_owned(), bytes))
}

fn bundled(id: &str) -> Option<&'static honeyamp_plugins::Manifest> {
    [false, true].into_iter().map(honeyamp_core::net::bundled_provider).find(|m| m.id == id)
}

pub(super) fn release_name(id: &str, name: Option<&str>, installed: &[Installed]) -> (String, bool) {
    let installed = installed.iter().find(|p| p.manifest.id == id);
    if let Some(name) = name {
        return (name.to_owned(), installed.is_some() || bundled(id).is_some());
    }
    if let Some(plugin) = installed {
        return (plugin.manifest.translated_name(honeyamp_i18n::locale()).to_owned(), true);
    }
    if let Some(manifest) = bundled(id) {
        return (manifest.translated_name(honeyamp_i18n::locale()).to_owned(), true);
    }
    // Keep the full ID in the subtitle.
    let slug = id.rsplit('.').next().unwrap_or(id);
    let words = slug.split(['-', '_']).filter_map(|word| {
        let mut chars = word.chars();
        Some(format!("{}{}", chars.next()?.to_ascii_uppercase(), chars.as_str()))
    });
    let name = words.collect::<Vec<_>>().join(" ");
    (if name.is_empty() { id.to_owned() } else { name }, false)
}

pub(super) fn available(source: &Source, installed: &[Installed]) -> Vec<usize> {
    let mut latest = std::collections::BTreeMap::new();
    for (index, r) in source.releases.iter().enumerate() {
        if bundled(&r.id).is_some_and(|m| m.version.cmp_precedence(&r.version).is_ge()) {
            continue;
        }
        if installed.iter().any(|p| {
            p.manifest.id == r.id && (p.source != source.id || p.manifest.version.cmp_precedence(&r.version).is_ge())
        }) {
            continue;
        }
        let entry = latest.entry(&r.id).or_insert(index);
        if r.version.cmp_precedence(&source.releases[*entry].version).is_gt() {
            *entry = index
        }
    }
    latest.into_values().collect()
}

#[derive(Clone, PartialEq, Eq)]
pub(in crate::main_window) struct Selection {
    id: String,
    revision: u64,
    release: Release,
}

impl Selection {
    fn matches(&self, source: &Source, release: &Release) -> bool {
        self.id == source.id && self.revision == source.revision && &self.release == release
    }
}

// One package per open Settings window. Only the bytes and parsed manifest
// survive Cancel. Approval, the countdown and account choices start afresh.
pub(super) struct Prepared {
    selection: Selection,
    online: setup::Online,
    package: Arc<Package>,
}

impl Prepared {
    pub(super) fn available(&self, source: &Source, release: &Release) -> bool {
        self.online.allowed() && self.selection.matches(source, release)
    }

    fn review(&self, installed: &[Installed], update: Option<AccountUpdate>) -> Review {
        let mut review = Review::install(self.package.clone(), installed);
        review.source.clone_from(&self.selection.id);
        review.release = Some(self.selection.release.clone());
        review.keep_account = update.as_ref().is_some_and(|grant| grant.keep_by_default());
        review.account_update = update;
        review
    }
}

pub(super) struct Pending {
    selection: Arc<Selection>,
    generation: u64,
}

impl Pending {
    pub(super) fn matches(&self, source: &Source, release: &Release) -> bool {
        self.selection.matches(source, release)
    }
}

impl super::Settings {
    pub(super) fn download(&mut self, n: usize, j: usize) -> Option<super::Action> {
        let source = self.rows.sources.get(n)?;
        let release = source.releases.get(j)?;
        if source.expires <= now() {
            self.error = Some(tr("plugins-source-expired").into());
            return None;
        }
        if self.working.is_some() {
            if let Some(pending) = self.downloading.as_mut().filter(|p| p.matches(source, release)) {
                // A second click or Enter on this package still wants the same review.
                pending.generation = self.picker_generation;
            } else {
                self.error = Some(tr("plugins-busy").into());
            }
            return None;
        }
        let selection = Selection { id: source.id.clone(), revision: source.revision, release: release.clone() };
        Some(super::Action::Catalog(Box::new(Job::Download(selection))))
    }
}

struct Download {
    prepared: Prepared,
    update: Option<AccountUpdate>,
}

fn prepare(
    selection: Selection,
    online: &setup::Online,
    cached: Option<Arc<Package>>,
    window: Weak<Selection>,
) -> Result<Download, String> {
    let allowed = || online.allowed() && window.strong_count() > 0;
    let check = || allowed().then_some(()).ok_or_else(|| tr("plugins-source-offline").to_owned());
    check()?;
    let release = &selection.release;
    let package = if let Some(package) = cached {
        package
    } else {
        let bytes = fetch_package(release, allowed).map_err(|error| {
            tr(match error {
                PackageFetchError::Denied => "plugins-source-offline",
                PackageFetchError::Retrieval => "plugins-source-download-failed",
                PackageFetchError::Size => "plugins-source-size",
            })
            .to_owned()
        })?;
        let invalid = || tr("plugins-source-failed").to_owned();
        let package = Package::parse(bytes).map_err(|_| invalid())?;
        if package.digest() != release.sha256
            || package.bytes().len() as u64 != release.size
            || package.manifest().id != release.id
            || package.manifest().version != release.version
        {
            return Err(invalid());
        }
        package.check_platform()?;
        Arc::new(package)
    };
    check()?;
    // Check the current signed catalog, expiry and grants even on a cache hit.
    let update = registry()?
        .review_catalog_update(&package, &selection.id, release, now())
        .map_err(|_| tr("plugins-source-failed").to_owned())?;
    check()?;
    Ok(Download { prepared: Prepared { selection, package, online: online.clone() }, update })
}

fn run(job: Job, online: &setup::Online) -> Result<(), String> {
    let failed = |_| tr("plugins-source-error").to_owned();
    if let Job::Remove(id) = job {
        registry()?.remove_source(&id).map_err(|e| e.to_string())?;
        return Ok(());
    }
    let allowed = || online.allowed();
    if !allowed() {
        return Err(tr("plugins-source-offline").to_owned());
    }
    let url = match &job {
        Job::Connect(url, _) | Job::Refresh(_, url) => url,
        _ => unreachable!(),
    };
    let host = domain(url).map_err(failed)?;
    let data = fetch(url, &host, MAX_MESSAGE, allowed).map_err(failed)?;
    let sig = fetch(&format!("{url}.sig"), &host, 64, allowed).map_err(failed)?;
    if !allowed() {
        return Err(tr("plugins-source-offline").to_owned());
    }
    let mut db = registry()?;
    match job {
        Job::Connect(url, key) => db.connect_source(&url, key, &data, &sig, now()),
        Job::Refresh(id, _) => db.refresh_source(&id, &data, &sig, now()),
        _ => unreachable!(),
    }
    .map_err(|_| tr("plugins-source-error").to_owned())?;
    Ok(())
}

fn cache_names(url: &str, online: setup::Online) -> Option<()> {
    let host = domain(url).ok()?;
    let allowed = || online.allowed();
    let names = fetch(&format!("{url}.names"), &host, MAX_MESSAGE, allowed).ok()?;
    let signature = fetch(&format!("{url}.names.sig"), &host, 64, allowed).ok()?;
    if !allowed() {
        return None;
    }
    registry().ok()?.cache_names(url, &names, &signature).ok()
}

impl MainWindow {
    /// Setup saves consent and starts a registry read. They can finish in either order.
    pub(in crate::main_window) fn resume_setup_catalog(&mut self, cx: &mut Context<Self>) {
        let Some(view) = self.settings.as_mut().filter(|v| v.connect_after_setup) else { return };
        if view.closing.is_some()
            || view.error.is_some()
            || view.section != "plugins"
            || view.rows.plugin_tab != super::PluginTab::Catalog
            || !view.original.network.enabled
        {
            view.connect_after_setup = false;
            return;
        }
        if view.working.is_some() || !setup::plugin_network(cx).allowed() {
            return;
        }
        view.connect_after_setup = false;
        // A repeat visit can open a previously verified catalog immediately.
        if !view.rows.sources.iter().any(|source| source.id == honeyamp_plugins::registry::OFFICIAL_ID) {
            self.catalog_job(Job::official(), cx);
        }
    }

    pub(in crate::main_window) fn catalog_job(&mut self, job: Job, cx: &mut Context<Self>) {
        let Some(view) = self.settings.as_mut() else { return };
        if view.working.is_some() {
            return;
        }
        view.connect_after_setup = false;
        view.plugin_job_started(None, None, cx);
        let handle = view.handle.clone();
        let generation = view.picker_generation;
        let online = setup::plugin_network(cx);
        let names_url = match &job {
            Job::Connect(url, _) | Job::Refresh(_, url) => Some(url.clone()),
            _ => None,
        };
        let work = if let Job::Download(selection) = job {
            if view.prepared.as_ref().is_some_and(|p| p.selection != selection || !p.online.allowed()) {
                view.prepared = None;
            }
            let cached = view.prepared.as_ref().map(|p| p.package.clone());
            let pending = Pending { selection: Arc::new(selection.clone()), generation };
            let window = Arc::downgrade(&pending.selection);
            view.downloading = Some(pending);
            cx.background_spawn(async move { (prepare(selection, &online, cached, window).map(Some), online) })
        } else {
            view.prepared = None;
            cx.background_spawn(async move { (run(job, &online).map(|()| None), online) })
        };
        cx.spawn(async move |this, cx| {
            let (result, online) = work.await;
            let changed = matches!(result, Ok(None));
            let update = this.update(cx, |this, cx| {
                let view = this.settings.as_mut().filter(|v| v.handle == handle);
                if matches!(result, Ok(None)) {
                    // Catalog writes can revoke grants after Settings has closed or reopened.
                    if let Some(view) = view {
                        view.plugin_job_finished();
                    }
                    this.reload_plugins(None, cx);
                    return;
                }
                let Some(view) = view.filter(|v| v.closing.is_none()) else { return };
                view.plugin_job_finished();
                let pending = view.downloading.take();
                let wanted = pending.as_ref().map_or(generation, |p| p.generation) == view.picker_generation
                    && view.dialog.is_none()
                    && view.menu.is_none();
                match result {
                    Ok(Some(Download { prepared, update })) if online.allowed() => {
                        if wanted {
                            let review = prepared.review(&view.rows.installed, update);
                            Self::present_package(view, review, cx);
                        }
                        view.prepared = Some(prepared);
                    }
                    Ok(Some(_)) | Err(_) if pending.is_some() && !online.allowed() => {
                        view.prepared = None;
                        if wanted {
                            view.error = Some(tr("plugins-source-offline").into());
                        }
                    }
                    Err(error) => {
                        view.prepared = None;
                        if wanted || pending.is_none() {
                            view.error = Some(error);
                        }
                    }
                    _ => {}
                }
                cx.notify()
            });
            if changed && update.is_err() {
                cx.update(crate::api::load_directory);
            }
            // Apply grants and revocations without waiting for optional names.
            if changed
                && let Some(url) = names_url
                && cx.background_spawn(async move { cache_names(&url, online) }).await.is_some()
            {
                this.update(cx, |this, cx| {
                    if this.settings.is_some() {
                        this.reload_plugins(None, cx);
                    }
                })
                .ok();
            }
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_same_release_in_the_same_catalog_revision_matches() {
        let mut source = Source {
            id: "example.music".into(),
            url: "https://example.org/plugins.json".into(),
            revision: 3,
            expires: u64::MAX,
            public_key: [0; 32],
            names: Default::default(),
            releases: vec![],
        };
        let mut release = Release {
            id: "example.cloud".into(),
            version: "1.0.0".parse().unwrap(),
            url: "https://example.org/cloud.hamp".into(),
            size: 33,
            sha256: [1; 32],
        };
        let selection = Selection { id: source.id.clone(), revision: source.revision, release: release.clone() };
        assert!(selection.matches(&source, &release));
        source.revision += 1;
        assert!(!selection.matches(&source, &release));
        source.revision -= 1;
        source.id.push('2');
        assert!(!selection.matches(&source, &release));
        source.id.pop();
        release.sha256[0] = 2;
        assert!(!selection.matches(&source, &release));
        release.sha256[0] = 1;
        release.url.push('2');
        assert!(!selection.matches(&source, &release));
    }

    #[test]
    fn catalog_preserves_spelling_before_installation() {
        let id = "example.audio_tools";
        let name = "AudioTools (preview)";
        assert_eq!(release_name(id, Some(name), &[]), (name.to_owned(), false));
        assert_eq!(release_name(id, None, &[]), ("Audio Tools".into(), false));
        let bundled = honeyamp_core::net::bundled_provider(true);
        assert_eq!(release_name(&bundled.id, Some(name), &[]), (name.to_owned(), true));
    }

    #[test]
    fn connecting_requires_a_separately_supplied_public_key() {
        let key = "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a";
        let url = "https://example.org/plugins.json";
        assert!(connect(url, key).is_some());
        assert!(connect(url, &"00".repeat(32)).is_none());
        assert!(connect(url, &"ы".repeat(32)).is_none());
        assert!(connect("http://example.org/list.json", key).is_none());
        assert!(connect("https://example.org/list.json?token=.json", key).is_none());
    }
}
