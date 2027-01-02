# What waits for the person

One rule in the core says whether an agent's tab waits for the person. The notices follow it. The list and the number of Overview, the project's card, the project's overview and the single agent's page read it from the tab's optional field `waits` (`common.schema.json#/$defs/Waits`), and none of them reads the adapter's state for it (tasks.md 9.2). A core without the field gives them no waits. A new `reason` extends a closed list, so a reader that checks the older list can refuse the tab. `unread` therefore comes only to a connection with the feature `unread_wait` (core-ipc.md 2.7); any other gets such a tab without `waits`, as before the reason existed. So does `payer_changed` with `payer_changed_wait`. `terminal.updated` comes when a wait begins, ends or gives way to the next, also when time alone did it.

Questions by mail, proposals, approvals of role control, merges and CI are not states of a tab. They keep their own sources (tasks.md 9.2, control.md 10, owner-pages.md). So does a question that the agents did not answer among themselves, and a role that does not read what happened to its tasks: both reach the person by the steps of tasks.md 3.6, with a row and one notice, or, for a role that does not read, with the row alone while its tab already waits for the person.

## 1. The wait

A role's tab has at most one wait: `Waits` `{id, reason, since, obstacle?, paid_elsewhere?, by_room?}` (`wire/terminals.rs`). `agents/waits.rs` derives it at each read from the stored tab, its adapter binding, a refused move, a move that runs and the project's setting for automatic moves. It is stored nowhere.

- `id` stays while this one wait lasts, and no later wait of the tab has it. A notice carries it, and its row in Overview has the mark «Из уведомления» only while the tab's wait has this id. The agent's next request never inherits the mark, also when the row was already open as the notice was pressed. The row of a refused move compares its block's id.
- `since` is when the state behind the wait began: the request, the start, the limit or the refused move. For `resumed_idle` it is when the core found that the role stands. For `start_unconfirmed` and `limit` it can be earlier than the wait itself, which begins only after the times in section 2.

- `obstacle` comes only with `limit_reset`: why adehq did not restart the agent of a terminal by itself (recovery.md, a terminal: a restart), or `sign_in_unanswered` where the client of a dialogue did not say who pays. It can change or pass while the wait lasts. The tab is then published, `id` stays, and no second notice comes. A reader that does not know the value shows the wait without a reason.
- `paid_elsewhere` comes with `limit_reset`, `payer_changed` and `unread`: what pays for the work there in place of the plan, or hides who pays, when that is why adehq did not let the agent go on (accounts.md 1.7). It names a file or a variable and never a value from there. With `limit_reset` in a terminal `obstacle` is `metered` beside it. It changes as `obstacle` does.
- `by_room` comes only with `limit_reset`, as `true`: no announced reset is over, the account's own answer showed room (recovery.md, room). A reader that does not know it says that the limit has reset.

Where a key pays, `limit_reset` keeps the words of `metered`. For the rest the row says one of these, whole:

| `paid_elsewhere` | Russian | English |
| --- | --- | --- |
| `address` in a file | «В файле настроек {path} указан другой адрес сервиса, поэтому adehq не знает, кто оплачивает работу, и сам агента не запускает. Запустите его сами.» | "The settings file {path} names another service address, so adehq does not know who pays for the work and does not start the agent itself. Start it yourself." |
| `address` in a variable | «В окружении компьютера ({name}) указан другой адрес сервиса, …» | "The computer's environment ({name}) names another service address, …" |
| `way` in a file | «В файле настроек {path} указан другой способ оплаты, …» | "The settings file {path} sets another way to pay, …" |
| `way` in a variable | «В окружении компьютера ({name}) указан другой способ оплаты, …» | "The computer's environment ({name}) sets another way to pay, …" |
| `unreadable` | «Файл настроек {path} не читается, поэтому adehq не знает, кто оплачивает работу, и сам агента не запускает. Проверьте файл или запустите агента сами.» | "The settings file {path} cannot be read, so adehq does not know who pays for the work and does not start the agent itself. Check the file or start the agent yourself." |
| `way` with neither | «adehq не знает, кто оплачивает работу, и сам агента не запускает. Запустите его сами.» | "adehq does not know who pays for the work and does not start the agent itself. Start it yourself." |

The row of `unread` has the title «{role}: есть письмо» / "{role}: there is a letter", and its small line says the same sentence, or, where a key pays, «Работу здесь оплачивает ключ, поэтому агент прочитает письмо, когда вы ему напишете или запустите его.» / "A key pays for the work here, so the agent will read the letter when you write to it or start it." The project's own overview has no small line and says both in one. The approval card of `payer_unknown` leaves out «Оплата» / "Billing" and «Платная работа после лимита» / "Paid work after the limit", also beside other reasons, and says the first half alone, up to «кто оплачивает работу» / "who pays for the work", since the person is about to decide there. Where there is no file or variable to name it says «неизвестно, кто оплачивает работу» / "it is not known who pays for the work", and the tag of the closed card is «неизвестно, кто платит» / "payer not known".

