#!/bin/sh
# Packages ship the README without the rest of the source tree. Point the
# local links and icon at the revision used for this build.
set -eu
repo=${GITHUB_REPOSITORY:-archhaze24/honeyamp}
revision=${GITHUB_SHA:-main}
src=$(dirname "$0")/../README.md
base=https://github.com/$repo/blob/$revision
raw=https://raw.githubusercontent.com/$repo/$revision
sed -E \
  -e "s@\\]\\((\\./)?([[:alnum:]_.-]+[/)#])@]($base/\\2@g" \
  -e "s|href=\"LICENSE\"|href=\"$base/LICENSE\"|g" \
  -e "s|src=\"packaging/|src=\"$raw/packaging/|g" \
  "$src" > "${1:?output README.md path required}"
