#!/usr/bin/env bash
# Check which changelog section and source revision a release uses.
set -euo pipefail

script="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/release-notes.sh"
file="$(mktemp)"
trap 'rm -f "$file"' EXIT
export GITHUB_REPOSITORY=example/honeyamp GITHUB_SHA=abc123
base="https://github.com/$GITHUB_REPOSITORY/blob"

notes() { bash "$script" "$@" "$file"; }

cat > "$file" <<'EOF'
## [Unreleased]
[Setup](docs/setup.md#first) and [packages](./packaging/README.md)
[Web](https://example.org/docs/setup.md) and [here](#added)

## [1.2.3] - 2026-01-01
[Old](README.md)
[1.2.3]: https://example.org/releases
EOF

check_pending() {
  local revision=$1
  shift
  diff -u - <(notes "$@") <<EOF
[Setup]($base/$revision/docs/setup.md#first) and [packages]($base/$revision/packaging/README.md)
[Web](https://example.org/docs/setup.md) and [here](#added)
EOF
}

check_pending "$GITHUB_SHA" --dev v1.2.3
check_pending v1.3.0-rc.1 v1.3.0-rc.1
[[ "$(notes v1.2.3)" == "[Old]($base/v1.2.3/README.md)" ]]
if notes v1.3.0 2>/dev/null; then exit 1; fi

printf '## [Unreleased]\n\n## [1.3.0-rc.1]\nRelease candidate\n' > "$file"
[[ "$(notes --dev v1.3.0-rc.1)" == 'Release candidate' ]]
[[ "$(notes v1.3.0-rc.1)" == 'Release candidate' ]]
if notes v1.3.0-rc.2 2>/dev/null; then exit 1; fi
