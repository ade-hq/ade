// S11-f (ADE-118): what the «Навыки и MCP» screens read and change, in the
// shapes of the homes contract (docs/contracts/homes.md 1.3, 1.5, 2.5 and
// section 4) and of the projection state S11-b (ADE-108) adds to the account.
// No wire carries the catalogue yet (S11-j keeps its record in the source),
// so the demo source fills these; a core source replaces it once the wire
// reads and writes it. Plain data and pure functions only, so the rules here
// are tested without a page.
import type { ClientIconId } from "../clients/marks";

/** A project's choice for memory or a server: follow the catalogue, or its own (2.5). */
export type Choice = "inherit" | "on" | "off";
export const choices: readonly Choice[] = ["inherit", "on", "off"];

/** Where a catalogue server goes (2.5): per launch with a project switch, or every project. */
export type Place = "projects" | "everywhere";
export const places: readonly Place[] = ["projects", "everywhere"];

export type ItemKind = "skill" | "rule";

/** One skill or rule of ADE's catalogue, on or off on its own (2.5). */
export interface CatalogueItem {
  /** Its name in the source: the skill's folder or the rule's file. */
  name: string;
  kind: ItemKind;
  on: boolean;
  /** The description its own file gives, as written there. */
  description: string;
  /** The file in ADE's source. */
  path: string;
  /** The onboarding recommendation that adds it; bundles exist only there. */
  bundle: string | null;
}

/** An item of his Rulesync tree, listed «из вашего Rulesync»: his file decides it. */
export interface OwnItem {
  name: string;
  kind: ItemKind;
  path: string;
}

export interface CatalogueServer {
  name: string;
  on: boolean;
  place: Place;
  /** A remote server that needs Codex's own sign-in: Codex gets it only «Везде» (2.5). */
  codex_oauth: boolean;
}

/** 1.3 "Rulesync source" and "Rulesync version"; a `null` version is `unknown`. */
export interface FoundRulesync {
  source: string;
  version: string | null;
  /** His plain homes its targets reach. */
  homes: string[];
}

/** 1.3 "Basic Memory". */
export interface FoundMemory {
  version: string | null;
  /** On the verified list of 4.1, so option A can be offered. */
  verified: boolean;
  /** The program `basic-memory` resolves to. */
  program: string;
  config_dir: string;
  /** His `project_root`: every new project goes into `<project_root>/<name>` (4.2). */
  project_root: string | null;
  /** His project names, without their paths (1.3). */
  projects: string[];
}

/** 1.3 "MCP server names": a server of his in one of his homes, by name only. */
export interface OwnServer {
  name: string;
  home: string;
  /** His own memory server, which stays as it is (4.2). */
  memory: boolean;
}

export interface Found {
  rulesync: FoundRulesync | null;
  memory: FoundMemory | null;
  servers: OwnServer[];
  /** Items of his tree, listed «из вашего Rulesync»: his file decides them. */
  items: OwnItem[];
}

/** 1.5 "When ADE writes the file": why the line is shown and not written. */
export type Blocker =
  | { kind: "no_root_key" }
  | { kind: "invalid_roots" }
  | { kind: "relative_entry"; entry: string }
  | { kind: "second_base_file"; file: string }
  | { kind: "existing_local_file" }
  | { kind: "global_key"; file: "base" | "local" }
  | { kind: "version_below"; version: string }
  | { kind: "version_unknown" }
  | { kind: "layer_named" };

/** The line, the file it belongs in and what it assumes (1.5). */
export interface LayerLine {
  base_file: string;
  working_folder: string;
  local_file: string;
  /** The layer first, then his roots in his order. */
  roots: string[];
  /** The exact content of the file ADE would create. */
  content: string;
}

/** 1.5: `off`, the line `shown` for him to add, or the file `written` by ADE. */
export type LineState = "off" | "shown" | "written";

/** A generated copy that may stay in his home after its item left the layer (1.5). */
export interface Remnant {
  item: string;
  path: string;
  /** Folded into a file his run rewrites whole, so it goes at his next run. */
  folded: boolean;
}

export interface Layer {
  state: LineState;
  line: LayerLine;
  blockers: Blocker[];
  /** The revision of the last layer build. */
  revision: string | null;
  remnants: Remnant[];
}

