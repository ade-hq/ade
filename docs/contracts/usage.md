# ADE usage contract: «Лимиты», «Расход» and «Модели» (S4)

Task ADE-125, 2026-12-12. Contract only: no product code. The three cards of section 7 build against it. It extends `docs/contracts/core-ipc.md` (the envelope, operation conventions, errors and events, cited as "core-ipc N"), and reads what `docs/contracts/accounts.md` ("accounts N") and `docs/contracts/adapters.md` ("adapters N") already define: the limit readings and gates, the project accounts, the usage ledger. It adds three read operations, one event and a rate table file, and no store table.

Why a new file rather than a section of an existing contract: the views join the accounts registry (S10) with the usage ledger (S2) and add a feature of their own. Neither contract owns both, and both already leave the views to S4 (accounts 4.3, adapters 7). core-ipc 17 names what this contract changes there, as core-ipc 13 to 16 do for the S2, S5a and S3 contracts.

Words. A "reading" is an account's stored `AccountLimitReading` (accounts 4.1); a "window" is one of its `AccountLimitWindow`s. A "bucket" is a row of `usage_buckets` (core-ipc 13.4): the tokens of one generation, vendor session and model in one UTC hour. An "equivalent" is what a bucket's tokens would cost at a vendor's dated API list price (3.4); a "charge" is money a provider reports it took (3.5). "Must" binds the implementation. The UI names are those of `docs/product.md` ("The rail"): «Лимиты» is the rail section Limits, «Расход» and «Модели» are two parts of Resources («Ресурсы»).

## 0. What exists on main

Read on main on 2026-12-12 (section 9).

| Part | What is merged | Where |
| --- | --- | --- |
| Readings | One stored reading per account, the latest only (`account_readings`); `Account.limits`; `account.read_limits`, which reads at most once per `reading_min_interval_ms` (60 s); `account.updated` on a new reading. Readers: Claude Code from the status line of a running session and the idle `/usage` probe on a qualified CLI; Codex from the app-server probe; Antigravity from `agy usage --json`; Qwen Code only from the subscription's quota error, which never goes stale until a successful turn clears it. | accounts 4.1-4.3, 7; `crates/ade-core/src/accounts/limits.rs` |
| Gates | The subscription ceiling (`Account.ceiling`) and each project's share (`account.project.get` → `shares`), computed when read. | accounts 4.4 |
| Project accounts | The allowed list in order (`project_accounts`), roles' saved accounts (`role_accounts`), each tab's bindings (`terminal_accounts`). | accounts 3.1, 3.4, 7 |
| Usage | `usage_buckets` and `usage_records`, kept 400 days; written for role tabs of Claude Code, Qwen Code and Antigravity CLI with a verified binding. Codex writes none: its usage intake is not built (adapters 7 rule 1). `cost_usd_estimate` is null in every bucket: no adapter reads a client's own estimate. `agent.usage` pages raw buckets. | core-ipc 13.4; adapters 7, 8; `crates/ade-core/src/store/claude.rs` |
| Outcomes | Nothing records which task a session worked on or how the task ended: the task journal is S3's. | core-ipc 7 |
| Charges | ADE holds no API key (accounts 1.7, A6). The build plan's client table found no supported subscription billing feed for any of the four clients, and a credit balance, such as the one the Codex app-server reports, is not a charge. | build plan (task ADE-1b), "Limits, spend and model data" |
| UI | The rail sections «Лимиты» and «Ресурсы» show «Пока нет данных» (`ui/src/shell/SectionPage.tsx`). The project overview's «Лимиты проекта», «Расход» and «Модели» (`ui/src/overview/LimitsCard.tsx`, `SpendCard.tsx`, `ModelsCard.tsx`) draw demo data: «Лимиты проекта» has a month window no client reports, «Расход» shows a share of a token budget no contract defines, and «Модели» ranks models by closed tasks, which nothing counts. The single-agent page's «Лимиты агента» reads `Account.limits` and stays as it is. | `ui/src/overview/`, `ui/src/core/SingleAgent.tsx` |

## 1. Rules for all three views

1. Four quantities, never mixed. Limit readings are percents of a vendor's windows and include use outside ADE. Tokens are what ADE recorded from its own role sessions. Equivalents are tokens times a dated list price. Charges are what a provider reports. A view never derives one from another: no tokens from a percent, no charge from an equivalent.
2. Unknown is shown as unknown, with its reason (2.2, 3.3, 3.6). No value is filled in, interpolated or shown as zero. `docs/product.md` says the same for the overview: a block without data shows an empty state.
3. The core computes and the views draw: freshness, window classes, the headline window, ordering, equivalents and coverage come from the core, so the window and a paired phone show the same thing and no rule lives in two places. The gates of accounts 4.4 are computed the same way.
4. One screen on a phone. Each view is one list of one-line rows; a row opens in place to its detail on tap, one row at a time. No view is a form.
5. Only what exists. «Модели» shows no rating until outcomes are recorded (section 4).

## 2. «Лимиты»

### 2.1 A row

One row per live account: the client's mark and the account's label, its headline window (2.3) as a bar with the percent and the reset time, and the reading's state (2.2). The row's detail lists every window of the reading, the source and read time, the subscription ceiling, and the projects that use the account with each project's share (2.5).

### 2.2 Reading state

The core gives each account one of:

| `state` | When | Shown |
| --- | --- | --- |
| `fresh` | A reading with at least one window, read at most `limit_fresh_ms` (accounts 4.2, 300,000) before `as_of`. A reading with source `qwen_quota_error` is always `fresh`: it holds until a successful turn clears it (accounts 4.1, 4.5). | the windows |
| `stale` | Such a reading, read earlier than that. | the windows, muted, with «устарело» and the read time |
| `none` | No stored reading, or one without windows; `why` says which case. | the reason text of 6.5, no bar |

`why` for `none`, first match wins. Each case is what the readers of accounts 4.1 do, so the view repeats the reader's decision and adds no rule of its own:

1. `signed_out`: the account's `sign_in.state` is `signed_out` or `expired`. A changed sign-in deletes the reading (accounts 4.3).
2. `unreadable`: a reading is stored with no windows, as an unreadable `agy usage` report gives (accounts 4.1). Its `read_at` is returned.
3. `probe_blocked`: a Claude Code account with no running session of it, whose idle probe is blocked for the qualified CLI version (`claude_usage_probe_blocks`, accounts 4.1, 7).
4. `no_source`: the client has no reader for this account: a Qwen Code account (no quota error stored), or a Claude Code account with no running session that the idle probe does not qualify (`claude_usage::eligible` false: not a Pro, Max or Ultra sign-in, or managed settings found).
5. `not_read`: anything else: never read, or the last read failed, which stores nothing (accounts 4.1).

`partial` is true for a `fresh` or `stale` reading whose verdict, computed at its `read_at` without the freshness rule, is `unknown` (accounts 4.2): a window without a percent, or fewer windows than the source reported. The row adds «прочитаны не все окна».

A window has `state` `reset` when its `resets_at` is at or before `as_of`: its percent belongs to the window before, and the row shows «окно сброшено в HH:MM, новых данных нет» in place of the bar. Otherwise `current`. The gates of accounts 4.4 count a reset window as 0%; the view does not, because it shows facts, not a cap's working assumption.

`next_change_at` is the earliest time any row would change state by the clock alone: the `read_at + limit_fresh_ms` of each `fresh` reading other than a Qwen quota error, and the `resets_at` of each `current` window. Null when there is none. The view asks again at that time (2.7).

### 2.3 Window class and headline

Each window gets a `class` from its length:

- `five_hour`: `window_minutes` is 300, or it is null and the name is `five_hour`;
- `week`: `window_minutes` is 10,080, or it is null and the name is `seven_day` or starts with `seven_day_scoped.`;
- `other`: anything else (Qwen's `quota`, Claude's `spend_limit`, an unknown length).

This covers every reader of accounts 4.1: Codex and Antigravity windows carry their minutes, and accounts 4.4 already gives Claude's names these lengths.

The `headline` is the name of the `current` window with the highest use, a `reached` window counting as 100, ties going to the window listed first. Null when no `current` window has a percent or is reached. The phone row draws the headline only; the detail draws all.

### 2.4 Order: the project's accounts first

With a project (`project_id`), each account has a `place`, and the accounts come in this order:

1. `allowed`: in the project's allowed list, in its order (accounts 3.4);
2. `role`: not allowed, but the saved account of a live role of the project (`role_accounts`) or bound to a role tab of the project (`terminal_accounts`);
3. `used`: neither, but with buckets of the project in the last 720 bucket hours;
4. `other`: every other live account.

Within 2 to 4, and in the global view, accounts go by client in the order `claude_code`, `codex`, `qwen_code`, `antigravity`, the client's default account first, then in `account.list` order (creation time, then id). The global view has no `place`.

