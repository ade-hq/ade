// The answers of «Новый проект», kept in `sessionStorage` so a reload keeps
// them, and shared with the Projects list, which opens a creation in the
// wizard. On the real core the draft also keeps the creation it follows and
// the owner's last «Да» exactly as sent, until the core's answer settles it
// (projects.md 6, core-ipc 2.8).
import { createSignal } from "solid-js";
import type { Args } from "../ipc/wire";
import type {
  Common_AccountClient,
  Common_ProjectCreatePlan,
} from "../ipc/wire.generated";
import type { RoleChoice } from "../team/roles";
import type { RoleArea, StandingReason } from "../team/team-source";

const draftKey = "ade.newProject";

export type CodeKind = "new" | "existing" | "clone";
export type AgentMode = "team" | "single";
/** The roles the wizard sets up on the real core: a team's two, or the one agent. */
export type AgentKey = "pm" | "lead" | "agent";
/** The kinds of role that have an introduction (projects.md 1.1). */
export type Introduced = "pm" | "lead" | "worker" | "reviewer";

export interface AgentPick {
  client: Common_AccountClient;
  /** An account id, or empty for the launch order (accounts.md 3.1). */
  account: string;
  /** Empty uses the client's default. */
  model: string;
  effort?: string;
  /**
   * The role's first message as the person wrote it, empty for none; null
   * while it is the introduction of the role's kind, untouched. The single
   * agent has no first message: this is its introduction (projects.md 1.2).
   */
  prompt: string | null;
}

/** A standing role the owner adds to a team on the real core (projects.md 1). */
export interface AddedRole {
  area: RoleArea;
  /** The owner's name for «Другая»; the other areas use their own. */
  name: string;
  reason: StandingReason;
  /** Whose introduction its first message starts from. */
  introduction: Extract<Introduced, "worker" | "reviewer">;
  pick: AgentPick;
}

/**
 * The owner's last «Да» on the real core: the operation, its `op_id` and its
 * exact arguments, with the plan that was approved. A resend after a reload
 * or a lost connection sends this record and nothing else, so it is the same
 * request (core-ipc 2.8); it is dropped once the core's answer settles it.
 */
export type Approval = {
  opId: string;
  plan: Common_ProjectCreatePlan;
} & (
  | { op: "project.create"; args: Args<"project.create"> }
  | {
      op: "project.create_choose_account";
      args: Args<"project.create_choose_account">;
    }
);

/**
 * The followed creation's latest operation, kept after its answer and across
 * a reload: the approval sent from this window, with its arguments and
 * approved plan, or only the `op_id` that the core's record of the creation
 * showed. Recovery asks the core about this operation (core-ipc 2.8), since
 * a creation that ended while the window was away leaves `project.list`.
 */
export interface Latest {
  creation: string;
  opId: string;
  approval: Approval | null;
}

export interface Draft {
  title: string;
  folder: string;
  /** The owner typed the folder; the title no longer changes it. */
  folderTyped: boolean;
  code: CodeKind;
  source: string;
  /** Unapproved remote text is kept only in memory. */
  cloneUrl: string;
  /** Added roles, on demo data. */
  roles: RoleChoice[];
  mode: AgentMode;
  /** «Пока никого не запускать», offered for a folder that exists (ADE-549). */
  nobody: boolean;
  agents: Record<AgentKey, AgentPick>;
  /** Standing roles added to a team on the real core. */
  added: AddedRole[];
  /** The creation the wizard follows: the `op_id` of its first «Да». */
  creation: string | null;
  /** The «Да» whose answer has not arrived yet. */
  approval: Approval | null;
  latest: Latest | null;
}

const pick = (): AgentPick => ({
  client: "claude_code",
  account: "",
  model: "",
  prompt: null,
});

export const emptyDraft: Draft = {
  title: "",
  folder: "",
  folderTyped: false,
  code: "new",
  source: "",
  cloneUrl: "",
  roles: [],
  mode: "team",
  nobody: false,
  agents: { pm: pick(), lead: pick(), agent: pick() },
  added: [],
  creation: null,
  approval: null,
  latest: null,
};

function record(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null;
}

function approvalOf(value: unknown): Approval | null {
  if (
    !record(value) ||
    typeof value.opId !== "string" ||
    !record(value.args) ||
    !record(value.plan) ||
    (value.op !== "project.create" &&
      value.op !== "project.create_choose_account")
  )
    return null;
  return value as Approval;
}

function latestOf(value: unknown): Latest | null {
  if (
    !record(value) ||
    typeof value.creation !== "string" ||
    typeof value.opId !== "string"
  )
    return null;
  return {
    creation: value.creation,
    opId: value.opId,
    approval: approvalOf(value.approval),
  };
}

function readDraft(): Draft {
  try {
    const saved: unknown = JSON.parse(sessionStorage.getItem(draftKey) ?? "");
    if (!record(saved)) return emptyDraft;
    const agents = record(saved.agents) ? saved.agents : {};
    return {
      ...emptyDraft,
      ...(saved as Partial<Draft>),
      added: Array.isArray(saved.added) ? (saved.added as AddedRole[]) : [],
      approval: approvalOf(saved.approval),
      latest: latestOf(saved.latest),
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
    const { cloneUrl: _cloneUrl, ...saved } = next;
    sessionStorage.setItem(draftKey, JSON.stringify(saved));
  } catch {
    // Without storage the draft lasts until the page is closed.
  }
}

export const draft = current;

export function changeDraft(patch: Partial<Draft>) {
  keep({ ...current(), ...patch });
}

/** Only a folder that exists joins the list without a creation. */
export const startsNobody = () =>
  current().nobody && current().code === "existing";

/**
 * «Уже есть репозиторий»; `root` is the core's projects folder, from which the
 * path of a wizard on the core starts.
 */
export function chooseExisting(root: string | null | undefined) {
  changeDraft({
    code: "existing",
    ...(root && !current().source.trim() ? { source: `${root}/` } : {}),
  });
}

export function changeAgent(key: AgentKey, patch: Partial<AgentPick>) {
  const agents = current().agents;
  keep({
    ...current(),
    agents: { ...agents, [key]: { ...agents[key], ...patch } },
  });
}

export function changeAdded(index: number, patch: Partial<AddedRole>) {
  keep({
    ...current(),
    added: current().added.map((role, at) =>
      at === index ? { ...role, ...patch } : role,
    ),
  });
}

export function changeAddedPick(index: number, patch: Partial<AgentPick>) {
  const role = current().added[index];
  if (role) changeAdded(index, { pick: { ...role.pick, ...patch } });
}

/** A fresh pick for a role the owner adds. */
export const newPick = pick;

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
