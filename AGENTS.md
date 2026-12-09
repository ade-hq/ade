# adehq: notes for agents

adehq is a desktop app for working with teams of AI agents. It opens on the user's projects; each project shows its PM, team, limits, CI and deploy. The Tauri 2 window and a phone browser share one interface. Crates, packages and binaries still use the earlier name `ade`. Homepage: https://adehq.ai.

## Documents

- `docs/product.md`: the product and its decisions.
- `docs/contracts/`: the core IPC, platform layer and accounts contracts; the wire schemas are in `contracts/core-ipc/`.
- `scripts/ci-vm/README.md`: how the maintainers' self-hosted runners are prepared.

Task files and team notes are kept outside the repository; each brief says where its task is. Questions go to the PM, who alone talks to the owner.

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

- `npm run check` runs Prettier, Oxlint (including the explicit `any` ban), TypeScript, Rust formatting, Clippy with warnings denied, and the product and workflow policy checks. It builds the web assets and checks Windows GNU and both macOS targets. Missing cross targets are reported locally and fail CI.
- `npm test` runs Vitest and `cargo test --workspace`.
- `npm run e2e` captures the built Projects screen at phone, tablet and desktop widths in Chromium and WebKit and runs the built Tauri shell under headless Weston or Xvfb.
- `npm run gate` runs all three, then checks all history reachable from `HEAD` with redacted Gitleaks output, Rust licences, bans and sources, and npm production and build licences.

Bun runs the same scripts. Unit tests, e2e and the gate run on our two self-hosted Linux runners, `ade-ci-01` and `ade-ci-02`, never on GitHub-hosted runners. `main` takes only a commit whose `gate` passed on that exact commit, on either runner. Pull requests from forks get no job on our runners: every job's `if` keeps them out, the workflow policy check evaluates that guard, and the runner's start-of-job hook refuses them as well.

Until hosted CI is in place, `ade-hq/ade` has GitHub Actions turned off and no runner: the maintainers run the gate on the same tree in their development repository before each update of `ade-hq/ade`, and a pull request to `ade-hq/ade` gets no CI run.

A change to `ui/e2e/`, unit test files, `crates/*/tests/`, fixtures, `.github/workflows/`, `.githooks/`, `scripts/check-policy.mjs`, `scripts/merge-guard.fixture.mjs`, or lint and test settings needs a task that names it. When a test seems wrong, stop and ask rather than edit it.

## Limits

- Leave other projects' repositories, files and terminals alone.
- No spending, no new accounts, no public posts, and no secrets in logs or messages.
- Push only your own branch, and never skip commit hooks (`--no-verify`, `-n`).