Each account carries `projects`: the live projects related to it, each with its relations (`allowed`, `role`, `used` as above), in project list order. The global view thus shows across projects which project draws on which account.

### 2.5 Ceilings and shares

- `ceiling`: the owner's subscription ceiling with its gate, as `Account.limit_ceiling_percent` and `Account.ceiling` (accounts 3.4, 4.4); omitted without a ceiling.
- `share` on a project of `projects`: the project's share of a subscription with its gate, computed as `account.project.get` computes `shares` (accounts 4.4); present only when the project has a non-null `limit_share_percent` and the account is a subscription.

The detail shows «Потолок adehq 90%: сейчас 62%» and «Доля проекта 50%: сейчас 31%», with the reset time when a gate is `at`, and «нет данных» when a gate is `unknown`. Under the windows it says that a vendor's limit counts everything the account spent, including use outside adehq (accounts 4.4).

### 2.6 Reading on open

When the view opens, or the project overview's limits block opens, the UI calls `account.read_limits` for each listed account that is `stale`, `none` with `not_read`, or `none` with `unreadable`, at most four at a time. The core's minimum interval bounds the reads (accounts 4.3). It does not call it for `no_source`, `probe_blocked` or `signed_out`. A row shows «читаю…» while its call runs. The detail has «Обновить», which calls it for that account. A paired phone has the grant (accounts 6.1).

### 2.7 Updates

The view asks `usage.limits` again, at most once per 500 ms, on `account.added`, `account.updated`, `account.removed`, `account.project.updated`, `role.added`, `role.removed` and `usage.changed`, and at `next_change_at`. An account that a role starts using without any of these events appears at the next one; a role start produces usage soon after.

## 3. «Расход»

### 3.1 Tokens and periods

A period is a whole number of bucket hours ending with the current one: `to` is the start of the UTC hour after `as_of`, and `from` is `to` minus 24, 168 or 720 hours for `24h`, `7d` and `30d`. A bucket counts when `from ≤ hour < to`. Periods roll; they are not calendar days, so they mean the same in every time zone.

Each row carries:

- `tokens`: the sums of the bucket fields of adapters 7. `reasoning_tokens` sums the buckets that report it and is null when none does. The UI does not show it: reasoning is inside output (adapters 7).
- `counted_tokens`: `input_tokens + cache_write_tokens + output_tokens`. The row's headline number and its sort key. Cache reads are left out because they reread context a session already sent; they would otherwise outweigh everything else, so the detail shows them separately and says why (6.5).
- `sessions`: the number of distinct `(client, session_id)` with a non-empty session id.
- `equivalent` (3.4), and on account rows `charges` (3.5).

`total` sums every bucket of the period under the filter, rows and unallocated alike.

### 3.2 Dimensions, filters and order

`by` is one of `project`, `account`, `model`, `role`. A row's `key` names it:

- `project`: id and name; `removed` when the project was removed (core-ipc 6.6 keeps it as a soft-deleted row);
- `account`: id, label and client; `removed` for a removed account (accounts 1.3);
- `model`: client and model id. The client is part of the key, since one model id can run under two clients at two prices;
- `role`: id, key, title and project; `removed` for a removed role.

`filter` narrows the buckets, every field present applying: `project_id`, `account_id` (null selects buckets without an account), `client`, `model` (with `client`; the empty string selects buckets without a model) and `role_id`. Removed projects, accounts and roles may be named. An id the store never had gives `not_found`.

Rows go by `counted_tokens`, largest first, then by label (model id for models) in code point order, then by id. At most 1,000 rows; when there are more, the rest are summed into one row with key `rest`.

A row's detail asks the same operation again with the row as the filter and the next dimension: project by role, account by model, model by project, role by model. Within a project scope the UI does not offer `project`, and the detail of an account or role goes by model.

### 3.3 Unallocated

A bucket whose dimension value is not known is not in `rows` and is not spread over them. It goes into `unallocated`, one row per client:

- `by: account`: buckets with no account (`account_id` null: a generation launched without a binding), key `no_account`;
- `by: model`: buckets with no model (the empty string), key `no_model`.

Every bucket has a project and a role (core-ipc 13.4), so those dimensions have no unallocated rows. The view shows unallocated rows apart, under «Без привязки». Its footnote says that only ADE's role sessions are counted: a client started in a plain tab or outside ADE is not in the ledger, though it is in the account's limit (accounts 4.4).

### 3.4 Price equivalents

An equivalent is the price of a bucket's tokens at the rate in force at the bucket's hour, from the rate table (5.11). No other source gives an equivalent: not a guess for an unknown model, not a neighbouring model's price, not the client's own estimate.

- Rate lookup, per bucket: the entries of the bucket's client that match its model, an exact `model` before any `model_prefix` and a longer prefix before a shorter one; among those, the entry with the latest `from` on or before the bucket hour's UTC date. No entry: the bucket is unpriced.
- Amount: `input_tokens × input + cache_write_tokens × cache_write + cache_read_tokens × cache_read + output_tokens × output`, with the entry's prices in micro-units of the currency per million tokens, summed exactly over a row's buckets (128-bit integers) and divided by 1,000,000 once per row, rounding half up to a whole micro-unit. Rows are rounded separately, so rows may not add up to the total to the last micro-unit.
- `state`: `priced` when every bucket of the row is priced, `partial` when some are, `none` when none is or the row has no tokens. `unpriced_tokens` is the sum of all four token fields of the unpriced buckets.
- `lower_bound`: true when a priced bucket used an entry marked `lower_bound`. A vendor marks this when its price depends on what a bucket does not keep: the size of a single request, or how long a cache entry lives. The entry then holds the lowest price, and the equivalent is at least the amount shown.
- Currency: USD only, since the entries are USD list prices. `currency` is a constant of the wire so another currency can be added later without a new shape.
- The result lists the entries it used (`rates`), so the detail names the source and the date: «цены API: anthropic.com, 12.12.2026».

An equivalent says what the tokens would cost through the vendor's API on that date. For a subscription it is a comparison, not what was paid; the UI says «по ценам API» every time it shows one.

### 3.5 Charges

Actual charges come only from a provider read that ADE supports, and there is none (section 0). Each account row carries `charges: {"state": "unavailable", "reason": "no_supported_read"}`, and its detail says «Списания: провайдер не даёт adehq их читать». The wire keeps the field so that a later card can add a read without changing the row's shape. Its rule, fixed now: a charge is shown only at the scope the provider reports it, an account or an organization, and never split over projects, models or roles; a charge covering several accounts goes under «Без привязки».

### 3.6 Coverage

`coverage` lists, per client with role generations in the period, whether ADE records that client's usage (`intake`: `recorded` for `claude_code`, `qwen_code` and `antigravity`; `not_recorded` for `codex` until its usage card changes the constant) and how many role generations of it ran in the period. A generation counts when it started before `to` and had not ended before `from` (`generations` joined to role tabs, the client from `generations.launch`). The view shows a line for each client with `not_recorded`: «Codex: расход не записывается (3 запуска за период)». A generation that made no request has no buckets, so generations without buckets are not a gap and are not counted as one.

### 3.7 Spend caps

accounts 3.4 stores `AccountSpendCap` for S4 to enforce, and S10-h waits for that enforcement (accounts 8). These cards do not enforce caps. What the ledger gives an enforcement card: the equivalent of one project on one account over the cap's period, as rolling 24, 168 or 720 bucket hours for `day`, `week` and `month`, by 3.4's rules. A cap in another currency than USD has no conversion. An equivalent that is `partial`, `none` or `lower_bound` cannot show that a project is under a cap, and unknown is not free (accounts 4.4). The enforcement rule is open item O-1.

## 4. «Модели»

### 4.1 What the data supports today

Per model (client and model id) over a period (3.1), from `usage_buckets` alone:

| Field | Meaning |
| --- | --- |
| `sessions` | distinct vendor sessions with usage of the model: the sample size |
| `active_hours` | distinct bucket hours with usage of the model |
| `roles`, `projects` | distinct roles and projects that used it |
| `tokens`, `counted_tokens`, `equivalent` | as in 3.1 and 3.4 |
| `kinds` | the same fields per kind of work (4.2) |

Models go by `sessions`, then `counted_tokens`, then model id. The order is by sample size and implies no quality: the view draws no rank numbers. A model row without a model id (buckets with the empty string) comes last, per client.

### 4.2 Kind of work

S3's task journal will give tasks a kind; today nothing does. The nearest thing that exists is the role a session ran in: a role key such as `dev` or `review` names a seat that does one kind of work, and the same key in two projects is likely the same seat. So today a kind is `{"source": "role_key", "key": <roles.key>}`, labelled «Роль» in the UI and never «Тип задачи». S3 adds `source: "task_kind"`.

