# ADE new local project: `project.create` (S5a contract)

Task ADE-99, 2026-12-11, stage S5a. A document only: no product code, no schema files. The implementation cards in section 11 build against it. `core-ipc.md` section 15 names what this adds to the wire, the store and the start-up order; this document gives the meaning.

Ownership. This document owns how the core turns the answers of the «Новый проект» wizard into a local project: the folder, the repository, the registration, the roles and their accounts, the first start, the one approval, retry, cancellation and progress. `core-ipc.md` keeps the protocol, `project.register`, Git and the store; `adapters.md` keeps roles, role tabs and `agent.start`; `accounts.md` keeps which account a launch uses.

Owner approval. The owner has not approved the four-step flow yet. This contract wires the current flow, and his answers go into S5a. Every point his answer can change is marked **[owner]** and listed in section 12; each is either a UI default or a field the wire already carries, so most answers change the UI card and not this contract.

Proportion. Each recovery rule below names the realistic event it covers (owner's rule: protection in proportion to likelihood). The events are a core crash or power loss in the middle of a creation, the owner's own changes between the plan and «Да», an account that signs out or runs out, and settings the owner already has in Git. Nothing here defends against a deliberate attack by a process of the owner's own user.

Words. "Creation" is one attempt to make a project, from the first «Да, создать» until it is done, cancelled or dismissed. Its id is the `op_id` of that first `project.create`, so the creation id is also its idempotency key. "Step" is one of the five fixed parts of a creation (section 7). "Projects root" is `core.status.projects_root` (core-ipc 4.2, 4.3).

## 0. What exists today

- The wizard has four steps, `name`, `code`, `agents`, `plan` (`ui/src/wizard/wizard-nav.ts:6`), and keeps its answers in `sessionStorage` (`ui/src/wizard/NewProject.tsx:45`, `:196-201`). «Да, создать» only says that nothing is created (`NewProject.tsx:590-596`).
- On the real core the wizard is not shown at all: `App.tsx:238-239` builds it only for demo data, and «Новый проект» opens the path dialog (`ui/src/core/NewProject.tsx:26-34`), which calls `project.register`.
- No core call creates an ordinary project. The only creation path is `project.create_sandbox` (core-ipc 4.3; `crates/ade-core/src/projects/sandbox.rs:143-232`): it creates the folders and the repository, registers through `register_as` with a child receipt, then starts each role through `start_role` with a child receipt (`sandbox.rs:163-210`). S5a follows the same shape, with the child ids stored before each call (section 7.1).
- Roles. On real data only `agent.start` writes a role (adapters.md 8): it creates the `roles` row when the key is new and saves an explicit account in `role_accounts` (accounts.md 3.4). The «Агенты» form of ADE-10m (`ui/src/team/RoleForm.tsx`, its result `RoleChoice` at `ui/src/team/roles.ts:35-43`) runs on the demo team source, which is still the default (`ui/src/team/team-source.ts:259-275`), so it writes nothing to the core; the real «Агенты» tab lists role tabs only (`ui/src/core/CoreRoster.tsx:136`). "Written as the «Агенты» tab writes them" therefore means: the same `roles` row and `role_accounts` row that `agent.start` writes and that S3's tab will write.
- `agent.start` refuses every key but `agent` on a project that is not the sandbox (`crates/ade-core/src/pty/lifecycle/roles.rs:70-77`). The store already has `projects.agent_mode` (core-ipc 13.4), but `put_project` writes a value derived from the sandbox origin (`crates/ade-core/src/store/entities.rs:570-575`), the record reader does not read it (`entities.rs:433-449`), and views derive the mode from the origin (`crates/ade-core/src/wire/projects.rs:37-40`). No real project can be `team` today; S5a writes and reads the column (section 5).
- An existing role without a tab (`never_started`) is started by `agent.start` as generation 1 in a new tab (`roles.rs:78-146`). `role.remove` needs a tab today (`roles.rs:288-297`, `role_terminal` at `:782-785`), so a waiting role cannot be removed yet (section 7.5).

## 1. Wizard fields and parameters

Arguments are `ProjectCreateArgs` (section 2.1). Client names map `claude` to `claude_code`, `qwen` to `qwen_code`, and keep `codex` and `antigravity` (`team-source.ts` `ClientId` against `AccountClient`).

| Step | Wizard field (file:line) | Parameter | In S5a |
| --- | --- | --- | --- |
| Имя | `title`, trimmed, required (`NewProject.tsx:52`, `:206-207`) | `name`, 1 to 255 characters (core-ipc 4.3, register rule 7) | yes |
| Имя | `folder`, from `folderFor(title)` or typed (`:53`, `:107-115`), checked by `/^[a-z0-9][a-z0-9-]*$/` and at most 40 (`:46-47`, `:211-217`) | `key` (`Slug`, core-ipc 4.1). The target is `<root>/<key>` for `new` and `clone` | yes. The core's rule decides: the UI's check lets a trailing `-` and device names through, and `project.plan` refuses them with `invalid_argument` at `/key` and the platform's `NameProblem` as `reason` |
| Имя | `folderTyped` (`:55`) | none: UI state only | |
| Код | `code: "new"` (`:49`, `:421-444`) | `code: {kind: "new"}` | yes |
| Код | `code: "existing"` with `source` a folder path (`:218-221`, `:445-472`) | `code: {kind: "folder", path}` | yes; the field takes a folder path only |
| Код | «Клонировать по ссылке», with the repository URL | `code: {kind: "clone", url}` | yes, card S5a-3 (section 11) |
| Агенты | new choice «Команда» or «Один агент» **[owner]** | `agent_mode`: `team` or `single` | yes; the UI's default is `team` |
| Агенты, team | ПМ, fixed (`fixedRoles`, `:606-633`): client, model, account | `roles[]`: `{key: "pm", title: «ПМ», client, model?, account_id?, start: "now", prompt?}`, the prompt being its first message (1.1) | yes |
| Агенты, team | Разработка, fixed (`:625-631`) | `{key: "lead", title: «Разработка», client, model?, account_id?, start: "later", prompt?}` **[owner]**, the prompt being its first message (1.1) | yes |
| Агенты, team | each added `RoleChoice` (`roles.ts:35-43`): `area`, `name`, `client`, `model`, `account`, `reason`, `instruction` | `{key, title: name, client, model?, account_id?, start: "later", standing: {area, reason}, prompt?: instruction}`, the instruction starting from an introduction (1.1). `key` is the area (`design`, `marketing`, `content`, `outreach`, `devops`); for `other` it is `folderFor(name)`, or `role-<n>` when that is empty or not a key the core takes on every platform (a title in another script, or a Windows device name such as `aux`); a key already taken in the list gets `-2`, `-3` | yes; `reason` and `area` are kept for the roster (section 9), `instruction` becomes the role's first prompt at its first start |
| Агенты, single | client, account and model, as the single-agent start form asks them (`ui/src/core/SingleAgent.tsx:380-410`) | `roles: [{key: "agent", title, client, model?, account_id?, start: "now", introduction?}]`, the title as that form sets it, the introduction from 1.2 | yes |
| Агенты | effort | not asked: `effort` omitted, the client's own default | |
| Агенты | account on demo data is a name (`team-source.ts:220-223`) | on the real core the UI offers `account.list` entries and sends `account_id` | yes |
| План | cost per role and in total (`teamCost`, `:635-640`) | none: not part of the plan | hidden on the real core until S4's spend ledger gives costs; never shown as zero |
| План | plan lines (`:851-864`): folder, PM "and its files", roles, readiness | none | the UI shows the steps of section 7; "its files" and readiness are S5b and leave the S5a plan |
| План | «Да, создать» | `project.create` with `plan_hash` from `project.plan` and the client's `op_id` (section 6) | yes |

### 1.1 The introductions

A team role gets its working instructions on every launch (adapters.md 4.6). The PM, lead, worker and reviewer each have a default in `ui/src/i18n/introductions/` under 250 words. The person can choose and edit the text. On creation or Add Role the core distinguishes two uses of «Первое задание».

- A text beginning with the opening paragraph of a current or former built-in in English or Russian sets the standing rules. An exact built-in closing paragraph, wherever it stands as a paragraph, goes only in the first message. The remaining text is passed as instructions. An edit keeps the person's words. An exact former default uses the current English text. The role keeps its chosen kind, including a reviewer with worker permissions. A promotion to lead uses the lead rules.
- Other text is a first task. The person sends it once as written. An empty field sends no message and starts no turn. Both use the default rules from the first launch. Without a saved choice the control set supplies the kind. Duty and agent have no team rules.
- The core saves a person's standing text with the role in the same transaction. Only a team role uses it. A temporary first prompt held for a Codex task is a brief. No agent's brief, task, letter or handover becomes standing text, even with a built-in opening.

- The agents step shows the text in «Первое задание», where the person can change or empty it. An emptied text sends no `prompt`, and the role starts with no first message. Beside the text of a role that starts with the creation, the step says that the role reads it at once and answers, which uses the account's limit; with the field emptied it says that the role waits for the person to write. The plan step shows each text that will be sent under its role; the plan itself holds only the `prompt_sha256`.
- The PM's text asks for one first step: look at the project read-only, greet the owner, ask one question and wait. Before the owner answers, the PM is told to start no roles and to create or change nothing.
- During work, the PM's text points to `ade mail send --to owner --question --text-file FILE` for a question that needs the owner's answer, including in a turn begun by team mail. The question appears on Overview. The lead's text says to ask the PM quick questions through mail and use a proposal for choices the owner must make.
- The PM checks the team with `ade role list`. The PM reuses an idle lead or starts the waiting lead. With no lead, `ade role start ROLE --as lead [--task KEY --for lead]` asks the owner to promote an eligible idle or stopped worker. If no worker fits, `ade role start lead --as lead --main --brief FILE` starts a new lead. The lead takes tasks from the PM, or from the owner when the team has no PM, and agrees proposals with the PM when there is one.
- The text goes out as `roles[].prompt` and in no other way. The start of a role that starts now carries it, and a role that waits keeps it for its first start from the «Агенты» tab (section 5: `ade role start` brings a brief or a task in its place). A repeated or continued creation sends it once.
- Every command in the texts stands between backticks, and a unit test of `crates/ade-core/src/cli` runs each through the parser of `ade`, so a renamed command or flag fails it.
- Where the core does not offer the feature `control` (control.md 3.3), it refuses every `ade` command, so no introduction is used: the field starts empty, nothing is sent unless the person types a text, and the choice between the worker's and the reviewer's text is not shown. The last `welcome` decides; a dropped connection changes nothing.
- With `control`, «Добавить роль» asks «Кто это в команде». The choice gives the role its set and the starting text of «Первое задание». PM comes first while the team has no live PM by set. «Добавить ПМ» on «Обзор» or «Агенты» opens the form with PM selected. Otherwise «Разработка» selects lead while the team has no lead by set, and the other choices of area select worker. A manual pick survives a change of area. PM and lead take the key `pm` or `lead` while it is free among live roles. Other starts use `role-<area>-<id>`. The request carries `control.set` only when the key would give another set (control.md 4). Without `control` the form offers only the empty first task.
- The field goes out as the `prompt` of `agent.start`. The role reads and answers a first message at once, using the account's limit. With the field empty it waits for the person. Another pick replaces the text only while the person has not changed it, and an emptied text counts as changed. The fields are not shown when the form goes on with an existing session (`resume_from_session`), which takes no `prompt`, or makes the project's single agent. Every client takes the text: how each one gets it is in adapters.md 4 and 6.8.
- A role that an agent starts gets no built-in first message from ADE. A start with a task carries the task's own message (`tasks/chain.rs`), and one without a task carries the starter's brief if supplied. The regular launch instructions still apply.
- The single agent's introduction is another kind of text (1.2).

### 1.2 The introduction of a single agent

A project's one agent is introduced without a turn: it does nothing and uses nothing of the account's limits before the person writes. Its text is therefore no `prompt`. It goes out as `roles[].introduction` and reaches the client as additional instructions, in the client's own way, at every launch of the role (adapters.md 4.6). The person's first message is the first turn, and the model reads the text with it.

- The core takes the field with `agent_mode: "single"` only. A role of a team that has one is a problem of the plan: `invalid_argument` at `/roles/<n>/introduction` with `reason: "single_only"`. A text that is blank or longer than 4,000 characters has `reason: "length"`, and one with a NUL character `reason: "characters"`. Without the field nothing is passed.
- The plan holds `introduction_sha256` and never the text, as with a prompt, so the person's yes binds to it. A launch record has `<introduction>` in its place.
- The text belongs to the role and is no brief: a handover pack does not carry it, and the launch that takes the handover over gets it as every launch does.
- It is passed while the project's mode is `single`. In a project that becomes a team the stored text stays and is not passed, since it says that the agent is the only one. A line in its place says that there is a team now (strictness.md 5). When the project goes back to one agent, the next launch passes it again. It is deleted with the role.
- The default text names only commands the core takes from a single agent (control.md 4.3); an agent without a team has no task commands of its own. Where the core does not offer the feature `control` (control.md 3.3), it refuses every `ade` command, and the field starts with the same text without the commands: who runs the agent, how it asks the owner, and where the project's rules are. The feature decides and never the name of the system. Both variants are `agent` and `agentPlain` in `ui/src/i18n/introductions/`, and `agentIntroduction()` in `ui/src/wizard/creation.ts` chooses between them. Both have the agent ask with the tool `AskUserQuestion` if it is available, since Claude Code's tool tells ADE at once that a person is needed and a question at the end of a turn does not, and else in its terminal.
- The agents step shows the text in «Вводная для агента» under the agent's account and model, where the person can change or empty it. An emptied or blank text sends no `introduction`. The step says that the agent reads it with the person's first message and does nothing before that. For Antigravity it says instead that nobody has checked yet whether the client reads it. The plan step shows the text under the agent when its plan has `introduction_sha256`. A team sends none.
- Projects that exist already have no text, and no operation changes it after the creation.

## 2. Operations

Feature `create_project` (core-ipc 2.7). The core offers it only together with `agents` and `accounts`; a connection without it gets `unknown_op` for the operations below, and the UI keeps the path dialog. The principals are those of `project.register`.

### 2.1 `project.plan` (read)

`{args: ProjectCreateDraftArgs}`, `{continue: <creation id>}` or `{continue, choose: {key, account_id}}` returns `{plan, plan_hash}`. It changes nothing on disk or in the store: it reads the account gates as the store holds them and never refreshes a limit or starts a vendor probe (a reached ceiling or share is a problem, an unknown one is not, since the launch reads it), and Git's empty hooks directory exists since the core started. It runs every check `project.create` runs before admission and puts each failed one in `plan.problems` instead of answering an error, so the plan step can show all of them at once. Errors are only those of a request the core cannot plan at all: schema errors, a relative `code.path` (`invalid_argument`, `/code/path`, `not_absolute`), `path_unsupported`, `path_too_long`, `not_found` for an unknown creation, and for a continue of a creation that cannot continue: `creation_finished`, `creation_running` (retryable), and `invalid_argument` at `/continue` with reason `creation_cancelled` (the admitted `creation_cancelled` is the answer of a mutation that stopped at a cancel).

`ProjectCreateArgs` is what `project.create` admits. `project.plan` takes `ProjectCreateDraftArgs`: the same, with `key` and every role `key` as typed (a string of 1 to 128 characters) instead of a `Slug`, so that a key that breaks the slug rule of section 4.1 is one problem of the plan beside the others and not a refusal of the request. The plan echoes the draft keys; its `writes` name only keys that are slugs, and `project.create` admits only slugs, so no stored identity is ever a draft key.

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
  standing?: {area: "development"|"design"|"marketing"|"content"|"outreach"|"devops"|"other",
              reason: "account"|"channel"|"schedule"|"queue"|"approval"},
  prompt?: AdapterPrompt, introduction?: AdapterIntroduction
}
```

Rules: `single` has exactly one role, key `agent`. `team` has a role with key `pm` **[owner]**. Any role may have `start: "now"`; the S5a UI sends it for the PM or the single agent only **[owner]**.

`plan` (`ProjectCreatePlan`):

- `root` and `target` (display and canonical), `root_missing` (the root will be created, section 4), `kind`, and `found`: for `new` or `clone` `none` or `empty_dir`, and for a continue also `own_leftover` (section 7.2); for `folder` `repository`.
- For `new`: `branch` `main` **[owner]** and `identity`, the author and committer of the first commit (section 3). For `folder`: the repository's evidence that the register step checks again (section 7.1): the canonical top level and its file id, the canonical common directory and its file id, the checked-out branch (null when detached) and the `HEAD` commit (null before the first commit). A `clone` plan gives `clone_url` after validation and has `branch: null`. An invalid URL is omitted from the plan and gives `invalid_argument` at `/code/url` with `reason: "clone_url"`.
- `key`, `name`, `agent_mode`.
- `roles`: each role as given, with `prompt` replaced by `prompt_sha256` and `introduction` by `introduction_sha256`. For each role with `start: "now"`, `account_id` is the account the start will use: the role's own `account_id` when given, else an account of the list that the new project will get (accounts.md 3.4: the template, else all connected subscriptions), chosen as a start in that project chooses it, else, where the project gets no list, the account `account.resolve` names now (accounts.md 3.1); the start passes exactly that id (section 5). A program's default account outside that list is never taken by itself, a paid key among them. Where the list has no account for the role, the problem is the refusal of such a start, `no_account` with `details.client`, `details.reason`, `details.candidates` and `details.retry_at`: a time means that the accounts are only full and says when one is free again, null that there is none to wait for. `details.by_hand` is the account that starts once the person names it, if there is one (accounts.md 3.4). A limit that nobody has read yet is no problem here, since the launch reads it. An account that the person then names for the role is theirs and stays allowed for it outside the list. For a role with `start: "later"`, `account_id` is the given one or null.
- `writes`: every write in order, each `{step, what, path?, key?}`: `root` (only when the root is missing), `dir`, `git_init` and `commit` (with its message) for `new`, or `clone` for `clone`, then `register`, `role` per key, `start` per key with `start: "now"`. ADE writes nothing outside this list (section 4).
- `problems`: `[{code, pointer?, details}]`, the refusals of section 2.2, in the order of the checks.

`plan_hash` is SHA-256 in hex of the plan without `problems`, canonicalised by RFC 8785 as core-ipc 2.8 does. It covers the target and base, the declared writes and the roles with their accounts, so «Да» binds to all of them (ADE-1b S5). A prompt and an introduction are covered by their hashes only.

### 2.2 `project.create` (`op_id`)

`{args, plan_hash}` for a new creation, or `{continue, plan_hash}` to continue a failed one (section 7.2). Returns `{creation, project}`.

Checks, all before admission, in order:

1. Schema and the role rules of 2.1.
2. The core builds the plan again from the request, or for `continue` from the stored plan, arguments and journal, reading the disk and the store as they are now. A continue keeps the stored approved accounts (section 5). The planner recognises ADE's own leftovers first (section 7.2), so a continue is never refused because of what its own earlier steps left.
3. Its first problem, if any, is the refusal: `invalid_argument` (key, name, roles), `project_key_taken`, `path_outside_root`, `path_not_found` (the root's parent or a `folder` path is missing), `not_a_repository`, `not_main_worktree`, `already_exists` (`details.project_id`, a live project at the folder), `registered_before` (`details.project_id`, `details.outcome`: `restore` or `relocate`; section 4), `folder_not_empty` and `folder_taken` (section 4), `creation_in_progress` (`details.creation_id`: another creation holds the key or the target, or this creation's Git step may still run, with `details.survivors: "possible"`), `unavailable` (`details.dependency: "git"`), and for each role with `start: "now"` the start's own refusals that can be known before it: `no_account`, `account_unusable` (accounts.md 3.1, the ceiling and share gate of 4.4 included), `client_not_installed`. `details.plan` and `details.plan_hash` carry the plan read now.
4. The plan's hash equals `plan_hash`, else `plan_changed` with `details.plan` and `details.plan_hash`. The window shows the new plan and needs a new «Да».

Checks 2 to 4 and the admission run inside one core-wide creation lock, so two creations never take the same key or target. Admission commits the operation row (core-ipc 2.8) and, for a new creation, the `project_creations` row (section 9) in `running`, with the plan, the hash, the arguments and an empty journal, in one transaction. Then the steps of section 7 run in order, still inside the creation lock, so two creations never interleave; the target's repository queue (core-ipc 4.4.7) is entered for each Git step once `.git` exists. The result is committed with the last effect (core-ipc 2.8, and section 7.4 for the race with a cancel): `succeeded` with `{creation, project}` when every step is done, or failed with the step's error, `admitted: true`, and `details.creation_id` and `details.step`.

### 2.3 `project.create_choose_account` (`op_id`)

`{creation_id, key, account_id, plan_hash}` returns `{creation, project}` as `project.create` does. It replaces the account of one role whose start did not happen and runs the remaining start step under a new approval. Section 7.3 gives the rules.

### 2.4 `project.create_cancel` (`op_id`)

`{creation_id}` returns `{creation}`, the creation `cancelled` with `left` (section 7.4). Refused with `creation_finished` for a `done` creation and with `project_has_live_terminals` when the registered project has live terminals other than the role tabs this creation started (the owner closes them first). A `cancelled` creation returns its stored result.

### 2.5 `project.creation_dismiss` (by value)

`{creation_id}` returns `{creation_id}`. Allowed for `failed` and `cancelled`; `creation_running` for `running` and `cancelling`, `creation_finished` for `done`. It hides the row from Projects, deletes the stored arguments and leaves the disk and any registered project as they are. Dismissing twice gives the same answer.

### 2.6 Listing and events

- `project.list` returns `creations` next to `projects` on a connection with the feature: every creation in `running`, `cancelling`, `failed` or `cancelled` that is not dismissed.
- `Project.creation`: present on a registered project while its creation is not `done`: `{id, state, step}`.
- Topic `projects`: `project.creation.added`, `project.creation.updated`, `project.creation.removed` with the `ProjectCreation` of section 8. The registration publishes `project.added`, the roles `role.added` and the starts their terminal and role events, as their own operations do.

## 3. Code: the choices

| Choice | What the core does | In S5a |
| --- | --- | --- |
| `new` | Creates `<root>/<key>`, runs `git init` in it and makes a first commit, then registers it (section 7). The first commit is `git commit --allow-empty -m "Initial commit" -m "ADE-Create: <creation id>"`: nothing is written into the working tree, the commit exists so `worktree.create` has a base (core-ipc 4.4.4 check 5), and its trailer is the evidence that the repository is this creation's (section 7.2). The author and committer are the owner's `user.name` and `user.email` from his global Git config when both are set, read once at plan time with a plain `git config --global --get`, else the fixed name `ADE` with an address under the reserved `.invalid` domain (RFC 2606), one constant in the code; the plan shows them, and ADE passes them with `-c user.name=... -c user.email=...`, so a missing identity never stops a creation. How Git runs is section 4. | yes |
| `folder` | Registers the existing folder in place by `project.register`'s checks 1 to 8 (core-ipc 4.3), the key and name taken from the request. Nothing is written into the folder or its `.git`, and no commit is made, even before the first commit. Only a new registration is made (section 4). | yes |
| `clone` | Clones the approved URL into `<root>/<key>` and registers the checkout. Git chooses the remote’s default branch and keeps its history. | yes, card S5a-3 |

## 4. Folder rules

- The target of `new` and `clone` is `<root>/<key>`, with the root read once at the start of the operation (core-ipc 4.2, `core.set_projects_root`): `~/project` by default on Linux and macOS, `%USERPROFILE%\project` on Windows (`Paths::projects_root_default`, platform.md 4.2). The client cannot choose another place.
- A missing root. On a fresh profile the default `~/project` may not exist yet; ADE sets the layout up itself (product decision: projects in one folder, which ADE creates). The plan then shows `root_missing` and a `root` write, and the `folder` step's first effect is one `mkdir` of the root. Its parent must exist (`path_not_found` otherwise); nothing above it is created. A root the owner chose with `core.set_projects_root` always exists, since that operation requires it.
- `key` passes `Paths::check_slug` (platform.md 4.4) and is free among live projects (`project_key_taken`) and among unfinished creations (`creation_in_progress`). `name` is 1 to 255 characters after trimming.
- The target is checked with `Paths::canonicalize` and `Paths::is_within(root, target)` (`path_outside_root`), and with `lstat` on the target itself:
  - missing: `found: "none"`, created by the `folder` step with a single `mkdir` of the last component;
  - an empty directory, no entries at all: `found: "empty_dir"`, used as it is;
  - for a continue only, this creation's own leftover by section 7.2: `found: "own_leftover"`, used as it is;
  - any other directory: `folder_not_empty` with `details.path` and the next actions `choose_another_name` and `open_as_folder` (the wizard switches the code step to «Уже есть репозиторий» with that path); when a live project is registered there, `already_exists` with its id instead, which the name step already shows (`NewProject.tsx:383-408`); when the repository there belongs to a removed or missing registered project, `registered_before` instead (below);
  - a file, a symbolic link or a junction: `folder_taken` with `details.kind`.
- For `new` and `clone`, `<root>/.worktrees/<key>` must be missing or empty (`folder_not_empty` with that path), so worktrees of an earlier project with the same key never mix in. The creation does not create it; `worktree.create` does later (core-ipc 4.4.4).
- For `folder`, the path is the owner's existing folder, inside the root and outside `<root>/.worktrees` (register check 3). S5a makes only new registrations: when `project.register`'s identity check (core-ipc 4.3 check 5) would restore a removed project or relocate a missing one, the plan has the problem `registered_before` with that project's id and offers «Открыть проект» instead of creating. For a restore or relocation the UI then calls `project.register` with the path, the existing path, and opens the result; the creation itself never restores. This holds for a repository a cancelled creation left too: its registration, removed by the cancel, is restored only by «Открыть проект». A creation therefore never changes or removes a project that existed before it (realistic event: the owner moved a registered repository and picks it again in the wizard).
- No writes outside the target. ADE's own writes are: the root when missing, the target directory, what `git init` and the first commit write inside `<target>/.git`, and ADE's store. For `clone`, Git writes the checkout and `.git` in the target (section 11). For `folder` the list is the store alone. Git calls that initialise a new repository run as the sandbox's do (`sandbox_git`, `crates/ade-core/src/git/runner.rs:221-238`): every inherited `GIT_*` variable is removed, so `GIT_DIR`, `GIT_WORK_TREE`, `GIT_OBJECT_DIRECTORY` and their kind cannot point Git elsewhere; `GIT_CONFIG_NOSYSTEM=1` and `GIT_CONFIG_GLOBAL` naming an empty file keep the owner's system and global settings out, so no template directory, signer, hook path or default branch of his applies; prompts are off (`GIT_TERMINAL_PROMPT=0`). The commands also carry `-c core.hooksPath=<Paths::empty_dir()>` (platform.md 4.7: the portable form of `/dev/null`, which core-ipc 4.4.3 already uses), `-c commit.gpgsign=false`, the identity of section 3, and `git init --template=`. Realistic event: an owner whose shell exports `GIT_DIR`, or whose global config signs every commit or sets a hooks path.
- Writes by an agent CLI after its start are the agent's work in the owner's project, not ADE's provisioning; this boundary covers ADE's own writes only.

## 5. Team, accounts and the first start

- Mode. `project.create` writes `projects.agent_mode` from `agent_mode` in the registration's transaction, and the record reader and the views read the column instead of deriving the mode from the origin. The sandbox's registration keeps writing `team`; `project.register` keeps writing `single`. `agent.start` checks the stored mode instead of the sandbox origin: in `single` only the key `agent` (`single_agent_project` otherwise, adapters.md 9), in `team` any key.
- Roles. The `roles` step writes, per role and in the order given, one transaction each: the `roles` row in `never_started` with `key`, `title`, `client`, `model`, `effort`, the main worktree (`worktree_id` null), `standing` and `first_prompt` (section 9), and, when the plan names an `account_id` for the role, the `role_accounts` row `(role, client, account)`: the role rule of accounts.md 3.1 and 3.4. Without one no row is written and a later start resolves by the project and default rules (3.1 rules 3 and 4). The project's own settings (`account.project.set`: allowed list, shares) are not written; account pinning per project is not in the wizard.
- First start. The `start` step calls `agent.start` for each role with `start: "now"`, in order: `{project_id, role: {key, title}, client, cwd: {kind: "project"}, account_id, model?, effort?, prompt?}`, where `account_id` is exactly the approved account (2.1), passed as the explicit account of accounts.md 3.1 rule 1. The creation row keeps the approved account of each role that starts now in its stored plan (`plan.roles[].account_id`); every start that has not happened yet, in `project.create`, in a continue and in `project.create_choose_account`, takes it from there and never resolves again. The start never resolves another account by itself, so the PM never runs on an account the owner did not see in the plan (realistic event: the default account changes, or an account signs out, between «Да» and the start). The ceiling and share gate (accounts.md 4.4), the launch per client (adapters.md 4) and the role tab (adapters.md 1.2) are those of `agent.start`. The PM's `prompt` is its introduction (1.1); the setup brief that would make it ask the owner questions about the project is S5b **[owner]**.
- Roles that wait (`start: "later"`) stay `never_started`. The «Агенты» tab lists them from `role.list` with «Запустить», which is `agent.start` for the role's key; the start of a `never_started` role with a `first_prompt` and no `prompt` in the request uses it. `ade role start` always brings a prompt, the brief or the task, so a waiting role that is first started that way gets that prompt and not its introduction. The column is kept after that start as the role's brief, the source of a handover pack's task (`docs/contracts/handover.md` 2.1, ADE-107), and deleted when the role is removed.
- Which start at once by default: team, the PM; single, the agent. Development and added roles wait until the owner starts them, or until the PM starts them through S3's role controls **[owner]**. Reasons: a standing session spends tokens while idle (the wizard says so, `ui/src/i18n/ru.ts` `plan.cost`), a lead without a task has nothing to do, and one start keeps the first failure easy to read.
- Create without starting the agent. If the only problems with the plan are `no_account`, `account_unusable` or `client_not_installed` for a role that starts now, the wizard offers this route for new, cloned and existing repositories. It keeps the chosen roles, clients, models and texts, and asks for a plan with `start: "later"` for every role. On approval the folder and repository operations, registration and role writes proceed as planned. The waiting single agent on Overview and the PM in Agents show the account or client setup needed and offer Start when the account is ready. Their first launch uses the stored role and texts.
- The later start sends `account_id` when the person picks an account. It uses `expect_account_id` for the account shown by a managed plan, and leaves both fields out when there is no plan and no pick (accounts.md 3.4).
- Nobody starts. For a folder that exists the agents step also offers «Пока никого не запускать» (ADE-549). There is no creation then: no plan, no roles and nothing to approve. «Добавить» sends `project.register` with the path of the code step and the `name` and `key` of the name step, a refusal stays in the step, and the project opens on «Обзор» with `agent_mode` as `project.register` leaves it. The palette's «Добавить существующий проект» opens the wizard with «Уже есть репозиторий» chosen.
- Single-agent mode. Written: the project with `agent_mode: "single"`, one role `agent` with its account row, its start. Hidden in the wizard: the team list, «Разработка», the role form, the standing fields and the team cost. The project opens on «Обзор» with the single-agent view of adapters.md 9. Switching to `team` later is S3's (adapters.md 9).

## 6. Plan approval and idempotency

- One plan, one «Да». The plan step calls `project.plan` with the answers and shows its `writes`, roles, accounts, identity and `problems`. «Да, создать» is disabled while `problems` is not empty, with the first problem's text and its next action (section 8). It sends `project.create` with the hash of the plan it shows.
- The deferred-start button requests a new plan from the same answers, with every role set to `later`. The owner reviews that plan, which has no start writes, and approves its own hash. Any problems the core still reports prevent approval. A continue re-plans from the stored arguments, including the original start choices.
- Idempotency key: the `op_id` (core-ipc 2.8), which becomes the creation id and the key in the first commit's trailer. The UI makes a UUIDv7 when the owner presses «Да» and keeps it in the wizard's draft (`sessionStorage`, `NewProject.tsx:196-201`) until the creation is done, cancelled or dismissed. The plan hash is part of the canonical arguments, so the same `op_id` with another plan is `op_id_conflict`, and a double press, a reload or a resend after a lost answer returns the stored outcome or `op_in_progress`. After a lost connection the UI calls `operation.get` or resends; both are safe (2.8).
- A changed plan needs a new «Да». Anything that changes the plan between the plan step and the press (a folder appears empty, a key is taken, the resolved account changes, the folder's `HEAD` moves) gives `plan_changed` before admission, and nothing is written. A change that makes a check fail gives that check's refusal first (a folder that appears with files in it gives `folder_not_empty`), since check 3 comes before check 4. A change after admission is caught where it matters: the register step checks the folder's evidence again, and the start passes the approved account.
- The clone URL stays in memory before approval. The wizard stores the approved URL with the request for reconnect and reload.
- Continue uses a new `op_id` and the plan built by `project.plan {continue}`, which shows done steps as done; the owner presses «Повторить» on that plan.

## 7. Steps, failure, retry and cancellation

### 7.1 Steps and the journal

The creation row holds a journal (`steps`, section 9). Each step and substep is recorded `entered` in its own transaction before its first effect, and `done` with its evidence in the transaction of its last effect. The `op_id` row's `phase` is the step's name. A child operation (the registration, each start) gets an `op_id` that the journal records before the call; the journal keeps it by substep (`children`: `register`, `start:<key>`), and a start counts as having happened only when a generation exists for that `op_id` (7.2), never because the substep was entered; its receipt (core-ipc 2.8) is then the evidence of what the child did. The journal copies the child's outcome as soon as the parent sees it, and start-up settlement copies it from the receipt, so the receipt is needed only across a crash, long before it expires (30 days, core-ipc 2.8).

| Step | Substeps and effect | Evidence | Skipped for |
| --- | --- | --- | --- |
| `folder` | `root`: `mkdir <root>` when the plan says it is missing; `dir`: `mkdir <target>` | none beyond the journal: an empty directory loses nothing | `folder` |
| `repository` | `init`: `git init --template= -b main`; `commit`: the first commit with its trailer (section 3). For `clone`, the `clone` substep runs supervised `git clone` with templates and hooks disabled. These are Git steps of core-ipc 4.4.3, with their spawn tag, unit kind and tree record in the operation row | the commit id for `new`, the clone completion for `clone` | `folder` |
| `register` | the registration, child `op_id` recorded first, with `agent_mode`, the outcome limited to `registered` (section 4). For `folder` it first checks, inside the repository queue, that the top level, the common directory and their file ids, the branch and `HEAD` equal the plan's; any difference fails the step with `plan_changed` and registers nothing (realistic event: the owner commits or switches branch after «Да») | the child receipt, which names the project id | none |
| `roles` | one transaction per role (section 5) | the role ids | none |
| `start` | `agent.start` per role with `start: "now"`, its child `op_id` recorded first | the child receipt, which names the role, its terminal and the generation (core-ipc 13.1) | none when a role starts now |

### 7.2 Failure, crash and continue

A failed step leaves everything before it in place, marks the creation `failed` with `failure: {step, error, next}`, and fails the operation. At start-up a `project.create` still `running` is settled after its Git step is settled by core-ipc 4.4.8 rule 1 and its children by their own rules (core-ipc 4.6): the creation becomes `failed` at the recorded step with `interrupted`. When the Git step's process tree is `possible` (4.4.8 rule 1), the error carries `details.survivors: "possible"` and a continue is refused with `creation_in_progress` until the flag clears by core-ipc 4.5.10, so no Git process still writes while a continue looks at the folder. The preview obeys the same fence: with that flag it looks at nothing in the target and shows no recovered step. The settlement that clears the flag (4.5.10) also rewrites the creation's `failure`, removing `survivors`, so that the next preview proceeds.

| Failed at | Left behind | Projects shows | Next |
| --- | --- | --- | --- |
| `folder` | nothing, or the root, or an empty target directory | a creation row: name, `~/project/<key>`, «Не удалось создать папку» with the error | `retry`; for `folder_not_empty` or `folder_taken`, `choose_another_name` and `open_as_folder` |
| `repository` | the target with a whole or partial `.git`, not listed in Projects | the creation row, «Репозиторий не создан» | `retry` |
| `repository` (`clone`) | the target with any files the clone left | the creation row, «Не удалось клонировать репозиторий» | `retry`, and `open_as_folder` when authentication needs a terminal |
| `register` | the target with its repository, not registered | the creation row, «Проект не добавлен в список» | `retry`; `open_project` for `already_exists` and `registered_before`; for `plan_changed`, the new plan and «Повторить» |
| `roles` | the registered project with some of its roles | the project in the list with «Создание не закончено: роли», and the creation row | `retry` |
| `start` | the project with all its roles; a role whose start was refused before admission stays `never_started`; a role whose start was admitted has its tab | the project with «ПМ не запущен» and the reason; a tab that exists shows its own state and error as adapters.md 1.2 says | `choose_account` (`no_account`, `account_unusable`, the ceiling or share gate; section 7.3), `sign_in` (`account_unusable` with `signed_out` or `expired`, the same account after the owner signs in), `install_client`, `retry`; `restart` for an admitted start that failed |

`next` is one of `retry`, `choose_another_name`, `open_as_folder`, `open_project`, `choose_account`, `sign_in`, `install_client`, `restart`. `cancel` is always available besides it.

What a continue does. It replays the journal in order and, before any step that was entered and not done, looks at what that step could have left. The rule that tells ADE's leftovers from the owner's files is one: a target is this creation's own when it holds only what the creation's entered steps could have produced.

- `folder`: the target is missing (create it) or an empty directory (take it).
- `repository`, `init` entered and not done: when the target is still empty (the core stopped after the journal and before Git wrote anything), `init` runs. When it holds only `.git` and `git rev-parse --git-dir` fails in it (Git or the machine stopped during `git init`), `.git` is removed and `init` runs again; when it passes with an unborn `HEAD`, the step goes on to `commit`.
- `repository`, `commit` entered and not done: the target holds only `.git`, `git status --porcelain=v1 -z --untracked-files=all --ignored` is empty, and `main` has exactly one commit whose message carries the trailer `ADE-Create: <creation id>`. That commit is taken as done and recorded (the core stopped after Git committed and before the journal did). An unborn `HEAD` makes the commit.
- `repository`, `clone` entered and not done: an empty target can be cloned again. A clean checkout with `.git` in the target, the approved `remote.origin.url`, and a usable `HEAD` is credited as done. When its upstream resolves, `HEAD` must match it. A target containing only a real `.git` directory left before Git could establish the repository or resolve `HEAD` can retry after removing that partial `.git`. The planner checks the evidence again before adopting the clone or retrying. A clone already recorded as done needs the same local `.git` and origin to be recognized on continue.
- A step marked done is checked as its evidence says: the recorded commit is still on `main` (the owner may have committed more since), the registration's project is live, the roles exist.
- Anything else at the target, at any step: `folder_not_empty` with `choose_another_name` and `open_as_folder`. ADE can remove only a partial `.git` left by an entered `init` or `clone` in an otherwise empty target.
- `register`: the child's receipt decides (core-ipc 2.8). Not stored means the child was never admitted, and it is sent again with the same `op_id`. `succeeded` is done; `failed` is the step's failure with that error.
- `start`: the evidence that blocks a relaunch is the child `op_id` in the journal together with the generation that the child's admission records before it spawns (core-ipc 13.1; `crates/ade-core/src/pty/lifecycle/roles.rs:543-570`). When that generation exists, the start is never sent again, whatever the receipt says, and the item takes the generation's state: `starting` or `running` is `started`; `lost` is `started_lost`, and this outcome takes precedence over the receipt's `interrupted`, since start-up makes both out of one crash (core-ipc 4.6); an `exited` generation of a failed spawn is `failed` with the receipt's error. In every case the owner restarts the role by hand with its normal Restart (`agent.relaunch`), which does not send the first prompt again. Only a start with no stored receipt and no generation was never admitted, and it is sent again with the same `op_id`. Realistic event: the core crashes just before or just after the PM's process starts; without this rule a continue could start a second vendor session with the same first prompt.

As built (S5a-1b). A `register` child whose stored receipt is a refusal applied nothing, so the next attempt is sent under a new child `op_id`; a stored success is adopted and the journal marked. A generation that exists for a `start` child counts as made whatever its receipt says: a lost one is `started_lost` (the journal's `lost` set), a live one `started`, and a failed spawn keeps its error with `next: [restart]` and is never sent again, unless the owner's Restart has since given the tab a later generation that did not fail. A removed project fails its unfinished creation in the removal's transaction with `details.removed: true`. The survivor flag of a failed creation is cleared at a continue (and at start-up) once the Git step's processes are proven ended: the operation's flag and the creation's `failure` change in one transaction (`clear_operation_survivors`).

Admission recognises the key first, for a continue only. The planner of `project.create {continue}` and `project.create_choose_account` applies the rule above before the `folder_not_empty` check, so this creation's own leftovers are never refused as foreign; such a target is `found: "own_leftover"`. A new creation never takes over another creation's folder: a failed creation keeps its target (`creation_in_progress`, continue or cancel it), and a cancelled one's folder is treated as any occupied folder (section 7.4).

### 7.3 Choosing another account

When the `start` step fails because a role's start was refused before admission for its account (`no_account`, `account_unusable`, the ceiling or share gate), the creation stops at `start` with `next: "choose_account"`. The UI offers the accounts of that client, previews the change with `project.plan {continue, choose: {key, account_id}}`, which re-plans only the remaining start, and shows the changed plan for a fresh «Да». `project.create_choose_account {creation_id, key, account_id, plan_hash}` then, before admission, checks that the creation is `failed` at `start`, that this role's start child was never admitted, and that the hash matches the preview (`plan_changed` otherwise). In its admission transaction it writes the approved account where every later start reads it: the role's `account_id` in the stored plan and in the stored arguments, and the new hash; it also replaces the role's `role_accounts` row for that client when the roles step has written one (the binding already written follows the owner's new choice, as `agent.relaunch` with `account_id` does, adapters.md 8). It records a new child `op_id` for that start and runs the remaining start step. Roles already started are untouched. If the core stops after this transaction and before the new start is admitted, a continue builds its plan from the stored values and starts the role on the approved account, without asking again (realistic event: a crash right after the owner approved the new account).

### 7.4 Cancellation

`project.create_cancel` on a `failed` creation undoes at once, by the list below. On a `running` creation it commits `cancelling`. The running create checks the state before each step, each role write and each child call, and stops at the first check that sees `cancelling`.

Who wins. The create's final transaction commits `done` only while the state is still `running`; the cancel's first transaction commits `cancelling` only while the state is `running` or `failed`. Each decision is one transaction, so whichever commits first wins and the other sees the final state: a cancel after `done` gets `creation_finished`; a create that reaches its final transaction after `cancelling` fails there with `creation_cancelled` (admitted), so a cancel that arrives during the last start still wins, and the cancel then removes that role too.

The undo list, in reverse order, covers only what this creation's journal names, by exact id. A store-only item (the removal of a waiting role, 7.5) commits its `done` mark in the transaction of its effect. An item done by an existing operation (`role.remove` for a role with a tab, `project.remove` for the registration) is marked `done` right after that operation; when the core stops between the two, the restarted cancel (start-up, core-ipc 4.6) first checks whether the journaled role or project is already removed (`removed_at` set on that exact id) and, if so, marks the item `done` without calling the operation again. A cancel therefore goes on from the first item not done and never redoes one. Realistic event: the core stops right after the PM's removal commits.

1. Each role this creation wrote. A role with a tab: `role.remove` (stops its generation by core-ipc 4.5.9, closes its tab, marks the role removed; adapters.md 8). A role with no tab (`never_started`): the removal of section 7.5. Roles the owner added since stay; the project then stays too, step 2 is skipped and `left` names the project.
2. The registration this creation made (always a new one, section 4): `project.remove` semantics (core-ipc 4.3), the project leaves the list.
3. The disk: nothing is deleted. `left` names what stays: for `new` and `clone` the target and the root if the creation made it; for `folder` nothing, since nothing was written.

The creation becomes `cancelled` with `left` and stays listed until dismissed, with the hint that the folder can be deleted by hand or opened again. A later creation does not take it over: a new creation with the same key finds the folder taken and gets `registered_before` with «Открыть проект» when the cancel removed a registration (which `project.register` then restores), or `folder_not_empty` with «Открыть как существующую папку» when the creation stopped before registering.

A cancel that the core's stop interrupted is resumed once the core serves (core-ipc 1.7 step 6): the store is open and the role operations work then, and the undo goes on from the first item the journal does not mark done. The cancel's own operation row carries the result.

A creation that is `done` cannot be cancelled: the project is removed as any other (`project.remove`).

### 7.5 Removing a role that never started

A `never_started` role has no tab and no process. Its removal is one store transaction: set `removed_at`, delete its `role_accounts` rows and its `first_prompt`, publish `role.removed`. `role.remove` on such a role does the same (adapters.md 8 gains this case), so the «Агенты» tab can remove a waiting role too. Realistic event: the owner cancels a creation right after the roles step, or removes a waiting role he no longer wants.

## 8. Progress

`ProjectCreation`, the entity of the events and of `project.list`:

```
{
  id, op_id,                       // id: the first op_id; op_id: the latest create, choose or cancel
  name, key, kind, path,           // path: DisplayPath of the target
  agent_mode, plan_hash,
  state:   "running" | "failed" | "cancelling" | "cancelled" | "done",
  steps:   [{step: "folder"|"repository"|"register"|"roles"|"start",
             state: "pending"|"running"|"done"|"skipped"|"failed",
             items?: [{key, state: "pending"|"done"|"kept"|"started"|"started_lost"|"failed", error?}]}],
  project_id: Uuid7 | null,
  failure: null | {step, error: Error, next},
  left:    DisplayPath[],          // cancelled only
  created_at, updated_at
}
```

`items` are one per role for `roles` and `start`. `started_lost` is a start whose generation exists and is now `lost`, whether the crash came before or after the spawn (section 7.2). The core publishes `project.creation.updated` at each step's start and end and at each role's write and start, coalesced to at most four per second (core-ipc 7.1). The UI after «Да» turns the plan card into the step list: «Папка», «Репозиторий и первый коммит», «Проект в списке», «Роли» (one line per role), «Запуск ПМ» or «Запуск агента». A failed step shows the error's text, the button of its `next` and «Отменить создание». `done` opens the project: «Агенты» in team mode, «Обзор» in single mode. Leaving the page does not stop a creation; Projects shows its row.

Readiness beyond "folder, repository, registered, roles written, first role started" is S5b (section 10).

## 9. Store

One migration step to the next schema version (core-ipc 6.4); section 15 of core-ipc gives the SQL: a table `project_creations` with the fields of section 8 plus the journal with its evidence (substep states, the first commit, the child `op_id`s and the undo items), the plan, its hash, the arguments with their prompts (deleted when the creation ends `done`, is cancelled or dismissed), and `dismissed_at`; a unique index on the target among creations in `running`, `cancelling` and `failed`; and two columns on `roles`: `first_prompt` (kept after the role's first start as its brief for the handover pack, handover.md 2.1; deleted when the role is removed) and `standing` (JSON `{area, reason}`). `AdapterRole` gains `standing` and `first_prompt_set` (a boolean, never the text). The `AdapterPrompt` rule "never stored after the launch" still holds for every other prompt: the creation's copy of the text is kept only until the launch that uses it, or until the creation ends; the role's `first_prompt` is the one kept text, as the role's brief.

Schema version 31 adds the introduction of a single agent (1.2):

```sql
ALTER TABLE roles ADD COLUMN introduction TEXT;  -- NULL: none
```

Existing roles have none. The creation writes the text in the transaction that writes its role, a launch reads it only while the project's `agent_mode` is `single`, and the removal of the role sets it to NULL, as with `first_prompt`. No view and no event carries it. An older core that meets version 31 reports `store_too_new` and leaves the store as it is (core-ipc 6.2, 6.4).

The S5a-3 migration adds `clone` to the stored creation kinds. It preserves existing `new` and `folder` rows and the unique index for live creation targets.

Retention: a `done` or `cancelled` row is deleted 30 days after it ended, as receipts are (core-ipc 2.8); a `failed` row stays until it is continued, cancelled or dismissed.

## 10. S5b: what S5a leaves out

- The PM's own setup plan: the setup brief that follows its introduction (1.1), the team files it writes, a task board and labels, a GitHub repository, its remote and first push. Creating a GitHub repository or App only through an integration the owner approves (ADE-1b S5); nothing purchased by default.
- The readiness checklist: a live list after the five steps, red until each check passes, stale after a day: the remote and its push target, CI found by `project.ci`, the gate command, the board, the team files, each standing role's account with room in its limits (accounts.md 4), the first task worktree.
- Recovery UI beyond section 7: a page per creation with each write and its own undo, the owner's steps («нужны вы») and «Я сделал, продолжайте».
- S11's offers in onboarding: skills, memory, import of existing skills, optional tools, each by consent.
- Cost before «Да» from S4's ledger, and the project's account pinning (`account.project.set`) chosen in the wizard.

## 11. Implementation cards

| Card | Scope | Kind and size | Depends on | Acceptance |
| --- | --- | --- | --- | --- |
| S5a-1a Wire and store | Feature `create_project`; the wrappers and definitions of all five operations, `ProjectCreation`, `creations` in `project.list`, `Project.creation` and the three events in `projects.schema.json`, `common.schema.json` and `events.schema.json`, with valid and invalid examples for every creation state and every new error code; Rust types; the store step of core-ipc 15.4; `agent_mode` written and read from the column, and the mode check in `agent.start` (`roles.rs:70-77`, `entities.rs:433-449`, `:570-575`); the removal of a `never_started` role (7.5); `project.plan` with the planner of sections 2.1, 4 and 7.2. Names as files it changes: `crates/ade-core/tests/conformance.rs`, `crates/ade-core/src/wire/requests.rs`, the new test file `crates/ade-core/tests/project_plan.rs` and its fixtures. This card supplies the wire and fixture contract S5a-2 builds against: its examples are the answers of the UI's stand-in core. | implementation, 800-1,100 lines with schemas and examples | this contract | On CI: schemas and examples validate and round-trip through the Rust types; migration from a populated version 6 store keeps the sandbox `team` and every other project `single`; `role.remove` on a `never_started` role removes it with its account row; `project_plan.rs` drives the built `ade-core` over its socket against fixture folders and gets each problem of 2.2 check 3, `registered_before` for a removed and for a moved registered repository, `root_missing` with a missing root, `own_leftover` for `{continue}` of a failed creation whose folder holds its trailer commit, and for a new creation at a cancelled creation's folder `registered_before` (registration removed) or `folder_not_empty` (stopped before registering). |
| S5a-1b Steps, recovery and cancel | `project.create`, `project.create_choose_account`, `project.create_cancel`, `project.creation_dismiss`; the journal and child `op_id`s; the isolated Git calls, the trailer and the root creation; the register step's evidence check; the final-transaction race; start-up settlement with core-ipc 4.4.8, for which this card changes the Git operation predicate `is_git_operation` (`crates/ade-core/src/git/operation.rs:431-433`, today only the two worktree operations and the unlock) to include `project.create`, so an interrupted `init` or `commit` goes through Git settlement and 4.6. Names as files it changes: the new test file `crates/ade-core/tests/project_create.rs`, its fixtures and a fault-injection point in the test build. | implementation, 1,100-1,400 lines | S5a-1a merged | On CI, `project_create.rs` drives the built `ade-core` over its socket with a temporary projects root and the fixture `claude` of the role tests, which counts its launches: (1) `new` creates the missing root and `<root>/<key>` with `.git` and one empty commit with the trailer, registers it as `team`, starts `pm` once and leaves `lead` `never_started` with its account row; (2) an empty folder that appears between plan and create gives `plan_changed`, a folder with a file gives `folder_not_empty`, and both write nothing; (3) an injected crash after `init` is entered and before Git runs, after `.git` is written, after the commit and before its record, and after the registration child, each followed by a continue, ends with one folder, one commit, one project and one row per role; a crash after the start child's admission and before its spawn, then a continue, leaves the launch count at 0 and the PM tab `lost` with manual Restart, with no second start; a crash after the fixture counted the first launch, then a continue, leaves exactly one launch and the tab `lost` or running; (4) a core started with `GIT_DIR` and `GIT_OBJECT_DIRECTORY` pointing elsewhere, and a global config with `commit.gpgsign=true` and a hooks path whose hook writes a marker, still commits inside the target, unsigned, with no marker; (5) cancel with a persisted waiting role removes it and the registration, keeps the folder and lists it in `left`; a new create with the same key then gets `registered_before` with «Открыть проект», writes nothing and leaves the removed registration as it is until `project.register` restores it with its old id; a crash after the PM's `role.remove` committed and before the undo item's mark, then the restarted cancel, ends `cancelled` without calling `role.remove` again; a cancel during the last start ends `cancelled` with the PM removed; a cancel after `done` gets `creation_finished`; (6) an account signed out between plan and start stops at `start` with `choose_account`, and the chosen account starts the PM after a new hash, with the role's account row replaced; a crash after the choice's admission and before the start, then a continue, starts the PM on the chosen account without asking again; (7) `folder` with `HEAD` moved after «Да» fails at `register` with `plan_changed` and registers nothing; an untouched `folder` stays byte-identical. |
| S5a-2 UI | The wizard on the real core (`App.tsx:238-239`), the path dialog folded into «Уже есть репозиторий», the clone choice shown as «скоро»; role options from `account.list` and the limits the accounts screens already read, model as free text; the «Команда» or «Один агент» choice; the plan step from `project.plan` with its problems and identity; «Да» with the `op_id` kept in the draft; the progress list; creation rows and the unfinished mark on Projects with their actions, «Выбрать аккаунт» included; waiting roles from `role.list` with «Запустить» and removal on the real «Агенты» tab (`CoreRoster.tsx:136` lists only tabs today); i18n in ru and en. Names as files it changes: `ui/e2e/desktop/real-core.js`, `scripts/desktop-e2e.sh` if needed, and a new `ui/e2e/new-project.spec.ts`. | implementation, 1,000-1,400 lines | S5a-1a merged for the stand-in core; S5a-1b merged for the desktop check | On CI, the desktop run (the built Tauri shell with the real core under `scripts/desktop-e2e.sh`, its scratch projects folder and fixture `claude`) goes through the wizard at 390 and 1440 px with a different key per width (for example `e2e-new-390` and `e2e-new-1440`), so the second run never meets the first one's folder: each project appears in Projects, its folder holds `.git` with one commit carrying the trailer and ADE's fallback identity (the scratch home sets no Git identity, so none needs configuring), and its «Агенты» shows ПМ working and Разработка waiting, read from `role.list`; screenshots of each step and of the result. `new-project.spec.ts` on the stand-in core shows a failed start with «Выбрать аккаунт» and the re-approved plan, a retry that ends `done`, a cancel with the folder listed in `left`, `plan_changed` with the new plan, `registered_before` with «Открыть проект», the single-agent path, keyboard-only use and no horizontal overflow at 320. |

S5a-1 as one card would be 1,900 to 2,500 lines after the recovery and cancel rules, so it is split. S5a-1a comes first and fixes the wire; S5a-1b and the stand-in part of S5a-2 can then run in parallel.

Card S5a-3, clone from a URL:

- Accepted forms are `https://host/path`, `ssh://[user@]host[:port]/path`, and `user@host:path`. The core rejects passwords, HTTPS userinfo, queries and fragments before any write. The accepted URL is covered by `plan_hash` and saved as `remote.origin.url`. Planning performs no network request.
- The supervised clone runs without a terminal and with closed input. It clears inherited `GIT_*` variables, disables askpass and interactive Git credential collection, and accepts HTTPS and SSH transports. It uses the owner’s configured Git credential helper. OpenSSH runs in batch mode using the SSH agent and the default known-hosts files. A failure that needs authentication or host confirmation returns `git_failed` with `details.reason: "clone_auth_required"`. The wizard tells the owner to clone in a terminal tab and choose the resulting folder.
- For HTTPS, libcurl 8.16 and newer honor ADE’s empty `NETRC` location. Older Git/libcurl builds may also use the owner’s existing `.netrc`.
- Clone has an overall cap of one hour for transfer and checkout. HTTPS aborts after 120 seconds below 1,024 bytes per second (`http.lowSpeedLimit` and `http.lowSpeedTime`). SSH allows 30 seconds to connect and sends an encrypted keepalive every 30 seconds without data, disconnecting after four unanswered probes. An SSH server that answers probes can keep working up to the overall cap. The cap returns `timeout` with `details.phase: "clone"`. A timeout reported by the Git transport returns `git_failed` with `details.reason: "clone_timeout"`. Both show the terminal hint and offer `retry` and `open_as_folder`.
- Clone stdout is discarded. Failures with a Git exit status keep it and up to 2 KiB of stderr with the URLs reduced to their hosts before the final cut.
- The `clone` substep uses the recovery rules of section 7.2 and the Git process fence of core-ipc 4.4.8.
- A fixture: a repository served over HTTPS by the test loopback, with cases for a URL with a token, a prompt, a transport stall, the overall clone deadline, and a clone interrupted after it wrote into the target.

