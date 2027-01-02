import { flush } from "solid-js";
import { afterAll, beforeAll, expect, test } from "vitest";
import type { CoreClient } from "../ipc/client";
import { language, setLanguage, type Language } from "../strings";
import {
  closedAt,
  firstLine,
  freedBy,
  groupOf,
  ignoredNames,
  isTicked,
  outcomeLine,
  readPlan,
  reasonLines,
  refusedFolder,
  removedBy,
  type CleanupFolder,
  type CleanupNames,
} from "./worktree-cleanup";

const before = language();
function use(chosen: Language) {
  setLanguage(chosen);
  flush();
}
beforeAll(() => use("en"));
afterAll(() => use(before));

const plan = { mode: "suggest", days: 3 } as const;
const nobody: CleanupNames = {
  terminal: () => undefined,
  agent: () => undefined,
  task: () => undefined,
};

function folder(
  reason: CleanupFolder["reason"],
  details: CleanupFolder["details"] = {},
  more: Partial<CleanupFolder> = {},
): CleanupFolder {
  return {
    worktree_id: "folder",
    branch: "fix",
    head: "a".repeat(40),
    task_ids: [],
    reason,
    holds: reason === null ? null : "all",
    details,
    partly_removed: false,
    ...more,
  };
}

const lines = (item: CleanupFolder, names: Partial<CleanupNames> = {}) =>
  reasonLines(item, plan, { ...nobody, ...names });

test("only a folder that nothing keeps starts ticked, and one that stays never is", () => {
  const ready = folder(null);
  const byHand = folder("no_closed_task", {}, { holds: "automatic" });
  const stays = folder("uncommitted", { modified: 1, untracked: 0 });
  expect([ready, byHand, stays].map(groupOf)).toEqual([
    "ready",
    "byHand",
    "stays",
  ]);
  const ticks = (choice?: Parameters<typeof isTicked>[1], refused = false) =>
    [ready, byHand, stays].map((item) => isTicked(item, choice, refused));
  expect(ticks()).toEqual([true, false, false]);
  // A removal left it: the person ticks it again, not the page.
  expect(ticks(undefined, true)).toEqual([false, false, false]);

  const chosen = { reason: "no_closed_task", ticked: true } as const;
  expect(isTicked(byHand, chosen, false)).toBe(true);
  // The tick was for another state of the folder.
  expect(
    isTicked({ holds: "automatic", reason: "pushed_only" }, chosen, false),
  ).toBe(false);
  expect(isTicked(stays, { reason: "uncommitted", ticked: true }, false)).toBe(
    false,
  );
});

test("a removal that was cut off can be finished until something new is there", () => {
  const cut =
    "The removal was cut off half way, and some files are already deleted. The branch is intact, and the removal can be finished.";
  expect(lines(folder(null, {}, { partly_removed: true }))).toEqual([cut]);
  expect(
    lines(
      folder(
        "uncommitted",
        { modified: 1, untracked: 2 },
        { partly_removed: true },
      ),
    ),
  ).toEqual([
    "The removal was cut off half way, and the folder has new files: 3. Move them elsewhere, then finish the removal.",
  ]);
  expect(lines(folder("busy", {}, { partly_removed: true }))).toEqual([
    cut,
    "The folder is being created or removed right now.",
  ]);
});

test("a reason names what it knows and reads whole without it", () => {
  const terminals = folder("in_use", { terminal_ids: ["t1", "t2"] });
  expect(lines(terminals)).toEqual(["It stays: a terminal is open here."]);
  const terminal = (id: string) => (id === "t1" ? "Developer 2" : undefined);
  expect(lines(terminals, { terminal })).toEqual([
    "It stays: terminal “Developer 2” is open here.",
  ]);
  expect(lines(terminals, { terminal: (id) => `Tab ${id}` })).toEqual([
    "It stays: terminals “Tab t1” and “Tab t2” are open here.",
  ]);

  const tasks = folder("task_open", { task_ids: ["k1", "k2"] });
  expect(lines(tasks)).toEqual(["The task is still open."]);
  expect(lines(tasks, { task: (id) => id.toUpperCase() })).toEqual([
    "Tasks K1, K2 are still open.",
  ]);

  const agent = folder("will_resume");
  expect(lines(agent)).toEqual([
    "An agent is due to continue here. Let it continue or stop it.",
  ]);
  expect(lines(agent, { agent: () => "Developer 2" })).toEqual([
    "Agent Developer 2 is due to continue here. Let it continue or stop it.",
  ]);
  expect(lines(folder("locked", { lock_reason: null }))).toEqual([
    "The folder is locked in Git. Unlock it with git worktree unlock.",
  ]);
  expect(
    lines(folder("outside_program", { programs: ["vite", "node"] })),
  ).toEqual([
    "It stays: programs “vite” and “node” are running in the folder.",
  ]);
});

