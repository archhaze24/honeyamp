# macOS

How honeyamp fits into macOS. Installing is in [Getting started](getting-started.md#macos).

## The menu bar icon

honeyamp keeps running when you close its window. While the window is closed it leaves the Dock and the app switcher
and lives in the menu bar; it comes back to the Dock when the window opens again.

- **Click** the icon for a small panel: the cover, the track, play/pause, previous and next, the waveform seek bar
  (click or drag to seek) and the track that comes next. Esc, a click elsewhere or another click on the icon closes
  it.
- **Middle-click** plays or pauses.
- **Right-click** or Control-click for the menu: Show honeyamp, Play/Pause, Next, Previous, Quit.

Run `honeyamp` again, or choose Show honeyamp, to bring the window back.

## Media keys and Now Playing

The play/pause and track keys of the keyboard, headphone buttons and the Now Playing widget of Control Center control
honeyamp, and the widget shows the track, its cover and its position.

## The search popup

Option+Space opens the [search popup](search.md) from any application, also while honeyamp has no window. It floats
over the current application without bringing honeyamp forward. To use another key, see
[`[hotkeys]`](configuration.md#hotkeys).

## The menu bar and Command shortcuts

The application menu has the usual menus with honeyamp's commands: honeyamp (About, Settings…, Reload Config, Hide,
Quit), File (Add Music Folder…, Remove Music Folder, Run Command…, Close Window), Edit (the text commands and the
filter), View (the browse views, the panels, full-screen lyrics, zoom, going to the playing album), Controls
(transport, volume, shuffle, the queue, the lyric offset), Window and Help (Keyboard Shortcuts, All Commands…).
Settings… opens the config file.

A menu item shows its shortcut when the keymap binds its command to a single key with Command or Control; the menus
follow your bindings after `reload-config`. The default Command shortcuts:

| Shortcut | What it does |
|---|---|
| Command+Q | Quit |
| Command+W | Close the window (the music goes on) |
| Command+M, Command+H | Minimize, hide |
| Control+Command+F | Full screen |
| Command+, | Open the config file |
| Command+F | Filter the view |
| Command+L | Select the playing album |
| Command+Right, Command+Left | Next and previous track |
| Command+Shift+Right, Command+Shift+Left | Next and previous album |
| Command+Up, Command+Down | Volume up and down |
| Command+= (or Command++), Command+-, Command+0 | Zoom in, out, back to 100 % |
| Command+1 to Command+6 | The browse views |

The rest of the keys are in [Keyboard](keyboard.md).

## Other details

- While music plays, honeyamp keeps macOS from putting it to sleep in the background (App Nap), which would make the
  sound late and the animations stutter.
- The window opens where it was, on the display it was on, maximised or in full screen as you left it. When that
  display is gone, it opens on the main display.
- Only one honeyamp runs. Starting it again brings the running one forward; the `honeyamp` command controls it from
  a terminal (see [Command line](cli.md)).
