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
| `linux-x86_64` | vLLM | `rocm` | no: the ROCm build of vLLM has no compiled CPU part, so it cannot serve without a card | GPU verification pending | 2 (this issue) |
| `linux-x86_64` | Strata | `hip` | no | GPU verification pending | 1 |
| `linux-x86_64` | llama-server | `vulkan` | yes, from 22-A | GPU verification pending | 4 |
| `linux-x86_64`, `linux-arm64` | Ollama | `cpu` | yes | offered from its reviewed package; ADE makes no GPU claim for it | — |
| `linux-arm64` | vLLM | null | no | `unsupported_system` | — |
| `linux-arm64` | Strata | null | no | `unsupported_system` | — |
| `linux-arm64` | llama-server | null | no | `unsupported_system` | — |
| `macos-arm64` | vLLM | `metal` | no | `no_package` until order 3 | 3 |
| `macos-arm64` | Strata | `metal` | no | GPU verification pending | 1 |
| `macos-arm64` | llama-server | `metal` | yes | GPU verification pending | 4 |
| `macos-arm64` | Ollama | `metal` | yes | offered from its reviewed package; GPU verification pending | 5 |
| `windows-x86_64` | vLLM | null | no | `unsupported_system` | — |
| `windows-x86_64` | Strata | `hip` | no | GPU verification pending | 1 |
| `windows-x86_64` | Strata | `cuda13` | no | `no_package` | 1 |
| `windows-x86_64` | llama-server | `cpu` | yes | the CPU build, no GPU claim | 4 |
| `windows-x86_64` | Ollama | `cpu` | yes | offered from its reviewed package; ADE makes no GPU claim for it | 5 |

Core also has reviewed Ollama packages for Intel Macs, which take the same archive as Apple Silicon, and for Windows ARM64. `platform` has no value for these two systems, so they have no row; the page offers Ollama there through the `managed` snapshot (local-models.md), as it does on every system of the table.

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
- `ServingError`: `invalid_settings`, `runtime`, `gpu_memory_shortage`, `gpu_memory_unknown`, `engine_mismatch`, `not_serving`, `request`, `interrupted`. The two memory refusals are those of 5.1; their wire codes and words come with 24-B. An adapter's own failures, such as Strata's `bridge`, wrap it in the adapter's error.
- The answer reader: server-sent events of `/v1/chat/completions`, with proxies and redirects disabled. It accepts a chunk that ends anywhere, also inside a character, and hands each piece to the caller as it arrives, in order: `AnswerDelta::Text`, `AnswerDelta::ToolCall` with one element of `delta.tool_calls` for the engine's parser (20-A), or `AnswerDelta::Finish` with the `finish_reason` of a choice. A null `delta` or `tool_calls` counts as absent. The adapter reads `Finish`: `length` means the token limit cut the answer, and the adapter reports it as cut, never as complete. An error event (an `event: error` field or an `error` key in the data), an event over 1 MiB, invalid JSON, 120 s of silence or an end before `[DONE]` is `interrupted`; a partial answer is never complete. The reader is built for one choice: ADE never requests several answers.

Every serving adapter keeps the rules of the Strata bridge (local-models.md, Strata serving bridge, Two processes and Stop and recovery):

- Core starts the server through `Supervisor` (`Supervisor::start_in` where the server resolves its modules from its package), so the server and every process it starts belong to the recorded tree of the engine's slot.
- Start first settles what an earlier core left in the slot (`Supervisor::recover`), then writes the profile. When it cannot prove that the old tree is gone, start is refused and the saved profile stays as it was.
- On macOS recovery never ends a survivor by its PID.
- Every launch gets a new private runtime folder.
- When changed settings fail to start, core writes the previous settings back and starts them again.
- Telemetry and answers need the live process that core owns (`Supervisor::owns_live_root`): once it has exited, both fail before they reach any server it left behind.

### 5.1 vLLM serving (20-B)

`runtime_packages::vllm::serving` serves one saved profile from the `vllm` slot of the package store. Like the Strata bridge, no `local_models` operation reaches it yet: the `engine` action calls it once the vLLM rows exist (24-B), and until then section 4 keeps refusing.

