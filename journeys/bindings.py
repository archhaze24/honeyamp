"""Compare both platform defaults with the shortcut index, from the player checkout."""
from collections import defaultdict
from pathlib import Path
import os
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
src = (ROOT / "crates/honeyamp-core/src/keymap.rs").read_text(encoding="utf-8")


def bindings():
    # Keep the actual platform overrides and result keys. Only the data types
    # needed by defaults() are compiled. No workspace dependencies or network.
    context = src[src.index("pub enum Context {"):src.index("impl Context {")]
    tables = src[src.index("pub const DEFAULT_BINDINGS"):src.index("#[derive", src.index("const RESULT_PICKS"))]
    platform = src[src.index("enum CommandModifier {"):src.index("    fn stroke(self,")]
    code = """#![allow(dead_code)]
#[derive(Debug, Clone, Copy)]
""" + context + tables + "#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]\n" + platform + """
}
fn main() {
    for platform in [Platform::Mac, Platform::Pc(CommandModifier::default())] {
        for (area, key, command) in platform.defaults() {
            println!("{platform:?}|{area:?}|{key}|{command}");
        }
    }
}"""
    with tempfile.TemporaryDirectory() as temp:
        path = Path(temp) / ("defaults.exe" if os.name == "nt" else "defaults")
        subprocess.run(["rustc", "--edition=2024", "-", "-o", path], input=code, text=True, check=True)
        return subprocess.check_output([path], text=True).splitlines()


areas = dict(Global="Global", Grid="Grid", Album="Open album", Queue="Queue", Lyrics="Lyrics sidebar",
             LyricsFullscreen="Full-screen lyrics", Search="Search", CommandLine="Palette", Filter="Filter")


def readable(key, mac):
    if not key.startswith("<") or " " in key:
        return key.replace("<leader>", ",").replace(" ", "")
    symbol = key[1:-1]
    result = ""
    mods = {"D": "Cmd" if mac else "Alt", "C": "Ctrl", "A": "Option" if mac else "Alt", "S": "Shift"}
    while len(symbol) > 2 and symbol[1] == "-":
        result += mods[symbol[0]] + "+"
        symbol = symbol[2:]
    return result + {"lt": "<", "BS": "Backspace", "Del": "Delete"}.get(symbol, symbol)


def table(commands):
    rows = defaultdict(lambda: [[], []])
    seen = set()
    for line in bindings():
        system, area, key, cmd = line.split("|")
        if system not in ("Mac", "Pc(Alt)") or area not in areas:
            raise ValueError(f"Unknown keymap context {system} {area}")
        key = readable(key, system == "Mac")
        if (system, area, key) in seen:
            raise ValueError(f"Duplicate binding {system} {area} {key}")
        seen.add((system, area, key))
        rows[area, cmd][int(system != "Mac")].append(key)
    yield "## Default bindings"
    yield ""
    yield " · ".join(f"[{title}](#bindings-{title.lower().replace(' ', '-')})" for title in areas.values())
    yield ""
    for context, title in areas.items():
        yield "### Bindings " + title
        yield ""
        yield "| macOS | Linux and Windows | Command |"
        yield "|---|---|---|"
        for (area, cmd), pair in rows.items():
            if area != context:
                continue
            name = cmd.split()[0]
            if name not in commands:
                raise ValueError(f"No journey for {name}")
            cells = [" · ".join(f"`{key}`" for key in group) or "Unbound" for group in pair]
            yield "| " + " | ".join(cells) + f" | [{cmd}](commands.md#{name}) |"
        yield ""
