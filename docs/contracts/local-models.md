# Local models pilot

Local models opens from the main navigation at `?section=local-models`. Bookmarks to `?section=resources&view=local-models` redirect to that section.

Local models connects to an existing Ollama on the Linux computer running the core. The core uses HTTP on IPv4 loopback at port 11434. It sends requests directly, with proxy and redirect handling disabled. It checks the version and inventory under a shared three-second deadline. Connect and Disconnect attach and detach adehq for the lifetime of the core. Ollama remains an external process under its own MIT licence. [Ollama Linux setup](https://docs.ollama.com/linux), [Ollama licence](https://github.com/ollama/ollama/blob/main/LICENSE).

## Core IPC

`local_models.get` reads the current snapshot. `local_models.action` refreshes or changes the connection, starts an operation, or cancels it by ID. The owner and paired owner devices can call these operations. Agents and CLI sessions have no grants for them. Both operations return the snapshot defined in `contracts/core-ipc/local_models.schema.json`. Windows and macOS report an unsupported runtime.

One operation at a time owns the Ollama connection. While a job runs, the page reads snapshots to display download counters or an accumulating reply. When the operation ends, the core reconciles installed tags. Cancel drops the active Ollama HTTP request and refreshes inventory. Ollama controls partial blobs and may reuse them on a retry. Delete requires confirmation in the UI and goes through Ollama, which owns shared blobs. Try checks that the installed model has local weights before sending the prompt. The core keeps the latest reply in memory and bounds it to 64 KiB. [List models](https://docs.ollama.com/api/tags), [Pull](https://docs.ollama.com/api/pull), [Generate](https://docs.ollama.com/api/generate), [Delete](https://docs.ollama.com/api/delete).

## Catalogue and hardware fit

The catalogue records bytes from the registry manifest, including its config and referenced layers, and the manifest's SHA-256. The context is the published maximum for the listed variant. Tool declarations come from the variant's published template. SmolLM2's 135M tag lacks the tool stanza in the Qwen variants. A tool declaration has no adehq verification in this pilot. Reviewed 2026-12-15. [SmolLM2 135M](https://ollama.com/library/smollm2:135m), [SmolLM2 tags](https://ollama.com/library/smollm2/tags), [Qwen2.5 0.5B](https://ollama.com/library/qwen2.5:0.5b), [Qwen2.5 tags](https://ollama.com/library/qwen2.5/tags), [Qwen3 0.6B](https://ollama.com/library/qwen3:0.6b), [Qwen3 tags](https://ollama.com/library/qwen3/tags).

The catalogue includes three larger variants. Their publishers' cards describe the models and licences. The Ollama pages and registry manifests describe the packaged variants and tool templates. Registry metadata reviewed 2026-12-15.

| Ollama variant | Intended use | Licence | Download (bytes) | Max context | Tools declared | Estimated RAM or VRAM at 4,096 tokens | Sources |
| --- | --- | --- | ---: | ---: | --- | ---: | --- |
| Qwen3 4B | General chat and reasoning | Apache-2.0 | 2,497,293,931 | 40,960 | Yes | 4 GiB | [Publisher card](https://huggingface.co/Qwen/Qwen3-4B), [Ollama variant](https://ollama.com/library/qwen3:4b) |
| Qwen2.5-Coder 7B | Code generation and fixes | Apache-2.0 | 4,683,087,561 | 32,768 | Yes | 6 GiB | [Publisher card](https://huggingface.co/Qwen/Qwen2.5-Coder-7B-Instruct), [Ollama variant](https://ollama.com/library/qwen2.5-coder:7b) |
| Qwen3 8B | General chat and reasoning | Apache-2.0 | 5,225,388,164 | 40,960 | Yes | 6.5 GiB | [Publisher card](https://huggingface.co/Qwen/Qwen3-8B), [Ollama variant](https://ollama.com/library/qwen3:8b) |

The estimate uses the listed quantized weight blob plus one FP16 key/value cache (4,096 × layers × KV heads × head dimension × 4 bytes) and a runtime allowance of 512 MiB for weights under 1 GB or 1 GiB for larger weights. The result is rounded up to the next 0.5 GiB. The older entries estimate 1 GiB for SmolLM2 135M and Qwen2.5 0.5B, and 1.5 GiB for Qwen3 0.6B. Ollama uses 4,096 tokens by default below 24 GiB VRAM. Longer contexts, increased parallelism and different runtimes can need more memory. The figures estimate capacity for a single request. [Ollama context defaults](https://docs.ollama.com/context-length), [SmolLM2 config](https://huggingface.co/HuggingFaceTB/SmolLM2-135M-Instruct/blob/main/config.json), [Qwen2.5 0.5B config](https://huggingface.co/Qwen/Qwen2.5-0.5B-Instruct/blob/main/config.json), [Qwen3 0.6B config](https://huggingface.co/Qwen/Qwen3-0.6B/blob/main/config.json).

Refresh and Connect sample the core host's available RAM and the most free dedicated memory on a single readable GPU. Linux uses MemAvailable, AMDGPU sysfs and the installed NVIDIA driver query with a one-second deadline. Missing driver readings and other OSes report unknown. Get returns the last sample. The browser displays the core host's readings, even when the browser runs on a different device. [AMDGPU counters](https://docs.kernel.org/gpu/amdgpu/driver-misc.html#gpu-memory-usage-information), [NVIDIA query](https://docs.nvidia.com/deploy/nvidia-smi/).

The estimate compares the required bytes with the larger of the known available RAM and VRAM figures. The model fits with at least 512 MiB or 20% headroom, whichever is larger. It is a tight fit from the estimate up to that threshold and short below the estimate. The result is unknown when both readings are missing. This covers full CPU loading or full offload to one GPU. Split offload, device selection and speed depend on Ollama. The download action follows the disk preflight independently of memory.

## Disk preflight

An explicitly supplied host model folder takes precedence over the path reported by Ollama. ADE checks its blobs directory when present. If permissions hide some of that explicit folder, ADE resolves the visible ancestors and checks the longest covering mount. For a daemon-reported path, ADE needs to resolve an existing regular weight blob on the host. An inaccessible or missing blob leaves the filesystem uncertain and the page asks for the host folder. In a container, use the host side of the volume mapping. Mount lookup uses path components and decodes Linux mountinfo escapes.

The preflight requires the reviewed download byte count plus a 128 MiB reserve. It refuses a short or uncertain filesystem. Ollama pulls the published tag and the core compares the installed manifest with the reviewed digest. A changed tag can still consume disk space before the core reports the discrepancy. [Ollama model directory](https://docs.ollama.com/faq#where-are-models-stored).

## Action and polling errors

A successful snapshot poll clears a polling error. An action error, including a failed Cancel, stays visible until another action starts or the core connection resets.
