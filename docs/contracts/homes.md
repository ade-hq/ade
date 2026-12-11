# ADE homes contract: skills, rules, MCP, hooks and memory in client homes (S11)

Task ADE-97, 2026-12-11, stage S11. Contract only: no product code, no schema change. Every S11 implementation card in section 7 builds against it.

Ownership. This contract owns who writes the generated files in a client home, how ADE generates and activates them, which files ADE writes per client, the hooks ADE needs in a home for itself, the bundled Basic Memory process, the import of an existing home, and the S11 card list. `docs/contracts/accounts.md` owns the account record, the homes, the `projection` field and its handover rule (2.5), and the launch environment (3.2); this contract fills in what `projection: ade` means. `docs/contracts/adapters.md` owns the per-launch files an adapter passes (2.2, section 3, section 4); they are not projection and this contract does not change them. `docs/contracts/platform.md` owns paths, the secret store and atomic file primitives.

Words. "Client" and "home" as in accounts.md. "Source" is ADE's versioned Rulesync input (1.6). "Projection" is the set of files and keys ADE generates from one source revision for one account's home. "Target" is one thing a projection writes: a whole file, a whole skill directory, or one key path inside a file the client also writes ("mixed file"). "Canonical target" is the target's path with every symbolic link resolved. "Generator" is any program that writes generated configuration into a home: Rulesync run by the owner, another agent manager, or ADE. "Must" binds the implementation. "My inference" marks a conclusion the cited source does not state.

Decisions that bind this contract:

- Decision 45 (accounts.md, adapters.md): no sandboxed homes. The sandbox-home paragraphs of the build plan's S11 section have no card.
- adapters.md 2.2, amended with this contract: an adapter never edits a home's configuration; only this contract's projection writes there, and only inside the owning scopes and approvals of 1.1.
- accounts.md 2.5, amended with this contract: an adopted home is handed over target by target, and `confirm_sole_writer` covers the targets handed over.
- The first answer is always "write nothing": every home ADE did not create starts at `projection: external` or `none` (accounts.md 2.5) and stays there until the owner hands targets over (1.5).

Every vendor and Rulesync fact carries a short source name of section 10, all read on 2026-12-11.

## 1. Ownership of a home's generated files

### 1.1 Canonical targets, owning scopes and approvals

The unit of ownership is the canonical target, not the home. Two homes can share a target through a link: the reference setup (section 6) has Claude Code profiles whose `skills`, `rules` and `hooks` entries are links into the plain `~/.claude`, so a skill written "into the profile" lands in `~/.claude/skills`. So:

- Before attributing or writing anything, ADE resolves every target path with `Paths::canonicalize` (platform.md).
- Each canonical target has exactly one owner: `ade`, `external` (a generator other than ADE) or `unknown` (a file nobody claims). `unknown` is treated as `external`.
- ADE writes a target only when its owner is `ade`, and never writes through a link: a write opens the canonical path, and an entry that is a link at write time stops the write (`projection_failed`, `reason: "link"`).
- A key path is a target of its own. One generator can own `mcpServers.<name>` in `~/.claude.json` while the client owns everything else in that file.

Each canonical target also lies in exactly one owning scope, which names the approval an ADE write there needs:

| Scope | What it covers | ADE writes there only after | Never covered by |
| --- | --- | --- | --- |
| Created home | Everything under a created home, `<data>/accounts/<client>/<account id>/` (accounts.md 2.4), that section 2 lists for created homes. Claude Code's `.claude.json` is inside such a home, since its launches set `CLAUDE_CONFIG_DIR` [cc-claude-directory]. | The owner's one consent for created homes (O-1), then the creation of the home | |
| Adopted home | Targets inside the folder of an adopted home (`~/.claude`, `~/.codex`, `~/.qwen`, `~/.gemini/antigravity-cli`, or another registered folder) | Its handover: in an adoption (1.5), or later one named target at a time through the same dialog | The created-home consent |
| Plain-home sidecar | `~/.claude.json`, which belongs to the plain Claude Code home but lies beside `~/.claude` and also holds the client's account and UI state [cc-claude-directory] | Its handover in an adoption of the plain Claude Code home, on a row that says the file lies outside `~/.claude` | The created-home consent |
| User-shared | `~/.agents/skills/`, read by every Codex home and by Qwen Code [cx-src `host_roots.rs`; qw-skills]; `~/.gemini/GEMINI.md` and `~/.gemini/config/`, read by the Antigravity CLI, App and IDE [ag-rules; ag-mcp; ag-skills] | Its handover in an adoption, on a row that names every client and app that reads it | The created-home consent |
| Codex trust keys | `hooks.state."<key>".trusted_hash` in a Codex home's `config.toml`, for ADE's two keys only (3.2) | The hook dialog of 3.2, per home, each time the two definitions change | The created-home consent and every handover |

So a created home's projection never writes a sidecar or user-shared path: section 2 maps Rulesync's `.agents/skills/` into the created Codex home's own `skills/`. A target in none of these scopes is never written. The manifest (1.6) records each target's scope and the approval that covers it; a target without one stops the projection with `projection_failed` (`reason: "not_approved"`).

Two accounts that reach the same canonical target through a link: the account whose folder holds the canonical path owns it, and the linked account lists the target as `external`, naming that account.

### 1.2 What ADE writes, by home class

`origin` and `projection` are the account fields of accounts.md 1.3 and 2.5.

| Home class | ADE writes | Drift check and rollback | Per-launch files of adapters.md and the memory server (section 4) |
| --- | --- | --- | --- |
| `created` + `ade` (a home ADE made, accounts.md 2.4) | Every target of section 2 in the created home (1.1); ADE's two Codex trust keys after the hook dialog | yes | yes |
| `adopted` + `ade` (1.5) | Exactly the targets handed over, which can include sidecar and user-shared rows the owner approved; ADE's two Codex trust keys after the hook dialog, only where `hooks.json` was handed over; nothing else | yes | yes |
| `adopted` + `external` ("Keep existing generator", the default with any hint) | nothing | no | yes |
| `adopted` + `none` (the owner manages it by hand) | nothing; projection changes are shown as proposals | no | yes |

"Nothing" is literal: no file, no key, no trust record, no overlay of the source, no drift correction, no rollback. The per-launch files of adapters.md (the `--settings` file, Qwen's system defaults file, Antigravity's workspace plugin) are the adapter's, live in `generation_dir`, and are deleted when the generation ends; they are not projection and stay in every class. Section 4's memory server is per launch too, except in Codex (2.2), and only where the owner turned memory on for the project.

### 1.3 Detecting an existing generator

accounts.md 2.5 records hints on the account candidate. What Rulesync v46.0.0 does decides what a hint is:

- Global mode writes under one base directory: `getOutputRootsInLightOfGlobal` returns `[getHomeDirectory()]`, which reads `HOME_DIR` and otherwise `os.homedir()`, that is `$HOME` on Linux [rs-src `config-resolver.ts`, `file.ts`]. `outputRoots` and `--output-roots` do not apply in global scope; only five tools with their own home variable (Hermes, Kimi Code, deepagents, oh-my-pi, Kiro CLI) are redirected [rs-cli "Tool home overrides"], none of the four ADE clients. So a global run reaches the plain homes under whatever `HOME_DIR` or `HOME` its own environment names, and any other home only through a link. The detector cannot see that environment; it uses ADE's own `HOME` and records that assumption on the hint.
- Project mode writes under `outputRoots`, a list or a map per target, each resolved against the run's working directory [rs-src `config-resolver.ts`]. A root can be the home directory itself [rs-cli, "files in a project whose output root is the home directory"], which puts Rulesync's project layout under `~`, including `~/.claude/` and `~/.codex/`. The detector resolves a relative root against the configuration file's folder (my inference about where such a source is run) and attributes each project-layout path of the listed targets that lands in a client home.
- A global source need not say `"global": true`. Rulesync applies `--global` from the command line as well as from the file [rs-global "Note"], and the reference setup's `rulesync.jsonc` has no `global` key (section 6). A source that names a client's target is a hint for that client's plain home whether or not its file says `global`.

accounts.md 2.5 is amended accordingly with this contract.

Hints the detector looks for, reading names, kinds and link targets only, and the listed keys of a Rulesync configuration file:

| Hint | Where | What it attributes |
| --- | --- | --- |
| Rulesync source | A directory holding `rulesync.jsonc` (or `rulesync.json`) next to a `.rulesync` directory, looked for in `$XDG_CONFIG_HOME/rulesync` (`~/.config/rulesync`), `~/.aiglobal` (the docs' example name [rs-global]), the selected project's root, and any folder the owner names. The detector reads only `targets`, `features`, `global`, `outputRoots`, `inputRoot`, `inputRoots`, `delete`, `preserveUnmanagedRuleContent`, `preserveUnownedMcpServers` and `preserveUnownedHooks`, with a JSONC parser that keeps no other value. It never opens a file under `.rulesync/`. | For each listed target and feature (`"*"` lists all): with `global: true` or no `global` key, the global-layout paths of section 2 under `$HOME`; with `outputRoots`, the project-layout paths under each resolved root that land in a client home. Owner `external`. |
| Rulesync fence | A root rules file (`CLAUDE.md`, `AGENTS.md`, `QWEN.md`, `GEMINI.md`) holding the line `<!-- Generated by Rulesync -->`, which appears only with `preserveUnmanagedRuleContent` [rs-global "Keeping hand-written content"]. The detector checks for that exact line and keeps nothing else. | That file, owner `external` |
| Rulesync hooks lock | A file named `.rulesync-hooks-lock.json` beside a hooks file (`~/.claude/`, `~/.codex/`, `~/.qwen/`), which Rulesync writes with `preserveUnownedHooks` [rs-config `preserveUnownedHooks`]. Name only; never opened. | That hooks file or `hooks` key, owner `external` |
| Link | An entry of the home that is a symbolic link | The link's canonical target, attributed to the account whose folder holds it (1.1) |
| Unclaimed file | A file or directory at a target path that no manifest of ADE lists | That path, owner `unknown` |

No hint proves that no other generator exists, as accounts.md 2.5 says. A manager's own marker files and folders (for example `.orca-managed-home` in another manager's Codex homes) are unknown names to ADE and are not read: ADE knows no other tool's layout (accounts.md 2.2), and such a home is covered by the "Unclaimed file" row.

### 1.4 Keep existing generator

The default whenever a hint exists, and the only choice offered for a target owned through a link by another home. The account keeps `projection: external`. ADE writes nothing in the home (1.2), so the home keeps receiving its existing source exactly as before. Folder and hook trust stay the vendor's interactive steps, done by the owner in the client. What the owner still gets from ADE in such a home: the per-launch adapter files of adapters.md and, where turned on, the memory server of section 4.

### 1.5 Adopt existing source

Adoption hands chosen targets over to ADE, in place. Targets the owner does not choose stay with their writer. Card S10-n (accounts.md 8) carries the account side; S11 carries the steps:

