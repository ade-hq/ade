import { expect, test } from "vitest";
import type { Worktree } from "../data/projects-source";
import { strings } from "../strings";
import { askEach, byMade, folderTitle, type Unsaved } from "./worktree-table";

const uuid = "01a254bc-f780-7031-8010-000000000099";
const folder = (id: string, more: Partial<Worktree> = {}): Worktree => ({
  id,
  project_id: "project",
  path: `/projects/.worktrees/payments/${id}`,
  location: "sibling",
  task: id,
  branch: `feature/${id}`,
  state: "ready",
  ...more,
});

test("the main copy stands first, then the folders by the time they were made", () => {
  const made = (day: number) => ({
    created_at: `2026-01-0${String(day)}T00:00Z`,
  });
  const all = [
    folder("c", made(3)),
    folder("unknown"),
    folder("b", { ...made(2), state: "failed" }),
    folder("main", { ...made(4), location: "main" }),
    folder("a", made(2)),
  ];
  expect(byMade(all).map(({ id }) => id)).toEqual([
    "main",
    "a",
    "b",
    "c",
    "unknown",
  ]);
});

test("a folder is called by its task, then its branch, and never by an id", () => {
  const tasks = [
    { id: "WEB-1", title: "Card form" },
    { id: "WEB-2", title: "Receipts" },
  ];
  expect(folderTitle(folder(uuid), tasks)).toEqual({
    key: "WEB-1",
    words: "Card form",
    more: 1,
  });
  expect(folderTitle(folder(uuid, { branch: "try-it" }), []).words).toBe(
    "try-it",
  );
  for (const branch of [null, uuid, `feature/${uuid}`])
    expect(folderTitle(folder(uuid, { branch }), []).words).toBe(
      strings.core.worktrees.people.noTask,
    );
  expect(folderTitle(folder("card-form", { branch: null }), []).words).toBe(
    "card-form",
  );
});

test("the main copy is called by its folder, whatever tasks it has", () => {
  const main = folder("payments", { location: "main", path: "/p/payments" });
  expect(folderTitle(main, [{ id: "WEB-1", title: "Card form" }])).toEqual({
    words: "payments",
    more: 0,
  });
});

test("a slow folder holds back no answer but its own, and a refusal is unknown", async () => {
  const said: [string, Unsaved][] = [];
  let release = () => {};
  const slow = new Promise<Unsaved>((done) => {
    release = () => {
      done(7);
    };
  });
  let asked = 0;
  let most = 0;
  const all = askEach(
    ["slow", "b", "refused", "d"],
    async (id) => {
      most = Math.max(most, ++asked);
      try {
        if (id === "slow") return await slow;
        await Promise.resolve();
        if (id === "refused") throw new Error("refused");
        return 0;
      } finally {
        asked -= 1;
      }
    },
    (id, answer) => said.push([id, answer]),
    () => true,
  );
  await expect
    .poll(() => said)
    .toEqual([
      ["b", 0],
      ["refused", null],
      ["d", 0],
    ]);
  release();
  await all;
  expect(said.at(-1)).toEqual(["slow", 7]);
  expect(most).toBe(2);
});

test("a page that was left says nothing more", async () => {
  const said: string[] = [];
  let here = true;
  await askEach(
    ["a", "b", "c", "d"],
    async () => {
      here = false;
      return 0;
    },
    (id) => said.push(id),
    () => here,
  );
  expect(said).toEqual([]);
});
