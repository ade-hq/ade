# llama.cpp b13361

ADE fetches the upstream Linux x86-64 Vulkan, Apple Silicon Metal or Windows x86-64 CPU release and starts its `llama-server` as a separate process. [Source and release](https://github.com/ggml-org/llama.cpp/releases/tag/b13361), [MIT licence](https://github.com/ggml-org/llama.cpp/blob/b13361/LICENSE), [third-party licences](https://github.com/ggml-org/llama.cpp/tree/b13361/licenses).

| Asset | Download bytes | Unpacked bytes | Release SHA-256 |
| --- | ---: | ---: | --- |
| `llama-b13361-bin-ubuntu-vulkan-x64.tar.gz` | 28895798 | 75991040 | `8a5ea845a3630203d1e0c5fe492b6e31b148a267374456106e0b6dcfe0259274` |
| `llama-b13361-bin-macos-arm64.tar.gz` | 17622670 | 45673472 | `37b5ee4943c0beba867aa256c050c895eaf85ba7c238afbe09a3bf4e75568dc9` |
| `llama-b13361-bin-win-cpu-x64.zip` | 27350584 | 71751965 | `1f5697de2e5a40aedc7ac3397603e1ff48babf8ee0e9fdabbb48155e68ba30dd` |

The install reserves space for the compressed archive, the decompressed tar stream or ZIP contents, and a 128 MiB margin. The Linux package uses the host's Vulkan stack. The Apple Silicon executable targets macOS 13.3 or later and carries its Metal backend. The Windows ZIP contains `llama-server.exe` and its libraries at the archive root. The CPU build runs without a GPU driver. Model weights have their own licences, repositories and digests in the reviewed catalogue.
