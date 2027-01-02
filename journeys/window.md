# Window and focus

[Journeys](README.md) · [Routes](routes.md) · [Keys](keys.md) · [Commands](commands.md) · [Motion](motion.md) · [Guide](guide.md)

Panels, focus, shortcuts, window size and background playback.

[Open the map](window.canvas)

### W01

**Cycle focus**

`Tab · Shift+Tab`

**Start** Grid, queue or left panel.

**Event** The user presses Tab or Shift+Tab.

**Response** Focus cycles between panels. A click hides the keyboard cursor but keeps the open album outlined. Tab moves focus or reveals an offscreen cursor first.

**Check** Switching panels clears the selection and keeps the queue. Esc returns to the grid. A dialog or plugin panel keeps focus after `honeyamp cmd focus-next`.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#moving-between-areas) · [focus-next](commands.md#focus-next) · [focus-previous](commands.md#focus-previous)

- GIF · [Tab and Shift+Tab move between the grid, queue and lyrics](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/window-tab.gif)

### W02

**Move focus by direction**

`Ctrl+H/L · Ctrl+J/K`

**Start** Main window.

**Event** Press Ctrl+H for the left panel, Ctrl+L for the queue or Ctrl+J or Ctrl+K for the grid.

**Response** Clicking a cover replaces the keyboard cursor with a dim outline on the open album. Arrows, hjkl and focus shortcuts bring back the keyboard cursor.

**Check** Click a cover. Pause and both side mouse buttons leave the outline dim. Press j to move the outline to the first track. Click the player bar and press gq. The queue cursor returns.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#moving-between-areas) · [focus](commands.md#focus) · [goto-lyrics](commands.md#goto-lyrics) · [goto-queue](commands.md#goto-queue)

