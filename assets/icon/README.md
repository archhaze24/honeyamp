# honeyamp icons

The app icon is an eighth note whose head is a striped bee and whose flag is a pair of wings, on a warm cream-to-yellow squircle. The menu bar icon of macOS is the same glyph as a single-colour template image.

## Files

| File | What it is |
|---|---|
| `honeyamp.svg` | The app icon. Edit this file. 1024×1024 canvas with the 824 px icon body at offset 100 (Apple's macOS grid). Named groups: `background` (`squircle-shadow`, `squircle-fill`, the hidden full-bleed `background-full`), `foreground` (`glyph-shadow`, `glyph-art`). The glyph in `<defs>` holds `wings`, `note-stem` and `bee`, and the bee holds `bee-body`, `stripes` and `face`. |
| `menu-bar.svg` | The menu bar icon: the glyph in black on transparent, with the stripes, the eye and the gaps between the wings and the stem cut out. macOS draws it in the colour of the menu bar. |
| `build.sh` | Regenerates every file below from the two SVGs. |
| `menu-bar-template.png` | Generated. The menu bar icon at 36 px (18 pt on a Retina display), compiled into the app. |

`build.sh` also writes, outside this directory:

- `packaging/macos/honeyamp.icns`, the macOS app icon
- `packaging/linux/icons/hicolor/<size>x<size>/apps/io.github.archhaze24.honeyamp.png` for 16–512, and `packaging/linux/icons/hicolor/scalable/apps/io.github.archhaze24.honeyamp.svg`
- `packaging/windows/honeyamp.ico`, the Windows app icon: PNG images of 16, 20, 24, 32, 40, 48, 64 and 256 px

The tray icon of Linux and Windows, compiled into the app, is the 48 px PNG from the hicolor set.

## Rebuild

```sh
sh assets/icon/build.sh
```

You need `rsvg-convert` (Debian/Ubuntu package `librsvg2-bin`, Homebrew package `librsvg`). If `icns2png` from `icnsutils` is installed, the script also lists the elements of the `.icns`.

The script renders every size, including 16 and 32, straight from the SVG. There is no hand-made small-size artwork.

The `.icns` holds PNG data in the element types that Apple's `iconutil` writes:

| Element | Size |
|---|---|
| `icp4` | 16 |
| `ic11` | 16@2x |
| `icp5` | 32 |
| `ic12` | 32@2x |
| `icp6` | 64 |
| `ic07` | 128 |
| `ic13` | 128@2x |
| `ic08` | 256 |
| `ic14` | 256@2x |
| `ic09` | 512 |
| `ic10` | 512@2x |

The file also starts with a `TOC ` table of contents. `icns2png` (libicns) does not recognise `icp4` and `icp5` and lists them as 0x0, but they hold valid 16 and 32 px PNGs.

Rendering note: in `librsvg`, any element with a filter loses precision in dark colours, which shows up as banding. That is why the shadows are separate elements and the artwork itself is never filtered.

## macOS 26 layered icon (`.icon`)

macOS 26 uses layered icons made in Icon Composer (shipped with Xcode 26). The system renders the glass, specular and shadow effects itself and derives the dark, clear and tinted appearances from the layers. The steps below have not been tried yet.

`sh assets/icon/build.sh --layers <dir>` writes full-bleed 1024 px layers into `<dir>`, as SVG and as transparent PNG: `0-background`, `1-wings`, `2-note-stem`, `3-bee`, plus `glyph` (all three foreground layers in one). It exports them by hiding groups with a CSS stylesheet passed to `rsvg-convert -s`, and scales the 824 px icon body up to fill the whole canvas. If you rename a group id in `honeyamp.svg`, update the CSS rules in `build.sh` to match.

1. Create a new icon in Icon Composer.
2. Set the background. Either use a fill (linear gradient `#fffaea` at the top to `#ffe49a` at the bottom), or import `0-background.png`.
3. Drag in the foreground layers from bottom to top: `1-wings`, `2-note-stem`, `3-bee`. SVG or PNG both work. Put them in one group, or in separate groups for more depth. Don't add shadows to the art; the system adds them.
4. Adjust the glass, translucency and shadow per layer.
5. Check the Dark and Tinted appearances. For Dark, a deep warm background such as `#2e2724` with the unchanged glyph should work.
6. Save as `honeyamp.icon`.
7. Add it to the app bundle through Xcode's asset compiler (`actool`). The result is `Assets.car`, referenced by `CFBundleIconName`. Keep `honeyamp.icns` (`CFBundleIconFile`) as the fallback for older macOS versions.
