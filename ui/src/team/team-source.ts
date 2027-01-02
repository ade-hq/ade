// The interface the team-work region reads a project's team through: agents,
// their tasks and what happened on each task. Card T drew it on demo data;
// S3-T6 adds the parts of tasks.md 9.2 and the core-backed source
// (`core-team-source.ts`), which maps the task journal onto these types.
import type { AnswerWaits } from "./held-answer";
import { createContext } from "solid-js";
import { createDemoTeamSource } from "./demo-team-source";
import type { HolderStop, HolderWarning } from "./stop";
import type { TaskJournalActions } from "./task-actions";
import type {
  Common_TaskReviewHold,
  Common_Sprint,
  Common_SprintDetails,
  Common_sprint_preview_result,
  Common_TaskBoard,
  Common_TaskCiStanding,
  Common_StrictnessStep,
  Common_TaskNotDone,
  Common_TaskEvent,
  Common_TaskDetail,
  Common_TaskMail,
  Common_task_create_args,
  Common_task_events_result,
  Common_strictness_get_result,
  Common_task_update_args,
} from "../ipc/wire.generated";

/** The path every task takes, in order. */
import type { NamedStep, TaskStrictness } from "./task-strictness";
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
  | "merged"
  /** Closed without a merge: abandoned, replaced or of unknown outcome. */
  | "closed";

/** How a task closed (tasks.md 2.6). */
export type TaskOutcome = "merged" | "abandoned" | "superseded" | "unknown";

/** A task that left the board for the closed ones. */
export function isClosed(task: Pick<Task, "status">): boolean {
  return task.status === "merged" || task.status === "closed";
}

/** Whether the role holds the task, which is still open. */
export function holds(
  roleId: string,
  task: Pick<Task, "holder" | "status">,
): boolean {
  return task.holder === roleId && !isClosed(task);
}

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

export type HandoffKind =
  | "assign"
  | "return"
  | "replace"
  | "merge"
  /** The dispatcher took the task back (`task.recall`). */
  | "recall"
  | "close"
  | "reopen";

/**
 * Why another session or agent goes on with the same work: a new session
 * of the same role (`restart`, `resume`, `move`, `handover`), or another
 * agent that took over (`limit`, `exited`, `replaced`). `no_planner`: a PM
 * took over a task whose PM and lead were all removed.
 */
export type ReplaceCause =
  | "restart"
  | "resume"
  | "move"
  | "handover"
  | "limit"
  | "exited"
  | "replaced"
  | "no_planner";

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
  /** For a replacement: why it happened. */
  cause?: ReplaceCause;
}

export type MessageKind = "note" | "question" | "answer" | "notice";

/** How far a message got (tasks.md 3.2, 3.3). */
export interface Delivery {
  state: "queued" | "delivered" | "acked" | "failed";
  /** The way in that is open now, for a queued message. */
  reach: "waiting" | "nudge" | "on_read" | "stopped" | "owner";
  failed?: "role_removed" | "not_acknowledged" | null;
  /** What keeps a queued message from its agent (accounts.md 1.7). */
  kept?: "key" | "unknown" | "asking" | "key_sign_in";
}

export interface TaskMessage {
  at: string;
  from: Party;
  to: Party;
  text: string;
  /** Set on a message the task journal keeps; demo notes have none. */
  id?: string;
  kind?: MessageKind;
  delivery?: Delivery;
  /** A question to the owner that has its answer. */
  answered?: boolean;
  /** Nobody answered in time, so it went up to the owner (tasks.md 3.6). */
  raisedToOwner?: boolean;
}

