// The jobs of gate.yml that check and test on the systems themselves: the id of each, its name on
// GitHub and its machine. macOS has two, side by side: `workspace` runs the workspace and desktop
// tests, which share a build, and `loopback` Clippy and the loopback tests. Each has an id of its
// own, so that `gate` sees when one is gone. scripts/check-policy.mjs holds gate.yml to this.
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
};

export const nativeJobNames = Object.values(nativeJobs).map(({ name }) => name);
export const macOSJobNames = Object.values(nativeJobs)
  .filter(({ part }) => part)
  .map(({ name }) => name);
