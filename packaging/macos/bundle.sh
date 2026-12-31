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

bundle_notices() (
  if [ -n "${CI:-}${HONEYAMP_RELEASE_BUILD:-}" ]; then
    exec sh packaging/notices.sh "$1"
  fi

  # notices.sh covers every release target, so local builds share one copy.
  cache=$TARGET/honeyamp-notices
  mkdir -p "$cache"
  work=$(mktemp -d "$cache/tmp.XXXXXX")
  trap 'rm -rf "$work"' EXIT
  {
    cargo --version
    cargo about --version
    shasum -a 256 Cargo.lock Cargo.toml crates/*/Cargo.toml vendor/*/Cargo.toml vendor/*/LICENSE-APACHE LICENSE \
      packaging/notices.sh packaging/about.toml packaging/third-party.hbs \
      packaging/extra-attributions.txt crates/honeyamp-ui/assets/fonts/inter/LICENSE.txt \
      crates/honeyamp-ui/assets/icons/lucide/LICENSE
  } > "$work/inputs"

  # Validate the exact copy that will go into the bundle.
  if [ -s "$cache/THIRD-PARTY.txt" ] && cp "$cache/THIRD-PARTY.txt" "$work/cached"; then
    cp "$work/inputs" "$work/stamp"
    shasum -a 256 < "$work/cached" >> "$work/stamp"
    if cmp -s "$work/stamp" "$cache/stamp"; then
      mv "$work/cached" "$1"
      exit 0
    fi
  fi

  sh packaging/notices.sh "$work/THIRD-PARTY.txt"
  shasum -a 256 < "$work/THIRD-PARTY.txt" >> "$work/inputs"
  cp "$work/THIRD-PARTY.txt" "$1"
  mv "$work/THIRD-PARTY.txt" "$cache/THIRD-PARTY.txt"
  mv "$work/inputs" "$cache/stamp"
)

APP=$TARGET/release/honeyamp.app
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$BINARY" "$APP/Contents/MacOS/honeyamp"
cp "$HERE/honeyamp.icns" "$APP/Contents/Resources/honeyamp.icns"
cp LICENSE "$APP/Contents/Resources/"
bundle_notices "$APP/Contents/Resources/THIRD-PARTY.txt"
sed "s/@VERSION@/$VERSION/g" "$HERE/Info.plist" > "$APP/Contents/Info.plist"
printf 'APPL????' > "$APP/Contents/PkgInfo"

if command -v codesign > /dev/null 2>&1; then
  codesign --force --sign - "$APP"
else
  echo "bundle.sh: codesign not found; the bundle is not signed" >&2
fi

echo "built $APP ($VERSION)"
