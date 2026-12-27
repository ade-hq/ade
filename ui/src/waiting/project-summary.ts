// «Сейчас в проектах» on «Обзор»: who works on what in each project, who
// stands and why, and what is left of its accounts' limits. Rules without a
// view. Nothing is counted a second time: a wait is the core's one rule
// (docs/contracts/waiting.md), a task's holder is what «Агенты» shows, and the
// account named is the one the project's own limits card puts first.
import {
  awaitsFirstMessage,
  runsByHand,
  waitWord,
  type Project,
  type ProjectAgent,
} from "../data/projects-source";
import type {
  Common_TaskSummary,
  Common_Terminal,
} from "../ipc/wire.generated";
import {
  pressure,
  worstFirst,
  worstWindow,
  type AgentsOf,
} from "../overview/limit-rings";
import { quotaRemaining } from "../i18n/quota";
import type { LimitWindow } from "../usage/texts";
import type { LimitsAccount } from "../usage/usage-source";
import type { Read } from "./reader";

/** Why an agent stands: it waits for the owner, or it cannot go on. */
export type StandReason =
  NonNullable<ProjectAgent["waits"]> | "at_limit" | "lost" | "stopped";

/** What an agent does while it neither stands nor works. */
export type RestState =
  | Exclude<ProjectAgent["state"], "starting" | "running">
  | "first_message"
  | `background_${NonNullable<ProjectAgent["background"]>}`;

type Doing =
  | {
      kind: "stands";
      why: StandReason;
      /** Only the owner can let it go on. */
      needsOwner: boolean;
      since: string;
    }
  | { kind: "works"; state: "starting" | "running" }
  | { kind: "rests"; state: RestState };

type Agent<Kind extends Doing["kind"] = Doing["kind"]> = {
  terminal: Common_Terminal;
} & Extract<Doing, { kind: Kind }>;

/** What a working agent has in hand; null where the project keeps no tasks. */
export type TaskInHand =
  | { state: "held"; task: Common_TaskSummary }
  | { state: "none" | "loading" | "failed" }
  | null;

export interface ProjectNow {
  project: Project;
  /** The project has one agent: it is named, and nothing is counted. */
  alone: boolean;
  stands: { count: number; agent: Agent<"stands"> } | null;
  works: { count: number; agent: Agent<"works">; task: TaskInHand } | null;
  /** The others, said only where nobody works; `idle` of them are free. */
  rests: { idle: number; agent: Agent<"rests"> } | null;
}

type Tasks = Read<Common_TaskSummary> | undefined;

/** The open task a role holds, the first of the list as in «Агенты». */
function heldTask(tasks: Tasks, roleId: string | undefined) {
  return tasks?.rows.find(
    ({ state, holder }) =>
      state === "open" &&
      holder?.holder.kind === "role" &&
      holder.holder.role_id === roleId,
  );
}

/** What a tab's agent does; null for a tab without one. */
function doing(terminal: Common_Terminal, tasks: Tasks): Doing | null {
  const { agent, state, waits } = terminal;
  if (state === "closed") return null;
  const why = waitWord(terminal);
  if (waits && why)
    return { kind: "stands", why, needsOwner: true, since: waits.since };
  if (!agent)
    return runsByHand(terminal) ? { kind: "rests", state: "standalone" } : null;
  const stands = (why: StandReason): Doing => ({
    kind: "stands",
    why,
    needsOwner: false,
    since: agent.state_since,
  });
  if (state === "lost") return stands("lost");
  // A role that ended with nothing in hand is done.
  if (state === "exited" || agent.state === "ended")
    return heldTask(tasks, agent.role_id) ? stands("stopped") : null;
  if (agent.state === "at_limit") return stands("at_limit");
  if (state === "starting" || agent.state === "starting")
    return { kind: "works", state: "starting" };
  if (agent.state === "running") return { kind: "works", state: "running" };
  if (awaitsFirstMessage(terminal))
    return { kind: "rests", state: "first_message" };
  // It has not finished, so it is not one of the free ones.
  if (terminal.background)
    return { kind: "rests", state: `background_${terminal.background.kind}` };
  return { kind: "rests", state: agent.state };
}

