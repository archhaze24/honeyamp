#!/usr/bin/env bash
# Hash the pinned Git tree, without Cargo's .cargo-ok or Git's own metadata.
set -euo pipefail

target=$(rustc -vV | sed -n 's/^host: //p')
manifest=$(
    cargo metadata --locked --format-version 1 --filter-platform "$target" |
        jq -er '
            [.packages[] | select((.source // "") | startswith("git+https://github.com/archhaze24/honeyamp-plugins?"))]
            | unique_by(.source)
            | if length == 1 then .[0].manifest_path else error("Expected one honeyamp-plugins revision") end
        '
)
tree=$(mktemp -d)
trap 'rm -rf -- "$tree"' EXIT
repo=$(git -C "$(dirname "$manifest")" rev-parse --show-toplevel)
git -C "$repo" archive HEAD | tar -xf - -C "$tree"
hash=$(nix --extra-experimental-features nix-command hash path "$tree")
if ! grep -Fq "\"$hash\"" package.nix; then
    echo "Update pluginsHash in package.nix to \"$hash\"." >&2
    exit 1
fi
