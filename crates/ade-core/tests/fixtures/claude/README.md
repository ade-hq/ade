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

## Managed stream and transcript (ADE-243)

`managed-stream.jsonl` records the fields ADE consumes from Claude Code 2.1.345 stream JSON and from its hooks. The recorder used the official Linux x64 binary in a network namespace with only loopback, an isolated home and work directory, a fake model server, and a made-up key. It initialized a session, sent two complete messages with caller UUIDs, denied a Bash permission request, then resumed the same session and sent a third message. Each message produced a replay echo, a result carrying its UUID, a `Stop` hook, and an idle state event. The `SessionStart` hooks report `startup` and `resume` respectively. The fixture keeps the relevant JSON fields and groups hook records after stream frames. It omits paths and unrelated frame fields.

The capture uses the managed launch's argument order and session-state setting. The variables below point to the unpacked Claude binary, the test session UUID, and the recorder's hook settings in the scratch directory.

```sh
CLAUDE_CODE_EMIT_SESSION_STATE_EVENTS=1 "$claude" --session-id "$session" \
  --name "ADE recording" --model sonnet --settings "$settings" \
  --print --input-format stream-json --output-format stream-json \
  --verbose --replay-user-messages --permission-prompt-tool stdio
```

The resumed invocation uses `--resume` in place of `--session-id`. On the same isolated setup, Claude Code 2.1.345 emitted zero `session_state_changed` frames without a session-state opt-in. With the documented variable above, it emitted six on the new launch and two on resume, with three correlated results in each run. [Claude Agent SDK reference](https://code.claude.com/docs/en/agent-sdk/typescript#sdksessionstatechangedmessage)

`managed-transcript.jsonl` keeps the corresponding user record type, message UUID, and session ID. The runtime tests replay the stream and hook records and use the transcript to reconcile a delivery that was interrupted before its receipt reached ADE.

## `recorded-overload.jsonl` (ADE-505)

What Claude Code 2.1.357 (the npm package, Linux x64) records when its provider fails. The recorder ran it on a hosted runner in a network namespace with only loopback, in an empty home, with a made-up sign-in, against a stand-in server. The first turn ("Say hello") was answered. From the second one ("Go on") every request failed until the client gave up by itself, with its own number of retries.

`recording` names the case: `terminal` or `dialogue`, then what failed (`529` with `overloaded_error`, `500` with `api_error`, or `refused`, a closed port), then the sign-in (`key` is `ANTHROPIC_API_KEY`, `token` is `CLAUDE_CODE_OAUTH_TOKEN`, which the client treats as a subscription), then the model alias. All ran at `--effort high`. `kind` says where the value came from:

- `status_line`: `model`, `effort` and `prompt_id` of the status line's input, each time one of them changed.
- `hook`: the input of `UserPromptSubmit`, `Stop` and `StopFailure`.
- `transcript`: the `user` and `assistant` lines of the session file. A dialogue also writes a `system` line with the subtype `api_error` for each retry, and the first and last of them are kept; a terminal writes none. The other lines are left out, since they hold the system prompt and the client's bookkeeping.
- `stream` (dialogue only): `assistant` and `result` frames, `init` with its model, sign-in source and version, and the first and last `api_retry` of the failed turn.

The values are as written, except for the temporary folder (`/work`), the stand-in's port (`8080`) and the session ids, which the recorder chose. `req_recording` is the stand-in's.

| Case | Requests in the failed turn | Time from the first to the last |
| --- | --- | --- |
| `529`, `500` | 11 | 175 to 185 s |
| `529-key-opus` | 3, "Repeated 529 Overloaded errors" | 1.6 s |
| `refused` | 10 retries in the dialogue; the closed port saw none | about 3 minutes |

Not recorded: the "Opus is experiencing high load" text, which no case brought about, an overload that arrives inside a stream that has begun, one that only a subagent meets, and a real provider.

## `recorded-limit.jsonl` (ADE-715)

What Claude Code 2.1.358 reports when a subscription's window is used up, recorded on 2026-12-25 on a hosted runner against a stand-in for the service on loopback; 2.1.357 reports the same. The first turn was answered, and the second one met a 429. Each row has the scene, the milliseconds since the start of the client, the hook event or `status_line`, and the fields that ADE reads. Session ids and paths are left out.

| Scene | What stood on the screen, and what was done |
| --- | --- |
| `menu_open` | the client's menu, left open |
| `waits` | "Continuing automatically at ...", left alone |
| `menu_closed_esc`, `menu_closed_row` | the menu, closed with Esc or with Enter on its first row: a status line with a new `prompt_id` |
| `wait_cancelled` | the automatic wait, cancelled with Esc: nothing is reported |
| `letter_in_the_wait` | a background command ended during the automatic wait: a second turn met the limit |

No scene has an `idle_prompt`; the client was watched for 150 s after the last step.

## `recorded-dialogue-limit.jsonl` (ADE-741)

What Claude Code 2.1.345 reports in the managed dialogue when the service refuses a turn, recorded on 2026-12-25 on a hosted runner against a stand-in for the service on loopback; 2.1.357 and 2.1.358 report the same. In each scene but `before` the first turn was answered and the next one was refused. Each row has the scene, the milliseconds since the start of the session, the `kind` and the fields that ADE reads: `sent` is a message written to the client, `stream` a frame of its stream and `hook` the input of a hook. Session ids, paths and texts are left out, and message ids are replaced.

| Scene | What the service answered |
| --- | --- |
| `mid` | a used-up five-hour window, in the middle of a turn, and again to three more messages. The client was asked for its numbers before the first of those, and it repeats the frame only there |
| `before` | the same, to the first message of the session |
| `resets` | the same, with a reset 40 s ahead, and an answer after it |
| `allowed-429` | a 429 whose headers call both windows allowed |
| `plain-429` | a 429 without headers of the limits |
| `model` | the limit of one model |
| `overage` | a used-up window with extra usage: the turn is answered |
| `overloaded`, `refused`, `network` | a 529, a 401 and a closed port |

The numbers in the headers are the stand-in's. That the service itself names each window at such a refusal was not recorded.

## The question about the limits (ADE-721)

`question.json` is what Claude Code 2.1.358 answered on Linux to `get_usage` in `--safe-mode`, recorded on 2026-12-24 against a stand-in for the service on loopback. The account, its ids and its numbers belong to the stand-in.

- `good`: the answer with a sign-in that had run out and was renewed on the way.
- `kept`: what the client wrote into its `.claude.json` beside it (`cachedUsageUtilization`).
- `nobody`: the answer in a folder where nobody is signed in.

`question.rs` answers with them for every fake `claude`, in Rust and as a shell script, and sets only the times anew. After a change of the client these two files are the one place to mend. When the service gives no numbers, the client names the plan with `rate_limits: null`; that form is made from `good`.

## Compaction of a real Claude Code (ADE-564)

`recorded-compaction.json` comes from an installed Claude Code with a subscription sign-in on Linux, recorded on 2026-12-23: 2.1.357 in a terminal and 2.1.345 in the managed dialogue. The overlay had the hooks ADE writes, and the forwarder was ADE's own. A stand-in for the core answered it with `prepared` or `partial` text of made-up files that changed between the compactions.

- `terminal_manual`: `/compact` twice in a terminal. The second one had a question queued behind it, and the forwarder's answer was held back for 1.2 seconds.
- `terminal_auto` and `dialogue`: the context filled up twice within one turn, with `autoCompactWindow` at 100,000 in the overlay. In the dialogue a `/compact` without `client_composed` and one more question follow.
- `command_frames`: the frames of that `/compact`, from the message to idle.
- `transcript_auto` and `transcript_manual`: the transcript rows of one compaction of each kind, from the same dialogue.

Each hook call keeps its time from the start of the session, how long the hook ran, the fields of its stdin and, for the compaction commands, the status and the size of the answer. Session, prompt and message ids are replaced, prompts and the summary are made up, and paths, tool inputs and outputs, and the hook output are left out. Idle compaction was not recorded.
