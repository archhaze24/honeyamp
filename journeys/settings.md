# Settings

[Journeys](README.md) · [Routes](routes.md) · [Keys](keys.md) · [Commands](commands.md) · [Motion](motion.md) · [Guide](guide.md)

Navigation, edits, validation, resets and their effect on the player.

[Open the map](settings.canvas)

### S01

**Open settings**

`⌘/Ctrl+, · :settings`

**Start** Main window.

**Event** Choose Settings in the window menu.

**Response** The card rises 9 px over 320 ms. General takes focus. File errors appear in the card.

**Check** Finish setup or close any playlist dialog or plugin panel first. A second command cannot hide a confirmation.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#configuration) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/preferences.rs#L80) · [settings](commands.md#settings) · [Route 08](routes.md#route-08) · [Route 10](routes.md#route-10)

- GIF · [Settings starts to close, reopens and fades back to the library](https://raw.githubusercontent.com/archhaze24/honeyamp-media/897e8a9523c4b144f0fdbfd7bc7b80af6d1304eb/clips/settings-open.gif)

### S02

**Switch sections**

`j k · ↑ ↓ · Home · End`

**Start** General section.

**Event** Click a section or choose it with the arrow keys.

**Response** The selected section stays highlighted with the mouse. The current page fades out before the next heading appears. A full transition takes 250 ms.

**Check** Switch back mid-transition. The visible page keeps its position and opacity. Reduced motion switches instantly.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#configuration) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings.rs#L106) · [Route 08](routes.md#route-08)

- GIF · [Settings switches sections in both directions](https://raw.githubusercontent.com/archhaze24/honeyamp-media/a995f78302897dac77c182a5f25ea5abac5c81f0/clips/settings-panel.gif)
- GIF · [Sections switch before the previous transition finishes](https://raw.githubusercontent.com/archhaze24/honeyamp-media/a995f78302897dac77c182a5f25ea5abac5c81f0/clips/settings-quick.gif)

### S03

**Section menu**

`Enter`

**Start** Selected section.

**Event** The user presses Enter on a section in a window narrower than 610 px.

**Response** The section menu opens. Scroll past the highlighted section and press Enter to bring it back into view.

**Check** The user selects a section with the arrow keys and Enter or clicks it. Esc or a click outside cancels.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#configuration) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings.rs#L1343)

- GIF · [The section selection changes in a narrow window](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-narrow.gif)

### S04

**Focus settings**

`→ · l · Tab · Enter`

**Start** Selected section.

**Event** The user presses Tab in the section list.

**Response** The focus ring moves to the current setting or stays on the section if the list is empty. The section stays shaded while you use the mouse.

**Check** At the top level, Left, `h` or Esc returns to the sections. On a plugin page, the same keys return to its original list or search result.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#configuration) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings.rs#L1343) · [Plugins](plugins.md)

- GIF · [The focus outline resizes as it moves from sections to settings](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-cursor.gif)

### S05

**Move between settings**

`j k · Tab · Shift+Tab · Home · End`

**Start** Setting row.

**Event** Use j, Down or Tab to move down. Use k, Up or Shift+Tab to move up. Home and End select the first and last rows.

**Response** The outline follows the selection as the list scrolls. Moving past the last row returns to the first.

**Check** Click a setting name. The outline disappears. Tab returns to that setting. After gamepad input the footer shows assigned buttons until you press a key.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#configuration) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/scroll.rs#L84)

- GIF · [The focus outline resizes as it moves from sections to settings](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-cursor.gif)
- GIF · [Holding j scrolls through Gamepad settings and Home returns to the first row](https://raw.githubusercontent.com/archhaze24/honeyamp-media/64ffe4c40197e9b671f1ca1df69160e19ae0053c/clips/settings-scroll.gif)

### S06

**Scroll a column**

**Start** A section or a setting has keyboard focus.

**Event** The user scrolls a column with a mouse wheel or trackpad.

**Response** The wheel scrolls smoothly. The list follows the trackpad. If the selection is off screen, the first arrow key, j, k or Tab reveals it.

**Check** Hold j after scrolling past the selection. Release it and press j again to move. The same rule applies to Enter or l to edit and r to reset.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#configuration) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/scroll.rs#L307)

Motion without a recording · In Appearance, click Waveform and press Tab. The outline returns to Waveform. Press Home, scroll past the first setting and hold j. The list returns to that setting and stops.

### S07

**Search settings**

`/ · ⌘/Ctrl+F`

**Start** Any Settings section or plugin page.

**Event** Hold `/`, release it and type a setting name.

**Response** The field starts empty. Search finds labels, configuration keys, installed plugins and individual plugin settings.

**Check** Scroll before typing. Esc restores the original position. A query hides the Plugins tabs and actions such as Clear cached music.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#configuration) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings.rs#L1148) · [Plugins](plugins.md) · [Route 08](routes.md#route-08)

- GIF · [A search for filter jumps to a matching setting and back](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-search.gif)

### S08

**Focus results**

`Enter · Tab · Shift+Tab · ↓ ↑`

**Start** Settings search.

**Event** The user moves from the search field to the results.

**Response** Enter, Tab and Down select the first match. Shift+Tab and Up select the last. The outline returns even if you clicked the search field.

**Check** With no matches, focus stays in the field. Left or `h` returns to the query. Enter on a plugin opens its page. Enter on a matching setting edits that setting directly.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#configuration) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings.rs#L1343) · [Plugins](plugins.md) · [Route 08](routes.md#route-08)

- GIF · [A search for filter jumps to a matching setting and back](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-search.gif)

### S09

**Leave search**

`Esc`

**Start** The search field or the list of results has focus.

**Event** Press Esc.

**Response** Focus returns to the original row and scroll position, even after a scale change. If the row disappeared, focus returns to the sections.

**Check** After opening a plugin result, press Esc to restore the query and Esc again to leave search. In Modified, reset a different setting above the original row through search. Esc should return to the original setting.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#configuration) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings.rs#L138) · [Route 08](routes.md#route-08)

- GIF · [A search for filter jumps to a matching setting and back](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-search.gif)

### S10

**Choose a value**

`Enter · → · l`

**Start** Setting row.

**Event** The user presses Enter on a setting with several options.

**Response** The menu marks the current option. Esc closes it and restores focus to the row.

**Check** Arrow keys, `hjkl`, Tab and Shift+Tab cycle through options. Enter or a click saves the choice. Esc or a click outside cancels.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#configuration) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/view.rs#L980)

- GIF · [The button resizes when the filter order changes and resets](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-choice.gif)

### S11

**Edit a value**

`Enter · → · l`

**Start** Setting row.

**Event** The user presses Enter on a text or number field.

**Response** The player selects the value before the first frame. The field expands over 140 ms. Typing replaces the entire value.

**Check** Scroll the editor off screen and type. The field returns with your draft. Esc cancels.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#configuration) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings.rs#L862) · [Route 08](routes.md#route-08)

- GIF · [Typing replaces the selected number](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/replay-settings-selection-after.gif)
- GIF · [A number field shows an error, accepts a correction and resets](https://raw.githubusercontent.com/archhaze24/honeyamp-media/e38b748dd50a6590bf50daa0fc7fc88a6d38bdab/clips/settings-number.gif)
- GIF · [The shortcut fields expand and close without changes](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-shortcut.gif)

### S12

**Save a value**

`Enter · Tab · r`

**Start** Use ↑ or ↓ to select a section. Press → and select a number or text setting.

**Event** Press Enter to edit. Type a value and press Tab or Enter to save.

**Response** Focus stays on the saved row. Its outline grows to fit the default value. Press `r` to restore it.

**Check** Try 99999 in Previous restarts after. The editor stays open. Enter 7 instead and press Tab. The editor shrinks over 140 ms.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#configuration) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings.rs#L1648) · [Route 08](routes.md#route-08)

- GIF · [A number field shows an error, accepts a correction and resets](https://raw.githubusercontent.com/archhaze24/honeyamp-media/e38b748dd50a6590bf50daa0fc7fc88a6d38bdab/clips/settings-number.gif)

### S13

**Close settings**

`Esc · ⌘/Ctrl+,`

**Start** A section has focus.

**Event** Press Esc in the section list.

**Response** Settings fades out. The previous pane receives the next shortcut, even during the fade.

**Check** Esc backs out one level at a time. Ctrl+comma or ⌘+comma closes all of Settings. Press the same shortcut again during the fade. Settings reopens without a flash.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#applying-changes) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/view.rs#L1463) · [Window and focus](window.md) · [Route 08](routes.md#route-08)

- GIF · [Settings starts to close, reopens and fades back to the library](https://raw.githubusercontent.com/archhaze24/honeyamp-media/897e8a9523c4b144f0fdbfd7bc7b80af6d1304eb/clips/settings-open.gif)

### S14

**Find a language**

`Enter → /`

**Start** General section.

**Event** Open the language menu. Hold `/`, release it and type a language name.

**Response** Only the letters you typed filter the list. At 150% scale the scroll bar stays below the field.

**Check** With no matches, Enter, Tab, Up and Down keep the field active. Backspace broadens the search.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/getting-started.md#first-start) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings.rs#L181)

- GIF · [Backspace restores the language list for another selection](https://raw.githubusercontent.com/archhaze24/honeyamp-media/a995f78302897dac77c182a5f25ea5abac5c81f0/clips/settings-language.gif)

### S15

**Change language**

`↑ ↓ → Enter`

**Start** Language search.

**Event** Select a language and press Enter.

**Response** Labels change immediately. The `system` option follows the system language.

**Check** Esc closes the menu. On Language, r restores the system language. With a plugin page open, run `honeyamp cmd language ru` in a terminal. If signed in, Sign out changes to Выйти.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/getting-started.md#first-start) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/rows.rs#L714) · [language](commands.md#language)

- GIF · [Backspace restores the language list for another selection](https://raw.githubusercontent.com/archhaze24/honeyamp-media/a995f78302897dac77c182a5f25ea5abac5c81f0/clips/settings-language.gif)

### S16

**Launch at login**

`Enter`

**Start** General. Hidden in demo mode.

**Event** The user enables launch at login.

**Response** Settings and the tray show the same choice. In Flatpak, the switch keeps its last state until the desktop replies.

**Check** Cancel the prompt. The switch stays off. Change startup from the tray while editing a folder list. Your edits stay.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/linux.md#launch-at-login) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/preferences.rs#L156) · [launch-at-login](commands.md#launch-at-login)

### S17

**Repeat setup**

`Enter`

**Start** General. Unavailable in demo mode.

**Event** Select Reopen setup.

**Response** The first step replaces Settings. It restores saved folders, language and background choices.

**Check** Try ? then Esc. Close discards the new language and permission choices, even after a failed save. Folder changes take effect immediately.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/getting-started.md#first-start) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/preferences.rs#L123) · [First launch](start.md)

- GIF · [Reopen setup in General returns to the choice of folders or music services](https://raw.githubusercontent.com/archhaze24/honeyamp-media/3dfb6026819ef6f03b591bd405669fce0c6093fe/clips/settings-repeat.gif)

### S18

**Library folders**

`Enter`

**Start** Library section.

**Event** The user opens the folder editor.

**Response** The dialog opens with focus on Add. Esc closes it and brings the folder row back into focus.

**Check** Cancel while the dialog is opening. Reopen it and check the folder list.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#library) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings.rs#L862)

- GIF · [The folder list opens and the focus outline moves between buttons](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-folders.gif)

### S19

**Add folders**

`Enter`

**Start** Folder list.

**Event** The user selects several folders in the system picker.

**Response** Only new paths enter the draft. The focus ring moves to the save button.

**Check** Canceling the picker preserves the draft. Errors appear in the dialog.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#library) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/preferences.rs#L123) · [library-add](commands.md#library-add)

### S20

**Remove a path**

`↑ ↓ → Enter`

**Start** Folder list.

**Event** The user clicks the remove button beside a folder.

**Response** The path disappears from the draft. Files stay on disk.

**Check** Scroll past the selected folder and press Enter. It reappears. Press Enter again to remove it. Esc discards the change.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#library) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings.rs#L993) · [library-remove](commands.md#library-remove)

- GIF · [A pending folder removal is canceled before the reset prompt opens](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-folder-edit.gif)
- GIF · [Saving the list without the last folder starts the scan indicator](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-folder-save.gif)

### S21

**Save folders**

`Tab → Enter`

**Start** Folder list.

**Event** The user confirms the new folder list.

**Response** The Library section shows scan progress.

**Check** If writing fails, the dialog stays open with all edits intact.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#library) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/preferences.rs#L220) · [Library](library.md)

- GIF · [Saving the list without the last folder starts the scan indicator](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-folder-save.gif)

### S22

**Reset folders**

`r → Right → Enter`

**Start** Library section.

**Event** On Music folders, press r, then Right and Enter.

**Response** The player saves an empty list and updates the library. Music stays on disk.

**Check** Enter or Esc cancels by default. After a confirmed reset the library stays empty on restart.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#library) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings.rs#L1148)

- GIF · [A pending folder removal is canceled before the reset prompt opens](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-folder-edit.gif)
- GIF · [Confirming a reset of all folders triggers a library recount](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-folder-reset.gif)

### S23

**MusicBrainz warnings**

`Enter`

**Start** MusicBrainz warnings are off by default.

**Event** Open Settings → Library and turn on Tag warnings.

**Response** The switch moves over 180 ms. Missing MusicBrainz IDs and matches by name appear on affected albums.

**Check** Check that the choice survives a restart. Turn it off again. Other tag warnings stay visible.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#library) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-core/src/config/preferences.rs#L45) · [musicbrainz-warnings](commands.md#musicbrainz-warnings)

- GIF · [A change marker appears when warnings switch and clears on reset](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-switch.gif)

### S24

**Match order**

`Enter`

**Start** Library section.

**Event** The user selects `view` in the filter order menu.

**Response** The button changes width over 240 ms. Matches follow the tab's order.

**Check** Esc cancels. Pressing `r` restores `relevance`.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#library) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-core/src/config/preferences.rs#L82) · [filter-order](commands.md#filter-order) · [Search and commands](search.md)

- GIF · [The button resizes when the filter order changes and resets](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-choice.gif)

### S25

**Window tint**

`Enter`

**Start** Appearance section.

**Event** The user enables window tinting.

**Response** The switch moves over 180 ms. The window takes its colors from the current cover.

**Check** Toggling the switch again removes the tint.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#appearance) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-core/src/config/preferences.rs#L48)

### S26

**Interface scale**

`Enter`

**Start** Appearance section.

**Event** The user chooses a scale between 75% and 150%.

**Response** The interface resizes. The selected row stays visible.

**Check** Set `:ui-scale 123` and confirm 123% with Enter. Open Sound with `:eq` and Tab to a field. Set `:ui-scale 150`. The field stays visible. Close Sound. In a short player window, press `f`. The current line stays visible. Even without lyrics, clicking the waveform only seeks. Press `r` in the scale menu to restore 100%.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#appearance) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/rows.rs#L663) · [ui-scale](commands.md#ui-scale)

### S27

**Interface font**

`Enter → Tab`

**Start** Appearance section.

**Event** The user types a font family name and presses Tab.

**Response** The interface font changes immediately.

**Check** The player rejects an empty name. Pressing `r` restores Inter.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#appearance) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-core/src/config/preferences.rs#L168)

### S28

**Reduce motion**

`Enter`

**Start** Appearance section.

**Event** The user enables reduced motion.

**Response** The focus ring moves instantly between rows. Long labels appear truncated.

**Check** Toggling the switch again restores the previous setting. The system's reduced motion preference also affects transitions.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#appearance) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-core/src/config/preferences.rs#L51)

- GIF · [The selection moves between rows with reduced motion on and off](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-reduced.gif)
- GIF · [Reduced motion changes word color without movement](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/lyricsfile-reduce.gif)

### S29

**Full screen mode**

`Enter`

**Start** Appearance section.

**Event** The user selects `auto`, `native` or `borderless`.

**Response** On macOS the new mode applies the next time the window enters full screen.

**Check** On a display with a notch, `auto` uses `borderless`. The macOS View menu opens `native` mode.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#appearance) · [Window and focus](window.md)

### S30

**Track waveform**

`Enter`

**Start** Appearance section.

**Event** The user toggles the waveform.

**Response** The switch moves over 180 ms. The seek bar changes appearance.

**Check** Toggling the waveform again restores the previous view.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#appearance) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-core/src/config/preferences.rs#L53) · [toggle-waveform](commands.md#toggle-waveform)

### S31

**Spectrum**

`Enter`

**Start** Appearance section.

**Event** The user enables the spectrum.

**Response** The spectrum stays hidden up to a panel width of 1150 logical pixels and fades in by 1180. In `saver` it stays hidden at any width.

**Check** At 1120×720 even `full` hides the spectrum. At 1360×780 `full` shows it and `saver` hides it.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#appearance) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-core/src/config/preferences.rs#L54) · [toggle-spectrum](commands.md#toggle-spectrum) · [Playback and audio](playback.md)

### S32

**Side panel gestures**

`Enter`

**Start** Settings → Appearance → Trackpad.

**Event** Enable Swipe for sidebars. Swipe inward from either edge with two fingers.

**Response** Release to open the panel. Swipe outward inside the panel to close it.

**Check** Reset this gesture with `r`. It defaults to on for Mac and Windows precision touchpads and off on Wayland.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#appearance)

### S33

**Tab gestures**

`Enter`

**Start** Settings → Appearance → Trackpad.

**Event** Enable Swipe between views. Swipe with two fingers over the library grid.

**Response** Left opens the next view and right the previous one. Follow the grid on Windows and Wayland, your fingers on Mac.

**Check** Reset this gesture with `r`. It defaults to on for Mac and Windows precision touchpads and off on Wayland.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#appearance)

### S34

**Track gestures**

`Enter`

**Start** Settings → Appearance → Trackpad.

**Event** Enable Swipe between tracks. Swipe with two fingers over the playing cover, title or full screen lyrics.

**Response** Left runs Next, right runs Previous. Follow the cover on Windows and Wayland, your fingers on Mac.

**Check** Reset this gesture with `r`. It defaults to on for Mac and Windows precision touchpads and off on Wayland.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#appearance) · [Playback and audio](playback.md)

### S35

**Pause at zero**

`Enter · Esc · - · + · Space · m · r`

**Start** Open Settings with `⌘,` on Mac or `Ctrl+,` on PC. Select Playback with ↑ or ↓ and press →.

**Event** Turn on Pause at zero volume with Enter. Press Esc twice. While a track plays, press `-` until the volume reaches zero.

**Response** Playback pauses. Press `+` to raise the volume, then Space to resume. Muting with `m` alone does not pause playback.

**Check** Return to the same setting. Press `r` to switch it off. The outline should shrink without crossing the text.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#playback) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-core/src/player/core.rs#L3011) · [Playback and audio](playback.md)

- GIF · [Turn on Pause at zero volume and reset it with r](https://raw.githubusercontent.com/archhaze24/honeyamp-media/e38b748dd50a6590bf50daa0fc7fc88a6d38bdab/clips/settings-toggle-reset.gif)

### S36

**Previous track threshold**

`Enter → Tab · [`

**Start** Two tracks are queued. Previous restarts after is set to 7 seconds.

**Event** Press `[` five seconds into the second track.

**Response** The first track plays. After the threshold, Previous restarts the current track.

**Check** Reset the setting to 3 seconds with `r`. Press `[` at the same point in the second track. It restarts.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#playback) · [Playback and audio](playback.md) · [Route 08](routes.md#route-08)

- GIF · [A number field shows an error, accepts a correction and resets](https://raw.githubusercontent.com/archhaze24/honeyamp-media/e38b748dd50a6590bf50daa0fc7fc88a6d38bdab/clips/settings-number.gif)

### S37

**Listen fraction**

`Enter → Tab`

**Start** Playback section.

**Event** The user sets a track fraction above 0 and at most 1.

**Response** The player counts a listen at that fraction unless the time threshold comes first.

**Check** Pressing `r` restores `0.5`.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#playback)

### S38

**Listen duration**

`Enter → Tab`

**Start** Playback section.

**Event** The user sets a threshold between 1 ns and 86400 seconds.

**Response** The player counts a listen at that time unless the fraction threshold comes first.

**Check** Pressing `r` restores 240 seconds.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#playback)

### S39

**End of queue**

`Enter`

**Start** Queue section.

**Event** The user chooses what happens after the last track.

**Response** The label changes. At the end of the queue the player stops or plays the next album or a random album.

**Check** Pressing `r` restores the stop action.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#playback) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-core/src/config/preferences.rs#L82) · [Queue](queue.md)

### S40

**Playlist access**

`Enter`

**Start** Queue section.

**Event** The user disables playlists.

**Response** Local playlists disappear. Trying to download a playlist points back to Settings → Queue → Playlists before any tracks download.

**Check** P still opens the service picker on supported tracks. Enable Playlists again to restore local lists and downloads.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#library) · [Selections and playlists](playlists.md)

### S41

**Normalization**

`Enter`

**Start** Audio section.

**Event** The user chooses `auto` for tracks with ReplayGain or R128 tags.

**Response** The player uses album gain for an entire album in order and track gain otherwise.

**Check** Normalization requires ReplayGain or R128 tags. Pressing `r` restores `auto`.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#loudness)

### S42

**Preamp**

`Enter → Tab`

**Start** Audio section.

**Event** The user sets preamp gain between −30 and 30 dB.

**Response** The player adds the offset to the gain for tracks with normalization tags.

**Check** Pressing `r` restores 0 dB.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#loudness)

### S43

**R128 offset**

`Enter → Tab`

**Start** Audio section.

**Event** The user sets the R128 offset between −30 and 30 dB.

**Response** The offset changes gain for Opus R128 tags.

**Check** Pressing `r` restores 5 dB. The user sets the offset to 0 for tags relative to −18 LUFS.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#loudness)

### S44

**Clipping protection**

`Enter`

**Start** Audio section.

**Event** The user enables clipping protection.

**Response** The player limits gain based on the track peak.

**Check** A separate limit applies if the peak is unknown. Pressing `r` enables protection.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#loudness)

### S45

**Unknown peak limit**

`Enter → Tab`

**Start** Audio section.

**Event** The user sets a limit between 0 and 30 dB with clipping protection on.

**Response** The player caps gain at this value until it knows the peak.

**Check** The limit requires clipping protection. Pressing `r` restores 6 dB.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#loudness)

### S46

**Output delay**

`Enter → Tab`

**Start** Audio section.

**Event** The user sets `auto` or a delay between 0 and 2000 ms.

**Response** The track position, lyrics and spectrum account for the delay. The `auto` setting uses the system estimate.

**Check** Pressing `r` restores the system estimate. The `output-delay` command adjusts the current device separately.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#output-delay) · [output-delay](commands.md#output-delay) · [Lyrics and Now Playing](lyrics.md)

### S47

**Network access**

`Enter`

**Start** Network section.

**Event** Toggle Network access.

**Response** Turning off Network access pauses online streams and stops new requests in honeyamp and sandboxed plugins. Offline copies keep playing. External plugins can still connect.

**Check** Run `honeyamp cmd network off` in a terminal. The switch updates. Press r. It stays off. Enter allows approved plugins to reconnect. Back returns to the plugin if you came from one.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#go-offline) · [network](commands.md#network) · [Plugins](plugins.md) · [Route 07](routes.md#route-07) · [Route 10](routes.md#route-10) · [Route 20](routes.md#route-20)

### S48

**Music cache limit (GiB)**

`Enter → Tab`

**Start** Settings → Network.

**Event** Press Enter, type a limit of 0 to 65535 GiB and press Tab to save.

**Response** Zero clears the ordinary music cache and stops filling it. Playback continues. Copies saved with Keep offline stay on disk.

**Check** Check the open album in Offline. Its count drops as cached tracks disappear. Restart to check the limit. Press r on the row to restore 5 GiB.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#clear-streamed-music-and-covers) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-core/src/media_cache.rs#L112) · [Music services](service.md)

### S49

**Stream analysis**

`Enter`

**Start** Settings → Network. The server allows caching and the audio cache has room for the track.

**Event** Turn on Analyse full streamed tracks.

**Response** The player can download the whole current track for the waveform and spectrum, even on pause.

**Check** With Data Saver on, pause a new stream. Watch the waveform fill. Turn analysis off. New streams show dots ahead of playback. Play a saved track from its online album. Its full waveform still appears.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#network) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-core/src/player/preload.rs#L37)

### S50

**Data saver**

`Enter`

**Start** Network section.

**Event** The user enables data saver.

**Response** The player pauses daily update checks and automatic offline downloads, including covers and lyrics. It preloads fewer tracks and lists and waits longer to search.

**Check** Playlist pages and likes load as you scroll. Search waits 550 ms. AutoEq skips background downloads. Try Find headphones manually. Disable Analyse full streamed tracks to stop waveform downloads while paused.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#network) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-core/src/player/preload.rs#L37) · [data-saver](commands.md#data-saver) · [Playback and audio](playback.md) · [Window and focus](window.md)

### S51

**Artist photos**

`Enter`

**Start** Network section.

**Event** The user disables artist photos.

**Response** Photo requests stop. The grid and search show cover art. The cache stays on disk.

**Check** The built-in provider needs network access and permission for Artist Pictures. Review it on the Installed tab in Plugins.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#network) · [artist-pictures](commands.md#artist-pictures) · [Plugins](plugins.md) · [Music services](service.md)

### S52

**Clear cached music**

`Enter`

**Start** Restart with Network access off. In Settings → Network, check that the music cache is above 0 B.

**Event** Select Clear cached music with the arrows and scroll it out of view with the wheel.

**Response** Enter reveals the button. Press Enter again to clear the music cache once.

**Check** The cache drops to 0 B. Saved lists keep every row and count fewer available tracks. Keep offline copies and playback stay intact. Online playback can refill the cache.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#clear-streamed-music-and-covers) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings.rs#L583) · [Music services](service.md) · [Route 18](routes.md#route-18)

### S53

**Clear cached covers and metadata**

`Enter`

**Start** Browse albums in a service and play a track that supports caching. Turn off Network access and restart.

**Event** In Settings → Network, check both sizes exceed 0 B. Select Clear cached covers and metadata with the arrows. Scroll it out of view with the wheel.

**Response** Enter reveals it. Press Enter again to clear covers and saved pages such as search results.

**Check** The size beside this button drops to 0 B and stays there. The music size stays the same.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#clear-streamed-music-and-covers) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/view.rs#L672)

### S54

**Global search shortcut**

`Enter → Tab`

**Start** Keyboard section.

**Event** The user enters a global search shortcut and presses Tab.

**Response** The player saves a single key with modifiers. The shortcut takes effect after a restart.

**Check** Sequences are invalid. Wayland requires the Global Shortcuts portal.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#keymap) · [search-popup](commands.md#search-popup) · [Search and commands](search.md)

### S55

**Command palette shortcut**

`Enter → Tab`

**Start** Keyboard section.

**Event** The user changes the primary palette shortcut.

**Response** A conflict message names the command that uses the shortcut. The player stores the other shortcut, App modifier+Shift+P, separately.

**Check** Pressing `r` restores `:`.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#keymap) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-core/src/config/advanced.rs#L42) · [command-palette](commands.md#command-palette) · [CLI and API](automation.md)

- GIF · [The shortcut fields expand and close without changes](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-shortcut.gif)

### S56

**Help shortcut**

`Enter → Tab`

**Start** Keyboard section.

**Event** The user enters a help shortcut and presses Tab.

**Response** The shortcut opens help. A prefix shared with another sequence causes an error.

**Check** Does the player report prefix conflicts? Pressing `r` restores `?`.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#keymap) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-core/src/config/advanced.rs#L119) · [help](commands.md#help)

- GIF · [The shortcut fields expand and close without changes](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-shortcut.gif)

### S57

**Leader key**

`Enter → Tab`

**Start** In Settings → Keyboard, select Leader key.

**Event** Press Enter, replace the current value with an unused character such as `;` and press Tab.

**Response** With `;` as the leader, `;f` opens search. The old `,f` shortcut stops working.

**Check** Edit the row again. Type `g` and press Tab. The field stays open because `g` starts other shortcuts. Esc cancels the edit. Press `r` on the row to restore the comma.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#keymap)

### S58

**App modifier**

`Enter`

**Start** Keyboard section.

**Event** The user selects `alt`, `ctrl` or `super` on Windows or Linux.

**Response** App shortcuts use the selected modifier. macOS hides this row and uses Command.

**Check** Try Ctrl+Shift+F or Super+Shift+F. With Ctrl, Alt+Enter and Alt+1 through 4 still act on search results. With Super, use Super there too. The desktop can intercept Super.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#keymap)

### S59

**Add a link**

`Enter`

**Start** Links section.

**Event** The user clicks the add button in Links.

**Response** The form rises 9 px over 180 ms. The cursor appears in the name field.

**Check** Esc or Cancel closes the draft.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#links) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings.rs#L862)

- GIF · [Two fields define a new sample link](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-link.gif)

### S60

**Save a link**

`Enter → Enter`

**Start** New link form.

**Event** The user types a name and URL and presses Enter after each.

**Response** A row appears with the template and a remove button.

**Check** An empty field gets focus. Invalid URLs keep the draft open. Editing clears the error.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#links) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings.rs#L993)

- GIF · [Two fields define a new sample link](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-link.gif)

### S61

**Rename a link**

`Enter → Tab`

**Start** Links section.

**Event** The user edits the link name and presses Tab.

**Response** The link label changes under the current track.

**Check** Esc cancels the edit. Links hide the `r` reset action.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#links) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-core/src/config/advanced.rs#L65) · [Lyrics and Now Playing](lyrics.md)

### S62

**URL template**

`Enter → Tab`

**Start** Links section.

**Event** The user edits a URL with `{artist}` and `{title}` and presses Tab.

**Response** The player fills the URL with track tags. Unknown tags and unmatched braces cause errors.

**Check** If the track lacks a required tag, the link is unavailable.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#links)

### S63

**Remove a link**

`Enter → Right → Enter`

**Start** Links section.

**Event** Activate Remove beside the link. Press Right, then Enter to confirm.

**Response** The name and template disappear together.

**Check** Cancel starts selected. Enter or Esc keeps the link.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#links) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings.rs#L993)

- GIF · [A sample link disappears after confirmation](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-unlink.gif)

### S64

**Power mode**

`Enter`

**Start** Advanced settings.

**Event** The user selects `auto`, `full` or `saver`.

**Response** In `auto` the frame rate depends on the power source. In `full` the configured rates apply. In `saver` the spectrum disappears.

**Check** Choosing `full` restores the configured rates without power saving. Pressing `r` restores `auto`.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#frame-rates-and-battery) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-core/src/config/preferences.rs#L82) · [power-mode](commands.md#power-mode)

### S65

**Background frame rate**

`Enter → type a limit → Tab`

**Start** Settings → Advanced → Inactive frame rate.

**Event** Press Enter, type `auto` or 1 to 240 frames per second and press Tab. Switch to another app.

**Response** Animations follow the new limit right away. Other updates follow it after you close and reopen the window.

**Check** Leave the lyrics visible beside another app. At 9 frames per second the highlight moves in larger steps. Press `r` on the row to restore `auto`. On battery, expect a limit of 30 frames per second unless you chose `:power-mode full`.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#background-windows)

### S66

**Modified settings**

`↑ ↓`

**Start** Selected section.

**Event** The user opens Modified.

**Response** The list includes changed plugin settings, provider choices and built-in permissions. If all values match their defaults, focus stays in the sections.

**Check** Change Previous restarts after. Reset preferences appears above the list. If only plugin options differ, the button stays hidden.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#configuration) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/rows.rs#L754) · [Plugins](plugins.md) · [Route 08](routes.md#route-08)

- GIF · [Cancel closes the reset prompt and preserves all settings](https://raw.githubusercontent.com/archhaze24/honeyamp-media/3dfb6026819ef6f03b591bd405669fce0c6093fe/clips/settings-modified.gif)
- GIF · [Resetting one setting removes its row from the modified list](https://raw.githubusercontent.com/archhaze24/honeyamp-media/3dfb6026819ef6f03b591bd405669fce0c6093fe/clips/settings-reset-one.gif)

### S67

**Reset one setting**

`r`

**Start** Modified.

**Event** Press `r` on a changed setting.

**Response** Resetting a plugin setting restores its default. The row disappears. Resetting the last value returns focus to the sections.

**Check** Folders and built-in plugin permissions need confirmation. Esc keeps the current value. Edit links and network access directly.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#configuration) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings.rs#L1148) · [Plugins](plugins.md) · [Route 08](routes.md#route-08)

- GIF · [Resetting one setting removes its row from the modified list](https://raw.githubusercontent.com/archhaze24/honeyamp-media/3dfb6026819ef6f03b591bd405669fce0c6093fe/clips/settings-reset-one.gif)

### S68

**Reset preferences**

`Enter → Right → Enter`

**Start** Modified.

**Event** Press Enter on Reset preferences. Press Right, then Enter to confirm.

**Response** Player settings such as the cache limit return to their defaults. Network access, folders, launch at login, shortcuts and links stay as they were.

**Check** Enter alone cancels. Confirming keeps plugin settings, permissions, accounts and provider choices.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#configuration) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/preferences.rs#L220) · [Plugins](plugins.md)

- GIF · [Cancel closes the reset prompt and preserves all settings](https://raw.githubusercontent.com/archhaze24/honeyamp-media/3dfb6026819ef6f03b591bd405669fce0c6093fe/clips/settings-modified.gif)

### S69

**Open the configuration file**

`c · ,o · :open-config`

**Start** Selected section.

**Event** Press `c` in Settings or choose Open config.toml.

**Response** The editor opens `config.toml` as it is, even if it contains errors. A new file uses the default values.

**Check** If the player cannot create the file, Settings shows an error. Existing files stay intact.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#editing-the-file) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/preferences.rs#L123) · [open-config](commands.md#open-config)

### S70

**Reload settings**

`,r · :reload-config`

**Start** Configuration editor.

**Event** The user saves the file and runs `:reload-config` in the main window.

**Response** A valid reload scans the new folder list, even if empty. A failed reload keeps the current settings.

**Check** At startup, an invalid file keeps cached folders, disables network and pauses history sync. A missing or empty file uses the defaults, including network on after setup.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#applying-changes) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-core/src/player/core.rs#L3967) · [reload-config](commands.md#reload-config) · [CLI and API](automation.md)

### S71

**Highlight a value**

**Start** Setting row.

**Event** The user hovers over a value button.

**Response** The highlight fades in over 180 ms.

**Check** Moving the pointer away or pressing an arrow key clears the highlight.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#appearance) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/view.rs#L192)

- GIF · [The pointer takes over button highlighting after keyboard navigation](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-hover.gif)

### S72

**Value tooltip**

**Start** Setting row.

**Event** The user holds the pointer over a truncated label.

**Response** After a delay a tooltip shows the full text.

**Check** Moving the pointer away hides the tooltip. Short button labels have no tooltip.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#appearance) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings/view.rs#L460)

- GIF · [A tooltip reveals the full value of a truncated setting](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/settings-tip.gif)

### S73

**Show synced lyrics only**

`Enter · r`

**Start** Open Settings → Playback. The switch is off by default.

**Event** Select Synced lyrics only. Press Enter to turn it on.

**Response** Untimed lyrics disappear. Search and the filter in each local library tab skip those lines. Titles and artists still match.

**Check** Restart and return to Settings → Playback. The switch should still be on. Press Enter to turn it off or `r` to reset it to off. Untimed lyrics return, even while paused.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#playback) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-core/src/config/preferences.rs#L59) · [Lyrics and Now Playing](lyrics.md) · [Search and commands](search.md) · [Route 07](routes.md#route-07)

- GIF · [Hide untimed lyrics from a paused track in Settings → Playback](https://raw.githubusercontent.com/archhaze24/honeyamp-media/d15ecf619632ae886e0f42e81f01d4fad02911e4/clips/synced-lyrics.gif)

### S74

**A temporary network change**

`:network off`

**Start** Network access is on. The settings file `config.toml` ends with an extra line, `[unfinished`.

**Event** In the main window, type `:network off` and press Enter.

**Response** The warning says "off for this session" and shows the problem line. The file stays intact.

**Check** Press `,o` to open the file. Fix the line and save. Here, delete `[unfinished`. In honeyamp, repeat `:network off`, then `,o`. Check for `enabled = false` under `[network]`.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/configuration.md#go-offline) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-core/src/player/core.rs#L3197) · [network](commands.md#network)

- GIF · [Network access turns off for this session. Repeating the command after fixing config.toml saves the change.](https://raw.githubusercontent.com/archhaze24/honeyamp-media/37011b45a1e556af93df8ceb0ab48c2f3b7f72ea/clips/network-save-session.gif)

### S75

**Choose a sound preset**

`Enter · / · p · Esc`

**Start** An output on this computer.

**Event** Open Audio and select Preset.

**Response** Press / to filter, then select a preset. Press p on the setting to edit it in Sound.

**Check** Save an EQ with Auto on. Choose a built-in preset. Check its name and fixed preamp in Sound. Select your copy to restore Auto. Cancel with Esc. Playback elsewhere disables the picker.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#presets-and-headphones) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/settings.rs#L918) · [eq](commands.md#eq) · [Playback and audio](playback.md)

### S76

**Check for updates daily**

`Enter · r`

**Start** Settings → Network.

**Event** Select Check for updates daily and press Enter.

**Response** With network access on, honeyamp checks GitHub for a stable release at most once in 24 hours. Data Saver pauses automatic checks.

**Check** Restart within a day. No second request. Press r to reset the enabled switch. It stays off after restart. Switch on Data Saver during a daily check. A manual check in About still works.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/getting-started.md#check-for-updates) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/updates.rs#L94) · [Window and focus](window.md) · [First launch](start.md)
