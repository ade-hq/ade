// The jobs of gate.yml that check and test on the systems themselves: the id of each, its name on
// GitHub and its machine. macOS has two, side by side: `workspace` runs the workspace and desktop
// tests, which share a build, and `loopback` the loopback tests and Clippy on their build. The two
// share the libraries' tests; scripts/ci/rust-tests.mjs says which runs what. Each has an id of its
// own, so that `gate` sees when one is gone. Windows gives the workspace core library and the
// loopback standing tests jobs of their own. scripts/check-policy.mjs holds gate.yml to this.
export const nativeJobs = {
  native: { name: "Windows check and unit tests", machine: "windows-2025" },
  "native-macos": {
    name: "macOS check and unit tests",
    machine: "macos-15",
    part: "workspace",
  },
  "native-macos-loopback": {
    name: "macOS Clippy and loopback tests",
    machine: "macos-15",
    part: "loopback",
  },
  "native-windows-core-library": {
    name: "Windows core library unit tests",
    machine: "windows-2025",
  },
  "native-windows-loopback": {
    name: "Windows loopback and desktop unit tests",
    machine: "windows-2025",
  },
  "native-windows-loopback-standing": {
    name: "Windows loopback standing unit tests",
    machine: "windows-2025",
  },
};

export const nativeJobNames = Object.values(nativeJobs).map(({ name }) => name);
export const macOSParts = Object.values(nativeJobs).flatMap(
  ({ part }) => part ?? [],
);
export const macOSJobNames = Object.values(nativeJobs)
  .filter(({ part }) => part)
  .map(({ name }) => name);
