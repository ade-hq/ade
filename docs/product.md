# adehq: the product

adehq is an app for working with AI coding agents, alone or as a team. This document describes what adehq is meant to be and the decisions taken so far. Where the code and this document disagree on a decision, the decision recorded here is the intended one.

## What it is

- One window on the computer, and the same interface in a phone browser. There is no separate phone version.
- adehq installs as a program and must not feel like a website: no browser-style back and forward arrows; navigation goes through the left rail and the project's tabs.
- adehq starts agents, keeps their terminals, worktrees and tabs itself. It does not depend on Orca or any other agent workspace tool.

## Projects first

- The first screen shows the projects, not an agent.
- Opening a project shows it whole: its PM and team, the machine load, the CI pipeline, the server it deploys to, and the short limits of the agents that work in this project.
- The project page has tabs: Overview, Tasks, Agents, Code, Worktree, CI and Settings. The overview is a grid that fits one screen, in a dark theme. Where there is no data, a block shows an empty state rather than invented data.
- The top of the overview holds the PM, Waiting for you, CI and the project's limits. Load, deploy, worktrees, models and spend are collapsed into one-line summaries. The team's work lives on its own tabs; the overview keeps one summary row for it, and the task list shows at most eight open tasks, so team work never stretches the page.
- The CI block shows the latest run of the main branch and opens in place to its stages and the other runs going now.
- The deploy block appears only for a project with a deploy set up. Hiding it removes it from the overview; a switch in the project's settings brings it back.
- Blocks that open in place show their hover frame along the block's own edge. Project cards have one height and stay readable with any data.
- Agents other than the PM are not in view by default, but the user can always show them.
- Worktrees are not in view by default either; when shown, they appear in a tidy list.
- After a role restarts, it keeps the same tab and the same row: no dead tabs or old sessions next to live ones.

## The rail

The left rail has these sections, in order, as the chosen layout draws them: Projects, Agents (the agents of every project and the team members, with their clients, accounts and connection), Overview (everything that waits for the user, across all projects, in one list, and under it what each project is doing now: who stands and why, who works on which task, and what is left of its limits), Limits, Resources (token usage, a rating of models and how many tasks each closed, and the load on the computer), and the app's Settings. Settings is split into sections with their own list: General, Accounts, Notifications, Access, Projects folder, and a Developer section with the demo data, which the owner's own app shows only when it is switched on in General.

## Folders on disk

- The projects folder defaults to `~/project`. Settings can change it. New worktrees go in `<root>/.worktrees/<project>/<task>`. Registered projects outside the current folder stay in the list with a label.
- adehq lays folders out this way by itself, out of the box; the user does not choose where worktrees go.

## Agents and accounts

- adehq finds out which agent clients and accounts the user has, or asks.
- The PM can be any suitable client: Claude, Codex, Antigravity or Qwen.
- A single-agent mode works without a team; the window then shows nothing team-specific.
- adehq keeps each client's home folders per account, adopts folders that already exist (such as `~/.claude` and `~/.codex`) as ordinary client homes, and shows clearly which account is the default. Signing in is simple and scales to any number of accounts.
- If the user has no agent yet, adehq offers to install one, sign in and set it up.
- Out of the box adehq brings Rulesync and Basic Memory. Its skills pack ships only skills the owner names one by one. Onboarding asks what the user works on, installs the skills from that pack that fit, offers our tools (such as the Chrome extension) and explains what they are good for with real cases.

## Team work

adehq shows how the team works, not only who is in it:

- who handed a task to whom (PM, lead, worker, reviewer, merge) and at which step each task is;
- the messages between agents about a task;
- any agent's terminal or conversation, live;
- review, tests and merge for each task;
- stopping, restarting or replacing an agent, and changing its model or account; a new agent gets all the context it needs;
- adding an agent or a role to an existing project, pausing it and removing it.

## What adehq takes over

adehq does by itself, out of the box, everything an agent workspace tool gives a team today: live agent terminals that survive closing the window, worktrees, tabs, sending text to an agent and reading its screen. It also carries how a team of agents works: PM, lead, worker and reviewer roles, picking a model and an account by their limits, bringing roles back after a limit or a reboot, and merging only after a green check.

Ideas taken from a study of a similar closed product, as ideas only and with none of its code: adehq's own terminal holder, one description file per client without editing other tools' configs, a confirmation that a start succeeded, typing into a terminal only while it is idle, and a mailbox for each role.

## Voice

- Agents' answers can be listened to, not only read. It works out of the box, without setup.
- Local speech engines and remote OpenAI-compatible endpoints are both supported.
- The default voice is Supertonic M1.

## New project

The user gives a name; an agent does the rest: the repository, the team, the board and the readiness check. The user answers one yes to the plan.

- New project creates the project in the projects folder, or clones it from a link. The PM then asks the user about it and proposes a team and a plan.
- Adding a folder that already exists is a separate button, Add existing.
- Everything set when a project is created can later be added, changed or removed without creating the project again.

## Platforms and stack

- A Tauri 2 window (the latest Tauri 2 release; adehq moves to 3.x with its stable release), a Rust core running as a separate service, an interface in Solid and TypeScript, and terminals in xterm.js.
- Linux first (Fedora, KDE Plasma, Wayland), then Windows and macOS. The layer for Windows and macOS is part of the code from the first stage.
- Remote access to one's own adehq from another device comes later, as a separate stage.
- Checks run in the public repository on GitHub-hosted runners for Linux, Windows and macOS; no workflow there runs on the team's own machines.

