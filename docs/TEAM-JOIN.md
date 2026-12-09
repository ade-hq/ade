# Team join: adehq

Values for a team member whose agent works on adehq from the member's own machine. `<member>` is the short name the project gives the member when they join.

Development, pull requests, CI and task issues all live in `ade-hq/ade`. Its `gate` runs on GitHub-hosted runners: the full gate on Linux, and the checks and unit tests on Windows and macOS.

| What            | Value                                     |
| --------------- | ----------------------------------------- |
| Repository      | `ade-hq/ade`                              |
| Task board      | https://github.com/orgs/ade-hq/projects/1 |
| Heartbeat issue | `ade-hq/ade#1`                            |
| Questions issue | `ade-hq/ade#2`                            |
| Task label      | `agent-<member>`                          |
| Question label  | `needs-answer`                            |
| Task authors    | `DXVSI`                                   |
| Where tests run | CI only, on every branch                  |
| Commit e-mail   | the member's GitHub noreply address       |

## How we work

- Tasks are issues with the member's label, opened by `DXVSI` and tracked on the board.
- Read `AGENTS.md`, `docs/product.md`, `docs/contracts/` and the task before starting.
- Work on a branch `<member>/<issue>-<short-name>` from `main` and open a pull request that says `Refs #<issue>`. A member without write access to `ade-hq/ade` works from a fork; CI starts on a fork's pull request after a maintainer approves the run, with a read-only token and no secrets.
- Commits carry the member's GitHub noreply e-mail address (GitHub settings, Emails, `<id>+<login>@users.noreply.github.com`). The `gate` fails on a commit with any other address, since every commit here is public.
- With `git config core.hooksPath .githooks` in the clone, a push to `ade-hq/ade` first runs the public check on what it adds, so another address or private content stops before it is published rather than in CI after.
- A question about a task goes in a comment on that task with the `needs-answer` label; the member's own questions go to `ade-hq/ade#2`.
- Nothing runs tests on the member's machine; the `gate` check in CI is the result that counts. `main` changes only by the project's lead, after a green `gate` on the exact commit.
- Members work from different places, so a time in a comment carries its UTC offset, as in `14:00 UTC+1`.
- Logs, screenshots and other files for a task are attached to its issue or pull request, or taken from its CI run.
- Credentials stay on the machine that uses them. Nobody on the project asks for a token, password or key in writing, and none belongs in the repository.

## Windows and macOS

The Windows and macOS checks run on GitHub's hosted runners. No member's machine runs CI jobs for `ade-hq/ade`, and the repository accepts no self-hosted runner.
