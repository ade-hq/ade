// The jobs of gate.yml that check and test on the systems themselves: the id of each, its name on
// GitHub and its machine. On macOS the workspace and loopback jobs share the libraries' tests;
// scripts/ci/rust-tests.mjs says which runs what. The desktop e2e suite has its own job. Windows
// splits the workspace and loopback builds. scripts/check-policy.mjs holds gate.yml to this.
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
  "native-macos-desktop": {
    name: "macOS desktop e2e tests",
    machine: "macos-15",
    part: "desktop",
  },
  "native-windows-loopback": {
    name: "Windows loopback and desktop unit tests",
    machine: "windows-2025",
  },
};

export const nativeJobNames = Object.values(nativeJobs).map(({ name }) => name);
// Only these jobs share the library tests and must compare their lists.
export const macOSParts = Object.values(nativeJobs).flatMap(({ part }) =>
  part && part !== "desktop" ? [part] : [],
);
export const macOSJobNames = Object.values(nativeJobs)
  .filter(({ part }) => part)
  .map(({ name }) => name);
