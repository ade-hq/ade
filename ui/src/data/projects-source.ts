import { isPromptWait } from "../core/waits-for-decision";
// The one interface the interface reads projects and worktrees through.
// Field names follow the project and worktree records of docs/contracts/core-ipc.md
// (ADE-9b, under review): only the fields the shell shows, no schema import.
// The demo source implements it, and in the desktop window the core-backed
// source (core-source.ts) does, with the core's actions on top.
import { createContext } from "solid-js";
import {
  blockedByHold,
  blockedByOverload,
  holdEnded,
  overloadEnded,
  stoppedByPlan,
} from "../core/moves";
import { payerUnknown, silentPayerWait } from "../waiting/agent-wait";
import type { StoreStartup } from "../core/store-diagnostics";
import type { ShutdownReady } from "../ipc/carriers";
import type { CoreClient } from "../ipc/client";
import type { Args, Result } from "../ipc/wire";
import type {
  Common_Account,
  Common_AccountClient,
  Common_AccountInstall,
  Common_AccountKind,
  Common_AccountOverage,
  Common_AdapterAgentMode,
  Common_AdapterRole,
  Common_AdapterState,
  Common_Background,
  Common_ControlApproval,
  Common_ControlApprovalLetter,
  Common_ControlConsent,
  Common_ControlRole,
  Common_ControlSession,
  Common_RoleRecovery,
  Common_role_recovery_set_args,
  Common_control_role_set_control_args,
  Common_ControlUnavailableCause,
  Common_RolePermission,
  Common_ProjectCreation,
  Common_ProjectCreationRef,
  Common_person_stopped_work,
  Common_TaskMail,
  Common_Terminal,
  Common_Waits,
  Common_Worktree,
  Session_CloseBehavior,
  Session_RestoreEntry,
  Worktrees_BranchOutcome,
  Worktrees_CleanupPass,
} from "../ipc/wire.generated";

export type ProjectState =
  "ok" | "missing" | "not_a_repository" | "identity_changed";

export interface ProjectSummary {
  /** `total` counts every worktree Git lists, the main one included. */
  worktrees: {
    total: number;
    sibling: number;
    external: number;
    missing: number;
  };
  terminals: { running: number };
}

/** The agent a project card names: its client and what it is doing. */
export interface ProjectAgent {
  client: Common_AccountClient;
  state: Common_AdapterState | "standalone";
  /** Running, with its session linked only after the first message (ADE-266). */
  firstMessage?: true;
  /** Its turn is over, and work of its own goes on (tasks.md 9.2). */
  background?: Common_Background["kind"];
  /** What it waits for the owner with (docs/contracts/waiting.md). */
  waits?:
    | Common_Waits["reason"]
    | "account_held"
    | "model_overloaded"
    | "plan_stop"
    | "limit_room"
    | "limit_reset_payer"
    | "limit_room_payer"
    | "limit_refused"
    | "payer_unanswered"
    | "hold_ended";
}

/**
 * ADE-266 (after ADE-265): a running Codex role whose hooks are in place and
 * whose session waits for the first message, the turn that runs them. A hooks
 * or launch problem keeps its own notice: a message cannot fix it. Every place
 * that names the role's state says this the same way.
 */
export function awaitsFirstMessage(terminal: Common_Terminal): boolean {
  const agent = terminal.agent;
  return (
    terminal.state === "running" &&
    agent?.client === "codex" &&
    agent.state === "unknown" &&
    agent.session.verification === "pending" &&
    !agent.notes.some(
      (note) =>
        note === "hooks_pending" ||
        note === "hooks_disabled" ||
        note === "launch_shape",
    )
  );
}

