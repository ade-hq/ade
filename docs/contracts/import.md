# One-time router configuration import

The owner selects an <code>accounts.json</code> and a <code>compact.json</code> from the same router
setup in local desktop Settings → Accounts. One import can cover several already registered ADE
projects. The owner reviews and confirms the changes. C1 creates configuration records for a later
cutover, with launches, recovery, and compaction initiated separately.

The ADE source references below use origin/main at `0463df079a85c8657d4d17114dab2af14ee1a95b`. The
router field inventory comes from a read-only inspection of both live JSON files. Field names and
types describe the input profile, without sample account or role data.

## Inputs and version

C1 supports a legacy profile with no version marker. The two files must match their respective shapes
below, including types and the permitted optional fields. Refuse any explicit source version until ADE
implements that version, and refuse an unrecognized structural variant. Check both files before
preparing any changes. Invalid JSON, duplicate object keys, duplicate source IDs, invalid field types,
missing required fields, and unknown keys produce a field-level refusal. Map keys such as project
roots are data. Validate the shape of each map value.

The core reads only the two files selected by the owner, with a fixed size bound of 1 MiB per file.
The core checks the two expected leaf names and accepts regular files. A selected symlink must be
selected at its real location. The importer validates referenced paths as metadata. It must never open
key files, auth stores, transcripts, or any source named in a read list. It runs no source command,
client, or sign-in check and queries no keyring or network. ADE has no runtime dependency on the
router or its calling environment. Never copy a source JSON blob, credential reference, free-form
notes, or arbitrary source string into logs, errors, receipts, fixtures, or telemetry. Errors identify
the file kind, row number, known field name, and reason.

Rows and named sections are JSON objects. The brackets in the tables mark arrays. Account IDs,
paths, names, date strings, notes, selector values and command arguments are strings. Reserves,
weights, percentages, prices, caps, counts and time intervals are numbers. On/off fields are
booleans. The decisions field accepts a path or a disabled flag. The overflow field accepts a
router mode string or the entry array below. Fields are optional unless a table or its parent
row requires them. A null value is accepted for the documented pauses only.

## Account registry and homes