/** Those the owner must answer first, then whoever has stood the longest. */
const standsLonger = (a: Agent<"stands">, b: Agent<"stands">) =>
  Number(b.needsOwner) - Number(a.needsOwner) || a.since.localeCompare(b.since);

const isKind =
  <Kind extends Doing["kind"]>(kind: Kind) =>
  (agent: Agent): agent is Agent<Kind> =>
    agent.kind === kind;

/** The project's agents in short; null when it has none. */
export function projectNow(
  project: Project,
  terminals: readonly Common_Terminal[],
  tasks: Tasks,
): ProjectNow | null {
  const agents = [...terminals]
    .sort((a, b) => a.position - b.position)
    .flatMap((terminal): Agent[] => {
      const now = doing(terminal, tasks);
      return now ? [{ terminal, ...now }] : [];
    });
  if (agents.length === 0) return null;
  const standing = agents.filter(isKind("stands")).sort(standsLonger);
  const working = agents.filter(isKind("works"));
  const resting = agents.filter(isKind("rests"));
  const free = resting.filter(({ state }) => state === "waiting_input");

  // A list that could not be read again may name an old holder.
  const inHand = (agent: Agent) =>
    tasks?.state === "failed"
      ? undefined
      : heldTask(tasks, agent.terminal.agent?.role_id);
  const busy = working.find(inHand) ?? working[0];
  const task = busy && inHand(busy);
  const [stands] = standing;
  const rests = free[0] ?? resting[0];
  return {
    project,
    alone: agents.length === 1,
    stands: stands ? { count: standing.length, agent: stands } : null,
    works: busy
      ? {
          count: working.length,
          agent: busy,
          task: task
            ? { state: "held", task }
            : tasks
              ? { state: tasks.state === "ready" ? "none" : tasks.state }
              : null,
        }
      : null,
    rests: rests && !busy ? { idle: free.length, agent: rests } : null,
  };
}

/**
 * The projects with agents: those that wait for the owner, the oldest wait
 * first as in «Ждёт вас», then those where an agent stands on its own, then
 * the rest. Equal ones keep the order of the projects list.
 */
export function inOrder(projects: readonly ProjectNow[]): ProjectNow[] {
  const rank = ({ stands }: ProjectNow) =>
    stands?.agent.needsOwner ? 0 : stands ? 1 : 2;
  return [...projects].sort(
    (a, b) =>
      rank(a) - rank(b) ||
      (rank(a) === 0
        ? a.stands!.agent.since.localeCompare(b.stands!.agent.since)
        : 0),
  );
}

/**
 * What is left of the project's accounts, by the one its own limits card puts
 * first: of those agents run on now, else of all, the one nearest a stop.
 */
export type LimitNow =
  | { state: "none" }
  | {
      state: "unknown";
      account: LimitsAccount;
      /** The project's other accounts. */
      others: number;
    }
  | {
      state: "known";
      account: LimitsAccount;
      window: LimitWindow;
      /** The reading is older than the core calls fresh. */
      stale: boolean;
      others: number;
      /** How many of the others have no known limit. */
      unknown: number;
    };

/**
 * The accounts of one project in an answer about all of them. An account
 * lists a project exactly when its place there is not `other` (usage.md 2.4).
 */
export function projectAccounts(
  accounts: readonly LimitsAccount[],
  projectId: string,
): LimitsAccount[] {
  return accounts.filter(({ projects }) =>
    projects.some((project) => project.project_id === projectId),
  );
}

export function limitNow(
  accounts: readonly LimitsAccount[],
  agents?: AgentsOf,
): LimitNow {
  const [account, ...others] = worstFirst(accounts, agents);
  if (!account) return { state: "none" };
  const window = worstWindow(account);
  if (!window) return { state: "unknown", account, others: others.length };
  return {
    state: "known",
    account,
    window,
    stale: account.reading.state === "stale",
    others: others.length,
    unknown: others.filter((other) => pressure(other) < 0).length,
  };
}

/**
 * The summary's rounded percent left. Null while less than one percent
 * is left and the window is not spent.
 */
export function percentLeft(used: number): number | null {
  const remaining = quotaRemaining(used);
  return remaining > 0 && remaining < 1
    ? null
    : 100 - Math.round(100 - remaining);
}
