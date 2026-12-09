# Third-party software

GPL and AGPL programs are used only as separate programs started by ADE. They ship with their licences, notices, and a link to their source code. Libraries embedded in ADE must use permissive licences.

## Planned pack

| Component | Licence | Planned use |
| --- | --- | --- |
| Basic Memory | AGPL-3.0 | Separate program, installed on first enablement |
| Rulesync | MIT | Embedded or separate |
| Piper | GPL-3.0 | Separate program, downloaded on first voice enablement |
| sherpa-onnx | Apache-2.0 | Embedded |
| Supertonic | Its own model licence | Downloaded on first enablement; use limits are shown |
| Our skills | CC-BY-SA-4.0 | Separate files with their licence and author |

## Embedded

| Component | Licence | Use |
| --- | --- | --- |
| SQLite | Public domain | The core's store, built into `ade-core` from the source that `libsqlite3-sys` bundles |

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
