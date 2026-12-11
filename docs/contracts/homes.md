# ADE homes contract: skills, rules, MCP, hooks and memory in client homes (S11)

Task ADE-97, 2026-12-11, stage S11. Contract only: no product code, no schema change. Every S11 implementation card in section 7 builds against it.

Ownership. This contract owns who writes the generated files in a client home, how ADE generates and activates them, which files ADE writes per client, the hooks ADE needs in a home for itself, the bundled Basic Memory process, the import of an existing home, and the S11 card list. `docs/contracts/accounts.md` owns the account record, the homes, the `projection` field and its handover rule (2.5), and the launch environment (3.2); this contract fills in what `projection: ade` means. `docs/contracts/adapters.md` owns the per-launch files an adapter passes (2.2, section 3, section 4); they are not projection and this contract does not change them. `docs/contracts/platform.md` owns paths, the secret store and atomic file primitives.

Words. "Client" and "home" as in accounts.md. "Source" is ADE's versioned Rulesync input (1.6). "Projection" is the set of files and keys ADE generates from one source revision for one account's home. "Target" is one thing a projection writes: a whole file, a whole skill directory, or one key path inside a file the client also writes ("mixed file"). "Canonical target" is the target's path with every symbolic link resolved. "Generator" is any program that writes generated configuration into a home: Rulesync run by the owner, another agent manager, or ADE. "Must" binds the implementation. "My inference" marks a conclusion the cited source does not state.

Decisions that bind this contract:

- Decision 45 (accounts.md, adapters.md): no sandboxed homes. The sandbox-home paragraphs of the build plan's S11 section have no card.
- adapters.md 2.2: ADE never edits a client's own configuration in a home it did not create. This contract keeps that rule and adds one exception, adoption (1.5), which the owner starts and approves file by file.
- The first answer is always "write nothing": every home that shows any sign of another generator, and every home ADE did not create, starts at `projection: external` or `none` (accounts.md 2.5) and stays there until the owner adopts it.

Every vendor and Rulesync fact carries a short source name of section 10, all read on 2026-12-11.

## 1. Ownership of a home's generated files

### 1.1 One generation owner per canonical target

The unit of ownership is the canonical target, not the home. Two homes can share a target through a link: the reference setup (section 6) has Claude Code profiles whose `skills`, `rules` and `hooks` entries are links into the plain `~/.claude`, so a skill written "into the profile" lands in `~/.claude/skills`. So:

- Before attributing or writing anything, ADE resolves every target path with `Paths::canonicalize` (platform.md). A target whose path or any parent below the home is a link belongs to the home its canonical path lies in.
- Each canonical target has exactly one owner: `ade`, `external` (a generator other than ADE) or `unknown` (a file nobody claims). `unknown` is treated as `external`.
- ADE writes a target only when its owner is `ade`, and never writes through a link: a write opens the canonical path, and an entry that is a link at write time stops the write (`projection_failed`, `reason: "link"`).
- A key path is a target of its own. One generator can own `mcpServers.<name>` in `~/.claude.json` while the client owns everything else in that file.

The core keeps the owner per canonical target in the projection manifest (1.6), one per account. Two accounts that reach the same canonical target (a profile linked to the plain home) share it: the plain home's account decides, and the linked account's projection lists the target as `external` with the owning account named.

### 1.2 What ADE writes, by home class

`origin` and `projection` are the account fields of accounts.md 1.3 and 2.5.

| Home class | ADE writes | Drift check and rollback | Per-launch files of adapters.md and the memory server (section 4) |
| --- | --- | --- | --- |
| `created` + `ade` (a home ADE made, accounts.md 2.4) | every target of the projection: files, skill directories, owned keys in mixed files | yes | yes |
| `adopted` + `ade` (the owner adopted the source, 1.5) | exactly the targets listed in the adoption preview the owner approved, plus targets he later approves by name; nothing else | yes | yes |
| `adopted` + `external` ("Keep existing generator", the default with any hint) | nothing | no | yes |
| `adopted` + `none` (the owner manages it by hand) | nothing; projection changes are shown as proposals | no | yes |

"Nothing" is literal: no file, no key, no trust record, no overlay of the source, no drift correction, no rollback. The per-launch files of adapters.md (the `--settings` file, Qwen's system defaults file, Antigravity's workspace plugin) are the adapter's, live in `generation_dir`, and are deleted when the generation ends; they are not projection and stay in every class. Section 4's memory server is per launch too, except in Codex (2.2), and only where the owner turned memory on for the project.

### 1.3 Detecting an existing generator

accounts.md 2.5 records hints on the account candidate. This contract widens what counts as a hint, because two of that section's assumptions do not hold at Rulesync v46.0.0 and for the reference setup:

- Rulesync's global mode ignores output roots. In global scope "the base directory is always the home directory": `getOutputRootsInLightOfGlobal` returns `[getHomeDirectory()]`, which reads `HOME_DIR` and otherwise `os.homedir()` [rs-src `config-resolver.ts`, `file.ts`]; only five tools with their own home variable (Hermes, Kimi Code, deepagents, oh-my-pi, Kiro CLI) are redirected [rs-cli "Tool home overrides"], and none of the four ADE clients. So Rulesync's global output reaches only the plain homes under the OS user's home directory, and any other home only through a link. This corrects accounts.md 2.5's second bullet, which read `--output-roots` as able to send global output to any folder.
- A global source need not say `"global": true`. Rulesync applies `--global` from the command line as well as from the file [rs-global "Note"], and the reference setup's `rulesync.jsonc` has no `global` key (section 6). A source that names a client's target is a hint for that client's plain home whether or not its file says `global`.

Hints the detector looks for, reading names, kinds and link targets only, and the listed keys of a Rulesync configuration file:

| Hint | Where | What it attributes |
| --- | --- | --- |
| Rulesync source | A directory holding `rulesync.jsonc` (or `rulesync.json`) next to a `.rulesync` directory, looked for in `$XDG_CONFIG_HOME/rulesync` (`~/.config/rulesync`), `~/.aiglobal` (the docs' example name [rs-global]), the selected project's root, and any folder the owner names. The detector reads only `targets`, `features`, `global`, `outputRoots`, `inputRoot`, `inputRoots`, `delete`, `preserveUnmanagedRuleContent`, `preserveUnownedMcpServers` and `preserveUnownedHooks`, with a JSONC parser that keeps no other value. It never opens a file under `.rulesync/`. | Each plain-home target that Rulesync's global layout writes for a listed target and feature (`"*"` lists all), from the "Rulesync global output" column of section 2, owner `external` |
| Rulesync fence | A root rules file (`CLAUDE.md`, `AGENTS.md`, `QWEN.md`, `GEMINI.md`) holding the line `<!-- Generated by Rulesync -->`, which appears only with `preserveUnmanagedRuleContent` [rs-global "Keeping hand-written content"]. The detector checks for that exact line and keeps nothing else. | That file, owner `external` |
| Link | An entry of the home that is a symbolic link | The link's canonical target, attributed to whatever owns the home it resolves into |
| Unclaimed file | A file or directory at a target path that no manifest of ADE lists | That path, owner `unknown` |

No hint proves that no other generator exists, as accounts.md 2.5 says. A manager's own marker files and folders (for example `.orca-managed-home` in another manager's Codex homes) are unknown names to ADE and are not read: ADE knows no other tool's layout (accounts.md 2.2), and such a home is covered by the "Unclaimed file" row.

### 1.4 Keep existing generator

