<p align="center">
  <img src="packaging/linux/icons/hicolor/256x256/apps/io.github.archhaze24.honeyamp.png" width="128" height="128" alt="honeyamp icon">
</p>

<h1 align="center">honeyamp</h1>

<p align="center">Probably the most opinionated music player ever created. For people who listen to albums.</p>

<p align="center">
  <a href="https://github.com/archhaze24/honeyamp/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/archhaze24/honeyamp/ci.yml?branch=main&style=flat&label=CI" alt="CI"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-GPL--3.0--or--later-blue?style=flat" alt="License: GPL-3.0-or-later"></a>
  <img src="https://img.shields.io/badge/Rust-edition%202024-orange?style=flat&logo=rust" alt="Rust edition 2024">
  <img src="https://img.shields.io/badge/platforms-macOS%20%7C%20Linux%20and%20Windows%20(experimental)-lightgrey?style=flat" alt="Platforms: macOS; Linux and Windows (experimental)">
  <img src="https://img.shields.io/badge/status-work%20in%20progress-yellow?style=flat" alt="Status: work in progress">
</p>

<!-- A screenshot or a short demo GIF goes here. -->

honeyamp leaves out most of what music players usually have (playlists, ratings, a tag editor, an equalizer,
crossfade) to get the rest right:

- **Albums first.** A dense grid of covers that open in place, a queue of albums, views by artist, year and genre.
- **Keyboard first.** Vim-style keys everywhere: `hjkl`, `gg`/`G`, counts (`5j`), `,` as a prefix for less frequent keys, a `:` command palette
  that learns what you use, every key searchable on `?`. The mouse works too.
- **Instant.** The library opens from its cache at once and keeps itself up to date as files change. Search answers
  on every keystroke.
- **Search that forgives.** Typos, diacritics, the wrong keyboard layout and Latin letters for Cyrillic names, over
  albums, artists, tracks and lyrics, with `year:` and `genre:` filters. Open it from any application.
- **Sound done properly.** Gapless playback, album or track gain from ReplayGain and Opus R128 tags, FLAC, Opus and
  MP3.
- **Lyrics** from audio tags or neighbouring `.lrc` files. Read along in a side panel or full screen.
  When local lyrics lack timestamps or are missing, honeyamp can find synced lyrics on [LRCLIB](https://lrclib.net).
- **A window that takes its colours from the cover** of the playing album, with a waveform seek bar.
- **At home on the desktop.** Menu bar panel, media keys and Now Playing on macOS; tray icon, MPRIS media controls,
  Wayland and X11 on Linux.
- **Your music files stay untouched.** Only [listening history sync](docs/playback.md#sync-listening-history)
  writes to a music folder, and only if you enable it.

## Status

Work in progress: it plays, browses and searches a real library, but expect rough edges and changes.
honeyamp is developed on and for macOS first, and tested mostly there. Linux and Windows support is experimental:
both build, but neither has been tried in depth yet, so expect bugs there, and please
[open an issue](https://github.com/archhaze24/honeyamp/issues) for what you find. [Known issues](docs/known-issues.md)
lists the problems known now.

## Install

Musepack, lyrics from audio tags and untimed `.lrc` files require an [unreleased build](CHANGELOG.md#unreleased).
To try them before the next release, build from the current source as described below.

**Upgrading from 0.2.0?** Quit honeyamp and back up [`user-data.sqlite`](docs/getting-started.md#where-honeyamp-keeps-its-files)
before running a newer build. Version 0.2.0 cannot open the upgraded database.

**macOS** 12 or later, with [Homebrew](https://brew.sh):

```sh
brew install --cask archhaze24/tap/honeyamp
```

To update, quit honeyamp, run `brew update` and `brew upgrade --cask honeyamp`, then reopen it.

**Linux** on x86_64 or arm64 (experimental): the `.deb` (Debian, Ubuntu), the `.rpm` (Fedora) or the `.tar.gz` from the
[latest release](https://github.com/archhaze24/honeyamp/releases/latest). With Nix flakes:

```sh
nix run github:archhaze24/honeyamp
```

**Windows** 10 or 11 on x86_64 (experimental), with [Scoop](https://scoop.sh), or the `.zip` from the latest
release:

```powershell
scoop bucket add archhaze24 https://github.com/archhaze24/scoop-bucket
scoop install honeyamp
```

To update, quit honeyamp, run `scoop update` and `scoop update honeyamp`, then reopen it.

**From source**, with [Rust](https://rustup.rs) and CMake. Before building the macOS bundle, run
`cargo install --locked cargo-about --version 0.9.3`.

```sh
git clone https://github.com/archhaze24/honeyamp
cd honeyamp
sh packaging/macos/bundle.sh          # macOS: builds target/release/honeyamp.app
cargo build --release -p honeyamp     # Linux and Windows: builds target/release/honeyamp(.exe)
```

[Getting started](docs/getting-started.md) has the full steps: the app without Homebrew, installing each Linux
package, Nix without flakes, the development packages Linux needs to build, and the Windows zip.

## First steps

1. Start honeyamp. The window is empty.
2. Type `:library-add ~/Music` (your music folder) and Enter. Your albums appear when the scan is done.
3. Move with the arrow keys or `h` `j` `k` `l`, Enter opens an album, Shift+Enter plays it, Space pauses.
4. `/` filters the view as you type. Option+Space on macOS and Ctrl+Alt+Space on Windows and Linux search from anywhere.
5. `?` shows every key.

honeyamp works best with one folder per album, tagged with [MusicBrainz Picard](https://picard.musicbrainz.org/)
(a free tagger that fills in tags from the MusicBrainz music database). Untagged files still show up, named after
their folders and files. FLAC, Opus, MP3, AAC, Apple Lossless, WAV, AIFF, Ogg Vorbis, WavPack, Monkey's Audio
and Musepack are supported. See [The library](docs/library.md).

## Documentation

- [Getting started](docs/getting-started.md)
- [The library](docs/library.md)
- [Browsing](docs/browsing.md) and [Search](docs/search.md)
- [Playback](docs/playback.md)
- [Keyboard](docs/keyboard.md) and [Commands](docs/commands.md)
- [Configuration](docs/configuration.md)
- [macOS](docs/macos.md), [Linux](docs/linux.md), [Windows](docs/windows.md), [Command line](docs/cli.md)

## Thanks

honeyamp is heavily inspired by [MusicBee](https://getmusicbee.com/) and [Poweramp](https://powerampapp.com/). The
name says it too: the bee and the amp. Huge thanks to their authors.

## License

GPL-3.0-or-later. See [LICENSE](LICENSE).
