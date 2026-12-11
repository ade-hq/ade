# ADE new local project: `project.create` (S5a contract)

Task ADE-99, 2026-12-11, stage S5a. A document only: no product code, no schema files. The implementation cards in section 11 build against it. `core-ipc.md` section 15 names what this adds to the wire, the store and the start-up order; this document gives the meaning.

Ownership. This document owns how the core turns the answers of the «Новый проект» wizard into a local project: the folder, the repository, the registration, the roles and their accounts, the first start, the one approval, retry, cancellation and progress. `core-ipc.md` keeps the protocol, `project.register`, Git and the store; `adapters.md` keeps roles, role tabs and `agent.start`; `accounts.md` keeps which account a launch uses.

Owner approval. The owner has not approved the four-step flow yet. This contract wires the current flow, and his answers go into S5a. Every point his answer can change is marked **[owner]** and listed in section 12; each is either a UI default or a field the wire already carries, so most answers change the UI card and not this contract.

Words. "Creation" is one attempt to make a project, with its own id, from the first «Да, создать» until it is done, cancelled or dismissed. "Step" is one of the five fixed parts of a creation (section 7). "Projects root" is `core.status.projects_root` (core-ipc 4.2, 4.3).

## 0. What exists today

- The wizard has four steps, `name`, `code`, `agents`, `plan` (`ui/src/wizard/wizard-nav.ts:6`), and keeps its answers in `sessionStorage` (`ui/src/wizard/NewProject.tsx:45`, `:196-201`). «Да, создать» only says that nothing is created (`NewProject.tsx:590-596`).
- On the real core the wizard is not shown at all: `App.tsx:238-239` builds it only for demo data, and «Новый проект» opens the path dialog (`ui/src/core/NewProject.tsx:26-34`), which calls `project.register`.
- No core call creates an ordinary project. The only creation path is `project.create_sandbox` (core-ipc 4.3; `crates/ade-core/src/projects/sandbox.rs:143-232`): it creates the folders and the repository, registers through `register_as` with a child receipt, then starts each role through `start_role` with its own child receipt (`sandbox.rs:163-210`). S5a follows the same shape.
- Roles. On real data only `agent.start` writes a role (adapters.md 8): it creates the `roles` row when the key is new and saves an explicit account in `role_accounts` (accounts.md 3.4). The «Агенты» form of ADE-10m (`ui/src/team/RoleForm.tsx`, its result `RoleChoice` at `ui/src/team/roles.ts:35-43`) runs on the demo team source, which is still the default (`ui/src/team/team-source.ts:259-275`), so it writes nothing to the core; the real «Агенты» tab lists role tabs only (`ui/src/core/CoreRoster.tsx:136`). "Written as the «Агенты» tab writes them" therefore means: the same `roles` row and `role_accounts` row that `agent.start` writes and that S3's tab will write.
- `agent.start` refuses every key but `agent` on a project that is not the sandbox (`crates/ade-core/src/pty/lifecycle/roles.rs:70-77`), and `agent_mode` is derived from the sandbox origin rather than stored (`crates/ade-core/src/store/entities.rs:570-575`, `crates/ade-core/src/wire/projects.rs:37-40`). No real project can be `team` today; S5a stores the mode and checks it (section 5).
- An existing role without a tab (`never_started`) is started by `agent.start` as generation 1 in a new tab (`roles.rs:78-146`): a role written now and started later needs no new start path.

## 1. Wizard fields and parameters

Arguments are `ProjectCreateArgs` (section 2.1). Client names map `claude` to `claude_code`, `qwen` to `qwen_code`, and keep `codex` and `antigravity` (`team-source.ts` `ClientId` against `AccountClient`).

