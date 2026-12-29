# macOS

How honeyamp fits into macOS. Installing is in [Getting started](getting-started.md#macos).

## The menu bar icon

By default, closing the window leaves honeyamp in the menu bar. Open the window again to bring it back to the Dock.
To quit with the red close button, turn on **Settings → General → Quit when closing the main window**.
Command+W always keeps honeyamp running.

- **Click** the icon for a small panel: the cover, the track, play/pause, previous and next with a small spectrum
  beside them, the waveform seek bar (click or drag to seek) and the track that comes next. Esc, a click elsewhere or
  another click on the icon closes it.
- **Middle-click** plays or pauses.
- **Right-click** or Control-click for the menu: Show honeyamp, Play/Pause, Next, Previous, Launch at Login, Quit,
  under the version of a [development build](getting-started.md#development-builds).

Run `honeyamp` again, or choose Show honeyamp, to bring the window back.

## Launch at login

Launch at Login, in the menu of the menu bar icon or in the honeyamp menu, or `:launch-at-login on` (type `:` in the main window to open the
[command palette](commands.md)), makes honeyamp
start when you log in. It starts in the menu bar only, without opening its window, ready for Option+Space and the
media keys; open the window from the icon when you want it. The item is checked while it is set;
`:launch-at-login off` (or the item again) stops it, and the command palette shows the current state beside the
command.

honeyamp does this with a launch agent, `~/Library/LaunchAgents/io.github.archhaze24.honeyamp.plist`, that runs
`honeyamp --background` once at login. macOS lists it in System Settings › General › Login Items, under "Allow in the
Background", and may show a notification when it is added. Switched off there, it no longer runs, and
`:launch-at-login` says it is blocked until you allow it again. If you move honeyamp.app, it fixes the agent the next
time it starts.

## Media keys and Now Playing

The play/pause and track keys of the keyboard, headphone buttons and the Now Playing widget of Control Center control
honeyamp, and the widget shows the track, its cover and its position.

## The search popup

Option+Space opens or closes the [search popup](search.md) from any application, also while honeyamp has no window. It floats
over the current application without bringing honeyamp forward. To use another key, see
[`[hotkeys]`](configuration.md#hotkeys).

## The menu bar and Command shortcuts

The application menu has the usual menus with honeyamp's commands: honeyamp (About, Settings…, Reload Config, Launch
at Login, Hide, Quit), File (Add Music Folder…, Remove Music Folder, Run Command…, Close Window), Edit (the text commands and the
filter), View (the browse views, the panels, full-screen lyrics, zoom, going to the playing album), Controls
(transport, volume, shuffle, the queue, the lyric offset), Window and Help (Keyboard Shortcuts, All Commands…).
Choose **Settings… → Open config.toml** to edit the file directly.

A menu item shows its shortcut when the keymap binds its command to a single key with Command or Control; the menus
follow your bindings after `reload-config`. The default Command shortcuts:

| Shortcut | What it does |
|---|---|
| Command+Q | Quit |
| Command+W | Close the window (the music goes on) |
| Command+M, Command+H | Minimize, hide |
| Control+Command+F | Full screen |
| Command+, | Open Settings |
| Command+F | Filter the view |
| Command+Shift+F | Open library search |
| Command+Shift+P | Open the command palette |
| Command+L | Select the playing album |
| Command+Right, Command+Left | Next and previous track |
| Command+Shift+Right, Command+Shift+Left | Next and previous album |
| Command+Up, Command+Down | Volume up and down |
| Command+= (or Command++), Command+-, Command+0 | Zoom in, out, back to 100 %. Pinch on the trackpad to zoom. |
| Command+1 to Command+6 | The browse views |

The rest of the keys are in [Keyboard](keyboard.md).

## Other details

- While music plays, honeyamp keeps macOS from putting it to sleep in the background (App Nap), which would make the
  sound late and the animations stutter.
- On battery and in Low Power Mode, what moves with the music draws fewer frames a second (see
  [Frame rates and battery](playback.md#frame-rates-and-battery)).
- The window opens where it was, on the display it was on, maximised or in full screen as you left it. When that
  display is gone, it opens on the main display.
- Only one honeyamp runs. Starting it again brings the running one forward; the `honeyamp` command controls it from
  a terminal (see [Command line](cli.md)).