- **Profile.** One owner-only file, `profile.json` in the slot, holds the catalogue name, the model folder and the requested placement (2.3). The caller checks the placement first and hands the adapter the tensor-parallel size and the device mask of 20-A. Start writes the profile after recovery and before the launch, so a refused start keeps the saved one. Start reads the slot's inventory first: with neither a staged nor an active build it returns `runtime` (`package_missing`) and writes no profile.
- **Launch.** Core starts the package's entrypoint through `Supervisor::start` with the arguments and variables of 20-A and a port on IPv4 loopback that core picks. The environment is explicit: nothing is inherited apart from `PATH` on Linux and macOS and `SystemRoot` on Windows. The API key is new for each launch and reaches the server only through `VLLM_API_KEY` [vllm-key]; it stays out of arguments, files and errors. Every launch gets a new private `state/runtime-<id>` folder in the slot for `HOME`, `VLLM_CACHE_ROOT` and `VLLM_CONFIG_ROOT` [vllm-envs], and older folders are removed once the new launch is ready.
- **Card memory.** Event: a launch without a limit takes nearly all of a card, and the desktop, a browser or a game opened later finds no free memory. Before each card launch core reads the total and free memory of every chosen card. At the start 4 GiB are kept free on a card with a screen and 1 GiB on a card without one, counted from what is free at that moment, so the memory of other programs stays theirs. This holds for the start: an unusual request can take part of it later. The words of 24-B say "kept free at the start" and promise no more.
  - *Screen.* On an AMD card every connector has to read `disconnected`; `unknown` and an unreadable state count as a screen, the card's own writeback output does not count [drm-status]. A monitor that sleeps can read as disconnected (my inference), so the boot card counts as one with a screen while it has a connector [boot-vga]. On an NVIDIA card nvidia-smi has to report `display_active` as `Disabled` [nvml-display].
  - *Share.* For each card the share is (free − what is kept free − 0.5 GiB) ÷ total, rounded down to four decimals. The 0.5 GiB are for what vLLM allocates before it starts to count [vllm-share]. vLLM takes one share for all its cards, so core passes the smallest as `--gpu-memory-utilization`. That share has to hold the need below on the smallest card too, so a larger card must have enough free memory to offer it: a need of 13 GiB on a 16 GiB card asks a 24 GiB card with a screen for 23.25 GiB. vLLM sizes its cache by the share. It limits PyTorch after the warm-up too, but by the memory that is physically free then, down to 1 GiB on ROCm and 0.5 GiB on CUDA, and has no setting for that limit [vllm-torch-limit].
  - *Context.* `--max-model-len auto` goes with the share: vLLM then serves the longest context that fits, where without it a cache too small for the model's full context ends the launch [vllm-auto]. Core keeps the `max_model_len` that `/v1/models` reports with the running launch, since it can be far below the model's own. No short context is refused; 24-B shows it.
  - *Need.* Each card needs its part of the weights, of the cache for 4,096 tokens and 4 GiB to work [vllm-work], and beside that what is kept free at the start: the 4 or 1 GiB above, or vLLM's own margin when it is larger, 3 GiB on ROCm and 1 GiB on CUDA [vllm-margin]. The 0.5 and 4 GiB are estimates until the first run on a card replaces them.
  - *Refusals.* `gpu_memory_shortage {device, required, required_is_estimate, available, total}` names the card that lacks the most; `required` includes what is kept free at the start, and while `required_is_estimate` is true the words say "about" before it. `gpu_memory_unknown {device}` names a chosen card without a reading. When `required` is more than the total memory of a card, `apply` and `rollback` refuse before the running server is stopped. The free memory counts only once that server has given its own back, so it is read after the stop, again for each launch and before the profile is written. The amdgpu driver gives the memory back after the process has ended: a work queue frees the buffers, and the card wipes each one before it leaves the count [kfd-release]. So for 5 s after a server of this slot has ended, core reads again every 200 ms: a shortage until it passes, while the total memory is enough, and a passing reading until the share has not grown for five readings in a row, one second, since a smaller share would shorten the context for the whole run. The 5 s, the 200 ms and the one second are guesses until the first run on a card.
  - The CPU path passes neither argument, since vLLM reads the same share there as one of the system memory [vllm-cpu-share]. Only Linux reads the cards today, so a card launch elsewhere is `gpu_memory_unknown`.
