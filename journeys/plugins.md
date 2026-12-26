# Plugins

[Journeys](README.md) · [Routes](routes.md) · [Keys](keys.md) · [Commands](commands.md) · [Motion](motion.md) · [Guide](guide.md)

Catalogs, permissions, installation, updates, rollback and plugin actions.

[Open the map](plugins.canvas)

### P01

**Open Plugins**

`j k · ↑ ↓`

**Start** Settings sections.

**Event** The user chooses Plugins in settings.

**Response** Installed appears first. Returning within the same settings session restores the selected tab.

**Check** Does the tab stay selected when the user presses h to move from the list to the sections and then returns?

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#plugin-settings) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/rows.rs#L608) · [settings](commands.md#settings) · [Settings](settings.md) · [Route 10](routes.md#route-10)

### P02

**Open the catalog**

`]`

**Start** Plugins.

**Event** Press ] on Installed or finish setup through Music services.

**Response** The tab highlight slides to Catalog. Each release shows a name, version, ID and domain.

**Check** Clear a search to see tabs. Press [ to return to Installed. A gamepad hides key hints.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#plugin-settings) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/view.rs#L815) · [Route 10](routes.md#route-10) · [Route 17](routes.md#route-17)

- GIF · [The selection wraps around the plugin tabs](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-tabs.gif)

### P03

**View catalog sources**

`]`

**Start** Plugin catalog.

**Event** The user presses ] in the catalog.

**Response** Sources opens with the button to add a source at the top.

**Check** [ returns to the catalog and l moves focus to the rows.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#plugin-settings) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings.rs#L975)

- GIF · [The selection wraps around the plugin tabs](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-tabs.gif)

### P04

**Return to installed plugins**

`]`

**Start** Catalog sources.

**Event** The user presses ] in the sources list.

**Response** Installed packages reappear. Focus stays in the list if it has items.

**Check** Clicking leaves focus on the section. Switching by key from a list keeps focus in a nonempty list.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#plugin-settings) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings.rs#L1392)

- GIF · [The selection wraps around the plugin tabs](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-tabs.gif)

### P05

**Search plugins**

`/`

**Start** Settings sections.

**Event** The user searches settings by name, ID, author or source address.

**Response** Matching packages, fields, sources and cached versions appear. The tabs disappear.

**Check** Search by author, disable a music source and press Esc. The original plugin stays selected even if the rows above it change.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#plugin-settings) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/rows.rs#L608)

- GIF · [Searching for Echo finds the sample package and its setting](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-plugin-search.gif)

### P06

**Review LRCLIB access**

`Enter · p`

**Start** Installed plugins.

**Event** The user presses p on LRCLIB.

**Response** The dialog lists the track data sent with a lyrics request. Cancel has focus.

**Check** The LRCLIB settings page opens the same permission. Esc keeps the previous choice.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#network) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings.rs#L713) · [Route 07](routes.md#route-07)

- GIF · [LRCLIB and Artist Pictures permissions open without granting access](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-permission.gif)
- GIF · [An offline profile grants LRCLIB access and r revokes it](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-builtin.gif)

### P07

**Change LRCLIB access**

`→ then Enter`

**Start** LRCLIB permission dialog.

**Event** The user confirms granting or revoking LRCLIB permission.

**Response** The dialog closes and the switch slides over 180 ms. The permission applies to this device.

**Check** Blocking global network access prevents new requests. The user can revoke access by pressing r in the list and confirming.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#network) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/preferences.rs#L198) · [Lyrics and Now Playing](lyrics.md) · [Route 07](routes.md#route-07)

- GIF · [An offline profile grants LRCLIB access and r revokes it](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-builtin.gif)

### P08

**Review photo requests**

`Enter · p`

**Start** Installed plugins.

**Event** The user opens Artist Pictures permissions.

**Response** The dialog rises 9 px over 180 ms and lists the recipients of photo requests.

**Check** The Artist Pictures page opens the same setting. Esc preserves the permission.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#network) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/rows.rs#L608)

- GIF · [LRCLIB and Artist Pictures permissions open without granting access](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-permission.gif)

### P09

**Change photo access**

`→ then Enter`

**Start** Photo permission dialog.

**Event** The user confirms granting or revoking Artist Pictures permission.

