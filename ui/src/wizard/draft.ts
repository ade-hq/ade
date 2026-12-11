// The answers of «Новый проект», kept in `sessionStorage` so a reload keeps
// them, and shared with the Projects list, which opens a creation in the
// wizard. On the real core the draft also keeps the `op_id` of the owner's
// «Да» until the creation ends (projects.md 6).
import { createSignal } from "solid-js";
import type { Common_AccountClient } from "../ipc/wire.generated";
import type { RoleChoice } from "../team/roles";

const draftKey = "ade.newProject";

export type CodeKind = "new" | "existing";
export type AgentMode = "team" | "single";
/** The roles the wizard sets up on the real core: a team's two, or the one agent. */
export type AgentKey = "pm" | "lead" | "agent";

export interface AgentPick {
  client: Common_AccountClient;
  /** An account id, or empty for the launch order (accounts.md 3.1). */
  account: string;
  /** Free text; empty for the client's default. */
  model: string;
}

export interface Draft {
  title: string;
  folder: string;
  /** The owner typed the folder; the title no longer changes it. */
  folderTyped: boolean;
  code: CodeKind;
  source: string;
  /** Added roles, on demo data. */
  roles: RoleChoice[];
  mode: AgentMode;
  agents: Record<AgentKey, AgentPick>;
  /** The creation the wizard follows: the `op_id` of its first «Да». */
  creation: string | null;
  /** The hash that «Да» approved, sent again with the same `op_id` after a reload. */
  planHash: string | null;
}

const pick = (): AgentPick => ({
  client: "claude_code",
  account: "",
  model: "",
});

export const emptyDraft: Draft = {
  title: "",
  folder: "",
  folderTyped: false,
  code: "new",
  source: "",
  roles: [],
  mode: "team",
  agents: { pm: pick(), lead: pick(), agent: pick() },
  creation: null,
  planHash: null,
};

function record(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null;
}

function readDraft(): Draft {
  try {
    const saved: unknown = JSON.parse(sessionStorage.getItem(draftKey) ?? "");
    if (!record(saved)) return emptyDraft;
    const agents = record(saved.agents) ? saved.agents : {};
    return {
      ...emptyDraft,
      ...(saved as Partial<Draft>),
      agents: {
        pm: { ...pick(), ...(agents.pm as Partial<AgentPick>) },
        lead: { ...pick(), ...(agents.lead as Partial<AgentPick>) },
        agent: { ...pick(), ...(agents.agent as Partial<AgentPick>) },
      },
    };
  } catch {
    return emptyDraft;
  }
}

const [current, setCurrent] = createSignal<Draft>(readDraft());

function keep(next: Draft) {
  setCurrent(next);
  try {
    sessionStorage.setItem(draftKey, JSON.stringify(next));
  } catch {
    // Without storage the draft lasts until the page is closed.
  }
}

export const draft = current;

export function changeDraft(patch: Partial<Draft>) {
  keep({ ...current(), ...patch });
}

export function changeAgent(key: AgentKey, patch: Partial<AgentPick>) {
  const agents = current().agents;
  keep({
    ...current(),
    agents: { ...agents, [key]: { ...agents[key], ...patch } },
  });
}

/** A new draft, with what is already known about it. */
export function startDraft(patch: Partial<Draft> = {}) {
  keep({ ...emptyDraft, ...patch });
}

export function clearDraft() {
  setCurrent(emptyDraft);
  try {
    sessionStorage.removeItem(draftKey);
  } catch {
    // Nothing kept.
  }
}