export interface Project {
  id: string;
  key: string;
  /** Display name; by default the directory's own name. */
  name: string;
  /** Display path, as the owner gave it or as Git reports it. */
  path: string;
  /** The core's canonical path; the demo has none. */
  canonical_path?: string;
  sandbox?: true;
  /** The owner's pick policy pauses it (core-ipc 4.3). */
  paused?: true;
  /** adapters.md 9; a core before S2 sends none. */
  agent_mode?: "single" | "team";
  /** Lines of history per terminal (core-ipc 24.1); an older core sends none. */
  terminal_history_lines?: number;
  /** Its creation while that is not done (projects.md 2.6). */
  creation?: Common_ProjectCreationRef;
  default_branch: string | null;
  state: ProjectState;
  summary: ProjectSummary;
  /**
   * The demo's agent for the card (ADE-73). A core project's card reads its
   * live terminals instead (`leadingAgent`).
   */
  agent?: ProjectAgent;
  /**
   * The demo's main folder. A core project's folder is the main row of its
   * worktrees (`folderHead`).
   */
  folder?: Pick<Worktree, "branch" | "head" | "state">;
}

/**
 * The card names an active role, a live standalone agent, or a stopped role,
 * in that order. Within each group the first tab comes first.
 */
export function leadingAgentTerminal(terminals: readonly Common_Terminal[]) {
  const ordered = [...terminals].sort((a, b) => a.position - b.position);
  const roles = ordered.filter(
    (terminal) => terminal.agent && terminal.state !== "closed",
  );
  const activeRole = roles.find(
    (terminal) =>
      (terminal.state === "starting" || terminal.state === "running") &&
      terminal.agent?.state !== "ended",
  );
  return activeRole ?? ordered.find(runsByHand) ?? roles[0];
}

/** The oldest wait, unless an open prompt takes precedence over a key refusal. */
export function firstOwnerWait<T>(
  waiting: readonly T[],
  reason: (item: T) => string | undefined,
): T | undefined {
  const first = waiting[0];
  if (first === undefined || reason(first) !== "key_sign_in") return first;
  return waiting.find((item) => isPromptWait(reason(item))) ?? first;
}

/** The tab that has waited for the owner the longest, whatever its role. */
export function longestWaiting(terminals: readonly Common_Terminal[]) {
  const waiting = terminals
    .filter((terminal) => terminal.waits)
    .sort((a, b) => a.waits!.since.localeCompare(b.waits!.since));
  return firstOwnerWait(waiting, (terminal) => terminal.waits?.reason);
}

/** A session started by hand in a terminal, outside every role. */
export const runsByHand = (terminal: Common_Terminal): boolean =>
  terminal.state === "running" &&
  !terminal.agent &&
  Boolean(terminal.hand_session?.client);

/** The short word for what a tab waits with; a refused move may be a hold or an overloaded model. */
export function waitWord(terminal: Common_Terminal): ProjectAgent["waits"] {
  const wait = terminal.waits;
  const reason = wait?.reason;
  if (silentPayerWait(terminal, wait)) return "payer_unanswered";
  if (wait?.reason === "limit_reset") {
    if (wait.obstacle === "limit_refused_again") return "limit_refused";
    if (payerUnknown(wait))
      return wait.by_room ? "limit_room_payer" : "limit_reset_payer";
    // Room ended the limit: nothing was reset there.
    if (wait.by_room) return "limit_room";
  }
  if (reason !== "move_blocked") return reason;
  if (holdEnded(terminal) || overloadEnded(terminal)) return "hold_ended";
  if (blockedByOverload(terminal)) return "model_overloaded";
  if (blockedByHold(terminal)) return "account_held";
  return stoppedByPlan(terminal) ? "plan_stop" : reason;
}

/** The tab the project's card names: a role that waits comes before the leading one. */
export const namedTerminal = (terminals: readonly Common_Terminal[]) =>
  longestWaiting(terminals) ?? leadingAgentTerminal(terminals);