**Response** The switch moves. Revoking permission leaves the cache on disk.

**Check** Requests also require network access and enabled photo display.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#network)

### P10

**Open an author's profile**

`a`

**Start** Installed plugins.

**Event** The user presses a on an installed package row.

**Response** If the package provides a link, the default browser opens the author's profile.

**Check** The package supplies author details. Without a link, the player stays open. After checking the profile, the user returns to the player.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#network) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings.rs#L975)

- GIF · [The shortcut hint for a follows the selected plugin author](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-author.gif)

### P11

**Connect the official catalog**

`Enter`

**Start** Network allowed.

**Event** Choose Connect catalog in setup or Connect official catalog in Settings.

**Response** The player checks the GitHub catalog signature with its built-in key and lists packages.

**Check** If verification fails, retry. A successful connection installs nothing.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#connect-a-plugin-catalog) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/catalog.rs#L259) · [First launch](start.md) · [Route 17](routes.md#route-17)

- GIF · [An offline catalog request fails and the list returns](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-catalog-error.gif)

### P12

**Add a source**

`Enter`

**Start** Sources or Music services.

**Event** Choose Add source or Use another catalog in setup.

**Response** The form opens with focus in the URL field. No catalog request starts yet.

**Check** Esc or Cancel discards the URL and key. Permissions saved by setup stay in effect.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#connect-a-plugin-catalog) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings.rs#L630) · [First launch](start.md) · [Route 17](routes.md#route-17)

- GIF · [Focus moves between source fields and an empty key triggers an error](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-source.gif)

### P13

**Enter a catalog URL**

`Enter`

**Start** New source form.

**Event** The user enters an HTTPS URL for a `.json` file without query parameters and presses Enter.

**Response** The outline moves to the Ed25519 public key field.

**Check** Tab cycles through the fields. The user verifies the key through an independent channel.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#connect-a-plugin-catalog) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/catalog.rs#L37) · [Route 17](routes.md#route-17)

- GIF · [Focus moves between source fields and an empty key triggers an error](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-source.gif)

### P14

**Enter a catalog key**

`Enter → Enter`

**Start** Catalog key field.

**Event** The user enters 64 hexadecimal digits and confirms the connection.

**Response** The form closes. The player fetches the catalog and signature in the background.

**Check** Invalid input or disabled networking keeps the form open. Signature errors appear in the list.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#connect-a-plugin-catalog) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings.rs#L811) · [Route 17](routes.md#route-17)

- GIF · [Focus moves between source fields and an empty key triggers an error](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-source.gif)

### P15

**Check a source for updates**

`Enter`

**Start** Catalog sources.

**Event** The user checks for updates.

**Response** The button stays in place. The package count updates and revoked versions stop working before optional names arrive.

**Check** An expired catalog blocks downloads. Missing or invalid signed names leave the catalog usable.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#connect-a-plugin-catalog) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/catalog.rs#L280)

### P16

**Review disconnection**

`Enter`

**Start** Catalog sources.

**Event** The user chooses to disconnect a source.

**Response** The dialog rises 9 px over 180 ms with focus on Cancel.

**Check** Esc closes the dialog without changes.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#connect-a-plugin-catalog) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings.rs#L713)

### P17

**Disconnect a source**

`→ then Enter`

**Start** Catalog disconnection dialog.

**Event** The user confirms disconnection.

**Response** The player disables plugins from this source and their dependents, even offline.

**Check** Reconnecting requires the original URL and key.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#connect-a-plugin-catalog)

### P18

**Download a package**

`Enter`

**Start** Plugin catalog.

**Event** The user selects a package or update in the catalog.

**Response** The player checks the signed release, file and platform before review. A failed transfer, wrong size, failed verification or incompatible build leaves the list open with a specific error.

**Check** The catalog shows one version per plugin. For installed plugins it only offers newer releases from the same source.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#connect-a-plugin-catalog) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/catalog.rs#L174) · [Route 10](routes.md#route-10) · [Route 17](routes.md#route-17)

### P19

**Search during download**

`/`

**Start** Plugin catalog.

**Event** The user presses / during a package download.

**Response** The user can keep typing. The download finishes without opening a review or showing an error over the search.

**Check** Select the package again to review it or retry the download. Moving to the sidebar also dismisses the pending review.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#connect-a-plugin-catalog) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/catalog.rs#L280) · [Settings](settings.md)

