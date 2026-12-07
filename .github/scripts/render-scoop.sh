#!/usr/bin/env bash
# Renders the Scoop manifest of a release tag from packaging/windows/honeyamp.json.
#
#   render-scoop.sh vX.Y.Z [ASSET_DIR [OUT_DIR]]
#
# The checksum of the Windows zip comes from the release's SHA256SUMS file: read from
# ASSET_DIR when given, otherwise downloaded from the public GitHub release (no token). Pass
# "-" as ASSET_DIR to download while still choosing OUT_DIR. Writes honeyamp.json into
# OUT_DIR (default: ./packaging-out), ready to commit to archhaze24/scoop-bucket as
# bucket/honeyamp.json.
set -euo pipefail

tag="${1:?usage: render-scoop.sh <tag> [asset-dir|-] [out-dir]}"
assets="${2:--}"
out="${3:-packaging-out}"
version="${tag#v}"
repo="archhaze24/honeyamp"
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"

if ! [[ "$tag" =~ ^v[0-9]+\.[0-9]+\.[0-9]+([-.][0-9A-Za-z.-]+)?$ ]]; then
  echo "error: '$tag' is not a vX.Y.Z tag" >&2
  exit 2
fi

mkdir -p "$out"
if [ "$assets" = "-" ]; then
  work="$(mktemp -d)"
  trap 'rm -rf "$work"' EXIT
  curl --fail --silent --show-error --location --proto '=https' \
    -o "$work/SHA256SUMS" "https://github.com/$repo/releases/download/$tag/SHA256SUMS"
  sums="$work/SHA256SUMS"
else
  sums="$assets/SHA256SUMS"
fi
[ -f "$sums" ] || { echo "error: missing $sums" >&2; exit 1; }

name="honeyamp-${version}-windows-x86_64.zip"
# `sha256sum` writes "<hash>  <name>", or "<hash> *<name>" in binary mode.
hash="$(awk -v name="$name" '$2 == name || $2 == "*" name { print $1; exit }' "$sums")"
if ! [[ "$hash" =~ ^[0-9a-f]{64}$ ]]; then
  echo "error: $sums has no sha256 digest for $name" >&2
  exit 1
fi

sed -e "s|@VERSION@|$version|g" -e "s|@SHA256_X86_64@|$hash|g" \
  "$root/packaging/windows/honeyamp.json" > "$out/honeyamp.json"

if grep -n '@[A-Z0-9_]*@' "$out/honeyamp.json"; then
  echo "error: unreplaced placeholder left in the output" >&2
  exit 1
fi
echo "rendered $out/honeyamp.json for $tag" >&2
