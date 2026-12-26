# First launch

[Journeys](README.md) · [Routes](routes.md) · [Keys](keys.md) · [Commands](commands.md) · [Motion](motion.md) · [Guide](guide.md)

Installation, setup, permissions and the first track.

[Open the map](start.canvas)

### A01

**First launch**

**Start** Application menu or terminal.

**Event** The user starts the player for the first time without a configured profile.

**Response** The welcome screen appears. A glow builds behind the icon and the setup wizard opens.

**Check** Starting again with a configured profile opens the library.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/getting-started.md#first-start) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/welcome/view.rs#L629) · [Route 01](routes.md#route-01)

- GIF · [The setup wizard opens and the logo starts to glow](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-intro-open.gif)
- GIF · [The logo brightens and dims over eight seconds](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-intro-glow.gif)
- GIF · [Setup advances to music folders and returns to the welcome screen](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-intro-library.gif)

### A02

**Choose a language**

`g → / → ↑ ↓ → Enter`

**Start** Welcome screen.

**Event** The user filters languages by code or name and confirms a choice.

**Response** The language changes immediately. With no matches, the arrow keys, Enter and Tab keep focus in the search field.

**Check** Backspace edits the query even with no matches. Esc closes the list.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/getting-started.md#first-start) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/welcome.rs#L343) · [language](commands.md#language) · [Route 01](routes.md#route-01)

- GIF · [The language menu resizes as a search by code narrows the list](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-intro-language.gif)
- GIF · [The welcome message changes language without a restart](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-intro-preview.gif)

### A03

**Music folders**

**Start** Library step.

**Event** The user selects folders in the system dialog.

**Response** The player saves the paths and starts reading files in the background. The folder list updates.

**Check** The user can remove a folder, retry after an error or go back.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/getting-started.md#first-start) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/welcome.rs#L172) · [Files and history](files.md) · [Route 01](routes.md#route-01)

- GIF · [Setup advances to music folders and returns to the welcome screen](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-intro-library.gif)
- GIF · [Setup detects a folder added with library-add and shows scan progress](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-intro-added.gif)
- GIF · [Clicking the X removes a folder from the setup list](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-intro-drop.gif)
- GIF · [Focus moves to Continue and the step indicator advances](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-intro-network.gif)

### A04

**Network permissions**

**Start** After folder selection.

**Event** The user changes permissions for network access, lyrics and photos.

**Response** The switches update. Network access alone does not enable every request.

**Check** With network access off, permissions are unavailable. Esc goes back one step.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/getting-started.md#first-start) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/welcome.rs#L301) · [Settings](settings.md) · [Route 01](routes.md#route-01)

- GIF · [Focus moves to Continue and the step indicator advances](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-intro-network.gif)
- GIF · [The network switch enables or disables two permission controls](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-intro-grants.gif)
- GIF · [The main button changes text and width on the last step and back](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-intro-ready.gif)

### A05

**Enter the library**

**Start** Last page of the wizard.

**Event** The user confirms the final setup step.

**Response** The wizard closes. Covers appear in the grid as the player reads files.

**Check** Plugin settings let the user change permissions later.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/getting-started.md#first-start) · [Route 01](routes.md#route-01)

- GIF · [The main button changes text and width on the last step and back](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-intro-ready.gif)
- GIF · [Setup finishes and the library opens](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-intro-finish.gif)

### A06

**Skip setup**

**Start** Setup wizard.

**Event** The user skips the remaining steps.

**Response** The library opens with the selected folders and no new permissions. Typing `gs` immediately opens playlists.

**Check** Skipping grants no network permissions. The user can add music from the ⋯ menu.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/getting-started.md#first-start) · [Route 01](routes.md#route-01)

- GIF · [Focus moves to Skip and setup closes without granting permissions](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-intro-skip.gif)

### A07

**Empty library**

`:library-add`

**Start** Empty library.

**Event** The user adds a folder from the window menu or with a command.

**Response** A scan starts. The grid fills as the player finds supported files.

**Check** If no music appears, the user checks the folder and supported formats and scans again.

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

**Event** The user installs the Flatpak or extracts the archive.

**Response** The player starts from the application menu or terminal.

**Check** The player requires Vulkan. If Flatpak misses changes, the user runs `:rescan-library`.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/getting-started.md#linux) · [rescan-library](commands.md#rescan-library)

### A10

**Install on Windows**

**Start** Windows.

**Event** The user extracts the build and opens `honeyamp.exe`.

**Response** Windows starts the player from the selected folder.

**Check** Adding the folder to `PATH` lets the user launch the player by name from a terminal.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/getting-started.md#windows)

### A11

**Upgrade the app**

**Start** Before an upgrade.

**Event** The user quits the player, backs up configuration and data, then updates the app.

**Response** The first launch outside demo mode upgrades the database. Settings saved in the player override matching values in `config.toml`.

**Check** To roll back, the user quits the player and restores both backups together. The old version cannot open the upgraded database.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/getting-started.md#where-honeyamp-keeps-its-files) · [quit](commands.md#quit)

### A12

**Upgrade an existing profile**

**Start** Upgrade with an existing library.

**Event** The user answers the permission prompt if it appears.

**Response** The player shows network permissions without asking for the folder again. Skipping keeps the queue and volume.

**Check** Does the new choice persist after a restart? For Playlist Rules, the user updates in place, enables 1.2.0 and saves each smart playlist again. Removing the old package can erase rules.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/getting-started.md#where-honeyamp-keeps-its-files) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/welcome.rs#L555) · [Queue](queue.md)

### A13

**Demo mode**

`./honeyamp --demo (Linux)`

**Start** Terminal. An older library can be present.

**Event** Quit honeyamp and run the new build with `--demo`.

**Response** Sample albums play silently in a temporary profile. The demo leaves the existing database and settings untouched.

**Check** Quit the demo. The old version can still open the library without any demo tracks.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/cli.md#command-line) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-core/src/paths.rs#L25) · [Library](library.md)
