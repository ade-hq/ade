# Ollama 0.40.22

Ollama is licensed under MIT. The upstream [licence](https://github.com/ollama/ollama/blob/v0.40.22/LICENSE) and [source for the pinned release](https://github.com/ollama/ollama/releases/tag/v0.40.22) are available from the Ollama project. The upstream archive includes library and dependency notices. ADE keeps the archive contents intact on disk and starts Ollama as a separate process. ADE distributes no copy of the archive or model weights.

| Linux architecture | Upstream asset | Download bytes | Unpacked tar bytes | Release SHA-256 |
| --- | --- | ---: | ---: | --- |
| x86-64 | `ollama-linux-amd64.tar.zst` | 1681162041 | 2714685440 | `6145ff43ff5238ad5ff4ddec271f45ab87e6f068dd6be8c288b95417e78c4bc2` |
| ARM64 | `ollama-linux-arm64.tar.zst` | 1739627593 | 2493696000 | `4bb660af9bfc4314f88ee6645860b95c261be56a1c8eaf1614cc97330dbaad1a` |

The disk check adds the download size, unpacked tar size and a 128 MiB margin for filesystem allocation and package metadata.

ADE uses the base archives. The upstream release assembles the x86-64 base with CPU, CUDA and Vulkan payloads and the ARM64 base with CPU and CUDA payloads. ROCm, JetPack and MLX are separate release assets. Device selection and drivers remain with Ollama and the host. [Release packaging](https://github.com/ollama/ollama/blob/v0.40.22/.github/workflows/release.yaml).
