# ADE tasks contract: the task journal, role mail and receipts (S3)

Task ADE-139, 2026-12-12. Contract only: no product code and no schema change. The cards of section 10 build against it. It extends `docs/contracts/core-ipc.md` (the envelope, operation conventions, errors, events and store, cited as "core-ipc N") and uses what `docs/contracts/adapters.md` ("adapters N") says about roles, generations and confirmed idle, `docs/contracts/handover.md` ("handover N") about replacing a role's agent, and `docs/contracts/usage.md` ("usage N") about «Модели». core-ipc 19 names what this contract changes there.

It covers three things a team needs and the core does not have:

- the journal: which tasks a project has, who holds each, who handed it to whom, and how it ended (section 2);
- role mail: messages between roles with a delivery state the sender can see, and one way to wait for a return, a verdict, a CI result or a message (sections 3 and 4);
- receipts: what was reviewed, what CI said and what was merged, each tied to one exact commit (section 5).

Words. "Must" binds the implementation. A "role" is a named seat with a tab and a "generation" is one run of an agent in it (adapters 1.1). A "set" is the role's operation set from `docs/contracts/control.md` ("control N", ADE-138): `pm`, `lead`, `duty`, `worker`, `reviewer` or `agent`. The store and the core's `Caller` type call it `seat`. An "assignment" is one role holding one task for one purpose. The "holder" of a task is the role of its newest open assignment. A "head" is a full commit id. A "receipt" is a stored record of evidence that only the core writes. The "policy" is a project's merge settings (5.6). "Dispatcher" is the role, or the owner, that handed an assignment over.

Protection follows the project's rule: each check below names the ordinary event it stops, and nothing is added against events nobody expects. Roles run as the owner's user and can already change the owner's files (core-ipc 13.6), so these checks catch mistakes and stale evidence. They are no wall against a hostile agent.

## 0. What exists on main

Read on main on 2026-12-12 (section 12).

| Part | What is merged | Where |
| --- | --- | --- |
| Roles and generations | A role with its key, title, client, model, effort, worktree and bound session; each run of it as a generation with its launch record. Confirmed idle for Claude Code only. | adapters 1, 5, 6; core-ipc 13.4 |
| Starting and stopping | `agent.start`, `agent.relaunch`, `agent.stop`, `role.remove`, as the owner. | adapters 8 |
| CI | `project.ci`: the last five workflow runs of the default branch and of the checked-out branch, through `gh`, cached for 60 s. It has no check names, jobs, runners or events, and cannot be asked about a commit. | `crates/ade-core/src/ci.rs` |
| Notices | A waiting notice and a limit notice to the owner, after five quiet minutes or a recorded limit. | core-ipc 4.9 |
| Handover | The pack's `task` and `messages` parts name two sources that do not exist yet: `RoleTask` and `RoleMessages`. | handover 2.1, 6 |
| Usage | Hourly buckets per generation, session and model, with no task. «Модели» shows no rating, because no outcome is recorded. | usage 4.3 to 4.5 |
| UI | «Задачи» and «Агенты» draw a board, handoffs, messages, review, checks and merge on demo data (`ui/src/team/team-source.ts`). With a core they show no tasks. | `ui/src/team/project-team.ts` |
| Role identity | None: a role's process reaches the endpoint as the owner. | core-ipc 13.6 |

### 0.1 The boundary with `control.md`

Both contracts were written at the same time. control 11 draws the same line from the other side.

| `control.md` (ADE-138) owns | This contract owns |
| --- | --- |
| The `ade` program: connection, output, exit codes (control 2) | What the `task`, `mail`, `event`, `review` and `merge` commands do, as operations (9.1), and how `ade event wait` ends (4.2) |
| Callers, capabilities and sessions (control 3), the six sets, the scopes and the owner's approvals (control 4, 5) | The rows its operations add to the table of control 4.3 (7.3), and rules that hold inside a set: only the holder returns a task, only the assigned reviewer submits a review |
| `terminal.wait`: facts about a tab | `event.wait`: facts about a task, a commit or a mailbox; `worker_ended`, from the same evidence |
| `terminal.send`, and when a tab is at rest (control 7.1) | `mail.send`: stored messages. The line that points an agent to its mailbox is typed by the function behind `terminal.send` (3.3). |
| `role.reap`, also after a task closes (control 8, card CT-8) | The facts it uses: assignments, their ends and the close |
| `started_by`: who started a role | Who gave a role its task: the `task` member of `agent.start` (2.2) |
| Approvals of one request by the owner | CI, review and merge receipts |

The core sees the caller as one type: `Caller::Owner`, `Caller::Role {role_id, terminal_id, generation, seat}`, or `Caller::Cli` for callers outside a role tab. Control's card CT-2 fills it from the connection. The cards here build and test against the type, so they can land before it. Until then every connection is the owner, and no role can use these operations as itself.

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
| `parent_id` | the task this one is a part of, in the same project. Work that runs in parallel is child tasks, since a task has one holder at a time (2.1). | creator |
| `worktree_id`, `branch` | the worktree the work happens in, and its branch as Git has it now | the first `work` assignment whose role works in a worktree other than the main one; `task.update` |
| `head` | the commit offered for review and merge (1.3) | `task.return`; `task.update` by a `plan` or `lead` holder |
| `state`, `step`, `status` | 2.5 | the core |
| `outcome` and the close record | 2.6 | `task.close`, `merge.record` |

`words` and `body` are text from people and agents. The core never interprets them, never logs them (core-ipc 2.4) and never runs anything they say.

### 1.3 The head

`head` is the commit the author offers: the one a review reads, CI checks and a merge takes. Two operations set it, each after the core has checked that it is the tip of the task's branch and that the worktree is clean (2.2): `task.return` with `result: "ready"`, and `task.update` with `head` by the `plan` or `lead` holder, who merged the target branch into the task's branch after another task landed. A later commit on the branch does not move `head`. It makes `head_is_tip` fail (5.4), and the journal records `head_changed` once per new tip, when the core sees it: at `merge.check`, at a dispatch and at each `worktree.updated` of the task's worktree. Event: a worker pushes one more fix after the review passed, and the lead merges what nobody read.

A task without commits has `head` null: research, or a task whose branch has no commit of its own. Its `ready` return needs a report, and a review of it reads that report.

### 1.4 The journal

Every change of a task adds one row to `task_events` in the transaction that makes the change. `n` is one counter for the whole store, strictly increasing, and is never reused. Rows are never edited. The kinds:

| Kind | When |
| --- | --- |
| `created`, `updated` | the record; `updated` names the changed fields in `data.fields` |
| `dispatched`, `returned`, `withdrawn` | assignments (2.2) |
| `session_changed` | another generation holds the assignment: `data.cause` is `restart`, `resume`, `move` (another account) or `handover` (another client or a fresh session with a pack) |
| `worker_ended` | 2.4 |
| `head_changed` | 1.3 |
| `review_submitted`, `finding_resolved`, `ci_updated`, `merge_approved`, `merged` | section 5 |
| `closed`, `reopened`, `regression` | 2.6 |

Nothing in a terminal's output is evidence for any of these. An agent that prints "done" changes no task. Event: an agent quotes another task's report in its own terminal.

## 2. Dispatch and return

### 2.1 One chain per task

The open assignments of a task form one chain. The PM holds the task for `plan`, hands it to the lead for `lead`, who hands it to a worker for `work`; the PM's and the lead's assignments stay open under the worker's. When the worker returns the task, its assignment ends and the lead is the holder again. The lead then hands the same task to a reviewer for `review`, and so on up to the merge, after which the chain unwinds.

- Only the holder may hand the task on. The owner may too, and then acts for the holder.
- A task has at most one open assignment per level (the two unique indexes of 6.1), so "who has it now" always has one answer.
- A role holds at most one open `work` or `review` assignment, over all tasks (`role_busy`). A PM or a lead holds many. This is what lets tokens be counted per task (8.1), and it stops a second brief from reaching a worker in the middle of the first.

| Purpose | Role it goes to | Handed over by | Step shown |
| --- | --- | --- | --- |
| `plan` | set `pm` | the creation of the task | `pm` |
| `lead` | set `lead`, which the owner also gives to a standing role of another area that hands out work, such as design | PM, owner | `lead` |
| `work` | any role without another open `work` or `review` | lead, PM, owner | `worker` |
| `review` | any role that 5.2 accepts, usually with the set `reviewer` | lead, PM, owner | `review` |

A small team without a lead works the same way: the PM hands `work` and `review` out itself. In a project in single-agent mode (adapters 9) the operations of this contract are refused (`conflict`, `details.reason: "single_agent_project"`), and the window shows no tasks.

### 2.2 Operations

Each runs under the task's lock, in one transaction with its journal row, its receipt (core-ipc 2.8) and the mail it causes. The wire types are in section 7.

| Operation | Who | Checks before admission | What it does |
| --- | --- | --- | --- |
| `task.create` | owner, PM, lead | the parent is open and in the project | The task, and its first assignment: a PM's own task is held by that PM for `plan`, a lead's own by that lead for `lead`. The owner's goes to the project's live PM for `plan`, else to its live lead for `lead`, with a notice; with neither it has no holder. |
| `task.update` | the creator, every role in the chain with purpose `plan` or `lead`, the owner | the task is open | Changes the given fields, adds words. Raising `max_review_rounds` above the policy's is for the PM and the owner only (5.2). |
| `task.dispatch` | the holder, the owner | the task is open; the role is live, in this project and fits the purpose; `role_busy`; for `review` also 5.2 | A new assignment under the caller's, and a notice in the role's mailbox with the key, the title, the note and the commands to use. |
| `agent.start` with `task` | the holder, the owner | those of `task.dispatch` and of `agent.start` | The same for a role that does not run yet, written in the admission transaction that creates the role. Without a `prompt` the first prompt is the text of 2.3. A spawn that fails ends the assignment with `start_failed`, and the caller holds the task again. |
| `task.return` | the holder | `not_holder`; for `ready` see below | Ends the caller's assignment with `returned` and the result, stores the report, sets `head`, and puts a notice in the dispatcher's mailbox. |
| `review.submit` | the holder of a `review` assignment | 5.2 | A reviewer's return: the receipt, and the assignment ends with `reviewed`. |
| `task.recall` | the dispatcher of the assignment, any role above it in the chain, the owner | the assignment is open | Ends it and every assignment under it with `withdrawn`, and tells each of those roles by a notice. It stops no agent: that is `ade role stop`. |
| `task.close`, `task.reopen` | 2.6 | 2.6 | 2.6 |

`task.return` has three results. `ready`: the work is done. `blocked`: it cannot go on without a decision, which `summary` names. `declined`: the role should not have this task, for example because it is another role's. `summary` is at most 2,000 characters; `report` is the full text, at most 256 KiB, stored by the core, so a report does not depend on a file that a worktree's removal deletes.

Checks for `ready` on a `work` assignment whose task has a worktree:

1. `head` is given and is the tip of the branch checked out in the task's worktree; else `stale_head` with both commits. It may be left out, with a report, when the branch has no commit of its own.
2. The worktree is clean: no staged, unstaged or untracked file, leaving out ignored files and `.adehq/` (core-ipc 16.6); else `worktree_dirty` with the count. Event: the worker commits, forgets one new file, and the branch does not build anywhere else.

The core reads Git by core-ipc 4.4.3 and runs nothing from the worktree.

When a role is removed (`role.remove`, `project.remove`), its open assignments end with `role_removed`, those under them with `withdrawn`, and the dispatcher gets a notice. Restarting, resuming, moving or replacing the agent of a role changes no assignment: the same role goes on with the same task, and the journal records `session_changed`. The role, and not the session, is the holder.

### 2.3 What the agent is told

A role started with `task` and no prompt gets this first prompt, in one piece, with the values filled in. `note` is left out when there is none:

```text
You are <role title> in project <project name>. Your task is <KEY>: <title>.
Read it first: ade task show <KEY>
<note>
Work in this folder. When you are done, commit, then run:
ade task return <KEY> --ready --head <commit> --summary "<what changed>" --report <file>
If you cannot go on, run: ade task return <KEY> --blocked --summary "<what you need decided>"
Your messages: ade mail inbox. To write to the role that gave you the task: ade mail send --text-file <file>
```

For `review` the lines after the note are:

```text
Review commit <head> against <base>. This is round <n> of <max>.
<From round 2: "Read only <previous head>..<head> and the findings still open: B1.1, B1.3.">
Submit the verdict: ade review submit <KEY> --head <head> --findings <file> --report <file>, with --approve or --changes
```

For a role that already runs, the notice of `task.dispatch` carries the same lines as mail. The command names are those of 9.1.

### 2.4 "The worker ended"

A worker that finishes runs `ade task return`, and that is the normal signal. An agent can also stop without it: it ends its turn with "done" in the chat, hits a limit, waits for an approval, or its process exits. The core then records `worker_ended` on the assignment and tells the dispatcher.

It applies to open `work` and `review` assignments. Standing at the prompt is normal for a role that holds a task for `plan` or `lead`, and is not reported. `terminal.wait` (control 7.3) shows the same facts about a tab to somebody who is watching it at that moment; `worker_ended` is stored and reaches the dispatcher later too.

| Reason | Evidence, from the assignment's live generation | Recorded |
| --- | --- | --- |
| `exited` | the process ended: an exit, or `lost` after a crash of the core (`process_exit`) | at once; after a crash at start-up |
| `at_limit` | the adapter's `limit.kind` is `usage_limit` (adapters 6.2) (`adapter_state`) | at once |
| `needs_approval` | state `waiting_approval` (`adapter_state`) | after `worker_ended_quiet_ms`; the owner's own notice (core-ipc 4.9) does not wait for this |
| `turn_ended` | Claude Code: confirmed idle (adapters 6.1) (`confirmed_idle`). Qwen Code and Antigravity CLI: state `waiting_input`; Codex: a `notify` report that its turn ended (`turn_report`). Any client with none of these: the quiet episode of core-ipc 4.9 (`quiet`). | `worker_ended_quiet_ms` after the last terminal output, input or report |

`worker_ended_quiet_ms` is a `config.toml` key, 300,000 by default. It is five minutes because an agent often continues by itself within seconds of a turn's end: another hook continues it, or a background command reports back.

Rules:

1. One record per stop. Activity after it clears the row's `worker_ended`, and the next stop records again. The journal keeps each one.
2. A generation that has an `event.wait` open has not ended: it is waiting on purpose. The time runs from the end of that wait.
3. A stop that ADE caused on somebody's order (`agent.stop`, a relaunch, a move, a handover) is not `exited`.
4. A return, a verdict or a recall ends the assignment, and nothing is recorded after it.
5. The record ends nothing. The assignment stays open and the role stays the holder, since the agent may go on as soon as somebody answers. The dispatcher looks, then writes to the role, recalls the task, or restarts the role.

False alarm, accepted: an agent that ends its turn while a shell command of its own still runs in the background is reported after five minutes. It costs the dispatcher one look, and the notice says that the task was not returned.

### 2.5 State, step and status

`state` is `open` or `closed`. `step` and `status` are computed when read, so the window, the phone and the CLI agree.

`step`: the holder's purpose gives `pm`, `lead`, `worker` or `review` (2.1). A holder with purpose `plan` or `lead` shows `merge` when `review_approved` passes for `head` (5.4). A task without a holder shows `pm`. A closed task shows `merge` when it was merged, else the last step it had.

`status`, the first that applies:

1. `closed`.
2. `owner`: a question to the owner about this task has no answer yet (3.1).
3. `failed`: a required check of `head` failed, and the task is with a `plan` or `lead` holder.
4. `returned`: the open `work` assignment has `attempt` above 1.
5. `working`: the holder's agent is `starting` or `running` (adapters 6.1).
6. `waiting`.

`attempt` counts, per purpose, the earlier assignments that ended `returned` or `reviewed`, plus one. Withdrawn ones and failed starts do not count.

### 2.6 Closing and reopening

A task closes once, with one of four outcomes:

| Outcome | Meaning | How |
| --- | --- | --- |
| `merged` | its commit is on the target branch, or, for a task without commits, its report was accepted | `merge.record` writes it with the merge receipt (5.5); `task.close` with `merged` is accepted only when `head` is null, and writes a merge receipt with `method: "none"` |
| `abandoned` | the work is not wanted any more or did not succeed | `task.close` |
| `superseded` | another task replaces it, named in `superseded_by` | `task.close` |
| `unknown` | nobody can say. For tasks brought over or left behind. | `task.close` |

