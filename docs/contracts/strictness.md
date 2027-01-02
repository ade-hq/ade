# How strictly agents work

Task ADE-687. In the core: the steps, sections 2, 3, 4 and 8 (ADE-691); section 6 and the lines "at every step and without one" of section 5 (ADE-692). Not built yet: what these sections leave for later, the lines "with a step" of section 5, and the choice of a step in the window. A person says once how much care a project, a branch or a task gets, and the agents there work by it. Event: somebody tries an idea where nothing can be lost, and waits for tests, a review and questions meant for real money.

The step lies over the policy of [tasks.md](tasks.md) 5.6 ("tasks N"; "control N" is [control.md](control.md)). Names a person reads live only in `ui/src/i18n/{ru,en}.ts`. The wire, the store and the agents use the fixed ids of section 2.

## 1. What can hold a step

A **lock** is checked by the core. A **request** is text: a model may not follow it, and the core does not see whether it did. The picker marks which is which.

Read at `0399103dd`, the rows Questions and Not done after ADE-692; paths under `crates/ade-core/src`:

| Setting | Lock today | Only a request | Missing |
| --- | --- | --- | --- |
| Tests | CI alone: at the merge (`tasks/merge/check.rs:118`) and at the hand-in (`tasks/returns.rs:195`) | Writing and running them | CI per branch or task: it is read by project and commit (`tasks/ci_receipts.rs:478`) |
| Review | Whether one is needed, and from another role or maker (`tasks/reviews.rs:53`, `tasks/merge/check.rs:424`) | How thorough it is | A choice per branch or task. Two approvals: only the newest review is read (`check.rs:437`). Without a review `files_named` fails (`check.rs:342`). |
| Rounds | The most reviews per opening (`tasks/reviews.rs:67`) | A second round | A limit per branch |
| Money | None. The only mark is the kind `critical`, set by the PM or the lead. | Care with money, a test for each amount | Another maker's review for `critical` alone |
| Questions | None | When to ask, and not to ask twice | |
| Deleting data | None: the core sees neither a deletion nor a copy | All of it | |
| Not done | A `ready` return needs the answer (section 6) | Whether the answer is true | |
| Place | One target branch per project (`tasks/policy.rs:210`, `tasks/merge.rs:379`) | | A target per task |

## 2. The five steps

| | `draft` | `fast` | `usual` | `careful` | `maximum` |
| --- | --- | --- | --- | --- | --- |
| `tests`, loose to strict: `none`, `write`, `own_change`, `all`, `first` | `none` | `none` | `own_change` | `own_change` or `first` for critical | `first` |
| `review`: `none`, `session`, `vendor`, `several` | `none` | `session` | `session` | `vendor` | `vendor` |
| `rounds`: 1 to 10 | 1 | 1 | 2 or 4 for critical | 2 or 4 for critical | 4 |
| `care`: `go`, `look`, `ask`, `plan`, `full` | `go` | `look` | `ask` | `plan` | `plan` |
| `ci`: `skip`, `project`, `all` | `skip` | `skip` | `project` | `all` | `all` |

`care` is one value for four things: the order, money, questions, and deleting data, so that they cannot contradict each other. What it asks for is the text of section 5 and stands nowhere else. `maximum` uses `careful`'s critical rules for every task.

The person sees tests, review, rounds and care under "Customize", which comes later. A step with a changed value is `own` and holds all five itself; a named step stores only its name. `ci` is apart, because it is a lock and tests are a request; the settings part «Слияние» can set it alone.

**Choosing `draft` or `fast` is the person's confirmation** that this place may break and lose its data, and that agents there do what the person names without a question, money included; so is `own` with the care `go` or `look`. The picker says so in one line, and that adehq does not know which database or payment keys the work there uses. The step and each assignment keep who chose it and when, so a later look at a deletion finds the choice it rested on.

What a value does to the policy in force:

| Value | Policy |
| --- | --- |
| `review` `none` | independence `none`; `files_named` is `not_required`, since no report can name a file |
| `session`, `vendor` | independence `role`, `vendor`. With `session` and the care `ask` or stricter, a task of the kind `critical` (money, data) needs `vendor` too where the project has two makers. |
| `several` | Reserved. `strictness.set` refuses it with `unsupported` and `what: "two_reviews"`. |
| `rounds` | `max_review_rounds`; a limit the task has of its own stays above it |
| `ci` `skip` | `ci` and `handin.ci` are `none` |
| `ci` `project` | both as the policy has them |
| `ci` `all` | the same, and `ci` is `all` where the policy says `none` and the origin's checks can be read. Elsewhere there is no lock, and the picker says so. A repository on GitHub that has no checks adds none either; how the core tells is in [tasks.md](tasks.md) 5.3, and the merge check then says "This repository has no checks". |

