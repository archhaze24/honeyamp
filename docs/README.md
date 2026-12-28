# honeyamp documentation

This guide describes the development version. [Documentation for 0.4.0](https://github.com/archhaze24/honeyamp/tree/v0.4.0/docs) is also available.

Music services use plugins, which 0.4.0 doesn't support. To connect a service,
[review the upgrade steps](../CHANGELOG.md#unreleased) and build the development version for
[macOS](getting-started.md#building-on-macos), [Linux](getting-started.md#building-on-linux) or [Windows](getting-started.md#building-on-windows).
On Linux you can also [use Nix](getting-started.md#nix).

## First steps

- [Install honeyamp](getting-started.md#install) on [macOS](getting-started.md#macos), [Linux](getting-started.md#linux) or [Windows](getting-started.md#windows).
- [Add a music folder and play an album offline](getting-started.md#play-local-music-offline).
- [Connect a music service](getting-started.md#connect-a-music-service) with or without a local library.
- [Check plugin permissions](plugins.md#check-a-plugin-before-installing), [browse the plugin catalog](plugins.md#connect-a-plugin-catalog) or [open an installed plugin](plugins.md#open-a-plugin).

## Using the player

- [Library](library.md), [folders](library.md#folders), [tags](library.md#tags) and [scanning](library.md#scanning).
- [Browse albums](browsing.md), [make a playlist](browsing.md#playlists) or [filter a tab](browsing.md#the-live-filter).
- [Search](search.md) explains the global popup, what matches and in what order.
- [Playback](playback.md) covers the queue, shuffle, loudness, [listening history](playback.md#sync-listening-history) and [lyrics](playback.md#lyrics).
- [Keyboard shortcuts](keyboard.md) and [`:` commands](commands.md).
- [Configuration](configuration.md), [file locations](getting-started.md#where-honeyamp-keeps-its-files) and [known issues](known-issues.md).
- Desktop integration on [macOS](macos.md), [Linux](linux.md) and [Windows](windows.md).

## For developers and translators

- [Control honeyamp from a terminal](cli.md) or [use the local JSON API](api.md).
- [Build your first plugin](plugins.md#build-the-echo-example), [write a music service plugin](plugins.md#music-sources) or [make web requests](plugin-web-requests.md).
- [Add a translation](translations.md).

[Journey maps](../journeys/README.md) show how the player responds to input.
[Find events by guide section](../journeys/guide.md) or [watch the recordings](../journeys/motion.md).
