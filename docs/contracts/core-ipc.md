# ADE core service and IPC contract (S1)

Core IPC contract card of stage S1 (task ADE-9b), written against the binding decisions shared with the platform contract, cited below as "lead decision N". Protocol version 1, store schema version 1. Every S1 implementation card builds against this contract: the core service, the desktop bridge, the store, Git and worktrees, the PTY manager and the UI client.

Ownership (lead decisions). This document owns the wire protocol, operation semantics, the SQLite store and its migrations, Git and worktree procedures, terminal semantics above the PTY (emulator, replay, views, replies), retries, idempotency and errors. `docs/contracts/platform.md` (ADE-9c) owns the OS primitives: the core's lifetime under each service manager, the single-instance lock, the local endpoint and its peer check, process start, process trees, containment and survivors, PTY creation, input, resize and close, paths with canonical identity, shells and environment, the secret store and traces. Where this contract needs an OS primitive it names the platform interface (`Trait::method`) and does not restate how it works. Section 8 lists every interface used and every assumption made about it; names are those of platform.md. Items that implementation cards close are in section 12.

Machine-readable schemas (JSON Schema 2020-12) are in `contracts/core-ipc/`: one file per message family (`session`, `projects`, `worktrees`, `terminals`, `events`), plus `envelope.schema.json` and `common.schema.json`. Each family has `<family>.valid.json` and `<family>.invalid.json` with at least one valid and one invalid case per operation and event (section 2.10).

[Quick sessions](quick-sessions.md) defines the built-in `space` project kind, the `quick_sessions` feature and its shell and agent operations. The implementation cards add their schemas and conformance examples.

Words: "must" is a requirement on the implementation; "client" is any program on the other end of a connection (the desktop UI through the bridge, the phone UI from S7, the CLI from S12); "core" is the ADE core service; "admitted" is defined in 2.8.

## 1. Process model

### 1.1 The core

- One core per OS user: `ade-core`, an unprivileged per-user process that the OS service manager starts and supervises as platform.md section 3 describes (`CoreLifetime`).
- The core owns every PTY and every child process it starts (through `PtySystem` and `ProcessSupervisor`), every Git command ADE runs, the SQLite store (section 6), the event journal (section 7) and the output rings (section 5). No other ADE process holds these. The desktop window, the phone browser and the CLI are views and requesters.
- The core is ADE's terminal holder (`docs/product.md` item 12). A holder process separate from the core is open choice O1.
- `ade-core --ade-env-dump` is the platform's environment probe (platform.md 5.1). `main()` checks for it first and calls `env_dump_main()` before it takes the lock, opens a log or reads configuration.

### 1.2 Starting, a refused second start, readiness

There are two ways to start the core.

- A raw start runs the `ade-core` binary. The service manager does this, and so can a person or a test.
- A supervisor start is `CoreLifetime::start(StartWait::No)`, called by the desktop bridge (later the CLI). It is idempotent: with a live core it returns `Started::AlreadyRunning`, and contention with a core that is still starting is retried by `start()` within `START_BOUND` (10 s, platform.md 3.2). The lock itself does not wait (lead decision 1). The caller then connects with `LocalIpc::connect(timeout)` and reads the core's state from `welcome`. The running-instance handle of lead decision 1 is that pair (platform.md 3.1): `Started::AlreadyRunning { record }` carries the platform's `InstanceRecord` (process identity, endpoint, core version, phase), `LocalIpc::connect` gives the channel to that endpoint, and `welcome.core.instance_id` names the instance on the connection. No client signals or waits on a bare pid (lead decision 19). On Linux and Windows the bridge compares the server pid its server check reads (platform.md 2.4) with `record.process.pid` and drops the connection when they differ; on macOS, where that pid may not be readable, the uid check and the record's identity check stand alone (platform.md 3.1).

A raw start that cannot run writes exactly one JSON line to stderr and exits with a fixed status. The service manager must not restart the core after status 3, 4 or 5 (assumption A4 in section 8).

| Exit status | stderr line | When |
| --- | --- | --- |
| 0 | none | Ordered stop finished (1.5). |
| 3 | `{"error":"already_running","pid":<number or null>,"endpoint":"<address>"}` | `CoreLifetime::acquire_instance` returned `PlatformError::AlreadyRunning { pid, endpoint }`: another live core holds the lock. `endpoint` is the socket path or the pipe name. This process touches neither the store nor the endpoint (lead decision 1). |
| 4 | `{"error":"runtime_dir_unavailable","detail":"..."}` | `Paths::rendezvous` or `acquire_instance` returned `RuntimeDirUnavailable` or `PathTooLong`. On Linux an unset `XDG_RUNTIME_DIR` is refused this way; there is no `/tmp` fallback (lead decision 2, platform.md 2.1). |
| 4 | `{"error":"endpoint_unavailable","detail":"..."}` | `LocalIpc::bind` failed, for example `Conflict` for a leftover path that is not our socket (platform.md 2.3). |
| 5 | `{"error":"state_dir_unavailable","dir":"<role>","detail":"..."}` | `Paths::ensure_private_dir` refused one of the core's directories (6.1). |
| 1 | `{"error":"internal","incident":"<id>"}` | Any other fatal error before the endpoint serves. |

Readiness has two levels (lead decision 3):

- Service readiness: after `acquire_instance` and `LocalIpc::bind` the core calls `CoreLifetime::notify_ready()`. From then on clients can connect, and `welcome.core.state` is `starting`.
- Application readiness: after the store is open and start-up recovery (1.7) has finished, the state becomes `ready` and the core publishes `core.updated`. Clients learn it from `welcome` or from the `core` topic, never from the service manager.

### 1.3 Core states

| State | Meaning | What clients get |
| --- | --- | --- |
| `starting` | Endpoint bound; store opening or migrating, or held by another connection for less than 12 s (6.2); recovery running (1.7). | `core.status`, `events.unsubscribe`, and `events.subscribe` with `topics` exactly `["core"]` work. Every other operation returns `not_ready` (not admitted, retryable, `details.retry_after_ms`). |
| `ready` | Normal operation. | Everything. |
| `degraded` | The store cannot be used: `store.state` is `store_too_new`, `migration_failed`, `foreign`, `locked` or `unavailable` (6.2). | `core.status`, `core.reload_environment`, `events.unsubscribe` and `events.subscribe` to `["core"]` work. Every other operation returns `store_unavailable` with `details.state`. The core stays degraded until it is restarted, except with `locked`: it opens the store by itself once the store is free, and goes through `starting` to `ready` (6.2). |
| `stopping` | Ordered stop in progress (1.5). | New requests get `shutting_down`; then `bye`. |

The `hello` of a CLI session (control.md 3.4) needs the store as well, because the store holds the sessions. Before the core is `ready` it is answered with a `bye` that carries the same code, message and details as any other request would get: `not_ready` or `store_unavailable`, and `shutting_down` once a stopping core has no store. The core answers before it looks at the proof, so a known and an unknown proof get the same `bye`. Event: an agent runs a command while the store is held, hears `unauthenticated`, and believes that it has lost its access.

A missing Git is not a core state: `git.available` is false, Git operations return `unavailable` with `details.dependency: "git"`, and terminals work.

### 1.4 Window or phone closes: detach

Closing or reloading the desktop window ends the bridge's connection; closing the phone tab ends its WebSocket. Both are a detach: the core drops that connection's subscriptions and attachments and nothing else. Terminals, their children and their rings keep running, and a later `terminal.attach` gets a replay or a snapshot (section 5). The core never stops a child merely because the connection went away. platform.md 3.3 confirms this on all three systems. The desktop setting **При закрытии окна** can instead request the deliberate stop described in 4.10. `keep` is the default. `ask` asks at each close and can save the selected action.

### 1.5 Ordered stop

When `CoreLifetime::stop_requested()` resolves (a `CoreLifetime::stop` call, the service manager's stop, or the session ending, platform.md 3.3) the core:

1. switches to `stopping`, calls `InstanceGuard::set_phase(Stopping)` and `CoreLifetime::notify_stopping()`, and answers new requests with `shutting_down`;
2. gives accepted requests up to 1 s to finish, then ends every running generation in parallel by the close procedure of 4.5.9, with grace `stop_grace_ms` from the configuration (default 3,000, at most 10,000), and records each with `end_reason: core_stop`;
3. leaves running operations for the next start to settle (4.6);
4. settles the restore commit, sends `bye` with `shutting_down` to every connection, closes the remote endpoint (4.8) and closes the store;
5. publishes `shutdown_ready` on the native instance record (platform.md 3.2) after it has proof that the selected generations stopped, the restore commit settled and SQLite closed. If any proof is missing, it skips that publication. Then it calls `Trace::flush(2 s)` (platform.md 1.7), finishes the account wait below and exits. A task that outlives these waits can still hold the store. The instance lock goes only after the store's connection has closed.

Per terminal, step 2 is one `PtyControl::close(grace)`, bounded by `grace + 4 s` including the end of output (platform.md 1.4.3, 4.5.9). Terminals stop in parallel. With up to 1 s for request draining, 1 s for connection draining, 1 s for the remote endpoint to tell its peers and 2 s for the trace flush, the ordered-stop bound for these waits is `stop_grace_ms + 9,000 ms`, at most 19 s. Lead decision 4 has the Linux unit send the stop signal to the core only (`KillMode=mixed`) so the core ends its children in this order. platform.md 3.2 sets `SHUTDOWN_BUDGET` to 35 s and `TimeoutStopSec=45`.

One more wait runs beside these steps. When a Claude Code client of the core still runs in an account's folder, for a reading of the limits or a check of the sign-in, the core exits only after it has ended: cut off, it could lose the account's sign-in ([accounts.md](accounts.md) 1.5). No such client starts after the stop signal. The wait is at most 35 s from that signal, so the 45 s of the service manager hold, and it costs nothing when no client runs. A client that is only introduced for a check is let go as soon as no `claude auth status` runs beside it: its input closes then, and it ends its renewal by itself. The same 35 s hold for both. `bye` and the end of the terminals do not wait for it, but the instance lock does, so a new core starts after it. An answer that comes after the store has closed is not stored. After 35 s the core exits all the same and writes `account.client_stop_timeout` to the trace.

### 1.6 Crash, logout, reboot: what is lost, what is restored

platform.md 3.3 states that a core crash, a logout without lingering and a reboot end every terminal on all three systems, because the core holds the PTYs and the containment units, and that the restarted core has only its records. `ProcessSupervisor::find_survivors` reports processes that escaped, expected only where containment is incomplete (4.5.10).

| Event | What happens | Restored | Not restorable |
| --- | --- | --- | --- |
| Core crash | Every terminal ends. Who restarts the core differs (platform.md 3.3): on Linux the user unit's `Restart=on-failure` when the core runs under systemd; a detached core (no user manager) and the core on Windows and macOS are started again by the app's next `CoreLifetime::start`. | Store: projects, worktrees, terminal rows (tabs) and generations, operations. Terminal rows come back `lost`, ready for `terminal.respawn` in the same tab, cwd, shell and size. | Running processes, their screens and scrollback (output is not persisted, open choice O2), input queued but not yet written (4.5.5). |
| Stop-all on window close | The desktop prepares the agent generations, then requests the platform’s ordered stop. Phone connections end until a new core starts. | The stored tab IDs and order, plus the role sessions selected by 4.10. A role at its account limit stays stopped. | The old processes, scrollback, and in-flight turns. |
| Ordered stop (logout, service stop, upgrade) | 1.5. | As for a crash. | As for a crash. |
| Logout | The core lives as long as the user's service manager does (platform.md 3.3): on Linux it ends with the last session unless an administrator turned lingering on, in which case the core and its terminals keep running. ADE does not turn lingering on (open choice O3). | As for an ordered stop. | As for a crash. |
| Reboot or power loss | Nothing runs. A reboot counts only when `BootId::proves_reboot_since` says so: the generation's recorded boot (`BootId::parse` of its `ProcessIdentity.boot`) and `ProcessSupervisor::boot_id()` are both `Known` and differ (lead decision 18, platform.md 1.3). Then the generation ends with `reboot` and its survivor flag clears, because nothing survives a reboot. When either is `Unknown` the core assumes no reboot: the generation ends with `core_crash` and keeps its flag. Windows reports `Unknown` always, so there a reboot looks like a crash; its Job Objects end every tree with the old core anyway (platform.md 1.5.2). | As for a crash. | As for a crash, plus store transactions not yet synced (6.3 uses `synchronous=FULL`). |

Clients treat a lost connection the same on every OS: start through `CoreLifetime::start`, connect, compare `welcome.core.instance_id` with the one they had, and resubscribe (7.4). S2 adds agent recovery (resume the same vendor session in the same tab); S1 gives it the tab, the generation history and the `lost` state.

### 1.7 Start-up and recovery order

1. Handle `--ade-env-dump` (1.1).
2. Build the platform, take the instance lock, which writes the instance record in phase `Starting` (status 3), create directories (status 5), bind (status 4), `InstanceGuard::set_phase(Serving)`, `notify_ready`. State `starting`; connections are accepted.
3. Store: inspect, initialize or back up and migrate, and open (6.2, 6.4); check that the newest recorded backup exists (6.4). A store that another connection holds is waited for (6.2). On any other failure the core becomes `degraded` and skips steps 4-6.
4. Processes: the `RecordedTree` of every generation without `ended_at`, of every running operation's Git step, and of every record still flagged go to `ProcessSupervisor::find_survivors`; all of them come from earlier core instances. A step or generation whose tree was never recorded is judged by its recorded unit kind (4.5.10). Each survivor in `exact` is killed with `ProcessSupervisor::kill_survivor`, except on macOS; `related` processes are evidence, never killed (4.5.10, platform.md 1.5.2). Flags are set by the evidence rule of 4.5.10 (lead decision 16). The generations end with `reboot` when a reboot is proven (1.6), else `core_crash`, and their terminals become `lost`.
5. Projects, in parallel, each inside its repository queue (4.4.7): check the project's identity (4.3), read Git's worktree list once, settle the project's running `worktree.create` and `worktree.remove` operations (4.4.8) using that list, then reconcile the remaining rows (4.4.6).
6. Settle the remaining running operations (4.6).
7. State `ready`; publish `core.updated`.

Git-dependent recovery runs in step 5 with the list it needs; nothing settles worktree operations before Git has been read, and no Git step is settled by its table while its tree may still run (4.4.8).

## 2. Transport and framing

### 2.1 One protocol, four carriers

| Carrier | Used by | Stage | Message boundary |
| --- | --- | --- | --- |
| Local endpoint (`LocalIpc`: a Unix socket, a named pipe on Windows) | Desktop bridge; the `ade` CLI (S12, control.md) | S1 | Length-prefixed frames (2.2) |
| WebSocket on the LAN listener, plain HTTP in the first cut (4.7) | A browser on the home network, the phone's included | S7 first cut (ADE-26) | One WebSocket message per frame (2.3) |
| One QUIC stream of the remote endpoint, through our relay (4.8) | The owner's phone away from the home network | S7 remote, step A (ADE-43) | Length-prefixed frames as 2.2 |
| WebSocket on 127.0.0.1, test builds only | Playwright e2e of the built UI | S1 | As 2.3 |

The core has one dispatcher (2.6). Every carrier delivers the same frames to it, and an operation behaves the same on every carrier except for the principal and grants that authentication gives (section 3).

The loopback test carrier:

- exists only in builds with the cargo feature `test-loopback`; ADE-9a's `check` fails if a release profile enables it, and a core without the feature answers its auth scheme with `unauthenticated`;
- starts with `--test-loopback <port-file> --test-origin <origin>` and with the platform's test isolation (`PlatformConfig.root_override` and `instance_suffix`), so a test core never touches the owner's store, lock or endpoint;
- binds `127.0.0.1` on port 0 and writes `{"port": <n>, "token": "<base64 of 32 random bytes>"}` to `<port-file>` inside a directory made by `Paths::ensure_private_dir`;
- accepts an upgrade only with `Origin` equal to `--test-origin` and the subprotocol `ade-core.1`; `hello.auth` must be `{"scheme": "loopback-token", "proof": "<token>"}`, compared in constant time; the principal is `{"kind": "owner", "via": "loopback-token"}`;
- uses the limits, frames and operations of the local endpoint.

### 2.2 Local endpoint and the desktop bridge

The core binds `LocalIpc::address()` with `LocalIpc::bind(&InstanceGuard)` and takes connections from `IpcListener::accept`. Location, owner-only access and the peer and server checks are platform.md section 2; on Linux that is a 0700 directory, a 0600 socket and a mandatory peer UID check (lead decision 2). Each connection is an ordered, reliable byte stream without message boundaries (platform.md 2.5), and the `hello` deadline starts when `accept` returns (platform.md 2.4). Framing:

```
u32 length (big-endian)   number of bytes that follow: 1 + payload length
u8  type                  0x00 = JSON text frame (UTF-8), 0x01 = binary data frame (2.5)
    payload
```

`length` is at least 1. Before `welcome` it is at most 65,537 (one `hello` of up to 64 KiB); after it, at most `limits.max_frame_bytes + 1` in both directions. A longer frame closes the connection after `bye` with `frame_too_large`; an unknown type, invalid UTF-8 or invalid JSON closes it after `bye` with `bad_frame`.

The desktop bridge is the Tauri shell process (`app/src-tauri`). It holds one endpoint connection per window, never parses frames and adds no authentication. Its contract with the webview:

| Call | What the bridge does |
| --- | --- |
| `core_open()` returns `{conn}` and takes a channel | `CoreLifetime::start_for_desktop(StartWait::No)`, then `LocalIpc::connect(10 s)`. An optional separate channel reports the wait for a live stopping core (platform.md 3.2). Every frame read from the core becomes one channel message: the type byte followed by the payload. Failure fails the command with `{code: "core_unreachable", detail, cause?}`, a bridge error outside the protocol; `cause` names what kept the core from starting or answering, where the bridge can tell (`app/src-tauri/src/start_cause.rs`). |
| `core_send(conn, body)` | `body` is a raw request body: type byte 0x00 and one JSON frame. The bridge writes it as one socket frame and resolves the call after the write. The client library sends one `core_send` at a time per connection and awaits it, so frames keep their order. |
| `core_close(conn)` | Closes the socket. |
| End of stream | When the core closes the connection or the socket fails, the bridge sends a last channel message, type byte 0xFF followed by UTF-8 JSON `{"reason": "eof" or "error", "detail"}`, and nothing after it. |

Tauri documents that channels "are designed to be fast and deliver ordered data", that the event system is not suited to large amounts of data, and that commands can read "the raw body payload" of a request ([calling the frontend](https://v2.tauri.app/develop/calling-frontend/#channels), [calling Rust](https://v2.tauri.app/develop/calling-rust/)). Its pages show channels carrying serialised values and `tauri::ipc::Response` returning array buffers from commands; raw bytes through a channel are not documented there. So the bridge card qualifies raw channel messages and otherwise sends base64 text of the same bytes (open choice O9). The protocol does not change either way. The webview's client library has two transports with one interface, bridge and WebSocket, and nothing above them knows which one it uses.

### 2.3 WebSocket mapping

A text WebSocket message carries exactly one JSON text frame; a binary message carries exactly one binary data frame (without the 5-byte prefix of 2.2). The client offers the subprotocol `ade-core.1` in `Sec-WebSocket-Protocol`, the server must select it, and the digit is the protocol major version ([RFC 6455](https://www.rfc-editor.org/rfc/rfc6455), sections 1.3 and 11.3.4). The server checks `Origin` and `Host` and answers an unacceptable origin with HTTP 403, as RFC 6455 section 10.2 recommends. Close codes: 1008 (policy violation) for authentication failures and a revoked device (`capability_revoked`), 1009 for an oversized message, and from the private range 4000-4999: 4001 `shutting_down`, 4002 `unsupported_version`, 4003 `bad_frame`, 4004 `slow_consumer`. A `bye` precedes every close the core starts while the connection still drains.

The LAN listener (4.7) upgrades only `GET /core`, and only when the request carries exactly one `Host` and one `Origin`, `Host` is the address and port the connection reached (`192.168.1.20:8740`), and `Origin` is `http://` followed by that `Host`. The listener serves the interface itself, so its own pages pass; a page of another site open in the same browser does not, nor does one under a name that resolves to the listener's address (DNS rebinding). Pairing and device tokens are 4.7; TLS and expiring sessions are not in the first cut (3.3).

### 2.4 JSON frames, limits

Every JSON frame is an object with `t` (frame type). Schemas: `envelope.schema.json`.

| `t` | Direction | Fields | Purpose |
| --- | --- | --- | --- |
| `hello` | client to core, first frame | `protocol` (versions the client speaks), `client` (name, version), `features`, `auth` (section 3) | Open the session. The core waits at most `hello_timeout_ms` (5,000) and accepts no other frame before it. |
| `welcome` | core to client | `protocol` (chosen), `core` (version, `instance_id`, `installation_id`, `build`, `boot`, state, `started_at`), `features`, `limits`, `principal`, `grants`, `session` (S7) | Session open. |
| `req` | client to core | `id`, `op`, `args`, `op_id` (operations with idempotency `op_id`), `approval` (reserved, S12) | One operation. |
| `res` | core to client | `id`, `ok`, `ev`, then `result` or `error` | Exactly one per `req`. `ev` is required on success and failure. |
| `evt` | core to client | subscription event: `sub`, `ev`, `name`, `data`; subscription notice: `sub`, `name`, `data` (no `ev`); stream event: `stream`, `name`, `data` | Sections 5 and 7. |
| `ntf` | client to core | `op`, `args` | Fire and forget; only `stream.ack` in protocol 1. No response; an unknown or invalid `ntf` is dropped and logged. |
| `bye` | core to client, last frame | `code`, `message`, `reconnect_after_ms`, `details` | The core is closing this connection. |

Rules:

- `core.installation_id` is the store's UUIDv7, created once on initialization or migration to schema 2. It survives restarts and updates. The field is absent until the store is ready or if it cannot open. Clients that connect during startup can read it from `core.updated` or `core.status` once the store is ready.
- `core.build` is the build id compiled into the core (ADE-10r): `<version>-<release>+<commit>`, such as `0.1.0-42+314159265358`, with the RPM's release number and the first 12 characters of the commit; a build outside the packaging script reads `<version>-dev+unknown`. `welcome`, `core.status` and `core.updated` carry it, and the instance record's `core_version` holds the same string (platform.md 3.1). The desktop window compares it with its own build id and, when they differ, offers to restart the core (stop, then start through `CoreLifetime`). A core older than ADE-10r omits the field, which a client treats as another build.
- A client may send requests right behind its `hello`, each within the limit that holds before `welcome` (2.2); the core answers them after `welcome`, and none of them when it refuses the `hello`.
- `id` is chosen by the client, an integer from 0 to 2^32-1. A `req` whose `id` equals one still waiting for its `res` on the same connection closes the connection with `bye` `bad_frame`, `details.reason: "duplicate_id"`. Responses may arrive in any order.
- Integers in JSON are at most 2^53-1. Timestamps are RFC 3339 `date-time` strings in UTC with milliseconds, such as `2026-12-08T09:12:03.120Z` ([RFC 3339](https://www.rfc-editor.org/rfc/rfc3339), section 5.6).
- No secret is placed in any frame the core logs. The core logs `op`, `id`, `op_id`, the error code and timing, never `args` values, environment values or terminal data.

Limits, sent in `welcome.limits` and in `core.status`:

| Limit | Default | Meaning |
| --- | --- | --- |
| `max_frame_bytes` | 4,194,304 | Largest JSON or binary frame after `welcome`, both directions. A read whose response would exceed it fails with `response_too_large` (7.3). |
| `max_inflight` | 64 | Requests waiting for a response per connection; more gives `too_many_requests`. |
| `max_input_bytes` | 65,536 | Decoded bytes per `terminal.input`. |
| `input_queue_bytes` | 1,048,576 | Input waiting to be written, per terminal (4.5.5). |
| `max_snapshot_bytes` | 2,097,152 | Largest snapshot (5.2). |
| `journal_events`, `journal_ms` | 10,000; 600,000 | Event journal window (7.3). |
| `max_sub_pending` | 2,000 | Events queued for one subscription before it is dropped as lagged (7.3). |
| `max_outbound_bytes` | 16,777,216 | Everything queued for one connection; over it the core closes the connection (7.3). |
| `hello_timeout_ms` | 5,000 | Wait for `hello`. |

### 2.5 Binary data frames

Terminal output and snapshots travel as binary frames, never as JSON. Layout (all integers big-endian):

```
offset size  field
0      1     kind      0x01 = OUTPUT, 0x02 = SNAPSHOT
1      1     flags     SNAPSHOT: bit 0 = last chunk; OUTPUT: 0
2      2     reserved  0
4      4     stream    stream number from terminal.attach (connection-local, never reused)
8      8     seq       OUTPUT: ring position of the first payload byte; SNAPSHOT: the snapshot's cut position
16     n     payload   1 to 65,536 bytes
```

A snapshot of 0 bytes has no SNAPSHOT frame: its `stream.snapshot` event (5.2) completes it.

A binary frame from a client closes the connection with `bad_frame`; clients send input through `terminal.input` (4.5.5). A client ignores binary frames for a stream number it has detached.

### 2.6 Dispatch and validation

The envelope is extensible and each operation is strict (lead decision 9). For every `req` the dispatcher runs these steps in order, and the first that fails decides the response:

1. Frame and base envelope (`envelope.schema.json#/$defs/request_base`): `op` must match the operation name syntax `^[a-z][a-z0-9_]*(\.[a-z][a-z0-9_]*)+$` and unknown top-level fields are allowed. Failure: `bad_frame`, connection closed.
2. Look up `op` among the operations of the negotiated version and features. Not there: `unknown_op` with `details.op`, connection kept.
3. Validate the whole `req` against the operation's request schema (strict: `unevaluatedProperties: false`). Failure: `invalid_argument` with `details.pointer`.
4. Core state (1.3): `not_ready`, `store_unavailable` or `shutting_down`.
5. Coarse authorization: the principal's grants (3.2) must name `op` in some scope. Failure: `permission_denied`.
6. Receipt, for operations with an `op_id` (2.8): look the `op_id` up in the store. If it is stored, the request is a retry. A different `op` or argument hash gives `op_id_conflict`. Otherwise the core authorizes the stored receipt, not the live target: the caller's current grants must cover the scope recorded at admission (`permission_denied` otherwise), and the answer is the stored outcome, or `op_in_progress` while the operation runs. Nothing about the target is checked again, because a successful operation may have changed or deleted it: a retried `worktree.remove` whose first response was lost gets its stored success, not `not_found`. If the `op_id` is not stored and its timestamp lies outside the window of 2.8, the answer is `op_id_expired` or `invalid_argument`; otherwise the request is new.
7. Resolve the target (project, worktree, terminal or stream) and authorize again against its scope and generation. A target that does not exist gives `not_found` only when the principal holds an `all` scope for `op`; otherwise `permission_denied`, so an S12 role cannot probe for ids outside its grant.
8. The operation's checks and admission (2.8), then the operation. An operation that runs inside a repository queue or a terminal's serial order looks its `op_id` up once more after entering it, so two requests racing with one new `op_id` are admitted once.

Request schemas are the core's input contract and are strict. Response and event schemas describe what a protocol-1 core sends with the negotiated features; they leave objects open, so a client that validates them, or decodes with them, never rejects a field it does not know. The core's conformance test adds the strict check for its own output: every object the core encodes carries only properties the schema declares (2.10).

### 2.7 Version negotiation and features

`hello.protocol.versions` lists the major versions the client speaks; the core picks the highest one it also speaks and returns it in `welcome.protocol`. None in common: `bye` with `unsupported_version` and `details.supported`. Within a major version, additions are opt-in by feature name: `hello.features` lists what the client understands, `welcome.features` what the core enables, which is the intersection. A core sends a field, event, error code or operation that a feature adds only to a connection that negotiated that feature. Protocol 1 defines no optional features; S7 and S12 add theirs without a new major version. A major version changes only for a breaking change to the envelope, the framing or an existing operation's meaning. A feature name is 1 to 64 characters of lowercase letters, digits, `.`, `_` and `-`, starting with a letter (`Feature` in `session.schema.json`); `create_project` (15.1) has an underscore.

`window_close` is available to the local owner and paired phone. It adds the optional close preference and restore summary to `core.status` and enables the operations in 4.10.

`worktree_cleanup` adds `Worktree.pinned_at`, the `cleanup` argument of `worktree.remove`, the operations and the event of 4.4.9 and the error `worktree_kept`. The local owner, a paired phone, roles and `ade` can negotiate it.

`worktree_changes` adds the operation `worktree.changes` (4.4.10). The same callers can negotiate it.

`worktree_commits` adds the operation `worktree.commits` (4.4.11). The same callers can negotiate it.

`project_memory_discovery` adds `project.memory_preview` and `project.memory_confirm` for the local peer owner with `control`. The requests and results are specified in [control 7.4.1](control.md#741-project-memory-discovery-ade-1058). This feature also advertises [the memory setup choice in project creation](projects.md#memory-files-in-a-creation-plan).

`project_branches` adds `project.branches`, `project.branch.prepare`, and `project.branches.updated` (4.3). The local owner and paired phones can negotiate it. Preparation also requires the task-policy write grant.

`terminal_files` adds the operation `terminal.file` (4.5.14). Only the local owner can negotiate it: the file opens in an editor on that computer.

`agent_answer` adds the operations `agent.question` and `agent.answer` (4.5.16). Only the local owner and a paired phone can negotiate it.

`attachments` adds `attachment.put` (4.5.17) for the owner's window and authenticated paired phones on both carriers. Connections that lack the feature or grant keep their existing input controls.

`codex_task_starts` tells a local owner or paired phone with `agents` that the core supports `agent.codex_task_starts`, `agent.codex_task_setup` and `agent.codex_task_start_action` ([adapters.md](adapters.md), held Codex starts).

`unread_wait` adds the value `unread` to the closed list `Waits.reason` (waiting.md 2). Only the local owner and a paired phone can negotiate it. A connection without it gets such a tab without `waits`, in lists, snapshots, events and `terminal.read`. Event: adehq was updated, and a phone still has the page of the version before open.

`unread_wait_routing` requires `unread_wait`. It tells the window that the core only projects that reason when the person is its recipient. A window connected to an earlier core hides worker and reviewer unread waits.

`try_failed_wait` adds the value `try_failed` to the same list (waiting.md 2), for the same two kinds of connection and in the same way: without it such a tab comes without `waits`. Event: a page of the version before has no words for the reason.

`payer_changed_wait` adds the value `payer_changed` to the same list, for the same two kinds of connection and in the same way.

`key_sign_in_wait` adds `key_sign_in` for an owner window or paired phone that offers both `agents` and `accounts`. It shows a running role waiting for repair to its linked API key. An older connection receives the tab without that wait reason.

`letters_held` requires `agents`. It adds the operation `agent.go_on` (4.5.18). Only the local owner and a paired phone can negotiate it. The page offers the button only with it.

`wait_end` requires `tasks`. It adds the argument `ends_in_ms` of `event.wait` (tasks.md 4.2). Every caller of that operation can negotiate it. Event: `ade` was replaced with an update, and the core of the version before still runs.

`limit_goes_on` lets an owner window or a paired phone with `agents` and `accounts` receive `terminal.limit_goes_on` in a snapshot or update. For a role stopped at its subscription limit, `false` means the person has to start it and `true` means the core can try by itself. The field is absent while the core has yet to determine the answer and for connections without the feature. `terminal.limit_room` goes with it under the same feature. For a vendor or project threshold stop it is present and `true` only where `limit_goes_on` is `false` and a reading after the stop proves room on that account ([accounts.md](accounts.md) 5.3). An exhausted vendor window never proves room. Where `limit_goes_on` is `false`, the tab says with it that the limit has reset, and without it, once the reset that the stop named is over, that only this time has passed. Both lines ask the person to start the agent.

`refused_starts` requires `agents` and `accounts`. The local owner and paired phones with the ordinary launch grant can negotiate it on connections without a project-bound principal. It adds `Terminal.refused_starts`, the no-tab roster fallback `AdapterRole.refused_starts`, `Waits.reason = "start_refused"` and the operations in adapters.md 8.1. Scope the projection and actions to the verified person and project, independently of the feature bit. Without the feature the new operations return `unknown_op`. With the feature, role.added, role.updated and results containing a role project its live no-tab refusal. Omitting the projection leaves all existing waits and request results intact.

`restore_limit_unknown` requires `window_close`. It adds the value `limit_unknown` to `RestoreEntry.state` and the field `restore_pending` to `core.status` (4.10). A connection without it gets `waiting_limit` with `resets_at: null` for such an agent. Event: adehq was updated, and a phone still has the page of the version before open, which has no words for the new value.

`restore_next_check_at` requires `agents` and is available to the local owner and paired phones. It adds an optional `next_check_at` timestamp to the terminal and its restore summary entry in `core.status` (4.10). A client receives it only after negotiation.

### 2.8 Operation ids: admission, idempotency, expiry

Operations whose idempotency column in 4.1 says `op_id` require `op_id`, a UUIDv7 chosen by the client. UUIDv7 carries "the number of milliseconds since midnight 1 Jan 1970 UTC" in its first 48 bits ([RFC 9562](https://www.rfc-editor.org/rfc/rfc9562), section 5.7), which is what lets the core tell an expired id from an unseen one.

- Admission is the commit of the operation row (`running`, the operation name, the hash of its canonical arguments, its target, the target's scope as resolved then, and its plan) in the store. The scope is the project, the task and, for terminal operations, the terminal and generation, which is what an S12 grant names (3.2); a retry is authorized against it (2.6 step 6). It happens after every precondition check the operation lists, inside the repository queue for Git operations (4.4.7) and inside the terminal's own serial order for terminal operations, and before any side effect.
- A request rejected before admission stores nothing. The client may send the same request again, with the same `op_id`; `error.admitted` is false.
- Once an `op_id` is admitted, every request with it returns that operation's stored outcome until it expires: the stored `result` exactly as first sent, or the stored `error`, with the current `ev`. While it runs the answer is `op_in_progress`. It never runs twice (lead decision 12). Such failures carry `admitted: true`. The lookup comes before the target is resolved (2.6 step 6), so the outcome is returned even when the operation itself removed its target.
- The same `op_id` with a different `op` or a different argument hash gives `op_id_conflict`. Two requests with one new `op_id` racing on two connections both reach admission; the store's primary key admits one, and the other gets the first one's answer by the rules above.
- Canonical arguments: `args` with every `env[].value` replaced by `""`, serialised by the JSON Canonicalization Scheme ([RFC 8785](https://www.rfc-editor.org/rfc/rfc8785)), hashed with SHA-256. Environment values are left out so the store keeps no hash of a secret; a retry that differs only in an environment value counts as the same request.
- Expiry: the receipt of a finished operation expires 30 days after it finished; from then on its `op_id` gets `op_id_expired`, whether or not the row is still stored. The row is deleted then too, unless its Git step still carries survivor evidence (4.4.8): such a row keeps its trees, plan and flag until the flag clears by 4.5.10 (6.6). Running rows are never deleted. The core admits a new `op_id` only if its timestamp lies between 28 days ago and 1 day ahead of the core's clock: older gives `op_id_expired`, further ahead `invalid_argument`. So an `op_id` that is not stored and whose timestamp is inside that window was never admitted (a row is kept at least 29 days past its id's timestamp), and `operation.get` answers `not_found`, meaning "send it". Outside the window `operation.get` answers `op_id_expired`, meaning "it may have run; do not send it again".
- Ambiguous outcome: when a connection breaks before the `res`, the client reconnects and either calls `operation.get {op_id}` or resends the same request. Both are safe.
- The final state of every operation is committed in the same transaction as its last durable effect, so a stored `succeeded` always matches the entities.
- `terminal.input` and `terminal.signal` are at most once and carry no `op_id`: after an ambiguous failure a client must not resend them.

### 2.9 Errors

Every failed `res` carries `error: {code, message, retryable, admitted, details}`.

- `code` is stable. A protocol-1 core sends only the codes below and the codes of negotiated features; a client treats a code it does not know as a failure described by the two flags.
- `message` is English text for logs and is never parsed.
- `admitted` is true when the failure is the stored outcome of an admitted operation (2.8), false when nothing was stored.
- `retryable` with `admitted: false`: sending the same request again, unchanged, may succeed later. With `admitted: true`: the same `op_id` returns this failure again, and a new operation with a new `op_id` may succeed later.
- `details` is required, `{}` when the code defines no fields. Every field a code may carry, required or optional, is declared once in `DetailsByCode` (`common.schema.json`), which both `ErrorV1` and `bye` use, so the strict copy (2.10) closes them.

**A store that another program holds.** A backup, a virus scanner or another tool can hold the store for a moment, and the write of a request is then refused. The core tries the request again by itself where nothing of it has taken place: a request with an `op_id` that is not admitted, and a request without one whose whole effect is one transaction. These are the switches `account.set_default`, `control.overage.set`, `project.set_agent_mode`, `role.apply_permission_default`, `role.keep`, `role.recovery.set`, `role.set_control`, `role.set_profile`, `role.set_sandbox`, `task.policy.set` and `worktree.pin`. The client gets one answer: the result, or after about two seconds `store_unavailable` with `state` `locked`, `retryable: true` and `admitted: false`. Nothing has changed then, and the same request, with the same `op_id`, can be sent again. A request that the store refuses after its admission is not tried again.

Meanwhile the connection goes on. Reads, `terminal.input` and requests about another object do not wait. A later request that changes the same role, task, terminal, worktree, account or project stays behind the refused one, and the switches of one object always take effect in the order they were sent. `agent.answer` and `control.approval.decide` go ahead too, but not past an earlier request that changes the same agent. Behind an `agent.stop` or `terminal.close` of that agent, or `project.agents.stop_all` of its project on the same connection, they wait for that request to end. They wait at most 15 s, then receive `timeout` with `what` `stop`, `retryable: true` and `admitted: false`. The agent has heard nothing. The project-wide wait applies only to Stop all. Event: a person asks for a restart that waits until the agent rests, up to ten minutes, stops the agent meanwhile and answers it; the stop has its turn only after the restart.

Unless the table says otherwise, `admitted` is false.

| Code | Retryable | Meaning; required `details` |
| --- | --- | --- |
| `bad_frame` | no | Frame or base envelope unusable; the connection closes. `reason`: `syntax`, `utf8`, `type`, `client_binary`, `duplicate_id`, `before_welcome`. |
| `frame_too_large` | no | `limit`. |
| `unsupported_version` | no | `supported`. |
| `unknown_op` | no | `op` is not an operation of the negotiated version and features. `op`. |
| `invalid_argument` | no | Request fails its schema or a check the schema cannot express. `pointer` (JSON Pointer into the request), optional `reason`. The `engine` action adds `what`, `engine`, `backend` and, for a placement, `refusal` (local-engines.md 11.2, 11.3). |
| `too_many_requests` | yes | `limit`. |
| `not_ready` | yes | Core `starting`. `retry_after_ms`. |
| `shutting_down` | yes | Core `stopping`; reconnect. |
| `store_unavailable` | no | Core `degraded`. `state` (`store_too_new`, `migration_failed`, `foreign`, `locked`, `unavailable`). A `ready` core answers it too, with `state` `locked` and retryable, when another program held the store through all its tries (above). Also in the `bye` of a `ready` core whose read of the caller's role or session failed (control.md 3): `state` is then `locked` or `unavailable`. |
| `slow_consumer` | yes | Only in `bye`: the connection's outbound queue passed `max_outbound_bytes`. |
| `response_too_large` | no | A read's response would exceed `max_frame_bytes`; narrow it (7.3). `limit`. |
| `unauthenticated` | no | `hello.auth` not accepted. |
| `permission_denied` | no | Grants do not cover `op` on this target. `op`. |
| `capability_revoked` | no | In `bye`: the owner disconnected this browser's device (4.7); the connection closes with 1008. A request of the device that reaches admission or takes effect after the revoke ends with it in `res` and leaves no receipt; the connection has closed by then, so no client receives that response. |
| `approval_required`, `approval_invalid`, `session_expired` | no | Sent only with the feature `control` (section 18, control.md 6.3); `session_expired` is also reserved for S7 (section 3). |
| `pairing_code_invalid` | no | `device.pair` with a code that does not pair (4.7). `reason`: `wrong`, `expired`, `none` (no code in force: none was shown, it was used, or its attempts ran out); with `wrong` also `attempts_left`. |
| `op_id_conflict` | no | `op`. |
| `op_in_progress` | yes | The `op_id` is running; ask again or call `operation.get`. With `reason: "start_under_way"` a start or relaunch of the same agent that a person pressed before is still under way, and this one starts nothing. |
| `op_id_expired` | no | 2.8. |
| `interrupted` | yes | Admitted. The core stopped or crashed during the operation, and recovery settled it as failed. `phase`; for a Git operation also the settlement details of 4.4.8. |
| `not_found` | no | `kind`, `id`. |
| `already_exists` | no | `kind`, `id` of the existing entity. |
| `conflict` | no | The entity's state does not allow the operation. `state`, or for a handover `reason` (and `pack_sha256`, required with `pack_changed`), 16.3, or for `account.move` with `expect_billing_route_verified` the `reason` `billing_changed` (accounts.md 5.1), or for `agent.answer` the `reason` `question_answered` (4.5.16). |
| `timeout` | yes | A bounded wait expired. `what` (`repo_queue`, `git`, `spawn`, `resize`, `input`, `answer`, `stop`, `environment`, for an account move `turn_end` and `confirm`, accounts.md 5.4, and for a handover's pack `build`, handover.md 3.2), `after_ms`. `admitted` says whether it happened after admission; an admitted Git step also carries the settlement details of 4.4.8. |
| `unavailable` | yes | A dependency is missing. `dependency` (`git`, `shell`, or `preferences` for a preferences file that cannot be read, local-engines.md 11.4). With `reason: "core_replaced"`: an update replaced the core's program file with one that cannot report to the running core, so no agent starts until the core restarts (adapters.md 3). |
| `unsupported` | no | The platform cannot do this on this OS or in this state (`PlatformError::Unsupported`), such as `TERM` on Windows or `INT` with no foreground process group (platform.md 1.6). `what`. The `engine` action adds `engine`, `backend` and optional `refusal` (local-engines.md 11.2). |
| `os_error` | no | The platform reported an OS failure. `platform_code` (`PlatformError::code()`), `op`. |
| `internal` | no | Bug. `incident`. From `core.prepare_window_close` also `agents_running: true` (4.10). |
| `cursor_expired` | no | 7.3. |
| `path_not_found` | no | `path`. |
| `path_outside_root` | no | Outside the projects root or inside a reserved directory. `root`. For `<root>/.sessions`, `reason: "sessions_reserved"` (4.3). |
| `path_unsupported` | no | S1 refuses the path (lead decision 10, `PlatformError::UnsupportedPath`). `reason`: `non_utf8`, `unc`, `device`, `dot_component`. |
| `path_too_long` | no | `len`, `max`. |
| `not_a_repository` | no | `reason`: `no_git`, `bare`. |
| `not_main_worktree` | no | A linked worktree or a subdirectory was given. `toplevel`. |
| `project_key_taken` | no | `project_id`. |
| `project_has_live_terminals` | no | `terminal_ids`. |
| `repository_identity_mismatch` | no | The repository no longer matches the registry (4.3). `expected`, `actual`. |
| `worktree_identity_mismatch` | no | The checkout at the path is not the one recorded (4.4). `expected`, `actual`. |
| `base_not_found` | no | `ref`. |
| `base_moved` | no | `actual`. |
| `branch_exists`, `branch_not_found` | no | `branch`. |
| `branch_checked_out` | no | `branch`, `worktree_path`. |
| `invalid_branch_name` | no | Refused by `git check-ref-format --branch`. `branch`. |
| `worktree_path_taken` | no | `path`. |
| `worktree_is_main` | no | The main worktree cannot be removed. |
| `worktree_locked` | no | Locked by someone other than ADE's own creation. `reason`. Also a folder the person pinned, with `reason: "pinned"`, for a role, session or `ade` caller whose connection lacks `worktree_cleanup` (4.4.9). |
| `worktree_dirty` | no | `modified`, `untracked` (counts). |
| `worktree_has_ignored` | no | Always admitted. The last check before Git's removal found ignored files that removal would delete and that the request's `ignored_digest` does not match (4.4.5, "Last check"); the worktree is as it was. `count` (files), `digest` (SHA-256 of their list), `groups` (up to 100 `{path, files}`: each top-level entry below the worktree with its file count), `truncated`. |
| `worktree_kept` | no | Feature `worktree_cleanup`. A removal by the list found a reason to keep the folder, or a role or `ade` caller named a pinned one (4.4.9). `reason`, with the fields 4.4.9 names for it. Admitted when the last check found it. |
| `worktree_has_holders` | no | `holders`. |
| `worktree_has_survivors` | no | Possible survivors (4.5.10): in S1 such a worktree cannot be removed through ADE until they are proven ended (lead decision 21). `terminal_ids` (generations of terminals whose cwd was inside), `op_ids` (Git steps run in it, 4.4.8). |
| `branch_not_merged_or_pushed` | no | `branch`, `head`, `checked` (the refs compared, with their commits). |
| `branch_not_merged` | no | `delete_branch` asked for a branch whose head is not in the project's main branch, here or as last fetched; publication on another branch never deletes a branch (4.4.5). `branch`, `head`, `default_branch` (null when the project has none). |
| `external_needs_confirm` | no | Removing an external worktree needs `confirm_external: true`. |
| `git_failed` | no | Git exited non-zero where no other code applies. `exit_code`, `stderr_tail` (4.4.3); an admitted Git step also carries the settlement details of 4.4.8. |
| `terminal_not_running` | no | `state`; for input, also `written`. |
| `terminal_running` | no | `terminal.respawn` on a running terminal. |
| `generation_mismatch` | no | `current`. |
| `stream_not_found` | no | `stream`. |
| `stream_view_only` | no | Input, resize or signal through a `view` attachment. `stream`. |
| `cwd_invalid` | no | `path`. |
| `shell_not_found` | no | `program`. |
| `spawn_failed` | no | The platform refused the PTY or the child. `platform_code`. Admitted for `terminal.create` and `terminal.respawn`. |
| `input_busy` | yes | The terminal's input queue is full; nothing of this request was written. `queued_bytes`, `limit`. |
| `pty_io` | no | A PTY write or resize failed. `platform_code`; for input also `written`, the bytes that reached the PTY, and on Windows `unsettled`, the bytes of a cancelled write whose outcome is unknown (4.5.5). |

Platform errors map by `PlatformError::code()` (platform.md 1.2). platform.md 1.2.1 says what each code means and leaves the wire mapping to this table, which is the only one.

| Platform code | Wire code |
| --- | --- |
| `unsupported` | `unsupported` with `what` |
| `not_found` | the operation's own code (`path_not_found`, `shell_not_found`, `cwd_invalid`), otherwise `not_found` |
| `invalid_input` | `invalid_argument` |
| `unsupported_path` | `path_unsupported` with `reason` from `PathRefusal::wire_reason()` (platform.md 1.2), which spells the values out so that no mechanical enum conversion decides them: `NotUtf8` gives `non_utf8`, `Unc` `unc`, `Device` `device`, `DotComponent` `dot_component`. `NotAbsolute` has none and is `invalid_argument` with `reason: "not_absolute"` |
| `path_too_long` | `path_too_long` |
| `containment` | `spawn_failed` |
| `closed` | `terminal_not_running` |
| `conflict` | `conflict` |
| `timeout` | `timeout` |
| `io`, `os`, `permission_denied` | `spawn_failed` from a spawn, `pty_io` from a PTY write or resize, otherwise `os_error` |
| `input_unsettled` | `pty_io` with `written` and `unsettled` (4.5.5) |
| `not_durable`, `backup` | never reach a request: the store is `migration_failed` (6.4) |
| `already_running`, `runtime_dir_unavailable` | never reach a request: the core does not start (1.2) |
| `peer_rejected` | never reaches a request: the connection closes before any frame (3.1) |
| `secret_store`, `user_denied` | not used in S1 |

A platform code added later maps to `os_error` until this table names it.

### 2.10 Conformance examples

`contracts/core-ipc/<family>.valid.json` and `<family>.invalid.json` each hold `{"$comment", "cases": [...]}`; a case is `{"name", "ref", "message"}` plus `"why"` in invalid cases. `ref` is a schema location relative to `contracts/core-ipc/`, such as `projects.schema.json#/$defs/register_request`. All schema `$id`s live under `https://ade.invalid/core-ipc/v1/` (the `.invalid` top-level domain never resolves), so a test loads every schema file into one registry and resolves `ref` against it. The S1 core card turns these into tests: each valid case validates against its `ref` and against the base envelope; each invalid case fails its `ref`; the core's own encoder output for each operation and event validates against its `ref` and against the strict copy below. Failed responses use `envelope.schema.json#/$defs/error_response_v1`, which pins the closed v1 error vocabulary; clients use the open `error_response`.

The strict copy closes each object where its declaration is complete, not at every node that lists properties (lead decision 9). It is made mechanically from the schema files:

- Add `"unevaluatedProperties": false` to every schema object in value position: a message definition the core sends (every response, `welcome`, `bye`, every subscription event and notice and every stream event), the value of a `properties` entry, or the value of `items`, when that object reaches at least one `properties` keyword through itself or its in-place applicators (`$ref`, `allOf`, `anyOf`, `oneOf`, `then`, `else`).
- Change nothing inside an `if` or a `not`, which test a value and declare nothing, and change nothing else.

In JSON Schema 2020-12 the properties `unevaluatedProperties` treats as known "can also result from any and all adjacent in-place applicator" keywords ([JSON Schema 2020-12 core](https://json-schema.org/draft/2020-12/json-schema-core), section 11.3). So a response closed at its top level still accepts `t`, `id`, `ok` and `ev` from the envelope it references, and an `allOf` operand that only narrows a few fields is never closed on its own. Objects that declare no properties stay open in the copy: `Error.details` outside `ErrorV1` (in `Operation.error` and `Worktree.failure`), and `Operation.result` with everything in it. Request and notification schemas are strict already (2.6) and are left as they are. Clients keep decoding with the open schemas.

The schema generator ran this transformation on the committed cases: every valid case the core sends passes its strict copy, except the cases whose name says they carry an extension field; and adding an unknown field to any object of those cases makes the strict copy fail, except inside the open objects just named.

Behaviour cases. Some guarantees concern sequences, which a schema cannot check. The card named runs each as a test:

| Case | Card | Expected |
| --- | --- | --- |
| R1: `worktree.remove` succeeds, the connection drops before the `res`, the client sends the same request with the same `op_id` | core service | the stored success with the current `ev`, not `not_found` (2.6 step 6) |
| R2: a subscription overflows while a response for the same connection is queued behind its events | core service | `events.lagged` arrives before that response, and the client keeps the lagged subscription's cursor at the notice (7.2, 7.3) |
| R3: a view stops acknowledging during a snapshot and the ring laps it twice | PTY manager | no second snapshot until the first is acknowledged by its `snap` (5.3) |
| R4: the core is killed after committing `adding` and before Git starts, run twice: under the systemd user unit (cgroup containment) and with session containment | Git and worktrees | the store holds `adding`, no tree and the unit kind (4.4.4), and the outcome follows the kind (4.5.10, "Unrecorded launches"): with `cgroup` start-up deletes the row and fails the operation `interrupted`, with nothing left behind; with `session` the step is fenced: `interrupted` with `details.survivors: "possible"`, the row `failed` with a `possible_git_survivors` holder (4.4.8). The same holds when the core dies after Git started but before its tree was stored |
| R5: `git worktree add` exits non-zero after the checkout is complete | Git and worktrees | the table decides: the operation succeeds (4.4.4) |
| R6: a terminal in session containment whose shell started a child is closed | PTY manager | survivors `possible`; `worktree.remove` is refused with `worktree_has_survivors` naming that terminal until a proven reboot (4.5.10, lead decision 21) |
| R7: an empty state directory, and the core killed during the first initialization | SQLite store | the next start finds the empty file, initializes again and reaches `ready` (6.2) |
| R8: a migration whose backup cannot be published | SQLite store | no migration step runs; the store is `migration_failed` (6.4) |
| R9: removal with `delete_branch` when only the remote-tracking ref of another branch than the project's main one contains the head | Git and worktrees | `branch_not_merged` before admission; nothing is removed (4.4.5) |
| R10: the owner confirms a removal; then an ignored `.env` is written in the worktree, once before the request and once after its admission but before the last check | Git and worktrees | both times the operation fails with a stored `worktree_has_ignored` (admitted) whose `groups` name `.env` under a new `digest`; the worktree is back in its prior state and nothing is removed (4.4.5, "Last check") |
| R11: after a crash in session containment a process holds a recorded session number by reuse, and the owner asks to remove the worktree | Git and worktrees | `worktree_has_survivors` naming the terminal; no process is signalled, the `related` one included; nothing is removed (4.4.5 step 4, lead decision 21) |
| R12: the first `worktree.create` on a projects root that has no `.worktrees` directory | Git and worktrees | `ready`; Git created `.worktrees/<key>/` (4.4.4 check 4) |

R4, R6 and R11 need session containment, which on Linux is the platform's fallback without a user manager (platform.md 1.5).

The `read_waiting_mail` feature requires `unread_wait`, `agents` and `accounts`, for the owner and an authorized paired phone. With it, a terminal can project `read_waiting_mail: true` alongside its owner-facing unread wait, deaf mark, current generation, verified vendor session and bound account. These are the values for a press. A stopped role can project `mail_work_after`, the timestamp from which its work row may show. If an automatic mail resume stopped the role without starting a replacement, the same feature supplies `mail_resume_refusal` alongside `mail_work_after`. Its values are `room`, `payer` and `start` (waiting.md 2). The row stays hidden while the replacement is in progress. Apply these projections to terminal replies, snapshots and events. Clients connected without the feature have Open Letters and their ordinary Start flow.

## 3. Authentication hooks

### 3.1 S1: the owner's endpoint and the peer check

- Every connection the core accepts comes from a process of the same OS user, checked by the platform before the core reads a frame (`IpcListener::accept`, platform.md 2.5 items 2 and 3); the bridge's `LocalIpc::connect` checks the server the same way. The core also compares `PeerIdentity.user` with `ProcessSupervisor::current_user()` and drops a connection that differs. `PeerIdentity.pid` is for audit and display only and never authorizes anything.
- `hello.auth` is absent or `{"scheme": "peer"}`. `welcome.principal` is `{"kind": "owner", "via": "peer"}` and `welcome.grants` is `[{"ops": ["*"], "scope": {"kind": "all"}}]`. Any other scheme gives `unauthenticated`, except `loopback-token` in test builds (2.1). The LAN listener's schemes are 3.3.
- Limit: every process of the same user is the owner on the endpoint, including anything typed into an ADE terminal. ADE launches no agents in S1.
- Cutoff: the peer-to-owner mapping is S1's only. Before any ADE-launched role process can reach the endpoint (S2 starts launching roles), the core must refuse it: the runtime directory stays outside role sandboxes until S12 replaces `peer` with its schemes, and a core build that launches roles on an OS without a role sandbox (Windows and macOS before S9) maps `peer` to no grants and requires `owner-credential`. Superseded for S2 by decision 45 (no sandboxes): section 13.6.
- What S12 needs beyond the S1 check: proof that the peer belongs to an active role generation (on Linux, `SO_PEERPIDFD` and generation cgroup membership, refusing ambiguous identity) and a capability passed on an explicitly inherited descriptor. platform.md keeps `PeerIdentity` non-exhaustive so S12 can add a stable peer handle (2.2) and lets S12 add an inherited capability descriptor as a new `LaunchSpec` field (1.3); S1 relies on neither. Superseded by control.md 3: the capability is a file in the generation's private folder, and the cgroup check only takes rights away.

### 3.2 Reserved for S12: role capabilities and operation sets

These fields exist in the schemas now. S1 accepts only the values of 3.1 and refuses the rest, so S12 enables them without changing the envelope. `docs/contracts/control.md` (ADE-138) is the S12 contract: section 18 lists where it fills in this section and where it replaces it.

| Field | Where | S12 meaning |
| --- | --- | --- |
| `hello.auth.scheme` = `role-capability`, `owner-credential`, `cli-approval` | hello | The connection authenticates with a role's capability (handed over on an inherited descriptor, never in the environment), the desktop's owner credential, or an owner-approved CLI session (S12). `hello.auth.proof` is a base64 field reserved for whatever material S12 chooses. |
| `welcome.principal` kinds `role`, `duty`, `cli`, `phone`, and future `participant`, with `role_id`, `project_id`, `generation`, `device_id` | welcome | Who the core believes is calling. `via` is always present. A `participant` has per-project grants. |
| `welcome.grants` | welcome | A list of `{ops, scope}`: `ops` holds operation names or `*`, `scope` is `all`, `project` with `project_id`, `task` with `project_id` and `task`, or `generation` with `terminal_id` and `generation`. |
| `req.approval` `{approval_id}` | req | A single-use owner approval for exactly this operation and target. |
| Codes `capability_revoked`, `approval_required`, `approval_invalid`, `session_expired`; `stream.ended` reason `revoked` | res, bye, evt | As named. |

How S12 fits. The dispatcher already authorizes a new request twice, before and after resolving the target (2.6 steps 5 and 7), and a retry against its stored scope (step 6), so S12 replaces only how grants are computed. Approval is separate from idempotency: it depends on the operation's class in 4.1, not on whether it carries an `op_id`. A `cli` principal needs `req.approval` for every operation whose class is `write`, `input` or `control`, including `terminal.resize`, `terminal.signal`, `terminal.rename` and `core.reload_environment`, which carry no `op_id`. Requests, responses and events keep their shapes, and operations S12 adds (mail, roles, receipts) are new names under the same envelope.

The same grants filter everything a principal receives, checked when it is delivered, not only when it was requested: subscription snapshots, journal replay and live events; stream frames of existing attachments; `operation.get` and the stored outcome an idempotent retry returns (both give `permission_denied` when the caller's current grants do not cover the scope stored with the operation at admission, 2.8). On revocation the core queues nothing more for the connection, discards what is still queued, sends `bye` with `capability_revoked` and closes. In-flight requests get no response; operations already admitted finish, and their outcomes stay readable only by principals whose grants cover them. When a `generation` scope's generation ends, attachments held under it end with `stream.ended` reason `revoked`.

Default grants. The S12 card owns the final sets; this table shows only that each row is expressible with the reserved fields. A caller with no S1 operation gets none.

| Caller | S1 operations | Scope |
| --- | --- | --- |
| Worker | `worktree.list`, `terminal.list` (reads of its assigned task) | `task` |
| Reviewer | `worktree.list`, `terminal.list` (reads of the assigned task) | `task` |
| Lead | `worktree.list`, `worktree.create`, `worktree.remove`, `terminal.list` (worktrees for its own project's tasks, with the core's base, holder and target checks) | `project` |
| PM | none (task and mail operations are S12's) | |
| Duty runner | none (native compaction and reread, recovery and resume are S12's) | |
| Owner, desktop credential | `*`; raw input only through the desktop's own `control` attachments to the live generation | `all` |
| Owner, CLI | reads after an approved session; each `write`, `input` or `control` operation with its own `req.approval` | `all` |
| Missing, revoked or mismatched capability | nothing: refused before dispatch, lists, reads and subscriptions included | |

### 3.3 S7 first cut: browsers on the home network

The LAN listener (4.7) accepts two schemes, and the local endpoint accepts neither.

| `hello.auth` | `welcome.principal` | `welcome.grants` |
| --- | --- | --- |
| `{"scheme": "phone-pairing"}`, no `proof` | `{"kind": "pairing", "via": "phone-pairing"}` | `[{"ops": ["device.pair"], "scope": {"kind": "all"}}]` |
| `{"scheme": "phone-session", "proof": "<device token>"}` | `{"kind": "phone", "via": "phone-session", "device_id": ...}` | One grant, scope `all`, naming every operation of 4.1 except the LAN family's `lan.*`, `device.list`, `device.revoke` and `device.pair`, and `core.reload_environment`, which runs the owner's login shell and no screen of the browser asks for |

Anything else, a token the core does not know, and a token of a revoked device give `unauthenticated`. The dispatcher checks every request against the connection's grants (2.6 step 5) and answers `permission_denied` with `op` when they do not name it. `welcome.session` stays absent: a device token lasts until the owner disconnects the device.

Why the token rides in `hello` and not in a cookie. The owner accepted plain HTTP on the home network (decision 45), and browsers do not keep a `Secure` cookie from a plain HTTP page, so the cookie this section used to plan has nothing to stand on until TLS. On one unencrypted connection a cookie and a frame are equally visible on the network; the frame keeps the token out of every HTTP request for the interface's files.

Deferred to a later S7 cut, with TLS: a session cookie (`Secure`, `HttpOnly`, `SameSite`) in place of the token in `hello`, sessions that expire (`welcome.session` `{id, expires_at, permissions}`, `session_expired`), and per-device permissions: `terminal.input`, `terminal.resize`, and `cli.approve` for S12's approvals. In the first cut a paired device may type into terminals like the owner at the machine.

### 3.4 S7 remote: phones through our relay

The remote endpoint (4.8) accepts two schemes, neither with a `proof`; the local endpoint and the LAN listener accept neither. The QUIC handshake proves the phone's endpoint id with the phone's key, so the id is the credential and no token travels (ADE-43 addendum 1).

| `hello.auth` | `welcome.principal` | `welcome.grants` |
| --- | --- | --- |
| `{"scheme": "remote-pairing"}` | `{"kind": "pairing", "via": "remote-pairing"}` | `[{"ops": ["remote.pair"], "scope": {"kind": "all"}}]` |
| `{"scheme": "remote-session"}` from a paired endpoint id | `{"kind": "phone", "via": "remote-session", "device_id": ...}` | The grant of `phone-session` (3.3) |

`remote-session` from an endpoint id that is not paired or was revoked, any `proof`, and any other scheme give `unauthenticated`. A pairing connection may call only `remote.pair` and gets `permission_denied` for anything else, so an endpoint id the core has not paired gets only the pairing exchange. A paired phone cannot call the LAN or remote families: it cannot pair more devices or stop its own revocation. The phone keeps its secret key in its browser's storage for the page's origin; a phone that lost it pairs again.

## 4. S1 operations

### 4.1 Conventions and the operation table

- Entity ids are UUIDv7 strings issued by the core.
- Paths in requests (lead decision 10). A request path is a UTF-8 string. A relative path is `invalid_argument`. `Paths::canonicalize` refuses, and the core answers `path_unsupported` with the reason: a path that is not valid UTF-8 (`non_utf8`), a UNC path, `\\server\share` or `\\?\UNC\`, or a drive mapped to a share (`unc`), a device path `\\.\` (`device`), and `.` or `..` in the part that does not exist yet (`dot_component`). A local extended path `\\?\C:\...` is accepted, and its prefix is not part of the canonical form (platform.md 4.3). A path the platform cannot handle at its length gets `path_too_long`.
- Paths the core sends have two types (`common.schema.json`). `DisplayPath` is any string of 1 to 32,767 characters without NUL: the spelling the user gave, an extended `\\?\C:\...` path included, the path as Git reports it, or, for an entry listed only for information, a refused path (a UNC path; a non-UTF-8 path with each undecodable byte shown as U+FFFD). `AbsPath` is a path the core can act on: canonical, starting with `/` or with a drive such as `C:\`. Every project, worktree and terminal carries its display path; a worktree also carries its canonical path, which is null exactly when `path_issue` is set.
- Stored per project and worktree: the display path, the canonical path (`Paths::canonicalize`: links resolved in the existing part, UTF-8, compared as bytes) and the file id (`Paths::file_id`).
- Identity. Two paths name the same object when their canonical paths are equal and their file ids are equal. A changed file id at an unchanged canonical path is never accepted inside an operation that deletes or rewrites something (`worktree.remove` and its branch step): there it gives `repository_identity_mismatch` or `worktree_identity_mismatch`, before admission. An equal file id is not proof either: Linux can give a freed inode to the next folder. So a linked worktree is the recorded one only when Git keeps it under the administrative name of its row (the last part of `git rev-parse --git-dir`) and that record existed when the row last saw the checkout: the modification time of `commondir` in the administrative directory, which `git worktree add` writes once, is not after `seen_at`. A name that differs, or a time that cannot be read, makes it another worktree. Only reconciliation stores a changed file id: it re-verifies it (4.3, 4.4.6), by this proof, then stores the new file id and publishes the entity, so the UI shows the re-verified state before the owner can act on it. Reconciliation leaves a failed row as it is, so for a worktree's folder there is one exception to the rule above. A restart can give the disk another number, the part of a file id before the first `:`, while the folder keeps its own, the part after it. Two disks can hold the same object number at one path, so with another disk number a folder with the recorded object number is the recorded one only when it proves that itself: its `.git` file leads to the administrative directory of its row in this project's common directory, compared by the whole path, and that directory passes the proof above. Once Git has deleted the `.git` file in a removal that was cut off, the folder's creation time stands in for it: it equals the one that the removal's plan noted before Git started (4.4.9, `made_at`). A creation time that the file system does not give, or that an earlier version did not note, proves nothing. Below, "the recorded folder" means one with the recorded file id or one that this exception accepts. On Linux `st_dev` may change after a reboot or a remount (platform.md 4.3), which a Fedora btrfs subvolume can do; this rule covers both without reading the boot. Containment is `Paths::is_within(root, path)` on canonical forms. A target that disappears keeps its last canonical path and file id and shows as `missing`.
- New folder names, project keys and task slugs alike, follow one rule: lowercase ASCII letters, digits and `-`, 1 to 64 characters, no leading or trailing `-`, and not a Windows device name (`con`, `prn`, `aux`, `nul`, `com1` to `com9`, `lpt1` to `lpt9`). `Paths::check_slug` checks exactly this rule (platform.md 4.4). Existing repository folders keep their names.
- Process identity on the wire is the platform's `ProcessIdentity`, `{pid, started, boot}`. `started` is a decimal string, because a Windows creation time does not fit in 2^53.
- Exit status on the wire is the platform's `ExitStatus` in its serde form, forwarded unchanged (lead decision 6, platform.md 1.3): `{"kind": "unix_code", "code": <0 to 255>}`, `{"kind": "unix_signal", "signal": <n>, "name": <"SIGTERM" or null>, "core_dumped": <bool>}`, `{"kind": "windows_code", "code": <0 to 4294967295>}` or `{"kind": "unknown"}`. Signal numbers differ between Linux and macOS, so clients show `name` when present.

Columns: Class is `read` (changes nothing), `write` (changes stored state), `input` (bytes or a signal to a child) or `control` (changes live state that is not stored). Target is what the dispatcher resolves and authorizes in 2.6 step 7. Idempotency is `op_id` (2.8), `at most once`, `by value` (sending it twice leaves the same state), `connection` (affects only this connection) or `none needed` (reads).

| Operation | Family | Class | Target | Idempotency | Request / response `$defs` |
| --- | --- | --- | --- | --- | --- |
| `core.status` | session | read | none | none needed | `status_request` / `status_response` |
| `core.set_close_behavior` | session | write | none (owner only) | by value | `set_close_behavior_request` / `set_close_behavior_response` |
| `core.prepare_window_close` | session | control | none (local owner only) | `op_id` | `prepare_window_close_request` / `prepare_window_close_response` |
| `core.cancel_window_close` | session | control | none (local owner only) | by state | `cancel_window_close_request` / `cancel_window_close_response` |
| `core.dismiss_restore_summary` | session | write | none (owner only) | by value | `dismiss_restore_summary_request` / `dismiss_restore_summary_response` |
| `core.set_projects_root` | session | write | none (owner only) | by value | `set_projects_root_request` / `set_projects_root_response` |
| `core.set_folder_trust` | session | write | none (owner only) | by value | `set_folder_trust_request` / `set_folder_trust_response` |
| `core.autostart` | session | read | none (owner and paired devices) | n/a | `autostart_request` / `autostart_response` |
| `core.set_autostart` | session | write | none (owner and paired devices) | by value | `set_autostart_request` / `set_autostart_response` |
| `core.reload_environment` | session | control | none | by value | `reload_env_request` / `reload_env_response` |
| `events.subscribe` | session | read | topics, project | connection | `subscribe_request` / `subscribe_response` |
| `events.unsubscribe` | session | read | subscription | connection | `unsubscribe_request` / `unsubscribe_response` |
| `operation.get` | session | read | operation | none needed | `operation_get_request` / `operation_get_response` |
| `project.list` | projects | read | none | none needed | `list_request` / `list_response` |
| `project.memory_preview` | projects | read | project or role | local peer owner | `memory_preview_request` / `memory_preview_response` |
| `project.memory_confirm` | projects | write | project or role | local peer owner | `memory_confirm_request` / `memory_confirm_response` |
| `project.branches` | projects | read | project | none needed | `branches_request` / `branches_response` |
| `project.branch.prepare` | projects | write | project | by value | `branch_prepare_request` / `branch_prepare_response` |
| `project.ci` | projects | read | project | none needed | `ci_request` / `ci_response` |
| `project.register` | projects | write | none | `op_id` | `register_request` / `register_response` |
| `project.remove` | projects | write | project | `op_id` | `remove_request` / `remove_response` |
| `worktree.list` | worktrees | read | project | none needed | `list_request` / `list_response` |
| `worktree.create` | worktrees | write | project | `op_id` | `create_request` / `create_response` |
| `worktree.remove` | worktrees | write | worktree | `op_id` | `remove_request` / `remove_response` |
| `worktree.pin` | worktrees | write | worktree (owner and paired devices) | by value | `pin_request` / `pin_response` |
| `worktree.cleanup.plan` | worktrees | read | project | none needed | `cleanup_plan_request` / `cleanup_plan_response` |
| `worktree.cleanup.log` | worktrees | read | project | none needed | `cleanup_log_request` / `cleanup_log_response` |
| `worktree.changes` | worktrees | read | worktree | none needed | `changes_request` / `changes_response` |
| `worktree.commits` | worktrees | read | worktree | none needed | `commits_request` / `commits_response` |
| `terminal.list` | terminals | read | project or none | none needed | `list_request` / `list_response` |
| `terminal.create` | terminals | write | project, worktree or none | `op_id` | `create_request` / `create_response` |
| `terminal.attach` | terminals | read | terminal | connection | `attach_request` / `attach_response` |
| `terminal.detach` | terminals | read | stream | connection | `detach_request` / `detach_response` |
| `terminal.input` | terminals | input | stream | at most once | `input_request` / `input_response` |
| `terminal.resize` | terminals | control | stream | by value | `resize_request` / `resize_response` |
| `terminal.signal` | terminals | input | stream | at most once | `signal_request` / `signal_response` |
| `terminal.rename` | terminals | write | terminal | by value | `rename_request` / `rename_response` |
| `terminal.file` | terminals | read | terminal (local owner only) | none needed | `file_request` / `file_response` |
| `terminal.close` | terminals | write | terminal | `op_id` | `close_request` / `close_response` |
| `terminal.respawn` | terminals | write | terminal | `op_id` | `respawn_request` / `respawn_response` |
| `stream.ack` (`ntf`) | terminals | read | stream | by value | `ack_ntf` / none |
| `lan.status` | lan | read | none | none needed | `status_request` / `status_response` |
| `lan.configure` | lan | write | none | by value | `configure_request` / `configure_response` |
| `lan.pairing_code` | lan | control | none | by value (a new code replaces the one in force) | `pairing_code_request` / `pairing_code_response` |
| `device.list` | lan | read | none | none needed | `device_list_request` / `device_list_response` |
| `device.revoke` | lan | write | device | by value | `device_revoke_request` / `device_revoke_response` |
| `device.pair` | lan | write | none | at most once (a code pairs one device) | `device_pair_request` / `device_pair_response` |

Each operation below lists its arguments, its result, its errors beyond those any operation can return, and the events it causes. Any operation can return `bad_frame`, `unknown_op`, `invalid_argument`, `not_ready`, `store_unavailable`, `shutting_down`, `permission_denied`, `too_many_requests` and `internal`; `op_id` operations can also return `op_id_conflict`, `op_in_progress`, `op_id_expired` and `interrupted`.

### 4.2 Session family (`session.schema.json`)

**`core.status`** `{}` returns `{core, store, git, environment, projects_root, limits}`. `store` is `{state, schema_version, path, last_backup, last_backup_missing}` (6.4); `git` is `{available, version}`; `environment` is `{source, warning, read_at}` from `Shells::base_environment`: `source` is `login_shell` (Linux and macOS probe), `user_profile_block` (Windows) or `inherited` (the probe failed and the platform fell back), and `warning` is null or the text the UI shows, built from the platform's `EnvWarning` list (platform.md 5.1, 5.3). Works in every core state. Events: none.

**`core.reload_environment`** `{}` returns `{environment}`. Calls `Shells::base_environment(true)` and resolves `git` again with `Shells::resolve_program`. On Linux and macOS new terminals and Git commands use the result, which the platform caches until the next reload; on Windows the platform builds a fresh user profile block for every call anyway (platform.md 5.3). Running terminals keep what they started with. Errors: `timeout` (`what: "environment"`). Events: `core.updated`.

**`core.set_projects_root`** `{path}` takes an absolute path to an existing directory and returns `{projects_root}` with its canonical path. It saves the new root in `config.toml` and applies it immediately. Registration and worktree creation use the root they read at the start of the operation. Existing projects and their checkouts stay in place. Errors: `path_not_found` (`path`, including a non-directory), `projects_root_not_writable` (`path`, when the core cannot read or write the directory), `projects_root_inside_project` (`project_path`, when the directory is itself a project checkout or lies inside one), the path errors in 4.1, and `os_error` if the core cannot save the configuration. A change publishes `core.updated`. The `core` snapshot and `core.updated` data include `projects_root` on cores that support this operation.

**`events.subscribe`** `{topics, project_id?, cursor?, snapshot?}` returns `{sub, cursor, snapshot?}`. `topics` is a non-empty subset of `core`, `projects`, `worktrees`, `terminals`, `operations`, `machine`; `project_id` filters `worktrees`, `terminals` and `project.ci.updated`; `cursor` (`{epoch, ev}`) and `snapshot` exclude each other. For a request with `cursor`, `result.cursor` equals the request's `cursor` and names where the replay starts. Section 7 gives the ordering and limits. Errors: `cursor_expired`, `not_found` (project), `response_too_large`.

**`events.unsubscribe`** `{sub}` returns `{sub}`. Errors: `not_found`.

**`operation.get`** `{op_id}` returns `{operation}`: `op_id`, `op`, `state` (`running`, `succeeded`, `failed`), `phase` (the last recorded phase, for progress), `result` or `error`, `created_at`, `updated_at`. Errors: `not_found` (never admitted; safe to send), `op_id_expired` (2.8).

### 4.3 Projects family (`projects.schema.json`)

**`core.set_folder_trust`** takes and returns `{skip_folder_trust}`. It saves the boolean in the core's `config.toml`, defaulting to `true` when the key is absent. A change publishes `core.updated`. Supporting cores include the boolean in `core.status` and the core snapshot. The next ADE role launch reads the saved value (adapters.md 2.2).

**`core.autostart`** takes `{}`. **`core.set_autostart`** takes `{enabled}`. Both return `{state}` with one of `on`, `off`, `needs_user_approval` or `unavailable`. The core reads the preference from the OS service manager. Installation defaults to off. The setter uses `IfCoreRunning::Keep`. If disabling start at login would stop the current core, it returns `conflict` with `details.platform_code: "autostart_would_stop_core"`. Stopping the core when closing the desktop window preserves the preference for the next login.

The projects root is one directory, by default `Paths::projects_root_default()` (`~/project`; `%USERPROFILE%\project` on Windows). The core reads `config.toml` at startup and takes runtime changes through `core.set_projects_root`. Newly registered projects must be Git main worktrees inside the root, at any depth, outside `<root>/.worktrees`. Registered projects elsewhere stay usable and the UI marks them as outside the current projects folder.

`Project`: `id`, `key`, `name`, `path` (display), `canonical_path`, `common_dir` (canonical), `default_branch`, `state` (`ok`, `missing`, `not_a_repository`, `identity_changed`), `origin`, `summary` (`worktrees: {total, sibling, external, missing, possible_survivors}`, `terminals: {running}`), `added_at`. `key` is the portable folder key used in worktree paths `<root>/.worktrees/<key>/<task>`. The display `name` defaults to the directory's own name for a new project.

`Project.paused` is `true` while the owner's pick policy pauses the project (pick.md), and absent otherwise. Everyone who may read a `Project` gets it, and it carries no reason or name. The core reads the policy file for each answer and event, so a file that cannot be read or parsed shows no pause; a start then answers with the fault of the file. When `pick.policy.replace` or an import (22) changes the pause of a project, the core publishes `project.updated` for it, and only for it. A file changed by hand is seen at the next answer or event. Event: a paused project looked like any other, and the person waited for agents that do not start.

`origin` is `{kind: "local"}` or `{kind: "invited", inviter_installation_id}`, with the inviter's UUIDv7. All projects created or migrated in S1 have local origin. Results recorded before schema 2 may omit the field when replayed.

Repository identity is the main worktree's canonical path and file id together with the canonical path and file id of Git's common directory, recorded at registration. Before any Git operation the core checks, inside the project's queue, that `git rev-parse --path-format=absolute --show-toplevel --git-common-dir` run in the registered path still gives the recorded canonical paths and file ids; Git's output paths go through `Paths::canonicalize` before the comparison ([git rev-parse](https://git-scm.com/docs/git-rev-parse)). Different canonical paths give `repository_identity_mismatch` and set `state: identity_changed`; a path that no longer exists sets `missing`. Equal canonical paths with a changed file id (4.1): `worktree.remove` refuses with `repository_identity_mismatch` and changes nothing, while reconciliation (start-up, `project.register`, `worktree.list`) re-verifies: Git run in the path names the recorded top level and common directory, and each linked worktree Git still lists for the project points back to the administrative directory recorded for its row. Git cannot answer in a folder that is gone or has lost its `.git` file; there that administrative directory itself counts, when it is in the project's common directory and passes the proof of 4.1. The project then stays open, and the folder shows as `missing`. A listed path can have no recorded directory: the worktree was added after the last listing, or its folder was already gone when the project was added. While that folder or its `.git` file is gone, it is skipped; a folder that is there has to point to a directory under `worktrees` of the project's common directory. This gives no right to delete anything: the listing that follows makes or renews the row. An answer that names another directory, or a failure for any other reason, does not match. Then the core stores the new file ids, with a new `seen_at` of the main worktree's row in the same write when the common directory's id changed, logs `identity_reverified` and publishes `project.updated`; otherwise the project becomes `identity_changed`. This is intended for another repository too: one cloned at the path of a live project keeps that project, with its roles and tasks. ADE never follows a repository to a new place by itself.

**`project.list`** `{}` returns `{root, projects}`. The summary is what the collapsed worktree row shows. Events: none.

**`project.agents.stop_all`** and **`project.agents.start_all`** take `{project_id}` and require `op_id`. The owner or a paired phone can call them with the `agents` feature. Stop all records the person's stop for every current role with a terminal in the project before it stops them one by one. Start all tries to resume only the roles with work queued behind that stop. Each attempt checks the generation and follows the usual account, copy and charge rules.

Both return `{held_projects, failures}`. After the attempts, `held_projects` contains `{project_id, role_ids}` for the roles still held with queued work, or is empty. Each failure is `{role_id, error}` with the error of that attempt. A failure on one role leaves the others' results intact. The optional `held_work` in `role.list` gives the project, role and first queued task key for each such role.

**`project.ci`** `{project_id}` returns `{state}` or `{state: "ready", runs}`. The core reads GitHub Actions for the fetch URL of Git remote `origin`, the project default branch first and then the branch checked out in the registered main worktree if it differs. It makes one request per branch, for the 30 newest runs, and returns the latest run of each workflow and the five newest runs of any. With no default branch the core requests only the checked-out branch, if any. Detached HEAD limits the request to the default branch. Each run carries its workflow name, run number, branch, head SHA, status, start time and nullable duration in seconds, and where they apply `manual`, `old`, `headline` and `jobs`. The core returns the last result immediately, or `loading` while awaiting the first result. A request for a missing result or a result at least 60 seconds old queues a background refresh. The core coalesces requests per project, performs one refresh at a time and spaces starts by at least three seconds. Each changed result is published as `project.ci.updated` with `{project_id, ci}` on the `projects` topic. A client subscribed to `projects` can keep the last result across visits and request a freshness check once a minute while viewing the project. `not_github` means the checkout lacks a GitHub origin. `connect_github` means the GitHub CLI or its token is unavailable. `unavailable` means the checkout or GitHub request could not be read. The core asks `gh auth token` at refresh time for a GitHub origin and passes the token only to its GitHub CLI subprocess. Errors include `not_found` for an unknown or removed project.

The headline is the one run that stands for the project's CI on the overview, the CI tab and the status page. The core chooses it, because it reads the jobs of that run alone, puts it first with `headline: {same_state}`, and lists the other runs of the branch after it, newest first. It comes from the first requested branch that has runs:

- Of each workflow only the latest run is considered. Workflows are told apart by GitHub's workflow id, so a renamed workflow stays one and two of the same name stay two. The latest run is the one created last: repeating an earlier run does not make it the latest.
- A run counts if it is for the commit of the newest automatic run of the branch, or started no more than 14 days ago. Any other run has `old: true` and is only listed. So a red run of the newest commit stays the headline however old it is, and a removed workflow drops out of it.
- A run started by hand (`workflow_dispatch`) has `manual: true`. It neither counts nor replaces its workflow's result. If the branch has only such runs, the newest of them is the headline.
- The worst state wins: `failed`, `cancelled`, `running`, `queued`, `passed`, then `skipped`, `neutral` and `unknown` alike. GitHub reports a job stopped by its time limit as cancelled. Of equal states the newer run wins, and of runs created in the same second the one GitHub lists first; run numbers of different workflows are not compared. `same_state` is the number of other runs that count and have the same state.
- Runs of a fork's branch with the same name are left out of the headline and the list. GitHub's branch filter returns them.

Limit: a workflow that runs every few minutes can fill all 30 places, and then the others are missing. The core makes no further request for them. A client that receives no `headline`, from an older core, takes the first run of the default branch.

The first run in `runs` may include `jobs`, the paginated GitHub Actions jobs for its most recent execution in API order. Each job carries `name`, the same `status` values as the run and nullable `duration_seconds`. A running job with a start time reports elapsed time at refresh. A completed job can report the difference between its start and completion times. Queued and skipped jobs have no duration. An empty array means GitHub reported zero jobs. If the jobs request fails, the core omits the field and still returns the run summaries. The overview card previews five jobs, and the CI tab lists every returned job. Task CI receipts use their own commit-specific reader.

**`project.register`** (`op_id`) `{path, key?, name?}` returns `{project, outcome}`, where `outcome` is `registered`, `restored` (a removed project came back) or `relocated` (a project whose path had gone missing was found at this path). Checks, in order, all before admission:

1. `Paths::canonicalize(path)` succeeds (`invalid_argument` for a relative path, `path_unsupported`, `path_too_long`).
2. `Paths::file_id` of the canonical path succeeds, so the directory exists (`path_not_found`).
3. `Paths::is_within(root, canonical)` holds and `Paths::is_within(<root>/.worktrees, canonical)` does not (`path_outside_root`, open choice O4). For `<root>/.sessions` and its descendants, including paths that resolve there, return `path_outside_root` with `details.root` and `details.reason: "sessions_reserved"`.
4. Git, run in the path: `rev-parse --is-bare-repository --path-format=absolute --show-toplevel --git-dir --git-common-dir`. No repository: `not_a_repository` with `reason: "no_git"`. Bare: `not_a_repository` with `reason: "bare"`. A top level whose canonical path differs from the given one, or a `--git-dir` that differs from `--git-common-dir` (a linked worktree): `not_main_worktree`.
5. Identity, by Git's common directory. A live project whose common directory has the same canonical path gives `already_exists` with its id; that catches the same repository reached through a symlink or another spelling. A removed project whose common directory is the same object by the rule of 4.1 is restored. A live project whose common directory has the same file id at another path is relocated if its state is `missing` or its recorded canonical checkout path no longer exists. Both keep their old id and origin and take the new display and canonical paths. An equal file id is not enough for either, since Linux can give a freed inode to a new directory: the common directory must also have been created no later than the project last saw its own, the later of `added_at` and `seen_at` of its main worktree's row. If it was created later, or the time cannot be read, the repository is a new project and the earlier one keeps its record, roles and tasks. Anything else is a new project: a repository moved to another file system, one whose file id changed with its move (after a remount, for example), or a new clone at a removed project's old path.
6. `key`: as given, the stored key on restore or relocation, or derived from the directory's name for a new project (ASCII letters lowercased, digits kept, every other run of characters turned into one `-`, trimmed, cut to 64). It must follow the rule of 4.1 (`invalid_argument` at `/key`; a name with nothing to derive, such as one written in Cyrillic, gives `reason: "cannot_derive"` and the client asks the owner for a key) and must be free of conflicts with other live projects (`project_key_taken`).
7. `name`: as given (1 to 255 characters), the stored name on restore or relocation, or the directory's name for a new project.
8. `default_branch`: the target of `refs/remotes/origin/HEAD`; else `main` or `master` when exactly one of them exists; else the branch the main worktree's `HEAD` names, which also works before the first commit; else null.

Admission happens inside the repository queue (4.4.7) of the canonical common directory. The project row and the operation's success are committed together, then the project's worktrees are reconciled (4.4.6). Errors: the codes above, `git_failed`, `timeout`, `unavailable`. Events: `project.added` (`project.updated` when restored or relocated), `worktree.added` for each worktree found, `operation.updated`.

**`project.remove`** (`op_id`) `{project_id}` returns `{project_id}`. It removes the project from ADE's list only: no file, branch or worktree is touched, and the worktree rows stay with the soft-deleted project so a later `project.register` restores them. Refused while any terminal of the project is `starting` or `running` (`project_has_live_terminals`); its `exited` and `lost` terminals become `closed`. Errors: `not_found`, `project_has_live_terminals`. Events: `terminal.removed` for each terminal closed, `project.removed`, `operation.updated`.

**Sandbox project.** The local owner connection can negotiate `sandbox` alongside `agents` when the build supplies the bundled `ade-replay` executable. Both sandbox operations require the negotiated `sandbox` feature. `project.create_sandbox` (`op_id`, `{}`) returns `{project}`. It creates the fixed `ade-sandbox` project in the configured projects root, seeds its repository and two sibling worktrees, and starts the PM, lead, two workers and reviewer through the role lifecycle. A live sandbox project has `sandbox: true` in project views. Creation can reopen a registered sandbox to complete missing starts or register a completed seed whose marker and file identities match both locations. Existing folders that ADE cannot verify give `already_exists` with `details.paths` naming the locations to inspect. The key and name of an ordinary project convey no sandbox privileges. ADE's marker in the repository holds the project's id, the file ids of its folders and a hash of the `.git` file of each task folder. File ids are compared there by the object alone (4.1), since a restart can give the disk another number; the project's id and the hashes show that the folders are ADE's, and a folder that a removal has moved aside has the project's id in its name. Reconciliation stores changed file ids of the sandbox project only when this check passes too. Another folder at the path, or the marker of another project, gives `repository_identity_mismatch`, and nothing is deleted.

**`project.remove_sandbox`** (`op_id`, `{project_id, confirm_path}`) returns `{project_id}`. The confirmation names the stored checkout path. The core verifies the sandbox origin and the paths and filesystem identities of the repository and its worktrees, stops the roles, and moves both locations aside before deleting them. A later removal can finish an interrupted deletion using the ownership record kept outside those directories. A replaced path, repository or checkout is refused with `repository_identity_mismatch` and `details.paths` identifies the path to inspect. The registry closes the tabs and removes the project from view after cleanup. `project.remove` refuses sandbox projects. `worktree.create` for a sandbox returns `unsupported` with `details.what: "sandbox_worktree_create"`.

#### Project branch catalogue

`project.branches` takes `{project_id, refresh?, search?}` and returns `{revision, branches, remotes, cut}`. A branch is `{name, remote, last_commit_at, is_main, on_disk, gone}`. A local branch has `remote: null`. `last_commit_at` is Unix milliseconds or null if unknown. `is_main` matches the project's default branch name and `on_disk` marks a locally available ref. Local heads and remote-tracking refs can be read with HEAD detached. Rows with the default branch name come first, then rows by descending commit time, with unknown times last.

The local read returns without waiting for the network. Each remote is `{name, asked_at, answered, checking, cut}`. `asked_at` is Unix milliseconds or null before the first attempt. `answered` is null until a result, then true for a returned listing or false for a refusal. `refresh: "open"` asks each remote once per 30 seconds. `"force"` bypasses that interval. An in-flight read is shared. The default `"none"` only reads the current snapshot. Each remote uses `git ls-remote --heads` with a 5-second deadline and a 4 MiB output limit. A refusal or partial answer preserves tracking rows. A complete answer hides absent tracking rows and marks an absent saved target `gone`. A missing saved local head is also marked `gone`. These reads leave Git refs on disk.

The response includes up to 200 rows. When more rows match, its `cut` is true and search still covers the full catalogue held by the core. A cut remote listing instead sets that remote's `cut`. The two flags can both be true. Search is case-insensitive and matches branch and remote names. A `projects` subscription on a connection with this feature receives `project.branches.updated {project_id, revision}` when checks start, a remote check finishes, or preparation fetches a ref. The subscriber rereads with `refresh: "none"`. The subscription's project filter applies to this event.

`project.branch.prepare` takes `{project_id, name, remote}` and returns the exact `{ref}` or `{reason}`. Local choices use `refs/heads/<branch>`. An advertised remote branch without a local tracking ref fetches only `refs/heads/<branch>:refs/remotes/<remote>/<branch>`, with a 15-second deadline, empty refmap, no tags, no pruning, no submodule fetch and no `FETCH_HEAD` write. The fetch runs in the repository's turn. Refusal reasons are `timeout`, `offline`, `sign_in_required`, `gone` and `failed`. Only a complete listing or an explicit Git missing-ref response establishes that a remote branch is gone while its remote is configured. An incomplete or missing listing without evidence of the branch returns `failed`.

The listing is available to the local owner and paired phones. Preparation additionally requires the grant for `task.policy.set` and the negotiated `tasks` feature. Roles and CLI agent sessions receive neither operation. The network commands run with stdin closed, password and askpass prompts disabled, and Windows window creation suppressed. They preserve the user's keys, SSH agent and SSH configuration. The runner adds OpenSSH BatchMode when it recognizes the configured command as OpenSSH.

The forms apply a selection only after preparation succeeds. Merge Policy saves both branch and remote with the existing task policy operation. A local target stores `remote: null`. Hand-in and merge use its local head, and pushed hand-in requires a remote, so a policy that requires it offers remote targets. Strictness uses the branch name. Worktree creation uses the exact prepared ref, and the new branch name remains a typed field. The three pickers retain the original inputs when the core lacks the feature.

### 4.4 Worktrees family (`worktrees.schema.json`)

`Worktree`: `id`, `project_id`, `path` (`DisplayPath`, as Git reports it), `canonical_path` (`AbsPath`; null exactly when `path_issue` is set), `location` (`main`; `sibling`, inside `<root>/.worktrees/<key>/`; `external`, anywhere else; decided with `Paths::is_within`), `origin` (`ade`, created by `worktree.create`; `discovered`, found in Git), `task` (sibling worktrees only: the directory name under `<root>/.worktrees/<key>/`, a slug when ADE created it, as found otherwise), `branch` (short name; null when detached), `head` (null before the first commit), `base_commit` (ADE-created only), `state` (`creating`, `ready`, `missing`, `removing`, `failed`), `locked` (`{reason}` or null), `prunable` (Git's reason or null), `path_issue` (null, `non_utf8`, `unc`, `too_long`: such a worktree is listed for information with its display path, and operations on it give `path_unsupported` or `path_too_long`), `failure` (an `Error`, present only when `failed`), `holders`, `status` (on request), `pinned_at` (feature `worktree_cleanup`: when the person said not to remove it, or null, 4.4.9), `created_at`, `updated_at`.

`holders` lists `{kind: "terminal", terminal_id, state}` for each `starting` or `running` terminal whose cwd is inside the worktree, `{kind: "possible_survivors", terminal_id, generation}` for each generation flagged by 4.5.10 whose cwd was inside it, and `{kind: "possible_git_survivors", op_id}` for each Git step run in it whose tree is flagged (4.4.8).

#### 4.4.1 `worktree.list`

`{project_id, status?}` returns `{worktrees}`. Runs reconciliation (4.4.6) inside the project's queue, then returns every worktree Git lists for the project, the main worktree first, external ones included. A paired device's listing (4.7) waits in the same queue, then runs no Git and changes nothing, since Git runs only after the identity check (4.4), which may write the project's state: it returns the registry's rows, the main worktree first, without `status`. A checkout made outside ADE reaches the device after the next reconciliation the core runs for the owner. With `status: true` each `ready` worktree carries `status: {modified, untracked, ignored, upstream, ahead, behind, computed_at}` from `git status --porcelain=v2 -z --branch --untracked-files=normal --ignored=traditional` ([git status](https://git-scm.com/docs/git-status), "Porcelain Format Version 2"), run without optional locks (4.4.3). `ignored` counts the `!` entries; in this mode Git shows a wholly ignored directory as one entry ("Show ignored files and directories, unless --untracked-files=all is specified"), so `node_modules` counts once. It is a hint for the list view only; what removal may delete is decided by the last check of 4.4.5. Errors: `not_found`, `repository_identity_mismatch`, `unavailable`, `git_failed`, `timeout`. Events: `worktree.added`, `worktree.updated`, `worktree.removed` for the differences found.

#### 4.4.2 Reading Git's list

The core runs `git worktree list --porcelain -z` in the project's main worktree. Git states the porcelain format "will remain stable across Git versions and regardless of user configuration" and recommends `-z`, which ends each line with NUL so paths containing a newline parse ([git worktree](https://git-scm.com/docs/git-worktree)). A record starts with `worktree <path>` and ends with an empty line; `bare` and `detached` appear as a bare label only when true; `locked` and `prunable` appear with or without a reason. Rules:

- The first record is the main worktree. If it says `bare`, the project becomes `not_a_repository` and nothing else changes.
- A missing or all-zero `HEAD` means no commit yet: `head` is null.
- `branch refs/heads/<b>` gives the branch; `detached` gives null.
- A path that is not UTF-8, or a UNC path, sets `path_issue` and leaves `canonical_path` null; the display path shows undecodable bytes as U+FFFD.
- Labels the parser does not know are ignored.

#### 4.4.3 How the core runs Git

- Program: `Shells::resolve_program("git", env)` at start and on `core.reload_environment`. Not found: `git.available: false`.
- Each command is a `ProcessSupervisor::spawn_piped` child: its own containment unit and no console window (platform.md 1.5), `cwd` the project's main worktree or the target worktree, `PipedStdio { stdin: false, stdout: true, stderr: true }`, `tag` `git:<op_id>:<n>` for the n-th command of an operation and `git:read:<UUIDv7>` for a read, so no two spawns share a tag (platform.md 1.3 derives a cgroup's name from it). A mutating command's step is committed with its tag and the core instance's unit kind before the spawn (4.5.10, "Unrecorded launches"), and its `ProcessTree::record()` is stored with the running operation as soon as the spawn returns, so a restart can find a survivor (1.7 step 4).
- Environment: `Shells::base_environment(false)` plus `LC_ALL=C.UTF-8` for stable diagnostics, with `LANGUAGE` removed, and `GIT_TERMINAL_PROMPT=0`, with which Git "will not prompt on the terminal", and for read commands `GIT_OPTIONAL_LOCKS=0`, which means "Do not perform optional operations that require locks" ([git](https://git-scm.com/docs/git)); git status warns that the lock a background refresh takes "may conflict with other simultaneous processes" (git status, "Background refresh").
- Configuration on every command line: `-c core.hooksPath=<dir>` with `<dir>` from `Paths::empty_dir()`, an ADE-owned empty private directory, so Git finds no hook file on any OS (platform.md 4.7; git-config documents `/dev/null` for the same purpose on Unix only; `git worktree add` would otherwise run `post-checkout`, [githooks](https://git-scm.com/docs/githooks#_post_checkout)); hooks defined in configuration (`hook.<name>.event`) ignore that directory, so also `-c hook.post-checkout.enabled=false`, `-c hook.post-index-change.enabled=false` and `-c hook.reference-transaction.enabled=false`, each of which switches off every hook of its event ([git-config](https://git-scm.com/docs/git-config), `hook.<event>.enabled`); this covers Git 2.55 and later, which added the per-event switch. Git 2.54, the first release with configuration hooks, reads `hook.<x>.enabled` only as the switch of the hook named `<x>`, so there a configuration hook with another name can still run; the core does not refuse that version (lead decision 54); these are the events the core's commands trigger (probed with Git 2.56.1 against every documented event, 2026-12-09; a new Git command needs the probe again); `-c core.fsmonitor=false`; `-c submodule.recurse=false` (it "Defaults to false", [git-config](https://git-scm.com/docs/git-config); the override stops a user setting from making checkout recurse); `-c core.longpaths=true`. Git for Windows enables long paths "by setting the core.longpaths option to true" and warns that "Scripted git commands may still fail with this option" ([Git for Windows](https://gitforwindows.org/git-cannot-create-a-file-or-directory-with-a-long-path)). Upstream Git does not use that variable, so the core passes it on every OS and needs no OS condition.
- What this leaves open, stated: Git still reads the owner's system, global and repository configuration and runs the filter drivers configured there at checkout, Git LFS for example; a filter driver's commands come from configuration ([gitattributes](https://git-scm.com/docs/gitattributes#_filter)). In S1 every repository was registered by the owner and nothing sandboxed writes its configuration, so `worktree add` runs what `git checkout` in that repository would run. S12 restricts ADE's Git to approved configuration sources.
- Bounds: read commands 30 s, mutating commands 120 s, from spawn. On expiry the core calls `ProcessTree::stop(Signal::Terminate, 2 s)` (on Windows a piped tree gets no signal and is killed after the grace, platform.md 1.6) and fails with `timeout`, `what: "git"`. The returned `StopReport` decides whether the tree is proven ended, by the rule of 4.5.10 (lead decision 16); a mutating step is settled by 4.4.8.
- Output: stdout is parsed and never logged. stderr is kept up to 64 KiB; `stderr_tail` is its last 2 KiB with the home directory written `~` and user information in URLs (`https://user:secret@host`) replaced by `***`. A non-zero exit that no step names gives `git_failed`.

#### 4.4.4 `worktree.create` (`op_id`)

`{project_id, task, branch: {name, mode}, base?: {ref, expect_commit?}}` returns `{worktree}`. `mode` is `new` (create the branch at the base; `base` required) or `existing` (check out a branch that exists and is not checked out elsewhere; `base` not allowed). The path is always `<root>/.worktrees/<key>/<task>`; the client cannot choose another.

Checks, all before admission:

1. `task` follows the rule of 4.1 (schema, then `Paths::check_slug`); the branch name passes `git check-ref-format --branch`, which checks that a name "can be used as a valid branch name" ([git check-ref-format](https://git-scm.com/docs/git-check-ref-format)) (`invalid_branch_name`); the path is not too long (`path_too_long`).
2. Enter the project's queue (4.4.7) and look the `op_id` up again.
3. Repository identity (4.3).
4. Target T: `Paths::canonicalize(<root>/.worktrees/<key>/<task>)`, which resolves the longest existing prefix, links included, and appends the missing components as given (platform.md 4.3); `.worktrees` and `<key>` need not exist yet, as on a projects root where no worktree was ever made. `Paths::is_within(canonical <root>, T)` (`path_outside_root`), so a link anywhere in the existing part that leads out of the root is refused; T does not exist (`worktree_path_taken`). The core creates no directory: `git worktree add` creates the missing ones, because it calls `safe_create_leading_directories_const` on `<path>/.git` before it writes the checkout ([git builtin/worktree.c](https://github.com/git/git/blob/master/builtin/worktree.c), `add_worktree`). A same-user process that swaps in a link between this check and Git's run is outside what ADE defends (platform.md 1.5.1, "Cgroup mode, the scope of complete"); the `verified` phase checks the checkout's canonical path against T again.
5. Base: `git rev-parse --verify --end-of-options <ref>^{commit}` (`base_not_found`), equal to `expect_commit` when given (`base_moved`). For `existing`: the branch exists (`branch_not_found`) and no worktree has it checked out (`branch_checked_out`). For `new`: it does not exist (`branch_exists`).

Phases. Each is written into the operation row's plan and committed before the step it names.

| Phase | Recorded | Step |
| --- | --- | --- |
| `prepared` | target path, branch, mode, base commit, and for `mode: existing` the branch's tip | Admission: the operation row and a worktree row in `creating`; publish `worktree.added` and `operation.updated`. |
| `adding` | the spawn's tag and the unit kind (4.4.3) | `git worktree add --lock --reason ade:creating:<op_id> [-b <branch>] <path> <base commit or branch>`, and its tree record as soon as it is spawned (4.4.3). `--lock` is "the equivalent of git worktree lock after git worktree add, but without a race condition" (git worktree). |
| `verified` | evidence: the checkout's canonical path and file id, Git's administrative directory for it (`git rev-parse --git-dir` inside it), branch, head | Recorded after Git's list shows the path with this lock reason and the planned branch and head, the checkout's canonical path equals T (check 4), `--git-common-dir` inside the checkout is the project's common directory, and `git status --porcelain=v2 -z --untracked-files=no` inside it lists nothing, so the checkout is complete. |
| done | | `git worktree unlock <path>`; then the row becomes `ready` and the operation `succeeded`, in one transaction; publish. If the unlock fails, the row is still `ready`, shows ADE's lock, and reconciliation retries the unlock (4.4.6). |

The settlement table below is the only judge of what happened, for a live failure and at start-up alike (4.4.8). When `git worktree add` exits non-zero or times out, or the core restarts during the operation, the core reads Git's list and takes the first row that matches; Git's exit status only names the cause.

| Phase | Git and disk | Outcome |
| --- | --- | --- |
| `prepared` or `adding` | not listed | Row deleted; failed. With `mode: new` and the branch now present, `details.leftover_branch` (the branch stays; a retry can use `mode: existing`); with the directory present, `details.leftover_path` (ADE deletes nothing). With neither, nothing happened, as after a crash between the commit of `adding` and Git's start, and a retry with a new `op_id` is safe. |
| `adding` | listed with lock `ade:creating:<op_id>`, branch and head as planned, checkout complete | The effect is complete, whatever Git's exit status was: record the evidence, unlock, `ready`, `succeeded`. |
| `adding` | listed with that lock, but branch or head differ, the checkout cannot be read, or it is incomplete (Git killed during checkout) | Row `failed`; failed with `details.finding`; the lock stays. |
| `verified` | listed with that lock, evidence matches | Unlock, `ready`, `succeeded`. |
| `verified` | listed without a lock, evidence matches (crash after the unlock) | `ready`, `succeeded`. |
| `verified` | listed, evidence differs | Row `failed`; failed with `details.finding: "identity_mismatch"`. |
| `verified` | not listed | Row deleted; failed with `details.found: "gone"`. |
| `adding` or `verified` | listed with another lock or none, and no matching evidence | Not ours: the row becomes a `discovered` row for what Git lists; failed with `details.found: "foreign"`. |

"Failed" means the live cause in a live failure (`git_failed` with Git's exit code and stderr tail, or `timeout`) and `interrupted` at start-up, admitted in both cases, with the details the row names. A `failed` row that still carries ADE's creation lock is removed by `worktree.remove` once it is clean (4.4.5). ADE never discards changes in it: an incomplete checkout shows as changed in `git status`, and the owner clears it by hand.

Errors: `not_found`, `path_outside_root`, `path_too_long`, `worktree_path_taken`, `invalid_branch_name`, `branch_exists`, `branch_not_found`, `branch_checked_out`, `base_not_found`, `base_moved`, `repository_identity_mismatch`, `git_failed`, `timeout`, `unavailable`. Events: `worktree.added` (`creating`), `worktree.updated` (`ready` or `failed`), `operation.updated`.

#### 4.4.5 `worktree.remove` (`op_id`)

`{worktree_id, delete_branch?, confirm_external?, ignored_digest?, cleanup?}` returns `{removed_path, evidence, branch}`. `removed_path` is the display path. `evidence` is `{kind, ref, commit}` with `kind` `merged`, `pushed` or `unborn`, and with `cleanup` also `squashed`. `cleanup` marks a removal by the list; 4.4.9 says what it adds to the checks below, and that `squashed` and the table of ignored files count only there. `branch` is `{outcome, reason?, detail?}`: `outcome` is `not_requested`, `deleted`, `kept` or `not_found`, and `kept` always names its `reason`.

Preconditions, checked in this order inside the project's queue, all before admission (lead decision 11):

1. Not the main worktree (`worktree_is_main`); state `ready` or `failed` (`conflict`); no `path_issue` (`path_unsupported`); `location: "external"` needs `confirm_external: true` (`external_needs_confirm`).
2. Repository identity (4.3). Worktree identity: Git lists the path, its canonical path equals the row's, and it is the recorded folder and the recorded worktree by the proofs of 4.1 (`worktree_identity_mismatch`), so a worktree added again outside ADE is never removed under the old row. A changed file id is stored only by reconciliation (4.1), never here.
3. No live holder: no `starting` or `running` terminal has its cwd inside the worktree (`worktree_has_holders`). Holders are reserved in the same queue (4.4.7), so none can appear while the removal holds it. Processes ADE did not start, such as an editor or a shell outside ADE, are looked for only with `cleanup` (4.4.9, `outside_program`); Git does not check for them either.
4. No possible survivors: no generation whose cwd was inside the worktree (4.5.10) and no Git step run in it (4.4.8) is flagged `possible`, after the core has tried to clear each flag by the rules of 4.5.10. Otherwise `worktree_has_survivors`, which names the terminals and operations whose trees may still run. In S1 nothing overrides this (lead decision 21): the core neither stops nor kills anything for a removal, and the worktree can be removed once the flags clear, which in session containment means after a proven reboot. The UI shows the error with the terminals and operations it names and says why. A forced removal by the owner is a later stage's, with its own contract (open item OI6). The one exception is a refused creation, below.
5. Not locked, except by ADE's own `ade:creating:<op_id>` lock on a `failed` row (`worktree_locked`).
6. Clean: `git status --porcelain=v2 -z --untracked-files=all` lists no modified or untracked entry (`worktree_dirty`). Git itself removes only clean worktrees, "no untracked files and no modification in tracked files", unless forced (git worktree). ADE passes `--force` twice only for its own creation lock on a `failed` row, because Git requires that to remove a locked worktree. Ignored files do not make a worktree dirty, in Git or here, but the removal deletes them with the checkout; the last check below decides whether it may.
7. Merged or pushed, judged against refs outside the worktree being removed, where H is the worktree's head:
   - merged: the worktree's branch is not the default branch D, and H is in the project's main branch, as the paragraph below defines it;
   - pushed: the worktree's branch has an upstream that is a remote-tracking ref of a configured remote, and H is its ancestor; an upstream that is another local branch does not count;
   - unborn: H is null, so nothing was ever committed in the worktree.

   In the project's main branch: a commit is there when one of two refs contains it, asked in this order: the local `refs/heads/D`, then `refs/remotes/<remote>/D` as last fetched. `<remote>` is the configured remote that the local D follows (`branch.D.remote`), else the only configured remote, else `origin`. With several remotes, none followed and none called `origin`, there is no second ref, and neither is there one when the remote or its D was never fetched. "Contains" is `git merge-base --is-ancestor <commit> <ref>` with exit code 0 ([git merge-base](https://git-scm.com/docs/git-merge-base): 0 if an ancestor, 1 if not, other values are errors). Event for the second ref: a team branches from `origin/main` and nobody updates the local `main`, so without it no folder ever counts as merged. This is the core's one answer to the question: step 8, the `deleting_branch` phase and the merge receipts of 4.4.9 use it too.

   Otherwise `branch_not_merged_or_pushed`, listing every ref checked with its commit. The result's `evidence` names the ref and commit that decided. Remote-tracking refs are used as last fetched, and the core does not fetch (open choice O6), so the answer can be older than the server:

   | Situation | What the person sees |
   | --- | --- |
   | The remote ref is behind: the commits were merged on the server and not fetched since | The refusal, with both refs and their commits in `checked`. After a `git fetch` the same removal goes through, and `ade` says so. A squash merge leaves H itself outside D; only a removal by the list knows it, from the receipt (4.4.9). |
   | The remote D was replaced by a forced push, not fetched here yet | The folder counts as merged by the old commit, which `evidence` names. |
   | The same, fetched | Commits that the new D lacks are not merged any more: the refusal, as for work that is nowhere else. |
   | The project has no remote | Only the local D counts, and `checked` names it alone. A remote-tracking ref left by a remote that is no longer configured does not count. |

   Removing the worktree without its branch loses no commit on any evidence, because the branch still names H.
8. Branch deletion, when `delete_branch` is true and the worktree has a branch: the evidence of step 7 is `merged`, so every commit of the branch is in the project's main branch (`branch_not_merged` otherwise). D itself is therefore never deleted. Publication on another branch never deletes a branch: people rewrite and delete their working branches as a matter of course, and deleting a branch deletes its reflog with it ([git branch](https://git-scm.com/docs/git-branch)), so the branch may be the last local name for its commits. A detached worktree has no branch to delete; its outcome is `not_found`.

   Bringing such a branch back: every commit of it is in the history of `evidence.commit`, so `git branch <name> <evidence.commit>` makes a branch that holds them all, and `git log <evidence.commit>` lists them; which of them the branch ended at is not recorded in the answer. That also holds when the evidence was a remote ref that a forced push had already replaced on the server. Until the next fetch the ref itself keeps the commits. After it the ref's reflog does (`git reflog show refs/remotes/<remote>/D`), by Git's defaults for 30 days, since the new D does not lead to them ([git gc](https://git-scm.com/docs/git-gc), `gc.reflogExpireUnreachable`). Removing the remote ends that reflog, and then the commits last until Git's next clean-up of unreachable objects. The receipt of the removal has `evidence` for 30 days (6.6).

A refused creation. A `failed` row of a creation in phase `adding` whose own exit the core saw (`git_failed` with an `exit_code` up to 128) can go although its Git step is flagged `possible`, when the core itself, at the moment of the request, reads Git's list without the worktree and then finds nothing at its path. Git itself has ended then, and there is no checkout left for a survivor to change. After `interrupted`, `timeout` or a signal, which is stored as 128 plus its number, Git may still be about to make the folder, so the row stays. One transaction stores the receipt, clears the flag of the creation and deletes the row; no Git command that writes runs, nothing is stopped, and the branch stays (`kept` with `not_tried` if its deletion was requested). `evidence` is `unborn`, and `worktree.cleanup.log` has no entry, since no folder went. Steps 1 and 3 and the terminals of step 4 hold as written. Another end of the creation, something at the path, a path that cannot be read, or a worktree on a disk that is away, which Git still lists, is `worktree_identity_mismatch` as in step 2. Event: the repository names a filter program that is not installed, usually `git-lfs`; the checkout dies with 128, Git takes the folder and its record away itself, and where containment cannot prove an end (4.4.8) the row could not be removed until the computer was restarted, nor its name used again.

Last check (lead decision 21). Ignored files do not make a worktree dirty, but `git worktree remove` deletes them with the checkout, so the core checks them as the last step immediately before it spawns that command, after admission, in the `removing_tree` phase: `git status --porcelain=v2 -z --untracked-files=all --ignored=traditional`. With `--untracked-files=all`, Git lists the individual files inside ignored directories ("individual files in ignored directories are displayed", [git status](https://git-scm.com/docs/git-status)), so every file the removal would delete is named. A modified or untracked entry now gives `worktree_dirty`. If there are `!` entries, their digest is the SHA-256 of the paths in Git's order, each ended by NUL, as `-z` prints them, and the request's `ignored_digest` must equal it; otherwise `worktree_has_ignored`, with the count, the digest and the files grouped by their top-level entry. Either refusal ends the admitted operation with that stored failure, Git is not spawned, and the worktree row goes back to its prior state with nothing on disk changed. The client shows the groups in the confirmation and, once the owner agrees, sends a new request, with a new `op_id`, carrying that `ignored_digest`. A file that appears after the confirmation changes the digest, so the core refuses again instead of deleting it unseen (R10). Only a write in the moment between this check and Git's own walk of the directory is not covered, the same window Git's clean check has.

Junctions (Windows). In every removal, once the last check let the checkout go and right before it spawns Git, the core looks for the junctions below the checkout, wherever they lie and whatever their name, and takes them out. It looks only then, not while it measures the folder before the last check, because a package manager can add one in between; the time from this search to Git stays open. It removes the junction itself, as an empty directory, never opens it for writing and never goes through it. One that cannot be taken out, or an entry that cannot be read, so that it may be one, stops the removal before Git starts: an admitted `git_failed` with `details.path`, and the row goes back to its prior state. Event: package managers link packages with junctions, because a symbolic link needs a privilege on Windows, and people link shared folders the same way. Source, read in Git for Windows' `dir.c` on 2026-12-23: up to v2.53.0.windows.3 `remove_dir_recurse` goes into a junction as into a folder and deletes what it leads to; from v2.54.0.windows.1, with the commit "dir: do not traverse mount points" ([8065242 in v2.56.1.windows.2](https://github.com/git-for-windows/git/commit/80652429001b35a86dffdaf5af5c800dab1d1067)), it leaves the junction and every folder above it and still exits 0, so the checkout would become a leftover. Git treats a symbolic link as a file and removes the link, so the core leaves those to it.

Phases:

| Phase | Recorded | Step |
| --- | --- | --- |
| `checked` | evidence, the row's prior state, both identities, the branch and its tip T, `delete_branch` | Admission; row `removing`; publish. |
| `removing_tree` | the build folders that the last check let go (4.4.9) | The last check and the junctions (above); then `git worktree remove <path>`, and its tree record as soon as it is spawned. If the last check refuses: Git is not spawned, the row goes back to its prior state and the operation fails with that refusal, in one transaction. |
| `tree_removed` | | Git no longer lists the path and the directory is gone. |
| `deleting_branch` | | Only with `delete_branch` and a branch. In the same queue turn the core checks again that no worktree Git lists has the branch checked out (`checked_out`) and that T is still in the project's main branch by step 7 (`not_merged`), then runs `git update-ref -d refs/heads/<branch> <T>`, which "deletes the named <ref> after verifying that it still contains <old-oid>" ([git update-ref](https://git-scm.com/docs/git-update-ref)), so a branch that moved after the check is never deleted (`moved`). Then `git config --remove-section branch.<branch>` drops its upstream settings; a failure there is only logged. ADE never runs `git branch -D` and does not rely on `git branch -d`, whose own check accepts a branch merged into a possibly stale upstream. |
| done | | Row deleted and operation `succeeded` with the result, in one transaction. |

Branch outcomes: `deleted`; `not_found` (already gone, or a detached worktree); `not_requested`; `kept` with `reason` `not_tried` (the step never ran), `interrupted` (it may have run and the branch is still at T), `moved`, `checked_out`, `not_merged` or `git_failed` (`detail` holds the stderr tail). The branch step never fails the operation, because the worktree is already gone by then.

Settlement, live and at start-up alike (4.4.8):

| Phase | Git and disk | Outcome |
| --- | --- | --- |
| `checked` | listed | Git never ran: row back to its prior state (`ready` or `failed`); failed. Reconciliation then compares the row with what Git lists (4.4.6). |
| `checked` | not listed | Row deleted; failed with `details.found: "gone"`. |
| `removing_tree` | listed, `prunable` included, the directory is the recorded folder (4.1), and its `.git` file or a tracked file is missing | Git was cut off while it deleted: row `failed`; failed with `details.finding: "partly_removed"`. The next removal finishes it (4.4.9). |
| `removing_tree` | listed, and the directory is the recorded folder (4.1) | Nothing removed: row back to its prior state; failed. |
| `removing_tree` | not listed, directory gone | The removal happened, whatever Git's exit status was: row deleted; `succeeded`; branch `kept` with `not_tried` if it was requested. |
| `removing_tree` | not listed and the directory present, or listed and not the recorded folder | Row deleted; failed with `details.leftover_path`. |
| `tree_removed` | any | `succeeded`; branch `kept` with `not_tried` if requested. |
| `deleting_branch` | branch absent | `succeeded`, branch `deleted`. |
| `deleting_branch` | branch at T | `succeeded`, branch `kept` with `interrupted` at start-up, or with the live cause (`git_failed`, or `moved` when `update-ref` found another commit). |
| `deleting_branch` | branch at another commit | `succeeded`, branch `kept` with `moved`. |

"Failed" is as in 4.4.4.

Errors: the precondition codes, `worktree_dirty` and `worktree_has_ignored` from the last check (admitted), `not_found`, `git_failed`, `timeout`, `unavailable`. Events: `worktree.updated` (`removing`), `worktree.removed`, `operation.updated`.

#### 4.4.6 Reconciliation

Runs at start-up (1.7 step 5), after `project.register`, on `worktree.list` of every principal but a paired device (4.4.1), before each cleanup pass (4.4.9) and after a failed Git step, always inside the project's queue. It compares Git's list with the registry. The only change it ever makes on disk is finishing ADE's own creation (the unlock in 4.4.4); it never moves, prunes, repairs or deletes anything. Before comparing, it checks flagged survivor records of the project again (4.5.10).

Rows apply in order; the first that matches decides.

| Git says | Registry says | Result |
| --- | --- | --- |
| Anything | `creating` or `removing` | Settled only by the operation's table (4.4.8). |
| Anything | `failed` with a `possible_git_survivors` holder | Unchanged until the flag clears; then the step's table is applied to the row only (4.4.8). |
| First record `bare`, or the main worktree's identity changed (4.3) | | Project `not_a_repository` or `identity_changed`; worktree rows left as they are. |
| Listed | No row | New row, `origin: discovered`, `location` by `is_within`, `task` for sibling rows, `path_issue` where needed. Event `worktree.added`. |
| Listed at the recorded canonical path, not `prunable`, and not the recorded worktree by the proof of 4.1, whatever its file id | `ready` or `missing` | A different worktree: the row is deleted, unless the next row finds its worktree at another path, and a `discovered` row added. Events `worktree.removed` and `worktree.added`. |
| Listed at another path, not `prunable`, and the recorded worktree by the proof of 4.1 (`git worktree move`, or a folder moved by hand and then `git worktree repair`) | `ready` or `missing` | The row keeps its id and takes the new paths, `location` and `task`. The main worktree's row follows a relocated project (4.3) in the same way. Event `worktree.updated`. |
| Listed at the recorded canonical path with another file id, and the recorded worktree by the proof of 4.1 | `ready` or `missing` | Re-verified: the new file id is stored and logged as `identity_reverified`, and the row is `ready`. Event `worktree.updated`. |
| Listed with ADE's lock `ade:creating:<op_id>` | `ready` (the unlock of 4.4.4 failed) | `git worktree unlock` under an internal `worktree.unlock` receipt attributed to the owner, whoever created the worktree, so a device revoked since then cannot refuse it (4.7); row updated. Event `worktree.updated`. |
| Listed, not `prunable` | `ready` or `missing`, and something differs (head, branch, lock, or it was `missing`) | Row updated, `ready`. Event `worktree.updated`. |
| Listed as `prunable` | `failed` with `finding: "partly_removed"`, and the recorded folder (4.1) is there | Unchanged; the next removal finishes it (4.4.9). |
| Listed as `prunable` | `ready`, `missing` or `failed` | Row `missing` with Git's reason. ADE runs neither `git worktree prune` nor `repair`; a moved directory stays `missing` until the owner acts. `seen_at` stays as it was, because the folder may hold another worktree when it returns. |
| Not listed | `ready`, `missing` or `failed` | Row deleted. Event `worktree.removed`. |

A deleted row and the `discovered` row that replaces it, and all rows that change paths, are committed in one transaction, and their events follow the commit. A listed checkout that cannot be read, such as a locked worktree on a disk that is away, does not stop the others: they are reconciled first, then the read's error is returned. In such a run the rows of that checkout and every unlisted row stay as they are, and so does a row displaced from its path while Git still keeps its administrative directory, together with every row that would take its place.

#### 4.4.7 Repository queue and holders

Git commands and holder reservations of one project run through one FIFO queue keyed by the canonical path of the project's common directory. A request waits at most 60 s for its turn; then `timeout` with `what: "repo_queue"`, not admitted and retryable, so the same request may be sent again. Reads that consult only the registry do not queue. Projects do not block each other.

`terminal.create` and `terminal.respawn` with a cwd inside a worktree enter that project's queue, check that the worktree is `ready` (`conflict` otherwise), commit the terminal row in `starting` together with the operation's admission, and leave the queue before spawning. `worktree.remove` holds the queue from its first check until its row is deleted. So no terminal starts in a worktree being removed, and no worktree is removed while a terminal in it is starting.

#### 4.4.8 Settling a Git step

A running `worktree.create` or `worktree.remove` is settled by its table (4.4.4, 4.4.5) when its Git step fails or times out, and at start-up (1.7 step 5). Before any row is applied, the step's process tree must be proven ended, so that no Git process is still changing the checkout while the core decides (lead decision 16):

1. Evidence. Live, after Git exits or after `ProcessTree::stop` on a timeout (4.4.3): the tree is `none` only when `UnitState::proves_empty()` holds for `StopReport::unit`, or for `ProcessTree::unit()` after a normal exit, or when Git's exit is one of the named ones below; otherwise it is `possible`, and the core keeps the tree so that a later `unit()` can clear it. At start-up: by `find_survivors` on the stored record (1.7 step 4, rule of 4.5.10). A step whose record was never stored, because the core died after committing the step and before storing `record()`, is judged by the unit kind committed with it (4.5.10, "Unrecorded launches"): `none` for `job`, and for `cgroup` when this instance's trees are cgroups too; `possible` otherwise.
   Named exits. They count as ended because Git reaches each of them only after its work is over and its children were waited for; the lines are those of Git 2.56.1, and 2.36.0 reads the same, the first with the `-z` of `git worktree list` that every read of the core needs (4.4.2). They matter where containment cannot prove an end: on macOS, and on Linux without a systemd user manager (platform.md 1.5.1). There every other non-zero exit stays `possible`, 128 above all, since Git can die while a child of its own still runs.

   | Command | Exit | Source |
   | --- | --- | --- |
   | any | 0 | the command succeeded |
   | `git worktree repair` | 1 | `builtin/worktree.c:1487` sets it for a link that one step could not repair, also when a later step did, and `:1509` returns it; the command starts no program |
   | `git worktree remove` | 255 | `builtin/worktree.c:1419` and `:1473` set -1 for a file or a record that could not be deleted, and `:1477` returns it; its only child, `git status`, was waited for at `:1405` |
   | `git worktree add` | 255 | `builtin/worktree.c:992` sets -1 when `git branch` failed, in 2.36.0 `:643`; `:551`, `:557` and `:565` when the new record or its HEAD could not be made; `:592` when the checkout did not start; `:621` passes on a hook's own 255. Each child was waited for. A checkout that dies gives 128 instead, and a filter of its own may outlive it |

2. `none`: read Git's list and apply the first matching row.
3. `possible`: no row is applied and nothing on disk changes. The operation fails (the live cause, or `interrupted`) with `details.survivors: "possible"`; the worktree row becomes `failed` with that error (a finish of 4.4.9 leaves the row as it is), and its `holders` show `{kind: "possible_git_survivors", op_id}`. ADE's creation lock, if any, stays.

The flag clears as a generation's does, by the clearing rules of 4.5.10. A creation whose stored failure is a named exit of `git worktree add`, which an earlier version flagged, clears too once Git's list has no such worktree and nothing is at its path; with either of them the row stays. The operation row keeps its trees, plan and flag until then, whatever its receipt's age (2.8, 6.6). When the flag clears, the next reconciliation applies the step's table to the row only; the operation's stored outcome does not change. So a creation that failed this way can still end with a `ready` worktree, which `worktree.updated` announces.

Settlement details on the operation's error (`interrupted`, `git_failed` or `timeout`): `phase`, and where they apply `leftover_branch`, `leftover_path`, `found` (`foreign` or `gone`), `finding`, and `survivors` (`possible`).

#### 4.4.9 Cleaning up the folders of finished tasks

Feature `worktree_cleanup` (2.7). A finished task leaves its folder on disk. The core judges each folder of a project by one list of reasons, and three callers use that judgement: the person's button, the automatic pass and `ade worktree cleanup`. Every removal is a `worktree.remove` (4.4.5) with all of its checks; there is no second way to delete a folder, and the cleanup adds no `--force`.

**The judgement.** The core walks the table from the top. The first row that applies is the folder's one main reason. A fact that cannot be read ends the walk at its row with `not_checked` and the row's name in `details.what`: unknown never counts as free. Cheap facts from the registry come first, so a folder that is in use costs no Git call.

These reasons keep a folder from everybody who removes by the list:

| # | `reason` | Proof | What the person can do |
| --- | --- | --- | --- |
| 1 | `main_folder` | `location: "main"` | Nothing; it is the project itself. The screens leave it out of the list. |
| 2 | `pinned` | `pinned_at` is set | Take the pin off. |
| 3 | `external` | `location: "external"` | Remove it from its own row, which asks for `confirm_external`. |
| 4 | `busy` | state `creating` or `removing` | Wait. |
| 5 | `missing` | state `missing`; `details.prunable` holds Git's reason | Connect the disk, or let Git forget the folder with `git worktree prune`. |
| 6 | `in_use` | a holder of kind `terminal`; `details.terminal_ids` | Open the terminal and end the work. |
| 7 | `may_be_in_use` | a holder of kind `possible_survivors` or `possible_git_survivors`; a removal first tries to clear it (4.5.10) | Restart the computer; the flag then clears. |
| 8 | `outside_program` | a process of this user whose working directory is inside the folder and that no holder explains; `details.programs`, up to 5 names | Close the program. |
| 9 | `will_resume` | a role of the folder has an open recovery episode (recovery.md), a place in the committed restore list (4.10), or a running move or handover | Resume the role, or stop it. |
| 10 | `task_open` | an open task names the folder, or a role of the folder holds an open assignment; `details.task_ids` | Close the task. |
| 11 | `run_folder` | the project's Run binding names the folder (project-run.md) | Choose another folder for Run. |
| 12 | `locked` | Git's lock, other than ADE's own creation lock; `details.lock_reason` | `git worktree unlock`. |
| 13 | `submodules` | the index has an entry of mode 160000. Git refuses to remove such a worktree without `--force`. | Remove it in a terminal. |
| 14 | `uncommitted` | `git status` lists a modified or untracked entry; `details.modified`, `details.untracked` | Commit or delete the files. |
| 15 | `changed_since_close` | neither merged nor pushed, and the merge receipt of the folder's last closed task names another head (below); `details.recorded` | Look at what was added after the merge, then push or merge it. |
| 16 | `not_in_main` | neither merged nor pushed (below), and no such receipt; `details.merge_recorded` | `git fetch`, when it was merged on the server; else merge or push the branch. |
| 17 | `ignored_files` | an ignored file that may not go by itself (below); `details.groups`, `details.count` | Look at the files, then remove the folder from its own row, which lists them. |

These keep a folder only from the automatic pass. The list offers such a folder unticked and says why:

| # | `reason` | Proof | What the person can do |
| --- | --- | --- | --- |
| 18 | `not_by_ade` | `origin: "discovered"` | Remove it by the list. |
| 19 | `no_closed_task` | no task ever named the folder | Remove it by the list. Event: a lead made the folder a minute ago and has not given it to a role yet. |
| 20 | `changed_since_close` | the commits are merged or pushed, but branch or head differs from the record made at the close (below); `details.recorded`, for the record with its `branch` | Look at what was added, then remove it by the list. |
| 21 | `pushed_only` | pushed, but not merged by the same rule as in rows 15 and 16 (below); `details.merge_recorded` | `git fetch`, when it was merged on the server; else merge it, or remove it by the list. |
| 22 | `removal_failed` | the last removal of this folder failed less than a day ago; `details.code` | See the error; the next pass tries again. |
| 23 | `waiting` | the waiting time has not passed; `details.until`, and `details.closed_at`, the task's own close, null when it is not known | Wait, or remove it by the list. |

`changed_since_close` stands twice because it says the same thing with two weights: commits that exist only in this folder keep it from everybody, commits that are also elsewhere only from the pass. Its place before `not_in_main` and `pushed_only` matters: the advice to fetch would be wrong for a commit made after the merge.

`not_checked` stands where the fact was asked for: up to row 17 it keeps the folder from everybody, from row 18 on only from the pass. It also covers a `path_issue`, an identity that does not match (4.1), a project without a default branch, and a Git read that failed or ran out of time. Two exceptions, both because the fact is unreadable in ordinary use and would hold every folder: a single process whose working directory the system hides (a key agent, for example) is skipped, and on a system where ADE cannot read working directories at all, row 8 keeps folders only from the pass.

**Merged.** With H the folder's head, the folder is merged when H is in the project's main branch by the rule of 4.4.5, step 7, the local one or the remote one as last fetched, or when a `merged` receipt of its task (tasks.md 5.5) has `method: "squash"`, names exactly H as that member's head, and its `commit` is in the main branch by the same rule. Event for the second: a project squashes every merge, so no branch ever becomes an ancestor and nothing would ever be cleaned. One commit after the receipt's head and the receipt proves nothing: the folder is then `changed_since_close`, by row 15 or row 20. Event: an agent commits one more fix after its task was squashed. A folder without any commit (`unborn`) counts as merged. The core does not fetch, so a folder merged since the last fetch stays until the next one; an outdated local D alone keeps nothing. `merge_recorded` is true when a `merged` receipt names H and its commit is in neither ref yet; only then may a screen say that the merge happened.

**The record made at the close.** `tasks.branch` follows the folder, so it cannot show that the folder changed. When a task closes, the pass writes `{task_id, branch, head, at}` to the folder's row, in the repository queue, after the task's roles were put away. `head` is the one the task's `merged` receipt names, else the folder's present one, so a commit made between the merge and this write still shows as a change. A pass that finds a folder whose tasks are all closed and that has no record writes one then, in every mode; a later close of a task in the folder replaces it. The close is answered before Git is asked, so it neither waits for that answer nor fails with it: when the list cannot be read, the folder has no record until a pass writes one. A record of an earlier close, also of the same task before it was reopened, counts as none; without one the plan has the merge receipt alone for row 20 and skips row 23, while the pass does not touch the folder. The waiting time counts from `at`, which is never before the close. So the folders that exist before an update also wait their three days, during which the person can see the list. Event for the comparison: somebody starts new work in the folder of a closed task.

**Ignored files.** Git does not count them as unsaved, and a removal deletes them. In a cleanup only folders of build output and dependencies go with the folder unasked. Such a folder is one that Git itself ignores, has a name from this closed list, and has the mark beside or inside it. A folder whose own `.gitignore` has a line that is exactly `*`, as `python -m venv` writes it, counts as ignored too; one that lists only some files does not, since a person's own log may be among them. A project file beside it counts only when Git tracks it.

| Name | Mark | Env and key names inside |
| --- | --- | --- |
| `node_modules` | `package.json` beside it | not looked at: packages carry sample keys and `.env` files of their own |
| `target`, `.pytest_cache`, `.mypy_cache`, `.ruff_cache` | a valid `CACHEDIR.TAG` in it, which begins with the signature of the [specification](https://bford.info/cachedir/); Cargo writes one | not looked at |
| `.venv`, `venv` | `pyvenv.cfg` in it | not looked at |
| `__pycache__` | a `.py` file beside it, and only `.pyc` files in it | none can be there |
| `dist`, `build` | `package.json`, `pyproject.toml`, `setup.py`, `build.gradle` or `build.gradle.kts` beside it | keep it |
| `.next`, `.nuxt`, `.svelte-kit`, `.turbo` | `package.json` beside it | keep it |
| `.gradle` | `build.gradle`, `build.gradle.kts`, `settings.gradle` or `settings.gradle.kts` beside it | keep it |

Every other ignored file or folder keeps the task folder, one with a listed name and no mark included. ADE's own `.adehq/` stays out of the check, as in 4.4.5. Names are matched at any depth, but not again inside a folder that already goes. A mark that cannot be read is no mark. The list is fixed in the core and has no setting.

A link is never followed. A link with a listed name goes as a link and needs no mark, since it holds nothing itself, and so do links inside a folder that goes; what they lead to stays. A link with any other name keeps the folder.

Env and key names, compared without case: `.env` and `.env.*` (not `.env.example`, `.env.sample`, `.env.template`), `*.pem`, `*.key`, `*.p12`, `*.pfx`, `*.jks`, `*.keystore`, `id_rsa*`, `id_ed25519*`, `id_ecdsa*`, `credentials*`, `secrets*`. An entry that ends in `/` in the last check's output is a repository inside the folder and always keeps it, wherever it lies.

**Settings** (section 20). Only the local owner sets or resets them; every role, session, `ade` caller and phone gets `permission_denied`, `owner_only`. Event: an agent short of disk space turns the automatic mode on.

| Id | Scope | Values | Default |
| --- | --- | --- | --- |
| `worktree_cleanup` | app | `off`, `suggest`, `automatic` | `suggest` |
| `worktree_cleanup_days` | app | 0 to 90 | 3 |
| `worktree_cleanup_project` | project | `inherit`, `off`, `suggest`, `automatic` | `inherit` |

- `off`: no pass removes and the tab offers no list. The person can still remove a folder from its row, and `ade worktree cleanup` still answers.
- `suggest`: the pass judges and stores the counts; the person removes.
- `automatic`: the pass removes what no reason keeps. Where the system cannot tell the working directories of other programs, it acts as `suggest`, and the plan says so with `automatic_available: false`.
- The effective mode is the project's value, or the computer's for `inherit`. The pass reads mode, days and pin for each folder in the queue before admission, and once more in the last check, right before Git starts. A change therefore also stops a removal that has not begun to delete; once Git has started, it ends as usual. Settings that cannot be read count as `off`.
- Only on Linux for now. Where the system cannot tell the working directories of other programs, the core does not take `automatic` for the computer or for a project: it refuses the value with `invalid_argument`, `reason: "not_yet_available"` and the words for it, and `setting.allowed` of `settings.get` and `settings.list` leaves the value out. One that is saved there all the same is returned as it is saved, so a client also shows a value that is not among the allowed ones.
- One that was saved before the core took it holds from the update on. The first pass then only writes the records of the folders, and the days count from them, so nothing goes before they are over.

**The pass** runs in the core, one at a time for all projects.

- After a task closes, by `task.close` or `merge.record`, once the task's roles were put away (control.md 8), also when that failed: that project's folders. Any number of closes that come before the pass begins make one pass. In the first 10 minutes after the core became `ready` it waits until they are over, like the daily one; the record of the closed task's folder is still written at once.
- Daily: a project is due when it has no stored pass, as after an update, or when that pass is over 24 hours old or lies in the future after a clock change. The core looks once a minute and not before 10 minutes after it became `ready`. A project whose pass could not begin (below) is looked at again an hour later, or at its next close. So a computer that was off or asleep catches up by itself, and the disk is free while the person's agents come back after a start.
- It begins with a reconciliation (4.4.6) in a queue turn of its own. When that fails, on a disk that is not there or out of time, nothing is removed and no result is stored. Event: the disk with the projects is not connected, and every row still says what was on it.
- It takes the queue (4.4.7) for one folder at a time. Event: a project has a hundred folders, and an agent started meanwhile would wait past the queue's 60 s.
- It never runs beside a start in the same folder: a start commits its terminal in the same queue, so the judgement sees it, and a start that comes later finds the folder gone or not `ready`.
- A pass that writes the record of a folder does not remove it, also with 0 days, and counts it as `waiting` when nothing else keeps it. Event: somebody went on in the folder after the close, the record of this moment matches that work, and only a later pass can tell.
- Between folders it stops when the core is stopping, and stores no result then. It looks at that once more in the last check, right before Git starts: the agents of that moment come back after the start. A folder that fails does not stop the others.
- Its requests are the core's own receipts attributed to the owner, like `worktree.unlock` (4.4.6), so revoking a device does not stop them.
- At the end it stores `{at, mode, removed, freed_bytes, removable, kept}` for the project, `kept` being counts by reason, and publishes `worktree.cleanup.passed`. `mode` is the one it acted by, so `suggest` where the system cannot tell the programs in a folder. The main folder is in no count, a removal that Git did not finish counts as `removal_failed`, and `freed_bytes` is null when the size of a removed folder is not known. In mode `off` it writes the missing records, looks into no folder and stores zero counts.

**A removal by the list** is `worktree.remove` with `cleanup: {branch, head}`, the values the list showed (null for a detached or unborn one). It excludes `delete_branch`, `confirm_external` and `ignored_digest` (`invalid_argument`): the branch always stays. In the queue, after the identity checks of 4.4.5, step 2, the core walks the judgement in place of the other steps, whose proofs it uses. A reason that holds everybody, or for the pass any reason, refuses with `worktree_kept`, `details.reason` and that reason's details, not admitted; another branch or head than the request names is `worktree_kept` with `reason: "changed_since_plan"`. That a removal is the pass's own is no part of a request, so nobody can ask for one. The last check of 4.4.5 then runs as written, except that the ignored files are judged by the table above in place of a digest; its refusal is an admitted `worktree_kept`. In that check the core reads the folder's branch, head and pin once more, and for the pass also the effective mode and the days. After Git's look at the files and right before it starts Git, it also asks for row 8 once more, for every removal by the list: a program found then refuses with `outside_program`, as in the judgement, and a system that cannot tell holds only the pass. A pin refuses with `reason: "pinned"`, days that are no longer over with `waiting`, and a mode other than `automatic` with `mode_changed`, which only the pass can get; the mode never stops a removal that a person, a role or `ade` asked for. A refusal of the last check deletes nothing, so it does not count for row 22 and is not in the log. So an `.env` that appears after the list was shown keeps the folder. One request removes one folder, with its own `op_id`, approval and outcome; a client that removes ten sends ten, one after another, and shows each result.

**`worktree.cleanup.plan`** `{project_id, worktree_ids?, after?}` returns `{mode, project_mode, days, automatic_available, default_branch, folders, next, last_pass}` and changes nothing, neither on disk nor in the registry. `worktree_ids` has 1 to 20 ids. Each folder has `worktree_id`, `branch`, `head`, `task_ids`, `reason` (null when nothing keeps it), `holds` (`all`, `automatic` or null), `details` and `partly_removed`, true for a removal that was cut off. With `ignored_files`, unless the removal was cut off, it also has `ignored_digest`, the value that a removal from the folder's own row takes for the files that lie there now (4.4.5), so that `ade` can print the whole command. A page ends after 20 folders or 10 s, whichever comes first; `next` is the cursor for `after`, or null. It takes one queue turn per folder and does not reconcile: where Git's list differs from the row, the folder is `not_checked`. A `failed` row is compared without branch and head, because reconciliation never renews them there: such a folder, one that is `partly_removed` (below) included, is judged by the branch and head that Git lists now. A paired device gets the same answer, because nothing is written. `last_pass` is the stored result, or null. Errors: `not_found`, `repository_identity_mismatch`, `unavailable`, `timeout`.

**`worktree.cleanup.log`** `{project_id, before?, limit?}` (limit 1 to 100, default 20) returns `{entries, next}`, newest first, from the finished receipts of `worktree.remove`: `op_id`, `at`, `path`, `branch`, `task_ids`, `by` (`automatic`, `owner`, `phone`, `role` with its key, or `cli` with the session), `outcome` (`removed`, `leftover` with `leftover_path`, or `failed` with the error's code) and `freed_bytes`. A receipt lasts 30 days (6.6), and so does its entry. Removals from a row and by a role are in it too. Why the other folders stayed is not history: the plan answers it as of now, and `last_pass.kept` has the counts of the last pass.

`freed_bytes` is measured after admission and before the last check, so that nothing slow stands between that check and Git: the disk blocks of the regular files below the folder, without following links and without files that have another name elsewhere, which a package store shares. It may take 10 s; then it is null and the entry has no size. It is an estimate, because a file system can share blocks between copies.

**`worktree.pin`** `{worktree_id, pinned}` returns `{worktree}`; by value; the owner and a paired phone only (`owner_only` for others). `Worktree.pinned_at` carries the time or null, and `worktree.updated` announces it. A pinned folder is kept by the list, the pass and `ade worktree cleanup`, and a role, session or `ade` caller that names it in a plain `worktree.remove` gets `worktree_kept` with `reason: "pinned"`. A connection without the feature gets the existing `worktree_locked` with `reason: "pinned"` instead: the pin holds there too. The last check reads the pin again for these callers as well. The person can still remove the folder from its own row. The pin follows the row when the folder moves (4.4.6) and goes with it. Main worktrees take no pin (`worktree_is_main`). It is not Git's own lock: Git does not call a locked worktree `prunable` when somebody deletes its folder by hand, and the whole project's list would fail from then on.

**A removal that was cut off.** Git deletes the files first and its own record last, so a power cut, a logout or the 120 s bound can leave a folder with part of its files. Settlement (4.4.5) marks it `failed` with `failure.details.finding: "partly_removed"` and with `branch`, `head`, `build_folders`, the paths of the ignored folders that the last check let go, and `made_at`, the folder's creation time or null, all of which the operation's plan recorded before Git started. The next `worktree.remove` of that row, from any caller, finishes it: when the folder is the recorded one (4.1) and Git's record passes the proof there, the core runs `git worktree repair <path>` if the folder's `.git` file is gone, and judges it by reading Git's list again, since the command exits 1 also when it mended the link; then `git checkout-index` for the files that `git ls-files --deleted` names, which puts them back and never overwrites a file that is there. The two commands are a Git step with an internal `worktree.mend` receipt, which no client sees, like that of `worktree.unlock` (4.4.6). If one of them may still run (4.4.8 rule 3), the removal is not admitted and fails with `git_failed` and `details.survivors: "possible"`; the row keeps its failure, because the finish needs what it records. Until the flag clears, also after a restart of the core, the row has the holder `possible_git_survivors`, so the list shows `may_be_in_use` and no removal starts the finish a second time beside the first: by the list it fails with `worktree_kept`, from the row with `worktree_has_survivors`. A folder whose `.git` file is gone and which has the recorded file id gets the same answers while the first removal itself may still run, before the rest of its identity is checked (4.4.5, step 2): nobody replaced it. One with another file id stays `worktree_identity_mismatch`. Then the next removal starts the finish again. Once the finish is done, every check runs from the start, before admission and as the last check, and judges the folder as any other one: by the ignore rules that are there now, with a missing tracked file as a change. The record serves these checks in two points. While branch and head are the recorded ones, rows 18 to 23 do not hold the finish, because the removal was already decided. A person may have decided it, so the pass also finishes one whose waiting time (`waiting`) is not over, that ADE did not make (`not_by_ade`), that no closed task names (`no_closed_task`), that differs from the record made at the close (`changed_since_close`, row 20), that is only pushed (`pushed_only`) or whose last removal failed (`removal_failed`). Unsaved work, holders, programs and agents that come back still keep it, since rows 1 to 17 apply. And a folder in `build_folders` that is still ignored needs no mark, because Git may have deleted it, `target/CACHEDIR.TAG` for example, and does not track it, so nothing puts it back. Someone's new file in the folder therefore still keeps it. So does a build folder that was ignored only by a `.gitignore` of its own, once Git deleted that file.

The plan writes nothing, so it judges such a folder before the finish, for the list and the pass alike. Rows 1 to 17 apply, with two differences. Tracked files that are missing are Git's work and do not count for `uncommitted`, while a modified or untracked file does. And while a tracked `.gitignore` is missing, ignored files show as untracked: the ones in `build_folders` still count as ignored, because the finish brings the rules back, and any other one keeps the folder. With no tracked `.gitignore` missing, every untracked file keeps it, so the list offers no folder that the finish would then refuse for a rule that is gone for good. Rows 18 to 23 do not apply while branch and head are the recorded ones, because the removal was already decided; after a new commit or another branch they apply again. So something new keeps it, such as a file, a commit, a terminal or a pin; otherwise the list offers it ticked and an automatic pass finishes it. One thing that is not new keeps it too: an ignored file outside `build_folders` that the person had agreed to in the folder's own row, which has to be agreed to there again. A new file is better moved elsewhere than committed, since a commit there could record Git's deletions. Where the `.git` file is gone, the judgement reads the folder through Git's own record of it (`git --git-dir=<record> --work-tree=<path>`, with `GIT_OPTIONAL_LOCKS=0`), so the plan still writes nothing.

| Protective measure | Ordinary event |
| --- | --- |
| Checks repeated in the queue, branch and head compared | an agent or the person goes on working in the folder while the list is open |
| Working directories of other programs | a dev server or an editor was started in the folder from the person's own terminal; an agent changed into another task's folder |
| A mark beside or inside each build folder | a person keeps their own files in an ignored folder that happens to be called `build` |
| The receipt's head compared with the folder's | an agent commits once more after its task was merged |
| Working directories asked for again right before Git starts | measuring a large folder takes up to 10 s, and the person opens a terminal in it meanwhile |
| Mode, days and pin read again right before Git starts | the person sees folders going and switches the automatic mode off, or pins one |
| `will_resume` | after a restart of the computer the agents are not back yet and every folder looks free |
| Env and key names | a build copies `.env` into `dist` |
| One queue turn per folder, 10 minutes after a start | many old folders on a slow disk |
| `partly_removed` | the computer is switched off during the daily pass |

Not covered: a file written, or a program started in the folder, in the moment between the last check and Git's own walk (4.4.5), since nothing outside ADE can be held back; and a program without a working directory in the folder that only opens files there.

#### 4.4.10 Changes that are not in Git yet

Feature `worktree_changes` (2.7), operation `worktree.changes`, a read. It shows what an agent has changed in a folder since the folder's last commit. `task.diff` (tasks.md 1.3) cannot carry this: it compares two commits that a review and a line comment refer to, it needs a task, and it refuses a task without a commit, which is the usual state while an agent works. The shape of a file and its lines, the parser and the limits of `task.diff` are used again.

**Request and answer.** `{worktree_id}` returns `{worktree_id, project_id, branch, head, merging, read_at, files, total, truncated}`. Any registered folder in state `ready` can be read, the main one included, with or without a task. `head` is the commit compared with, null before the first one (the comparison is then with Git's empty tree); `branch` is null when detached. `merging` is true while Git has a `MERGE_HEAD` there. Event: an agent resolves a conflict with main, and the list is full of other people's files. `total` is the number of changed files, also of those not listed, or null when they were too many to count.

Each file has the six fields of `TaskDiffFile` and two more: `omitted`, why there is no content (below), or null, and `count`, only for a new folder shown as one row.

**What is compared.**

- Tracked files: the last commit with the files on disk. Staged and not staged changes are one list, since neither is saved and staging is only a step in the agent's work. A change that was staged and then undone on disk is no change. A file that was only touched is none either.
- New files that Git does not ignore have `status: "added"`, like staged new ones. Ignored files and ADE's `.adehq/` are left out, also from `total`.
- Renames are found among tracked and staged files, with the limits of `task.diff`. A file moved without `git mv` is one deleted and one added file, as in `git status`.
- A file in conflict is `modified` and has Git's conflict marks in its text.
- A deleted file has its old lines. A binary file has `binary: true` and no lines. Git also calls a tracked file over 4 MiB binary. Of a new file the core reads no more than the limit per file, whatever its size, and calls it binary when its first 8,000 bytes hold a NUL.
- A link is never followed. Its content is the path it points to, one line.

**Content that is not shown.** The row stays, with its path and status, `lines` empty and `omitted` set:

| `omitted` | When |
| --- | --- |
| `key_name` | any part of the old or the new path is an env or key name of 4.4.9, compared without case. It holds for tracked, new and deleted files. The core drops such lines while it reads Git's answer, and does not open such a new file. |
| `outside` | the canonical path of a new file is not inside the folder. Event: a Windows junction, which Git walks like a folder. |
| `repository` | a new folder that is a Git repository of its own. Event: an agent clones a library to read it. |
| `folder` | a new folder with more than 64 new files; `count` is their number, or null when unknown. Event: `npm install` in a project without a `.gitignore`. The agent's other new files stay visible. |
| `unreadable` | the file cannot be opened: no permission, or another program holds it on Windows. |

The path of a `repository` or `folder` row ends with a slash. The rule for `key_name` knows names only. A key in a file with another name is shown, as it is in the folder itself.

**Limits.** What is left out sets `truncated` on the file and on the answer.

| Limit | Value | Reason |
| --- | --- | --- |
| Rows | 128, tracked files first | as `task.diff`; a mass of new files cannot push out the changes |
| Text in one answer | 8,192 lines, 384 KiB; 8 KiB a line | as `task.diff`: fits the 4 MiB frame, also on a phone |
| Text of one file | 2,048 lines, 96 KiB | a rewritten `package-lock.json` comes before `src/` and would use up the whole answer |
| Read from Git | 4 MiB of comparison, 4 MiB of new paths | as `task.diff`; past the second, `total` is null |
| Wait for the queue | 5 s | a running `worktree.create` may hold it for 120 s, and a person looking at a screen should not wait for that |
| Git and files together | 10 s | an agent's start waits behind this read and gives up after 60 s (4.4.7) |
| At once | 4, shared with `task.diff` | the same Git processes and the same disk |

**How it reads.** The core takes the project's queue (4.4.7), so ADE does not remove the folder meanwhile; on Windows an open file can make that removal fail half way. The agent's own Git knows nothing of the queue and never waits for this read. The core proves the folder by its recorded paths and Git's record, as `task.diff` does, without writing to the registry. A paired device therefore gets the same answer.

It copies the folder's index to a private file in ADE's runtime folder, and every command reads that copy through `GIT_INDEX_FILE`: `git diff` against the pinned commit, `git status --untracked-files=normal` for new files and whole new folders, and `git ls-files --others --exclude-standard` for the files in them. Two reasons, both seen with Git 2.56.1: `git diff` rewrites the index in place even with `GIT_OPTIONAL_LOCKS=0`, while its plumbing form, which does not, lists files that were only touched and gives them no text, so names and texts no longer pair. The copy also keeps a file from being both tracked and new when the agent runs `git add` between two commands. It is deleted after the answer, and leftovers at the core's start.

The owner's Git configuration applies, unlike in `task.diff`: without it Git LFS files and Windows line ends would show as changed. So clean filters can run, as they do in every `git status` (4.4.3); external diff programs and text converters are switched off. Two traces in `.git` stay, the same as after a `git status` there: a clean filter such as Git LFS can store the object of a changed file under `.git/lfs`, and with a split index Git renews the time of its shared file, not its content. File contents and paths are never logged or stored.

**While the agent works.** The core takes no lock and does not ask the agent to pause. The answer is a look at `read_at`, not a snapshot: files are read one after another, and a file written at that moment may show a half-written state. A new file that is gone when its turn comes is left out. After reading, the core compares commit and branch with those at the start. If they moved, it answers `conflict` with `reason: "changed"`, and the client asks once more by itself. A commit between two looks needs no rule: the next answer has another `head` and no longer lists what was saved. Nothing announces a changed file, so the client reads on opening, on choosing a folder and on request, and shows `read_at`; it does not poll.

A folder in another state is `conflict` with its `state`. One that disappears during the read, deleted by hand for example, is `conflict` with `state: "missing"`; the registry learns it at the next reconciliation.

This answer is never a subject of review: its lines take no comments, and it does not count as an inspection of the task (tasks.md 5).

**Who may read.** The local owner and a paired phone. `pm`, `lead` and `duty` in their project, and `ade` without a session everywhere, as for `task.diff`. `worker`, `reviewer` and `agent` only the folder their own role works in; another one is `permission_denied`, `outside_scope`. This is narrower than `task.diff`, because that shows what was handed in. Event: a reviewer reads the author's unfinished next step and judges it in place of the commit.

Errors: `not_found`, `conflict`, `path_unsupported`, `path_too_long`, `unavailable`, `git_failed`, `timeout` (`what: "repo_queue"` or `"git"`), `too_many_requests`. Events: none. Store: nothing.

**Systems.** Linux and macOS read alike. On Windows links may be plain files that hold the path (`core.symlinks`), so they show as text, and junctions are covered by `outside`. The core opens files so that the agent can still rename or delete them.

| Protective measure | Ordinary event |
| --- | --- |
| Private copy of the index | the agent runs `git add` while the person looks, and Git finds `index.lock` |
| `key_name` | an agent writes `.env`; its content would go to the phone, or through a lead's request to a model |
| `outside` | a junction to a shared folder of pictures |
| One row for a big new folder, limit per file | `npm install` |
| Commit compared again after reading | the agent commits at that moment |

#### 4.4.11 Commits that are not handed in yet

Feature `worktree_commits` (2.7), operation `worktree.commits`, a read. It shows, as one comparison, what the commits in a folder have changed since the last point that a person can already see elsewhere. Event: an agent commits and goes on working. The change leaves the answer of 4.4.10, and `task.diff` (tasks.md 1.3) does not have it before the task is handed in, so the screen is empty while the work goes on. The shape of a file, the rule for hidden content, the limits and the proof of the folder are those of 4.4.10. The comparison itself is made as for `task.diff`, because only committed trees take part.

**Request and answer.** `{worktree_id}` returns `{worktree_id, project_id, branch, head, target, base, since, includes_handed_in, commits, read_at, files, total, truncated}`. Any registered folder in state `ready` can be read, the main one included, with or without a task.

- `head` is the folder's last commit, null before the first one; `branch` is null when detached.
- `base` is the commit that the comparison starts from, `since` says what that commit is (below), and `commits` is the number of commits from `base` to `head`, merges included.
- `target` is the short name of the branch that the project's tasks go to, such as `main`; `origin/main` when the folder itself is on that branch.
- `files`, `total` and `truncated` are as in 4.4.10. Of the values of `omitted` only `key_name` occurs, and `count` is always null.

**What the commits are compared with.** One rule: `base` is the merge base of `head` with all known points taken together. `git merge-base --all <head> <point>...` treats the points as one hypothetical merge ([git merge-base](https://git-scm.com/docs/git-merge-base), "Discussion") and so answers with the common commit that is nearest to `head`. A point need not be an ancestor of `head`. The points:

| Point | Where it is recorded | Event |
| --- | --- | --- |
| The target branch, twice: the local `refs/heads/<branch>` and `refs/remotes/<remote>/<branch>` as last fetched | `target` of the project's task policy (tasks.md 5.6). When none is stored, the defaults of that table, which this read does not store. The local ref is left out when the folder has this branch checked out. | a team branches from `origin/main` and nobody updates the local one; a lead merges locally and pushes later |
| The commit the folder was made from | `base_commit` of the row (4.4) | a folder made from an integration branch that is not in the target yet: its commits are other people's |
| What was handed in from this folder | `head` of the tasks that name the folder, open or closed, the 32 that changed last | an agent fixes what a review found; a squash merge, after which the branch's own commits never get into the target |
| What the folder's work builds on | `head` of the task in `stacked_on` of an open task that names the folder | a second task starts on the branch of the first |

A ref that does not exist is no point, and neither is a commit that Git no longer has (`git rev-list --no-walk --ignore-missing` leaves it out). The answer of `merge-base` decides:

| Answer | `base` | `since` |
| --- | --- | --- |
| One commit | that commit | `handed_in` when it was handed in from this folder (the third row above), else `branch` |
| Several, none nearer than the others | the merge base with the target's refs alone; when there is none, the first commit that Git named | `branch` |
| None, or there is no point | the first parent of `head`, so the last commit is shown alone and `commits` is 1; for the first commit of a history `base` is null and the comparison is with Git's empty tree | `last_commit` |
| `head` is null, so nothing was asked | null; `commits` is 0 and `files` is empty | null |

Event for several: an agent merges the target into its branch after the hand-in. A comparison from the handed-in commit would be full of the target's changes; from the target's side it has none of them, but it repeats what was handed in. `includes_handed_in` says so: it is true when Git named several commits and one of them is the `head` of an open task that names the folder, and false in every other case.

When `base` equals `head`, nothing is new and `files` is empty. With `since: "handed_in"` everything committed is handed in.

The rule case by case:

| Case | The comparison starts at |
| --- | --- |
| A task, or a folder without one, on a branch of its own | where the branch left the target, or the commit the folder was made from, whichever is nearer |
| A task that builds on another | the lower task's commit, also after that task was merged by squash |
| Commits after a hand-in | the handed-in commit |
| The main folder on the target branch | the target's remote ref as last fetched, so the commits that were not pushed are shown; without a remote the last commit alone |
| The main folder on another branch | where that branch left the target |
| The target was merged into the branch | the target's commit that was merged, so its changes are not shown |
| The target was rewritten, or a point is gone | the other points decide; a folder that ADE made still has the commit it was made from |
| Detached | the same rule, since it asks for `head` and not for the branch |
| No commit yet | nothing; 4.4.10 has all files |

Where the picture is wrong, and accepted:

| Situation | What is shown |
| --- | --- |
| A branch other than the target was merged in, and no `stacked_on` names it; or the target was pulled by its address, so no ref here has it | the other branch's changes too, as `task.diff` would show them |
| The folder was made from an integration branch, and then the target was merged in | the integration branch's changes too |
| The branch was rebased after the hand-in | all its commits, with `includes_handed_in: false`: the handed-in commit is no longer in its history |
| The folder was made for an existing branch, for example again after a removal | only the commits since then, because `base_commit` is the branch's tip at that moment |
| A second task goes on in the folder, and the first was not merged | only what came after the first one's hand-in |
| A folder without a task was merged by squash on the server | its commits, as if they were not in the target |
| The target was rewritten, and ADE did not make the folder | also the commits that the target dropped |
| A rebase is under way or stopped at a conflict | only the commits that were already moved |
| A change was committed and taken back by a later commit | nothing of it; `commits` still counts both |

`base` can be nearer to `head` than the one of tasks.md 1.3, so after the hand-in `task.diff` may show more than was listed here before. `task.diff`, its base and its refusals stay as they are.

**How it reads.** The core takes the project's queue, proves the folder and pins commit and branch as in 4.4.10. The comparison is `git diff-tree` with the options and the environment of `task.diff`: no owner configuration, no filter, no text converter, no fetch. The reads before it have the same environment and the same deadline. The index and the files in the folder are not looked at, so unsaved changes and a merge that is under way play no part, and nothing is written. After reading, the core compares commit and branch with those at the start and answers `conflict` with `reason: "changed"` when they moved; the client asks once more by itself. A target that moves meanwhile is no reason to refuse, because the answer names its `base`.

**Content that is not shown.** `key_name` holds for committed files as well: the row stays, the lines do not. Event: an agent commits `.env`. The person sees that it was committed, and the content goes neither to the phone nor through a lead's request to a model. After the hand-in `task.diff` shows such a file in full, since a reviewer has to see a key that got into a commit.

**Limits.** All those of 4.4.10 that concern Git: 128 files, 8,192 lines and 384 KiB in one answer, 8 KiB a line, 2,048 lines and 96 KiB of one file, 4 MiB of comparison; 5 s for the queue; 10 s for the reads together; four reads at once, shared with `task.diff` and `worktree.changes`. When the list of files alone passes the 4 MiB, `total` is null. Files come in the order of their paths, as in `task.diff`. A new folder with many files is not made one row here: that `node_modules` was committed is what the person has to see, and `total` says how many files there are.

**On one screen with 4.4.10.** The client asks for the unsaved changes first and for the commits after that answer, never for both at once. Sent together, the second would wait in the queue behind the first, which may take twice the time that a wait may last, and a window and a phone would use up the four places between them. The order matters too: a commit made between the two reads is then shown twice for a moment, and never missing from both. When the two answers name another `head`, the client reads the older one again, once. Like 4.4.10 this is read on opening, on choosing a folder and on request, without polling.

This answer is never a subject of review: its lines take no comments, its `base` and `head` are for display, and it does not count as an inspection of the task (tasks.md 5).

**Who may read.** The same callers in the same scopes as `worktree.changes`, for the same reason: this is work that was not handed in.

Errors: those of `worktree.changes`, with the same details. Events: none. Store: nothing.

| Protective measure | Ordinary event |
| --- | --- |
| The target decides when there are several bases | the agent merges `main` into its branch after a hand-in |
| Commits that Git no longer has are left out | the branch a folder was made from was rewritten and Git cleaned up; `merge-base` fails for the whole list when one commit is unknown |
| `key_name` | an agent commits `.env` |
| One read after the other | the tab is open in the window and on the phone |
| Commit compared again after reading | the agent commits at that moment |

### 4.5 Terminals family (`terminals.schema.json`)

With the agents feature, a plain terminal can include `hand_session` while a supported client runs in its foreground. Its optional fields are `client`, `model`, `effort`, `account_id` (with the accounts feature), and `transcript_path`. The core matches a session file to the client's working directory and launch time and omits the transcript when more than one file matches. `dialogue.read` takes the terminal ID and reads the matched file on the core. Terminal updates carry changes to the facts, and `terminal.dialogue_updated` carries changes to the file length.

#### 4.5.1 The terminal

`Terminal`: `id`, `project_id` and `worktree_id` (the project and the most specific worktree whose canonical path contains the canonical cwd; null outside projects), `cwd`, `shell` (`program`, `args`), `title`, `title_user`, `title_program` (the last OSC 0 or 2 title from the program), `size` (`cols`, `rows`), `state` (`starting`, `running`, `exited`, `lost`, `closed`), `generation`, `process` (the current generation's `ProcessIdentity` or null), `exit` (or null), `survivors` (`none` or `possible`, 4.5.10), `output_epoch`, `seq_head`, `attached` (number of attachments), `position` (tab order), `created_at`. `title` is `title_user`, else `title_program`, else the shell's name and the cwd's base name.

For a Quick session, `project_id` is the built-in space and `worktree_id` is null, including for a cwd inside a registered checkout. These fields determine terminal list, event and access scope. Canonical cwd still determines the repository queue and holders (4.4.5 and 4.4.7). An explicit stopped attach into a project changes attribution for future generations under [the Quick sessions move rules](quick-sessions.md#5-move-to-a-project-and-send-from-news).

`exit` is `{status, reason, forced, at}`: `status` is the `ExitStatus` of 4.1; `reason` is `exited` (the program ended by itself), `closed` (`terminal.close`), `core_stop`, `core_crash`, `reboot` or `spawn_failed`; `forced` is true when the platform had to kill after the grace time (`StopReport::forced`).

Defaults: size 100 x 30, bounds 2-500 columns and 1-500 rows; `stop_grace_ms` 3,000, at most 10,000.

#### 4.5.2 `terminal.list`

`{project_id?, include_closed?}` returns `{terminals}`. Errors: `not_found`. Events: none.

The owner or paired phone can include `adoption: {terminal_id, expect_generation}` with `project_id` to preview turning a live plain terminal into a role. The response adds `adoption: {client, account_id, session_id}`. The preview performs no stop or launch. Its selection and refusal rules are in [adapters.md §9](adapters.md#adding-a-role-from-the-project).

#### 4.5.3 `terminal.create` (`op_id`)

`{cwd, shell?, env?, size?, title?, accounts?}` returns `{terminal}`. The optional `accounts` bindings require the `accounts` feature and follow [accounts.md 3.3](accounts.md#33-ades-shell-tabs).

- `cwd` is `{kind: "worktree", worktree_id}`, `{kind: "project", project_id}` (its main worktree) or `{kind: "path", path}`. It must be an existing directory (`cwd_invalid`); the path rules of 4.1 apply.
- `shell` absent: `Shells::default_shell()`, program and arguments. `shell.program` given: it must exist (`shell_not_found`), and the arguments are `shell.args` or none. `shell.args` without `shell.program` is refused by the schema.
- `env`: up to 64 `{name, value}` pairs. Names match `^[A-Za-z_][A-Za-z0-9_]{0,127}$`, do not start with `ADE_` in any letter case, and are unique ignoring case (`invalid_argument`). The prefix check is `Environment::is_reserved`, which refuses `ADE_` in any letter case on every OS (platform.md 1.3), so one request means the same everywhere. The child's environment, built anew for each start, is `Shells::base_environment(false).env`, which already carries the locale fallback (platform.md 5.4), so Git and agents started through `spawn_piped` get it too, and which on Windows is a fresh user profile block (platform.md 5.3); then `TERM`, `COLORTERM` and `TERM_PROGRAM` with platform.md 5.4's values, which the core sets and `base_environment` does not; then ADE's own `ADE_*` variables; then `env`, merged with `Environment::set`. Values are never stored, logged or returned; names are stored.

Order:

1. The checks above.
2. With a cwd inside a worktree, enter the project's queue (4.4.7).
3. Admission: one transaction commits the operation, the terminal row (`starting`, generation 1) and the generation row (`spawning`, no process, with the unit kind of 4.5.10).
4. Leave the queue.
5. `PtySystem::spawn(spec, size, sink)` with a new sink for this generation (5.1). The sink exists before the call, so output and end of output that arrive before step 6 are handled as usual.
6. One transaction: the generation's `ProcessIdentity` and `RecordedTree`, terminal `running`, operation `succeeded`. Publish.

The terminal's supervisor task, which waits for the process to exit, starts only after step 6 has committed, so a child that exits at once is still recorded before its exit (4.5.10). A spawn failure ends the generation with `spawn_failed` and the terminal as `exited`, and fails the operation with `spawn_failed` (admitted), in one transaction.

Errors: `not_found`, `cwd_invalid`, `path_unsupported`, `path_too_long`, `shell_not_found`, `conflict` (worktree not `ready`), `spawn_failed`, `timeout` (`what: "spawn"`), `unavailable` (`shell`). Events: `terminal.added`, `terminal.updated` (`running` or `exited`), `operation.updated`.

`session.new` reuses this admission and spawn sequence for Quick session shells. Quick session agents use the same separation through the adapter launch path. Location lookup considers only repository rows and uses the most specific matching worktree for its `ready` check and repository queue. In that queue, commit the terminal in `starting` with the space's ID and null `worktree_id`. Reapply the same rule on `session.resume` and in-space relaunch. Removal checks the cwd of starting and running terminals and the recorded cwd of generations with possible survivors, regardless of the terminal's assigned project.

#### 4.5.4 `terminal.attach` and `terminal.detach`

**`terminal.attach`** `{terminal_id, mode?, resume?, window_bytes?}` returns `{stream, mode, mode_used, generation, state, size, size_owner, history_lines, output_epoch, seq_head}`. `size_owner` is true when this attachment owns the terminal's size (4.5.6). It is sent only to a connection that negotiated the feature `size-owner` (2.7); a client without it reads absent as true, as it was under last writer wins. `history_lines` is the terminal history of 5.1: the lines of scrollback the core keeps for this terminal and the most a snapshot carries. The view sets its own scrollback to it before it writes any frame of the attachment, so the window keeps exactly the history the core keeps (ADE-39). A core of an older build does not send it, and the view then keeps its terminal's default scrollback; a client that does not know the field ignores it. `mode` is `control` (may send input, resize and signals; the desktop default) or `view` (the phone default, 3.3). `mode_used` is `replay` or `snapshot`, and the stream frames of section 5 follow the response. Attaching to an `exited` or `lost` terminal gives its last screen while this core instance still has it, else an empty snapshot. Errors: `not_found`, `conflict` (`closed`), `permission_denied` (a phone `control` attachment without `terminal.input`). Events: `terminal.updated` (`attached`).

**`terminal.detach`** `{stream}` returns `{stream}`. After its `res` no frame for that stream follows. Errors: `stream_not_found`. Events: `terminal.updated` (`attached`).

#### 4.5.5 `terminal.input`

`{stream, expect_generation, data}` returns `{written}`. `stream` is a `control` attachment of this connection (`stream_not_found`, `stream_view_only`), the generation is current (`generation_mismatch`) and running (`terminal_not_running`). `data` is base64, 1 to 65,536 bytes decoded.

The core first reserves room for the bytes in the terminal's writer queue (5.4): if the queue would exceed `input_queue_bytes` the answer is `input_busy`, nothing is written and nothing else happens, the size owner included. Only a request the queue admits claims the terminal's size for the attachment, and the claimant's wanted size is applied before the bytes are queued (4.5.6). The request is then one item in the writer queue. The writer passes the item to `PtyInput::write(bytes, wait)`, which writes a prefix and returns its length (platform.md 1.4), until every byte is written; then the response is `{written}`. If writing stops after part of the item was written, the response is `pty_io`, `terminal_not_running` (the generation ended; the platform's `Closed`) or `timeout` (`what: "input"`: 5 s in which `write` accepted nothing, and the rest of the item is dropped), each with `details.written`. On Windows a write cut at its deadline whose outcome the OS has not reported within 100 ms gives `InputUnsettled { len }` (platform.md 1.4.3), and the terminal's input is over for good: the item fails with `pty_io` with `details.written` (the bytes known written) and `details.unsettled` (`len`, bytes that may or may not have reached the child), pending items fail with `pty_io` and their counts, and the core closes the terminal by 4.5.9. A later `Settled::Input { written }` from the sink is logged with the terminal; a response already sent does not change. Input is at most once (2.8). Events: an input that claims the size causes `stream.size_owner` to the two attachments whose answer changed, and `stream.resized` and `terminal.updated` when the claimant's wanted size differs from the PTY's (4.5.6, 5.3).

#### 4.5.6 `terminal.resize`

`{stream, expect_generation, cols, rows, claim?}` returns `{size}`. Needs a `control` attachment. One terminal has at most one size owner, and only the owner's size reaches the PTY (open choice O8).

- Ownership. The size owner is a `control` attachment, never a `view`. The first `control` attachment of a terminal that has no owner becomes the owner when it attaches. After that the owner changes only when (a) the owner detaches or its connection closes, (b) another `control` attachment claims the size, or (c) a phone comes back through the relay: when its new connection attaches to a terminal whose owner is a connection it replaced (4.8), it takes the size over in the same step, and no other attachment has it in between. An attachment claims it with `terminal.resize` and `claim: true`, or by a `terminal.input` the writer queue admits (4.5.5), so the device a person types on wins. A client sends `claim: true` when the person taps, clicks or focuses its terminal. Apart from (c), attaching and reconnecting never claim: a view that merely appears does not take the size from the device in use. Claiming is idempotent for the owner.
- Wanted size. Every `control` attachment's `terminal.resize` stores `(cols, rows)` as that attachment's wanted size, owner or not. A call from a non-owner without `claim` does nothing else: it returns `{size}` with the terminal's current size, and no `stream.resized` follows.
- Applying. A claim makes the attachment the owner and applies its wanted size at once, before the claiming input is queued. With no wanted size yet, or one equal to the current size, the PTY is untouched. When the owner detaches or its connection closes, ownership passes to the remaining `control` attachment that attached, claimed, sent input or resized most recently and is eligible, and that attachment's wanted size is applied at once. The owner's slot is never empty while an eligible `control` attachment exists: the departure and the choice of the successor are one step for an attach or a detach, and the choice is made even when no process runs, between two generations. An attachment is not eligible when its connection is closing or its device is revoked (the fence, 4.7); the next most recent one is taken. The choice is judged again when the size is applied: a successor that has left or become ineligible by then is replaced by the next eligible one. A choice is installed only if the owner slot is unchanged since the snapshot it was made from: a claim or a departure committed in between wins and the choice is dropped. The size is applied through the successor's own fence pass, so a device revoked after the choice still changes nothing. With none left there is no owner and the PTY keeps its size; the next `control` attachment becomes the owner. A new generation of the terminal is spawned at the size its owner wants, and the respawn result reports that size; the owner is chosen first, as above, when none is set.
- Owner events. Stream numbers belong to one connection, so the owner is not a field of `Terminal`; the core tells each attachment itself: `size_owner` in the attach result, then `stream.size_owner {owner}` (5.3) to every attachment whose answer changed. Both go only to connections that negotiated the feature `size-owner` (2.7), which the desktop window and the phone interface offer; a client of an older build sees neither and keeps working, though the size it asks for reaches the PTY only while it owns it.
- Order. For one terminal the ownership check, the comparison with the size the PTY holds and the platform call run in one critical section. A request that waited behind another is judged after it: after a claim, a resize of the former owner that was waiting applies nothing, and a claim whose wanted size equals the PTY's size changes nothing, except while an earlier resize is unsettled (below): that one may still land, so the claim queues its wanted size behind it. Of two overlapping resizes the later owner's size is the one the PTY keeps.
- Fence. A claim or an input from a revoked device takes no effect: the fence of `device.revoke` (4.7) is passed before ownership changes or a size is applied, and the call fails as every fenced mutation does.

Applying a size: the core calls `PtyControl::resize`, which runs on the platform's control thread, bounded by 2 s, never on the reader path (platform.md 1.1 rule 3). On success the terminal's size changes, every attachment gets a `stream.resized` mark at the current `seq_head` (5.3), and `terminal.updated` is published. On `pty_io` the size stays as it was. On `timeout` (`what: "resize"`) the resize may still take effect. The platform later delivers exactly one `Settled::Resize { size, applied }` for that call through the generation's sink, and a later resize waits behind it, with only the newest pending size applied (platform.md 1.4.3). The published size stays the last confirmed one. The core takes as the terminal's size the newest size that returned Ok or settled with `applied: true`; when that differs from the published size, it publishes it with a `stream.resized` mark at the `seq_head` where the settlement arrived. So views only ever get sizes the OS accepted.

A view that is not the size owner draws the PTY's size from `stream.resized` and does not fit the PTY to its own box. When its box is smaller than that grid in width or height it shrinks its font to fit, down to a minimum, and scrolls the rest; when it is larger the rest of the box stays empty and clean. Errors: `stream_not_found`, `stream_view_only`, `generation_mismatch`, `terminal_not_running`, `pty_io`, `timeout`.

#### 4.5.7 `terminal.signal`

`{stream, expect_generation, signal}` returns `{}`. Needs a `control` attachment. S1 has `INT`, `TERM`, `HUP` and `KILL` only (lead decision 5); `QUIT`, `TSTP` and `CONT` are left out, and the enum can grow. Their platform calls (platform.md 1.6):

- `INT`: `PtyControl::interrupt_foreground()`, to the terminal's foreground process group. `Delivery::Sent` means the OS delivered `SIGINT`. `Delivery::AsInput(b)` (Windows, `0x03`) means the core writes that byte through the terminal's writer with reply priority (5.4); a program that turned processed input off reads it as a byte. No foreground group: `unsupported`.
- `HUP`: `ProcessTree::signal(Hangup)`. On Windows this closes the pseudoconsole, so the terminal ends.
- `TERM`: `ProcessTree::signal(Terminate)`. On Windows: `unsupported`; use `HUP` or `KILL`.
- `KILL`: `ProcessTree::signal(Kill)`, which kills the whole containment unit.

A signal the platform cannot deliver gives `unsupported` with `what: "signal"`. Errors: `stream_not_found`, `stream_view_only`, `generation_mismatch`, `terminal_not_running`, `unsupported`, `os_error`. Events: `terminal.updated` and `terminal.exited` when the process ends.

#### 4.5.8 `terminal.rename`

`{terminal_id, title}` returns `{terminal}`. `title` is 1 to 200 characters, or null to go back to the program's title. Errors: `not_found`, `conflict` (`closed`). Events: `terminal.updated`.

#### 4.5.9 `terminal.close` (`op_id`)

`{terminal_id, expect_generation?, grace_ms?}` returns `{terminal, outcome}`; the terminal is `closed`. `outcome` is `graceful`, `forced`, `already_exited` (it was `exited` or `lost`), `already_closed` (nothing changed), `ended_by_restart` (4.6) or `spawn_failed` (it was `starting` and the spawn failed). Before admission: the terminal exists (`not_found`) and `expect_generation`, when given, is current (`generation_mismatch`). Admission records the current generation in the plan. A `starting` terminal is closed after its spawn has an outcome, in the terminal's serial order.

The close procedure for a running generation, also used by the ordered stop (1.5) and after a root exit (4.5.10):

1. `PtyControl::close(grace)` with `grace` = `grace_ms` (default `stop_grace_ms`, at most 10,000). The platform runs its close sequence: hangup, up to `grace` for the root to exit, kill of the containment unit, drain of the output, then `PtyOutput::closed` (platform.md 1.4.3). It is bounded by `grace + 4 s` and returns a `StopReport { root, forced, unit }`.
2. The core calls `PtyControl::detach_output()` (the generation fence of 5.1), and `final_seq` is `seq_head` when it returns; normally `closed` has arrived by then. If `close` returned `Timeout` (state `Wedged`), the core does not wait longer: the status is what `ProcessTree::try_wait` has, else `{"kind": "unknown"}`, `forced` is true, survivors are `possible`, and `final_seq` is `seq_head` when `detach_output` returns. The platform finishes the sequence later on its own thread and drops what it still reads; the core logs that.
3. Survivors by the evidence rule of 4.5.10, from the `StopReport`.
4. One transaction: the generation ends (`reason: closed`, the status, `forced`), the terminal becomes `closed`, and the operation `succeeded`. Then `terminal.exited`, `terminal.removed`, `operation.updated`, and `stream.ended` with `reason: closed` to each attachment.

Closed terminals leave `terminal.list` unless `include_closed`. Errors: `not_found`, `generation_mismatch`. Events: as listed.

#### 4.5.10 Exit, draining and survivors

When the first process exits (the supervisor task sees it through `ProcessTree::wait`), the core waits up to 2 s for `PtyOutput::closed` and then reads `ProcessTree::unit()`. If output is still open, because descendants hold the terminal, or the unit does not prove empty (`UnitState::proves_empty()`), it runs steps 1 to 3 of the close procedure with `stop_grace_ms`, so the survivor evidence comes from that `StopReport`; otherwise it calls `detach_output`, and the `Empty` answer is the evidence. Then one transaction ends the generation (`reason: exited`, the first process's own status, which `StopReport::root` keeps, and `forced`) and marks the terminal `exited`, and `terminal.exited` carries `final_seq` as in 4.5.9. The core drops the generation's `PtyControl`. It keeps the `ProcessTree` while the generation is flagged from `Live` or `Unknown`, so that a later `unit()` can clear the flag (below), and drops it only once the flag clears, also when the terminal is closed meanwhile; dropping a tree repeats the kill of whatever is left (platform.md 1.1 rule 5, 1.5.1).

Survivors (lead decisions 8 and 16). Each generation stores the platform's `RecordedTree` (`tag` `<terminal id>:<generation>`, `containment`, `root`, `members`), taken with `ProcessTree::record()` at spawn, every 10 s while the terminal runs and at close; each refresh replaces the member list (platform.md 1.5.2). A generation's flag is `none` only on proof that nothing of it runs; `Containment::proves_completeness()` is true for a cgroup or a job and false for a session, so on Linux without a systemd user manager and on macOS ADE can rarely prove it, and the contract says so on the wire:

- When a generation ends while the core watches: `none` only when `UnitState::proves_empty()` holds for the state read after the stop (`StopReport::unit`, or `ProcessTree::unit()` after a root exit with output closed), which takes a cgroup or a job (platform.md 1.5.1, "Evidence"). Everything else is `possible`: session containment (`NoneFound`, `Found`) even when no descendant was ever seen, because a child can leave between two records; on macOS `SessionEmpty` (platform.md 1.5.1), because a process that left the session while no check saw it may still run; `Live`; `Unknown`; any error or timeout from `stop`, `close` or `unit`; and a close that timed out (`Wedged`).
- After a crash (1.7 step 4): `find_survivors` returns `Survivors { tag, exact, related, complete }` per record. `exact` processes match a recorded identity; `related` ones are tied to the record only by a session or terminal number that a crash may have freed for reuse, so they are evidence and are never killed. On Linux and Windows each `exact` process is killed with `kill_survivor` (`Killed`, `AlreadyGone` and `NotSameProcess` all count as done), and `find_survivors` is asked once more. On macOS the core never kills a survivor in S1: a pid can be reused between the check and the kill there (platform.md 1.5.2), so a macOS `exact` survivor stays evidence (lead decision 21). The generation is `none` only when the last answer is `complete` with no `exact` and no `related` process; otherwise it is `possible`. A generation whose tree was never recorded follows the next rule.
- Unrecorded launches (lead decision 16). Every spawn is committed before it happens: a generation in `spawning`, a Git step in its phase, each with its tag and the unit kind of the core instance that launches it. The unit kind is the `Containment` kind (`cgroup`, `job` or `session`) of the first tree that core instance spawned, or `unknown` before its first tree; every tree of one platform instance gets the same kind, and a launch that cannot be contained fails instead of falling back (platform.md 1.2, 1.5.1). Start-up reads Git's list (1.7 step 5) before it settles a Git step, so this instance's own kind is known by then. If the core dies after that commit and before it stores `record()`, the store looks the same whether the child never started or started and was not recorded. The unit kind decides, the same way for both: `job` is `none`, because the old core's job handles closed with it and "closing the last job object handle terminates all associated processes", with no breakaway allowed (platform.md 1.5.2); `cgroup` is `none` when this core instance's own kind is `cgroup` too, because it then runs in the systemd user unit, which systemd stopped, killing its processes, before starting it again (platform.md 1.5.2, 3.3); `session` and `unknown`, and `cgroup` while this instance's kind is unknown or `session`, are `possible`. R4 checks both outcomes.
- Clearing, with the evidence the platform can give for whose tree it is (lead decision 16). A tree this core instance started and still holds clears only when `ProcessTree::unit()` returns `Empty`: `find_survivors` leaves out units the running platform instance started (platform.md 1.5.2), so it is never asked about them. A record of an earlier core instance clears when `find_survivors` answers `complete` with no `exact` and no `related` process. A flag set by the unrecorded-launch rule clears when that rule gives `none` as this instance's kind becomes known. The core tries these at start-up, on each reconciliation of the project (4.4.6) and right before precondition 4 of `worktree.remove`. Any flag also clears on a proven reboot (1.6, lead decision 18); a `BootId::Unknown` never clears one. With session containment no answer is complete, so there only a proven reboot clears a flag.
- Evidence is kept: a flagged generation keeps its `ProcessTree` while the core holds one, and its row, tree record and flag stay in the store until the flag clears, whatever happens to its tab (6.6).
- On the wire: `Terminal.survivors` is `possible` when any of its generations is; `Worktree.holders` lists those generations and Git steps; `Project.summary.worktrees.possible_survivors` counts the worktrees concerned. The UI says that processes started from that terminal may still run and that ADE cannot see them.

#### 4.5.11 `terminal.respawn` (`op_id`)

`{terminal_id, expect_generation, env?, accounts?}` returns `{terminal}`. Only for `exited` or `lost` (`terminal_running`; `conflict` for `closed`). It starts generation n+1 with the same cwd, shell, size and title in the same tab, in the order of 4.5.3 (queue for a cwd in a worktree, admission with a `spawning` generation, spawn, record). Environment values are not stored, so `env` must be sent again if needed. Connections that negotiate `accounts` can replace the tab's bindings with `accounts`, or omit it to reuse them (accounts.md 3.3). Output positions continue, and a `stream.generation` mark sits at the new generation's first position (5.3). Errors: `not_found`, `terminal_running`, `conflict`, `generation_mismatch`, `cwd_invalid`, `shell_not_found`, `spawn_failed`, `timeout`. Events: `terminal.updated` (new generation, `running`), `operation.updated`.

`session.resume` uses this sequence for a Quick shell, including in the `closed` state after an explicit Finish. Only that owner-authorized operation may reopen a closed Quick shell. Emit `terminal.added` for its return to the tab list and advance the generation. After stop settlement, `survivors: possible` remains visible and shell respawn uses the ordinary checks. Retain the older generation's evidence under 4.5.10.

#### 4.5.12 `stream.ack`

`ntf` `{stream, snap, seq}`: section 5.3, including the acknowledgement of an empty snapshot. Never answered.

#### 4.5.13 Output actions

The agent terminal's Output actions panel inspects a bounded window of decoded xterm cells ending at the bottom of the current viewport. It joins soft-wrapped rows and offers prompt-shaped lines and visible fences as text. An OSC 8 link uses the target attached to its cells and shows the visible label separately. A snapshot that lost the OSC 8 association can still supply plain text. On repaint and scroll, a row keeps its copy field and status while its text and position still match a current action. A buffer switch, attach or resync discards the previous actions. Before acting on a terminal item the view checks that the item still occurs in that window. See [adapters.md 13.5](adapters.md#135-ui) for Dialogue extraction.

Copy and open are local to the device showing ADE. They send no request to the core and no `terminal.input`. The terminal view filters xterm focus reports even when the program enables them. The actions do not paste or append Enter. In the panel a path is copy-only, with its location suffix if present, and a web URL opens through its Open action ([platform.md 8](platform.md#8-webview-differences-the-ui-must-handle)). Links in the rows follow 4.5.15.

#### 4.5.14 `terminal.file`

Feature `terminal_files` (2.7), a read for the local owner. A paired phone, a role and `ade` cannot negotiate it. Event: an agent prints `src/app.ts:42` and the person wants to see that line in their editor.

`{terminal_id, path}` returns `{file}`: the canonical absolute path of the file, or null. `path` is the text as the program printed it, without the line and the column, which the caller keeps. The core does not read the file, so it cannot say whether the line exists.

1. A relative path is looked up in the terminal's own `cwd`. If there is no such file, it is looked up at the top of the checkout around that folder, because Git and the agents name files from there. No other checkout is tried: the same name there is another file. `~/` is the owner's home folder. An absolute path is taken as it is.
2. The path is resolved with `Paths::canonicalize`, so no symbolic link or junction is left in it. A network or device path is refused there before it is opened.
3. The result must be a regular file inside the project's own folder or inside a worktree of the project in state `ready`. A link inside the project that leads out of it is therefore outside. Event: a repository carries a link to a folder of the person's own, and a click would open a file that is not the project's.

Everything else is null: a missing file, a folder, a file elsewhere, a terminal without a project, a removed project. The answer does not say which, and the view keeps such a path copy-only. Errors: `not_found` and `conflict` (a closed terminal). Events: none.

#### 4.5.15 Links in the rows

The view finds addresses and paths in the rows with the detector of 4.5.13, over a soft wrap too, and takes OSC 8 links as they are. A hard line break in printed text leaves an address in pieces, as does history without wrap marks. When a printed address is in a filled row with no space after the address and the next hard row is indented and nonempty, the address may continue there. This includes punctuation at the margin that the detector strips from the address. A click on the marked piece offers the menu with the detected text and an explicit Open action. The view does not guess the rest of the address.

A path that the program itself broke is joined when a line goes to the last column of its row and the next line is indented, and so on over at most 10 lines, but only when `terminal.file` finds a file at the joined path. Event: Claude Code breaks a long path at the edge and indents the rest by two spaces, or by four in a list. The view asks before it marks the link, so the mark, the menu and the press have the same path on each of its rows. Without that answer, on another device too, the pieces stay separate text.

A plain click or Ctrl+click (⌘+click on a Mac) on an HTTP(S) address opens the browser, including while a program takes the mouse. When other words hide the target, the menu shows the whole address. The menu also offers Open and Copy. Opening follows [platform.md 8](platform.md#8-webview-differences-the-ui-must-handle).

| HTTP(S) address | Plain click or Ctrl (⌘ on a Mac) | Selection modifier | Ctrl+Shift (⇧⌘ on a Mac) |
| --- | --- | --- | --- |
| The program does not take the mouse | Opens the browser or shows the menu when the target needs review | Shift selects | The menu |
| The program takes the mouse | Opens the browser or shows the menu when the target needs review | Shift (⌥ on a Mac) opens the menu | xterm's usual handling |

- A click uses the primary button, comes up on the same address, and stays within 4 CSS pixels of its starting point on each axis, with or without mouse capture. ADE holds the down event when the program takes the mouse. When movement exceeds the threshold, ADE hands the original down to xterm before the move proceeds, and xterm handles the release. The program receives the mouse reports for a drag in its chosen mode. It receives no press, motion or release for a click ADE handles, so a program such as Codex cannot open a second browser tab for that click. Without capture, xterm handles ordinary text selection from the original down when movement exceeds the threshold. The second press of a double click follows xterm's usual behavior.
- The right button keeps xterm's copy and paste context menu behavior, including word selection on macOS. A program that takes the mouse can also receive right-button reports. The address tooltip names the primary click action and the menu shortcut where the primary click opens the browser.
- Without mouse capture, a plain click on a path or a non-HTTP(S) link opens its menu. Ctrl (⌘ on a Mac) tries to open it directly, with the menu as fallback. With mouse capture those presses go to the program and Shift (⌥ on a Mac) brings the menu. A path opens at the computer only, after `terminal.file` found it. On another device it is copy-only.
- A tap of a finger on an address opens the menu in every program and sends no tap to the program. A tap on a path stays with the program when it takes the mouse.

#### 4.5.16 `agent.question` and `agent.answer`

Feature `agent_answer` (2.7), for the owner's window and a paired phone. The core does not offer it to a role, a guest or `ade`, so both operations are `unknown_op` for them (2.6 step 2). A program in a role's tab that shows no proof is refused with `permission_denied` before that, as for every request (control.md 3.3). Event: an agent asks while its person is away from the computer, and a key pressed on the phone can answer another question than the one they read. An answer here names its question. Which questions have one, and what the page shows, is in [waiting.md 6](waiting.md#6-an-answer-from-the-page).

**`agent.question`** `{terminal_id}` returns `{question}`: the question that the tab's wait stands for, or null when it waits with none or the core cannot read it.

| Field | Meaning |
| --- | --- |
| `id` | the `id` of the tab's wait (waiting.md 1) |
| `kind` | `permission` or `question` |
| `tool` | what the client calls the thing it asks for, such as `shell`; absent for a question |
| `text` | what is asked, up to 16,384 bytes of UTF-8 |
| `cut` | `text` is only the start |
| `others` | how many more open requests a `reject` closes; 0 for a question |
| `choices` | what can be answered, at most 16 of `{id, label?, detail?}`; empty when this question is answered in the terminal only |

The choices of a permission are `once` and `reject`, without a label: the page has its own words for them. Those of a question carry the client's label and its explanation. The text can hold a command or a file's content, so it is in no event, no list and no log, and the core keeps it in memory until the question closes. `terminal.updated` comes when the question or `others` changes, and the page then reads again.

**`agent.answer`** `{terminal_id, id, choice}` returns `{}` once the client's own server has taken the answer. `choice` is the `id` of one of the choices. The operation is at most once and carries no `op_id`: the question's `id` is good for one answer.

1. The tab's question has this `id`, and no answer to it is on its way. Otherwise `conflict` with `reason: "question_answered"`, and nothing is sent. This is also the answer when the client's server says that the request is gone, because the person answered at the computer or the agent withdrew it. While an account move or a handover holds the tab, the refusal is that of `terminal.input`.
2. The question has this choice. Otherwise `invalid_argument`.
3. The core sends the answer to the client for this one request. It types nothing, so the terminal's size keeps its owner (4.5.6).
4. The question closes, the tab's wait ends or gives way to the next one, and the core reads the client again.

When the client's server does not answer within 4 s, the result is `timeout` with `what: "answer"` and `after_ms`, and the question stays as it was. The same answer can be sent again: the client takes one for each request. If the first did arrive, the second gets `question_answered`.

Errors: `not_found`, `terminal_not_running`, `conflict`, `invalid_argument`, `timeout`, and `internal` when the client's server refuses the answer for another reason. Events: `terminal.updated`.

#### 4.5.17 `attachment.put`

This operation stages files for the person's current draft (control 4.4 and 7.2). It uses the same protocol and dispatcher in the desktop bridge, LAN and relay. Only the existing local Owner principal (as for `terminal.file`) or an authenticated paired phone gets the feature and grant. Role peers and the shipped `ade` CLI receive an owner-only refusal. The client's name or a claimed gesture in the request cannot establish authority. Apply the current pairing/revocation fence and project grant before every action and through publication.

`begin` names the project, terminal, expected generation and surface (`terminal` or `dialogue`). The core resolves the live agent, its role or session, the surface and the actual checkout from that binding. The path is derived on the host. The upload ID binds the selection to the initiating connection, principal, checkout, terminal, generation and surface. Every later action rechecks the binding. A view-only Terminal stream cannot insert input. Reconnects, even from the same device, start a new upload only on the person's retry. A generation change requires the person to attach again.

| Action | Arguments in addition to `action` | Result |
| --- | --- | --- |
| `begin` | `project_id, terminal_id, expect_generation, surface, files` (ordered `{name, size}` entries) | `{upload_id}` for the admitted selection. |
| `part` | `upload_id, index, offset, data` | `{next_offset}` after accepting the Base64 bytes for the zero-based file index. |
| `finish` | `upload_id, index` | `{file_id, name, size, media_type, path}` for that file, after publication. Only the initiating connection receives this receipt. |
| `cancel` | `upload_id, index?` | `{}`. With an index, cancel that file. Otherwise cancel the unfinished selection. |
| `insert` | `upload_id, index, stream, expect_generation, path_only?, explicit?` | `{written}` when the core's single terminal paste has settled. Use `path_only` for a literal text reference. Set `explicit` only for a fresh press on the insert action. |

**Bounds.** Up to eight files and 64 MiB of decoded data per selection. A picture is up to 10 MiB and any other file up to 32 MiB. These limits allow a group of photos or a document and bound temporary storage. Admit one unfinished selection per connection. Check the declared count, integer byte sizes and total at admission. Count actual decoded bytes and apply the picture limit when content identifies the file. Parts are contiguous from offset zero, with 1 to 1,048,576 decoded bytes per request within the negotiated frame limit, following the range shape of `proposal.media.read` (owner-pages.md). A full part is 1,398,104 Base64 bytes plus headers, within the 4 MiB frame limit. The page waits for the acknowledged offset before sending the next part of that file. Reject overlaps, gaps and excess bytes with `invalid_argument`. Finish only at the exact declared size. A zero-byte ordinary file has no parts. The display name is a single name of 1 to 255 UTF-8 bytes, with no separators or control characters. The page can replace separators and control characters before sending the display name and can keep the original label in the preview. The server never interprets it as a path.

**Storage.** Use the verified checkout's `.adehq/attachments/` for both staged and published files. Reuse the safe directory and Git ignore checks used for handover. Create `.adehq/.gitignore` with `*` where needed and leave existing rules intact. Check that staging and final paths are ignored and untracked. Refuse redirected directories and tracked destinations. Use owner-private staging, core-issued names, and atomic publication within the directory once the file is complete. Choose PNG, JPEG, WebP and GIF extensions by content. For other files, preserve a safe extension when available and store the bytes as supplied. No content scanning. No public URL, new file-serving route, event payload, relay file store or content in logs. Worktree clean-up does not count the directory as user work, and its contents do not block removal.

**Settlement.** Cancel, a failed transfer, revocation, disconnect, target invalidation and core restart discard unfinished data and invalidate the affected upload or file. On start-up reclaim abandoned partial files without following links. Serialize finish and cancel. A cancel that wins prevents publication. A finish that wins publishes one file, and repeated finish on the same live upload and index returns its receipt while that selection is retained and the binding remains valid. Retain at most the latest selection’s receipts on the connection. Completed files can already be referenced by a draft or a turn. Keep them until worktree removal, or for 30 days from publication in the main checkout. A lost reply or an uncertain input write never repeats an insertion. The page preserves existing draft text and references, shows the progress acknowledged by the core and gives a plain reason for a refusal. It retains the selected file in the open page on link loss so the person can press **Try again** without reopening the picker. That press restarts only files that still need transfer for the original eligible binding. It cannot claim an upload or draft from a replaced generation.

**Draft insertion.** Uploads and receipts alone cause no PTY input or model request. After a successful upload initiated by the person, the page may insert the reference once at the current cursor only while the same initiated draft is active, still editable and the client surface is qualified ([adapters 14](adapters.md#14-owner-attachments)). Use a path or file part derived from the receipt, with the qualified client syntax. Terminal insertion uses the existing authorized control stream and writer fence with the expected generation. While the terminal is detached, the page offers **Copy file path** for a published attachment in place of **Insert in the draft**. A known question, permission prompt, menu, shell, view-only stream or replaced generation refuses the paste. An otherwise ordinary running Codex draft can be idle or working. There is no new screen reader. For automatic insertion, the input queue checks that no submission has displaced the initiating draft. A fresh press uses the current draft and still checks the binding, editability and receipt. One write contains the bracketed paste and its trailing space, with no line end. If the person leaves the draft, offer **Insert in the draft** on return and require a fresh press. If the core cannot establish editable insertion, offer the path for the person's deliberate use. A receipt consumed by an accepted write cannot be used to try the write again. An upload adds and removes only its own preview row. The cancel/remove control is available until insertion. After an insertion in Terminal, dismiss the row and leave edits to the terminal's keys. An uncertain write is reported as such. The person can inspect the draft before choosing what to do.

#### 4.5.18 `agent.go_on`

Feature `letters_held` (2.7), for the owner's window and a paired phone. The core does not offer it to a role, a guest or `ade`, as `agent.answer`.

While another payer than the plan has come during an agent's work, or its client does not say who is signed in, letters and events wait there (accounts.md 1.7). The tab says so in the field `letters_held`: `{id, since, paid_elsewhere?, signed_out?}`. It comes with a change also while nothing waits yet, and for a silent client only once something waits. `paid_elsewhere` names what pays or hides who pays, and is absent for a silent client. `signed_out` is `nobody` or `expired` where the client did answer: nobody is signed in, or the sign-in has expired. It never comes with `paid_elsewhere`. `terminal.updated` comes when the field comes, changes or goes. Beside it `payer_unanswered` is the id of a silence that says nothing of a payer or of a missing sign-in, also while nothing waits: a person's answer names it (tasks.md 3.3).

An agent at rest whose `letters_held` has `paid_elsewhere` waits for the person's decision. Every place that names its state says «Ждёт» / "Waiting" in the warning colour, in place of «Свободен» and of work of its own that goes on. That work is not held: its end can begin a turn (accounts.md 1.7), so the line of the tab says that the agent may go on by itself. While it works, and while its client only does not say who is signed in, the state is the usual one.

**`agent.go_on`** `{terminal_id, id}` returns `{}`, and what waited comes now, each once and in order. `id` is that of the field which the person was shown.

1. The person's word is about this `id` already: `{}`, and nothing more happens. Event: the button is pressed twice.
2. The tab does not show this `id` any more, because another payer came or the plan pays again: `conflict` with `reason: "payer_changed"`, and nothing comes. Event: the person reads that a token pays, and a key takes its place before they press.
3. The field has `signed_out`: `conflict` with `reason: "signed_out"`, and nothing comes. A turn without a sign-in would fail and take the letter with it. Event: a page of an older version still offers the button.
4. Otherwise the letters and events go on in this session, until the word ends by accounts.md 1.7. The word is kept in memory with the running session.

It starts no agent, moves none and confirms no payment. Errors: `not_found`, `terminal_not_running`, `conflict`. Events: `terminal.updated`, and `mail.updated` for each letter that waited.

The line of the tab says why, and then that the letters and events wait:

| `letters_held` | Russian | English |
| --- | --- | --- |
| a key without a file or variable | «{Программа} сообщает о ключе API: работа может оплачиваться по нему, а не по подписке.» | "{Program} reports an API key: work may be billed to it, not to the subscription." |
| a key, or a command that gives one out, in the settings or the environment | «В настройках указан ключ API, работа может оплачиваться по нему, а не по подписке.» | "The settings name an API key: work may be billed to it, not to the subscription." |
| another payer without a file or variable | «Подписка не подтверждена: программа вошла по токену, и adehq не видит, кто за него платит.» | "The subscription is not confirmed: the program signed in with a token, and adehq cannot see who pays for it." |
| any other | the sentence of waiting.md 1 for that payer, up to who pays | the same |
| `signed_out: "nobody"` | «В аккаунт {Программа} никто не вошёл. Письма и события для агента ждут, пока вы не войдёте.» | "Nobody is signed in to the {Program} account. Letters and events for the agent wait until you sign in." |
| `signed_out: "expired"` | «Вход в аккаунт {Программа} истёк. Письма и события для агента ждут, пока вы не войдёте.» | "The sign-in to the {Program} account has expired. Letters and events for the agent wait until you sign in." |
| without both | «{Программа} не отвечает, кто вошёл в аккаунт. adehq спросит снова.» | "{Program} does not say who is signed in. adehq will ask again." |
| the end of each without `signed_out` | «Письма и события для агента ждут.» | "Letters and events for the agent are waiting." |
| after that, at rest with `paid_elsewhere` and a `background` of the kind `command` | «Фоновая команда агента ещё идёт, после неё он может продолжить сам.» | "The agent's background command is still running; it may go on by itself after it." |
| the same with a `background` of the kind `unknown` | «Фоновая работа агента ещё идёт, после неё он может продолжить сам.» | "The agent's background work is still running; it may go on by itself after it." |

Beside it stand «Всё равно продолжить» / "Go on anyway" and the tab's usual «Остановить» / "Stop". With `signed_out` «Войти в аккаунт» / "Sign in" stands in the place of the first and opens the account in the settings. One press answers for one payer: a key that is held down does not press again, and a press that began at one payer says nothing about the next.

### 4.6 Settling operations left running at start-up

| Operation | Settled as |
| --- | --- |
| `project.register`, `project.remove` | Their last transaction includes the effect, so a running row means nothing was applied: failed `interrupted`. |
| `worktree.create`, `worktree.remove` | By their tables (4.4.4, 4.4.5) in start-up step 5, only once their Git step's tree is proven ended (4.4.8). |
| `terminal.create`, `terminal.respawn` | A running row means the process was never recorded: the generation ends with `core_crash` and survivors by the unrecorded-launch rule of 4.5.10 (`possible` unless its unit kind proves the launch ended), the terminal becomes `lost`, the operation fails `interrupted` with `phase: "spawning"`. |
| `terminal.close` | Admission checked the terminal and recorded its generation, and the restart has ended that generation in any case: the terminal becomes `closed` and the operation `succeeded` with `outcome: ended_by_restart`. If the terminal's current generation is not the recorded one, failed `interrupted`. |

### 4.7 LAN family (`lan.schema.json`): ADE in a browser on the home network

The first cut of S7 (ADE-26). The owner accepted plain HTTP on the home network (decision 45) and asked for protection in proportion (decision 54): one-time codes with few attempts and hashed tokens, no TLS and no accounts in this cut.

**Settings and devices** live in `<state>/lan.json`, not in the store: `{"version": 1, "enabled", "port", "devices": [{"id", "name", "token_sha256", "paired_at", "last_seen_at"}]}`, times in Unix milliseconds. The devices paired through the relay are in `remote.json` (4.8), so this file keeps the form a core before 4.8 reads and writes. The core writes it whole (temporary file, owner-only before its first byte by `Paths::ensure_private_file` (platform.md 4.6), flush, rename, directory flush) before it answers a change. A missing file means off, port 8740, no devices. A file the core cannot read is left as it is and the defaults apply until the owner changes a setting, which overwrites it; the devices it held then pair again. Keeping it out of the store spares a store migration that an older core would refuse (6.4), and none of it shares a transaction with projects or terminals.

**The listener.** Off by default. While the switch is on, the core binds `<address>:<port>` on each candidate of `NetworkSource::lan_candidates` (platform.md 16) that is a private IPv4 address (RFC 1918: `10/8`, `172.16/12`, `192.168/16`), at most 16, sorted. It never binds loopback, link-local, carrier-grade NAT (`100.64/10`) or a public address; when no private address remains, the listener does not start. Every 30 s while the switch is on, the core retries a failed start and rebinds when the addresses changed (a new DHCP lease, another Wi-Fi network). Turning the switch off stops accepting, closes every LAN connection with `bye` `shutting_down`, and ends the code in force. The core's ordered stop (1.5) stops the listener first.

On the listener, `GET /core` is the protocol's WebSocket (2.3) with the schemes of 3.3, and every other `GET` or `HEAD` path serves the web interface embedded in the core at build time (`ui/dist`). `/` is `index.html` with `<meta name="ade-core" content="lan" />` added after `<head>`, which tells the interface to use the core over this listener. Files under `/assets/` carry their content hash in the name and are cacheable for a year; everything else is `no-cache`. Other methods get 405, unknown paths 404, a request head over 16 KiB or not complete within `hello_timeout_ms` is dropped, and every HTTP response closes its connection.

**`lan.status`** `{}` returns `{enabled, port, state, urls, failure, pairing}`. `state` is `off`, `listening` or `failed`; `urls` lists `http://<address>:<port>/` for each bound address while `listening`; `failure` is null or `no_private_address`, `port_in_use`, `unsupported` (an OS without an address source, platform.md 16) or `os_error`; `pairing` is the code in force or null, so every desktop window shows the same code. Events: none in this cut; the settings screen asks again every 2 s while it is open.

**`lan.configure`** `{enabled, port}` stores both, applies them at once and returns the new status. `port` is 1024 to 65535. A start that fails is reported in the status, not as an error, and retried every 30 s. Errors: `internal` when `lan.json` cannot be written, with nothing changed.

**`lan.pairing_code`** `{}` returns `{code, expires_at, attempts_left}`: six digits drawn uniformly from the OS generator, valid for 5 minutes and 5 attempts, good for one device. A new code replaces the one in force. Errors: `conflict` with `state` `off` or `failed` when the listener is not listening.

**`device.pair`** `{code, name}`, called by a browser connected with `phone-pairing`, returns `{device_id, token}`. The token is base64 of 32 random bytes and is shown only here: the core stores its SHA-256 with the device's name (1 to 64 characters, trimmed). A wrong code spends one attempt and the fifth wrong attempt ends the code; an expired code ends at once. Errors: `pairing_code_invalid`; `internal` when `lan.json` cannot be written, and then the code is spent and nothing is stored. The browser keeps the token in its `localStorage` for the listener's origin and connects again with `phone-session`.

**`device.list`** `{}` returns `{devices}`, each `{id, name, access, paired_at, last_seen_at, connected}`; `access` is `lan` for a browser paired here and `remote` for a phone paired through the relay (4.8). `last_seen_at` is null until the device's first connection and is updated when one of its connections opens or closes.

**`device.revoke`** `{device_id}` returns `{device_id}`. The core removes the device from its file first (`lan.json`, or `remote.json` for a phone paired through the relay, 4.8), then closes each of its live connections at once: queued output is discarded, `bye` `capability_revoked` and WebSocket close 1008 follow. From then on its token gives `unauthenticated`. A connection whose `hello` passed just before the removal is refused when it registers, so none outlives the answer. Requests the device sent before the revoke may still be on their way, for example `terminal.create` waiting in a repository lane (4.4.7), so every effect of a device passes a fence as it takes place: durable admission (2.8), terminal input, signals, resizes and renames. A device's `worktree.list` has no effect to fence: it reads the registry without reconciling (4.4.1). The revoke adds the device to the fence after the file is written and before it answers. Nothing of the device takes effect after the answer: such a request ends with `capability_revoked` and leaves no receipt. What passed before (an admitted operation, input already queued for the terminal) settles as usual. Turning the listener off closes the connections but revokes no device. Errors: `not_found` (`kind: "device"`).

### 4.8 Remote family (`remote.schema.json`): ADE through our relay

Step A of ADE-43: the owner's phone reaches the owner's own core away from the home network. Every ADE dials out to the relay, so no port opens on the computer or the router. The connection is iroh (QUIC) between the core's endpoint and the phone's, encrypted with their keys; the relay forwards packets it cannot read and learns the two endpoint ids.

**The endpoint.** iroh 1.6 with the `Minimal` preset and `tls-ring`: our relay only, no n0 relay, no address lookup through n0's DNS, no port mapping. ALPN `adehq/core/1`. The core's Ed25519 secret key is `<state>/remote.key` (64 hex digits), written by the procedure of 4.7 when the endpoint first starts, owner-only before its first byte; its public key is the core's endpoint id. An existing key file is made owner-only (platform.md 4.6) before it is read, its contents unchanged. A file that exists but holds no key is left as it is and the endpoint fails with `key_unavailable`: writing a new key would change the endpoint id and cut off every paired phone. The key never appears in a frame, a log or a trace.

The endpoint starts with the core when `remote.json` holds a device, otherwise on the owner's first `remote.pairing_offer`, and runs until the core stops. A core that never paired a phone opens no connection to the relay. The ordered stop (1.5) stops accepting first, and closes the endpoint after the connections got their `bye`, within 1 s.

**Configuration** (`config.toml`): `relay_url`, default `https://relay.adehq.dev`, and `app_url`, default `https://app.adehq.dev`. The core takes the origins the phone page (ADE-43b) takes, so every QR code it shows can pair. Each must be an `https` origin: no path, query, fragment or user name, and no host that ends in a dot (WebKit refuses TLS for such names, ADE-43 decision 1). Plain `http` is taken only for the host `localhost`, `127.0.0.1` or `[::1]`, which browsers treat as secure; an `http` relay also needs `app_url` on one of those hosts, because the phone dials a plain relay only from a page there. The relay's host is labels of lowercase letters, digits and hyphens joined by dots, or `[::1]`. Anything else stops the start with `invalid_config`. Plain `http` on loopback is for tests: the relay tests and the desktop e2e run with an `http` relay and app on `127.0.0.1`.

**The carrier** (ADE-43 addendum 2). The phone opens one bidirectional stream per connection. Frames are those of the local endpoint (2.2), with its limits: `u32` length, `u8` type, payload; at most 65,537 bytes before `welcome` and `max_frame_bytes + 1` after. Terminal output and snapshots go as type `0x01` frames (2.5). A binary frame from the phone, an unknown type, invalid UTF-8 or invalid JSON close the connection with `bad_frame`. The `hello` deadline (`hello_timeout_ms`) starts when the endpoint accepts the connection and covers the QUIC handshake and the opening of the stream. A connection the core ends gets `bye`, the end of the core's send stream, then a QUIC application close with the code of 2.3: 1008 for `unauthenticated` and `capability_revoked`, 1009 for `frame_too_large`, 4001 `shutting_down`, 4002 `unsupported_version`, 4004 `slow_consumer`, 4003 for `bad_frame` and any other fault, 0 otherwise. Who may connect is 3.4.

**A return of the phone's page** (ADE-676). A page that is seen again and still has a connection sends `core.status` on it and dials a new one in the same moment. The first answer stays: if the old connection answers with state `ready`, the dial is dropped; if the new connection is up first, or the old one or its socket to the relay ends, the old one is closed and the page goes on with the new one from its last cursor. No time decides between the two. A dial that fails has not answered: it is dropped, the old connection keeps its chance until 2 s after the return, and then, or as soon as it ends, the old one is closed and the page dials anew; a dial that fails later than that closes the old one at once. If neither has answered 2 s after the return, or at once if the browser reports no network, the page shows that it connects and refuses a press without sending it; reads go on, and nothing is closed for that. The dial has the 15 s of any connection up to its `welcome`; after them both are closed and the page says why. A dropped dial must not stay at the relay, which delivers only to the newest socket of a key. For the same reason an old connection that is replaced is dropped without a farewell; a page that is hidden or closed says farewell as before. The phone's wasm is published apart from the page's apps, and one from before this rule can neither drop a connection at once nor tell the loss of the relay's socket: with it the page closes the old connection at once and dials.

**A replaced connection** (ADE-747). A `remote-session` connection replaces the older ones of the same endpoint id when it passes its `hello`. The core keeps those open for 3 s after its `welcome`, so that the page can attach its terminals again and take their size over (4.5.6), or until the new connection ends if that is sooner, and then closes them as `slow_consumer`, code 4004: the relay delivers only to the newest socket of a key, so nobody reads them. It does not wait for a write to the new connection. A connection that a third one has replaced meanwhile is the third one's to close, 3 s after that one's `welcome`. A connection that is pairing is not replaced, and a device of 4.7 may have several connections.

**Several windows of one browser** (ADE-748). They share the phone's key, so only the window that holds the browser's lock `ade.remote.connection.v1` (`navigator.locks`) dials or keeps a `remote-session` connection. A window in view takes the lock when it opens, is shown again, gets the focus or its button is pressed. The window that had it drops its connection without a farewell, so the new one takes the terminals' size over as from any replaced connection; it says that adehq is connected in another window and waits for the lock without dialling. When the holder is closed, a waiting window gets the lock and dials. A holder that is hidden gives the lock back and asks for it again in the same moment: it keeps its connection unless another window waits. A hidden window does not wait for the lock. A press that began while a window waited, or before it was connected again, sends no operation that acts, even if the connection comes before its release. Pairing takes no lock. A browser without locks connects in every window, and two windows in view then end each other's connection about every 35 s.

**Remote devices** live in `<state>/remote.json`: `{"version": 1, "devices": [{"id", "name", "endpoint_id", "paired_at", "last_seen_at"}]}`, written as `lan.json` is (4.7). `lan.json` keeps the form of 4.7, so a core before 4.8 reads it as before and never sees `remote.json`; going back to such a core and forward again keeps every pairing. A missing `remote.json` means no remote device. One the core cannot read is left as it is and no remote device is known until the owner pairs a phone through the relay, which overwrites it. In memory both kinds form one device list behind one lock and one fence: `device.list` lists both kinds (`access` `remote` here), and `device.revoke` removes either kind with the same order, fence and close (`bye` `capability_revoked`, close code 1008). Turning the LAN switch off closes LAN connections only. `last_seen_at` is kept as in 4.7.

**`remote.status`** `{}` returns `{state, endpoint_id, relay_url, failure, pairing}`. `state` is `off` (not started), `connecting` (started, the relay not reached yet or lost), `online` (connected to the relay) or `failed`, and then `failure` is `key_unavailable` (`remote.key` cannot be read or written) or `os_error` (the endpoint could not bind); the next offer tries again. `endpoint_id` is null until the endpoint starts. `relay_url` is the configured relay without a trailing slash. `pairing` is the offer in force or null. Events: none; the pairing panel asks again every 2 s while it is open.

**`remote.pairing_offer`** `{}` starts the endpoint when it is off and returns a new offer, which replaces the one in force: `{link, qr, expires_at, code, code_expires_at, attempts_left}`.

- `link` is `<app_url>/#v=1&n=<endpoint id>&r=<relay_url, percent-encoded>&c=<secret>` (ADE-43 addendum 3), for example `https://app.adehq.dev/#v=1&n=4e3a…e6d5&r=https%3A%2F%2Frelay.adehq.dev&c=QUFBQUFBQUFBQUFBQUFBQQ`. Everything after `#` stays in the phone's browser and reaches no server. The secret `c` is base64url without padding of 16 bytes from the OS generator; the link pairs until `expires_at`, 10 minutes.
- `qr` is the link as a QR code with error correction M: one string of `0` and `1` per row, `1` for a dark module, without the quiet zone. The window draws it.
- `code` is a 6-digit code to type, with the rules of 4.7: 5 minutes, 5 attempts. It is null once it expired or ran out of attempts. A phone types it only when it already knows the endpoint id (ADE-43 addendum 1).

Either credential pairs one device and ends the whole offer. The offer lives in memory: a restart of the core ends it, and the window can show a fresh one at any time (ADE-43 decision 5). Errors: `unavailable` with `dependency` `remote_endpoint` and `failure` `key_unavailable` when the key cannot be read or written.

**`remote.pair`** `{secret | code, name}`, called by a `remote-pairing` connection with exactly one of `secret` and `code` and a name of 1 to 64 characters (trimmed), returns `{device_id}` and stores the connection's endpoint id as a remote device. An endpoint id already paired keeps its device id and takes the new name. The secret is compared in constant time. A wrong secret spends nothing, since 128 random bits are not guessed; a wrong code spends one attempt, and the fifth ends the code but not the link. An expired offer ends at once. Errors: `pairing_code_invalid` with `reason` `none`, `expired` or `wrong` (with `attempts_left` for a code); `internal` when `remote.json` cannot be written, and then the offer is spent and nothing is stored. The phone then closes the connection and connects again with `remote-session`.

### 4.9 Agent notifications (`session.schema.json`)

The owner at the machine can read `notifications.status` and set the two
switches with `notifications.configure`. Both channels start off. What a
role's tab waits for the owner with, and when each wait and a finished turn
are told, is in waiting.md. For an agent in a tab without a role, the core
delivers a waiting notice once per generation until the agent resumes
activity, and a limit notice once when it records a limit; five minutes
without terminal output or input can open a waiting episode there.
A notice contains the project, agent, reason, and a terminal link when a
remote endpoint is configured. The link uses the existing phone session
and carries the project and terminal IDs with no pairing credential.

A question to the owner and a proposal round are announced once each, when
the core stores them: a repeated request, a restart and a reconnect announce
nothing again, and an import of proposals announces nothing. So is each wait of
a role's tab (waiting.md 4). The notice names the project and who asks, never
the text. Its link opens the row in the list of what waits over all projects
(`?section=overview&waiting=<ID>`, with the ID of the message, of the proposal,
or of the role's terminal; for a terminal `&wait=<ID>` names the one wait, which
the row's mark follows). The notice of a finished turn opens the tab itself
(`?project=<ID>&tab=worktree&terminal=<ID>`).

On Linux, where the desktop's notification service offers actions, a press on
one of these notices or on an approval's opens the same row in ADE's window. The core
listens for the press and hands the same address, without the link's origin and
key, to the window over the session bus; without an open window it starts ADE
on that address (platform.md 17). Nothing of this goes through this protocol,
and a press answers nothing. A service without actions shows the notice alone.

Every notice is in the language of the interface, with the words of its link. The core reads the
`language` setting, which the window and the phone save with
`settings.set`; while it is `system` or was never saved, the core takes the
desktop's message locale on Linux, by the rule the window uses, and English
elsewhere. Names stay as they are: the project, the agent, the account, the client. The notice of a
recovery that failed (recovery.md) gives the reason in the words of the window
(`control.recovery.reasons`), and none for a code that has no words there. A notice about no known
project has `adehq` in the project's place.

When Claude Code in a worktree's sandbox ends, its settings may not merge back whole
(adapters.md 2.1.1). That concerns this machine, so only the desktop channel tells
it, while its switch is on.

On Linux the desktop channel uses the session bus. Telegram setup is an
owner-only operation. `notifications.connect_telegram` starts a pairing
attempt and `notifications.status` supplies its state and one-time Start
link when ready. A matching private-chat Start spends the code, which
expires after five minutes. Once the binding is saved, the bot attempts one
confirmation message to that chat. Owner Settings uses `telegram_chat_label`,
when available, to show the bound chat's display name or `@username`.
`notifications.disconnect_telegram` clears
the destination. Turning the switch off stops delivery and cancels any
pending pairing while keeping an existing binding. The switches and
binding are kept in the private core state directory.

Provisioned installs use a dedicated bot. The core reads its token through
the platform secret store at account `notifications:telegram`. The core
sends only the notification text and link to Telegram.

For general availability, use one adehq-managed Telegram bot behind a
separate service on adehq.dev. Each user opens the link ADE shows and
presses Start. The service owns the shared token and binds the chat to the
authenticated install after validating its expiring code. In the
per-user-bot model, Telegram would also require each user to approve bot
creation. The shared service will need its own authorization and
notification data handling. It is separate from the encrypted relay
and from this provisioned-install implementation.

### 4.10 Desktop window close and restore

| Operation | Caller | Args | Result |
| --- | --- | --- | --- |
| `core.set_close_behavior` | Local owner and paired phone | `{behavior}` with `keep`, `stop` or `ask` | The stored `{behavior}`. Idempotent by value. |
| `core.prepare_window_close` | Local owner | `{}` with `op_id` | `{stopped, failures}`. Both arrays identify the role, project and title. Stopped entries say whether the turn was interrupted. Failures give the reason and say whether ADE sent the turn interrupt. `draft_possible`: an unsent line may stand in the role's input (control.md 7.1), and nothing was sent to it. |
| `core.cancel_window_close` | Local owner | `{}` | `{}` after attempting to restore the entries already stopped and clearing the pending restore list. |
| `core.dismiss_restore_summary` | Local owner and paired phone | `{}` | `{}` after dismissing the summary. |

Preparation writes the open tab IDs in order and the live role generations, vendor sessions, launch accounts, models, efforts, worktrees and working folders to the store with the request receipt. It waits for each agent to settle, sends its interactive interrupt if needed, and uses the existing orderly stop for the settled generations. For Claude Code, the interrupt settles once the verified transcript records it or terminal output stays quiet for two seconds after Escape reaches the client. The desktop runs the platform stop after preparation succeeds or the owner chooses **Закрыть всё равно** after a named failure. Ordered stop in 1.5 finishes the remaining generations and records them as interrupted for restore. If the platform must force the core to exit after preparation, the completed prepare receipt still marks the remaining entries for restore as interrupted. **Оставить работать** cancels the close, restores the stopped entries immediately, and reports any still-running agents whose turns received the interrupt. If the preparing connection closes while the core stays up, the core cancels after preparation settles.

Preparation is never refused because other requests are under way. An open `terminal.wait`, or an `account.create` whose client hangs, lasts up to a minute, and the owner's word to stop does not wait for it. Preparation lets the requests under way end for at most 2 s, answers all others meanwhile, and then stops the agents beside those that go on. From its admission until the core ends or the close is cancelled, every request except `core.status`, `events.unsubscribe` and the close's own is refused with `shutting_down`, and so is every start of an agent that a request under way comes to: a start, a relaunch, a move and a handover read the close under the store's lock before they commit, and `account.move` also before it stops the agent. The client of such a request is not ended by the close; the ordered stop waits for it as in [accounts.md](accounts.md) 1.5. The cancel and the cleanup after a lost connection wait in the same way, and the three never overlap.

An agent that a relaunch, a move or a handover has stopped, with its successor not stored yet, counts as a live one in the list, with the generation that was stopped, so it comes back with the others. If the close is cancelled and the successor starts after all, the agent is started once and has no line in the summary. A role in `starting` whose process does not exist yet is waited for like a working agent, gets no Escape, and is a named failure when the process does not come in time. A cancel restores the projects beside each other. The agents of a project whose lock a relaunch by the plan holds while it asks a client wait until that client lets go, and the answer to the cancel waits with them; the agents of other projects do not.

When the core cannot store the list, it has stopped nothing: the error is `internal` with `admitted: false`, and `agents_running: true` in its details when at least one agent runs. Only then does the window say that the agents go on working, and offer **Закрыть, не останавливая агентов** and **Не закрывать окно**. After any other failure, a lost connection among them, it does not claim that: a core that has ended took its agents along ([platform.md](platform.md) 1.5.1).

Once preparation allows a native stop, the window closes on `shutdown_ready` for the selected instance or on its process's exit, whichever arrives first. A stop refusal keeps the window open as above. On a later launch the window shows that it is waiting for the previous core to exit (platform.md 3.2). During an in-app update restart, the window instead stays open through process exit and waits for the replacement core. After `shutdown_ready`, it shows that the agents stopped and identifies the account client if known. With no known client it shows a plain wait for the core to exit.

On macOS the app outlives its window (platform.md 8), and the stored choice holds for both ways to end. The close button closes the window under `close_behavior` and the app stays in the Dock: with `keep` the agents run on, with `stop` they and the core have stopped, and a click on the Dock icon opens the window, which starts the core as at any start. A quit (Cmd+Q, the Dock's menu, a quit Apple event) first closes the window the same way, with the question of `ask`, and the app ends once it has closed. A quit that comes while the window already closes joins that close: it asks nothing again and never ends the app before the close is over. Only a page that has not taken up the close for 2 s is passed by: a quit within 5 s of the request closes the window without it, as a second click on the close button does. **Оставить работать** and a cancelled question keep the window and take the quit back. With no window open the app quits at once, since the choice was made when the window closed. A logout, a restart or a shutdown asks nothing: it ends the core and the agents too.

At the next start, after ordinary recovery, the core consumes the committed list once. It uses the same tab and the client's resume command with no prompt. It retains the account and never moves a role automatically. A role at its limit keeps its tab and session. A fresh account reading that is full by the start bound ([pick.md](pick.md#the-two-bounds-of-room), by default from 98%) or a current adapter limit with a future reset can defer launch. The role tab's optional `Terminal.restore_limit` records evidence for that generation, with `resets_at` nullable if the fresh reading gives no reset for a window that is full by that bound. The existing owner-authorized account move accepts that evidence. The field survives dismissal of the summary. A client with no resume starts a new session in the same tab. Removed roles and projects are reported as skipped. An ordinary crash or ordered stop with no prepared list creates no restore list.

With the feature negotiated, `core.status` includes optional `close_behavior` and `restore_summary`. The summary describes each role's outcome and is available until dismissal or the next stop-all. The core delivers the summary to enabled notification channels under 4.9, using the host's local time for reset and check times. A role that waits for its person still asks them to press Start. The notice goes out once the automatic waits have been saved.

A window restore refused at an account limit can open a durable wait for the original session and account. The ordinary recovery writer takes the first look after one minute, then after five and fifteen when the reset remains unknown, subject to the reader's minimum interval. A named future reset sets the next check. Before that date, the writer can use an independent reading taken after the stop if it shows room and the account record changed after the last check. An early refusal records the check and keeps the scheduled date. The writer does not ask the account before the named reset. Only a fresh answer with room can admit the resume, including on accounts with possible extra charges. Saved reset recovery off or another recovery authority leaves the start to the person. The person's Stop or Start, a replacement or removal, and the next prepared close end the wait. An admitted launch that fails or a missing account ends the wait with a recovery failure notice. Eight days from the first stop end the wait and return the start to the person.

A connection that negotiates `restore_next_check_at` reads the same `due_at` in `Terminal.next_check_at` and in `core.status.restore_summary[].next_check_at` for that generation. The timestamp is absent when there is no automatic check scheduled. The terminal updates through `terminal.updated`. `core.updated` signals when to reread the summary as the wait changes, and a terminal successor also invalidates the old line's check time. Dismissing the summary leaves the terminal's wait in place.

Some accounts are asked for their limits before their agents come back ([accounts.md](accounts.md) 4.4). The core is `ready` without them and asks all of them at the same time, each once and for at most five seconds. No other agent waits for these answers. Until they are in, `restore_summary` has only the agents already settled, and with `restore_limit_unknown` or `restore_next_check_at` negotiated `core.status` says `restore_pending: true`. Then the core sends `core.updated`, and the page reads `core.status` again. The event can go out between a page's first `core.status` and its subscription, so a page that was told `restore_pending` reads once more after it has subscribed. Without `restore_pending` no such read is needed. The one notification follows when every agent is settled. Another close of the window waits for this. If the core stops first, the agents not yet settled stay in the committed list, and the next start asks again.

`state` is `limit_unknown` where an account gave no answer after a stop at its limit, extra charges are not known to be off, and no future reset has been named. Such an agent was not started and does not count as restored. Its tab has no `restore_limit`, since nobody knows that the account is used up. Where a stop on the account has named a future reset, the state is `waiting_limit` with that time.

## 5. Terminal streams

### 5.1 Output path: sink, ring, emulator, marks

- One platform thread reads each terminal and calls the core's `PtyOutput` sink (platform.md 1.1 rule 3 and 1.4). The sink never blocks and never touches the store. `bytes(chunk)` appends to the ring and wakes the terminal's emulator task. `closed(end)` records the end of output at `seq_head`. `settled(result)` carries the late result of a resize (4.5.6) or, on Windows, of an unsettled write (4.5.5) to the terminal's task. The platform does not scan output for queries; the emulator is the parser of record (5.5).
- Generation fence (platform.md 1.4.3). Each spawn gets a new sink. Before the core fixes a generation's `final_seq` (4.5.9, 4.5.10) it calls that spawn's `PtyControl::detach_output()`: when it returns, the platform is in no sink call and makes none afterwards, `closed` and `Settled` included, and it drops what it still reads (traced as `DroppedAfterDetach`). A spawn that returned `Timeout` is abandoned by the platform: its sink gets `closed(OutputEnd::Abandoned)` and never `bytes`, and the core has already failed that spawn (4.5.3). So no output of a generation lands after its `final_seq` or among the next generation's bytes.
- Every terminal has one output position `seq`: the number of bytes read from its PTY since `output_epoch` began. `output_epoch` is the core's `instance_id`; positions restart at 0 in a new core instance and continue across generations within one.
- The ring holds the last `ring_bytes` of output (default 2 MiB, configurable from 256 KiB to 64 MiB). `seq_base` is the position of its oldest byte, `seq_head` the position after its newest.
- Each terminal has one headless terminal emulator (the MIT-licensed `vt100` crate, lead decision 62), fed from the ring in order: screen, modes, cursor and the terminal history, the lines of scrollback of the terminal's project (`Project.terminal_history_lines`, default 1,000, from 0 to 10,000, 24.1; ADE-193). The core reads the project's value when it creates the terminal's emulator, at the terminal's first start or restore in this core instance, and the emulator keeps that value until the terminal closes or the core stops; a terminal without a project keeps 1,000 lines. The terminal history is one value per terminal (ADE-39): the emulator keeps that many lines, a snapshot carries at most that many (`snapshot_lines`, 5.2), and a view keeps that many lines in its own scrollback, which it takes from `history_lines` in the `terminal.attach` result (4.5.4) instead of holding its own copy of the number. So a reattach restores up to the lines the core holds while the snapshot cap of 5.2 allows, newest lines first, and the core holds no line a view cannot show. It records the last position at which its parser was in the ground state, with no escape sequence or UTF-8 character begun and unfinished. If the ring overwrites bytes it has not read, it resets, goes on from `seq_base`, and the core logs `emulator_overrun`; later snapshots show what the program draws after that. The PTY card measures that the emulator keeps up.
- Marks: beside the ring the core keeps the position of every size change and every generation start, up to 1,024 per terminal. `replay_base` is the oldest position replay can start from: `seq_base`, raised past any mark the core has dropped.

### 5.2 Snapshots

- The client starts at home on a reset screen of `meta.rows` rows.
- Encoding `vt-replay-1`: a byte string that, written into a terminal that was just reset and sized to `cols` x `rows`, reproduces the visible screen, the cursor, the active modes (alternate screen, bracketed paste, application cursor keys, mouse reporting) and up to `snapshot_lines` lines of scrollback and never more than the terminal history of 5.1 (`config.toml`, from 0 to 10,000; default 10,000, so by default a snapshot asks for the whole terminal history). At most `max_snapshot_bytes` (2 MiB): the visible screen and the newest 1,000 rows of scrollback come first, with their colours and links. Older rows keep theirs while the text of all rows fits beside them, then come as plain text, and the oldest that do not fit even so are left out. Event: 10,000 lines of 240-column output take about 2.4 MB, so a wide terminal near the bound restores fewer lines than it keeps.
- Cut: a snapshot reflects position S, the latest ground-state position at or below `seq_head` that the emulator has processed. Output from S on follows as OUTPUT, so no escape sequence or UTF-8 character is split by the cut.
- Delivery: `stream.snapshot {snap, seq: S, generation, cols, rows, encoding, bytes}`, then SNAPSHOT chunks carrying `seq` S, the last with flag bit 0. `snap` numbers the attachment's snapshots from 1. A snapshot of 0 bytes, such as an empty screen, has no chunk and is complete with its event (2.5).
- Applying it in a view: reset the terminal, resize it to `cols` x `rows`, write the snapshot bytes, then write OUTPUT from S. Queries inside a snapshot are swallowed (5.5).

### 5.3 Attachments: state machine, credit, acknowledgements

Lead decision 13. Each attachment keeps `acked` (the highest position the client reported processed), `sent` (the position after the last OUTPUT byte queued for the connection), `window` (`window_bytes`, default 1 MiB, from 64 KiB to 8 MiB), `snap` (the number of the last snapshot sent, 0 before the first) and `snap_acked` (whether the client has acknowledged snapshot `snap`; true while `snap` is 0). The credit baseline and the snapshot's acknowledgement are kept apart: sending a snapshot resets the first, and only the client's ack naming that snapshot sets the second.

| State | Entered | What the core sends | Leaves for |
| --- | --- | --- | --- |
| `opening` | `terminal.attach` | nothing yet | `replaying` with `acked = sent = R` when `resume.epoch` is the current `output_epoch` and `replay_base <= R <= seq_head` (R is `resume.seq`); else `snapshotting` |
| `snapshotting` | attach without a usable resume point, or from `lagged` | `snap` + 1, then `stream.snapshot` with that `snap` and its chunks at cut S; sets `acked = sent = S` and `snap_acked = false` | `live` |
| `replaying`, `live` | | OUTPUT from `sent` while `sent - acked < window`, with the marks (`stream.resized`, `stream.generation`) at their positions | `paused` when the window is full; `ended` |
| `paused` | `sent - acked >= window` | nothing | `live` when an ack opens the window; `lagged` when the next byte to send falls below `replay_base` |
| `lagged` | the ring moved past `sent` | If `snap_acked`: drop the OUTPUT still queued in the core for this attachment, send `stream.resync {reason: "lagged"}`, go to `snapshotting` at the current cut. If not, send nothing until the client acknowledges snapshot `snap`. | `snapshotting` |
| `ended` | close, core stop, revocation, detach | `stream.ended`, except after a detach | |

Rules:

- The client sends `stream.ack {stream, snap, seq}` after its terminal has processed the bytes up to `seq`: xterm.js's `write` callback "fires when the data was processed by the parser" ([xterm.js Terminal.write](https://xtermjs.org/docs/api/terminal/classes/terminal/#write)). `snap` is the number of the last snapshot the view has applied, 0 if none. Once it has applied a snapshot, the client acks it at once with `seq` S, even when no OUTPUT followed.
- An ack whose `snap` is lower than the attachment's refers to a screen the client has been told to drop (`stream.resync`) and is ignored whole. An ack with the attachment's `snap` sets `snap_acked` and, when `acked < seq <= sent`, sets `acked = seq`; with `seq <= acked` only the flag changes. An ack with a higher `snap`, or with `seq > sent`, is ignored and logged.
- Credit counts OUTPUT payload bytes only. Snapshots, marks and stream events take no credit; they stay bounded because a new snapshot waits until the client has acknowledged the previous one by its number, which it can do only after applying it. `stream.size_owner` events are not covered by that argument: they follow ownership changes, which input and claims cause at the pace of a person, and they are bounded by the connection's `max_outbound_bytes` (7.3), beyond which the core closes the connection as `slow_consumer`. So the OUTPUT, snapshot and mark frames of one attachment never exceed `window` + `max_snapshot_bytes` + its marks queued or in flight anywhere between the core and the view, the bridge and the Tauri channel included, which push back nothing; the `stream.size_owner` events come on top of that, within the connection's outbox limit alone.
- Frames already written to the socket cannot be recalled. They reach the client before `stream.resync`, which tells it to drop its screen and apply the snapshot that follows.
- `stream.resized {seq, cols, rows}`: after writing output up to `seq`, the view resizes its terminal. `stream.size_owner {owner}`: whether this attachment now owns the terminal's size (4.5.6); it has no `seq`, and only a connection that negotiated `size-owner` receives it. `stream.generation {seq, generation}`: the new generation's output starts at `seq`; the view may draw a divider. Replay includes every mark between the resume point and `seq_head`; a resume point below `replay_base` gets a snapshot instead.
- Reading the PTY never waits for a client: the ring keeps moving. A view that stops rendering, such as a window on powered-down displays, holds at most one window and one snapshot, and costs one fresh snapshot when it wakes.
- After the `res` of `terminal.detach` no frame for that stream follows, and the core drops what it still had queued for it.
- `stream.ended {reason, final_seq}`: `closed` (the terminal was closed; the OUTPUT up to `final_seq` that the window allowed was queued before it), `core_stopping`, or `revoked` (reserved for S12). A generation's exit does not end the attachment: the tab stays, and a respawn continues on the same stream.

### 5.4 Input: one serialized writer per terminal

Lead decision 7. The platform's `PtyInput` has one owner: it is not `Clone` and its `write(bytes, wait)` takes `&mut self`, writes a prefix of `bytes` within `wait` and returns how many bytes the OS accepted, never reordering or repeating them (platform.md 1.1 rule 4, 1.4). The platform has no separate reply path (platform.md 1.4.1).

- Each terminal has one writer task in the core. It owns the generation's `PtyInput` and is the only code that writes to the PTY. It has two lanes: the priority lane holds emulator replies (5.5) and the byte of an `INT` the platform returned as `Delivery::AsInput` (4.5.7); the input lane holds one item per `terminal.input`.
- Order: the writer takes the next priority entry before the next input item that has not started, and never inside an item, so a reply never lands inside a paste. A partly written item is finished first.
- Each `write` call passes `wait` of at most 100 ms, so a priority entry waits at most that long behind the current call plus the rest of the current item.
- Bounds: queued input at most `input_queue_bytes`; an item fails with `timeout` after 5 s in which `write` accepted nothing (4.5.5).
- When the generation ends (`write` returns `Closed`, within 100 ms of the close sequence starting), pending items fail with `terminal_not_running` and their `written` counts, and pending priority entries are dropped. When `write` returns `InputUnsettled` (Windows), pending items fail with `pty_io` as in 4.5.5 and the core closes the terminal.

### 5.5 Terminal replies

Lead decision 7: the core's headless emulator is the only source of replies to terminal queries, whether views are attached or not.

- The emulator answers, from its state at the query's position in the stream, at least five queries: cursor position `CSI 6 n`, status `CSI 5 n`, primary attributes `CSI c`, secondary attributes `CSI > c` and the state of mode 2026, synchronized output, `CSI ? 2026 $ p`. The last is answered `CSI ? 2026 ; 1 $ y` while the mode is set and `CSI ? 2026 ; 2 $ y` while it is not, so a program that asks before it uses the mode finds it supported. Other queries, the state of any other mode included, get no answer, as from a terminal that does not support them; open choice O12 covers adding more. Tests fix the reply strings.
- A program may put text on the clipboard with `OSC 52`. The core passes it on like any other output. A view acts on it only when it arrives as live output, from `seq_head` of its attachment on, never from a snapshot or a replay, and only while it owns the terminal's size (4.5.6), so one device takes the copy. A request to read the clipboard, `OSC 52` with `?`, gets no answer from the core or from a view.
- Each query in the live output is answered once, when the emulator processes it. Replay and snapshots go only to views and never cause a reply.
- A reply is not input. It does not move the time of the terminal's last input, so a confirmed idle (adapters.md 6.1) stays and no draft becomes possible (control.md 7.1). Until it is written it counts as queued bytes, so a stop or a handover that needs an idle terminal waits for it. The byte of an `INT` (4.5.7) and an Escape the core sends are input.
- Views never reply. The UI registers xterm.js parser handlers that return true for every query xterm.js would otherwise answer itself (CSI `n`; CSI `c` with and without `>`; CSI `q` with `>`; CSI `p` with `$`; the DCS and OSC query forms). xterm.js documents that a handler should "Return true if the sequence was handled, false if the parser should try a previous handler" and that "The most recently added handler is tried first" ([xterm.js IParser](https://xtermjs.org/docs/api/terminal/interfaces/iparser/)), so its built-in reply never runs. A view's only input is keyboard and paste.
- The core marks each query it sees and each reply the writer has written in the platform's stage trace, `Stage::Core("query_seen")` and `Stage::Core("reply_written")` through `Trace::emit` (platform.md 1.7), so a CI run that hangs shows which side stopped.
- Acceptance fixtures for the PTY card, with platform.md's fixture child: (a) no view attached, the child writes `CSI 6 n` and waits: exactly one reply within 200 ms; (b) two `control` views attached: exactly one reply; (c) a view detaches between the query and the reply: exactly one reply; (d) attaching by replay and by snapshot to a ring that holds a query sends nothing to the child; (e) on Windows, a cursor query in a terminal's first output is answered with no view attached (platform.md 11.1; the platform does not set `PSEUDOCONSOLE_INHERIT_CURSOR`, platform.md 1.4.1).

## 6. Store

### 6.1 Locations

The core takes its directories from `Paths::dirs()` (platform.md 4.2 places each role on Linux, Windows and macOS) and creates each with `Paths::ensure_private_dir`.

| Role | S1 contents |
| --- | --- |
| config | `config.toml`: `projects_root`, `ring_bytes`, `snapshot_lines`, `stop_grace_ms`, `relay_url`, `app_url` (4.8). Read at start. `core.set_projects_root` updates `projects_root`. |
| state | `ade.sqlite3` with its `-wal` and `-shm`; `backups/`. |
| logs | The core's log, with no argument values, environment values or terminal data (2.4). |
| data | the platform's `empty/` from `Paths::empty_dir()` (4.4.3); `client-icons/`, which the owner fills and the core only reads (14); nothing else in S1 (S6 puts speech models here). |
| cache | Nothing in S1; anything there may be deleted. |
| runtime | The platform's lock and endpoint; the core writes nothing else there. |

The state directory must be on a local file system. SQLite: with WAL "All processes using a database must be on the same host computer; WAL does not work over a network filesystem" ([SQLite WAL](https://sqlite.org/wal.html)). The core does not detect network file systems; if `PRAGMA journal_mode = WAL` does not answer `wal`, the store is `unavailable` and the core degraded.

### 6.2 Opening the store

1. On Linux, repair the modes of existing owner-owned regular database, sidecar, migration backup and restore files to 0600 before SQLite opens them. Repair uses file handles and skips symlinks. Inspect the database before writing any SQLite data. No `ade.sqlite3`: go to step 3. Otherwise open it read-only (`mode=ro`, [URI filenames](https://sqlite.org/uri.html)), read `application_id`, `user_version` and whether `sqlite_schema` has any row, and close. A WAL database can be read this way since SQLite 3.22.0, and SQLite may create the `-shm` and `-wal` files "if there is write permission on the directory" (wal.html, "Read-Only Databases"); no data changes. No pragma that writes runs before this check: the WAL journal mode, for one, "is persistent; after being set it stays in effect" ([PRAGMA journal_mode](https://sqlite.org/pragma.html#pragma_journal_mode)).
2. Decide. `application_id` 0, `user_version` 0 and no schema object: an empty file, which is what a first start leaves when it is killed before its commit; the core deletes it with its `-wal` and `-shm` and goes to step 3. `application_id` ADE's and `user_version` greater than the newest the core knows: `store_too_new`, untouched; a downgraded core never writes to a newer store. Lower: migrate (6.4). Equal: open (step 4). Anything else: `foreign`, file untouched, core degraded.
3. Initialize (lead decision 17). Create the database, migration backups and restore copies owner-only (0600 on Linux). SQLite's Unix VFS takes the WAL and SHM modes from the database file. Open a new `ade.sqlite3` read-write and set `PRAGMA journal_mode = WAL` outside any transaction: it must answer `wal`, and SQLite refuses to "change into wal mode from within a transaction" ([SQLite vdbe.c, journal mode](https://www3.sqlite.org/matrix/ev/src/vdbe.html#l7945)). Then one `BEGIN IMMEDIATE` transaction sets `application_id`, creates the current schema, inserts the installation id and sets `user_version = 2`. Killed anywhere before that commit, the core finds an empty file at the next start (step 2) and initializes again, so an interrupted first start always ends in a fresh store.
4. Every read-write connection sets `foreign_keys = ON` and `synchronous = FULL` and checks that `journal_mode` is `wal`. All tables are `STRICT` (SQLite 3.37.0 and later, [STRICT tables](https://sqlite.org/stricttables.html)). Times are integer milliseconds since the Unix epoch. The core is the only writer.
5. A held store. When SQLite answers that another connection holds the store (`SQLITE_BUSY` or `SQLITE_LOCKED`) before this open has changed the store or its backups, the core tries the whole open again: every 100 ms for 12 s, in state `starting` with `store.state` `opening`. That covers the read-only inspection of step 1, the settings of step 4, and taking and releasing the write lock once, which an open does before a migration's backup and before its own first write. On a store already at its version it also covers the change to WAL and reading which backups are recorded (6.4), because nothing is removed before that. 12 s is the bound of an ordered stop with the default grace (1.5), so any core still closing is waited out. After it the core is `degraded` with `store.state` `locked` and tries every 5 s. Once the store opens, the core is `starting` again while it recovers (1.7), then `ready`. An ordered stop ends the wait at once. The core never removes or goes round the other connection's lock. Any other failure answers at once, and so does a lock met later, by a migration that has begun or by its backup. A migration, its backup and recovery are never repeated within one start. A repeat after a finished step could find the store at its version and remove backups that stay until the core next starts (6.4). SQLite waits for no lock while the store is opened, in a schema step or for a backup copy (zero busy timeout). On the store once it is open, in recovery as in ordinary work, it waits at most 250 ms for another connection's write lock and then answers as before, on Linux, macOS and Windows: a second writer stays an error, and the wait only keeps one that lets go at once from costing an agent's report.

### 6.3 Schema version 1

```sql
PRAGMA application_id = 1094993201;  -- 0x41444531, 'ADE1'
CREATE TABLE projects (
  id TEXT PRIMARY KEY,
  key TEXT NOT NULL,                  -- folder key, rule of 4.1
  name TEXT NOT NULL,                 -- display name
  path TEXT NOT NULL,                 -- display path
  canonical_path TEXT NOT NULL,
  file_id TEXT NOT NULL,              -- Paths::file_id in its text form (platform.md 4.1)
  common_dir TEXT NOT NULL,           -- canonical; repository identity (4.3)
  common_dir_file_id TEXT NOT NULL,
  default_branch TEXT,
  state TEXT NOT NULL CHECK (state IN ('ok','missing','not_a_repository','identity_changed')),
  added_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  removed_at INTEGER                  -- soft delete: removed from the list, files untouched
) STRICT;
CREATE UNIQUE INDEX projects_live_key ON projects(key) WHERE removed_at IS NULL;
CREATE UNIQUE INDEX projects_identity ON projects(common_dir) WHERE removed_at IS NULL;
CREATE INDEX projects_common_dir_file_id ON projects(common_dir_file_id);
CREATE TABLE operations (
  op_id TEXT PRIMARY KEY,             -- UUIDv7 chosen by the client
  op TEXT NOT NULL,
  args_hash TEXT NOT NULL,            -- SHA-256 of the canonical arguments (2.8)
  target_kind TEXT,
  target_id TEXT,
  scope TEXT NOT NULL,                -- JSON: the target's project, task, terminal, generation at admission (2.8)
  principal TEXT NOT NULL,            -- JSON Principal; owner via peer in S1
  state TEXT NOT NULL CHECK (state IN ('running','succeeded','failed')),
  phase TEXT,
  plan TEXT,                          -- JSON: recorded phases and evidence
  trees TEXT,                         -- JSON array of RecordedTree of its Git steps (4.4.8)
  unit_kind TEXT CHECK (unit_kind IN ('cgroup','job','session','unknown')),  -- of the instance that launched its Git step (4.5.10)
  survivors TEXT NOT NULL DEFAULT 'none' CHECK (survivors IN ('none','possible')),
  result TEXT,                        -- JSON result, exactly as first sent
  error TEXT,                         -- JSON Error
  core_instance TEXT NOT NULL,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  finished_at INTEGER
) STRICT;
CREATE INDEX operations_running ON operations(state) WHERE state = 'running';
CREATE INDEX operations_finished ON operations(finished_at) WHERE finished_at IS NOT NULL;
CREATE INDEX operations_survivors ON operations(survivors) WHERE survivors <> 'none';
CREATE TABLE worktrees (
  id TEXT PRIMARY KEY,
  project_id TEXT NOT NULL REFERENCES projects(id),
  path TEXT NOT NULL,                 -- display path, as Git reports it
  canonical_path TEXT,                -- null exactly when path_issue is set
  file_id TEXT,
  admin_dir TEXT,                     -- Git's administrative directory of a linked worktree
  location TEXT NOT NULL CHECK (location IN ('main','sibling','external')),
  origin TEXT NOT NULL CHECK (origin IN ('ade','discovered')),
  task TEXT,
  branch TEXT,
  head TEXT,
  base_commit TEXT,
  state TEXT NOT NULL CHECK (state IN ('creating','ready','missing','removing','failed')),
  prior_state TEXT,                   -- the state before 'removing'
  locked INTEGER NOT NULL DEFAULT 0 CHECK (locked IN (0,1)),
  locked_reason TEXT,
  prunable_reason TEXT,
  path_issue TEXT CHECK (path_issue IN ('non_utf8','unc','too_long')),
  failure TEXT,                       -- JSON Error when state = 'failed'
  created_op TEXT REFERENCES operations(op_id) ON DELETE SET NULL,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  seen_at INTEGER                     -- last time the row was stored with its checkout read; never before
                                      -- the time of Git's record (4.1)
) STRICT;
CREATE INDEX worktrees_project ON worktrees(project_id);
CREATE UNIQUE INDEX worktrees_canonical ON worktrees(project_id, canonical_path) WHERE canonical_path IS NOT NULL;
CREATE TABLE terminals (
  id TEXT PRIMARY KEY,
  project_id TEXT REFERENCES projects(id),
  worktree_id TEXT REFERENCES worktrees(id) ON DELETE SET NULL,
  cwd TEXT NOT NULL,
  cwd_canonical TEXT NOT NULL,
  shell_program TEXT NOT NULL,
  shell_args TEXT NOT NULL,           -- JSON array
  env_names TEXT NOT NULL,            -- JSON array of names; values are never stored
  title_user TEXT,
  cols INTEGER NOT NULL CHECK (cols BETWEEN 2 AND 500),
  rows INTEGER NOT NULL CHECK (rows BETWEEN 1 AND 500),
  state TEXT NOT NULL CHECK (state IN ('starting','running','exited','lost','closed')),
  generation INTEGER NOT NULL,
  position INTEGER NOT NULL,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  closed_at INTEGER
) STRICT;
CREATE INDEX terminals_project ON terminals(project_id);
CREATE INDEX terminals_worktree ON terminals(worktree_id);
CREATE TABLE generations (
  terminal_id TEXT NOT NULL REFERENCES terminals(id) ON DELETE CASCADE,
  n INTEGER NOT NULL,
  op_id TEXT REFERENCES operations(op_id) ON DELETE SET NULL,
  state TEXT NOT NULL CHECK (state IN ('spawning','running','ended')),
  boot TEXT NOT NULL,                 -- boot identity when it started (1.6, A18)
  process TEXT,                       -- JSON ProcessIdentity
  tree TEXT,                          -- JSON RecordedTree (platform.md 1.5.2), last record() taken
  unit_kind TEXT NOT NULL CHECK (unit_kind IN ('cgroup','job','session','unknown')),  -- of the launching instance (4.5.10)
  cwd_canonical TEXT NOT NULL,
  core_instance TEXT NOT NULL,
  started_at INTEGER NOT NULL,
  ended_at INTEGER,
  end_reason TEXT CHECK (end_reason IN ('exited','closed','core_stop','core_crash','reboot','spawn_failed')),
  exit_status TEXT,                   -- JSON ExitStatus, serde form (4.1)
  forced INTEGER CHECK (forced IN (0,1)),
  final_seq INTEGER,
  survivors TEXT NOT NULL DEFAULT 'none' CHECK (survivors IN ('none','possible')),
  PRIMARY KEY (terminal_id, n)
) STRICT;
CREATE INDEX generations_open ON generations(terminal_id) WHERE ended_at IS NULL;
CREATE INDEX generations_survivors ON generations(survivors) WHERE survivors <> 'none';

CREATE TABLE backups (
  path TEXT PRIMARY KEY,              -- final name in backups/ (6.4)
  from_version INTEGER NOT NULL,
  to_version INTEGER NOT NULL,
  created_at INTEGER NOT NULL         -- when the update run started, the same for all its steps (6.4)
) STRICT;
PRAGMA user_version = 1;
```

Removed rows keep their identity columns, so registering the same repository again restores the soft-deleted row (4.3). `ProcessIdentity`, `RecordedTree`, `ExitStatus`, `CanonicalPath` and `FileId` are stored in the serde or text forms platform.md defines; the core does not re-encode them.

Schema 2 adds the singleton `installation` table with the installation's UUIDv7 and the `projects.origin` JSON column. Migration from schema 1 creates the id and gives existing projects local origin in the same transaction.

### 6.4 Migrations and backups

The schema version is `PRAGMA user_version`, an integer SQLite keeps in the file header and "makes no use of" itself; `application_id` marks the file as ADE's ([PRAGMA](https://sqlite.org/pragma.html)). For each step from version v to v+1, after the read-only inspection of 6.2 (lead decisions 12 and 17):

1. Back up with the platform's `publish_backup(paths, final, write, verify)` (platform.md 4.9, lead decision 17), with `final` = `<state>/backups/ade-v<v>-<UTC time>.sqlite3`. The core holds the instance guard, as the procedure requires, and supplies two steps:
   - `write(temp)`: on a read-write connection with `synchronous = FULL` that has written nothing, `VACUUM INTO '<temp>'`. SQLite documents that the output "is a consistent snapshot of the original database", that an interrupted run "might be incomplete and corrupt", and that with `synchronous` NORMAL or FULL "SQLite invokes fsync() or FileFlushBuffers() to sync the output database to disk after it has been written" ([VACUUM](https://sqlite.org/lang_vacuum.html#vacuuminto)).
   - `verify(path)`: open it read-only; `PRAGMA integrity_check` returns the single row `ok`, `application_id` is ADE's, and `user_version` equals the version in the file's own name (`ade-v<v>-…`). So a leftover from an earlier run that `publish_backup` checks before publishing it (platform.md 4.9, step 1) is judged by the version it was taken at, not by the version being migrated now.

   The platform orders the rest: it settles temporary files an earlier run left, writes under a temporary name in the same directory, flushes the file (`sync_file`, which is `F_FULLFSYNC` on macOS), verifies it, and publishes it with `durable_rename`. A migration step starts only when `publish_backup` returned Ok. On `Backup`, `Conflict`, `Unsupported` or any other error there is no new backup under `final`, the step does not run, the database is untouched, the store is `migration_failed` and the core degraded. On `NotDurable` the backup exists under `final` but its name may not survive a power loss; the platform keeps it, the step does not run either, and the next start makes a new backup under a new name. A file system without a no-replace rename or a file flush gives `Unsupported`: the state directory has to be on a local file system that supports them (6.1).
2. Migrate: one `BEGIN IMMEDIATE` transaction, which takes the write lock at once ([transactions](https://sqlite.org/lang_transaction.html)), ending with `PRAGMA foreign_key_check` returning no rows and `PRAGMA user_version = v+1`, then `COMMIT`. The same transaction inserts the backup's row into `backups`, so a later start can tell whether the newest recorded backup still exists: `store.last_backup` names it and `store.last_backup_missing` is true when its file is gone, which the UI shows (platform.md 4.9: on Windows a backup's final name is not documented as durable). `PRAGMA foreign_keys` is a no-op inside a transaction, so a step that rebuilds a table turns it off before `BEGIN` and back on after `COMMIT`. A failed step rolls back; the store is `migration_failed` and `store.last_backup` names the backup.

Every step has its own backup and its own commit, so an update over six steps leaves six backups. All rows one run writes to `backups` carry the time that run started in `created_at`; the time in a file name is the moment of that backup. Ordered by `from_version`, neighbouring rows with the same `created_at` are one update, and the first of them names the backup the update began with, the only one the version before the update can open. Rows from builds before this rule carry the time of their own step, so each of them counts as an update of one step.

Which backups stay:

- After an update, finished or failed, every backup a finished step recorded stays, with the backup of the step that failed and those in `unconfirmed`.
- When the core next starts on a store that is already at its version, the backups the two latest updates began with stay, and the newest recorded one. Where the file an update began with is gone, the oldest one left of that update stays in its place. So the backup an update began with goes at the earliest when a later update has gone through and the core has started again after it. Two updates and not one, because nothing in the store says whether an update stopped part way and went on at a later start: the second start is then an update of its own, and the version before is in the first backup of the start before it.
- Of the other backups, those stay that are among the five newest files and fit, together with the ones above, into 1 GiB (`BACKUPS_TO_KEEP` and `BACKUP_BYTES_TO_KEEP` in `store/database.rs`). The oldest go first.

A start without an update therefore leaves at most eight files, normally six or seven. They take 1 GiB at most, or the size of the up to three that always stay when those alone are larger. While an update runs, one file per step comes on top until that next start. Only names of the form `ade-v<v>-<UTC time>.sqlite3` in `backups/` are counted and removed: a copy made by hand under another name or in another folder, `daily-backups/` and the `restore-…` folders of 6.5 are left alone.

When a step fails, for example the fourth of six, the first three stay committed: the store is at the version after the third, `migration_failed`, and holds the rows of the first three backups. The fourth backup exists as a file without a row. Each further start repeats the fourth step with a new backup, and the limits above remove the older repeats. The way back to the version before the update is the first backup, through 6.5; a start of a build that can do the fourth step goes on from there. A power loss leaves the same: the step it hit is rolled back by SQLite, the finished ones stand, a backup without its final name is settled by `publish_backup`, and the next start goes on with the step that was hit.

One case is outside the rule: an update that stops part way twice, each time after at least one more finished step. It counts as three updates, and the first start on the finished version may remove the backup it began with.

### 6.5 Restore

Restoring is an offline step of the owner; S1 has no restore operation.

1. Stop the core and keep it stopped with `CoreLifetime::stop_and_hold(budget)` (platform.md 3.1). The platform finds the core through the instance record its lock holder wrote, checks that record's process identity before it signals anything (lead decision 19), and then takes the instance lock for the restoring tool, so no core can start until the tool drops the guard. Any error stops the restore here, before a file is moved: a core this caller cannot open (a Windows core in another session of the same user) gives `PermissionDenied` before anything is signalled, and a core that took the lock first gives `Conflict`; neither is guessed at.
2. Move `ade.sqlite3`, `ade.sqlite3-wal` and `ade.sqlite3-shm` together into a dated folder. Never leave an old `-wal` beside another main file: SQLite calls the WAL "part of the persistent state of the database", and a database file "separated from its WAL file" may lose committed transactions or "become corrupted" (wal.html).
3. Copy the chosen backup to `ade.sqlite3`. A backup is a whole database on its own, the output of `VACUUM INTO`, and needs no WAL.
4. Drop the guard and start the core. It inspects the file and, when the backup is older, backs up and migrates as in 6.4.

The store card's CI case: take a backup written before a migration, restore it by these steps into a test state directory, start a test core, and check that `core.status` reports the expected `schema_version` and that the row counts per table match the source.

### 6.6 Retention

Finished operations are deleted 30 days after they finish (2.8); running ones never. Closed terminals and their generations are deleted 90 days after closing. Survivor evidence is the exception to both: an operation whose `survivors` is not `none`, and a closed terminal with any generation whose `survivors` is not `none`, stay with their tree records and plans until every flag has cleared by 4.5.10; then the usual age applies. The receipt and the tab do not come back: the `op_id` still expires after 30 days (2.8), and a closed terminal stays out of `terminal.list` unless `include_closed`. Removed projects stay as soft-deleted rows. The list of removed task folders (`worktree.cleanup.log`, 4.4.9) is read from the finished `worktree.remove` operations, so it reaches back the same 30 days.

### 6.7 Store of the folder cleanup

One migration step for 4.4.9. No table is new: a pin and a record belong to a folder's row and go with it, and a project has one last pass.

```sql
ALTER TABLE worktrees ADD COLUMN pinned_at INTEGER;   -- the person said not to remove it; null: no pin
ALTER TABLE worktrees ADD COLUMN finished TEXT;       -- JSON {task_id, branch, head, at}: the folder as it was when its last task closed
ALTER TABLE projects ADD COLUMN cleanup_pass TEXT;    -- JSON {at, mode, removed, freed_bytes, removable, kept} of the last pass
```

The step fills nothing in; the first pass writes the records. Who asked for a removal, `freed_bytes` and the task ids are in the operation's `plan` and stay there when it fails. The three settings are saved with the other preferences (section 20), not in the store.

## 7. Events and subscriptions

The S3 task journal contract (`docs/contracts/tasks.md` 3.1) carries the originating installation's `installation_id` as `origin` on every agent message, including messages forwarded by another installation.

### 7.1 Topics and names (`events.schema.json`)

Subscription events carry whole entities, not deltas, so applying one twice is harmless. Removal events carry ids.

| Topic | Event | `data` | S1 screen |
| --- | --- | --- | --- |
| `core` | `core.updated` | `{core, store, git, environment}` | status line, "core starting" and "degraded" banners, environment warning |
| `machine` | `machine.load_updated` | `machine_load` | system load card on project overviews |
| `projects` | `project.added`, `project.updated` | `{project}` | Projects list |
| `projects` | `project.removed` | `{project_id}` | Projects list |
| `projects` | `project.ci.updated` | `{project_id, ci}` | Overview CI status |
| `worktrees` | `worktree.added`, `worktree.updated` | `{worktree}` | worktree row, collapsed by default: the project's `summary` gives its counts, and the list loads on expand |
| `worktrees` | `worktree.removed` | `{worktree_id, project_id}` | worktree row |
| `worktrees` | `worktree.cleanup.passed` | `{project_id, last_pass}` (feature `worktree_cleanup`) | the cleanup list reads its plan again (4.4.9) |
| `terminals` | `terminal.added`, `terminal.updated` | `{terminal}` | terminal tabs and view |
| `terminals` | `terminal.exited` | `{terminal_id, generation, exit, final_seq}` | exit banner in the view |
| `terminals` | `terminal.dialogue_updated` | `{terminal_id, generation, size}` | role tab's dialogue (adapters.md 13.4) |
| `terminals` | `terminal.removed` | `{terminal_id}` | tabs |
| `operations` | `operation.updated` | `{operation}` | progress of worktree creation, errors |

`events.lagged {cursor}` is a subscription notice: it carries `sub` and no `ev` (7.3). Stream events go only to the attachment named by `stream`, carry no `ev` and are not in the journal: `stream.snapshot`, `stream.resized`, `stream.size_owner`, `stream.generation`, `stream.resync` and `stream.ended` (section 5).

Any change to a project's worktree or terminal counts also publishes `project.updated` with the new `summary`. Title changes from the program are coalesced to at most four `terminal.updated` per second per terminal.

### 7.2 Ordering guarantees

1. Every subscription event has `ev`, from one counter per core instance, strictly increasing. A subscription receives its events in `ev` order; filtering leaves gaps and never reorders.
2. `events.subscribe`: the `res` comes before every event of the new subscription. With `snapshot: true` the snapshot reflects at least the position in the result's `cursor`, and the events that follow have a higher `ev`. For projects, worktrees and operations, the snapshot may already contain the effect of subsequent whole-entity events. For a request with `cursor`, `result.cursor` equals the request's `cursor` and names where the replay starts. With `cursor` the core first replays the journal after it, then sends live events.
3. Responses: before it writes a `res`, the core has written, for each subscription the connection had when the operation finished, either every journal event with `ev <= res.ev` that matches it, or that subscription's `events.lagged` notice (rule 8). A mutation's own events have `ev <= res.ev`, so they reach that connection before its response unless the subscription lagged. A read that only shows stored rows can be answered beside the core's writes (`account.move.get`, `role.recovery.history`, `agent.usage`, `sprint.list`, `sprint.get`, `task.events`, `mail.list`, `project.run.show`, `dialogue.read`). Its `res.ev` is the number of the last event before its rows were read, so an event that came between the rows and the `res` has a higher one and the client reads again. Such an answer is the state of one moment, except that `dialogue.read` looks up the senders' names after its rows: the `ade` command and an agent, who have no page that follows events, ask again when they need what came later.
4. The cursor a client keeps is, per subscription, `{epoch, ev}` of the last event it applied. Once it has applied everything received before a `res`, it may raise the cursor of each subscription that is still active to that `res.ev` (rule 3), and never the cursor of a subscription it has received `events.lagged` for.
5. Within one attachment, OUTPUT arrives in `seq` order without gaps; a gap comes only after `stream.resync` and a snapshot; marks arrive at their positions (5.3).
6. `terminal.exited` carries `final_seq`: on each attachment the output up to it has arrived, is still queued, or is covered by the next snapshot.
7. JSON and binary frames share one ordered connection, and the bridge keeps that order (2.2).
8. Lag fence. When a subscription overflows (7.3), its `events.lagged` notice takes the place of the first event dropped, in the connection's frame order: every frame the core writes to the connection after that point, responses included, follows the notice. The notice's cursor names the last event of that subscription the core wrote, or the subscription's starting cursor if it wrote none. The subscription ends with the notice. The client resubscribes with the notice's cursor, which wins over every `res.ev` it has seen, and the journal replays what the subscription missed. So a notice and a response never cross: a response written before the overflow has all its events in front of it (rule 3), and one written after it arrives after the notice. A response that raised the cursor before the notice did so past events that had all arrived, so going back to the notice's cursor loses nothing; events carry whole entities (7.1), and applying one twice is harmless.

### 7.3 Journal, subscription states and limits

- The journal keeps the last `journal_events` (10,000) events or `journal_ms` (10 minutes), whichever is less, and is not persisted. A cursor from another core instance or older than that window gives `cursor_expired`; the client subscribes again with `snapshot: true`.
- A subscription is `active` until it is unsubscribed, its connection ends, or it overflows. Overflow: more than `max_sub_pending` of its events are queued in the core because the client reads slowly. The core then drops those events, puts one `events.lagged {cursor}` in the place of the first of them (7.2 rule 8), and removes the subscription. The client subscribes again with that cursor (journal replay) or, if the journal no longer reaches it, with a snapshot.
- When everything queued for one connection passes `max_outbound_bytes`, the client is not reading at all. The core closes the connection, with a `bye` `slow_consumer` if it can still be written (WebSocket close 4004). It can abort a frame already being written and close without a `bye` if another full frame cannot be sent. A paused reader whose outbox stays within the byte limit can continue reading on the same connection. For the core this is a detach (1.4).
- A subscribe snapshot, a list or any other read whose response would pass `max_frame_bytes` fails with `response_too_large`; the client narrows the request (`project_id`, fewer topics). S1's expected sizes (tens of projects, a few hundred worktrees, tens of terminals) fit well within 4 MiB.

The `machine` topic is system-wide. A snapshot carries `machine_load` at the subscription cut. While the topic has subscribers, the core on Linux and macOS samples every five seconds and publishes changed samples. `ready` carries nullable CPU utilization (aggregate percent between two samples), used and total RAM in bytes, available and total filesystem bytes for the projects root, and one-minute load average in hundredths. CPU is null while only one sample is available. The other states are `sampling`, `unavailable` for a failed read and `unsupported` on Windows.

`ready.attribution`, when present, includes each registered project's total and its live terminal trees. Agent labels describe a terminal launched directly with the Claude or Codex executable. `unassigned` covers ADE terminal trees without a registered project. `adehq` covers the core and desktop processes running the core's sibling desktop executable. `other` covers remaining processes. Each process contributes to at most one row in the machine breakdown. CPU in each row is hundredths of a percent of all logical CPUs, computed from process deltas over the machine sample interval. CPU time from processes that are absent from either sample contributes only to the system total. RAM is summed resident set size (RSS) in bytes. Shared pages can appear in multiple processes, so RSS and system RAM used measure different things. The core omits `attribution` when it cannot read a process snapshot. Older cores may omit `adehq` or the whole breakdown.

ADE-1150 adds optional `ready.attribution.ram_attribution`. It carries a complete bounded estimate of the named projects' RAM, in bytes, keyed by project ID. Linux measures only the ADE process trees assigned to a registered project. It sums proportional anonymous and shared memory, excluding file-backed memory, within the existing process deadline. On macOS the estimate uses the existing resident counters and may include `adehq_bytes` and `unassigned_bytes`. A missing optional group is part of the system and other remainder. Subtract the measured groups from `ram_used_bytes` to get the remainder. The core omits the entire estimate after an incomplete measurement or when the measured sum exceeds machine RAM used. CPU, total RAM used, and per-process RSS remain available independently. Older cores can omit this field.

On macOS (#37) the same fields come from the Mach host counters and libproc. CPU is the ticks of all CPUs from `host_statistics` with `HOST_CPU_LOAD_INFO`; their 32-bit counters wrap after weeks, and the core carries each one on past its wrap. RAM used is app memory (internal pages less purgeable ones), wired and compressed pages from `host_statistics64` with `HOST_VM_INFO64`, times the page size; RAM total is `hw.memsize`. The load average comes from `getloadavg`. A process's CPU time and RSS come from `proc_pid_rusage` with `RUSAGE_INFO_V2`; its times are in Mach time units, which `mach_timebase_info` turns into nanoseconds, and the core counts machine CPU in nanoseconds too, so a row's share keeps the precision of the process times. A terminal tree is its recorded processes that still run and, while one of them runs, the processes of its session (`getsid`) started no earlier than its root, with their descendants: the rule of a session tree on Linux. Processes of other users and of the system refuse `proc_pid_rusage`; they count in the machine total and in no row, so `other` covers only the user's own processes there ([host_info.h](https://github.com/apple-oss-distributions/xnu/blob/main/osfmk/mach/host_info.h), [vm_statistics.h](https://github.com/apple-oss-distributions/xnu/blob/main/osfmk/mach/vm_statistics.h), [resource.h `rusage_info_v2`](https://github.com/apple-oss-distributions/xnu/blob/main/bsd/sys/resource.h), [libproc.h](https://github.com/apple-oss-distributions/xnu/blob/main/libsyscall/wrappers/libproc/libproc.h), read on 2026-12-24).

### 7.4 Client store pattern

On connect: `hello`, then `events.subscribe {topics: [...], snapshot: true}`; load the snapshot into section-level stores and apply the events that follow. On reconnect to the same `instance_id`: subscribe with the last cursor. On `events.lagged`: subscribe with the notice's cursor (7.2 rule 8). On `cursor_expired` or a new `instance_id`: subscribe with a snapshot. Terminal views attach with `resume` when they still hold the screen, else without.

## 8. Platform interfaces used, and assumptions about ADE-9c

### 8.1 Interfaces used

Names are platform.md's, matching its section 14. This contract calls them and does not restate how they work; where its text describes a mechanism, platform.md's section binds.

| Interface | Used for | Here |
| --- | --- | --- |
| `native(PlatformConfig)`; `PlatformConfig.root_override`, `instance_suffix`, `trace_sinks`; `Platform.trace` | one platform per core; test isolation; stage trace | 1.7, 2.1, 5.5 |
| `CoreLifetime::acquire_instance`, `InstanceGuard` (`set_phase`, `record`), `InstanceRecord`, `InstancePhase`, `notify_ready`, `notify_stopping`, `stop_requested` | lock, instance record, service readiness, ordered stop | 1.2, 1.5, 1.7 |
| `CoreLifetime::start(StartWait)`, `running`, `stop(budget)`, `stop_and_hold(budget)`, `status`; `Started`, `Stopped` | bridge start; offline restore | 1.2, 2.2, 6.5 |
| `CoreLifetime::autostart`, `set_autostart` | Settings start at login switch | 4.2 |
| `Paths::rendezvous`; `LocalIpc::address`, `bind`, `connect`; `IpcListener::accept`; `IpcConnection`, `PeerIdentity` | the local endpoint | 1.2, 2.2, 3.1 |
| `PtySystem::spawn`; `PtyChild { control, input, tree }`; `PtyOutput::bytes`, `settled`, `closed`; `Settled`, `OutputEnd` | terminals, their output and late results | 4.5.3, 4.5.6, 5.1 |
| `PtyInput::write` | the serialized writer | 4.5.5, 5.4 |
| `PtyControl::resize`, `size`, `interrupt_foreground`, `close`, `detach_output`, `state`; `Delivery`, `StopReport`, `TerminalState` | resize, `INT`, close, the generation fence | 4.5.6, 4.5.7, 4.5.9, 5.1 |
| `ProcessTree::identity`, `containment`, `signal`, `try_wait`, `wait`, `unit`, `stop`, `record`; `UnitState::proves_empty` | exit, signals, Git bounds, survivor evidence | 4.4.3, 4.4.8, 4.5.7, 4.5.10 |
| `ProcessSupervisor::spawn_piped`, `find_survivors`, `kill_survivor`, `current`, `boot_id`, `current_user`; `PipedStdio`, `RecordedTree`, `Survivors`, `KillOutcome` | Git, recovery, survivors, reboot evidence, the peer check | 1.6, 1.7, 3.1, 4.4.3, 4.4.8, 4.5.10 |
| `ProcessIdentity`, `BootId` (`parse`, `proves_reboot_since`), `ExitStatus`, `Signal`, `Containment`, `LaunchSpec`, `Environment::set`, `Environment::is_reserved` | wire and store records; reboot evidence; the child's environment | 1.6, 4.1, 4.5.3, 6.3 |
| `Paths::dirs`, `projects_root_default`, `ensure_private_dir`, `empty_dir`, `canonicalize`, `is_within`, `file_id`, `check_slug`, `long_paths`; `CanonicalPath`, `FileId`, `PathRefusal::wire_reason` | paths and identity | 2.9, 4.1, 4.3, 4.4, 6.1 |
| `publish_backup` (with `Paths::sync_file`, `durable_rename`, `sync_dir` inside it) | the migration backup | 6.4 |
| `Shells::default_shell`, `base_environment`, `resolve_program`; `BaseEnvironment`, `EnvSource`, `EnvWarning`; `env_dump_main` | shell, environment, the Git program | 1.1, 4.2, 4.4.3, 4.5.3 |
| `PlatformError::code()` | error mapping | 2.9 |
| `Trace::emit`, `Trace::flush`, `TraceMark`, `Stage::Core` | query and reply markers; the last flush of the ordered stop | 1.5, 5.5 |

Not used by the core in S1: `SecretStore`, `Sandbox`, `Paths::case_sensitivity`, `Paths::bundled_exe` (the desktop shell card's), `Shells::available`, `ProcessTree::members` (records, `unit` and `StopReport` carry what 4.5.10 needs). The desktop shell owns `CoreLifetime::install` and `uninstall`.

### 8.2 Assumptions and their status

Each is a lead decision that platform.md had to apply, or a need this contract adds. "Met" names the platform.md section that meets it.

| # | Assumption | Source | Status |
| --- | --- | --- | --- |
| A1 | `acquire_instance` does not wait; `AlreadyRunning` carries the holder's pid when readable and the endpoint. | lead decision 1 | met (1.2, 3.1); `Started::AlreadyRunning` now carries the whole `InstanceRecord` |
| A2 | `CoreLifetime::start` is idempotent and retries contention within a stated bound. | lead decision 1 | met (`START_BOUND` 10 s, 3.1, 3.2) |
| A3 | A missing runtime directory is a typed error with no `/tmp` fallback; on Linux a 0700 directory, a 0600 socket and a mandatory peer UID check. | lead decision 2 | met (`RuntimeDirUnavailable`, 2.1, 2.3, 2.4) |
| A4 | Linux unit `Type=notify` and `KillMode=mixed`; a stop timeout above 1.5's 18 s; no restart after exit status 3, 4 or 5. | lead decision 4; this contract | met (`RestartPreventExitStatus=3 4 5`, `TimeoutStopSec=45`, 3.2, 3.3) |
| A5 | Signals `Interrupt`, `Hangup`, `Terminate`, `Kill` on every OS, with `INT` reaching the foreground process group. | lead decision 5 | met (1.6); Windows `TERM` is `Unsupported` and Windows `INT` is `Delivery::AsInput(0x03)`, both handled in 4.5.7 |
| A6 | One tagged `ExitStatus`. | lead decision 6 | met (1.3); forwarded with its four variants (4.1) |
| A7 | A bounded input write with one owner; views never reply. | lead decision 7 | met (`PtyInput::write` with `wait`, 1.4, 1.4.1); replies go through that writer (5.4) |
| A8 | Serialisable `RecordedTree`; `find_survivors` and `kill_survivor`; completeness stated per containment. | lead decision 8 | met (1.5, 1.5.2); on macOS the core kills no survivor in S1 (4.5.10) |
| A9 | `canonicalize`, `is_within`, a stable text form of `FileId`, and a slug check equal to 4.1's rule. | lead decision 10 | met (4.1, 4.3, 4.4); a changed file id at the same path is unverified on every OS (platform.md 4.3), and the core re-verifies it by reconciliation only (4.1) |
| A10 | Non-UTF-8, UNC and device paths refused with a typed `PathRefusal`. | lead decision 10 | met (`UnsupportedPath`, 4.3); the wire reason comes from `PathRefusal::wire_reason` (1.2), as 2.9 says |
| A11 | `base_environment` reports whether it fell back, and why. | this contract (4.2) | met (`BaseEnvironment`, 5.1) |
| A12 | A durable publication of a new file in the state directory. | this contract (6.4) | met by `publish_backup` (4.9) over `durable_rename` (4.8); on Windows the final name is not documented as durable, which 6.4 covers with `last_backup_missing` |
| A13 | Who sets the terminal variables of platform.md 5.4. | this contract | met (5.4): the core sets `TERM`, `COLORTERM` and `TERM_PROGRAM`; `base_environment` applies the locale fallback and sets no terminal variable; 4.5.3 follows |
| A14 | `PtyOutput` calls come from one thread in output order, `closed` once and last. | platform.md 1.4 | met |
| A15 | `PtyControl::close` is bounded by `grace + 4 s` and includes the drain, from which 1.5's 18 s (trace flush included) is built. | platform.md 1.4.3 | met |
| A16 | One mapping from platform codes to wire codes. | platform.md 1.2.1 | met: platform.md 1.2.1 gives meanings only, and 2.9 is the one mapping |
| A17 | `SHUTDOWN_BUDGET` is derived from this contract's stop bound. | platform.md 3.2 | met: 35 s is above 1.5's bound of 18 s, the final `Trace::flush` included |
| A18 | A boot identity whose change proves a reboot, with an explicit unknown. | lead decision 18 | met: `BootId { Known, Unknown }`, `ProcessSupervisor::boot_id()`, `BootId::proves_reboot_since` (1.3, 1.5); Windows is always `Unknown` |
| A19 | The lock holder writes one instance record (pid, process identity, endpoint, core version), and stopping checks that identity before signalling, including for a core in another session of the same user. | lead decision 19 | met: `InstanceRecord` with `InstancePhase`, `running`, `stop`, `stop_and_hold` (3.1); a Windows core in another session gives `PermissionDenied` before any signal (3.3), and whether the global stop event reaches it is platform.md's open item for W2 |
| A20 | The backup procedure of lead decision 17 is defined once in platform.md, with the file flush each OS needs. | lead decision 17 | met: `publish_backup` (4.9), with the core's `VACUUM INTO` and verification as callbacks (6.4) |
| A21 | `PtyInput::write` reports exactly the bytes the OS accepted, also when a Windows write is cancelled at its deadline; when the outcome cannot be known, the terminal's input ends with a defined error. | this contract (4.5.5, `written`) | met: exact counts, `InputUnsettled { len }` and a late `Settled::Input` (1.4, 1.4.3); how long a cancel takes to settle is platform.md's open item for W1 |
| A22 | `none` only on proof (a cgroup or a job), never in session mode; recovery separates what may be killed from what is only evidence. | lead decision 16 | met: `UnitState::proves_empty`, false for the macOS `SessionEmpty`, and the evidence table (1.5.1); `Survivors { exact, related, complete }` (1.5) |
| A23 | Nothing of an old generation reaches the core after its `final_seq`, and a late resize result is reported. | this contract (4.5.6, 5.1) | met: `PtyControl::detach_output` and `PtyOutput::settled` with `Settled::Resize` (1.4, 1.4.3) |
| A24 | Every tree of one platform instance gets the same containment kind, and a launch that cannot be contained fails instead of falling back; after a core crash every tree the old instance had in a job has ended, and every tree it had in a cgroup has ended before the systemd user unit runs again. | lead decision 16; this contract (4.5.10, "Unrecorded launches") | met by platform.md 1.2 (`Containment` is fatal for a launch), 1.5.1 (one mode per OS and supervisor) and 1.5.2 (`Job`: closing the last handle terminates all associated processes, no breakaway; `Cgroup`: "a crashed core's unit is stopped, its processes killed, before the restart"). platform.md 1.5.1 sets when a recorded cgroup counts as empty; this rule does not use a recorded cgroup |

## 9. Mapping to the build plan

### 9.1 S1 cards and the sections they implement

| S1 card (platform cards from platform.md section 10) | Sections |
| --- | --- |
| Core service and supervisor | 1, 2, 3.1, 4.1, 4.2, 4.6, 7 |
| PTY manager with replay | 4.5, 5 |
| SQLite store | 6, 2.8 |
| Git and worktrees | 4.4, 1.7 step 5 |
| Projects registry | 4.3 |
| UI shell and terminal view | 2.2 (the client side of the bridge), 2.3, 5.2-5.5 (client rules), 7.4 |
| e2e harness | 2.1 (loopback carrier), 2.10, the fixtures of 5.5 |
| Contract and repository skeleton, gate and CI, `cfg` guard | ADE-9a; the examples of 2.10 feed its conformance job |
| Platform cards P0, L1, L2, W1-W4, M1-M4 | section 8; platform.md section 10 lists eleven. |

Supervisor and Git cards share only 2.8 and section 6; the UI cards need 2.2-2.4, section 5 and section 7.

### 9.2 Requirements covered

Each S1 requirement this contract covers is stated in the section that implements it. 9.1 maps the cards to those sections, and 9.3 lists the checks this contract leaves to other cards.

### 9.3 Prerequisites and checks this contract does not perform

| Item | Owner | Evidence or status |
| --- | --- | --- |
| Build go | the owner; recorded by the PM | given |
| Prototype measurements before S1 | development | done |
| Reviews | the lead: a fresh-context review of each S1 critical and implementation card | every S1 card is reviewed on its own before it merges |
| The gate: static checks, unit tests, e2e on the built app, a secret scan of the whole history, Rust and npm licence checks | ADE-9a (skeleton, gate and CI) | on GitHub-hosted runners: the whole gate on Linux, checks and unit tests on Windows and macOS |
| Fresh checkout | ADE-9a: a clean clone builds and passes the gate on CI | this contract's part: an empty state directory creates store version 1 (6.2 step 1) |
| Responsive project shell: Playwright captures in Chromium and WebKit at phone, tablet and desktop widths, with the e2e harness's phone checks | UI shell card and e2e harness card | runs over the loopback carrier (2.1); unchanged by this contract |
| Native smoke through WebdriverIO's Tauri service | e2e harness card on Linux; W4 on Windows; M4 prepares the macOS script, which does not run until a Mac exists (platform.md section 10) | unchanged |
| Real TUI rendering and keyboard on the native lane | PTY card and e2e harness, on the test machine | this contract gives the snapshot fidelity test (O11) and the reply fixtures (5.5) |
| Rendering with the display off and after it wakes | e2e harness on the test machine, in a real session | this contract gives the per-view bound (5.3) |
| macOS: children's LAN access attributed to ADE | M4 writes the test; it runs when a Mac with a signed build exists, S9 at the latest (platform.md 11.2 and 14) | not part of this contract; terminal children start from the core (4.5.3), which is what the test needs |
| Platform card count | the lead | eleven, platform.md section 10 |
| Windows ten-terminal smoke (ADE-9d; lead decision 15) | W1 and W4 | this contract's part: the reply path, fixture (e) of 5.5 |

## 10. Open choices

| # | Choice | Recommendation |
| --- | --- | --- |
| O1 | A terminal holder process separate from the core, so terminals survive a core crash or upgrade (`docs/product.md` item 12). | Not in S1: the core holds the PTYs. Before S7 ships upgrades, add a handover of PTYs to the new core on upgrade, because a package upgrade restarts the core and today that ends every terminal. |
| O2 | Persist terminal output (last screen or scrollback) across a core restart. | Off in S1, since output can hold secrets. Later as an opt-in bounded history in the state directory, per terminal. |
| O3 | Lingering, so agents keep running after logout. | ADE does not enable it. The UI says that logout stops terminals unless an administrator has turned lingering on (platform.md 3.3). The owner decides whether ADE offers it. |
| O4 | Registering a repository outside the projects root. | Refused in S1 (`path_outside_root`), keeping one projects folder (`docs/product.md`); S5's "existing code" path can move or clone it in. |
| O6 | "Pushed" judged from remote-tracking refs as last fetched (4.4.5). | S1 stays offline and names the ref and commit in the evidence. Removing a worktree on cached evidence keeps its branch, so no commit becomes unreachable; deleting the branch needs its commits in the project's main branch, the local one or the remote one as last fetched (4.4.5 step 8, with the way back). A later card adds a fetch with the owner's Git credentials before removal; with it, "pushed" can be verified against the remote and could also allow branch deletion. |
| O8 | Who may resize a PTY two views share. | One size owner per terminal, a `control` attachment: the first to attach, then whoever last claimed the size by input or by `terminal.resize` with `claim`. Others store a wanted size and draw the PTY's size. When the owner leaves, the most recently active `control` attachment whose connection is open and whose device is not revoked takes over and its wanted size is applied. Attaching and reconnecting never claim. One lock per terminal orders every ownership change and resize (4.5.6). This replaces last writer wins, under which a phone and a desktop resized the PTY in turn and the phone's columns stayed after it left (ADE-72). |
| O9 | Raw bytes across the Tauri bridge (2.2). | Raw request bodies into the bridge; raw channel messages out if the bridge card qualifies them in every webview engine, else base64 text inside the bridge only. The protocol does not change. |
| O12 | Answering more terminal queries (colour queries OSC 10 and 11, mode reports, XTVERSION). | Only the five of 5.5: the four of S1 and the state of mode 2026, which Claude Code asks for at its start before it repaints in one piece (ADE-459; the fixture is in the tests of `pty/screen.rs`). Add each further one with a fixture when a program ADE runs needs it. |
| O13 | With session containment (macOS, Linux without systemd) every generation ends `possible` (lead decision 16), so in S1 every worktree that had a terminal cannot be removed through ADE until the next proven reboot (lead decision 21), and on macOS the core kills no survivor (4.5.10). | Accept in S1, where macOS has no runtime lane and Linux runs under the user unit; revisit with platform.md 12.1 option (c) in S9. |

O7 (the e2e transport) is settled in 2.1; O10 (`XDG_RUNTIME_DIR` unset) is settled by lead decision 2.

Two rules stated here on purpose. Page events, terminal streams and requests share one connection, because the desktop path is a local socket through the Tauri bridge, where server-sent events do not apply, and one ordered connection is what gives guarantee 3 of 7.2; the three kinds stay separate inside it (`evt`, binary frames, `req` and `res`). A worktree is removed only when its branch is merged or pushed, judged offline in S1 (4.4.5, O6), while deleting the branch as well needs it merged into the project's main branch, here or as last fetched, because a working branch on the remote is rewritten and deleted freely, and cached evidence of it could otherwise delete the last name of its commits.

## 12. Open items

Items an implementation card closes, each named as an acceptance item of that card (lead decision 20). None of them can lose stored data, weaken a security check or block an S1 acceptance path; those are settled in the sections above.

| # | Item | Card | Acceptance item |
| --- | --- | --- | --- |
| OI1 | The removal confirmation shows the ignored files that `worktree_has_ignored` names and sends a new request with its `digest` (4.4.5, "Last check"). | UI shell | A UI test with a worktree holding an ignored `.env`: the confirmation lists it, and removal happens only after the owner agrees. |
| OI2 | The behaviour cases R1-R12 of 2.10. | the card named in each row | Each case is a test in that card's suite and passes on the Linux CI runner. |
| OI3 | An unsettled Windows write (4.5.5). | PTY manager with W1 | The Windows fixture that cancels writes (platform.md section 15, `pty_input_cancel_races`) also checks that an unsettled write fails with `pty_io` and `details.unsettled`, that the core closes the terminal, and that a late `Settled::Input` is logged. |
| OI4 | Where a late `Settled::Input` count is accounted when the response already reported `written` and `unsettled` (4.5.5). The error response stays as sent. | PTY manager with W1 | The terminal's log entry and its input counter (the count the PTY card keeps for the terminal's diagnostics) add the settled count; the W1 cancel fixture checks both. |
| OI5 | A visible recovery path for a Git step that stays `possible` in session containment. In S1 the only path is a proven reboot, which clears the flag (4.5.10); a forced removal is OI6. | Git and worktrees with L1 and M1 | The worktree view names the fenced operation, says what the owner can do, and a test in session containment reaches a removable or `ready` row without editing the store. |
| OI6 | Owner-forced removal of a worktree whose survivor evidence is `possible` (lead decision 21). S1 has none: `force_survivors`, the forced stop and kill and any waived flag were dropped. | A later stage with its own contract (team controls, S3) | That contract binds the owner's consent to one admitted operation, keeps the survivor guard while the checkout remains, kills only `exact` identities, and runs the ignored-file check after any stop and immediately before Git. |

## 11. Sources read on 2026-12-08

Every source below was read on that day.

- Git: [git](https://git-scm.com/docs/git) (`GIT_TERMINAL_PROMPT`, `GIT_OPTIONAL_LOCKS`, `--no-optional-locks`), [git-worktree](https://git-scm.com/docs/git-worktree) (porcelain format, `-z`, `--lock`, `remove`), [githooks](https://git-scm.com/docs/githooks) (`post-checkout` after `worktree add`), [git-config](https://git-scm.com/docs/git-config) (`core.hooksPath`, `submodule.recurse`), [gitattributes](https://git-scm.com/docs/gitattributes#_filter) (filter drivers from configuration), [git-rev-parse](https://git-scm.com/docs/git-rev-parse), [git-status](https://git-scm.com/docs/git-status) (porcelain v2, background refresh), [git-merge-base](https://git-scm.com/docs/git-merge-base) (`--is-ancestor` exit codes), [git-branch](https://git-scm.com/docs/git-branch) (`-d`, deletion with the reflog), [git-update-ref](https://git-scm.com/docs/git-update-ref) (`-d` with the old value), [git-check-ref-format](https://git-scm.com/docs/git-check-ref-format) (`--branch`); Git for Windows, [long paths](https://gitforwindows.org/git-cannot-create-a-file-or-directory-with-a-long-path) (`core.longpaths`).
- SQLite: [VACUUM INTO](https://sqlite.org/lang_vacuum.html#vacuuminto) (consistent snapshot, fsync with `synchronous` NORMAL or FULL), [PRAGMA](https://sqlite.org/pragma.html) (`user_version`, `application_id`, `integrity_check`, `foreign_keys`, `foreign_key_check`, `synchronous`, `journal_mode`), [WAL](https://sqlite.org/wal.html) (network file systems, read-only databases, the WAL as part of the database), [URI filenames](https://sqlite.org/uri.html) (`mode=ro`), [STRICT tables](https://sqlite.org/stricttables.html), [transactions](https://sqlite.org/lang_transaction.html); source: [vdbe.c](https://www3.sqlite.org/matrix/ev/src/vdbe.html#l7945) (no change into WAL inside a transaction).
- Tauri 2: [calling the frontend (channels, event system)](https://v2.tauri.app/develop/calling-frontend/), [calling Rust (raw request, `ipc::Response`)](https://v2.tauri.app/develop/calling-rust/).
- xterm.js: [Terminal.write](https://xtermjs.org/docs/api/terminal/classes/terminal/#write) (the callback), [IParser](https://xtermjs.org/docs/api/terminal/interfaces/iparser/) (`registerCsiHandler`, handler order and return value).
- Protocols and formats: [RFC 6455 WebSocket](https://www.rfc-editor.org/rfc/rfc6455), [RFC 9562 UUID](https://www.rfc-editor.org/rfc/rfc9562) (UUIDv7 layout), [RFC 8785 JSON Canonicalization Scheme](https://www.rfc-editor.org/rfc/rfc8785), [RFC 3339 date and time](https://www.rfc-editor.org/rfc/rfc3339), [JSON Schema 2020-12](https://json-schema.org/draft/2020-12) (core section 11.3, `unevaluatedProperties` and in-place applicators).
- Platform behaviour is cited from `docs/contracts/platform.md` (ADE-9c), which carries its own primary sources; this contract does not restate the Linux, systemd and XDG mechanisms.

## 13. S2 additions: feature `agents` (ADE-15)

Task ADE-15, 2026-12-09. `docs/contracts/adapters.md` gives the meaning of everything below; this section names what changes in this contract. The definitions are in `common.schema.json`, in the block whose names start with `Adapter` or `adapter_`. The request, response and notification wrappers, the event definitions and their conformance examples are not in the schemas yet: they come with the S2 core card (adapters.md 11, S2-1), together with the Rust types, because the conformance test needs both for every wrapper.

### 13.1 Feature and operations

The feature name is `agents` (2.7). A core sends nothing of this section, and dispatches none of these operations, on a connection that did not negotiate it; there they stay `unknown_op` (2.6 step 2). Columns as in 4.1.

| Operation | Family | Class | Target | Idempotency | Args / result `$defs` (common) |
| --- | --- | --- | --- | --- | --- |
| `agent.start` | agents | write | project | `op_id` | `adapter_start_args` / `adapter_start_result` |
| `agent.refused_start.get` | refused_starts | read | refusal, local owner and eligible paired phone only | none needed | `refused_start_args` / `{start: refused_start_intent}` |
| `agent.refused_start.dismiss` | refused_starts | write | refusal, local owner and eligible paired phone only | by value, no `op_id` | `refused_start_args` / `{}` |
| `agent.relaunch` | agents | write | role | `op_id` | `adapter_relaunch_args` / `adapter_relaunch_result` |
| `agent.stop` | agents | write | role | `op_id` | `adapter_stop_args` / `adapter_stop_result` |
| `agent.usage` | agents | read | project, role or none | none needed | `adapter_usage_args` / `adapter_usage_result` |
| `agent.client_prompts` | agents | read | project | none needed | `agent_client_prompts_args` / `agent_client_prompts_result` (adapters.md 2.1.3) |
| `agent.question` | agents | read | terminal, owner and paired phone only | none needed | `agent_question_args` / `agent_question_result` (4.5.16) |
| `agent.answer` | agents | input | terminal, owner and paired phone only | at most once | `agent_answer_args` / `agent_answer_result` (4.5.16) |
| `agent.go_on` | agents | control | terminal, owner and paired phone only | by value | `agent_go_on_args` / `agent_go_on_result` (4.5.18) |
| `dialogue.read` | agents | read | role (through its tab) | none needed | `dialogue_read_args` / `dialogue_read_result` (adapters.md 13) |
| `dialogue.turn` | agents | read or write by action | role (through its tab), owner only | submission UUID | `dialogue_turn_request` / `dialogue_turn_response` in the agents schema (adapters.md 13.6) |
| `role.list` | agents | read | project or none | none needed | `adapter_role_list_args` / `adapter_role_list_result` |
| `role.remove` | agents | write | role | `op_id` | `adapter_role_remove_args` / `adapter_role_remove_result` |
| `role.recovery.set` | agents | write | role | by value | `role_recovery_set_args` / `role_recovery_set_result` (recovery.md, owner only) |
| `role.recovery.history` | agents | read | role | none needed | `role_recovery_history_args` / `role_recovery_history_result` (recovery.md) |
| `adapter.report` (`ntf`) | agents | input | terminal | at most once | `adapter_report_args` / none |

A role's operations run in its serial order, and their spawn and close steps are those of 4.5.3 and 4.5.9; admission records the role, its terminal and the generation in the scope (2.8). The role is a new scope kind for S12's grants (3.2); S2 adds no grant kinds, since every S2 principal is the owner. The owner's paired devices (3.3, 3.4) negotiate `agents` as the desktop window does, so the phone starts and stops the project's agent too (ADE-65). `sandbox` (4.3) and `adapter.report` stay on the local endpoint (3.1), where the forwarder runs: a report from another connection is dropped as from a connection without the feature.

On `agent.relaunch`, omitted `model` and `effort` keep the role's saved settings when the client stays the same. A string replaces that setting. An explicit JSON `null` clears it so the client chooses its default. On a client change there is no saved model or effort to inherit from the previous client.

### 13.2 Entities and events

- `Terminal.agent` (`AdapterBinding`): present exactly when the terminal is a role tab (adapters.md 1.1). Its optional `model_change` is for OpenCode 2 (adapters.md 6.8). `Terminal.accounts` is ADE-14's.
- `Project.agent_mode` (`AdapterAgentMode`): `single` or `team` (adapters.md 9).
- `AdapterRole`: the role entity.
- Topic `roles` (`AdapterTopic`): `role.added` and `role.updated` with `adapter_role_data`, `role.removed` with `adapter_role_removed_data`. Agent state changes publish `terminal.updated` and `role.updated`, coalesced to at most four per second per role (7.1). `terminal.dialogue_updated` (`dialogue_updated_data`, topic `terminals`) tells that a role tab's session file grew (adapters.md 13.4); it carries a size and no text.

Refusal changes publish the normal `terminal.updated` for each affected display tab, or `role.updated` for a roster-only target. `terminal.added` and `terminal.updated` share the existing `terminal_upserted` body. `role.added` and `role.updated` both use `adapter_role_data`. Apply the same per-connection projection to both names of each pair, to list and read replies, to initial and resync snapshots, to live delivery and journal replay, and to any other reply or event that embeds a `Terminal` or `AdapterRole`. A page without `refused_starts` receives the existing names and payloads with `refused_starts` and the derived `start_refused` wait omitted. It still receives any pre-existing primary wait. This also applies to older pages that negotiated every earlier feature.

**Read waiting mail.** With the negotiated feature the owner can send `agent.relaunch` with `session: "resume"`, `expect_generation`, `expect_account_id` and `read_mail` set to the current verified vendor session ID. A request with that combination and its `role_id` is valid. An account selection, launch prompt, model or effort override, forced/fresh launch, grace or wait override, mode/profile/client override, plan rerouting, handover or recovery override makes it invalid. Ordinary approval and same-account limit-confirmation terms keep their existing shape. The role terminal and account are looked up again under the lifecycle fence. Successful settlement with the original generation means the letters were already taken or its open wait covers them. A successful replacement means the process started with the first mailbox message. Delivery to the agent is still reported by the mail path. Repeating the operation ID uses the existing receipt.

### 13.3 Errors

`AdapterErrorCode`:

- `role_running`: not retryable, not admitted.
- `single_agent_project`: not retryable, not admitted.
- `not_resumable`: not retryable. `details.reason` is `pending`, `unverified`, `missing`, `lease_held` (adapters.md 5.1, I4), `client_too_old`, when the client is below the version that can resume the session or its version is unknown (adapters.md 4.1, 4.4, 4.5 "Version"), `hooks_disabled`, when the client's settings switch its hooks off (adapters.md 4.1, 4.4 "Hooks off"), both with the client in `details.client`, or `outside_authority`, when the owner gave the session to an outside launcher (recovery.md). An ended generation with `survivors: possible` can release its conversation lease with stored session-end proof under adapters.md I4. `lease_held` carries `terminal: {id, client, position}` when a plain terminal has the conversation open (adapters.md I4); it is named as its tab is, for example "Codex · 3" for position 2. Not admitted when a check before the stop fails. `lease_held` at the spawn after an `agent.relaunch` stop is admitted: the stop took effect, and the tab stays `exited`.
- `session_busy`: retryable once the other generation ends, not admitted.
- A mailbox press can return `permission_denied` with `reason: "owner_only"`, `unsupported` with `what: "read_waiting_mail"`, `generation_mismatch`, `not_resumable` with `session_mismatch` or `source_not_settled`, `conflict` with `account_changed`, or `not_idle` with `draft_possible`, `queued_input` or no reason for a busy source. The existing same-account payer, limits and approval answers still apply.
- `role_tab`: not retryable, not admitted. Returned by `terminal.close` and `terminal.respawn` on a role tab, which `role.remove` and `agent.relaunch` replace.
- `not_idle`: retryable, admitted. `agent.relaunch` with `wait_ms` above 0 saw no confirmed idle in time, and the generation keeps running (adapters.md 6.1, 8).

 A launch that fails after admission fails the operation with `spawn_failed` (4.5.3) and leaves the role's binding unchanged.

### 13.4 Store

One migration step to schema version 4, after ADE-14's version 3 (accounts.md 7), under the rules of 6.4:

```sql
CREATE TABLE roles (
  id TEXT PRIMARY KEY,
  project_id TEXT NOT NULL REFERENCES projects(id),
  key TEXT NOT NULL,                  -- slug rule of 4.1
  title TEXT NOT NULL,
  client TEXT NOT NULL CHECK (client IN ('claude_code','codex','qwen_code','antigravity')),
  model TEXT,                         -- saved accounts per client: role_accounts (accounts.md 3.4)
  effort TEXT,
  worktree_id TEXT REFERENCES worktrees(id) ON DELETE SET NULL,  -- null: the main worktree
  session TEXT,                       -- JSON AdapterSession, the bound vendor session
  history TEXT NOT NULL DEFAULT '[]', -- JSON array of AdapterSession, newest first, at most 20
  state TEXT NOT NULL,                -- AdapterState or 'never_started'
  state_since INTEGER,
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  removed_at INTEGER
) STRICT;
CREATE UNIQUE INDEX roles_live_key ON roles(project_id, key) WHERE removed_at IS NULL;
ALTER TABLE terminals ADD COLUMN role_id TEXT REFERENCES roles(id);
CREATE UNIQUE INDEX terminals_role ON terminals(role_id) WHERE role_id IS NOT NULL;  -- adapters.md I1
ALTER TABLE generations ADD COLUMN launch TEXT;  -- JSON: client, account_id, program, args with the prompt as <prompt>,
                                                 -- env names, model, effort, session mode and id (adapters.md 2.1 step 5)
ALTER TABLE projects ADD COLUMN agent_mode TEXT NOT NULL DEFAULT 'single' CHECK (agent_mode IN ('single','team'));
CREATE TABLE usage_buckets (
  terminal_id TEXT NOT NULL,
  generation INTEGER NOT NULL,
  session_id TEXT NOT NULL DEFAULT '',  -- '' before the session is bound
  model TEXT NOT NULL DEFAULT '',
  hour INTEGER NOT NULL,                -- start of the UTC hour, ms
  project_id TEXT NOT NULL,
  role_id TEXT NOT NULL,
  client TEXT NOT NULL,
  account_id TEXT,
  input_tokens INTEGER NOT NULL,
  cache_read_tokens INTEGER NOT NULL,
  cache_write_tokens INTEGER NOT NULL,
  output_tokens INTEGER NOT NULL,
  reasoning_tokens INTEGER,
  cost_usd_estimate REAL,
  source TEXT NOT NULL CHECK (source IN ('transcript','session_file','statusline','hook')),
  PRIMARY KEY (terminal_id, generation, session_id, model, hour)
) STRICT;
CREATE INDEX usage_buckets_project_hour ON usage_buckets(project_id, hour);
-- role_accounts (accounts.md 7) gains its foreign key: SQLite cannot add one to an existing table,
-- so the step rebuilds it by https://sqlite.org/lang_altertable.html#otheralter. It copies nothing:
-- before this step no role exists, so the table must be empty (below).
DROP TABLE role_accounts;
CREATE TABLE role_accounts (
  role_id TEXT NOT NULL REFERENCES roles(id) ON DELETE CASCADE,
  client TEXT NOT NULL,
  account_id TEXT NOT NULL REFERENCES accounts(id),
  PRIMARY KEY (role_id, client)
) STRICT;
CREATE TABLE usage_records (            -- adapters.md 7 rule 4: each vendor record counted once
  client TEXT NOT NULL,
  session_id TEXT NOT NULL,
  record_id TEXT NOT NULL,              -- Claude message.id, Codex TokenUsageRecord.response_id
  counted_at INTEGER NOT NULL,
  PRIMARY KEY (client, session_id, record_id)
) STRICT;
CREATE TABLE adapter_cursors (
  terminal_id TEXT NOT NULL,
  generation INTEGER NOT NULL,
  path TEXT NOT NULL,                   -- the session file read (adapters.md 5.1)
  boundary INTEGER NOT NULL,            -- the file's length before the spawn (adapters.md 7 rule 3)
  read_bytes INTEGER NOT NULL,          -- bytes read so far, starting at boundary
  PRIMARY KEY (terminal_id, generation, path),
  FOREIGN KEY (terminal_id, generation) REFERENCES generations(terminal_id, n) ON DELETE CASCADE
) STRICT;
```

The migration gives every existing project `agent_mode = 'single'` and creates no roles.

Invariant for `role_accounts`: in schema version 3 only an S2 role or a role's account move writes it (accounts.md 3.4, 5.4), and no role exists before this step. Before the rebuild the step runs `SELECT EXISTS (SELECT 1 FROM role_accounts)`. If a row exists, the migration fails like any failed step of 6.4: the transaction rolls back, the store stays at version 3 and the core is degraded. No rows are filtered away. S2-1 tests this with a populated version 3 store, and with a version 3 store whose `role_accounts` has a row.

One transaction per batch adds the `usage_records` rows, adds to `usage_buckets` and advances `adapter_cursors.read_bytes` (adapters.md 7 rule 5). The reader starts at its generation's `boundary`. A final drain (adapters.md 7 rule 3) runs before the next `boundary` is recorded, when a generation ends, and at start-up for `lost` generations. An ended generation's reader stops at its last observed length or the next generation's `boundary` on the same path, whichever comes first. Start-up retries incomplete observed ranges.

Retention:

- `usage_buckets` rows stay 400 days from their UTC hour and `usage_records` rows stay 400 days from `counted_at`, independent of the 90 days of closed terminals (6.6), because «Расход» compares months.
- `adapter_cursors` rows go with their generation (the foreign key). A role tab is not closed while its role exists (adapters.md I3), so 6.6 never deletes it early.

### 13.5 Locations

`state/agents/<terminal id>/<generation>/` holds the per-generation files of adapters.md 2.2, created with `Paths::ensure_private_dir` before the spawn and deleted when the generation ends; start-up deletes those of generations that ended. OpenCode 2's rules lie beside these folders and go with the last of them (adapters.md 2.2). Nothing else is added to the directories of 6.1.

### 13.6 Changes to S1 rules

- 2.4, frame kinds: `adapter.report` is a second `ntf` beside `stream.ack`, only on a connection with the feature; without it the core drops it as an unknown `ntf`.
- 2.7: `agents` is an optional feature of protocol 1, like those S7 and S12 add.
- 4.5.1: a terminal whose `agent` field is present is a role tab; adapters.md 1.2 adds its invariants.
- 6.1: the state directory gains `agents/` (13.5).
- 7.1: the topic `roles` (13.2) joins the table.
- 1.1: `ade-core --ade-hook <source>` is a second probe-like mode, dispatched by `main()` before the lock, like `--ade-env-dump` (adapters.md 3).
- 1.6 and 1.7: role tabs come back `lost` with their role, binding and vendor session id. Start-up resumes no agent, and it drains the session-file readers of `lost` generations (adapters.md 7 rule 3); the owner's Resume is `agent.relaunch` (adapters.md 10). A `lost` generation whose survivors are `possible` (4.5.10) keeps the session lease of adapters.md I4 until the flag clears.
- 4.3, `project.remove`: its refusal while any terminal of the project is `starting` or `running` (`project_has_live_terminals`) already covers running roles. When it proceeds, it also marks the project's roles removed in the same transaction that closes their tabs, so no role outlives its tab (adapters.md I3, 8). This holds whether or not the connection negotiated the feature, since the rule protects the store.
- 2.4 and 2.6 for `adapter.report`: the core accepts it only while the named generation is live; one that arrives after the generation ended is dropped and counted (adapters.md 3).
- 3.1, "Cutoff": superseded by decision 45 (no security machinery beyond the real need). S2 launches role processes without a role sandbox on every OS, and they reach the endpoint as the owner through `peer`, as anything typed into an ADE terminal already does. They gain little by it: they run as the owner's user and can already read and change what the owner can. S12's per-role operation sets, where S12 still wants them, replace `peer` for roles with S12's own schemes.
- 4.5.9 and 4.5.11: `terminal.close` and `terminal.respawn` on a role tab give `role_tab` (13.3) on a connection with the feature, and `conflict` without it.

## 14. Client icons (ADE-23e)

Every screen that names an agent client shows a 16 px mark before the name, smaller than ADE's own mark. The public tree ships a vendor's own unmodified mark only for a client ADE starts and only where the vendor's published terms allow it: today OpenAI's Blossom for Codex. Every other client gets a neutral letter drawn for ADE: Claude, Gemini, Antigravity and Qwen until their owners agree in writing, GitHub Copilot CLI and Cursor until ADE starts them. `ui/src/clients/marks/SOURCES.md` names the file's source and terms. An image that fails to load, a damaged icon file say, gives way to the shipped mark. A machine can show the real icons from a folder outside the repository; the UI asks the core for them, so the window and a paired phone show the same ones.

### 14.1 The folder

`<data>/client-icons/` (6.1): on Linux `$XDG_DATA_HOME/ade/client-icons`, by default `~/.local/share/ade/client-icons`; on macOS and Windows the data directory platform 4.2 gives. The core never creates or writes it. File names are `<client>.svg` or `<client>.png`, where `<client>` is a `ClientIconId`: `claude_code`, `codex`, `qwen_code`, `antigravity`, `gemini_cli`, `copilot_cli`, `cursor`. Links are followed.

The core reads the folder once at start, after `Paths::dirs()` and before it serves, and keeps the result until it stops; a changed file shows after the next start. For each client in that order it takes the SVG if usable, else the PNG. A file is usable when it opens as a regular file of 1 to 262,144 bytes and is what its extension says: a PNG starts with the PNG signature, an SVG is UTF-8 that contains `<svg`. A missing folder, a missing file and an unusable one are all skipped without an error; the UI then keeps the mark it ships. Nothing else in the folder is read.

### 14.2 `account.client_icons`

Part of the `accounts` feature (accounts.md 6.2): read, target none, none needed. `{}` returns `{icons}`, at most one `ClientIcon` per client in `ClientIconId` order: `{client, media_type, data}`, where `media_type` is `image/svg+xml` or `image/png` and `data` is base64 of the file. Seven icons at the size limit come to about 2.45 MB of base64, inside `max_frame_bytes` (4 MiB, 2.4). No errors beyond those any operation can return, no events. A paired device gets it with the other accounts operations (3.3, 3.4).

The UI asks once per connection and shows each icon as a `data:` URL in an `img` element, never as inline markup, so an SVG from the folder runs no script. The desktop window's content security policy allows `img-src 'self' data: blob:` for icons and local attachment previews. A core without the feature or without the operation leaves the shipped marks.

### 14.3 Account model lists

The protocol-1 feature `account_model_catalog` requires `accounts` and is available to the local owner and the owner's paired devices (3.3 and 3.4). The schemas are in `accounts.schema.json` and `common.schema.json`.

| Operation | Family | Class | Target | Idempotency | Args / result |
| --- | --- | --- | --- | --- | --- |
| `account.model_options` | accounts | read | project or none | none needed | `model_options_args` / `account_model_options_result` |
| `account.model_options_refresh` | accounts | write (stores the catalogue) | account | by value | `account_model_options_refresh_args` / `account_model_options_result` |

`account.model_options` uses the selection arguments and precedence of `account.resolve` plus the optional negotiated `passive` flag, without launch admission, quota checks or fallback to another account. It reads local metadata and the last accepted snapshot. It starts no network discovery or sign-in. For a Codex cache candidate with an unverified executable it can run the local version check described below. The same check runs for a Codex account, created or kept, that lacks an approval of ADE's launch hooks: `codex_hooks_question: true` says that the next start there opens Codex's own question about them (homes.md 3.2). The field is absent when no question will come, so an account with all three hooks approved and a Codex older than 0.178 have none. An account whose folder was replaced has none either: nothing starts there, and the approval saved in that folder is not read. With `passive`, and in a refresh with `if_stale`, no check runs, and the field is also absent while the version of the executable is not known. With the feature enabled, a request with no resolved account returns an empty list and no account default. Existing account scope, client mismatch and authorization errors apply. Before negotiation, the response keeps the original three fields and refresh returns `unknown_op`. The legacy response projects the same scoped rows without catalogue metadata, display names, `resolved_id` or `codex_hooks_question`. It carries no list of a Claude Code subscription (`vendor_client` or `documented`), since such a reader cannot be told whose names they are. When the core lacks catalogue support, the picker keeps Default and custom input available and treats the list as unavailable.

`account.model_options_refresh` takes `{account_id, client, mode}`, with all three fields required. `mode` is `if_stale` or `force`. It refreshes the exact account shown in the read. It shares the read's account and client validation and returns the resulting snapshot in the same response. The account is the catalogue scope. Project and role arguments choose the account on reads. Project-local overrides belong to the vendor at launch. Run discovery with the account's launch provider and home in a neutral working directory. Where a supported source cannot establish account or provider scope, use `unsupported`.

**Result.** `default_model` is the configured account default or null. `models` follows the source's picker order, with duplicates removed by launch ID within the selected route. Rows carry the launch `id`, `output_micros_per_mtok` and nullable model `efforts` as before. With the feature enabled, an optional `display_name` carries a vendor label when supplied, and an optional `resolved_id` the version that the launch `id` stands for now. Null model efforts use the general `efforts` list. Empty model efforts disable effort choices. The S4 lookup annotates each existing row by exact client and launch ID at response time. A null rate leaves the row's price line empty. On subscriptions, show relative output cost against the account default when both rates are known. Use “Same price” for equal rates and plain zero/paid labels where a ratio would divide by zero. With no baseline, omit the hint. On `api_key` and `prepaid` accounts, show the applicable S4 rate in USD per million output tokens, for example “$15 per 1M output tokens” or «15 $ за 1 млн токенов вывода». Divide the wire value by one million to convert microdollars to dollars. Use only the applicable pricing style on each account. A price match cannot admit, remove or reorder rows. The saved model and account default may appear as selection controls outside the catalogue rows.

With the feature enabled, `catalog` is required. Its fields are all required except `set_by_organization`, which is there only when it is `true`. It contains no settings, credentials or raw vendor diagnostics.

| Field | Type and meaning |
| --- | --- |
| `account_id` | `Uuid7` or null if no account resolved |
| `account_kind` | `AccountKind` of the resolved account, or null if there is none |
| `source` | `vendor_api`, `vendor_client`, `vendor_cache`, `configured`, `documented`, or null if there is no snapshot. `documented` names come from the client's documentation, not from the account. Readers also recognize the legacy `ade_builtin` value. `configured` identifies a client-supported local catalogue or provider list. |
| `fetched_at` | UTC `Timestamp` of the last verified remote fetch or revalidation, including the recorded vendor timestamp of an eligible Codex cache entry, or null. File mtime, time of reading the cache and failed attempts never supply this value. |
| `stale_at` | UTC `Timestamp` when the verified remote data becomes stale, or null when there is no applicable remote timestamp |
| `published_on` | Always null on current responses. An older core may send a calendar date `YYYY-MM-DD` with `ade_builtin`. |
| `refreshable` | Boolean. True when the selected account has a qualified refresh route or a rereadable configured source. |
| `status` | `ready`, `stale`, `offline`, or `unavailable` |
| `error` | null, or the last attempt's typed reason: `offline`, `timeout`, `rate_limited`, `auth_required`, `access_denied`, `unsupported`, `invalid_catalog`, or `source_failed` |
| `set_by_organization` | `true` when a policy of an organisation is seen for the account, so no model is listed; absent otherwise. |

**Profile status.** The optional `account_profile_status` feature requires both
`accounts` and `account_model_catalog` and uses their existing owner and paired
phone grants. With this feature, an otherwise generic authentication failure on
either catalogue operation can identify a verified issue with the still-selected
registration.

| Error | Meaning |
| --- | --- |
| `profile_changed` | The directory's canonical path or file identity differs from the saved binding, and the account has not been settled on it (accounts.md 1.3). A disk with another device number alone is no difference. |
| `profile_missing` | The registered directory is absent. |
| `profile_not_directory` | The registered path cannot resolve to a directory because a component or the target is not a directory. |
| `profile_unreadable` | The core could not read the directory or verify its binding. |

A profile error returns `unavailable` with an empty list, no default, no
snapshot metadata and `refreshable: false`. The response carries no paths or
file identities. If selection or registration changes before a negotiated reply,
the core discards the old account's catalogue data. Sign-out, authorization
refusals, unsupported sources and unresolved accounts keep their existing
semantics. Clients that omit `account_profile_status` still receive
`auth_required` for these binding failures. An older core can omit the feature
in its welcome and continue to serve its existing catalogue response.

**Passive catalogue reads.** The optional `account_model_catalog_passive`
feature requires `account_model_catalog` and grants no additional operations.
For a visible model menu, a negotiated caller may add `passive: true` to
`account.model_options`. A Codex read then uses an already qualified executable
and rechecks the matching home and native cache without starting or waiting
for a client process. Missing qualification returns an unavailable catalogue.
The vendor timestamp stays tied to the data. Without negotiation this argument
is refused. Opening the effort menu never starts a polling loop.

**Local profile recovery.** Only a local owner using peer authentication may
negotiate `account_profile_recovery`. It requires `accounts`,
`account_model_catalog` and `account_profile_status`. Without negotiation
the three operations below return `unknown_op`. Paired devices keep the
status explanation without gaining a recovery grant.

- `account.profile.review {account_id}` inspects the recorded Codex directory
  metadata and affected choices. It returns `{review_id, account_id, expires_at,
  was_default, projects, roles}`. Each project or role carries only its ID
  and name. A new review replaces the prior one and expires after five minutes.
  The caller cannot supply a path.
- `account.profile.cancel {review_id}` returns `{cancelled}` and invalidates a
  matching outstanding review. Neither operation changes any registration.
- `account.profile.confirm {review_id, accept_new_registration: true}` requires
  a separate explicit decision and an operation ID. The core rechecks the
  folder identity and affected choices, retires the old ID and records a new
  registration in one transaction. It returns `{account_id, new_account_id,
  label}`. A matching receipt replays the original result, including after a
  restart. A new attempt with a cancelled, expired or superseded review fails
  with `conflict`. A changed selection requires a fresh review. The UI never
  retries a write automatically. See accounts 2.3 for the retained bindings.

**Freshness and fallback.** For remote catalogues, `stale_at = fetched_at + 5 minutes` initially. This matches Codex’s 300-second TTL. Qwen’s native picker revalidates on open. A qualified subprocess route can start a process on each open after the TTL, subject to the refresh throttle. A validated remote snapshot is `ready` until that instant and `stale` from that instant. A qualified cache with unknown freshness is immediately `stale`. Future or invalid timestamps are unknown. A successful local read of a configured list is `ready` with no remote timestamp. A network failure explicitly identified as offline returns last good rows with `offline`. For the Anthropic Models API, connection failures caused by DNS lookup failure or an unreachable network or host qualify as offline. Other transient failures return last good rows with `stale` and their error. When no snapshot exists, return `unavailable` with no rows and the typed reason when known. A complete successful response may be empty. A partial, malformed or oversized result is a failed refresh. Sign-out, changes of account identity or provider, account removal, and confirmed credential rejection or access denial invalidate the affected snapshot. A snapshot may be reused only while the source can bind it to the same account and provider. Sources without reliable cross-session identity use session-scoped snapshots, dropping access on an unknown or changed binding. A late response may update only the scope and binding under which it started.

**Codex vendor cache.** On a read, use the recorded `fetched_at` from the selected account home's `models_cache.json` when its `client_version` matches the value the installed Codex binary uses for its cache and its opaque `identity` is non-null. If ADE has no verified version for the resolved binary, the read can run or await the shared local `codex --version` probe with a 10-second budget. Bind the entry to the account through its home and ADE's existing sign-in checks (accounts.md 1.5). Compare the identity only in memory against the last accepted value for that account, when one exists. A difference counts as a changed binding and invalidates the previous snapshot. ADE never recomputes the identity, opens authentication files to check it, or persists it (accounts.md 1.3 and 1.5). Apply the same eligibility checks after a verified native update and take the timestamp from the updated entry. A missing or mismatched version, a missing or null identity, or Codex's invalidation marker makes the entry ineligible. A missing, invalid or future timestamp supplies no fetch time. Compute `stale_at` from the accepted timestamp with the usual five-minute window. A matching entry recorded at 15:37 local time therefore shows «Список на 15:37» on either path. A route without qualified refresh still shows the eligible cache with that timestamp and `refreshable: false`.

**Claude Code subscriptions.** The list of an eligible subscription is Claude Code's own answer to the control request `list_models`, asked of the client that brings the limits (accounts.md 1.5, rule 10). It is kept per account and folder with the time of reading, with `source: "vendor_client"`, `ready` for 24 hours and `stale` after them. Each row carries the launch `id` that the program names, the version behind it as `resolved_id` when the program gives one, its display name and its effort levels; `ultracode` stands where `xhigh` does. The rows keep the program's order, and its `default` entry is not a row. The list is asked when there is none or it is older than 24 hours, at adding an account, at a check of the sign-in and at a reading of the limits, and at a refresh. A client that was asked and brought none counts as fresh for the same time, for the same account and version of the program, until adehq restarts; only a refresh asks it again. Only the answer of a run that proved the sign-in replaces it: the program answers this question when nobody is signed in and without a network too. A failure, no network included, keeps the last list with its time. A sign-out, a lost sign-in, a sign-in finished in adehq's sign-in tab, another folder and the removal of the account clear it.

Until the first such answer the rows are the names of Claude Code's documentation, `opus`, `sonnet`, `haiku` and `fable`, with `source: "documented"`, no `resolved_id` and no timestamp. Where ADE does not ask (accounts.md 4.1: on Windows, for a plan of an organisation, with a version that is refused or blocked) these names are the rows, `ready`, with `refreshable: false`; a version below 2.1.318 is not told which `fable` it knows, so it gets the other three. Where a policy of an organisation is seen, on any system, there is no list and no documented name, since the policy may forbid a model: the source is null, the error `unsupported`, and the catalogue carries `set_by_organization: true`. A policy is seen as `managed-settings.json`, `managed-settings.d` or `managed-mcp.json` in the machine's folder of [managed settings](https://code.claude.com/docs/en/managed-settings) (on Windows `ClaudeCode` under `ProgramFiles`), as the service's saved settings in the account's folder, on macOS as managed preferences, or on Windows as the `Settings` value in `SOFTWARE\Policies\ClaudeCode` under `HKLM` or `HKCU`. A registry key that cannot be read also counts as managed. ADE checks for the presence of the value. `refreshable` says whether ADE can ask. No list promises that the subscription covers a model. Automatic picks and their exceptions keep consulting the offline policy list: a list of the picker never admits or blocks a start.

`default_model` of Claude Code, subscription or API key, is what a start there without a choice would ask for, and no client runs to learn it. Of the project's `.claude/settings.local.json`, its `.claude/settings.json` and the account's `settings.json`, in that order, the core reads `env.ANTHROPIC_MODEL` and `model` and nothing else. The first `env.ANTHROPIC_MODEL` wins, then `ANTHROPIC_MODEL` of the launch environment, then the first `model`. With none of them, or with `default`, it is the version that the list's `default` entry names. It is null where managed settings are seen, with `opusplan`, with a value that is no model ID, when one of the files cannot be read or is no JSON, and before a list where the files name nothing.

`default_model_source` is optional provenance for `default_model`. It says `account_settings`, `project_settings`, `launch_environment`, or `program` when the core knows which supplied the default. `catalog.source` describes the list of choices. Answers without a known default and the legacy projection omit `default_model_source`.

**Refresh.** On opening the picker for the current account, the UI reads the snapshot and calls `if_stale` for a stale or missing supported remote list. `force` requests source revalidation even when the snapshot is fresh. For a configured source, both modes re-read the authoritative local list on demand. A successful exit with an indistinguishable cached or bundled response cannot advance `fetched_at`. The core shares one in-flight refresh per scope across desktop and phone, applies a per-scope 30-second minimum between attempts in either mode, honors a longer vendor retry interval, and returns the current result with `refresh_throttled: true` when throttled. The picker announces the throttle for manual requests. Coalesced calls receive the result of the shared attempt. The attempt has a 10-second deadline covering transport, pagination and subprocess exit. No store lock spans discovery, and the core publishes only a complete result for the still-current binding. There are no events or operation receipts. Discovery is catalogue-only, with no prompt, inference, new sign-in, settings change or retry under a different account. A refresh of a Claude Code subscription is a reading of the limits with the list wanted: it keeps that reading's minimum interval of 60 seconds and its deadline, waits for the client of the folder, and says `refresh_throttled` when nothing was asked. A question that brought no list leaves the old one, `stale` with `source_failed`.

**Picker.** In ADE-289's anchored Replace agent popover or dialog, use the model field's width and left edge for its menu. Directly below the closed field the status and the action share a footer line, for example “List as of 15:37 · Refresh” / «Список на 15:37 · Обновить», which wraps where it is narrow. In the open menu the status has a line of its own and the action starts the next one. Show the action only when `refreshable` is true. Format vendor time in the UI's locale and time zone, adding the date when it differs from today. For a legacy `ade_builtin` response, show that live choices are unavailable. Omit its suggestions, publication date and refresh control. Preserve the exact saved launch ID and effort as disabled selections when unsupported. Keep Default and manual entry available. Never resolve a saved alias to a different launch ID based on a display label or version. Label undated cached and configured lists in plain words. Keep the footer outside the scrollable rows. While rows lie below, the open model list ends in the middle of one, so it is seen to go on; a list that shows its last row is left whole. Outside such a popover, a model menu that does not fit below its field opens above it where there is more room there, under any heading stuck at the top; the side is chosen once, at the opening, and the status and the action then stay under the field, on a phone laid out as under the closed one. Its refresh button is separately focusable. A row with a `resolved_id` is named by that version, and so is the row of the default, «По умолчанию · Claude Haiku 5.5». A saved version that a row stands for is not marked as missing. `documented` names stand under «Названия из описания Claude Code: каждое означает новейшую модель» / “Names from Claude Code's documentation: each stands for the newest model”, and nothing is marked as missing from them. While the model menu is open it reads a `vendor_client` or `documented` list again, since a list can come a few seconds after the first answer.

Opening a stale refreshable list starts refresh automatically. While it runs, show “Refreshing…” / «Обновляем…» in the action slot, keep same-account rows selectable, and suppress duplicate refreshes. Keep the previous timestamp until a verified refresh changes it. A list kept for want of a network has a line of its own for that. A stale list after another failure keeps its earlier timestamp and the refresh action. After a pressed refresh that fails, «Не удалось обновить список моделей» / “Could not refresh the model list” stands beside the action, which does not move, until the next press or a refresh that succeeds; a refresh on opening shows none. The two never stand together: the line about the network takes its place. If no list exists, show an empty-list status and leave Default and custom text available. Announce refresh results in a status region and preserve the model draft and keyboard focus. Changing the account clears the previous rows and ignores late replies. A saved model that disappeared stays visible as the current selection. The vendor still accepts or refuses the selected launch ID.

### 14.4 Account pace

The protocol-1 feature `account_pace` requires `accounts` and is available to the
local owner and paired devices. The paired-device grants name the operation only
when negotiated. An owner or paired device with `accounts` alone gets `unknown_op`.
No delegated role, named session, CLI or approval grants this write.

| Operation | Family | Class | Target | Idempotency | Args / result |
| --- | --- | --- | --- | --- | --- |
| `account.pace.set` | accounts | write | account | by value | `pace_set_request` / `pace_set_response` in `accounts.schema.json` |

## 15. S5a additions: feature `create_project` (ADE-99)

Task ADE-99, 2026-12-11. `docs/contracts/projects.md` gives the meaning of everything below; this section names what changes in this contract. As in section 13, the wrappers, definitions, events and conformance examples come with the core card (projects.md 11, S5a-1a), together with the Rust types.

### 15.1 Feature and operations

The feature name is `create_project` (2.7). The core offers it only with `agents` and `accounts`; without it the operations below stay `unknown_op`. Columns as in 4.1.

| Operation | Family | Class | Target | Idempotency | Request / response `$defs` (projects) |
| --- | --- | --- | --- | --- | --- |
| `project.plan` | projects | read | none, or the creation for `continue` | none needed | `plan_request` / `plan_response` |
| `project.create` | projects | write | none, or the creation for `continue` | `op_id` | `create_request` / `create_response` |
| `project.create_choose_account` | projects | write | creation | `op_id` | `create_choose_account_request` / `create_choose_account_response` |
| `project.create_cancel` | projects | write | creation | `op_id` | `create_cancel_request` / `create_cancel_response` |
| `project.creation_dismiss` | projects | write | creation | by value | `creation_dismiss_request` / `creation_dismiss_response` |

The creation is a new scope kind for S12's grants (3.2), like the role in 13.1; S5a adds no grant kinds. A creation's id is the `op_id` of its first `project.create`.

### 15.2 Entities and events

- `ProjectCreation`, `ProjectCreatePlan`, `ProjectCreateArgs`, `ProjectCreateRole` (projects.md 2.1, 8), in `common.schema.json`. `ProjectCreateArgs.code.kind` is `new` or `folder`; a clone value comes with its own card.
- `project.list` returns `creations` beside `projects` on a connection with the feature (projects.md 2.6).
- `Project.creation` (optional): `{id, state, step}` while the project's creation is not `done`.
- `AdapterRole` gains optional `standing` (`{area, reason}`) and `first_prompt_set` (boolean); the prompt text is never sent.
- Topic `projects` (7.1): `project.creation.added`, `project.creation.updated`, `project.creation.removed` with `{creation}` or `{creation_id}`, coalesced to at most four per second per creation.

### 15.3 Errors

Added to `ErrorCode` with their `details` in `DetailsByCode`:

| Code | Retryable | Meaning; `details` |
| --- | --- | --- |
| `plan_changed` | no | The plan read now differs from the approved hash, before admission or at the register step's evidence check; a new approval is needed. `plan`, `plan_hash`. |
| `folder_not_empty` | no | `path`. |
| `folder_taken` | no | A file, link or junction at the target. `path`, `kind` (`file`, `link`). |
| `registered_before` | no | The folder belongs to a removed or a missing registered project, which `project.register` would restore or relocate. `project_id`, `outcome` (`restore`, `relocate`). |
| `creation_in_progress` | yes | Another creation holds the key or the target, or this creation's Git step may still run. `creation_id`; optional `survivors` (`possible`). |
| `creation_cancelled` | no, admitted | The create or the account choice stopped at a cancel. `creation_id`, `step`. |
| `creation_finished` | no | Cancel or dismiss of a `done` creation. `creation_id`. |
| `creation_running` | yes | Dismiss of a creation that runs. `creation_id`. |

`project.create` and `project.create_choose_account` refusals before admission also carry `plan` and `plan_hash` in `details` (projects.md 2.2 check 3); `DetailsByCode` declares both as optional on every code these operations can return. A failure after admission carries `creation_id` and `step`.

### 15.4 Store

One migration step to the next schema version (6.4) after version 6: it leaves every project's `agent_mode` as it was, except that the sandbox project, whose mode used to come from its origin and not from the column, is set to `team` (the last statement of the step).

```sql
CREATE TABLE project_creations (
  id TEXT PRIMARY KEY,                 -- the op_id of the first project.create; the key in the commit trailer
  op_id TEXT NOT NULL,                 -- the latest create, choose_account or cancel
  key TEXT NOT NULL,
  name TEXT NOT NULL,
  kind TEXT NOT NULL CHECK (kind IN ('new','folder')),
  path TEXT NOT NULL,                  -- display path of the target
  canonical_path TEXT NOT NULL,
  agent_mode TEXT NOT NULL CHECK (agent_mode IN ('single','team')),
  plan TEXT NOT NULL,                  -- JSON ProjectCreatePlan; prompts only as SHA-256
  plan_hash TEXT NOT NULL,
  args TEXT,                           -- JSON ProjectCreateArgs with prompts; NULL once done, cancelled or dismissed
  steps TEXT NOT NULL,                 -- JSON journal, projects.md 7.1: substep states, first commit,
                                       -- child op_ids, role ids, undo items
  project_id TEXT REFERENCES projects(id),
  state TEXT NOT NULL CHECK (state IN ('running','cancelling','failed','cancelled','done')),
  failure TEXT,                        -- JSON {step, error, next}
  left_paths TEXT NOT NULL DEFAULT '[]',
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  dismissed_at INTEGER
) STRICT;
CREATE UNIQUE INDEX project_creations_live_target ON project_creations(canonical_path)
  WHERE state IN ('running','cancelling','failed') AND dismissed_at IS NULL;
ALTER TABLE roles ADD COLUMN first_prompt TEXT;  -- the role's brief: used by its first start, kept after it (16.6)
ALTER TABLE roles ADD COLUMN standing TEXT;      -- JSON {area, reason} or NULL
-- The sandbox project's mode came from its origin; from this version the column is the source.
UPDATE projects SET agent_mode = 'team' WHERE json_extract(origin, '$.kind') = 'sandbox';
```

The step creates no rows. It leaves `projects.agent_mode` as it is, except for the sandbox project (the last statement above). The column exists since version 4 (13.4), and `put_project` fills it with a value derived from the sandbox origin, while the record reader leaves it out and the views derive the mode from the origin again (`crates/ade-core/src/store/entities.rs:433-449`, `:570-575`; `crates/ade-core/src/wire/projects.rs:37-40`). From this version the column is the source: the reader reads it, the views show it, `project.create` writes the requested mode, the sandbox's registration writes `team`, and `project.register` writes `single`, so existing projects keep their modes. Retention: a `done` or `cancelled` row is deleted 30 days after it ended (6.6); a `failed` row stays until it is continued, cancelled or dismissed.

### 15.5 Changes to earlier rules

- 1.7 step 5 and 4.4.8: the Git substeps of `project.create` (`init`, `commit`) are Git steps of 4.4.3, with their spawn tag, unit kind and tree record in the operation row, and they are settled by 4.4.8 rule 1 before anything else looks at the target. Card S5a-1b adds `project.create` to the predicate `is_git_operation` (`crates/ade-core/src/git/operation.rs:431-433`), which today lists only the two worktree operations and the unlock. A `possible` tree leaves the creation `failed` with `details.survivors: "possible"` until the flag clears by 4.5.10.
- 1.7 step 6 and 4.6: a running `project.create` or `project.create_choose_account` is settled after step 5 and after its children are settled by their own rows (the `agent.start` child by the `terminal.create` row): the creation becomes `failed` at its recorded step and the operation fails `interrupted` with `phase` the step. A running `project.create_cancel` goes on from the first undo item its journal does not mark done, after checking that the item's journaled role or project is not already removed (projects.md 7.4). For a start child, a `lost` generation takes precedence over the receipt's `interrupted`: the start counts as made and is never sent again (projects.md 7.2).
- 4.4.3: a creation's Git calls run isolated, as `sandbox_git` does (`crates/ade-core/src/git/runner.rs:221-238`): every inherited `GIT_*` variable removed, `GIT_CONFIG_NOSYSTEM=1`, `GIT_CONFIG_GLOBAL` an empty file, and `-c commit.gpgsign=false` with ADE's identity on the commit (projects.md 3, 4).
- 4.3: `project.remove` of a project whose creation is not `done` also marks the creation `failed` at its current step with `details.removed: true`; the folder is untouched as always.
- 13.1 and adapters.md 9: `agent.start` checks the stored `projects.agent_mode` rather than the sandbox origin (`crates/ade-core/src/pty/lifecycle/roles.rs:70-77`); a `team` project takes any role key.
- 13.1 and adapters.md 8: `role.remove` on a `never_started` role, which has no tab, is one store transaction: `removed_at` set, its `role_accounts` rows and `first_prompt` deleted, `role.removed` published (projects.md 7.5).
- 13.4: the start of a `never_started` role with `first_prompt` and no `prompt` in the request uses it. The column is kept after that start (16.6, handover.md 2.1).

## 16. S3 additions: handover (ADE-107)

Task ADE-107, 2026-12-11. `docs/contracts/handover.md` gives the meaning of everything below; this section names what changes in this contract. The definitions go into `common.schema.json` with card S3-H1 (handover.md 6), together with their conformance examples and Rust types, as section 13 did for the S2 wrappers.

### 16.1 Feature and operations

No new feature: everything is part of `agents` (13.1). `agent.relaunch` keeps its row of 13.1 and gains the argument `handover` (handover.md 4.1). One read and one write operation are added:

| Operation | Family | Class | Target | Idempotency | Args / result `$defs` (common) |
| --- | --- | --- | --- | --- | --- |
| `agent.handover_pack` | agents | read | role | none needed | `adapter_handover_pack_args` / `adapter_handover_pack_result` (handover.md 4.2) |
| `agent.handover_confirm` | agents | write | role | `op_id` | `adapter_handover_confirm_args` / `adapter_handover_confirm_result` (handover.md 4.3) |

`agent.handover_confirm` starts nothing of its own: it releases the `starting` step of a handover that `agent.relaunch` built and stored, with that request's target and launch, or it rebuilds or cancels that handover.

### 16.2 Entities and events

- `adapter_relaunch_args.handover` (`AdapterHandoverRequest`), `adapter_relaunch_result.handover` (`AdapterHandover`) and, for a resume under another account, `adapter_relaunch_result.move` (`AccountMove`, accounts.md 6).
- `AdapterRole.handover`: the role's newest `AdapterHandover`, with its phase, deadline, input hold, failure and what runs. Its changes publish `role.updated` (13.2), coalesced as state changes are.
- `AdapterHandoverPart`, the parts of a pack, each with its `detail`.

### 16.3 Errors

No new code. `invalid_argument` gains `details.reason` `handover_with_resume` and `prompt_with_handover`. `conflict` gains `details.state: "handing_over"`, given to `terminal.input` while a handover's input hold is set in the generation's writer (handover.md 2.5) and to `agent.relaunch`, `agent.start` and `account.move` for a role whose handover is unfinished (handover.md 3.1); and `details.reason` `pack_not_ignored` (not admitted), `not_confirming` (not admitted) and `pack_changed` (handover.md 2.2, 4.3). `agent.stop` and `role.remove` are not refused: they interrupt the handover (handover.md 3.1). A resume under another account fails with the move's codes (accounts.md 6.4), with `details.move_id` only once a move row exists and `details.outcome` and `details.lost` only when the move recorded an outcome (handover.md 1.3).

Schema (S3-H1). `conflict` details carry `state` or `reason` (at least one); `pack_sha256` goes with `pack_changed`. `timeout.what` gains `build`. Until cards S3-H2 and S3-H3 land, `agent.handover_pack` answers `unsupported` (`what: "handover"`) after checking that the role exists (`not_found`), `agent.handover_confirm` answers `unsupported`, and `agent.relaunch` with a `handover` that passes the two refusals above answers `unsupported` before admission, so no handover is run as a plain relaunch.

### 16.4 Store

One migration step to the next schema version after the newest on `main` when card S3-H1 starts, under the rules of 6.4:

```sql
CREATE TABLE role_handovers (
  id TEXT PRIMARY KEY,                    -- UUIDv7
  role_id TEXT NOT NULL REFERENCES roles(id) ON DELETE CASCADE,
  terminal_id TEXT NOT NULL,
  op_id TEXT NOT NULL,                    -- the agent.relaunch that runs it
  confirm_op_id TEXT,                     -- the agent.handover_confirm admitted last for it
  kind TEXT NOT NULL CHECK (kind IN ('other_client','fresh_session')),
  from_generation INTEGER NOT NULL,
  to_generation INTEGER,                  -- set by the admission of generation n+1
  phase TEXT NOT NULL CHECK (phase IN ('waiting_idle','requesting_note','stopping','building',
                                       'confirming','starting','done','failed','cancelled')),
  phase_started_at INTEGER NOT NULL,
  deadline_at INTEGER,
  request TEXT NOT NULL,                  -- JSON: from and to (client, model, effort, account_id), note mode,
                                          -- note_timeout_ms, confirm, owner_note_set; never the owner's text
  note TEXT NOT NULL,                     -- JSON AdapterHandover.note
  parts TEXT NOT NULL DEFAULT '[]',       -- JSON AdapterHandoverPart[]
  pack_dir TEXT NOT NULL,                 -- canonical path of <worktree>/.adehq/handover/<id>
  pack_sha256 TEXT,
  pack_bytes INTEGER,
  pack_kept INTEGER NOT NULL DEFAULT 0 CHECK (pack_kept IN (0,1)),
  failure TEXT,                           -- JSON {code, phase, what}
  created_at INTEGER NOT NULL,
  ended_at INTEGER
) STRICT;
CREATE INDEX role_handovers_role ON role_handovers(role_id, created_at);
CREATE UNIQUE INDEX role_handovers_running ON role_handovers(role_id)
  WHERE phase NOT IN ('done','failed','cancelled');
```

`input_held` and `running` of `AdapterHandover` are derived from the generation's writer and the tab, not stored. The same step changes nothing in `roles`: `first_prompt` stays as section 15 adds it, and only its rules change (16.6).

Writes that go together, in one transaction each: admission writes the row with the relaunch's receipt; the start of `starting` writes `phase: starting` with `to_generation` null, as the relaunch's step or, after `confirming`, with the receipt of `agent.handover_confirm` and its `confirm_op_id`; a rebuild's admission writes its receipt, `confirm_op_id` and `phase: building`, and its end `phase: confirming`, the new digest and the operation's success; a cancel writes its receipt, `confirm_op_id` and `phase: cancelled`; the admission of generation n+1 writes the `spawning` generation (4.5.3 step 3) with `to_generation`; the record of n+1 (4.5.3 step 6) writes the generation's process identity and tree record, the role's preferences, saved account and binding, `phase: done` and the success of the operation that ran `starting`. A handover in `confirming` has a succeeded relaunch, no running confirmation and no live generation.

Start-up. Step 4 of 1.7 finds and kills the survivors of every generation, but leaves the end of a generation that an unfinished handover names (`from_generation` while still open, `to_generation`) to the handover's settlement. Step 6 settles each row not `done`, `failed` or `cancelled` before the other operations of 4.6, in one transaction with that generation's end, using the evidence step 4 found, the tab's state, and the running receipt linked to the row (`op_id`, or `confirm_op_id` while a confirmation runs) (handover.md 3.3):

- `waiting_idle`, `requesting_note`, `stopping`: the outgoing generation, if still open, ends with `core_crash` (or `reboot`, 1.6) and its tab becomes `lost`; `failed` with `interrupted`; the relaunch fails `interrupted` with the row's phase.
- `building`: `failed` with `interrupted`; the running receipt, the relaunch's or a rebuild's, fails `interrupted` with `phase: "building"`.
- `confirming`: kept; the owner still answers it.
- `starting` with `to_generation` null: `failed` with `interrupted`; the running receipt, the relaunch's or the confirmation's, fails `interrupted` with `phase: "starting"`.
- `starting` with `to_generation` set: generation n+1 is the unrecorded spawn of 4.6's `terminal.respawn` row: it ends with `core_crash`, its survivors follow the unrecorded-launch rule of 4.5.10, and the tab is `lost`; the handover `failed` with `interrupted`; the running receipt fails `interrupted` with `phase: "spawning"`. No process is started, and the binding and preferences are the old ones, since `done` never committed.

After each transaction the core deletes the pack folder and the state folder of a row it failed.

Retention: a row stays while its role exists and 90 days after the role is removed (6.6).

### 16.5 Locations

A handover pack lives in the role's worktree, `<worktree>/.adehq/handover/<handover id>/` (handover.md 2.2), not in the state directory. The core writes `<worktree>/.adehq/.gitignore` holding `*` when it is missing, checks with `git check-ignore` that the pack's path is ignored before admission (`pack_not_ignored`), creates the handover's folder at admission, and deletes folders without following links. It keeps the three newest packs of each role (`pack_kept` 1), deletes the folder of a handover that ends `failed` or `cancelled`, and deletes a role's packs when the role is removed; start-up applies the same rules to what it finds. A row whose folder is gone reads `pack_kept: false`.

Each handover also has a state folder, `<state>/handovers/<handover id>/`, a private directory that holds the owner's text and the captured note for a rebuild (handover.md 2.2, 2.5). The core deletes it when the handover ends, and start-up deletes the state folders of rows that have ended.

### 16.6 Changes to earlier rules

- 4.3, `project.remove`: a role tab whose handover is unfinished counts as a live terminal, so the refusal `project_has_live_terminals` names it even while the tab is `exited`.
- 4.4.5, `worktree.remove`: precondition 3 counts a role tab whose handover is unfinished as a live holder of its worktree (`worktree_has_holders`). The last check leaves entries under `<worktree>/.adehq/` out of `worktree_has_ignored`, its count, groups and digest: they are ADE's own handover packs, removed with the worktree.
- 4.5.5: `terminal.input` on a role tab whose generation's writer holds input for a handover is answered `conflict` with `details.state: "handing_over"`, as a move answers with `moving` (accounts.md 5.4). The hold is set by one check under the writer's lock, the way `stop_if_unchanged` commits an idle stop, and lasts until the generation ends; the emulator's replies to the program's own queries still go.
- 1.7 step 4: a generation that an unfinished handover names is not ended there; its survivors are found and killed as usual, and its end is written by the handover's settlement in step 6 (16.4).
- 4.6: `agent.relaunch` with `handover` and `agent.handover_confirm` left running at start-up are settled with their handover row and its generation by 16.4, before the other operations.
- 13.1: `agent.relaunch` with `session: "resume"` and an account other than the running generation's runs the move steps of accounts.md 5.4 with trigger `relaunch` (handover.md 1.3); `AccountMove.trigger` gains `relaunch` with card S3-H4.
- 13.1 and adapters.md 8: `role.remove` of a role that has started also deletes its `first_prompt` in its transaction.
- 15.4 and 15.5: `roles.first_prompt` is no longer cleared by the first start; it is kept as the role's brief, the source of a handover pack's task (handover.md 2.1, projects.md 9), and deleted when the role is removed. If the S5a card that adds the column has not landed when S3-H1 starts, it adds the column with this rule.

## 17. S4 additions: feature `usage` (ADE-125)

Task ADE-125, 2026-12-12. `docs/contracts/usage.md` gives the meaning of everything below, for the views «Лимиты», «Расход» and «Модели»; this section names what changes in this contract. The definitions go into `common.schema.json` with card S4-L1 (usage.md 7), with the family file `usage.schema.json`, its conformance examples and the Rust types.

### 17.1 Feature and operations

The feature name is `usage` (2.7). A core enables it only on a connection that also negotiated `accounts` and `agents`; without it the operations below stay `unknown_op` (2.6 step 2). Columns as in 4.1.

| Operation | Family | Class | Target | Idempotency | Args / result `$defs` (common) |
| --- | --- | --- | --- | --- | --- |
| `usage.limits` | usage | read | project or none | none needed | `usage_limits_args` / `usage_limits_result` (usage.md 2, 5.3) |
| `usage.spend` | usage | read | project or none | none needed | `usage_spend_args` / `usage_spend_result` (usage.md 3, 5.4) |
| `usage.models` | usage | read | project or none | none needed | `usage_models_args` / `usage_models_result` (usage.md 4, 5.5) |

The owner's paired devices negotiate `usage` as the desktop window does (3.3, 3.4).

### 17.2 Events, errors, store

- 7.1: the topic `usage` joins the table, with `usage.changed` (`usage_changed_data`: `project_id`, `first_hour`, `last_hour`, `account_ids`), published after usage is committed: at once after a quiet `usage_event_ms`, otherwise held and published as one event `usage_event_ms` after the project's previous one (usage.md 5.6). The topic has no snapshot, as `roles` has none.
- 4.2: `events.subscribe` takes `usage` only on a connection that negotiated the feature, else `invalid_argument` with the topic's pointer, as for `roles` and `accounts`; `project_id` filters `usage` as it filters `roles`.
- 2.9: no new error code; `not_found` carries `details.kind` `project`, `account` or `role`. A result above `max_frame_bytes` fails with `response_too_large` (2.4, 7.3); the results have no array caps of their own apart from `usage.spend`'s `limit` (usage.md 5.9).
- The schema registry of the request decoder and both family lists of `ui/src/ipc/generate-wire.mjs` gain `usage` (usage.md 5.10).
- 6.1: `config.toml` gains `usage_event_ms` (10,000).
- 6.3 and 13.4: no new table and no migration. The operations read the tables usage.md 5.3 to 5.5 name, and the rate table compiled into the core from `crates/ade-core/src/usage/rates.json` (usage.md 5.11).

## 18. S12 additions: feature `control` (ADE-138)

Task ADE-138, 2026-12-12. `docs/contracts/control.md` gives the meaning of everything below: the `ade` program, the callers other than the owner's window and phone, their operation sets, and the owner's approvals. This section names what changes in this contract. The definitions go into `common.schema.json` with card CT-1 (control.md 12), with the family file `control.schema.json`, its conformance examples and the Rust types.

### 18.1 Feature and operations

The feature name is `control` (2.7). A core enables it only on a connection that also negotiated `agents` and `accounts`, and only where every role tab has its own cgroup (control.md 3.3); without it the operations below stay `unknown_op` (2.6 step 2). Columns as in 4.1; who may call each one is control.md 4.

| Operation | Family | Class | Target | Idempotency | Meaning |
| --- | --- | --- | --- | --- | --- |
| `control.context` | control | read | none | none needed | control.md 6.2 |
| `control.approval.wait` | control | read | approval | none needed | control.md 5.2 |
| `control.approval.list` | control | read | none | none needed | control.md 6.2 |
| `control.approval.decide` | control | write | approval | by value | control.md 5.2 |
| `control.overage.list` | control | read | project | none needed | control.md 5.4 |
| `control.overage.set` | control | write | project | by value | control.md 5.4 |
| `control.session.open` | control | write | project | by value | control.md 3.4 |
| `control.session.list` | control | read | none | none needed | control.md 6.2 |
| `control.session.end` | control | write | session | by value | control.md 3.4 |
| `role.set_control` | control | write | role | by value | control.md 4.1 |
| `adapter.compaction_context` | control | hook exchange | role generation | none needed | control.md 7.4 |
| `role.keep` | control | write | role | by value | control.md 8 |
| `role.reap` | control | write | project | by value | control.md 8 |
| `project.set_agent_mode` | control | write | project | by value | control.md 6.2 |
| `terminal.read` | control | read | terminal | none needed | control.md 6.2 |
| `terminal.send` | control | reserved, unsupported | terminal (role tab) | legacy wire shape | control.md 7.2 |
| `terminal.wait` | control | read | terminals | none needed | control.md 7.3 |

With the feature, `agent.start` takes `control` and `AdapterRole` carries it (control.md 4.1).

### 18.2 Changes to earlier rules

- 2.6: steps 5 and 7 compute the grants of `role` and `cli` principals from the store for each request. Step 6 answers a stored receipt to the requester that admitted it and to the owner. The owner's approval is checked last, right before admission (control.md 5.2).
- 2.9: no new code. `permission_denied`, `unauthenticated` and `not_idle` gain an optional `reason`; `approval_required`, `approval_invalid` and `session_expired` get their details (control.md 6.3).
- 3.1: where the feature is offered, a connection on the local endpoint whose process runs inside a role generation's cgroup is no longer the owner, whether its `hello` names `peer` or has no `auth`; its grants cover `adapter.report` and `adapter.compaction_context` for that terminal and generation (control.md 3.3). The window's `peer` stays. This replaces, for roles, the rule of 13.6 that they reach the endpoint as the owner. Where the feature is not offered, 3.1 and 13.6 hold as they are, and `core.status` says why in `control: {available, cause?}`.
- 3.2, hand-over: the capability is a 0600 file in the generation's private folder (13.5), and the environment names only its path. An inherited descriptor does not survive the agent CLIs' launchers (control.md 3.2).
- 3.2, principals and scopes: `Principal` gains `set` and `session`, `role` may come via `peer`, and `Scope` gains the kinds `team`, `role`, `leads` and `requester`. `owner-credential` and the kind `duty` stay reserved, and `participant` stays a later kind.
- 3.2, default grants: control.md 4.3 replaces the table. Reads of the caller's own project are open to every role, and reads by the CLI need no approved session.
- 3.2, CLI: one approval can open a named session with the operation set of a lead, a PM or a duty role in one project; without a session every write needs its own `req.approval` (control.md 3.4).
- 3.2, filtering: roles and the CLI cannot subscribe in this version, so only responses and `bye` reach them.
- 4.4.5: for a role or a CLI session, the agreement to `ignored_digest` and `confirm_external` is the owner's approval of that request (control.md 5.1). The window's confirmation stays.
- 4.3: `project.set_agent_mode` changes `Project.agent_mode` after registration and publishes `project.updated`.
- 4.5.5: The terminal writer carries owner input and emulator protocol replies. Application mail and handover requests use control.md 7.2.
- 7.1: the topic `control` joins the table, for the owner and paired devices only, with `control.approval.updated` and `control.session.updated`. It has no snapshot.
- 13.5: `<state>/agents/<terminal id>/<generation>/` is created for every client's role tab and holds `control`; `<state>/cli/` holds the proofs of CLI sessions.

### 18.3 Store and configuration

One migration step to the next schema version (6.4) adds `seat`, `started_by` and `keep` to `roles` and the tables `control_sessions` and `control_overage`; control.md 9 gives the SQL. `config.toml` (6.1) gains `cli_session_ms` (604,800,000) and `approval_pending_ms` (43,200,000). Approvals, capabilities and launch results are kept in memory only.

## 19. S3 additions: feature `tasks` (ADE-139)

Task ADE-139, 2026-12-12. `docs/contracts/tasks.md` gives the meaning of everything below: the task journal, role mail, waiting, and the review, CI and merge receipts. This section names what changes in this contract. The definitions go into `common.schema.json` with card S3-T1 (tasks.md 10), with the family file `tasks.schema.json`, its conformance examples and the Rust types. Section 18 is the feature `control` (ADE-138, `docs/contracts/control.md`), written at the same time on its own branch.

### 19.1 Feature and operations

The additional feature `task_diff` requires both `agents` and `tasks`. It enables the read in tasks.md 1.3 with the scope of `task.get`, and the optional `mail.send` precondition in tasks.md 3.4 under the existing mail grants. Without it `task.diff` is `unknown_op` and `expected_task` is an invalid argument. The caller supplies only journal IDs and full commit IDs. The core accepts no path or revision expression.

The feature name is `tasks` (2.7). A core enables it only on a connection that also negotiated `agents`; principals `owner`, `phone` (a paired device, by `phone-session` and by `remote-session`), `role` and `cli` may negotiate it, the last two as `docs/contracts/control.md` 3.1 says. A `pairing` connection may not. Without it the operations below stay `unknown_op` (2.6 step 2). The family is `tasks`; args and results are in tasks.md 7.2, and who may call each one in tasks.md 7.3.

| Operations | Class | Target | Idempotency | Meaning |
| --- | --- | --- | --- | --- |
| `task.list`, `task.policy.get` | read | project | none needed | tasks.md 1, 5.6 |
| `task.get`, `task.events`, `task.report` | read | task | none needed | tasks.md 1 |
| `task.diff` | read | task | none needed | tasks.md 1.3, requires `task_diff` |
| `task.create` | write | project | `op_id` | tasks.md 2.2 |
| `task.update`, `task.dispatch`, `task.return`, `task.recall`, `task.close`, `task.reopen` | write | task | `op_id` | tasks.md 2 |
| `task.comment`, `task.archive` | write | task | `op_id` | [Built-in task board](task-board.md) |
| `sprint.list` | read | project | none needed | [Sprints and backlog](task-board.md#sprints-and-backlog) |
| `sprint.get`, `sprint.preview` | read | sprint | none needed | [Sprints and backlog](task-board.md#sprints-and-backlog) |
| `sprint.create` | write | project | `op_id` | [Sprints and backlog](task-board.md#sprints-and-backlog) |
| `sprint.update`, `sprint.start`, `sprint.complete` | write | sprint | `op_id` | [Sprints and backlog](task-board.md#sprints-and-backlog) |
| `task.reassign` | write | project | `op_id` | tasks.md 2.2 |
| `task.policy.set` | write | project | by value | tasks.md 5.6, the owner only |
| `mail.send` | write | project, task | `op_id` | tasks.md 3 |
| `mail.inbox`, `mail.ack` | write | the caller's messages | by value | tasks.md 3.4 |
| `mail.list` | read | project | none needed | tasks.md 3.4 |
| `event.wait` | write | what it waits for | by value | tasks.md 4 |
| `review.submit`, `review.verify_fix`, `review.allow_same_maker` | write | task | `op_id` | tasks.md 5.2 |
| `review.resolve` | write | task | by value | tasks.md 5.2 |
| `merge.check` | read | tasks | none needed | tasks.md 5.4 |
| `merge.approve`, `merge.record` | write | tasks | `op_id` | tasks.md 5.5 |

With the feature, `agent.start` takes `task` and its result carries `assignment_id` (tasks.md 2.2, 7.2).

### 19.2 Changes to earlier rules

- 1.5: at an ordered stop an open `event.wait` is answered with `shutting_down` at once. It holds no request guard, so it does not delay the stop.
- 1.7 step 6: start-up also settles messages, nudges and assignments whose generation has ended (tasks.md 6.2).
- 2.8: the scope stored with an `op_id` names the task, or the tasks of a merge, for the operations whose target they are. A retry gets its stored receipt also when the assignment that allowed the request has ended.
- 2.9: ten new codes, none of them admitted or retryable, sent only with the feature (tasks.md 7.5): `future_time`, `not_holder`, `task_closed`, `task_busy`, `stale_head`, `worktree_dirty`, `role_busy`, `not_independent`, `round_limit`, `merge_refused`. `unavailable` gains `details.dependency` `github`.
- 3.2: the `task` of a `task` scope is the id of a task of this contract, not a worktree's slug. The holder of a task is a role or a command line session (tasks.md 2.1), and the grants of both are computed from the store for each request.
- 3.3, 3.4: the grant of a paired phone names the operations above that tasks.md 7.3 gives the owner's phone: all but `mail.inbox`, and `event.wait` only for `ci` and `delivered`.
- 4.2: `events.subscribe` takes `tasks` only on a connection that negotiated the feature, else `invalid_argument` with the topic's pointer; `project_id` filters it.
- 4.9: a question to the owner sends a notice with the reason `question`, without its text (tasks.md 9.2).
- 7.1: the topic `tasks` joins the table, with `task.updated` and `mail.updated` (tasks.md 7.4). It has no snapshot.
- 13.1: `role.remove` ends the role's open assignments (tasks.md 2.2).
- 17: on a connection with both features, `usage.models` carries outcomes per model with card S3-T7 (tasks.md 8.2).
- The schema registry of the request decoder and both family lists of `ui/src/ipc/generate-wire.mjs` gain `tasks`.

### 19.3 Store and configuration

One migration step to the next schema version after the newest on `main` when card S3-T1 starts, under the rules of 6.4. It adds two columns to `projects`, the column `roles.seat` unless card CT-1 of control.md has added it, and the tables of tasks.md 6.1. Retention (6.6): tasks, receipts and the journal stay while their project is registered; messages and report texts are deleted 90 days after their task closed (tasks.md 6.3). `config.toml` (6.1) gains `worker_ended_quiet_ms` (300,000) and `mail_lease_ms` (600,000).

## 20. Settings registry (ADE-208)

The core loads the registry from `crates/ade-core/src/settings/registry.json`.
The web bundle reads the same entries for labels, descriptions and section
summaries. Each entry carries its scope, value type, allowed values, default,
effect, restart requirement and guard. Labels, descriptions and effects are
available in English and Russian.

- `settings.list {}` returns the definitions. `ade settings explain ID`
  reads one definition, including its management location if one is present.
- `settings.get {id, project_id?}` returns the definition, current value and
  whether a separate preference has been saved. Unavailable values can be
  `null`. The projects-folder default comes from the platform.
- `settings.set {id, project_id?, value}` and `settings.reset {id, project_id?}`
  return the same result after applying the change. Invalid values return
  `invalid_argument` with `details.expected`. Reapply the same desired value
  after a dropped response. These requests carry no `op_id`.
- In a role tab or an approved external CLI session, project settings use the
  authenticated project. An explicitly supplied project must match it. The
  local owner can supply a project ID. An outside CLI without a session can
  discover settings and read app preferences.
- Enabling the LAN listener or changing its port while active requires
  confirmation in desktop Settings. Disabling the listener or saving its port
  while off applies immediately in Settings. Phone pairing and external CLI
  session approval use their existing flows.
  `settings.set` and `settings.reset` refuse the guarded entries with
  `permission_denied` and the reason `ui_confirmation_required`.
- Setting or resetting project mode requires the owner, as with
  `project.set_agent_mode`. Other seats can read it within their project and
  receive `permission_denied` with `owner_only` when they try to change it.
- The local owner reads and writes `compaction_rule_paths`,
  `compaction_decisions_path` and `compaction_records_directory` under a
  project ID. The first is an ordered array of paths. The other two accept
  a path or `null`. The core stores the policy in schema version 22.
  See [control 7.4](control.md#74-idle-compaction-and-reread-r7).
- The local owner reads and writes `terminal_history_lines` under a project ID,
  an integer from 0 to 10,000. Other seats receive `permission_denied` with
  `owner_only`. See 24.
- The local owner sets and resets `worktree_cleanup`, `worktree_cleanup_days` and
  `worktree_cleanup_project`. Other callers receive `permission_denied` with
  `owner_only`; those with `settings.get` read them, and a paired phone may name
  these three IDs and the two internal document language IDs in `settings.get`. See 4.4.9.
- `new_roles_permission` is `default` or `full`, `default` at first
  ([control 4.1](control.md#41-fields-of-a-role)). The local owner and the paired phone
  change it, and every other caller receives `permission_denied` with `owner_only`.
  A paired owner phone may name `new_roles_permission`, `document_language` and
  `project_document_language` in `settings.set` and `settings.reset`. The phone
  has no generic `settings.*` grant. Other write IDs are refused with `owner_only`. `core.status`, the core snapshot and `core.updated` carry the
  current value under the same name, which is where the window and the phone read
  it; a core of an older build sends none, and the row is not drawn then. The core
  keeps the value beside the other interface preferences in its state folder, not
  in `config.toml`: an older core refuses to start on a key it does not know, and
  a person who goes back a version must still get their projects.
- `document_language` defaults to English. `project_document_language` defaults
  to `inherit`. Both accept all explicit languages available under **Language used
  with you**. ADE resolves the project setting, the app setting, then English
  when planning a launch. When the project inherits, the agent follows a clear
  internal document language rule in the registered project's root AGENTS.md
  ahead of the fallback. ADE does not parse the file. Reset clears the saved
  choice. The local owner and paired owner phone can change both choices subject
  to the existing scope and revocation checks.
- Task review and CI policy, account records, subscription overage consent and
  catalogue workflows name their existing screens or commands. Their domain
  APIs retain their existing authorization and consent checks.

From a role terminal, `ade settings list`, `ade settings explain terminal_screen_reader`,
`ade settings set terminal_screen_reader true` and
`ade settings reset terminal_screen_reader` use this contract. Add `--json`
for structured output.

The registry entry `theme` (ADE-204) is an app setting the core keeps with the
other interface preferences. It takes `system`, `dark` or `light` and
defaults to `system`: the device's colour scheme, or dark when the device
states none. The desktop window states the scheme to its page (platform.md 8).
A browser, the phone's included, has only its `prefers-color-scheme` media
query, which answers light both for light and for no preference, so light
applies there. A window applies the value it reads, the default after a reset
included, and keeps a copy on its device. Before the core answers, and so
before the first paint, every entry page applies that copy, so a light start
shows no dark frame. A value read later from the core replaces it.

## 21. Private meeting imports (ADE-214)

The local owner peer can import recordings for a registered project from the desktop. The phone, remote carriers and delegated agent and CLI seats have no meeting grants. The schema is `meetings.schema.json`.

- `meeting.list` returns the project's meeting metadata and current roster, host support, whether an import occupies the host, and the bytes missing from the local model and engine cache. It returns no source paths or transcript text.
- `meeting.import` accepts a client-generated UUIDv7, title, date with optional local time (`YYYY-MM-DD` or `YYYY-MM-DDTHH:mm`), consent confirmation, retention choice, and one to eight absolute WAV paths on the host. A single mixed track has no roster ID. Separate tracks each take a distinct current project roster ID. The core snapshots the chosen names and uses the shared start at time zero. It sorts overlapping segments by time and track number. A repeated import ID addresses the original record while it exists.
- The host runs one cancellable job at a time. It copies supported 16-bit PCM WAV (8–48 kHz, mono or stereo, up to 60 minutes per file and 512 MiB combined) into private storage. Linux x86-64 and ARM64 run the upstream CPU whisper.cpp CLI with the multilingual Tiny model, four threads at most, and a 45-minute deadline for the job. The first import shows the expected download size. The pinned, checksum-verified runtime cache is independent of the meeting data.
- `meeting.get` returns one meeting and up to 60 segments at a time, with offsets in milliseconds, track numbers, speaker snapshots and a next offset. The owner sees importing, processing, failed or ready. Mixed audio uses one label. A roster assignment records the uploader's mapping of files to people.
- Project meeting data is private to the host user in ADE's data directory. The core removes its source copies before reporting ready unless the owner chose to keep them. A failure or cancellation removes staging copies and partial transcripts. Core startup cleans up interrupted imports. `meeting.cancel` requests cancellation, and `meeting.delete` removes the audio copy, transcript or entire settled meeting. Deletion leaves the original files selected for import in place. The transcript stays out of project files, agent context, logs and the event journal.

## 22. Router configuration import (ADE-273)

[Import](import.md) defines the accepted file profiles and mapping. The `accounts` feature
includes three calls on the local owner peer connection. The phone, role and scoped CLI
connections cannot invoke them. The desktop Settings dialog uses the native file picker.

- `account.import.preview` takes the two absolute file paths and optional decisions in
  source row order. Omit a row's decisions with an empty object. To revise decisions against the
  same files, provide the earlier `previous_preview_id`. The call returns an opaque
  `preview_id`, readiness, account, pin and role rows, live projects and account selections.
  Role account selections use a live account UUID or `source:<zero-based account row>`.
  The selected account determines the role client. `by_plan` takes the place of the account in a
  project with a plan. `take_model` answers whether the role gets the file's model and effort
  ([import](import.md), Model and effort). `rules` takes the router's selection rules into the
  pick policy, by the `id` of each row in the preview's `rules`; a rule without an answer stays as
  it is ([import](import.md#selection-rules)). `standing`, `reread` and the project answers in
  `rereads` decide whether a role stands and which files come back to it after a compaction
  ([import](import.md), Standing record and Rereading). A role key of `pm` or `lead` confirms the
  corresponding control set. A reduced pin requires both `apply` and `reduced`.
- `account.import.confirm` takes only the `preview_id` of a ready preview. It re-reads the files,
  checks their byte digests and revalidates the destination under the immediate store transaction.
  Its receipt counts changed accounts, project settings and roles. The rules taken are written to
  the pick policy file after the commit, and `rules` in the receipt says whether they were. Retrying
  a committed token returns that receipt, and first writes the rules it says are not saved. An identical repeat in a new preview produces zero changes and no
  additional persisted receipt.
- `account.import.cancel` discards a pending `preview_id` and returns an empty result.
  Preview and cancellation perform no persistent writes. The core keeps up to eight previews
  for fifteen minutes. A restart discards these previews and retains committed receipts.

Source profile errors return `invalid_argument` with a file name, a pointer over known field
names and row indexes, and a stable reason such as `required_field`, `unsupported_version`,
`duplicate_key`, or `expected_number`. Confirmation can return `preview_expired`,
`choices_required`, `source_changed`, or `destination_changed` as its reason. The core
keeps pending session IDs, selected clients and accounts, languages, and ordered read paths
in its private store. The local owner preview displays the pending session ID. Native role
and event frames have no pending session and no read list. The two files the owner takes for a
role are its settings from then on, and the frames carry them as after `role.set_control`. The receipt contains counts only.

## 23. Project owner pages (ADE-309)

The [owner pages contract](owner-pages.md) adds project proposals with owner verdicts,
the decision log and a status view fed by existing role, terminal, Run and CI state. It defines the
`owner_pages` feature, its grants and event topic, and the one-time desktop import.

The proposal round holds ADE-stored media with authenticated byte reads. Decision entries
keep replacement and withdrawal history, including imported legacy IDs. Verdicts write
a message through the role mailbox in the same commit as the answer or revision.

## 24. Terminal history as a project setting (ADE-193)

Task ADE-193, 2026-12-14. The terminal history of 5.1 becomes a setting of each project, which the owner changes on the project's «Настройки».

### 24.1 The value and its bound

- `Project.terminal_history_lines`: an integer from 0 to 10,000, default 1,000. `project.list`, `project.register` and `project.updated` carry it. A core of an older build does not send it, and the window then does not show the field.
- Bound: the core keeps the history of every terminal in its own memory for as long as the terminal lives, one row of cells per line at the terminal's width, and a project can have many terminals. So the most a project can ask for is 10,000 lines per terminal, the history every terminal had before ADE-39, and the core's memory grows by at most that much for each terminal. Event: before ADE-39 each terminal held 10,000 lines while a view showed 1,000.
- The settings registry (20) holds it as `terminal_history_lines`: scope `project`, kind `integer`, from 0 to 10,000, default 1,000, guard `owner_only`. `settings.set` and `settings.reset` change it; a value outside the range returns `invalid_argument` with `details.expected`. Only the local owner changes it. A role tab, a delegated seat and an external CLI session receive `permission_denied` with `owner_only`. A paired phone (4.7, 4.8) has no `settings.*` in its grants and may change only `new_roles_permission` (20), so the project's «Настройки» on the phone shows the value without the field and without «Сохранить». Event: the field on a paired phone sent `settings.set`, and every save failed. A change publishes `project.updated`.
- A terminal that runs keeps its history; terminals whose emulator the core creates after the change get the new value (5.1). `snapshot_lines` (5.2) and the view's scrollback (4.5.4) follow the history of each terminal.

### 24.2 Store

One migration step to schema version 28 (6.4):

```sql
ALTER TABLE projects ADD COLUMN terminal_history_lines INTEGER NOT NULL DEFAULT 1000
  CHECK (terminal_history_lines BETWEEN 0 AND 10000);
```

Every existing project gets 1,000, the history it had before the step. The core reads every project's value when the store opens, a removed project's included because `project.register` can restore it, before recovery restores any terminal, and keeps it in memory beside its terminals; `settings.set` writes the column and the value in memory together.
