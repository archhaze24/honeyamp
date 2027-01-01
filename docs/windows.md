# Windows

Windows support is experimental. Please [report problems](https://github.com/archhaze24/honeyamp/issues).

Use **Add music folder…** in the title-bar ellipsis, or enter `library-add C:\Users\you\Music` with your own path
in the [command palette](commands.md) (`:`).

## Installation

The [installer](getting-started.md#windows) suggests `%LOCALAPPDATA%\Programs\honeyamp` for your account.
On first install you can choose a different folder and add a desktop shortcut. You always get a Start menu shortcut.
If you installed honeyamp with the Scoop package manager, look under **Scoop Apps**.
If setup reports a conflict, choose an empty folder or rename the shortcut it lists.

Before updating or uninstalling, right-click the [tray icon](#the-tray-icon) and choose **Quit**.
By default, closing the window keeps the player running.
If you're upgrading from 0.4.0, [back up](../CHANGELOG.md#upgrading-from-040) your
[data folder and config file](#files) first.
Version 0.4.0 cannot open the updated database.

- **Installer.** Run the new installer and choose **Update**. Setup keeps your folder, shortcuts and login settings,
  even if you disabled automatic startup in Windows.
  It restores a missing Start menu shortcut. A desktop shortcut you deleted stays gone.
  If a file is in use, close it and choose **Retry**. **Cancel** leaves your old copy in place.
  To move honeyamp, uninstall it under **Apps** in Windows Settings. Keep the old folder if it contains music.
  Install in the new folder and select the desktop shortcut again if you want it.
  For shortcuts you created or renamed yourself, open **Properties** and set **Target** to the new `honeyamp.exe`.
  [Launch at Login](#launch-at-login) stays off after reinstalling until you enable it.
- **Scoop.** Run `scoop update` and `scoop update honeyamp`, or `scoop uninstall honeyamp` to remove it.
- **Zip.** Extract the new zip into a fresh folder or switch to the installer. Either way, remove
  the old program files yourself. Leave your music files in place.

All three methods share the same [settings, library data and cache](#files). Removing the program leaves them in place.
If you move a music folder too, quit honeyamp and keep the [track tags](library.md#correct-a-title-or-move-a-track)
unchanged. In `%USERPROFILE%\.config\honeyamp\config.toml`, replace that folder's path in
[`[library]`](configuration.md#library), for example `roots = ['D:\Music']` for a single folder.
Save and reopen honeyamp so it can find the queued tracks.

## The window

honeyamp draws its own title bar, as on the other systems: drag the free space of the top strip to move the window,
double-click it to maximise. The minimise, maximise and close buttons are in the top-right corner, where Windows has
them, and the maximise button shows the snap layouts.

## The tray icon

By default, closing the main window leaves honeyamp running. To quit instead, turn on
**Settings → General → Quit when closing the main window**. This also applies to Alt+F4 and Ctrl+W.

Look for the bee-note in the notification area of the taskbar. It's white or, on a light taskbar, black. Windows may
put new icons in the overflow menu (the arrow beside the icons) at first; drag the icon onto the taskbar to keep it
in sight.

- **Click** the icon for a small panel: the cover, the track, play/pause, previous and next with a small spectrum
  beside them, the waveform seek bar and the track that comes next. It opens just above the icon. Esc or a click
  elsewhere closes it.
- **Middle-click** plays or pauses.
- **Right-click** for the menu: Show honeyamp, Play/Pause, Next, Previous, Launch at Login, Quit, under the version
  of a [development build](getting-started.md#development-builds).

## Launch at login

To start honeyamp in the tray when you sign in, choose **Launch at Login** in the tray menu
or enter `:launch-at-login on`. Use the same menu or `:launch-at-login off` to turn it off.

If you move a copy from a zip and the old executable is gone, starting the new copy updates the existing login entry.
If you keep both copies, open the one you want at login and run `:launch-at-login on` there,
even if the tray menu already shows a check mark.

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
Alt+Shift+P opens the command palette. Ctrl+Q quits, Ctrl+W closes the window, Ctrl+F filters, Ctrl+, opens
Settings, and Ctrl+=, Ctrl+− and Ctrl+0 control zoom. F11 toggles full screen. See [Keyboard](keyboard.md) and
[`[keymap]`](configuration.md#keymap).

## The command line

With the default folder, run `& "$env:LOCALAPPDATA\Programs\honeyamp\honeyamp.exe" --version`
in PowerShell. If you chose another folder, use its path instead. Add the folder to your user `PATH`
to run `honeyamp` by name.

`honeyamp.exe` controls the running player from a terminal like on the other systems (see
[Command line](cli.md)): `honeyamp play-pause`, `honeyamp cmd seek +30`. It is a Windows program rather than a
console one, so that no console window opens with the player. From Command Prompt or PowerShell its output appears
in the terminal, but the prompt may come back before it; piped into another command (`honeyamp commands | more`),
the output arrives in order.

## Files

Paste a folder path into the address bar in File Explorer. To back up your config, open
`%USERPROFILE%\.config\honeyamp` and copy `config.toml` if it exists. Also copy the entire data folder.

- The user data (play counts, lyric offsets, the session): `%APPDATA%\honeyamp`.
- The cache: `%LOCALAPPDATA%\honeyamp`. It can be deleted at any time.

## Sound

honeyamp plays to the default output device through WASAPI, in shared mode.

## Not there yet

- Code signing. [SmartScreen may warn](getting-started.md#windows) the first time you open the installer or player.
- Drives that come and go are noticed by their drive letters, twice a second, rather than as Windows reports them.
- Builds for Windows on Arm.
