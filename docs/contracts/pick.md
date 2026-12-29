# Native model and account selection (S12 R4–R5)

ADE-275. The core selects the client, account, model and effort for a routed role or worker.
The same core owns the receipt and admits the launch. [Accounts](accounts.md) owns account
identity, limits and spend rules. [Tasks](tasks.md) owns assignments, review evidence and
independence. [Control](control.md) owns caller permissions and the CLI.
[Recovery](recovery.md) and Accounts §5 own the lifecycle of existing sessions.

## Policy file (R4)

The core uses a versioned JSON file `pick-policy.json` in ADE's per-user configuration directory
([Platform §4](platform.md#4-paths)). For a kind without a saved table, ADE uses rules generated
from the programs and accounts in the project's effective plan.
The owner edits it through the operations below. The core validates a complete replacement
before publishing it atomically. At startup, a file that exists but is invalid disables routed
picks and non-owner launch admission with `invalid_pick_policy`. A failed owner update keeps
the current revision. A whole policy without one of its tables, an unknown version, unknown or
duplicate field, unknown enum, invalid range or unresolvable reference is a validation error. The core reports the field and reason code. A branch, worktree,
role, worker or environment variable cannot replace the file. Any project-specific change uses
the owner-controlled `projects` table keyed by ADE project UUID.

**The file holds only what the owner changed.** A document has one of two versions. Version 1 is the
whole policy: `pick.policy.get` returns it and the page sends it back. Version 2 is the owner's
changes, and the core writes the file in this version only. In it every field but `version` is
optional, with the same names and rules as below. When choosing a model, the core lays the owner's
changes over the defaults. Each kind with a saved table keeps its complete ordered array. A table
saved for the project takes precedence over the owner's shared table. Kinds without a saved table
are generated from the effective account plan at read and launch. Connecting, disconnecting or
refreshing a program changes the computed view and does not write `pick-policy.json`. The core
keeps the existing meaning of inherited pauses, limits and bans.

- **What a save keeps.** From a whole policy the core keeps what was already the owner's and what
  differs from the rules in force. A field that the owner set stays theirs when they set it back to
  the default. A version 2 document, which a command can send, is taken as written. The page sends one
  only in place of a damaged file. Over a file in force it lays such a text over the rules in force at
  once: what the text does not name stays, and the owner sees the whole result before the save.
- The legacy policy get and replace operations retain their comparison with the running release's
  tables. A generated table is never written back by a read or a launch. The project rules view
  reports saved ownership explicitly. Returning a kind to automatic in that view removes its saved
  override by scope and checks the current policy revision. Removing a project override reveals the
  shared rule for that kind when one exists.
- **A default is not a choice.** A ban or a limit that comes from the release and that the owner never
  set is not in the file, so a release that changes this default changes it for them.
- **A file of an earlier release** is a whole policy and does not say which values the owner set. A
  table equal to the one that those releases shipped (`pick/version-1-tables.json`) is the release's.
  Everything else, a limit equal to the default included, stays the owner's. Reading does not rewrite
  the file. The next save writes version 2.

**A damaged file.** The owner repairs the file's own text, since the pauses and bans in it are theirs
and nothing else has them. At the owner's computer the refusal of `pick.policy.get` also carries the
file's `path` and, up to 256 KiB and when it is UTF-8, its `text`. A phone gets neither. The page
marks the place of the error in the text. Before any other document takes the place of a damaged file,
the core copies the file's bytes to `pick-policy.damaged-<first 8 characters of its digest>.json`
beside it and answers with the path. A copy that a person has edited is not overwritten: the next one
gets the whole digest as its name. Without a copy the file is not replaced (`os_error` with the reason
`copy_failed`). To take the release's rules, the page sends `{"version": 2}`, which holds no change.
When the system does not give the file, `os_error` carries the `path` and a `reason`: `no_access`,
`is_folder`, or `system` with the system's own words in `system`.
Until the file can be read, adehq starts no agent by itself. The owner can still start one on an
account that they name, in a project with a plan or without one, since such a start asks no rules.

| Field | Meaning |
| --- | --- |
| `version` | Required integer: `1` for the whole policy, `2` for the owner's changes. |
| `owner` | `allow_fable` (default false), `effort_ceiling` (default `xhigh`), and optional `effort_by_client` map. Fable also has an independent `fable_effort_ceiling` (default `high`). The stricter ceiling applies. |
| `kinds` | In a whole policy every built-in kind is present. A kind maps to a nonempty ordered array of options. Each option requires `client`, `model`, `tier` (nonnegative integer, higher is stronger) and `effort` (enum or null for a fixed-effort model). Optional `risk` lists the allowed risks (default all). Optional Boolean `while_lasts` (default false) applies the weekly pace preference in step 6. Order is preference, tier is strength. |
| `fallback_kind` | Optional, defaults to `critical`. A kind can consult its fallback at most once, only when its table has no option after the static filters for risk or retry strength. Review exclusions and the requested kind still apply. |
| `paused_models` | Optional list of exact `{client, model, since, reason_code}` records. A global pause applies to every project. A Claude name without a version (`opus`, `sonnet`, `haiku` or `fable`, also with a suffix such as `[1m]`) counts as paused while a pause that applies to the project names a model of that family, because Claude Code chooses the version itself. `best` and `default` count as `opus`, and `opusplan` as both `opus` and `sonnet`. |
| `account_rules` | Optional map keyed by ADE account UUID. Each entry may set `reserve_pct`, `new_worker_room_pct` (both whole percentages 0–100, default 0) and `burst_max` (positive integer, default 8 new sessions per rolling 20 minutes). Whether the account slows down near its limits is kept outside this file, see [The pace of an account](#the-pace-of-an-account). |
| `claude_reserve` | Optional `{enabled, stay_kinds, min_sample_hours, weekly_floor_pct}`. Defaults are enabled, `["design"]`, 12 hours and 50%. The limits store supplies timestamps and verified samples. |
| `projects` | Optional map keyed by project UUID. May replace named `kinds` arrays for that project and add `paused_models`. `paused: true` blocks all routed starts and every non-owner explicit start of the project, and the project shows it (`Project.paused`, core-ipc 4.3). Optional `overflow` is an ordered list of `{account_id, window, max_used_pct}` referencing overflow entries in the owner-approved project plan. Omitted fields inherit global policy. |

The effort order is `low`, `medium`, `high`, `xhigh`, `max`. An adapter describes the effective
effort of encoded model IDs and fixed-effort profiles. Unknown effective effort passes only when
the adapter can pin a supported effort within policy and risk bounds. Reject duplicate
client/model/effort tuples within a kind. Validate time as RFC 3339 with an offset and normalize
to UTC. Model pause reason codes are `operator_hold` or `model_unstable`.
Limit the file to 256 KiB and use unsigned 32-bit integers for tiers, burst caps and sample hours.
A policy revision is the SHA-256 of the rules in force as canonical validated JSON (sorted object keys, arrays in
declared order, defaults materialized), paired with the engine version. Free text, executable
commands, paths, vendor credentials and pricing configuration have no fields in this format.

Kinds are `standing` (persistent role), `client` (persistent customer conversation), `helper`,
`routine`, `research`, `implementation`, `review`, `critical` and `design`. Standing and
client work requires an explicit kind. ADE ranks qualified models of the programs in the project
plan. Prefer lighter models for help and routine work, and stronger eligible models for critical work
and design. For built-in family rules, resolve the newest supported version, with its supported effort,
on the account considered for launch. A saved exact model and effort stay as written. Offer a
replacement when a newer qualified version is known or when a saved row can no longer run. Choices
still obey the existing risk, pace, capability and payer checks. The release entries retain their
`while_lasts` and other row constraints. High risk uses
`high` or stronger and skips rows whose risk list excludes it. Architecture, migrations,
security and real money or purchased credit require high risk. Review stays review at any
risk. Risk comes from the task or its authorized dispatcher, defaults to `high` for `critical`
and `medium` for other kinds when absent,
and cannot be reduced in the lifetime of a dispatched task by a retry. R4 reads the structured
kind, risk and needs. A caller without them can use its own classifier and submit explicit
values, with the task's review purpose always determining a review.

### The two bounds of room

How full a window may be depends on what the account is chosen for. A new start may use more of it
than a move, because a move brings a session with its whole history and has to last there. A session
that returns to its own account uses the start bound too, since work already started goes on: a
restart at night must not leave an agent standing at 93%. The move bound is for another account.

| | Start bound | Move bound |
| --- | --- | --- |
| Applies to | a first or new session of a worker or a standing role, a continuation, an override or a retry other than `limit` that starts a new session, the return of the same session to its own account by recovery, in a restored window or by the plan at a person's press (Accounts §3.4, step 3), a line that the core sends to a session on the account it runs on, and what is shown before such a start: the plan's preview for a role that does not run, the account that a press would start on, the import's preview, the room in Limits and the last-room check of a hold | the target of a move by hand or by itself, a failback, a recovery's successor, a retry after `limit`, the return of a task to an account that stopped it at its limit, a press that takes a session to another account, and the plan's preview for a running role |
| Default, nothing saved | 98 | 90 |
| The bound itself, by default | outside: at exactly 98% nothing starts | inside: exactly 90% still has room, above it there is none |
| A saved `limit_room_percent` | that value, and the bound itself is inside | the same |

A saved value means for both bounds what it meant when there was one: a window at or below it has
room. A saved 90 therefore keeps both at 90, the bound inside, and the 98 does not apply. Only a
configuration without the key has two different bounds. The core never writes the default into the
configuration, so an absent key stays absent.

Fresh vendor evidence that subscription extra usage is off lifts the default start bound to
the vendor stop. At 100% or a reported stop the window is closed. A saved bound and the 90% move
bound still apply. A person's `possible` keeps the default reserve in force.

The high-risk margin does not depend on either bound: at or above 90% no high-risk work starts,
whatever is saved. The account's reserve, new worker room and ceiling narrow both. A session that
returns to its own account is not chosen anew, so of these only the ceiling and the project's share
apply to it.

The request to the evaluator says which bound applies, and the caller sets it. The intent alone does
not show it: an agent that was started without a model moves by the kind table with the intent `new`,
as a new session starts with it. At
a press, an account that the request names or the person chose is checked against neither bound when a
session starts or stays there. The stored verdict of a reading (Accounts §4.2) uses the move bound,
so whatever goes by the start bound compares the reading's windows and does not ask for the verdict
`room`.

### The pace of an account

Close to its limits an account slows down by itself. Routed starts then leave the last part of a
window alone or try another account or model first. Every account does this without a setting. A
person can take the slowdown off one subscription until its week resets, so that the rest of the
week is used before the reset instead of being lost with it. The two values are `slowed`, the
default, and `full`.

| Reason | The slowdown | Step |
| --- | --- | --- |
| `no_room` | A window that is full by [the start bound](#the-two-bounds-of-room) takes no start. The default bound is 98%, with the vendor-stop exception described above. | 5 |
| `reserve_reached` | A window that has reached the account's `reserve_pct` takes no start. | 5 |
| `new_worker_room` | A window within `new_worker_room_pct` of that stop takes no new session. | 5 |
| `high_risk_margin` | A window at or above 90% takes no high-risk start, since a limit in the middle would leave that work half done. | 5 |
| `claude_week_spare` | A Claude subscription with 90% or more of its week used lets another one go first. | 6 |
| `weekly_pace` | A `while_lasts` row goes behind the kind's other options when the week would run out before its reset. | 6 |

`full` takes all six off that account for a start, continuation, override or retry of a kind other
than `standing`. New workers also take the account first (step 7). Standing roles, recovery,
failback, a move at a limit or a gate, and a retry after `limit` choose as if the account were
`slowed`, each by its own bound of room. The slowdown and its removal concern the choice for a start. Neither stops, moves or
restarts work that already runs, and neither changes a start on an account that a person names.

`full` never lifts:

- the vendor's own limit, an unknown reading or a needed sign-in;
- the account's ceiling, a project's share or an overflow maximum;
- a hold, a model pause or a project pause;
- the burst cap;
- membership in the project's plan, the primary pool before overflow, and an account saved for a role;
- the review rules;
- the ban on extra charges, spend caps and API budgets;
- the Claude reserve of step 6, which weighs the accounts of a pool against each other.

**Who.** Only a person sets it, in the window or on the paired phone, with `account.pace.set`
below. No role, named session or `ade` caller can, no approval stands in for the person, and the
CLI has no command for it.

**Until when.** The end is the next reset of the account's general weekly window, read when the
person sets the value. For Antigravity that is the week of the Gemini models. The core first
refreshes the reading (Accounts §4.3). Where a running session is the account's only source, its
last reading counts while the reset in it is still ahead. The reset has to come from the vendor. One
inferred from the window's length does not count. Without it nothing changes, and the person is told
why. Setting `full` again while it is in force keeps the stored end.

`full` is over at the first of these, and the account is `slowed` again without anyone's action:

- the stored end has passed;
- the newest reading shows the reset of that window more than 12 hours away from the stored end. The
  events are an early reset, after which the week that the person meant is over, and, below the
  bound, a barely used week whose reset slides by some hours between readings;
- the person sets `slowed`.

**Where it is kept.** `account-pace.json` lies beside the policy file and maps an ADE account UUID to
`{pace, window, until, set_at}`. It is not a field of `pick-policy.json`, because an unknown value
there disables routed picks, while here it has to mean `slowed`. The core writes the file atomically
and reads a regular file of at most 256 KiB. An absent or unreadable
file, an unknown `pace`, a missing or invalid `until` and an account ADE does not know all mean
`slowed`, and none of them blocks a start. The next write keeps the entries that are valid and in
force and drops the rest.

**Open.** Four cases are not decided, and the code that stores and ends `full` waits for them:

1. The moment of the mark: which reading counts when one arrives while the person sets the value.
2. A later reading that has the weekly window without a reset time.
3. An account whose sign-in expires while `full` is in force.
4. An early reset of a Codex week, up to the first reading that shows it.

### The agent's own model and effort

An agent keeps its model and effort when ADE takes its work to another account: in a move at a
limit or a gate, in a failback, in a recovery on another account, and in a restart of the same
session whose own account has no room. The kind table does not have to list the pair. Event: a
lead starts a worker on a model and an effort that the table does not have, the account reaches its
limit at night, and in the morning the worker runs on a pair that nobody asked for.

**Which pair is its own.** The model and the effort saved with the role for its session, the same
ones that an exact resume uses ([Recovery](recovery.md#account-eligibility-and-wakeups)). It makes
no difference whether a person, a lead or the table chose them: the role's record does not say who
did, and the session has its history on that model either way.

- A change of the table does not reach a session that goes on, also when its pair came from the
  table. The new table counts from the agent's next new session for which nobody names a model.
- When a model was named without an effort, the effort is the one the client last reported for the
  session, otherwise the one that step 2 pins.
- An effort above the order of efforts (`ultracode`, `ultra`) counts as `max`.
- A role that was started without a model has no pair of its own, because ADE does not know what its
  client chose. The table gives it one.
- A model or effort switched inside the client is not followed, as with a restart.

When a move has to give the agent another pair, its own one stays the pair it had before. This ends
when somebody names a model or an effort for the agent or starts a new session for it.

**The order.** The first of these that an account can take:

1. the pair the session runs on, on the primary accounts in the plan's order, then on the overflow
   accounts in theirs;
2. after an earlier move to another model, the agent's own pair, in the same order of accounts;
3. the kind table, by the usual order: the primary pool, then overflow.

For 1 and 2 the primary pool is exhausted when none of its accounts can take that pair. An overflow
account with the agent's model therefore goes before a primary account with another model.

An account that can charge past its plan counts in none of the three, in neither pool: an API
account, and a subscription without an effective answer of `overage: none` (accounts.md 1.4). ADE takes work there
only when the person names that account.

Only an account that passes the checks of a move now counts. One that will have room soon does not,
and nobody waits for it: the agent takes the next line of the order at once, and the decision keeps
the time at which that account would have been free. Event: the second account resets in ten minutes,
and the agent goes on with another model instead of standing at its limit. The failback brings its
own model back when the account it left resets.

**What still rules over the agent's own pair:**

| Rule | Effect |
| --- | --- |
| the owner's effort ceilings, general, per client and for Fable | The agent keeps the model and runs at the ceiling, or at the next level below it that the model has. Its own effort returns with the next move after the ceiling is raised. A model id that carries an effort above the ceiling is skipped. |
| a model pause, `allow_fable: false` | Both keep new sessions out. A verified session that the other account can take over goes on with the agent's model. Where the move would need a new session, the pair is skipped. |
| billing | The target is a subscription with effective `overage: none` ([Accounts](accounts.md), 5.3, check 4), and the launch checks it again. |
| the plan, holds, sign-in, room by the move bound, shares and ceilings, the high-risk margin, review exclusions | As for every candidate. |
| the table's own filters: an option's `risk` list, `high` as the least effort of high-risk work | Not applied, since this work already runs on the pair. |
| the list of models | Codex and Qwen Code list models per account, and the target has to offer this one. Claude Code has no such list. ADE's own list of Claude models limits the table and not a model that the session has already run on. |

**Failback.** It takes the agent back to the account it left, with its own pair and never with a
third one. It comes after that account's reset, or before it on the proof of an early one
([accounts.md 5.3](accounts.md), check 2).

At a Claude limit prompt the nearest five-hour or weekly window within less than a minute
identifies the stop's window. The stop keeps the reset time the prompt gave. At or after the
announced reset, a fresh reading must have been taken after that reset and show room in the
same window. The window must have a known length. Its end can be absent, as in an idle Claude
account, or more than a minute after the old reset and at most a minute beyond the reading
time plus the window's length. The same proof applies to Codex.

- While the agent runs on its own model, the account it left has to come first in the plan among the
  accounts that can take this pair.
- After a move to another model only the account it left is weighed. If the agent's own pair belongs
  to another client than that account, the pair it runs on is weighed there instead.
- When the pair cannot start there, the agent stays where it runs and the one chance is used up.
- When that account does not pass the check of a move ([Accounts](accounts.md), 5.3), for one because
  its client did not answer, the agent stays where it runs with its conversation and keeps its one
  chance. ADE tries again after 1, 5 and 15 minutes, and then every 15 minutes, as long as the
  account's reading proves the reset. A new session there replaces a running one only when this
  session cannot be carried at all: the client cannot resume it, or the account holds another history
  under its id. The new session is checked in the same way while the agent still runs, and a refusal
  that can pass keeps the chance and is tried again at the same times.
- An account of another client can only take a new session, and the agent's conversation stays behind.
  So an agent with a task in its hands stays where it runs and keeps its one chance: a task given to it
  for work or for review, until that task is closed or taken from it. One that it has handed in counts
  as long as it is open, since the review can send it back. The task of a lead or a planner does not
  count, so such an agent goes back once, when it is idle.
- When neither pair belongs to that client, the agent stays. Event: it worked in Codex for a while, a
  second Claude account brought its own model back, and then the Codex account resets.
- Only an agent that ran on that account without a model goes back by the table then.
- While a command of the agent's own runs (control.md 7.1), the return waits, at most 60 minutes for each
  command, and keeps its one chance. The agent's next turn is then on the account it runs on now, so this holds
  only where that one is non-metered (accounts.md 1.4).

Once the original reset is 30 minutes past, the agent's tab shows the reason its latest return
check left it on the spare account. A reset or hold time appears while that time is still ahead.
The tab mentions another check only when a retry is due. A consumed return without a known reason
leaves no line. The line clears when the agent returns and sends no notification.

**In the history.** A decision that gives the agent another pair than its own has `own`: that pair as
`{client, model, effort}`. The accounts weighed for it are the first rows of `considered`, each with
its reasons. A decision without `own` kept the agent's pair or was a new start. A later choice
follows the launches of the agent's session back to the decision that gave it its present pair, and
reads `own` there. A replacement that was refused before its client started is passed over: the role
kept its pair.

### A start that names a model

A start can name a model, an effort or both and leave the account to the plan. What it names counts,
or the start is refused with the reason. ADE never puts another model or effort in its place without
a word. Event: a lead runs `ade role start` with a model and an effort and no account, and the worker
runs on another model.

- The plan picks an account for the named model among those that can take it: the primary accounts
  first, then overflow. Other models with room are not weighed, so they do not keep the start from an
  overflow account.
- The model does not have to be in the kind table. Its client is the one that the start names. Codex
  and Qwen Code list models per account, and the account has to offer this one. ADE's own list of
  Claude models does not limit it.
- What is not named goes by the kind table. A model without an effort runs at the effort saved with
  the role for the same client, then at the table's effort for that model, then at the one that step 2
  pins. When no table has the model and the model does not offer the pinned effort, it runs at the
  nearest one it has: the next lower, else the lowest above, never above the owner's ceiling. An
  effort without a model applies to the table's options, and an option that cannot run at it
  is passed over.
- An effort above the order of efforts (`ultracode`, `ultra`) counts as `max`. One that ADE does not
  know is refused with `invalid_argument`.
- The owner's effort ceilings, a model pause, `allow_fable: false` and the billing rule refuse the
  start. The effort is not lowered, since a start can be asked for again with another one.
- An option's `risk` list does not apply to a named model. High-risk work still needs `high`.
- The person's saved account of another client does not apply to a named model
  ([Accounts](accounts.md#34-role-and-project-settings)). It stays saved. An effort named without a
  model goes to that account, and one that its client does not have is refused.

The refusal is `no_account`. Its `candidates` are the accounts weighed for the named model, each with
its reasons, or one row with `no_account_in_plan` when the plan has no account of that client.
`retry_at` is there when the time is known.

A relaunch with a new session and its preview follow the same rules. A restart of the same session
keeps its model and effort. When the plan picks its account, or somebody other than a person asks, a
model or an effort that the restart names follows the owner's rules too: an effort above the ceiling
is refused with `effort_above_ceiling`, never lowered, and the running agent stays.

### A start on a chosen client

A start that names a client and no model does not say whether somebody chose that client or the
caller only filled the field. `client_chosen: true` says that it was chosen. Event: a person picks
Claude Code in the form, leaves the account to the plan, and the agent runs on Codex.

- The plan weighs only the options and accounts of the chosen client. The kind table gives the model
  and the effort within it, and the account follows the usual order.
- A client without an account that can start is a refusal. Another client never takes its place, also
  not when the same start is sent again.
- Without `client_chosen` the plan can take another client, as it does for a role that the team form
  or a project's wizard made. A named model belongs to its client in both cases.
- `client` may be absent in a project with a plan. The plan gives the client then, or the account the
  person saved for the role. A model or an account needs its client named. Without a plan the client
  is required. Both are refused with `invalid_argument`, `details.reason: "client_required"`.
- The person's saved account of another client does not apply to a chosen client. It stays saved.
- A relaunch that names a client counts as a choice.
- A client that a person chose stays with the role after the start (below).
- `account.plan.preview` with `target: "new_agent"` takes the chosen client as `client` and answers
  for the same start.

The refusal is `no_account`, with `details.client`: the chosen client. Its message names the client,
and its `candidates` name that client only. When no model was weighed there is one row, with
`account_id`, `model` and `effort` null and one reason, which is also `details.reason`:

- `no_account_in_plan`: the plan has no account of the client.
- `client_not_in_table`: neither the kind's table nor the fallback kind has a model of the client.
  A start that names a model or an account can run on it.

### The client a person chose

A client that a person chose holds for the role until they give it back to the plan. A client that an
agent named holds for its start. Event: a person picks Claude Code for an agent, its accounts are
used up at night, and the agent goes on in Codex.

- The core knows a person by the caller, the owner or their phone, and not by a field of the request.
- A person chooses with a start that has `client_chosen: true`, and in a project with a plan with a
  relaunch or a replacement that names another client than the role has. The form of a replacement
  always sends a client, so the same one says nothing.
- A move at a limit, a failback, a recovery and a new session that names no client and no model weigh
  the options, the agent's own pairs and the accounts of the chosen client only. Without an account
  that can take the work the agent waits for its client, with the time of its reset.
- A start by an agent that names nothing stays on the chosen client. One that names another client
  gets it for that session, and the choice stays.
- `role.set_profile` with `client_chosen: false` gives the client back to the plan. Nothing is
  restarted. An agent that stands at its limit looks at the whole plan at once, and so does a recovery
  that waits. A person's start without `client_chosen` does the same.
- `AdapterRole.control.chosen_client` names the client. It is absent when the plan chooses, and for
  every role whose last start is older than this rule.

The choice is kept with the launch of the role's newest generation, and every launch takes it over.

### A client the plan does not choose

A client is never the plan's own choice while ADE does not know its cost or what is left
(`plan_may_choose` in the client's definition). OpenCode 2 and Qwen Code routes other than a
confirmed Alibaba Coding Plan or Token Plan use the provider, model and effort configured in the
client. Event: a person's table names OpenCode, every subscription is used up at night, and the work
would go on where a turn may cost money.

- An option, an agent's own pair and an account of such a client have the blocker `client_not_chosen`
  unless the request asks for the client or the project has permission to use that configured provider
  as described below. A request can ask with `client_chosen`, a named model of the client, an `override`,
  or the client that a person chose for the agent.
- In a mixed plan, ADE can choose this client only after the person chooses it for the project. That
  choice authorizes the project's agents to use its current configured provider. Keeping only that
  client in the project plan gives the same permission. Count the distinct clients of all accounts
  the person kept in the plan, including paused, signed-out and out-of-quota accounts. Show the
  configured provider and ask again before launch if it changes.
- This is one rule for a start, a move at a limit, a failback, a recovery, an overloaded model and a
  client given back to the plan. Platform, payer and task approval checks still apply.
- An agent can ask for the client. If the person has not authorized that client and provider for the
  project or explicitly chosen it for the start, ask the person before anything starts, whatever kind
  the account is stored with ([control.md](control.md#51-when-the-owner-is-asked), `api_account`). An
  answer for one start only applies to that start.
- A move onto such a client is unavailable. A return on the same account follows the ordinary return
  checks ([accounts.md](accounts.md#14-kinds-and-metered-accounts)). An unattended return still
  requires an account and route on which the work does not cost money. Project permission does not
  lift the `metered` or `billing_route` checks in [Recovery](recovery.md).

### An overloaded model

A provider can refuse a request because the model has no capacity at that moment. That is no limit
of the account: Claude Code's documentation says that such a refusal
[does not count against the quota](https://code.claude.com/docs/en/errors#api-error-repeated-529-overloaded-errors),
concerns all users and is tracked per model. The core remembers it for a while and starts new work
on another model. Event: a lead starts five workers one after another while the model is
overloaded, and each of them stands with a failed first turn.

**What counts.** Only a refusal that ended a turn and that the client's own record names as
overload, by the table in [Adapters §6.7](adapters.md#67-the-end-of-a-turn-ade-521), on a
subscription account. An account's limit, any 429, a network failure, a plain server error and an
unknown error do not count. Neither does a client whose record does not tell overload from other
errors, nor what the terminal shows.

**What is kept.** One entry for each model that refused:

| Value | Content |
| --- | --- |
| account | the one the generation runs on. It says where the refusal was seen and does not narrow the block |
| model | the one that the client's record names for the failed turn. Without a name there is no entry: a person can change the model inside a session, and the launch's model would then block the wrong one |
| effort | Codex only: the effort of that turn. Claude Code's overload counts for the whole model and Qwen Code does not say the effort, so their entries have none |
| `at` | when that turn ended, by the client's record or report |

The block ends 30 minutes after `at`. The end is computed and not stored. No client's record says
when capacity returns, so the time is an estimate. The client has already repeated the request by
itself before the turn failed, so a start a minute later would most likely fail too, and after half
an hour one start is a cheap way to find out. It is a constant for every client, without a setting.

A second refusal within that time moves the end to 30 minutes after the second one. The time does
not grow with the number of refusals, since a longer one would keep a model out after it has
recovered. A turn that succeeds meanwhile does not end the block: an overloaded model answers some
requests and refuses others. When a Codex generation meets the same model again at another effort
while its entry is in force, the entry keeps the lower of the two.

**What is blocked.** The client's model, on every account and in every project of this computer. The
efforts depend on the client:

| Client | Blocked efforts | Why |
| --- | --- | --- |
| Claude Code | all | its documentation counts capacity per model, so a lower effort of the same model meets the same refusal |
| Codex | the effort that was refused and those above it | the higher efforts run out of capacity first, so a lower one is worth a start. An entry without an effort blocks all |
| Qwen Code | all | its record does not say the effort |

Another client that offers the same model is not blocked, because it can reach it by another route.

**Where it is kept.** In the stored state of the generation whose turn failed, beside the end of its
turn, in a list of its own. The next prompt takes back the end of the turn and leaves this list. The
generation already has the account, stays in the store after its tab is closed and is read after a
restart. No table, file or schema step is added. An older core ignores the list. The outcome of the
turn stays `failed`, because an older core could not read a new value there. Each decision reads the
entries in force of all generations, running and ended, at that moment, as it reads the holds. Two
agents that are refused at once write to two generations, and the later end counts.

**What the choice does.** The rule is that of a model pause: new sessions stay out, and a verified
session goes on.

| Choice | While the model is blocked |
| --- | --- |
| a start that ADE routes: a worker, a reviewer, a role without a session to resume | the tuple has the blocker `capacity_block` with its end. The next option of the usual order is taken: another model or, with Codex only, the same model at a lower effort where the kind lists it |
| an exact `override` | refused with the same blocker, as by any other gate |
| a start for which the caller names the client and model | not refused. The form tells a person about the overload before the press: the preview of a new session on that model has the reason `capacity_block` and `retry_at` beside the account it would take |
| a restart, a resume by hand, a window's restore | goes on with its model |
| a move at a limit | a session that can be carried goes to the same model on another account, since a transient overload is no reason to lose its history, and the move itself starts no turn. A move that needs a new session is a start |
| a failback | is not begun and keeps its one chance. The first idle look after the end takes it |
| a recovery | waits for the end when it would go on with a session on this model ([Recovery](recovery.md#account-eligibility-and-wakeups)). A replacement with a new session is a start |
| a replacement after a failed attempt, `retry` with `capacity` | the failed tuple is out until the end counted from the client's record. When only the lead says that it was overload, the block holds for this request alone, from its time, and is not kept: a mistaken word would close the model to every project |

Nothing that runs is stopped, interrupted or moved because of a block. The agent that met the
refusal stays where it is, and its failed turn is reported as any other (Tasks §2.4). A move by hand
to a named account does not read the blocks. The last-room check of a hold and the preview of an
import do not either: a block says nothing about an account's room, and it is over before an import
is used.

A refusal that arrives between a choice and its admission makes the operation choose again, as a new
hold does. After the admission the launch goes on, unlike with a hold: the worst outcome is one
failed turn, and nobody has forbidden the account.

**When nothing is left.** The refusal is `no_account` with the candidates, the `until` of each
blocked one, and `retry_at`.

- A start by a person or a lead is refused with that time. The core starts nothing later by itself.
- An automatic move that finds no target records the skipped accounts, with the reason
  `model_overloaded` and `until` for one that only the block keeps out. At that time the core tries
  the move once more, and once again after each later end. It does so also after a restart, and for
  an agent that ADE has already stopped. This adds one try to the one that each limit prompt has,
  for each block that ends. The tries stop when the agent starts, moves or is closed, when automatic
  moves are switched off, or when the record no longer names a blocked model. The end of a kept
  reserve gives a try in the same way ([Accounts §5.3](accounts.md#53-the-admission-rule-and-choosing-the-target)); an
  account with both is tried after the later of the two.
- A recovery waits within its episode and the deadlines it has.

**Restart, projects, clock.** A turn that failed just before the core stopped is read at the next
start with its own time, so only the rest of the 30 minutes is left. The candidates show another
project only the model and the time, never where the refusal was seen. An entry dated later than now
does not count, and a wait for the end is computed again at each tick and is never longer than 30
minutes. Event: a computer with two systems starts with its clock some hours ahead and then corrects
it. A clock that jumps ahead ends the block early, which costs one failed turn at most.

**Words.** The core gives the reasons and the times, and the window has the lines (ADE-560); the
one about a start on another model waits for ADE-490. No line says when the overload will be over,
because nobody knows; it names the next try. In one blocked move with a hold, an overload and a
kept reserve the title names the one that ends first.

| Place | Russian | English |
| --- | --- | --- |
| start refused, no other option | «Агент не запущен: модель {модель} сейчас перегружена у поставщика, другой подходящей нет. Попробуйте снова {время}.» | “The agent did not start: the provider's model {model} is overloaded right now, and no other suitable model is free. Try again {time}.” |
| the form, the person chose this model | «Модель {модель} сейчас перегружена у поставщика: первый ответ может не прийти.» | “The provider's model {model} is overloaded right now: the first answer may not come.” |
| started on another model | «Агент работает на {модель}: модель {другая} была перегружена у поставщика.» | “The agent runs on {model}: the provider's model {other} was overloaded.” |
| skipped account of a role that waits | «Модель на этом аккаунте сейчас перегружена у поставщика. adehq попробует снова {время}.» | “The provider's model for this account is overloaded right now. adehq will try again {time}.” |
| title of a blocked move | «{роль} не может продолжить: модель сейчас перегружена у поставщика. adehq попробует снова {время}.» | “{role} cannot continue: the provider's model is overloaded right now. adehq will try again {time}.” |
| the same after that time, when automatic moves are off | «{роль}: запустите агента снова» | “{role}: start the agent again” |
| the agent's tab without a line about the stop, an account that keeps its reserve | «Лимит исчерпан. Аккаунт «{аккаунт}» бережёт запас, adehq попробует перенести на него агента после {время}.» | “Limit reached. Account “{account}” is keeping its reserve; adehq will try to move the agent there after {time}.” |
| the same in the title of a blocked move, and in the tab while that account is unread and the tab has no line about the stop | «{роль}: лимит исчерпан, adehq попробует снова после {время}» | “{role}: limit reached, adehq will try again after {time}” |
| the tab under its line about the stop, an account that keeps its reserve | «Аккаунт «{аккаунт}» бережёт запас, adehq попробует перенести на него агента после {время}.» | “Account “{account}” is keeping its reserve; adehq will try to move the agent there after {time}.” |
| the tab under its line about the stop, while that account is unread | «Нет свободного аккаунта, adehq попробует снова после {время}.» | “No free account, adehq will try again after {time}.” |
| the tab under that line, when no next try is known | «Нет подходящего аккаунта для автоматического переноса.» | “No eligible account for an automatic move.” |
| start by the plan, every model overloaded, before the press | «По плану проекта: модель сейчас перегружена у поставщика» | “By the project plan: the provider's model is overloaded right now” |
| recovery waits | «пока модель у поставщика освободится», then the existing «следующая проверка {время}» | “for the provider's model to have capacity”, then the existing “next check {time}” |
| reason of a candidate in the plan | «Модель сейчас перегружена у поставщика» | “The provider's model is overloaded right now” |

A sentence about a kept reserve begins with the limit only where a limit stopped the agent. After a
stop at a bound of the plan or for an account that left it (Accounts §4.4), it has the board's reason
for that stop instead (tasks.md 9.2). While the tab shows its own line about the bound or the limit,
the reason stands there alone: the sentence below begins with the account, or is one of the two that
name no reason. That line leaves the tab at the reset, and the reason is in the sentence again. The
list of skipped accounts in the tab leaves out the one that the sentence names with its time.

Limits shows nothing of an overload, since the account's limit is not the cause. "Started on another model"
is read from the decision of the agent's current generation: the first considered row before the
chosen one that only `capacity_block` kept out. It needs no field of its own.

### Policy, holds and exceptions operations

See [Control §4.3](control.md#43-the-sets) for the operation matrix. The local owner has all operations in this table.
A PM role or an authorized named session with the PM set has the grants shown in the PM column
for its own project (scope P). Other project roles can read decision history under the grants below.
Policy, rules and hold writes and exception recording use `op_id` and return a stored receipt for
an identical resend. A replacement or reset sends a revision object with the policy digest and
engine version. The `pick_rules` feature must be negotiated for the three `pick.rules` operations.
They use the same local-owner access as policy replacement. The legacy policy operations continue
without that feature and keep their release-table response.

Rules preview reads stored observations and the effective launch configuration. It makes no vendor
call, starts no client or server, and stores no choice. Account limits, settings or the plan may
change before Start. The core reevaluates the actual request at admission. The next choice is the
next distinct model and effort the same evaluation can use. It may be absent. A refusal names a
check and an action when the owner can take one. The preview marks an allowed review by the same
maker without changing the review or approval requirements.

A configured route token binds the shown program and provider to the project, planned account and
current account plan. It identifies the effective route without disclosing settings or credentials.
A route or plan change before the person confirms returns `conflict`. The recorded choice is for
the program and configured provider in this project. It is separate from charge and overage
approval. Changing to a different provider requires a fresh choice. Withdrawing a choice requires
a fresh choice even in a project with one program. The core reads the effective provider again at
launch admission.

| Operation | Arguments and result | PM grant |
| --- | --- | --- |
| `pick.policy.get` | Read the rules in force as a whole policy and their revision. `release_kinds` has the running release's own tables: a table of the policy that differs is the owner's. An older core does not send it. An invalid file returns its field diagnostic, the current file digest as the repair revision and, at the owner's computer, its path and text. | None. |
| `pick.policy.replace` | `{policy, expected_revision}`. `policy` is a whole policy or the owner's changes ([Policy file](#policy-file-r4)). Validate it, compare the revision from `get`, then publish atomically and return the new revision and, for a damaged file, the path of its copy as `damaged_copy`. A stale revision returns `conflict` with the current revision. | None. |
| `pick.rules.preview` | `{project_id, task_id?}`. Return all nine kinds, along with the policy revision and the account plan source and revision. Each kind names whether its table is saved for the project, inherited from the owner or generated. Return the first and next qualified model and effort from one evaluation snapshot, or a reason and action when neither can be chosen. Review uses the task when supplied and states when a same-provider review is allowed. Without a task it shows the first model in the rules and says that the choice depends on who wrote the code. This is a display result. The core qualifies the actual review against the task. | None. |
| `pick.rules.reset` | `{project_id?, kind, expected_revision}`. Remove only the named saved kind at that scope. Without a project, remove the owner's shared override. Return the revision using the same mutation receipt and owner check as policy replacement. | None. |
| `pick.rules.provider_consent.set` | `{project_id, account_id, route_token, allow}`. Authorize or withdraw the configured provider for this client in this project. The preview supplies the account, program, display provider and token for the choice. Compare against the current planned account and effective route before writing. Return the committed provider choice. An identical resend returns its receipt. | None. |
| `pick.hold.list` | Optional `project_id` for the owner, required for a PM. Return active holds with ID, account, reason and expiry. The project filter covers primary and approved overflow accounts. | P. |
| `pick.hold.set` | `{project_id, account_id, until, why, confirm_impact?}`. Store one active account-wide hold with issuer, reason, expiry and a new hold ID. Require a future expiry at most 30 days from admission. | P, for an account in the effective plan or its approved overflow. |
| `pick.hold.lift` | `{project_id, account_id, hold_id}`. Lift that hold and record who lifted it and when. A stale ID conflicts if another hold replaced it. Repeating a lift of the same expired or lifted hold has no further effect. | P, for an account in the effective plan or its approved overflow. |
| `pick.exception.record` | `{project_id, start_op_id, tuple, owner_words, said_at}`. Record the owner's exact dated authorization for this named start and supported tuple. Return its ID. | P. The PM records the owner's authorization. |
| `account.pace.set` | `{account_id, pace}` with `slowed` or `full`. Return the pace in force and, for `full`, its `until`. Set by value, so a resend changes nothing. `full` without a readable weekly reset returns `pace_reset_unknown` with its `why` (Accounts §6.4) and changes nothing. An unknown value is `invalid_argument`. | None. |

The CLI exposes these as `ade pick policy get|replace`, `ade pick hold list|set|lift`
and `ade pick exception record` with the same grants. The owner editor uses the same operations. The CLI also exposes
`ade pick history` with optional task, role, cursor and page size filters. `account.pace.set`
is an operation of the `accounts` feature and has no CLI command. The pace in force is read with
`usage.limits` ([Usage §2.8](usage.md#28-pace-near-the-limit)). Keep holds in the store so policy replacement preserves them. Holds affect
all projects using the account and expire at `until`.

Every start where ADE chooses the account reads the holds in force from the store at that
moment: a first start, a restart, a continuation, a move at a limit, a recovery on another
account and the plan's preview. A lifted hold, or one whose `until` has passed, does not count.
A held candidate has the blocker `account_held` and its `until`. When no account is left,
`no_account` lists the candidates with their reasons, and a hold is the cause for one whose only
reason is `account_held`. A role that stopped with a hold in its way waits for its person
([Waiting §2](waiting.md#2-the-reasons)).

A hold does not touch work that already runs on the account, and a move's rollback returns to
it. An account that a person names is never replaced: the start, restart, move or handover is
refused with `account_unusable`, `reason: "account_held"` and `until`, before a running agent is
stopped.

Before setting a hold, evaluate whether
it removes the last usable subscription in any affected primary plan, by the start bound. Return
`hold_last_room` with an impact confirmation for the same account, expiry and affected
plan revisions. Show affected plans and give the owner or the authorized PM an explicit
confirm action. The PM sees its own affected project and a count outside scope. Confirm
rechecks the impact before applying the hold. Unknown quota and paid paths supply no
subscription room for this check. A confirmation is a digest of the impact at admission.
The error supplies it as `confirm_impact`, with `plans` and `outside_scope_count`.

An exception can name any adapter-supported tuple, including one outside the kind table.
For its named start, the exception permits an unlisted tuple and lifts `allow_fable: false`
and the applicable effort ceilings.
Retain the owner's words verbatim, their date, the recorder's identity and the approved tuple
in the local approval record. Bind it to the project and start operation. The pick history
stores only the exception ID. The core validates scope and consumes the authorization at
admission, with the same result on a resend. A different tuple or later start needs its own
authorization. Project pause, model pauses, adapter capability, risk, plan membership,
sign-in, holds, quota, spend and review rules still apply. For vendor independence the only
exception is the task journal's subject-bound `TaskSameMaker` approval.

## Inputs and selection (R5)

The evaluator is deterministic for its snapshot, including evaluation time. The core builds
the snapshot from registered accounts and their states, installed adapter capabilities, the
effective policy, ADE-272's effective project plan and ADE limit readings and usage. It never
makes an LLM call for a pick. ADE-272's effective plan interface, imports, explicit role pin
semantics and lifecycle integration are provisional until the plan contract lands. ADE-272
owns which windows its project shares cap. The current proposal defaults to a weekly share
with an optional separate five-hour share. R5b aligns the routed start and account preview
with the shared ranking below.
Readings needed for a decision use Accounts §4.3's bounded refresh
and minimum interval. The core can take a fresh snapshot after refresh. There is no second
round of probes for the same evaluation.

1. Resolve the project, role/worktree, task and requested purpose. Take the task's latest
   assignment and offered subject from the journal. Require a subject for review and check
   the existing dispatch rules and round budget. A paused project returns `project_paused`
   on every routed or non-owner start.
2. Form the options from the effective kind table and accounts in the effective plan. For
   each tuple check requested capabilities (shell, files outside the worktree, public web,
   vision, required launch isolation and resume), installed client, model and effective effort,
   risk, owner policy, and model pause. The core derives capabilities from the actual
   launch profile for the OS. A model pause prevents new sessions. An already-started,
   verified session may continue on its paused model if every other current gate passes.
   A block of [an overloaded model](#an-overloaded-model) follows the same rule and has a known end.
   Design and requests with image attachments require `vision` even when a caller leaves
   that flag out. The adapter declares image input support for the actual client/model/profile.
3. For review, exclude the model makers in Tasks §5.1 across **all** recorded work
   generations, including earlier attempts, fixes, replacements and models later observed
   in the same generation. Use the journal's union even when a generation did no attributable
   commit. An Antigravity row offering a Claude model thus counts as Anthropic. The review
   inherits this check on every continuation and retry. Unknown authorship or unknown
   reviewer maker must be resolved through the task journal before a vendor-independent
   pick can qualify. Apply any explicit author exclusions as additions. Reuse
   Tasks §5.2 for role-level independence and its existing approval path. For vendor
   independence, the same-maker availability check must run this candidate filter at
   model level, including supported overflow, with the exception turned off. When the existing
   review rules allow a distinct reviewer from the same model maker, say “The review uses the same
   model provider as the work.” A possible same-provider review does not change the task's
   strictness, the maker checks, or the approvals required by the existing rules.
4. Apply the account and project plan. The ADE-272 effective plan is the saved ordered
   plan for the project. A new regular project copies the current template at creation.
   Later template edits apply only to future projects. Use ADE IDs. Only eligible rows in
   the saved plan can win. The ceiling and project share cap each account independently.
   Reuse Accounts §4.4's ceiling and project share calculation over
   ADE usage buckets, including its distinction between unset and zero and the attribution
   of use outside ADE. A routing weight from a C1 import is a preference and cannot become
   a project quota percentage ([Import](import.md#project-pins-shares-ceilings-and-holds)).
   A configured hold, account removal, sign-out, project cap or unsafe billing state
   excludes the account. Version 1 automated picks require a subscription with verified
   non-metered launch eligibility as defined by Accounts. They cannot admit a paid or
   grant run, select overage, buy credits or change the plan.
5. Check the applicable vendor windows at full precision. The adapter selects the windows
   that govern the option (including a model-group window where supported). Apply the
   bound of room for this choice ([The two bounds of room](#the-two-bounds-of-room)) and the
   Accounts §4.4 ceiling/share gates. When a configured reserve
   applies, exclude at or above `100 - reserve_pct`; for a new session also require
   `new_worker_room_pct` points below that stop. Independent of these rules, a high-risk
   start excludes a window at or above 90%. For a start that `full` pace covers
   ([The pace of an account](#the-pace-of-an-account)), leave out the start bound, the
   reserve, the new worker room and the high-risk margin on that account. Its windows are then
   open up to the vendor's limit, and the ceiling, share and overflow gates still apply.
   A stale reading after reset needs a fresh read
   even if the ceiling or share has lifted. Unknown mandatory readings exclude the tuple.
   A start on a confirmed Alibaba Coding Plan or Token Plan can qualify without a quota reading.
   The vendor stops at its own limit. A known reached limit, a configured account ceiling or project
   share, and all other applicable launch checks retain their effect. Qwen's manual-move exception
   applies only to its existing path. Other Qwen routes use the configured-provider start rules above.
   If all blockers are time-bound and known, return the earliest time at which a tuple
   could pass (the earliest of each tuple's latest blocker times). A reset forecast is a
   time to reevaluate.
6. Apply the account's burst cap to admitted new-session starts in the last rolling 20
   minutes. Pending start admissions count until settled. At the cap, the oldest counted
   start's window end is the next slot, subject to other gates. A warm continuation
   consumes no start slot. For a new, unbound worker, preserve Claude reserve by demoting
   all Claude rows below eligible non-Claude rows outside `stay_kinds` when the primary
   plan has exactly one Claude subscription with room and projected exhaustion precedes
   the earliest known reset of another eligible Claude subscription held by a quota gate.
   Project each applicable window using its positive utilization change per hour since the
   oldest available sample in the current window. Require the configured minimum sample span
   and weekly floor on the current Claude account before projecting any window. Use the
   earliest projected stop. A projection for a start ends at the start bound and one for a move at
   the move bound. For an account at `full` pace the stop is the one in force for it.

   For a new, unbound worker, pass over a Claude subscription that has used 90% or more of its
   general weekly window when another Claude subscription of the same pool has used less than
   50% of its own and passes every gate for the same tuple. The account passed over stays
   eligible and goes behind the pool's other accounts for that tuple (step 7). The event is two
   subscriptions of which the first in the plan is nearly used up while the week of the second
   goes unused. By default the rule decides from 90% to below 98%, the start bound. Without such
   a spare the account keeps taking ordinary work up to that bound. A saved bound of 90 leaves
   the rule only exactly 90%, and a lower one nothing. It does not apply to an account at `full`
   pace.

   For a fresh pick of an option marked `while_lasts`, project each
   eligible account's applicable weekly usage at its positive rate over the last six hours.
   Use verified samples that span those hours in the current weekly window, with a known reset.
   Compare the projected time to the account's applicable weekly stop with that window's reset.
   While less than 10% of the window is used, the projection counts only when its samples span
   at least four hours, which the six hours above already ensure, and the stop comes no later
   than 48 hours after the last sample. The event is a burst at the start of a week, which says
   little about its other days. An account at `full` pace counts as one without a projection.
   When every account in the pool that could start that tuple reaches its stop before reset,
   rank the row behind its kind's other options in the same reserve group. Keep kind-table
   order among demoted rows. Apply Claude reserve first when both preferences apply.
   An account with no positive rate, insufficient history or a missing reset leaves the row
   at its normal rank. Record which account, weekly window, rate and projected stop caused
   the demotion. The Claude reserve and weekly pace projections use their own sample spans.
   This preference cannot bypass any eligibility gate.
7. Honor a valid explicit override, or prefer an eligible continuation/retry tuple as specified
   below. For each pool, rank remaining candidates by kind-table row (client, model, effort)
   after the reserve and weekly pace preferences in step 6. Within the same tuple, break ties
   by ADE-272 plan position in the primary pool or overflow-list position in the overflow pool.
   For a new, unbound worker two things go before that position: accounts at `full` pace come
   first, the earliest weekly reset leading, and an account that step 6 passed over comes last.
   Neither moves an account to another pool or changes the order of models.
   Exhaust the primary pool before considering overflow. For work that ADE takes to another
   account, [the agent's own model and effort](#the-agents-own-model-and-effort) goes before this
   order in both pools. For overflow, read the named window
   and require known use at or below the stated maximum, including equality, under the same
   gates. Routed starts, R3 moves and R6 recovery use this ranking. R3 and R6 apply their
   lifecycle checks and ADE-272's failback rules. R6 keeps an eligible exact same-session
   resume binding. A recovery or move uses overflow only when ADE-272 permits those entries
   for that path. A plan with no candidate returns per-option reasons and a retry time when known.
   Routed picks use the plan even when legacy explicit launch resolution would use a role
   preference or a client default.

The kind table keeps model preference, and the imported account order keeps the pick
predictable among accounts offering that model and effort. The old cross-client routing-weight
lottery, current-Claude state and optional research/review/experiment reordering stay private.
There is no silent fallback to all accounts when an explicit plan, pin or exhausted overflow
produces an empty set. C1 translates source pins to plan IDs. Imported ceilings, reserves, burst
caps and project pauses reach this file one by one, each after the owner's own answer
([Import](import.md#selection-rules)). Applying imported holds or overflow extensions takes a separate
owner confirmation under the target rules.

## Calling from role and worker starts

Extend `agent.start` with a negotiated `routing` request (`pick_v1` feature). It carries
`kind`, optional `risk`, structured `needs`, and an intent. Explicit `client`, `account`,
`model` and `effort` are mutually exclusive with `routing`. The project/worktree, role,
task and purpose come from the normal request. A standing role starts with `kind=standing`.
A worker starts with the kind in its brief, and a reviewer starts with task purpose `review`
and that task's offered subject. `ade role start … --pick <kind>` submits the same request as
the owner interface. A queued task dispatch keeps the routing intent and runs selection upon admission.
Internal R3 and R6 callers supply the verified generation, ordered plan and their existing
admission and recovery restrictions when they request a successor. Where R6 already has
an eligible exact resume binding under its contract, it keeps that binding.

Every launch that a person did not ask for follows the owner's rules on every account, whether the
plan picked it, the request names it or a person chose it earlier: the project's pause, the model
pauses, `allow_fable` and the effort ceilings. The person is the owner at the computer or on a paired
phone. The rules are checked at admission, before a running agent is stopped, and again before spawn.
A relaunch that has already stopped its agent is let through. Where the plan picks the account, the
picker makes these checks.

- **A new session** is refused when its model is paused (`model_paused`), when it is a Fable model and
  `allow_fable` is false (`fable_not_allowed`), or when its effort is above the ceiling
  (`effort_above_ceiling`). The pair is the one the launch names, else the one saved with the role.
  The effort is not lowered. An effort that nobody named is not checked, also where the ceiling is
  below the model's own default.
- **A session that goes on** keeps its model and effort, whoever started it: after a limit, a restart
  of the computer, a move without a plan, with a queued task, and in a plain restart. Only another
  model or a higher effort that the request names is checked. A project's pause still applies. A move
  that the plan picks lowers the effort as described in "What still rules over the agent's own pair".
- **What a person allowed stays allowed for that role.** When a person starts a role past one of these
  three rules, ADE keeps with the launch the model, the effort and the rules it went past. A new
  session that an agent asks for may then use the same client and model with that effort or a lower
  one. The next new session that a person starts for the role, or a restart in which they name another
  model or another effort, replaces this. A rule that the owner sets later is not part of it.
- **A start without a model**, for a role that has none saved, is judged by the model in the account's
  settings. Without one, Claude Code counts as `opus`, its default on subscriptions. For a client
  whose default ADE cannot read, the start is not refused.

The refusal is `conflict`. Its `details` have the `reason`, `model` and `effort`, and for an effort
the `ceiling`. Its words tell the agent to name another model or effort, or to ask the owner. Nothing
has been started or stopped. Existing Control permissions, owner consents, account checks and review
admission also apply. An owner approval of another launch setting does not turn a delegated caller
into the local owner.

Explicit launches preserve their existing authorized selection path and leave no row in pick
history, whoever asked: what a person needs of them is stored with the launch and the role
([Who chose the account of a running agent](#who-chose-the-account-of-a-running-agent)). Owner
explicit launches may use the owner's existing manual launch authority. `hand` stays for an
`override`, which has a parent decision and a tuple.

| Intent | Evaluation |
| --- | --- |
| `new` | Choose an eligible tuple for a new role generation. |
| `override` | Replace an unlaunched or refused pick for the same role or task with an exact tuple and a ledger reason code. Available to the owner and the caller entitled to dispatch the original request. A listed tuple uses ordinary policy. An unlisted tuple or owner ceiling exception requires a matching `exception_id` from `pick.exception.record`. Evaluate current gates, including primary-before-overflow. A refusal starts nothing and leaves its parent eligible for re-evaluation. A successful override is recorded as `hand` and supersedes its parent in the admission transaction. |
| `continue` | Require an open task/role and an effective prior decision. Follow an admitted owner override within that same attempt. Keep client/model/effort and prefer the same account while eligible. If its session binding can be proved, use the existing relaunch/resume or task dispatch path. An eligible account change uses that adapter's verified move contract. Otherwise a fresh worker needs a handover and must be admitted by the ordinary task holder rules. |
| `retry` | Require a prior attempt and a typed failure from the lead or verified core evidence. Keep the root, original kind, needs and review purpose. `model` seeks strictly stronger tier, then effort at equal tier, and returns `no_stronger_option` when the applicable table and its fallback are exhausted. `review` and `env` prefer the old eligible choice/binding. `brief` prefers that choice with a fresh session. `limit` goes by the order of [the agent's own model and effort](#the-agents-own-model-and-effort), whether or not the table lists the tuple, and excludes the stopped account for that task until verified recovery of that window. `capacity` applies a 30-minute block to the failed client/model, for Codex at that effort and above, for the others at every effort ([An overloaded model](#an-overloaded-model)). `billing` requires an eligible non-metered account and a fresh session. A provider safety refusal is recorded as a stop requiring a lead decision. |

Override reasons are `owner_preference`, `operator_preference` or `corrected_input`.
The old router's `content-filter` retry selected another model. ADE v1 records
`content_filter` as a terminal stop for the attempt and defers further handling to the lead.
Invalid, crossed-project, closed or superseded parents fail before any launch. Retry and
continue cannot displace a newer live holder or a generation with possible survivors. Reuse
the task holder transaction, role operations lock, generation check, vendor session lease
and Accounts launch checks. Cross-client successors start a fresh conversation through the
handover path. A review retry cannot spend a new round until the normal review admission
rules accept it. The core distinguishes a route from proof of spawn, session identity or
receipt of a first brief.

Evaluate outside the start's write transaction. At admission, compare the policy, hold and plan
revisions, the pace in force on the accounts, the readings and usage revision that determine eligibility, the task subject and
holder, and the role generation against the evaluated snapshot. Re-evaluate on a changed
input before committing, within the request deadline. If a needed input cannot be revalidated
within that bound return `pick_state_changed`. Atomically write the decision, start intent,
slot reservation and assignment/operation receipt where applicable. Recheck mutable launch
gates immediately before spawning using the same tuple. If they change, settle that launch
as refused and require a fresh start operation for another tuple.

A hold set after the choice counts too. A launch is admitted by the write that records its new
generation. Until then a start, an automatic move at a limit and a recovery on another account
choose again within the same operation, and the held account is passed over. A failback has only
one possible target: a hold found before its move is recorded leaves the agent running where it is,
and one found later fails the move with the agent already stopped.

Once the launch is admitted, that operation does not choose again and no process starts:

- A start settles as `pick_state_changed` with the held `account_id` and its `until`. The next start
  chooses another account.
- An automatic move is recorded as failed, and the agent stays stopped until someone starts it.
- A recovery's attempt is recorded as failed. The episode's next attempt, after its retry delay and
  while it has attempts left, looks for an account again.

Duplicate `op_id` plus
identical arguments returns the original receipt. A reused ID with different arguments
conflicts. Startup settles interrupted intents via the normal launch reconciliation and
never spawns twice from a receipt.

## Decision history

The core store owns append-only decisions and launch status events. `pick.history` reads
a page by project, optionally filtered by task or role, with a stable sequence cursor.
The local owner and callers with project-scoped task read permission may read it. The
Models view can show the receipt using the existing project and task references. Denied
caller permissions stay in the ordinary operation audit. Each authorized evaluation
persists its selected or refused result, by the rules below. A refusal creates no worker
or assignment. If a selected decision cannot be persisted, the start cannot proceed.

A selected decision is written in the transaction of its earliest durable admission: the spawn
intent of a first start or a recovery, the receipt of a relaunch or of a replacement that a
person asked for, or the move or handover record that the core makes by itself. So one decision
has one record, a repeated operation adds none, and an admission whose record cannot be written
does not happen. A choice that something changed before its admission is made again, and only
the admitted one is kept. A replacement that waits for its person goes on with the same decision
once it is confirmed. A refusal that cannot be written is still returned as that refusal, since
nothing starts either way.

`op_id` is the operation that asked. A choice of the core has the id of its move, of its
handover or of its recovery attempt, and the actor `core`. A refused start leaves no receipt, so
the same operation can be sent again and admitted: the store's column keeps `refused:<op_id>` for
the refusal, the record itself keeps the plain id, and a lookup by operation finds only the
admitted decision. A refused first start has no `role_id`, because no role was created.

When nobody waits for the answer, the same refusal can come at every look. It is written again
only when its code, an account or a reason differs from the role's last decision. A changed time
alone is not news, and an admitted decision in between ends the comparison.

Only the plan's choices are recorded. A launch that the plan did not choose has no row, and
[the next section](#who-chose-the-account-of-a-running-agent) says what tells a person about it.

| Record | Required fields |
| --- | --- |
| Decision | Decision ID, UTC time, operation ID, actor, project, role/worktree and optional task and subject IDs, intent and parent, assignment method (`rule` or `hand`), hand reason if applicable, original/effective kind and risk where supplied, capability bits, policy/engine, hold and plan revisions, optional exception ID, and selection or refusal code. When slowing down changed the result, `slowed_from`: the first candidate that would have been chosen without it, as `{account_id, reason, window, used_percent, until}` with a reason of [The pace of an account](#the-pace-of-an-account) or `claude_reserve`. `until` is null when no reset is known. `own` when the agent goes on with another pair than its own ([The agent's own model and effort](#the-agents-own-model-and-effort)). |
| Evidence | Ordered considered account/client/model/effort tuples with eligibility or reason codes, relevant limits (window, measured percentage, evidence time, reset), ceiling/share verdict, reserve/pace facts used, the end of `full` pace on an account where it was in force, for `claude_week_spare` the other account and both weekly percentages, excluded model makers and journal revision. Use the snapshot's actual ordered rows, never a later reconstruction from current settings. |
| Outcome event | Decision ID, sequence and time, state (`admitted`, `spawned`, `verified`, `refused`, `failed` or `interrupted`), generation/assignment and reason code when present. Publish from committed state so a reconnect sees the same history. |

The last four states settle a decision. `refused` is a gate, a hold or a plan that changed between
the admission and the spawn; `failed` is a start that broke or an agent that exited before its
session was verified; `interrupted` is a stop, a cancelled replacement or a core that ended
before that. The settling event has no `generation` when the decision never got one, because the
next launch takes that number.

Keep task-linked rows as long as the task journal retains them; tasks are kept while their
project is registered, so these rows are too. Apply the terminal retention
period (90 days) to settled taskless rows, preserving referenced parents until their last retained
child expires. Use ADE IDs and typed metadata. Brief text, raw vendor responses, output,
executables, filesystem paths, credentials, transcript and vendor session IDs stay out of
this history. Display names are joined through existing ADE permissions when rendering.

`slowed_from` is the one source for what a person reads about slowing down at an agent. A role
that runs elsewhere has it in `active` of `account.plan.preview`. A refused start returns it in the
details of `no_account` beside the candidates and `retry_at`, and the preview of a start that the
plan cannot place has it beside `next: null`. A role that found no account carries the reason in
its skipped accounts ([Accounts §5.3](accounts.md#53-the-admission-rule-and-choosing-the-target)).
No task waits for the end of a slowdown: a dispatch that finds no account is refused to its caller,
and a queued one goes on with the session's own account. The words are in
[Usage §2.8](usage.md#28-pace-near-the-limit).

### What a refusal says

Event: a project's accounts are at their limits, a person starts an agent and reads that the client
has no registered account. The accounts are there, and the person has to wait for the reset.

Every refusal by a plan has `details.reason`; one without a plan has it only as `no_default`
([Accounts §3.1](accounts.md#31-launch-account-order)). For a plan's refusal the window names
the first cause that holds:

1. A pause of the project, a hold, an overload, a slowdown or a chosen client, as described above.
2. A limit: an account that needs nothing but time is out for its limit, a ceiling, a share or a
   reserve. The project's plan has no account with room in its limits.
3. A limit that was not read, of an account that needs nothing else.
4. A missing sign-in, unless another account comes back by itself.
5. The plan has no account of the only client that was weighed.
6. Otherwise the plan could not choose an account.

An account that also needs a person, for a sign-in for example, is not out for its limit: the reset
would not help it. `retry_at` leaves it out in the same way, so the time never contradicts the cause.
The time follows whenever `retry_at` is there, also before the press, where the preview names no
account. At a stopped agent the plan's row then gives way to that line, which has the same time.
"No registered account" stays for a start without a plan whose client has none.

### Who chose the account of a running agent

Event: an agent runs on an account that somebody named, or on the one a person once chose for its
role. The person sees nothing and cannot tell whether they chose it or ADE did.

The store answers this without a new record. Every generation keeps the account it started on, and
the ID of the plan's decision when there was one. The role keeps the account the person chose for
it, written with the launch or the finished move that used it. So `account.plan.preview` of a role
returns the answer in `active`, the account of the generation that runs now:

| Field | Value |
| --- | --- |
| `active.chosen_by` | `person`: the account is the person's choice for the role. `plan`: it is not, and the plan chose it for a launch of the current stay. Omitted when neither holds, and by an older core. |
| `active.slowed_from` | With `plan` only: `slowed_from` of the newest decision of the current stay, in the form of the refusal's details, `until` as a timestamp. Omitted when that decision has none or its row has passed its retention. |

**An old record never explains the agent that runs now.** The current stay is the unbroken run of
the role's launches, up to the current one, on the account it runs on. A launch on another account,
or on none that ADE knows, ends it. Only a decision of a launch in the stay counts, so a reason from
before the agent left an account does not come back with it. A restored window, a recovery on the
own account, "Restart and go on" and a queued task go on in the same stay: the agent is still there
for the reason it came, and the reason outlives a restart of ADE. `outcome` of the same answer, the
last switch, follows the rule too. A finished switch is returned while the role is in the stay that
it began, and a failed one until the next launch after it.

| How a launch got its account | Row in pick history | What tells the person |
| --- | --- | --- |
| The plan chose it: a start, a relaunch, a replacement, a move or a recovery | Its decision, as above | `plan`; after a switch also `outcome` |
| The person named it: a start, a relaunch, a replacement or `account.move` | None. The launch or the finished move writes the choice to the role | `person` |
| The person had chosen it earlier | None. The role has the choice | `person` |
| Another role or a command line session named it | None. The store does not tell it from a session on its own account | Omitted, unless it is the account the person had chosen. The tab's header says who started the role |
| The same session goes on where it lives: a press while the account has room, "Restart and go on" (also by the core when a limit has reset), a queued task, a recovery on the own account, a restored window | None. Nobody chose anything | The answer of the stay it goes on with |
| A past session that ADE takes up | None | `person` when they named the account, else omitted |
| A move that goes back | None for the return. A decision behind the move settles unverified | `outcome`, until the next launch |
| Any of these, refused | None. Nothing starts, and the refusal names the account and the reason | An agent that still runs keeps its answer |
| Any launch in a project without a plan | None. The order of [Accounts §3.1](accounts.md#31-launch-account-order) gives the account | Nothing: the tab does not ask for this preview |
| A preview | None. Nothing starts | |

There is no store step and there are no new rows. The preview reads the launches of one terminal, one
row of the role's accounts and one decision, all by key. The other form, a `hand` row for each such
launch, was not taken. A selection needs a model and a pool, which these launches may not have. The
entries of `pick.history` are a closed set that every reader would have to learn. The row would
also say again what the launch and the role already keep, and outlive both with its task.

#### What the agent's tab says

The person's choice stands in the row of the current account and adds no line. The reason for
another account takes the place of the line about the last switch, so there is one line about the
account or none.

| Case | Russian | English |
| --- | --- | --- |
| `chosen_by: person`, in the row «Сейчас» (“Current”) after the account | «выбрали вы» | “you chose it” |
| `slowed_from` | The two sentences of [Usage §2.8](usage.md#28-pace-near-the-limit), "started elsewhere" and `claude_reserve` | |
| `outcome`, unchanged | «Переключил с {откуда} на {куда}» and the lines beside it | “Switched from {from} to {to}” |
| `outcome.model`, a second line under it | «Сменил модель с {прежняя} на {новая}: {причина}.» Without a reason it ends after the new model | “Changed the model from {old} to {new}: {reason}.” |
| `chosen_by: plan` without a reason, or omitted | Nothing | |

The line shows the first of these that applies:

1. The window's own move while it runs, and a switch that failed, as before.
2. `slowed_from`, when it names another account than the current one, `until` has not passed, no
   blocked move stands in the tab, and the last switch, if there is one, left that same account.
3. A finished switch.

So a switch away from the slowed account reads once, with its reason. When the agent left an
account at its limit and only passed over a slowed one, the switch is what the person sees, and
Limits shows the slowed account. While a move is blocked, its list already names each slowed
account with its time.

**A role that went on with another model says so.** Event: a session cannot go on, at a limit or
after a restart of the computer, and the core opens a new one by the plan. The old model is
forbidden, paused or overloaded there, so the role goes on with the next one, and the person sees
only that the account changed. `outcome.model` has both names, and `reason` says what kept the old
model off the account the role went to:

| `reason` | The picker's reasons there | Russian | English |
| --- | --- | --- | --- |
| `not_allowed` | `fable_not_allowed` | «новые сессии на прежней запрещены в настройках» | “new sessions on the old one are off in settings” |
| `paused` | `model_paused` | «прежняя на паузе» | “the old one is paused” |
| `not_on_account` | `account_model_unavailable`, `model_unsupported`, or the account is of Claude Code or Codex and the old model of another maker | «на этом аккаунте прежней нет» | “the old one is not on this account” |
| `no_room` | `vendor_limit_reached`, `no_room`, `reserve_reached`, `new_worker_room`, `high_risk_margin`. Only Antigravity counts limits by model | «для прежней не хватило лимита» | “too little limit was left for the old one” |
| `overloaded` | `capacity_block` | «прежняя была перегружена» | “the old one was overloaded” |

The first that applies in this order is said. No reason is given when none of them applies, when the
decision has passed its retention, and when the plan brings the agent back to its own model.
`outcome.model` is omitted when a person asked for the new session, when the old model has no name,
and when both names can stand for one model: only the effort differs, or one is a Claude name
without a version, such as `opus`, of the other's family. It is also omitted after a recovery whose
decision has passed its retention, since nothing then tells that session from one a person asked for.

`active` is null for an agent that does not run, and the tab then says what the next start takes,
with «этот аккаунт выбрали вы» (“the account you chose”) where it applies. The two never stand
together. One press has one answer: while that line names an account that can start, the plan's row
«Следующий» (“Next”) is left out, whichever account it names. The row stays when the chosen account
cannot start, since it is what a start by the plan would take. The line of a switch stands in the tab's header alone, which every view of the agent has
above it, also beside an open dialogue and on a phone. A window asks again when the generation or
the state of the session changes, as before, when `account.move.updated` ends a move, since that end
writes the person's choice and a move that goes back changes nothing else in the tab, and after a
refused press, so that no row offers what the refusal has just ruled out.

## Private tools and platform proof

Existing private skills, hooks, MCP integrations and scripts remain installed outside the
public repository. Where they need ADE selection, launch or history, the configured tool calls
the ADE CLI or core through Control's existing permission boundary. ADE may run a private
hook or MCP tool configured by the owner through the existing adapter integration. The
policy has no command runner. The legacy private router remains usable for work outside
ADE and during the staged cutover. ADE's normal routed start uses the core evaluator.
For an ADE UI start, the launch form supplies the kind from the role or task when set
and supplies `standing` for a standing role. For an unlabelled worker started from the UI,
ADE's local launch integration invokes the owner's configured private classifier if enabled.
It passes the brief through the configured adapter, accepts only structured kind, risk
and capability suggestions, and submits them through the routed start path. The task's
purpose and any stricter declared requirements take precedence. If the classifier is
unavailable or its reply is invalid, the launch form asks for a kind before requesting a pick.
Classification by model prompt, API grants and credit budgets, experimental arms and
teammate dispatch remain private or await their own native contracts. A private tool's
returned choice confers zero authority to skip ADE admission.

| OS | Native coverage and limits | Hosted evidence for implementation heads |
| --- | --- | --- |
| Linux | JSON validation, deterministic pick, SQLite history, routed CLI/IPC and adapter launch on the native PTY/process layer. Real quota sources depend on the installed client and account. | Full Linux gate exercises the shared evaluator, persisted admission and fixture launch, including changed quota/holder, duplicate receipt and restart. |
| macOS | Same policy and store, native IPC, PTY and piped quota adapters where supported by the installed client. | `macOS check and unit tests` and `macOS Clippy and loopback tests` on `macos-15` run types, web build, Clippy and native Rust/UI tests, including loopback and desktop Rust test groups. Add the shared evaluator/store and fixture routed launch to the implementation's Rust tests. |
| Windows | The same policy, evaluator and store can run on native fixtures. Live routed starts need W1 PTY and piped child processes, W2 staging and W3 local IPC. Until these land, a missing launch/probe capability is reported as `platform_unsupported` or unknown quota, according to the failed step. | `Windows check and unit tests` on `windows-2025` runs types, web build, native Clippy and unit tests. Its unit step is currently report-only (ADE-49). Read the actual step outcome for picker/store evidence. W1–W3 must provide a green native fixture launch and IPC test before live Windows support can be claimed. |

The workflow is [gate.yml](../../.github/workflows/gate.yml). A docs-lane green checks this
head's documentation and history. It does not exercise the proposed implementation on any OS.
Hosted fixtures can prove platform plumbing and launch admission. They do not establish a
user's live authentication, real quota or installed-client support.

## Implementation cards

Sizes are estimates in changed lines, including the acceptance cases in the named test paths.

| Card | Files and behavior | Size and dependencies | Acceptance |
| --- | --- | --- | --- |
| R4 policy and selection | New `crates/ade-core/src/pick/{mod,policy,evaluate}.rs`, `pick/default-policy.json`, `pick/version-1-tables.json`, `pick/tests.rs` and `contracts/core-ipc/pick-policy.schema.json`. Reuse `accounts/gate.rs`, adapter capability checks and `tasks/independence.rs`. Wire effective plan reads through `store/accounts.rs`. | L, 900–1,300. Accounts §§3–4 and provisional ADE-272 plan/C1 mapping. | Native table-driven policy validation and snapshot evaluation. Cover kind order, account ties, paused models, vision, overflow, both quota gates, holds, default burst and reserve. Verify weekly pace demotion only when every eligible account projects past its stop before reset, with missing evidence retaining table order. Include a mixed OpenAI and Anthropic author task where only a Google reviewer qualifies, and continuation/retry cases. |
| R5a store, wire and history | New `crates/ade-core/src/{store,wire,cli}/pick.rs`, next schema migration, `crates/ade-core/src/ipc/dispatch/pick_calls.rs`, Control grants, and `contracts/core-ipc/pick.schema.json` with named conformance fixtures. Implement policy, hold, exception and history operations. Move the five planned hold, exception and history entries from Control §4.5 into the §4.3 matrix with the Rust grants, handlers and scoped request examples. | M, 500–800. R4 schema and task/role references. | Reject stale policy replacement, scope PM hold management and owner-word recording, check the 30-day and last-room boundaries, and prove history, restart and idempotency on native runners. |
| R5b launch integration | `crates/ade-core/src/wire/agents.rs`, `ipc/dispatch.rs`, `cli/roles.rs`, `pty/lifecycle/roles.rs`, task dispatch and R3/R6 call sites. Add `crates/ade-core/src/pick/admission_tests.rs`. | M, 600–800. R4 and R5a, task/launch receipts, provisional ADE-272/R3/R6 interfaces, W1–W3 for Windows launch. | One receipt across resends/restart. Audit explicit starts and check all non-owner launch paths. Prove no process after a failed audit write or stale gate, an independent reviewer, shared successor ranking, fresh cross-client handover, same-session continue, and named no-room reasons. With Fable disabled, a dated exception admits Fable high in research for the named start despite the absent row and a lower effort ceiling. A different start still refuses it. |
| R5c owner editor | New `ui/src/core/PickPolicySettings.tsx`, registered by `ui/src/core/settings-registry.ts`, with the policy and hold bindings and named hosted screenshot spec under `ui/e2e/`. | M, 350–650. R5a. | Edit, validate, repair and save with revision conflicts visible. Show active holds and last-room confirmation. Capture the rendered Settings screen in Russian and English at 390, 1024, 1200 and 1440 px with the rail open on desktop. Models history presentation has its own screen change. |
| ADE-557 who chose the account | `pty/lifecycle/managed_plan.rs` (`preview`, `switch_outcome`), one read of the current stay in `store/pick.rs`; `ui/src/accounts/AccountPlanStatus.tsx`, `ui/src/ipc/store.ts`, `ui/src/data/{core,projects}-source.ts`, `ui/src/i18n/{ru,en}.ts`. `active.chosen_by`, the rule for `outcome`, the mark in the row of the current account, the question asked again when a move ends. | S, 450–650, most of it cases. No schema step. | New core cases: an account named at the start and one chosen earlier give `person`, also after a restart of the core; a start of the plan gives `plan`, and still does after a restart; a role that names another account gives nothing and leaves the person's choice; a move by hand gives `person` in a window that did not start it; a move that goes back is said until the next launch; an agent that left an account and came back shows neither the old decision nor the old switch. New unit and browser cases: the row in both languages at 390 and 1440 px, running and stopped. No old case is expected to change: `a_start_on_an_account_the_person_named_has_no_record` states the contract now. |
| ADE-519 what slowing down did to an agent | The same files, then `managed_plan/route.rs` (`preview_launch`), `ui/src/accounts/switch-line.ts`, `ui/src/core/{holds,errors,launch-account}.ts`, `StartError.tsx`, `RoleTabHeader.tsx`. `active.slowed_from`, `slowed_from` of a preview without an account, the line at the agent and the words of a refusal. | S, 450–650. After ADE-557. The sentence about Limits comes with ADE-518. | New core cases: a start on the second account has `slowed_from` in `active`, also after a restart; an account of the person has none; the three previews have it when every account is slowed, and none when a limit is the reason. New unit cases: each row of the order of the line, `until` passed and unknown, the same account, `claude_reserve`, a blocked move. New browser cases in both languages at 390 and 1440 px: the line at the agent, a refused start and a refused restart, a form before the press. No old case is expected to change, since none gives a page `slowed_from`. |