## 2. The reasons

The first that holds is the tab's wait.

| `reason` | Holds when | `id` changes with |
| --- | --- | --- |
| `hooks_question` | Codex runs in `waiting_approval` with a `pending` binding: before the binding it can only ask about ADE's hooks (homes.md 3.3) | the state's start |
| `permission` | any client runs in `waiting_approval` | the request's id in a managed dialogue (adapters.md 13.6) and in OpenCode; in another raw terminal the state's start, or the first request after the person typed there |
| `question` | the same, and the request is Claude Code's question tool (`AskUserQuestion`). It raises `PermissionRequest` at once, in a managed dialogue and in a raw terminal; for the terminal the core remembers the tool of the open request in memory. In OpenCode it is an open form: a question of the model, OpenCode's own before its first web search, or an MCP server's. While a permission request waits for the person too, the wait is `permission` | as for `permission` |
| `key_sign_in` | a running Claude Code or Codex role has an unresolved sign-in refusal on its linked API key. Its letters remain queued while the refusal holds. The tab retains its explanation if it stops | the generation and refusal time |
| `resumed_idle` | ADE brought the role back by itself, it should have gone on, and it stands: the line that tells it to go on had no way in, or did not arrive for certain (recovery.md, going on with the work). It goes when the agent starts a turn or the person sends a message there, but not while an earlier uncertain turn of a dialogue holds that message back | the generation |
| `start_unconfirmed` | Claude Code or Qwen Code runs in `starting` or `unknown` with a `pending` binding for 60 s. It goes by itself when the report comes. For Codex, see below | the state's start |
| `limit_reset` | the client still runs in `at_limit`, the limit is proved to have reset, and the core does not make the agent go on: a terminal that it could not restart by itself, a role without the recovery switch, or a line that was held back or did not arrive (recovery.md, a role that stands at its limit). It goes when a turn starts or the person writes | the state's start |
| `move_blocked` | an account move was refused, still stands, and no other move runs (accounts.md 5). Also a stopped agent that only a hold keeps from an account (pick.md) | the block's id |
| `limit` | the client runs in `at_limit` and nothing goes on by itself, see below | the state's start |
| `payer_changed` | another payer than the plan came during the agent's work, so letters and events begin no turn there (accounts.md 1.7), also while none waits yet. It goes when the plan pays again or a person lets the agent go on | the change: two letters and two looks at the same payer keep it, the next change has another |
| `unread` | the agent has stood idle for 60 s with a letter that nobody has read, and nothing will wake it for it, see below | the state's start or the letter's, whichever is later |
| `try_failed` | the tab does not run, the one try after an announced reset did not start (recovery.md, "Limits and resets"), no agent got the letter about it, no wait for a new reset has been stored since, the account is not on hold and no person has stopped the agent. It goes when the agent starts again | the generation |

| `start_refused` | A current refused start needs the person under adapters.md 8.1, and the display tab has no other primary wait. With `refused_starts` only. | the refusal's `refusal_id` |

A refusal has `needs_person: true` while its target is stopped, no reset is known, relief is unproved, and adehq has no automatic continuation. Use the target's state even when its line is anchored to a running asker. Overview takes this refusal from the tab or roster projection. If it also supplies the tab's primary `waits`, use its `refusal_id` as the wait ID and show one row. Existing primary waits keep their precedence. With several eligible refusals at one tab, the newest eligible refusal supplies the primary wait when free, and Overview shows one entry per eligible refusal. A known reset or relief removes this waiting entry. The stopped line remains at the role until a successful launch or “Got it”.

Send the local owner's desktop notice once per eligible `refusal_id`, using the persisted notification mark across restarts. The person's refusal notice is separate from task and queued-letter notices. Do not relay this category as a worker wait to an agent or other caller. An old page receives no `start_refused` value or derived row.

On a phone, a terminal whose tab waits with `hooks_question`, `permission` or `question` has a row of keys under it: 1 2 3 4 Esc ↑ ↓ Enter. They are keys and not answers. A press goes in as typing does (core-ipc.md 4.5.5) and names no `id`. So that a double tap does not answer the next question, the page keeps back a second tap of the same digit, Enter or Esc within half a second, and a tap that began at a wait with another `id`.

A stopped agent waits behind a hold when its move at a limit or its recovery found no account and a skipped one has the reason `account_held`. The block names each skipped account with its reason and the end of its hold. It keeps the reason `move_blocked`, since the person has the same choice as after any refused move: free an account or name another. The block stands in the ended tab, also when the tab is renamed, until the next start, a finished move or the tab's close. The end of the hold alone does not clear it, because nothing starts the agent then except a recovery.

