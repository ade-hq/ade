// The interface the project overview reads its own blocks through; the PM,
// «Ждёт вас» and the accounts come from the team session (team-view.ts).
// Demo snapshots also populate blocks whose live sources are still pending.
import { createContext, type Accessor } from "solid-js";
import { createDemoOverviewSource } from "../data/demo-source";
import type { Result } from "../ipc/wire";
import type {
  Events_machine_load,
  Projects_ci_run,
} from "../ipc/wire.generated";
import type { CheckStatus, ClientId } from "../team/team-source";

export type { CheckStatus, ClientId };

/** What the owner is asked for: a plan, an answer, a review, a permission. */
export type WaitingKind = "plan" | "question" | "review" | "permission";

export interface WaitingItem {
  /** The task the item belongs to. */
  id: string;
  kind: WaitingKind;
  title: string;
  /** Minutes since the item started waiting. */
  minutes: number;
}

export interface CiStage {
  name: string;
  status: CheckStatus;
  /** Result or duration, as CI reports it. */
  detail: string;
}

export type CiStatus = Projects_ci_run["status"];
export type CiReadState = Result<"project.ci">["state"];

export interface ProjectCi {
  state: CiReadState;
  runs: readonly CiRun[];
}

export interface CiRun {
  workflow?: string;
  /** Run number, as CI shows it. */
  run: string;
  /** Short commit the run checked. */
  head: string;
  branch: string;
  status: CiStatus;
  /** When the run started, ISO 8601. */
  startedAt: string;
  /** Whole run time, as CI reports it; null while it runs. */
  duration: string | null;
  stages: readonly CiStage[];
}

/** Account use in percent per window; null where the window is unknown. */
export interface LimitAccount {
  name: string;
  client: ClientId;
  fiveHour: number | null;
  week: number | null;
  month: number | null;
  /** When a spent window resets, `HH:MM`. */
  reset: string | null;
}

/** `worktree.list` status of a ready worktree (core-ipc 4.4.1). */
export interface WorktreeStatus {
  modified: number;
  untracked: number;
  ahead: number;
  behind: number;
}

/** Computer load, percent and gigabytes. */
export interface LoadSample {
  cpu: number;
  ramUsedGb: number;
  ramTotalGb: number;
  /** Null when the computer has no GPU ADE can read. */
  gpu: number | null;
}

export interface ModelRank {
  model: string;
  client: ClientId;
  /** Tasks the model closed in the period. */
  closed: number;
}

export type SpendPeriod = "week" | "month";

export interface Spend {
  period: SpendPeriod;
  tokens: number;
  /** Share of the period's token budget, percent. */
  share: number;
}

/**
 * Blocks with their own source. The PM, «Ждёт вас» and the accounts come from
 * the team session (team-view.ts), so they agree with «Задачи» and «Агенты».
 */
/** Where the project deploys, as the owner set it up; no source yet. */
export interface DeployTarget {
  /** Server or environment name. */
  server: string;
}

export interface ProjectOverview {
  /** Recent runs on the default branch, newest first. */
  runs: readonly CiRun[];
  /** Runs going now on other branches, newest first. */
  live: readonly CiRun[];
  /** By worktree id. */
  worktreeStatus: Readonly<Record<string, WorktreeStatus>>;
  load: LoadSample | null;
  models: readonly ModelRank[] | null;
  spend: Spend | null;
  /** Null when the project has no deploy set up: the overview shows nothing. */
  deploy: DeployTarget | null;
}

export interface OverviewSource {
  getOverview(projectId: string): Promise<ProjectOverview>;
  watchMachine?: (
    active: Accessor<boolean>,
  ) => Accessor<Events_machine_load | undefined>;
  watchCi?: (projectId: Accessor<string | null>) => Accessor<ProjectCi>;
}

/** The demo provider is the default on the stand. */
export const OverviewSourceContext = createContext<OverviewSource>(
  createDemoOverviewSource(),
);

/** Changes in a worktree as one number: modified plus untracked entries. */
export function changeCount(status: WorktreeStatus): number {
  return status.modified + status.untracked;
}