### P20

**Install from a file**

`Enter`

**Start** Installed plugins.

**Event** The user clicks the button to install from a file.

**Response** The system file picker opens for a single file.

**Check** Cancel returns to the list without installing anything.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#package-format-and-approval) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/plugins.rs#L728) · [Route 10](routes.md#route-10)

### P21

**Open a local package**

`Enter`

**Start** Package file picker.

**Event** The user double-clicks a `.hamp` file in the picker.

**Response** The player checks the format and platform, then shows the review card.

**Check** A different source, the installed version or an older version causes an error. Moving to another row may discard the response.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#package-format-and-approval) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/plugins.rs#L728) · [Route 10](routes.md#route-10)

- GIF · [Esc closes the local package review without installing the plugin](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/interrupt-package.gif)

### P22

**Drop a package**

`Drag and drop`

**Start** Main window.

**Event** The user drops a `.hamp` file onto an idle player window.

**Response** The player accepts the file even after keyboard input, clears search and shows the review card under Installed.

**Check** An open menu, dialog or busy player blocks drops. One file can wait during setup.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#package-format-and-approval) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/plugins.rs#L692)

- GIF · [After keyboard input, a drop from GTK opens a confirmation prompt](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/interrupt-drop.gif)

### P23

**Open a package at startup**

**Start** Desktop.

**Event** Launch honeyamp with a .hamp file.

**Response** The review waits for setup to close. A pending package takes priority over opening the catalog.

**Check** Finish or skip setup. Check that Cancel has focus. Esc leaves the package uninstalled.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#package-format-and-approval) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/plugins.rs#L692)

- GIF · [The Echo package checkbox clears before the countdown ends](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-package.gif)
- GIF · [Echo updates from a file after a countdown of five seconds](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-update.gif)

### P24

**Read package permissions**

`↑ ↓ · j k · Home · End`

**Start** Package review.

**Event** The user presses j to scroll a long permission list.

**Response** Each step scrolls 44 px. The review identifies native code and sites that accept background POST requests.

**Check** Check audio redirects separately. A plugin that can read sign-in values needs its own warning. Tab reaches the buttons.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#package-format-and-approval) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings.rs#L1143) · [Route 10](routes.md#route-10) · [Route 17](routes.md#route-17)

### P25

**Check a new package's author**

`Tab × 2 from Cancel → Enter`

**Start** Package review.

**Event** The user selects the author's name on a new package card.

**Response** The author profile opens. One Tab from Cancel reaches Install and the second reaches the author.

**Check** If `author_link` exists, which control has focus before Enter? On Install, Enter installs the package after the countdown.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#package-format-and-approval) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings.rs#L811)

### P26

**Install without access**

`← from Cancel · Space or Enter`

**Start** Package review.

**Event** The user clears Allow and enable.

**Response** The check mark and fill fade over 180 ms. The plugin stays disabled after installation.

**Check** Focus starts on Cancel. Space toggles the checkbox. From there, Tab reaches Cancel and another Tab reaches Install.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#package-format-and-approval) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/view/review.rs#L364) · [Route 10](routes.md#route-10)

- GIF · [The Echo package checkbox clears before the countdown ends](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-package.gif)

### P27

**Install a package**

`→ or Tab × 2, then Enter`

**Start** Package review.

**Event** The user confirms installation after five seconds.

**Response** The dialog closes and the package appears under Installed. Confirmation stays unavailable during the countdown.

**Check** The user presses → from Cancel or Tab twice from the checkbox. Enter during the countdown leaves the package uninstalled.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#package-format-and-approval) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/plugins.rs#L345) · [Route 10](routes.md#route-10) · [Route 17](routes.md#route-17)

- GIF · [Echo installs without permissions and its technical details expand](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-install.gif)

### P28

**Cancel installation**

`Esc · Enter on Cancel`

**Start** Package review.

**Event** The user presses Esc on the review card.

**Response** Nothing is installed. Local files reopen offline via Install from file… in Installed. A new review restarts the countdown and selects Allow and enable for new plugins.

**Check** For catalog packages, keep Settings open and network access on. Use Review package or Update to reopen the last download.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#connect-a-plugin-catalog) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings.rs#L975) · [Route 10](routes.md#route-10)