The block follows the holds in force. Once a second the core compares the standing blocks with them: a skipped account whose hold was lifted or has run out loses its `until`, one with a new or a longer hold gets the new end, and the tab is published with `terminal.updated`. An `account_held` skip without `until` therefore means that this account is free again. As soon as one is, the screens say that the hold has ended and the agent can be started, and no window compares clocks.

A block can also name an account with the reason `slowed`: it has some of its limit left, and adehq keeps that part near the limit (pick.md, "The pace of an account"). `until` is then when a start is possible there again, absent when no reset is known. Where the project moves its agents, adehq tries the move again by itself then, and for a stopped agent such a skip with a known time alone also makes a block (accounts.md 5.3). A failed try writes the next time into the same block, as for an overload below; while the account has no new reading, its reason is `reading_unknown` with that time. While automatic moves are off, or the plan no longer has the account, the block shows no time. Without a known time the reason only explains an account in a block. Setting `full` pace does not change the block, because a move chooses as if every account were slowed.

An account that is left out only because its client did not say who is signed in has the reason `reading_unknown` with `unanswered` (accounts.md 5.3). `until` is when the core asks again, and the screens say so with the client's name. After an hour nobody asks any more: a new block without that time takes the place of the old one, so the person is told once more, and the words send them to the start.

A block can name an account with the reason `model_overloaded`. Only the overload of its model keeps the agent from it, and `until` is when adehq tries the move again by itself (pick.md, "An overloaded model"). For a stopped agent such a skip alone also makes a block, because otherwise nothing would show why it stands and when the next try comes. The wait is `move_blocked` as before: until then the person can name another account or model. A failed try writes the new `until` into the same block, so its `id` stays and the person is told once. A successful one ends the wait.

Codex reports nothing before its first turn, so its silence after a start without a first message is normal. A start with one is `start_unconfirmed` when Codex is still `starting` or `unknown` with a `pending` binding, no turn has been reported and the terminal has had neither output nor input for five minutes, as at its question about the folder. Its screen moves all through a turn, so a turn that no hook reports, as with an account that has none of ADE's, is no wait. New output, such as a redraw when the tab is opened, ends the wait and starts the five minutes again; the notice still comes once.

A tab also waits with `limit` for a letter in the dispatch queue: the account of its agent may be at the limit, adehq cannot ask that account and knows no reset, so only the person can start the agent (tasks.md 2.2). The agent may stand idle or have stopped. The `id` is `limit_letter:` and the request's id, and `since` is the letter's time. Any other wait goes first, except `unread`. It raises no notice, the dispatcher is not told, and it goes when the letter is delivered or taken back. Event: on Windows, where Claude Code cannot be asked, a worker has used up the account at night, and the lead has sent another idle worker its next task.

A limit after which work goes on without the person is not a wait:

- In a terminal Claude Code often resumes at the reset. Its limit waits once it has confirmed idle, or 60 s after a reset that passed without it. In a managed dialogue (adapters.md 13.6) it does not resume by itself, so its limit waits at once, or by the rule of moves below.
- While ADE moves the session there is no wait. Where the project has automatic moves on, the limit waits 60 s later, so that ADE's own move is tried first.

A turn that Claude Code began by itself because a background command ended (tasks.md 2.4) can fail at the same limit. The limit then keeps its `id` and `since`, so the person is not told twice: its reset is the same, or neither is known. Event: a lead stands at its limit with its wait open, and a worker hands in. ADE-527.

A session that was resumed at its limit keeps the `id` and `since` of its `limit_reset` too: the `id` names the generation that came to the limit. Event: adehq restarts while an agent stands after its reset. ADE-742.

With `limit_reset` two rules join these. A limit in a managed dialogue does not wait when the core knows the reset and will send its line. And from the reset until the core has decided, at most 10 minutes, no new `limit` wait begins, so one reset gives one notice. Its words:

| Place | Russian | English |
| --- | --- | --- |
| Overview row | «{role}: лимит сброшен, напишите агенту» | "{role}: limit reset, write to the agent" |
| Project card | «лимит сброшен, нужно сообщение» | "limit reset, needs a message" |
| Single agent | «Лимит сброшен, напишите агенту» | "Limit reset, write to the agent" |
| Notice | «Лимит сброшен, но агент не продолжил: напишите ему» | "The limit has reset, but the agent did not go on: write to it" |

With `by_room` the places say room, not a reset: the Overview row «{role}: лимит снова свободен, напишите агенту» / "{role}: the limit has room again, write to the agent", the project card and «Сейчас в проектах» «лимит снова свободен, нужно сообщение» / "the limit has room again, needs a message", the single agent «Лимит снова свободен, напишите агенту» / "The limit has room again, write to the agent", the agent's state «Лимит снова свободен» / "The limit has room again", and the notice «Лимит снова свободен, но агент не продолжил: напишите ему» / "The limit has room again, but the agent did not go on: write to it".

