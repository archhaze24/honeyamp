//! Build a single executable plugin without overwriting an existing file.

use std::{
    env,
    fs::{self, File},
    io::Write,
};

use honeyamp_plugins::{MAX_MODULE, Manifest, Package};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let [manifest, executable, output] = args.as_slice() else {
        return Err("usage: pack MANIFEST.json EXECUTABLE OUTPUT.hamp".into());
    };
    if fs::metadata(manifest)?.len() > 65536 || fs::metadata(executable)?.len() > MAX_MODULE as u64 {
        return Err("plugin input is too large".into());
    }
    let package = Package::build(&Manifest::parse(&fs::read(manifest)?)?, &fs::read(executable)?)?;
    File::create_new(output)?.write_all(package.bytes())?;
    Ok(())
}
