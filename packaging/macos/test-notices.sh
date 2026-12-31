#!/bin/sh
# Exercise bundle.sh and notices.sh in a temporary checkout without a Mac or a Rust build.
set -eu

case ${0##*/} in
  uname) echo Darwin; exit ;;
  codesign) test -s "$4/Contents/Resources/THIRD-PARTY.txt"; exit ;;
  cargo)
    case "$*" in
      build\ *) exit ;;
      pkgid\ *) echo 'honeyamp#honeyamp@1.2.3' ;;
      --version) echo "cargo ${CARGO_VERSION:-1}" ;;
      'about --version') echo "cargo-about ${ABOUT_VERSION:-1}" ;;
      'about generate '*)
        while [ "$1" != --output-file ]; do shift; done
        echo generate >> runs
        printf '  webpki-roots 1\nCDLA-Permissive-2.0\n' > "$2"
        test -z "${FAIL_GENERATION:-}"
        ;;
      *) exit 1 ;;
    esac
    exit
    ;;
esac

cd "$(dirname "$0")/../.."
work=$(mktemp -d)
work=$(cd "$work" && pwd)
trap 'rm -rf "$work"' EXIT
for command in cargo codesign uname; do
  cp packaging/macos/test-notices.sh "$work/$command"
  chmod +x "$work/$command"
done
export PATH="$work:$PATH"
unset CI HONEYAMP_RELEASE_BUILD CARGO_VERSION ABOUT_VERSION FAIL_GENERATION
export CARGO_TARGET_DIR="build output"
repo="$work/source tree"
set -- Cargo.lock Cargo.toml crates/*/Cargo.toml vendor/*/Cargo.toml vendor/*/LICENSE-APACHE LICENSE \
  packaging/notices.sh packaging/about.toml packaging/third-party.hbs \
  packaging/extra-attributions.txt crates/honeyamp-ui/assets/fonts/inter/LICENSE.txt \
  crates/honeyamp-ui/assets/icons/lucide/LICENSE
for file in "$@" packaging/macos/bundle.sh packaging/macos/Info.plist packaging/macos/honeyamp.icns; do
  mkdir -p "$repo/$(dirname "$file")"
  cp "$file" "$repo/$file"
done
cd "$repo"
triple=x86_64-apple-darwin
mkdir -p "$CARGO_TARGET_DIR/release" "$CARGO_TARGET_DIR/$triple/release"
touch "$CARGO_TARGET_DIR/release/honeyamp" "$CARGO_TARGET_DIR/$triple/release/honeyamp"
notices="$CARGO_TARGET_DIR/release/honeyamp.app/Contents/Resources/THIRD-PARTY.txt"
cache="$CARGO_TARGET_DIR/honeyamp-notices"

check_runs() {
  count=$1
  shift
  : > runs
  sh packaging/macos/bundle.sh "$@" > /dev/null
  actual=$(wc -l < runs)
  if [ "$actual" -ne "$count" ]; then
    echo "Expected $count notice generations, got $actual." >&2
    exit 1
  fi
}

check_runs 1
cp "$notices" expected
check_runs 0 "$triple"
cmp expected "$notices"
echo damage >> "$cache/THIRD-PARTY.txt"
check_runs 1
cmp expected "$notices"
echo damage >> "$cache/stamp"
check_runs 1
cmp expected "$notices"
# The Mac's sh can keep a function's variable assignments after it returns.
(export CI=true; check_runs 1)
(export HONEYAMP_RELEASE_BUILD=1; check_runs 1)
check_runs 0
echo changed >> vendor/gpui_platform_apple/LICENSE-APACHE
check_runs 1
check_runs 0
echo changed >> Cargo.lock
if FAIL_GENERATION=1 sh packaging/macos/bundle.sh; then exit 1; fi
cmp expected "$cache/THIRD-PARTY.txt"
check_runs 1
for file do
  echo '# changed' >> "$file"
  check_runs 1
done
grep -q changed "$notices"
(export ABOUT_VERSION=2; check_runs 1)
(export ABOUT_VERSION=2 CARGO_VERSION=2; check_runs 1)