- GIF · [Esc closes the local package review without installing the plugin](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/interrupt-package.gif)

### P29

**View plugin details**

`Enter`

**Start** Installed plugins.

**Event** The user presses Enter on an installed package.

**Response** The card appears over 180 ms with focus on Close. Available actions depend on package state.

**Check** Actions use the selected language when available. Esc or Close returns without changing permissions.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#package-format-and-approval) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/plugins.rs#L166)

- GIF · [Echo installs without permissions and its technical details expand](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-install.gif)
- GIF · [The outline follows the expanding details and moves to the author](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-technical.gif)

### P30

**Expand technical details**

`Shift+Tab → Enter`

**Start** Plugin details.

**Event** The user expands technical details on the card.

**Response** The arrow rotates 90 degrees over 220 ms. The section shows ID, runtime, license and addresses.

**Check** Activating the control again collapses the section from its current height. Esc closes the card.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#package-format-and-approval) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/view/review.rs#L391)

- GIF · [Echo installs without permissions and its technical details expand](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-install.gif)
- GIF · [The outline follows the expanding details and moves to the author](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-technical.gif)

### P31

**Review permissions before enabling**

`Tab → Enter`

**Start** Plugin details.

**Event** The user clicks Enable on a disabled plugin's card.

**Response** Permissions replace the action list. Focus moves to Cancel.

**Check** Only disabled packages offer Enable. Esc restores focus to that button.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#package-format-and-approval) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings.rs#L811) · [Route 10](routes.md#route-10)

- GIF · [Confirming Echo activation reveals the provider picker](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-enable.gif)

### P32

**Enable a plugin**

`→ then Enter`

**Start** Enable confirmation.

**Event** The user chooses Allow and enable.

**Response** The player checks the version and dependencies. The indicator changes color and plugin commands become available.

**Check** The same row stays focused and in place as music sources appear above it. A changed package needs another review.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#package-format-and-approval) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/plugins.rs#L345) · [Route 10](routes.md#route-10)

- GIF · [Confirming Echo activation reveals the provider picker](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-enable.gif)

### P33

**Review dependent plugins**

`Tab to Disable → Enter`

**Start** Plugin details.

**Event** The user clicks Disable on an enabled plugin's card.

**Response** The player lists plugins that would lose a required provider.

**Check** Only enabled packages offer Disable. Esc returns to the card without changes.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#package-format-and-approval) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/plugins.rs#L264)

- GIF · [The provider list changes as Echo switches on and off](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-disable.gif)

### P34

**Disable a plugin**

`→ then Enter`

**Start** Disable confirmation.

**Event** The user confirms disabling the plugin.

**Response** The plugin and any plugins that require it turn off. Each loses its saved sign-in, app credentials and account cache.

**Check** Local replaces the service. Enabling restores it unless you chose another source. Sign in again to reload personal results.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#package-format-and-approval) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/plugins.rs#L345)

- GIF · [The provider list changes as Echo switches on and off](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-disable.gif)

### P35

**Review removal**

`Tab to Uninstall → Enter`

**Start** Plugin details.

**Event** The user chooses Uninstall on a plugin card.

**Response** A confirmation lists the data to be deleted. For Playlist Rules it explains how to preserve rules. Esc returns to Uninstall.

**Check** Does the dialog show the name, version and consequences of removal? Canceling keeps an enabled package active.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#package-format-and-approval) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/plugins.rs#L166)

- GIF · [Canceling removal returns to the installed package](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-remove.gif)

### P36

**Remove a package**

`→ then Enter`

**Start** Removal confirmation.

**Event** The user confirms removal.

**Response** The player removes both package versions, settings and data. Playlist Rules loses any rules still awaiting migration.

**Check** The user reinstalls the package after migrating only one of two playlists. Only migrated rules return. Both song lists remain.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#package-format-and-approval) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/plugins.rs#L345)

### P37

**Transfer an account**

`Enter · Space`

**Start** Package review.

**Event** The user reviews a catalog update for an enabled native or Wasm plugin.

**Response** Compatible updates keep access by default. A Wasm plugin with OAuth can also keep its account when adding only audio redirects. Check the box yourself.

**Check** Clear the box to drop access. A changed sign-in form or new permission to read saved values prevents automatic transfer.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#updating-a-plugin-with-a-saved-account) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/plugins.rs#L220)

