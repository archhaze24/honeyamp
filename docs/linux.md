# Linux

For installation, see [Getting started](getting-started.md#linux).

Linux support is experimental. Please
[open an issue](https://github.com/archhaze24/honeyamp/issues) for what you find.

The app id is `io.github.archhaze24.honeyamp`: the name of the desktop entry and the icons, the Wayland app id and
the X11 window class. Install the desktop entry: the desktop needs it to show the icon and, on Wayland, for the global
shortcuts portal to recognise honeyamp.

## The tray icon

By default, closing the main window leaves honeyamp running. To quit instead, turn on
**Settings → General → Quit when closing the main window**. This also applies to Ctrl+W.

KDE Plasma shows the tray icon. GNOME needs an extension such as AppIndicator support. The icon is the bee-note in white,
or in black on KDE Plasma with a light colour scheme.

- **Click** the icon for a small panel: the cover, the track, play/pause, previous and next with a small spectrum
  beside them, the waveform seek bar and the track that comes next. It opens in the top-right corner of the screen.
  Esc, a click elsewhere or another click on the icon closes it.
- **Middle-click** plays or pauses.
- **Right-click** for the menu: Show honeyamp, Play/Pause, Next, Previous, Launch at Login, Quit, under the version
  of a [development build](getting-started.md#development-builds). Whether the menu shows depends on the tray: KDE
  Plasma and waybar show it, swaybar does not. Without it, the same actions are in the panel and in the window.

If your desktop has no tray, launch honeyamp again to show its window.

## Controlling the desktop player

Use the [command line](cli.md) under the account that started honeyamp. The terminal can find the player
even if the desktop and terminal use different runtime folders or the terminal has no `XDG_RUNTIME_DIR`.
Both must use the same [data folder](getting-started.md#where-honeyamp-keeps-its-files).
If you still have 0.4.0 running, quit it from the tray or press Ctrl+Q in its window before starting a new build.

To check what is playing and then quit, run the commands for your installation.

```sh
# Flatpak
flatpak run io.github.archhaze24.honeyamp api player.state
flatpak run io.github.archhaze24.honeyamp quit

# Other builds
honeyamp api player.state
honeyamp quit
```

## Launch at login

Open **Settings → General** and turn on **Launch at login**. You can also right-click the tray icon
and choose **Launch at Login**, or run `:launch-at-login on` in the [command palette](commands.md).
The next time you sign in, honeyamp starts in the background. Use `:launch-at-login off` to stop it
from starting automatically.

The Flatpak build asks your desktop to change this setting. If a prompt appears, answer it and check
the switch in Settings. It shows the last answer the desktop gave honeyamp. Changes made outside
the player can leave that switch out of date. Check your desktop's startup applications list
or run `:launch-at-login on` again to request a fresh confirmation.

Other Linux builds write `~/.config/autostart/io.github.archhaze24.honeyamp.desktop`.
If you set `XDG_CONFIG_HOME`, it replaces `~/.config`.
The entry runs this copy of honeyamp with `--background`. If you move
the binary, run it once at the new location to update the entry. Deleting the entry or disabling it
in your desktop's startup settings turns off automatic startup.

## Media keys and MPRIS

Linux desktops use MPRIS to send media keys to honeyamp and show the current track, cover and playback position.
To play or pause with `playerctl`, run the command for your installation.

```sh
# Flatpak
playerctl --player=io.github.archhaze24.honeyamp play-pause

# Other builds
playerctl --player=honeyamp play-pause
```

## Global hotkeys

Ctrl+Alt+Space opens or closes the [search popup](search.md) from any application. In the main window, press Ctrl+,
to open [Settings](configuration.md) and change Global search under Keyboard. Enter the shortcut as `<C-A-s>` for Ctrl+Alt+S, for example. Restart honeyamp to use the new key.
If your config has a legacy `"<A-Space>"` entry, even an empty one, remove it to adopt the new default or add
`"<C-A-Space>" = "search-popup"` explicitly.

- **X11:** the hotkeys of the config file work directly.
- **Wayland:** honeyamp asks the desktop's global shortcuts portal for them, where the desktop has one. GNOME and KDE
  may ask you to confirm the keys; Hyprland assigns none, see below.
- **Wayland without the portal** (many compositors): the `[hotkeys]` table has no effect. Bind keys to honeyamp's
  [command line](cli.md) in the compositor or desktop settings instead. In sway, for example (`Mod1` is Alt):

```text
bindsym Ctrl+Mod1+space exec honeyamp search-popup
bindsym XF86AudioPlay exec honeyamp play-pause
bindsym Ctrl+Mod1+Right exec honeyamp next
```

**Hyprland** does not assign keys to the shortcuts honeyamp asks the portal for. Bind the command line in
`~/.config/hypr/hyprland.conf` instead:

```text
bind = CTRL ALT, SPACE, exec, honeyamp search-popup
```

Hyprland can also bind the portal shortcut by its ID, which is still
`io.github.archhaze24.honeyamp:toggle-search-popup`. Existing bindings to that ID keep working.
While honeyamp runs, check `hyprctl globalshortcuts`. If it lists the popup, you can bind it with
`bind = CTRL ALT, SPACE, global, io.github.archhaze24.honeyamp:toggle-search-popup`. Otherwise, use the
`exec` binding above.

## Windows on Wayland and X11

- On desktops that leave the window frame to the application, such as GNOME, honeyamp draws its own minimise,
  maximise and close buttons in the top-right corner. Drag the top strip to move the window, double-click it to
  maximise, right-click it for the window menu, and drag an edge or a corner to resize.
- The search popup and the tray panel are overlays without a frame: a layer-shell surface on Wayland compositors that
  have layer shell, an undecorated window on GNOME and on X11.
- honeyamp remembers the main window's size and whether it was maximised or full screen. On X11 it also remembers
  the place; on Wayland the compositor places windows.
- Pinching on a touchpad zooms the grid where the compositor sends pinch gestures (Wayland compositors with the
  pointer gestures protocol, such as GNOME and KDE; X11 servers with XInput 2.4). Control+scroll zooms everywhere.

## App shortcuts

Linux uses Alt as the app modifier by default. Alt+1 to Alt+6 switch views, Alt+Shift+F opens library search, and
Alt+Shift+P opens the command palette. Ctrl+Q quits, Ctrl+W closes the window, Ctrl+F filters, Ctrl+, opens
Settings, and Ctrl+=, Ctrl+− and Ctrl+0 control zoom. F11 toggles full screen. See [Keyboard](keyboard.md) and
[`[keymap]`](configuration.md#keymap).

## Sound

honeyamp plays to the default output device through ALSA. On systems with PipeWire or PulseAudio that is normally
their default device.
