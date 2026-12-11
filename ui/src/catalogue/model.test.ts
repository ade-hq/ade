// S11-f (ADE-118): the catalogue's rules the screens rely on. A project on
// «Как в каталоге» follows a later catalogue change, a skipped onboarding
// question turns nothing on, a server of his own name keeps the project
// switch for the other homes, each item switches on its own, memory in his
// Basic Memory waits for consent, and each account folder reports its
// revision, its layer status and its waiting or paused state.
import { flush } from "solid-js";
import { expect, test } from "vitest";
import { createCatalogueSource } from "./demo";
import { demoCatalogueState } from "./demo-data";
import {
  addition,
  conditions,
  homeCounts,
  homeFacts,
  memoryPlan,
  memoryProjectName,
  projectMemory,
  projectMemoryStatus,
  projectServers,
  shadowed,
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
    items: state.items.filter((item) => item.on).map((item) => item.name),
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
  expect(installed(state)).toEqual({ items: [], servers: [], memory: false });
  for (const question of state.questions) actions.skip(question.id);
  actions.finishSetup();
  flush();
  expect(installed(state)).toEqual({ items: [], servers: [], memory: false });
  expect(state.setup.answered).toEqual(state.questions.map((item) => item.id));
  // No server is effective for a project that follows the catalogue,
  // context7, which the first question offers, included.
  const { perProject, everywhere } = projectServers(state, "new");
  expect(perProject.map((row) => row.server.name)).toContain("context7");
  expect(perProject.filter((row) => row.on)).toEqual([]);
  expect(everywhere).toEqual([]);
  expect(projectMemory(state, "new")).toBe(false);
});

test("an answer adds what its picked options name and nothing else", () => {
  const { state, actions } = createCatalogueSource(demoCatalogueState("empty"));
  flush();
  const work = state.questions.find((item) => item.id === "work")!;
  expect(addition(work, [])).toEqual({
    bundles: [],
    servers: [],
    memory: false,
  });
  actions.answer("work", ["design"]);
  flush();
  expect(installed(state).items).toEqual(["figma-to-code", "ui-review"]);
  expect(state.servers.find((item) => item.name === "figma")?.on).toBe(true);
  expect(state.memory).toBe(false);
});

test("a server of his own name names his homes and keeps the switch for the others", () => {
  const { state, actions } = createCatalogueSource(demoCatalogueState("demo"));
  flush();
  expect(server(state, "lotos", "chrome-devtools")).toMatchObject({
    ownerHomes: ["~/.claude"],
    choice: "inherit",
    on: false,
  });
  actions.setProjectServer("lotos", "chrome-devtools", "on");
  flush();
  expect(server(state, "lotos", "chrome-devtools").on).toBe(true);
  expect(server(state, "lotos", "context7").ownerHomes).toEqual([]);
  expect(projectServers(state, "lotos").everywhere).toEqual(["github"]);
  const worst = demoCatalogueState("worst");
  expect(server(worst, "lotos", "context7")).toMatchObject({
    ownerHomes: ["~/.gemini"],
    on: true,
  });
});

test("each skill and rule switches on its own, and his items are listed as his", () => {
  const { state, actions } = createCatalogueSource(demoCatalogueState("demo"));
  flush();
  const on = () => installed(state).items;
  const before = on();
  actions.setItem("skill", "debugging", false);
  flush();
  expect(on()).toEqual(before.filter((name) => name !== "debugging"));
  actions.setItem("rule", "report-format", true);
  flush();
  expect(on()).toContain("report-format");
  expect(state.found.items.map((item) => item.name)).toContain("changelog");
  const review = state.items.find((item) => item.name === "code-review")!;
  expect(shadowed(state, review)).toBe(true);
  const debugging = state.items.find((item) => item.name === "debugging")!;
  expect(shadowed(state, debugging)).toBe(false);
});

test("memory in his Basic Memory waits for consent before it counts as on", () => {
  const { state, actions } = createCatalogueSource(demoCatalogueState("demo"));
  flush();
  expect(projectMemoryStatus(state, "sinitsa")).toBe("off");
  actions.setMemoryDefault(true);
  flush();
  expect(projectMemoryStatus(state, "sinitsa")).toBe("consent");
  actions.registerMemory("sinitsa", "ade-sinitsa");
  flush();
  expect(projectMemoryStatus(state, "sinitsa")).toBe("on");
  expect(projectMemoryStatus(state, "lotos")).toBe("on");
  actions.chooseMemory("bundled");
  flush();
  expect(projectMemoryStatus(state, "granit")).toBe("on");

  const fresh = createCatalogueSource(demoCatalogueState("empty"));
  fresh.actions.setMemoryDefault(true);
  flush();
  expect(projectMemoryStatus(fresh.state, "new")).toBe("unset");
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

  expect(homeCounts(state.homes)).toEqual([
    ["paused", 1],
    ["waiting", 1],
    ["ok", 1],
    ["external", 2],
  ]);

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
