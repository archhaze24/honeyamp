# Writing a honeyamp plugin

## Build the echo example

With the Rust target `wasm32-unknown-unknown` installed, run this from the repository root.

```sh
cargo build -p honeyamp-plugin-sdk --example echo --target wasm32-unknown-unknown
cargo run -p honeyamp-plugins --example pack -- crates/honeyamp-plugin-sdk/examples/echo.json target/wasm32-unknown-unknown/debug/examples/echo.wasm echo.hamp
```

The second command creates `echo.hamp` using the [included manifest](../crates/honeyamp-plugin-sdk/examples/echo.json).
It requests no permissions.

```json
{
  "api": 1,
  "id": "example.echo",
  "name": "Echo",
  "version": "1.0.0",
  "runtime": "wasm",
  "license": "GPL-3.0-or-later",
  "repository": "https://github.com/archhaze24/honeyamp"
}
```

To start a separate plugin, create a Rust binary crate. In its `Cargo.toml`, add
`honeyamp-plugin-sdk = { path = "../honeyamp/crates/honeyamp-plugin-sdk" }` under
`[dependencies]`, adjusting the path to your checkout. Copy the example into `src/main.rs`.
For a crate named `demo`, run `cargo build --target wasm32-unknown-unknown` in its directory.
Copy the JSON above to `demo.json`, change the ID to `example.demo`, and set the plugin name,
license and repository. From the honeyamp root, run

```sh
cargo run -p honeyamp-plugins --example pack -- ../demo/demo.json ../demo/target/wasm32-unknown-unknown/debug/demo.wasm demo.hamp
```

The [example](../crates/honeyamp-plugin-sdk/examples/echo.rs) uses
`honeyamp_plugin_sdk::export!(handle)` at the crate root. The handler takes a `Request` with
a method name and a JSON object in `params`. It returns `Result<Value, String>`.
The SDK turns `{"api":1,"method":"echo","params":{"id":7}}` into a call to the handler
and encodes its reply as `{"result":{"id":7}}`. An error becomes `{"error":"message"}`.
Each request and reply can be up to 1 MiB, including the envelope.

## Package format and approval

Test the bundled Echo example as both a native executable and a Wasm module without installing it. Run these commands after
building the Wasm example above.

```sh
cargo build -p honeyamp-plugin-sdk --example echo
cargo test -p honeyamp-plugins --test guest -- --ignored
```
Version 1 stores these fields in order.

| Field | Encoding |
| --- | --- |
| Header | ASCII `HAMP` followed by byte `0x01` |
| Manifest length | Unsigned 32-bit big-endian byte count |
| Manifest | UTF-8 JSON, up to 64 KiB |
| Payload | One Wasm module or native executable, up to 16 MiB |

If you built from source, start the player with `cargo run -p honeyamp` and use
`cargo run -p honeyamp -- api` in place of `honeyamp api` in another terminal.
In Settings → Plugins, choose **Install from file…** and select `echo.hamp`. Review the
permissions. **Install** becomes available after five seconds. Select Echo, then **Allow and enable**.
Run `honeyamp api plugins.call '{"id":"example.echo","method":"echo","params":{"id":7}}'`.
You should see `"result":{"id":7}` in the reply.
For your own crate, substitute `demo.hamp` and `example.demo` in the same steps.
For a local update, increase `version` and select the new file from any folder. Keep `id` unchanged.
Updates and disabling a plugin clear approval.

Wasm modules must have no imports. Each invocation gets a fresh instance with up to 32 MiB
of linear memory and a limited execution budget.

**Only approve native plugins from authors you trust.** A plugin with `"runtime":"native"`
must request `"native_code"`. Its executable runs as your user, outside the Wasm sandbox.
The SDK reads a single JSON request on standard input and writes its reply to standard output.
Broker permissions cannot restrict the files or network services it accesses directly.

## Call the host

The player checks permissions for calls made by your plugin. It
reserves the top-level `$call` key in a handler's return value. For example, a plugin with
`"permissions":["player_read"]` can return this value inside `Ok`.

```json
{"$call":{"method":"player.state","params":{},"state":{"step":"read-title"}}}
```

On success the broker invokes the plugin again with method `resume`. Read the saved
`params.state` and the host reply in `params.result`. For this example, the title is in
`params.result.current.title` when a track is loaded. A failed call ends the invocation.
Nested calls and resumes share a limit of 16 plugin invocations with up to 8 plugins
on the call stack.

| Permission | Methods accepted by the broker |
| --- | --- |
| `player_read` | `player.state`, `events.read`, `queue.list` |
| `library_read` | `library.tracks`, `library.albums` |
| `playback_control` | `playback.play`, `playback.pause`, `playback.toggle`, `playback.next`, `playback.previous` |
| `playlist_read` | `playlists.list`, `playlists.get` |
| `playlist_write` | `playlists.create`, `playlists.rename`, `playlists.replace`, `playlists.splice`, `playlists.delete` |
| `{"network":"api.example.org"}` | `http.get` with that exact lowercase `params.host` |

The desktop host currently rejects `http.get`. The broker checks the required permission for every plugin in the call chain.

## Call another plugin

A provider advertises an interface with `"provides":{"example.lookup":"1.0.0"}`.
Add these fields to the caller's manifest to request a compatible provider.

```json
{
  "requires": {"example.lookup": {"version": "^1.0", "provider": "example.index"}},
  "permissions": [{"interface": "example.lookup"}]
}
```

Omit `provider` to accept any matching plugin ID. Each required interface must resolve to
one enabled provider without creating a cycle. If more than one matches, specify `provider` in your manifest. Set `"optional":true` alongside `version` to allow activation without a route.

Include `"interface":"example.lookup"` inside `$call` alongside `method` and `params`.
The provider receives method `interface.call` with all three fields in its `params`.
The caller receives the result through `resume`.

## Verify catalog packages in a custom host

Skip this step for local files.

Pin an independently obtained Ed25519 public key for each source with
`catalog::SourceTrust::new`. Call `verify` on the exact catalog JSON bytes and detached
signature, supplying the current Unix time in seconds. Persist the updated trust state
before using the catalog so rollback checks and revocations survive restarts.

Before installation, use `check_package` to check the selected release against the current,
unexpired catalog, including the package ID, version, byte count and SHA-256 digest.
Check revocations again before restoring a previous package. The registry leaves these
checks to the caller. A valid catalog signature does not establish that the code is safe.