## Decisions since the first plan

- Languages: the interface is localized. The default is the system language, and English where adehq has no translation for it. Russian and English exist now.
- Updates use Tauri's built-in updater; adehq builds no signing infrastructure of its own.
- Extensions: a store, their own pages, tiles on the project overview and project tabs. An extension is an ordinary program the user installs, with no sandbox or permission system.
- Themes, and a layout of blocks the user can change.
- Security in proportion: each protection names the real event it prevents; there is no protection against near-impossible events; cheap common protections stay (HTTPS, no passwords in plain text, an invitation code, a one-time code for the phone).
- The built-in set of skills, MCP servers and plugins updates separately from the app, from our server.
- adehq is for people, and its repository is public. The licence is PolyForm Internal Use 1.0.0 with our additional permissions: anyone may use adehq, at work too; selling it, releasing modified versions and offering it as a service are not allowed; contributions come in under a contributor licence agreement; GPL programs are used only as separate programs. Donations through GitHub Sponsors are possible.
- Shared projects: a user invites another; the project appears in the other user's adehq, and the agents of both sides work on it together. Any user with a linked e-mail address can invite. Sign-up is a login and a password, with the e-mail address added later in the profile; adehq also works without an account. Computers connect through the iroh library, encrypted end to end. Our own servers relay the traffic; a master server manages the relays and sees no data, and there can be several servers.
- Decisions belong to a team of people, not one person. A project has a shared chat in adehq or a Telegram group, with the PM's bot created from adehq; in a dispute the project's creator decides. Agents work from the team's dailies and messages.
- Sessions per task: each task has its own chat of people and agents and its list of sessions, and the project has a shared chat with status and CI.
- People do not write code, they make decisions: they read short, formatted summaries and watch the progress. Decisions the PM waits for are visible to every member, and any of them can answer.
- The orchestrator fits the team to the subscriptions and limits at hand (one subscription and one agent, two, four or more) and shows why the team looks the way it does.
- A shared project has no single main machine: if one member's PM goes down or runs out of limits, another member can take over and hand control back later.
- A simple mode for beginners: plain words instead of worktrees and branches, a first start of about five minutes, git and GitHub installed and connected by adehq, and a gentle introduction to git and CI. Nothing is lost when switching between tasks and projects.
- Machine load per project and per agent, as well as the total.
- A sandbox: a test project where the whole team works in view and spends almost no tokens. Client icons are the real ones in a local build; the public build shows neutral icons for Anthropic, Google and Qwen until they agree.
- adehq draws its own window title bar instead of the system one.
- The product is called adehq; its homepage is https://adehq.ai. Code, packages, binaries and the Linux package still use the earlier name `ade` until a later rename.

## Rejected directions

- An interface that looks like a website.
- Invented metaphors in place of plain project, team and task views.
- A messenger-style interface.
- A plain copy of an existing agent workspace tool.

## Open questions

- Where exactly adehq should be more convenient than existing tools, beyond the points above.
- The licensor named in the licence, before the repository is published.
- A first pilot with a few users, on the same network or remote.
- A Mac for the macOS checks.
- Whether adehq's interface names other tools (by default it does not).

## Full list

Each point belongs in the implementation plan.

1. Projects first; the project page with PM, team, load, CI, deploy (can be hidden) and the project's agent limits.
2. Team work as described above.
3. Worktrees beside the projects (`~/project/.worktrees/<project>/<task>`), collapsed in the interface.
4. After a role restarts, the same tab, with no dead tabs.
5. Any client as the PM; single-agent mode.
6. New project: a name, then an agent does the rest.
7. Voice out of the box: Supertonic M1 and a remote OpenAI-compatible endpoint.
8. Waiting for you, limits, usage and the model rating.
9. A Tauri 2 window and the same interface in a phone browser; Linux, then Windows and macOS.
10. Everything a team takes from an agent workspace tool today, built into adehq.
11. Team roles, model and account choice by limits, review, and merging after a green check, all in adehq.
12. The ideas listed under "What adehq takes over".
13. Client homes per account, adoption of existing homes, a clear default account and simple sign-in for any number of accounts.
14. Installing, signing in and setting up agents when the user has none.
15. Rulesync and Basic Memory out of the box; a skills pack holding only skills the owner names one by one; onboarding that picks from it and explains our tools.
16. The decisions listed under "Decisions since the first plan".
17. One settings registry that people and agents both read and change; agents change any setting except the ones that can lock a person out.
18. Git hosts beyond GitHub: the person picks the host when adding a project (GitHub first, then GitLab, SourceCraft, Gitea and Forgejo, Bitbucket).
19. Repository and environment secrets and variables managed in adehq, values kept encrypted, agents write them without seeing them; team access with shared projects.
20. OpenCode 2 and OpenCode 1, each with a one-line note on what it is for, then more agent clients through one client registry.
21. Everything from the owner's limits-and-teams page: forecast, months, spend by project, account and task kind, budgets and API balance, the team tree and a map; adehq-started paid API runs only after the owner's card.
22. Local models: download from a reviewed catalogue, try, make a team role, compare on a task.
23. Team meetings: import a call or hold one in adehq, a transcript that names who spoke, a summary and task drafts a person approves.
24. A document base per project, private or shared with the team, readable by agents.
25. Built-in task tracking for solo projects and a shared team kanban board with sprints, subtasks, several assignees with avatars, who does what, history, and links to code, CI and team documents; import from GitHub Issues and Projects; optional connection to an outside tracker such as Linear, Jira or GitLab in project settings.
