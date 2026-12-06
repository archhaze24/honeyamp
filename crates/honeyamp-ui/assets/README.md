# Assets

Everything here is compiled into the binary.

| Path | What | Source | License |
|---|---|---|---|
| `fonts/inter/*.ttf` | Inter 4.1, static weights Regular, SemiBold and Bold, and Inter Display Bold for large headings | [rsms/inter](https://github.com/rsms/inter), release v4.1, `extras/ttf/` of `Inter-4.1.zip` | SIL Open Font License 1.1, see `fonts/inter/LICENSE.txt` |
| `icons/lucide/*.svg` | Outline icons | [lucide-icons/lucide](https://github.com/lucide-icons/lucide), tag 0.469.0, `icons/` | ISC, see `icons/lucide/LICENSE` |
| `icons/honeyamp/*.svg` | Solid transport icons: play, pause, previous, next, and the three bars that mark the playing track | Drawn for this project | GPL-3.0-or-later, like the code |

The font files are unmodified. Static weights are used instead of the variable font
because not every text backend of GPUI picks a weight from a variable font.

To add an icon, copy its SVG here and add a variant to `Icon` in `src/icon.rs`.
