#!/bin/sh
# build.sh - regenerate every icon file of honeyamp from the sources in this directory.
#
# Sources (edit these):
#   honeyamp.svg   the app icon, with named layer groups
#   menu-bar.svg   the menu bar icon of macOS, a template image
#
# Outputs (regenerated, do not edit by hand):
#   menu-bar-template.png                         36 px (18 pt @2x), embedded in the app
#   ../../packaging/macos/honeyamp.icns           the macOS app icon, 16..1024 incl. @2x
#   ../../packaging/linux/icons/hicolor/<size>x<size>/apps/$APP_ID.png, and
#   ../../packaging/linux/icons/hicolor/scalable/apps/$APP_ID.svg
#   ../../packaging/windows/honeyamp.ico            the Windows app icon, 16..256
#
# With --layers DIR it also writes full-bleed 1024 px layers for Icon Composer into
# DIR, as SVG and PNG: 0-background, 1-wings, 2-note-stem, 3-bee, and glyph.
#
# Requires: rsvg-convert (librsvg). Optional: icns2png (libicns) to list the .icns.
# Usage: sh build.sh [--layers DIR]        (from any directory)
set -eu

APP_ID=io.github.archhaze24.honeyamp
SRC=$(cd "$(dirname "$0")" && pwd)
ROOT=$(cd "$SRC/../.." && pwd)
MACOS="$ROOT/packaging/macos"
HICOLOR="$ROOT/packaging/linux/icons/hicolor"
WINDOWS="$ROOT/packaging/windows"
LAYERS=
if [ "${1:-}" = "--layers" ]; then
  LAYERS=${2:?--layers needs a directory}
fi
TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT

render() { # svg size out.png
  rsvg-convert -w "$2" -h "$2" "$1" -o "$3"
}

# 32-bit big-endian integer as raw bytes
be32() {
  n=$1
  # shellcheck disable=SC2059 # the format is built of octal escapes on purpose
  printf "\\$(printf '%03o' $(((n >> 24) & 255)))\\$(printf '%03o' $(((n >> 16) & 255)))\\$(printf '%03o' $(((n >> 8) & 255)))\\$(printf '%03o' $((n & 255)))"
}

# icns out.icns dir-with-<size>.png
# Element types with PNG data, as written by Apple's iconutil:
#   icp4 16, ic11 16@2x, icp5 32, ic12 32@2x, icp6 64, ic07 128, ic13 128@2x,
#   ic08 256, ic14 256@2x, ic09 512, ic10 512@2x
icns() {
  : > "$TMP/toc"
  : > "$TMP/elems"
  for pair in icp4:16 ic11:32 icp5:32 ic12:64 icp6:64 ic07:128 ic13:256 ic08:256 ic14:512 ic09:512 ic10:1024; do
    type=${pair%%:*}
    png="$2/${pair#*:}.png"
    len=$(($(wc -c < "$png") + 8))
    { printf '%s' "$type"; be32 "$len"; } >> "$TMP/toc"
    { printf '%s' "$type"; be32 "$len"; cat "$png"; } >> "$TMP/elems"
  done
  toclen=$(($(wc -c < "$TMP/toc") + 8))
  total=$((8 + toclen + $(wc -c < "$TMP/elems")))
  { printf 'icns'; be32 "$total"; printf 'TOC '; be32 "$toclen"; cat "$TMP/toc" "$TMP/elems"; } > "$1"
}

# little-endian integers of 8, 16 and 32 bits as raw bytes
byte() {
  # shellcheck disable=SC2059 # the format is an octal escape on purpose
  printf "\\$(printf '%03o' $(($1 & 255)))"
}
le16() { byte "$1"; byte $(($1 >> 8)); }
le32() { le16 $(($1 & 65535)); le16 $(($1 >> 16)); }

# ico out.ico dir-with-<size>.png size...
# One PNG-compressed image per size (Windows Vista and later); 256 is written as 0.
ico() {
  out=$1 dir=$2
  shift 2
  : > "$TMP/ico-dir"
  : > "$TMP/ico-data"
  offset=$((6 + 16 * $#))
  for s in "$@"; do
    len=$(wc -c < "$dir/$s.png")
    { byte $((s & 255)); byte $((s & 255)); byte 0; byte 0; le16 1; le16 32; le32 "$len"; le32 "$offset"; } >> "$TMP/ico-dir"
    cat "$dir/$s.png" >> "$TMP/ico-data"
    offset=$((offset + len))
  done
  { le16 0; le16 1; le16 $#; cat "$TMP/ico-dir" "$TMP/ico-data"; } > "$out"
}

M="$SRC/honeyamp.svg"

# --- menu bar ----------------------------------------------------------------

render "$SRC/menu-bar.svg" 36 "$SRC/menu-bar-template.png"

# --- macOS -------------------------------------------------------------------

mkdir -p "$TMP/icns" "$MACOS"
for s in 16 32 64 128 256 512 1024; do
  render "$M" "$s" "$TMP/icns/$s.png"
done
icns "$MACOS/honeyamp.icns" "$TMP/icns"

# --- Linux -------------------------------------------------------------------

for s in 16 22 24 32 48 64 96 128 256 512; do
  mkdir -p "$HICOLOR/${s}x${s}/apps"
  render "$M" "$s" "$HICOLOR/${s}x${s}/apps/$APP_ID.png"
done
mkdir -p "$HICOLOR/scalable/apps"
cp "$M" "$HICOLOR/scalable/apps/$APP_ID.svg"

# --- Windows -----------------------------------------------------------------

mkdir -p "$TMP/ico" "$WINDOWS"
for s in 16 20 24 32 40 48 64 256; do
  render "$M" "$s" "$TMP/ico/$s.png"
done
ico "$WINDOWS/honeyamp.ico" "$TMP/ico" 16 20 24 32 40 48 64 256

# --- Icon Composer layers ----------------------------------------------------

# Full-bleed layers: the 824 px icon body (offset 100) fills the 1024 canvas.
ZOOM=1.2427184   # 1024 / 824
SHIFT=-124.27184 # -100 * ZOOM

# layer name css-hide-rules -> $LAYERS/name.svg and $LAYERS/name.png (1024, transparent)
layer() {
  printf '%s\n' "$2" > "$TMP/layer.css"
  for fmt in svg png; do
    rsvg-convert -s "$TMP/layer.css" -z "$ZOOM" --left="$SHIFT" --top="$SHIFT" \
      --page-width=1024 --page-height=1024 -f "$fmt" "$M" -o "$LAYERS/$1.$fmt"
  done
}

if [ -n "$LAYERS" ]; then
  mkdir -p "$LAYERS"
  FG='#background, #glyph-shadow, #glyph-halo { display: none; }'
  layer 0-background '#foreground, #squircle-shadow, #squircle-fill { display: none; } #background-full { display: inline; }'
  layer 1-wings "$FG #note-stem, #bee { display: none; }"
  layer 2-note-stem "$FG #wings, #bee { display: none; }"
  layer 3-bee "$FG #wings, #note-stem { display: none; }"
  layer glyph "$FG"
fi

# --- report ------------------------------------------------------------------

echo "icons built from $SRC"
if command -v icns2png > /dev/null 2>&1; then
  # libicns does not know the icp4/icp5 PNG types and prints them as 0x0; they are valid for macOS
  icns2png -l "$MACOS/honeyamp.icns" 2>/dev/null | grep "^  '"
fi
