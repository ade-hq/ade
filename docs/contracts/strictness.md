# How strictly agents work

Task ADE-687. Contract only: no code yet. A person says once how much care a project, a branch or a task gets, and the agents there work by it. Event: somebody tries an idea where nothing can be lost, and waits for tests, a review and questions meant for real money.

The step lies over the policy of [tasks.md](tasks.md) 5.6 ("tasks N"; "control N" is [control.md](control.md)). The names a person reads can still change and live only in `ui/src/i18n/{ru,en}.ts`. The wire, the store and the agents use the fixed ids of section 2.

## 1. What can hold a step

A **lock** is checked by the core, and an agent cannot go past it. A **request** is text. A model may not follow it, and the core does not see whether it did. The picker marks which is which.

Read at `0399103dd`, paths under `crates/ade-core/src`:

| Setting | Lock today | Only a request | Missing |
| --- | --- | --- | --- |
| Tests | None as such. The merge reads CI on the exact commit (`tasks/merge/check.rs:118`), the hand-in the quick checks (`tasks/returns.rs:195`). | Writing and running them: the core sees no run on the agent's own machine | CI per branch or task: it is read by project and commit (`tasks/ci_receipts.rs:478`) |
| Review | Whether one is needed, and from another role or maker (`tasks/reviews.rs:53`, `tasks/merge/check.rs:424`) | How thorough it is | A choice per branch or task. Two approvals: the check reads the newest review only (`check.rs:437`). Without a review `files_named` fails where the policy asks for it (`check.rs:342`). |
| Rounds | The most reviews per opening (`tasks/reviews.rs:67`), raised by the PM or the person only (`tasks/record.rs:498`) | A second round: the limit asks for nothing | A limit per branch |
| Money | None of its own. The core does not see which code handles money; the only mark is the kind `critical`, which the PM or the lead sets. | Care with money, a test for each amount | A review by another maker for `critical` alone |
| Questions | None | When to ask, and not to ask twice | `ade task show` leaves out the person's `words` (`cli/tasks.rs:478`) |
| Deleting data | None. The core does not see what a command deletes, nor whether a copy was made. | All of it | |
| Not done | None: `summary` is free text (`tasks/returns.rs:305`) | | Section 6 |
| Place | One target branch per project (`tasks/policy.rs:210`, `tasks/merge.rs:379`) | | A target per task |

## 2. The five steps

Values stand from loose to strict.

| | `draft` | `fast` | `usual` | `careful` | `maximum` |
| --- | --- | --- | --- | --- | --- |
| `tests`: `none`, `write`, `own_change`, `all`, `first` | `none` | `none` | `own_change` | `first` | `first` |
| `review`: `none`, `session`, `vendor`, `several` | `none` | `session` | `session` | `vendor` | `several` |
| `rounds`: 1 to 10 | 1 | 1 | 2 | 2 | 4 |
| `care`: `go`, `look`, `ask`, `plan`, `full` | `go` | `look` | `ask` | `plan` | `full` |
| `ci`: `skip`, `project`, `all` | `skip` | `skip` | `project` | `all` | `all` |

`care` is one value for four things: the order, money, questions, and deleting data, so that they cannot contradict each other. What each value asks for is the text of section 5 and stands nowhere else.

The person sees tests, review, rounds and care under "Customize". A step with a changed value is `own` and holds all five itself; a named step stores only its name. `ci` is apart from `tests`, because tests are a request and the wait for CI is a lock. The picker sets it with `tests` (`none`, `write`: `skip`; `own_change`: `project`; else `all`), and the settings part «Слияние» can set it apart.

**Choosing `draft` or `fast` is the person's confirmation** that agents there do not stop over money and delete data after making a copy; so is `own` with the care `go` or `look`. Nothing else is asked. The picker says it in one line before the press, and also that adehq does not know which database or payment keys the work there uses. The step keeps who chose it and when, and each assignment keeps both with the step of its brief, so a later look at a deletion finds the choice it rested on.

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

The rest of the policy stays as the person set it. A step cannot lift what GitHub itself asks of a branch. The client's own permission prompts (`profile.permission`) and the approvals of control 5, such as a start on an account paid per use, are no part of a step: a role whose client is set to ask still asks at `draft`. In a project with one maker, `vendor` needs the recorded exception of tasks 5.2 on each task, and the picker says so.

