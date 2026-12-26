# Contributing to honeyamp

I'm grateful you're willing to spend some of your precious time developing this mess! Here are some things to
consider before contributing.

## Start with an issue

Before you start on any patch, look through the open and closed
[GitHub issues](https://github.com/archhaze24/honeyamp/issues). If someone already brought it up, join that
thread. Otherwise, click **New issue** on that page.

- **An idea for the player?** Tell me what you'd like to do and what's getting in your way right now.
- **A bug?** Tell me your honeyamp version and OS, how to make it happen, what happened, and what you expected
  to see or hear. If the player closed unexpectedly, you can also share a [local crash report](docs/commands.md#crash-reports).
  It's fine to file an issue without one.

I'd love to talk through your idea with you in the issue. If you'd like to send a patch, wait for me (`archhaze24`)
to confirm what to change in that thread before you start.

I built honeyamp for the way I listen to music, so I'm pretty picky about what goes in. If I pass on a feature,
please don't take it personally. I'm glad you took the time to suggest it.

You can also [build a plugin](docs/plugins.md) or fork honeyamp and make it your own.

## My stance on AI

If you use AI for your code or your docs, I'm completely fine with it, and you're not required to disclose it.
For example, parts of this document were written with AI help because English grammar still trips me up (sorry 😭).

On the other hand, and by the way, if you use AI in music or any other form of art - [fuck you](https://youtu.be/U8dcFhF0Dlk) and please don't
contribute to this project.

I'd love to hear from you in your own words when you open an issue, describe a pull request, or reply to a review.
If you're working with an agent, point it to [AGENTS.md](.github/AGENTS.md).

## Sending a patch

Once you've got my go-ahead in the issue, fork the repo and make a branch for the change. Keep the patch focused
on the issue. Write comments, docs, and commit messages in English. A short subject like
`fix: keep keyboard focus when opening the queue` is plenty.
[GitHub's guide to forks, branches, and pull requests](https://docs.github.com/en/pull-requests/get-started/pull-request-quickstart)

Give the change a spin on the platform you use. If you changed the interface, go through the interaction with the
keyboard and mouse, and update the docs if the steps changed.

Check the [journey maps](journeys/README.md) for every patch. They show how the player responds to
actions and events. Update all affected maps in the same patch, including links to code or docs you moved.
If you edited a map, [rebuild it](journeys/README.md#updating-a-journey). For every patch, run
`python3 journeys/build.py --check` from the repository root.

Open your pull request against `main`. Tell me what changed, how you checked it, and which OS you tried it on.
List the IDs on the event cards you updated, such as [L03](journeys/playlists.md#l03), or explain why the maps still apply.
If a screenshot or a short recording helps show the change, add one you can share. Link the issue and use
`Closes #123` with the actual issue number if the patch resolves it.
[Linking pull requests to issues](https://docs.github.com/en/issues/tracking-your-work-with-issues/using-issues/linking-a-pull-request-to-an-issue)

## Build and check

Build your branch using the instructions for your platform in [Getting started](docs/getting-started.md).
For the test dependencies, including reference audio encoders, see the [CI workflow](.github/workflows/ci.yml).

If you changed Rust code, install the [cargo-nextest test runner](https://nexte.st/docs/installation/pre-built-binaries/)
and run all four commands below from the root of your checkout. Mention any checks you couldn't run in your pull request.

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo nextest run --workspace --no-fail-fast --locked
cargo test --workspace --doc --locked
```

---
*And once again - thank you for investing your time in honeyamp.*