/** 1.5 "The check, per item", counted for one of his homes. */
export interface LayerCheck {
  /** The layer revision the check found there; `null` before his first run. */
  revision: string | null;
  present: number;
  /** «ждёт запуска вашего Rulesync». */
  missing: number;
  /** His item of the same name wins, or the path holds something else. */
  changed: number;
  unverified: number;
}

/** S11-b's `ProjectionStateName` (accounts wire, ADE-108). */
export type ProjectionState = "never" | "ok" | "waiting" | "paused" | "failed";

/** S11-b's `AccountProjectionReason`, as merged with ADE-108. */
export type ProjectionReason =
  | "client_running"
  | "foreign_write"
  | "link"
  | "not_approved"
  | "plan_version"
  | "unsupported_source"
  | "unexpected_output"
  | "literal_secret"
  | "guard"
  | "rulesync"
  | "source"
  | "io";

/** S11-b's `AccountProjectionState`, the fields this screen shows. */
export interface HomeProjection {
  state: ProjectionState;
  reason: ProjectionReason | null;
  /** Absolute paths, as the wire carries them. */
  paths: string[];
}

/** An account folder: one ADE writes (`projection: ade`), or one of his own. */
export type Home =
  | {
      kind: "ade";
      id: string;
      name: string;
      client: ClientIconId;
      /** The source revision of the home's last manifest; `null` before the first. */
      revision: string | null;
      projection: HomeProjection;
      /** The account's agents running now. */
      running: number;
    }
  | {
      kind: "external";
      id: string;
      name: string;
      client: ClientIconId;
      /** The layer check in this home; `null` while the layer is off. */
      layer: LayerCheck | null;
    };

/** The two first-run choices (option A or B), for the layer and for memory. */
export type LayerMode = "layer" | "keep";
export type MemoryMode = "owner" | "bundled";

export interface Setup {
  layer: LayerMode | null;
  memory: MemoryMode | null;
  /** The questions answered or skipped, by id. */
  answered: string[];
  done: boolean;
}

/** What one onboarding answer adds: the items of its bundles, servers, memory for new projects. */
export interface Addition {
  bundles: string[];
  servers: string[];
  memory: boolean;
}

export interface QuestionOption {
  id: string;
  adds: Addition;
}

export interface Question {
  id: string;
  /** One answer, or any number of them. */
  many: boolean;
  options: QuestionOption[];
}

/** A shared memory workspace the owner named for several projects (4.3, access scope). */
export interface SharedMemory {
  name: string;
  projects: string[];
}

export interface ProjectChoices {
  memory: Choice;
  /** This project only, or the shared workspace. */
  scope: "own" | "shared";
  servers: Record<string, Choice>;
  /** The Basic Memory project ADE registered for it in option A, once consented. */
  memory_project: string | null;
}

export interface CatalogueState {
  found: Found;
  setup: Setup;
  /** `null` without a Rulesync source: there is nothing to add a layer to. */
  layer: Layer | null;
  items: CatalogueItem[];
  servers: CatalogueServer[];
  /** Memory in the catalogue: off by default (2.5). */
  memory: boolean;
  /** The source's current revision. */
  revision: string;
  /** ADE's data folder, `~/.local/share/ade` on Linux, as the screens show paths. */
  data_dir: string;
  homes: Home[];
  questions: Question[];
  shared: SharedMemory | null;
  /** Each project's own choices, by project key. */
  projects: Record<string, ProjectChoices>;
}

export function blankProject(): ProjectChoices {
  return { memory: "inherit", scope: "own", servers: {}, memory_project: null };
}

/** The effective value (2.5): the project's choice, else the catalogue's. */
export function effective(choice: Choice, catalogue: boolean): boolean {
  return choice === "inherit" ? catalogue : choice === "on";
}

export function projectChoices(
  state: CatalogueState,
  key: string,
): ProjectChoices {
  return state.projects[key] ?? blankProject();
}

export function projectMemory(state: CatalogueState, key: string): boolean {
  return effective(projectChoices(state, key).memory, state.memory);
}

/**
 * What memory is for a project: off, on, waiting for his consent to the
 * Basic Memory project of option A (4.2), or on with no memory mode chosen.
 * Until consent no project exists, so no launch gets ADE's memory entry.
 */
