# vLLM launch profile fixtures

The unit tests of `runtime_packages/vllm/` read these files (local-engines.md, card 20-A). They need no GPU, network or vLLM install.

The model configurations are byte-for-byte copies of `config.json` at the revisions the reviewed catalogue pins. The shard check reads their attention heads.

| File | Source | SHA-256 |
| --- | --- | --- |
| `apriel-agent-26b-a4b-preview-config.json` | [ServiceNow-AI/Apriel-Agent-26B-A4B-Preview at 67bf5311e40a1c3c31e097158cc3f7d358aee9af](https://huggingface.co/ServiceNow-AI/Apriel-Agent-26B-A4B-Preview/blob/67bf5311e40a1c3c31e097158cc3f7d358aee9af/config.json) | `ed0c1eb3633de771906e9ba004a44cc5635bcc06ee2062077c3d2e88a50707d3` |
| `gpt-oss-20b-config.json` | [openai/gpt-oss-20b at 6cee5e81ee83917806bbde320786a8fb61efebee](https://huggingface.co/openai/gpt-oss-20b/blob/6cee5e81ee83917806bbde320786a8fb61efebee/config.json) | `3a2a26ded679375b7928ddeca59764df7cea83220c1961035f6d6e232659e9ce` |
| `gpt-oss-120b-config.json` | [openai/gpt-oss-120b at b5c939de8f754692c1647ca79fbf85e8c1e70f8a](https://huggingface.co/openai/gpt-oss-120b/blob/b5c939de8f754692c1647ca79fbf85e8c1e70f8a/config.json) | `933aeb666a3fd851133ddd7686414f369bc564c4185fb5704416550879f10566` |

The other files are not recordings. They are written in the shapes of the vLLM OpenAI-compatible server, with a synthetic id, timestamp and model folder:

- `answer-tool-calls.sse` streams text, a reasoning piece that the reader ignores, and two tool calls in `delta.tool_calls` as the tool parser sends them: the first piece of a call carries its id and function name, and later pieces add argument text under the same index. It ends with `finish_reason: "tool_calls"`, a null `content` and `tool_calls`, and `[DONE]`. [vLLM tool calling](https://docs.vllm.ai/en/stable/features/tool_calling/)
- `answer-cut.sse` ends with `finish_reason: "length"` while the arguments of its tool call are unfinished.
- `models.json` is a `/v1/models` reply for one served model name. [vLLM OpenAI-compatible server](https://docs.vllm.ai/en/stable/serving/openai_compatible_server/)
