#!/usr/bin/env bash
# Prints the CHANGELOG.md section of a release tag (vX.Y.Z or vX.Y.Z-pre) to stdout.
# Prereleases fall back to Unreleased. A manual build prefers Unreleased even
# when Cargo.toml still has the version of the previous release.
# Exits 1 when no non-empty section is found, so a release cannot go out without notes.
set -euo pipefail

manual=false
if [[ ${1:-} == --dev ]]; then
  manual=true
  shift
fi
tag="${1:?usage: release-notes.sh [--dev] <tag> [changelog-file]}"
file="${2:-CHANGELOG.md}"
version="${tag#v}"

extract() {
  awk -v want="$1" '
    /^## \[/ {
      if (on) exit
      if (index($0, "## [" want "]") == 1) { on = 1; next }
    }
    on && /^\[[^]]+\]: / { next }  # link reference definitions at the end of the file
    on { print }
  ' "$file"
}

is_blank() { [ -z "$(printf '%s' "$1" | tr -d '[:space:]')" ]; }

ref="$tag"
if [[ "$manual" == true ]]; then
  ref="${GITHUB_SHA:-main}"
  notes="$(extract Unreleased)"
  if is_blank "$notes"; then notes="$(extract "$version")"; fi
else
  notes="$(extract "$version")"
  if is_blank "$notes" && [[ "$version" == *-* ]]; then
    notes="$(extract Unreleased)"
  fi
fi
if is_blank "$notes"; then
  echo "::error::$file has no section '## [$version]' with content" >&2
  exit 1
fi

# A GitHub release has no file path for relative Markdown links. Resolve
# repository paths at this revision, leaving URLs and local anchors intact.
base="https://github.com/${GITHUB_REPOSITORY:-archhaze24/honeyamp}/blob/$ref"
printf '%s\n' "$notes" | sed -E "s|\]\((\./)?([[:alnum:]_.-]+[/)#])|]($base/\2|g"
