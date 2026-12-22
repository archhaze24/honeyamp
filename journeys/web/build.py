"""Build a standalone Pages index from the checked journey sources."""

import argparse
import base64
import json
from pathlib import Path
import re

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent
ICON = ROOT.parent / "packaging/linux/icons/hicolor/96x96/apps/io.github.archhaze24.honeyamp.png"


def read(name):
    return json.loads((ROOT / "data" / f"{name}.json").read_text(encoding="utf-8"))


def card(node, board, media):
    if "header" in node:
        return dict(node, title=board["title"], response=board["summary"])
    if "clip" in node:
        name = node["clip"]
        return dict(node, title=media[name]["caption"], clips=[name])
    if "text" not in node:
        return node
    text = node["text"]
    clips = re.findall(r"media:([\w-]+\.gif)", text)
    links = re.findall(r"\[\[([\w-]+)\.canvas\|", text)
    plain = re.sub(r"\[\[.*?\|(.*?)\]\]", r"\1", text)
    plain = re.sub(r"\[(.*?)\]\(.*?\)", "", plain)
    title, _, body = plain.replace("**", "").replace("`", "").partition("\n")
    return dict(id=node["id"], box=node["box"], title=title.lstrip("# "), response=body.strip(),
                clips=clips, see=links)


def graph(title, nodes, edges, group):
    ids = {n["id"] for n in nodes}
    return dict(title=title, nodes=nodes, group=group, edges=[
        e for e in edges if e["fromNode"] in ids and e["toNode"] in ids
    ])


def payload(plugin=None):
    media = json.loads((ROOT / "media.json").read_text(encoding="utf-8"))
    boards = {}
    events = {}
    for key in read("all")["offsets"]:
        if key == "yandex":
            path = plugin / "yandex.json" if plugin else ROOT / "plugin-index.json"
            board = json.loads(path.read_text(encoding="utf-8"))
            if "refs" in board:
                board["nodes"] += [dict(n, box=[0, i*500, 452, 358], trigger="See the plugin map.",
                    guide="https://github.com/archhaze24/honeyamp-plugins/blob/main/plugins/yandex-music/journeys/yandex.md#" + n["id"].lower())
                    for i, n in enumerate(board["refs"])]
        else:
            board = read(key)
        nodes = [card(n, board, media) for n in board["nodes"] if "group" not in n]
        for n in nodes:
            if "trigger" in n:
                n["topic"] = key
                events[n["id"]] = n
        group = "Plugins" if key == "yandex" else "Player"
        boards[key] = graph(board["title"], nodes, board["edges"], group)

    routes = read("routes")
    for number, route in routes["routes"].items():
        nodes = []
        for n in routes["nodes"]:
            if n.get("route") == number:
                nodes.append(dict(n, title=route["title"], response=route["description"]))
            elif n["id"].startswith("r" + number + "-"):
                nodes.append(dict(events[n["event"]], **n))
            elif n["id"] == "demo-" + number:
                nodes.append(card(n, routes, media))
        boards["route-" + number] = graph(number + " / " + route["title"], nodes,
                                         routes["edges"], "Routes")
    clips = {name: [item["revision"], item["caption"], item["size"]] for name, item in media.items()}
    return dict(boards=boards, clips=clips)


def build(plugin=None):
    def source(name):
        return (HERE / name).read_text(encoding="utf-8")

    data = json.dumps(payload(plugin), ensure_ascii=False, separators=(",", ":")).replace("<", r"\u003c")
    icon = "data:image/png;base64," + base64.b64encode(ICON.read_bytes()).decode()
    return (source("index.template.html").replace("ICON_URL", icon)
            .replace("/* STYLES */", source("viewer.css"))
            .replace("/* SCRIPT */", source("viewer.js")).replace("/* DATA */", data))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("output", type=Path, help="Directory for index.html")
    parser.add_argument("--plugin", type=Path, help="Yandex Music journey folder")
    args = parser.parse_args()
    html = build(args.plugin)
    args.output.mkdir(parents=True, exist_ok=True)
    (args.output / "index.html").write_text(html, encoding="utf-8")
