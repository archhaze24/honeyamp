#!/usr/bin/env bash
# Check the release renderer without downloading or running an installer.
set -euo pipefail

renderer="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/render-winget.sh"
work="$(mktemp -d)"
trap 'rm -rf -- "$work"' EXIT
cd "$work"
version=0.5.0
tag="v$version"
name="honeyamp-$version-windows-x86_64-setup.exe"
id=archhaze24.honeyamp

reject() {
  local status=0
  bash "$renderer" "$1" . rejected 2>error || status=$?
  if [[ "$status" != "${3:-1}" || -e rejected ]]; then
    cat error >&2
    echo "error: unexpected result for $2 (exit $status)" >&2
    exit 1
  fi
}

reject "$tag" "missing installer"
echo fixture > "$name"
reject "$tag" "missing checksums"
: > "$name"
sha256sum "$name" > SHA256SUMS
reject "$tag" "empty installer"
printf 'MZ\0fixture\r\n' > "$name"
hash="$(sha256sum "$name")"
hash="${hash%% *}"
printf '%s  %s.zip\n' "$hash" "$name" > SHA256SUMS
reject "$tag" "wrong asset"
printf 'invalid  %s\n' "$name" > SHA256SUMS
reject "$tag" "malformed digest"
printf '%s  %s extra\n' "$hash" "$name" > SHA256SUMS
reject "$tag" "extra column"
printf '%s  %s\n%s *%s\n' "$hash" "$name" "$hash" "$name" > SHA256SUMS
reject "$tag" "duplicate checksum"
printf '%s  %s\n' "$hash" "$name" > SHA256SUMS
reject "$version" "missing tag prefix" 2
reject "$tag-rc.1" "prerelease tag" 2
reject "$tag+build" "build metadata" 2
reject v01.2.3 "noncanonical version" 2

bash "$renderer" "$tag" . "output dir"
dir="output dir/manifests/a/archhaze24/honeyamp/$version"
for manifest in "$dir"/*.yaml; do
  grep -Fxq "PackageIdentifier: $id" "$manifest"
  grep -Fxq "PackageVersion: $version" "$manifest"
done
grep -Fxq 'ManifestType: version' "$dir/$id.yaml"
grep -Fxq 'ManifestType: defaultLocale' "$dir/$id.locale.en-US.yaml"
installer="$dir/$id.installer.yaml"
grep -Fxq 'ManifestType: installer' "$installer"
grep -Fxq "  InstallerUrl: https://github.com/archhaze24/honeyamp/releases/download/$tag/$name" "$installer"
grep -Fxq "  InstallerSha256: '${hash^^}'" "$installer"
if grep -nE '@[A-Z0-9_]+@' "$dir"/*.yaml; then exit 1; fi

printf '%s  other.zip\r\n%s *%s\r\n' "$hash" "${hash^^}" "$name" > SHA256SUMS
bash "$renderer" "$tag" . binary
diff -r "output dir" binary
echo changed >> "$name"
reject "$tag" "installer changed after hashing"
