//! Match the package to the host before writing a temporary executable.
use object::read::macho::{FatArch, MachOFatFile32, MachOFatFile64};
use object::{Architecture, BinaryFormat, File, FileKind, Object, ObjectKind};
use std::env::consts::{ARCH, OS};

pub(super) fn required_build() -> String {
    let os = match OS {
        "macos" => "macOS",
        "windows" => "Windows",
        "linux" => "Linux",
        other => other,
    };
    let cpu = match ARCH {
        "x86_64" => "x64",
        "aarch64" => "ARM64",
        other => other,
    };
    honeyamp_i18n::format("plugins-build-required", &[("platform", format!("{os} {cpu}").into())])
}

const BUNDLE: &[u8] = b"HNAT";
const VERSION: u8 = 1;
const MAX_BUILDS: u8 = 16;

pub(crate) fn bundle(executables: &[&[u8]]) -> Result<Vec<u8>, String> {
    if !(1..=usize::from(MAX_BUILDS)).contains(&executables.len()) {
        return Err("invalid native bundle count".into());
    }
    let mut payload = BUNDLE.to_vec();
    payload.extend([VERSION, executables.len() as u8]);
    for bytes in executables {
        if bytes.len() > crate::MAX_MODULE.saturating_sub(payload.len() + 4) {
            return Err("native bundle too large".into());
        }
        payload.extend((bytes.len() as u32).to_be_bytes());
        payload.extend_from_slice(bytes);
    }
    Ok(payload)
}

pub(crate) fn validate_bundle(bytes: &[u8]) -> Result<(), String> {
    if let Some(body) = bytes.strip_prefix(BUNDLE) {
        select(body, OS, ARCH)?;
    } else if BUNDLE.starts_with(bytes) {
        return Err("truncated native bundle header".into());
    }
    Ok(())
}

pub(crate) fn executable(bytes: &[u8]) -> Result<&[u8], String> {
    if let Some(body) = bytes.strip_prefix(BUNDLE) {
        return select(body, OS, ARCH)?.ok_or_else(required_build);
    }
    compatible(bytes, OS, ARCH).then_some(bytes).ok_or_else(required_build)
}

// Inspect every entry even after finding a match. A package can be built on a
// different host, so a missing local build is distinct from a malformed bundle.
fn select<'a>(body: &'a [u8], os: &str, cpu: &str) -> Result<Option<&'a [u8]>, String> {
    let [VERSION, count @ 1..=MAX_BUILDS, data @ ..] = body else {
        return Err("invalid native bundle header".into());
    };
    let mut rest = data;
    let mut targets = Vec::new();
    let mut selected = None;
    for _ in 0..*count {
        let (length, data) = rest.split_first_chunk::<4>().ok_or("truncated native bundle")?;
        let (bytes, tail) = data.split_at_checked(u32::from_be_bytes(*length) as usize).ok_or("truncated build")?;
        rest = tail;
        let target = binary(bytes).ok_or("invalid native build")?;
        if target.1 == Architecture::Unknown {
            return Err("unknown native architecture".into());
        }
        if targets.contains(&target) {
            return Err("duplicate native build".into());
        }
        targets.push(target);
        if let Some(rank) = preference(target, os, cpu)
            && selected.is_none_or(|(best, _)| rank < best)
        {
            selected = Some((rank, bytes));
        }
    }
    if !rest.is_empty() {
        return Err("trailing native bundle data".into());
    }
    Ok(selected.map(|(_, bytes)| bytes))
}

fn compatible(bytes: &[u8], os: &str, cpu: &str) -> bool {
    if bytes.starts_with(b"#!") {
        return matches!(os, "macos" | "linux");
    }
    // A universal binary may contain both Intel and Apple Silicon executables.
    // Parse the matching slice as a thin executable, never another fat container.
    match FileKind::parse(bytes) {
        Ok(FileKind::MachOFat32) if os == "macos" => {
            MachOFatFile32::parse(bytes).is_ok_and(|fat| universal(bytes, fat.arches(), cpu))
        }
        Ok(FileKind::MachOFat64) if os == "macos" => {
            MachOFatFile64::parse(bytes).is_ok_and(|fat| universal(bytes, fat.arches(), cpu))
        }
        _ => thin(bytes, os, cpu, None),
    }
}