/** What the project's card says of it. */
export function leadingAgent(
  terminals: readonly Common_Terminal[],
): ProjectAgent | null {
  const chosen = namedTerminal(terminals);
  const client = chosen?.hand_session?.client;
  if (client && !chosen?.agent) return { client, state: "standalone" };
  const agent = chosen?.agent;
  if (!chosen || !agent) return null;
  return {
    client: agent.client,
    state: chosen.state === "lost" ? "unknown" : agent.state,
    ...(chosen.waits
      ? { waits: waitWord(chosen) }
      : awaitsFirstMessage(chosen)
        ? { firstMessage: true as const }
        : chosen.background
          ? { background: chosen.background.kind }
          : {}),
  };
}

/**
 * Single-agent mode (adapters.md 9): the page shows the project's one agent
 * and nothing of a team. In S2 every project on a real core is in it, except
 * the sandbox, which keeps its five roles. The demo source shows a team.
 */
export function singleAgentMode(
  project: Pick<Project, "agent_mode" | "sandbox">,
  core: boolean,
): boolean {
  return (
    core && !project.sandbox && (project.agent_mode ?? "single") === "single"
  );
}

export type WorktreeLocation = "main" | "sibling" | "external";

export type WorktreeState =
  "creating" | "ready" | "missing" | "removing" | "failed";

export interface Worktree {
  id: string;
  project_id: string;
  /** Path as Git reports it. */
  path: string;
  location: WorktreeLocation;
  /** Folder name under `<root>/.worktrees/<key>/`; sibling worktrees only. */
  task: string | null;
  /** Short branch name; null when detached. */
  branch: string | null;
  /** The commit checked out, where Git names one. */
  head?: string;
  state: WorktreeState;
  /** The person asked to keep it (core-ipc 4.4.9). */
  pinned?: boolean;
  /** When the core first knew the folder; the demo does not say. */
  created_at?: string;
}

export interface ProjectsSource {
  listProjects(): Promise<readonly Project[]>;
  /** Every worktree Git lists for the project, the main worktree first. */
  listWorktrees(projectId: string): Promise<readonly Worktree[]>;
  /** The core-backed source's connection and actions; the demo has none. */
  readonly core?: CoreActions;
  /**
   * Role control (control.md section 10): approvals, consents, sessions and
   * the roles' sets. Null while it is not known whether the core offers it;
   * a source without it never shows any of them.
   */
  control?(): ControlState | null;
}

/** An account as a consent or an approval names it (control.md 5.3, 5.4). */
export interface ControlAccount {
  label: string;
  client: Common_AccountClient;
  kind: Common_AccountKind;
  overage: Common_AccountOverage;
}

/** What the owner does with role control (control.md 6.2), live where it can be. */
export interface ControlActions {
  /** The approvals the core keeps, each in its last known state. */
  approvals(): readonly Common_ControlApproval[];
  /** Whether the core has given that list; a source without reads has it. */
  approvalsRead?(): "loading" | "ready" | "failed";
  /** Reads the list again after a refusal. */
  rereadApprovals?(): Promise<void>;
  decide(
    approvalId: string,
    decision: "approve" | "deny",
  ): Promise<
    // `letter`: no command waits, so the role reads the yes from its mail.
    Common_ControlApproval & { letter?: Common_ControlApprovalLetter }
  >;
  /** The approval as the core keeps it now; undefined once it keeps it no more. */
  readApproval(
    approvalId: string,
    projectId: string | null,
  ): Promise<Common_ControlApproval | undefined>;
  consents(projectId: string): Promise<readonly Common_ControlConsent[]>;
  setConsent(
    projectId: string,
    accountId: string,
    allowed: boolean,
  ): Promise<readonly Common_ControlConsent[]>;
  /** The open sessions of callers outside (3.4). */
  sessions(): readonly Common_ControlSession[];
  endSession(name: string): Promise<void>;
  /** A role's set, starter, keep and launch; undefined while not known. */
  role(roleId: string): Common_ControlRole | undefined;
  /** The live role snapshot has arrived, including roles without a control set. */
  rolesReady(): boolean;
  /** The key of a role a starter names; undefined for one not known. */
  roleTitle(roleId: string): string | undefined;
  setRoleControl(args: Common_control_role_set_control_args): Promise<void>;
  localRoleSettings(): boolean;
  standingRole(roleId: string): boolean;
  /** The owner's recovery policy and its state (recovery.md); undefined while off. */
  recovery(roleId: string): Common_RoleRecovery | undefined;
  /** The live roles of a project, for the PM that hears of recovery and the duty that brings it back. */
  projectRoles(
    projectId: string,
  ): readonly { id: string; title: string; duty: boolean }[];
  setRecovery(args: Common_role_recovery_set_args): Promise<void>;
  setAgentMode(projectId: string, mode: Common_AdapterAgentMode): Promise<void>;
  /** The project's mode as the core last published it; undefined if unknown. */
  agentMode(projectId: string): Common_AdapterAgentMode | undefined;
  /** The account a consent names, from the registry; undefined once removed. */
  account(accountId: string): ControlAccount | undefined;
}