The account registry uses ADE UUIDs and a separate label and home. In-place registration canonicalizes
the folder and checks ownership, including the fixed Antigravity home and single-account rule. C1 uses
those identity rules and registers new homes in place using the external or no-projection policy from
[homes §6](homes.md#6-the-owners-existing-setup). Existing home ownership is preserved. Ordinary
registration invokes a sign-in refresh, so C1 must reuse the metadata and store rules without invoking
that path. See `crates/ade-core/src/wire/accounts.rs:216`, `crates/ade-core/src/accounts/mod.rs:346`,
`crates/ade-core/src/accounts/mod.rs:364`, `crates/ade-core/src/accounts/mod.rs:380`,
`crates/ade-core/src/accounts/mod.rs:449`, `crates/ade-core/src/accounts/mod.rs:754`,
`crates/ade-core/src/accounts/mod.rs:976`, and `crates/ade-core/src/accounts/sign_in.rs:91`.

| Source inside <code>accounts.json</code> | Target or fate |
| --- | --- |
| <code>accounts</code> | Required nonempty array of account rows. |
| <code>accounts[].id</code> | Required unique source ID. Suggest it as the new ADE label and translate pin references through a source-ID-to-ADE-UUID map built for the import. A label alone never identifies an existing account. |
| <code>accounts[].client</code> | Required discriminator. `claude` → `claude_code`, `codex` → `codex`, `qwen` → `qwen_code`, `agy` → `antigravity`. ADE's client enum has these four clients. `openai-api` is a router-only launch path and goes to a later metered-client card. A row with `api`, even for a supported client, is also deferred. C1 cannot turn it into a subscription. `crates/ade-core/src/wire/agents.rs:29` |
| <code>accounts[].configDir</code>, <code>codexHome</code>, <code>qwenHome</code> | Client-specific path to the existing home. Require the corresponding path for a supported non-API Claude, Codex or Qwen row. Expand a leading home shorthand on this host and require an existing canonical directory. Antigravity has no source home field and uses ADE's fixed client home. |
| <code>accounts[].plan</code>, <code>priceUsd</code> | Owner question for the ADE account kind and overage category. The plan label and price have no direct registry field and do not establish kind, grant, or budget. Drop those values from C1. `crates/ade-core/src/wire/accounts.rs:54`, `crates/ade-core/src/wire/accounts.rs:216` |
| <code>accounts[].reservePct</code> | Owner question for a subscription ceiling, as described below. |
| <code>accounts[].share</code>, <code>shareNote</code> | Routing weight and note. Defer weight to R4–R5 and drop the note. The owner may set an ADE project share separately. |
| <code>accounts[].paused</code> | Configured account hold. An absent or null value sets nothing. A non-empty reason requires the owner's explicit choice to skip the account or apply a zero ceiling for a subscription. A zero ceiling persists until the owner changes it. Drop the reason text. |
| <code>accounts[].owner</code>, <code>note</code> | Drop. These values confer no ADE ownership or access. |
| <code>accounts[].googleAccount</code> | Drop the login label. The owner resolves ambiguous Antigravity rows against the single native account in a separate account-management step. |
| <code>accounts[].groups[]</code> | Defer model-group preferences to R4–R5. |
| <code>accounts[].keyFile</code>, <code>baseUrl</code>, <code>usageUrl</code>, <code>workersPerDay</code> | Qwen router launch, console and pacing configuration. Defer to the metered-client and R4–R5 cards. A key-backed Qwen row can map to an independently configured ADE account only if the owner confirms the replacement. Drop the key path, both URLs and the worker cap from C1. |
| <code>accounts[].credits</code> with <code>finishOnly</code>, <code>perTaskMax</code>, <code>startKinds[]</code>, <code>weeklyMax</code>, <code>note</code> | Defer Codex credit and pacing policy to R4–R5. Drop the note. The preview requires the owner to review the missing limits before treating the registry row as a replacement. |
| <code>accounts[].api</code> with <code>budgetUsd</code>, <code>cycleEnd</code>, <code>grantExpiresAt</code>, <code>grantOnly</code>, <code>reservePct</code>, <code>taskCapUsd</code> | Defer these monetary and grant rules to a metered-client card. ADE's project spend cap has a different unit and scope. `crates/ade-core/src/wire/accounts.rs:440` |
| <code>accounts[].api</code> with <code>budgetNote</code>, <code>consoleNote</code>, <code>haltsResetNote</code>, <code>note</code>, <code>keyFile</code> | Drop notes and key reference. |
| <code>accounts[].api</code> with <code>haltsResetAt</code>, <code>refusalsResetAt</code>, optional <code>paused</code> | Defer dated reset and configured pause rules with the API account. The pause accepts a reason, null or the disabled flag. |
| <code>claudeSwitchAtPct</code> | Router switch threshold. Owner question for a Claude subscription ceiling. See below. |
| <code>claudeReserve</code>, <code>claudeReserveStays[]</code> | Defer reserve and stay policy to R4–R5. |
| <code>alertCommand[]</code>, <code>alertRoutes.info</code> | Drop the executable and delivery override. Use ADE notification settings separately. |
| <code>modelArm</code> with <code>control</code>, <code>enabled</code>, <code>start</code>, <code>variant</code> | Drop the experiment. |
| <code>effortPair</code> with <code>arms[]</code>, <code>budgetUsd</code>, <code>client</code>, <code>enabled</code>, <code>kind</code>, <code>model</code>, <code>ownerWord</code>, <code>pairs</code>, <code>start</code> | Drop the experiment. |
| <code>projects</code> | Optional array of pin rows. See the next section. |

A live match on client plus canonical home reuses its UUID. A home claimed by another client, several
source rows claiming the same destination, a missing home, or a removed ADE row requires a choice in
preview. The owner can skip a row or resolve it through existing account management and preview again.
C1 never resurrects a removed account. For a new account, show the adopted home, account kind, overage
choice and any new client default in preview. Sign-in verification is a separate native account
action. Preserve existing defaults. Ordinary account registration makes the first account for a client
its default. If a batch adds several first-client candidates, the owner chooses the default.
`crates/ade-core/src/accounts/mod.rs:348`, `crates/ade-core/src/accounts/mod.rs:417`

## Project pins, shares, ceilings and holds

| Source inside <code>accounts.json</code> | Target or fate |
| --- | --- |
| <code>projects[].root</code> | An absolute project root matches a live ADE project by canonical project identity. Missing, changed, unregistered and ambiguous roots block the row. Add the project separately and preview again. The rootless catch-all pin has no ADE project. Skip it and list it in preview. `crates/ade-core/src/store/schema.sql:1` |
| <code>projects[].name</code> | Required pin label. Use for preview only. Two different names resolving to the same project are a conflict. |
| <code>projects[].accounts[]</code> | Required nonempty ordered source-ID list. Resolve to the candidate project's ordered `allowed` entries. If a row refers to a skipped or unresolved account, block the pin until the owner explicitly confirms a reduced nonempty list or skips the pin. Preserve existing spend caps for retained entries and the saved automatic-move and share settings unless the preview explicitly changes them. `crates/ade-core/src/wire/accounts.rs:447`, `crates/ade-core/src/accounts/mod.rs:230`, `crates/ade-core/src/store/accounts.rs:401` |
| <code>projects[].grantRouting</code> with <code>research</code>, <code>helper</code>, <code>review</code>, each with <code>prefer[]</code> and <code>exclude[]</code> | Defer grant routing to R4–R5. |
| <code>projects[].overflow</code> (optional), including list entries <code>account</code>, <code>window</code>, <code>maxPercent</code> | Defer overflow to R4–R5. It does not authorize automatic moves or another account in C1. |
| <code>projects[].paused</code> | Null or absent means no source pause. A reason blocks the pin and its dependent role rows until the owner skips them or lifts the source pause and previews the files again. Drop the reason text. An ADE project share of zero cannot represent a whole-project pause. `crates/ade-core/src/accounts/gate.rs:355`, `crates/ade-core/src/accounts/gate.rs:373` |

[Accounts §3.4](accounts.md#34-role-and-project-settings) and
[§4.4](accounts.md#44-ceilings-and-project-shares-ade-75) define the ADE target policies. A pin
imports a preference list. ADE resolves explicit selection, then the saved role account, then the
first matching client in the project's list, then the client default if the preceding rules name
no account. The preview explains this order before the owner replaces an existing list.
`crates/ade-core/src/accounts/mod.rs:926`, `crates/ade-core/src/store/accounts.rs:279`

- **Ceiling.** For a subscription with a finite <code>reservePct</code> in 0–100, suggest
  <code>floor(100 - reservePct)</code> when reserve is positive. A Claude switch threshold in 0–100 can be
  offered separately as a candidate for each Claude subscription. If both suggestions exist, initially
  display the lower one. The owner chooses a whole-number ceiling, retains the native value, or skips
  the row. Missing or zero reserve by itself proposes no change. The preview explains the behavioral
  change from router picking or switching to ADE's subscription gate, which checks vendor windows and
  can stop a running generation. The importer never narrows or lifts an existing ceiling without
  showing the old and new values. `crates/ade-core/src/accounts/mod.rs:593`,
  `crates/ade-core/src/accounts/gate.rs:253`, `crates/ade-core/src/accounts/gate.rs:373`
- **Share.** Neither input contains a project quota percentage. The account routing weight cannot be
  converted to a per-project quota. Ask the owner for an optional whole-number project share of 0–100,
  or keep the ADE setting. An unset share on a new project settings row means all subscription limits.
  ADE calculates each project's usage on a subscription from its own usage records and the account
  reading. No usage history is imported. `crates/ade-core/src/wire/accounts.rs:456`,
  `crates/ade-core/src/accounts/gate.rs:355`
- **Runtime holds.** Timed router account holds live in separate router state with `until` and `why`,
  outside the two inputs. The preview asks the owner to review any active holds before cutover and
  defer timed-hold migration to R4–R5. C1 neither reads that state nor claims its absence. For a
  configured account pause, a zero subscription ceiling is the only available replacement in C1 and is
  shown as a persistent prohibition. A metered or otherwise non-subscription account on hold stays out
  of the import. `crates/ade-core/src/accounts/mod.rs:593`, `crates/ade-core/src/accounts/gate.rs:259`

## Standing role records

Map each role to an existing ADE project and an owner-approved client and account. The two inputs
contain no reliable session-to-account binding. The importer can propose a mapped account from the
project list but requires explicit confirmation of that selection. A native role is keyed by project
and role key, has a client, and can be persisted before its first start. Save the confirmed account as
the role's preference for that client. See [Control §4.1](control.md#41-fields-of-a-role),
`crates/ade-core/src/wire/agents.rs:175`, `crates/ade-core/src/store/schema-v4.sql:1`,
`crates/ade-core/src/store/creations.rs:254`, and `crates/ade-core/src/store/accounts.rs:237`.

| Source inside <code>compact.json</code> | Target or fate |
| --- | --- |
| <code>sessions</code> | Required list of standing role rows. |
| <code>sessions[].role</code> | Required role name. Propose a valid ADE key and use the name as the display title. Colliding or invalid keys require an owner choice. Show the proposed native control set using the owner-key rule and require confirmation. New roles are owner-started in the control record, with no keep override or launch receipt. Existing control sets and bindings are preserved. `crates/ade-core/src/wire/control.rs:133`, `crates/ade-core/src/wire/control.rs:204`, `crates/ade-core/src/store/creations.rs:254` |
| <code>sessions[].project</code> | If set, resolve through a single <code>projects[].root</code> and the same canonical live ADE project match as pins. A missing field needs an explicit project selection. |
| <code>sessions[].sessionId</code> | Required unique full vendor session ID. Store as a pending resume candidate tied to the role, chosen client, and account in new core-only import metadata. The current native session field carries a binding and verification status, and native Resume requires a verified binding and a transcript in the selected home. C1 leaves the active session and history alone. Adoption of that candidate belongs to R6 or a separate owner-confirmed resume card, including same-ID proof and one active holder. `crates/ade-core/src/wire/agents.rs:123`, `crates/ade-core/src/pty/lifecycle/roles.rs:1842` |
| <code>sessions[].read[]</code> (path string or object with <code>path</code> and optional <code>note</code>) | Save the ordered absolute paths in core-only import metadata for R6 and R7. Paths are inert until a later native recovery or compaction action applies its own read approvals and limits. Drop descriptions in `note`. |
| <code>sessions[].language</code> | Save a role language preference in import metadata. The role record has no language field. Apply the preference when a later role-context card adds native language handling. It has no effect on ADE's interface locale. `crates/ade-core/src/wire/agents.rs:175` |
| <code>sessions[].effort</code> | Suggest the native saved role effort after client/model validation. If the owner has yet to choose a model that supports it, defer the source effort with a warning and leave the native setting alone. `crates/ade-core/src/wire/agents.rs:175` |
| <code>sessions[].minTokens</code>, <code>autocompactWindow</code>, top-level <code>minTokens</code>, <code>cacheAgeFromMin</code>, <code>cacheAgeToMin</code> | Defer thresholds and timing to R7. Import starts no compaction. |
| <code>projects</code>, <code>projects[].root</code> | Optional project lookup list. Each root used in a session must resolve to one row. Other project rows never create ADE projects. |
| <code>projects[].rules[]</code> with <code>path</code> and <code>headings[]</code>, and <code>projects[].decisions</code> | Defer context-source rules and the optional decisions file (or disabled flag) to R6/R7. C1 stores only role-level read paths. |
| <code>projects[].idleWithRoom</code> with <code>backlog.command[]</code>, <code>backlog.timeoutSec</code>, <code>lead.role</code>, <code>pm.role</code> | Defer the wake policy and role references to R6. Drop the command and its timeout. |
| <code>projects[].watchers[]</code> with <code>argv[]</code>, <code>name</code>, <code>stoppedMin</code> | Defer watcher policy to R6. Drop the executable arguments. |
| <code>duty</code> with <code>effort</code>, <code>kind</code>, <code>raiseStopped</code>, <code>waitBusyMin</code> | Defer duty policy to R6. |
| <code>duty</code> with <code>workspace</code>, <code>rolesWorkspaces</code> (root-to-selector map), <code>notes[]</code> | Drop workspace selectors and notes. The native project and role record provide placement. `crates/ade-core/src/wire/agents.rs:175` |
| <code>hungChild</code> with <code>quietMin</code>, <code>waitQuietMin</code>, <code>waits[]</code> | Defer detection policy to R6. Drop command fragments. |
| <code>fanoutGuard.mode</code> | Defer client fan-out behavior to the native routing/control policy card. C1 grants no capabilities. |

Match existing roles by the resolved project and approved key. Preview a same-client match as reuse. A
client mismatch, an occupied role or a different native binding or pending session on the match is a
conflict. Resolve it outside C1, select another valid key, or skip it. Matching imported settings
return an unchanged row even if the role has since started. Subsequent changes to a running role
always require separate native control operations.

## Preview, confirmation and retries

1. **Preview.** Read both selected files, match existing records and build a plan in memory, including
   the selected project scope. Show a row for every account, pin and standing role, with its proposed
   changes, dependency conflicts, owner choices, and deferred policies. Display only the metadata
   needed by the local owner and mask candidate session IDs. Existing rows are kept by default when
   their settings differ. Comparing destinations and checking the two file shapes requires no change
   to the core store, operation journal, sources, or home directories. Cancel or expiry discards the
   plan.
2. **Confirm.** Grant preview and confirmation only to the local desktop owner. Bind the confirmation
   to that owner session, the two input snapshots, the displayed choices, and the inspected
   destination rows and path identities. Refuse expired, changed, or conflicting plans and ask for a
   new preview. At commit time validate again under the store write lock. Apply only the approved rows
   and their resolved dependencies in one transaction, including the role import metadata and the
   operation receipt. Publish native updates after commit. A failed apply leaves no partial account,
   pin, role, or confirmation receipt. A concurrent apply must observe either the committed receipt or
   stale destination state.
3. **Repeat.** Replaying a successful confirmation returns its receipt. A new preview of the same
   inputs and decisions compares the current native values before proposing updates. Canonical account
   identity, project identity, and the project/key pair reuse the same UUIDs. Equal settings and
   import metadata produce zero writes, including timestamp and receipt writes for an all-unchanged
   plan. If native settings changed, preview the differences again and keep those settings unless the
   owner chooses to replace them.

## Implementation acceptance

- Import one synthetic fixture pair using the source profiles above. Show the matched and
  proposed accounts, ordered pins, explicit quota choices, and stopped role records. Verify
  that session candidates, language and ordered read paths survive a core restart.
- Cover a legacy pair with absent optional settings and refuse a changed schema version,
  duplicate keys and identities, malformed nested fields, unsupported paid resources, and
  conflicts on existing settings. Check that field errors contain no input values.
- Check both paths for pins and roles that refer to a skipped or held account. A reduced pin
  and a different role account must be visible owner choices before confirmation.
- Check no writes before the owner confirms, cancellation, refusal from a non-owner
  connection, source and destination drift, rollback on a mid-apply failure, parallel
  confirmations, and replay and repeat on an identical import. Compare rows and timestamps.
- Fail the I/O fixture on any read of a referenced key file or role document, any sign-in
  probe or any launch. Check the Settings preview on hosted CI at the required widths.

## Implementation card

Estimate 1,900–2,500 changed lines including tests and wire schemas, across one core card and one
Settings card. Exact layout can follow the conventions at implementation time.

| Work | Files | Size |
| --- | --- | --- |
| Core parsing, plan, validation and commit | New module under `crates/ade-core/src/accounts/` for the two input schemas and the plan. Shared account validation in `crates/ade-core/src/accounts/mod.rs`. Store changes in `crates/ade-core/src/store/accounts.rs` and a new store migration for role import metadata, with migration registration in `crates/ade-core/src/store/database.rs`. Reuse the waiting-role insert rules in `crates/ade-core/src/store/creations.rs`. | 900–1,150 |
| Owner-only wire | `crates/ade-core/src/wire/accounts.rs`, `crates/ade-core/src/wire/mod.rs`, `crates/ade-core/src/ipc/dispatch.rs` and account schema/examples in `contracts/core-ipc/` for preview, confirm and sanitized outcomes. | 250–350 |
| Settings | `ui/src/accounts/AccountsSettings.tsx`, a new import dialog in `ui/src/accounts/`, the typed IPC bindings in `ui/src/ipc/`, and strings in `ui/src/i18n/en.ts` and `ui/src/i18n/ru.ts`. | 350–450 |
| Coverage | New core import integration cases under `crates/ade-core/tests/` and a Settings flow in `ui/e2e/`. Authorize these paths in the implementation cards. | 400–550 |
