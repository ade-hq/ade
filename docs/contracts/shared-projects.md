# Shared projects (ADE-232, not built)

## First piece for two people (1a, not built)

This account-free trial needs the owner's approval in question 1.

Anna copies an invitation link for Shop and gives it to Ben. He accepts,
and Anna confirms his request. Both open Shop in Projects and see
the same tasks. Anna moves SHOP-12 to In progress. Ben sees the move.
He can open the card, filter the list, refresh, decline an invitation or
leave. Anna edits on her existing board. Ben's copy is read-only.

Use one registered repository project, including a single-agent project,
and one guest. The trial uses a link alone. Neither person needs an adehq
login or verified email. The guest needs neither Git nor a model account.
Joining creates a Projects view at `?shared=<id>`, separate from
`?project=<id>`. Show it even with zero local projects. Joining creates
no folder, checkout or team. A person with a checkout of the same name sees
two clearly labelled entries.

The guest sees the project name, creator, inviter, member names, connection
state and last update. Each published card shows its key, title, column,
order and visible parent. Show the task list and a card detail with these
fields only. Include open and closed cards. Archived cards disappear.
An empty published list says “No shared tasks yet”.

Anna chooses a scope in Share before she copies the link. Show the list
that Ben will see alongside Anna's private board.

- **All tasks** is the suggested choice. Show that new tasks and changed
  titles will be shared automatically. One confirmation enables the scope.
- **Selected tasks** lets Anna choose cards and review their current titles
  before publishing. New cards stay private until she adds them. A title
  edit leaves the last approved title in both shared views until Anna
  chooses Review changes and approves it.

In either scope, **Keep private** takes a card out of the shared list and
keeps it out through edits, moves, archive and restore. It can be shared
again by an explicit choice. Set `parent_id` to null if the parent is absent
from the outgoing list, including private, unselected and archived parents.
Moves and archive changes follow automatically. Hold back only the card
that fails the private-reference check and notify its sharer. A withdrawn
card drops from the next complete list, including after reconnect.

The guest has no editor, assignment, comments, mail, chat, terminal, files,
CI, decisions, accounts, usage or agent controls. There is no worktree,
setup command or port allocation. The first trial ends with leave or removal.

### Invite and accept (not built)

1. Anna chooses the task scope and Copy invite link. She gives the link
   to Ben herself. The link carries Anna's public endpoint, relay hint,
   invite ID and a random 128-bit one-use code in the fragment. It carries
   no project text. Keep the code out of server requests, logs, history
   and process arguments.
2. Ben opens Join in Projects, pastes the link and enters a display name.
   Refuse a malformed relay hint or one outside the core's configured
   relay origins before dialing. Show the reason. His core connects to
   Anna's core over iroh. If she is away, keep the pasted invitation
   pending and offer Retry. Once connected, show the
   inviter's display name, project name, access and expiry.
3. Ben chooses Accept or Decline. Decline closes his preview and leaves
   the link available to the person Anna meant to invite. Accept sends
   Ben's display name and waits for Anna. Anna's core holds one pending
   accept per invite, bound to the requesting endpoint and reply ID.
   Ben's core retries with that pair if the response is lost. A different
   reply is refused with a reason shown to that guest. The pending accept
   stays in place.
4. Anna sees “Let Ben join Shop?” and confirms or refuses. The confirmation
   applies to the request shown. The core verifies the peer endpoint, code, expiry
   and available seat. It consumes the invitation and stores the grant
   in one transaction. A second device cannot redeem it. A retry of the
   accepted request gets the same receipt only while the grant is active.
   After removal or leave return `removed`. Refusing or cancelling closes
   the invitation. If acceptance committed before cancellation, Anna can
   remove Ben. Show Shop to Ben after the grant and complete first list.

The first trial allows one guest per project. Only one invitation may be
outstanding, and only while the seat is free. The inviter can cancel it.
Invites expire after 24 hours on the issuer's clock. A link preview cannot
consume the code. An expired invitation offers “Ask for a new invite”.
This opens a copyable request for the person to send.

### Storage and reconnect (not built)

| Creator's core | Guest's core |
| --- | --- |
| Existing project and tasks. Shared ID, task scope, private card IDs, approvals for selected cards, roster, invitation state, revision and receipts. | Invitation, shared ID, invited origin, grants, member names and last complete list in a separate store. No local project row or account binding. |
| Durable pending sends and last acknowledged revision per recipient. | Last applied revision, local filters, pending answer or leave and receipts. |
| Private endpoint key and pending link verifier. | Own private endpoint key and pending link code until settled. |

Each core keeps its own key in owner-only storage. Remove spent codes.
On the inviter's core keep a verifier for the pending code. Compare the
presented code in constant time. If a copy fails, let the person cancel
and issue a fresh link. Do not store the full link in the operation log.
Use the existing SQLite transaction and migration pattern. A restart
restores pending work. No relay mailbox. Closing a window leaves the core
running. A stopped core is away.

- Ben away. Anna keeps editing. Her view shows “Ben is away” and the
  last revision he acknowledged. He sees the last complete list offline.
- Anna away. Ben can read the cached list with “Anna is away” and its
  last update. Refresh retries the connection. It cannot claim freshness.
- Both away. No delivery. On reconnection check membership first, then
  send the current list if revisions differ. Apply it atomically. A lost
  acknowledgement repeats the receipt. An older list cannot win.

A heartbeat every 15 seconds marks a peer away after three misses.
A failed connection shows the reason and Retry. Reconnect with backoff
up to one minute. A fresh heartbeat alone cannot mark a list up to date.
If the creator loses their installation for good, piece 1a cannot recover
the share. The guest can still read the last complete offline copy.

Ben can leave offline. Hide Shop, discard its cache and pending work,
keep a minimal leave receipt and retry notice. Anna can remove Ben or
stop sharing offline. Stop sending locally at once. On reconnect deliver
the removal before any content. Until acknowledged show “Removal pending”.
The other machine can still read its offline copy until it learns of removal.
Then erase the shared cache, drafts and outstanding sends. Keep a revocation
record to reject old traffic. Existing local tasks and checkouts survive.
Copies someone already made remain theirs. Rejoining takes a fresh invite.

### Screen words (not built)

