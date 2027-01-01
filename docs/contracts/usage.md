# ADE usage contract: «Лимиты», «Расход» and «Модели» (S4)

Task ADE-125, 2026-12-12. Contract only: no product code. The three cards of section 7 build against it. It extends `docs/contracts/core-ipc.md` (the envelope, operation conventions, errors and events, cited as "core-ipc N"), and reads what `docs/contracts/accounts.md` ("accounts N") and `docs/contracts/adapters.md` ("adapters N") already define: the limit readings and gates, the project accounts, the usage ledger. It adds three read operations, one event and a rate table file, and no store table.

Why a new file rather than a section of an existing contract: the views join the accounts registry (S10) with the usage ledger (S2) and add a feature of their own. Neither contract owns both, and both already leave the views to S4 (accounts 4.3, adapters 7). core-ipc 17 names what this contract changes there, as core-ipc 13 to 16 do for the S2, S5a and S3 contracts.

Words. A "reading" is an account's stored `AccountLimitReading` (accounts 4.1); a "window" is one of its `AccountLimitWindow`s. A "bucket" is a row of `usage_buckets` (core-ipc 13.4): the tokens of one generation, vendor session and model in one UTC hour. A "launch" is a generation of a role tab. An "equivalent" is what a bucket's tokens would cost at a dated API list price (3.4); a "charge" is money a provider reports it took (3.5). "Must" binds the implementation. The UI names are those of `docs/product.md` ("The rail"): «Лимиты» is the rail section Limits, «Расход» and «Модели» are two parts of Resources («Ресурсы»).

Where the store does not keep a fact a view would need, this contract shows it as unknown and names the change that would keep it (O-6). It promises nothing the merged code cannot supply.

## 0. What exists on main

Read on main on 2026-12-12 (section 9).

| Part | What is merged | Where |
| --- | --- | --- |
| Readings | One stored reading per account, the latest only (`account_readings`); `Account.limits`; `account.read_limits`, which reads at most once per `reading_min_interval_ms` (60 s); `account.updated` on a new reading. Readers: Claude Code from the status line of a running session and, without a session, from one question to the client (accounts 4.1); Codex from the app-server probe; Antigravity from `agy usage --json`; Qwen Code only from the subscription's quota error, which never goes stale until a successful turn clears it. What a read leaves behind differs by reader (2.2): some failures store a reading without windows, others delete the stored reading, and none stores why. | accounts 4.1-4.3, 7; `crates/ade-core/src/accounts/limits.rs`, `claude_usage.rs`, `sign_in.rs` |
| Gates | The subscription ceiling (`Account.ceiling`) and each project's share (`account.project.get` → `shares`, one per live subscription, also when the project sets no share), computed when read. | accounts 4.4; `accounts/gate.rs` |
| Project accounts | The allowed list in order (`project_accounts`), roles' saved accounts (`role_accounts`), each running generation's account (`generations.launch`). | accounts 3.1, 3.4, 7 |
| Usage | `usage_buckets` and `usage_records`, kept 400 days; written for role tabs of Claude Code, Qwen Code and Antigravity CLI with a verified binding. Codex writes none: its usage intake is not built (adapters 7 rule 1). `cost_usd_estimate` is null in every bucket: no adapter reads a client's own estimate. `agent.usage` pages raw buckets. | core-ipc 13.4; adapters 7, 8; `crates/ade-core/src/store/claude.rs` |
| Outcomes | Nothing records which task a session worked on or how the task ended: the task journal is S3's. | core-ipc 7 |
| Charges | ADE holds no API key (accounts 1.7, A6). The build plan's client table found no supported subscription billing feed for any of the four clients, and a credit balance, such as the one the Codex app-server reports, is not a charge. | build plan (task ADE-1b), "Limits, spend and model data" |
| UI | The rail sections «Лимиты» and «Ресурсы» show «Пока нет данных» (`ui/src/shell/SectionPage.tsx`). The project overview's «Лимиты проекта», «Расход» and «Модели» (`ui/src/overview/LimitsCard.tsx`, `SpendCard.tsx`, `ModelsCard.tsx`) draw demo data: «Лимиты проекта» has a month window no client reports, «Расход» shows a share of a token budget no contract defines, and «Модели» ranks models by closed tasks, which nothing counts. The single-agent page's «Лимиты агента» reads `Account.limits` and stays as it is. | `ui/src/overview/`, `ui/src/core/SingleAgent.tsx` |

## 1. Rules for all three views

1. Four quantities, never mixed. Limit readings are percents of a vendor's windows and include use outside ADE. Tokens are what ADE recorded from its own role sessions. Equivalents are tokens times a dated list price. Charges are what a provider reports. A view never derives one from another: no tokens from a percent, no charge from an equivalent.
2. Unknown is shown as unknown, with what the store shows of its reason (2.2, 2.5, 3.6). No value is filled in, interpolated or shown as zero. `docs/product.md` says the same for the overview: a block without data shows an empty state.
3. The core computes and the views draw: freshness, window states, classes, the headline window, relations, ordering, equivalents and coverage come from the core, so the window and a paired phone show the same thing and no rule lives in two places. The gates of accounts 4.4 are computed the same way.
4. One screen on a phone. Each view opens as one list of one-line rows that fits a 390 × 844 screen (6.7); a row opens in place to its detail on tap, one row at a time, and what does not fit is one tap away. No view is a form.
5. Only what exists. «Модели» shows no rating until outcomes are recorded (section 4).

## 2. «Лимиты»

### 2.1 A row

One row per live account: the client's mark and the account's label, its headline window (2.3) as a bar with the percent and the reset time, and the reading's state (2.2). The row's detail lists every window of the reading, the source and read time, the subscription ceiling, and the projects related to the account with each project's share (2.4, 2.5).

### 2.2 Reading state

The core gives each account one `reading`, from what the store holds at `as_of`:

| `state` | When | Shown |
| --- | --- | --- |
| `fresh` | A stored reading with at least one window and `as_of − read_at ≤ limit_fresh_ms` (accounts 4.2, 300,000; the merged check counts a reading too old only when its age exceeds the limit, `AccountLimitReading::verdict_at`). A reading with source `qwen_quota_error` is always `fresh`: it holds until a successful turn clears it (accounts 4.1, 4.5). | the windows |
| `stale` | Such a reading with `as_of − read_at > limit_fresh_ms`. | the last windows, with automatic renewal while shown (2.6) |
| `empty` | A stored reading with no window: a read was tried at `read_at` through `source` and kept no usable window. The readers store one when a Codex app-server read fails or returns a report outside the reader's bounds (more than 32 windows, a name over 64 characters, a window of 0 minutes, so even a reply of 33 valid windows), and when a Claude status line's `rate_limits` holds no window the reader can use (`accounts/limits.rs`, `claude_usage.rs`). The store keeps the source and the time. Codex also returns `why: codex_no_windows`. OpenCode stores one only when a read failed (accounts 4.1). | «Проверка {время} через {источник}: лимиты не получены», and in the detail that adehq does not keep why. For `open_code2_console`: «Не удалось прочитать лимиты OpenCode», no detail |
| `none` | No stored reading. `why` says what the store shows of the reason. | the reason text of 6.5, no bar |

A row whose folder no start and no reading can use carries `home` (`missing`, `not_a_directory` or `changed`, accounts 1.3) beside its reading. The page then names the folder instead of the sign-in and the numbers, reads nothing for the account on open (2.6), holds «Обновить» back with that reason, and links to the account's row on «Аккаунты».

`why` for `none`, first match wins. Each case rests on a fact the store or the reader's own check holds at `as_of`:

For a Qwen subscription, the console state of 2.6 supplies `why` when neither the console nor the CLI has a reading. If the row falls back to a stored CLI quota error, the account row carries the same reason in `qwen_console_why` alongside the reading.

1. `signed_out`: the account's `sign_in.state` is `signed_out` or `expired`. A changed sign-in deletes the reading (accounts 4.3).
2. `quota_only`: a Qwen Code account outside the console subscription path. The CLI quota error is its available source (accounts 4.1).
3. For Claude Code without a live session on Windows, `claude_platform_unsupported` says that the reader is not built there (accounts 4.1). On supported platforms the last idle probe failure holds the reason from accounts 4.1. The codes are `claude_client_missing`, `claude_version_unsupported`, `claude_auth_unverified`, `claude_plan_unsupported`, `claude_output_unrecognised`, `claude_probe_failed`, `claude_no_answer`, `claude_model_call`, and `claude_capture_incomplete`. A legacy block without a saved reason gives `probe_blocked` until the next idle attempt checks the installed version. A live session is a terminal with a role in `starting` or `running` bound to the account in its current launch.
4. `probe_not_eligible`: a Claude Code account with no live session on Linux or macOS for which the idle reader requires a subscription signed in through `claude.ai`, a usable home, and no managed settings files (accounts 4.1). The core runs the same check; it reads file existence and nothing else. The reader deletes the stored reading in this case too.
5. `agy_no_windows`: an Antigravity account whose `sign_in.state` is `unknown` with a `checked_at`. Its sign-in check tries `agy usage --json` and sets `signed_in` and stores the windows only when that gives a complete report; anything else sets `unknown` with `checked_at` and deletes the reading (`accounts/sign_in.rs` `agy_probe`, `agy_usage::read`, accounts 1.5). So a check was tried at `checked_at` and no usable window came back. That covers a client that is missing or older than the reader's minimum, a home the reader does not accept, a run that did not start or failed, and an incomplete report; in several of these `agy usage` never ran. The store does not tell them apart. `checked_at` is returned, and the source is `agy_usage` by the client.
6. `opencode_no_windows`: an OpenCode account whose server answered that it has no limits to report (accounts 4.1). The sign-in is with no OpenCode Console workspace, or the workspace has neither a Go allowance nor a budget.
7. `no_reading`: the account is waiting for a limits reading and the core has no specific failure reason. For OpenCode this is an account with no answer yet: only a running agent's server gives one.

`completeness` of a `fresh` or `stale` reading comes from the verdict the reader stored with it, which the reader computed at `read_at` (`Policy::reading`):

- `complete`: the stored verdict is `room`. The reader gives `room` only when it kept every window the source reported and each has a percent.
- `incomplete`: a Claude `get_usage` reading has a window with unknown utilization. For other readers the stored verdict is `unknown`, every kept window has a percent, and no window's `resets_at` is before `read_at`. This indicates that the source reported windows the reader did not keep, as when a Claude status-line window is malformed (`claude_windows`).
- `unknown`: anything else. Except for partial Claude `get_usage` readings, the reader can set `full` before it checks completeness. A window without a percent is shown as such on the window itself (2.3).

Knowing more needs the reader to store its completeness flag with the reading (O-6).

`no_new_data` on a `fresh` or `stale` reading says that the client was asked again after `read_at` and gave nothing newer (accounts 4.1). The reading then shows its own time and says so (6.5). It is absent when false.

### 2.3 Windows

Each window is returned as stored (`name`, `used_percent`, `reached`, `resets_at`, `window_minutes`) with four derived fields.

`class`, from the window's length:

- `five_hour`: `window_minutes` is 300, or it is null and the name is `five_hour`;
- `week`: `window_minutes` is 10,080, or it is null and the name is `seven_day` or starts with `seven_day_scoped.`;
- `other`: anything else (Qwen's `quota`, Claude's `spend_limit`, an unknown length).

This covers every reader of accounts 4.1: Codex and Antigravity windows carry their minutes, and accounts 4.4 already gives Claude's names these lengths.

`ends_at` and `ends_by`, the end the gates of accounts 4.4 use (`accounts/gate.rs` `windows`):