test("what comes before a removal is said only where the page knows it", () => {
  const first = (of: CleanupFolder) => firstLine(of, nobody);
  expect(
    firstLine(folder("in_use", { terminal_ids: ["t1"] }), {
      ...nobody,
      terminal: () => "Developer 2",
    }),
  ).toBe("First finish the work in terminal “Developer 2”.");
  expect(first(folder("in_use"))).toBe(
    "First finish the work in the terminal.",
  );
  // The core lets a person remove it, so the page only asks.
  expect(first(folder("outside_program", { programs: ["vite"] }))).toBeNull();
  expect(first(folder("uncommitted", { modified: 7 }))).toBe(
    "First commit the files or delete them.",
  );
  expect(first(folder("ignored_files"))).toBeNull();
  expect(first(folder(null))).toBeNull();
  // One that was cut off says it in its own words.
  expect(
    first(folder("uncommitted", { untracked: 2 }, { partly_removed: true })),
  ).toBeNull();
});

test("the same reason says what it keeps the folder from", () => {
  const checked = (holds: "all" | "automatic") =>
    lines(folder("not_checked", { what: "outside_program" }, { holds }));
  expect(checked("all")[0]).toMatch(/could not be checked, so it stays/);
  expect(checked("automatic")[0]).toMatch(/so it only suggests\.$/);

  const until = "2026-12-24T09:00:00.000Z";
  const waiting = folder("waiting", { until }, { holds: "automatic" });
  expect(closedAt(until, 3)).toBe("2026-12-21T09:00:00.000Z");
  expect(lines(waiting)[0]).toMatch(/^The task closed .+\.$/);
  expect(
    reasonLines(waiting, { mode: "automatic", days: 3 }, nobody)[0],
  ).toMatch(/^Can be removed automatically .+\.$/);
  // A folder from before the update waits from its record, not from the close.
  const closed = "2026-11-02T09:00:00.000Z";
  const named = (closed_at: string | null) =>
    lines(folder("waiting", { until, closed_at }, { holds: "automatic" }));
  expect(named(closed)).not.toEqual(lines(waiting));
  expect(named(closedAt(until, 3))).toEqual(lines(waiting));
  expect(named(null)).toEqual(lines(waiting));
  expect(lines(folder("removal_failed", { code: "git_failed" }))).toEqual([
    "The last removal failed: Git returned an error. adehq will try again.",
  ]);
});

test("files whose names are cut are counted", () => {
  const groups = (count: number) =>
    Array.from({ length: count }, (_, at) => ({
      path: `.env${String(at)}`,
      files: at === 0 ? 3 : 1,
    }));
  expect(ignoredNames({ groups: groups(2), count: 4 })).toBe(
    ".env0 (3), .env1",
  );
  expect(ignoredNames({ groups: groups(7), count: 9 })).toBe(
    ".env0 (3), .env1, .env2, .env3, .env4 and 2 more, 9 files in all",
  );
  // The core cut the list before the page did, so how many more is unknown.
  expect(ignoredNames({ groups: groups(100), count: 5000 })).toBe(
    ".env0 (3), .env1, .env2, .env3, .env4, 5,000 files in all",
  );
});

test("a refused removal says why in place of the list", () => {
  const listed = folder(null);
  const changed = refusedFolder(listed, { reason: "changed_since_plan" })!;
  expect(groupOf(changed)).toBe("stays");
  expect(lines(changed)).toEqual([
    "The folder changed while the list was open. It stays.",
  ]);
  const files = refusedFolder(listed, {
    reason: "uncommitted",
    modified: 0,
    untracked: 1,
  })!;
  expect(lines(files)).toEqual([
    "It stays: some files are not saved in Git (1).",
  ]);
  expect(refusedFolder(listed, { reason: "from_a_newer_core" })).toBeNull();
  expect(refusedFolder(listed, {})).toBeNull();
});

