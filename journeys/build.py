"""Build the English journey reference from the graph data. No network access."""

import argparse
from collections import defaultdict
from functools import lru_cache
import hashlib
import json
from pathlib import Path
import re
import subprocess
import sys

from bindings import table

ROOT = Path(__file__).resolve().parent
REPO = "https://github.com/archhaze24/honeyamp/blob/main/"
RAW = "https://raw.githubusercontent.com/archhaze24/honeyamp-media/"
SEPARATOR = " · "


def require(condition, message):
    if not condition:
        raise ValueError(message)


def unique(pairs):
    result = {}
    for key, value in pairs:
        require(key not in result, f"Duplicate JSON key {key}")
        result[key] = value
    return result


def read(path):
    return json.loads(path.read_text(encoding="utf-8"), object_pairs_hook=unique)


def check_graph(name, nodes, edges):
    ids = {n["id"] for n in nodes}
    require(len(ids) == len(nodes), f"{name}: duplicate node ID")
    edge_ids = set()
    connected = set()
    for edge in edges:
        key = edge["id"]
        require(key not in edge_ids and key not in ids, f"{name}: duplicate ID {key}")
        edge_ids.add(key)
        for node in (edge["fromNode"], edge["toNode"]):
            require(node in ids, f"{name}: {key} has unknown endpoint {node}")
            connected.add(node)
    for n in nodes:
        require(n["type"] == "group" or n["id"] in connected, f"{name}: isolated {n['id']}")
        require(n["width"] > 0 and n["height"] > 0, f"{name}: invalid box {n['id']}")


def check_media(media, directory):
    for name, item in media.items():
        revision = item["revision"]
        require(re.fullmatch(r"[a-z0-9-]+\.gif", name), f"Invalid recording name: {name}")
        require(re.fullmatch("[a-f0-9]{40}", revision), f"Invalid revision: {name}")
        require(re.fullmatch("[a-f0-9]{64}", item["sha256"]), f"Invalid checksum: {name}")
        require(item["caption"].strip(), f"Empty caption: {name}")
        require(len(item["size"]) == 2 and all(isinstance(n, int) and n > 0 for n in item["size"]),
                f"Invalid dimensions: {name}")
        if directory:
            data = subprocess.check_output(
                ["git", "-C", directory, "cat-file", "blob", f"{revision}:clips/{name}"]
            )
            require(data[:6] in (b"GIF87a", b"GIF89a"), f"Invalid GIF: {name}")
            dimensions = [int.from_bytes(data[i:i+2], "little") for i in (6, 8)]
            require(dimensions == item["size"], f"Wrong dimensions: {name}")
            require(hashlib.sha256(data).hexdigest() == item["sha256"], f"Checksum mismatch: {name}")


def check_routes(board, events):
    nodes = {n["id"]: n["event"] for n in board["nodes"] if "event" in n}
    for number, route in board["routes"].items():
        steps = {k: v for k, v in nodes.items() if k.startswith("r" + number + "-")}
        pairs = {(steps[e["fromNode"]], steps[e["toNode"]]) for e in board["edges"]
                 if e["fromNode"] in steps and e["toNode"] in steps}
        used = set()
        expected = set()
        for branch in ("main", "alternative"):
            path = route[branch]
            require(len(path) >= 2, f"Empty branch in route {number}")
            for step in path:
                require(step in events, f"Unknown step {step} in route {number}")
            for pair in zip(path, path[1:]):
                expected.add(pair)
            used.update(path)
        require(pairs == expected, f"Wrong edges in route {number}: {pairs ^ expected}")
        require(used == set(steps.values()), f"Steps differ in route {number}")


@lru_cache(maxsize=None)
def lines(path):
    return (ROOT.parent / path).read_text(encoding="utf-8").splitlines()


def check_links(step):
    key = step["id"]
    guide = step["guide"]
    require(guide.startswith(REPO + "docs/"), f"{key}: invalid guide link")
    path, _, anchor = guide.removeprefix(REPO).partition("#")
    headings = {re.sub(r"[^\w -]", "", line.lstrip("# ").lower()).replace(" ", "-")
                for line in lines(path) if line.startswith("#")}
    require(not anchor or anchor in headings, f"{key}: missing guide section {guide}")
    source = step.get("source", "")
    if source.startswith(REPO):
        path, _, number = source.removeprefix(REPO).partition("#L")
        require(number.isdecimal() and 0 < int(number) <= len(lines(path)), f"{key}: invalid line {source}")


PLUGIN = "https://github.com/archhaze24/honeyamp-plugins/blob/main/plugins/yandex-music/journeys/"


