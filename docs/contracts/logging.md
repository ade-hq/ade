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

2.5 `core.log` has a limit of 16 MiB (`CORE_LOG_LIMIT`), checked by every start that gives the core this file, before the core runs. A file over the limit loses its older part: whole lines stay, the newest ones, at most half the limit. It remains the same file, with its owner and permissions. A file at the limit or under it is not written, and a missing one is created empty. Nothing shortens the file while a core runs, so a core that runs for long can take it past the limit until the next start.

The number follows from what the file is read for: what a client was refused over the last days, not only since the last start (1.2). A refusal is a line of about 110 bytes. An open page that asks every 2 s and is refused each time writes 43,200 lines a day, 4.7 MB. The 8 MiB that stay hold almost two days of that, or almost four weeks of one refusal every 30 s.

2.6 A file that cannot be shortened stops nothing: the core starts, the newest half of the file is still there, and the start adds the line `core.log not shortened` to it (section 3). Another process can still write to the file while a start shortens it: a core that has given up its lock but not yet written `core stopped`, or a second core started at the same moment. Every writer appends, so its line lands at the end of the file as it then is. A line written after the start has read the newest part and before it has cut the file is lost.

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
| `core.log not shortened`                           | warn                       | `error`: the system's error, which names no path            | the start of a detached core, straight into `core.log` (2.6)                        |
| `store write slow`, `store wait slow`              | warn                       | `op`, `ms`, `unsaid`                                        | the store (3.3)                                                                     |
| `merge check timed`                                | info                       | `op`, `members`, `passes`, `ms`, `ci_turn_ms`, `github_ms`, `github_calls`, `git_ms`, `git_calls`, and `code` when the answer is an error | IPC dispatch of `merge.check` and `merge.approve`, once per request that ran the check (3.4) |
| `stop event unavailable`                           | warn                       | none                                                        | the Windows platform, when another owner holds the stop event's name (platform 3.3) |

3.1 `exit_status`, `reason` and `code` are their wire forms (core-ipc 2.9, 7.1): an object as JSON, for example `{"kind":"unix_code","code":3}`, and a name bare, for example `exited` or `not_found`.

3.2 Never in an event: file contents, terminal output, command lines and arguments, environment names and values, paths of the owner's files, tokens, request bodies and URLs. A field that could hold one of them is left out rather than cut short.

3.3 `store write slow` is a statement or a transaction that kept the core's writing connection to the store for a second or longer, from its beginning to the end of its commit; every commit waits for the disk. `store wait slow` is a wait of a second or longer for the store's lock, whatever was done under it, measured by the core's look at the mail twice a second, so a lock held for less than a second and a half can pass unseen. `op` names what was written, by kind and table, for example `insert account_moves, insert pick_history`, at most six; for a wait it is the statement that ran before it. It never holds a value: a word that is no table of the store is written as `?`. The line begins with the ready store, so the schema steps and the clean-up of its opening are not covered, and a transaction that is rolled back is no write. Of both together there is at most one line a minute, and `unsaid` counts the slow ones since the last line that got none.

3.4 `merge check timed` is written when the core has its answer, also when the caller gave up before. `ms` is the whole request and `passes` how often the check ran, 1 to 3 (it runs again when a task changed under it). `ci_turn_ms` is the wait for the turn to read CI: the one reader at a time and the 3 s between two reads. `github_ms` and `github_calls` are the `gh` processes of the request, the token read included. `git_ms` and `git_calls` are its Git processes. What is left of `ms` is the store and the wait for Git's own queue. The line holds numbers and the operation's name only.

## 4. Cards

| #     | Card                                                                           | Size                       | Needs         | Acceptance                                                                                                                                                                                                                                   |
| ----- | ------------------------------------------------------------------------------ | -------------------------- | ------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| S1-L1 | `ade-core` log setup in `src/log.rs`, the events of section 3, platform events | about 300 lines with tests | this contract | a new test, `crates/ade-core/tests/logging.rs`, captures a terminal's spawn and exit and finds both events and no environment value; another keeps the HTTP client crates at `warn` at every level; `cargo deny` and the licence checks pass |

## 5. Risks

R1. A future event adds a field that carries a path or a value. Mitigation: section 3.2 binds every new event, and review checks it.

R2. A crate outside the list of 2.3 logs URLs at `debug`. Mitigation: `debug` and `trace` are for development only; the default is `info`.

## 6. Sources

Sources read on 2026-12-23: `tracing-subscriber` 0.3 documentation for `fmt::Layer::with_ansi` and the crate's feature flags; `platform.md` 3.3 for where the core's stderr goes. On 2026-12-24: the standard library's `sys/fs/windows.rs`, where a file opened for append alone gets no `FILE_WRITE_DATA`, which Windows needs to shorten it; a start therefore opens the file a second time.
