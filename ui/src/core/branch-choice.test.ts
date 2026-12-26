import { expect, test, vi } from "vitest";
import { finishBranchPick } from "./branch-choice";

test("a save refusal stays separate from a successful preparation", async () => {
  const error = new Error("save refused");
  const accept = vi.fn(async () => {
    throw error;
  });
  const refuse = vi.fn();
  await expect(
    finishBranchPick(
      async () => ({ ref: "refs/remotes/origin/release" }),
      accept,
      refuse,
    ),
  ).rejects.toBe(error);
  expect(accept).toHaveBeenCalledWith("refs/remotes/origin/release");
  expect(refuse).not.toHaveBeenCalled();
});