def plugin_index(board):
    """Keep only index entries, never a second copy of the plugin's paths."""
    fields = ("id", "title", "keys", "commands", "clips")
    return dict(title=board["title"], summary=board["summary"],
                nodes=[n for n in board["nodes"] if "header" in n], edges=[],
                refs=[{k: n[k] for k in fields if k in n} for n in board["nodes"] if "title" in n])


def index(boards, media):
    events = {}
    topics = {}
    commands = defaultdict(list)
    guides = defaultdict(list)
    recordings = defaultdict(list)
    for topic, board in boards.items():
        if "title" not in board:
            continue
        for n in board.get("refs", board["nodes"]):
            if "title" not in n:
                continue
            key = n["id"]
            require(re.fullmatch("[A-Z][0-9]{2,}", key) and key not in events, f"Invalid ID {key}")
            if "refs" not in board:
                check_links(n)
            events[key] = n
            topics[key] = topic
            for field in (() if "refs" in board else ("title", "state", "trigger", "response", "check", "guide")):
                require(n[field].strip(), f"{key}: empty {field}")
            for cmd in n.get("commands", []):
                require(re.fullmatch("[a-z][a-z0-9-]*", cmd), f"{key}: invalid command {cmd}")
                commands[cmd].append(key)
            for name in n.get("clips", []):
                require(name in media, f"{key}: unknown recording {name}")
                recordings[name].append(key)
            for other in n.get("see", []):
                require(other in boards and "title" in boards[other], f"{key}: unknown topic {other}")
            if "guide" in n:
                guides[n["guide"]].append(key)
    for name, item in media.items():
        if "before" in item:
            require(name not in recordings, f"{name}: previous behavior on a current card")
            for key in item["before"]:
                require(key in events, f"{name}: unknown step {key}")
                recordings[name].append(key)
        require(name in recordings, f"Unused recording: {name}")
    return events, topics, commands, guides, recordings


def card(n, topic, boards, journeys, url):
    step = n["id"]
    sections = ["### " + n["title"]]
    if n.get("keys"):
        sections.append(f"`{n['keys']}`")
    sections += [n["trigger"], "**Response** " + n["response"]]
    links = [f"[[{topic}#{step}|{step}]]", f"[Docs]({n['guide']})"]
    if n.get("source"):
        links.append(f"[Code]({n['source']})")
    for other in n.get("see", []):
        links.append(f"[[{other}.canvas|{boards[other]['title']}]]")
    links.extend(f"[[routes#Route {j}|↗{j}]]" for j in journeys)
    if n.get("clips"):
        label = "Demo" if n.get("demo") else "GIF"
        links.insert(0, f"[▶ {label}]({url(n['clips'][0])})")
    elif n.get("motion"):
        links.insert(0, "◌ " + n["motion"])
    sections.append(SEPARATOR.join(links))
    return "\n\n".join(sections)


