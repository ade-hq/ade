import { expect, test } from "vitest";
import { createdStillListed } from "./created-worktree";

const main = { task: null };

test("the form names the worktree it made while the core lists it", () => {
  expect(createdStillListed("fix", [main, { task: "fix" }])).toBe("fix");
});

test("the form stops saying that a worktree was created once it is removed", () => {
  expect(createdStillListed("fix", [main, { task: "other" }])).toBeNull();
});

test("the form names no worktree before it made one or before the first list", () => {
  expect(createdStillListed(null, [main])).toBeNull();
  expect(createdStillListed("fix", null)).toBeNull();
});
