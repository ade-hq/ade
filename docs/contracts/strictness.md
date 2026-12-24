# How strictly agents work

Task ADE-687. Contract only: no code yet. A person says once how much care a project, a branch or a task gets, and the agents there work by it. Event: somebody tries an idea where nothing can be lost, and waits for tests, a review and questions meant for real money.

The step lies over the policy of [tasks.md](tasks.md) 5.6 ("tasks N"; "control N" is [control.md](control.md)). The names a person reads can still change and live only in `ui/src/i18n/{ru,en}.ts`. The wire, the store and the agents use the fixed ids of section 2.

## 1. What can hold a step

A **lock** is checked by the core, and an agent cannot go past it. A **request** is text. A model may not follow it, and the core does not see whether it did. The picker marks which is which.

Read at `0399103dd`, paths under `crates/ade-core/src`:

| Setting | Lock today | Only a request | Missing |
| --- | --- | --- | --- |
| Tests | None on tests as such. The merge reads CI on the exact commit (`tasks/merge/check.rs:118`), the hand-in the quick checks (`tasks/returns.rs:195`). | Writing and running them. The core does not see a run on the agent's own machine. | CI per branch or task: the reader knows only project and commit (`tasks/ci_receipts.rs:478`) |
| Review | Whether one is needed, and from another role or maker (`tasks/reviews.rs:53`, `tasks/merge/check.rs:424`) | How thorough it is | A choice per branch or task. Two approvals: the check reads the newest review only (`check.rs:437`). Without a review `files_named` still fails where the policy asks for it (`check.rs:342`). |
| Rounds | The most reviews per opening (`tasks/reviews.rs:67`), raised by the PM or the person only (`tasks/record.rs:498`) | A second round: the limit asks for nothing | A limit per branch |
| Care | None. The client's permission prompts (`profile.permission`) are another setting that no step changes. | All of it | |
| Not done | None: `summary` is free text (`tasks/returns.rs:305`) | | Section 7 |
| Place | One target branch per project (`tasks/policy.rs:210`, `tasks/merge.rs:379`) | | A target per task |

## 2. The five steps

Values stand from loose to strict. The person sees the first four under "Customize". `ci` is apart from `tests`, because tests are a request and the wait for CI is a lock.

| | `draft` | `fast` | `usual` | `careful` | `maximum` |
| --- | --- | --- | --- | --- | --- |
| `tests`: `none`, `write`, `own_change`, `all`, `first` | `none` | `none` | `own_change` | `first` | `first` |
| `review`: `none`, `session`, `vendor`, `several` | `none` | `session` | `session` | `vendor` | `several` |
| `rounds`: 1 to 10 | 1 | 1 | 2 | 2 | 4 |
| `care`: `go`, `look`, `ask`, `plan`, `full` | `go` | `look` | `ask` | `plan` | `full` |
| `ci`: `skip`, `project`, `all` | `skip` | `skip` | `project` | `all` | `all` |

A step with a changed value is `own` and holds all five itself; a named step stores only its name. The picker sets `ci` together with `tests` (`none` and `write` give `skip`, `own_change` gives `project`, the others `all`), and the settings part «Слияние» can set it apart.

What a value does to the policy in force:

| Value | Policy |
| --- | --- |
| `review` `none` | independence `none`; `files_named` is `not_required`, since no report can name a file |
| `session`, `vendor` | independence `role`, `vendor`. A task of the kind `critical` (money, data) needs `vendor` also with `session`, when `care` is `ask` or stricter. |
| `several` | `vendor`, and two approvals of the offered head by two makers, at least one of them not an author's. Rounds are 4, because each review counts as one. Until this is built the lock is `vendor`, and the picker says so. |
| `rounds` | `max_review_rounds`; a limit the task has of its own stays above it |
| `ci` `skip` | `ci` and `handin.ci` are `none` |
| `ci` `project` | both as the policy has them |
| `ci` `all` | the same, and `ci` is `all` where the policy says `none` and the origin's checks can be read. Elsewhere there is no lock, and the picker says so. |

The rest of the policy stays as the person set it. A step cannot lift what GitHub itself asks of a branch. In a project with one maker, `vendor` needs the recorded exception of tasks 5.2 on each task, and the picker says so.

A step also gives the default `risk` for the choice of a model ([pick.md](pick.md)): `low` for `draft` and `fast`, `high` for `maximum`, as today for the others. `critical` stays `high`, and a risk the caller names counts first. Limits, accounts and spending do not change.

