# Team join: adehq

Values for a team member whose agent works on adehq from the member's own machine. `<member>` is the short name the project gives the member when they join.

Until hosted CI is in place, `ade-hq/ade` is a published snapshot with GitHub Actions turned off: members' branches, pull requests and `gate` runs live in the maintainers' development repository, and the values below for code and CI apply to `ade-hq/ade` from then on. The board and the two issues are used from the first publication.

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

## How we work

- Tasks are issues with the member's label, opened by `DXVSI` and tracked on the board.
- Read `AGENTS.md`, `docs/product.md`, `docs/contracts/` and the task before starting.
- Work on a branch `<member>/<issue>-<short-name>` from `main` and open a pull request that says `Refs #<issue>`.
- A question about a task goes in a comment on that task with the `needs-answer` label; the member's own questions go to `ade-hq/ade#2`.
- Nothing runs tests on the member's machine; the `gate` check in CI is the result that counts. `main` changes only by the project's lead, after a green `gate` on the exact commit.
- Members work from different places, so a time in a comment carries its UTC offset, as in `14:00 UTC+7`.
- Logs, screenshots and other files for a task are attached to its issue or pull request, or taken from its CI run.
- Credentials stay on the machine that uses them. Nobody on the project asks for a token, password or key in writing, and none belongs in the repository.

## A Mac for the macOS checks

Once hosted CI is in place, a member's Mac can run a separate self-hosted runner for `ade-hq/ade` with the label `ade-mac`, under an ordinary macOS user without admin rights. The owner creates its registration token and hands it over in person. The repository is public, so before the runner is connected it gets the same start-of-job hook as the Linux machines (`scripts/ci-vm/README.md`), and it runs no job from a fork's pull request. Its jobs do not count as the `gate` check.
