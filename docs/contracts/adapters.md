# ADE agent adapters, role tabs and single-agent mode (S2 contract)

Task ADE-15, 2026-12-09, stage S2. Docs and schemas only: no product code. Every S2 implementation card in section 11 builds against this contract.

Ownership. This document owns how the core starts an agent CLI in a project worktree inside an ADE terminal, how it assigns, binds and resumes the vendor's session, how it learns the session's state and token usage, the identity of a role's tab across restarts, and single-agent mode. `docs/contracts/core-ipc.md` owns the wire protocol, the store, terminal semantics and errors; its section 13 lists what S2 adds there and points here. `docs/contracts/platform.md` owns the OS primitives. `docs/contracts/accounts.md` (ADE-14) owns the account record (ADE-14): accounts, homes, the variable each agent CLI reads for its home, detection of installed CLIs, the launch account order, limit readings, moving a session to another account and history sharing. This contract uses ADE-14's `AccountClient` for the agent CLI's kind, its `AccountBinding` (on the tab as `Terminal.accounts`) for the account a generation runs under, and the program path and home the account record (ADE-14) supplies; it defines none of its fields.

Machine-readable additions are the `Adapter*` value types, the event data `adapter_role_data` and `adapter_role_removed_data`, and the `adapter_<verb>_args` and `adapter_<verb>_result` definitions in `contracts/core-ipc/common.schema.json` (one block, after `Terminal`), and two optional fields on existing objects: `Terminal.agent` (after ADE-14's `Terminal.accounts`) and `Project.agent_mode`. The agent CLI kind is ADE-14's `AccountClient`. `ui/src/ipc/wire.generated.ts` is regenerated from them. The request and response wrappers, the event definitions, their conformance examples and the Rust types come with the S2 core card (S2-1 in section 11), because the conformance test requires a Rust decoder and a typed round trip for every wrapper (the lead's answer to an ADE-15 question).

Words. "Agent CLI" is the vendor program the core starts: Claude Code (`claude`), Codex (`codex`), Qwen Code (`qwen`) or Antigravity CLI (`agy`). Its kind is ADE-14's `AccountClient`: `claude_code`, `codex`, `qwen_code`, `antigravity`. "Client" keeps its core-ipc meaning: a program on the other end of an IPC connection. "Vendor session" is the agent CLI's own conversation: a Claude Code session id, a Codex thread id, an Antigravity conversation id, a Qwen Code session id. "Must" is a requirement on the implementation. "My inference" marks a conclusion the cited source does not state.

Owner's decisions that bind this contract:

- Decision 45: no security machinery beyond the real need, so there is no sandboxed launcher. Agents run as the owner's user, as they do when the owner types `claude` in a terminal.
- Protection by real likelihood. Each check below that protects anything names the ordinary event it stops.
- Items 4 and 5 of the full list in `docs/product.md`: after a restart the role keeps the same tab and the same row, with no dead tabs and no old sessions beside live ones; a project can work with one agent and no team.

Every vendor fact carries its source in brackets, by the short names of section 12, all read on 2026-12-09.

## 1. Model

### 1.1 Role, role tab, generation, vendor session

- Role. A named seat in a project that one agent CLI fills at a time: id (UUIDv7, issued by the core), `project_id`, `key` (the slug rule of core-ipc 4.1, unique among the project's roles), `title`, and its launch preferences: `client`, `model`, `effort`, and the worktree it works in. Its saved account per client is ADE-14's `role_accounts` (accounts.md 3.4), rule 2 of the launch order. In S2 the only role is the single agent of a project in single-agent mode (section 9), key `agent`. S3 adds team roles (PM, lead, worker, reviewer) under the same record; their meaning and their grants are S3's and S12's.
- Role tab. The one terminal (core-ipc 4.5.1) bound to a role. It is created by the role's first start and closed only when the role is removed. A terminal is a role tab exactly when its `agent` field is present.
- Generation. As in core-ipc 4.5: one process run inside the tab, numbered from 1. An agent generation records its launch: client, account, model, effort, session mode and the vendor session id (section 5).
- Vendor session. The agent CLI's own conversation, owned by the agent CLI and stored in its home. ADE stores only the id and where it was bound. A resume is a new generation that continues the same vendor session.

### 1.2 Invariants: no dead tabs

- I1. One role, one tab. At most one non-closed terminal carries a given `role_id`, and a role has at most one terminal in its life. The store enforces it with a unique index (core-ipc 13.4).
- I2. Restart, resume and replacement never create a terminal. Each is a new generation in the same terminal id, with the same tab position and the role's title.
- I3. A role's tab is never `closed` while the role exists. When the agent CLI exits by itself, or is stopped, the tab is `exited`, keeps its last screen (core-ipc 4.5.4) and offers "Resume" (when 5.1 allows it) and "New session". After a core crash or a reboot it is `lost` with the same actions (core-ipc 1.6). The tab is never duplicated to show an older session. Only `role.remove` and the removal of the project (section 8), which also removes its roles, close a role tab.
- I4. The session lease: a vendor session runs in at most one generation at a time. The lease belongs to a generation from its spawn until that generation has ended with `survivors: none` (core-ipc 4.5.10). A `lost` or `exited` generation whose survivors are `possible` keeps it until the flag clears. A session id belongs to the client that made it: the same text held by a generation of another client (Claude Code and Qwen Code each keep their own session files) is no holder. An operation that ends a role's generation and starts another on the same session (Resume through `agent.relaunch`, ADE-14's move) checks the lease twice:
  - At admission, before the stop: the lease is free or owned by the role's current generation, the one the operation stops. Held by another role's generation: `session_busy`. Held by an earlier generation of this role: `not_resumable` with reason `lease_held`.
  - At the spawn, after the stop: the lease is free, which takes the stopped generation's proof of exit. A clean stop gives it. A stop that leaves survivors `possible` does not, and the spawn is refused with `not_resumable` (`lease_held`); the stop has happened, and the tab stays `exited` with its binding.

  Starts, resumes and replacements of one role run in the role's serial order (core-ipc 2.8). Events it stops: the owner presses Resume in the window and on the phone at the same moment; two roles are pointed at one session; after a core crash the old agent process survives in its process tree and still appends to the transcript. In each case two processes would write one session. Cost: session containment (Linux without a systemd user manager, and macOS) marks every ended generation's survivors `possible` (core-ipc 4.5.10), so there Resume and moves of a session stay unavailable until 4.5.10 clears the flag.

- I5. Replacing the agent CLI (for example Claude Code by Codex) keeps the role and its tab. The previous vendor session id stays in the role's history, for display only. Returning to an earlier session of the history through ADE is deferred to card S2-11 (section 11). In S2, Resume continues only the role's current binding.

## 2. The adapter interface

Each agent CLI has one adapter in the core. The adapter turns a launch request into a command line, environment and files, names the sources it reads, and turns what those sources report into observations. It never spawns, writes to a terminal or touches the store itself; the core does that through the paths core-ipc already defines.

```rust
/// One per agent CLI. Pure: no I/O except reading the files `sources` names
/// and the settings files 4.1 lists. It never reads the account store.
pub trait AgentAdapter: Send + Sync {
    fn client(&self) -> AccountClient; // ADE-14
    fn launch(&self, request: &LaunchRequest) -> Result<LaunchPlan, AdapterError>;
    /// Called with each forwarded report (section 3), each new record of a bound session file,
    /// each write to the tab's input (core-ipc 5.4) and the process exit. `GenerationView` carries the
    /// plan's expected id, the binding and whether input reached the tab since the spawn.
    fn observe(&self, generation: &GenerationView, input: SourceInput<'_>) -> Vec<Observation>;
}

pub struct LaunchRequest {
    pub role_id: Uuid7,
    pub terminal_id: Uuid7,
    pub generation: u32,
    pub cwd: CanonicalPath,              // the role's worktree (core-ipc 4.4)
    pub account: LaunchAccount,          // resolved by the core before the call (2.1 step 1)
    pub session: SessionRequest,         // New { id: Option<Uuid> } | Resume { id: String }, the current binding only
    pub model: Option<String>,           // passed through, never validated by ADE (section 4.3)
    pub effort: Option<String>,          // passed through as written (section 4.3)
    pub prompt: Option<String>,          // first prompt, up to 64 KiB
    pub title: String,                   // the role's title
    pub forwarder: AbsPath,              // this core's own executable, for `--ade-hook` (section 3)
    pub generation_dir: AbsPath,         // private per-generation directory (section 2.2)
}

/// Core-owned launch input. `binding` is the attribution the tab records as `Terminal.accounts`;
/// the other fields are what the core resolved for that account, so the adapter needs no lookup.
pub struct LaunchAccount {
    pub binding: AccountBinding,         // client, account_id, resolved_by (ADE-14)
    pub program: AbsPath,                // the client's executable for this account (accounts.md 2.1)
    pub home: Option<CanonicalPath>,     // effective home; None when it is the client default (accounts.md 3.2)
    pub kind: AccountKind,               // subscription | api_key | prepaid (accounts.md 1.4)
    pub client_version: Option<String>,  // from detection (accounts.md 2.1), for the version gate of 4.1
}

pub struct LaunchPlan {
    pub program: AbsPath,                // LaunchAccount.program
    pub args: Vec<Arg>,                  // Arg::Plain(String) | Arg::Prompt(String): stored as `<prompt>`
    pub env_set: Vec<(String, String)>,
    pub env_remove: Vec<String>,
    pub files: Vec<(RelPath, Vec<u8>)>,  // written into generation_dir before the spawn
    pub session: SessionBinding,         // Expected(id) when the adapter chose or resumes it; Pending otherwise
    pub sources: Vec<StateSource>,       // Forwarder(source) | SessionFile(rule) | ProcessExit
}

pub enum Observation {
    SessionVerified { id: String, by: BoundBy },        // launch | transition (5.2)
    SessionUnverified { seen: Option<String> },         // an in-generation change the adapter cannot verify
    Confirmation(Confirmation),                         // once per generation launched with an expected id (5.3)
    State { state: AgentState, at: Timestamp },         // display state (6.1)
    IdleConfirmed { at: Timestamp },                    // confirmed idle (6.1)
    IdleCleared,
    Limit { kind: LimitKind, resets_at: Option<Timestamp> },
    Model { model: String, effort: Option<String> },
    Usage(UsageRecord),                                 // one vendor record, with its record id (section 7)
    Unreadable { source: StateSource, detail: String }, // a record the adapter could not parse
}

/// What a `SessionStart` report says, with the generation from the report's envelope (section 3).
pub struct SessionStartEvidence {
    pub generation: u32,
    pub source: StartSource,              // startup | resume | clear | compact | fork
    pub session_id: String,
    pub transcript_path: Option<AbsPath>, // the hook's common input field
}

/// The identity check of 5.3: one result per generation whose plan has `Expected(id)`.
pub enum Confirmation {
    /// The generation's first `SessionStart` has the expected id and the launch's source
    /// (`startup` for new, `resume` for resume).
    Confirmed(SessionStartEvidence),
    /// The first `SessionStart` has another id or another source.
    Mismatch(SessionStartEvidence),
    /// The generation ended before any `SessionStart`.
    Ended { generation: u32, input_seen: bool },
}
```

### 2.1 How a plan becomes a generation

For a project created by `project.create_sandbox` (core IPC §4.3), the core uses the same tab, PTY, hook and session paths with the bundled `ade-replay` program, a sandbox-owned transcript home and one local scenario per role. The project origin admits this path, and the core verifies the assigned checkout before launch. The generation has no account binding and uses only ADE's hook settings. Normal project starts continue through account resolution. The session lease rules also apply to replay generations.

1. The core resolves the account by the launch order of accounts.md 3.1 (ADE-14) and builds the `LaunchAccount`: the program's absolute path, the effective home, the kind and the detected version. The tab records only the `AccountBinding` as `Terminal.accounts` (ADE-14), as attribution.
2. `launch` builds the plan. The core creates `generation_dir` with `Paths::ensure_private_dir` and writes `files` into it.
3. Before the spawn of a resume, the core drains the previous generation's reader of the bound session file and records the pre-spawn boundary (section 7 rule 3), then checks that the lease is free (I4).
4. The core starts the generation by the order of core-ipc 4.5.3 (queue, admission, spawn, record), with the plan in place of the shell: `program` is the PTY's root process, with no shell between, so the agent CLI's exit is the generation's exit and a stop is the close procedure of core-ipc 4.5.9. The environment is built as in core-ipc 4.5.3 (base environment, terminal variables, ADE's variables), then the account's home variable by the launch environment rule of accounts.md 3.2 (ADE-14), then `env_set`, and finally every name in `env_remove` is removed with `Environment::remove` (platform.md 1.3).
5. ADE's variables for an agent generation are `ADE_TERMINAL_ID`, `ADE_GENERATION` and `ADE_ROLE_ID`. The forwarder (section 3) reads the first two.
6. Stored with the generation: client, account id, program, arguments with each `Arg::Prompt` stored as `<prompt>`, environment names (values never, as core-ipc 4.5.3), model, effort, session mode and the vendor session id when known. The prompt text is not stored; the agent CLI keeps it in its own transcript. Every agent CLI of section 4 takes the first prompt on its command line, so ADE never types a prompt into a tab.

### 2.2 Files ADE writes, and what it never touches

- ADE never edits an agent CLI's own configuration in a home it did not create: no change to `~/.claude/settings.json`, `~/.codex/config.toml`, `hooks.json` or `~/.gemini/...`. Per-launch flags and files in `generation_dir` carry everything an adapter needs. This keeps the owner's own setup (Rulesync output, their hooks, their status line) as it is; item 12 of the full list in `docs/product.md` asks for one description file per agent CLI, without editing another program's configuration. Writing into homes ADE manages is S11's projection, not an adapter's.
- `generation_dir` is `<state>/agents/<terminal id>/<generation>/` (core-ipc 13.5). It holds, for Claude Code, the settings file passed with `--settings` (section 4.1). The core deletes it when the generation ends and the agent CLI can no longer read it.

## 3. Reports from agent CLIs: the forwarder

Hooks and notification programs of the agent CLIs run a command and pass it JSON. ADE's command is its own core binary in a second mode, `ade-core --ade-hook <source> [<event>]`, dispatched by `main()` before it takes the instance lock, as `--ade-env-dump` is (core-ipc 1.1). `<source>` is `claude_hook`, `claude_statusline`, `codex_notify`, `qwen_hook` or `antigravity_hook`. For Claude Code the settings file of 4.1 registers each hook event with its own command line, so `<event>` (for example `Stop`) reaches the forwarder as an argument and does not depend on parsing the payload. Qwen Code's per-launch file (4.4) does the same with an argument list: `--ade-hook qwen_hook <event>`.

1. For Codex's `notify`, the last argument is the payload [cx-config-advanced "Notifications": "The script receives a single JSON argument"]. The preceding arguments after `codex_notify` carry the owner's notifier program and arguments, when configured. The forwarder starts that program first with the original payload argument, including when the ADE markers are missing or the payload cannot be parsed.
2. To send an ADE report, the forwarder needs `ADE_TERMINAL_ID` and `ADE_GENERATION` in its environment. A Claude Code hook "inherits the parent environment" [cc-hooks "Common input fields"]. A Codex `notify` program gets a snapshot of the Codex process environment taken when a thread's hooks are bound, applied after `env_clear` and filtered by Codex's `scrub_non_inheritable_env_vars` [cx-src `hooks/src/registry.rs` `Hooks::new`, `command_from_argv`]. S2-5's fixture checks that `ADE_*` survives this filter. The forwarder then reads JSON on stdin for command hooks and Claude Code's status line [cc-statusline "It receives JSON session data on stdin"; cc-hooks "Common input fields"; ag-hooks "Input and output contract"], or uses the Codex payload argument. It reads at most 256 KiB plus one byte for ADE. A larger payload produces `payload: {}` with `truncated: true` and `payload_bytes` set to what was read. The event comes from the argument, and the forwarder does not parse partial JSON.
3. It connects with `LocalIpc::connect` (platform.md 2.2), sends one notification `adapter.report` (`adapter_report_args`: terminal id, generation, source, event, payload, `truncated`, `payload_bytes`) and exits with status 0 and no output, whether or not the send worked (`claude_statusline` differs only in its output, 4.1). Connect and send together are bounded by 2 s. Exit 0 without output means "no decision" to a Claude Code hook [cc-hooks "Exit code 0"], so the forwarder never changes what the agent CLI does, and a stopped core costs the agent nothing.
4. The core accepts a report only while its terminal's current generation is live and `source` belongs to that generation's client. A delayed report cannot revive an exited tab. For role adapters with a launch-correlated identifier, the session rules of 5.2 apply in two phases:
   - Until the generation's first `SessionStart`, the binding is `pending` with the expected id, the one ADE passed with `--session-id` or `--resume`. That first `SessionStart` is checked against the expectation (the `Confirmation` of 5.3): the expected id with the launch's source makes the binding `verified`; another id or another source makes it `unverified`. Reports that come before it count for the display and the limit readings only.
   - After it, a report whose session id is not the verified binding is accepted only as a verified transition of 5.2; otherwise it marks the binding `unverified` and changes nothing else.

   A live plain terminal with an ADE-installed hook and an unbound Codex role each accept reports for their own notification episode only (ADE-44). For an unbound Codex role, `notify` leaves the binding, displayed state, Resume eligibility and usage unchanged (6.3).

   Dropped reports are counted in the terminal's diagnostics. A truncated hook report clears confirmed idle (6.1) and changes nothing else; a truncated status line report changes nothing.

Why the provenance holds for Claude Code: ADE's hooks and status line are only in the per-launch `--settings` file, which only the launched process reads. A `claude -p` that the agent runs from its shell inherits `ADE_TERMINAL_ID` but reads the owner's settings, not ADE's file, so it sends no ADE reports (my inference from cc-settings "Settings precedence", where `--settings` is the command line level of one session). The session check of 5.2 covers what that inference misses. Nothing more is checked: any process of the owner can reach the endpoint anyway (core-ipc 3.1), so a secret token would stop no event that happens in ordinary use.

Order. Claude Code hooks carry `session_id` but no turn sequence [cc-hooks "Common input fields"], and reports from separate forwarder processes can arrive out of order. The core applies them in arrival order, with two conservative rules for confirmed idle (6.1). A hook report that arrives after `idle_prompt` clears the confirmation, whichever turn it belongs to. An `idle_prompt` report is ignored when input reached the tab in the 5 s before it arrived: the hook may have fired before that input, and the forwarder's send alone may take 2 s. Status line reports are not activity by themselves (6.1).

## 4. Launch per agent CLI

### 4.1 Claude Code (first)

| Item | ADE's command line and environment | Source |
| --- | --- | --- |
| Program and folder | The account's `claude` path (ADE-14); the PTY's working directory is the role's worktree. | ADE-14; core-ipc 4.5.3 |
| Home | By accounts.md 3.2 (ADE-14). The variable is `CLAUDE_CONFIG_DIR`: "Override the configuration directory (default: `~/.claude`). All settings, session history, and plugins are stored under this path"; transcripts live under it (5.1). | accounts.md 3.2; cc-env-vars |
| New session id | ADE chooses a random UUID and passes `--session-id <uuid>`: "Use a specific session ID for the conversation (must be a valid UUID)". The binding is verified by the first `SessionStart` (5.2). | cc-cli `--session-id` |
| Resume | `--resume <session id>`. "When you pass a session ID, Claude Code searches the current project directory and its git worktrees, then every other project on this machine"; it accepts "the absolute path to a session's `.jsonl` transcript file" in place of the id, which ADE-14's move between account homes can use. An unknown id prints `No conversation found with session ID: <session-id>`. | cc-cli `--resume`; cc-sessions "Resume by session ID or name" |
| Model | `--model <alias or full name>`: overrides the `model` setting and `ANTHROPIC_MODEL`. | cc-cli `--model` |
| Effort | `--effort <level>`, passed as written. Today's options: "`low`, `medium`, `high`, `xhigh`, `max`, or `ultracode`. Available levels depend on the model". When the launch names an effort, ADE removes `CLAUDE_CODE_EFFORT_LEVEL` from the child's environment, because that variable "overrides `--effort` and `/effort`". A settings file `env` entry still wins: "Claude Code writes each `env` entry into the process environment, replacing the value inherited from the shell". So the role records the requested effort, and the adapter shows the level Claude Code reports: the status line payload's `effort.level`, which "shows the level Claude Code ran instead" when the model does not support the requested one. Until a status line payload arrives, or when there is none (next row), the effort is shown as requested, not as applied. ADE does not rebuild Claude Code's settings precedence itself. | cc-cli `--effort`; cc-env-vars "Precedence"; cc-statusline "Available data" |
| First prompt | The last argument: `claude "query"` starts an interactive session with that prompt; `claude -r "<session>" "query"` resumes with it. | cc-cli commands table |
| Display name | `--name <role title>`: "shown in `/resume` and the terminal title". | cc-cli `--name` |
| Reports | `--settings <generation_dir>/claude-settings.json` holding `hooks` (section 6.2), one `command` hook per event running `<forwarder> --ade-hook claude_hook <event>`, and `statusLine` (next row). `--settings` values override user settings for this session, lists merge, and "Hook entries merge across settings levels rather than replacing each other", so the owner's own hooks keep running. In an interactive session Claude Code "holds back hooks from every settings file, including your own `~/.claude/settings.json`, until you accept the workspace trust dialog". ADE does not accept it for the owner; until then the role shows `hooks_pending`. | cc-cli `--settings`; cc-settings "Lists merge instead of overriding"; cc-hooks "Hook locations", "Workspace trust" |
| Status line | ADE-14's limit readings need the status line payload of a running session (accounts.md 4.1). The settings file sets `statusLine` to `{"type": "command", "command": "<forwarder> --ade-hook claude_statusline"}`. A `statusLine` passed with `--settings` replaces the owner's, since "A key set at a higher level overrides the same key set lower down" and the command line ranks above project and user settings. So the adapter reads, at launch, the `statusLine` the owner would get without ADE (the first found in the worktree's `.claude/settings.local.json`, `.claude/settings.json`, then the home's `settings.json`), copies its `padding` and `refreshInterval`, and passes its `command` to the forwarder as `ADE_CHAIN_STATUSLINE`. The forwarder sends the payload to the core, then runs that command as a shell command line with the same stdin and prints its output, so the owner sees their own status line. Claude Code runs the command at session start, on each new assistant message and on other events, debounced at 300 ms, and "cancels the in-flight script" when a new update comes, so the report goes first. The chain and the payload exist only when the status line runs at all. Claude Code turns it "Off entirely" when managed settings set `disableAllHooks` or the folder is not trusted, and narrows it "to managed settings" under `allowManagedHooksOnly`, `disableAllHooks` outside managed settings, or `--safe-mode`. A managed `statusLine` also outranks the command line. In each case ADE gets no payload, and ADE-14's reading for that session is `unknown`. | cc-statusline "Manually configure a status line", "When the status line updates"; cc-settings "Settings precedence"; cc-settings-reference "Status line and file suggestion gates" |
| Not passed | `--permission-mode` and `--dangerously-skip-permissions`: the role's permission profile is S12's; in S2 the agent CLI starts in the mode its own settings choose, as when the owner types `claude`. `--bare` is not used, because it skips the owner's hooks, skills and CLAUDE.md. | cc-cli |
| Version | The adapter supports Claude Code v2.1.234 and later. The `quota_auto_resume_*` notification types "require Claude Code v2.1.234 or later", and `autoContinueAtUsageLimit` needs the same version. Below the minimum, or with no detected version, the role runs as a plain launch: state `unknown` with `unsupported_version`, no confirmed idle, no Resume and no moves. | cc-hooks `Notification`; cc-settings-reference `autoContinueAtUsageLimit` |

Example (new session, Opus, high effort, prompt): `claude --session-id 3f0e…9a1c --name "Agent" --model opus --effort high --settings ~/.local/state/ade/agents/<terminal>/<n>/claude-settings.json "Read AGENTS.md and fix the failing test"`.

Hooks are switched off for the whole session when the owner's settings carry `"disableAllHooks": true`, or managed settings set `allowManagedHooksOnly` [cc-hooks "Disable or remove hooks", "Hook locations"]. Then the adapter has only the process exit: the role shows `unknown` with `hooks_disabled`, no binding is verified, and Resume, moves and usage are unavailable (5.1, 7). The core logs the reason once per generation.

### 4.2 Codex

| Item | ADE's command line and environment | Source |
| --- | --- | --- |
| Program and folder | The account's `codex` path (ADE-14); PTY working directory = the role's worktree. | ADE-14 |
| Home | By accounts.md 3.2 (ADE-14), variable `CODEX_HOME`; Codex keeps sessions, `config.toml` and `hooks.json` under it. | accounts.md 3.2; cx-hooks "Where Codex looks for hooks"; cx-src rollout path |
| In the tab's process | `--no-daemon` on every launch: "Run the interactive CLI without the shared background server". Without it the turn runs in a shared server outside the tab, so stopping the tab would not stop the agent and ADE could not see its process tree (my inference from the option's description). | cx-cli `--no-daemon` |
| New session id | Codex has no option to choose the id: the global options and `codex resume` list none. A new session stays `pending` in S2 (5.2). | cx-cli option lists |
| Resume | `codex resume <SESSION_ID> [PROMPT]`, with "model and sandbox overrides". | cx-dev-commands "`codex resume`"; `codex resume --help` (codex-cli 0.175.0) |
| Model | `-m, --model <model>`. | cx-cli `--model` |
| Effort | `-c model_reasoning_effort=<level>`: "Reasoning effort advertised by the selected model, such as `low`, `medium`, `high`, `xhigh`, `max`, or `ultra`". No dedicated flag exists. The installed codex-cli 0.175.0 marks `-c` "Deprecated ... Prefer a dedicated flag or set the key in `config.toml`", while today's reference still lists it; risk R3. | cx-config-reference; cx-cli `--config` |
| First prompt | `PROMPT`, the positional argument, for new sessions and for `codex resume`. | cx-cli `PROMPT` |
| Reports | `-c 'notify=["<forwarder>","--ade-hook","codex_notify"]'`: Codex runs it on `agent-turn-complete` with `type`, `thread-id`, `turn-id`, `cwd`, `input-messages`, `last-assistant-message`. In the source it is the "legacy `notify`" path, run after each agent turn with the argv plus the JSON and a captured, filtered environment (section 3). Project config cannot set `notify`, user config can, and `-c` overrides it for this launch. If the account home's `config.toml` already sets `notify`, the adapter appends that program and its arguments to the array. The forwarder starts the owner's program with the original payload before checking the ADE markers. In S2 a report for the live generation feeds only its notification episode (6.3). | cx-config-advanced "Notifications"; cx-config-reference (project-scoped keys); cx-src `hooks/src/legacy_notify.rs` |
| Hooks | Not used in S2. Codex runs a non-managed hook only after the owner trusts its exact definition in `/hooks`, recorded against its hash. ADE does not pass `--dangerously-bypass-hook-trust`, which would also run the repository's untrusted hooks. When S11 projects ADE's hooks into a home ADE manages, the owner trusts them once there. The adapter then gains `SessionStart`, the binding candidate of 5.2, and `PermissionRequest` (6.3). | cx-hooks "Review and trust hooks", "Common input fields" |

