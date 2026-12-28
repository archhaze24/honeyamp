#!/usr/bin/env bash
# Render a WinGet submission from the installer and checksums of a stable release.
set -euo pipefail

tag="${1:?usage: render-winget.sh vX.Y.Z ASSET_DIR OUT_DIR}"
assets="${2:?missing asset directory}"
out="${3:?missing output directory}"
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"

number='(0|[1-9][0-9]*)'
if ! [[ "$tag" =~ ^v$number\.$number\.$number$ ]]; then
  echo "error: expected a stable vX.Y.Z tag" >&2
  exit 2
fi
version="${tag#v}"
name="honeyamp-$version-windows-x86_64-setup.exe"
sums="$assets/SHA256SUMS"
if [[ ! -f "$assets/$name" || ! -s "$assets/$name" ]]; then
  echo "error: missing or empty $assets/$name" >&2
  exit 1
fi

# Accept both sha256sum modes and CRLF. A second matching row must fail too.
if ! hash="$(awk -v name="$name" '
  { sub(/\r$/, "") }
  $2 == name || $2 == "*" name {
    if (NF != 2 || ++matches > 1) exit 1
    print $1
  }
' < "$sums")" || ! [[ "$hash" =~ ^[0-9a-fA-F]{64}$ ]]; then
  echo "error: expected one SHA-256 digest for $name in $sums" >&2
  exit 1
fi
actual="$(sha256sum -b < "$assets/$name")"
if [[ "${actual%% *}" != "${hash,,}" ]]; then
  echo "error: $name does not match $sums" >&2
  exit 1
fi

work="$(mktemp -d)"
trap 'rm -rf -- "$work"' EXIT
id=archhaze24.honeyamp
for file in "$id.yaml" "$id.installer.yaml" "$id.locale.en-US.yaml"; do
  sed -e "s|@VERSION@|$version|g" -e "s|@SETUP@|$name|g" -e "s|@SHA256@|${hash^^}|g" \
    "$root/packaging/windows/winget/$file.in" > "$work/$file"
done
out="$out/manifests/a/archhaze24/honeyamp/$version"
mkdir -p "$out"
install -m644 "$work"/*.yaml "$out/"
