"""Search the journey sources, including transitions that have no recording."""

import argparse
import json
from pathlib import Path
import re

ROOT = Path(__file__).resolve().parent


def read(name):
    return json.loads((ROOT / "data" / (name + ".json")).read_text(encoding="utf-8"))


def shortcuts(label):
    for part in label.split(" · "):
        yield part
        # A slash by itself opens the filter. A leading comma belongs to its chord.
        # An arrow with operands is a sequence separator, unlike a bare arrow.
        tokens = " ".join(group.replace(" / ", " ") for group in part.split(" → "))
        for key in re.sub(r"\s*\+\s*", "+", tokens).split():
            yield key
            if key.startswith(("⌘/", "⌥/")) and "+" in key:
                pair, tail = key.split("+", 1)
                for prefix in pair.split("/"):
                    yield prefix + "+" + tail
            elif key.startswith("Ctrl+") and "/" in key:
                for suffix in key[5:].split("/"):
                    yield "Ctrl+" + suffix
            elif key == "PgUp/Dn":
                yield "PgUp"
                yield "PgDn"


def matches(step, args):
    if args.key and args.key not in shortcuts(step.get("keys", "")):
        return False
    if args.command and args.command not in step.get("commands", []):
        return False
    if args.no_clip and step.get("clips"):
        return False
    fields = ("id", "title", "state", "trigger", "response", "check", "keys", "motion")
    text = " ".join(step.get(f, "") for f in fields).casefold()
    return all(word.casefold() in text for word in args.words)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("words", nargs="*", help="Words or IDs, matched together on a card")
    parser.add_argument("--key", help="Case-sensitive shortcut or key from a card")
    parser.add_argument("--plugin", type=Path, default=ROOT.parent.parent / "honeyamp-plugins/plugins/yandex-music/journeys")
    parser.add_argument("--topic", choices=read("all")["offsets"])
    parser.add_argument("--command", help="Exact player command")
    parser.add_argument("--route", choices=read("routes")["routes"])
    parser.add_argument("--no-clip", action="store_true", help="Include only events without a clip")
    parser.add_argument("--details", action="store_true", help="Show checks and neighboring nodes")
    args = parser.parse_args()
    routes = read("routes")["routes"]
    count = 0
    for topic in read("all")["offsets"]:
        if args.topic and topic != args.topic:
            continue
        if topic == "yandex":
            path = args.plugin / "yandex.json"
            if not path.exists():
                if args.topic == topic:
                    parser.error("Use --plugin to specify the Yandex Music journey folder")
                continue
            board = json.loads(path.read_text(encoding="utf-8"))
        else:
            board = read(topic)
        for step in board["nodes"]:
            if "trigger" not in step or not matches(step, args):
                continue
            key = step["id"]
            paths = [j for j, r in sorted(routes.items()) if key in r["main"] + r["alternative"]]
            if args.route and args.route not in paths:
                continue
            count += 1
            print(f"{topic}.md#{key.lower()}  {step['title']}  {step.get('keys', '')}".rstrip())
            print(f"  {step['state']} {step['trigger']} {step['response']}")
            if args.details:
                print("  Check", step["check"])
                print("  Routes", ", ".join(paths) or "none")
                print("  Clips", ", ".join(step.get("clips", [])) or "none")
                for edge in board["edges"]:
                    a, b = edge["fromNode"], edge["toNode"]
                    if key in (a, b):
                        print(f"  {a} -> {b}  {edge.get('label', '')}".rstrip())
    print(f"{count} matching events")


if __name__ == "__main__":
    main()