- GIF · [Holding Ctrl and pressing H, L, J or K moves focus between panels](https://raw.githubusercontent.com/archhaze24/honeyamp-media/50bae57438ef8a8e91d84d75b36873b148bb9226/clips/window-focus.gif)

### W03

**Toggle a side panel**

`,h · ,l`

**Start** The grid has focus with both panels beside it.

**Event** Press comma then h for the left panel, or comma then l for the queue. The title bar has a button for each panel.

**Response** The whole panel slides to the window edge. Covers move between rows and stay visible until they leave the grid.

**Check** Toggle the panel again before it closes. The covers reverse from their current positions. The next arrow key moves the grid selection.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#moving-between-areas) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-ui/src/album_grid/model.rs#L3269) · [toggle-panel](commands.md#toggle-panel) · [Library](library.md) · [Route 09](routes.md#route-09)

- GIF · [The left panel closes, opens and reverses direction during a quick toggle](https://raw.githubusercontent.com/archhaze24/honeyamp-media/f1714ed4485d19f0b858bfbfd860fef1e0e82303/clips/window-panel.gif)
- GIF · [The queue closes, opens and reverses direction as the grid changes width](https://raw.githubusercontent.com/archhaze24/honeyamp-media/f1714ed4485d19f0b858bfbfd860fef1e0e82303/clips/window-right.gif)

### W04

**Panels in narrow windows**

`Esc`

**Start** A track is loaded in a narrow window.

**Event** Press comma then l to open the queue or comma then h to open lyrics.

**Response** The panel covers the grid. Esc returns to the grid. If you marked queue items or selected a link, press Esc twice.

**Check** From the grid, press f, then comma and l to open the queue behind lyrics. Esc reveals the queue. Pick a track with ↑ or ↓ and press Enter to play it.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#moving-between-areas) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/mod.rs#L904) · [close](commands.md#close) · [toggle-panel](commands.md#toggle-panel) · [Queue](queue.md) · [Lyrics and Now Playing](lyrics.md) · [Route 09](routes.md#route-09)

- GIF · [The queue and lyrics each cover the grid until Esc closes the panel](https://raw.githubusercontent.com/archhaze24/honeyamp-media/6f0b8debc536db6b7e2c5f20df0e6e256274c999/clips/window-narrow.gif)
- GIF · [The layout switches modes as the window width changes](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/replay-pointer-resize.gif)
- GIF · [The layout resizes with reduced motion enabled](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/replay-pointer-resize-reduced.gif)
- GIF · [Esc reveals the queue and Enter plays the highlighted track](https://raw.githubusercontent.com/archhaze24/honeyamp-media/6f0b8debc536db6b7e2c5f20df0e6e256274c999/clips/focus-full-queue.gif)
- GIF · [Reversing the first swipe keeps the grid visible. Two more swipes open and close the lyrics](https://raw.githubusercontent.com/archhaze24/honeyamp-media/6f0b8debc536db6b7e2c5f20df0e6e256274c999/clips/window-swipe.gif)

### W05

**Switch layouts**

**Start** A track is loaded and the left panel is open. The grid has focus and no marks.

**Event** The user narrows the window until the left panel no longer fits.

**Response** Lyrics fill the window. The playback buttons move to their new position or fade in place with reduced motion.

**Check** Widen the window while the controls move. One Play button stays visible. Repeat from the queue. It keeps focus.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/browsing.md#moving-between-areas) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/mod.rs#L955) · [Lyrics and Now Playing](lyrics.md) · [Route 09](routes.md#route-09)

- GIF · [Player buttons hide and return smoothly as the window resizes](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/bar-compact.gif)
- GIF · [The layout switches modes as the window width changes](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/replay-pointer-resize.gif)
- GIF · [The layout resizes with reduced motion enabled](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/replay-pointer-resize-reduced.gif)
- GIF · [The lyrics fill the narrow window and return to the left panel as the window widens](https://raw.githubusercontent.com/archhaze24/honeyamp-media/f1714ed4485d19f0b858bfbfd860fef1e0e82303/clips/window-expand.gif)

### W06

**Hidden tabs**

`More → j k → Enter`

**Start** Tabs overflow the window.

**Event** Click More or the arrow on the current tab in a narrow window. Hold j or k to move. Enter opens the tab.

**Response** The list scrolls under the highlight. The selected tab replaces the current view.

**Check** Scroll past the highlight with the wheel. Enter reveals it first. Esc closes the menu. Use gv to include visible tabs too.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/keyboard.md#choosing-a-tab) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/views.rs#L165) · [view](commands.md#view)

- GIF · [More opens a hidden tab](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/window-more.gif)
- GIF · [Hold j and then k in a long list of hidden tabs](https://raw.githubusercontent.com/archhaze24/honeyamp-media/b1898255d88c1bf10dae1a31c4635a161a260059/clips/window-more-scroll.gif)
- GIF · [Use the wheel to scroll past the highlighted tab and press Enter to bring it back](https://raw.githubusercontent.com/archhaze24/honeyamp-media/b1898255d88c1bf10dae1a31c4635a161a260059/clips/window-more-reveal.gif)

### W07

**Window menu**

`⋯ · Home · End`

**Start** Main window.

**Event** The user clicks ⋯ to the right of the tabs.

**Response** The menu offers search, Sound, settings, files and help.

**Check** Select Sound and close it with Esc. Reopen the menu. Home and End highlight the first and last items. Esc closes the menu.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/keyboard.md#context-menus) · [eq](commands.md#eq) · [Route 08](routes.md#route-08)

- GIF · [The header menu opens and the selection moves between items](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/window-menu.gif)

### W08

**Context menu**

`Shift+F10 → j k → Enter`

**Start** Row, tile or heading.

**Event** Press Shift+F10 on a cover, row or heading. Use j, k or the pointer to choose an action.

**Response** Enter runs the highlighted action. If you scroll past it, Enter reveals it first. Esc closes the menu and restores the keyboard cursor.

**Check** Try Shift+F10 in search. With Gamepad, only show shortcuts available in a text field. A keyboard press brings back the keys.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/keyboard.md#context-menus) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-ui/src/menu_scroll.rs#L65) · [context-menu](commands.md#context-menu)

- GIF · [The album menu opens for action selection](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/grid-menu.gif)
- GIF · [Use the wheel to scroll past the highlighted action and press Enter to reveal it](https://raw.githubusercontent.com/archhaze24/honeyamp-media/b1898255d88c1bf10dae1a31c4635a161a260059/clips/grid-menu-scroll.gif)

### W09

**Shortcut hints**

`g · , · ge · gE`

**Start** Keyboard navigation.

**Event** Press `g` or comma and pause.

**Response** Hints for the next key fade in at the bottom. After g, e opens Sound and E previews AutoEq. Holding a key cannot complete a sequence.

**Check** Press `g` twice for the top. Esc cancels. A command bound to `g` runs after one second. In Gamepad, set RB to Shortcut 1 and Shortcut 1 to `g`. Press RB, then keyboard `a`. The album joins the queue.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/keyboard.md#counts-and-sequences)

- GIF · [Shortcut hints appear after g and the comma key](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/window-prefix.gif)

### W10

**Command count**

`5j`

**Start** The cursor is at least five rows above the end of the list.

**Event** The user types `5j`.

**Response** The cursor moves down five rows. Esc before `j` clears the count.

**Check** Try 3gt and 3gT. Switching between keyboard and Gamepad clears a count. Each digit on Gamepad restarts a one-second timer. Non-Latin layouts use the same physical keys.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/keyboard.md#counts-and-sequences) · [move](commands.md#move)

### W11

**About the player**

`:about · Enter · h · Enter · j · k · ↑ · Home · End · Esc`

**Start** Main window.

**Event** Run `:about` or choose ⋯ → About honeyamp. Press j for Check for updates or h for the Thanks credits. Press Enter.

**Response** In Thanks, press j for the first link. Press k or ↑ on entry or on the first link to reach Back. Enter on Back returns to About with Thanks selected. Home and End select the first and last links. Enter opens a link. If hidden, the first Enter reveals it.

**Check** Open Thanks during a check and press End immediately. The last link and footer stay visible. Press Home, k and Enter. Thanks stays selected in About. Reopen it and click the top left arrow. In About, Enter highlights Thanks without reopening it. Press Enter, then quickly press Esc and Enter. Thanks reopens. Esc twice closes both cards.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/commands.md#app) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/about.rs#L825) · [about](commands.md#about) · [Settings](settings.md)

Motion without a recording · One outline moves between buttons in About. In Thanks, press j, k, then j before it lands. The outline crosses the divider between Back and the first link without a break. The logo glow stays clear of the list. With Reduce Motion, the outline jumps, the frame skips resizing and "you" and the signature stay still.

### W12

**Diagnostics**

`,D · :debug · :debug trace 10`

**Start** Main window.

**Event** Use `,D` or `:debug` for the overlay. Press `:`, type `debug trace 10` and press Enter to record with or without the overlay.

**Response** The overlay refreshes four times a second. A trace saves timings in the cache and shows the file path.

**Check** Repeat `:debug` to hide the panel. To compare redraws, record playback in a still grid and scrolling while paused. Check frame gaps, CPU time, `main_redraw` and `redraw plan` timings. On macOS check GPU time and wakeups. Missing readings can be null.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/commands.md#the-debug-overlay) · [debug](commands.md#debug)

- GIF · [The diagnostics panel opens and updates](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/window-debug.gif)

### W13

**Window size and position**

**Start** Both side panels fit beside the grid. No track is loaded.

**Event** Drag the title bar or a window edge. Try a double click on the title bar.

**Response** The window moves or resizes and the grid reflows. The desktop controls what a double click does.

**Check** Halve the width, then widen the window again. Albums stay visible as the panels close and reopen. An empty library keeps its Add music folder button.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/linux.md#windows-on-wayland-and-x11) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-ui/src/shell.rs#L411)

- GIF · [The empty library stays readable as the window shrinks and the panels slide back into view when it widens](https://raw.githubusercontent.com/archhaze24/honeyamp-media/f1714ed4485d19f0b858bfbfd860fef1e0e82303/clips/window-resize-empty.gif)

### W14

**Full screen**

`Ctrl+⌘+F / F11`

**Start** App window.

**Event** Press Ctrl+⌘+F on macOS or F11 on Windows and Linux.

**Response** The system expands the window and the grid resizes.

**Check** Hold the shortcut. Full screen stays on until you press it again. The f key opens lyrics separately. Hold the volume slider, mute with m and restore the window. Release. Sound stays off.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/keyboard.md#the-window) · [toggle-fullscreen](commands.md#toggle-fullscreen) · [Lyrics and Now Playing](lyrics.md) · [Playback and audio](playback.md)

### W15

**Hide on macOS**

`⌘+M · ⌘+H`

**Start** macOS.

**Event** The user presses Cmd+M or Cmd+H.

**Response** macOS minimizes the window or hides the app.

**Check** The user brings the app back through the Dock or window switcher.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/macos.md#the-menu-bar-and-command-shortcuts) · [hide](commands.md#hide) · [minimize](commands.md#minimize)

### W16

**Close the window**

`⌘/Ctrl+W · Alt+F4 (Windows)`

**Start** Main window.

**Event** Click × or press Ctrl+W. On Windows, press Alt+F4 even with Settings open. On macOS, use ⌘W.

**Response** By default the music keeps playing. Turn on Quit when closing the main window in Settings → General to quit instead. On macOS this option applies only to ×.

**Check** Start a song and try each close action with the option off, then on. Launch honeyamp again to bring the main window back. In that window, type `:eq` and press Enter. Press p for presets in Sound. Hold the close shortcut. Only Sound should close. In a terminal, run `honeyamp search-popup` and press : in the new window for the command palette. Hold the shortcut again. Only search should close. In both tests, music should keep playing even with the quit option on. On Windows, test both Ctrl+W and Alt+F4. Open an album menu and check that Alt+F4 closes the main window too.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/keyboard.md#the-window) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/platform/window_actions.rs#L33) · [close-window](commands.md#close-window) · [show-window](commands.md#show-window) · [Playback and audio](playback.md) · [Search and commands](search.md)

### W17

**Mini player**

`Click · Space · ← → · Esc`

**Start** macOS menu bar or system tray.

**Event** Click the tray or menu bar icon.

**Response** The mini player fades in. Space pauses or resumes. Left and Right change tracks. Click the waveform to seek. Click the count beside a name and choose an artist with Up, Down and Enter.

**Check** Use the side mouse buttons to adjust volume without closing the panel. Press Esc to close the artist list or cancel a drag. Release the button after cancelling a drag. Esc again closes the panel.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/linux.md#the-tray-icon) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/platform/panel.rs#L213) · [Lyrics and Now Playing](lyrics.md)

- GIF · [The mini player pauses playback and changes tracks](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/window-tray.gif)
- GIF · [Esc cancels a seek in the mini player](https://raw.githubusercontent.com/archhaze24/honeyamp-media/91702b87290771b69f5635782acc3ed31aa6a347/clips/tray-cancel.gif)
- GIF · [Open the mini player from the tray, click the waveform to seek and press Esc](https://raw.githubusercontent.com/archhaze24/honeyamp-media/065d9866f9abacb6db0f82708c966b6c4f796f8d/clips/window-tray-seek.gif)

### W18

**Icon menu**

`Right or middle mouse button`

**Start** App icon.

**Event** The user clicks the app icon with the right or middle mouse button.

**Response** The right button opens the system menu. The middle button toggles playback and updates the playback icon.

**Check** Check that the tray icon also appears in Flatpak on a desktop with tray support. On macOS, Ctrl+click opens the menu.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/linux.md#the-tray-icon) · [play-pause](commands.md#play-pause)

### W19

**Launch at login**

`:launch-at-login on`

**Start** System menu or command palette.

**Event** The user enables launch at login in the menu or enters `:launch-at-login on`.

**Response** The tray and Settings show the last confirmed state. If the desktop allows it, the player starts in the background at login.

**Check** Cancel the desktop prompt. The check mark returns to its previous state. Demo mode leaves startup unchanged.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/linux.md#launch-at-login) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/app.rs#L931) · [launch-at-login](commands.md#launch-at-login)

### W20

**macOS menu commands**

**Start** macOS.

**Event** The user chooses an item in File, Edit, View, Controls, Window or Help.

**Response** The app menu opens Sound. A service hides folder actions and the random album command. Search, filter and Play Next stay available.

**Check** Does the menu change when the user switches sources? After `reload-config`, do the new shortcuts appear and does the selected command run once?

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/macos.md#the-menu-bar-and-command-shortcuts) · [reload-config](commands.md#reload-config) · [eq](commands.md#eq)

### W21

**System media controls**

`Media key`

**Start** System media controls.

**Event** The user presses a media key or selects a command in the system panel.

**Response** The player changes the track, playback state or position. The system updates its playback indicators.

**Check** Try playerctl on Linux. Check the system position after a speed change. A player on another device keeps its own clock.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/linux.md#media-keys-and-mpris) · [next](commands.md#next) · [play-pause](commands.md#play-pause) · [previous](commands.md#previous) · [Playback and audio](playback.md)

### W22

**Quit and restore playback**

`⌘/Ctrl+Q`

**Start** Window, app icon or terminal.

**Event** Choose Quit, press its shortcut in Sound or run `honeyamp quit`.

**Response** Playback stops. On restart the current track returns paused. An unplugged drive keeps its cached tracks. A folder removed in the config no longer supplies tracks.

**Check** Quit with three tracks. Move two outside the library, then restart twice. The saved queue waits even with a cached index. Restore the files and rescan, or press ,c to discard it. Restart clears undo history.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/playback.md#resume-after-quitting) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp-core/src/player/core/restore.rs#L192) · [quit](commands.md#quit) · [Route 04](routes.md#route-04) · [Route 14](routes.md#route-14)

### W23

**Return from the background**

`honeyamp show`

**Start** Main window closed.

**Event** The user shows the player from the Dock or tray or runs `honeyamp show`.

**Response** The previous tab returns with the current song and playback controls. A local tab stays local while music from a service plays.

**Check** An explicit tab takes precedence. The `view` command numbers tabs starting at 1. Check the song and lyrics when another device plays.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/keyboard.md#the-window) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/mod.rs#L3309) · [show-window](commands.md#show-window) · [Yandex Music](https://github.com/archhaze24/honeyamp-plugins/blob/main/plugins/yandex-music/journeys/yandex.md) · [Route 14](routes.md#route-14)

- GIF · [The window closes and reopens on Orbit. The local track keeps playing.](https://raw.githubusercontent.com/archhaze24/honeyamp-media/50bae57438ef8a8e91d84d75b36873b148bb9226/clips/svc-reopen.gif)

### W24

**Local crash reports**

`:crash-logs`

**Start** Reopen the player after an unexpected exit.

**Event** Run `:crash-logs`.

**Response** The file manager opens the reports folder. It can be empty.

**Check** Check the UTC time and version. Reports omit error text and library paths.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/commands.md#crash-reports) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/platform/window_actions.rs#L147) · [crash-logs](commands.md#crash-logs)

### W25

**Choose from all tabs**

`gv · ↑ ↓ · Enter · Esc`

**Start** Library or service. If you're typing a library filter, press Enter first to keep the results.

**Event** Press g then v. Use j or ↓ to move down and k or ↑ to move up. Press Enter.

**Response** The list opens on the current tab at any window width. Enter switches to the highlighted tab.

**Check** End selects the last tab. Shrink the window and check that it stays visible. Esc keeps the current tab and filter.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/keyboard.md#choosing-a-tab) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/main_window/views.rs#L145) · [tab-list](commands.md#tab-list) · [Library](library.md) · [Music services](service.md) · [Route 09](routes.md#route-09)

- GIF · [Press gv in Years and choose Albums with the keyboard](https://raw.githubusercontent.com/archhaze24/honeyamp-media/a0fbaa5d838e3626a57393f5ed9b8b7dd74a08b5/clips/window-tab-list.gif)
- GIF · [Open the list on the last tab and move down to the first](https://raw.githubusercontent.com/archhaze24/honeyamp-media/a0fbaa5d838e3626a57393f5ed9b8b7dd74a08b5/clips/window-tab-wrap.gif)
- GIF · [Press Enter to keep the filter, gv to list tabs and Esc to return to the same results](https://raw.githubusercontent.com/archhaze24/honeyamp-media/a0fbaa5d838e3626a57393f5ed9b8b7dd74a08b5/clips/window-tab-filter.gif)

### W26

**Check for updates**

`:check-updates · Enter · :about · Enter · j · j · Enter`

**Start** Network access on. Daily checks can be off.

**Event** Run `:check-updates` or choose Check for updates in About.

**Response** A newer stable version adds a colored update button to the title bar. Click it or select Open release in About to open that version on GitHub.

**Check** A 0.5.0 dev build offers 0.6.0 and ignores 0.5.0. In About, j selects Check for updates. Press j again to select Open release when available. With network access off, check the message. Nothing installs.

[Guide](https://github.com/archhaze24/honeyamp/blob/main/docs/getting-started.md#check-for-updates) · [Source](https://github.com/archhaze24/honeyamp/blob/main/crates/honeyamp/src/updates.rs#L119) · [check-updates](commands.md#check-updates) · [Settings](settings.md) · [First launch](start.md)

Motion without a recording · The update label cycles through its colors once when it appears and again on hover. The update and build badges stack on narrow windows. In About the check label fades and the card grows to fit the result. Checking again keeps room for the result. Reduce Motion skips the color cycle and resize.
