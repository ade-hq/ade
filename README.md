# adehq

adehq is a desktop environment for working with teams of AI agents. The Tauri
window and the browser share the Solid UI. The first screen shows the empty
Projects list. Homepage: https://adehq.ai.

## Build on Linux

Use Bun 1.4.5, Node.js 24, rustup and the [Tauri 2 system prerequisites](https://tauri.app/start/prerequisites/#linux).
Rustup reads the Rust version, components and targets from `rust-toolchain.toml`.

```fish
bun install --frozen-lockfile
bun run build
cargo build --locked --release -p ade-core
bun run build:desktop
```

Code, packages and binaries still use the earlier name `ade`. The UI bundle is in `ui/dist`. The Linux executables are
`target/release/ade-core` and `target/release/ade-desktop`. The two core
commands are `--version` and `--health`.

From the source tree matching a released core, run `bash scripts/publish-phone-ui.sh <core-build-id> <ssh-destination>` to publish its phone UI to the static host.
Release operators can also [publish phone UIs automatically](docs/phone-ui-publisher.md) for successful `main` RPM builds.

## Checks

`npm run check` runs source checks and a UI build before Clippy. With the
foreign targets installed, the Linux cross-checks also need MinGW-w64, Clang
and LLVM's archiver. Clang and the archiver compile the Objective-C helper for
the two macOS targets without linking an app or using an Apple SDK.

`npm test`, `npm run e2e` and `npm run gate` run in CI on GitHub-hosted
runners: the whole gate on Ubuntu, and Clippy, the types, the web build and the
unit tests on Windows and macOS. The gate also needs Podman or Docker, Weston or
Xvfb, Gitleaks and cargo-deny. Git history reachable from `HEAD` must be complete for the publish scan. The workflow
retains screenshots and the desktop smoke log in its artifacts.

[Desktop build artifacts](docs/desktop-artifacts.md) describes the Linux RPM and macOS app downloads from CI.

The [product description](docs/product.md) and the [agent rules](AGENTS.md)
describe the design and the project's checks.