1. Preview. ADE lists, from names only: the source's targets and features, its skills (directory names), rules (file names), MCP servers (names), and per home the canonical targets the old generator writes, each with its kind (file, skill directory, key path), its scope (1.1), its size and content hash, and for sidecar and user-shared rows every client and app that reads it. Before any hash, each listed path and its resolved target pass the credential guard of section 5. An entry the guard refuses is shown by name and never opened, and its target cannot be handed over while the entry is there.
2. Choice. The owner ticks the targets to hand over. Nothing is ticked in advance.
3. Import into ADE's source (1.6): the portable parts of the Rulesync input tree (`rules/`, `skills/`, `mcp.jsonc`, `hooks.jsonc` when present), each path through the checks of section 5, credential exclusion included. Items S11 does not project (1.7 step 3), MCP servers with a literal secret, and folders Rulesync does not define (the reference setup has `antigravity/` and `projects/`) are listed as not imported and stay in the owner's source. Hooks from the source are imported disabled (3.4).
4. Parity in scratch. ADE generates the imported revision with its pinned Rulesync (1.7) and compares the output with the chosen live targets: content hash for files and directories (under the same guard), value for key paths. Every difference is listed with its path; a version difference between the owner's Rulesync and ADE's pinned one shows up here, not after the first write. The owner approves the list or stops.
5. Handover. The owner stops the old generator from writing the chosen targets: removes them from its configuration, or stops running it. ADE cannot stop a wrapper script or a scheduled run, and says so. The owner then confirms in the same dialog, which sends `account.update` with `projection: ade` and `confirm_sole_writer: true`. accounts.md 2.5 reads that confirmation as "no other tool writes the targets handed over"; the core stores the list of handed-over targets with it.
6. Adopted manifest. ADE records the chosen targets' content hashes as manifest 0, owner `ade`, with the revision imported in step 3. It writes nothing yet.
7. First projection. Only now, and only into the targets of manifest 0, through 1.7 and 1.8. A later run of the old generator over such a target is a foreign write (1.9).

A later handover of one more target (for example `mcp_servers.ade-memory` in an adopted Codex home, section 4) uses the same dialog for that one target: preview row, confirmation, manifest entry. ADE's own Codex hooks and trust keys are never part of an adoption; they follow 3.2.

The original source and every credential stay where they were; adoption copies, it never moves. Undo is two different actions:

- «Перестать управлять» sets `projection: none`. ADE writes nothing more and leaves every file as it is; the manifests stay for reference.
- «Откатить» writes an earlier version, under the conditions of 1.10.

### 1.6 Source, revisions and manifests

