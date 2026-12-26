//! Signed plugin catalogs. Connecting to a source and approving a specific
//! package are independent decisions. Network work never holds a DB transaction.

use std::time::{SystemTime, UNIX_EPOCH};

use gpui::{AppContext, Context};
use honeyamp_core::net::plugin_http::{domain, fetch};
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
    Download(String, Release),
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

struct Download {
    id: String,
    release: Release,
    package: Package,
    update: Option<AccountUpdate>,
}

fn run(job: Job, online: setup::Online) -> Result<Option<Download>, String> {
    let failed = |_| tr("plugins-source-error").to_owned();
    if let Job::Remove(id) = job {
        registry()?.remove_source(&id).map_err(|e| e.to_string())?;
        return Ok(None);
    }
    let allowed = || online.allowed();
    if !allowed() {
        return Err(tr("plugins-source-offline").to_owned());
    }
    if let Job::Download(id, release) = job {
        let error = || tr("plugins-source-failed").to_owned();
        let host = domain(&release.url).map_err(|_| error())?;
        let data = fetch(&release.url, &host, release.size as usize, allowed).map_err(|_| error())?;
        let package = Package::parse(data).map_err(|_| error())?;
        if package.digest() != release.sha256
            || package.bytes().len() as u64 != release.size
            || package.manifest().id != release.id
            || package.manifest().version != release.version
            || !allowed()
        {
            return Err(error());
        }
        package.check_platform()?;
        let update = registry()?.review_catalog_update(&package, &id, &release, now()).map_err(|e| e.to_string())?;
        return Ok(Some(Download { id, release, package, update }));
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
    Ok(None)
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
        if view.working || !setup::plugin_network(cx).allowed() {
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
        if view.working {
            return;
        }
        view.connect_after_setup = false;
        view.working = true;
        let handle = view.handle.clone();
        let generation = view.picker_generation;
        let online = setup::plugin_network(cx);
        let names_url = match &job {
            Job::Connect(url, _) | Job::Refresh(_, url) => Some(url.clone()),
            _ => None,
        };
        let work = cx.background_spawn(async move { (run(job, online.clone()), online) });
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
                match result {
                    Ok(Some(Download { id, release, package, update }))
                        if view.picker_generation == generation && view.dialog.is_none() && view.menu.is_none() =>
                    {
                        let mut review = Review::install(package, &view.rows.installed);
                        review.source = id;
                        review.release = Some(release);
                        review.keep_account = update.as_ref().is_some_and(|grant| grant.keep_by_default());
                        review.account_update = update;
                        Self::present_package(view, review, cx);
                    }
                    Ok(_) => {}
                    Err(e) => view.error = Some(e),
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
