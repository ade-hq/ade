# ADE local engines: one interface for Strata, vLLM, llama-server and Ollama (local models contract)

Task ADE-20, part IF, 2026-12-23. Docs and schemas only: no product code. Parts 20-A, 20-B, 21-B, 24-A, 26-B and 27-A build against this contract; 5.2 is the contract of part 27-A (ADE-27), 2027-01-02. Section 11 is the contract of part 24-B (ADE-24), 2026-12-25: real rows from core, the `engine` action, the memory refusals on the wire and the memory kept free at the start as a setting.

Ownership. This document owns the engine rows and the device list of the Local models snapshot, requested and effective placement, the `engine` action, and the serving types that every managed serving adapter shares (`runtime_packages::serving`). `local-models.md` keeps the Ollama connection, the catalogue, the package store, the supervisor and the Strata bridge; `core-ipc.md` keeps the envelope and the error vocabulary; `platform.md` keeps how each OS finds its cards. `contracts/core-ipc/local_models.schema.json` is the machine-readable form of sections 2 and 4.

Words. "Engine" is a program that serves a local model: `ollama`, `llama_server`, `strata` or `vllm`. "Serving engine" is one that core starts through the `engine` action: `strata` and `vllm`. "Backend" is the compute stack an engine build uses: `cpu`, `cuda13`, `hip`, `metal`, `rocm` or `vulkan`. "Device" is a GPU the host reports. "Placement" is the devices and the tensor-parallel count of one launch. "Live evidence" is a recorded run on that OS, backend and card, with the exact model. "My inference" marks a conclusion the cited source does not state.

Rules that bind this contract:

- **[owner]** Linux, macOS and Windows from the start. Every engine row exists on every OS, and a row that cannot run says why.
- **[owner]** A compatible build can be installed and run on a card before anyone has tested it there. Core also accepts rollback when a previous build and its settings are available. The row says «На этой карте ещё не проверяли» / "Not yet tested on this card".
- The evidence describes the card. The build, driver, placement, model, memory and disk checks decide whether the command can proceed.
- Only live evidence on the OS, backend and card can change the status to `verified`. The ignored `real_` test can still start the adapter directly.
- **[owner]** Fixture-backed code can merge before the GPU evidence.
- Every field this contract adds is optional on the snapshot. An older core omits it and the page shows what it showed before.

## 1. Cases

