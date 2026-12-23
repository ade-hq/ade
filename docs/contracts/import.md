# One-time router configuration import

The owner selects an <code>accounts.json</code> and a <code>compact.json</code> from the same router
setup in local desktop Settings → Accounts. One import can cover several already registered ADE
projects. The owner reviews and confirms the changes. C1 creates configuration records for a later
cutover, with launches, recovery, and compaction initiated separately.

The ADE source references below use origin/main at `0463df079a85c8657d4d17114dab2af14ee1a95b`. The
router field inventory comes from a read-only inspection of both live JSON files. Field names and
types describe the input profile, without sample account or role data.

## Inputs and version

- Accept the unversioned profile below. Fields are optional unless the table requires them. Validate
  each value as its stated JSON type, including optional fields when present and values in keyed maps.
  Parse both files before producing a preview. An explicit source version at the top of a file, a wrong
  JSON type in a known field, a missing required field, a duplicate known key or source ID, or malformed
  JSON refuses the pair. Report the file kind, row and known field, and the expected type or other
  reason. Never coerce the value. Realistic event: someone pastes a duplicate into the live file while
  editing it.
- An unknown field does not refuse the pair. Skip its value without keeping it and name the field under
  **Not imported** (`not_imported`) by its file and schema path, for example
  `compact.json/duty/restoreWaitMin`. This holds at every depth, also inside a section that is not
  imported itself. Realistic event: the router adds a field in an update.
- Never skip a rule about money, a limit or a prohibition silently. The preview lists these fields
  separately (`without_effect`, a part of `not_imported`) and says that they have no effect in ADE. A
  short list of names in `crates/ade-core/src/accounts/import/input.rs` decides, for known and unknown
  fields alike: `api`, `billing`, `budgetUsd`, `claudeReserveFloorPct`, `claudeReserveMinHours`,
  `codexNewTaskMaxPct`, `credits`, `effortPair`, `exclude`, `fableStopPct`, `fanoutGuard`,
  `grantOnly`, `grantRouting`, `groups`, `hours`, `newWorkerRoomPct`, `oneShot`, `overflow`,
  `perTaskMax`, `priceUsd`, `projectCaps`, `taskCapUsd`, `weeklyMax`, `workersPerDay` and
  `wtClean`. Any name inside `ownerPolicy` that is not imported is a rule too. An unknown name
  outside the list is an ordinary skipped field. A rule inside a section that is not imported is
  named by itself, beside its section, for example `accounts.json/accounts[]/api/grantOnly`, and
  the screen gives these rules plain words. `duty.notes` is named the same way as an ordinary field:
  it is an instruction and not a limit. Realistic event: the owner reads "`ownerPolicy` has no
  effect" and does not learn that their ban on reviews by Claude is part of it.
- Read the two selected regular files with the expected leaf names. Realistic event: a router backup
  sits beside the live config and the owner picks the dated backup in the file picker.
- Treat referenced paths as metadata. The importer opens no key files, auth stores or transcripts.
  Of a file that a role rereads it checks the path, as `settings.set` does (**Rereading**), and shows
  and stores nothing from its text. It runs no source command, client or sign-in check and queries no keyring or
  network. Keep source JSON, credential references, free-form notes and arbitrary source values out of
  errors, receipts, fixtures, logs and telemetry. Realistic event: the account file references an API
  key and the role read list includes local team files. A generic registration or read-list resolver
  would open those files or expose their contents in diagnostics.

ADE has no runtime dependency on the router or its calling environment.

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

