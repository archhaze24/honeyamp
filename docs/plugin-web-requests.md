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

```sh
rustup target add wasm32-unknown-unknown
cargo build --locked --release -p honeyamp-plugin-sdk --example web_music --target wasm32-unknown-unknown
cargo run --locked -p honeyamp-plugins --example pack -- crates/honeyamp-plugin-sdk/examples/web_music.json target/wasm32-unknown-unknown/release/examples/web_music.wasm web-music.hamp
```

Open `web-music.hamp` in a player built from the same checkout. Check for **Sandboxed** next to
the version and review the permissions. Leave **Allow and enable** checked and click **Install**
after five seconds. Choose **Sign in** on the
[Web Music page](plugins.md#open-a-plugin). Enter a made-up value and press Enter twice.
**Open service** takes focus. Choose **Sign out** to remove the value. You can do this offline.
You can also open the form from the player with `:plugin example.web-music connect`.

The form saves the value without checking it with a server. To try the catalog or audio, replace
the example hosts and handlers with your service's API, rebuild and install the new version.
Turn on network access in Settings → Network, sign in, choose **Open service** and press Enter on a track.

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
    "login": {"mode": "login", "label": "Sign in", "description": "Save a session for this service."},
    "logout": {"mode": "logout", "label": "Sign out", "description": "Remove the saved session."}
  }
}
```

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
    "state": {"step": "exchange"},
    "on_error": true
  }
}
```

On `resume`, check `params.error` first. A missing value gives `sign_in_required`. Otherwise
read `params.result.status`. A successful response includes `text`, up to 512 KiB of UTF-8.
Parse it according to the service's API. The player returns the response body to your plugin,
including any tokens in that body. It discards `Set-Cookie` and other response headers.
It has no cookie jar. Keep secrets out of `state`, settings, logs, plugin
storage and error messages.

The method defaults to GET. POST accepts `form` for URL-encoded fields, `body` for literal JSON,
or neither. Never send both. The player sets the content type. It follows no redirects and
sends each host call once. A new search or playback attempt can invoke your handler again.
Reserve catalog and playback requests for reads. Respect `retry_after_seconds` when present.

## Use a short-lived token

Pass the token from the exchange to the host. Replace the sample value at runtime.
Choose a destination declared with `web_request`. The user sees all these sites under
**Background POST requests** during installation. A field in the sign-in form shows only
the site that receives that field.

```json
{"$call":{"method":"secrets.set","params":{"key":"access","host":"api.example.org","value":"example-token"},"state":{"step":"search"},"on_error":true}}
```

On success, send the search request. The player inserts `access` only for `api.example.org`.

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

Version 0.4.0 has no probe. Until 0.5.0 ships, [build the player](getting-started.md#install)
from the latest `main`. Early builds of the probe return `host_error` for every failure.

A [music source](plugins.md#music-sources) with `honeyamp.playback` can check a URL before
returning it to the player. Declare `network` for the audio host. Both the probe and the
player fetch audio without cookies or authorization headers. If the service requires credentials,
use its API to get a temporary playback URL that works on its own. If every range requires an
authorization header, the player cannot stream that file.

```json
{"$call":{"method":"http.probe_audio","params":{"url":"https://audio.example.org/sample.mp3"},"state":{"step":"resolve"},"on_error":true}}
```

The probe sends a GET with `Range: bytes=0-0` and `Accept-Encoding: identity`.
On success, copy `params.result.url` into `stream.url` in your [`resolve` reply](plugins.md#stream-a-track).
This is the URL you sent, so you can leave temporary links out of `state`. Check
`params.result.seekable` to choose the playback mode.

- `true` means the server returned the requested byte. For files over 256 KiB, it also
  returned a strong ETag, a quoted identifier without the `W/` prefix. It must stay
  the same across requests for that file.
- `false` means the server ignored the range (`params.result.reason` is `range_ignored`)
  or a large file lacked a strong ETag (`no_strong_etag`). If the service supports a
  full download, return `"sequential":true` in the stream to play from the beginning
  without seeking. Early builds omit `reason`.

A failed probe does not tell you whether another playback mode would work. With
`"on_error":true`, check `params.error.code` in the next `resume` call.

| Code | What to check |
| --- | --- |
| `audio_http_403` or another `audio_http_` code | The last three digits are the HTTP status, from 400 to 599. Check access for 403. For 429, wait before retrying. |
| `audio_range_invalid` | Check the status, range, response length, encoding and ETag against the [audio requirements](plugins.md#stream-a-track). |
| `audio_redirect_denied` | Check the destination against the plugin's approved hosts. |
| `audio_redirect_invalid` | Check for a missing or invalid HTTPS destination, a loop or more than three redirects. |
| `audio_timeout` or `audio_network` | The request timed out or the connection failed. |
| `host_error` | The cause is unknown or the player predates these codes. |

Diagnostics omit the URL, headers and response body. Keep temporary playback links out of logs.

The probe checks the first byte only. For a later seek, the player can request a fresh
URL once after HTTP 403 or 410. It does not send seek errors to the plugin. To test
a later block on a file over 512 KiB, repeat the GET in an HTTP client with
`Range: bytes=262144-524287` and `If-Match` set to the first response's quoted ETag.
Expect HTTP 206, the same ETag and `Content-Range: bytes 262144-524287/` followed by
the full size in bytes.

Keep `stream.sequential` the same in `metadata`, radio `next` and `resolve` replies.
The player rejects a track if the mode changes. Web Music uses its service's `seekable`
flag in batch replies. If you only know the mode after probing each audio URL, declare
`"honeyamp.playback":"1.0.0"` and handle `resolve` for each track. This skips batch metadata
and still accepts `sequential`. Opening a large playlist takes more requests.
For radio, choose the mode before returning each track in `next`.