| State | English | Русский |
| --- | --- | --- |
| Open | Share project / Join | Поделиться проектом / Вступить |
| Task scope | All tasks / Selected tasks | Все задачи / Выбранные задачи |
| All tasks | New tasks and title changes are shared automatically. | Новые задачи и изменения названий будут видны автоматически. |
| Selected tasks | Choose tasks and review their titles. | Выберите задачи и проверьте их названия. |
| Private task | Keep private / Share again | Скрыть из общего списка / Снова показать |
| Link | Copy invite link / Paste link | Скопировать ссылку-приглашение / Вставить ссылку |
| Guest name | Your name | Ваше имя |
| Preview | Anna invites you to Shop. Join? | Анна приглашает вас в проект Shop. Вступить? |
| Scope | You can view shared tasks. | Вы сможете смотреть общие задачи. |
| Answer | Accept / Decline | Принять / Отклонить |
| Link ready | Waiting for a reply / Cancel invite | Ждём ответа / Отменить приглашение |
| Away before preview | Inviter is away / Retry | Пригласивший не в сети / Повторить |
| Pending confirmation | Waiting for Anna to confirm | Ждём подтверждения от Анны |
| Link approval | Let Ben join Shop? / Confirm / Refuse | Разрешить Бену вступить в Shop? / Подтвердить / Отказать |
| List | Shop · Shared / View only | Shop · Общий проект / Только просмотр |
| Empty | No shared tasks yet | Общих задач пока нет |
| Selected title edit | Review changes | Проверить изменения |
| Away | Anna is away · Updated at 14:30 | Анна не в сети · Обновлено в 14:30 |
| Expired | Invite expired / Ask for a new invite | Срок приглашения истёк / Попросить новое приглашение |
| Exit | Leave project / Stay | Выйти из проекта / Остаться |
| Confirm | Leave Shop and remove its shared tasks from this device? | Выйти из Shop и удалить общие задачи с этого устройства? |
| Remove | Remove Ben / Removal pending | Исключить Бена / Ждём подтверждения удаления |

At 390 px Join opens over Projects. After pasting the link and entering
a name, the guest sees the preview. After confirmation the same space
shows the list. The columns below show successive screens. Buttons wrap
as whole controls.

```text
Проекты                        Проекты                     Shop · Общий проект
Вступить                       Анна приглашает вас         Только просмотр
Ваше имя [Бен]                 в проект Shop. Вступить?    Анна не в сети
                               Вы сможете смотреть         Обновлено в 14:30
[Вставить ссылку]              общие задачи.               В работе
                               [Принять] [Отклонить]       SHOP-12  Оплата
                                                           [Выйти из проекта]
```

At 1440 px the creator's Share sheet opens beside the board. After Ben
accepts, the confirmation replaces the invitation controls in the sheet.

```text
Projects     Shop       Shared tasks        Share project       After Ben accepts
Shop         Tasks      SHOP-12  Checkout   (*) All tasks       Let Ben join Shop?
             Members    [Keep private]      ( ) Selected tasks  [Confirm] [Refuse]
                                            [Copy invite link]
```

## Identity and wire for all pieces (not built)

Use the creator's project UUIDv7 as the shared ID. The guest stores it in
a separate namespace. A local binding later maps that ID to a local
project UUID. Never match by name, path or Git remote. Keep the creator's
local origin. Save the guest's origin as `invited` with the inviter's
installation ID. The creator and inviter can differ.

A member has a project-scoped ID, display name, optional adehq account ID,
installation ID, public endpoint ID, grant set and state. One installation
per membership. An account can have several installations. A new machine
requires a new grant. A guest becomes a registered member only by explicit
rebinding and a new grant. Keep old authorship. Model accounts are separate.

Use the existing task UUID and display key. A role address is
`(member_id, installation_id, role_id)`. Names such as PM are labels.
A running generation adds its generation number. A new member ID on rejoin
prevents an old mailbox or approval attaching to the new seat.

Draft local operations, **not built**. Only the local person or their paired
phone may call these. The paired phone acts on its own core.

| Draft | Input | Result |
| --- | --- | --- |
| `share.preview` | local project ID, scope `all` or `selected`, selected and private task IDs | Outgoing fields, current list and source revisions |
| `share.invite` | preview ID, inviter display name | Invite ID, expiry, state and link once |
| `share.open` | pasted link, guest display name | Pending preview |
| `share.reply` | invite ID, accept or decline | Pending or settled receipt |
| `share.confirm` | invite ID, joining endpoint, reply ID | Grant or refusal |
| `share.list` | none | Invitations and shared project summaries |
| `share.get` | shared ID | Roster, grants, published list and freshness |
| `share.refresh` | invite ID or shared ID | Request immediate reconnect or retry. Freshness changes only when new data commits. |
| `share.publish` | preview ID for a scope or selected-card change | New list revision |
| `share.keep_private` | shared ID, task ID | New list revision with the card withdrawn |
| `share.cancel`, `share.leave`, `share.remove`, `share.stop` | invite or shared ID, member ID for removal | Local result and outstanding notices |

Use an immutable UUIDv7 `op_id` on each write. A changed selection or
selected title requires a new preview. The `all` scope authorizes the
allowed fields of current and future tasks, subject to exclusions.
It has no per-title approval. Bind receipts to sender, project, operation
and exact input.
Retrying with different input gives `conflict`. Notify the UI after commit
with a shared ID and revision. Reload from the core on missed notifications.

### Peer protocol (not built)

Use a separate iroh endpoint and ALPN `adehq/share/1`. Keep the phone's
`adehq/core/1` and pairing keys separate. Connect outbound through the
configured own relay. Authenticate the peer with iroh's remote endpoint
ID. Match any relay hint to a configured relay origin before dialing.
Reject malformed or unconfigured origins. Check the peer binding against
the invitation. A claimed installation ID alone proves nothing.
No remote local IPC or shell.

One bidirectional stream. Use length-prefixed UTF-8 JSON, big-endian u32,
at most 64 KiB per frame. Reject bad lengths before allocation. Negotiate
version and supported kinds in `hello`. Reject unknown versions and fields.
Only invitation traffic precedes admission. Bind the stream to one project
and member pair. Recheck the grant and epoch at each read, write and send.

Before admission, `hello` carries the protocol version, supported kinds
and installation ID. The guest first presents the code over this
encrypted stream. `invite` then carries invite ID, mode `link`, inviter
display name, project name, access summary and expiry.
`reply` carries invite ID, operation ID, accept or decline and display
name. The creator returns the grant or a terminal reason. The guest's
local accept request stays pending until it has the grant and list.
An unrecognized endpoint gets no project name until the code checks out.
The first `grant` answers
the outstanding reply on the same connection. The guest stores the binding
before processing any snapshot. A lost grant requires the same endpoint
and reply ID. Check active membership before resending the grant.