| Source inside <code>accounts.json</code> | JSON type | Target or fate |
| --- | --- | --- |
| <code>accounts</code> | Array of objects | Required nonempty array of account rows. |
| <code>accounts[].id</code> | String | Required unique source ID. Suggest it as the new ADE label and translate pin references through a source-ID-to-ADE-UUID map built for the import. A label alone never identifies an existing account. |
| <code>accounts[].client</code> | String | Required discriminator. `claude` → `claude_code`, `codex` → `codex`, `qwen` → `qwen_code`, `agy` → `antigravity`. ADE's client enum has these four clients. `openai-api` is a router-only launch path and goes to a later metered-client card. A row with `api`, even for a supported client, is also deferred. C1 cannot turn it into a subscription. `crates/ade-core/src/wire/agents.rs:29` |
| <code>accounts[].configDir</code>, <code>codexHome</code>, <code>qwenHome</code> | String each | Client-specific path to the existing home. Require the corresponding path for a supported non-API Claude, Codex or Qwen row. Expand a leading home shorthand on this host and require an existing canonical directory. Antigravity has no source home field and uses ADE's fixed client home. |
| <code>accounts[].plan</code>, <code>priceUsd</code> | String, number | Owner question for the ADE account kind and overage category. The plan label and price have no direct registry field and do not establish kind, grant, or budget. Drop those values from C1. `crates/ade-core/src/wire/accounts.rs:54`, `crates/ade-core/src/wire/accounts.rs:216` |
| <code>accounts[].reservePct</code> | Number | The account's `reserve_pct` in the pick policy, when the owner takes it. A fraction is rounded up, so the reserve is never smaller. It proposes no ceiling: a ceiling can stop running work, while the router's reserve only refuses new work. See **Selection rules**. |
| <code>accounts[].share</code>, <code>shareNote</code> | Number, string | Routing weight and note. Defer weight to R4–R5 and drop the note. The owner may set an ADE project share separately. |
| <code>accounts[].paused</code> | String or null | Configured account hold. An absent or null value sets nothing. A non-empty reason requires the owner's explicit choice to skip the account or apply a zero ceiling for a subscription. A zero ceiling persists until the owner changes it. Drop the reason text. |
| <code>accounts[].owner</code>, <code>note</code> | String each | Drop. These values confer no ADE ownership or access. |
| <code>accounts[].googleAccount</code> | String | Drop the login label. The owner resolves ambiguous Antigravity rows against the single native account in a separate account-management step. |
| <code>accounts[].groups[]</code> | Array of strings | Defer model-group preferences to R4–R5. |
| <code>accounts[].keyFile</code>, <code>baseUrl</code>, <code>usageUrl</code>, <code>workersPerDay</code> | String for each path or URL, positive integer for the worker count | Qwen router launch, console and pacing configuration. Defer to the metered-client and R4–R5 cards. A key-backed Qwen row can map to an independently configured ADE account only if the owner confirms the replacement. Drop the key path, both URLs and the worker cap from C1. |
| <code>accounts[].credits</code> with <code>finishOnly</code>, <code>perTaskMax</code>, <code>startKinds[]</code>, <code>weeklyMax</code>, <code>note</code> | Object. Boolean: <code>finishOnly</code>. Number: <code>perTaskMax</code>, <code>weeklyMax</code>. Array of strings: <code>startKinds</code>. String: <code>note</code>. | Defer Codex credit and pacing policy to R4–R5. Drop the note. The preview requires the owner to review the missing limits before treating the registry row as a replacement. |
| <code>accounts[].api</code> with <code>budgetUsd</code>, <code>cycleEnd</code>, <code>grantExpiresAt</code>, <code>grantOnly</code>, <code>reservePct</code>, <code>taskCapUsd</code> | Object. Number: <code>budgetUsd</code>, <code>reservePct</code>, <code>taskCapUsd</code>. String: <code>cycleEnd</code>, <code>grantExpiresAt</code>. Boolean: <code>grantOnly</code>. | Defer these monetary and grant rules to a metered-client card. ADE's project spend cap has a different unit and scope. `crates/ade-core/src/wire/accounts.rs:440` |
| <code>accounts[].api</code> with <code>budgetNote</code>, <code>consoleNote</code>, <code>haltsResetNote</code>, <code>note</code>, <code>keyFile</code> | Members of the API object. String each. | Drop notes and key reference. |
| <code>accounts[].api</code> with <code>haltsResetAt</code>, <code>refusalsResetAt</code>, optional <code>paused</code> | Members of the API object. String for both dates. String, null or false for the pause. | Defer dated reset and configured pause rules with the API account. The pause accepts a reason, null or the disabled flag. |
| <code>claudeSwitchAtPct</code> | Number | Router switch threshold. Owner question for a Claude subscription ceiling. See below. |
| <code>ownerPolicy</code> with <code>fable</code>, <code>maxEffort</code>, <code>noClaudeReviews</code> | Object. Boolean: <code>fable</code>, <code>noClaudeReviews</code>. String, or an object of strings by <code>default</code>, <code>fable</code>, <code>claude</code>, <code>codex</code>, <code>agy</code>, <code>qwen</code> and <code>standingAstra</code>: <code>maxEffort</code>. | <code>fable</code> and <code>maxEffort</code> go to `owner` of the pick policy, when the owner takes them. See **Selection rules**. <code>noClaudeReviews</code>, <code>maxEffort.standingAstra</code>, a ceiling for one model and any other name here are rules without effect in ADE. |
| <code>burstMax</code> | Number | `burst_max` of each imported account in `account_rules` of the pick policy, when the owner takes it: one value in the router, one for each account in ADE. See **Selection rules**. |
| <code>claudeReserve</code>, <code>claudeReserveStays[]</code> | Boolean for <code>claudeReserve</code>. Array of strings for <code>claudeReserveStays</code>. | `enabled` and `stay_kinds` of `claude_reserve` in the pick policy, when the owner takes them. See **Selection rules**. |
| <code>alertCommand[]</code>, <code>alertRoutes.info</code> | Array of strings for <code>alertCommand</code>. Object with <code>info</code>, a string or an array of strings, for <code>alertRoutes</code>. | Drop the executable and delivery override. Use ADE notification settings separately. |
| <code>modelArm</code> with <code>control</code>, <code>enabled</code>, <code>start</code>, <code>variant</code> | Object. String: <code>control</code>, <code>start</code>, <code>variant</code>. Boolean: <code>enabled</code>. | Drop the experiment. |
| <code>effortPair</code> with <code>arms[]</code>, <code>budgetUsd</code>, <code>client</code>, <code>enabled</code>, <code>kind</code>, <code>model</code>, <code>ownerWord</code>, <code>pairs</code>, <code>start</code> | Object. String: <code>client</code>, <code>kind</code>, <code>model</code>, <code>ownerWord</code>, <code>start</code>. Number: <code>budgetUsd</code>, <code>pairs</code>. Boolean: <code>enabled</code>. Array of strings: <code>arms</code>. | Drop the experiment. |
| <code>limits</code> | Object. Safe integers: <code>journalBytes</code>, <code>journalRows</code>, <code>archiveManifestBytes</code>, <code>etaSnapshotBytes</code>, <code>limitsSummaryBytes</code>, <code>waitReportBytes</code>, <code>waitReportLineChars</code>, <code>failoverScanBytes</code>, <code>failoverLineBytes</code>, <code>failoverRanScanBytes</code>, <code>failoverRanLineChars</code>, <code>failoverPrecloseBytes</code>, <code>failoverStopTailBytes</code>, <code>citeReportBytes</code>, <code>mergeGuardFlagBytes</code>, <code>taskFileBytes</code>, <code>taskIssuesBytes</code>, <code>ownerStateBytes</code>, <code>digestLineBytes</code>. <code>unitMemory</code> is a map of service names to size strings. | Drop router runtime bounds. These settings have no ADE target. |
| <code>codexBin</code>, <code>wtClean</code>, <code>randomLane</code>, <code>newWorkerRoomPct</code> | String, object with boolean <code>otherTeams</code>, object with boolean <code>enabled</code> and a string-to-number <code>weights</code> map, number. | Drop the router's executable path, cleanup, randomized selection and headroom settings. |
| <code>accounts[].newWorkerRoomPct</code>, <code>weeklyUnits</code>, <code>oneShot</code>, <code>hours</code>, <code>api.projectCaps</code> | Two numbers, boolean, object with strings <code>from</code>, <code>to</code> and <code>utcOffset</code>, string-to-number map. | Drop the per-account router headroom, quota units, launch override, schedule and API caps. |
| <code>projects</code> | Array of objects | Optional array of pin rows. See the next section. |

