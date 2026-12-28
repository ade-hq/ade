import { execFileSync, spawn } from "node:child_process";
import { once } from "node:events";
import { join } from "node:path";

const [executable, binary, version, group, scratch] = process.argv.slice(2);
const mustHold = "must-hold";
const knownGap = "must-not-hold-yet";
const open = "open-question";
const groups = {
  bounds: [["growth", mustHold], ["small-window", mustHold], ["locked", mustHold], ["idle", mustHold]],
  admission: [
    ["grant", mustHold], ["deny", mustHold], ["permission-denied", mustHold],
    ["parallel", mustHold], ["identity", open],
  ],
  failures: [["missing", mustHold], ["offline", mustHold], ["malformed", mustHold], ["timeout", mustHold]],
  helpers: [
    ["nested", mustHold], ["background", mustHold], ["resume", mustHold],
    ["forked-skill", mustHold], ["forked-skill-no-title", mustHold],
  ],
  lifecycle: [
    ["end", knownGap, "RoomNotReleasedAfterChildBoundary"],
    ["crash", knownGap, "RoomNotReleasedAfterChildBoundary"],
    ["restart", knownGap, "RoomNotReleasedAfterCoreRestart"],
  ],
};
const selected = group === "all" ? Object.values(groups).flat() : groups[group];
const installed = execFileSync(binary, ["--version"], {
  encoding: "utf8", timeout: 10_000, stdio: ["ignore", "pipe", "ignore"],
}).trim();
if (installed !== `${version} (Claude Code)` || !selected) {
  throw new Error("WrongPinnedClientOrGroup");
}

console.log(`ADE1111 version=${version} group=${group}`);
let failed = false;
for (const [arm, kind, expectedReason] of selected) {
  const child = spawn(process.execPath, [
    join(import.meta.dirname, "run.mjs"), executable, binary, arm, scratch,
  ], { stdio: ["ignore", "inherit", "inherit", "ipc"] });
  let observations = 0;
  let observation;
  child.on("message", (message) => {
    observations++;
    observation = message;
  });

  const [code] = await once(child, "close").catch(() => [-1]);
  let { outcome, reason, invariantFailed } = observations === 1 ? observation : {};
  if (code !== 0 || observations !== 1) {
    outcome = "not-shown";
    reason = "NoArmObservation";
    invariantFailed = true;
  }
  const matches = kind === open || (kind === knownGap
    ? outcome === "not-shown" && reason === expectedReason
    : outcome === "shown");
  if (kind === knownGap && outcome === "shown") reason = "UnexpectedRelease";
  failed ||= invariantFailed || !matches;
  console.log(`RESULT arm=${arm} kind=${kind} outcome=${outcome} reason=${reason}`);
}
process.exitCode = Number(failed);
