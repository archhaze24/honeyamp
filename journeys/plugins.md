# Plugins

[Journeys](README.md) · [Routes](routes.md) · [Keys](keys.md) · [Commands](commands.md) · [Motion](motion.md) · [Guide](guide.md)

Catalogs, permissions, installation, updates, rollback and plugin actions.

[Open the map](plugins.canvas)

### P01

**Open Plugins**

`j k · ↑ ↓`

**Start** The section list has focus.

**Event** Choose Plugins in Settings.

**Response** Installed opens first. Providers, installed packages and the Built in group share one list.

**Check** The sidebar has one Plugins entry. Each plugin opens in the same pane. Switch tabs, leave the section and return. The same tab should still be selected.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#open-a-plugin) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/rows.rs#L754) · [settings](commands.md#settings) · [Settings](settings.md) · [Route 10](routes.md#route-10)

### P02

**Find plugins**

`]`

**Start** Plugins.

**Event** Press `]` on Installed or connect a catalog during setup.

**Response** The Find plugins tab shows new packages and updates. Each release lists its name, version, ID and download domain.

**Check** The page moves up and fades. Press `[` to reverse the transition. Reduced motion skips the slide. A gamepad hides key hints. With network access off, check the message below the list.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#connect-a-plugin-catalog) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/view.rs#L875) · [Route 10](routes.md#route-10) · [Route 17](routes.md#route-17)

