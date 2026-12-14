# Codex 0.175.0 rollout and launch fixtures

`rollout.jsonl` is an extract of one legacy JSONL rollout written by the installed
Codex 0.175.0 app server. It used a throwaway home and an HTTP Responses mock on
loopback. The four turns completed, were interrupted with `turn/interrupt`, hit a
429 with a classified rate-limit snapshot, and completed again. The retained
records keep their types, ordering, rate-limit snapshot, and usage fields. The
fixture replaces local identifiers, paths, and timestamps.

The two distinct completed response records total 36 uncached input, 10 cache
read, 0 cache write, 14 output, and 4 reasoning tokens. The regression for
unverified roles presents these same records to a running role, with one and then
two candidate files in the selected home. The ledger stays empty in both cases.

ADE-195 splits the same recording after the first completion and appends the
remaining turns after resume. Replacement reuses those turns with a different
thread id. The interrupted batch fixture stops after recording the observed
length, then reopens the store with the complete response still at its old
cursor. The carry fixture copies the recorded prefix into another home and
replays a response after the target boundary. Each counted response contributes
18 uncached input, 5 cache read, 0 cache write, 7 output, and 2 reasoning tokens.

`notify.json` came from a separate interactive `--no-daemon` launch with
`-c model_reasoning_effort` and `-c notify` against the same loopback mock. The
configured notifier recorded its actual environment and JSON argument. Only
the sample identifiers and checkout path were replaced. The contained-process
fixture separately checks that ADE stops the role process and its mid-turn
child and that a new generation reuses the tab.

Pinned sources for `rust-v0.175.0`

- [CLI launch flags](https://github.com/openai/codex/blob/e238de1bcd1053af0d24da373a37391f5dd4df63/codex-rs/cli/src/main.rs#L332-L340)
- [Session flags and hook trust](https://github.com/openai/codex/blob/e238de1bcd1053af0d24da373a37391f5dd4df63/codex-rs/hooks/src/engine/discovery.rs#L1074-L1116)
- [Environment snapshot](https://github.com/openai/codex/blob/e238de1bcd1053af0d24da373a37391f5dd4df63/codex-rs/hooks/src/registry.rs#L78-L86) and [child environment](https://github.com/openai/codex/blob/e238de1bcd1053af0d24da373a37391f5dd4df63/codex-rs/hooks/src/registry.rs#L422-L436)
- [Legacy notification fields](https://github.com/openai/codex/blob/e238de1bcd1053af0d24da373a37391f5dd4df63/codex-rs/hooks/src/legacy_notify.rs#L16-L43)
- [Serialized turn event types](https://github.com/openai/codex/blob/e238de1bcd1053af0d24da373a37391f5dd4df63/codex-rs/protocol/src/protocol.rs#L1604-L1615) and [response usage record](https://github.com/openai/codex/blob/e238de1bcd1053af0d24da373a37391f5dd4df63/codex-rs/protocol/src/protocol.rs#L2639-L2655)

## `recorded-dialogue.jsonl` (ADE-83)

One rollout written by the installed Codex 0.177.0 (`codex exec`, then `codex exec resume --last` twice) against a local fake Responses server on loopback, with a throwaway home, a custom model provider with a made-up key and no real account. Three turns: a successful `exec_command` call, a failed one (exit code 2) and one the provider refused (HTTP 400, which the CLI writes as a `task_complete` event with an `error` whose message is the provider's JSON body). The rows that carry the CLI's instructions, environment snapshots and settings (`session_meta`, `developer` and AGENTS.md messages, `world_state`, `turn_context`, token counts and the like) are cut to a few fields or to their type: they hold the user's instruction files and paths. The conversation rows are as written, with the working folder replaced by `/work/recording`.

In this version a command's result is text: a header with `Process exited with code N`, then `Output:` and the output. There is no `success` flag, so the reader takes the exit code as the failure. `recorded-dialogue.items.json` is what the reader makes of the file; `dialogue/tests.rs` and `ui/e2e/dialogue.spec.ts` use it as for Claude Code. `dialogue.jsonl` beside it is constructed by hand for the record types the recording does not reach (a custom tool call, a local shell call, a stream error, an aborted turn).

A live Codex role has no verified binding on this build (adapters.md 5.2), so no dialogue of a running Codex role was recorded; the reader works on a bound session's rollout.
