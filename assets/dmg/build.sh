#!/bin/sh
# Render the Finder background at both pixel densities. On macOS, combine
# them into a single multi-resolution TIFF for the disk image.
set -eu
src=$(dirname "$0")/background.svg
out=${1:?usage: sh assets/dmg/build.sh OUTPUT_DIR}
mkdir -p "$out"
rsvg-convert "$src" -o "$out/background.png"
rsvg-convert --zoom 2 "$src" -o "$out/background@2x.png"
if [ "$(uname -s)" = Darwin ]; then
  tiffutil -cathidpicheck "$out/background.png" "$out/background@2x.png" -out "$out/background.tiff"
fi