### P38

**Update a package**

`Tab to Update → Enter`

**Start** Press Enter on a catalog update (P18) or open a newer file (P20).

**Event** The user clicks Update after the five-second countdown.

**Response** Eligible updates can keep the account. Updating a web sign-in form from a file requires signing in again. Queue order, covers and saved plugin data stay intact.

**Check** Esc before confirmation keeps the old version. With Playlist Rules 1.2.0, save one older smart playlist. Add a song matching its rules and run :rescan-library. Only the saved playlist should gain the song.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#updating-a-plugin-with-a-saved-account)

- GIF · [Echo updates from a file after a countdown of five seconds](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-update.gif)

### P39

**Review a rollback**

`Tab to Restore previous version → Enter`

**Start** Plugin details.

**Event** The user chooses to restore the previous version.

**Response** The dialog shows the current and previous versions. Revoked versions cannot be restored.

**Check** The button requires an available previous version. Does catalog revocation block rollback? Esc cancels.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#updating-a-plugin-with-a-saved-account) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/plugins.rs#L166)

- GIF · [The rollback prompt shows the version, closes and reopens for confirmation](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-rollback.gif)

### P40

**Restore a previous version**

`→ then Enter`

**Start** Rollback confirmation.

**Event** The user confirms the displayed version.

**Response** The player restores the package and leaves it disabled. The user must enable it and sign in again.

**Check** Incompatible settings do not carry over.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#updating-a-plugin-with-a-saved-account) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/plugins.rs#L345)

- GIF · [The rollback prompt shows the version, closes and reopens for confirmation](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-rollback.gif)

### P41

**Keep focus during updates**

**Start** Installed plugins.

**Event** The user focuses search or a plugin field during an update.

**Response** Focus stays in the same field when the list refreshes. If the section disappears, Plugins opens.

**Check** Start a catalog refresh. While it runs, select a release in Catalog. When the list updates, the same plugin stays selected even if its version changed.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#updating-a-plugin-with-a-saved-account) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/plugins.rs#L491) · [Settings](settings.md)

### P42

**Open the provider menu**

`Enter`

**Start** Installed plugins.

**Event** The user presses Enter on a provider value.

**Response** The menu opens over 180 ms with the default and compatible enabled plugins. Names follow the interface language.

**Check** A row requires an available interface or a saved choice. The player skips `honeyamp.playback`.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#plugin-settings) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/rows.rs#L373) · [Route 14](routes.md#route-14)

- GIF · [Next and Previous switch to Echo and back to the default provider](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-provider.gif)

### P43

**Choose a provider**

`↑ ↓ → Enter`

**Start** Provider menu.

**Event** The user selects a provider with the arrow keys and presses Enter.

**Response** The menu closes and the player saves the choice for that interface.

**Check** Esc cancels selection. Disabling a provider shows its status in the row. For Next and previous, press Stop while a skip is pending. Neither a late reply nor the 350 ms timeout should move the queue to another song.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#plugin-settings) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/rows.rs#L563) · [Music services](service.md) · [Route 10](routes.md#route-10) · [Route 12](routes.md#route-12)

- GIF · [Next and Previous switch to Echo and back to the default provider](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-provider.gif)

### P44

**Reset a provider**

`r`

**Start** Installed plugins.

**Event** The user presses r on a provider row.

**Response** Music returns to the local library. Controls, lyrics and photos revert to built-in providers.

**Check** Reset also works for an unavailable provider. The user reopens the menu to choose another.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#plugin-settings) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/rows.rs#L246) · [Library](library.md) · [Route 14](routes.md#route-14)

- GIF · [Next and Previous switch to Echo and back to the default provider](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-provider.gif)

### P45

**Open plugin settings**

`j · k`

**Start** Settings sections.

**Event** The user selects a plugin name in the section list.

**Response** Fields from the package description appear over 245 ms. The plugin's own settings remain available while disabled.

**Check** The package supplies translated labels. Without fields or personal registration the section stays hidden.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#plugin-settings) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/rows.rs#L373)

- GIF · [A custom Echo setting changes and resets](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-plugin-field.gif)

### P46

**Toggle a setting**

`Enter`

**Start** Plugin settings.

**Event** The user presses Enter on a plugin switch.