### 4.3 Sample size and coverage

Sample size is `sessions`, per model and per kind. Evidence coverage has two parts:

- usage: `coverage` as in 3.6, per client;
- outcomes: `outcomes` is `{"state": "unavailable", "reason": "no_task_journal"}` for the whole result, since no outcome is recorded for any session.

The view opens with «Рейтинга пока нет: adehq ещё не ведёт задачи и не знает, какие из них закрыла модель», then the models with their sample sizes.

### 4.4 What waits for the task journal (S3)

| Measure | Source | Today |
| --- | --- | --- |
| Sessions, hours, tokens and equivalent per model | `usage_buckets` | yes |
| The same per role key | `usage_buckets.role_id` → `roles.key` | yes, as the stand-in for kind |
| Task kind | S3 task journal | no |
| Tasks closed per model and kind | S3 outcomes | no |
| Passed at first review, sent back | S3 review receipts | no |
| Tokens and equivalent per closed task | S3 attribution of usage to tasks | no |
| Rating | all of the above, above S3's minimum sample and coverage | no |
| Why a model was picked | the decision log of ADE's own model pick, a later card | no |

### 4.5 What S3 must record for this view

1. A kind for each task.
2. Which task each usage record served. Hourly buckets cannot split an hour between two tasks of one generation, the same boundary problem as accounts 4.4 step 3, so attributing by time spans would err. The clean way is a `task_id` in the bucket key, set from the role's current task at each record's timestamp (adapters 7 rule 6); that is a change to `usage_buckets` that belongs to S3's migration.
3. Outcomes: closed, the result of its first review, reopened.
4. A rule for a task several models worked on (a handover, a relaunch on another model): credit each model by its share of the task's `counted_tokens`, or show such tasks apart. S3's contract decides.
5. The minimum sample and outcome coverage below which no rating is shown. S3's contract sets them; this view then shows a rating only above both, and otherwise the counts.

## 5. Wire

### 5.1 Feature and grants

The operations, the event and the topic below form the protocol-1 feature `usage` (core-ipc 2.7). A core enables it only on a connection that also negotiated `accounts` and `agents`, since its results carry their types; without it the operations are `unknown_op`. A paired phone that negotiates `usage` gets its three operations in `welcome.grants`, as for `accounts` (accounts 6.1). Role principals cannot negotiate `accounts` and so get none.

The value types, the operations' `*_args` and `*_result` and the event data go into `common.schema.json`, in one block at the end of `$defs`, every name starting with `Usage` or `usage_`. The request and response wrappers go into a new family file `usage.schema.json` with `usage.valid.json` and `usage.invalid.json`; the event into `events.schema.json`. The inline `source` enum of `AccountLimitReading` moves to a named `AccountLimitSource` that both types reference; what validates does not change.

### 5.2 Operations

Columns as in core-ipc 4.1.

| Operation | Family | Class | Target | Idempotency | Request / response `$defs` (`usage.schema.json`) | Args / result `$defs` (common) |
| --- | --- | --- | --- | --- | --- | --- |
| `usage.limits` | usage | read | project or none | none needed | `limits_request` / `limits_response` | `usage_limits_args` / `usage_limits_result` |
| `usage.spend` | usage | read | project or none | none needed | `spend_request` / `spend_response` | `usage_spend_args` / `usage_spend_result` |
| `usage.models` | usage | read | project or none | none needed | `models_request` / `models_response` | `usage_models_args` / `usage_models_result` |

The target is `project_id` for `usage.limits` and `filter.project_id` for the other two. Each is answered from one read transaction of the store, so a result never mixes two states of the ledger. `as_of` is the core's clock at that read.

Errors, beyond those any operation returns (core-ipc 4.1): `not_found` with `details.kind` `project`, `account` or `role` for an id the store never had (`usage.limits` takes live projects only); `invalid_argument` with `details.pointer` for a request the schema refuses, including `model` without `client`. No new error code.

### 5.3 `usage.limits`

Args: `project_id` (optional). Result: `as_of`, `fresh_ms` (`limit_fresh_ms` in force), `next_change_at`, and `accounts`: one `UsageLimitsAccount` per live account in the order of 2.4. Each carries `account_id`, `client`, `label`, `kind`, `is_default`, `sign_in` (the state of `Account.sign_in`), `place` (exactly when `project_id` was given), `reading` (2.2), `ceiling` (2.5, omitted without one) and `projects` (2.4, 2.5).

Tables read: `accounts`, `account_readings`, `claude_usage_probe_blocks`, `projects`, `project_accounts`, `project_account_settings`, `roles`, `role_accounts`, `terminals`, `terminal_accounts`, `usage_buckets` (the `used` relation and the shares), and the running role tabs the core holds in memory (whether a Claude account has a running session, as the reader checks it).

### 5.4 `usage.spend`

Args: `period`, `by`, `filter` (optional). Result: `as_of`, `period`, `from`, `to`, `by`, `total`, `rows`, `unallocated`, `coverage` and `rates` (3.1 to 3.6).

Tables read: `usage_buckets`, `projects`, `accounts` (removed included, for labels), `roles` (removed included), `generations` and `terminals` (coverage), and the rate table of 5.11.

### 5.5 `usage.models`

Args: `period`, `filter` (optional, `project_id` only). Result: `as_of`, `period`, `from`, `to`, `models`, `coverage`, `outcomes` and `rates` (section 4).

Tables read: `usage_buckets`, `roles`, `generations` and `terminals` (coverage), and the rate table.

### 5.6 Event `usage.changed` and the topic `usage`

Topic `usage` (`UsageTopic`), added to `Topic`. Event `usage.changed`, data `usage_changed_data`: `project_id` and `hour`, the latest bucket hour that changed. The core publishes it after it commits usage for a project (a batch or a drain, adapters 7 rules 3 and 5), at most once per project per `usage_event_ms` (config, default 10,000): the first commit in a quiet period publishes at once, and later commits within `usage_event_ms` publish one event at its end, with the latest hour. A subscription with `project_id` receives only that project's events. The topic has no snapshot: a subscription with `snapshot: true` gets nothing for it, and the view reads after subscribing. The event carries no tokens; a view whose period contains `hour` asks again, at most once per second.

Limits need no new event: a new reading publishes `account.updated` (accounts 4.3).

### 5.7 Schemas: `common.schema.json` additions