| Step | Wizard field (file:line) | Parameter | In S5a |
| --- | --- | --- | --- |
| Имя | `title`, trimmed, required (`NewProject.tsx:52`, `:206-207`) | `name`, 1 to 255 characters (core-ipc 4.3, register rule 7) | yes |
| Имя | `folder`, from `folderFor(title)` or typed (`:53`, `:107-115`), checked by `/^[a-z0-9][a-z0-9-]*$/` and at most 40 (`:46-47`, `:211-217`) | `key` (`Slug`, core-ipc 4.1). The target is `<root>/<key>` for `code.kind: "new"` | yes. The core's rule decides: the UI's check lets a trailing `-` and device names through, and `project.plan` refuses them with `invalid_argument` at `/key` and the platform's `NameProblem` as `reason` |
| Имя | `folderTyped` (`:55`) | none: UI state only | |
| Код | `code: "new"` (`:49`, `:421-444`) | `code: {kind: "new"}` | yes |
| Код | `code: "existing"` with `source` a folder path (`:218-221`, `:445-472`) | `code: {kind: "folder", path}` | yes |
| Код | `code: "existing"` with `source` a URL | `code: {kind: "clone", url}` | no: refused with `unsupported` (`details.what: "clone"`); the step says to clone in a terminal tab and choose the folder (section 3). Card S5a-3 |
| Агенты | new choice «Команда» or «Один агент» **[owner]** | `agent_mode`: `team` or `single` | yes; the UI's default is `team` |
| Агенты, team | ПМ, fixed (`fixedRoles`, `:606-633`): client, model, account | `roles[]`: `{key: "pm", title: «ПМ», client, model?, account_id?, start: "now"}` | yes |
| Агенты, team | Разработка, fixed (`:625-631`) | `{key: "lead", title: «Разработка», client, model?, account_id?, start: "later"}` **[owner]** | yes |
| Агенты, team | each added `RoleChoice` (`roles.ts:35-43`): `area`, `name`, `client`, `model`, `account`, `reason`, `instruction` | `{key, title: name, client, model?, account_id?, start: "later", standing: {area, reason}, prompt?: instruction}`. `key` is the area (`design`, `marketing`, `content`, `outreach`, `devops`); for `other` it is `folderFor(name)`, or `role-<n>` when that is empty; a key already taken in the list gets `-2`, `-3` | yes; `reason` and `area` are kept for the roster (section 9), `instruction` becomes the role's first prompt at its first start |
| Агенты, single | client, account and model, as the single-agent start form asks them (`ui/src/core/SingleAgent.tsx:380-410`) | `roles: [{key: "agent", title, client, model?, account_id?, start: "now"}]`, the title as that form sets it | yes |
| Агенты | effort | not asked: `effort` omitted, the client's own default | |
| Агенты | account on demo data is a name (`team-source.ts:220-223`) | on the real core the UI offers `account.list` entries and sends `account_id` | yes |
| План | cost per role and in total (`teamCost`, `:635-640`) | none: not part of the plan | hidden on the real core until S4's spend ledger gives costs; never shown as zero |
| План | plan lines (`:851-864`): folder, PM "and its files", roles, readiness | none | the UI shows the steps of section 7; "its files" and readiness are S5b and leave the S5a plan |
| План | «Да, создать» | `project.create` with `plan_hash` from `project.plan` and the client's `op_id` (section 6) | yes |

## 2. Operations

Feature `create_project` (core-ipc 2.7). The core offers it only together with `agents` and `accounts`; a connection without it gets `unknown_op` for the four operations below, and the UI keeps the path dialog. The principals are those of `project.register`.

### 2.1 `project.plan` (read)

`{args: ProjectCreateArgs}` or `{continue: <creation id>}` returns `{plan, plan_hash}`. It changes nothing on disk or in the store. It runs every check `project.create` runs before admission and puts each failed one in `plan.problems` instead of answering an error, so the plan step can show all of them at once. Errors are only those of a request the core cannot plan at all: schema errors, `path_unsupported`, `path_too_long`, `not_found` for an unknown `continue`.

`ProjectCreateArgs`:

```
{
  name:       string, 1..255
  key:        Slug
  code:       {kind: "new"} | {kind: "folder", path} | {kind: "clone", url}
  agent_mode: "single" | "team"
  roles:      ProjectCreateRole[1..16], keys unique
}
ProjectCreateRole = {
  key: Slug, title: string 1..80, client: AccountClient,
  model?: AdapterModel, effort?: AdapterEffort, account_id?: Uuid7,
  start: "now" | "later",
  standing?: {area: "design"|"marketing"|"content"|"outreach"|"devops"|"other",
              reason: "account"|"channel"|"schedule"|"queue"|"approval"},
  prompt?: AdapterPrompt
}
```

Rules: `single` has exactly one role, key `agent`. `team` has a role with key `pm` **[owner]**. Any role may have `start: "now"`; the S5a UI sends it for the PM or the single agent only **[owner]**.

`plan` (`ProjectCreatePlan`):