- **Sockets.** vLLM opens its ZeroMQ sockets at `ipc://$VLLM_RPC_BASE_PATH/<uuid4>`, a name of 36 characters [vllm-ipc], and Python's `multiprocessing` makes its sockets in a folder under `TMPDIR` [py-mp]. A Unix socket path holds at most 107 bytes on Linux and 103 on macOS, without the terminating NUL [unix-7] [macos-un]; the core socket keeps the same limits (platform.md 2.1). The slot folder in a data folder of normal length is longer than that: `…/runtimes/vllm/state/runtime-<32 characters>/<uuid4>` is about 123 bytes. So each launch also gets a short private folder, `v` and six hexadecimal digits, in the platform's runtime folder (`AdeDirs::runtime`, platform.md 2.1), and `VLLM_RPC_BASE_PATH` and `TMPDIR` name it. Start refuses with `runtime` (`process`), before it writes the profile, when the platform has no absolute runtime folder or when that folder and a name of 36 characters exceed the limit of the host. vLLM has no Windows build (section 3), so Windows checks no limit. The folder ends with its launch: stop removes it once the supervisor has proved the tree gone, a launch that fails removes its own once the supervisor has proved that tree gone and cleared its record, and a launch that becomes ready removes every other such folder. Event: the review of 20-B found that the slot folder left no room for these sockets, and the fake server opened none.
- **Readiness.** vLLM loads the model before it answers, so a launch is ready when `/v1/models`, read with the key, lists the catalogue name (20-A). A reply that lists only other models fails readiness at once, since another server answers on that port. A root that exits, or ten minutes without readiness, fails it too.
- **Staged build and rollback.** `start` launches the staged build when the slot has one, and the supervisor makes it active only once it is ready. When it does not become ready, core starts the active build again with the same profile and returns the failure of the staged build (section 4). `rollback` first reads the slot's inventory: without a previous build it returns `runtime` (`package_missing`) and the server keeps running untouched. A model over the total memory of a card is refused next (Card memory). Then it stops the server and starts the previous build the same way: it becomes active once it is ready, and otherwise the active build starts again.
- **Changed settings.** `apply` refuses a model over the total memory of a card first (Card memory). Then it reads the saved profile, stops the server and starts the new profile. When it does not start, core stops whatever runs, since a staged build that fails brings the active build back with the new settings (section 4). It then writes the profile it read back, or removes the new one when none was saved, and returns the first failure. Only settings that ran in this core start again, on the active build. With no launch in memory, after a core restart or a stop, nothing starts: the saved placement has not been checked against the host's cards (2.3), so the next start with checked settings uses it.
- **Stop.** The tree ends with the supervisor's proof; vLLM drains on the terminate signal. Recovery, the record and the macOS rule are those of section 5.
- **Telemetry and answers.** Both need `Supervisor::owns_live_root`. Telemetry reads `/v1/models` and reports the effective backend: `cpu` on the CPU path and the row's backend on a card launch, the build's version as the variant, and the GPU status of section 3. vLLM reports no device sensors, so `devices` is empty. An answer posts the catalogue name with `stream: true` and reads it with the shared reader and the answer builder of 20-A. A stream that ends before `[DONE]` is `interrupted`, also right after a finish reason.
- **CPU API path.** A placement without devices on a row with `cpu_fallback` runs the same launch with `VLLM_TARGET_DEVICE=cpu` and empty masks (20-A), and answers through the same API. No vLLM row has one today: the `linux-x86_64` `rocm` row has `cpu_fallback: false` (section 3), so a start without devices on it is `no_cpu_path` (2.3), and an install before its GPU evidence is refused. Event: the package run of 20-B started the ROCm build on the CPU with every setting of this section, and the engine's own output showed that the build has no compiled CPU part.

Hosted Linux, macOS and Windows jobs run the adapter against a fake package with real processes: start, answers, a crash, a core restart, a staged build that fails, rollback, changed settings and stop. In those jobs the fake server binds a real Unix socket with a name of 36 characters in the short folder, under a data folder where the slot folder would exceed the limit. They load no weights. The upstream Linux CPU smoke job of the vLLM package workflow runs this adapter against a real vLLM, the separate `0.34.0+cpu` build that job installs: an ignored case installs a build through the store whose launcher only runs that vLLM, the adapter starts it with its own arguments and environment and the tiny model of the CPU smoke, waits for readiness with the key, reads one answer and stops the tree. The CPU build's own variables, such as `VLLM_CPU_KVCACHE_SPACE`, are set in that launcher and not by the adapter. The first answer of the ROCm package comes with its GPU evidence on a real card, through the ignored `real_` test.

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
| 20-B | vLLM start, stop, recovery and rollback (5.1) | ~800 | IF-3, #50 | section 5 rules on hosted Linux, macOS and Windows |
| 21-B | vLLM Metal profile and serving in `runtime_packages/vllm/metal.rs` | ~500 | 20-B | the `macos-arm64` vLLM row leaves `no_package` |
| 24-A | the Engines block on fixtures | ~600 | IF-1 approved | section 7 at 390 and 1440 px |
| 26-B | requested and effective placement, refusals and rollback, `runtime_packages/placement.rs` | ~500 | 20-B | every code of 2.3 |
| 27-A | the Strata split plan; Strata moves to the types of section 5 | ~500 | IF-3, #50 in `main` | Strata keeps its tests green on the shared types |

## 9. Risks and open choices

