# ADE handover: replace a running agent with another client, model, account or session, with its context (S3 contract)

Task ADE-107, 2026-12-11, stage S3. Docs only: no product code and no schema change. The cards of section 6 write the schemas, conformance examples and Rust types from section 4, as the S2 core card did for the S2 wrappers (adapters.md 11, S2-1).

Ownership. This document owns the handover: which of the four cases of section 1 a replacement is, the handover pack (section 2), the request for the outgoing agent's own note (2.5), the steps a handover adds to `agent.relaunch` (section 3), the read operation `agent.handover_pack`, the confirmation `agent.handover_confirm`, and the «Заменить агента» panel. A handover is `agent.relaunch` (adapters.md 8) with one more argument; the incoming agent is started by the relaunch's own step, which `agent.handover_confirm` releases when the owner has to confirm the pack first (3.2). `docs/contracts/adapters.md` keeps the launch per client, the binding, confirmed idle, the session lease (I4) and the dialogue reader; `docs/contracts/accounts.md` keeps moving a session to another account (5.4), which case B reuses; `docs/contracts/core-ipc.md` keeps the wire, the store and the terminal rules, and its section 16 lists what this contract adds there.

Words. "Outgoing generation" is the running generation n of the role's tab; "incoming generation" is n+1, in the same tab (adapters.md I2). "Pack" is the set of files ADE writes for the incoming agent; "pack folder" is the folder that holds them (2.2). "Client" in this document is the agent CLI (adapters.md uses "agent CLI"; its kind is `AccountClient`). "My inference" marks a conclusion the cited source does not state. Every vendor fact carries its source in brackets by the short names of section 8, all read on 2026-12-11.

