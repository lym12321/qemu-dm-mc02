# Lab desktop backend protocol

The simulation backend and desktop Lab are released independently. The desktop
application starts one backend process, keeps its stdin pipe open, and opens the
backend's loopback URL in its WebView. Frontend source belongs to the Lab
repository; `sim/lab/static/` is the legacy browser release snapshot.

## Start and stop a desktop session

```text
sim lab serve --port 0 --assets-dir <absolute-frontend-directory>
```

`serve` accepts the same firmware, project, watch, QEMU and board settings as
`lab web`. Port zero selects an available port. `--assets-dir` is required.
After validation and binding, stdout contains one JSON line, flushed immediately:

```json
{"event":"lab-ready","protocol":"dm-mc02-lab/v1","url":"http://127.0.0.1:49152","pid":1234}
```

The caller must parse the URL rather than assume a port. It must check the
protocol before opening the page. Errors go to stderr; startup failure emits no
ready event. Startup creates an idle Lab session without starting QEMU.

Close the parent's stdin pipe, or write the exact line `shutdown\n` (CRLF is also
accepted), to stop. The explicit line supports desktop process APIs that retain
ownership of the stdin handle. The backend closes HTTP/WebSocket
connections, stops the active Lab session, waits for QEMU and native owner
cleanup, removes temporary firmware, and exits zero. Other stdin lines are ignored.
A stdin read error or cleanup failure exits nonzero. Ctrl-C remains supported
and retains the interrupted exit code. The desktop owner should wait for normal
exit before applying its own bounded process-tree termination fallback.

`sim lab web` retains embedded assets, a default port of 8765, the allowed port
range 1–65535, its human-readable startup message, and Ctrl-C shutdown. It does
not exit on stdin EOF. The public Rust `run_web` entry point remains unchanged.

## Frontend snapshot

All nine files below must be nonempty regular files within the assets directory.
Paths that resolve outside that directory are rejected. Files are loaded once
before readiness; HTTP never reads a client-supplied filesystem path. Other
files in the directory are not served.

```text
index.html
app.js
uart-console.js
style.css
vendor/mdui.js
vendor/mdui.css
vendor/xterm.js
vendor/xterm.css
vendor/addon-fit.js
```

`/` serves `index.html`. Existing JavaScript and stylesheet URLs remain the same.
The Lab repository must preserve applicable third-party licenses when shipping
these assets.

## Version and transport

`GET /api/info` returns:

```json
{
  "protocol": "dm-mc02-lab/v1",
  "backend_version": "0.1.0",
  "capabilities": [
    "project", "firmware-upload", "ide-export", "websocket-controller",
    "external-assets", "stdin-shutdown"
  ]
}
```

`backend_version` is the actual Cargo package version; the value above is an
example. Capabilities describe the supported backend interface. Stdin ownership
and external assets apply to `serve`.

The server binds only to IPv4 loopback. Host must be `127.0.0.1` or `localhost`;
when Origin is present it must equal `http://{Host}`, including its port. The
desktop WebView must load the ready URL so its requests remain same-origin.
CORS and a Tauri-specific Origin exception are not enabled. Responses retain
`Cache-Control: no-store` and `X-Content-Type-Options: nosniff`.

Existing `/api/state`, `/api/project`, `/api/ide`, `/api/firmware` and `/api/ws`
routes keep their behavior. A single WebSocket controller owns board input; a
second controller receives HTTP 409. Each command has exactly four fields:

```json
{"id":"request-1","session_id":null,"action":"load","args":{}}
```

`args` is an object. Replies correlate `id` and report `ok`/`accepted`. Successful
replies carry the current session generation. After `load`, subsequent commands use the returned
`session_id`. Stale generations are rejected, except `stop` remains available to
stop the live board. Disconnect releases momentary inputs while preserving the
Lab session; the next controller can observe and stop it. Firmware uploads are
limited to one nonempty file of at most 64 MiB and require an inactive session.
