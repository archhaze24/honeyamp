#!/bin/sh
# package.sh - build honeyamp for release and package it for Linux on this
# machine's architecture: a .tar.gz, a .deb and an .rpm, in <target dir>/dist
# (or in OUT_DIR).
#
# Needs cargo-about, cargo-deb and cargo-generate-rpm, and
# dpkg-shlibdeps from dpkg-dev, which works out the
# .deb's dependencies, so it runs on Debian or Ubuntu. The packages need the
# glibc they were built with or a newer one: build on an old release (the
# release workflow uses Ubuntu 22.04) for them to install on many systems.
#
# Usage: sh packaging/linux/package.sh [OUT_DIR]     (from any directory)
set -eu

HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=$(cd "$HERE/../.." && pwd)
cd "$ROOT"

if [ "$(uname -s)" != Linux ]; then
  echo "package.sh: the Linux packages are built on Linux" >&2
  exit 1
fi

TARGET=${CARGO_TARGET_DIR:-$ROOT/target}
case $TARGET in
  /*) ;;
  *) TARGET=$ROOT/$TARGET ;;
esac
OUT=${1:-$TARGET/dist}
mkdir -p "$OUT"
OUT=$(cd "$OUT" && pwd)

# `cargo pkgid` ends in `#<version>` or `#honeyamp@<version>`.
ID=$(cargo pkgid -p honeyamp)
VERSION=${ID##*#}
VERSION=${VERSION##*@}
NAME=honeyamp-$VERSION-linux-$(uname -m)

cargo build --release --locked -p honeyamp
BIN=$TARGET/release/honeyamp
NOTICES=$TARGET/release/THIRD-PARTY.txt
sh "$ROOT/packaging/notices.sh" "$NOTICES"
sh "$ROOT/packaging/readme.sh" "$TARGET/release/README.md"
# Keep the symbol table, so that a crash report still names the functions.
strip --strip-debug "$BIN"

# Collect only this build's files. cargo-deb chooses the Debian version in
# the filename and can turn a prerelease like 0.5.0-rc.1 into 0.5.0~rc.1.
STAGE=$(mktemp -d "$OUT/.honeyamp.XXXXXX")
trap 'rm -rf "$STAGE"' EXIT

# What goes into the .deb and the .rpm, and their dependencies, is set in
# crates/honeyamp/Cargo.toml.
cargo deb -p honeyamp --no-build --no-strip --output "$STAGE/"
cargo generate-rpm -p crates/honeyamp --target-dir "$TARGET" --auto-req "$HERE/rpm-requires.sh" --output "$STAGE/"

# The archive is laid out like /usr/local: bin/, share/applications/, share/icons/.
mkdir -p "$STAGE/$NAME/bin" "$STAGE/$NAME/share/applications" "$STAGE/$NAME/share/icons"
cp "$BIN" "$STAGE/$NAME/bin/honeyamp"
cp "$HERE/io.github.archhaze24.honeyamp.desktop" "$STAGE/$NAME/share/applications/"
install -Dm644 "$HERE/io.github.archhaze24.honeyamp.xml" "$STAGE/$NAME/share/mime/packages/io.github.archhaze24.honeyamp.xml"
cp -R "$HERE/icons/hicolor" "$STAGE/$NAME/share/icons/"
cp LICENSE "$TARGET/release/README.md" "$NOTICES" "$STAGE/$NAME/"
tar -C "$STAGE" --owner=0 --group=0 --numeric-owner -czf "$STAGE/$NAME.tar.gz" "$NAME"

set -- "$STAGE"/honeyamp_*.deb "$STAGE"/honeyamp-"$VERSION"-*.rpm "$STAGE/$NAME.tar.gz"
for file do
  [ -s "$file" ] || { echo "package.sh: ${file##*/} was not built" >&2; exit 1; }
done
for file do
  mv "$file" "$OUT/"
  echo "built $OUT/${file##*/}"
done
