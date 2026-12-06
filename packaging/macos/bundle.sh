#!/bin/sh
# bundle.sh - build honeyamp for release and put it in a macOS app bundle,
# <target dir>/release/honeyamp.app, with its icon, name and bundle id.
#
# The Metal shaders are compiled when the app starts (feature `runtime-shaders`),
# so the Xcode Command Line Tools are enough. The bundle is signed ad hoc when
# `codesign` is there.
#
# Usage: sh packaging/macos/bundle.sh        (from any directory, on macOS)
set -eu

HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=$(cd "$HERE/../.." && pwd)
cd "$ROOT"

if [ "$(uname -s)" != Darwin ]; then
  echo "bundle.sh: an app bundle is built on macOS" >&2
  exit 1
fi

cargo build --release -p honeyamp --features runtime-shaders

TARGET=${CARGO_TARGET_DIR:-$ROOT/target}
case $TARGET in
  /*) ;;
  *) TARGET=$ROOT/$TARGET ;;
esac
# `cargo pkgid` ends in `#<version>` or `#honeyamp@<version>`.
ID=$(cargo pkgid -p honeyamp)
VERSION=${ID##*#}
VERSION=${VERSION##*@}

APP=$TARGET/release/honeyamp.app
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$TARGET/release/honeyamp" "$APP/Contents/MacOS/honeyamp"
cp "$HERE/honeyamp.icns" "$APP/Contents/Resources/honeyamp.icns"
sed "s/@VERSION@/$VERSION/g" "$HERE/Info.plist" > "$APP/Contents/Info.plist"
printf 'APPL????' > "$APP/Contents/PkgInfo"

if command -v codesign > /dev/null 2>&1; then
  codesign --force --sign - "$APP"
else
  echo "bundle.sh: codesign not found; the bundle is not signed" >&2
fi

echo "built $APP ($VERSION)"
