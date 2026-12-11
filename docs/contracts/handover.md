# ADE handover: replace a running agent with another client, model, account or session, with its context (S3 contract)

Task ADE-107, 2026-12-11, stage S3. Docs only: no product code and no schema change. The cards of section 6 write the schemas, conformance examples and Rust types from section 4, as the S2 core card did for the S2 wrappers (adapters.md 11, S2-1).

Ownership. This document owns the handover: which of the four cases of section 1 a replacement is, the handover pack (section 2), the request for the outgoing agent's own note (2.5), the steps a handover adds to `agent.relaunch` (section 3), the read operation `agent.handover_pack`, and the «Заменить агента» panel. It adds no operation that starts or stops agents: a handover is `agent.relaunch` (adapters.md 8) with one more argument. `docs/contracts/adapters.md` keeps the launch per client, the binding, confirmed idle, the session lease (I4) and the dialogue reader; `docs/contracts/accounts.md` keeps moving a session to another account (5.4), which case B reuses; `docs/contracts/core-ipc.md` keeps the wire, the store and the terminal rules, and its section 16 lists what this contract adds there.

Words. "Outgoing generation" is the running generation n of the role's tab; "incoming generation" is n+1, in the same tab (adapters.md I2). "Pack" is the set of files ADE writes for the incoming agent. "Client" in this document is the agent CLI (adapters.md uses "agent CLI"; its kind is `AccountClient`). "My inference" marks a conclusion the cited source does not state. Every vendor fact carries its source in brackets by the short names of section 8, all read on 2026-12-11.

