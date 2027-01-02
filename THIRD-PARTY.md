# Third-party software

GPL and AGPL programs are used only as separate programs started by ADE. They ship with their licences and notices. A link to their source code is a courtesy where ADE only starts a program that it fetches from the upstream project, and a duty (equivalent access, clear directions beside the download, kept as long as needed) where ADE itself conveys the program. Libraries embedded in ADE must use permissive licences.

Third-party components keep their own licences. ADE's licence does not restrict anyone's rights in them.

The machine-readable inventory is `third-party/inventory.json`, and the notices are in `third-party/notices/`. `scripts/check-inventory.mjs` runs in CI and fails when a pinned or shipped component has no inventory row, no line here, or (for a program ADE fetches) no notice, when a pin in the source differs from the inventory, or when a copyleft licence appears in a locked package list without being acknowledged.

## Planned pack

| Component | Licence | Planned use |
| --- | --- | --- |
| Piper | GPL-3.0 | Separate program, downloaded on first voice enablement |
| Our skills | CC-BY-SA-4.0 | Separate files with their licence and author |

## Embedded

| Component | Licence | Use |
| --- | --- | --- |
| SQLite | Public domain | The core's store, built into `ade-core` from the source that `libsqlite3-sys` bundles |
| serde_yaml_ng 0.10 and unsafe-libyaml 0.2 | MIT | YAML front matter of source rules and skills, read in `ade-core` |
| tar 0.4 and filetime 0.2 | MIT or Apache-2.0 | Read the tar archives of the Node release and of the npm packages, in `ade-core` |
| flate2 1 | MIT or Apache-2.0 | Gunzip for the same archives, with its pure Rust backend |
| ruzstd 0.9 | MIT | Decompress verified Zstandard runtime archives |

The Rust crates compiled into the binaries are listed with their licences in `third-party/rust-crates.tsv` (every registry crate of `Cargo.lock`; the list also holds build-only crates). Their licences are enforced by `cargo deny`.

## In the Windows installer

`scripts/bundle-windows.ps1` builds the installer with the Tauri CLI, which downloads these three. Their code is in the installer or the uninstaller, not in ADE's programs. The CLI's version decides the first two versions, so the inventory rows name it, and a new CLI fails the check until they are read again.