- `root` and `target` (display and canonical), `kind`, and `found`: for `new` `none`, `empty_dir` or `leftover` (section 4); for `folder` `repository`.
- `branch` and `base`: for `new`, the branch `git init` will name (section 3) and `null`; for `folder`, the checked-out branch (null when detached) and the `HEAD` commit (null before the first commit).
- `key`, `name`, `agent_mode`.
- `roles`: each role as given, with `prompt` replaced by `prompt_sha256`, and the account binding a start would use (`AccountBinding`, accounts.md 3.1) or null.
- `writes`: every write in order, each `{step, what, path?, key?}`: `dir`, `git_init`, `commit` (with its message), `register`, `role` per key, `start` per key with `start: "now"`. Nothing outside this list is written (section 4).
- `problems`: `[{code, pointer?, details}]`, the refusals of section 2.2, in the order of the checks.

`plan_hash` is SHA-256 in hex of the plan without `problems`, canonicalised by RFC 8785 as core-ipc 2.8 does. It covers the target and base, the declared writes and the roles with their accounts, so «Да» binds to all of them (ADE-1b S5). A prompt is covered by its hash only.

### 2.2 `project.create` (`op_id`)

`{args, plan_hash}` for a new creation, or `{continue, plan_hash}` to continue a failed one (section 7.2). Returns `{creation, project}`.

Checks, all before admission, in order:

1. Schema and the role rules of 2.1. `clone` gives `unsupported` (`details.what: "clone"`) in S5a.
2. The core builds the plan again from the request, or from the stored arguments for `continue`, reading the disk and the store as they are now.
3. Its first problem, if any, is the refusal: `invalid_argument` (key, name, roles), `project_key_taken`, `path_outside_root`, `path_not_found`, `not_a_repository`, `not_main_worktree`, `already_exists` (`details.project_id`), `folder_not_empty` and `folder_taken` (section 4), `creation_in_progress` (`details.creation_id`: another creation holds the key or the target), `unavailable` (`details.dependency: "git"`), `git_identity_missing`, and for each role with `start: "now"` the start's own refusals that can be known before it: `no_account`, `account_unusable` (accounts.md 3.1, the ceiling and share gate of 4.4 included), `client_not_installed`. `details.plan` and `details.plan_hash` carry the plan read now.
4. The plan's hash equals `plan_hash`, else `plan_changed` with `details.plan` and `details.plan_hash`. The window shows the new plan and needs a new «Да».

Checks 2 to 4 and the admission run inside one core-wide creation lock, so two creations never take the same key or target. Admission commits the operation row (core-ipc 2.8) and, for a new creation, the `project_creations` row (section 9) in `running`, with the plan, the hash and the arguments, in one transaction. Then the steps of section 7 run in order, still inside the creation lock, so two creations never interleave; the target's repository queue (core-ipc 4.4.7) is entered for each Git step once `.git` exists. The result is committed with the last effect (core-ipc 2.8): `succeeded` with `{creation, project}` when every step is done, or failed with the step's error, `admitted: true`, and `details.creation_id` and `details.step`.

A role start inside the creation is `agent.start` with a child receipt, as the sandbox does (`sandbox.rs:193-210`); its own rules, refusals and events apply unchanged.

### 2.3 `project.create_cancel` (`op_id`)

`{creation_id}` returns `{creation}`, the creation `cancelled` with `left` (section 7.3). Refused with `creation_finished` for a `done` creation and with `project_has_live_terminals` when the registered project has live terminals other than the role tabs this creation started (the owner closes them first). A `cancelled` creation returns its stored result.

### 2.4 `project.creation_dismiss` (by value)

`{creation_id}` returns `{creation_id}`. Allowed for `failed` and `cancelled`; `creation_running` for `running` and `cancelling`, `creation_finished` for `done`. It hides the row from Projects, deletes the stored arguments and leaves the disk and any registered project as they are. Dismissing twice gives the same answer.

### 2.5 Listing and events

- `project.list` returns `creations` next to `projects` on a connection with the feature: every creation in `running`, `cancelling`, `failed` or `cancelled` that is not dismissed.
- `Project.creation`: present on a registered project while its creation is not `done`: `{id, state, step}`.
- Topic `projects`: `project.creation.added`, `project.creation.updated`, `project.creation.removed` with the `ProjectCreation` of section 8. The registration publishes `project.added`, the roles `role.added` and the starts their terminal and role events, as their own operations do.

## 3. Code: the three choices

