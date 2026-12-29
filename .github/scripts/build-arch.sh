#!/usr/bin/env bash
# Package the same binary as the Linux archive before the release checksums are written.
set -euo pipefail

tag="${1:?usage: build-arch.sh vX.Y.Z ASSET_DIR WORK_DIR}"
assets="$(cd "${2:?missing asset directory}" && pwd)"
work="${3:?missing work directory}"
archive="honeyamp-${tag#v}-linux"
mkdir "$work"
cp "$assets/$archive"-{x86_64,aarch64}.tar.gz "$work/"
(cd "$work" && sha256sum -- *.tar.gz > SHA256SUMS)
bash "$(dirname "$0")/render-aur.sh" "$tag" "$work" "$work"

cd "$work"
# The recipe also supports Arch Linux ARM. Ship a binary package for Arch Linux x86_64.
CARCH=aarch64 makepkg --verifysource
# The Ubuntu runner has no Arch packages installed. pacman checks dependencies on installation.
export CARCH=x86_64 PKGEXT=.pkg.tar.zst
makepkg --nodeps
package="$(makepkg --packagelist)"
zstd -t "$package"
pacman -Qip "$package"
mkdir unpacked
bsdtar -xf "$package" -C unpacked
grep -Fx 'arch = x86_64' unpacked/.PKGINFO
test -x unpacked/usr/bin/honeyamp
source_dir="src/$archive-x86_64"
cmp "$source_dir/bin/honeyamp" unpacked/usr/bin/honeyamp
diff -r --exclude=licenses --exclude=doc "$source_dir/share" unpacked/usr/share
cmp "$source_dir/README.md" unpacked/usr/share/doc/honeyamp-bin/README.md
for file in LICENSE THIRD-PARTY.txt; do
  cmp "$source_dir/$file" "unpacked/usr/share/licenses/honeyamp-bin/$file"
done
mv "$package" "$assets/"