### 4.3 Model and effort are passed through

ADE does not keep its own list of models or effort levels per agent CLI. The launch passes the owner's choice as written; an agent CLI that refuses it prints its own error in the tab, and the role shows `ended` with that screen. The model picker in the UI offers the values the account record (ADE-14) reads from the agent CLI where one is documented (for example `agy models`, `codex` model catalog) and free text otherwise. Event this avoids: ADE's list going stale on the day a vendor ships a model, which happens every few weeks.

### 4.4 Qwen Code

Task ADE-84 (S2-9), 2026-12-11. Read at Qwen Code v0.29.9 (tag `v0.29.9`, installed `qwen` 0.29.9) and recorded from that program against a loopback mock of an OpenAI-compatible API, with a throwaway `QWEN_HOME` (fixtures: `crates/ade-core/tests/fixtures/qwen/README.md`). Section 12 lists the sources by short name. The first column of the table is what ADE does; "recorded" marks what the installed program was seen to do.

| Item | ADE's command line and environment | Source |
| --- | --- | --- |
| Program and folder | The account's `qwen` path (ADE-14); the PTY's working directory is the role's worktree. | ADE-14; core-ipc 4.5.3 |
| Home | By accounts.md 3.2 (ADE-14), variable `QWEN_HOME`: "Customizes the global configuration directory (default: `~/.qwen`)". Session files live under the runtime directory, which the CLI takes in this order: `QWEN_RUNTIME_DIR`, else `advanced.runtimeOutputDir` of the merged settings (system, workspace, user, then system defaults; first one set wins), else the home [qw-src `storage.ts` `getRuntimeBaseDir`, `config.ts` `setRuntimeBaseDir`]. A leading `~` is the user's home directory, a relative path is taken from the role's working directory, `..` and `.` are folded, and in a setting `$NAME`, `${NAME}` and `${NAME:-default}` are expanded from the launch environment [qw-src `storage.ts` `resolvePath`, `envVarResolver.ts`]. The adapter resolves it the same way at the launch and again for the Resume preflight (the generation keeps the result as its home for the session lookups). ADE does not read the account home's own dotenv file for `QWEN_RUNTIME_DIR` (the CLI does, before it loads the settings [qw-src `environment.ts`]); ADE-created Qwen homes all get one `QWEN_RUNTIME_DIR` in the launch environment (accounts.md 5.5), so a variable only in that file is an owner's own setup. A session the CLI keeps under such a root is still read for usage through the path it reports, but it is not marked `resumable`: the mark and the Resume preflight use the same root, the one resolved above, so Resume is refused with `not_resumable` (`details.reason` `missing`) and no session is shown as resumable and then found missing. ADE never sets or removes `QWEN_RUNTIME_DIR` (accounts.md 3.2 and S10-j own it). Recorded: with only `QWEN_HOME` set, a session wrote `<QWEN_HOME>/projects/<project>/chats/<session-id>.jsonl`. | accounts.md 3.2; qw-settings "Environment variables"; qw-src `storage.ts` `chats` |
| New session id | ADE chooses a random UUID and passes `--session-id <uuid>`: "Specify a session ID for this run". The CLI refuses a value that is not a UUID, refuses it together with `--continue` or `--resume`, and refuses an id that already has a session, active or archived: "Error: Session Id <id> already exists (active or archived). Delete or unarchive it first." Recorded: the first `SessionStart` of a `--session-id` launch carried that id with `source: "startup"`; a second launch with the same id printed the error above and ran no hook. The binding is `verified` by that `SessionStart` (5.2). | qw-cli `session-id`; qw-src `parse-arguments.ts` (validation), `config.ts` (occupancy check) |
| Resume | `--resume <session id>`: "Resume a specific session by its ID". ADE never passes `--continue` ("most recent session for the current project"), `--fork-session` or `--resume` without an id (a picker). Recorded: the `SessionStart` of a resume carried the same id with `source: "resume"`, and the new records were appended to the same file. An unknown id printed "No saved session found with ID <id>. Run `qwen --resume` without an ID to choose from existing sessions." and ran no hook, which is the failed resume of 5.1. Resume needs chat recording: with `--chat-recording false` or `general.chatRecording` off "--continue/--resume will not work". ADE does not pass the flag; with recording off the session file is absent, so `resumable` stays false. | qw-cli `resume`, `continue`, `fork-session`, `chat-recording` |
| Model | `--model <id>` (alias `-m`), passed as written (4.3). | qw-cli `model` |
| Effort | No launch flag. The setting `model.reasoningEffort` is "Default thinking effort for models without a saved effort", values `low`, `medium`, `high`, `xhigh`, `max`. ADE writes the requested level there, in the per-launch settings file of the Reports row. Recorded: with `model.reasoningEffort: "high"` in a settings file the request body carried `reasoning: {effort: "high"}`; without it no reasoning field was sent. A model's saved effort (the owner's `/effort`) wins over this default, so the role shows the effort as requested, never as applied, and no report carries the applied level. | qw-settings `model.reasoningEffort`; qw-src `settingsSchema.ts` `reasoningEffort` |
| First prompt | `--prompt-interactive "<prompt>"` (alias `-i`): "Execute the provided prompt and continue in interactive mode". Recorded together with `--session-id` and `--model`: the prompt ran as the first turn, the session stayed interactive, and `UserPromptSubmit` carried the prompt. | qw-cli `prompt-interactive` |
| Display name | None. Qwen titles a session from its first prompt (`<session-id>.title.json`, recorded). | recorded |
| Reports | The settings scope "system defaults", which a variable points at a per-launch file: `QWEN_CODE_SYSTEM_DEFAULTS_PATH=<generation_dir>/qwen-defaults.json`. It holds `hooks` for `SessionStart`, `UserPromptSubmit`, `PermissionRequest`, `PostToolUse`, `PostToolUseFailure`, `Stop`, `StopFailure`, `Notification` and `SessionEnd`, each one command hook in exec form: `{"type": "command", "command": "<forwarder>", "args": ["--ade-hook", "qwen_hook", "<event>"]}`, no matcher. Exec form starts the program with `args` as its argument list and "No shell is involved", so no quoting of the forwarder path is needed. The `hooks` of every scope are concatenated (`mergeStrategy: CONCAT`), and ADE's file is the lowest-priority scope, so the owner's user, project and system hooks keep running and their own `model.reasoningEffort` outranks ADE's. Recorded: with an owner's user hook, an owner's system hook and ADE's defaults hook all three ran for one session, and the system-scope hooks ran with no approval dialog (the approval dialog is for project hooks only [qw-hooks "Approving project hooks"]). The variable is set only on the launched process, so a `qwen -p` that the agent runs from its shell inherits it and its reports are refused by the generation check of section 3; that is the same provenance as `--settings` for Claude Code. If the owner has a system defaults file (`system-defaults.json` next to the system settings file, or the path already in `QWEN_CODE_SYSTEM_DEFAULTS_PATH`), ADE copies its content into its file first and appends its own hooks after the owner's, so the variable does not hide it. The file is read as the CLI reads a settings file: a leading byte order mark and `//` and `/* */` comments are accepted [qw-src `settings.ts` `loadAndMigrate`: `JSON.parse(stripJsonComments(stripUtf8Bom(content)))`], a file that is absent is no defaults, and one that exists and does not read as a JSON object is not replaced: the launch goes on with no ADE hooks, the variable stays as the owner set it, and the role has the note `hooks_disabled` (below). ADE sets the variable only when it writes the file; with an unsupported version or with hooks off a custom path stays exactly as the owner set it. A relative `QWEN_CODE_SYSTEM_DEFAULTS_PATH` or `QWEN_CODE_SYSTEM_SETTINGS_PATH` is opened as given, so it means the role's working directory, as it does for the CLI [qw-src `storage-paths-lite.ts`, `settings.ts`]; ADE reads it from there, and its own replacement is an absolute path in the generation's directory. | qw-hooks "Command Hooks", "Exec form", "Hook Events"; qw-src `settingsSchema.ts` `hooks`, `storage-paths-lite.ts` `getSystemDefaultsPath` |
| Hooks off | Hooks do not run when `disableAllHooks` is `true` in a settings file, or with `--safe-mode` or `--bare` ("When hooks are turned off by `disableAllHooks`, `--safe-mode` or `--bare`, none load"). ADE never passes the two flags. The adapter reads `disableAllHooks` from `<home>/settings.json`, the worktree's `.qwen/settings.json` and the system settings file, and the owner's system defaults file, and when any says `true` the role has the note `hooks_disabled` and only the process exit (as 4.1 for Claude Code). The same note covers an owner's defaults file that exists and cannot be read (the row above). A Resume needs the hooks, so it is refused with `unsupported` in both cases. | qw-hooks "Overview"; qw-cli `bare`, `safe-mode` |
| Not passed | `--approval-mode`, `--yolo`: the role's permission profile is S12's; in S2 the agent CLI starts in the mode its own settings choose. Recorded: a fresh home started in `permission_mode: "auto"`, and a shell command that writes a file raised a permission dialog only with `--approval-mode default`, so the tests start the mock in `default`. | qw-cli `approval-mode`; recorded |
| Version | The adapter supports Qwen Code 0.29.9 and later, the version the recordings come from. Below it, or with no detected version, the role runs as a plain launch: state `unknown` with `unsupported_version`, no Resume. The version comes from `qwen --version`, which prints the bare number. | recorded |