- GIF · [The selection wraps around the plugin tabs](https://raw.githubusercontent.com/archhaze24/honeyamp-media/3dfb6026819ef6f03b591bd405669fce0c6093fe/clips/settings-tabs.gif)

### P03

**Manage catalogs**

`]`

**Start** Plugins.

**Event** Press `]` on Find plugins or click Catalogs.

**Response** Add catalog… appears first. Each connected catalog offers Check for updates and Disconnect catalog.

**Check** Press `l` to focus the rows. Press `[` to return to Find plugins.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#connect-a-plugin-catalog) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings.rs#L1136)

- GIF · [The selection wraps around the plugin tabs](https://raw.githubusercontent.com/archhaze24/honeyamp-media/3dfb6026819ef6f03b591bd405669fce0c6093fe/clips/settings-tabs.gif)

### P04

**Return to installed plugins**

`]`

**Start** Plugins.

**Event** Press `]` on Catalogs or click Installed.

**Response** The tabs wrap to Installed. Switching by key from a list keeps focus in the list. Clicking a tab focuses the sidebar.

**Check** Clicking the current tab keeps the row and scroll position. Press `l` to focus the list again.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#plugin-settings) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings.rs#L1603)

- GIF · [The selection wraps around the plugin tabs](https://raw.githubusercontent.com/archhaze24/honeyamp-media/3dfb6026819ef6f03b591bd405669fce0c6093fe/clips/settings-tabs.gif)

### P05

**Search plugins**

`/ · Enter · Esc`

**Start** An installed plugin has focus.

**Event** Search Settings by plugin name, ID, author or catalog URL.

**Response** Matching settings, packages, catalogs and releases replace the tabs. Enter on an installed package opens its page.

**Check** Disable a music source you found by author. Esc restores the query and result. Press Esc again. The original plugin keeps focus even if a provider row disappeared.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#open-a-plugin) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/rows.rs#L754) · [Settings](settings.md)

- GIF · [Searching for Echo finds the sample package and its setting](https://raw.githubusercontent.com/archhaze24/honeyamp-media/552b0fd11d80c4b44d7cb8b80c3fbe5410d9b4cb/clips/settings-plugin-search.gif)

### P06

**Review LRCLIB access**

`p · Enter, ↓, Enter`

**Start** Plugins, Installed tab.

**Event** Press `p` on LRCLIB under Built in.

**Response** Cancel has focus. The dialog lists what lrclib.net receives for this track and the next local file.

**Check** Check the artist, title, album and duration. Esc keeps the previous choice. Open LRCLIB and choose Permissions under Enable or Disable. The summary names lrclib.net. Select the LRCLIB permission in Settings search to open the review directly.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#network) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings.rs#L850) · [Route 07](routes.md#route-07)

- GIF · [The player asks about LRCLIB and Artist Pictures without granting access](https://raw.githubusercontent.com/archhaze24/honeyamp-media/552b0fd11d80c4b44d7cb8b80c3fbe5410d9b4cb/clips/settings-permission.gif)
- GIF · [An offline profile grants LRCLIB access and r revokes it](https://raw.githubusercontent.com/archhaze24/honeyamp-media/552b0fd11d80c4b44d7cb8b80c3fbe5410d9b4cb/clips/settings-builtin.gif)

### P07

**Change LRCLIB access**

`→ then Enter`

**Start** LRCLIB permission dialog.

**Event** Choose Allow and enable or Revoke and disable.

**Response** The dialog closes. LRCLIB shows Enabled or Disabled on this device.

**Check** Return to Installed and check the same status. Network access must also be on for new requests. After enabling LRCLIB, find it under Modified in Settings. Press `r` there to review revocation.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#network) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/preferences.rs#L220) · [Lyrics and Now Playing](lyrics.md) · [Route 07](routes.md#route-07)

- GIF · [An offline profile grants LRCLIB access and r revokes it](https://raw.githubusercontent.com/archhaze24/honeyamp-media/552b0fd11d80c4b44d7cb8b80c3fbe5410d9b4cb/clips/settings-builtin.gif)

### P08

**Review photo requests**

`Enter, ↓, Enter · p`

**Start** Plugins, Installed tab.

**Event** Open Artist Pictures under Built in and choose Permissions.

**Response** Cancel has focus. The dialog lists musicbrainz.org, www.wikidata.org, commons.wikimedia.org and upload.wikimedia.org.

**Check** Check that MusicBrainz gets artist names, Wikidata gets artist IDs from MusicBrainz and Wikimedia Commons gets image filenames. Esc preserves access. Press `p` on the tile for the same review.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#network) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/rows.rs#L754)

- GIF · [The player asks about LRCLIB and Artist Pictures without granting access](https://raw.githubusercontent.com/archhaze24/honeyamp-media/552b0fd11d80c4b44d7cb8b80c3fbe5410d9b4cb/clips/settings-permission.gif)

### P09

**Change photo access**

`→ then Enter`

**Start** Photo permission dialog.

**Event** Choose Allow and enable or Revoke and disable.

**Response** Artist Pictures shows the new status. Revoking access leaves cached photos on disk.

**Check** Use Back to check the status under Built in. For new requests, turn on both Network access and Artist photos in Settings → Network.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#network) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/preferences.rs#L230)

### P10

**Open an author's profile**

`a`

**Start** An installed plugin or its page has focus.

**Event** Press `a` on a plugin or click the linked author name.

**Response** If the plugin supplies a link, the default browser opens the author's profile.

**Check** Try `a` on a setting on the plugin page. It opens the same profile. A plugin without an author link has no shortcut or empty space for it.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#plugin-settings) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings.rs#L1136)

- GIF · [The author shortcut appears on the selected Last.fm plugin and fades with the list](https://raw.githubusercontent.com/archhaze24/honeyamp-media/64ffe4c40197e9b671f1ca1df69160e19ae0053c/clips/settings-author.gif)

### P11

**Connect the official catalog**

`Enter`

**Start** Network access is on.

**Event** Choose Connect catalog in setup or Connect official catalog under Find plugins.

**Response** The player checks the GitHub catalog signature with its built-in key and lists packages.

**Check** If verification fails, retry. A successful connection installs nothing.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#connect-a-plugin-catalog) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/catalog.rs#L259) · [First launch](start.md) · [Route 10](routes.md#route-10) · [Route 17](routes.md#route-17)

- GIF · [An offline catalog request fails and the list returns](https://raw.githubusercontent.com/archhaze24/honeyamp-media/3dfb6026819ef6f03b591bd405669fce0c6093fe/clips/settings-catalog-error.gif)

### P12

**Add a catalog**

`Enter`

**Start** Catalogs or Music services.

**Event** Choose Add catalog… or Use another catalog in setup.

**Response** The form opens with focus in the URL field. No catalog request starts yet.

**Check** Esc or Cancel discards the URL and key. Permissions saved by setup stay in effect.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#connect-a-plugin-catalog) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings.rs#L762) · [First launch](start.md) · [Route 17](routes.md#route-17)

- GIF · [The catalog form rejects an empty key and Esc closes it](https://raw.githubusercontent.com/archhaze24/honeyamp-media/3dfb6026819ef6f03b591bd405669fce0c6093fe/clips/settings-source.gif)

### P13

**Enter a catalog URL**

`Enter`

**Start** Add catalog form.

**Event** The user enters an HTTPS URL for a `.json` file without query parameters and presses Enter.

**Response** The outline moves to the Ed25519 public key field.

**Check** Tab cycles through the fields. The user verifies the key through an independent channel.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#connect-a-plugin-catalog) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/catalog.rs#L37) · [Route 17](routes.md#route-17)

- GIF · [The catalog form rejects an empty key and Esc closes it](https://raw.githubusercontent.com/archhaze24/honeyamp-media/3dfb6026819ef6f03b591bd405669fce0c6093fe/clips/settings-source.gif)

### P14

**Enter a catalog key**

`Enter → Enter`

**Start** Catalog key field.

**Event** Enter the 64 hexadecimal digits of the public key and choose Trust and connect.

**Response** The form closes. The player fetches the catalog and its signature in the background.

**Check** Invalid input or disabled networking keeps the form open. On success, check Find plugins for releases. A signature error leaves the list available.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#connect-a-plugin-catalog) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings.rs#L981) · [Route 17](routes.md#route-17)

- GIF · [The catalog form rejects an empty key and Esc closes it](https://raw.githubusercontent.com/archhaze24/honeyamp-media/3dfb6026819ef6f03b591bd405669fce0c6093fe/clips/settings-source.gif)

### P15

**Refresh a catalog**

`Enter`

**Start** Plugins, Catalogs tab.

**Event** Choose Check for updates.

**Response** The player refreshes the count. Revoked versions stop working before optional names arrive.

**Check** Open a revoked plugin. Find plugins focuses its newest update. If none is available or the catalog expired, Catalogs focuses Check for updates for that catalog. Missing or invalid signed names leave the catalog usable.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#connect-a-plugin-catalog) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/catalog.rs#L280)

### P16

**Review disconnection**

`Enter`

**Start** Plugins, Catalogs tab.

**Event** Choose Disconnect catalog.

**Response** The dialog rises 9 px over 180 ms with focus on Cancel.

**Check** Esc closes the dialog without changes.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#connect-a-plugin-catalog) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings.rs#L850)

### P17

**Disconnect a catalog**

`→ then Enter`

**Start** Catalog disconnection dialog.

**Event** Confirm Disconnect catalog.

**Response** The player disables the catalog's plugins and any that require them, even offline. Open a disabled plugin to reconnect.

**Check** For the official catalog, Find plugins focuses Connect official catalog. For a custom catalog, Catalogs focuses Add catalog… Reuse the original URL and key, then enable the plugin again.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#connect-a-plugin-catalog) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/rows.rs#L737)

### P18

**Download a package**

`Enter`

**Start** Plugins, Find plugins tab.

**Event** Select Download and review or Update.

**Response** The player checks the signed release, package and platform. A failed transfer or check leaves the list open with an error.

**Check** Each plugin has one offer per catalog. An installed plugin gets only newer versions from the same catalog. Check the connection, refresh a stale catalog and retry.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#connect-a-plugin-catalog) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/catalog.rs#L174) · [Route 10](routes.md#route-10) · [Route 17](routes.md#route-17)

- GIF · [Download and review opens the signed Yandex Music package](https://raw.githubusercontent.com/archhaze24/honeyamp-media/5230773f2233e146b82bca9483ec9a40533297da/clips/settings-service-download.gif)

### P19

**Search during download**

`/`

**Start** Plugins, Find plugins tab.

**Event** The user presses / during a package download.

**Response** The user can keep typing. The download finishes without opening a review or showing an error over the search.

**Check** Select the package again to review it or retry the download. Moving to the sidebar also dismisses the pending review.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#connect-a-plugin-catalog) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/catalog.rs#L280) · [Settings](settings.md)

### P20

**Install from a file**

`End then Enter`

**Start** Any Plugins tab.

**Event** Click Install from file… in the Plugins header.

**Response** The system file picker opens for a single file. This works offline.

**Check** On Installed, press End in the list and Enter to open the picker. Cancel leaves the list unchanged.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#package-format-and-approval) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/plugins.rs#L846) · [Route 10](routes.md#route-10)

### P21

**Open a local package**

`Enter`

**Start** Package file picker.

**Event** Choose a local `.hamp` file.

**Response** The player checks the package format and platform, then shows permissions with Cancel focused.

**Check** A different source, the installed version or an older version causes an error. Moving to another row discards a late result. For a file opened on the Installed tab, Back selects the new package after installation.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#package-format-and-approval) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/plugins.rs#L846) · [Route 10](routes.md#route-10)

- GIF · [Esc closes the local package review without installing the plugin](https://raw.githubusercontent.com/archhaze24/honeyamp-media/5230773f2233e146b82bca9483ec9a40533297da/clips/interrupt-package.gif)

### P22

**Drop a package**

`Drag and drop`

**Start** Main window.

**Event** The user drops a `.hamp` file onto an idle player window.

**Response** The player accepts the file even after keyboard input, clears search and shows the review card under Installed.

**Check** An open menu, dialog or busy player blocks drops. One file can wait during setup.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#package-format-and-approval) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/plugins.rs#L798)

- GIF · [After keyboard input, a drop from GTK opens a confirmation prompt](https://raw.githubusercontent.com/archhaze24/honeyamp-media/5230773f2233e146b82bca9483ec9a40533297da/clips/interrupt-drop.gif)

### P23

**Open a package at startup**

**Start** Desktop.

**Event** Open a `.hamp` file with honeyamp in the file manager, or run `honeyamp ./plugin.hamp` with the window open or closed.

**Response** The review waits for setup to close and takes priority over opening a catalog. The type appears beside the version. Cancel has focus.

**Check** Esc cancels. Reopen the file. Clear the Allow and enable checkbox and choose Install. The plugin stays disabled without permissions. Its page opens with Enable focused. An update shows Update.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#package-format-and-approval) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/plugins.rs#L822)

- GIF · [Skipping setup opens Echo for review and Esc leaves it uninstalled](https://raw.githubusercontent.com/archhaze24/honeyamp-media/5230773f2233e146b82bca9483ec9a40533297da/clips/settings-startup.gif)

### P24

**Read package permissions**

`↑ ↓ · j k · Home · End`

**Start** Package review.

**Event** Scroll through the requested permissions with `j`.

**Response** Each step scrolls 44 px. External plugins show a red warning about your computer permissions. Check Background notifications, any sites the plugin can send data to and unavailable functions.

**Check** Check which sites receive sign-in details, whether the plugin can read them and where it can redirect playback. Try a lyrics plugin with extra permissions. Any approval checkbox stays visible as you scroll. Tab reaches the buttons.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#check-a-plugin-before-installing) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings.rs#L1334) · [Route 10](routes.md#route-10) · [Route 17](routes.md#route-17)

- GIF · [The Yandex Music permissions scroll while Allow and enable stays in view](https://raw.githubusercontent.com/archhaze24/honeyamp-media/5230773f2233e146b82bca9483ec9a40533297da/clips/settings-service-review.gif)

### P25

**Check a new package's author**

`Tab × 2 from Cancel → Enter`

**Start** Package review.

**Event** The user selects the author's name on a new package card.

**Response** The author profile opens. One Tab from Cancel reaches Install and the second reaches the author.

**Check** If `author_link` exists, which control has focus before Enter? On Install, Enter installs the package after the countdown.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#package-format-and-approval) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings.rs#L981)

### P26

**Install without access**

`← then Space or Enter`

**Start** New package review. Allow and enable starts checked.

**Event** Move left from Cancel and clear Allow and enable.

**Response** The check mark fades over 180 ms. After installation, the plugin stays disabled and Enable takes focus.

**Check** Space or Enter toggles the checkbox. Press Tab for Cancel and Tab again for Install. Clearing the box keeps the countdown. Esc discards the choice.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#package-format-and-approval) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/view/review.rs#L463) · [Route 10](routes.md#route-10)

- GIF · [The Echo package checkbox clears before the countdown ends](https://raw.githubusercontent.com/archhaze24/honeyamp-media/5230773f2233e146b82bca9483ec9a40533297da/clips/settings-package.gif)

### P27

**Install a package**

`→ then Enter`

**Start** New package review. Cancel has focus.

**Event** Wait five seconds for Sandboxed or ten for External, then confirm Install.

**Response** The review closes and the plugin page opens. The first row depends on whether you left Allow and enable checked.

**Check** Early clicks and Enter do nothing. Cancel stays in place. If you cleared the box, Enable has focus. Otherwise check the first setting or account action. Switching to a service takes another step. Reopen the review if the installed package changes.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#check-a-plugin-before-installing) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/plugins.rs#L353) · [Route 10](routes.md#route-10) · [Route 17](routes.md#route-17)

- GIF · [The red warning explains file and network access. Install becomes available after ten seconds](https://raw.githubusercontent.com/archhaze24/honeyamp-media/5230773f2233e146b82bca9483ec9a40533297da/clips/settings-external.gif)
- GIF · [Installing Yandex Music leaves Sign in selected on its page](https://raw.githubusercontent.com/archhaze24/honeyamp-media/552b0fd11d80c4b44d7cb8b80c3fbe5410d9b4cb/clips/settings-service-install.gif)
- GIF · [Install the sample plugin Echo without enabling it, then expand Technical details.](https://raw.githubusercontent.com/archhaze24/honeyamp-media/de5ae9535cb3e900b0f6c65a7140b12c65ea5538/clips/settings-install.gif)

### P28

**Cancel installation**

`Esc · Enter on Cancel`

**Start** Package review.

**Event** Press Esc or choose Cancel.

**Response** Nothing installs. Reopening the review restarts the full five or ten seconds and checks Allow and enable for a new plugin.

**Check** Use Install from file… for local packages, even offline. For a catalog package, stay online and choose Review package or Update again. Closing Settings or refreshing the catalog clears the download.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#connect-a-plugin-catalog) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings.rs#L1136) · [Route 10](routes.md#route-10)

- GIF · [Esc closes the local package review without installing the plugin](https://raw.githubusercontent.com/archhaze24/honeyamp-media/5230773f2233e146b82bca9483ec9a40533297da/clips/interrupt-package.gif)

### P29

**Open a plugin page**

`Enter · → · l`

**Start** Plugins or Settings search.

**Event** In Installed or search results, select a plugin with j or k and press Enter.

**Response** The page slides up and fades in. Its first row takes focus. The header shows the version, source, status and any unavailable functions.

**Check** Back, Esc, Left or `h` restores the previous tab, row and scroll position. Press Esc during the slide. It reverses from the current position. Turn on Reduce motion in Settings to switch pages instantly.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#open-a-plugin) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/page.rs#L167) · [Route 11](routes.md#route-11)

- GIF · [The author shortcut appears on the selected Last.fm plugin and fades with the list](https://raw.githubusercontent.com/archhaze24/honeyamp-media/64ffe4c40197e9b671f1ca1df69160e19ae0053c/clips/settings-author.gif)
- GIF · [The Installed list opens the Yandex Music page and the focus moves to Open service](https://raw.githubusercontent.com/archhaze24/honeyamp-media/552b0fd11d80c4b44d7cb8b80c3fbe5410d9b4cb/clips/settings-service-select.gif)
- GIF · [Install the sample plugin Echo without enabling it, then expand Technical details.](https://raw.githubusercontent.com/archhaze24/honeyamp-media/de5ae9535cb3e900b0f6c65a7140b12c65ea5538/clips/settings-install.gif)
- GIF · [Open Technical details. Press Shift+Tab for the author link, then Tab and Space to collapse the details.](https://raw.githubusercontent.com/archhaze24/honeyamp-media/de5ae9535cb3e900b0f6c65a7140b12c65ea5538/clips/settings-technical.gif)

### P30

**Inspect permissions**

`p · Shift+Tab · Enter or Space · Esc`

**Start** Installed from a catalog or file.

**Event** In Settings, open Plugins and select the plugin. Choose Permissions and details or press `p` outside file and folder pickers.

**Response** Check which changes the plugin receives under Background notifications. Read access appears separately. Shift+Tab goes from Close to Technical details. Scroll to check the outline.

**Check** Press Enter or Space for the ID, license and links. Esc returns to the same row without changing access. Even mid-expansion, the text fades in place.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#package-format-and-approval) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/view/review.rs#L490)

- GIF · [Install the sample plugin Echo without enabling it, then expand Technical details.](https://raw.githubusercontent.com/archhaze24/honeyamp-media/de5ae9535cb3e900b0f6c65a7140b12c65ea5538/clips/settings-install.gif)
- GIF · [Open Technical details. Press Shift+Tab for the author link, then Tab and Space to collapse the details.](https://raw.githubusercontent.com/archhaze24/honeyamp-media/de5ae9535cb3e900b0f6c65a7140b12c65ea5538/clips/settings-technical.gif)
- GIF · [Press Shift+Tab to move from Close to Technical details, then Tab to go back.](https://raw.githubusercontent.com/archhaze24/honeyamp-media/de5ae9535cb3e900b0f6c65a7140b12c65ea5538/clips/settings-permission-focus.gif)

### P31

**Review permissions before enabling**

`Enter`

**Start** A disabled plugin's page.

**Event** Press Enter on Enable.

**Response** Check the data sent to the plugin under Background notifications, if listed. The dialog also explains unavailable functions. Cancel has focus.

**Check** Esc returns to Enable. A revoked or disconnected package offers Find plugins or Catalogs to help you update or reconnect.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#package-format-and-approval) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/page.rs#L244) · [Route 10](routes.md#route-10)

- GIF · [The Allow and enable button activates Echo. Esc returns to the Installed list](https://raw.githubusercontent.com/archhaze24/honeyamp-media/552b0fd11d80c4b44d7cb8b80c3fbe5410d9b4cb/clips/settings-enable.gif)

### P32

**Enable a plugin**

`→ then Enter`

**Start** Enable confirmation.

**Event** Confirm Allow and enable.

**Response** The player checks the package and dependencies. The status changes to Enabled and the first row takes focus.

**Check** A changed package needs a new review. For a service, check the account action or Open service. Go back and check that the same plugin has focus. Enabling a plugin does not select it as the lyrics or photo provider.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#package-format-and-approval) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/plugins.rs#L353) · [Route 10](routes.md#route-10)

- GIF · [The Allow and enable button activates Echo. Esc returns to the Installed list](https://raw.githubusercontent.com/archhaze24/honeyamp-media/552b0fd11d80c4b44d7cb8b80c3fbe5410d9b4cb/clips/settings-enable.gif)

### P33

**Review dependent plugins**

`Enter`

**Start** Enabled plugin.

**Event** Choose Disable on the plugin page.

**Response** The dialog lists plugins that would stop working and warns if disabling them clears saved sign-ins. Cancel has focus.

**Check** Esc returns to Disable without changing access. Plugins with an optional dependency should stay enabled.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#package-format-and-approval) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/plugins.rs#L274)

- GIF · [Disabling Echo also disables the listed Echo Companion plugin](https://raw.githubusercontent.com/archhaze24/honeyamp-media/552b0fd11d80c4b44d7cb8b80c3fbe5410d9b4cb/clips/settings-disable.gif)

### P34

**Disable a plugin**

`→ then Enter`

**Start** Disable confirmation.

**Event** Confirm Disable.

**Response** The plugin and any that require it turn off. Enable takes focus. The player clears the sign-ins and caches it manages.

**Check** A selected service falls back to Local library. Enabling it again restores that choice unless you chose another source. Sign in again to reload personal results.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#package-format-and-approval) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/plugins.rs#L353)

- GIF · [Disabling Echo also disables the listed Echo Companion plugin](https://raw.githubusercontent.com/archhaze24/honeyamp-media/552b0fd11d80c4b44d7cb8b80c3fbe5410d9b4cb/clips/settings-disable.gif)

### P35

**Review removal**

`Enter`

**Start** Installed plugin.

**Event** Choose Uninstall on the plugin page.

**Response** The dialog lists what will be removed. An External plugin can leave files and sign-in details behind.

**Check** Esc returns to Uninstall. Sign out of External plugins before removal. For any provider of playlist rules, check how to keep rules that only the plugin stores.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#package-format-and-approval) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/page.rs#L244)

- GIF · [Canceling removal returns to the installed package](https://raw.githubusercontent.com/archhaze24/honeyamp-media/552b0fd11d80c4b44d7cb8b80c3fbe5410d9b4cb/clips/settings-remove.gif)

### P36

**Remove a package**

`→ then Enter`

**Start** Removal confirmation.

**Event** Confirm Uninstall.

**Response** The player removes the package, its previous version, settings and data it manages. The previous list returns.

**Check** If the original row disappeared, focus returns to the sections. Reinstall Playlist Rules after migrating one of two playlists. Only the migrated rules return. Both song lists remain.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#package-format-and-approval) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/plugins.rs#L353)

### P37

**Keep a plugin enabled**

`Shift+Tab from Cancel · Space to toggle · Tab back to Cancel`

**Start** An enabled plugin has an update.

**Event** In Settings → Plugins, select the update in Find plugins. For a local file, choose Install from file…

**Response** New access lists added notifications. A catalog update that adds them has no checkbox. For file updates, a checkbox may let you grant all access and keep your sign-in.

**Check** If the box is missing or unchecked, Update disables the plugin and clears its saved sign-in. Enabling it again does not restore the sign-in. File updates have no checkbox if you enter sign-in details in honeyamp's own form.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#updating-a-plugin-with-a-saved-account) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/plugins.rs#L239)

### P38

**Update a package**

`Tab from Cancel then Enter`

**Start** A newer package from the original catalog or a local file from the same source.

**Event** Choose Update after five seconds for Sandboxed or ten for External.

**Response** Sandboxed plugins only have the access you grant in honeyamp. A switch to External adds a red warning. The program can then use your computer permissions, including access to your files.

**Check** Esc keeps the old version and its permissions. Check the version after updating. If Enable has focus, approve access there to resume notifications, even as a guest.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#updating-a-plugin-with-a-saved-account) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/plugins.rs#L564)

- GIF · [After a five-second wait, the local update installs with Echo disabled](https://raw.githubusercontent.com/archhaze24/honeyamp-media/f3ea5acf53db46ec934f9011d548687d26eba8c9/clips/settings-update.gif)
- GIF · [Canceling a file update leaves the earlier version of Yandex Music installed](https://raw.githubusercontent.com/archhaze24/honeyamp-media/f3ea5acf53db46ec934f9011d548687d26eba8c9/clips/settings-service-update.gif)

### P39

**Review a rollback**

`Enter`

**Start** The plugin has a previous version.

**Event** Choose Restore previous version on the plugin page.

**Response** The confirmation shows both versions and warns that the restored package starts disabled.

**Check** Esc returns to the same action. If the catalog revoked the previous version, the player must reject the rollback.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#updating-a-plugin-with-a-saved-account) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/page.rs#L244)

- GIF · [The rollback prompt shows the version, closes and reopens for confirmation](https://raw.githubusercontent.com/archhaze24/honeyamp-media/552b0fd11d80c4b44d7cb8b80c3fbe5410d9b4cb/clips/settings-rollback.gif)

### P40

**Restore a previous version**

`→ then Enter`

**Start** Rollback confirmation.

**Event** Confirm Restore previous version.

**Response** The old version replaces the current one. The page shows Disabled and focuses Enable.

**Check** Only compatible settings carry over. The rollback action disappears. Review permissions again and sign in if the plugin needs an account.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#updating-a-plugin-with-a-saved-account) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/plugins.rs#L353)

- GIF · [The rollback prompt shows the version, closes and reopens for confirmation](https://raw.githubusercontent.com/archhaze24/honeyamp-media/552b0fd11d80c4b44d7cb8b80c3fbe5410d9b4cb/clips/settings-rollback.gif)

### P41

**Keep focus during updates**

**Start** A package or catalog update is in progress.

**Event** Move to search or another row while an update finishes.

**Response** The refresh keeps the new focus. If a plugin page disappears, the player returns to the previous list.

**Check** Refresh a catalog and select a release in Find plugins. The same plugin stays selected if its version changes. If a reviewed version changes, the review closes with an error. Open the package again.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#updating-a-plugin-with-a-saved-account) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/plugins.rs#L564) · [Settings](settings.md)

### P42

**Open the provider menu**

`Enter`

**Start** Provider rows above the packages under Installed.

**Event** Press Enter on Music source or another provider value.

**Response** The menu opens over 180 ms with the default and compatible enabled plugins. Names follow the interface language.

**Check** A row appears for a compatible enabled plugin or a saved choice. Check the plugin page for the reason a provider is missing. Audio, playback events and radio always use the track's service.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#plugin-settings) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/rows.rs#L496) · [Route 14](routes.md#route-14)

- GIF · [Next and Previous switch to Echo and back to the default provider](https://raw.githubusercontent.com/archhaze24/honeyamp-media/552b0fd11d80c4b44d7cb8b80c3fbe5410d9b4cb/clips/settings-provider.gif)

### P43

**Choose a provider**

`↑ ↓ → Enter`

**Start** Provider menu.

**Event** Select a provider and press Enter.

**Response** The menu closes and the player saves the choice. Choosing a music source changes the library without starting playback.

**Check** Esc cancels. Disabling a provider shows its status in the row. For Next and previous, press Stop while a skip is pending. Neither a late reply nor the 350 ms timeout should move the queue to another song.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#plugin-settings) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/rows.rs#L687) · [Music services](service.md) · [Route 12](routes.md#route-12)

- GIF · [Next and Previous switch to Echo and back to the default provider](https://raw.githubusercontent.com/archhaze24/honeyamp-media/552b0fd11d80c4b44d7cb8b80c3fbe5410d9b4cb/clips/settings-provider.gif)

### P44

**Reset a provider**

`r`

**Start** A provider row under Installed.

**Event** Press r to reset just the selected row.

**Response** Music source defaults to Local library. Controls, lyrics and photos have built-in providers. Smart playlists defaults to Off.

**Check** Reset also works for an unavailable provider. Reopen the menu to choose another compatible plugin, if installed.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#plugin-settings) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/rows.rs#L327) · [Library](library.md) · [Route 14](routes.md#route-14)

- GIF · [Next and Previous switch to Echo and back to the default provider](https://raw.githubusercontent.com/archhaze24/honeyamp-media/552b0fd11d80c4b44d7cb8b80c3fbe5410d9b4cb/clips/settings-provider.gif)

### P45

**Find a plugin setting**

`j k · Tab`

**Start** A plugin with settings is open.

**Event** Move to a setting on the plugin page.

**Response** Plugin settings share the page with account and permission actions. You can edit settings while the plugin is disabled.

**Check** Search for a translated label or option to edit it directly. Even a plugin without settings has a page. Back returns to the original row.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#plugin-settings) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/page.rs#L41)

- GIF · [The sample Echo setting changes and resets](https://raw.githubusercontent.com/archhaze24/honeyamp-media/552b0fd11d80c4b44d7cb8b80c3fbe5410d9b4cb/clips/settings-plugin-field.gif)

### P46

**Toggle a setting**

`Enter`

**Start** A switch on the plugin page or in search results.

**Event** The user presses Enter on a plugin switch.

**Response** The switch slides 14 px over 180 ms. The player saves the value for this package.

**Check** In the Counter example, turning off Watch the library at startup stops the monitor. Turn it back on, close Settings and type :plugin example.counter in the player. Look for one Stop Watch the library command. Press r on the switch to reset it.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#plugin-settings) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/rows.rs#L496)

### P47

**Choose a setting value**

`↑ ↓ → Enter`

**Start** A choice on the plugin page or in search results.

**Event** The user selects a value in a setting's menu.

**Response** The menu closes and the player checks the choice against the package's allowed values.

**Check** A translated choice saves its original value. Esc cancels. A package change prevents the save.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#plugin-settings) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/rows.rs#L663)

- GIF · [The sample Echo setting changes and resets](https://raw.githubusercontent.com/archhaze24/honeyamp-media/552b0fd11d80c4b44d7cb8b80c3fbe5410d9b4cb/clips/settings-plugin-field.gif)

### P48

**Edit a number**

`Enter → Tab`

**Start** A number on the plugin page or in search results.

**Event** The user enters an integer in a plugin field and presses Tab.

**Response** The player checks the type and range. Invalid input keeps the field open.

**Check** The user corrects the number or presses Esc.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#plugin-settings) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/rows.rs#L687)

### P49

**Edit text**

`Enter → Enter`

**Start** A text field on the plugin page or in search results.

**Event** The user edits a plugin string and presses Enter.

**Response** The player checks string constraints and saves the value separately from `config.toml`.

**Check** Esc cancels input. The r key removes the override and restores the default.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#plugin-settings) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/rows.rs#L687)

### P50

**Choose a file or folder**

`p`

**Start** A path field on the plugin page or in search results.

**Event** Press `p` on a path field and choose a file or folder.

**Response** The player checks the path like typed input. Changing the package or moving to another row discards the picker result.

**Check** Check that `p` opens the picker on this field and shows permissions on the other rows of the plugin page. Canceling the picker keeps the text.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#plugin-settings) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/plugins.rs#L46)

### P51

**Connect an existing OAuth app**

`Enter`

**Start** An enabled plugin requires your own OAuth app.

**Event** On the plugin page, choose Sign in without a saved Client ID, or choose Edit next to OAuth client.

**Response** The form fades in with the address that will receive the secret. The cursor starts in the Client ID field.

**Check** Esc discards the draft and returns to the same row. If honeyamp can't read saved sign-in details, unlock your system credential store and choose Try again.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#account-sign-in) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings.rs#L850)

### P52

**Enter app details**

`Enter`

**Start** The OAuth client form is open.

**Event** Check the address against the service's documentation. Enter your app's Client ID and the secret if required.

**Response** The form masks the secret. Enter moves to the next field, then to Apply.

**Check** Tab changes fields. Esc cancels and closes Settings only if a sign-in command opened it.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#account-sign-in) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings.rs#L1334)

### P53

**Save registration**

`Enter`

**Start** Apply has focus in the OAuth client form.

**Event** Choose Apply.

**Response** The player saves the app details. If Sign in opened the form, sign-in continues. Saving through Edit signs you out and clears the account cache.

**Check** On a database error, the message appears above Apply. Press Enter to retry without retyping. A disabled or changed plugin gets no credentials.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#account-sign-in) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings.rs#L981)

- Demo · [Retry Apply after a database error without retyping the sample Yandex Client ID](https://raw.githubusercontent.com/archhaze24/honeyamp-media/3e87ca2a4eaad6950274bc5bf826983d5d64e531/clips/yandex-client-id.gif)

### P54

**Sign in to a plugin**

`Enter`

**Start** An enabled plugin needs an account. Network access is on.

**Event** Choose Sign in on the plugin page or run its login command.

**Response** The plugin requests app details, browser approval or a web form. After sign-in on a music service's plugin page, Open service takes focus. If a command opened Settings, it closes.

**Check** While Checking… appears, move to another row. Allow access to this plugin's sign-in. Focus stays put. Enter copies a device code, then opens the browser. Esc cancels. Selecting Sign in again leaves the current login running.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#account-sign-in) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/page.rs#L291) · [plugin](commands.md#plugin) · [Route 11](routes.md#route-11)

- GIF · [A sample device code is copied and Open lights up before cancellation](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/account-device.gif)

### P55

**Sign out of a plugin**

`Tab · Enter · Esc`

**Start** You're signed in. To check for leftovers, first play a service track and search for it.

**Event** Choose Sign out on the plugin page. If asked, choose what to do with offline copies.

**Response** Esc cancels. If access expires during the choice, Close keeps you signed in. Signing out clears search results and pauses playback. Local files stay.

**Check** Restart and check that Sign out stays hidden. If removing sign-in details fails, unlock the system password manager and choose Try again.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#trouble-signing-out) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/api/plugins.rs#L875) · [plugin](commands.md#plugin) · [Music services](service.md) · [Settings](settings.md)

- GIF · [After sign-out, focus returns to Sign in on the Web Music sample plugin page](https://raw.githubusercontent.com/archhaze24/honeyamp-media/ee094cc4e64552c76dfd4fe3b118b9312e0a8ec1/clips/settings-sign-out.gif)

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

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#actions-and-shortcuts) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/api/plugins.rs#L1225) · [plugin](commands.md#plugin)

- GIF · [The command palette finds an Echo action and a notification shows its response](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-plugin-action.gif)

### P58

**Act on music**

`Right click → Enter`

**Start** Album or track.

**Event** The user selects a plugin action in an album or track context menu.

**Response** The plugin receives the selected item. The menu shows only applicable actions that are idle.

**Check** If the package changed after the menu opened, the user repeats the selection.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#actions-and-shortcuts) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/api/plugins/background.rs#L641) · [context-menu](commands.md#context-menu) · [plugin](commands.md#plugin) · [Library](library.md)

### P59

**Run a service action**

`Shift+F10 · Right click · Enter`

**Start** Service item.

**Event** Right-click an item or press Shift+F10. Choose a plugin action.

**Response** The menu or like can change, or a link can open. In Shelf, bookmark a track, then an album. Reopen Bookmark to see the album.

**Check** Check the item under the pointer in search and the artist in the header. A late reply preserves the filter. Undeclared links stay blocked.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#handle-an-action-on-a-track-or-album) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/api/plugins.rs#L1201) · [plugin](commands.md#plugin) · [Music services](service.md)

- GIF · [Bookmark a track in Shelf, then replace it with an album](https://raw.githubusercontent.com/archhaze24/honeyamp-media/a4f72f015e64d7cc8f8e0a8e65b0d39dca5dbaee/clips/svc-bookmark.gif)

### P60

**Start a background task**

`Enter`

**Start** Command palette or music service.

**Event** Start a task in the palette or play music on a service's external player.

**Response** The palette adds Stop to the command. Input prompts appear even in full screen. Windows opens no console window.

**Check** Updating a plugin stops its tasks. Counter's monitor restarts if it was running and automatic startup is on. A manual stop still holds. Stopping a device task or using `:stop` restores the paused local queue.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#jobs-and-services) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/api/plugins/background.rs#L732) · [plugin](commands.md#plugin) · [Playback and audio](playback.md)

### P61

**Stop a task**

**Start** Plugin task.

**Event** Hover over the task indicator for the plugin's message. Click to stop the task or choose Stop for that task in the command palette.

**Response** The indicator disappears. A tool can still finish its current file after the stop request.

**Check** Stop Counter's monitor. Update it in Settings. With automatic startup on, it stays stopped until you run it, toggle that setting or reopen honeyamp.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#jobs-and-services) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/api/plugins/background.rs#L732) · [plugin](commands.md#plugin)

### P62

**Use a plugin panel**

`:plugin example.stripes show`

**Start** Install and enable Stripes from the guide.

**Event** Run the command. Tap Space and resize the window.

**Response** The white stripe moves one place. All four stripes stay visible. Esc or the close button stops the task.

**Check** Hold a key, switch windows, release it and return. The key stays up. Run `honeyamp cmd view 2` and press Space. The command fails and the stripe still moves.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#interactive-panels) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/panels.rs#L347)

### P63

**Open a web sign-in form**

`Enter`

**Start** Enabled Sandboxed plugin with a sign-in form.

**Event** Choose Sign in on the plugin page or run its login command.

**Response** The form names the plugin, its author if listed and the site for each field. The first field takes focus.

**Check** If the plugin can read saved values and tokens, the warning repeats here. Esc returns to Sign in or closes Settings when the command opened it.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#sign-in-with-a-plugin-form) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/session.rs#L144) · [plugin](commands.md#plugin)

- GIF · [Web Music rejects an empty field, then a sample sign-in moves focus to Open service](https://raw.githubusercontent.com/archhaze24/honeyamp-media/ee094cc4e64552c76dfd4fe3b118b9312e0a8ec1/clips/settings-web-sign-in.gif)

### P64

**Enter sign-in details**

`Enter · Tab · Shift+Tab`

**Start** Web sign-in form.

**Event** The user types or pastes a value, then presses Enter.

**Response** The form masks the value. Enter moves to the next field, then to Sign in.

**Check** Leave a required field empty. Submission returns focus there. Paste two lines and check that the old value cannot be saved. Each value accepts up to 2048 printable ASCII characters on one line.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#sign-in-with-a-plugin-form) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/session.rs#L109)

- GIF · [Web Music rejects an empty field, then a sample sign-in moves focus to Open service](https://raw.githubusercontent.com/archhaze24/honeyamp-media/ee094cc4e64552c76dfd4fe3b118b9312e0a8ec1/clips/settings-web-sign-in.gif)

### P65

**Save a web session**

`Enter`

**Start** All required fields filled.

**Event** Confirm Sign in.

**Response** The player saves the session in the system credential store. On the service's plugin page, Open service takes focus.

**Check** Allow access right away or after a delay. Sign out stays visible after restart. A command closes Settings on success. If the database is busy, retry without retyping.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#sign-in-with-a-plugin-form) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/session.rs#L161) · [Music services](service.md)

- GIF · [Web Music rejects an empty field, then a sample sign-in moves focus to Open service](https://raw.githubusercontent.com/archhaze24/honeyamp-media/ee094cc4e64552c76dfd4fe3b118b9312e0a8ec1/clips/settings-web-sign-in.gif)

### P66

**Open a music service**

`Enter`

**Start** An enabled music service's plugin page. After sign-in, Open service has focus.

**Event** Press Enter on Open service or click it.

**Response** Settings fades out over 150 ms. The service replaces the library tabs. Playback stays as it was.

**Check** Sign-in alone leaves the page open. Check a paused track and a playing one after switching sources in U01. If the package changed, check the error and reopen its page.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/plugins.md#music-sources) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/page.rs#L260) · [Music services](service.md) · [Route 10](routes.md#route-10) · [Route 11](routes.md#route-11)

- GIF · [Open service switches to Orbit while the local track keeps playing](https://raw.githubusercontent.com/archhaze24/honeyamp-media/552b0fd11d80c4b44d7cb8b80c3fbe5410d9b4cb/clips/settings-open-service.gif)

### P67

**Go online for sign-in**

`Enter · Esc`

**Start** Network access is off. An OAuth plugin needs sign-in.

**Event** Choose Network access on the plugin page.

**Response** Network opens with the switch focused. Press Enter to turn on access or go back to leave it off.

**Check** Use Back, Esc or `h` without changing the switch. Network access stays focused. Turn it on and return. Sign in takes focus. A service with a saved account offers Open service.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#network) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/page.rs#L249) · [Settings](settings.md)

- GIF · [The sign-in shortcut opens Network and Esc returns with access still off](https://raw.githubusercontent.com/archhaze24/honeyamp-media/552b0fd11d80c4b44d7cb8b80c3fbe5410d9b4cb/clips/settings-login-network.gif)
