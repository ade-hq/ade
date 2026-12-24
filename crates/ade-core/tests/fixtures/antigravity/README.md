# Antigravity CLI recordings (ADE-91, ADE-644)

Used by `crates/ade-core/tests/antigravity_adapter.rs`. The contract is `docs/contracts/adapters.md` 4.5, 5.1, 5.2, 6.5 and 7.

## Where they come from

Recorded on 2026-12-24 from the vendor's official `agy` 1.5.32 (Antigravity CLI), on a hosted Linux machine without an account and without a network. They replace the recordings of 2026-12-11 with 1.5.28, with the same scenarios, messages and answers; "What changed since 1.5.28" below names the differences. The CLI ran in a terminal of 140 columns with a throwaway home, `modelProvider` set to `gemini` in that home's settings file, `GEMINI_API_KEY` a dummy value and `GOOGLE_GEMINI_BASE_URL` set to a loopback server that answers in the Gemini `streamGenerateContent` format. ADE's own plugin shape (adapters.md 4.5: a workspace plugin with `plugin.json` and `hooks.json` under a folder passed with `--add-dir`, and the `statusLine` command from `--settings`) wrote every hook call and every status line to a log. No Google service was called. The loopback server gave every request of a scenario the same kind of reply: a plain answer, a tool call, a thinking answer, a 401, a 429, or a slow answer for Esc. The first message came with the launch (`--prompt-interactive`), in `unknown_resume` it was typed. Every scenario but `quota_429` was recorded three times and the files are the third take, whole; the takes differ in how often the status line repeats.

| File                            | What it holds                                                                                                                                                                                                                                                                                                                       |
| ------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `events.jsonl`                  | One line per report, in the order they arrived: `scenario`, `event` (a hook name, or `statusline` for the status line command), and the payload the CLI sent on stdin. Scenarios: `plain`, `resume` (`--conversation` of the `plain` conversation), `tool_approval` (a dialog opened and approved), `clear` (`/clear` after a first turn), `cancel` (Esc during a slow turn), `thinking`, `unknown_resume` (`--conversation` of an id that does not exist), `auth_401`, `quota_429`. |
| `transcripts/plain.jsonl`       | `transcript.jsonl` of `plain`: the user step and one model response (100 prompt tokens, 5 output tokens).                                                                                                                                                                                                                            |
| `transcripts/tool_approval.jsonl` | The tool turn: a response with a tool call (100 and 5), the tool result step, and the final answer (130 prompt tokens and 20 cached, 5 output tokens).                                                                                                                                                                               |
| `transcripts/thinking.jsonl`    | One response whose output count is 12: 5 candidate tokens and 7 thought tokens. The file has no separate thought field.                                                                                                                                                                                                              |
| `transcripts/clear.jsonl`, `transcripts/unknown_resume.jsonl` | The conversation file of the last conversation of those scenarios. The tests do not read them; they are kept as the evidence for the layout.                                                                                                                                                                                         |

The status line's `transcript_path` is wrong in 1.5.28 and in 1.5.32: it names `.gemini/antigravity/brain/...`, a folder the CLI never creates. The hooks name `.gemini/antigravity-cli/brain/<id>/.system_generated/logs/transcript_full.jsonl`, and the file with the token counts is `transcript.jsonl` beside it. Both are as recorded.

## What changed since 1.5.28

- Every hook names the project as its `cwd` and as the first of `workspacePaths`. 1.5.28 named ADE's added folder in both places, and ran the agent's commands there; adapters.md 4.5 "Side effects of the launch" says which folder it takes.
- A tool step of the transcript has an `exit_code`.
- `used_percentage` of the status line's `context_window` counts the tokens against 512,000, while `context_window_size` still says 1,048,576.
- After a resume of an unknown id the status line says `idle` three times before the first message. It was twice.

Not a change of the client: each launch of these recordings has an added folder of its own, as ADE's launches do, so `resume` lists `/state/agents/T/1/agy-workspace` and `/state/agents/T/2/agy-workspace`. The recording of 1.5.28 used one folder for both launches.