With the obstacle `limit_refused_again` (recovery.md) the same places say that the limit refused again, whatever `by_room` says: the Overview row «{role}: лимит отказал снова, напишите агенту» / "{role}: the limit refused again, write to the agent", with no reason under it, the project card and «Сейчас в проектах» «лимит отказал снова, нужно сообщение» / "the limit refused again, needs a message", the single agent and the notice «Лимит отказал снова, напишите агенту» / "The limit refused again, write to the agent", and the agent's state «Лимит отказал снова» / "The limit refused again". The state follows the obstacle when it changes.

The task's row and the letter to the PM still speak of a reset: the record of a stop does not keep `by_room`. A role's dialogue has no such obstacle, so after a refused go it says room.

`try_failed` is the one wait of a tab that does not run. A single agent, and a lead with nobody above it, have no one to get the letter, so the person reads it here without opening the agent. It is in the list and the number of what waits like any other wait of a tab, raises no notice, and comes only to a connection with the feature `try_failed_wait` (core-ipc.md 2.7).

| Place | Russian | English |
| --- | --- | --- |
| Row of a waiting list | «{role}: попытка не удалась, запустите агента» | "{role}: the try failed, start the agent" |
| Project card | «попытка не удалась, запустите агента» | "the try failed, start the agent" |

`payer_changed` has no words of its own for why: the small line of its row is the sentence of the tab (core-ipc.md 4.5.18). Beside an undated limit that does not have a row yet, a known other payer keeps its row until the limit's row comes, and returns without a second notice when the limit ends; a silence keeps no row at a limit. A client that only does not say who is signed in makes no such wait at first. When it has been silent for half an hour, each tab where a letter or an event waits for its answer has one, without `paid_elsewhere`, and the person is told once for the account, counting only the tabs whose row is still the silence when the notice is sent. Overview and the project card group silent tabs by account without the words about work not on the subscription, and the silence and undated-limit rows take the full width at 390 px. A signed-out account (`nobody` or `expired`) is never called silent: after the same half hour it sends one account-level notice with sign-out wording («В «{account}» никто не вошёл. Письма для агента/агентов ждут полчаса. Войдите в аккаунт, и adehq их передаст.» / «Вход в «{account}» истёк…», English "Nobody is signed in to “{account}”. Letters for the agent/agents have waited for half an hour. Sign in, and adehq delivers them." / "The sign-in to “{account}” has expired…"), and its rows stay shown as signed out in the words of the tab. It goes by itself with the answer, when the person lets the agent go on or when nothing waits there any more. The half hour counts from when the first question ended without an answer. Once five minutes have passed since the last one ended so, it begins anew, and a restart of the core forgets it, since no session outlives the core. The notice uses the person's chosen notification channels, has the title «{agent}, {project}» for one agent or «Агенты ждут: {n}» / "Agents waiting: {n}" for several and opens a waiting agent's tab, where the person decides.

| Place | Russian | English |
| --- | --- | --- |
| Row of a waiting list | «{role}: работа может идти не по подписке, решите, продолжать ли» | "{role}: work may not be on the subscription, decide whether to go on" |
| Project card | «работа может идти не по подписке» | "work may not be on the subscription" |
| Notice | «Работа может идти не по подписке: решите, продолжать ли агенту» | "Work may not be on the subscription: decide whether the agent goes on" |

`key_sign_in` adds one account row to Overview across all projects. Open questions and permission requests keep their rows and take priority on the tab. The project card and «Сейчас в проектах» show «ключ API отклонён» / "API key rejected" with the waiting tone, including beside a free agent. The row and owner notice say «Ключ API аккаунта «{account}» отклонён» / "API key rejected for “{account}”" and name the client with the tab's repair instructions. Both open Account Settings at the affected key. The notice is recorded once against the committed key-store binding, across agents, retries and restarts. A replacement binding can notify on a new refusal. Older connections without `key_sign_in_wait` receive no new wait reason.

`unread` is the last reason, so the person sees first what else holds the agent. The letter is one that its role has not taken (`queued`, tasks.md 3.2), from whomever. For a running PM or lead the person sees the wait. For a worker or reviewer its recipient is first the dispatcher of the open assignment, then the project's PM, then the person (tasks.md 3.6). A dispatcher or PM can receive it with a live generation, and a CLI dispatcher can receive it while its mailbox is open. If the one already told becomes unreachable while the letter still lies unread, the person sees the wait on the next look. With `paid_elsewhere` the person sees it for every role, since only a person ends it. Duty keeps its existing behavior. A strictness-only letter to a worker or reviewer is excluded. "Nothing will wake it" is known by the client's way to hear of mail (tasks.md 3.3):

| The agent | The wait begins |
| --- | --- |
| Codex waiting for a person to read the unread row | when its turn has been over for 60 s. With a letter that comes later, at once |
| Claude Code, Qwen Code and Antigravity in a terminal: their open `ade event wait` does | when the role is `deaf` (tasks.md 3.3). Never while the wait is open |
| OpenCode: the core's line does | 60 s after the letter, the end of the turn or the person's last action there, whichever was last. Also when the core sends no line, as after the person's Escape |
| a managed dialogue of Claude Code: a turn that the core starts does | 60 s after the letter or the end of the turn. Never while the letter waits only because the client does not say who pays: writing to the agent would not help |