## 12. Points the owner's answer can change

| Point | S5a default | Where it changes |
| --- | --- | --- |
| Four steps, their order and their questions | as `wizard-nav.ts:6` | UI only; the parameters stay |
| A «Команда» or «Один агент» choice, and its default | the choice in the agents step, default `team` | UI default; `agent_mode` exists |
| PM and Разработка always in a team | both fixed | UI; the `pm` rule of 2.1 if the PM becomes optional |
| Which roles start at once | the PM, or the single agent | UI default; `roles[].start` exists |
| What the PM is told at its start | its introduction (1.1), through `roles[].prompt` | S5b's setup brief |
| Clone from a URL | «Клонировать по ссылке» in the code step | sections 3 and 11 |
| Branch `main`, an empty first commit with ADE's trailer, his identity or ADE's | as section 3 | this contract, section 3 |
| Cancel deletes nothing on disk | as section 7.4 | this contract, section 7.4 |
| Price before «Да» | hidden until S4 | S4 |

## 13. Sources read on 2026-12-11

- `ui/src/wizard/NewProject.tsx`, `ui/src/wizard/wizard-nav.ts`, `ui/src/i18n/ru.ts` (`wizard`), `ui/src/team/roles.ts`, `ui/src/team/team-source.ts`, `ui/src/core/NewProject.tsx`, `ui/src/core/SingleAgent.tsx`, `ui/src/core/CoreRoster.tsx`, `ui/src/App.tsx`, `ui/src/data/core-source.ts`, `ui/src/data/projects-source.ts`.
- `crates/ade-core/src/projects/sandbox.rs`, `crates/ade-core/src/pty/lifecycle/roles.rs`, `crates/ade-core/src/store/entities.rs`, `crates/ade-core/src/wire/projects.rs`, `crates/ade-core/src/store/database.rs` (schema version 6), `crates/ade-core/src/git/runner.rs`, `crates/ade-core/src/git/operation.rs`, `crates/ade-core/src/supervisor/mod.rs`, `scripts/desktop-e2e.sh`.
- `docs/contracts/core-ipc.md` 2.8, 4.1, 4.3, 4.4.3-4.4.8, 4.6, 13; `adapters.md` 1, 8, 9; `accounts.md` 3.1-3.4, 4.4, 5.4; `platform.md` 4.1-4.4, 4.7.
- `contracts/core-ipc/common.schema.json`: `adapter_start_args`, `AdapterRole`, `AdapterPrompt`, `Slug`.
- The earlier new-project design behind the wizard: one «Да» bound to a plan fingerprint, a changed plan needing a new «Да», continue without duplicates, a cancel that deletes no folder. Its tooling outside ADE does not carry over: ADE does not depend on Orca, and the PM's own setup is S5b.
- The review of this contract, round 1 (findings B1-B7, N1-N2) and the lead's decisions on them.
- [git-init](https://git-scm.com/docs/git-init) (`-b`, `--template`), [git-commit](https://git-scm.com/docs/git-commit) (`--allow-empty`, `-m` paragraphs as trailers), [git environment variables](https://git-scm.com/docs/git#_environment_variables) (`GIT_DIR`, `GIT_OBJECT_DIRECTORY`, `GIT_CONFIG_NOSYSTEM`, `GIT_CONFIG_GLOBAL`, `GIT_TERMINAL_PROMPT`), [gitcredentials](https://git-scm.com/docs/gitcredentials#_requesting_credentials) (`GIT_ASKPASS`, `core.askPass`, `SSH_ASKPASS`).

### Memory files in a creation plan

An owner connection with `project_memory_discovery` can pass `args.set_up_memory: true` to
`project.plan` and `project.create`. Without the negotiated feature, either request refuses a
true value with `invalid_argument` at `/args/args/set_up_memory`. An omitted or false value
preserves the existing behavior. For a new checkout created by ADE with eligible Claude Code
roles, the plan lists `team/TEAM.md`, `team/<role>/CORRECTIONS.md` and
`team/<role>/SESSION-STATE.md` in `memory_files` before
approval. Each row contains the project-relative path, exact UTF-8 template contents, kind and,
for a role file, its role key. The list participates in the plan hash. An existing checkout,
pre-existing target or clone receives no memory writes.

Approving Create authorizes the listed paths and templates. Continue and
`project.create_choose_account` use the exact memory paths and contents stored in that approved
plan, including when called from a connection without `project_memory_discovery`. Answers to
such a connection omit `memory_files` and use the hash of the complete plan.

After the new repository's usual empty initial commit and before starting roles, ADE
exclusively creates the files. The roles
step journals that progress and saves the project and role paths with their provenance in one
transaction before the starts. It adds the rules path once and fills a live role's paths only
when both are empty. Existing settings and removed roles keep their saved state. If the project
moves or is removed before connection, the creation finishes as failed. The files remain
untracked. A retry accepts an already journaled file only if its bytes still equal the approved
template. A collision or changed file stops the
creation with the affected path. Existing files are preserved. Generated roles with memory on
get the paths for recording corrections and current work in their launch instructions.