export type MemoryStatus = "off" | "on" | "consent" | "unset";

export function projectMemoryStatus(
  state: CatalogueState,
  key: string,
): MemoryStatus {
  if (!projectMemory(state, key)) return "off";
  const mode = state.setup.memory;
  if (mode === null) return "unset";
  if (mode === "owner" && projectChoices(state, key).memory_project === null)
    return "consent";
  return "on";
}

/** His homes that have a server of this name (1.3 "MCP server names"). */
export function ownerHomes(state: CatalogueState, name: string): string[] {
  return [
    ...new Set(
      state.found.servers
        .filter((own) => own.name === name)
        .map((own) => own.home),
    ),
  ];
}

/** A «По проектам» server as the project tab shows it. */
export interface ProjectServer {
  server: CatalogueServer;
  choice: Choice;
  /** The project's effective value (2.5). */
  on: boolean;
  /**
   * His homes with a server of this name. A launch in one of them leaves
   * ADE's entry out and his runs; every other home gets the effective value
   * (2.5 "Names"), so the project switch stays.
   */
  ownerHomes: string[];
}

export function projectServers(
  state: CatalogueState,
  key: string,
): { perProject: ProjectServer[]; everywhere: string[] } {
  const project = projectChoices(state, key);
  const perProject = state.servers
    .filter((server) => server.place === "projects")
    .map((server) => {
      const choice = project.servers[server.name] ?? "inherit";
      return {
        server,
        choice,
        on: effective(choice, server.on),
        ownerHomes: ownerHomes(state, server.name),
      };
    });
  const everywhere = state.servers
    .filter((server) => server.place === "everywhere" && server.on)
    .map((server) => server.name);
  return { perProject, everywhere };
}

/** An item of his with the same name and kind: his wins (1.5), so ADE's stays out there. */
export function shadowed(state: CatalogueState, item: CatalogueItem): boolean {
  return state.found.items.some(
    (own) => own.name === item.name && own.kind === item.kind,
  );
}

/** What the per-home status says, as tags the strings turn into words. */
export type HomeRevision =
  | { kind: "none" }
  /** His folder with no layer check: ADE has no revision of its own there. */
  | { kind: "no_layer" }
  | { kind: "current"; revision: string }
  | { kind: "older"; revision: string; current: string };

export type HomeLayer =
  | { kind: "not_needed" }
  | { kind: "off" }
  | { kind: "check"; check: LayerCheck; total: number };

export type HomeState =
  | { kind: "ade"; projection: HomeProjection; running: number }
  | { kind: "external" };

export interface HomeFacts {
  revision: HomeRevision;
  layer: HomeLayer;
  state: HomeState;
}

function revisionFact(
  revision: string | null,
  current: string | null,
): HomeRevision {
  if (revision === null) return { kind: "none" };
  if (current === null || revision === current)
    return { kind: "current", revision };
  return { kind: "older", revision, current };
}

/**
 * Each home's revision, its layer status and its waiting or paused state.
 * A home ADE writes needs no layer: ADE generates it from its own source and
 * his tree (1.5 "ADE's own homes"). His home has the layer's per-item check.
 */
export function homeFacts(state: CatalogueState, home: Home): HomeFacts {
  if (home.kind === "ade") {
    return {
      revision: revisionFact(home.revision, state.revision),
      layer: { kind: "not_needed" },
      state: {
        kind: "ade",
        projection: home.projection,
        running: home.running,
      },
    };
  }
  const layerOn = state.layer !== null && state.layer.state !== "off";
  const check = layerOn ? home.layer : null;
  return {
    revision: check
      ? revisionFact(check.revision, state.layer?.revision ?? null)
      : { kind: "no_layer" },
    layer: check
      ? {
          kind: "check",
          check,
          total:
            check.present + check.missing + check.changed + check.unverified,
        }
      : { kind: "off" },
    state: { kind: "external" },
  };
}

/** A home's state in one word, for its line and the group's summary. */
export type HomeChip = ProjectionState | "external";

export function homeChip(home: Home): HomeChip {
  return home.kind === "ade" ? home.projection.state : "external";
}

