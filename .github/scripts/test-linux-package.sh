#!/bin/sh
# Exercise package.sh with the filenames cargo-deb and cargo-generate-rpm
# produce for a prerelease, without building the player.
set -eu

if [ "${0##*/}" = cargo ]; then
  case "$1" in
    pkgid) echo 'honeyamp#honeyamp@1.2.3-rc.1' ;;
    build) install -Dm755 /bin/true "$CARGO_TARGET_DIR/release/honeyamp" ;;
    about)
      while [ "$1" != --output-file ]; do shift; done
      printf '  webpki-roots 1\nCDLA-Permissive-2.0\n' > "$2"
      ;;
    deb|generate-rpm)
      tool=$1
      while [ "$1" != --output ]; do shift; done
      if [ "$tool" = generate-rpm ]; then
        echo rpm > "$2/honeyamp-1.2.3-rc.1-1.x86_64.rpm"
      elif [ -z "${SKIP_DEB:-}" ]; then
        echo deb > "$2/honeyamp_1.2.3~rc.1-1_amd64.deb"
      fi
      ;;
    *) exit 1 ;;
  esac
  exit
fi

cd "$(dirname "$0")/../.."
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
install -m755 .github/scripts/test-linux-package.sh "$work/cargo"
export PATH="$work:$PATH" CARGO_TARGET_DIR="$work/target"
export GITHUB_REPOSITORY=example/honeyamp GITHUB_SHA=abc123
out="$work/package output"
sh packaging/linux/package.sh "$out"
test -s "$out/honeyamp_1.2.3~rc.1-1_amd64.deb"
test -s "$out/honeyamp-1.2.3-rc.1-1.x86_64.rpm"
tar -tzf "$out/honeyamp-1.2.3-rc.1-linux-$(uname -m).tar.gz" | grep -q '/THIRD-PARTY.txt$'
archive="honeyamp-1.2.3-rc.1-linux-$(uname -m)"
tar -xzf "$out/$archive.tar.gz" -C "$work" "$archive/README.md"
doc=$work/$archive/README.md
cmp "$doc" "$CARGO_TARGET_DIR/release/README.md"
grep -qF 'https://github.com/example/honeyamp/blob/abc123/docs/keyboard.md' "$doc"
grep -qF 'https://raw.githubusercontent.com/example/honeyamp/abc123/packaging/' "$doc"
if grep -Eq '\]\((\./)?[[:alnum:]_.-]+[/)#]|(href|src)="(packaging/|LICENSE")' "$doc"; then exit 1; fi

# A previous package must neither satisfy the check nor be deleted on failure.
if SKIP_DEB=1 sh packaging/linux/package.sh "$out" 2>"$work/error"; then exit 1; fi
grep -Fq '.deb was not built' "$work/error"
test -s "$out/honeyamp_1.2.3~rc.1-1_amd64.deb"