/** What a person asked for, as said, and the brief (tasks.md 1.2). */
export interface TaskRequest {
  words: { text: string; at: string | null; source: string | null }[];
  body: string;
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

/** The maker of a model (tasks.md 5.1). */
export type Maker =
  | "anthropic"
  | "openai"
  | "google"
  | "alibaba"
  | "deepseek"
  | "zhipu"
  | "unknown";

/**
 * Whether a receipt covers what the task offers now (tasks.md 5.2): the
 * same subject, the same change carried onto another base, or an older one.
 */
export type Coverage =
  | { kind: "same" }
  | { kind: "carried"; commit: string }
  /** `commit` is null for an earlier report. */
  | { kind: "stale"; commit: string | null };

/** One submitted review receipt. */
export interface ReviewRound {
  kind: "review";
  id: string;
  round: number;
  budgetRound?: number;
  part?: { position: number; total: number; scope: string };
  reviewer: Party;
  makers: Maker[];
  verdict: "approve" | "changes";
  at: string;
  /** The report to read on tap; null when it is no longer kept. */
  reportId: string | null;
  coverage: Coverage;
  /** The reason of an exception for the same maker, when there was one. */
  sameMaker: string | null;
  findingIds: string[];
  /** Changed files the report does not name; null for a report. */
  unnamed: string[] | null;
}

/** An assignment that ended without submitting a verdict. */
export interface ReviewWithoutAnswer {
  kind: "no_answer";
  id: string;
  reviewer: Party;
  at: string;
  scope?: string;
}

/** The lead's own check of a fix, between rounds (tasks.md 5.2). */
export interface FixCheck {
  kind: "verification";
  id: string;
  by: Party;
  cause: "findings" | "ci" | "conflict";
  at: string;
  reportId: string | null;
  coverage: Coverage;
  /** Files of the fix the reviewed change did not touch. */
  outside: string[];
  whyBounded: string | null;
}

export type FindingAction = "fixed" | "backlog" | "dropped";

/** A finding once, with every severity a round gave it. */
export interface FindingRecord {
  id: string;
  text: string;
  where: string | null;
  severities: FindingSeverity[];
  action: { action: FindingAction; ref: string } | null;
}

export interface ReviewLog {
  /** Rounds and the lead's checks in the order they happened. */
  entries: (ReviewRound | FixCheck | ReviewWithoutAnswer)[];
  findings: FindingRecord[];
  maxRounds: number;
}

export type CheckStatus = "queued" | "running" | "passed" | "failed";

/**
 * A task's job and the header of «Проверки»: `missing` while a required job
 * has no result on the head, `unavailable` while GitHub does not answer (the
 * core's CI state, tasks.md 5.3).
 */
export type TaskCheckStatus = CheckStatus | "missing" | "unavailable";

/** Why a run does not count (tasks.md 5.3), or `superseded` by a rerun. */
export type CheckRefusal =
  | "conclusion"
  | "app"
  | "run_head"
  | "repository"
  | "workflow"
  | "event"
  | "ref"
  | "runner"
  | "malformed";

/** One attempt of a required check's run. */
export interface CheckAttempt {
  run: string;
  attempt: number;
  url: string | null;
  status: TaskCheckStatus;
  refused: CheckRefusal | null;
  /** A newer attempt replaced this one. */
  superseded: boolean;
  /** A pull-request run of a required job whose rules do not count it. */
  pullRequest?: boolean;
}

export interface CheckItem {
  name: string;
  status: TaskCheckStatus;
  detail: string;
  /**
   * A required job with no run the rules count, whose commit has only
   * pull-request runs of it: the row says a run of the branch is needed.
   */
  pullRequestOnly?: boolean;
  /** Every attempt, the newest first; demo checks have none. */
  attempts?: CheckAttempt[];
}

export interface Checks {
  /** CI run number, as CI shows it. */
  run: string;
  /** Short commit the run checked. */
  head: string;
  status: TaskCheckStatus;
  /**
   * With a policy that names its jobs: each of them by the result the core
   * decides by, `missing` without one; the history stays in `items`.
   */
  required?: CheckItem[];
  /** Every job with a result on the commit, each with its attempts. */
  items: CheckItem[];
}

export type MergeStatus = "not_ready" | "ready" | "merged";

/** The nine items of the merge check (tasks.md 5.4). */
export const mergeItemNames = [
  "base_contained",
  "ci_passed",
  "head_is_tip",
  "worktree_clean",
  "review_approved",
  "review_independent",
  "findings_settled",
  "files_named",
  "no_attribution",
] as const;
export type MergeItemName = (typeof mergeItemNames)[number];

export interface MergeItem {
  reviewHold?: Common_TaskReviewHold;
  name: MergeItemName;
  state: "pass" | "fail" | "pending" | "not_required";
  reason: string | null;
}

/** A task of a stack with its own seven items. */
export interface MergeMember {
  /** The task's key. */
  task: string;
  items: MergeItem[];
}

export type MergeMethod = "ff" | "merge" | "squash" | "none" | "other";

export interface Merge {
  status: MergeStatus;
  /** Why it is or is not ready, in the core's words; null for the usual text. */
  note: string | null;
  /** Short commit on the default branch, once merged. */
  commit: string | null;
  /** The two items about the whole update; demo merges have none. */
  items?: MergeItem[];
  /** Each task of the update, in its order; one for a single task. */
  members?: MergeMember[];
  /** Who approved it and when; null before an approval. */
  approval?: { by: Party; at: string } | null;
  /** The branch the policy merges into, as the core resolved it. */
  target?: string | null;
  method?: MergeMethod | null;
  commits?: string[];
}

export type CloseField =
  | "gate"
  | "first_gate"
  | "reviews"
  | "verdict"
  | "accepted"
  | "serious"
  | "findings"
  | "rollback"
  | "commits"
  | "size";

/** The close record (tasks.md 2.6): a null field was never recorded. */
export interface CloseRecord {
  outcome: TaskOutcome;
  at: string;
  by: Party;
  /** The key of the task that replaced this one. */
  supersededBy: string | null;
  note: string | null;
  gate: "pass" | "fail" | "none" | null;
  /** Why the gate is none: the repository had no checks. */
  noChecks?: boolean;
  firstGate: "pass" | "fail" | null;
  reviews: number | null;
  verdict: "approve" | "changes" | null;
  accepted: "review" | "lead" | null;
  serious: number | null;
  findings: {
    fixed: number | null;
    backlog: number | null;
    dropped: number | null;
    open: number | null;
  } | null;
  rollback: number | null;
  commits: string[] | null;
  size: { files: number; added: number; deleted: number } | null;
  typed: CloseField[];
  missing: CloseField[];
}

export interface Task {
  id: string;
  recordId?: string;
  parentId?: string | null;
  board?: Common_TaskBoard;
  commentCount?: number;
  activity?: readonly Common_TaskEvent[];
  queuedDispatches?: Common_TaskDetail["queued_dispatches"];
  olderActivity?: number | null;
  title: string;
  step: TaskStep;
  status: TaskStatus;
  /** The agent that holds the task now; null once merged. */
  holder: Party | null;
  branch: string | null;
  /** The core's id of the folder the work happens in; the demo has none. */
  worktreeId?: string | null;
  /** Minutes since the task last changed. */
  updatedMinutes: number;
  handoffs: Handoff[];
  messages: TaskMessage[];
  review: Review | null;
  checks: Checks | null;
  merge: Merge;
  /** The rounds, the lead's checks and the findings; demo tasks may have none. */
  reviewLog?: ReviewLog;
  request?: TaskRequest;
  close?: CloseRecord | null;
  /** The key of the task this one is stacked on. */
  stackedOn?: string | null;
  /**
   * The holder stopped and did not return the task (tasks.md 2.4): local
   * time, `HH:MM`.
   */
  holderEnded?: string | null;
  /** Why it stopped, when the core has said so. */
  holderStop?: HolderStop | null;
  /** What looks wrong about a holder that runs (tasks.md 2.4). */
  holderWarning?: HolderWarning | null;
  /** The review round now and the limit, for the board's row. */
  rounds?: {
    used: number;
    max: number;
    opening?: string;
    roundGranted?: boolean;
    needsNewRound?: boolean;
    partPlan?: { round: number; declared: number; submitted: number };
    hold?: Common_TaskReviewHold;
    verdict?: "approve" | "changes" | null;
  } | null;
  /** The record's parts beyond the board's row are read when it opens. */
  partial?: boolean;
  /** How a closed task ended. */
  outcome?: TaskOutcome | null;
  /** What the task offers for review and merge (tasks.md 1.3). */
  offers?: "commit" | "report" | null;
  /** The required checks of its head, in a word (tasks.md 5.3). */
  ci?: "none" | "missing" | "running" | "passed" | "failed" | "unavailable";
  /** Why `ci` is none although the checks are asked for (tasks.md 5.3). */
  ciReason?: "no_checks" | null;
  /** A check that stands still, or a run that waits for a person (5.3). */
  ciStanding?: Common_TaskCiStanding | null;
  /** The step that counts for the task and the picker of its own (strictness.md 3 and 4). */
  strictness?: TaskStrictness;
  /** What its returns left out; without `items` an older client did not say. */
  notDone?: Common_TaskNotDone;
}

/**
 * What became of the owner's answer (tasks.md 3.6): `sent` to the one who
 * asked, `noted` on the task, since the question was no longer open, or stored
 * until the agent may have it.
 */
export type AnswerKept = "sent" | "noted" | AnswerWaits;

/** A question an agent put to the owner that has no answer yet. */
export interface OwnerQuestion {
  id: string;
  /** The task's key, when the question belongs to one. */
  taskId: string | null;
  from: Party;
  text: string;
  at: string;
  /** Since it was put to the owner, or went up to them. */
  minutes: number;
  /** Who left it unanswered until it went up to the owner (tasks.md 3.6). */
  unansweredBy?: { asked: Party; pm?: Party; sentAt: string };
}

/** Who reviews: another maker, another role, or nobody required. */
export type Independence = "vendor" | "role" | "none";

/** The project's merge policy as plain choices (tasks.md 5.6). */
export interface MergePolicy {
  independence: Independence;
  maxRounds: number;
  /** Which checks a merge needs: none, every check, or the named ones. */
  ci: { mode: "none" | "all" } | { mode: "required"; checks: string[] };
  target: string;
  targetRemote?: string | null;
  requiresPushedHandin?: boolean;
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
  "development",
  "design",
  "marketing",
  "content",
  "outreach",
  "devops",
  "other",
] as const;
export type RoleArea = (typeof roleAreas)[number];

export const roleAreaNames = {
  development: "Development",
  design: "Design",
  marketing: "Marketing",
  content: "Content",
  outreach: "Outreach",
  devops: "DevOps",
  other: "",
} satisfies Record<RoleArea, string>;

/** For titles ADE generates, a taken title advances to the next number. */
export function availableRoleName(
  base: string,
  titles: readonly string[],
): string {
  if (!base) return base;
  const taken = new Set(titles.map((title) => title.trim().toLowerCase()));
  let name = base;
  for (let number = 2; taken.has(name.toLowerCase()); number++)
    name = `${base} ${number}`;
  return name;
}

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
  /** Questions to the owner without an answer, newest first. */
  questions?: OwnerQuestion[];
  /** The last read failed. Keep the rows from any previous successful read. */
  questionsFailed?: boolean;
  /** Names of parties that are no agent on this team: the core's roles. */
  names?: Record<Party, string>;
  boardRoles?: readonly string[];
  /** The team comes from the core: its roles are «Агенты», not `agents`. */
  live?: boolean;
  /** The core's roles on the project, the removed ones left out. */
  roles?: number;
  /**
   * A team from the core: whether this connection's reads are done. Until
   * then the owner's notes wait, as the holder shown may be an older one.
   */
  ready?: boolean;
  /** Journal actions bound to the live project and its negotiated grants. */
  taskActions?: TaskJournalActions;
}

