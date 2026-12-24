# ADE local engines: one interface for Strata, vLLM, llama-server and Ollama (local models contract)

Task ADE-20, part IF, 2026-12-23. Docs and schemas only: no product code. Parts 20-A, 20-B, 21-B, 24-A, 26-B and 27-A build against this contract.

Ownership. This document owns the engine rows and the device list of the Local models snapshot, requested and effective placement, the `engine` action, and the serving types that every managed serving adapter shares (`runtime_packages::serving`). `local-models.md` keeps the Ollama connection, the catalogue, the package store, the supervisor and the Strata bridge; `core-ipc.md` keeps the envelope and the error vocabulary; `platform.md` keeps how each OS finds its cards. `contracts/core-ipc/local_models.schema.json` is the machine-readable form of sections 2 and 4.

Words. "Engine" is a program that serves a local model: `ollama`, `llama_server`, `strata` or `vllm`. "Serving engine" is one that core starts through the `engine` action: `strata` and `vllm`. "Backend" is the compute stack an engine build uses: `cpu`, `cuda13`, `hip`, `metal`, `rocm` or `vulkan`. "Device" is a GPU the host reports. "Placement" is the devices and the tensor-parallel count of one launch. "Live evidence" is a recorded run on that OS, backend and card, with the exact model. "My inference" marks a conclusion the cited source does not state.

Rules that bind this contract:

- **[owner]** Linux, macOS and Windows from the start. Every engine row exists on every OS, and a row that cannot run says why.
- **[owner]** A GPU claim needs live evidence on that OS, backend and card. Until then the row shows «Not verified on a GPU yet» and offers no accelerated Install or Run.
- Core enforces the rule above as well as the page: on a row that is not `verified`, core refuses a `start` whose placement lists devices, and an `install` of a row without a CPU path, with `unsupported`, `details: {what: "gpu_verification", engine, backend}`.
- The run that records the GPU evidence starts the adapter from the ignored `real_` test, not through the `engine` action: core refuses a start on the card until the row is `verified`, so the action cannot record the evidence that row needs.
- **[owner]** Fixture-backed code can merge before the GPU evidence.
- Every field this contract adds is optional on the snapshot. An older core omits it and the page shows what it showed before.

## 1. Cases