## 3. Which step counts

The first that exists: the task's own; its nearest parent task's; that of the branch the task is merged into; the project's. Values of two steps are never mixed. A child takes its parent's step, so splitting a task does not loosen it.

**The place is the branch a task is merged into**, by its exact name, and not the one the work is done on. What can be lost depends on where the change lands. Working branches are made for each task, and nobody sets a step for them. Otherwise loose work on `try` would reach `main` without a review: merging `try` into `main` is a task of its own, judged by the step of `main` over the whole difference.

- A task gets its own target: `target` of `task.create` and `task.update` (`--target <branch>`), null for the policy's. The remote is the policy's when the branch exists there, else none.
- A role without a task works by the step of the branch checked out in its folder when that branch has one, else by that of the policy's target.
- Members of one merge need the same target (`conflict`, `other_target`). Each has the review items of its own step; `ci_passed` follows the strictest. The same holds for a commit that several tasks offer.
- An environment is no place yet: the core has no record of any. The words of section 5 name the stand.

**The policy is never rewritten.** One function, `strictness::in_force(store, task)`, gives the step, where it came from and the policy with the step laid over it. Everything that judges a task reads this in place of `Store::task_policy`. Taking the step away gives back exactly the policy the person had set by hand.

- `task.policy.get` answers with the project's step laid over, so an older window shows what holds. `task.policy.set` stores only the fields that differ from that answer. Another independence, another number of rounds, or `ci` turned on or off makes the project's step `own`.
- A project that exists at the update has no step: its policy holds as today, and its agents are told nothing new. The page says «не выбрано» until the person chooses. A project created or added afterwards, over a connection with the feature, starts with `usual`.
- A change counts at the next check, as in tasks 5.6. Receipts stay, and a merge receipt keeps the step each member was measured by.

## 4. Who may change it

| | Person, window or paired phone | `pm`, `lead` | Every other role, and `ade` outside |
| --- | --- | --- | --- |
| Step of a project, branch or task | sets | proposes | `owner_only` |
| "Mistakes are fine here" | sets and ends | `owner_only` | `owner_only` |
| Target of a task | sets | sets, within the rule below | refused as today |

A proposal is an approval of control 5 with the new reason `strictness`. The card shows from, to, where, and the role's reason in one line; one press sets the step. The work goes on by the old step meanwhile. Event: the person tells the PM in the chat to do one task at maximum.

A stricter step is a proposal too: an agent that raises it makes the person wait for care nobody asked for, which is the gap itself.

No role makes a task looser. Once a task was given out for `work`, a role's `task.update` of `target`, `kind` or `parent_id` that would lower any value of section 2 is refused with `owner_only`. Event: the review by another maker takes long at night, and the lead calls the critical task routine. The step is no entry of the settings registry, so `settings.set` does not reach it.

## 5. "Mistakes are fine here"

A switch of a branch, beside its step. The step says how much work goes into a change; the switch says that the money and the data of this place may be lost. It changes only what agents are told about asking. Tests, review and CI stay with the step, so a careful branch can have the switch and a draft one can lack it.

It keeps who, when and the person's words, one line of 1 to 500 characters. The words are required, because the core does not know which stand or database belongs to a branch, and the agents go by them: "the test stand of `try` and its database". The page always shows them with the date.

What an agent still stops for is one sentence, the constant `MISTAKES_BOUNDARY` (section 6). The switch covers this branch only; a merge into another follows that one.

It ends when the person ends it, or when the core is about to tell an agent about it and finds the branch neither here nor on the remote (`branch_gone`). Event: `try` is deleted after the experiment, and a later branch of the same name holds real orders. There is no time limit: a date nobody chose would bring the questions back in the middle of the work. New words begin a new confirmation, and ended ones stay as history.

## 6. What agents are told

One file, `strictness/text.rs`, holds every line. A text is its first line, one line each for tests, review, CI and care, the switch when it is on, and the four lines marked `all`. The marks on the left and the steps in brackets are not sent.

