# Web requests and sign-in for Wasm plugins

Use `http.request` if a service needs a POST for search or a session cookie instead of OAuth.
The player makes the HTTPS request. It can insert a saved value without passing it to your code.
These methods need a player built from the current source tree. They cannot use an OAuth
token stored through [account sign-in](plugins.md#account-sign-in). Use `account.request`
for that token. OAuth catalog searches support GET only.

## Run the Web Music example

The [Rust plugin](../crates/honeyamp-plugin-sdk/examples/web_music.rs) and
[manifest](../crates/honeyamp-plugin-sdk/examples/web_music.json) use fictional servers.
The tests supply the replies for sign-in, search and playback. From the repository root, run

```sh
cargo test --locked -p honeyamp-plugin-sdk --example web_music
```

To try the sign-in form, build a package with Rust and [rustup](https://rustup.rs/).
If you set `CARGO_TARGET_DIR`, replace `target/` in the last command with that directory.

```sh
rustup target add wasm32-unknown-unknown
cargo build --locked --release -p honeyamp-plugin-sdk --example web_music --target wasm32-unknown-unknown
cargo run --locked -p honeyamp-plugins --example pack -- crates/honeyamp-plugin-sdk/examples/web_music.json target/wasm32-unknown-unknown/release/examples/web_music.wasm web-music.hamp
```

Open `web-music.hamp` in a player built from the same checkout. You can try the form offline.

1. Check for **Sandboxed** next to the version and review the permissions. Leave **Allow and enable**
   checked and click **Install** after five seconds.
2. On the [Web Music page](plugins.md#open-a-plugin), choose **Sign in**. If Linux reports a keyring error,
   [unlock the credential store](plugins.md#credential-store-errors) and press Enter to retry.
3. Type a made-up value and press Enter twice. The form saves it without contacting a server.
   Focus moves to **Open service**. Choose **Sign out** to remove the value.

You can also open the form with `:plugin example.web-music connect`.
[See how the sign-in form works](https://archhaze24.github.io/honeyamp/journeys/#plugins/P63/focus).

To try the catalog or audio, replace the example hosts and handlers with your service's API.
Keep the plugin ID and increase `version` in the manifest. Rebuild and pack to a new filename,
such as `web-music-1.0.1.hamp`. The packer won't overwrite an existing file.

Open the new file and choose **Update**. The plugin starts disabled. Choose **Enable**, review
permissions and confirm **Allow and enable**. Turn on network access in Settings → Network.
Sign in again, choose **Open service** and press Enter on a track.

## Declare access

Add these fields to the [manifest](plugins.md#package-format-and-approval). Replace the example hosts
with the service's exact lowercase host names. This example uses one host to exchange a session
cookie, another to search, and a third for audio.

```json
{
  "runtime": "wasm",
  "permissions": [
    {"network": "login.example.org"},
    {"web_request": "login.example.org"},
    {"network": "api.example.org"},
    {"web_request": "api.example.org"},
    {"network": "audio.example.org"},
    {"session": [
      {"key": "session", "label": "Session cookie", "host": "login.example.org"},
      {"key": "device", "label": "Device ID", "host": "login.example.org", "optional": true}
    ]}
  ],
  "actions": {
    "connect": {"mode": "login", "label": "Sign in", "description": "Save a session for this service."},
    "disconnect": {"mode": "logout", "label": "Sign out", "description": "Remove the saved session."}
  },
  "provides": {
    "honeyamp.music-source": "1.0.0",
    "honeyamp.playback": "1.2.0"
  }
}
```

The [music source](plugins.md#music-sources) interface makes **Open service** available.
The [playback](plugins.md#playlist-metadata) interface lets the plugin supply tracks.

Each `web_request` needs a matching `network` permission. This lets your plugin send POSTs
even while the user browses or searches. A server may treat these as changes to the account.
For a public API, omit `session` and the sign-in actions. The player never reads browser cookies.

For a service with its own sign-in, declare one `session` with one to four fields, at least
one required. Omit `account`. Each field needs a unique key, a label of up to 64 characters
and one host with `web_request`. Keys for fields and tokens use up to 96 ASCII characters.
Separate parts with dots. Start each part with a lowercase letter and use only lowercase letters,
digits and hyphens. Reserve the field keys for the form.

The user enters the values into a masked form in honeyamp.
The player keeps them in the system credential store for that plugin and profile.
Each field accepts one line of up to 2048 printable ASCII characters. The player trims outer spaces.
The saved session holds up to eight extra tokens and 2560 bytes in total, including the field names,
token hosts and JSON encoding. The form stays open if saving fails. For host calls, check
`params.error.code`. Shorten the saved data for `quota_exceeded`. For `credential_store_unavailable`,
ask the user to unlock the credential store and retry. For `network_disabled`, direct them to Settings → Network.

## Exchange a session cookie

Each call starts a fresh Wasm instance. For a search, read the listener's query from
`request.params["params"]["query"]` on `interface.call`. The examples use `piano` as that query.
Include the query in `$call.state` so you can read it from `request.params["state"]["query"]`
on `resume`. Copy it into each new `state` until you send the search request.

Return a [host call](plugins.md#call-the-host) from your handler. In this example the player sends
a cookie named `sid` with the saved `session` value. To include `device`, first call
`secrets.status` and add `"device":{"secret":"device"}` to `cookies` only if `keys` contains `device`.

```json
{
  "$call": {
    "method": "http.request",
    "params": {
      "host": "login.example.org",
      "path": "/session/exchange",
      "method": "POST",
      "headers": {
        "Origin": "https://music.example.org",
        "Referer": "https://music.example.org/",
        "User-Agent": "ExampleMusic/1.0"
      },
      "cookies": {"sid": {"secret": "session"}},
      "form": {"client": "desktop"}
    },
    "state": {"step": "exchange", "query": "piano"},
    "on_error": true
  }
}
```

On `resume`, check `request.params["error"]` first. A missing cookie gives `sign_in_required`.
Otherwise read `request.params["result"]["status"]`. A successful response includes `text`, up to 512 KiB of UTF-8.
Parse it according to the service's API. The player returns the response body to your plugin,
including any tokens in that body. It discards `Set-Cookie` and other response headers.
It has no cookie jar. Keep secrets out of `state`, settings, logs, plugin
storage and error messages.

The method defaults to GET. POST accepts `form` for URL-encoded fields, `body` for literal JSON,
or neither. Never send both. The player sets the content type. It follows no redirects and
sends each host call once. A new search or playback attempt can invoke your handler again.
Reserve catalog and playback requests for reads. On HTTP 429, wait for the delay in
`request.params["result"]["retry_after_seconds"]` if present.

## Use a short-lived token

Pass the token from the exchange to the host. Replace the sample value at runtime.
Choose a destination declared with `web_request`. The user sees all these sites under
**Background POST requests** during installation. A field in the sign-in form shows only
the site that receives that field.

```json
{
  "$call": {
    "method": "secrets.set",
    "params": {"key": "access", "host": "api.example.org", "value": "example-token"},
    "state": {"step": "search", "query": "piano"},
    "on_error": true
  }
}
```

On success, use the query from `state` as `form.q`. The player inserts `access` only for `api.example.org`.

```json
{
  "$call": {
    "method": "http.request",
    "params": {
      "host": "api.example.org",
      "path": "/search",
      "method": "POST",
      "headers": {"Authorization": {"secret": "access", "prefix": "Bearer "}},
      "form": {"q": "piano"}
    },
    "state": {"step": "results"},
    "on_error": true
  }
}
```

On the next `resume`, check the response status and parse the tracks in `request.params["result"]["text"]`.
Return a page like this one. Keep each track ID stable for [metadata and playback](plugins.md#playlist-metadata).

```json
{"items":[{"kind":"track","id":"7","title":"Rain","subtitle":"Cloud","duration_ms":182000,"open":false,"play":true}]}
```

For a token in a form field, use `"form":{"access_token":{"secret":"access"},"q":"piano"}`
and omit the Authorization header. Values in `headers`, `cookies` and `form` can be strings or
`{"secret":"key"}` with optional `prefix` and `suffix`. URLs and JSON bodies never expand secrets.
To accept a complete Cookie header such as `sid=one; device=two`, use
`"headers":{"Cookie":{"secret":"session"}}` instead of `cookies`. For separate fields, put
each cookie name and value in `cookies`.

Use only Accept, Authorization, Cookie, Origin, Referer, User-Agent and service headers such
as X-Api-Key. Each part after `X-` must contain ASCII letters or digits, with hyphens between
parts. The player rejects names that override routing or the HTTP method. Check
[`allowed_header`](../crates/honeyamp-core/src/net/plugin_http/request.rs) for the full list.
Names are case insensitive. Do not send duplicate headers.

| Host method | Parameters | Result |
| --- | --- | --- |
| `secrets.status` | `{}` | `{"signed_in":true,"keys":["access","session"]}` or `{"signed_in":false,"keys":[]}` |
| `secrets.set` | `{"key":"access","host":"api.example.org","value":"example-token"}` | `null` |
| `secrets.remove` | `{"key":"access"}` | `null` |
| `secrets.get` | `{"key":"session"}` | `{"value":"..."}` with explicit `"read_session"` permission |

Use `secrets.status` to check which keys exist. In an active session, an authorized `secrets.get`
returns `{"value":null}` for a missing key. Only the user can replace or remove the fields on
the sign-in form. Signing out or disabling the plugin clears the session, including tokens your plugin added.

If a token expires, call `secrets.remove` for that key. Return a retry message on `resume` so
the next attempt can use the saved cookie. If the cookie itself has expired, return
`Err("Sign in to this music service.".into())` from your Rust handler. The service page then
offers **Sign in**. It also offers sign-in if you return an error immediately after a 401,
a `sign_in_required` error or a `secrets.status` reply with `signed_in: false`.

If you need to read a value directly, add `"read_session"` to `permissions`.
This grants access to every value in this plugin's session. The player warns the user
before approval. Without this permission your plugin can still use the values by name.
Choose trusted hosts. The plugin can read anything a server sends back.

## Check whether audio supports seeking

A [music source](plugins.md#music-sources) with `honeyamp.playback` can check a URL before
returning it to the player. Declare `network` for the audio host. Both the probe and the
player fetch audio without cookies or authorization headers. If the service requires credentials,
use its API to get a temporary playback URL that works on its own. If every range requires an
authorization header, the player cannot stream that file.

```json
{
  "$call": {
    "method": "http.probe_audio",
    "params": {"url": "https://audio.example.org/sample.mp3"},
    "state": {
      "step": "resolve",
      "stream": {"title": "Rain", "artist": "Cloud", "album": "Sky", "duration_ms": 182000, "extension": "mp3"}
    },
    "on_error": true
  }
}
```

The probe sends a GET with `Range: bytes=0-0` and `Accept-Encoding: identity`.
On `resume`, read `request.params["state"]["stream"]` for the track fields. On success, add
`request.params["result"]["url"]` as `stream.url` in your [`resolve` reply](plugins.md#stream-a-track).
This is the URL you sent, so keep temporary links out of `state`. Use the result's `seekable` flag.

- `true` means the server returned the requested byte. For files over 256 KiB, it also
  returned a strong ETag, a quoted identifier without the `W/` prefix. It must stay
  the same across requests for that file.
- `false` means the server ignored the range (`request.params["result"]["reason"]` is `range_ignored`)
  or a large file lacked a strong ETag (`no_strong_etag`). If the service supports a
  full response, [choose a single GET mode](plugins.md#tracks-without-byte-ranges). Early builds omit `reason`.

A failed probe does not tell you whether another playback mode would work. With
`"on_error":true`, check `request.params["error"]["code"]` in the next `resume` call.

| Code | What to check |
| --- | --- |
| `audio_http_403` or another `audio_http_` code | The last three digits are the HTTP status, from 400 to 599. Check access for 403. For 429, wait before retrying. |
| `audio_range_status` | Expected HTTP 206 for a byte range or 200 for a complete file. |
| `audio_206_no_range` or `audio_206_no_length` | The partial response lacks `Content-Range` or `Content-Length`, respectively. |
| `audio_206_total` or `audio_206_bounds` | Expect `Content-Range: bytes 0-0/12345`. Replace 12345 with the file size in bytes. Check the total after the slash or the range before it. |
| `audio_206_length` | Expected `Content-Length: 1`. |
| `audio_206_short_body` or `audio_206_long_body` | The probe received fewer or more than one byte. |
| `audio_206_etag` | The ETag is malformed. A missing or valid weak tag on a large file gives `no_strong_etag` instead. |
| `audio_200_content_range` or `audio_200_length` | A full response must omit `Content-Range`. If present, `Content-Length` must be a positive decimal integer. |
| `audio_200_transfer_length` | The server sent both `Transfer-Encoding` and `Content-Length`. |
| `audio_200_transfer` or `audio_206_transfer` | A full response can use `Transfer-Encoding: chunked`. A partial response must omit `Transfer-Encoding`. |
| `audio_200_encoding` or `audio_206_encoding` | Omit `Content-Encoding` or use `identity`. |
| `audio_duplicate_length`, `audio_duplicate_range`, `audio_duplicate_etag`, `audio_duplicate_encoding` or `audio_duplicate_transfer` | The server repeated `Content-Length`, `Content-Range`, `ETag`, `Content-Encoding` or `Transfer-Encoding`. Each must appear at most once. |
| `audio_range_invalid` | Earlier builds grouped [range and full response errors](plugins.md#stream-a-track) under this code. Update the player and run the probe again. |
| `audio_redirect_denied` | Check the destination against the plugin's approved hosts. |
| `audio_redirect_invalid` | Check for a missing or invalid HTTPS destination, a loop or more than three redirects. |
| `audio_timeout` or `audio_network` | The request timed out or the connection failed. |
| `host_error` | The cause is unknown or the player predates these codes. |

The player reports the first failed check. The error omits the URL, headers and response body.
Keep temporary playback links out of logs.

The probe checks the first byte only. During playback, honeyamp can call `resolve`
again after HTTP 403 or 410. A new `resolve` call alone doesn't tell you why.
The player doesn't report later seek errors to the plugin or keep a request log.
To identify the request for a particular seek, use a test server you control.
Record just the requested range and response status as you seek. The decoder
can read several blocks, so a timestamp alone doesn't identify the block.

To check a later block, use an HTTP client and a test file over 256 KiB. If several
requests returned 206, repeat the check for each recorded range. The plugin can't
identify which reply failed validation.

1. Repeat the probe's GET yourself. Copy the quoted ETag and read the total size
   from `Content-Range`. The plugin receives neither header.
2. Send another GET to the same URL with `Accept-Encoding: identity`, `If-Match` set
   to that ETag and the recorded `Range`, for example `Range: bytes=262144-524287`.
3. Expect HTTP 206 and the same ETag. For a 300000-byte file, expect
   `Content-Range: bytes 262144-299999/300000` and `Content-Length: 37856`.
   For files of at least 512 KiB, the range ends at 524287. For HTTP 412,
   check whether the file changed or the server rejected the ETag.
4. For any requested range, keep its start and cap its end at the file size minus one.
   Check both offsets and the total size in `Content-Range`. Both `Content-Length` and
   the actual byte count must equal `end - start + 1`.

Web Music uses its service's `seekable` flag in batch replies. If you only know the mode after probing each audio URL, declare
`"honeyamp.playback":"1.0.0"` and handle `resolve` for each track. This skips [batch lookups](plugins.md#playlist-metadata)
and takes more requests for a large playlist. Version 1.0 omits `buffered_audio`. For a
single GET in that version, return `"sequential":true`.
For radio, choose the mode before returning each track in `next`.

## Buffer a track without a probe

If the service already tells you which files require a single GET, skip `http.probe_audio` for
those files. Declare `"honeyamp.playback":"1.2.0"` and check `params.buffered_audio` on the
original `interface.call` for both `metadata` and `resolve`. For a callback,
carry that boolean in `state`. If the service forbids seeking, always use `"sequential":true`.
Otherwise choose the mode as in [Web Music](../crates/honeyamp-plugin-sdk/examples/web_music.rs).

```rust
// Set service_allows_seeking from the service's rules. Start without delivery flags.
let params = &request.params["params"];
if service_allows_seeking && params["buffered_audio"] == true {
    stream["buffered"] = serde_json::json!(true);
} else {
    stream["sequential"] = serde_json::json!(true);
}
```

Keep the [delivery mode](plugins.md#tracks-without-byte-ranges) and file extension the same
in `metadata` and `resolve`. A mismatch can stop playback with `stream format changed`.
To use a new mode for tracks already in the queue, reopen the list and add them again.