Example (new session, model, effort, prompt): `QWEN_HOME=<home> QWEN_CODE_SYSTEM_DEFAULTS_PATH=<generation_dir>/qwen-defaults.json qwen --session-id 3f0e…9a1c --model qwen3-coder-plus --prompt-interactive "Read AGENTS.md and fix the failing test"`.

Credential variables (for accounts.md 1.7). No environment variable outranks a Qwen subscription sign-in: for the auth types `qwen-oauth` and `qwen-subscription` the variable mapping lists no API key, base URL or model variable, and the sign-in comes from the home's `oauth_creds.json` and `settings.json` [qw-src `models/constants.ts` `AUTH_ENV_MAPPINGS`]. ADE therefore removes nothing from the child's environment on a `subscription` account, and adds no Qwen name to the refused account variables of accounts.md 3.2. The names the owner's own API-key setup uses are `OPENAI_API_KEY`, `OPENAI_BASE_URL`, `ANTHROPIC_API_KEY`, `ANTHROPIC_BASE_URL`, `GEMINI_API_KEY`, `GOOGLE_API_KEY` and each `envKey` a `modelProviders` entry names; on an `api_key` or `prepaid` account ADE leaves the environment as it is (accounts.md 1.7). The ADE launch never sets `--auth-type`. The claim holds for a selected auth type. With none selected, the CLI infers one from the environment (`QWEN_OAUTH`, and the API-key variables of a provider) [qw-src `modelConfigUtils.ts`, `config.ts` auth selection], and the presence of `oauth_creds.json` alone does not say which route it took; ADE has not checked such a mismatch on an account, so a `subscription` account whose owner also exports an API key in the shell is the owner's to keep consistent.

