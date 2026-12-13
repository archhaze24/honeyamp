//! Generate a single-release JSON catalog, leaving signing to the publisher.

use honeyamp_plugins::{Package, catalog::Release, package::MAX_PACKAGE};
use std::{
    env,
    fs::{self, File},
    time::{SystemTime, UNIX_EPOCH},
};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = env::args().skip(1).collect();
    let [id, revision, path, url, output] = args.as_slice() else {
        return Err("usage: catalog SOURCE REVISION PLUGIN.hamp DOWNLOAD_URL OUTPUT.json".into());
    };
    let revision = revision.parse::<std::num::NonZeroU64>()?;
    if fs::metadata(path)?.len() > MAX_PACKAGE as u64 {
        return Err("plugin input is too large".into());
    }
    let package = Package::parse(fs::read(path)?)?;
    let release = Release {
        id: package.manifest().id.clone(),
        version: package.manifest().version.clone(),
        url: url.clone(),
        size: package.bytes().len() as u64,
        sha256: package.digest(),
    };
    let expires = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs() + 30 * 86400;
    let metadata = serde_json::json!({"schema":1,"source":id,"revision":revision,"expires":expires,"releases":[release],"revoked":[]});
    serde_json::to_writer_pretty(File::create_new(output)?, &metadata)?;
    Ok(())
}
