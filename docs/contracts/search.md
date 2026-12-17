# Search across projects

The command palette finds projects, agents, tasks and mail of every project with one read, `search.query`. Its schema is `contracts/core-ipc/search.schema.json`; the core's code is `crates/ade-core/src/search/` and `crates/ade-core/src/store/search.rs`.

## The read

`search.query` is a protocol 1 operation with no feature of its own. A core that predates it answers `unknown_op`, and the palette then says that this version of adehq does not search tasks and mail. The owner and a paired phone may call it. Agents and CLI sessions have no grant for it.

Arguments:

- `text`: 1 to 120 characters with at least one that is not a space. The core trims it and splits it into words.
- `kinds`: some of `project`, `role`, `task` and `mail`. Without it the core searches every kind.
- `project_id`: one live project. An unknown or removed project is `not_found`.
- `limit`: hits per kind, 1 to 20, 8 by default.

The result has `hits`, `truncated` (the kinds that had more hits than `limit`) and `skipped`. A hit carries `kind`, `project_id`, `id`, `title`, `detail`, `state`, `task_id`, `task_key`, `role_id`, `matched` (`key`, `title` or `body`) and `at`:

| Kind      | `title`                                      | `detail`                                                                  | `state`                        | `at`        |
| --------- | -------------------------------------------- | ------------------------------------------------------------------------- | ------------------------------ | ----------- |
| `project` | name                                         | path                                                                      | project state                  | last change |
| `role`    | title                                        | key                                                                       | role state                     | last change |
| `task`    | title                                        | key                                                                       | `open`, `closed` or `archived` | last change |
| `mail`    | first line with text, at most 160 characters | title of the role that sent it, null for the owner, a session or the core | message kind                   | sent        |

`task_id` and `task_key` name the task a message belongs to, and `role_id` the role that sent it or, for the owner's and the core's messages, the role it went to. All three are null for the other kinds.

## Who sees what

A kind is searched only where the connection may call its list read: `project.list` for projects, `role.list` for roles, `task.list` for tasks and `mail.list` for mail. Roles need the `agents` feature, tasks and mail need `tasks`. A kind out of reach is listed in `skipped` with the reason `feature` (not negotiated) or `grant` (not granted), and gives no hits. Mail comes only from team projects, since `mail.list` refuses a single-agent project. Removed projects and removed roles are never searched.

## Matching and order

The core folds the query and the stored text alike: Unicode compatibility form (NFKC), lower case, and ё as е. «ЛОТОС», «Лотос» and «лотос» find each other, and full-width «ＬＯＴ» finds «LOT». SQLite's own `lower()` and `LIKE` fold ASCII only, so the core folds in Rust while it reads the rows. Bodies (a task's description, a message's text) are matched on their first 4 KiB.

Within a kind, hits come in this order:

1. The key equals the query (a task key such as «LOT-41», a role or project key).
2. The title starts with the query.
3. Every word of the query is in the title.
4. The key starts with the query, or every word is in the title and body together.

Ties go to open tasks before closed and archived ones, then to the newest. Kinds come in the order project, role, task, mail; the palette groups them itself.

## Cost

The read runs on a blocking thread and holds the store while it scans. `crates/ade-core/tests/search.rs` measures it on hosted CI against 50 projects, 20 000 tasks and 100 000 messages and writes the times to the test log. Its bound, 30 s per read, only catches a large regression.