### 4.5 Antigravity CLI (row to fill in S2-8)

| Item | What the sources say today | Source |
| --- | --- | --- |
| Home | Settings in `~/.gemini/antigravity-cli/settings.json`; global hooks in `~/.gemini/config/hooks.json`. Antigravity has no home variable (accounts.md 3.2, ADE-14). | ag-cli-using; ag-hooks; accounts.md 3.2 |
| New session id | No option to choose it. The id arrives as `conversationId` in the `SessionStart` hook. | ag-hooks "Common input fields" |
| Resume | `agy -r <id>` or `agy --conversation <id>` with a full id or unique prefix; `agy -c` continues the most recent one for the workspace. | ag-cli-conversations |
| Model, effort | `--model`; `--effort none\|low\|medium\|high\|xhigh\|max`. | `agy --help` (agy 1.5.27); no web page found today |
| First prompt | `--prompt-interactive`, `-i`: "Run an initial prompt interactively and continue the session". | `agy --help` (agy 1.5.27) |
| Reports | Hooks `SessionStart`, `PreInvocation`, `PostInvocation`, `Stop`, tool hooks; loaded from the workspace's `.agents/hooks.json`, the global `~/.gemini/config/hooks.json` or a plugin; "Hooks in `~/.gemini/antigravity-cli/settings.json` aren’t loaded", so `--settings` cannot carry them (my inference). S2-8 chooses between a plugin and S11's projection. | ag-hooks |
| Usage | The status line command gets `context_window` token counts and a `quota` map; `agy usage` "Show account quota usage". | ag-cli-statusline; `agy --help` |

## 5. Vendor session: assignment, binding, resume

### 5.1 Rules

- A launch is `new` or `resume`. `new` asks for a new vendor session. `resume` continues the role's current binding and nothing else (I5).
- The role keeps `session` (`AdapterSession`): the id, the client it belongs to, `bound_by` (`launch` or `transition`), `verification` and `resumable`. It also keeps a history of earlier ids with their client, newest first, at most 20, for display.
- `verification` comes from the current generation's evidence. At each spawn with an expected id it is `pending`; the generation's `Confirmation` (5.3) makes it `verified` or `unverified`. A verified transition of 5.2 keeps it `verified`; any other in-generation change makes it `unverified`. A generation that ends before its first `SessionStart` (`Confirmation::Ended`) leaves it as it was before the spawn when no input reached the tab, and makes it `unverified` when input did, since the session may have changed without a report. A launch without an expected id (Codex new sessions) stays `pending`. Only a `verified` binding can be resumed or moved. An `unverified` binding stays so until a launch with `session: "new"` replaces it; the tab shows the note `session_unverified`.
- `resumable` is true when the binding is `verified`, the session file exists and the lease is free or owned by the role's current generation (I4, which checks again at the spawn). The adapter finds the file by id, never by a computed path:
  - Claude Code: `<home>/projects/*/<session-id>.jsonl`. The `<project>` folder is derived from the working directory by default, but `CLAUDE_CODE_PROJECT_DIR_NAME` can name it, and resume by id searches other projects too [cc-sessions "Where transcripts are stored", "Name the project directory yourself", "Resume by session ID or name"].
  - Qwen Code: `<runtime>/projects/*/chats/<session-id>.jsonl`, where `<runtime>` is the runtime directory of 4.4 (environment, settings, then the home). The path in the `SessionStart` report counts too: when it has the layout `<dir>/projects/<project>/chats/<session-id>.jsonl` with the verified id, that `<dir>` is the runtime directory for the transcript, whatever the settings the core could read said; a path with another layout is refused. The `<project>` folder is derived from the working directory; the adapter matches by the id, never by the folder name. The SessionStart report's `transcript_path` is the file as the CLI computed it and is kept as evidence (5.3). `<session-id>.runtime.json` beside it holds the CLI's `pid`, `proc_start` and `started_at` while it runs [recorded]; ADE does not use it, since the process tree is its own evidence of exit (I4).
  - Codex: the rollout under `<CODEX_HOME>/sessions/` whose `session_meta` id is the thread id. The file name can carry a different rollout id (`rollout_id_override`), and a stored rollout can be compressed until Codex materializes it again for append [cx-src `recorder.rs` `precompute_new_rollout_path`, `open_log_file`]. ADE reads only a plain `.jsonl`. A compressed file counts as present for Resume and as unreadable for usage until Codex rewrites it.
- A failed resume is a resume generation that ends before its first `SessionStart` with no input in the tab (`Confirmation::Ended`, `input_seen: false`). The role's binding stays as it was, the tab is `exited` and keeps its last screen, where the agent CLI's own message stays readable, and it gets the note `resume_failed`. The UI offers "Resume" again and "New session". ADE does not retry by itself. Events this handles: the vendor's retention deleted the session file (Claude Code: `cleanupPeriodDays`, 30 days by default [cc-sessions]); Claude Code refuses to open a session that still runs in its background (5.3).

### 5.2 Binding and in-generation transitions per agent CLI

A binding comes only from an identifier tied to this launch: one ADE chose and passed on the command line, or one reported by a process that loaded ADE's per-launch configuration. A file scan never binds; it only locates the file of an id already bound.

| Agent CLI | Binding | Verified transitions inside a generation | Everything else |
| --- | --- | --- | --- |
| Claude Code | ADE passes `--session-id <uuid>` (new) or `--resume <id>` (resume). The binding is `verified` when the generation's first `SessionStart` report carries that id: `source: "startup"` for new, `"resume"` for resume. Until then it is `pending`, and reports count for display only (section 3). | `/clear` only: a `SessionEnd` with `reason: "clear"` and the verified id, then a `SessionStart` with `source: "clear"` and a new id [cc-hooks `SessionEnd` reasons, `SessionStart` sources]. The role rebinds by `transition` and moves the old id to the history. `SessionStart` with `source: "compact"` and the same id is no transition. | In-session `/resume` (`SessionEnd` `resume`, then `SessionStart` `resume` with another id), which can also attach this terminal to a running background session [cc-sessions "Resume a running background session"]; `/branch`, `--fork-session` and other `fork` starts, and moving the conversation to the background [cc-hooks `SessionStart` `fork`]; any report with another id. Each makes the binding `unverified`. |
| Codex | Resume: `codex resume <id>` for a `verified` binding. New session: `pending` until a launch-correlated identifier exists, which S2 does not have (below). | None in S2. | `/new` and `/resume` inside the CLI [cx-dev-commands slash commands] switch threads. Once a binding exists (S2-5), a `SessionStart` hook report with another id makes it `unverified`. |
| Qwen Code | ADE passes `--session-id <uuid>` (new) or `--resume <id>` (resume). The binding is `verified` when the generation's first `SessionStart` report carries that id: `source: "startup"` for new, `"resume"` for resume (both recorded). Until then it is `pending`, and reports count for display only (section 3). | `/clear` only: a `SessionEnd` with `reason: "clear"` and the verified id, then a `SessionStart` with `source: "clear"` and a new id (recorded: 30 ms apart, the new id a random UUID). The role rebinds by `transition` and moves the old id to the history. `SessionStart` with `source: "compact"` and the same id is no transition [qw-hooks `SessionStart` sources]. | In-session `/resume` and any other `SessionStart` with another id or source, and any report with another id after the first `SessionStart`. Each makes the binding `unverified`. A `SessionEnd` with another `reason` (`prompt_input_exit`, `logout`, `other`) with the verified id changes nothing: it is the end of the generation. |
| Antigravity | S2-8: bind only from the `SessionStart` hook's `conversationId` reported by the launched process. | S2-8 | `unverified` |

Why Codex new sessions stay `pending` in S2:

- Codex has no option to choose the id (the global options and `codex resume` list none [cx-cli]).
- A rollout scan cannot tell this tab's thread from an ordinary `codex` the owner starts in the same worktree and home. Both write `source: "cli"` and the same `cwd`, and Codex creates the file only at its first persist [cx-src `recorder.rs` `RolloutRecorder::new`].
- `notify` carries the `thread-id` of whichever thread finished a turn. Each thread binds its own hook runtime [cx-src `hooks/src/registry.rs` `Hooks::new`], so the first `thread-id` need not be the tab's.

The candidate S2-5 evaluates is Codex's own `SessionStart` hook. It runs in the launched process, and for subagents it reports the root id: "Subagent hooks use the parent session id" [cx-hooks "Common input fields"]. It needs the owner's one-time trust of a hook that S11 projects (4.2), since ADE passes no `--dangerously-bypass-hook-trust`. Until then a Codex role starts new sessions only: no Resume, no move, no usage, and state from the process exit alone (6.3). S2-5's fixtures cover an ordinary `codex` started beside the tab in the same worktree and home, and two simultaneous candidate rollouts.

### 5.3 Confirmed idle, orderly exit and identity check (used by ADE-14's moves)

ADE-14 moves a session to another account by ending the agent and resuming the same vendor session under the other account's home (accounts.md 5.4). The first S10 moves are Claude Code only, by hand, from a session idle at the limit prompt (accounts.md 5.2). They need four things from the adapter; each is unavailable when the adapter cannot verify it. Before the stop ADE checks confirmed idle at the limit prompt, a verified binding and a lease owned by the current generation. After the stop and before the target's spawn it checks that the lease is free. After the spawn the identity check decides.

- Confirmed idle at the limit prompt. The session is `at_limit` and has confirmed idle (6.1). Claude Code does not send `idle_prompt` "while it waits for a claude.ai usage limit to reset" [cc-hooks `Notification`]. So a confirmation proves that no wait was running when it fired, whether automatic or chosen from the options menu, and activity clears it (6.1). The docs do not say whether `idle_prompt` comes at the limit prompt at all: in the options menu, after `Esc`, or after `quota_auto_resume_disabled`. S2-2 records it on the owner's machine. If it does not come, moves stay unavailable in the first cards. `quota_auto_resume_stale` is not idle: Claude Code "waits for you to press `Enter` instead of continuing", so a continuation is pending.
- A verified binding (5.1, 5.2) and the two lease checks of I4: owned by the role's current generation at admission, free at the target's spawn. ADE-14's `stopping` step ends the source generation with 4.5.10's survivor evidence. A stop that leaves survivors `possible` keeps the lease, so the target's spawn would be refused, and so would the rollback's. I propose that S10-g treat such a stop as accounts.md 5.4 treats a stop that timed out: `failed`, nothing started, the tab `exited` with the old binding. ADE-14's text does not say this yet.
- Orderly exit. After confirmed idle, the core runs the close procedure of core-ipc 4.5.9 steps 1-3: hangup, the grace, then the kill of what is left. ADE types no exit keys. Claude Code exits on `Ctrl+D` twice only when the prompt is empty, and "When the prompt has text, `Ctrl+D` deletes the character after the cursor instead" [cc-interactive keyboard shortcuts]. Codex closes on `Ctrl+C` or `/exit` [cx-dev-commands], and either would meet whatever the owner has typed into the composer (my inference). That the session file holds the whole finished turn at that moment is my inference; S2-2 checks it with a fixture that resumes after a hangup and compares the record count.
- Identity check. The target generation's `Confirmation` (section 2) decides:
  - `Confirmed` with a `transcript_path`: the core hands the evidence (generation, source, session id, `transcript_path`) to ADE-14's `verifying` step, which compares the path and the carried prefix (accounts.md 5.4). `transcript_path` is a common hook input field, "Path to conversation JSON" [cc-hooks "Common input fields"]. `--resume` reuses the id unless `--fork-session` is passed ("When resuming, create a new session ID instead of reusing the original" [cc-cli]), and ADE never passes it.
  - `Mismatch`, `Confirmed` without a `transcript_path`, or `Ended`: `verifying` fails and ADE-14's rollback runs (accounts.md 5.4 `rolling_back`).
  - No result within `move_confirm_ms` (config, default 120,000): the same failure; the core first ends the target generation, as `rolling_back` does. The bound exists because hooks wait for the workspace trust dialog (4.1), which ADE never accepts for the owner. Outside a move nothing waits for the result: an ordinary interactive launch may stay `pending` with the note `hooks_pending` for as long as the owner leaves it.

  ADE cannot resume a session that still runs in Claude Code's background. Claude Code "doesn't open the session when the command line has" flags "that configure the session, such as `--permission-mode`, `--model`, or `--settings`", and then "Claude Code sends nothing and exits with status 1" [cc-sessions "Resume a running background session"]. ADE always passes `--settings` (4.1), so such a launch ends as `Ended` with no input: a failed resume (5.1), or a failed move that rolls back. Claude Code's message in the tab names the `claude attach <id>` command. Before v2.1.285 Claude Code refused this resume as well [cc-sessions].

