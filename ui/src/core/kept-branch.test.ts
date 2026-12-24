// ADE-685: the folder is gone and its branch stayed, with the core's reason.
import { expect, test } from "vitest";
import type { Worktrees_BranchOutcome } from "../ipc/wire.generated";
import { strings } from "../strings";
import { keptBranch } from "./kept-branch";

const text = strings.core.worktrees.branchKept;
const branch = "task-2";
const kept = (
  reason?: Worktrees_BranchOutcome["reason"],
  detail?: string,
): Worktrees_BranchOutcome => ({
  outcome: "kept",
  ...(reason && { reason }),
  ...(detail && { detail }),
});

test.each([
  ["not_merged", text.not_merged],
  ["moved", text.moved],
  ["checked_out", text.checked_out],
  ["git_failed", text.git_failed],
  ["interrupted", text.other],
  ["not_tried", text.other],
  [undefined, text.other],
] as const)("a branch kept as %s is named with why", (reason, words) => {
  expect(keptBranch(kept(reason), branch, true)).toEqual({
    line: words(branch),
    detail: null,
  });
});

test("Git's own words stand with its error", () => {
  const detail = "error: cannot lock ref";
  expect(keptBranch(kept("git_failed", detail), branch, true)).toEqual({
    line: text.git_failed(branch),
    detail,
  });
});

test("a project without a main branch claims nothing about the commits", () => {
  expect(keptBranch(kept("not_merged"), branch, false)?.line).toBe(
    text.other(branch),
  );
});

test("nothing is said of a branch that went, was not there or was left on purpose", () => {
  for (const outcome of ["deleted", "not_found", "not_requested"] as const)
    expect(keptBranch({ outcome }, branch, true)).toBeNull();
  // An older core answers without it, and a detached folder has no branch.
  expect(keptBranch(undefined, branch, true)).toBeNull();
  expect(keptBranch(kept("moved"), null, true)).toBeNull();
});
