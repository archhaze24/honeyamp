# Getting started

## Install

honeyamp is built from source. You need [Rust](https://rustup.rs) and CMake (it compiles the Opus decoder).

### macOS

macOS 12 or later. Install CMake with `brew install cmake`, then build an application bundle:

```sh
git clone https://github.com/archhaze24/honeyamp
cd honeyamp
sh packaging/macos/bundle.sh
cp -R target/release/honeyamp.app /Applications/
```

The Xcode Command Line Tools are enough (`xcode-select --install`); full Xcode is not needed. To update later,
run `git pull` and the same build and copy steps again. To use the `honeyamp` command in the terminal too, link it into a folder on your `PATH`:

```sh
sudo mkdir -p /usr/local/bin
sudo ln -sf /Applications/honeyamp.app/Contents/MacOS/honeyamp /usr/local/bin/honeyamp
```

A bundle built on your own Mac opens normally. A copy brought from another Mac is blocked at first: allow it with
Open Anyway in System Settings, Privacy & Security. [packaging/README.md](../packaging/README.md) has the details.

### Linux

On Debian or Ubuntu, install the build dependencies:

```sh
sudo apt install cmake clang pkg-config libasound2-dev libwayland-dev libxkbcommon-dev libxkbcommon-x11-dev \
  libx11-xcb-dev libxcb1-dev libfontconfig-dev libfreetype-dev
```

Then build and install for your user, with the desktop entry and icons:

```sh
git clone https://github.com/archhaze24/honeyamp
cd honeyamp
cargo build --release -p honeyamp
install -Dm755 target/release/honeyamp ~/.local/bin/honeyamp
install -Dm644 packaging/linux/io.github.archhaze24.honeyamp.desktop ~/.local/share/applications/io.github.archhaze24.honeyamp.desktop
mkdir -p ~/.local/share/icons
cp -r packaging/linux/icons/hicolor ~/.local/share/icons/
```

The desktop entry matters on Wayland: without it the desktop portal does not recognise honeyamp when it asks for
the global hotkey. See [Linux](linux.md).

## First start

Start honeyamp from the application menu or with `honeyamp`. The first window is empty and says "No library yet".

Add your music folder: type `:` to open the command line, then

```text
library-add ~/Music
```

and Enter. On macOS you can also use File > Add Music Folder. honeyamp writes the folder into its config file and
reads it; the albums appear when the first scan is done. Add more folders the same way. The folders are only ever read: see
[The library](library.md) for what honeyamp expects in them.

To try the interface without music, start it with `honeyamp --demo`: made-up albums, simulated playback.

## The first keys

| Key | What it does |
|---|---|
| `h` `j` `k` `l` or the arrows | Move in the grid |
| Enter | Open the album; on a track, play the album from it |
| Shift+Enter | Play the selected album |
| Space | Play or pause |
| `]` `[` | Next and previous track |
| `/` | Filter the view as you type |
| Option+Space (macOS), Alt+Space (Linux) | Search from any application |
| `:` | The command line |
| `?` | All keys |

Closing the window does not stop the music: honeyamp stays in the menu bar (macOS) or the tray (Linux). Quit it from
there, with Command+Q in the window (Control+Q on Linux), or with `honeyamp quit`. More in [Keyboard](keyboard.md).

## Where honeyamp keeps its files

| What | macOS | Linux |
|---|---|---|
| Config file | `~/.config/honeyamp/config.toml` | `~/.config/honeyamp/config.toml` |
| Your data: play history, lyric offsets, the queue, settings, window place | `~/Library/Application Support/honeyamp/` | `~/.local/share/honeyamp/` |
| Cache: the library index, covers, waveforms | `~/Library/Caches/honeyamp/` | `~/.cache/honeyamp/` |

On both systems the config file honours `$XDG_CONFIG_HOME` when it is set. On Linux the data and cache folders
follow `$XDG_DATA_HOME` and `$XDG_CACHE_HOME`.

The cache can be deleted at any time; honeyamp rebuilds it from the music folders. Your data cannot be rebuilt:
keep it if you reinstall.

The config file does not exist until you create it, `library-add` writes it, or `open-config` opens it (which
writes the default file first). `honeyamp default-config` prints the default file with every setting explained.
See [Configuration](configuration.md).