**Response** The switch slides 14 px over 180 ms. The player saves the value for this package.

**Check** In the Counter example, turning off Watch the library at startup stops the monitor. Turn it back on, close Settings and type :plugin example.counter in the player. Look for one Stop Watch the library command. Press r on the switch to reset it.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#plugin-settings) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/rows.rs#L373)

### P47

**Choose a setting value**

`↑ ↓ → Enter`

**Start** Plugin settings.

**Event** The user selects a value in a setting's menu.

**Response** The menu closes and the player checks the choice against the package's allowed values.

**Check** A translated choice saves its original value. Esc cancels. A package change prevents the save.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#plugin-settings) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/rows.rs#L539)

- GIF · [A custom Echo setting changes and resets](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-plugin-field.gif)

### P48

**Edit a number**

`Enter → Tab`

**Start** Plugin settings.

**Event** The user enters an integer in a plugin field and presses Tab.

**Response** The player checks the type and range. Invalid input keeps the field open.

**Check** The user corrects the number or presses Esc.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#plugin-settings) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/rows.rs#L563)

### P49

**Edit text**

`Enter → Enter`

**Start** Plugin settings.

**Event** The user edits a plugin string and presses Enter.

**Response** The player checks string constraints and saves the value separately from `config.toml`.

**Check** Esc cancels input. The r key removes the override and restores the default.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#plugin-settings) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/rows.rs#L563)

### P50

**Choose a file or folder**

`p`

**Start** Plugin settings.

**Event** The user presses p on a path field and chooses a file or folder.

**Response** The player validates the path as it would typed input. A package change invalidates the result.

**Check** Only fields with a path picker support this action. Canceling preserves the text.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#plugin-settings) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/plugins.rs#L38)

### P51

**Connect an existing OAuth app**

`Enter`

**Start** Plugin settings.

**Event** The user chooses OAuth client for an enabled plugin without a `client_id`.

**Response** A form showing the token endpoint appears over 180 ms with the cursor in the ID field.

**Check** Esc closes the form without saving changes.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#account-sign-in) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings.rs#L713)

### P52

**Enter app details**

`Enter`

**Start** App registration.

**Event** The user verifies the endpoint and enters the ID and any required secret.

**Response** The form masks secret input. Enter moves the outline between fields and then to Apply.

**Check** Tab changes fields. Esc cancels and also closes settings if the player opened them for sign-in.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#account-sign-in) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings.rs#L1143)

### P53

**Save registration**

`Enter`

**Start** Registration confirmation.

**Event** The user clicks Apply on the registration form.

**Response** The player saves the client ID and secret. Replacing them ends the session and clears the plugin cache. Sign-in resumes only if it opened the form.

**Check** Saving from settings alone leaves sign-in idle. Errors keep the form open. Disabled or changed packages receive no registration.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#account-sign-in) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings.rs#L811)

### P54

**Sign in to a plugin**

`Enter`

**Start** Command palette.

**Event** The user selects the connected plugin's sign-in command in the palette.

**Response** OAuth opens an app registration form, browser or device code dialog. A plugin with custom sign-in fields opens its own form in the player (P63).

**Check** For device codes, Enter copies the code. Enter again opens the browser. Esc cancels. Previous account results stay hidden.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#account-sign-in) · [plugin](commands.md#plugin) · [Route 11](routes.md#route-11)

- GIF · [A sample device code is copied and Open lights up before cancellation](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/account-device.gif)

### P55

**Sign out of a plugin**

`Enter`

**Start** Command palette or plugin details.

**Event** The user runs the sign-out command or clicks Sign out.

**Response** The player clears session values, tokens and plugin cache. OAuth keeps its app ID and secret for later sign-in.

**Check** Sign out during a search or a station. Old search results disappear. Tracks stay in the queue, but the station stops adding songs.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#account-sign-in) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/api/plugins.rs#L775) · [plugin](commands.md#plugin)

### P56

**Find a plugin command**

`:plugin`

**Start** Command palette.

**Event** The user types `:plugin` followed by a space.

**Response** Use the last part of a unique plugin ID to list actions, for example `:echo `. The selected row shows the full command.

**Check** When short names clash, the user enters `plugin ID ACTION`. Esc closes the palette.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#actions-and-shortcuts) · [plugin](commands.md#plugin) · [CLI and API](automation.md)