/** Whether the core offers role control, and why not (control.md 3.3). */
export type ControlState =
  | { offered: true; actions: ControlActions }
  | { offered: false; cause: Common_ControlUnavailableCause | null };

/** A Git repository directly under the projects folder, for the first-run hint. */
export interface Repository {
  name: string;
  path: string;
}

export type CoreConnection =
  /** `last` is why there was no core before this try; null on a first one. */
  | {
      state: "connecting";
      last: { error: unknown } | null;
      /**
       * Another window of this browser has the connection (ADE-748), and this
       * one does not try. The function takes it over.
       */
      elsewhere?: (() => void) | undefined;
    }
  | { state: "live" }
  | { state: "failed"; error: unknown; retryInMs: number };

/**
 * Why there is no core, for as long as that holds: between two tries and
 * during the next one, which has no `retryInMs` (ADE-507).
 */
export function connectionProblem(
  connection: CoreConnection,
): { error: unknown; retryInMs: number | null } | null {
  if (connection.state === "failed") return connection;
  if (connection.state === "connecting" && connection.last)
    return { error: connection.last.error, retryInMs: null };
  return null;
}

/** Takes the connection over from another window; null while this one has it. */
export function takesOver(connection: CoreConnection): (() => void) | null {
  return (connection.state === "connecting" && connection.elsewhere) || null;
}

/** The core's own state while connected (core-ipc 3): `ready` when it serves. */
export type CoreState = "starting" | "ready" | "degraded" | "stopping";

export interface RemoveWorktree {
  worktreeId: string;
  /** An external worktree: the owner confirmed its path (core-ipc 4.4.3). */
  confirmExternal: boolean;
  deleteBranch?: boolean;
  ignoredDigest?: string;
}

/** A removal by the cleanup list, with what the list showed (core-ipc 4.4.9). */
export interface CleanWorktree {
  worktreeId: string;
  branch: string | null;
  head: string | null;
}

export interface CreateWorktree {
  projectId: string;
  /** Folder name under `<root>/.worktrees/<key>/`. */
  task: string;
  /** A new branch from `base`. */
  branch: string;
  base: string;
}

/** What the desktop bridge's `desktop_build` reports (ADE-10r). */
export interface DesktopBuild {
  own: string;
  /** A build outside the packaging script. */
  development: boolean;
  /** What the `ade-core` beside the window reports; null when missing. */
  sibling: string | null;
}

/**
 * What the window offers for a core of another build: a restart only when
 * its sibling core is from its own build; otherwise a way out that stops
 * nothing.
 */
export type BuildRemedy = "restart" | "development" | "reopen";

export interface BuildCheck {
  own: string;
  /** The live core's build; null for a core older than ADE-10r. */
  core: string | null;
  remedy: BuildRemedy;
}

export function buildRemedy(build: DesktopBuild): BuildRemedy {
  if (build.sibling === build.own) return "restart";
  return build.development ? "development" : "reopen";
}

export type RestartState =
  | { step: "idle" }
  | { step: "counting" }
  | { step: "confirm"; running: number }
  | { step: "restarting" }
  | { step: "failed"; error: unknown };