| Choice | What the core does | In S5a |
| --- | --- | --- |
| `new` | Creates `<root>/<key>`, runs `git init` in it and makes a first commit, then registers it (section 7). The branch is the owner's `init.defaultBranch` when set (`git config --global --get init.defaultBranch`), else `main`; the plan names it. The first commit is `git commit --allow-empty -m "Initial commit"` with the owner's own Git identity: nothing is written into the working tree, and the commit exists so `worktree.create` has a base (core-ipc 4.4.4 check 5). The owner's commit settings apply as they are, signing included; a signing prompt that cannot show fails the step with `timeout` after the Git timeout of core-ipc 4.4.3. | yes |
| `folder` | Registers the existing folder in place by `project.register`'s checks 1 to 8 (core-ipc 4.3), the key and name taken from the request. Nothing is written into the folder or its `.git`, and no commit is made, even before the first commit. | yes |
| `clone` | `git clone -- <url> <root>/<key>` (no submodules) as a Git step of core-ipc 4.4.3, using the owner's own credential helper, SSH agent and keys. ADE never reads, asks for or stores a credential: the child gets `GIT_TERMINAL_PROMPT=0`, `SSH_ASKPASS_REQUIRE=never` and `GIT_ALLOW_PROTOCOL=https:ssh`, no terminal and closed input, so a clone that needs a typed password, passphrase or host-key confirmation fails with `clone_needs_owner`, and the page tells the owner to clone in a terminal tab and choose the folder. A URL with a user name and password or token in it is refused before planning (`invalid_argument`, `reason: "url_credentials"`), so no secret reaches the plan, the receipt or a log; `file:`, local paths and other transports are refused (`reason: "url_scheme"`). Then it continues as `folder`. | no, card S5a-3 |

Why clone waits: its CI e2e needs a repository served over HTTPS or SSH inside the test, which no fixture provides yet, and S5a's acceptance is local creation.

## 4. Folder rules

- The target of `new` and `clone` is `<root>/<key>`, with the root read once at the start of the operation (core-ipc 4.2, `core.set_projects_root`): `~/project` by default on Linux and macOS, `%USERPROFILE%\project` on Windows (`Paths::projects_root_default`, platform.md 4.2). The client cannot choose another place.
- `key` passes `Paths::check_slug` (platform.md 4.4) and is free among live projects (`project_key_taken`) and among unfinished creations (`creation_in_progress`). `name` is 1 to 255 characters after trimming.
- The target is checked with `Paths::canonicalize` and `Paths::is_within(root, target)` (`path_outside_root`), and with `lstat` on the target itself:
  - missing: planned `found: "none"`, created by the `folder` step with a single `mkdir` of the last component; the root must exist, and nothing above it is created;
  - an empty directory, no entries at all: `found: "empty_dir"`, used as it is;
  - a directory holding only what a failed or cancelled creation of this core made and left untouched (section 7.3): `found: "leftover"`, used as it is;
  - any other directory: `folder_not_empty` with `details.path`; when it is a Git main worktree also `details.suggest: "folder"`, and when a live project is registered there `already_exists` with its id instead, which the name step already shows (`NewProject.tsx:383-408`);
  - a file, a symbolic link or a junction: `folder_taken` with `details.kind`.
- For `new`, `<root>/.worktrees/<key>` must be missing or empty (`folder_not_empty` with that path), so worktrees of an earlier project with the same key never mix in. The creation does not create it; `worktree.create` does later (core-ipc 4.4.4).
- For `folder`, the path is the owner's existing folder, inside the root and outside `<root>/.worktrees` (register check 3).
- No writes outside the target. A creation writes only: the target directory, what `git init` and the first commit write inside `<target>/.git`, and ADE's store. Git runs as core-ipc 4.4.3 says, with `core.hooksPath` set to `Paths::empty_dir()` (platform.md 4.7) and `git init --template=`, so no hook runs and no sample hook is copied; no global or system Git setting is written. For `folder` the list is the store alone.

## 5. Team, accounts and the first start