## 6. State

### 6.1 Display state and confirmed idle

The state is for display. Operations that must not interrupt work use confirmed idle, which is stricter.

| State | Meaning | Shown as |
| --- | --- | --- |
| `starting` | Spawned; no report or record yet. | spinner |
| `running` | A turn is in progress. | "working" |
| `waiting_input` | The last turn's end was reported. It does not prove idle: another `Stop` hook can continue the turn. | "waiting for you" |
| `waiting_approval` | The agent CLI asks the owner to approve a tool call or answer a form. | "needs approval", listed in «Ждёт вас» |
| `at_limit` | A limit stopped the turn. `limit` carries its kind and, when known, the reset time; the account record's limit reading (ADE-14) supplies the reset time when the agent CLI's report has none. | "limit, resets at …", listed in «Ждёт вас» |
| `ended` | The process exited. The tab is `exited` or `lost` (I3). | "stopped" |
| `unknown` | The adapter has no trusted source for the current state: hooks off or not yet trusted, an unverified binding, an unsupported version, or a Codex session without a binding. | "state unknown" |

Confirmed idle (`AdapterBinding.idle_confirmed_at`). For Claude Code it is set by an `idle_prompt` notification from the live generation. Claude Code sends it when "Claude finished responding about 60 seconds ago and you haven't typed since", only when no background agent runs, and never while a limit wait runs [cc-hooks `Notification`]. Activity clears it:

- any input bytes written to the tab, including focus or mouse reports the emulator writes. Every keystroke from the window and the phone goes through the terminal's writer (core-ipc 5.4), so ADE sees all input; this errs toward "not idle";
- any hook report from the generation other than `idle_prompt`;
- a status line report whose `prompt_id` or `cost.total_api_duration_ms` differs from the generation's previous status line report, which means a new prompt or a new API response.

A status line report with both fields unchanged is not activity. Claude Code reruns the status line on a `refreshInterval` timer ("The minimum is `1`"), when a rate-limit window reaches its `resets_at` and when a warm prompt cache expires, and those runs happen while the session is idle [cc-statusline "When the status line updates", "Manually configure a status line"]. Status line reports never set confirmed idle. That every turn sends a hook report or changes one of the two fields is my inference; S2-2's fixture keeps a session idle with `refreshInterval: 1` and checks that the confirmation stays, then sends a prompt and checks that it clears. Section 3 adds the ordering rule for a late `idle_prompt`. Operations that need confirmed idle are:

- the stop of an ADE-14 move;
- `agent.relaunch` with `wait_ms` above 0 (section 8);
- S12's idle-gated input.

These operations are unavailable while confirmed idle is missing. `Stop`, `SessionStart` with `source: "compact"` and `StopFailure` change only the displayed state. Another `Stop` hook may continue the turn: "Prevents Claude from stopping, continues the conversation" [cc-hooks "Exit code 2 behavior per event", "Stop decision control"]. Compaction may run inside a turn ("Auto or manual compaction" [cc-hooks `SessionStart`]). Codex, Qwen Code and Antigravity have no confirmed idle in S2.

`notes` (`AdapterNote`) says why a tab shows less than usual:

- `hooks_disabled` and `hooks_pending`, `unsupported_version` (4.1);
- `session_pending` and `session_unverified` (5.1, 5.2);
- `resume_unconfirmed` (5.3), `resume_failed` (5.1), `lease_held` (I4);
- `usage_unreadable` (7).

A state is never guessed from screen text. Event this avoids: parsing localized or redesigned terminal text, which changes with every agent CLI release.

### 6.2 Claude Code: from hooks

The settings file of 4.1 registers `SessionStart`, `UserPromptSubmit`, `PermissionRequest`, `PostToolUse`, `Stop`, `StopFailure`, `Notification` and `SessionEnd`, each with the forwarder command, its event name as the argument, and no matcher. Reports count only under the rules of section 3 and 5.2.

| Report [cc-hooks] | Effect |
| --- | --- |
| the generation's first `SessionStart`, with the expected id and the launch's source (`startup` for new, `resume` for resume) | binding `verified` (`Confirmation::Confirmed`, 5.3); `waiting_input`, or `running` when a prompt was passed on the command line ("Claude Code sends your prompt once the synchronous SessionStart hooks finish") |
| the generation's first `SessionStart` with another id or another source | binding `unverified` (`Confirmation::Mismatch`); `unknown`; after a resume, the note `resume_unconfirmed` |
| `SessionEnd` `clear` with the verified id, then `SessionStart` `clear` | rebinding by `transition` (5.2); `waiting_input` |
| `SessionStart` `compact` with the verified id | no change |
| after the first `SessionStart`, any report with another id, outside the `clear` pair | binding `unverified` (5.2); `unknown` |
| `UserPromptSubmit` | `running`; clears confirmed idle |
| `PermissionRequest` | `waiting_approval` at once; the `Notification` type `permission_prompt` comes only after about six seconds |
| `PostToolUse` while `waiting_approval` | `running` |
| `Notification` `elicitation_dialog`, `elicitation_url_dialog` | `waiting_approval` |
| `Stop` | `waiting_input` (display only) |
| `StopFailure` with `error: "rate_limit"` | `at_limit`, `limit.kind: rate_limit` |
| `claude_statusline` report with a `rate_limits` window at 100% whose `resets_at` is in the future, while `at_limit` | `limit.kind: usage_limit`, `resets_at` from that window; the payload also goes to ADE-14's limit readings (accounts.md 4.1, 5.2) |
| `StopFailure`, any other `error` | `waiting_input`, with the error kept on the role (`last_error`) |
| `Notification` `idle_prompt` | confirmed idle (6.1); the display state stays |
| `Notification` `quota_auto_resume_fired` | `running`; the limit is cleared (Claude Code continued the task) |
| `Notification` `quota_auto_resume_stale`, `quota_auto_resume_disabled` | stays `at_limit` (display) |
| `claude_statusline` report, any other payload | ADE-14's limit readings and the reported `effort.level` (4.1); clears confirmed idle only when `prompt_id` or `cost.total_api_duration_ms` changed (6.1) |
| any other hook report | clears confirmed idle |
| Process exit | `ended` |