/**
 * What the real source adds. Each action resolves when the core answers and
 * rejects with the core's error; `progress` follows the action's operation.
 */
export interface CoreActions {
  memoryOffer?():
    | { projectId: string; preview: Result<"project.memory_preview"> }
    | undefined;
  offerMemory?(projectId: string): void;
  dismissMemoryOffer?(projectId: string): void;
  worktreeSandbox?():
    | import("../ipc/wire.generated").Session_SandboxAvailability["worktree"]
    | undefined;
  connection(): CoreConnection;
  waitingForPreviousCore(): boolean;
  localModels(): Promise<Result<"local_models.get">>;
  localModelsAction(
    args: Args<"local_models.action">,
  ): Promise<Result<"local_models.action">>;
  /** Tasks, mail, agents and projects across projects (docs/contracts/search.md). */
  search(args: Args<"search.query">): Promise<Result<"search.query">>;
  /** One message of a team project, by its id; null when it is not there. */
  mail(projectId: string, id: string): Promise<Common_TaskMail | null>;
  /** The core's state on this connection, from startup status or the live subscription. */
  coreState(): CoreState | null;
  /** The current core's startup status, independent of the projects subscription. */
  startupStore(): StoreStartup | null;
  /** A snapshot already received in this window, for the startup screen's project rail. */
  cachedProjects(): readonly Project[] | null;
  retry(): void;
  /** The projects folder the core reads, once connected. */
  projectsRoot(): string | null;
  setProjectsRoot(path: string): Promise<void>;
  closeBehavior(): Session_CloseBehavior | undefined;
  setCloseBehavior(behavior: Session_CloseBehavior): Promise<void>;
  readCloseStatus(background?: boolean, signal?: AbortSignal): Promise<void>;
  runningRoleCount(): number;
  prepareWindowClose(
    restore?: boolean,
  ): Promise<Result<"core.prepare_window_close">>;
  heldWork?(): readonly Common_person_stopped_work[];
  projectAgents?(
    projectId: string,
    action: "stop_all" | "start_all",
  ): Promise<Result<"project.agents.stop_all">>;
  cancelWindowClose(): Promise<void>;
  restoreSummary(): readonly Session_RestoreEntry[];
  restoredRoles(): readonly Session_RestoreEntry[];
  dismissRestoreSummary(): Promise<void>;
  skipFolderTrust(): boolean | undefined;
  setFolderTrust(skip: boolean): Promise<void>;
  /** The app-wide permission of new roles (control.md 4.1); undefined on an older core. */
  newRolesPermission(): Common_RolePermission | undefined;
  setNewRolesPermission(permission: Common_RolePermission): Promise<void>;
  /** How many roles of all projects `applyNewRolesPermission` would change. */
  rolesToChange(permission: Common_RolePermission): Promise<number>;
  applyNewRolesPermission(
    permission: Common_RolePermission,
  ): Promise<Result<"role.apply_permission_default">>;
  /**
   * ADE-10r: the live core is from another build than this window, and what
   * the window can do about it; null when they match or the window has no
   * build to compare.
   */
  buildCheck(): BuildCheck | null;
  /** The restart the owner started, kept across the old core's disconnect. */
  restart(): RestartState;
  shutdownReady(): ShutdownReady | null;
  /** Reads the sibling core and a fresh terminal count, then asks. */
  requestRestart(): Promise<void>;
  /** Stops the core, starts its replacement and waits for its `welcome`. */
  confirmRestart(): Promise<void>;
  cancelRestart(): void;
  /** Leaves a failed restart and connects again. */
  dismissRestart(): void;
  listRepositories(): Promise<readonly Repository[]>;
  /** `as`: the name and the key a person gave; else the core takes the folder's. */
  registerProject(
    path: string,
    track?: (opId: string) => void,
    as?: { name: string; key: string },
  ): Promise<Project>;
  removeProject(
    projectId: string,
    track?: (opId: string) => void,
  ): Promise<void>;
  /** `settings.set` of `terminal_history_lines` (core-ipc 20, 24.1). */
  setTerminalHistory(projectId: string, lines: number): Promise<void>;
  sandboxAvailable(): boolean;
  createSandbox(track?: (opId: string) => void): Promise<Project>;
  removeSandbox(
    project: Project,
    track?: (opId: string) => void,
  ): Promise<void>;
  createWorktree(
    input: CreateWorktree,
    track?: (opId: string) => void,
  ): Promise<void>;
  /** What became of the branch; an older core does not say. */
  removeWorktree(
    input: RemoveWorktree,
    track?: (opId: string) => void,
  ): Promise<Worktrees_BranchOutcome | undefined>;
  cleanWorktree(
    input: CleanWorktree,
    track?: (opId: string) => void,
  ): Promise<void>;
  /**
   * Returns the core's fresh Git listing (`worktree.list`, core-ipc 4.4.1).
   * The displayed worktrees update through the subscription.
   */
  reconcileWorktrees(projectId: string): Promise<readonly Common_Worktree[]>;
  /**
   * The project's worktrees as the core last published them, the main one
   * first. Read at once, with no request; `null` until the core's first
   * snapshot has arrived, after which the last known list always shows.
   */
  worktrees(projectId: string): readonly Worktree[] | null;
  /** The project's last automatic cleanup that ended while this window listened. */
  cleanupPass(projectId: string): Worktrees_CleanupPass | undefined;
  /**
   * The connection to ask. For a few seconds after this side has closed it, the
   * closed one, so that what was read last stays on the page (ADE-658): what
   * is asked of it then is refused at once.
   */
  terminalClient(): CoreClient | undefined;
  /** ADE-83: where each role tab's session file stands, by terminal id. */
  dialogueUpdates(): ReadonlyMap<string, { generation: number; size: number }>;
  /** Counts the times the core's events were taken up again after a gap. */
  dialogueResync(): number;
  /** Counts the snapshots installed afresh after the first. */
  dialogueSnapshots(): number;
  terminal(id: string): Common_Terminal | undefined;
  rereadTerminal(
    client: CoreClient,
    id: string,
    projectId: string | null,
  ): Promise<boolean>;
  terminals(projectId: string): Common_Terminal[];
  /** Whether a role's unread badge describes an idle wait. */
  unreadMailUsesWait(
    roleId?: string,
    state?: Common_Terminal["state"],
  ): boolean;
  createTerminal(
    input: Args<"terminal.create">,
    track?: (opId: string) => void,
  ): Promise<Common_Terminal>;
  respawnTerminal(
    terminal: Common_Terminal,
    track?: (opId: string) => void,
  ): Promise<void>;
  closeTerminal(
    terminal: Common_Terminal,
    track?: (opId: string) => void,
  ): Promise<void>;
  /** The phase the core last recorded for an operation, null before the first. */
  phase(opId: string): string | null;
  /** Account operations (accounts.md); null while the core has not negotiated them. */
  accounts(): AccountActions | null;
  /** «Новый проект» on this core (projects.md); null without `create_project`. */
  creation(): CreationActions | null;
  /** The same answer as `CreationActions.roleControl`, on every core. */
  roleControl(): boolean;
  /** The project's roles (adapters.md 8), the waiting ones included. */
  listRoles(
    projectId: string,
    options?: { background?: boolean; signal?: AbortSignal },
  ): Promise<readonly Common_AdapterRole[]>;
  liveRoles?(projectId: string): readonly Common_AdapterRole[] | null;
}

