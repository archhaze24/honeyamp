# Packaging

How to install honeyamp as an application with its name and icon, rather than run it from a build folder. The icons here are generated from `assets/icon/` (see the README there).

The app id is `io.github.archhaze24.honeyamp` everywhere: the macOS bundle identifier, the Wayland app id and X11 window class, the name of the `.desktop` file and of the icons, and the desktop entry that MPRIS clients see.

## macOS

```sh
cargo install --locked cargo-about --version 0.9.3
sh packaging/macos/bundle.sh
```

This builds honeyamp for release with the Metal shaders compiled at startup (so the Xcode Command Line Tools are enough) and assembles `target/release/honeyamp.app` (under `$CARGO_TARGET_DIR` if that is set). The bundle holds `Info.plist`, the binary, `honeyamp.icns`, the license and `THIRD-PARTY.txt` (the licenses of the libraries, fonts and icons built in, written by `cargo-about`), and is signed ad hoc when `codesign` is available. With it, the Dock, the app switcher, the menu bar and the Now Playing widget show the honeyamp name and icon.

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
| `macos/honeyamp.rb` | The Homebrew cask, with placeholders for the version and the checksums. |

### Updating and testing on a Mac

Run these commands from the repository root. They use `/Applications` by default.
For `~/Applications`, run `export HONEYAMP_APPLICATIONS_DIR="$HOME/Applications"` first.
The build script updates your current branch. Use `main` for stable releases or `git switch dev` for newer changes.

- To try a new build before installing, quit honeyamp with Command+Q and run
  `./packaging/macos/honeyamp-dev-build --temporary`. It pulls, builds and runs
  the new app with an empty profile. Command+Q removes that profile. Your installed app stays in place.
- `./packaging/macos/honeyamp-dev-build` pulls the current branch with `git pull --ff-only`,
  builds the app, quits honeyamp, replaces the installed copy and opens the new build with your usual profile.
- To try first launch, quit with Command+Q and run `sh packaging/macos/profile.sh temporary`.
  This opens the installed app with empty settings, data and cache. Command+Q removes
  the temporary profile. Your next normal launch uses your usual profile.
- To start over, quit with Command+Q and run `sh packaging/macos/profile.sh reset`.
  Type `reset` to move your settings, history, playlists, plugins, cache, login item
  and window state to a backup in your home folder. The script prints its location.
  Open honeyamp again to start setup.

Both profiles share access to your music and Keychain. Signing out of a service can affect
your usual profile. Reset leaves music and Keychain entries intact.
To forget saved sign-ins too, remove the honeyamp entries in Keychain Access.

## Linux

For a local install, put `~/.local/bin` on your `PATH` and install the
[build and desktop tools](../docs/getting-started.md#building-on-linux). The last two commands register
`.hamp` plugin packages with the file manager.

```sh
cargo build --release -p honeyamp
install -Dm755 target/release/honeyamp ~/.local/bin/honeyamp
install -Dm644 packaging/linux/io.github.archhaze24.honeyamp.desktop ~/.local/share/applications/io.github.archhaze24.honeyamp.desktop
install -Dm644 packaging/linux/io.github.archhaze24.honeyamp.xml -t ~/.local/share/mime/packages
mkdir -p ~/.local/share/icons
cp -r packaging/linux/icons/hicolor ~/.local/share/icons/
update-mime-database ~/.local/share/mime
update-desktop-database ~/.local/share/applications
```

Use `/usr/local` (with `sudo`) instead of `~/.local` to install for every user. The desktop file puts honeyamp in the application menu, gives its window the icon, and lets the desktop portal recognise the app when it asks for global shortcuts on Wayland.

### Packages

```sh
cargo install --locked cargo-about cargo-deb cargo-generate-rpm
sh packaging/linux/package.sh
```

This builds honeyamp for release and packages it for the machine's architecture in `target/dist/` (or the folder
given as an argument): a `.deb`, an `.rpm` and a `.tar.gz` laid out like `/usr/local`. Each holds the binary, the
desktop entry, the `.hamp` file type, the icons, the license and `THIRD-PARTY.txt`, the licenses of the libraries built in. It runs on Debian or Ubuntu, because the `.deb`'s dependencies come from
`dpkg-shlibdeps` (package `dpkg-dev`). The packages need the glibc they were built with or a newer one, so the
release packages are built on Ubuntu 22.04 (glibc 2.35).