/** How many homes are in each state, in the order the summary names them. */
export function homeCounts(homes: readonly Home[]): [HomeChip, number][] {
  const order: HomeChip[] = [
    "paused",
    "failed",
    "waiting",
    "never",
    "ok",
    "external",
  ];
  return order
    .map((chip): [HomeChip, number] => [
      chip,
      homes.filter((home) => homeChip(home) === chip).length,
    ])
    .filter(([, count]) => count > 0);
}

/** The five conditions of 1.5 "When ADE writes the file", after the owner's choice. */
export type ConditionId = "no_local" | "own_roots" | "no_global" | "version";
export const conditionIds: readonly ConditionId[] = [
  "no_local",
  "own_roots",
  "no_global",
  "version",
];

function blocks(blocker: Blocker): ConditionId {
  switch (blocker.kind) {
    case "existing_local_file":
      return "no_local";
    case "no_root_key":
    case "invalid_roots":
    case "relative_entry":
    case "second_base_file":
    case "layer_named":
      return "own_roots";
    case "global_key":
      return "no_global";
    case "version_below":
    case "version_unknown":
      return "version";
  }
}

export function conditions(
  layer: Layer,
): { id: ConditionId; blockers: Blocker[] }[] {
  return conditionIds.map((id) => ({
    id,
    blockers: layer.blockers.filter((blocker) => blocks(blocker) === id),
  }));
}

export function writable(layer: Layer): boolean {
  return layer.blockers.length === 0;
}

/** Option A for memory needs his Basic Memory at a verified version (4.1). */
export function ownerMemoryOffered(found: Found): boolean {
  return found.memory?.verified === true;
}

/** The first-run choices the screen asks for, given what 1.3 found. */
export function setupChoicesMissing(state: CatalogueState): boolean {
  const layerMissing = state.found.rulesync !== null && !state.setup.layer;
  return layerMissing || !state.setup.memory;
}

/** What the picked answers of a question add; nothing picked adds nothing. */
export function addition(
  question: Question,
  picked: readonly string[],
): Addition {
  const chosen = question.options.filter((option) =>
    picked.includes(option.id),
  );
  const unique = (values: string[]) => [...new Set(values)];
  return {
    bundles: unique(chosen.flatMap((option) => option.adds.bundles)),
    servers: unique(chosen.flatMap((option) => option.adds.servers)),
    memory: chosen.some((option) => option.adds.memory),
  };
}

export const nothing: Addition = { bundles: [], servers: [], memory: false };

/** The catalogue's items a bundle stands for. */
export function bundleItems(
  state: CatalogueState,
  bundle: string,
): CatalogueItem[] {
  return state.items.filter((item) => item.bundle === bundle);
}

/** Turns on what an answer adds; it never turns anything off. */
export function applyAddition(state: CatalogueState, adds: Addition): void {
  for (const item of state.items)
    if (item.bundle !== null && adds.bundles.includes(item.bundle))
      item.on = true;
  for (const server of state.servers)
    if (adds.servers.includes(server.name)) server.on = true;
  if (adds.memory) state.memory = true;
}

/** The Basic Memory project name ADE asks his program for (4.2): `ade-<slug>`, numbered on a clash. */
export function memoryProjectName(
  key: string,
  taken: readonly string[],
): string {
  const base = `ade-${key}`;
  if (!taken.includes(base)) return base;
  let number = 2;
  while (taken.includes(`${base}-${String(number)}`)) number += 1;
  return `${base}-${String(number)}`;
}

/** What turning memory on in option A runs and where the notes go (4.2 "Before consent"). */
export interface MemoryPlan {
  name: string;
  folder: string;
  command: string;
}

export function memoryPlan(
  state: CatalogueState,
  key: string,
  projectId: string,
): MemoryPlan | null {
  const memory = state.found.memory;
  if (!memory) return null;
  const name = memoryProjectName(key, memory.projects);
  const folder = memory.project_root
    ? `${memory.project_root}/${name}`
    : `${state.data_dir}/memory/${projectId}/notes`;
  return {
    name,
    folder,
    command: `${memory.program} project add ${name} ${folder} --local`,
  };
}

/** A revision as the screen shows it: the source commit, short. */
export function shortRevision(revision: string): string {
  return revision.slice(0, 7);
}