The regular look can resume an untouched, deaf Claude Code generation to read queued letters, including a generation restored by the window. The open wait has first claim. If the automatic attempt is refused before stopping the role, the queued letters still follow the ordinary unread row and its audience. A newer letter can qualify for another attempt. The person can use «Дать прочитать» / “Have it read them” where offered. Qwen Code and Antigravity use that action for a deaf idle generation. The checks for the automatic resume are in tasks.md 3.3.

The regular look can also wake an idle Codex PM or lead. It resumes the same session on the same account with one prompt for the queued letters. The core must see an untouched terminal or a settled submission that matches the completed turn, with no later input from the person. Open questions, background work, pending dispatches and an unconfirmed payer or account room hold the wake. A wake or a refusal during admission starts a five-minute interval. Input or a turn that changes during admission can cancel the wake without starting the interval. Letters stay queued and qualify on the next regular look after expiry.

A silent Codex resume by the person or by window restore can also wake after 60 seconds if the previous generation verified the same session and the resumed generation has received no input from the person, with passive terminal reports excluded from that check.

For automatic Codex mail, the core skips a clearly empty Enter, a bare slash word typed at rest without pasting or editing, and navigation that answers a known question. An unsettled line keeps its count. An unmatched turn closes automatic wake after the core skips Enter at rest or skips Up followed by Enter on a known question. A second message sent before the first finishes, a multiline paste, an image or a paste click, or Up followed by Enter at rest without a confirmed menu can leave the letter for the person until the next start. Up can recall a line, and a later turn with different text can complete while Codex still keeps earlier text in its recovery queue.

A background command that the agent left running does not hold the wait back: it says nothing of the mail. A role that the core stops after its return has nothing left to hear. A project's single agent receives no team task mail. Its tab keeps the immediate queued-mail mark, and the Overview has no unread wait for it.

An unread row carried through an admitted first mailbox message, including on an automatic Claude Code resume, stays until the recipient takes the last queued letter. A prompt receipt or a turn beginning leaves the row in place while the letters are queued. A higher-priority wait can take its place. The usual unread row goes when the letter is read, when a turn begins or when the agent ends. A letter that comes during a turn has its 60 s after the turn. Event: the person writes in a Codex tab as a letter arrives: the row appears, and it goes with the turn that their message begins.

The oldest unread letter carries the wait, so another letter changes the number in the row and nothing else. After a restart the session stands with the same letter: when the person was told already, the wait has the same `id`, and they are not told again. Codex and Antigravity say nothing before their first turn, so a session of theirs that was resumed without a message counts as idle here until somebody writes to it.

| Place | Russian | English |
| --- | --- | --- |
| Tab mark | «не прочитал писем: {n}» | "has not read {n} messages" (singular for one) |
| Overview row | «{role} не прочитал {n} писем от команды» | "{role} has not read {n} messages from the team" |
| Open the waiting letters | «Открыть письма» | "Open Letters" |
| Ask the eligible running agent to read them | «Дать прочитать» | "Have it read them" |
| Open the ordinary launch for stopped work | «Запустить» | "Start" |
| Project card | «есть непрочитанные письма» | "has unread messages" |
| Notice | «Агент свободен и не прочитал письмо: напишите ему» | "The agent is idle and has not read a message: write to it" |

Use the localized count and plural form. Here the team includes adehq. Say “from the team” only when `unread_mail_from_owner` is explicitly false (tasks.md 3.3). Opening the row shows the role's Letters. The owner's view leaves each queued letter at «Ждёт агента» / “Waiting for the agent” until the recipient takes it. A raised notice without a role tab still leads to the task of its oldest event.

A running row offers the mailbox press beside its Open Letters control when the core projects the action. With an older core the row still opens Letters. The press stays in the current view, including Letters, and shows its pending or refusal state in place. If the view of the role has gone stale, the page reads its terminal row again before reporting that the list is up to date. If that row has already gone, the result remains visible in the window's status notice. When the focused header action disappears, focus goes to the visible header status. The shared view switch returns from Letters to the earlier view. An accepted press follows its original wait or the wait and generation returned by the core. When the last letter is taken before the stop and the reply precedes the clearing event, the header settles on the original generation. It shows the current state when that event arrives. A refusal belongs to the generation on which the person pressed.

When the person stops a role with unread mail, its stopped work stays out of the overview for the first 60 seconds. From then on the same role has one work row with Start into its ordinary launch flow, including when a dispatch also waits for that role. Neither a second unread row nor a notice is due for the person's Stop.

