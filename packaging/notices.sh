#!/bin/sh
# Generate notices for the locked dependencies of all release targets.
# Usage: sh packaging/notices.sh /absolute/path/to/THIRD-PARTY.txt
set -eu

OUT=$1
ROOT=$(cd "$(dirname "$0")/.." && pwd)
cd "$ROOT"

cargo about generate --locked --fail --manifest-path crates/honeyamp/Cargo.toml \
  --features runtime-shaders --config packaging/about.toml \
  --output-file "$OUT" packaging/third-party.hbs

# These are bundled by honeyamp-ui outside Cargo's dependency graph.
{
  printf '\n'
  cat packaging/extra-attributions.txt
  printf '\nInter font (OFL-1.1)\n\n'
  cat crates/honeyamp-ui/assets/fonts/inter/LICENSE.txt
  printf '\nLucide icons (ISC and MIT)\n\n'
  cat crates/honeyamp-ui/assets/icons/lucide/LICENSE
} >> "$OUT"

# Keep the certificate data's own license in the release.
grep -q '^  webpki-roots ' "$OUT"
grep -q 'CDLA-Permissive-2.0' "$OUT"