That a claude.ai usage limit ends the turn as `StopFailure` with `rate_limit` is my inference from the `error` list and the `quota_auto_resume_*` types [cc-hooks `StopFailure`, `Notification`; cc-interactive "Wait for a usage limit to reset"]. The same error also covers a short API rate limit (the hook's own example carries `"error_details": "429 Too Many Requests"`), so the kind becomes `usage_limit` only with the status line evidence, as ADE-14 5.2 requires for a move. While Claude Code waits for a reset by itself it continues on its own, and "the wait doesn't restart when you resume the session" [cc-interactive]; ADE presses nothing during that wait. `autoContinueAtUsageLimit` is read only "from user settings, `--settings`, and managed settings" [cc-settings-reference `autoContinueAtUsageLimit`]. ADE treats it as the owner's preference and never as evidence of an idle session. S2-2 checks these rows with recorded reports from a real limit on the owner's machine.

Another channel exists and is not used in S2: Claude Code reports working, waiting and done through the OSC 7501 Program Status Protocol to a terminal that implements it [cc-terminal "See session status in your terminal"]. Its specification was not found today; O-3 in section 10.

### 6.3 Codex: from the rollout file of a bound session

A Codex role has no binding in S2 (5.2), so its state is `starting`, then `unknown`, then `ended` at the process exit. A `notify` report for its live generation feeds only the ADE-44 notification episode. It leaves the state, session binding, Resume eligibility and usage unchanged. The rules below apply when ADE can bind Codex sessions. The adapter tails the bound rollout from the boundary of section 7. Records are matched by their serialized `type`. `EventMsg` is serialized with `tag = "type"` in snake case; `TurnStarted` serializes as `task_started` and `TurnComplete` as `task_complete`, and `turn_started` and `turn_complete` are only accepted aliases [cx-src `protocol.rs` `EventMsg`; `policy.rs` `persisted_event_msg`]. S2-5 pins these spellings in a fixture recorded from a real codex-cli rollout.

| Record | Effect |
| --- | --- |
| `task_started` | `running`; clears a Codex `at_limit` |
| `task_complete` | `waiting_input` (display only); keeps `at_limit` if a `token_count` earlier in the same turn set it |
| `turn_aborted` | `waiting_input` (display only) |
| `token_count` whose `rate_limits.rate_limit_reached_type` is not null | `at_limit` (display only). `limit.kind` is `rate_limit` for `rate_limit_reached`, `usage_limit` for `workspace_owner_usage_limit_reached` and `workspace_member_usage_limit_reached`, and `credits_depleted` for the two `*_credits_depleted` values. `resets_at` comes from the `primary` or `secondary` window whose `used_percent` is 100 or more [cx-src `RateLimitSnapshot`, `RateLimitWindow`, `RateLimitReachedType`] |
| Process exit | `ended` |

The limit evidence is conditional:

- Codex's usage-limit `Error` is one of the policy's "Transient, non-durable events" and never reaches the file [cx-src `policy.rs`].
- The turn publishes rate limits from a usage-limit error only when the error carries a snapshot (`if let Some(rate_limits)` [cx-src `core/src/session/turn.rs`]).
- The snapshot's classification is optional.

A Codex turn can therefore stop at a limit with nothing in the file that says so. Codex limit-dependent actions (moves, decisions based on its limit) stay unavailable in S2, and ADE does not read the TUI's usage-limit line that accounts.md 5.2 names from the screen. Codex does not persist approval requests in the rollout, so without trusted hooks a Codex role cannot show `waiting_approval`. The Codex docs warn that "the transcript format isn't a stable interface for hooks and may change over time" [cx-hooks "Common input fields"]; risk R1.

### 6.4 Qwen Code

Qwen Code reports through hooks (4.4) and the session file. Reports count only under the rules of sections 3 and 5.2. The adapter registers nine events; the row names are the hook's `hook_event_name` [qw-hooks "Hook Events"]. "Recorded" marks a payload captured from the installed program (fixtures README).

| Report | Effect |
| --- | --- |
| the generation's first `SessionStart`, with the expected id and the launch's source (`startup` for new, `resume` for resume) | binding `verified` (`Confirmation::Confirmed`, 5.3); `waiting_input`, or `running` when a prompt was passed on the command line |
| the first `SessionStart` with another id or another source | binding `unverified` (`Confirmation::Mismatch`); `unknown`; after a resume, the note `resume_unconfirmed` |
| `SessionEnd` `clear` with the verified id, then `SessionStart` `clear` | rebinding by `transition` (5.2); `waiting_input`; the limit and the last error are cleared |
| `SessionStart` `compact` with the verified id | no change |
| after the first `SessionStart`, any report with another id, outside the `clear` pair | binding `unverified` (5.2); `unknown` |
| `UserPromptSubmit` | `running`; clears the last error |
| `PermissionRequest` | `waiting_approval` at once (recorded: the `Notification` `permission_prompt` follows 8 ms later, so ADE does not wait for it) |
| `PostToolUse`, `PostToolUseFailure` while `waiting_approval` | `running` (recorded for `PostToolUse` after the owner approved) |
| `Stop` | `waiting_input` (display only; the docs let a `Stop` hook continue the turn [qw-hooks `Stop`]); a `Stop` whose prompt has a `qwen-code.api_response` of status 200 in the session file and no later error is a successful turn (below) |
| `StopFailure` with `error: "billing_error"` and an `api_error` record of status 402 for the prompt (below) | `at_limit`, `limit.source: session_file`, no `resets_at`. `limit.kind` is `usage_limit` for the subscription's quota error and `credits_depleted` for any other 402; ADE-14's reading `qwen_quota_error` is written for the subscription's only (below) |
| `StopFailure` with `error_details` equal to the vendor's sign-in message (below) | `waiting_input`; ADE-14's sign-in `expired` with source `session` |
| `StopFailure`, any other `error` (`rate_limit`, `authentication_failed`, `server_error`, `invalid_request`, `max_output_tokens`, `loop_detected`, `unknown`, and `billing_error` without a 402 record) | `waiting_input`, with the error kept on the role (`last_error`) |
| `Notification` `idle_prompt` | no change (below) |
| `Notification` `auth_success` | no change to the state; the owner signed in again in the running session, reported to the account (below) |
| `Notification` `permission_prompt`, any other | no change |
| any other hook report | no change |
| Process exit | `ended`; `SessionEnd` with `reason: "prompt_input_exit"` came on `SIGHUP` as well, also while a permission dialog was open (recorded) |

What the recordings changed from the docs:

- `idle_prompt` is not idle. It fires 35 to 70 ms after `Stop` ("Qwen Code is waiting for your input"), and also once between `PreToolUse` and `PermissionRequest` while a tool call was starting (recorded, both). It is never confirmed idle: Qwen Code has no confirmed idle in S2 (6.1), so moves, `agent.relaunch` with `wait_ms` and the gate stops of accounts.md 4.4 stay unavailable for it, and the gates treat its turn as running.
- A rate limit is not a stop. On HTTP 429 the CLI retried for the whole 25 s window (16 requests) and sent no `StopFailure` and no `Stop` [recorded]; its UI shows "Retrying in Ns… (attempt a/max)" [qw-src `use-llm-stream.ts` `startRetryCountdown`]. The role stays `running` until the retries end. The `StopFailure` with `rate_limit` after the retries are exhausted is from the docs and the classifier [qw-hooks `StopFailure`; qw-src `classify-api-error.ts`], not recorded.
- HTTP 402 arrives as `StopFailure` with `error: "billing_error"`, and so does 403, "billing" and "quota" in a message (the classifier's order is 429, 401, 402/403/billing/quota, 400, 5xx). The hook cannot tell a 402 from a 403, so the adapter reads the structured record of the same prompt in the session file: a `system` record with subtype `ui_telemetry` whose `systemPayload.uiEvent` has `event.name: "qwen-code.api_error"`, the hook's `prompt_id` and a numeric `status_code` (recorded: `402`, with `error_message: "402 quota exhausted"`). Only status 402 makes `at_limit`. The record also has `auth_type` (`qwen-subscription` for a subscription) and `error_message`. The adapter reads the last 64 KiB of the verified session file when the `StopFailure` arrives and once more at the next report of the generation if the record was not there yet (the hook's timestamp was 4 ms after the record's event time in the recording, which is not an ordering guarantee).
- `StopFailure.error_details` is the error's message. For a Qwen subscription the CLI replaces the message with the gateway's formatted text, "You've used up your weekly credits." or "You've used up your credits." plus " Your credits are expected to reset in {time}." [qw-src `subscription-quota.ts` `formatSubscriptionQuotaDisplay`, `errorHandler.ts`]. The vendor's handler makes that error only for the `qwen-subscription` auth type, status 402 and `code: "insufficient_quota"` in the body, and then puts the credits text in the error's message [qw-src `errorHandler.ts`, `subscription-quota.ts` `subscriptionQuotaDisplay`]. The `code` itself is not kept in the hook or in the `api_error` event, so the evidence of the subscription's quota error is the pair the event does keep: `auth_type: "qwen-subscription"`, status 402 and an `error_message` that starts with "You've used up your" (both texts of `formatSubscriptionQuotaDisplay` do; the handler calls it with its English default). Any other 402, a provider's own billing error or a subscription 402 with another code and its own message, sets the role's state (`at_limit`, `credits_depleted`, `last_error` `billing_error`) and writes no account reading. This is read from the source: the subscription flow was not recorded, and a test fixture of that event is made from the recorded one with the two fields changed (`fixtures/qwen/README.md`). The `quota.reset_at` of the 402 body is not recorded anywhere: not in the hook, not in the session file (the recorded 402 body carried one; a search of the files found it nowhere). The limit therefore has no `resets_at`, and ADE-14's reading says "full until a later session succeeds on it" (accounts.md 4.1). The subscription path itself (OAuth credentials, the gateway) was not recorded: the 402 above came from the OpenAI-compatible provider, which is the same classifier and the same record; the subscription text is from the source.
- The sign-in message is `SUBSCRIPTION_SIGN_IN_REQUIRED_MESSAGE`, "Your login credentials are no longer valid. Run /auth to sign in again." [qw-src `subscription-errors.ts`], a plain constant that `subscriptionErrorMessage` returns without `t()`. `classifyApiError` maps it to `unknown` (no status, and "no longer valid" contains neither "unauthorized" nor "invalid"), so the adapter matches the exact string in `error_details` and no other. That match is my inference from the source; it was not recorded, because the subscription flow was not run. A 401 from an API-key provider is `authentication_failed` (recorded: "401 Incorrect API key provided") and changes no sign-in state: such an account is `api_key` or `prepaid` and the owner manages its key (accounts.md 1.7).
- `PermissionRequest` fires only when a dialog opens. In the recorded `auto` mode and in `default` mode for a read-only command (`echo`) the tool ran with no dialog and no `PermissionRequest`.

The core applies the account effects after it has stored the adapter state, through the same path as `record_claude_limits`, only for a `verified` binding and the generation's own account binding: the subscription's quota error writes the limit reading `LimitSource::QwenQuotaError` with one window named `quota` and `reached: true`; the sign-in message writes `expired` with `SignInSource::Session`. They are lifted by what the session shows later, so a role that has run out or signed out does not lock the account for good:

- A successful turn on the subscription (`Stop` for a prompt whose last request has a `qwen-code.api_response` of status 200 and `auth_type: "qwen-subscription"` in the session file; a turn of an API-key provider chosen with `/auth` in the same session records its own auth type and changes neither the reading nor the mark; the adapter looks again at the next report of the generation if the record was not there yet) clears a `qwen_quota_error` reading, as accounts.md 4.1 says ("until a later session succeeds on it"), and any `expired` mark that has `source: session`. A reading of another source and an `expired` from a vendor check are left alone.
- `Notification` `auth_success` (qw-src `config.ts` `refreshAuth` fires it on a successful sign-in, `/auth` included) lifts an `expired` mark with `source: session`. The account goes back to what its home says (accounts.md 1.5): `configured` with `credential_present` when `<home>/oauth_creds.json` exists, else `unknown`.
- `account.check_sign_in` is not available for Qwen Code (accounts.md 1.5, no status command), so it is no recovery path; these two events are.

Antigravity (`agy`) follows 6.2's pattern and is written in S2-8; until then its roles show `unknown` between the spawn and the exit.

## 7. Token usage

Each adapter records usage from the vendor's own per-response records, each record once, summed into hourly buckets per generation, vendor session and model, for S4's «Расход» page and the usage ledger.

| Field | Meaning |
| --- | --- |
| `input_tokens` | input not read from or written to the prompt cache |
| `cache_read_tokens`, `cache_write_tokens` | prompt cache reads and writes |
| `output_tokens` | output, reasoning included |
| `reasoning_tokens` | reasoning output where the agent CLI reports it separately, else null |
| `cost_usd_estimate` | the agent CLI's own estimate where it gives one, else null; never computed by ADE |
| `source` | `transcript` (Claude Code), `session_file` (Codex), `statusline` or `hook` (later adapters) |

Rules for all adapters:

1. Only a `verified` binding's session file is read (5.1). Codex has none in S2, so it records no usage until S2-5.
2. Record identity. Every usage record has a vendor id. Claude Code: the assistant entry's `message.id`; one response is written as several lines that repeat the same usage (key names and repetition read on a local transcript of Claude Code 2.1.340). Codex: the `response_id` of a `TokenUsageRecord` rollout item. Codex persists one per completed response, with `thread_id`, `model` and the response's `usage` [cx-src `protocol.rs` `TokenUsageRecord`; `policy.rs` `persisted_rollout_item`]. Codex `token_count` totals are not usage: `TokenUsageInfo::fill_to_context_window` can set the total with zero component counts [cx-src `protocol.rs`].
3. Pre-spawn boundary and final drain. A generation reads its session file from its cursor start; a new session starts at 0. Before the spawn of a generation on a bound session (a resume or a move), the core first drains the previous generation's reader of that file. The drain reads from that reader's `read_bytes` to the length the generation last observed or the next generation's start on the same file, whichever comes first. It commits the drained records under the previous generation's attribution (rule 6), by rules 4 and 5. Only then does it record the file's length as the new generation's cursor start. The same drain also runs when a generation ends (stop or exit) and, for `lost` generations, at start-up after a crash (section 10). If the drain cannot finish because a record does not parse (rule 7), the spawn still proceeds, the old cursor keeps its position, the core retries the remaining range at each start-up, and the role shows `usage_unreadable` meanwhile. A file the session continues in another home (ADE-14's carry) gets its own start, its length before the spawn; the source file is drained when the source generation stops.
4. Durable deduplication. `usage_records (client, session_id, record_id)` (core-ipc 13.4) holds every record counted. A record already there is skipped, whatever generation, file or home it is read from. This covers a resume that rereads, a carried copy, and a replay after a crash.
5. One transaction. The record ids, the bucket additions and the cursor advance commit together. A crash before the commit replays the same records at the drain of rule 3, and rule 4 drops those already counted. A batch that counts no record moves the cursor in memory only. The cursor is stored in the transaction of the next save of the observed length, by itself on the first tick where the file did not grow, with the next batch that counts a record, at a drain of rule 3, or at the latest 30 s after it moved. It therefore waits about one tick. A crash before that rereads bytes that held no record, and rule 4 drops any record already counted. A write that would store what the database already holds is skipped: an identical adapter state, a role row whose columns are unchanged, a cursor row that exists, a process tree equal to the recorded one.
6. Attribution. A record counts under its own model (Claude `message.model`, Codex `TokenUsageRecord.model`, else the generation's launch model), in the UTC hour of its timestamp (else of reading), for the generation's account binding.
7. A record the adapter cannot parse yields `Unreadable`. A Claude `SessionStart` that points outside the selected home's `projects` folder also yields `Unreadable`. For a lost generation, any bytes beyond its last observed length have uncertain attribution and are left uncounted. Its `usage_unreadable` note stays on that generation. Later generations report their own usage and notes.

Claude Code fields: `message.usage` with `input_tokens`, `cache_creation_input_tokens`, `cache_read_input_tokens`, `output_tokens`. The vendor says the entry format "is internal to Claude Code and changes between versions" [cc-sessions "Where transcripts are stored"]; risk R1. The documented alternative is the OpenTelemetry event `claude_code.api_request` with `input_tokens`, `output_tokens`, `cache_read_tokens`, `cache_creation_tokens`, `cost_usd` and `session.id` [cc-monitoring "API request event"]. It needs an OTLP receiver in the core and the `OTEL_*` variables in the child, and it would redirect telemetry the owner may have configured. O-1 compares the two after S2-2.

Qwen Code fields. A `type: "assistant"` record of the session file has `uuid`, `model`, `timestamp` and `usageMetadata` with `promptTokenCount`, `candidatesTokenCount`, `thoughtsTokenCount`, `totalTokenCount` and `cachedContentTokenCount` (recorded: one record per model response, a tool-call response and the final answer each have their own `uuid`, and a resume appended to the same file). The record id is the `uuid`. The adapter stores `input_tokens` as `promptTokenCount - cachedContentTokenCount` (an OpenAI-compatible `prompt_tokens` includes the cached part [qw-src `converter.ts` `usageMetadata`]), `cache_read_tokens` as `cachedContentTokenCount`, `cache_write_tokens` as 0 (the file does not carry it), `reasoning_tokens` as `thoughtsTokenCount`, and `output_tokens` as the CLI's own rule gives it [qw-src `gen-ai-usage.ts` `outputTokenCount`]: `totalTokenCount - promptTokenCount` when that lies between `candidatesTokenCount` and `candidatesTokenCount + thoughtsTokenCount` (both conventions allow it, so the total decides), otherwise `candidatesTokenCount`, which is what every auth type but Gemini, Vertex and Anthropic counts (`outputIncludesThoughts`); the record does not name the auth type, so the other convention cannot be applied. A record that has neither `promptTokenCount` nor `candidatesTokenCount` (or has them null) is a provider's total with no split: the converter leaves the two out then [qw-src `converter.ts`]. The ledger has no field for a total alone, and a total is not output, so such a record is not counted: it is read past, no cursor stalls on it, and its tokens are missing from the ledger. This is a known gap of the provider's data, listed in the ADE-84 report. `cost_usd_estimate` is null and the source is `session_file`. Subagent turns are in the same file (not recorded in S2-9: the adapter reads only `assistant` records of the one file). The format is the CLI's own and unstable, as for the others: risk R1.

Claude Code also counts `<home>/projects/<project>/<session-id>/subagents/*.jsonl` under the same session, with one cursor and boundary per file.

Codex fields: `TokenUsage` has `input_tokens`, `cached_input_tokens`, `cache_write_input_tokens`, `output_tokens`, `reasoning_output_tokens` and `total_tokens` [cx-src `TokenUsage`]. Codex's `input_tokens` includes cached input; that is my inference from `cached_input_tokens` being a separate field of the same response usage. The adapter therefore stores `input_tokens - cached_input_tokens` as `input_tokens`. S2-5 checks this against `/status`.

Fixtures (S2-2, S2-5, S2-6) cover:

- one role through new, resume, replace and resume;
- a stop, and separately a crash, after a complete record is written and before its batch commits, followed by a resume before the old reader processed it; the record counts once, under the old generation's account;
- a transcript carried into another home.

The buckets must equal a hand count of the distinct records.

## 8. Operations: start, resume, restart, replace, stop, remove

The wire names below are enabled by the feature `agents` (core-ipc 2.7, 13.1). Arguments and results are the `adapter_*` definitions; every operation that changes a role runs in the role's serial order and, for its spawn, by core-ipc 4.5.3.

| Operation | Args / result | What it does |
| --- | --- | --- |
| `agent.start` (`op_id`) | `adapter_start_args` / `adapter_start_result` | Creates the role if `role.key` is new in the project, creates its tab (generation 1) and launches a new vendor session. If the role exists and its tab is `exited` or `lost`, it launches a new session in that tab instead (generation n+1). Refused while the role's generation runs (`role_running`) and, in single-agent mode, for a second role key (`single_agent_project`). |
| `agent.relaunch` (`op_id`) | `adapter_relaunch_args` / `adapter_relaunch_result` | Restart, resume of the current binding and replace, in one operation. If the current generation runs: with `wait_ms` above 0 the core waits up to `wait_ms` for confirmed idle (6.1) and fails with `not_idle` if it does not come, leaving the generation running; with `wait_ms` 0 (the default) it stops at once, because the owner asked for it. The stop is the close procedure of core-ipc 4.5.9 steps 1-3, without closing the tab. Then it starts generation n+1 in the same tab. `session: "resume"` continues the current binding. Its checks run before the stop: the binding is `verified` and its file exists (else `not_resumable` with `details.reason` `pending`, `unverified` or `missing`), and the lease is free or owned by the generation being stopped (I4). After the stop the spawn needs the lease free. When the stop leaves survivors `possible`, the operation fails with `not_resumable` (`lease_held`), and the tab stays `exited`. `session: "new"` starts a new one. `client`, `model`, `effort` given here replace the role's preferences, and `account_id` replaces the role's saved account for that client (`role_accounts`, accounts.md 3.4). A different `client` with `session: "resume"` is refused (`invalid_argument`), since a session belongs to its agent CLI. |
| `agent.stop` (`op_id`) | `adapter_stop_args` / `adapter_stop_result` | Ends the running generation by the close procedure of core-ipc 4.5.9 steps 1-3. The tab stays `exited` (I3). |
| `role.list` | `adapter_role_list_args` / `adapter_role_list_result` | The project's roles with their tab ids. |
| `role.remove` (`op_id`) | `adapter_role_remove_args` / `adapter_role_remove_result` | Stops the generation if it runs, closes the tab, as `terminal.close` does, and marks the role removed. The vendor sessions stay in the agent CLI's home. |
| `adapter.report` (`ntf`) | `adapter_report_args` | The forwarder's report (section 3). Never answered. |
| `agent.usage` | `adapter_usage_args` / `adapter_usage_result` | Usage buckets in `[from, to)` (section 7). Each given project or role id filters the result. Omit `to` for an open end. Buckets are ordered by `AdapterUsageKey` (hour, terminal, generation, session, model), up to 10,000 per answer within the frame limit. `next` is the last returned key to pass as exclusive `after`, or null at the end. Several buckets may share one hour. |

`terminal.close` on a role tab is refused with `role_tab` (use `role.remove`), and `terminal.respawn` on a role tab is refused the same way (use `agent.relaunch`). Event this stops: closing the role's tab from the tab strip and leaving a role without a tab, which I3 forbids. Plain shell tabs keep every S1 operation.

Project removal (`project.remove`, core-ipc 4.3) is already refused while any terminal of the project is `starting` or `running` (`project_has_live_terminals`), which covers a running role. When it proceeds, it marks the project's roles removed in the same transaction that closes their tabs (core-ipc 13.6). Event this stops: the owner stops the agent, removes the project and adds it again, and the role would otherwise survive with a closed tab and no way to start it. Adding the project again starts with no role.

Errors added (`AdapterErrorCode`, core-ipc 13.3): `role_running`, `single_agent_project`, `not_resumable`, `session_busy`, `role_tab`, `not_idle`. A launch whose agent CLI is not installed gets ADE-14's `client_not_installed`; one without a usable account gets ADE-14's `no_account` or `account_unusable`.

ADE-14's move of a session to another account (`account.move`, accounts.md 5.4) uses the confirmed idle, orderly exit and identity check of 5.3, and starts the resumed generation in the same tab with the target account, as `agent.relaunch` with `session: "resume"` does. A moved session therefore stays in its tab (I2).

Events: the topic `roles` (`AdapterTopic`) with `role.added`, `role.updated` (`adapter_role_data`), `role.removed` (`adapter_role_removed_data`). Every state, session or usage-total change publishes `terminal.updated` for the tab (its `agent` field) and `role.updated`. `role.usage` and `terminal.agent.usage` sum the current generation's recorded buckets. State and usage updates are coalesced to at most four per second per role, as titles are (core-ipc 7.1).

## 9. Single-agent mode

- A project has `agent_mode`: `single` or `team`. A project registered before S3 is `single`, and in S2 every project is.
- In `single` mode the project has at most one role, key `agent`. `agent.start` for another key is refused (`single_agent_project`).
- The project page shows that role's tab in the place where team mode shows the team: the agent's terminal with its header (agent CLI, account, model, effort, state, limit, usage today) and the actions Start, Resume, New session, Restart with another model or account, Replace with another agent CLI, Stop. No team blocks, no task board and no roster are shown (`docs/product.md`: in single-agent mode the window shows nothing team-specific). Plain shell tabs stay available beside it.
- The first start asks for the agent CLI, then the account and model, each defaulting by the launch order of the account record (ADE-14), so with one account the owner presses one button.
- A plain agent tab started before S2 (ADE-18: `terminal.create` with `claude` or `codex`) is not a role. S2-10 adopts it explicitly (section 11).
- Switching to `team` (S3) keeps the single role and its tab as they are: no restart, no new tab. S3 decides which team seat that role takes. Switching back to `single` is allowed only when one role is left.

## 10. Recovery, open choices and risks

Recovery. After a core crash or a reboot every role tab is `lost` (core-ipc 1.6) with its binding intact. At start-up the core drains the session-file readers of `lost` generations (section 7 rule 3). The core does not resume agents by itself in S2: the owner presses Resume, which is `agent.relaunch` with `session: "resume"`, available under 5.1 and I4. A `lost` generation whose survivors are `possible` keeps the session lease until core-ipc 4.5.10 clears the flag. Automatic resume after a crash or a limit, compaction and the duty runner are S12's; they use the same operation and the same rules.

| # | Open choice | Recommendation |
| --- | --- | --- |
| O-1 | Claude Code usage from the transcript (internal format, no setup) or from OpenTelemetry (documented, needs an OTLP receiver and environment variables that may override the owner's telemetry). | Transcript in S2-2; revisit if a Claude Code release breaks it twice. |
| O-2 | Codex binding, approval state and turn evidence without hooks. | S2-5 with S11's projected, trusted `SessionStart` and `PermissionRequest` hooks; do not parse the screen. |
| O-3 | OSC 7501 Program Status Protocol from Claude Code as a second state source. | Find its specification; adopt it if it is published and stable, since it needs no hooks. |
| O-4 | Resume after a crash without the owner pressing Resume. | S12 (recovery card), with the owner's consent per project. |

| # | Risk | What happens and what ADE does |
| --- | --- | --- |
| R1 | Claude Code's transcript and Codex's rollout formats are internal and may change [cc-sessions; cx-hooks]. | Usage becomes `unknown` and state falls back to `unknown`; nothing wrong is shown. Each adapter card keeps a recorded sample per supported version as a test fixture. |
| R2 | The owner turns hooks off (`disableAllHooks`, managed `allowManagedHooksOnly`) or has not trusted the folder yet. | Claude roles show `unknown` with `hooks_disabled` or `hooks_pending`; no binding is verified, so Resume and moves are unavailable; usage needs a verified binding too. |
| R3 | Codex removes `-c` (deprecated in codex-cli 0.175.0's help). | Effort and `notify` then need a profile file in a home ADE manages (S11) or a dedicated flag if Codex adds one; S2-5 watches the changelog. |
| R4 | `--no-daemon` disappears or changes meaning. | Stopping a Codex tab may no longer stop the turn; S2-5 has a fixture that stops a tab mid-turn and checks that no Codex process of that generation remains. |
| R5 | ADE-14's account record changes after this contract. | This contract uses `AccountClient`, `AccountBinding`, `AccountKind`, `role_accounts` and an account id as `docs/contracts/accounts.md` defines them; S2-1 rechecks them against main when it starts. |
| R6 | Claude Code sends no `idle_prompt` at the limit prompt, or sends it in a case where a wait still runs. | The first: moves stay unavailable in the first S10 cards. The second would contradict the documented "doesn't send `idle_prompt` while it waits"; S2-2's recordings check both before moves are enabled. |

## 11. S2 task list after this contract

Sizes: each implementation card is one written spec whose change runs between a few hundred and about 1,500 lines; the line counts are my estimate. Order: Claude Code first, so that with ADE-14's first S10 cards the owner can see their accounts and start Claude in their project. Rule for every card (lead): when ADE cannot verify something, the dependent action is unavailable instead of guessed.

| # | Card | Kind, size | Needs | Acceptance in short |
| --- | --- | --- | --- | --- |
| S2-1 | Core: feature `agents`. `agents.schema.json` with the request, response and notification wrappers around the `adapter_*` definitions, events `role.*` in `events.schema.json`, the `roles` topic, conformance examples for each, Rust types, feature-gated dispatch (with the feature absent, `agent.start` stays `unknown_op`, so `decision_nine_dispatch` keeps passing), store migration (core-ipc 13.4) with its `role_accounts` check, `adapter.report` intake with the live-generation rule of section 3, the project-removal refusal of section 8. Names `crates/ade-core/tests/conformance.rs` (file and example counts) and `crates/ade-core/src/wire/requests.rs` as files it changes. | implementation, 1,200-1,500 | this contract; ADE-14 merged | schemas and examples validate; typed round trip; migration from a populated version 3 store, and a failing migration when `role_accounts` has rows; a report after the generation's end is dropped |
| S2-2 | Claude Code adapter: launch plan (4.1) with the minimum version, settings file with hooks and the chained status line, `ade-core --ade-hook` with the bounded fallback, the two-phase report admission (3), binding and the `/clear` transition (5.2), the state table and confirmed idle with its clearing rules (6.1, 6.2), the `Confirmation` and `move_confirm_ms` (5.3), transcript usage with the final drain, boundary and dedup (7). CI runs a fake `claude` script that sends recorded hook payloads through the real forwarder. Recordings from the owner's machine: a real limit, and whether `idle_prompt` comes at the limit prompt (5.3). | implementation, 1,000-1,300 | S2-1; ADE-14 account record and detection | every row of 6.2 from a recorded payload; a first `SessionStart` with the expected id verifies the binding, and one with another id or source does not; in-session `/resume` and `/branch` end `unverified`; a resume of a session running in Claude Code's background ends as a failed resume; a `Stop` followed by a continuing turn never confirms idle; idle with `refreshInterval: 1` keeps the confirmation and a new prompt clears it; usage equals a hand count over new, resume, replace, resume |
| S2-3 | Role tab identity: `agent.start`, `agent.relaunch` (restart, resume of the current binding, replace), `agent.stop`, `role.remove`, refusals on `terminal.close` and `terminal.respawn`, `not_idle` and `not_resumable`, recovery as `lost` with the lease of I4; tab header and actions in the UI, each unavailable action shown with its reason. | implementation, 900-1,200 | S2-1, S2-2 | I1-I5 as tests: restart, resume, replace, crash and reboot each keep one tab with the same id and position; Resume after a clean stop works; a relaunch whose stop leaves survivors `possible` ends `not_resumable` (`lease_held`) with the tab `exited`; on session containment the UI says why Resume is unavailable |
| S2-4 | Single-agent mode (section 9): `agent_mode`, the project page with the agent's tab, the start dialog, the refusal of a second role. Screens designed in code; shots at 390 and 1440 px. | implementation, 600-900 | S2-3; ADE-14 default account | the owner can start Claude Code in a project from the project page with one button and see its state; first thing to show on the stand |
| S2-5 | Codex adapter: `--no-daemon`, the launch-correlated binding of 5.2 through a trusted `SessionStart` hook (with S11's projection) or another identifier the card finds, the serialized record spellings of 6.3 pinned in a real rollout fixture, `TokenUsageRecord` usage with boundary and dedup (7), the `notify` environment check (3), R3 and R4 fixtures, Codex's credential variables for accounts.md 1.7. Without an identifier, the card ships new sessions only, with no Resume, move or usage. | implementation, 900-1,200 | S2-1, S2-3; S11 projection for the hook | an ordinary `codex` started beside the tab in the same worktree and home is never bound; two simultaneous candidate rollouts bind nothing without the identifier; every row of 6.3 from the real fixture |
| S2-6 | Usage intake for S4: hourly buckets, `usage_records`, the one-transaction update, the final drain at a generation's end, before a resume and at start-up, `agent.usage` paging by key, `role.updated` totals, the 400-day retention of core-ipc 13.4. | implementation, 400-700 | S2-2 | buckets equal the distinct records of the fixtures of section 7, including a stop and a crash before commit followed by a resume |
| S2-7 | Dialogue view: the role's conversation rendered next to its terminal from the agent CLI's own records, read-only, for verified bindings. | implementation, 900-1,300 | S2-2, S2-5 | a recorded transcript and a recorded rollout render turns, tool calls and errors |
| S2-8 | Antigravity adapter: fill 4.5 and 6.4 from the vendor's docs and source, binding from a launch-correlated `conversationId`, hooks through a plugin or S11's projection, usage from the status line or hooks, its credential variables for accounts.md 1.7. | implementation, 700-1,000 | S2-3; S11 projection if chosen | as S2-2 for its rows |
| S2-9 | Qwen Code adapter: fill 4.4 and 6.4, confirm the session-id flag as its launch-correlated identifier, report the 402 quota and sign-in errors ADE-14 reads (accounts.md 1.5, 4.1), its credential variables for accounts.md 1.7. | implementation, 700-1,000 | S2-3 | as S2-2 for its rows |
| S2-10 | Adopt a plain agent tab into a role (ADE-18's tabs started with `terminal.create` and `claude` or `codex`). An explicit operation with a checked terminal id and generation, project and worktree validation, and the one-role rule of section 9. It adopts a stopped plain tab, or first verifies that the old process has ended (`survivors: none`), then starts generation n+1 as a role generation with a new vendor session. The plain launch has no captured vendor session id, so history resume is offered only for a verified or owner-selected session, and only where exit evidence frees the lease (I4); the shell program name, tab title and cwd never establish it. | implementation, 400-700 | S2-3; ADE-18 | the tab keeps its id, position and earlier generations; a running plain tab is refused until its process ends |
| S2-11 | Return to an earlier session of the role's history (I5): select a history entry under its recorded client and account, in the same role tab, with the lease, identity check and boundary rules of this contract. Deferred from this contract by the lead. | implementation, 500-800 | S2-3, S2-5 for Codex entries | after a replace, the earlier Claude session resumes in the same tab with its own client and account |
| dropped | Sandboxed launcher for every role | none | decision 45 | not built |

Count: this contract plus eleven implementation cards. Every card is reviewed on its own before it merges.

## 12. Sources read on 2026-12-09

All read on 2026-12-09. Claude Code pages were fetched as Markdown from `https://code.claude.com/docs/en/<page>.md`; Codex pages from `https://learn.chatgpt.com/docs/<page>.md`; Antigravity pages from `https://antigravity.google/docs/<page>.md`; source files through the GitHub API at the commits named.

- cc-cli: [CLI reference](https://code.claude.com/docs/en/cli-reference) (`--session-id`, `--resume`, `--continue`, `--fork-session`, `--model`, `--effort`, `--settings`, `--name`, commands table).
- cc-sessions: [Manage sessions](https://code.claude.com/docs/en/sessions) ("Resume by session ID or name", "Resume a running background session", "Where transcripts are stored", "Name the project directory yourself", "Access conversations from scripts"), including in "Resume a running background session" the refusal with configuring flags and the v2.1.285 note.
- cc-hooks: [Hooks reference](https://code.claude.com/docs/en/hooks) ("Hook locations", "Common input fields", "Exit code 0", "Exit code 2 behavior per event", "Stop decision control", `SessionStart` sources, `SessionEnd` reasons, `Notification` types and timing, `StopFailure`, "Disable or remove hooks", "Workspace trust"), and `transcript_path` in "Common input fields".
- cc-settings: [Settings](https://code.claude.com/docs/en/settings) ("Settings precedence", "Lists merge instead of overriding").
- cc-env-vars: [Environment variables](https://code.claude.com/docs/en/env-vars) (`CLAUDE_CONFIG_DIR`, `CLAUDE_CODE_EFFORT_LEVEL`, `CLAUDE_CODE_SESSION_ID`, `ANTHROPIC_MODEL`).
- cc-env-vars, "Precedence": settings `env` entries replace inherited values; `CLAUDE_CODE_EFFORT_LEVEL` overrides `--effort`.
- cc-settings-reference: [Settings reference](https://code.claude.com/docs/en/settings-reference): `autoContinueAtUsageLimit` scope, "Status line and file suggestion gates".
- cc-interactive: [Interactive mode](https://code.claude.com/docs/en/interactive-mode) (keyboard shortcuts, `Ctrl+D`; "Wait for a usage limit to reset").
- cc-statusline: [Status line](https://code.claude.com/docs/en/statusline) ("Manually configure a status line", "When the status line updates", "Available data", `rate_limits`), including `refreshInterval` in "Manually configure a status line" and, in "Available data", `prompt_id`, `cost.total_api_duration_ms` and `effort.level`.
- cc-monitoring: [Monitoring usage](https://code.claude.com/docs/en/monitoring-usage) ("API request event", `OTEL_METRICS_INCLUDE_SESSION_ID`).
- cc-terminal: [Terminal configuration](https://code.claude.com/docs/en/terminal-config) ("See session status in your terminal").
- cx-cli: [Codex command line options](https://learn.chatgpt.com/docs/cli/reference) (global options, `--no-daemon`, `--config`, `PROMPT`, resume options).
- cx-dev-commands: [Developer commands](https://learn.chatgpt.com/docs/developer-commands) (`codex resume`, `/daemon`, `/exit`, `Ctrl+C`, slash commands `/new` and `/resume`).
- cx-hooks: [Hooks](https://learn.chatgpt.com/docs/hooks) ("Where Codex looks for hooks", "Review and trust hooks", "Common input fields").
- cx-config-advanced: [Advanced configuration](https://learn.chatgpt.com/docs/config-file/config-advanced) ("Notifications", project config limits, "History persistence").
- cx-config-reference: [Configuration reference](https://learn.chatgpt.com/docs/config-file/config-reference) (`model_reasoning_effort`, `notify`, `tui.notifications`).
- cx-src: openai/codex at [`9eeec3b`](https://github.com/openai/codex/tree/9eeec3ba020abf53d4b0192ad689ed9c917eb6f8) (committed 2026-12-09 04:37 UTC): `codex-rs/rollout/src/lib.rs` (`SESSIONS_SUBDIR`), `codex-rs/rollout/src/recorder.rs` (`precompute_new_rollout_path`, `RolloutLineRef`, `RolloutRecorder::new`, `open_rollout_for_append`, `open_log_file`), `codex-rs/rollout/src/rollout_file_name.rs`, `codex-rs/rollout/src/policy.rs` (`persisted_event_msg`, `persisted_rollout_item`), `codex-rs/protocol/src/protocol.rs` (`EventMsg`, `TokenUsage`, `TokenUsageInfo`, `TokenCountEvent`, `RateLimitSnapshot`, `RateLimitWindow`, `RateLimitReachedType`, `SessionMeta`, `SessionSource`, `ErrorEvent`, `CodexErrorInfo`, `TokenUsageRecord`, `TokenUsageInfo::fill_to_context_window`); `codex-rs/hooks/src/registry.rs` (`Hooks::new`, `command_from_argv`), `codex-rs/hooks/src/legacy_notify.rs`, `codex-rs/core/src/session/turn.rs` (the `UsageLimitReached` branch).
- qw-settings, qw-hooks: QwenLM/qwen-code at [`2efb2f5`](https://github.com/QwenLM/qwen-code/tree/2efb2f552764cd15376d946c63d8a2d55c7ef124) (2026-12-09 05:04 UTC): `docs/users/configuration/settings.md`, `docs/users/features/hooks.md`; qw-src: `packages/cli/src/config/config.ts` (`CliArgs`).
- Qwen Code at tag [`v0.29.9`](https://github.com/QwenLM/qwen-code/tree/v0.29.9) (tagged 2026-12-10 17:42 UTC), read by ADE-84 on 2026-12-11; this replaces the commit above for every Qwen row. qw-cli: `packages/cli/src/config/top-level-options.ts` (`session-id`, `resume`, `continue`, `fork-session`, `prompt-interactive`, `model`, `approval-mode`, `bare`, `safe-mode`, `chat-recording`) and `parse-arguments.ts` (the checks on `--session-id`). qw-hooks: `docs/users/features/hooks.md` ("Overview", "Command Hooks", "Exec form", "Hook Events", "Hook Input Structure", `SessionStart`, `SessionEnd`, `Stop`, `StopFailure`, `Notification`, `PermissionRequest`, "Approving project hooks"). qw-settings: `docs/users/configuration/settings.md` ("Environment variables": `QWEN_HOME`, `QWEN_RUNTIME_DIR`; `model.reasoningEffort`). qw-src: `packages/cli/src/config/config.ts` (the session id occupancy check), `config/settingsSchema.ts` (`hooks` with `CONCAT`, `reasoningEffort`), `config/storage-paths-lite.ts` (`getSystemSettingsPath`, `getSystemDefaultsPath`), `utils/classify-api-error.ts`, `ui/hooks/use-llm-stream.ts` (`fireStopFailureEvent`, `startRetryCountdown`), `packages/core/src/config/storage.ts` (`chats`, `runtime.json`), `core/src/qwen/subscription-errors.ts` (`SUBSCRIPTION_SIGN_IN_REQUIRED_MESSAGE`), `core/src/utils/subscription-quota.ts`, `core/src/core/openaiContentGenerator/errorHandler.ts`, `core/src/core/openaiContentGenerator/converter.ts` (`usageMetadata`), `core/src/telemetry/gen-ai-usage.ts` (`outputIncludesThoughts`), `core/src/models/constants.ts` (`AUTH_ENV_MAPPINGS`).
- Qwen Code recordings by ADE-84 on 2026-12-11, qwen 0.29.9, throwaway `QWEN_HOME`, an OpenAI-compatible loopback mock, `QWEN_CODE_SYSTEM_DEFAULTS_PATH` and `QWEN_CODE_SYSTEM_SETTINGS_PATH` files holding the hooks: the hook payloads, the session file and `runtime.json` of a plain turn, a tool turn with a permission dialog, a 402, a 401, a 429, a resume, an unknown resume id, a duplicate `--session-id`, `/clear`, `SIGHUP`, and the effort setting (fixtures README).
- ag-cli-conversations: [Managing conversations](https://antigravity.google/docs/cli/conversations); ag-cli-using: [CLI settings and tips](https://antigravity.google/docs/cli/using); ag-hooks: [Hooks](https://antigravity.google/docs/hooks); ag-cli-statusline: [Status line customization](https://antigravity.google/docs/cli/statusline).
- Installed programs, as cross-checks only: Claude Code 2.1.340, codex-cli 0.175.0 (`codex --help`, `codex resume --help`), qwen 0.29.7 (for 4.4's first draft) and 0.29.9, agy 1.5.27 (`agy --help`). Key names of one local Claude Code transcript and one local Codex rollout were read with `jq` (keys only, no content).