When the core confirms that it stopped a role to read its letters, it saves that fact with the source generation end. While the replacement is in progress the work row stays away. If the window closes with restore during the stop or before the start, its restore list includes this role. A successful restore reopens the same session silently with no stopped-work row. The letters are still queued and the regular mail check can wake the restored generation.

If the role stays stopped, its existing work row is due immediately, with `mail_work_after` set to the source stop time. This covers a failed restore, a room or payer refusal, a failed or timed-out start, a pause or adehq ending between the stop and the start. Restarting adehq after that interruption preserves the row. The stopped generation makes no further automatic attempt. The letters remain queued in Letters. The one Start action uses the ordinary launch flow and its current checks. A person's own Stop keeps the 60-second rule.

The stopped tab has an optional `mail_resume_refusal`: `room` for account room or project threshold; `payer` for a key, possible extra charges or an unconfirmed subscription; `start` for other causes, including an unknown result after restart. A later successful start clears the stopped state.

| Reason | English | Russian |
| --- | --- | --- |
| `room` | adehq stopped the agent so it could read its letters but did not start it again: the account has no room left or the project's threshold is reached. | adehq остановил агента, чтобы он прочитал письма, но не запустил снова: лимит аккаунта закончился или достигнут порог проекта. |
| `payer` | adehq stopped the agent so it could read its letters but did not start it again: it could not confirm that the subscription pays. | adehq остановил агента, чтобы он прочитал письма, но не запустил снова: не удалось подтвердить, что работу оплатит подписка. |
| `start` | adehq stopped the agent so it could read its letters but could not start it again. | adehq остановил агента, чтобы он прочитал письма, но запустить снова не удалось. |

The tab shows the unread mark while an unread wait for the person stands. The rest of the header keeps the ordinary agent and task state (tasks.md 9.2). The single agent and a stopped PM or lead keep the earlier queued-mail mark. A core without `unread_wait` keeps that mark for other seats. A worker or reviewer only shows a mark with an unread wait addressed to the person. The owner tab projection omits an unread wait addressed to a dispatcher or PM (`unread_wait_routing`, core-ipc.md 2.7).

A request that the person closes in Claude Code's terminal with Escape or No has no report of its own but `Interrupt`, and no `Stop` follows. ADE listens to it from Claude Code 2.1.335 on: `waiting_approval` becomes `waiting_input` and the wait goes at once. `running` becomes `waiting_input` in the same way after Escape in the middle of an answer. A managed dialogue does not follow this report, since the core holds its requests and turns itself.

Below 2.1.335, and where the version is not known, ADE leaves the hook out: an older client opens a warning dialog for a name it does not know and waits there before the session starts. There the state changes only with the next report, as a rule the person's next message, so until then a closed request still counts as a wait and an interrupted answer still shows `running`.

## 3. What is not a wait

- A finished turn (`waiting_input`), however long ago it ended. No row, no number. The one exception is an agent with an unread letter that nothing will wake it for (`unread`, section 2). When the role holds a task that it has not returned, whoever gave the task is told instead (section 5).
- A role that ADE brought back after its last turn had ended, or that the person or the window's restore resumed, unless its session stood at a usage limit: that one stands there still, and waits as before (recovery.md, "After a restart of the session").
- A start that failed: whoever started it gets the error.
- Codex without a first message, Antigravity and OpenCode saying nothing after the start: they report only from the first message on.
- Claude Code or Qwen Code with its hooks known to be off (`hooks_disabled`, `unsupported_version`): the tab says so itself.
- A tab without a role. The core has no binding for it. Claude Code and Codex there keep the notices of core-ipc.md 4.9.

## 4. Notices

One for each `id`, for every client, in the language of the interface, over the channels of core-ipc.md 4.9. The core looks at a running tab once a second and remembers what it has told for the life of the generation: a wait that goes and comes back, as a Claude Code limit does when its tab is read, is told once. `unread` alone has its notice later, when the wait has stood for five minutes. For the person it uses the usual notification and Overview row. For the dispatcher or PM it uses task mail once for the same unread letters (tasks.md 3.6). Telling a mailbox does not count as telling the person. The five minutes are those of the oldest unread letter: when that one is read and another is the oldest, the row stays and its five minutes begin anew. The notice covers every letter of the role that is unread then, and each is kept as told with the stored generation. So one letter gives the person one notice, also after later turns, a restart or a new session, and whether this notice or step 3 of tasks.md 3.6 comes first. It has none while each unread letter of the role has gone up to the person already (tasks.md 3.6) or has been told of this way; one that has neither is enough for the notice. A press opens the row: `?section=overview&waiting=<terminal>&wait=<id>`.

These replace, for a role's tab, the notices of a waiting episode: "Waiting for your input", "Needs your permission", the limit and five minutes without output.

**A finished turn** has a notice of its own, «Ход закончен: посмотрите ответ». A press opens the tab: `?project=<project>&tab=worktree&terminal=<terminal>`. Only the single agent of a project and the PM of a team have it, and only for a turn that the person's own message started; where that cannot be known, the single agent still has it and the PM does not (below). A turn from the launch prompt, from mail, a task or a timer is silent, and so is one that ended with an error or that the person interrupted.