test("the plan is read page by page, and named folders in parts of twenty", async () => {
  const asked: Record<string, unknown>[] = [];
  const request = (_: string, args: Record<string, unknown>) => {
    asked.push(args);
    const after = typeof args.after === "string";
    const item = (id: string, reason: CleanupFolder["reason"]) => ({
      ...folder(reason),
      worktree_id: id,
    });
    // Named folders are answered by name, and the last of them is pinned.
    if (Array.isArray(args.worktree_ids))
      return Promise.resolve({
        ...plan,
        folders: args.worktree_ids.map((id: string) =>
          item(id, id === "20" ? "pinned" : null),
        ),
        next: null,
      });
    return Promise.resolve({
      ...plan,
      folders: after
        ? [item("b", null)]
        : [item("main", "main_folder"), item("a", null)],
      next: after ? null : "a",
    });
  };
  const client = { request } as unknown as Pick<CoreClient, "request">;
  const judged: number[] = [];
  const all = await readPlan(client, "p", null, (count) => judged.push(count));
  expect([...all.folders.keys()]).toEqual(["a", "b"]);
  expect(judged).toEqual([1, 2]);
  expect(asked).toEqual([{ project_id: "p" }, { project_id: "p", after: "a" }]);

  asked.length = 0;
  const ids = Array.from({ length: 21 }, (_, at) => String(at));
  const named = await readPlan(client, "p", ids);
  expect(asked.map((args) => args.worktree_ids)).toEqual([
    ids.slice(0, 20),
    ["20"],
  ]);
  expect([...named.folders.keys()]).toEqual(ids);
  expect(named.folders.get("19")).toMatchObject({ reason: null, holds: null });
  expect(named.folders.get("20")).toMatchObject({
    reason: "pinned",
    holds: "all",
  });
});

test("the plan names the core's last check, and none before the first one", async () => {
  const at = "2026-03-05T12:40:00.000Z";
  const answers = [null, { at }];
  const request = () =>
    Promise.resolve({
      ...plan,
      folders: [],
      next: null,
      last_pass: answers.shift(),
    });
  const client = { request } as unknown as Pick<CoreClient, "request">;
  expect((await readPlan(client, "p", null)).lastCheck).toBeNull();
  expect((await readPlan(client, "p", null)).lastCheck).toBe(at);
});

test("the freed space counts these removals or is not named", () => {
  const entries = [
    { op_id: "a", freed_bytes: 5 },
    { op_id: "b", freed_bytes: 7 },
    { op_id: "c", freed_bytes: null },
  ];
  expect(freedBy(entries, ["a", "b"])).toBe(12);
  expect(freedBy(entries, ["a", "c"])).toBeNull();
  expect(freedBy(entries, ["a", "gone"])).toBeNull();
});

test("the history says who removed a folder and what is left of it", () => {
  const entry = {
    op_id: "a",
    at: "2026-12-24T09:00:00.000Z",
    path: "/projects/.worktrees/alpha/fix",
    branch: "fix",
    task_ids: [],
    by: { kind: "role", key: "lead" },
    outcome: "removed",
    freed_bytes: 1,
  } as const;
  const row = (more: object) =>
    ({ ...entry, ...more }) as unknown as Parameters<typeof outcomeLine>[0];
  expect(removedBy(row({}).by)).toBe("lead");
  const unknown = row({ by: { kind: "role", key: null } }).by;
  expect(removedBy(unknown)).toBe("by an agent");
  use("ru");
  const inRussian = removedBy(unknown);
  use("en");
  expect(inRussian).toBe("агентом");
  expect(removedBy(row({ by: { kind: "owner" } }).by)).toBe("by you");
  expect(outcomeLine(row({}))).toBeNull();
  expect(
    outcomeLine(row({ outcome: "leftover", leftover_path: "/left" })),
  ).toBe("The folder was not deleted completely. What is left: /left");
  expect(outcomeLine(row({ outcome: "failed", code: "git_failed" }))).toBe(
    "Could not be removed: Git returned an error",
  );
});