| Component | Licence | Use |
| --- | --- | --- |
| NSIS 3.13 | [zlib/libpng; the bzip2 licence for its bzip2 module; CPL-1.0 for its LZMA module](https://github.com/NSIS-Dev/nsis/blob/v313/COPYING), whose authors expressly permit linking other code to it without the CPL reaching that code. Copyright (C) 1999-2026 Contributors. ADE changes none of it; the source is at https://github.com/NSIS-Dev/nsis/tree/v313 | The installer and uninstaller programs and their plugins, compressed with LZMA |
| nsis_tauri_utils 0.6.1 | [MIT](https://github.com/tauri-apps/nsis-tauri-utils/blob/nsis_tauri_utils-v0.6.1/LICENSE_MIT) or [Apache-2.0](https://github.com/tauri-apps/nsis-tauri-utils/blob/nsis_tauri_utils-v0.6.1/LICENSE_APACHE-2.0), Copyright (c) 2019 - 2022 Tauri Programme within The Commons Conservancy | Tauri's NSIS plugin: compares versions and starts the window as the person |
| Microsoft Edge WebView2 Runtime bootstrapper | [Microsoft's licence terms](https://developer.microsoft.com/microsoft-edge/api/eula/webview2), not an open licence; section 2 permits distributing it with an application, and Microsoft documents [packaging it with an installer](https://learn.microsoft.com/en-us/microsoft-edge/webview2/concepts/distribution) | Microsoft's own unmodified program, always its newest version; it runs only on a computer without WebView2 and downloads the runtime from Microsoft |

## Frontend

Shipped with the web interface. The font files are in `ui/public/fonts/` with their licence files. The check also covers every image and font imported from `ui/src`.

| Component | Licence | Use |
| --- | --- | --- |
| Inter | SIL Open Font License 1.1, Copyright 2016 The Inter Project Authors (`ui/public/fonts/inter-OFL.txt`) | Interface font, served as woff2 files |
| JetBrains Mono | SIL Open Font License 1.1, Copyright 2020 The JetBrains Mono Project Authors (`ui/public/fonts/jetbrains-mono-OFL.txt`) | Terminal and code font |
| ADE Terminal Symbols, a subset of Adwaita Mono 50.0 (GNOME adwaita-fonts) | SIL Open Font License 1.1, Copyright 2015-2025 Renzhi Li and the Inter and Adwaita authors; the source, its SHA-256 and what was changed are at the top of `ui/public/fonts/ade-terminal-symbols-OFL.txt` | The terminal's symbols that JetBrains Mono lacks: braille spinners, dingbats, technical and geometric symbols |
| ADE Terminal Icons, a subset of Symbols Nerd Font Mono 3.5.1 (Nerd Fonts) | MIT (Nerd Fonts, Devicons, Octicons, Seti-UI, Powerline Extra Symbols), CC BY 4.0 (Font Awesome Free 6.5.1 icons by Fonticons, Inc.) and the Unlicense (Font Logos); the source, its SHA-256, what was changed and every notice are in `ui/public/fonts/ade-terminal-icons-LICENSE.txt` | The terminal's Nerd Font icons for shell prompts and file listings: folders, languages, git, operating systems |
| OpenAI Blossom mark (`ui/src/clients/marks/OAI_OpenAI-Blossom_White.svg`, `OAI_OpenAI-Blossom_Black.svg`) | The vendor's brand terms, not an open licence; source, hash and terms in `ui/src/clients/marks/SOURCES.md`. OpenAI and Codex are trademarks of OpenAI | The vendor's own unmodified mark beside the name of Codex only |
| adehq's own icon (`ui/public/icons/`) | The project's own licence (`LICENSE`), made by `app/src-tauri/icons/make.mjs` | The icon of the browser tab and of the phone's home screen |
| solid-js, @solidjs/web, @solidjs/signals, seroval, seroval-plugins, csstype | MIT | The interface framework and its runtime |
| @xterm/xterm, @xterm/addon-fit, @xterm/addon-webgl | MIT | The terminal view |
| @xterm/addon-unicode11 0.10.0-beta.334 | MIT, Copyright (c) 2019 The xterm.js authors | Two-cell widths of emoji in the terminal view |
| @tauri-apps/api | Apache-2.0 OR MIT | Calls from the web interface into the desktop shell |
| marked 18.4.4 | MIT, Copyright (c) 2018+ MarkedJS and 2011-2018 Christopher Jeffrey; the licence file also carries the BSD-style notice of the original Markdown (c) 2004 John Gruber | Parses the Markdown of agent texts into tokens, which the interface draws with its own elements |
| jsonc-parser 3.3.1 | MIT, Copyright (c) Microsoft | Finds the place of an error in the text of a damaged rules file |
| jsqr | Apache-2.0 | See "iroh in the phone browser" below |

The licences of these packages are in `third-party/ui-runtime.tsv`; the Rulesync packages are in `third-party/rulesync-closure.tsv`.

## Fetched on first need

ADE does not host or ship these files. The core downloads them from the upstream host on the owner's machine into its own data folder (`runtime/`), checks each against a hash pinned in the source, and never uses a copy it did not fetch itself.

| Component | Licence | Use |
| --- | --- | --- |
| sherpa-onnx 2.0.4 | [Apache-2.0](https://github.com/k2-fsa/sherpa-onnx/blob/v2.0.4/LICENSE) | Pinned publisher CPU libraries loaded by the speech helper. The host fetches them with the explicitly requested voice. See `third-party/notices/speech.md`. |
| ONNX Runtime 1.28.2 | [MIT](https://github.com/microsoft/onnxruntime/blob/33ca9628233dc8f002435e868d4c2e9f82766ca1/LICENSE) | CPU inference inside the pinned speech runtime. The installed pack carries its full third-party notices. |
| Eigen [`1d8b82b0740839c0de7f1242a3585e3390ff5f33`](https://github.com/eigen-mirror/eigen/tree/1d8b82b0740839c0de7f1242a3585e3390ff5f33) | [MPL-2.0](https://www.mozilla.org/en-US/MPL/2.0/) | ONNX Runtime CPU kernels, built with `EIGEN_MPL2_ONLY`. The exact archive and ONNX Runtime patches are in `third-party/sources/speech/`. |
| Boost.MP11 1.82.0 | [BSL-1.0](https://github.com/boostorg/boost/blob/b6928ae5c92e21a04bbe17a558e6e066dbe632f6/LICENSE_1_0.txt) | C++ metaprogramming headers in the ONNX Runtime dependency graph. |
| G3log | [Unlicense](https://github.com/microsoft/onnxruntime/blob/33ca9628233dc8f002435e868d4c2e9f82766ca1/ThirdPartyNotices.txt) | Logger named in the ONNX Runtime 1.28.2 notices, which give no separate G3log release. |
| GCC runtimes libstdc++, libgcc and libgomp | [GPL-3.0-or-later WITH GCC-exception-3.1](https://gcc.gnu.org/onlinedocs/libstdc%2B%2B/manual/license.html) | Compiler runtimes. The Linux arm64 build recipe uses GCC 11.4.0 and links libstdc++ and libgcc statically. |
| Supertonic 3 M1 INT8 | [BigScience Open RAIL-M](https://huggingface.co/supertone-oss-archive/supertonic-3/blob/aafc6e32416a594460b32413efc49d7fe4ce6d46/LICENSE) | Pinned publisher archive, downloaded after licence acceptance. The two fixed publisher previews are fetched into memory on request. See `third-party/notices/speech.md`. |
| Ollama 0.40.22 (x86-64 and ARM64 Linux) | MIT, with bundled library notices | Runs as a separate local models process from a verified upstream archive. See `third-party/notices/ollama.md`. |
| llama.cpp b13361 (Linux x86-64 Vulkan and Apple Silicon Metal) | MIT, with upstream third-party notices | Separate Local models process fetched from a verified upstream release. See `third-party/notices/llama-server.md`. |
| whisper.cpp b5907 (v1.9.6 CPU build, x86-64 and ARM64 Linux) | MIT | Runs as a separate local transcription process. Pinned upstream release archive and SHA-256 for each architecture. Licence bundled by upstream. See `third-party/notices/whisper.md`. |
| Whisper Tiny (multilingual `ggml-tiny.bin`, 77,691,713 bytes) | MIT | Multilingual model weights from OpenAI, converted by the whisper.cpp upstream project. Pinned Hugging Face revision and SHA-256. See `third-party/notices/whisper.md`. |
| Basic Memory 1.1.0 (PyPI package `basic-memory`, every file checked against the hashes in `crates/ade-memory/runtime/basic-memory-1.1.0.lock`) and its 151 Python dependencies, from the upstream PyPI index | [AGPL-3.0-or-later](https://github.com/basicmachines-co/basic-memory/blob/v1.1.0/LICENSE); the dependencies are mostly permissive, and the exceptions are `unidecode` (GPL-2.0-or-later), `psycopg` (LGPL-3.0-only), `certifi`, `pathspec` and `tqdm` (MPL-2.0), and `numpy`, whose pinned Linux wheel bundles OpenBLAS with libgfortran under GPL-3.0-or-later WITH GCC-exception-3.1 ([source](https://gcc.gnu.org/git/?p=gcc.git;a=tree;f=libgfortran)). `py-rust-stemmers` declares no licence on PyPI; its wheel carries an MIT licence file. The per-package table is `third-party/basic-memory-closure.tsv`, the notice is `third-party/notices/basic-memory.md` | Memory server, started as a separate program over standard input and output in a private Python environment in ADE's data folder (`runtime/basic-memory/1.1.0/`). ADE never imports or links its code, never changes it, and hosts no wheel or mirror. Its source is at https://github.com/basicmachines-co/basic-memory/tree/v1.1.0. ADE needs Python 3.12 or newer on the machine and does not ship it. The embedding model is never bundled or fetched by ADE |
| Node.js 24.24.0 (release archive from nodejs.org, SHA-256 from the release's `SHASUMS256.txt`) | [MIT, with the licences of its bundled components](https://github.com/nodejs/node/blob/v24.24.0/LICENSE) | Runs Rulesync. ADE keeps the `node` binary and the release's `LICENSE` file beside it; a Node that the owner installed is never used or changed |
| Rulesync 46.0.0 (npm package `rulesync`, registry integrity pinned in `bun.lock`) and its dependencies from the npm registry | [MIT](https://github.com/dyoshikawa/rulesync/blob/v46.0.0/LICENSE); the dependencies are permissive (MIT, ISC, BSD-2-Clause, BSD-3-Clause, Apache-2.0, Python-2.0, PSF-2.0), none is copyleft (ADE-105 section 4.2) | Generates client files into a scratch directory, run by Node as a separate process with no network; ADE reads its plan and output and never lets it write into a client home. ADE's own reader writes the packages, so no install script runs. Each package folder keeps its own licence file |
| argparse 2.0.1 (Python-2.0, through `js-yaml` 4.3.2) and argparse 3.0.4 (PSF-2.0, through `js-yaml` 5.5.0), both Rulesync dependencies | Python-2.0 and PSF-2.0, both permissive | Command-line parsing inside Rulesync; the npm licence check allows these two identifiers for the package named `argparse` only |

The notices for these three are `third-party/notices/node.md`, `rulesync.md` and `basic-memory.md`; the table of Rulesync's 164 packages and their licences is `third-party/rulesync-closure.tsv`.

## Skills

The starter catalogue's decisions, from the licence review of each source. No skill file is in the tree yet. The ship list is exact. A skill file added later must be one of the `ship` rows in `third-party/inventory.json`, with the approved licence text beside it (the check compares its text with the approved one), and its entry in `third-party/notices/skills.md`; the CI check fails without them. The notice with the attribution for each source is `third-party/notices/skills.md`.

| Skills | Licence | Status |
| --- | --- | --- |
| `differential-review`, `sharp-edges`, `property-based-testing`, `agentic-actions-auditor` (Trail of Bits) | CC-BY-SA-4.0 | May ship unmodified, as separate files with attribution |
| `supabase-postgres-best-practices`, `accessibility`, `agent-reach` | MIT | May ship with the holder's licence text |
| `frontend-design`, `hyperframes`, `chrome-devtools-cli`, and three more skills of the upstream HyperFrames folder (`hyperframes skill 2 of 4 (by hash)`, `hyperframes skill 3 of 4 (by hash)`, `hyperframes skill 4 of 4 (by hash)`, named in the inventory by the SHA-256 of the folder name) | Apache-2.0 | May ship with the licence text; trademarks are not licensed |
| `web-design-guidelines`, `vercel-react-best-practices`, `openai-game-studio-skills` | The upstream repository supplies no licence text or holder | Install link only |
| `figma-skills` | None, or the Figma Developer Terms | Install link only (Figma's official server and guide at https://mcp.figma.com/mcp); no Figma file ships |

## Embedded data

| Component | Licence | Use |
| --- | --- | --- |
| webpki-roots 1.0.12 (Mozilla's CA root certificates, through iroh-relay) | CDLA-Permissive-2.0, text at https://cdla.dev/permissive-2-0/ | Compiled into ade-core; the remote endpoint checks the relay's TLS certificate against it |

## iroh in the phone browser

| Component | Licence | Use |
| --- | --- | --- |
| iroh 1.6.0 and iroh-relay 1.6.0 | [MIT or Apache-2.0](https://github.com/n0-computer/iroh/tree/v1.6.0) | Encrypted phone transport and local relay fixture |
| jsQR 1.4.0 | [Apache-2.0](https://www.apache.org/licenses/LICENSE-2.0) | Camera QR decoder on browsers without QR support in BarcodeDetector |
| ws_stream_wasm 0.7.5 | [Unlicense](https://unlicense.org/) | WebSocket adapter in the wasm relay client |
| pharos 0.5.3 | [Unlicense](https://unlicense.org/) | Browser WebSocket event delivery |
| async_io_stream 0.3.3 | [Unlicense](https://unlicense.org/) | Browser WebSocket stream adapter |
