# adehq: notes for agents

adehq is a desktop app for working with teams of AI agents. It opens on the user's projects; each project shows its PM, team, limits, CI and deploy. The Tauri 2 window and a phone browser share one interface. Crates, packages and binaries still use the earlier name `ade`. Homepage: https://adehq.ai.

## Documents

- `docs/product.md`: the product and its decisions.
- `docs/contracts/`: the core IPC, platform layer and accounts contracts; the wire schemas are in `contracts/core-ipc/`.
- `docs/TEAM-JOIN.md`: how a team member works in `ade-hq/ade`: branches, issues, labels and CI.

Development, CI and task issues live in `ade-hq/ade`. Task files and team notes are kept outside the repository; each brief says where its task is. Questions go to the PM, who alone talks to the owner.

## Fixed decisions

- No dependency on Orca: adehq starts agents and keeps worktrees and tabs on its own. Product code calls no Orca CLI or API and reads none of its files; `scripts/check-policy.mjs` enforces this.
- Tauri 2 with a web interface, one interface for the window and the phone browser. Linux (Fedora, KDE Plasma, Wayland) comes first, Windows and macOS after. TypeScript never uses `any`.
- Projects live in one folder with their worktrees beside them, `~/project/<name>` and `~/project/.worktrees/<name>/<task>`; adehq sets this up itself.
- Screens without a design are designed in code by development.

## Everything here is public

Whatever is committed is published. Keep out secrets, keys and tokens; quotes of people and their names; internal host names and LAN addresses; account names apart from the licensor's; team folder paths and session ids; and any text from the team's private skills. A new dependency needs a licence that allows publishing and the planned distribution.

## Money

The product handles no money yet: no payments and no prices. Spending on API credits is the owner's call.

## Commands and CI

- `npm run check` runs Prettier, Oxlint (including the explicit `any` ban), TypeScript, Rust formatting, Clippy with warnings denied, the product and workflow policy checks, and the public rules of the private-content check `scripts/check-public.mjs`. It builds the web assets and checks Windows GNU and both macOS targets. Missing cross targets are reported locally and fail CI.
- `npm test` runs Vitest and `cargo test --workspace`.
- `npm run e2e` captures the built Projects screen at phone, tablet and desktop widths in Chromium and WebKit and runs the built Tauri shell under headless Weston or Xvfb.
- `npm run gate` runs all three, then checks all history reachable from `HEAD` with redacted Gitleaks output, Rust licences, bans and sources, and npm production and build licences.
- On a machine that has the marker file `~/.config/ade/no-local-tests` (the owner's workstation), `npm test`, `npm run e2e` and every other test entry point (Vitest, both Playwright configs, `cargo test` binaries, the four e2e scripts) refuse with exit code 2 unless `CI` is set, and only a measurement the task approves runs, as `ADE_ALLOW_LOCAL_MEASURE=<path of its one script or test file>`; the guard is `scripts/local-test-guard.mjs` and `.sh`, proved by `scripts/ci/check-local-test-guard.sh`, and changing it needs a task that names it.

Bun runs the same scripts. CI runs in `ade-hq/ade`. Optional page side runs from pushes to this repository’s `real/page-side/**` branches may use the one-job Linux runners through the dedicated workflow. The workflow policy and runner admission check both enforce that condition. Quick and full gate use GitHub-hosted runners. On Linux the `gate` workflow runs the whole gate as split jobs, and Windows and macOS run the types, the web build and the unit tests natively. Clippy runs natively on Windows; for macOS it runs on Linux, and only the loopback build of `ade-core` is linted on macOS itself. The two macOS jobs share the libraries' unit tests, and `gate` refuses a run in which neither ran one of them. A quick job runs formatting, lint, types and the policy checks first and picks the lane: a push to a branch other than `main`, `full/**` and `real/**` runs `quick.yml`, which runs those checks, the check and the unit tests on Linux, reports them as the `quick` job and has no job named `gate` (GitHub counts a skipped required check as passing, so the check stays missing). The full gate of a branch is a push of its head to `full/<branch>`, which `gate.yml` runs; `node scripts/ci/full-gate.mjs <branch> <sha>` makes that push, since `main`'s ruleset counts only the `gate` check of a push run. `gate.yml` takes pushes to `main` and `full/**`, pull requests, the schedule and manual runs. A change of documents alone runs only the quick checks and, in `gate.yml`, the history scan, and a push to `main` of a commit whose `gate` passed on a `full/**` push runs nothing again. A nightly run covers all of it on `main`, and only there does WebKit run the cases tagged `@nightly-webkit`; when GitHub drops one, `gh workflow run gate.yml --ref main -f night=true` starts the same run by hand. The history job also checks that every commit's author and committer e-mail is a GitHub noreply address. `main` takes only a commit whose `gate` passed on that exact commit, in this repository's own push run, on `main` or on a `full/` branch; a quick run publishes no `gate` and a manual run's does not count.

Set the repository Actions variable `PAGE_SIDE_OWNED_ENABLED` to `false` or leave it unset to send new page side runs straight to GitHub. Set it to `true` to enable owned routing.

A pull request from a fork runs only after a maintainer approves it, with a read-only token and no secrets, and only on GitHub's machines.

The private-content check has public rules, which CI runs and which print the file, line and rule but never the text they found, and private rules, which need the team's private material and run only on the team's machines. The team's clone runs `.githooks/pre-push` from its common hooks folder before every push: a push to `ade-hq/ade` is refused when it carries history from outside the public repository, commits of the private archive that the public `main` lacks, an e-mail other than GitHub noreply, or private content in the new commits and the files they change.

A change to `ui/e2e/`, unit test files, `crates/*/tests/`, fixtures, `.github/workflows/`, `.githooks/`, `scripts/check-policy.mjs`, `scripts/check-public.mjs`, `scripts/*.fixture.mjs`, or lint and test settings needs a task that names it. When a test seems wrong, stop and ask rather than edit it.

## Limits

- Leave other projects' repositories, files and terminals alone.
- No spending, no new accounts, no public posts, and no secrets in logs or messages.
- Push only your own branch, and never skip commit hooks (`--no-verify`, `-n`).