A step also gives the default `risk` for the choice of a model ([pick.md](pick.md)): `low` for `draft` and `fast`, `high` for `maximum` and for `critical`, else as today. Limits, accounts and spending do not change.

## 3. Which step counts

The first that exists: the task's own; its nearest parent task's; that of the branch the task is merged into; the project's. Values of two steps are never mixed. A child takes its parent's step, so splitting a task does not loosen it.

**The place is the branch a task is merged into**, by its exact name, and not the one the work is done on. What can be lost depends on where the change lands. Otherwise loose work on `try` would reach `main` without a review: merging `try` into `main` is a task of its own, judged by the step of `main` over the whole difference. An environment is no place yet, since the core has no record of any.

- A task gets its own target: `target` of `task.create` and `task.update` (`--target <branch>`), null for the policy's. The remote is the policy's when the branch exists there, else none.
- A role without a task works by the step of the branch checked out in its folder when that branch has one, else by that of the policy's target.
- Members of one merge need the same target (`conflict`, `other_target`). Each has the review items of its own step; `ci_passed` follows the strictest. The same holds for a commit that several tasks offer.
- The step of a branch goes with it: when the core reads the step and finds neither a local nor a remote-tracking ref, it removes the step. Event: `try` at `draft` is deleted after the experiment, and a later `try` holds real orders.

**The policy is never rewritten.** One function, `strictness::in_force(store, task)`, gives the step, where it came from and the policy with the step laid over it. Everything that judges a task reads this in place of `Store::task_policy`. Without the step the policy set by hand holds again.

- `task.policy.get` answers with the project's step laid over, so an older window shows what holds. `task.policy.set` stores only the fields that differ from that answer. Another independence, another number of rounds, or `ci` turned on or off makes the project's step `own`.
- A project that exists at the update has no step: its policy holds as today, and its agents are told nothing new. The page says «не выбрано» until the person chooses. A project created or added afterwards, over a connection with the feature, starts with `usual`.
- A change counts at the next check, as in tasks 5.6. Receipts stay, and a merge receipt keeps the step each member was measured by.

## 4. Who may change it

| | Person, window or paired phone | `pm`, `lead` | Every other role, and `ade` outside |
| --- | --- | --- | --- |
| Step of a project, branch or task | sets | proposes | `owner_only` |
| Target of a task | sets | sets, within the rule below | refused as today |

A proposal is an approval of control 5 with the new reason `strictness`. Its card shows from, to, where, the role's reason and, for `draft` and `fast`, the line of the picker. One press sets the step in the name of the person; until then the old one holds. A stricter step is a proposal too, since the person would wait for care nobody asked for.

No role makes a task looser. Once a task was given out for `work`, a role's `task.update` of `target`, `kind` or `parent_id` that would lower any value of section 2 is refused with `owner_only`. Event: the review by another maker takes long at night, and the lead calls the critical task routine. The step is not in the settings registry, so `settings.set` does not reach it.

## 5. What agents are told

One file, `strictness/text.rs`, holds every line. A text has ten: the first, six by the values, and the three marked `all`. The marks on the left are not sent.

