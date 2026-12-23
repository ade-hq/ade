import { describe, expect, it } from "vitest";
import { CoreError, type CoreClient } from "../ipc/client";
import { fixtureWelcome } from "../ipc/fake/core";
import type {
  Common_Terminal,
  Common_WorktreeChange,
  Common_worktree_changes_result,
} from "../ipc/wire.generated";
import {
  agentsFirst,
  cutList,
  folderAccess,
  folderIssue,
  readFolder,
} from "./folder-changes";

const project = "project-a";
const look: Common_worktree_changes_result = {
  worktree_id: "folder-a",
  project_id: project,
  branch: "cart-fix",
  head: "a".repeat(40),
  merging: false,
  read_at: "2026-01-01T00:00:00Z",
  files: [],
  total: 0,
  truncated: false,
};

const refusal = (
  code: CoreError["code"],
  details: Record<string, unknown> = {},
) =>
  new CoreError({
    code,
    message: "Refused",
    retryable: false,
    admitted: false,
    details,
  } as CoreError["payload"]);

const file = (
  omitted: Common_WorktreeChange["omitted"] = null,
  count: number | null = null,
): Common_WorktreeChange => ({
  status: "added",
  old_path: null,
  new_path: "a",
  binary: false,
  truncated: false,
  lines: [],
  omitted,
  count,
});

describe("one look at a folder", () => {
  const changed = refusal("conflict", { reason: "changed" });

  /** Answers in turn; the number of reads is what the core was asked for. */
  function core(...answers: (CoreError | Common_worktree_changes_result)[]) {
    const asked: string[] = [];
    return {
      asked,
      request: async (args: { worktree_id: string }) => {
        asked.push(args.worktree_id);
        const answer = answers.shift();
        if (!answer || answer instanceof CoreError) throw answer;
        return answer;
      },
    };
  }

  it("is repeated once when the agent committed meanwhile", async () => {
    const { asked, request } = core(changed, look);
    await expect(readFolder(request, "folder-a", () => true)).resolves.toBe(
      look,
    );
    expect(asked).toEqual(["folder-a", "folder-a"]);
  });

  it("is not repeated a second time", async () => {
    const { asked, request } = core(changed, changed, look);
    await expect(readFolder(request, "folder-a", () => true)).rejects.toBe(
      changed,
    );
    expect(asked).toHaveLength(2);
  });

  it("is not repeated for another refusal or a folder that was left", async () => {
    const gone = refusal("conflict", { state: "missing" });
    const first = core(gone, look);
    await expect(readFolder(first.request, "a", () => true)).rejects.toBe(gone);
    expect(first.asked).toHaveLength(1);
    const second = core(changed, look);
    await expect(readFolder(second.request, "a", () => false)).rejects.toBe(
      changed,
    );
    expect(second.asked).toHaveLength(1);
  });
});

it("tells the refusals of the core apart", () => {
  const issues = [
    refusal("timeout", { what: "repo_queue", after_ms: 5000 }),
    refusal("timeout", { what: "git", after_ms: 10000 }),
    refusal("too_many_requests"),
    refusal("conflict", { reason: "changed" }),
    refusal("conflict", { state: "missing" }),
    refusal("not_found"),
    refusal("conflict", { state: "creating" }),
    refusal("conflict", { state: "removing" }),
    refusal("conflict", { state: "failed" }),
    refusal("unknown_op"),
    refusal("permission_denied"),
    refusal("git_failed"),
    new Error("closed"),
  ].map(folderIssue);
  expect(issues).toEqual([
    "queueBusy",
    "slow",
    "tooMany",
    "moved",
    "gone",
    "gone",
    "creating",
    "removing",
    "failedFolder",
    "older",
    "denied",
    "readError",
    "readError",
  ]);
});

it("asks only a core that can read folders and lets this person read", () => {
  const client = (features: string[], ops: string[]) =>
    ({
      welcome: {
        ...fixtureWelcome,
        features,
        grants: [{ scope: { kind: "project", project_id: project }, ops }],
      },
    }) as unknown as CoreClient;
  const able = client(["worktree_changes"], ["worktree.changes"]);
  expect(folderAccess(undefined, project)).toBe("offline");
  expect(folderAccess(client(["task_diff"], ["*"]), project)).toBe("older");
  expect(
    folderAccess(client(["worktree_changes"], ["task.diff"]), project),
  ).toBe("denied");
  expect(folderAccess(able, "project-b")).toBe("denied");
  expect(folderAccess(able, project)).toBeUndefined();
});

it("counts a list as cut only when changed files have no row", () => {
  const rows = [file(), file("key_name"), file("repository")];
  expect(cutList({ files: rows, total: 3, truncated: true })).toBeUndefined();
  // `npm install`: one row stands for all of them.
  expect(
    cutList({
      files: [...rows, file("folder", 14_210)],
      total: 14_213,
      truncated: false,
    }),
  ).toBeUndefined();
  expect(
    cutList({
      files: [...rows, file("folder", 14_210)],
      total: 14_240,
      truncated: true,
    }),
  ).toEqual({ shown: 3, total: 14_240 });
  expect(
    cutList({ files: [...rows, file("folder")], total: null, truncated: true }),
  ).toEqual({ shown: 3, total: null });
});

it("puts the folders where agents work now first", () => {
  const terminal = (
    title: string,
    worktree_id: string | null,
    agent?: "running" | "ended",
  ) =>
    ({
      id: title,
      title,
      worktree_id,
      state: "running",
      survivors: "none",
      ...(agent ? { agent: { role_id: title, state: agent } } : {}),
    }) as Common_Terminal;
  const folders = ["a", "b", "c", "d"].map((id) => ({ id }));
  expect(
    agentsFirst(folders, [
      terminal("Shell", "a"),
      terminal("Stopped", "b", "ended"),
      terminal("Reviewer", "d", "running"),
      terminal("Developer", "c", "running"),
      terminal("Tester", "c", "running"),
      terminal("PM", null, "running"),
    ]).map(({ folder, agents }) => [folder.id, agents]),
  ).toEqual([
    ["c", ["Developer", "Tester"]],
    ["d", ["Reviewer"]],
    ["a", []],
    ["b", []],
  ]);
});
