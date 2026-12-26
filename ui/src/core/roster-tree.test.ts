import { expect, test } from "vitest";
import type {
  Common_AdapterRole,
  Common_ControlStartedBy,
  Common_ControlSet,
  Common_Terminal,
} from "../ipc/wire.generated";
import { en } from "../i18n/en";
import { ru } from "../i18n/ru";
import {
  branchNumbers,
  inSight,
  openBranches,
  rosterTree,
  treeRows,
  type TreeRow,
} from "./roster-tree";

const owner = { kind: "owner" } as const;
const by = (role_id: string) => ({ kind: "role", role_id }) as const;

/** Made in the order of the list. */
function team(
  ...members: [
    id: string,
    set: Common_ControlSet | null,
    started_by?: Common_ControlStartedBy,
    state?: Common_Terminal["state"],
  ][]
) {
  const roles = members.map(
    ([id, set, started_by = owner], index) =>
      ({
        id,
        created_at: `2026-01-04T00:00:${String(index).padStart(2, "0")}Z`,
        ...(set ? { control: { set, started_by } } : {}),
      }) as Common_AdapterRole,
  );
  const terminals = members.map(
    ([id, , , state = "running"]) =>
      ({
        id: `tab-${id}`,
        state,
        agent: { role_id: id, state: "running" },
      }) as Common_Terminal,
  );
  return { roles, terminals };
}

const ids = (rows: readonly TreeRow[] = []) => rows.map((row) => row.roleId);
const drawn = ({ roles, terminals }: ReturnType<typeof team>) =>
  rosterTree(treeRows(terminals, [], roles));

test("main roles and whatever the person started stand at the top, the rest under their starter", () => {
  const tree = drawn(
    team(
      ["dev", "worker"],
      ["pm", "pm"],
      ["lead", "lead", by("pm")],
      ["duty", "duty", by("pm")],
      ["maker", "worker", by("lead")],
      ["reviewer", "reviewer", by("lead")],
      ["helper", "worker", by("pm")],
      ["typed", "worker", { kind: "cli" }],
    ),
  );
  expect(ids(tree.top)).toEqual(["pm", "lead", "dev", "duty", "typed"]);
  expect(ids(tree.under.get("lead"))).toEqual(["maker", "reviewer"]);
  expect(ids(tree.under.get("pm"))).toEqual(["helper"]);
});

test("the agents of a removed starter pass to the oldest lead, else to the PM, else to the top", () => {
  const orphan = ["orphan", "worker", by("gone")] as const;
  const lead = drawn(
    team(["pm", "pm"], [...orphan], ["first", "lead"], ["second", "lead"]),
  );
  expect(ids(lead.under.get("first"))).toEqual(["orphan"]);
  const pm = drawn(team([...orphan], ["pm", "pm"]));
  expect(ids(pm.under.get("pm"))).toEqual(["orphan"]);
  const none = drawn(team([...orphan], ["dev", "worker"]));
  expect(ids(none.top)).toEqual(["orphan", "dev"]);
});

test("there is one level, and roles that name each other are not lost", () => {
  const deep = drawn(
    team(
      ["lead", "lead"],
      ["maker", "worker", by("lead")],
      ["helper", "worker", by("maker")],
    ),
  );
  expect(ids(deep.under.get("lead"))).toEqual(["maker", "helper"]);
  const ring = drawn(team(["a", "worker", by("b")], ["b", "worker", by("a")]));
  expect(ids(ring.top)).toEqual(["a", "b"]);
});

test("the order is the roles' age, whatever the tabs' order and the first start", () => {
  const { roles, terminals } = team(
    ["pm", "pm"],
    ["design", "worker"],
    ["lead", "lead"],
  );
  const started = treeRows([...terminals].reverse(), [], roles);
  expect(ids(started)).toEqual(["pm", "design", "lead"]);
  const waits = treeRows(
    terminals.filter(({ id }) => id !== "tab-design"),
    [roles[1]!],
    roles,
  );
  expect(ids(waits)).toEqual(ids(started));
  // A tab whose role the list does not have yet.
  expect(ids(treeRows(terminals, [], roles.slice(1)))).toEqual([
    "design",
    "lead",
    "pm",
  ]);
});