The rest of the policy stays as the person set it. What GitHub asks of a branch, the client's own permission prompts (`profile.permission`) and the approvals of control 5 are no part of a step: a role whose client is set to ask still asks at `draft`. A step also gives the default `risk` for the choice of a model ([pick.md](pick.md)): `low` for `draft` and `fast`, `high` for `maximum` and for `critical`, else as today. Limits, accounts and spending do not change.

A saved named step uses the current preset. The core resolves critical-task values before comparing the branch and parent. Saved explicit values keep their meaning. An upgrade sends one strictness notice to each working role whose rules changed. A notice can cover several tasks.

A lower limit applies to new rounds. Admitted reviews and the other parts of their current round can finish. A reviewer submits a verdict under the independence terms of its admitted assignment. The merge uses the task's current independence policy for every approval. An independence refusal names the reviewer the task still needs. When the limit is reached, the owner can allow one further round for this task opening in its review panel. The owner can press it once and the planner can retry separately. See [tasks.md](tasks.md) 5.2.

### When a step cannot be chosen

**`maximum`** is available when the project has models from two makers. One reviewer from a different maker than the author reviews the task.

**Two makers.** A step with the review `vendor` or `several` needs models of two makers from the project's accounts. Else it stands in the picker with the reason and a way to add an account, and cannot be pressed. The core refuses it too, in `strictness.set` and in a `task.policy.set` that would make such a step: `conflict`, `reason: "one_maker"`, `makers`. Event: a person with two Claude subscriptions chooses `careful`, and no merge passes any more.

`strictness::makers(store, project)` counts them when the answer matters. It takes the live accounts that the project allows, or all when it names none, and the makers of the models each gives, never `unknown`:

| Account | Its makers |
| --- | --- |
| Claude Code; Codex | Anthropic; OpenAI |
| Antigravity | Google, and Anthropic when its last limits reading has the group "Claude and GPT models" (`pick/evaluate.rs:414`). One such account gives two. |
| Qwen Code | by the names of the models in the account's own settings, without those served from this computer |
| OpenCode 2, and every local model | none, except a model that the person named for reviews in this project and whose name tells the maker |

That choice is the rows of `projects.<id>.kinds.review` in the pick policy, which only the person writes. They have no form yet, only the policy's text in the settings and `ade pick policy replace`.

The count is stored nowhere, and an account counts whatever its limits or sign-in are now. After the choice the step is never lowered by itself:

- **The other maker's limit is used up.** The review waits for the reset. A role's exception for the same maker (tasks 5.2) asks the person first, by an approval of control 5 with the new reason `strictness`, and only after the core found no usable account. Before the yes nothing is recorded and no review starts. A start with `agent.start` puts this into the same question as the account and the new role; a dispatch that waits for the reviewer's running turn asks when its turn comes (control 5.2). The person's own exception asks nobody.
- **The other maker's account is removed, or the project no longer allows it.** Where the step asks for another maker by itself (`vendor`, `several`), the lock stays, so a review by the same maker is refused. `strictness.get` marks the step `one_maker`; the project's page and Overview say so and offer `usual` or another account.
- **`usual` with one maker** is always open: another session of the same model reviews money, and the step's description says so. For `usual` the makers are counted at each check, so this also holds when the second account goes while such a task is under way.

## 3. Which step counts

