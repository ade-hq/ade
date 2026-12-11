// S11 design mock (ADE-101): the «Навыки и MCP» catalogue, a project's own
// choices and the "restart to apply" marks, on demo data only. Nothing here
// reaches the core; the switches keep their state for the page's lifetime.
import { createSignal, createStore, type Accessor } from "solid-js";
import type { ClientIconId } from "../clients/marks";

/** A project's choice for one item: follow the catalogue, or its own. */
export type Choice = "inherit" | "on" | "off";
export const choices: readonly Choice[] = ["inherit", "on", "off"];

export interface SkillSet {
  id: string;
  name: string;
  skills: number;
  on: boolean;
}

export interface RuleSet {
  id: string;
  name: string;
  files: number;
  on: boolean;
}

export interface Server {
  id: string;
  on: boolean;
}

export type HomeState =
  | { kind: "written"; revision: number }
  | { kind: "waiting"; running: number }
  | { kind: "external" };

export interface Home {
  id: string;
  name: string;
  client: ClientIconId;
  state: HomeState;
}

export interface Catalogue {
  found: {
    rulesync: { version: string; path: string };
    memory: { version: string };
    own: { skills: number; rules: number; servers: number };
  };
  skills: SkillSet[];
  rules: RuleSet[];
  servers: Server[];
  /** What a new project gets; each project decides for itself after that. */
  memory: boolean;
  homes: Home[];
}

const [catalogue, setCatalogue] = createStore<Catalogue>({
  found: {
    rulesync: { version: "46.0.0", path: "~/.config/rulesync" },
    memory: { version: "1.1.0" },
    own: { skills: 42, rules: 12, servers: 6 },
  },
  skills: [
    { id: "dev", name: "Разработка", skills: 7, on: true },
    { id: "design", name: "Дизайн и Figma", skills: 5, on: true },
    { id: "games", name: "Игры", skills: 9, on: false },
  ],
  rules: [
    { id: "base", name: "Общие правила", files: 3, on: true },
    { id: "reports", name: "Отчёты и язык", files: 2, on: true },
  ],
  servers: [
    { id: "github", on: true },
    { id: "context7", on: true },
    { id: "figma", on: false },
    { id: "chrome-devtools", on: false },
    { id: "supabase", on: false },
  ],
  memory: false,
  homes: [
    {
      id: "claude-1",
      name: "claude-1",
      client: "claude_code",
      state: { kind: "written", revision: 14 },
    },
    {
      id: "codex-1",
      name: "codex-1",
      client: "codex",
      state: { kind: "waiting", running: 3 },
    },
    {
      id: "qwen-1",
      name: "qwen-1",
      client: "qwen_code",
      state: { kind: "written", revision: 14 },
    },
    {
      id: "own-claude",
      name: "~/.claude",
      client: "claude_code",
      state: { kind: "external" },
    },
    {
      id: "own-codex",
      name: "~/.codex",
      client: "codex",
      state: { kind: "external" },
    },
  ],
});

export { catalogue };

export function setSkillSet(id: string, on: boolean): void {
  setCatalogue((draft) => {
    const set = draft.skills.find((item) => item.id === id);
    if (set) set.on = on;
  });
}

export function setRuleSet(id: string, on: boolean): void {
  setCatalogue((draft) => {
    const set = draft.rules.find((item) => item.id === id);
    if (set) set.on = on;
  });
}

export function setServer(id: string, on: boolean): void {
  setCatalogue((draft) => {
    const server = draft.servers.find((item) => item.id === id);
    if (server) server.on = on;
  });
}

export function setMemoryDefault(on: boolean): void {
  setCatalogue((draft) => {
    draft.memory = on;
  });
}

/** Where a project's memory lives: its own store, or one shared with others. */
export type MemoryScope = "own" | "shared";

export interface ProjectChoices {
  memory: Choice;
  scope: MemoryScope;
  servers: Record<string, Choice>;
  /** Agents still running with the set they started with, by agent id. */
  stale: Record<string, { name: string; server: string }>;
  /** Agents whose account folder waits for every agent of it to close. */
  waiting: Record<string, string>;
}

/** The demo's one prepared project; every other one follows the catalogue. */
const prepared: Record<string, ProjectChoices> = {
  lotos: {
    memory: "on",
    scope: "own",
    servers: { figma: "on" },
    stale: { w1: { name: "Воркер 1", server: "figma" } },
    waiting: { w2: "codex-1", r2: "codex-1" },
  },
};

function blank(): ProjectChoices {
  return {
    memory: "inherit",
    scope: "own",
    servers: {},
    stale: {},
    waiting: {},
  };
}

const [projects, setProjects] = createStore<Record<string, ProjectChoices>>({
  lotos: prepared.lotos!,
});

/** A project's choices; reads never write, so a render can call it. */
export function projectChoices(key: string): ProjectChoices {
  return projects[key] ?? blank();
}

function change(key: string, edit: (choices: ProjectChoices) => void): void {
  setProjects((draft) => {
    const choices = (draft[key] ??= blank());
    edit(choices);
  });
}

export function setProjectMemory(key: string, choice: Choice): void {
  change(key, (choices) => {
    choices.memory = choice;
  });
}

export function setProjectScope(key: string, scope: MemoryScope): void {
  change(key, (choices) => {
    choices.scope = scope;
  });
}

export function setProjectServer(
  key: string,
  server: string,
  choice: Choice,
): void {
  change(key, (choices) => {
    choices.servers[server] = choice;
  });
}

export function serverChoice(key: string, server: string): Choice {
  return projectChoices(key).servers[server] ?? "inherit";
}

export function effective(choice: Choice, fallback: boolean): boolean {
  return choice === "inherit" ? fallback : choice === "on";
}

/** The other demo projects a shared memory names. */
export const sharedWith = ["Гранит", "Синица"];

export type ApplyMark =
  | { kind: "restart"; server: string }
  | { kind: "account"; account: string; running: number };

const [restartedIds, setRestartedIds] = createSignal<readonly string[]>([]);

/** A project's marks, for its role tabs. */
export function applyMarks(key: string): {
  mark: (agentId: string) => ApplyMark | null;
  restarted: (agentId: string) => void;
  stale: Accessor<readonly string[]>;
} {
  const scoped = (agentId: string) => `${key}:${agentId}`;
  return {
    mark: (agentId) => {
      const choices = projectChoices(key);
      const stale = choices.stale[agentId];
      if (stale && !restartedIds().includes(scoped(agentId)))
        return { kind: "restart", server: stale.server };
      const account = choices.waiting[agentId];
      const home = catalogue.homes.find((entry) => entry.id === account);
      if (account && home?.state.kind === "waiting")
        return { kind: "account", account, running: home.state.running };
      return null;
    },
    restarted: (agentId) => setRestartedIds((ids) => [...ids, scoped(agentId)]),
    stale: () =>
      Object.entries(projectChoices(key).stale)
        .filter(([agentId]) => !restartedIds().includes(scoped(agentId)))
        .map(([, stale]) => stale.name),
  };
}
