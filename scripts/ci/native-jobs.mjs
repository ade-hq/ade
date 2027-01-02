// The jobs of gate.yml that check and test on the systems themselves: the id of each, its name on
// GitHub and its machine. The workspace and loopback builds each have two macOS library shares.
// scripts/ci/rust-tests.mjs divides the library tests. Each job has an id of its
// own, so that `gate` sees when one is gone. Windows splits the workspace core library and gives the
// loopback standing tests a job of their own. scripts/check-policy.mjs holds gate.yml to this.
export const nativeJobs = {
  native: { name: "Windows check and unit tests", machine: "windows-2025" },
  "native-macos": {
    name: "macOS check and unit tests",
    machine: "macos-15",
    part: "workspace",
  },
  "native-macos-control": {
    name: "macOS control library tests",
    machine: "macos-15",
    part: "control",
  },
  "native-macos-loopback": {
    name: "macOS Clippy and loopback tests",
    machine: "macos-15",
    part: "loopback",
  },
  "native-macos-loopback-rest": {
    name: "macOS remaining loopback tests",
    machine: "macos-15",
    part: "loopback-rest",
  },
  "native-windows-core-library": {
    name: "Windows core library unit tests",
    machine: "windows-2025",
  },
  "native-windows-core-accounts": {
    name: "Windows standing and paid sign-in unit tests",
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
  "native-windows-loopback-other": {
    name: "Windows loopback binaries and doctests",
    machine: "windows-2025",
  },
  "native-macos-loopback-targets": {
    name: "macOS loopback binaries, integrations and doctests",
    machine: "macos-15",
  },
};

export const nativeJobNames = Object.values(nativeJobs).map(({ name }) => name);
export const macOSParts = Object.values(nativeJobs).flatMap(
  ({ part }) => part ?? [],
);
export const macOSJobNames = Object.values(nativeJobs)
  .filter(({ machine }) => machine === "macos-15")
  .map(({ name }) => name);