The first that exists: the task's own; its nearest parent task's; that of the branch the task is merged into; the project's. A child takes its parent's step, so splitting a task does not loosen it. It does not loosen another place either: a part that is merged into another branch than its parent takes the stricter of the parent's step and that branch's (or the project's), value by value. Event: a part of "copy the test server" at `draft` changes `main`. A place without a step counts with what the policy asks for, so a part of a draft does not reach `main` without its review. When both ask for the same, the step stays, so a `critical` part keeps its reviewer of another maker.

**The place is the branch a task is merged into**, by its exact name, and not the one the work is done on. Otherwise loose work on `try` would reach `main` without a review: merging `try` into `main` is a task of its own, judged by the step of `main` over the whole difference. An environment is no place yet, since the core has no record of any.

- A task gets its own target: `target` of `task.create` and `task.update` (`--target <branch>`), null for the parent task's, else the policy's. Event: the lead splits a task for `try` and names no target. The remote is the policy's when the branch exists there as last fetched, else none. Naming the policy's own branch gives the policy's target as it stands, without a look at Git. A branch that is nowhere is refused (`not_found`, `kind: "branch"`): a typing mistake would show only at the merge.
- A role without a task works by the step of the branch checked out in its folder when that branch has one, else by that of the policy's target. For a standing role that is `main`, also when it sets up a test server. So the PM makes such work a task with the server's branch as its target, by the PM's line in section 5. A server without a branch of its own has no step until a task can have one.
- Members of one merge need the same target (`conflict`, `other_target`, `targets`). Each has the review items of its own step; `ci_passed` follows the strictest. The same holds for a commit that several open tasks offer, also when only one of them is merged.
- The step of a branch goes with it. When the core lists the project's folders, as it does at every start, or answers `strictness.get`, and finds neither a local nor a remote-tracking ref, it removes the step and sends `strictness.updated`. `strictness.set` refuses such a branch (`not_found`, `kind: "branch"`). When the core itself deletes a branch and no remote-tracking ref of that name is left, the step goes at once. Event: `try` at `draft` is deleted after the experiment, and a later `try` holds real orders. A branch that the person deletes and makes again in a terminal between two reads keeps the step they gave to that name.

**A task's own step.** A saved task step governs its brief, planning, review policy and budget. Clearing it restores inheritance. A child with no step of its own inherits from its parent. When their targets differ, the field-by-field comparison above applies. A child with its own step uses that step and keeps the CI requirements of its destination. The effective step and its source are available on closed tasks as well.

**CI on the destination.** Merge readiness uses the task's CI requirement and the one the destination would have without a task or parent step. A task step that skips CI still has to satisfy the destination's CI requirement and required GitHub checks. CI reads, `merge.check` and `merge.approve` use the same requirement for the exact integration commit. Keep the requirements of all stack members and all open tasks offering that commit, and keep the rule for differing targets. Retargeting and merge approval resolve the requirements again. The hand-in keeps its own check rule. Who is told of a failed check goes by the same requirement: the author and the PM of a task at `draft` or `fast` hear of it where the destination requires that check, and hear nothing where it asks for none.

Changing a task's step keeps its review history, receipts and admitted review. The new round limit applies to the next round. An outstanding review still holds the merge under tasks 5.2. Merge approval uses the current independence policy and checks the receipt for the head being merged.

**The policy is never rewritten.** One function, `strictness::in_force(store, task)`, gives the step, where it came from and the policy with the step laid over it. Everything that judges a task reads this in place of `Store::task_policy`. Without the step the policy set by hand holds again.

- `task.policy.get` answers with the project's step laid over, so an older window shows what holds. `task.policy.set` stores only what differs from that answer: another independence, another number of rounds, and CI turned on or off altogether go to the project's step, which becomes `own` unless a named step has just these values; the rest goes to the policy. So the next answer is what was saved, and the policy set by hand is there again when the step is taken away. `ci: all` that only the step asks for is shown where the origin's checks can be read. The page saves all its choices at once, so an open part «Слияние» reads the policy anew on `strictness.updated`; else a new target would carry the old independence with it.
- A project that exists at the update has no step, and the page says «не выбрано» until the person chooses. A project created or added afterwards, over a connection with the feature, starts with `usual`, and `by` says `core`, since nobody chose it; one that adehq knew before keeps what it had.
- A change counts at the next check, as in tasks 5.6. Receipts stay, and a merge receipt keeps the step each member was measured by.

**Without a step the locks and the policy are as before the update.** These cases show it:

1. A filled store of schema 34 goes through 35 and 36: every old row is equal, the new columns are null, `branch_strictness` is empty.
2. `in_force` gives the stored policy field by field: for a policy set by hand, for the defaults with no, one and two makers, and for a project whose policy is first read after the update. So `defaults()` keeps counting by client.
3. The existing cases of merge check, reviews, returns and the same-maker exception pass without a change to their files.
4. The brief and the launch text are those recorded before the change with the shared lines of section 5 added, and name no step.
5. On a connection without the feature `not_done` a `ready` return passes without it. A lead's `same_maker` asks nobody, and `task.policy.set` stores the whole policy and makes no step.

## 4. Who may change it

| | Person, window or paired phone | `pm`, `lead` | Every other role, and `ade` outside |
| --- | --- | --- | --- |
| Step of a branch | sets | `pm` proposes, `lead`: `owner_only` | `owner_only` |
| Step of a project | sets | `owner_only` | `owner_only` |
| Step of an open task | sets or clears | project-scoped `pm` proposes, `lead`: `owner_only` | `owner_only` |
| Target of a task | sets | sets, within the rule below | refused as today |
| Review by the same maker, where the step asks for another | allows | asks | refused as today |

No agent sets a step. When the person says one in the chat, the PM sends `strictness.set` for the branch with their words in `why`. That is an approval too, with the same reason: its card shows the branch, from, to, the words and, for `draft` and `fast`, the line of the picker. Where the branch goes by the project's step, now or after a yes, it names that step, with the same line for `draft` and `fast` after a yes. One press sets the step in the person's name; until then the old one holds. The core sets it with the press and does not wait for the PM's command to come again, as other approvals do (control 5.2): the shell of an agent gives a command up after some minutes, and the person would believe in a step that nobody set. When the branch or the project got another step by then and the card no longer says what holds, the press sets nothing (`terms_changed`). A newer proposal for a branch takes the place of the one before. The same one again keeps its card while that says what holds, and else gets a new card, and the older one expires. A step that the branch already holds asks nobody, and takes away a proposal that still waits. A PM names a step and not values of its own.

For a task, the person uses `strictness.set` with its `task_id` to set a named step or clear it. The task must belong to the named project and be open. A project-scoped PM uses the same operation to propose a named step or a reset and supplies the person's words in `why`. The current step holds until the person approves.

The task approval shows the task, its destination, the current and proposed effective step and source, the checks that will still apply, and the person's words. Place the same lost-data line as in the task picker above a proposed effective `draft` or `fast`, including a reset that inherits one of them. The PM can propose only an available named step. An unavailable choice shows the reason and opens no approval. If the named step becomes unavailable while the card is open, show the reason and disable Yes. The card takes this from the makers in the page's own reading of `strictness.get`, which the page reads again as the project's accounts change; until that reading has come Yes is open. A reset is never closed this way, and the cards of a branch stay as they are. When the person presses Yes, the core resolves those terms and checks again that the task is open, the PM can propose in its project and any named step can still be chosen. A changed term expires the card with `approval_invalid`, `reason: "terms_changed"`, and writes no step. A newer proposal replaces the pending proposal for this task. An identical proposal can reuse its pending card while the terms still match. A request for the stored choice asks nobody. Clearing an explicit choice still changes the task when it would inherit the same named step.

A successful press writes the step in the person's name and marks the approval used. The same transaction stores the choice in the existing `tasks.strictness` field, who chose it and when, and the task journal row. The press writes no operation receipt: one card can stand for several commands with the same terms, so no single command is its own. The PM's repeat reads the result: the command that comes again, under the same operation id or a new one, finds the step held, answers with it and asks nobody, and that is when its receipt is written. A repeat cannot write the step twice. After commit, `task.updated` reports the changed task and `strictness.updated` tells readers to resolve inherited steps and refresh open merge checks.

**The picker** is the row "Strictness" of the project's Overview, in the window and on a paired phone, and shows only where the core has the feature `strictness`. The second press sets the step at once. Each step says in the list what it means, and the line on lost data stands over `draft` and `fast`, so it is read before the press. A step that cannot be chosen (section 2) stands there closed, with its reason. The opened row has the branches with a step of their own, who chose and when (`by` `core` is "every new project starts this way"), and who has not heard of a change (`unread`). A place that is `one_maker` says so in the closed row too, with `usual` and a new account as the two ways out; the step stays as the person set it. The Overview of all projects has one row for such a project among what waits for the person, with the same ways out, while the project has an open task or an agent at work. In a project with one agent nothing is reviewed or merged, so neither place says it. Both read `strictness.get` again when an account comes or goes, when the project's accounts change and when the limits of an Antigravity account begin or cease to name its Claude and GPT models, since no `strictness.updated` says that. Nothing says that the review models of the pick policy or the models in Qwen Code's own settings changed: those count at the next reading. Both also read again when `strictness.set` refuses a listed branch as gone (`not_found`, `kind: "branch"`): that reading takes the step away (section 3), and its line goes without a word. The refusal stands under the line only when the reading fails or still lists the branch. Event: the person removes the only account of the second maker, and tasks stand unmerged without a word on the page. A proposal of the PM stands open among what waits for the person, so that its line is read and one press answers it.

The task page shows the effective step and its source. Its picker offers the five named steps and inheritance. Place the lost-data line above `draft` and `fast`, using the same wording as the branch picker with the task as its scope. Disable any step the core cannot offer under section 2 and show the reason. Each step has one sentence derived from the settings for the task kind, with the review-round limit and whether CI is awaited. The page shows the destination line in ordinary text only when the destination adds checks. It names only the checks that apply. With both kinds on `main`, the line is “The main branch still needs its checks: CI and the ones GitHub requires.” / «Для ветки main всё равно нужны проверки: CI и обязательные на GitHub.» The task list shows the step name alone only for a task with its own saved step. Its hint gives the source.

The wire carries this in three fields, and each says something by its absence. `destination_checks` on a task holds the checks of its destination that the merge still waits for where the step of the task, or of a task above it, asks for none: `all` is every check of the commit and is shown as "CI", and `required` names the checks. Absent: the destination adds none, and no line is shown. `strictness_picker` on the task that `task.get` returns holds the destination and, for inheritance and for each of the five steps, the step that would count and its source, its values for the kind of the task, the round limit, the merge checks, those of them that the destination adds, and `unavailable` with the reason where the project cannot hold the step now. Absent: the task is closed and has no picker. `task` in the `strictness` terms of an approval holds the id and key of the task, the source of the effective step now and after a yes, the merge checks after a yes and those of them that the destination adds. Absent: the proposed step is a branch's.

No role makes a task looser. Once a task, or one below it, was given out for `work`, a role's `task.update` of `target`, `kind` or `parent_id` that would lower any value of section 2 is refused with `owner_only`. Event: the review by another maker takes long at night, and the lead calls the critical task routine.

## 5. What agents are told

One file, `strictness/text.rs`, holds every line. The marks on the left are not sent.

**At every step and without one**, since an order is lost on its way from role to role in every project:

```text
all          Do all that was asked, in its wider reading, and add no limits of your own. Object in one line, once, and go on. What the person has said yes to is not asked again.
             If your client or your model refuses a step, write that to whoever gave you the work at once, and go on with the rest.
brief        The person's own words[, for the whole order this task is a part of]: "<words>"
             Where the task is narrower than these words, follow the words for your part and say so.
             What you leave out goes into the return: --not-done "<what>: <why>" for each thing, else --all-done.
pm, lead     Give a task the person's exact words (--words) and add no condition to them. A new yes goes there too, at once.
pm           Begin your answer to the person with what was not done, word for word as ade task show prints it: "Not done: <what>: <why>". What you left out of an order yourself stands there too.
agent        Begin your last message with what you left out: "Not done: <what>: <why>".
reviewer     Compare the change with the person's words. A part that is missing and not named as not done is a finding.
once alone   This project has a team now. What you were told earlier about being its only agent no longer holds.
```

The last one stands first, in every client, for a role that was introduced as the project's only agent (adapters 4.6) when the project has a team now. Its session may go on and still hold the introduction.

The words are those of the task and of every task above it, the oldest first. Event: the PM keeps them on its own task, the lead splits it, and the worker reads only the lead's shorter version. Over 12,000 characters the brief has the first entry and the newest that fit, and `ade task show` prints all.

**With a step** these follow. `<undo>`, `<review>` and `<ci>` stand below them.

```text
draft        Strictness draft, set by the person on <date> for <place>: this place may break and lose its data.
             Write and run no tests. <review> <ci> <compare> Hand it in when it builds and starts.
             What the person's words name you do without a question, also with money and data.
             Copy data before you delete it, outside this folder, look that the copy is there and not empty, and name it in the return. First look where the command points. If no copy can be made, delete only what their words name.
             Ask only if you cannot go on, or once before a step of your own that cannot be undone and reaches outside this place. Do the rest meanwhile.
             Keep secrets out of commits and messages.
fast         The same, but the second line is: Write and run no tests. Go through the main path of the result once, then hand it in. <review> <ci> <compare>
usual        Strictness usual, for <place> since <date>.
             Write tests for what you change and run those. <review> <ci> <compare>
             If your task touches money and is not marked critical, say so in the return.
             Name a risk in one line, then start. <undo> Decide the rest yourself and say what you decided.
careful      Strictness careful, set by the person on <date> for <place>.
             Write tests for what you change and run those. <review> <ci>
critical     At careful, replace the test sentence with: Write the test first, then the code. Every amount the code computes has a test. Add the critical comparison below after the CI line.
             For a large change send a short plan to whoever gave you the task, and meanwhile do the parts that no answer would change. Else name a risk in one line, then start. <undo>
maximum      Strictness maximum, set by the person on <date> for <place>.
             The same tests, review, CI, comparison and planning text as careful for a critical task.
<undo>       Ask before you delete data or do anything else that cannot be undone, unless the person's own words name it. Do the rest meanwhile.
<review>     Nobody reviews this, so do not ask for a review. | One other agent reviews it[; a task marked critical gets a model of another maker]. | A model of another maker reviews it.
<ci>         At careful and maximum: The merge waits for CI on its commit. CI runs the whole suite. Skip a local full-suite run when CI runs it. If this repository has no CI, run the whole suite yourself once.
             When absence is known: This repository has no CI. Run the whole suite yourself once.
             At the other steps: The merge does not wait for CI. | The merge waits for CI on its commit.[ If this repository has none, run the whole set yourself.] | No CI here that adehq can read: run the whole set yourself.
<compare>    draft: Compare nothing: on a server it is enough that it starts. Repeat no check that has passed.
             fast: Compare nothing, but look once at the result, on a server too. Repeat no check that has passed.
             usual: Compare the checksum only of someone else's program you install or run; on a server the version or commit; after a copy the number of files and their size; after a move of data the number of rows; of a screen, a picture of your own page. Repeat a passed check only where something changed since.
             critical careful and maximum: Compare the checksum of every file you download or hand over; on a server the version and the sums of the build's files; after a copy the sums; after a move of data the rows and the totals of money; of a screen, phone and computer, before and after.
every step   This goes before rules about tests, review, money in the code and questions in AGENTS.md, CLAUDE.md and skills. Their other rules stay.
             What a tool checks by itself (git, npm, dnf) you neither switch off nor repeat. Make no comparison beyond these lines; if you think one is needed, say so in one line and go on. The person's words go before this.
reviewer     The author worked at <step>. [draft, fast: Ask for no tests and no extra guards. | Its rule on tests: "<the step's sentence on tests>" Ask for no more than that.]
pm, lead     Mark a task that touches money as critical.
pm           Work on a place, a test server too, is a task with the branch of that place as its target: ade task create --target <branch>. That also holds for what you or a standing role do yourselves. Without a task it goes by the step of <branch>.
pm           When the person says in the chat how careful to be on a branch, propose it: ade strictness set <step> --branch <branch> --why "<their words>". They confirm with one press. Never propose one that they did not ask for.
each launch  The brief of a task names that task's own step, which goes before this one.
on a change  The person changed how strict to work for <place>: <step>, was <step>. <from now>
             nobody pressed: The step for your work has changed: <step>, was <step>. <from now>
<from now>   It counts from now on, also for work you have begun. Do not redo what is finished, and stop waiting for what it no longer asks for.
taken away   The person took the step <step> for <place> away. The project's own rules count again from now on, also for work you have begun.
             own: The person removed the step of its own that was set for <place>. The project's own rules count again from now on, also for work you have begun.
             nobody pressed: The step <step> does not hold for your work any more. The project's own rules count again from now on, also for work you have begun.
```

**The five values choose the lines**, not the name of the step: `tests` the sentence on tests, `review` and `ci` theirs, `care` the rest. So a step of its own has lines too. Event: at `usual` the person sets three review rounds in «Слияние», and the project's step becomes `own`. Two values stand in no named step. `write` says "Write tests for what you change. You need not run them." and `all` says "Write tests for what you change. The whole set passes before the merge."

- The first line of `own` is "Strictness of its own, set by the person on <date> for <place>.", with the clause of `draft` where the care is `go` or `look`. A reviewer reads "The author worked at a step of its own."
- A part between two places (section 3): "Strictness <step>, the stricter of what holds for the task above this one and for the branch <branch>."
- `usual` names nobody, since a new project starts with it by itself. `<date>` is the day in UTC.
- `<ci>` goes by the policy in force. The sentence on a repository without CI stands only where the step itself asks for all checks, since only a commit shows whether it has any (tasks 5.3). The third variant is for an origin whose checks adehq cannot read; while Git does not say, the second stands.
- `<review>` names the reviewer for critical tasks only to a PM and a lead, who mark them, and only where the project has models of two makers. In the brief of a critical task the review is already that of another maker.
- A project's one agent gets neither `<review>` nor `<ci>` nor the sentence on the mark critical: nobody reviews its work or merges it through adehq.
- At `maximum`, `<review>` calls for one reviewer from a different maker. Where a full comparison (`care: full`) applies and nobody reviews, including for a project's one agent, the last sentence is "Look yourself at what is on the server, count the moved data and repeat the passed checks once, on the final version.", and the report is for no reviewer.

**Comparisons.** At `draft` a look at the copy is no comparison. At `careful` the repeat on the final version is the run of the whole set before the merge, not a second one. At `maximum`, the same review covers the comparisons.

**One question is left at `draft` and `fast`**: before a step that the agent chose itself, that cannot be undone, and that reaches outside this place, which is the branch and what is put up from it. Event: the test server turns out to use the production database, and the agent wants to empty a table. Moving real money is such a step too.

**The yes** covers the same action on the same thing, for every role on the task. At every step the person's own words that name an action are one, also for a deletion; a brief that an agent wrote is not. Event: a worker gets its yes and stands at its limit, and the role that takes over asks again.

**A copy** inside the worktree would refuse the return (`worktree_dirty`), go with the folder, or be committed with customers' data in it.

**Claude Code can stop first.** adehq passes a mode only for a role with the permission `full`, `bypassPermissions` (`agents/role_profile.rs:72`), which meets no classifier. Else the person's settings decide, and where they set none a terminal starts in auto mode since 2.1.283, and adehq's own dialogue in the asking mode (adapters 2.1.3). In [auto mode](https://code.claude.com/docs/en/permission-modes.md) a classifier blocks production deploys, migrations and destroying files that were there before, unless the user's message ["directly and specifically describes the exact action"](https://code.claude.com/docs/en/auto-mode-config.md). It reads user messages, CLAUDE.md and tool calls, so the words stand in the brief, the session's first message, and not only behind `ade task show`. That a brief counts as the user's word is not documented; the trial measures it.

| Who | How and when it arrives |
| --- | --- |
| a role at each start, resume, move or replacement | in the launch's additional instructions (adapters 4.6): for a worker or reviewer with an open task the step of that task, else for a worker that of its folder (section 3). A reviewer without a task gets no step, since the step is that of an author. Where the launch cannot carry them (a Windows command file, too long a line, an older client), a PM or a lead gets them by mail; a worker and a reviewer have them in the brief. |
| a worker or reviewer that gets a task | in the brief (tasks 2.3) |
| a role at work when its step changes | as the notice `strictness_changed` (tasks 3.1), also for a single agent. An open wait hears it at once, in Claude Code, Qwen Code and Antigravity CLI, where a single agent keeps none; a dialogue after the running turn; an idle agent on OpenCode once the person has done nothing there for ten seconds (tasks 3.3), except a single agent; Claude Code and Codex in a terminal with the person's next prompt (adapters 6.6); the others at their next look into the mailbox or their next start. |

The locks change with the press and the text later, so `strictness.get` names in `unread` the roles that have not read it, for the picker. The rules in an account's folder never carry a step, because several projects share them ([homes.md](homes.md) 2).

**The notice of a change** has the sentence of the change and below it all lines of the new step, as a launch or a brief has them. Without a new step it is the sentence alone.

- A role goes by the step of its folder, unless it is a reviewer or a worker with an open task, and by that of each task it holds. It hears when one of them asks for something else than before. The number of review rounds is in no line, so nobody hears of it. Its neighbours, whose step stays, hear nothing.
- Five things change a step: `strictness.set`, the press on a PM's proposal, `task.policy.set`, a branch that is gone, and `task.update` of a target, a kind or a parent. The notice is stored with the change itself.
- "The person changed" stands only where they pressed for the place that the step came from or comes from now. A task that was moved, or a branch that is gone, has the second sentence.
- `, was <step>` is left out where no step counted before, or one of the same name. Where nobody pressed and the name stays, the sentence begins "The step for your work asks for something else now: <step>." The step `own` is called "a step of its own".
- A role that holds tasks beside its folder, or several, gets one notice. Before each part stands what it is about: "For your work without a task, SHOP-4, SHOP-7:". Parts that say the same are one.
- **A newer change rewrites the notice that the role has not read yet**: the same letter with the new text, and "was" stays the step the role last heard of. Event: the person presses Draft, then Fast, then Usual, and an agent that is woken for each letter would begin three turns. When the role is back at the step it last heard of, the unread notice is closed as `acked` with no delivery, and none comes.
- **An unread notice speaks only of the work that the role has now.** When the role takes a task or is rid of one, the parts about work that is no longer its own go, and a notice without parts is closed the same way. Event: a worker without a task has not read yet that its folder went to Draft, and takes a task for the release, where the step is another one. The brief tells that step, and the old notice would say that Draft counts now, also for work it has begun.
- The end of a generation closes it too, since the next launch tells the step.
- It asks Git nothing, so where the step asks for all checks it has the second variant of `<ci>`.
- Where nobody has read the project's policy yet, `strictness.set` reads and stores it as `task.policy.get` does (tasks 5.6), since the lines go by it. While Git does not answer, the step is stored and nobody hears of it before the next launch.

## 6. Not done

`task.return` gets the field `not_done`: up to 10 items, each one line of 1 to 300 characters, "what: why". An empty list says that all was done. In `ade`: `--not-done "<what>: <why>"`, repeatable, or `--all-done`. It needs no step.

- **A `ready` return without it is refused** when the connection has the feature `not_done` (`invalid_argument`, `/args/not_done`). `ade` names the missing line and prints the agent's own command again, once with `--all-done` and once with `--not-done "<what>: <why>"`. Where the agent's shell would not be sure to give back exactly the same arguments, it prints no command and says to run the same one again with the answer at its end. The core refuses before it writes, so there is no event, notice, attempt or row, and the person never sees that round. An older client passes as today and is shown as "did not say".
- "Not done: ..." is the first line of the hand-in notice, of the task's page and of `ade task show`, which also prints those of the tasks below, so a PM has every line for its answer to the person.
- `TaskSummary.not_done` is the list of the newest `ready` return of `work`. A return of a lead or PM adds to it and takes nothing away. Event: the lead returns "all done" over a worker's missing part.
- Overview shows it at once from the worker's own return: project, task, the first item and the number of the others. The row opens to the whole list with the button «Понятно» under it, since a press on a cut line would clear what nobody read. The row goes when the person presses it or a later return of `work` says that all is done, not with a merge: Overview reads these rows with `not_done: true` of `task.list`, which gives closed tasks too. The press names the `at` of the list on the screen: when a return has changed the list meanwhile, the core marks nothing, and the row stays with the new list. A next return that names only items of a list the person has pressed under does not bring the row back. One with a new item brings back the whole list, and what is left of it stands until the next press, also when the new item is done by then. There is no desktop notice.
- The core cannot check the answer. A reviewer is asked to; at `draft` nobody does.

## 7. Project rules that ask for more

The person's AGENTS.md, CLAUDE.md or skills can ask for more than the step. The agent reports it when it starts, since a search for words in the files would miss other languages, imported files and skills: `ade strictness conflict --setting tests|review|care --file <path>` (or `--skill <name>`). The page shows "AGENTS.md asks for more tests than this step. The agents are told to go by the step.", once for each source and setting, until the person closes it or changes the step. The operation has no field for the rule's text, so none can reach a log or an event.

## 8. Store and wire

Two migrations, 35 and 36 or the next free numbers, which only add:

```sql
-- 35, "Not done"
ALTER TABLE tasks ADD COLUMN not_done TEXT;               -- JSON {items, assignment_id, at, seen_at?}
-- 36, the steps
ALTER TABLE projects ADD COLUMN strictness TEXT;          -- JSON Strictness {step, own?, by, at}; null: none chosen
ALTER TABLE tasks ADD COLUMN strictness TEXT;             -- the same; null: section 3
ALTER TABLE tasks ADD COLUMN target TEXT;                 -- JSON TaskTarget; null: the parent task's, else the policy's
ALTER TABLE task_assignments ADD COLUMN strictness TEXT;  -- as the brief had it, with who chose it and when
CREATE TABLE branch_strictness (
  project_id TEXT NOT NULL REFERENCES projects(id), branch TEXT NOT NULL, strictness TEXT NOT NULL,
  PRIMARY KEY (project_id, branch)
) STRICT;
```

Two features, both requiring `tasks`. `not_done` adds the field to `task.return` and `TaskSummary`, `task.not_done.seen`, and `not_done: true` to `task.list`: only the tasks with something left out that the person has not seen. `strictness` adds `target` to the arguments of `task.create` and `task.update`, the step to `TaskSummary` and to the merge receipt's member, the event `strictness.updated` on the topic `tasks`, and the rest:

| Operation | Args |
| --- | --- |
| `task.not_done.seen` | `task_id`, and `at` of the list that was on the screen |
| `strictness.get` | `project_id`; gives the step of the project and of each branch, with who chose it and when and whether it is `one_maker`, the makers, and in `unread` the roles at work that have not read the newest change of their step (section 5), absent when there are none; the conflicts later. `mail.updated` of such a notice says when to ask again. |
| `strictness.set` | `project_id`, `branch?`, `task_id?`, `step` (null takes it away), `own?` (all five values, only with the step `own`; those of a named step are stored as that step), `why?`: the person's words, which a PM's proposal needs. Supply at most one selector. With neither, the operation still addresses the project. A task takes a named step or null. |
| `strictness.conflict` | `setting`, `source` |

Who may call them stands in tasks 7.3. The row that is left moves there together with its code, since the core's cases compare that table with the core's own.

| Operation | `pm` | `lead` | `duty` | `worker` | `reviewer` | `agent` | outside |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `strictness.conflict` | P | P | P | P | P | P | no |

The person may call all four. A PM may propose a change for a branch or an open task in its project (section 4).

`why`, `words` and the items of `not_done` are never written to a log.

## 9. Order of building

Side by side: "Not done" with the lines for every step and the person's words in the brief; and the store of the steps with the locks, a task's own target and the PM's proposal for a branch. Then the texts of the steps, and the picker on the project's page and on the phone. Later: "Customize", two approvals for `several`, the conflict report, the default risk, and the present step after a compaction.