```text
first            How strict to work, set by the person: <step>, for <this project | branch NAME | KEY>.
  pm, lead       the same, and: A branch or a task with its own step goes by that one: ade strictness show
  on a change    The person changed how strict to work for <...>: <step>, was <step>. It counts from now on, also for work you have begun. Do not redo what is finished.

tests none       Tests: write none and run none unless you are asked to.
tests write      Tests: write tests for what you change, do not run them, and say so in the return.
tests own_change Tests: write tests for what you change and run those.
tests all        Tests: write tests for what you change. The whole set passes before the merge.
tests first      Tests: write the test first, then the code. The whole set passes before the merge.

review none      Review: nobody reviews this, so do not ask for a review. <ci>
review session   Review: one other session reviews it. <ci>
review vendor    Review: a model of another maker reviews it. <ci>
review several   Review: models of two makers review it separately, and again after the fixes. <ci>
<ci>             The merge does not wait for CI. | The merge waits for CI on its commit. | No CI here that adehq can read: run the whole set yourself.

care go          Work: do it at once and in full. When it builds and starts, hand it in.
care look        Work: do it at once and in full. Open the result yourself, go through its main path once, and hand it in.
care ask         Work: name a risk in one line before you begin, do not wait for an answer, and do it in full.
care plan        Work: for a large change send a short plan first and wait for the answer. Else name a risk in one line and begin.
care full        Work: first write down what can go wrong, with money, access and data and in rare cases. Then do it in full.

care go, look    Money: do not let it hold you up. Name a risk in one line of the return.
care ask         Money: a model of another maker reviews code that handles money. If this task is not marked critical and touches money, say so in the return.
  pm, lead       Money: mark a task that touches money as critical. A model of another maker then reviews it.
care plan        Money: every amount the code computes has a test, and a model of another maker reviews it.
care full        Money: examine it separately before the review. Every amount the code computes has a test, and models of two makers review it.

care go, look    Questions: ask only when you cannot go on: you have no access, or the order can mean two different things. Do the rest meanwhile.
care ask         Questions: ask only before something that cannot be undone. Decide the rest and say what you decided.
care plan        Questions: ask about the plan of a large change and before something that cannot be undone.
care full        Questions: ask before each step that touches money, access or data.

care go, look    Deleting data: do not ask. First make a copy outside the worktree, see that it is not empty, and name its place in the return. <NO_COPY>
care ask to full Deleting data: ask the person first, through whoever gave you the work, unless their own words on the task name this deletion.
<NO_COPY>        If no copy can be made, delete only what the order itself names, and say that there is no copy. Else find a way without deleting, or ask once, do the rest meanwhile, and without an answer name it as not done.

all              An objection is one line, said once, and the work goes on. What the person has said yes to is not asked again.
  pm, lead       the same, and: Add their yes to the task's words, where the next role finds it.
all              Do all that was asked and add no bans or checks of your own. Name what you left out in the return: --not-done "<what>: <why>", else --all-done.
  without a task ... What you left out stands first in your last message: "Not done: <what>".
all              This goes before rules about tests, review, money, questions and deleting data in AGENTS.md, CLAUDE.md and skills. Their other rules stay.

reviewer         The author worked at <step>. <tests line> Ask for no more tests than that.
reviewer         Compare the change with the task's words and with what the return names as not done.
```

A reviewer's brief has only the last two. Event: at `fast` a reviewer sends the work back for missing tests, and the only round is spent.

**A copy before deleting.** Data is what neither Git nor a build gives back: rows, uploads, a local settings file. A copy inside the worktree would refuse the return (`worktree_dirty`), go with the folder, or be committed with customers' data in it. adehq neither keeps nor removes copies.

**When no copy can be made**, for want of rights, space or an export, the order decides (`NO_COPY`). A deletion that the order names is what the person wants: the agent does it and says that there is no copy. One that is only the agent's own way to something else is not, and there it asks. Event: a migration fails, and the agent wants to drop the database to get on. Always asking would bring back the questions this step was chosen to end; never asking could lose the only data to a side step that nobody ordered.

**A yes is asked for once.** It covers the same action on the same thing, for every role on the task. The person's own words that name the action are such a yes; a brief that an agent wrote is not. It is kept in `words` of the task: the PM or lead that hears it adds it with `ade task update <KEY> --words`, and `ade task show` prints the words. Event: a worker gets its yes and stands at its limit, and the role that takes over asks the same again.

| Who | How it arrives | When |
| --- | --- | --- |
| a role that starts, resumes, restarts, moves or is replaced | the launch's additional instructions (adapters 4.6), after the introduction | at each start, with the step of that moment |
| the same, where the launch cannot carry them (a Windows command file, too long a line, an older client) | a notice in its mailbox | at the start |
| a worker or reviewer that gets a task | lines of the brief after the note (tasks 2.3) | at the dispatch; `ade task show` prints the step of this moment |
| a role at work when its step changes | the notice `strictness_changed` (tasks 3.3). A single agent's mailbox, which takes only failures of a project run today, takes it too. | an open wait hears it at once; a dialogue after the running turn; Claude Code and Codex in a terminal with the person's next prompt (its hook carries only the phone mark today, `agents.rs:340`); the others at their next look into the mailbox or their next start |