```json
{
  "UsageTopic": { "description": "Event topic the usage feature adds (usage.md 5.6).", "const": "usage" },
  "UsagePeriod": { "description": "24, 168 or 720 whole UTC bucket hours ending with the current one (usage.md 3.1).", "enum": ["24h", "7d", "30d"] },
  "UsageDimension": { "enum": ["project", "account", "model", "role"] },
  "UsageWindowClass": { "description": "usage.md 2.3.", "enum": ["five_hour", "week", "other"] },
  "UsageLimitWindow": {
    "description": "A window of the stored reading with its class and whether its reset has passed (usage.md 2.2, 2.3).",
    "type": "object",
    "required": ["name", "class", "used_percent", "resets_at", "window_minutes", "reached", "state"],
    "properties": {
      "name": { "type": "string", "minLength": 1, "maxLength": 64 },
      "class": { "$ref": "#/$defs/UsageWindowClass" },
      "used_percent": { "type": ["number", "null"], "minimum": 0, "maximum": 100 },
      "resets_at": { "oneOf": [{ "$ref": "#/$defs/Timestamp" }, { "type": "null" }] },
      "window_minutes": { "type": ["integer", "null"], "minimum": 1 },
      "reached": { "type": "boolean" },
      "state": { "enum": ["current", "reset"] }
    }
  },
  "UsageLimitsReading": {
    "description": "usage.md 2.2. none: no usable reading, why says which case; read_at only with unreadable.",
    "oneOf": [
      {
        "type": "object",
        "required": ["state", "why"],
        "properties": {
          "state": { "const": "none" },
          "why": { "enum": ["signed_out", "unreadable", "probe_blocked", "no_source", "not_read"] },
          "read_at": { "$ref": "#/$defs/Timestamp" }
        }
      },
      {
        "type": "object",
        "required": ["state", "source", "read_at", "partial", "headline", "windows"],
        "properties": {
          "state": { "enum": ["fresh", "stale"] },
          "source": { "$ref": "#/$defs/AccountLimitSource" },
          "read_at": { "$ref": "#/$defs/Timestamp" },
          "partial": { "type": "boolean" },
          "headline": { "type": ["string", "null"], "minLength": 1, "maxLength": 64 },
          "windows": { "type": "array", "minItems": 1, "maxItems": 32, "items": { "$ref": "#/$defs/UsageLimitWindow" } }
        }
      }
    ]
  },
  "UsageLimitShare": {
    "description": "An owner's limit with its gate (accounts.md 3.4, 4.4): the ceiling of a subscription or a project's share of it.",
    "type": "object",
    "required": ["limit_percent", "gate"],
    "properties": {
      "limit_percent": { "type": "integer", "minimum": 0, "maximum": 100 },
      "gate": { "$ref": "#/$defs/AccountLimitGate" }
    }
  },
  "UsageLimitsProject": {
    "type": "object",
    "required": ["project_id", "name", "relations"],
    "properties": {
      "project_id": { "$ref": "#/$defs/Uuid7" },
      "name": { "type": "string", "minLength": 1, "maxLength": 255 },
      "relations": { "type": "array", "minItems": 1, "maxItems": 3, "uniqueItems": true, "items": { "enum": ["allowed", "role", "used"] } },
      "share": { "$ref": "#/$defs/UsageLimitShare" }
    }
  },
  "UsageLimitsAccount": {
    "type": "object",
    "required": ["account_id", "client", "label", "kind", "is_default", "sign_in", "reading", "projects"],
    "properties": {
      "account_id": { "$ref": "#/$defs/Uuid7" },
      "client": { "$ref": "#/$defs/AccountClient" },
      "label": { "type": "string", "minLength": 1, "maxLength": 80 },
      "kind": { "$ref": "#/$defs/AccountKind" },
      "is_default": { "type": "boolean" },
      "sign_in": { "enum": ["signed_in", "signed_out", "expired", "configured", "unknown"] },
      "place": { "description": "Present exactly when the request named a project (usage.md 2.4).", "enum": ["allowed", "role", "used", "other"] },
      "reading": { "$ref": "#/$defs/UsageLimitsReading" },
      "ceiling": { "$ref": "#/$defs/UsageLimitShare" },
      "projects": { "type": "array", "maxItems": 256, "items": { "$ref": "#/$defs/UsageLimitsProject" } }
    }
  },
  "usage_limits_args": {
    "type": "object",
    "properties": { "project_id": { "$ref": "#/$defs/Uuid7" } },
    "additionalProperties": false
  },
  "usage_limits_result": {
    "type": "object",
    "required": ["as_of", "fresh_ms", "next_change_at", "accounts"],
    "properties": {
      "as_of": { "$ref": "#/$defs/Timestamp" },
      "fresh_ms": { "type": "integer", "minimum": 1 },
      "next_change_at": { "oneOf": [{ "$ref": "#/$defs/Timestamp" }, { "type": "null" }] },
      "accounts": { "type": "array", "maxItems": 256, "items": { "$ref": "#/$defs/UsageLimitsAccount" } }
    }
  },
  "UsageSpendKey": {
    "description": "What a row counts (usage.md 3.2, 3.3). no_account and no_model are unallocated rows; rest sums the rows past the first 1,000.",
    "oneOf": [
      { "type": "object", "required": ["kind", "id", "label", "removed"], "properties": { "kind": { "const": "project" }, "id": { "$ref": "#/$defs/Uuid7" }, "label": { "type": "string", "minLength": 1, "maxLength": 255 }, "removed": { "type": "boolean" } } },
      { "type": "object", "required": ["kind", "id", "label", "client", "removed"], "properties": { "kind": { "const": "account" }, "id": { "$ref": "#/$defs/Uuid7" }, "label": { "type": "string", "minLength": 1, "maxLength": 80 }, "client": { "$ref": "#/$defs/AccountClient" }, "removed": { "type": "boolean" } } },
      { "type": "object", "required": ["kind", "client", "model"], "properties": { "kind": { "const": "model" }, "client": { "$ref": "#/$defs/AccountClient" }, "model": { "type": "string", "minLength": 1, "maxLength": 200 } } },
      { "type": "object", "required": ["kind", "id", "key", "label", "project_id", "project_label", "removed"], "properties": { "kind": { "const": "role" }, "id": { "$ref": "#/$defs/Uuid7" }, "key": { "$ref": "#/$defs/Slug" }, "label": { "type": "string", "minLength": 1, "maxLength": 80 }, "project_id": { "$ref": "#/$defs/Uuid7" }, "project_label": { "type": "string", "minLength": 1, "maxLength": 255 }, "removed": { "type": "boolean" } } },
      { "type": "object", "required": ["kind", "client"], "properties": { "kind": { "enum": ["no_account", "no_model"] }, "client": { "$ref": "#/$defs/AccountClient" } } },
      { "type": "object", "required": ["kind"], "properties": { "kind": { "const": "rest" } } }
    ]
  },
  "UsageEquivalent": {
    "description": "Tokens at a dated vendor list price (usage.md 3.4); never a charge. amount_micros is in millionths of the currency.",
    "type": "object",
    "required": ["state", "amount_micros", "currency", "unpriced_tokens", "lower_bound"],
    "properties": {
      "state": { "enum": ["priced", "partial", "none"] },
      "amount_micros": { "type": "integer", "minimum": 0, "maximum": 9007199254740991 },
      "currency": { "const": "USD" },
      "unpriced_tokens": { "type": "integer", "minimum": 0, "maximum": 9007199254740991 },
      "lower_bound": { "type": "boolean" }
    }
  },
  "UsageCharges": {
    "description": "Money a provider reports it took (usage.md 3.5). No supported read exists yet.",
    "type": "object",
    "required": ["state", "reason"],
    "properties": { "state": { "const": "unavailable" }, "reason": { "enum": ["no_supported_read"] } }
  },
  "UsageSpendTotals": {
    "type": "object",
    "required": ["tokens", "counted_tokens", "sessions", "equivalent"],
    "properties": {
      "tokens": { "$ref": "#/$defs/AdapterTokens" },
      "counted_tokens": { "type": "integer", "minimum": 0, "maximum": 9007199254740991 },
      "sessions": { "type": "integer", "minimum": 0 },
      "equivalent": { "$ref": "#/$defs/UsageEquivalent" }
    }
  },
  "UsageSpendRow": {
    "allOf": [{ "$ref": "#/$defs/UsageSpendTotals" }],
    "type": "object",
    "required": ["key"],
    "properties": {
      "key": { "$ref": "#/$defs/UsageSpendKey" },
      "charges": { "description": "Present exactly on account rows.", "$ref": "#/$defs/UsageCharges" }
    }
  },
  "UsageRate": {
    "description": "One entry of the rate table (usage.md 5.11). Prices in micro-units of the currency per million tokens.",
    "type": "object",
    "required": ["id", "client", "from", "currency", "source", "read_on", "lower_bound", "micros_per_mtok"],
    "properties": {
      "id": { "type": "string", "pattern": "^[a-z0-9][a-z0-9._-]{0,99}$" },
      "client": { "$ref": "#/$defs/AccountClient" },
      "model": { "type": "string", "minLength": 1, "maxLength": 200 },
      "model_prefix": { "type": "string", "minLength": 1, "maxLength": 200 },
      "from": { "type": "string", "pattern": "^[0-9]{4}-[0-9]{2}-[0-9]{2}$" },
      "currency": { "const": "USD" },
      "source": { "type": "string", "pattern": "^https://", "maxLength": 500 },
      "read_on": { "type": "string", "pattern": "^[0-9]{4}-[0-9]{2}-[0-9]{2}$" },
      "lower_bound": { "type": "boolean" },
      "note": { "type": "string", "maxLength": 300 },
      "micros_per_mtok": {
        "type": "object",
        "required": ["input", "cache_write", "cache_read", "output"],
        "properties": {
          "input": { "type": "integer", "minimum": 0 },
          "cache_write": { "type": "integer", "minimum": 0 },
          "cache_read": { "type": "integer", "minimum": 0 },
          "output": { "type": "integer", "minimum": 0 }
        },
        "additionalProperties": false
      }
    },
    "oneOf": [{ "required": ["model"] }, { "required": ["model_prefix"] }]
  },
  "UsageCoverage": {
    "description": "usage.md 3.6.",
    "type": "object",
    "required": ["clients"],
    "properties": {
      "clients": {
        "type": "array",
        "maxItems": 4,
        "items": {
          "type": "object",
          "required": ["client", "intake", "generations"],
          "properties": {
            "client": { "$ref": "#/$defs/AccountClient" },
            "intake": { "enum": ["recorded", "not_recorded"] },
            "generations": { "type": "integer", "minimum": 0 }
          }
        }
      }
    }
  },
  "UsageSpendFilter": {
    "type": "object",
    "minProperties": 1,
    "properties": {
      "project_id": { "$ref": "#/$defs/Uuid7" },
      "account_id": { "oneOf": [{ "$ref": "#/$defs/Uuid7" }, { "type": "null" }] },
      "client": { "$ref": "#/$defs/AccountClient" },
      "model": { "description": "The empty string selects buckets without a model.", "type": "string", "maxLength": 200 },
      "role_id": { "$ref": "#/$defs/Uuid7" }
    },
    "dependentRequired": { "model": ["client"] },
    "additionalProperties": false
  },
  "usage_spend_args": {
    "type": "object",
    "required": ["period", "by"],
    "properties": {
      "period": { "$ref": "#/$defs/UsagePeriod" },
      "by": { "$ref": "#/$defs/UsageDimension" },
      "filter": { "$ref": "#/$defs/UsageSpendFilter" }
    },
    "additionalProperties": false
  },
  "usage_spend_result": {
    "type": "object",
    "required": ["as_of", "period", "from", "to", "by", "total", "rows", "unallocated", "coverage", "rates"],
    "properties": {
      "as_of": { "$ref": "#/$defs/Timestamp" },
      "period": { "$ref": "#/$defs/UsagePeriod" },
      "from": { "$ref": "#/$defs/Timestamp" },
      "to": { "$ref": "#/$defs/Timestamp" },
      "by": { "$ref": "#/$defs/UsageDimension" },
      "total": { "$ref": "#/$defs/UsageSpendTotals" },
      "rows": { "type": "array", "maxItems": 1001, "items": { "$ref": "#/$defs/UsageSpendRow" } },
      "unallocated": { "type": "array", "maxItems": 4, "items": { "$ref": "#/$defs/UsageSpendRow" } },
      "coverage": { "$ref": "#/$defs/UsageCoverage" },
      "rates": { "type": "array", "maxItems": 256, "items": { "$ref": "#/$defs/UsageRate" } }
    }
  },
  "UsageKind": {
    "description": "A kind of work (usage.md 4.2). Today only role_key; S3 adds task_kind.",
    "type": "object",
    "required": ["source", "key"],
    "properties": { "source": { "const": "role_key" }, "key": { "$ref": "#/$defs/Slug" } }
  },
  "UsageModelKind": {
    "type": "object",
    "required": ["kind", "sessions", "active_hours", "tokens", "counted_tokens"],
    "properties": {
      "kind": { "$ref": "#/$defs/UsageKind" },
      "sessions": { "type": "integer", "minimum": 0 },
      "active_hours": { "type": "integer", "minimum": 0 },
      "tokens": { "$ref": "#/$defs/AdapterTokens" },
      "counted_tokens": { "type": "integer", "minimum": 0, "maximum": 9007199254740991 }
    }
  },
  "UsageModelRow": {
    "type": "object",
    "required": ["client", "model", "sessions", "active_hours", "roles", "projects", "tokens", "counted_tokens", "equivalent", "kinds"],
    "properties": {
      "client": { "$ref": "#/$defs/AccountClient" },
      "model": { "description": "null: buckets without a model.", "type": ["string", "null"], "minLength": 1, "maxLength": 200 },
      "sessions": { "type": "integer", "minimum": 0 },
      "active_hours": { "type": "integer", "minimum": 0 },
      "roles": { "type": "integer", "minimum": 0 },
      "projects": { "type": "integer", "minimum": 0 },
      "tokens": { "$ref": "#/$defs/AdapterTokens" },
      "counted_tokens": { "type": "integer", "minimum": 0, "maximum": 9007199254740991 },
      "equivalent": { "$ref": "#/$defs/UsageEquivalent" },
      "kinds": { "type": "array", "maxItems": 64, "items": { "$ref": "#/$defs/UsageModelKind" } }
    }
  },
  "UsageOutcomes": {
    "description": "Task outcomes behind a rating (usage.md 4.3). Unavailable until the S3 task journal.",
    "type": "object",
    "required": ["state", "reason"],
    "properties": { "state": { "const": "unavailable" }, "reason": { "enum": ["no_task_journal"] } }
  },
  "usage_models_args": {
    "type": "object",
    "required": ["period"],
    "properties": {
      "period": { "$ref": "#/$defs/UsagePeriod" },
      "filter": { "type": "object", "required": ["project_id"], "properties": { "project_id": { "$ref": "#/$defs/Uuid7" } }, "additionalProperties": false }
    },
    "additionalProperties": false
  },
  "usage_models_result": {
    "type": "object",
    "required": ["as_of", "period", "from", "to", "models", "coverage", "outcomes", "rates"],
    "properties": {
      "as_of": { "$ref": "#/$defs/Timestamp" },
      "period": { "$ref": "#/$defs/UsagePeriod" },
      "from": { "$ref": "#/$defs/Timestamp" },
      "to": { "$ref": "#/$defs/Timestamp" },
      "models": { "type": "array", "maxItems": 256, "items": { "$ref": "#/$defs/UsageModelRow" } },
      "coverage": { "$ref": "#/$defs/UsageCoverage" },
      "outcomes": { "$ref": "#/$defs/UsageOutcomes" },
      "rates": { "type": "array", "maxItems": 256, "items": { "$ref": "#/$defs/UsageRate" } }
    }
  },
  "usage_changed_data": {
    "type": "object",
    "required": ["project_id", "hour"],
    "properties": { "project_id": { "$ref": "#/$defs/Uuid7" }, "hour": { "$ref": "#/$defs/Timestamp" } }
  }
}
```