Besides the libraries the binary links (ALSA, libxcb, libxkbcommon, glibc), the packages depend on the Vulkan
loader and the Wayland client library, which honeyamp loads at run time, and recommend Mesa's Vulkan drivers. What
goes into the `.deb` and the `.rpm` is set in `crates/honeyamp/Cargo.toml`.

| File | What it is |
|---|---|
| `linux/io.github.archhaze24.honeyamp.desktop` | The desktop entry. |
| `linux/icons/hicolor/` | The app icon in the sizes of the hicolor theme, 16 to 512 px, and as SVG (generated). |
| `linux/package.sh` | Builds the `.deb`, `.rpm` and `.tar.gz` (POSIX `sh`). |
| `linux/rpm-requires.sh` | Lists the `.rpm`'s library dependencies: the libraries the binary links directly. |

### Arch Linux

On Arch Linux x86_64, [install the prebuilt package](../docs/getting-started.md#linux) with `pacman -U`.
To package the Linux release archive yourself on Arch Linux x86_64 or Arch Linux ARM (aarch64),
install `base-devel`, `curl` and `git`. As a regular user, run these commands from the
root of the current `main` branch. To get a copy, run
`git clone --depth 1 https://github.com/archhaze24/honeyamp.git` and `cd honeyamp`.

Set `tag` below to a [published stable release](https://github.com/archhaze24/honeyamp/releases).
Plugins require 0.5.0 or later.

```sh
tag=v0.5.0
dir="target/arch/$tag"
mkdir -p "$dir"
curl -fL "https://github.com/archhaze24/honeyamp/releases/download/$tag/SHA256SUMS" -o "$dir/SHA256SUMS"
bash .github/scripts/render-aur.sh "$tag" "$dir" "$dir"
cat "$dir/PKGBUILD"
```

In `PKGBUILD`, check `pkgver` and the download URLs in `source_x86_64` and `source_aarch64` against the release. In the same shell,
run `makepkg -si` to download and verify the archive, install missing dependencies and install
the package.

```sh
(cd "$dir" && makepkg -si)
honeyamp --version
```

To update, run `git pull --ff-only` in the repository and repeat both steps with the new tag.
If `type -a honeyamp` lists an older copy first, run `/usr/bin/honeyamp` to start the package.
Move the older copy out of your `PATH` and open a new terminal to use the package by default.
On a minimal desktop, install
`perl-file-mimeinfo` if `xdg-open ./plugin.hamp` cannot find honeyamp.

## Windows

```powershell
cargo build --release -p honeyamp
```

This builds `target\release\honeyamp.exe` with the app icon and its version information compiled in (by
`crates/honeyamp/build.rs` from `windows/honeyamp.rc`). The release workflow links
the C runtime statically (`RUSTFLAGS=-C target-feature=+crt-static`), and every other library it uses is part of
Windows 10 version 1703 and later. The release zip holds `honeyamp.exe`, `LICENSE`, `README.md` and `THIRD-PARTY.txt`.

| File | What it is |
|---|---|
| `windows/honeyamp.rc` | The resources of the executable: the icon and the version information. |
| `windows/honeyamp.ico` | The app icon, 16 to 256 px (generated). |
| `windows/honeyamp.json` | The Scoop manifest, with placeholders for the version and the checksum. |
| `windows/honeyamp.nsi` | Per-user setup, Start menu and optional desktop shortcuts, and uninstaller. |
| `windows/winget/` | WinGet manifest templates. |

To build only the installer, use the matching release tag, install [NSIS](https://nsis.sourceforge.io/) 3.13 and extract the
Windows zip at the repository root so the player is at `zip\honeyamp.exe`. In PowerShell, set the
version to match the zip. Run these commands from that root. `/WX` treats warnings as errors.

```powershell
$version = '0.5.0'
$setup = "$PWD\honeyamp-$version-windows-x86_64-setup.exe"
& "${env:ProgramFiles(x86)}\NSIS\makensis.exe" /WX "/DVERSION=$version" "/DPAYLOAD=$PWD\zip" "/DOUTPUT=$setup" packaging/windows/honeyamp.nsi
```

[Install or update](../docs/windows.md#installation) for the current Windows account. Setup and
`Uninstall.exe` accept `/S` for silent operation. For a silent first install in a custom folder,
use `Start-Process $setup -Wait -ArgumentList '/S /D=C:\My apps\honeyamp'`. Put `/D=` last and leave
the path itself unquoted. Setup adds a Start menu shortcut. Updates keep the existing folder and
leave the desktop shortcut as you set it. Exit code 32 means you need to quit honeyamp first.

## Nix

See [Getting started](../docs/getting-started.md#nix) to install honeyamp.
`package.nix` builds the player with `rustPlatform.buildRustPackage`. It installs the desktop entry, icons
and `.hamp` file type, and puts `LICENSE` and `THIRD-PARTY.txt` under `share/licenses/honeyamp`.
The binary's library path includes the Vulkan loader and Wayland client library because honeyamp loads them at runtime.

## Releases

Pushing a tag `vX.Y.Z` that equals the version in `Cargo.toml` runs `.github/workflows/release.yml`. It builds the
app for Apple silicon and Intel Macs, the Linux packages for x86_64 and arm64 and the Windows zip and installer for x86_64 (with
the MSVC toolchain), writes `SHA256SUMS`, and creates
the GitHub release with the tag's section of `CHANGELOG.md` as its notes. A tag with a suffix, such as
`v0.2.0-rc.1`, makes a pre-release. If it has no notes of its own, it uses **Unreleased**.

For a test build, choose **Actions → Release → Run workflow**. Choose one platform for its packages or
**all** for a combined `development` artifact with checksums. A manual run checks **Unreleased** first.
It publishes no release or package manager manifests.

The tag workflow sets `HONEYAMP_RELEASE_BUILD=1`. Local builds from source and manual runs default to
development builds. The title bar shows `dev` and `honeyamp --version` includes the commit, for example
`0.1.0-dev+a3b75ad`. Without a git checkout it shows `0.1.0-dev`. Releases before 1.0 show an `early` badge.
To build a release from a source archive, set `HONEYAMP_RELEASE_BUILD=1`.

The tag build's summary shows the Homebrew cask with the new version and checksums (also the `homebrew-cask` artifact),
ready to commit to [archhaze24/homebrew-tap](https://github.com/archhaze24/homebrew-tap) as `Casks/honeyamp.rb`.
`.github/scripts/render-cask.sh vX.Y.Z` renders the same file from a published release. Likewise the Scoop manifest
(the `scoop-manifest` artifact) goes to [archhaze24/scoop-bucket](https://github.com/archhaze24/scoop-bucket) as
`bucket/honeyamp.json`, and `.github/scripts/render-scoop.sh vX.Y.Z` renders it from a published release.

Stable releases include the Arch Linux x86_64 `.pkg.tar.zst` and its checksum in `SHA256SUMS`.
The separate `honeyamp-bin` workflow artifact contains `PKGBUILD` and `.SRCINFO`.
You can also [generate both files locally](#arch-linux).

In the **Release** Actions run for a stable tag, download and extract `winget-manifests`.
To regenerate it on Linux, put the published installer and `SHA256SUMS` in `dist` and run
`bash .github/scripts/render-winget.sh vX.Y.Z dist winget` with the release tag.
From the extracted or generated folder on Windows, run `winget validate .\manifests\a\archhaze24\honeyamp\<version>`
with the release version. In `archhaze24.honeyamp.installer.yaml`, check that `InstallerUrl` points
to the published `-setup.exe` and `InstallerSha256` matches its line in the release's `SHA256SUMS`.
Then [submit the manifests](https://learn.microsoft.com/windows/package-manager/package/repository).
