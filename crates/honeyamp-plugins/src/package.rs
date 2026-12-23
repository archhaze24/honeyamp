//! A .hamp v1 file contains a length-prefixed JSON manifest and one payload.

use sha2::{Digest, Sha256};

use crate::{MAX_MODULE, Manifest, Runtime, native::platform};

pub const MAX_PACKAGE: usize = 9 + 64 * 1024 + MAX_MODULE;
const PREFIX: &[u8] = b"HAMP\x01";
const WASM_HEADER: &[u8] = b"\0asm\x01\0\0\0";

pub struct Package {
    bytes: Vec<u8>,
    manifest: Manifest,
    payload_start: usize,
    digest: [u8; 32],
}

impl Package {
    /// Keep building and inspecting packages independent of the machine that runs them.
    pub fn check_platform(&self) -> Result<(), String> {
        if self.manifest.runtime == Runtime::Native {
            self.native_executable()?;
        }
        Ok(())
    }

    pub(crate) fn native_executable(&self) -> Result<&[u8], String> {
        platform::executable(self.payload())
    }

    pub fn parse(bytes: Vec<u8>) -> Result<Self, String> {
        let (length, body) = bytes
            .strip_prefix(PREFIX)
            .and_then(|rest| rest.split_first_chunk::<4>())
            .ok_or("invalid or unsupported package header")?;
        let (json, payload) =
            body.split_at_checked(u32::from_be_bytes(*length) as usize).ok_or("truncated manifest")?;
        let manifest = Manifest::parse(json)?;
        check_payload(manifest.runtime, payload)?;
        let payload_start = bytes.len() - payload.len();
        let digest = Sha256::digest(&bytes).into();
        Ok(Self { bytes, manifest, payload_start, digest })
    }

    pub fn build(manifest: &Manifest, payload: &[u8]) -> Result<Self, String> {
        check_size(payload)?;
        let json = serde_json::to_vec(manifest).map_err(|e| e.to_string())?;
        let length = u32::try_from(json.len()).map_err(|_| "manifest too large")?;
        Self::parse([PREFIX, &length.to_be_bytes(), &json, payload].concat())
    }

    pub fn build_native_bundle(manifest: &Manifest, executables: &[&[u8]]) -> Result<Self, String> {
        Self::build(manifest, &platform::bundle(executables)?)
    }

    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    pub fn payload(&self) -> &[u8] {
        &self.bytes[self.payload_start..]
    }

    pub fn digest(&self) -> [u8; 32] {
        self.digest
    }

    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
}

fn check_size(payload: &[u8]) -> Result<(), String> {
    if !(1..=MAX_MODULE).contains(&payload.len()) {
        return Err("invalid package payload size".into());
    }
    Ok(())
}

fn check_payload(runtime: Runtime, payload: &[u8]) -> Result<(), String> {
    check_size(payload)?;
    match runtime {
        Runtime::Wasm if !payload.starts_with(WASM_HEADER) => Err("expected a WebAssembly module".into()),
        Runtime::Native if payload.starts_with(b"\0asm") => Err("unexpected WebAssembly payload".into()),
        Runtime::Native => platform::validate_bundle(payload),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Permission;

    const JSON: &[u8] = br#"{"api":1, "id":"a","name":"A","version":"1.0.0","runtime":"wasm"}"#;

    #[test]
    fn preserves_original_manifest_encoding_in_digest() {
        let length = (JSON.len() as u32).to_be_bytes();
        let wire = [b"HAMP\x01".as_slice(), &length, JSON, WASM_HEADER].concat();
        let package = Package::parse(wire.clone()).unwrap();
        assert_eq!(package.manifest().id, "a");
        assert_eq!(package.payload(), WASM_HEADER);
        assert_eq!(package.bytes(), wire);
        assert_eq!(package.digest(), <[u8; 32]>::from(Sha256::digest(&wire)));
        let rebuilt = Package::build(package.manifest(), package.payload()).unwrap();
        assert_ne!(package.digest(), rebuilt.digest());
        assert_eq!(Package::parse(rebuilt.bytes().to_vec()).unwrap().digest(), rebuilt.digest());
    }

    #[test]
    fn rejects_truncation_corrupt_header_and_invalid_manifest() {
        let mut manifest = Manifest::parse(JSON).unwrap();
        let package = Package::build(&manifest, WASM_HEADER).unwrap();
        for end in 0..package.bytes().len() {
            assert!(Package::parse(package.bytes()[..end].to_vec()).is_err());
        }
        for index in [0, 4, 5, 8, 9] {
            let mut corrupt = package.bytes().to_vec();
            corrupt[index] ^= 0xff;
            assert!(Package::parse(corrupt).is_err());
        }
        manifest.api = 0;
        assert!(Package::build(&manifest, WASM_HEADER).is_err());
    }

    #[test]
    fn enforces_payload_bounds_and_runtime() {
        let mut manifest = Manifest::parse(JSON).unwrap();
        let native = b"#!/bin/sh\nexit 0\n";
        assert!(Package::build(&manifest, native).is_err());
        assert!(Package::build(&manifest, b"\0asm\x02\0\0\0").is_err());
        manifest.runtime = Runtime::Native;
        manifest.permissions.insert(Permission::NativeCode);
        assert!(Package::build(&manifest, WASM_HEADER).is_err());
        assert!(Package::build(&manifest, b"").is_err());
        let package = Package::build(&manifest, native).unwrap();
        assert_eq!(package.payload(), native);
        let mut oversized = package.bytes().to_vec();
        oversized.resize(package.payload_start + MAX_MODULE + 1, 0);
        assert!(Package::parse(oversized).is_err());
    }
}