The default whenever a hint exists, and the only choice offered for a target owned through a link by another home. The account keeps `projection: external`. ADE writes nothing in the home (1.2), so the home keeps receiving its existing source exactly as before. Folder and hook trust stay the vendor's interactive steps, done by the owner in the client. What the owner still gets from ADE in such a home: the per-launch adapter files of adapters.md and, where turned on, the memory server of section 4.

### 1.5 Adopt existing source

Adoption makes ADE the generator for the targets the old generator wrote, in place, after the owner sees and approves each one. Card S10-n (accounts.md 8) carries the account side; S11 carries the steps:

1. Preview. ADE lists, from names only: the source's targets and features, its skills (directory names), rules (file names), MCP servers (names), and per home the canonical targets the old generator writes, each marked file, skill directory or key path, with its current size and hash.
2. Import into ADE's source (1.6): the portable parts of the Rulesync input tree (`rules/`, `skills/`, `mcp.jsonc`, `hooks.jsonc` when present), with the MCP and secret rules of section 5. Folders Rulesync does not define (the reference setup has `antigravity/` and `projects/` beside them) are listed as not imported and stay in the owner's source. Hooks from the source are imported disabled (section 3.4).
3. Parity in scratch. ADE generates the imported revision with its pinned Rulesync (1.7) for the old source's targets and features and compares the scratch output with the live canonical targets, byte for byte for files and value for value for key paths. Every difference is listed with its path; a version difference between the owner's Rulesync and ADE's pinned one shows up here, not after the first write. The owner approves the list or stops.
4. Handover. The owner stops the old generator from writing these targets: removes them from its configuration, or stops running it. ADE cannot stop a wrapper script or a scheduled run, and says so. Then the owner confirms in the same dialog, which sends `account.update` with `projection: ade` and `confirm_sole_writer: true` (accounts.md 2.5).
5. Adopted manifest. ADE records the live targets' hashes as manifest 0, owner `ade`, with the revision imported in step 2. It writes nothing yet.
6. First projection. Only now, and only into the targets of manifest 0. A later run of the old generator changes a target behind ADE and is a foreign write (1.8).

The original source and every credential stay where they were; adoption copies, it never moves. Undo: «Перестать управлять» sets `projection: none`; ADE leaves every file as it is and keeps the manifests for reference.

### 1.6 Source, revisions and manifests