/** A change the core reports for a team on screen. */
export type TeamChange =
  | { kind: "task"; task: Task }
  | { kind: "sprintsChanged" }
  | { kind: "questions"; questions: OwnerQuestion[] }
  | { kind: "questionsFailed" }
  | {
      kind: "names";
      names: Record<Party, string>;
      roles?: number;
      boardRoles?: readonly string[];
    }
  | { kind: "ready"; ready: boolean };

export interface BoardActions {
  mayAllowReviewRound?(key: string): boolean;
  create(
    args: Omit<Common_task_create_args, "project_id" | "kind">,
  ): Promise<string>;
  update(
    key: string,
    args: Omit<Common_task_update_args, "task_id">,
  ): Promise<void>;
  comment(key: string, body: string): Promise<void>;
  archive(key: string): Promise<void>;
  history(key: string, before: number): Promise<Common_task_events_result>;
}

export interface SprintActions {
  list(background?: boolean, signal?: AbortSignal): Promise<Common_Sprint[]>;
  get(id: string): Promise<Common_Sprint>;
  create(details: Common_SprintDetails): Promise<Common_Sprint>;
  update(
    id: string,
    details: Partial<Common_SprintDetails>,
  ): Promise<Common_Sprint>;
  start(id: string): Promise<Common_Sprint>;
  preview(
    id: string,
    destination: string | null,
  ): Promise<Common_sprint_preview_result>;
  complete(preview: Common_sprint_preview_result): Promise<Common_Sprint>;
}

