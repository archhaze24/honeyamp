<p align="center">
  <img src="packaging/linux/icons/hicolor/256x256/apps/io.github.archhaze24.honeyamp.png" width="128" height="128" alt="honeyamp icon">
</p>

<h1 align="center">honeyamp</h1>

<p align="center">
  <a href="https://github.com/archhaze24/honeyamp/releases/latest"><img src="https://img.shields.io/github/v/release/archhaze24/honeyamp" alt="Latest release"></a>
  <a href="https://github.com/archhaze24/honeyamp/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/archhaze24/honeyamp/ci.yml?branch=main&style=flat&label=CI" alt="CI"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-GPL--3.0--or--later-blue?style=flat" alt="License: GPL-3.0-or-later"></a>
</p>

## Why you might want to use it

1. **Full keyboard control, Vim-style.** Use `hjkl` to move, `gp` to jump to what's playing and `f` for full-screen lyrics. A global popup (like in Spotlight or Raycast) lets you search your music and run commands from any app.
2. **A beautiful, responsive interface** that's a joy to use right out of the box.
3. **Cross-platform.** Runs on Windows, macOS and Linux. Written in Rust for speed.
4. **Modular by design.** Local music comes first. Third-party plugins can change how the player works, let you browse your library with a [gamepad](https://github.com/archhaze24/honeyamp-plugins/tree/main/plugins/gamepad) and add full streaming support for services like [Yandex Music](https://github.com/archhaze24/honeyamp-plugins/tree/main/plugins/yandex-music). And yes, it even [runs Doom!](https://github.com/archhaze24/honeyamp-plugins/tree/7062fa67c4c1718bd95e432940f8cd564018f651/plugins/freedoom)

![honeyamp on macOS with Getting Killed by Geese open in the album grid, lyrics on the left and the queue on the right](https://raw.githubusercontent.com/archhaze24/honeyamp-media/50f2a841288d53ef138e4ea5d405576ba0c87cc5/screenshots/library-macos.png)

## Install

**Upgrading from 0.4.0?** Quit honeyamp and [back up your data and settings](CHANGELOG.md#upgrading-from-040) first. Opening the new version updates the database.

Download the [latest release](https://github.com/archhaze24/honeyamp/releases/latest). [Plugins](https://github.com/archhaze24/honeyamp-plugins#choose-a-plugin) require 0.5.0 or later. If the latest release is still 0.4.0, [build from source](docs/getting-started.md#install) to use plugins.

- **[macOS](docs/getting-started.md#macos)** · `brew install --cask archhaze24/tap/honeyamp` or download the `.dmg`.
- **[Windows](docs/getting-started.md#windows)** · Use the installer (from 0.5.0), install with Scoop or unzip the archive and run `honeyamp.exe`.
- **[Linux](docs/getting-started.md#linux)** · Choose Flatpak, `.deb` (Debian, Ubuntu), `.rpm` (Fedora), `.tar.gz` or [Nix](docs/getting-started.md#nix).

## First steps

Choose **Add music folder…** during setup. Select an album with `hjkl` or arrow keys and press Shift+Enter to play it. Press `f` for [full-screen lyrics](docs/playback.md#lyrics) or `?` for shortcuts.
To stream without adding a folder, choose [Music services](docs/getting-started.md#connect-a-music-service).

![Full-screen lyrics in honeyamp with the album cover on the left and upcoming tracks on the right](https://raw.githubusercontent.com/archhaze24/honeyamp-media/50f2a841288d53ef138e4ea5d405576ba0c87cc5/screenshots/lyrics-macos.png)

[Documentation](docs/README.md) · [Plugins](https://github.com/archhaze24/honeyamp-plugins) · [Keyboard shortcuts](docs/keyboard.md) · [Commands](docs/commands.md) · [Known issues](docs/known-issues.md)

## Thanks

honeyamp takes inspiration from [MusicBee](https://getmusicbee.com/) and [Poweramp](https://powerampapp.com/).
That's where the bee and the amp come from. Huge thanks to their authors.

## License

[GPL-3.0-or-later](LICENSE)
