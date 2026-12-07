//! Two things the app shows about itself.
//!
//! The crates the app is built from, for the Thanks card: the names of the packages in
//! the workspace's `Cargo.lock` that come from a registry or a repository (not the
//! workspace's own), one per line, in `OUT_DIR/crates.txt`. The card names a few of them
//! and counts the rest.
//!
//! The version, in `HONEYAMP_VERSION` and `HONEYAMP_DEV`. A release build (the
//! environment variable `HONEYAMP_RELEASE_BUILD` set and not empty) has the crate's
//! version and an empty `HONEYAMP_DEV`. Any other build is a development build:
//! `HONEYAMP_DEV` is the short hash of the checked-out commit, or `dev` without a
//! repository (a source archive), and the version says so: `0.1.0-dev+a3b75ad`.
//!
//! For Windows it also compiles `packaging/windows/honeyamp.rc` into the executable:
//! the app icon, which GPUI gives the windows, and the version information that
//! Explorer and Task Manager show. GPUI embeds the manifest of the process itself.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::{env, fs};

fn main() {
    let manifest = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"));
    let workspace = manifest.join("../..");
    crates(&workspace);
    version(&workspace);
    windows_resources(&workspace);
}

fn windows_resources(workspace: &Path) {
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let folder = workspace.join("packaging/windows");
    for file in ["honeyamp.rc", "honeyamp.ico"] {
        println!("cargo:rerun-if-changed={}", folder.join(file).display());
    }
    let part = |name: &str| env::var(name).ok().and_then(|value| value.parse::<u16>().ok()).unwrap_or(0);
    let macros = [
        format!("VERSION_MAJOR={}", part("CARGO_PKG_VERSION_MAJOR")),
        format!("VERSION_MINOR={}", part("CARGO_PKG_VERSION_MINOR")),
        format!("VERSION_PATCH={}", part("CARGO_PKG_VERSION_PATCH")),
    ];
    // Only the binary: the test executables need neither.
    embed_resource::compile_for(folder.join("honeyamp.rc"), ["honeyamp"], &macros)
        .manifest_optional()
        .expect("the Windows resources compile");
}

fn crates(workspace: &Path) {
    let lock = workspace.join("Cargo.lock");
    println!("cargo:rerun-if-changed={}", lock.display());
    // Without the lock file (a build outside the workspace) the card counts nothing.
    let text = fs::read_to_string(&lock).unwrap_or_default();
    let mut names = BTreeSet::new();
    for package in text.split("[[package]]").skip(1) {
        let field = |key: &str| {
            package.lines().find_map(|line| {
                let value = line.strip_prefix(key)?.trim_start().strip_prefix('=')?.trim();
                Some(value.trim_matches('"').to_string())
            })
        };
        if let (Some(name), Some(_)) = (field("name"), field("source")) {
            names.insert(name);
        }
    }
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("cargo sets OUT_DIR")).join("crates.txt");
    let list: Vec<String> = names.into_iter().collect();
    fs::write(out, list.join("\n")).expect("OUT_DIR is writable");
}

fn version(workspace: &Path) {
    println!("cargo:rerun-if-env-changed=HONEYAMP_RELEASE_BUILD");
    let crate_version = env::var("CARGO_PKG_VERSION").expect("cargo sets CARGO_PKG_VERSION");
    let release = env::var_os("HONEYAMP_RELEASE_BUILD").is_some_and(|value| !value.is_empty());
    let (version, dev) = if release {
        (crate_version, String::new())
    } else {
        match commit(workspace) {
            Some(commit) => (format!("{crate_version}-dev+{commit}"), commit),
            None => (format!("{crate_version}-dev"), "dev".to_string()),
        }
    };
    println!("cargo:rustc-env=HONEYAMP_VERSION={version}");
    println!("cargo:rustc-env=HONEYAMP_DEV={dev}");
}

/// The short hash of the commit checked out in the workspace, with the files that tell
/// when another one is checked out watched; `None` when the workspace is not a git
/// repository of its own or git is missing.
///
/// Uncommitted changes are not marked: the build script cannot tell when they come and
/// go without running for every change of every file.
fn commit(workspace: &Path) -> Option<String> {
    let git = |args: &[&str]| -> Option<String> {
        let output = Command::new("git").arg("-C").arg(workspace).args(args).output().ok()?;
        let text = String::from_utf8(output.stdout).ok()?;
        (output.status.success() && !text.trim().is_empty()).then(|| text.trim().to_string())
    };
    // A source archive unpacked inside some other repository is not that repository.
    let top = PathBuf::from(git(&["rev-parse", "--show-toplevel"])?);
    if top.canonicalize().ok()? != workspace.canonicalize().ok()? {
        return None;
    }
    let commit = git(&["rev-parse", "--short", "HEAD"])?;
    // `--git-path` finds the files where they are in a linked worktree too, whose `.git`
    // is a file: HEAD in the worktree's own directory, branches in the shared one.
    // The paths it prints are relative to the workspace, or absolute.
    let path = |name: &str| git(&["rev-parse", "--git-path", name]).map(|path| workspace.join(path));
    let mut watched = Vec::new();
    watched.extend(path("HEAD"));
    if let Some(branch) = git(&["symbolic-ref", "-q", "HEAD"]) {
        // A branch's file is missing while its ref is packed: the next commit on it
        // then adds the file to its directory.
        watched.extend(
            path(&branch).and_then(
                |file| {
                    if file.exists() { Some(file) } else { file.parent().map(Path::to_path_buf) }
                },
            ),
        );
        watched.extend(path("packed-refs"));
    }
    // A missing path would run the script before every build.
    for file in watched.into_iter().filter(|file| file.exists()) {
        println!("cargo:rerun-if-changed={}", file.display());
    }
    Some(commit)
}