- Source. One Git repository in `<data>/source/` (`~/.local/share/ade/source` on Linux, platform.md 4.2) in Rulesync's input layout (`.rulesync/` plus ADE's own `rulesync.jsonc`). Each approved change is one commit, the revision. The core makes the commits through its own Git operations (core-ipc.md); nothing runs Rulesync against the repository's working tree except the generation of 1.7.
- Manifest. One file per account and completed projection, `<data>/projection/<account id>/<n>.json`, written last as the commit point of 1.7. Each entry: the canonical target, its kind (`file`, `dir`, `key`), the key path for `key` (segments from the document root, as Rulesync's plan writes `keyPath` [rs-cli "JSON output" plan]), the SHA-256 of the bytes (`file`), of the sorted list of relative path, mode and SHA-256 (`dir`), or of the value's canonical JSON serialization (`key`), the file mode, the source revision, and the owner. A manifest holds hashes only, never content, including for `external` targets. The core keeps the last five manifests per account and every manifest a rollback names.
- Plan. ADE takes the list of targets from Rulesync's own plan, `rulesync generate --dry-run --json`, version 4 at v46.0.0, whose operations are `write` or `delete` of a `file`, `directory` or `key` with a `keyPath`. Rulesync asks consumers that authorize operations to refuse a version they do not know [rs-cli]; ADE does: an unknown plan version stops the generation with `projection_failed` (`reason: "plan_version"`).

### 1.7 Generation and atomic activation

ADE never runs Rulesync against a real home. Each projection:

1. Scratch. A fresh private directory `<state>/projection-scratch/<account id>/<n>/` (`Paths::ensure_private_dir`). ADE runs its pinned Rulesync (1.10) with `HOME` set to the scratch directory and `HOME_DIR` removed from the environment, from a checkout of the revision, with `--global`, `--targets <one client target>`, `--features <the account's approved features>`, `--delete false` on the command line, and its own `rulesync.jsonc` with `preserveUnownedMcpServers: true` and `preserveUnownedHooks: true`. The scratch output then has Rulesync's global layout under the scratch directory (`.claude/`, `.claude.json`, `.codex/`, `.agents/skills/`, `.qwen/`, `.gemini/`).
2. Validate. Every scratch path must be one of the client's rows in section 2; any other path stops the projection (`reason: "unexpected_output"`). No symbolic link may appear in the scratch tree. Every MCP `env`, `headers` and auth field must be a reference by name (section 5); a literal value stops the projection (`reason: "literal_secret"`) and is not logged.
3. Map. Each scratch path maps to the home path of section 2 (for example `<scratch>/.agents/skills/<name>/` to `<codex home>/skills/<name>/`). A key path in a scratch mixed file is ADE's key; Rulesync's editor pointer keys (`$schema` in `settings.json`) are dropped.
4. Check before writing. Each target's current state must equal the active manifest's entry (or be absent for a new target); anything else is a foreign write (1.8) and nothing is written.
5. Activate, target by target, through a journal in `<data>/projection/<account id>/journal`:
   - file: write a temporary file in the same directory, fsync, rename over the target;
   - skill directory: write the new directory beside it, then swap the two by rename and remove the old one;
   - key path: read the mixed file, apply only ADE's key paths, then re-hash the file just before the rename and abort if it changed since the read (the client may write it at any time); one retry, then `projection_failed` (`reason: "busy"`).
6. Commit. Write the new manifest last. On start, the core finishes or reverts an unfinished journal from the pre-images it recorded for ADE's own targets.

A target that the new revision no longer produces is deleted only when the active manifest lists it as `ade`'s; Rulesync's own `--delete` sweep is never used, since it removes skills other installers placed [rs-global "`delete` and shared user-scope directories"].

### 1.8 Foreign writes and pausing

The core compares an account's `ade` targets with the active manifest before every projection and rollback, at most once a minute while the accounts screen is open, and before a launch on that account (size and modification time first, the hash only when they differ). A target that was changed, removed, or gained an entry (a new file in an ADE skill directory) is a foreign write:

- The account's projection state becomes `paused` with the affected paths. The bytes stay exactly as found: ADE does not overwrite, move or copy them.
- «Ждёт вас» shows one item per account, naming the paths and not their content. Launches on the account continue; only projection and rollback wait.
- The owner chooses «Взять изменения в источник» (ADE imports the changed targets into a new source revision, using the import rules of section 5, then projects it; the manifest then matches) or «Вернуть версию adehq» (ADE shows the paths it will overwrite and writes the active manifest's revision back). A target that is a link at check time is treated as removed.

Wire additions for card S11-b: `AccountProjectionState` (`ok`, `paused`, `failed`) with `paths` on the account record, `account.projection.get`, `account.projection.apply`, `account.projection.rollback`, `account.projection.resolve` (`take_changes` or `restore`), the event `account.projection.updated`, and the error `projection_failed` with the reasons named in this section.

### 1.9 Rollback

Rollback projects an earlier manifest's revision through the same steps of 1.7, after the check of 1.8. It touches only targets the active or the chosen manifest lists as `ade`'s: a target added since the chosen manifest is deleted, one removed since is restored. It never restores the old generator's output on an adopted home: manifest 0 records hashes, not content, so the oldest version ADE can restore is the first revision it projected.

### 1.10 Pinned Rulesync

ADE ships Rulesync v46.0.0 (tag published 2026-12-10 11:19 UTC), MIT licensed [rs-license], as the npm package with its registry integrity, run by the Node runtime S10's installer card provides. It is ADE's own copy: ADE never calls a Rulesync the owner installed, and never changes his. An update of the pinned version is a card of its own that re-runs the parity fixtures of section 7.

## 2. Projection per client

Rulesync's support for the four targets at v46.0.0 [rs-tools], where "global" is Rulesync's user-scope mode, the one ADE uses:

| Client | Target | rules | ignore | mcp | commands | subagents | skills | hooks | permissions |
| --- | --- | --- | --- | --- | --- | --- | --- | --- | --- |
| Claude Code | `claudecode` | project, global | project | project, global | project, global | project, global | project, global | project, global | project, global |
| Codex | `codexcli` | project, global | | project, global | global | project, global | project, global | project, global | project, global |
| Qwen Code | `qwencode` | project, global | project | project, global | project, global | project, global | project, global | project, global | project, global |
| Antigravity CLI | `antigravity-cli` | project, global | project | project, global | project, global | project, global | project, global | project, global | global |

S11 projects four features: `rules`, `skills`, `mcp` and reviewed `hooks` (the build plan's "skills, rules, reviewed hooks and MCP definitions"). Commands, subagents, ignore and permissions are not projected in S11. OpenCode, the fifth target of the reference source, is not projected until its adapter qualifies (the build plan's S10 table); its targets stay with the owner's generator.

Mechanisms, as the task names them:

- **Overlay**: files outside every home, owned by ADE, that a launch through ADE names with a flag or variable. Nothing in the home changes; only launches through ADE's launcher (role tabs and ADE shell tabs, accounts.md 3.3) see it.
- **ADE file**: a whole file or skill directory in the home that ADE alone writes, recorded in the manifest. In a created home every row is approved by creating the home; in an adopted home only the rows the adoption preview listed and the owner approved.
- **ADE keys**: named key paths in a mixed file; the client's and the owner's other keys are never touched.
- **Proposal**: ADE shows the exact change; the owner applies it with his own generator or by hand.

In the tables, "Rulesync global output" is the path under the scratch `HOME` (1.7) and "Home path" is where ADE writes it. In a created home the home path is under `<data>/accounts/<client>/<account id>/` (accounts.md 2.4); in an adopted plain home it is the same path in place.

### 2.1 Claude Code

Home: `CLAUDE_CONFIG_DIR` or `~/.claude` (accounts.md 1.2); `.claude.json` lies inside the home when the variable is set and beside `~/.claude` otherwise [cc-claude-directory].

| Feature | Rulesync global output | Home path (created / adopted plain) | Created home | Adopted, `ade` | Kept or `none` |
| --- | --- | --- | --- | --- | --- |
| Root rules | `.claude/CLAUDE.md` [rs-formats "Claude Code root file note"] | `<home>/CLAUDE.md` / `~/.claude/CLAUDE.md` | ADE file | ADE file | nothing |
| Other rules | `.claude/rules/<name>.md` [rs-formats line on global non-root rules] | `<home>/rules/<name>.md` / `~/.claude/rules/<name>.md` | ADE file, per file | ADE file, per file | nothing |
| Skills | `.claude/skills/<name>/` | `<home>/skills/<name>/` / `~/.claude/skills/<name>/` | ADE file, per skill directory | ADE file, per skill directory | nothing |
| MCP servers | `.claude.json` `mcpServers.<name>` [rs-formats MCP block note] | `<home>/.claude.json` / `~/.claude.json` | ADE keys | ADE keys | nothing |
| Reviewed hooks | `.claude/settings.json` `hooks` | `<home>/settings.json` / `~/.claude/settings.json` | ADE keys (`hooks`; a hook another program adds there is a foreign write) | ADE keys, only if the old generator wrote them | nothing |
| ADE's own hooks and status line | none | none: per-launch `--settings` file (adapters.md 4.1) | overlay | overlay | overlay |
| Memory server | none | none: per-launch `--mcp-config <generation_dir>/claude-mcp.json` [cc-cli `--mcp-config`] | overlay | overlay | overlay, if turned on |

What the owner sees in Claude Code: the projected skills in `/skills` and the `/` menu, the rules as loaded memory, the MCP servers in `/mcp`, and in launches through ADE the `ade-memory` server where memory is on. Personal skills win over a same-named project skill [cc-skills "Resolve skills that share a name"].

Claude Code also offers a full overlay without touching the home: `--add-dir <dir>` loads `<dir>/.claude/skills/` and, with `CLAUDE_CODE_ADDITIONAL_DIRECTORIES_CLAUDE_MD=1`, `<dir>/CLAUDE.md` and `<dir>/.claude/rules/*.md` except path-gated rules [cc-skills "Load skills from a directory outside the project"; cc-memory "Load from additional directories"]. S11 does not use it for the source: a personal skill of the same name wins and the added one is renamed with a prefix [cc-skills], so an overlay cannot update a skill the home already has. It stays available for a later "only in ADE sessions" choice (O-3).

### 2.2 Codex

Home: `CODEX_HOME` or `~/.codex` (accounts.md 1.2).

| Feature | Rulesync global output | Home path (created / adopted plain) | Created home | Adopted, `ade` | Kept or `none` |
| --- | --- | --- | --- | --- | --- |
| Rules (root and folded non-root rules) | `.codex/AGENTS.md` [rs-formats "Codex CLI note"] | `<home>/AGENTS.md` / `~/.codex/AGENTS.md` | ADE file | ADE file | nothing |
| Skills | `.agents/skills/<name>/` [rs-formats "Takt-driven Codex note"] | `<home>/skills/<name>/` / `~/.agents/skills/<name>/` | ADE file, per skill directory | ADE file, per skill directory | nothing |
| MCP servers | `.codex/config.toml` `mcp_servers.<name>` | `<home>/config.toml` / `~/.codex/config.toml` | ADE keys, per server | ADE keys, per server | nothing |
| Reviewed hooks | `.codex/hooks.json` [rs-formats Codex hooks note] | `<home>/hooks.json` / `~/.codex/hooks.json` | ADE file, composed with ADE's own hooks (3.2) | ADE file, only if the old generator wrote it | nothing |
| ADE's own hooks | none | `<home>/hooks.json` (3.2) | ADE file | proposal, unless the owner approves the file by name | proposal |
| ADE's hook trust | none | `<home>/config.toml` `hooks.state."<key>".trusted_hash` for ADE's own keys (3.2) | ADE keys, through Codex's app-server | ADE keys, same way | none: the owner trusts in `/hooks` |
| `notify` and effort, if `-c` goes (adapters.md R3) | none | `<home>/config.toml` `notify` and `[profiles.ade-effort-<level>]` | ADE keys | proposal | proposal |
| Memory server | none | `<home>/config.toml` `mcp_servers.ade-memory` (section 4) | ADE keys | ADE keys, approved by name | proposal |

Skills need care. Codex loads user skills from `$CODEX_HOME/skills`, which its source calls the "Deprecated user skills location ... kept for backward compatibility", and from `$HOME/.agents/skills` [cx-src `host_roots.rs`; cx-best-practices]. `~/.agents/skills` belongs to the OS user, not to a home: every Codex home and Qwen Code (its second personal root [qw-skills]) read it. So:

- In a created home ADE maps Rulesync's `.agents/skills/` to `<home>/skills/` and never writes `~/.agents/skills`.
- In the adopted plain home the target is `~/.agents/skills/<name>/` itself, because that is what Rulesync wrote there; the preview says that every Codex home and Qwen Code on the machine see those skills.
- If Codex drops the deprecated root, per-home Codex skills end; risk R2.
- `config.toml` has no key for another skill root [cx-src `ext/skills/src/config.rs`]. The app-server's `skills/extraRoots/set` sets extra roots for its own process "without persisting them" [cx-app-server], so it does not reach an interactive `codex`.

What the owner sees in Codex: the skills in `/skills` and the skill picker, the rules as `AGENTS.md`, the MCP servers in `/mcp`, and ADE's two hooks in `/hooks` as trusted.

### 2.3 Qwen Code

Home: `QWEN_HOME` or `~/.qwen` (accounts.md 1.2). Qwen keeps its global directory, rules and skills under `QWEN_HOME` [qw-rules; qw-src `storage.ts` `getGlobalQwenDir`]; that `QWEN.md` follows it too is my inference from the same function, checked by S11-c.

| Feature | Rulesync global output | Home path (created / adopted plain) | Created home | Adopted, `ade` | Kept or `none` |
| --- | --- | --- | --- | --- | --- |
| Root rules | `.qwen/QWEN.md` [rs-formats "Qwen Code note"] | `<home>/QWEN.md` / `~/.qwen/QWEN.md` | ADE file | ADE file | nothing |
| Other rules | `.qwen/rules/<name>.md` | `<home>/rules/<name>.md` / `~/.qwen/rules/<name>.md` | ADE file, per file | ADE file, per file | nothing |
| Skills | `.qwen/skills/<name>/` [rs-formats "Qwen Code skills note"] | `<home>/skills/<name>/` / `~/.qwen/skills/<name>/` | ADE file, per skill directory | ADE file, per skill directory | nothing |
| MCP servers | `.qwen/settings.json` `mcpServers.<name>` | `<home>/settings.json` / `~/.qwen/settings.json` | ADE keys | ADE keys | nothing |
| Reviewed hooks | `.qwen/settings.json` `hooks` | same file | ADE keys | ADE keys, only if the old generator wrote them | nothing |
| ADE's own hooks | none | none: per-launch system defaults file (adapters.md 4.4) | overlay | overlay | overlay |
| Memory server | none | none: `mcpServers.ade-memory` in the same per-launch defaults file | overlay | overlay | overlay, if turned on |

The defaults file is the lowest settings scope, so a server of the same name in the owner's settings wins (my inference from the scope order of adapters.md 4.4). It could also carry `skills.directories`, which is "Merged as a union across settings scopes" and loads after `~/.qwen/skills/` and `~/.agents/skills/` [qw-settings `skills.directories`]; S11 does not use it for the source, for the reason given for Claude Code in 2.1.

What the owner sees in Qwen Code: the skills in its skill list, the rules in loaded context, the MCP servers in `/mcp`.

### 2.4 Antigravity CLI

Antigravity has one home, the OS user's `~/.gemini/antigravity-cli`, with no variable (accounts.md 1.2, 2.4), so there is no created Antigravity home. Several of its global files sit in `~/.gemini/config/`, which the Antigravity App and IDE read as well [ag-skills; ag-rules; ag-mcp]. Any write there changes the App too, and the adoption preview says so on each such row.

| Feature | Rulesync global output | Home path | Adopted, `ade` | Kept or `none` |
| --- | --- | --- | --- | --- |
| Root rules | `.gemini/GEMINI.md` [rs-tools Antigravity note] | `~/.gemini/GEMINI.md` (read by the App too) | ADE file | nothing |
| Other rules | `.gemini/config/rules/<name>.md` | `~/.gemini/config/rules/<name>.md` (App too) | ADE file, per file | nothing |
| Skills | `.gemini/antigravity-cli/skills/<name>/` | `~/.gemini/antigravity-cli/skills/<name>/` (CLI only [ag-skills]) | ADE file, per skill directory | nothing |
| MCP servers | `.gemini/config/mcp_config.json` `mcpServers.<name>` [rs-formats "Antigravity note"] | `~/.gemini/config/mcp_config.json` (App and IDE too) | ADE keys | nothing |
| Reviewed hooks | `.gemini/config/hooks.json` key `rulesync` [rs-formats Antigravity hooks note] | `~/.gemini/config/hooks.json` | ADE keys (the generated hook name) | nothing |
| ADE's own hooks and status line | none | none: per-launch workspace plugin and `--settings` (adapters.md 4.5) | overlay | overlay |
| Memory server | none | none: the per-launch workspace plugin's MCP configuration | overlay, after S11-c records it | overlay, if turned on |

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

What Codex does [cx-hooks "Where Codex looks for hooks", "Review and trust hooks"; cx-src `discovery.rs`, `config_rules.rs`, `lib.rs` at `rust-v0.177.1`]:

- It reads user hooks from `$CODEX_HOME/hooks.json`; user and system hooks load in untrusted projects too.
- A non-managed hook runs only when trusted. Trust is recorded against the hook's current hash: a new or changed hook is skipped until reviewed. Managed hooks (system, MDM, cloud, `requirements.toml`) are trusted by policy.
- In the source, trust is the key `hooks.state."<key>".trusted_hash` read from the user `config.toml` (and the session-flags layer). The key is `<source path>:<event label>:<group index>:<handler index>`, and the hash is a `sha256:` digest of the normalized event, matcher and handler (command, timeout, async, status message, context limit). The script's content is not hashed for a non-plugin hook.
- The app-server's `hooks/list` returns each hook's `key`, `currentHash` and `trustStatus` (`managed`, `untrusted`, `trusted`, `modified`), and `config/batchWrite` applies edits atomically to the user's `config.toml` [cx-app-server method list; cx-src `HookMetadata.ts`, `HookTrustStatus.ts`].

ADE's file. In every Codex home ADE manages, `<home>/hooks.json` holds ADE's two entries first in their event arrays, so their keys keep group index 0 whatever reviewed hooks follow:

```json
{
  "description": "adehq session binding. Managed by adehq; edits pause adehq's updates to this home.",
  "hooks": {
    "SessionStart": [
      { "hooks": [{ "type": "command", "command": "'<data>/bin/ade-hook' --ade-hook codex_hook SessionStart", "timeout": 5 }] }
    ],
    "PermissionRequest": [
      { "hooks": [{ "type": "command", "command": "'<data>/bin/ade-hook' --ade-hook codex_hook PermissionRequest", "timeout": 5 }] }
    ]
  }
}
```

- No matcher: `SessionStart` must report every source (`startup`, `resume`, `clear`, `compact`, `fork`) for the transitions of adapters.md 5.2, and `PermissionRequest` every tool.
- The forwarder prints nothing and exits 0 (adapters.md section 3). For `SessionStart`, plain stdout would become developer context; for `PermissionRequest`, no decision leaves Codex's normal approval prompt [cx-hooks `SessionStart`, `PermissionRequest`].
- `<data>/bin/ade-hook` is a stable path that the installer points at the current core binary. The hash covers the command string, so a version-dependent path would make every ADE update untrust the hooks. The path is written with the account's canonical `<data>`, quoted as adapters.md 4.1 quotes the forwarder.
- `codex_hook` is a new `<source>` for the forwarder; S11-b adds it to the `adapter_report_args.source` enum of `common.schema.json`, which today lists `claude_hook`, `claude_statusline`, `codex_notify`, `qwen_hook` and `antigravity_hook`.
- In a created home the file is ADE's whole. Reviewed hooks from the source (3.4) are appended after ADE's groups by the same composer, never by Rulesync writing the live file.

Reaching trust without `--dangerously-bypass-hook-trust`. The recommended path, in an ADE-managed home only:

1. After projecting `hooks.json`, ADE shows the owner its own dialog: the two entries exactly as written, what each reports, and that Codex runs them in every Codex session of that home (including one started outside ADE, where the forwarder finds no `ADE_*` variables and does nothing).
2. On approval, the core starts `codex app-server` with that home's environment (the bounded probe of accounts.md 1.5), calls `hooks/list` with the home as `cwds`, and selects the entries whose `sourcePath` is `<home>/hooks.json`, whose `command` is ADE's and whose `trustStatus` is not `trusted`.
3. It writes `hooks.state."<key>".trusted_hash = "<currentHash>"` for exactly those keys with one `config/batchWrite`. Codex computed the hash; ADE never computes or stores its own version of it.
4. It calls `hooks/list` again and requires `trustStatus: "trusted"` for both. Otherwise the role shows `hooks_pending` with the fallback below.
5. The manifest records these two key paths as ADE keys of `<home>/config.toml`.

Fallback, and the path in a home ADE does not manage: the owner opens `/hooks` in a Codex tab and trusts the two entries; Codex records the same state [cx-hooks]. In a kept home the entries themselves are a proposal (2.2): ADE shows the JSON above for the owner to add with his own generator.

Not used, and why:

- `--dangerously-bypass-hook-trust`: it also runs every enabled untrusted hook, the repository's included (adapters.md 4.2).
- Hooks and trust passed with `-c` (the session-flags layer): it relies on the deprecated `-c` (adapters.md R3) and grants trust with no review and no record.
- `/etc/codex/hooks.json` or `requirements.toml` managed hooks: they need root and apply to every user of the machine.
- A Codex plugin with bundled hooks: it needs an install and enable step in the home anyway, and its content hash changes with every ADE update [cx-hooks "Plugin-bundled hooks"].

The `hooks.state` key is source-derived, not in the docs. S11-b pins it in a fixture at the pinned Codex version and keeps the `/hooks` fallback for any version where step 4 fails. When Codex changes the key format, the fallback still works and only the convenience is lost.

Stability. The trust stays valid while the key and hash stay the same: the file path, the event, ADE's group at index 0, and the handler fields. ADE changes the handler only in a release note that says Codex will ask once more. The owner's own edits to ADE's entries are foreign writes (1.8).

### 3.3 What the forwarder adds for Codex

A home-level hook runs for every Codex process in that home, not only for the one ADE launched. Three cases, and the rule for each:

- A `codex` the owner starts outside ADE: no `ADE_TERMINAL_ID` or `ADE_GENERATION` in its environment, so the forwarder sends nothing (adapters.md section 3, point 2).
- A nested `codex` the agent starts from its tool shell inside the tab: it inherits the `ADE_*` variables. Codex runs a hook as `<shell> -lc <command>` with a filtered snapshot of its own environment [cx-src `command_runner.rs`]. The forwarder therefore also reports its parent process chain up to four levels. The core accepts a `codex_hook` report only when the first process in that chain whose executable is the account's `codex` program is the generation's root process (the PTY's root, adapters.md 2.1 step 4). Any other report is dropped and counted, and it does not mark the binding `unverified`. That narrows adapters.md 5.2's Codex row ("a `SessionStart` hook report with another id makes it `unverified`") to reports from the root process.
- The generation's own `codex`: its first `SessionStart` with `source: "startup"` (new) or the expected id with `source: "resume"` (resume) binds the session as adapters.md 5.2 describes for S2-5. `PermissionRequest` gives `waiting_approval` (adapters.md 6.3).

S2-5's fixtures add a nested `codex exec` inside the tab beside the existing fixture of an ordinary `codex` started beside the tab.

### 3.4 Reviewed hooks from the source

Hooks in ADE's source (imported or added) are executable code. Each enters a revision disabled. The owner reviews its command in ADE and enables it per client, and only enabled hooks are passed to Rulesync's `--features hooks` generation. For Codex they are then also subject to Codex's own trust (3.2, `/hooks`), which ADE does not grant for them: ADE writes trust only for its own two keys.

## 4. Basic Memory as a bundled local MCP process

| Item | Contract |
| --- | --- |
| Version | Basic Memory v1.1.0 (tag published 2026-12-06 18:01 UTC), the release read for this contract [bm-release]. ADE runs its own pinned copy and never the owner's installed one. |
| Licence | GNU AGPL v3 [bm-license]. Obligations for S7 below. |
| Process | `basic-memory mcp` over stdio, one process per client session [bm-src `cli/commands/mcp.py`]. Every MCP entry ADE writes or passes runs ADE's launcher `<data>/bin/ade-memory` (the core binary in a second mode, as the forwarder is). The launcher reads `ADE_MEMORY_DIR`. With it, it sets `BASIC_MEMORY_CONFIG_DIR` to that workspace's directory and replaces itself with the pinned `basic-memory mcp --project <name>`. Without it, it answers as an MCP server with no tools. ADE neither links nor imports Basic Memory code. |
| Isolation from the owner's own copy | Basic Memory reads its config and database from `BASIC_MEMORY_CONFIG_DIR`, "so each process/worktree can isolate config and database state"; without it, it would use `$XDG_CONFIG_HOME/basic-memory` or `~/.basic-memory` [bm-src `config_models.py` `resolve_data_dir`]. Because ADE's entry always goes through the launcher, a session outside ADE, or in a project without memory, gets an empty `ade-memory` server and never the owner's own notes. The owner's own Basic Memory, its projects and its cloud settings are never read or changed. |
| Per-workspace folder | One workspace per ADE project by default: Markdown in `<data>/memory/<project id>/notes/` (the owner may pick another folder), config and index in `<data>/memory/<project id>/bm/`, which holds a config with exactly one local project pointing at that folder. The server also gets `--project <name>` ("Restrict MCP server to single project"). `BASIC_MEMORY_PROJECT` is not used: v1.1.0 warns it "is not supported anymore". |
| Access scope | Offered at onboarding and in project settings: this project only (default), or a shared workspace the owner names for several projects. A role gets the memory entry only in a project whose scope includes it; a role in another project cannot reach the folder through ADE. |
| Entry per client | Claude Code: `--mcp-config <generation_dir>/claude-mcp.json`, with `ADE_MEMORY_DIR` in the entry's `env`. Qwen Code: `mcpServers.ade-memory` in the per-launch defaults file, the same way. Antigravity: the per-launch workspace plugin, after S11-c records it. Codex has no per-launch MCP entry without the deprecated `-c`, so: `mcp_servers.ade-memory` in a managed home's `config.toml` with `env_vars = ["ADE_MEMORY_DIR"]`, and ADE puts `ADE_MEMORY_DIR` in the launch environment only for a project with memory on (Rulesync documents `envVars` as Codex's way to pass shell variables to a server [rs-formats "Codex-specific: pass shell env vars"]); in an unmanaged Codex home, a proposal. The value is a path, not a secret. The server name is always `ade-memory`, so it never collides with a `basic-memory` server the owner already has. |
| Offline | No hosted account, no cloud sync, no API key: a fresh config directory has no cloud project. The default local embedding model (`fastembed`, `bge-small-en-v1.5` [bm-src `config_models.py`]) is fetched on first semantic indexing unless bundled (my inference from the provider). S11-d either bundles the model files with their licence or switches semantic indexing off, and records which. |
| Tests | Client setup per client, isolation of two projects (one cannot read the other's notes), and a read and write round trip with synthetic notes, all on CI with fake homes. |

Obligations to settle before S7 packages it (the release review owns the licence decision):

- Ship Basic Memory's `LICENSE` and copyright notice, and list it in the component licence inventory with its exact version and its Python dependencies' licences.
- Offer the corresponding source for the exact shipped version: the upstream tag, any patch ADE applies (none planned), and the build instructions for the bundled runtime.
- Keep it a separate program that ADE starts with arguments and environment only. Process separation is an architectural choice, not a licence conclusion.
- Network use: AGPL section 13 concerns users interacting with a modified program over a network. ADE runs Basic Memory unmodified on the owner's machine, and the phone reaches the core, not Basic Memory. The release review confirms this reading.
- Python runtime: Basic Memory needs Python 3.12 or later [bm-readme]. S11-d chooses between a bundled pinned runtime with its wheels and the vendor's `uv` path, and records the licences of whatever is bundled.

Rulesync's MIT licence and copyright notice ship the same way (1.10) [rs-license].

## 5. Generic import of existing homes

The import of the build plan ("Generic import of existing client homes") holds as written there. This section pins its file access and its secret rules for the implementation.

Scope: any Claude Code or Codex home the owner selects, including homes made by another agent manager, which are ordinary client folders to ADE. Qwen Code and Antigravity import come later.

Inventory, before selection: names, kinds, modes and link targets only, as the scan of accounts.md 2.2. A link is shown with its resolved path ("linked to `~/.claude/skills`"). Its target is offered for import only when it lies under a root the owner approves; a link that leaves the approved roots is skipped and listed.

After the owner selects a home, the importer may open only these files, each bounded to 1 MiB and read once:

| Client | Files the importer may open | What it keeps |
| --- | --- | --- |
| Claude Code | `settings.json` in the home; the matching `.claude.json` (inside the home with `CLAUDE_CONFIG_DIR`, else `~/.claude.json`); a specifically selected workspace `.mcp.json`; `CLAUDE.md`, `rules/*.md`; for each selected skill `skills/<name>/SKILL.md` and the files of that folder | `showTurnDuration`; for each approved `mcpServers` entry only the transport `type` and whether a catalogue server matched; rules and skills as files, copied byte for byte into ADE's source after the owner's approval |
| Codex | `config.toml` in the home; `AGENTS.md`; for each selected skill `skills/<name>/SKILL.md` (and `~/.agents/skills/<name>/` when the owner selects it) and the files of that folder | `model_reasoning_effort` if it is in the selected model's enumeration, `model_reasoning_summary` if it is `auto`, `concise`, `detailed` or `none`; for `mcp_servers` only the transport class and whether a catalogue server matched |

Rules for every file:

- The importer never opens a credential, token or state file, whatever its name suggests: Claude Code's `.credentials.json`; Codex's `auth.json`, `auth.json.lock` and `.sqlite` files; Qwen's `oauth_creds.json`; `mcp-oauth-tokens.json`; any `.env`; any keyring. It opens only the allowlist above. A path not on the allowlist is never opened, so a new credential file a vendor adds later is never opened either.
- The bounded parser drops the subtrees `env`, `headers`, `http_headers`, `env_http_headers`, `bearer_token_env_var`, `env_vars`, `auth` and the other auth keys in memory before it builds the typed preview. Raw server ids, commands, arguments, URLs and hooks are dropped too; a server is rebuilt from an approved catalogue entry or configured in ADE by the owner.
- `.claude.json` also holds account and UI state; the parser keeps nothing of it beyond the row above.
- Errors carry a code and the file name, never input text. Raw input and discarded values never reach logs, the store, generated files or previews.
- Skill folders are copied as they are after the owner sees the file list. ADE does not log or index their content.

Secret references in ADE's source and in projected files (the build plan's "MCP references and acceptance" section): only named references, `${VAR}` where the client documents expansion (Claude Code `.claude.json` and `.mcp.json` [cc-mcp]; Qwen Code settings, adapters.md 4.4), and for Codex the variable names in `bearer_token_env_var`, `env_http_headers` and `env_vars`, which Rulesync writes from its canonical fields [rs-formats "Codex CLI key-translation note"]. ADE never expands them on disk. A server whose secret needs a client without verified expansion (Antigravity's `mcp_config.json` until S11-c verifies it) is not projected. Values live in the OS secret store and reach only the launched child's environment, as accounts.md 1.7 and platform.md 6 describe.

Transcript adoption and history stay as the build plan and accounts.md 5.5 say; S11 adds nothing to them.

## 6. The owner's existing setup

The reference machine is the first case every S11 card must handle. What it is, from file names, link targets and the Rulesync configuration's target and output keys, read on 2026-12-11; no rule, skill, settings or credential content was opened:

- Source. A central Rulesync folder `~/.config/rulesync/` holding `rulesync.jsonc` and a `.rulesync/` input tree with `rules/`, `skills/`, `mcp.jsonc` and two folders Rulesync does not define (`antigravity/`, `projects/`), plus the owner's own wrapper scripts, state and backup files that run Rulesync. The configuration names the targets `claudecode`, `codexcli`, `qwencode`, `opencode` and `antigravity-cli`, the features `rules`, `skills` and `mcp`, `delete: false` and `preserveUnownedHooks`; it has no `global`, `outputRoots` or input-root key. The installed Rulesync is 43.18.1; ADE pins 46.0.0 (1.10).
- Where it writes. With no `global` key and no output root, the wrapper must choose global mode on the command line, and Rulesync's global layout puts the output in the plain homes `~/.claude`, `~/.claude.json`, `~/.codex`, `~/.agents/skills`, `~/.qwen` and `~/.gemini` (my inference; the wrapper was not read). The plain homes hold the entries that layout produces.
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
- Codex roles in these homes start new sessions only, with no Resume, move or usage (adapters.md 5.2), until the owner adds ADE's two hook entries himself (3.2, proposal) and trusts them in `/hooks`. Both steps are his; ADE detects the result with `hooks/list` or the first `codex_hook` report.
- Memory is off until he turns it on for a project. Then each launch gets the `ade-memory` server per launch (section 4), which also leaves the homes untouched, except in Codex, where it stays a proposal in these homes.

What adoption would change, if he chooses it later (1.5):

1. He stops the wrapper from writing the four clients' targets; `opencode` can stay with it, since ownership is per target.
2. ADE copies `rules/`, `skills/` and `mcp.jsonc` into its own source, with MCP secrets as references only; the two non-Rulesync folders stay in his source.
3. ADE generates with Rulesync 46.0.0 in scratch and lists every difference from what 43.18.1 wrote, before anything is written.
4. ADE then writes exactly the targets his Rulesync writes today: `~/.claude/CLAUDE.md`, `~/.claude/rules/*`, `~/.claude/skills/<name>/`, `~/.claude.json` `mcpServers`, `~/.codex/AGENTS.md`, `~/.agents/skills/<name>/`, `~/.codex/config.toml` `mcp_servers`, `~/.qwen/QWEN.md`, `~/.qwen/rules/*`, `~/.qwen/skills/<name>/`, `~/.qwen/settings.json` `mcpServers`, `~/.gemini/GEMINI.md`, `~/.gemini/config/rules/*`, `~/.gemini/antigravity-cli/skills/<name>/` and `~/.gemini/config/mcp_config.json` `mcpServers`. The Claude Code profiles keep receiving the linked parts through their links, unchanged.
5. The other manager's own files in its homes stay `unknown` and untouched. A Codex home of that manager gets ADE's hooks only if the owner approves `hooks.json` there by name, which would conflict with that manager's own `hooks.json`; the default stays a proposal.
6. A later run of his wrapper or of that manager over an adopted target is a foreign write: ADE pauses and shows the paths (1.8).

## 7. S11 implementation cards

Sizes as in accounts.md 8: S up to about 300 changed lines, M about 300 to 800, L about 800 to 1,500. "Reads only" means the card's code writes into no client home, created or adopted. Such cards may start before the owner's answer on the summary. "Writes to homes" cards wait for that answer.

| # | Card | Kind, size | Needs | Home writes | Observable acceptance |
| --- | --- | --- | --- | --- | --- |
| S11-a | Bundled Rulesync and the generation engine: the pinned v46.0.0 package with integrity, the source repository (1.6), scratch generation with `HOME` set to scratch (1.7 steps 1 to 3), the plan reader with the version check, validation (`unexpected_output`, `literal_secret`, links), manifests and hashes, the read-only reconciliation that reports foreign writes (1.8) without acting, and generator detection (1.3) | implementation, L | S10-a, this contract | reads only | CI: the same revision generates byte-identical scratch output twice; a fixture source with a literal secret, a symbolic link or an unknown plan version fails with its reason; a fixture home with a Rulesync source lacking `global`, a fenced root file and a linked profile gets the owners of section 6's table; nothing outside the scratch directory changes (checked by a tree hash of the fake home) |
| S11-b | Claude Code and Codex projection: activation with the journal (1.7 steps 4 to 6), pause and resolve (1.8), rollback (1.9), the wire additions of 1.8, Codex `hooks.json` with ADE's entries, the app-server trust path and fallback (3.2), the `codex_hook` source with the process-chain check (3.3) | implementation, L | S11-a, S10-d, S2-5 | writes to homes (waits for the owner) | CI with fake created homes: a projection writes exactly the rows of 2.1 and 2.2; a concurrent client write to `.claude.json` is not lost; a foreign edit pauses and its bytes survive both a projection and a rollback attempt; with a fake app-server the two ADE keys reach `trusted` and no other key is written; a nested `codex` in the tab and an ordinary `codex` beside it bind nothing |
| S11-c | Qwen Code and Antigravity projection: the rows of 2.3 and 2.4 (adopted Antigravity only), and the recording, on the test machine, of the Antigravity plugin's MCP server and of `${VAR}` expansion in `mcp_config.json` | implementation, M | S11-b | writes to homes (waits for the owner) | CI: exact rows of 2.3 for a created Qwen home; an Antigravity adoption fixture writes only the preview's targets and names the App-shared rows; recordings checked into the fixtures |
| S11-d | Basic Memory runtime: pinned v1.1.0 with its runtime, per-project config directories and folders, the `ade-memory` entries per client (section 4), the embedding model decision | implementation, M | S1 storage, S2 launch | reads only (writes ADE's own folders and per-launch files; the Codex entry in a managed home ships with S11-b) | CI: two projects cannot read each other's notes; a write and read round trip per client with a fake client; the owner's `~/.basic-memory` fixture is unchanged; no network access in the test |
| S11-e | Generic home import: inventory, the allowlisted parser and preview (section 5), copy of selected skills and rules into ADE's source | implementation, M | S11-a | reads only (writing a created home goes through S11-b) | CI: the build plan's canary fixtures (environment, headers, auth keys, a malformed line); the importer opens no path outside the allowlist (checked by a file-access trace); import of an externally managed, linked fixture home boots with the manager absent |
| S11-f | Consent and recommendations: the onboarding questions, the catalogue screen, add and skip, per-home revision status | implementation, M | S11-a (demo data first) | reads only (applying a choice calls S11-b or S11-c) | screenshots at phone and desktop widths; a skipped item installs nothing; per-home status shows each home's revision and paused state |
| S11-g | Chrome Bridge offer: the offer screen and consent flow of the build plan's "Optional tool offers" | implementation, S | S11-f | reads only (no client home; the extension's own install waits for its own consent) | nothing is installed before consent; skip and return later work |
| S11-h | Package provenance and integration: the component and skill licence inventory, notices for Rulesync and Basic Memory, artifact pins and their checks in CI | implementation, S | S11-a, S11-d | reads only | CI fails when a shipped component lacks an inventory row or a notice |
| S11-r | Research: redistributable catalogue and the AGPL review of section 4 | research, S | none | reads only | a written determination per obligation of section 4 and per catalogue entry |
| S11-u | Routine: package and licence receipt, drift-check timing on a home with 100 skills | routine, S | S11-a, S11-h | reads only | receipt attached; drift check time recorded with the machine named |

S10-n (accounts.md 8) is the adoption dialog on the account side and pairs with S11-b; it writes to homes through S11-b and waits with it.

Order: S11-a, S11-d, S11-e, S11-h and S11-r can start now. S11-f and S11-g follow S11-a's demo data. S11-b, S11-c and S10-n start after the owner answers.

## 8. Risks

| # | Risk | Plan |
| --- | --- | --- |
| R1 | Rulesync changes its global layout or plan format between pins. | ADE pins one version; the plan version check (1.6) and the path check (1.7) stop a projection instead of writing unexpected files; an update is its own card with the parity fixtures. |
| R2 | Codex removes the deprecated `$CODEX_HOME/skills` root. | Per-home Codex skills end; `~/.agents/skills` is per OS user. ADE then projects Codex skills only into a plain home the owner adopted, and says that every Codex home shares them. |
| R3 | Codex changes the `hooks.state` key or the hash. | 3.2 step 4 detects it; the `/hooks` fallback keeps working. |
| R4 | A client rewrites a mixed file while ADE writes it. | Re-hash before rename and one retry (1.7); `busy` otherwise. |
| R5 | The owner's old generator runs after adoption. | Foreign write, pause, bytes kept (1.8). |
| R6 | `~/.gemini/config` is shared with the Antigravity App. | The preview names every App-shared row; nothing is written there without adoption. |

## 9. Open items

| # | Item | Status |
| --- | --- | --- |
| O-1 | The owner's answer on the plain-language summary of this contract | Pending. Cards marked "writes to homes" wait for it. |
| O-2 | ADE writing Codex hook trust after the owner's approval in ADE's own dialog (3.2) instead of only through `/hooks` | Proposed here as the convenience path, with `/hooks` as the fallback; the lead confirms or keeps `/hooks` only. |
| O-3 | An "only in ADE sessions" choice for catalogue skills through overlays (Claude Code `--add-dir`, Qwen Code `skills.directories`, Antigravity's workspace plugin) in kept homes | Not in S11. It would let a kept home use ADE's catalogue without writes; a same-named skill of the home wins (2.1). |
| O-4 | accounts.md 2.5's two statements about Rulesync output roots and `"global": true` | Corrected in 1.3; accounts.md is left unchanged in this card. |

## 10. Sources read on 2026-12-11

- Rulesync at tag [`v46.0.0`](https://github.com/dyoshikawa/rulesync/tree/v46.0.0) (published 2026-12-10 11:19 UTC). rs-tools: [`docs/reference/supported-tools.md`](https://github.com/dyoshikawa/rulesync/blob/v46.0.0/docs/reference/supported-tools.md) (the table and the Antigravity deprecation note); rs-global: [`docs/guide/global-mode.md`](https://github.com/dyoshikawa/rulesync/blob/v46.0.0/docs/guide/global-mode.md) ("Note", "Keeping hand-written content in root rule files", "`delete` and shared user-scope directories"); rs-cli: [`docs/reference/cli-commands.md`](https://github.com/dyoshikawa/rulesync/blob/v46.0.0/docs/reference/cli-commands.md) (the JSON plan, "Tool home overrides win over the output root in global scope", "Shared config files are never created empty"); rs-formats: [`docs/reference/file-formats.md`](https://github.com/dyoshikawa/rulesync/blob/v46.0.0/docs/reference/file-formats.md) (the per-target notes for rules, hooks, MCP and skills cited above); rs-config: [`docs/guide/configuration.md`](https://github.com/dyoshikawa/rulesync/blob/v46.0.0/docs/guide/configuration.md); rs-src: [`src/config/config-resolver.ts`](https://github.com/dyoshikawa/rulesync/blob/v46.0.0/src/config/config-resolver.ts) (`getOutputRootsInLightOfGlobal`), [`src/utils/file.ts`](https://github.com/dyoshikawa/rulesync/blob/v46.0.0/src/utils/file.ts) (`getHomeDirectory`), [`src/utils/tool-output-root.ts`](https://github.com/dyoshikawa/rulesync/blob/v46.0.0/src/utils/tool-output-root.ts); rs-license: [MIT](https://github.com/dyoshikawa/rulesync/blob/v46.0.0/LICENSE); release notes of [v46.0.0](https://github.com/dyoshikawa/rulesync/releases/tag/v46.0.0).
- Claude Code (pages current on 2026-12-11; installed CLI 2.1.345): cc-skills: [Skills](https://code.claude.com/docs/en/skills) ("Choose where skills load", "Load skills from a directory outside the project", "Resolve skills that share a name"); cc-memory: [Memory](https://code.claude.com/docs/en/memory) ("Load from additional directories"); cc-claude-directory: [The .claude directory](https://code.claude.com/docs/en/claude-directory) ("Directory locations", "File reference"); cc-cli: [CLI reference](https://code.claude.com/docs/en/cli-reference) (`--add-dir`, `--mcp-config`, `--plugin-dir`, `--strict-mcp-config`); cc-mcp: [MCP](https://code.claude.com/docs/en/mcp) (scopes, `~/.claude.json`, expansion); [plugins reference](https://code.claude.com/docs/en/plugins-reference) (namespacing); [environment variables](https://code.claude.com/docs/en/env-vars) (`CLAUDE_CODE_ADDITIONAL_DIRECTORIES_CLAUDE_MD`).
- Codex (docs at learn.chatgpt.com; source at tag [`rust-v0.177.1`](https://github.com/openai/codex/tree/rust-v0.177.1), published 2026-12-11 05:52 UTC; installed CLI 0.177.1): cx-hooks: [Hooks](https://learn.chatgpt.com/docs/hooks) ("Where Codex looks for hooks", "Review and trust hooks", "Managed hooks from `requirements.toml`", "Plugin-bundled hooks", `SessionStart`, `PermissionRequest`); cx-app-server: [App server](https://learn.chatgpt.com/docs/app-server) (`hooks/list`, `config/batchWrite`, `skills/extraRoots/set`); cx-best-practices: [Best practices](https://learn.chatgpt.com/guides/best-practices) ("Personal skills are stored in $HOME/.agents/skills"); cx-src: [`codex-rs/hooks/src/engine/discovery.rs`](https://github.com/openai/codex/blob/rust-v0.177.1/codex-rs/hooks/src/engine/discovery.rs) (`hook_metadata_for_config_layer_source`, `hook_hash`, `hook_trust_status`), [`codex-rs/hooks/src/config_rules.rs`](https://github.com/openai/codex/blob/rust-v0.177.1/codex-rs/hooks/src/config_rules.rs) (`hook_states_from_stack`), [`codex-rs/hooks/src/lib.rs`](https://github.com/openai/codex/blob/rust-v0.177.1/codex-rs/hooks/src/lib.rs) (`hook_key`), [`codex-rs/hooks/src/engine/command_runner.rs`](https://github.com/openai/codex/blob/rust-v0.177.1/codex-rs/hooks/src/engine/command_runner.rs) (`build_command`), [`codex-rs/ext/skills/src/host_roots.rs`](https://github.com/openai/codex/blob/rust-v0.177.1/codex-rs/ext/skills/src/host_roots.rs) (`roots_from_layer_stack`), [`codex-rs/ext/skills/src/config.rs`](https://github.com/openai/codex/blob/rust-v0.177.1/codex-rs/ext/skills/src/config.rs), [`HookMetadata.ts`](https://github.com/openai/codex/blob/rust-v0.177.1/codex-rs/app-server-protocol/schema/typescript/v2/HookMetadata.ts), [`HookTrustStatus.ts`](https://github.com/openai/codex/blob/rust-v0.177.1/codex-rs/app-server-protocol/schema/typescript/v2/HookTrustStatus.ts).
- Qwen Code at tag [`v0.29.9`](https://github.com/QwenLM/qwen-code/tree/v0.29.9) (installed CLI 0.29.9): qw-skills: [`docs/users/features/skills.md`](https://github.com/QwenLM/qwen-code/blob/v0.29.9/docs/users/features/skills.md); qw-settings: [`docs/users/configuration/settings.md`](https://github.com/QwenLM/qwen-code/blob/v0.29.9/docs/users/configuration/settings.md) (`skills.directories`, `context.includeDirectories`, `mcpServers`); qw-rules: [`docs/users/features/rules.md`](https://github.com/QwenLM/qwen-code/blob/v0.29.9/docs/users/features/rules.md) (`$QWEN_HOME/rules/`); qw-src: [`packages/core/src/config/storage.ts`](https://github.com/QwenLM/qwen-code/blob/v0.29.9/packages/core/src/config/storage.ts) (`getGlobalQwenDir`).
- Antigravity (pages current on 2026-12-11, Markdown versions; installed CLI 1.5.28): ag-skills: [Skills](https://antigravity.google/docs/skills); ag-rules: [Rules](https://antigravity.google/docs/rules); ag-mcp: [MCP](https://antigravity.google/docs/mcp); ag-plugins: [Plugins](https://antigravity.google/docs/plugins); [Hooks](https://antigravity.google/docs/hooks).
- Basic Memory at tag [`v1.1.0`](https://github.com/basicmachines-co/basic-memory/tree/v1.1.0) (published 2026-12-06 18:01 UTC): bm-release: [release list](https://github.com/basicmachines-co/basic-memory/releases); bm-license: [AGPL-3.0](https://github.com/basicmachines-co/basic-memory/blob/v1.1.0/LICENSE); bm-readme: [README](https://github.com/basicmachines-co/basic-memory/blob/v1.1.0/README.md); bm-src: [`src/basic_memory/config_models.py`](https://github.com/basicmachines-co/basic-memory/blob/v1.1.0/src/basic_memory/config_models.py) (`resolve_data_dir`, embedding defaults), [`src/basic_memory/config.py`](https://github.com/basicmachines-co/basic-memory/blob/v1.1.0/src/basic_memory/config.py) (`BASIC_MEMORY_PROJECT`), [`src/basic_memory/cli/commands/mcp.py`](https://github.com/basicmachines-co/basic-memory/blob/v1.1.0/src/basic_memory/cli/commands/mcp.py).
- The reference machine: names, kinds and link targets of `~/.config/rulesync/`, the plain client homes and the other manager's Claude Code and Codex homes, and the keys `targets`, `features`, `delete`, `global`, `outputRoots` and the input-root keys of the one `rulesync.jsonc`, read on 2026-12-11.
- ADE: `docs/contracts/accounts.md` (1.2, 1.3, 2.2 to 2.5, 3.2, 5.5, 8), `docs/contracts/adapters.md` (2.2, section 3, 4.1 to 4.5, 5.2, 6.3, 10, 11), the build plan's S11 section.
