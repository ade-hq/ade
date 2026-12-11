# Third-party software

GPL and AGPL programs are used only as separate programs started by ADE. They ship with their licences and notices. A link to their source code is a courtesy where ADE only starts a program that it fetches from the upstream project, and a duty (equivalent access, clear directions beside the download, kept as long as needed) where ADE itself conveys the program. Libraries embedded in ADE must use permissive licences.

Third-party components keep their own licences. ADE's licence does not restrict anyone's rights in them.

## Planned pack

| Component | Licence | Planned use |
| --- | --- | --- |
| Basic Memory | AGPL-3.0 | Separate program, installed on first enablement |
| Piper | GPL-3.0 | Separate program, downloaded on first voice enablement |
| sherpa-onnx | Apache-2.0 | Embedded |
| Supertonic | Its own model licence | Downloaded on first enablement; use limits are shown |
| Our skills | CC-BY-SA-4.0 | Separate files with their licence and author |

## Embedded

| Component | Licence | Use |
| --- | --- | --- |
| SQLite | Public domain | The core's store, built into `ade-core` from the source that `libsqlite3-sys` bundles |
| serde_yaml_ng 0.10 and unsafe-libyaml 0.2 | MIT or Apache-2.0, and MIT | YAML front matter of source rules and skills, read in `ade-core` |
| tar 0.4 and filetime 0.2 | MIT or Apache-2.0 | Read the tar archives of the Node release and of the npm packages, in `ade-core` |
| flate2 1 | MIT or Apache-2.0 | Gunzip for the same archives, with its pure Rust backend |

## Fetched on first need

ADE does not host or ship these files. The core downloads them from the upstream host on the owner's machine into its own data folder (`runtime/`), checks each against a hash pinned in the source, and never uses a copy it did not fetch itself.

| Component | Licence | Use |
| --- | --- | --- |
| Node.js 24.24.0 (release archive from nodejs.org, SHA-256 from the release's `SHASUMS256.txt`) | [MIT, with the licences of its bundled components](https://github.com/nodejs/node/blob/v24.24.0/LICENSE) | Runs Rulesync. ADE keeps the `node` binary and the release's `LICENSE` file beside it; a Node that the owner installed is never used or changed |
| Rulesync 46.0.0 (npm package `rulesync`, registry integrity pinned in `bun.lock`) and its dependencies from the npm registry | [MIT](https://github.com/dyoshikawa/rulesync/blob/v46.0.0/LICENSE); the dependencies are permissive (MIT, ISC, BSD-2-Clause, BSD-3-Clause, Apache-2.0, Python-2.0, PSF-2.0), none is copyleft (ADE-105 section 4.2) | Generates client files into a scratch directory, run by Node as a separate process with no network; ADE reads its plan and output and never lets it write into a client home. ADE's own reader writes the packages, so no install script runs. Each package folder keeps its own licence file |
| argparse 2.0.1 (Python-2.0, through `js-yaml` 4.3.2) and argparse 3.0.4 (PSF-2.0, through `js-yaml` 5.5.0), both Rulesync dependencies | Python-2.0 and PSF-2.0, both permissive | Command-line parsing inside Rulesync; the npm licence check allows these two identifiers for the package named `argparse` only |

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
