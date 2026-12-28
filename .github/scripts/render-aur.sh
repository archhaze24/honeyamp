#!/usr/bin/env bash
# Generate the AUR recipe and its metadata for a stable release.
set -euo pipefail

tag="${1:?usage: render-aur.sh vX.Y.Z ASSET_DIR OUT_DIR}"
sums="${2:?missing asset directory}/SHA256SUMS"
out="${3:?missing output directory}"
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"

if ! [[ "$tag" =~ ^v[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
  echo "error: expected a stable vX.Y.Z tag" >&2
  exit 2
fi
version="${tag#v}"
args=(-e "s|@VERSION@|$version|g")
for arch in x86_64 aarch64; do
  name="honeyamp-$version-linux-$arch.tar.gz"
  hash="$(awk -v name="$name" '$2 == name || $2 == "*" name { print $1 }' "$sums")"
  if ! [[ "$hash" =~ ^[0-9a-f]{64}$ ]]; then
    echo "error: expected one SHA-256 digest for $name in $sums" >&2
    exit 1
  fi
  args+=(-e "s|@SHA256_${arch^^}@|$hash|g")
done

# Generate both files before replacing either one in the output directory.
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
sed "${args[@]}" "$root/packaging/linux/arch/PKGBUILD.in" > "$work/PKGBUILD"
(cd "$work" && makepkg --printsrcinfo > .SRCINFO)
mkdir -p "$out"
install -m644 "$work/PKGBUILD" "$work/.SRCINFO" "$out/"