1.1. The owner opens Local models on any OS. The Engines block (#24) lists one row for each engine and backend that ADE knows for this platform, also those it cannot run here, with the reason.

1.2. A row whose backend has no live evidence reports `gpu: "verification_pending"`. The page shows the pending status and no accelerated action. Event: an install offered for an unproved card that then fails to initialize, which the owner reads as a broken product.

1.3. A row with a CPU path reports `cpu_fallback: true`. The CPU path is a separate launch with an empty device list, never a silent switch after a GPU launch fails. Event: a model that seems to run on the card while it runs on the CPU ten times slower.

1.4. The owner asks for two cards, and the engine runs on one. `placement.requested` and `placement.effective` differ, and the page shows both. A request that cannot start at all has `placement.refusal`.

1.5. A page built against this contract sends `engine` before the adapter of that engine exists. Core refuses it with `unsupported` (section 4) and changes nothing.

## 2. Data

### 2.1 Engine row (`engines[]`, `$defs/engine`)

| Field | Values | Meaning |
| --- | --- | --- |
| `engine` | `ollama`, `llama_server`, `strata`, `vllm` | the engine |
| `platform` | `linux-x86_64`, `linux-arm64`, `macos-arm64`, `windows-x86_64` | the host, in the names of the Strata tuples |
| `backend` | a backend or null | the backend of the build ADE has or would use here; null when no build exists for this platform |
| `install` | `not_installed`, `installing`, `staged`, `installed` | the package store's state for this engine (local-models.md, Inventory) |
| `version` | string or null | the active version, null when nothing is active |
| `process` | `stopped`, `running`, `crashed`, `failed` | the supervisor's `ProcessState` of the engine's slot |
| `cpu_fallback` | boolean | a reviewed CPU launch exists for this engine on this platform |
| `gpu` | `none`, `verification_pending`, `verified` | `none` for a CPU backend or no build; `verified` only with live evidence, recorded in the change that adds it, and only when this host has a card of the kind the evidence was recorded on (2.2) |
| `refusal` | null or `{code}` | why this row cannot install or run here (2.4) |
| `placement` | optional `{requested, effective, refusal}` | 2.3; absent for an engine without a saved profile |
| `progress` | optional `$defs/managed_install` | the running or last install of this row's build, as for the managed runtime; absent when there was none |
| `failure` | optional `$defs/managed_failure` | why the last failed command of this row failed; absent after a command succeeds |
| `transition` | optional `starting`, `stopping` or `rolling_back` | the command in progress, as for the managed runtime; absent when none runs |
| `model` | optional string | the catalogue name of the model that runs or starts; absent while stopped |

Each backend of an engine is its own row: Strata on Windows has a `hip` row and a `cuda13` row. Rows keep the order of the table in section 3.

The rows of one engine share one slot of the package store and of the supervisor. The row of the active build, or else of the staged build, carries `install`, `version`, `process` and the optional fields above. While the build of one backend is active and the build of another backend is installing or staged:

- the row of the second backend shows its own `install` (`installing` or `staged`), `progress` and `failure`;
- `version` and `process` stay on the row of the active build;
- `start` with the backend of the second row starts that staged build. When it does not become ready, the `failure` is on the second row and the active build runs again.

Every other row of the engine shows `install: "not_installed"`, `version: null` and `process: "stopped"`. Installing another backend's build replaces the slot's build, as an update does.

### 2.2 Device (`devices[]`, `$defs/device`)

`{id, backends, name, total_bytes, available_bytes, unified}`, in the order the platform reports them.

- `id` stays the same for the same card across core and host restarts. The platform derives it (card D1, #26): a PCI location `pci:<domain>:<bus>:<device>.<function>` where the OS reports one, `apple-gpu` for the GPU of an Apple Silicon Mac. My inference: Windows adapter LUIDs change at every boot, so they cannot be the id.
- `backends` lists the values of `engine_backend` that the card can run, each once; it is empty when the platform cannot tell. One card serves several rows: one Radeon lists `rocm` for vLLM, `hip` for Strata and `vulkan` for llama-server.
- `gpu: "verified"` on a row needs a card of the kind its evidence was recorded on in this list. Evidence recorded on another card keeps the row `verification_pending` on this host.
- `unified: true` means the card shares system memory. Its `total_bytes` is what the OS lets the GPU use, and the page shows no discrete-GPU split.
- `available_bytes` is null when the OS gives no free reading. Unknown never counts as enough memory.

`gpu_memory` stays as it is for the fit estimate (local-models.md, Catalogue and hardware fit).

### 2.3 Placement (`$defs/placement`, `$defs/engine_placement`)

A placement is `{devices, tensor_parallel}`. `devices` lists device ids in the engine's rank order; an empty list is the CPU. `tensor_parallel` is the number of ranks for vLLM and null for an engine without that setting. A request has at most 16 devices, each once.

`requested` is the placement saved in the engine's profile. `effective` is what the running engine reports, null while it is stopped or when it reports nothing. Core never fills `effective` from the request.

`refusal` explains a requested placement that core will not start:

| `code` | When |
| --- | --- |
| `unknown_device` | an id is not in `devices` now |
| `backend_unsupported` | a chosen device does not list the backend of this row in `backends`; this also covers a set of cards of different kinds |
| `tensor_parallel_unsupported` | the engine has no tensor-parallel setting and more than one device was asked |
| `device_count` | a non-empty device list whose count differs from `tensor_parallel`; it does not apply to the empty list |
| `no_cpu_path` | the device list is empty and the row has `cpu_fallback: false` |
| `shards` | the model cannot be split into that many ranks ([vLLM parallelism](https://docs.vllm.ai/en/stable/serving/parallelism_scaling/)) |

### 2.4 Row refusals (`$defs/engine_refusal`)

| `code` | When |
| --- | --- |
| `no_adapter` | core has no adapter for this engine yet; the `engine` action refuses it |
| `unsupported_system` | ADE knows no build of this engine for this platform |
| `no_package` | the backend is known, but ADE has no reviewed package for it yet |
| `incompatible_glibc`, `amdgpu_unavailable`, `kfd_access`, `render_node_access` | the host misses a prerequisite of the vLLM ROCm package (local-models.md, vLLM ROCm qualification package) |

## 3. Routing per platform

| Platform | Engine | Backend | CPU path | Status today | Order |
| --- | --- | --- | --- | --- | --- |
| `linux-x86_64` | vLLM | `rocm` | yes, the CPU API path | GPU verification pending | 2 (this issue) |
| `linux-x86_64` | Strata | `hip` | no | GPU verification pending | 1 |
| `linux-x86_64` | llama-server | `vulkan` | yes, from 22-A | GPU verification pending | 4 |
| `linux-x86_64`, `linux-arm64` | Ollama | `cpu` | yes | runs today; ADE makes no GPU claim for it | — |
| `linux-arm64` | vLLM | null | no | `unsupported_system` | — |
| `linux-arm64` | Strata | null | no | `unsupported_system` | — |
| `linux-arm64` | llama-server | null | no | `unsupported_system` | — |
| `macos-arm64` | vLLM | `metal` | no | `no_package` until order 3 | 3 |
| `macos-arm64` | Strata | `metal` | no | GPU verification pending | 1 |
| `macos-arm64` | llama-server | `metal` | yes | GPU verification pending | 4 |
| `macos-arm64` | Ollama | `metal` | yes | `no_package` until order 5 | 5 |
| `windows-x86_64` | vLLM | null | no | `unsupported_system` | — |
| `windows-x86_64` | Strata | `hip` | no | GPU verification pending | 1 |
| `windows-x86_64` | Strata | `cuda13` | no | `no_package` | 1 |
| `windows-x86_64` | llama-server | `cpu` | yes | the CPU build, no GPU claim | 4 |
| `windows-x86_64` | Ollama | `cpu` | yes | `no_package` until order 5 | 5 |

The hosted Linux, macOS and Windows jobs prove the rows and refusals natively on fixtures. They load no weights on a GPU, so no row of this table becomes `verified` from hosted CI.

## 4. Flow: the `engine` action

`local_models.action` with `{action: "engine", engine, backend, command}`. `engine` is `strata` or `vllm`; Ollama and llama-server keep their own actions. `backend` is required and names the row, a value of `engine_backend`: Strata on Windows has a `hip` and a `cuda13` row. `command.kind` is `install`, `cancel_install`, `start`, `stop` or `rollback`. `start` takes `model`, a reviewed catalogue name, and an optional `placement`; without one, core uses the saved placement.

`start` first starts the staged build of the row when there is one. When the staged build does not become ready, core starts the active build again, keeps it active and reports the failure in the row's `failure`, as `start_managed` does (local-models.md). Without a staged build, `start` starts the active build.

The page offers the `engine` action only when the snapshot has `engines`. An older core does not know the action and answers with an argument error, not `unsupported`.

Until the adapter of an engine exists, core answers every command for it with `unsupported`, `details: {what: "local_engine", engine, backend}`, and the row carries `refusal: {code: "no_adapter"}`. A command never changes the store or the profile before the adapter accepts it. With an adapter, the action returns the snapshot, as the other actions do, and the adapter's own errors follow local-models.md.

## 5. Shared serving types (`runtime_packages::serving`)

The Strata bridge (#50) names these types; the shared module keeps the names, and Strata moves to them in 27-A.

- `GpuStatus`, `GpuProfile`: the per-platform GPU status of section 3. A status changes only with its live evidence.
- `EffectiveBackend {platform, backend, variant, gpu}`: the reviewed build of the attested instance.
- `ModelReadiness` (`ready`, `unloaded`, `unknown`) and `Telemetry {backend, model, readiness, devices}`.
- `ServingError`: `invalid_settings`, `runtime`, `engine_mismatch`, `not_serving`, `request`, `interrupted`. An adapter's own failures, such as Strata's `bridge`, wrap it in the adapter's error.
- The answer reader: server-sent events of `/v1/chat/completions`, with proxies and redirects disabled. It accepts a chunk that ends anywhere, also inside a character, and hands each piece to the caller as it arrives, in order: `AnswerDelta::Text`, `AnswerDelta::ToolCall` with one element of `delta.tool_calls` for the engine's parser (20-A), or `AnswerDelta::Finish` with the `finish_reason` of a choice. A null `delta` or `tool_calls` counts as absent. The adapter reads `Finish`: `length` means the token limit cut the answer, and the adapter reports it as cut, never as complete. An error event (an `event: error` field or an `error` key in the data), an event over 1 MiB, invalid JSON, 120 s of silence or an end before `[DONE]` is `interrupted`; a partial answer is never complete. The reader is built for one choice: ADE never requests several answers.

Every serving adapter keeps the rules of the Strata bridge (local-models.md, Strata serving bridge, Two processes and Stop and recovery):

- Core starts the server through `Supervisor` (`Supervisor::start_in` where the server resolves its modules from its package), so the server and every process it starts belong to the recorded tree of the engine's slot.
- Start first settles what an earlier core left in the slot (`Supervisor::recover`), then writes the profile. When it cannot prove that the old tree is gone, start is refused and the saved profile stays as it was.
- On macOS recovery never ends a survivor by its PID.
- Every launch gets a new private runtime folder.
- When changed settings fail to start, core writes the previous settings back and starts them again.
- Telemetry and answers need the live process that core owns (`Supervisor::owns_live_root`): once it has exited, both fail before they reach any server it left behind.

## 6. Wire and store

`local_models.schema.json` adds to `view` the optional `engines` and `devices`, and to `action` the `engine` variant, with `$defs` `engine_id`, `serving_engine`, `engine_platform`, `engine_backend`, `engine` (whose optional `progress` and `failure` reuse `managed_install` and `managed_failure`), `engine_refusal`, `device`, `placement`, `engine_placement`, `placement_refusal` and `engine_command`. `local_models.valid.json` and `local_models.invalid.json` carry an example of each. `wire/local_models.rs` gets the matching types, and `ui/src/ipc/wire.generated.ts` is regenerated from the schema.

Nothing new is stored by this part. The requested placement lives in each engine's profile (20-B for vLLM, 26-B for the controls).

## 7. UI

The Engines block owns the page (#24), on phone and desktop at 390 and 1440 px. It shows the rows of section 2.1 and the devices of 2.2, «Not verified on a GPU yet» for `verification_pending`, the refusal as one line, and requested and effective placement side by side when they differ. Accelerated Install and Run appear only for `verified`. This part adds no UI.

## 8. Cards

| # | Card | Size | Needs | Acceptance |
| --- | --- | --- | --- | --- |
| IF-1 | This contract, the schema and its examples | ~600 | — | reviewed here before the rest |
| IF-2 | `wire/local_models.rs`, `local_models/mod.rs` (the `unsupported` refusal), the generated wire file | ~400 | IF-1 | the new examples round-trip; every engine command is refused. Core sends no rows or devices yet: each adapter adds its rows (24-B), and the device inventory its list (26-A) |
| IF-3 | `runtime_packages/serving.rs`: the types and the answer reader of section 5 | ~350 | IF-1 | reader tests: split chunks, error event with and without an `error` key, oversized event, early end, null fields, the finish reason |
| 20-A | `runtime_packages/vllm/`: arguments, `TensorParallel`, device-mask and shard checks, text and tool-call parsing | ~700 | IF-3 | fixture tests per refusal of 2.3 |
| 20-B | vLLM start, stop, recovery and rollback, and the CPU API path | ~800 | IF-3, #50 | section 5 rules on hosted Linux, macOS and Windows |
| 21-B | vLLM Metal profile and serving in `runtime_packages/vllm/metal.rs` | ~500 | 20-B | the `macos-arm64` vLLM row leaves `no_package` |
| 24-A | the Engines block on fixtures | ~600 | IF-1 approved | section 7 at 390 and 1440 px |
| 26-B | requested and effective placement, refusals and rollback, `runtime_packages/placement.rs` | ~500 | 20-B | every code of 2.3 |
| 27-A | the Strata split plan; Strata moves to the types of section 5 | ~500 | IF-3, #50 in `main` | Strata keeps its tests green on the shared types |

## 9. Risks and open choices

- R1. A device id that changes after a driver update or a slot move makes a saved placement point at a missing card. The request then gets `unknown_device` and the owner chooses again; core never picks a card by itself.
- R2. Every value list here is closed. A new engine, backend or refusal code extends it in a contract change, and an older page shows the row without the new detail.
- O-1. `apple-gpu` as the one device id of an Apple Silicon Mac. Recommendation: keep it until a Mac with two GPUs is supported; the platform card (#26) can replace it with the registry id.

## 10. Sources read on 2026-12-23

- [vLLM parallelism and scaling](https://docs.vllm.ai/en/stable/serving/parallelism_scaling/): `--tensor-parallel-size` splits one model across GPUs.
- [vLLM conserving memory](https://docs.vllm.ai/en/stable/configuration/conserving_memory/): the visible-devices variable chooses the GPUs a launch uses.
- local-models.md, Strata serving bridge, version 1 (#50).
