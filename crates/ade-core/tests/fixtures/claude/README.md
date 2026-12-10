# Claude Code 2.1.341 fixtures

The CLI produced these hook, status line and transcript records against a local mock API. Approval and both elicitation dialogs came from a local command and an MCP fixture. The recordings retain the fields the adapter consumes. The tests replace session IDs, paths and timestamps with fixture values. They also vary IDs or sources to exercise report admission.

- Real limit and quota continuation events: not recorded, fixture from the docs.
- `idle_prompt` at a limit prompt: not recorded, fixture from the docs.

The Linux integration test sends the hook and status line records from `fake-claude.sh` through the built `ade-core` forwarder and the native LocalIpc endpoint.

`idle-usage.jsonl` is a separate headless `/usage` capture from an authenticated subscription. It preserves the event and usage report shapes and the text line layout with identifying values replaced. The vendor result recorded zero model turns, API duration, and tokens. The matching scratch transcript contained zero assistant records.
