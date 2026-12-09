#!/bin/sh
# bundle.sh - build honeyamp for release and put it in a macOS app bundle,
# <target dir>/release/honeyamp.app, with its icon, name and bundle id.
#
# The Metal shaders are compiled when the app starts (feature `runtime-shaders`),
# so the Xcode Command Line Tools are enough. The bundle is signed ad hoc when
# `codesign` is there.
#
# Usage: sh packaging/macos/bundle.sh [TARGET]   (from any directory, on macOS)
#
# TARGET is a Rust target triple to build for instead of the Mac's own, such as
# aarch64-apple-darwin on an Intel Mac (`rustup target add` it first). The bundle
# goes to the same place either way.
set -eu

HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=$(cd "$HERE/../.." && pwd)
cd "$ROOT"

if [ "$(uname -s)" != Darwin ]; then
  echo "bundle.sh: an app bundle is built on macOS" >&2
  exit 1
fi

TRIPLE=${1:-}

TARGET=${CARGO_TARGET_DIR:-$ROOT/target}
case $TARGET in
  /*) ;;
  *) TARGET=$ROOT/$TARGET ;;
esac

if [ -n "$TRIPLE" ]; then
  cargo build --release --locked -p honeyamp --features runtime-shaders --target "$TRIPLE"
  BINARY=$TARGET/$TRIPLE/release/honeyamp
else
  cargo build --release --locked -p honeyamp --features runtime-shaders
  BINARY=$TARGET/release/honeyamp
fi
# `cargo pkgid` ends in `#<version>` or `#honeyamp@<version>`.
ID=$(cargo pkgid -p honeyamp)
VERSION=${ID##*#}
VERSION=${VERSION##*@}

APP=$TARGET/release/honeyamp.app
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$BINARY" "$APP/Contents/MacOS/honeyamp"
cp "$HERE/honeyamp.icns" "$APP/Contents/Resources/honeyamp.icns"
cp LICENSE "$APP/Contents/Resources/"
sh "$ROOT/packaging/notices.sh" "$APP/Contents/Resources/THIRD-PARTY.txt"
sed "s/@VERSION@/$VERSION/g" "$HERE/Info.plist" > "$APP/Contents/Info.plist"
printf 'APPL????' > "$APP/Contents/PkgInfo"

if command -v codesign > /dev/null 2>&1; then
  codesign --force --sign - "$APP"
else
  echo "bundle.sh: codesign not found; the bundle is not signed" >&2
fi

echo "built $APP ($VERSION)"
