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

pub(crate) fn check(bytes: &[u8]) -> Result<(), String> {
    if compatible(bytes, OS, ARCH) { Ok(()) } else { Err(required_build()) }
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
    let Ok(file) = File::parse(bytes) else { return false };
    if declared.is_some_and(|arch| arch != file.architecture()) {
        return false;
    }
    let format = file.format();
    if !matches!(
        (os, format),
        ("macos", BinaryFormat::MachO) | ("windows", BinaryFormat::Pe) | ("linux", BinaryFormat::Elf)
    ) {
        return false;
    }
    // Linux position-independent executables also use ET_DYN.
    if file.kind() != ObjectKind::Executable && !(format == BinaryFormat::Elf && file.kind() == ObjectKind::Dynamic) {
        return false;
    }
    use Architecture::*;
    match cpu {
        "x86_64" => file.architecture() == X86_64 || (os != "macos" && file.architecture() == I386),
        // Rosetta and Windows on Arm can run x64 helpers out of process.
        "aarch64" => {
            file.architecture() == Aarch64
                || (os != "linux" && file.architecture() == X86_64)
                || (os == "windows" && file.architecture() == I386)
        }
        "x86" => file.architecture() == I386,
        "arm" => file.architecture() == Arm,
        "riscv64" => file.architecture() == Riscv64,
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn current_test_binary_and_unix_scripts() {
        let bytes = std::fs::read(std::env::current_exe().unwrap()).unwrap();
        assert!(check(&bytes).is_ok());
        assert!(compatible(b"#!/bin/sh\n", "linux", "x86_64"));
        assert!(!compatible(b"#!/bin/sh\n", "windows", "x86_64"));
    }

    #[test]
    fn linux_x64_is_not_a_windows_build() {
        let mut elf = [0u8; 64];
        elf[..7].copy_from_slice(b"\x7fELF\x02\x01\x01");
        elf[16] = 3;
        elf[18] = 62;
        elf[20] = 1;
        elf[52] = 64;
        assert!(compatible(&elf, "linux", "x86_64"));
        assert!(!compatible(&elf, "linux", "aarch64"));
        assert!(!compatible(&elf, "windows", "x86_64"));
        assert!(!compatible(&elf, "macos", "x86_64"));
    }

    #[test]
    fn windows_executable_must_match_cpu_and_not_be_a_dll() {
        let mut pe = [0u8; 328];
        pe[..2].copy_from_slice(b"MZ");
        pe[60] = 64;
        pe[64..68].copy_from_slice(b"PE\0\0");
        pe[68..70].copy_from_slice(&0x8664u16.to_le_bytes());
        pe[84] = 240;
        pe[86] = 2;
        pe[88..90].copy_from_slice(&0x20bu16.to_le_bytes());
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