fn universal(bytes: &[u8], arches: &[impl FatArch], cpu: &str) -> bool {
    // Bound repeated parsing of overlapping slices in a malformed package.
    arches.len() <= 32
        && arches
            .iter()
            .any(|arch| arch.data(bytes).is_ok_and(|data| thin(data, "macos", cpu, Some(arch.architecture()))))
}

fn thin(bytes: &[u8], os: &str, cpu: &str, declared: Option<Architecture>) -> bool {
    binary(bytes).is_some_and(|target| {
        declared.is_none_or(|arch| arch == target.1)
            && target.0 == os
            && (!matches!(cpu, "x86_64" | "aarch64" | "x86" | "arm" | "riscv64")
                || preference(target, os, cpu).is_some())
    })
}

fn binary(bytes: &[u8]) -> Option<(&'static str, Architecture)> {
    let file = File::parse(bytes).ok()?;
    let os = match file.format() {
        BinaryFormat::MachO => "macos",
        BinaryFormat::Pe => "windows",
        BinaryFormat::Elf => "linux",
        _ => return None,
    };
    // Linux position-independent executables also use ET_DYN.
    if file.kind() != ObjectKind::Executable && !(os == "linux" && file.kind() == ObjectKind::Dynamic) {
        return None;
    }
    Some((os, file.architecture()))
}