Rules that bind this contract: protection in proportion to likelihood, so every rule that protects something names the ordinary event it stops ("Event:"); after a replacement the role keeps the same tab and row (adapters.md 1.2); a state is never read from the screen (adapters.md 6.1); ADE makes no model call of its own to summarise anything (2.5 says what the outgoing agent's note costs instead).

## 1. Cases

### 1.1 Four cases, one operation

| Case | What the owner wants | Vendor session | Context travels in | `agent.relaunch` arguments |
| --- | --- | --- | --- | --- |
| A | the same client on another model or effort | the bound session is resumed | the vendor session | `session: "resume"`, `model`, `effort` |
| B | the same client on another account (model and effort may change too) | the bound session is resumed under the other account | the vendor session, through the move steps (1.3) | `session: "resume"`, `account_id` other than the outgoing generation's account |
| C | another client | a new session | the pack (section 2) | `session: "new"`, `client`, `handover` |
| D | the same client in a fresh session ("another worker") | a new session | the pack | `session: "new"`, `handover`, and optionally `model`, `effort`, `account_id` |

- A and B need what Resume needs today: a `verified` binding, its file found, the lease free or owned by the outgoing generation (adapters.md 5.1, I4). When A or B is unavailable for the chosen target, `agent.handover_pack` (4.2) says why, and the panel (section 5) offers D with the same client, model and account instead. Event: a Codex role, whose session is not bound until S2-5 (adapters.md 5.2), or a Claude session whose file the vendor's retention removed.
- `handover` with `session: "resume"` is refused, `invalid_argument` with `details.reason: "handover_with_resume"`: a resumed session already holds its context, and a pack on top would repeat it in the same conversation.
- `handover` together with `prompt` is refused, `invalid_argument` with `details.reason: "prompt_with_handover"`: the incoming agent's first prompt is the pack's (2.2), and the owner's own words go in `handover.owner_note`. Event: two first prompts for one launch, one of them lost.
- `session: "new"` without `handover` stays what it is today, a fresh start with no context («Новый сеанс»).
- A different `client` with `session: "resume"` stays refused (`invalid_argument`, adapters.md 8): no client resumes another client's session (1.4).

### 1.2 Case A: continuing the session on another model, per client

| Client | Can a resumed session run on another model | What ADE does | Source |
| --- | --- | --- | --- |
| Claude Code | Yes. A resumed session "keeps the model it was saved on" except in listed cases, and "To resume on a model you choose, pass `--model`". The adapter already passes `--model` and `--effort` with `--resume` (adapters.md 4.1). Cost: "Each model has its own cache", so after the switch "the next request reads the entire conversation history with no cache hits". Changing only the effort "keeps the cache on Fable 5.1 and later, Opus 5.5, Sonnet 5.5, and Haiku 5.5" with an API key or a Claude subscription. On Pro, Max and Ultra plans a "Resume this conversation?" dialog "can appear when you resume a long conversation after a long break or on a different model". | Case A is available whenever Resume is. The panel names the cost of a model change (5.2). ADE never answers the vendor's dialog; if the owner starts a new conversation there, the generation's first `SessionStart` carries another id and the binding becomes `unverified` with `resume_unconfirmed` (adapters.md 6.2), as for any mismatched resume. | cc-model-config "Which model a resumed session uses"; cc-prompt-caching "Switching models", "Changing effort level"; cc-sessions "What a resumed session restores", "The "Resume this conversation?" dialog" |
| Codex | Documented: `codex resume` "accepts model and sandbox overrides". | Unavailable until S2-5 binds Codex sessions: refused `not_resumable` (`pending`), and the panel offers D. Card S3-H7 turns it on. | cx-dev-commands "`codex resume`" |
| Qwen Code | Read from the source, not recorded: in `packages/cli/src/config/config.ts`, `loadCliConfig` resolves the model from `--model`, the settings and the environment (`resolveCliGenerationConfig` with `argv.model`) before it loads the resumed session with `sessionService.loadSession`; the resume code read, `packages/cli/src/ui/hooks/useResumeCommand.ts` and `packages/cli/src/ui/opentui/resume-session.ts`, sets no model. So `--resume <id> --model <m>` runs the resumed history on `<m>` (my inference). | Available whenever Resume is. Effort stays as adapters.md 4.4 says: requested, never shown as applied. Card S3-H6 records one resume with another model. | qw-src `config.ts` `loadCliConfig`; qw-src resume files above |
| Antigravity CLI | `--model` is "Select the model for the current CLI session", and `--conversation` is "Resume a previous conversation by ID". The page does not say which model a resumed conversation uses; not recorded. | Available whenever Resume is; ADE passes both flags (adapters.md 4.5 already does). Card S3-H6 records whether the resumed turn runs on the requested model; until then the panel says the change is not confirmed for Antigravity. | ag-cli-reference "Command-line flags" |

### 1.3 Case B: another account of the same client

A resume under another account is the move of accounts.md 5.4, run by `agent.relaunch`. It applies when the request has `session: "resume"` and an `account_id` other than the outgoing generation's account (`Terminal.accounts`), of the same client:

- The relaunch admits an `AccountMove` with the new trigger `relaunch` (accounts.md 5.1, amended) and runs the move's admission (5.3: the target checks in the by-hand order 1, 2, 4, 3, then the gates of 4.4), its refusals (`plain_home`, Codex `client_not_yet`, `move_in_progress`) and its steps `stopping`, `preparing`, `starting`, `verifying`, `done` and `rolling_back` with their failures. The move's `waiting_turn_end` is replaced by the relaunch's own wait: with `wait_ms` above 0 the move starts at confirmed idle or the relaunch fails `not_idle` with nothing changed; with `wait_ms` 0 the owner chose to stop now and there is no wait.
- Evidence. At admission the core reads whether the session is idle at a verified limit prompt (accounts.md 5.2). If it is, the move stores that evidence as a move by hand does and writes the departure at `done`; otherwise `evidence` is null and no departure is written. Event: an owner who moves a session off a full account by this panel instead of the move form must not come straight back to that account before it resets (accounts.md 5.3 check 2).
- `model` and `effort` of the request apply to the target's launch and, at `done`, to the role's preferences.
- Clients: Claude Code carries the transcript (accounts.md 5.5); Qwen Code uses the shared runtime directory; Codex is held as every Codex move is (accounts.md 5.1); Antigravity has one account and no case B.
- The result of the relaunch is the move's: success at `done`; a failure returns the move's error and outcome (`rolled_back` or `old_lost`).

Event: the owner moves a working Claude session to a second subscription before a long task. Without the carry Claude Code does not find the transcript under the other home and the resume fails `missing`; without the verification two copies of one session could diverge (accounts.md 5.4, 5.5). Read in the code on `main`: today's `agent.relaunch` looks for the session file under the target account's home (`check_transcript` in `crates/ade-core/src/pty/lifecycle/roles.rs`), so it refuses this with `not_resumable` (`missing`) for Claude Code, and for Qwen Code's shared runtime directory it resumes without the move's checks. This section replaces both behaviours with the move.

### 1.4 Case C: another client

A session belongs to the client that made it (adapters.md I4). The pages read document no way for one client to resume or import another client's conversation: Claude Code resumes its own sessions by id, name or transcript path [cc-cli `--resume`], Codex its own threads [cx-dev-commands "`codex resume`"], Qwen Code its own sessions [qw-cli `resume`], Antigravity its own conversations [ag-cli-conversations]. So case C always starts a new session and the pack carries the context. The outgoing session stays in its client's home (3.4).

## 2. The handover pack

### 2.1 Parts, sources and limits

The pack is plain Markdown in UTF-8. Limits are in bytes of the written file. A part over its limit is cut at a line end, or at a character boundary when one line is longer, and ends with `[cut by adehq: <n> more bytes]`; its state is then `cut`. A part with nothing in it is `empty`; one that could not be read is `unavailable` with a reason; the main file lists both, so the incoming agent knows what it does not have.

| Part (`kind`) | What it holds | Source, in order of preference | Limit | Scrubbed (2.4) |
| --- | --- | --- | --- | --- |
| `header` | role title, project name, worktree path, from (client, model, effort, account label, session id) and to (client, model, effort, account label), time, handover id | the store | 2 KiB | no |
| `owner_note` | the owner's own words for the incoming agent | `handover.owner_note`, at most 4,000 characters, as typed | 16 KiB | no: the owner wrote it for the agent |
| `role` | the role's standing instructions as ADE keeps them: `key`, `title`, `standing.area` and `standing.reason` (projects.md 9), the project's `agent_mode` | the store | 2 KiB | no |
| `task` | what the role is working on | 1. the role's task in S3's task record, when that card exists (title, id, body); 2. the `task.md` of the role's previous pack, when the outgoing session was started by that handover and the pack is still kept (2.2); 3. the first user message of the outgoing session, read through the dialogue reader with this part's cut, not the view's 8,000 characters, unless that message is the first prompt of an earlier handover (2.2) whose pack is no longer kept; 4. none: the part is `empty` and the main file says to ask the owner | 32 KiB | yes |
| `instructions` | instruction files of the worktree that the outgoing client loaded and the incoming client does not load by itself (2.3); case C only | the worktree | 32 KiB per file, 64 KiB in all | no: they are files of the worktree |
| `worktree` | branch, upstream and ahead/behind, the project's default branch and ahead/behind against it, up to 30 commits ahead of it (`%h %s`, newest first), an operation in progress (merge, rebase, cherry-pick), counts of staged, unstaged and conflicted files, the diff stat against `HEAD` (up to 200 file lines and the summary line), untracked files (up to 200 paths); lists over their bound end with `(and <n> more)` | read-only Git commands by core-ipc 4.4.3, in the role's worktree, after the stop (3.2); they take no repository queue, as `worktree.list` does not (core-ipc 4.4.7) | 16 KiB | no |
| `note` | the outgoing agent's own handover note | 2.5 | 24 KiB | yes |
| `transcript` | the end of the outgoing conversation, only when no note was received | the dialogue reader of the outgoing session (adapters.md 13), 2.6 | 32 KiB | yes |
| `messages` | messages addressed to the role that it has not read | the role mailbox of S12, through a `RoleMessages` source that card supplies: oldest first, up to 20 messages, each cut at 2,000 characters; until it exists `unavailable` (`no_mailbox`) | 16 KiB | yes |
| `sessions` | the outgoing session (client, id, the transcript path the adapter located) and up to four earlier entries of the role's history (client, id), with one sentence: read the outgoing transcript only if the pack lacks something | the role's binding and history (adapters.md 5.1) | 2 KiB | no |

Why these sources. The role's first prompt is not kept by ADE after its first start (projects.md 9, `first_prompt` is cleared; `AdapterPrompt` is "Never stored after the launch"), so the brief comes from the session's own record. Event behind `sessions`: the note is short and the new agent needs one detail from an earlier discussion; it can read the file, which its client may ask the owner to approve, since the file is outside its working directories.

Event behind the Git part holding counts and lists but no diff content: a diff can be megabytes and can carry a changed secret file, and the incoming agent runs `git diff` itself when it needs it.

### 2.2 Files, folder and the first prompt

Files of one pack:

| File | Holds | Limit |
| --- | --- | --- |
| `handover.md` | header, a short "how to use this pack", owner's note, role, `sessions`, the list of the other files in reading order with their sizes, and the parts that are `empty`, `cut` or `unavailable` with reasons | 32 KiB |
| `task.md`, `worktree.md`, `note.md` or `transcript.md`, `messages.md` | the part of that name | as 2.1 |
| `instructions/<path>` | one instruction file, its relative path with `/` written as `__` | as 2.1 |

Every file is at most 32 KiB and the whole pack at most 192 KiB. Every file stays under what one Claude Code `Read` call returns, "at most 25,000 tokens", and under the 256 KB at which it "refuses a whole file" [cc-tools-reference "Large files"]. Event: a pack in one large file that the incoming agent can read only in pages, or not at all.

Folder. `<state>/agents/<terminal id>/handover/<handover id>/`, created with `Paths::ensure_private_dir` (platform.md) before the incoming spawn. It is not inside the generation's own folder, which is deleted when the generation ends (adapters.md 2.2), because the «Что передано» view and the task source 2 of 2.1 read it later. The core keeps the three newest packs of each role and deletes older ones; all of a role's packs go when the role is removed; a pack of a handover that ended `failed` is deleted at once (core-ipc 16.5).

The folder reaches the incoming agent as an added directory, so that reading it needs no approval:

| Client | Launch addition | Source |
| --- | --- | --- |
| Claude Code | `--add-dir <folder>`: "Add additional working directories for Claude to read and edit files"; reading is "No" approval "within the working directory and additional directories". | cc-cli `--add-dir`; cc-permissions "Permission system" |
| Codex | `--add-dir <folder>`: "Grant additional directories write access alongside the main workspace". In the default preset Codex "requires approval to edit outside the workspace", and the presets let it read files; the flag also puts the folder inside the workspace boundary, which covers a configuration that restricts reads (my inference). | cx-cli `--add-dir`; cx-approvals "Common sandbox and approval combinations" |
| Qwen Code | `--include-directories <folder>` (alias `add-dir`): "Additional directories to include in the workspace". Its file read "Returns 'ask' for paths outside the workspace". | qw-cli `include-directories`; qw-src `read-file.ts` `getDefaultPermission` |
| Antigravity CLI | one more `--add-dir <folder>`: "Add a directory to the workspace (repeatable)". The conversation keeps it in its workspace list after the folder is gone, as it keeps `agy-workspace` (adapters.md 4.5). | ag-cli-reference "Command-line flags" |

`LaunchRequest` gains `handover_dir: Option<CanonicalPath>` (adapters.md 2), and each adapter maps it to its row above. Only the incoming generation's launch carries it; a later resume of the incoming session does not (O-3).

First prompt. The incoming generation's `prompt` (adapters.md 2.1, `Arg::Prompt`, stored as `<prompt>`) is this fixed text, at most 1 KiB, English for every client:

```text
adehq handed the role "<title>" in this worktree over to you from <client> (<model>). Your context is in <folder>/handover.md. Read it first, then the files it lists, in its order, before you change anything. It holds the task, the role's instructions, the state of this worktree, <the previous agent's note | the end of the previous conversation> and messages for the role. Then check the worktree yourself and continue the task. If the task is unclear, ask the owner.
```

ADE does not check that the agent read the pack: that would mean reading its screen. The dialogue view (adapters.md 13) shows the read as the session's first tool call.

### 2.3 Instruction files per client (case C)

For each file of the outgoing client's set that exists at the worktree root, the pack copies it when the incoming client's set, evaluated on the same files, does not contain it.

| Client | Loads by itself from the working directory | Source |
| --- | --- | --- |
| Claude Code | `CLAUDE.md`, `.claude/CLAUDE.md`, `CLAUDE.local.md`, `.claude/rules/*.md`; `AGENTS.md` only when there is "no `CLAUDE.md` or `CLAUDE.local.md` in your working directory or above it" | cc-memory "Choose where to put CLAUDE.md files", "AGENTS.md" |
| Codex | in each directory from the project root down, `AGENTS.override.md`, else `AGENTS.md`, else a fallback name; "at most one file per directory", up to `project_doc_max_bytes` (32 KiB by default) | cx-agents-md "How Codex discovers guidance" |
| Qwen Code | `QWEN.md` and `AGENTS.md` by default, and `QWEN.local.md` in the `.qwen` folder of the project root | qw-src `packages/core/src/utils/memory-constants.ts`; qw-settings `docs/users/configuration/settings.md` `context.fileName` |
| Antigravity CLI | `AGENTS.md` or `GEMINI.md`, `.agents/AGENTS.md` or `.agents/GEMINI.md`, `.agents/rules/*.md` and the legacy `.agent/rules/*.md` | ag-rules "Directory-scoped rules" |

- Only the worktree root counts. A role's worktree lives at `<projects>/.worktrees/<project>/<task>` (projects.md), so its parent folders are not the project's. Claude Code also loads `CLAUDE.md` files from the folders above the working directory [cc-memory "How CLAUDE.md files load"]; above a role's worktree those are the owner's own folders, and the pack treats them as home-level files (next bullet).
- Home-level files (`~/.claude/CLAUDE.md`, `~/.codex/AGENTS.md` and the like) are not copied. Giving every client the same home rules is S11's projection (homes.md). Event: copying the owner's personal global rules of one client into a pack read by another vendor's model each time.
- Owner settings that rename these files (Qwen `context.fileName`, Codex `project_doc_fallback_filenames`, Claude Code exclusions) are not read. The cost of skipping them is a duplicate the incoming client also loads, or a custom file it can still open itself; reading four clients' settings to save a few kilobytes is not worth it.
- `@` imports inside a copied file are copied as written, not expanded.

Example: Claude Code to Codex in a worktree with `CLAUDE.md` and `AGENTS.md`. Claude Code loaded `CLAUDE.md` only; Codex loads `AGENTS.md`, so `CLAUDE.md` is copied. Codex to Claude Code in the same worktree: Codex loaded `AGENTS.md`; Claude Code loads `CLAUDE.md` instead, so `AGENTS.md` is copied.

### 2.4 Scrubbing

What exists today: Git's stderr tail has the home directory written `~` and the user information of URLs replaced by `***` (core-ipc 4.4.3), and environment values are never stored or hashed (core-ipc 2.8). Nothing filters free text. The pack therefore has its own filter, applied to the parts marked "yes" in 2.1, before writing and in `agent.handover_pack` previews. Event: during the session the agent printed a token (`cat .env`, `gh auth token`) and the excerpt or the note repeats it; a pack for another client would send it to another vendor.

Replacements, in this order:

1. URL user information: `<scheme>://<user>:<password>@` becomes `<scheme>://***@`, the rule of core-ipc 4.4.3.
2. A private key block from `-----BEGIN <words> PRIVATE KEY-----` to the matching `-----END` line becomes `[private key removed by adehq]`.
3. Tokens by their published prefixes become `[secret removed by adehq]`: `sk-ant-`, `sk-proj-` and `sk-` followed by at least 20 of `[A-Za-z0-9_-]`; `ghp_`, `gho_`, `ghu_`, `ghs_`, `ghr_` and `github_pat_` followed by at least 30 word characters; `glpat-`, `xoxa-`, `xoxb-`, `xoxp-`, `xoxr-`, `xoxs-`, `hf_`; `AKIA` with 16 upper-case letters or digits; `AIza` with 35 of `[0-9A-Za-z_-]`; a JWT (three dot-separated base64url groups, the first two starting `eyJ`).
4. `Bearer <value>` and `Basic <value>` with a value of at least 16 characters keep the word and lose the value.
5. A name that contains `token`, `secret`, `password`, `passwd`, `api_key`, `apikey`, `api-key`, `private_key`, `access_key` or `client_secret` (any case), followed by `=`, `:` or `": "`, keeps the name and loses a value of at least 8 characters that is not a number. Event for "not a number": `input_tokens=123456789` in a usage line is not a secret.

The filter is not a guarantee. Two more rules keep the exposure small: the excerpt leaves out tool results except failed ones (2.6), and the panel offers the whole pack for reading before it goes (5.2). Card S3-H2 tests every replacement, and a set of ordinary lines that must come out unchanged (usage counts, commit ids, UUIDs, the word "password" in prose).

### 2.5 The outgoing agent's note

The note is the outgoing agent's own summary, written in its own last turn. It is requested only when all of these hold at the moment of the request; otherwise the note is `skipped` with the reason in brackets:

1. the request has `handover.note: "request"` (the default) (`not_requested`);
2. the outgoing generation runs (`not_running`), its binding is `verified` (`unverified`), and its client has confirmed idle, which today is Claude Code only (adapters.md 6.1) (`client_cannot_confirm_idle`);
3. confirmed idle is set (`not_idle`): after the relaunch's wait when `wait_ms` is above 0, or at that moment when it is 0;
4. no input reached the tab after the generation's last `UserPromptSubmit` report (`draft_possible`). Event: the owner typed a reply on the phone during the turn and did not send it; ADE's request would be appended to that draft. Input here means any bytes written to the tab, focus and mouse reports included, so the rule errs toward no note, as confirmed idle does (adapters.md 6.1).

Request:

1. The tab's input is held from here until the handover ends (a handover that requests no note holds it from `stopping`): `terminal.input` gets `conflict` with `details.state: "handing_over"`, as a move holds it (accounts.md 5.4). Event: the owner types into the tab while the agent writes its note, and the text joins the note turn or is lost at the stop.
2. The core writes the fixed request through the terminal's writer (core-ipc 5.4) as one line of plain text, then, 300 ms later, a carriage return as a separate write. The request is at most 1 KiB, one line, and starts with the marker `[adehq handover <handover id>]`:

   ```text
   [adehq handover <id>] adehq will now stop this session and hand the role to another agent (<client>, <model>). Do not run tools or edit files. Reply with a handover note in Markdown for that agent, under 3,000 words, with these sections: Goal; Done; Current state of the work and the worktree; Next steps; Decisions and open questions for the owner; Pitfalls and dead ends; Key files and commands. Reply with the note only.
   ```

3. Submitted: a `UserPromptSubmit` report of the generation whose `prompt` contains the marker arrives within `note_submit_ms` (config, default 15,000) [cc-hooks "UserPromptSubmit input"]. Otherwise the note is `failed` (`not_submitted`) and the flow goes on.
4. The note is the `last_assistant_message` of the first `Stop` report of the generation after that `UserPromptSubmit`; the field holds "the text content of Claude's final response" [cc-hooks "Stop input"]. When that report was truncated (adapters.md 3, rule 2) or lacks the field, the core waits 2 s and joins the assistant `message` items after the marker's user message through the dialogue reader, since the transcript "may lag the in-memory conversation" [cc-hooks "Common input fields"]. Empty text: `failed` (`empty`).
5. The request ends early as `failed`: on a `PermissionRequest` or a `Notification` `elicitation_dialog` (`tool_requested`), because the held input would leave the owner unable to answer and the stop closes the dialog anyway; on a `StopFailure` (`error`, its `error` kept); on the process's exit (`exited`); after `handover.note_timeout_ms` without a note (`timeout`; default 180,000, from 30,000 to 600,000).

A note that failed or was skipped is replaced by the excerpt (2.6). The request and the reply stay in the outgoing session as its last turn.

Cost. One more turn of the outgoing session, on its account: the note's output, which the request bounds to about 3,000 words, and one request's input, mostly read from the prompt cache when the session worked within the cache lifetime [cc-prompt-caching "Cache lifetime"]. The panel says so (5.1). This is no model call by ADE: the outgoing agent answers in its own session, under the owner's subscription, as it would answer the owner.

### 2.6 The excerpt

When no note was received, `transcript.md` holds the end of the outgoing conversation, read through the dialogue reader of the outgoing client (adapters.md 13) from the end backward with `before` pages, until it holds the last 6 turns, 40 items or 32 KiB:

- user and assistant messages, each cut at 4,000 characters, labelled "User" and "Agent";
- tool calls as one line each: the tool's name and the reader's summary (adapters.md 13.1 rule 5);
- tool results are left out, except a failed one, cut at 500 characters;
- errors, cut at 500 characters;
- when the last turn did not end before the stop, the line "The stop interrupted this turn here."

The excerpt is `unavailable` with the reader's reason (`session_pending`, `session_unverified`, `unsupported_client`, `file_missing`, `file_unreadable`, adapters.md 13.2). Today that is every Codex role (no binding until S2-5), and Qwen Code and Antigravity until card S3-H6 adds their readers. A pack without a note or an excerpt still carries the task, the worktree and the rest, and the main file says what is missing.

## 3. The flow

### 3.1 Request

`agent.relaunch` (`op_id`) as in adapters.md 8, with `session: "new"` and `handover` (`AdapterHandoverRequest`, 4.1). The role's serial order (core-ipc 2.8, adapters.md I4) applies at admission and for each step's store transaction. Between steps and while the flow waits, operations on other roles of the project run; another `agent.relaunch`, `agent.start` or `account.move` for this role gets `conflict` with `details.state: "handing_over"`. Event: the owner replaces the PM's agent and, during the three minutes of its note, restarts the lead.

### 3.2 Steps

Admission records a `role_handovers` row (core-ipc 16.4) in `waiting_idle` and the relaunch's receipt. The operation's progress names the step.

| Step | What happens |
| --- | --- |
| `waiting_idle` | Only when the outgoing generation runs. With `wait_ms` above 0: wait for confirmed idle as `agent.relaunch` does; none in time ends the operation `not_idle` (admitted, core-ipc 13.3) and the handover `failed` with `not_idle`, with nothing else changed. With `wait_ms` 0 there is no wait: the owner chose «Остановить и применить». |
| `requesting_note` | 2.5, when its conditions hold; else the note is `skipped` with its reason and the step passes at once. |
| `stopping` | The close procedure of core-ipc 4.5.9 steps 1-3 without closing the tab, as `agent.relaunch` stops today, with the survivor evidence of 4.5.10. A stop that timed out (`Wedged`) ends the handover `failed` with `timeout` (`what: "stop"`): nothing is started. Event: the old agent still runs and the new one would edit the same files. Survivors `possible` do not stop the handover: the new session needs no lease of the old one (I4), as `session: "new"` needs none today. |
| `building` | The core drains the outgoing generation's usage reader (adapters.md 7 rule 3), then builds the pack of section 2 into its folder, bounded by `handover_build_ms` (config, default 30,000). A part that fails is `unavailable` with its reason and the build goes on. A folder that cannot be written, or a build past its bound, ends the handover `failed` with `internal` or `timeout` (`what: "build"`): nothing is started. |
| `starting` | Generation n+1 starts in the same tab by the relaunch's spawn path (adapters.md 2.1, core-ipc 4.5.3), with the target client, model, effort and account, `session: "new"`, the first prompt of 2.2 and `handover_dir`. The launch's own refusals (`client_not_installed`, `no_account`, `account_unusable` with the gates of accounts.md 4.4) and `spawn_failed` end the handover `failed` with that error: nothing is running and the tab is `exited`. |
| `done` | One transaction with the spawn's record: the role's `client`, `model`, `effort`, and, when the request named an `account_id`, the role's saved account for that client (`role_accounts`, as adapters.md 8 says), the new binding (adapters.md 5.1; the outgoing session moves to the history, I5), `to_generation` and `phase: done`. Before this transaction the role keeps its old preferences and binding. Event: a failed spawn of Codex leaves the role on Claude Code, so «Продолжить» resumes the old session. |

After `done` the panel shows «Новый агент принял передачу» when the incoming generation's binding is verified (adapters.md 5.3 `Confirmed`); this is display only, and a Codex target, which has no binding yet, never shows it.

### 3.3 Failures and recovery

| Event | Step | Outcome | Tab and role after |
| --- | --- | --- | --- |
| no confirmed idle within `wait_ms` | `waiting_idle` | `not_idle`, nothing changed | the outgoing generation runs |
| the request is not submitted, times out, meets a tool request, a `StopFailure` or an empty reply | `requesting_note` | the note `failed` with its reason; the flow goes on with the excerpt | as the flow ends |
| the outgoing process exits during the note | `requesting_note` | note `failed` (`exited`); the flow goes on with `stopping`, which finds the generation ended | as the flow ends |
| `agent.stop` or `role.remove` for the role | any step before `done` | the handover `failed` with `interrupted`; the request goes on with whatever generation exists, as for moves (accounts.md 5.4); nothing is started after it | `exited` or removed; old binding and preferences |
| a stop that timed out | `stopping` | `failed`, `timeout` (`what: "stop"`) | `exited`; old binding and preferences |
| the pack cannot be written, or the build passes its bound | `building` | `failed`, `internal` or `timeout` (`what: "build"`); the pack folder is deleted | `exited`; old binding; Resume available under 5.1 |
| the launch is refused or the spawn fails | `starting` | `failed` with that error; the pack folder is deleted | `exited`; old binding and preferences |
| the core crashes | any | at start-up a row before `done` ends `failed` with `interrupted` unless the spawn was recorded, in which case it is `done` | every tab is `lost` (core-ipc 1.6); the binding is the one the role row holds |

Recovery never starts an agent by itself, as adapters.md 10 says for every role. A failed handover leaves the old session resumable whenever 5.1 and I4 allow it, and the owner may start the handover again; a second attempt after the stop finds no running generation, so it carries the excerpt in place of a note. The note of an interrupted attempt is still in the outgoing session's last turn, visible in its dialogue.

### 3.4 After the handover: the outgoing session

- Cases C and D: the outgoing session stays in its client's home, unchanged apart from the note turn when one was requested. Its id is in the role's history (adapters.md 5.1, I5). Returning to it in the same tab is card S2-11 (adapters.md 11), which this contract does not change; until it lands, the role's history shows the session with its client and account.
- Cases A and B: one session continues, so nothing is left behind; case B's source home keeps the carried history as accounts.md 5.5 says.
- Usage of both generations is counted as before (adapters.md 7): the note turn under the outgoing generation and account, everything after under the incoming one.

## 4. Wire and store

The definitions below go into `contracts/core-ipc/common.schema.json` with card S3-H1, with conformance examples and Rust types; `ui/src/ipc/wire.generated.ts` is regenerated then.

### 4.1 `agent.relaunch` additions

`adapter_relaunch_args` gains `handover` (`AdapterHandoverRequest`):

```json
{
  "note": "request",
  "owner_note": "Finish the migration first; the release waits on it.",
  "note_timeout_ms": 180000
}
```

- `note`: `"request"` (default) or `"skip"`.
- `owner_note`: optional, 1 to 4,000 characters. Like `AdapterPrompt`, it is never stored in the store: it is written into the pack and the row keeps `owner_note_set: true`. The operation's argument hash (core-ipc 2.8) covers it as it covers a prompt.
- `note_timeout_ms`: optional, 30,000 to 600,000, default 180,000.

`adapter_relaunch_result` gains `handover` (`AdapterHandover`) when the request had one.

### 4.2 `agent.handover_pack`

Class read, target role, no `op_id`, feature `agents`. Two forms, exactly one of `target` and `handover_id`:

- `{role_id, target: {client?, account_id?, model?, effort?, session: "new" | "resume"}, text?: boolean}` builds the pack the target would get now, without a note, and answers what the panel needs: `resume` (`{available: boolean, via: "relaunch" | "move" | null, reason?}`, where `reason` is one of `pending`, `unverified`, `missing`, `lease_held`, `other_client`, `client_not_yet`, `plain_home`, `one_account`), `note` (`{possible: boolean, reason?}` with the reasons of 2.5), `parts` (`AdapterHandoverPart[]`) and, with `text: true`, `files` (`[{name, text}]`, scrubbed, at most 192 KiB). It writes nothing. With `session: "resume"` it answers `resume` and `note` only, since cases A and B carry no pack. Bounded by 10 s; Git and reader failures appear as `unavailable` parts.
- `{role_id, handover_id, text?: boolean}` reads a kept pack (2.2): the row's parts and, with `text: true`, the files. A pack no longer kept answers `parts` with `pack_kept: false` and no files.

Event behind the preview: before a session goes to another vendor, the owner can see what goes. The panel calls it when it opens and when the target changes, at most once per 500 ms.

### 4.3 Types

`AdapterHandover`:

```json
{
  "id": "<UUIDv7>",
  "phase": "requesting_note",
  "from": {"generation": 7, "client": "claude_code", "model": "opus", "effort": "high", "account_id": "<UUIDv7>", "session_id": "<id>"},
  "to": {"generation": null, "client": "codex", "model": "gpt-5.5", "effort": null, "account_id": "<UUIDv7>"},
  "note": {"state": "pending", "reason": null, "bytes": null},
  "parts": [],
  "pack_kept": false,
  "failure": null,
  "created_at": 1765451100000,
  "ended_at": null
}
```

- `phase`: `waiting_idle`, `requesting_note`, `stopping`, `building`, `starting`, `done`, `failed`.
- `note.state`: `pending`, `received`, `skipped`, `failed`; `note.reason`: `not_requested`, `not_running`, `unverified`, `client_cannot_confirm_idle`, `not_idle`, `draft_possible`, `not_submitted`, `tool_requested`, `error`, `exited`, `empty`, `timeout`.
- `failure`: `{code, what?}` with the error code of the step that failed, or `interrupted` (3.3).

`AdapterHandoverPart`: `{kind, state, file, bytes, source?, reason?}`. `kind` is one of the part names of 2.1; `state` is `included`, `cut`, `empty` or `unavailable`; `file` is the pack file that holds it; `source` for `task` is `task_record`, `previous_pack` or `first_message`; `reason` for `unavailable` is the reader's reason (2.6), `no_mailbox`, `git_failed`, `timeout` or `unreadable`.

`AdapterRole` gains `handover`: the role's newest `AdapterHandover`, present once the role has had one. Its changes publish `role.updated` (adapters.md 8), coalesced as state changes are.

### 4.4 Errors and conflicts

No new error code. Added reasons and states:

- `invalid_argument` with `details.reason`: `handover_with_resume`, `prompt_with_handover` (1.1);
- `conflict` with `details.state: "handing_over"`: `terminal.input` from the note request, or from `stopping` without one, to the end (2.5), and other role operations for the role (3.1);
- case B returns the move's codes (accounts.md 6.4).

### 4.5 Store

One migration step, after the newest schema version on `main` when card S3-H1 starts; core-ipc 16.4 gives the SQL. A table `role_handovers` keeps the fields of `AdapterHandover` with the request (target client, model, effort, account, note mode, `owner_note_set`, never the owner's text), the `op_id` of the relaunch, and a unique index that allows one unfinished handover per role.

## 5. UI

Screens without a design are designed in code (AGENTS.md); this section fixes what they show, not how they look. The panel follows the pattern of the role tab's restart and move forms (`ui/src/core/RoleTabHeader.tsx`: a form under the header, the app's `Dropdown`), not a modal.

### 5.1 The «Заменить агента» panel

The role tab's menu has one item, «Заменить агента…», in place of today's «Параметры перезапуска» and the unavailable «Заменить агент». «Новый сеанс» stays as the fresh start without context, and «Перенести на другой аккаунт» stays as the move form for a session at a limit. The single-agent page (adapters.md 9) opens the same panel. The team concept's agent page (`ui/src/team/AgentView.tsx`) has its own «Заменить агента» confirmation with a client and model choice, which changes only the concept's demo copy (`ui/src/team/session.ts`); when the team view is connected to the core, its replace action opens this panel instead. S3-H5 does not connect the concept.

| Field | Content | Default |
| --- | --- | --- |
| «Клиент» | installed clients with at least one usable account (accounts.md 2.1), each with its mark; the current one marked «сейчас» | the current client |
| «Аккаунт» | the chosen client's accounts, each with its limit line as the move form shows it | the current account for the current client; for another client its saved account, else the launch order (accounts.md 3.1), shown as «По умолчанию · <account>» |
| «Модель», «Усилие» | as in today's restart form (adapters.md 4.3) | the role's current values for the current client, empty for another |
| «Контекст» | «Продолжить этот сеанс» (cases A and B; shown only for the current client) and «Новый сеанс с передачей контекста» (cases C and D) | continue when `resume.available`, else the new session; when continuing is unavailable its option stays visible, disabled, with the reason from 4.2 |
| «Записка агента» | a checkbox «Попросить агента написать записку перед остановкой», only with the new session | on when `note.possible`; otherwise disabled with the reason |
| «Когда» | «Дождаться паузы» (up to 10 minutes) and «Остановить и применить сейчас» | wait when the client has confirmed idle (Claude Code); otherwise «Остановить и применить сейчас» is the only choice, with the line «Текущий шаг агента прервётся» |
| «Что передать дополнительно» | a text area, up to 4,000 characters | empty |
| «Что получит новый агент» | 5.2 | |
| Buttons | «Заменить» and «Отмена»; «Заменить» is unavailable with its reason while another operation of the role runs | |

Lines under «Контекст», by case:

- A with another model on Claude Code: «Первый ответ на новой модели перечитает весь разговор без кэша»;
- A on Antigravity until S3-H6: «Смена модели при продолжении сеанса для Antigravity не проверена»;
- B: «Сеанс переедет на другой аккаунт, как при переносе»;
- C: «Сеанс другого клиента продолжить нельзя: новый агент получит контекст файлом»;
- the note: «Займёт один ответ агента на текущем аккаунте, до 3 минут».

### 5.2 What it shows about the pack

The list comes from `agent.handover_pack` (4.2) for the chosen target. One row per part: its name, where it comes from, its size, and its state in words:

- «Задача» with its source («из задачи роли», «из прошлой передачи», «из первого сообщения сеанса») or «не найдена: новый агент спросит вас»;
- «Состояние ветки»: branch, commits ahead, changed and untracked files;
- «Записка агента»: «будет запрошена», or why not; with no note, «Конец разговора: N сообщений»;
- «Инструкции проекта» (case C): the copied file names with «<клиент> не читает его сам»;
- «Сообщения роли»: the count, or «почты ролей пока нет»;
- «Прежние сеансы»: the count.

«Показать» opens the pack's text read-only, in monospace, with the line «Уйдёт в <vendor> вместе с первым сообщением нового агента» for case C. Cases A and B show no pack: the line «Контекст остаётся в сеансе» replaces the list.

### 5.3 Progress and result

While the handover runs, the tab header shows its step, from the role's `handover.phase`:

- «Ждём паузы агента…» with the time left of the wait;
- «Агент пишет записку… 0:42 из 3:00»;
- «Останавливаем агента…», «Собираем контекст…», «Запускаем <клиент>…».

The terminal shows «Идёт передача: ввод временно закрыт» while input is held. After `done` the header keeps, until dismissed, «Передано: <n> частей, <size>» with «Что передано», which opens the kept pack (4.2), and a reason when the note was skipped or failed («Записки нет: агент не прислал её за 3 минуты, передан конец разговора»). A failure shows the failed step and its reason in plain words, that the agent is stopped, and «Продолжить» when the old session can be resumed.

### 5.4 Phone and desktop

- Phone (390 px): the panel spans the width under the header; fields stacked in the order of 5.1; «Заменить» and «Отмена» in a bar fixed to the bottom of the panel; «Показать» opens the pack as its own screen with «Назад». The progress line wraps to two lines at most.
- Desktop (1440 px): the panel under the header, at most 64 rem wide, in two columns: the fields on the left and «Что получит новый агент» on the right; «Показать» opens the text below the list, at most half the window's height, with its own scroll.
- Both: every control reachable by keyboard with visible focus; every unavailable option says why; the same panel in the window and in the phone's browser (core-ipc 13.1: paired devices negotiate `agents`).

## 6. Cards

Sizes are my estimate of the change, tests included. Order: S3-H1, then S3-H2 and S3-H4 in parallel, then S3-H3, then S3-H5; S3-H6 any time; S3-H7 after S2-5. Every card adds tests, fixtures or browser specs, which are protected paths (AGENTS.md), so each card's task names the test files and `ui/e2e/` specs it changes.

| # | Card | Size | Needs | Acceptance |
| --- | --- | --- | --- | --- |
| S3-H1 | Wire and store: `AdapterHandoverRequest`, `AdapterHandover`, `AdapterHandoverPart`, the additions to `adapter_relaunch_args`, `adapter_relaunch_result` and `AdapterRole`, `agent.handover_pack` with its args and result, conformance examples, Rust types, the regenerated UI wire types, the `role_handovers` migration (core-ipc 16.4), the refusals of 1.1. Names `crates/ade-core/tests/conformance.rs` and the wire request files it changes. | 500-700 | this contract | schemas and examples validate, with a typed round trip; migration from a populated store at the version before it; `handover` with `resume` and `handover` with `prompt` are refused before admission; the owner's note never reaches the store (a test reads every column after a handover with a note) |
| S3-H2 | Pack builder: the parts of 2.1 with their sources and limits, the files and folder of 2.2 with the retention of three per role, the instruction table of 2.3, the filter of 2.4, the excerpt of 2.6, the Git part by core-ipc 4.4.3, `handover_dir` in `LaunchRequest` and its flag per client, `agent.handover_pack` both forms. | 1,000-1,300 | S3-H1 | each part at its limit is cut with the marker; every file under 32 KiB and the pack under 192 KiB; the filter replaces each kind of 2.4 and leaves the ordinary set unchanged; the recorded Claude transcript `crates/ade-core/tests/fixtures/claude/recorded-dialogue.jsonl` yields an excerpt with its failed tool result and no other; the instruction selection for every ordered pair of the four clients over a worktree with `CLAUDE.md`, `AGENTS.md` and `QWEN.md`; the launch plan of each client carries its flag of 2.2 and the first prompt; a preview writes nothing |
| S3-H3 | The flow of section 3 in `agent.relaunch`: the steps and their progress, the input hold, the note request of 2.5 with its bounds and early ends, the build, the spawn, the `done` transaction, every row of 3.3, start-up recovery, `role.updated` with `handover`. Today `relaunch_role` holds the project's role lock (`project_role_operations`) for the whole operation, waits included; the card narrows it to admission and each step's transaction, as 3.1 requires. | 900-1,200 | S3-H1, S3-H2 | with the fake `claude` of S2-2 sending recorded hook payloads: a note from `last_assistant_message`; a note from the reader when the `Stop` report is truncated; `PermissionRequest` during the note ends it `tool_requested` and the handover still completes; no `UserPromptSubmit` within 15 s gives `not_submitted`; input during the note is refused `conflict`; input after the last `UserPromptSubmit` gives `draft_possible` and no request is typed; `wait_ms` without idle gives `not_idle` and changes nothing; `agent.stop` during the note gives `interrupted` and starts nothing; a refused launch and a failed spawn keep the old client, preferences and binding; a crash in each step recovers as 3.3; Claude Code to Codex and Codex to Claude Code each end with one tab, the same tab id and position, and the pack read by the new launch |
| S3-H4 | Case B: `agent.relaunch` with `session: "resume"` and another account runs the move of accounts.md 5.4 with trigger `relaunch`; evidence only at a verified limit prompt; `AccountMove.trigger` in the schema and `MoveTrigger` in `crates/ade-core/src/wire/accounts.rs` gain `relaunch`; accounts.md 5.1's amendment in code. | 400-600 | S3-H1; S10-g and S10-o (merged) | a Claude Code relaunch onto another created home carries, verifies and ends `done` with the role's saved account changed; a mismatch rolls back; Qwen Code resumes through the shared runtime directory; a plain home is refused `plain_home`; Codex is refused `client_not_yet`; a departure is written only when the session was idle at a verified limit prompt; `wait_ms` above 0 without confirmed idle gives `not_idle` with no move row |
| S3-H5 | UI: the panel of 5.1, the pack list and «Показать» of 5.2, progress and result of 5.3, «Что передано», the menu change, the single-agent page; strings in `ui/src/i18n/ru.ts`; screenshots at 390 and 1440 px. | 800-1,100 | S3-H1 to S3-H3; S3-H4 for the account option | screenshots of the panel for cases A, B, C and D, the pack preview, each progress step and a failure, at both widths, in Chromium and WebKit; a browser spec opens the panel, switches the client and sees continuing become unavailable with its reason, and submits a replacement on the sandbox project; keyboard reachable with visible focus |
| S3-H6 | Readers for Qwen Code and Antigravity session files in the dialogue reader (adapters.md 13.3), so the dialogue view and the excerpt work for them; recordings of a resume with another model for Qwen Code and Antigravity (1.2). | 600-900 | S2-8, S2-9 (merged) | recorded session files of both clients render turns, tool calls and errors; each yields an excerpt; the recordings show which model the resumed turn used, and 1.2 and 5.1 are updated to match |
| S3-H7 | Codex: case A and B and the Codex excerpt once S2-5 binds Codex sessions. | 150-300 | S2-5 | a bound Codex session resumes on another model in the same tab; a Codex outgoing session yields an excerpt |

Outside these cards: returning to the outgoing session in the same tab is S2-11; the `messages` part needs S12's mailbox card, which supplies `RoleMessages`; the `task` part's first source needs S3's task card, which supplies `RoleTask`. Both sources are interfaces of one method each (`open_for(role_id)` returning messages, `current_for(role_id)` returning the task or none); until their cards land the parts read `unavailable` and `empty`.

## 7. Risks and open choices

| # | Risk | What happens and what ADE does |
| --- | --- | --- |
| R1 | Claude Code changes how its input line takes typed text, so the note request is not submitted. | The `UserPromptSubmit` check fails within 15 s and the pack carries the excerpt; nothing is guessed from the screen. S3-H3's fixture runs against each supported version's recorded payloads. |
| R2 | The note is the outgoing agent's own view and can be wrong or stale. | The pack puts Git's facts beside it, and the first prompt tells the new agent to check the worktree itself. |
| R3 | A secret passes the filter. | Tool results are left out of the excerpt except failed ones, and the owner can read the pack before it goes (5.2). The filter's set grows with the formats the team meets. |
| R4 | Session file formats change (adapters.md R1). | The excerpt becomes `unavailable` (`file_unreadable`) and the pack says so; the rest of the pack is unaffected. |
| R5 | Cost: a resume on another model rereads the conversation without cache (1.2), the note is one more turn (2.5), and the new agent reads up to 192 KiB. | Each is named in the panel before the owner confirms. |
| R6 | The owner's own settings make the pack folder unreadable without approval (a Claude Code deny rule, Qwen Code's `textFileIo`, which makes every read ask [qw-src `packages/core/src/tools/read-file.ts` `getDefaultPermission`]). | The new agent asks in its tab, where the owner answers as for any approval. |
| R7 | Codex, Qwen Code and Antigravity have no confirmed idle (adapters.md 6.1). | No note for them; the excerpt instead (none for Codex until S2-5). |

