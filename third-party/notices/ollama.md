# Ollama 0.40.22

Ollama is licensed under MIT. The upstream [licence](https://github.com/ollama/ollama/blob/v0.40.22/LICENSE) and [source for the pinned release](https://github.com/ollama/ollama/releases/tag/v0.40.22) are available from the Ollama project. The upstream archive includes library and dependency notices. ADE keeps the archive contents intact on disk and starts Ollama as a separate process. ADE distributes no copy of the archive or model weights.

| System and architecture | Upstream asset | Download bytes | Unpacked bytes | Release SHA-256 |
| --- | --- | ---: | ---: | --- |
| Linux x86-64 | `ollama-linux-amd64.tar.zst` | 1681162041 | 2714685440 | `6145ff43ff5238ad5ff4ddec271f45ab87e6f068dd6be8c288b95417e78c4bc2` |
| Linux ARM64 | `ollama-linux-arm64.tar.zst` | 1739627593 | 2493696000 | `4bb660af9bfc4314f88ee6645860b95c261be56a1c8eaf1614cc97330dbaad1a` |
| macOS ARM64 and x86-64 | `ollama-darwin.tgz` | 193525367 | 629196800 | `52d17a0e4611b998c30aab437361a93503e0a9d0c9dc89e8f7eec21794aaa042` |
| Windows x86-64 | `ollama-windows-amd64.zip` | 1770695005 | 2428098063 | `8c07d3b7cdc20d8d5a5e129b44f2001e1bd55a06623c448ddcfa91673103f0a8` |
| Windows ARM64 | `ollama-windows-arm64.zip` | 463763163 | 619631791 | `5365065ba4c90299453726ad209fbe018afca1f135e120ba0b2a3461e11797b7` |

Unpacked bytes are the tar stream for the tar archives and the sum of file sizes for the zip archives. The disk check adds the download size, the unpacked bytes and a 128 MiB margin for filesystem allocation and package metadata.

ADE uses the base archives. The upstream release assembles the Linux x86-64 base with CPU, CUDA and Vulkan payloads and the Linux ARM64 base with CPU and CUDA payloads. The macOS archive holds one universal binary for Apple Silicon and Intel Macs, with CPU libraries and the Metal libraries of the MLX engine; the macOS app bundles are separate assets. The Windows archives hold `ollama.exe` at the top with its libraries under `lib/ollama`; the x86-64 archive includes CPU, CUDA and Vulkan payloads and the ARM64 archive CPU and CUDA payloads. ROCm, JetPack and MLX for Linux and Windows are separate release assets. Device selection and drivers remain with Ollama and the host. [Release packaging](https://github.com/ollama/ollama/blob/v0.40.22/.github/workflows/release.yaml).
