# Getting started

## Install

Upgrading from 0.4.0? Before you install a new build, quit honeyamp and
[back up your config file and data folder](#where-honeyamp-keeps-its-files). Read the [upgrade notes](../CHANGELOG.md#upgrading-from-040) before opening the new version.

Plugins require honeyamp 0.5.0 or later.

### macOS

macOS 12 or later, on Apple silicon or Intel. With [Homebrew](https://brew.sh):

```sh
brew install --cask archhaze24/tap/honeyamp
```

This puts `honeyamp.app` in Applications and the `honeyamp` command on your `PATH`. Update with
`brew upgrade --cask honeyamp`. honeyamp is not notarized by Apple, so the cask removes the quarantine attribute that
would make macOS refuse to open it.

Without Homebrew, download `honeyamp-<version>-macos-arm64.dmg` (Apple silicon) or
`honeyamp-<version>-macos-x86_64.dmg` (Intel) from the
[latest release](https://github.com/archhaze24/honeyamp/releases/latest). Open the disk image, drag `honeyamp.app` to
Applications and eject the disk image. macOS blocks a downloaded app that is not notarized: allow it once with Open Anyway in System Settings,
Privacy & Security, or remove the quarantine attribute:

```sh
xattr -dr com.apple.quarantine /Applications/honeyamp.app
```

To use the `honeyamp` command in the terminal too, link it into a folder on your `PATH`:

```sh
sudo mkdir -p /usr/local/bin
sudo ln -sf /Applications/honeyamp.app/Contents/MacOS/honeyamp /usr/local/bin/honeyamp
```

#### Building on macOS

Install the Xcode Command Line Tools with `xcode-select --install` for Git and the C compiler.
You also need [Rust 1.100 or newer](#rust-for-source-builds) and [CMake](https://cmake.org/download/).
If you use [Homebrew](https://brew.sh), `brew install cmake` installs CMake.

Install `cargo-about` to collect license notices, then build the app.

```sh
cargo install --locked cargo-about --version 0.9.3
git clone https://github.com/archhaze24/honeyamp
cd honeyamp
sh packaging/macos/bundle.sh
cp -R target/release/honeyamp.app /Applications/
```

To update the copy in `/Applications`, run `./packaging/macos/honeyamp-dev-build` from the repository root.
It pulls your current branch, builds the app, replaces the installed copy and reopens it.
See [Updating and testing on a Mac](../packaging/README.md#updating-and-testing-on-a-mac) for `~/Applications`,
testing before you install, or resetting your profile.
For terminal access, see the [optional link above](#macos).

### Linux

Linux support is [experimental](linux.md). Upgrading from 0.4.0? Quit honeyamp and
[back up your profile](#where-honeyamp-keeps-its-files) before installing.

The [latest release](https://github.com/archhaze24/honeyamp/releases/latest) has packages for x86_64 and arm64
(also called aarch64). You need a Vulkan driver, which Mesa provides for most graphics cards. The `.deb`, `.rpm` and
`.tar.gz` packages also need glibc 2.35 or newer, available on Ubuntu 22.04, Debian 12 and Fedora 36 or later.

- **Flatpak:** choose the `.flatpak` file matching the output of `uname -m`. In the download folder, with only one matching
  file, run the following commands. Flatpak may download the Freedesktop runtime on the first install.

  ```sh
  flatpak install --user ./honeyamp-*-linux-"$(uname -m)".flatpak
  flatpak run io.github.archhaze24.honeyamp
  ```

  Choose your music folder in the app. If changes to the folder do not appear, run `:rescan-library`.
  To update, install the new file the same way.
- **Debian and Ubuntu:** `sudo apt install ./honeyamp_*_amd64.deb` (`arm64` on ARM).
- **Fedora:** `sudo dnf install ./honeyamp-*.x86_64.rpm` (`aarch64` on ARM).
- **Arch Linux (x86_64):** download the `.pkg.tar.zst` from the release. In the download folder, run
  `sudo pacman -U ./honeyamp-bin-0.5.0-1-x86_64.pkg.tar.zst`, adjusting the filename for your version.
  To update, run the same command with the new file. You can also [build the package locally](../packaging/README.md#arch-linux).
  If you previously used the archive, check `type -a honeyamp`. Move the old `~/.local/bin/honeyamp` out of
  your `PATH` so the application menu also launches `/usr/bin/honeyamp`.
- **Other systems:** the `.tar.gz` is laid out like `/usr/local`, with `bin/` and `share/`. To install it for your
  user, put `~/.local/bin` on your `PATH`. Install `shared-mime-info` and `desktop-file-utils` to register
  plugin packages with your file manager. Start in a folder containing only the new archive.

  ```sh
  tar -xzf honeyamp-*-linux-"$(uname -m)".tar.gz
  mkdir -p ~/.local
  cp -r honeyamp-*-linux-"$(uname -m)"/bin honeyamp-*-linux-"$(uname -m)"/share ~/.local/
  if test -f ~/.local/share/mime/packages/io.github.archhaze24.honeyamp.xml; then
    update-mime-database ~/.local/share/mime
    update-desktop-database ~/.local/share/applications
  fi
  ```

Each package installs the desktop entry and icons. Wayland uses the entry for
[global hotkeys](linux.md#global-hotkeys).

To review a `.hamp` plugin before installing it, choose **Open with → honeyamp** in your file manager
or use [Settings → Plugins → Install from file…](plugins.md#open-a-plugin).

#### Nix

Nix provides Rust. To try honeyamp with the version pinned in the repository, run

```sh
nix --extra-experimental-features 'nix-command flakes' run github:archhaze24/honeyamp
```

Replace `run` with `profile add` to install it. If you already have flakes enabled, you can omit
`--extra-experimental-features 'nix-command flakes'`.

Prefer `nix-build`? It uses Rust from your nixpkgs channel. Check the version with
`nix-instantiate --eval -E '(import <nixpkgs> {}).rustc.version'`.
If it's below 1.100, use `nix run` as shown above. Otherwise, install [Git](https://git-scm.com/install/) and run

```sh
git clone https://github.com/archhaze24/honeyamp
cd honeyamp
nix-build
./result/bin/honeyamp
```

To install it in your profile, run `nix-env -if .` in the same folder. On NixOS you can instead add
`(pkgs.callPackage /path/to/the/clone/package.nix { })` to `environment.systemPackages`.

#### Building on Linux

You need [Rust 1.100 or newer](#rust-for-source-builds), Git and CMake.
Install Clang, pkg-config and the development files for ALSA, Wayland, X11, XCB, xkbcommon, Fontconfig and FreeType.
The desktop launcher also uses shared-mime-info and desktop-file-utils. On Debian or Ubuntu, run

```sh
sudo apt install git cmake clang pkg-config libasound2-dev libwayland-dev libxkbcommon-dev libxkbcommon-x11-dev \
  libx11-xcb-dev libxcb1-dev libfontconfig-dev libfreetype-dev shared-mime-info desktop-file-utils
```

Build and install honeyamp for your user account.

```sh
git clone https://github.com/archhaze24/honeyamp
cd honeyamp
cargo build --release --locked -p honeyamp
install -Dm755 target/release/honeyamp ~/.local/bin/honeyamp
install -Dm644 packaging/linux/io.github.archhaze24.honeyamp.desktop ~/.local/share/applications/io.github.archhaze24.honeyamp.desktop
install -Dm644 packaging/linux/io.github.archhaze24.honeyamp.xml -t ~/.local/share/mime/packages
mkdir -p ~/.local/share/icons
cp -r packaging/linux/icons/hicolor ~/.local/share/icons/
update-mime-database ~/.local/share/mime
update-desktop-database ~/.local/share/applications
```

Run `command -v honeyamp`. If it doesn't point to `~/.local/bin/honeyamp`, add
`export PATH="$HOME/.local/bin:$PATH"` to `~/.profile` on Debian or Ubuntu, then sign out and back in.
Quit any other copy of honeyamp before starting this one.

`sh packaging/linux/package.sh` builds the `.deb`, `.rpm` and `.tar.gz` instead: see
[packaging/README.md](../packaging/README.md).

### Windows

Use Windows 10 (version 1703 or later) or Windows 11 on an x64 PC.
[Windows support](windows.md) is experimental. Choose one installation method.

- **Installer**. Run `honeyamp-<version>-windows-x86_64-setup.exe`
  from the [release](https://github.com/archhaze24/honeyamp/releases/latest). Choose the folder and
  whether to add a desktop shortcut. Select **Install**, then open honeyamp from the Start menu.
  You don't need administrator rights. [Updates](windows.md#installation) keep your folder.
- **Zip**. Extract `honeyamp-<version>-windows-x86_64.zip` from the
  same release into its own folder and open `honeyamp.exe`. To run `honeyamp` in a terminal,
  add the folder to your `PATH`.

The downloads are unsigned. If SmartScreen warns you, check that the file came from the
[honeyamp releases page](https://github.com/archhaze24/honeyamp/releases) before you decide whether to run it.

If you use [Scoop](https://scoop.sh), these commands add the Start menu shortcut and the
`honeyamp` command for you.

```powershell
scoop bucket add archhaze24 https://github.com/archhaze24/scoop-bucket
scoop install honeyamp
```

See [updating or removing any Windows copy](windows.md#installation).

#### Building on Windows

Install [Git for Windows](https://git-scm.com/install/windows), [CMake](https://cmake.org/download/) and
[Rust 1.100 or newer](#rust-for-source-builds). Accept the Visual Studio C++ build tools when `rustup` offers them.
If there is no prompt, install [Build Tools for Visual Studio](https://visualstudio.microsoft.com/visual-cpp-build-tools/)
with **Desktop development with C++**. For an existing installation, open Visual Studio Installer and choose **Modify** to check this option.
Open a new PowerShell window and run

```powershell
git clone https://github.com/archhaze24/honeyamp
cd honeyamp
cargo build --release --locked -p honeyamp
```

Run `target\release\honeyamp.exe`.

### Rust for source builds

[Install Rust with rustup](https://rustup.rs). It includes Cargo, the build tool.
Check `rustc --version` in a new terminal. If it's below 1.100, run `rustup update stable` and check again.
To use the updated compiler in this checkout only, run `rustup override set stable` after `cd honeyamp`.

### Development builds

Official releases before 1.0 show `early` in the title bar because honeyamp is still in early development.
Copies compiled from this repository, including the Nix installation above, show `dev` at any version.
If the build includes a short Git commit ID, hover over the badge, open About with `:about`, or run `honeyamp --version`
to see which revision of the code you are running.

### Check for updates

When a newer version is available, click the colored `update` button in the title bar to open its page in your browser.
You can also open **⋯ → About honeyamp** or type `:about` and press Enter.

In About, press `j` to select **Check for updates**, then Enter. The selection stays on the button while it says
**Checking for updates…**. If **Open release** appears below it, press `j` once more and Enter. Otherwise,
the message below the button tells you if you're up to date or need to try again later.

**Open release** shows the version number. If it is already listed when you open About, press `j`, `j`, Enter.
[Install the update](#install) the same way you installed honeyamp. The player never installs it for you.

On the network screen in setup, **Check for updates daily** starts checked when you allow network access.
Clear it before finishing setup to skip the checks. You can change this later in **Settings → Network**.
With daily checks on, honeyamp asks GitHub for the latest stable version at most once every 24 hours.
Network access must be on. Data Saver pauses daily checks.
To keep update checks on without looking up track details or artist photos, open
**Settings → Plugins → Installed** and disable **LRCLIB** and **Artist Pictures** under **Built in**.

With network access on, run `:check-updates` or select **Check for updates** in About.
Both work with daily checks off or Data Saver on. GitHub receives the player's base version and no library data.
A [development build](#development-builds) compares its base version.
For example, `0.5.0-dev` offers `0.6.0` when available and ignores `0.5.0`.

## First start

Start honeyamp from the application menu or run `honeyamp`. Use Tab to move between controls and Enter
to select one. Press `g` to open the language list. To search it, press `/` and type a name or language
code. Use the arrows and press Enter to choose a language. Esc closes the list.

On both setup screens, `?` lists shortcuts and `:` opens the [command palette](commands.md).
Press Esc to return to the same control. If you searched for a shortcut, the first Esc clears the search.
In the language search field, `?` and `:` enter text. Close the list first to use them as shortcuts.

### Play local music offline

Choose **Add music folder…** and select one or more folders. Each change saves immediately and starts
a scan. Removing a folder leaves your files on disk.

**Build caches automatically** is checked on first start. After setup, honeyamp prepares
[waveforms and covers](library.md#the-cache) in the background. If you grant network access to the lyrics service LRCLIB
or Artist Pictures, the plugin checks the whole library on startup, then only changed albums. Clear the checkbox
to wait until you play or browse. **Skip setup** leaves automatic builds off.

After adding a folder, press Enter on **Continue**. Leave **Allow network access** off.
Press ↓, then Enter on **Open library**. Use the arrows to select an album and Shift+Enter to play it.
To start with a particular track, press Enter to open the album, ↓ to reach the tracks, then Enter
on the track you want. Esc closes the album. Space pauses or resumes playback.

With the mouse, click an album once to open its tracks or double-click it to play.

### Connect a music service

After an upgrade from 0.4.0, turn on **Allow network access** and choose **Open library**.
If you finished setup offline, turn on **Settings → Network → Network access**.
Open **Settings → Plugins → Find plugins**. If the list is empty, [connect a plugin catalog](plugins.md#connect-a-plugin-catalog).
Then [install the plugin](#install-a-music-service-plugin).

On a fresh installation, choose **Music services** during setup. You can leave the folder list empty. Turn on **Allow network access**,
then choose **Connect catalog** to load the official plugin list from GitHub. For a different catalog,
[check the publisher's URL and key](plugins.md#connect-a-plugin-catalog) and choose **Use another catalog…**.
The other catalog receives a request only after **Trust and connect**.

On the second setup screen, choose whether to allow lyrics, artist photos and [daily update checks](#check-for-updates).
**Open library**, **Connect catalog** and **Use another catalog…** save your network choices.
Finishing offline turns off network access. Previously approved plugins keep their permissions unless
you clear their checkboxes. Canceling the catalog form or a failed download leaves saved permissions in place. **Skip setup** keeps your language and folders and opens the library offline.

#### Install a music service plugin

Choose a plugin and select **Download and review** to [check its type and permissions](plugins.md#check-a-plugin-before-installing).
For example, [Yandex Music](https://github.com/archhaze24/honeyamp-plugins/tree/main/plugins/yandex-music)
offers guest browsing. To play full tracks in honeyamp, sign in with a Client ID from
[a developer registration with Music access](https://github.com/archhaze24/honeyamp-plugins/tree/main/plugins/yandex-music#check-a-yandex-music-account).
[Spotify](https://github.com/archhaze24/honeyamp-plugins/tree/main/plugins/spotify) needs Premium, a developer registration and a
[separate playback device or app](https://github.com/archhaze24/honeyamp-plugins/tree/main/plugins/spotify#play-on-spotify-connect).

Check the label next to the version. **Install** becomes available after five seconds for a **Sandboxed**
plugin or ten seconds for an **External** plugin. Sandboxed plugins can only use the data and features
honeyamp gives them. External plugins run with all your permissions on this computer.
Only install them if you trust the author.

**Allow and enable** is checked by default. Choose **Install** to open the [plugin page](plugins.md#open-a-plugin).
If you cleared the checkbox, choose **Enable** when you're ready.
Sign in if needed, then choose **Open service**. Click the magnifying glass, type a track name
and press Enter to see [search results](search.md). Select a track and press Enter to play it. Change the plugin's settings under
**Settings → Plugins → Installed**. To return to your own music, type `:source`, choose **Local library**
and, if you have a saved queue, run `:resume-library` to play it.

### Change setup choices

To try again, open **Settings → General → Reopen setup…**. Use Command+, on macOS or Ctrl+, on Windows and Linux.
On a return visit, **Close** keeps the language and network choices you had before reopening setup.

When you [upgrade from 0.4.0](configuration.md#upgrading-honeyamp), you only get the permissions step.
To stay offline, leave **Allow network access** off and choose **Open library**.

To add more folders, choose **⋯ → Add music folder…**. You can also type
`:` in the main window to open the [command palette](commands.md) and enter

```text
library-add ~/Music
```

Replace `~/Music` with the path to your music folder and press Enter. Spaces in the path need no quotes in the
palette. On Windows, for example, enter `library-add C:\Users\you\My Music`. On macOS you can also use
File > Add Music Folder.

You can follow the scan in setup or in the player bar. Albums appear as the player reads files. See [The library](library.md) for what belongs in your music folders.

To try the controls without changing your library, quit honeyamp and run [`honeyamp --demo`](cli.md#command-line).
For Flatpak, run `flatpak run io.github.archhaze24.honeyamp --demo`. Playback is silent.

## The first keys

| Key | What it does |
|---|---|
| `h` `j` `k` `l` or the arrows | Move in the grid |
| Enter | Open the album. On a track, start playback there. |
| `p` | Play the whole selected album |
| Shift+Enter | Play the selected album or all albums in the selected artist, year or genre |
| Space | Play or pause |
| `]` `[` | Next and previous track |
| `/` | Filter the current tab or search the service catalog |
| Command+Shift+F (macOS), Alt+Shift+F (Windows and Linux by default) | Search your whole library or the selected service, like the magnifying glass |
| Option+Space (macOS), Ctrl+Alt+Space (Windows and Linux) | Open or close search from any application |
| `:` | The command palette |
| `?` | All keys |

By default, music keeps playing when you close the window. To change this, turn on
**Settings → General → Quit when closing the main window**. On macOS, Command+W always keeps the music playing.
To quit directly, press Command+Q on macOS or Control+Q on
Linux and Windows. You can also quit from the menu bar or system tray, or run `honeyamp quit`.
See [Keyboard](keyboard.md) for all shortcuts.

## Where honeyamp keeps its files

| What | macOS | Linux | Windows |
|---|---|---|---|
| Config file | `~/.config/honeyamp/config.toml` | `~/.config/honeyamp/config.toml` | `%USERPROFILE%\.config\honeyamp\config.toml` |
| Your data: play history, lyric offsets, the queue, settings, window place | `~/Library/Application Support/honeyamp/` | `~/.local/share/honeyamp/` | `%APPDATA%\honeyamp\` |
| Cache: the library index, covers, waveforms | `~/Library/Caches/honeyamp/` | `~/.cache/honeyamp/` | `%LOCALAPPDATA%\honeyamp\` |

On every system the config file honours `$XDG_CONFIG_HOME` when it is set. On Linux the data and cache folders
follow `$XDG_DATA_HOME` and `$XDG_CACHE_HOME`.

[Flatpak](https://docs.flatpak.org/en/latest/conventions.html) keeps a separate profile in
`~/.var/app/io.github.archhaze24.honeyamp/`. Back up `config/honeyamp/config.toml` and `data/honeyamp/`
inside that folder. To keep this profile, update through Flatpak. To switch to a system package,
quit honeyamp, move any existing Linux profile to a separate backup folder and copy the Flatpak backups
to the Linux locations above before first launch. If a folder path only worked inside Flatpak, [add the music folder](library.md#folders)
again from its location on your system.

Save any [crash reports](commands.md#crash-reports) you need before deleting the cache.
Honeyamp rebuilds the library index, covers and waveforms as it needs them. To rebuild them all
in the background, run [`:build-caches`](library.md#the-cache). Keep the data folder if you
reinstall. Scanning the music folders cannot restore your play history or lyric offsets.

Your data is an SQLite database. Do not sync the data folder between computers (with Syncthing, Dropbox, iCloud
Drive and the like) while honeyamp runs on more than one of them: copies written at the same time can conflict or
corrupt the database. Copying it to a computer where honeyamp is not running is fine.

For ongoing [listening history sync](playback.md#sync-listening-history), share a music folder instead.
A copy of the database replaces everything: plays made on the other computer since the last copy are lost. To keep the plays of
both computers, merge instead:

1. Quit honeyamp on the other computer and copy its `user-data.sqlite` (in the data folder above) to this one, to
   a temporary location outside honeyamp's data folder, such as Downloads.
2. With honeyamp running here, type `:merge-data <PATH>` in its window (`:` opens the
   [command line](commands.md)), or run `honeyamp cmd merge-data <PATH>` in a terminal, where `<PATH>` is the copied
   file, e.g. `~/Downloads/user-data.sqlite`. It answers with what it merged; a file that is not honeyamp's data, or
   comes from a newer version, is refused and nothing changes.

Plays from both are kept, each counted once, so merging the same copy twice changes nothing; lyric offsets and the
lyrics visualization take the newer value. Settings in `config.toml`, volume, the window, the
queue and the other settings of this computer stay as they are. To bring both computers up to date, merge in each
direction.

honeyamp creates the config file when you save a setting, add a folder or run `:open-config`.
`honeyamp default-config` prints the default file with every setting explained.
See [Configuration](configuration.md).