| # | Open choice | Recommendation |
| --- | --- | --- |
| O-1 | A note for clients without confirmed idle, or after the agent stopped, by a separate print-mode run that resumes a fork of the session (Claude Code `claude -p --resume <id> --fork-session` [cc-cli `--fork-session`]). It costs one request with the whole context on the outgoing account, without cache once the cache lifetime has passed [cc-prompt-caching "Cache lifetime"], and it is a model run ADE starts. | Not adopted. Revisit after S3-H3 if excerpts prove too thin in use. |
| O-2 | ADE summarises the transcript with its own model call. | Not adopted: it needs an API key or a subscription of ADE's own, and the outgoing agent knows its work better than a summary of its transcript. |
| O-3 | Pass the pack folder again on later resumes of the incoming session, so the agent can reread it without approval after a restart. | Not in the first cards; the read is in the session's transcript already. |

## 8. Sources read on 2026-12-11

Claude Code pages were fetched as Markdown from `https://code.claude.com/docs/en/<page>.md`; Codex pages from `https://learn.chatgpt.com/docs/<page>.md`; Antigravity pages from `https://antigravity.google/docs/<page>.md`; Qwen Code files from the tag `v0.29.9` of QwenLM/qwen-code on GitHub, the version adapters.md 4.4 supports. No client was launched.

