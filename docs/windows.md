# Windows

How honeyamp fits into Windows 10 and 11. Installing is in [Getting started](getting-started.md#windows).

Windows support is experimental and barely tested yet: expect rough edges, and please
[open an issue](https://github.com/archhaze24/honeyamp/issues) for what you find.

Use **Add music folder…** in the title-bar ellipsis, or enter `library-add C:\Users\you\Music` with your own path
in the [command palette](commands.md) (`:`).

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

Ctrl+Alt+Space opens or closes the [search popup](search.md) from any application. Windows uses Alt+Space for the
active window's menu. Choose a different popup shortcut under [`[hotkeys]`](configuration.md#hotkeys).

The media keys of the keyboard (Play/Pause, Next, Previous, Stop) control honeyamp while it runs, whichever window
is active. A media key that another program has taken already stays with that program.

The media controls of Windows (the flyout that shows with the volume, and the quick settings) show the playing
track with its cover, play/pause, previous, next and a seek bar, also while honeyamp runs only in the tray.

## App shortcuts

Windows uses Alt as the app modifier by default. Alt+1 to Alt+6 switch views, Alt+Shift+F opens library search, and
Alt+Shift+P opens the command palette. Ctrl+Q quits, Ctrl+W closes the window, Ctrl+F filters, Ctrl+, opens the
config, and Ctrl+=, Ctrl+− and Ctrl+0 control zoom. F11 toggles full screen. See [Keyboard](keyboard.md) and
[`[keymap]`](configuration.md#keymap).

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
