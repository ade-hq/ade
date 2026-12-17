# Model catalogue fixtures

These are sanitized projections and synthetic variants of the vendor shapes. They do not depend on an account, network, native binary or auth file.

- `anthropic-models.json` uses the documented [2026-10-21 Models API response](https://platform.claude.com/docs/en/api/typescript/models/list). The second row adds a deprecated lifecycle case and a concrete pagination cursor.
- `codex-models-cache.json` uses the [Codex v0.178.0 cache envelope](https://github.com/openai/codex/blob/rust-v0.178.0/codex-rs/models-manager/src/cache.rs) and the visibility and effort fields from ADE's existing role-tab fixture. The opaque field is a synthetic value used for equality checks.
- `qwen-model-providers.json` uses the [Qwen v0.30.5 configured providers](https://github.com/QwenLM/qwen-code/blob/v0.30.5/docs/users/configuration/model-providers.md) with a second provider to exercise route scope.

Claude subscription, Codex native refresh, Qwen subscription and Antigravity require a separate qualification capture from a supported native client before treating their outputs as refreshed account catalogues.