export type TaskLookupRead = { signal?: AbortSignal; slow?: () => void };

/**
 * What the owner does to a live team (tasks.md 9.2): each resolves once
 * the core took it, and its effect comes back as a change.
 */
export interface TeamLink {
  board?: BoardActions;
  sprints?: SprintActions;
  /** Changes from now on; returns the way to stop them. */
  watch(apply: (change: TeamChange) => void): () => void;
  /**
   * Read the whole record of a task opened on screen; with `message`, its
   * thread reaches back to that message. `didRead` reports whether that
   * read found the message when it completes or fails on a live connection.
   */
  open(
    taskId: string,
    message?: string,
    didRead?: (found: boolean) => void,
  ): void;
  /**
   * A page shows the task now; the returned function says that it no longer
   * does. Counted, since two pages can show one task. A shown task is read
   * again when the step it counts by changes (`strictness.updated`), and one
   * that was out of sight then is read once when it is shown again. Showing
   * alone reads nothing.
   */
  show?(taskId: string): () => void;
  /**
   * A task the board's window does not hold, as a search finds an older
   * one: its row read by key. True once the team has it (review B19), false
   * only when the core says it has no such task; a read the connection
   * drops is made again on the next one, and a refusal on a connection
   * still open rejects, the core's or the client's own (review B21).
   */
  find(taskId: string, read?: TaskLookupRead): Promise<boolean>;
  /** The text of a report, to read on tap. */
  report(reportId: string): Promise<string | null>;
  answer(
    question: Pick<OwnerQuestion, "id" | "from" | "taskId">,
    text: string,
    /** The line on a silent client that the person has read (`createHeldAnswer`). */
    heldShown?: string,
  ): Promise<AnswerKept>;
  /** A question the window has read, as the core gave it, closed or not. */
  question(questionId: string): Common_TaskMail | undefined;
  retryQuestions?(): Promise<void>;
  /** A note from the owner to the task's holder. */
  write(taskId: string, text: string): Promise<void>;
  close(
    taskId: string,
    outcome: TaskOutcome,
    note: string,
    supersededBy: string | null,
  ): Promise<void>;
  reopen(taskId: string, why: string, regression: boolean): Promise<void>;
  recall(
    taskId: string,
    why: string,
    review?: { assignmentId: string; splitRound: boolean },
  ): Promise<void>;
  /** The own step of an open task; null makes it inherit again (strictness.md 4). */
  setStrictness?(taskId: string, step: NamedStep | null): Promise<void>;
}