Every admitted frame carries `v, kind, project_id, epoch, sender_member_id,
installation_id, op_id, stream, seq, payload`. Use unsigned decimal strings
for sequence numbers. The sender owns the sequence per recipient and stream.
From piece 2, board events, snapshots and resume carry the board position
`(epoch, writer_term, sequence)`. Compare board sequences only within the
same epoch and writer term. Never expose gaps in a private ledger.
Timestamps are display data.

- `grant, revoke` carry the grant ID and terminal state. A grant includes
  the creator, roster, rights and epoch. A revocation can close an older
  stream even when normal reads have been withdrawn.
- `resume` carries the last applied sequence per stream. Send membership
  changes first. A stale or revoked peer gets only the relevant control
  result. A new epoch invalidates old pending requests. A leave or
  removal notice takes priority over every data stream. A peer with an
  older epoch may receive a new grant only from the creator's endpoint.
- `snapshot_begin` carries revision, row count and page count.
  `snapshot_page` carries revision, index and rows. Each task has `id, key, version,
  title, status, position, parent_id`. Use the four built-in board statuses.
  Sort by column, position and ID. Validate unique IDs and keys, parent
  links and counts. `snapshot_end` commits only a complete matching revision.
  Give all pages of one snapshot the same sequence and operation ID.
  A repeated page must match its stored index and contents.
- `ack` names the committed operation and sequence. Interrupted pages stay
  invisible. Restart the snapshot on a new revision. Bound staging to
  10,000 cards and 16 MiB per list. Report a limit before publishing.
  Never silently truncate. A failed list leaves the last complete view
  in place. The sender sees the limit and can narrow its selection.
- `event` and `request` reserve typed payloads for later pieces. An
  unsupported kind fails closed. A gap requests a fresh snapshot. A
  duplicate gets its receipt. A new operation with an old sequence fails.

Control replies and heartbeats do not advance data cursors. For the first
piece a complete board snapshot can skip obsolete revisions. The guest
acks the new revision only after commit. Later deltas use the next
contiguous sequence within the same board base. On a lost acknowledgement
resume from the guest's committed cursor.

The first piece sends full lists on change. This fits the small trial.
Coalesce changes while a transfer is pending. Store revision and outgoing
intent with the board write. Build pages from one consistent read. Recheck
the current grant, scope and private exclusions before sending each page.
A card made private invalidates an in-flight older list. The guest applies
the newer complete list and removes that card from its cache. A missed update
after a crash is recovered from the stored revision.

The first grant starts epoch 1. Each task version advances on a published
change. Keep the list revision separate from the task version. A guest may
see a newer list without a change to SHOP-12. Never reuse a revoked membership.

## What main has today

Source at `179fe9c91948140eb70fbabd2bd6403017bae0f7`. Code paths below
start at `crates/ade-core/src/` or `ui/src/`. Contract references describe
intent. The code anchors distinguish it from shipped behavior.

| Existing data or action | Evidence | Across machines |
| --- | --- | --- |
| Installation | `store/database.rs:55,87,817`, `supervisor/mod.rs:672-708`, `wire/common.rs:188` | Reuse the stable ID as is. It identifies a store. |
| Projects | `wire/projects.rs:105-152`, `projects/mod.rs:37,661,690-731`, `components/ProjectsRail.tsx:404` | Reuse ID and origin. View only for a guest. Registration uses local paths. The invited variant is reserved here. |
| Participant | [core IPC](core-ipc.md) §§3.2, 18.2, lines 416 and 2396, `wire/common.rs:330-337` | Future principal. No remote member grants in the local caller table. |
| Phone and relay | `remote/mod.rs:46-47,338-356,415-475`, `remote/offer.rs:89`, [core IPC](core-ipc.md) §4.8 | Reuse the transport. Pairing gives access to one's own core only. |
| Standing roles and teams | `store/entities.rs:16-59`, `pty/lifecycle/roles.rs:1085,1170,2272`, `team/Roster.tsx:489` | View only. Local role keys, processes, generations and grants belong to one core. |
| Single agent | `projects/mod.rs:467-510`, `components/ProjectPage.tsx:116-150,264` | Board view only. Keep the single-agent screen free of team controls. |
| Tasks and journal | `tasks/record.rs:95-106,261,300-311`, `store/tasks.rs:219,258,365`, `store/tasks/journal.rs:76,261,339` | Reuse UUIDs. View only until a writer confirms changes. Keys and journal sequences are local. |
| Board | `store/tasks.rs:334`, `team/TaskBoard.tsx:428`, [board](task-board.md) lines 3-24, 43-49 | View only. Local placement is transactional. The team event rules already exist on paper. |
| Agent mail | `tasks/mail.rs:663`, `store/tasks/mail.rs:76-90,139,171-181`, `wire/tasks.rs:893` | Reuse origin. Delivery and acknowledgement need a remote recipient. No shared inbox as is. |
| Proposals and decisions | `store/owner_pages.rs:110,165,203,277,416`, `team/OwnerPages.tsx:43` | View only after publication. The local owner verdict cannot decide for the team. |
| Accounts for this project | `store/accounts.rs:690,824-846`, `accounts/AccountPlanEditor.tsx:154-178,579` | Local only. The allowed list and preferred account refer to this registry. |
| Managed account plan | `store/account_plan.rs:127,172,225-235,285`, [accounts](accounts.md) §§3.4, 4.4 | Local only. Even “all” expands to this person's subscriptions. |
| Usage and limits | `store/usage.rs:197,280,323,385`, `usage/mod.rs:96-156`, `usage/limits.rs:266,313`, `usage/LimitsView.tsx:1069` | View only by consent. Keep raw readings, spend and eligibility local. |
| Pick history | `store/pick.rs:201,272,341`, [pick](pick.md) lines 822-864 | View only. Decisions and outcomes provide a source for ADE-231. They include private evidence. |
| Handover | `pty/lifecycle/handovers.rs:166,438,686,930`, [handover](handover.md) §2 | Local only. The pack includes a path, account, session and conversation. |
| Waiting for you | `waiting/WaitingOverview.tsx:38`, [waiting](waiting.md) §§1, 3, 6 | Local only. A request for Ben can create a new wait on Ben's core. Anna cannot answer it. |

