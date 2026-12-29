#!/bin/sh
# Start first-run setup once, or set aside the installed player's profile.
set -eu

if [ "$(uname -s)" != Darwin ]; then
  echo "This script is for macOS." >&2
  exit 1
fi

require_quit() {
  if pgrep -u "$(id -u)" -x honeyamp >/dev/null; then
    echo "Quit honeyamp with Command+Q first." >&2
    exit 1
  elif [ "$?" -ne 1 ]; then
    echo "Cannot check whether honeyamp is running." >&2
    exit 1
  fi
}

temporary() {
  player=${HONEYAMP_APPLICATIONS_DIR:-/Applications}/honeyamp.app/Contents/MacOS/honeyamp
  if [ ! -x "$player" ]; then
    echo "Install honeyamp first. Could not find $player" >&2
    exit 1
  fi
  require_quit
  profile=$(mktemp -d /tmp/honeyamp.XXXXXXXX)
  trap 'rm -rf "$profile"' EXIT
  echo "Temporary profile: $profile. Quit with Command+Q to remove it."
  echo "Keychain and music files are shared with your regular account."
  HOME="$profile" CFFIXED_USER_HOME="$profile" XDG_RUNTIME_DIR="$profile" \
    XDG_CONFIG_HOME="$profile/.config" XDG_DATA_HOME="$profile/data" \
    XDG_CACHE_HOME="$profile/cache" "$player"
}

save() {
  if [ -e "$1" ] || [ -L "$1" ]; then
    mv "$1" "$backup/$2"
  fi
}

reset_profile() {
  require_quit
  case ${HOME:-} in
    /?*) ;;
    *) echo "Cannot find your home folder." >&2; exit 1 ;;
  esac
  case ${XDG_CONFIG_HOME:-} in
    /*) config=$XDG_CONFIG_HOME ;;
    *) config=$HOME/.config ;;
  esac
  echo "Reset honeyamp for this Mac user? The next launch will start setup."
  echo "Settings, history, playlists, plugins, cache and login item will move to a backup in $HOME."
  echo "Your music folders and Keychain entries will stay in place."
  printf 'Type reset to continue: '
  IFS= read -r answer || exit 1
  [ "$answer" = reset ] || exit 1
  require_quit

  umask 077
  backup=$(mktemp -d "$HOME/honeyamp-backup.XXXXXXXX")
  echo "Backup: $backup"
  domain=io.github.archhaze24.honeyamp
  save "$config/honeyamp" config
  save "$HOME/Library/Application Support/honeyamp" data
  save "$HOME/Library/Caches/honeyamp" cache
  save "$HOME/Library/LaunchAgents/$domain.plist" "$domain.plist"
  save "$HOME/Library/Saved Application State/$domain.savedState" "$domain.savedState"
  if defaults read "$domain" >/dev/null 2>&1; then
    defaults export "$domain" "$backup/preferences.plist"
    defaults delete "$domain"
  fi
}

case "$#:$*" in
  1:temporary) temporary ;;
  1:reset) reset_profile ;;
  *) echo "Usage: sh packaging/macos/profile.sh temporary|reset" >&2; exit 2 ;;
esac