A live match on client plus canonical home reuses its UUID. A home claimed by another client, several
source rows claiming the same destination, a missing home, or a removed ADE row requires a choice in
preview. The owner can skip a row or resolve it through existing account management and preview again.
C1 never resurrects a removed account. Realistic event: the source still points at an old account
folder after the owner removed that account in ADE, or several source rows point to the same
Antigravity home. For a new account, show the adopted home, account kind, overage choice and any new
client default in preview. Sign-in verification is a separate native account action. Preserve existing
defaults. Ordinary account registration makes the first account for a client its default. If a batch
adds several first-client candidates, the owner chooses the default.
`crates/ade-core/src/accounts/mod.rs:348`, `crates/ade-core/src/accounts/mod.rs:417`

Show the adopted folder on each account row and say that it must remain available after cutover.
Registration uses the existing folder in place. Realistic event: the owner removes the old manager's
data folder after switching and an adopted account then loses its home.

## Project pins, shares, ceilings and holds

| Source inside <code>accounts.json</code> | JSON type | Target or fate |
| --- | --- | --- |
| <code>projects[].root</code> | String | An absolute project root matches a live ADE project by canonical project identity. Missing, changed, unregistered and ambiguous roots block the row. Add the project separately and preview again. The rootless catch-all pin has no ADE project. Skip it and list it in preview. `crates/ade-core/src/store/schema.sql:1` |
| <code>projects[].name</code> | String | Required pin label. Use for preview only. Two different names resolving to the same project are a conflict. |
| <code>projects[].accounts[]</code> | Array of strings | Required nonempty ordered source-ID list. Resolve to the candidate project's ordered `allowed` entries. A skipped or unresolved account requires the owner to confirm a reduced nonempty list or skip the pin. Preview all affected pins together so the owner can select and confirm reduced lists in one batch, with each selected pin's original and reduced order visible. Preserve existing spend caps for retained entries and the saved automatic-move and share settings unless the preview explicitly changes them. `crates/ade-core/src/wire/accounts.rs:447`, `crates/ade-core/src/accounts/mod.rs:230`, `crates/ade-core/src/store/accounts.rs:401` |
| <code>projects[].grantRouting</code> with <code>research</code>, <code>helper</code>, <code>review</code>, each with <code>prefer[]</code> and <code>exclude[]</code> | Object. Each named rule is an object containing arrays of strings. | Defer grant routing to R4–R5. |
| <code>projects[].overflow</code> (optional), including list entries <code>account</code>, <code>window</code>, <code>maxPercent</code> | String mode or array of objects. String: <code>account</code>, <code>window</code>. Number: <code>maxPercent</code>. | Defer overflow to R4–R5. It does not authorize automatic moves or another account in C1. |
| <code>projects[].paused</code> | String or null | `paused` of the project in the pick policy, when the owner takes it. See **Selection rules**. The pause holds back neither the pin nor the roles. Drop the reason text. An ADE project share of zero cannot represent a whole-project pause. `crates/ade-core/src/accounts/gate.rs:355`, `crates/ade-core/src/accounts/gate.rs:373` |