- `reset`: the window has a `resets_at`; `ends_at` is that time.
- `length`: no `resets_at`, but a length is known (`window_minutes`, or the length accounts 4.4 gives a Claude name); `ends_at` is `read_at` plus the length. The window has reset by then at the latest. That is an inference, so the text says «сброс не позже».
- `none`: neither; `ends_at` is null and the window never ends by the clock (Qwen's quota, which a successful turn clears).

`state`: `reset` when `ends_by` is `reset` and `ends_at ≤ as_of`; `ended` when `ends_by` is `length` and `ends_at ≤ as_of`; otherwise `current`. A `reset` or `ended` window's percent belongs to the window before. The row shows «лимит сброшен в HH:MM, новых данных нет» or «лимит сброшен не позже HH:MM, новых данных нет» in place of the bar. The gates count such a window as 0% (accounts 4.4); the view shows that as reset, never as 0% (2.5).

What a `current` window draws:

- with a `used_percent`: a bar with that percent, and «исчерпан» when `reached`;
- `reached` with `used_percent` null: no bar and no amount, the text «Квота исчерпана», and no reset time when `resets_at` is null. Qwen's quota error stores exactly this window (`accounts/limits.rs`, `quota`, reached, no percent, no reset);
- neither: «процент не сообщается», no bar.

The `headline` is the `name` of the `current` window that ranks highest: a `reached` window above any window that is not, then the higher `used_percent`, ties going to the window listed first. A window with no percent that is not reached does not rank. Null when no window ranks. The rank only chooses the window. The bar and the amount always show the stored `used_percent` and `reached`, so a reached window without a percent draws the exhausted text, not 100%. The phone row draws the headline only; the detail draws all.

#### 2.3.1 Burn history and forecast

ADE retains up to 512 local account readings from the last 24 hours in the account's reading record. It samples the reads ADE already receives. Each snapshot carries the observed timestamp, source, window names, provider percentages and explicit resets when supplied. The store retains readings at least five minutes apart and preserves both sides of a new break. A reset, source or window length change, decreasing percent, change in whether a window or percent is supplied, failed read or gap over two hours breaks continuity. A window that consistently lacks a percentage does not force extra samples. Explicit reset timestamps up to two seconds apart in adjacent readings are treated as the same cycle, including when checking whether the old reset has passed and been replaced. Two adjacent unreached 0% readings with explicit resets also stay in the same cycle when those resets move. A missing reset still breaks continuity. A cleared account reading drops its history. Upgrading starts from the latest stored reading. History includes activity outside ADE when the provider includes that activity in its reading. ADE estimates burn by subtracting provider percentages within one window cycle. The estimate covers the sampled segment only.

A fresh, current window may carry `forecast`. Its `verdict` is `lasts_until_reset`, `runs_out_before_reset` or `not_enough_data`. To estimate, the core requires at least three observations spanning at least 30 minutes in the latest uninterrupted segment. Each observation needs an explicit reset and belongs to the same continuous cycle under the rules above. The latest reset must be in the future. A reset inferred from window length, a missing percentage, or a reached window gives `not_enough_data`. For a stale or ended window the field is absent. The Qwen console uses the same sampling rules in memory and keeps history across refreshes. Closing the console, requiring sign-in, an unavailable console reading or restarting the core clears that history. Console history belongs to the display path and supplies no CLI quota evidence.

An estimate carries `rate_pp_per_hour` (percentage points per hour), `sample_span_ms` and `runs_out_at` (UTC timestamp, null for zero burn or exhaustion at or beyond the reset). It projects from the last sample. Exhaustion at the reset counts as lasting until reset. `uncertainty` is `approximate`, or `variable` when the sample intervals' rates disagree on whether the quota lasts to the reset. Either estimate or `not_enough_data` can carry `boundary` when there is evidence of a `reset`, a `gap` or another `discontinuity` just before the sampled segment. These values describe past observations under a constant-rate assumption. They never change a launch gate. The pick's own weekly projection (pick.md, step 6) uses the same history with a span of its own.

### 2.4 Relations and order

An account relates to a project in up to four ways at `as_of`. An account carries every relation that holds:

- `allowed`: in the project's allowed list (`project_accounts`, accounts 3.4), with its position there.
- `bound`: a role tab of the project runs on it now: a terminal of the project with a `role_id`, in state `starting` or `running`, whose current generation's `launch.account_id` is the account. This is the reader's live-session test of 2.2, scoped to the project. A tab in any other state, or a binding stored for a tab's next launch (`terminal_accounts`), is not `bound`.
- `saved`: a live role of the project (`removed_at` null) has the account saved for its client (`role_accounts`), or the role would resolve to this client default because it has neither a saved account for its client nor a project preference (accounts 3.1). A project preference is already covered by `allowed`. A start or restart saves the chosen account and a completed move updates it (accounts 3.4, 5.4). The relation also applies before a role starts.
- `used`: the project has a bucket on the account with `hour` at or after `H − 719 h`, where `H` is the start of the UTC hour that holds `as_of` (the 720 bucket hours of 3.1's `30d`).

With a project (`project_id`), each account has a `place`: the first relation to that project that holds, in the order `allowed`, `bound`, `saved`, `used`; `other` when none holds. Accounts go by `place` in that order. Within `allowed`, they go by allowed-list position. Within every other place, and in the global view, they go by client in the order `claude_code`, `codex`, `qwen_code`, `antigravity`, the client's default account first, then in `account.list` order (creation time, then id). The order is total: the project's accounts always come before the others, and the id settles any tie. The global view has no `place`.

Each account carries `projects`: every live project with at least one relation to it, with its relations in the order above and, for a subscription, its share (2.5), in `project.list` order (added time, then id). The global view thus shows across projects which project draws on which account.

### 2.5 Ceilings and shares

- `ceiling`: on a subscription whose `limit_ceiling_percent` is set, that percent and its gate, the same as `Account.ceiling` (accounts 3.4, 4.4; `accounts/gate.rs` `ceiling`). Omitted otherwise.
- For a legacy project, `share` is its `limit_share_percent` and the gate returned by `account.project.get` in `shares`. With a null limit that gate has state `none` and carries the estimate when available. For a managed project, `plan_limits` matches the row of the same name in `account.project.get` for live accounts. The `share` field carries the managed primary entry's weekly share. The five-hour share and the overflow maximum are in `plan_limits`. Only subscription accounts have share estimates.

A gate's percent is not always an observed use. Each `ceiling` and `share` carries `basis`, derived from its gate and the reading, first match in the table's order, so that «сейчас {M}%» and «засчитано {M}%» appear only for an observed value. A share without a limit shows no text at all: nothing acts on its estimate, and where adehq recorded no use on the account in the window the estimate is the whole account's use (accounts 4.4).

| `basis` | When | Text |
| --- | --- | --- |
| `zero_limit` | The limit is 0: the gate is `at` with a null percent (`gate.rs` returns it before looking at the reading). | «Потолок adehq 0%: роли на этом аккаунте не запускаются», «Предел проекта 0%: роли проекта на этом аккаунте не запускаются» |
| `reached` | The gate names a `window` that is `reached`. The gates count a reached window as 100% whatever its stored percent (`gate.rs` `percent`), so the 100 is theirs, not the reading's. | «Потолок adehq {N}%: лимит исчерпан»; for a share the text of `observed`, since the project can be under its limit in a spent window |
| `observed` | The gate names a `window` that is not reached: its percent comes from that current window's stored percent, for a share the project's part of it (accounts 4.4). | «Потолок adehq {N}%: сейчас {M}%», «Предел проекта {N}%: засчитано {M}%», and «Предел проекта {N}% исчерпан: засчитано {M}%» once the gate is `at` |
| `no_current_window` | The gate has a percent and no `window`: every window of the reading has reset or ended (2.3), and the gate counts that as 0%. | «лимиты сброшены, новых данных нет», for a share «лимит сброшен, новых данных нет», never «0%» |
| `unknown` | Anything else: the gate is `unknown`, or `none` without a percent. | «нет данных» |

An `at` gate shows when it lifts only when its `resets_at` is not null: «до HH:MM» for a vendor's reset. `inferred_end` is true exactly when the gate is `at`, its `resets_at` is not null, and its named window has no `resets_at` but a known length (`ends_by: length`, 2.3); the gate's `resets_at` is then `read_at` plus that length (`gate.rs` `windows`), and the text says «сброс не позже HH:MM». A window with neither, Qwen's quota, gives an `at` gate with `resets_at` null and `inferred_end` false, and the text names no time.

Qwen Code's quota window (2.3) is its own case, since it has no reset, no length and so no start:

- ceiling: while the quota error stands, the gate is `at` with basis `reached`, `resets_at` null, `inferred_end` false: «Потолок adehq {N}%: квота исчерпана, время сброса неизвестно»;
- share: the share needs a window's start (`gate.rs` `share`), so with a positive limit the gate is `unknown`, and with a null limit `none` without a percent; basis `unknown` in both, with the text «расход проекта не посчитать: у квоты Qwen Code неизвестно начало периода»;
- without a stored quota error there is no reading, and both gates are as for any account without one: `unknown` (or `none` without a percent for a share without a limit), basis `unknown`, «нет данных».

Under the windows the detail says that a vendor's limit counts everything the account spent, including use outside adehq (accounts 4.4). Under the projects, when at least one of them has a limit, one line says how the counted percent comes about: «Расход аккаунта делится между проектами по записям adehq. Если за этот период записей нет, каждому проекту засчитан весь расход.»

### 2.6 Keeping displayed limits current

When `usage.limits` returns `visible_refresh: true`, the window or paired phone declares the accounts whose limits it shows using `usage.limits.watch`. It renews the declaration every 20 seconds and clears it when the page goes away or the window or browser becomes hidden. After a disconnect or 45 seconds without renewal the declaration expires. An account has one schedule across all connections. The core reads up to four due accounts together on opening and then reads one account at a time. At default freshness a successful sample is due after four minutes, with at most 15 attempts per account in a rolling hour. The vendor minimum interval still applies.

The display uses the last usable numbers while a read runs. Automatic retries keep those numbers and their time. After more than 15 minutes of failed renewal the screen shows when the numbers were last obtained, or when the failure began if there are no numbers, with the reason and the available action. Failed reads retry after one, five and then fifteen minutes. A Claude probe waits for a confirmed idle session and reports the working state separately. An OpenCode display read requires a running endpoint for that account. Qwen keeps its console schedule.

Only the display reading uses these samples. The account's saved reading, charge evidence, question time, ceiling, share, and pace still use the authoritative path. Viewing limits cannot release a stop, admit a start, or move a session. The former opening calls and manual refresh control are used with cores that omit `visible_refresh`.

Qwen subscriptions use the desktop console scheduler in accounts 4.3. A `qwen_console` reading shows the monthly window, reset and read time. It is fresh for 70 minutes, allowing time for the hourly refresh to finish. When the console has no reading, `qwen_console_closed`, `qwen_console_loading`, `qwen_console_sign_in` and `qwen_console_unavailable` tell the user what to do, including when the row shows a stored CLI quota error. The desktop opens or restores that account's console from the row.

### 2.7 Updates and `next_change_at`

`next_change_at` is the earliest of these instants, null when there is none:

- a display renewal failure reaching fifteen minutes;
- the deadline of each live Qwen console report and, for its monthly reading, `read_at + 70 minutes + 1 ms`;
- `read_at + limit_fresh_ms + 1 ms` of each `fresh` reading other than a Qwen quota error: a reading is still `fresh` at exactly `read_at + limit_fresh_ms` and `stale` 1 ms later;
- `ends_at` of each `current` window whose `ends_by` is `reset` or `length`: the window becomes `reset` or `ended` and its gates drop it;
- `pace.until` of each account at `full` pace (2.8);
- for each `used` relation the result shows, whatever other relations the pair has, the end of the 720-hour span of the pair's newest bucket (`hour + 720 h`), when the flag disappears from the account's `projects` (and the `place` may change).

Every candidate is after `as_of`, so a response never repeats a passed deadline. The view asks again at `next_change_at`.

The view subscribes to the topics `accounts`, `roles`, `terminals`, `projects` and `usage` without `project_id`, also within a project's scope, since a share changes when another project commits usage on the same account. It asks `usage.limits` again, at most once per 500 ms:

- on `account.added`, `account.updated`, `account.removed`, `account.project.updated`, and `account.move.updated` (a completed move changes a saved account, accounts 5.4);
- on `role.added` and `role.removed`. `role.updated` is not needed, since a saved account changes only with a start or restart, which publishes a terminal event, or with a move;
- on `terminal.added`, `terminal.exited`, `terminal.removed`, and a `terminal.updated` whose `state`, `generation` or `accounts` differ from what the view last saw for that terminal (a title change does not count). These cover a role that starts on or switches to an account before it commits any usage, which matters most for Codex, whose usage is never committed on this base;
- on `project.added`, `project.updated` and `project.removed`;
- on `usage.changed` whose `account_ids` name an account of the result;
- at `next_change_at`.

### 2.8 Pace near the limit

Near its limits an account slows down for new starts ([pick.md](pick.md#the-pace-of-an-account)). Limits shows whether it does now, why, what that changes and until when, and has the person's switch. A subscription row carries `pace`. It is omitted on other kinds and by an older core.

| Field | Value |
| --- | --- |
| `pace.mode` | `slowed` (default) or `full` |
| `pace.until` | with `full` only: when the slowdown comes back by itself |
| `pace.reasons` | why the account is slowed now, each `{reason, window, used_percent, until}`. `weekly_pace` adds `runs_out_at`, and a window that binds one group of the client's models adds `some_models`. Empty when nothing holds yet, and with `full` |
| `room_percent` on a window | percentage points left for a new worker |

The account is slowed now when `reasons` is not empty. The core derives the reasons from this account's current windows and the pick policy, for a new worker at medium risk, plus `high_risk_margin`. `until` is the reset of the window, null when unknown. A reason that stops every start in a window hides the weaker ones for it. `claude_week_spare` is given from 90% of the week whether or not a project has another Claude account, and its words say on what it depends. Antigravity limits its models in groups. For a window of one group the four reasons that name «здесь» say «на этих моделях» instead (“on these models” for “here”), since the other group can still start, and the window is named with its group: «Неделя (Gemini)», «5 ч (Claude и GPT)» (“Week (Gemini)”, “5h (Claude and GPT)”). `weekly_pace` is given for a client that the policy marks `while_lasts`. The Claude reserve compares the accounts of one project, so it appears at the agent and not here.

`room_percent` counts to the bound in force. With `slowed` that is the lowest of the start bound (98 by default, or the saved `limit_room_percent`, [pick.md](pick.md#the-two-bounds-of-room)), the stop that `reserve_pct` and `new_worker_room_pct` leave, and the ceiling. The move bound is not shown: an account can have room for new agents and none for a move. With `full` it is the lower of the vendor's 100% and the ceiling. It never goes below 0, and it is omitted without a percent or a current window. At 0 a start can still be possible, because a saved bound and `new_worker_room_pct` hold only above it. So the screen says that there is no room only for a window whose reason stops every start (`no_room`, `reserve_reached`, `new_worker_room`) or whose use has reached the ceiling or the vendor's own limit, which `full` leaves without a reason. Project shares stay on their own lines (2.5).

The row shows a chip while the account is slowed now or runs at `full`. The row has the two choices beside its pace status. The detail shows the room beside each window and one line per reason. Before a choice of `full` it says what changes, what stays and when it ends. The switch shows a new value only after the core's answer.

| Place | Russian | English |
| --- | --- | --- |
| switch | «Когда лимит на исходе» | “When the limit runs low” |
| choices | «С замедлением», «Без замедления» | “Slow down”, “No slowdown” |
| under `slowed` | «adehq бережёт остаток лимита: новые агенты выбирают другой аккаунт или ждут сброса. Начатая работа продолжается.» | “adehq keeps the rest of the limit: new agents choose another account or wait for the reset. Work already started goes on.” |
| under `full` | «Новые агенты берут этот аккаунт первым и расходуют лимит до конца. Агент может остановиться на лимите посреди работы. После недельного сброса замедление вернётся само. Паузы, потолок, пределы проектов и запрет доплат действуют как обычно.» | “New agents take this account first and use the limit to the end. An agent may stop at the limit in the middle of its work. After the weekly reset the slowdown comes back by itself. Holds, the ceiling, project limits and the ban on extra charges apply as usual.” |
| chip | «Замедлен»; «Без замедления до {время}» | “Slowed down”; “No slowdown until {time}” |
| room | «Новым агентам осталось {N}%»; without a start «Новым агентам места нет»; below 1, 0 included, «Новым агентам осталось < 1%» | “{N}% left for new agents”; without a start “No room for new agents”; below 1, 0 included, “< 1% left for new agents” |
| `no_room` | «{окно}: занято {M}%. Новые агенты здесь не запускаются до {время}.» | “{window}: {M}% used. New agents do not start here until {time}.” |
| `reserve_reached` | «{окно}: занято {M}%, остальное вы оставили в запас. Новые агенты здесь не запускаются до {время}.» | “{window}: {M}% used, and you keep the rest in reserve. New agents do not start here until {time}.” |
| `new_worker_room` | «{окно}: занято {M}%, остаток оставлен начатой работе. Новые агенты здесь не запускаются до {время}.» | “{window}: {M}% used, and the rest is kept for work already started. New agents do not start here until {time}.” |
| `high_risk_margin` | «{окно}: занято {M}%. Важные задачи здесь не начинаются до {время}: лимита может не хватить, чтобы их закончить.» | “{window}: {M}% used. Important tasks do not start here until {time}: the limit may not be enough to finish them.” |
| `claude_week_spare` | «Неделя: занято {M}%. Если на другом аккаунте Claude занято меньше 50%, новые агенты до {время} сначала берут его.» | “Week: {M}% used. If another Claude account has used less than 50%, new agents take that one first until {time}.” |
| `weekly_pace` | «При таком расходе недельный лимит кончится примерно {когда}, раньше сброса {время}. Новые агенты сначала берут другую подходящую модель, если она есть.» | “At this rate the weekly limit runs out at about {when}, before its reset {time}. New agents take another suitable model first if there is one.” |
| no known reset | «до сброса лимита» in place of «до {время}» | “until the limit resets” in place of “until {time}” |
| `pace_reset_unknown` | «Замедление не снято: неизвестно, когда сбросится недельный лимит этого аккаунта. Обновите лимиты и попробуйте ещё раз.» | “The slowdown is still on: it is not known when this account's weekly limit resets. Refresh the limits and try again.” |
| the same, `no_weekly_window` | «Замедление не снято: для этого аккаунта клиент не сообщает недельный лимит, поэтому неизвестно, когда вернуть замедление.» | “The slowdown is still on: the client reports no weekly limit for this account, so there is no known time to bring the slowdown back.” |
| the same, `signed_out` | «Замедление не снято: сначала войдите в этот аккаунт.» | “The slowdown is still on: sign in to this account first.” |

At an agent the words come from `slowed_from`. Where each stands, and which line gives way to it, is in [pick.md](pick.md#what-the-agents-tab-says).

| Place | Russian | English |
| --- | --- | --- |
| started elsewhere | «Агент работает на «{куда}»: аккаунт «{откуда}» замедлен до {время}.» | “The agent runs on “{to}”: account “{from}” is slowed down until {time}.” |
| start refused | «Агент не запущен: лимит подходящего аккаунта на исходе. Запустить можно будет после {время}. Замедление снимается в разделе «Лимиты».» | “The agent did not start: the suitable account is close to its limit. You can start it after {time}. You can turn the slowdown off in Limits.” |
| the same, and the role's earlier agent works on | «Агент не перезапущен и работает как раньше: лимит подходящего аккаунта на исходе. Запустить можно будет после {время}. Замедление снимается в разделе «Лимиты».» | “The agent was not restarted and goes on as before: the suitable account is close to its limit. You can start it after {time}. You can turn the slowdown off in Limits.” |
| before the press, when the plan names no account for that reason | «По плану проекта: лимит подходящего аккаунта на исходе. Запустить можно будет после {время}.» | “By the project plan: the suitable account is close to its limit. You can start it after {time}.” |
| skipped account of a role that waits | «Лимит этого аккаунта на исходе, остаток сохранён до {время}.» | “This account is close to its limit, and the rest is kept until {time}.” |
| `claude_reserve` | «На аккаунтах Claude осталось мало лимита, он оставлен для других задач. Агент работает на другой модели.» | “Little of the limit is left on the Claude accounts, and it is kept for other tasks. The agent runs on another model.” |

In the first line {время} is `slowed_from.until`. In a refusal and before a press it is `retry_at`, when a start is possible by everything the plan checks; without one that sentence is left out. The time is a bare hour or date, since the sentence has its own «после» (“after”). The words of a slowdown come before those of a hold, an overloaded model or a chosen client, since `slowed_from` names the account that would have started, and after those of a paused project. The account list of a form keeps its short item. In the tab of a stopped agent the line before the press takes the place of the plan's row about no account. The row stays beside a line about the chosen account's own limit, which does not name the reset.

The offer to turn the slowdown off appears only once Limits has the switch, only for an agent whose start `full` pace covers, and only to a person.

## 3. «Расход»

### 3.1 Tokens and periods

A period is a whole number of bucket hours ending with the current one: `to` is the start of the UTC hour after `as_of`, and `from` is `to` minus 24, 168 or 720 hours for `24h`, `7d` and `30d`. A bucket counts when `from ≤ hour < to`. Periods roll; they are not calendar days, so they mean the same in every time zone. A bucket's hour is that of its record's timestamp, or of the time the adapter read the record when the record has none (adapters 7 rule 6).

`usage.spend` accepts a calendar month as `period` in `YYYY-MM` form. The computer running the core supplies the time zone, using its rules at the date of each boundary, including daylight saving. The phone can be in a different zone. Future months are invalid according to the core's current local date.

Each recorded UTC bucket belongs to the local month containing its start. At +05:30, for example, the December boundary is 18:30 UTC on November 30. The 18:00 UTC bucket stays in November and the 19:00 UTC bucket starts December. A bucket is never split. The first UTC hour that starts in the local month is `from`. The earlier of the first bucket of the following month and the UTC hour after `as_of` is `to`. A current month can have `from == to` just after local midnight if its first eligible UTC hour has yet to start.

The response's `calendar` lists the core's current month and earlier months that can contain retained bucket hours. It also gives `refresh_at`, the next local month boundary as a timestamp. Spend uses those choices and includes the selected month while browsing. Month results add `month_coverage`. The `retained_from` value is the first eligible UTC bucket start in the selected month after applying the ledger's 400-day retention, or null if no hour of the month is within retention. The earliest and latest matching bucket starts go in `first_recorded_hour` and `last_recorded_hour`, both null when no bucket matches. Those fields describe observed usage. The ledger cannot attest to collection between those hours. The Models period and rolling spend-cap periods keep their existing bounds.

Each row carries:

- `tokens`: the sums of the bucket fields of adapters 7. `reasoning_tokens` sums the buckets that report it and is null when none does. The UI does not show it: reasoning is inside output (adapters 7).
- `counted_tokens`: `input_tokens + cache_write_tokens + output_tokens`. The row's headline number and its sort key. Cache reads are left out because they reread context a session already sent; they would otherwise outweigh everything else, so the detail shows them separately and says why (6.5).
- `sessions`: sessions with recorded usage, the number of distinct `(client, session_id)` among the row's buckets with a non-empty session id. A bucket with an empty session id adds tokens and no session.
- `equivalent` and `rate_ids` (3.4), and on account rows `charges` (3.5).

`total` sums the buckets in rows, the `rest` row and unallocated rows. Confirmed local buckets have a separate group (5.4).

### 3.2 Dimensions, filters, rows and order

`by` is one of `project`, `account`, `model`, `role`. A row's `key` names it:

- `project`: id and name; `removed` when the project was removed (core-ipc 6.6 keeps it as a soft-deleted row);
- `account`: id, label and client; `removed` for a removed account (accounts 1.3);
- `model`: client and model id. The client is part of the key, since one model id can run under two clients at two prices;
- `role`: id, key, title and project; `removed` for a removed role.

`filter` narrows the buckets; every field present applies:

- `project_id`, `role_id`, `client`;
- `account_id`: a UUID selects that account's buckets; `null` selects buckets without an account; omitted selects all. The three are distinct on the wire: the Rust type is `Option<Option<Uuid>>` with the merged `present_nullable` convention (`wire/mod.rs`, as `AdapterSession.bound_at` in `wire/agents.rs`), and the UI's generated type keeps `null` apart from an absent key;
- `model` (only with `client`): the model id, or the empty string for buckets without a model.

Removed projects, accounts and roles may be named. An id the store never had gives `not_found`.

Rows go by `counted_tokens`, largest first, then by label (model id for models) in code point order, then by id. `limit` (1 to 1,000, default 1,000) caps the rows. When more rows exist, the rest are summed into one row with key `{"kind": "rest", "rows": N}`, N being how many rows it sums.

Which rows open, and what their detail reads:

| Row | Detail |
| --- | --- |
| `project` | the same operation with the row's `project_id` added to the filter, `by: role` |
| `account` | with `account_id`, `by: model` |
| `model` | with `client` and `model`, `by: project`, or `by: role` within a project's scope |
| `role` | with `role_id`, `by: model` |
| `no_account` (3.3) | with `client` and `account_id: null`, `by: model` |
| `no_model` (3.3) | with `client` and `model: ""`, `by: role` |
| `rest` with `limit` below 1,000 | no detail: tapping it asks the same request again with `limit: 1000` and shows all rows in place |
| `rest` with `limit` 1,000 | does not open; its text says to narrow the period or choose a project |
| `total` | no request: it opens the four token kinds, the cache-read note and the footnote of 6.5 |

A detail's breakdown is itself a `usage.spend` result: it has its own `rate_ids`, `rest` and unallocated rows.

### 3.3 Unallocated

A bucket whose dimension value is not known is not in `rows` and is not spread over them. It goes into `unallocated`, one row per client:

- `by: account`: buckets with no account (`account_id` null: a generation launched without a binding), key `no_account`;
- `by: model`: buckets with no model (the empty string), key `no_model`.

Every bucket has a project and a role (core-ipc 13.4), so those dimensions have no unallocated rows. The view shows unallocated rows apart, under «Без привязки». The footnote says that only ADE's role sessions are counted: a client started in a plain tab or outside ADE is not in the ledger, though it is in the account's limit (accounts 4.4).

### 3.4 Price equivalents

Local usage is token-only. It never takes a rate, a subscription equivalent, or a place in `unpriced_tokens`. The local label describes the route selected at launch. A server chosen by the person can forward a request elsewhere, so the ledger makes no claim about any cost that server incurs.

Basis. An equivalent is what a bucket's tokens would cost at the list price that the maker of the model publishes for its own API, standard tier, for the model id the bucket records, in force at the bucket hour's UTC date. It is a comparison: not what a subscription paid, and not what another provider serving the same model charges. Spend rows name the API basis in the table heading or phone legend. Standalone prices include «по ценам API» or its short form (6.4, 6.5), and the detail names the maker's site and the date.

What can be priced. These rules decide which entries the rate table (5.11) may hold; the core only matches:

1. An entry names one exact, full model id of one maker, and only with evidence for that exact id (5.11). There are no prefix or family entries: a snapshot or a new id has no price until it has its own entry. A name the client resolves itself (such as `opus`, `sonnet` or `default`) gets none, since what it resolves to changes over time.
2. A client whose usage record does not say which provider served a request gets no entry for a model id that providers price differently. Qwen Code's record carries neither its auth type nor its provider (`agents/qwen.rs`: the record "does not say which one ran"), and its model ids can be any OpenAI-compatible provider's. So `qwen_code` has no entries in these cards, and its buckets are `none`.
3. A model without a public per-token price on its maker's page has no entry.

Limits the ledger sets. A record without its own model counts under the launch's model, and one without a timestamp counts in the hour it was read (adapters 7 rule 6). The bucket keeps no mark of either. An equivalent therefore prices the model and hour the bucket holds. When the launch named an alias, rule 1 leaves the bucket unpriced. Around a price change, a bucket of a record without a timestamp may take the neighbouring entry. A mark on the bucket would need an adapter and store change (O-6).

Lookup, per bucket, deterministic:

1. Candidates: the entries of the bucket's client whose `model` equals the bucket's model exactly and whose `from` is on or before the bucket hour's UTC date.
2. The candidate with the latest `from`. Rule 1 of 5.11 makes it one entry.
3. No candidate: the bucket is unpriced, even when another id shares a prefix with it.

Amount: `input_tokens × input + cache_write_tokens × cache_write + cache_read_tokens × cache_read + output_tokens × output`, with the entry's prices in micro-units of the currency per million tokens, summed exactly over a row's buckets (128-bit integers) and divided by 1,000,000 once per row, rounding half up to a whole micro-unit. Rows are rounded separately, so rows may not add up to the total to the last micro-unit.

- `state`: `priced` when every bucket of the row is priced, `partial` when some are, `none` when none is or the row has no tokens. `unpriced_tokens` is the sum of all four token fields of the unpriced buckets.
- `lower_bound`: true when a priced bucket used an entry marked `lower_bound`. An entry is marked so when its maker's price depends on what a bucket does not keep: the size of a single request, how long a cache entry lives, or a priority tier. The entry then holds the lowest price, and the equivalent is at least the amount shown.
- `currency`: USD only, since the entries are USD list prices. It is a constant of the wire so another currency can be added later without a new shape.
- `rate_ids` on each row (rows, `rest`, unallocated, the models and kinds of section 4): the ids of the entries that priced at least one of its buckets, in id order, so two rows with different models or dates name different entries. The result's `rates` holds every entry some row names, in id order, so the detail can show the site and date of each.

### 3.5 Charges

Actual charges come only from a provider read that ADE supports, and there is none (section 0). Each account row carries `charges: {"state": "unavailable", "reason": "no_supported_read"}`, and its detail says «Списания: провайдер не даёт adehq их читать». The wire keeps the field so that a later card can add a read without changing the row's shape. Its rule, fixed now: a charge is shown only at the scope the provider reports it, an account or an organization, and never split over projects, models or roles; a charge covering several accounts goes under «Без привязки».

### 3.6 Coverage

Coverage says how many launches in the result's scope have recorded usage, per client, and never turns a missing record into zero usage.

- Scope. A launch counts when it is a generation of a role tab (a terminal with a `role_id`), started before `to` and not ended before `from` (`generations.started_at`, `ended_at`). The filter applies as to buckets: `project_id` by the terminal's project, `role_id` by its role, `client` by `launch.client`, and `account_id` by `launch.account_id` (`null`: launches without an account). `model` does not apply. A bucket's model is the response's own and only falls back to the launch's, so the launch cannot say which model it served. With a `model` filter, `model_filter_ignored` is true and the UI says «запуски без учёта модели».
- `intake` is a property of the client, fixed in the core build: `supported` for `claude_code`, `codex`, `qwen_code` and `antigravity`, whose adapters record usage (adapters 7).
- For Quick sessions and terminals adopted from Quick sessions, use the generation's recorded project and role at admission for launch coverage and later usage attribution. A Quick agent generation belongs to the space even when its cwd is inside a registered checkout. A Quick shell has no role launch or usage ledger entry. An attach into a project applies the destination attribution to later generations. See [Quick sessions](quick-sessions.md#5-move-to-a-project-and-send-from-news).
- `launches` counts the launches in scope; `with_usage` counts those with at least one bucket in the period under the filter without `model` (joined on terminal and generation).
- One entry per client with a launch in scope or a bucket in the result, in the client order of 2.4.

`launches − with_usage` launches have no recorded usage in the period, and the store does not say why. The causes are: a generation that made no request; a session binding never verified, which reads no usage (adapters 7 rule 1); a session file the adapter could not read (the role's `usage_unreadable` note covers only its current generation); or, for Qwen Code, responses whose provider reported only a total, which the adapter skips (`agents/qwen.rs`). The UI shows the count with that list of causes, never as zero use. For a `not_built` client every launch lacks usage by construction, and the line says adehq does not record it yet.

### 3.7 Spend caps

Spending limits are specified in accounts 4.6 and are not available with key linking alone. Their enforcement uses an upper price and money set aside for the next answers of each line of work. The equivalent of 3.4 stays a lower bound for display and never proves room. The periods are rolling 24, 168 or 720 bucket hours for `day`, `week` and `month`. Spending caps use US dollars.

For a line on a spending limit, the usage display includes complete, validated response records. The spending limit counts the full reservation while the response is still being written, even when the display has yet to show its tokens. The display uses the rates in 3.4 and keeps the first complete record for each response. The spending limit uses the upper price and increases the charge if a later complete record reports a higher cost.

When a transcript cannot be read at generation exit, the reservation counts as spent from the time the generation ended. If adehq later reads a complete answer, it adds that charge and keeps the reservation counted until it leaves the spending period. The sum can therefore be higher than the actual charge for that period.

### 3.8 Updates

«Расход» and «Модели» subscribe to the topics `usage` and `terminals`, with `project_id` within a project's scope. They ask again, at most once per second:

- on `usage.changed` whose `first_hour` to `last_hour` meets the period (`first_hour < to` and `last_hour ≥ from`);
- on `terminal.added`, and on a `terminal.updated` of a role tab with a `generation` the view has not seen: a launch enters the coverage of 3.6;
- at the next UTC hour. The rolling periods move their start and end. A current calendar month moves its end within the month, and an archived month updates its retention boundary. The selected calendar month stays fixed.

A rename alone does not trigger a request; labels refresh with the next one.

## 4. «Модели»

The launch picker reads `account.model_options` ([core-ipc 14.3](core-ipc.md#143-accountmodel_options)). The read combines the current S4 exact model IDs and published output rates with metadata from the selected home. For Codex the home catalogue determines the choices and S4 supplies prices only. When the default and a choice both have a known output rate in the list, the picker compares their prices. Equal rates get the same-price hint. Differences under 1.5 times get a slight difference hint and larger differences round to a whole factor. The default itself has no comparison hint. Exact prices appear in the option tooltip. The activity view below still counts only models with recorded usage in its period.

### 4.1 What the data supports today

Per model (client and model id) over a period (3.1), from `usage_buckets` alone:

| Field | Meaning |
| --- | --- |
| `sessions` | sessions with recorded usage of the model (3.1): the sample size |
| `usage_hours` | distinct bucket hours with recorded usage of the model. One request in each of 40 hours counts the same as 40 hours of steady work, so this is not time worked and the UI never calls it that (6.5). |
| `roles`, `projects` | distinct roles and projects with buckets of the model |
| `tokens`, `counted_tokens`, `equivalent`, `rate_ids` | as in 3.1 and 3.4 |
| `kinds` | the same fields per kind of work (4.2) |

Models go by `sessions`, then `counted_tokens`, then model id. The order is by sample size and implies no quality: the view draws no rank numbers. A model row without a model id (buckets with the empty string) comes last, per client.

### 4.2 Kind of work

S3's task journal will give tasks a kind; today nothing does. The nearest thing that exists is the role a session ran in: a role key such as `dev` or `review` names a seat that does one kind of work, and the same key in two projects is likely the same seat. So today a kind is `{"source": "role_key", "key": <roles.key>}`, labelled «Роль» in the UI and never «Тип задачи». S3 adds `source: "task_kind"`.

The breakdown is exhaustive. Every bucket has a role (core-ipc 13.4), so a model's kinds are one per role key among its buckets, and their buckets partition the model's: the kinds' tokens, counted tokens and equivalent amounts before rounding add up to the model's. Each kind carries the same measures as the model: `sessions`, `usage_hours`, `roles`, `projects`, `tokens`, `counted_tokens`, `equivalent` and `rate_ids`. The kinds' sessions and hours may add up to more than the model's. One session can appear under two role keys when another role resumed it, and one hour can hold buckets of two role keys. Kinds go by `sessions`, then `counted_tokens`, then key. The list has no cap of its own: role keys are bounded by the roles in scope, and the frame bounds the result (5.9).

### 4.3 Sample size and coverage

`sessions` is the usage sample size per model and role key. `coverage` describes usage collection (3.6) with the models filter (`project_id` only).

A connection with both `usage` and `tasks` gets `outcomes.state: available`, with the count of merged tasks and the subsets with mixed or unattributed credit. Each model row carries `tasks` and an exhaustive `task_kinds` breakdown for the kinds credited to that model. A model credited by launch evidence alone can appear with zero usage. The role-key breakdown and the usage order in 4.1 still apply to the usage list.

A connection without `tasks` gets `{"state": "unavailable", "reason": "no_task_journal"}` and the original model rows. Its view opens with «Рейтинга пока нет: adehq ещё не ведёт задачи и не знает, какие из них закрыла модель».

### 4.4 Task outcomes and rating

The sample includes merged tasks whose last close falls in the period, within the requested project when scoped. Each credited model and task kind carries merged, known first review, approved at first review, sent-back and reopened task counts, plus the number of recorded regression events. First-review measures use independent review receipts from the last opening. Lead fix verifications do not change the result of that review.

`counted_tokens_per_task` averages all work-assignment counted tokens across the credited tasks with usage, rounded down to a whole token. With no recorded usage, the measure is null. Token counts use the same definition as 3.1.

The rating is `passed_first_review / known_first_review`, shown from 10 merged tasks and 80% first-review coverage. Below those thresholds the view displays the counts and the applicable reason. The view orders eligible models by their rating within each task kind.

| Measure | Source | Today |
| --- | --- | --- |
| Why a model was picked | the decision log of ADE's own model pick, a later card | no |

### 4.5 Task attribution

The usage transaction attributes each new record using its exact timestamp. It adds the tokens to `task_usage` under the role's newest `work` or `review` assignment started by that time (tasks.md 8.1). Records after return belong to that assignment until another starts. PMs, leads and standing roles are excluded. The task totals follow the task's retention, including when hourly usage buckets expire.

A model earns task credit with at least 90% of the counted tokens of the task's work assignments. A work generation without usage on another client makes the task mixed, even if its launch model is unset. For clients without usage intake, a different known launch model on the same client also makes the task mixed. With no usage records for the entire task, all work generations must agree on a known launch model. Mixed and unattributed tasks contribute to the outcome totals separately (tasks.md 8.2).

## 5. Wire

### 5.1 Feature and grants

The operations, the event and the topic below form the protocol-1 feature `usage` (core-ipc 2.7). A core enables it only on a connection that also negotiated `accounts` and `agents`, since its results carry their types; without it the operations are `unknown_op`. A paired phone that negotiates `usage` gets the operations below in `welcome.grants`, as for `accounts` (accounts 6.1). Role principals cannot negotiate `accounts` and so get none.

The value types, the operations' `*_args` and `*_result` and the event data go into `common.schema.json`, in one block at the end of `$defs`, every name starting with `Usage` or `usage_`. The request and response wrappers go into a new family file `usage.schema.json` with `usage.valid.json` and `usage.invalid.json`; the event into `events.schema.json`. The inline `source` enum of `AccountLimitReading` moves to a named `AccountLimitSource` that both types reference; what validates does not change.

### 5.2 Operations

Columns as in core-ipc 4.1.

| Operation | Family | Class | Target | Idempotency | Request / response `$defs` (`usage.schema.json`) | Args / result `$defs` (common) |
| --- | --- | --- | --- | --- | --- | --- |
| `usage.limits` | usage | read | project or none | none needed | `limits_request` / `limits_response` | `usage_limits_args` / `usage_limits_result` |
| `usage.limits.watch` | usage | connection lease | account IDs | replaces the declaration | `limits_watch_request` / `limits_watch_response` | inline |
| `usage.spend` | usage | read | project or none | none needed | `spend_request` / `spend_response` | `usage_spend_args` / `usage_spend_result` |
| `usage.models` | usage | read | project or none | none needed | `models_request` / `models_response` | `usage_models_args` / `usage_models_result` |

The read target is `project_id` for `usage.limits` and `filter.project_id` for spend and models. Each is answered from one read transaction of the store, so a result never mixes two states of the ledger. `as_of` is the core's clock at that read.

Errors, beyond those any operation returns (core-ipc 4.1): `not_found` with `details.kind` `project`, `account` or `role` for an id the store never had (`usage.limits` takes live projects only); `invalid_argument` with `details.pointer` for a request the schema refuses, including `model` without `client`; `response_too_large` (core-ipc 7.3) for a result above `max_frame_bytes` (5.9). No new error code.

### 5.3 `usage.limits`

Args: `project_id` (optional). Result: `as_of`, `fresh_ms` (`limit_fresh_ms` in force), `next_change_at` (2.7), and `accounts`: one `UsageLimitsAccount` per live account in the order of 2.4. Each carries `account_id`, `client`, `label`, `kind`, `is_default`, `sign_in` (the state of `Account.sign_in`), `place` (exactly when `project_id` was given), `reading` (2.2, 2.3), `ceiling` (2.5, omitted without one) and `projects` (2.4, 2.5). New cores include `metered`, and a project with a saved spend cap includes `spend_cap` (10). A subscription carries `pace`, and its windows `room_percent` (2.8).

Reads: `accounts`, `account_readings`, `claude_usage_probe_blocks`, `projects`, `project_accounts`, `project_account_settings`, `roles`, `role_accounts`, `terminals` and `generations` (the `bound` relation and the live-session test of `store/accounts.rs` `has_live_claude_account`), `usage_buckets` (the `used` relation, and the shares through `account_usage_weights`), and for `probe_not_eligible` the files the Claude idle probe checks for existence.

The optional `visible_refresh: true` supports `usage.limits.watch` on the same connection. Its `account_ids` array takes up to 1,024 account UUIDs and replaces the prior declaration. An empty array releases it. It returns an empty result. A row can include `renewal: {state: "reading"}` before the first answer, `{state: "working"}` while Claude is in use, or `{state: "failed", since, why}` after the failure interval.

### 5.4 `usage.spend`

Args: `period`, `by`, `filter` (optional), `limit` (optional, 1 to 1,000, default 1,000). Result: `as_of`, `period`, `from`, `to`, `by`, `total`, `rows`, `unallocated`, `coverage` and `rates` (3.1 to 3.6). A calendar month adds `month_coverage`. A future calendar month gives `invalid_argument` at `/args/period`. The optional `matrix: true` flag adds the matrix to a project breakdown (10).

Reads: `usage_buckets`, `projects`, `accounts` (removed included, for labels), `roles` (removed included), `generations` and `terminals` (coverage), and the rate table of 5.11.

ADE-783 adds optional `local` rows with `client`, `engine`, `model`, `tokens`, `counted_tokens` and `sessions`. These are runs on an engine adehq started here or a server the person selected, grouped by client, engine and model after applying the request filter. They have no price fields. The existing totals, rows, unallocated rows and project-by-account matrix cover the other buckets. Coverage and observed hours describe recorded usage across both groups. The result omits `local` when empty. An older window reads the original fields and intentionally shows the totals without local usage.

### 5.5 `usage.models`

The result can include the same `local` rows as `usage.spend`. Those tokens stay out of the existing model breakdown. Task outcomes still describe the task journal.

Args: `period`, `filter` (optional, `project_id` only). Result: `as_of`, `period`, `from`, `to`, `models`, `coverage`, `outcomes` and `rates` (section 4).

Reads: `usage_buckets`, `projects` (the filter's id), `roles`, `generations` and `terminals` (coverage), and the rate table.

### 5.6 Event `usage.changed` and the topic `usage`

Topic `usage` (`UsageTopic`), added to `Topic` and to the topics that `events.subscribe`'s `project_id` filters (core-ipc 4.2; `events/mod.rs` filters `worktrees`, `terminals`, `roles` and `project.ci.updated`). Event `usage.changed`, data `usage_changed_data`: `project_id`; `first_hour` and `last_hour`, the earliest and latest bucket hour its commits changed (a drain after a restart can touch old hours, adapters 7 rule 3); and `account_ids`, the accounts of the changed buckets, buckets without an account left out. It carries no tokens.

Timing, per project. The core publishes after it commits usage for the project (a batch or a drain, adapters 7 rules 3 and 5). A commit at time t publishes at once when the project had no `usage.changed` in the `usage_event_ms` (config, default 10,000) before t. Otherwise it is held, and every commit held for the project is published as one event, at the previous event's time plus `usage_event_ms`, with the hours and accounts of all of them. A project's events are thus at least `usage_event_ms` apart. Two batches 3 s apart after a quiet period give exactly two events, one at the first batch and one 10 s after it covering the second; a third batch 12 s after the first gives a third event 20 s after the first. A view refreshes for an event whose hour range meets its period (3.8), not only for its last hour.

Subscription. A subscription with `project_id` receives only that project's events; one without receives all. `events.subscribe` with `usage` on a connection that did not negotiate the feature fails with `invalid_argument` and `details.pointer` `/args/topics/<index>`, as the dispatcher already does for `roles` and `accounts` (`ipc/dispatch.rs`). The topic has no snapshot, as `roles` has none: a subscription with `snapshot: true` and topics `["accounts", "usage"]` gets a snapshot with its `accounts` key and no key for `usage`, and the view reads after subscribing.

A saved reading publishes `account.updated` (accounts 4.3). Display samples and renewal states publish `usage.limits.updated` on `usage` with `{account_id}`. The view re-reads `usage.limits` when its result contains that account.

### 5.7 Schemas: `common.schema.json` additions

```json
{
  "UsageTopic": { "description": "Event topic the usage feature adds (usage.md 5.6).", "const": "usage" },
  "UsagePeriod": { "description": "24, 168 or 720 whole UTC bucket hours ending with the current one (usage.md 3.1).", "enum": ["24h", "7d", "30d"] },
  "UsageDimension": { "enum": ["project", "account", "model", "role"] },
  "UsageWindowClass": { "description": "usage.md 2.3.", "enum": ["five_hour", "week", "other"] },
  "UsageRateId": { "type": "string", "pattern": "^[a-z0-9][a-z0-9._-]{0,99}$" },
  "UsageRateIds": { "description": "Rate entries that priced at least one bucket of a row, in id order (usage.md 3.4).", "type": "array", "uniqueItems": true, "items": { "$ref": "#/$defs/UsageRateId" } },
  "UsageForecast": { "oneOf": [
    { "type": "object", "required": ["verdict"], "properties": {
      "verdict": { "const": "not_enough_data" }, "boundary": { "enum": ["reset", "gap", "discontinuity"] }
    }, "additionalProperties": false },
    { "type": "object", "required": ["verdict", "rate_pp_per_hour", "sample_span_ms", "runs_out_at", "uncertainty"], "properties": {
      "verdict": { "enum": ["lasts_until_reset", "runs_out_before_reset"] },
      "boundary": { "enum": ["reset", "gap", "discontinuity"] },
      "rate_pp_per_hour": { "type": "number", "minimum": 0 },
      "sample_span_ms": { "type": "integer", "minimum": 1800000 },
      "runs_out_at": { "oneOf": [{ "$ref": "#/$defs/Timestamp" }, { "type": "null" }] },
      "uncertainty": { "enum": ["approximate", "variable"] }
    }, "additionalProperties": false }
  ] },
  "UsageLimitWindow": {
    "description": "A window of the stored reading as stored, with its class, its end and whether that end has passed (usage.md 2.3).",
    "type": "object",
    "required": ["name", "class", "used_percent", "reached", "resets_at", "window_minutes", "ends_at", "ends_by", "state"],
    "properties": {
      "name": { "type": "string", "minLength": 1, "maxLength": 64 },
      "class": { "$ref": "#/$defs/UsageWindowClass" },
      "used_percent": { "type": ["number", "null"], "minimum": 0, "maximum": 100 },
      "reached": { "type": "boolean" },
      "resets_at": { "oneOf": [{ "$ref": "#/$defs/Timestamp" }, { "type": "null" }] },
      "window_minutes": { "type": ["integer", "null"], "minimum": 1 },
      "ends_at": { "oneOf": [{ "$ref": "#/$defs/Timestamp" }, { "type": "null" }] },
      "ends_by": { "description": "reset: resets_at; length: read_at plus the window's length, inferred; none: no known end.", "enum": ["reset", "length", "none"] },
      "state": { "enum": ["current", "reset", "ended"] },
      "forecast": { "$ref": "#/$defs/UsageForecast" },
      "room_percent": { "description": "Percentage points left for a new worker (usage.md 2.8). Absent without a percent or a current window.", "type": "number", "minimum": 0, "maximum": 100 }
    }
  },
  "UsagePace": {
    "description": "Whether an account slows down for new starts near its limits, and why it does now (usage.md 2.8). until: with full only, when the slowdown comes back by itself.",
    "type": "object",
    "required": ["mode", "reasons"],
    "properties": {
      "mode": { "enum": ["slowed", "full"] },
      "until": { "$ref": "#/$defs/Timestamp" },
      "reasons": { "description": "Empty when nothing holds yet, and with full.", "type": "array", "items": { "$ref": "#/$defs/UsagePaceReason" } }
    }
  },
  "UsagePaceReason": {
    "type": "object",
    "required": ["reason", "window", "used_percent", "until"],
    "properties": {
      "reason": { "enum": ["no_room", "reserve_reached", "new_worker_room", "high_risk_margin", "claude_week_spare", "weekly_pace"] },
      "window": { "type": "string", "minLength": 1, "maxLength": 64 },
      "some_models": { "description": "The window binds one group of the client's models; the others can still start. Absent when it binds all.", "const": true },
      "used_percent": { "description": "100 for a window the vendor reports as reached.", "type": "number", "minimum": 0, "maximum": 100 },
      "until": { "description": "The reset of the window; null when unknown.", "oneOf": [{ "$ref": "#/$defs/Timestamp" }, { "type": "null" }] },
      "runs_out_at": { "description": "weekly_pace only: when new starts end at this rate.", "$ref": "#/$defs/Timestamp" }
    }
  },
  "UsageLimitsReading": {
    "description": "usage.md 2.2. none: no stored reading, why says what the store shows; empty: a stored reading with no window.",
    "oneOf": [
      {
        "type": "object",
        "required": ["state", "why"],
        "properties": {
          "state": { "const": "none" },
          "why": { "$ref": "common.schema.json#/$defs/UsageNoneWhy" },
          "checked_at": { "description": "With agy_no_windows only.", "$ref": "#/$defs/Timestamp" }
        }
      },
      {
        "type": "object",
        "required": ["state", "source", "read_at"],
        "properties": {
          "state": { "const": "empty" },
          "source": { "$ref": "#/$defs/AccountLimitSource" },
          "read_at": { "$ref": "#/$defs/Timestamp" },
          "why": { "$ref": "common.schema.json#/$defs/UsageNoneWhy" }
        }
      },
      {
        "type": "object",
        "required": ["state", "source", "read_at", "completeness", "headline", "windows"],
        "properties": {
          "state": { "enum": ["fresh", "stale"] },
          "source": { "$ref": "#/$defs/AccountLimitSource" },
          "read_at": { "$ref": "#/$defs/Timestamp" },
          "completeness": { "enum": ["complete", "incomplete", "unknown"] },
          "headline": { "type": ["string", "null"], "minLength": 1, "maxLength": 64 },
          "windows": { "type": "array", "minItems": 1, "maxItems": 32, "items": { "$ref": "#/$defs/UsageLimitWindow" } },
          "no_new_data": { "description": "The client was asked again after read_at and gave nothing newer.", "type": "boolean" }
        }
      }
    ]
  },
  "UsageLimitShare": {
    "description": "An owner's limit with its gate (accounts.md 3.4, 4.4; usage.md 2.5). limit_percent is null only on a project's share without a configured limit; a ceiling always has one.",
    "type": "object",
    "required": ["limit_percent", "gate", "basis", "inferred_end"],
    "properties": {
      "limit_percent": { "type": ["integer", "null"], "minimum": 0, "maximum": 100 },
      "gate": { "$ref": "#/$defs/AccountLimitGate" },
      "basis": { "enum": ["zero_limit", "reached", "observed", "no_current_window", "unknown"] },
      "inferred_end": { "type": "boolean" },
      "attributed_percent": { "type": "integer", "minimum": 0, "maximum": 100 }
    }
  },
  "UsageLimitsProject": {
    "type": "object",
    "required": ["project_id", "name", "relations"],
    "properties": {
      "project_id": { "$ref": "#/$defs/Uuid7" },
      "name": { "type": "string", "minLength": 1, "maxLength": 255 },
      "relations": { "type": "array", "minItems": 1, "maxItems": 4, "uniqueItems": true, "items": { "enum": ["allowed", "bound", "saved", "used"] } },
      "share": { "description": "Present exactly on subscriptions (usage.md 2.5).", "$ref": "#/$defs/UsageLimitShare" },
      "spend_cap": {"$ref":"#/$defs/AccountSpendCap"}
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
      "home": { "description": "Why no start and no reading can use the account's folder now (accounts.md 1.3). Omitted when they can, and by an older core.", "enum": ["missing", "not_a_directory", "changed"] },
      "place": { "description": "Present exactly when the request named a project (usage.md 2.4).", "enum": ["allowed", "bound", "saved", "used", "other"] },
      "reading": { "$ref": "#/$defs/UsageLimitsReading" },
      "qwen_console_why": { "description": "Why the console has no monthly reading when the row shows the stored CLI quota error.", "$ref": "common.schema.json#/$defs/UsageNoneWhy" },
      "ceiling": { "$ref": "#/$defs/UsageLimitShare" },
      "projects": { "description": "Every live related project; no cap (usage.md 5.9).", "type": "array", "items": { "$ref": "#/$defs/UsageLimitsProject" } },
      "metered": {"type":"boolean"},
      "pace": { "description": "On subscriptions only.", "$ref": "#/$defs/UsagePace" }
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
      "accounts": { "description": "Every live account; no cap (usage.md 5.9).", "type": "array", "items": { "$ref": "#/$defs/UsageLimitsAccount" } }
    }
  },
  "UsageSpendKey": {
    "description": "What a row counts (usage.md 3.2, 3.3). no_account and no_model are unallocated rows; rest sums the rows past limit, rows of them.",
    "oneOf": [
      { "type": "object", "required": ["kind", "id", "label", "removed"], "properties": { "kind": { "const": "project" }, "id": { "$ref": "#/$defs/Uuid7" }, "label": { "type": "string", "minLength": 1, "maxLength": 255 }, "removed": { "type": "boolean" } } },
      { "type": "object", "required": ["kind", "id", "label", "client", "removed"], "properties": { "kind": { "const": "account" }, "id": { "$ref": "#/$defs/Uuid7" }, "label": { "type": "string", "minLength": 1, "maxLength": 80 }, "client": { "$ref": "#/$defs/AccountClient" }, "removed": { "type": "boolean" } } },
      { "type": "object", "required": ["kind", "client", "model"], "properties": { "kind": { "const": "model" }, "client": { "$ref": "#/$defs/AccountClient" }, "model": { "type": "string", "minLength": 1, "maxLength": 200 } } },
      { "type": "object", "required": ["kind", "id", "key", "label", "project_id", "project_label", "removed"], "properties": { "kind": { "const": "role" }, "id": { "$ref": "#/$defs/Uuid7" }, "key": { "$ref": "#/$defs/Slug" }, "label": { "type": "string", "minLength": 1, "maxLength": 80 }, "project_id": { "$ref": "#/$defs/Uuid7" }, "project_label": { "type": "string", "minLength": 1, "maxLength": 255 }, "removed": { "type": "boolean" } } },
      { "type": "object", "required": ["kind", "client"], "properties": { "kind": { "enum": ["no_account", "no_model"] }, "client": { "$ref": "#/$defs/AccountClient" } } },
      { "type": "object", "required": ["kind", "rows"], "properties": { "kind": { "const": "rest" }, "rows": { "type": "integer", "minimum": 1 } } }
    ]
  },
  "UsageEquivalent": {
    "description": "Tokens at a dated API list price (usage.md 3.4); never a charge. amount_micros is in millionths of the currency.",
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
    "required": ["key", "rate_ids"],
    "properties": {
      "key": { "$ref": "#/$defs/UsageSpendKey" },
      "rate_ids": { "$ref": "#/$defs/UsageRateIds" },
      "charges": { "description": "Present exactly on account rows.", "$ref": "#/$defs/UsageCharges" }
    }
  },
  "UsageRate": {
    "description": "One entry of the rate table (usage.md 3.4, 5.11). Prices in micro-units of the currency per million tokens.",
    "type": "object",
    "required": ["id", "client", "model", "from", "currency", "source", "read_on", "evidence", "lower_bound", "micros_per_mtok"],
    "properties": {
      "id": { "$ref": "#/$defs/UsageRateId" },
      "client": { "$ref": "#/$defs/AccountClient" },
      "model": { "description": "The exact model id; no prefixes (usage.md 3.4).", "type": "string", "minLength": 1, "maxLength": 200 },
      "from": { "type": "string", "pattern": "^[0-9]{4}-[0-9]{2}-[0-9]{2}$" },
      "currency": { "const": "USD" },
      "source": { "type": "string", "pattern": "^https://", "maxLength": 500 },
      "read_on": { "type": "string", "pattern": "^[0-9]{4}-[0-9]{2}-[0-9]{2}$" },
      "evidence": { "description": "The page's own words for the prices of this exact id and, when it states one, the date they apply from (usage.md 5.11).", "type": "string", "minLength": 1, "maxLength": 500 },
      "id_source": { "description": "The maker's page giving this exact id for the name the pricing page uses, when they differ.", "type": "string", "pattern": "^https://", "maxLength": 500 },
      "archive": { "description": "An existing archived copy of source.", "type": "string", "pattern": "^https://", "maxLength": 500 },
      "archived_on": { "description": "The date the archive copy was captured, before or after read_on.", "type": "string", "pattern": "^[0-9]{4}-[0-9]{2}-[0-9]{2}$" },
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
    "dependentRequired": { "archive": ["archived_on"], "archived_on": ["archive"] },
    "additionalProperties": false
  },
  "UsageCoverage": {
    "description": "Launches in the result's scope and how many have recorded usage, per client (usage.md 3.6).",
    "type": "object",
    "required": ["model_filter_ignored", "clients"],
    "properties": {
      "model_filter_ignored": { "type": "boolean" },
      "clients": {
        "type": "array",
        "items": {
          "type": "object",
          "required": ["client", "intake", "launches", "with_usage"],
          "properties": {
            "client": { "$ref": "#/$defs/AccountClient" },
            "intake": { "enum": ["supported", "not_built"] },
            "launches": { "type": "integer", "minimum": 0 },
            "with_usage": { "type": "integer", "minimum": 0 }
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
      "account_id": { "description": "Omitted: all; null: buckets without an account; a UUID: that account (usage.md 3.2).", "oneOf": [{ "$ref": "#/$defs/Uuid7" }, { "type": "null" }] },
      "client": { "$ref": "#/$defs/AccountClient" },
      "model": { "description": "The empty string selects buckets without a model.", "type": "string", "maxLength": 200 },
      "role_id": { "$ref": "#/$defs/Uuid7" }
    },
    "dependentRequired": { "model": ["client"] },
    "additionalProperties": false
  },
  "UsageSpendPeriod": { "oneOf": [{ "$ref": "#/$defs/UsagePeriod" }, { "type": "string", "pattern": "^([1-9][0-9]{3}|[0-9][1-9][0-9]{2}|[0-9]{2}[1-9][0-9]|[0-9]{3}[1-9])-(0[1-9]|1[0-2])$" }] },
  "UsageMonthCoverage": {
    "type": "object",
    "required": ["retained_from", "first_recorded_hour", "last_recorded_hour"],
    "properties": {
      "retained_from": { "oneOf": [{ "$ref": "#/$defs/Timestamp" }, { "type": "null" }] },
      "first_recorded_hour": { "oneOf": [{ "$ref": "#/$defs/Timestamp" }, { "type": "null" }] },
      "last_recorded_hour": { "oneOf": [{ "$ref": "#/$defs/Timestamp" }, { "type": "null" }] },
      "launch_history_partial": {"type":"boolean"}
    }
  },
  "UsageCalendar": {"type":"object","required":["months","refresh_at"],"properties":{"months":{"type":"array","minItems":1,"items":{"type":"string","pattern":"^([1-9][0-9]{3}|[0-9][1-9][0-9]{2}|[0-9]{2}[1-9][0-9]|[0-9]{3}[1-9])-(0[1-9]|1[0-2])$"}},"refresh_at":{"$ref":"#/$defs/Timestamp"}}},
  "UsageSpendMatrix": {"type":"object","required":["columns","rows"],"properties":{"columns":{"type":"array","items":{"$ref":"#/$defs/UsageMatrixColumn"}},"rows":{"type":"array","items":{"$ref":"#/$defs/UsageMatrixRow"}}}},
  "UsageMatrixColumn": {"allOf":[{"$ref":"#/$defs/UsageMatrixAmount"}],"type":"object","required":["key"],"properties":{"key":{"$ref":"#/$defs/UsageSpendKey"},"account_kind":{"$ref":"#/$defs/AccountKind"}}},
  "UsageMatrixRow": {"type":"object","required":["cells"],"properties":{"cells":{"type":"array","items":{"$ref":"#/$defs/UsageMatrixCell"}}}},
  "UsageMatrixCell": {"allOf":[{"$ref":"#/$defs/UsageMatrixAmount"}],"type":"object","required":["column"],"properties":{"column":{"type":"integer","minimum":0}}},
  "UsageMatrixAmount": {"type":"object","required":["counted_tokens","equivalent"],"properties":{"counted_tokens":{"type":"integer","minimum":0,"maximum":9007199254740991},"equivalent":{"$ref":"#/$defs/UsageEquivalent"}}},
  "UsageTaskKindTotal": {"type":"object","required":["kind","tasks","counted_tokens"],"properties":{"kind":{"$ref":"#/$defs/TaskKind"},"tasks":{"type":"integer","minimum":1},"counted_tokens":{"type":"integer","minimum":0,"maximum":9007199254740991}}},
  "usage_spend_args": {
    "type": "object",
    "required": ["period", "by"],
    "properties": {
      "period": { "$ref": "#/$defs/UsageSpendPeriod" },
      "by": { "$ref": "#/$defs/UsageDimension" },
      "filter": { "$ref": "#/$defs/UsageSpendFilter" },
      "limit": { "type": "integer", "minimum": 1, "maximum": 1000, "default": 1000 },
      "matrix": {"type":"boolean"},
      "task_kinds": {"type":"boolean"}
    },
    "additionalProperties": false
  },
  "usage_spend_result": {
    "type": "object",
    "required": ["as_of", "period", "from", "to", "by", "total", "rows", "unallocated", "coverage", "rates"],
    "properties": {
      "as_of": { "$ref": "#/$defs/Timestamp" },
      "period": { "$ref": "#/$defs/UsageSpendPeriod" },
      "from": { "$ref": "#/$defs/Timestamp" },
      "to": { "$ref": "#/$defs/Timestamp" },
      "by": { "$ref": "#/$defs/UsageDimension" },
      "total": { "$ref": "#/$defs/UsageSpendTotals" },
      "rows": { "description": "At most limit rows, then the rest row.", "type": "array", "maxItems": 1001, "items": { "$ref": "#/$defs/UsageSpendRow" } },
      "unallocated": { "type": "array", "items": { "$ref": "#/$defs/UsageSpendRow" } },
      "coverage": { "$ref": "#/$defs/UsageCoverage" },
      "month_coverage": { "$ref": "#/$defs/UsageMonthCoverage" },
      "rates": { "type": "array", "items": { "$ref": "#/$defs/UsageRate" } },
      "calendar": {"$ref":"#/$defs/UsageCalendar"},
      "matrix": {"$ref":"#/$defs/UsageSpendMatrix"},
      "task_kinds": {"type":"array","items":{"$ref":"#/$defs/UsageTaskKindTotal"}}
    }
  },
  "UsageKind": {
    "description": "A kind of work (usage.md 4.2). Today only role_key; S3 adds task_kind.",
    "type": "object",
    "required": ["source", "key"],
    "properties": { "source": { "const": "role_key" }, "key": { "$ref": "#/$defs/Slug" } }
  },
  "UsageModelMeasures": {
    "type": "object",
    "required": ["sessions", "usage_hours", "roles", "projects", "tokens", "counted_tokens", "equivalent", "rate_ids"],
    "properties": {
      "sessions": { "type": "integer", "minimum": 0 },
      "usage_hours": { "type": "integer", "minimum": 0 },
      "roles": { "type": "integer", "minimum": 0 },
      "projects": { "type": "integer", "minimum": 0 },
      "tokens": { "$ref": "#/$defs/AdapterTokens" },
      "counted_tokens": { "type": "integer", "minimum": 0, "maximum": 9007199254740991 },
      "equivalent": { "$ref": "#/$defs/UsageEquivalent" },
      "rate_ids": { "$ref": "#/$defs/UsageRateIds" }
    }
  },
  "UsageModelKind": {
    "allOf": [{ "$ref": "#/$defs/UsageModelMeasures" }],
    "type": "object",
    "required": ["kind"],
    "properties": { "kind": { "$ref": "#/$defs/UsageKind" } }
  },
  "UsageModelRow": {
    "allOf": [{ "$ref": "#/$defs/UsageModelMeasures" }],
    "type": "object",
    "required": ["client", "model", "kinds"],
    "properties": {
      "client": { "$ref": "#/$defs/AccountClient" },
      "model": { "description": "null: buckets without a model.", "type": ["string", "null"], "minLength": 1, "maxLength": 200 },
      "kinds": { "description": "One per role key among the model's buckets; no cap (usage.md 4.2).", "type": "array", "items": { "$ref": "#/$defs/UsageModelKind" } }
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
      "models": { "description": "Every model in scope; no cap (usage.md 5.9).", "type": "array", "items": { "$ref": "#/$defs/UsageModelRow" } },
      "coverage": { "$ref": "#/$defs/UsageCoverage" },
      "outcomes": { "$ref": "#/$defs/UsageOutcomes" },
      "rates": { "type": "array", "items": { "$ref": "#/$defs/UsageRate" } }
    }
  },
  "usage_changed_data": {
    "type": "object",
    "required": ["project_id", "first_hour", "last_hour", "account_ids"],
    "properties": {
      "project_id": { "$ref": "#/$defs/Uuid7" },
      "first_hour": { "$ref": "#/$defs/Timestamp" },
      "last_hour": { "$ref": "#/$defs/Timestamp" },
      "account_ids": { "type": "array", "uniqueItems": true, "items": { "$ref": "#/$defs/Uuid7" } }
    }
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

`usage.valid.json` holds at least these cases; ids follow the existing examples' pattern. The three spend requests cover `account_id` omitted, a UUID and `null`; S4-L1 round-trips each through the request decoder and the typed encoder (5.10).

```json
{ "name": "usage.limits request for a project", "ref": "usage.schema.json#/$defs/limits_request",
  "message": { "t": "req", "id": 301, "op": "usage.limits", "args": { "project_id": "01a254bc-f780-7001-8001-5eed00000001" } } }
```

```json
{ "name": "usage.limits response: every reading state, relations and shares", "ref": "usage.schema.json#/$defs/limits_response",
  "message": { "t": "res", "id": 301, "ok": true, "ev": 400, "result": {
    "as_of": "2026-12-12T08:20:00.000Z", "fresh_ms": 300000, "next_change_at": "2026-12-12T08:23:00.001Z",
    "accounts": [
      { "account_id": "01a254bc-f780-700a-800a-5eed0000000a", "client": "claude_code", "label": "Work", "kind": "subscription",
        "is_default": true, "sign_in": "signed_in", "place": "allowed",
        "reading": { "state": "fresh", "source": "claude_statusline", "read_at": "2026-12-12T08:18:00.000Z", "completeness": "complete",
          "headline": "five_hour",
          "windows": [
            { "name": "five_hour", "class": "five_hour", "used_percent": 62, "reached": false, "resets_at": "2026-12-12T11:00:00.000Z", "window_minutes": null,
              "ends_at": "2026-12-12T11:00:00.000Z", "ends_by": "reset", "state": "current" },
            { "name": "seven_day", "class": "week", "used_percent": 41, "reached": false, "resets_at": "2026-12-15T00:00:00.000Z", "window_minutes": null,
              "ends_at": "2026-12-15T00:00:00.000Z", "ends_by": "reset", "state": "current" } ] },
        "ceiling": { "limit_percent": 90, "gate": { "state": "under", "percent": 62, "window": "five_hour", "resets_at": null }, "basis": "observed", "inferred_end": false },
        "projects": [
          { "project_id": "01a254bc-f780-7001-8001-5eed00000001", "name": "demo", "relations": ["allowed", "bound", "saved", "used"],
            "share": { "limit_percent": 50, "gate": { "state": "under", "percent": 31, "window": "five_hour", "resets_at": null }, "basis": "observed", "inferred_end": false } },
          { "project_id": "01a254bc-f780-7002-8002-5eed00000002", "name": "site", "relations": ["used"],
            "share": { "limit_percent": null, "gate": { "state": "none", "percent": 31, "window": "five_hour", "resets_at": null }, "basis": "observed", "inferred_end": false } } ] },
      { "account_id": "01a254bc-f780-700b-800b-5eed0000000b", "client": "codex", "label": "Codex", "kind": "subscription",
        "is_default": true, "sign_in": "signed_in", "place": "saved",
        "reading": { "state": "stale", "source": "codex_app_server", "read_at": "2026-12-12T06:00:00.000Z", "completeness": "complete",
          "headline": "codex.secondary",
          "windows": [
            { "name": "codex.primary", "class": "five_hour", "used_percent": 80, "reached": false, "resets_at": "2026-12-12T08:00:00.000Z", "window_minutes": 300,
              "ends_at": "2026-12-12T08:00:00.000Z", "ends_by": "reset", "state": "reset" },
            { "name": "codex.secondary", "class": "week", "used_percent": 20, "reached": false, "resets_at": "2026-12-17T00:00:00.000Z", "window_minutes": 10080,
              "ends_at": "2026-12-17T00:00:00.000Z", "ends_by": "reset", "state": "current" } ] },
        "projects": [ { "project_id": "01a254bc-f780-7001-8001-5eed00000001", "name": "demo", "relations": ["saved"],
          "share": { "limit_percent": 50, "gate": { "state": "under", "percent": 20, "window": "codex.secondary", "resets_at": null }, "basis": "observed", "inferred_end": false } } ] },
      { "account_id": "01a254bc-f780-700d-800d-5eed0000000d", "client": "claude_code", "label": "Personal", "kind": "subscription",
        "is_default": false, "sign_in": "signed_in", "place": "other",
        "reading": { "state": "empty", "source": "claude_usage_command", "read_at": "2026-12-12T07:50:00.000Z" }, "projects": [] },
      { "account_id": "01a254bc-f780-700c-800c-5eed0000000c", "client": "qwen_code", "label": "Qwen", "kind": "subscription",
        "is_default": true, "sign_in": "configured", "place": "other",
        "reading": { "state": "none", "why": "quota_only" }, "projects": [] },
      { "account_id": "01a254bc-f780-700e-800e-5eed0000000e", "client": "antigravity", "label": "Antigravity", "kind": "subscription",
        "is_default": true, "sign_in": "unknown", "place": "other",
        "reading": { "state": "none", "why": "agy_no_windows", "checked_at": "2026-12-12T08:05:00.000Z" }, "projects": [] } ] } } }
```

```json
{ "name": "usage.spend request: a project's models over 7 days, account_id omitted", "ref": "usage.schema.json#/$defs/spend_request",
  "message": { "t": "req", "id": 302, "op": "usage.spend",
    "args": { "period": "7d", "by": "model", "filter": { "project_id": "01a254bc-f780-7001-8001-5eed00000001" } } } }
```

```json
{ "name": "usage.spend request: one account's models over 7 days", "ref": "usage.schema.json#/$defs/spend_request",
  "message": { "t": "req", "id": 303, "op": "usage.spend",
    "args": { "period": "7d", "by": "model", "filter": { "account_id": "01a254bc-f780-700a-800a-5eed0000000a" } } } }
```

```json
{ "name": "usage.spend request: Qwen Code buckets without an account, first five rows", "ref": "usage.schema.json#/$defs/spend_request",
  "message": { "t": "req", "id": 304, "op": "usage.spend",
    "args": { "period": "24h", "by": "model", "filter": { "client": "qwen_code", "account_id": null }, "limit": 5 } } }
```

The response below answers `{"period": "24h", "by": "account", "limit": 2}`. Its two rows use disjoint rates, the third account is summed into `rest`, and the Qwen Code bucket without an account is unallocated and unpriced (3.4 rule 2). Amounts: Work 550,500,000,000 / 10^6 = 550,500; Agy 98,000; the rest 7,800; the total, summed before its one division, 656,300.

```json
{ "name": "usage.spend response by account: disjoint rates, a rest row, an unallocated row", "ref": "usage.schema.json#/$defs/spend_response",
  "message": { "t": "res", "id": 305, "ok": true, "ev": 401, "result": {
    "as_of": "2026-12-12T08:20:00.000Z", "period": "24h", "from": "2026-12-11T09:00:00.000Z", "to": "2026-12-12T09:00:00.000Z", "by": "account",
    "total": { "tokens": { "input_tokens": 21600, "cache_read_tokens": 955000, "cache_write_tokens": 30000, "output_tokens": 16400, "reasoning_tokens": 200 },
      "counted_tokens": 68000, "sessions": 5,
      "equivalent": { "state": "partial", "amount_micros": 656300, "currency": "USD", "unpriced_tokens": 1500, "lower_bound": true } },
    "rows": [
      { "key": { "kind": "account", "id": "01a254bc-f780-700a-800a-5eed0000000a", "label": "Work", "client": "claude_code", "removed": false },
        "tokens": { "input_tokens": 1000, "cache_read_tokens": 900000, "cache_write_tokens": 30000, "output_tokens": 11000, "reasoning_tokens": null },
        "counted_tokens": 42000, "sessions": 2,
        "equivalent": { "state": "priced", "amount_micros": 550500, "currency": "USD", "unpriced_tokens": 0, "lower_bound": true },
        "rate_ids": ["example-claude-model-2026-12-12"],
        "charges": { "state": "unavailable", "reason": "no_supported_read" } },
      { "key": { "kind": "account", "id": "01a254bc-f780-700e-800e-5eed0000000e", "label": "Antigravity", "client": "antigravity", "removed": false },
        "tokens": { "input_tokens": 20000, "cache_read_tokens": 50000, "cache_write_tokens": 0, "output_tokens": 4000, "reasoning_tokens": null },
        "counted_tokens": 24000, "sessions": 1,
        "equivalent": { "state": "priced", "amount_micros": 98000, "currency": "USD", "unpriced_tokens": 0, "lower_bound": false },
        "rate_ids": ["example-gemini-model-2026-12-01"],
        "charges": { "state": "unavailable", "reason": "no_supported_read" } },
      { "key": { "kind": "rest", "rows": 1 },
        "tokens": { "input_tokens": 100, "cache_read_tokens": 5000, "cache_write_tokens": 0, "output_tokens": 400, "reasoning_tokens": null },
        "counted_tokens": 500, "sessions": 1,
        "equivalent": { "state": "priced", "amount_micros": 7800, "currency": "USD", "unpriced_tokens": 0, "lower_bound": true },
        "rate_ids": ["example-claude-model-2026-12-12"] } ],
    "unallocated": [ { "key": { "kind": "no_account", "client": "qwen_code" },
      "tokens": { "input_tokens": 500, "cache_read_tokens": 0, "cache_write_tokens": 0, "output_tokens": 1000, "reasoning_tokens": 200 },
      "counted_tokens": 1500, "sessions": 1,
      "equivalent": { "state": "none", "amount_micros": 0, "currency": "USD", "unpriced_tokens": 1500, "lower_bound": false },
      "rate_ids": [] } ],
    "coverage": { "model_filter_ignored": false, "clients": [
      { "client": "claude_code", "intake": "supported", "launches": 3, "with_usage": 3 },
      { "client": "codex", "intake": "not_built", "launches": 3, "with_usage": 0 },
      { "client": "qwen_code", "intake": "supported", "launches": 2, "with_usage": 1 },
      { "client": "antigravity", "intake": "supported", "launches": 1, "with_usage": 1 } ] },
    "rates": [
      { "id": "example-claude-model-2026-12-12", "client": "claude_code", "model": "example-claude-model", "from": "2026-12-12",
        "currency": "USD", "source": "https://example.invalid/pricing", "read_on": "2026-12-12",
        "evidence": "Example Claude Model: input $3 / MTok, cache write $3.75 / MTok, cache read $0.30 / MTok, output $15 / MTok",
        "lower_bound": true, "note": "higher price above a request size",
        "micros_per_mtok": { "input": 3000000, "cache_write": 3750000, "cache_read": 300000, "output": 15000000 } },
      { "id": "example-gemini-model-2026-12-01", "client": "antigravity", "model": "example-gemini-model", "from": "2026-12-01",
        "currency": "USD", "source": "https://example.invalid/gemini-pricing", "read_on": "2026-12-12", "archive": "https://archive.example.invalid/2026-12-12/gemini-pricing", "archived_on": "2026-12-12",
        "evidence": "Example Gemini Model, from 1 December 2026: input $2.00, cached input $0.20, output $12.00 per 1M tokens",
        "lower_bound": false,
        "micros_per_mtok": { "input": 2000000, "cache_write": 2000000, "cache_read": 200000, "output": 12000000 } } ] } } }
```

```json
{ "name": "usage.models response: an exhaustive role-key breakdown and outcomes unavailable", "ref": "usage.schema.json#/$defs/models_response",
  "message": { "t": "res", "id": 306, "ok": true, "ev": 402, "result": {
    "as_of": "2026-12-12T08:20:00.000Z", "period": "30d", "from": "2026-11-12T09:00:00.000Z", "to": "2026-12-12T09:00:00.000Z",
    "models": [ { "client": "qwen_code", "model": "example-qwen-model", "sessions": 14, "usage_hours": 40, "roles": 3, "projects": 2,
      "tokens": { "input_tokens": 9000, "cache_read_tokens": 5000000, "cache_write_tokens": 0, "output_tokens": 90000, "reasoning_tokens": null },
      "counted_tokens": 99000,
      "equivalent": { "state": "none", "amount_micros": 0, "currency": "USD", "unpriced_tokens": 5099000, "lower_bound": false },
      "rate_ids": [],
      "kinds": [
        { "kind": { "source": "role_key", "key": "dev" }, "sessions": 10, "usage_hours": 30, "roles": 2, "projects": 2,
          "tokens": { "input_tokens": 7000, "cache_read_tokens": 4000000, "cache_write_tokens": 0, "output_tokens": 70000, "reasoning_tokens": null },
          "counted_tokens": 77000,
          "equivalent": { "state": "none", "amount_micros": 0, "currency": "USD", "unpriced_tokens": 4077000, "lower_bound": false },
          "rate_ids": [] },
        { "kind": { "source": "role_key", "key": "review" }, "sessions": 4, "usage_hours": 14, "roles": 1, "projects": 1,
          "tokens": { "input_tokens": 2000, "cache_read_tokens": 1000000, "cache_write_tokens": 0, "output_tokens": 20000, "reasoning_tokens": null },
          "counted_tokens": 22000,
          "equivalent": { "state": "none", "amount_micros": 0, "currency": "USD", "unpriced_tokens": 1022000, "lower_bound": false },
          "rate_ids": [] } ] } ],
    "coverage": { "model_filter_ignored": false, "clients": [ { "client": "qwen_code", "intake": "supported", "launches": 16, "with_usage": 14 } ] },
    "outcomes": { "state": "unavailable", "reason": "no_task_journal" }, "rates": [] } } }
```

The kinds add up: sessions 10 + 4 = 14, tokens and counted tokens to the model's; their hours, 30 + 14 = 44, exceed the model's 40 because four hours hold buckets of both role keys (4.2). The model is a Qwen Code model, so it has no rate entry and is unpriced (3.4 rule 2); two of its sixteen launches recorded no usage (3.6).

`events.valid.json` gains:

```json
{ "name": "usage.changed", "ref": "events.schema.json#/$defs/usage_changed",
  "message": { "t": "evt", "sub": 3, "ev": 403, "name": "usage.changed",
    "data": { "project_id": "01a254bc-f780-7001-8001-5eed00000001", "first_hour": "2026-12-12T07:00:00.000Z", "last_hour": "2026-12-12T08:00:00.000Z",
      "account_ids": ["01a254bc-f780-700a-800a-5eed0000000a"] } } }
```

`usage.invalid.json` (and `events.invalid.json` for the last case), each with its `why`:

| Case | `ref` | Why |
| --- | --- | --- |
| `usage.spend` without `period` | `spend_request` | `period` is required |
| `usage.spend` with `by: "day"` | `spend_request` | not a dimension |
| `usage.spend` with `period: "1h"` | `spend_request` | not a period |
| `usage.spend` with `filter: {}` | `spend_request` | an empty filter says nothing; omit it |
| `usage.spend` with `filter: {"model": "x"}` | `spend_request` | `model` needs `client` |
| `usage.spend` with `limit: 0` | `spend_request` | at least one row |
| `usage.spend` with `limit: 1001` | `spend_request` | at most 1,000 rows |
| `usage.spend` with `op_id` | `spend_request` | a read carries no `op_id` |
| `usage.models` with `filter: {"account_id": ...}` | `models_request` | the models filter takes `project_id` only |
| `usage.limits` with `project_id: "demo"` | `limits_request` | not a UUIDv7 |
| a `fresh` reading with `windows: []` | `limits_response` | a stored reading without windows is `empty` |
| a `none` reading without `why` | `limits_response` | `why` is required |
| a `none` reading with `why: "unreadable"` | `limits_response` | not a reason the store can show (2.2) |
| a window with `class: "month"` | `limits_response` | not a class |
| a window without `ends_by` | `limits_response` | every window says how its end is known |
| a project relation `"role"` | `limits_response` | the relations are `allowed`, `bound`, `saved`, `used` |
| a share without `basis` | `limits_response` | every gate says what its percent rests on |
| an equivalent with `currency: "EUR"` | `spend_response` | USD only |
| an equivalent with `amount_micros: -1` | `spend_response` | not negative |
| a `rest` key without `rows` | `spend_response` | the row count is required |
| a row without `rate_ids` | `spend_response` | every row names its rates |
| a rate with `model_prefix` | `spend_response` | entries name exact model ids only (3.4) |
| a rate with `archive` and no `archived_on` | `spend_response` | a capture carries its date |
| a rate whose `source` is `http://...` | `spend_response` | sources are HTTPS pages |
| a rate without `evidence` | `spend_response` | every entry keeps the page's words |
| coverage with `intake: "recorded"` | `spend_response` | intake is `supported` or `not_built` |
| a model with `active_hours` in place of `usage_hours` | `models_response` | hours with usage are not time worked (4.1) |
| a model kind with `source: "task_kind"` | `models_response` | not before S3 |
| `outcomes` with `state: "read"` | `models_response` | not before S3 |
| `usage.changed` with `hour` in place of `first_hour` and `last_hour` | `events.schema.json#/$defs/usage_changed` | an event covers a range of hours |

### 5.9 Store, configuration and sizes

ADE-783 adds schema 37. An OpenCode generation's saved launch can include `local_model: { engine, model }`. Set it with `LaunchPlan::record_local_model` before persisting the generation when adehq started the engine here or the person explicitly selected a server, including one on their home network. Both names are non-empty strings. The engine is an open name and the model is the exact OpenCode `providerID/modelID`. Missing `local_model` leaves OpenCode's execution location unknown. Client, model name and endpoint provide no inference. The launch integration supplies the field for actual local runs.

Schema 37 adds nullable `usage_buckets.local_engine` and rewrites no rows. OpenCode keeps the model on each response as before. Only a response whose own full model id matches the launch's local model gets the launch engine. It has no account attribution or cost estimate. Responses for other models in that generation follow the previous pricing and grouping. The generation stays part of the bucket key. A null engine means the ledger has no local attribution, including for all pre-37 rows. The raw usage ledger exposes the engine as optional `local_engine` beside the existing `model`.

The reads use the existing `usage_buckets_project_hour` index for a project and scan `usage_buckets` by `hour` for the global view. That scan is bounded by the retention of core-ipc 13.4: a team of ten roles busy twelve hours a day with two models each writes about 240 rows a day, under 100,000 rows in 400 days. A migration adding an index on `hour` would pay off only well above that; it is not part of these cards. These row counts are my estimate, not a measurement.

New `config.toml` key: `usage_event_ms` (10,000), 5.6. `limit_fresh_ms` (accounts 7) also decides `stale` (2.2).

Sizes. Apart from `rows` (at most `limit`, plus `rest`), the results have no array caps of their own: accounts, related projects, unallocated rows, rates, models and kinds list everything in scope, as `account.list` lists every account. The bound is the frame: a result above `max_frame_bytes` (4 MiB, core-ipc 2.4) fails with `response_too_large` (core-ipc 7.3), never with a shortened list. My estimate from the examples: an account of `usage.limits` takes about 2 KB plus about 300 bytes per related project, and a model row about 1 KB plus about 700 bytes per kind. So the limits result fails only beyond about ten thousand account-project relations, and the models result beyond about five thousand kinds. «Расход» and «Модели» narrow with a project or a shorter period; «Лимиты» has nothing narrower. The UI shows «Слишком много данных для одного ответа» with the way to narrow, where there is one.

### 5.10 Rust and the UI wire types

S4-L1 changes, besides the schemas and examples:

- `crates/ade-core/src/wire/usage.rs`: the types above. `UsageSpendFilter.account_id` is `Option<Option<Uuid>>` with `#[serde(default, deserialize_with = "present_nullable", skip_serializing_if = "Option::is_none")]`, as `AdapterSession.bound_at` (`wire/agents.rs`), so omitted, `null` and a UUID decode to three values and encode back unchanged.
- `crates/ade-core/src/wire/requests.rs`: the three request variants and their `REQUEST_SCHEMAS` entries with a new `Feature::Usage`.
- `crates/ade-core/src/wire/decoder.rs`: `usage.schema.json` in the `SCHEMAS` registry, and `decode_with_all` takes the `usage` flag and refuses the three operations without it.
- `crates/ade-core/src/ipc/dispatch.rs`: passes the flag, and the `events.subscribe` check refuses `Topic::Usage` without the feature (5.6). The feature negotiation enables `usage` only with `accounts` and `agents`.
- `crates/ade-core/src/events/mod.rs`: `Topic::Usage` among the project-scoped topics; the event and its coalescing (5.6). `supervisor/views.rs` adds no snapshot key.
- `crates/ade-core/tests/conformance.rs`: the round-trip arms and the case counts.
- `ui/src/ipc/generate-wire.mjs`: `"usage"` in both family lists, the one it loads schemas from and the one it takes operations from. Adding the family file and rerunning the generator without that edit leaves the three operations out of `ui/src/ipc/wire.generated.ts`. Then the regenerated file.

### 5.11 The rate table file

`crates/ade-core/src/usage/rates.json`, compiled into the core with `include_str!`. It is product data, read once at start:

```json
{
  "version": 1,
  "rates": [ <UsageRate>, ... ]
}
```

Who owns what. S4-L1 creates the file as `{"version": 1, "rates": []}`, the loader, and the check `usage::rates::check(&RateFile) -> Result<(), Vec<RateError>>`. The loader and the unit test over the shipped file both call that check. The file is a compile-time input, so it exists from S4-L1 on and every later branch builds. S4-L2 changes only the file's entries and is checked by S4-L1's test.

Each entry is a `UsageRate` of 5.7. Rules of the check:

1. Uniqueness: `id` is unique, and no two entries of one client have the same `model` and the same `from`. Every entry names one exact model id; there are no prefixes (3.4).
2. Every price is a whole number of micro-USD per million tokens.
3. `from` is the date the prices apply from, and it is one of three, first that applies: the effective date the page states for these prices, quoted in `evidence`; else `archived_on`, when `archive` is the earliest existing capture that shows these prices for this id (it may be before `read_on`); else `read_on`. The check skips dates introduced by end markers such as "through", "until" or "ending". A stated effective date still takes precedence when the excerpt also contains an end date. `read_on` is not after the card's date. Usage before an entry's `from` is not priced by it.
4. `evidence` holds the page's own words for the prices of this exact id (or the ones it states), with the id or the name the page uses for it, and, when the page gives one, the date they apply from, so a reviewer can check the entry after the page changes. When the pricing page names the model without its exact id, `id_source` cites the maker's page that gives the id for that name. A historical capture has one representation: `archive`, the URL of an existing archived copy of `source`, with `archived_on`, the date it was captured, before or after `read_on`; the two come together. Asking an archive service to capture a page is a request to an outside service and needs the lead's word.
5. `cache_write` is the maker's price for writing to the prompt cache; a maker that charges cache writes as ordinary input gets the input price. Reasoning is inside output (adapters 7) and has no field.
6. `lower_bound` is true when the maker charges some requests of that model more than the entry's prices for a reason a bucket does not keep (a larger single request, a longer cache lifetime, a priority tier); the entry holds the lowest price, and `note` names the reason in a few words.
7. The pricing rules of 3.4 hold: full model ids only, no entry for a name the client resolves itself, none for `qwen_code`, none without a public per-token price.

A loader that finds the file invalid at run time (a build that skipped the test) traces `usage.rates_invalid` and prices nothing; every equivalent is then `none`. The table changes with releases.

## 6. UI

### 6.1 Where the views live

- Rail «Лимиты» (`section=limits`): the global view of section 2.
- Rail «Ресурсы» (`section=resources`): a switch of three parts, «Расход», «Рейтинг моделей» and «Нагрузка» (`view=spend|models|load`, default `spend`). The Spend breakdown names its grouping explicitly («По проектам», «По аккаунтам», «По моделям», «По ролям»). «Нагрузка» is the machine load card and its breakdown that the overview already shows (the `machine` topic, core-ipc 7.1, 7.3); it adds no wire.
- Address parameters beside `section`, so a reload and the back gesture keep the view: `scope=<project id>` (a project's scope, from the overview's links), `period=24h|7d|30d` (default `7d`, or `YYYY-MM` for Spend), `by=project|account|matrix|model|task-kind|role` (default `project`, or `role` within a scope, or `model` within the scope of a single-agent project). The open row's detail stays in the current view state. Back closes the section as for other sections.
- Project overview: the existing cards read the new operations (6.4). Their links open the rail sections with the project's `scope`.

The demo source keeps working: the stand and the developer's demo data get matching demo data for the three operations, and the worst case set (6.6).

### 6.2 «Лимиты»

At 390 px, initial state: the title and «обновлено HH:MM» (`as_of`); then at most five account rows in the order of 2.4, without group headers; then «Ещё N аккаунтов» when more exist. A row is one line: the client's mark, the label (ellipsis, full label in `title`), the headline window as a bar with its percent or the text of 2.3, then «сброс HH:MM», «сброс не позже HH:MM» or the reason of 2.2 in muted text, after the models that share the window where it is not all of them («Gemini · сброс HH:MM»), and the renewal status from 2.6 when applicable. With a `scope`: at most five of the project's accounts (`place` not `other`), «Ещё N аккаунтов проекта» when it has more, then one row «Другие аккаунты · N».

Taps: a row opens in place, one at a time: every window with its class name, bar, percent and end; «Источник: …» and «Прочитано HH:MM»; «Прочитаны не все лимиты» for a reading marked `incomplete`; the ceiling and the related projects with their relations and shares (2.5), at most five and «Ещё N»; the pace near the limit with its switch (2.8); the limits note; «Обновить». «Ещё N аккаунтов» and «Другие аккаунты · N» open the rest of the list in place.

A window's detail shows a forecast verdict in plain language. A risk verdict names the local exhaustion and reset times. The smaller line gives the pace and sample duration, with a separate wording for a flat rate. A variable pace note is visible, as is the boundary reason for `not_enough_data` when the core supplies one. Other uncertainty and boundary notes are in the tooltip and accessible text. A window without a reported percent shows one line explaining that. The overview retains the reset countdown except for `runs_out_before_reset`, which uses the line to say when the window runs out in local time. Its tooltip and accessible text give the full forecast and reset.

At 1440 px: a table with Аккаунт (with the client's mark), 5 ч, Неделя, Другие лимиты (the most used `other` window), Прочитано, Проекты (names, at most three and «ещё N»), in the order of 2.4. The global view's order is by client already, so there the rows are grouped under each client's mark and name. With a scope they are not grouped: the project's allowed list may alternate clients, and its configured order stays as 2.4 gives it, the project's accounts first. All accounts are shown. The detail opens under its row across the table.

The project overview's «Лимиты проекта» card reads `usage.limits` with the project. For a managed plan (`account.plan.get`), it shows the primary and overflow accounts, plus any account the project's agents currently use outside the plan («Не из аккаунтов проекта»). For a legacy project with preferred accounts, it shows those accounts (`place: allowed`), accounts saved by its roles, and any accounts in use. Without preferences it shows the available accounts. «Аккаунты проекта» opens the settings block. After a successful limits answer for a legacy project without preferences, the card says that a new agent uses the default account and marks each program's default. The settings block behind the link explains that a role with no saved selection uses its program's default account and can choose another at startup.

When the core supports account plans and the first plan answer is pending or refused, the card shows only confirmed working accounts and the settings link. After half a second without an answer it shows «Читаем аккаунты проекта…». A refusal before the first answer shows «Не удалось прочитать аккаунты проекта.». Once a plan is known, it stays visible during subsequent reads and when returning to the tab. If the connection drops, the card keeps the last rows for that project until it has data again. If no primary or overflow account is still registered, the card explains that the project's agents have no available account and points to «Аккаунты проекта».

An account is in use when the project relation contains `bound` (2.4), including during start, at a limit or while waiting for the owner, or a live hand tab names its `hand_session.account_id`. The row names the agents from the roster whose current terminal generation uses the account. All accounts in use are visible under «Работают сейчас». If none is in use, the first three rows are visible without a group heading. When working accounts exist, the expanded idle group is headed «Другие аккаунты». «Показать все (N)», where N is the total number of accounts in the card, expands the remaining accounts. Each group opens nearest a stop first and retains that order during refresh. Accounts that require sign-in stand at the end of the idle group with the reason in words and no ring. New accounts go to the end of their group, nearest a stop first among accounts added together. Accounts without a usable directory at their configured path are excluded.

Each row shows the account's remaining allowance and reset for the reported five-hour and weekly windows, or the headline window if neither class is reported. A `stale` reading keeps its numbers while it renews by 2.6. A pending read displays its status only if there are no numbers. The view distinguishes a working Claude agent from a failed renewal. A missing reading or unavailable percentage shows the reason from 2.2 or 2.3. «Все лимиты» opens the rail section with the project's scope, where window percentages display the allowance used.

The row shows the project's recorded share for the gate's selected window only when the project's `share.attributed_percent` is present. The optional field equals the gate percent when the window has positive weighted usage in the ledger, including a zero share for a project if the recorded usage belongs to other projects. It is omitted for an account ceiling and when the gate uses the whole account reading as a fallback. An idle account without a `used` relation shows «Проект не работал на нём за последние 30 дней». If the idle group has two or more accounts and none has a `used` relation, the card says «Проект не работал на этих аккаунтах за последние 30 дней» once above its rows. A working account without recorded usage only shows its working status. «Сейчас в проектах» on «Обзор» continues to name its first account in pressure order, with the displayed renewal status from 2.6.

### 6.3 «Ресурсы»: «Расход» and «Модели»

«Расход» at 390 px, initial state:

1. the period switch «24 ч | 7 д | 30 д | Месяц» and a dropdown styled like the period pills when «Месяц» is active. The month choices come from the core. The retention boundary and first and last recorded hours display in the viewer's local time next to the breakdown switch;
2. the total line, «68 тыс. токенов · не меньше $0,66 по ценам API» (the equivalent in the forms of 6.5), with «без чтения кэша» under it; a tap opens the four token kinds, the cache-read note and the footnote;
3. the breakdown switch «Проекты | Аккаунты | Матрица | Модели | Виды задач | Роли» (no «Проекты» or «Матрица» within a scope);
4. five rows, requested with `limit: 5`, and the `rest` row as «Остальные · N»; tapping it repeats the request with `limit: 1000` and shows every row in place;
5. one line «Без привязки · N токенов» when unallocated rows exist, which opens them;
6. one line «Не записано: N запусков» when a launch in scope has no usage, which opens the coverage lines of 3.6.

A row is its label (removed ones with «удалён»), `counted_tokens` and the equivalent. Tap opens in place: the four token kinds, «Сессий с расходом: N», the equivalent with the site and date of each entry in the row's `rate_ids`, on account rows the charges line, and the breakdown of 3.2 (one more request with `limit: 5`) with its own «Остальные». A `rest` row past 1,000 rows says «Сузьте период или выберите проект» and does not open.

At 1440 px: a table with Имя, Токены (counted), Вход, Запись в кэш, Чтение кэша, Выход, ≈ по ценам API, Сессии; asked with `limit: 1000`; unallocated rows and coverage lines under the table, open; the detail under its row.

«Модели» at 390 px, initial state: the period switch; the no-rating line of 4.3 as one line, a tap opening its full text; five models, each the name (code font, `translate="no"`, ellipsis), the client's mark, «14 сессий», `counted_tokens` and the equivalent; «Ещё N моделей» when more exist; the coverage line as in «Расход». No rank numbers. Tap opens a model: «Сессий с расходом: 14», «Часов с расходом: 40» with «часы, в которые записан хоть один запрос; это не время работы», roles, projects, tokens, the equivalent with its rates, and «По ролям»: every role key with the same measures, five and «Ещё N».

At 1440 px: a table with Модель, Клиент, Сессии, Часы с расходом, Роли, Проекты, Токены, ≈ по ценам API; all models; the kinds under the row.

### 6.4 Project overview cards

- «Расход» (`SpendCard`, a one-line block of the overview): summary «7 д: 2,4 млн токенов · ≈ $38 по ценам API», with the full equivalent in the forms of 6.5. The compact summary shows a partial price as «от {сумма} API». Open: the four kinds and the top three models. «Весь расход» opens «Ресурсы» with the scope. The demo «share of a budget» goes: no budget exists.
- «Модели» (`ModelsCard`): summary of the first three models by sessions; open: the models with sessions and tokens, no rank numbers, and the no-rating line; «Все модели» opens «Ресурсы», «Модели», with the scope.
- Both read their operation with `filter.project_id` and `period: "7d"`, «Расход» with `limit: 3`, and ask again as 3.8 says.

### 6.5 Strings

In `ui/src/i18n/ru.ts`, with their English pairs in `en.ts`. The Russian texts that carry the rules of this contract:

| Where | Text |
| --- | --- |
| renewal `failed` | «Не удаётся узнать лимит с {время}» and the available reason or action |
| renewal `working` | «Не спрашиваем, пока агент работает» |
| reading `empty` | «Проверка {время} через {источник}: лимиты не получены»; detail «adehq не хранит, почему: чтение не удалось, ответ вне допустимых пределов или в нём не было лимитов» |
| `none`, `signed_out` | «Аккаунт не вошёл: лимиты появятся после входа» |
| `none`, `quota_only` | «Qwen Code сообщает лимит, только когда квота исчерпана» |
| `none`, `probe_blocked` | «Проверка приостановлена. Запустите сессию или обновите Claude Code.» |
| `none`, `probe_not_eligible` | «Без запущенной сессии лимитов нет. Запустите сессию.» |
| `none`, `claude_platform_unsupported` | «В Windows adehq пока не может прочитать лимиты Claude Code без сессии. Для чтения без сессии используйте adehq на Linux или macOS.» |
| `none`, `claude_client_missing` | «Установите Claude Code и нажмите «Обновить».» |
| `none`, `claude_version_unsupported` | «Обновите Claude Code до 2.1.318 или новее.» |
| `none`, `claude_auth_unverified` | «Войдите снова в этот аккаунт в Claude Code и нажмите «Обновить».» |
| `none`, `claude_plan_unsupported` | «Claude Code не показывает лимиты для этого тарифа. Менять тариф не нужно.» |
| `none`, `claude_output_unrecognised` | «Claude Code вернул лимиты в неизвестном формате. Обновите adehq или Claude Code и нажмите «Обновить».» |
| `none`, `claude_probe_failed` | «Не удалось прочитать лимиты Claude Code. Подождите и нажмите «Обновить».» |
| `none`, `claude_no_answer` | no new data, Claude Code has not answered yet: `why.claude_no_answer` in the interface's texts |
| `fresh` or `stale` with `no_new_data` | Keep the last numbers. The delayed failure line names the day when its time is not today. |
| `none`, `claude_model_call` | «Проверка остановлена после попытки вызова модели. Запустите сессию на этом аккаунте или обновите Claude Code.» |
| `none`, `claude_capture_incomplete` | «Claude Code вернул неполный ответ. Запустите сессию на этом аккаунте или обновите Claude Code.» |
| `empty`, `codex_no_windows` | «Codex не вернул данные о лимитах. Проверьте вход в Codex и нажмите «Обновить».» |
| `none`, `agy_no_windows` | «Лимитов нет. Проверьте установку agy и вход. Нажмите «Обновить».»; detail «Проверка {время} через agy usage: лимиты не получены» and «клиент не найден или устарел, папка аккаунта не подходит, запуск не удался или отчёт неполный; adehq не различает эти случаи» |
| `none`, `no_reading` | «Ожидается первое чтение лимитов». For an OpenCode account, of any kind: «Лимиты появятся после запуска агента» |
| `none`, `opencode_no_windows` | «OpenCode не сообщает лимиты этого аккаунта.», then «Так бывает, если оплата идёт с баланса, модель бесплатная или вход выполнен у другого провайдера.» A table's cell and the opened row have both, a phone's row and the project's card the first |
| `none`, `qwen_console_closed` | «Окно Qwen закрыто» |
| `none`, `qwen_console_loading` | «Загружается окно Qwen» |
| `none`, `qwen_console_sign_in` | «Войдите в Qwen» |
| `none`, `qwen_console_unavailable` | «Лимит Qwen не прочитан» |
| completeness `incomplete` | «Прочитаны не все лимиты» |
| window `reset` | «лимит сброшен в {время}, новых данных нет» |
| window `ended` | «лимит сброшен не позже {время}, новых данных нет» |
| window `reached` | «исчерпан» |
| reached without a percent | «Квота исчерпана», and with no reset time «время сброса неизвестно» |
| window without a percent | «процент не сообщается» |
| reading in progress | «читаю…» |
| limits note | «Лимит считает всё, что потратил аккаунт, в том числе вне adehq.» |
| ceiling, `observed` | «Потолок adehq {N}%: сейчас {M}%» |
| share, `observed` or `reached` | «Предел проекта {N}%: засчитано {M}%», with the gate `at` «Предел проекта {N}% исчерпан: засчитано {M}%»; without a limit no text |
| shares, one line when a project has a limit | «Расход аккаунта делится между проектами по записям adehq. Если за этот период записей нет, каждому проекту засчитан весь расход.» |
| ceiling, `reached` | «Потолок adehq {N}%: лимит исчерпан» |
| `no_current_window` | ceiling «лимиты сброшены, новых данных нет»; share «лимит сброшен, новых данных нет» |
| `zero_limit` | «Потолок adehq 0%: роли на этом аккаунте не запускаются»; «Предел проекта 0%: роли проекта на этом аккаунте не запускаются» |
| gate `at` with a reset | «до {время}»; with `inferred_end` «сброс не позже {время}»; with `resets_at` null no time |
| Qwen Code quota | ceiling «Потолок adehq {N}%: квота исчерпана, время сброса неизвестно»; share «расход проекта не посчитать: у квоты Qwen Code неизвестно начало периода» |
| gate `unknown` | «нет данных» |
| relations | `allowed` «в списке проекта», `bound` «работает сейчас», `saved` «сохранён у роли», `used` «расход за 30 д» |
| folded accounts | «Ещё {N} аккаунтов», «Ещё {N} аккаунтов проекта», «Другие аккаунты · {N}» |
| window classes | «5 ч», «Неделя»; `quota` «Квота», `spend_limit` «Лимит расходов», `month` «Месяц»; any other known length in words («30 дней»), OpenCode's names as the core writes them, else «Другой лимит», numbered when an account has several: «Другой лимит 1» |
| windows of one length | the model or the model group in brackets; else «(общий лимит)» for the client's main limit and «(отдельный лимит)» for another, numbered when there are several. The client's inner name of a window (`seven_day`) is never shown |
| sources | «строка состояния Claude Code», «команда /usage Claude Code», «Codex», «agy usage», «ошибка квоты Qwen Code» |
| counted tokens | «{N} токенов» and, in the detail, «Без чтения кэша: это повторное чтение уже отправленного контекста.» |
| sessions | «{N} сессий» in a row, «Сессий с расходом: {N}» in a detail |
| hours with usage | «Часов с расходом: {N}» and «часы, в которые записан хоть один запрос; это не время работы» |
| equivalent `priced` | «≈ {сумма}» in Spend rows, «≈ {сумма} по ценам API» when shown on its own |
| equivalent `partial` | «не меньше {сумма}, без цены {доля}% токенов» in the Spend table, «от {сумма}» in phone Spend rows and the matrix. Standalone prices add «по ценам API». {доля} is `unpriced_tokens` over all four token kinds, with or without `lower_bound` |
| equivalent `none` | «нет цены»; detail «Цена есть только у моделей с одной публичной ценой у создателя модели» |
| `priced` with `lower_bound` | «от {сумма}» in Spend rows, «от {сумма} по ценам API» when shown on its own |
| rate | «цены API: {сайт}, с {дата}» |
| charges | «Списания: провайдер не даёт adehq их читать» |
| unallocated | «Без привязки · {N} токенов»; «{клиент}: без аккаунта»; «{клиент}: модель неизвестна» |
| rest | «Остальные · {N}»; past 1,000 rows «Сузьте период или выберите проект» |
| coverage | «Не записано: {N} запусков»; `not_built` «{клиент}: adehq пока не записывает расход ({N} запусков)»; `supported` «{клиент}: {N} из {M} запусков без записанного расхода» with «Расход не записан, если запуск не потратил токены или adehq не смог прочитать данные о расходе.» |
| model filter | «запуски без учёта модели» |
| too large | «Слишком много данных для одного ответа»; with a way to narrow «выберите проект или период короче» |
| footnote | «Считаются только сессии ролей adehq. Цена по API не счёт: подписка оплачивается отдельно.» |
| no rating | «Рейтинга пока нет: adehq ещё не ведёт задачи и не знает, какие из них закрыла модель.» |
| kinds | «По ролям» |
| unknown model | «Модель неизвестна» |

Numbers, money, times and plurals go through the existing formatters (`ui/src/i18n/formatters.ts`): money with two decimals, and «< $0,01» below one cent.

### 6.6 Demo and worst case

Demo data for the stand: accounts of the four clients in every reading state and `why` of 2.2, a stale reading with a reset window, a window `ended` by its length, a Qwen quota window without a percent, shares with each `basis`, a project with `allowed`, `bound`, `saved` and `used` accounts and two others; spend with each equivalent state, rows with different rates, a `rest` row, an unallocated row and coverage with Codex `not_built` and a supported client with launches without usage; models with two kinds each. The worst case set: 64 accounts, labels of 80 characters, model ids of 200 characters, 1,001 rows (so 1,000 rows and `rest` with `rows: 1`), token counts up to 10^12, every reading `none`, 40 models with 12 kinds each, and a project with no accounts. The under-cap set: 40 rows, every one reachable from the initial five.

### 6.7 The phone budget

Each view's initial state at 390 × 844 fits the screen: with the worst case set, the section's scrolling element needs no vertical scroll (its scroll height is at most its client height). That holds because the initial state draws at most the rows 6.2 and 6.3 list: five accounts and two folded rows in «Лимиты»; five rows, the rest row and two folded lines in «Расход»; five models and two lines in «Модели». Everything else is one tap away, and after a tap the list may scroll.

## 7. Cards

Sizes are my estimate of the change, tests included. Every card adds tests, fixtures or browser specs, which are protected paths (AGENTS.md), so each card's task names the test files, fixtures and `ui/e2e/` specs it changes. Order: S4-L1 first. S4-L2 researches prices at once, opens its branch from `main` after S4-L1 merges (it needs the file and the check of 5.11), and is checked by S4-L1's test. S4-L3 starts on demo data in parallel and switches to the core when S4-L1 merges. They replace the limits, spend and models parts of the build plan's S4 cards "usage/limits ledger" and "overview and global pages"; the ledger itself is S2-6's, merged, and «Ждёт вас» and «Команды» are not in these cards.

| # | Card | Size | Needs | Acceptance |
| --- | --- | --- | --- | --- |
| S4-L1 | Core: feature `usage` (5.1) with `usage.limits`, `usage.spend`, `usage.models` and `usage.changed` (5.2 to 5.6); the schema additions, `usage.schema.json`, the event, `AccountLimitSource`, the conformance cases of 5.8 with their counts, and every change of 5.10; reading state, `why`, completeness, windows, headline, relations, order, shares with `basis` and `next_change_at` (2.2 to 2.5, 2.7); periods, rows, filters, `limit`, `rest`, unallocated, equivalents, `rate_ids` and coverage (3.1 to 3.6); models and kinds (4.1 to 4.3); `rates.json` with no entries, the loader with its run-time fallback and the check of 5.11 with its test over the shipped file, the rules tested on a test table; `usage_event_ms`. | 1,400-1,800 | this contract; S10-e, S10-f, S2-6 (merged) | Wire: every valid case of 5.8 validates and round-trips through `RequestDecoder` and the typed encoder, and every invalid case is rejected; `account_id` omitted, `null` and a UUID giving three distinct values; the three operations are generated in `wire.generated.ts`; without `usage` they are `unknown_op` and `events.subscribe` with `usage` fails with the topic's pointer; `usage` is not enabled without `accounts` and `agents`; a subscription with `snapshot: true` and `["accounts", "usage"]` gets `accounts` and no usage key; a result above the frame limit gives `response_too_large`, never a shorter list. Readings, driven through the real readers with the vendor doubles the merged fixtures have (the fake app-server, status-line reports and fake vendor programs of `crates/ade-core/tests/fixtures/`): a failed Codex read and a Codex reply of 33 valid windows each give `empty`; a status line whose `rate_limits` hold no window object gives `empty`; a Claude window dropped by `claude_windows` gives `incomplete`, and the same with a reached window gives `unknown`; a failed `agy usage` run and a missing client each give `agy_no_windows` with its `checked_at`; a Qwen quota error gives the text-only exhausted window and stays `fresh`. A reader with no double in the merged fixtures is seeded instead, and the card's report names it. Seeded: every `why` in its precedence, `probe_blocked` and `probe_not_eligible` with and without a live session, `fresh` at exactly `read_at + limit_fresh_ms` with `next_change_at` 1 ms later and `stale` then, a window `reset` at its `resets_at` and `ended` at `read_at` plus its length, each class including a `seven_day_scoped.1` without minutes, the headline with a reached window without a percent and a tie. Relations: each of `allowed`, `bound`, `saved`, `used` alone and all four together; a removed role's saved account and an `exited` tab do not count; `place` precedence and the order of 2.4 with ties settled by id; a `used` flag lapsing at its `next_change_at` both alone and beside `allowed`. Shares: a null limit gives `none` with the share; limit 0 gives `zero_limit`; a reached window with a percent gives `reached`; all windows reset gives `no_current_window`; an `at` gate on a window with `window_minutes` and no `resets_at` gives `inferred_end` with a non-null gate `resets_at`, and an `at` gate whose `resets_at` is null never does. Qwen Code on its own: with a quota error stored, the ceiling is `at` with basis `reached`, `resets_at` null and `inferred_end` false, and the share is `unknown` with a positive limit and `none` without a percent with a null limit, basis `unknown` in both; without one, both gates are those of an account without a reading. Parity: for each pair in a seed whose window ends and resets are all at least an hour from the test clock, `ceiling.gate` equals `Account.ceiling` from `account.list` and `share.gate` equals the `shares` entry of `account.project.get`, read with no store write between the calls. Spend over a seeded ledger of several projects, accounts, models and roles: totals and rows equal a hand count; a bucket at `from` counts and one at `to` does not; `account_id: null` and `model: ""` select the unallocated buckets; removed rows carry `removed`; `limit: 2` over five rows gives two rows and `rest` with `rows: 3`; 1,001 rows give 1,000 and `rest`; equivalents exact to the micro-unit on the test table, including `partial`, `lower_bound`, an entry starting the day after a bucket, the latest of two entries in force for one id, an id with no entry of its own left unpriced beside a priced id that shares its prefix, and two rows with disjoint `rate_ids`. Coverage: a Codex launch with no bucket gives `not_built` with `launches` 1 and `with_usage` 0; a supported client with two launches, one without buckets, gives 2 and 1; a launch across `from` counts; `client`, `project_id`, `role_id` and `account_id: null` narrow the launches; a `model` filter sets `model_filter_ignored`. Models: sessions, hours with usage, roles, projects and kinds of a seeded ledger; the kinds' tokens add up to the model's; a session under two role keys counts in both kinds; the unknown model last. Events, with each batch seeded on its own bucket hour and account id and every payload asserted: batches at t0 and t0 + 3 s give exactly two events, one at t0 with the first batch's hour and account only, and one at t0 + `usage_event_ms` with the second's only; batches held at t0 + 3 s and t0 + 6 s give one event at t0 + `usage_event_ms` whose `first_hour`, `last_hour` and `account_ids` are their union; a batch at t0 + 12 s after an event at t0 + `usage_event_ms` gives one at t0 + 2 × `usage_event_ms`; a subscription with another `project_id` receives none and one without receives all. The check of 5.11 refuses two entries with the same `model` and `from`, an entry with `model_prefix`, and `archive` without `archived_on`, and passes on the shipped file. An id never stored gives `not_found`. |
| S4-L2 | Rate table data: the entries of `crates/ade-core/src/usage/rates.json` for the model ids in ADE's recorded fixtures and the current default and listed models of Claude Code, Codex and Antigravity, each from the maker's pricing page read on the card's date, one entry per exact id with evidence for that id, with `source`, `read_on`, `from`, `evidence`, `id_source` where needed, `archive` and `archived_on` where an existing capture exists, `lower_bound` and `note` by 5.11. No `qwen_code` entries (3.4 rule 2). | 100-300 | S4-L1 merged (the file and its check); research can start before | S4-L1's test passes on the filled file. For each entry the reviewer confirms the exact id, the amounts and `from` against `evidence`, `id_source` and the `archive` capture when there is one, else the live page during the review: a stated effective date appears in `evidence`, an `archived_on` before `read_on` shows the same prices for the same id, and otherwise `from` equals `read_on`. An entry the reviewer cannot confirm is fixed or removed before merge. The card's report lists the models it left without an entry and why (an alias, no public per-token price, an unknown provider, a price the bucket cannot apply). |
| S4-L3 | UI: the rail «Лимиты» and «Ресурсы» with «Расход», «Модели» and «Нагрузка» (6.1 to 6.3), the overview's «Лимиты проекта», «Расход» and «Модели» on the new operations (6.2, 6.4), the reads on open and the updates (2.6, 2.7, 3.8), the address parameters, demo and worst-case data (6.6), the strings of 6.5 in `ru.ts` and `en.ts`; screens designed in code. | 1,200-1,500 | S4-L1 (demo data first) | Screenshots at 390 × 844 and 1440 × 900 in Chromium and WebKit of: «Лимиты» global and with a scope, a row open, every reading state and `why` of 2.2, each window text of 2.3 and each share `basis`; «Расход» by each dimension with a row open, the `rest` row, the unallocated group, each equivalent form and both coverage lines; «Модели» with the no-rating line and a model open; the three overview cards. Phone budget (6.7): at 390 × 844 with the worst case set, each view's initial state needs no vertical scroll in its scrolling element; the spec then taps «Ещё N аккаунтов», «Другие аккаунты», «Остальные», «Без привязки», the coverage line, «Ещё N моделей» and a model's «Ещё N», and counts the entries rendered: 64 accounts, every unallocated row, every model and kind; for the under-cap set all 40 rows after «Остальные · 35»; for the 1,001-row set 1,000 rows and a `rest` row with `rows: 1` that shows «Сузьте период или выберите проект» and does not open. Nothing passes by being hidden, and no row is promised that the wire does not return (no pagination). At 1440 px no text overflows its cell. A browser spec on the sandbox project's core opens each view, switches period and dimension, opens a row and sees the breakdown request, reloads and finds the same section, part, period, dimension and scope, and sees «Лимиты» ask `account.read_limits` once for a `no_reading` account and not for a `quota_only` one. No view shows a number where the wire has none: a `none` or `empty` reading draws no bar, a reached window without a percent draws no bar, a `no_current_window` share draws no percent, an equivalent `none` draws «нет цены», models draw no rank numbers. Keyboard reachable with visible focus. |

## 8. Risks and open items

| # | Risk | What happens and what ADE does |
| --- | --- | --- |
| R1 | A maker changes a list price. | Equivalents keep using the entry in force at each bucket's hour; a release adds a new entry with its own `from`. Between the change and the release the view shows the older price with its date. |
| R2 | A client starts reporting a new model id, such as a dated snapshot. | Its buckets are unpriced until a release adds an entry for that exact id with its own evidence; no prefix entry covers snapshots of one family. The row says «нет цены», never a neighbour's price. |
| R3 | Prices that depend on request size, cache lifetime or tier. | The bucket does not keep them, so the entry holds the lowest price and the equivalent says «от» (3.4). |
| R4 | A Codex launch has no recorded usage. | «Расход» and «Модели» show Codex as `supported` and include the launch in the count without recorded usage. A new rollout can be absent until the first turn. A known rollout that becomes unreadable is reported on the role. |
| R5 | The limit percent and ADE's spend disagree, because the percent includes use outside ADE. | Both views say what they count (6.5); neither is adjusted to the other. |
| R6 | A phone list grows long with many accounts, rows or models. | The initial state draws five rows per list and folds the rest (6.7); S4-L3's spec taps every fold and counts the entries. |
| R7 | The adapters' session formats change (adapters R1). | Usage stops being recorded for that client; its launches show as without usage in coverage (3.6), and the role shows `usage_unreadable` (adapters 7 rule 7). |
| R8 | A bucket's model or hour came from a fallback (3.4). | The equivalent prices what the bucket holds; an alias stays unpriced. The view cannot tell the fallback apart (O-6). |
| R9 | A reading's completeness or a vendor failure's exact cause may be unknown. | The view shows the available reason (2.2), never a guess (O-6). |

| # | Open item | Recommendation |
| --- | --- | --- |
| O-1 | Specified in accounts 4.6. | Spending caps will use the upper price and reservations for active lines. Automatic moves never land on paid accounts. |
| O-2 | How rate updates reach installed copies between releases. | With releases for now; the separate update channel for built-in content in `docs/product.md` can carry the file later. |
| O-3 | Side-by-side month comparison in «Расход». | ADE-212 adds selection of one calendar month at a time (3.1). |
| O-4 | The owner's own rates for a negotiated API price. | Not in these cards; an owner file beside `config.toml` with the same entry shape is a small addition if asked. |
| O-5 | The decision log of ADE's own model pick in «Модели». | A later card adds it as another part of the view; nothing here blocks it. The pick itself needs separate inputs, not these views' text: the reading's source, window amounts and reset evidence, the verdict at move time and its freshness, the ceiling and share gates, the allowed order, the saved and bound account, metering and the departure fence. Prices and coverage can inform a later policy but never prove room or a charge. |
| O-6 | Evidence the store does not keep: the reader's completeness flag (2.2), why a read gave nothing (2.2), a fallback mark on a bucket's model or hour (3.4), why a launch has no usage (3.6). | Each needs a reader or adapter change and a migration. Not in these cards; a later card adds the one a view needs, and the view then shows it in place of `unknown`. |

## 9. Sources read on 2026-12-12

All on main as of 2026-12-12. No maker's page was read for this contract: its vendor facts come from accounts.md and adapters.md, which cite them, and from the build plan; card S4-L2 reads the makers' pricing pages.

- ADE contracts: `docs/contracts/accounts.md` 1.3, 1.4, 1.5, 1.7, 3.1, 3.4, 4.1 to 4.5, 5.4, 6.1 to 6.4, 7, 8, 9 (A1, A3, A6); `docs/contracts/adapters.md` 7, 8, 11 (S2-5, S2-6); `docs/contracts/core-ipc.md` 2.6, 2.7, 2.10, 4.1, 6.1, 6.6, 7.1 to 7.4, 13 to 16; `docs/contracts/handover.md` 6 (the card form); `docs/contracts/projects.md` 1, 11, 12 (the price that waits for S4).
- Schemas: `contracts/core-ipc/common.schema.json` (`AccountLimitReading`, `AccountLimitWindow`, `AccountLimitGate`, `AccountProjectShare`, `AccountSpendCap`, `AdapterTokens`, `AdapterUsageBucket`, `AdapterRole`, `Terminal`, `Topic`, `account_list_result`, `account_project_get_result`), `agents.schema.json`, `events.schema.json`, `session.schema.json` (`subscribe_args`, `subscribe_result`).
- Core: `crates/ade-core/src/store/schema*.sql` (version 8), `store/usage.rs`, `store/claude.rs` (the usage batch writer), `store/accounts.rs` (`save_account_limits`, `has_live_claude_account`, `account_usage_weights`), `accounts/limits.rs` (the reader per client, `Policy::reading`, `claude_windows`, the Qwen quota window), `accounts/claude_usage.rs` (`eligible`, `read_limits`), `accounts/sign_in.rs` (`agy_probe`), `accounts/gate.rs` (`windows`, `ceiling`, `share`, `project_shares`), `wire/accounts.rs` (`verdict_at`), `wire/mod.rs` and `wire/agents.rs` (`present_nullable`), `wire/decoder.rs`, `ipc/dispatch.rs`, `events/mod.rs`, `supervisor/views.rs`, `agents/qwen.rs` (usage intake), `crates/ade-core/tests/fixtures/claude/limit_gates.rs` (the fake platform's reader doubles).
- UI: `ui/src/shell/section-list.ts`, `SectionPage.tsx`, `ui/src/overview/LimitsCard.tsx`, `SpendCard.tsx`, `ModelsCard.tsx`, `overview-source.ts`, `team-view.ts`, `ui/src/core/SingleAgent.tsx`, `ui/src/i18n/ru.ts` (the overview and shell strings), `ui/src/ipc/generate-wire.mjs`.
- `docs/product.md`: "The project", "The rail", and item 8 of the full list.
- The build plan (task ADE-1b): "Limits, spend and model data" with its S4 view and client tables, and the S4 row of "Stages and gates"; the plan for ADE's own model pick, which orders these views first.

## 10. Project by account and recorded budgets (ADE-212)

In Spend, the global Projects breakdown can switch to a matrix for the same
period and filters. The matrix shows counted tokens and the API list-price
equivalent. Projects have subtotals, accounts have column totals, and the
period total includes every matching bucket. Usage without an account gets
one column per client. A missing cell means no matching recorded bucket.
Unpriced cells say «нет цены». Partially priced cells and prices based on a lower bound both use «от». The matrix can sort projects by name, total
or an account column, and group columns by client or put API accounts first.
Historic account labels and removed markers follow 3.2.

On a project breakdown, `usage.spend` accepts optional `matrix: true`. The
result adds `matrix` with `columns` (account key, account kind when known, and
totals), and `rows` in the same order as the project and remainder rows in the result. Each
matrix row has only its recorded cells, addressed by zero-based column index.
Totals and cells carry `counted_tokens` and `equivalent` from the same ledger
read. Each amount is rounded from its own aggregate. The project column stays
visible during horizontal scrolling. An omitted request flag
keeps the existing response. Non-project breakdowns omit the matrix.

Spend offers an all-time Task kinds view. When called with `task_kinds: true`,
`usage.spend` adds `task_kinds` beside the period-based results. Each row gives
the task kind, the number of distinct tasks with saved usage, and counted tokens
(input, cache writes and output) across those tasks' assignments. These rows
honor a project filter. The view requests only that filter and hides the period
control. An empty array means no task usage was recorded. The field is omitted
when unrequested.

S3 task usage stores assignment totals by generation and model without a bucket
hour or per-response date. The view labels the scope «Всё время» and explains
why it has token totals and no API price. Both period attribution and dated API
pricing need the dates of the underlying requests. Usage outside task assignments, including PM, lead and standing-role work, is omitted from Task kinds.

Limits names the saved subscription ceiling and project shares through 2.5.
For metered accounts the detail shows that provider balance and billing cycle
are unavailable. For a subscription without a saved project cap, one message
covers both fields. No supported balance or cycle source exists (3.5). A quota
reset is not evidence of a billing cycle. Each related project can carry
`spend_cap`, the exact saved account/project cap from accounts 3.4. The detail
shows the amount, currency and rolling period and explains that ADE does not
enforce it. No saved cap is shown as such. There is no separate global
cash-budget setting, and ADE does not sum project caps into an account cap.
`usage.limits` exposes `metered` using the determination in accounts 1.4.

### 10.1 Provider credits, model windows and API grants (ADE-310)

The row and expanded account detail use the observations from accounts 4.1.
The optional fields are backward-compatible with older cores and stored
readings. They inform the owner and have no role in admission or spending.

| Scope | `usage.limits` fields | Russian / English labels |
| --- | --- | --- |
| Codex subscription | `codex_credits.balance` or `unlimited`, `codex_reset_grants.available_count` and `earliest_reported_expires_at` | «Кредиты Codex» / “Codex credits”, «Полные сбросы» / “Full resets”, «Сбросы действуют до» / “Full resets expire” |
| Claude subscription | `reading.windows[].model` alongside the scoped weekly window's stable `name` | For example, «Неделя (Fable)» / “Week (Fable)” on the row and in the expanded list of windows. |
| API-key and prepaid accounts | `api_grant.remaining_usd`, `spent_usd`, `expires_at`, `spend_usd_per_day` and `observed_at` | «Осталось» / “Remaining”, «Потрачено» / “Spent”, «Кредиты действуют до» / “Credits expire”, «Расход в день» / “Daily spend”, «Обновлено» / “Updated” |

Omit unreported fields. A missing window in the table shows a dash. If an
API account has no grant observation, its row shows «Бюджет: нет данных» /
“Budget: No data”. Display reported zero, round the visible Codex balance to
at most two decimal places, and show «< 0,01» / “< 0.01” when a positive
balance would round to zero. Unlimited credits show «без лимита» /
“unlimited”. Codex's count belongs to the read time. The expiry is the
earliest dated reset grant the vendor reported. Grant expiry, reset grant
expiry and observation time use the local date and time, with the year
shown when it differs from the current local year. API amounts belong to
the same recorded grant. Show grant figures once on the row. API accounts
open for linked projects or reported windows, with the grant's update time
in the detail. The project list includes each project's relation, share and
budget when reported. A row without detail shows the update time in the
row. The phone and desktop lists use the same client groups outside a
project scope. Quota resets and project caps do not supply grant amounts
or dates.

Two successive zero-use, unreached observations with explicit moving resets
do not break an otherwise continuous history (2.3.1). A reset that goes
missing, a passed reset after use, and changes on either side of the idle
sequence still follow the normal boundary rules.

Calendar months follow the core computer's time zone (3.1). Observations display in the viewer's local time. The picker refreshes at the next core-local month boundary and keeps the selected month. Launch rows have 90-day retention, so the
missing-launch count can understate gaps for a calendar period that starts
before that horizon. The core sets `month_coverage.launch_history_partial: true`
for that period.
Spend marks that coverage as incomplete even when no missing launches are counted.
