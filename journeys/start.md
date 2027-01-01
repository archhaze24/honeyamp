# First launch

[Journeys](README.md) · [Routes](routes.md) · [Keys](keys.md) · [Commands](commands.md) · [Motion](motion.md) · [Guide](guide.md)

Installation, setup, permissions and the first track.

[Open the map](start.canvas)

### A01

**First launch**

**Start** First launch. Tab moves, Enter selects.

**Event** Start honeyamp with a new profile.

**Response** Setup fades in with Add music folder selected. The glow above the logo fades smoothly into the header. Press : for commands or ? for shortcuts.

**Check** Check the glow during entry, scrolling and a quick step back. Tab reaches Build caches automatically, checked by default.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/getting-started.md#first-start) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/welcome/view.rs#L934) · [Search and commands](search.md) · [Route 01](routes.md#route-01) · [Route 17](routes.md#route-17)

- GIF · [The setup wizard opens and the logo starts to glow](https://raw.githubusercontent.com/archhaze24/honeyamp-media/65d6c5e513566d6ee189b688f12a5935db04f8db/clips/settings-intro-open.gif)
- GIF · [The logo brightens and dims over eight seconds](https://raw.githubusercontent.com/archhaze24/honeyamp-media/65d6c5e513566d6ee189b688f12a5935db04f8db/clips/settings-intro-glow.gif)
- GIF · [Open commands and shortcut help during setup. Esc returns to Add music folder.](https://raw.githubusercontent.com/archhaze24/honeyamp-media/01e3c67543b390637441efaaa11386b7edfd69bd/clips/settings-intro-shortcuts.gif)

### A02

**Choose a language**

`g → / → ↑ ↓ → Enter`

**Start** Either step of setup.

**Event** Open Language with `g`. Hold `/`, release it and type a name or language code.

**Response** The search starts empty. Enter previews the language. Esc closes the list.

**Check** Scroll past the highlighted language. Tab shows it again. Type : or ? in the search field. They enter text. With no matches, Enter and Tab stay in the field. Esc closes the list.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/getting-started.md#first-start) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/welcome.rs#L588) · [language](commands.md#language) · [Route 01](routes.md#route-01)

- GIF · [The language menu resizes as a search by code narrows the list](https://raw.githubusercontent.com/archhaze24/honeyamp-media/f7d865d757e111ccd88cd4d7195d1ba9a0aef66e/clips/settings-intro-language.gif)
- GIF · [The welcome message changes language without a restart](https://raw.githubusercontent.com/archhaze24/honeyamp-media/f7d865d757e111ccd88cd4d7195d1ba9a0aef66e/clips/settings-intro-preview.gif)

### A03

**Music folders**

**Start** First step.

**Event** Choose Add music folder and pick one or more folders.

**Response** Adding a folder starts a scan, reveals the last row and selects Continue. Press ↑ and Enter to toggle automatic builds.

**Check** Cancel keeps the list. Removing a folder leaves files on disk. Pick a folder with the mouse, then press Enter. Continue opens the network step with a visible keyboard outline.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/getting-started.md#play-local-music-offline) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/welcome.rs#L360) · [Files and history](files.md) · [Route 01](routes.md#route-01)

- GIF · [Picking two music folders brings up the folder list and starts a scan](https://raw.githubusercontent.com/archhaze24/honeyamp-media/f7d865d757e111ccd88cd4d7195d1ba9a0aef66e/clips/settings-intro-library.gif)
- GIF · [Adding a third folder expands the list and moves focus to Continue](https://raw.githubusercontent.com/archhaze24/honeyamp-media/f7d865d757e111ccd88cd4d7195d1ba9a0aef66e/clips/settings-intro-added.gif)
- GIF · [Clicking the X removes a folder from the setup list](https://raw.githubusercontent.com/archhaze24/honeyamp-media/f7d865d757e111ccd88cd4d7195d1ba9a0aef66e/clips/settings-intro-drop.gif)
- GIF · [Focus moves to Continue and the step indicator advances](https://raw.githubusercontent.com/archhaze24/honeyamp-media/f7d865d757e111ccd88cd4d7195d1ba9a0aef66e/clips/settings-intro-network.gif)

### A04

**Network permissions**

**Start** Second step. Network access starts off.

**Event** Choose whether to allow network access.

**Response** Allow network access. The daily update check starts checked. Lyrics and photos each need permission. Check that LRCLIB mentions songs saved offline. Nothing connects yet.

**Check** Turn checks off. Go back and return. The choice stays off. Try :network on. It leaves setup alone. A later refusal elsewhere wins. Both catalog options save your choices.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/getting-started.md#first-start) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/welcome.rs#L498) · [Settings](settings.md) · [Plugins](plugins.md) · [Window and focus](window.md) · [Route 01](routes.md#route-01) · [Route 17](routes.md#route-17)

- GIF · [Focus moves to Continue and the step indicator advances](https://raw.githubusercontent.com/archhaze24/honeyamp-media/f7d865d757e111ccd88cd4d7195d1ba9a0aef66e/clips/settings-intro-network.gif)
- GIF · [The network switch enables or disables two permission controls](https://raw.githubusercontent.com/archhaze24/honeyamp-media/f7d865d757e111ccd88cd4d7195d1ba9a0aef66e/clips/settings-intro-grants.gif)
- GIF · [Esc returns to the folders and Continue changes to Open library on the next step](https://raw.githubusercontent.com/archhaze24/honeyamp-media/f7d865d757e111ccd88cd4d7195d1ba9a0aef66e/clips/settings-intro-ready.gif)

### A05

**Enter the library**

**Start** Network step after Continue.

**Event** Choose Open library.

**Response** Setup closes. Albums appear as the player reads files. With automatic builds on, the player prepares missing items after the scan.

**Check** Change daily checks in Settings → Network. For lyrics or photos, open Plugins, choose Installed and select LRCLIB or Artist Pictures under Built in.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/getting-started.md#first-start) · [Settings](settings.md) · [Plugins](plugins.md) · [Files and history](files.md) · [Route 01](routes.md#route-01)

- GIF · [Esc returns to the folders and Continue changes to Open library on the next step](https://raw.githubusercontent.com/archhaze24/honeyamp-media/f7d865d757e111ccd88cd4d7195d1ba9a0aef66e/clips/settings-intro-ready.gif)
- GIF · [Setup finishes and the library opens](https://raw.githubusercontent.com/archhaze24/honeyamp-media/cc292e6a3a2b8c883e74907383b0e3f24d88a1f7/clips/settings-intro-finish.gif)

### A06

**Skip setup**

**Start** Either step on first launch.

**Event** Choose Skip setup.

**Response** The library opens with your language and folders. Network access, update checks and automatic cache builds stay off.

**Check** Trying a switch before skipping grants no access. If config.toml needs repair, fix it and restart. Turning on a lyrics plugin cannot finish setup for you.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/getting-started.md#first-start) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/setup.rs#L454) · [Route 01](routes.md#route-01)

- GIF · [Focus moves to Skip and setup closes without granting permissions](https://raw.githubusercontent.com/archhaze24/honeyamp-media/65d6c5e513566d6ee189b688f12a5935db04f8db/clips/settings-intro-skip.gif)

### A07

**Empty library**

`:library-add ~/Music`

**Start** Empty library.

**Event** Choose Add music folder or run :library-add with a path.

**Response** A scan starts and albums appear.

**Check** If the grid stays empty, check the folder and supported formats, then rescan.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/getting-started.md#first-start) · [library-add](commands.md#library-add) · [Files and history](files.md) · [Route 01](routes.md#route-01) · [Route 16](routes.md#route-16)

- GIF · [Running library-add fills the empty library with six sample albums](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-first-albums.gif)

### A08

**Install on macOS**

**Start** macOS.

**Event** The user installs the player with Homebrew or copies it from a DMG.

**Response** The player is ready to launch. The build depends on the processor.

**Check** macOS may require permission to open a downloaded app.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/getting-started.md#macos)

### A09

**Install on Linux**

**Start** Linux.

**Event** Install a package, use Nix or unpack the archive. On Arch Linux x86_64, use `pacman -U` with the release's `.pkg.tar.zst`.

**Response** Start honeyamp from the application menu or terminal. Version 0.5.0 can open `.hamp` plugins.

**Check** The player requires Vulkan. On Sway, hold Shift during launch. The window stays open and search accepts uppercase letters. If Flatpak misses changes, run `:rescan-library`.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/getting-started.md#linux) · [rescan-library](commands.md#rescan-library)

### A10

**Install on Windows**

**Start** Windows on x64.

**Event** Choose a folder in setup and click Install, use Scoop or extract the zip.

**Response** Setup adds a Start menu shortcut. The desktop shortcut is optional. Updates keep your shortcuts and restore a missing Start menu shortcut.

**Check** Close any files in use and retry. Cancel keeps the old copy and shortcuts.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/getting-started.md#windows) · [Source](https://github.com/archhaze24/honeyamp/blob/main/packaging/windows/honeyamp.nsi#L66)

### A11

**Upgrade the app**

**Start** Before an upgrade.

**Event** The user quits the player, backs up configuration and data, then updates the app.

**Response** First launch outside demo mode upgrades the database. Saved preferences override the same settings in config.toml. If either has network access off, it stays off.

**Check** To roll back, quit and restore both backups. If there was no config file, move the new one aside. The old version can't read the upgraded database.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#upgrading-honeyamp) · [quit](commands.md#quit)

### A12

**Upgrade an existing profile**

`a · u · Enter · Esc`

**Start** Back up your profile. Queue two tracks. Pause the second at 0:12 and quit.

**Event** Start with a profile from 0.5.0. Try an older profile separately.

**Response** Background tasks asks once about choices you have not made. Automatic cache builds start off. Daily update checks start on only with network access. Older profiles first ask about permissions.

**Check** Hold a for automatic builds or u for daily checks. Each press changes just one choice once. Enter saves. Esc declines the offers. Restart. Check both choices, the track, position and volume.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#upgrading-honeyamp) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/tasks.rs#L261) · [Settings](settings.md) · [Queue](queue.md) · [Files and history](files.md)

### A13

**Demo mode**

`./honeyamp --demo`

**Start** On Linux, open a terminal in the folder with the honeyamp executable.

**Event** Quit honeyamp and run the new build with `--demo`.

**Response** Sample albums play silently in a temporary profile. The demo leaves the existing database and settings untouched.

**Check** In the demo, type `:crash-logs` and press Enter. It opens a temporary folder. Quit and reopen your library. No demo tracks appear.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/cli.md#command-line) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-core/src/paths.rs#L25) · [Library](library.md)

- GIF · [In the silent demo, keyboard focus moves from the cover to two tracks. The album closes and reopens in the grid.](https://raw.githubusercontent.com/archhaze24/honeyamp-media/543b96115070ac3cc6690302ec90d774f2db37d7/clips/demo-album.gif)

### A14

**Music services**

`↓ · Enter`

**Start** First step.

**Event** Select Music services without adding a folder.

**Response** The second step names GitHub and offers another catalog.

**Check** Turn on network access, then choose Connect catalog. Only then does honeyamp request the list. Find plugins opens without installing anything.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/getting-started.md#connect-a-music-service) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/preferences.rs#L87) · [Plugins](plugins.md) · [Route 17](routes.md#route-17)

- GIF · [Music services leads to network consent and Connect catalog without adding a folder](https://raw.githubusercontent.com/archhaze24/honeyamp-media/f7d865d757e111ccd88cd4d7195d1ba9a0aef66e/clips/settings-intro-services.gif)

### A15

**Uninstall on Windows**

**Start** Installed with the setup file.

**Event** Quit from the tray, then uninstall honeyamp under Apps in Windows Settings.

**Response** Setup removes this copy, its shortcuts and its login item. Cancel leaves it installed.

**Check** Close open files and retry. Music, settings and the queue stay. Choose the desktop shortcut and login again if needed.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/windows.md#installation) · [Source](https://github.com/archhaze24/honeyamp/blob/main/packaging/windows/honeyamp.nsi#L371)
