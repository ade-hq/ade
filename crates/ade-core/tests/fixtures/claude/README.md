# Claude Code 2.1.341 fixtures

The CLI produced these hook, status line and transcript records against a local mock API. Approval and both elicitation dialogs came from a local command and an MCP fixture. The recordings retain the fields the adapter consumes. The tests replace session IDs, paths and timestamps with fixture values. They also vary IDs or sources to exercise report admission.

- Real limit and quota continuation events: not recorded, fixture from the docs.
- `idle_prompt` at a limit prompt: not recorded, fixture from the docs.

The Linux integration test sends the hook and status line records from `fake-claude.sh` through the built `ade-core` forwarder and the native LocalIpc endpoint.

`idle-usage.jsonl` is a separate headless `/usage` capture from an authenticated subscription. It preserves the event and usage report shapes and the text line layout with identifying values replaced. The vendor result recorded zero model turns, API duration, and tokens. The matching scratch transcript contained zero assistant records.

## `recorded-dialogue.jsonl` (ADE-83)

One session transcript written by the installed Claude Code 2.1.345 in headless mode (`claude -p`, then `--resume` twice) against a local fake model server on loopback, with a throwaway home, an API-key login with a made-up key, and no real account. Three turns: one with a Bash tool call that succeeds, one with a Bash call that fails (exit code 2), and one the API refused (HTTP 400, which the CLI writes as an `assistant` line with `isApiErrorMessage`). The lines of the CLI's own bookkeeping (`api-request`, `queue-operation`, `cost-state` and the rest) and the `attachment` lines are kept as their `type` alone: the CLI copies the whole request, system prompt and the user's instruction files into them, so they are not published. The `user` and `assistant` lines are as written, with the working folder replaced by `/work/recording`, the session id and the branch name replaced, and nothing else changed.

`recorded-dialogue.items.json` is what the dialogue reader makes of the file, as the wire carries it (`size` is the file's length). `dialogue/tests.rs` checks the reader against it and `ui/e2e/dialogue.spec.ts` serves it to the page.

`dialogue.jsonl` beside it is constructed by hand: the CLI's tool and error line shapes from a real transcript, and the cases a recording cannot make on demand (thinking blocks, a sidechain, meta messages, a result cut at 2,000 characters). Real limit and quota errors were not recorded.