test("a tab whose role is on its way in or already gone is not drawn meanwhile", () => {
  const { roles, terminals } = team(
    ["lead", "lead"],
    ["maker", "worker", by("lead")],
  );
  expect(ids(treeRows(terminals, [], roles.slice(0, 1), true))).toEqual([
    "lead",
  ]);
});

test("a core without the roles' rights gives no tree", () => {
  const tree = drawn(team(["one", null], ["two", null]));
  expect(ids(tree.top)).toEqual(["one", "two"]);
  expect(tree.under.size).toBe(0);
});

test("an open branch grows at its end and keeps the row of an agent that went", () => {
  const all = team(
    ["lead", "lead"],
    ["one", "worker", by("lead")],
    ["two", "worker", by("lead")],
    ["three", "worker", by("lead")],
  );
  const part = (...left: string[]) =>
    drawn({
      roles: all.roles.filter(({ id }) => left.includes(id)),
      terminals: all.terminals.filter(({ agent }) =>
        left.includes(agent!.role_id),
      ),
    });
  const open = (id: string) => id === "lead";
  const first = openBranches(part("lead", "one", "two"), open, undefined);
  expect(ids(first.get("lead"))).toEqual(["one", "two"]);
  const grown = openBranches(part("lead", "two", "three"), open, first);
  expect(grown.get("lead")?.map(({ roleId, gone }) => [roleId, gone])).toEqual([
    ["one", true],
    ["two", undefined],
    ["three", undefined],
  ]);
  // Folding forgets nobody: only leaving the page does.
  const folded = openBranches(part("lead", "two", "three"), () => false, grown);
  expect(ids(folded.get("lead"))).toEqual(["one", "two", "three"]);
  const back = openBranches(part("lead", "two", "three"), open, undefined);
  expect(ids(back.get("lead"))).toEqual(["two", "three"]);
  // A branch nobody opened keeps nothing.
  expect(openBranches(part("lead"), () => false, undefined).size).toBe(0);
});

test("a folded branch leaves in sight whoever needs the person, until it is opened", () => {
  const { roles, terminals } = team(
    ["lead", "lead"],
    ["works", "worker", by("lead")],
    ["asks", "worker", by("lead")],
  );
  const tree = rosterTree(treeRows(terminals, [], roles));
  const folded = () => false;
  const ids = (map: ReturnType<typeof inSight>) =>
    map.get("lead")?.map(({ roleId }) => roleId);
  const asks = inSight(tree, folded, (row) => row.roleId === "asks", undefined);
  expect(ids(asks)).toEqual(["asks"]);
  // Answered, it stays where the person saw it.
  const answered = inSight(tree, folded, () => false, asks);
  expect(ids(answered)).toEqual(["asks"]);
  // Opening the branch or leaving the page ends that.
  const opened = inSight(
    tree,
    (id) => id === "lead",
    () => true,
    answered,
  );
  expect(opened.size).toBe(0);
  expect(inSight(tree, folded, () => false, opened).size).toBe(0);
  expect(inSight(tree, folded, () => false, undefined).size).toBe(0);
});

test("the starter's row counts each agent once, and first whether it needs somebody", () => {
  const { roles, terminals } = team(
    ["lead", "lead"],
    ["works", "worker", by("lead")],
    ["free", "worker", by("lead")],
    ["done", "worker", by("lead"), "exited"],
    ["lost", "worker", by("lead"), "lost"],
  );
  terminals[2]!.agent!.state = "waiting_input";
  const rows = rosterTree(treeRows(terminals, [], roles)).under.get("lead")!;
  expect(branchNumbers(rows, (row) => row.roleId === "lost")).toEqual({
    total: 4,
    working: 1,
    free: 1,
    stopped: 1,
    attention: 1,
  });
});

test("a folded branch counts its agents in the words of their rows", () => {
  for (const { terminal, team } of [en, ru]) {
    const { state, idle } = terminal.role;
    const { working, free, stopped } = team.roster.live.branch;
    for (const [counted, word] of [
      [working(5), state.running],
      [free(5), idle],
      [stopped(5), state.ended],
    ] as const)
      // Russian counts in another form: «Свободен», «свободно: 5».
      expect(counted.toLowerCase()).toContain(word.toLowerCase().slice(0, -2));
  }
});
