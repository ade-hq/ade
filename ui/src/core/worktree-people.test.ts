import { expect, test } from "vitest";
import type { Common_Holder, Common_Terminal } from "../ipc/wire.generated";
import type { Task } from "../team/team-source";
import { folderLast, folderNow, folderTasks } from "./worktree-people";

const folder = "folder";

function terminal(
  id: string,
  state: Common_Terminal["state"],
  more: { role?: string; ended?: string; worktree?: string } = {},
): Common_Terminal {
  return {
    id,
    worktree_id: more.worktree ?? folder,
    state,
    survivors: "none",
    ...(more.role ? { agent: { role_id: more.role } } : {}),
    exit: more.ended ? { at: more.ended } : null,
  } as Common_Terminal;
}

const now = (
  terminals: readonly Common_Terminal[],
  holders: readonly Common_Holder[] = [],
  others: readonly Common_Terminal[] = [],
) =>
  folderNow(folder, true, terminals, holders, (id) =>
    [...terminals, ...others].find((item) => item.id === id),
  );

test("a folder names every live terminal in it, agents first", () => {
  const found = now([
    terminal("shell", "running"),
    terminal("worker", "running", { role: "w1" }),
    terminal("reviewer", "starting", { role: "r1" }),
    terminal("ended", "exited", { role: "w2" }),
    terminal("other", "running", { role: "w3", worktree: "elsewhere" }),
  ]);
  expect(found?.terminals.map((item) => item.id)).toEqual([
    "worker",
    "reviewer",
    "shell",
  ]);
});

test("without a connection nobody is said to be in the folder", () => {
  const worker = terminal("worker", "running", { role: "w1" });
  expect(folderNow(folder, false, [worker], [], () => worker)).toBeNull();
});

test("a listed holder counts only while its terminal is live", () => {
  const holders: Common_Holder[] = [
    { kind: "terminal", terminal_id: "worker", state: "running" },
    { kind: "terminal", terminal_id: "quick", state: "running" },
    { kind: "terminal", terminal_id: "gone", state: "running" },
  ];
  const found = now([terminal("worker", "exited", { role: "w1" })], holders, [
    terminal("quick", "running"),
  ]);
  expect(found?.terminals).toEqual([]);
  expect(found?.elsewhere.map((item) => item.id)).toEqual(["quick"]);
  expect(found?.unconfirmed).toBe(false);
});

test("a process whose end was not confirmed is said to be unconfirmed", () => {
  const holders: Common_Holder[] = [
    { kind: "possible_survivors", terminal_id: "worker", generation: 1 },
  ];
  expect(now([], holders)?.unconfirmed).toBe(true);
});

test("the last role is the one whose run in the folder ended last", () => {
  const open = [terminal("w1", "exited", { role: "w1", ended: "2026-01-02" })];
  const closed = [
    // The listing's older copy of an open terminal does not count.
    terminal("w1", "closed", { role: "old", ended: "2026-01-09" }),
    terminal("r1", "closed", { role: "r1", ended: "2026-01-03" }),
    terminal("w2", "closed", { role: "w2", ended: "2026-01-01" }),
    terminal("shell", "closed", { ended: "2026-01-08" }),
    terminal("w3", "closed", {
      role: "w3",
      ended: "2026-01-07",
      worktree: "elsewhere",
    }),
  ];
  expect(folderLast(folder, open, closed)).toEqual({
    roleId: "r1",
    at: "2026-01-03",
    terminalId: null,
  });
  expect(folderLast(folder, open, [])).toEqual({
    roleId: "w1",
    at: "2026-01-02",
    terminalId: "w1",
  });
  expect(folderLast(folder, [], [])).toBeNull();
});

test("a folder's open tasks come before its closed ones", () => {
  const task = (
    id: string,
    status: Task["status"],
    updatedMinutes: number,
    worktreeId: string | null = folder,
  ) => ({ id, status, updatedMinutes, worktreeId }) as Task;
  const found = folderTasks(folder, [
    task("A-1", "merged", 1),
    task("A-2", "working", 9),
    task("A-3", "waiting", 4),
    task("A-4", "working", 0, null),
  ]);
  expect(found.map((item) => item.id)).toEqual(["A-3", "A-2", "A-1"]);
});