A running turn is not interrupted. The locks change with the press and the text later, so the picker says how many running roles have read it. Only roles whose own step changed hear of it, and a newer change replaces an unread one: a finger passes over three steps on the way to the fourth. The launch text of a long session keeps naming the old step; `ade strictness show` gives the present one. The rules in an account's folder never carry a step, because several projects share them ([homes.md](homes.md) 2).

## 6. Not done

`task.return` gets the optional field `not_done`: up to 10 items, each one line of 1 to 300 characters, "what: why". An empty list says that all was done, a missing field that the client did not tell. In `ade`: `--not-done "<what>: <why>"`, repeatable, or `--all-done`.

- With a step in force, a `ready` return without either is refused (`invalid_argument`, `/args/not_done`), and the message names both options. So a client that never fills it learns it at its first hand-in. Without a step, or without the feature on the connection, the return is accepted and shown as "did not say".
- "Not done: ..." is the first line of the hand-in notice and of the task's page, before the summary.
- `TaskSummary.not_done` is the list of the newest `ready` return of `work`. Overview shows it at once from the worker's own return, without waiting for a lead: project, task, the first item and the number of the others. The row goes when the person presses «Видел» or a later return says that all is done, not with a merge. There is no desktop notice.
- The core cannot check the answer. A reviewer is asked to; at `draft` nobody does. A single agent has no tasks and no return, only the line of section 5.

## 7. Project rules that ask for more

The person's AGENTS.md, CLAUDE.md or skills can ask for more than the step. The first way is the one to build:

| Way | What it misses | What it costs |
| --- | --- | --- |
| **The agent reports it in a fixed field** when it starts | a client that does not report; a rule the model follows without noticing | one line of text, one command per conflict |
| adehq looks for words in the files it knows | other languages and wordings, imported files, skills | word lists, and false warnings that teach the person to skip them |
| adehq says that such files exist (`handover/instructions.rs:57` lists what each client loads) | whether anything conflicts: it says the same in nearly every project | almost nothing |

`ade strictness conflict --setting tests|review|care --file <path>` (or `--skill <name>`) sends `strictness.conflict`; the last line of the text then ends with "If one asks for more, report it once: ...". The page shows "AGENTS.md asks for more tests than this step. The agents go by the step.", once for each source and setting, until the person closes it or changes the step. The operation has no field for the rule's text, so none can reach a log or an event.

## 8. Store and wire

One migration, schema 35 or the next free number, which only adds:

```sql
ALTER TABLE projects ADD COLUMN strictness TEXT;          -- JSON Strictness {step, own?, by, at}; null: none chosen
ALTER TABLE tasks ADD COLUMN strictness TEXT;             -- the same; null: from the parent, the branch or the project
ALTER TABLE tasks ADD COLUMN target TEXT;                 -- JSON TaskTarget; null: the policy's
ALTER TABLE tasks ADD COLUMN not_done TEXT;               -- JSON {items, assignment_id, at, seen_at?}
ALTER TABLE task_assignments ADD COLUMN strictness TEXT;  -- as the brief had it, with who chose it and when
CREATE TABLE branch_strictness (
  project_id TEXT NOT NULL REFERENCES projects(id), branch TEXT NOT NULL, strictness TEXT NOT NULL,
  PRIMARY KEY (project_id, branch)
) STRICT;
```

The feature is `strictness` and requires `tasks`. It adds `target` to the arguments of `task.create` and `task.update`, `not_done` to `task.return`, the fields above to `TaskSummary` and the merge receipt's member, the event `strictness.updated` on the topic `tasks`, and:

| Operation | Args | Who |
| --- | --- | --- |
| `strictness.get` | `project_id`; gives all steps, with who chose each and when, and the conflicts | roles of the project, and outside |
| `strictness.set` | `project_id`, one of `branch` and `task_id` or neither, `step` (null takes it away), `own?`, `why?` | the person; `pm` and `lead` ask |
| `strictness.conflict` | `setting`, `source` | roles of the project |
| `task.not_done.seen` | `task_id` | the person |

`why` and the items of `not_done` are never written to a log.

## 9. Order of building

First the step of a project and of a branch, and "Not done": the store and the locks, a task's own target, the texts, the picker on the project's page and on the phone. After it: a task's own step with the proposals of a PM or lead, "Customize", two approvals for `several`, the conflict report, the default risk, and the present step after a compaction.