`Topic.oneOf` gains `{ "$ref": "#/$defs/UsageTopic" }`. Request schemas are strict already (core-ipc 2.6); the args above say `additionalProperties: false` for that reason. Results and values follow the strict-copy rule of core-ipc 2.10.

`usage.schema.json` (`$id` `https://ade.invalid/core-ipc/v1/usage.schema.json`, title "Usage operations (optional usage feature)"), one pair per operation in the form of `agents.schema.json`:

```json
{
  "limits_request": {
    "$ref": "envelope.schema.json#/$defs/request_base",
    "properties": { "op": { "const": "usage.limits" }, "args": { "$ref": "common.schema.json#/$defs/usage_limits_args" }, "op_id": false },
    "unevaluatedProperties": false
  },
  "limits_response": {
    "$ref": "envelope.schema.json#/$defs/response_ok",
    "properties": { "result": { "$ref": "common.schema.json#/$defs/usage_limits_result" } }
  }
}
```

`spend_request` and `spend_response` with `usage.spend` and the `usage_spend_*` definitions, and `models_request` and `models_response` with `usage.models` and the `usage_models_*` definitions, are the same shape.

`events.schema.json` gains `usage_changed` (`sub_event_base`, `name` `usage.changed`, `data` `common.schema.json#/$defs/usage_changed_data`), listed in `subscription_event.oneOf`.

### 5.8 Conformance examples

`usage.valid.json` holds at least these cases; ids follow the existing examples' pattern.

```json
{ "name": "usage.limits request for a project", "ref": "usage.schema.json#/$defs/limits_request",
  "message": { "t": "req", "id": 301, "op": "usage.limits", "args": { "project_id": "01a254bc-f780-7001-8001-5eed00000001" } } }
```

```json
{ "name": "usage.limits response: fresh, stale with a reset window, none", "ref": "usage.schema.json#/$defs/limits_response",
  "message": { "t": "res", "id": 301, "ok": true, "ev": 400, "result": {
    "as_of": "2026-12-12T08:20:00.000Z", "fresh_ms": 300000, "next_change_at": "2026-12-12T08:23:00.000Z",
    "accounts": [
      { "account_id": "01a254bc-f780-700a-800a-5eed0000000a", "client": "claude_code", "label": "Work", "kind": "subscription",
        "is_default": true, "sign_in": "signed_in", "place": "allowed",
        "reading": { "state": "fresh", "source": "claude_statusline", "read_at": "2026-12-12T08:18:00.000Z", "partial": false,
          "headline": "five_hour",
          "windows": [
            { "name": "five_hour", "class": "five_hour", "used_percent": 62, "resets_at": "2026-12-12T11:00:00.000Z", "window_minutes": null, "reached": false, "state": "current" },
            { "name": "seven_day", "class": "week", "used_percent": 41, "resets_at": "2026-12-15T00:00:00.000Z", "window_minutes": null, "reached": false, "state": "current" } ] },
        "ceiling": { "limit_percent": 90, "gate": { "state": "under", "percent": 62, "window": "five_hour", "resets_at": null } },
        "projects": [ { "project_id": "01a254bc-f780-7001-8001-5eed00000001", "name": "demo", "relations": ["allowed", "role"],
          "share": { "limit_percent": 50, "gate": { "state": "under", "percent": 31, "window": "five_hour", "resets_at": null } } } ] },
      { "account_id": "01a254bc-f780-700b-800b-5eed0000000b", "client": "codex", "label": "Codex", "kind": "subscription",
        "is_default": true, "sign_in": "signed_in", "place": "used",
        "reading": { "state": "stale", "source": "codex_app_server", "read_at": "2026-12-12T06:00:00.000Z", "partial": false,
          "headline": "codex.secondary",
          "windows": [
            { "name": "codex.primary", "class": "five_hour", "used_percent": 80, "resets_at": "2026-12-12T08:00:00.000Z", "window_minutes": 300, "reached": false, "state": "reset" },
            { "name": "codex.secondary", "class": "week", "used_percent": 20, "resets_at": "2026-12-17T00:00:00.000Z", "window_minutes": 10080, "reached": false, "state": "current" } ] },
        "projects": [ { "project_id": "01a254bc-f780-7001-8001-5eed00000001", "name": "demo", "relations": ["used"] } ] },
      { "account_id": "01a254bc-f780-700c-800c-5eed0000000c", "client": "qwen_code", "label": "Qwen", "kind": "subscription",
        "is_default": true, "sign_in": "configured", "place": "other",
        "reading": { "state": "none", "why": "no_source" }, "projects": [] } ] } } }
```

