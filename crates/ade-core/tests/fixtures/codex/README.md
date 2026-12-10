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