/** The creation operations (projects.md 2), on a core with `create_project`. */
export interface CreationActions {
  /** Creations in progress, failed or cancelled, live from the `projects` topic. */
  list(): readonly Common_ProjectCreation[];
  plan(args: Args<"project.plan">): Promise<Result<"project.plan">>;
  /** `opId` is the one the wizard keeps, so a resend is the same creation. */
  create(
    args: Args<"project.create">,
    opId: string,
  ): Promise<Result<"project.create">>;
  chooseAccount(
    args: Args<"project.create_choose_account">,
    opId: string,
  ): Promise<Result<"project.create_choose_account">>;
  cancel(creationId: string): Promise<Common_ProjectCreation>;
  dismiss(creationId: string): Promise<void>;
  /** The connection is up; it turns true again after a reconnect. */
  live(): boolean;
  /**
   * The core offers role control (control.md 3.3), so `ade` works in its tabs:
   * the last welcome's answer, kept while the connection is down.
   */
  roleControl(): boolean;
  /** The stored outcome of an operation by its `op_id` (core-ipc 2.8). */
  outcome(opId: string): Promise<Result<"operation.get">["operation"]>;
}

export interface ProfileRecoveryReview {
  review_id: string;
  account_id: string;
  expires_at: string;
  was_default: boolean;
  projects: { id: string; name: string }[];
  roles: { id: string; name: string }[];
}

