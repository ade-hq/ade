# ADE logging: core and platform logs in the release build (S1 contract)

Task ADE-40, 2026-12-23, stage S1. Contract for the core's and the platform layer's log: where it goes, which level it starts at, what it records and what it never records. It uses `platform.md` ("platform N") for the service, the detached start and the stage trace, and `core-ipc.md` ("core-ipc N") for requests, error codes and events.

Ownership: the core (`ade-core`) installs the only log subscriber and writes the log; the platform layer (`ade-platform`) emits events into it and installs nothing. The window's own log (`desktop.log`, platform 4.2) is not part of this contract.

Words: an event is one log line. A level is one of `error`, `warn`, `info`, `debug`, `trace`; a level lets through its own events and those of every level before it in that list. A target is the Rust module that emits the event.

Rules that bind this contract: an event carries ids, operation names, error codes, counts and exit statuses only, never file contents, command arguments, environment values, tokens or request URLs (section 3). The log never blocks a request for longer than one write to stderr.

## 1. Cases

1.1 A terminal or an agent does not start. The owner reads `journalctl --user -u ade-core` and finds the spawn failure with its error code, or the spawn and the exit with the exit status.

1.2 A client reports an error. The log names the operation and the code the core returned.

1.3 A worktree is not created or not removed. The log names the operation's result: the worktree's id, or the error code.

1.4 The core does not come up. The log shows the version that started and whether the IPC listener became ready.

## 2. Output and level

2.1 The service (`ade-core --service`) writes the log to stderr, one text line per event, without colour codes: the time in UTC, the level, the target, the message and the fields as `name=value`. Under the systemd user unit stderr reaches the journal (platform 3.3); a detached core writes stderr to `core.log` in the logs directory (platform 3.3). The unit file does not change.

2.2 `ADE_LOG` sets the level: `off`, `error`, `warn`, `info`, `debug` or `trace`, in any case. Unset, the level is `info`. A value that is none of these gives `info` and one `warn` event that says so; the event does not repeat the value.

2.3 `reqwest`, `hyper`, `hyper_util` and `h2` stay at `warn` at every level, and at `error` or `off` when `ADE_LOG` asks for that. Event: their `debug` and `trace` lines can contain request URLs, and a URL can carry a token.

2.4 Only the service installs the log. The `ade` command, the hook, memory and MCP launchers and the installer keep their own output.

## 3. Events

| Event                                              | Level                      | Fields                                                      | Where                                                                               |
| -------------------------------------------------- | -------------------------- | ----------------------------------------------------------- | ----------------------------------------------------------------------------------- |
| `core starting`                                    | info                       | `version` (the build id)                                    | the service, before the instance lock                                               |
| `IPC listener ready`                               | info                       | none                                                        | the core, once the endpoint serves                                                  |
| `core stopped`                                     | info, error with a failure | `version` (the build id), and `exit_status` with a failure  | the service, after the ordered stop                                                 |
| `terminal spawned`                                 | info                       | `terminal`, `generation`, `pid`                             | the PTY lifecycle                                                                   |
| `terminal spawn failed`                            | warn                       | `terminal`, `generation`, `code`                            | the PTY lifecycle                                                                   |
| `terminal exited`                                  | info                       | `terminal`, `generation`, `exit_status`, `reason`, `forced` | the PTY lifecycle, when `terminal.exited` is published (core-ipc 7.1)               |
| `worktree created`                                 | info                       | `worktree`, `project`                                       | IPC dispatch of `worktree.create`                                                   |
| `worktree removed`                                 | info                       | `worktree`                                                  | IPC dispatch of `worktree.remove`                                                   |
| `worktree create failed`, `worktree remove failed` | warn                       | `code`; the remove also `worktree`                          | the same                                                                            |
| `request failed`                                   | warn                       | `op`, `code`                                                | every error response the core sends (core-ipc 2.9)                                  |
| `terminal containment`                             | info                       | `mode`: `cgroup` or `session`                               | the Linux platform, once per platform (platform 1.5, 11.7)                          |
| `stop event unavailable`                           | warn                       | none                                                        | the Windows platform, when another owner holds the stop event's name (platform 3.3) |

3.1 `exit_status`, `reason` and `code` are their wire forms (core-ipc 2.9, 7.1): an object as JSON, for example `{"kind":"unix_code","code":3}`, and a name bare, for example `exited` or `not_found`.

3.2 Never in an event: file contents, terminal output, command lines and arguments, environment names and values, paths of the owner's files, tokens, request bodies and URLs. A field that could hold one of them is left out rather than cut short.

## 4. Cards

| #     | Card                                                                           | Size                       | Needs         | Acceptance                                                                                                                                                                                                                                   |
| ----- | ------------------------------------------------------------------------------ | -------------------------- | ------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| S1-L1 | `ade-core` log setup in `src/log.rs`, the events of section 3, platform events | about 300 lines with tests | this contract | a new test, `crates/ade-core/tests/logging.rs`, captures a terminal's spawn and exit and finds both events and no environment value; another keeps the HTTP client crates at `warn` at every level; `cargo deny` and the licence checks pass |

## 5. Risks

R1. A future event adds a field that carries a path or a value. Mitigation: section 3.2 binds every new event, and review checks it.

R2. A crate outside the list of 2.3 logs URLs at `debug`. Mitigation: `debug` and `trace` are for development only; the default is `info`.

## 6. Sources

Sources read on 2026-12-23: `tracing-subscriber` 0.3 documentation for `fmt::Layer::with_ansi` and the crate's feature flags; `platform.md` 3.3 for where the core's stderr goes.