1.1. The owner opens Local models on any OS. The Engines block (#24) lists one row for each engine and backend that ADE knows for this platform, also those it cannot run here, with the reason.

1.2. A compatible row without live evidence reports `gpu: "verification_pending"`. The page offers Install for a downloadable build and Run for an installed or staged one with a model. A CPU-capable row keeps its CPU path while pending. If the launch fails, the row shows the cause and the previous active build remains available.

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
| `install` | `not_installed`, `installing`, `staged`, `installed` | the package store's state for this engine (local-models.md, Inventory); `staged` with an active `version` and a launch failure identifies an update that failed to start |
| `version` | string or null | the active version, null when nothing is active |
| `process` | `stopped`, `running`, `crashed`, `failed` | the supervisor's `ProcessState` of the engine's slot |
| `cpu_fallback` | boolean | a reviewed CPU launch exists for this engine on this platform |
| `gpu` | `none`, `verification_pending`, `verified` | `none` for a CPU backend or no build; `verified` only with live evidence, recorded in the change that adds it, and only when this host has a card of the kind the evidence was recorded on (2.2); `verification_pending` is informational |
| `refusal` | null or `{code}` | why this row cannot install or run here (2.4) |
| `startable_models` | optional list of catalogue names | the models of this engine whose files on the disk a start would take (11.1); absent for a row that keeps no models of its own, and from an older core |
| `placement` | optional `{requested, effective, refusal}` | 2.3; absent for an engine without a saved profile |
| `progress` | optional `$defs/managed_install` | the running or last install of this row's build, as for the managed runtime; absent when there was none |
| `failure` | optional `$defs/engine_failure` | why the last failed command of this row failed: a `managed_failure` or a memory refusal (11.3); absent after a command succeeds |
| `transition` | optional `starting`, `stopping` or `rolling_back` | the command in progress, as for the managed runtime; absent when none runs |
| `model` | optional string | the catalogue name of the model that runs or starts; absent while stopped |
| `served_context` | optional integer | the context in tokens that the running launch serves (11.5); absent while stopped or unreported |
| `update_failed` | optional `true` | the staged build failed to start in this core, so `start` takes the active one (4, 11.1); absent otherwise |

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
- `gpu: "verified"` on a row needs a card of the kind its evidence was recorded on in this list. Evidence recorded on another card keeps the row `verification_pending` on this host. The same installation and launch checks apply to both statuses.
- `unified: true` means the card shares system memory. Its `total_bytes` is what the OS lets the GPU use, and the page shows no discrete-GPU split.
- `available_bytes` is null when the OS gives no free reading. `total_bytes` is 0 when the OS gives no total reading, and the page then shows the card's name without memory. Unknown never counts as enough memory.

`gpu_memory` stays as it is for the fit estimate (local-models.md, Catalogue and hardware fit).

### 2.3 Placement (`$defs/placement`, `$defs/engine_placement`)

A placement is `{devices, tensor_parallel}`. `devices` lists device ids in the engine's rank order; an empty list is the CPU. `tensor_parallel` is the number of ranks for vLLM and null for an engine without that setting. A request has at most 16 devices, each once.

`requested` is the placement saved in the engine's profile. `effective` is what the running engine reports, null while it is stopped or when it reports nothing. Core never fills `effective` from the request.

`refusal` explains a requested placement that core will not start:

| `code` | When |
| --- | --- |
| `unknown_device` | an id is not in `devices` now |
| `backend_unsupported` | a chosen device does not list the backend of this row in `backends`, or the adapter cannot honour a device selection. This also covers a set of cards of different kinds |
| `tensor_parallel_unsupported` | the engine has no tensor-parallel setting and more than one device was asked |
| `device_count` | a non-empty device list whose count differs from `tensor_parallel`; it does not apply to the empty list |
| `no_cpu_path` | the device list is empty and the row has `cpu_fallback: false` |
| `shards` | the model cannot be split into that many ranks ([vLLM parallelism](https://docs.vllm.ai/en/stable/serving/parallelism_scaling/)) |

### 2.4 Row refusals (`$defs/engine_refusal`)

| `code` | When |
| --- | --- |
| `no_adapter` | core has no adapter for this engine yet; the `engine` action refuses it. From 24-B no row of section 3 has it (11.1) |
| `unsupported_system` | ADE knows no build of this engine for this platform |
| `no_package` | the backend is known, but ADE has no reviewed package for it yet, or vLLM has no downloadable package and neither an active nor a staged build |
| `incompatible_glibc`, `amdgpu_unavailable`, `kfd_access`, `render_node_access` | the host misses a prerequisite of the vLLM ROCm package (local-models.md, vLLM ROCm qualification package). Linux Strata HIP also requires amdgpu and access to /dev/kfd |

## 3. Routing per platform

| Platform | Engine | Backend | CPU path | Status today | Order |
| --- | --- | --- | --- | --- | --- |
| `linux-x86_64` | vLLM | `rocm` | no: the ROCm build of vLLM has no compiled CPU part, so it cannot serve without a card | GPU verification pending for an active or staged build, otherwise `no_package` after prerequisite checks | 2 (this issue) |
| `linux-x86_64` | Strata | `hip` | no | GPU verification pending, subject to amdgpu and kfd access | 1 |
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

`local_models.action` with `{action: "engine", engine, backend, command}`. `engine` is `strata` or `vllm`; Ollama and llama-server keep their own actions. `backend` is required and names the row, a value of `engine_backend`: Strata on Windows has a `hip` and a `cuda13` row. `command.kind` is `install`, `cancel_install`, `start`, `stop` or `rollback`. `start` takes `model`, a reviewed catalogue name, an optional `placement` and an optional `retry_failed`; without a placement, core uses the saved one, or the default in 11.2 when there is none.

`start` first starts the staged build of the row when there is one, except for a failed update in this core. When the staged build does not become ready, core starts the active build again, keeps it active and reports the failure in the row's `failure`, as `start_managed` does (local-models.md). On the next Run after a failed update the active build starts, even after Stop. A different staged package can start normally. `retry_failed: true` starts the failed update once more, when the person asks for it: the event is a start that failed because another program held the card's memory, after which a good version would stay unused until core restarts. When it becomes ready it is the active build; otherwise the active build starts again and the package stays marked. Without a staged build, `start` starts the active build. A `start` while the row's server runs leaves it as it is when the same model and placement run and no build is staged, as `start_managed` does; otherwise vLLM changes it through `apply` (5.1) and Strata stops it and starts again.

The page offers the `engine` action only when the snapshot has `engines`. An older core does not know the action and answers with an argument error, not `unsupported`.

Until the adapter of an engine exists, core answers every command for it with `unsupported`, `details: {what: "local_engine", engine, backend}`, and the row carries `refusal: {code: "no_adapter"}`. A command never changes the store or the profile before the adapter accepts it. With an adapter, the action returns the snapshot, as the other actions do, and the adapter's own errors follow local-models.md.

## 5. Shared serving types (`runtime_packages::serving`)

The Strata bridge (#50) named these types; the shared module keeps the names, and Strata uses them from 27-A (5.2).

- `GpuStatus`, `GpuProfile`: the per-platform GPU status of section 3. A status changes only with its live evidence.
- `EffectiveBackend {platform, backend, variant, gpu}`: the reviewed build of the attested instance.
- `ModelReadiness` (`ready`, `unloaded`, `unknown`) and `Telemetry {backend, model, readiness, devices}`.
- `ServingError`: `invalid_settings`, `runtime`, `gpu_memory_shortage`, `gpu_memory_unknown`, `engine_mismatch`, `not_serving`, `request`, `interrupted`. The two memory refusals are those of 5.1; their wire codes are in 11.3 and their words in 11.6. An adapter reports its own failures as these: Strata's management requests as in 5.2.
- The answer reader: server-sent events of `/v1/chat/completions`, with proxies and redirects disabled. It accepts a chunk that ends anywhere, also inside a character, and hands each piece to the caller as it arrives, in order: `AnswerDelta::Text`, `AnswerDelta::ToolCall` with one element of `delta.tool_calls` for the engine's parser (20-A), or `AnswerDelta::Finish` with the `finish_reason` of a choice. A null `delta` or `tool_calls` counts as absent. The adapter reads `Finish`: `length` means the token limit cut the answer, and the adapter reports it as cut, never as complete. An error event (an `event: error` field or an `error` key in the data), an event over 1 MiB, invalid JSON, 120 s of silence or an end before `[DONE]` is `interrupted`; a partial answer is never complete. The reader is built for one choice: ADE never requests several answers.

Every serving adapter keeps the rules of the Strata bridge (local-models.md, Strata serving bridge, Two processes and Stop and recovery):

- Core starts the server through `Supervisor` (`Supervisor::start_in` where the server resolves its modules from its package), so the server and every process it starts belong to the recorded tree of the engine's slot.
- Start first settles what an earlier core left in the slot (`Supervisor::recover`), then writes the profile. When it cannot prove that the old tree is gone, start is refused and the saved profile stays as it was.
- On macOS recovery never ends a survivor by its PID.
- Every launch gets a new private runtime folder.
- When changed settings fail to start, core writes the previous settings back and starts them again.
- Telemetry and answers need the live process that core owns (`Supervisor::owns_live_root`): once it has exited, both fail before they reach any server it left behind.

### 5.1 vLLM serving (20-B)

`runtime_packages::vllm::serving` serves one saved profile from the `vllm` slot of the package store. The `engine` action calls it from 24-B, behind the refusals of 11.2.

- **Profile.** One owner-only file, `profile.json` in the slot, holds the catalogue name, the model folder and the requested placement (2.3). The caller checks the placement first and hands the adapter the tensor-parallel size and the device mask of 20-A. Start writes the profile after recovery and before the launch, so a refused start keeps the saved one. Start reads the slot's inventory first: with neither a staged nor an active build it returns `runtime` (`package_missing`) and writes no profile.
- **Launch.** Core starts the package's entrypoint through `Supervisor::start` with the arguments and variables of 20-A and a port on IPv4 loopback that core picks. The environment is explicit: nothing is inherited apart from `PATH` on Linux and macOS and `SystemRoot` on Windows. The API key is new for each launch and reaches the server only through `VLLM_API_KEY` [vllm-key]; it stays out of arguments, files and errors. Every launch gets a new private `state/runtime-<id>` folder in the slot for `HOME`, `VLLM_CACHE_ROOT` and `VLLM_CONFIG_ROOT` [vllm-envs], and older folders are removed once the new launch is ready.
- **Card memory.** Event: a launch without a limit takes nearly all of a card, and the desktop, a browser or a game opened later finds no free memory. Before each card launch core reads the total and free memory of every chosen card. At the start 4 GiB are kept free on a card with a screen and 1 GiB on a card without one by default, and the person changes both (11.4), counted from what is free at that moment, so the memory of other programs stays theirs. This holds for the start: an unusual request can take part of it later. The words of 24-B say "kept free at the start" and promise no more.
  - *Screen.* On an AMD card every connector has to read `disconnected`; `unknown` and an unreadable state count as a screen, the card's own writeback output does not count [drm-status]. A monitor that sleeps can read as disconnected (my inference), so the boot card counts as one with a screen while it has a connector [boot-vga]. On an NVIDIA card nvidia-smi has to report `display_active` as `Disabled` [nvml-display].
  - *Share.* For each card the share is (free − what is kept free − 0.5 GiB) ÷ total, rounded down to four decimals. The 0.5 GiB are for what vLLM allocates before it starts to count [vllm-share]. vLLM takes one share for all its cards, so core passes the smallest as `--gpu-memory-utilization`. That share has to hold the need below on the smallest card too, so a larger card must have enough free memory to offer it: a need of 13 GiB on a 16 GiB card asks a 24 GiB card with a screen for 23.25 GiB. vLLM sizes its cache by the share. It limits PyTorch after the warm-up too, but by the memory that is physically free then, down to 1 GiB on ROCm and 0.5 GiB on CUDA, and has no setting for that limit [vllm-torch-limit].
  - *Context.* `--max-model-len auto` goes with the share: vLLM then serves the longest context that fits, where without it a cache too small for the model's full context ends the launch [vllm-auto]. Core keeps the `max_model_len` that `/v1/models` reports with the running launch, since it can be far below the model's own. No short context is refused; the row carries it as `served_context` (11.5), and the page shows it (11.6).
  - *Need.* Each card needs its part of the weights, of the cache for 4,096 tokens and 4 GiB to work [vllm-work], and beside that what is kept free at the start: the 4 or 1 GiB above, or vLLM's own margin when it is larger, 3 GiB on ROCm and 1 GiB on CUDA [vllm-margin]. The 0.5 and 4 GiB are estimates until the first run on a card replaces them.
  - *Refusals.* `gpu_memory_shortage {device, required, required_is_estimate, available, total}` names the card that lacks the most; `required` includes what is kept free at the start, and while `required_is_estimate` is true the words say "about" before it. `gpu_memory_unknown {device}` names a chosen card without a reading. When `required` is more than the total memory of a card, `apply` and `rollback` refuse before the running server is stopped. The free memory counts only once that server has given its own back, so it is read after the stop, again for each launch and before the profile is written. The amdgpu driver gives the memory back after the process has ended: a work queue frees the buffers, and the card wipes each one before it leaves the count [kfd-release]. So for 5 s after a server of this slot has ended, core reads again every 200 ms: a shortage until it passes, while the total memory is enough, and a passing reading until the share has not grown for five readings in a row, one second, since a smaller share would shorten the context for the whole run. The 5 s, the 200 ms and the one second are guesses until the first run on a card.
  - The CPU path passes neither argument, since vLLM reads the same share there as one of the system memory [vllm-cpu-share]. Only Linux reads the cards today, so a card launch elsewhere is `gpu_memory_unknown`.
- **Sockets.** vLLM opens its ZeroMQ sockets at `ipc://$VLLM_RPC_BASE_PATH/<uuid4>`, a name of 36 characters [vllm-ipc], and Python's `multiprocessing` makes its sockets in a folder under `TMPDIR` [py-mp]. A Unix socket path holds at most 107 bytes on Linux and 103 on macOS, without the terminating NUL [unix-7] [macos-un]; the core socket keeps the same limits (platform.md 2.1). The slot folder in a data folder of normal length is longer than that: `…/runtimes/vllm/state/runtime-<32 characters>/<uuid4>` is about 123 bytes. So each launch also gets a short private folder, `v` and six hexadecimal digits, in the platform's runtime folder (`AdeDirs::runtime`, platform.md 2.1), and `VLLM_RPC_BASE_PATH` and `TMPDIR` name it. Start refuses with `runtime` (`process`), before it writes the profile, when the platform has no absolute runtime folder or when that folder and a name of 36 characters exceed the limit of the host. vLLM has no Windows build (section 3), so Windows checks no limit. The folder ends with its launch: stop removes it once the supervisor has proved the tree gone, a launch that fails removes its own once the supervisor has proved that tree gone and cleared its record, and a launch that becomes ready removes every other such folder. Event: the review of 20-B found that the slot folder left no room for these sockets, and the fake server opened none.
- **Readiness.** vLLM loads the model before it answers, so a launch is ready when `/v1/models`, read with the key, lists the catalogue name (20-A). A reply that lists only other models fails readiness at once, since another server answers on that port. A root that exits, or ten minutes without readiness, fails it too.
- **Staged build and rollback.** `start` launches the staged build when the slot has one, and the supervisor makes it active only once it is ready. When it does not become ready, core starts the active build again with the same profile and returns the failure of the staged build (section 4). `rollback` first reads the slot's inventory: without a previous build it returns `runtime` (`package_missing`) and the server keeps running untouched. A model over the total memory of a card is refused next (Card memory). Then it stops the server and starts the previous build the same way: it becomes active once it is ready, and otherwise the active build starts again.
- **Changed settings.** `apply` refuses a model over the total memory of a card first (Card memory). Then it reads the saved profile, stops the server and starts the new profile. When it does not start, core stops whatever runs, since a staged build that fails brings the active build back with the new settings (section 4). It then writes the profile it read back, or removes the new one when none was saved, and returns the first failure. Only settings that ran in this core start again, on the active build. With no launch in memory, after a core restart or a stop, nothing starts: the saved placement has not been checked against the host's cards (2.3), so the next start with checked settings uses it.
- **Stop.** The tree ends with the supervisor's proof; vLLM drains on the terminate signal. Recovery, the record and the macOS rule are those of section 5.
- **Telemetry and answers.** Both need `Supervisor::owns_live_root`. Telemetry reads `/v1/models` and reports the effective backend: `cpu` on the CPU path and the row's backend on a card launch, the build's version as the variant, and the GPU status of section 3. vLLM reports no device sensors, so `devices` is empty. An answer posts the catalogue name with `stream: true` and reads it with the shared reader and the answer builder of 20-A. A stream that ends before `[DONE]` is `interrupted`, also right after a finish reason.
- **CPU API path.** A placement without devices on a row with `cpu_fallback` runs the same launch with `VLLM_TARGET_DEVICE=cpu` and empty masks (20-A), and answers through the same API. No vLLM row has one today: the `linux-x86_64` `rocm` row has `cpu_fallback: false` (section 3), so an explicit empty device list is `no_cpu_path` (2.3). Event: the package run of 20-B started the ROCm build on the CPU with every setting of this section, and the engine's own output showed that the build has no compiled CPU part.

Hosted Linux, macOS and Windows jobs run the adapter against a fake package with real processes: start, answers, a crash, a core restart, a staged build that fails, rollback, changed settings and stop. In those jobs the fake server binds a real Unix socket with a name of 36 characters in the short folder, under a data folder where the slot folder would exceed the limit. They load no weights. The upstream Linux CPU smoke job of the vLLM package workflow runs this adapter against a real vLLM, the separate `0.34.0+cpu` build that job installs: an ignored case installs a build through the store whose launcher only runs that vLLM, the adapter starts it with its own arguments and environment and the tiny model of the CPU smoke, waits for readiness with the key, reads one answer and stops the tree. The CPU build's own variables, such as `VLLM_CPU_KVCACHE_SPACE`, are set in that launcher and not by the adapter. The first answer of the ROCm package comes with its GPU evidence on a real card, through the ignored `real_` test.

### 5.2 Strata layer split and the shared types (27-A)

`runtime_packages::strata::split` turns a requested placement (2.3) into the card fields of one Strata run configuration. It takes the host's device list, the engine's card order, the exact pack, the model's layer count and the run configuration as values, so hosted CI proves each plan and each refusal on fixtures without a GPU. Part 27-B puts the plan into the serving profile, with migration and rollback; until then no Strata launch reads it.

- **Layer split.** Strata cuts the model's layers into contiguous ranges, one per card. The first card runs the first layers, and the last card, the Main card, also runs the output head. This is pipeline parallelism, so the cards need no peer access [strata-multi-gpu "How the split works"]. One engine drives one make of card, so a split never mixes makes [strata-multi-gpu "Not supported"].
- **Capability per pack.** The split is a capability of an exact pack, named by the SHA-256 of its engine archive. The Linux `hip` pack (RX 7900) has it [strata-amd "Two cards in one run"]. **[owner]** The Windows `hip` pack is another archive, not the build of the Linux pack, and #27 allows a split only for the layout it names, so the Windows pack has no split until a confirmation names one. The macOS `metal` pack has one unified GPU and no split. A new pack states its own capability; it never takes one from an older pack with the same backend.
- **Plan.** The run configuration is read first: it has to be a JSON object, otherwise `invalid_settings`, and its `backend`, when present, has to be the pack's, otherwise `engine_mismatch`. Then the placement is checked in the order of 20-A, and the first refusal of 2.3 is returned:
  1. `unknown_device`: an id is not in the device list.
  2. `backend_unsupported`: a card does not list the pack's backend. Cards of two makes cannot all list it, so they end here. In a split, a card with `unified: true` ends here too: Strata does not count built-in graphics beside a card with memory of its own [strata-multi-gpu "Which cards count"].
  3. `tensor_parallel_unsupported`: the request names a `tensor_parallel` value, or more than one card on a pack without the capability. Strata has no tensor-parallel setting.
  4. `device_count`: a card is named twice, or the request names more than 16.
  5. `no_cpu_path`: the list is empty. No Strata row has a CPU path (section 3).
  6. `shards`: a split with fewer than 3 layers per card. Strata's own placement asks for at least 3 layers on each card [strata-multi-gpu "Unequal cards under auto"].
  7. `unknown_device`: on a pack with the split, one card included, the card order is unknown or does not list a chosen card, so the engine's number of that card is unknown (Card order).
- **Memory.** The memory check of a split belongs to 27-B. The general rule stays: unknown memory never counts as enough (2.2).
- **Card order.** Strata v0.2.33 numbers AMD cards as HIP numbers them. On Linux its setup counts the GPU nodes of the kernel's KFD topology in node order, built-in graphics included [strata-amd-gpus], and its server hands the run configuration's `gpu` to `HIP_VISIBLE_DEVICES` as it is [strata-hip-visible]. So the plan takes that order as a value of its own: the device ids of the KFD GPU nodes in node order, CPU nodes skipped. A card's number is its position in that order, never its place in the device list, which follows the platform's DRM numbering. The two orders can differ: built-in graphics can stand at different places in them, and a card of the device list can be missing from the KFD topology. On a pack with the split every written number comes from the card order, for one card too, and an unknown order or an order without a chosen card is refused (Plan, step 7). Built-in graphics that the plan refuses in a split still takes its number in the card order. A pack without the split writes no card number and needs no order. Reading the order from `/sys/class/kfd/kfd/topology/nodes` belongs to 27-B. The first card of the request is the first stage and the last is the Main card. Event: review of 27-A found that the equality of the DRM and KFD orders was an inference that no source confirms.
- **Run configuration.** For a split the plan writes `"gpu"`, the card numbers in the request's order, `"gpu_order": "as_given"` and `"layer_split": "auto"`, and removes `"gpu_roles"`. `as_given` keeps Strata from moving the faster card last, so the engine runs the cards in the requested order [strata-multi-gpu "Card order with auto"]. Without `gpu_roles` the file names the cards once; Strata would follow `gpu` anyway when the two disagree [strata-multi-gpu "Main, Helper, Off"]. For one card on a pack with the capability the plan writes `"gpu"` with that card and removes `gpu_order`, `layer_split` and `gpu_roles`. On a pack without it, one card leaves the run configuration as it is. Every other field stays as it is.
- **Source revision.** The plan keeps the SHA-256 of the run configuration it checked. Writing reads the run configuration again and refuses with `invalid_settings` when the digest differs, so a plan never lands on a file that changed after the check. Event: Strata's own app and `strata launch` edit the same run configuration ([strata-multi-gpu "Main, Helper, Off"]), and the owner host refuses a launch whose source changed after its plan (local-models.md, Plan and execute).
- **Profiles.** The named split layout is two RX 7900 XTX on the exact Linux `hip` pack, GPU verification pending. Only live evidence of that layout on that pack changes its status. Any other set of cards that passes the plan can start and says "Not yet tested on this card".
- **Shared types.** Strata uses the types and the answer reader of section 5. A management request that passes its deadline is `runtime` with `readiness`; any other failure of a management request (no answer, not version 1, a refusal) is `runtime` with `process`. Strata's own reason stays out, since its sentences can name local paths. The `engine` action reports them as it did before (11.3). An answer that ends with `finish_reason: "length"` is `interrupted`, since the token limit cut it.

Hosted Linux, macOS and Windows jobs prove the plans on fixture device lists: two and three cards of one make, numbers from a card order that differs from the device list, with built-in graphics at different places, a card the order lacks and an unknown order refused for a split and for one card, one card, the Windows pack refusing a split, each refusal of the list, the written fields and a changed source. They start no engine. A named layout on real cards is live evidence and waits for the hardware.

## 6. Wire and store

`local_models.schema.json` adds to `view` the optional `engines` and `devices`, and to `action` the `engine` variant, with `$defs` `engine_id`, `serving_engine`, `engine_platform`, `engine_backend`, `engine` (whose optional `progress` and `failure` reuse `managed_install` and `managed_failure`), `engine_refusal`, `device`, `placement`, `engine_placement`, `placement_refusal` and `engine_command`. `local_models.valid.json` and `local_models.invalid.json` carry an example of each; the three `details` come as error answers in the valid examples and as `details` alone in the invalid ones. Part 24-B adds `engine_failure`, `gpu_memory_refusal`, `gpu_kept_free`, `engine_unsupported_details`, `engine_placement_details` and `engine_model_details`, the row's `served_context` and the view's `gpu_kept_free` (section 11). `wire/local_models.rs` gets the matching types, and `ui/src/ipc/wire.generated.ts` is regenerated from the schema.

Nothing new is stored by this part; 24-B saves the two settings of 11.4 with the other preferences. The requested placement lives in each engine's profile (20-B for vLLM, 26-B for the controls).

## 7. UI

The Engines block owns the page (#24). It shows the rows of section 2.1, devices of 2.2, the pending label of 11.6, a refusal as one line, and requested and effective placement side by side when they differ. A GPU-only row offers accelerated Install or Run as its package state allows. A pending row with a CPU path offers that path. llama-server keeps its own actions. Roll back for Strata and vLLM is available through the core API.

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

- R1. A device id that changes after a driver update or a slot move makes a saved placement point at a missing card. The request then gets `unknown_device` and the owner chooses again; core never substitutes a card for a saved or explicit placement.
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

Read on 2027-01-02 at Strata v0.2.33, the release of the pack's engine archive (`strata.rs`, `ENGINE_RELEASE`). The two documents were first read at v0.2.42, and the sections cited above read the same at v0.2.33. Where the releases differ and it matters here:

- v0.2.42 `docs/MULTI_GPU.md` adds that a layer split has no fixed card cap; v0.2.33 does not say so. The ceiling of 16 is that of 2.3 alone.
- v0.2.42 `amd_gpus` leaves out a card whose render node a container does not pass and keeps its number for the cards after it; v0.2.33 does not. The numbering above is that of v0.2.33.

- [strata-multi-gpu] Strata v0.2.33 [`docs/MULTI_GPU.md`](https://github.com/Niko1221/Strata/blob/v0.2.33/docs/MULTI_GPU.md): the layer split, the run configuration fields `gpu`, `gpu_roles`, `gpu_order` and `layer_split`, card order, which cards count and what is not supported.
- [strata-amd] Strata v0.2.33 [`docs/AMD_HIP.md`](https://github.com/Niko1221/Strata/blob/v0.2.33/docs/AMD_HIP.md): two AMD cards in one run, `"backend": "hip", "gpu": [1, 0]`, and card detection.
- [strata-amd-gpus] Strata v0.2.33 [`terminal/setup.py`, `amd_gpus`](https://github.com/Niko1221/Strata/blob/v0.2.33/terminal/setup.py#L5449-L5492): the AMD cards numbered as HIP numbers them, the GPU nodes of the KFD topology in node order, CPU nodes skipped, integrated GPUs listed too.
- [strata-hip-visible] Strata v0.2.33 [`terminal/serve/server.py`, `hip_visible`](https://github.com/Niko1221/Strata/blob/v0.2.33/terminal/serve/server.py#L4253-L4266) and [`child_env`](https://github.com/Niko1221/Strata/blob/v0.2.33/terminal/serve/server.py#L4451-L4452): on Linux the engine's `HIP_VISIBLE_DEVICES` is the run configuration's `gpu`; on Windows an integrated Radeon that HIP enumerates is device 0 and moves the discrete card to 1, as [`engine/src/core/device_main.cpp`](https://github.com/Niko1221/Strata/blob/v0.2.33/engine/src/core/device_main.cpp#L46-L48) says too.

## 11. Part 24-B: rows from core, the `engine` action, memory refusals and the memory kept free at the start

Task ADE-24, part B, 2026-12-25. This section binds 24-B; the code follows it after review. New core code goes into `local_models/engines.rs`. Sections 1 to 9 still hold; this section says what 24-B adds to them.

### 11.1 Rows from core

- From 24-B every snapshot carries `engines`: one row for each engine and backend of section 3 on this platform, in the order of that table, also those that cannot run here, with their `refusal`. The page groups the rows itself (section 7). Core follows the table as it stands in `main` when the code merges.
- `cpu_fallback`, `gpu` and the platform part of `refusal` (`unsupported_system`, `no_package`) come from section 3, which core keeps as one list beside the `GpuProfile` of each platform (section 5). The vLLM ROCm row adds the first prerequisite of its qualification package that the host misses (`incompatible_glibc`, `amdgpu_unavailable`, `kfd_access`, `render_node_access`; local-models.md, vLLM ROCm qualification package). Linux Strata HIP checks amdgpu and kfd access. ROCm requires read and write access to a render character device whose sysfs driver is amdgpu. For vLLM ROCm, after its prerequisites, an empty slot reports `no_package` because the qualification profile pins no download.
- Strata and vLLM rows read their engine's slot: `install` and `version` from the package store (`installing` while an install of the row's build runs, `staged`, `installed` for the active build), `process` from the supervisor's `ProcessState`, and the rule of 2.1 for the two rows of one slot. `progress`, `failure`, `transition` and `model` are the `engine` action's own state, in memory for the lifetime of the core, as for the managed runtime. `placement.requested` is the saved profile of the vLLM slot; `effective` stays null, since vLLM reports no devices (5.1, Telemetry). Strata's profile has no placement, so its rows have none. While a replacement starts, `model` names the incoming model and `process` may still describe the outgoing server. The page shows the transition in place of the process status, so the incoming model is shown as starting.
- A Strata or vLLM row that reads its engine's slot carries `startable_models`: the catalogue names of the engine whose folder `runtimes/<slot>/models/<name>` passes the test that `start` makes of it, `run-config.json` as a regular file for Strata, and readable weights and configuration for vLLM. Core reads the folders at its start and on `refresh`; a snapshot reads none. The page offers only those models, and Run only when there is one; with exactly one its name stands where the list would be, and with none one line says so. Without the field, from an older core, the page offers every catalogue model of the engine. Event: Run on a fresh install, where no model is on the disk, is refused as `invalid_argument`.
- Ollama and llama-server rows show what `managed` and `llama` already report: install, version, process, progress and failure. Their actions stay their own (section 4).
- `update_failed: true` stands on a Strata or vLLM row while an active build exists, the staged build is the one core marked after a failed start (11.2), and no command of the engine runs. `failure` cannot stand for it: a Stop or the next command clears the failure and the row reads `installed` again, while the mark stays and `start` still skips the build. That is when the page has to offer the retry.
- A row with a `refusal` still shows its install state, so a build that an earlier core installed stays visible.
- `no_adapter` goes: Strata and vLLM have their adapters, so core sends it for no row of section 3. The code stays in the schema for an engine added later (R2).
- No row becomes `verified` in this part. `gpu_memory` keeps the readings.
- `devices` is the platform's device list of 2.2 (26-B), in the order the platform reports it. Core reads it together with `gpu_memory` and the cards, when it connects and on `refresh`; a snapshot reads none, so a card added or removed shows after the next `refresh`.
- Until core has read the list once, the snapshot has no `devices`, and the page shows no device block, since it cannot tell yet. After the first reading the snapshot always carries `devices`, and `devices: []` means the platform read no card: the page says «Видеокарты не найдены» / "No GPUs found". An older core omits it as well.

### 11.2 The `engine` action

Core answers `{action: "engine", engine, backend, command}` in this order. Each refusal returns an error and changes nothing: not the store, not the profile, not the supervisor and not the row's `failure` or `transition`. The `details` of `unsupported` follow `$defs/engine_unsupported_details`.

1. Section 3 has no row of `engine` and `backend` on this platform: `unsupported`, `details: {what: "local_engine", engine, backend}`.
2. The row has a `refusal`: `unsupported`, `details: {what: "local_engine", engine, backend, refusal}` with its code (2.4).
3. Install proceeds to the busy check and installer. For Start or Roll back an explicit placement wins, then a saved one. With neither, a CPU-capable row takes the CPU path. On Linux core checks for a compatible card and selects one with the most total memory, using one rank for vLLM. The row shows the requested vLLM device id or its name when known. Strata checks for HIP availability on Linux and the native backend chooses the actual device. The bridge takes no device list. A valid explicit selection for Strata is refused with `backend_unsupported` before the running model is touched. The page sends no selection. On Windows and macOS Strata uses its native backend without a device list. A missing compatible device prevents a Linux launch.
4. A placement that 2.3 refuses, the explicit, saved or default one: `invalid_argument`, `details: {pointer, what: "placement", engine, backend, refusal}` with its code (O-3, `$defs/engine_placement_details`). `pointer` is `/command/placement` for a given placement and `/command` for a saved or default one, since the protocol names the argument of every `invalid_argument` (core-ipc 2.9). Core checks a placement against the cards that the platform reads for that launch, the same list the vLLM adapter reads for its card memory (5.1), not against the `devices` of the last snapshot, which can be older. Both use the ids of 2.2. So `unknown_device` means a card that the platform does not read now.
5. Another command of the same engine runs: the `busy` answer of the other actions. `stop` and `cancel_install` skip this step (below). Then, for a `start` with `retry_failed: true`, there is an active build and the staged build is the marked one; otherwise (nothing marked, another build staged since, or no active build): `invalid_argument`, `details: {pointer: "/command/retry_failed"}`.
6. The adapter: the Strata bridge (local-models.md, Strata serving bridge) for `strata`, `runtime_packages::vllm::serving` (5.1) for `vllm`. `install` stages the reviewed Strata build through the package store. vLLM has no downloadable package. The action returns the snapshot. A command that the adapter refuses, or that fails later, sets the row's `failure`; `transition` shows it while it runs. A model lives in the slot's `models/<catalogue name>` folder, `runtimes/<slot>/models/<catalogue name>` under ADE's data directory (local-models.md, Inventory); a Strata model keeps its run configuration, `run-config.json`, in the same folder. `install`, `rollback` and a new build never touch that folder. A failed staged launch with an active build keeps the first failure and the active version on the row. Core remembers that exact package until the core restarts when the attempt to spawn its server fails, the server fails with a process or readiness error, or Strata's control program fails to plan the start. The latter includes a process error, invalid protocol, timeout or an engine outside the tuple. A control refusal can concern the model or profile and leaves the package eligible. A valid plan by itself does not count as a launch. Memory checks, invalid settings, a busy port or slot, recovery or storage refusals, Stop and Cancel leave the package eligible. An exit during readiness reports `readiness`, even if the server ran out of memory after the checks. Core cannot infer the cause of that exit. After a failed update, Run uses the active build even after Stop; only a `start` with `retry_failed: true` launches the marked build again, and a retry that fails, is stopped or is refused before the launch keeps the mark. A retry that fails or is refused before the launch reads as a failed update on the row, `staged` beside the active version with its cause. With no active build every Run tries the staged build again until it starts. Strata keeps the settings of its last start in memory only, so its `rollback` after a core restart, before any start, answers `invalid_argument`, `details: {pointer: "/command", what: "model", engine, backend}`.

`stop` and `cancel_install` skip steps 2 through 5. They start nothing, so whatever an earlier core or the `real_` test left running can always be stopped, also while another command of the engine runs:

- `stop` while a `start` or `rollback` waits for readiness ends that start as `stop_managed` does (local-models.md, Core IPC): core stops the child as an ordinary stop does, reports no failure and leaves nothing running. The waiting command ends without a `failure`, and `transition` goes. `stop_start` in `local_models/managed.rs` does this for managed Ollama today.
- `cancel_install` while an install of the row runs cancels it, as for the managed runtime: download or extraction stops before publication, and the row's `failure` is `cancelled`. Without a running install it changes nothing and returns the snapshot.

The ignored `real_` test still starts the adapter directly. Hosted CI uses pending Linux routes, fake cards and packages. A separate test profile exercises the adapters on synthetic CPU paths. Product code cannot set that profile.

### 11.3 Memory refusals on the wire

`gpu_memory_shortage` and `gpu_memory_unknown` of `ServingError` (section 5, 5.1) become two codes of the row's `failure`. `$defs/engine_failure` is a `managed_failure` or a `gpu_memory_refusal`:

| `code` | Fields | When |
| --- | --- | --- |
| `gpu_memory_shortage` | `device`, `required`, `required_is_estimate`, `available`, `total` | a chosen card has too little free memory (5.1, Refusals) |
| `gpu_memory_unknown` | `device` | a chosen card has no reading (2.2); only Linux reads cards today, so every card launch of vLLM elsewhere gets it |

- `device` is the card's id (2.2). The shortage names the card that lacks the most.
- `required` is what has to be free on that card, with what is kept free at the start (11.4). `total` is the card's total memory. All three numbers are bytes.
- `available` is the free memory that the refusal was decided on, and it depends on when that was (5.1, Refusals):
  - When `required` is above the card's `total`, `apply` and `rollback` refuse before the running server is stopped. `available` is then what is free beside that server, which still holds its own memory.
  - Otherwise the check comes after the stop, once the old server gave its memory back, and again for each launch. `available` is then the last reading of that launch, taken after the old server's memory came back.
- `required_is_estimate` is true while the working memory and the memory before the snapshot (5.1, Need) are estimates. Today it is always true.
- A refused `start`, `apply` or `rollback` sets the refusal as the row's `failure`, and the action returns the snapshot, as the other adapter failures do (section 4). When the refusal comes before the stop, the running server keeps running (5.1, Refusals). `failure` goes when the next command of the row succeeds.
- `managed.failure` of Ollama and the failures of llama-server keep their codes; only engine rows carry these two.

The other errors of the two adapters (section 5 and local-models.md, Strata serving bridge) map to codes that exist, since the page has nothing else to say for them:

| Adapter error | On the wire | Why |
| --- | --- | --- |
| `runtime {failure}` | the row's `failure` with that `managed_failure` code | the package store and the supervisor already speak these codes |
| `invalid_settings` | `invalid_argument`, `details: {pointer, what: "model", engine, backend}` (`$defs/engine_model_details`), where `pointer` is `/command/model`, or `/command` for a `rollback`, which names no model; nothing changes | the model is not a reviewed catalogue name, or its folder lacks readable weights or configuration; core finds it before it writes the profile |
| `engine_mismatch` | the row's `failure`, `process` | the active build cannot run what the profile names; the person can only install again |
| `not_serving` during a start | the row's `failure`, `readiness` | another server answers on the port, or none does; the adapters already end such a start as not ready |
| Strata `bridge`: `process`, `protocol` or `refused` | the row's `failure`, `process` | the management process failed or refused; its own reason stays out of the wire, since its sentences can name local paths |
| Strata `bridge`: `timeout` | the row's `failure`, `readiness` | no answer in time; the row's `process` shows what runs after recovery |
| `request`, `interrupted`, `not_serving` for an answer | none | they belong to answers, which the `engine` action does not send |

### 11.4 The memory kept free at the start: a setting

Development, 2026-12-24: The person chooses how much card memory is kept free at the start. The defaults stay those of 5.1. Two entries of the settings registry (core-ipc 20):

| Id | Scope | Kind | Values | Default |
| --- | --- | --- | --- | --- |
| `gpu_kept_free_with_screen_gib` | app | integer | 0 to 64 | 4 |
| `gpu_kept_free_without_screen_gib` | app | integer | 0 to 64 | 1 |

- The unit is GiB, in whole numbers. A card with a screen, or one that may have one (5.1, Screen), takes the first value; a card without one takes the second.
- 0 leaves only vLLM's own margin, 3 GiB on ROCm and 1 GiB on CUDA, since core keeps the larger of the two (5.1, Need). 64 is the upper limit: a value over a card's total memory makes every start on it a `gpu_memory_shortage`, which the person sees, and nothing is changed silently.
- Where it is stored: with the other preferences in the core's state folder, as `worktree_cleanup_days` (core-ipc 20, 4.4.9). Not in `config.toml`, since an older core refuses to start on a key it does not know, and not in the store, so the store version does not change. An older core ignores it and keeps 4 and 1 GiB. A value that cannot be read counts as the default: one outside 0 to 64 or not a whole number, such as a saved 65, and both values when the preferences file cannot be read.
- Reading them: `settings.get` of either id answers what the next launch takes, through the same reading of the file. A value that counts as the default reads as the default with `configured: false`. When the preferences file exists and cannot be read, `settings.get`, `settings.set` and `settings.reset` of either id answer `unavailable` with `details.dependency: "preferences"` (core-ipc 2.9); a change is not saved, so the other preferences in the file stay as they are. The section «Локальные модели» then shows «Не удалось прочитать сохранённые настройки. Пока их не исправят, модели запускаются со значениями по умолчанию.» / "Could not read the saved settings. Until they are fixed, models start with the default values." in place of the two fields, and the snapshot carries the defaults. The message replaces the fields, and the values they held, whether a reading or a saving got this answer, and no other error of the form shows; the fields come back with the next reading that succeeds, such as the one after a reconnection to core. `preferences` is one of the dependencies of `unavailable` in `common.schema.json`, so this answer passes the schema of protocol 1. Event: with the section open, a reconnection kept the old values editable beside the message, and a saving showed the general error of the form. Event: the first version read a saved 65 as 65 for the section while launches kept 4 GiB free, and left the section empty when the file could not be read.
- When it is used: each card launch reads both values once, before its memory check: `start`, `apply`, `rollback`, and the start of the active build again after a staged build fails. A change is saved at once and holds from the next launch. It never stops, restarts or resizes a running server: vLLM takes its share once, at its start.
- The `reviewed_fit` of a model that vLLM serves (local-models.md, Catalogue and hardware fit) uses the same values, so the page promises no start that core refuses.
- Only the local owner sets and resets them. Every role, session, `ade` caller and paired phone gets `permission_denied`, `owner_only`, as for the cleanup settings (core-ipc 4.4.9). A value outside 0 to 64, or not a whole number, returns `invalid_argument` with `details.expected`. My inference: an agent short of card memory could lower the value and take the memory the desktop needs, as an agent short of disk space could turn the automatic cleanup on.
- The snapshot carries both values in bytes as `gpu_kept_free: {with_screen_bytes, without_screen_bytes}` (`$defs/gpu_kept_free`). The page and a paired phone, which has no `settings.*` grants, read them there. An older core omits it, and the page shows no value.
- «Настройки» shows them in a new section «Локальные модели» (O-4). The line on the page (11.6) links to that section. A paired phone cannot change the values, so it gets no link and reads «Изменить можно на компьютере, в «Настройках».» / "You can change it on the computer, in Settings." instead. Registry words, which come with the registry entries in 24B-4; the descriptions say «ГБ» / "GB", as the page writes card memory, and mean 1024³ bytes, as the page does, so 4 is 4 in both places:

| Id | Label | Description | Effect |
| --- | --- | --- | --- |
| `gpu_kept_free_with_screen_gib` | «Свободная память видеокарты с экраном» / "Free memory of a card with a screen" | «Сколько ГБ оставить свободными для экрана и других программ при запуске модели, от 0 до 64. Уже запущенной модели не касается.» / "GB to leave free for the screen and other programs when a model starts, from 0 to 64. A model that already runs is not affected." | «Действует со следующего запуска модели; запущенная модель продолжает работать.» / "Applies from the next start of a model; a running model keeps running." |
| `gpu_kept_free_without_screen_gib` | «Свободная память видеокарты без экрана» / "Free memory of a card without a screen" | «Сколько ГБ оставить свободными для других программ при запуске модели, от 0 до 64. Уже запущенной модели не касается.» / "GB to leave free for other programs when a model starts, from 0 to 64. A model that already runs is not affected." | the same |

- Today only vLLM counts card memory, so the values apply to vLLM launches. My inference: Strata takes them when its adapter counts card memory.

### 11.5 Served context

`served_context` on a running vLLM row is the `max_model_len` that `/v1/models` reports for the running launch (5.1, Context), in tokens. It is absent while the row is stopped or starting, and when the server reports none, or a length outside the 1 to 16777216 tokens that the schema allows, such as 0. The model's own context is `context_tokens` of its catalogue entry.

### 11.6 Words on the page

The page owns these words in `ui/src/i18n/ru.ts` and `en.ts`. No text has a dash. `{card}` is the device's `name` when `devices` lists its id. Without a name it is the id alone in Russian, since the sentence already says «на видеокарте», and "card `{id}`" in English. Card memory uses the page's format for it, `formatVramSize`, so that 4 GiB reads as 4 and not 4.3.

| Case | Russian | English |
| --- | --- | --- |
| `gpu: verification_pending` | «На этой карте ещё не проверяли» | "Not yet tested on this card" |
| a GPU-only row | «Только на видеокарте» | "GPU only" |
| a row that could run with `startable_models` empty, in place of the model list and Run | «Моделей для этого движка на диске пока нет.» | "No model for this engine is on this disk yet." |
| readiness failure with `gpu: "verification_pending"`, `cpu_fallback: false` and `version: null` | «Движок не запустился на этой карте. Освободите её память и повторите или попробуйте другой движок.» | "The engine did not start on this card. Free its memory and try again, or try another engine." |
| other readiness failures, including a failed update with an active version | «Движок завершил работу или не прошёл проверку запуска.» | "The engine exited or failed its start check." |
| a failed update beside the active version and the original cause, and a row with `update_failed` while nothing runs | «Новая версия не запустилась» | "The new version did not start" |
| `failure` of a failed update while the previous version runs, code `readiness` or `process` | «Новая версия не запустилась. Снова работает предыдущая версия {version}.» | "The update failed to start. Previous version {version} is running again." |
| the same with any other code | the words of that code, then «Снова работает предыдущая версия {version}.» | the words of that code, then "Previous version {version} is running again." |
| the button beside it, on a row with `update_failed` while nothing runs; it sends `start` with `retry_failed: true` | «Попробовать новую версию» | "Try the new version" |
| `staged` on a Strata or vLLM row when no row of the engine has a `version`, a first installation | «Готов к запуску» | "Ready to start" |
| the same row after a press whose start failed, also one refused before the server exists, or one that ends in a command error and leaves the row as it was (then until the next press or a change of the row's install, process, version or failure); the cause stays in the row's alert | «Не запустился» | "Failed to start" |
| llama-server, where it starts (O-5) | «Запускается из строки модели в каталоге.» | "It starts from the model's row in the catalogue." |
| `gpu_memory_shortage` | «Не удалось запустить: на видеокарте {card} должно быть свободно около {required} вместе с запасом, а свободно {available} из {total}. Закройте программы, которые её занимают, или выберите модель поменьше.» | "Could not start: {card} needs about {required} free, the reserve included, and {available} of {total} is free. Close the programs that use it or choose a smaller model." |
| `gpu_memory_unknown` | «Не удалось узнать, сколько памяти свободно на видеокарте {card}, поэтому модель на ней не запускается.» | "Could not read the free memory of {card}, so the model does not start on it." |
| the memory kept free, beside the card rows | «При запуске остаётся свободно: на видеокарте с экраном {with}, без экрана {without}.», then the link «Изменить» to «Настройки», section «Локальные модели», or on a paired phone «Изменить можно на компьютере, в «Настройках».» | "Kept free at the start: {with} on a card with a screen, {without} on a card without one.", then the link "Change", or on a paired phone "You can change it on the computer, in Settings." |
| `served_context` below `context_tokens` | «Контекст: {served} из {model} токенов, больше не помещается в память видеокарты.» | "Context: {served} of {model} tokens, more does not fit in the card's memory." |

- «около» / "about" stands before `{required}` only while `required_is_estimate` is true.
- When `required` is above `total`, closing programs cannot help: the last sentence of the shortage is then only «Выберите модель поменьше.» / "Choose a smaller model."
- No text says «всегда» / "always" about memory: an unusual request can use part of what is kept free later (5.1, Card memory).
- The context line shows only when `served_context` is less than `context_tokens`.
- A placement or model refusal appears with the row that sent the command. A failure after admission appears in `failure`, including when the active server comes back.

### 11.7 What hosted CI proves

- The rows, refusals and commands of each engine natively on Linux, macOS and Windows, on fixtures: each host builds its own rows of section 3 in order, with their refusals and install states. The tables of the other platforms are checked as values on every host. No test returns early on any system.
- Each step of 11.2 refuses with its details and changes neither the store nor the profile; `stop` and `cancel_install` reach the adapter; on pending Linux rows and on the test profile of 11.2 the commands reach the Strata bridge and vLLM against their fake packages.
- A fake shortage and a card without a reading arrive in the row's `failure` with both numbers and the card. Changed kept-free values reach the need and the share of the next launch, a running server is not touched, and values outside 0 to 64 and callers other than the local owner are refused.
- Every new test has been red once on a separate branch that is never merged.
- Screenshots in Russian and English at 390, 1024, 1200 and 1440 px, with the desktop rail open, linked in the pull request when the page is ready and before the last checks.
- No row becomes `verified` from hosted CI (section 3).

### 11.8 Cards

| # | Card | Size | Needs | Acceptance |
| --- | --- | --- | --- | --- |
| 24B-1 | `local_models/engines.rs`: the rows of 11.1 from section 3, the package store and the supervisor; the snapshot sends `engines` | ~500 | this section | each platform: every row of section 3 in order, with its refusal; install, version, process, progress, failure and transition from fixtures |
| 24B-2 | the `engine` action of 11.2 in front of the Strata bridge and `vllm::serving`; the adapter errors of 11.3 | ~550 | 24B-1 | each step refuses with its details and changes nothing; `stop` ends a waiting start without a failure; commands reach both adapters on the test profile |
| 24B-3 | `engine_failure`, `gpu_memory_refusal`, `served_context` and `gpu_kept_free` in `wire/local_models.rs`; the generated wire file | ~250 | 24B-2 | the new examples round-trip; both memory refusals reach the row |
| 24B-4 | the two settings of 11.4: registry, preferences, the need and the share of `vllm/memory.rs`, `reviewed_fit`, `gpu_kept_free` | ~400 | 24B-3 | 11.7, third point. Changes the protected `crates/ade-core/src/supervisor/settings.rs` test by two lines of its default comparison, which fails for a registry entry without one (O-6); no assertion is removed |
| 24B-5 | page: a test for the llama-server row inside its own block, with `llama` and `engines` in one snapshot; the status of an installed row without GPU evidence; where llama-server starts | ~300 | 24B-1 | new cases in `ui/e2e/engines.spec.ts`; the existing cases keep their assertions |
| 24B-6 | page: the memory words, both refusals, the kept-free line, the section «Локальные модели» in «Настройки» and the served context (11.6) | ~400 | 24B-3, 24B-4 | 11.7, screenshots |

24B-1 to 24B-4 make the first pull request (points 1 to 4 of the issue), 24B-5 and 24B-6 the second (points 5 to 7). The page draws the Strata and vLLM card as soon as the snapshot has `engines`, so the first pull request already changes what a person sees. It carries screenshots of Local models with core's real rows, and of the two settings in «Настройки» once they show, in Russian and English at 390, 1024, 1200 and 1440 px, and they are accepted before its merge. The label, description and effect of the two settings come with their registry entries in 24B-4.

### 11.9 Risks and open choices

- R4. A value of 0 on a card with a screen leaves the desktop only vLLM's margin. The description says what the value does, and the default stays 4 GiB.
- R5. The memory check reads the cards only on Linux, so on macOS and Windows every vLLM card launch is `gpu_memory_unknown`. No vLLM card row exists there today (section 3).
- O-2. The issue's release gate, "the day-one release needs a current engine actually serving on each OS", is not among points 1 to 7 of 24-B. My inference: hosted CI proves the rows and commands on fixtures (11.7), the release itself needs the live evidence of section 3, and this part adds no release check in code. Development, 2026-12-25: Confirmed: part B adds no release check in code; the gate stays with the release and does not hold this pull request.
- O-3. The wire answer of a placement refusal (11.2, step 4) has not been fixed before. Recommendation: `invalid_argument` with `details: {what: "placement", engine, backend, refusal}`, so the page can name the code of 2.3; the row's `placement.refusal` keeps showing the saved request. Development, 2026-12-25: Accepted, with `pointer` and `$defs/engine_placement_details` (11.2, step 4).
- O-4. Where the setting lives: «Настройки» → «Локальные модели», a new section of the registry, with a line on the page that points to it. Alternative: the field on the Local models page itself. Recommendation: the registry, since `settings.*`, `ade settings explain` and the owner guard come with it. Development, 2026-12-25: Accepted, with a link from the page and the sentence for a paired phone (11.4).
- O-5. llama-server: one line instead of a button, since its start and stop belong to the model's row in the catalogue (local-models.md, Managed llama-server), and a second button would be a second place for the same action. Recommendation: the line. Development, 2026-12-25: Accepted.
- O-6. The default comparison of the settings registry test fails for any new entry without a default line. Recommendation: allow two lines there, one per new setting. Development, 2026-12-25: Accepted: two lines, and nothing else in that test changes.
- O-7. Two values, by screen, rather than one for every card. A single value would change the default of one of the two kinds of card. Recommendation: two. Development, 2026-12-25: Accepted.

## 12. Local model try record (28-A)

`runtime_packages::workload` defines the core record used by Try and Compare. The same rules apply on Linux, macOS and Windows.

- **Workload v1.** Start a fresh, single-answer text chat. The system message is `Write in plain English. Give only the requested answer.` The user message is `Write a numbered list of twelve ways to save water at home. Give one sentence per item.` Stream one answer with a cap of 256 generated tokens, temperature `0`, seed `42`, no tools or custom stop strings, and request thinking off. Use the engine's model chat template and leave its internal cache policy in place. A change to the workload or its measurement rules requires a new version.
- **Comparison.** The API refuses different workload versions and a pair with one synthetic and one live record. Otherwise it returns both records and typed differences or unknowns for weights, effective context, engine, engine version, backend, card and cold or warm state. `WorkloadIdentity` identifies the same model only when both records have known, equal weights and context. Use the SHA-256 of the weight file, or all loaded weight shards in order for a split model, and the effective context in tokens. A model name or Ollama manifest digest cannot stand in for the weight hash.
- **Time to first word.** Use an injected monotonic clock. Start when the sender has sent the whole request and end on the first decoded piece with nonempty visible answer text. An empty piece, a role alone, or hidden reasoning alone does not count. Whitespace in the visible text field counts. Without a confirmed send boundary or visible text, the time is unknown.
- **Speed.** Divide the engine-reported generated token count minus one by the observed seconds from the first to the last generated piece. A piece of thinking or visible answer text counts, and the record marks whether thinking was observed. Require at least two tokens, a positive interval and evidence that the engine count covers exactly the streamed generation. Missing counts, unstreamed tokens included in the count and unknown coverage leave speed unknown. Use llama-server's `usage.completion_tokens` or `timings.predicted_n`, or Ollama's `eval_count`. Never estimate tokens from text length or the number of pieces. Keep engine timings separately for diagnosis. llama-server reports prompt and generation timings in milliseconds, and Ollama reports total, load, prompt and generation durations in nanoseconds. These use the engine's boundaries and cannot supply the client timings. [llama-server timings](https://github.com/ggml-org/llama.cpp/blob/master/tools/server/README.md#post-v1chatcompletions-openai-compatible-chat-completions), [Ollama chat metrics](https://docs.ollama.com/api/chat).
- **Prompt cache.** Keep the reported count of prompt tokens reused from cache, including zero. Use llama-server's `usage.prompt_tokens_details.cached_tokens` or `timings.cache_n`, and Ollama's `prompt_eval_cached_count`. Leave it unknown when absent. A warm try can reuse the same prompt, which can shorten the time to the first word. [llama-server usage](https://github.com/ggml-org/llama.cpp/blob/b13361/tools/server/README.md#post-v1chatcompletions-openai-compatible-chat-completions), [Ollama chat metrics](https://docs.ollama.com/api/chat).
- **Cold or warm.** Cold is the first try for an observed load of this model on this engine instance, including a try that triggers a confirmed load. Warm is a later try in the same continuously observed load. Restart, unload or model change ends that observation. A readiness probe, residency snapshot or load duration alone cannot establish the try's place in the load, so classify it as unknown when the sequence is missing.
- **Outcome.** `Finished` requires the engine's normal terminal response. `Cut` is the engine's output-length termination and counts in full for timing and speed. llama-server's finish reason must be followed by `[DONE]` and Ollama must send `done: true`. `Stopped` requires explicit cancellation by the person. `Failed` carries one of `Request`, `Engine`, `Deadline` or `Interrupted` and covers a stream that breaks before its terminal response. Stopped and failed tries keep the partial numbers with their outcome. Missing values stay unknown.
- **Provenance.** Required, immutable provenance marks any fixture replay or fake-engine run as `Synthetic` from the start of recording through the result and its copies. The record carries the engine, its version, effective backend and card name when known. Missing metadata stays unknown.

## 13. Measured Try on a running local model (28-B, core)

Feature `local_model_try` exposes four owner-only IPC operations (`contracts/core-ipc/local_models.schema.json`) for asking one free-text question to a running `llama-server`, `Strata`, or `vLLM` model on this computer. Existing Ollama Try (`local_models.action {action: "try"}`) stays as it is.

- **Authority.** Only `PrincipalKind::Owner` on this machine negotiates `local_model_try`; a role is refused where the core can tell it apart (`docs/contracts/control.md` §3.3). Paired phones (`PhoneSession` and `RemoteSession`), pairing clients (`PhonePairing` and `RemotePairing`), recognized roles, duties, and CLI callers never negotiate the feature and receive no grant for `local_models.try_*`: a recognized role using peer auth (`AuthScheme::Peer`) is refused with `permission_denied` (`details.reason = "capability_required"`), and all other non-owner callers (`PhoneSession`, `RemoteSession`, `PhonePairing`, `RemotePairing`, `RoleCapability` roles and duties, and `CliApproval`) are refused with `permission_denied` (`details.reason = "owner_only"`). An owner connection that did not negotiate `local_model_try` receives `unsupported`.
- **Operations.** All four operations take no `op_id` and no `approval`, dispatch before operation receipts, and store nothing in SQLite or on disk:
  - `local_models.try_targets` (`{}` -> `{targets}`) lists ready running targets for `llama_server`, `strata`, and `vllm` (never `ollama`). Each target carries an ephemeral connection-scoped `target_id`, `engine`, optional `backend`, and `model`. On Windows, managed `llama-server` uses the CPU pin (`win-cpu-x64.zip`) and reports `backend: "cpu"`.
  - `local_models.try_start` (`{target_id, question}` -> `{try_id, engine, model}`) validates that `question` is non-whitespace and at most 4096 UTF-8 bytes (else `invalid_argument` at `/args/question`), checks that the target is still live (else `conflict`, `reason: "model_stopped"`), rejects a second concurrent attempt on the same connection or the same running launch (`conflict`, `reason: "busy"`, holding the reservation until the previous attempt's local HTTP driver has ended), and streams `/v1/chat/completions` over loopback HTTP/1.1 (`max_tokens: 1024`, `stream: true`, `stream_options.include_usage: true`; `cache_prompt: false` and `logprobs: true` for `llama-server`; `return_token_ids: true` for `vLLM`).
  - `local_models.try_read` (`{try_id, after}` -> `{next, delta, state, measurements?, failure?}`) returns the UTF-8 byte slice from `after` (validated against UTF-8 boundaries, maximum 65536 bytes). States are `waiting`, `thinking`, `answering`, `finished`, `cut`, `stopped`, `failed`, and `model_stopped`.
  - `local_models.try_cancel` (`{try_id}` -> `{state}`) stops an active attempt, closes the engine HTTP connection, and leaves any partial answer readable with `state: "stopped"`.
- **Measurements.** Time to first word (`first_word_ms`) starts when the last byte of the HTTP request body is accepted by the loopback socket and ends on the first nonempty visible answer piece (thinking/reasoning deltas alone transition to `thinking` without stopping the first-word clock). Speed (`tokens_per_second`) uses `runtime_packages::workload::StreamRecorder` with `TokenCoverage::Counted`: it is populated only when the engine reports `usage.completion_tokens` (or `timings.predicted_n`) matching the counted streamed tokens (`>= 2`) over a positive monotonic generation span; otherwise it stays `null` (rendered as "not measured").
- **Bounds and plain errors.** Answers are bounded at 64 KiB (`65536` bytes); overflow interrupts the stream (`state: "failed"`, `failure: "interrupted"`) without exceeding the cap. Requests have a 180 s overall deadline and a 120 s silence bound (`failure: "deadline"`). Non-200 HTTP responses (`failure: "request"`), inline JSON error objects (`failure: "engine"`), and SSE `event: error` frames (`failure: "interrupted"`) omit raw engine error bodies from ADE IPC replies and core logs.
- **Volatile lifetime and no-text-log invariant.** Within ADE IPC, logs, and storage, question and answer text live only in volatile memory for the owning connection: a replacement start drops the previous attempt at once, client disconnect (including an aborted IPC connection task via a connection-registration drop guard) cancels the HTTP request and wipes the buffer immediately, and idle results expire after 300 s. ADE itself writes neither question nor answer text to SQLite, disk storage, core logs, or traces. Managed launches keep normal engine logging quiet (`llama-server` launches with `--log-disable`, `vLLM` launches with `VLLM_LOGGING_LEVEL=CRITICAL` and attested version check, and `Strata` exposes a target only for the attested control version with `api_monitor` not set to `true`), except that Strata's own server log (`<profile>.server.log`) can still hold an engine's error message on an error.
- **Cross-engine load isolation.** `runtime_packages::workload::ObservedLoad` carries `LoadIdentity { engine, model, launch }`, so a try on one engine, model, or launch never marks another observed load as warm.
