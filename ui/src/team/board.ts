import { CoreError } from "../ipc/client";
import type {
  Common_TaskBoardAssignee,
  Common_TaskBoardStatus,
} from "../ipc/wire.generated";
import { strings } from "../strings";
import type { TeamSession } from "./session";
import { isClosed, type Task } from "./team-source";

export const columns = ["backlog", "todo", "in_progress", "done"] as const;
export type BoardStatus = Common_TaskBoardStatus;
export type Assignee = Common_TaskBoardAssignee;

export function boardStatus(task: Task): BoardStatus {
  if (task.board) return task.board.status;
  if (isClosed(task)) return "done";
  if (!task.recordId && task.holder) return "in_progress";
  return "backlog";
}

export function boardOrder(a: Task, b: Task): number {
  return (
    (a.board?.position ?? 0) - (b.board?.position ?? 0) ||
    (a.recordId ?? a.id).localeCompare(b.recordId ?? b.id)
  );
}

export function assigneeKey(assignee: Assignee): string {
  return `${assignee.kind}:${assignee.id}`;
}

export function assigneeName(session: TeamSession, assignee: Assignee): string {
  return assignee.kind === "role"
    ? session.partyName(assignee.id)
    : (assignee.name ?? strings.team.board.person(assignee.id.slice(-8)));
}

export function boardAssignees(tasks: readonly Task[]): Assignee[] {
  const people = new Map<string, Assignee>();
  for (const task of tasks)
    for (const assignee of task.board?.assignees ?? [])
      if (!people.has(assigneeKey(assignee)))
        people.set(assigneeKey(assignee), assignee);
  return [...people.values()];
}

export function safePullRequest(link: string | undefined): string | null {
  if (!link) return null;
  try {
    const url = new URL(link);
    return url.protocol === "https:" && !url.username && !url.password
      ? url.href
      : null;
  } catch {
    return null;
  }
}

export function boardError(error: unknown): string {
  const text = strings.team.board;
  if (!(error instanceof CoreError)) return text.offline;
  switch (error.code) {
    case "permission_denied":
    case "not_holder":
    case "capability_revoked":
      return text.denied;
    case "invalid_args":
    case "invalid_argument":
    case "invalid_input":
    case "conflict":
    case "invalid_state":
      return text.refused;
    default:
      return text.writeFailed;
  }
}
