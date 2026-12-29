#!/bin/sh
# Use a private checkout, app and home. Never launch a real player or change Mac preferences.
set -eu

case ${0##*/} in
  uname) echo Darwin; exit ;;
  git) test "$*" = 'pull --ff-only'; echo pull >> "$log"; exit ;;
  bundle.sh)
    echo build >> "$log"
    test "${fail:-}" != build
    mkdir -p "$CARGO_TARGET_DIR/release/honeyamp.app/Contents/MacOS"
    cp "$bin/honeyamp" "$CARGO_TARGET_DIR/release/honeyamp.app/Contents/MacOS/"
    exit ;;
  pgrep)
    if [ "${fail:-}" = pgrep ]; then exit 2; fi
    test -e "$work/running"
    exit ;;
  sleep) exit ;;
  open)
    test "$1" = "$app"
    test -x "$app/Contents/MacOS/honeyamp"
    echo open >> "$log"
    test "${fail:-}" != open
    exit ;;
  honeyamp)
    if [ "${1:-}" = quit ]; then
      echo quit >> "$log"
      if [ "${fail:-}" != busy ]; then rm "$work/running"; fi
    else
      test "$HOME" != "$real_home"
      test "$XDG_CONFIG_HOME" = "$HOME/.config"
      test "$XDG_RUNTIME_DIR" = "$HOME"
      test "$CFFIXED_USER_HOME" = "$HOME"
      test -d "$HOME"
      echo "$HOME" > "$work/profile"
      test "${fail:-}" != launch
    fi
    exit ;;
  defaults)
    test "$2" = io.github.archhaze24.honeyamp
    case $1 in
      read) test -f "$work/preferences" ;;
      export) cp "$work/preferences" "$3" ;;
      delete) rm "$work/preferences" ;;
      *) exit 2 ;;
    esac
    exit ;;
esac

expect_failure() {
  if "$@"; then echo "Unexpected success: $*" >&2; exit 1; fi
}

cd "$(dirname "$0")"
work=$(mktemp -d)
work=$(cd "$work" && pwd)
trap 'rm -rf "$work"' EXIT
bin="$work/bin"
repo="$work/source tree"
apps="$work/My Applications"
app="$apps/honeyamp.app"
log=$work/events
real_home="$work/home folder"
export work app bin log real_home
export HOME="$real_home" PATH="$bin:$PATH" HONEYAMP_APPLICATIONS_DIR="$apps"
export XDG_CONFIG_HOME="$HOME/custom config" CARGO_TARGET_DIR="$repo/build output"
unset fail
mkdir -p "$repo/packaging/macos" "$apps" "$bin" "$HOME"
for command in uname git pgrep sleep open honeyamp defaults; do
  cp test-helpers.sh "$bin/$command"
  chmod +x "$bin/$command"
done
cp test-helpers.sh "$repo/packaging/macos/bundle.sh"
cp honeyamp-dev-build profile.sh "$repo/packaging/macos/"
ln -s '../source tree/packaging/macos/honeyamp-dev-build' "$bin/honeyamp-dev-build"
profile="$repo/packaging/macos/profile.sh"
cd "$work"

expect_failure sh "$profile" temporary
expect_failure honeyamp-dev-build --typo
honeyamp-dev-build --temporary
test ! -d "$(cat profile)"
test ! -e "$app"
test "$(cat "$log")" = 'pull
build'
: > "$log"
honeyamp-dev-build
test "$(cat "$log")" = 'pull
build
open'
touch "$app/old" running
for fail in build pgrep busy open; do
  export fail
  : > "$log"
  expect_failure honeyamp-dev-build
  test -e "$app/old"
  if [ "$fail" = build ]; then test "$(cat "$log")" = 'pull
build'; fi
done
unset fail
touch running
: > "$log"
honeyamp-dev-build
test ! -e "$app/old"
test "$(cat "$log")" = 'pull
build
quit
open'

domain=io.github.archhaze24.honeyamp
mkdir -p "$XDG_CONFIG_HOME/honeyamp" "$HOME/Library/Application Support/honeyamp" \
  "$HOME/Library/Caches/honeyamp" "$HOME/Library/LaunchAgents" \
  "$HOME/Library/Saved Application State/$domain.savedState"
touch "$XDG_CONFIG_HOME/honeyamp/config.toml" "$HOME/Library/Application Support/honeyamp/history" \
  "$HOME/Library/LaunchAgents/$domain.plist" "$HOME/Music" preferences running
expect_failure sh "$profile" temporary
echo reset | expect_failure sh "$profile" reset
rm running
sh "$profile" temporary
test ! -d "$(cat profile)"
rm profile
(export fail=launch; expect_failure sh "$profile" temporary)
test ! -d "$(cat profile)"
echo no | expect_failure sh "$profile" reset
test -e "$XDG_CONFIG_HOME/honeyamp/config.toml"
test -e preferences
echo reset | sh "$profile" reset
test -e "$HOME/Music"
test ! -e "$XDG_CONFIG_HOME/honeyamp"
test ! -e "$HOME/Library/Application Support/honeyamp"
test ! -e preferences
set -- "$HOME"/honeyamp-backup.*
test "$#" -eq 1
test -f "$1/config/config.toml"
test -f "$1/data/history"
test -d "$1/cache"
test -f "$1/$domain.plist"
test -d "$1/$domain.savedState"
test -f "$1/preferences.plist"