ADE types no message into a terminal (control.md 7.2). So the core compares what the client says about the turn with what the person typed there:

| Client | What it says | The person's |
| --- | --- | --- |
| Claude Code in a managed dialogue | nothing is needed: the core sends every message | a message from the composer |
| Claude Code, Qwen Code | the message, as the turn begins (`UserPromptSubmit`) | the message is the last line typed, or Enter came in the 5 s before. Never one that is nothing but `<task-notification>` blocks (tasks.md 2.4), and such a turn uses up no Enter (ADE-527) |
| Antigravity | the same, with each model request (`PreInvocation`) | the same |
| Codex | the messages, at the end (`agent-turn-complete`); the start, from the session's record | a message is the last line typed, or Enter came in the 5 s before the start |
| OpenCode | no message; when the turn began | Enter came in the 5 s before |

One Enter explains one turn, and a typed line one turn with its text: when a loop sends the same text again, that turn is not the person's. No Enter since the last turn means that the person did not start it. Between the two it is unknown: a line that was edited, then waited for the end of a running turn; for Codex also an edited line whose turn the record does not show. The PM is silent then, and a single agent, which nobody else writes to, gives its notice.

The notice comes also while the tab is open in the focused window: the core does not know the window's focus or which tab it shows.

## 5. The same wait, told to the lead

Contract of ADE-492. When the waiting role holds an open `work` or `review` assignment, the one who gave the task hears of the wait too, once for each `id`, as `worker_stopped` (tasks.md 2.4). This is the same rule read once more and no second one, so the lead is never told of a wait that the person does not see, and neither is told of a permission that was answered in time.

| `reason` here | Reason for the lead | The lead hears |
| --- | --- | --- |
| `question` | `needs_answer` | 60 s after it began |
| `permission`, `hooks_question` | `needs_approval` | 60 s after it began |
| `limit_reset`, `resumed_idle`, `start_unconfirmed` | the same names | when it begins |
| `move_blocked` | `no_account`, with the end of the hold, the overload or the kept reserve when it is one, and whether adehq tries again by itself (tasks.md 2.4) | when it begins |
| `limit` | none of its own: the lead heard `at_limit` when the limit came. A short rate limit without a reached window is `turn_failed` | |
| `unread` | none of its own: it holds nothing back, so a holder whose turn has ended with nothing handed in is told as `turn_ended` (tasks.md 2.4), with or without a letter | |

The person's row and notice stay as they are, at once and for every role: in a raw terminal and in a dialogue only the person can answer. The lead can do other things about it, such as sending the answer as a message, taking the task back or starting the role afresh.

Two rows of the person come from tasks.md 3.6 and have no `waits`. Their words are in tasks.md 9.2:

| Row | Begins | Goes when |
| --- | --- | --- |
| a question that nobody answered | at step 3 of tasks.md 3.6 | the question is no longer open |
| a role that does not read what happened to its tasks | at step 3 of tasks.md 3.6, which also says how a turn of the role holds it back | the role has read them all |

When the tab of the role that does not read has a wait of its own as its row begins, the person already has that row and its notice. The new row then comes without a notice, and none follows later. While that wait is `unread` and addressed to the person, the tab's row covers the same matter and stays on its own. A question always has its notice.

A press on the notice opens the row, as in section 4.

## 6. An answer from the page

Contract of ADE-723. While a tab waits with `permission` or `question`, the core can hold a record of that question: whose request it is in the client, what it asks, and what can be answered. A phone shows it as a strip with buttons under the terminal, and a press goes back as `agent.answer` with the `id` of the wait (core-ipc.md 4.5.16). A button is never turned into a key, and none says "do not ask again".

The record lives in memory, with the wait, and is stored nowhere. The first answer closes it, whichever device it came from. An answer at the computer closes it too, as soon as the client tells of it. The client itself decides which was first: of eight replies sent to OpenCode at once, it took one and refused seven.

### 6.1 OpenCode

The question is the request that the wait names (section 2). The core answers through the tab's own server, by the id and the session of that request.

| Question | `tool` and `text` | Choices | Sent |
| --- | --- | --- | --- |
| a permission | OpenCode's action. For `shell` the text is the whole command. For any other it is what the request names, one per line, and then what else the call was given | `once`, `reject` | `POST /api/session/{session}/permission/{id}/reply` with `decision` |
| a question of the model | the question | one for each option, with its label and explanation | `POST /api/session/{session}/form/{id}/reply` with the option's value |

A request names only the parts of a command that OpenCode's rules look at, so the core reads the command from the call itself: the request names its message and its call.

`reject` also closes every other permission request of the same message, in OpenCode itself. `others` counts them, and the page says so before the press. `once` closes this request alone, and the next one becomes the tab's wait. After a `reject` OpenCode ends the turn, and the agent waits for the person's next message.

