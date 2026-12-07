//! Lists the crates the app is built from, for the Thanks card: the names of the
//! packages in the workspace's `Cargo.lock` that come from a registry or a repository
//! (not the workspace's own), one per line, in `OUT_DIR/crates.txt`. The card names a
//! few of them and counts the rest.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::{env, fs};

fn main() {
    let manifest = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"));
    let lock = manifest.join("../../Cargo.lock");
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