- GIF · [The command palette finds an Echo action and a notification shows its response](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-plugin-action.gif)

### P57

**Run a plugin command**

`Enter`

**Start** Action list.

**Event** The user presses Enter on a plugin action.

**Response** The response message appears in the main window. With eight actions running, the player rejects new ones.

**Check** Try `:toggle-gamepad` and its full form `:plugin honeyamp.gamepad listen`. Windows runs both without opening a console window.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#actions-and-shortcuts) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/api/plugins.rs#L1115) · [plugin](commands.md#plugin)

- GIF · [The command palette finds an Echo action and a notification shows its response](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-plugin-action.gif)

### P58

**Act on music**

`Right click → Enter`

**Start** Album or track.

**Event** The user selects a plugin action in an album or track context menu.

**Response** The plugin receives the selected item. The menu shows only applicable actions that are idle.

**Check** If the package changed after the menu opened, the user repeats the selection.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#actions-and-shortcuts) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/api/plugins/background.rs#L523) · [context-menu](commands.md#context-menu) · [plugin](commands.md#plugin) · [Library](library.md)

### P59

**Run a service action**

`Enter`

**Start** Service item.

**Event** The user selects an action in the active service's item menu.

**Response** After the response, the like and available actions change or an allowed link opens.

**Check** The action requires a selected item in the active service. The player rejects undeclared links.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#actions-and-shortcuts) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/api/plugins.rs#L1091) · [plugin](commands.md#plugin) · [Music services](service.md)

### P60

**Start a background task**

`Enter`

**Start** Command palette or music service.

**Event** Start a task in the palette or play music on a service's external player.

**Response** The palette adds Stop to the command. Input prompts appear even in full screen. Windows opens no console window.

**Check** Updating a plugin stops its tasks. Counter's monitor restarts if it was running and automatic startup is on. A manual stop still holds. Stopping a device task or using `:stop` restores the paused local queue.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#jobs-and-services) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/api/plugins/background.rs#L614) · [plugin](commands.md#plugin) · [Playback and audio](playback.md)

### P61

**Stop a task**

**Start** Plugin task.

**Event** Hover over the task indicator for the plugin's message. Click to stop the task or choose Stop for that task in the command palette.

**Response** The indicator disappears. When the task ends, its command loses the Stop label.

**Check** Stop Counter's monitor. In Settings, open a newer package, choose Update and check the version. Leave Counter and automatic startup on. The monitor stays stopped until you run it, toggle automatic startup or reopen honeyamp.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#jobs-and-services) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/api/plugins/background.rs#L614) · [plugin](commands.md#plugin)

### P62

**Use a plugin panel**

**Start** Plugin task.

**Event** The user switches to a plugin panel and presses its control keys.

**Response** The plugin supplies frames and sound. Esc closes the panel.

**Check** Behavior on focus loss depends on the plugin.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#interactive-panels)

### P63

**Open a web sign-in form**

`Tab from Close → Enter`

**Start** Enabled Wasm plugin with a sign-in form.

**Event** The user selects Sign in on the plugin card or runs its login command.

**Response** The form shows the plugin, author and site for each field. Focus starts in the first field.

**Check** If the plugin can read the values, the warning repeats here. Esc returns to Sign in or closes the form opened by the command.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugin-web-requests.md#run-the-web-music-example) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/session.rs#L91) · [plugin](commands.md#plugin)

### P64

**Enter sign-in details**

`Enter · Tab · Shift+Tab`

**Start** Web sign-in form.

**Event** The user types or pastes a value, then presses Enter.

**Response** The form masks the value. Enter moves to the next field, then to Sign in.

**Check** Leave a required field empty. Submission returns focus there. Try pasting two lines and check that the previous value cannot be saved.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugin-web-requests.md#run-the-web-music-example) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/session.rs#L63)

### P65

**Save a web session**

`Enter`

**Start** All required fields filled.

**Event** The user confirms Sign in.

**Response** The player saves the session in the system credential store. The form closes. The plugin card now offers Sign out.

**Check** Restart and check Sign out. When storage is locked, unlock it and retry. Signing out clears both entered values and tokens.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugin-web-requests.md#run-the-web-music-example) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/session.rs#L119) · [Music services](service.md)
