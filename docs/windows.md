# Windows

How honeyamp fits into Windows 10 and 11. Installing is in [Getting started](getting-started.md#windows).

Windows support is experimental and barely tested yet: expect rough edges, and please
[open an issue](https://github.com/archhaze24/honeyamp/issues) for what you find.

Paths are written the Windows way: add your music with `:library-add C:\Users\you\Music` (your music folder). Type `:`
in the main window to open the [command palette](commands.md) and enter the command there.

## The window

honeyamp draws its own title bar, as on the other systems: drag the free space of the top strip to move the window,
double-click it to maximise. The minimise, maximise and close buttons are in the top-right corner, where Windows has
them, and the maximise button shows the snap layouts.

## The tray icon

honeyamp keeps running when you close its window, with an icon in the notification area of the taskbar: the
bee-note in white, or in black if the taskbar is light (Settings, Personalization, Colors). Windows may
put new icons in the overflow menu (the arrow beside the icons) at first; drag the icon onto the taskbar to keep it
in sight.

- **Click** the icon for a small panel: the cover, the track, play/pause, previous and next with a small spectrum
  beside them, the waveform seek bar and the track that comes next. It opens just above the icon. Esc or a click
  elsewhere closes it.
- **Middle-click** plays or pauses.
- **Right-click** for the menu: Show honeyamp, Play/Pause, Next, Previous, Launch at Login, Quit, under the version
  of a [development build](getting-started.md#development-builds).

## Launch at login

Launch at Login in the tray menu, or `:launch-at-login on`, makes honeyamp start when you log in, in the tray only,
without opening its window. honeyamp adds the value `honeyamp` under
`HKEY_CURRENT_USER\Software\Microsoft\Windows\CurrentVersion\Run`, which runs this `honeyamp.exe` with
`--background`; `:launch-at-login off` removes it. If the program moves, honeyamp points the value at the new place
the next time it starts.

Task Manager (Startup apps) and Settings (Apps, Startup) can switch the entry off without removing it. honeyamp then
shows launch at login as blocked; turning it on again in honeyamp switches the entry back on.

## Global hotkeys and media keys

Ctrl+Alt+Space opens the [search popup](search.md) from any application. On Windows Alt+Space opens the menu of the
active window, so honeyamp does not take it; choose another key under [`[hotkeys]`](configuration.md#hotkeys) if you
like, for example `"<A-Space>" = "toggle-search-popup"` to take it after all.

The media keys of the keyboard (Play/Pause, Next, Previous, Stop) control honeyamp while it runs, whichever window
is active. A media key that another program has taken already stays with that program.

The media controls of Windows (the flyout that shows with the volume, and the quick settings) show the playing
track with its cover, play/pause, previous, next and a seek bar, also while honeyamp runs only in the tray.

## Control shortcuts

The Command shortcuts of macOS work with Control on Windows, as on Linux (Control+Q quits, Control+W closes the
window, Control+F filters, Control+1 to Control+6 switch views), except where a Control key has a binding of its own:
Control+H, Control+J, Control+K and Control+L move between the areas of the window, and Control+D and Control+U move
by half a page. See [Keyboard](keyboard.md).

## The command line

`honeyamp.exe` controls the running player from a terminal like on the other systems (see
[Command line](cli.md)): `honeyamp play-pause`, `honeyamp cmd seek +30`. It is a Windows program rather than a
console one, so that no console window opens with the player. From Command Prompt or PowerShell its output appears
in the terminal, but the prompt may come back before it; piped into another command (`honeyamp commands | more`),
the output arrives in order.

## Files

- The config file: `%USERPROFILE%\.config\honeyamp\config.toml`, as on the other systems.
- The user data (play counts, lyric offsets, the session): `%APPDATA%\honeyamp`.
- The cache: `%LOCALAPPDATA%\honeyamp`. It can be deleted at any time.

## Sound

honeyamp plays to the default output device through WASAPI, in shared mode.

## Not there yet

- A signed program: SmartScreen warns before the first start (see [Getting started](getting-started.md#windows)).
- Drives that come and go are noticed by their drive letters, twice a second, rather than as Windows reports them.
- Builds for Windows on Arm.