## What was changed after recording

Only values that identify the machine or are random:

- Paths: the working folder became `/project/work`, the CLI's folder `/home/user/.gemini/antigravity-cli` (`/home/user/.gemini/antigravity` in the status line's wrong path), ADE's workspace folder `/state/agents/T/<launch>/agy-workspace`.
- Conversation ids became `00000000-0000-4000-8000-0000000000NN` in the order they first appear. The test moves the CLI's folder under a temporary home and reads the id the CLI chose from the recording itself.

Nothing was added, removed or reordered. The status line repeats while a turn runs (the `quota_429` scenario has eighteen `working` lines in its two minutes of retries); they are all kept.

No key, token or account name is in the files: the loopback endpoint took a dummy key.

## What was not recorded

These rest on the docs and are marked so in adapters.md 6.5 and 12:

- The subscription's quota in the status line's `quota` map. The loopback server has no subscription, so the field is `null` in every recording. `an_exhausted_quota_bucket_gives_the_limit_its_reset_time` builds its bucket from the documented field names and says so.
- A real sign-in that expires. The sign-in lives in the OS keyring, which a changed `HOME` does not isolate, and the recording must not use the owner's account. `auth_401` is a rejected key, not an expired sign-in; the CLI's text for it is the one the contract maps.
- A subagent. A spawn was tried and the CLI sent no hook under another conversation id, so the ignore rule for `conversationId != rootConversationId` rests on the docs. The test for it edits a recorded `Stop` and says so.
- Windows and macOS.

## `usage/`: `agy usage --json` (ADE-106, card S10-k)

Used by `crates/ade-core/src/accounts/agy_usage.rs` (unit tests) and `tests/accounts_registry/mod.rs` (the `antigravity_*` tests). The contract is `docs/contracts/accounts.md` 1.5 and 4.1.

| File | Origin |
| --- | --- |
| `recorded.json` | Recorded. The one run the owner allowed: `agy usage --json`, once, in the owner's real home, with no other flag or variable, on 2026-12-11 from 10:51:10 to 10:51:13 UTC (Linux, stdin from the null device, a 60 s limit that was not reached). Exit code 0, stderr empty. The file is the stdout, byte for byte. The output held no e-mail address and no account identifier, so nothing was replaced: `grep -E '@'` over the file finds no match. The CLI version was not read (no other `agy` call was allowed); the same machine recorded the first adapter files with 1.5.28 the same day. |
| `derived-auth-required.json` | Derived, not recorded. The failure envelope the headless page documents ("exits non-zero and writes the reason to stderr. In json and stream-json modes, the failure also appears in the status and error fields", `{"status":"ERROR",...,"error":"..."}`) with the error text of the page's note: "a run that isn't already authenticated exits with an `authentication required` error". The headless page says it for `agy -p`; the [/usage page](https://antigravity.google/docs/cli/commands/usage) says `agy usage` "produces the same output as `agy -p "/usage"`". The tests treat it as an unknown case, not as signed out (review B1). No run was made signed out: the sign-in is in the OS keyring, which Antigravity cannot relocate, and no sign-out of the owner's account was allowed. The exit code is not documented beyond "non-zero". |
| `derived-other-error.json` | Derived, not recorded. The same envelope with an invented error text, for the failure the vendor's page names without its wording ("The `agy usage` command isn't available when you sign in with a Gemini API key"). It is another unknown case. |

What the recording shows, which the page does not: the stdout is one JSON envelope of the headless shape (`conversation_id` empty, `status` `SUCCESS`, `duration_seconds` 0, `num_turns` 0, `usage` all zero), its `response` is the tab-separated text rows, and `command.data.groups[].buckets[]` carries the figures: `window` (`weekly` or `5h`), `remaining_fraction` (0 to 1) and `reset_time` (UTC, to the second). A bucket has no count field in this account; a count of the "percentage or a count" the page mentions was not seen. The report names no account, plan or e-mail address.