def canvas(name, boards, media, cards, url):
    def render(n, dx=0, dy=0):
        x, y, w, h = n["box"]
        key = n["id"]
        obj = dict(id=key, type="text", x=x + dx, y=y + dy, width=w, height=h)
        if "color" in n:
            obj["color"] = n["color"]
        if "group" in n:
            obj.update(type="group", label=n["group"])
            return obj
        if key in cards or "event" in n:
            text = cards[n.get("event", key)]
        elif "clip" in n:
            clip = n["clip"]
            width, height = media[clip]["size"]
            display = min(w - 56, (h - 104) * width // height)
            text = f"![{media[clip]['caption']}|{display}]({url(clip)})\n\n[View GIF]({url(clip)})"
        elif "header" in n:
            b = boards[key]
            text = (f"# {b['title']}\n\n{b['summary']}\n\n"
                    "▶ opens a recording. ◌ marks motion without a recording.\n\n"
                    f"[[00-honeyamp.canvas|Overview]] · [[{key}|Events]] · [[keys|Keys]] · [[motion|Motion]]")
        elif "route" in n:
            j = n["route"]
            r = boards["routes"]["routes"][j]
            text = (f"## {j} / {r['title']}\n\n{r['description']}\n\n**Branch** {r['branch']}\n\n"
                    f"[[routes#Route {j}|Steps]] · [[keys|Keys]] · [[all.canvas|All events]]")
        else:
            text = re.sub(r"\(media:([\w-]+\.gif)\)", lambda m: "(" + url(m[1]) + ")", n["text"])
        obj["text"] = text
        return obj

    board = boards[name]
    nodes = [render(n) for n in board["nodes"]]
    edges = list(board["edges"])
    if name == "all":
        # The wide view shares each topic's geometry, except the detached preview.
        for topic, offset in board["offsets"].items():
            omit = {topic + "-motion", topic + "-preview"}
            nodes.extend(render(n, *offset) for n in boards[topic]["nodes"] if n["id"] not in omit)
            edges.extend(e for e in boards[topic]["edges"]
                         if e["fromNode"] not in omit and e["toNode"] not in omit)
    check_graph(name, nodes, edges)
    return json.dumps(dict(nodes=nodes, edges=edges), ensure_ascii=False, indent=2)

def pages(boards, media, binary, standalone=None):
    events, topics, commands, guides, recordings = index(boards, media)
    overview = set(boards["all"]["offsets"])
    if standalone:
        overview.add(standalone)
    require(set(topics.values()) == overview, "Missing topic in all.canvas")
    check_routes(boards["routes"], events)
    if binary:
        output = subprocess.check_output([binary, "commands"], text=True)
        live = set(re.findall(r"^  ([a-z][a-z0-9-]*)", output, re.M))
        require(live == set(commands), f"Command index differs: {live ^ set(commands)}")

    def url(clip):
        return RAW + media[clip]["revision"] + "/clips/" + clip

    def link(step):
        prefix = PLUGIN if "refs" in boards[topics[step]] else ""
        return f"[{step} · {events[step]['title']}]({prefix}{topics[step]}.md#{step.lower()})"

    def refs(ids):
        return SEPARATOR.join(link(i) for i in sorted(ids))

    def menu(title):
        return [f"# {title}", "[Journeys](README.md) · [Routes](routes.md) · [Keys](keys.md) · "
                "[Commands](commands.md) · [Motion](motion.md) · [Guide](guide.md)"]

    routes = menu("End-to-end routes")
    routes.append("[Open the graph](routes.canvas) · Each branch starts at a decision or an alternate entry point.")
    memberships = defaultdict(list)
    for j, r in sorted(boards["routes"]["routes"].items()):
        routes += [f"## Route {j}", f"**{r['title']}**. {r['description']}"]
        for field in ("main", "alternative"):
            prefix = "" if field == "main" else f"**{r['branch']}** · "
            routes.append(prefix + " → ".join(map(link, r[field])))
            for key in set(r[field]):
                if j not in memberships[key]:
                    memberships[key].append(j)
    yield "routes.md", "\n\n".join(routes)

    keys = menu("Shortcuts by focus")
    keys.append("Case matters. In `gP`, the user presses g and then Shift+P. A comma starts a command "
                "sequence. A slash between platforms separates macOS from Linux and Windows. "
                "[Default bindings](#default-bindings) include commands outside the journey examples.")
    cards = {}
    for topic in ([standalone] if standalone else boards["all"]["offsets"]):
        board = boards[topic]
        doc = menu(board["title"]) + [board["summary"], f"[Open the map]({topic}.canvas)"]
        rows = []
        for key in sorted(k for k in events if topics[k] == topic):
            n = events[key]
            if "refs" in board:
                cards[key] = "### " + link(key)
                if n.get("keys"):
                    rows.append(f"- `{n['keys']}`   {link(key)}")
                continue
            cards[key] = card(n, topic, boards, memberships[key], url)
            doc += [f"### {key}", f"**{n['title']}**"]
            if n.get("keys"):
                doc.append(f"`{n['keys']}`")
                rows.append(f"- `{n['keys']}`   {link(key)}")
            for label, field in [("Start", "state"), ("Event", "trigger"), ("Response", "response"), ("Check", "check")]:
                doc.append(f"**{label}** {n[field]}")
            links = [f"[Guide]({n['guide']})"]
            if n.get("source"):
                links.append(f"[Source]({n['source']})")
            links.extend(f"[{cmd}](commands.md#{cmd})" for cmd in n.get("commands", []))
            links.extend(f"[{boards[k]['title']}]({k}.md)" for k in n.get("see", []))
            links.extend(f"[Route {j}](routes.md#route-{j})" for j in memberships[key])
            doc.append(SEPARATOR.join(links))
            if n.get("clips"):
                label = "Demo" if n.get("demo") else "GIF"
                doc.append("\n".join(f"- {label} · [{media[c]['caption']}]({url(c)})" for c in n["clips"]))
            elif n.get("motion"):
                doc.append("Motion without a recording · " + n["motion"])
        if "refs" not in board:
            yield topic + ".md", "\n\n".join(doc)
        if rows:
            keys += ["## " + board["title"], "\n".join(rows)]
    if standalone:
        yield standalone + ".canvas", canvas(standalone, boards, media, cards, url)
        return
    keys.append("\n".join(table(commands)))
    yield "keys.md", "\n\n".join(keys)

    listing = menu("Commands")
    listing.append("These links show where each command matters. A click can have the same effect without "
                   "calling the command. The palette also handles [dig](search.md#f22) and [source](service.md#u01).")
    for cmd in sorted(commands):
        listing += ["### " + cmd, refs(commands[cmd])]
    yield "commands.md", "\n\n".join(listing)

    guide = menu("From the user guide to events")
    for dest in sorted(guides):
        label = dest.removeprefix(REPO + "docs/").replace(".md#", " / ").replace("-", " ")
        guide += [f"### [{label}]({dest})", refs(guides[dest])]
    yield "guide.md", "\n\n".join(guide)

    motion = menu("Motion index")
    motion.append("The clips use sample data. Service demos can use a test provider. The examples marked "
                  "Before the fix show earlier behavior for comparison.")
    for topic in boards["all"]["offsets"]:
        lines = []
        for clip, ids in sorted(recordings.items()):
            if any(topics[i] == topic for i in ids):
                lines.append(f"- [{media[clip]['caption']}]({url(clip)}) · {refs(ids)}")
        for key, n in sorted(events.items()):
            if topics[key] == topic and n.get("motion"):
                lines.append(f"- No clip · {n['motion']} · {link(key)}")
        if lines:
            motion += ["## " + boards[topic]["title"], "\n".join(lines)]
    yield "motion.md", "\n\n".join(motion)
    for name in boards:
        if "refs" not in boards[name]:
            yield name + ".canvas", canvas(name, boards, media, cards, url)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", help="Report stale files without writing")
    parser.add_argument("--media", type=Path, help="Local honeyamp-media Git checkout to verify")
    parser.add_argument("--binary", type=Path, help="Player executable for checking the command list")
    parser.add_argument("--plugin", type=Path, help="Rebuild the plugin map in this journey folder")
    args = parser.parse_args()
    boards = {p.stem: read(p) for p in sorted((ROOT / "data").glob("*.json"))}
    media = read(ROOT / "media.json")
    check_media(media, args.media)
    plugin_outputs = {}
    if args.plugin:
        topics = [path.stem for path in args.plugin.glob("*.json") if path.is_file()]
        require(len(topics) == 1, f"Expected one plugin map in {args.plugin}")
        topic = topics[0]
        require(re.fullmatch(r"[a-z][a-z0-9-]*", topic) and topic not in boards, f"Invalid plugin topic: {topic}")
        board = read(args.plugin / (topic + ".json"))
        standalone = topic if topic not in boards["all"]["offsets"] else None
        if standalone:
            # Host routes still refer to Yandex Music when checking a separate plugin map.
            boards["yandex"] = read(ROOT / "plugin-index.json")
        for name, body in pages({**boards, topic: board}, media, None, standalone):
            if name == topic + ".md":
                body = re.sub(r"\]\((?!" + topic + r"\.)([\w-]+\.md)", r"](" + REPO + r"journeys/\1", body)
            elif name == topic + ".canvas":
                def external(match):
                    dest, label = match.groups()
                    page, _, anchor = dest.partition("#")
                    if page == topic:
                        return match.group()
                    path = page if page.endswith(".canvas") else page + ".md"
                    if anchor:
                        path += "#" + anchor.lower().replace(" ", "-")
                    return f"[{label}]({REPO}journeys/{path})"
                body = re.sub(r"\[\[([^|]+)\|([^\]]+)\]\]", external, body)
            else:
                continue
            plugin_outputs[args.plugin.resolve() / name] = body
        if topic == "yandex":
            boards["yandex"] = plugin_index(board)
    else:
        boards["yandex"] = read(ROOT / "plugin-index.json")
    outputs = dict(pages(boards, media, args.binary))
    outputs["plugin-index.json"] = json.dumps(boards["yandex"], ensure_ascii=False, indent=2)
    for name in outputs:
        outputs[name] = re.sub(r"\[\[yandex(?:\.canvas)?\|([^\]]+)\]\]",
                               r"[\1](" + PLUGIN + "yandex.md)", outputs[name])
        outputs[name] = outputs[name].replace("](yandex.md)", "](" + PLUGIN + "yandex.md)")
    # Wiki links in Canvas are relative to the vault containing the journey folder.
    for name, content in outputs.items():
        if not name.endswith(".canvas"):
            continue
        for target in re.findall(r"\[\[([^|#\]]+)", content):
            file = target if target.endswith(".canvas") else target + ".md"
            require(file == "README.md" or file in outputs, f"{name}: unknown board or note {target}")
    outputs.update(plugin_outputs)
    stale = []
    for name, content in outputs.items():
        path = ROOT / name
        content = content.rstrip() + "\n"
        if path.exists() and path.read_text(encoding="utf-8") == content:
            continue
        if args.check:
            stale.append(str(name))
        else:
            path.write_bytes(content.encode("utf-8"))
    require(not stale, "Rebuild with python3 journeys/build.py: " + ", ".join(stale))
    print(f"{len(boards)} boards, {len(boards['routes']['routes'])} routes, {len(media)} recordings")


if __name__ == "__main__":
    try:
        main()
    except (ValueError, KeyError) as error:
        sys.exit(str(error))