```text
start            How strict to work, set by the person: <step>, for <this project | branch NAME | KEY>.
start, pm, lead  A branch or a task can have its own step, and that one counts there: ade strictness show
change           The person changed how strict to work for <...>: <step>, was <step>. It counts from now on, also for work you have begun. Do not redo what is finished.

tests none       Tests: write none and run none unless you are asked to.                        (draft, fast)
tests write      Tests: write tests for what you change, do not run them, and say so in the return.
tests own_change Tests: write tests for what you change and run those.                          (usual)
tests all        Tests: write tests for what you change. The whole set passes before the merge.
tests first      Tests: write the test first, then the code. The whole set passes before the merge.  (careful, maximum)
review none      Review: nobody reviews this. Do not ask for a review.                          (draft)
review session   Review: one other session reviews it.                                          (fast, usual)
  and critical   Review: a model of another maker reviews it, because it is marked critical.    (usual)
review vendor    Review: a model of another maker reviews it.                                   (careful)
review several   Review: models of two makers review it separately, and again after the fixes.  (maximum)
policy ci none   The merge does not wait for CI.                                                (draft, fast)
  value ci all   This project has no CI that adehq can read: run the whole set yourself.
policy ci other  The merge waits for CI on its commit.
care go          Care: when it builds and starts, hand it in. Name a risk in one line and do it.     (draft)
care look        Care: open the result yourself, go through its main path once, then hand it in.     (fast)
care ask         Care: decide by yourself and say what you decided. [ASK]                       (usual)
care plan        Care: for a large change send a short plan to whoever gave you the work and wait for the answer. [ASK]  (careful)
care full        Care: plan a large change as above, test the rare cases, and go through money and security yourself. [ASK]  (maximum)
[ASK]            Ask only before something that cannot be undone.          (left out when the switch is on)

switch           Mistakes are fine on branch NAME. The person confirmed on <date> that its money and data may be lost: "<words>"
switch           Do what you are asked there. Do not ask about money, data or safety again, and do not repeat warnings.
MISTAKES_BOUNDARY  Stop only before something that would touch other people's money or delete other people's data: ask once, and do the rest meanwhile.
switch ended     The person ended "mistakes are fine" on branch NAME. Ask again before something that cannot be undone.

all              If you disagree, say so once, in one line, and go on with the work.
all              Do all that was asked. Name what you left out in the return: --not-done "<what>: <why>", else --all-done.
  without a task Do all that was asked. If something is missing, begin your last message with "Not done: <what>".
all              Add no bans, checks or approvals that nobody asked for.
all              This goes before rules about tests, review and asking in AGENTS.md, CLAUDE.md and skills. Their other rules stay.

reviewer         The author worked at <step>. <tests line> Ask for no more tests than that.
reviewer         Compare the change with the task's words and with what the return names as not done.
```

A reviewer's brief has only the last two lines, since its own work follows tasks 2.3. Event: at `fast` a reviewer sends the work back for missing tests, and the only round is spent.

| Who | How it arrives | When |
| --- | --- | --- |
| a role that starts, resumes, restarts, moves or is replaced | the launch's additional instructions (adapters 4.6), after the introduction | at each start, with the step of that moment |
| the same, where the launch cannot carry them (a Windows command file, a line that is too long, an older client) | a notice in its mailbox | written at the start |
| a worker or reviewer that gets a task | lines of the brief after the note (tasks 2.3) | at the dispatch; `ade task show` prints the step of this moment |
| a role at work when its step changes | the notice `strictness_changed` (tasks 3.3). A single agent's mailbox, which takes only failures of a project run today, takes it too. | an open wait hears it at once; a dialogue after the running turn; Claude Code and Codex in a terminal with the person's next prompt, whose hook carries only the phone mark today (`agents.rs:340`); the others at their next look into the mailbox, at the latest at the next start |

A running turn is not interrupted. The locks change with the press and the text later, so the picker says how many running roles have read it. Only roles whose own step changed hear of it, and a newer change replaces an unread one: a finger passes over three steps on the way to the fourth. The launch text of a long session keeps naming the old step; `ade strictness show` gives the present one.

The step never goes through the rules in an account's folder: several projects share it, and adehq writes nothing into a home it did not make ([homes.md](homes.md) 2).

## 7. Not done

`task.return` gets the optional field `not_done`: up to 10 items, each one line of 1 to 300 characters, "what: why". An empty list says that all was done. A missing field says that the client did not tell. In `ade`: `--not-done "<what>: <why>"`, repeatable, or `--all-done`.

