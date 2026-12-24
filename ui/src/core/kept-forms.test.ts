// ADE-673: what stood in the open start forms is there when the page is loaded
// again, for the same project only, until a form is closed or its agent starts.
import { createRoot, flush } from "solid-js";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { createKeptForms, roleStarted } from "./kept-forms";

let stored: Map<string, string>;
beforeEach(() => {
  stored = new Map();
  vi.stubGlobal("sessionStorage", {
    getItem: (key: string) => stored.get(key) ?? null,
    setItem: (key: string, value: string) => stored.set(key, value),
    removeItem: (key: string) => stored.delete(key),
  });
});
afterEach(() => vi.unstubAllGlobals());

/** One load of the project's page. */
function load(projectId: string) {
  const page = createRoot((leave) => ({
    leave,
    forms: createKeptForms(projectId),
  }));
  flush();
  return page;
}

const values = (draft: object) =>
  Object.fromEntries(
    Object.entries(draft)
      .filter(([, field]) => typeof field !== "function")
      .map(([name, field]) => [name, (field as [() => unknown])[0]()]),
  );

test("the start form comes back for its project until it is closed", () => {
  const before = load("one");
  const { overview, client } = before.forms;
  overview.opened[1](true);
  overview.account[1]({ id: "a", name: "Work" });
  overview.language[1]("en");
  overview.managed[1](true);
  client[1]({ client: "codex" });
  flush();
  const left = values(overview);
  before.leave();

  const other = load("two");
  expect(values(other.forms.overview)).toEqual(
    values(load("three").forms.overview),
  );
  expect(other.forms.client[0]()).toBeUndefined();

  const after = load("one");
  expect(values(after.forms.overview)).toEqual(left);
  expect(after.forms.client[0]()).toEqual({ client: "codex" });
  // «Терминалы» has a form of its own.
  expect(after.forms.terminals.opened[0]()).toBe(false);

  after.forms.overview.clear();
  flush();
  expect(stored.size).toBe(0);
  expect(load("one").forms.overview.opened[0]()).toBe(false);
});

test("«Добавить роль» comes back with the role that was sent", () => {
  const before = load("one");
  const { role } = before.forms;
  role.opened[1](true);
  role.key[1]("role-other-1");
  role.name[1]("Ревьюер");
  role.task[1]("");
  flush();
  const left = values(role);
  before.leave();

  const after = load("one");
  expect(values(after.forms.role)).toEqual(left);
  after.forms.role.clear();
  flush();
  expect(stored.size).toBe(0);
  expect(values(load("one").forms.role)).toMatchObject({
    opened: false,
    key: undefined,
    name: "",
    task: null,
  });
});

test.each([
  ["nothing that can be read", "{"],
  ["something else", "[1]"],
  ["forms that are no forms", '{"overview":1,"role":[],"client":"codex"}'],
])("a page starts with empty forms on %s", (_, saved) => {
  const empty = values(load("two").forms.role);
  stored.set("ade.startForms.v1.one", saved);
  const { forms } = load("one");
  expect(forms.overview.opened[0]()).toBe(false);
  expect(values(forms.role)).toEqual(empty);
  expect(forms.client[0]()).toBeUndefined();
});

test("without storage the forms work until the page is loaded again", () => {
  const refuse = () => {
    throw new Error("storage is off");
  };
  vi.stubGlobal("sessionStorage", {
    getItem: refuse,
    setItem: refuse,
    removeItem: refuse,
  });
  const { forms } = load("one");
  forms.role.opened[1](true);
  forms.role.name[1]("Ревьюер");
  flush();
  expect(forms.role.name[0]()).toBe("Ревьюер");
});

test("a storage that got full leaves no older choices", () => {
  const before = load("one");
  const { role } = before.forms;
  role.opened[1](true);
  role.task[1]("Look at the export");
  flush();
  expect(stored.size).toBe(1);
  vi.stubGlobal("sessionStorage", {
    getItem: (key: string) => stored.get(key) ?? null,
    setItem: () => {
      throw new Error("full");
    },
    removeItem: (key: string) => stored.delete(key),
  });
  role.task[1]("Look at the export of December");
  flush();
  expect(role.task[0]()).toBe("Look at the export of December");
  expect(load("one").forms.role.opened[0]()).toBe(false);
});

test("a sent role has started once its agent has, not when it could not be", () => {
  const roles = [{ id: "r", key: "role-other-1" }];
  const tab = (state: string, reason?: string) =>
    [
      { agent: { role_id: "r" }, state, exit: reason ? { reason } : null },
    ] as unknown as Parameters<typeof roleStarted>[2];
  const started = (tabs: Parameters<typeof roleStarted>[2]) =>
    roleStarted("role-other-1", roles, tabs);
  // Refused before the core made the role, or the lists are not read yet.
  expect(roleStarted("role-other-1", [], tab("running"))).toBe(false);
  expect(started([])).toBe(false);
  expect(started(tab("starting"))).toBe(false);
  expect(started(tab("exited", "spawn_failed"))).toBe(false);
  expect(started(tab("running"))).toBe(true);
  expect(started(tab("exited", "exited"))).toBe(true);
  expect(roleStarted("role-other-2", roles, tab("running"))).toBe(false);
});