- Source. One Git repository in `<data>/source/` (`~/.local/share/ade/source` on Linux, platform.md 4.2) in Rulesync's input layout (`.rulesync/` plus ADE's own `rulesync.jsonc`, 1.7). Each approved change is one commit, the revision. The core makes the commits through its own Git operations (core-ipc.md); nothing runs Rulesync against the repository's working tree except the generation of 1.7.
- Accepted items. A revision is accepted only when none of its items asks for an output S11 does not project (1.7 step 3): a rule with `claudecode.channel` or `qwencode.channel`, a skill with `claudecode.scheduled-task: true`, or a `qwencode` block in `mcp.jsonc`. Such an item is listed as "not supported in S11" and stays out of the source.
- Manifest. One file per account and completed projection, `<data>/projection/<account id>/<n>.json`, written last as the commit point of 1.8. Each entry: the canonical target, its kind (`file`, `dir`, `key`), the key path for `key` (segments from the document root, as Rulesync's plan writes `keyPath` [rs-cli "JSON output" plan]), the content hash, the file mode, the scope and approval of 1.1, the source revision, and the owner. The content hash is SHA-256 of the bytes (`file`), of the sorted list of relative path, mode and SHA-256 of each regular file (`dir`), or of the value's canonical JSON serialization (`key`). A file or directory is hashed only after each of its paths and their resolved targets passed the credential guard of section 5 (1.9). A manifest holds hashes only, never content, including for `external` targets, and no size or modification time. The core keeps the last five manifests per account and every manifest a rollback names.

### 1.7 Generation in scratch

ADE never runs Rulesync against a real home. Each projection starts here:

1. Run. A fresh private directory `<state>/projection-scratch/<account id>/<n>/` (`Paths::ensure_private_dir`). From a checkout of the revision, ADE runs its pinned Rulesync (1.11) with `HOME` and `HOME_DIR` both set to the scratch directory (global mode follows `HOME_DIR`, else `HOME`, 1.3) as `rulesync generate --global --targets <one client target> --features <the account's approved features> --json`. There is no `--delete`: at v46.0.0 it is a switch without a value [rs-src `program.ts`], and leaving it out keeps the orphan sweep off. ADE's `rulesync.jsonc` sets `delete: false`, `preserveUnmanagedRuleContent: false`, `preserveUnownedMcpServers: false` and `preserveUnownedHooks: false`. The scratch directory starts empty, so there is nothing to preserve, and with hook preservation off Rulesync writes no `.rulesync-hooks-lock.json` [rs-config]. ADE merges keys itself (1.8).
2. Plan. The run's JSON document carries its plan, version 4 at v46.0.0, with operations `write` or `delete` of a `file`, `directory` or `key` with a `keyPath` [rs-cli]. Rulesync asks consumers that authorize operations to refuse a version they do not know; ADE does: another version stops with `projection_failed` (`reason: "plan_version"`).
3. Classify every scratch path and plan operation:
   - projected: a row of section 2 for the client;
   - bookkeeping: `.rulesync-hooks-lock.json` beside a hooks file; never projected, and with step 1's settings never written;
   - unsupported: documented outputs S11 does not project, which come only from items 1.6 refuses: Claude Code's `.claude/loop.md` (a rule with `claudecode.channel: loop`), `.claude/output-styles/<name>.md` (`claudecode.channel: output-style`) and `.claude/scheduled-tasks/<name>/SKILL.md` (a skill with `claudecode.scheduled-task: true`); Qwen Code's `.qwen/output-styles/<name>.md` (`qwencode.channel: output-style`) and the top-level `mcp` key of `.qwen/settings.json` with its `allowed` and `excluded` server lists [rs-formats; rs-src `qwencode-mcp.ts`]. Found here, one stops the projection with `unsupported_source`, naming the source item;
   - anything else: `unexpected_output`.
   No symbolic link may appear in the scratch tree (`link`). Every MCP `env`, `headers` and auth field must be a reference by name (section 5); a literal value stops the projection (`literal_secret`) and is not logged.
4. Translate into ADE's targets. Write authority comes from the rows of section 2, never from the plan's granularity; the plan only says which scratch files the run wrote. Files and skill directories map one to one to the home paths of section 2 (for example `<scratch>/.agents/skills/<name>/` to `<codex home>/skills/<name>/`). For a row that owns keys in a mixed file, ADE reads the scratch file the row names and extracts only the row's keys: one target per server under an MCP map (`mcpServers.<name>`, `mcp_servers.<name>`), the whole `hooks` key of Claude Code's and Qwen Code's `settings.json`, and the hook named `rulesync` in Antigravity's `hooks.json`. That holds whatever the plan says about the file:
   - files in Rulesync's shared-config registry (`.claude/settings.json`, `.codex/config.toml`, `.qwen/settings.json`) appear as a `write` of the whole file followed by `key` operations, and a key Rulesync owns outright (`["mcp_servers"]`) is listed whole however little of it changes [rs-cli];
   - Claude Code's global `.claude.json` and Antigravity's `.gemini/config/mcp_config.json` and `.gemini/config/hooks.json` are not in that registry and appear only as whole-file writes [rs-src `feature-processor.ts` `writeAiFiles`, `shared-config-gateway.ts`, `antigravity-hooks.ts`].
   ADE never writes a mixed file whole. The `$schema` editor pointer is dropped; any other key in such a scratch file is `unexpected_output`. A target the active manifest lists as ADE's that the scratch output lacks becomes a deletion; the scratch run itself reports none, since it starts empty.
5. Select. On a created home every translated target stays. On an adopted home only the targets handed over stay (manifest 0 and later handovers, 1.5): the servers, keys, files and skill directories the owner chose. Every other generated target, for example a second MCP server of the same map or a skill he did not hand over, is dropped here and recorded in the projection's report as left to its existing writer. Its live value is never touched, since ADE merges only its own keys (1.8).
6. Approve. Every remaining target must lie in a scope with its approval (1.1), else `not_approved`.

### 1.8 Writers and activation

Besides ADE, three writers realistically change a target:

- the client itself, while a process of that home runs: Claude Code, Codex and Qwen Code rewrite their own mixed files (`.claude.json`, `settings.json`, `config.toml`) as they work;
- the old generator after an adoption: a wrapper or a scheduled run;
- the owner, editing a file by hand.

ADE adds no locks. It keeps the client out by timing and finds the other two by content:

- Client stopped. ADE activates a projection, a rollback, a resolution (1.9), a trust write (3.2) or a journal recovery for an account only while no process of that home runs: no live ADE generation on the account, and no process of the client's program whose home is this one. A process's home is the value of the client's home variable in its environment, or the plain home when the variable is absent; on Linux the core reads that one variable from `/proc/<pid>/environ` in memory and keeps nothing else. While one runs, the projection waits with the reason `client_running`, the account shows «Применится, когда клиент закроется», and the core retries when the account's generations end and at each check of 1.9.
- Content, not metadata. Every comparison hashes content. Size and modification time are never trusted.

Activation of a projection that passed 1.7:

1. Check. Each target's current content hash must equal its expected pre-image. For a projection or a rollback that is the active manifest's entry, or absence for a new target. For a resolution (1.9) it is, for each paused target, the hash the owner reviewed (absence for a removed one), and the active manifest's entry for every other target. Anything else is a foreign write (1.9), and nothing is written.
2. Journal. Before the first rename, `<data>/projection/<account id>/journal` records per target the pre-image hash and bytes (for a key target, the key's value) and the post-image hash. The pre-image bytes live only until the commit.
3. Activate, target by target. Right before each rename the core re-hashes the live target and requires the pre-image hash:
   - file: write a temporary file in the same directory, fsync, re-check, rename over the target;
   - skill directory: write the new directory beside it, re-check, exchange the two with one rename (`renameat2` with `RENAME_EXCHANGE` on Linux [man-renameat2]), remove the old one;
   - key target: read the mixed file, apply only ADE's key paths, write a temporary file, re-check that the live file still equals what was read, rename.
   A failed re-check stops the projection: that target becomes a foreign write, and the targets already renamed in this projection go back by the recovery rule below. An edit that lands between the last re-check and its rename, one system call later, is lost. ADE accepts that window, because the client is stopped and the other two writers act on a person's or a schedule's time.
4. Commit. Write the new manifest, then delete the journal.

Recovery, at core start or after a stop in step 3, for each journal target, with the client stopped:

- current content equals the post-image: ADE's write landed and nothing changed it since; the pre-image goes back through the same re-check;
- current content equals the pre-image: nothing to do;
- anything else: a foreign write (1.9). The pre-image is not used and the bytes stay.

An unfinished projection is always reverted, so the active manifest stays true. A target the new revision no longer produces is deleted only when the active manifest lists it as ADE's; Rulesync's own `--delete` sweep is never used, since it removes skills other installers placed [rs-global "`delete` and shared user-scope directories"].

### 1.9 Foreign writes and pausing

The core hashes every `ade` target of an account and compares it with the active manifest before every projection, rollback and resolution, at most once a minute while the accounts screen is open, and before a launch on that account. Before it hashes anything, each path in an ADE file or skill directory, and that path's resolved target, pass the credential guard of section 5. An entry the guard refuses (for example a `.env` file someone put into an ADE skill directory), or a symbolic link (ADE never writes one), is reported by name, never opened or followed, and pauses its target. A target that was changed, removed, gained an entry, or holds a refused entry is a foreign write:

- The account's projection state becomes `paused`, with the affected paths and the content hashes found. The bytes stay exactly as found: ADE does not overwrite, move or copy them.
- «Ждёт вас» shows one item per account, naming the paths and not their content. Launches on the account continue; only projection and rollback wait.
- The owner chooses «Взять изменения в источник» (ADE imports the changed targets into a new source revision through the checks of section 5, then projects it, so the manifest matches again) or «Вернуть версию adehq» (ADE shows the paths it will overwrite and writes the active manifest's revision back). A target that is a link at check time is treated as removed.
- A resolution applies only to the content the owner reviewed. Before acting, the core re-hashes the paused targets; if any differs from the hashes recorded at the pause, the resolution is refused, the pause is refreshed with the new paths, and the owner reviews again. Both choices then run through 1.8 with the reviewed hashes as the pre-images of the paused targets (1.8 step 1), with the same last re-check and journal. A target holding a refused entry offers neither choice: it stays paused until the owner removes the entry, then ADE hashes it and the owner reviews again.

Wire additions for card S11-b: `AccountProjectionState` (`ok`, `waiting`, `paused`, `failed`) with `paths` and `reason` on the account record, `account.projection.get`, `account.projection.apply`, `account.projection.rollback`, `account.projection.resolve` (`take_changes` or `restore`, with the pause it answers), the event `account.projection.updated`, and the error `projection_failed` with the reasons named in 1.1, 1.7 and 1.8.

### 1.10 Rollback

Rollback projects an earlier manifest's revision through 1.7 and 1.8. It runs only when:

- the account is not paused (a paused account is resolved first, 1.9);
- the chosen manifest is one the core kept (the last five, and any a rollback names);
- the earlier revision still passes 1.7 with the pinned Rulesync;
- every current target equals the active manifest (1.8 step 1), and the client is stopped.

It touches only targets the active or the chosen manifest lists as ADE's: a target added since the chosen manifest is deleted, one removed since is restored. It never restores the old generator's output on an adopted home: manifest 0 records hashes, not content, so the oldest version ADE can restore is the first revision it projected. Rollback is not «Перестать управлять» (1.5): that one writes nothing.

### 1.11 Pinned Rulesync

ADE ships Rulesync v46.0.0 (tag published 2026-12-10 11:19 UTC), MIT licensed [rs-license], as the npm package with its registry integrity, run by the Node runtime S10's installer card provides. It is ADE's own copy: ADE never calls a Rulesync the owner installed, and never changes his. An update of the pinned version is a card of its own that re-runs the parity fixtures of section 7.

## 2. Projection per client

Rulesync's support for the four targets at v46.0.0 [rs-tools], where "global" is Rulesync's user-scope mode, the one ADE uses:

| Client | Target | rules | ignore | mcp | commands | subagents | skills | hooks | permissions |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| Claude Code | `claudecode` | project, global | project | project, global | project, global | project, global | project, global | project, global | project, global |
| Codex | `codexcli` | project, global | | project, global | global | project, global | project, global | project, global | project, global |
| Qwen Code | `qwencode` | project, global | project | project, global | project, global | project, global | project, global | project, global | project, global |
| Antigravity CLI | `antigravity-cli` | project, global | project | project, global | project, global | project, global | project, global | project, global | global |

S11 projects four features: `rules`, `skills`, `mcp` and reviewed `hooks` (the build plan's "skills, rules, reviewed hooks and MCP definitions"), without the extra channels 1.7 step 3 lists. Commands, subagents, ignore and permissions are not projected in S11. OpenCode, the fifth target of the reference source, is not projected until its adapter qualifies (the build plan's S10 table); its targets stay with the owner's generator.

Mechanisms, as the task names them:

- **Overlay**: files outside every home, owned by ADE, that a launch through ADE names with a flag or variable. Nothing in the home changes; only launches through ADE's launcher (role tabs and ADE shell tabs, accounts.md 3.3) see it.
- **ADE file**: a whole file or skill directory that ADE alone writes, recorded in the manifest with its scope and approval (1.1).
- **ADE keys**: named key paths in a mixed file; the client's and the owner's other keys are never touched.
- **Proposal**: ADE shows the exact change; the owner applies it with his own generator or by hand.

In the tables, "Rulesync global output" is the path under the scratch `HOME` (1.7), and "Home path" is where ADE writes it: under `<data>/accounts/<client>/<account id>/` in a created home (accounts.md 2.4), and at the same path in place in an adopted plain home. The "Adopted, `ade`" column applies only to targets handed over (1.5); a row in a sidecar or user-shared scope says so.

### 2.1 Claude Code

Home: `CLAUDE_CONFIG_DIR` or `~/.claude` (accounts.md 1.2); `.claude.json` lies inside the home when the variable is set and beside `~/.claude` otherwise [cc-claude-directory].

| Feature | Rulesync global output | Home path (created / adopted plain) | Created home | Adopted, `ade` | Kept or `none` |
| --- | --- | --- | --- | --- | --- |
| Root rules | `.claude/CLAUDE.md` [rs-formats "Claude Code root file note"] | `<home>/CLAUDE.md` / `~/.claude/CLAUDE.md` | ADE file | ADE file | nothing |
| Other rules | `.claude/rules/<name>.md` [rs-formats line on global non-root rules] | `<home>/rules/<name>.md` / `~/.claude/rules/<name>.md` | ADE file, per file | ADE file, per file | nothing |
| Skills | `.claude/skills/<name>/` | `<home>/skills/<name>/` / `~/.claude/skills/<name>/` | ADE file, per skill directory | ADE file, per skill directory | nothing |
| MCP servers | `.claude.json` `mcpServers.<name>` [rs-formats MCP block note] | `<home>/.claude.json` / `~/.claude.json` | ADE keys, per server | ADE keys, per server; plain-home sidecar scope | nothing |
| Reviewed hooks | `.claude/settings.json` `hooks` | `<home>/settings.json` / `~/.claude/settings.json` | ADE keys (`hooks`; a hook another program adds there is a foreign write) | ADE keys | nothing |
| Not projected in S11 | `.claude/loop.md`, `.claude/output-styles/`, `.claude/scheduled-tasks/` (1.7 step 3) | none | refused at revision time | refused | nothing |
| ADE's own hooks and status line | none | none: per-launch `--settings` file (adapters.md 4.1) | overlay | overlay | overlay |
| Memory server | none | none: per-launch `--mcp-config <generation_dir>/claude-mcp.json` [cc-cli `--mcp-config`] | overlay | overlay | overlay, if turned on |

What the owner sees in Claude Code: the projected skills in `/skills` and the `/` menu, the rules as loaded memory, the MCP servers in `/mcp`, the reviewed hooks in `/hooks`, and in launches through ADE the `ade-memory` server where memory is on. Personal skills win over a same-named project skill [cc-skills "Resolve skills that share a name"].

Claude Code also offers a full overlay without touching the home: `--add-dir <dir>` loads `<dir>/.claude/skills/` and, with `CLAUDE_CODE_ADDITIONAL_DIRECTORIES_CLAUDE_MD=1`, `<dir>/CLAUDE.md` and `<dir>/.claude/rules/*.md` except path-gated rules [cc-skills "Load skills from a directory outside the project"; cc-memory "Load from additional directories"]. S11 does not use it for the source: a personal skill of the same name wins and the added one is renamed with a prefix [cc-skills], so an overlay cannot update a skill the home already has. It stays available for a later "only in ADE sessions" choice (O-3).

### 2.2 Codex

Home: `CODEX_HOME` or `~/.codex` (accounts.md 1.2).

| Feature | Rulesync global output | Home path (created / adopted plain) | Created home | Adopted, `ade` | Kept or `none` |
| --- | --- | --- | --- | --- | --- |
| Rules (root and folded non-root rules) | `.codex/AGENTS.md` [rs-formats "Codex CLI note"] | `<home>/AGENTS.md` / `~/.codex/AGENTS.md` | ADE file | ADE file | nothing |
| Skills | `.agents/skills/<name>/` [rs-formats "Takt-driven Codex note"] | `<home>/skills/<name>/` / `~/.agents/skills/<name>/` | ADE file, per skill directory | ADE file, per skill directory; user-shared scope | nothing |
| MCP servers | `.codex/config.toml` `mcp_servers.<name>` | `<home>/config.toml` / `~/.codex/config.toml` | ADE keys, per server | ADE keys, per server | nothing |
| Reviewed hooks and ADE's own hooks | `.codex/hooks.json` [rs-formats Codex hooks note] | `<home>/hooks.json` / `~/.codex/hooks.json` | ADE file: ADE's two entries first, reviewed hooks after (3.2) | ADE file, when `hooks.json` was handed over; ADE's two entries only after the hook dialog | ADE's two entries: proposal |
| ADE's hook trust | none | `<home>/config.toml` `hooks.state."<key>".trusted_hash` for ADE's two keys (3.2) | ADE keys, after the hook dialog | ADE keys, after the hook dialog, when `hooks.json` was handed over | none: the owner trusts in `/hooks` |
| `notify` and effort, if `-c` goes (adapters.md R3) | none | `<home>/config.toml` `notify` and `[profiles.ade-effort-<level>]` | ADE keys | proposal | proposal |
| Memory server | none | `<home>/config.toml` `mcp_servers.ade-memory` (section 4) | ADE keys | ADE keys, after a handover of that key (1.5) | proposal |

Skills need care. Codex loads user skills from `$CODEX_HOME/skills`, which its source calls the "Deprecated user skills location ... kept for backward compatibility", and from `$HOME/.agents/skills` [cx-src `host_roots.rs`; cx-best-practices]. `~/.agents/skills` belongs to the OS user, not to a home: every Codex home and Qwen Code (its second personal root [qw-skills]) read it. So:

- In a created home ADE maps Rulesync's `.agents/skills/` to `<home>/skills/` and never writes `~/.agents/skills`.
- In the adopted plain home the target is `~/.agents/skills/<name>/` itself, because that is what Rulesync wrote there. It is a user-shared row: the preview says that every Codex home and Qwen Code on the machine see those skills.
- If Codex drops the deprecated root, per-home Codex skills end; risk R2.
- `config.toml` has no key for another skill root [cx-src `ext/skills/src/config.rs`]. The app-server's `skills/extraRoots/set` sets extra roots for its own process "without persisting them" [cx-app-server], so it does not reach an interactive `codex`.

What the owner sees in Codex: the skills in `/skills` and the skill picker, the rules as `AGENTS.md`, the MCP servers in `/mcp`, and ADE's two hooks and the reviewed hooks in `/hooks`, ADE's two as trusted.

### 2.3 Qwen Code

Home: `QWEN_HOME` or `~/.qwen` (accounts.md 1.2). Qwen keeps its global directory, rules and skills under `QWEN_HOME` [qw-rules; qw-src `storage.ts` `getGlobalQwenDir`]; that `QWEN.md` follows it too is my inference from the same function, checked by S11-c.

| Feature | Rulesync global output | Home path (created / adopted plain) | Created home | Adopted, `ade` | Kept or `none` |
| --- | --- | --- | --- | --- | --- |
| Root rules | `.qwen/QWEN.md` [rs-formats "Qwen Code note"] | `<home>/QWEN.md` / `~/.qwen/QWEN.md` | ADE file | ADE file | nothing |
| Other rules | `.qwen/rules/<name>.md` | `<home>/rules/<name>.md` / `~/.qwen/rules/<name>.md` | ADE file, per file | ADE file, per file | nothing |
| Skills | `.qwen/skills/<name>/` [rs-formats "Qwen Code skills note"] | `<home>/skills/<name>/` / `~/.qwen/skills/<name>/` | ADE file, per skill directory | ADE file, per skill directory | nothing |
| MCP servers | `.qwen/settings.json` `mcpServers.<name>` | `<home>/settings.json` / `~/.qwen/settings.json` | ADE keys, per server | ADE keys, per server | nothing |
| Reviewed hooks | `.qwen/settings.json` `hooks` | same file | ADE keys (`hooks`) | ADE keys | nothing |
| Not projected in S11 | `.qwen/output-styles/`; the `mcp` key with `allowed` and `excluded` (1.7 step 3) | none | refused at revision time | refused | nothing |
| ADE's own hooks | none | none: per-launch system defaults file (adapters.md 4.4) | overlay | overlay | overlay |
| Memory server | none | none: `mcpServers.ade-memory` in the same per-launch defaults file | overlay | overlay | overlay, if turned on |

The defaults file is the lowest settings scope, so a server of the same name in the owner's settings wins (my inference from the scope order of adapters.md 4.4). It could also carry `skills.directories`, which is "Merged as a union across settings scopes" and loads after `~/.qwen/skills/` and `~/.agents/skills/` [qw-settings `skills.directories`]; S11 does not use it for the source, for the reason given for Claude Code in 2.1.

What the owner sees in Qwen Code: the skills in its skill list, the rules in loaded context, the MCP servers in `/mcp`, the reviewed hooks in its hook list.

### 2.4 Antigravity CLI

Antigravity has one home, the OS user's `~/.gemini/antigravity-cli`, with no variable (accounts.md 1.2, 2.4), so there is no created Antigravity home and the created-home consent writes nothing for it. Several of its global files sit in `~/.gemini/config/` or are `~/.gemini/GEMINI.md`, which the Antigravity App and IDE read as well [ag-skills; ag-rules; ag-mcp]: those rows are user-shared (1.1), and a write there changes the App too.

| Feature | Rulesync global output | Home path | Scope | Adopted, `ade` | Kept or `none` |
| --- | --- | --- | --- | --- | --- |
| Root rules | `.gemini/GEMINI.md` [rs-tools Antigravity note] | `~/.gemini/GEMINI.md` | user-shared (App too) | ADE file | nothing |
| Other rules | `.gemini/config/rules/<name>.md` | `~/.gemini/config/rules/<name>.md` | user-shared (App too) | ADE file, per file | nothing |
| Skills | `.gemini/antigravity-cli/skills/<name>/` | `~/.gemini/antigravity-cli/skills/<name>/` | adopted home (CLI only [ag-skills]) | ADE file, per skill directory | nothing |
| MCP servers | `.gemini/config/mcp_config.json` `mcpServers.<name>` [rs-formats "Antigravity note"] | `~/.gemini/config/mcp_config.json` | user-shared (App and IDE too) | ADE keys, per server | nothing |
| Reviewed hooks | `.gemini/config/hooks.json` key `rulesync` [rs-formats Antigravity hooks note] | `~/.gemini/config/hooks.json` | user-shared | ADE keys (the generated hook name) | nothing |
| ADE's own hooks and status line | none | none: per-launch workspace plugin and `--settings` (adapters.md 4.5) | none | overlay | overlay |
| Memory server | none | none: the per-launch workspace plugin's MCP configuration | none | overlay, after S11-c records it | overlay, if turned on |

A workspace plugin can bundle skills, MCP servers, agents, rules and hooks, and its MCP tools are named `<plugin-name>_<server-name>` [ag-plugins]. adapters.md 4.5 recorded only its hooks firing from an added directory; S11-c records the MCP server from the same plugin before the memory row is offered.

## 3. Hooks ADE needs for itself

### 3.1 Which clients need a file in a home

| Client | ADE's hooks | Where they come from | Projected file needed | Trust step |
| --- | --- | --- | --- | --- |
| Claude Code | every event of adapters.md 6.2, the status line | per-launch `--settings` (adapters.md 4.1) | no | the owner accepts Claude Code's workspace trust dialog; until then `hooks_pending` |
| Codex | `notify` today; `SessionStart` and `PermissionRequest` for binding and approval state | `notify` per launch with `-c` (adapters.md 4.2); the two hooks from `$CODEX_HOME/hooks.json` | yes, for the two hooks | Codex's hook trust by hash (3.2) |
| Qwen Code | adapters.md 4.4's nine events | per-launch system defaults file | no | none: system-scope hooks run without approval (adapters.md 4.4) |
| Antigravity CLI | adapters.md 4.5's six events, the status line | per-launch workspace plugin and `--settings` | no | the owner answers the CLI's folder trust question; until then `hooks_pending` |

So Codex is the only client where ADE's own hooks need a file in a home, and only that file unblocks Codex session binding (adapters.md 5.2, O-2, S2-5).

### 3.2 Codex: the projected hooks and their trust

What Codex does at `rust-v0.177.1` [cx-hooks "Where Codex looks for hooks", "Review and trust hooks"; cx-src `discovery.rs`, `config_rules.rs`, `lib.rs`, `config_manager_service.rs`, `startup_hooks_review.rs`]:

- It reads user hooks from `$CODEX_HOME/hooks.json`; user and system hooks load in untrusted projects too.
- A non-managed hook runs only when it is enabled and trusted. A hook is enabled unless `hooks.state."<key>".enabled` is `false`, and trusted when `hooks.state."<key>".trusted_hash` in the user `config.toml` equals its current hash. The key is `<source path>:<event label>:<group index>:<handler index>`, with labels such as `session_start` and `permission_request`. The hash is a `sha256:` digest of the normalized event, matcher and handler (command, timeout, async, status message, context limit, failure policy), not of the script.
- The app-server's `hooks/list` returns for each hook its `key`, `eventName`, `matcher`, `handlerType`, `command`, `async`, `timeoutSec`, `statusMessage`, `additionalContextLimit`, `sourcePath`, `source`, `pluginId`, `enabled`, `isManaged`, `currentHash` and `trustStatus` (`managed`, `untrusted`, `trusted`, `modified`) [cx-src `HookMetadata.ts`]. Codex's own review screen trusts the listed key and hash it showed, through `config/batchWrite`.
- `config/batchWrite` applies the given edits to the user `config.toml` and refuses with a version conflict when `expectedVersion` no longer matches [cx-src `ConfigBatchWriteParams.ts`]. Before writing, it also rewrites every `hooks.state` entry whose `trusted_hash` joins a declaration hash and a plugin content hash with `/`, splitting it into `trusted_hash` and `trusted_content_hash`, including keys it was not asked to write [cx-src `config_manager_service.rs`].
- `hooks/list` is not read-only either. For an enabled plugin hook whose approval matches, listing can create a baseline file in `$CODEX_HOME/.hook-trust/`, one per plugin, named by a hash of the config path and the plugin id. That happens whether the approval is stored combined or as separate declaration and content hashes [cx-src `plugin_trust.rs` `migrate_legacy_trust`, `discovery.rs`]. Plugins are switched on per user in `config.toml` as `[plugins."<key>"]` with `enabled` [cx-src `plugin_edit.rs`].

When ADE may start `codex app-server` in a home:

- In a kept home (`external` or `none`), never for hooks: ADE calls no `hooks/list` there and detects ADE's entries from files only. The one app-server ADE runs in any Codex home is the account probe of accounts.md 1.5, which sends `initialize`, `account/read` and `account/rateLimits/read` and starts no thread. That those requests run no hook discovery, and so cannot write `.hook-trust`, is my inference from the request handlers; S11-b's fixture checks it.
- In a created or adopted home where ADE writes `hooks.json`, only when a file read shows no enabled plugin. The home's `config.toml`, read with the bounded parser of section 5 keeping only the `plugins` table's keys and `enabled` values, must have no plugin whose `enabled` is not `false`, and the home's `plugins/` folder must be absent or empty. Otherwise ADE starts nothing and uses the `/hooks` fallback, so the `.hook-trust` side effect cannot happen on ADE's account.

ADE's file. In every Codex home where ADE writes `hooks.json`, ADE's two entries come first in their event arrays, so their keys keep group index 0 whatever reviewed hooks follow:

```json
{
  "description": "adehq session binding. Managed by adehq; edits pause adehq's updates to this home.",
  "hooks": {
    "SessionStart": [
      { "hooks": [{ "type": "command", "command": "exec '<data>/bin/ade-hook' --ade-hook codex_hook SessionStart", "timeout": 5 }] }
    ],
    "PermissionRequest": [
      { "hooks": [{ "type": "command", "command": "exec '<data>/bin/ade-hook' --ade-hook codex_hook PermissionRequest", "timeout": 5 }] }
    ]
  }
}
```

- No matcher: `SessionStart` must report every source (`startup`, `resume`, `clear`, `compact`, `fork`) for the transitions of adapters.md 5.2, and `PermissionRequest` every tool.
- The forwarder prints nothing and exits 0 (adapters.md section 3). For `SessionStart`, plain stdout would become developer context; for `PermissionRequest`, no decision leaves Codex's normal approval prompt [cx-hooks `SessionStart`, `PermissionRequest`].
- The command starts with `exec`, so the shell Codex starts for the hook replaces itself with the forwarder, and the forwarder's parent is the Codex process that ran the hook (3.3).
- `<data>/bin/ade-hook` is a stable path that the installer points at the current core binary. The hash covers the command string, so a version-dependent path would make every ADE update untrust the hooks. The path is written with the account's canonical `<data>`, quoted as adapters.md 4.1 quotes the forwarder.
- `codex_hook` is a new `<source>` for the forwarder; S11-b adds it to the `adapter_report_args.source` enum of `common.schema.json`, which today lists `claude_hook`, `claude_statusline`, `codex_notify`, `qwen_hook` and `antigravity_hook`.
- Reviewed hooks from the source (3.4) are appended after ADE's groups by the same composer, never by Rulesync writing the live file.

The expected records. ADE's approval is bound to exactly two records, one per entry, each with: the key `<canonical home>/hooks.json:session_start:0:0` or `...:permission_request:0:0`; `eventName` `sessionStart` or `permissionRequest` as the protocol spells it; `matcher: null`; `handlerType: "command"`; the exact `command` above; `async: false`; `timeoutSec: 5`; `statusMessage: null`; `additionalContextLimit: null`; `sourcePath` the canonical `<home>/hooks.json`; `source: "user"`; `pluginId: null`; `isManaged: false`; `enabled: true`.

Trust without `--dangerously-bypass-hook-trust`, in a home where ADE wrote `hooks.json` and with the client stopped (1.8):

1. ADE does the plugin file read above, then starts `codex app-server` with that home's environment (the bounded probe of accounts.md 1.5). It calls `config/read` with `includeLayers: true` and keeps two things of the user layer: its `version`, and whether any `hooks.state` entry's `trusted_hash` contains `/`. Everything else in the response is dropped in memory and never logged. If such an entry exists, `config/batchWrite` would rewrite keys outside ADE's two, so ADE writes no trust in this home and goes to the fallback.
2. It hashes `<home>/hooks.json` and requires the manifest's content hash, calls `hooks/list` with the home as `cwds`, and hashes the file again. It requires exactly one listed entry for each expected key, every listed field equal to the expected record, and `trustStatus` `untrusted`, `modified` or `trusted`. Since the file's bytes are ADE's own, the listed `currentHash` is the hash of ADE's definition, including the fields the list does not show. Any difference, a missing or disabled entry, or a changed file: no write, fallback. Another listed entry that runs ADE's forwarder from any other file is reported in the dialog and never trusted.
3. ADE shows the owner its dialog with the two listed records as they are, `currentHash` included: what each reports, and that Codex runs them in every Codex session of that home, including one started outside ADE, where the forwarder finds no `ADE_*` variables and does nothing.
4. On approval, ADE repeats steps 1 and 2 and requires the same records and hashes it showed. Then it sends one `config/batchWrite` with exactly the edits `hooks.state."<key>".trusted_hash = "<currentHash>"` for the shown entries not yet trusted, with `expectedVersion` from step 1. A version conflict restarts from step 1 once, then goes to the fallback. Codex computed the hash; ADE never computes one.
5. It calls `hooks/list` again and requires both entries `enabled: true` and `trustStatus: "trusted"`. Otherwise the role shows `hooks_pending` with the fallback.
6. The manifest records the two key paths as ADE keys of `<home>/config.toml` in the Codex trust keys scope, approved by this dialog.

Fallback, and the only path in a home where ADE does not write `hooks.json`: the owner opens `/hooks` in a Codex tab and trusts the two entries there; Codex records the same state [cx-hooks]. In a kept home the entries themselves are a proposal (2.2): ADE shows the JSON above for the owner to add with his own generator and then trust in `/hooks`. ADE detects the result from files and reports only: a read of `hooks.json` shows the two entries, and the first accepted `codex_hook` report shows that Codex runs them, which it does only once they are trusted.

Not used, and why:

- `--dangerously-bypass-hook-trust`: it also runs every enabled untrusted hook, the repository's included (adapters.md 4.2).
- Hooks and trust passed with `-c` (the session-flags layer): it relies on the deprecated `-c` (adapters.md R3) and grants trust with no review and no record.
- `/etc/codex/hooks.json` or `requirements.toml` managed hooks: they need root and apply to every user of the machine.
- A Codex plugin with bundled hooks: it needs an install and enable step in the home anyway, and its content hash changes with every ADE update [cx-hooks "Plugin-bundled hooks"].
- Writing `config.toml` directly: the pinned source offers no other writer of `hooks.state` that touches nothing else, and a direct edit would race Codex's own writes.

The `hooks.state` storage is source-derived, not in the docs. S11-b pins it in a fixture at the pinned Codex version and keeps the `/hooks` fallback for any version where step 5 fails.

Stability. The trust stays valid while the key and hash stay the same: the file path, the event, ADE's group at index 0, and the handler fields. ADE changes the handler only in a release note that says Codex will ask once more. The owner's own edits to ADE's entries are foreign writes (1.9).

### 3.3 Which Codex process a report comes from

A home-level hook runs for every Codex process in that home, not only for the one ADE launched. ADE admits a report only from the exact process it launched, identified by process, never by path.

The launch shapes. accounts.md 2.1 stores the program `account.detect` resolved on PATH, and adapters.md 2.1 step 4 makes it the PTY's root process R, with no shell between. Codex comes in two shapes [cx-src `codex-cli/bin/codex.js`, `codex-cli/package.json`]:

- the native executable itself, so R is Codex;
- the npm launcher `bin/codex.js`, a `#!/usr/bin/env node` script. It resolves one native executable X: `vendor/<target triple>/bin/codex` inside its platform package (`@openai/codex-linux-x64` on x86-64 Linux), found by Node's module resolution from the launcher's folder, else inside the launcher's own package. With a Node that provides `process.execve` (Linux and macOS), it replaces itself with X, so R becomes Codex under the same process id. With an older Node it spawns X as R's child and stays as its parent.

Recording the native process N. The core polls every 50 ms for at most 5 s after the spawn:

1. A program that is not a `#!` script: N is R, and X is the program's realpath.
2. The npm launcher: the core resolves X itself, the way the launcher does: the realpath of the first existing `<folder>/node_modules/<platform package>/vendor/<target triple>/bin/codex`, starting at the launcher package's folder (by realpath, as Node loads it) and then each folder above it, else `<launcher package>/vendor/<target triple>/bin/codex`, with the triple the launcher picks (`x86_64-unknown-linux-musl` on x86-64 Linux). N is R once `/proc/R/exe` resolves to X (the `execve` shape). N is C when R has exactly one child C and `/proc/C/exe` resolves to X (the spawn shape).
3. Anything else: X cannot be resolved; R and its child never run X within 5 s; there are several children; or another wrapper sits between, such as a version manager's shim. Then no N is recorded. The binding stays `pending` and the role shows `hooks_pending` with the reason `launch_shape`; it runs as S2-5 without an identifier, with new sessions only and no Resume, move or usage. This is the native-only qualification: only the shapes in steps 1 and 2 bind.

The core records N with its process start time (from `/proc/N/stat`), so a reused process id never matches. Reading `/proc` is Linux; the same check on Windows and macOS belongs to the platform cards.

The hook host. Codex runs a hook command as `<shell> -lc <command>`, a child of the Codex process that fired the hook, in a new session, with a filtered snapshot of its environment [cx-src `command_runner.rs` `build_command`]. ADE's command begins with `exec` (3.2), so that shell replaces itself with the forwarder, and the forwarder's parent is the hook host. The forwarder sends its parent's process id and start time with every report.

The rule for each report:

- A `codex` the owner starts outside ADE: no `ADE_TERMINAL_ID` or `ADE_GENERATION` in its environment, so the forwarder sends nothing (adapters.md section 3, point 2).
- Inside the tab: the core admits a `codex_hook` report only when its hook host is exactly N, by process id and start time. A nested `codex` the agent starts from its tool shell, from the same installation or from a second one, inherits the `ADE_*` variables, but its hooks run with the nested process as their host. Its reports are dropped and counted, and do not mark the binding `unverified`; adapters.md 5.2's Codex row is narrowed to that effect with this contract. A shell that does not honour `exec` leaves the shell as the parent, so the report is dropped and the binding stays `pending`: the safe failure.
- The generation's own Codex: its first `SessionStart` with `source: "startup"` (new) or the expected id with `source: "resume"` (resume) binds the session as adapters.md 5.2 describes for S2-5. `PermissionRequest` gives `waiting_approval` (adapters.md 6.3).

S2-5's fixtures, as amended in adapters.md: the native executable as the program; the npm launcher with `execve`; the npm launcher spawning its child; a wrapper shape that ends in `launch_shape`; a nested `codex exec` of the same installation inside the tab; a nested `codex` of a second installation inside the tab; an ordinary `codex` started beside the tab.

### 3.4 Reviewed hooks from the source

Hooks in ADE's source (imported or added) are executable code. Each enters a revision disabled. The owner reviews its command in ADE and enables it per client, and only enabled hooks are passed to Rulesync's `--features hooks` generation. For Codex they are then also subject to Codex's own trust, which ADE does not grant for them: the owner trusts them in `/hooks`, and ADE writes trust only for its own two keys.

## 4. Basic Memory as a bundled local MCP process

| Item | Contract |
| --- | --- |
| Version | Basic Memory v1.1.0 (tag published 2026-12-06 18:01 UTC), the release read for this contract [bm-release]. ADE runs its own pinned copy and never the owner's installed one. |
| Licence | AGPL-3.0-or-later in the package metadata [bm-pyproject]; the `LICENSE` file is the GNU AGPL v3 text [bm-license]. Obligations for S7 below. |
| Runtime | Provisioned locally by S11-d in `<data>/runtime/basic-memory/1.1.0/`: a private Python 3.12+ environment with the pinned package and its dependencies installed from recorded hashes, never through `uv tool`, `uvx` or Homebrew. It never upgrades itself: a new version is a new folder from a new card. |
| No updates | The stdio server starts a background update unless its config says `auto_update: false`, and with an install outside uv and Homebrew it still queries for a newer version [bm-src `cli/commands/mcp.py`, `cli/auto_update.py`, `config_models.py` `auto_update`]. ADE writes `auto_update: false` into every Basic Memory config it creates, and the launcher refuses to start a config without it. |
| Process | `basic-memory mcp` over stdio, one process per client session [bm-src `cli/commands/mcp.py`]. Every MCP entry ADE writes or passes runs ADE's launcher `<data>/bin/ade-memory` (the core binary in a second mode, as the forwarder is). The launcher reads `ADE_MEMORY_DIR`. Without it, it answers as an MCP server with no tools. With it, it removes every inherited `BASIC_MEMORY_*` variable, sets `BASIC_MEMORY_CONFIG_DIR` to that workspace's directory and `BASIC_MEMORY_FORCE_LOCAL=true` and `BASIC_MEMORY_EXPLICIT_ROUTING=true`, and replaces itself with the pinned `basic-memory mcp --project <name>`. Those two are the explicit local routing the server sets itself for its HTTP transports; over stdio it honours whatever routing variables it inherits [bm-src `cli/commands/mcp.py`]. ADE neither links nor imports Basic Memory code. |
| Isolation from the owner's own copy | Basic Memory reads its config and database from `BASIC_MEMORY_CONFIG_DIR`, "so each process/worktree can isolate config and database state"; without it, it would use `$XDG_CONFIG_HOME/basic-memory` or `~/.basic-memory` [bm-src `config_models.py` `resolve_data_dir`]. Because ADE's entry always goes through the launcher, a session outside ADE, or in a project without memory, gets an empty `ade-memory` server and never the owner's own notes. The owner's own Basic Memory, its projects and its cloud settings are never read or changed. |
| Per-workspace folder | One workspace per ADE project by default: Markdown in `<data>/memory/<project id>/notes/` (the owner may pick another folder), config and index in `<data>/memory/<project id>/bm/`, which holds a config with exactly one local project pointing at that folder. `--project <name>` restricts the server to it. `BASIC_MEMORY_PROJECT` is not used: v1.1.0 warns it "is not supported anymore". |
| Access scope | Offered at onboarding and in project settings: this project only (default), or a shared workspace the owner names for several projects. A role gets the memory entry only in a project whose scope includes it; a role in another project cannot reach the folder through ADE. |
| Entry per client | Claude Code: `--mcp-config <generation_dir>/claude-mcp.json`, with `ADE_MEMORY_DIR` in the entry's `env`. Qwen Code: `mcpServers.ade-memory` in the per-launch defaults file, the same way. Antigravity: the per-launch workspace plugin, after S11-c records it. Codex has no per-launch MCP entry without the deprecated `-c`, so: `mcp_servers.ade-memory` in a created home's `config.toml`, or an adopted one's after a handover of that key, with `env_vars = ["ADE_MEMORY_DIR"]`; ADE puts `ADE_MEMORY_DIR` in the launch environment only for a project with memory on (Rulesync documents `envVars` as Codex's way to pass shell variables to a server [rs-formats "Codex-specific: pass shell env vars"]). In a kept Codex home, a proposal. The value is a path, not a secret. The server name is always `ade-memory`, so it never collides with a `basic-memory` server the owner already has. |
| Offline | No hosted account, no cloud sync, no API key: a fresh config directory has no cloud project, and routing is local by the launcher. The default local embedding model (`fastembed`, `bge-small-en-v1.5` [bm-src `config_models.py`]) is fetched on first semantic indexing unless bundled (my inference from the provider). S11-d either bundles the model files with their licence or switches semantic indexing off, and records which. |
| Tests | Client setup per client; isolation of two projects (one cannot read the other's notes); a read and write round trip with synthetic notes; the no-network run: in an empty network namespace on CI, with the chosen embeddings mode, the server starts, writes, reads and searches, and makes no connection attempt. All on CI with fake homes. |

Obligations to settle before S7 packages it (the release review owns the licence decision):

- Ship Basic Memory's `LICENSE` and copyright notice, and list it in the component licence inventory with its exact version and its Python dependencies' licences.
- Offer the Corresponding Source for the exact shipped version: the upstream tag, any patch ADE applies (none planned), and the build material for the bundled runtime. If ADE ships it as object code for download, AGPL section 6(d) requires equivalent access to the Corresponding Source from a place offered at no further charge, with clear directions next to the download [bm-license]. S7 verifies the shipped artifact, the exact source and the build material against that.
- Keep it a separate program that ADE starts with arguments and environment only. Process separation is an architectural choice, not a licence conclusion.
- Network use: AGPL section 13 concerns users interacting with a modified program over a network. ADE runs Basic Memory unmodified on the owner's machine, and the phone reaches the core, not Basic Memory. The release review confirms this reading.

Rulesync's MIT licence and copyright notice ship the same way (1.11) [rs-license].

## 5. Generic import of existing homes

The import of the build plan ("Generic import of existing client homes") holds as written there. This section pins its file access and its secret rules for the implementation. The same path checks apply to adoption (1.5 step 3) and to «Взять изменения в источник» (1.9).

Scope: any Claude Code or Codex home the owner selects, including homes made by another agent manager, which are ordinary client folders to ADE. Qwen Code and Antigravity import come later.

Inventory, before selection: names, kinds, modes and link targets only, as the scan of accounts.md 2.2. A link is shown with its resolved path ("linked to `~/.claude/skills`"). Its target is offered for import only when it lies under a root the owner approves; a link that leaves the approved roots is skipped and listed.

After the owner selects a home, the importer may open only these files, each bounded to 1 MiB and read once:

| Client | Files the importer may open | What it keeps |
| --- | --- | --- |
| Claude Code | `settings.json` in the home; the matching `.claude.json` (inside the home with `CLAUDE_CONFIG_DIR`, else `~/.claude.json`); a specifically selected workspace `.mcp.json`; `CLAUDE.md`, `rules/*.md`; for each selected skill `skills/<name>/SKILL.md` and the regular files of that folder | `showTurnDuration`; for each approved `mcpServers` entry only the transport `type` and whether a catalogue server matched; rules and skills as files, copied byte for byte into ADE's source after the owner's approval |
| Codex | `config.toml` in the home; `AGENTS.md`; for each selected skill `skills/<name>/SKILL.md` (and `~/.agents/skills/<name>/` when the owner selects it) and the regular files of that folder | `model_reasoning_effort` if it is in the selected model's enumeration, `model_reasoning_summary` if it is `auto`, `concise`, `detailed` or `none`; for `mcp_servers` only the transport class and whether a catalogue server matched |

The check before every read. Each candidate path, in import, adoption and take-changes alike, passes this check before it is opened:

1. Resolve it with `Paths::canonicalize`. Both the path as listed and its resolved target must be on the allowlist above (or the Rulesync input tree for adoption) and under a root the owner approved.
2. Refuse it when the listed name or the resolved target's name is a credential, token or state file: Claude Code's `.credentials.json`; Codex's `auth.json`, `auth.json.lock` and any `.sqlite` file; Qwen's `oauth_creds.json`; `mcp-oauth-tokens.json`; any `.env` or `.env.<suffix>`; any `.netrc`, `.npmrc` or `.pypirc`; any private key name (`id_rsa`, `id_ed25519` and the other `id_*` without `.pub`, `*.pem`, `*.key`); any keyring or `.gnupg` folder.
3. Inside a selected skill folder, copy regular files only. A link inside it, of any kind, is listed and skipped, never followed, so a link to a denied file cannot pass under an allowed name.

A refused or skipped path is shown by name in the preview, never opened, and never copied, so its bytes cannot reach the source or its history. A path not on the allowlist is never opened either, so a new credential file a vendor adds later stays closed.

Rules for every file that passes:

- The bounded parser drops the subtrees `env`, `headers`, `http_headers`, `env_http_headers`, `bearer_token_env_var`, `env_vars`, `auth` and the other auth keys in memory before it builds the typed preview. Raw server ids, commands, arguments, URLs and hooks are dropped too; a server is rebuilt from an approved catalogue entry or configured in ADE by the owner.
- `.claude.json` also holds account and UI state; the parser keeps nothing of it beyond the row above.
- Errors carry a code and the file name, never input text. Raw input and discarded values never reach logs, the store, generated files or previews.
- Skill folders are copied as they are after the owner sees the file list. ADE does not log or index their content.

Secret references in ADE's source and in projected files (the build plan's "MCP references and acceptance" section): only named references, `${VAR}` where the client documents expansion (Claude Code `.claude.json` and `.mcp.json` [cc-mcp]; Qwen Code settings, adapters.md 4.4), and for Codex the variable names in `bearer_token_env_var`, `env_http_headers` and `env_vars`, which Rulesync writes from its canonical fields [rs-formats "Codex CLI key-translation note"]. ADE never expands them on disk. A server whose secret needs a client without verified expansion (Antigravity's `mcp_config.json` until S11-c verifies it) is not projected. Values live in the OS secret store and reach only the launched child's environment, as accounts.md 1.7 and platform.md 6 describe.

Transcript adoption and history stay as the build plan and accounts.md 5.5 say; S11 adds nothing to them.

## 6. The owner's existing setup

The reference machine is the first case every S11 card must handle. What it is, from file names, link targets and the Rulesync configuration's target and output keys, read on 2026-12-11; no rule, skill, settings or credential content was opened:

- Source. A central Rulesync folder `~/.config/rulesync/` holding `rulesync.jsonc` and a `.rulesync/` input tree with `rules/`, `skills/`, `mcp.jsonc` and two folders Rulesync does not define (`antigravity/`, `projects/`), plus the owner's own wrapper scripts, state and backup files that run Rulesync. The configuration names the targets `claudecode`, `codexcli`, `qwencode`, `opencode` and `antigravity-cli`, the features `rules`, `skills` and `mcp`, `delete: false` and `preserveUnownedHooks`; it has no `global`, `outputRoots` or input-root key. The installed Rulesync is 43.18.1; ADE pins 46.0.0 (1.11).
- Where it writes. With no `global` key and no output root, the wrapper must choose global mode on the command line, and Rulesync's global layout puts the output in the plain homes `~/.claude`, `~/.claude.json`, `~/.codex`, `~/.agents/skills`, `~/.qwen` and `~/.gemini` (my inference; the wrapper and its environment were not read). The plain homes hold the entries that layout produces.
- Homes made by another agent manager (Orca). Three Claude Code profiles whose `skills`, `rules`, `hooks`, `plugins` and `projects` entries are links into the plain `~/.claude`, and which hold their own root rules file, `settings.json` and `.claude.json`. Two Codex account homes and one Codex runtime home: in the account homes `AGENTS.md`, `sessions` and several state folders are links into the plain `~/.codex`, while `config.toml`, `hooks.json`, `skills/` and the manager's marker and provenance files are their own. Their own files are written by that manager, with dated backups beside them.

What ADE does with it by default: keep the existing generator and write nothing.

| Home | Hint found (1.3) | Owner of its targets | `projection` | What ADE writes |
| --- | --- | --- | --- | --- |
| Plain `~/.claude` (with `~/.claude.json`) | Rulesync source naming `claudecode` | `external` | `external` | nothing |
| Plain `~/.codex`, and `~/.agents/skills` | Rulesync source naming `codexcli` | `external` | `external` | nothing |
| Plain `~/.qwen` | Rulesync source naming `qwencode` | `external` | `external` | nothing |
| `~/.gemini/antigravity-cli` and `~/.gemini/config` | Rulesync source naming `antigravity-cli` | `external` | `external` | nothing |
| Each Claude Code profile | links into `~/.claude`; own files unclaimed | linked targets: `external` (the plain home's); own files: `unknown` | `external` | nothing |
| Each Codex account or runtime home | links into `~/.codex`; own files unclaimed | linked targets: `external`; own `config.toml`, `hooks.json`, `skills/`: `unknown` | `external` | nothing |

Consequences the owner sees in ADE:

- Every client works as before. ADE's role tabs launch these homes with the per-launch adapter files only (adapters.md), which leave nothing in the homes.
- Codex roles in these homes start new sessions only, with no Resume, move or usage (adapters.md 5.2), until the owner adds ADE's two hook entries himself (3.2, proposal) and trusts them in `/hooks`. Both steps are his. ADE starts no `codex app-server` in these homes; it sees the result from a read of `hooks.json` and the first accepted `codex_hook` report.
- Memory is off until he turns it on for a project. Then each launch gets the `ade-memory` server per launch (section 4), which also leaves the homes untouched, except in Codex, where it stays a proposal in these homes.
- His answer on created homes (O-1) changes nothing here: created homes are new folders under `<data>/accounts/`.

What adoption would change, if he chooses it later (1.5), with its own approval per target:

1. He stops the wrapper from writing the targets he hands over; `opencode` and anything he keeps can stay with it, since ownership is per target.
2. ADE copies `rules/`, `skills/` and `mcp.jsonc` into its own source through the checks of section 5, with MCP secrets as references only; the two non-Rulesync folders and any unsupported item stay in his source.
3. ADE generates with Rulesync 46.0.0 in scratch and lists every difference from what 43.18.1 wrote, before anything is written.
4. ADE then writes only the targets he handed over, out of those his Rulesync writes today, with the scope each row shows in the preview:
   - adopted homes: `~/.claude/CLAUDE.md`, `~/.claude/rules/*`, `~/.claude/skills/<name>/`, `~/.codex/AGENTS.md`, `~/.codex/config.toml` `mcp_servers`, `~/.qwen/QWEN.md`, `~/.qwen/rules/*`, `~/.qwen/skills/<name>/`, `~/.qwen/settings.json` `mcpServers`, `~/.gemini/antigravity-cli/skills/<name>/`;
   - plain-home sidecar: `~/.claude.json` `mcpServers`, a file that also holds Claude Code's account and UI state;
   - user-shared: `~/.agents/skills/<name>/`, read by every Codex home and by Qwen Code; `~/.gemini/GEMINI.md`, `~/.gemini/config/rules/*` and `~/.gemini/config/mcp_config.json` `mcpServers`, read by the Antigravity App and IDE too.
   The Claude Code profiles keep receiving the linked parts through their links, unchanged.
5. ADE's own Codex hooks in the plain `~/.codex` need `~/.codex/hooks.json` handed over and the hook dialog (3.2). The other manager's own files in its homes stay `unknown` and untouched; its Codex homes keep the proposal.
6. A later run of his wrapper or of that manager over a handed-over target is a foreign write: ADE pauses and shows the paths (1.9).

## 7. S11 implementation cards

Sizes as in accounts.md 8: S up to about 300 changed lines, M about 300 to 800, L about 800 to 1,500. "Reads only" means the card's code writes into no client home, created or adopted. Such cards may start before the owner's answer on the summary. "Writes to homes" cards wait for that answer.

| # | Card | Kind, size | Needs | Home writes | Observable acceptance |
| --- | --- | --- | --- | --- | --- |
| S11-a | Bundled Rulesync and the generation engine: the pinned v46.0.0 package with integrity, the source repository and its accepted items (1.6), scratch generation, plan reading, classification and translation (1.7), approvals by scope (1.1), manifests and content hashes, the read-only drift check that reports foreign writes (1.9) without acting, and generator detection (1.3) | implementation, L | S10-a, this contract | reads only | CI: the generate command of 1.7 step 1 runs on v46.0.0 and the same revision gives byte-identical scratch output twice; a shared-file plan with a whole `mcp_servers` key becomes per-server targets, and the whole-file `.claude.json`, `mcp_config.json` and Antigravity `hooks.json` yield exactly their rows' keys; an adopted fixture with one of two MCP servers handed over keeps that one and reports the other as left to its writer; a `.env` file and a link put into an ADE skill directory pause that target by name, and a file-access trace shows neither was opened; a source with a loop rule, an output-style rule, a scheduled-task skill or a `qwencode` server list is refused at revision time with the item named; a literal secret, a symbolic link, an unknown plan version and an unscoped target fail with their reasons; fixture homes with a Rulesync source lacking `global`, a project-mode source whose output root is the home, a fenced root file, a hooks lock file and a linked profile get the owners and scopes of section 6; nothing outside the scratch directory changes (tree hash of the fake home) |
| S11-b | Claude Code and Codex activation: client-stopped activation, re-checks and the journal with recovery (1.8), pause and resolve (1.9), rollback (1.10), the wire additions of 1.9, Codex `hooks.json` with ADE's entries, the trust steps and fallback (3.2), the `codex_hook` source and the native-process check (3.3) | implementation, L | S11-a, S10-d, S2-5 | writes to homes (waits for the owner) | CI with fake created homes: a projection writes exactly the created-home rows of 2.1 and 2.2 and never a sidecar or user-shared path; with a fake client process of the home running, the projection waits with `client_running` and writes nothing, then runs after it exits; an edit made between the check and a rename stops the projection, survives, and the renamed targets go back; after a crash and a later owner edit, recovery pauses instead of restoring the pre-image; a resolution is refused when the paused content changed after review; with a fake app-server, the two ADE keys reach `trusted` and no other key is written; a listed record that differs in any field, a disabled entry, a changed `hooks.json`, or a combined plugin hash in the user layer each leave trust unwritten and show the `/hooks` fallback; a version conflict is retried once; with an enabled plugin in the home no `codex app-server` starts for hooks (process trace); in a kept home with an approved, enabled plugin hook, the account probe of accounts.md 1.5 leaves no new `.hook-trust` entry and ADE sends no `hooks/list`; a paused edit that stayed as reviewed resolves with either choice; reports from S2-5's launch shapes, a nested second installation included, bind or stay `launch_shape` as 3.3 says |
| S11-c | Qwen Code and Antigravity projection: the rows of 2.3 and 2.4 (adopted Antigravity only), and the recording, on the test machine, of the Antigravity plugin's MCP server and of `${VAR}` expansion in `mcp_config.json` | implementation, M | S11-b | writes to homes (waits for the owner) | CI: exact created-home rows of 2.3 for a Qwen home, none in `~/.agents/skills`; an Antigravity adoption fixture writes only the handed-over targets and names the App-shared rows; recordings checked into the fixtures |
| S11-d | Basic Memory runtime: the locally provisioned v1.1.0 runtime, per-project config directories and folders, the launcher with cleared variables and local routing, `auto_update: false`, the `ade-memory` entries per client (section 4), the embedding model decision | implementation, M | S1 storage, S2 launch | reads only (writes ADE's own folders and per-launch files; the Codex entry in a home ships with S11-b) | CI: two projects cannot read each other's notes; a write and read round trip per client with a fake client; inherited `BASIC_MEMORY_*` variables do not reach the server; a config without `auto_update: false` is refused; in an empty network namespace the server starts, writes, reads and searches with no connection attempt; the owner's `~/.basic-memory` fixture is unchanged |
| S11-e | Generic home import: inventory, the per-path check, the allowlisted parser and preview (section 5), copy of selected skills and rules into ADE's source | implementation, M | S11-a | reads only (writing a created home goes through S11-b) | CI: the build plan's canary fixtures (environment, headers, auth keys, a malformed line); a selected skill holding a `.env` file and a link to a credential file: neither is opened or copied, both are listed (file-access trace); the importer opens no path outside the allowlist; import of an externally managed, linked fixture home boots with the manager absent |
| S11-f | Consent and recommendations: the onboarding questions, the catalogue screen, add and skip, per-home revision status | implementation, M | S11-a (demo data first) | reads only (applying a choice calls S11-b or S11-c) | screenshots at phone and desktop widths; a skipped item installs nothing; per-home status shows each home's revision and waiting or paused state |
| S11-g | Chrome Bridge offer: the offer screen and consent flow of the build plan's "Optional tool offers" | implementation, S | S11-f | reads only (no client home; the extension's own install waits for its own consent) | nothing is installed before consent; skip and return later work |
| S11-h | Package provenance and integration: the component and skill licence inventory, notices for Rulesync and Basic Memory, artifact pins and their checks in CI | implementation, S | S11-a, S11-d | reads only | CI fails when a shipped component lacks an inventory row or a notice |
| S11-r | Research: redistributable catalogue and the AGPL review of section 4 | research, S | none | reads only | a written determination per obligation of section 4 and per catalogue entry |
| S11-u | Routine: package and licence receipt, drift-check timing on a home with 100 skills | routine, S | S11-a, S11-h | reads only | receipt attached; drift check time recorded with the machine named |

S10-n (accounts.md 8) is the adoption dialog on the account side and pairs with S11-b; it writes to homes through S11-b and waits with it.

Order: S11-a, S11-d, S11-e, S11-h and S11-r can start now. S11-f and S11-g follow S11-a's demo data. S11-b, S11-c and S10-n start after the owner answers.

## 8. Risks

| # | Risk | Plan |
| --- | --- | --- |
| R1 | Rulesync changes its global layout, its options or its plan format between pins. | ADE pins one version; the plan version check and the classification of 1.7 stop a projection instead of writing unexpected files; an update is its own card with the parity fixtures. |
| R2 | Codex removes the deprecated `$CODEX_HOME/skills` root. | Per-home Codex skills end; `~/.agents/skills` is per OS user. ADE then projects Codex skills only into a plain home the owner adopted, as a user-shared row. |
| R3 | Codex changes the `hooks.state` key, the hash, what `config/batchWrite` rewrites, or what `hooks/list` writes. | 3.2 steps 1, 2 and 5 detect the first three; the plugin file read keeps ADE from listing where plugins could write; the `/hooks` fallback keeps working. |
| R4 | An edit lands in the one system call between a re-check and its rename. | Accepted (1.8): the client is stopped, and the other writers act on a person's or a schedule's time. |
| R5 | The owner's old generator runs after adoption. | Foreign write, pause, bytes kept (1.9). |
| R6 | `~/.gemini/config` is shared with the Antigravity App. | The preview names every App-shared row; nothing is written there without its handover. |
| R7 | Codex is launched through a wrapper that 3.3 does not recognise, or the npm launcher resolves its binary differently from 3.3 step 2. | No N is recorded; the binding stays `pending` with `launch_shape`, and the role runs with new sessions only. |

## 9. Open items

| # | Item | Status |
| --- | --- | --- |
| O-1 | The owner's answer on the plain-language summary of this contract, for created homes | Pending. Cards marked "writes to homes" wait for it. Adoption needs its own approval later, per target. |
| O-2 | ADE writing Codex hook trust after the owner's approval in ADE's own dialog (3.2) instead of only through `/hooks` | Proposed here as the convenience path, with `/hooks` as the fallback; the lead confirms or keeps `/hooks` only. |
| O-3 | An "only in ADE sessions" choice for catalogue skills through overlays (Claude Code `--add-dir`, Qwen Code `skills.directories`, Antigravity's workspace plugin) in kept homes | Not in S11. It would let a kept home use ADE's catalogue without writes; a same-named skill of the home wins (2.1). |
| O-4 | accounts.md 2.5 (Rulesync output and hints, per-target handover) and adapters.md 2.2, the Hooks row of 4.2, 5.2's Codex row and S2-5 | Amended with this contract. |

## 10. Sources read on 2026-12-11

- Rulesync at tag [`v46.0.0`](https://github.com/dyoshikawa/rulesync/tree/v46.0.0) (published 2026-12-10 11:19 UTC). rs-tools: [`docs/reference/supported-tools.md`](https://github.com/dyoshikawa/rulesync/blob/v46.0.0/docs/reference/supported-tools.md) (the table and the Antigravity deprecation note); rs-global: [`docs/guide/global-mode.md`](https://github.com/dyoshikawa/rulesync/blob/v46.0.0/docs/guide/global-mode.md) ("Note", "Keeping hand-written content in root rule files", "`delete` and shared user-scope directories"); rs-cli: [`docs/reference/cli-commands.md`](https://github.com/dyoshikawa/rulesync/blob/v46.0.0/docs/reference/cli-commands.md) (the JSON plan and its version history, "Tool home overrides win over the output root in global scope", "Shared config files are never created empty"); rs-formats: [`docs/reference/file-formats.md`](https://github.com/dyoshikawa/rulesync/blob/v46.0.0/docs/reference/file-formats.md) (the per-target notes for rules, hooks, MCP and skills cited above, the `claudecode` and `qwencode` rule channels, `claudecode.scheduled-task`); rs-config: [`docs/guide/configuration.md`](https://github.com/dyoshikawa/rulesync/blob/v46.0.0/docs/guide/configuration.md) (`preserveUnownedHooks` and `.rulesync-hooks-lock.json`, `preserveUnownedMcpServers`, `delete`); rs-src: [`src/cli/program.ts`](https://github.com/dyoshikawa/rulesync/blob/v46.0.0/src/cli/program.ts) (the `generate` options), [`src/config/config-resolver.ts`](https://github.com/dyoshikawa/rulesync/blob/v46.0.0/src/config/config-resolver.ts) (`getOutputRootsInLightOfGlobal`), [`src/utils/file.ts`](https://github.com/dyoshikawa/rulesync/blob/v46.0.0/src/utils/file.ts) (`getHomeDirectory`), [`src/utils/tool-output-root.ts`](https://github.com/dyoshikawa/rulesync/blob/v46.0.0/src/utils/tool-output-root.ts), [`src/features/mcp/qwencode-mcp.ts`](https://github.com/dyoshikawa/rulesync/blob/v46.0.0/src/features/mcp/qwencode-mcp.ts) (the `mcp` key and its `allowed` and `excluded` lists), [`src/types/feature-processor.ts`](https://github.com/dyoshikawa/rulesync/blob/v46.0.0/src/types/feature-processor.ts) (`writeAiFiles`, key operations only for registered files), [`src/features/shared/shared-config-gateway.ts`](https://github.com/dyoshikawa/rulesync/blob/v46.0.0/src/features/shared/shared-config-gateway.ts) (the shared-config registry), [`src/features/hooks/antigravity-hooks.ts`](https://github.com/dyoshikawa/rulesync/blob/v46.0.0/src/features/hooks/antigravity-hooks.ts) (the whole `hooks.json` under the name `rulesync`); rs-license: [MIT](https://github.com/dyoshikawa/rulesync/blob/v46.0.0/LICENSE); release notes of [v46.0.0](https://github.com/dyoshikawa/rulesync/releases/tag/v46.0.0).
- Claude Code (pages current on 2026-12-11; installed CLI 2.1.345): cc-skills: [Skills](https://code.claude.com/docs/en/skills) ("Choose where skills load", "Load skills from a directory outside the project", "Resolve skills that share a name"); cc-memory: [Memory](https://code.claude.com/docs/en/memory) ("Load from additional directories"); cc-claude-directory: [The .claude directory](https://code.claude.com/docs/en/claude-directory) ("Directory locations", "File reference", the global config file); cc-cli: [CLI reference](https://code.claude.com/docs/en/cli-reference) (`--add-dir`, `--mcp-config`, `--plugin-dir`, `--strict-mcp-config`); cc-mcp: [MCP](https://code.claude.com/docs/en/mcp) (scopes, `~/.claude.json`, expansion); [plugins reference](https://code.claude.com/docs/en/plugins-reference) (namespacing); [environment variables](https://code.claude.com/docs/en/env-vars) (`CLAUDE_CODE_ADDITIONAL_DIRECTORIES_CLAUDE_MD`).
- Codex (docs at learn.chatgpt.com; source at tag [`rust-v0.177.1`](https://github.com/openai/codex/tree/rust-v0.177.1), published 2026-12-11 05:52 UTC; installed CLI 0.177.1): cx-hooks: [Hooks](https://learn.chatgpt.com/docs/hooks) ("Where Codex looks for hooks", "Review and trust hooks", "Managed hooks from `requirements.toml`", "Plugin-bundled hooks", `SessionStart`, `PermissionRequest`); cx-app-server: [App server](https://learn.chatgpt.com/docs/app-server) (`hooks/list`, `config/read`, `config/batchWrite`, `skills/extraRoots/set`); cx-best-practices: [Best practices](https://learn.chatgpt.com/guides/best-practices) ("Personal skills are stored in $HOME/.agents/skills"); cx-src: [`codex-rs/hooks/src/engine/discovery.rs`](https://github.com/openai/codex/blob/rust-v0.177.1/codex-rs/hooks/src/engine/discovery.rs) (`hook_hash`, `hook_trust_status`, `hook_enabled`, the list entries), [`codex-rs/hooks/src/config_rules.rs`](https://github.com/openai/codex/blob/rust-v0.177.1/codex-rs/hooks/src/config_rules.rs) (`hook_states_from_stack`), [`codex-rs/hooks/src/lib.rs`](https://github.com/openai/codex/blob/rust-v0.177.1/codex-rs/hooks/src/lib.rs) (`hook_key`, `hook_event_key_label`), [`codex-rs/hooks/src/engine/command_runner.rs`](https://github.com/openai/codex/blob/rust-v0.177.1/codex-rs/hooks/src/engine/command_runner.rs) (`build_command`), [`codex-rs/app-server/src/config_manager_service.rs`](https://github.com/openai/codex/blob/rust-v0.177.1/codex-rs/app-server/src/config_manager_service.rs) (`persist_user_edits`, the version check and the split of combined hashes), [`codex-rs/hooks/src/engine/plugin_trust.rs`](https://github.com/openai/codex/blob/rust-v0.177.1/codex-rs/hooks/src/engine/plugin_trust.rs) (`legacy_trust_path`, `migrate_legacy_trust`, the `.hook-trust` baseline), [`codex-rs/config/src/plugin_edit.rs`](https://github.com/openai/codex/blob/rust-v0.177.1/codex-rs/config/src/plugin_edit.rs) (`[plugins."<key>"]` and `enabled`), [`codex-rs/tui/src/startup_hooks_review.rs`](https://github.com/openai/codex/blob/rust-v0.177.1/codex-rs/tui/src/startup_hooks_review.rs) and [`codex-rs/tui/src/hooks_rpc.rs`](https://github.com/openai/codex/blob/rust-v0.177.1/codex-rs/tui/src/hooks_rpc.rs) (Codex's own review writes), [`codex-rs/ext/skills/src/host_roots.rs`](https://github.com/openai/codex/blob/rust-v0.177.1/codex-rs/ext/skills/src/host_roots.rs) (`roots_from_layer_stack`), [`codex-rs/ext/skills/src/config.rs`](https://github.com/openai/codex/blob/rust-v0.177.1/codex-rs/ext/skills/src/config.rs), [`codex-cli/bin/codex.js`](https://github.com/openai/codex/blob/rust-v0.177.1/codex-cli/bin/codex.js) and [`codex-cli/package.json`](https://github.com/openai/codex/blob/rust-v0.177.1/codex-cli/package.json) (the npm launcher), [`HookMetadata.ts`](https://github.com/openai/codex/blob/rust-v0.177.1/codex-rs/app-server-protocol/schema/typescript/v2/HookMetadata.ts), [`HookTrustStatus.ts`](https://github.com/openai/codex/blob/rust-v0.177.1/codex-rs/app-server-protocol/schema/typescript/v2/HookTrustStatus.ts), [`ConfigBatchWriteParams.ts`](https://github.com/openai/codex/blob/rust-v0.177.1/codex-rs/app-server-protocol/schema/typescript/v2/ConfigBatchWriteParams.ts), [`ConfigLayer.ts`](https://github.com/openai/codex/blob/rust-v0.177.1/codex-rs/app-server-protocol/schema/typescript/v2/ConfigLayer.ts).
- Qwen Code at tag [`v0.29.9`](https://github.com/QwenLM/qwen-code/tree/v0.29.9) (installed CLI 0.29.9): qw-skills: [`docs/users/features/skills.md`](https://github.com/QwenLM/qwen-code/blob/v0.29.9/docs/users/features/skills.md); qw-settings: [`docs/users/configuration/settings.md`](https://github.com/QwenLM/qwen-code/blob/v0.29.9/docs/users/configuration/settings.md) (`skills.directories`, `context.includeDirectories`, `mcpServers`); qw-rules: [`docs/users/features/rules.md`](https://github.com/QwenLM/qwen-code/blob/v0.29.9/docs/users/features/rules.md) (`$QWEN_HOME/rules/`); qw-src: [`packages/core/src/config/storage.ts`](https://github.com/QwenLM/qwen-code/blob/v0.29.9/packages/core/src/config/storage.ts) (`getGlobalQwenDir`).
- Antigravity (pages current on 2026-12-11, Markdown versions; installed CLI 1.5.28): ag-skills: [Skills](https://antigravity.google/docs/skills); ag-rules: [Rules](https://antigravity.google/docs/rules); ag-mcp: [MCP](https://antigravity.google/docs/mcp); ag-plugins: [Plugins](https://antigravity.google/docs/plugins); [Hooks](https://antigravity.google/docs/hooks).
- Basic Memory at tag [`v1.1.0`](https://github.com/basicmachines-co/basic-memory/tree/v1.1.0) (published 2026-12-06 18:01 UTC): bm-release: [release list](https://github.com/basicmachines-co/basic-memory/releases); bm-license: [GNU AGPL v3 text](https://github.com/basicmachines-co/basic-memory/blob/v1.1.0/LICENSE) (sections 6 and 13); bm-pyproject: [`pyproject.toml`](https://github.com/basicmachines-co/basic-memory/blob/v1.1.0/pyproject.toml) (licence, Python version); bm-src: [`src/basic_memory/config_models.py`](https://github.com/basicmachines-co/basic-memory/blob/v1.1.0/src/basic_memory/config_models.py) (`resolve_data_dir`, `auto_update`, embedding defaults), [`src/basic_memory/config.py`](https://github.com/basicmachines-co/basic-memory/blob/v1.1.0/src/basic_memory/config.py) (`BASIC_MEMORY_PROJECT`), [`src/basic_memory/cli/commands/mcp.py`](https://github.com/basicmachines-co/basic-memory/blob/v1.1.0/src/basic_memory/cli/commands/mcp.py) (routing and the background update), [`src/basic_memory/cli/auto_update.py`](https://github.com/basicmachines-co/basic-memory/blob/v1.1.0/src/basic_memory/cli/auto_update.py) (install sources and the update gate).
- Linux: man-renameat2: [renameat2(2)](https://www.man7.org/linux/man-pages/man2/renameat2.2.html) (`RENAME_EXCHANGE`).
- The reference machine: names, kinds and link targets of `~/.config/rulesync/`, the plain client homes and the other manager's Claude Code and Codex homes, and the keys `targets`, `features`, `delete`, `global`, `outputRoots` and the input-root keys of the one `rulesync.jsonc`, read on 2026-12-11.
- ADE: `docs/contracts/accounts.md` (1.2, 1.3, 2.1 to 2.5, 3.2, 5.5, 8), `docs/contracts/adapters.md` (2.1, 2.2, section 3, 4.1 to 4.5, 5.2, 6.3, 10, 11), the build plan's S11 section.