```json
{ "name": "usage.spend request: one account's models over 7 days", "ref": "usage.schema.json#/$defs/spend_request",
  "message": { "t": "req", "id": 302, "op": "usage.spend",
    "args": { "period": "7d", "by": "model", "filter": { "account_id": "01a254bc-f780-700a-800a-5eed0000000a" } } } }
```

```json
{ "name": "usage.spend response by account with an unallocated row and a partial equivalent", "ref": "usage.schema.json#/$defs/spend_response",
  "message": { "t": "res", "id": 303, "ok": true, "ev": 401, "result": {
    "as_of": "2026-12-12T08:20:00.000Z", "period": "24h", "from": "2026-12-11T09:00:00.000Z", "to": "2026-12-12T09:00:00.000Z", "by": "account",
    "total": { "tokens": { "input_tokens": 1500, "cache_read_tokens": 900000, "cache_write_tokens": 30000, "output_tokens": 12000, "reasoning_tokens": 200 },
      "counted_tokens": 43500, "sessions": 3,
      "equivalent": { "state": "partial", "amount_micros": 550500, "currency": "USD", "unpriced_tokens": 1500, "lower_bound": true } },
    "rows": [ { "key": { "kind": "account", "id": "01a254bc-f780-700a-800a-5eed0000000a", "label": "Work", "client": "claude_code", "removed": false },
      "tokens": { "input_tokens": 1000, "cache_read_tokens": 900000, "cache_write_tokens": 30000, "output_tokens": 11000, "reasoning_tokens": null },
      "counted_tokens": 42000, "sessions": 2,
      "equivalent": { "state": "priced", "amount_micros": 550500, "currency": "USD", "unpriced_tokens": 0, "lower_bound": true },
      "charges": { "state": "unavailable", "reason": "no_supported_read" } } ],
    "unallocated": [ { "key": { "kind": "no_account", "client": "qwen_code" },
      "tokens": { "input_tokens": 500, "cache_read_tokens": 0, "cache_write_tokens": 0, "output_tokens": 1000, "reasoning_tokens": 200 },
      "counted_tokens": 1500, "sessions": 1,
      "equivalent": { "state": "none", "amount_micros": 0, "currency": "USD", "unpriced_tokens": 1500, "lower_bound": false } } ],
    "coverage": { "clients": [ { "client": "claude_code", "intake": "recorded", "generations": 2 }, { "client": "codex", "intake": "not_recorded", "generations": 3 } ] },
    "rates": [ { "id": "example-claude-model-2026-12-12", "client": "claude_code", "model_prefix": "example-claude-model", "from": "2026-12-12",
      "currency": "USD", "source": "https://example.invalid/pricing", "read_on": "2026-12-12", "lower_bound": true,
      "micros_per_mtok": { "input": 3000000, "cache_write": 3750000, "cache_read": 300000, "output": 15000000 } } ] } } }
```

```json
{ "name": "usage.models response with role kinds and outcomes unavailable", "ref": "usage.schema.json#/$defs/models_response",
  "message": { "t": "res", "id": 304, "ok": true, "ev": 402, "result": {
    "as_of": "2026-12-12T08:20:00.000Z", "period": "30d", "from": "2026-11-12T09:00:00.000Z", "to": "2026-12-12T09:00:00.000Z",
    "models": [ { "client": "claude_code", "model": "example-claude-model", "sessions": 14, "active_hours": 40, "roles": 3, "projects": 2,
      "tokens": { "input_tokens": 9000, "cache_read_tokens": 5000000, "cache_write_tokens": 200000, "output_tokens": 90000, "reasoning_tokens": null },
      "counted_tokens": 299000,
      "equivalent": { "state": "none", "amount_micros": 0, "currency": "USD", "unpriced_tokens": 5299000, "lower_bound": false },
      "kinds": [ { "kind": { "source": "role_key", "key": "dev" }, "sessions": 10, "active_hours": 30,
        "tokens": { "input_tokens": 7000, "cache_read_tokens": 4000000, "cache_write_tokens": 150000, "output_tokens": 70000, "reasoning_tokens": null },
        "counted_tokens": 227000 } ] } ],
    "coverage": { "clients": [ { "client": "claude_code", "intake": "recorded", "generations": 16 } ] },
    "outcomes": { "state": "unavailable", "reason": "no_task_journal" }, "rates": [] } } }
```

`events.valid.json` gains:

```json
{ "name": "usage.changed", "ref": "events.schema.json#/$defs/usage_changed",
  "message": { "t": "evt", "sub": 3, "ev": 403, "name": "usage.changed",
    "data": { "project_id": "01a254bc-f780-7001-8001-5eed00000001", "hour": "2026-12-12T08:00:00.000Z" } } }
```

`usage.invalid.json`, each with its `why`:

| Case | `ref` | Why |
| --- | --- | --- |
| `usage.spend` without `period` | `spend_request` | `period` is required |
| `usage.spend` with `by: "day"` | `spend_request` | not a dimension |
| `usage.spend` with `period: "1h"` | `spend_request` | not a period |
| `usage.spend` with `filter: {}` | `spend_request` | an empty filter says nothing; omit it |
| `usage.spend` with `filter: {"model": "x"}` | `spend_request` | `model` needs `client` |
| `usage.spend` with `op_id` | `spend_request` | a read carries no `op_id` |
| `usage.models` with `filter: {"account_id": ...}` | `models_request` | the models filter takes `project_id` only |
| `usage.limits` with `project_id: "demo"` | `limits_request` | not a UUIDv7 |
| a `fresh` reading with `windows: []` | `limits_response` | a reading without windows is `none` with `unreadable` |
| a `none` reading without `why` | `limits_response` | `why` is required |
| a window with `class: "month"` | `limits_response` | not a class |
| an equivalent with `currency: "EUR"` | `spend_response` | USD only |
| an equivalent with `amount_micros: -1` | `spend_response` | not negative |
| a rate with both `model` and `model_prefix` | `spend_response` | exactly one match field |
| a rate whose `source` is `http://...` | `spend_response` | sources are HTTPS pages |
| a model kind with `source: "task_kind"` | `models_response` | not before S3 |
| `outcomes` with `state: "read"` | `models_response` | not before S3 |

### 5.9 Store and configuration

No new table and no migration. The reads use the existing `usage_buckets_project_hour` index for a project and scan `usage_buckets` by `hour` for the global view. That scan is bounded by the retention of core-ipc 13.4: a team of ten roles busy twelve hours a day with two models each writes about 240 rows a day, under 100,000 rows in 400 days. A migration adding an index on `hour` would pay off only well above that; it is not part of these cards.

New `config.toml` key: `usage_event_ms` (10,000), 5.6. `limit_fresh_ms` (accounts 7) also decides `stale` (2.2).

### 5.10 Rust and the UI wire types

The core card adds `crates/ade-core/src/wire/usage.rs` with the types above, the three request variants in `crates/ade-core/src/wire/requests.rs`, the event in the events wire, the feature in the negotiation, and the cases and counts in `crates/ade-core/tests/conformance.rs`, then regenerates `ui/src/ipc/wire.generated.ts`.

### 5.11 The rate table file

`crates/ade-core/src/usage/rates.json`, compiled into the core. It is product data, read only at start:

```json
{
  "version": 1,
  "rates": [ <UsageRate>, ... ]
}
```

Each entry is a `UsageRate` of 5.7. Rules for the file, checked by a unit test over the shipped file:

