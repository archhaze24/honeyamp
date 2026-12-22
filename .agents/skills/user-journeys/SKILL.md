---
name: user-journeys
description: Trace, review and update honeyamp behavior across screens. Use when changing or auditing user actions, shortcuts, commands, focus, animations, playback, service events, error handling or recovery.
---

# User journeys

Start at [the journey index](../../../journeys/README.md). Work from the repository root.
For a question or review, report findings without editing files.

## Trace the change

1. Find the affected event IDs. Search the Markdown or run `python3 journeys/find.py --key Enter --details`.
   Use `--command activate` to follow an action across contexts, or `--topic lyrics --no-clip` for recording gaps.
   Card labels are examples. Check exact default bindings in [keys.md](../../../journeys/keys.md).
2. Follow incoming and outgoing arrows in the topic graph. In `journeys/data/<topic>.json`, each edge runs
   from `fromNode` to `toNode`. Read the related routes, including the branch that returns to the main path.
   Compare the same action in other focus areas. Check marks, pending work, and the previous selection.
3. For an audit, state the starting condition, event, expected response and what is missing or inconsistent.
   Cite the IDs. A sample recording demonstrates one path. It cannot prove a device, live account or retry works.
   Check the implementation when behavior is disputed or before editing it.

## Update the reference

- Keep IDs stable. Change the relevant fields in `journeys/data/<topic>.json` in the same patch as the behavior.
  For a new event, choose an unused number with the topic prefix. Add a node and labeled edges. Give it a free
  rectangle in the group's coordinates. Keep the corresponding route steps and edges in sync in `data/routes.json`.
- Describe what the user or system does, how the player responds, and how to tell whether it worked. Include
  the default shortcut, direction of motion, cancellation and recovery where applicable. Keep user instructions
  in the linked guide. Update guide links, command names and affected cross-topic links.
- Exercise the normal path and an interruption or failure. For animation, inspect adjacent frames around
  entry, reversal and exit. Check reduced motion and keyboard and pointer input where supported.
  Record changed motion with synthetic data following [Recordings](../../../journeys/README.md#recordings).
  Keep binaries out of this checkout. If a clip cannot be shared, use the `motion` field to describe the
  missing example and report the gap. A media upload requires permission.
- Run `python3 journeys/build.py` and `python3 journeys/build.py --check`. Review the generated diff.
  After adding or moving cards, open the affected Canvas at 100% and check for clipped text, overlapping
  labels and broken links. Show which IDs changed, what passed and what remains unverified.