The earlier inventories in [projects](projects.md) §0, [control](control.md)
§0 and [usage](usage.md) §0 predate some of these paths. In particular,
the board works in a single-agent project. The joined view needs no special
team mode. The built-in space for quick sessions has no board.
Exclude it and the sandbox from invitations. The project and phone
features give us neither an adehq login directory nor a peer roster.
The existing relay setting is a default in source. It gives no evidence
of a running server.

## Later pieces, in order

Each step adds a usable action. Until both ends support a kind, the
sender keeps it local. All new operations below are drafts, **not built**.
Use the shared ID and operation ID on each command. The sender derives
actor and seat from the authenticated local principal. The receiving core
checks that the sending endpoint owns that seat.

| Step | Draft commands (not built) | Required subject |
| --- | --- | --- |
| 1b | `share.invite` with mode `login` | Preview ID, destination login and installation ID |
| 1 | `share.grant`, `share.bind_role` | Member, seat, grants and epoch |
| 2 | `share.edit` | Task, expected version and typed change |
| 3 | `share.send`, `share.read` | Recipient or thread, message ID and approved text or receipt |
| 4 | `share.opinion`, `share.decide` | Proposal, round, expected verdict revision and choice |
| 5–6 | `share.visibility` | Category, item, audience, expected policy revision and state |
| 7 | `share.offer`, `share.answer` | Task, target seat and current PM term |
| 7 | `share.transfer` | Duty, handoff or creator recovery, target seat and current term |
| 7 | `share.limit_set` | Shared project ID, the local member's share and expected revision |

### 1b. In-app invitations by login (not built)

Card B adds adehq accounts and the in-app invitation. Registration takes
a login and password. The inviter links and verifies an email in Profile.
The account service checks that verification before issuing either kind of
product invitation. Local use still works without an account. A guest can
accept a link without signing in.

The inviter picks a login. If several installations are signed in, show
their machine aliases and let the inviter pick one. Show the destination
before sending. Bind the invitation to that account, installation and
public endpoint. Use the separate iroh sharing connection for delivery.
Both cores check the other endpoint's account binding. The recipient checks
that the invitation addresses their account and installation. Show it after
its local commit. Keep it pending on the sending core if either side goes
offline. Cancel and decline clear both previews when delivered. Accept uses
the same grant and task list flow.

Use the existing invitation ID and optional account ID. Negotiate support
for mode `login` before sending it. In that mode the invite carries the
inviter's and recipient's account IDs. The app shows the inviter's login
and project name from the authenticated offer. A signed-in account can be
bound to an existing link membership only with a new grant. Keep its
authorship. Do not reissue the task list or change its IDs just because the
guest signs in.

The directory holds account, email verification and routing data. The core
owns invitations and the roster. The service receives no project ID,
invitation text or board data. During a directory outage, hold new
admissions that require verification. Existing grants keep working.

### 1. Invite more people and give agents roles (not built)

Every active member with verified email may invite. The creator manages
the roster. A member's invitation goes to the creator for admission, with
the inviter and target visible. A link guest may decline, leave or ask to
link an account. A guest without verified email cannot issue an invitation.

For a member's invitation, the creator checks the inviter's grant and
email and binds the request to the destination. The creator issues the
actual grant. Keep the inviter's identity in the origin record.

The creator issues a new membership epoch for each join, removal or grant
change. Distribute the complete roster and grants through authenticated
links. Each installation stores the highest accepted epoch. The creator
can remove anyone else or close sharing. The creator leaves by closing it.
A member can always leave. Remove outstanding invitations from a departing
inviter. Preserve confirmed task history with the former member's name.

A connected member stops sending to a departed peer on learning the change.
The creator tracks acknowledgements from every remaining installation.
Show “Removal pending” until all have applied it. An isolated peer can
still have the old roster. Require a fresh creator check before opening
a new peer connection or publishing to a newly added recipient. Existing
connections end on receipt of revocation. A member can stop sharing locally
at once. No promise of instant revocation across a partition.

The creator proposes a role and grants. The person's own core accepts the
seat and binds it to a local role. The intersection of both grants applies.
Both sides see who fills each seat. The holder's machine owns its running
state. Removing a seat revokes its project access and cancels unaccepted
requests. A local process remains under its owner's control.

### 2. Edit the board from either side (not built)

Give people separate create, edit, assign, comment, move and archive grants.
Default to read. A remote agent can propose only the actions granted to
its role in this project. A board assignee has no execution authority.

Use the [board contract](task-board.md) lines 43-49. The creator initially
holds the board writer grant. Only the current writer commits a shared
event and allocates a task key. A member can take that duty by a recorded
handoff. Put shared cards under that writer on every machine, including
the creator's. Route local CLI, UI, agent and tracker edits through the same
check. Keep private cards local. Reserve the writer's key range for shared
cards. Other installations use their own private prefix. On upgrade, seed
the shared board once from the last published list. Keep task IDs, versions
and keys. Initialize a project event cursor at that snapshot. A later edit
to an unpublished local card stays local.

A request names the actor, operation ID, epoch, task ID, expected version
and typed patch. The writer checks grants and current state in the same
transaction as the event, receipt and project sequence. Offline edits
stay labelled drafts. On reconnect send them in order. The author sees
the accepted version or a conflict with both values and a choice to retry.

- Two people edit SHOP-12 at version 7. The writer accepts the first
  title, advances to 8 and offers the second author a comparison. A
  simultaneous label edit can proceed if its field version still matches.
  Never choose by clock.
- Moves check the task version and destination anchor. A moved or archived
  anchor requires a new choice. The writer applies board ordering and any
  renumbering together. Check parent cycles and sprint membership there.
- A comment appends once by ID. Preserve the author. A retry cannot create
  a second comment. Archive and restore are explicit events.
- Execution changes, dispatch, review and merge retain their own grants.
  A board move cannot close work. Publish the resulting placement with its
  execution event. Keep one holder and one open assignment chain per task.

Keep the last confirmed board position and a snapshot at compaction. Replay
contiguous events only if their fields are still allowed. A missing range
or a range containing withdrawn content gets a fresh authorized snapshot.
Keep local drafts apart from confirmed rows. A later binding to
a checkout requires an explicit local choice and a repository match.
No automatic import, merge or overwrite of existing local cards.

