# Journey maps

For every patch, use the [user-journeys skill](../.agents/skills/user-journeys/SKILL.md) to check the maps
and update all affected paths in the same patch. Run `python3 journeys/build.py --check` before handoff.
Edit the JSON in `data/` and `media.json`. Rebuild the maps and indexes with `python3 journeys/build.py`.
Only this file and README.md are hand-written Markdown here.