- `id` is unique; every price is a whole number of micro-USD per million tokens.
- `from` is the date the price applies from: the date it was read (`read_on`), unless the cited page itself states an earlier date the price took effect, or the entry cites an archived copy of the page with its capture date. Usage before an entry's `from` is not priced by it.
- No two entries of one client match the same model string with the same `from`: no equal `model`, no equal `model_prefix`, and no `model_prefix` that equals another entry's exact `model` at the same `from`.
- `cache_write` is the vendor's price for writing to the prompt cache; a vendor that charges cache writes as ordinary input gets the input price. Reasoning is inside output (adapters 7) and has no field.
- `lower_bound` is true when the vendor charges some requests of that model more than the entry's prices for a reason a bucket does not keep (a larger single request, a longer cache lifetime, a priority tier); the entry holds the lowest price, and `note` names the reason in a few words.
- A model without a public per-token price on the vendor's page has no entry.

A loader that finds the file invalid at run time (a build that skipped the test) traces `usage.rates_invalid` and prices nothing; every equivalent is then `none`. The table changes with releases.

## 6. UI

### 6.1 Where the views live

- Rail «Лимиты» (`section=limits`): the global view of section 2.
- Rail «Ресурсы» (`section=resources`): a switch of three parts, «Расход», «Модели» and «Нагрузка» (`view=spend|models|load`, default `spend`). «Нагрузка» is the machine load card and its breakdown that the overview already shows (the `machine` topic, core-ipc 7.1, 7.3); it adds no wire.
- Address parameters beside `section`, so a reload and the back gesture keep the view: `scope=<project id>` (a project's scope, from the overview's links), `period=24h|7d|30d` (default `7d`), `by=project|account|model|role` (default `project`, or `role` within a scope; `model` within the scope of a single-agent project). The open row's detail is not in the address; back closes the section as for other sections.
- Project overview: the existing cards read the new operations (6.4). Their links open the rail sections with the project's `scope`.

The demo source keeps working: the stand and the developer's demo data get matching demo data for the three operations, and the worst case set (6.6).

### 6.2 «Лимиты»

At 390 px: the title and «обновлено HH:MM» (`as_of`). Accounts grouped by client under the client's mark and name. One line per account: label (ellipsis, full label in `title`), the headline window as a bar with its percent, then «сброс HH:MM», «исчерпан» or the reason of 2.2 in muted text; a «устарело» chip for `stale`. Tap opens the row in place: every window with its class name, bar, percent and reset; «Источник: …» and «Прочитано HH:MM»; the ceiling and the projects with their shares; «Обновить». With a `scope`, the project's accounts come first under the project's name and the others are folded into one row «Другие аккаунты · N», which opens in place.

At 1440 px: the same groups as a table: Аккаунт, 5 ч, Неделя, Другие окна (the most used `other` window), Прочитано, Проекты (names, at most three and «ещё N»). The detail opens under its row across the table.

The project overview's «Лимиты проекта» card (`LimitsCard`) reads `usage.limits` with the project: the accounts whose `place` is not `other`, at most three rows with «ещё N», and a switch between «5 ч» and «Неделя» (the month window goes: no client reports one). A row with no window of the chosen class shows the 2.2 reason in muted text, never an empty bar. «Все лимиты» opens the rail section with the project's scope.

### 6.3 «Ресурсы»: «Расход» and «Модели»

«Расход» at 390 px: the period switch «24 ч | 7 д | 30 д»; the total line, «2,4 млн токенов · ≈ $38 по ценам API», with «без чтения кэша» under it; the dimension switch «Проекты | Аккаунты | Модели | Роли» (no «Проекты» within a scope); the first five rows and «Показать все N», which lengthens the list in place; then «Без привязки» with the unallocated rows; then a coverage line per client with `not_recorded`; then the footnote of 6.5. A row is its label (removed ones with «удалён»), `counted_tokens` and the equivalent in the forms of 6.5. Tap opens in place: the four token kinds, sessions, the equivalent with the source and date of each rate used, on account rows the charges line, and the breakdown by the next dimension of 3.2 (one more request), its first five rows.

At 1440 px: a table with Имя, Токены (counted), Вход, Запись в кэш, Чтение кэша, Выход, ≈ по ценам API, Сессии; the detail under its row.

«Модели» at 390 px: the period switch, the no-rating line of 4.3, then the models: name (code font, `translate="no"`, ellipsis), the client's mark, «14 сессий · 40 ч работы», `counted_tokens` and the equivalent. No rank numbers. Tap opens the kinds: «По ролям», one line per role key with its sessions, hours and tokens. The coverage lines at the end.

At 1440 px: a table with Модель, Клиент, Сессии, Часы, Роли, Проекты, Токены, ≈ по ценам API; the kinds under the row.

### 6.4 Project overview cards

- «Расход» (`SpendCard`, a one-line block of the overview): summary «7 д: 2,4 млн токенов · ≈ $38»; open: the four kinds and the top three models; «Весь расход» opens «Ресурсы» with the scope. The demo «share of a budget» goes: no budget exists.
- «Модели» (`ModelsCard`): summary of the first three models by sessions; open: the models with sessions and tokens, no rank numbers, and the no-rating line; «Все модели» opens «Ресурсы», «Модели», with the scope.
- Both read their operation with `filter.project_id` and `period: "7d"` and ask again on `usage.changed` for the project.

### 6.5 Strings

In `ui/src/i18n/ru.ts`, with their English pairs in `en.ts`. The Russian texts that carry the rules of this contract:

| Where | Text |
| --- | --- |
| reading `stale` | «устарело» |
| window `reset` | «окно сброшено в {время}, новых данных нет» |
| window `reached` | «исчерпан» |
| `none`, `not_read` | «Ещё не прочитано» |
| `none`, `no_source` | «Клиент не сообщает лимиты этого аккаунта» |
| `none`, `probe_blocked` | «Без запущенной сессии adehq не читает лимиты этого аккаунта» |
| `none`, `signed_out` | «Аккаунт не вошёл: лимиты появятся после входа» |
| `none`, `unreadable` | «Отчёт клиента не удалось прочитать, {время}» |
| `partial` | «Прочитаны не все окна» |
| reading in progress | «читаю…» |
| limits note | «Лимит считает всё, что потратил аккаунт, в том числе вне adehq.» |
| ceiling | «Потолок adehq {N}%: сейчас {M}%» |
| project share | «Доля проекта {N}%: сейчас {M}%» |
| folded accounts | «Другие аккаунты · {N}» |
| window classes | «5 ч», «Неделя»; `quota` «Квота», `spend_limit` «Лимит расходов», other names as the client gives them |
| sources | «строка состояния Claude Code», «команда /usage Claude Code», «app-server Codex», «agy usage», «ошибка квоты Qwen Code» |
| counted tokens | «{N} токенов» and, in the detail, «Без чтения кэша: это повторное чтение уже отправленного контекста.» |
| equivalent `priced` | «≈ {сумма} по ценам API» |
| equivalent `partial` | «не меньше {сумма}, без цены {доля}% токенов» |
| equivalent `none` | «нет цены» |
| `lower_bound` | «от {сумма}» in place of «≈ {сумма}» |
| rate | «цены API: {сайт}, {дата}» |
| charges | «Списания: провайдер не даёт adehq их читать» |
| unallocated | «Без привязки»; «{клиент}: без аккаунта»; «{клиент}: модель неизвестна» |
| rest | «Остальные · {N}» |
| coverage | «{клиент}: расход не записывается ({N} запусков за период)» |
| footnote | «Считаются только сессии ролей adehq. Цена по API не счёт: подписка оплачивается отдельно.» |
| no rating | «Рейтинга пока нет: adehq ещё не ведёт задачи и не знает, какие из них закрыла модель.» |
| model sample | «{N} сессий · {M} ч работы» |
| kinds | «По ролям» |
| unknown model | «Модель неизвестна» |

Numbers, money, times and plurals go through the existing formatters (`ui/src/i18n/formatters.ts`): money with two decimals, and «< $0,01» below one cent.

### 6.6 Demo and worst case

Demo data for the stand: three clients' accounts in every reading state of 2.2, a stale reading with a reset window, a project with allowed, role and used accounts and two others; spend with each equivalent state, an unallocated row and Codex `not_recorded`; models with two kinds each. The worst case set: 64 accounts, labels of 80 characters, model ids of 200 characters, 1,001 rows with `rest`, token counts up to 10^12, every reading `none`, and a project with no accounts.

## 7. Cards

Sizes are my estimate of the change, tests included. Every card adds tests, fixtures or browser specs, which are protected paths (AGENTS.md), so each card's task names the test files, fixtures and `ui/e2e/` specs it changes. S4-L1 and S4-L2 run in parallel; S4-L3 starts on demo data in parallel and switches to the core when S4-L1 lands. They replace the limits, spend and models parts of the build plan's S4 cards "usage/limits ledger" and "overview and global pages"; the ledger itself is S2-6's, merged, and «Ждёт вас» and «Команды» are not in these cards.

