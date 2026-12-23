import { expect, test } from "vitest";
import type { Worktree } from "../data/projects-source";
import type { Common_Holder, Common_Terminal } from "../ipc/wire.generated";
import type { Task } from "../team/team-source";
import {
  byFolder,
  folderLast,
  folderNow,
  folderTasks,
  taskFolder,
} from "./worktree-people";

function terminal(
  id: string,
  state: Common_Terminal["state"],
  more: {
    role?: string;
    agent?: "running" | "at_limit" | "waiting_approval" | "ended";
    ended?: string;
    folder?: string | null;
  } = {},
): Common_Terminal {
  return {
    id,
    title: `title ${id}`,
    worktree_id: more.folder === undefined ? "folder" : more.folder,
    state,
    survivors: "none",
    ...(more.role
      ? {
          agent: {
            role_id: more.role,
            state: more.agent ?? "running",
            state_since: "2026-01-04T00:00:00Z",
          },
        }
      : {}),
    exit: more.ended ? { at: more.ended } : null,
  } as Common_Terminal;
}

const nobodyElse = () => undefined;

test("a folder names every live terminal in it, agents first", () => {
  const found = folderNow(
    true,
    [
      terminal("shell", "running"),
      terminal("worker", "running", { role: "w1" }),
      terminal("reviewer", "starting", { role: "r1" }),
      terminal("limit", "running", { role: "w2", agent: "at_limit" }),
      terminal("asks", "running", { role: "w3", agent: "waiting_approval" }),
      terminal("gone", "exited", { role: "w4" }),
    ],
    [],
    nobodyElse,
  );
  expect(found?.terminals.map((item) => item.id)).toEqual([
    "worker",
    "reviewer",
    "limit",
    "asks",
    "shell",
  ]);
});

test("a stopped agent is not in the folder, and it worked there last", () => {
  const stopped = terminal("w1", "running", { role: "w1", agent: "ended" });
  expect(folderNow(true, [stopped], [], nobodyElse)?.terminals).toEqual([]);
  expect(folderLast([stopped], [])).toEqual({
    roleId: "w1",
    title: "title w1",
    at: "2026-01-04T00:00:00Z",
    terminalId: "w1",
  });
});

test("without a connection nobody is said to be in the folder", () => {
  const worker = terminal("worker", "running", { role: "w1" });
  expect(folderNow(false, [worker], [], nobodyElse)).toBeNull();
});

test("a listed holder of another space counts only while it is live", () => {
  const holders: Common_Holder[] = ["quick", "ended", "unknown"].map((id) => ({
    kind: "terminal",
    terminal_id: id,
    state: "running",
  }));
  const others = [terminal("quick", "running"), terminal("ended", "exited")];
  const found = folderNow(true, [], holders, (id) =>
    others.find((item) => item.id === id),
  );
  expect(found?.elsewhere.map((item) => item.id)).toEqual(["quick"]);
  expect(found?.unconfirmed).toBe(false);
});

test("a process whose end was not confirmed is said to be unconfirmed", () => {
  const holders: Common_Holder[] = [
    { kind: "possible_survivors", terminal_id: "worker", generation: 1 },
  ];
  expect(folderNow(true, [], holders, nobodyElse)?.unconfirmed).toBe(true);
});

test("the last role is the one whose run in the folder ended last", () => {
  const open = [terminal("w1", "exited", { role: "w1", ended: "2026-01-02" })];
  const closed = [
    terminal("r1", "closed", { role: "r1", ended: "2026-01-03" }),
    terminal("w2", "closed", { role: "w2", ended: "2026-01-01" }),
    terminal("shell", "closed", { ended: "2026-01-08" }),
  ];
  expect(folderLast(open, closed)).toMatchObject({
    roleId: "r1",
    terminalId: null,
  });
  expect(folderLast(open, [])).toMatchObject({
    roleId: "w1",
    terminalId: "w1",
  });
  expect(folderLast([], [])).toBeNull();
});

test("a terminal whose folder was deleted counts for no folder", () => {
  const folders = byFolder([
    terminal("a", "running"),
    terminal("b", "exited", { folder: null }),
    terminal("c", "exited", { folder: "other" }),
  ]);
  expect([...folders.keys()]).toEqual(["folder", "other"]);
});

test("a folder's open tasks come before its closed ones", () => {
  const task = (
    id: string,
    status: Task["status"],
    updatedMinutes: number,
    worktreeId: string | null = "folder",
  ) => ({ id, status, updatedMinutes, worktreeId }) as Task;
  const found = folderTasks([
    task("A-1", "merged", 1),
    task("A-2", "working", 9),
    task("A-3", "waiting", 4),
    task("A-4", "working", 0, null),
  ]);
  expect([...found.keys()]).toEqual(["folder"]);
  expect(found.get("folder")?.map((item) => item.id)).toEqual([
    "A-3",
    "A-2",
    "A-1",
  ]);
});

test("a task's folder is found, deleted, absent or not known yet", () => {
  const folder = { id: "folder" } as Worktree;
  const linked = { worktreeId: "folder", branch: "fix" };
  expect(taskFolder(linked, [folder])).toBe(folder);
  expect(taskFolder(linked, null)).toBeNull();
  // The core clears the link of a deleted folder and leaves its branch.
  expect(taskFolder({ worktreeId: null, branch: "fix" }, [])).toBe("deleted");
  expect(taskFolder({ worktreeId: null, branch: null }, [folder])).toBe("none");
});

test("a linked folder that is not listed yet is unknown, not deleted", () => {
  const linked = { worktreeId: "new", branch: "fix" };
  const other = { id: "folder" } as Worktree;
  expect(taskFolder(linked, [])).toBeNull();
  expect(taskFolder(linked, [other])).toBeNull();
  const listed = { id: "new" } as Worktree;
  expect(taskFolder(linked, [other, listed])).toBe(listed);
});
