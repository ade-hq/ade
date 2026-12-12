// The interface the team-work region reads a project's team through: agents,
// their tasks and what happened on each task. Card T draws it on demo data;
// S3's task journal and the core client replace the demo source with real
// records. Field names are the concept's own until that contract exists.
import { createContext } from "solid-js";
import { createDemoTeamSource } from "./demo-team-source";

/** The path every task takes, in order. */
export const taskSteps = ["pm", "lead", "worker", "review", "merge"] as const;
export type TaskStep = (typeof taskSteps)[number];

export type TaskStatus =
  /** An agent is working on it now. */
  | "working"
  /** Queued for the next agent (a free worker, a reviewer, a merge slot). */
  | "waiting"
  /** Waiting for the owner's decision. */
  | "owner"
  /** The reviewer sent it back to the worker. */
  | "returned"
  /** The checks of its last commit failed. */
  | "failed"
  | "merged";

/**
 * PM and the development lead stand from the project's start; workers and
 * reviewers are started by the lead for a task; a standing role of another
 * area (marketing, design...) the owner adds by hand (ADE-10m).
 */
export type AgentRole = "pm" | "lead" | "worker" | "reviewer" | "standing";
export type ClientId = "claude" | "codex" | "antigravity" | "qwen";

export type AgentState =
  | "working"
  | "reviewing"
  | "waiting"
  | "idle"
  | "restarting"
  /** No output for a long time. */
  | "stuck"
  | "stopped"
  /** The account's limit ran out until its reset. */
  | "limit"
  | "no_account"
  /** A role just added or taken off pause: its session is starting. */
  | "starting"
  /** A standing role on pause: off watch, terminal closed, brief kept. */
  | "paused";

/** Who wrote or received something: an agent id, or the owner. */
export type Party = string;
export const ownerParty: Party = "owner";

export type HandoffKind = "assign" | "return" | "replace" | "merge";

export interface Handoff {
  /** Local time, `HH:MM`. */
  at: string;
  from: Party;
  /** An agent id; null when the task left the team (merged). */
  to: Party | null;
  /** The step the task entered. */
  step: TaskStep;
  kind: HandoffKind;
  note: string;
}

export interface TaskMessage {
  at: string;
  from: Party;
  to: Party;
  text: string;
}

export type FindingSeverity = "blocking" | "minor";

export interface Finding {
  id: string;
  severity: FindingSeverity;
  text: string;
  /** File and line, when the finding points at code. */
  where: string | null;
}

export type ReviewVerdict = "in_progress" | "approved" | "changes";

export interface Review {
  reviewer: Party;
  round: number;
  verdict: ReviewVerdict;
  findings: Finding[];
}

export type CheckStatus = "queued" | "running" | "passed" | "failed";

export interface CheckItem {
  name: string;
  status: CheckStatus;
  detail: string;
}

export interface Checks {
  /** CI run number, as CI shows it. */
  run: string;
  /** Short commit the run checked. */
  head: string;
  status: CheckStatus;
  items: CheckItem[];
}

export type MergeStatus = "not_ready" | "ready" | "merged";

export interface Merge {
  status: MergeStatus;
  /** Why it is or is not ready, in the core's words; null for the usual text. */
  note: string | null;
  /** Short commit on the default branch, once merged. */
  commit: string | null;
}

export interface Task {
  id: string;
  title: string;
  step: TaskStep;
  status: TaskStatus;
  /** The agent that holds the task now; null once merged. */
  holder: Party | null;
  branch: string | null;
  /** Minutes since the task last changed. */
  updatedMinutes: number;
  handoffs: Handoff[];
  messages: TaskMessage[];
  review: Review | null;
  checks: Checks | null;
  merge: Merge;
}

export type TerminalLineKind =
  "cmd" | "out" | "ok" | "warn" | "err" | "dim" | "agent";

export interface TerminalLine {
  kind: TerminalLineKind;
  text: string;
}

export interface DialogueEntry {
  at: string;
  from: Party;
  to: Party;
  text: string;
}

/** The area of a standing role added by hand. */
export const roleAreas = [
  "design",
  "marketing",
  "content",
  "outreach",
  "devops",
  "other",
] as const;
export type RoleArea = (typeof roleAreas)[number];

/** Why a role stands instead of being a task's worker. */
export const standingReasons = [
  "account",
  "channel",
  "schedule",
  "queue",
  "approval",
] as const;
export type StandingReason = (typeof standingReasons)[number];

/**
 * Who fills a role. Only an agent for now. ADE-12 will let a person the
 * owner invites take a role too; that source brings its own form fields.
 */
export type RoleSource = "agent";

/** What the owner said when adding a standing role. */
export interface StandingRole {
  source: RoleSource;
  area: RoleArea;
  reason: StandingReason;
}

export interface Agent {
  id: string;
  name: string;
  role: AgentRole;
  client: ClientId;
  model: string;
  effort?: string;
  /** Account name; null when none is set, so the agent cannot run. */
  account: string | null;
  state: AgentState;
  /** Minutes in the current state; shown for stuck and limited agents. */
  stateMinutes: number | null;
  /** Reset time of the account's limit, `HH:MM`; for the limit state. */
  limitReset: string | null;
  taskId: string | null;
  /** What the agent is doing, in a few words. */
  activity: string;
  /** Working folder shown above the terminal. */
  cwd: string;
  terminal: TerminalLine[];
  dialogue: DialogueEntry[];
  /** Set on a standing role the owner added by hand. */
  standing?: StandingRole;
  /** Local time the role went on pause, `HH:MM`; set while paused. */
  pausedAt?: string;
}

/** A role taken out of the team: it leaves the roster, its history stays. */
export interface RemovedRole {
  agent: Agent;
  /** Local time of the removal, `HH:MM`. */
  removedAt: string;
}

export interface Account {
  name: string;
  client: ClientId;
  /** Use of the five-hour and weekly windows, percent; 100 is spent. */
  fiveHour: number;
  week: number;
  /** When a spent window resets, `HH:MM`. */
  reset?: string;
}

/**
 * What a standing role on a model costs, from the spend summary: the share of
 * an account's week it takes and its median spend over 7 days at API prices.
 */
export interface StandingCost {
  client: ClientId;
  model: string;
  /** Percent of the account's weekly window. */
  weekShare: number;
  usd7d: number;
}

/** What the role form offers: accounts with their limits, models, costs. */
export interface RoleOptions {
  accounts: Account[];
  models: Record<ClientId, string[]>;
  costs: StandingCost[];
}

export interface Team {
  agents: Agent[];
  tasks: Task[];
  /** Models a client offers, for the change-model and replace choices. */
  models: Record<ClientId, string[]>;
  accounts: Account[];
  /** Standing-role costs on the project's models; none known when absent. */
  costs?: StandingCost[];
}

export interface TeamSource {
  /** The project's team, or null when the project has none. */
  getTeam(projectId: string): Promise<Team | null>;
  /** The owner's accounts, models and costs, for a team not made yet. */
  getRoleOptions(): Promise<RoleOptions>;
}

/**
 * S1 has only the demo source, so it is the default; the core client card
 * provides the real one next to the projects source in `main.tsx`.
 */
export const TeamSourceContext = createContext<TeamSource>(
  createDemoTeamSource(),
);