[Accounts §3.4](accounts.md#34-role-and-project-settings) and
[§4.4](accounts.md#44-ceilings-and-project-shares-ade-75) define the ADE target policies. Applying a pin adopts the [managed account plan](account-plan.md#c1-import).
The preview shows the current and proposed orders, switching state, subscription shares and
the first matching model and ordered accounts for each kind. A reduced pin lists each omitted
source ID and why it was excluded (unmapped account, zero ceiling, existing overflow entry or
duplicate). For an unmapped account, the account row gives the issue or skip decision if present.
When no account matches, the preview lists the clients in the project's rules for that kind.
These hints do not authorize a launch or prevent saving the plan. Only the managed lists participate
in automatic selection. The legacy resolver still applies to projects that keep their legacy settings.

Realistic event: a pin still lists an API account that C1 defers. Dropping that entry without the
owner's decision can change the project's first choice or leave it without an eligible account.

- **Ceiling.** A Claude switch threshold in 0–100 is suggested for each Claude subscription. The
  reserve is a rule of its own and suggests no ceiling. The owner chooses a whole-number ceiling,
  retains the native value, or skips the row. The preview explains the behavioral
  change from router picking or switching to ADE's subscription gate, which checks vendor windows and
  can stop a running generation. The importer never narrows or lifts an existing ceiling without
  showing the old and new values. `crates/ade-core/src/accounts/mod.rs:593`,
  `crates/ade-core/src/accounts/gate.rs:253`, `crates/ade-core/src/accounts/gate.rs:373`
- **Share.** Neither input contains a project quota percentage. The account routing weight cannot be
  converted to a per-project quota. The owner can set weekly and five-hour
  shares independently for each subscription. Both take whole percentages from 0 to 100 or
  unlimited. A retained entry keeps its native shares and spend cap unless the owner confirms
  a share change. New entries start unlimited. ADE calculates each project's usage on a subscription from its own usage records and the account
  reading. No usage history is imported. `crates/ade-core/src/wire/accounts.rs:456`,
  `crates/ade-core/src/accounts/gate.rs:355`
- **Runtime holds.** Timed router account holds live in separate router state with `until` and `why`,
  outside the two inputs. The preview asks the owner to review any active holds before cutover and
  defer timed-hold migration to R4–R5. C1 neither reads that state nor claims its absence. For a
  configured account pause, a zero subscription ceiling is the only available replacement in C1 and is
  shown as a persistent prohibition. A metered or otherwise non-subscription account on hold stays out
  of the import. `crates/ade-core/src/accounts/mod.rs:593`, `crates/ade-core/src/accounts/gate.rs:259`

## Selection rules

The router's rules that the [pick policy](pick.md) has a place for are compared with the policy in
force and written to `pick-policy.json` one by one, each only when the owner takes it. Realistic
event: the owner moves to ADE, and the bans and reserves they set in the router stay behind without a
word (ADE-552).

- The preview has `rules` when at least one rule differs: `rows` with the value in force, the
  router's value and an `id`, and `creates_file` when there is no policy file yet. A rule that the
  file leaves out and one that is equal have no row. `choices.rules` answers by `id`: `take: true`
  writes the router's value, and `false` or no answer keeps ADE's. The Settings screen chooses nothing
  beforehand, `burstMax` included, and its confirmation waits for every answer.
- **Fable.** `fable` becomes `owner.allow_fable`.
- **Highest effort.** In the router a client's own value replaces the default, in the policy the lower
  of the two holds. The highest value becomes `effort_ceiling`, and each client below it gets its own
  value in `effort_by_client`, so every client ends with the router's ceiling. A client the router does
  not know follows its default. `fable` becomes `fable_effort_ceiling`; Claude's own ceiling holds
  for Fable as well, so Fable never ends above it. The policy ends at `max`: the router's
  `persistent` and `ultra` are named in `router_level` and written as `max`. A word that is no level
  leaves the rule in `without_effect`.
- **Claude reserve.** `claudeReserve` and `claudeReserveStays` become `enabled` and `stay_kinds`.
  Without the second the router's own two kinds count, `critical` and `design`.
- **New sessions.** `burstMax` becomes `burst_max` of every account this import adds or uses. A
  fraction becomes the next whole number, which refuses the same start. Zero stops every new session
  in the router and has no value in the policy: `router` is null and the rule cannot be taken.
- **Account reserve.** `reservePct` becomes `reserve_pct` of the account, for subscriptions only.
- **Paused project.** `paused` becomes `projects.<id>.paused`.
- The first rule taken creates the policy file, and that file holds the whole policy, the release's
  table of models included. The preview says so.
- A damaged policy file takes no rule: the preview has `damaged` and no rows, and the file stays as
  it is.

**Two writes.** The rules go to a file and everything else to the store, and the policy may name only
accounts the store has. The confirmation checks the sources, the store and the revision of the
policy file against the preview, applies the store's part in an open transaction, checks the new policy
against it, and writes and syncs a temporary file beside `pick-policy.json`. Then the store commits,
and the temporary file is renamed over the policy file and the folder is synced.

- When the temporary file cannot be written (a full disk, a closed folder), the transaction is rolled
  back, nothing is saved and the reason is `rules_not_written`.
- Only a crash, a refused rename or an edit of the file in that moment can fall between the commit and
  the rename. The accounts, projects and roles then stay, and ADE goes on with the policy it had. The
  receipt's `rules` says which it was: `count` and the `state` `not_saved` or `changed`, never a
  value.
- The same confirmation again writes only the file, while its preview lives. When the preview is gone
  the state is `expired`, and a new preview shows an unsaved rule as a difference.
- When no rule is taken, the file is not opened for writing.

## Standing role records

Map each role to an existing ADE project and an owner-approved client and account. The two inputs
contain no reliable session-to-account binding. The importer can propose a mapped account from the
project list but requires explicit confirmation of that selection. A native role is keyed by project
and role key, has a client, and can be persisted before its first start. Save the confirmed account as
the role's preference for that client. See [Control §4.1](control.md#41-fields-of-a-role),
`crates/ade-core/src/wire/agents.rs:175`, `crates/ade-core/src/store/schema-v4.sql:1`,
`crates/ade-core/src/store/creations.rs:254`, and `crates/ade-core/src/store/accounts.rs:237`.

| Source inside <code>compact.json</code> | JSON type | Target or fate |
| --- | --- | --- |
| <code>sessions</code> | Array of objects | Required list of standing role rows. |
| <code>sessions[].role</code> | String | Required display title. Propose the key and control set by the classification below. New role control records use owner as starter, with no keep override or launch receipt. `crates/ade-core/src/wire/control.rs:204`, `crates/ade-core/src/store/creations.rs:254` The row makes the role a standing one, see **Standing record** below. |
| <code>sessions[].project</code> | String | If set, resolve through a single <code>projects[].root</code> and the same canonical live ADE project match as pins. A missing field needs an explicit project selection. |
| <code>sessions[].sessionId</code> | String | Required unique full vendor session ID. Store as a pending resume candidate tied to the role, chosen client, and account in new core-only import metadata. The current native session field carries a binding and verification status, and native Resume requires a verified binding and a transcript in the selected home. C1 leaves the active session and history alone. Adoption of that candidate belongs to R6 or a separate owner-confirmed resume card, including same-ID proof and one active holder. `crates/ade-core/src/wire/agents.rs:123`, `crates/ade-core/src/pty/lifecycle/roles.rs:1842` |
| <code>sessions[].read[]</code> (path string or object with <code>path</code> and optional <code>note</code>) | Array of strings or objects. Object members <code>path</code> and <code>note</code> are strings. | Save the ordered absolute paths in core-only import metadata, where they are inert. Two of them can become the files the role rereads after a compaction, see **Rereading** below. Drop descriptions in `note`. |
| <code>sessions[].language</code> | String or null | Save the value in import metadata, as before, and also copy a recognised value into the role's answer language (control.md 4.1) when the role has none. The spellings that are recognised, the warning for any other, and the rules for a repeat import are in **Answer language** below. It has no effect on ADE's interface locale. `crates/ade-core/src/wire/agents.rs:175` |
| <code>sessions[].model</code>, <code>effort</code> | String each | The role's saved model and effort, shown before the confirmation. The check against the account's client, the answers and what a repeat import does are in **Model and effort** below. A name that cannot stand on a client's command line refuses the pair (`invalid_model`). `crates/ade-core/src/wire/agents.rs:175` |
| <code>sessions[].client</code>, <code>account</code> | Not read | Skipped and named. The owner confirms the account of each role, and the account sets the client. |
| <code>sessions[].minTokens</code>, <code>autocompactWindow</code>, top-level <code>minTokens</code>, <code>cacheAgeFromMin</code>, <code>cacheAgeToMin</code> | Number each | Skip. [R7](control.md#74-idle-compaction-and-reread-r7) follows the client's native settings. |
| <code>projects</code>, <code>projects[].root</code> | Array of objects for <code>projects</code>, string for <code>root</code>. | Optional project lookup list. Each root used in a session must resolve to one row. Other project rows never create ADE projects. |
| <code>projects[].rules[]</code> with <code>path</code> and <code>headings[]</code>, and <code>projects[].decisions</code> | Array of objects for <code>rules</code>. String for <code>path</code>, array of strings for <code>headings</code>. String or false for <code>decisions</code>. | The files that all roles of the project reread, taken after the owner's answer, see **Rereading** below. `headings` is skipped and named, because ADE takes a whole file. `false` for `decisions` is skipped and named. |
| <code>projects[].idleWithRoom</code> with <code>backlog.command[]</code>, <code>backlog.timeoutSec</code>, <code>lead.role</code>, <code>pm.role</code> | Object. Objects <code>backlog</code>, <code>lead</code>, and <code>pm</code>. Array of strings: <code>command</code>. Number: <code>timeoutSec</code>. String: both <code>role</code> members. | Defer the wake policy and role references to R6. Drop the command and its timeout. |
| <code>projects[].watchers[]</code> with <code>argv[]</code>, <code>name</code>, <code>stoppedMin</code> | Array of objects. String: <code>name</code>. Array of strings: <code>argv</code>. Number: <code>stoppedMin</code>. | Defer watcher policy to R6. Drop the executable arguments. |
| <code>duty</code> with <code>effort</code>, <code>kind</code>, <code>raiseStopped</code>, <code>waitBusyMin</code> | Object. String: <code>effort</code>, <code>kind</code>. Boolean: <code>raiseStopped</code>. Number: <code>waitBusyMin</code>. | Defer duty policy to R6. |
| <code>duty</code> with <code>workspace</code>, <code>rolesWorkspaces</code> (root-to-selector map), <code>notes[]</code> | Members of the duty object. String: <code>workspace</code>. Map of string keys to string values: <code>rolesWorkspaces</code>. String or array of strings: <code>notes</code>. | Drop workspace selectors and notes. The native project and role record provide placement. `crates/ade-core/src/wire/agents.rs:175` |
| <code>duty.restoreWaitMin</code> | Not read | Skipped and named. It holds back a role while another program restores its tabs. ADE restores its own tabs and has no such wait. |
| <code>hungChild</code> with <code>quietMin</code>, <code>waitQuietMin</code>, <code>waits[]</code> | Object. Number: <code>quietMin</code>, <code>waitQuietMin</code>. Array of strings: <code>waits</code>. | Defer detection policy to R6. Drop command fragments. |
| <code>fanoutGuard</code> with <code>mode</code> | Object with string <code>mode</code>. | Defer client fan-out behavior to the native routing/control policy card. C1 grants no capabilities. |

Propose the PM seat when the title contains `PM` as a whole word and the lead seat when it contains
`lead` as a whole word, case-insensitively. The owner confirms the classification in the preview or
corrects it there. An ambiguous title or more than one candidate for either seat requires the owner
to resolve the conflict before those rows can apply. A confirmed PM uses key `pm` and set `pm`. A
confirmed lead uses key `lead` and set `lead`. Other standing roles use a valid project-unique slug
with the reserved keys `pm`, `lead` and `agent` excluded, and receive set `worker`. Invalid or
colliding slugs require an explicit edit. The native owner-key rule determines the set during
insertion. Realistic event: a project-qualified PM or lead title becomes a longer slug and lands in
the worker set, losing its grants. `crates/ade-core/src/wire/control.rs:133`,
`crates/ade-core/src/store/creations.rs:254`

**Role account.** The account that the owner names for a role is their choice for that role (`chosen_by: person`, [accounts §3.4](accounts.md#34-role-and-project-settings)), as if they had named it at a start. In a project with a plan the pick would otherwise replace the role's client, model and effort at its first start. A project that has a plan, or gets one in this import, also offers `by_plan`: the plan picks the account, the model and the effort of each start, no choice is saved, and the account, the model and the effort chosen for the role before are cleared. The pending session then waits on the first account of the plan that the import can use. The preview's row has `by_plan` only where a plan exists.

**Model and effort.** Realistic event: an imported lead starts for the first time on a model or an effort that nobody chose for it.

- The row has `model` when the file names a model or an effort: the file's pair, the pair the role has now, `status`, `effort_unsupported` and `outcome`. ADE never puts another model in place of the file's.
- `status` is `listed`, `not_listed` or `not_checked`. Only the list of a Codex account that is already in ADE is read, from its `config.toml` and model cache, and no client is started for it. Only a current list can say `not_listed`. Every other account is `not_checked`, and the preview says so: the list of a Claude Code API account takes its key, the settings of Qwen Code can hold one, a Claude Code subscription has no list ADE can read without a request, and an account that this import adds has none yet.
- `effort_unsupported` means that the client, or the listed model, has no such effort. With the file's model the role then runs at the client's default effort.
- `take_model: true` gives the role the file's pair, `false` leaves an existing role its own and a new one the client's default. Without an answer a new role takes the file's pair, unless the client does not list the model: that row has the issue `choose_role_model`. An existing role with another pair has the outcome `choose`. The Settings screen waits for that answer too, and a caller that confirms without it leaves the role's pair as it is.
- An effort belongs to its model. When the file names a model and no effort, a role that changes its model loses the effort it had.
- The confirmation goes by the lists the preview read. A change of a client's list between them needs no new preview.

**Standing record.** Realistic event: a designer or a coordinator is a standing role in the router. As a plain worker it would be stopped after its first returned task ([tasks](tasks.md)) and lose its files after a compaction.

- A PM and a lead stand by their set. For every other role the preview's row has `standing`: whether the import writes the role's standing record ([projects 5](projects.md)). A new role stands unless the owner answers `standing: false`. A role that ADE has already stays as it is until the owner answers `true`. A row whose role has a record has no `standing`, and the import never removes a record.
- The record is `{area, reason}`. `area` is the role's key when it names an area (`design`, `marketing` and the others) and `other` for the rest. `reason` is `router`: the router gives none. A project creation does not offer that value. An older build of ADE cannot read a role with it.
- Such a role is what a standing role of a creation is: a returned task does not stop it, `role.reap` keeps it (`standing`), the plan picks for it with the kind `standing`, and its usage is not counted to a task. There is no approval, since the owner confirms the import.

**Rereading.** Realistic event: a lead that moved to ADE compacts its context and goes on without the team's rules and corrections, which the router gave back to it.

- The router gives back each file of `read`. ADE gives back two files of the role, its corrections and its state, and the project's rule files and decisions ([control 7.4](control.md#74-idle-compaction-and-reread-r7)). The rest of the list is named as not reread.
- The row has `reread` when the list is not empty and the role has an account: `status`, the account's `client`, the `files` that can be chosen, `corrections`, `restart`, and `refused` with a reason for each file. The import proposes `CORRECTIONS.md` and the first file that the router itself treats as a role's state (`RESTART.md`, `STATE.md`, `session-state.md`, `<name>-session-state.md`). The owner can choose others from the list or none, in `reread: {corrections, restart}` of the role's decisions.
- `status`: `enabled`, both are chosen and the import turns `idle_compaction` on; `incomplete`, until both are; `kept`, the role has both in ADE already, and its files and its switch stay; `client_unavailable`, only Claude Code gives files back; `seat_unavailable`, the role does not stand; `too_long`, the names of the files take more than the hook has for them.
- `refused`: `outside`, the file is not in the project and not in the records folder the owner has approved for it (the import approves no folder); `native`, `CLAUDE.md` and rules without `paths:`, which Claude Code rereads itself; `missing`; `not_markdown`, a decisions file that is not `.md`. To tell a scoped rule from an unscoped one, the check reads up to 4 KB of a file in `.claude/rules`.
- `rereads` of the preview has a row for each project whose `rules` or `decisions` differ from ADE's settings, or cannot be taken whole: both lists, `differs`, `refused`, and `limit`, the number of files that fit when not all do. Nothing is taken without an answer in `rereads`, because the files go to every role of the project that rereads. With `limit` the list cannot be taken.
- Two projects of the file with one `root`, and a project that ADE does not have, take nothing, and `rules` and `decisions` are named as not imported.
- A repeat import of a role whose other settings are equal writes these fields alone, also on a role that runs. The client registers the hooks at its next start.

**Answer language.** The router writes the language of a role as free text. After trimming spaces and ignoring case, ADE recognises these spellings and no others:

| Value of `sessions[].language` | Answer language |
| --- | --- |
| `ru`, `russian`, `русский` | `ru` |
| `en`, `english` | `en` |
| `null`, absent, or an empty string | unset, no warning |

The router writes the full English name of the language, for example `Russian`, so that spelling must be recognised. Each further spelling is one more row of the table and nothing else.

- The preview's row of the role has `language: {status, answer_language}` when the file names one: `copied`, `kept`, `unknown` or `client_unavailable`, with the language the role gets or keeps. `unknown` and `client_unavailable` carry the language a reused role already has, and `null` when it has none. The result has `languages`, one entry for each role that got its language from the file. Both leave the key out when there is nothing to say.
- A value that is not in the table gives a preview warning on that role, named by its schema path and role and never by the value (as the other field errors here). It changes no profile: the role is created with no answer language, or, for a reused role, keeps the language it has. An unknown spelling never blocks the import, never makes a row a conflict and never changes another field.
- The language is copied only when the role has no answer language when the import commits. A role that already has one keeps it, on first import and on a repeat, so a language the owner chose after the import survives a second import of the same file. Equality is judged per field: a recognised value equal to the role's language writes nothing to the profile, even when the source spelling changed (`Russian` to `ru`). The saved import text is not a profile field and follows the file as written, so a changed spelling is stored as the file has it. The row as a whole is judged by the rules below, with one exception that the next bullet states.
- The role's source revision still includes the `language` text, so a change of the file makes an old preview stale (**Source recheck**). The saved text stays in `account_import_roles.language`, stored as the file wrote it, as evidence; nothing reads it at launch.
- A reuse that is otherwise equal still gets the language. The role matches as reuse (same client and set, no conflict), its saved text, source revision and pending metadata equal the file, so the importer would write nothing, its client is not OpenCode, the value is recognised and the role has no answer language. This happens when the file was imported before native role profiles existed and the same file is imported again. The confirmation then writes one thing, the role's profile row, and no other row, import metadata, timestamp or additional receipt. It comes after the checks that already apply, which stay as they are: a conflict, a changed input (**Source recheck**) or a changed destination row (**Destination recheck**) stops it as they stop any row. A second confirmation finds the language set and writes nothing.
- The copy sets the role's profile (control.md 4.1) and writes one row if the value is recognised. The language copy never sets a permission, and the file holds none. The delivery is staged as the profile is (control.md 12.3):
  - ADE-417 normalizes, saves and reports the language only. The preview and the result carry the language and no permission, the store's permission column is not written, and a role that the import creates has `default`, because the file names no permission.
  - ADE-418 adds the permission to the preview and to the result, as what a role has or would get. Until the next stage that is `default` for a created role and the saved value for a reused one. A preview row has `permission: default | full`, left out for a skipped row and one without a project. The result has `permissions`, one `{role_id, title, permission}` for each role the import wrote, read in the commit's own transaction and left out when it wrote none; a role that only got its language is named in `languages`.
  - ADE-419 adds the copy of the app-wide setting: a role that this import creates takes `permission` from the app-wide setting for new roles (control.md 4.1) at the moment of the commit, as every other role creation does. A reused role keeps the permission it has: the setting is not read for it, and the profile-only update above writes the language alone. The preview shows the value it read. Only the owner changes that setting, and the import does not freeze it, so if the owner changes it while a preview is open, the roles get the new value. The result lists, for each role, the permission and language it got, so the owner reads what was applied and not what was previewed.
- The language applies from the role's next start, whichever client the owner confirms. ADE never sets a language or `full` on an OpenCode role, which does not apply them until OpenCode is qualified on a real client (control.md 4.1), so the preview says "not available for this client yet" and the language is not saved in the role's profile. The original text stays in the import data (`account_import_roles.language`). Eligibility is judged against the client the owner confirms for the role. A role that the import creates on OpenCode has no language and `default`, at every stage above and whatever the app-wide setting is. A reused OpenCode role that already carries saved values keeps them, and the import changes nothing on it.

Match existing roles by the resolved project and approved key. Preview a same-client, same-set match
as reuse. A client or set mismatch, an occupied role or a different native binding or pending session
on the match is a conflict. Resolve it outside C1 or skip it. For an ordinary standing role the owner
can also choose a different valid key. Matching imported settings return an unchanged row even if the
role has since started, apart from the profile-only language update above. Realistic event: the project already has a PM added through ADE and that role
is running or bound to a different session.

## Preview, confirmation and retries

1. **Local owner.** Restrict preview and confirm to the local desktop owner. Realistic event: an
   agent or paired device with ordinary Settings access invokes an import that changes account
   defaults and privileged team roles.
2. **Preview.** Read both files, match existing records and build the plan in memory for the selected
   projects. Show each account, pin and standing role, including the full candidate session ID for its
   owner, proposed changes, dependency conflicts and deferred policies. List inactive and unknown
   fields present in the files under **Not imported**, using schema paths without values, indexes or
   dynamic map keys. Rules about money, limits and prohibitions stand in their own open list, with the
   statement that they have no effect in ADE. Existing settings are kept by
   default. Preview and cancellation make zero writes to the core store, journal, sources or homes.
   Realistic event: the owner opens the preview to see how many pins would change and cancels.
3. **Source recheck.** Bind confirmation to the current owner's preview, its displayed decisions,
   and snapshots of both selected input files. Re-read the inputs at confirmation and require a new
   preview if either changed. Realistic event: the router rewrites one of its configs while the
   preview is open. If a preview expires or either file changes, build a fresh preview before applying
   choices again. Match account choices by source ID, role choices by session ID and pins by project
   and name. Preserve choices for unchanged rows, remap references to reordered accounts, and show
   new, changed and removed rows. A refreshed preview still requires a separate confirmation.
4. **Destination recheck.** Revalidate the inspected ADE rows under the store write lock before
   applying the displayed plan. A changed row or new conflict requires a new preview.
   Realistic event: the owner edits the same account or project settings from a second window or
   the phone while the preview is open.
5. **Atomic apply.** Apply the approved rows and dependencies as one store transaction, including
   import metadata and the successful receipt. The rules the owner took follow in the policy file
   (**Two writes**). Publish native updates after commit. Any failure
   leaves the affected rows and receipt as they were. Realistic event: the app closes after inserting
   account rows and before writing the pins and roles that use them.
6. **Retry and repeat.** Replaying the same confirmation returns the committed receipt. A separate
   confirmation of a now-stale plan requires a new preview. Realistic event: the owner double-clicks
   Confirm or confirms in two windows. A fresh preview reuses the same canonical account and project
   identities and the same project/key pair. If the proposed records and import metadata are equal to
   the saved values, confirmation writes nothing, including timestamps and an additional receipt,
   except the profile-only update of an unset answer language (**Answer language**).
   Realistic event: the owner opens the import a second time to check whether the first attempt saved.

## Implementation acceptance

- Import one synthetic fixture pair using the source profiles above. Show the matched and
  proposed accounts, ordered pins, explicit quota choices, and stopped role records. Verify
  that session candidates, language and ordered read paths survive a core restart.
- Cover the selection rules: each kind of rule beside the one in force; only taken rules written, and
  no rule taken leaves the policy file byte for byte as it was; a rule of an account the same import
  adds; zero, a fraction and a word that is no level; a damaged file; a failure before the commit, a
  failure after it and the second try; a file edited meanwhile; no pause reason in the store, the
  trace or the policy (ADE-552).
- Cover the model and effort: the first start of an imported role runs with the shown pair, in a
  project with a plan and in one without; a model that the client does not list waits for the owner;
  an existing role keeps its pair until the owner takes the file's; `by_plan` saves no choice; the
  key of an API account is never read (ADE-553).
- Cover the standing record: a new role gets it, one that ADE has does not without an answer, and a
  standing role with the worker set keeps running after it returns a task (ADE-554).
- Cover the reread: import, compaction, and the role has its corrections, state, rules and decisions;
  the proposed files, the owner's own choice and one file alone; each reason for a refused file; a
  role that has its files keeps them; another client and a role that does not stand get none; the
  project's files only after the answer; no text of a file in the preview, the store or the trace
  (ADE-554).
- Cover the answer language: `Russian`, `ru`, `English` and `en` give the role `ru` or `en`; `null`
  and an absent value give none and no warning; an unknown spelling gives a warning with no
  value in it, an import that goes through and no change to the role's profile, also on a reused
  role that has a language; a role that already has a language keeps it on a repeat import, and a
  changed spelling of the same language writes nothing to the profile, and the saved import text
  follows the file as written; an otherwise equal reuse of a role with no language, imported again
  after the feature ships, gets the language in its profile and no other write, a conflict or a
  stale preview stops it, and OpenCode gets none; the result names the language each role got
  (ADE-417). From ADE-418 the preview and the result name the permission too, `default` for a
  created role until ADE-419 and then the app-wide setting at the commit, and `default` for a role
  created on OpenCode.
- Cover a legacy pair with absent optional settings. Accept unknown fields at
  the top and deep in a file, name them, and list rules apart from ordinary fields. Refuse changed
  versions, wrong types, duplicate known keys, duplicate IDs and malformed nested fields. Verify the
  paid results are deferred and active native settings are protected. Check that field errors contain
  no input values.
- Check both paths for pins and roles that refer to a skipped or held account. A reduced pin
  and a different role account must be visible owner choices before confirmation.
- Use project-qualified titles with the role word in different positions. Assert that owner-confirmed
  PM and lead rows persist their reserved keys and sets and other standing roles get the worker set.
  Cover a duplicate candidate for a seat and an existing role with a different set.
- Check no writes before the owner confirms, cancellation, refusal from a non-owner
  connection, source and destination drift, rollback on a mid-apply failure, parallel
  confirmations, and replay and repeat on an identical import. Compare rows and timestamps.
- Fail the I/O fixture on any read of a referenced key file, any sign-in probe or any launch. No
  text of a role document leaves its file. Check the Settings preview on hosted CI at the required widths.

## Implementation card

Estimate 1,900–2,500 changed lines including tests and wire schemas across two core cards and one
Settings card. The first core card publishes the wire contract before Settings starts. It specifies
the feature and operation names, argument and result shapes, authorization, stable error reasons,
and metadata fields and lifetime in [Core IPC](core-ipc.md). The commit card owns the durable metadata
schema.

| Work | Files | Size |
| --- | --- | --- |
| Core 1. Input profiles, preview and wire | `docs/contracts/core-ipc.md`, `crates/ade-core/src/wire/accounts.rs`, `crates/ade-core/src/wire/requests.rs`, `crates/ade-core/src/ipc/dispatch.rs`, account schema and examples in `contracts/core-ipc/`, a new module under `crates/ade-core/src/accounts/` for parsing and planning, `crates/ade-core/tests/conformance.rs`, and preview integration cases under `crates/ade-core/tests/`. | 850–1,100 |
| Core 2. Confirm and commit | The import module and dispatch, shared account validation in `crates/ade-core/src/accounts/mod.rs`, transaction helpers in `crates/ade-core/src/store/accounts.rs` and `crates/ade-core/src/store/creations.rs`, a new role-import metadata migration and `crates/ade-core/src/store/database.rs`, and confirm and retry integration cases under `crates/ade-core/tests/`. | 550–750 |
| Settings | `ui/src/accounts/AccountsSettings.tsx`, a new import dialog in `ui/src/accounts/`, the typed IPC bindings in `ui/src/ipc/`, strings in `ui/src/i18n/en.ts` and `ui/src/i18n/ru.ts`, and the Settings flow in `ui/e2e/`. | 500–650 |

The implementation cards must name their protected conformance, integration and e2e test paths.