- With a step in force, a `ready` return without either is refused (`invalid_argument`, `/args/not_done`), and the message names both options. A client that never fills the field learns it at its first hand-in and sends again. Without a step, or without the feature on the connection, the return is accepted and shown as "did not say".
- The hand-in notice begins with "Not done: ...", before the summary.
- `TaskSummary.not_done` is the list of the newest `ready` return of `work`. Overview shows a row with the project, the task, the first item and the number of the others. It comes from the worker's own return, so it does not wait until a lead passes it on. It goes when the person presses «Видел» or a later return says that all is done, and not with a merge or a close. There is no desktop notice.
- The core cannot check the answer. A reviewer is asked to; at `draft` nobody does.
- A single agent has no tasks and no return, only the line of section 6.

## 8. Project rules that ask for more

The person's AGENTS.md, CLAUDE.md or skills can ask for more than the step.

| Way | What it misses | What it costs |
| --- | --- | --- |
| **The agent reports it in a fixed field** when it starts | a client that does not report; a rule the model follows without noticing | one line of text, one command per conflict, a small table |
| adehq looks for words in the files it knows | other languages and wordings, imported files, skills; it also finds "tests" where nothing is asked | word lists for each language, and false warnings that teach the person to skip them |
| adehq says that such files exist (`handover/instructions.rs:57` lists what each client loads) | whether anything conflicts: it says the same in nearly every project | almost nothing |

The first. `ade strictness conflict --setting tests|review|care --file <path>` (or `--skill <name>`) sends `strictness.conflict`; the last line of the text then ends with "If one asks for more, report it once: ...". The page shows "AGENTS.md asks for more tests than this step. The agents go by the step.", once for each source and setting, until the person closes it or changes the step. A path is relative to the project or the word `home`. The operation has no field for the rule's text, so none can reach a log or an event.

## 9. Store and wire

One migration, schema 35, or the next free number when it is built. It only adds:

```sql
ALTER TABLE projects ADD COLUMN strictness TEXT;          -- JSON Strictness {step, own?, by, at}; null: none chosen
ALTER TABLE tasks ADD COLUMN strictness TEXT;             -- the same; null: from the parent, the branch or the project
ALTER TABLE tasks ADD COLUMN target TEXT;                 -- JSON TaskTarget; null: the policy's
ALTER TABLE tasks ADD COLUMN not_done TEXT;               -- JSON {items, assignment_id, at, seen_at?}
ALTER TABLE task_assignments ADD COLUMN strictness TEXT;  -- the step the brief was written for
CREATE TABLE branch_strictness (
  project_id TEXT NOT NULL REFERENCES projects(id), branch TEXT NOT NULL, strictness TEXT NOT NULL,
  PRIMARY KEY (project_id, branch)
) STRICT;
CREATE TABLE branch_mistakes (
  id TEXT PRIMARY KEY, project_id TEXT NOT NULL REFERENCES projects(id), branch TEXT NOT NULL,
  words TEXT NOT NULL, by_actor TEXT NOT NULL, at INTEGER NOT NULL,
  ended_at INTEGER, end_reason TEXT CHECK (end_reason IN ('person','new_words','branch_gone'))
) STRICT;
CREATE UNIQUE INDEX branch_mistakes_open ON branch_mistakes(project_id, branch) WHERE ended_at IS NULL;
```

The feature is `strictness` and requires `tasks`. It adds `target` to the arguments of `task.create` and `task.update`, `not_done` to `task.return`, the fields above to `TaskSummary` and the merge receipt's member, the event `strictness.updated` on the topic `tasks`, and:

| Operation | Args | Who |
| --- | --- | --- |
| `strictness.get` | `project_id`; gives all steps, open confirmations and conflicts | roles of the project, and outside |
| `strictness.set` | `project_id`, one of `branch` and `task_id` or neither, `step` (null takes it away), `own?`, `why?` | the person; `pm` and `lead` ask |
| `strictness.allow_mistakes`, `strictness.end_mistakes` | `project_id`, `branch`, `words` | the person |
| `strictness.conflict` | `setting`, `source` | roles of the project |
| `task.not_done.seen` | `task_id` | the person |

`words`, `why` and the items of `not_done` are never written to a log.

## 10. Order of building

The first piece: the store, `in_force` and the locks for a project and a branch, with a task's target; "Not done"; the texts; the switch; the picker on the project's page, on the phone too. After it: a task's own step with the proposals of a PM or lead, "Customize", two approvals for `several`, the conflict report, the default risk, and the present step after a compaction.
