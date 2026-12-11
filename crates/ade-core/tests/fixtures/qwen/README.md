# Qwen Code recordings (ADE-84)

Used by `crates/ade-core/tests/qwen_adapter.rs`. The contract is `docs/contracts/adapters.md` 4.4, 5.2, 6.4 and 7.

## Where they come from

Recorded on 2026-12-11 from the installed `qwen` 0.29.9 (npm package `@qwen-code/qwen-code`, source tag `v0.29.9`). The CLI ran in a pseudo-terminal with a fresh `QWEN_HOME`, its model endpoint set to a loopback server that answers in the OpenAI chat-completions format, and ADE's own hook entries (the `QWEN_CODE_SYSTEM_DEFAULTS_PATH` file of adapters.md 4.4) writing every hook call to a log. No vendor service was called. The loopback server chose its reply by a marker in the prompt: a plain answer, a tool call, a 402, a 401.

| File                               | What it holds                                                                                                                                                                                                                                                                                                                                                                                                      |
| ---------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `hooks.jsonl`                      | One line per hook call: `scenario`, `event`, and the payload the CLI sent on stdin. Scenarios: `plain`, `tool_approval` (a dialog opened and approved), `quota_402`, `auth_401`, `resume` (`--resume` of the `plain` session), `clear` (`/clear` after a first turn).                                                                                                                                              |
| `session-plain-resumed.jsonl`      | The session file of `plain` and then `resume`: two turns in one file.                                                                                                                                                                                                                                                                                                                                              |
| `session-tool.jsonl`               | The session file of `tool_approval`: a tool-call response (120 prompt tokens), the tool result, the final answer (190 prompt tokens, 20 of them cached).                                                                                                                                                                                                                                                           |
| `session-quota.jsonl`              | The session file of `quota_402`: the failed turn, whose `qwen-code.api_error` record has `status_code` 402. It holds no `assistant` record.                                                                                                                                                                                                                                                                        |
| `session-quota-subscription.jsonl` | Not a recording. `session-quota.jsonl` with two fields of its `qwen-code.api_error` record changed to what the vendor's source gives for a subscription's quota error: `auth_type` `qwen-subscription` and the `error_message` "You've used up your credits. Please try again after the reset." (`errorHandler.ts`, `subscription-quota.ts` at v0.29.9). It exists because the subscription flow could not be run. |
| `runtime.json`                     | The `.runtime.json` the CLI keeps beside a session (adapters.md 5.1): pid, process start, start time.                                                                                                                                                                                                                                                                                                              |

## What was changed after recording

Only values that identify the machine or are random:

- Paths: the working folder became `/project/work`, the home `/qwen-home`, the project folder name `-project-work`.
- Session ids became `00000000-0000-4000-8000-00000000000N`, and prompt ids follow (`<session id>########<n>`, the CLI's own form). The one id that is kept random is the id `/clear` made (`clear`, second `SessionStart`), because the test needs an id that ADE did not choose.
- The test replaces the first id of a scenario with the id ADE's launch chose, so the recordings need no knowledge of ADE's random id.
- `runtime.json`: the host name became `host` and the boot id `boot:1`; the pid, start time and namespace are as recorded.

Nothing was added or reordered. No key, token or account name is in the files: the loopback endpoint took a dummy key.

## What was not recorded

These rest on the vendor's source at v0.29.9 and are marked so in adapters.md 6.4:

- The 402 of a real Qwen subscription, and any reset time. `session-quota-subscription.jsonl` stands in for its event and is made from the source, not recorded. The loopback server answered a plain 402; the CLI keeps no `quota.reset_at` in the hook or in the file, so ADE reads none.
- The real sign-in message. `SUBSCRIPTION_SIGN_IN_REQUIRED_MESSAGE` is read from the source (`subscription-errors.ts`) and used as given in the test; the CLI has not been signed in to a subscription.
- A 429. The CLI retries for a long time and then fails with no `StopFailure` in the time recorded (16 requests in 25 seconds), so ADE treats a `StopFailure` with `rate_limit` as an error to show, not as a stop.
- Sub-agents, MCP elicitation dialogs, Windows and macOS.
- Hooks for resume under `--bare` and `--safe-mode`: the CLI disables hooks there, which the launch tests cover through the `disableAllHooks` setting only.
