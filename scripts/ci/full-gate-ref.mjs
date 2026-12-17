import { createHash } from "node:crypto";

export const fullGateQueueCount = 4;
const queueRef = /^full\/queue-[0-3]\/(.+)$/;

export function fullGateBranch(branch) {
  const digest = createHash("sha256").update(branch).digest();
  const queue = digest[digest.length - 1] % fullGateQueueCount;
  return `full/queue-${queue}/${branch}`;
}

export function workBranchFromFull(branch) {
  if (!branch.startsWith("full/")) return undefined;
  return queueRef.exec(branch)?.[1] ?? branch.slice("full/".length);
}

export function isFullRunForRef(run, repository, branch) {
  return (
    Number.isSafeInteger(run.id) &&
    run.id > 0 &&
    run.event === "push" &&
    run.path === ".github/workflows/gate.yml" &&
    run.head_repository?.full_name === repository &&
    run.head_branch === branch
  );
}

const liveRuns = new Set([
  "requested",
  "queued",
  "pending",
  "waiting",
  "in_progress",
]);

export function canReplaceFullRun(run, replacement, repository, branch) {
  return (
    isFullRunForRef(run, repository, run.head_branch) &&
    [fullGateBranch(branch), `full/${branch}`].includes(run.head_branch) &&
    liveRuns.has(run.status) &&
    run.id !== replacement.id &&
    /^[0-9a-f]{40}$/.test(run.head_sha ?? "") &&
    run.head_sha !== replacement.head_sha
  );
}

export function isLiveFullRun(run) {
  return liveRuns.has(run.status);
}
