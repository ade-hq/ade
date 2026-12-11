# Antigravity CLI recordings (ADE-91)

Used by `crates/ade-core/tests/antigravity_adapter.rs`. The contract is `docs/contracts/adapters.md` 4.5, 5.1, 5.2, 6.5 and 7.

## Where they come from

Recorded on 2026-12-11 from the installed `agy` 1.5.28 (Antigravity CLI). The CLI ran in a tmux pane with a throwaway home, `modelProvider` set to `gemini` in that home's settings file, `GEMINI_API_KEY` a dummy value and `GOOGLE_GEMINI_BASE_URL` set to a loopback server that answers in the Gemini `streamGenerateContent` format. ADE's own plugin shape (adapters.md 4.5: a workspace plugin with `plugin.json` and `hooks.json` under a folder passed with `--add-dir`, and the `statusLine` command from `--settings`) wrote every hook call and every status line to a log. No Google service was called with a prompt. The loopback server chose its reply by a mode file: a plain answer, a tool call, a thinking answer, a 401, a 429, and a slow answer for Esc.

| File                            | What it holds                                                                                                                                                                                                                                                                                                                       |
| ------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `events.jsonl`                  | One line per report, in the order they arrived: `scenario`, `event` (a hook name, or `statusline` for the status line command), and the payload the CLI sent on stdin. Scenarios: `plain`, `resume` (`--conversation` of the `plain` conversation), `tool_approval` (a dialog opened and approved), `clear` (`/clear` after a first turn), `cancel` (Esc during a slow turn), `thinking`, `unknown_resume` (`--conversation` of an id that does not exist), `auth_401`, `quota_429`. |
| `transcripts/plain.jsonl`       | `transcript.jsonl` of `plain`: the user step and one model response (100 prompt tokens, 5 output tokens).                                                                                                                                                                                                                            |
| `transcripts/tool_approval.jsonl` | The tool turn: a response with a tool call (100 and 5), the tool result step, and the final answer (130 prompt tokens and 20 cached, 5 output tokens).                                                                                                                                                                               |
| `transcripts/thinking.jsonl`    | One response whose output count is 12: 5 candidate tokens and 7 thought tokens. The file has no separate thought field.                                                                                                                                                                                                              |
| `transcripts/clear.jsonl`, `transcripts/unknown_resume.jsonl` | The conversation file of the last conversation of those scenarios. The tests do not read them; they are kept as the evidence for the layout.                                                                                                                                                                                         |

The status line's `transcript_path` is wrong in 1.5.28: it names `.gemini/antigravity/brain/...`, a folder the CLI never creates. The hooks name `.gemini/antigravity-cli/brain/<id>/.system_generated/logs/transcript_full.jsonl`, and the file with the token counts is `transcript.jsonl` beside it. Both are as recorded.

## What was changed after recording

Only values that identify the machine or are random:

- Paths: the working folder became `/project/work`, the CLI's folder `/home/user/.gemini/antigravity-cli` (`/home/user/.gemini/antigravity` in the status line's wrong path), ADE's workspace folder `/state/agents/T/1/agy-workspace`.
- Conversation ids became `00000000-0000-4000-8000-0000000000NN` in the order they first appear. The test moves the CLI's folder under a temporary home and reads the id the CLI chose from the recording itself.

Nothing was added, removed or reordered. The status line repeats while a turn runs (the `quota_429` scenario has sixteen `working` lines in its 3.5 minutes of retries); they are all kept.

No key, token or account name is in the files: the loopback endpoint took a dummy key.

## What was not recorded

These rest on the docs and are marked so in adapters.md 6.5 and 12:

- The subscription's quota in the status line's `quota` map. The loopback server has no subscription, so the field is `null` in every recording. `an_exhausted_quota_bucket_gives_the_limit_its_reset_time` builds its bucket from the documented field names and says so.
- A real sign-in that expires. The sign-in lives in the OS keyring, which a changed `HOME` does not isolate, and the recording must not use the owner's account. `auth_401` is a rejected key, not an expired sign-in; the CLI's text for it is the one the contract maps.
- A subagent. A spawn was tried and the CLI sent no hook under another conversation id, so the ignore rule for `conversationId != rootConversationId` rests on the docs. The test for it edits a recorded `Stop` and says so.
- Windows and macOS.