export interface TeamSource {
  /** The project's team, or null when the project has none. */
  getTeam(projectId: string): Promise<Team | null>;
  /** The owner's accounts, models and costs, for a team not made yet. */
  getRoleOptions(): Promise<RoleOptions>;
  /** The live link of a core-backed team; the demo has none. */
  link?(projectId: string): TeamLink | null;
  /** The project's merge policy; null when the project has none to set. */
  getPolicy?(
    projectId: string,
    background?: boolean,
    signal?: AbortSignal,
  ): Promise<MergePolicy | null>;
  /** Tracked: rises when a step may have changed the policy in force. */
  policyRevision?(projectId: string): number;
  setPolicy?(projectId: string, policy: MergePolicy): Promise<MergePolicy>;
  /** How strictly agents work (strictness.md); without it the source has no steps. */
  strictness?: StrictnessSource;
}

export interface StrictnessSource {
  /** Tracked: whether the core knows the steps; undefined while none answers. */
  offered(): boolean | undefined;
  /** Tracked: rises when a step or the project's accounts changed and when a role has read of a step. */
  revision(projectId: string): number;
  read(
    projectId: string,
    background?: boolean,
    signal?: AbortSignal,
  ): Promise<Common_strictness_get_result>;
  /** Without a branch the project's own step; null gives it back. */
  set(
    projectId: string,
    step: Common_StrictnessStep | null,
    branch?: string,
  ): Promise<void>;
}

/**
 * The demo source is the default; with a core, `main.tsx` and the phone
 * provide the core-backed one next to the projects source.
 */
export const TeamSourceContext = createContext<TeamSource>(
  createDemoTeamSource(),
);
