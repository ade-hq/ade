// What the overview reads from the project's team session (card T, ADE-10c):
// the PM, the tasks waiting for the owner, the accounts and the agents that
// hold work up. The «Задачи» and «Агенты» tabs read the same session, so a
// stopped agent or a changed model shows the same everywhere.
import { blockedStates } from "../team/session";
import type { Agent, AgentState, Team, TaskStep } from "../team/team-source";
import type { LimitAccount, WaitingItem, WaitingKind } from "./overview-source";

export function projectPm(team: Team): Agent | undefined {
  return team.agents.find((agent) => agent.role === "pm");
}

/** What the owner is asked for at each step of a task's path. */
const kindByStep: Record<TaskStep, WaitingKind> = {
  pm: "plan",
  lead: "question",
  worker: "question",
  review: "review",
  merge: "permission",
};

/** Tasks waiting for the owner's decision, the most recent first. */
export function waitingItems(team: Team): WaitingItem[] {
  return team.tasks
    .filter((task) => task.status === "owner")
    .map((task) => ({
      id: task.id,
      kind: kindByStep[task.step],
      title: task.title,
      minutes: task.updatedMinutes,
    }))
    .sort((a, b) => a.minutes - b.minutes);
}

/** The team's accounts; the source has no monthly window yet. */
export function limitAccounts(team: Team): LimitAccount[] {
  return team.accounts.map((account) => ({
    name: account.name,
    client: account.client,
    fiveHour: account.fiveHour,
    week: account.week,
    month: null,
    reset: account.reset ?? null,
  }));
}

export interface StateCount {
  state: AgentState;
  count: number;
}

/** Agents whose state holds their task up (stopped, stuck, at a limit, without an account). */
export function blockedCounts(team: Team): StateCount[] {
  return blockedStates
    .map((state) => ({
      state,
      count: team.agents.filter((agent) => agent.state === state).length,
    }))
    .filter((entry) => entry.count > 0);
}
