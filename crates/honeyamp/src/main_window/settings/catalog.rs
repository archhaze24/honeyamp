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

pub(super) fn release_name(id: &str, installed: &[Installed]) -> (String, bool) {
    let installed = installed.iter().find(|p| p.manifest.id == id);
    // Catalog v1 has no display name. An installed copy can predate the label.
    let label = match id {
        "honeyamp.korg" => Some("korg (experimental)"),
        "honeyamp.lastfm" => Some("Last.fm (experimental)"),
        "honeyamp.spotify" => Some("Spotify (experimental)"),
        _ => None,
    };
    if let Some(label) = label {
        return (label.to_owned(), installed.is_some());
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

impl MainWindow {
    pub(in crate::main_window) fn catalog_job(&mut self, job: Job, cx: &mut Context<Self>) {
        let Some(view) = self.settings.as_mut() else { return };
        if view.working {
            return;
        }
        view.working = true;
        let handle = view.handle.clone();
        let generation = view.picker_generation;
        let online = setup::plugin_network(cx);
        let work = cx.background_spawn(async move { run(job, online) });
        cx.spawn(async move |this, cx| {
            let result = work.await;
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
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_preserves_spelling_before_installation() {
        for (id, name) in [
            ("honeyamp.korg", "korg (experimental)"),
            ("honeyamp.lastfm", "Last.fm (experimental)"),
            ("honeyamp.spotify", "Spotify (experimental)"),
            ("honeyamp.gamepad", "Gamepad"),
            ("other.korg", "Korg"),
        ] {
            assert_eq!(release_name(id, &[]), (name.to_owned(), false));
        }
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