- Mode. `project.create` stores `projects.agent_mode` from `agent_mode` in the registration's transaction. The sandbox keeps `team`. `agent.start` checks the stored mode instead of the sandbox origin: in `single` only the key `agent` (`single_agent_project` otherwise, adapters.md 9), in `team` any key.
- Roles. The `roles` step writes, per role and in the order given, one transaction each: the `roles` row in `never_started` with `key`, `title`, `client`, `model`, `effort`, the main worktree (`worktree_id` null), `standing` and `first_prompt` (section 9), and, when `account_id` is given, the `role_accounts` row `(role, client, account)`: the role rule of accounts.md 3.1 and 3.4, as an explicit start would save it. Without `account_id` no row is written and a later start resolves by the project and default rules (3.1 rules 3 and 4). The project's own settings (`account.project.set`: allowed list, shares) are not written; Account pinning per project is not in the wizard.
- First start. The `start` step calls `agent.start` for each role with `start: "now"`, in order: `{project_id, role: {key, title}, client, cwd: {kind: "project"}, account_id?, model?, effort?, prompt?}`. Account resolution, the ceiling and share gate (accounts.md 4.4), the launch per client (adapters.md 4) and the role tab (adapters.md 1.2) are those of `agent.start`. The PM gets no prompt written by ADE in S5a; the setup brief that would make it ask the owner questions is S5b **[owner]**.
- Roles that wait (`start: "later"`) stay `never_started`. The «Агенты» tab lists them with «Запустить», which is `agent.start` for the role's key; the first start of a role with a `first_prompt` and no `prompt` in the request uses it, and the start's admission clears it.
- Which start at once: team, the PM; single, the agent. Development and added roles wait until the owner starts them, or until the PM starts them through S3's role controls **[owner]**. Reasons: a standing session spends tokens while idle (the wizard says so, `ui/src/i18n/ru.ts` `plan.cost`), a lead without a task has nothing to do, and one start keeps the first failure easy to read.
- Single-agent mode. Written: the project with `agent_mode: "single"`, one role `agent` with its account row, its start. Hidden in the wizard: the team list, «Разработка», the role form, the standing fields and the team cost. The project opens on «Обзор» with the single-agent view of adapters.md 9. Switching to `team` later is S3's (adapters.md 9).

## 6. Plan approval and idempotency

