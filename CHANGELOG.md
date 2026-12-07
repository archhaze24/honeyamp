# Changelog

All notable changes to honeyamp are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/); versions follow
[Semantic Versioning](https://semver.org/). The release workflow publishes the section of a
tag as the notes of its GitHub release.

## [0.1.0] - 2026-12-07

The first release: a music player for people who listen to albums, for macOS and Linux. It
is a work in progress, so expect rough edges and changes.

So far it has been tested mostly on macOS. The Linux builds start and the packages install, but
how well it works on a Linux desktop is still largely unknown: please
[open an issue](https://github.com/archhaze24/honeyamp/issues) for what you find.

To install it:

- macOS: `brew install --cask archhaze24/tap/honeyamp`. The app is not notarized by Apple, so
  macOS would refuse to open a downloaded copy; the cask clears that flag. With the zip
  instead, move the app to Applications and run
  `xattr -dr com.apple.quarantine /Applications/honeyamp.app` once.
- Linux: the `.deb` for Debian and Ubuntu, the `.rpm` for Fedora, the `.tar.gz`
  for anything else; on NixOS, `nix-build` in a clone of the repository.

[Getting started](https://github.com/archhaze24/honeyamp/blob/main/docs/getting-started.md)
has the details.

### Added

- Your music folders as a library of albums: FLAC, Opus and MP3, read and never written. The
  library opens from its cache at once and follows changes to the files.
- A dense grid of covers where albums open in place, views by artist, year and genre, and the
  recently added and recently played albums. The views and their order can be configured.
- Vim-style keys everywhere, with counts and a `:` command palette; `?` lists every key.
- Instant search over albums, artists, tracks and lyrics that forgives typos, diacritics, the
  wrong keyboard layout and Latin letters for Cyrillic names, with `year:` and `genre:`
  filters. A search popup opens from any application with Option+Space (Alt+Space on Linux).
- Gapless playback with album or track gain from ReplayGain and Opus R128 tags, and a queue of
  albums.
- Synced lyrics from `.lrc` files, in a side panel or over the whole window, with visuals in
  the cover's colours behind them; `)` and `(` jump to the next or previous line.
- A window tinted by the cover of the playing album, a waveform seek bar and a spectrum.
- On macOS: a menu bar panel, media keys, Now Playing and launch at login. On Linux: a tray
  icon, MPRIS media controls, Wayland and X11, and launch at login.
- The `honeyamp` command, which controls the running player from a terminal or a key binding.
- Packages: a Homebrew cask for Apple silicon and Intel Macs; `.deb`, `.rpm` and `.tar.gz`
  for Linux on x86_64 and arm64; and a Nix package.
- A `dev` badge in the title bar: until 1.0, honeyamp is in early development and things will
  still change. Builds from source also show it, with the commit they were built from.
