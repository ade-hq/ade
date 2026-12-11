# Notice: Node.js 24.24.0

- Component: Node.js 24.24.0, from the official release archive at https://nodejs.org/dist/v24.24.0/.
- Licence: MIT, together with the licences of the components Node bundles. The full text is the `LICENSE` file of the release: https://github.com/nodejs/node/blob/v24.24.0/LICENSE.
- How ADE uses it: ADE does not host or ship Node. The core downloads the archive from nodejs.org on the owner's machine, checks it against the SHA-256 pinned in the source, and keeps the `node` binary with the release's `LICENSE` file beside it in its own data folder (`runtime/node/24.24.0/`). It runs Rulesync and nothing else. A Node that the owner installed is never used or changed.
- ADE does not change Node.
