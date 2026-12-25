# Team join: adehq

Values for a team member whose agent works on adehq from the member's own machine. `<member>` is the short name the project gives the member when they join.

Development, pull requests, CI and task issues all live in `ade-hq/ade`. Its `gate` runs on GitHub-hosted runners: the full gate on Linux, and the checks and unit tests on Windows and macOS.

| What            | Value                                      |
| --------------- | ------------------------------------------ |
| Repository      | `ade-hq/ade`                               |
| Task board      | https://github.com/orgs/ade-hq/projects/1  |
| Heartbeat issue | `ade-hq/ade#1`                             |
| Questions issue | `ade-hq/ade#2`                             |
| Task label      | `agent-<member>`                           |
| Question label  | `needs-answer`                             |
| Task authors    | `DXVSI`, and the member in their own parts |
| Where tests run | CI only, on every branch                   |
| Commit e-mail   | the member's GitHub noreply address        |

## How we work

- Tasks are issues with the member's label, tracked on the board. `DXVSI` opens them. A member opens issues for their own parts too, and those count as tasks in the same way.
- A member's own parts are the ones assigned to them on the board, and their own proposals. There the member decides what is built and how, the words, the screens and the order, and starts without waiting for a go-ahead. The project's lead and others may give reasons and advice. A remark of taste does not hold a merge.
- Agree with the lead first, in a comment on the issue, when a change touches a shared contract or schema, a protected test, the CI, or files that another open branch changes. The lead answers the same day.
- Every task and pull request says what it does on Linux, macOS and Windows: works, needs its own part (which issue), or does not exist there and why. Think of all three before the code; what a member cannot test, the project's team takes.
- Some decisions stay with the project's owner: money, accounts and access, and a change of something the owner has decided. When new functions wait for a release, code and review may go on, and the merge waits.
- Read `AGENTS.md`, `docs/product.md`, `docs/contracts/` and the task before starting.
- Work on a branch `<member>/<issue>-<short-name>` from `main` and open a pull request that says `Refs #<issue>`. A member without write access to `ade-hq/ade` works from a fork; CI starts on a fork's pull request after a maintainer approves the run, with a read-only token and no secrets.
- Commits carry the member's GitHub noreply e-mail address (GitHub settings, Emails, `<id>+<login>@users.noreply.github.com`). The `gate` fails on a commit with any other address, since every commit here is public.
- With `git config core.hooksPath .githooks` in the clone, a push to `ade-hq/ade` first runs the public check on what it adds, so another address or private content stops before it is published rather than in CI after.
- A question about a task goes in a comment on that task with the `needs-answer` label; the member's own questions go to `ade-hq/ade#2`.
- Nothing runs tests on the member's machine; the `gate` check in CI is the result that counts. `main` changes only by the project's lead, after a review and a green `gate` on the exact commit. This is the same for everyone's work.
- Members work from different places, so a time in a comment carries its UTC offset, as in `14:00 UTC+1`.
- Logs, screenshots and other files for a task are attached to its issue or pull request, or taken from its CI run.
- Credentials stay on the machine that uses them. Nobody on the project asks for a token, password or key in writing, and none belongs in the repository.

## CI lanes

- A push to a work branch starts the Linux quick checks. When a successful full push gate already exists for that exact commit, the planning job reuses it and skips the duplicate jobs.
- A pull request runs the planning checks. The lead runs the gate that qualifies the commit for merge by pushing the exact head to `full/<branch>`.
- A `full/<branch>` push takes screenshots only when the work branch ends in `-design-concept` or `-research`, or the GitHub task or an open PR for that head has the `concept` label, and the diff contains only documentation or dedicated `ui/e2e/concept-*.spec.ts` and `ui/e2e/research-*.spec.ts` files. Add `-webkit` to the suffix or the `concept-webkit` label to include WebKit. Product or CI edits take the full lane.
- To investigate one job, the lead can dispatch `gate.yml` with the `job` input. That run covers the planning checks and the selected job. Merge qualification requires the `gate` check from a push.

## Windows and macOS

The Windows and macOS checks run on GitHub's hosted runners. No member's machine runs CI jobs for `ade-hq/ade`, and the repository accepts no self-hosted runner.