- One plan, one «Да». The plan step calls `project.plan` with the answers and shows its `writes`, roles, accounts and `problems`. «Да, создать» is disabled while `problems` is not empty, with the first problem's text and its next action (section 8). It sends `project.create` with the hash of the plan it shows.
- Idempotency key: the `op_id` (core-ipc 2.8). The UI makes a UUIDv7 when the owner presses «Да» and keeps it in the wizard's draft (`sessionStorage`, `NewProject.tsx:196-201`) until the creation is done, cancelled or dismissed. The plan hash is part of the canonical arguments, so the same `op_id` with another plan is `op_id_conflict`, and a double press, a reload or a resend after a lost answer returns the stored outcome or `op_in_progress`. After a lost connection the UI calls `operation.get` or resends; both are safe (2.8).
- A changed plan needs a new «Да». Anything that changes the plan between the plan step and the press (a folder appears, a key is taken, an account signs out, the folder's `HEAD` moves) gives `plan_changed` before admission, and nothing is written.
- Continue uses a new `op_id` and the plan built by `project.plan {continue}`, which shows done steps as done; the owner presses «Повторить» on that plan.

## 7. Steps, failure, retry and cancellation

### 7.1 Steps

Each step is recorded in the creation row as `running` before its first effect and as `done` with its evidence in the transaction of its last effect. The `op_id` row's `phase` is the step's name.

| Step | Effect | Evidence recorded | Skipped for |
| --- | --- | --- | --- |
| `folder` | `mkdir <target>` | the target's canonical path and file id (core-ipc 4.1) | `folder` |
| `repository` | `git init --template= -b <branch>`, then the first commit | the file id of `<target>/.git` and the commit id | `folder` |
| `register` | `project.register` with `{path: target, key, name}` and a child receipt, and `agent_mode`, in one transaction | the project id | none |
| `roles` | one transaction per role (section 5) | the role ids | none |
| `start` | `agent.start` per role with `start: "now"`, child receipts | each role's terminal id and generation | none when a role starts now |

### 7.2 Failure, crash and continue

A failed step leaves everything before it in place, marks the creation `failed` with `failure: {step, error, next}`, and fails the operation. At start-up a `project.create` still `running` is settled after its Git child is proven ended (core-ipc 4.4.8) and its `agent.start` child is settled by core-ipc 4.6: the creation becomes `failed` at the recorded step with `interrupted`.

| Failed at | Left behind | Projects shows | Next |
| --- | --- | --- | --- |
| `folder` | nothing, or an empty target directory | a creation row: name, `~/project/<key>`, «Не удалось создать папку» with the error | `retry`; `free_folder` for `folder_not_empty` or `folder_taken` |
| `repository` | the target with a whole or partial `.git`, not listed in Projects | the creation row, «Репозиторий не создан» | `retry`; `set_git_identity` for `git_identity_missing` |
| `register` | the target with its repository and first commit, not registered | the creation row, «Проект не добавлен в список» | `retry`; `open_project` for `already_exists` |
| `roles` | the registered project with some of its roles | the project in the list with «Создание не закончено: роли», and the creation row | `retry` |
| `start` | the project with all its roles; the role that did not start is `never_started`, or its tab `exited` or `lost` | the project with «ПМ не запущен» and the reason; the role tab, if any, shows the start error as adapters.md 1.2 says | `sign_in` (`account_unusable` with `signed_out` or `expired`), `choose_account` (`no_account`, the ceiling or share gate), `install_client`, `retry` |

`next` is one of `retry`, `free_folder`, `set_git_identity`, `open_project`, `sign_in`, `choose_account`, `install_client`. `cancel` is always available besides it.

Continue (`project.create {continue}`) reruns the steps in order and checks each one's evidence against what exists before it acts, so nothing is made twice:

- `folder`: the recorded canonical path and file id match: done. Nothing recorded and the target is missing: create it; an empty directory: take it (an empty directory loses nothing either way); anything else: `folder_not_empty`. A different file id: `repository_identity_mismatch` with `details.path`.
- `repository`: `git rev-parse --show-toplevel` in the target is the target and the `.git` file id matches when recorded. A recorded commit still on the branch: done; the owner may have committed since. No commit and an unborn `HEAD`: make the commit. A `HEAD` with exactly one commit whose tree is the empty tree and whose message is ADE's, with nothing recorded (a crash after Git and before the record): take it. Anything else: `repository_identity_mismatch` with `details.path`.
- `register`: a live project with the recorded id and the target's common directory: done. None: register. Another live project at the target: `already_exists`.
- `roles`: a live role with the key in the project: kept, never overwritten, even when the owner changed it since. A missing one: written.
- `start`: a role whose generation is `starting` or `running`: done. Otherwise `agent.start`, which refuses `role_running` by itself, so a second session in the same seat cannot start.

### 7.3 Cancellation

`project.create_cancel` on a `failed` creation undoes at once, by the list below. On a `running` creation it commits `cancelling`. The running create checks for it before each step, each role write and each start, the way a close marks a move (accounts.md 5.4): the step in progress finishes, nothing new starts, and the create fails with `creation_cancelled` (admitted). The cancel then undoes, in reverse order, only what this creation's evidence names:

1. Each role this creation wrote: `role.remove` (stops its generation by core-ipc 4.5.9, closes its tab, marks the role removed; adapters.md 8). Roles the owner added since stay, and so does the project then: step 2 is skipped and `left` names the project.
2. The registration this creation made: `project.remove` semantics (core-ipc 4.3), the project leaves the list.
3. The disk: nothing is deleted. `left` names what stays: for `new` the target with its `.git` and first commit; for `folder` nothing, since nothing was written.

The creation becomes `cancelled` with `left` and stays listed until dismissed, with the hint that the folder can be deleted by hand or used again. A later `new` creation at the same target takes it as `found: "leftover"` when all of these hold: the recorded file ids of the target and `.git` match, the target holds nothing but `.git` (`git status --porcelain=v1 -z --untracked-files=all --ignored` is empty and a directory read lists only `.git`), the branch holds only the recorded first commit and no other ref exists. The old creation is dismissed in the new one's admission transaction. Otherwise it is `folder_not_empty`. A failed creation's untouched folder counts the same.

A creation that is `done` cannot be cancelled: the project is removed as any other (`project.remove`).

## 8. Progress

`ProjectCreation`, the entity of the events and of `project.list`:

```
{
  id, op_id,                       // op_id: the latest create or cancel
  name, key, kind, path,           // path: DisplayPath of the target
  agent_mode, plan_hash,
  state:   "running" | "failed" | "cancelling" | "cancelled" | "done",
  steps:   [{step: "folder"|"repository"|"register"|"roles"|"start",
             state: "pending"|"running"|"done"|"skipped"|"failed",
             items?: [{key, state: "pending"|"done"|"kept"|"failed", error?}]}],   // roles and start: one per role
  project_id: Uuid7 | null,
  failure: null | {step, error: Error, next},
  left:    DisplayPath[],          // cancelled only
  created_at, updated_at
}
```

The core publishes `project.creation.updated` at each step's start and end and at each role's write and start, coalesced to at most four per second (core-ipc 7.1). The UI after «Да» turns the plan card into the step list: «Папка», «Репозиторий и первый коммит», «Проект в списке», «Роли» (one line per role), «Запуск ПМ» or «Запуск агента». A failed step shows the error's text, the button of its `next` and «Отменить создание». `done` opens the project: «Агенты» in team mode, «Обзор» in single mode. Leaving the page does not stop a creation; Projects shows its row.

Readiness beyond "folder, repository, registered, roles written, first role started" is S5b (section 10).

## 9. Store

One migration step to the next schema version (core-ipc 6.4), section 15 of core-ipc gives the SQL: a table `project_creations` with the fields of section 8 plus the recorded evidence (file ids, first commit, project id, the ids of the roles it wrote), the plan, its hash, the arguments with their prompts (deleted when the creation ends `done`, is cancelled or dismissed), the cancel mark and `dismissed_at`; a unique index on the target among creations in `running`, `cancelling` and `failed`; and two columns on `roles`: `first_prompt` (cleared at the role's first start) and `standing` (JSON `{area, reason}`). `AdapterRole` gains `standing` and `first_prompt_set` (a boolean, never the text). The `AdapterPrompt` rule "never stored after the launch" still holds: the text is kept only until the launch that uses it, or until the creation ends.

Retention: a `done` or `cancelled` row is deleted 30 days after it ended, as receipts are (core-ipc 2.8); a `failed` row stays until it is continued, cancelled or dismissed.

## 10. S5b: what S5a leaves out

- The PM's own setup plan: its first prompt (the setup brief), the team files it writes, a task board and labels, a GitHub repository, its remote and first push. Creating a GitHub repository or App only through an integration the owner approves (ADE-1b S5); nothing purchased by default.
- The readiness checklist: a live list after the five steps, red until each check passes, stale after a day: the remote and its push target, CI found by `project.ci`, the gate command, the board, the team files, each standing role's account with room in its limits (accounts.md 4), the first task worktree.
- Recovery UI beyond section 7: a page per creation with each write and its own undo, the owner's steps («нужны вы») and «Я сделал, продолжайте».
- S11's offers in onboarding: skills, memory, import of existing skills, optional tools, each by consent.
- Clone from a URL is card S5a-3, not S5b; its contract is section 3.
- Cost before «Да» from S4's ledger, and the project's account pinning (`account.project.set`) chosen in the wizard.

## 11. Implementation cards

| Card | Scope | Kind and size | Depends on | Acceptance |
| --- | --- | --- | --- | --- |
| S5a-1 Core | Feature `create_project`; `project.plan`, `project.create`, `project.create_cancel`, `project.creation_dismiss`; `creations` in `project.list`, `Project.creation`, the three events; the wrappers and definitions in `projects.schema.json`, `common.schema.json` and `events.schema.json` with valid and invalid examples; Rust types; the store step of core-ipc 15; stored `agent_mode` and the mode check in `agent.start` (`roles.rs:70-77`, `entities.rs:570-575`); `first_prompt` use at the first start; start-up settlement. Names as files it changes: `crates/ade-core/tests/conformance.rs`, `crates/ade-core/src/wire/requests.rs`, the new test file `crates/ade-core/tests/project_create.rs` and its fixtures. | implementation, 1,300-1,700 lines with schemas and examples | this contract | On CI, `project_create.rs` drives the built `ade-core` over its socket with a temporary projects root and the fixture `claude` of the role tests: (1) `new` makes `<root>/<key>` with `.git` and one empty commit by the configured identity, registers it as `team`, writes `pm` started with a tab and `lead` `never_started` with its `role_accounts` row, and publishes the events in order; (2) a folder made between plan and create gives `plan_changed` and writes nothing; (3) an injected crash after each step, then `continue`, ends `done` with one folder, one commit, one project, one row per role and one tab for the PM; (4) cancel during `roles` removes the roles and the registration, keeps the folder, lists it in `left`, and a new create at the same key takes it as `leftover`; (5) `folder` registers in place and the working tree and `.git` are byte-identical before and after; (6) each refusal of 2.2 check 3, and `clone` as `unsupported`; (7) migration from a populated store of the current version. |
| S5a-2 UI | The wizard on the real core (`App.tsx:238-239`), the path dialog folded into «Уже есть репозиторий»; role options from `account.list` and the limits the accounts screens already read, model as free text; the «Команда» or «Один агент» choice; the plan step from `project.plan` with its problems; «Да» with the `op_id` kept in the draft; the progress list; creation rows and the unfinished mark on Projects with their actions; waiting roles with «Запустить» on the real «Агенты» tab (`CoreRoster.tsx:136`); i18n in ru and en. Names as files it changes: `ui/e2e/desktop/real-core.js`, `scripts/desktop-e2e.sh` if the scratch home needs a Git identity, and a new `ui/e2e/new-project.spec.ts`. | implementation, 900-1,300 lines | S5a-1 merged | On CI, `npm run e2e`'s desktop run (the built Tauri shell with the real core under `scripts/desktop-e2e.sh`, its scratch projects folder and fixture `claude`) goes through the wizard at 390 and 1440 px: the project appears in Projects, its folder holds `.git` with one commit, and its «Агенты» shows ПМ working and Разработка waiting; screenshots of each step and of the result. `new-project.spec.ts` on the page's stand-in core shows a failed `start` with its reason and «Повторить», a retry that ends `done`, a cancel with the folder listed in `left`, `plan_changed` with the new plan, the single-agent path, keyboard-only use and no horizontal overflow at 320. |
| S5a-3 Clone | `code.kind: "clone"` in the core and the UI, by section 3. | implementation, 400-600 lines | S5a-2 merged; a served-repository fixture | On CI the desktop run clones a repository served over HTTPS by the test loopback, registers it, and a URL with credentials is refused with nothing written. |

One combined card would exceed 1,500 lines, so the core and the UI are separate. The UI card can start on the page's stand-in core as soon as the schemas of S5a-1 are merged in its first commit.

## 12. Points the owner's answer can change

| Point | S5a default | Where it changes |
| --- | --- | --- |
| Four steps, their order and their questions | as `wizard-nav.ts:6` | UI only; the parameters stay |
| A «Команда» or «Один агент» choice, and its default | the choice in the agents step, default `team` | UI default; `agent_mode` exists |
| PM and Разработка always in a team | both fixed | UI; the `pm` rule of 2.1 if the PM becomes optional |
| Which roles start at once | the PM, or the single agent | UI default; `roles[].start` exists |
| What the PM is told at its start | nothing | S5b's setup brief; `roles[].prompt` exists |
| Clone in S5a | not in S5a | card order |
| Empty first commit, branch from `init.defaultBranch` else `main` | as section 3 | this contract, section 3 |
| Cancel deletes nothing on disk | as section 7.3 | this contract, section 7.3 |
| Price before «Да» | hidden until S4 | S4 |

## 13. Sources read on 2026-12-11

- `ui/src/wizard/NewProject.tsx`, `ui/src/wizard/wizard-nav.ts`, `ui/src/i18n/ru.ts` (`wizard`), `ui/src/team/roles.ts`, `ui/src/team/team-source.ts`, `ui/src/core/NewProject.tsx`, `ui/src/core/SingleAgent.tsx`, `ui/src/core/CoreRoster.tsx`, `ui/src/App.tsx`, `ui/src/data/core-source.ts`, `ui/src/data/projects-source.ts`.
- `crates/ade-core/src/projects/sandbox.rs`, `crates/ade-core/src/pty/lifecycle/roles.rs`, `crates/ade-core/src/store/entities.rs`, `crates/ade-core/src/wire/projects.rs`, `crates/ade-core/src/store/database.rs` (schema version 6), `scripts/desktop-e2e.sh`.
- `docs/contracts/core-ipc.md` 2.8, 4.1, 4.3, 4.4.3-4.4.8, 4.6, 13; `adapters.md` 1, 8, 9; `accounts.md` 3.1-3.4, 4.4, 5.4; `platform.md` 4.1-4.4, 4.7.
- `contracts/core-ipc/common.schema.json`: `adapter_start_args`, `AdapterRole`, `AdapterPrompt`, `Slug`.
- The earlier new-project design behind the wizard: one «Да» bound to a plan fingerprint, a changed plan needing a new «Да», continue without duplicates, a cancel that deletes no folder. Its tooling outside ADE does not carry over: ADE does not depend on Orca, and the PM's own setup is S5b.
- [git-init](https://git-scm.com/docs/git-init) (`-b`, `--template`, `init.defaultBranch`), [git-commit](https://git-scm.com/docs/git-commit) (`--allow-empty`), [git environment variables](https://git-scm.com/docs/git#_environment_variables) (`GIT_TERMINAL_PROMPT`, `GIT_ALLOW_PROTOCOL`), OpenSSH `ssh(1)` (`SSH_ASKPASS_REQUIRE`).