Use a separate writer term within a membership epoch. A writer transfer
advances the term. Only the creator can change the membership epoch.
For ordinary roster changes, the current writer must acknowledge the new
epoch before admitting writes under it. While waiting, the creator can block
its own sends and record a pending removal. Show the last confirmed roster
and pending change.
If the writer left, was removed or lost their installation, the creator
can explicitly take writing back. Advance the epoch, revoke the old
writer grant and set a new base from the creator's last confirmed board.
The full recovery snapshot contains only the shared part of the creator's
board, with every card marked private excluded. It names the recovery base's
position in the old board history.

Replay no deltas across the recovery base. Each still-admitted peer
entering the new epoch atomically replaces its confirmed board with the
full snapshot. Keep only confirmed rows and edits after the recovery base
that are missing from the snapshot as local drafts, with a visible note.
If a card was in the base and is missing from the snapshot, treat it as
withdrawn. Drop the cached row and every edit to it, including later edits.
Show a note without the card's text. Resubmitted drafts get new keys.
A disconnected former writer can still confirm writes locally until
it learns of the new epoch. Those writes then follow the same rules.

### 3. Agent mail and the team's chat (not built)

An addressed letter goes to a named seat and optionally a task. The sender
keeps it until the recipient commits it. Preserve `origin.installation_id`
and message ID across retries. The destination alone acknowledges reading.
Show queued, delivered and read separately. A removed seat returns a refusal.
No automatic forwarding to its replacement.

The project chat and each task chat in ADE-774 show messages deliberately
posted there. The team can read these and the shared agent correspondence.
Private local mail stays local. Use a project thread or a task ID, author,
message ID and sender sequence. A reply names its parent. Deduplicate at
each recipient. Show missing predecessors until they arrive. The PM can
read and answer. Posting cannot wake a paid agent.

The creator chooses ADE chat or Telegram as the main channel. ADE-781 adds
the latter after the shared chat. The creator creates the managed PM bot,
chooses or creates a group and grants access. Each person can open the bot
link later or skip it. The creator's core bridges approved group messages
and replies. Deduplicate by group and message ID. Show the destination
before forwarding. Bot credentials stay outside project traffic. The
managed bot service handles its own provisioning separately. Leaving ADE
does not remove a person from Telegram. Show the group admin that action.

### 4. Team decisions and proposals (not built)

Members can read published rounds and add opinions. The PM weighs them
and reports the result in chat. The creator settles disputes. Record who
decided, the proposal, round, option, verdict revision and published words.
Show the outcome in the thread and on the owner page.

A later round cannot inherit a vote. A stale answer keeps the draft and
asks again. A correction appends a new decision linked to the old one.
The creator alone confirms a disputed verdict. Other machines can show
pending opinions while the creator is away. Never copy a local owner
signature, private attachment or approval into a team decision. A decision
received by sync updates the view only. It inserts no live task mail and
wakes nobody.

### 5. See work, limits and skills (not built)

Use separate switches per person and project. A person can narrow each
item to selected members. The creator sets the project switch as a ceiling.
The person's switch and recipient list can only reduce it. Show the exact recipients
and fields before enabling a category. New members need a fresh choice.

| Item | Shared view | Source and update |
| --- | --- | --- |
| Agent work | Seat, task key, step, working, waiting or finished, time | The running core replaces its own row by generation and revision. |
| One account's limits | Program, chosen alias, window, remaining percentage, reset, reading time and freshness | The account owner replaces its own reading. Unknown stays unknown. |
| Installed skills | Program, skill name and reviewed short description | Hold new or changed skills out of the list until their owner approves the exact display text. The installing core replaces its own list. No skill body or path. |
| Launch journal | Selected project launches and their outcomes | Piece 6. Separate switch. |

Work, limits and skills start on for the team after the person confirms
the preview. They can switch off one account or one recipient. A project
can disable a category for everyone. Turning it back on requires fresh
local publication. Show “Away” and the reading time on a stale view.
Use these figures for display only. A subscription window can reflect
other work. Label it as an account total. Never send the other projects'
names, rows, task counts or account history.

### 6. One launch journal (not built)

ADE-231 follows native pick and per-task usage. Start journal sharing
off until the person explicitly enables it for this project. Join a local
decision to the actual generation, task and usage evidence. Show refused
picks separately and count only actual starts as launches. Each person
can see their own record with sharing off.

Publish who, machine alias, project, task, seat, program, account alias,
model, effort, reason code, start and finish, measured tokens, outcome
and review reference. Use an explicit shareable alias per account. Hiding
an account withdraws all its journal rows, including past launches. Drop
their cached rows on receipt and send a filtered snapshot on catch-up.
No raw picker candidates, free-form reasons or other-project totals.

Key each row by member, installation and launch ID. Append one outcome
per source event ID. A later usage correction supersedes the earlier total
by revision. Count the latest total once. An unknown total stays unknown.
Show partial coverage on Agents, Models and Overview. A missing member
cannot contribute a zero. Never use the combined view for local admission.

### 7. Pass work and PM control (not built)

A remote dispatch is an offer. A person or their agent can send a shared
task to an authorized seat. The target sees who asked, the task, role,
proposed action and any cost. Accepting the work and authorizing a paid
turn are separate acts. A declined or expired offer leaves the assignment
with its current holder. A replacement receives shared task facts only.

Before the first remote-requested turn, the account holder sets the share
of their own limits this project may use. Store one whole percentage from
0 to 100 per member and shared project on that member's core. Only that
person can change it. Show these words beside the share.

| English | Russian |
| --- | --- |
| Your own work in this project counts too. | Ваша собственная работа в этом проекте тоже считается. |

