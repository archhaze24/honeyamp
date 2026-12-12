#!/bin/sh
# Run from the repository root after bundle.sh. Requires librsvg and dmgbuild.
set -eu
image=${1:?usage: sh packaging/macos/dmg.sh OUTPUT.dmg}
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
sh assets/dmg/build.sh "$work"
export HONEYAMP_DMG_BACKGROUND="$work/background.tiff"
dmgbuild -s packaging/macos/dmg.py honeyamp "$image"
hdiutil verify "$image"
mount="$work/volume"
mkdir "$mount"
hdiutil attach -readonly -nobrowse -mountpoint "$mount" "$image"
trap 'hdiutil detach "$mount" && rm -rf "$work"' EXIT
test -s "$mount/.DS_Store"
test "$(readlink "$mount/Applications")" = /Applications
codesign --verify --strict --verbose=2 "$mount/honeyamp.app"
cmp target/release/honeyamp.app/Contents/MacOS/honeyamp "$mount/honeyamp.app/Contents/MacOS/honeyamp"