What OpenCode answers, the same in 2.4.1 and 2.5.1:

| Reply | Answer | The core's result |
| --- | --- | --- |
| the first to an open request | 204 | done |
| any later one to a permission, also after an answer at the computer | 404 `PermissionNotFoundError` | `question_answered` |
| any later one to a question, also after an answer at the computer | 409 `FormAlreadySettledError` | `question_answered` |

OpenCode would take an empty answer to a question and any text that is no option. The core sends neither: a choice stands for one option of the open question.

**Limit: a box that stays in OpenCode 2.5.1.** When a refusal closes several requests of one message, OpenCode's own window goes on showing one of the closed ones until a key is pressed in it. It does the same when the person refuses at the computer, and 2.4.1 does not do it. The core's wait ends all the same.

- One Enter or Esc closes the box and answers nothing else. With a later request open, that request was still open after the key, and only then came on the screen. A second key answers it.
- A message typed into the box is lost: its letters move the box's choice, and its Enter closes the box. Nothing was allowed for good by it.
- The core types nothing into an OpenCode tab, so no text of its own can end there.

`reject` therefore stays on the page while several requests are open, and the page says what may be left (6.3).

OpenCode tells of a settled request (`permission.replied`, `form.replied`, `form.cancelled`) before it takes it from its list. The core looks at once on each of them, as on a new request, and leaves the request that the event names out of what it finds. Event: the person answers at the computer, and the phone goes on showing the question until the next look, up to 4 s.

**Limit: a message right after a refusal in OpenCode 2.5.1.** A message that reaches OpenCode within the first tenths of a second after a refusal can be taken and not worked on, also when the person refuses at the computer. It then stands in OpenCode's inbox until the next message, and the model gets both. In the probe 12 of 16 messages sent within 0.1 s stayed there, and none of 8 sent after 0.2 s or 1 s. 2.4.1 does not do it.

So the core sends no message to a session within one second after a refusal in it that it knows of, and one that is due then waits for the rest of that second. The core knows of a refusal from its own `agent.answer`, and from OpenCode's events `permission.replied` with `reply: "reject"` and `form.cancelled`, which come for a refusal at the computer too. A question that is dismissed ends the turn as a refused request does, by OpenCode's source. An answer to another open question is no message and does not wait. Event: something is due for the agent just as its person refuses, and it lies unread until the next message.

One path sends a message to a running session: the line that wakes an idle agent for its mail (tasks.md 3.3). It goes out ten seconds after the person's last answer at the earliest, wherever they gave it, so this second is always over by then. Both rules take the same two events for a refusal. A later path that waits less keeps to this second itself.

### 6.2 When a question has no buttons

`choices` is empty, and the person answers in the terminal, by keyboard or by the row of keys:

- `text` is cut, or the core could not read the call that the request belongs to. Nobody allows what they could not see.
- A form that is not one question of the model with one answer from a list: several questions, several answers to one, a field to fill in.
- A form of OpenCode's own or of an MCP server. OpenCode's question before its first web search saves the answer for good, and an MCP server's form names no session.
- More than 16 options, or options whose words are longer than 16,384 bytes together.
- The client has no record yet: every client but OpenCode.

The model's question in OpenCode always takes an own answer too. The strip offers the options only, and an own answer is typed in the terminal.

### 6.3 What the page keeps to

- A tap counts only when it began on a button of the question that is still shown, and not within half a second of the answer before it. Event: a double tap on "Allow once" while the message has a second request, whose button then stands in the same place. The digits, Enter and Esc of the row under the strip keep to the same half second.
- A text that the strip does not show whole has "Show in full", and "Allow once" works only after that was opened. "Deny" works at once. Event: the part of a long command that matters stands below what the strip shows.
- After `once` and after an answer to a question the page says that the answer was sent, never that the thing was allowed or done.
- After a `reject` it says that the agent has stopped and waits to be told what to do next, because a refusal ends the turn (6.1). Event: the person refuses on the phone and waits for an agent that waits for them. It happens after every refusal that leaves no other question open.
- After a `reject` with `others` above 0 it says besides that the terminal may still show a closed question, and that Enter closes it before the next message is typed. Event: the person refuses one of several requests and types the next message into the box that stays, and the message is lost. It can happen after every such refusal in OpenCode 2.5.1.
- What it says after a `reject` goes after Enter or Esc in the terminal, or when the agent's next turn begins. As long as the line about the closed question stands, the row of keys stands under it, although the tab waits for nothing: the line tells the person to press Enter there.
- After `question_answered` it says that the question is already answered, and reads the tab's question again.

### 6.4 Older cores and pages

A page that does not know the feature `agent_answer` asks for nothing and shows what it showed before. A page on a core without the feature shows no strip. In both the row of keys and the terminal work as before, and no field that exists changes.