Reuse the project attribution in [Accounts](accounts.md#44-ceilings-and-project-shares-ade-75)
and [Account plan](account-plan.md#share-calculation-and-eligibility).
Count all use of the bound local project in each account's applicable
windows, including the member's own work. Only team-origin work is held
by this share. The local account and plan checks still apply to all work.

The member's core enforces a separate team-share gate in every plan mode,
including legacy, managed primary (All accounts included) and overflow.
Under local admission, check it before every remote-requested start, wake
or resume. Unset, zero, reached, unknown or stale evidence blocks further
turns. A non-subscription account or an unmeasurable program takes no
remote work. The gate holds with limits hidden and with permission to spend.

Recheck on new usage, limit readings, share edits and turn completion.
At the share, pause or stop team-origin work at the existing safe boundary.
Give it no further turn, including to read a command result. It cannot
move to another account to continue. Show the reason and reset time when
known. Concurrent turns already under way can go over the share.

A member's PM can take over planning and hand it back. The team names
a successor in advance. A local person requests activation when the PM
goes offline or reaches a limit. The current board writer must be online
to commit the delegation with its scope, PM term and last confirmed task
sequence. If the creator is the writer and is away, planning waits.
Each work offer carries the PM term. A new term invalidates pending offers
from older terms. Check the term with the current writer before committing
an assignment. Reject a stale term.

For ordinary handback, the acting PM durably freezes offers and the writer
commits the last accepted action and new PM term before the returning PM
can dispatch. If the acting PM is also the writer, freeze and commit the
action and term in one transaction. Retry with the same operation ID
after a lost reply. The acting PM stays frozen.

If the acting PM left, was removed or lost their installation, the creator
can explicitly take PM duty back without waiting for a freeze. Advance the
epoch and PM term, void the old delegation and refuse its offers. If the
same member held both duties, recover them in the same epoch change.
The creator settles disputed choices.

Board writing and PM duty are separate. For writer handoff the old writer
freezes writes, sends the final snapshot and records the successor and
next writer term durably before issuing the grant. The successor
confirms only after applying that snapshot and grant. Retry the same transfer after
a lost reply. A disconnected former writer stays frozen. If the writer
disappears before transfer, accept drafts and keep chat working. Confirmed
writes wait for the writer to return or the explicit creator recovery in
piece 2. A missed heartbeat starts no election.

## The local person's yes (not built)

The remote principal is a participant in one project. Its grants permit
typed requests for board actions, mail or work offers. A remote agent
also needs its own seat's grant. Neither can act as the local owner,
role, CLI or paired phone. No terminal input, process control, account
changes, local file access, worktree setup, approval or merge by proxy.

**Hold the request on the receiving core before ordinary dispatch or mail.**
Put it in a separate inbox. Do not insert a live mailbox notice, enqueue
a resume, publish an agent wake or expose the body through agent polling.
This matters even for a running agent. A letter can start another turn.

The local person chooses whether to deliver or start. For a paid turn,
show the originating person, seat, task, exact action, local account,
provider, model, payer, any extra cost and the scope of the answer.
Open with focus on Cancel. Enter spends nothing. A yes covers one action
only. No standing consent from joining, a plan, past approval, an agent,
a shared switch or the creator. An unknown payer blocks the remote action.

Check the answer again under the local admission lock. Bind it to the
request ID, membership epoch, task version, role generation, plan revision,
account, current sign-in proof and payment terms. Recheck before delivery,
wake, spawn and resume. A change requires a fresh answer. Consume once
with the admission receipt. A retry after uncertain delivery shows the
receipt or asks the person to reconcile. Never send the action twice.

Persist the remote origin on work begun by a remote request, including
queued dispatch, a running generation and an approved mail turn. Only
explicit local takeover of that work clears it. Until then, the core
starts no further turn on its own. A permitted further turn needs a
fresh local yes for that action and its current terms. Reassignment
preserves remote origin.

Keep the ordinary safeguards in force.

- [Accounts](accounts.md) §§3.1, 3.4, 4.4 and 5.3 select and verify the
  local payer. The named account rule and automatic-start checks at
  lines 629-633 still apply. A remote name never picks an account.
- [Account plan](account-plan.md) lines 41-47 rechecks eligibility and
  recovery before spawn.
- [Tasks](tasks.md) lines 186-196 and [control](control.md) line 480
  recheck the original caller and terms for queued dispatch. Preserve
  the remote origin through the queue and any wake. Never replay as owner.
- In the core, check before `tasks/chain.rs:155` and
  `tasks/dispatch_queue.rs:39,309`. Preserve the origin in the durable
  queue at `store/tasks/dispatch_queue.rs:47-53,78,151`. Carry the gate to
  `pty/lifecycle/roles.rs:2096,3441,3645,5559` and
  `pty/lifecycle/roles_approval.rs:127,264`. Include relaunch and
  handover at `pty/lifecycle/handovers.rs:438,686,930`.
- For wakes check consent, payer and share in `pty/managed.rs`,
  `pty/mail_wake.rs`, `tasks/wait.rs`, `pty/open_wait.rs` and
  `pty/prompt_context.rs`. Keep synced decisions out of the live-mail
  path in `store/owner_pages.rs`.
- Apply the remote-origin hold to limit moves and failback in
  `pty/lifecycle/gates.rs` and `pty/lifecycle/moves.rs`, reset and
  `go_on` in `pty/standing.rs` and `pty/managed.rs`, and recovery and
  window restore in `pty/lifecycle/roles/recovery.rs` and
  `pty/lifecycle/roles/window_close.rs`. Include the queue and recovery
  callers in `pty/lifecycle/queued_dispatch.rs`, `supervisor/duty.rs` and
  `supervisor/continuation.rs`. Preserve the mark on reassignment
  in `tasks/dispatch_queue.rs`.

If a client can pick up a pending message by itself, keep the message
outside that client's reach until approval. A client's own continuation
of an already authorized local command remains local. A remote event
must never supply new input to it. A leave, recall or revoked grant
cancels pending work. A started process stays with the local person.

## What leaves the machine (not built)

Construct a new outgoing record from allowed fields. Never serialize a
local task, mail row, account, pick receipt or handover pack wholesale.
Check project, active grant, item, recipient and current switch on the
sending side before enqueue, snapshot, retry, replay and delivery.
Recheck under the same lock that changes the switch. Queue references
instead of private payloads. Cancel stale pages and queued sends when
a switch changes. Send a withdrawal with only the prior public ID.
Skip replay of any withdrawn content, including earlier versions. Give
a behind peer a fresh filtered snapshot. Discard withdrawn cached rows
on receipt. An offline recipient retains the last copy until then.
Re-enabling sends a fresh previewed view.

Never send private keys, session or pairing secrets, sign-ins, account
folders, environment values, paths outside the project, prompts,
transcripts, terminal output, attachments, private notes or other projects.
Use project-relative references only where a later card expressly allows
them. The All tasks choice authorizes the task title field and its future
edits. The Share screen says this before confirmation and lets the person
keep a card private. Both scopes refuse known private references. This
check cannot recognize arbitrary secrets a person types into a title.
Other free text, including task bodies, owner quotes, skill descriptions
and agent letters, requires an explicit shared draft and local review of
the exact text. No automatic export of free-form agent text.

## Ready components and relay (not built)

Versions and licences checked on 28 December 2026 against the published
crate manifests and READMEs. [deny.toml](../../deny.toml) lines 9-15
allow MIT and Apache-2.0. These are direct licence checks. Resolve the
whole dependency tree and check notices at implementation.

| Published crate | What it gives | Decision |
| --- | --- | --- |
| [iroh 1.6.0](https://docs.rs/crate/iroh/1.6.0/source/Cargo.toml) and [iroh-relay 1.6.0](https://docs.rs/crate/iroh-relay/1.6.0/source/Cargo.toml) | MIT OR Apache-2.0. Authenticated QUIC streams and forwarding between endpoint IDs. | Use the existing core pin and own relay. No new sync dependency. |
| [iroh-docs 0.101.0](https://docs.rs/crate/iroh-docs/0.101.0/source/README.md) | MIT/Apache-2.0. Signed namespace entries, authors, content hashes and range reconciliation. | Useful for many replicas. A namespace grant cannot express a local payer's yes or a per-person view. A whole replica can retain withdrawn data. Skip it. |
| [iroh-gossip 0.103.0](https://docs.rs/crate/iroh-gossip/0.103.0/source/README.md) | MIT/Apache-2.0. Topic subscriptions and broadcast trees. | A topic peer is no proof of project membership. A broadcast cannot substitute for a durable receipt or a private recipient list. Skip it. |
| [iroh-blobs 0.105.0](https://docs.rs/crate/iroh-blobs/0.105.0/source/README.md) | MIT OR Apache-2.0. Content-addressed transfers. | No files in the first piece. Revisit for explicitly shared attachments only. |

The [registry](https://index.crates.io/ir/oh/iroh) also lists 1.7.0.
Use the project's [current pin](../../crates/ade-core/Cargo.toml) at
lines 54 and 101. Check the selected release again before coding.
The existing store, a list revision and one receipt per operation cover
catch-up. The team board already supplies the later event order.

Use `Minimal`, `tls-ring`, a custom relay map and
[`clear_ip_transports()`](https://docs.rs/crate/iroh/1.6.0/source/src/endpoint.rs)
in the sharing endpoint. The pinned source at lines 509-516 and
2656-2714 shows how to keep relay traffic only. A custom map alone
still allows direct paths. No public relay, public discovery, UPnP,
incoming port or direct address exchange. The relay sees endpoint IDs,
network addresses, traffic pairs, timing and sizes for routing. It
forwards encrypted bytes. No project ID, title, roster, mail or account
fields in routing requests. Keep content out of relay and proxy logs.
See [iroh relays](https://docs.iroh.computer/concepts/relays).

Start with the existing own relay. Card B adds a separate account service
behind HTTPS. A deployment controller distributes relay addresses and checks
health. It handles no project traffic. Cache the relay list locally.
A peer advertises its current relay. On failure try the next configured
relay and refresh the address. Prove cross-relay reachability and failover
with local fixtures before claiming multi-server support. Check the
Cloudflare route with the selected relay protocol. A TLS-terminating
proxy can break relay authentication. Keep the account and relay routes
separate. No new deployment or purchase follows from this contract.

## Ordinary failures and guards (not built)

| Event in daily use | Guard |
| --- | --- |
| People paste a link into the wrong chat or tap twice. | One-use code, expiry, inviter confirmation with the shown name and a durable receipt. |
| A laptop gets replaced. | Match the authenticated endpoint. Require a new invitation for a new installation. |
| In piece 1b someone signs up with another person's email by mistake. | Verify through the mailbox before inviting. Use HTTPS and a salted password hash on the account service. |
| Laptop sleep interrupts a list or the reply gets lost. | Commit the complete revision once. Resume from the last receipt. |
| A role retries after an account switch or the PM changes. | Recheck grants, epoch, generation and payer before acting. |
| Two agents use one member's account or the member lowers their share during a turn. | Check the same project share at admission and on local usage or settings changes. Hold further turns at the safe boundary when the share is reached. |
| A person turns off sharing during a reconnect. | Rebuild the outgoing view under the current policy. Discard stale queued pages. |
| A private card gets edited, moved or restored. | Keep the exclusion by task ID in both scopes. Drop stale queued copies. In Selected tasks hold title edits for review. |
| A link opens in a browser or a support log captures a request. | Keep codes out of requests and logs. Use paste into the app as the fallback. |
| A phone is paired while a project invite is open. | Separate endpoint, protocol and credentials. No reuse of owner access. |

## Platforms and nearby proposals (not built)

All three systems use the same protocol, task keys and invitation states.
Keep local store and key permissions under [platform](platform.md) §§2.3,
4.6. Paste works without a browser or URL handler. Register opening
links only where the installer can route them without recording the code.

- Linux uses the local Unix socket and WebKitGTK. Check Wayland clipboard
  denial and app activation from a desktop launcher. A denied copy leaves
  the invitation visible for manual selection.
- macOS uses the local Unix socket and WKWebView. Check app activation
  with the window closed and the core still running. Keep keys private
  across app updates.
- Windows uses the owner-only named pipe, local app data and WebView2.
  Check a second launch reaches the existing core. Keep invite codes out
  of command lines. No roaming cache. Use paste if the handler cannot
  keep the code private.

The five open proposals affect local actions as follows.

| Proposal | Shared project rule |
| --- | --- |
| [#73](https://github.com/ade-hq/ade/issues/73) | Copy ignored files and run setup locally after the person's consent. A remote task cannot select the command or copy a local environment file. Keep the role waiting through preparation and report only a reviewed status. |
| [#74](https://github.com/ade-hq/ade/issues/74) | A dropped or phone image belongs to its local worktree. Do not forward its path or bytes with a letter. |
| [#75](https://github.com/ade-hq/ade/issues/75) | Allocate ports per local worktree. Two machines may use the same block. Keep Run and its environment local. Treat Windows reserved ports as busy. |
| [#76](https://github.com/ade-hq/ade/issues/76) | The person chooses the local sandbox. Linux uses Bubblewrap. The proposed macOS Seatbelt option defaults off. Windows lacks this option. Never lower isolation for a remote request. |
| [#77](https://github.com/ade-hq/ade/issues/77) | Use the shared sheet, reduced motion and disabled states. Keep the last list visible during refresh. Clear revoked data immediately. Check search and sorting with 500 and 2,000 cards. |

## Dependencies (not built)

- ADE-774 can build local chat independently. Shared threads depend on
  pieces 1 and 3. ADE-781 depends on the chat bridge and explicit group
  consent. Neither blocks joining.
- ADE-775 can import locally first. For a shared board, the writer maps
  provider issue IDs to task UUIDs once. The external provider owns its
  fields. Two-way writes need a separate grant and the acting member's
  own account. An imported issue cannot dispatch an agent.
- ADE-231 depends on piece 5, native pick history and task usage. The
  first piece needs none of them.
- ADE-229 can show news and hand it to local agents independently.
  “Hand to an agent” for another member needs piece 3 for mail or
  pieces 2 and 7 for a task offer. The sender chooses a project and
  seat, previews the item and uses the same local consent boundary.

## Implementation cards (not built)

Recheck branch ownership and assign the next schema number at filing.
Each card names its own protected cases.
Run checks on hosted CI. Use a local relay fixture there. Never depend on
a live account or public relay for a case.

Paths below are relative to `crates/ade-core/src` and `ui/src`.
New files are proposed. Each card adds its own cases beside the module
and the appropriate wire examples under `contracts/core-ipc/` when it
introduces local IPC. A, C for links, D, E and F deliver the first trial.
B follows the trial as piece 1b. Each card includes its own wiring in the
relevant module and case permissions in its brief.

| Card | Files | Acceptance cases |
| --- | --- | --- |
| A. Relay trial | `remote/mod.rs`, new `shared/transport.rs` | Two endpoints, wrong ALPN, no direct path, reconnect, two relays, proxy compatibility and measured connection load. Use fixtures. |
| B. Account directory and login invitations (1b) | New `crates/ade-directory/src/lib.rs`, `shared/directory.rs`, `shared/invite.rs`, `shared/Invite.tsx`, workspace manifests | Verified email for the inviter, address by login, choose among installations, endpoint binding, duplicate names, targeted delivery, expiry and account-free link acceptance. |
| C. Link invitations | `shared/invite.rs`, `store/shared.rs`, `store/database.rs`, `ipc/dispatch.rs` | Create and paste a link from signed-out installs. Confirm the shown name. Refuse a second pending accept and an unconfigured or malformed relay hint before dialing. Check decline, cancel, offline retry and lost receipt. |
| D. Task view | `shared/board.rs`, `store/tasks/journal.rs`, `store/tasks.rs`, `wire/projects.rs` | All mode adds cards and sends title edits. Selected mode holds changed titles. A private card stays private in both modes. Check one failing card beside a publishable card, missing parents, archive, empty board, interrupted snapshot and restart. |
| E. Projects UI | `App.tsx`, `navigation.ts`, `components/ProjectsRail.tsx`, `components/ProjectPage.tsx`, new `shared/Invite.tsx`, `shared/ProjectView.tsx`, `i18n/en.ts`, `i18n/ru.ts` | Link flow, scope choice and private card, separate shared route, guest with zero local projects, namesake checkout, single agent, offline list and Refresh/Retry. Capture 390, 1024, 1200 and 1440 before and after actions. |
| F. Two-person trial | `shared/membership.rs`, `store/shared.rs`, new `ui/e2e/shared-projects.spec.ts` | Two independent stores without identity service. Withdraw a card during transfer. Check real-core leave online and offline, grant retry after removal, stale replay, rejoin and paired phone isolation. |
| G. Members and seats | `shared/membership.rs`, `store/entities.rs`, `team/Roster.tsx` | Three people, guest rights, duplicate PM names, new installation and revoked role. |
| H. Team board | `shared/board.rs`, `tasks/record.rs`, `store/tasks/journal.rs`, `team/TaskBoard.tsx` | Same-field race, independent edits, stale anchor, key allocation, repeated comment, withdrawn card during replay and compacted history. |
| I. Letters and chat | `shared/mail.rs`, `tasks/mail.rs`, `store/tasks/mail.rs`, new `team/Chat.tsx` | Offline receipt, duplicate, removed destination, private mail, project and task threads. |
| J. Decisions | `shared/decisions.rs`, `store/owner_pages.rs`, `team/OwnerPages.tsx` | New round, competing verdicts, creator's dispute resolution, private attachment and no wake on sync. |
| K. Sharing controls | `shared/policy.rs`, `usage/limits.rs`, `usage/LimitsView.tsx`, `team/Roster.tsx` | Per-account and recipient switches, new member, retry after withdrawal, new and changed skills held for review and stale limits. |
| L. Journal | `shared/launches.rs`, `store/pick.rs`, `store/usage.rs`, `usage/ModelsView.tsx` | Refusal, launch, retry, correction, unknown usage, hidden account withdraws past rows on reconnect and partial totals. |
| M. Work offers and local share | `shared/offers.rs`, `store/shared.rs`, `accounts/gate.rs`, all turn and queue paths under [the local person's yes](#the-local-persons-yes-not-built), `accounts/AccountPlanEditor.tsx`, `waiting/WaitingOverview.tsx` | Local-only setting. Check every plan mode, unmeasured and non-subscription accounts, stale evidence, own work counting, concurrent turns, and no turn or account move at the share. Check every automatic turn path before and after local takeover, reassignment, stale payer, Cancel focus, Enter, withdrawal and duplicate receipt. |
| N. PM handoff | `shared/control.rs`, `shared/board.rs`, `store/shared.rs`, `team/Roster.tsx` | A returning writer and a third member apply the recovery snapshot and keep eligible post-base rows and edits as drafts. A base card was made private after the base. Both drop its cached row and later edits, show a note without its text and cannot resubmit it from drafts. Check PM recovery after departure, removal or loss, including a holder of both duties. Check takeover with writer away, stale offers and ordinary handback with a lost reply, including when the acting PM is the writer. |

## Business questions for the owner (not built)

1. May both people try a link before the inviter verifies an email?
   Recommend a link alone for the two-person trial. With no answer, the
   verified-email rule stays in force and piece 1a waits.
2. Which task scope should Share suggest? Recommend All tasks so both
   people see the board as it changes. With no answer, suggest All tasks
   and require the inviter to confirm it. Offer Selected tasks and let the
   inviter keep any card private in either scope.
3. Should a guest be able to edit tasks at the first trial? Recommend a
   read-only guest until both people have tried sharing. With no answer,
   ship that view first and add editing by grant in piece 2.
4. Should a member see earlier launches when joining? Recommend only
   launches since joining. With no answer, start at admission and let
   the author publish earlier rows explicitly.
5. Should a guest keep a readable project after leaving? Recommend removing
   the shared copy. With no answer, remove it on leave or receipt of removal
   and preserve each person's own local work.
6. Should a member's own work in the project count toward their team share?
   Recommend counting all use of the bound project. With no answer, count
   it all and stop only team-origin work at the share.
