# Packaging

How to install honeyamp as an application with its name and icon, rather than run it from a build folder. The icons here are generated from `assets/icon/` (see the README there).

The app id is `io.github.archhaze24.honeyamp` everywhere: the macOS bundle identifier, the Wayland app id and X11 window class, the name of the `.desktop` file and of the icons, and the desktop entry that MPRIS clients see.

## macOS

```sh
sh packaging/macos/bundle.sh
```

This builds honeyamp for release with the Metal shaders compiled at startup (so the Xcode Command Line Tools are enough) and assembles `target/release/honeyamp.app` (under `$CARGO_TARGET_DIR` if that is set). The bundle holds `Info.plist`, the binary and `honeyamp.icns`, and is signed ad hoc when `codesign` is available. With it, the Dock, the app switcher, the menu bar and the Now Playing widget show the honeyamp name and icon.

To install it, and to keep the `honeyamp` command at hand in the terminal (any folder on your `PATH` will do instead
of `/usr/local/bin`):

```sh
cp -R target/release/honeyamp.app /Applications/
sudo mkdir -p /usr/local/bin
sudo ln -sf /Applications/honeyamp.app/Contents/MacOS/honeyamp /usr/local/bin/honeyamp
```

An app built on your own Mac opens normally. A copy brought from another machine is blocked by macOS at first:
allow it with Open Anyway in System Settings, Privacy & Security.

| File | What it is |
|---|---|
| `macos/Info.plist` | The bundle's properties; `bundle.sh` fills in the version from `Cargo.toml`. Music category, macOS 12 or later, Retina-ready. |
| `macos/bundle.sh` | Builds and assembles the bundle (POSIX `sh`). |
| `macos/honeyamp.icns` | The app icon (generated). |

## Linux

```sh
cargo build --release -p honeyamp
install -Dm755 target/release/honeyamp ~/.local/bin/honeyamp
install -Dm644 packaging/linux/io.github.archhaze24.honeyamp.desktop ~/.local/share/applications/io.github.archhaze24.honeyamp.desktop
mkdir -p ~/.local/share/icons
cp -r packaging/linux/icons/hicolor ~/.local/share/icons/
```

Use `/usr/local` (with `sudo`) instead of `~/.local` to install for every user. The desktop file puts honeyamp in the application menu, gives its window the icon, and lets the desktop portal recognise the app when it asks for global shortcuts on Wayland.

| File | What it is |
|---|---|
| `linux/io.github.archhaze24.honeyamp.desktop` | The desktop entry. |
| `linux/icons/hicolor/` | The app icon in the sizes of the hicolor theme, 16 to 512 px, and as SVG (generated). |