| # | Card | Size | Needs | Acceptance |
| --- | --- | --- | --- | --- |
| S4-L1 | Core: feature `usage` (5.1) with `usage.limits`, `usage.spend`, `usage.models` and `usage.changed` (5.2 to 5.6); the schema additions, `usage.schema.json`, the event, `AccountLimitSource`, the conformance cases of 5.8 and the counts in `crates/ade-core/tests/conformance.rs`, `crates/ade-core/src/wire/usage.rs` and `wire/requests.rs`, the regenerated `ui/src/ipc/wire.generated.ts`; reading state, window class, headline, order and `next_change_at` (2.2 to 2.5); periods, rows, filters, unallocated, rest, equivalents and coverage (3.1 to 3.6); models and kinds (4.1 to 4.3); the rate loader with its run-time fallback (5.11), tested with a test rate table; `usage_event_ms`. | 1,200-1,500 | this contract; S10-e, S10-f, S2-6 (merged) | Schemas and every case of 5.8 validate, with a typed round trip. Without `usage` negotiated the three are `unknown_op`; `usage` is not enabled without `accounts` and `agents`. Limits over a seeded store: the order of 2.4 with each `place`, every `why` of 2.2 in its precedence order, `stale` at `limit_fresh_ms` plus 1 ms and `fresh` at exactly `limit_fresh_ms`, a Qwen quota error never `stale`, a window `reset` exactly at its `resets_at`, each class of 2.3 including a `seven_day_scoped.1` without minutes, the headline with a reached window and a tie, `partial`, `next_change_at`, ceiling and share values equal to those of `account.list` and `account.project.get`. Spend over a seeded ledger of several projects, accounts, models and roles: totals and rows equal a hand count; a bucket at `from` counts and one at `to` does not; `account_id: null` and `model: ""` select the unallocated buckets; removed project, account and role rows carry `removed`; 1,001 rows give 1,000 and `rest`; equivalents exact to the micro-unit on the test table, including `partial`, `lower_bound`, an entry starting the day after a bucket, exact over prefix and the longer prefix winning; an id never stored gives `not_found`. Coverage counts a Codex generation that ran across `from`. Models: sessions, hours, roles, projects and kinds of a seeded ledger, the unknown model last. Two usage batches within `usage_event_ms` publish one event per project, the first at once and one at the end; a subscription with another `project_id` receives none. A rate file with two entries matching one model at one `from` fails the loader's test. |
| S4-L2 | Rate table data: `crates/ade-core/src/usage/rates.json` with entries for the model ids in ADE's recorded fixtures and the current default and listed models of the four clients, each from the vendor's pricing page read on the card's date, with `source`, `read_on`, `from` by 5.11, `lower_bound` and `note` where the vendor's price varies by request size, cache lifetime or tier; the unit test over the shipped file. | 100-300 | this contract (the file format is fixed in 5.7 and 5.11) | The test passes on the shipped file. The reviewer rereads each entry's page and finds the prices equal on `read_on`. The card's report lists the models it left without an entry and why (no public per-token price, or a price the bucket cannot apply). |
| S4-L3 | UI: the rail «Лимиты» and «Ресурсы» with «Расход», «Модели» and «Нагрузка» (6.1 to 6.3), the overview's «Лимиты проекта», «Расход» and «Модели» on the new operations (6.2, 6.4), the reads on open and the updates (2.6, 2.7, 5.6), the address parameters, demo and worst-case data (6.6), the strings of 6.5 in `ru.ts` and `en.ts`; screens designed in code. | 1,100-1,400 | S4-L1 (demo data first) | Screenshots at 390 and 1440 px in Chromium and WebKit of: «Лимиты» global and with a scope, a row open, every reading state of 2.2; «Расход» by each dimension with a row open, the unallocated group, each equivalent form and the Codex coverage line; «Модели» with the no-rating line and a model open; the three overview cards; the worst case set, where no text overflows its row and each view stays one list with its rows one line high at 390 px. A browser spec on the sandbox project's core opens each view, switches period and dimension, opens a row and sees the breakdown request, reloads and finds the same section, part, period, dimension and scope, and sees «Лимиты» ask `account.read_limits` once for a `not_read` account and not for a `no_source` one. No view shows a number where the wire has none: a `none` reading draws no bar, an equivalent `none` draws «нет цены», models draw no rank numbers. Keyboard reachable with visible focus. |

## 8. Risks and open items

| # | Risk | What happens and what ADE does |
| --- | --- | --- |
| R1 | A vendor changes a list price. | Equivalents keep using the entry in force at each bucket's hour; a release adds a new entry with its own `from`. Between the change and the release the view shows the older price with its date. |
| R2 | A client starts reporting a new model id, such as a dated snapshot. | Its buckets are unpriced until an entry matches; a `model_prefix` entry covers snapshots of one family. The row says «нет цены», never a neighbour's price. |
| R3 | Vendor prices that depend on request size or cache lifetime. | The bucket does not keep either, so the entry holds the lowest price and the equivalent says «от» (3.4). |
| R4 | Codex usage is not recorded. | Codex accounts still show their limits; «Расход» and «Модели» show the coverage line until the Codex usage card changes `intake`. |
| R5 | The limit percent and ADE's spend disagree, because the percent includes use outside ADE. | Both views say what they count (6.5); neither is adjusted to the other. |
| R6 | A phone list grows long with many accounts or rows. | Folded «Другие аккаунты», five rows and «Показать все», one-line rows; the worst case set is in S4-L3's screenshots. |
| R7 | The adapters' session formats change (adapters R1). | Usage stops being recorded for that client and the coverage line stays `recorded` while buckets stop; the role shows `usage_unreadable` (adapters 7 rule 7). Recording the note per generation, so coverage could count it, is left out: it needs a store change for a case the role header already shows. |

| # | Open item | Recommendation |
| --- | --- | --- |
| O-1 | Spend caps (3.7): how a cap is enforced when the equivalent is `partial`, `none` or a lower bound, and whether S10-h waits for it. | Automatic moves take only non-metered targets (accounts A1), so they involve no cap; the lead may let S10-h's automatic moves go ahead without cap enforcement and keep moves onto metered accounts off until a card defines the rule. |
| O-2 | How rate updates reach installed copies between releases. | With releases for now; the separate update channel for built-in content in `docs/product.md` can carry the file later. |
| O-3 | Month-over-month comparison in «Расход» (core-ipc 13.4 keeps 400 days for it). | Not in these cards; the wire's `period` can gain longer periods later. |
| O-4 | The owner's own rates for a negotiated API price. | Not in these cards; an owner file beside `config.toml` with the same entry shape is a small addition if asked. |
| O-5 | The decision log of ADE's own model pick in «Модели». | A later card adds it as another part of the view; nothing here blocks it. |

## 9. Sources read on 2026-12-12

All on main as of 2026-12-12. No vendor page was read for this contract: its vendor facts come from accounts.md and adapters.md, which cite them, and from the build plan; card S4-L2 reads the vendors' pricing pages.

- ADE contracts: `docs/contracts/accounts.md` 1.3, 1.4, 1.7, 3.1, 3.4, 4.1 to 4.5, 6.1 to 6.4, 7, 8, 9 (A1, A3, A6); `docs/contracts/adapters.md` 7, 8, 11 (S2-5, S2-6); `docs/contracts/core-ipc.md` 2.6, 2.7, 2.10, 4.1, 6.1, 6.6, 7.1 to 7.4, 13 to 16; `docs/contracts/handover.md` 6 (the card form); `docs/contracts/projects.md` 1, 11, 12 (the price that waits for S4).
- Schemas: `contracts/core-ipc/common.schema.json` (`AccountLimitReading`, `AccountLimitWindow`, `AccountLimitGate`, `AccountProjectShare`, `AccountSpendCap`, `AdapterTokens`, `AdapterUsageBucket`, `AdapterRole`, `Topic`), `agents.schema.json`, `events.schema.json`, `session.schema.json` (`subscribe_args`, `subscribe_result`).
- Core: `crates/ade-core/src/store/schema*.sql` (version 8), `store/usage.rs`, `store/claude.rs` (the usage batch writer), `store/accounts.rs` (`account_usage_weights`), `accounts/limits.rs` (the reader per client, the Claude probe's eligibility and block).
- UI: `ui/src/shell/section-list.ts`, `SectionPage.tsx`, `ui/src/overview/LimitsCard.tsx`, `SpendCard.tsx`, `ModelsCard.tsx`, `overview-source.ts`, `team-view.ts`, `ui/src/core/SingleAgent.tsx`, `ui/src/i18n/ru.ts` (the overview and shell strings).
- `docs/product.md`: "The project", "The rail", and item 8 of the full list.
- The build plan (task ADE-1b): "Limits, spend and model data" with its S4 view and client tables, and the S4 row of "Stages and gates"; the plan for ADE's own model pick, which orders these views first.