fn preference((platform, arch): (&str, Architecture), os: &str, cpu: &str) -> Option<u8> {
    if os != platform {
        return None;
    }
    use Architecture::*;
    match (cpu, arch) {
        ("x86_64", X86_64) | ("aarch64", Aarch64) | ("x86", I386) | ("arm", Arm) | ("riscv64", Riscv64) => Some(0),
        // Rosetta and Windows on Arm can run x64 helpers out of process.
        ("aarch64", X86_64) if os != "linux" => Some(1),
        ("x86_64", I386) if os != "macos" => Some(2),
        ("aarch64", I386) if os == "windows" => Some(2),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn current_test_binary_and_unix_scripts() {
        let bytes = std::fs::read(std::env::current_exe().unwrap()).unwrap();
        assert!(executable(&bytes).is_ok());
        assert!(compatible(b"#!/bin/sh\n", "linux", "x86_64"));
        assert!(!compatible(b"#!/bin/sh\n", "windows", "x86_64"));
    }

    fn linux_x64() -> [u8; 64] {
        let mut elf = [0u8; 64];
        elf[..7].copy_from_slice(b"\x7fELF\x02\x01\x01");
        elf[16] = 3;
        elf[18] = 62;
        elf[20] = 1;
        elf[52] = 64;
        elf
    }

    #[test]
    fn linux_x64_is_not_a_windows_build() {
        let elf = linux_x64();
        assert!(compatible(&elf, "linux", "x86_64"));
        assert!(!compatible(&elf, "linux", "aarch64"));
        assert!(!compatible(&elf, "windows", "x86_64"));
        assert!(!compatible(&elf, "macos", "x86_64"));
    }

    fn windows_x64() -> [u8; 328] {
        let mut pe = [0u8; 328];
        pe[..2].copy_from_slice(b"MZ");
        pe[60] = 64;
        pe[64..68].copy_from_slice(b"PE\0\0");
        pe[68..70].copy_from_slice(&0x8664u16.to_le_bytes());
        pe[84] = 240;
        pe[86] = 2;
        pe[88..90].copy_from_slice(&0x20bu16.to_le_bytes());
        pe
    }

    #[test]
    fn bundle_prefers_exact_cpu_in_either_order() {
        let x64 = windows_x64();
        let mut arm = x64;
        arm[68..70].copy_from_slice(&0xaa64u16.to_le_bytes());
        for builds in [[&arm, &x64], [&x64, &arm]] {
            let payload = bundle(&[builds[0], builds[1]]).unwrap();
            let body = payload.strip_prefix(BUNDLE).unwrap();
            assert_eq!(select(body, "windows", "aarch64").unwrap(), Some(arm.as_slice()));
            assert_eq!(select(body, "windows", "x86_64").unwrap(), Some(x64.as_slice()));
            assert_eq!(select(body, "linux", "x86_64").unwrap(), None);
        }
    }

    #[test]
    fn package_checks_the_entire_bundle() {
        use crate::{Manifest, Package};
        let m = Manifest::parse(
            br#"{"api":1,"id":"app","version":"1.0.0","name":"App","runtime":"native","permissions":["native_code"]}"#,
        )
        .unwrap();
        let elf = linux_x64();
        let pe = windows_x64();
        let package = Package::build_native_bundle(&m, &[&pe, &elf]).unwrap();
        if OS == "linux" && ARCH == "x86_64" {
            assert_eq!(package.native_executable().unwrap(), elf);
        }
        let wire = package.bytes();
        for end in wire.len() - package.payload().len()..wire.len() {
            assert!(Package::parse(wire[..end].to_vec()).is_err());
        }
        assert!(Package::parse([wire, &[0]].concat()).is_err());
        assert!(Package::build_native_bundle(&m, &[]).is_err());
        assert!(Package::build_native_bundle(&m, &[elf.as_slice(); 17]).is_err());
        assert!(Package::build_native_bundle(&m, &[&elf, &elf]).is_err());
        assert!(Package::build_native_bundle(&m, &[&elf, b"bad"]).is_err());
        assert!(Package::build_native_bundle(&m, &[&elf, package.payload()]).is_err());
        assert!(Package::build_native_bundle(&m, &[&vec![0; crate::MAX_MODULE]]).is_err());
    }

    #[test]
    fn windows_executable_must_match_cpu_and_not_be_a_dll() {
        let mut pe = windows_x64();
        assert!(compatible(&pe, "windows", "x86_64"));
        assert!(!compatible(&pe, "linux", "x86_64"));
        pe[68..70].copy_from_slice(&0xaa64u16.to_le_bytes());
        assert!(!compatible(&pe, "windows", "x86_64"));
        assert!(compatible(&pe, "windows", "aarch64"));
        pe[87] = 0x20;
        assert!(!compatible(&pe, "windows", "aarch64"));
    }

    #[test]
    fn universal_binary_checks_the_actual_slice() {
        let mut fat = [0u8; 64];
        fat[..4].copy_from_slice(&0xcafebabeu32.to_be_bytes());
        fat[7] = 1;
        fat[8..12].copy_from_slice(&0x0100000cu32.to_be_bytes());
        fat[19] = 32;
        fat[23] = 32;
        fat[32..36].copy_from_slice(&0xfeedfacfu32.to_le_bytes());
        fat[36..40].copy_from_slice(&0x0100000cu32.to_le_bytes());
        fat[44] = 2;
        assert!(compatible(&fat, "macos", "aarch64"));
        assert!(!compatible(&fat, "macos", "x86_64"));
        fat[11] = 7;
        assert!(!compatible(&fat, "macos", "aarch64"));
    }

    #[test]
    fn invalid_native_packages_fail_before_installation() {
        use crate::{Manifest, Package, Registry};
        let m = Manifest::parse(
            br#"{"api":1,"id":"bad","version":"1.0.0","name":"Bad","runtime":"native","permissions":["native_code"]}"#,
        )
        .unwrap();
        let package = Package::build(&m, b"MZ").unwrap();
        let mut registry = Registry::open(":memory:".as_ref()).unwrap();
        let error = registry.install(&package, "local").unwrap_err().to_string();
        assert!(error.contains(&required_build()));
        assert!(registry.list().unwrap().is_empty());
    }
}
