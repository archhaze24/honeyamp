use std::{env, fs, path::PathBuf};

fn main() {
    let dir = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("../../assets/locales");
    println!("cargo:rerun-if-changed={}", dir.display());
    let mut files: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|ext| ext == "ftl"))
        .collect();
    files.sort();
    let mut sources = String::from("&[\n");
    for path in files {
        sources.push_str(&format!("include_str!({path:?}),\n"));
    }
    sources.push(']');
    fs::write(PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("locales.rs"), sources).unwrap();
}
