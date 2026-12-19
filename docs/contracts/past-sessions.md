# Continue a past session

## Discovery

The owner or paired phone asks `terminal.list` for `project_id` and
`past_sessions: { client, role_key? }`. The optional result `past_sessions`
contains `sessions` and a nullable `plan_account_id`. Ordinary lists do no
history scan. The plan hint uses the project's new-start picker for that role
(default key `agent`), without refreshing readings. A different client or
no pick means null. Without a managed plan the ordinary account order applies.

Return at most 20 rows for the requested client, newest file modification
first, across live accounts and the client default. An adopted default appears
once. Shared history is one conversation per id. Prefer a known ADE binding
for its account when available. A row has

- `client`, `session_id`, `account_id` (null for an unregistered default),
  `worktree_id` (null for the main checkout),
- `title` (at most 120 characters of the first owner prompt's first line,
  empty if unavailable), `last_activity` (UTC), `live` (an ADE terminal
  holds or reports the id), and `can_move_to_plan` (history is portable to
  the distinct proposed account, subject to launch checks).

Check the recorded cwd against the project's main checkout and current
worktrees. A folder slug alone can collide. Claude Code uses
`projects/<encoded-cwd>/<uuid>.jsonl` with non-alphanumerics including the
Windows drive colon and separators replaced by hyphens. Codex identifies
a rollout under `sessions` by its first `session_meta`. Qwen Code uses
`projects/<project>/chats/<uuid>.jsonl` in the effective runtime. Ignore
unreadable and malformed records. Read bounded prefixes and never return
transcript paths, tool data, later turns or environment details in these rows.

## Start

Pass `resume_past: { client, session_id, account_id }` from a row. Omission
keeps a fresh start. The core checks the selection again and uses the recorded
checkout. A stale, live or leased session cannot start. Discovery supplies
an expected id only. The adapter still verifies the launched generation by
[adapters section 5.2](adapters.md#52-binding-and-in-generation-transitions-per-agent-cli).

- `agent.start` accepts the selector for the same client, separately from
  live tab adoption, task dispatch and cwd selection. The outer `account_id`
  selects a different target explicitly. No saved first prompt is replayed.
- `terminal.create` accepts the selector with a project or worktree cwd.
  Omit shell, environment and account bindings. Optional `target_account_id`
  selects the target. Core supplies the program and resume arguments. In
  single-agent mode this starts the project's `agent` role, with the same
  tab, binding and running-role checks as `agent.start`. In team mode this
  opens a plain agent terminal.

Both paths are owner/phone only. Omit the target to stay in the source home
even when the plan recommends another. No history moves in that case.
An explicit change uses [accounts section 5.5](accounts.md#55-history-per-client-what-a-move-carries-and-the-sharing-research).
Claude Code copies one file and verifies the copy before launch. Codex and
Qwen require shared history on both ends. The form offers no move from a
plain Codex or Qwen home and explains that the session can continue only
on the account that holds its history. A failed start never deletes history.
