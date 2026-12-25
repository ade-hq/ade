// ADE-851: what the main folder is on, from its row and its project's state.
import { describe, expect, test } from "vitest";
import { folderHead } from "./folder-head";

const row = (branch: string | null) => ({ branch, state: "ready" as const });

describe("the branch a project's folder is on", () => {
  test("is the branch of the main row", () => {
    expect(folderHead("ok", row("feat/x"))).toEqual({
      kind: "branch",
      name: "feat/x",
    });
  });

  test("is no branch on a detached commit", () => {
    expect(folderHead("ok", row(null))).toEqual({
      kind: "detached",
      commit: null,
    });
    const head = "9a9b4721c3d5e7f9a1b3c5d7e9f1a3b5c7d9e1f3";
    expect(folderHead("ok", { ...row(null), head })).toEqual({
      kind: "detached",
      commit: "9a9b472",
    });
  });

  test("is unread without a row, or with another repository at the path", () => {
    expect(folderHead("ok", undefined)).toEqual({ kind: "unread" });
    expect(folderHead("identity_changed", row("feat/x"))).toEqual({
      kind: "unread",
    });
  });

  test("is gone with the folder", () => {
    expect(folderHead("missing", row("feat/x"))).toEqual({ kind: "gone" });
    expect(folderHead("ok", { branch: "feat/x", state: "missing" })).toEqual({
      kind: "gone",
    });
  });
});