export interface ProfileRecoveryRegistration {
  account_id: string;
  new_account_id: string;
  label: string;
}

/** Negotiated for the local desktop owner. Confirm is a single operation. */
export interface ProfileRecoveryActions {
  review(accountId: string): Promise<ProfileRecoveryReview>;
  confirm(reviewId: string): Promise<ProfileRecoveryRegistration>;
  cancel(reviewId: string): Promise<{ cancelled: boolean }>;
}

/** The core's accounts (accounts.md 6.2), live from the `accounts` topic. */
export interface AccountActions {
  localServerClient?(): CoreClient | undefined;
  list(): readonly Common_Account[];
  profileRecovery?(): ProfileRecoveryActions | null;
  /** `rescan` walks the folders again; otherwise a scan under ten minutes old answers. */
  detect(rescan?: boolean): Promise<Result<"account.detect">>;
  importPreview(
    args: Args<"account.import.preview">,
  ): Promise<Result<"account.import.preview">>;
  importConfirm(
    args: Args<"account.import.confirm">,
  ): Promise<Result<"account.import.confirm">>;
  importCancel(
    args: Args<"account.import.cancel">,
  ): Promise<Result<"account.import.cancel">>;
  /** What the client says a folder without an account holds (2.2). */
  probeHome(
    args: Args<"account.probe_home">,
  ): Promise<Result<"account.probe_home">>;
  /** The person's own skills and rules in the created accounts (accounts.md 2.8). */
  ownSkills(): Promise<Result<"account.own_skills.get">>;
  previewOwnSkills(
    args: Args<"account.own_skills.preview">,
  ): Promise<Result<"account.own_skills.preview">>;
  setOwnSkills(
    args: Args<"account.own_skills.set">,
  ): Promise<Result<"account.own_skills.set">>;
  /** Changes when an answer of `ownSkills` may no longer be true. */
  ownSkillsRevision(): string;
  /** Writes adehq's version back over what was changed in an account's folder (homes.md 1.9). */
  restoreProjection(
    args: Args<"account.projection.resolve">,
  ): Promise<Result<"account.projection.resolve">>;
  /** Tries once more to write what a handover gave to adehq (homes.md 1.8). */
  applyProjection(
    args: Args<"account.projection.apply">,
  ): Promise<Result<"account.projection.apply">>;
  generatorOptions(
    args: Args<"account.generator.get">,
  ): Promise<Result<"account.generator.get">>;
  generatorPreview(
    args: Args<"account.generator.preview">,
  ): Promise<Result<"account.generator.preview">>;
  generatorLayer(
    args: Args<"account.generator.layer">,
  ): Promise<Result<"account.generator.layer">>;
  register(
    args: Args<"account.register">,
    track?: (opId: string) => void,
  ): Promise<Result<"account.register">>;
  create(
    args: Args<"account.create">,
    track?: (opId: string) => void,
  ): Promise<Common_Account>;
  update(args: Args<"account.update">): Promise<Common_Account>;
  setDefault(accountId: string): Promise<void>;
  signIn(accountId: string, track?: (opId: string) => void): Promise<string>;
  /**
   * The account after the check; its time stands still when the client gave no new answer. With
   * `settings` nobody was asked because of that file.
   */
  checkSignIn(accountId: string): Promise<Result<"account.check_sign_in">>;
  readLimits(accountId: string): Promise<Result<"account.read_limits">>;
  /** Takes the replaced folder as the account's own, after its sign-in check (accounts.md 1.3). */
  sameAccount(accountId: string): Promise<Common_Account>;
  /** The latest install of each client, live from the `accounts` topic (accounts.md 2.7). */
  installs(): ReadonlyMap<string, Common_AccountInstall>;
  /** Changes whenever the cached installs were dropped, so a view reads them again. */
  installsEpoch(): number;
  /** What the core remembers of a client's latest install; null when it has none. */
  readInstall(
    client: Common_AccountClient,
  ): Promise<Common_AccountInstall | null>;
  /** The confirmed install; resolves with the install at admission. */
  install(
    client: Common_AccountClient,
    track?: (opId: string) => void,
  ): Promise<Common_AccountInstall>;
  remove(accountId: string, track?: (opId: string) => void): Promise<void>;
  resolve(args: Args<"account.resolve">): Promise<Result<"account.resolve">>;
  /** Only for the passive start list. A press uses resolve even if a preview is pending. */
  startReads?: {
    revision(client: Common_AccountClient, projectId?: string): number;
    resolve(args: Args<"account.resolve">): Promise<Result<"account.resolve">>;
  };
  modelOptions(
    args: Args<"account.model_options">,
  ): Promise<Result<"account.model_options">>;
  passiveModelOptions?():
    | ((
        args: Args<"account.model_options">,
      ) => Promise<Result<"account.model_options">>)
    | null;
  refreshModelOptions(
    args: Args<"account.model_options_refresh">,
  ): Promise<Result<"account.model_options_refresh">>;
  /** Changes when the window shows a new connection, even if the account list is the same. */
  shownConnection(): unknown;
  /** Changes when the core observes a client version. */
  catalogueVersions?(): unknown;
  limitPolicy?: {
    available(): boolean;
    stamp(projectId?: string): number;
    get(projectId?: string): Promise<Result<"account.limit_policy.get">>;
    set(
      args: Args<"account.limit_policy.set">,
    ): Promise<Result<"account.limit_policy.set">>;
  };
  planAvailable(): boolean;
  /** Whether the core knows a project on all connected subscriptions. */
  planAllAvailable(): boolean;
  getPlan(projectId?: string): Promise<Result<"account.plan.get">>;
  savePlan(args: Args<"account.plan.set">): Promise<Result<"account.plan.set">>;
  previewPlan(
    args: Args<"account.plan.preview">,
  ): Promise<Result<"account.plan.preview">>;
  /**
   * The same for what a page reads by itself, never for a press. On a return to
   * the same core these go out with the subscription, and what they bring
   * counts once that is accepted (ADE-661).
   */
  pageReads: Pick<AccountActions, "getPlan" | "previewPlan" | "resolve"> & {
    /**
     * Another value for every connection they go to, so the next one asks anew.
     * Nothing can be asked through it: its core may not have said a word yet.
     */
    from(): unknown;
  };
  projectRevision(projectId: string): number | undefined;
  /** The role's move that ended last, as the core's events tell it, in whatever window it began. */
  lastMoveEnd(roleId: string): string | undefined;
  /** The project's settings and its current shares (accounts.md 4.4). */
  getProject(projectId: string): Promise<Result<"account.project.get">>;
  setProject(
    args: Args<"account.project.set">,
  ): Promise<Result<"account.project.set">["settings"]>;
}

/** Linked worktrees: the ones beside the project, not its own checkout. */
export function linkedWorktreeCount(project: Project): number {
  return project.summary.worktrees.sibling + project.summary.worktrees.external;
}

export const ProjectsSourceContext = createContext<ProjectsSource>();