- R1. A device id that changes after a driver update or a slot move makes a saved placement point at a missing card. The request then gets `unknown_device` and the owner chooses again; core never picks a card by itself.
- R2. Every value list here is closed. A new engine, backend or refusal code extends it in a contract change, and an older page shows the row without the new detail.
- R3. On macOS the runtime folder stays in Application Support while the core socket fits there, so a long home folder can leave too little room for the socket names of vLLM, and its launch is refused. Recommendation: settle it with the Metal package (order 3).
- O-1. `apple-gpu` as the one device id of an Apple Silicon Mac. Recommendation: keep it until a Mac with two GPUs is supported; the platform card (#26) can replace it with the registry id.

## 10. Sources read on 2026-12-23

- [vLLM parallelism and scaling](https://docs.vllm.ai/en/stable/serving/parallelism_scaling/): `--tensor-parallel-size` splits one model across GPUs.
- [vLLM conserving memory](https://docs.vllm.ai/en/stable/configuration/conserving_memory/): the visible-devices variable chooses the GPUs a launch uses.
- local-models.md, Strata serving bridge, version 1 (#50).

Read on 2026-12-24:

- [vllm-envs] vLLM 0.34.0 `vllm/envs.py`: `VLLM_CACHE_ROOT`, `VLLM_CONFIG_ROOT` and `VLLM_RPC_BASE_PATH`, whose default is the system temporary folder.
- [vllm-ipc] vLLM 0.34.0 `vllm/utils/network_utils.py`, `get_open_zmq_ipc_path`: `ipc://{VLLM_RPC_BASE_PATH}/{uuid4()}`.
- [py-mp] Python 3.12 `multiprocessing/util.py`, `get_temp_dir`, and `multiprocessing/connection.py`, `arbitrary_address`: a `pymp-` folder from `tempfile.mkdtemp` and `listener-` socket names in it.
- [unix-7] Linux `unix(7)`: `sun_path` holds 108 bytes with the terminating NUL.
- [macos-un] macOS `sys/un.h`: `sun_path` holds 104 bytes with the terminating NUL.
- [vllm-share] vLLM 0.34.0 `vllm/v1/worker/utils.py`, `request_memory`: the share is one of the card's total memory; `vllm/v1/worker/gpu_worker.py`, `init_device`: the snapshot it counts from comes after the device and the collective library are set up.
- [vllm-torch-limit] vLLM 0.34.0 `vllm/v1/worker/extensible_kv_cache.py`, `measure_kv_cache_blocks`: the limit is PyTorch's reserved memory plus what stays physically free, less `KV_CACHE_NON_TORCH_RESERVE_BYTES`; no argument or variable sets it, and a smaller share leaves PyTorch more, since the cache is smaller then.
- [vllm-auto] vLLM 0.34.0 `vllm/config/model.py`, `max_model_len`: `-1` or `auto` chooses the longest context that fits the cards; `vllm/entrypoints/openai/models/serving.py`: `/v1/models` reports it.
- [vllm-work] vLLM 0.34.0 `vllm/model_executor/kernels/linear/mixed_precision/rdna_hybrid_w4a16.py`, `_fits_in_memory_budget`: 0.85 to 3.27 GiB measured on gfx1151 at 4,096 tokens, 4 GiB allowed.
- [vllm-margin] vLLM 0.34.0 `vllm/v1/worker/extensible_kv_cache.py`, `KV_CACHE_MARGIN_FLOOR_BYTES`.
- [vllm-cpu-share] vLLM 0.34.0 `vllm/v1/worker/cpu_worker.py`.
- [kfd-release] Linux 7.0 `drivers/gpu/drm/amd/amdkfd/kfd_process.c`: the memory notifier of an ended process queues `kfd_process_wq_release`, which frees its buffers; `amdgpu_object.c`, `amdgpu_bo_release_notify`, wipes them, and `drivers/gpu/drm/ttm/ttm_bo.c`, `ttm_bo_delayed_delete`, waits for that before it frees the memory that `mem_info_vram_used` counts.
- [drm-status] Linux 7.0 `drivers/gpu/drm/drm_sysfs.c` and `drm_connector.c`: a connector is `card<n>-<type>-<n>`, `status` prints the last detected state without probing, a connector starts as `unknown`, and the writeback type is named `Writeback`.
- [boot-vga] Linux 7.0 `drivers/pci/pci-sysfs.c`: `boot_vga` is 1 on the default VGA device and exists on VGA devices only.
- [nvml-display] NVML `nvmlDeviceGetDisplayActive`: a display can be active without an attached monitor; [nvidia-smi](https://docs.nvidia.com/deploy/nvidia-smi/index.html), Display Active.
- [vllm-key] vLLM 0.34.0 `vllm/entrypoints/serve/middleware/register.py`: the server requires a key from `--api-key`, or else from `VLLM_API_KEY`.
