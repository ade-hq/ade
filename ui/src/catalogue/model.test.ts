// S11-f (ADE-118): the catalogue's rules the screens rely on. A project on
// «Как в каталоге» follows a later catalogue change, a skipped onboarding
// question turns nothing on, and each account folder reports its revision,
// its layer status and its waiting or paused state.
import { flush } from "solid-js";
import { expect, test } from "vitest";
import { createCatalogueSource } from "./demo";
import { demoCatalogueState } from "./demo-data";
import {
  addition,
  conditions,
  homeFacts,
  memoryPlan,
  memoryProjectName,
  projectMemory,
  projectServers,
  writable,
  type CatalogueState,
} from "./model";

function server(state: CatalogueState, key: string, name: string) {
  const row = projectServers(state, key).perProject.find(
    (item) => item.server.name === name,
  );
  if (!row) throw new Error(`no per-project server ${name}`);
  return row;
}

/** Everything that an answer could have turned on. */
function installed(state: CatalogueState) {
  return {
    sets: state.sets.filter((set) => set.on).map((set) => set.id),
    servers: state.servers.filter((item) => item.on).map((item) => item.name),
    memory: state.memory,
  };
}

test("a project server on «Как в каталоге» follows a later catalogue change", () => {
  const { state, actions } = createCatalogueSource(demoCatalogueState("demo"));
  actions.setProjectServer("granit", "context7", "inherit");
  actions.setProjectServer("granit", "figma", "on");
  flush();
  expect(server(state, "granit", "context7").on).toBe(true);

  actions.setServer("context7", false);
  actions.setServer("figma", false);
  flush();
  expect(server(state, "granit", "context7")).toMatchObject({
    choice: "inherit",
    on: false,
  });
  // The project's own choice is not the catalogue's.
  expect(server(state, "granit", "figma").on).toBe(true);

  actions.setServer("context7", true);
  flush();
  expect(server(state, "granit", "context7").on).toBe(true);
});

test("project memory on «Как в каталоге» follows the catalogue default", () => {
  const { state, actions } = createCatalogueSource(demoCatalogueState("demo"));
  flush();
  expect(projectMemory(state, "sinitsa")).toBe(false);
  actions.setMemoryDefault(true);
  flush();
  expect(projectMemory(state, "sinitsa")).toBe(true);
  actions.setProjectMemory("sinitsa", "off");
  actions.setMemoryDefault(false);
  actions.setMemoryDefault(true);
  flush();
  expect(projectMemory(state, "sinitsa")).toBe(false);
});

test("a skipped onboarding question installs nothing", () => {
  const { state, actions } = createCatalogueSource(demoCatalogueState("empty"));
  flush();
  const before = installed(state);
  expect(before.sets).toEqual([]);
  for (const question of state.questions) actions.skip(question.id);
  actions.finishSetup();
  flush();
  expect(installed(state)).toEqual(before);
  expect(state.setup.answered).toEqual(state.questions.map((item) => item.id));
});

test("an answer adds what its picked options name and nothing else", () => {
  const { state, actions } = createCatalogueSource(demoCatalogueState("empty"));
  flush();
  const work = state.questions.find((item) => item.id === "work")!;
  expect(addition(work, [])).toEqual({ sets: [], servers: [], memory: false });
  actions.answer("work", ["design"]);
  flush();
  expect(installed(state).sets).toEqual(["design"]);
  expect(state.servers.find((item) => item.name === "figma")?.on).toBe(true);
  expect(state.memory).toBe(false);
});

test("a server of his own name shows as his and is never switched on by ADE", () => {
  const state = demoCatalogueState("demo");
  const row = server(state, "lotos", "chrome-devtools");
  expect(row.owner).toBe("~/.claude");
  expect(row.on).toBe(false);
  expect(projectServers(state, "lotos").everywhere).toEqual(["github"]);
});

test("each home reports its revision, its layer status and its waiting or paused state", () => {
  const state = demoCatalogueState("demo");
  const facts = Object.fromEntries(
    state.homes.map((home) => [home.id, homeFacts(state, home)]),
  );
  expect(facts["claude-1"]).toMatchObject({
    revision: { kind: "current" },
    layer: { kind: "not_needed" },
    state: { kind: "ade", projection: { state: "ok" } },
  });
  expect(facts["codex-1"]).toMatchObject({
    revision: { kind: "older" },
    state: { kind: "ade", projection: { state: "waiting" }, running: 3 },
  });
  expect(facts["qwen-1"]?.state).toMatchObject({
    projection: { state: "paused" },
  });
  expect(facts["own-claude"]).toMatchObject({
    revision: { kind: "current" },
    layer: { kind: "check", total: 10, check: { present: 9, changed: 1 } },
    state: { kind: "external" },
  });

  state.layer!.state = "off";
  expect(homeFacts(state, state.homes[3]!)).toMatchObject({
    revision: { kind: "no_layer" },
    layer: { kind: "off" },
  });
});

test("the layer is written only when every condition of 1.5 holds", () => {
  const usual = demoCatalogueState("demo").layer!;
  expect(writable(usual)).toBe(true);
  const worst = demoCatalogueState("worst").layer!;
  expect(writable(worst)).toBe(false);
  expect(
    Object.fromEntries(
      conditions(worst).map((item) => [item.id, item.blockers.length]),
    ),
  ).toEqual({ no_local: 0, own_roots: 2, no_global: 1, version: 1 });

  const { state, actions } = createCatalogueSource(demoCatalogueState("worst"));
  actions.disableLayer();
  actions.writeLayer();
  flush();
  expect(state.layer?.state).toBe("off");
});

test("memory in his Basic Memory names a free project and the folder it will use", () => {
  expect(memoryProjectName("granit", ["main", "ade-granit"])).toBe(
    "ade-granit-2",
  );
  const usual = demoCatalogueState("demo");
  expect(memoryPlan(usual, "granit", "demo-granit")).toEqual({
    name: "ade-granit-2",
    folder: "~/.local/share/ade/memory/demo-granit/notes",
    command:
      "~/.local/bin/basic-memory project add ade-granit-2 ~/.local/share/ade/memory/demo-granit/notes --local",
  });
  const rooted = demoCatalogueState("worst");
  expect(memoryPlan(rooted, "granit", "demo-granit")?.folder).toBe(
    "~/Заметки/ade-granit",
  );
});