- cc-cli: [CLI reference](https://code.claude.com/docs/en/cli-reference): `--add-dir`, `--model`, `--resume`, `--fork-session`.
- cc-model-config: [Model configuration](https://code.claude.com/docs/en/model-config): "Which model a resumed session uses".
- cc-prompt-caching: [How Claude Code uses prompt caching](https://code.claude.com/docs/en/prompt-caching): "Switching models", "Changing effort level", "Cache lifetime".
- cc-sessions: [Manage sessions](https://code.claude.com/docs/en/sessions): "What a resumed session restores", "The "Resume this conversation?" dialog".
- cc-hooks: [Hooks reference](https://code.claude.com/docs/en/hooks): "Common input fields" (`transcript_path` and its lag), "UserPromptSubmit input" (`prompt`), "Stop input" (`last_assistant_message`).
- cc-permissions: [Configure permissions](https://code.claude.com/docs/en/permissions): "Permission system".
- cc-memory: [How Claude remembers your project](https://code.claude.com/docs/en/memory): "Choose where to put CLAUDE.md files", "How CLAUDE.md files load", "AGENTS.md".
- cc-tools-reference: [Tools reference](https://code.claude.com/docs/en/tools-reference): "Large files".
- cx-dev-commands: [Developer commands](https://learn.chatgpt.com/docs/developer-commands): "`codex resume`".
- cx-cli: [Command line options](https://learn.chatgpt.com/docs/cli/reference): `--add-dir`, `--model`.
- cx-approvals: [Agent approvals and security](https://learn.chatgpt.com/docs/agent-approvals-security): "Common sandbox and approval combinations".
- cx-agents-md: [AGENTS.md](https://learn.chatgpt.com/docs/agent-configuration/agents-md): "How Codex discovers guidance".
- qw-cli: `packages/cli/src/config/top-level-options.ts` (`include-directories`, `resume`) at [`v0.29.9`](https://github.com/QwenLM/qwen-code/tree/v0.29.9).
- qw-src at `v0.29.9`: `packages/cli/src/config/config.ts` (`loadCliConfig`: the model from `resolveCliGenerationConfig` before `sessionService.loadSession`), `packages/cli/src/ui/hooks/useResumeCommand.ts`, `packages/cli/src/ui/opentui/resume-session.ts`, `packages/core/src/tools/read-file.ts` (`getDefaultPermission`), `packages/core/src/utils/memory-constants.ts` (`DEFAULT_CONTEXT_FILENAME`, `AGENT_CONTEXT_FILENAME`, `LOCAL_CONTEXT_FILENAME`).
- qw-settings at `v0.29.9`: `docs/users/configuration/settings.md` (`context.fileName`).
- ag-cli-reference: [CLI reference](https://antigravity.google/docs/cli/reference): "Command-line flags" (`--model`, `--add-dir`, `--conversation`).
- ag-cli-conversations: [Managing conversations](https://antigravity.google/docs/cli/conversations).
- ag-rules: [Rules](https://antigravity.google/docs/rules): "Directory-scoped rules".
