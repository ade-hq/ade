import assert from "node:assert/strict";
import test from "node:test";
import {
  canReplaceFullRun,
  fullGateBranch,
  fullGateQueueCount,
  workBranchFromFull,
} from "../full-gate-ref.mjs";

const repository = "ade-hq/ade";
const branch = "worker/task";
const target = fullGateBranch(branch);
const predecessor = {
  id: 99,
  head_branch: target,
  head_sha: "a".repeat(40),
  head_repository: { full_name: repository },
  status: "pending",
  event: "push",
  path: ".github/workflows/gate.yml",
};
const replacement = { ...predecessor, id: 100, head_sha: "b".repeat(40) };

test("work branches route predictably to four refs and round trip", () => {
  const refs = new Set();
  for (let i = 0; i < 100; i++) {
    const work = `worker/task-${i}`;
    const ref = fullGateBranch(work);
    assert.equal(workBranchFromFull(ref), work);
    refs.add(ref.split("/")[1]);
  }
  assert.deepEqual([...refs].sort(), [
    "queue-0",
    "queue-1",
    "queue-2",
    "queue-3",
  ]);
  assert.equal(refs.size, fullGateQueueCount);
  assert.equal(workBranchFromFull("full/worker/task"), branch);
  assert.equal(workBranchFromFull("worker/task"), undefined);
});

test("only older live full runs of this branch can be cancelled", () => {
  for (const head_branch of [target, `full/${branch}`])
    for (const status of [
      "requested",
      "queued",
      "pending",
      "waiting",
      "in_progress",
    ])
      assert.equal(
        canReplaceFullRun(
          { ...predecessor, head_branch, status },
          replacement,
          repository,
          branch,
        ),
        true,
      );
  for (const change of [
    { head_branch: fullGateBranch("worker/other-task") },
    { head_branch: "worker/task" },
    { head_branch: "main" },
    { head_sha: replacement.head_sha },
    { head_sha: null },
    { status: "completed" },
    { path: ".github/workflows/quick.yml" },
    { event: "workflow_dispatch" },
    { head_repository: { full_name: "someone/ade" } },
  ])
    assert.equal(
      canReplaceFullRun(
        { ...predecessor, ...change },
        replacement,
        repository,
        branch,
      ),
      false,
    );
});
