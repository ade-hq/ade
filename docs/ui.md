# ADE interface: tokens, states, motion and speed

ADE-77, 25 December 2026. The rules of the window's interface that every screen follows: the window and the phone browser share them. The contracts in `docs/contracts/` stay about the core; this page is about what the interface shows and how fast. UI-4 writes its speed rules here first; UI-2 adds the tokens, the states (loading, empty, error, disabled) and motion.

## 1. Goals

New screens aim at these; they are a target, not a condition for merge (ADE-77):

1. A press changes what is on screen in the same frame. A selection does not wait for the core.
2. Old data stays, dimmed, until new data arrives; no «Загрузка…» in place of content and no layout shift on a filter change.
3. First content within 150 ms of a section change. No main-thread task longer than 50 ms while typing in a search. Animations use only `transform` and `opacity`.

## 2. Measuring

`ui/e2e/research-ui-speed.spec.ts` measures in the page itself, with a fake core that serves a team project with 500 and 2000 tasks: the page start to `[data-ui-ready]`, a change of project tab to the frame that shows it, and typing in the board's search, per character and from the last character to the last change of the board. It judges no number. It runs:

- on Linux in the research lane: a `full/` push of a branch whose name ends in `-research` or `-research-webkit`;
- on Windows in the manual workflow `ui-speed.yml`, which also starts the built window five times and times it to `ADE_UI_READY`; with `base` it measures a second ref in the same job;
- on a Mac by hand, as the measurement the task approves: `ADE_ALLOW_LOCAL_MEASURE=ui/e2e/research-ui-speed.spec.ts`.

Hosted machines differ from run to run, so a before and after is measured in one run. The numbers go into the task's issue.

## 3. Speed rules

### 3.1 Search

A search field filters its list on every key, with no pause: the board answers the last key at once. What keeps a key cheap is the work per key: each filter is a value of its own, and the lists derived from the result take it in one pass (3.2). A pause before filtering comes only when the numbers show a key over 50 ms of main-thread work with 2000 rows.

Event: on Windows (hosted) with 2000 tasks, a key in the board's search took up to 47.6 ms of work before this rule, and up to 35.5 ms after it without a pause; a 150 ms pause cut the work further but made the board answer about 155 ms later than before (ADE-77).

### 3.2 Lists derived from one list

Columns, groups and counts that split one filtered list take it in one pass and keep the result in a memo; a column does not filter the whole list again.

### 3.3 Long lists

A list shows a page of its rows (the board: 50 per column, 12 in the sprint's backlog) and «Показать ещё» for the next. `content-visibility: auto` and virtualisation come only when the numbers show a list that has to render more than 200 rows at once.