Rules that bind this contract: protection in proportion to likelihood, so every rule that protects something names the ordinary event it stops ("Event:"); after a replacement the role keeps the same tab and row (adapters.md 1.2); a state is never read from the screen (adapters.md 6.1); ADE makes no model call of its own to summarise anything (2.5 says what the outgoing agent's note costs instead).

## 1. Cases

### 1.1 Four cases, one operation

| Case | What the owner wants | Vendor session | Context travels in | `agent.relaunch` arguments |
| --- | --- | --- | --- | --- |
| A | the same client on another model or effort | the bound session is resumed | the vendor session | `session: "resume"`, `model`, `effort` |
| B | the same client on another account (model and effort may change too) | the bound session is resumed under the other account | the vendor session, through the move steps (1.3) | `session: "resume"`, `account_id` other than the outgoing generation's account |
| C | another client | a new session | the pack (section 2), confirmed by the owner by default | `session: "new"`, `client`, `handover` |
| D | the same client in a fresh session ("another worker") | a new session | the pack | `session: "new"`, `handover`, and optionally `model`, `effort`, `account_id` |

- A and B need what Resume needs today: a `verified` binding, its file found, the lease free or owned by the outgoing generation (adapters.md 5.1, I4). An OpenCode session has no file of its own: it is in the database of the account's home, so the preview does not look for it and the account's server answers for it at the resume (adapters.md 6.8). For the same reason B is `plain_home` for OpenCode. When A or B is unavailable for the chosen target, `agent.handover_pack` (4.2) says why, and the panel (section 5) offers D with the same client, model and account instead. Event: a Codex role, whose session is not bound until S2-5 (adapters.md 5.2), or a Claude session whose file the vendor's retention removed.
- In case C the pack goes to another vendor, so by default the owner sees the built pack and confirms it before the incoming agent starts (3.2, `confirming`). The core setting `handover_confirm` (config: `other_client`, the default; `always`; `never`) gives the panel's default, and the owner can change it for one handover (`handover.confirm`, 4.1). Event: a pack carries text from the session, such as a token the agent printed and the filter missed, to a vendor that never saw the session.
- `handover` with `session: "resume"` is refused, `invalid_argument` with `details.reason: "handover_with_resume"`: a resumed session already holds its context, and a pack on top would repeat it in the same conversation.
- `handover` together with `prompt` is refused, `invalid_argument` with `details.reason: "prompt_with_handover"`: the incoming agent's first prompt is the pack's (2.2), and the owner's own words go in `handover.owner_note`. Event: two first prompts for one launch, one of them lost.
- `session: "new"` without `handover` stays what it is today, a fresh start with no context («Новый сеанс»).
- A different `client` with `session: "resume"` stays refused (`invalid_argument`, adapters.md 8): no client resumes another client's session (1.4).

### 1.2 Case A: continuing the session on another model, per client

| Client | Can a resumed session run on another model | What ADE does | Source |
| --- | --- | --- | --- |
| Claude Code | Yes. A resumed session "keeps the model it was saved on" except in listed cases, and "To resume on a model you choose, pass `--model`". The adapter already passes `--model` and `--effort` with `--resume` (adapters.md 4.1). Cost: "Each model has its own cache", so after the switch "the next request reads the entire conversation history with no cache hits". Changing only the effort "keeps the cache on Fable 5.1 and later, Opus 5.5, Sonnet 5.5, and Haiku 5.5" with an API key or a Claude subscription. On Pro, Max and Ultra plans a "Resume this conversation?" dialog "can appear when you resume a long conversation after a long break or on a different model". | Case A is available whenever Resume is. The panel names the cost of a model change (5.1). ADE never answers the vendor's dialog; if the owner starts a new conversation there, the generation's first `SessionStart` carries another id and the binding becomes `unverified` with `resume_unconfirmed` (adapters.md 6.2), as for any mismatched resume. | cc-model-config "Which model a resumed session uses"; cc-prompt-caching "Switching models", "Changing effort level"; cc-sessions "What a resumed session restores", "The "Resume this conversation?" dialog" |
| Codex | Documented: `codex resume` "accepts model and sandbox overrides". | Unavailable until S2-5 binds Codex sessions: refused `not_resumable` (`pending`), and the panel offers D. Card S3-H7 turns it on. | cx-dev-commands "`codex resume`" |
| Qwen Code | Read from the source, not recorded: in `packages/cli/src/config/config.ts`, `loadCliConfig` resolves the model from `--model`, the settings and the environment (`resolveCliGenerationConfig` with `argv.model`) before it loads the resumed session with `sessionService.loadSession`; the resume code read, `packages/cli/src/ui/hooks/useResumeCommand.ts` and `packages/cli/src/ui/opentui/resume-session.ts`, sets no model. So `--resume <id> --model <m>` runs the resumed history on `<m>` (my inference). | Available whenever Resume is. Effort stays as adapters.md 4.4 says: requested, never shown as applied. Card S3-H6 records one resume with another model, and the panel says the change is not confirmed for Qwen Code until then. | qw-src `config.ts` `loadCliConfig`; qw-src resume files above |
| Antigravity CLI | `--model` is "Select the model for the current CLI session", and `--conversation` is "Resume a previous conversation by ID". The page does not say which model a resumed conversation uses; not recorded. | Available whenever Resume is; ADE passes both flags (adapters.md 4.5 already does). Card S3-H6 records whether the resumed turn runs on the requested model; until then the panel says the change is not confirmed for Antigravity. | ag-cli-reference "Command-line flags" |

The model-switch check reads the first response after the resume from the client's own session record. For Qwen Code use the `assistant` row's `model` in `<runtime>/projects/<project>/chats/<id>.jsonl`. The ADE-84 `session-plain-resumed.jsonl` recording uses the same model before and after. For Antigravity use the `PLANNER_RESPONSE` row's `model` in `brain/<id>/.system_generated/logs/transcript.jsonl`, as recorded by ADE-91 for a new conversation. Both clients still need a recording with a different model requested on resume.

### 1.3 Case B: another account of the same client

A resume under another account is the move of accounts.md 5.4, run inside `agent.relaunch`. It applies when the request has `session: "resume"` and an `account_id` other than the outgoing generation's account (`Terminal.accounts`), of the same client. The order:

1. Checks before admission, read-only; a failure is not admitted and changes nothing: what Resume needs (1.1); the target exists (`not_found`), is of the tab's client (`invalid_argument`, `reason: "client_mismatch"`) and is not the source (`invalid_argument`, `reason: "same_account"`); neither home is plain (`plain_home`); the client is not Codex (`client_not_yet`, accounts.md 5.1); no move of the role runs (`move_in_progress`); and the same-id check of accounts.md 5.5, which refuses a move that would end in `history_conflict`.
2. Admission: the relaunch's receipt (core-ipc 2.8) and nothing else. No `AccountMove` row exists yet.
3. The relaunch's wait. With `wait_ms` above 0 the core waits while the outgoing generation runs. If it has already ended or ends during the wait, the core rechecks the source and continues to the move's target checks without a writer hold. A generation still running when the deadline passes without confirmed idle fails the relaunch `not_idle` (admitted, retryable), with no move row and nothing changed. With `wait_ms` 0 the owner chose to stop now and there is no wait. For a running generation, the wait ends with the lifecycle stop's input hold (2.5 rule 1), set by the writer check with the draft rule of control 7.1: a line that may stand unsent fails the relaunch at the deadline with `not_idle`, `reason: "draft_possible"`. With `wait_ms` 0 the hold is set without a check, and the move's `lost` names `prompt_input` when a line stood. The hold covers the move's "holding the tab's input" at the end of `waiting_turn_end`.
4. The move's admission. Once the generation can be stopped, the whole rule of accounts.md 5.3 for the target, in the by-hand order 1, 2, 4, 3, then the gates of 4.4, with a reading taken now. The client is asked with no lock and no hold, since one question can take a quarter of a minute and other starts and stops in the project do not wait for it (ADE-750). Then, under the per-role lock, the source and the target are checked again without asking; 65 s after the question, the client is asked again. A stop of the role that came during the question wins: the relaunch fails `interrupted` (admitted), and nothing starts. A target that became ineligible during the wait fails the relaunch (admitted) with the move's refusal, `no_move_target` with its `skipped`, `metered_target` or `account_unusable`, and the hold is released: nothing was stopped and no move row is written. When the target passes, the `AccountMove` row is written with `trigger: relaunch`, the relaunch's `op_id`, and its evidence (next paragraph).
5. The move's own steps from `stopping` on: `preparing`, `starting` (the 5.3 rule again right before the spawn), `verifying`, `done`, and `rolling_back` with their failures, as accounts.md 5.4 says.

- An outside CLI request for an account already marked metered fails `metered_target` before asking for approval, since approval cannot authorize this move. The target still goes through step 4 when a relaunch is admitted.
- Evidence. At step 4 the core reads whether the session is idle at a verified limit prompt (accounts.md 5.2). If it is, the move stores that evidence as a move by hand does and writes the departure at `done`; otherwise `evidence` is null and no departure is written. Event: an owner who moves a session off a full account by this panel instead of the move form must not come straight back to that account before it resets (accounts.md 5.3 check 2).
- A project with an account plan (accounts.md 3.4). Without an `account_id` the core looks for the account of the same session: the person's choice where the session can be carried, then its own account, then the plan's pick. When that is another account of Claude Code or Qwen Code, the steps above run with it, and the pick is weighed again at step 4 and before the spawn. A Codex session keeps its shared history, so it is resumed there by the plain relaunch without a move row.
- `model` and `effort` of the request apply to the target's launch and, in the move's `done` transaction, to the role's preferences together with its saved account. A rollback starts the source account with the outgoing generation's own model and effort, not the request's, and leaves the role's preferences as they were. Event: a failed move to another account that also changed the model would otherwise leave the old session running on a model the owner did not choose for it.
- The result. A successful relaunch returns `move` (`AccountMove`, `state: done`) beside `role` (4.1). A failed one carries move fields only when a move row exists, and the move's outcome only when the row recorded one:

  | Where it ended | `admitted` | Error | Move fields in `details` |
  | --- | --- | --- | --- |
  | step 1 | false | the refusal's own code: `not_found`, `invalid_argument`, `not_resumable`, `move_in_progress` (its `move_id` names the move already running), `move_not_supported` (`plain_home`, `client_not_yet`, `history_conflict`) | none |
  | step 3 | true | `not_idle` | none |
  | step 4, stopped during the question | true | `interrupted` | none |
  | step 4 | true | `no_move_target` (`skipped`), `metered_target` (`account_id`, `missing`) or `account_unusable` (`account_id`, `reason` and the gate's values), with the details of accounts.md 6.4 | none: no row was written |
  | a move step that ended without an outcome: a stop that timed out or left survivors, or a close or a restart (`interrupted`) | true | the move's failure code | `move_id` |
  | a move step that rolled back | true | the failure that started the rollback | `move_id`, `outcome` (`rolled_back` or `old_lost`), `lost` |

  Event behind the step 4 row: the owner marks the target account as paid by usage in Settings while the relaunch waits for the agent's pause; the relaunch fails `metered_target`, the agent keeps running, and there is no move to look up.

- Clients: Claude Code carries the transcript (accounts.md 5.5); Qwen Code uses the shared runtime directory; Codex stays refused `client_not_yet` (accounts.md 5.1) until a card after S2-5 defines Codex moves, which S3-H7 does not include; Antigravity has one account and no case B.

Event: the owner moves a working Claude session to a second subscription before a long task. The move checks the source transcript, carries it to the target home and verifies that the resumed generation uses the carried file. Verification keeps two copies of the session from diverging (accounts.md 5.4, 5.5).

### 1.4 Case C: another client

A session belongs to the client that made it (adapters.md I4). The pages read document no way for one client to resume or import another client's conversation: Claude Code resumes its own sessions by id, name or transcript path [cc-cli `--resume`], Codex its own threads [cx-dev-commands "`codex resume`"], Qwen Code its own sessions [qw-cli `resume`], Antigravity its own conversations [ag-cli-conversations]. So case C always starts a new session and the pack carries the context. The outgoing session stays in its client's home (3.4).

## 2. The handover pack

### 2.1 Parts, sources and limits

The pack is plain Markdown in UTF-8. Limits are in bytes of the written file. Text from the session (parts marked "yes" below) is filtered (2.4) item by item before anything is cut, the dialogue reader's own cuts included (2.4), so a secret that straddles a cut point is replaced whole and every limit counts filtered bytes. Then each item is cut at its own bound, and then the part at its limit: at a line end, or at a character boundary when one line is longer, ending with `[cut by adehq: <n> more bytes]`; its state is then `cut`. A part with nothing in it is `empty`; one that could not be read is `unavailable` with a reason; the main file lists both in words, so the incoming agent knows what it does not have.

| Part (`kind`) | What it holds | Source, in order of preference | Limit | Filtered (2.4) |
| --- | --- | --- | --- | --- |
| `header` | role title, project name, worktree path, from (client, model, effort, account label, session id) and to (client, model, effort, account label), time, handover id | the store | 2 KiB | no |
| `owner_note` | the owner's own words for the incoming agent | `handover.owner_note`, at most 4,000 characters, as typed | 16 KiB | no: the owner wrote it for the agent |
| `role` | the role's standing instructions as ADE keeps them: `key`, `title`, `standing.area` and `standing.reason` (projects.md 9), the project's `agent_mode` | the store | 2 KiB | no |
| `task` | what the role is working on | 1. the role's task in S3's task record, when that card exists (title, id, body); 2. the role's brief, its `first_prompt`, which the store keeps after the first start (projects.md 9, amended); 3. the `task.md` of the role's previous pack, when the outgoing session was started by that handover and the pack is still kept (2.2); 4. the first user message of the outgoing session, read through the dialogue reader with this part's cut, not the view's 8,000 characters, unless that message is the first prompt of an earlier handover (2.2); 5. none: the part is `empty` and the main file says to ask the owner | 32 KiB | yes |
| `instructions` | instruction files of the worktree that the outgoing client loaded and the incoming client does not load by itself (2.3); case C only, since in case D both generations run the same installed client | the worktree | 32 KiB per file, 64 KiB in all | no: they are tracked files of the repository |
| `worktree` | branch, upstream and ahead/behind, the project's default branch and ahead/behind against it, up to 30 commits ahead of it (`%h %s`, newest first), an operation in progress (merge, rebase, cherry-pick), counts of staged, unstaged and conflicted files, the diff stat against `HEAD` (up to 200 file lines and the summary line), untracked files (up to 200 paths); lists over their bound end with `(and <n> more)` | read-only Git commands by core-ipc 4.4.3, in the role's worktree, after the stop (3.2); they take no repository queue, as `worktree.list` does not (core-ipc 4.4.7) | 16 KiB | no |
| `note` | the outgoing agent's own handover note | 2.5 | 24 KiB | yes |
| `transcript` | the end of the outgoing conversation, only when no note was received | the dialogue reader of the outgoing session (adapters.md 13), 2.6 | 32 KiB | yes |
| `messages` | messages addressed to the role that it has not read | the role mailbox of S12, through a `RoleMessages` source that card supplies: oldest first, up to 20 messages, each cut at 2,000 characters. Until S12 the part is `unavailable` (`no_mailbox`) and the main file says that role messages are not passed yet | 16 KiB | yes |
| `sessions` | the outgoing session (client, id) and up to four earlier entries of the role's history (client, id). In case D also the outgoing transcript's path, with one sentence: read it only if the pack lacks something. In case C neither the path nor the sentence | the role's binding and history (adapters.md 5.1) | 2 KiB | no |

Why these sources. The brief is the role's own standing task, so it survives when no session is readable (a Codex role before S2-5, a Qwen Code or Antigravity role before S3-H6). A role started before S5a, or by `agent.start` with a prompt, has no `first_prompt`; for it the first user message is the source, where a reader exists. Event behind the transcript path in case D: the note is short and the new agent needs one detail from an earlier discussion; the path stays with the same vendor. Event behind leaving it out in case C: the raw transcript is unfiltered, and the confirmation (3.2) covers only the pack's own bytes.

Event behind the Git part holding counts and lists but no diff content: a diff can be megabytes and can carry a changed secret file, and the incoming agent runs `git diff` itself when it needs it.

What the first release carries, by the outgoing client, once S3-H1 to S3-H5 have landed:

| Part | Claude Code | Codex | Qwen Code | Antigravity |
| --- | --- | --- | --- | --- |
| `task` from the task record | after S3's task card | after S3's task card | after S3's task card | after S3's task card |
| `task` from the role's brief | when the role has one | when the role has one | when the role has one | when the role has one |
| `task` from the first user message | yes | after S3-H7 | after S3-H6 | after S3-H6 |
| `note` | yes | no (no confirmed idle) | no | no |
| `transcript` | yes | after S3-H7 | after S3-H6 | after S3-H6 |
| `role`, `worktree`, `instructions`, `owner_note`, `sessions` | yes | yes | yes | yes |
| `messages` | after S12 | after S12 | after S12 | after S12 |

When a pack would carry neither a task nor a note nor an excerpt, the panel says so before the owner confirms the replacement (5.1); the replacement stays available, since the owner can write the task in «Что передать дополнительно».

### 2.2 Files, folder and the first prompt

Files of one pack:

| File | Holds | Limit |
| --- | --- | --- |
| `handover.md` | header, a short "how to use this pack", owner's note, role, `sessions`, the list of the other files in reading order with their sizes, and the parts that are `empty`, `cut` or `unavailable` with reasons in words | 32 KiB |
| `task.md`, `worktree.md`, `note.md` or `transcript.md`, `messages.md` | the part of that name | as 2.1 |
| `instructions/<nn>-<path>` | one instruction file; `<nn>` is its two-digit place in the reading order and `<path>` its relative path with `/` written as `__`, so no copy has a name a client loads by itself (`CLAUDE.md`, `AGENTS.md`, `QWEN.md`, `GEMINI.md`) | as 2.1 |

Every file is at most 32 KiB and the whole pack at most 192 KiB. Every file stays under what one Claude Code `Read` call returns, "at most 25,000 tokens", and under the 256 KB at which it "refuses a whole file" [cc-tools-reference "Large files"]. Event: a pack in one large file that the incoming agent can read only in pages, or not at all. Event behind the `<nn>-` prefix: Claude Code loads a subdirectory's `AGENTS.md` "when Claude opens a file there with the Read tool" [cc-memory "When Claude Code reads AGENTS.md"], so a copy named `AGENTS.md` would be loaded a second time as an instruction file of the pack folder.

Folder. `<worktree>/.adehq/handover/<handover id>/`, where `<worktree>` is the root of the worktree that holds the role's cwd. `.adehq/.gitignore` holds the one line `*`, which makes Git ignore the folder and everything in it, the `.gitignore` included, without a change to any tracked file. Before admission the core writes `.adehq/.gitignore` when it is missing and runs `git check-ignore -q .adehq/handover/<handover id>/handover.md` in the worktree, a read-only Git command of core-ipc 4.4.3; an answer other than "ignored" refuses the relaunch with `conflict` and `details.reason: "pack_not_ignored"`, not admitted. Event: a repository that tracks `.adehq/` or negates the rule, where an agent's `git add -A` would commit the pack. The core creates the handover's folder at admission and writes only inside it; it deletes folders without following links.

State folder. `<state>/handovers/<handover id>/`, created at admission as a private directory (`Paths::ensure_private_dir`), holds the two texts a rebuild (4.3) needs that exist nowhere else: `owner_note.md`, the owner's text as given, written at admission, and `note.md`, the outgoing agent's note captured before its generation's directory is deleted (2.5). The core deletes it when the handover ends (`done`, `failed` or `cancelled`). Event: while the handover waits for the owner's confirmation, `git clean -fdx` in the worktree, run by another agent or by the owner, deletes the ignored pack, and the rebuild would otherwise lose the note and the owner's words.

Why inside the worktree. Each client reads files in its working folder without asking, in its default settings, with no launch flag:

| Client | Reading a file in the working folder | Source |
| --- | --- | --- |
| Claude Code | File reads need no approval "within the working directory and additional directories". Git's ignore rules apply to the search tools, not to `Read`: "Grep respects `.gitignore`" and "To search a gitignored file, Claude passes its path directly". | cc-permissions "Permission system"; cc-tools-reference "Grep tool behavior" |
| Codex | The CLI's default is "the default `workspace-write` sandbox mode"; in the `Auto` preset built on it "Codex can read files, make edits, and run commands in the working directory automatically", and in `read-only` "The agent can inspect files". | cx-approvals "Common sandbox and approval combinations"; cx-sandboxing "Configure defaults" |
| Qwen Code | The read tool's default permission allows any path inside the workspace (`isPathWithinWorkspace` in `packages/core/src/tools/file-read-permission.ts`), and the read tool refuses a path only when it matches the owner's `.qwenignore` (`shouldQwenIgnoreFile` in `packages/core/src/tools/read-file.ts`); Git's ignore rules are not checked there. | qw-src `packages/core/src/tools/file-read-permission.ts` `getFileReadDefaultPermission`; `packages/core/src/tools/read-file.ts` |
| Antigravity CLI | The default `toolPermission`, `request-review`, "Prompts for your approval before running write, bash, web, or MCP tools", so reads are not among them. Respecting `.gitignore` is listed under the Antigravity IDE's strict mode, not among the CLI's settings, so the CLI reads ignored files in its workspace (my inference). | ag-settings "Safety and permissions", "Strict mode" |

The owner's own stricter settings can still make the agent ask (R6). `LaunchRequest` is unchanged: no client gets an added directory.

Retention. The core keeps the three newest packs of each role and deletes older folders; it deletes the folder of a handover that ends `failed` or `cancelled`, and all of a role's packs when the role is removed. A worktree's removal deletes its `.adehq/` with it: the last check of `worktree.remove` leaves `.adehq/` out of the ignored files it asks about (core-ipc 16.6). Event: every worktree that ever had a handover would otherwise ask the owner to confirm deleting ADE's own files. A kept pack whose folder is gone reads `pack_kept: false`.

First prompt. The incoming generation's `prompt` (adapters.md 2.1, `Arg::Prompt`, stored as `<prompt>`) is this fixed text, at most 1 KiB, English for every client, passed through the filter of 2.4 like the parts:

```text
adehq handed the role "<title>" in this worktree over to you from <client> (<model>). Your context is in .adehq/handover/<id>/handover.md. Read it first, then the files it lists, in its order, before you change anything. It holds the task, the role's instructions, the state of this worktree, <the previous agent's note | the end of the previous conversation> and messages for the role. Then check the worktree yourself and continue the task. If the task is unclear, ask the owner.
```

For a role that keeps a wait open in the terminal of Claude Code, Qwen Code or Antigravity CLI (tasks 3.3), the three lines about it follow (tasks 2.3), beyond the 1 KiB.

The path is relative to the role's cwd, which is the worktree root. ADE does not check that the agent read the pack: that would mean reading its screen. The dialogue view (adapters.md 13) shows the read as the session's first tool call.

### 2.3 Instruction files per client

Which files each client loads by itself, from the role's worktree and, for Claude Code, from the folders above it:

| Client | Loads by itself | Source |
| --- | --- | --- |
| Claude Code | From the worktree root and every folder above it: `CLAUDE.md`, `.claude/CLAUDE.md`, `CLAUDE.local.md`, and `.claude/rules/*.md` at the root. `AGENTS.md` and `.claude/AGENTS.md` ("every `AGENTS.md` and `.claude/AGENTS.md` in your working directory and the directories above it") only when there is no `CLAUDE.md`, `.claude/CLAUDE.md` or `CLAUDE.local.md` in the working directory or a directory above it, the owner's `~/.claude/CLAUDE.md` not counting, and only from v2.1.277: "Reading `AGENTS.md` directly requires Claude Code v2.1.277 or later", and "Before v2.1.281, some sessions, such as those on Amazon Bedrock or with telemetry disabled, read `CLAUDE.md` files only". ADE supports Claude Code from v2.1.234 (adapters.md 4.1), so ADE counts `AGENTS.md` as loaded only from v2.1.281, by the version the adapter detected. | cc-memory "AGENTS.md", "When Claude Code reads AGENTS.md", "When AGENTS.md support is unavailable" |
| Codex | In each folder from the project root down to the working directory, `AGENTS.override.md`, else `AGENTS.md`, else a fallback name; "at most one file per directory", up to `project_doc_max_bytes` (32 KiB by default). A role's cwd is its worktree root, which is the project root, so only the root counts. | cx-agents-md "How Codex discovers guidance" |
| Qwen Code | `QWEN.md` and `AGENTS.md` by default, in the folders from the working directory up to the project root, which for a role is the worktree root alone; and `QWEN.local.md` in the `.qwen` folder of the project root. | qw-src `packages/core/src/utils/memory-constants.ts`; `packages/core/src/memory/memoryDiscovery.ts`; qw-settings `docs/users/configuration/settings.md` `context.fileName` |
| Antigravity CLI | `AGENTS.md` or `GEMINI.md`, `.agents/AGENTS.md` or `.agents/GEMINI.md`, `.agents/rules/*.md` and the legacy `.agent/rules/*.md`, "in the folder where you start `agy` or any parent folder up to the repository root", which for a role is the worktree root alone. | ag-rules "Directory-scoped rules", "Configuration by surface" |

Selection. A file goes in the pack when the outgoing client loaded it, the incoming client, evaluated on the same files and its detected version, does not load it, and all of these hold:

1. It lies in the worktree. Files the outgoing Claude Code loaded from folders above the worktree are in the owner's own folders (a sibling worktree lives inside `<root>/.worktrees/<key>/`, the main one is the project's folder under the projects root, core-ipc 4.4 `Worktree.location`): they are listed by path with «вне репозитория», not copied. They still count for the rule of the Claude Code row above. Home-level files (`~/.claude/CLAUDE.md`, `~/.codex/AGENTS.md` and the like) are neither copied nor listed: giving every client the same home rules is S11's projection (homes.md). Event: the owner's personal rules for one client sent to another vendor's model on every handover.
2. Git tracks it as a regular file (`git ls-files -s`: mode `100644` or `100755`), read from the worktree without following links. An untracked or ignored file is listed by name, not copied; a tracked link (mode `120000`) is listed as a link, not copied. Event: a checkout that links an instruction file to a file outside the repository, which ADE would otherwise copy unseen.
3. It is not a personal file: `CLAUDE.local.md` and `.qwen/QWEN.local.md` are listed by name with «личный файл, не передаётся», even when tracked. Event: the owner's private notes for one client sent to another vendor.

Owner settings that rename or exclude these files (Qwen Code's `context.fileName`, Codex's `project_doc_fallback_filenames`, Claude Code's `claudeMdExcludes` and its **Project instructions** setting) are not read. The cost of skipping them is a duplicate the incoming client also loads, or a custom file it can still open itself; reading four clients' settings to save a few kilobytes is not worth it. `@` imports inside a copied file are copied as written, not expanded. Tracked instruction files of these names in subfolders of the worktree are not copied; the main file lists their paths for the incoming agent to open when it works there.

Examples. Claude Code to Codex in a worktree with `CLAUDE.md` and `AGENTS.md`: Claude Code loaded `CLAUDE.md` only; Codex loads `AGENTS.md`, so `CLAUDE.md` is copied. Codex to Claude Code v2.1.290 in the same worktree: Codex loaded `AGENTS.md`; Claude Code loads `CLAUDE.md` instead, so `AGENTS.md` is copied. Codex to Claude Code v2.1.290 in a worktree with `AGENTS.md` only and no `CLAUDE.md` above it: Claude Code loads `AGENTS.md`, nothing is copied. The same with Claude Code v2.1.250: `AGENTS.md` is copied. Claude Code to a fresh Claude Code session (case D) copies nothing.

### 2.4 Filtering

What exists today: Git's stderr tail has the home directory written `~` and the user information of URLs replaced by `***` (core-ipc 4.4.3), and environment values are never stored or hashed (core-ipc 2.8). Nothing filters free text. The pack therefore has its own filter, applied to the parts marked "yes" in 2.1 and to the first prompt, before any cut (2.1), in the files the core writes and in what `agent.handover_pack` returns. Event: during the session the agent printed a token (`cat .env`, `gh auth token`) and the excerpt or the note repeats it; a pack for another client would send it to another vendor.

In the dialogue reader. The excerpt and the task's first message come through the shared dialogue reader (adapters.md 13), which cuts each item itself: a message at 8,000 characters, a tool result and an error at 2,000, a tool call's summary at 160 (adapters.md 13.1 rule 5; `clip` and `summarize` in `crates/ade-core/src/dialogue/mod.rs`). The pack's reads pass this filter to the reader, which applies it to each item's whole text, and to a tool call's argument before it makes the summary, before any of those cuts; the dialogue view's own reads are unchanged. An item whose text reaches ADE already cut is left out, since the filter cannot see it whole: a session record over the reader's 8 MiB bound, which the reader skips (adapters.md 13.1 rule 6), and a `Stop` report over the forwarder's 256 KiB, which gives no note (2.5). Event: a `curl -H "Authorization: Bearer ..."` call whose 160-character summary ends inside the token, which cut first would leave fewer characters than rule 4 needs, so part of the token would pass.

Antigravity's compact `transcript.jsonl` can contain fields already shortened by the CLI. For filtered reads the reader replaces displayed fields listed in `truncated_fields` with `[text cut by the client]` before filtering. It leaves tool result steps unpaired when the CLI cut the call list. This keeps a credential fragment in a shortened answer or tool result out of the pack even when the CLI cut off the delimiter the filter would need (adapters.md 13.1).

Replacements, in this order, each on the whole text of one item:

1. URL user information: `<scheme>://<user>:<password>@` becomes `<scheme>://***@`, the rule of core-ipc 4.4.3.
2. A private key block from `-----BEGIN <words> PRIVATE KEY-----` to the matching `-----END` line becomes `[private key removed by adehq]`.
3. Strings with these token prefixes become `[secret removed by adehq]`: `sk-ant-`, `sk-proj-` and `sk-` followed by at least 20 of `[A-Za-z0-9_-]`; `ghp_`, `gho_`, `ghu_`, `ghs_`, `ghr_` and `github_pat_` followed by at least 30 word characters; `glpat-`, `xoxa-`, `xoxb-`, `xoxp-`, `xoxr-`, `xoxs-`, `hf_`; `AKIA` with 16 upper-case letters or digits; `AIza` with 35 of `[0-9A-Za-z_-]`; a JWT (three dot-separated base64url groups, the first two starting `eyJ`). The list is ADE's own choice of formats common in this kind of work, not a complete one.
4. `Bearer <value>` and `Basic <value>` with a value of at least 16 characters keep the word and lose the value.
5. A name that contains `token`, `secret`, `password`, `passwd`, `api_key`, `apikey`, `api-key`, `private_key`, `access_key` or `client_secret` (any case), followed by `=`, `:` or `": "`, keeps the name and loses a value of at least 8 characters that is not a number. Event for "not a number": `input_tokens=123456789` in a usage line is not a secret.

The filter is not a guarantee. What keeps the exposure small: the excerpt leaves out tool results except failed ones (2.6), the raw transcript is not offered in case C (2.1), and in case C the owner confirms the built pack's own bytes before it goes, by default (3.2). When the confirmation is off, the preview of 4.2 is an estimate built before the stop and without the note, and the panel says so. Card S3-H2 tests every replacement and a set of ordinary lines that must come out unchanged (usage counts, commit ids, UUIDs, the word "password" in prose).

### 2.5 The outgoing agent's note

The note is the outgoing agent's own summary. The core may request it only through a qualified structured turn on the verified outgoing generation (control 7.2, adapters 6.6). The request carries the handover id and is attributed to ADE.

1. **Hold for the lifecycle stop.** For a waited stop, check idle and record the writer's last write. Acquire the hold under the writer's lock only when no input is queued, reserved, being written or unsettled and `last_write` still matches the value read at the idle check. Where the lifecycle operation checks for a draft, no unsent line may stand by control 7.1. A failed check leaves the input open and the stop waits for fresh evidence within its wait bound, or returns `not_idle`. For the account move in 1.3 and accounts.md 5.4, use that move's idle evidence and draft policy. An explicit immediate stop sets the hold at `stopping` without the check, or at the step specified in 1.3 for a move. The hold lasts until that generation ends or the operation ends without stopping it (for example, a target refusal in 1.3). While held, `terminal.input` gets `conflict` with `details.state: "handing_over"`. Emulator protocol replies to the client's own queries still pass.

   Event: the owner types during `stopping` and the process is killed before those bytes reach the prompt.

2. **Check and request the note.** The preview (4.2) reports two conditions:

   - `possible_after_wait` requires a requested note (`not_requested` if skipped), a qualified note transport (`no_note_transport`), a running generation (`not_running`) and its verified binding (`unverified`). `reason` reports the first unmet condition.
   - `eligible_now` requires `possible_after_wait` and that the structured transport can admit a separate ADE turn now (`not_idle` if the turn cannot yet be admitted). `reason_now` reports the first unmet condition. Both reasons are absent when their respective condition holds. On excerpt-only builds a note request has both flags false and both reasons `no_note_transport`.

   In `requesting_note`, recheck eligibility after the lifecycle wait or immediately for `wait_ms: 0`. Skip with the eligibility reason when it fails and build the pack with the excerpt. A note request never takes a writer hold.

   Event: the owner types or answers a client dialog while a structured note request is pending and would lose access to the prompt if the request held input.

3. **Capture the note.** Correlate admission and the final reply to the handover id, generation and vendor session. Capture the reply only when that turn finishes, within the existing submission, completion, size and redaction bounds. An approval or tool request, an interrupted turn, a timeout or a generation change ends the note attempt. Keep the excerpt when a note is missing or fails. Persist a completed note in the handover's state folder before removing that generation's files and copy it as `note.md` into the pack.

The panel shows whether the outgoing client can produce a note and that it takes another turn on that account. The pack's preview, confirmation, excerpt and mailbox behavior are independent of note availability.

### 2.6 The excerpt

When no note was received, `transcript.md` holds the end of the outgoing conversation, read through the dialogue reader of the outgoing client (adapters.md 13) from the end backward with `before` pages, until it holds the last 6 turns, 40 items or 32 KiB:

- omit correlated note turns and their replies, including partial replies. Older transcripts may contain the legacy `[adehq handover ` marker at the start of a user message. Omit that turn up to the next user message;
- user and assistant messages, each cut at 4,000 characters after filtering, labelled "User" and "Agent";
- tool calls as one line each: the tool's name and the reader's summary (adapters.md 13.1 rule 5);
- tool results are left out, except a failed one, cut at 500 characters after filtering;
- errors, cut at 500 characters after filtering;
- a compaction and the client's summary are left out: the record still holds what came before it;
- when the last turn did not end before the stop, the line "The stop interrupted this turn here."

Event: an interrupted note leaves a partial reply that would appear to the incoming agent as part of the owner's conversation.

The excerpt is `unavailable` with the reader's reason (`session_pending`, `session_unverified`, `unsupported_client`, `file_missing`, `file_unreadable`, adapters.md 13.2). Qwen Code and Antigravity use their verified session files. Codex handover support follows S3-H7. A pack without a note or an excerpt still carries the task, the worktree and the rest, and the main file says what is missing.

## 3. The flow

### 3.1 Request and locking

`agent.relaunch` (`op_id`) as in adapters.md 8, with `session: "new"` and `handover` (`AdapterHandoverRequest`, 4.1). Today `relaunch_role` holds the project's role lock (`project_role_operations` in `crates/ade-core/src/pty/lifecycle/roles.rs`) for the whole operation. A handover holds it only for admission, for each step's store transaction, and for the spawn fence of `starting` (3.2), so operations on other roles of the project run while it waits. Event: the owner replaces the PM's agent and, during the minutes of its note, restarts the lead.

While a handover is unfinished (any phase but `done`, `failed` and `cancelled`):

- `agent.relaunch`, `agent.start` and `account.move` for the role get `conflict` with `details.state: "handing_over"`.
- `agent.stop` and `role.remove` for the role mark the handover, as they mark a move (accounts.md 5.4): the step in progress finishes, the handover then ends `failed` with `interrupted`, starts nothing, and the role request goes on with whatever generation exists at that point. In `confirming`, where nothing runs, the mark ends it at once.
- `project.remove` counts the role's tab as a live terminal and refuses with `project_has_live_terminals`, and `worktree.remove` counts it as a holder of its worktree and refuses with `worktree_has_holders` (core-ipc 16.6). Event: the owner removes the project from the phone while the pack is built and the tab is `exited`, which today's guard, live terminals only, would allow, and the spawn would then start an agent in a removed project.

### 3.2 Steps

Before admission the core runs the checks of 1.1 and the ignore check of 2.2, and plans the launch of the new agent. The checks include the account's folder and sign-in, the client's program and the gates of accounts.md 4.4. Questions to programs share one 15 s budget and run outside the project's role lock and repository turn. Shorter probe bounds still apply. The core observes the role before asking and checks the role, generation, any later Stop, the account, gates and worktree again under the lock. An intervening Stop prevents admission. An expired budget returns a retryable `timeout` with `what: "answer"`, `reason: "handover_program_unanswered"` and the client that was being asked. The outgoing agent stays as it was. The account has to be the one the handover names, and an OpenCode model has to be named where the core itself finds it, since the role's own server ends with the agent (adapters.md 6.8). A missing Claude Code package for Dialogue is fetched before the project lock. Admission records the relaunch receipt and `role_handovers` row (core-ipc 16.4) together in `waiting_idle`, then creates the pack and state folders with the owner's text in the state folder. The operation's progress names the step.

An immediate start rechecks the admitted account and launcher before spawning. A later confirmation checks them for that confirmation, with its own question budget. When an automatic recovery handover exhausts its question budget, it waits a minute before asking again, then five minutes between asks. After half an hour, the person receives one notice for the program across agents waiting for it.

| Step | What happens |
| --- | --- |
| `waiting_idle` | Only when the outgoing generation runs. With `wait_ms` above 0: wait for confirmed idle as `agent.relaunch` does; none in time ends the operation `not_idle` (admitted, core-ipc 13.3) and the handover `failed` with `not_idle`, with the outgoing agent still running, the pack folder and the state folder deleted and nothing else changed. With `wait_ms` 0 there is no wait: the owner chose «Остановить и применить». |
| `requesting_note` | Check `eligible_now` and request or skip the note as in 2.5 rule 2. On excerpt-only builds this step records `skipped` with `no_note_transport` for a requested note and passes at once. |
| `stopping` | For a live generation, take the lifecycle input hold of 2.5 rule 1, using the checked path after a wait or the unchecked path for an explicit immediate stop. Then run the close procedure of core-ipc 4.5.9 steps 1-3 without closing the tab, as `agent.relaunch` stops today, with the survivor evidence of 4.5.10. A stop that timed out (`Wedged`) ends the handover `failed` with `timeout` (`what: "stop"`): nothing is started. Event: the old agent still runs and the new one would edit the same files. Survivors `possible` do not stop the handover: the new session needs no lease of the old one (I4), as `session: "new"` needs none today. |
| `building` | The core drains the outgoing generation's usage reader (adapters.md 7 rule 3), then builds the pack of section 2 into its folder, bounded by `handover_build_ms` (config, default 30,000). A part that fails is `unavailable` with its reason and the build goes on. A folder that cannot be written, or a build past its bound, ends the handover `failed` with `internal` or `timeout` (`what: "build"`): nothing is started. The step ends by computing `pack_sha256` (4.4) from the bytes it wrote. A rebuild (4.3) runs this step again from the same sources, with the note and the owner's text from the state folder: it empties the pack folder first, without following links, and ends in `confirming` with the new digest. |
| `confirming` | Only when the handover's `confirm` is true (1.1). The relaunch operation succeeds here with the handover in `confirming` (4.1), the tab `exited` and nothing running. The owner reads the pack as one snapshot with its digest (`agent.handover_pack` with `handover_id`, 4.2) and answers with `agent.handover_confirm` (4.3): start, rebuild or cancel. There is no time bound and the step survives a restart of the core: nothing runs and nothing is spent while it waits. |
| `starting` | The step's first transaction writes `phase: starting` with `to_generation` empty: the relaunch's own step transaction when there is no confirmation, or the admission of `agent.handover_confirm` with `start` (4.3), which also records that operation's receipt and links it to the row. Then, under the project's role lock, which the spawn then holds, as in accounts.md 5.4 `starting`: the core reads the close mark, and checks again that the role is live, that its tab's current generation is still the outgoing one with its tab `exited`, that the worktree row is `ready` and the role's cwd resolves to the same canonical path (as `relaunch_role` checks today), and, after `confirming`, that the pack's files still give the confirmed `pack_sha256`. A close mark ends the handover `failed` with `interrupted`, and any other failed check with `conflict`, spawning nothing. The one exception is a changed pack after `confirming`: the core releases the lock and rebuilds the pack (`building` again, under the confirmation's receipt) and returns the handover to `confirming` with the new digest, and the confirmation fails `conflict` with `details.reason: "pack_changed"` and that digest (admitted), so the owner reads the rebuilt pack and confirms again (4.3). Then generation n+1 starts in the same tab by the relaunch's spawn path (adapters.md 2.1, core-ipc 4.5.3: admission with a `spawning` generation, spawn, record), with the target client, model, effort and account, `session: "new"`, the first prompt of 2.2 and no other change to the launch. The admission transaction of n+1 also writes `to_generation` on the handover row. The launch's own refusals (`client_not_installed`, `no_account`, `account_unusable` with the gates of accounts.md 4.4) and `spawn_failed` end the handover `failed` with that error: nothing is running and the tab is `exited`. |
| `done` | The record transaction of the spawn (core-ipc 4.5.3 step 6) is also the handover's `done`: the generation's process identity and tree record, the role's `client`, `model`, `effort`, and, when the request named an `account_id`, the role's saved account for that client (`role_accounts`, as adapters.md 8 says; in a project with an account plan the rules of accounts.md 3.4 say whose choice it is, and a replacement by the plan that waited for its person is weighed again for the same account before it starts), the new binding (adapters.md 5.1; the outgoing session moves to the history, I5), `phase: done`, and the operation's success. Before this transaction the role keeps its old preferences and binding. Event: a failed spawn of Codex leaves the role on Claude Code, so «Продолжить» resumes the old session. |

An `agent.stop` that the project's role lock holds back until after the spawn's record finds generation n+1 running and stops it as any stop does: the handover is `done`, and the stop is the owner's next act. Event: the owner presses stop on the phone while the desktop's confirmation starts the new agent; either the mark is read before the spawn and nothing starts, or the spawn is recorded first and the stop ends it.

After `done` the panel shows «Новый агент принял передачу» when the incoming generation's binding is verified (adapters.md 5.3 `Confirmed`); this is display only, and a Codex target, which has no binding yet, never shows it.

### 3.3 Failures and recovery

| Event | Step | Outcome | Tab and role after |
| --- | --- | --- | --- |
| no confirmed idle within `wait_ms`, or the writer check cannot take the hold within that bound | `waiting_idle` or `stopping` before the hold | `not_idle`, pack and state folders deleted | the outgoing generation runs |
| the request is not submitted, times out, meets a tool request, a `StopFailure`, a final reply without the marker, a truncated report or an empty reply | `requesting_note` | the note `failed` with its reason; the flow goes on with the excerpt | as the flow ends |
| the outgoing process exits during the note | `requesting_note` | note `failed` (`exited`); the flow goes on with `stopping`, which finds the generation ended | as the flow ends |
| `agent.stop` or `role.remove` for the role | any step before the spawn | the handover `failed` with `interrupted`; nothing is started after it | `exited` or removed; old binding and preferences |
| a stop that timed out | `stopping` | `failed`, `timeout` (`what: "stop"`) | `exited`; old binding and preferences |
| the pack cannot be written, or the build passes its bound | `building` | `failed`, `internal` or `timeout` (`what: "build"`); the pack folder and the state folder are deleted | `exited`; old binding; Resume available under 5.1 |
| the owner cancels | `confirming` | `cancelled`; the pack folder and the state folder are deleted | `exited`; old binding and preferences; «Продолжить» offered |
| a pack file changed after the owner's read | `starting` | the pack is rebuilt and the handover is back in `confirming`; the confirmation fails `pack_changed` with the new digest | `exited`; old binding and preferences; the owner reads the pack again |
| a check before the spawn fails, the launch is refused or the spawn fails | `starting` | `failed` with that error; the pack folder and the state folder are deleted | `exited`; old binding and preferences |

Start-up. Step 4 of core-ipc 1.7 finds and kills the survivors of every generation as usual, but leaves the end of a generation that an unfinished handover names (its outgoing generation while it runs, and `to_generation`) to that handover. Step 6 then settles each row not `done`, `failed` or `cancelled`, before the other operations of core-ipc 4.6, in one transaction: the generation's end with the evidence step 4 found, the tab's state, the handover row and the running receipt linked to it (the relaunch's `op_id`, or `confirm_op_id` while a confirmation runs). The pack folder and the state folder are deleted after that transaction.

| Row at the crash | What the store holds | Settled as |
| --- | --- | --- |
| `waiting_idle`, `requesting_note`, `stopping` | the outgoing generation, still open unless `stopping` had ended it; the relaunch's receipt running | the outgoing generation, if still open, ends with `core_crash` (or `reboot`, core-ipc 1.6) and the tab is `lost`, else the tab stays `exited`; handover `failed` with `interrupted`; the relaunch fails `interrupted` with the row's phase; old binding |
| `building` | the outgoing generation ended; the relaunch's receipt running, or a rebuild's | handover `failed` with `interrupted`; that receipt fails `interrupted` with `phase: "building"`; old binding |
| `confirming` | the relaunch already succeeded; no receipt running and no generation | kept as it is: the owner still answers it |
| `starting`, `to_generation` empty | no generation n+1; the relaunch's receipt running, or the confirmation's | handover `failed` with `interrupted`; that receipt fails `interrupted` with `phase: "starting"`; old binding. Event: the core stops between the owner's confirmation and the spawn, and a retry of the confirmation with the same `op_id` must get this outcome, not `op_in_progress` |
| `starting`, `to_generation` set | generation n+1 in `spawning`: admitted and never recorded, whether or not its process started | generation n+1 ends with `core_crash` under the rule of core-ipc 4.6 for an unrecorded spawn: its survivors follow the unrecorded-launch rule of 4.5.10 (`possible` unless its unit kind proves the launch ended), and the tab is `lost`; handover `failed` with `interrupted`; the running receipt fails `interrupted` with `phase: "spawning"`; old binding and preferences |

A spawn that was recorded is `done`, since the record and `done` are one transaction; nothing is left to settle. Recovery never starts an agent by itself, as adapters.md 10 says for every role. A failed handover leaves the old session resumable whenever 5.1 and I4 allow it, and the owner may start the handover again; a second attempt after the stop finds no running generation, so it carries the excerpt in place of a note, without the earlier note turn (2.6). The note of an interrupted attempt is still in the outgoing session's last turn, visible in its dialogue.

### 3.4 After the handover: the outgoing session

- Cases C and D: the outgoing session stays in its client's home, unchanged apart from the note turn when one was requested. Its id is in the role's history (adapters.md 5.1, I5). Returning to it in the same tab is card S2-11 (adapters.md 11), which this contract does not change; until it lands, the role's history shows the session with its client and account.
- Cases A and B: one session continues, so nothing is left behind; case B's source home keeps the carried history as accounts.md 5.5 says.
- Usage of both generations is counted as before (adapters.md 7): the note turn under the outgoing generation and account, everything after under the incoming one.

## 4. Wire and store

The definitions below go into `contracts/core-ipc/common.schema.json` with card S3-H1, with conformance examples and Rust types; the UI's wire types are regenerated then.

### 4.1 `agent.relaunch` additions

`adapter_relaunch_args` gains `handover` (`AdapterHandoverRequest`):

```json
{
  "note": "request",
  "owner_note": "Finish the migration first; the release waits on it.",
  "note_timeout_ms": 300000,
  "confirm": true
}
```

- `note`: `"request"` (default) or `"skip"`.
- `owner_note`: optional, 1 to 4,000 characters. Like `AdapterPrompt`, it is never stored in the store: it is written into the pack and the handover's state folder (2.2), and the row keeps `owner_note_set: true`. The operation's argument hash (core-ipc 2.8) covers it as it covers a prompt.
- `note_timeout_ms`: optional, 60,000 to 900,000, default 300,000.
- `confirm`: optional boolean; absent means the setting `handover_confirm` (1.1): true for another client with `other_client`, always true with `always`, always false with `never`.
- The target's account, when the relaunch names none: the source's account to continue a session of the same client; none for the same client in the sandbox, whose replay runs without an account, so the replacement launches as the replay does; otherwise the launch order of accounts.md 3.1.

`adapter_relaunch_result` gains `handover` (`AdapterHandover`) when the request had one, and `move` (`AccountMove`) in case B (1.3). A relaunch that ends at `confirming` succeeds with `handover.phase: "confirming"` and the role's tab `exited`.

### 4.2 `agent.handover_pack`

Class read, target role, no `op_id`, feature `agents`. Two forms, exactly one of `target` and `handover_id`:

- `{role_id, target: {client?, account_id?, model?, effort?, session: "new" | "resume"}, text?: boolean}` builds, in memory, the pack the target would get now, and answers what the panel needs before the owner starts:
  - `estimate: true`: the pack is built before the stop and without a note, from the state at this moment.
  - `resume`: `{available: boolean, via: "relaunch" | "move" | null, reasons: string[], checked: string[], deferred: string[]}`. `reasons` is empty when available; otherwise it holds Resume's reasons (`pending`, `unverified`, `missing`, `lease_held`, `other_client`), the move's refusals before admission (`not_found`, `client_mismatch`, `same_account`, `plain_home`, `client_not_yet`, `move_in_progress`, `history_conflict`, `one_account`), and, for case B, the refusals that stored state decides (below). `checked` names the checks the preview decided; `deferred` names those only the move's admission can decide.
  - `note`: `{possible_after_wait: boolean, eligible_now: boolean, reason?, reason_now?}`. The flags and their respective reasons follow 2.5 rule 2. An excerpt-only build previews a requested note with both flags false and both reasons `no_note_transport`.
  - `confirm_default`: the default of `handover.confirm` for this target.
  - `parts` (`AdapterHandoverPart[]`) and, with `text: true`, `files` (`[{name, text}]`, filtered, at most 192 KiB) for `session: "new"`. With `session: "resume"` the answer has no parts and no files, since cases A and B carry no pack.
  - It writes nothing, not even `.adehq/.gitignore`. Bounded by 10 s; Git and reader failures appear as `unavailable` parts. The panel calls it when it opens and when the target changes, at most once per 500 ms.

  For case B the preview runs the target rule of accounts.md 5.3 and the gates of accounts.md 4.4 on stored state, with each client's own rules, and refuses only what stored state decides:

  - a hold on the account (`account_held`, pick.md), for every client;
  - check 1 with the stored home and sign-in (`home`, `signed_out`) and check 2 (`left_on_limit`), for every client; a departure whose reset is ahead refuses here only where a current answer of the account's own shows no room, and with no current answer it is deferred (`reading_now`), since the press asks the account (accounts.md 5.3);
  - check 4: for Claude Code the stored kind and overage (`metered`), while the sign-in the client would report is deferred (`sign_in_reported`); for Qwen Code the whole check, which accounts.md 5.3 decides from stored state;
  - check 3: for Qwen Code by its own rule in accounts.md 5.3, so a stored `qwen_quota_error` reading is full whatever its age unless a reset time in it has passed, when it is room, and no reading is room; for Claude Code the stored reading under the move's freshness (`refresh_verdict` with `limit_fresh_ms`), where `room` passes, `full` refuses (`reading_full`), and `unknown` (a reading that is old, past its reset, or missing) is deferred (`reading_now`), since the admission takes a reading then;
  - the gates of accounts.md 4.4 from the stored reading: `at` refuses (`ceiling_reached`, `share_reached`), and `unknown` is deferred (`gate_read`), since a start reads once more for an unknown gate.

  `checked` holds `target`, `home`, `sign_in`, `left_on_limit`, `metered`, `reading` and `gates` for what was decided, and `deferred` holds `sign_in_reported`, `reading_now` and `gate_read`. The move's admission after the wait runs the whole rule again with a reading taken then (1.3 step 4), and the panel says that the check is repeated. Event: a Qwen Code account whose recorded quota error has since reset, which the move's admission would take, shown as unavailable and replaced by a fresh session.

- `{role_id, handover_id, text?: boolean}` reads a pack the core built, in one pass over its folder. The core lists the folder without following links, reads each file once, up to 32 KiB per file and 192 KiB in all, and computes `pack_sha256` by the rule of 4.4 from the bytes of that pass. The answer holds the row's `parts`, that digest, and with `text: true` the same bytes as `files`. `changed` is true when the digest differs from the row's, when the folder holds anything besides regular files and the `instructions` folder, or when a file or the total passes its bound, where the pass stops. A changed pack can be read, and the panel offers a rebuild in place of the start (4.3, 5.3). This read is what the confirmation shows. A pack no longer kept answers `parts` with `pack_kept: false` and no files.

Event behind the preview: before choosing, the owner can see roughly what a replacement carries and whether continuing is possible. Event behind the `handover_id` form: in case C the owner confirms the bytes that will go, and the digest they confirm is the one of the bytes they read.

### 4.3 `agent.handover_confirm`

Class write, target role, `op_id`, feature `agents`. `{role_id, handover_id, action: "start" | "rebuild" | "cancel", pack_sha256?}` returns `{role, handover}`. `pack_sha256` is required with `start` and is the digest of the snapshot the owner read (4.2).

- Only for a handover in `confirming` (`conflict` with `details.reason: "not_confirming"` otherwise, not admitted).
- `start`. Before admission `pack_sha256` must equal the row's; otherwise the answer is `conflict` with `details.reason: "pack_changed"` and the row's digest, not admitted: the owner read an older build or a pack changed on disk, and the panel reads the pack again, which offers a rebuild for a changed one. Admission is one transaction: the receipt, the row's `confirm_op_id` and `phase: starting` with `to_generation` empty. Then `starting` and `done` of 3.2 run under this receipt. At the spawn fence the files on disk must still give that digest; otherwise the core rebuilds the pack (`building` under this receipt), returns the handover to `confirming` with the new digest, and the operation fails `conflict` with `details.reason: "pack_changed"` and the new digest (admitted). The owner reads the rebuilt pack and starts it with a new `op_id`. Event: a file of the pack changed after the owner read it, so the new agent would read bytes the owner did not see.
- `rebuild`. Admission is one transaction: the receipt, `confirm_op_id` and `phase: building`. The core builds the pack again (3.2), and the transaction that ends the operation returns the handover to `confirming` with the new digest. The panel offers it when the read reports `changed` (4.2). Event: `git clean -fdx` in the worktree deleted the ignored pack while it waited (2.2).
- `cancel` ends the handover `cancelled` in one transaction with the receipt and `confirm_op_id`, then deletes its pack folder and state folder; the tab stays `exited` with the old binding.
- It starts nothing else: the target, the first prompt and the launch are the stored relaunch request's. Its errors are those of `building` and `starting` (3.2).

### 4.4 Types

`AdapterHandover`:

```json
{
  "id": "<UUIDv7>",
  "kind": "other_client",
  "phase": "requesting_note",
  "phase_started_at": 1765451160000,
  "deadline_at": 1765451460000,
  "input_held": false,
  "confirm": true,
  "from": {
    "generation": 7,
    "client": "claude_code",
    "model": "opus",
    "effort": "high",
    "account_id": "<UUIDv7>",
    "session_id": "<id>"
  },
  "to": {
    "generation": null,
    "client": "codex",
    "model": "gpt-5.5",
    "effort": null,
    "account_id": "<UUIDv7>"
  },
  "note": { "state": "pending", "reason": null, "bytes": null },
  "parts": [],
  "pack_sha256": null,
  "pack_bytes": null,
  "pack_kept": false,
  "failure": null,
  "running": "outgoing",
  "created_at": 1765451100000,
  "ended_at": null
}
```

- `kind`: `other_client` (case C) or `fresh_session` (case D).
- `phase`: `waiting_idle`, `requesting_note`, `stopping`, `building`, `confirming`, `starting`, `done`, `failed`, `cancelled`. `phase_started_at` is when it began; `deadline_at` is when its bound ends (`waiting_idle`: the wait; `requesting_note`: the note's timeout; `stopping`: the stop's grace; `building`: `handover_build_ms`), and null in `confirming` and once ended.
- `input_held`: the lifecycle stop's input hold is set.
- `to.profile`: the request's patch over the role's saved profile (control.md 4.1), absent when the request left it alone. The pack confirmation puts it over `AdapterRole.profile` to show the answer language and the permission the new launch will have, after a reload too. A value that stays at the client's default and that the request did not change has no line there, for the language and the permission alike.
- `note.state`: `pending`, `received`, `skipped`, `failed`. `note.reason`: `not_requested`, `no_note_transport`, `not_running`, `unverified`, `client_cannot_confirm_idle`, `not_idle`, `draft_possible`, `not_submitted`, `tool_requested`, `error`, `exited`, `no_marker`, `too_long`, `empty`, `timeout`, `not_kept`. Retain the legacy reasons for existing records.
- `pack_sha256`: after `building`, the SHA-256 of the pack's files in name order, each as its relative name, a NUL byte, its length in decimal, a NUL byte and its bytes, computed from the bytes the build wrote; `pack_bytes`: their total size. A read (4.2) and the spawn fence (3.2) compute it the same way from the bytes they read.
- `failure`: `{code, phase, what?, reason?, message?}`: the error code (`interrupted` for a close or a restart), the phase it ended in, and `what` for a timeout. `reason` is the reason code of the same error's details: `platform_code`, else `what`, else `reason`, and only a value that is a code (`^[a-z][a-z0-9_]{0,63}$`). `message` is the core's own message, at most 200 characters; it never holds settings, keys or the answer of a library or a client, and it is left out when it names a path. The rest of `details` is not kept. A record from before the two fields has neither and is shown without them; a build from before them reads a record that has them and ignores both.
- `running`: what runs once the handover has ended or while it waits: `outgoing` (before the stop, and after any failure that left the outgoing generation running), `none` (stopped, nothing started), `incoming` (after `done`).

`AdapterHandoverPart`: `{kind, state, file, bytes, source?, reason?, detail?}`. `kind` is one of the part names of 2.1; `state` is `included`, `cut`, `empty` or `unavailable`; `file` is the pack file that holds it; `source` for `task` is `task_record`, `role_brief`, `previous_pack` or `first_message`; `reason` for `unavailable` is the reader's reason (2.6), `no_mailbox`, `git_failed`, `timeout` or `unreadable`. `detail`, by kind, holds what the panel shows without reading prose:

| `kind` | `detail` |
| --- | --- |
| `task` | `{title?, task_id?}` |
| `worktree` | `{branch?, upstream?, ahead?, behind?, default_branch, ahead_of_default, behind_default, commits_listed, commits_more, operation?, staged, unstaged, conflicted, untracked, diff: {files, insertions, deletions}}` |
| `instructions` | `{files: [{path, state, reason?, bytes?}]}`: `state` is `copied`, `cut` or `listed`; `reason` for a listed file is `personal`, `untracked`, `ignored`, `link`, `outside_repository`, `subfolder` or `over_limit` |
| `transcript` | `{turns, items, tool_results_left_out}` |
| `messages` | `{open, included}` |
| `sessions` | `{earlier, transcript_path: boolean}` |
| `owner_note` | `{chars}` |

Wire as built (card S3-H1, `common.schema.json`). Times are the wire's RFC 3339 strings with milliseconds (`Timestamp`), not the numbers of the example above. `AdapterHandoverPart` is one definition per kind, so `detail` has the shape of its `kind` and `header`, `role` and `note` have none; `source` exists on `task` only and `reason` exactly when the part is `unavailable`; `file` is the pack file that holds the part, the `instructions` folder for `instructions`. `agent.handover_pack` takes one of two argument shapes (`target` or `handover_id`) and answers one of three, each its own schema definition so the generated types tell them apart. `agent.handover_confirm` has one argument shape for `start`, which requires `pack_sha256`, and one for `rebuild` and `cancel`. The preview has `estimate: true`, `resume`, `note`, `confirm_default`, `parts` and, with `text`, `files`. The read has `handover_id`, `pack_sha256`, `changed`, `pack_kept`, `parts` and, with `text`, `files`; a pack no longer kept has `pack_kept: false`, `pack_sha256: null`, `changed: false` and no `files` key, and a kept pack always has its digest. A `conflict` with `reason: "pack_changed"` always carries `pack_sha256`. The store's view of a role's handover (`role.list`, `role.updated`) has `input_held: false` and a `running` read from the row: `outgoing` before the stop and after a `not_idle` failure, `incoming` after `done`, `none` otherwise; the live values come with S3-H3.

`AdapterRole` gains `handover`: the role's newest `AdapterHandover`, present once the role has had one. Its changes publish `role.updated` (adapters.md 8), coalesced as state changes are. A view that connects during a handover reads its phase, deadline, hold and failure from `role.list`, with nothing to guess.

### 4.5 Errors and conflicts

No new error code. Added reasons and states:

- `invalid_argument` with `details.reason`: `handover_with_resume`, `prompt_with_handover` (1.1);
- `conflict` with `details.state: "handing_over"`: `terminal.input` while the lifecycle hold is set (2.5 rule 1), and other role operations for the role while a handover is unfinished (3.1);
- `conflict` with `details.reason`: `pack_not_ignored` (2.2, not admitted), `not_confirming` and `pack_changed` (4.3);
- `project_has_live_terminals` and `worktree_has_holders` name a role tab whose handover is unfinished (3.1);
- case B fails with the move's codes (accounts.md 6.4); `details.move_id` only once a move row exists, and `details.outcome` and `details.lost` only when the move recorded an outcome (1.3).

### 4.6 Store

One migration step, after the newest schema version on `main` when card S3-H1 starts; core-ipc 16.4 gives the SQL. A table `role_handovers` keeps the fields of `AdapterHandover` with the request (target client, model, effort, account, note mode, `confirm`, `owner_note_set`, never the owner's text), the `op_id` of the relaunch and of the confirmation, the pack folder's path, and a unique index that allows one unfinished handover per role. The roles table keeps `first_prompt` after the first start (projects.md 9, amended).

## 5. UI

Screens without a design are designed in code (AGENTS.md); this section fixes what they show, not how they look. The panel follows the pattern of the role tab's restart and move forms (`ui/src/core/RoleTabHeader.tsx`: a form under the header, the app's `Dropdown`), not a modal. Every line below is derived from the structured fields of section 4; the UI parses no prose.

### 5.1 The «Заменить агента» panel

The role tab's menu has one item, «Заменить агента…», in place of today's «Параметры перезапуска» and the unavailable «Заменить агент». «Новый сеанс» stays as the fresh start without context, and «Перенести на другой аккаунт» stays as the move form for a session at a limit. The single-agent page (adapters.md 9) opens the same panel. The team concept's agent page (`ui/src/team/AgentView.tsx`) has its own «Заменить агента» confirmation with a client and model choice, which changes only the concept's demo copy (`ui/src/team/session.ts`); when the team view is connected to the core, its replace action opens this panel instead. S3-H5 does not connect the concept.

| Field | Content | Default |
| --- | --- | --- |
| «Клиент» | the clients, each with its mark; the current one marked «сейчас». Another one is unavailable, with its reason, only when it is not installed or none of its accounts can start: after a refusal of the launch order (accounts.md 3.1), which names one account and never the next, the panel asks `account.resolve` for each of the client's other accounts by id. In a project with a plan a client at its limits can be picked: the plan says that itself, with the time | the current client |
| «Аккаунт» | the chosen client's accounts, each with its limit line as the move form shows it | the current account for the current client; for another client its saved account, else the launch order (accounts.md 3.1), shown as «По умолчанию · <account>». When that order gives no account and the project has no plan, the only account that can start is chosen and named, but only a `subscription` with `overage: none` (accounts.md 1.4): one that can cost money, or one of several, is for the person to choose, and until then the field says «Выберите аккаунт» and «Заменить» waits |
| «Модель», «Усилие» | as in today's restart form (adapters.md 4.3) | the role's current values for the current client, empty for another |
| «Контекст» | «Продолжить этот сеанс» (cases A and B; shown only for the current client) and «Новый сеанс с передачей контекста» (cases C and D) | continue when `resume.available`, else the new session; when continuing is unavailable its option stays visible, disabled, with the reasons from 4.2 in words |
| «Когда» | «Дождаться паузы» (up to 10 minutes) and «Остановить и применить сейчас» | wait when the client has confirmed idle (Claude Code); otherwise «Остановить и применить сейчас» is the only choice, with the line «Текущий шаг агента прервётся» |
| «Записка агента» | a checkbox «Попросить агента написать записку перед остановкой», only with the new session | With «Дождаться паузы», enable and select it when `note.possible_after_wait` is true. Otherwise disable it and explain `note.reason`. With «сейчас», use `note.eligible_now` and `note.reason_now` the same way. On excerpt-only builds either choice disables the checkbox and explains that a note transport is unavailable. |
| «Показать перед запуском, что получит новый агент» | a checkbox, only with the new session | `confirm_default` (on for another client) |
| «Что передать дополнительно» | a text area, up to 4,000 characters | empty |
| «Что получит новый агент» | 5.2 |  |
| Buttons | «Заменить» and «Отмена»; «Заменить» is unavailable with its reason while another operation of the role runs. It is also unavailable while the project's plan has no account that can start: the core waits for no reset here, so the reason stands under the button with the time, when the core gives one. The panel asks the plan again when an account changes and once a minute, and the button comes on by itself; a press that began before that starts nothing. A refusal of the press stands above them while the panel is open, and the page behind it does not repeat it. It speaks of a replacement, not of a restart. While it offers a start by the plan, that button is the bright one and «Заменить» is an ordinary one |  |

Lines under «Контекст», by case:

- A with another model on Claude Code: «Первый ответ на новой модели перечитает весь разговор без кэша»;
- A on Qwen Code or Antigravity until the first resumed response confirms the requested model for that client (1.2): «Смена модели при продолжении сеанса для <клиент> не проверена»;
- B: «Сеанс переедет на другой аккаунт, как при переносе»; when the preview found a refusal, its reason; otherwise «Аккаунт проверен по сохранённым данным, проверка повторится перед переносом»;
- C: «Сеанс другого клиента продолжить нельзя: новый агент получит контекст файлом»;
- the note: «Займёт один ответ агента на текущем аккаунте, до 5 минут»;
- a pack with no task, no note and no excerpt (2.1): «Новый агент получит только ветку и инструкции: задачи и истории разговора нет. Опишите задачу в поле ниже.»

### 5.2 What it shows about the pack

The list comes from `agent.handover_pack` (4.2) for the chosen target, marked «примерно: собрано до остановки и без записки». One row per part, from its `state`, `source` and `detail`:

- «Задача» with its source («из задачи роли», «из описания роли», «из прошлой передачи», «из первого сообщения сеанса») and its title, or «не найдена: новый агент спросит вас»;
- «Состояние ветки»: branch, commits ahead of the default branch, staged, unstaged, conflicted and untracked counts, an operation in progress;
- «Записка агента»: «будет запрошена», or why not; with no note, «Конец разговора: N ходов»;
- «Инструкции проекта»: each file with what happens to it (copied, cut, or listed with «личный файл, не передаётся», «вне репозитория», «ссылка», «не в Git»);
- «Сообщения роли»: the count, or «почты ролей пока нет»;
- «Прежние сеансы»: the count.

«Показать» opens the estimated pack's text read-only, in monospace. Cases A and B show no pack: the line «Контекст остаётся в сеансе» replaces the list.

### 5.3 Progress, confirmation and result

While the handover runs, the tab header shows its step, from `phase`, `phase_started_at` and `deadline_at`:

- «Ждём паузы агента… осталось 7:12»;
- «Агент пишет записку… 0:42 из 5:00»;
- «Останавливаем агента…», «Собираем контекст…», «Запускаем <клиент>…».

The terminal shows «Идёт передача: ввод временно закрыт» while `input_held` is true.

In `confirming` the header shows «Собрано, что получит новый агент: <size>. Проверьте перед запуском <клиент>.» with «Проверить и запустить». It opens the pack's files exactly as written (4.2, `handover_id`), with the line «Уйдёт в <vendor> вместе с первым сообщением нового агента» for another client, and two buttons, «Запустить <клиент>» and «Отменить передачу». When the read reports `changed`, the files stay readable, «Запустить <клиент>» is replaced by «Собрать заново», and the line reads «Файлы изменились после сборки. Соберите их заново и проверьте ещё раз.» After a `pack_changed` failure of «Запустить», the view reads the rebuilt pack and shows «Файлы изменились, ADE собрал их заново. Проверьте ещё раз.» A view that connects later shows the same, since the step survives restarts. «Отменить передачу» leaves the agent stopped and offers «Продолжить» for the old session.

After `done` the header keeps, until dismissed, «Передано: <parts> (<size>)», with «Что передано», which opens the kept pack (4.2), and a reason when the note was skipped or failed («Записки нет: агент не прислал её за 5 минут, передан конец разговора»). The line names up to three of the carried parts in the order of 5.2, then «и ещё <n>»: «Передано: задача, состояние ветки, конец разговора и ещё 3 (18 КБ)». A failure shows the failed phase from `failure.phase` and its reason in words, and what runs now from `running`: after `not_idle`, «Агент не освободился за 10 минут и продолжает работать. Ничего не изменено.»; after a failure with `running: none`, «Агент остановлен, новый не запущен» and «Продолжить» when the old session can be resumed; after any other failure with `running: outgoing`, «Прежний агент продолжает работать.». Between the two stands the text of `failure.reason` when the interface has one, the same as at a refused start, and under them the codes: the error's and the reason's. `failure.message` stands between the two when the interface has no text for the reason, or when one reason stands for several causes (`sandbox_setup_failed`, `sandbox_linked_worktree_required`). A replacement or a confirmation the core refuses before admission shows the same text, the same line of codes and, when the core's own state says it, what runs.

### 5.4 Phone and desktop

- Phone (390 px): the panel spans the width under the header; fields stacked in the order of 5.1; «Заменить» and «Отмена» in a bar fixed to the bottom of the panel; «Показать» and «Проверить и запустить» open the pack as their own screen with «Назад», and the confirmation's buttons sit in a bar fixed to its bottom. The progress line wraps to two lines at most.
- Desktop (1440 px): the panel under the header, at most 64 rem wide, in two columns: the fields on the left and «Что получит новый агент» on the right; «Показать» opens the text below the list, at most half the window's height, with its own scroll; the confirmation opens the same way under the header.
- Both: every control reachable by keyboard with visible focus; every unavailable option says why; the same panel in the window and in the phone's browser (core-ipc 13.1: paired devices negotiate `agents`).

## 6. Cards

Sizes are my estimate of the change, tests included. Each card's acceptance uses only what it and the cards it needs provide. Order: S3-H1, then S3-H2, then S3-H3, then S3-H4 and S3-H6 in parallel, then S3-H5; S3-H7 after S2-5. Every card adds tests, fixtures or browser specs, which are protected paths (AGENTS.md), so each card's task names the test files and `ui/e2e/` specs it changes.

| # | Card | Size | Needs | Acceptance |
| --- | --- | --- | --- | --- |
| S3-H1 | Wire and store: `AdapterHandoverRequest`, `AdapterHandover`, `AdapterHandoverPart` with its `detail` per kind, the additions to `adapter_relaunch_args`, `adapter_relaunch_result` and `AdapterRole`, `agent.handover_pack` with `changed` and `agent.handover_confirm` with its three actions, with their args and results, conformance examples, Rust types, the regenerated UI wire types, the `role_handovers` migration and the kept `first_prompt` (core-ipc 16.4, 16.6), the refusals of 1.1. Names `crates/ade-core/tests/conformance.rs` and the wire request files it changes. | 500-700 | this contract | schemas and examples validate, with a typed round trip; migration from a populated store at the version before it; `handover` with `resume` and `handover` with `prompt` are refused before admission; store tests write a row in each phase and read it back, and the owner's note never reaches any column; `first_prompt` stays after a role's first start and goes with `role.remove` |
| S3-H2 | Pack builder and preview: the parts of 2.1 with their sources and limits, filtering before cutting, the filter passed into the dialogue reader before its own cuts (2.4), the files and folder of 2.2 with `.adehq/.gitignore`, the ignore check and the retention of three per role, the instruction selection of 2.3, the filter of 2.4, the excerpt of 2.6, the Git part by core-ipc 4.4.3, `pack_sha256`, and `agent.handover_pack` in both forms. | 1,100-1,400 | S3-H1 | each part at its limit is cut with the marker; every file under 32 KiB and the pack under 192 KiB; the filter replaces each kind of 2.4 and leaves the ordinary set unchanged; synthetic secret-like strings placed in an ordinary message, a failed tool result and a cut boundary of the recorded Claude transcript `crates/ade-core/tests/fixtures/claude/recorded-dialogue.jsonl` come out replaced in the preview's text, the written files and the first prompt; that transcript yields an excerpt with its failed tool result and no other, and a transcript with a note request turn yields one without it; the instruction selection for every ordered pair of the four clients over fixture worktrees with `CLAUDE.md`, `AGENTS.md` and `QWEN.md`, with a `CLAUDE.md` in a folder above, with `.claude/AGENTS.md`, with an untracked `CLAUDE.local.md`, with a tracked link to a file outside, and with Claude Code at v2.1.250 and v2.1.290; a repository that tracks `.adehq/` is refused `pack_not_ignored`; a preview writes nothing; the digest changes when one byte of one file changes; synthetic secrets placed across the reader's own cuts, the 160-character summary of a tool call, the 2,000-character tool result and the 8,000-character message, come out replaced in the excerpt, while the dialogue view's read of the same file is unchanged; the `handover_id` read returns files and a digest that match each other, and `changed` after a file is edited, deleted or replaced by a link |
| S3-H3 | The flow of section 3 in `agent.relaunch` and `agent.handover_confirm`: the steps and their progress fields, the lifecycle stop's input hold, the structured note request with its bounds, final-turn evidence and early ends, the note's capture through the generation's directory and the state folder, the build, `confirming` with its start, rebuild and cancel, the spawn fence and the revalidation, the `done` transaction, every row of 3.3 and the start-up table, the guards of 3.1, `role.updated` with `handover`. It narrows today's whole-operation project role lock (`project_role_operations`) to admission, each step's transaction and the spawn fence. | 1,200-1,500 | S3-H1, S3-H2 | with a client fixture: correlate the final structured reply to the request and verified generation; missing proof, truncated reply, unavailable transport and tool request each fall back to the excerpt; no synthetic PTY input during a draft, dialog or live turn; wait for confirmed idle only when the relaunch calls for it, and recheck the writer before taking the stop hold; owner input conflicts during the stop hold and emulator replies pass; while the note waits, `agent.relaunch` of another role of the project completes; `agent.stop` during the note gives `interrupted` and starts nothing; `agent.stop` forced to arrive just before the spawn fence starts nothing, and forced to arrive just after the record stops generation n+1; `project.remove` and `worktree.remove` are refused while the pack is built; the note is written to the outgoing generation's directory, captured into the state folder before that directory is deleted, and reaches the pack as `note.md`; `confirming` survives a restart; a pack file changed after the read makes the read report `changed`, and `rebuild` then `start` starts the agent; a pack file changed between the read and the spawn fence fails the first `start` with `pack_changed` (admitted) and a rebuilt pack, and a second `start` with the new snapshot's digest starts the agent; `cancel` deletes the pack and the state folder; a crash after the confirmation's admission and before n+1's admission fails that receipt `interrupted`, and a retry with its `op_id` returns that outcome; a refused launch and a failed spawn keep the old client, preferences and binding; a crash in each row of the start-up table recovers as it says, with the receipt and the generation; a first handover of a role with no brief, no prior pack and no readable session carries an `empty` task and says so; Claude Code to Codex and Codex to Claude Code each end with one tab, the same tab id and position, and a store holding the expected row, generation, binding and receipt |
| S3-H4 | Case B: `agent.relaunch` with `session: "resume"` and another account runs the move of accounts.md 5.4 with trigger `relaunch` in the order of 1.3; evidence only at a verified limit prompt; rollback with the source model and effort; the result's `move` and the error details; the preview's stored-state checks of 4.2; `AccountMove.trigger` in the schema and `MoveTrigger` in `crates/ade-core/src/wire/accounts.rs` gain `relaunch`; accounts.md 5.1 and 5.4's amendments in code. | 400-600 | S3-H1, S3-H3; S10-g and S10-o (merged) | a Claude Code relaunch onto another created home carries, verifies and ends `done` with the role's saved account, model and effort changed; a mismatch rolls back to the source with its old model and effort; Qwen Code resumes through the shared runtime directory; a plain home is refused `plain_home`; Codex is refused `client_not_yet`; a departure is written only when the session was idle at a verified limit prompt; `wait_ms` above 0 without confirmed idle gives `not_idle` with no move row; a target made metered during the wait fails `metered_target` after the wait, admitted, with the details of accounts.md 6.4, no `move_id`, no move row and the agent still running; a rolled-back move fails with `move_id`, `outcome` and `lost`, and a stop that timed out with `move_id` only; the preview names a stored metered target and a fresh stored full reading, shows a Qwen Code target with an old quota error whose reset has passed, and one with no reading, as available, and shows a Claude Code target with an old reading as available with `reading_now` deferred |
| S3-H5 | UI: the panel of 5.1, the pack list and «Показать» of 5.2, progress, confirmation and result of 5.3, «Что передано», the menu change, the single-agent page; strings in `ui/src/i18n/ru.ts`; screenshots at 390 and 1440 px. | 900-1,200 | S3-H1 to S3-H4 | screenshots of the panel for cases A, B, C and D, the pack preview, each progress step, the confirmation and a failure, at both widths, in Chromium and WebKit; a browser spec opens the panel during a turn, chooses «Дождаться паузы» and sees the note available with a qualified transport or disabled with its reason on an excerpt-only build, switches the client and sees continuing become unavailable with its reason, and submits a replacement on the sandbox project; a spec reloads the page during `requesting_note` and during `confirming` and sees the same step, time left and buttons; keyboard reachable with visible focus |
| S3-H6 | Readers for Qwen Code and Antigravity session files in the dialogue reader (adapters.md 13.3), so the dialogue view, the task's first-message source and the excerpt work for them; recordings of a resume with another model for Qwen Code and Antigravity (1.2), judged by the model the session record names for the first response after the resume. | 600-900 | S3-H2; S2-8, S2-9 (merged) | recorded session files of both clients render turns, tool calls and errors; each yields an excerpt and a first message for the pack builder; the recordings show which model the resumed turn used, and 1.2 and 5.1 are updated to match |
| S3-H7 | Codex: case A, the Codex excerpt and first message once S2-5 binds Codex sessions. Codex case B is not in this card (1.3). | 150-300 | S2-5, S3-H2, S3-H3 | a bound Codex session resumes on another model in the same tab; a Codex outgoing session yields an excerpt and a first message |

Outside these cards: returning to the outgoing session in the same tab is S2-11; the `messages` part needs S12's mailbox card, which supplies `RoleMessages` and whose acceptance includes a handover with pending messages; the `task` part's first source needs S3's task card, which supplies `RoleTask`. Both sources are interfaces of one method each (`open_for(role_id)` returning messages, `current_for(role_id)` returning the task or none); until their cards land the parts read `unavailable` and fall through to the next source.

## 7. Risks and open choices

| # | Risk | What happens and what ADE does |
| --- | --- | --- |
| R1 | The outgoing client's structured note request is unavailable or loses its correlated reply. | The handover pack carries the excerpt and reports the note outcome (2.5). |
| R2 | The note is the outgoing agent's own view and can be wrong or stale. | The pack puts Git's facts beside it, and the first prompt tells the new agent to check the worktree itself. |
| R3 | A secret passes the filter. | Tool results are left out of the excerpt except failed ones, the raw transcript is not offered to another client, and for another client the owner confirms the built pack by default (3.2). The filter's set grows with the formats the team meets. |
| R4 | Session file formats change (adapters.md R1). | The excerpt becomes `unavailable` (`file_unreadable`) and the pack says so; the rest of the pack is unaffected. |
| R5 | Cost: a resume on another model rereads the conversation without cache (1.2), the note is one more turn (2.5), and the new agent reads up to 192 KiB. | Each is named in the panel before the owner confirms. |
| R6 | The owner's own settings make the pack unreadable without approval: a Claude Code deny rule or its setting that blocks reads; Codex's `read-only` mode is not one of them, but an owner rule can be; Qwen Code's `textFileIo`, which makes every read ask [qw-src `packages/core/src/tools/read-file.ts` `getDefaultPermission`], or a `.qwenignore` that matches `.adehq/`; Antigravity's `toolPermission: "strict"`, which "Prompts before every tool action, including file reads" [ag-settings "Safety and permissions"]. | The new agent asks in its tab, where the owner answers as for any approval, or reports that it cannot read the file. ADE does not change the owner's settings. |
| R7 | Codex, Qwen Code and Antigravity have no confirmed idle (adapters.md 6.1). | No note for them; the excerpt instead once their readers exist (2.1). |
| R8 | A background agent of the outgoing session still runs, so Claude Code sends no `idle_prompt` after the note [cc-hooks `Notification`]. | The note times out (`timeout`) and the excerpt goes instead; the panel names the reason. |
| R9 | The first Claude Code session after an upgrade from v2.1.276 or earlier may not read `AGENTS.md` [cc-memory "When AGENTS.md support is unavailable"], and the owner's settings can turn its reading off. | A Codex-to-Claude handover in that session lacks the repository's `AGENTS.md`. ADE does not read those settings (2.3); the owner can name the file in «Что передать дополнительно». |

| # | Open choice | Recommendation |
| --- | --- | --- |
| O-1 | A note for clients without confirmed idle, or after the agent stopped, by a separate print-mode run that resumes a fork of the session (Claude Code `claude -p --resume <id> --fork-session` [cc-cli `--fork-session`]). It costs one request with the whole context on the outgoing account, without cache once the cache lifetime has passed [cc-prompt-caching "Cache lifetime"], and it is a model run ADE starts. | Not adopted. Revisit after S3-H3 if excerpts prove too thin in use. |
| O-2 | ADE summarises the transcript with its own model call. | Not adopted: it needs an API key or a subscription of ADE's own, and the outgoing agent knows its work better than a summary of its transcript. |

## 8. Sources read on 2026-12-11

Claude Code pages were fetched as Markdown from `https://code.claude.com/docs/en/<page>.md`; Codex pages from `https://learn.chatgpt.com/docs/<page>.md`; Antigravity pages from `https://antigravity.google/docs/<page>.md`; Qwen Code files from the tag `v0.29.9` of QwenLM/qwen-code on GitHub, the version adapters.md 4.4 supports. No client was launched.

- cc-cli: [CLI reference](https://code.claude.com/docs/en/cli-reference): `--model`, `--resume`, `--fork-session`.
- cc-model-config: [Model configuration](https://code.claude.com/docs/en/model-config): "Which model a resumed session uses".
- cc-prompt-caching: [How Claude Code uses prompt caching](https://code.claude.com/docs/en/prompt-caching): "Switching models", "Changing effort level", "Cache lifetime".
- cc-sessions: [Manage sessions](https://code.claude.com/docs/en/sessions): "What a resumed session restores", "The "Resume this conversation?" dialog".
- cc-hooks: [Hooks reference](https://code.claude.com/docs/en/hooks): "Common input fields" (`transcript_path` and its lag), "UserPromptSubmit input" (`prompt`), "Stop input" (`last_assistant_message`, `stop_hook_active`), "Stop decision control", `Notification` (`idle_prompt` and its timing).
- cc-permissions: [Configure permissions](https://code.claude.com/docs/en/permissions): "Permission system".
- cc-memory: [How Claude remembers your project](https://code.claude.com/docs/en/memory): "Choose where to put CLAUDE.md files", "AGENTS.md", "When Claude Code reads AGENTS.md", "When AGENTS.md support is unavailable".
- cc-tools-reference: [Tools reference](https://code.claude.com/docs/en/tools-reference): "Large files", "Grep tool behavior".
- cx-dev-commands: [Developer commands](https://learn.chatgpt.com/docs/developer-commands): "`codex resume`".
- cx-approvals: [Agent approvals and security](https://learn.chatgpt.com/docs/agent-approvals-security): "Common sandbox and approval combinations".
- cx-sandboxing: [Sandboxing](https://learn.chatgpt.com/docs/sandboxing): "Configure defaults".
- cx-agents-md: [AGENTS.md](https://learn.chatgpt.com/docs/agent-configuration/agents-md): "How Codex discovers guidance".
- qw-cli: `packages/cli/src/config/top-level-options.ts` (`resume`) at [`v0.29.9`](https://github.com/QwenLM/qwen-code/tree/v0.29.9).
- qw-src at `v0.29.9`: `packages/cli/src/config/config.ts` (`loadCliConfig`: the model from `resolveCliGenerationConfig` before `sessionService.loadSession`), `packages/cli/src/ui/hooks/useResumeCommand.ts`, `packages/cli/src/ui/opentui/resume-session.ts`, `packages/core/src/tools/read-file.ts` (`getDefaultPermission`, the `.qwenignore` check), `packages/core/src/tools/file-read-permission.ts` (`getFileReadDefaultPermission`), `packages/core/src/utils/memory-constants.ts` (`DEFAULT_CONTEXT_FILENAME`, `AGENT_CONTEXT_FILENAME`, `LOCAL_CONTEXT_FILENAME`), `packages/core/src/memory/memoryDiscovery.ts` (the upward scan from the working directory to the project root).
- qw-settings at `v0.29.9`: `docs/users/configuration/settings.md` (`context.fileName`).
- ag-cli-reference: [CLI reference](https://antigravity.google/docs/cli/reference): "Command-line flags" (`--model`, `--conversation`).
- ag-settings: [Settings](https://antigravity.google/docs/settings): "Safety and permissions" (CLI), "Strict mode" (IDE).
- ag-cli-conversations: [Managing conversations](https://antigravity.google/docs/cli/conversations).
- ag-rules: [Rules](https://antigravity.google/docs/rules): "Directory-scoped rules", "Configuration by surface".