Who: the PM and the lead when they are in the task's chain, and the owner. `task.close` is refused with `task_busy` while an assignment under the caller's is open, unless `withdraw` is true, which withdraws them first. Event: a lead closes a task while its fix is still being written, and the fix is lost from view. An open child task also refuses it (`task_busy` with the children's ids).

The close record keeps what a team counts later. The core derives each field from the receipts. The closer may type a field only when there is no receipt to derive it from, and `typed` then names it. A field nobody recorded is null or `unknown`, and no view may read it as zero or as a pass.

| Field | Derived from |
| --- | --- |
| `gate` | the required CI checks of the merged head: `pass`, `fail`; `none` when the policy requires no CI; `unknown` without a final result |
| `reviews` | the number of review receipts |
| `verdict` | the last review receipt's |
| `serious` | blocking findings over all rounds, without the dropped ones |
| `rejected` | findings resolved as `dropped` |
| `rollback` | 0 when merged, plus one for each reopening with `regression`; null for other outcomes |
| `commits` | the merge receipt's `commit` |
| `size` | files, added and deleted lines of `target_before...head` (`git diff --numstat`); null without a merge |
| `worker_ended_at` | the end of the last `work` assignment |

`task.reopen` takes the reason, opens the task with its last `plan` or `lead` holder, or with the caller when that role is gone, and moves the close record to `earlier_closes`. With `regression: true` the merged work failed later: the journal gets `regression`, and the next close counts it in `rollback`. Receipts stay, and since they are tied to commits they count again only for the same head. Roles that were removed at the close are not brought back; the work goes to a role as any new assignment does. A task can be reopened twenty times (`conflict` after that); a task reopened that often should be a new one.

After a close the core removes the workers and reviewers that are done with the task, by the function of `role.reap` (control 8, card CT-8). Their sessions, dialogues and worktrees stay. O-6 names two roles it must leave alone.

## 3. Role mail

### 3.1 Messages

A message goes from a role, the owner or the core to a role or the owner. It may belong to a task. Its text is at most 16 KiB; longer text is a report.

| Kind | Use |
| --- | --- |
| `note` | default: a status, an instruction, a fact |
| `question` | needs an answer. A question to the owner stays in the overview's waiting list until it is answered, and puts its task on `owner` (2.5). |
| `answer` | replies to a question (`reply_to`); the question is then answered |
| `notice` | from the core only: a dispatch, a return, a verdict, a recall, `worker_ended`, the final result of the required checks, a message that failed |

Addresses: a role by id or key, `dispatcher` (the role that gave the caller its open `work` or `review` assignment), or `owner`. When the owner gave it, `dispatcher` is refused (`conflict`, `details.reason: "no_mailbox"`), and the agent returns the task as `blocked` instead, which the owner sees in the window.

Who may write to whom, beyond the sets (`permission_denied`, `details.reason: "outside_scope"`, and `self` for a message to oneself):

| From | To |
| --- | --- |
| set `worker`, `reviewer` | roles in the chain of a task they hold, and whoever leads them (scope L of control 4.2) |
| set `lead`, `duty` | every live role of the project |
| set `pm` | every live role of the project, and the owner |
| the owner | every live role of the project |

Only the PM writes to the owner, because the PM is who the owner talks to. Event: five workers each put a question on the overview that their lead could have answered.

Messages stay inside a project. `origin.installation_id` is the installation the message was written on (core-ipc 7). Every message has it from the first version, so messages that another installation forwards later fit the same record.

The core sets `sent_at`. Text typed by agents carries no time of its own (3.5).

### 3.2 Delivery states

| State | Meaning |
| --- | --- |
| `queued` | stored, and no running agent has it |
| `delivered` | the text was in an answer to `mail.inbox` or `event.wait` that the core wrote to a connection of the role's live generation |
| `acked` | the role confirmed it with `mail.ack`, or replied to it |
| `failed` | it will not arrive: the role was removed, or it was delivered three times and never confirmed |

Rules:

1. `delivered` belongs to the generation that received it. When that generation ends before the confirmation, the message is `queued` again for the next one. Event: the agent reads its inbox and hits its limit or is replaced before it acts.
2. A message not confirmed within `mail_lease_ms` (`config.toml`, 600,000) of its delivery is `queued` again. After the third delivery without a confirmation it is `failed` with `not_acknowledged`. Event: the agent's context is compacted right after it read the message.
3. A `notice` is `acked` on delivery: the journal holds its fact.
4. When a role's message becomes `failed`, its sender gets a notice. A failed notice causes none.
5. The owner's messages are shown by the window and the phone, which confirm them with `mail.ack` once the owner has opened them.
6. Order: an inbox is read oldest first. Nothing promises an order between two senders.

### 3.3 How a message reaches an agent

The core never types a stored message into a terminal. It offers three ways in, and `delivery.reach` tells the sender which one is open now:

| `reach` | Meaning |
| --- | --- |
| `waiting` | the role has an `event.wait` open that takes mail: it gets the message at once |
| `nudge` | the role runs on a client that shows when it is at rest (control 7.1): at the next pause the core types one fixed line that tells it to read its inbox |
| `on_read` | the role runs on a client that does not show it: it gets the message when it next reads its inbox or waits |
| `stopped` | no live generation: the message waits for the next start |
| `owner` | to the owner: shown in the window and on the phone |

The nudge is this text, and nothing of the message goes into it:

```text
[adehq mail] You have <n> new message(s). Run: ade mail inbox
```

The function of `terminal.send` types it (control 7.2, steps 3 and 4): only into a tab at rest, only when no input arrived since the check, the line and the carriage return as one queued item, with input that arrives meanwhile behind it. `nudge.result` is that function's `submission`: `confirmed`, `unconfirmed` or `no_source`, and `pending` while it watches. A tab that a move or a handover holds is not at rest, so nothing is typed.

One nudge covers everything queued. The next one comes only after the role was active again, and not within 60 s. A message that is queued again by rule 1 or 2 of 3.2 counts as new.

Why a fixed line and not the text: a message can be long, have many lines, or contain text that a client takes for a command, and the sender would learn only that the line was submitted. With the line, the proof of delivery is the role's own read. Who needs a text in a tab right now, and can do without storage and confirmation, uses `ade terminal send`.

Claude Code shows rest today. Codex will once control's card CT-6 has recorded it, and Qwen Code and Antigravity CLI do not, so they are never nudged. A fix for a worker on one of those two is a new `task.dispatch` followed by `ade role relaunch --resume --brief`; a lead or PM on one of them keeps an `event.wait` open.

### 3.4 Operations

- `mail.send` stores the message and returns it with its `reach`. `ade mail send --wait <seconds>` then waits with the `delivered` condition of 4.1 and prints the state it ended with. This answers "did it arrive", which typing into a terminal cannot.
- `mail.inbox` (roles only) returns the caller's messages that are not confirmed, oldest first, up to `limit` (20), and marks the queued ones delivered. Reading again returns the same ones until they are confirmed. `more` counts the rest.
- `mail.ack` confirms messages by id. Confirming twice is not an error. Another role's message gives `permission_denied` (`outside_scope`).
- `mail.list` is the read for the UI and for a lead who looks at a task: the messages of a task, a role or the owner, newest first. It changes no state.

`RoleMessages` (handover 6) returns a role's messages that are not confirmed, oldest first, without marking them. They stay in the mailbox, and the new agent confirms them itself.

### 3.5 No future times

A role may not report something as past with a clock time that has not come yet. Agents write times from memory, the time is sometimes wrong, and the next role plans with it. The core compares with its own clock when the message arrives and refuses with `future_time` (`details`: `time`, `stamp`, `pointer`), not admitted, so the agent corrects the text and sends again.

Checked: `text` of `mail.send`, `summary` of `task.return`, `note` and `why` fields, when a role sends them. Not checked: the owner's text, `title`, `body`, `words`, findings and reports, which hold logs, tables and quotes.

1. Left out: text inside closed «», “” or "" on one line, and Markdown code. A quote is somebody else's claim.
2. A time is `HH:MM` from 00:00 to 23:59, with optional seconds, not touching another digit or colon.
3. Zone: `Z`, `UTC`, `UTC+h`, `+hh` or `+hh:mm` directly after it, else the computer's local zone.
4. Day: a date directly before or after it (`2026-12-12`, `12.12`, `12 Dec`), else the day that puts the time between 18 hours before and 6 hours after the stamp.
5. A time up to the stamp's own minute passes.
6. A later time passes when the text announces it: in the same clause, before the time, stands a forward word and no past-event word between the two; or a reset, deadline or timer is named directly after it; or it is the end of a range whose start passed this rule.
   - Forward words, English: until, by, before, after, at about, around, due, deadline, ETA, expected, estimated, next, resets, ends, timer, will, plan. Russian: до, к, после, около, примерно, срок, сброс, ожидается, будет, план, не раньше, не позже.
   - Past-event words, English: started, sent, finished, done, merged, closed, stopped, passed, failed, ran, written. Russian: начал, отправил, закончил, готово, влил, закрыл, остановил, прошли, упал, запустил, with their inflected forms.
7. Any other later time is refused.

| Stamp 10:20, local zone UTC+2 | Result |
| --- | --- |
| `merged at 10:18` | passes |
| `merged at 10:40` | refused |
| `gate started 10:12, ETA 10:40` | passes |
| `finished after 10:40` | refused: the past word is nearer to the claim than `after` |
| `resets 13:00` and `13:00 reset` | pass |
| `sent 08:19 UTC` | passes: it is 10:19 local |
| `he wrote "done at 11:00"` | passes: a quote |
| `отправил в 10:55`, `буду к 10:55` | refused; passes |
| `23:58` at stamp 00:02 | passes: two minutes to midnight yesterday |

The word lists live in one file with the tests of this table, so a false refusal is fixed by adding a word and a row.

## 4. Waiting

### 4.1 Conditions

`event.wait` answers when at least one of its conditions holds, or after `wait_ms`. A condition is a question about stored state and not about an event passing by, so nothing is lost between two waits, across a restart of the core, or after the agent's context was compacted: a fact that is already true answers at once.

| Condition | Holds when | What the result carries |
| --- | --- | --- |
| `mail` | the calling role has a `queued` message | the messages, marked delivered as by `mail.inbox` |
| `assignment` | the assignment has ended: a report, a verdict, a withdrawal | the assignment with its end; the receipt's id is in the journal |
| `ci` | the required checks of that commit are final: all accepted, or one failed (5.3) | `passed` or `failed`, and the receipts |
| `closed` | the task is closed | its close record |
| `delivered` | the message is `delivered`, `acked` or `failed` | the message |

`worker_ended` is no condition of its own: it arrives as a notice, so a wait with `mail` wakes for it, once per stop.

A caller may wait only for what it may read (7.3), and `mail` is for roles only. With a `ci` condition the core reads that commit's checks by 5.3 while the wait is open. With policy `none` the condition is refused (`conflict`, `details.reason: "ci_not_required"`), since it would never hold.

### 4.2 Waiting with a deadline

The operation waits at most 60 s, as `terminal.wait` does, on the same asynchronous path and within the same limit of 256 waits (control 7.3). `ade event wait` repeats it until `--timeout` (3,300 s by default, at most 24 h), connects again when the core restarts, and prints what it got. So an update of the core does not break a wait of an hour, and the core holds no request longer than a minute.

- The command waits for `mail` too unless `--no-mail` is given. A lead that waits for CI still hears its PM.
- A role has one wait at a time per generation: a second one ends the first with `replaced`. Event: after a compaction the agent starts its wait again while the old command still runs in the background, and both would report.
- When the deadline passes without an event, the command prints `deadline` first and exits with 0, the one exception control 2.5 makes. An agent's client reports a background command with any other code as failed, and a quiet hour is no failure.
- In the core a wait holds no store lock, no request guard and no repository queue. At an ordered stop (core-ipc 1.5) it is answered with `shutting_down` at once, and the command waits for the next core.
- Notices about an assignment, a CI result or a close that the same answer reports in `met` come confirmed and are not delivered a second time.

## 5. Receipts

A receipt is written by the core from evidence the core read itself. A role supplies a verdict, findings and a report; it cannot supply a vendor, a CI result or the claim that something was merged. Every receipt names the commit it is for, and a check only counts receipts of the head it is asked about. So a new commit makes the old review and the old CI result irrelevant without anybody having to cancel them.

### 5.1 The vendor per role generation

A review by the maker of the model that wrote the code tends to miss what the author missed, so a project can ask for a reviewer of another maker. The vendor is the maker of the model and not of the client: Antigravity CLI can serve a Claude model, and then the vendor is `anthropic`.

For each generation that holds an assignment, `assignment_generations` (6.1) keeps the client, the launch model and `vendors`:

1. The launch model's vendor, by the table in `crates/ade-core/src/tasks/vendors.json`: the part of the model id after its last `/`, matched by the longest prefix (`claude-` anthropic, `gpt-` and `codex-` openai, `gemini-` google, `qwen` alibaba, `deepseek-` deepseek, `glm-` zhipu), and Claude Code's own aliases (`opus`, `sonnet`, `haiku`, `fable`). No match is `unknown`.
2. A launch without a model takes the client's maker: `claude_code` anthropic, `codex` openai, `antigravity` google. For `qwen_code` it is `unknown`, because that client can be pointed at any provider; the next rule then settles it.
3. Each other model that the generation's usage records name (adapters 7 rule 6) adds its vendor. A vendor found this way replaces `unknown`. Event: somebody changes the model inside the session.

Rows stay with the task (6.3), so the answer to "who wrote this" does not disappear with a closed terminal after 90 days (core-ipc 6.6).

### 5.2 The review receipt

The review is asked for with `task.dispatch` or `agent.start`, purpose `review`. Checks there, so that no tokens are spent on a review that cannot count:

- The task has a `head`, or its last return was `ready` with a report. `head` is still the branch's tip, else `stale_head`.
- Independence, by the policy: `role` refuses a role that ever held a `work` assignment of the task; `vendor` refuses that too, and also a launch model whose vendor is among the task's `author_vendors` or is `unknown`. Refusal: `not_independent` with both lists. `author_vendors` is the union of `vendors` over all generations of the task's `work` assignments.
- The round. `round` is the number of the task's review receipts plus one, and at most `max_review_rounds` of the task; beyond it `round_limit`. The limit is the policy's unless the task has its own (1.2). Event: a review and its fixes go round for a sixth time over ever smaller remarks.

`review.submit`, from the holder of the open `review` assignment:

- `head` must be the assignment's head. A branch that moved meanwhile refuses nothing: the receipt is for the commit that was read.
- `verdict` is `changes` with at least one blocking finding, or `approve` with none; anything else is `invalid_argument`.
- Each finding carries `trigger`: `observed` when the reviewer saw the fault happen, in a run, a log or normal use of the product, and `constructed` when it was derived from reading the code.
- The core numbers the findings `B<round>.<n>` and `N<round>.<n>` in the order given.

The receipt `TaskReviewReceipt`:

| Field | Source |
| --- | --- |
| `round`, `head`, `by` | the assignment and the caller |
| `base` | the merge base of `head` and the target branch at submission |
| `vendors` | the reviewer's generations of this assignment (5.1) |
| `author_vendors` | as above, at submission |
| `verdict`, `findings`, `blocking`, `minor`, `report` | the reviewer; the counts are the core's |
| `files` | the core: how many files `base..head` changes, and which of them the report does not name by their path in the repository. Naming a file proves that it was named and not that it was read, and the UI says «названы в отчёте». |

A finding is settled by `review.resolve`: `fixed` with the commit, `backlog` with a task key, `dropped` with the reason. The holder with purpose `plan` or `lead` does this. The core checks that a `fixed` commit is an ancestor of the current head or the head itself, and that a `backlog` key exists. A later resolution replaces an earlier one, and the journal keeps both.

When the rounds are used up and the last verdict is `changes`, there are two ways on. The PM or the owner allows one more round for this task (`task.update`). Or the lead checks the last fix itself: `review.verify_fix` writes a receipt of kind `lead_verification` for `head`, with `reviewed_head` set to the last reviewed commit and a report. It is accepted only when the round limit is reached, the last review's blocking findings are all settled, and `reviewed_head` is an ancestor of `head`. It is no review and does not count in `reviews`; the merge check and the UI name it as the lead's own check.

### 5.3 The CI receipt

`project.ci` stays as it is for the overview. The receipt reader is a second read in the same module, with the same `gh` program, token rule, remote check and spacing between calls (`crates/ade-core/src/ci.rs`), and asks about one exact commit.

What it reads, for a commit `sha` of `owner/repo`:

1. `GET /repos/{owner}/{repo}/commits/{sha}/check-runs`, 100 per page, all pages. The endpoint lists "check runs for a commit ref", and its `filter` defaults to `latest` ([GitHub REST, check runs](https://docs.github.com/en/rest/checks/runs)).
2. For a check run of a required name by the app `github-actions`: `GET /repos/{owner}/{repo}/actions/jobs/{id}` with the check run's id, which gives the run id and the runner, and `GET /repos/{owner}/{repo}/actions/runs/{run_id}`, which gives the event, branch, workflow path and repository ([workflow jobs](https://docs.github.com/en/rest/actions/workflow-jobs)). That the check run's id is the job's id is what `scripts/merge-guard.mjs` relies on today.

When: for the `head` of an open task after a `ready` return, and for a commit in an open `ci` wait; every 60 s until the result is final, then never by itself again. `merge.check` and `merge.approve` always read anew, so a re-run that failed after a success is seen. With ten open heads this is about 600 requests an hour and two more per finished check. A failed read changes no receipt, and the task's `ci` shows `unavailable` after three failures in a row.

Which run counts. For each requirement of the policy, the check runs of that name are taken by falling id. A run of a pull request (`pull_request`) is passed over, unless the requirement's `events` names that event, because a fork's pull request runs its own copy of the workflow. The first one left decides. An older success never counts beside a newer failure; older ones are stored with `refused: "superseded"`.

The receipt is `accepted` when the deciding run is complete and all of this holds. `refused` names the first condition that fails:

| Condition | Receipt field | `refused` |
| --- | --- | --- |
| the check run is for this commit, completed with `success` | `head`, `status`, `conclusion` | `conclusion` |
| it is a GitHub Actions job | `app`, `check_id` | `app` |
| its workflow run is for this commit | `run.head` | `run_head` |
| the run belongs to this repository | `run.repository` | `repository` |
| the workflow file is the one required | `run.workflow` | `workflow` |
| the event is allowed | `run.event` | `event` |
| the branch is allowed | `run.ref` | `ref` |
| the runner's labels equal the required ones, its group is the required one, its name starts with the required text | `runner.labels`, `runner.group`, `runner.name` | `runner` |

A condition the requirement does not name is not checked, except the first, which always is.

`TaskSummary.ci`: `none` when the policy requires no CI; `missing` when a required check has no run on the head; `running`; `passed` when all are accepted; `failed` when one is final and not accepted; `unavailable`.

Policy modes: `required` names the checks. `all` asks for every check run on the commit: each name's newest one is complete with `success`, `neutral` or `skipped`, and at least one is a `success`. `none` asks for nothing. A project whose `origin` is not on GitHub can use only `none` in this version (O-4).

ADE starts no CI run. A project that needs a push or a script to start its full gate, as this repository does with `scripts/ci/full-gate.mjs`, lets the lead run it, and the receipt reader finds the result by the commit.

### 5.4 The merge check

`merge.check` reads everything anew and returns nine items in this order. `ready` is true when each is `pass` or `not_required`. It changes nothing apart from the CI receipts it refreshes.

| Item | Passes when | Evidence | `reason` of `fail` or `pending` |
| --- | --- | --- | --- |
| `head_is_tip` | `head` is the tip of the task's branch | Git | `moved`, `no_branch` |
| `base_contained` | the target branch's tip is an ancestor of `head` and not `head` itself | Git; for a remote target `git ls-remote <remote> refs/heads/<branch>` | `behind`, `nothing_to_merge`, `target_unknown` |
| `worktree_clean` | as in 2.2; `not_required` when the worktree is gone | Git | `dirty` |
| `review_approved` | the last receipt covers `head` (below) and approves, or is a `lead_verification` that covers it | `TaskReviewReceipt.head`, `.verdict`, `.kind`; the commits it was carried over, in `evidence.commits` | `none`, `stale`, `changes`, `other_content` (5.5) |
| `review_independent` | the receipt that approved satisfies the policy with the vendors that really ran; for a `lead_verification`, the review before it | `.vendors`, `.author_vendors`, `.by` | `same_role`, `same_vendor`, `unknown_vendor` |
| `findings_settled` | every blocking finding of every round has an action | `.findings[].action` | `open` |
| `files_named` | no changed file is missing from the approving report; `not_required` unless the policy asks | `.files` | `unnamed` |
| `ci_passed` | 5.3; `not_required` with mode `none` | `TaskCiReceipt` | `missing`, `running` (pending), `unavailable` (pending), or the value of `refused` |
| `no_attribution` | no commit of `base..head` has a `Co-authored-by:` trailer, a line "Generated with" or "Generated by", the robot emoji, or a `Signed-off-by:` of an AI tool; `not_required` unless the policy asks | Git, commit messages | `found`, with the commit in `evidence` |

A receipt covers `head` when it is for `head`, or when every commit after its own head up to `head` adds nothing of its own: the commit's tree equals its parent's, or it is a merge with two parents whose tree is exactly what `git merge-tree --write-tree` makes of them without a conflict (Git 2.38 or later; with an older Git only the exact head counts). Event: another task lands first, the lead merges the target branch into this one, and the review would otherwise have to run again for code nobody changed. CI does run again, since `ci_passed` takes only the exact head. A rebase writes new commits and needs a new review.

For a task without a head, only `review_approved`, `review_independent` and `findings_settled` apply, for the receipt of its report, and only when the task had a review; the rest are `not_required`.

With independence `none` both review items are `not_required`.

### 5.5 Approval and the merge receipt

ADE does not push. The lead merges with Git or on GitHub, as today, between two operations:

1. `merge.approve {task_id, head}`, from the holder with purpose `lead` or `plan`, or the owner. `head` must be the task's head (`stale_head`). It runs the merge check and refuses with `merge_refused` and the names of the failing items, or writes a `TaskMergeReceipt` in state `approved` with the nine items and the target's tip, and returns it. A second approval replaces the first, which becomes `void`.
2. The lead merges.
3. `merge.record {task_id, commit}` proves it. The core reads the target's tip again and accepts `commit` when it is on the target branch and one of these holds, which gives `method`:
   - `ff`: `commit` is `head`;
   - `merge`: `commit` has two parents, `head` is the second, and its tree is what `git merge-tree --write-tree` makes of the two;
   - `squash`: `commit` has one parent, its tree equals the tree of `head`, and its parent is `target_before`.

   The receipt becomes `merged`, the task closes with `merged` (2.6), and the assignments still open end with `closed`.

Refusals of `merge.record`: `conflict` with `details.reason` `commit_not_local` (fetch the target branch first; the core does not fetch), `not_on_target`, or `not_this_head` (none of the three methods fits). Event for the last: the lead resolves a conflict inside the merge commit, so the result is no longer what was reviewed. When that is how it was merged all the same, `accept_unverified: true` records it with `method: "other"`, and `review_approved` is stored as `fail` with `other_content`.

An approval is for one head and one target tip. When `merge.record` finds that the target had moved between approval and merge, so that `target_before` is not the parent the merge started from, the receipt is still written, with `base_contained` as `fail` and reason `behind`: the merge happened, and the record says what was not checked.

A merge nobody approved, such as the owner pressing the button on GitHub, is recorded the same way: `merge.record` without an approved receipt runs the check afterwards and stores the items as they are, with `approved_by` null. The UI shows such a task as merged without a check. Refusing it would leave the journal wrong, and it could not undo the merge.

### 5.6 The policy

One per project, changed with `task.policy.set` by the owner only, whatever the operation sets say. Event: a lead under time pressure loosens the required check instead of fixing it.

| Field | Default for a new or existing project |
| --- | --- |
| `prefix` | 1.1 |
| `target` | the project's default branch; remote `origin` when it exists, else local |
| `independence` | `vendor` when the project's allowed accounts (accounts 3.4) belong to clients of two or more makers at that moment, else `role`. A person with one subscription can then still merge. |
| `max_review_rounds` | 3 |
| `ci` | `all` when `origin` is on GitHub, else `none` |
| `refuse_attribution`, `require_files_named` | false |

The defaults are computed when the policy is first read and are stored then, so a later change of accounts does not change a rule silently. A change applies to the next check; receipts stay as they are.

This repository's own policy, as an example:

```json
{ "prefix": "ADE", "target": { "branch": "main", "remote": "origin" }, "independence": "vendor", "max_review_rounds": 3,
  "ci": { "mode": "required", "required": [ { "check": "gate", "workflow": ".github/workflows/gate.yml",
    "events": ["push"], "refs": ["main", "full/*"],
    "runner": { "labels": ["ubuntu-24.04"], "group": "GitHub Actions", "name_prefix": "GitHub Actions " } } ] },
  "refuse_attribution": true, "require_files_named": false }
```

### 5.7 What each of today's checks becomes

`scripts/merge-guard.mjs` in this repository, in its order:

| Check today | Item of 5.4 | Receipt field | Where the evidence comes from |
| --- | --- | --- | --- |
| the reviewed id is a full commit id that exists | `review_approved` | `TaskReviewReceipt.head` | Git, when the author returned the task and when the review was asked for |
| the head is the reviewed commit | `review_approved` | `TaskReviewReceipt.head` = `TaskMergeReceipt.head` | the store |
| a `gate` check run exists on the exact head | `ci_passed` (`missing`) | `TaskCiReceipt.check`, `.head` | GitHub, check runs of the commit |
| the newest one that is not a pull request's decides | `ci_passed` | `.check_id`, `.run.event`, `.refused` = `superseded` on older ones | GitHub, check runs and workflow run |
| it is a GitHub Actions job with a run | `ci_passed` (`app`) | `.app`, `.check_id`, `.run.id` | GitHub, check run and job |
| it is for the head, completed, successful | `ci_passed` (`conclusion`) | `.head`, `.status`, `.conclusion` | GitHub, check run |
| the job ran on a GitHub-hosted runner: one label `ubuntu-24.04`, the group, the runner's name | `ci_passed` (`runner`) | `.runner.labels`, `.runner.group`, `.runner.name` | GitHub, job |
| the run is for the head | `ci_passed` (`run_head`) | `.run.head` | GitHub, workflow run |
| the workflow is `gate.yml` | `ci_passed` (`workflow`) | `.run.workflow` | GitHub, workflow run |
| the run belongs to this repository | `ci_passed` (`repository`) | `.run.repository` | GitHub, workflow run |
| the run is a push | `ci_passed` (`event`) | `.run.event` | GitHub, workflow run |
| the push was to `main` or `full/…` | `ci_passed` (`ref`) | `.run.ref` | GitHub, workflow run |
| the working tree is clean | `worktree_clean` | `TaskMergeReceipt.checks` | Git, the task's worktree |
| the approval is printed | | `TaskMergeReceipt.state` = `approved`, `.approved_by`, `.approved_at` | the core |

The script compares the runner's name with a pattern that ends in a number. `name_prefix` checks the text before the number, which tells hosted and own runners apart just as well.

The wider pre-merge guard our team uses around it:

| Check today | Here | Receipt field |
| --- | --- | --- |
| the review covers the head; after the round limit the lead may vouch for the last fix | `review_approved` | `TaskReviewReceipt.head`, `.kind` = `lead_verification`, `.reviewed_head` |
| commits after the review that change nothing of their own, such as a merge of the target branch, keep it valid | `review_approved` | `TaskMergeReceipt.checks`, the item's `evidence.commits` |
| the target branch is contained in the head | `base_contained` | `TaskMergeReceipt.target_before` |
| the gate passed on this tree, from a local ledger | `ci_passed` | `TaskCiReceipt`; a gate that runs locally is O-4 |
| the reviewer's vendor is not the author's, and the author's record belongs to this branch | `review_independent` | `.vendors`, `.author_vendors`; author and branch are tied by the assignment and `task.worktree_id` |
| no AI attribution in commit messages | `no_attribution` | `TaskMergeReceipt.checks` |
| every changed file is named in the report | `files_named` | `TaskReviewReceipt.files` |
| every blocking finding has a final action | `findings_settled` | `TaskReviewReceipt.findings[].action` |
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
  worktree_id TEXT REFERENCES worktrees(id) ON DELETE SET NULL,
  branch TEXT,                                      -- as last read; kept when the worktree goes
  head TEXT,
  max_review_rounds INTEGER,                        -- null: the policy's
  state TEXT NOT NULL CHECK (state IN ('open','closed')),
  last_step TEXT NOT NULL,
  close TEXT,                                       -- JSON TaskClose of the last close
  earlier_closes TEXT NOT NULL DEFAULT '[]',
  created_by TEXT NOT NULL,                         -- JSON TaskActor
  created_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  closed_at INTEGER
) STRICT;
CREATE UNIQUE INDEX tasks_key ON tasks(project_id, key);
CREATE INDEX tasks_open ON tasks(project_id, id) WHERE state = 'open';
CREATE INDEX tasks_closed ON tasks(closed_at) WHERE closed_at IS NOT NULL;
CREATE TABLE task_assignments (
  id TEXT PRIMARY KEY,
  task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  parent_id TEXT REFERENCES task_assignments(id) ON DELETE CASCADE,
  role_id TEXT NOT NULL REFERENCES roles(id),
  purpose TEXT NOT NULL CHECK (purpose IN ('plan','lead','work','review')),
  attempt INTEGER NOT NULL,
  by_actor TEXT NOT NULL,                           -- JSON TaskActor
  note TEXT,
  head TEXT,
  worker_ended TEXT,                                -- JSON TaskWorkerEnded while it stands
  started_at INTEGER NOT NULL,
  ended_at INTEGER,
  end TEXT                                          -- JSON TaskAssignmentEnd without the report's text
) STRICT;
CREATE INDEX task_assignments_task ON task_assignments(task_id, started_at);
CREATE UNIQUE INDEX task_assignments_top ON task_assignments(task_id) WHERE ended_at IS NULL AND parent_id IS NULL;
CREATE UNIQUE INDEX task_assignments_next ON task_assignments(parent_id) WHERE ended_at IS NULL AND parent_id IS NOT NULL;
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
  from_role_id TEXT REFERENCES roles(id),           -- null: the owner or the core
  to_role_id TEXT REFERENCES roles(id),             -- null: the owner
  kind TEXT NOT NULL CHECK (kind IN ('note','question','answer','notice')),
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
  failed TEXT
) STRICT;
CREATE INDEX messages_inbox ON messages(to_role_id, id) WHERE state IN ('queued','delivered');
CREATE INDEX messages_task ON messages(task_id, id);
CREATE INDEX messages_project ON messages(project_id, id);
CREATE INDEX messages_owner ON messages(project_id, id) WHERE to_role_id IS NULL AND kind = 'question' AND answered_at IS NULL;
CREATE TABLE review_receipts (
  id TEXT PRIMARY KEY,
  task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  assignment_id TEXT NOT NULL REFERENCES task_assignments(id) ON DELETE CASCADE,
  kind TEXT NOT NULL CHECK (kind IN ('review','lead_verification')),
  round INTEGER NOT NULL,
  head TEXT,
  base TEXT,
  reviewed_head TEXT,
  by_actor TEXT NOT NULL,
  vendors TEXT NOT NULL,
  author_vendors TEXT NOT NULL,
  verdict TEXT NOT NULL CHECK (verdict IN ('approve','changes')),
  files TEXT,
  report_id TEXT NOT NULL REFERENCES task_reports(id),
  at INTEGER NOT NULL
) STRICT;
CREATE INDEX review_receipts_task ON review_receipts(task_id, at);
CREATE UNIQUE INDEX review_receipts_round ON review_receipts(task_id, round) WHERE kind = 'review';
CREATE TABLE review_findings (
  task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  id TEXT NOT NULL,                                 -- B1.1, N2.3
  receipt_id TEXT NOT NULL REFERENCES review_receipts(id) ON DELETE CASCADE,
  observed INTEGER NOT NULL CHECK (observed IN (0,1)),
  place TEXT,
  text TEXT NOT NULL,
  action TEXT,                                      -- JSON {action, ref, by, at}
  PRIMARY KEY (task_id, id)
) STRICT;
CREATE TABLE ci_receipts (
  id TEXT PRIMARY KEY,
  project_id TEXT NOT NULL REFERENCES projects(id),
  head TEXT NOT NULL,
  check_name TEXT NOT NULL,
  check_id INTEGER NOT NULL,
  data TEXT NOT NULL,                               -- JSON TaskCiReceipt
  accepted INTEGER NOT NULL CHECK (accepted IN (0,1)),
  final INTEGER NOT NULL CHECK (final IN (0,1)),
  read_at INTEGER NOT NULL
) STRICT;
CREATE UNIQUE INDEX ci_receipts_check ON ci_receipts(project_id, check_id);
CREATE INDEX ci_receipts_head ON ci_receipts(project_id, head);
CREATE TABLE merge_receipts (
  id TEXT PRIMARY KEY,
  task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
  state TEXT NOT NULL CHECK (state IN ('approved','merged','void')),
  data TEXT NOT NULL,                               -- JSON TaskMergeReceipt
  at INTEGER NOT NULL
) STRICT;
CREATE INDEX merge_receipts_task ON merge_receipts(task_id, at);
CREATE UNIQUE INDEX merge_receipts_approved ON merge_receipts(task_id) WHERE state = 'approved';
```

The three partial indexes on `task_assignments` hold the rules of 2.1: one open assignment at the top of a task, one under each assignment, and one open `work` or `review` per role. `roles.seat` is also in control 9: whichever of S3-T1 and CT-1 lands first adds it, and the other leaves the line out. `task_reports` has no foreign key to `tasks`, so the order in which rows go does not matter; 6.3 deletes both in one transaction.

### 6.2 Transactions and start-up

- Each operation of 2.2, 3.4 and section 5 commits its rows, its journal row, the notices it causes and its receipt (core-ipc 2.8) in one transaction, then publishes (7.4). Git and GitHub are read before that transaction, and what they said is compared again inside it: the task's `head`, its holder and `updated_at` must be the ones the check started from, else the operation starts over, up to three times, then `conflict` with `details.reason: "changed"`.
- `agent.start` with `task` writes the assignment in its admission transaction (core-ipc 4.5.3 step 3) and the `assignment_generations` row with it. `agent.relaunch`, a move and a handover add a row in the admission of each new generation of a role with open assignments, and `session_changed` for each of them.
- Start-up, after core-ipc 1.7 step 6: a message `delivered` to a generation that has ended becomes `queued`; a `nudge` with result `pending` becomes `unconfirmed`; open `work` and `review` assignments whose generation is `lost` get `worker_ended` `exited`; an assignment admitted with an `agent.start` that start-up settles as failed ends with `start_failed`. Nothing is sent to GitHub until a head needs a reading.
- `mail_lease_ms` and `worker_ended_quiet_ms` run from stored times, so a restart neither forgets nor repeats them.

### 6.3 Retention

- A task, its assignments, generations, usage sums, receipts, findings, close record and journal stay while the project is registered. They are small: about 5 to 10 KB a task.
- The texts are the large part: our team's reports take about 13 KB each, about a hundred a day. Report texts (`task_reports.text` set to null, `kept: false`) and messages are deleted 90 days after their task closed, and messages without a task 90 days after they were sent. The journal, the verdicts and the findings still say what happened.
- `ci_receipts` of a commit that is no task's head and in no merge receipt are deleted after 30 days.
- `project.remove` ends the open assignments with `role_removed` and keeps the rows with the soft-deleted project (core-ipc 6.6). Adding the folder again starts a new project with no tasks.

### 6.4 Configuration

New `config.toml` keys: `worker_ended_quiet_ms` (300,000), `mail_lease_ms` (600,000). The limits of 3.1, 1.2 and 4.2 are constants in the schemas.

## 7. Wire

### 7.1 Feature

The operations, the events and the topic below form the protocol-1 feature `tasks` (core-ipc 2.7). A core enables it only on a connection that also negotiated `agents`. Without it the operations are `unknown_op`, `agent.start` refuses `task` (`invalid_argument` with its pointer), and the additions of 8.2 are not sent.

The types, args and results go into `common.schema.json`, in one block at the end of `$defs`. The request and response wrappers go into a new family file `tasks.schema.json`, with `tasks.valid.json` and `tasks.invalid.json`; the events into `events.schema.json`.

### 7.2 Operations

Columns as in core-ipc 4.1. The wrapper names follow the operation, such as `task_create_request`.

| Operation | Class | Target | Idempotency | Args / result `$defs` (common) |
| --- | --- | --- | --- | --- |
| `task.list` | read | project | none needed | `task_list_args` / `task_list_result` |
| `task.get` | read | task | none needed | `task_get_args` / `task_get_result` |
| `task.events` | read | task | none needed | `task_events_args` / `task_events_result` |
| `task.report` | read | task | none needed | `task_report_args` / `task_report_result` |
| `task.create` | write | project | `op_id` | `task_create_args` / `task_result` |
| `task.update` | write | task | `op_id` | `task_update_args` / `task_result` |
| `task.dispatch` | write | task | `op_id` | `task_dispatch_args` / `task_result` |
| `task.return` | write | task | `op_id` | `task_return_args` / `task_result` |
| `task.recall` | write | task | `op_id` | `task_recall_args` / `task_result` |
| `task.close` | write | task | `op_id` | `task_close_args` / `task_result` |
| `task.reopen` | write | task | `op_id` | `task_reopen_args` / `task_result` |
| `task.policy.get` | read | project | none needed | `task_policy_get_args` / `task_policy_result` |
| `task.policy.set` | write | project | by value | `task_policy_set_args` / `task_policy_result` |
| `mail.send` | write | project, task | `op_id` | `mail_send_args` / `mail_result` |
| `mail.inbox` | write | the caller's role | by value (reading again returns the same) | `mail_inbox_args` / `mail_inbox_result` |
| `mail.ack` | write | messages | by value | `mail_ack_args` / `mail_ack_result` |
| `mail.list` | read | project | none needed | `mail_list_args` / `mail_list_result` |
| `event.wait` | write | what `for` names | by value | `event_wait_args` / `event_wait_result` |
| `review.submit` | write | task | `op_id` | `review_submit_args` / `task_result` |
| `review.resolve` | write | task | by value | `review_resolve_args` / `task_result` |
| `review.verify_fix` | write | task | `op_id` | `review_verify_fix_args` / `task_result` |
| `merge.check` | read | task | none needed | `merge_check_args` / `merge_check_result` |
| `merge.approve` | write | task | `op_id` | `merge_approve_args` / `merge_receipt_result` |
| `merge.record` | write | task | `op_id` | `merge_record_args` / `merge_receipt_result` |

`agent.start` gains the optional member `task` (`task_assign_args`), and its result gains `assignment_id` when the request had it.

The scope stored with an `op_id` (core-ipc 2.8) is the project and the task, so a retry is judged by the same grant. `mail.send` is an `op_id` operation because a message sent twice after a broken connection is read twice.

### 7.3 Who may call what

These rows join the table of control 4.3, with its letters and its columns. Two scopes are new: **H**, the tasks in whose chain the caller's role has an open `plan` or `lead` assignment, and **O**, the task of the caller's own open `work` or `review` assignment. Both are the scope `{kind: "task", task_id}` of core-ipc 3.2, computed from the store for each request. `no` means refused.

| Operation | `pm` | `lead` | `duty` | `worker` | `reviewer` | `agent` | outside |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `task.list`, `task.get`, `task.events`, `task.report`, `task.policy.get`, `mail.list`, `merge.check` | P | P | P | P | P | P | all |
| `task.create` | P | P | no | no | no | no | no |
| `task.update`, `task.dispatch`, `agent.start` with `task`, `task.recall`, `task.close`, `task.reopen` | H | H | no | no | no | no | no |
| `task.return` | H, O | H, O | no | O | O | no | no |
| `mail.send` | 3.1 | 3.1 | 3.1 | 3.1 | 3.1 | no | no |
| `mail.inbox`, `mail.ack` | S | S | S | S | S | no | no |
| `event.wait` | P | P | P | P | P | no | no |
| `review.submit` | O | O | no | O | O | no | no |
| `review.resolve`, `review.verify_fix`, `merge.approve`, `merge.record` | H | H | no | no | no | no | no |
| `task.policy.set` | no | no | no | no | no | no | no |

- `pm` and `lead` can hold `work` or `review` too, in a small team; O then applies to them as to a worker.
- Callers outside, with or without a session, read and change nothing here, because they hold no assignment. They get `permission_denied` with `owner_only`.
- `task.reopen`: for a closed task, H is the last chain.
- The policy is the owner's: `task.policy.set` gives every role `permission_denied` with `owner_only`.
- None of these operations asks the owner (control 5.1). Merging is the lead's decision once the receipts are there.
- The owner's window and phone may call everything except `mail.inbox` and a `mail` wait, which belong to a role.

### 7.4 Events

Topic `tasks` (`TaskTopic`), added to `Topic` and to the topics that `events.subscribe`'s `project_id` filters.

| Event | `data` | When |
| --- | --- | --- |
| `task.updated` | `task_updated_data`: the `TaskSummary` and the journal row, or null when only a computed field changed (`status`, `ci`, the branch's tip) | after each commit that changes a task. Changes that come only from an agent's state are coalesced to at most one per second per task. |
| `mail.updated` | `task_mail_updated_data`: the message as it is now | on sending and on each change of its delivery |

Both carry whole entities (core-ipc 7.1). The topic has no snapshot, as `roles` has none: a view subscribes, then calls `task.list`. `events.subscribe` with `tasks` on a connection without the feature fails as for `roles`.

The topic is for the window and the phone. Roles have no `events.subscribe` (control 4.4); they use `event.wait`.

### 7.5 Errors

`TaskErrorCode`. None is admitted, and none is worth sending again unchanged.

| Code | `details` | When |
| --- | --- | --- |
| `future_time` | `time`, `stamp`, `pointer` | 3.5 |
| `not_holder` | `holder` (`role_id` or null) | the caller does not hold the task, or not for this purpose |
| `task_closed` | `outcome` | a change of a closed task |
| `task_busy` | `assignment_ids` or `task_ids` | open assignments or child tasks stand in the way (2.6) |
| `stale_head` | `expected`, `actual` | 1.3, 2.2, 5.2, 5.5 |
| `worktree_dirty` | `count` | 2.2 |
| `role_busy` | `task_id` | 2.1 |
| `not_independent` | `independence`, `vendors`, `author_vendors` | 5.2 |
| `round_limit` | `round`, `max_rounds` | 5.2 |
| `merge_refused` | `checks`, the names that fail or are pending | 5.5 |

From the general vocabulary: `not_found` with `details.kind` `project`, `task`, `role`, `assignment`, `message`, `report` or `finding`; `already_exists` for a key; `permission_denied` with the reasons of control 6.3, also for a target that does not exist when the caller is not the owner; `unavailable` with `details.dependency` `git` or, new, `github`; and `conflict` with the `details.reason` values named above: `single_agent_project`, `no_mailbox`, `ci_not_required`, `commit_not_local`, `not_on_target`, `not_this_head`, `reopen_limit`, `changed`.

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
    { "type": "object", "required": ["kind", "role_id", "terminal_id", "generation"], "properties": { "kind": { "const": "role" }, "role_id": { "$ref": "#/$defs/Uuid7" }, "terminal_id": { "$ref": "#/$defs/Uuid7" }, "generation": { "type": "integer", "minimum": 1 } } } ] },
  "TaskWords": { "description": "Words of a person, kept as given (tasks.md 1.2).", "type": "object", "required": ["text"], "properties": { "text": { "type": "string", "minLength": 1, "maxLength": 8000 }, "said_at": { "$ref": "#/$defs/Timestamp" }, "source": { "type": "string", "minLength": 1, "maxLength": 200 } }, "additionalProperties": false },
  "TaskReportRef": { "type": "object", "required": ["report_id", "bytes", "sha256", "kept"], "properties": { "report_id": { "$ref": "#/$defs/Uuid7" }, "bytes": { "type": "integer", "minimum": 1, "maximum": 262144 }, "sha256": { "$ref": "#/$defs/Sha256Hex" }, "kept": { "description": "false once the text was deleted (tasks.md 6.3).", "type": "boolean" } } },
  "TaskGeneration": { "description": "One role generation that held an assignment (tasks.md 5.1).", "type": "object", "required": ["terminal_id", "generation", "client", "model", "vendors", "started_at", "ended_at"], "properties": { "terminal_id": { "$ref": "#/$defs/Uuid7" }, "generation": { "type": "integer", "minimum": 1 }, "client": { "$ref": "#/$defs/AccountClient" }, "model": { "oneOf": [{ "$ref": "#/$defs/AdapterModel" }, { "type": "null" }] }, "vendors": { "description": "The vendor of the launch model, then of other models its usage records name.", "type": "array", "minItems": 1, "maxItems": 7, "uniqueItems": true, "items": { "$ref": "#/$defs/TaskVendor" } }, "started_at": { "$ref": "#/$defs/Timestamp" }, "ended_at": { "oneOf": [{ "$ref": "#/$defs/Timestamp" }, { "type": "null" }] } } },
  "TaskWorkerEnded": { "description": "tasks.md 2.4.", "type": "object", "required": ["reason", "evidence", "at"], "properties": { "reason": { "enum": ["turn_ended", "exited", "at_limit", "needs_approval"] }, "evidence": { "enum": ["confirmed_idle", "turn_report", "quiet", "process_exit", "adapter_state"] }, "at": { "$ref": "#/$defs/Timestamp" } } },
  "TaskAssignmentEnd": { "type": "object", "required": ["reason", "at"], "properties": { "reason": { "enum": ["returned", "reviewed", "withdrawn", "closed", "role_removed", "start_failed"] }, "result": { "description": "With returned only.", "enum": ["ready", "blocked", "declined"] }, "summary": { "$ref": "#/$defs/TaskText" }, "report": { "$ref": "#/$defs/TaskReportRef" }, "head": { "$ref": "#/$defs/CommitId" }, "at": { "$ref": "#/$defs/Timestamp" } } },
  "TaskAssignment": { "type": "object", "required": ["id", "task_id", "parent_id", "role_id", "purpose", "attempt", "by", "note", "head", "state", "end", "worker_ended", "generations", "started_at"], "properties": {
    "id": { "$ref": "#/$defs/Uuid7" }, "task_id": { "$ref": "#/$defs/Uuid7" },
    "parent_id": { "description": "The assignment of the role that handed it over; null on the first.", "oneOf": [{ "$ref": "#/$defs/Uuid7" }, { "type": "null" }] },
    "role_id": { "$ref": "#/$defs/Uuid7" }, "purpose": { "$ref": "#/$defs/TaskPurpose" },
    "attempt": { "description": "1 for the task's first assignment of this purpose. For review it is the round.", "type": "integer", "minimum": 1 },
    "by": { "$ref": "#/$defs/TaskActor" },
    "note": { "oneOf": [{ "$ref": "#/$defs/TaskText" }, { "type": "null" }] },
    "head": { "description": "The commit a review is asked for; null for other purposes and for a review of a report.", "oneOf": [{ "$ref": "#/$defs/CommitId" }, { "type": "null" }] },
    "state": { "enum": ["open", "ended"] },
    "end": { "oneOf": [{ "$ref": "#/$defs/TaskAssignmentEnd" }, { "type": "null" }] },
    "worker_ended": { "oneOf": [{ "$ref": "#/$defs/TaskWorkerEnded" }, { "type": "null" }] },
    "generations": { "type": "array", "maxItems": 1000, "items": { "$ref": "#/$defs/TaskGeneration" } },
    "started_at": { "$ref": "#/$defs/Timestamp" } } },
  "TaskClose": { "description": "tasks.md 2.6. A null value was not recorded and is never read as zero or a pass.", "type": "object", "required": ["outcome", "gate", "reviews", "verdict", "serious", "rejected", "rollback", "commits", "size", "typed", "worker_ended_at", "superseded_by", "note", "by", "at"], "properties": {
    "outcome": { "$ref": "#/$defs/TaskOutcome" },
    "gate": { "enum": ["pass", "fail", "none", "unknown"] },
    "reviews": { "type": ["integer", "null"], "minimum": 0 },
    "verdict": { "enum": ["approve", "changes", null] },
    "serious": { "type": ["integer", "null"], "minimum": 0 },
    "rejected": { "type": ["integer", "null"], "minimum": 0 },
    "rollback": { "type": ["integer", "null"], "minimum": 0 },
    "commits": { "type": "array", "maxItems": 100, "items": { "$ref": "#/$defs/CommitId" } },
    "size": { "oneOf": [{ "type": "object", "required": ["files", "added", "deleted"], "properties": { "files": { "type": "integer", "minimum": 0 }, "added": { "type": "integer", "minimum": 0 }, "deleted": { "type": "integer", "minimum": 0 } } }, { "type": "null" }] },
    "typed": { "description": "The fields the closer typed instead of the core deriving them.", "type": "array", "uniqueItems": true, "items": { "enum": ["gate", "reviews", "verdict", "serious", "rejected", "commits"] } },
    "worker_ended_at": { "oneOf": [{ "$ref": "#/$defs/Timestamp" }, { "type": "null" }] },
    "superseded_by": { "oneOf": [{ "$ref": "#/$defs/Uuid7" }, { "type": "null" }] },
    "note": { "oneOf": [{ "$ref": "#/$defs/TaskText" }, { "type": "null" }] },
    "by": { "$ref": "#/$defs/TaskActor" }, "at": { "$ref": "#/$defs/Timestamp" } } },
  "TaskSummary": { "type": "object", "required": ["id", "project_id", "key", "title", "kind", "state", "step", "status", "holder", "parent_id", "worktree_id", "branch", "head", "review", "ci", "outcome", "created_at", "updated_at"], "properties": {
    "id": { "$ref": "#/$defs/Uuid7" }, "project_id": { "$ref": "#/$defs/Uuid7" }, "key": { "$ref": "#/$defs/TaskKey" },
    "title": { "type": "string", "minLength": 1, "maxLength": 200 }, "kind": { "$ref": "#/$defs/TaskKind" },
    "state": { "$ref": "#/$defs/TaskState" }, "step": { "$ref": "#/$defs/TaskStep" }, "status": { "$ref": "#/$defs/TaskStatus" },
    "holder": { "oneOf": [{ "type": "object", "required": ["role_id", "assignment_id", "purpose"], "properties": { "role_id": { "$ref": "#/$defs/Uuid7" }, "assignment_id": { "$ref": "#/$defs/Uuid7" }, "purpose": { "$ref": "#/$defs/TaskPurpose" } } }, { "type": "null" }] },
    "parent_id": { "oneOf": [{ "$ref": "#/$defs/Uuid7" }, { "type": "null" }] },
    "worktree_id": { "oneOf": [{ "$ref": "#/$defs/Uuid7" }, { "type": "null" }] },
    "branch": { "type": ["string", "null"], "minLength": 1, "maxLength": 255 },
    "head": { "description": "The commit of the last ready return (tasks.md 1.3).", "oneOf": [{ "$ref": "#/$defs/CommitId" }, { "type": "null" }] },
    "review": { "oneOf": [{ "type": "object", "required": ["round", "max_rounds", "verdict", "current"], "properties": { "round": { "type": "integer", "minimum": 1 }, "max_rounds": { "type": "integer", "minimum": 1, "maximum": 10 }, "verdict": { "enum": ["approve", "changes", null] }, "current": { "description": "false when the last receipt does not cover head (tasks.md 5.4).", "type": "boolean" } } }, { "type": "null" }] },
    "ci": { "description": "The required checks of head (tasks.md 5.3).", "enum": ["none", "missing", "running", "passed", "failed", "unavailable"] },
    "outcome": { "oneOf": [{ "$ref": "#/$defs/TaskOutcome" }, { "type": "null" }] },
    "created_at": { "$ref": "#/$defs/Timestamp" }, "updated_at": { "$ref": "#/$defs/Timestamp" } } },
  "TaskDetail": { "allOf": [{ "$ref": "#/$defs/TaskSummary" }], "type": "object", "required": ["body", "words", "max_review_rounds", "created_by", "assignments", "reviews", "checks", "merge", "close", "earlier_closes"], "properties": {
    "body": { "type": "string", "maxLength": 65536 }, "words": { "type": "array", "maxItems": 50, "items": { "$ref": "#/$defs/TaskWords" } },
    "max_review_rounds": { "type": "integer", "minimum": 1, "maximum": 10 }, "created_by": { "$ref": "#/$defs/TaskActor" },
    "assignments": { "description": "Oldest first, all of them.", "type": "array", "items": { "$ref": "#/$defs/TaskAssignment" } },
    "reviews": { "type": "array", "items": { "$ref": "#/$defs/TaskReviewReceipt" } },
    "checks": { "description": "The CI receipts of head.", "type": "array", "items": { "$ref": "#/$defs/TaskCiReceipt" } },
    "merge": { "oneOf": [{ "$ref": "#/$defs/TaskMergeReceipt" }, { "type": "null" }] },
    "close": { "oneOf": [{ "$ref": "#/$defs/TaskClose" }, { "type": "null" }] },
    "earlier_closes": { "description": "Closes that a reopening ended, newest first.", "type": "array", "maxItems": 20, "items": { "$ref": "#/$defs/TaskClose" } } } },
  "TaskEvent": { "description": "One row of the journal (tasks.md 1.4).", "type": "object", "required": ["n", "task_id", "project_id", "kind", "by", "at", "data"], "properties": {
    "n": { "type": "integer", "minimum": 1 }, "task_id": { "$ref": "#/$defs/Uuid7" }, "project_id": { "$ref": "#/$defs/Uuid7" },
    "kind": { "enum": ["created", "updated", "dispatched", "returned", "withdrawn", "session_changed", "worker_ended", "head_changed", "review_submitted", "finding_resolved", "ci_updated", "merge_approved", "merged", "closed", "reopened", "regression"] },
    "by": { "$ref": "#/$defs/TaskActor" }, "at": { "$ref": "#/$defs/Timestamp" },
    "data": { "description": "The ids of the rows the event names, and for session_changed the cause (tasks.md 1.4).", "type": "object", "properties": { "assignment_id": { "$ref": "#/$defs/Uuid7" }, "receipt_id": { "$ref": "#/$defs/Uuid7" }, "finding": { "$ref": "#/$defs/TaskFindingId" }, "head": { "$ref": "#/$defs/CommitId" }, "fields": { "type": "array", "maxItems": 20, "items": { "type": "string", "maxLength": 64 } }, "cause": { "enum": ["restart", "resume", "move", "handover"] }, "note": { "$ref": "#/$defs/TaskText" } } } } },
  "TaskMailTo": { "oneOf": [
    { "type": "object", "required": ["kind", "role_id"], "properties": { "kind": { "const": "role" }, "role_id": { "$ref": "#/$defs/Uuid7" } }, "additionalProperties": false },
    { "type": "object", "required": ["kind", "key"], "properties": { "kind": { "const": "role_key" }, "key": { "$ref": "#/$defs/Slug" } }, "additionalProperties": false },
    { "type": "object", "required": ["kind"], "properties": { "kind": { "enum": ["dispatcher", "owner"] } }, "additionalProperties": false } ] },
  "TaskMailText": { "type": "string", "minLength": 1, "maxLength": 16384 },
  "TaskMailDelivery": { "type": "object", "required": ["state", "reach", "deliveries", "delivered_at", "acked_at", "nudge", "failed"], "properties": {
    "state": { "enum": ["queued", "delivered", "acked", "failed"] },
    "reach": { "description": "How a queued message can reach the recipient now (tasks.md 3.3).", "enum": ["waiting", "nudge", "on_read", "stopped", "owner"] },
    "deliveries": { "type": "integer", "minimum": 0, "maximum": 3 },
    "delivered_at": { "oneOf": [{ "$ref": "#/$defs/Timestamp" }, { "type": "null" }] },
    "acked_at": { "oneOf": [{ "$ref": "#/$defs/Timestamp" }, { "type": "null" }] },
    "nudge": { "oneOf": [{ "type": "object", "required": ["at", "result"], "properties": { "at": { "$ref": "#/$defs/Timestamp" }, "result": { "enum": ["confirmed", "unconfirmed", "no_source", "pending"] } } }, { "type": "null" }] },
    "failed": { "enum": ["role_removed", "not_acknowledged", null] } } },
  "TaskMail": { "type": "object", "required": ["id", "project_id", "task_id", "origin", "from", "to", "kind", "text", "reply_to", "sent_at", "delivery"], "properties": {
    "id": { "$ref": "#/$defs/Uuid7" }, "project_id": { "$ref": "#/$defs/Uuid7" }, "task_id": { "oneOf": [{ "$ref": "#/$defs/Uuid7" }, { "type": "null" }] },
    "origin": { "description": "core-ipc 7: the installation the message was written on, kept when another forwards it.", "type": "object", "required": ["installation_id"], "properties": { "installation_id": { "$ref": "#/$defs/Uuid7" } } },
    "from": { "$ref": "#/$defs/TaskActor" },
    "to": { "oneOf": [{ "type": "object", "required": ["kind", "role_id"], "properties": { "kind": { "const": "role" }, "role_id": { "$ref": "#/$defs/Uuid7" } } }, { "type": "object", "required": ["kind"], "properties": { "kind": { "const": "owner" } } }] },
    "kind": { "enum": ["note", "question", "answer", "notice"] }, "text": { "$ref": "#/$defs/TaskMailText" },
    "reply_to": { "oneOf": [{ "$ref": "#/$defs/Uuid7" }, { "type": "null" }] }, "sent_at": { "$ref": "#/$defs/Timestamp" }, "delivery": { "$ref": "#/$defs/TaskMailDelivery" } } },
  "TaskFindingId": { "description": "B for blocking, N for minor, then the round and the number in it (tasks.md 5.2).", "type": "string", "pattern": "^[BN][1-9][0-9]?\\.[1-9][0-9]{0,2}$" },
  "TaskFinding": { "type": "object", "required": ["id", "severity", "trigger", "where", "text", "action"], "properties": {
    "id": { "$ref": "#/$defs/TaskFindingId" }, "severity": { "enum": ["blocking", "minor"] },
    "trigger": { "description": "Whether the reviewer saw it happen or built the case.", "enum": ["observed", "constructed"] },
    "where": { "type": ["string", "null"], "minLength": 1, "maxLength": 500 }, "text": { "type": "string", "minLength": 1, "maxLength": 4000 },
    "action": { "oneOf": [{ "type": "object", "required": ["action", "ref", "by", "at"], "properties": { "action": { "enum": ["fixed", "backlog", "dropped"] }, "ref": { "$ref": "#/$defs/TaskText" }, "by": { "$ref": "#/$defs/TaskActor" }, "at": { "$ref": "#/$defs/Timestamp" } } }, { "type": "null" }] } } },
  "TaskReviewReceipt": { "description": "tasks.md 5.2.", "type": "object", "required": ["id", "task_id", "kind", "round", "head", "base", "reviewed_head", "by", "vendors", "author_vendors", "verdict", "blocking", "minor", "findings", "files", "report", "at"], "properties": {
    "id": { "$ref": "#/$defs/Uuid7" }, "task_id": { "$ref": "#/$defs/Uuid7" }, "kind": { "enum": ["review", "lead_verification"] }, "round": { "type": "integer", "minimum": 1 },
    "head": { "description": "The commit the verdict is for; null when a report was reviewed.", "oneOf": [{ "$ref": "#/$defs/CommitId" }, { "type": "null" }] },
    "base": { "oneOf": [{ "$ref": "#/$defs/CommitId" }, { "type": "null" }] },
    "reviewed_head": { "description": "lead_verification: the head of the last review it goes on from. Else equal to head.", "oneOf": [{ "$ref": "#/$defs/CommitId" }, { "type": "null" }] },
    "by": { "$ref": "#/$defs/TaskActor" },
    "vendors": { "type": "array", "minItems": 1, "maxItems": 7, "uniqueItems": true, "items": { "$ref": "#/$defs/TaskVendor" } },
    "author_vendors": { "type": "array", "maxItems": 7, "uniqueItems": true, "items": { "$ref": "#/$defs/TaskVendor" } },
    "verdict": { "enum": ["approve", "changes"] }, "blocking": { "type": "integer", "minimum": 0, "maximum": 200 }, "minor": { "type": "integer", "minimum": 0, "maximum": 200 },
    "findings": { "type": "array", "maxItems": 200, "items": { "$ref": "#/$defs/TaskFinding" } },
    "files": { "oneOf": [{ "type": "object", "required": ["changed", "unnamed_count", "unnamed"], "properties": { "changed": { "type": "integer", "minimum": 0 }, "unnamed_count": { "type": "integer", "minimum": 0 }, "unnamed": { "description": "The first 50.", "type": "array", "maxItems": 50, "items": { "type": "string", "maxLength": 4096 } } } }, { "type": "null" }] },
    "report": { "$ref": "#/$defs/TaskReportRef" }, "at": { "$ref": "#/$defs/Timestamp" } } },
  "TaskCiReceipt": { "description": "One check run on one exact commit, as GitHub reports it (tasks.md 5.3).", "type": "object", "required": ["id", "project_id", "head", "check", "check_id", "app", "status", "conclusion", "run", "runner", "accepted", "refused", "read_at"], "properties": {
    "id": { "$ref": "#/$defs/Uuid7" }, "project_id": { "$ref": "#/$defs/Uuid7" }, "head": { "$ref": "#/$defs/CommitId" },
    "check": { "type": "string", "minLength": 1, "maxLength": 255 }, "check_id": { "type": "integer", "minimum": 1 }, "app": { "type": ["string", "null"], "maxLength": 100 },
    "status": { "enum": ["queued", "running", "completed", "unknown"] }, "conclusion": { "type": ["string", "null"], "maxLength": 64 },
    "run": { "oneOf": [{ "type": "object", "required": ["id", "head", "repository", "workflow", "event", "ref", "url"], "properties": { "id": { "type": "integer", "minimum": 1 }, "head": { "$ref": "#/$defs/CommitId" }, "repository": { "type": "string", "maxLength": 255 }, "workflow": { "type": "string", "maxLength": 500 }, "event": { "type": "string", "maxLength": 64 }, "ref": { "type": ["string", "null"], "maxLength": 255 }, "url": { "type": "string", "maxLength": 2000 } } }, { "type": "null" }] },
    "runner": { "oneOf": [{ "type": "object", "required": ["labels", "group", "name"], "properties": { "labels": { "type": "array", "maxItems": 50, "items": { "type": "string", "maxLength": 255 } }, "group": { "type": ["string", "null"], "maxLength": 255 }, "name": { "type": ["string", "null"], "maxLength": 255 } } }, { "type": "null" }] },
    "accepted": { "description": "The newest run that counts, completed with success, and every condition of the policy holds.", "type": "boolean" },
    "refused": { "description": "The first condition that fails, null when accepted or not finished.", "enum": ["conclusion", "app", "run_head", "repository", "workflow", "event", "ref", "runner", "superseded", null] },
    "read_at": { "$ref": "#/$defs/Timestamp" } } },
  "TaskMergeCheckItem": { "type": "object", "required": ["name", "state", "reason", "evidence"], "properties": {
    "name": { "enum": ["head_is_tip", "base_contained", "worktree_clean", "review_approved", "review_independent", "findings_settled", "files_named", "ci_passed", "no_attribution"] },
    "state": { "enum": ["pass", "fail", "pending", "not_required"] },
    "reason": { "description": "A short code for fail and pending (tasks.md 5.4).", "type": ["string", "null"], "maxLength": 64 },
    "evidence": { "description": "Ids of the receipts and the commits the check read.", "type": "object", "properties": { "receipt_ids": { "type": "array", "maxItems": 50, "items": { "$ref": "#/$defs/Uuid7" } }, "commits": { "type": "array", "maxItems": 50, "items": { "$ref": "#/$defs/CommitId" } }, "detail": { "type": "string", "maxLength": 2000 } } } } },
  "TaskMergeCheck": { "type": "object", "required": ["task_id", "head", "target", "target_head", "ready", "checks", "at"], "properties": {
    "task_id": { "$ref": "#/$defs/Uuid7" }, "head": { "oneOf": [{ "$ref": "#/$defs/CommitId" }, { "type": "null" }] }, "target": { "type": ["string", "null"], "maxLength": 255 },
    "target_head": { "oneOf": [{ "$ref": "#/$defs/CommitId" }, { "type": "null" }] }, "ready": { "type": "boolean" },
    "checks": { "type": "array", "minItems": 9, "maxItems": 9, "items": { "$ref": "#/$defs/TaskMergeCheckItem" } }, "at": { "$ref": "#/$defs/Timestamp" } } },
  "TaskMergeReceipt": { "description": "tasks.md 5.5.", "type": "object", "required": ["id", "task_id", "state", "head", "target", "target_before", "checks", "approved_by", "approved_at", "method", "commit", "recorded_by", "merged_at"], "properties": {
    "id": { "$ref": "#/$defs/Uuid7" }, "task_id": { "$ref": "#/$defs/Uuid7" }, "state": { "enum": ["approved", "merged", "void"] },
    "head": { "oneOf": [{ "$ref": "#/$defs/CommitId" }, { "type": "null" }] }, "target": { "type": ["string", "null"], "maxLength": 255 }, "target_before": { "oneOf": [{ "$ref": "#/$defs/CommitId" }, { "type": "null" }] },
    "checks": { "description": "The check's items as they stood at approval, or at recording for a merge nobody approved.", "type": "array", "minItems": 9, "maxItems": 9, "items": { "$ref": "#/$defs/TaskMergeCheckItem" } },
    "approved_by": { "description": "null: merged without an approval.", "oneOf": [{ "$ref": "#/$defs/TaskActor" }, { "type": "null" }] }, "approved_at": { "oneOf": [{ "$ref": "#/$defs/Timestamp" }, { "type": "null" }] },
    "method": { "enum": ["ff", "merge", "squash", "none", "other", null] }, "commit": { "oneOf": [{ "$ref": "#/$defs/CommitId" }, { "type": "null" }] },
    "recorded_by": { "oneOf": [{ "$ref": "#/$defs/TaskActor" }, { "type": "null" }] }, "merged_at": { "oneOf": [{ "$ref": "#/$defs/Timestamp" }, { "type": "null" }] } } },
  "TaskCiRequirement": { "type": "object", "required": ["check"], "properties": {
    "check": { "type": "string", "minLength": 1, "maxLength": 255 }, "workflow": { "type": "string", "minLength": 1, "maxLength": 500 },
    "events": { "type": "array", "minItems": 1, "maxItems": 10, "uniqueItems": true, "items": { "type": "string", "pattern": "^[a-z_]{1,64}$" } },
    "refs": { "description": "Branch names; a trailing /* matches every branch under the prefix.", "type": "array", "minItems": 1, "maxItems": 20, "uniqueItems": true, "items": { "type": "string", "minLength": 1, "maxLength": 255 } },
    "runner": { "type": "object", "properties": { "labels": { "type": "array", "minItems": 1, "maxItems": 20, "items": { "type": "string", "maxLength": 255 } }, "group": { "type": "string", "maxLength": 255 }, "name_prefix": { "type": "string", "minLength": 1, "maxLength": 100 } }, "additionalProperties": false } }, "additionalProperties": false },
  "TaskPolicy": { "description": "Per project, changed by the owner only (tasks.md 5.6).", "type": "object", "required": ["prefix", "target", "independence", "max_review_rounds", "ci", "refuse_attribution", "require_files_named"], "properties": {
    "prefix": { "$ref": "#/$defs/TaskPrefix" },
    "target": { "type": "object", "required": ["branch", "remote"], "properties": { "branch": { "type": "string", "minLength": 1, "maxLength": 255 }, "remote": { "description": "null: the local branch is the target.", "type": ["string", "null"], "minLength": 1, "maxLength": 100 } }, "additionalProperties": false },
    "independence": { "enum": ["vendor", "role", "none"] }, "max_review_rounds": { "type": "integer", "minimum": 1, "maximum": 10 },
    "ci": { "oneOf": [{ "type": "object", "required": ["mode"], "properties": { "mode": { "enum": ["none", "all"] } }, "additionalProperties": false }, { "type": "object", "required": ["mode", "required"], "properties": { "mode": { "const": "required" }, "required": { "type": "array", "minItems": 1, "maxItems": 20, "items": { "$ref": "#/$defs/TaskCiRequirement" } } }, "additionalProperties": false }] },
    "refuse_attribution": { "type": "boolean" }, "require_files_named": { "type": "boolean" } }, "additionalProperties": false },
  "TaskWaitFor": { "description": "tasks.md 4.1.", "oneOf": [
    { "type": "object", "required": ["kind"], "properties": { "kind": { "const": "mail" } }, "additionalProperties": false },
    { "type": "object", "required": ["kind", "assignment_id"], "properties": { "kind": { "const": "assignment" }, "assignment_id": { "$ref": "#/$defs/Uuid7" } }, "additionalProperties": false },
    { "type": "object", "required": ["kind", "project_id", "head"], "properties": { "kind": { "const": "ci" }, "project_id": { "$ref": "#/$defs/Uuid7" }, "head": { "$ref": "#/$defs/CommitId" } }, "additionalProperties": false },
    { "type": "object", "required": ["kind", "task_id"], "properties": { "kind": { "const": "closed" }, "task_id": { "$ref": "#/$defs/Uuid7" } }, "additionalProperties": false },
    { "type": "object", "required": ["kind", "message_id"], "properties": { "kind": { "const": "delivered" }, "message_id": { "$ref": "#/$defs/Uuid7" } }, "additionalProperties": false } ] },
  "TaskErrorCode": { "description": "Error codes the tasks feature adds (tasks.md 7.5).", "enum": ["future_time", "not_holder", "task_closed", "task_busy", "stale_head", "worktree_dirty", "role_busy", "not_independent", "round_limit", "merge_refused"] },
  "task_assign_args": { "description": "agent.start's optional assignment member (tasks.md 2.2).", "type": "object", "required": ["task_id", "purpose"], "properties": { "task_id": { "$ref": "#/$defs/Uuid7" }, "purpose": { "enum": ["lead", "work", "review"] }, "note": { "$ref": "#/$defs/TaskText" } }, "additionalProperties": false },
  "task_list_args": { "type": "object", "required": ["project_id"], "properties": { "project_id": { "$ref": "#/$defs/Uuid7" }, "state": { "enum": ["open", "closed", "all"] }, "parent_id": { "$ref": "#/$defs/Uuid7" }, "holder_role_id": { "$ref": "#/$defs/Uuid7" }, "before": { "description": "The last id of the previous page.", "$ref": "#/$defs/Uuid7" }, "limit": { "type": "integer", "minimum": 1, "maximum": 500 } }, "additionalProperties": false },
  "task_list_result": { "type": "object", "required": ["tasks", "next"], "properties": { "tasks": { "type": "array", "maxItems": 500, "items": { "$ref": "#/$defs/TaskSummary" } }, "next": { "oneOf": [{ "$ref": "#/$defs/Uuid7" }, { "type": "null" }] } } },
  "task_get_args": { "type": "object", "required": ["task"], "properties": { "task": { "$ref": "#/$defs/TaskRef" } }, "additionalProperties": false },
  "task_get_result": { "type": "object", "required": ["task"], "properties": { "task": { "$ref": "#/$defs/TaskDetail" } } },
  "task_events_args": { "type": "object", "required": ["task_id"], "properties": { "task_id": { "$ref": "#/$defs/Uuid7" }, "before_n": { "type": "integer", "minimum": 1 }, "limit": { "type": "integer", "minimum": 1, "maximum": 500 } }, "additionalProperties": false },
  "task_events_result": { "type": "object", "required": ["events", "next"], "properties": { "events": { "description": "Newest first.", "type": "array", "maxItems": 500, "items": { "$ref": "#/$defs/TaskEvent" } }, "next": { "type": ["integer", "null"], "minimum": 1 } } },
  "task_report_args": { "type": "object", "required": ["report_id"], "properties": { "report_id": { "$ref": "#/$defs/Uuid7" } }, "additionalProperties": false },
  "task_report_result": { "type": "object", "required": ["report", "text"], "properties": { "report": { "$ref": "#/$defs/TaskReportRef" }, "text": { "type": ["string", "null"], "maxLength": 262144 } } },
  "task_create_args": { "type": "object", "required": ["project_id", "title", "kind"], "properties": { "project_id": { "$ref": "#/$defs/Uuid7" }, "key": { "description": "Omitted: the project's next number.", "$ref": "#/$defs/TaskKey" }, "title": { "type": "string", "minLength": 1, "maxLength": 200 }, "kind": { "$ref": "#/$defs/TaskKind" }, "body": { "type": "string", "maxLength": 65536 }, "words": { "type": "array", "maxItems": 50, "items": { "$ref": "#/$defs/TaskWords" } }, "parent_id": { "$ref": "#/$defs/Uuid7" }, "max_review_rounds": { "type": "integer", "minimum": 1, "maximum": 10 } }, "additionalProperties": false },
  "task_result": { "description": "The task after the operation.", "type": "object", "required": ["task"], "properties": { "task": { "$ref": "#/$defs/TaskSummary" }, "assignment_id": { "description": "dispatch, recall, return and review.submit: the assignment they opened or ended.", "$ref": "#/$defs/Uuid7" }, "receipt_id": { "description": "review.submit, review.verify_fix: the receipt.", "$ref": "#/$defs/Uuid7" } } },
  "task_update_args": { "type": "object", "required": ["task_id"], "minProperties": 2, "properties": { "task_id": { "$ref": "#/$defs/Uuid7" }, "title": { "type": "string", "minLength": 1, "maxLength": 200 }, "kind": { "$ref": "#/$defs/TaskKind" }, "body": { "type": "string", "maxLength": 65536 }, "head": { "description": "From a plan or lead holder: the new tip to offer, after a merge of the target branch (tasks.md 1.3).", "$ref": "#/$defs/CommitId" }, "add_words": { "type": "array", "minItems": 1, "maxItems": 50, "items": { "$ref": "#/$defs/TaskWords" } }, "worktree_id": { "$ref": "#/$defs/Uuid7" }, "max_review_rounds": { "type": "integer", "minimum": 1, "maximum": 10 } }, "additionalProperties": false },
  "task_dispatch_args": { "type": "object", "required": ["task_id", "role_id", "purpose"], "properties": { "task_id": { "$ref": "#/$defs/Uuid7" }, "role_id": { "$ref": "#/$defs/Uuid7" }, "purpose": { "enum": ["lead", "work", "review"] }, "note": { "$ref": "#/$defs/TaskText" } }, "additionalProperties": false },
  "task_return_args": { "type": "object", "required": ["task_id", "result", "summary"], "properties": { "task_id": { "$ref": "#/$defs/Uuid7" }, "result": { "enum": ["ready", "blocked", "declined"] }, "summary": { "$ref": "#/$defs/TaskText" }, "head": { "$ref": "#/$defs/CommitId" }, "report": { "type": "string", "minLength": 1, "maxLength": 262144 } }, "additionalProperties": false },
  "task_recall_args": { "type": "object", "required": ["assignment_id", "why"], "properties": { "assignment_id": { "$ref": "#/$defs/Uuid7" }, "why": { "$ref": "#/$defs/TaskText" } }, "additionalProperties": false },
  "task_close_args": { "type": "object", "required": ["task_id", "outcome"], "properties": { "task_id": { "$ref": "#/$defs/Uuid7" }, "outcome": { "$ref": "#/$defs/TaskOutcome" }, "superseded_by": { "$ref": "#/$defs/Uuid7" }, "note": { "$ref": "#/$defs/TaskText" }, "withdraw": { "description": "End the open assignments below the caller too.", "type": "boolean" }, "typed": { "type": "object", "minProperties": 1, "properties": { "gate": { "enum": ["pass", "fail", "none"] }, "reviews": { "type": "integer", "minimum": 0 }, "verdict": { "enum": ["approve", "changes"] }, "serious": { "type": "integer", "minimum": 0 }, "rejected": { "type": "integer", "minimum": 0 }, "commits": { "type": "array", "minItems": 1, "maxItems": 100, "items": { "$ref": "#/$defs/CommitId" } } }, "additionalProperties": false } }, "additionalProperties": false },
  "task_reopen_args": { "type": "object", "required": ["task_id", "why"], "properties": { "task_id": { "$ref": "#/$defs/Uuid7" }, "why": { "$ref": "#/$defs/TaskText" }, "regression": { "type": "boolean" } }, "additionalProperties": false },
  "task_policy_get_args": { "type": "object", "required": ["project_id"], "properties": { "project_id": { "$ref": "#/$defs/Uuid7" } }, "additionalProperties": false },
  "task_policy_set_args": { "type": "object", "required": ["project_id", "policy"], "properties": { "project_id": { "$ref": "#/$defs/Uuid7" }, "policy": { "$ref": "#/$defs/TaskPolicy" } }, "additionalProperties": false },
  "task_policy_result": { "type": "object", "required": ["policy"], "properties": { "policy": { "$ref": "#/$defs/TaskPolicy" } } },
  "mail_send_args": { "type": "object", "required": ["project_id", "to", "text"], "properties": { "project_id": { "$ref": "#/$defs/Uuid7" }, "to": { "$ref": "#/$defs/TaskMailTo" }, "kind": { "enum": ["note", "question", "answer"] }, "text": { "$ref": "#/$defs/TaskMailText" }, "task_id": { "$ref": "#/$defs/Uuid7" }, "reply_to": { "$ref": "#/$defs/Uuid7" } }, "additionalProperties": false },
  "mail_result": { "type": "object", "required": ["message"], "properties": { "message": { "$ref": "#/$defs/TaskMail" } } },
  "mail_inbox_args": { "type": "object", "properties": { "limit": { "type": "integer", "minimum": 1, "maximum": 100 }, "task_id": { "$ref": "#/$defs/Uuid7" } }, "additionalProperties": false },
  "mail_inbox_result": { "type": "object", "required": ["messages", "more"], "properties": { "messages": { "description": "Oldest first, not acknowledged; now marked delivered to the caller.", "type": "array", "maxItems": 100, "items": { "$ref": "#/$defs/TaskMail" } }, "more": { "type": "integer", "minimum": 0 } } },
  "mail_ack_args": { "type": "object", "required": ["message_ids"], "properties": { "message_ids": { "type": "array", "minItems": 1, "maxItems": 100, "uniqueItems": true, "items": { "$ref": "#/$defs/Uuid7" } } }, "additionalProperties": false },
  "mail_ack_result": { "type": "object", "required": ["messages"], "properties": { "messages": { "type": "array", "maxItems": 100, "items": { "$ref": "#/$defs/TaskMail" } } } },
  "mail_list_args": { "type": "object", "required": ["project_id"], "properties": { "project_id": { "$ref": "#/$defs/Uuid7" }, "task_id": { "$ref": "#/$defs/Uuid7" }, "role_id": { "$ref": "#/$defs/Uuid7" }, "to_owner": { "type": "boolean" }, "unanswered": { "type": "boolean" }, "before": { "$ref": "#/$defs/Uuid7" }, "limit": { "type": "integer", "minimum": 1, "maximum": 200 } }, "additionalProperties": false },
  "mail_list_result": { "type": "object", "required": ["messages", "next"], "properties": { "messages": { "description": "Newest first.", "type": "array", "maxItems": 200, "items": { "$ref": "#/$defs/TaskMail" } }, "next": { "oneOf": [{ "$ref": "#/$defs/Uuid7" }, { "type": "null" }] } } },
  "event_wait_args": { "type": "object", "required": ["for", "wait_ms"], "properties": { "for": { "type": "array", "minItems": 1, "maxItems": 32, "items": { "$ref": "#/$defs/TaskWaitFor" } }, "wait_ms": { "type": "integer", "minimum": 0, "maximum": 60000 } }, "additionalProperties": false },
  "event_wait_result": { "type": "object", "required": ["state", "met", "messages", "now"], "properties": { "state": { "enum": ["met", "timeout", "replaced"] }, "met": { "description": "Indexes into for, with the row that met each.", "type": "array", "maxItems": 32, "items": { "type": "object", "required": ["index"], "properties": { "index": { "type": "integer", "minimum": 0, "maximum": 31 }, "assignment": { "$ref": "#/$defs/TaskAssignment" }, "ci": { "type": "object", "required": ["head", "state", "receipts"], "properties": { "head": { "$ref": "#/$defs/CommitId" }, "state": { "enum": ["passed", "failed"] }, "receipts": { "type": "array", "items": { "$ref": "#/$defs/TaskCiReceipt" } } } }, "close": { "$ref": "#/$defs/TaskClose" }, "message": { "$ref": "#/$defs/TaskMail" } } } }, "messages": { "description": "With a mail condition: what mail.inbox would return, marked delivered.", "type": "array", "maxItems": 100, "items": { "$ref": "#/$defs/TaskMail" } }, "now": { "$ref": "#/$defs/Timestamp" } } },
  "review_submit_args": { "type": "object", "required": ["task_id", "verdict", "findings", "report"], "properties": { "task_id": { "$ref": "#/$defs/Uuid7" }, "head": { "$ref": "#/$defs/CommitId" }, "verdict": { "enum": ["approve", "changes"] }, "findings": { "type": "array", "maxItems": 200, "items": { "type": "object", "required": ["severity", "trigger", "text"], "properties": { "severity": { "enum": ["blocking", "minor"] }, "trigger": { "enum": ["observed", "constructed"] }, "where": { "type": "string", "minLength": 1, "maxLength": 500 }, "text": { "type": "string", "minLength": 1, "maxLength": 4000 } }, "additionalProperties": false } }, "report": { "type": "string", "minLength": 1, "maxLength": 262144 } }, "additionalProperties": false },
  "review_resolve_args": { "type": "object", "required": ["task_id", "finding", "action", "ref"], "properties": { "task_id": { "$ref": "#/$defs/Uuid7" }, "finding": { "$ref": "#/$defs/TaskFindingId" }, "action": { "enum": ["fixed", "backlog", "dropped"] }, "ref": { "$ref": "#/$defs/TaskText" } }, "additionalProperties": false },
  "review_verify_fix_args": { "type": "object", "required": ["task_id", "head", "report"], "properties": { "task_id": { "$ref": "#/$defs/Uuid7" }, "head": { "$ref": "#/$defs/CommitId" }, "report": { "type": "string", "minLength": 1, "maxLength": 262144 } }, "additionalProperties": false },
  "merge_check_args": { "type": "object", "required": ["task_id"], "properties": { "task_id": { "$ref": "#/$defs/Uuid7" } }, "additionalProperties": false },
  "merge_check_result": { "type": "object", "required": ["check"], "properties": { "check": { "$ref": "#/$defs/TaskMergeCheck" } } },
  "merge_approve_args": { "type": "object", "required": ["task_id", "head"], "properties": { "task_id": { "$ref": "#/$defs/Uuid7" }, "head": { "$ref": "#/$defs/CommitId" } }, "additionalProperties": false },
  "merge_record_args": { "type": "object", "required": ["task_id", "commit"], "properties": { "task_id": { "$ref": "#/$defs/Uuid7" }, "commit": { "$ref": "#/$defs/CommitId" }, "accept_unverified": { "description": "Record a merge whose content is not the reviewed head, as method other (tasks.md 5.5).", "type": "boolean" } }, "additionalProperties": false },
  "merge_receipt_result": { "type": "object", "required": ["receipt", "task"], "properties": { "receipt": { "$ref": "#/$defs/TaskMergeReceipt" }, "task": { "$ref": "#/$defs/TaskSummary" } } },
  "task_updated_data": { "type": "object", "required": ["task", "event"], "properties": { "task": { "$ref": "#/$defs/TaskSummary" }, "event": { "oneOf": [{ "$ref": "#/$defs/TaskEvent" }, { "type": "null" }] } } },
  "task_mail_updated_data": { "type": "object", "required": ["message"], "properties": { "message": { "$ref": "#/$defs/TaskMail" } } },
  "UsageTaskMeasures": { "description": "usage.md 4.4 filled from the journal (tasks.md 8.2).", "type": "object", "required": ["closed", "known_first_review", "passed_first_review", "sent_back", "reopened", "regressions", "counted_tokens_per_task", "rating"], "properties": { "closed": { "type": "integer", "minimum": 0 }, "known_first_review": { "type": "integer", "minimum": 0 }, "passed_first_review": { "type": "integer", "minimum": 0 }, "sent_back": { "type": "integer", "minimum": 0 }, "reopened": { "type": "integer", "minimum": 0 }, "regressions": { "type": "integer", "minimum": 0 }, "counted_tokens_per_task": { "type": ["integer", "null"], "minimum": 0 }, "rating": { "enum": ["shown", "too_few", "low_coverage"] } } },
  "UsageTaskKindMeasures": { "allOf": [{ "$ref": "#/$defs/UsageTaskMeasures" }], "type": "object", "required": ["kind"], "properties": { "kind": { "$ref": "#/$defs/TaskKind" } } },
  "UsageOutcomesAvailable": { "description": "The second form of UsageOutcomes, sent only on a connection with the tasks feature (tasks.md 8.2).", "type": "object", "required": ["state", "closed", "mixed", "unattributed", "min_tasks", "min_coverage_percent"], "properties": { "state": { "const": "available" }, "closed": { "type": "integer", "minimum": 0 }, "mixed": { "type": "integer", "minimum": 0 }, "unattributed": { "type": "integer", "minimum": 0 }, "min_tasks": { "const": 10 }, "min_coverage_percent": { "const": 80 } } }
}
```

### 7.7 Conformance examples

`tasks.valid.json` has at least one case per request, response and event. These are the shapes that are easy to get wrong:

```json
[
  { "name": "task.dispatch request: the lead asks for a review", "ref": "tasks.schema.json#/$defs/task_dispatch_request",
    "message": { "t": "req", "id": 41, "op": "task.dispatch", "op_id": "01a254bc-f780-7a01-8a01-5eed00000a01", "args": {
      "task_id": "01a254bc-f780-7101-8101-5eed00000101", "role_id": "01a254bc-f780-7203-8203-5eed00000203", "purpose": "review", "note": "Look closely at the paging." } } },
  { "name": "mail.send response: queued for a role without confirmed idle", "ref": "tasks.schema.json#/$defs/mail_send_response",
    "message": { "t": "res", "id": 42, "ok": true, "ev": 910, "result": { "message": {
      "id": "01a254bc-f780-7301-8301-5eed00000301", "project_id": "01a254bc-f780-7001-8001-5eed00000001", "task_id": "01a254bc-f780-7101-8101-5eed00000101",
      "origin": { "installation_id": "01a254bc-f780-7f01-8f01-5eed00000f01" },
      "from": { "kind": "role", "role_id": "01a254bc-f780-7201-8201-5eed00000201", "terminal_id": "01a254bc-f780-7401-8401-5eed00000401", "generation": 3 },
      "to": { "kind": "role", "role_id": "01a254bc-f780-7202-8202-5eed00000202" }, "kind": "note", "text": "Main moved. Merge it before you return.", "reply_to": null,
      "sent_at": "2026-12-12T03:20:00.000Z",
      "delivery": { "state": "queued", "reach": "on_read", "deliveries": 0, "delivered_at": null, "acked_at": null, "nudge": null, "failed": null } } } } },
  { "name": "event.wait request: a return, a CI result and mail", "ref": "tasks.schema.json#/$defs/event_wait_request",
    "message": { "t": "req", "id": 43, "op": "event.wait", "args": { "wait_ms": 60000, "for": [
      { "kind": "assignment", "assignment_id": "01a254bc-f780-7501-8501-5eed00000501" },
      { "kind": "ci", "project_id": "01a254bc-f780-7001-8001-5eed00000001", "head": "1111111111111111111111111111111111111111" },
      { "kind": "mail" } ] } } },
  { "name": "event.wait response: the worker returned the task", "ref": "tasks.schema.json#/$defs/event_wait_response",
    "message": { "t": "res", "id": 43, "ok": true, "ev": 934, "result": { "state": "met", "messages": [], "now": "2026-12-12T03:41:07.000Z", "met": [ { "index": 0, "assignment": {
      "id": "01a254bc-f780-7501-8501-5eed00000501", "task_id": "01a254bc-f780-7101-8101-5eed00000101", "parent_id": "01a254bc-f780-7502-8502-5eed00000502",
      "role_id": "01a254bc-f780-7202-8202-5eed00000202", "purpose": "work", "attempt": 1,
      "by": { "kind": "role", "role_id": "01a254bc-f780-7201-8201-5eed00000201", "terminal_id": "01a254bc-f780-7401-8401-5eed00000401", "generation": 3 },
      "note": null, "head": null, "state": "ended", "worker_ended": null, "started_at": "2026-12-12T02:58:00.000Z",
      "end": { "reason": "returned", "result": "ready", "summary": "Paging by id, with tests.", "head": "1111111111111111111111111111111111111111", "at": "2026-12-12T03:41:06.500Z",
        "report": { "report_id": "01a254bc-f780-7601-8601-5eed00000601", "bytes": 9120, "sha256": "2222222222222222222222222222222222222222222222222222222222222222", "kept": true } },
      "generations": [ { "terminal_id": "01a254bc-f780-7402-8402-5eed00000402", "generation": 1, "client": "codex", "model": "gpt-6.2-sol", "vendors": ["openai"],
        "started_at": "2026-12-12T02:58:00.000Z", "ended_at": null } ] } } ] } } },
  { "name": "merge.check response: the review is for an older commit, CI runs", "ref": "tasks.schema.json#/$defs/merge_check_response",
    "message": { "t": "res", "id": 44, "ok": true, "ev": 951, "result": { "check": { "task_id": "01a254bc-f780-7101-8101-5eed00000101",
      "head": "3333333333333333333333333333333333333333", "target": "main", "target_head": "4444444444444444444444444444444444444444", "ready": false, "at": "2026-12-12T04:02:00.000Z", "checks": [
      { "name": "head_is_tip", "state": "pass", "reason": null, "evidence": { "commits": ["3333333333333333333333333333333333333333"] } },
      { "name": "base_contained", "state": "pass", "reason": null, "evidence": { "commits": ["4444444444444444444444444444444444444444"] } },
      { "name": "worktree_clean", "state": "pass", "reason": null, "evidence": {} },
      { "name": "review_approved", "state": "fail", "reason": "stale", "evidence": { "receipt_ids": ["01a254bc-f780-7701-8701-5eed00000701"], "commits": ["1111111111111111111111111111111111111111"] } },
      { "name": "review_independent", "state": "pass", "reason": null, "evidence": { "receipt_ids": ["01a254bc-f780-7701-8701-5eed00000701"] } },
      { "name": "findings_settled", "state": "pass", "reason": null, "evidence": {} },
      { "name": "files_named", "state": "not_required", "reason": null, "evidence": {} },
      { "name": "ci_passed", "state": "pending", "reason": "running", "evidence": { "receipt_ids": ["01a254bc-f780-7801-8801-5eed00000801"] } },
      { "name": "no_attribution", "state": "pass", "reason": null, "evidence": {} } ] } } } },
  { "name": "merge.approve refused", "ref": "envelope.schema.json#/$defs/error_response_v1",
    "message": { "t": "res", "id": 45, "ok": false, "ev": 952, "error": { "code": "merge_refused", "message": "The merge check does not pass.", "retryable": false, "admitted": false, "details": { "checks": ["review_approved", "ci_passed"] } } } }
]
```

`tasks.invalid.json` has at least: `task.dispatch` with purpose `plan`; `task.return` without `summary`; `review.submit` with a finding without `trigger`; `event.wait` with no condition, with `wait_ms` 60,001, and with a `ci` condition without `head`; `mail.send` with a role address that has both `role_id` and `key`, with kind `notice`, and with 16,385 characters; a key `shop-12`, and one `SHOP-012`; a finding id `B0.1`; a merge check with eight items; a policy with mode `required` and no list; `agent.start` with `task.purpose` `plan`.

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
- Counted per model and per kind, for tasks whose last close falls into the period: `closed` (outcome `merged`), `known_first_review` (closed with at least one review receipt of kind `review`), `passed_first_review` (the first one approved), `sent_back` (the others), `reopened`, `regressions`, and `counted_tokens_per_task` over the tasks that have usage records, else null.
- Rating. The share `passed_first_review / known_first_review` is shown only from 10 closed tasks (`too_few` below) and when at least 80% of the closed tasks have a known first review (`low_coverage` below). Otherwise the view shows the counts. Models are ordered by that share only among those that show one, and the order is per kind, since a model that only got routine tasks would otherwise lead.

On the wire, on a connection with the feature: `UsageOutcomes` may be `UsageOutcomesAvailable`; `UsageModelRow` gains `tasks` (`UsageTaskMeasures`) and `task_kinds` (an array of `UsageTaskKindMeasures`, kinds without a task left out). The `kinds` by role key stay.

## 9. Commands and screens

### 9.1 Commands

Each command is one operation unless the table says otherwise. The program, `--json`, `--project`, `--op-id`, the output and the exit codes are control 2, and so is the rule for long text: `--text-file`, `--report` and `--body` take a file or `-`. A refused merge check or a stale head is a refusal of the operation, exit 1, and the names of the failing items are on standard error. A task is given by key; `<KEY>` may be left out by a role that holds exactly one `work` or `review`.

| Command | Operation |
| --- | --- |
| `ade task list [--mine] [--closed]`, `ade task show <KEY>`, `ade task events <KEY>`, `ade task report <id>` | `task.list`, `task.get`, `task.events`, `task.report` |
| `ade task create --title --kind [--body <file>] [--words <text> --said-at --source] [--parent <KEY>] [--key <KEY>]` | `task.create` |
| `ade task update <KEY> ...`, `ade task update <KEY> --head <commit>` | `task.update` |
| `ade task dispatch <KEY> --to <role> --for lead\|work\|review [--note]` | `task.dispatch` |
| `ade role start ... --task <KEY> --for work\|review` | control's command with `task`. `--brief` may then be left out (2.3), and `--for review` passes the set `reviewer` unless `--as` is given. |
| `ade task return <KEY> --ready\|--blocked\|--declined --summary [--head] [--report <file>]` | `task.return` |
| `ade task recall <KEY> --why`, `ade task close <KEY> --as <outcome> [--by <KEY>] [--note]`, `ade task reopen <KEY> --why [--regression]` | `task.recall`, `task.close`, `task.reopen` |
| `ade mail send [--to <role>\|owner] [--task <KEY>] [--question] [--reply <id>] [--wait <seconds>] --text-file <file\|->` | `mail.send`, then `event.wait` with `delivered` for `--wait`: exit 0 when delivered, 5 when still queued at the deadline, 1 when failed. Without `--to` the recipient is the dispatcher. |
| `ade mail inbox`, `ade mail ack <id>...` | `mail.inbox`, `mail.ack` |
| `ade event wait [--return <KEY>] [--verdict <KEY>] [--ci <commit>] [--closed <KEY>] [--no-mail] [--timeout <seconds>]` | `event.wait`, repeated (4.2). `--return` and `--verdict` stand for the task's open `work` or `review` assignment, else its last one. |
| `ade review submit <KEY> --approve\|--changes --head --findings <file> --report <file>` | `review.submit`; the findings file is a JSON array as in the args |
| `ade review resolve <KEY> <finding> --fixed <commit>\|--backlog <KEY>\|--dropped <why>`, `ade review verify-fix <KEY> --head --report <file>` | `review.resolve`, `review.verify_fix` |
| `ade merge check <KEY>`, `ade merge approve <KEY> --head`, `ade merge record <KEY> --commit` | `merge.check`, `merge.approve`, `merge.record` |

What they replace in our own team's work: the one-line sender to a standing role (`ade mail send --wait`), the report waiter (`ade event wait --return`), the closing command with its typed fields (`merge.record` and `ade task close`), and the pre-merge guard (`ade merge check` and `approve`).

### 9.2 Screens

The views exist on demo data and keep their layout. A core-backed `TeamSource` replaces the demo one when a core is connected. The demo types change only where the table says so.

| Place | What it shows | From |
| --- | --- | --- |
| «Задачи», the board | five steps with counts, the open tasks, then the closed ones. A row: key, title, holder, status, review round | `task.list`, `task.updated` |
| Task, «Путь задачи» and «Кто кому передал» | one line per dispatch, return, recall and new session | `TaskDetail.assignments`; `replace` from `session_changed` |
| Task, the request | new: the words as they were said with their dates, then the brief, folded on a phone | `words`, `body` |
| Task, «Переписка агентов» | the messages, each with its delivery state. A question to the owner has an answer field under it. | `mail.list`, `mail.updated`, `mail.send` |
| Task, «Ревью» | each round with the reviewer, its model's maker, the verdict, the findings with what became of them, and the report on tap. A receipt that does not cover the head is marked. | `reviews`, `task.report` |
| Task, «Проверки» | the required checks of the head with a link to the run, and why one does not count | `checks` |
| Task, «Слияние» | the nine items, the failing ones first; the approval; after the merge the commit and the method | `merge.check` when opened and on `task.updated`, `merge` |
| «Ждёт вас» | one row per open question, with the project, the task and the PM, next to the rows that exist. A tap opens the question. | `mail.list` with `to_owner` and `unanswered` |
| «Обзор», the row for the team | as today, with real numbers, at most eight open tasks | `task.list` |
| «Агенты», a role | its task beside the set and the starter of control 10, and «закончил, но не вернул задачу» after `worker_ended` | `TaskSummary.holder`, `worker_ended` |
| Project «Настройки», new part «Слияние» | the policy as plain choices: who reviews, how many rounds, which checks, the target branch | `task.policy.get`, `task.policy.set` |
| «Модели» | 8.2 in place of «Рейтинга пока нет» | `usage.models` |

The owner can answer, write to a role, close, reopen and recall a task, and change the policy. Tasks are created by the PM: the owner says in the PM's chat what is wanted, as today, so there is no form for it (O-5).

A notice to the owner's desktop or Telegram for a question uses core-ipc 4.9 with the reason `question` and the project and the agent's name. The text of the question is not in it.

New strings, in `ru.ts` and `en.ts`. The names are proposals for the card's screenshots:

| Where | Russian | English |
| --- | --- | --- |
| delivery `queued`, by `reach` | «ждёт паузы агента» (`nudge`), «прочтёт, когда проверит почту» (`on_read`), «агент остановлен, прочтёт после запуска» (`stopped`) | "waits for the agent's next pause", "read when the agent checks its mail", "agent stopped, read after the next start" |
| `delivered`, `acked`, `failed` | «доставлено», «прочитано», «не дошло» | "delivered", "read", "not delivered" |
| `worker_ended` | «закончил ход, но не вернул задачу» | "ended its turn without returning the task" |
| outcomes | «влита», «отменена», «заменена задачей {key}», «исход неизвестен» | "merged", "abandoned", "replaced by {key}", "outcome unknown" |
| a receipt that does not cover the head | «для старого коммита {commit}» | "for an older commit {commit}" |
| `lead_verification` | «последнюю правку проверил лид» | "the lead checked the last fix" |
| merged without an approval | «влито без проверки» | "merged without a check" |
| review items | «другой производитель модели», «все замечания закрыты», «основная ветка внутри» | "another model maker", "all findings settled", "contains the target branch" |

On a phone at 390 px a task opens as one list of folded parts (path, request, messages, review, checks, merge) with one line each, and the first part that needs attention is open.

## 10. Cards

Sizes are my estimate of the change, tests included. Every card adds tests, fixtures or browser specs, which are protected paths (AGENTS.md), so each card's task names the ones it changes. They are the team-work cards of the build plan's stage S3 other than the handover's, and the cards A3 (S3-T1 to S3-T3) and A4 (S3-T4, S3-T5) of the cutover plan.

Order: S3-T1 first. Then S3-T2 and S3-T4 in parallel; S3-T3 and S3-T5 after S3-T2. S3-T6 starts on demo data once S3-T1 has the types and finishes after S3-T5. S3-T7 comes after S3-T5. S3-T8, the commands, needs the `ade` program of control's card CT-3 and comes after S3-T5.

Control's cards (CT-1 to CT-8) can land before or after these. The tests give the core a `Caller` directly. Until CT-2 fills the caller in, no role can call as itself. Whichever of S3-T1 and CT-2 lands second puts the rows of 7.3 into the table that CT-2's test walks, and whichever of S3-T1 and CT-1 lands second takes the next schema version. A team can use the operations once CT-2, CT-3 and S3-T8 are in.

| # | Card | Size | Needs | Files | Acceptance |
| --- | --- | --- | --- | --- | --- |
| S3-T1 | Wire and store: the types of 7.6 without the `Usage…` ones, `tasks.schema.json`, the two events, `Feature::Tasks`, the `Caller` type, `agent.start`'s `task` member and its refusal without the feature, `TaskErrorCode` with its details, the examples of 7.7, the migration of 6.1, the row types, the policy with its defaults (5.6), `task.policy.get` and `task.policy.set`, `task.list`, `task.get`, `task.events`, `task.report`, `task.create` and `task.update` without `head`. Every other operation answers `unsupported`. | 1,400-1,800 | this contract | 7.8; `crates/ade-core/src/tasks/{mod,policy,record}.rs` | Every example validates and round-trips, and every invalid one is refused. The migration from a populated store of the version before it keeps every row. Store tests prove the three unique indexes by trying to break them. Without `tasks` the operations are `unknown_op`, and `agent.start` with `task` is refused with its pointer. Keys: the next number, a given number moving the counter, a used key refused, a key of a closed task still taken, two creations at once getting two numbers. The default prefix for `shop`, `2-go`, and a folder key of digits only. Policy defaults for a project with accounts of one maker and of two, with and without a GitHub `origin`; they stay after an account is added; a role's `task.policy.set` is `permission_denied` with `owner_only`. `words` cannot be changed or removed. `task.get` from a role for a task of another project and for an id that does not exist give the same `permission_denied`. |
| S3-T2 | The journal's operations: `task.dispatch`, `agent.start` with `task` and the first prompt (2.3), `task.return`, `task.recall`, `task.close`, `task.reopen`, `task.update` with `head`, `head_changed`, `session_changed`, `assignment_generations` with the vendors (5.1), `worker_ended` (2.4), step and status (2.5), the close record (2.6), removal of roles and projects, start-up (6.2), `RoleTask` for handover. The close is one function, which CT-8 extends. Notices are written as rows; their delivery is S3-T3's. `merge.record` closes through a function this card supplies. | 1,400-1,800 | S3-T1 | `crates/ade-core/src/tasks/{chain,returns,close,ended,vendors}.rs`, `tasks/vendors.json`; `pty/lifecycle/roles.rs` and `moves.rs` (a new generation's row), `handover/` (`RoleTask`), `notifications/agent.rs` (the quiet episode, shared) | A task goes PM, lead, worker, back to the lead, reviewer, back, worker again with `attempt` 2, with the expected journal rows, holder, step and status after each. Only the holder and the owner can dispatch, and a caller outside is refused with `owner_only`. A second `work` for a busy role is `role_busy`. `ready` with a commit that is not the tip, with a dirty worktree, with an untracked file, and with only ignored files or `.adehq/`: `stale_head`, `worktree_dirty` twice, accepted. A spawn that fails leaves the caller as holder and a `start_failed` row. Relaunch, move and handover keep the assignment and add a generation with the right `cause`. With the fake clients: confirmed idle plus five quiet minutes gives one `worker_ended`, activity clears it, a second stop gives a second; a Codex `notify` report and a silent Codex give `turn_report` and `quiet`; an exit, a recorded usage limit and an approval waiting five minutes give theirs; `agent.stop` by the owner, an open `event.wait` and a returned task give none; a core crash gives `exited` after the restart. Closing: `task_busy` with an open fix and with an open child, `withdraw` ends them, every derived field by a hand count, a field without evidence null and not 0, a typed value refused where a receipt exists, `regression` adding one to `rollback` at the next close, the 21st reopening refused. Vendors: each prefix, an alias, a name with a provider path, no model for each client, a Claude model on Antigravity as `anthropic`, a model changed inside the session adding its vendor. `RoleTask` returns a worker's task, and for a lead the newest open one with the count of the others. |
| S3-T3 | Mail and waiting: `mail.send`, `mail.inbox`, `mail.ack`, `mail.list`, delivery states and the lease, the nudge through the function of `terminal.send`, addressing rules, notices, the future-time rule (3.5) with its word lists, `event.wait`, `RoleMessages` for handover, and the notice of core-ipc 4.9 for a question to the owner. | 1,200-1,600 | S3-T2. `ci` conditions work once S3-T4 is in. The function that types the nudge is shared with CT-6: the first of the two to land writes it, with rest for Claude Code as confirmed idle gives it today. | `crates/ade-core/src/tasks/{mail,nudge,wait,clock_claims}.rs`, `handover/` (`RoleMessages`), `notifications/` | The states of 3.2 with a test clock: delivered to generation 1 and queued again when it ends; unconfirmed for ten minutes and queued again; failed after the third, with one notice to the sender and none about the notice. `reach` for each of its five values. The nudge: one for five messages, none within 60 s, none into a tab that is not at rest for each reason of control 7.1, each `nudge.result`, and nothing of a message in the typed line; a Qwen Code role is never typed into. Every pair of 3.1's address table, allowed and refused, and `dispatcher` after a dispatch by the owner. Every row of 3.5's table, every forward and past-event word in both languages, dates in the three forms, and the owner's text unchecked. Waiting: each condition already true answers at once, also after a restart of the core; each one that becomes true answers within a second; a second wait ends the first with `replaced`; an ordered stop answers a waiting call at once and is not delayed by it; a timeout at `wait_ms`; the 257th wait refused; a notice reported in `met` does not come again. A handover with two unread messages puts them into the pack and leaves them in the inbox. No test finds a message's text in the core's log. |
| S3-T4 | The CI receipt reader: check runs, jobs and runs of one commit through the `gh` runner of `ci.rs`, the choice of the deciding run, the conditions, `refused`, the three policy modes, polling for open heads and open `ci` waits, `TaskSummary.ci`, the `ci` condition, the notice of a final result. | 700-1,000 | S3-T1 | `crates/ade-core/src/ci.rs` (its runner shared, its behaviour unchanged), `crates/ade-core/src/tasks/ci_receipts.rs` | With recorded answers served by the fake `gh`: accepted for a push run of `full/x` on a hosted runner; each `refused` value from an answer that differs in that one point; a failed re-run newer than a success is `failed`; a newer pull request run is passed over, and a newer manual run refuses with `event`; a queued run is `running`; no run is `missing`; two pages are read; an unreadable answer changes nothing and the third in a row gives `unavailable`. The fixtures of `scripts/merge-guard.fixture.mjs` give the same verdict in both, except the runner's name without a number (5.7). Mode `all` with a skipped, a neutral and a failed run. A final head is not read again, except by `merge.check`. `project.ci` answers as before. The token is in no log and no receipt. |
| S3-T5 | Reviews and merging: the checks at a review's dispatch, `review.submit`, `review.resolve`, `review.verify_fix`, `files`, `merge.check` with the nine items, coverage over merge commits, `merge.approve`, `merge.record` with its methods, closing as `merged`. | 1,200-1,600 | S3-T2, S3-T4 | `crates/ade-core/src/tasks/{reviews,merge}.rs`, `crates/ade-core/src/git/` (read helpers) | On real repositories in a temporary folder: each item alone failing with each of its reasons. A review of commit 1 does not count for commit 2, but counts after a clean merge of the target branch and after an empty commit; a merge commit with one extra changed line, and a rebase, need a new review. Independence: the same role, the same maker by another client, an unknown maker, a handover from Claude to Codex in mid-task leaving neither as reviewer, and `role` with one maker. The round limit: the fourth review refused, `verify_fix` refused before the limit and with an open finding and accepted after it, one more round after `task.update` by the PM and refused for the lead. Merge by `ff`, `merge` and `squash` recorded with the right method; a conflict resolved in the merge commit refused, then recorded as `other`; a target that moved after the approval recorded with `behind`; a merge without approval recorded with `approved_by` null; a commit that is only local refused with `not_on_target`. A task with only a report: reviewed, then closed as `merged` with method `none`. `merge.check` twice without a change gives the same items. For five merges of this repository the result equals `scripts/merge-guard.mjs` (the card's report lists them). |
| S3-T6 | Screens: the core-backed `TeamSource`, everything of 9.2 except «Модели», the strings in both languages, demo and worst-case data for the new parts. | 1,300-1,700 | S3-T1 for the types; S3-T2, S3-T3, S3-T5 to finish | `ui/src/team/`, `ui/src/overview/WaitingCard.tsx`, the settings tab, `ui/src/i18n/{ru,en}.ts` | Screenshots at 390 × 844 and 1440 × 900 in Chromium and WebKit of the board, a task in each status, each delivery state, a stale review, each failing merge item, a merge without approval, a closed task of each outcome, the question in «Ждёт вас» with its answer field, the policy. The worst case: 300 tasks, a title of 200 characters, 20 review rounds, 100 messages, a finding of 4,000 characters; nothing runs out of its cell, and the board's first screen on a phone needs no sideways scroll. A browser spec on the sandbox project with the fake agents runs a task from the PM to the merge and sees each step appear without a reload, answers a question and sees it leave «Ждёт вас», and reloads in the middle. With a core and no tasks the empty text shows, never demo data. Every control is reachable by keyboard with a visible focus. |
| S3-T7 | «Модели»: `task_usage` in the usage batch, credit, sample and rating (8.1, 8.2), the `Usage…` types, the view with its rating and its counts, and the amendment of usage 4.3 to 4.5. | 600-900 | S3-T2, S3-T5; S4-L1 and S4-L3 | `crates/ade-core/src/store/claude.rs` and `store/usage.rs`, `crates/ade-core/src/usage/`, `ui/src/` (the view) | A hand count over a seeded store: tokens before the first assignment count for none, those after a return for the returned task, a second task's for the second; the sums per assignment add up to the role's buckets from its first assignment on; a replayed batch adds nothing. Credit at 89% and 90%, by launch models without usage, `mixed` and `unattributed`. The rating at 9 and 10 tasks and at 79% and 80% coverage. A reopened task counts by its last close. Without the feature `usage.models` answers byte for byte as before. |
| S3-T8 | Commands: every row of 9.1 in the `ade` program, `--task` and `--for` on `ade role start`, the repeated wait with its new connection after a restart. | 600-900 | S3-T2, S3-T3, S3-T5; CT-3, and CT-5 for `role start` | `crates/ade-core/src/cli/{tasks,mail,events,reviews,merge}.rs` (new), `cli/roles.rs` | Against a real core process: each command's operation, its output with and without `--json`, and its exit code for done, refused, not allowed, unconfirmed and no core; `event wait` prints `deadline` and exits 0. `<KEY>` left out by a worker means its task, and by a lead is a usage error. A report over 256 KiB, a findings file that is no JSON and a missing file are usage errors, and nothing is sent. A wait of 20 s survives a restart of the core in between and reports a return that happened during it. A task runs from creation to merge with commands alone, each typed in the tab of the role it belongs to. |

After S3-T8 the rehearsal of the cutover plan (its card C2) can run: one task from PM to merge on the sandbox project with the fake clients, through the commands.

## 11. Risks and open items

| # | Risk | What happens and what ADE does |
| --- | --- | --- |
| R1 | An agent forgets `ade task return`. | `worker_ended` reaches the dispatcher after five minutes (2.4). The first prompt and the notice name the command. |
| R2 | An agent on a client that never shows rest does not read its mail. | The sender sees `queued` with `on_read`, not a false "sent". Standing roles on such a client keep a wait open (3.3). |
| R3 | The nudge starts a turn and costs tokens. | One line per pause for everything queued, at most one a minute. Typing the message itself costs the same turn. |
| R4 | The future-time rule refuses a sentence that is true. | The agent gets the time and the reason and rewords it; the lists are data with a test per word. A refusal costs one call. |
| R5 | GitHub changes a field of its answers or limits the requests. | The receipt reads `unavailable` and nothing merges by mistake. `scripts/merge-guard.mjs` stays in the repository until S3-T5's comparison has passed. |
| R6 | A new model name matches no prefix. | Its vendor is `unknown`, and a review that depends on it is refused with that reason until the table gets an entry. The owner can set `independence` to `role` for the time being. |
| R7 | A role calls as the owner until CT-2 lands. | The operations work for the window and for tests. The team does not move before that card (section 10). |
| R10 | The removal at the close takes a worker somebody still wanted to ask. | Its session, dialogue and worktree stay (control 8), the report is in the task, and `ade role keep` prevents it. |
| R8 | Reports make the store grow. | About 120 MB in 90 days at our team's pace, from 387 files with 5.2 MB in four days; deleted after that (6.3). My estimate. |
| R9 | The lead merges, and nobody records it. | The task stays at the step `merge` with an approval; `merge.check` then says `nothing_to_merge` and the UI offers to record it. |

| # | Open item | Recommendation |
| --- | --- | --- |
| O-1 | Rest for Qwen Code and Antigravity CLI, which would let the core nudge them. | An adapter card when their clients offer evidence. Nothing here changes then. |
| O-2 | Two reviewers at the same time for one commit. | Not in these cards: one after the other works, and each has its receipt. It needs a second open assignment on one level. |
| O-3 | A list of the paths a task may change, with a size budget, checked at the merge. | Not in these cards. If it is wanted, a `scope` field on the task and a tenth item. |
| O-4 | A gate that does not run on GitHub: another host, or a local command. | Not in these cards. Such a project uses CI mode `none`, and the merge check says `not_required`. A local runner would be a second source for `TaskCiReceipt`. |
| O-5 | A form with which the owner creates a task without the PM. | Not in these cards. `task.create` already allows it. |
| O-6 | Two roles that removing finished workers (control 8, CT-8) should keep. First, a standing role with the set `worker` that the owner started, such as design: closing its task would remove it. Second, with `role.reap` without `role_ids`, the author of a task that is still open: a review takes 70 minutes, the author counts as quiet, and the fix goes to an agent that knows nothing of the change. | CT-8 leaves out roles whose `started_by` is the owner. `role.reap` without `role_ids` keeps a role whose last `work` assignment belongs to an open task, with a reason `task_open`. Both need only the tables of 6.1 and control 9. |
| O-8 | Removing the worktree of a merged task by itself. | Not in these cards. The lead runs `ade role reap --remove-worktree`, whose checks keep unsaved work. |
| O-7 | Messages and tasks between installations, for teams of several people. | Later. `origin` is in the record, so old messages will not need one. |

## 12. Sources read on 2026-12-12

All on main as of 2026-12-12 unless noted.

- ADE contracts: `docs/contracts/core-ipc.md` 1.5, 1.6, 2.4, 2.6 to 2.10, 3.1 to 3.4, 4.1, 4.2, 4.9, 5.4, 6.4, 6.6, 7.1 to 7.4, 13, 16, 17; `docs/contracts/adapters.md` 1, 3, 5.3, 6.1 to 6.3, 7, 8, 9, 10; `docs/contracts/handover.md` 2.1, 2.5, 3.1, 6; `docs/contracts/usage.md` 4, 5, 7; `docs/contracts/projects.md` 1, 5; `docs/product.md`, "The project", "Team work", "What adehq takes over". `docs/contracts/control.md` (ADE-138), as drafted on its own branch that morning, not yet on main.
- Schemas: `contracts/core-ipc/common.schema.json` (`Principal`, `Scope`, `CommitId`, `AdapterRole`, `AdapterBinding`, `adapter_start_args`, `AdapterErrorCode`, `ErrorV1`, `DetailsByCode`, `UsageOutcomes`, `UsageModelRow`), `usage.schema.json`.
- Code: `crates/ade-core/src/ci.rs`, `crates/ade-core/src/wire/telemetry.rs`, `crates/ade-core/src/store/schema-v8.sql` and `store/database.rs` (version 8), `crates/ade-core/src/notifications/agent.rs`, `ui/src/team/team-source.ts`, `ui/src/team/project-team.ts`, `ui/src/i18n/ru.ts` (the team strings), `ui/src/ipc/generate-wire.mjs`.
- Scripts: `scripts/merge-guard.mjs`, `scripts/ci/full-gate.mjs`.
- GitHub: [REST, check runs](https://docs.github.com/en/rest/checks/runs), [REST, workflow jobs](https://docs.github.com/en/rest/actions/workflow-jobs).
- The team's own inventory and cutover plan (task ADE-124), its build plan (task ADE-1b: "Task handoffs and messages", the S3 and S12 rows), its review rules, and the behaviour of the sender, the waiter, the closing command and the pre-merge guard it uses today.
