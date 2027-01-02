# ADE tasks contract: the task journal, role mail and receipts (S3)

Task ADE-139, 2026-12-12. Contract only: no product code and no schema change. The cards of section 10 build against it. It extends `docs/contracts/core-ipc.md` (the envelope, operation conventions, errors, events and store, cited as "core-ipc N") and uses what `docs/contracts/adapters.md` ("adapters N") says about roles, generations and confirmed idle, `docs/contracts/handover.md` ("handover N") about replacing a role's agent, and `docs/contracts/usage.md` ("usage N") about «Модели». core-ipc 19 names what this contract changes there.

It covers three things a team needs and the core does not have:

- the journal: which tasks a project has, who holds each, who handed it to whom, and how it ended (section 2);
- role mail: messages between roles with a delivery state the sender can see, and one way to wait for a return, a verdict, a CI result or a message (sections 3 and 4);
- receipts: what was reviewed, what CI said and what was merged, each tied to exactly what it is about (section 5).

Words. "Must" binds the implementation. A "role" is a named seat with a tab and a "generation" is one run of an agent in it (adapters 1.1). A "set" is the role's operation set from `docs/contracts/control.md` ("control N", ADE-138): `pm`, `lead`, `duty`, `worker`, `reviewer` or `agent`. The store and the core's `Caller` type call it `seat`. A "session" is a command line session of a caller outside ADE's role tabs (control 3.4). An "assignment" is one holder with one task for one purpose. The "holder" of a task is the role or session of its newest open assignment. A "head" is a full commit id. The "subject" is what a task offers for review and merge: a commit with its base, or a report (1.3). The "maker" or "vendor" of a role is the maker of its model. A "receipt" is a stored record of evidence that only the core writes. The "policy" is a project's merge settings (5.6). "Dispatcher" is the role, session or owner that handed an assignment over.

Protection follows the project's rule: each check below names the ordinary event it stops, and nothing is added against events nobody expects. Roles run as the owner's user and can already change the owner's files (core-ipc 13.6), so these checks catch mistakes and stale evidence. They are no wall against a hostile agent.

## 0. What exists on main

Read on main on 2026-12-12 (section 12).

| Part | What is merged | Where |
| --- | --- | --- |
| Roles and generations | A role with its key, title, client, model, effort, worktree and bound session; each run of it as a generation with its launch record. Confirmed idle for Claude Code only. | adapters 1, 5, 6; core-ipc 13.4 |
| Starting and stopping | `agent.start`, `agent.relaunch`, `agent.stop`, `role.remove`, as the owner. | adapters 8 |
| CI | `project.ci`: recent workflow runs of the default branch and of the checked-out branch, with jobs for the headline run, through `gh`, cached for 60 s. Commit-specific checks, runner evidence and events use the CI receipt. | `crates/ade-core/src/ci.rs` |
| Notices | A waiting notice and a limit notice to the owner, after five quiet minutes or a recorded limit. | core-ipc 4.9 |
| Handover | The pack's `task` and `messages` parts name two sources that do not exist yet: `RoleTask` and `RoleMessages`. | handover 2.1, 6 |
| Usage | Hourly buckets per generation, session and model, with no task. «Модели» shows no rating, because no outcome is recorded. | usage 4.3 to 4.5 |
| UI | «Задачи» and «Агенты» draw a board, handoffs, messages, review, checks and merge on demo data (`ui/src/team/team-source.ts`). With a core they show no tasks. | `ui/src/team/project-team.ts` |
| Role identity | None: a role's process reaches the endpoint as the owner. | core-ipc 13.6 |

### 0.1 The boundary with `control.md`

Both contracts were written at the same time, and control 11 draws the same line from the other side. The rows on callers (7.3) and on removing workers (2.6) were agreed between them.

| `control.md` (ADE-138) owns | This contract owns |
| --- | --- |
| The `ade` program: connection, output, exit codes (control 2) | What the `task`, `mail`, `event`, `review` and `merge` commands do, as operations (9.1), and how `ade event wait` ends (4.2) |
| Callers, capabilities and sessions (control 3), the six sets, the scopes and the owner's approvals (control 4, 5) | The rows its operations add to the table of control 4.3 (7.3), and rules that hold inside a set: only the holder returns a task, only the assigned reviewer submits a review |
| `terminal.wait`: facts about a tab | `event.wait`: facts about a task, a commit or a mailbox; `worker_ended`, from the same evidence |
| Client input boundary (control 7.2) | `mail.send` stores messages. An authorized reader receives them through `mail.inbox` or `event.wait`. A qualified adapter may wake the reader. |
| `role.reap`, also after a task closes (control 8, card CT-8) | The facts it uses: every `work` and `review` assignment a role ever held, the open ones, and the close |
| `started_by`: who started a role | Who gave a role its task: the `task` member of `agent.start` (2.2) |
| Approvals of one request by the owner | CI, review and merge receipts |

The core sees the caller as one type: `Caller::Owner` for the window and paired phones, `Caller::Role {role_id, terminal_id, generation, seat}`, or `Caller::Cli {project_id?, seat?, session?}` for callers outside a role tab, with the three fields only for a session. Control's card CT-2 fills it from the connection. The cards here build and test against the type, so they can land before it. Until then every connection is the owner, and no role can use these operations as itself.

## 1. The task record

### 1.1 Identity

- `id`: UUIDv7 from the core. Every reference on the wire and in the store uses it. The `task` of a `task` scope (core-ipc 3.2) is this id.
- `key`: the name people and agents use, such as `SHOP-12`: the project's prefix, `-` and a number. It is unique in the project for good, also after the task closed. The core takes the next number in the transaction that creates the task. A caller may give a key with the project's prefix when the task already has a number elsewhere; the project's counter then moves past it, and a key already used gives `already_exists`. Event: a team brings tasks over from another tracker and keeps their numbers.
- The prefix is part of the policy (5.6). The default is the first ten letters and digits of the project's folder key in upper case, leading digits dropped, and `TASK` when nothing is left. Changing it renames no task.

### 1.2 Fields

| Field | Meaning | Who sets it |
| --- | --- | --- |
| `title` | one line, up to 200 characters | creator; `task.update` |
| `kind` | `implementation`, `critical`, `design`, `research` or `routine`: the kind of work «Модели» groups by and a later model pick reads. A review is a step of a task and has no kind. | creator; `task.update` while the task is open |
| `words` | what a person asked for, each entry the exact text with when it was said and where. Entries are added and never edited, so an agent's summary cannot replace what the person said. | creator; `task.update` adds |
| `body` | the brief in Markdown, up to 64 KiB: what to change, limits, acceptance | creator; `task.update` while open |
| `parent_id` | the task this one is a part of, in the same project. Work that runs in parallel is child tasks, since a task has one holder at a time (2.1). `task.update` can set or clear the link. | creator, owner or planner authorized to update |
| `worktree_id`, `branch` | the worktree the work happens in, and its branch as Git has it now | the first `work` assignment whose role works in a worktree other than the main one; `task.update` |
| `head`, `report_id` | what the task offers (1.3): a commit, or a report when it has no commit | `task.return`; `head` also by `task.update` from a `plan` or `lead` holder |
| `stacked_on` | the task whose unmerged work this one builds on (1.3) | creator; `task.update` by a `plan` or `lead` holder |
| `state`, `step`, `status` | 2.5 | the core |
| `outcome` and the close record | 2.6 | `task.close`, `merge.record` |

`words` and `body` are text from people and agents. The core never interprets them, never logs them (core-ipc 2.4) and never runs anything they say.

### 1.3 What a task offers

A task offers one subject for review and merge:

- A commit: `head`, and `base`, where the task's own change begins.
- A report, when the branch has no commit of its own: `report_id` and the text's SHA-256. Research and design tasks often end this way.

`head` is the commit a review reads and a merge takes. Two operations set it, each after the core has checked that it is the tip of the task's branch and that the worktree is clean (2.2): `task.return` with `result: "ready"`, and `task.update` with `head` by the `plan` or `lead` holder, who moved the work onto a newer target branch by a rebase or a merge. A later commit on the branch does not move `head`. It makes `head_is_tip` fail (5.4), and the journal records `head_changed` once per new tip, when the core sees it: at `merge.check`, at a dispatch and at each `worktree.updated` of the task's worktree. Event: a worker pushes one more fix after the review passed, and the lead merges what nobody read.

`base` is computed: the head of the `stacked_on` task while that task is open and its head is an ancestor of this one, else the merge base of `head` and the target's tip. Event: a second task starts on the branch of a first one that is not merged yet. Measured against the target, its review would hold both changes.

A `ready` return without a commit makes its report the subject and replaces the one before. A review of the earlier report does not count for the new one, unless the text is the same byte for byte (5.2).

#### Reading a commit comparison

With `task_diff`, a client calls `task.diff {task_id, project_id, base, head}` for the commit subject on display. Both commits are full lowercase object IDs. The core authorizes the journal task and its project, verifies the registered checkout and branch tip, and computes the base by 1.3. For a remote target it uses the local tracking ref when present, otherwise the local target branch. It never fetches. The task, checkout and refs are checked again before replying. A head mismatch gives `stale_head`, a changed base gives `conflict` with reason `changed`, and a task without a commit gives `conflict` with reason `other_report`. An unreadable checkout or object gives `unavailable`.

The response repeats the four verified fields and adds `files` and `truncated`. Only committed trees contribute. Each file has `status` (`added`, `deleted`, `modified`, `renamed`), nullable `old_path` and `new_path`, `binary`, `truncated` and `lines`. Paths are repository-relative. The absent side of an addition or deletion is null. A path that cannot be represented exactly is null and marks the file incomplete. A pure rename may have no lines. Git binary patches have no source lines. The Git large-file threshold is 4 MiB and inexact rename detection is limited to 64 candidates per side.

Each line carries inert UTF-8 `text`, `kind` and nullable one-based `old_line` and `new_line`. Context has both coordinates, `delete` only the old one and `add` only the new one. A `hunk` marks a range, a mode change or a missing final newline and has neither coordinate. Render text literally. Anchor comments only to numbered lines on the indicated side.

The core admits up to four comparisons at once and returns `too_many_requests` above that limit. It takes a repository turn and gives the Git reads one 30-second deadline. It parses at most 4 MiB of patch input and returns at most 128 files, 8192 lines and 384 KiB of paths and text before JSON escaping. A path may occupy 4096 bytes and a line 8192 bytes. Omitted content sets `truncated` on the affected file and the result. Omitted files also set the result flag. An empty, complete list means the trees agree. A truncated result cannot establish complete inspection.

Changes in the task's folder that are not committed yet are not part of this comparison. `worktree.changes` (core-ipc 4.4.10) reads them by folder, for reading only: they are no subject of review and take no line comments.

Neither are commits that the task does not offer yet. `worktree.commits` (core-ipc 4.4.11) reads those by folder, on the same terms.

### 1.4 The journal

Every change of a task adds one row to `task_events` in the transaction that makes the change. `n` is one counter for the whole store, strictly increasing, and is never reused. Rows are never edited. The kinds:

| Kind | When |
| --- | --- |
| `created`, `updated` | the record; `updated` names the changed fields in `data.fields` |
| `dispatched`, `returned`, `withdrawn`, `reassigned` | assignments (2.2). A `dispatched` that takes over from another agent names the earlier assignment and the cause (2.7). A `reassigned` with `cause: "no_planner"` is a PM taking over a task with no planner, or handing it on (2.2). |
| `session_changed` | another generation holds the assignment: `data.cause` is `restart`, `resume`, `move` (another account) or `handover` (another client or a fresh session with a pack). `data.worker_ended` is the record that the new generation found, where there was one (2.4) |
| `worker_ended`, `worker_warned` | 2.4. `data.cause` is `move` on the `worker_ended` of a failed press, a start that somebody asked for on another account |
| `raised` | a question or an unread event went one step up (3.6): `data.message_id`, `data.raised_to`, `pm` or `owner`, and with `pm` the role in `data.to` |
| `head_changed` | 1.3 |
| `review_submitted`, `finding_resolved`, `fix_verified`, `same_maker_allowed`, `review_carried`, `ci_updated`, `merge_approved`, `merged` | section 5. `ci_updated` is written for each final result of each attempt, so a failed one stays in the journal after its rerun passed. |
| `closed`, `reopened`, `regression` | 2.6 |

Nothing in a terminal's output is evidence for any of these. An agent that prints "done" changes no task. Event: an agent quotes another task's report in its own terminal.

## 2. Dispatch and return

### 2.1 One chain per task

The open assignments of a task form one chain. The PM holds the task for `plan`, hands it to the lead for `lead`, who hands it to a worker for `work`; the PM's and the lead's assignments stay open under the worker's. When the worker returns the task, its assignment ends and the lead is the holder again. The lead then hands the same task to a reviewer for `review`, and so on up to the merge, after which the chain unwinds.

- Only the holder may hand the task on. The owner may too, and then acts for the holder. One exception: whoever gave out a `work` assignment may give it to another agent once the first one has ended (2.7).
- A task has at most one open assignment per level (the two unique indexes of 6.1), so "who has it now" always has one answer.
- A holder is a role or a session. A session of the set `pm` or `lead` can hold a task for `plan` or `lead`, has a mailbox and waits, all under its name; it never holds `work` or `review`. Opened again under the same name, it is the same holder (control 11). Event: a team moves its workers and reviewers into ADE first, while its lead still runs in another program.
- When a session ends, what it holds stays with its name: it is opened again, or `task.reassign` gives the tasks to a role.
- A role holds at most one open `work` or `review` assignment, over all tasks (`role_busy`). A PM or a lead holds many. This is what lets tokens be counted per task (8.1), and it stops a second brief from reaching a worker in the middle of the first.

| Purpose | Role it goes to | Handed over by | Step shown |
| --- | --- | --- | --- |
| `plan` | set `pm` | the creation of the task | `pm` |
| `lead` | set `lead`, which the owner also gives to a standing role of another area that hands out work, such as design | PM, owner | `lead` |
| `work` | any role without another open `work` or `review` | lead, PM, owner | `worker` |
| `review` | any role that 5.2 accepts, usually with the set `reviewer` | lead, PM, owner | `review` |

While it holds an open review assignment, the Agents roster labels the role Reviewer. Dispatch keeps the existing control set.

A small team without a lead works the same way: the PM hands `work` and `review` out itself. In single-agent mode (adapters 9), [built-in board operations](task-board.md) work in the Tasks tab, through IPC and through the CLI. Execution operations still require a team project and return `conflict` with `details.reason: "single_agent_project"` otherwise.

### 2.2 Operations

Each runs under the task's lock, in one transaction with its journal row, its receipt (core-ipc 2.8) and the mail it causes. The wire types are in section 7.

| Operation | Who | Checks before admission | What it does |
| --- | --- | --- | --- |
| `task.create` | owner, PM, lead | the parent is open and in the project; the branch of `target` exists | The task, and its first assignment: a PM's own task is held by that PM for `plan`, a lead's own by that lead for `lead`. The owner's goes to the project's live PM for `plan`, else to its live lead for `lead`, with a notice; with neither it has no holder. A session counts as a PM or lead by its set. |
| `task.update` | the creator, every role in the chain with purpose `plan` or `lead`, the owner | the task is open; the branch of `target` exists; `target` and `head` not in one request | Changes the given fields, adds words. Raising `max_review_rounds` above the policy's is for the PM and the owner only (5.2). Once the task, or one below it, was given out for `work`, a role's change of `target`, `kind` or `parent_id` that would loosen it is refused with `owner_only` (strictness.md 4). |
| `task.dispatch` | the holder, the owner; with `continues` also the dispatcher of the open assignment it takes over | the task is open; the receiver is live, in this project and fits the purpose; `role_busy`; for `work` with `continues` 2.7; for `review` 5.2. A stopped receiver is eligible only through the return and resume path below. | A new assignment under the caller's. The receiver gets its instructions in the current session or in the launch brief of the next generation (2.2, 2.3). |
| `agent.start` with `task` | as `task.dispatch` | those of `task.dispatch` and of `agent.start` | The same for a role that does not run yet, written in the admission transaction that creates the role. The first prompt is the text of 2.3, followed by the request's `prompt` when there is one. `work` for a task that has a worktree starts in that worktree (`conflict`, `details.reason: "other_worktree"`). The approvals of control 5 apply as to any start: while one is pending nothing is assigned, and the checks run again at admission. A spawn that fails ends the assignment with `start_failed`, and the caller holds the task again. |
| `task.return` | the holder | `not_holder`; for `ready` see below | Ends the caller's assignment with `returned` and the result, stores the report, sets `head`, and puts a notice in the dispatcher's mailbox. |
| `review.submit` | the holder of a `review` assignment | 5.2 | A reviewer's return: the receipt, and the assignment ends with `reviewed`. |
| `task.recall` | the dispatcher, any holder above it in the chain, the owner | the assignment is open or the named dispatch is queued (7.6) | For an assignment, ends it and every assignment under it with `withdrawn`, and notifies those roles and their dispatchers (3.1). For a queued dispatch, settles it as `withdrawn` and records the result for its original dispatcher (7.4). The operation stops no agent. |
| `task.reassign` | the holder named in `from`, the PM, the owner | the receiver is live and its set fits the purpose | Gives open `plan` and `lead` assignments, the unread mail of `from`, and the open questions of the workers under them (3.6), read or not, to another role or session. The assignments keep their id, and nothing under them changes. Event: the lead itself moves into ADE, and six tasks are in progress under its session. |
| `task.close`, `task.reopen` | 2.6 | 2.6 | 2.6 |

`task.return` has three results. `ready`: the work is done. `blocked`: it cannot go on without a decision, which `summary` names. `declined`: the role should not have this task, for example because it is another role's. `summary` is at most 2,000 characters; `report` is the full text, at most 256 KiB, stored by the core, so a report does not depend on a file that a worktree's removal deletes. `not_done` names what was asked and left out, empty when all was done. A `ready` return needs it, with or without a step, unless the client is older ([strictness.md](strictness.md) 6).

Checks for `ready` on a `work` assignment whose task has a worktree:

1. With `head`, the subject is a commit: it is the tip of the branch checked out in the task's worktree, else `stale_head` with both commits. Without `head` it is the report, which must then be given, and the branch must have no commit of its own, else `invalid_argument` with `/args/head`.
2. The worktree is clean: no staged, unstaged or untracked file, leaving out ignored files and `.adehq/` (core-ipc 16.6); else `worktree_dirty` with the count. Event: the worker commits, forgets one new file, and the branch does not build anywhere else. For a report only changes to tracked files refuse. Untracked ones do not, because the report is often one itself; the notice says how many there are.

The next two look at a commit and are skipped for a report:

3. When the policy's `handin.pushed` is set, the task's branch on the target's remote is at `head`; else `conflict` with `details.reason: "not_pushed"`.
4. When the policy's `handin.ci` names checks, they are accepted on `head` by the rules of 5.3; else `conflict` with `details.reason: "handin_checks"` and their state. The core reads them at that moment; when GitHub does not answer, the return is refused with `unavailable` and can be sent again. The worker waits for the checks first: `ade event wait --ci <commit> --handin`. Event: a hand-in whose quick checks are red goes to a reviewer, who reports what the machine already knew.

The hand-in checks are a project's quick ones. They say nothing about the merge, which needs the policy's `ci` on the exact commit that is merged (5.3). A review may start while that full run is still going. Starting a full run, cancelling one and rerunning failed jobs stay GitHub's commands, which the lead runs.

The core reads Git by core-ipc 4.4.3 and runs nothing from the worktree.

**Finish a generation after a return or verdict.** For a non-standing worker or reviewer (control 8), an accepted `task.return` of `work` or `review.submit` of `review` records the result and a pending lifecycle stop for that generation. Record the owner-input position at acceptance and return the command result before stopping. The core retries at each verified turn-end report and confirmed-idle event. Under the lifecycle lock, check the generation and the writer before running the process lifecycle of `agent.stop` (adapters 8). A newer active turn, pending dialog or unsettled write keeps the stop pending. It does not wait for a command of the agent's own: the work is handed in.

Any owner input after acceptance keeps the stop pending until the core can show that all such input was processed by turns that ended, with no owner input after the last of those turns. This also protects any earlier owner input still outstanding at acceptance. On Codex, Qwen Code and Antigravity CLI use adapter evidence tied to the turn that processed the input. The preceding turn's end cannot settle a draft or a prompt queued behind it. On Claude Code require confirmed idle after the turn that processed the input, with the same writer recheck. If the adapter cannot establish that all owner input has settled, keep the process running. The owner's explicit **Stop now** confirmation can end it immediately. The stop uses lifecycle controls, without sending keystrokes.

Event: the owner submits a question while the worker finishes its report. Codex queues that question for the next turn. Stopping on the report turn's completion would discard the queued question.

The tab shows the pending stop and **Stop now** to the owner and explains that stopping now can discard a draft or a queued prompt. The lead may request a stop with `ade role stop <role> --generation <n>` under the existing `agent.stop` grant (control 4.3). Apply the same generation, input and writer checks. While the stop is deferred, `adapter_stop_result.outcome` is `pending` and the command exits 5 (control 2.6). After the stop the finished worker's or reviewer's tab shows `exited`. The role, binding, dialogue and worktree stay, and another prompt in that tab requires a resume.

**A client that reports no end of a turn**, today OpenCode, has its stop kept by the core: no report would carry a stored one out. The core keeps it in memory from the acceptance and reads the end of the turn from the tab's own server (2.4, adapters 6.8), by what the wake of an idle agent goes by (3.3). It stops the generation when the agent stands after a turn that ended at or after the acceptance, by the `created` of the server's own end event: no turn runs, no permission or question is open, and the turn ended by itself or failed. Only an execution of the tab's own session ends it: a subagent's end and a compaction are none. A hand-in from a command that runs in the background waits for the end of the turn that runs then; one that arrives after its turn has ended waits for a later end. As for the wake, the server is asked right before, and a turn that has begun again keeps the agent. In the pinned versions a message queued before the end runs in the same execution, so no end comes before it; input that reaches the server only after that question does not keep the agent. A failed turn counts, unlike for the wake, which leaves one out because it would start a turn, maybe at a limit: a stop starts none, and the hand-in was accepted before the failure. An end without a time, or with one from before the acceptance, proves nothing. The stop also waits until the person has done nothing for this agent for ten seconds. It becomes a stored pending stop only as it is carried out, under the lock that a dispatch holds from its look at the role to its write, and behind the writer's fence: a dispatch or a key either comes before it whole and the agent stays, or finds a stop that has begun, and a dispatch queues as below.

What the person does after the acceptance gives the kept stop up for good: a key in the tab, an answer to a request that waited for them, by the server's time of that answer, a refusal, or a line begun and not sent. So does a request or question that arises after the acceptance. An answer from before it gives nothing up: a person who is asked about the hand-in command itself has answered before the acceptance, also where ADE hears of that answer, or still finds the request open, after it. A request that leaves the server's lists after the acceptance with no answer ADE heard, as when the event stream drops, keeps the agent too: ADE does not guess when it was answered. ADE cannot tie an input of this client to the turn that processed it. A task given to the role drops the kept stop, and the agent goes on in its generation. While a stop is kept, mail wakes nobody. Nothing waits for it: `agent.stop` ends the agent at once, a next dispatch reaches the running agent without a queue, and the tab shows no pending stop.

The server may not answer, or never show the end. An agent that still runs five minutes after the acceptance, the bound of 2.4 for an ended turn of this client, is told of once to whoever gave the task out: `<key> still runs after its hand-in. Give it the next task, or stop it with: ade role stop <key>`. The stop still happens if the end comes later. A stop given up tells nobody. `ade role list` says the same line of every running agent whose stop is kept or was given up (`control.runs_after_hand_in`). A core that restarts has ended its agents, so nothing of this is stored and nothing is told again.

**Dispatch to a returned worker or reviewer.** When a return stop, unresolved survivors or owner approval blocks a later dispatch to that role, persist a queue record in `task_dispatch_queue` (6.1). This includes attempt 2 with fixes and round 2 to the same reviewer. The queue holds the original dispatcher, target, attempt and request. The dispatcher remains the holder, and the ordinary holder and `role_busy` checks continue to use active assignments. `task.dispatch` returns `queued_dispatch` with `reason: "author_running"`, `"approval_pending"` or `"stopped_by_person"` and leaves `assignment_id` absent (7.6). A valid replacement dispatch for the same task settles the previous queued request as `superseded` in the same transaction that accepts the replacement. A stopped role outside the return path still needs an explicit start or takeover under 2.7.

Event: the lead revises a fix brief while a prior dispatch waits for approval. Only the revised brief should start the worker.

A person’s Stop holds the target role and its queued work through resets and core restarts. The queue keeps its dispatcher, brief and attempt without an assignment. A Start or Resume of that role by the person, or their later approval naming the role and exact request, lets it carry the waiting brief under the ordinary launch checks. The dispatcher can give the work to another eligible role and supersede the held queue entry.

Once the prior generation has ended with no survivors and the session lease is free, recheck the original dispatcher's authority, the task and holder, account, worktree and binding. Apply control 5 approvals under that dispatcher's identity. Until approval is granted, show `approval_pending` and give the target no assignment or new generation. After the checks pass, one admission transaction converts the queue record into the assignment and generation, stores the launch receipt and settles the queue as `admitted` (6.2). Use `session: "resume"` (the `--resume` path) and send the brief through the vendor launch interface (2.3, control 6.4 and 7.2). The lead submits the dispatch once. A refused admission leaves the dispatcher as holder and settles the queue with the refusal; a Codex that gives no answer about its rights is asked again first (adapters.md 2.1.2), and so is a client that does not say who is signed in (accounts.md 4.4): ten tries, a minute apart. The refusal then names that reason, `sign_in_unanswered`. A limit of the account does not end the request either: see **A dispatch that waits for room** below. While the target's handover is unfinished, a queued dispatch waits and is not refused. It then goes on by the rules for a changed generation, or as before when the handover was cancelled. A failed spawn after admission ends the assignment with `start_failed`. An unconfirmed brief remains inspectable on the admitted generation as in control 6.4.

**Dispatch to an idle role.** For `lead`, `work` or `review`, use the same dispatch queue and resume admission when the current generation is confirmed idle, has no wake for this notice (waiting.md 2), and can be stopped safely. Before stopping it, check the same conversation, lease, role and task authority, worktree, account, limits and launch approvals as for a relaunch. A source that the account plan excludes and the person did not choose gets the existing mail assignment with an unread warning, except for the silent resume after a move described in accounts.md 4.4. Use `author_running` for a stop still in progress or survivors left by that stop and `approval_pending` while the existing launch approval waits. Recheck the generation and input when committing the stop, and admit only one resume of that generation. With no survivors and a free session lease, resume the same conversation with the task as its brief. This idle resume has no dispatch letter in the target’s mailbox.

An answer that only says the queue's look at an agent is stale writes nothing and refuses nothing, and a standing refusal keeps its own answer. The next pass reads the agent afresh and goes the way a new dispatch to it would go: the request is bound anew where the agent stands idle, goes as mail where it is in a turn or nothing proves it idle, and waits where its end is reserved until that end. A letter goes only to an agent that still runs: where its stop has begun or ended while the letter was prepared, nothing is written and the request goes on as for a stopped agent. Where a stale look had already asked a client or about the payer, the next one comes a minute later. Event: a limit gate stops the idle worker while the queue looks at it; the task stays queued and goes out after the stop.

**A dispatch that waits for room.** When the vendor's limit refuses the resume of a queued dispatch (`account_unusable` with the reason `vendor_limit_reached` or `vendor_limit_unknown`, accounts.md 4.4), the request stays `queued`. This holds for an idle role, whose agent goes on standing as it is, and for a role that has stopped after its hand-in. Nobody is asked, since nobody pressed. The queue record keeps the refusal in `error`, with the account, the reset where one is known, and `unaskable: true` where the core cannot ask that account and, without a known reset, only the person can start the agent. It has no `reason` then. The task says what the letter waits for:

| The refusal | Russian | English |
| --- | --- | --- |
| the room is unknown | «Письмо ждёт: лимит аккаунта «{account}» мог кончиться. adehq проверяет сам и доставит, когда появится место.» | "The letter is waiting: the account “{account}” may be at its limit. adehq keeps checking and delivers it once there is room." |
| `unaskable`, no known reset | «Письмо ждёт: лимит аккаунта «{account}» мог кончиться, а проверить это adehq не может. Запустите агента сами.» | "The letter is waiting: the account “{account}” may be at its limit and adehq cannot check it. Start the agent yourself." |
| the limit is used up, the reset is known | «Письмо ждёт: лимит аккаунта «{account}» кончился, сброс {time}.» | "The letter is waiting: the account “{account}” is at its limit until {time}." |
| used up, no known reset | «Письмо ждёт: лимит аккаунта «{account}» кончился, время сброса неизвестно. adehq проверяет сам.» | "The letter is waiting: the account “{account}” is at its limit, and the reset time is unknown. adehq keeps checking." |

The second line stands in the agent's tab too and in what waits for the person (waiting.md 2).

The core tries again after one minute, after five, and then every fifteen, and each try asks the account again within its minimum interval. A newer reading or a passed reset lets the request go sooner, at the earliest a minute after the last try. The brief is delivered once, by whichever comes first:

- the core's own try, which admits the request as above;
- a relaunch of that agent that somebody presses without a prompt of its own, which takes the brief along, goes by the account and the terms of that press, and settles the request as `admitted` in the same transaction as the new generation;
- a start that did not take it, as one with its own prompt or after a move: the request follows the agent to its new generation, into its queue where it stands idle, else as mail.

A stop, a removal, a recall or a replacement settles the request as before.

Event: the worker stands idle at night, another agent has used up the account, and the lead gives the worker its next task. The worker stays, the task shows what it waits for, and it starts when the account shows room.

Otherwise, use the current generation and queue the dispatch notice in its mailbox. A possible draft, unfinished background work, an open question or permission request, or uncertain idle evidence does not authorize a stop. If the role is known to have no wake for the notice, the accepted assignment includes `unread_dispatch`. Tell the dispatcher the named agent will not read the task on its own. Offer the command to resume the same session when the caller can do so, direct them to the owner when owner permission is needed, or direct them to inspect the role’s tab when restarting is unsafe or unverified. The assignment is already open. A role in a turn, a role with a wake for the notice, or an external session uses the existing dispatch response. An OpenCode wake held back by a stop, failure or open request does not authorize a relaunch.

Event: the owner denies the resumed launch, and the lead needs the refusal to know the fix was never assigned.

A fresh Claude Code `SessionStart` verifies the session. Before its idle prompt, dispatch uses mail with the unread warning if nothing wakes the agent. A verified launch that resumed the same Claude Code session without a message can establish rest before its first input or turn, also after a move by the core. Fresh and queued dispatches use the same check. The current generation must be waiting for input in the same verified session as its verified predecessor, with no launch prompt, input, turn or turn end. The writer must be at rest at position zero with no last write. A draft, queued message, open wait, question, pending wake, outstanding work or move under way rules this out. If the recipient of a queued dispatch tries to return that task before admission, `task.return` replies with a retryable conflict containing the task key and the queue reason. Admission still determines who holds the task.

**Dispatch during removal from the plan.** When the account leaves the plan and the silent resume described in accounts.md 4.4 passes this first-turn check, the core queues a request given while removal is pending. The reply gives `queued_dispatch` with `author_running`, without an assignment or an unread warning. The dispatcher keeps the task through the stop and the move. The core writes no dispatch letter to the role. An agent that the move has left stopped is started as any stopped role is. Where the project moves its agents, the core first tries the usual move. The queue follows the role and starts it as soon as an account of the plan has room, by the same rules as a queued task that waits for room, including the checks of the payer, the copy of the conversation and any required approval. Where the project may not move its agents, the queue waits for a person's start or for the account's return to the plan. Admission gives the role the assignment and sends the brief once. Recall, replacement and a person's stop still apply.

When a role is removed (`role.remove`, `project.remove`), its open assignments end with `role_removed`, those under them with `withdrawn`, and the dispatcher gets a `withdrawn` notice with the result `role_removed`. When a person removed this one role, its text says so: `The person removed it.` The work needs another agent then. The removal of a project and the end of a project's creation do not name them. A takeover (2.7) leaves one with `taken_over` in the mailbox of the first role, so that its agent, resumed later, learns that the task is not its own any more. Restarting, resuming, moving or replacing the agent of a role changes no assignment: the same role goes on with the same task, and the journal records `session_changed`. The role, and not its agent's session, is the holder.

**A task with no planner.** A task has no planner when it had a `plan` or `lead` assignment, each of them was held by a role that has since been removed, no assignment of any purpose is open on it and no dispatch is queued. A stopped role is not removed, and a session stays a holder under its name, so neither leaves a task without a planner. A task that the owner made and never gave to a planner, or gave straight to a worker or reviewer, is not one. A removal leaves no work open under a removed planner, because it ends every assignment below the removed role's. Every PM of the project (set `pm`, a role or a session) passes the chain check of 7.3 for such a task. While a planner stands in the chain nothing changes, and nothing changes for `lead`, `worker` and `reviewer`.

The first operation that changes the task gives the PM a new `plan` assignment without a parent, writes `reassigned` with `assignment_id`, `from` (the holder of the newest planning assignment), `to` and `cause: "no_planner"`, and then does what was asked, all in one transaction. A refused operation, and an update that changes nothing, take nothing over.

| Operation | On a task with no planner |
| --- | --- |
| `task.update`, `task.dispatch`, `agent.start` with `task`, `task.close` | follow |
| `review.resolve`, `review.verify_fix`, `review.allow_same_maker`, `merge.approve`, `merge.record` | follow |
| `task.reopen` | follows for a closed one; the PM holds the reopened task |
| `task.reassign` | a PM hands it on with `from` itself and the task named in `task_ids`: `to` gets the planning assignment. Without `task_ids` only what `from` holds moves |
| `task.recall` | nothing to follow: nothing is open or queued |
| `task.return`, `review.submit` | do not follow |

An explicit resume without a brief uses the existing unread-mail prompt when an unread dispatch notice still belongs to an open assignment of that role. This also applies when the person names a different account and its start checks admit the move. While the same account's carried limit stands, the task stays unread and the resume carries no prompt. A managed dialogue at its limit does not wake for mail. A limit without a known reset time does not carry over to the next generation, so an explicit resume uses the unread-mail prompt. Once a reading proves the reset or the announced reset time has passed, the explicit resume on that account carries a single prompt that continues the work and asks the agent to read its mail. Restart and go on and the core's own continuation use the same prompt after the reset. The assignment stays open and the relaunch uses its usual account and approval checks.

### 2.3 What the agent is told

A role started with `task` gets this prompt in one piece with the values filled in. Lines in `[ ]` appear only when they apply. A report-only task uses return instructions without a commit.

```text
You are <role title> in project <project name>. Your task is <KEY>: <title>.
Read it first: ade task show <KEY>
[You take over from <role title>, which stopped: <cause>. The folder is as it left it.]
[The person's own words[, for the whole order this task is a part of]: "<words>"]
[Where the task is narrower than these words, follow the words for your part and say so.]
[<note>]
<the lines for every agent, strictness.md 5>[
<the lines of the step in force, strictness.md 5>]
Work in this folder. When you are done, commit.
[Push your branch.]
[Wait for the quick checks: ade event wait --ci <commit> --handin]
Then run: ade task return <KEY> --ready --head <commit> --summary "<what changed>" --report <file> [--all-done, or --not-done "<what>: <why>" for each thing left out]
If you cannot go on, run: ade task return <KEY> --blocked --summary "<what you need decided>"
[If you need an answer and can go on after it: ade mail send --question --task <KEY> --text-file <file>, then ade event wait. Do not use your own question dialog: nobody may be at your screen.]
[When the return succeeds, finish this turn.]
Your messages: ade mail inbox. To write to whoever gave you the task: ade mail send --text-file <file>
[<the prompt given with the start, such as a handoff brief>]
[Keep one wait open: run "ade event wait" in the background, exactly this command.]
[When it ends, read what it brought and confirm each letter with "ade mail ack <id>" or a reply.]
[Start it again before you end your turn.]
```

For `review` the lines after the note are:

```text
Review commit <head> against <base>.            | Review the report: ade task report <report id>
This is round <n> of <max>.
[Part <position> of <total>: <scope>. Review paths: <paths>.]
[Read only <previous head>..<head> and the findings still open: F1.1, F1.3. Keep their ids.]
Submit the verdict: ade review submit <KEY> --head <head> --findings <file> --report <file>, with --approve or --changes
                                                | the same with --of-report <report id> in place of --head
When the verdict is accepted, finish this turn.
```

The line about a question is left out when the owner gave the task, since `dispatcher` then has no mailbox (3.1) and `blocked` is the way. Event: a worker opens its client's question dialog at night; its lead knows the answer and cannot press a key there (control 7.2).

The three lines about the wait go to a role with the set `pm`, `lead`, `worker`, `reviewer` or `duty` that runs Claude Code, Qwen Code or Antigravity CLI in a terminal (3.3). Not to the set `agent`: that is the single agent of a project (control 4.3), which has no team to hear from. They stand at the end of its first message, whatever that is: this prompt, the prompt given with a start without a task, the role's stored first prompt (core-ipc 13.4), or the first message after a handover (handover 2.2). A start without any message gets none, since they would begin a turn; the request at the end of its first turn takes their place, in Antigravity CLI the text at its begin (3.3). The line that sends a role on after a restart repeats these instructions in its own words and language (recovery.md, The text).

For a role continuing in its current generation, the notice of `task.dispatch` carries the same instructions by mail. Where dispatch resumes a returned or idle role, the next generation receives those instructions as its launch brief (2.2). The command names are those of 9.1.

### 2.4 When a worker finishes, asks or stops

Contract of ADE-492, built by ADE-521, ADE-522 and ADE-524: the core keeps what each client says at the end of a turn (adapters 6.7) and tells the reasons and the warnings below.

Whoever gave out an open `work` or `review` assignment hears each of these once, as a notice (3.1):

| What happened | Notice | It stands on |
| --- | --- | --- |
| The worker finished, with a result | `hand_in`: `ready`, `blocked` or `declined`; for a review `verdict` | the worker's own `task.return` or `review.submit` (2.2). Nothing else counts as finished. |
| It needs an answer | a `question` by mail (3.1), or `worker_stopped` with `needs_answer` or `needs_approval` when it asks in its own tab | the stored message; the tab's wait |
| It stopped without a result | `worker_stopped` with the reason | the table below |
| The model's provider refused the request because of its content | `worker_stopped` with `refused` | the client's own error code |
| It runs, but something looks wrong | `worker_warning` | the warnings below |

It applies to open `work` and `review` assignments. Standing at the prompt is normal for a role that holds a task for `plan` or `lead`, and is not reported. `terminal.wait` (control 7.3) shows the same facts about a tab to somebody who is watching it at that moment; `worker_ended` is stored and reaches the dispatcher later too.

**The reasons of a stop.** When several hold at the same time, the order of the table decides. A wait that begins later is a new stop by rule 1: after `exited`, `no_account` is told too when the role's recovery then finds its accounts on hold. "The tab's wait" is `waits` of [waiting.md](waiting.md): the core asks that one rule and derives nothing beside it, so the lead and the person never hear two different things about one tab.

| Reason | Evidence, from the assignment's live generation | Recorded |
| --- | --- | --- |
| `exited` | the process ended: an exit, `lost` after a crash or an orderly stop of the core, or a move of ADE's own that left no agent running and followed no stop of ADE's (`process_exit`) | at once; after a crash or an orderly stop at the next start-up; after the move has failed |
| `refused` | the last turn ended with a code that the client gives a refusal for content (below) (`turn_error`) | after 60 s |
| `signed_out` | the last turn ended because the account's sign-in no longer holds (`turn_error`) | after 60 s |
| `needs_answer`, `needs_approval` | the tab's wait is `question`; it is `permission` or `hooks_question` (`adapter_state`) | after 60 s |
| `limit_reset`, `no_account`, `resumed_idle`, `start_unconfirmed` | the tab's wait is `limit_reset`, `move_blocked`, `resumed_idle` or `start_unconfirmed` (`adapter_state`) | when that wait begins |
| `at_limit` | the adapter's `limit.kind` is `usage_limit` (adapters 6.2), or ADE stopped the agent at the vendor's limit and moves nobody in this project (accounts.md 4.4) (`adapter_state`) | at once; 60 s later where the project lets ADE move its agents, so that ADE's own move is tried first |
| `gate_stop` | ADE stopped the agent at a bound that the person set: the account's ceiling, the project's share or the overflow maximum (accounts.md 4.4). `gate` names it (`adapter_state`) | when nothing answers the stop, see below |
| `account_removed` | ADE stopped the agent because its account had left the project's plan (`adapter_state`) | the same |
| `stopped_by_person` | a person stopped the agent (`agent.stop`) while it ran or while ADE moved it; `at_limit` says that it stood at its usage limit then (`process_exit`) | at once, before any other reason of the table |
| `turn_failed` | the last turn ended with any other error, a short rate limit included (`turn_error`) | after 60 s |
| `turn_ended` | the turn is over and nothing was handed in, by the rule below (`confirmed_idle`, `turn_report`, `adapter_state`) | after 60 s or five minutes, see there |

The 60 s are for a person who sits at the tab: an answered request, a new sign-in or a message ends the matter there, and each notice costs the lead a turn. The person's own notice does not wait for them (waiting.md 4).

`at_limit` does not wait until the work is known to stand, as the person's row does. The lead may have another agent free now, and the reset can be days away. `goes_on` says whether ADE's recovery goes on with the role in this case (recovery.md). The words promise nothing even then. Claude Code in a terminal can go on by itself, but its reports are the same with its menu open, after Escape and with the setting off, so ADE does not say that it will. `until` is the reset, or the end of a hold on the account. Both can become known after the stop was told, or stop being true: the record then follows them, without a row or a notice.

After the reset the dispatcher hears once that the agent did not go on: `limit_reset` when a reading of the account proves the reset (recovery.md), and otherwise, 10 minutes after `until`, `at_limit` again with `wait_over` and with the `at` of the first record, since the agent has stood from then on. After a start of the agent the 10 minutes run from that start. A proof that comes later changes only the record, and so does the look after a restart of the core or of the session at the same limit, since `limit_reset` has the same `wait` there. A session that is resumed at the same limit keeps the record with its `at`; any other new generation clears it. When that generation was a try of a recovery and it fails, the record of the stop that the try was made for is written again: the same reason, evidence, `gate` and `at`, with `until` and `goes_on` as they are known then, without a row or a notice. A try fails when it does not start, never shows its session or ends before that: by itself, by the core's own stop of the try, or with the core. A stop on a person's order during a try is that person's stop. An agent whose process ended at its limit is looked at too: with `evidence` `process_exit` the notice adds that it is not running. Once that is told, the record stays as it was told while the agent is down: a proof that comes later does not change it. Where nobody brings it back, a proof is told at once, and where ADE's recovery does, that recovery has 10 minutes from the reset or from the start of the core. An agent that a person stopped is not told again after the reset. Event: a weekly limit resets while nobody looks, and a day later the agent still stands. ADE-742.

A person's stop is told to the dispatcher once, as `stopped_by_person`: `The person stopped it.`, and at a limit `The person stopped it. Its usage limit was used up.` The person gets no notice of what they did. The launch record of the generation keeps the mark, so a core that ends before it has told the stop tells it at the next start-up. Nothing that comes later adds a line: no reset, no bound, no restart of the core. An agent that was down already is not told again, unless somebody was still going to go on with it, by a recovery or by the core's own next try: the person's stop ends that wait, and it is told like any other. A stop that the lead or another agent ordered tells nobody, and neither does a person's close of the window. The record stands until the agent's process runs again, so a start that fails leaves it as it was. When a person starts the agent again, the dispatcher gets one `worker_started`: `The person started it again.` A start by anybody else only ends the record. A session that is resumed at the limit it was stopped at has the record `at_limit` again, with the `at` of the stop and without a second notice. Event: the person stops a worker and the lead waits for its hand-in for hours. ADE-754.

`exited` carries `goes_on` too, when ADE will bring the role back. If that fails, the dispatcher gets the `recovery_failed` notice beside the PM.

At the vendor's limit with no account left for it, the core stops the agent itself (accounts.md 4.4 and 5.2), and nobody looks at a stopped agent again. `no_account` is therefore told as the core finds that out, and it has no `wait` where the stopped tab keeps none.

The no-account letter uses the move decision. It says no other account has room when the agent had no compatible spare or when all its compatible spares were found full. A refusal before the accounts were weighed leaves the reason unknown. A saved wait keeps the decision and its billing evidence in the core's private data. The list of skipped accounts keeps its existing fields.

The same holds for every stop that ADE makes itself at the end of a turn (accounts.md 4.4). Where the project lets ADE move its agents, ADE first looks for another account, and an agent that runs again was never stopped for the lead: nothing is told. When it finds none, or may not look, `gate_stop`, `account_removed` or `at_limit` is told, with the time of the end. For a dispatch queued under 2.2 when the agent stays stopped for removal alone, the dispatcher gets one `worker_stopped` notice naming the queued dispatch and the result `account_removed`. The stop leaves the request queued. A successful move sends no stop notice. `no_account` stays the reason where the vendor's limit is reached and no account is left, or where a hold, an overloaded model or, until a known time, a kept reserve keeps the others away. When ADE's move after such a stop leaves no agent running (no account takes it, or its client does not start or never shows its session), the reason of that stop stays, with its evidence, `gate` and `until`; `goes_on` and any promise are set only where a recovery of ADE's own will bring this agent back. The same holds for a move that somebody asked for, a person's start on another account for example: when it leaves no agent running, the record of the stop from before it stands again with its `at`, and the dispatcher gets one more notice of that stop, also after several such presses, and also where none had told of it before. If both the requested start and the return to the previous account fail, the notice names both accounts, also when the person had stopped the agent. A failed press that leaves an earlier no-account stop in place keeps its recorded refusal. The dispatcher receives the letter only if its text differs from the one already sent for that stop. A move that was refused before it started anybody does not put the earlier stop back and sends no notice; the ordinary change of a wait still reaches the record. When a move that no such stop came before loses the agent, such as one on the way back, the reason is `exited`. A core that ends before it has told such a stop tells it at the next start-up. If the core ended between an automatic stop and the next start, the interrupted move stays failed. For a project threshold, a vendor limit or an account removed from the plan, adehq first makes the single restart decision in accounts.md 5.3. If the agent stays stopped, its stop is reported. An ended turn that was not yet told is not told after such a stop, which says more; one that was told stays a stop of its own (rule 1).

An orderly stop of the core, for an update for example, ends every agent that runs. The next start-up tells it, after the recovery has settled its episodes: `exited`, with `goes_on` where a recovery is open for the agent, that of an integrated duty included. It knows such an agent by the intent that the stop left (`recovery_drains`, recovery.md), and removes the intents only afterwards. A start that ends in between therefore loses nothing, and the next one tells nobody twice. What stands on the work already still counts. After `turn_ended`, `turn_failed`, `signed_out` and `refused` nothing is told, since that turn was over. `at_limit` and `no_account` stay, and `goes_on` follows. `exited` is told when `no_account` said that the agent goes on and nobody goes on with it now, and when nobody goes on with an agent that ended at a limit without a known reset, since no time comes at which it would be told. Any other wait of the tab ended with the process, so `exited` is told after it. The person gets no notice for each of these agents. Where nobody brings the agent back, the notice says that adehq itself stopped and ended its process and that nobody starts it again by itself, and then what its reader can do: the command `ade role relaunch <key> --resume` where the core lets this reader replace the role's agent and its session is verified, and otherwise that a person has to start it (ADE-1239). The record is the same `exited`, and no recovery switch changes. A window that the person closes is their own stop: it leaves no intent, and nobody is told.

`goes_on` of `gate_stop` and of `at_limit` after such a stop is true only when ADE's own recovery brings the agent back (`authority` `ade`, recovery.md); a recovery that an integrated duty asks for promises nothing. `until` is the reset of the window that decided. The agent starts after that time and not at it, since recovery looks at intervals. While that recovery waits for a sign-in, such a record has neither `until` nor `goes_on`: the wait promises no return. After the sign-in the record is judged anew, and both come back only where the wait then has a known time. `account_removed` has neither: no reset brings an account back into the plan.

`no_account` says what ADE will do about it. While ADE's own recovery is open for this stop, `goes_on` is true and `until` is the first known time that can bring an account: the reset that the recovery waits for, the end of a hold, or, where the project lets ADE move its agents, the end of a hold, an overload or a kept reserve on another account. Without a recovery, an agent that waits for an overloaded model in such a project has `goes_on` with the end of the overload, since ADE then tries once more ([pick.md](pick.md#an-overloaded-model)). One that waits for the end of an account's reserve has the same with that end ([accounts.md](accounts.md#53-the-admission-rule-and-choosing-the-target)). Otherwise nobody goes on by itself, and `until` is the end of a hold. The notice says which of these it is, and the record follows it afterwards without a row or a notice: a hold or an overload that is over leaves no time behind. If no other one has an end to wait for and nobody goes on, the record then has `wait_over`, since a new start can help; a new time, a recovery or a new generation takes it away, and accounts that are only used up never give it. When the recovery ends, gives up or is called off, `goes_on` and its time go in the same transaction. A hold that still stands then names its own end again. With `unanswered` the client of the other account did not say who is signed in there: while it is asked again `goes_on` and `until` stand beside it, and the end of the questions is a new stop for whoever gave out the work, told once, also where the client has named a key by then or the first notice spoke of another account's reserve. The window then says that the agent did not move to another account and names the client that did not answer.

An older window shows a reason that it does not know as a stop without a named reason, with its colour from `goes_on`.

**When a turn has ended with nothing handed in.** All of these hold:

1. The client reported the end of its last turn, and since then no prompt, no tool and no request came.
2. The client names no work of its own that goes on: a command in the background, a subagent, a monitor, a wake-up it has set. The wait for its mail that a role keeps open is none (point 4).
3. Where the client cannot say that, no process still runs that a turn of this generation started, this one or an earlier one: the core compares the tab's processes (platform 1.5) with those from before the first turn, and leaves out those of the wait for its mail that a role keeps open (point 4). A helper that the client keeps by its own configuration, such as an MCP server, is not work when the adapter can name it. A list that is not whole, as always on macOS (platform 1.5.1), still counts: a process in it that a turn started is work, and when it shows none the end is told. A helper whose parent has ended can be missing in such a list, and then its work is not seen. Only a tab that could not be looked at at all has no proof: there is no list from before the first turn, the look failed, or it did not show even the client itself. Event: a worker starts a build, answers a short question in the next turn, and the build goes on.
4. The generation has no `event.wait` open. The time runs from the end of that wait. One wait neither counts nor moves the time: that for its mail alone which a role in the terminal of Claude Code, Qwen Code or Antigravity CLI keeps open whether it works or not (3.3). Nothing that adehq knows of wakes a worker in Codex by its wait, so it listens by waiting in front, and there a wait for mail counts like any other. Event: a worker asks in plain text and ends its turn beside the wait that it keeps open; the lead is told as without one.
5. The worker has no question about this task open that nobody has answered (3.6). The time runs from the answer, so a worker that ended its turn after asking and does not read the answer is told as well.
6. The tab has no wait of waiting.md but `unread`, which says only that nobody has read its mail, and no move or handover runs.

Then `turn_ended` is recorded 60 s after the end where the client itself says 1 and 2, and otherwise after `worker_ended_quiet_ms` without output, input or a report. `worker_ended_quiet_ms` is a `config.toml` key, 300,000 by default: a client continues by itself within seconds of a turn's end, when another hook continues it or a command reports back. Input in the tab starts either time again, and an unsent line does not hold it longer. Input is what a person types or sends. A prompt that is nothing but `<task-notification>` blocks is not: Claude Code writes it when a background command ends. It begins a turn, so a stop that was an ended turn is over (rule 1 below), but it proves nothing about a person. Where such a turn must not count as theirs: a possible draft (control 7.1), the notice of a finished turn (waiting.md 4), the limit a role stands at (waiting.md 2) and the work left open by a cut turn (recovery.md).

| Client | The end of the turn | Work of its own | Time |
| --- | --- | --- | --- |
| Claude Code, terminal and dialogue | `Stop`; in a dialogue also the settled turn (adapters 13.6) | the lists `background_tasks` and `session_crons` of that `Stop`. Recorded with 2.1.357, both ways of writing, for shell commands and wake-ups; other kinds are documented ([Stop input](https://code.claude.com/docs/en/hooks#stop-input)) | 60 s when both lists are there and empty |
| Codex 0.180.0 | `task_complete` in the verified session's record, else its `notify` report | not said: `Stop` [has no such field](https://github.com/openai/codex/blob/rust-v0.180.0/codex-rs/hooks/src/schema.rs#L618-L637), and the record [does not keep](https://github.com/openai/codex/blob/rust-v0.180.0/codex-rs/rollout/src/policy.rs) the start of a command. Processes decide | five minutes |
| Qwen Code 0.31.0 | `Stop` | jobs and subagents are [documented](https://github.com/QwenLM/qwen-code/blob/v0.31.0/docs/users/features/hooks.md#stop), shell commands are not. The list [keeps subagents that have finished](https://github.com/QwenLM/qwen-code/blob/v0.31.0/packages/core/src/hooks/hookEventHandler.ts), so their `status` counts. Without a running one the processes decide, without that of the wait that the role keeps open. A turn that the end of a command began is not reported before its own `Stop` (3.3) | five minutes |
| Antigravity CLI | `Stop` with `fullyIdle: true`, or the status line `idle` | `fullyIdle: false` says only that something goes on, and that is work until a status line `idle` says more (3.3). Processes decide too | five minutes |
| OpenCode | the end of its execution (`agents/opencode/monitor.rs`) | not said. Processes decide | five minutes |

The same end of an execution is what stops a worker or reviewer on OpenCode after its hand-in (2.2). That stop goes by no process and no tool call: the work is handed in.

A turn that ended without a `Stop`, by Escape or an error, has no lists (recorded for `StopFailure` with 2.1.357); there the processes decide for every client. Without proof nothing is recorded as an end. The tab then gets the warning `silent` at its time, so the case is told later and in other words, and is not lost. That is the price for a helper that a client starts after its first turn began and keeps: it counts as work until the warning.

A core before ADE-524 recorded a worker that nothing proved idle or at work as `turn_ended` after `worker_ended_quiet_ms`, with the evidence `quiet` and with `since`, the last sign of work. No core writes that any more. The journals keep such rows, so the schema and the words of the screen keep them too.

Event: an agent starts a build in the background, says "I will look at the result" and ends its turn. Until now it was reported as stopped after five minutes, and a lead that believes this starts a second agent in the same folder.

What the agent wrote decides nothing. "Done" and "Shall I go on?" in the chat are both an ended turn; the lead reads them.

**A refusal for content.** The notice names the task and the role. When the assignment is a review, `subject` holds what was to be reviewed and the text its round, so the lead sees which review is missing. The refusal is no verdict: the round stays open and the merge check goes on saying that a review is needed (5.4).

ADE does nothing about it by itself. Claude Code repeats a refused request once by itself, at once; ADE adds no repeat. It sends no line to go on, starts no other model, moves no account and hands nothing over: the same request would most likely be refused again. The lead chooses: another wording, another agent (2.7), or taking the task back. While the text that caused it is in the session, the next message can be refused too, as Claude Code [documents](https://code.claude.com/docs/en/errors#usage-policy-refusal); the notice says so.

| Client | Known by |
| --- | --- |
| Codex 0.180.0 | the last turn's `task_complete` has `error.codex_error_info` `cyber_policy`, `bio_policy` or `misalignment_policy_violation` ([source](https://github.com/openai/codex/blob/rust-v0.180.0/codex-rs/protocol/src/protocol.rs#L2097-L2145)). The code decides, never the message |
| Claude Code | the turn ended with `StopFailure`, and since its prompt the verified session's record has an entry `type: "system"`, `subtype: "model_refusal_no_fallback"`. Its `apiRefusalCategory` is the code; an unknown or missing category is still a refusal, and the explanation is not shown. In a dialogue the turn's `result` says the same with `stop_reason: "refusal"`. `StopFailure` alone does not tell it: its `error` is `invalid_request`, as for any bad request. A refused answer inside a turn that then went on is none. Recorded with 2.1.357 in a terminal and over stream-json, against a local stand-in for the model that answers as the API documents a refusal. Not recorded: a refusal by the real service, and a session with a fallback model; without the entry it comes as `turn_failed` |
| Qwen Code, Antigravity CLI, OpenCode | not known; it comes as `turn_failed` or `turn_ended` |

**Warnings.** These stop nothing and end nothing. One notice per case:

| `worker_warning` | The case | Its bound | It ends with |
| --- | --- | --- | --- |
| `silent` | A turn runs, or one of points 1 to 3 above cannot be shown, and the client gave no sign of life: no report, no record in its session file, no part of an answer, no request to ADE, no input. What the terminal draws does not count where the client gives such signs, because a waiting screen redraws itself while the command behind it hangs. Not while the tab waits, stands at a limit or has a question or an `event.wait` open, other than the one for its mail that it keeps open (point 4 above), and not before a wake-up that the client named | 30 minutes | the next sign of life |
| `repeating` | The same tool was called with the same input again and again in one turn, also with other calls between. A call that only waits, as ADE's own wait does, does not count | 20 times | the end of the turn |
| `refusals` | The same request was refused again and again: by ADE with one reason for one operation (control 6.3), or by the client's own rule where it reports that | three in a row, or 20 in the generation | the generation; the same refusal is not told twice in it |

The dispatcher receives one `worker_warning` with `result: "return_stop_wait"` if a dispatch has waited for more than two minutes behind the worker's stop after hand-in and the core sees a draft, a Claude Code idle report older than a write, or an interrupted turn. The owner receives one notification that opens the worker's tab. The notice identifies the queued dispatch by `queued_dispatch_id`. The dispatch stays queued and the ordinary stop can still finish. This notice belongs to the queued dispatch, so `n`, `assignment_id`, and `receipt_id` are null.

Claude Code ends a command in front after ten minutes at most by default ([tools reference](https://code.claude.com/docs/en/tools-reference#timeout-and-output-limits)), so half an hour without any sign is no ordinary command there. The bound is an estimate; a command that really takes longer costs the lead one look.

`silent` has two wordings. When the client itself says that a command of its own runs, the warning says how long that command has been running, since "no sign of work" would be wrong about a long build. The warning then has `command_since` (7.6): when the client first named the command, and of several the oldest. The time can be a little short, since a list at the end of a turn gives no start. The client says so in its list of background work, as Claude Code does, by a report that a command begins without one that it ended, as Antigravity CLI's `PreToolUse` and `PostToolUse` do, or by a call of its command tool in the session record that has no result yet. A process that only the core sees is not enough: it can be a helper that waits for nothing. Without a word from the client `command_since` is absent. Both wordings are one case with one bound and one notice.

A sign of life is what the client itself gives, noted as it comes:

| Sign | Clients |
| --- | --- |
| a report that ADE accepts from the client's hooks. A status line counts only when its prompt, its time at the model or its agent state is another one than before, since an idle client draws the same line again and again | all but OpenCode |
| a new record in the verified session's file | Claude Code in both forms, Codex, Qwen Code, Antigravity CLI |
| a part of an answer or the result of a tool on the dialogue's stream | Claude Code in a dialogue |
| an event of any session of the tab's own server | OpenCode |
| a request of the role to ADE, refused ones included, but not the wait for its mail that it keeps open (point 4 above); input in the tab | all |

The output of the terminal counts only in a tab whose session is not verified.

`ade event wait` renews its wait every minute (4.2), also beside an agent that hangs. So that one request says nothing about the agent when it is the wait that a role keeps open for its mail, and every other request of the same role does. Event: a worker keeps its wait open and hangs in a tool; without this the lead would never hear `silent`.

For `refusals` ADE counts its own refusals (control 6.3) by operation and reason. A request that changes something and that ADE accepts ends the row, whatever it asked for. An accepted look-up ends only the row of the same operation, because the `ade` command looks up a name before each order. Which refusals of its own a client reports is said below.

A bound of `refusals` or `repeating` that was reached before the task was given out tells nothing by itself. The case is told when the same thing happens once more under the task and is still over its bound. Event: a role is refused three times while it has no task, gets one, and asks for the same again.

For `repeating` ADE counts the calls of the turn by a digest of tool and input, in memory only, and never keeps the input. Event: an agent looks for the same file and asks for the same status in turn, twenty times each. That is one case: a turn gives one notice, whatever else it repeats. The digest leaves out the caption that the model words anew for each call: `description` of a shell command, Codex's `justification`, Antigravity's `toolSummary`. The calls that only wait are `ade event wait` and Codex's `wait`, `wait_agent`, `sleep` and `write_stdin` without `chars`, which is how it waits for a command that runs ([source](https://github.com/openai/codex/blob/rust-v0.180.0/codex-rs/core/src/tools/handlers/unified_exec/write_stdin.rs)).

ADE takes the calls from where each of them stands, a failed one too: for Claude Code, Codex and Qwen Code from the verified session's record, for Antigravity CLI from its `PreToolUse`. Claude Code's `PostToolUse` could miss the missing file, since it comes [after a successful call and only some failed ones](https://code.claude.com/docs/en/hooks#posttooluse). A helper's own calls are not counted, and in a resumed session the count begins with what the record gets after the start. OpenCode gives no `repeating`: ADE cannot read its calls. No recording shows a real loop.

No client's own refusals count for `refusals` yet. Claude Code reports denials of its automatic mode only ([PermissionDenied](https://code.claude.com/docs/en/hooks#permissiondenied)), and ADE does not listen to that yet.

Events: a test hangs on a lock, and the screen shows a running clock until the morning. An agent asks for the same missing file for an hour. A worker tries to start helpers, which its set does not allow, and rewords the command each time.

**Rules.**

1. One record and one notice per stop. A stop is one wait of the tab, by its `id`, or one ended turn. Another reason in the same stand is a new stop: a limit that has reset without the agent going on follows `at_limit`. A turn that begins ends only a stop that was an ended turn: `turn_ended`, `turn_failed`, `signed_out` or `refused`. A stop that stands on a wait of the tab stays until that wait ends or changes its `id` (waiting.md 2), and `at_limit` stays as long as that limit. When a stop is over, `worker_ended` is cleared and the next one records again. Event: a worker stands at its limit, a background command of its own ends, and the turn that this begins fails at the same limit; nothing new has happened. The journal keeps each one: its row carries a copy of the reason, the evidence and the times, since the next stop replaces the field of the assignment. A warning's row does the same.
2. A second return after a fix is a new event: each attempt has its own assignment (2.7). So is a return after a stop, and a stop after an answer.
3. A stop that ADE caused on somebody's order (`agent.stop`, a relaunch, a move, a handover) is not `exited`, and none of the other reasons either. When a try of a recovery fails while its episode is open, that is still the stop which the recovery took over: `worker_ended` says that stop again (`exited` where it was the end of the process) with `goes_on`, without a second row or notice. A `gate_stop` or `at_limit` has no `goes_on` while the recovery waits for a sign-in (2.4). An attempt that had shown its session and ends within its watch says `exited` with `goes_on`, also without a second row or notice. When the recovery gives up, `goes_on` goes in the transaction that writes `recovery_failed`.
4. A return, a verdict or a recall ends the assignment, and nothing is recorded or warned about after it.
5. The record ends nothing. The assignment stays open and the role stays the holder, since the agent may go on as soon as somebody answers. The dispatcher looks, then writes to the role, recalls the task, restarts the role, or gives the task to another agent (2.7).
6. The record, its journal row and the notice are one transaction, before anything is sent. What then happens to the notice while the lead works, stands, is stopped or starts again is 3.3, and 3.6 when nobody reads it.

The text of a notice has three short parts: the task and what happened, since when and until when, and where to look. The client's code is named, its message is not.

```text
SHOP-12: the review by reviewer-2 stopped. The model's provider refused the request because of its content (cyber_policy). Review round 2 of <commit> is not finished.
Since 14:20. adehq will not send it again. A message to the same session may be refused again.
Look: ade task show SHOP-12, ade dialogue reviewer-2
```

### 2.5 State, step and status

`state` is `open` or `closed`. `step` and `status` are computed when read, so the window, the phone and the CLI agree.

`step`: the holder's purpose gives `pm`, `lead`, `worker` or `review` (2.1). A holder with purpose `plan` or `lead` shows `merge` when `review_approved` passes for `head` (5.4). A task without a holder shows `pm`. A closed task shows `merge` when it was merged, else the last step it had.

`status`, the first that applies:

1. `closed`.
2. `owner`: a question about this task that was sent or raised to the owner is open (3.6).
3. `failed`: a required check of `head` failed, and the task is with a `plan` or `lead` holder.
4. `returned`: the open `work` assignment has `attempt` above 1.
5. `working`: the holder's agent is `starting` or `running` (adapters 6.1).
6. `waiting`, also for a holder that is a session, whose program ADE does not see.

`attempt` counts, per purpose, the earlier assignments that ended `returned` or `reviewed`, plus one. Withdrawn ones, failed starts and those another agent took over do not count.

A worker stopped at the project subscription threshold uses the existing `gate_stop` reason with gate `project_threshold`. This reason describes why the worker stopped. A later return still requires existing permissions and current evidence of room.

### 2.6 Closing, reopening and finished workers

A task closes with one of four outcomes:

| Outcome | Meaning | How |
| --- | --- | --- |
| `merged` | its commit is on the target branch, or, for a task that offers a report, the report was accepted | `merge.record` (5.5); for a report `task.close` with `merged` |
| `abandoned` | the work is not wanted any more or did not succeed | `task.close` |
| `superseded` | another task replaces it, named in `superseded_by` | `task.close` |
| `unknown` | nobody can say. For tasks brought over or left behind. | `task.close` |

Who: the PM and the lead when they are in the task's chain, a PM on a task with no planner (2.2), and the owner. `task.close` is refused with `task_busy` while an assignment under the caller's is open, unless `withdraw` is true, which withdraws them first. Event: a lead closes a task while its fix is still being written, and the fix is lost from view. An open child task also refuses it (`task_busy` with the children's ids).

`task.close` with `merged` needs a task that offers a report (`conflict`, `details.reason: "has_commit"` otherwise). If the task was ever sent to review, `review_approved`, `review_independent` and `findings_settled` must pass for the report it offers now, by the rules of 5.4, else `merge_refused`. So after a CHANGES verdict there must be a new report with a new review or the lead's verification, or the task closes as `abandoned`. A report nobody was asked to review may be accepted by the lead alone, and the close record says `reviews: 0`.

When a background CI poll has already admitted a Git command for a head that is closing, `task.close` and `merge.record` wait up to five seconds for that command before answering. After five seconds the reply goes out even if Git is still busy. The close is committed before this wait.

The close record keeps what a team counts later. It covers the time since the task was last opened, except `rollback`, which runs over all of it. The core derives each field from its own records. A field without any evidence is null and is listed in `missing`; no view may read it as zero or as a pass. That goes for `commits` too: null means that nobody knows them, and an empty list that there are none, as for a report.

| Field | Derived from |
| --- | --- |
| `gate` | `result` of the required checks at the merge, with the receipts and the commit they ran on (the receipts name run and attempt), which for a stack is the integration head (5.5). `none` when the policy requires no CI or the task offers a report. |
| `first_gate` | the first final result of the required checks on any head of the task, or of a stack it was in |
| `reviews` | the number of review rounds that somebody answered. A round read in parts is one. A review that was withdrawn or ended without a verdict is none. Verifications by the lead are not counted. |
| `verdict` | the last independent review's, also when the lead accepted the fix afterwards |
| `accepted` | what let the whole of the work through: `by: "review"` or `by: "lead"`, with the receipt. A round read in parts does so only when every part stands, by the rule of the merge (5.4). The approval or the verification of one part does not, at any outcome. After a split was called off, an older whole approval counts only for the same subject. For a report, every close asks a split and a called-off split about the report offered now, by its ID and digest, as the merge does, so a report handed in again with the same text leaves `accepted` null and listed in `missing`. A close without `merge.record` reads no Git files. So at `abandoned`, `superseded` or `unknown`, parts that stand on a later head than the one their round read, through the lead's verification of a fix, leave `accepted` null and listed in `missing`. |
| `serious` | how many findings were blocking in any round, as found. Dropped ones count too. |
| `findings` | what became of those: `fixed`, `backlog`, `dropped`, `open` |
| `rollback` | one for each reopening with `regression`; 0 for a merged task without one |
| `commits` | the task's commits on the target: those of `base..head`, or the one squash commit |
| `size` | files, added and deleted lines of `base..head` (`git diff --numstat`) |
| `worker_ended_at` | the end of the last `work` assignment |

Example: a review finds four blocking points. The lead drops three, the author fixes one, and the lead accepts the fix without a second review. The close says `reviews: 1`, `verdict: "changes"`, `accepted.by: "lead"`, `serious: 4`, and `findings` with one fixed and three dropped.

The closer may type `gate`, `first_gate`, `reviews`, `verdict`, `serious`, `dropped`, `rollback` and `commits` where the core has nothing to derive them from, such as a task brought over from another tool. `typed` names them. A typed value for a field the core has evidence for is `invalid_argument` with its pointer, except `rollback`, where the higher number counts, because a rollback can happen outside ADE.

`task.reopen` takes the reason, opens the task with its last `plan` or `lead` holder, or with the caller when that one is gone (a PM may do so when the task has no planner, 2.2), and moves the close record to `earlier_closes`. With `regression: true` the merged work failed later. Receipts and findings stay, and since they are tied to a subject they count only for that subject. The review rounds start again from zero used, so a fix on a new head has its full budget. Roles that were removed at the close are not brought back; the work goes to a role as any new assignment does. A task can be reopened twenty times (`conflict`, `reopen_limit`); a task reopened that often should be a new one.

Finished workers. After a close the core removes the workers and reviewers that are done, by the automatic column of control 8. That table binds both contracts, with its reasons for keeping a role: among them `standing` for a seat the owner set up, `owner_started`, and `task_open` for a role that ever held `work` or `review` for a task that is open now, not only its latest one. Event: an author waits more than an hour for its review, or helped on a second task that closes first; the fix must still find it. To retire one role on purpose, the lead recalls or closes what it still holds and names it in `ade role reap`; a standing role goes with `ade role remove`. Sessions and dialogues stay. The worktree stays too, until the person or the automatic cleanup removes it (core-ipc 4.4.9).

### 2.7 How a fix goes round

The lead can watch results for all its tasks with `ade event wait` from its CLI session (4.2). A lead or PM in an ADE tab sees an unread mark for hand-ins or verdicts when the unread wait calls for the person (waiting.md 2).

The author returned attempt 1 and the reviewer submitted round 1. The lead dispatches the fix once, including when the author's stop is still pending:

```text
ade event wait                      verdict SHOP-12 review 1: changes, F1.1 F1.2
ade review resolve SHOP-12 F1.2 --dropped "cannot happen: the field is required"
ade task dispatch SHOP-12 --to dev-12 --for work --note "Fix F1.1"
```

1. If `dev-12` is still running, its attempt 2 stays queued with `author_running`. The core retries the pending stop on each reported turn end or confirmed idle. The tab shows the pending stop. The lead can request it with `ade role stop dev-12 --generation <n>` under its `agent.stop` grant. With owner input after the accepted return, the stop waits for the turn processing that input to end with no later unsettled input, or for the owner to confirm **Stop now**. Claude also requires confirmed idle. While pending, the stop command exits 5.
2. After the old generation ends with no survivors, the tab shows `exited`. The core advances the queued dispatch, waits for any required owner approval, then resumes `dev-12` with the attempt 2 brief. The lead does not send the dispatch again. The launch brief carries the findings through the vendor launch interface.
3. After `hand-in SHOP-12 work 2: ready`, the lead records `ade review resolve SHOP-12 F1.1 --fixed 2222222`. It can dispatch round 2 with `ade task dispatch SHOP-12 --to rev-12 --for review`. The same queue and resume rules apply to `rev-12` after its verdict. The reviewer receives the round 2 brief in the resumed generation. If the lead verifies the fix itself, it uses `ade review verify-fix SHOP-12 ...` (5.2).

Event: round 2 goes to the reviewer from round 1 while that reviewer's stop is pending. The queued dispatch must reach its next generation without another command from the lead.

The author is gone, here because its subscription ran out in the middle of the fix:

```text
ade event wait                      worker stopped SHOP-12 work 2: dev-12 at_limit
ade role stop dev-12
ade role start dev-12b --worktree shop-12 --client codex --task SHOP-12 --for work --continues dev-12 --cause limit --brief handoff.md
ade event wait                      hand-in SHOP-12 work 2: ready, 2222222
```

`continues` names the assignment the new one takes over from, with the cause `limit`, `exited` or `replaced`. Rules:

1. While the old assignment is open, its role is still the holder, although its agent has stopped. The caller is then the dispatcher of that assignment, the holder of the one above it, and may take it over once rule 3 holds. One transaction, the admission of the new assignment, checks rule 3 again, ends the old one with `taken_over` and opens the new one under the same parent. Until then, for example while the owner has not yet approved the start, the old one stays open. An old assignment that has already ended, by a return or a recall, changes nothing here: the caller is the holder. Either way it stays in the task with its generations, so its model's maker still counts as an author (5.1). When the new agent fails to start, the caller holds the task, and the next try names the same old assignment.
2. `attempt` follows 2.5: taking over an open assignment keeps the number, since it is the same fix. `continues` may also name the last returned `work`, when the review asks for changes and the author is gone; that is the next attempt.
3. The old role's generation must have ended with `survivors` `none`, which is what exit 0 of `ade role stop` says (control 2.6); else `conflict` with `details.reason: "author_running"`. Event: the limit resets at night, the first agent or a build it started wakes up and edits the same files.
4. It works in the task's worktree, with whatever the first agent left there, committed or not. The brief says what that is.

A role that stays and only gets a new session, another account or another client (`agent.relaunch`, a move, a handover) keeps its assignment and needs none of this. A handover to another client is the owner's to start (control 6.1), so a lead that needs another client takes the path above.

A task that offers a report goes round in the same way, with report ids in place of commits:

```text
ade event wait                      hand-in SHOP-20 work 1: ready, report <r1>
ade role start rev-20 --worktree shop-20 --client codex --task SHOP-20 --for review
ade event wait                      verdict SHOP-20 review 1: changes, F1.1
ade task dispatch SHOP-20 --to res-20 --for work --note "Fix F1.1"
ade event wait                      hand-in SHOP-20 work 2: ready, report <r2>
ade review resolve SHOP-20 F1.1 --fixed-in-report <r2>
ade task dispatch SHOP-20 --to rev-20 --for review
ade event wait                      verdict SHOP-20 review 2: approve
ade task close SHOP-20 --as merged
```

The merge checks failed:

```text
ade event wait                      checks SHOP-12 3333333: failed, gate, run 4889 attempt 1, receipt <r1>
```

When the cause lies outside the task, the lead reruns the failed jobs on GitHub and waits with `ade event wait --ci 3333333 --newer-than <r1>`. When it is the task's, the lead dispatches `work` as above and then either verifies the fix with `--cause ci --ci-receipt <r1>` or asks for a new review.

### 2.8 What a finished role shows

The finish of 2.2 stops an agent that did its job. Without more, its tab looks like that of an agent that failed. Event: a reviewer is stopped after "changes", resumed for round 2 and stopped again after "approve", and the person reports a session that keeps starting and stopping.

**The field.** The core puts `handed_in` (`HandedIn`) on a role's terminal when all of these hold, and omits it otherwise:

1. The role is a `worker` or `reviewer` that is not standing (control 8), and the terminal is `exited`, not `lost`.
2. The exit is not a failure: its `reason` is neither `spawn_failed` nor `core_crash`, and where the reason is `exited`, the status is neither a signal nor a non-zero code. A stop by adehq has the reason `closed`, whatever its status.
3. The role's latest assignment, by its start and whatever its purpose, is a `work` or `review` assignment that ended `returned` or `reviewed`.
4. That assignment's last generation is this terminal and generation. A person who starts the agent again after the hand-in and stops it sees a stopped agent.
5. A person's stop (`role_person_stops`) hides the hand-in only when it was recorded before that terminal's exit; a mark set later stopped nothing and the words stay. The role has no open assignment.

| Member | Value |
| --- | --- |
| `purpose` | the assignment's: `work` or `review` |
| `verdict` | for `reviewed`: the receipt's `approve` or `changes` |
| `result` | for `returned`: `ready`, `blocked` or `declined`. A review has it when the reviewer gave the task back with `task.return`. |
| `round` | beside `verdict` the receipt's `round` (5.2), so the tab and the task name one number; else the assignment's `attempt` (2.5) |
| `at` | the end of the assignment, not of the process |
| `dispatch_queued` | `true` while a next dispatch waits for the role (2.2), else omitted |
| `person_stop` | `true` while a person's stop is on record for the role, which also holds its queue, else omitted |

It goes to connections with the `agents` feature. The core publishes `terminal.updated` when the field comes, goes or changes while the terminal stays: after the exit, when an assignment opens for the role, when a person's stop is recorded or cleared, and when a dispatch for the role is queued or settled. A client that does not know the field shows the stopped agent as before.

**What the views do.** They use the words of 9.2 only while the tab has no `restore_limit`, no `refused_starts` and no wait but `unread`. A limit or a refused start keeps the look it has today. So does every terminal without the field: a failure, a stop by a person, a lost tab.

- The words stand in place of «Остановлен» wherever a role's state is named, and on the card in the middle of the tab, with the round, the time `at` and the quiet line. The project's card has two words for a verdict and for `ready`, and keeps «остановлен» for `blocked` and `declined`.
- Without `dispatch_queued` and `person_stop` the card has the quiet line. With either the quiet line is left out, and a waiting line that the tab shows today stays.
- «Показать вывод» comes first, and «Запустить» (or «Продолжить», by today's rule) is a quiet second action.
- The lines about who pays and what a start costs stay wherever they show today.
- «Обзор» gets no new row.

## 3. Role mail

### 3.1 Messages

A message goes from a role, a session, the owner or the core to a role, a session that has a mailbox, or the owner. It may belong to a task. Its text is at most 16 KiB; longer text is a report.

| Kind | Use |
| --- | --- |
| `note` | default: a status, an instruction, a fact |
| `question` | needs an answer. A question to the owner stays in the overview's waiting list while it is open (3.6), and puts its task on `owner` (2.5). |
| `answer` | replies to a question (`reply_to`); the question is then answered |
| `notice` | from the core only, with `notice.event` saying what happened: `dispatched`, `hand_in`, `verdict`, `withdrawn`, `worker_stopped`, `worker_started` and `worker_warning` (2.4), `unanswered`, `unread` and `answered` (3.6), `ci_final`, `ci_stalled` (5.3), `reassigned`, `closed`, `mail_failed`, `dispatch_settled` (7.4), `recovered` and `recovery_failed` (recovery.md), `strictness_changed` (strictness.md 5). It carries the journal number, the assignment, the receipt, and for a hand-in or a verdict the commit or report, so nobody has to read the text to tell a hand-in from a worker that stopped. |

Who gets a notice: `hand_in`, `verdict`, `worker_stopped`, `worker_started` and `worker_warning` go to the dispatcher; `unanswered` to the PM, `unread` to the PM or the worker's or reviewer's dispatcher (3.6), and `answered` to the task's dispatcher (3.6); `dispatched` and `reassigned` to the holder they are about; `withdrawn` to the holder whose assignment ended and to its dispatcher; `ci_final` to the `lead` holder, else the `plan` holder, and a failed one also to the author and the PM (below); `ci_stalled` to the same three; `closed` to the holders of the chain other than the one that closed it; `mail_failed` to the sender; `recovered` and `recovery_failed` to the PM the role's recovery policy names, else the project's one `pm` role, written in the transaction that closes the episode. These two are about a role, not a task: `task_id`, `n`, `assignment_id` and `receipt_id` are null and `subject` and `result` absent, and the text names the role, the cause and, on a give-up, the reason. Without a live PM the recovery history records `no_recipient`. The owner hears of a give-up through the notification channels, with no owner role-mail row. When the role held an open `work` or `review` assignment, a `recovery_failed` also goes to its dispatcher, unless that is the same PM: it was told that the role would go on by itself (2.4). `strictness_changed` goes to each role at work whose own step changed, also to a project's one agent; the same four fields are null, since it can be about several tasks. It is the one notice whose text the core rewrites while nobody has read it, and that it closes unread (strictness.md 5). A `task.reassign` leaves it with its role. For `dispatch_settled`, the result goes to the original dispatcher even if it withdrew its own queued request. For other events, nobody gets a notice of what they did themselves. One operation sends each recipient at most one notice: a recall that ends several assignments names to each the one it held, else the one it gave out, and a close with `withdraw` sends `withdrawn` to those whose assignment it ends and `closed` to the others. Event: the PM recalls a worker, and the lead who waits for that worker's return would wait for ever. Where the recipient is the owner, the window shows the fact and no message is written. After a `task.reassign` they go to the new holder.

CI that needs somebody (5.3). The author is the holder of the task's last `work` assignment, ended or not, while that role exists. The PM is the one the author's recovery policy names, else the project's one `pm` role, as for `recovered`; its notice belongs to no assignment, so `assignment_id` is null. A role that is two of the three gets one notice. A failed `ci_final` comes once per attempt and recipient, and its text names the failed check and links the run: `CI failed: <check>. <link>` (or `CI failed: <check>.` without a run). A passed `ci_final` reads `CI passed.`. When the run is known to have more than one attempt on the commit, the letter names its attempt and links the run: `CI failed: <check> (attempt <N>). <link>` or `CI passed (attempt <N>). <link>`. When two runs turn red within one reading, one notice names one of them, the one with the newest failed check, and the task page shows both. A `ci_stalled` comes once per stall and recipient, with `n` null, the commit in `subject`, `result` `not_started` or `no_change`, the run and attempt in `run` when the check has one, and the text `CI check <name> has not started for N minutes. <link>` or `CI check <name>: no change for N minutes. <link>`. Event: a job waits for a runner that never comes, and the task shows "running" for the rest of the night.

The core writes one `note` of its own too: the owner's answer to a role whose command has ended (control 5.2). It belongs to no task, and it is delivered, repeated and confirmed as any note.

Addresses: a role by id or key, a session by name, `dispatcher` (the role or session that gave the caller its open `work` or `review` assignment), or `owner`. When the owner gave it, `dispatcher` is refused (`conflict`, `details.reason: "no_mailbox"`), and the agent returns the task as `blocked` instead, which the owner sees in the window.

Who may write to whom, beyond the sets (`permission_denied`, `details.reason: "outside_scope"`, and `self` for a message to oneself):

| From | To |
| --- | --- |
| set `worker`, `reviewer` | roles in the chain of a task they hold, and whoever leads them (scope L of control 4.2) |
| set `lead`, `duty` | every live role and session of the project |
| set `pm` | every live role and session of the project, and the owner |
| the owner | every live role and session of the project |

Besides the rows above, a worker or reviewer can send a reply note or answer without a task by supplying `reply_to` and addressing the stored sender of that letter. The letter must be in the same project and addressed to the caller. The sender must be a live role or session. A role key resolves to the original sender's role ID, so a replacement under the same key cannot receive the reply. The core checks the address again under the store lock before it admits the reply.

A session has the row of its set. Only the PM writes to the owner, because the PM is who the owner talks to. A question that nobody answered reaches the owner through the core (3.6). Event: five workers each put a question on the overview that their lead could have answered.

A core that does not know the event of a stored notice, because a newer one wrote it, gives the letter with its kind and its text and with `notice` null, and the letters beside it as ever. Event: a new build turned out bad, and somebody installed the one before it.

Messages stay inside a project. `origin.installation_id` is the installation the message was written on (core-ipc 7). Every message has it from the first version, so messages that another installation forwards later fit the same record.

The core sets `sent_at`. Text typed by agents carries no time of its own (3.5).

The core assigns `owner_source` when it admits an owner's message. An owner admitted via `peer` gives `computer`. Paired browser admissions via `phone-session` (LAN) or `remote-session` (relay) give `phone`. An absent field means the source is unknown or the sender is outside these owner admissions. Older messages omit it. The sender supplies no source or device identifier in `mail.send`. A permitted retry returns the original message and source.

### 3.2 Delivery states

| State | Meaning |
| --- | --- |
| `queued` | stored, and no running agent has it |
| `delivered` | the text was in an answer to `mail.inbox` or `event.wait` that the core wrote to a connection of the role's live generation, or of the session. A queued dispatch's launch holds its notice here with zero deliveries until the client proves it took the brief or the first turn or generation ends without proof. |
| `acked` | the role confirmed it with `mail.ack`, or replied to it. A question is also confirmed by an answer from anybody (3.6), and by no other reply of somebody it was not sent to |
| `failed` | it will not arrive: the role was removed, or it was delivered three times and never confirmed. If the start the dispatch notice was written for failed, the assignment records `start_failed` and the notice has a null failure reason. |

Rules:

1. `delivered` belongs to the generation that received it. When that generation ends before the confirmation, the message is `queued` again for the next one. Event: the agent reads its inbox and hits its limit or is replaced before it acts. A session has no generation, so for it only rule 2 applies.
2. A message not confirmed within `mail_lease_ms` (`config.toml`, 600,000) of its delivery is `queued` again. After the third delivery without a confirmation it is `failed` with `not_acknowledged`. Event: the agent's context is compacted right after it read the message.
3. A `notice` is `acked` on delivery and never comes again, with the exception below: the journal holds its fact. After a compaction or a restart an agent finds where its tasks stand with `ade task list --mine`. When a role gets a fresh session (a new start, a handover), a `hand_in`, `verdict` or `worker_stopped` that its previous generation received within `mail_lease_ms` of its end is `queued` once more. A resumed session has the text in its conversation, so nothing is repeated there. Event: a lead hands over its seat a minute after it has read a verdict.

   The exception is a notice that a wait took while the agent stood idle. The turn that the end of the wait begins says only that a command has finished (3.3), so the conversation does not have the notice yet. It stays `delivered` and becomes `acked` when a turn that began after the delivery has ended with a `Stop`, or for another client with its report of an ended turn, or when the role confirms it with `mail.ack`. A turn cut by a limit or an error does not count. When the generation ends first, the notice is `queued` again, for a resumed session too and however long ago it was delivered. The state `delivered` is the stored fact, so a restart of the core changes nothing; the lease of rule 2 does not run for a notice. Event: a lead reaches its limit in the very turn that its waiting command started, before it has read what the wait brought.
4. When a role's message becomes `failed`, its sender gets a notice. A failed notice causes none.
5. The owner's messages are shown by the window and the phone, which confirm them with `mail.ack` once the owner has opened them.
6. Order: an inbox is read oldest first. Nothing promises an order between two senders.
7. While the answer of a wait is being written, no other wait gets its messages. `mail.inbox` shows them already, except those that this write confirms. Event: an agent reads its inbox right after its wait has ended.
8. Before counting unread mail at `Stop`, the core gives delivery claims of this role and generation up to 400 ms to settle. Mail still queued when counted is unread.

### 3.3 How a message reaches an agent

The core stores mail before signaling the recipient. `delivery.reach` reports how an unread message can reach it now:

| `reach` | Meaning |
| --- | --- |
| `waiting` | A recipient has an open `event.wait` that takes this mail. The wait gets the message. |
| `nudge` | The live generation has a qualified wake transport (adapters 6.6). It can receive a request to check its mailbox. |
| `on_read` | The mail stays queued for the recipient's next authorized inbox read or wait. |
| `stopped` | The role has no live generation or the session ended. The message waits for the next recipient. |
| `owner` | The window and phone show the owner's mail. |

`delivery.kept` says why a queued letter waits for a role's agent at rest although adehq would bring it (accounts.md 1.7). It is absent for every other letter.

| `kept` | Meaning |
| --- | --- |
| `key` | The agent's work may be billed to an API key. The letter comes once the plan pays again or a person lets the agent go on. |
| `unknown` | Nobody can say who pays for the agent's work. The letter comes as above, or once the client has named the plan. |
| `asking` | The client was asked who pays, and has not answered for 3 seconds. The letter goes after its answer, or `key` or `unknown` takes the place of this value. |

The sender learns the reason and no more: no file, variable or account. The client is asked when its last word is older than 65 s, also before an ordinary letter on the plan. Nobody hears of that question where the answer is quick: before the third second the letter is queued like any other, without `kept`. At that second one `mail.updated` brings `asking`. With `key` and `unknown` the `reach` is `on_read`, since an open wait hands nothing over. `mail.updated` comes for each waiting letter when the reason comes, changes or goes. `ade mail send` prints it as a sentence that also says not to send the letter again. Event: a lead writes to a worker whose sign-in has become a key, hears nothing, and writes the same three times more.

`mail.send` and `task.dispatch` answer with what became of the letter: while the client is being asked they wait for its answer, 3 seconds at most, and then say `asking`. The letter or the task is stored before that wait, so a connection that is cut meanwhile loses nothing, and the same `op_id` gives the same letter. No lock is held, and other requests of the connection are answered in the meantime, so this answer can come after theirs.

A person's answer to the agent's own question is a letter too, but the person decides on it with the button in front of them. That is a `mail.send` of the owner with `kind: "answer"` to an open question, and a `proposal.verdict` (owner-pages.md).

- While the agent's client does not say who is signed in, its tab has `payer_unanswered` with the id of that silence, also while nothing waits for it. The page then says beside the button that it is not known who is signed in and that the turn after the answer may cost money. The send names that id as `held_shown`, only where all of the line had been on the screen for half a second as the press began: not cut off at any side, at any zoom, nor under the keyboard, the head of the page or a message of the window. The half second begins anew once the line was covered or the page hidden. What was read belongs to that one press: one that is dropped leaves nothing to the next, and a shortcut in the field looks for itself.
- The core lets this one answer through while the same silence stands: into an open wait, or as the notice of a dialogue. Everything else that waits there goes on waiting, and the next letter is held as before. In the turn that the answer begins, the agent can read its mailbox as in any other turn.
- Without `held_shown`, with that of another silence, where another payer is known, and where nobody is signed in or the sign-in has expired, the answer waits as any letter does. Event: the client falls silent while the finger is on the button.
- An answer that waits comes back with its reason, where the caller knows `letters_held`: `kept`, for a message in its `delivery`, and `letters_held` as the tab of the agent has it. The page says that the answer is saved and what brings it to the agent.
- The answer is stored before any of this, so it is never lost, and it comes once. Which line was read is kept only with the running session: after a restart of the core or of the agent an answer that has not come yet waits as any letter does.

A notice carries a mailbox reference or unread count. The reader uses `ade mail inbox` and `ade mail ack` or an ADE MCP tool with the same caller and scope. A turn-bound hook can expose a mailbox instruction as context or a client notice at its own callback. A hook that only runs at a turn boundary offers `on_read`. Never type a notice, payload or pointer into a PTY (control 7.2).

The task brief tells the agent to put each suggested command in a shell-labelled code block and say where to run it. For mail with `owner_source: phone`, the brief and the human-readable inbox and wait commands give this guidance. “The owner may be away from the computer. Include the relevant details here. If a step requires the computer, say what it needs and ask whether the owner can reach it.” The source describes the individual message. Handover excerpts carry the message text, and an authorized inbox read can recover its original source. Handover supplies no device context for the new generation.

The queued unread flag is `unread_mail: true` on the terminal, or on the role while it has never started. `unread_mail_count` beside it is a positive integer. On a terminal it counts the queued messages that no open wait is about to take, or the letters in the unread row carried through a first mailbox message until delivery (waiting.md 2). On a role that never started it counts all its queued messages. The terminal also has `unread_mail_from_owner` when `unread_mail` is true. It is true when at least one counted message came from the owner, including from a paired phone, and false otherwise. A core older than either field may omit it (core-ipc 2.6). Viewing a mark leaves delivery as it was.

Without a wake of its client, an idle running role keeps mail `queued` with `reach: on_read` until it chooses to read or wait (4.2). This includes hand-ins and verdicts addressed to a lead or PM inside ADE. An already open authorized wait can take the mail. Viewing the unread mark leaves the message unread. A person's admitted Start or Continue of a team role that keeps an open wait in Claude Code, Qwen Code or Antigravity carries one first message when letters are queued. It says to read the inbox, confirm the letters and open one wait. An admitted brief, reset line, recovery line or account move that already sends a message carries the same instruction once when mail is queued. Account, limit and payer checks still apply. With no queued letters, a launch without a first message starts no turn. Existing wakes in a dialogue, on OpenCode and through the role's open wait continue to work (below). Dispatch can use the separate launch path of 2.2. For a running role that stands idle without a wait, the owner can press «Дать прочитать» / “Have it read them” in the header or an Overview. The guarded same-session, same-account relaunch passes the mailbox message by the vendor launch interface (control 7.1). An open wait that covers the letters or letters already taken settle the request on the running generation.

When the regular look finds a deaf, idle Claude Code terminal of a team role that keeps an open wait, queued letters can wake its current generation. The session must be verified and at rest, with no first message, no turn and no physical input in this generation. Clearing the input line does not reset its write history. A silent window restore qualifies under the same conditions. An open wait takes the letters first. A move, the person's Stop, a project pause, a return stop, a dispatch, a closing window or an active recovery episode excludes the automatic wake.

The core takes at most one attempt for a generation and its newest queued letter, with one attempt in flight for the source. It records the attempt in memory when claimed, including attempts that end in refusal. A later look at the same letters creates no second attempt. A newer queued letter can qualify during the same generation. The proof runs outside the store lock. It requires an affirmative current reading of available room and proof that the same account pays entirely by subscription. A key, possible extra charges or an unknown payer blocks the wake. The unattended gates respect the project's threshold even below the provider's full limit. Account ceiling and shares still apply. The wake offers no spending or limit question and uses no threshold override.

Before stopping, the core checks the source, wait, room and payer again and fences the writer with physical input still at zero, the same write stamp and no draft or queued input. It starts only after the source stop is confirmed and the current room and payer pass again at admission. A person's Stop, a project pause or a closing window cancels a pending replacement before admission. For a window close with restore, the role remains on the restore list from the start of the stop until the replacement is recorded. On reopening, the window can restore the same session once, silently, with the letters still queued. The ordinary check can then wake that generation. When a mailbox resume is admitted it passes one instruction to the same session on the same account through the vendor launch arguments. The turn uses subscription room within the standing limits. The core types nothing and does not refocus the role.

Before the source stops, a refused wake leaves the ordinary unread row and the mailbox press where offered. When the core confirms it stopped the source to read letters, it saves that fact with the generation end in the existing launch record before attempting replacement. The row stays away while that attempt is in progress. If neither the replacement nor a window restore brings the role back, the letters stay queued and its existing work row offers «Запустить» / “Start” immediately, including after an interrupted restart (waiting.md 2). Qwen Code and Antigravity use the mailbox press for a deaf idle terminal.

Event: an idle standing role has queued mail and the owner needs to know why it has yet to respond.

Event: relaunching an idle tab to deliver mail can destroy the owner's unfinished draft.

What this means for a lead, when a worker finishes, asks or stops (2.4):

| The lead at that moment | What happens |
| --- | --- |
| has an `event.wait` open, idle or in a turn | the wait takes the notice at once, and the agent goes on with it when its client wakes it (below) |
| works, without a wait | the notice is stored; the lead gets it with its next inbox read or wait. In a dialogue the core starts a turn for it when the running one is over. While the turn runs nobody else is told of an unread result or stop, for an hour at most; a question goes up by the clock all the same (3.6) |
| stands idle in a dialogue | the core starts one turn that says there is mail, at once. An unsent text in the composer stays as it is |
| stands idle on OpenCode, without a wait | the core gives the tab's own server one line that says there is mail, once the person has done nothing there for ten seconds (below). An unsent text stays as it is |
| stands idle in a terminal of another client, without a wait | the regular look can wake an eligible silent Claude Code generation by the guarded resume above. Otherwise the notice stays queued. The Overview row opens the role's Letters and offers the mailbox press where available (waiting.md 2). Section 3.6 still governs who is told |
| stands at a limit or waits for the person | the same. When its tab already shows this to the person, an unread result adds its row and no second notification (3.6) |
| is stopped, or starts again | mail stays with the role. An admitted Start or Continue by the person, including on another account, carries the mailbox instruction for an eligible role with queued mail. A silent Claude Code generation, including one restored by the window, can subsequently wake by the rule above. The letter stays queued until the recipient takes it |
| was replaced: `task.reassign` | it goes over with the tasks, and so do open questions it has read (2.2) |
| was removed | its workers' assignments were withdrawn with it, and each holder was told (2.2) |

A notice is one stored row, and an answer that is being written holds it, so two waits never get it twice (3.2). So the lead hears at once in a dialogue or with an open wait, and on OpenCode after a short pause. An eligible silent Claude Code generation can also resume for queued letters under the checks above. Section 3.6 governs what stays unread.

**The open wait of a role in Claude Code's terminal.** It is for the sets `pm`, `lead`, `worker`, `reviewer` and `duty`: others in the team write to them at any time. The single agent of a project (set `agent`) has no team and keeps none, and neither does a dialogue, which the core wakes itself. Recorded with 2.1.357: an idle session begins a turn by itself within two seconds after its background `ade event wait` ends, and an unsent text in the line stays there, unsent and unchanged. The turn's prompt only says that the command has finished, not what it brought, and the wait is over then. So such a role is told three things (2.3): keep one wait open, when it ends read what it brought and confirm it, start it again before the turn ends. It is exactly this command, so that ADE knows its own wait among the client's background work.

A text can be forgotten, and a role without a wait is deaf. The core therefore looks at each `Stop` of such a role, except in Antigravity CLI (below):

1. `background_tasks` names ADE's own wait, or the core has one open for the role: nothing happens.
2. Neither, and ADE has not asked in this turn yet: the hook answers with `hookSpecificOutput.additionalContext`: "You have no open wait, so you will not hear your messages. Start it now in the background: ade event wait". Claude Code goes on in the same turn with that text ([Stop decision control](https://code.claude.com/docs/en/hooks#stop-decision-control)). This `Stop` ends no turn: the state stays `running`, and nobody is told of a finished turn. With unread mail the text says so and how to confirm it: "You have 2 unread messages. Read them: ade mail inbox. Confirm each: ade mail ack <id>. Then start your wait in the background: ade event wait".
3. Neither, and ADE has asked in this turn: nothing happens. ADE asks once per turn and never holds an agent twice.

The core remembers in memory that it asked, until the next prompt begins a turn. The hook's field `stop_hook_active` does not say it: it is also true when another `Stop` hook has continued the turn. Event: a hook of the owner sends the lead on for a last check, and the wait ends during it.

The role shows «не слышит сообщения» (9.2) when it really stands without an open wait: it is in no turn, and for 60 s its client has reported nothing and its tab has put out nothing. That holds after an unanswered request, after a turn that ended by Escape or an error, and after a start without a turn. A `Stop` alone does not prove it, since another hook can continue the turn. It goes when a wait opens or a turn begins. On the wire it is an optional `deaf: true` on the terminal, present only while it holds. By itself it is no wait of the person and gives no notice; with an unread letter it is one (waiting.md 2, `unread`), and what the role does not read goes up by 3.6. When the core does not answer the hook in time, the turn ends as it would without ADE. The core does not ask when a stop of the role is pending. A worker or reviewer that the core stops after its accepted return (2.2) therefore gets neither the request nor the mark: it has nothing left to hear.

The core does not ask an agent that a move is about to take away (accounts.md 5.4). The agent that the move has started on the other account stays, so it is asked also before the move is done, which can wait for the launches of other roles in the project.

Recorded with Claude Code 2.1.357 and a stand-in for the model: a role that was asked started the wait, and the next `Stop` named it; one that ignored the request ended its turn with the second `Stop`; no new `UserPromptSubmit` came in between; a draft in the line survived the wake and the request, and Enter then sent exactly it. `decision: "block"` works too, but the agent sees it as an error of a hook.

The wait of such a role has no deadline (4.2).

This wait is no work of the agent: it holds back neither the notice of an ended turn nor a warning (2.4), nor the reaping of a finished role (control 8). One with `--task` or `--ci` does.

**The same in Qwen Code's terminal.** For the same sets, with the same three lines. Recorded with 0.31.0 and 0.31.1 and a stand-in for the model: the end of a background command begins a turn of an idle session within 0.2 s, and an unsent text in the line stays, unsent, and can be typed on. The notice that begins the turn has the end of the command's output, so the agent sees there what the wait brought. Three things differ, and the core goes by them (`agents/open_wait.rs`, `Wakes`):

1. A `Stop` names no shell command. The core knows the open wait only from its own list. One that the agent has just begun can still be on its way, so before it asks, the core looks for it for half a second and goes on as soon as it is there.
2. The client reports no begin of a turn that it began itself: no `UserPromptSubmit` comes. ADE asks once for each `prompt_id` of a `Stop`. The turn that goes on after the request keeps its id, and `stop_hook_active` is true there ([source](https://github.com/QwenLM/qwen-code/blob/v0.31.1/packages/core/src/core/client.ts#L6463-L6483)); that field is also true after another hook, as in Claude Code. A `Stop` without an id, or from an `ade` that does not send it, is not asked. A core from before this refuses the request with the id, and the turn ends.
3. The state is the core's own. When it ends the wait of a role that stands at its prompt with an answer, the role is `running` from there to its next `Stop`. When no turn comes, because a dialog of the client is open for example, the role stands again once its client has reported nothing and its tab has put out nothing for 60 s, and then it is `deaf` until it has a wait again.

The client escapes `<` and `>` in the words of a hook ([source](https://github.com/QwenLM/qwen-code/blob/v0.31.1/packages/core/src/hooks/types.ts#L618-L625)), so the request there says "ade mail ack ID". Not covered: a turn that another command of the agent began, or that waited behind a running turn, shows `waiting_input` until its end. Linux only: nothing was run on Windows or macOS.

**The same in Antigravity's terminal.** For the same sets, with the same three lines. Recorded with 1.5.32 and 1.6.4 and a stand-in for the model: the end of a background command begins a turn of an idle session within 0.1 s, the notice has the command's output, and an unsent text in the line stays, unsent. The client reports the begin of that turn (`PreInvocation`), so the state follows its reports. What differs:

1. ADE asks for nothing at a `Stop`. The client runs the `Stop` hooks one after another, ADE's first, and after the first `continue` it calls none of the others; at the next `Stop` `continuationActive` is `true`, where a check written by the vendor's advice stays silent. Event: a person has the client run their linter before each end of a turn, and an answer of ADE's would silence that check in every turn in which it asks.
2. So the texts that begin a turn say it. After the three lines of the launch these are two, each once in its turn. What `ade event wait` prints with a letter ends, after an empty line, with "This letter ended your wait. Before you end this turn, start it again in the background: ade event wait", or "These letters ended your wait." and the same (the field `note` of the answer, 4.2). And where a turn begins without an open wait, ADE's `PreInvocation` hook adds to the first call of the model: "You have no open wait, so you will not hear your messages. Before you end this turn, start it in the background: ade event wait". It adds nothing where the launch or a letter has just said it, and nothing to the later calls of a turn, since what a hook adds stays in the conversation. Nothing here prolongs a turn or costs another call of the model.
3. An agent that does not follow the text ends its turn without a wait. It is `deaf` after a minute, and the begin of its next turn tells it again.
4. `fullyIdle: false` comes beside the wait as beside a command or a subagent. It counts as work until the status line says `idle`. From there the role's own wait is no work, unless that line names a subagent that is `running`; other commands are found among the tab's processes. Each such line is read anew, since the first one after a `Stop` does not name a subagent yet: the one that does came 0.35 s later. A subagent that has ended stays in the list as `completed` and is no work. When a line says that only the wait is left, the core checks the bounds of the account at once (accounts.md 4.4). Event: the account reaches its ceiling while a lead works; the lead stops at the end of its turn, not an hour later.

Not covered: a timer of the client's own (`schedule`) beside the wait was not recorded. Linux only here too.

Events: a lead reads a hand-in, answers its worker and ends its turn. Nobody can wake it any more, and the next hand-in waits for the PM. A worker asks its lead in plain text and ends its turn. The answer lies in its mailbox, and the work stands until a person writes in the tab.

**The wake of an idle agent on OpenCode.** It is for the same sets. The tab has a server of its own (adapters 6.8), and the core gives it one line: "adehq: You have 2 unread messages. Read them: ade mail inbox. Confirm each: ade mail ack <id>." It says that there is mail and how to read it, and nothing of a letter, its sender or its task. The person sees "adehq: unread mail" in the client. Nothing is typed into the terminal.

The line goes out when all of this holds, looked at four times a second:

1. The agent stands: no turn runs, no permission or question is open, and its last turn ended by itself. After an error the core sends nothing until a later turn has ended well, since OpenCode does not say whether the error was the account's limit. An agent that was started with a first message has ended that turn. One that was taken up again without a message, as after a restart of adehq, may be woken at once.
2. The person did not stop it. After Escape in a running turn nothing goes out until a later turn has ended well. A "no" to a request is no stop: it answers that one request. OpenCode tells of each "no" with the session that asked (adapters 6.6), and it counts only for the turn of that session which it ends: Escape after a "yes", after a "no" to a subagent, or after a "no" that the agent went on from is a stop. While a request is open, Escape in the client is its "no".
3. The person has done nothing for this agent for ten seconds: no key in its tab, from whatever window or phone, and no answer to one of its requests, wherever they gave it. After a "no" they often type at once what to do instead, and that goes first, also when the letter came before the "no". An unsent line holds nothing back.
4. Nothing else brings the letter or ends the agent: no open wait that takes its mail, no move, handover, pending or kept stop or accepted return, no reached ceiling, no stop of the core, and no line of the recovery that still has to go out (recovery.md). A session that was only brought back with its window waits for a person where something else than the plan pays (accounts.md 1.7).
5. The server says the same when it is asked right before, and no `/undo` is staged there. Otherwise the core looks again after five seconds.

One line covers all letters that are queued then, and none of them is announced again in this generation, whether the agent reads them or not. When the call fails or gets no answer, it may still have arrived. So the same line goes once more after a minute, with the same message id, which OpenCode takes only once, and a letter that came since gets a line of its own. After that the letters wait as for any other client: `queued`, with the unread mark, and 3.6 tells the PM and then the person. `reach` stays `on_read` and `nudge` stays null.

Event: a lead on OpenCode has ended its turn, its worker hands in, and the work stands until a person types in the lead's tab.

The persisted message id, stable role and project scope govern delivery. A wake attempt belongs to the verified live generation. One notice may cover the queued messages. Coalesce attempts within the existing one-minute cooldown and stop when a qualified path disappears, a wait takes the mail or the recipient changes generation. A vendor receipt can settle the notice attempt. Only the completed authorized inbox or wait response advances mail to `delivered`; the recipient's ack or reply advances it to `acked`. A send to the transport, a prompt hook report or a turn completion is insufficient for either state. The delivery lease of 3.2 starts on delivery.

Event: a Qwen notice reported as `delivered` by the vendor can later expire before the agent reads the ADE mailbox.

Keep the existing nullable `nudge` field for wire and store compatibility. A new wake uses `pending` while it awaits evidence, `confirmed` only on a qualified positive receipt for the notice, `unconfirmed` for an unknown or interrupted attempt, and `no_source` when the transport offers no receipt. With an unsupported, disconnected or disabled adapter, mail stays queued until the recipient reads it or a wait takes it.

### 3.4 Operations

- `mail.send` stores the message and returns it with its `reach`. `ade mail send --wait <seconds>` then waits with the `delivered` condition of 4.1 and prints the state it ended with. The receipt refers to the authorized reader's delivery of the stored message.
- `mail.inbox` (a role, or a session with a mailbox) returns the caller's messages that are not confirmed, oldest first, up to `limit` (20), and marks the queued ones delivered. Reading again returns the same ones until they are confirmed. `more` counts the rest.
- `mail.ack` confirms messages by id. Confirming twice is not an error. Another role's message gives `permission_denied` (`outside_scope`).
- `mail.list` is the read for the UI and for a lead who looks at a task: the messages of a task, a role, a session or the owner, newest first. It changes no state.

`RoleMessages` (handover 6) returns a role's messages that are not confirmed, oldest first, without marking them. They stay in the mailbox, and the new agent confirms them itself.

For a line comment the client must negotiate `task_diff`, refresh the comparison, and send `task_id` and `expected_task {assignment_id, base, head}` with `mail.send`. Include the file, side, line and revision in the message. Never retry a refusal as unguarded mail. After checking for a replay, the core compares the open task, current assignment and resolved recipient under the journal lock. A pinned assignment must match both commits. A review assignment requires a pin. For an unpinned plan, lead or work assignment, any applicable merge member or latest review subject (as updated by its latest verification) for the current head must match both commits.

When an unpinned assignment has no stored subject for the current head, the core verifies the registered branch, head and comparison base by 1.3 under the repository turn. A target with more than one merge base is ambiguous. Git runs outside the journal lock and the LAN admission pass. Before writing, the core checks for a replay again and rechecks authorization, task, assignment, recipient and comparison inputs under the journal lock. A mismatch gives `conflict` with reason `changed`. An address that no longer resolves gives the usual address error. A moved Git tip gives `stale_head` and an unreadable checkout gives `unavailable`. Ordinary sends and replay of an accepted operation require no Git reads.

### 3.5 No future times

A role may not report something as past with a clock time that has not come yet. Agents write times from memory, the time is sometimes wrong, and the next role plans with it. The core compares with its own clock when the message arrives and refuses with `future_time` and `admitted: false`. The error carries `time`, `stamp`, `pointer` and the one-based `line` and character `column` of the first refused time. The message gives that position and shows how to write the time as a deadline.

The check covers `text` of `mail.send`, `body` of `task.comment`, `summary` of `task.return`, and `note` and `why` fields from a role. A session follows the rule as a role of its set does (7.3). The owner's text, task titles and descriptions, `words`, findings and reports are exempt.

1. Left out: text inside closed «», “” or "" on one line, and Markdown code. A quote is somebody else's claim.
2. A time is `HH:MM` from 00:00 to 23:59, with optional seconds, not touching another digit or colon.
3. Zone: `Z`, `UTC`, `UTC+h`, `+hh` or `+hh:mm` directly after it, else the computer's local zone.
4. Day: a date directly before or after it (`2026-12-12`, `12.12`, `12 Dec`), else the day that puts the time between 18 hours before and 6 hours after the stamp.
5. A time up to the stamp's own minute passes.
6. A later time passes when a word in the same clause announces it. There are two sorts:
   - A schedule word names a time that is set: ETA, due, deadline, expected, estimated, resets, ends, timer; срок, сброс, ожидается, таймер. It passes whatever stands before it, also directly after the time (`13:00 reset`), unless a past-event word follows it there (`timer fired`).
   - `дедлайн` also announces a deadline when the clause contains no unnegated past-event word.
   - A relative word only places the time: until, by, before, after, at about, around, next, will, plan; до, к, после, около, примерно, будет, план, не раньше, не позже. It passes only when no past-event word stands before it in the clause, because `finished after 10:40` still claims that something is finished.
   - Past-event words: started, sent, finished, done, merged, closed, stopped, passed, failed, ran, written; начал, отправил, закончил, готово, влил, закрыл, остановил, прошли, упал, запустил, with their inflected forms. A negated one (`not finished`, `не закончил`) is none.
   - The end of a range passes when its start did.
7. A later time also passes in either of these forms when the sentence contains no unnegated past-event word.
   - A counting or limit word (`counted`, `bound`, `limit`, `считая`, `предел`, `граница`) precedes a time that has already come. The connector (`that is`, `so`, `то есть`, `значит`, `итого`) comes right after that clock, with an optional comma, and directly before the later time.
   - A question asks permission to continue past the time. It starts with `may`, `can`, `could` or `можно`, and puts the time directly after the continuation phrase, as in `May we go on past 15:24?` or `Можно ли продолжить позже 15:24?`.
8. Any other later time is refused.

| Stamp 10:20, local zone UTC+2 | Result |
| --- | --- |
| `merged at 10:18` | passes |
| `merged at 10:40` | refused |
| `gate started 10:12, ETA 10:40` | passes |
| `finished after 10:40` | refused: `after` is relative, and a past-event word stands before it |
| `merged, next gate ETA 10:40` | passes: `ETA` is a schedule word |
| `resets 13:00` and `13:00 reset` | pass |
| `sent 08:19 UTC` | passes: it is 10:19 local |
| `he wrote "done at 11:00"` | passes: a quote |
| `отправил в 10:55`, `буду к 10:55` | refused; passes |
| `23:58` at stamp 00:02 | passes: two minutes to midnight yesterday |

The word lists and the tests of this table live in `crates/ade-core/src/tasks/clock_claims.rs`.

### 3.6 When nobody answers or reads

Contract of ADE-492, built with ADE-523.

A question is open until it is answered or the assignment ends that its asker held when it asked: by a return, a recall or the close of the task. A question from somebody who held none is open until it is answered. This one condition decides the steps below, the row in the waiting list and the status `owner` (2.5). A reply to a question that is no longer open is an ordinary message: an answer that comes too late is stored as a `note`, and nobody gets `answered`. A question to the caller's dispatcher that names no task gets the task of the assignment by which the core found the dispatcher.

Two things go up to the next one when they stay where they are:

- an open `question` about a task from the holder of a `work` or `review` assignment to its dispatcher;
- a `hand_in`, `verdict` or `worker_stopped` that nobody has read: it is `queued`, or still `delivered` because an idle wait took it and no turn has ended with a `Stop` since (3.2 rule 3). Its task is open: what happened to a closed one keeps nobody waiting.

The project's PM is the one the recovery policy names (recovery.md), of the asker for a question and of the dispatcher for unread events, else the only role with the set `pm`. With several of them and no policy, step 2 falls away as without one.

| Step | Who | When | How |
| --- | --- | --- | --- |
| 1 | the one who gave the task | when it is sent | the message itself (3.3) |
| 2 | the project's PM | 15 minutes later, by the clocks below | a notice: `unanswered` with the question in full, or `unread` with the role and the number of its unread events |
| 3 | the person | 15 minutes after step 2 | a row in the overview's waiting list and one notice over the channels of core-ipc 4.9. A question is answered in the row; an unread one opens the role's tab, or for a session from outside the task |

The two kinds use the clock differently:

- A question goes up by the clock, also while the one who was asked is in a turn: the worker stands and waits for the answer.
- An unread event does not go up while its dispatcher is in a turn, since an agent at work reads it afterwards. The core does not see the turns of a session from outside, so for one the 15 minutes run by the clock. The 15 minutes of either step start anew at the end of the turn. 60 minutes after the oldest unread event was stored, a turn holds nothing back any more: step 2 comes at once, and step 3 comes 15 minutes after step 2. Where step 2 falls away, step 3 comes at the 60 minutes. Event: a lead works for two hours in one turn and never looks at its mail, while a finished worker stands. The end of a turn is the time the client reported for it, or `state_since` for a client that reports none, or the end of the generation when that ended the turn.

An event that was read and comes once more for a fresh session (3.2 rule 3) counts as stored when that session starts, and as a new case. One that nobody has read keeps its time. It comes again only once, so further fresh starts move nothing. Event: a lead reads a verdict in the evening, its session ends, and a fresh one starts the next morning.

After an unread wait of a worker or reviewer has stood for five minutes, the core gives one `unread` notice to the reachable dispatcher of its open work or review assignment. A role is reachable with a live generation, and a CLI session with an open mailbox. Without a reachable dispatcher, the project's live PM gets the notice. Without either, the person sees the unread wait and gets its notice (waiting.md 2 and 4). A notice raised from a dispatched assignment names that assignment. A change of dispatcher before the notice is due uses the current assignee's dispatcher. The same letters are told once to a mailbox. If the one already told becomes unreachable and the letters are still unread, the person sees the wait on the next look and can receive their own notice. A strictness-only letter to a worker or reviewer gives no notice. The earlier steps for unanswered questions and unread task results remain separate.

The person gets no second notification about the same matter. When step 3 comes for an unread event while the dispatcher's own tab has a wait (waiting.md 1), at its limit or because it needs the person, the row is added and no notification is sent, then or later: they already know that this role does not read. When that wait is `unread` and addressed to the person, its row alone is shown, and it holds the notification back only once its notice has told of the letters of the case (below): while its row stands before that, step 3 notifies, and the wait brings no notification of these letters afterwards. An `unread` that begins after step 3 shows its row too, and it notifies only when a letter lies there that has not gone up, such as a `note` beside a hand-in. The other way round, step 3 adds its row without a notification when the person was told of every letter of the case by the notice of an `unread` wait (waiting.md 4); one that they were not told of, such as a hand-in that joined the case since, still notifies. A question notifies unless the person was told of it in that way. A limit after which the agent goes on by itself is no wait there, so it does not hold the notification back.

Step 2 falls away when the PM is the dispatcher or the one who asks, or when the project has no `pm` role; the person then comes after the first 15 minutes. When the owner gave the task, a question to `dispatcher` is refused and the worker returns the task as `blocked` with what it needs decided (3.1); the window shows that return, so nothing goes up. The times are an estimate: a lead in the middle of its own work should get to answer first, and a worker should not lose an evening.

What ends it:

- An answer, from whichever step it comes. The first one counts: it goes to the one who asked, and the task's dispatcher gets `answered` with the answer when somebody else gave it, so that it does not decide the same thing differently. The PM and the owner may reply to a question that was raised to them although it was not addressed to them. An answer goes to the one who asked: another recipient is refused (`invalid_argument`, `/args/to`), except for a question that the owner asked, since only a PM may write to the owner (3.1). Event: a PM answers without `--to`, and the answer goes to its own dispatcher instead of the worker.
- A reply of another kind (`ade mail send --reply <id> --no-answer`) from someone who was asked: somebody is on it. The time of the present step starts again.
- The end of the asker's assignment.
- For an unread event, its delivery in a turn, or after an idle wait took it the `Stop` of a turn that began later, or the role's `mail.ack` (3.2 rule 3).

After a `task.reassign` the new holder is the one who was asked: it can answer, and gets `answered`. The times go on as they were, and a step that was taken is not taken again.

Once per case: one notice per question and step. The unread events of one dispatcher are one case, from the first until it has read them all, however many come: one notice per step. Each step is a `raised` row of the journal, which names the PM it asked in `data.to`, written with its notice, or alone when the person is not notified a second time, so a restart repeats none, and step 3 counts from the first row of step 2 in the case. For unread events the step writes a row for each of them, and an event that joins a case gets the rows of the steps already taken at once, without a notice. So the case stands at its step until the last event is read, also after a restart. The number of events and the oldest one, whose task a row opens, come from that same set. Event: the computer slept, and both times are long over when it wakes; the PM still has its 15 minutes.

A request in the worker's own tab does not go this way. A permission, or a question in the client's own dialog, can be answered only in that tab or its dialogue, so it is in the overview's waiting list at once (waiting.md 2), and the lead is told after 60 s (2.4) and can help by another way: a message, a recall, a fresh start.

Nothing in this section writes into a terminal or sends what stands there (control 7.2).

Events: a lead reaches its weekly limit while its worker asks which of two tables to change. A lead in a terminal ends its turn and forgets to wait, three workers hand in, and the project stands until the morning.

## 4. Waiting

### 4.1 Conditions

`event.wait` answers when at least one of its conditions holds, or after `wait_ms`. A condition is a question about stored state and not about an event passing by, so nothing is lost between two waits, across a restart of the core, or after the agent's context was compacted: a fact that is already true answers at once.

| Condition | Holds when | What the result carries |
| --- | --- | --- |
| `mail` | the caller has an unread message or notice | `messages`, marked delivered as by `mail.inbox` |
| `task` | the caller has an unread notice about that task | the same, for that task only |
| `ci` | the required checks of that commit are final: all accepted, or one failed (5.3). `checks` chooses between those of the merge (default) and of the hand-in. | `passed` or `failed`, and the deciding receipts |
| `delivered` | the message is `delivered`, `acked` or `failed` | the message |

`mail` is the mailbox-wide condition. Every hand-in, verdict, withdrawal, worker that stopped, final check result and close of a task a lead dispatched or holds sends it exactly one notice, unless it caused the event itself (3.1), whichever of its tasks it is about and however many attempts they have had. Unread means the mailbox has yet to deliver the message:

- One wait covers all tasks, also those dispatched while it is open.
- A wait armed before the next fix is dispatched does not answer with the last one, whose notice was delivered. It answers with the next return. Event: the lead arms its wait, then sends the fix back, and gets last round's verdict as the answer.
- An event that happened while nobody waited is still unread and answers at once.

With `ci`:

- `newer_than` names a CI receipt. The condition then holds only for a later run or attempt of that receipt's check, once the required checks are final again.
- `attempt` names a run and an attempt number, and the condition holds when that attempt's checks are final. An attempt that does not exist yet is waited for.
- While the wait is open the core reads that commit's checks by 5.3. With policy `none` the condition is refused (`conflict`, `details.reason: "ci_not_required"`), since it would never hold. So it is when a reading finds that the repository has no checks (5.3), with `details.reason: "no_checks"` and the message "This repository has no checks".

Event: the checks fail because a package server was down, the lead reruns them, and a plain wait answers with the old failure before the new attempt is listed.

A caller may wait only for what it may read (7.3). `mail` and `task` need a mailbox: a role, or a session of the set `pm`, `lead` or `duty`.

### 4.2 Waiting with a deadline

The operation waits at most 60 s, as `terminal.wait` does, on the same asynchronous path and within the same limit of 256 waits (control 7.3). `ade event wait` repeats it until `--timeout` (3,300 s by default, at most 24 h; for a role with the set `pm`, `lead`, `worker`, `reviewer` or `duty` that waits for its mail without `--timeout`, until an event), connects again when the core restarts, and prints what it got. So an update of the core does not break a wait of an hour, and the core holds no request longer than a minute.

- Without arguments the command waits for `mail`. `--task` narrows it to tasks, `--ci` adds a commit, and `--no-mail` leaves the rest of the mailbox alone. A lead that waits for CI still hears its PM.
- One main wait, the one with `mail` or `task`, is open per role generation or session. A second one ends the first with `replaced`, and nothing is lost, since unread stays unread. Event: after a compaction the agent starts its wait again while the old command still runs in the background, and both would report.
- A wait with only `ci` or `delivered` is a side wait. Up to eight are open beside the main one. It takes no mail and replaces nothing, so `ade mail send --wait` leaves the lead's main wait armed.
- When the deadline passes without an event, the command prints `deadline` first and exits with 0, the one exception control 2.5 makes. An agent's client reports a background command with any other code as failed, and a quiet hour is no failure.
- The end of a wait begins a turn of the agent, also when it brings nothing. So the command names its own end in the last request before it (`ends_in_ms`, with the feature `wait_end`), and the core then asks once who pays, as it does before it hands a letter over (accounts 1.7). While another payer than the plan has come during the work, or the client does not say who pays, the core hands nothing over and answers `timeout` with `held: true`; the command asks on, past an end of its own too, and says once that it had passed when that is more than half a minute ago. A command without the field ends as before, and is held only where another payer is known already. `--timeout 0` is a single look: it is over at once, asks no client, hands nothing over while another payer is known, and its note says so. A wait only for `delivered` answers the command that sent the message, so it is held only once the agent's turn is over; where the state of the turn is not known, it is held. No core, no hold: a wait whose own end comes while the core is away ends then.
- A role of a team that waits for its mail has no deadline, whatever its client, because after each empty end the model reads the whole conversation again: eight to ten times in a night. In Claude Code's terminal that wait runs in the background (3.3), and the client sets no limit there: it [documents](https://code.claude.com/docs/en/tools-reference#time-limit-for-background-commands) none for background commands of a local session, and with 2.1.357 a command there outlived the `timeout` it was given (recorded). A run without a person at it (`-p`, which a dialogue uses too) ends such a command after 30 minutes, two hours at most; a dialogue needs no wait (3.3). Versions 2.1.285 to 2.1.287 have that limit in a terminal too, so there the role starts its wait again every 30 minutes.
- In the core a wait holds no store lock, no request guard and no repository queue. At an ordered stop (core-ipc 1.5) it is answered with `shutting_down` at once, and the command waits for the next core.
- A CI result that the same answer carries in `met` is not delivered a second time as a notice.

## 5. Receipts

A receipt is written by the core from evidence the core read itself. A role supplies a verdict, findings and a report; it cannot supply a vendor, a CI result or the claim that something was merged. Every receipt names the subject it is for (1.3). A CI result counts for its exact commit and nothing else. A review counts for its subject, and for a later one that holds the same change on a newer base, which the core proves with Git (5.2). Any other new commit makes both irrelevant without anybody having to cancel them.

### 5.1 The vendor per role generation

A review by the maker of the model that wrote the code tends to miss what the author missed, so a project can ask for a reviewer of another maker. The vendor is the maker of the model and not of the client: Antigravity CLI can serve a Claude model, and then the vendor is `anthropic`.

For each generation that holds an assignment, `assignment_generations` (6.1) keeps the client, the launch model and `vendors`:

1. The launch model's vendor, by the table in `crates/ade-core/src/tasks/vendors.json`: the part of the model id after its last `/`, matched by the longest prefix (`claude-` anthropic, `gpt-` and `codex-` openai, `gemini-` google, `qwen` alibaba, `deepseek-` deepseek, `glm-` zhipu), and Claude Code's own aliases (`opus`, `sonnet`, `haiku`, `fable`). No match is `unknown`.
2. A launch without a model takes the client's maker: `claude_code` anthropic, `codex` openai, `antigravity` google. For `qwen_code` it is `unknown`, because that client can be pointed at any provider; the next rule then settles it.
3. Each other model that the generation's usage records name (adapters 7 rule 6) adds its vendor. A vendor found this way replaces `unknown`. Event: somebody changes the model inside the session.

The authors of a task are all generations of all its `work` assignments, whether those were returned, withdrawn or taken over, up to the moment somebody asks. So a maker whose agent wrote only the last fix counts as well.

Rows stay with the task (6.3), so the answer to "who wrote this" does not disappear with a closed terminal after 90 days (core-ipc 6.6).

### 5.2 Reviews

**Dispatch.** A review is asked for with `task.dispatch` or `agent.start`, purpose `review`. The assignment fixes its `subject` at that moment: base and head, or the report. When the target branch moves during the review, the review is still about what was asked. Checks before it, so that no tokens are spent on a review that cannot count:

- The task offers a subject, and a `head` is still the branch's tip, else `stale_head`.
- Independence, below: `not_independent`.
- The budget allows at most `max_review_rounds` rounds in this opening. The task limit takes precedence over policy. A running assignment holds its round and part. A submitted verdict keeps both counted. An assignment that ends without a verdict frees its part. If the round then has neither a running assignment nor a verdict, it frees the round too. The log keeps the attempt as “no answer” outside the count. A late submission on an ended assignment is refused, even after another reviewer takes its part. Replay and resume keep the original assignment. An unused or freed part of the pinned subject can join its round at the limit. Reviewing an answered part again or reviewing a different subject needs a new round. A new round over the limit returns `round_limit`. For each part, its newest verdict is the current review evidence. An approval from an earlier round stands for a part whose files have not changed since. A merge needs a standing approval for every part. The caller who leads the task assigns each reviewer. A newer outstanding whole review or an incomplete split holds the task at Review and refuses merge approval and manual report close, even with a prior approval. An active assignment that ends without a verdict no longer holds the merge.
- An owner can use `task.update` with `allow_review_round: { opening, rounds_used, max_rounds }` when the limit is reached. The review summary supplies these three values. A grant saves permission for one extra round and keeps the task's limit. A duplicate press returns the existing permission. A committed assignment above the limit uses the grant while the assignment is open or has a verdict. If the round ends without a verdict, the grant becomes available again with the round. A stale opening, count or limit returns `conflict` with `reason: "review_round_changed"`. The owner can allow a round from the desktop or phone task review panel when there is an offer that still needs review and neither a running review nor a free part of the current round can cover it.
- Omit both fields to review the whole subject in one round. For parts, pass `review_plan` with one to four distinct IDs and one-line scopes and `review_part` to select the first. Later dispatches in that round name the selected ID. The core freezes the plan against the full base and head or against the report ID and digest. For reports, give every part an empty `paths` list and a scope that describes the material reviewed.
- For commits, a path is an exact case-sensitive repository-relative Git path. A trailing slash covers files below that folder. Use slash separators. Characters used in globs match literally. If a file matches two parts, both approvals must stand. A rename counts as the old path and the new path. A deletion uses the old path. The core compares Git file modes and object IDs on both sides of the diff. A path outside every part is refused with its name. If a filename cannot be expressed as a UTF-8 path, use a whole review.
- After a fix, the next plan can name just the parts it touches. The core carries a previous approval only if the files and their changes within its scope are identical. Newly changed files need a named scope. A file from the previous patch that the fix drops must also be accounted for. Merge and manual report close require covering evidence for all parts. A lead verification may cover the selected part after finding resolution. Files changed outside that scope need a new round. A part of a report has no files to compare. So the next plan for a report names every part of the latest split that still stands, unless that part's approval of the same version carries it. A part left out otherwise is refused with its name, also when the report has changed, where no approval is carried. Such a part is named by the same ID and scope text; other words under its ID are refused with the old part's name. To leave a part out, call the split off or ask for a whole review.
- `ade task dispatch` and `ade role start` accept `--review-part ID` and `--review-plan FILE`. The file contains the JSON array of part definitions. The review reply uses its assignment's scope.
- Use `task.recall` to recall an active reviewer. With nobody assigned to the missing parts, the owner or current planning holder can call off the current split with `split_round: true`, an assignment ID from that round, and `why`. An older assignment cannot call off a newer round. The journal keeps the answers, findings, and used round. A prior whole approval can count again for the same subject under the current rules. Unresolved changes and open blocking findings still prevent approval.
- A review hold is exposed as `review.hold` in the task summary and as `review_approved` evidence in the merge check. The reason is `review_in_progress` for a whole review or `parts_pending` for a split. The evidence names the active reviewer when assigned, and gives the outstanding part count and split assignment ID for a split. `task.list` and `task.get` give the same review summary and step for a task, from the moment its first review is given out.

**Submission.** `review.submit`, from the holder of the open `review` assignment. `of` repeats the subject the reviewer read, the head or the report's id, and must be the assignment's (`stale_head`, or `conflict` with `details.reason: "other_report"`). A branch that moved meanwhile refuses nothing. `verdict` is `changes` with at least one blocking finding, or `approve` with none; anything else is `invalid_argument`. Each finding carries `trigger`: `observed` when the reviewer saw the fault happen, in a run, a log or normal use of the product, and `constructed` when it was derived from reading the code.

The receipt `TaskReviewReceipt`:

| Field | Source |
| --- | --- |
| `round`, `subject`, `by` | The pinned subject and the caller. `round` is the lifetime receipt number and keeps existing finding IDs stable. |
| `budget_round`, `part` | The round within the current opening and the selected scope. Historical receipts keep their original shape and each counts as one whole round. |
| `vendors` | the reviewer's generations of this assignment (5.1) |
| `author_vendors` | the authors at submission |
| `same_maker_id` | the exception it was dispatched under, else null |
| `verdict`, `finding_ids`, `blocking`, `minor`, `report` | the reviewer; the counts are the core's |
| `files` | the core: how many files the subject changes, and which of them the report does not name by their path in the repository. Naming a file proves that it was named and not that it was read, and the UI says «названы в отчёте». null for a report. |

**Findings.** A finding has one identity for the life of the task: `F<round>.<number>`, from the review that first reported it. A later review that finds it unfixed, or judges it differently, sends its id again with the severity it gives it now. The finding then keeps its id, gets a new entry in `reported` and is open again. A new problem gets a new id. Event: a remark from round 1 turns out to be blocking in round 2; counted as a second finding, one would stay open for ever. A finding counts as serious (2.6) when any review called it blocking.

A finding is settled by `review.resolve`: `fixed` with the commit, `backlog` with a task key, `dropped` with the reason. The holder with purpose `plan` or `lead` does this. The core checks that a `fixed` commit is an ancestor of the branch's tip or the tip itself, and that a `backlog` key exists. When the task offers a report, `fixed` names the id of a report that the task returned after the review that last reported the finding (`ade review resolve ... --fixed-in-report <id>`). Anything else in `ref` for `fixed` is `invalid_argument` with its pointer. A later resolution replaces an earlier one, and the journal keeps both.

**Coverage.** A receipt for subject R covers the subject S that the task offers now when one of these holds:

1. They are the same: base and head are both equal, or they are reports with the same SHA-256.
2. Base or head differ, and S holds exactly the change of R on another base: `git merge-tree --write-tree --merge-base=<R.base> <S.base> <R.head>` ends without a conflict, and the tree it writes is the tree of `S.head`.

Rule 2 covers a rebase, a merge of the target into the branch, a move onto another task's branch and an empty commit, as long as nobody had to change anything. A resolved conflict or one more changed line gives another tree. It needs Git 2.40 or later; with an older Git only rule 1 counts.

The same commit on another base is not covered by itself. Event: an upper task is reviewed against the lower one it builds on; the lower one is taken out of the merge and `stacked_on` is cleared, while the upper branch and its green CI run stay as they are. Its base is now the target, so its change holds the lower task's lines too, which its reviewer never read. Rule 2 gives another tree, and the review is `stale`. Either the upper task is rebased without the lower one's commits, which rule 2 carries, or the whole gets a new review.

Rule 2 compares content and not behaviour, so the new commit still needs its own CI run, which `ci_passed` asks for anyway.

Tried on this repository's own history, rule 2 covered five moves of four accepted tasks onto a newer base, one of them the second of a stack. It did not cover a fix round against the round before, nor the stacked change when measured against `main` instead of the task under it, also with its commit unchanged.

The core works coverage out whenever it is asked. When a lead approves a merge with a receipt that rule 2 carried, the merge receipt says `how: "carried"` with that receipt's id, and the journal gets `review_carried`: that is the lead's record.

**The lead's verification.** A lead may check a bounded fix itself instead of asking for another review. `review.verify_fix`, from the holder with purpose `lead` or `plan`, writes a `TaskFixVerification` with a report. It is possible after any round, with or without rounds left, in three cases:

| `cause` | When | Needs |
| --- | --- | --- |
| `findings` | the last review said `changes`, and the author fixed it | every finding whose last severity is blocking settled. Minor ones may stay open. The same fix may also answer a failed check, and then names it in `ci_receipt_id`. |
| `ci` | the required checks failed on accepted work | `from` was accepted: by an `approve`, or by an earlier verification. `ci_receipt_id`, a failed receipt of this task's head or of a stack it was in. |
| `conflict` | accepted work was moved onto a newer base and Git could not do it alone | `from` was accepted, as above |

It names the review it goes on from (`review_id`, the task's last independent one), the subject that was covered before the fix (`from`) and the new one. `from` is the last verification after that review, or the review's own subject, so several fixes in a row form one chain and each is on record. The new subject may be the same one, when every finding was dropped or put off and nothing had to change. The core adds the size of the fix, measured from the tree that rule 2 makes of `from` on the new base, so that the target's own commits do not count; null when that conflicts. And it adds `outside`: the files in the new subject's change that the reviewed change did not touch. When there are any, the lead must say in `why_bounded` why the fix is still one, else `invalid_argument`.

A new review is due instead when the fix adds behaviour that no finding and no failed check asked for, or when the task's request changed after the review. The core cannot judge that; `outside` is the hint it can give. Event: a fix for one menu also rebuilds the panel beside it.

A verification is no review: it uses no round, does not count in `reviews`, does not change `verdict`, and the UI names it as the lead's own check.

**Independence.** With the policy `role`, a reviewer must never have held `work` for the task. With `vendor` the role rule holds too, and the makers of the reviewer's generations must differ from the makers of all authors (5.1), with none of them `unknown`. With `none` nothing is asked. The dispatch judges by the launch model, and the merge check by the models that really ran and by the authors up to that moment.

Sometimes no other maker is to be had: the only other subscription is at its limit until tomorrow, or two makers have both worked on the task already. Then a lead or PM records an exception for this one task, with the reason: `same_maker: {why}` at the dispatch, or `review.allow_same_maker` for a review that is already there, after an author of the reviewer's maker wrote the last fix. The core allows it only when it finds no usable account of another maker:

- It looks at the accounts the project allows (accounts 3.4), or at all of them when the list is empty, whose client belongs to a maker that is neither an author's nor `unknown`.
- For each it asks the admission check that a start on that account in this project would run (accounts 3.1, 4.4), with its one fresh reading of the limits when a gate is `unknown`. An account that this check refuses is not usable, and its `reason` goes into the record: `ceiling_unknown` as well as `ceiling_reached`, `signed_out` or `client_not_installed`. So ADE never names a reviewer here that it would then refuse to start. Event: the only other subscription has a ceiling, and its vendor returns no percentage today.
- Two more states rule an account out, although a start would be admitted: `limit_reached`, when its reading shows a window of the vendor that is used up and has not reset, because without a ceiling no gate looks at that; and `needs_approval`, when the start would have to ask the owner (control 5.1).
- A Qwen Code or OpenCode subscription on which the project sets a limit above 0 is ruled out too, as `share_unknown`, or `overflow_maximum_unknown` for an overflow entry's maximum: a person's start passes that limit, and ADE takes no such account by itself (accounts 4.4).
- If one is usable, the answer is `not_independent` with its maker in `available`, and the lead uses that one.

The record `TaskSameMaker` keeps who allowed it, why, the makers on both sides, and each account with the reason that ruled it out and until when, if that is known. The reviewer must still be another role than any author. Dispatch, submission and merge check all read this stored record, so a subscription that resets an hour later does not undo a review that was rightly given. It holds for the review it was recorded for; the next dispatch looks again. The policy stays as it is.

Where a step asks for another maker ([strictness.md](strictness.md) 2), a role's exception asks the owner first and is recorded only after the yes, and the accounts are searched by the makers of the models they give, not of their client.

### 5.3 The CI receipt

`project.ci` serves the overview. The receipt reader uses the same `gh` program, token rule, remote check and spacing between refreshes (`crates/ade-core/src/ci.rs`), and asks about one exact commit.

What it reads, for a commit `sha` of `owner/repo`:

1. `GET /repos/{owner}/{repo}/commits/{sha}/check-runs?filter=all`, 100 per page, all pages. The endpoint lists "check runs for a commit ref"; its `filter` defaults to `latest`, which leaves out the attempt that a rerun replaced ([GitHub REST, check runs](https://docs.github.com/en/rest/checks/runs)).
2. For a check run of a required name by the app `github-actions`: `GET /repos/{owner}/{repo}/actions/jobs/{id}` with the check run's id, which gives the run id, the attempt (`run_attempt`) and the runner, and `GET /repos/{owner}/{repo}/actions/runs/{run_id}`, which gives the event, branch, workflow path and repository ([workflow jobs](https://docs.github.com/en/rest/actions/workflow-jobs)). That the check run's id is the job's id is what `scripts/merge-guard.mjs` relies on today. A rerun keeps the run id and the commit and gets a new attempt number and new job ids, as read from a rerun of this repository on 2026-12-12.

When: for the `head` of an open task after a `ready` return, and for a commit in an open `ci` wait, every 60 s until the result is final. After a failed result it looks again every five minutes for up to 24 hours while the task still offers that commit, because failed jobs are often rerun; a wait with `newer_than` or `attempt` makes that every 60 s. With ten open heads this is about 600 requests an hour and two more per finished check. A failed read changes no receipt, and the task's `ci` shows `unavailable` after three failures in a row.

`merge.check` and `merge.approve` always read anew and judge only by that reading. When it fails, `ci_passed` is `pending` with the reason `unavailable`, whatever older receipts say, and nothing is approved. Event: the last good reading was a pass, a rerun has failed since, and GitHub does not answer at the moment of the merge.

For a task step, merge CI uses the task and destination requirements in [strictness.md](strictness.md) 3. The receipt reader and both merge operations resolve the same requirements for the integration commit, including a shared head or stack.

Which run counts. For each requirement of the policy, the check runs of that name are taken by falling id. A run of a pull request (`pull_request`) is passed over, unless the requirement's `events` names that event, because a fork's pull request runs its own copy of the workflow. The first one left decides. An older success never counts beside a newer failure, nor an older failure beside a newer success. Each attempt has its own receipt with its own result, for good; `superseded_by` names the newer one.

The receipt is `accepted` when the deciding run is complete and all of this holds. `refused` names the first condition that fails:

| Condition | Receipt field | `refused` |
| --- | --- | --- |
| the check run is for this commit, completed with `success` | `head`, `status`, `conclusion` | `conclusion` |
| it is a GitHub Actions job | `app`, `check_id` | `app` |
| the answers name the job, its run and the attempt, and these fit together | `check_id`, `run.id`, `run.attempt` | `malformed` |
| its workflow run is for this commit | `run.head` | `run_head` |
| the run's branch belongs to this repository and not to a fork (`head_repository.full_name`) | `run.repository` | `repository` |
| the workflow file is the one required | `run.workflow` | `workflow` |
| the event is allowed | `run.event` | `event` |
| the branch is allowed | `run.ref` | `ref` |
| the runner's labels are exactly the required ones; with `hosted` its group is `GitHub Actions` and its name matches `^GitHub Actions [0-9]+$` | `runner.labels`, `runner.group`, `runner.name` | `runner` |

A condition the requirement does not name is not checked, except the first and `malformed`, which always are.

`TaskSummary.ci`: `none` when the policy requires no CI, and when the mode is `all` and the repository has no checks (below), which `ci_reason: "no_checks"` then says on an open task and the merge receipt (5.5) of a closed one; `missing` when a required check has no run on the head; `running`; `passed` when all are accepted; `failed` when one is final and not accepted; `unavailable`.

CI that stands still. `TaskSummary.ci_standing` stands beside `ci`, which keeps its value, and is absent when nothing stands still. It blocks nothing and never counts as a failure, also not in 5.4. It is worked out for the commit of an open task while `ci` is `running` or `missing`, for each attempt of a workflow run and for each check of another app.

- The count starts at the last change GitHub gives a time for: a check of the attempt appeared, started or finished (`started_at` and `completed_at` of the check run, `created_at` of the job), or the attempt began (`run_started_at` of the run). A missing time is never replaced by the time of the reading, and without any time there is no count.
- The attempt is stalled when more time has passed than the larger of 60 minutes and twice the longest duration of its unfinished checks in the last five finished results of the same check name in the project. A required check that has not appeared yet waits for the other jobs of its run, so there the longest job of the run counts. The durations are kept in the receipts; one saved without them counts as no earlier result.
- `no_change` is a started check, `not_started` one that no machine has taken. For a job that waits for a runner GitHub gives the time it was created as `started_at`, so only `status` tells the two apart. In mode `all`, a run that shows no check is named by its workflow file.
- A required check that has not appeared is `not_started` only when its own workflow run is listed as unfinished on this commit: the run of the workflow its requirement names, else of the workflow that produced the check before in this project. A run of an event the requirement does not take is not its run. A check without such a run stays `missing`, with no notice, also when another required check has finished. Event: a project requires a quick run of each push and a full one that a person starts after the review.
- `approval` is a run that GitHub holds for a person: a protected environment with reviewers, or a first contribution, which GitHub lists as completed with `action_required` and without any check run. It is never stalled and sends no notice. `can_approve` is GitHub's own word on the signed-in user: `current_user_can_approve` of the pending deployment, and for a first contribution, which needs write access, `permissions.push` of the repository. It is absent when GitHub does not say. A run held only by a timer or another app is neither stalled nor waiting for a person.
- `TaskSummary.ci_told` names the roles that a failed or stalled notice goes to beside the lead or plan holder: the author and the PM as 3.1 finds them. It stands only while `ci` is `failed` or a stall is shown, so nobody is looked up for any other task. It is empty when neither exists. A window reads it to see whether one of them runs, and a core that does not send it says nothing about that.
- When a commit has several, the task shows an approval the user can give, else the oldest stall, else another approval.
- A failed read starts no count, sends nothing and leaves what was shown. Any change, a new attempt, a newer commit or a final result ends a stall; standing still again for the full time is a new one, also in the same attempt. A stall has been told when a `ci_stalled` notice for the same commit, attempt and recipient is newer than the last change, so a restart neither restarts the count nor repeats a notice.

This takes one more answer, `GET /repos/{owner}/{repo}/actions/runs?head_sha={sha}` ([workflow runs](https://docs.github.com/en/rest/actions/workflow-runs)), and only while a check has not appeared or an attempt is past its limit. It is used again for ten minutes, but nobody is told of a stall without a fresh one. A refused or missing answer is not asked for again for ten minutes either, and until then nothing new is found. That is about six requests an hour for such a commit. A held environment adds one each time (`GET .../actions/runs/{run_id}/pending_deployments`), and a held first contribution one (`GET /repos/{owner}/{repo}`). A commit whose checks appear and finish in time costs nothing more.

Policy modes: `required` names the checks. `all` asks for every check run on the commit: each name's newest one is complete with `success`, `neutral` or `skipped`, and at least one is a `success`. `none` asks for nothing. A project whose `origin` is not on GitHub can use only `none` in this version (O-4).
In `all`, the workflow runs of those checks must also be completed before CI passes.

**A repository without checks.** `all` waits for no check that will never come. When GitHub lists no check run on a commit, now or in an earlier reading, the core looks for a sign that one will. The first sign found keeps the commit `missing`, and so does an answer that cannot be read:

1. A `.yml` or `.yaml` file in `.github/workflows` of the commit, or of the tip of its target branch as last fetched. GitHub runs "workflow files that are present in the associated commit SHA or Git ref of the event" ([workflows](https://docs.github.com/en/actions/concepts/workflows-and-actions/workflows)), and for a pull request that is its merge with the target ([events](https://docs.github.com/en/actions/reference/workflows-and-actions/events-that-trigger-workflows)). Git answers here without a request. Any file counts, also one that never runs on such a commit.
2. On the tip of the target branch, checks of an app other than `github-actions`, or a commit status. What reports there will report on the commit too, only later. GitHub's own jobs on a default branch, as Dependabot's, say nothing about the commit. The answer holds for that tip as long as something is there. That nothing is there holds for ten minutes, and only in the background: a merge check and a hand-in ask anew. Event: a merge moves the target, its CI reports a minute later, and the next task is checked before its own commit has a report.
3. On the commit itself, a check suite with checks, one of `github-actions`, or one younger than ten minutes; and a commit status. Every app that may write checks gets a suite with each push and most never use it, so an old empty one says nothing.

Without a sign `ci` is `none` with `ci_reason: "no_checks"`, and `ci_passed` is `not_required` with the reason `no_checks`. Where a merge lists its conditions, on the task and in the answer to an agent this reads "This repository has no checks", never as passed. It holds for `all` wherever it comes from, since a project on GitHub starts with it, and for a hand-in that needs `all`. `required` names its checks and always waits for them. adehq does not read commit statuses as results: a repository whose CI reports only them keeps the lock.

Points 2 and 3 are `GET /repos/{owner}/{repo}/commits/{sha}/check-suites` ([check suites](https://docs.github.com/en/rest/checks/suites)) and `GET .../commits/{sha}/status` ([commit statuses](https://docs.github.com/en/rest/commits/statuses)), whose `total_count` alone is read, since its `state` is `pending` without a status too. So such a commit costs three requests in place of one, and two more for each new tip of its target. Then it is not asked about again in the background, where a `missing` one is asked about every minute. A merge check and a hand-in ask for all five anew.

ADE starts no CI run. A project that needs a push or a script to start its full gate, as this repository does with `scripts/ci/full-gate.mjs`, lets the lead run it, and the receipt reader finds the result by the commit.

### 5.4 The merge check

`merge.check` takes one task, or up to ten in the order they go onto the target, reads everything anew and returns nine items. Two are about the whole update and seven about each member. `ready` is true when each is `pass` or `not_required`. It changes nothing apart from the CI receipts it refreshes.

The `integration_head` is the last member's head: the commit the target will be at, and the one CI must have run on. For a single task it is simply its head.

A review in parts of a report stands for the report it read, by ID and digest: the same text handed in again is another report and is `stale` until a new round, while a whole review keeps the digest rule of 5.2.

| Item | For | Passes when | Evidence | `reason` of `fail` or `pending` |
| --- | --- | --- | --- | --- |
| `base_contained` | all | the target branch's tip is the first member's base and an ancestor of its head; each further member's base is the head before it | Git; for a remote target `git ls-remote <remote> refs/heads/<branch>` | `behind`, `stack_order`, `nothing_to_merge`, `target_unknown` |
| `ci_passed` | all | 5.3, on `integration_head`, read just now; `not_required` with mode `none`, and with the reason `no_checks` when the repository has none | `TaskCiReceipt`, with run, attempt and check id | `missing`, `running` (pending), `unavailable` (pending), or the value of `refused` |
| `head_is_tip` | each | its head is the tip of the task's branch | Git | `moved`, `no_branch` |
| `worktree_clean` | each | the task's worktree is clean as in 2.2, untracked files included; `not_required` when it is gone, since nothing unsaved is left in it | Git | `dirty` |
| `review_approved` | each | the newest receipt covers the subject (5.2), and is an independent `approve` or the lead's verification | `covered_by` | `none`, `stale`, `changes`, `other_content` (5.5) |
| `review_independent` | each | the independent review it rests on meets the policy, or has a `TaskSameMaker` | `.vendors`, `.by`, the authors, `same_maker_id` | `same_role`, `same_vendor`, `unknown_vendor` |
| `findings_settled` | each | every finding whose last severity is blocking has an action | `TaskFinding.action` | `open` |
| `files_named` | each | no changed file is missing from the review's report; `not_required` unless the policy asks | `.files` | `unnamed` |
| `no_attribution` | each | no commit of `base..head` has a `Co-authored-by:` line, a line "Generated with" or "Generated by", the robot emoji, or a `Signed-off-by:` of an AI tool. The check reads the whole message without interpreting Git comment markers. It is `not_required` unless the policy asks. | Git, commit messages | `found`, with the commit in `evidence` |

For a task that offers a report, `review_approved`, `review_independent` and `findings_settled` apply as 2.6 says, and the rest are `not_required`. It is always checked alone. With independence `none` the two review items are `not_required`. With the steps of strictness.md, not built yet, `files_named` is too, since no review names a file; the members of a stack need one target; and each member is judged by its own step.

A stack is how two finished tasks go out with one full run: the second is moved onto the first, CI runs on the second's head, and the target moves once. The second names the first in `stacked_on`, so that its own change is measured from there (1.3). A member's own commit need not have a run of its own. That the first alone was never tested is accepted, because the target never stands there.

### 5.5 Approval and the merge receipt

ADE does not push. The lead merges with Git or on GitHub, as today, between two operations:

1. `merge.approve {project_id, members, integration_head}`, from the holder with purpose `lead` or `plan` of each member, or the owner. Each member names its head, which must be the one the task offers (`stale_head`). It runs the merge check with a fresh reading and refuses with `merge_refused` and the failing items, or writes one `TaskMergeReceipt` in state `approved`: the target's tip, the integration head, the two items for all, and per member its subject, its seven items and `covered_by`. A second approval that names one of the tasks makes the first `void`.
2. The lead moves the target once.
3. `merge.record {project_id, receipt_id, commit}` proves it. `commit` is where the target is after the update. The core reads the target's tip again and accepts `commit` when it is on the target branch and one of these holds, which gives `method`:
   - `ff`: `commit` is the integration head;
   - `merge`: `commit` has two parents, the integration head is the second, and its tree is what `git merge-tree --write-tree` makes of the two;
   - `squash`, for a single member: `commit` has one parent, its tree equals the tree of the head, and its parent is `target_before`.

   In one transaction the receipt becomes `merged`, each member gets its own `commits` (2.6), and the tasks close with `merged` in their order. Each member's `close` is a snapshot of its `TaskClose` at recording, including `outcome`, the gate of the integration head, and that member's `reviews`, `serious` findings and `rollback` count. Unknown values stay null and remain listed in `missing`. A later reopening or close does not rewrite the snapshot. The property is absent in checks, approvals and receipts written before this field existed.

Refusals of `merge.record`: `conflict` with `details.reason` `commit_not_local` (fetch the target branch first; the core does not fetch), `not_on_target`, or `not_this_head` (none of the three methods fits). Event for the last: the lead resolves a conflict inside the merge commit, so the result is no longer what was approved. When that is how it was merged all the same, `accept_unverified: true` records it with `method: "other"`, and `review_approved` is stored as `fail` with `other_content`.

An approval is for these heads and one target tip. When `merge.record` finds that the target had moved in between, so that `target_before` is not where the merge started from, the receipt is still written, with `base_contained` as `fail` and reason `behind`: the merge happened, and the record says what was not checked.

A merge nobody approved, such as the owner pressing the button on GitHub, is recorded with `members` in place of `receipt_id`. The core runs the check afterwards and stores the items as they are, with `approved_by` null. The UI shows such a task as merged without a check. Refusing it would leave the journal wrong, and it could not undo the merge.

### 5.6 The policy

One per project, changed with `task.policy.set` by the owner only, whatever the operation sets say. Event: a lead under time pressure loosens the required check instead of fixing it.

| Field | Default for a new or existing project |
| --- | --- |
| `prefix` | 1.1 |
| `target` | the project's default branch; remote `origin` when it exists, else local |
| `independence` | `vendor` when the project's allowed accounts (accounts 3.4) belong to clients of two or more makers at that moment, else `role`. A person with one subscription can then still merge. |
| `max_review_rounds` | 2: review rounds per opening of a task. A task can have its own limit, and only the PM or the owner can set it above this one. |
| `handin` | `{pushed: false, ci: {mode: "none"}}`: what a `ready` return needs (2.2) |
| `ci` | `all` when `origin` is on GitHub, else `none` |
| `refuse_attribution`, `require_files_named` | false |

The defaults are computed when the policy is first read and are stored then, so a later change of accounts does not change a rule silently. A change applies to the next check; receipts stay as they are.

**The step over the policy** ([strictness.md](strictness.md)). The owner chooses how strictly agents work, for the project, for a branch that tasks are merged into, or for one task. The step then decides `independence`, `max_review_rounds` and whether `ci` and `handin.ci` are waited for. It is stored apart, with who chose it and when, and laid over the policy at each read, for the task that is judged. This record keeps what the owner set by hand. Without a step, as in every project from before the update until the owner chooses one, the policy holds alone. `task.policy.get` shows the policy with the project's step laid over; `task.policy.set` stores only what differs from that, and a change of one of these fields makes the project's step `own`. A task can name its own `target`; without one it is the parent task's, else the policy's. An inherited step never loosens another branch that a part is merged into (strictness.md 3).

This repository's own policy, as an example:

```json
{ "prefix": "ADE", "target": { "branch": "main", "remote": "origin" }, "independence": "vendor", "max_review_rounds": 2,
  "handin": { "pushed": true, "ci": { "mode": "required", "required": [ { "check": "quick", "workflow": ".github/workflows/quick.yml", "events": ["push"] } ] } },
  "ci": { "mode": "required", "required": [ { "check": "gate", "workflow": ".github/workflows/gate.yml",
    "events": ["push"], "refs": ["main", "full/*"], "runner": { "hosted": true, "labels": ["ubuntu-24.04"] } } ] },
  "refuse_attribution": true, "require_files_named": false }
```

### 5.7 What each of today's checks becomes

`scripts/merge-guard.mjs` in this repository, in its order:

| Check today | Item of 5.4 | Receipt field | Where the evidence comes from |
| --- | --- | --- | --- |
| the reviewed id is a full commit id that exists | `review_approved` | `TaskReviewReceipt.subject.head` | Git, when the author returned the task and when the review was asked for |
| the head is the reviewed commit | `review_approved` | `TaskMergeReceipt.members[].covered_by`, with `how` `same` or `carried` | the store, and Git for a carried one |
| a `gate` check run exists on the exact head | `ci_passed` (`missing`) | `TaskCiReceipt.check`, `.head` | GitHub, check runs of the commit |
| the newest one that is not a pull request's decides | `ci_passed` | `.check_id`, `.run.event`, `.run.attempt`, `.superseded_by` on older ones | GitHub, check runs and workflow run |
| it is a GitHub Actions job with a run; an answer without these ids refuses | `ci_passed` (`app`, `malformed`) | `.app`, `.check_id`, `.run.id` | GitHub, check run and job |
| it is for the head, completed, successful | `ci_passed` (`conclusion`) | `.head`, `.status`, `.conclusion` | GitHub, check run |
| the job ran on a GitHub-hosted runner: one label `ubuntu-24.04`, the group, a name that is `GitHub Actions` and a number | `ci_passed` (`runner`) | `.runner.labels`, `.runner.group`, `.runner.name` | GitHub, job |
| the run is for the head | `ci_passed` (`run_head`) | `.run.head` | GitHub, workflow run |
| the workflow is `gate.yml` | `ci_passed` (`workflow`) | `.run.workflow` | GitHub, workflow run |
| the run belongs to this repository (`head_repository.full_name`) | `ci_passed` (`repository`) | `.run.repository` | GitHub, workflow run |
| a read that fails refuses | `ci_passed` (`unavailable`) | `TaskMergeReceipt.items` | GitHub |
| the run is a push | `ci_passed` (`event`) | `.run.event` | GitHub, workflow run |
| the push was to `main` or `full/…` | `ci_passed` (`ref`) | `.run.ref` | GitHub, workflow run |
| for the same `full/…` push, the Claude Code workflow passed and its path check either skipped the builds or all three builds passed | no dedicated item in the core | a project can name it as another required check | GitHub, `claude-real.yml` run and jobs on the same branch and commit |
| the checkout it runs in is clean, untracked files included | `worktree_clean` | `TaskMergeReceipt.members[].items` | Git, the task's worktree. The lead's own checkout is not looked at: ADE does not merge from it. |
| the approval is printed | | `TaskMergeReceipt.state` = `approved`, `.approved_by`, `.approved_at` | the core |

The wider pre-merge guard our team uses around it:

| Check today | Here | Receipt field |
| --- | --- | --- |
| the review covers the head; the lead may vouch for a later fix | `review_approved` | `TaskReviewReceipt.subject`, `TaskFixVerification.from`, `.subject`, `.review_id` |
| commits after the review that change nothing of their own, such as a merge of the target branch, keep it valid | `review_approved` | `covered_by[].how` = `carried` |
| the target branch is contained in the head | `base_contained` | `TaskMergeReceipt.target_before`, `.integration_head` |
| the gate passed on this tree, from a local ledger | `ci_passed` | `TaskCiReceipt`; a gate that runs locally is O-4 |
| the reviewer's vendor is not the author's, and the author's record belongs to this branch | `review_independent` | `.vendors`, `.same_maker_id`, the generations of `work`; author and branch are tied by the assignment and `task.worktree_id` |
| no AI attribution in commit messages | `no_attribution` | `TaskMergeReceipt.members[].items` |
| every changed file is named in the report | `files_named` | `TaskReviewReceipt.files` |
| every blocking finding has a final action | `findings_settled` | `TaskFinding.action` |
| changed files stay inside what the task owns; a diff budget | not carried: the reviewer checks it against the task's text (O-3) | |
| suites, lint, sizes and leak checks of the team's own skills repository | not carried: they are one repository's tests and belong to its CI, where `ci_passed` sees them | |

## 6. Store

### 6.1 Tables

One migration step to the next schema version after the newest on `main` when card S3-T1 starts, under the rules of core-ipc 6.4. It creates no tasks, no messages and no policy.

```sql
ALTER TABLE projects ADD COLUMN task_policy TEXT;   -- JSON TaskPolicy; null until first read (tasks.md 5.6)
ALTER TABLE projects ADD COLUMN task_next INTEGER NOT NULL DEFAULT 1;
ALTER TABLE roles ADD COLUMN seat TEXT;             -- the role's set (control.md 4); left out when CT-1 landed first
CREATE TABLE task_reports (
  id TEXT PRIMARY KEY,
  task_id TEXT NOT NULL,
  sha256 TEXT NOT NULL,
  bytes INTEGER NOT NULL,
  text TEXT                                         -- null once deleted (tasks.md 6.3)
) STRICT;
CREATE TABLE tasks (
  id TEXT PRIMARY KEY,
  project_id TEXT NOT NULL REFERENCES projects(id),
  key TEXT NOT NULL,
  title TEXT NOT NULL,
  kind TEXT NOT NULL CHECK (kind IN ('implementation','critical','design','research','routine')),
  body TEXT NOT NULL DEFAULT '',
  words TEXT NOT NULL DEFAULT '[]',                 -- JSON TaskWords[]
  parent_id TEXT REFERENCES tasks(id),
  stacked_on TEXT REFERENCES tasks(id),
  worktree_id TEXT REFERENCES worktrees(id) ON DELETE SET NULL,
  branch TEXT,                                      -- as last read; kept when the worktree goes
  head TEXT,
  report_id TEXT REFERENCES task_reports(id),       -- what it offers when head is null (tasks.md 1.3)
  max_review_rounds INTEGER,                        -- null: the policy's
  state TEXT NOT NULL CHECK (state IN ('open','closed')),
  last_step TEXT NOT NULL,
  close TEXT,                                       -- JSON TaskClose of the last close
  earlier_closes TEXT NOT NULL DEFAULT '[]',
  created_by TEXT NOT NULL,                         -- JSON TaskActor
  created_at INTEGER NOT NULL,
  opened_at INTEGER NOT NULL,                       -- creation or the last reopening: review rounds count from here
  updated_at INTEGER NOT NULL,
  closed_at INTEGER
) STRICT;
CREATE UNIQUE INDEX tasks_key ON tasks(project_id, key);
CREATE INDEX tasks_open ON tasks(project_id, id) WHERE state = 'open';
CREATE INDEX tasks_closed ON tasks(closed_at) WHERE closed_at IS NOT NULL;
CREATE TABLE review_same_maker (                    -- tasks.md 5.2
  id TEXT PRIMARY KEY,
  task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  data TEXT NOT NULL,                               -- JSON TaskSameMaker
  at INTEGER NOT NULL
) STRICT;
CREATE TABLE task_assignments (
  id TEXT PRIMARY KEY,
  task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  parent_id TEXT REFERENCES task_assignments(id) ON DELETE CASCADE,
  role_id TEXT REFERENCES roles(id),                -- exactly one of role_id and session (tasks.md 2.1)
  session TEXT,
  purpose TEXT NOT NULL CHECK (purpose IN ('plan','lead','work','review')),
  attempt INTEGER NOT NULL,
  by_actor TEXT NOT NULL,                           -- JSON TaskActor
  note TEXT,
  subject TEXT,                                     -- JSON TaskSubject a review is asked for
  continues_id TEXT REFERENCES task_assignments(id) ON DELETE SET NULL,
  cause TEXT CHECK (cause IN ('limit','exited','replaced')),
  same_maker_id TEXT REFERENCES review_same_maker(id),
  worker_ended TEXT,                                -- JSON TaskWorkerEnded while it stands
  started_at INTEGER NOT NULL,
  ended_at INTEGER,
  end TEXT,                                         -- JSON TaskAssignmentEnd without the report's text
  review_slot TEXT,                                 -- committed round, subject and scopes
  CHECK ((role_id IS NULL) <> (session IS NULL)),
  CHECK (session IS NULL OR purpose IN ('plan','lead'))
) STRICT;
CREATE INDEX task_assignments_task ON task_assignments(task_id, started_at);
CREATE UNIQUE INDEX task_assignments_top ON task_assignments(task_id) WHERE ended_at IS NULL AND parent_id IS NULL;
CREATE UNIQUE INDEX task_assignments_next ON task_assignments(parent_id) WHERE ended_at IS NULL AND parent_id IS NOT NULL;
CREATE INDEX task_assignments_role ON task_assignments(role_id, task_id);   -- every task a role ever worked on (control.md 8)
CREATE UNIQUE INDEX task_assignments_busy ON task_assignments(role_id) WHERE ended_at IS NULL AND purpose IN ('work','review');
CREATE TABLE assignment_generations (
  assignment_id TEXT NOT NULL REFERENCES task_assignments(id) ON DELETE CASCADE,
  terminal_id TEXT NOT NULL,
  generation INTEGER NOT NULL,
  client TEXT NOT NULL,
  model TEXT,
  vendors TEXT NOT NULL,                            -- JSON TaskVendor[]
  started_at INTEGER NOT NULL,
  ended_at INTEGER,
  PRIMARY KEY (assignment_id, terminal_id, generation)
) STRICT;
CREATE TABLE task_usage (                           -- tasks.md 8.1
  assignment_id TEXT NOT NULL REFERENCES task_assignments(id) ON DELETE CASCADE,
  terminal_id TEXT NOT NULL,
  generation INTEGER NOT NULL,
  model TEXT NOT NULL DEFAULT '',
  input_tokens INTEGER NOT NULL,
  cache_read_tokens INTEGER NOT NULL,
  cache_write_tokens INTEGER NOT NULL,
  output_tokens INTEGER NOT NULL,
  PRIMARY KEY (assignment_id, terminal_id, generation, model)
) STRICT;
CREATE TABLE task_events (
  n INTEGER PRIMARY KEY AUTOINCREMENT,              -- AUTOINCREMENT: a number is never used again
  task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  project_id TEXT NOT NULL,
  kind TEXT NOT NULL,
  by_actor TEXT NOT NULL,
  at INTEGER NOT NULL,
  data TEXT NOT NULL DEFAULT '{}'
) STRICT;
CREATE INDEX task_events_task ON task_events(task_id, n);
CREATE TABLE messages (
  id TEXT PRIMARY KEY,
  project_id TEXT NOT NULL REFERENCES projects(id),
  task_id TEXT REFERENCES tasks(id) ON DELETE CASCADE,
  origin_installation_id TEXT NOT NULL,
  from_actor TEXT NOT NULL,                         -- JSON TaskActor
  from_role_id TEXT REFERENCES roles(id),           -- null: a session, the owner or the core
  to_role_id TEXT REFERENCES roles(id),
  to_session TEXT,                                  -- both null: the owner
  kind TEXT NOT NULL CHECK (kind IN ('note','question','answer','notice')),
  notice TEXT,                                      -- JSON TaskNotice of a notice
  text TEXT NOT NULL,
  reply_to TEXT REFERENCES messages(id) ON DELETE SET NULL,
  answered_at INTEGER,                              -- on a question
  sent_at INTEGER NOT NULL,
  state TEXT NOT NULL CHECK (state IN ('queued','delivered','acked','failed')),
  deliveries INTEGER NOT NULL DEFAULT 0,
  delivered_at INTEGER,
  delivered_terminal_id TEXT,                       -- with delivered_generation: who has it now
  delivered_generation INTEGER,
  acked_at INTEGER,
  nudge TEXT,                                       -- JSON {at, result}
  failed TEXT,
  CHECK (to_role_id IS NULL OR to_session IS NULL)
) STRICT;
CREATE INDEX messages_inbox ON messages(to_role_id, id) WHERE state IN ('queued','delivered');
CREATE INDEX messages_session ON messages(project_id, to_session, id) WHERE to_session IS NOT NULL AND state IN ('queued','delivered');
CREATE INDEX messages_task ON messages(task_id, id);
CREATE INDEX messages_project ON messages(project_id, id);
CREATE INDEX messages_owner ON messages(project_id, id) WHERE to_role_id IS NULL AND to_session IS NULL AND kind = 'question' AND answered_at IS NULL;
CREATE TABLE review_receipts (                      -- independent reviews only
  id TEXT PRIMARY KEY,
  task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  assignment_id TEXT NOT NULL REFERENCES task_assignments(id) ON DELETE CASCADE,
  round INTEGER NOT NULL,
  subject TEXT NOT NULL,                            -- JSON TaskSubject
  by_actor TEXT NOT NULL,
  vendors TEXT NOT NULL,
  author_vendors TEXT NOT NULL,
  same_maker_id TEXT REFERENCES review_same_maker(id),
  verdict TEXT NOT NULL CHECK (verdict IN ('approve','changes')),
  files TEXT,
  report_id TEXT NOT NULL REFERENCES task_reports(id),
  at INTEGER NOT NULL
) STRICT;
CREATE UNIQUE INDEX review_receipts_round ON review_receipts(task_id, round);
CREATE TABLE fix_verifications (                    -- the lead's checks (tasks.md 5.2)
  id TEXT PRIMARY KEY,
  task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  review_id TEXT NOT NULL REFERENCES review_receipts(id) ON DELETE CASCADE,
  data TEXT NOT NULL,                               -- JSON TaskFixVerification
  report_id TEXT NOT NULL REFERENCES task_reports(id),
  at INTEGER NOT NULL
) STRICT;
CREATE INDEX fix_verifications_review ON fix_verifications(review_id, at);
CREATE TABLE review_findings (
  task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  id TEXT NOT NULL,                                 -- F1.2; kept when the severity changes
  action TEXT,                                      -- JSON {action, ref, by, at}; null while open
  PRIMARY KEY (task_id, id)
) STRICT;
CREATE TABLE finding_reports (                      -- what each review said about it
  task_id TEXT NOT NULL,
  finding_id TEXT NOT NULL,
  receipt_id TEXT NOT NULL REFERENCES review_receipts(id) ON DELETE CASCADE,
  severity TEXT NOT NULL CHECK (severity IN ('blocking','minor')),
  observed INTEGER NOT NULL CHECK (observed IN (0,1)),
  place TEXT,
  text TEXT NOT NULL,
  PRIMARY KEY (task_id, finding_id, receipt_id),
  FOREIGN KEY (task_id, finding_id) REFERENCES review_findings(task_id, id) ON DELETE CASCADE
) STRICT;
CREATE TABLE ci_receipts (
  id TEXT PRIMARY KEY,
  project_id TEXT NOT NULL REFERENCES projects(id),
  head TEXT NOT NULL,
  check_name TEXT NOT NULL,
  check_id INTEGER NOT NULL,
  run_id INTEGER,                                   -- null: the answer named none
  attempt INTEGER,
  data TEXT NOT NULL,                               -- JSON TaskCiReceipt
  accepted INTEGER NOT NULL CHECK (accepted IN (0,1)),
  final INTEGER NOT NULL CHECK (final IN (0,1)),
  superseded_by TEXT REFERENCES ci_receipts(id) ON DELETE SET NULL,
  read_at INTEGER NOT NULL
) STRICT;
CREATE UNIQUE INDEX ci_receipts_check ON ci_receipts(project_id, check_id);
CREATE INDEX ci_receipts_head ON ci_receipts(project_id, head, check_name, check_id);
CREATE TABLE merge_receipts (                       -- one update of the target
  id TEXT PRIMARY KEY,
  project_id TEXT NOT NULL REFERENCES projects(id),
  state TEXT NOT NULL CHECK (state IN ('approved','merged','void')),
  data TEXT NOT NULL,                               -- JSON TaskMergeReceipt without members
  at INTEGER NOT NULL
) STRICT;
CREATE TABLE merge_members (
  receipt_id TEXT NOT NULL REFERENCES merge_receipts(id) ON DELETE CASCADE,
  position INTEGER NOT NULL,
  task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  state TEXT NOT NULL CHECK (state IN ('approved','merged','void')),   -- the receipt's
  data TEXT NOT NULL,                               -- JSON TaskMergeMember
  PRIMARY KEY (receipt_id, position)
) STRICT;
CREATE INDEX merge_members_task ON merge_members(task_id);
CREATE UNIQUE INDEX merge_members_approved ON merge_members(task_id) WHERE state = 'approved';
```

The three partial unique indexes on `task_assignments` hold the rules of 2.1: one open assignment at the top of a task, one under each assignment, and one open `work` or `review` per role. The one on `merge_members` keeps a task out of two approvals at once. `roles.seat` is also in control 9: whichever of S3-T1 and CT-1 lands first adds it, and the other leaves the line out. `task_reports` has no foreign key to `tasks`, so the order in which rows go does not matter; 6.3 deletes both in one transaction.

The return-stop and resume card adds `task_dispatch_queue` in its own migration:

```sql
CREATE TABLE task_dispatch_queue (
  op_id TEXT PRIMARY KEY,
  task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  dispatcher TEXT NOT NULL,                          -- JSON TaskActor of the original caller
  target_role_id TEXT NOT NULL REFERENCES roles(id),
  target_generation INTEGER NOT NULL,
  purpose TEXT NOT NULL CHECK (purpose IN ('work','review')),
  attempt INTEGER NOT NULL CHECK (attempt >= 1),
  args TEXT NOT NULL,                                -- canonical task_dispatch_args without approval proof
  created_at INTEGER NOT NULL,
  superseded_at INTEGER,
  state TEXT NOT NULL CHECK (state IN ('queued','admitted','refused','withdrawn','superseded')),
  reason TEXT CHECK (reason IN ('author_running','approval_pending','stopped_by_person')),
  assignment_id TEXT REFERENCES task_assignments(id),
  launch_op_id TEXT,
  error TEXT                                         -- JSON ErrorV1 for a refused dispatch
) STRICT;
CREATE UNIQUE INDEX task_dispatch_queue_active ON task_dispatch_queue(task_id) WHERE state = 'queued';
```

Step 35 of the store adds `tasks.not_done`; the strictness steps come with a migration of their own (strictness.md 8).

`superseded_at` is set when a valid replacement dispatch supersedes the queued request. The queue index is independent of the assignment indexes. Holder lookup, assignment attempt counts and `role_busy` read the same assignment rows as before.

### 6.2 Transactions and start-up

- Each operation of 2.2, 3.4 and section 5 commits its rows, its journal row, the notices it causes and its receipt (core-ipc 2.8) in one transaction, then publishes (7.4). Git, GitHub and account limits are read before that transaction, and what they said is compared again inside it: what each task offers, its holder and `updated_at` must be the ones the check started from, else the operation starts over, up to three times, then `conflict` with `details.reason: "changed"`.
- `agent.start` with `task` writes the assignment in its admission transaction (core-ipc 4.5.3 step 3) and the `assignment_generations` row with it. `agent.relaunch`, a move and a handover add a row in the admission of each new generation of a role with open assignments, and `session_changed` for each of them.
- Store the pending return stop with the returned generation and the owner-input position recorded at acceptance (2.2). Queue creation commits `task_dispatch_queue`, the journal event and the `task.dispatch` receipt together. Repeating that `op_id` returns the original response (core-ipc 2.8). Read the current queue state through `task.get`, the journal or the dispatcher notice. On a clear stop and valid approvals, under the task and lifecycle locks, commit the assignment, its initial generation, launch receipt and the queue's `admitted` state in one transaction. A recovered launch uses that receipt. Recall by queue id, task close and role removal settle queued requests as `withdrawn` (7.4).
- On restart, recover queued requests from the store. A crash does not certify an orderly stop or clear the previous generation's session lease (adapters 10). Resume queue processing only when generation and survivor evidence allow it, and recheck the dispatcher, holder, target and binding. Approval state is in memory (control 5.2). Ask again under the original dispatcher's recorded role or named session when approval is required, and refuse the queue if that identity no longer has authority. An already admitted queue entry follows launch recovery, without spawning again.
- Start-up, after core-ipc 1.7 step 6: a message `delivered` to a generation that has ended becomes `queued`, a notice too when it is still `delivered` (3.2 rule 3); a `nudge` with result `pending` becomes `unconfirmed`; open `work` and `review` assignments whose generation is `lost` get `worker_ended` `exited`, after an orderly stop of the core once the recovery has settled its episodes (2.4); so do those whose agent a move of ADE's own had stopped when the core ended; an assignment admitted with an `agent.start` that start-up settles as failed ends with `start_failed`. Nothing is sent to GitHub until a head needs a reading.
- `mail_lease_ms` and `worker_ended_quiet_ms` run from stored times, so a restart neither forgets nor repeats them. The two steps of 3.6 run from `sent_at` and from the `raised` row, for an unread event also from the end of the dispatcher's last turn, which the adapter's stored state gives (`state_since`).
- Sections 2.4 and 3.6 need no schema step. The new reasons and their fields are in the JSON of `task_assignments.worker_ended`, the notices in `messages`, and `worker_warned` and `raised` are kinds of `task_events`, whose column has no fixed list. A standing warning is in memory only: a restart of the core ends the generation, and the case with it.

### 6.3 Retention

- A task, its assignments, generations, usage sums, receipts, findings, close record and journal stay while the project is registered. They are small: about 5 to 10 KB a task.
- The texts are the large part: our team's reports take about 13 KB each, about a hundred a day. Report texts (`task_reports.text` set to null, `kept: false`) and messages are deleted 90 days after their task closed, and messages without a task 90 days after they were sent. The journal, the verdicts and the findings still say what happened.
- `ci_receipts` of a commit that no task offers, and that no assignment, verification, close or merge receipt names, are deleted after 30 days.
- `project.remove` ends the open assignments with `role_removed` and keeps the rows with the soft-deleted project (core-ipc 6.6). Adding the folder again starts a new project with no tasks.

### 6.4 Configuration

New `config.toml` keys: `worker_ended_quiet_ms` (300,000), `mail_lease_ms` (600,000). The 60 s, 30 minutes and counts of 2.4 and the 15 and 60 minutes of 3.6 are constants, kept in one place in the code. The limits of 3.1, 1.2 and 4.2 are constants in the schemas.

## 7. Wire

### 7.1 Feature

The operations, the events and the topic below form the protocol-1 feature `tasks` (core-ipc 2.7). A core enables it only on a connection that also negotiated `agents`. The owner's window and paired phones (`phone`, on the LAN and through the relay) may negotiate it, and so may `role` and `cli` (control 3.1). A browser that is still pairing may not. Without it the operations are `unknown_op`, `agent.start` refuses `task` (`invalid_argument` with its pointer), and the additions of 8.2 are not sent.

The types, args and results go into `common.schema.json`, in one block at the end of `$defs`. The request and response wrappers go into a new family file `tasks.schema.json`, with `tasks.valid.json` and `tasks.invalid.json`; the events into `events.schema.json`.

The optional `task_diff` feature requires `tasks` and `agents`. Without negotiation, `task.diff` gives `unknown_op` and `mail.send` rejects `expected_task` as `invalid_argument`. Clients must also check their grants.

The optional `not_done` feature requires `tasks`. It adds `not_done` to `task.return`, `task.list` and `TaskSummary`, and `task.not_done.seen`. Without it these arguments are refused, the operation is `unknown_op`, and `task.return` passes as before ([strictness.md](strictness.md) 6).

The `strictness` feature requires `tasks` too. It has `strictness.get` and `strictness.set`, which are `unknown_op` without it, and `target` in `task.create` and `task.update`, which is refused without it ([strictness.md](strictness.md) 8). A project that is registered or created over a connection with it starts with the step `usual`.

### 7.2 Operations

Columns as in core-ipc 4.1. The wrapper names follow the operation, such as `task_create_request`. The [built-in board contract](task-board.md) defines sprint operations in the same `tasks` family.

| Operation | Class | Target | Idempotency | Args / result `$defs` (common) |
| --- | --- | --- | --- | --- |
| `task.list` | read | project | none needed | `task_list_args` / `task_list_result` |
| `task.get` | read | task | none needed | `task_get_args` / `task_get_result` |
| `task.diff` | read | task | none needed | `task_diff_args` / `task_diff_result` |
| `task.events` | read | task | none needed | `task_events_args` / `task_events_result` |
| `task.report` | read | task | none needed | `task_report_args` / `task_report_result` |
| `task.create` | write | project | `op_id` | `task_create_args` / `task_result` |
| `task.update` | write | task | `op_id` | `task_update_args` / `task_result` |
| `task.comment` | write | task | `op_id` | `task_comment_args` / `task_result` |
| `task.archive` | write | task | `op_id` | `task_archive_args` / `task_result` |
| `task.dispatch` | write | task | `op_id` | `task_dispatch_args` / `task_result` |
| `task.return` | write | task | `op_id` | `task_return_args` / `task_result` |
| `task.recall` | write | task | `op_id` | `task_recall_args` / `task_result` |
| `task.reassign` | write | project | `op_id` | `task_reassign_args` / `task_reassign_result` |
| `task.close` | write | task | `op_id` | `task_close_args` / `task_result` |
| `task.reopen` | write | task | `op_id` | `task_reopen_args` / `task_result` |
| `task.policy.get` | read | project | none needed | `task_policy_get_args` / `task_policy_result` |
| `task.not_done.seen` | write | task | by value | `task_not_done_seen_args` / `task_result` |
| `task.policy.set` | write | project | by value | `task_policy_set_args` / `task_policy_result` |
| `strictness.get` | read | project | none needed | `strictness_get_args` / `strictness_get_result` |
| `strictness.set` | write | project | `op_id` | `strictness_set_args` / `strictness_set_result` |
| `mail.send` | write | project, task | `op_id` | `mail_send_args` / `mail_result` |
| `mail.inbox` | write | the caller's mailbox | by value (reading again returns the same) | `mail_inbox_args` / `mail_inbox_result` |
| `mail.ack` | write | messages | by value | `mail_ack_args` / `mail_ack_result` |
| `mail.list` | read | project | none needed | `mail_list_args` / `mail_list_result` |
| `event.wait` | write | what `for` names | by value | `event_wait_args` / `event_wait_result` |
| `review.submit` | write | task | `op_id` | `review_submit_args` / `task_result` |
| `review.resolve` | write | task | by value | `review_resolve_args` / `task_result` |
| `review.verify_fix` | write | task | `op_id` | `review_verify_fix_args` / `task_result` |
| `review.allow_same_maker` | write | task | `op_id` | `review_allow_same_maker_args` / `task_result` |
| `merge.check` | read | tasks | none needed | `merge_check_args` / `merge_check_result` |
| `merge.approve` | write | tasks | `op_id` | `merge_approve_args` / `merge_receipt_result` |
| `merge.record` | write | tasks | `op_id` | `merge_record_args` / `merge_receipt_result` |

`agent.start` gains the optional member `task` (`task_assign_args`), and its result gains `assignment_id` when the request had it.

The scope stored with an `op_id` (core-ipc 2.8) is the project and the task or tasks. A retry is answered to its requester from the stored receipt, also when the assignment that allowed the request has ended since (control 4.2): step 5 of core-ipc 2.6 asks only whether the caller's set has the operation, and the chain is looked at in step 7. Event: the connection drops after `task.return` was committed, and the worker sends it again. `mail.send` is an `op_id` operation because a message sent twice after a broken connection is read twice.

### 7.3 Who may call what

These rows join the table of control 4.3, with its letters and its columns, and were agreed with that contract. A session has the column of its set; "outside" is a caller without a session. Two scopes are new: **H**, the tasks in whose chain the caller holds `plan` or `lead`, and **O**, the task of the caller's own open `work` or `review` assignment. Both are the scope `{kind: "task", task_id}` of core-ipc 3.2, computed from the store for each request. An operation on several tasks needs its scope for each. `no` means refused.

| Operation | `pm` | `lead` | `duty` | `worker` | `reviewer` | `agent` | outside |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `task.list`, `task.get`, `task.diff`, `task.events`, `task.report`, `task.policy.get`, `strictness.get`, `mail.list`, `merge.check` | P | P | P | P | P | P | all |
| `task.create`, `task.comment`, `task.archive` | P | P | no | no | no | no | no |
| `sprint.list`, `sprint.get` | P | P | P | P | P | P | all |
| `sprint.create`, `sprint.update`, `sprint.start`, `sprint.preview`, `sprint.complete` | P | P | no | no | no | no | no |
| `task.update`, `task.dispatch`, `agent.start` with `task`, `task.recall`, `task.close`, `task.reopen` | H | H | no | no | no | no | no |
| `task.reassign` | P | S | no | no | no | no | no |
| `task.return` | H, O | H, O | no | O | O | no | no |
| `mail.send` | 3.1 | 3.1 | 3.1 | 3.1 | 3.1 | no | no |
| `mail.inbox`, `mail.ack` | S | S | S | S | S | S | no |
| `event.wait` | P | P | P | P | P | P | no |
| `review.submit` | O | O | no | O | O | no | no |
| `review.resolve`, `review.verify_fix`, `review.allow_same_maker`, `merge.approve`, `merge.record` | H | H | no | no | no | no | no |
| `strictness.set` | P | no | no | no | no | no | no |
| `task.policy.set`, `task.not_done.seen` | no | no | no | no | no | no | no |

In single-agent projects, the mailbox operations reach project-run failure messages only, and waits accept the mailbox condition only.

- A session holds no `work` and no `review` (2.1), so O is always empty for it. With that, a session of the set `pm` or `lead` can do here all that a role of the set can. So a lead that still runs in another program can dispatch to workers and reviewers in ADE, wait for them, and merge, after the owner approved its session once (control 3.4).
- `pm` and `lead` roles can hold `work` or `review` too, in a small team; O then applies to them as to a worker.
- `ade` outside without a session may read and may not write: it has the first row of the table, in every project, and every other operation gives `permission_denied` with `owner_only`. The owner is not asked, because a task needs a holder that can be told about its return.
- `task.reopen`: for a closed task, H is the last chain.
- A PM also has H on a task with no planner (2.2). A planner who lacks H on a task of its own project is told who holds it and which command helps (control 6.3).
- S for `task.reassign` means that `from` is the caller.
- The policy is the owner's: `task.policy.set` gives every role and session `permission_denied` with `owner_only`. So is the step: a project-scoped PM can propose a step or reset for a branch or an open task in that project, in the person's words (strictness.md 4). The rows of the operations that are not built yet stand in strictness.md 8; each joins this table with its code.
- Operations that start a generation, including `agent.start` with `task` and `task.dispatch` on the return and resume path, keep every approval and consent of control 5. Other task operations ask no approval, with two exceptions that come with the steps ([strictness.md](strictness.md) 4): a PM's `strictness.set` for a branch or task, and a role's request for the same maker, `same_maker` or `review.allow_same_maker`, where the step asks for another. Neither has an effect before the owner's yes. Without a step the same-maker request asks nobody. Merging is the lead's decision once the receipts are there.
- The owner's window and phone may call everything except `mail.inbox` and the waits for `mail` and `task`, which need a mailbox.

### 7.4 Events

Topic `tasks` (`TaskTopic`), added to `Topic` and to the topics that `events.subscribe`'s `project_id` filters.

| Event | `data` | When |
| --- | --- | --- |
| `task.updated` | `task_updated_data`: the `TaskSummary` and the journal row, which is null when only a computed field changed (`status`, `ci`, the branch's tip). A merge of several tasks sends one per task. | after each commit that changes a task. Changes that come only from an agent's state are coalesced to at most one per second per task. |
| `mail.updated` | `task_mail_updated_data`: the message as it is now | on sending and on each change of its delivery |
| `strictness.updated` | `project_id` | after `strictness.set`, after a `task.policy.set` that changed the project's step, and when a branch with a step is gone. A view reads affected tasks and merge checks again. Changing a task's own step also commits its journal row and sends `task.updated` for that task. Descendants resolve inheritance again on `strictness.updated`. |

The first two carry whole entities (core-ipc 7.1). The topic has no snapshot, as `roles` has none: a view subscribes, then calls `task.list`. `events.subscribe` with `tasks` on a connection without the feature fails as for `roles`.

The topic is for the window and the phone. Roles have no `events.subscribe` (control 4.4); they use `event.wait`.

Queue creation and blocking reason changes record `dispatch_queued` in the task journal. On entering `stopped_by_person`, the same transaction records a notice to the original dispatcher that the agent was stopped and the work can be given to another agent. Admission, refusal, withdrawal or replacement records `dispatch_settled`. Both go through `task.updated` with the affected queue record in the journal data. On settlement the core also writes one `dispatch_settled` notice to the original dispatcher's role or named session. When the owner dispatched, the window shows the settlement from the same journal event (3.1). The notice carries the queue id, final state and any assigned id or refusal error (7.6). Denied or expired approvals and pre-spawn refusals report `refused` with their existing error codes and details. Recall, task close and role removal report `withdrawn`. A replacement reports `superseded`. The same transaction writes the settlement, journal row and notice, so a retry or restart cannot send a second notice. A queued dispatch sends `dispatched` to the target only when an assignment is admitted.

### 7.5 Errors

`TaskErrorCode`. None is admitted, and none is worth sending again unchanged.

| Code | `details` | When |
| --- | --- | --- |
| `future_time` | `time`, `stamp`, `pointer`, `line`, `column` | 3.5 |
| `not_holder` | `holder` (`TaskHolder` or null) | the caller does not hold the task, or not for this purpose |
| `task_closed` | `outcome` | a change of a closed task |
| `task_busy` | `assignment_ids` or `task_ids` | open assignments or child tasks stand in the way (2.6) |
| `stale_head` | `expected`, `actual` | 1.3, 2.2, 5.2, 5.5 |
| `worktree_dirty` | `count` | 2.2 |
| `role_busy` | `task_id`; for an unread dispatch to the existing assignment, optional `resume_only: true` and either `resume_role` or `resume_by_owner` | 2.1. When the outstanding assignment can be read by relaunching the same session, resume it to start that assignment. |
| `not_independent` | `independence`, `vendors`, `author_vendors`, `available`: makers with a usable account | 5.2 |
| `round_limit` | `round`, `max_rounds` | 5.2 |
| `merge_refused` | `items`: each that fails or is pending, as `{name, task_id, reason}`, `task_id` null for the two about the whole update | 2.6, 5.5 |

From the general vocabulary: `not_found` with `details.kind` `project`, `task`, `role`, `assignment`, `message`, `report`, `finding` or `branch`; `already_exists` for a key; `permission_denied` with the reasons of control 6.3, also for a target that does not exist when the caller is not the owner; `unavailable` with `details.dependency` `git` or, new, `github`; and `conflict` with the `details.reason` values named above: `single_agent_project`, `no_mailbox`, `ci_not_required`, `no_checks`, `author_running`, `other_worktree`, `other_report`, `has_commit`, `not_pushed`, `handin_checks`, `commit_not_local`, `not_on_target`, `not_this_head`, `reopen_limit`, `changed`, `already_archived`, `other_target` with `targets`.

### 7.6 Schemas: `common.schema.json` additions

`UsageTaskMeasures`, `UsageTaskKindMeasures` and `UsageOutcomesAvailable` come with card S3-T7 (8.2), the rest with S3-T1.

```json
{
  "TaskTopic": { "description": "Event topic the tasks feature adds (tasks.md 7.4).", "const": "tasks" },
  "TaskKey": { "description": "The task's name for people: the project's prefix and a number (tasks.md 1.1).", "type": "string", "pattern": "^[A-Z][A-Z0-9]{0,9}-[1-9][0-9]{0,6}$" },
  "TaskPrefix": { "type": "string", "pattern": "^[A-Z][A-Z0-9]{0,9}$" },
  "TaskRef": { "description": "A task by id, or by key inside a project.", "oneOf": [
    { "type": "object", "required": ["task_id"], "properties": { "task_id": { "$ref": "#/$defs/Uuid7" } }, "additionalProperties": false },
    { "type": "object", "required": ["project_id", "key"], "properties": { "project_id": { "$ref": "#/$defs/Uuid7" }, "key": { "$ref": "#/$defs/TaskKey" } }, "additionalProperties": false } ] },
  "TaskKind": { "enum": ["implementation", "critical", "design", "research", "routine"] },
  "TaskState": { "enum": ["open", "closed"] },
  "TaskStep": { "description": "tasks.md 2.5.", "enum": ["pm", "lead", "worker", "review", "merge"] },
  "TaskStatus": { "description": "tasks.md 2.5.", "enum": ["working", "waiting", "owner", "returned", "failed", "closed"] },
  "TaskOutcome": { "enum": ["merged", "abandoned", "superseded", "unknown"] },
  "TaskPurpose": { "enum": ["plan", "lead", "work", "review"] },
  "TaskVendor": { "description": "The maker of a model, whichever client serves it (tasks.md 5.1).", "enum": ["anthropic", "openai", "google", "alibaba", "deepseek", "zhipu", "unknown"] },
  "TaskText": { "type": "string", "minLength": 1, "maxLength": 2000 },
  "TaskActor": { "description": "Who did it. generation is the caller's live generation, present on a role.", "oneOf": [
    { "type": "object", "required": ["kind"], "properties": { "kind": { "enum": ["owner", "core"] } } },
    { "type": "object", "required": ["kind", "role_id", "terminal_id", "generation"], "properties": { "kind": { "const": "role" }, "role_id": { "$ref": "#/$defs/Uuid7" }, "terminal_id": { "$ref": "#/$defs/Uuid7" }, "generation": { "type": "integer", "minimum": 1 } } },
    { "type": "object", "required": ["kind", "session"], "properties": { "kind": { "const": "cli" }, "session": { "description": "The name of a command line session (control.md 3.4).", "$ref": "#/$defs/Slug" } } } ] },
  "TaskHolder": { "description": "A role, or a command line session of the set pm or lead (tasks.md 2.1).", "oneOf": [
    { "type": "object", "required": ["kind", "role_id"], "properties": { "kind": { "const": "role" }, "role_id": { "$ref": "#/$defs/Uuid7" } }, "additionalProperties": false },
    { "type": "object", "required": ["kind", "session"], "properties": { "kind": { "const": "cli" }, "session": { "$ref": "#/$defs/Slug" } }, "additionalProperties": false } ] },
  "TaskWords": { "description": "Words of a person, kept as given (tasks.md 1.2).", "type": "object", "required": ["text"], "properties": { "text": { "type": "string", "minLength": 1, "maxLength": 8000 }, "said_at": { "$ref": "#/$defs/Timestamp" }, "source": { "type": "string", "minLength": 1, "maxLength": 200 } }, "additionalProperties": false },
  "TaskReportRef": { "type": "object", "required": ["report_id", "bytes", "sha256", "kept"], "properties": { "report_id": { "$ref": "#/$defs/Uuid7" }, "bytes": { "type": "integer", "minimum": 1, "maximum": 262144 }, "sha256": { "$ref": "#/$defs/Sha256Hex" }, "kept": { "description": "false once the text was deleted (tasks.md 6.3).", "type": "boolean" } } },
  "TaskSubject": { "description": "What a task offers and a receipt is about (tasks.md 1.3).", "oneOf": [
    { "type": "object", "required": ["kind", "base", "head"], "properties": { "kind": { "const": "commit" }, "base": { "$ref": "#/$defs/CommitId" }, "head": { "$ref": "#/$defs/CommitId" } } },
    { "type": "object", "required": ["kind", "report_id", "sha256"], "properties": { "kind": { "const": "report" }, "report_id": { "$ref": "#/$defs/Uuid7" }, "sha256": { "$ref": "#/$defs/Sha256Hex" } } } ] },
  "TaskSubjectRef": { "description": "How a caller names the subject it read.", "oneOf": [
    { "type": "object", "required": ["kind", "head"], "properties": { "kind": { "const": "commit" }, "head": { "$ref": "#/$defs/CommitId" } }, "additionalProperties": false },
    { "type": "object", "required": ["kind", "report_id"], "properties": { "kind": { "const": "report" }, "report_id": { "$ref": "#/$defs/Uuid7" } }, "additionalProperties": false } ] },
  "TaskGeneration": { "description": "One role generation that held an assignment (tasks.md 5.1).", "type": "object", "required": ["terminal_id", "generation", "client", "model", "vendors", "started_at", "ended_at"], "properties": { "terminal_id": { "$ref": "#/$defs/Uuid7" }, "generation": { "type": "integer", "minimum": 1 }, "client": { "$ref": "#/$defs/AccountClient" }, "model": { "oneOf": [{ "$ref": "#/$defs/AdapterModel" }, { "type": "null" }] }, "vendors": { "description": "The vendor of the launch model, then of other models its usage records name.", "type": "array", "minItems": 1, "maxItems": 7, "uniqueItems": true, "items": { "$ref": "#/$defs/TaskVendor" } }, "started_at": { "$ref": "#/$defs/Timestamp" }, "ended_at": { "oneOf": [{ "$ref": "#/$defs/Timestamp" }, { "type": "null" }] } } },
  "TaskWorkerEnded": { "description": "tasks.md 2.4.", "type": "object", "required": ["reason", "evidence", "at"], "properties": { "reason": { "enum": ["turn_ended", "exited", "at_limit", "needs_approval", "needs_answer", "limit_reset", "no_account", "resumed_idle", "start_unconfirmed", "signed_out", "turn_failed", "refused", "gate_stop", "account_removed", "stopped_by_person"] }, "evidence": { "description": "quiet: only in rows of a core before the warning silent. Nothing proved then that the turn had ended.", "enum": ["confirmed_idle", "turn_report", "quiet", "process_exit", "adapter_state", "turn_error"] }, "at": { "$ref": "#/$defs/Timestamp" },
    "since": { "description": "quiet only: the last sign of work; the window counts its minutes from here.", "$ref": "#/$defs/Timestamp" },
    "wait": { "description": "The id of the tab's wait it stands on (waiting.md 1).", "type": "string", "maxLength": 200 },
    "until": { "description": "at_limit and gate_stop: the reset of the limit or the bound. no_account: the first known time that can bring an account, which is the end of a hold, an overload or a kept reserve, or the reset that the recovery waits for. Absent when no time is known, and once that hold or overload is over.", "$ref": "#/$defs/Timestamp" },
    "gate": { "description": "gate_stop only: the bound that adehq stopped the agent at (accounts.md 4.4).", "enum": ["ceiling", "project_share", "five_hour_share", "overflow_maximum"] },
    "goes_on": { "description": "at_limit, gate_stop, no_account and exited: adehq goes on with the agent without anybody. At at_limit no window and no notice promises it. Absent when nobody goes on with it.", "type": "boolean" },
    "wait_over": { "description": "no_account: a hold or an overload that kept an account away is over, no other end is known, and nobody goes on with the agent, so a new start can help. at_limit: the reset at until was due, nothing proves that it came, and the agent did not go on. Absent otherwise, also where the accounts are only used up.", "type": "boolean" },
    "try_failed": { "description": "at_limit, gate_stop, no_account and limit_reset: the one try after an announced reset did not start and nothing says when another can be made, so a person has to start the agent; goes_on and until are absent. Absent otherwise.", "type": "boolean" },
    "at_limit": { "description": "stopped_by_person only: the agent stood at its usage limit when the person stopped it. Absent when it did not.", "type": "boolean" },
    "error": { "description": "signed_out, turn_failed and refused: the client's own code, never its message.", "type": "string", "maxLength": 64 } } },
  "TaskWorkerWarning": { "description": "tasks.md 2.4: stands while the case lasts.", "type": "object", "required": ["kind", "since", "at"], "properties": { "kind": { "enum": ["silent", "repeating", "refusals"] }, "since": { "$ref": "#/$defs/Timestamp" }, "at": { "$ref": "#/$defs/Timestamp" }, "count": { "description": "repeating and refusals: how many there were when it was told.", "type": "integer", "minimum": 1 },
    "command_since": { "description": "silent only. Present: the client says that a command of its own runs, and since when it has said so; the window shows the words for a long command and counts its minutes from here. Absent: the client gives no sign of life, and the window counts from since.", "$ref": "#/$defs/Timestamp" } } },
  "TaskContinues": { "description": "The assignment this one takes over from another agent (tasks.md 2.7).", "type": "object", "required": ["assignment_id", "cause"], "properties": { "assignment_id": { "$ref": "#/$defs/Uuid7" }, "cause": { "enum": ["limit", "exited", "replaced"] } }, "additionalProperties": false },
  "TaskAssignmentEnd": { "type": "object", "required": ["reason", "at"], "properties": { "reason": { "enum": ["returned", "reviewed", "withdrawn", "taken_over", "closed", "role_removed", "start_failed"] }, "result": { "description": "With returned only.", "enum": ["ready", "blocked", "declined"] }, "summary": { "$ref": "#/$defs/TaskText" }, "report": { "$ref": "#/$defs/TaskReportRef" }, "head": { "$ref": "#/$defs/CommitId" }, "handin_receipt_ids": { "description": "The CI receipts the hand-in checks were accepted with (tasks.md 2.2).", "type": "array", "maxItems": 20, "items": { "$ref": "#/$defs/Uuid7" } }, "at": { "$ref": "#/$defs/Timestamp" } } },
  "TaskReviewPartId": { "type": "string", "pattern": "^[A-Za-z0-9_-]{1,64}$" },
  "TaskReviewPartSpec": { "type": "object", "required": ["id", "scope", "paths"], "properties": {
    "id": { "$ref": "#/$defs/TaskReviewPartId" },
    "scope": { "type": "string", "minLength": 1, "maxLength": 512 },
    "paths": { "type": "array", "items": { "type": "string", "minLength": 1 } }
  }, "additionalProperties": false },
  "TaskReviewPart": { "type": "object", "required": ["id", "scope", "paths", "position", "total"], "properties": {
    "id": { "$ref": "#/$defs/TaskReviewPartId" },
    "scope": { "type": "string", "minLength": 1, "maxLength": 512 },
    "paths": { "type": "array", "items": { "type": "string", "minLength": 1 } },
    "position": { "type": "integer", "minimum": 1, "maximum": 4 },
    "total": { "type": "integer", "minimum": 1, "maximum": 4 }
  }, "additionalProperties": false },
  "TaskReviewProgress": { "type": "object", "required": ["round", "declared", "submitted"], "properties": {
    "round": { "type": "integer", "minimum": 1 },
    "declared": { "type": "integer", "minimum": 1, "maximum": 4 },
    "submitted": { "type": "integer", "minimum": 0, "maximum": 4 }
  }, "additionalProperties": false },
  "TaskAssignment": { "type": "object", "required": ["id", "task_id", "parent_id", "holder", "purpose", "attempt", "by", "note", "subject", "continues", "same_maker_id", "state", "end", "worker_ended", "generations", "started_at"], "properties": {
    "budget_round": { "type": "integer", "minimum": 1 },
    "part": { "$ref": "#/$defs/TaskReviewPart" },
    "id": { "$ref": "#/$defs/Uuid7" }, "task_id": { "$ref": "#/$defs/Uuid7" },
    "parent_id": { "description": "The assignment of the role that handed it over; null on the first.", "oneOf": [{ "$ref": "#/$defs/Uuid7" }, { "type": "null" }] },
    "holder": { "$ref": "#/$defs/TaskHolder" }, "purpose": { "$ref": "#/$defs/TaskPurpose" },
    "attempt": { "description": "1 for the task's first assignment of this purpose. For review it is the round.", "type": "integer", "minimum": 1 },
    "by": { "$ref": "#/$defs/TaskActor" },
    "note": { "oneOf": [{ "$ref": "#/$defs/TaskText" }, { "type": "null" }] },
    "subject": { "description": "What a review is asked for, fixed at dispatch; null for other purposes.", "oneOf": [{ "$ref": "#/$defs/TaskSubject" }, { "type": "null" }] },
    "continues": { "oneOf": [{ "$ref": "#/$defs/TaskContinues" }, { "type": "null" }] },
    "same_maker_id": { "description": "The exception a review was dispatched under (tasks.md 5.2).", "oneOf": [{ "$ref": "#/$defs/Uuid7" }, { "type": "null" }] },
    "state": { "enum": ["open", "ended"] },
    "end": { "oneOf": [{ "$ref": "#/$defs/TaskAssignmentEnd" }, { "type": "null" }] },
    "worker_ended": { "oneOf": [{ "$ref": "#/$defs/TaskWorkerEnded" }, { "type": "null" }] }, "worker_warning": { "$ref": "#/$defs/TaskWorkerWarning" },
    "generations": { "type": "array", "maxItems": 1000, "items": { "$ref": "#/$defs/TaskGeneration" } },
    "started_at": { "$ref": "#/$defs/Timestamp" } } },
  "TaskClose": { "description": "tasks.md 2.6. A null value was not recorded, is listed in missing and is never read as zero or a pass.", "type": "object", "required": ["outcome", "gate", "first_gate", "reviews", "verdict", "accepted", "serious", "findings", "rollback", "commits", "size", "worker_ended_at", "superseded_by", "note", "typed", "missing", "by", "at"], "properties": {
    "outcome": { "$ref": "#/$defs/TaskOutcome" },
    "gate": { "oneOf": [{ "type": "object", "required": ["result", "head", "receipt_ids"], "properties": { "result": { "enum": ["pass", "fail", "none"] }, "head": { "description": "The commit the checks ran on: the integration head of a stack. null when typed or none.", "oneOf": [{ "$ref": "#/$defs/CommitId" }, { "type": "null" }] }, "receipt_ids": { "type": "array", "maxItems": 20, "items": { "$ref": "#/$defs/Uuid7" } } } }, { "type": "null" }] },
    "first_gate": { "enum": ["pass", "fail", null] },
    "reviews": { "description": "Independent reviews only.", "type": ["integer", "null"], "minimum": 0 },
    "verdict": { "description": "Of the last independent review.", "enum": ["approve", "changes", null] },
    "accepted": { "description": "What let it through: the review itself, or the lead's fix verification.", "oneOf": [{ "type": "object", "required": ["by", "receipt_id"], "properties": { "by": { "enum": ["review", "lead"] }, "receipt_id": { "$ref": "#/$defs/Uuid7" } } }, { "type": "null" }] },
    "serious": { "description": "Findings that were blocking in any round, as found, dropped ones included.", "type": ["integer", "null"], "minimum": 0 },
    "findings": { "description": "What became of the serious ones.", "oneOf": [{ "type": "object", "required": ["fixed", "backlog", "dropped", "open"], "properties": { "fixed": { "type": ["integer", "null"], "minimum": 0 }, "backlog": { "type": ["integer", "null"], "minimum": 0 }, "dropped": { "type": ["integer", "null"], "minimum": 0 }, "open": { "type": ["integer", "null"], "minimum": 0 } } }, { "type": "null" }] },
    "rollback": { "type": ["integer", "null"], "minimum": 0 },
    "commits": { "description": "null: unknown, and in missing. Empty: none, as for a report.", "type": ["array", "null"], "maxItems": 100, "items": { "$ref": "#/$defs/CommitId" } },
    "size": { "oneOf": [{ "type": "object", "required": ["files", "added", "deleted"], "properties": { "files": { "type": "integer", "minimum": 0 }, "added": { "type": "integer", "minimum": 0 }, "deleted": { "type": "integer", "minimum": 0 } } }, { "type": "null" }] },
    "worker_ended_at": { "oneOf": [{ "$ref": "#/$defs/Timestamp" }, { "type": "null" }] }, "superseded_by": { "oneOf": [{ "$ref": "#/$defs/Uuid7" }, { "type": "null" }] }, "note": { "oneOf": [{ "$ref": "#/$defs/TaskText" }, { "type": "null" }] },
    "typed": { "description": "The fields the closer typed instead of the core deriving them.", "type": "array", "uniqueItems": true, "items": { "enum": ["gate", "first_gate", "reviews", "verdict", "serious", "dropped", "rollback", "commits"] } },
    "missing": { "description": "The fields nothing is known about.", "type": "array", "uniqueItems": true, "items": { "enum": ["gate", "first_gate", "reviews", "verdict", "accepted", "serious", "findings", "rollback", "commits", "size"] } },
    "by": { "$ref": "#/$defs/TaskActor" }, "at": { "$ref": "#/$defs/Timestamp" } } },
  "TaskCiStanding": { "description": "What stands still in the CI of a head, or waits for a person's approval (tasks.md 5.3).", "type": "object", "required": ["state", "check", "since", "url"], "properties": { "state": { "enum": ["not_started", "no_change", "approval"] }, "check": { "description": "The check's name; the workflow file of a run that shows no check.", "type": "string", "minLength": 1, "maxLength": 500 }, "since": { "description": "GitHub's time of the last change.", "$ref": "#/$defs/Timestamp" }, "url": { "type": "string", "maxLength": 2000 }, "can_approve": { "description": "With approval: whether the signed-in GitHub user can give it. Absent when GitHub does not say.", "type": "boolean" } } },
  "TaskSummary": { "type": "object", "required": ["id", "project_id", "key", "title", "kind", "state", "step", "status", "holder", "parent_id", "worktree_id", "branch", "head", "report_id", "stacked_on", "review", "ci", "outcome", "created_at", "updated_at"], "properties": {
    "id": { "$ref": "#/$defs/Uuid7" }, "project_id": { "$ref": "#/$defs/Uuid7" }, "key": { "$ref": "#/$defs/TaskKey" },
    "title": { "type": "string", "minLength": 1, "maxLength": 200 }, "kind": { "$ref": "#/$defs/TaskKind" },
    "state": { "$ref": "#/$defs/TaskState" }, "step": { "$ref": "#/$defs/TaskStep" }, "status": { "$ref": "#/$defs/TaskStatus" },
    "holder": { "oneOf": [{ "type": "object", "required": ["holder", "assignment_id", "purpose"], "properties": { "holder": { "$ref": "#/$defs/TaskHolder" }, "assignment_id": { "$ref": "#/$defs/Uuid7" }, "purpose": { "$ref": "#/$defs/TaskPurpose" } } }, { "type": "null" }] },
    "parent_id": { "oneOf": [{ "$ref": "#/$defs/Uuid7" }, { "type": "null" }] },
    "worktree_id": { "oneOf": [{ "$ref": "#/$defs/Uuid7" }, { "type": "null" }] },
    "branch": { "type": ["string", "null"], "minLength": 1, "maxLength": 255 },
    "head": { "description": "The commit the task offers (tasks.md 1.3).", "oneOf": [{ "$ref": "#/$defs/CommitId" }, { "type": "null" }] },
    "report_id": { "description": "The report it offers when head is null.", "oneOf": [{ "$ref": "#/$defs/Uuid7" }, { "type": "null" }] },
    "stacked_on": { "description": "The unmerged task this one builds on.", "oneOf": [{ "$ref": "#/$defs/Uuid7" }, { "type": "null" }] },
    "review": { "oneOf": [{ "type": "object", "required": ["rounds_used", "max_rounds", "verdict", "accepted_by", "covers"], "properties": { "parts": { "$ref": "#/$defs/TaskReviewProgress" }, "rounds_used": { "description": "Review rounds admitted since the task was last opened.", "type": "integer", "minimum": 0 }, "max_rounds": { "type": "integer", "minimum": 1, "maximum": 10 }, "verdict": { "enum": ["approve", "changes", null] }, "accepted_by": { "enum": ["review", "lead", null] }, "covers": { "description": "Whether current review evidence covers what the task offers now (tasks.md 5.2).", "type": "boolean" } } }, { "type": "null" }] },
    "ci": { "description": "The required checks of head (tasks.md 5.3).", "enum": ["none", "missing", "running", "passed", "failed", "unavailable"] },
    "ci_reason": { "description": "Why ci is none although the checks are asked for: the repository has none (tasks.md 5.3). Absent otherwise.", "enum": ["no_checks"] },
    "ci_standing": { "description": "Absent when nothing stands still.", "$ref": "#/$defs/TaskCiStanding" },
    "ci_told": { "description": "While CI is failed or stalled: the roles its notice goes to beside the lead or plan holder, that is the author and the PM (tasks.md 5.3). Empty when neither exists, absent otherwise.", "type": "array", "maxItems": 2, "items": { "$ref": "#/$defs/Uuid7" } },
    "not_done": { "description": "What the ready returns left out (strictness.md 6). Absent while nothing was handed in, and for a hand-in from before this field.", "$ref": "#/$defs/TaskNotDone" },
    "outcome": { "oneOf": [{ "$ref": "#/$defs/TaskOutcome" }, { "type": "null" }] },
    "created_at": { "$ref": "#/$defs/Timestamp" }, "updated_at": { "$ref": "#/$defs/Timestamp" } } },
  "TaskDetail": { "allOf": [{ "$ref": "#/$defs/TaskSummary" }], "type": "object", "required": ["body", "words", "max_review_rounds", "created_by", "assignments", "reviews", "verifications", "findings", "same_maker", "checks", "merge", "close", "earlier_closes"], "properties": {
    "body": { "type": "string", "maxLength": 65536 }, "words": { "type": "array", "maxItems": 50, "items": { "$ref": "#/$defs/TaskWords" } },
    "max_review_rounds": { "type": "integer", "minimum": 1, "maximum": 10 }, "created_by": { "$ref": "#/$defs/TaskActor" },
    "assignments": { "description": "Oldest first, all of them.", "type": "array", "items": { "$ref": "#/$defs/TaskAssignment" } },
    "reviews": { "type": "array", "items": { "$ref": "#/$defs/TaskReviewReceipt" } },
    "verifications": { "type": "array", "items": { "$ref": "#/$defs/TaskFixVerification" } },
    "findings": { "type": "array", "items": { "$ref": "#/$defs/TaskFinding" } },
    "same_maker": { "type": "array", "items": { "$ref": "#/$defs/TaskSameMaker" } },
    "checks": { "description": "The CI receipts of head, every attempt.", "type": "array", "items": { "$ref": "#/$defs/TaskCiReceipt" } },
    "merge": { "oneOf": [{ "$ref": "#/$defs/TaskMergeReceipt" }, { "type": "null" }] },
    "close": { "oneOf": [{ "$ref": "#/$defs/TaskClose" }, { "type": "null" }] },
    "earlier_closes": { "description": "Closes that a reopening ended, newest first.", "type": "array", "maxItems": 20, "items": { "$ref": "#/$defs/TaskClose" } } } },
  "TaskNotDoneItem": { "description": "One line, \"what: why\".", "type": "string", "minLength": 1, "maxLength": 300, "pattern": "^[^\\u0000-\\u001f\\u007f-\\u009f\\u2028\\u2029]*[^\\u0000-\\u0020\\u007f-\\u009f\\u2028\\u2029][^\\u0000-\\u001f\\u007f-\\u009f\\u2028\\u2029]*$" },
  "TaskNotDone": { "type": "object", "required": ["items", "assignment_id", "at"], "properties": { "items": { "description": "Empty when everything was done; null when the newest return of work did not say.", "oneOf": [{ "type": "array", "items": { "$ref": "#/$defs/TaskNotDoneItem" } }, { "type": "null" }] }, "assignment_id": { "description": "The return that last changed the list.", "$ref": "#/$defs/Uuid7" }, "at": { "$ref": "#/$defs/Timestamp" }, "seen_at": { "description": "When the person took note of the items.", "$ref": "#/$defs/Timestamp" } } },
  "TaskEvent": { "description": "One row of the journal (tasks.md 1.4).", "type": "object", "required": ["n", "task_id", "project_id", "kind", "by", "at", "data"], "properties": {
    "n": { "type": "integer", "minimum": 1 }, "task_id": { "$ref": "#/$defs/Uuid7" }, "project_id": { "$ref": "#/$defs/Uuid7" },
    "kind": { "enum": ["created", "updated", "dispatched", "returned", "withdrawn", "session_changed", "reassigned", "worker_ended", "worker_warned", "raised", "head_changed", "review_submitted", "finding_resolved", "fix_verified", "same_maker_allowed", "review_carried", "ci_updated", "merge_approved", "merged", "closed", "reopened", "regression"] },
    "by": { "$ref": "#/$defs/TaskActor" }, "at": { "$ref": "#/$defs/Timestamp" },
    "data": { "description": "The ids of the rows the event names (tasks.md 1.4).", "type": "object", "properties": { "assignment_id": { "$ref": "#/$defs/Uuid7" }, "receipt_id": { "$ref": "#/$defs/Uuid7" }, "finding": { "$ref": "#/$defs/TaskFindingId" }, "head": { "$ref": "#/$defs/CommitId" }, "fields": { "type": "array", "maxItems": 20, "items": { "type": "string", "maxLength": 64 } }, "cause": { "description": "session_changed: the first four. dispatched with continues: the next three. reassigned: no_planner.", "enum": ["restart", "resume", "move", "handover", "limit", "exited", "replaced", "no_planner"] }, "from": { "$ref": "#/$defs/TaskHolder" }, "to": { "$ref": "#/$defs/TaskHolder" }, "note": { "$ref": "#/$defs/TaskText" }, "worker_ended": { "description": "worker_ended: a copy of the record as it was written.", "$ref": "#/$defs/TaskWorkerEnded" }, "worker_warning": { "description": "worker_warned: the same.", "$ref": "#/$defs/TaskWorkerWarning" }, "message_id": { "description": "raised.", "$ref": "#/$defs/Uuid7" }, "raised_to": { "description": "raised.", "enum": ["pm", "owner"] } } } } },
  "TaskMailTo": { "oneOf": [
    { "type": "object", "required": ["kind", "role_id"], "properties": { "kind": { "const": "role" }, "role_id": { "$ref": "#/$defs/Uuid7" } }, "additionalProperties": false },
    { "type": "object", "required": ["kind", "session"], "properties": { "kind": { "const": "cli" }, "session": { "$ref": "#/$defs/Slug" } }, "additionalProperties": false },
    { "type": "object", "required": ["kind", "key"], "properties": { "kind": { "const": "role_key" }, "key": { "$ref": "#/$defs/Slug" } }, "additionalProperties": false },
    { "type": "object", "required": ["kind"], "properties": { "kind": { "enum": ["dispatcher", "owner"] } }, "additionalProperties": false } ] },
  "TaskMailText": { "type": "string", "minLength": 1, "maxLength": 16384 },
  "TaskNotice": { "description": "What a notice is about, so a reader tells the events apart without parsing text (tasks.md 3.1).", "type": "object", "required": ["event", "n", "assignment_id", "receipt_id"], "properties": {
    "subject": { "description": "hand_in when ready, verdict, and worker_stopped of a review: what it is about.", "$ref": "#/$defs/TaskSubjectRef" },
    "message_id": { "description": "unanswered and answered: the question. unread: the oldest unread notice.", "$ref": "#/$defs/Uuid7" },
    "event": { "enum": ["dispatched", "hand_in", "verdict", "withdrawn", "worker_stopped", "worker_started", "worker_warning", "unanswered", "unread", "answered", "ci_final", "ci_stalled", "reassigned", "closed", "mail_failed", "recovered", "recovery_failed", "strictness_changed"] },
    "n": { "description": "The journal row; null for worker_started, worker_warning with result return_stop_wait, answered, ci_stalled, mail_failed, recovered, recovery_failed and strictness_changed.", "type": ["integer", "null"], "minimum": 1 },
    "assignment_id": { "oneOf": [{ "$ref": "#/$defs/Uuid7" }, { "type": "null" }] }, "receipt_id": { "oneOf": [{ "$ref": "#/$defs/Uuid7" }, { "type": "null" }] }, "result": { "description": "hand_in: ready, blocked or declined. verdict: approve or changes. worker_stopped: its reason. worker_warning: its kind (silent, repeating, refusals), or return_stop_wait for a queued dispatch. withdrawn: recalled, closed, role_removed or taken_over. ci_final: passed or failed. ci_stalled: not_started or no_change.", "type": "string", "maxLength": 32 },
    "run": { "description": "ci_stalled: the workflow run and attempt that stands still, when the check has one.", "type": "object", "required": ["id", "attempt"], "properties": { "id": { "type": "integer", "minimum": 1 }, "attempt": { "type": "integer", "minimum": 1 } } } } },
  "TaskMailDelivery": { "type": "object", "required": ["state", "reach", "deliveries", "delivered_at", "acked_at", "nudge", "failed"], "properties": {
    "state": { "enum": ["queued", "delivered", "acked", "failed"] },
    "reach": { "description": "How a queued message can reach the recipient now (tasks.md 3.3).", "enum": ["waiting", "nudge", "on_read", "stopped", "owner"] },
    "deliveries": { "type": "integer", "minimum": 0, "maximum": 3 },
    "delivered_at": { "oneOf": [{ "$ref": "#/$defs/Timestamp" }, { "type": "null" }] },
    "acked_at": { "oneOf": [{ "$ref": "#/$defs/Timestamp" }, { "type": "null" }] },
    "nudge": { "oneOf": [{ "type": "object", "required": ["at", "result"], "properties": { "at": { "$ref": "#/$defs/Timestamp" }, "result": { "enum": ["confirmed", "unconfirmed", "no_source", "pending"] } } }, { "type": "null" }] },
    "failed": { "enum": ["role_removed", "not_acknowledged", null] } } },
  "TaskMail": { "type": "object", "required": ["id", "project_id", "task_id", "origin", "from", "to", "kind", "notice", "text", "reply_to", "sent_at", "delivery"], "properties": {
    "id": { "$ref": "#/$defs/Uuid7" }, "project_id": { "$ref": "#/$defs/Uuid7" }, "task_id": { "oneOf": [{ "$ref": "#/$defs/Uuid7" }, { "type": "null" }] },
    "origin": { "description": "core-ipc 7: the installation the message was written on, kept when another forwards it.", "type": "object", "required": ["installation_id"], "properties": { "installation_id": { "$ref": "#/$defs/Uuid7" } } },
    "from": { "$ref": "#/$defs/TaskActor" },
    "to": { "oneOf": [{ "$ref": "#/$defs/TaskHolder" }, { "type": "object", "required": ["kind"], "properties": { "kind": { "const": "owner" } }, "additionalProperties": false }] },
    "kind": { "enum": ["note", "question", "answer", "notice"] }, "notice": { "description": "Set when kind is notice.", "oneOf": [{ "$ref": "#/$defs/TaskNotice" }, { "type": "null" }] }, "text": { "$ref": "#/$defs/TaskMailText" },
    "reply_to": { "oneOf": [{ "$ref": "#/$defs/Uuid7" }, { "type": "null" }] }, "sent_at": { "$ref": "#/$defs/Timestamp" }, "raised": { "description": "tasks.md 3.6: the last step it went up to; absent before the first.", "type": "object", "required": ["to", "at"], "properties": { "to": { "enum": ["pm", "owner"] }, "at": { "$ref": "#/$defs/Timestamp" }, "pm": { "description": "The role that was asked at the step to the PM, when there was one.", "$ref": "#/$defs/Uuid7" } } }, "delivery": { "$ref": "#/$defs/TaskMailDelivery" } } },
  "TaskFindingId": { "description": "The round it was first reported in and its number there. It keeps the id when its severity changes (tasks.md 5.2).", "type": "string", "pattern": "^F[1-9][0-9]?\\.[1-9][0-9]{0,2}$" },
  "TaskFinding": { "description": "One finding over all rounds.", "type": "object", "required": ["id", "severity", "reported", "action"], "properties": {
    "id": { "$ref": "#/$defs/TaskFindingId" }, "severity": { "description": "As last reported.", "enum": ["blocking", "minor"] },
    "reported": { "description": "Oldest first: what each review that named it said.", "type": "array", "minItems": 1, "maxItems": 99, "items": { "type": "object", "required": ["receipt_id", "severity", "trigger", "where", "text"], "properties": { "receipt_id": { "$ref": "#/$defs/Uuid7" }, "severity": { "enum": ["blocking", "minor"] }, "trigger": { "description": "Whether the reviewer saw it happen or built the case.", "enum": ["observed", "constructed"] }, "where": { "type": ["string", "null"], "minLength": 1, "maxLength": 500 }, "text": { "type": "string", "minLength": 1, "maxLength": 4000 } } } },
    "action": { "description": "null while open, and again when a later review reports it anew.", "oneOf": [{ "type": "object", "required": ["action", "ref", "by", "at"], "properties": { "action": { "enum": ["fixed", "backlog", "dropped"] }, "ref": { "$ref": "#/$defs/TaskText" }, "by": { "$ref": "#/$defs/TaskActor" }, "at": { "$ref": "#/$defs/Timestamp" } } }, { "type": "null" }] } } },
  "TaskReviewReceipt": { "description": "An independent review (tasks.md 5.2).", "type": "object", "required": ["id", "task_id", "assignment_id", "round", "subject", "by", "vendors", "author_vendors", "same_maker_id", "verdict", "blocking", "minor", "finding_ids", "files", "report", "at"], "properties": {
    "budget_round": { "type": "integer", "minimum": 1 },
    "part": { "$ref": "#/$defs/TaskReviewPart" },
    "id": { "$ref": "#/$defs/Uuid7" }, "task_id": { "$ref": "#/$defs/Uuid7" }, "assignment_id": { "$ref": "#/$defs/Uuid7" }, "round": { "type": "integer", "minimum": 1, "maximum": 99 },
    "subject": { "description": "The assignment's, fixed at dispatch.", "$ref": "#/$defs/TaskSubject" }, "by": { "$ref": "#/$defs/TaskActor" },
    "vendors": { "type": "array", "minItems": 1, "maxItems": 7, "uniqueItems": true, "items": { "$ref": "#/$defs/TaskVendor" } },
    "author_vendors": { "description": "At submission. The merge check uses the authors up to its own moment.", "type": "array", "maxItems": 7, "uniqueItems": true, "items": { "$ref": "#/$defs/TaskVendor" } },
    "same_maker_id": { "oneOf": [{ "$ref": "#/$defs/Uuid7" }, { "type": "null" }] },
    "verdict": { "enum": ["approve", "changes"] }, "blocking": { "type": "integer", "minimum": 0, "maximum": 200 }, "minor": { "type": "integer", "minimum": 0, "maximum": 200 },
    "finding_ids": { "type": "array", "maxItems": 200, "items": { "$ref": "#/$defs/TaskFindingId" } },
    "files": { "oneOf": [{ "type": "object", "required": ["changed", "unnamed_count", "unnamed"], "properties": { "changed": { "type": "integer", "minimum": 0 }, "unnamed_count": { "type": "integer", "minimum": 0 }, "unnamed": { "description": "The first 50.", "type": "array", "maxItems": 50, "items": { "type": "string", "maxLength": 4096 } } } }, { "type": "null" }] },
    "report": { "$ref": "#/$defs/TaskReportRef" }, "at": { "$ref": "#/$defs/Timestamp" } } },
  "TaskFixVerification": { "description": "The lead's check of a bounded fix after an independent review (tasks.md 5.2).", "type": "object", "required": ["id", "task_id", "review_id", "cause", "from", "subject", "finding_ids", "ci_receipt_id", "size", "outside", "why_bounded", "report", "by", "at"], "properties": {
    "id": { "$ref": "#/$defs/Uuid7" }, "task_id": { "$ref": "#/$defs/Uuid7" }, "review_id": { "description": "The independent review it goes on from.", "$ref": "#/$defs/Uuid7" },
    "cause": { "enum": ["findings", "ci", "conflict"] }, "from": { "description": "The subject covered before the fix.", "$ref": "#/$defs/TaskSubject" }, "subject": { "$ref": "#/$defs/TaskSubject" },
    "finding_ids": { "type": "array", "maxItems": 200, "items": { "$ref": "#/$defs/TaskFindingId" } }, "ci_receipt_id": { "description": "cause ci: the failed receipt.", "oneOf": [{ "$ref": "#/$defs/Uuid7" }, { "type": "null" }] },
    "size": { "type": ["object", "null"], "required": ["files", "added", "deleted"], "properties": { "files": { "type": "integer", "minimum": 0 }, "added": { "type": "integer", "minimum": 0 }, "deleted": { "type": "integer", "minimum": 0 } } },
    "outside": { "description": "Files the fix changes that the reviewed change did not; the first 50.", "type": "array", "maxItems": 50, "items": { "type": "string", "maxLength": 4096 } },
    "why_bounded": { "description": "Needed when outside is not empty.", "oneOf": [{ "$ref": "#/$defs/TaskText" }, { "type": "null" }] },
    "report": { "$ref": "#/$defs/TaskReportRef" }, "by": { "$ref": "#/$defs/TaskActor" }, "at": { "$ref": "#/$defs/Timestamp" } } },
  "TaskSameMaker": { "description": "The recorded exception that lets a reviewer of an author's maker count (tasks.md 5.2).", "type": "object", "required": ["id", "task_id", "reviewer_vendors", "author_vendors", "pool", "why", "by", "at"], "properties": {
    "id": { "$ref": "#/$defs/Uuid7" }, "task_id": { "$ref": "#/$defs/Uuid7" }, "reviewer_vendors": { "type": "array", "minItems": 1, "maxItems": 7, "uniqueItems": true, "items": { "$ref": "#/$defs/TaskVendor" } }, "author_vendors": { "type": "array", "minItems": 1, "maxItems": 7, "uniqueItems": true, "items": { "$ref": "#/$defs/TaskVendor" } },
    "pool": { "description": "Every account of another maker the core looked at, and why none could be used.", "type": "array", "maxItems": 100, "items": { "type": "object", "required": ["account_id", "client", "vendor", "reason", "until"], "properties": { "account_id": { "$ref": "#/$defs/Uuid7" }, "client": { "$ref": "#/$defs/AccountClient" }, "vendor": { "$ref": "#/$defs/TaskVendor" }, "reason": { "description": "Of account_unusable (accounts.md 4.4, 7), or one of the last two (tasks.md 5.2).", "enum": ["home_missing", "home_changed", "own_home", "signed_out", "expired", "client_not_installed", "runtime_unavailable", "ceiling_reached", "ceiling_unknown", "share_reached", "share_unknown", "account_held", "key_spending_off", "limit_reached", "needs_approval"] }, "until": { "oneOf": [{ "$ref": "#/$defs/Timestamp" }, { "type": "null" }] } } } },
    "why": { "$ref": "#/$defs/TaskText" }, "by": { "$ref": "#/$defs/TaskActor" }, "at": { "$ref": "#/$defs/Timestamp" } } },
  "TaskCiReceipt": { "description": "One check run on one exact commit, as GitHub reports it (tasks.md 5.3).", "type": "object", "required": ["id", "project_id", "head", "check", "check_id", "app", "status", "conclusion", "run", "runner", "accepted", "refused", "superseded_by", "read_at"], "properties": {
    "id": { "$ref": "#/$defs/Uuid7" }, "project_id": { "$ref": "#/$defs/Uuid7" }, "head": { "$ref": "#/$defs/CommitId" },
    "check": { "type": "string", "minLength": 1, "maxLength": 255 }, "check_id": { "type": "integer", "minimum": 1 }, "app": { "type": ["string", "null"], "maxLength": 100 },
    "status": { "enum": ["queued", "running", "completed", "unknown"] }, "conclusion": { "type": ["string", "null"], "maxLength": 64 },
    "run": { "oneOf": [{ "type": "object", "required": ["id", "attempt", "head", "repository", "workflow", "event", "ref", "url"], "properties": { "id": { "type": "integer", "minimum": 1 }, "attempt": { "description": "The job's run_attempt.", "type": "integer", "minimum": 1 }, "head": { "$ref": "#/$defs/CommitId" }, "repository": { "type": "string", "maxLength": 255 }, "workflow": { "type": "string", "maxLength": 500 }, "event": { "type": "string", "maxLength": 64 }, "ref": { "type": ["string", "null"], "maxLength": 255 }, "url": { "type": "string", "maxLength": 2000 } } }, { "type": "null" }] },
    "runner": { "oneOf": [{ "type": "object", "required": ["labels", "group", "name"], "properties": { "labels": { "type": "array", "maxItems": 50, "items": { "type": "string", "maxLength": 255 } }, "group": { "type": ["string", "null"], "maxLength": 255 }, "name": { "type": ["string", "null"], "maxLength": 255 } } }, { "type": "null" }] },
    "accepted": { "description": "Completed with success, and every condition of the policy holds. Only a receipt that is not superseded decides.", "type": "boolean" },
    "refused": { "description": "The first condition that fails, null when accepted or not finished.", "enum": ["conclusion", "app", "run_head", "repository", "workflow", "event", "ref", "runner", "malformed", null] },
    "superseded_by": { "description": "The receipt of a newer run or attempt of the same check. This one keeps its own result.", "oneOf": [{ "$ref": "#/$defs/Uuid7" }, { "type": "null" }] },
    "read_at": { "$ref": "#/$defs/Timestamp" } } },
  "TaskMergeCheckItem": { "type": "object", "required": ["name", "state", "reason", "evidence"], "properties": {
    "name": { "enum": ["head_is_tip", "base_contained", "worktree_clean", "review_approved", "review_independent", "findings_settled", "files_named", "ci_passed", "no_attribution"] },
    "state": { "enum": ["pass", "fail", "pending", "not_required"] },
    "reason": { "description": "A short code for fail and pending, and no_checks for a ci_passed that is not_required because the repository has no checks (tasks.md 5.4).", "type": ["string", "null"], "maxLength": 64 },
    "evidence": { "description": "Ids of the receipts and the commits the check read.", "type": "object", "properties": { "receipt_ids": { "type": "array", "maxItems": 50, "items": { "$ref": "#/$defs/Uuid7" } }, "commits": { "type": "array", "maxItems": 50, "items": { "$ref": "#/$defs/CommitId" } }, "detail": { "type": "string", "maxLength": 2000 } } } } },
  "TaskMergeMember": { "description": "One task of a merge, in order.", "type": "object", "required": ["task_id", "subject", "items", "covered_by", "commits"], "properties": {
    "task_id": { "$ref": "#/$defs/Uuid7" }, "subject": { "$ref": "#/$defs/TaskSubject" }, "items": { "description": "head_is_tip, worktree_clean, review_approved, review_independent, findings_settled, files_named, no_attribution.", "type": "array", "minItems": 7, "maxItems": 7, "items": { "$ref": "#/$defs/TaskMergeCheckItem" } },
    "covered_by": { "description": "The review, then the verifications after it; how says whether it is for this subject or was carried over a rebase or a merge.", "type": "array", "maxItems": 50, "items": { "type": "object", "required": ["receipt_id", "kind", "how"], "properties": { "receipt_id": { "$ref": "#/$defs/Uuid7" }, "kind": { "enum": ["review", "fix_verification"] }, "how": { "description": "same: base and head are the reviewed ones. carried: rule 2 of tasks.md 5.2.", "enum": ["same", "carried"] } } } },
    "commits": { "description": "Its commits on the target, oldest first; empty before the merge.", "type": "array", "maxItems": 100, "items": { "$ref": "#/$defs/CommitId" } },
    "close": { "description": "Task close as recorded in this merge. Absent before recording and on older receipts.", "$ref": "#/$defs/TaskClose" } } },
  "TaskMergeCheck": { "type": "object", "required": ["project_id", "target", "target_head", "integration_head", "ready", "items", "members", "at"], "properties": {
    "project_id": { "$ref": "#/$defs/Uuid7" }, "target": { "type": ["string", "null"], "maxLength": 255 }, "target_head": { "oneOf": [{ "$ref": "#/$defs/CommitId" }, { "type": "null" }] }, "integration_head": { "description": "The commit that goes to the target and that CI ran on: the last member's head. null for a report.", "oneOf": [{ "$ref": "#/$defs/CommitId" }, { "type": "null" }] },
    "ready": { "type": "boolean" }, "items": { "description": "base_contained, ci_passed.", "type": "array", "minItems": 2, "maxItems": 2, "items": { "$ref": "#/$defs/TaskMergeCheckItem" } },
    "members": { "type": "array", "minItems": 1, "maxItems": 10, "items": { "$ref": "#/$defs/TaskMergeMember" } }, "at": { "$ref": "#/$defs/Timestamp" } } },
  "TaskMergeReceipt": { "description": "One update of the target, for one task or a stack (tasks.md 5.5).", "type": "object", "required": ["id", "project_id", "state", "target", "target_before", "integration_head", "items", "members", "approved_by", "approved_at", "method", "commit", "recorded_by", "merged_at"], "properties": {
    "id": { "$ref": "#/$defs/Uuid7" }, "project_id": { "$ref": "#/$defs/Uuid7" }, "state": { "enum": ["approved", "merged", "void"] }, "target": { "type": ["string", "null"], "maxLength": 255 }, "target_before": { "oneOf": [{ "$ref": "#/$defs/CommitId" }, { "type": "null" }] }, "integration_head": { "description": "The commit that goes to the target and that CI ran on: the last member's head. null for a report.", "oneOf": [{ "$ref": "#/$defs/CommitId" }, { "type": "null" }] },
    "items": { "description": "As they stood at approval, or at recording for a merge nobody approved.", "type": "array", "minItems": 2, "maxItems": 2, "items": { "$ref": "#/$defs/TaskMergeCheckItem" } },
    "members": { "type": "array", "minItems": 1, "maxItems": 10, "items": { "$ref": "#/$defs/TaskMergeMember" } },
    "approved_by": { "description": "null: merged without an approval.", "oneOf": [{ "$ref": "#/$defs/TaskActor" }, { "type": "null" }] }, "approved_at": { "oneOf": [{ "$ref": "#/$defs/Timestamp" }, { "type": "null" }] },
    "method": { "enum": ["ff", "merge", "squash", "none", "other", null] }, "commit": { "description": "The target's commit after the update.", "oneOf": [{ "$ref": "#/$defs/CommitId" }, { "type": "null" }] },
    "recorded_by": { "oneOf": [{ "$ref": "#/$defs/TaskActor" }, { "type": "null" }] }, "merged_at": { "oneOf": [{ "$ref": "#/$defs/Timestamp" }, { "type": "null" }] } } },
  "TaskCiRequirement": { "type": "object", "required": ["check"], "properties": {
    "check": { "type": "string", "minLength": 1, "maxLength": 255 }, "workflow": { "type": "string", "minLength": 1, "maxLength": 500 },
    "events": { "type": "array", "minItems": 1, "maxItems": 10, "uniqueItems": true, "items": { "type": "string", "pattern": "^[a-z_]{1,64}$" } },
    "refs": { "description": "Branch names; a trailing /* matches every branch under the prefix.", "type": "array", "minItems": 1, "maxItems": 20, "uniqueItems": true, "items": { "type": "string", "minLength": 1, "maxLength": 255 } },
    "runner": { "type": "object", "minProperties": 1, "properties": { "hosted": { "description": "GitHub's own machine: the group GitHub Actions and a name of the form GitHub Actions <number>.", "const": true }, "labels": { "description": "Exactly these.", "type": "array", "minItems": 1, "maxItems": 20, "items": { "type": "string", "maxLength": 255 } } }, "additionalProperties": false } }, "additionalProperties": false },
  "TaskCiChecks": { "oneOf": [{ "type": "object", "required": ["mode"], "properties": { "mode": { "enum": ["none", "all"] } }, "additionalProperties": false }, { "type": "object", "required": ["mode", "required"], "properties": { "mode": { "const": "required" }, "required": { "type": "array", "minItems": 1, "maxItems": 20, "items": { "$ref": "#/$defs/TaskCiRequirement" } } }, "additionalProperties": false }] },
  "TaskPolicy": { "description": "Per project, changed by the owner only (tasks.md 5.6).", "type": "object", "required": ["prefix", "target", "independence", "max_review_rounds", "handin", "ci", "refuse_attribution", "require_files_named"], "properties": {
    "prefix": { "$ref": "#/$defs/TaskPrefix" },
    "target": { "type": "object", "required": ["branch", "remote"], "properties": { "branch": { "type": "string", "minLength": 1, "maxLength": 255 }, "remote": { "description": "null: the local branch is the target.", "type": ["string", "null"], "minLength": 1, "maxLength": 100 } }, "additionalProperties": false },
    "independence": { "enum": ["vendor", "role", "none"] }, "max_review_rounds": { "type": "integer", "minimum": 1, "maximum": 10 },
    "handin": { "description": "What a ready return needs (tasks.md 2.2).", "type": "object", "required": ["pushed", "ci"], "properties": { "pushed": { "type": "boolean" }, "ci": { "$ref": "#/$defs/TaskCiChecks" } }, "additionalProperties": false },
    "ci": { "description": "On the commit that is merged (tasks.md 5.3).", "$ref": "#/$defs/TaskCiChecks" },
    "refuse_attribution": { "type": "boolean" }, "require_files_named": { "type": "boolean" } }, "additionalProperties": false },
  "TaskWaitFor": { "description": "tasks.md 4.1.", "oneOf": [
    { "type": "object", "required": ["kind"], "properties": { "kind": { "const": "mail" } }, "additionalProperties": false },
    { "type": "object", "required": ["kind", "task_id"], "properties": { "kind": { "const": "task" }, "task_id": { "$ref": "#/$defs/Uuid7" } }, "additionalProperties": false },
    { "type": "object", "required": ["kind", "project_id", "head"], "properties": { "kind": { "const": "ci" }, "project_id": { "$ref": "#/$defs/Uuid7" }, "head": { "$ref": "#/$defs/CommitId" }, "checks": { "enum": ["merge", "handin"] }, "newer_than": { "description": "A CI receipt: hold only for a later run or attempt of its check.", "$ref": "#/$defs/Uuid7" }, "attempt": { "type": "object", "required": ["run_id", "attempt"], "properties": { "run_id": { "type": "integer", "minimum": 1 }, "attempt": { "type": "integer", "minimum": 1 } }, "additionalProperties": false } }, "additionalProperties": false },
    { "type": "object", "required": ["kind", "message_id"], "properties": { "kind": { "const": "delivered" }, "message_id": { "$ref": "#/$defs/Uuid7" } }, "additionalProperties": false } ] },
  "TaskErrorCode": { "description": "Error codes the tasks feature adds (tasks.md 7.5).", "enum": ["future_time", "not_holder", "task_closed", "task_busy", "stale_head", "worktree_dirty", "role_busy", "not_independent", "round_limit", "merge_refused"] },
  "task_assign_args": { "description": "agent.start's optional assignment member (tasks.md 2.2).", "type": "object", "required": ["task_id", "purpose"], "properties": { "review_part": { "$ref": "#/$defs/TaskReviewPartId" }, "review_plan": { "type": "array", "minItems": 1, "maxItems": 4, "items": { "$ref": "#/$defs/TaskReviewPartSpec" } }, "task_id": { "$ref": "#/$defs/Uuid7" }, "purpose": { "enum": ["lead", "work", "review"] }, "note": { "$ref": "#/$defs/TaskText" }, "continues": { "$ref": "#/$defs/TaskContinues" }, "same_maker": { "$ref": "#/$defs/task_same_maker_args" } }, "additionalProperties": false },
  "task_same_maker_args": { "description": "Ask for the exception of tasks.md 5.2 with this dispatch.", "type": "object", "required": ["why"], "properties": { "why": { "$ref": "#/$defs/TaskText" } }, "additionalProperties": false },
  "task_list_args": { "type": "object", "required": ["project_id"], "properties": { "project_id": { "$ref": "#/$defs/Uuid7" }, "state": { "enum": ["open", "closed", "all"] }, "parent_id": { "$ref": "#/$defs/Uuid7" }, "holder": { "$ref": "#/$defs/TaskHolder" }, "not_done": { "description": "Only tasks with something left out that the person has not taken note of (strictness.md 6). With the feature not_done.", "const": true }, "before": { "description": "The last id of the previous page.", "$ref": "#/$defs/Uuid7" }, "limit": { "type": "integer", "minimum": 1, "maximum": 500 } }, "additionalProperties": false },
  "task_list_result": { "type": "object", "required": ["tasks", "next"], "properties": { "tasks": { "type": "array", "maxItems": 500, "items": { "$ref": "#/$defs/TaskSummary" } }, "next": { "oneOf": [{ "$ref": "#/$defs/Uuid7" }, { "type": "null" }] } } },
  "task_get_args": { "type": "object", "required": ["task"], "properties": { "task": { "$ref": "#/$defs/TaskRef" } }, "additionalProperties": false },
  "task_get_result": { "type": "object", "required": ["task"], "properties": { "task": { "$ref": "#/$defs/TaskDetail" } } },
  "task_diff_args": { "type": "object", "required": ["task_id", "project_id", "base", "head"], "properties": {
    "task_id": { "$ref": "#/$defs/Uuid7" }, "project_id": { "$ref": "#/$defs/Uuid7" },
    "base": { "$ref": "#/$defs/CommitId" }, "head": { "$ref": "#/$defs/CommitId" }
  }, "additionalProperties": false },
  "TaskDiffLine": { "type": "object", "required": ["kind", "old_line", "new_line", "text"], "properties": {
    "kind": { "enum": ["context", "add", "delete", "hunk"] },
    "old_line": { "type": ["integer", "null"], "minimum": 1, "maximum": 4294967295 },
    "new_line": { "type": ["integer", "null"], "minimum": 1, "maximum": 4294967295 },
    "text": { "type": "string", "maxLength": 8192 }
  } },
  "TaskDiffFile": { "type": "object", "required": ["status", "old_path", "new_path", "binary", "truncated", "lines"], "properties": {
    "status": { "enum": ["added", "deleted", "modified", "renamed"] },
    "old_path": { "type": ["string", "null"], "minLength": 1, "maxLength": 4096 },
    "new_path": { "type": ["string", "null"], "minLength": 1, "maxLength": 4096 },
    "binary": { "type": "boolean" }, "truncated": { "type": "boolean" },
    "lines": { "type": "array", "maxItems": 8192, "items": { "$ref": "#/$defs/TaskDiffLine" } }
  } },
  "task_diff_result": { "type": "object", "required": ["task_id", "project_id", "base", "head", "files", "truncated"], "properties": {
    "task_id": { "$ref": "#/$defs/Uuid7" }, "project_id": { "$ref": "#/$defs/Uuid7" },
    "base": { "$ref": "#/$defs/CommitId" }, "head": { "$ref": "#/$defs/CommitId" },
    "files": { "type": "array", "maxItems": 128, "items": { "$ref": "#/$defs/TaskDiffFile" } },
    "truncated": { "type": "boolean" }
  } },
  "task_events_args": { "type": "object", "required": ["task_id"], "properties": { "task_id": { "$ref": "#/$defs/Uuid7" }, "before_n": { "type": "integer", "minimum": 1 }, "limit": { "type": "integer", "minimum": 1, "maximum": 500 } }, "additionalProperties": false },
  "task_events_result": { "type": "object", "required": ["events", "next"], "properties": { "events": { "description": "Newest first.", "type": "array", "maxItems": 500, "items": { "$ref": "#/$defs/TaskEvent" } }, "next": { "type": ["integer", "null"], "minimum": 1 } } },
  "task_report_args": { "type": "object", "required": ["report_id"], "properties": { "report_id": { "$ref": "#/$defs/Uuid7" } }, "additionalProperties": false },
  "task_report_result": { "type": "object", "required": ["report", "text"], "properties": { "report": { "$ref": "#/$defs/TaskReportRef" }, "text": { "type": ["string", "null"], "maxLength": 262144 } } },
  "task_create_args": { "type": "object", "required": ["project_id", "title", "kind"], "properties": { "project_id": { "$ref": "#/$defs/Uuid7" }, "key": { "description": "Omitted: the project's next number.", "$ref": "#/$defs/TaskKey" }, "title": { "type": "string", "minLength": 1, "maxLength": 200 }, "kind": { "$ref": "#/$defs/TaskKind" }, "body": { "type": "string", "maxLength": 65536 }, "words": { "type": "array", "maxItems": 50, "items": { "$ref": "#/$defs/TaskWords" } }, "parent_id": { "$ref": "#/$defs/Uuid7" }, "stacked_on": { "$ref": "#/$defs/Uuid7" }, "max_review_rounds": { "type": "integer", "minimum": 1, "maximum": 10 }, "target": { "description": "The branch it is merged into (strictness.md 3). Omitted: the parent task's, else the policy's.", "$ref": "#/$defs/BranchName" } }, "additionalProperties": false },
  "task_result": { "description": "The task after the operation.", "type": "object", "required": ["task"], "properties": { "task": { "$ref": "#/$defs/TaskSummary" }, "assignment_id": { "description": "dispatch, recall, return and review.submit: the assignment they opened or ended.", "$ref": "#/$defs/Uuid7" }, "receipt_id": { "description": "review.submit, review.verify_fix, review.allow_same_maker: the record.", "$ref": "#/$defs/Uuid7" } } },
  "task_update_args": { "type": "object", "required": ["task_id"], "minProperties": 2, "properties": { "task_id": { "$ref": "#/$defs/Uuid7" }, "title": { "type": "string", "minLength": 1, "maxLength": 200 }, "kind": { "$ref": "#/$defs/TaskKind" }, "body": { "type": "string", "maxLength": 65536 }, "head": { "description": "From a plan or lead holder: the new tip to offer, after a rebase or a merge (tasks.md 1.3).", "$ref": "#/$defs/CommitId" }, "add_words": { "type": "array", "minItems": 1, "maxItems": 50, "items": { "$ref": "#/$defs/TaskWords" } }, "worktree_id": { "$ref": "#/$defs/Uuid7" }, "stacked_on": { "oneOf": [{ "$ref": "#/$defs/Uuid7" }, { "type": "null" }] }, "max_review_rounds": { "type": "integer", "minimum": 1, "maximum": 10 }, "target": { "description": "null: the parent task's again, else the policy's.", "oneOf": [{ "$ref": "#/$defs/BranchName" }, { "type": "null" }] } }, "additionalProperties": false },
  "task_dispatch_args": { "type": "object", "required": ["task_id", "to", "purpose"], "properties": { "review_part": { "$ref": "#/$defs/TaskReviewPartId" }, "review_plan": { "type": "array", "minItems": 1, "maxItems": 4, "items": { "$ref": "#/$defs/TaskReviewPartSpec" } }, "task_id": { "$ref": "#/$defs/Uuid7" }, "to": { "$ref": "#/$defs/TaskHolder" }, "purpose": { "enum": ["lead", "work", "review"] }, "note": { "$ref": "#/$defs/TaskText" }, "continues": { "$ref": "#/$defs/TaskContinues" }, "same_maker": { "$ref": "#/$defs/task_same_maker_args" } }, "additionalProperties": false },
  "task_return_args": { "type": "object", "required": ["task_id", "result", "summary"], "properties": { "task_id": { "$ref": "#/$defs/Uuid7" }, "result": { "enum": ["ready", "blocked", "declined"] }, "summary": { "$ref": "#/$defs/TaskText" }, "head": { "$ref": "#/$defs/CommitId" }, "report": { "type": "string", "minLength": 1, "maxLength": 262144 }, "not_done": { "description": "With the feature not_done, required for ready and refused for the others: what was left out, empty when nothing was (strictness.md 6).", "type": "array", "maxItems": 10, "items": { "$ref": "#/$defs/TaskNotDoneItem" } } }, "additionalProperties": false },
  "task_not_done_seen_args": { "type": "object", "required": ["task_id", "at"], "properties": { "task_id": { "$ref": "#/$defs/Uuid7" }, "at": { "description": "not_done.at of the list that was on the screen. When a later return has changed the list, nothing is marked.", "$ref": "#/$defs/Timestamp" } }, "additionalProperties": false },
  "task_recall_args": { "type": "object", "required": ["assignment_id", "why"], "properties": { "assignment_id": { "$ref": "#/$defs/Uuid7" }, "why": { "$ref": "#/$defs/TaskText" } }, "additionalProperties": false },
  "task_reassign_args": { "type": "object", "required": ["project_id", "from", "to"], "properties": { "project_id": { "$ref": "#/$defs/Uuid7" }, "from": { "$ref": "#/$defs/TaskHolder" }, "to": { "$ref": "#/$defs/TaskHolder" }, "task_ids": { "description": "Omitted: every task it holds for plan or lead, and its unread mail.", "type": "array", "minItems": 1, "maxItems": 500, "uniqueItems": true, "items": { "$ref": "#/$defs/Uuid7" } } }, "additionalProperties": false },
  "task_reassign_result": { "type": "object", "required": ["tasks", "messages"], "properties": { "tasks": { "type": "array", "maxItems": 500, "items": { "$ref": "#/$defs/TaskSummary" } }, "messages": { "description": "How many unread messages moved.", "type": "integer", "minimum": 0 } } },
  "task_close_args": { "type": "object", "required": ["task_id", "outcome"], "properties": { "task_id": { "$ref": "#/$defs/Uuid7" }, "outcome": { "$ref": "#/$defs/TaskOutcome" }, "superseded_by": { "$ref": "#/$defs/Uuid7" }, "note": { "$ref": "#/$defs/TaskText" }, "withdraw": { "description": "End the open assignments below the caller too.", "type": "boolean" }, "typed": { "type": "object", "minProperties": 1, "properties": { "gate": { "enum": ["pass", "fail", "none"] }, "first_gate": { "enum": ["pass", "fail"] }, "reviews": { "type": "integer", "minimum": 0 }, "verdict": { "enum": ["approve", "changes"] }, "serious": { "type": "integer", "minimum": 0 }, "dropped": { "type": "integer", "minimum": 0 }, "rollback": { "type": "integer", "minimum": 0 }, "commits": { "type": "array", "minItems": 1, "maxItems": 100, "items": { "$ref": "#/$defs/CommitId" } } }, "additionalProperties": false } }, "additionalProperties": false },
  "task_reopen_args": { "type": "object", "required": ["task_id", "why"], "properties": { "task_id": { "$ref": "#/$defs/Uuid7" }, "why": { "$ref": "#/$defs/TaskText" }, "regression": { "type": "boolean" } }, "additionalProperties": false },
  "task_policy_get_args": { "type": "object", "required": ["project_id"], "properties": { "project_id": { "$ref": "#/$defs/Uuid7" } }, "additionalProperties": false },
  "task_policy_set_args": { "type": "object", "required": ["project_id", "policy"], "properties": { "project_id": { "$ref": "#/$defs/Uuid7" }, "policy": { "$ref": "#/$defs/TaskPolicy" } }, "additionalProperties": false },
  "task_policy_result": { "type": "object", "required": ["policy"], "properties": { "policy": { "$ref": "#/$defs/TaskPolicy" } } },
  "ExpectedTask": { "type": "object", "required": ["assignment_id", "base", "head"], "properties": { "assignment_id": { "$ref": "#/$defs/Uuid7" }, "base": { "$ref": "#/$defs/CommitId" }, "head": { "$ref": "#/$defs/CommitId" } }, "additionalProperties": false },
  "mail_send_args": { "type": "object", "required": ["project_id", "to", "text"], "properties": { "project_id": { "$ref": "#/$defs/Uuid7" }, "to": { "$ref": "#/$defs/TaskMailTo" }, "kind": { "enum": ["note", "question", "answer"] }, "text": { "$ref": "#/$defs/TaskMailText" }, "task_id": { "$ref": "#/$defs/Uuid7" }, "expected_task": { "$ref": "#/$defs/ExpectedTask" }, "reply_to": { "$ref": "#/$defs/Uuid7" } }, "dependentRequired": { "expected_task": ["task_id"] }, "additionalProperties": false },
  "mail_result": { "type": "object", "required": ["message"], "properties": { "message": { "$ref": "#/$defs/TaskMail" } } },
  "mail_inbox_args": { "type": "object", "properties": { "limit": { "type": "integer", "minimum": 1, "maximum": 100 }, "task_id": { "$ref": "#/$defs/Uuid7" } }, "additionalProperties": false },
  "mail_inbox_result": { "type": "object", "required": ["messages", "more"], "properties": { "messages": { "description": "Oldest first, not acknowledged; now marked delivered to the caller.", "type": "array", "maxItems": 100, "items": { "$ref": "#/$defs/TaskMail" } }, "more": { "type": "integer", "minimum": 0 } } },
  "mail_ack_args": { "type": "object", "required": ["message_ids"], "properties": { "message_ids": { "type": "array", "minItems": 1, "maxItems": 100, "uniqueItems": true, "items": { "$ref": "#/$defs/Uuid7" } } }, "additionalProperties": false },
  "mail_ack_result": { "type": "object", "required": ["messages"], "properties": { "messages": { "type": "array", "maxItems": 100, "items": { "$ref": "#/$defs/TaskMail" } } } },
  "mail_list_args": { "type": "object", "required": ["project_id"], "properties": { "project_id": { "$ref": "#/$defs/Uuid7" }, "task_id": { "$ref": "#/$defs/Uuid7" }, "holder": { "description": "Sent by or to this role or session.", "$ref": "#/$defs/TaskHolder" }, "to_owner": { "type": "boolean" }, "unanswered": { "type": "boolean" }, "unread_raised": { "description": "All unread events of every recipient whose case has reached step 3 (tasks.md 3.6), also those that came later.", "type": "boolean" }, "before": { "$ref": "#/$defs/Uuid7" }, "limit": { "type": "integer", "minimum": 1, "maximum": 200 } }, "additionalProperties": false },
  "mail_list_result": { "type": "object", "required": ["messages", "next"], "properties": { "messages": { "description": "Newest first.", "type": "array", "maxItems": 200, "items": { "$ref": "#/$defs/TaskMail" } }, "next": { "oneOf": [{ "$ref": "#/$defs/Uuid7" }, { "type": "null" }] } } },
  "event_wait_args": { "type": "object", "required": ["for", "wait_ms"], "properties": { "for": { "type": "array", "minItems": 1, "maxItems": 32, "items": { "$ref": "#/$defs/TaskWaitFor" } }, "wait_ms": { "type": "integer", "minimum": 0, "maximum": 60000 } }, "additionalProperties": false },
  "event_wait_result": { "type": "object", "required": ["state", "met", "messages", "now"], "properties": { "state": { "enum": ["met", "timeout", "replaced"] },
    "met": { "description": "The ci and delivered conditions that hold, by their index in for.", "type": "array", "maxItems": 32, "items": { "type": "object", "required": ["index"], "properties": { "index": { "type": "integer", "minimum": 0, "maximum": 31 }, "ci": { "type": "object", "required": ["head", "state", "receipts"], "properties": { "head": { "$ref": "#/$defs/CommitId" }, "state": { "enum": ["passed", "failed"] }, "receipts": { "type": "array", "items": { "$ref": "#/$defs/TaskCiReceipt" } } } }, "message": { "$ref": "#/$defs/TaskMail" } } } },
    "messages": { "description": "With a mail or task condition: the unread messages and notices it covers, oldest first, now marked delivered.", "type": "array", "maxItems": 100, "items": { "$ref": "#/$defs/TaskMail" } }, "now": { "$ref": "#/$defs/Timestamp" } } },
  "review_submit_args": { "type": "object", "required": ["task_id", "of", "verdict", "findings", "report"], "properties": { "task_id": { "$ref": "#/$defs/Uuid7" }, "of": { "$ref": "#/$defs/TaskSubjectRef" }, "verdict": { "enum": ["approve", "changes"] }, "findings": { "type": "array", "maxItems": 200, "items": { "type": "object", "required": ["severity", "trigger", "text"], "properties": { "id": { "description": "An earlier finding that is still there or is now judged differently. Omitted: a new one.", "$ref": "#/$defs/TaskFindingId" }, "severity": { "enum": ["blocking", "minor"] }, "trigger": { "enum": ["observed", "constructed"] }, "where": { "type": "string", "minLength": 1, "maxLength": 500 }, "text": { "type": "string", "minLength": 1, "maxLength": 4000 } }, "additionalProperties": false } }, "report": { "type": "string", "minLength": 1, "maxLength": 262144 } }, "additionalProperties": false },
  "review_resolve_args": { "type": "object", "required": ["task_id", "finding", "action", "ref"], "properties": { "task_id": { "$ref": "#/$defs/Uuid7" }, "finding": { "$ref": "#/$defs/TaskFindingId" }, "action": { "enum": ["fixed", "backlog", "dropped"] }, "ref": { "description": "fixed: a commit id, or a report id for a task that offers a report. backlog: a task key. dropped: the reason.", "$ref": "#/$defs/TaskText" } }, "additionalProperties": false },
  "review_verify_fix_args": { "type": "object", "required": ["task_id", "review_id", "of", "cause", "report"], "properties": { "task_id": { "$ref": "#/$defs/Uuid7" }, "review_id": { "$ref": "#/$defs/Uuid7" }, "of": { "$ref": "#/$defs/TaskSubjectRef" }, "cause": { "enum": ["findings", "ci", "conflict"] }, "ci_receipt_id": { "$ref": "#/$defs/Uuid7" }, "why_bounded": { "$ref": "#/$defs/TaskText" }, "report": { "type": "string", "minLength": 1, "maxLength": 262144 } }, "additionalProperties": false },
  "review_allow_same_maker_args": { "type": "object", "required": ["task_id", "review_id", "why"], "properties": { "task_id": { "$ref": "#/$defs/Uuid7" }, "review_id": { "$ref": "#/$defs/Uuid7" }, "why": { "$ref": "#/$defs/TaskText" } }, "additionalProperties": false },
  "merge_check_args": { "type": "object", "required": ["project_id", "task_ids"], "properties": { "project_id": { "$ref": "#/$defs/Uuid7" }, "task_ids": { "description": "In the order they go onto the target.", "type": "array", "minItems": 1, "maxItems": 10, "uniqueItems": true, "items": { "$ref": "#/$defs/Uuid7" } } }, "additionalProperties": false },
  "merge_check_result": { "type": "object", "required": ["check"], "properties": { "check": { "$ref": "#/$defs/TaskMergeCheck" } } },
  "merge_approve_args": { "type": "object", "required": ["project_id", "members", "integration_head"], "properties": { "project_id": { "$ref": "#/$defs/Uuid7" }, "members": { "type": "array", "minItems": 1, "maxItems": 10, "items": { "type": "object", "required": ["task_id", "head"], "properties": { "task_id": { "$ref": "#/$defs/Uuid7" }, "head": { "$ref": "#/$defs/CommitId" } }, "additionalProperties": false } }, "integration_head": { "$ref": "#/$defs/CommitId" } }, "additionalProperties": false },
  "merge_record_args": { "type": "object", "required": ["project_id", "commit"], "properties": { "project_id": { "$ref": "#/$defs/Uuid7" }, "commit": { "description": "The target's commit after the update.", "$ref": "#/$defs/CommitId" }, "receipt_id": { "description": "The approval.", "$ref": "#/$defs/Uuid7" }, "members": { "description": "For a merge nobody approved.", "type": "array", "minItems": 1, "maxItems": 10, "items": { "type": "object", "required": ["task_id", "head"], "properties": { "task_id": { "$ref": "#/$defs/Uuid7" }, "head": { "$ref": "#/$defs/CommitId" } }, "additionalProperties": false } }, "accept_unverified": { "description": "Record a merge whose content is not the approved one, as method other (tasks.md 5.5).", "type": "boolean" } }, "oneOf": [{ "required": ["receipt_id"] }, { "required": ["members"] }], "additionalProperties": false },
  "merge_receipt_result": { "type": "object", "required": ["receipt", "tasks"], "properties": { "receipt": { "$ref": "#/$defs/TaskMergeReceipt" }, "tasks": { "type": "array", "minItems": 1, "maxItems": 10, "items": { "$ref": "#/$defs/TaskSummary" } } } },
  "task_updated_data": { "type": "object", "required": ["task", "event"], "properties": { "task": { "$ref": "#/$defs/TaskSummary" }, "event": { "oneOf": [{ "$ref": "#/$defs/TaskEvent" }, { "type": "null" }] } } },
  "task_mail_updated_data": { "type": "object", "required": ["message"], "properties": { "message": { "$ref": "#/$defs/TaskMail" } } },
  "UsageTaskMeasures": { "description": "usage.md 4.4 filled from the journal (tasks.md 8.2).", "type": "object", "required": ["closed", "known_first_review", "passed_first_review", "sent_back", "reopened", "regressions", "counted_tokens_per_task", "rating"], "properties": { "closed": { "type": "integer", "minimum": 0 }, "known_first_review": { "type": "integer", "minimum": 0 }, "passed_first_review": { "type": "integer", "minimum": 0 }, "sent_back": { "type": "integer", "minimum": 0 }, "reopened": { "type": "integer", "minimum": 0 }, "regressions": { "type": "integer", "minimum": 0 }, "counted_tokens_per_task": { "type": ["integer", "null"], "minimum": 0 }, "rating": { "enum": ["shown", "too_few", "low_coverage"] } } },
  "UsageTaskKindMeasures": { "allOf": [{ "$ref": "#/$defs/UsageTaskMeasures" }], "type": "object", "required": ["kind"], "properties": { "kind": { "$ref": "#/$defs/TaskKind" } } },
  "UsageOutcomesAvailable": { "description": "The second form of UsageOutcomes, sent only on a connection with the tasks feature (tasks.md 8.2).", "type": "object", "required": ["state", "closed", "mixed", "unattributed", "min_tasks", "min_coverage_percent"], "properties": { "state": { "const": "available" }, "closed": { "type": "integer", "minimum": 0 }, "mixed": { "type": "integer", "minimum": 0 }, "unattributed": { "type": "integer", "minimum": 0 }, "min_tasks": { "const": 10 }, "min_coverage_percent": { "const": 80 } } }
}
```

#### Queued dispatch wire additions

Add `TaskQueuedDispatch` to `common.schema.json` for the return-stop and resume card. The original dispatch `op_id` also identifies the queue record:

```json
{
  "TaskQueuedDispatch": {
    "type": "object",
    "required": ["op_id", "task_id", "dispatcher", "target_role_id", "purpose", "attempt", "created_at", "superseded_at", "state"],
    "properties": {
      "op_id": { "$ref": "#/$defs/Uuid7" },
      "task_id": { "$ref": "#/$defs/Uuid7" },
      "dispatcher": { "$ref": "#/$defs/TaskActor" },
      "target_role_id": { "$ref": "#/$defs/Uuid7" },
      "purpose": { "enum": ["work", "review"] },
      "attempt": { "type": "integer", "minimum": 1 },
      "created_at": { "$ref": "#/$defs/Timestamp" },
      "superseded_at": { "oneOf": [{ "$ref": "#/$defs/Timestamp" }, { "type": "null" }] },
      "state": { "enum": ["queued", "admitted", "refused", "withdrawn", "superseded"] },
      "reason": { "enum": ["author_running", "approval_pending", "stopped_by_person"] },
      "assignment_id": { "$ref": "#/$defs/Uuid7" },
      "error": { "$ref": "#/$defs/ErrorV1" }
    },
    "additionalProperties": false
  }
}
```

- `reason` is present only while queued. `assignment_id` is present only when admitted, and `error` only when refused or while a queued dispatch waits for room (2.2), then without a `reason`. `superseded_at` is non-null only when superseded. Raw dispatch arguments and launch approval proofs stay off this view.
- `task_result` gains optional `queued_dispatch: TaskQueuedDispatch`. A queued `task.dispatch` returns `{task, queued_dispatch}` and omits `assignment_id`. An immediate dispatch keeps the existing assignment response. `TaskDetail` gains optional `queued_dispatches: TaskQueuedDispatch[]`, oldest first. `task.recall` accepts `queued_dispatch_id` as an alternative to `assignment_id`, with exactly one of the two plus `why`. Recall of a queued request returns `{task, queued_dispatch}` with the updated record and uses the existing recall authorization for the dispatcher and its chain.
- `task_result` may include `unread_dispatch: TaskUnreadDispatch` alongside `assignment_id` for a live role whose dispatch letter will remain unread without intervention. It identifies the role by key and title. `resume: true` tells the dispatcher to resume the same conversation. `resume_by_owner: true` tells them to ask the owner. With both false, the response directs them to the agent’s tab for inspection. `kept` (3.3) says that the agent waits for its payer, or for its client's word on who pays; the response then gives that reason and offers no restart.
- `TaskEvent.kind` adds `dispatch_queued` and `dispatch_settled`. Both carry `data.queued_dispatch: TaskQueuedDispatch`. `TaskNotice.event` adds `dispatch_settled` with `queued_dispatch_id: Uuid7` equal to the dispatch `op_id` and `result` equal to the final queue state. It uses `assignment_id` when admitted and null otherwise. Its `receipt_id` is null. For a refusal it carries `error: ErrorV1`. Existing journal and notice fields retain their meanings.

### 7.7 Conformance examples

`tasks.valid.json` has at least one case per request, response and event. For the dispatch queue, include the queued receipt without an assignment id for both blocking reasons, the journal record and settlement notice after admission or refusal, and recall by queue id. The invalid fixtures reject a recall with both ids. Replaying the dispatch receipt still returns the initial queued response after the settlement can be read in `task.get`.

These are the shapes that are easy to get wrong:

```json
[
  { "name": "task.dispatch request: the lead asks for a review", "ref": "tasks.schema.json#/$defs/task_dispatch_request",
    "message": {"t": "req", "id": 41, "op": "task.dispatch", "op_id": "01a254bc-f780-7a01-8a01-5eed00000a01",
      "args": {"task_id": "01a254bc-f780-7101-8101-5eed00000101", "to": {"kind": "role", "role_id": "01a254bc-f780-7203-8203-5eed00000203"}, "purpose": "review", "note": "Look closely at the paging."}} },
  { "name": "review.submit request: the subject is a report", "ref": "tasks.schema.json#/$defs/review_submit_request",
    "message": {"t": "req", "id": 7, "op": "review.submit", "op_id": "01a254bc-f780-7a02-8a02-5eed00000a02",
      "args": {"task_id": "01a254bc-f780-7102-8102-5eed00000102", "of": {"kind": "report", "report_id": "01a254bc-f780-7602-8602-5eed00000602"}, "verdict": "changes", "report": "Second round. The costs are still without a source.", "findings": [{"id": "F1.2", "severity": "blocking", "trigger": "observed", "where": "Costs", "text": "No source for the yearly price."}]}} },
  { "name": "mail.send response: queued for a role that does not show rest", "ref": "tasks.schema.json#/$defs/mail_send_response",
    "message": {"t": "res", "id": 42, "ok": true, "ev": 910,
      "result": {"message": {"id": "01a254bc-f780-7301-8301-5eed00000301", "project_id": "01a254bc-f780-7001-8001-5eed00000001", "task_id": "01a254bc-f780-7101-8101-5eed00000101", "origin": {"installation_id": "01a254bc-f780-7f01-8f01-5eed00000f01"}, "from": {"kind": "role", "role_id": "01a254bc-f780-7201-8201-5eed00000201", "terminal_id": "01a254bc-f780-7401-8401-5eed00000401", "generation": 3}, "to": {"kind": "role", "role_id": "01a254bc-f780-7202-8202-5eed00000202"}, "kind": "note", "notice": null, "text": "Main moved. Rebase before you return.", "reply_to": null, "sent_at": "2026-12-12T03:20:00.000Z", "delivery": {"state": "queued", "reach": "on_read", "deliveries": 0, "delivered_at": null, "acked_at": null, "nudge": null, "failed": null}}}} },
  { "name": "event.wait request: the mailbox and a rerun of failed checks", "ref": "tasks.schema.json#/$defs/event_wait_request",
    "message": {"t": "req", "id": 43, "op": "event.wait",
      "args": {"wait_ms": 60000, "for": [{"kind": "mail"}, {"kind": "ci", "project_id": "01a254bc-f780-7001-8001-5eed00000001", "head": "1111111111111111111111111111111111111111", "newer_than": "01a254bc-f780-7801-8801-5eed00000801"}]}} },
  { "name": "event.wait response: the worker handed in its second attempt", "ref": "tasks.schema.json#/$defs/event_wait_response",
    "message": {"t": "res", "id": 43, "ok": true, "ev": 934,
      "result": {"state": "met", "met": [], "now": "2026-12-12T03:41:07.000Z", "messages": [{"id": "01a254bc-f780-7302-8302-5eed00000302", "project_id": "01a254bc-f780-7001-8001-5eed00000001", "task_id": "01a254bc-f780-7101-8101-5eed00000101", "origin": {"installation_id": "01a254bc-f780-7f01-8f01-5eed00000f01"}, "from": {"kind": "core"}, "to": {"kind": "cli", "session": "lead"}, "kind": "notice", "notice": {"event": "hand_in", "n": 2291, "assignment_id": "01a254bc-f780-7501-8501-5eed00000501", "receipt_id": null, "subject": {"kind": "commit", "head": "2222222222222222222222222222222222222222"}, "result": "ready"}, "text": "SHOP-12 work 2: ready. Paging by id, with tests.", "reply_to": null, "sent_at": "2026-12-12T03:41:06.500Z", "delivery": {"state": "acked", "reach": "waiting", "deliveries": 1, "delivered_at": "2026-12-12T03:41:07.000Z", "acked_at": "2026-12-12T03:41:07.000Z", "nudge": null, "failed": null}}]}} },
  { "name": "review.verify_fix request: one line changed after a failed check", "ref": "tasks.schema.json#/$defs/review_verify_fix_request",
    "message": {"t": "req", "id": 44, "op": "review.verify_fix", "op_id": "01a254bc-f780-7a03-8a03-5eed00000a03",
      "args": {"task_id": "01a254bc-f780-7101-8101-5eed00000101", "review_id": "01a254bc-f780-7701-8701-5eed00000701", "of": {"kind": "commit", "head": "3333333333333333333333333333333333333333"}, "cause": "ci", "ci_receipt_id": "01a254bc-f780-7801-8801-5eed00000801", "report": "The fix orders the imports. Nothing else changed."}} },
  { "name": "merge.check response: a stack of two, the second carried, CI runs", "ref": "tasks.schema.json#/$defs/merge_check_response",
    "message": {"t": "res", "id": 45, "ok": true, "ev": 951,
      "result": {"check": {"project_id": "01a254bc-f780-7001-8001-5eed00000001", "target": "main", "target_head": "4444444444444444444444444444444444444444", "integration_head": "6666666666666666666666666666666666666666", "ready": false, "at": "2026-12-12T04:02:00.000Z",
      "items": [{"name": "base_contained", "state": "pass", "reason": null, "evidence": {"commits": ["4444444444444444444444444444444444444444"]}}, {"name": "ci_passed", "state": "pending", "reason": "running", "evidence": {"receipt_ids": ["01a254bc-f780-7801-8801-5eed00000801"]}}],
      "members": [{"task_id": "01a254bc-f780-7101-8101-5eed00000101", "subject": {"kind": "commit", "base": "4444444444444444444444444444444444444444", "head": "5555555555555555555555555555555555555555"}, "items": [{"name": "head_is_tip", "state": "pass", "reason": null, "evidence": {"commits": ["5555555555555555555555555555555555555555"]}}, {"name": "worktree_clean", "state": "pass", "reason": null, "evidence": {}}, {"name": "review_approved", "state": "pass", "reason": null, "evidence": {"receipt_ids": ["01a254bc-f780-7701-8701-5eed00000701"]}}, {"name": "review_independent", "state": "pass", "reason": null, "evidence": {"receipt_ids": ["01a254bc-f780-7701-8701-5eed00000701"]}}, {"name": "findings_settled", "state": "pass", "reason": null, "evidence": {}}, {"name": "files_named", "state": "not_required", "reason": null, "evidence": {}}, {"name": "no_attribution", "state": "pass", "reason": null, "evidence": {}}], "covered_by": [{"receipt_id": "01a254bc-f780-7701-8701-5eed00000701", "kind": "review", "how": "same"}], "commits": []},
        {"task_id": "01a254bc-f780-7102-8102-5eed00000102", "subject": {"kind": "commit", "base": "5555555555555555555555555555555555555555", "head": "6666666666666666666666666666666666666666"}, "items": [{"name": "head_is_tip", "state": "pass", "reason": null, "evidence": {"commits": ["6666666666666666666666666666666666666666"]}}, {"name": "worktree_clean", "state": "pass", "reason": null, "evidence": {}}, {"name": "review_approved", "state": "pass", "reason": null, "evidence": {"receipt_ids": ["01a254bc-f780-7702-8702-5eed00000702"]}}, {"name": "review_independent", "state": "pass", "reason": null, "evidence": {"receipt_ids": ["01a254bc-f780-7702-8702-5eed00000702"]}}, {"name": "findings_settled", "state": "pass", "reason": null, "evidence": {}}, {"name": "files_named", "state": "not_required", "reason": null, "evidence": {}}, {"name": "no_attribution", "state": "pass", "reason": null, "evidence": {}}], "covered_by": [{"receipt_id": "01a254bc-f780-7702-8702-5eed00000702", "kind": "review", "how": "carried"}], "commits": []}]}}} },
  { "name": "merge.approve refused", "ref": "envelope.schema.json#/$defs/error_response_v1",
    "message": {"t": "res", "id": 46, "ok": false, "ev": 952,
      "error": {"code": "merge_refused", "message": "The merge check does not pass.", "retryable": false, "admitted": false, "details": {"items": [{"name": "review_approved", "task_id": "01a254bc-f780-7102-8102-5eed00000102", "reason": "stale"}, {"name": "ci_passed", "task_id": null, "reason": "running"}]}}} }
]
```

`tasks.invalid.json` has at least: `task.dispatch` with purpose `plan`, and with a holder that has both `role_id` and `session`; `task.return` without `summary`; `review.submit` with a finding without `trigger`, without `of`, and with an `of` that has both a head and a report; `review.verify_fix` without `review_id`; `event.wait` with no condition, with `wait_ms` 60,001, with a `ci` condition without `head`, and with `newer_than` that is no id; `mail.send` with a role address that has both `role_id` and `key`, with kind `notice`, and with 16,385 characters; a key `shop-12`, and one `SHOP-012`; the finding ids `F0.1` and `B1.1`; a merge check with three items for all, and a member with six; `merge.approve` with eleven members; `merge.record` with both `receipt_id` and `members`; a policy with mode `required` and no list, and one without `handin`; `agent.start` with `task.purpose` `plan`.

### 7.8 Rust and the UI wire types

S3-T1 changes, besides the schemas and examples:

- `crates/ade-core/src/wire/tasks.rs` (the types), `wire/requests.rs` (the request variants and `Feature::Tasks`), `wire/decoder.rs` (the family file and the feature's flag), `wire/events.rs`.
- `crates/ade-core/src/ipc/dispatch.rs`: the `Caller` type of 0.1, and the refusal of `Topic::Tasks` without the feature. `crates/ade-core/src/events/mod.rs`: the topic among those a project filters.
- `crates/ade-core/src/store/tasks.rs`, the schema file and the version.
- `crates/ade-core/tests/conformance.rs`: the round trips and the counts.
- `ui/src/ipc/generate-wire.mjs`: `"tasks"` in both family lists, then the regenerated `wire.generated.ts`.

Until the card that implements an operation lands, it answers `unsupported` with `what: "tasks"`, as the handover operations did (core-ipc 16.3).

## 8. What «Модели» gets

usage 4.5 leaves five points to this contract.

### 8.1 Which task a token served

Each usage record of a role is counted for the role's newest `work` or `review` assignment that started at or before the record's timestamp. A role holds one at a time (2.1), so the answer is never two. What an agent still writes after its return, such as its closing sentence, belongs to the task it returned. Records of PMs, leads and standing roles count for no task, since these roles hold many at once.

The sums go into `task_usage`, per assignment, generation and model, in the same transaction that adds the record to `usage_buckets` (adapters 7 rule 5). usage 4.5 proposed a `task_id` in the key of `usage_buckets` instead. A separate table gives the same answer without rebuilding the ledger or changing the paging key of `agent.usage`, and its rows live as long as the task rather than 400 days.

Codex writes no usage yet (usage 0), so its tasks have outcomes and no tokens.

### 8.2 Credit, sample and rating

- Kind: `tasks.kind`.
- Credit. A closed task is credited to one model: the one with at least 90% of the counted tokens of its `work` assignments. Without usage records the launch models decide, when all its `work` generations were launched with the same one. Otherwise the task is `mixed` or, with no model known, `unattributed`; both are counted apart and credited to nobody. Event: a worker's helper runs a small model for 3% of the tokens, and that does not make the task a shared one; a handover to another model halfway does.
- Counted per model and per kind, for tasks whose last close falls into the period: `closed` (outcome `merged`), `known_first_review` (closed with at least one independent review), `passed_first_review` (the first one approved), `sent_back` (the others), `reopened`, `regressions`, and `counted_tokens_per_task` over the tasks that have usage records, else null.
- Rating. The share `passed_first_review / known_first_review` is shown only from 10 closed tasks (`too_few` below) and when at least 80% of the closed tasks have a known first review (`low_coverage` below). Otherwise the view shows the counts. Models are ordered by that share only among those that show one, and the order is per kind, since a model that only got routine tasks would otherwise lead.

On the wire, on a connection with the feature: `UsageOutcomes` may be `UsageOutcomesAvailable`; `UsageModelRow` gains `tasks` (`UsageTaskMeasures`) and `task_kinds` (an array of `UsageTaskKindMeasures`, kinds without a task left out). The `kinds` by role key stay.

## 9. Commands and screens

### 9.1 Commands

Each command is one operation unless the table says otherwise. The program, `--json`, `--project`, `--op-id`, the output and the exit codes are control 2, and so is the rule for long text: `--text-file`, `--report` and `--body` take a file or `-`. A stale head or a refused approval is a refusal of the operation, exit 1. `ade merge check` also exits 1 when `ready` is false. Either way the names of the failing items are on standard error. When the answer to `merge.check` has not come after the 30 s of control 2.5, `ade merge check` exits 5 with `unknown` and says: `The check took too long and its answer did not arrive. Nothing was merged. Run the same command again.` A check merges nothing and approves nothing, so there is nothing to look up first. Only the late answer has this text: a connection that broke before the 30 s, and every other command, keep `The core's answer was lost`. A task is given by key; `<KEY>` may be left out by a role that holds exactly one `work` or `review`. A caller outside names its session with `--session <name>` on each command (control 3.4).

| Command | Operation |
| --- | --- |
| `ade task list [--mine] [--closed]`, `ade task show <KEY>` (first what was left out, of the tasks below it too, and last the person's `words`; the step is not built yet, strictness.md 5), `ade task events <KEY>`, `ade task report <id>` | `task.list`, `task.get`, `task.events`, `task.report` |
| `ade task create --title --kind [--body <file>] [--words <text> --said-at --source] [--parent <KEY>] [--stacked-on <KEY>] [--key <KEY>] [--target <branch>]` | `task.create` |
| `ade task update <KEY> ...`, with `--head <commit>` after a rebase, `--stacked-on <KEY>\|none`, `--max-rounds <n>`, `--target <branch>\|none` | `task.update` |
| `ade strictness get`, `ade strictness set <step>\|none (--branch <branch>\|--task <KEY>) --why "<the person's words>"` | `strictness.get`, `strictness.set` ([strictness.md](strictness.md) 4). `set` is a PM's proposal and waits for the person's answer. Their yes sets the step (the approval is `used` then), and the same request, sent once more, reads it. |
| `ade task dispatch <KEY> --to <role>\|session:<name> --for lead\|work\|review [--note] [--continues <role> --cause limit\|exited\|replaced] [--same-maker <why>]` | `task.dispatch`. Shows whether the brief went to the current session, a new generation started, or dispatch is queued with its id and blocking reason (2.2). For an accepted assignment that the agent will not read on its own, prints the agent’s title and the next action. A refusal seen while the command waits exits 1 and names the cause and the command to run when one applies. `--continues` takes the role whose `work` is taken over, and the command sends that assignment's id. |
| `ade role start ... --task <KEY> --for work\|review [--continues <role> --cause ...] [--same-maker <why>]` | control's command with `task`. `--brief` may then be left out (2.3). With `--for review`, the command uses `reviewer` when `--as` is omitted or `--as worker` is given. It tells the caller when it overrides `worker`. |
| `ade task return <KEY> --ready\|--blocked\|--declined --summary [--head] [--report <file>] [--all-done\|--not-done "<what>: <why>"...]` | `task.return`. `--ready` without `--head` offers the report. `--ready` needs `--all-done` or `--not-done`; without them `ade` prints the same command in both forms, quoted for the shell it runs in, or says to run it again with the answer at its end (strictness.md 6). |
| `ade task reassign --from <role>\|session:<name> --to <role>\|session:<name> [<KEY>...]` | `task.reassign` |
| `ade task recall <KEY> [--queued-dispatch <op-id> or --split-round] --why`, `ade task close <KEY> --as <outcome> [--by <KEY>] [--note] [--withdraw]`, `ade task reopen <KEY> --why [--regression]` | `task.recall`, `task.close`, `task.reopen`. For recall, `--split-round` selects the current split with unassigned parts. `--queued-dispatch` selects a pending dispatch by its original `op_id`. For what the core cannot derive, `close` takes `--gate`, `--first-gate`, `--reviews`, `--verdict`, `--serious`, `--dropped`, `--rollback` and `--commit <id>...` (2.6). It prints the close record with `missing`. |
| `ade mail send [--to <role>\|session:<name>\|owner] [--task <KEY>] [--question] [--reply <id> [--no-answer]] [--wait <seconds>] --text-file <file\|->` | `mail.send`, then `event.wait` with `delivered` for `--wait`: exit 0 when delivered, 5 (`unconfirmed`) when still queued at the deadline, 1 when failed. Role recipients use the same names as `ade role show` (control.md §2). The CLI sends the resolved role id. Without `--to` the recipient is the dispatcher. A reply is an answer; with `--no-answer` it says only that somebody is on it (3.6). |
| `ade mail inbox`, `ade mail ack <id>...` | `mail.inbox`, `mail.ack` |
| `ade event wait [--task <KEY>...] [--ci <commit> [--handin] [--newer-than <receipt>] [--attempt <run>/<n>]] [--no-mail] [--timeout <seconds>]` | `event.wait`, repeated (4.2); for a role that waits for its mail until an event. One line per event, as in 2.7: what happened, the key, purpose and attempt, the result, the commit or receipt. |
| `ade review submit <KEY> --approve\|--changes --head <commit>\|--of-report <id> --findings <file> --report <file>` | `review.submit`; the findings file is a JSON array as in the args |
| `ade review resolve <KEY> <finding> --fixed <commit>\|--fixed-in-report <id>\|--backlog <KEY>\|--dropped <why>`, `ade review verify-fix <KEY> --review <id> --head <commit>\|--of-report <id> --cause findings\|ci\|conflict [--ci-receipt <id>] [--why-bounded <why>] --report <file>`, `ade review allow-same-maker <KEY> --review <id> --why` | `review.resolve`, `review.verify_fix`, `review.allow_same_maker` |
| `ade merge check <KEY>...`, `ade merge approve <KEY>... --head <integration commit>`, `ade merge record <KEY>... --commit <commit>` | `merge.check`, `merge.approve`, `merge.record`. Several keys are a stack in that order. `approve` prints each member's own head and sends it. `record` uses the approval that names exactly these tasks, else the tasks themselves. |

What they replace in our own team's work: the one-line sender to a standing role (`ade mail send --wait`), the waiter for a report file (`ade event wait`), the closing command with its typed fields (`merge.record` and `ade task close`), and the pre-merge guard (`ade merge check` and `approve`).

A task from its creation to the merge, as a lead types it. The lead may be a role in ADE or a session of the set `lead`. In this project two independent reviews are the most a task gets (`max_review_rounds` 2):

```text
ade task create --title "Paging by id" --kind implementation --body brief.md          SHOP-12
ade worktree create shop-12 --base origin/main
ade role start dev-12 --worktree shop-12 --client claude_code --task SHOP-12 --for work
ade event wait                         hand-in SHOP-12 work 1: ready, 1111111
ade role start rev-12 --worktree shop-12 --client codex --task SHOP-12 --for review
ade event wait                         verdict SHOP-12 review 1: changes, F1.1 F1.2
                                       (the fix of 2.7, returned as 2222222)
ade review verify-fix SHOP-12 --review <id> --head 2222222 --cause findings --report check.md
                                       (main moved: rebase, push, start the full gate on 4444444)
ade task update SHOP-12 --head 4444444
ade event wait --ci 4444444            checks SHOP-12 4444444: passed, gate, run 4890 attempt 1
ade merge check SHOP-12                ready; review 1 and the lead's check, carried from 2222222
ade merge approve SHOP-12 --head 4444444
                                       (git push of 4444444 to main)
ade merge record SHOP-12 --commit 4444444
```

### 9.2 Screens

The views exist on demo data and keep their layout. A core-backed `TeamSource` replaces the demo one when a core is connected. The demo types change only where the table says so.

| Place | What it shows | From |
| --- | --- | --- |
| «Задачи», the board | five steps with counts, the open tasks, then the closed ones. A row: key, title, holder, status, review round | `task.list`, `task.updated` |
| Task, «Путь задачи» and «Кто кому передал» | one line per dispatch, return, recall and new session | `TaskDetail.assignments`; `replace` from `session_changed`, and from `continues` with its cause |
| Task, the request | new: the words as they were said with their dates, then the brief, folded on a phone | `words`, `body` |
| Task, «Переписка агентов» | the messages, each with its delivery state. A question to the owner, or one raised to the owner (3.6), has an answer field under it. | `mail.list`, `mail.updated`, `mail.send` |
| Task, «Ревью» | each round with the reviewer, its model's maker, the verdict and the report on tap; between the rounds the lead's own checks of a fix, under that name; the findings once each, with every severity they had and what became of them. A receipt that does not cover what the task offers is marked, and so is an exception for the same maker, with its reason. | `reviews`, `verifications`, `findings`, `same_maker`, `task.report` |
| Task, «Проверки» | the required checks of the head, each attempt with a link to its run, and why one does not count; above them, in words, a check that has not started, a run without a change or a wait for approval, with the time of the last change and a link | `checks`, `ci_standing` |
| Task, «Слияние» | the nine items, the failing ones first; for a stack the tasks in their order, each with its own seven; the approval; after the merge the commits and the method | `merge.check` when opened and on `task.updated`, `merge` |
| «Ждёт вас» | one row per open question to the owner or raised to the owner (3.6), with the project, the task and who asks, next to the rows that exist; the project's own card leaves the project out. A tap shows the whole question in its row, with the answer field under it. A question that closed while the person was typing an answer stays with the text until it is sent or emptied; it counts for nothing, and its button keeps the text as a note. One row for each role or session that does not read what happened to its tasks (3.6). A tap opens the role's tab. A session from outside has none, so its row stands under the session's name and opens the task of its oldest unread event. | `mail.list` with `to_owner` and `unanswered`, which includes raised questions; `mail.list` with `unread_raised`: all unread events of each recipient whose case has reached step 3, grouped by recipient; the number and the oldest event come from this list. The row stays until the recipient has read them all |
| The section Overview | everything that waits for the owner over all projects, by kind, the oldest first in each, with the project on every row: open proposals (owner-pages), questions, what each running agent waits with, whatever its client (waiting.md: a permission request, a question, a limit, a start that nothing confirmed, an unread letter that nothing will wake it for), pending approvals (control 10), blocked account moves, tasks at the step `merge` whose check is ready and has no approval yet, and CI that only the owner can move: a failed or stalled one when none of the roles in `ci_told` runs, and an approval that `can_approve` says the owner can give. A proposal, a question, a request of a managed dialogue (adapters 13.6) and an approval are answered in place with the operation their own screen uses. Every other wait of an agent opens its tab: a request in a raw terminal, Codex's question about ADE's hooks included, can be answered only there. A finished turn alone gives no row. A blocked move opens its terminal, a merge its task, where the diff is inspected first, and CI its task. A list that could not be read says so in its place. The left panel shows the number of rows, marked while a list did not answer. No event says that only the target branch moved, so a ready merge is checked again when its task changes or another task of the project closes. | `proposal.list` with `state: open`, `owner_pages.changed`; `mail.list` with `to_owner` and `unanswered`, `mail.updated`; `task.list`, `task.updated`, `ci_told`, `merge.check`; `control.approval.list`; the terminals with their `waits`, and `dialogue.turn` while a permission request of a managed dialogue is open |
| The section Overview, «Сейчас в проектах» | under what waits, one row for each project with agents: how many stand and who has stood the longest, with the reason; how many work and the first of them that has a task, with the task; what is left of the limit nearest its stop. The projects without agents are one line that opens in place. A project's agents are its role tabs and the sessions started by hand; a role whose process ended counts while it holds an open task. An agent stands with a wait of waiting.md, at a limit without one, or with a lost tab. Of one agent nothing is counted. Without a connection there are no rows, since the tabs the window keeps may be old | the terminals with their `waits`; `TaskSummary.holder` from the `task.list` of the row above, read again when a task's holder, title or state changes; `usage.limits` |
| A closed task | the close record (2.6). What is in `missing` reads «не записано», and typed values are marked. | `TaskDetail.close` |
| «Обзор», the row for the team | as today, with real numbers, at most eight open tasks | `task.list` |
| «Агенты», a role | its task beside the set and the starter of control 10, and after `worker_ended` or with a `worker_warning` the words for its reason (below), with the time. The role tab's header has the same line, unless it already shows the tab's own wait, which `unread` is not. A role that keeps a wait for its mail shows «не слышит сообщения» in both places when none is open (3.3). An owner-facing unread wait makes the mark amber. Otherwise the mark is grey and the header and mark explain the state. When a task ends or has a warning, its own attention remains. The header offers the mailbox action when the core projects it. The unread mark follows waiting.md 2. The task shows it under «Путь задачи» | `TaskSummary.holder`, `worker_ended`, `worker_warning`; `deaf` on the terminal |
| A finished worker or reviewer: the tab's header, the card in the middle of the tab, «Агенты» | the words of 2.8 in place of «Остановлен», with the round and the time, and «Запустить» as a quiet action. On a phone at 390 px the header's chip alone may say the verdict only, with the whole words on the card | `handed_in` on the terminal |
| Every place that names a role's state | after the turn, while the client names work of its own that goes on: that, in place of «Свободен», since the person would take the agent for finished. In the role tab's header and in «Агенты» a command has its minutes, from the first whole one on. The words last as long as the work: a server that the agent started shows for hours. Whatever waits for the person goes before it, but `unread`, which has its own mark beside the state when it is addressed to the person. The project's card has the same words, and «Сейчас в проектах» does not count such an agent as free. A wait of adehq's own for the mail alone is no such work, one with `--ci` or `--task` is. Claude Code only: after an error or Escape it names nothing, and the state is «Свободен» again | `background` on the terminal. No rule of the core reads it: what holds a stop, a move or a notice back is in 2.4, control 7.1 and accounts.md 4.4 |
| Project «Настройки», new part «Слияние» | the policy as plain choices: who reviews, how many rounds, which checks, the target branch | `task.policy.get`, `task.policy.set` |
| Overview | a row for a return that names something as not done, until the owner has seen it (strictness.md 6) | `task.list` with `not_done`, `task.updated`, `task.not_done.seen` |
| «Модели» | 8.2 in place of «Рейтинга пока нет» | `usage.models` |

The owner can answer, write to a role, close, reopen and recall a task, and change the policy. Tasks are created by the PM: the owner says in the PM's chat what is wanted, as today, so there is no form for it (O-5).

A notice to the owner's desktop or Telegram for a question uses core-ipc 4.9 with the reason `question` and the project and the agent's name. The text of the question is not in it, and its link opens the question in Overview.

New strings, in `ru.ts` and `en.ts`. The names are proposals for the card's screenshots:

| Where | Russian | English |
| --- | --- | --- |
| delivery `queued`, by `reach` | «ожидает уведомления агента» (`nudge`), «прочтёт, когда проверит почту» (`on_read`), «агент остановлен, прочтёт после запуска» (`stopped`) | "waiting to notify the agent", "read when the agent checks its mail", "agent stopped, read after the next start" |
| `delivered`, `acked`, `failed` | «доставлено», «прочитано», «не дошло» | "delivered", "read", "not delivered" |
| `turn_ended` | «ход закончен, задача не сдана» | "turn ended, the task is not handed in" |
| `exited`; with `goes_on` | «агент завершился, задача не сдана»; «агент завершился, adehq запустит его снова» | "the agent has exited, the task is not handed in"; "the agent has exited, adehq will start it again" |
| `needs_answer`, `needs_approval` | «ждёт вашего ответа», «ждёт вашего разрешения» | "waits for your answer", "waits for your permission" |
| `at_limit` with a time; without one; with `wait_over` | «лимит исчерпан до {time}»; «лимит исчерпан»; «ожидался сброс лимита ({time}), агент не продолжил» | "limit used up until {time}"; "limit used up"; "the limit was due to reset ({time}), the agent did not go on" |
| `limit_reset` | «лимит сброшен, но агент не продолжил» | "the limit has reset, but the agent did not go on" |
| `no_account`; with `until`; with `goes_on` and a time, and without one; with `wait_over` | «лимит исчерпан, другого аккаунта нет»; «нет свободного аккаунта до {time}»; «нет свободного аккаунта, adehq попробует снова после {time}», «нет свободного аккаунта, adehq попробует снова»; «пауза закончилась, запустите агента снова» | "limit used up, no other account"; "no free account until {time}"; "no free account, adehq will try again after {time}", "no free account, adehq will try again"; "the wait is over, start the agent again" |
| `gate_stop`, by `gate`: `ceiling`; both shares; `overflow_maximum` | «достигнут потолок подписки»; «проект исчерпал свой предел на аккаунте»; «превышен порог резервного аккаунта» | "subscription ceiling reached"; "the project used up its limit on the account"; "overflow account over its maximum" |
| behind each of these three: a time; `goes_on` and a time; `goes_on` alone | «…, сброс в {time}»; «…, продолжит сам после {time}»; «…, продолжит сам после сброса» | "…, resets at {time}"; "…, goes on by itself after {time}"; "…, goes on by itself after the reset" |
| behind words with a time, the time of the stop («Агенты», the role's tab) | «…, стоит с {time}» | "…, stopped since {time}" |
| any of these with `try_failed` | «попытка после сброса лимита не удалась, запустите агента» | "the try after the limit reset failed, start the agent" |
| `account_removed` | «аккаунт убран из плана проекта» | "its account was taken out of the project's plan" |
| `stopped_by_person`; with `at_limit` | «остановлен вами»; «остановлен вами, лимит был исчерпан» | "stopped by you"; "stopped by you, the limit was used up" |
| `resumed_idle` | «сессия возобновлена, но агент не продолжил» | "session resumed, but the agent did not go on" |
| `start_unconfirmed` | «запуск не подтверждён» | "start not confirmed" |
| `signed_out` | «нужно снова войти в аккаунт» | "the account needs a new sign-in" |
| `turn_failed` | «ответ прервался из-за ошибки» | "the answer broke off with an error" |
| `refused`; on the task of a review; under it on the task | «модель отказалась отвечать из-за содержания запроса»; «ревью не закончено: модель отказалась отвечать из-за содержания»; «adehq не повторяет такой запрос. Что делать дальше, решает {role}.» | "the model refused to answer because of the request's content"; "review not finished: the model refused to answer because of the content"; "adehq does not repeat such a request. {role} decides what to do next." |
| `silent`; with `command_since` | «не подаёт признаков работы уже {n} мин»; «одна команда идёт уже {n} мин» | "no sign of work for {n} min"; "one command has been running for {n} min" |
| `repeating` | «повторяет одно и то же действие» | "keeps repeating the same action" |
| `refusals` | «снова просит то, что ему не разрешено» | "keeps asking for what it is not allowed to do" |
| `background`: `command`; with its minutes; `unknown` | «Ждёт фоновую команду»; «Ждёт фоновую команду, {n} мин»; «Идёт фоновая работа». The project's card and «Сейчас в проектах» have the first and the last in lower case | "Waiting for its background command"; "Waiting for its background command, {n} min"; "Background work is running" |
| `handed_in`, by `verdict`: `approve`; `changes` | «Ревью сдано: одобрено»; «Ревью сдано: нужны правки» | "Review handed in: approved"; "Review handed in: changes requested" |
| `handed_in`, by `result`: `ready`; `blocked`; `declined` | «Работа сдана»; «Работа не сдана: нужно решение»; «Задача возвращена: не для этой роли» | "Work handed in"; "Not handed in: needs a decision"; "Task handed back: not for this role" |
| the header's chip on a phone, by `verdict` | «Одобрено»; «Нужны правки» | "Approved"; "Changes requested" |
| `handed_in` on the project's card: a `verdict`; `result` `ready` | «ревью сдано»; «работа сдана» | "review handed in"; "work handed in" |
| under the words of `handed_in` | «Круг {round} · {time}» | "Round {round} · {time}" |
| the quiet line | «Если появится ещё работа, adehq запустит агента снова.» | "adehq starts this agent again if there is more work for it." |
| the input of a stopped dialogue whose terminal has `handed_in` | «Чтобы написать агенту, запустите его.» | "Start the agent to send it a message." |
| `deaf` | «не слышит сообщения» | "does not hear messages" |
| `deaf` with unread mail for the owner, when the core offers the action | «Дать прочитать» | "Have it read them" |
| `deaf` without an owner-facing unread wait, header and mark title | «Агент сейчас не ждёт сообщений. Если письмо останется непрочитанным, adehq покажет его здесь.» | "The agent is not listening for messages now. If a message stays unread, adehq will show it here." |
| a raised question, under who asks | «{role}: нет ответа уже {n} мин»; with both «{role} и {pm}: нет ответа» | "No answer from {role} for {n} min"; "No answer from {role} or {pm}" |
| a role that does not read (row; notice) | «{role} не читает сообщения о своих задачах: {n}»; «Не читает сообщения о задачах: посмотрите, что с этой ролью» | "{role} does not read messages about its tasks: {n}"; "Does not read messages about its tasks: see what holds it" |
| outcomes | «влита», «отменена», «заменена задачей {key}», «исход неизвестен» | "merged", "abandoned", "replaced by {key}", "outcome unknown" |
| a receipt that does not cover the head | «для старого коммита {commit}» | "for an older commit {commit}" |
| a fix verification; a carried review | «правку проверил лид»; «ревью перенесено с {commit}, изменение то же» | "the lead checked the fix"; "review carried over from {commit}, same change" |
| an exception for the same maker | «тот же поставщик модели: {why}» | "same model provider: {why}" |
| a missing close field | «не записано» | "not recorded" |
| merged without an approval | «влито без проверки» | "merged without a check" |
| review items | «другой поставщик модели», «все замечания закрыты», «основная ветка внутри» | "a model from another provider", "all findings settled", "contains the target branch" |

A reason has one colour in every place that shows it. It is red where somebody must act, and amber where nobody has to yet: with `goes_on`, for `at_limit` until its known reset, for a `turn_ended` that only `quiet` stands on, for `stopped_by_person`, and for every warning. `at_limit` with `wait_over` is red, also with `goes_on`. The state of an agent whose tab waits with `resumed_idle` is amber in the agents list and on its tab. A stop on record hides a warning, and of several warnings the first of the table in 2.4 is shown. In the journal only the stop or the warning that still stands has a colour.

The journal of a task names the reason with the same words in place of one "agent stopped" for all. A window that does not know a reason, because the core is newer, shows «агент остановился» / "agent stopped working" and never an empty place; for a warning it does not know it shows nothing at the role and «Предупреждение» / "Warning" in the journal.

The name of a role is never declined: a Russian string has it as the subject or before a colon.

On a phone at 390 px a task opens as one list of folded parts (path, request, messages, review, checks, merge) with one line each, and the first part that needs attention is open.

## 10. Cards

Sizes are my estimate of the change, tests included. Every card adds tests, fixtures or browser specs, which are protected paths (AGENTS.md), so each card's task names the ones it changes. They are the team-work cards of the build plan's stage S3 other than the handover's, and the cards A3 (S3-T1 to S3-T3) and A4 (S3-T4, S3-T5, S3-T9) of the cutover plan.

Order: S3-T1 first. Then S3-T2 and S3-T4 in parallel; S3-T3 and S3-T5 after S3-T2; S3-T9 after S3-T4 and S3-T5. S3-T6 starts on demo data once S3-T1 has the types and finishes after S3-T9. S3-T7 comes after S3-T9. S3-T8, the commands, needs the `ade` program of control's card CT-3 and comes after S3-T9.

Control's cards (CT-1 to CT-9) can land before or after these. The tests give the core a `Caller` directly. Until CT-2 fills the caller in, no role can call as itself. Whichever of S3-T1 and CT-2 lands second puts the rows of 7.3 into the table that CT-2's test walks, and whichever of S3-T1 and CT-1 lands second takes the next schema version. A team can use the operations once CT-2, CT-3 and S3-T8 are in; a lead outside ADE also needs the sessions of CT-4.

| # | Card | Size | Needs | Files | Acceptance, besides the flows of 10.1 |
| --- | --- | --- | --- | --- | --- |
| S3-T1 | Wire and store: the types of 7.6 without the `Usage…` ones, `tasks.schema.json`, the two events, `Feature::Tasks`, the `Caller` type, `agent.start`'s `task` member and its refusal without the feature, `TaskErrorCode` with its details, the examples of 7.7, the migration of 6.1, the row types, the policy with its defaults (5.6), `task.policy.get` and `task.policy.set`, `task.list`, `task.get`, `task.events`, `task.report`, `task.create` and `task.update` without `head`. Every other operation answers `unsupported`. | 1,600-2,000 | this contract | 7.8; `crates/ade-core/src/tasks/{mod,policy,record}.rs` | Every example validates and round-trips, and every invalid one is refused. The migration from a populated store of the version before it keeps every row. Store tests prove the four partial unique indexes and the two checks on a holder by trying to break them. Without `tasks` the operations are `unknown_op`, and `agent.start` with `task` is refused with its pointer. A paired phone negotiates the feature and reads a task; a pairing browser gets neither. Keys: the next number, a given number moving the counter, a used key refused, a key of a closed task still taken, two creations at once getting two numbers. The default prefix for `shop`, `2-go`, and a folder key of digits only. Policy defaults for a project with accounts of one maker and of two, with and without a GitHub `origin`; they stay after an account is added; `task.policy.set` by a role and by a session is `permission_denied` with `owner_only`. `words` cannot be changed or removed. `task.get` from a role for a task of another project and for an id that does not exist give the same `permission_denied`. |
| S3-T2 | The journal's operations: `task.dispatch`, `agent.start` with `task` and the first prompt (2.3), `task.return` with the hand-in checks (the CI one once S3-T4 is in), `task.recall`, `task.reassign`, `task.close`, `task.reopen`, `task.update` with `head`, sessions as holders, `continues`, `head_changed`, `session_changed`, `assignment_generations` with the vendors (5.1), `worker_ended` (2.4), step and status (2.5), the close record (2.6), removal of roles and projects, start-up (6.2), `RoleTask` for handover, and the read that control 8 uses: every task a role ever worked on. The close is one function, which CT-8 extends. Notices are written as rows; their delivery is S3-T3's. `merge.record` closes through a function this card supplies. | 1,700-2,200 | S3-T1 | `crates/ade-core/src/tasks/{chain,returns,close,ended,vendors}.rs`, `tasks/vendors.json`; `pty/lifecycle/roles.rs` and `moves.rs` (a new generation's row), `handover/` (`RoleTask`), `notifications/agent.rs` (the quiet episode, shared) | A task goes PM, lead, worker, back to the lead, reviewer, back, worker again with `attempt` 2, with the expected journal rows, holder, step and status after each; the same with the lead as a session. A caller outside without a session reads the task in any project, and each write is refused with `owner_only`. A second `work` for a busy role is `role_busy`. `ready` with a commit that is not the tip, with a dirty worktree, with an untracked file, with only ignored files or `.adehq/`, and with a branch that is not pushed: `stale_head`, `worktree_dirty` twice, accepted, `not_pushed`. A `task.return` whose answer was lost gets the stored success when it is sent again. A spawn that fails leaves the caller as holder and a `start_failed` row; a start that waits for the owner assigns nothing, and after the approval the checks run again. Relaunch, move and handover keep the assignment and add a generation with the right `cause`. With the fake clients: confirmed idle plus five quiet minutes gives one `worker_ended`, activity clears it, a second stop gives a second; a Codex `notify` report and a silent Codex give `turn_report` and `quiet`; an exit, a recorded usage limit and an approval waiting five minutes give theirs; `agent.stop` by the owner, an open `event.wait` and a returned task give none; a core crash gives `exited` after the restart. Closing: `task_busy` with an open fix and with an open child, `withdraw` ends them, every derived field by a hand count, a field without evidence null, in `missing` and not 0, a typed value refused where the core has evidence, the 21st reopening refused. Vendors: each prefix, an alias, a name with a provider path, no model for each client, a Claude model on Antigravity as `anthropic`, a model changed inside the session adding its vendor. `RoleTask` returns a worker's task, and for a lead the newest open one with the count of the others. |
| S3-T3 | Mail and waiting: `mail.send`, `mail.inbox`, `mail.ack`, `mail.list`, delivery states and the lease, the mail notice through a qualified client transport, addressing rules, notices with `notice.event`, mailboxes of sessions, the future-time rule (3.5) with its word lists, `event.wait`, `RoleMessages` for handover, and the notice of core-ipc 4.9 for a question to the owner. | 1,300-1,700 | S3-T2. `ci` conditions work once S3-T4 is in. Client wake support follows adapters 6.6. | `crates/ade-core/src/tasks/{mail,nudge,wait,clock_claims}.rs`, `handover/` (`RoleMessages`), `notifications/` | The states of 3.2 with a test clock: delivered to generation 1 and queued again when it ends; unconfirmed for ten minutes and queued again; failed after the third, with one notice to the sender and none about the notice. `reach` for each of its five values. The notice: one for five messages, none within 60 s, each `nudge.result`, and no bytes sent to any PTY. A notice receipt never advances the message's delivery state. Every pair of 3.1's address table, allowed and refused, and `dispatcher` after a dispatch by the owner and by a session. Every row of 3.5's table, every schedule, relative and past-event word in both languages, a negated past word, dates in the three forms, and the owner's text unchecked. Waiting: each condition already true answers at once, also after a restart of the core; each one that becomes true answers within a second; an ordered stop answers a waiting call at once and is not delayed by it; a timeout at `wait_ms`; the 257th wait refused; a CI result reported in `met` does not come again as a notice. A handover with two unread messages puts them into the pack and leaves them in the inbox. No test finds a message's text in the core's log. |
| S3-T4 | The CI receipt reader: check runs with every attempt, jobs and runs of one commit through the `gh` runner of `ci.rs`, the choice of the deciding one, the conditions, `refused`, `superseded_by`, the three policy modes, polling for open heads, after a failure and for open `ci` waits, the fresh read for the merge check, `TaskSummary.ci`, the `ci` condition with `newer_than` and `attempt`, the notice of a final result. | 800-1,100 | S3-T1 | `crates/ade-core/src/ci.rs` (its runner shared, its behaviour unchanged), `crates/ade-core/src/tasks/ci_receipts.rs` | With recorded answers served by the fake `gh`: accepted for a push run of `full/x` on a hosted runner; each `refused` value from an answer that differs in that one point, with `malformed` for a job without a run id, without an attempt and with another job's id; a fork's `head_repository` refused with `repository`; a runner named `GitHub Actions` without a number refused; a newer pull request run is passed over, and a newer manual run refuses with `event`; a queued run is `running`; no run is `missing`; two pages are read; an unreadable answer changes no receipt and the third in a row gives `unavailable`. The fixtures of `scripts/merge-guard.fixture.mjs` give the same verdict in both. Mode `all` with a skipped, a neutral and a failed run. `project.ci` answers as before. The token is in no log and no receipt. |
| S3-T5 | Reviews: the checks at a review's dispatch, the pinned subject, `review.submit`, findings over several rounds, `review.resolve`, `review.verify_fix`, `files`, coverage (5.2), independence, the same-maker exception with its look at the accounts, `review.allow_same_maker`, reviews of reports. | 1,200-1,600 | S3-T2 | `crates/ade-core/src/tasks/{reviews,coverage,independence}.rs`, `crates/ade-core/src/git/` (read helpers) | On real repositories in a temporary folder: coverage after a rebase, after a merge of the target, after a move onto another task's branch and after an empty commit; none for the same commit on another base, after one changed line, after a resolved conflict, and with a Git older than 2.40 for any other commit. The target moving during a review changes neither its subject nor its submission. Independence: the same role, the same maker by another client, an unknown maker, a handover from Claude to Codex in mid-task, and `role` with one maker. Rounds: with a limit of 2 the third review is refused, `verify_fix` is not; one more round after `task.update` by the PM, refused for the lead. `outside` names a file the review did not cover, and without `why_bounded` the verification is refused. |
| S3-T9 | Merging: `merge.check` with the nine items for one task and for a stack, `merge.approve`, `merge.record` with its methods, closing as `merged`. | 900-1,200 | S3-T4, S3-T5 | `crates/ade-core/src/tasks/merge.rs`, `crates/ade-core/src/git/` (read helpers) | On real repositories in a temporary folder: each item alone failing with each of its reasons. Merge by `ff`, `merge` and `squash` recorded with the right method and the right commits; `squash` for a stack refused; a conflict resolved in the merge commit refused, then recorded as `other`; a target that moved after the approval recorded with `behind`; a merge without approval recorded with `approved_by` null; a commit that is only local refused with `not_on_target`. `merge.check` twice without a change gives the same items. For five merges of this repository, among them a rebased one and a stack of two, the result equals `scripts/merge-guard.mjs` on the same commits (the card's report lists them). |
| S3-T6 | Screens: the core-backed `TeamSource`, everything of 9.2 except «Модели», the strings in both languages, demo and worst-case data for the new parts. | 1,400-1,800 | S3-T1 for the types; S3-T2, S3-T3, S3-T9 to finish | `ui/src/team/`, `ui/src/overview/WaitingCard.tsx`, the settings tab, `ui/src/i18n/{ru,en}.ts` | Screenshots at 390 × 844 and 1440 × 900 in Chromium and WebKit of the board, a task in each status, each delivery state, a stale and a carried review, a lead's verification, an exception for the same maker, a replaced author, each failing merge item, a stack of two, a merge without approval, a closed task of each outcome and one with missing fields, the question in «Ждёт вас» with its answer field, the policy. The worst case: 300 tasks, a title of 200 characters, 20 review rounds, 100 messages, a finding of 4,000 characters; nothing runs out of its cell, and the board's first screen on a phone needs no sideways scroll. A browser spec on the sandbox project with the fake agents runs a task from the PM to the merge and sees each step appear without a reload, answers a question and sees it leave «Ждёт вас», and reloads in the middle. With a core and no tasks the empty text shows, never demo data. Every control is reachable by keyboard with a visible focus. |
| S3-T7 | «Модели»: `task_usage` in the usage batch, credit, sample and rating (8.1, 8.2), the `Usage…` types, the view with its rating and its counts, and the amendment of usage 4.3 to 4.5. | 600-900 | S3-T2, S3-T9; S4-L1 and S4-L3 | `crates/ade-core/src/store/claude.rs` and `store/usage.rs`, `crates/ade-core/src/usage/`, `ui/src/` (the view) | A hand count over a seeded store: tokens before the first assignment count for none, those after a return for the returned task, a second task's for the second; the sums per assignment add up to the role's buckets from its first assignment on; a replayed batch adds nothing. Credit at 89% and 90%, by launch models without usage, `mixed` after a replaced author of another model, and `unattributed`. The rating at 9 and 10 tasks and at 79% and 80% coverage. A reopened task counts by its last close. A verification by the lead does not change `passed_first_review`. Without the feature `usage.models` answers byte for byte as before. |
| S3-T8 | Commands: every row of 9.1 in the `ade` program, `--task` and `--for` on `ade role start`, the repeated wait with its new connection after a restart. | 700-1,000 | S3-T2, S3-T3, S3-T9; CT-2 and CT-3, CT-5 for `role start`, CT-4 for sessions | `crates/ade-core/src/cli/{tasks,mail,events,reviews,merge}.rs` (new), `cli/roles.rs` | Against a real core process: each command's operation, its output with and without `--json`, and its exit code for done, refused, not allowed, unconfirmed and no core; `event wait` prints `deadline` and exits 0. `<KEY>` left out by a worker means its task, and by a lead is a usage error. A report over 256 KiB, a findings file that is no JSON and a missing file are usage errors, and nothing is sent. A wait of 20 s survives a restart of the core in between and reports a return that happened during it. |

The cards of ADE-492, for 2.3, 2.4, 3.2, 3.3 and 3.6. ADE-521, ADE-522, ADE-523, ADE-527 and ADE-530 are built.

| # | Card | Needs |
| --- | --- | --- |
| ADE-521 | What a client says at the end of a turn: background work, the code of a failed turn, refusals of Codex and Claude Code, processes since the first turn (2.4) | |
| ADE-522 | The reasons of a stop with their times and words, and notices that come again (2.4, 3.2) | ADE-521 |
| ADE-523 | When nobody answers or reads: the steps to the PM and the person (3.6), and the line about a question (2.3) | ADE-522 |
| ADE-524 | The three warnings (2.4) | ADE-521, ADE-522 |
| ADE-525 | Recordings of real clients: the end of a turn with a child process, helpers a client keeps, refusals | |
| ADE-527 | A turn that Claude Code began itself is no input of the person: draft, finished turn, the same limit, work left open (control 7.1, waiting.md 2 and 4, recovery.md) | |
| ADE-530 | The open wait of a lead or PM: its three lines, the request at `Stop`, the mark, no deadline (2.3, 3.3, 4.2) | ADE-521 |
| ADE-531 | Four places that end a standing tab without comparing the draft (control 7.1) | ADE-527 |
| ADE-707 | The same wait for a worker, a reviewer and a duty, the unread mail in the request, and the wait that a role keeps open is no work (2.3, 2.4, 3.3, 4.2) | ADE-530 |

ADE-527, ADE-530 and ADE-531 come before a lead or PM works in ADE.

### 10.1 Flows that must pass

These come from what our own team did in its last tasks. A card is done when its flows pass; "core" means the operations on a real store and real repositories with the fake clients, "commands" means typed `ade` commands.

| # | Flow | What must hold | Cards |
| --- | --- | --- | --- |
| F1 | A reviewed task is rebased onto a newer target without a conflict, CI runs on the new commit, the task merges. | The review counts with `how: "carried"`, the journal has `review_carried`, and the CI receipt names the new commit. The same with one changed line refuses with `stale`. Before the rebase, when only the target has moved, base and head are unchanged: the review counts with `how: "same"`, and the check refuses with `behind`. | T5, T9 |
| F2 | Two reviewed tasks, the second stacked on the first. One full run on the second's head, one push of the target. | One merge receipt with two members in order, each with its own review, findings and commits; both tasks closed; the first head needs no run of its own. In the wrong order `stack_order`. The first task taken out and `stacked_on` cleared, with the second's commit and green run unchanged: `stale`. Rebased without the first one's commits: carried. | T5, T9, commands in T8 |
| F3 | A required check fails, its failed jobs are rerun on the same commit and run id, and pass. | Two receipts with attempts 1 and 2; the first keeps its failure and names the second in `superseded_by`; both are in the journal. A wait with `newer_than` the first does not answer before the second is final. `first_gate` is `fail` and `gate` is `pass`. The reverse, a newer failed attempt after a pass, refuses the merge. | T4, T9 |
| F4 | GitHub does not answer at the moment of the approval, after an earlier pass. | `ci_passed` is pending with `unavailable`, and `merge.approve` refuses. | T4, T9 |
| F5 | Four blocking findings, three dropped, one fixed; the lead verifies after round 1 and merges. | `reviews: 1`, `verdict: "changes"`, `accepted.by: "lead"`, `serious: 4`, one fixed, three dropped. | T5, T9 |
| F6 | An approved task fails in CI, the author changes one line, the lead verifies with the failed receipt. | Accepted without a new round, and the chain names the review, both commits and the receipt. Without the receipt it is refused. | T5, T9 |
| F7 | The author's subscription runs out in the middle of a fix. The lead starts another role on another client in the same worktree, with a brief. | `worker_stopped` with `at_limit` reaches the lead's open wait. The new assignment names the old one and the cause and has the same attempt. The lead, who is not the holder while the old assignment is open, may start it; another lead gets `permission_denied`. While the first agent or anything it started still runs, `author_running`, and the old assignment stays open. Afterwards exactly one `work` is open, and the journal shows the end and the start together. Both makers are authors. | T2, T3, commands in T8 |
| F8 | After F7 both makers of the team are authors, and no third account has room. | `not_independent` without a reason given; with one, the review is dispatched and the merge check passes on the stored record, also after an account has reset. With a usable account of a third maker, refused with `available`. A third maker's account with a ceiling whose reading is `unknown`: one fresh reading, then the exception is allowed and records `ceiling_unknown`; when the fresh reading shows room, it is refused with `available`, and a start on that account is admitted. A reviewer who was an author is refused in every case. | T5, T9 |
| F9 | One lead, three tasks, one open wait. A hand-in, a verdict, a worker that stops, and the PM's recall of a worker the lead dispatched arrive. | Each is printed once with its own word. The recalled worker has one notice too, and the PM none; when the PM recalls the lead's own assignment with a worker under it, the lead still gets one. A wait armed before the next dispatch answers with that dispatch's return and not with the last verdict. `ade mail send --wait` in between leaves the wait open. | T3, commands in T8 |
| F10 | A merged task is reopened because it broke something, fixed, reviewed and merged again. | The first close is in `earlier_closes`, the old receipts stay and cover only their own subject, the rounds start from zero, `rollback` is 1. | T2, T5, T9 |
| F11 | A finding reported as minor in round 1 is blocking in round 2. | One finding with one id and two severities; it counts once in `serious`. | T5 |
| F12 | In a worktree, under this repository's policy of 5.6 (pushed head, quick checks), a research task returns a report that also lies there as an untracked file. It gets `changes` with one blocking finding, returns a second report that fixes it, the finding is settled with `--fixed-in-report`, the review says `approve`, and the task closes as `merged`. | No `--head` anywhere, nothing is pushed, and no CI is read. `--fixed-in-report` with the first report is refused, and while the finding is open the close is refused with `findings_settled`. The close says serious 1, fixed 1. With a commit on the branch, a return without `--head` is refused. The first verdict does not count for the second report; after `changes` a close as `merged` is refused; the same text sent again keeps its verdict. | T2, T5, commands in T8 |
| F13 | F1 with every command typed in the tab of the role it belongs to, by fake agents in role tabs that authenticate with their role's capability, on the installed program. | Each journal row names the role and generation that did it, and none names the owner. | T8 |
| F14 | The lead is a session from outside; worker and reviewer are roles. Then the lead moves into ADE. | The session dispatches, waits and merges as in F1. It is refused as a reviewer. Opened again under its name, it still holds its tasks. `task.reassign` gives the tasks and the unread mail to the new role, and the next return reaches that role. | T2, T3, T8 |
| F15 | An author waits 70 minutes for a review and helped on a second task that closes; a designer's seat with the set `worker` finishes a task. | Both stay, with `task_open` and `standing` or `owner_started`. Once all its tasks are closed, the author goes if its tab shows rest (control 7.1). A running Codex author stays, with `no_source`, until the lead stops it and names it in `ade role reap`. | T2 with CT-8 |
| F16 | A worker ends its turn with a build in the background, and the build ends an hour later. Another one ends its turn with nothing going on. | The first gives no `turn_ended`, and `silent` once; with a client that names the command it has `command_since` and reads as a long command. The second gives `turn_ended` once. Its return after a message is a second event. | ADE-521, ADE-522, ADE-524 |
| F17 | A reviewer's turn ends with a content code; the core restarts a minute later. | One `refused` with the review's subject. No line, start or move by ADE. After the restart the same stop is not told again as `refused`. | ADE-521, ADE-522 |
| F18 | A worker asks its lead; the lead is in a long turn, the PM does not answer, the person does. The same while the lead's tab waits for the person at its limit. | The PM hears after 15 minutes and the person after 30, once each, also over a restart of the core and a computer that slept. In the second case the person is notified all the same, since the question is new to them. A lead that took the task over by `task.reassign` in between can answer; after a recall of the worker the row and the status `owner` are gone. The answer reaches the worker, `answered` the lead. | ADE-523 |
| F19 | A lead in a terminal has an unsent draft and no wait; three workers hand in, a fourth when the person has been told, and the core restarts. | Nothing is written into the terminal, one `unread` to the PM, one notification and one row for the person, which counts four. When the lead has read three, the row stays and counts one; it goes with the last. | ADE-523 |
| F20 | A lead takes a notice, its generation ends within ten minutes, and the role starts with a fresh session; the same with a resumed one. | The fresh session gets the notice again, the resumed one does not. When the wait took the notice while the lead stood idle, and the turn that this began was cut by the limit, or the core restarted before any turn, both get it, also after more than ten minutes, and its time to go up runs on. After a turn that ended with a `Stop` neither does. | ADE-522 |
| F21 | A worker hands in while its lead, without a wait, is in a turn of 40 minutes; the same with a turn of two hours. | In the first the PM hears 15 minutes after the turn's end, if the lead has not read by then. In the second the PM hears 60 minutes after the hand-in and the person 15 minutes later. The same with the lead at a limit that the person already sees: the row comes without a notification. | ADE-523 |
| F22 | A lead in Claude Code's terminal, idle, with its wait open and an unsent draft; a worker hands in. | One turn begins, the draft stays and still counts as one, the hand-in is read and the wait is open again. A lead that does not start it is asked once, ends its turn and has `deaf`. Nobody is told that a turn of the person has finished. | ADE-527, ADE-530 |
| F23 | A lead stands at its limit with its wait open, a worker hands in, and the turn that this begins ends at the same limit. | The person's row keeps its id, and no second notification comes. | ADE-527 |

After S3-T8 the rehearsal of the cutover plan (its card C2) can run: F2, F3, F7, F9 and F14 on the sandbox project with the fake clients, through the commands.

## 11. Risks and open items

| # | Risk | What happens and what ADE does |
| --- | --- | --- |
| R1 | An agent forgets `ade task return`. | `worker_ended` reaches the dispatcher after one to five minutes, by client (2.4). The first prompt and the notice name the command. |
| R2 | An idle running role without a qualified wake has unread mail. | Mail stays `queued` with `reach: on_read`. The owner sees an unread mark on the tab and in Agents and the role can read or wait for mail when it chooses (3.3). What happened to its tasks goes to the PM and then to the person when it stays unread (3.6). Later assignments for a returned worker or reviewer use the launch brief after its generation ends (2.2). |
| R3 | A wake starts a turn and costs tokens. A renewed wait costs a model call per expiry if the client wakes the model to renew it. | One coalesced notice for queued mail, at most once a minute. Mail has no automatic wait renewal. A proposed background wake must account for its wait deadline, expiry notices and resulting model calls during qualification (adapters 6.6). |
| R4 | The future-time rule refuses a sentence that is true. | The agent gets the time and the reason and rewords it; the lists are data with a test per word. A refusal costs one call. |
| R5 | GitHub changes a field of its answers or limits the requests. | The receipt reads `unavailable` and nothing merges by mistake. A merge needs a reading that just succeeded (5.3). `scripts/merge-guard.mjs` stays in the repository until S3-T9's comparison has passed. |
| R6 | A new model name matches no prefix. | Its vendor is `unknown`, and a review that depends on it is refused with that reason until the table gets an entry. The owner can set `independence` to `role` for the time being. |
| R7 | A role calls as the owner until CT-2 lands. | The operations work for the window and for tests. The team does not move before that card (section 10). |
| R8 | Reports make the store grow. | About 120 MB in 90 days at our team's pace, from 387 files with 5.2 MB in four days; deleted after that (6.3). My estimate. |
| R9 | The lead merges, and nobody records it. | The task stays at the step `merge` with an approval; `merge.check` then says `nothing_to_merge` and the UI offers to record it. |
| R10 | The removal at the close takes a worker somebody still wanted to ask. | Its session, dialogue and worktree stay (control 8), the report is in the task, and `ade role keep` prevents it. |
| R11 | The change is the same after a rebase, but the newer base makes it behave differently. | The review is carried, since nobody would read the same lines again; the full CI run on the new commit is what finds this, and it is always required anew (5.2, 5.3). |
| R12 | The exception for the same maker becomes a habit. | It needs a reason and an empty pool each time, and the task shows it. The records are in the store, so a team can count them. |
| R13 | A client starts a helper after its first turn began and keeps it, and the adapter cannot name it, or the tab's processes cannot be read. | The ended turn is not told as one; `silent` comes after 30 minutes instead (2.4). |

| # | Open item | Recommendation |
| --- | --- | --- |
| O-1 | Client wake capability and its evidence. | Qualify by client and version in adapters 6.6. |
| O-2 | Two reviewers at the same time for one commit. | Not in these cards: one after the other works, and each has its receipt. It needs a second open assignment on one level. |
| O-3 | A list of the paths a task may change, with a size budget, checked at the merge. | Not in these cards. If it is wanted, a `scope` field on the task and a tenth item. |
| O-4 | A gate that does not run on GitHub: another host, or a local command. | Not in these cards. Such a project uses CI mode `none`, and the merge check says `not_required`. A local runner would be a second source for `TaskCiReceipt`. |
| O-5 | A form with which the owner creates a task without the PM. | Not in these cards. `task.create` already allows it. |
| O-6 | Removing the worktree of a merged task by itself. | Settled in core-ipc 4.4.9: a list with reasons, and an automatic mode that only the owner turns on. |
| O-7 | Messages and tasks between installations, for teams of several people. | Later. `origin` is in the record, so old messages will not need one. |

## 12. Sources read on 2026-12-12

All on main as of 2026-12-12 unless noted.

- ADE contracts: `docs/contracts/core-ipc.md` 1.5, 1.6, 2.4, 2.6 to 2.10, 3.1 to 3.4, 4.1, 4.2, 4.9, 5.4, 6.4, 6.6, 7.1 to 7.4, 13, 16, 17; `docs/contracts/adapters.md` 1, 3, 5.3, 6.1 to 6.3, 7, 8, 9, 10; `docs/contracts/handover.md` 2.1, 2.5, 3.1, 6; `docs/contracts/usage.md` 4, 5, 7; `docs/contracts/projects.md` 1, 5; `docs/product.md`, "The project", "Team work", "What adehq takes over". `docs/contracts/control.md` (ADE-138), as committed after its first fix round on its own branch, not yet on main; `docs/contracts/accounts.md` 3.4 and 4.4.
- Schemas: `contracts/core-ipc/common.schema.json` (`Principal`, `Scope`, `CommitId`, `AdapterRole`, `AdapterBinding`, `adapter_start_args`, `AdapterErrorCode`, `ErrorV1`, `DetailsByCode`, `UsageOutcomes`, `UsageModelRow`), `usage.schema.json`.
- Code: `crates/ade-core/src/ci.rs`, `crates/ade-core/src/wire/telemetry.rs`, `crates/ade-core/src/store/schema-v8.sql` and `store/database.rs` (version 8), `crates/ade-core/src/notifications/agent.rs`, `ui/src/team/team-source.ts`, `ui/src/team/project-team.ts`, `ui/src/i18n/ru.ts` (the team strings), `ui/src/ipc/generate-wire.mjs`.
- Scripts: `scripts/merge-guard.mjs`, `scripts/ci/full-gate.mjs`.
- Git: [merge-tree](https://git-scm.com/docs/git-merge-tree) and the release notes of 2.38 (`--write-tree`) and 2.40 (`--merge-base`). Rule 2 of 5.2 was run with Git 2.56.1 on this repository's merged changes of 2026-12-11 and 2026-12-12.
- GitHub: [REST, check runs](https://docs.github.com/en/rest/checks/runs), [REST, workflow jobs](https://docs.github.com/en/rest/actions/workflow-jobs), and the answers for a run of this repository whose failed job was rerun.
- The team's own inventory and cutover plan (task ADE-124), its build plan (task ADE-1b: "Task handoffs and messages", the S3 and S12 rows), its review rules, and the behaviour of the sender, the waiter, the closing command and the pre-merge guard it uses today.
